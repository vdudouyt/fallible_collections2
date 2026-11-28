//! Allocation-failure tests for `BinaryHeap`.
//!
//! Each test serializes on a mutex, installs an allocator that can be made to
//! fail, and checks that the operation returns [`ReserveError`] instead of
//! panicking or aborting, and that the heap invariant is preserved.

use core::ffi::c_void;
use std::fmt::Debug;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use fallible_collections2::binary_heap::PeekMut;
use fallible_collections2::{Alloc, BinaryHeap, ReserveError};

static TEST_LOCK: Mutex<()> = Mutex::new(());
static FAIL_NEXT: AtomicBool = AtomicBool::new(false);
/// `usize::MAX` disables budget-based failure. Any other value is the number
/// of allocations that are still allowed to succeed.
static BUDGET: AtomicUsize = AtomicUsize::new(usize::MAX);

const NEVER: usize = usize::MAX;

fn should_fail() -> bool {
    if FAIL_NEXT.load(Ordering::SeqCst) {
        return true;
    }
    loop {
        let n = BUDGET.load(Ordering::SeqCst);
        if n == NEVER {
            return false;
        }
        if n == 0 {
            return true;
        }
        if BUDGET
            .compare_exchange(n, n - 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return false;
        }
    }
}

unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
    if should_fail() {
        core::ptr::null_mut()
    } else {
        unsafe { libc::malloc(size) }
    }
}

unsafe extern "C" fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    if should_fail() {
        core::ptr::null_mut()
    } else {
        unsafe { libc::realloc(ptr, size) }
    }
}

unsafe extern "C" fn free(ptr: *mut c_void) {
    unsafe { libc::free(ptr) }
}

const MOCK: Alloc = Alloc::new(malloc, realloc, free);

fn reset() -> std::sync::MutexGuard<'static, ()> {
    let guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    FAIL_NEXT.store(false, Ordering::SeqCst);
    BUDGET.store(NEVER, Ordering::SeqCst);
    guard
}

fn fail_next() {
    FAIL_NEXT.store(true, Ordering::SeqCst);
}

fn allow_all() {
    FAIL_NEXT.store(false, Ordering::SeqCst);
    BUDGET.store(NEVER, Ordering::SeqCst);
}

/// Allows `n` allocations to succeed, then fails every later one.
fn allow(n: usize) {
    FAIL_NEXT.store(false, Ordering::SeqCst);
    BUDGET.store(n, Ordering::SeqCst);
}

fn assert_max_heap<T: Ord + Debug>(heap: &BinaryHeap<T>) {
    let data = heap.as_slice();
    for i in 1..data.len() {
        assert!(
            data[(i - 1) / 2] >= data[i],
            "heap invariant violated at index {i}: {data:?}"
        );
    }
}

fn new_heap<T>() -> BinaryHeap<T> {
    BinaryHeap::new_in(MOCK)
}

fn heap_from<T: Ord>(items: impl IntoIterator<Item = T>) -> BinaryHeap<T> {
    BinaryHeap::from_iter_in(items, MOCK).unwrap()
}

