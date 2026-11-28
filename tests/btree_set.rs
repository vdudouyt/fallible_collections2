// Ported from `alloc/src/collections/btree/set/tests.rs` (Rust 1.99.0) and
// adapted to this crate's fallible API. See `tests/btree_set_EXCLUSIONS.md`.
//
// Additional compiler/autotrait and hashing checks are ported from
// `alloctests/tests/btree_set_hash.rs`, `alloctests/tests/collections/eq_diff_len.rs`
// and `alloctests/tests/autotraits.rs`.

use core::assert_matches;
use std::hash::{Hash, Hasher};
use std::ops::Bound;
use std::ops::Bound::{Excluded, Included};
use std::panic::{AssertUnwindSafe, catch_unwind};

use fallible_collections2::btree_set::{
    Entry, GetOrInsertError, InsertError, IntoIter, Iter, Range, RangeError,
};
use fallible_collections2::{Alloc, BTreeSet};

mod support;

use support::crash_test::{CrashTestDummy, Panic};
use support::rng::DeterministicRng;

fn new_set<T>() -> BTreeSet<T> {
    BTreeSet::new_in(Alloc::SYSTEM)
}

fn set_from_iter<T: Ord>(iter: impl IntoIterator<Item = T>) -> BTreeSet<T> {
    BTreeSet::from_iter_in(iter, Alloc::SYSTEM).unwrap()
}

fn set_from_array<T: Ord, const N: usize>(arr: [T; N]) -> BTreeSet<T> {
    BTreeSet::from_array_in(arr, Alloc::SYSTEM).unwrap()
}

fn clone_set<T: Clone>(set: &BTreeSet<T>) -> BTreeSet<T> {
    set.clone_in(Alloc::SYSTEM).unwrap()
}

#[test]
fn test_clone_eq() {
    let mut m = new_set();

    m.insert(1).unwrap();
    m.insert(2).unwrap();

    assert_eq!(clone_set(&m), m);
}

#[test]
fn test_iter_min_max() {
    let mut a = new_set();
    assert_eq!(a.iter().min(), None);
    assert_eq!(a.iter().max(), None);
    assert_eq!(a.range(..).unwrap().min(), None);
    assert_eq!(a.range(..).unwrap().max(), None);
    assert_eq!(a.difference(&new_set()).min(), None);
    assert_eq!(a.difference(&new_set()).max(), None);
    assert_eq!(a.intersection(&a).min(), None);
    assert_eq!(a.intersection(&a).max(), None);
    assert_eq!(a.symmetric_difference(&new_set()).min(), None);
    assert_eq!(a.symmetric_difference(&new_set()).max(), None);
    assert_eq!(a.union(&a).min(), None);
    assert_eq!(a.union(&a).max(), None);
    a.insert(1).unwrap();
    a.insert(2).unwrap();
    assert_eq!(a.iter().min(), Some(&1));
    assert_eq!(a.iter().max(), Some(&2));
    assert_eq!(a.range(..).unwrap().min(), Some(&1));
    assert_eq!(a.range(..).unwrap().max(), Some(&2));
    assert_eq!(a.difference(&new_set()).min(), Some(&1));
    assert_eq!(a.difference(&new_set()).max(), Some(&2));
    assert_eq!(a.intersection(&a).min(), Some(&1));
    assert_eq!(a.intersection(&a).max(), Some(&2));
    assert_eq!(a.symmetric_difference(&new_set()).min(), Some(&1));
    assert_eq!(a.symmetric_difference(&new_set()).max(), Some(&2));
    assert_eq!(a.union(&a).min(), Some(&1));
    assert_eq!(a.union(&a).max(), Some(&2));
}

fn check<F>(a: &[i32], b: &[i32], expected: &[i32], f: F)
where
    F: FnOnce(&BTreeSet<i32>, &BTreeSet<i32>, &mut dyn FnMut(&i32) -> bool) -> bool,
{
    let mut set_a = new_set();
    let mut set_b = new_set();

    for x in a {
        assert!(set_a.insert(*x).unwrap())
    }
    for y in b {
        assert!(set_b.insert(*y).unwrap())
    }

    let mut i = 0;
    f(&set_a, &set_b, &mut |&x| {
        if i < expected.len() {
            assert_eq!(x, expected[i]);
        }
        i += 1;
        true
    });
    assert_eq!(i, expected.len());
}

#[test]
fn test_intersection() {
    fn check_intersection(a: &[i32], b: &[i32], expected: &[i32]) {
        check(a, b, expected, |x, y, f| x.intersection(y).all(f))
    }

    check_intersection(&[], &[], &[]);
    check_intersection(&[1, 2, 3], &[], &[]);
    check_intersection(&[], &[1, 2, 3], &[]);
    check_intersection(&[2], &[1, 2, 3], &[2]);
    check_intersection(&[1, 2, 3], &[2], &[2]);
    check_intersection(
        &[11, 1, 3, 77, 103, 5, -5],
        &[2, 11, 77, -9, -42, 5, 3],
        &[3, 5, 11, 77],
    );

    if cfg!(miri) {
        // Miri is too slow
        return;
    }

    let large = Vec::from_iter(0..100);
    check_intersection(&[], &large, &[]);
    check_intersection(&large, &[], &[]);
    check_intersection(&[-1], &large, &[]);
    check_intersection(&large, &[-1], &[]);
    check_intersection(&[0], &large, &[0]);
    check_intersection(&large, &[0], &[0]);
    check_intersection(&[99], &large, &[99]);
    check_intersection(&large, &[99], &[99]);
    check_intersection(&[100], &large, &[]);
    check_intersection(&large, &[100], &[]);
    check_intersection(&[11, 5000, 1, 3, 77, 8924], &large, &[1, 3, 11, 77]);
}

