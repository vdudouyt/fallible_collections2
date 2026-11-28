//! Tests for the fallible `HashSet` port.
//!
//! The bulk of this file is adapted from
//! `library/std/src/collections/hash/set/tests.rs` in Rust 1.99.0. Compared to
//! the standard-library tests, constructors and allocating methods are made
//! fallible (`.unwrap()` where the test does not exercise exhaustion), and the
//! infallible `Default`/`From`/`FromIterator`/`Extend` traits are replaced by
//! `with_hasher_in`, `from_array_in`, `from_iter_in`, and `extend`/`extend_ref`.
//! See `hash_set_EXCLUSIONS.md` for the adaptations and disabled items.

use std::hash::{Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use fallible_collections2::hash_set::{Entry, GetOrInsertError, OccupiedEntry, VacantEntry};
use fallible_collections2::{Alloc, HashSet, RandomState};

const A: Alloc = Alloc::SYSTEM;

#[test]
fn test_zero_capacities() {
    type HS = HashSet<i32>;

    let s = HS::new_in(A);
    assert_eq!(s.capacity(), 0);

    // `HashSet::default()` is not available: this crate has no unallocated
    // constructor that could choose an allocator for you.
    let s = HS::with_hasher_in(RandomState::new(), A);
    assert_eq!(s.capacity(), 0);

    let s = HS::with_capacity_in(0, A).unwrap();
    assert_eq!(s.capacity(), 0);

    let s = HS::with_capacity_and_hasher_in(0, RandomState::new(), A).unwrap();
    assert_eq!(s.capacity(), 0);

    let mut s = HS::new_in(A);
    s.insert(1).unwrap();
    s.insert(2).unwrap();
    s.remove(&1);
    s.remove(&2);
    s.shrink_to_fit().unwrap();
    assert_eq!(s.capacity(), 0);

    let mut s = HS::new_in(A);
    s.reserve(0).unwrap();
    assert_eq!(s.capacity(), 0);
}

#[test]
fn test_disjoint() {
    let mut xs = HashSet::new_in(A);
    let mut ys = HashSet::new_in(A);
    assert!(xs.is_disjoint(&ys));
    assert!(ys.is_disjoint(&xs));
    assert!(xs.insert(5).unwrap());
    assert!(ys.insert(11).unwrap());
    assert!(xs.is_disjoint(&ys));
    assert!(ys.is_disjoint(&xs));
    assert!(xs.insert(7).unwrap());
    assert!(xs.insert(19).unwrap());
    assert!(xs.insert(4).unwrap());
    assert!(ys.insert(2).unwrap());
    assert!(ys.insert(-11).unwrap());
    assert!(xs.is_disjoint(&ys));
    assert!(ys.is_disjoint(&xs));
    assert!(ys.insert(7).unwrap());
    assert!(!xs.is_disjoint(&ys));
    assert!(!ys.is_disjoint(&xs));
}

#[test]
fn test_subset_and_superset() {
    let mut a = HashSet::new_in(A);
    assert!(a.insert(0).unwrap());
    assert!(a.insert(5).unwrap());
    assert!(a.insert(11).unwrap());
    assert!(a.insert(7).unwrap());

    let mut b = HashSet::new_in(A);
    assert!(b.insert(0).unwrap());
    assert!(b.insert(7).unwrap());
    assert!(b.insert(19).unwrap());
    assert!(b.insert(250).unwrap());
    assert!(b.insert(11).unwrap());
    assert!(b.insert(200).unwrap());

    assert!(!a.is_subset(&b));
    assert!(!a.is_superset(&b));
    assert!(!b.is_subset(&a));
    assert!(!b.is_superset(&a));

    assert!(b.insert(5).unwrap());

    assert!(a.is_subset(&b));
    assert!(!a.is_superset(&b));
    assert!(!b.is_subset(&a));
    assert!(b.is_superset(&a));
}

#[test]
fn test_iterate() {
    let mut a = HashSet::new_in(A);
    for i in 0..32 {
        assert!(a.insert(i).unwrap());
    }
    let mut observed: u32 = 0;
    for k in &a {
        observed |= 1 << *k;
    }
    assert_eq!(observed, 0xFFFF_FFFF);
}

#[test]
fn test_intersection() {
    let mut a = HashSet::new_in(A);
    let mut b = HashSet::new_in(A);
    assert!(a.intersection(&b).next().is_none());

    assert!(a.insert(11).unwrap());
    assert!(a.insert(1).unwrap());
    assert!(a.insert(3).unwrap());
    assert!(a.insert(77).unwrap());
    assert!(a.insert(103).unwrap());
    assert!(a.insert(5).unwrap());
    assert!(a.insert(-5).unwrap());

    assert!(b.insert(2).unwrap());
    assert!(b.insert(11).unwrap());
    assert!(b.insert(77).unwrap());
    assert!(b.insert(-9).unwrap());
    assert!(b.insert(-42).unwrap());
    assert!(b.insert(5).unwrap());
    assert!(b.insert(3).unwrap());

    let mut i = 0;
    let expected = [3, 5, 11, 77];
    for x in a.intersection(&b) {
        assert!(expected.contains(x));
        i += 1
    }
    assert_eq!(i, expected.len());

    assert!(a.insert(9).unwrap()); // make a bigger than b

    i = 0;
    for x in a.intersection(&b) {
        assert!(expected.contains(x));
        i += 1
    }
    assert_eq!(i, expected.len());

    i = 0;
    for x in b.intersection(&a) {
        assert!(expected.contains(x));
        i += 1
    }
    assert_eq!(i, expected.len());
}

#[test]
fn test_difference() {
    let mut a = HashSet::new_in(A);
    let mut b = HashSet::new_in(A);

    assert!(a.insert(1).unwrap());
    assert!(a.insert(3).unwrap());
    assert!(a.insert(5).unwrap());
    assert!(a.insert(9).unwrap());
    assert!(a.insert(11).unwrap());

    assert!(b.insert(3).unwrap());
    assert!(b.insert(9).unwrap());

    let mut i = 0;
    let expected = [1, 5, 11];
    for x in a.difference(&b) {
        assert!(expected.contains(x));
        i += 1
    }
    assert_eq!(i, expected.len());
}

#[test]
fn test_symmetric_difference() {
    let mut a = HashSet::new_in(A);
    let mut b = HashSet::new_in(A);

    assert!(a.insert(1).unwrap());
    assert!(a.insert(3).unwrap());
    assert!(a.insert(5).unwrap());
    assert!(a.insert(9).unwrap());
    assert!(a.insert(11).unwrap());

    assert!(b.insert(-2).unwrap());
    assert!(b.insert(3).unwrap());
    assert!(b.insert(9).unwrap());
    assert!(b.insert(14).unwrap());
    assert!(b.insert(22).unwrap());

    let mut i = 0;
    let expected = [-2, 1, 5, 11, 14, 22];
    for x in a.symmetric_difference(&b) {
        assert!(expected.contains(x));
        i += 1
    }
    assert_eq!(i, expected.len());
}

#[test]
fn test_union() {
    let mut a = HashSet::new_in(A);
    let mut b = HashSet::new_in(A);
    assert!(a.union(&b).next().is_none());
    assert!(b.union(&a).next().is_none());

    assert!(a.insert(1).unwrap());
    assert!(a.insert(3).unwrap());
    assert!(a.insert(11).unwrap());
    assert!(a.insert(16).unwrap());
    assert!(a.insert(19).unwrap());
    assert!(a.insert(24).unwrap());

    assert!(b.insert(-2).unwrap());
    assert!(b.insert(1).unwrap());
    assert!(b.insert(5).unwrap());
    assert!(b.insert(9).unwrap());
    assert!(b.insert(13).unwrap());
    assert!(b.insert(19).unwrap());

    let mut i = 0;
    let expected = [-2, 1, 3, 5, 9, 11, 13, 16, 19, 24];
    for x in a.union(&b) {
        assert!(expected.contains(x));
        i += 1
    }
    assert_eq!(i, expected.len());

    assert!(a.insert(9).unwrap()); // make a bigger than b
    assert!(a.insert(5).unwrap());

    i = 0;
    for x in a.union(&b) {
        assert!(expected.contains(x));
        i += 1
    }
    assert_eq!(i, expected.len());

    i = 0;
    for x in b.union(&a) {
        assert!(expected.contains(x));
        i += 1
    }
    assert_eq!(i, expected.len());
}

#[test]
fn test_from_iter() {
    let xs = [1, 2, 2, 3, 4, 5, 6, 7, 8, 9];

    let set = HashSet::from_iter_in(xs.iter().cloned(), A).unwrap();

    for x in &xs {
        assert!(set.contains(x));
    }

    assert_eq!(set.iter().len(), xs.len() - 1);
}

#[test]
fn test_move_iter() {
    let hs = {
        let mut hs = HashSet::new_in(A);

        hs.insert('a').unwrap();
        hs.insert('b').unwrap();

        hs
    };

    let v = hs.into_iter().collect::<Vec<char>>();
    assert!(v == ['a', 'b'] || v == ['b', 'a']);
}

#[test]
fn test_eq() {
    // These constants once happened to expose a bug in insert().
    // I'm keeping them around to prevent a regression.
    let mut s1 = HashSet::new_in(A);

    s1.insert(1).unwrap();
    s1.insert(2).unwrap();
    s1.insert(3).unwrap();

    let mut s2 = HashSet::new_in(A);

    s2.insert(1).unwrap();
    s2.insert(2).unwrap();

    assert!(s1 != s2);

    s2.insert(3).unwrap();

    assert_eq!(s1, s2);
}

#[test]
fn test_show() {
    let mut set = HashSet::new_in(A);
    let empty = HashSet::<i32>::new_in(A);

    set.insert(1).unwrap();
    set.insert(2).unwrap();

    let set_str = format!("{set:?}");

    assert!(set_str == "{1, 2}" || set_str == "{2, 1}");
    assert_eq!(format!("{empty:?}"), "{}");
}

#[test]
fn test_trivial_drain() {
    let mut s = HashSet::<i32>::new_in(A);
    for _ in s.drain() {}
    assert!(s.is_empty());
    drop(s);

    let mut s = HashSet::<i32>::new_in(A);
    drop(s.drain());
    assert!(s.is_empty());
}

#[test]
#[allow(clippy::never_loop)]
fn test_drain() {
    let mut s = HashSet::from_iter_in(1..100, A).unwrap();

    // try this a bunch of times to make sure we don't screw up internal state.
    for _ in 0..20 {
        assert_eq!(s.len(), 99);

        {
            let mut last_i = 0;
            let mut d = s.drain();
            for (i, x) in d.by_ref().take(50).enumerate() {
                last_i = i;
                assert!(x != 0);
            }
            assert_eq!(last_i, 49);
        }

        for _ in &s {
            panic!("s should be empty!");
        }

        // reset to try again.
        s.extend(1..100).unwrap();
    }
}

#[test]
fn test_replace() {
    use std::hash;

    #[derive(Debug)]
    struct Foo(&'static str, #[allow(dead_code)] i32);

    impl PartialEq for Foo {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    impl Eq for Foo {}

    impl hash::Hash for Foo {
        fn hash<H: hash::Hasher>(&self, h: &mut H) {
            self.0.hash(h);
        }
    }

    let mut s = HashSet::new_in(A);
    assert_eq!(s.replace(Foo("a", 1)).unwrap(), None);
    assert_eq!(s.len(), 1);
    assert_eq!(s.replace(Foo("a", 2)).unwrap(), Some(Foo("a", 1)));
    assert_eq!(s.len(), 1);

    let mut it = s.iter();
    assert_eq!(it.next(), Some(&Foo("a", 2)));
    assert_eq!(it.next(), None);
}

#[test]
fn test_extend_ref() {
    let mut a = HashSet::new_in(A);
    a.insert(1).unwrap();

    a.extend_ref(&[2, 3, 4]).unwrap();

    assert_eq!(a.len(), 4);
    assert!(a.contains(&1));
    assert!(a.contains(&2));
    assert!(a.contains(&3));
    assert!(a.contains(&4));

    let mut b = HashSet::new_in(A);
    b.insert(5).unwrap();
    b.insert(6).unwrap();

    a.extend_ref(&b).unwrap();

    assert_eq!(a.len(), 6);
    assert!(a.contains(&1));
    assert!(a.contains(&2));
    assert!(a.contains(&3));
    assert!(a.contains(&4));
    assert!(a.contains(&5));
    assert!(a.contains(&6));
}

#[test]
fn test_retain() {
    let xs = [1, 2, 3, 4, 5, 6];
    let mut set = HashSet::from_iter_in(xs.iter().cloned(), A).unwrap();
    set.retain(|&k| k % 2 == 0);
    assert_eq!(set.len(), 3);
    assert!(set.contains(&2));
    assert!(set.contains(&4));
    assert!(set.contains(&6));
}

#[test]
fn test_extract_if_empty() {
    let mut set: HashSet<i32> = HashSet::new_in(A);
    let extracted: Vec<_> = set
        .extract_if(|_| unreachable!("there's nothing to decide on"))
        .collect();

    assert!(extracted.is_empty());
    assert!(set.is_empty());
}

#[test]
fn test_extract_if_partial_drop_retains_rest() {
    let mut set: HashSet<i32, ConstBuild> = HashSet::with_hasher_in(ConstBuild(0), A);
    for value in 0..20 {
        set.insert(value).unwrap();
    }

    let extracted: Vec<_> = set.extract_if(|value| value % 2 == 0).take(3).collect();
    assert_eq!(extracted.len(), 3);
    assert_eq!(set.len(), 17);

    // Everything not yielded is still present, including even values whose
    // turn had not yet come.
    assert_eq!(set.iter().filter(|value| *value % 2 == 0).count(), 7);
    for value in 0..20 {
        if !extracted.contains(&value) && value % 2 == 1 {
            assert!(set.contains(&value), "missing odd {value}");
        }
    }

    // The set remains fully usable after the partial extraction.
    for value in 0..20 {
        set.insert(value).unwrap();
    }
    assert_eq!(set.len(), 20);
}

#[test]
fn test_extract_if_consuming_nothing() {
    let mut set = HashSet::from_iter_in(0..3, A).unwrap();
    let extracted: Vec<_> = set.extract_if(|_| false).collect();

    assert!(extracted.is_empty());
    assert_eq!(set, HashSet::from_array_in([0, 1, 2], A).unwrap());
}

#[test]
fn test_extract_if_consuming_all() {
    let mut set = HashSet::from_iter_in(0..3, A).unwrap();
    let mut extracted: Vec<_> = set.extract_if(|_| true).collect();
    extracted.sort_unstable();

    assert_eq!(extracted, vec![0, 1, 2]);
    assert!(set.is_empty());
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn test_extract_if_drop_panic_leak() {
    static PREDS: AtomicU32 = AtomicU32::new(0);
    static DROPS: AtomicU32 = AtomicU32::new(0);

    #[derive(PartialEq, Eq, PartialOrd, Hash)]
    struct D(i32);
    impl Drop for D {
        fn drop(&mut self) {
            if DROPS.fetch_add(1, Ordering::SeqCst) == 1 {
                panic!("panic in `drop`");
            }
        }
    }

    let mut set = HashSet::from_iter_in((0..3).map(D), A).unwrap();

    catch_unwind(move || {
        set.extract_if(|_| {
            PREDS.fetch_add(1, Ordering::SeqCst);
            true
        })
        .for_each(drop)
    })
    .ok();

    assert_eq!(PREDS.load(Ordering::SeqCst), 2);
    assert_eq!(DROPS.load(Ordering::SeqCst), 3);
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn test_extract_if_pred_panic_leak() {
    static PREDS: AtomicU32 = AtomicU32::new(0);
    static DROPS: AtomicU32 = AtomicU32::new(0);

    #[derive(PartialEq, Eq, PartialOrd, Hash)]
    struct D;
    impl Drop for D {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::SeqCst);
        }
    }

    let mut set = HashSet::from_iter_in((0..3).map(|_| D), A).unwrap();

    catch_unwind(AssertUnwindSafe(|| {
        set.extract_if(|_| match PREDS.fetch_add(1, Ordering::SeqCst) {
            0 => true,
            _ => panic!(),
        })
        .for_each(drop)
    }))
    .ok();

    assert_eq!(PREDS.load(Ordering::SeqCst), 1);
    assert_eq!(DROPS.load(Ordering::SeqCst), 3);
    assert_eq!(set.len(), 0);
}

#[test]
fn from_array() {
    let set = HashSet::from_array_in([1, 2, 3, 4], A).unwrap();
    let unordered_duplicates = HashSet::from_array_in([4, 1, 4, 3, 2], A).unwrap();
    assert_eq!(set, unordered_duplicates);

    // This next line must infer the hasher type parameter.
    // If you make a change that causes this line to no longer infer,
    // that's a problem!
    let _must_not_require_type_annotation = HashSet::from_array_in([1, 2], A).unwrap();
}

#[test]
fn const_with_hasher() {
    const X: HashSet<(), ()> = HashSet::with_hasher_in((), A);
    // `Default::default()` is not implemented (there is no default allocator);
    // construct the empty set directly instead.
    const Y: HashSet<(), ()> = HashSet::with_hasher_in((), A);
    assert_eq!(X.len(), 0);
    assert_eq!(Y.len(), 0);
}

#[test]
fn test_insert_does_not_overwrite_the_value() {
    let first_value = Arc::new(17);
    let second_value = Arc::new(17);

    let mut set = HashSet::new_in(A);
    let inserted = set.insert(first_value.clone()).unwrap();
    assert!(inserted);

    let inserted = set.insert(second_value).unwrap();
    assert!(!inserted);

    assert!(
        Arc::ptr_eq(set.iter().next().unwrap(), &first_value),
        "Insert must not overwrite the value, so the contained value pointer \
            must be the same as first value pointer we inserted"
    );
}

// ---------------------------------------------------------------------------
// Additional tests for API surface not covered by the std set tests.
// ---------------------------------------------------------------------------

#[test]
fn entry_api_occupied_and_vacant() {
    let mut set = HashSet::from_array_in([1, 2, 3], A).unwrap();

    match set.entry(2).unwrap() {
        Entry::Occupied(entry) => assert_eq!(entry.get(), &2),
        Entry::Vacant(_) => panic!("2 is present"),
    }

    let occupied: OccupiedEntry<'_, i32, _> = set.entry(100).unwrap().insert();
    assert_eq!(occupied.get(), &100);
    assert_eq!(set.len(), 4);

    {
        let vacant: VacantEntry<'_, i32, _> = match set.entry(200).unwrap() {
            Entry::Vacant(entry) => entry,
            Entry::Occupied(_) => panic!("200 is absent"),
        };
        assert_eq!(vacant.get(), &200);
    }

    let vacant = set.entry(200).unwrap();
    assert_eq!(vacant.get(), &200);
    vacant.or_insert();
    assert!(set.contains(&200));

    if let Entry::Occupied(entry) = set.entry(200).unwrap() {
        assert_eq!(entry.remove(), 200);
    }
    assert!(!set.contains(&200));
}

#[test]
fn get_or_insert_family() {
    let mut set = HashSet::new_in(A);

    assert_eq!(set.get_or_insert(7).unwrap(), &7);
    assert_eq!(set.get_or_insert(7).unwrap(), &7);
    assert_eq!(set.len(), 1);

    let value = set.get_or_insert_with(&8, |&v| v).unwrap();
    assert_eq!(value, &8);
    assert!(set.contains(&8));
    assert_eq!(set.len(), 2);
}

#[test]
fn get_or_insert_with_mismatch_is_an_error() {
    let mut set = HashSet::from_array_in([1, 2, 3], A).unwrap();

    // A closure that does not produce a value equal to the query must not
    // insert, and must report the mismatch instead of panicking (the std
    // implementation asserts here).
    let err = set.get_or_insert_with(&9, |_| 10).unwrap_err();
    assert!(matches!(err, GetOrInsertError::KeyMismatch));
    assert_eq!(set, HashSet::from_array_in([1, 2, 3], A).unwrap());

    // The error also renders without panicking.
    assert_eq!(err.to_string(), "new value is not equal to the query");

    // A matching closure still inserts normally afterwards.
    assert_eq!(set.get_or_insert_with(&9, |_| 9).unwrap(), &9);
    assert_eq!(set.len(), 4);
}

#[test]
fn clone_and_extend_in() {
    let mut original = HashSet::from_array_in([1, 2, 3], A).unwrap();
    let mut cloned = original.clone_in(A).unwrap();
    assert_eq!(original, cloned);

    cloned.extend([4, 5, 5]).unwrap();
    assert_eq!(cloned.len(), 5);
    assert_eq!(original.len(), 3);

    original.extend_ref(&[3, 4]).unwrap();
    assert_eq!(original.len(), 4);
}

#[test]
fn shrink_to_keeps_minimum() {
    let mut set = HashSet::with_capacity_in(100, A).unwrap();
    assert!(set.capacity() >= 100);
    set.insert(1).unwrap();
    set.shrink_to(10).unwrap();
    assert!(set.capacity() >= 10);
    assert!(set.contains(&1));
    set.shrink_to_fit().unwrap();
    assert!(set.capacity() >= 1);
}

#[test]
fn reuse_after_remove_all_and_shrink() {
    let mut set = HashSet::with_capacity_in(64, A).unwrap();
    for i in 0..30 {
        set.insert(i).unwrap();
    }
    for i in 0..30 {
        assert!(set.remove(&i));
    }
    assert!(set.is_empty());
    set.shrink_to_fit().unwrap();
    assert_eq!(set.capacity(), 0);
    for i in 0..50 {
        set.insert(i).unwrap();
    }
    assert_eq!(set.len(), 50);
}

#[test]
fn into_iter_and_drain_respect_drops() {
    use std::sync::atomic::AtomicUsize;

    static DROPS: AtomicUsize = AtomicUsize::new(0);

    #[derive(PartialEq, Eq, Hash)]
    struct D(u32);
    impl Drop for D {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::SeqCst);
        }
    }

    let mut set = HashSet::new_in(A);
    for i in 0..10 {
        set.insert(D(i)).unwrap();
    }

    drop(set.drain());
    assert_eq!(DROPS.load(Ordering::SeqCst), 10);
    assert!(set.is_empty());

    for i in 0..10 {
        set.insert(D(i)).unwrap();
    }
    let collected: Vec<_> = set.into_iter().collect();
    assert_eq!(collected.len(), 10);
    drop(collected);
    assert_eq!(DROPS.load(Ordering::SeqCst), 20);
}

