//! Tests for behavior that the standard-library suite cannot cover: every
//! allocation failure must be reported as an error and leave the collection
//! usable.

use core::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use fallible_collections2::{Alloc, Arc, Box, ReserveError, Vec};

static TEST_LOCK: Mutex<()> = Mutex::new(());
static FAIL_NEXT: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static FREES: AtomicUsize = AtomicUsize::new(0);
static REALLOCS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
    ALLOCS.fetch_add(1, Ordering::SeqCst);
    if FAIL_NEXT.load(Ordering::SeqCst) {
        core::ptr::null_mut()
    } else {
        unsafe { libc::malloc(size) }
    }
}

unsafe extern "C" fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    REALLOCS.fetch_add(1, Ordering::SeqCst);
    if FAIL_NEXT.load(Ordering::SeqCst) {
        core::ptr::null_mut()
    } else {
        unsafe { libc::realloc(ptr, size) }
    }
}

unsafe extern "C" fn free(ptr: *mut c_void) {
    FREES.fetch_add(1, Ordering::SeqCst);
    unsafe { libc::free(ptr) }
}

const MOCK: Alloc = Alloc::new(malloc, realloc, free);

fn reset() -> std::sync::MutexGuard<'static, ()> {
    let guard = TEST_LOCK.lock().unwrap();
    ALLOCS.store(0, Ordering::SeqCst);
    FREES.store(0, Ordering::SeqCst);
    REALLOCS.store(0, Ordering::SeqCst);
    FAIL_NEXT.store(false, Ordering::SeqCst);
    guard
}

#[test]
fn push_failure_leaves_vec_unchanged() {
    let _guard = reset();
    FAIL_NEXT.store(true, Ordering::SeqCst);

    let mut v = Vec::<u64>::new_in(MOCK);
    assert_eq!(v.push(1), Err(ReserveError::AllocationFailed));
    assert!(v.is_empty());
    assert_eq!(v.capacity(), 0);

    // Once the allocator recovers the same vector can be used again.
    FAIL_NEXT.store(false, Ordering::SeqCst);
    v.push(7).unwrap();
    assert_eq!(v.as_slice(), &[7]);
}

#[test]
fn reserve_failure_preserves_contents() {
    let _guard = reset();

    let mut v = Vec::<u32>::new_in(MOCK);
    for i in 0..4 {
        v.push(i).unwrap();
    }
    let capacity = v.capacity();

    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(v.reserve(1000), Err(ReserveError::AllocationFailed));
    assert_eq!(v.as_slice(), &[0, 1, 2, 3]);
    assert_eq!(v.capacity(), capacity);

    FAIL_NEXT.store(false, Ordering::SeqCst);
    v.reserve(1000).unwrap();
    assert!(v.capacity() >= 1004);
    assert_eq!(v.as_slice(), &[0, 1, 2, 3]);
}

#[test]
fn reserve_exact_failure_preserves_contents() {
    let _guard = reset();

    let mut v = Vec::<u32>::new_in(MOCK);
    v.extend([1, 2, 3]).unwrap();
    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(v.reserve_exact(100), Err(ReserveError::AllocationFailed));
    assert_eq!(v.as_slice(), &[1, 2, 3]);
}

#[test]
fn shrink_failure_preserves_contents() {
    let _guard = reset();

    let mut v = Vec::<u32>::with_capacity_in(100, MOCK).unwrap();
    v.extend([1, 2, 3]).unwrap();

    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(v.shrink_to_fit(), Err(ReserveError::AllocationFailed));
    assert_eq!(v.as_slice(), &[1, 2, 3]);
    assert_eq!(v.capacity(), 100);
}

#[test]
fn capacity_overflow_is_reported() {
    let _guard = reset();

    assert_eq!(
        Vec::<u64>::with_capacity_in(usize::MAX, MOCK).err(),
        Some(ReserveError::CapacityOverflow)
    );
    // No allocation should have been attempted.
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0);

    let mut v = Vec::<u64>::new_in(MOCK);
    assert_eq!(v.reserve(usize::MAX), Err(ReserveError::CapacityOverflow));
}