#[test]
fn test_intersection_size_hint() {
    let x = set_from_array([3, 4]);
    let y = set_from_array([1, 2, 3]);
    let mut iter = x.intersection(&y);
    assert_eq!(iter.size_hint(), (1, Some(1)));
    assert_eq!(iter.next(), Some(&3));
    assert_eq!(iter.size_hint(), (0, Some(0)));
    assert_eq!(iter.next(), None);

    iter = y.intersection(&y);
    assert_eq!(iter.size_hint(), (0, Some(3)));
    assert_eq!(iter.next(), Some(&1));
    assert_eq!(iter.size_hint(), (0, Some(2)));
}

#[test]
fn test_difference() {
    fn check_difference(a: &[i32], b: &[i32], expected: &[i32]) {
        check(a, b, expected, |x, y, f| x.difference(y).all(f))
    }

    check_difference(&[], &[], &[]);
    check_difference(&[1, 12], &[], &[1, 12]);
    check_difference(&[], &[1, 2, 3, 9], &[]);
    check_difference(&[1, 3, 5, 9, 11], &[3, 9], &[1, 5, 11]);
    check_difference(&[1, 3, 5, 9, 11], &[3, 6, 9], &[1, 5, 11]);
    check_difference(&[1, 3, 5, 9, 11], &[0, 1], &[3, 5, 9, 11]);
    check_difference(&[1, 3, 5, 9, 11], &[11, 12], &[1, 3, 5, 9]);
    check_difference(
        &[-5, 11, 22, 33, 40, 42],
        &[-12, -5, 14, 23, 34, 38, 39, 50],
        &[11, 22, 33, 40, 42],
    );

    if cfg!(miri) {
        // Miri is too slow
        return;
    }

    let large = Vec::from_iter(0..100);
    check_difference(&[], &large, &[]);
    check_difference(&[-1], &large, &[-1]);
    check_difference(&[0], &large, &[]);
    check_difference(&[99], &large, &[]);
    check_difference(&[100], &large, &[100]);
    check_difference(&[11, 5000, 1, 3, 77, 8924], &large, &[5000, 8924]);
    check_difference(&large, &[], &large);
    check_difference(&large, &[-1], &large);
    check_difference(&large, &[100], &large);
}

#[test]
fn test_difference_size_hint() {
    let s246 = set_from_array([2, 4, 6]);
    let s23456 = set_from_iter(2..=6);
    let mut iter = s246.difference(&s23456);
    assert_eq!(iter.size_hint(), (0, Some(3)));
    assert_eq!(iter.next(), None);

    let s12345 = set_from_iter(1..=5);
    iter = s246.difference(&s12345);
    assert_eq!(iter.size_hint(), (0, Some(3)));
    assert_eq!(iter.next(), Some(&6));
    assert_eq!(iter.size_hint(), (0, Some(0)));
    assert_eq!(iter.next(), None);

    let s34567 = set_from_iter(3..=7);
    iter = s246.difference(&s34567);
    assert_eq!(iter.size_hint(), (0, Some(3)));
    assert_eq!(iter.next(), Some(&2));
    assert_eq!(iter.size_hint(), (0, Some(2)));
    assert_eq!(iter.next(), None);

    let s1 = set_from_iter(-9..=1);
    iter = s246.difference(&s1);
    assert_eq!(iter.size_hint(), (3, Some(3)));

    let s2 = set_from_iter(-9..=2);
    iter = s246.difference(&s2);
    assert_eq!(iter.size_hint(), (2, Some(2)));
    assert_eq!(iter.next(), Some(&4));
    assert_eq!(iter.size_hint(), (1, Some(1)));

    let s23 = set_from_array([2, 3]);
    iter = s246.difference(&s23);
    assert_eq!(iter.size_hint(), (1, Some(3)));
    assert_eq!(iter.next(), Some(&4));
    assert_eq!(iter.size_hint(), (1, Some(1)));

    let s4 = set_from_array([4]);
    iter = s246.difference(&s4);
    assert_eq!(iter.size_hint(), (2, Some(3)));
    assert_eq!(iter.next(), Some(&2));
    assert_eq!(iter.size_hint(), (1, Some(2)));
    assert_eq!(iter.next(), Some(&6));
    assert_eq!(iter.size_hint(), (0, Some(0)));
    assert_eq!(iter.next(), None);

    let s56 = set_from_array([5, 6]);
    iter = s246.difference(&s56);
    assert_eq!(iter.size_hint(), (1, Some(3)));
    assert_eq!(iter.next(), Some(&2));
    assert_eq!(iter.size_hint(), (0, Some(2)));

    let s6 = set_from_iter(6..=19);
    iter = s246.difference(&s6);
    assert_eq!(iter.size_hint(), (2, Some(2)));
    assert_eq!(iter.next(), Some(&2));
    assert_eq!(iter.size_hint(), (1, Some(1)));

    let s7 = set_from_iter(7..=19);
    iter = s246.difference(&s7);
    assert_eq!(iter.size_hint(), (3, Some(3)));
}

