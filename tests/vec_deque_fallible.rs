//! Allocation-failure behavior for `VecDeque`.
//!
//! Every allocating operation must report failure through `ReserveError` and
//! leave the deque usable and unchanged.

use core::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use fallible_collections2::vec_deque::{Error as DequeError, IndexError, RangeError};
use fallible_collections2::{Alloc, ReserveError, VecDeque};

static TEST_LOCK: Mutex<()> = Mutex::new(());
static FAIL_NEXT: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static FREES: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
    ALLOCS.fetch_add(1, Ordering::SeqCst);
    if FAIL_NEXT.load(Ordering::SeqCst) {
        core::ptr::null_mut()
    } else {
        unsafe { libc::malloc(size) }
    }
}

unsafe extern "C" fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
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
    FAIL_NEXT.store(false, Ordering::SeqCst);
    guard
}

fn deque_with(data: &[i32]) -> VecDeque<i32> {
    let mut d = VecDeque::new_in(MOCK);
    d.extend(data.iter().copied()).unwrap();
    d
}

#[test]
fn push_back_failure_leaves_deque_unchanged() {
    let _guard = reset();
    let mut d = deque_with(&[1, 2, 3, 4]);
    assert_eq!(d.len(), d.capacity());
    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(d.push_back(5), Err(ReserveError::AllocationFailed));
    assert_eq!(d, [1, 2, 3, 4]);

    FAIL_NEXT.store(false, Ordering::SeqCst);
    d.push_back(5).unwrap();
    assert_eq!(d, [1, 2, 3, 4, 5]);
}

#[test]
fn push_front_failure_leaves_deque_unchanged() {
    let _guard = reset();
    let mut d = deque_with(&[1, 2, 3, 4]);
    assert_eq!(d.len(), d.capacity());
    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(d.push_front(0), Err(ReserveError::AllocationFailed));
    assert_eq!(d, [1, 2, 3, 4]);
}

#[test]
fn reserve_failure_preserves_wrapped_contents() {
    let _guard = reset();
    // Produce a wrapped layout.
    let mut d = VecDeque::with_capacity_in(4, MOCK).unwrap();
    d.extend([1, 2, 3]).unwrap();
    assert_eq!(d.pop_front(), Some(1));
    d.push_back(4).unwrap();
    assert_eq!(d, [2, 3, 4]);
    let cap = d.capacity();

    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(d.reserve(100), Err(ReserveError::AllocationFailed));
    assert_eq!(d, [2, 3, 4]);
    assert_eq!(d.capacity(), cap);

    FAIL_NEXT.store(false, Ordering::SeqCst);
    d.reserve(100).unwrap();
    assert!(d.capacity() >= 103);
    assert_eq!(d, [2, 3, 4]);
}

#[test]
fn reserve_exact_failure_preserves_contents() {
    let _guard = reset();
    let mut d = deque_with(&[1, 2, 3]);
    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(d.reserve_exact(100), Err(ReserveError::AllocationFailed));
    assert_eq!(d, [1, 2, 3]);
}

#[test]
fn with_capacity_failure_is_reported() {
    let _guard = reset();
    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(
        VecDeque::<u64>::with_capacity_in(10, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
}

#[test]
fn capacity_overflow_is_reported() {
    let _guard = reset();
    assert_eq!(
        VecDeque::<u64>::with_capacity_in(usize::MAX, MOCK).err(),
        Some(ReserveError::CapacityOverflow)
    );
    // No allocation should have been attempted.
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0);

    let mut d = VecDeque::<u64>::new_in(MOCK);
    assert_eq!(d.reserve(usize::MAX), Err(ReserveError::CapacityOverflow));
}

#[test]
fn split_off_failure_leaves_original_intact() {
    let _guard = reset();
    let mut d = deque_with(&[1, 2, 3, 4, 5]);
    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(
        d.split_off(2).err(),
        Some(DequeError::Reserve(ReserveError::AllocationFailed))
    );
    assert_eq!(d, [1, 2, 3, 4, 5]);
}

#[test]
fn splice_failure_leaves_deque_intact() {
    let _guard = reset();
    let mut d = deque_with(&[1, 2, 3, 4, 5]);
    FAIL_NEXT.store(true, Ordering::SeqCst);
    let res = d.splice(1..3, [7, 8, 9, 10]);
    assert_eq!(
        res.err(),
        Some(DequeError::Reserve(ReserveError::AllocationFailed))
    );
    assert_eq!(d, [1, 2, 3, 4, 5]);
}

#[test]
fn shrink_failure_preserves_contents_and_capacity() {
    let _guard = reset();
    let mut d = VecDeque::<u32>::with_capacity_in(100, MOCK).unwrap();
    d.extend([1, 2, 3]).unwrap();
    let cap = d.capacity();

    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(d.shrink_to_fit(), Err(ReserveError::AllocationFailed));
    assert_eq!(d, [1, 2, 3]);
    assert_eq!(d.capacity(), cap);
}

#[test]
fn shrink_failure_preserves_wrapped_layout() {
    let _guard = reset();
    let mut d = VecDeque::with_capacity_in(8, MOCK).unwrap();
    d.extend(0..6).unwrap();
    for _ in 0..3 {
        d.pop_front();
    }
    d.extend(3..6).unwrap();
    assert_eq!(d, [3, 4, 5, 3, 4, 5]);
    let cap = d.capacity();

    FAIL_NEXT.store(true, Ordering::SeqCst);
    assert_eq!(d.shrink_to_fit(), Err(ReserveError::AllocationFailed));
    assert_eq!(d, [3, 4, 5, 3, 4, 5]);
    assert_eq!(d.capacity(), cap);

    FAIL_NEXT.store(false, Ordering::SeqCst);
    d.shrink_to_fit().unwrap();
    assert_eq!(d, [3, 4, 5, 3, 4, 5]);
}

#[test]
fn zst_never_allocates() {
    let _guard = reset();
    let mut d = VecDeque::<()>::with_capacity_in(usize::MAX, MOCK).unwrap();
    assert_eq!(d.capacity(), usize::MAX);
    for _ in 0..10_000 {
        d.push_back(()).unwrap();
    }
    assert_eq!(d.len(), 10_000);
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0);

    drop(d);
    assert_eq!(FREES.load(Ordering::SeqCst), 0);
}

