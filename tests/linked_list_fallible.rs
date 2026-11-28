//! Allocation-failure tests for `LinkedList`.
//!
//! The standard-library suite never fails an allocation. These tests use a
//! mock `Alloc` that can fail a scheduled `malloc` call, and assert that every
//! allocating operation returns [`ReserveError::AllocationFailed`], leaves
//! the list in a consistent state, and neither panics nor aborts.
//!
//! The mock's counters are thread-local, so these tests can run in parallel.

use core::cell::Cell;
use core::ffi::c_void;

use fallible_collections2::{Alloc, LinkedList, ListError, ReserveError};

thread_local! {
    /// Number of allocation attempts (successful or failed).
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
    static FREES: Cell<usize> = const { Cell::new(0) };
    /// Number of live allocations: incremented on success, decremented on free.
    static LIVE: Cell<usize> = const { Cell::new(0) };
    /// Allocation index that should return null, if any.
    static FAIL_AT: Cell<Option<usize>> = const { Cell::new(None) };
}

fn reset() {
    ALLOCS.with(|c| c.set(0));
    FREES.with(|c| c.set(0));
    LIVE.with(|c| c.set(0));
    FAIL_AT.with(|c| c.set(None));
}

fn fail_next() {
    let next = ALLOCS.with(Cell::get);
    FAIL_AT.with(|c| c.set(Some(next)));
}

/// Fails the `k`th allocation from now (0 = the next one).
fn fail_after(k: usize) {
    let at = ALLOCS.with(Cell::get) + k;
    FAIL_AT.with(|c| c.set(Some(at)));
}

fn allow_allocations() {
    FAIL_AT.with(|c| c.set(None));
}

fn allocs() -> usize {
    ALLOCS.with(Cell::get)
}

fn frees() -> usize {
    FREES.with(Cell::get)
}

fn live() -> usize {
    LIVE.with(Cell::get)
}

unsafe extern "C" fn mock_malloc(size: usize) -> *mut c_void {
    let index = ALLOCS.with(|c| {
        let index = c.get();
        c.set(index + 1);
        index
    });
    if FAIL_AT.with(Cell::get) == Some(index) {
        core::ptr::null_mut()
    } else {
        // SAFETY: `size` is passed through from the caller as required by the
        // `Alloc` contract.
        let ptr = unsafe { libc::malloc(size) };
        if !ptr.is_null() {
            LIVE.with(|c| c.set(c.get() + 1));
        }
        ptr
    }
}

unsafe extern "C" fn mock_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    // LinkedList never reallocates, but a correct allocator must still honor
    // the failure schedule.
    if FAIL_AT.with(Cell::get) == Some(allocs()) {
        return core::ptr::null_mut();
    }
    // SAFETY: the pointer and size come from the caller.
    unsafe { libc::realloc(ptr, size) }
}

unsafe extern "C" fn mock_free(ptr: *mut c_void) {
    if !ptr.is_null() {
        FREES.with(|c| c.set(c.get() + 1));
        LIVE.with(|c| c.set(c.get() - 1));
    }
    // SAFETY: the pointer comes from `mock_malloc`/`mock_realloc`.
    unsafe { libc::free(ptr) }
}

const MOCK: Alloc = Alloc::new(mock_malloc, mock_realloc, mock_free);

fn list_from<T: Clone>(v: &[T]) -> LinkedList<T> {
    LinkedList::from_iter_in(v.iter().cloned(), MOCK).unwrap()
}

fn check_links<T>(list: &LinkedList<T>) {
    assert!(list.__check_links(), "inconsistent LinkedList links");
}

fn contents<T: Clone>(list: &LinkedList<T>) -> Vec<T> {
    list.iter().cloned().collect()
}

#[test]
fn push_front_failure_leaves_list_unchanged() {
    reset();
    let mut list = list_from(&[2, 3]);
    check_links(&list);

    fail_next();
    assert_eq!(list.push_front(1), Err(ReserveError::AllocationFailed));
    assert_eq!(contents(&list), [2, 3]);
    assert_eq!(list.len(), 2);
    check_links(&list);

    // The list is still usable after the failure.
    list.push_front(1).unwrap();
    assert_eq!(contents(&list), [1, 2, 3]);
    check_links(&list);
}

#[test]
fn push_back_failure_leaves_list_unchanged() {
    reset();
    let mut list = list_from(&[1, 2]);

    fail_next();
    assert_eq!(list.push_back(3), Err(ReserveError::AllocationFailed));
    assert_eq!(contents(&list), [1, 2]);
    check_links(&list);

    list.push_back(3).unwrap();
    assert_eq!(contents(&list), [1, 2, 3]);
}