// ---------------------------------------------------------------------------
// Collision-heavy tests for the open-addressing table and backward-shift
// deletion. These have no direct counterpart in the std suite (which trusts
// hashbrown), but they exercise the replacement table.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct ConstHasher(u64);

impl Hasher for ConstHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, _bytes: &[u8]) {}
}

#[derive(Clone, Copy)]
struct ConstBuild(u64);

impl std::hash::BuildHasher for ConstBuild {
    type Hasher = ConstHasher;
    fn build_hasher(&self) -> ConstHasher {
        ConstHasher(self.0)
    }
}

fn check_against_model(set: &HashSet<i32, ConstBuild>, model: &std::collections::HashSet<i32>) {
    assert_eq!(set.len(), model.len());
    for value in model {
        assert!(set.contains(value), "missing {value}");
    }
    for value in set {
        assert!(model.contains(value), "unexpected {value}");
    }
}

#[test]
fn all_keys_collide_insert_remove() {
    let mut set: HashSet<i32, ConstBuild> = HashSet::with_hasher_in(ConstBuild(0), A);
    let mut model = std::collections::HashSet::new();

    for value in 0..200 {
        assert_eq!(set.insert(value).unwrap(), model.insert(value));
    }
    check_against_model(&set, &model);

    for value in (0..200).step_by(2) {
        assert_eq!(set.remove(&value), model.remove(&value));
        check_against_model(&set, &model);
    }

    for value in 200..400 {
        assert_eq!(set.insert(value).unwrap(), model.insert(value));
    }
    check_against_model(&set, &model);

    for value in (1..400).rev() {
        assert_eq!(set.remove(&value), model.remove(&value));
    }
    assert!(set.is_empty());
}

