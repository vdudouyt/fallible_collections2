//! Allocation-failure tests for `BTreeSet`.
//!
//! These complement the ported standard-library suite: every allocation point
//! must report `ReserveError`, preserve the tree invariants, and leave the set
//! usable. No operation may panic or abort.

use core::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use std::ops::Bound;

use fallible_collections2::btree_set::Entry;
use fallible_collections2::{Alloc, BTreeSet};

static TEST_LOCK: Mutex<()> = Mutex::new(());
/// The index (counting from zero) of the first allocation that must fail.
/// `usize::MAX` disables failures.
static FAIL_AT: AtomicUsize = AtomicUsize::new(usize::MAX);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
    let n = ALLOCS.fetch_add(1, Ordering::SeqCst);
    if n >= FAIL_AT.load(Ordering::SeqCst) {
        core::ptr::null_mut()
    } else {
        unsafe { libc::malloc(size) }
    }
}

unsafe extern "C" fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    let n = ALLOCS.fetch_add(1, Ordering::SeqCst);
    if n >= FAIL_AT.load(Ordering::SeqCst) {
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
    let guard = TEST_LOCK.lock().unwrap();
    ALLOCS.store(0, Ordering::SeqCst);
    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    guard
}

fn build(n: u32) -> BTreeSet<u32> {
    let mut set = BTreeSet::new_in(MOCK);
    for i in 0..n {
        set.insert(i).unwrap();
    }
    set
}

fn contents(set: &BTreeSet<u32>) -> Vec<u32> {
    set.iter().copied().collect()
}

#[test]
fn insert_failures_preserve_contents_and_invariants() {
    let _guard = reset();

    // A single insert may allocate at most one node per level plus the new
    // root. Offsets 0..=3 comfortably cover every allocation point of the
    // 200-element tree.
    for offset in 0..=3 {
        ALLOCS.store(0, Ordering::SeqCst);
        FAIL_AT.store(usize::MAX, Ordering::SeqCst);
        let mut set = BTreeSet::new_in(MOCK);
        let mut failures = 0;

        for i in 0..200u32 {
            let base = ALLOCS.load(Ordering::SeqCst);
            FAIL_AT.store(base + offset, Ordering::SeqCst);
            let result = set.insert(i);
            FAIL_AT.store(usize::MAX, Ordering::SeqCst);

            match result {
                Ok(true) => assert_eq!(set.len(), i as usize + 1),
                Ok(false) => panic!("unexpected duplicate"),
                Err(_) => {
                    failures += 1;
                    // The failed insert must leave the set exactly as before.
                    assert_eq!(set.len(), i as usize);
                    assert_eq!(contents(&set), (0..i).collect::<Vec<_>>());
                    assert!(!set.contains(&i));
                    set.__check_invariants();

                    // And the same set must still be usable.
                    assert!(set.insert(i).unwrap());
                }
            }
            set.__check_invariants();
        }

        for i in 0..200u32 {
            assert!(set.contains(&i));
        }
        // Offsets 0..=2 are the three possible node splits along a path in
        // this tree; offset 3 is beyond the maximum and must not fail.
        if offset <= 2 {
            assert!(failures > 0, "offset {offset} never failed");
        }
    }
}

#[test]
fn entry_or_insert_failure_is_reported() {
    let _guard = reset();
    // A vacant entry on an empty set needs a root node.
    let mut empty = BTreeSet::new_in(MOCK);
    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    assert!(empty.entry(2).or_insert().is_err());
    assert!(!empty.contains(&2));
    assert!(empty.is_empty());

    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    empty.entry(2).or_insert().unwrap();
    assert!(empty.contains(&2));
    empty.__check_invariants();

    // Occupied entries never allocate, so they must succeed even with the
    // allocator set to fail.
    FAIL_AT.store(0, Ordering::SeqCst);
    assert!(empty.entry(2).or_insert().is_ok());

    // Vacant-entry insertion failure is reported and leaves the set unchanged.
    // An empty set must allocate a root for any insertion.
    let mut empty2 = BTreeSet::new_in(MOCK);
    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    match empty2.entry(3) {
        Entry::Vacant(entry) => assert!(entry.insert().is_err()),
        Entry::Occupied(_) => unreachable!(),
    }
    assert!(!empty2.contains(&3));
    assert!(empty2.is_empty());
    empty2.__check_invariants();
}