#[test]
fn test_symmetric_difference() {
    fn check_symmetric_difference(a: &[i32], b: &[i32], expected: &[i32]) {
        check(a, b, expected, |x, y, f| x.symmetric_difference(y).all(f))
    }

    check_symmetric_difference(&[], &[], &[]);
    check_symmetric_difference(&[1, 2, 3], &[2], &[1, 3]);
    check_symmetric_difference(&[2], &[1, 2, 3], &[1, 3]);
    check_symmetric_difference(
        &[1, 3, 5, 9, 11],
        &[-2, 3, 9, 14, 22],
        &[-2, 1, 5, 11, 14, 22],
    );
}

#[test]
fn test_symmetric_difference_size_hint() {
    let x = set_from_array([2, 4]);
    let y = set_from_array([1, 2, 3]);
    let mut iter = x.symmetric_difference(&y);
    assert_eq!(iter.size_hint(), (0, Some(5)));
    assert_eq!(iter.next(), Some(&1));
    assert_eq!(iter.size_hint(), (0, Some(4)));
    assert_eq!(iter.next(), Some(&3));
    assert_eq!(iter.size_hint(), (0, Some(1)));
}

#[test]
fn test_union() {
    fn check_union(a: &[i32], b: &[i32], expected: &[i32]) {
        check(a, b, expected, |x, y, f| x.union(y).all(f))
    }

    check_union(&[], &[], &[]);
    check_union(&[1, 2, 3], &[2], &[1, 2, 3]);
    check_union(&[2], &[1, 2, 3], &[1, 2, 3]);
    check_union(
        &[1, 3, 5, 9, 11, 16, 19, 24],
        &[-2, 1, 5, 9, 13, 19],
        &[-2, 1, 3, 5, 9, 11, 13, 16, 19, 24],
    );
}

#[test]
fn test_union_size_hint() {
    let x = set_from_array([2, 4]);
    let y = set_from_array([1, 2, 3]);
    let mut iter = x.union(&y);
    assert_eq!(iter.size_hint(), (3, Some(5)));
    assert_eq!(iter.next(), Some(&1));
    assert_eq!(iter.size_hint(), (2, Some(4)));
    assert_eq!(iter.next(), Some(&2));
    assert_eq!(iter.size_hint(), (1, Some(2)));
}

#[test]
// Only tests the simple function definition with respect to intersection
fn test_is_disjoint() {
    let one = set_from_array([1]);
    let two = set_from_array([2]);
    assert!(one.is_disjoint(&two));
}

#[test]
// Also implicitly tests the trivial function definition of is_superset
fn test_is_subset() {
    fn is_subset(a: &[i32], b: &[i32]) -> bool {
        let set_a = set_from_iter(a.iter());
        let set_b = set_from_iter(b.iter());
        set_a.is_subset(&set_b)
    }

    assert!(is_subset(&[], &[]));
    assert!(is_subset(&[], &[1, 2]));
    assert!(!is_subset(&[0], &[1, 2]));
    assert!(is_subset(&[1], &[1, 2]));
    assert!(is_subset(&[2], &[1, 2]));
    assert!(!is_subset(&[3], &[1, 2]));
    assert!(!is_subset(&[1, 2], &[1]));
    assert!(is_subset(&[1, 2], &[1, 2]));
    assert!(!is_subset(&[1, 2], &[2, 3]));
    assert!(is_subset(
        &[-5, 11, 22, 33, 40, 42],
        &[-12, -5, 11, 14, 22, 23, 33, 34, 38, 39, 40, 42]
    ));
    assert!(!is_subset(
        &[-5, 11, 22, 33, 40, 42],
        &[-12, -5, 11, 14, 22, 23, 34, 38]
    ));

    if cfg!(miri) {
        // Miri is too slow
        return;
    }

    let large = Vec::from_iter(0..100);
    assert!(is_subset(&[], &large));
    assert!(!is_subset(&large, &[]));
    assert!(!is_subset(&[-1], &large));
    assert!(is_subset(&[0], &large));
    assert!(is_subset(&[1, 2], &large));
    assert!(!is_subset(&[99, 100], &large));
}

#[test]
fn test_is_superset() {
    fn is_superset(a: &[i32], b: &[i32]) -> bool {
        let set_a = set_from_iter(a.iter());
        let set_b = set_from_iter(b.iter());
        set_a.is_superset(&set_b)
    }

    assert!(is_superset(&[], &[]));
    assert!(!is_superset(&[], &[1, 2]));
    assert!(!is_superset(&[0], &[1, 2]));
    assert!(!is_superset(&[1], &[1, 2]));
    assert!(!is_superset(&[4], &[1, 2]));
    assert!(!is_superset(&[1, 4], &[1, 2]));
    assert!(is_superset(&[1, 2], &[1, 2]));
    assert!(is_superset(&[1, 2, 3], &[1, 3]));
    assert!(is_superset(&[1, 2, 3], &[]));
    assert!(is_superset(&[-1, 1, 2, 3], &[-1, 3]));

    if cfg!(miri) {
        // Miri is too slow
        return;
    }

    let large = Vec::from_iter(0..100);
    assert!(!is_superset(&[], &large));
    assert!(is_superset(&large, &[]));
    assert!(is_superset(&large, &[1]));
    assert!(is_superset(&large, &[50, 99]));
    assert!(!is_superset(&large, &[100]));
    assert!(is_superset(&large, &[0, 99]));
    assert!(!is_superset(&[-1], &large));
    assert!(!is_superset(&[0], &large));
    assert!(!is_superset(&[99, 100], &large));
}

