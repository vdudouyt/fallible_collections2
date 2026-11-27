//! Allocation-failure tests for `Rc`/`Weak`.
//!
//! The standard-library suite assumes allocation succeeds. These tests use a
//! mock allocator that can fail the next allocation, and verify that every
//! fallible operation reports the error and leaves the container usable.

use core::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use fallible_collections2::{Alloc, Rc, ReserveError, Weak};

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
fn new_failure_returns_error() {
    let _guard = reset();
    FAIL_NEXT.store(true, Ordering::SeqCst);

    assert_eq!(
        Rc::new_in(7u32, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 1);
    assert_eq!(FREES.load(Ordering::SeqCst), 0);

    FAIL_NEXT.store(false, Ordering::SeqCst);
    let rc = Rc::new_in(7u32, MOCK).unwrap();
    assert_eq!(*rc, 7);
    drop(rc);
    assert_eq!(FREES.load(Ordering::SeqCst), 1);
}

#[test]
fn new_cyclic_failure_returns_error() {
    let _guard = reset();
    FAIL_NEXT.store(true, Ordering::SeqCst);

    let result = Rc::new_cyclic_in(|_| 1u32, MOCK);
    assert_eq!(result.err(), Some(ReserveError::AllocationFailed));
    assert_eq!(FREES.load(Ordering::SeqCst), 0);
}

#[test]
fn new_cyclic_panic_frees_allocation() {
    let _guard = reset();

    let result = catch_unwind(AssertUnwindSafe(|| {
        let _ = Rc::new_cyclic_in(|_| -> u32 { panic!("init failed") }, MOCK);
    }));

    assert!(result.is_err());
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 1);
    assert_eq!(FREES.load(Ordering::SeqCst), 1);
}

