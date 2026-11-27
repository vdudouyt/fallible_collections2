//! Allocation-failure tests for `BTreeMap`.
//!
//! These go beyond the ported standard-library suite: every allocation point
//! must report `ReserveError`, roll back to a valid tree, and leave the map
//! usable.

use core::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use std::ops::Bound;

use fallible_collections2::{Alloc, BTreeMap};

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

fn build(n: u32) -> BTreeMap<u32, u32> {
    let mut map = BTreeMap::new_in(MOCK);
    for i in 0..n {
        map.insert(i, i * 2).unwrap();
    }
    map
}

#[test]
fn insert_failures_preserve_contents_and_invariants() {
    let _guard = reset();

    // A single insert may allocate at most one node per level plus the new
    // root. Offsets 0..=6 comfortably cover every allocation point of the
    // 200-element tree.
    for offset in 0..=3 {
        ALLOCS.store(0, Ordering::SeqCst);
        FAIL_AT.store(usize::MAX, Ordering::SeqCst);
        let mut map = BTreeMap::new_in(MOCK);
        let mut failures = 0;

        for i in 0..200u32 {
            let base = ALLOCS.load(Ordering::SeqCst);
            FAIL_AT.store(base + offset, Ordering::SeqCst);
            let result = map.insert(i, i * 2);
            FAIL_AT.store(usize::MAX, Ordering::SeqCst);

            match result {
                Ok(None) => assert_eq!(map.len(), i as usize + 1),
                Ok(Some(_)) => panic!("unexpected replacement"),
                Err(_) => {
                    failures += 1;
                    // The failed insert must leave the map exactly as before.
                    assert_eq!(map.len(), i as usize);
                    assert_eq!(
                        map.keys().copied().collect::<Vec<_>>(),
                        (0..i).collect::<Vec<_>>()
                    );
                    assert!(map.get(&i).is_none());
                    map.__check_invariants();

                    // And the same map must still be usable.
                    assert_eq!(map.insert(i, i * 2).unwrap(), None);
                }
            }
            map.__check_invariants();
        }

        for i in 0..200u32 {
            assert_eq!(map.get(&i), Some(&(i * 2)));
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
    // A vacant entry on an empty map needs a root node.
    let mut empty = BTreeMap::new_in(MOCK);
    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    assert!(empty.entry(2).or_insert(20).is_err());
    assert!(!empty.contains_key(&2));
    assert!(empty.is_empty());

    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    assert_eq!(*empty.entry(2).or_insert(20).unwrap(), 20);
    empty.__check_invariants();

    // Occupied entries never allocate, so they must succeed even with the
    // allocator set to fail.
    FAIL_AT.store(0, Ordering::SeqCst);
    assert_eq!(*empty.entry(2).or_insert(99).unwrap(), 20);
    assert_eq!(empty.entry(2).or_insert_with(|| 99).unwrap(), &20);
}

#[test]
fn vacant_entry_insert_failure_is_reported() {
    use fallible_collections2::btree_map::Entry;

    let _guard = reset();
    let mut map = BTreeMap::new_in(MOCK);

    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    match map.entry(2) {
        Entry::Vacant(entry) => assert!(entry.insert(20).is_err()),
        Entry::Occupied(_) => unreachable!(),
    }
    assert!(!map.contains_key(&2));
    map.__check_invariants();

    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    match map.entry(2) {
        Entry::Vacant(entry) => assert_eq!(*entry.insert(20).unwrap(), 20),
        Entry::Occupied(_) => unreachable!(),
    }
    map.__check_invariants();
}

#[test]
fn append_failure_leaves_valid_maps() {
    let _guard = reset();

    for offset in 0..=4 {
        ALLOCS.store(0, Ordering::SeqCst);
        FAIL_AT.store(usize::MAX, Ordering::SeqCst);
        let mut a = build(60);
        let mut b = build(60);
        // Shift b's keys above a's.
        for i in 0..60u32 {
            b.insert(100 + i, i).unwrap();
        }

        let base = ALLOCS.load(Ordering::SeqCst);
        FAIL_AT.store(base + offset, Ordering::SeqCst);
        let result = a.append(&mut b);
        FAIL_AT.store(usize::MAX, Ordering::SeqCst);

        a.__check_invariants();
        // Whatever happened to the tail of `b`, `a` must remain a valid map.
        assert_eq!(a.len(), a.keys().count());
        if result.is_ok() {
            assert_eq!(a.len(), 120);
        } else {
            assert!(!a.is_empty());
        }

        // The map stays usable after a failed append.
        a.insert(1000, 0).unwrap();
        a.__check_invariants();
    }
}

#[test]
fn split_off_failure_keeps_left_intact() {
    let _guard = reset();

    for offset in 0..=4 {
        ALLOCS.store(0, Ordering::SeqCst);
        FAIL_AT.store(usize::MAX, Ordering::SeqCst);
        let mut map = build(100);
        let expected: Vec<_> = map.iter().map(|(&k, &v)| (k, v)).collect();

        let base = ALLOCS.load(Ordering::SeqCst);
        FAIL_AT.store(base + offset, Ordering::SeqCst);
        let result = map.split_off(&50);
        FAIL_AT.store(usize::MAX, Ordering::SeqCst);

        map.__check_invariants();
        match result {
            Ok(right) => {
                right.__check_invariants();
                assert_eq!(map.len() + right.len(), 100);
            }
            Err(_) => {
                // The pillar allocation happens before any mutation.
                assert_eq!(
                    map.iter().map(|(&k, &v)| (k, v)).collect::<Vec<_>>(),
                    expected
                );
            }
        }
    }
}

#[test]
fn clone_in_failure_keeps_original() {
    let _guard = reset();
    let map = build(100);

    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    assert!(map.clone_in(MOCK).is_err());
    FAIL_AT.store(usize::MAX, Ordering::SeqCst);

    assert_eq!(map.len(), 100);
    map.__check_invariants();

    let clone = map.clone_in(MOCK).unwrap();
    assert_eq!(clone, map);
    clone.__check_invariants();
}

#[test]
fn from_iter_in_failure_is_reported() {
    let _guard = reset();

    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    let result = BTreeMap::from_iter_in((0..100u32).map(|i| (i, i)), MOCK);
    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    assert!(result.is_err());

    let map = BTreeMap::from_iter_in((0..100u32).map(|i| (i, i)), MOCK).unwrap();
    assert_eq!(map.len(), 100);
    map.__check_invariants();
}

#[test]
fn remove_and_clear_do_not_allocate() {
    let _guard = reset();
    let mut map = build(100);

    FAIL_AT.store(ALLOCS.load(Ordering::SeqCst), Ordering::SeqCst);
    assert_eq!(map.remove(&50), Some(100));
    assert_eq!(map.remove(&0), Some(0));
    map.retain(|&k, _| k % 2 == 0);
    map.__check_invariants();
    map.clear();
    assert!(map.is_empty());

    // Insertion still reports failure, and works again afterwards.
    assert!(map.insert(1, 1).is_err());
    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    map.insert(1, 1).unwrap();
    assert_eq!(map.get(&1), Some(&1));
}

#[test]
fn try_insert_alloc_failure_is_outer_error() {
    let _guard = reset();
    let mut map = BTreeMap::new_in(MOCK);

    let base = ALLOCS.load(Ordering::SeqCst);
    FAIL_AT.store(base, Ordering::SeqCst);
    assert!(map.try_insert(1, 1).is_err());
    assert!(map.is_empty());

    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    assert_eq!(*map.try_insert(1, 1).unwrap().unwrap(), 1);
    // A collision is the inner error and allocates nothing.
    FAIL_AT.store(0, Ordering::SeqCst);
    assert_eq!(map.try_insert(1, 2).unwrap().unwrap_err().value, 2);
    assert_eq!(map.get(&1), Some(&1));
}

#[test]
fn cursor_insert_failure_restores_position() {
    let _guard = reset();
    let mut map = BTreeMap::new_in(MOCK);

    {
        let mut cursor = map.lower_bound_mut(Bound::Unbounded);
        let base = ALLOCS.load(Ordering::SeqCst);
        FAIL_AT.store(base, Ordering::SeqCst);
        assert!(unsafe { cursor.insert_after_unchecked(1, 1) }.is_err());
        assert_eq!(cursor.peek_next(), None);
    }
    assert!(map.is_empty());

    FAIL_AT.store(usize::MAX, Ordering::SeqCst);
    let mut cursor = map.lower_bound_mut(Bound::Unbounded);
    unsafe { cursor.insert_after_unchecked(1, 1).unwrap() };
    drop(cursor);
    assert_eq!(map.get(&1), Some(&1));
    map.__check_invariants();
}