#[test]
fn test_retain() {
    let mut set = set_from_array([1, 2, 3, 4, 5, 6]);
    set.retain(|&k| k % 2 == 0);
    assert_eq!(set.len(), 3);
    assert!(set.contains(&2));
    assert!(set.contains(&4));
    assert!(set.contains(&6));
}

#[test]
fn test_extract_if() {
    let mut x = set_from_array([1]);
    let mut y = set_from_array([1]);

    x.extract_if(.., |_| true).for_each(drop);
    y.extract_if(.., |_| false).for_each(drop);
    assert_eq!(x.len(), 0);
    assert_eq!(y.len(), 1);
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn test_extract_if_drop_panic_leak() {
    let a = CrashTestDummy::new(0);
    let b = CrashTestDummy::new(1);
    let c = CrashTestDummy::new(2);
    let mut set = new_set();
    set.insert(a.spawn(Panic::Never)).unwrap();
    set.insert(b.spawn(Panic::InDrop)).unwrap();
    set.insert(c.spawn(Panic::Never)).unwrap();

    catch_unwind(move || set.extract_if(.., |dummy| dummy.query(true)).for_each(drop)).ok();

    assert_eq!(a.queried(), 1);
    assert_eq!(b.queried(), 1);
    assert_eq!(c.queried(), 0);
    assert_eq!(a.dropped(), 1);
    assert_eq!(b.dropped(), 1);
    assert_eq!(c.dropped(), 1);
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn test_extract_if_pred_panic_leak() {
    let a = CrashTestDummy::new(0);
    let b = CrashTestDummy::new(1);
    let c = CrashTestDummy::new(2);
    let mut set = new_set();
    set.insert(a.spawn(Panic::Never)).unwrap();
    set.insert(b.spawn(Panic::InQuery)).unwrap();
    set.insert(c.spawn(Panic::InQuery)).unwrap();

    catch_unwind(AssertUnwindSafe(|| {
        set.extract_if(.., |dummy| dummy.query(true)).for_each(drop)
    }))
    .ok();

    assert_eq!(a.queried(), 1);
    assert_eq!(b.queried(), 1);
    assert_eq!(c.queried(), 0);
    assert_eq!(a.dropped(), 1);
    assert_eq!(b.dropped(), 0);
    assert_eq!(c.dropped(), 0);
    assert_eq!(set.len(), 2);
    assert_eq!(set.first().unwrap().id(), 1);
    assert_eq!(set.last().unwrap().id(), 2);
}

#[test]
fn test_clear() {
    let mut x = new_set();
    x.insert(1).unwrap();

    x.clear();
    assert!(x.is_empty());
}

#[test]
fn test_remove() {
    let mut x = new_set();
    assert!(x.is_empty());

    x.insert(1).unwrap();
    x.insert(2).unwrap();
    x.insert(3).unwrap();
    x.insert(4).unwrap();

    assert!(x.remove(&2));
    assert!(!x.remove(&0));
    assert!(!x.remove(&5));
    assert!(x.remove(&1));
    assert!(!x.remove(&2));
    assert!(x.remove(&3));
    assert!(x.remove(&4));
    assert!(!x.remove(&4));
    assert!(x.is_empty());
}

#[test]
fn test_zip() {
    let mut x = new_set();
    x.insert(5).unwrap();
    x.insert(12).unwrap();
    x.insert(11).unwrap();

    let mut y = new_set();
    y.insert("foo").unwrap();
    y.insert("bar").unwrap();

    let x = x;
    let y = y;
    let mut z = x.iter().zip(&y);

    assert_eq!(z.next().unwrap(), (&5, &("bar")));
    assert_eq!(z.next().unwrap(), (&11, &("foo")));
    assert!(z.next().is_none());
}

#[test]
fn test_from_iter() {
    let xs = [1, 2, 3, 4, 5, 6, 7, 8, 9];

    let set = set_from_iter(xs.iter());

    for x in &xs {
        assert!(set.contains(x));
    }
}

#[test]
fn test_show() {
    let mut set = new_set();
    let empty = new_set::<i32>();

    set.insert(1).unwrap();
    set.insert(2).unwrap();

    let set_str = format!("{set:?}");

    assert_eq!(set_str, "{1, 2}");
    assert_eq!(format!("{empty:?}"), "{}");
}

#[test]
fn test_extend_ref() {
    let mut a = new_set();
    a.insert(1).unwrap();

    a.extend_ref(&[2, 3, 4]).unwrap();

    assert_eq!(a.len(), 4);
    assert!(a.contains(&1));
    assert!(a.contains(&2));
    assert!(a.contains(&3));
    assert!(a.contains(&4));

    let mut b = new_set();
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
fn test_recovery() {
    #[derive(Debug)]
    struct Foo(&'static str, #[allow(dead_code)] i32);

    impl PartialEq for Foo {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }

    impl Eq for Foo {}

    impl PartialOrd for Foo {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            self.0.partial_cmp(&other.0)
        }
    }

    impl Ord for Foo {
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            self.0.cmp(&other.0)
        }
    }

    let mut s = new_set();
    assert_eq!(s.replace(Foo("a", 1)).unwrap(), None);
    assert_eq!(s.len(), 1);
    assert_eq!(s.replace(Foo("a", 2)).unwrap(), Some(Foo("a", 1)));
    assert_eq!(s.len(), 1);

    {
        let mut it = s.iter();
        assert_eq!(it.next(), Some(&Foo("a", 2)));
        assert_eq!(it.next(), None);
    }

    assert_eq!(s.get(&Foo("a", 1)), Some(&Foo("a", 2)));
    assert_eq!(s.take(&Foo("a", 1)), Some(Foo("a", 2)));
    assert_eq!(s.len(), 0);

    assert_eq!(s.get(&Foo("a", 1)), None);
    assert_eq!(s.take(&Foo("a", 1)), None);

    assert_eq!(s.iter().next(), None);
}

#[allow(dead_code)]
fn assert_covariance() {
    fn set<'new>(v: BTreeSet<&'static str>) -> BTreeSet<&'new str> {
        v
    }
    fn iter<'a, 'new>(v: Iter<'a, &'static str>) -> Iter<'a, &'new str> {
        v
    }
    fn into_iter<'new>(v: IntoIter<&'static str>) -> IntoIter<&'new str> {
        v
    }
    fn range<'a, 'new>(v: Range<'a, &'static str>) -> Range<'a, &'new str> {
        v
    }
    // not applied to Difference, Intersection, SymmetricDifference, Union
}

