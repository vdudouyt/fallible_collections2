//! Allocation-failure tests for `HashSet`.
//!
//! These complement the ported standard-library suite: they verify that every
//! fallible operation reports an exhausted allocator and leaves the set in a
//! usable, unchanged state.

use core::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use fallible_collections2::hash_set::GetOrInsertError;
use fallible_collections2::{Alloc, HashSet, ReserveError};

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

fn fail_next() {
    FAIL_NEXT.store(true, Ordering::SeqCst);
}

fn recover() {
    FAIL_NEXT.store(false, Ordering::SeqCst);
}

#[test]
fn insert_failure_leaves_set_unchanged() {
    let _guard = reset();
    fail_next();

    let mut set = HashSet::<u64>::new_in(MOCK);
    assert_eq!(set.insert(1), Err(ReserveError::AllocationFailed));
    assert!(set.is_empty());
    assert_eq!(set.capacity(), 0);

    recover();
    assert_eq!(set.insert(7), Ok(true));
    assert!(set.contains(&7));
}

#[test]
fn growth_failure_preserves_contents() {
    let _guard = reset();

    let mut set = HashSet::<u32>::new_in(MOCK);
    for i in 0..3 {
        assert_eq!(set.insert(i), Ok(true));
    }
    // A four-bucket table holds three elements, so the next insert must grow.
    let capacity = set.capacity();
    assert_eq!(set.len(), 3);

    fail_next();
    assert_eq!(set.insert(3), Err(ReserveError::AllocationFailed));
    assert_eq!(set.len(), 3);
    assert_eq!(set.capacity(), capacity);
    for i in 0..3 {
        assert!(set.contains(&i));
    }
    assert!(!set.contains(&3));

    recover();
    assert_eq!(set.insert(3), Ok(true));
    assert!(set.contains(&3));
}

#[test]
fn reserve_failure_preserves_contents() {
    let _guard = reset();

    let mut set = HashSet::<u32>::new_in(MOCK);
    for i in 0..4 {
        set.insert(i).unwrap();
    }
    let capacity = set.capacity();

    fail_next();
    assert_eq!(set.reserve(1000), Err(ReserveError::AllocationFailed));
    assert_eq!(set.len(), 4);
    assert_eq!(set.capacity(), capacity);
    for i in 0..4 {
        assert!(set.contains(&i));
    }

    recover();
    set.reserve(1000).unwrap();
    assert!(set.capacity() >= 1004);
    for i in 0..4 {
        assert!(set.contains(&i));
    }
}

#[test]
fn shrink_failure_preserves_contents() {
    let _guard = reset();

    let mut set = HashSet::<u32>::with_capacity_in(100, MOCK).unwrap();
    for i in 0..3 {
        set.insert(i).unwrap();
    }
    let capacity = set.capacity();

    fail_next();
    assert_eq!(set.shrink_to_fit(), Err(ReserveError::AllocationFailed));
    assert_eq!(set.len(), 3);
    assert_eq!(set.capacity(), capacity);
    for i in 0..3 {
        assert!(set.contains(&i));
    }
}

#[test]
fn capacity_overflow_is_reported() {
    let _guard = reset();

    assert_eq!(
        HashSet::<u64>::with_capacity_in(usize::MAX, MOCK).err(),
        Some(ReserveError::CapacityOverflow)
    );
    // No allocation should have been attempted.
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0);

    let mut set = HashSet::<u64>::new_in(MOCK);
    assert_eq!(set.reserve(usize::MAX), Err(ReserveError::CapacityOverflow));

    set.insert(1).unwrap();
    assert_eq!(set.reserve(usize::MAX), Err(ReserveError::CapacityOverflow));
    assert!(set.contains(&1));
}