#[test]
fn zst_never_allocates() {
    let _guard = reset();

    let mut v = Vec::<()>::with_capacity_in(usize::MAX, MOCK).unwrap();
    assert_eq!(v.capacity(), usize::MAX);
    for _ in 0..10_000 {
        v.push(()).unwrap();
    }
    assert_eq!(v.len(), 10_000);
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0);
    assert_eq!(REALLOCS.load(Ordering::SeqCst), 0);

    drop(v);
    assert_eq!(FREES.load(Ordering::SeqCst), 0);
}

#[test]
fn overaligned_allocation_is_aligned_and_freed() {
    let _guard = reset();

    #[repr(align(256))]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Aligned(u64);

    let mut v = Vec::<Aligned>::new_in(MOCK);
    for i in 0..1000 {
        v.push(Aligned(i)).unwrap();
        assert_eq!(v.as_ptr() as usize % 256, 0);
    }
    assert_eq!(v.len(), 1000);
    assert_eq!(v[999], Aligned(999));

    let frees_before_drop = FREES.load(Ordering::SeqCst);
    drop(v);
    assert_eq!(FREES.load(Ordering::SeqCst), frees_before_drop + 1);
}

#[test]
fn reallocation_preserves_contents() {
    let _guard = reset();

    let mut v = Vec::<u64>::new_in(MOCK);
    for i in 0..10_000 {
        v.push(i).unwrap();
    }
    assert!(REALLOCS.load(Ordering::SeqCst) > 0);
    assert_eq!(v.len(), 10_000);
    for i in 0..10_000 {
        assert_eq!(v[i], i as u64);
    }
}

#[test]
fn drain_and_splice_are_usable_with_mock_allocator() {
    let _guard = reset();

    let mut v = Vec::new_in(MOCK);
    v.extend(0..10).unwrap();

    let drained = v.drain(2..5).unwrap().collect::<std::vec::Vec<_>>();
    assert_eq!(drained, [2, 3, 4]);
    assert_eq!(v.as_slice(), &[0, 1, 5, 6, 7, 8, 9]);

    let removed = v
        .splice(1..3, [10, 11, 12])
        .unwrap()
        .collect::<std::vec::Vec<_>>();
    assert_eq!(removed, [1, 5]);
    assert_eq!(v.as_slice(), &[0, 10, 11, 12, 6, 7, 8, 9]);
}

#[test]
fn into_raw_parts_roundtrip() {
    let _guard = reset();

    let v = Vec::from_slice_in(&[1u32, 2, 3, 4], MOCK).unwrap();
    let (ptr, len, cap, alloc) = v.into_raw_parts_in();
    assert_eq!((len, cap), (4, 4));

    let v = unsafe { Vec::from_raw_parts_in(ptr, len, cap, alloc) };
    assert_eq!(v.as_slice(), &[1, 2, 3, 4]);
}

#[test]
fn leak_does_not_drop_elements() {
    use std::sync::atomic::AtomicUsize;

    static DROPS: AtomicUsize = AtomicUsize::new(0);

    struct D(#[allow(dead_code)] u32);
    impl Drop for D {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::SeqCst);
        }
    }

    let _guard = reset();
    let mut v = Vec::new_in(MOCK);
    v.push(D(1)).unwrap();
    v.push(D(2)).unwrap();
    v.shrink_to_fit().unwrap();
    let cap = v.capacity();

    let leaked = v.leak();
    assert_eq!(leaked.len(), 2);
    assert_eq!(DROPS.load(Ordering::SeqCst), 0);

    // Reclaim the allocation so the test itself does not leak.
    let ptr = leaked.as_mut_ptr();
    unsafe { drop(Vec::from_raw_parts_in(ptr, 2, cap, MOCK)) };
    assert_eq!(DROPS.load(Ordering::SeqCst), 2);
}