#[test]
fn get_or_insert_failures_are_reported() {
    let _guard = reset();
    let mut empty = BTreeSet::new_in(MOCK);
    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    assert!(empty.get_or_insert(2).is_err());
    assert!(empty.is_empty());

    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    let mut empty_words = BTreeSet::new_in(MOCK);
    assert!(
        empty_words
            .get_or_insert_with("cat", str::to_owned)
            .is_err()
    );
    assert!(empty_words.is_empty());

    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    let mut numbers = BTreeSet::new_in(MOCK);
    assert_eq!(*numbers.get_or_insert(5).unwrap(), 5);
    let mut words = BTreeSet::new_in(MOCK);
    assert_eq!(
        *words.get_or_insert_with("cat", str::to_owned).unwrap(),
        "cat"
    );
    numbers.__check_invariants();
    words.__check_invariants();

    // Existing entries never allocate.
    FAIL_AT.store(0, Ordering::SeqCst);
    assert_eq!(*numbers.get_or_insert(5).unwrap(), 5);
    assert_eq!(
        *words.get_or_insert_with("cat", str::to_owned).unwrap(),
        "cat"
    );
}

#[test]
fn replace_failures_preserve_state() {
    let _guard = reset();

    // Replacing in an empty set must allocate its root.
    let mut empty = BTreeSet::new_in(MOCK);
    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    assert!(empty.replace(1).is_err());
    assert!(empty.is_empty());
    empty.__check_invariants();

    // Replacing an existing key never allocates.
    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    empty.replace(1).unwrap();
    FAIL_AT.store(0, Ordering::SeqCst);
    assert_eq!(empty.replace(1).unwrap(), Some(1));
    assert_eq!(empty.len(), 1);
    empty.__check_invariants();
}

#[test]
fn append_failure_leaves_valid_sets() {
    let _guard = reset();

    for offset in 0..=4 {
        ALLOCS.store(0, Ordering::SeqCst);
        FAIL_AT.store(usize::MAX, Ordering::SeqCst);
        let mut a = build(60);
        let mut b = BTreeSet::new_in(MOCK);
        for i in 0..60u32 {
            b.insert(100 + i).unwrap();
        }

        let base = ALLOCS.load(Ordering::SeqCst);
        FAIL_AT.store(base + offset, Ordering::SeqCst);
        let result = a.append(&mut b);
        FAIL_AT.store(usize::MAX, Ordering::SeqCst);

        a.__check_invariants();
        // Whatever happened to the tail of `b`, `a` must remain a valid set.
        assert_eq!(a.len(), a.iter().count());
        if result.is_ok() {
            assert_eq!(a.len(), 120);
        } else {
            assert!(!a.is_empty());
        }

        // The set stays usable after a failed append.
        a.insert(1000).unwrap();
        a.__check_invariants();
    }
}

#[test]
fn split_off_failure_keeps_left_intact() {
    let _guard = reset();

    for offset in 0..=4 {
        ALLOCS.store(0, Ordering::SeqCst);
        FAIL_AT.store(usize::MAX, Ordering::SeqCst);
        let mut set = build(100);
        let expected = contents(&set);

        let base = ALLOCS.load(Ordering::SeqCst);
        FAIL_AT.store(base + offset, Ordering::SeqCst);
        let result = set.split_off(&50);
        FAIL_AT.store(usize::MAX, Ordering::SeqCst);

        set.__check_invariants();
        match result {
            Ok(right) => {
                right.__check_invariants();
                assert_eq!(set.len() + right.len(), 100);
            }
            Err(_) => {
                // The pillar allocation happens before any mutation.
                assert_eq!(contents(&set), expected);
            }
        }
    }
}