#[test]
fn probe_sequence_wraparound() {
    // Start every probe at the last bucket and wrap around.
    let mut set: HashSet<i32, ConstBuild> = HashSet::with_hasher_in(ConstBuild(u64::MAX), A);
    let mut model = std::collections::HashSet::new();

    for value in 0..100 {
        assert_eq!(set.insert(value).unwrap(), model.insert(value));
    }
    check_against_model(&set, &model);

    for value in (0..100).rev() {
        assert_eq!(set.remove(&value), model.remove(&value));
        check_against_model(&set, &model);
    }
}

#[test]
fn extract_if_and_retain_repair_collision_chains() {
    let mut set: HashSet<i32, ConstBuild> = HashSet::with_hasher_in(ConstBuild(0), A);
    for value in 0..200 {
        set.insert(value).unwrap();
    }

    let mut extracted: Vec<_> = set.extract_if(|value| value % 2 == 0).collect();
    extracted.sort_unstable();
    assert_eq!(extracted, (0..200).step_by(2).collect::<Vec<_>>());
    assert_eq!(set.len(), 100);
    for value in 0..200 {
        assert_eq!(set.contains(&value), value % 2 == 1, "value {value}");
    }

    set.retain(|value| value % 10 == 1);
    assert_eq!(set.len(), 20);
    for value in 0..200 {
        assert_eq!(set.contains(&value), value % 10 == 1, "value {value}");
    }

    for value in 0..200 {
        set.insert(value).unwrap();
    }
    assert_eq!(set.len(), 200);
    for value in 0..200 {
        assert!(set.contains(&value));
    }
}