#[test]
fn from_slice_failure_returns_error() {
    let _guard = reset();
    FAIL_NEXT.store(true, Ordering::SeqCst);

    let source = [1u32, 2, 3];
    assert_eq!(
        Rc::<[u32]>::from_slice_in(&source, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(source, [1, 2, 3]);
    assert_eq!(FREES.load(Ordering::SeqCst), 0);

    FAIL_NEXT.store(false, Ordering::SeqCst);
    let rc = Rc::<[u32]>::from_slice_in(&source, MOCK).unwrap();
    assert_eq!(&*rc, &source);
    drop(rc);
    assert_eq!(FREES.load(Ordering::SeqCst), 1);
}

#[test]
fn from_str_failure_returns_error() {
    let _guard = reset();
    FAIL_NEXT.store(true, Ordering::SeqCst);

    assert_eq!(
        Rc::<str>::from_str_in("hello", MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );

    FAIL_NEXT.store(false, Ordering::SeqCst);
    let rc = Rc::<str>::from_str_in("hello", MOCK).unwrap();
    assert_eq!(&*rc, "hello");
}

#[test]
fn from_iter_failure_returns_error() {
    let _guard = reset();
    FAIL_NEXT.store(true, Ordering::SeqCst);

    assert_eq!(
        Rc::<[u32]>::from_iter_in(0..4, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );

    FAIL_NEXT.store(false, Ordering::SeqCst);
    let rc = Rc::<[u32]>::from_iter_in(0..4, MOCK).unwrap();
    assert_eq!(&*rc, &[0, 1, 2, 3]);
}

#[test]
fn from_vec_failure_drops_elements_exactly_once() {
    use std::sync::atomic::AtomicUsize;

    static DROPS: AtomicUsize = AtomicUsize::new(0);

    struct D(#[allow(dead_code)] u32);
    impl Drop for D {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::SeqCst);
        }
    }

    let _guard = reset();
    DROPS.store(0, Ordering::SeqCst);

    let vec = fallible_collections2::Vec::<D>::from_array_in([D(1), D(2), D(3)], MOCK).unwrap();
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 1);

    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(
        Rc::<[D]>::from_vec_in(vec, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(DROPS.load(Ordering::SeqCst), 3);
    assert_eq!(FREES.load(Ordering::SeqCst), 1); // the Vec buffer
}

#[test]
fn make_mut_clone_failure_preserves_value() {
    let _guard = reset();

    let mut a = Rc::new_in(11u32, MOCK).unwrap();
    let b = a.clone();
    let allocations = ALLOCS.load(Ordering::SeqCst);

    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(
        Rc::make_mut(&mut a).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(*a, 11);
    assert_eq!(*b, 11);
    assert_eq!(Rc::strong_count(&a), 2);
    assert!(Rc::ptr_eq(&a, &b));
    assert_eq!(ALLOCS.load(Ordering::SeqCst), allocations + 1);

    FAIL_NEXT.store(false, Ordering::SeqCst);
    *Rc::make_mut(&mut a).unwrap() = 22;
    assert_eq!(*a, 22);
    assert_eq!(*b, 11);
    assert_eq!(Rc::strong_count(&a), 1);
}

#[test]
fn make_mut_steal_failure_preserves_value_and_weak() {
    let _guard = reset();

    let mut a = Rc::new_in(11u32, MOCK).unwrap();
    let weak = Rc::downgrade(&a);

    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(
        Rc::make_mut(&mut a).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(*a, 11);
    assert_eq!(Rc::strong_count(&a), 1);
    assert_eq!(Rc::weak_count(&a), 1);
    assert_eq!(*weak.upgrade().unwrap(), 11);

    FAIL_NEXT.store(false, Ordering::SeqCst);
    *Rc::make_mut(&mut a).unwrap() = 22;
    assert_eq!(*a, 22);
    assert!(weak.upgrade().is_none());
    // The old allocation lives until the weak reference is dropped.
    drop(weak);
    assert_eq!(FREES.load(Ordering::SeqCst), 1);
    drop(a);
    assert_eq!(FREES.load(Ordering::SeqCst), 2);
}

#[test]
fn weak_keeps_allocation_alive_after_strong_drop() {
    let _guard = reset();

    let rc = Rc::new_in(5u32, MOCK).unwrap();
    let weak = Rc::downgrade(&rc);
    assert_eq!(weak.strong_count(), 1);
    assert_eq!(weak.weak_count(), 1);

    drop(rc);
    assert_eq!(FREES.load(Ordering::SeqCst), 0);
    assert!(weak.upgrade().is_none());
    assert_eq!(weak.strong_count(), 0);
    assert_eq!(weak.weak_count(), 0);

    drop(weak);
    assert_eq!(FREES.load(Ordering::SeqCst), 1);
}

#[repr(align(256))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Aligned(u64);

#[test]
fn overaligned_value_is_aligned_and_freed() {
    let _guard = reset();

    for _ in 0..100 {
        let rc = Rc::new_in(Aligned(7), MOCK).unwrap();
        assert_eq!(Rc::as_ptr(&rc) as usize % 256, 0);
        assert_eq!(rc.0, 7);
    }
    assert_eq!(FREES.load(Ordering::SeqCst), 100);

    let rc = Rc::<[Aligned]>::from_slice_in(&[Aligned(1), Aligned(2)], MOCK).unwrap();
    assert_eq!(&*rc, &[Aligned(1), Aligned(2)]);
    drop(rc);
    assert_eq!(FREES.load(Ordering::SeqCst), 101);
}

#[test]
fn nonoveraligned_value_is_freed() {
    let _guard = reset();

    let rc = Rc::new_in(0x1234_5678_9abc_def0u64, MOCK).unwrap();
    assert_eq!(*rc, 0x1234_5678_9abc_def0);
    drop(rc);
    assert_eq!(FREES.load(Ordering::SeqCst), 1);
}

#[test]
fn weak_new_in_never_allocates() {
    let _guard = reset();

    let weak: Weak<u32> = Weak::new_in(MOCK);
    assert!(weak.upgrade().is_none());
    let weak2 = weak.clone();
    assert!(weak.ptr_eq(&weak2));
    drop(weak);
    drop(weak2);
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0);
    assert_eq!(FREES.load(Ordering::SeqCst), 0);
}

#[test]
fn into_raw_with_allocator_roundtrip() {
    let _guard = reset();

    let rc = Rc::new_in(9u32, MOCK).unwrap();
    let (ptr, alloc) = Rc::into_raw_with_allocator(rc);
    assert_eq!(unsafe { *ptr }, 9);
    let rc = unsafe { Rc::from_raw_in(ptr, alloc) };
    assert_eq!(*rc, 9);
    drop(rc);
    assert_eq!(FREES.load(Ordering::SeqCst), 1);
}

#[test]
fn capacity_overflow_is_reported_without_allocating() {
    let _guard = reset();

    assert_eq!(
        Rc::<[u64]>::new_uninit_slice_in(usize::MAX, MOCK).err(),
        Some(ReserveError::CapacityOverflow)
    );
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0);
}