#[allow(dead_code)]
fn assert_sync() {
    fn set<T: Sync>(v: &BTreeSet<T>) -> impl Sync + '_ {
        v
    }

    fn iter<T: Sync>(v: &BTreeSet<T>) -> impl Sync + '_ {
        v.iter()
    }

    fn into_iter<T: Sync>(v: BTreeSet<T>) -> impl Sync {
        v.into_iter()
    }

    fn range<T: Sync + Ord>(v: &BTreeSet<T>) -> impl Sync + '_ {
        v.range(..).unwrap()
    }

    fn extract_if<T: Sync + Ord>(v: &mut BTreeSet<T>) -> impl Sync + '_ {
        v.extract_if(.., |_| false)
    }

    fn difference<T: Sync + Ord>(v: &BTreeSet<T>) -> impl Sync + '_ {
        v.difference(&v)
    }

    fn intersection<T: Sync + Ord>(v: &BTreeSet<T>) -> impl Sync + '_ {
        v.intersection(&v)
    }

    fn symmetric_difference<T: Sync + Ord>(v: &BTreeSet<T>) -> impl Sync + '_ {
        v.symmetric_difference(&v)
    }

    fn union<T: Sync + Ord>(v: &BTreeSet<T>) -> impl Sync + '_ {
        v.union(&v)
    }
}

#[allow(dead_code)]
fn assert_send() {
    fn set<T: Send>(v: BTreeSet<T>) -> impl Send {
        v
    }

    fn iter<T: Send + Sync>(v: &BTreeSet<T>) -> impl Send + '_ {
        v.iter()
    }

    fn into_iter<T: Send>(v: BTreeSet<T>) -> impl Send {
        v.into_iter()
    }

    fn range<T: Send + Sync + Ord>(v: &BTreeSet<T>) -> impl Send + '_ {
        v.range(..).unwrap()
    }

    fn extract_if<T: Send + Ord>(v: &mut BTreeSet<T>) -> impl Send + '_ {
        v.extract_if(.., |_| false)
    }

    fn difference<T: Send + Sync + Ord>(v: &BTreeSet<T>) -> impl Send + '_ {
        v.difference(&v)
    }

    fn intersection<T: Send + Sync + Ord>(v: &BTreeSet<T>) -> impl Send + '_ {
        v.intersection(&v)
    }

    fn symmetric_difference<T: Send + Sync + Ord>(v: &BTreeSet<T>) -> impl Send + '_ {
        v.symmetric_difference(&v)
    }

    fn union<T: Send + Sync + Ord>(v: &BTreeSet<T>) -> impl Send + '_ {
        v.union(&v)
    }
}

#[allow(dead_code)]
// Check that the member-like functions conditionally provided by #[derive()]
// are not overridden by genuine member functions with a different signature.
fn assert_derives() {
    fn hash<T: Hash, H: Hasher>(v: BTreeSet<T>, state: &mut H) {
        v.hash(state);
        // Tested much more thoroughly outside the crate in btree_set_hash.rs
    }
    fn eq<T: PartialEq>(v: BTreeSet<T>) {
        let _ = v.eq(&v);
    }
    fn ne<T: PartialEq>(v: BTreeSet<T>) {
        let _ = v.ne(&v);
    }
    fn cmp<T: Ord>(v: BTreeSet<T>) {
        let _ = v.cmp(&v);
    }
    fn min<T: Ord>(v: BTreeSet<T>, w: BTreeSet<T>) {
        let _ = v.min(w);
    }
    fn max<T: Ord>(v: BTreeSet<T>, w: BTreeSet<T>) {
        let _ = v.max(w);
    }
    fn clamp<T: Ord>(v: BTreeSet<T>, w: BTreeSet<T>, x: BTreeSet<T>) {
        let _ = v.clamp(w, x);
    }
    fn partial_cmp<T: PartialOrd>(v: &BTreeSet<T>) {
        let _ = v.partial_cmp(v);
    }
}