#[test]
fn shrink_failure_is_returned_not_unwound() {
    let _guard = reset();

    let mut d = VecDeque::with_capacity_in(20, MOCK).unwrap();
    d.extend(0..10).unwrap();
    assert!(d.capacity() > d.len());

    FAIL_NEXT.store(true, Ordering::SeqCst);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| d.shrink_to_fit()));
    assert!(result.is_ok(), "allocation failure must not unwind");
    assert_eq!(result.unwrap(), Err(ReserveError::AllocationFailed));
    assert_eq!(
        d.iter().copied().collect::<std::vec::Vec<_>>(),
        (0..10).collect::<std::vec::Vec<_>>()
    );
}

#[test]
fn index_errors_are_returned_not_unwound() {
    let _guard = reset();
    let mut d = deque_with(&[1, 2, 3]);

    // Insertion allows `index == len` only.
    assert_eq!(
        d.insert(4, 9),
        Err(DequeError::Index(IndexError::OutOfBounds))
    );
    assert_eq!(
        d.insert_mut(usize::MAX, 9),
        Err(DequeError::Index(IndexError::OutOfBounds))
    );
    assert_eq!(
        d.split_off(4),
        Err(DequeError::Index(IndexError::OutOfBounds))
    );
    assert_eq!(d.swap(0, 3), Err(IndexError::OutOfBounds));
    assert_eq!(d.swap(3, 0), Err(IndexError::OutOfBounds));
    assert_eq!(d.rotate_left(4), Err(IndexError::OutOfBounds));
    assert_eq!(d.rotate_right(4), Err(IndexError::OutOfBounds));

    // Non-panicking `Option` accessors.
    assert_eq!(d.get(3), None);
    assert_eq!(d.get_mut(3), None);
    assert_eq!(d.remove(3), None);
    assert_eq!(d.swap_remove_front(3), None);
    assert_eq!(d.swap_remove_back(3), None);

    // Nothing changed.
    assert_eq!(d, [1, 2, 3]);

    // The test-only head setter is fallible too.
    assert_eq!(
        d.__set_head_for_test(0),
        Err(IndexError::OutOfBounds),
        "the deque must be empty"
    );
    d.clear();
    d.__set_head_for_test(0).unwrap();
    assert_eq!(
        d.__set_head_for_test(usize::MAX),
        Err(IndexError::OutOfBounds),
        "head must not exceed capacity"
    );
    d.__set_head_for_test(0).unwrap();
}

#[test]
fn range_errors_are_returned_not_unwound() {
    let _guard = reset();
    let mut d = deque_with(&[1, 2, 3]);

    assert_eq!(d.range(2..4).err(), Some(RangeError::EndOutOfBounds));
    assert_eq!(d.range(2..1).err(), Some(RangeError::StartGreaterThanEnd));
    assert_eq!(d.range_mut(2..4).err(), Some(RangeError::EndOutOfBounds));
    assert_eq!(d.drain(2..4).err(), Some(RangeError::EndOutOfBounds));
    assert_eq!(
        d.extract_if(2..4, |_| true).err(),
        Some(RangeError::EndOutOfBounds)
    );
    assert_eq!(d.truncate_to_range(2..4), Err(RangeError::EndOutOfBounds));
    assert_eq!(
        d.extend_from_within(2..4),
        Err(DequeError::Range(RangeError::EndOutOfBounds))
    );
    assert_eq!(
        d.prepend_from_within(2..4),
        Err(DequeError::Range(RangeError::EndOutOfBounds))
    );
    assert_eq!(
        d.splice(2..4, [9]).err(),
        Some(DequeError::Range(RangeError::EndOutOfBounds))
    );

    // An overflowing bound is reported, not panicked on.
    assert_eq!(d.range(0..=usize::MAX).err(), Some(RangeError::Overflow));
    assert_eq!(
        d.range((
            core::ops::Bound::Excluded(usize::MAX),
            core::ops::Bound::Unbounded
        ))
        .err(),
        Some(RangeError::Overflow)
    );

    // Nothing changed.
    assert_eq!(d, [1, 2, 3]);
}