#[test]
fn entry_and_get_or_insert_failures_are_reported() {
    let _guard = reset();

    let mut set = HashSet::<u64>::new_in(MOCK);
    fail_next();
    assert_eq!(set.entry(1).err(), Some(ReserveError::AllocationFailed));
    assert!(set.is_empty());

    fail_next();
    assert_eq!(
        set.get_or_insert(2).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert!(set.is_empty());

    fail_next();
    assert!(matches!(
        set.get_or_insert_with(&3, |&v| v).err(),
        Some(GetOrInsertError::Reserve(ReserveError::AllocationFailed))
    ));
    assert!(set.is_empty());

    recover();
    assert_eq!(set.get_or_insert(4).unwrap(), &4);
    assert_eq!(set.get_or_insert(4).unwrap(), &4);
    assert_eq!(set.len(), 1);
}

#[test]
fn lookups_and_existing_entry_do_not_allocate() {
    let _guard = reset();

    let mut set = HashSet::<u32>::with_capacity_in(3, MOCK).unwrap();
    for i in 0..3 {
        set.insert(i).unwrap();
    }

    fail_next();
    // All of these hit existing entries and must succeed without allocating.
    assert!(set.contains(&1));
    assert_eq!(set.get(&2), Some(&2));
    let entry = set.entry(1).unwrap();
    match entry {
        fallible_collections2::hash_set::Entry::Occupied(entry) => {
            assert_eq!(entry.get(), &1)
        }
        fallible_collections2::hash_set::Entry::Vacant(_) => panic!("1 is present"),
    }
    assert_eq!(set.get_or_insert(2).unwrap(), &2);
    assert_eq!(set.len(), 3);
}

#[test]
fn replace_failure_is_reported() {
    let _guard = reset();

    let mut set = HashSet::<u64>::new_in(MOCK);
    fail_next();
    assert_eq!(set.replace(1), Err(ReserveError::AllocationFailed));
    assert!(set.is_empty());

    recover();
    assert_eq!(set.replace(1), Ok(None));
    assert_eq!(set.replace(1), Ok(Some(1)));
    assert_eq!(set.len(), 1);
}

#[test]
fn extend_failure_before_iteration_preserves_contents() {
    let _guard = reset();

    let mut set = HashSet::<u32>::with_capacity_in(3, MOCK).unwrap();
    for i in 0..3 {
        set.insert(i).unwrap();
    }

    fail_next();
    assert_eq!(set.extend([3, 4]), Err(ReserveError::AllocationFailed));
    assert_eq!(set.len(), 3);
    for i in 0..3 {
        assert!(set.contains(&i));
    }

    recover();
    set.extend([3, 4]).unwrap();
    assert_eq!(set.len(), 5);
}

#[test]
fn clone_in_failure_preserves_original() {
    let _guard = reset();

    let mut set = HashSet::<u32>::new_in(MOCK);
    for i in 0..4 {
        set.insert(i).unwrap();
    }

    fail_next();
    assert_eq!(
        set.clone_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(set.len(), 4);
    for i in 0..4 {
        assert!(set.contains(&i));
    }

    recover();
    let copy = set.clone_in(MOCK).unwrap();
    assert_eq!(copy, set);
}

#[test]
fn drop_frees_the_bucket_allocation() {
    let _guard = reset();

    let mut set = HashSet::<u32>::new_in(MOCK);
    for i in 0..10 {
        set.insert(i).unwrap();
    }
    let frees_before = FREES.load(Ordering::SeqCst);
    drop(set);
    assert_eq!(FREES.load(Ordering::SeqCst), frees_before + 1);
}

#[test]
fn drain_keeps_allocation_and_set_is_reusable() {
    let _guard = reset();

    let mut set = HashSet::<u32>::with_capacity_in(16, MOCK).unwrap();
    for i in 0..10 {
        set.insert(i).unwrap();
    }
    let capacity = set.capacity();

    let drained = set.drain().collect::<std::vec::Vec<_>>();
    assert_eq!(drained.len(), 10);
    assert_eq!(set.capacity(), capacity);
    assert!(set.is_empty());

    for i in 0..10 {
        set.insert(i).unwrap();
    }
    assert_eq!(set.len(), 10);
}