#[test]
fn test_ord_absence() {
    fn set<K>(mut set: BTreeSet<K>) {
        let _ = set.is_empty();
        let _ = set.len();
        set.clear();
        let _ = set.iter();
        let _ = set.into_iter();
    }

    fn set_debug<K: std::fmt::Debug>(set: BTreeSet<K>) {
        let _ = format!("{set:?}");
        let _ = format!("{:?}", set.iter());
        let _ = format!("{:?}", set.into_iter());
    }

    fn set_clone<K: Clone>(mut set: BTreeSet<K>) {
        let source = set.clone_in(Alloc::SYSTEM).unwrap();
        set.clone_from_in(&source, Alloc::SYSTEM).unwrap();
    }

    #[derive(Debug, Clone)]
    struct NonOrd;
    set(BTreeSet::<NonOrd>::new_in(Alloc::SYSTEM));
    set_debug(BTreeSet::<NonOrd>::new_in(Alloc::SYSTEM));
    set_clone(BTreeSet::<NonOrd>::new_in(Alloc::SYSTEM));
}

#[test]
fn test_append() {
    let mut a = new_set();
    a.insert(1).unwrap();
    a.insert(2).unwrap();
    a.insert(3).unwrap();

    let mut b = new_set();
    b.insert(3).unwrap();
    b.insert(4).unwrap();
    b.insert(5).unwrap();

    a.append(&mut b).unwrap();

    assert_eq!(a.len(), 5);
    assert_eq!(b.len(), 0);

    assert!(a.contains(&1));
    assert!(a.contains(&2));
    assert!(a.contains(&3));
    assert!(a.contains(&4));
    assert!(a.contains(&5));
}

#[test]
fn test_first_last() {
    let mut a = new_set();
    assert_eq!(a.first(), None);
    assert_eq!(a.last(), None);
    a.insert(1).unwrap();
    assert_eq!(a.first(), Some(&1));
    assert_eq!(a.last(), Some(&1));
    a.insert(2).unwrap();
    assert_eq!(a.first(), Some(&1));
    assert_eq!(a.last(), Some(&2));
    for i in 3..=12 {
        a.insert(i).unwrap();
    }
    assert_eq!(a.first(), Some(&1));
    assert_eq!(a.last(), Some(&12));
    assert_eq!(a.pop_first(), Some(1));
    assert_eq!(a.pop_last(), Some(12));
    assert_eq!(a.pop_first(), Some(2));
    assert_eq!(a.pop_last(), Some(11));
    assert_eq!(a.pop_first(), Some(3));
    assert_eq!(a.pop_last(), Some(10));
    assert_eq!(a.pop_first(), Some(4));
    assert_eq!(a.pop_first(), Some(5));
    assert_eq!(a.pop_first(), Some(6));
    assert_eq!(a.pop_first(), Some(7));
    assert_eq!(a.pop_first(), Some(8));
    assert_eq!(clone_set(&a).pop_last(), Some(9));
    assert_eq!(a.pop_first(), Some(9));
    assert_eq!(a.pop_first(), None);
    assert_eq!(a.pop_last(), None);
}

// Unlike the function with the same name in map/tests, returns no values.
// Which also means it returns different predetermined pseudo-random keys,
// and the test cases using this function explore slightly different trees.
fn rand_data(len: usize) -> Vec<u32> {
    let mut rng = DeterministicRng::new();
    Vec::from_iter((0..len).map(|_| rng.next()))
}

#[test]
fn test_split_off_empty_right() {
    let mut data = rand_data(173);

    let mut set = set_from_iter(data.clone());
    let right = set.split_off(&(data.iter().max().unwrap() + 1)).unwrap();

    data.sort();
    assert!(set.into_iter().eq(data));
    assert!(right.into_iter().eq(None));
}

#[test]
fn test_split_off_empty_left() {
    let mut data = rand_data(314);

    let mut set = set_from_iter(data.clone());
    let right = set.split_off(data.iter().min().unwrap()).unwrap();

    data.sort();
    assert!(set.into_iter().eq(None));
    assert!(right.into_iter().eq(data));
}

#[test]
fn test_split_off_large_random_sorted() {
    // Miri is too slow
    let mut data = if cfg!(miri) {
        rand_data(529)
    } else {
        rand_data(1529)
    };
    // special case with maximum height.
    data.sort();

    let mut set = set_from_iter(data.clone());
    let key = data[data.len() / 2];
    let right = set.split_off(&key).unwrap();

    assert!(
        set.into_iter()
            .eq(data.clone().into_iter().filter(|x| *x < key))
    );
    assert!(right.into_iter().eq(data.into_iter().filter(|x| *x >= key)));
}

#[test]
fn from_array() {
    let set = set_from_array([1, 2, 3, 4]);
    let unordered_duplicates = set_from_array([4, 1, 4, 3, 2]);
    assert_eq!(set, unordered_duplicates);
}

#[test]
fn test_range_error_1() {
    let mut set = new_set();
    set.insert(3).unwrap();
    set.insert(5).unwrap();
    set.insert(8).unwrap();

    let err = set.range((Included(&8), Included(&3))).unwrap_err();
    assert_eq!(err, RangeError::StartGreaterThanEnd);
}

#[test]
fn test_range_error_2() {
    let mut set = new_set();
    set.insert(3).unwrap();
    set.insert(5).unwrap();
    set.insert(8).unwrap();

    let err = set.range((Excluded(&5), Excluded(&5))).unwrap_err();
    assert_eq!(err, RangeError::EmptyExcludedRange);
}