#[test]
fn randomized_insert_remove_against_model() {
    let mut state: u64 = 0x1234_5678_9abc_def0;
    let mut next = move || {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        state.wrapping_mul(0x2545_f491_4f6c_dd1d)
    };

    let mut set: HashSet<i32, ConstBuild> = HashSet::with_hasher_in(ConstBuild(7), A);
    let mut model = std::collections::HashSet::new();

    // Miri cannot afford 10k interpreted iterations; keep the shape of the
    // deterministic model check with a reduced workload.
    let iterations = if cfg!(miri) { 300 } else { 10_000 };
    for _ in 0..iterations {
        let value = (next() % 500) as i32;
        match next() % 3 {
            0 => assert_eq!(set.insert(value).unwrap(), model.insert(value)),
            1 => assert_eq!(set.remove(&value), model.remove(&value)),
            _ => assert_eq!(set.contains(&value), model.contains(&value)),
        }
        if next() % 64 == 0 {
            check_against_model(&set, &model);
        }
    }
    check_against_model(&set, &model);
}

// ---------------------------------------------------------------------------
// From hashbrown-0.17.1/tests/set.rs (the hashbrown version vendored by Rust
// 1.99.0). The random generator is replaced with a deterministic one and the
// data set is smaller so the test stays fast in debug builds; the shape of the
// exercise (repeated insert-all/remove-all rounds) is unchanged.
// ---------------------------------------------------------------------------