#[test]
fn clone_in_failure_keeps_original() {
    let _guard = reset();
    let set = build(100);

    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    assert!(set.clone_in(MOCK).is_err());
    FAIL_AT.store(usize::MAX, Ordering::SeqCst);

    assert_eq!(set.len(), 100);
    set.__check_invariants();

    let clone = set.clone_in(MOCK).unwrap();
    assert_eq!(clone, set);
    clone.__check_invariants();
}

#[test]
fn from_iter_in_failure_is_reported() {
    let _guard = reset();

    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    let result = BTreeSet::from_iter_in(0..100u32, MOCK);
    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    assert!(result.is_err());

    let set = BTreeSet::from_iter_in(0..100u32, MOCK).unwrap();
    assert_eq!(set.len(), 100);
    set.__check_invariants();

    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    let arr: [u32; 100] = core::array::from_fn(|i| i as u32);
    let result = BTreeSet::from_array_in(arr, MOCK);
    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    assert!(result.is_err());

    let arr: [u32; 100] = core::array::from_fn(|i| i as u32);
    let set = BTreeSet::from_array_in(arr, MOCK).unwrap();
    assert_eq!(set.len(), 100);
    set.__check_invariants();
}

#[test]
fn extend_failure_keeps_valid_prefix() {
    let _guard = reset();

    let mut set = BTreeSet::new_in(MOCK);
    set.insert(0).unwrap();
    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    let result = set.extend(1..100u32);
    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    assert!(result.is_err());
    set.__check_invariants();
    assert!(set.len() < 100);

    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    set.extend(1..100u32).unwrap();
    assert_eq!(set.len(), 100);
    set.__check_invariants();
}

#[test]
fn remove_and_clear_do_not_allocate() {
    let _guard = reset();
    let mut set = build(100);

    FAIL_AT.store(ALLOCS.load(Ordering::SeqCst), Ordering::SeqCst);
    assert!(set.remove(&50));
    assert!(set.remove(&0));
    set.retain(|&k| k % 2 == 0);
    set.__check_invariants();
    set.clear();
    assert!(set.is_empty());

    // Insertion still reports failure, and works again afterwards.
    assert!(set.insert(1).is_err());
    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    set.insert(1).unwrap();
    assert!(set.contains(&1));
}

#[test]
fn cursor_insert_failure_restores_position() {
    let _guard = reset();
    let mut set = BTreeSet::new_in(MOCK);

    {
        let mut cursor = set.lower_bound_mut(Bound::Unbounded);
        let base = ALLOCS.load(Ordering::SeqCst);
        FAIL_AT.store(base, Ordering::SeqCst);
        assert!(unsafe { cursor.insert_after_unchecked(1) }.is_err());
        assert_eq!(cursor.peek_next(), None);
    }
    assert!(set.is_empty());

    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    let mut cursor = set.lower_bound_mut(Bound::Unbounded);
    unsafe { cursor.insert_after_unchecked(1).unwrap() };
    drop(cursor);
    assert!(set.contains(&1));
    set.__check_invariants();
}

#[test]
fn set_operations_fail_cleanly() {
    let _guard = reset();
    let a = build(50);
    let b = build(50);

    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    assert!(a.difference_in(&b, MOCK).is_err());
    assert!(a.intersection_in(&b, MOCK).is_err());
    assert!(a.symmetric_difference_in(&b, MOCK).is_err());
    assert!(a.union_in(&b, MOCK).is_err());
    FAIL_AT.store(usize::MAX, Ordering::SeqCst);

    a.__check_invariants();
    b.__check_invariants();
    assert_eq!(a.len(), 50);
    assert_eq!(b.len(), 50);
}

#[test]
fn ranges_never_panic_or_allocate() {
    let _guard = reset();
    let set = build(10);

    FAIL_AT.store(ALLOCS.load(Ordering::SeqCst), Ordering::SeqCst);
    assert!(set.range(2..5).is_ok());
    assert!(set.range(5..2).is_err());
    assert!(
        set.range((Bound::Excluded(&3), Bound::Excluded(&3)))
            .is_err()
    );
    assert!(set.lower_bound(Bound::Included(&3)).peek_next().is_some());
    assert!(set.upper_bound(Bound::Unbounded).peek_prev().is_some());
    set.__check_invariants();
}