#[test]
fn with_capacity_failure() {
    let _guard = reset();
    fail_next();
    assert_eq!(
        BinaryHeap::<u64>::with_capacity_in(16, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );

    // Zero capacity never allocates, even when the allocator is failing.
    let mut heap = BinaryHeap::<u64>::with_capacity_in(0, MOCK).unwrap();
    assert_eq!(heap.capacity(), 0);
    assert!(heap.is_empty());
    allow_all();
    heap.push(1).unwrap();
}

#[test]
fn push_failure_leaves_heap_empty() {
    let _guard = reset();
    fail_next();

    let mut heap = new_heap::<u64>();
    assert_eq!(heap.push(1), Err(ReserveError::AllocationFailed));
    assert!(heap.is_empty());
    assert_eq!(heap.capacity(), 0);
    assert!(heap.peek().is_none());

    // Once the allocator recovers the same heap can be used again.
    allow_all();
    heap.push(7).unwrap();
    assert_eq!(heap.peek(), Some(&7));
}

#[test]
fn push_realloc_failure_preserves_existing_elements() {
    let _guard = reset();
    let mut heap = BinaryHeap::<i32>::with_capacity_in(2, MOCK).unwrap();
    heap.push(1).unwrap();
    heap.push(2).unwrap();
    assert_eq!(heap.len(), 2);
    assert_eq!(heap.capacity(), 2);

    fail_next();
    assert_eq!(heap.push(9), Err(ReserveError::AllocationFailed));
    assert_eq!(heap.len(), 2);
    assert_eq!(heap.capacity(), 2);
    assert_eq!(heap.peek(), Some(&2));
    assert_max_heap(&heap);

    allow_all();
    heap.push(9).unwrap();
    assert_eq!(heap.into_sorted_vec(), [1, 2, 9]);
}

#[test]
fn reserve_failure_preserves_contents() {
    let _guard = reset();
    let mut heap = heap_from([3, 1, 4, 2]);
    let capacity = heap.capacity();

    fail_next();
    assert_eq!(heap.reserve(1000), Err(ReserveError::AllocationFailed));
    assert_eq!(heap.as_slice().len(), 4);
    assert_eq!(heap.capacity(), capacity);
    assert_max_heap(&heap);

    fail_next();
    assert_eq!(
        heap.reserve_exact(1000),
        Err(ReserveError::AllocationFailed)
    );
    assert_eq!(heap.as_slice().len(), 4);
    assert_max_heap(&heap);
}

#[test]
fn shrink_failure_preserves_contents() {
    let _guard = reset();
    let mut heap = BinaryHeap::<i32>::with_capacity_in(8, MOCK).unwrap();
    for value in [3, 1, 4, 2] {
        heap.push(value).unwrap();
    }
    let capacity = heap.capacity();

    fail_next();
    assert_eq!(heap.shrink_to_fit(), Err(ReserveError::AllocationFailed));
    assert_eq!(heap.capacity(), capacity);
    assert_max_heap(&heap);

    fail_next();
    assert_eq!(heap.shrink_to(3), Err(ReserveError::AllocationFailed));
    assert_eq!(heap.capacity(), capacity);
    assert_max_heap(&heap);
}

#[test]
fn extend_failure_restores_heap() {
    let _guard = reset();
    let mut heap = BinaryHeap::<i32>::with_capacity_in(4, MOCK).unwrap();
    for value in [3, 1, 4, 2] {
        heap.push(value).unwrap();
    }

    // The array has an exact size hint, so `Vec::extend` reserves up front and
    // this fails before any element is appended.
    fail_next();
    assert_eq!(
        heap.extend([5, 6, 7, 8]),
        Err(ReserveError::AllocationFailed)
    );
    assert_eq!(heap.len(), 4);
    assert_max_heap(&heap);

    // Now allow the first reallocation (4 -> 8) but fail the next one
    // (8 -> 16). Four new elements fit in the first growth, so the failure
    // happens after a partial append. The `RebuildOnDrop` guard must restore
    // the heap invariant.
    allow_all();
    let mut next = 5;
    let iter = std::iter::from_fn(move || {
        if next <= 12 {
            let value = next;
            next += 1;
            Some(value)
        } else {
            None
        }
    });
    allow(1);
    assert_eq!(heap.extend(iter), Err(ReserveError::AllocationFailed));
    assert_eq!(heap.len(), 8);
    assert_max_heap(&heap);

    allow_all();
    heap.push(99).unwrap();
    assert_eq!(heap.peek(), Some(&99));
    assert_max_heap(&heap);
}

#[test]
fn from_iter_failure() {
    let _guard = reset();
    fail_next();
    assert_eq!(
        BinaryHeap::<i32>::from_iter_in([1, 2, 3], MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
}

#[test]
fn from_array_failure() {
    let _guard = reset();
    fail_next();
    assert_eq!(
        BinaryHeap::<i32>::from_array_in([1, 2, 3], MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
}

#[test]
fn clone_failure_preserves_original() {
    let _guard = reset();
    let heap = heap_from([3, 1, 4, 2]);

    fail_next();
    assert_eq!(
        heap.clone_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(heap.len(), 4);
    assert_max_heap(&heap);

    allow_all();
    let cloned = heap.clone_in(MOCK).unwrap();
    assert_eq!(cloned.into_sorted_vec(), [1, 2, 3, 4]);
}

#[test]
fn clone_from_failure_leaves_valid_heap() {
    let _guard = reset();
    let source = heap_from([1, 2, 3, 4, 5, 6, 7, 8]);
    let mut destination = BinaryHeap::<i32>::with_capacity_in(4, MOCK).unwrap();
    for value in [10, 20, 30, 40] {
        destination.push(value).unwrap();
    }

    fail_next();
    assert_eq!(
        destination.clone_from_in(&source, MOCK),
        Err(ReserveError::AllocationFailed)
    );
    assert_max_heap(&destination);
    assert!(destination.len() <= source.len());

    allow_all();
    destination.clone_from_in(&source, MOCK).unwrap();
    assert_eq!(destination.into_sorted_vec(), [1, 2, 3, 4, 5, 6, 7, 8]);
}

#[test]
fn append_failure_preserves_both_heaps() {
    let _guard = reset();
    let mut a = BinaryHeap::<i32>::with_capacity_in(3, MOCK).unwrap();
    let mut b = BinaryHeap::<i32>::with_capacity_in(3, MOCK).unwrap();
    for value in [1, 2, 3] {
        a.push(value).unwrap();
    }
    for value in [4, 5, 6] {
        b.push(value).unwrap();
    }

    fail_next();
    assert_eq!(a.append(&mut b), Err(ReserveError::AllocationFailed));
    assert_max_heap(&a);
    assert_max_heap(&b);
    assert_eq!(a.len() + b.len(), 6);
    assert_eq!(a.len(), 3);
    assert_eq!(b.len(), 3);

    allow_all();
    a.append(&mut b).unwrap();
    assert!(b.is_empty());
    assert_eq!(a.into_sorted_vec(), [1, 2, 3, 4, 5, 6]);
}

#[test]
fn append_failure_after_swap_preserves_both_heaps() {
    let _guard = reset();
    // `a` is smaller, so `append` swaps the two heaps before growing.
    let mut a = BinaryHeap::<i32>::with_capacity_in(2, MOCK).unwrap();
    let mut b = BinaryHeap::<i32>::with_capacity_in(3, MOCK).unwrap();
    for value in [1, 2] {
        a.push(value).unwrap();
    }
    for value in [4, 5, 6] {
        b.push(value).unwrap();
    }

    fail_next();
    assert_eq!(a.append(&mut b), Err(ReserveError::AllocationFailed));
    // The contents may have been exchanged by the size optimization, but both
    // values must still be valid max-heaps with the same union.
    assert_max_heap(&a);
    assert_max_heap(&b);
    let mut all = a.as_slice().to_vec();
    all.extend_from_slice(b.as_slice());
    all.sort();
    assert_eq!(all, [1, 2, 4, 5, 6]);

    allow_all();
    a.append(&mut b).unwrap();
    assert!(b.is_empty());
    assert_eq!(a.into_sorted_vec(), [1, 2, 4, 5, 6]);
}

#[test]
fn peek_mut_still_works_after_failed_push() {
    let _guard = reset();
    let mut heap = BinaryHeap::<i32>::with_capacity_in(2, MOCK).unwrap();
    heap.push(1).unwrap();
    heap.push(2).unwrap();

    fail_next();
    assert_eq!(heap.push(100), Err(ReserveError::AllocationFailed));

    allow_all();
    let mut top = heap.peek_mut().unwrap();
    *top = 0;
    assert_eq!(PeekMut::pop(top), 0);
    assert_eq!(heap.into_sorted_vec(), [1]);
}

#[test]
fn zst_heap_never_allocates() {
    let _guard = reset();
    fail_next();

    // Pushing a ZST never calls the allocator, even while it is failing.
    let mut heap = new_heap::<()>();
    for _ in 0..100 {
        heap.push(()).unwrap();
    }
    assert_eq!(heap.len(), 100);
    assert_eq!(heap.pop(), Some(()));
    assert_eq!(heap.len(), 99);
}