#[test]
fn test_range_ok() {
    let set = set_from_iter(0..10);
    assert_eq!(
        set.range(2..5).unwrap().copied().collect::<Vec<_>>(),
        [2, 3, 4]
    );
    assert_eq!(
        set.range((Included(&2), Included(&5)))
            .unwrap()
            .copied()
            .collect::<Vec<_>>(),
        [2, 3, 4, 5]
    );
    assert!(set.range(5..2).is_err());
}

#[test]
fn test_entry_api() {
    let mut set = new_set();
    assert_eq!(set.len(), 0);

    // Existing value (or_insert)
    set.entry("a").or_insert().unwrap();
    // Nonexistent value (or_insert)
    set.entry("b").or_insert().unwrap();
    assert_eq!(set.len(), 2);

    // Existing value (insert)
    let occupied = match set.entry("a") {
        Entry::Occupied(entry) => entry,
        Entry::Vacant(_) => unreachable!(),
    };
    assert_eq!(occupied.get(), &"a");
    assert_eq!(occupied.remove(), "a");
    assert!(!set.contains("a"));

    // Vacant entry introspection
    match set.entry("c") {
        Entry::Occupied(_) => unreachable!(),
        Entry::Vacant(entry) => {
            assert_eq!(entry.get(), &"c");
            assert_eq!(entry.into_value(), "c");
        }
    }
    assert!(!set.contains("c"));

    match set.entry("d") {
        Entry::Occupied(_) => unreachable!(),
        Entry::Vacant(entry) => entry.insert().unwrap(),
    }
    assert!(set.contains("d"));

    let entry = set.entry("e").insert().unwrap();
    assert_eq!(entry.get(), &"e");
    assert_eq!(set.entry("e").get(), &"e");
}

#[test]
fn test_get_or_insert() {
    let mut set = new_set();
    assert_eq!(*set.get_or_insert(2).unwrap(), 2);
    assert_eq!(*set.get_or_insert(2).unwrap(), 2);
    assert_eq!(set.len(), 1);

    let mut words = new_set();
    assert_eq!(
        *words.get_or_insert_with("cat", str::to_owned).unwrap(),
        "cat"
    );
    assert_eq!(
        *words.get_or_insert_with("cat", str::to_owned).unwrap(),
        "cat"
    );
    assert_eq!(
        *words.get_or_insert_with("dog", str::to_owned).unwrap(),
        "dog"
    );
    assert_eq!(words.len(), 2);

    // A closure that returns a key not equal to the query is rejected rather
    // than corrupting the set's ordering invariant.
    let err = words
        .get_or_insert_with("bird", str::to_uppercase)
        .unwrap_err();
    assert!(matches!(err, GetOrInsertError::KeyMismatch));
    assert!(!words.contains("bird"));
    assert!(!words.contains("BIRD"));
    words.__check_invariants();
}

#[test]
fn test_set_operations_in() {
    let a = set_from_array([1, 2, 3]);
    let b = set_from_array([3, 4, 5]);

    assert_eq!(
        a.difference_in(&b, Alloc::SYSTEM).unwrap(),
        set_from_array([1, 2])
    );
    assert_eq!(
        a.intersection_in(&b, Alloc::SYSTEM).unwrap(),
        set_from_array([3])
    );
    assert_eq!(
        a.symmetric_difference_in(&b, Alloc::SYSTEM).unwrap(),
        set_from_array([1, 2, 4, 5])
    );
    assert_eq!(
        a.union_in(&b, Alloc::SYSTEM).unwrap(),
        set_from_array([1, 2, 3, 4, 5])
    );
}

#[test]
fn test_cursor_bounds_and_removal() {
    let set = set_from_array([1, 2, 3, 4]);

    let cursor = set.lower_bound(Included(&2));
    assert_eq!(cursor.peek_prev(), Some(&1));
    assert_eq!(cursor.peek_next(), Some(&2));

    let cursor = set.lower_bound(Excluded(&2));
    assert_eq!(cursor.peek_prev(), Some(&2));
    assert_eq!(cursor.peek_next(), Some(&3));

    let cursor = set.lower_bound(Bound::Unbounded);
    assert_eq!(cursor.peek_prev(), None);
    assert_eq!(cursor.peek_next(), Some(&1));

    let cursor = set.upper_bound(Included(&3));
    assert_eq!(cursor.peek_prev(), Some(&3));
    assert_eq!(cursor.peek_next(), Some(&4));

    let cursor = set.upper_bound(Excluded(&3));
    assert_eq!(cursor.peek_prev(), Some(&2));
    assert_eq!(cursor.peek_next(), Some(&3));

    let cursor = set.upper_bound(Bound::Unbounded);
    assert_eq!(cursor.peek_prev(), Some(&4));
    assert_eq!(cursor.peek_next(), None);

    let mut set = set_from_array([1, 3, 4]);
    {
        let mut cursor = set.lower_bound_mut(Included(&3));
        assert_eq!(cursor.peek_prev(), Some(&1));
        assert_eq!(cursor.peek_next(), Some(&3));

        // 2 lies between the neighbours of the gap, so it is accepted.
        cursor.insert_before(2).unwrap();
    }
    assert_eq!(set.iter().copied().collect::<Vec<_>>(), [1, 2, 3, 4]);

    let mut cursor = set.lower_bound_mut(Included(&3));
    // The gap is now between 2 and 3.
    assert_eq!(cursor.peek_prev(), Some(&2));
    assert_eq!(cursor.peek_next(), Some(&3));
    assert_eq!(cursor.remove_next(), Some(3));
    assert_eq!(cursor.remove_prev(), Some(2));
    drop(cursor);
    assert_eq!(set.iter().copied().collect::<Vec<_>>(), [1, 4]);

    let mut cursor = set.lower_bound_mut(Bound::Unbounded);
    assert!(unsafe { cursor.insert_after_unchecked(0) }.is_ok());
    drop(cursor);
    assert_eq!(set.iter().copied().collect::<Vec<_>>(), [0, 1, 4]);

    let mut cursor = set.upper_bound_mut(Bound::Unbounded);
    assert!(unsafe { cursor.insert_before_unchecked(5) }.is_ok());
    drop(cursor);
    assert_eq!(set.iter().copied().collect::<Vec<_>>(), [0, 1, 4, 5]);
    set.__check_invariants();
}