#[test]
fn test_hashset_insert_remove() {
    let mut m: HashSet<Vec<char>> = HashSet::new_in(A);

    // xorshift64* PRNG, deterministic and dependency-free.
    let mut state: u64 = u64::from_le_bytes(*b"testseed");
    let mut next = move || {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        state.wrapping_mul(0x2545_f491_4f6c_dd1d)
    };

    let (count, rounds) = if cfg!(miri) { (64, 1) } else { (1024, 8) };
    let tx: Vec<Vec<char>> = (0..count)
        .map(|_| {
            (0..32)
                .map(|_| {
                    let alphabet =
                        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
                    char::from(alphabet[(next() % alphabet.len() as u64) as usize])
                })
                .collect()
        })
        .collect();

    for _ in 0..rounds {
        for x in &tx {
            assert!(!m.contains(x));
            assert!(m.insert(x.clone()).unwrap());
        }
        for x in &tx {
            assert!(m.remove(x));
        }
    }
}

// ---------------------------------------------------------------------------
// From alloctests/tests/collections/eq_diff_len.rs (`hashset_evil_eq`).
// ---------------------------------------------------------------------------

#[test]
fn hashset_evil_eq() {
    #[derive(Debug)]
    struct Evil;

    impl PartialEq for Evil {
        fn eq(&self, _other: &Self) -> bool {
            true
        }
    }

    impl Eq for Evil {}

    impl Hash for Evil {
        fn hash<H: Hasher>(&self, state: &mut H) {
            0u8.hash(state);
        }
    }

    let s1 = HashSet::from_array_in([(0, Evil)], A).unwrap();
    let s2 = HashSet::from_array_in([(0, Evil), (1, Evil)], A).unwrap();

    assert!(!(s1 == s2));
}