#[test]
fn swap_remove_last_element_drops_exactly_once() {
    use std::sync::atomic::AtomicUsize;

    static DROPS: AtomicUsize = AtomicUsize::new(0);

    #[derive(Debug, PartialEq)]
    struct D(u32);
    impl Drop for D {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::SeqCst);
        }
    }

    let mut v = Vec::new_in(Alloc::SYSTEM);
    v.push(D(1)).unwrap();
    v.push(D(2)).unwrap();

    let removed = v.swap_remove(1).unwrap();
    assert_eq!(removed.0, 2);
    drop(removed);
    assert_eq!(DROPS.load(Ordering::SeqCst), 1);

    assert_eq!(v.as_slice().len(), 1);
    assert_eq!(v[0].0, 1);
    drop(v);
    assert_eq!(DROPS.load(Ordering::SeqCst), 2);
}

#[test]
fn push_within_capacity_and_from_fn_in() {
    let mut v = Vec::<u32>::with_capacity_in(2, Alloc::SYSTEM).unwrap();
    assert_eq!(v.push_within_capacity(1).unwrap(), &1);
    assert_eq!(v.push_within_capacity(2).unwrap(), &2);
    assert!(v.push_within_capacity(3).is_err());
    assert_eq!(v.as_slice(), &[1, 2]);

    let squares = Vec::<usize>::from_fn_in(5, |i| i * i, Alloc::SYSTEM).unwrap();
    assert_eq!(squares.as_slice(), &[0, 1, 4, 9, 16]);
}