#[test]
fn push_mut_failure_leaves_list_unchanged() {
    reset();
    let mut list = list_from(&[1, 2]);

    fail_next();
    assert_eq!(
        list.push_front_mut(0).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(contents(&list), [1, 2]);

    fail_next();
    assert_eq!(
        list.push_back_mut(3).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(contents(&list), [1, 2]);
    check_links(&list);

    *list.push_front_mut(0).unwrap() += 10;
    *list.push_back_mut(3).unwrap() += 10;
    assert_eq!(contents(&list), [10, 1, 2, 13]);
}

#[test]
fn cursor_insert_failure_leaves_list_and_cursor_unchanged() {
    reset();
    let mut list = list_from(&[1, 2, 3]);
    let mut cursor = list.cursor_front_mut();
    cursor.move_next();
    assert_eq!(cursor.index(), Some(1));

    fail_next();
    assert_eq!(cursor.insert_after(10), Err(ReserveError::AllocationFailed));
    assert_eq!(cursor.index(), Some(1));
    assert_eq!(cursor.current(), Some(&mut 2));

    fail_next();
    assert_eq!(
        cursor.insert_before(20),
        Err(ReserveError::AllocationFailed)
    );
    assert_eq!(cursor.index(), Some(1));
    assert_eq!(cursor.current(), Some(&mut 2));
    drop(cursor);

    assert_eq!(contents(&list), [1, 2, 3]);
    check_links(&list);
}

#[test]
fn cursor_push_failure_leaves_list_unchanged() {
    reset();
    let mut list = list_from(&[1, 2]);
    let mut cursor = list.cursor_front_mut();

    fail_next();
    assert_eq!(cursor.push_front(0), Err(ReserveError::AllocationFailed));
    fail_next();
    assert_eq!(cursor.push_back(3), Err(ReserveError::AllocationFailed));
    drop(cursor);

    assert_eq!(contents(&list), [1, 2]);
    check_links(&list);
}

#[test]
fn extend_partial_failure_preserves_prefix() {
    reset();
    let mut list = LinkedList::<u32>::new_in(MOCK);
    list.push_back(10).unwrap();

    // Let two of the five new elements succeed, then fail the third.
    fail_after(2);
    assert_eq!(list.extend(0..5), Err(ReserveError::AllocationFailed));
    assert_eq!(contents(&list), [10, 0, 1]);
    assert_eq!(list.len(), 3);
    check_links(&list);

    // All later allocations succeed because the failure index is in the past.
    list.extend(2..5).unwrap();
    assert_eq!(contents(&list), [10, 0, 1, 2, 3, 4]);
    check_links(&list);
}

#[test]
fn from_iter_in_failure_does_not_leak() {
    reset();
    fail_after(2);
    let result = LinkedList::<u32>::from_iter_in(0..10, MOCK);
    assert_eq!(result.err(), Some(ReserveError::AllocationFailed));
    // The partial list built by `from_iter_in` was dropped; every successful
    // node allocation must have been freed.
    assert_eq!(frees(), 2);
    assert_eq!(live(), 0);

    let list = LinkedList::<u32>::from_iter_in(0..10, MOCK).unwrap();
    assert_eq!(contents(&list), (0..10).collect::<Vec<_>>());
    drop(list);
    assert_eq!(live(), 0);
}

#[test]
fn from_array_in_failure_reports_error() {
    reset();
    fail_next();
    assert_eq!(
        LinkedList::from_array_in([1u32, 2, 3], MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(frees(), 0);
    assert_eq!(live(), 0);
}

#[test]
fn clone_in_failure_preserves_source_and_frees_partial_clone() {
    reset();
    let source = list_from(&[1, 2, 3, 4]);

    fail_after(1);
    assert_eq!(
        source.clone_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(contents(&source), [1, 2, 3, 4]);
    check_links(&source);
    // One node was allocated for the partial clone and then freed.
    assert_eq!(frees(), 1);

    let clone = source.clone_in(MOCK).unwrap();
    assert_eq!(contents(&clone), [1, 2, 3, 4]);
    check_links(&clone);
    drop(clone);
    drop(source);
    assert_eq!(live(), 0);
}

#[test]
fn clone_from_in_failure_leaves_consistent_prefix() {
    reset();
    let mut list = list_from(&[1u32, 2]);
    let source = list_from(&[9, 8, 7, 6]);

    fail_after(1);
    assert_eq!(
        list.clone_from_in(&source),
        Err(ReserveError::AllocationFailed)
    );
    // Existing elements were cloned, one extra node was added, then the next
    // allocation failed. The list must still be internally consistent.
    check_links(&list);
    assert!(list.len() >= 2);

    list.clone_from_in(&source).unwrap();
    assert_eq!(contents(&list), [9, 8, 7, 6]);
    check_links(&list);
}

#[test]
fn non_allocating_operations_do_not_call_the_allocator() {
    reset();
    let mut list = list_from(&[1, 2, 3, 4]);
    let allocations = allocs();

    fail_next(); // Would fail the next allocation, if there were one.
    assert_eq!(list.pop_front(), Some(1));
    assert_eq!(list.pop_back(), Some(4));
    check_links(&list);

    let other = list.split_off(1).unwrap();
    check_links(&list);
    check_links(&other);
    assert_eq!(allocs(), allocations);

    let mut other = other;
    list.append(&mut other).unwrap();
    assert_eq!(contents(&list), [2, 3]);
    assert_eq!(allocs(), allocations);

    let mut cursor = list.cursor_front_mut();
    let single = cursor.remove_current_as_list().unwrap();
    drop(cursor);
    assert_eq!(contents(&list), [3]);
    assert_eq!(contents(&single), [2]);
    assert_eq!(allocs(), allocations);

    let extracted = list.extract_if(|_| true).collect::<Vec<_>>();
    assert_eq!(extracted, [3]);
    assert_eq!(allocs(), allocations);

    list.clear();
    drop(single);
    assert_eq!(allocs(), allocations);
    assert_eq!(frees(), allocations);
    assert_eq!(live(), 0);
}

#[test]
fn overaligned_node_failure_is_reported_and_state_is_consistent() {
    #[repr(align(256))]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Aligned(u64);

    reset();
    let mut list = LinkedList::new_in(MOCK);
    list.push_back(Aligned(1)).unwrap();

    fail_next();
    assert_eq!(
        list.push_back(Aligned(2)),
        Err(ReserveError::AllocationFailed)
    );
    assert_eq!(contents(&list), [Aligned(1)]);
    check_links(&list);

    list.push_back(Aligned(2)).unwrap();
    assert_eq!(contents(&list), [Aligned(1), Aligned(2)]);
    drop(list);
    assert_eq!(live(), 0);
}

#[test]
fn zst_elements_still_allocate_nodes_and_report_failure() {
    reset();
    let mut list = LinkedList::new_in(MOCK);
    list.push_back(()).unwrap();
    list.push_back(()).unwrap();
    assert_eq!(allocs(), 2);

    fail_next();
    assert_eq!(list.push_back(()), Err(ReserveError::AllocationFailed));
    assert_eq!(list.len(), 2);

    drop(list);
    assert_eq!(live(), 0);
}

#[test]
fn every_allocating_operation_reports_allocation_failed() {
    reset();
    let mut list = LinkedList::<u32>::new_in(MOCK);

    fail_next();
    assert_eq!(list.push_front(1), Err(ReserveError::AllocationFailed));

    fail_next();
    assert_eq!(list.push_back(1), Err(ReserveError::AllocationFailed));

    fail_next();
    assert_eq!(
        list.push_front_mut(1).err(),
        Some(ReserveError::AllocationFailed)
    );

    fail_next();
    assert_eq!(
        list.push_back_mut(1).err(),
        Some(ReserveError::AllocationFailed)
    );

    fail_next();
    assert_eq!(
        LinkedList::<u32>::from_iter_in([1, 2], MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );

    // Cloning an empty list does not allocate, so it succeeds even while the
    // next allocation would fail.
    let empty = LinkedList::<u32>::new_in(MOCK);
    fail_next();
    assert_eq!(empty.clone_in(MOCK).err(), None);
    drop(empty);

    allow_allocations();
    let source = LinkedList::from_iter_in([1u32], MOCK).unwrap();
    fail_next();
    assert_eq!(
        source.clone_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    drop(source);
    assert_eq!(live(), 0);
}

#[test]
fn split_off_bounds_error_is_not_an_allocation_error() {
    reset();
    let mut list = list_from(&[1, 2, 3]);
    let allocations = allocs();
    assert_eq!(list.split_off(999), Err(ListError::OutOfBounds));
    assert_eq!(allocs(), allocations);
    assert_eq!(contents(&list), [1, 2, 3]);
}