#[test]
fn test_cursor_ordered_insertion() {
    let mut set = set_from_array([1, 4]);
    {
        let mut cursor = set.lower_bound_mut(Included(&4));
        cursor.insert_before(2).unwrap();
        assert_eq!(cursor.peek_prev(), Some(&2));
        assert_eq!(cursor.peek_next(), Some(&4));
    }
    assert_eq!(set.iter().copied().collect::<Vec<_>>(), [1, 2, 4]);

    {
        let mut cursor = set.lower_bound_mut(Bound::Unbounded);
        // The gap is before 1, so 0 is properly ordered and accepted.
        cursor.insert_after(0).unwrap();
        // The cursor is now before 0; neither 0 nor anything greater can be
        // inserted there without breaking order.
        assert_matches!(cursor.insert_after(1), Err(InsertError::Unordered(_)));
        assert_matches!(cursor.insert_before(0), Err(InsertError::Unordered(_)));
    }
    assert_eq!(set.iter().copied().collect::<Vec<_>>(), [0, 1, 2, 4]);
    set.__check_invariants();
}

#[test]
fn test_cursor_mutable_key() {
    let mut set = set_from_array([1, 3]);
    {
        let mut cursor = unsafe { set.lower_bound_mut(Bound::Unbounded).with_mutable_key() };
        let first = cursor.next().unwrap();
        *first = 0;
        assert!(cursor.peek_next().is_some());
    }
    assert_eq!(set.iter().copied().collect::<Vec<_>>(), [0, 3]);
    set.__check_invariants();
}

#[test]
fn test_into_iter_double_ended() {
    let mut iter = set_from_array([1, 2, 3, 4]).into_iter();
    assert_eq!(iter.len(), 4);
    assert_eq!(iter.next(), Some(1));
    assert_eq!(iter.next_back(), Some(4));
    assert_eq!(iter.len(), 2);
    assert_eq!(iter.next(), Some(2));
    assert_eq!(iter.next_back(), Some(3));
    assert_eq!(iter.len(), 0);
    assert_eq!(iter.next(), None);
    assert_eq!(iter.next_back(), None);
}

#[test]
fn test_default_iters() {
    let iter: Iter<'_, u8> = Default::default();
    assert_eq!(iter.len(), 0);
    let range: Range<'_, u8> = Default::default();
    assert_eq!(range.count(), 0);
}

fn hash<T: Hash>(t: &T) -> u64 {
    let mut s = std::collections::hash_map::DefaultHasher::new();
    t.hash(&mut s);
    s.finish()
}

#[test]
fn test_hash() {
    let mut x = new_set();
    let mut y = new_set();

    x.insert(1).unwrap();
    x.insert(2).unwrap();
    x.insert(3).unwrap();

    y.insert(3).unwrap();
    y.insert(2).unwrap();
    y.insert(1).unwrap();

    assert_eq!(hash(&x), hash(&y));
}

#[test]
fn test_hash_prefix_free() {
    let x = set_from_array([1, 2, 3]);
    let y = new_set::<i32>();

    // If hashed by iteration alone, `(x, y)` and `(y, x)` would visit the same
    // order of elements, resulting in the same hash. But now that we also hash
    // the length, they get distinct sequences of hashed data.
    assert_ne!(hash(&(&x, &y)), hash(&(&y, &x)));
}

// Regression test ported from `alloctests/tests/collections/eq_diff_len.rs`:
// comparing sets of different lengths must not compare their elements.
#[test]
fn btreeset_evil_eq() {
    use std::cmp::Ordering;

    #[derive(Debug, Clone, Copy, Hash)]
    struct Evil;

    impl PartialEq for Evil {
        fn eq(&self, _: &Self) -> bool {
            panic!("Evil::eq is evil");
        }
    }
    impl Eq for Evil {}

    impl PartialOrd for Evil {
        fn partial_cmp(&self, _: &Self) -> Option<Ordering> {
            Some(Ordering::Equal)
        }
    }

    impl Ord for Evil {
        fn cmp(&self, _: &Self) -> Ordering {
            Ordering::Equal
        }
    }

    let s1 = set_from_array([(0, Evil)]);
    let s2 = set_from_array([(0, Evil), (1, Evil)]);

    assert_eq!(false, s1 == s2);
}