#[test]
fn arc_new_reports_allocation_failure() {
    let _guard = reset();
    FAIL_NEXT.store(true, Ordering::SeqCst);

    assert_eq!(
        Arc::<u64>::new_in(42, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );

    FAIL_NEXT.store(false, Ordering::SeqCst);
    let a = Arc::new_in(42u64, MOCK).unwrap();
    assert_eq!(*a, 42);
    drop(a);
    assert_eq!(FREES.load(Ordering::SeqCst), 1);
}

#[test]
fn arc_clone_is_infallible_and_does_not_allocate() {
    let _guard = reset();

    let a = Arc::new_in(1u64, MOCK).unwrap();
    let allocs = ALLOCS.load(Ordering::SeqCst);
    let b = a.clone();
    assert_eq!(ALLOCS.load(Ordering::SeqCst), allocs);
    assert_eq!(Arc::strong_count(&a), 2);
    drop(b);
    drop(a);
    assert_eq!(FREES.load(Ordering::SeqCst), 1);
}

#[test]
fn arc_make_mut_failure_leaves_shared_arc_usable() {
    let _guard = reset();

    let mut a = Arc::new_in(1i32, MOCK).unwrap();
    let b = a.clone();

    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(
        Arc::<i32>::make_mut(&mut a).unwrap_err(),
        ReserveError::AllocationFailed
    );
    assert_eq!(*a, 1);
    assert_eq!(Arc::strong_count(&a), 2);

    drop(b);
    FAIL_NEXT.store(false, Ordering::SeqCst);
    *Arc::<i32>::make_mut(&mut a).unwrap() = 5;
    assert_eq!(*a, 5);
}

#[test]
fn arc_make_mut_weak_branch_failure_restores_state() {
    let _guard = reset();

    let mut a = Arc::new_in(7i32, MOCK).unwrap();
    let weak = Arc::downgrade(&a);

    // Unique strong reference, but an extra weak reference forces the
    // "steal the data" path. A failed allocation must restore the strong
    // count so the original Arc stays valid.
    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(
        Arc::<i32>::make_mut(&mut a).unwrap_err(),
        ReserveError::AllocationFailed
    );
    assert_eq!(*a, 7);
    assert_eq!(Arc::strong_count(&a), 1);
    assert_eq!(*weak.upgrade().unwrap(), 7);

    FAIL_NEXT.store(false, Ordering::SeqCst);
    *Arc::<i32>::make_mut(&mut a).unwrap() = 8;
    assert_eq!(*a, 8);
    assert!(weak.upgrade().is_none());
}

#[test]
fn arc_overaligned_payload_is_aligned_and_freed() {
    let _guard = reset();

    #[repr(align(256))]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Aligned(u64);

    let a = Arc::new_in(Aligned(7), MOCK).unwrap();
    assert_eq!(Arc::as_ptr(&a) as usize % 256, 0);
    assert_eq!(*a, Aligned(7));
    drop(a);
    assert_eq!(FREES.load(Ordering::SeqCst), 1);

    let s = Arc::<[Aligned]>::from_slice_in(&[Aligned(1), Aligned(2)], MOCK).unwrap();
    assert_eq!(s.as_ptr() as usize % 256, 0);
    assert_eq!(&s[..], &[Aligned(1), Aligned(2)]);
    drop(s);
    // One Arc allocation for `a`, plus the temporary Vec and the final Arc
    // allocations from `from_slice_in`.
    assert_eq!(FREES.load(Ordering::SeqCst), 3);
}

#[test]
fn arc_slice_construction_reports_allocation_failure() {
    let _guard = reset();
    FAIL_NEXT.store(true, Ordering::SeqCst);

    assert_eq!(
        Arc::<[u32]>::from_slice_in(&[1, 2, 3], MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );

    FAIL_NEXT.store(false, Ordering::SeqCst);
    let a = Arc::<[u32]>::from_slice_in(&[1, 2, 3], MOCK).unwrap();
    assert_eq!(&a[..], [1, 2, 3]);
}

////////////////////////////////////////////////////////////////////////////
// Box
////////////////////////////////////////////////////////////////////////////

#[test]
fn box_new_failure_does_not_leak() {
    let _guard = reset();
    FAIL_NEXT.store(true, Ordering::SeqCst);

    assert_eq!(
        Box::new_in(1u64, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(
        Box::<[u64]>::new_uninit_slice_in(16, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(
        Box::<str>::from_str_in("hello", MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(FREES.load(Ordering::SeqCst), 0);
}

#[test]
fn box_drop_frees_once() {
    let _guard = reset();

    let b = Box::new_in(1u64, MOCK).unwrap();
    let frees = FREES.load(Ordering::SeqCst);
    drop(b);
    assert_eq!(FREES.load(Ordering::SeqCst), frees + 1);

    let s = Box::<[u32]>::from_slice_in(&[1, 2, 3], MOCK).unwrap();
    let frees = FREES.load(Ordering::SeqCst);
    drop(s);
    assert_eq!(FREES.load(Ordering::SeqCst), frees + 1);
}

#[test]
fn box_clone_in_failure_preserves_source() {
    let _guard = reset();

    let source = Box::<[u32]>::from_slice_in(&[1, 2, 3], MOCK).unwrap();
    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(
        source.clone_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(&*source, &[1, 2, 3]);

    FAIL_NEXT.store(false, Ordering::SeqCst);
    let clone = source.clone_in(MOCK).unwrap();
    assert_eq!(&*clone, &[1, 2, 3]);
}

#[test]
fn box_overaligned_allocation_is_aligned_and_freed() {
    let _guard = reset();

    #[repr(align(256))]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Aligned(u64);

    let b = Box::new_in(Aligned(7), MOCK).unwrap();
    assert_eq!(Box::as_ptr(&b) as usize % 256, 0);
    assert_eq!(*b, Aligned(7));

    let frees = FREES.load(Ordering::SeqCst);
    drop(b);
    assert_eq!(FREES.load(Ordering::SeqCst), frees + 1);

    let slice = [Aligned(1), Aligned(2)];
    let s = Box::<[Aligned]>::from_slice_in(&slice, MOCK).unwrap();
    assert_eq!(s.as_ptr() as usize % 256, 0);
    let frees = FREES.load(Ordering::SeqCst);
    drop(s);
    assert_eq!(FREES.load(Ordering::SeqCst), frees + 1);
}

#[test]
fn box_zst_never_allocates() {
    let _guard = reset();

    let b = Box::new_in((), MOCK).unwrap();
    assert_eq!(*b, ());
    drop(b);

    let s = Box::<[()]>::from_iter_in(core::iter::repeat(()).take(100), MOCK).unwrap();
    assert_eq!(s.len(), 100);
    drop(s);

    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0);
    assert_eq!(FREES.load(Ordering::SeqCst), 0);
}
