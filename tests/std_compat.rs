//! Tests adapted from 1.99.0 suites that were not part of the per-container
//! ports: `eq_diff_len.rs`, `autotraits.rs`, and `const_fns.rs`.

use core::cmp::Ordering;
use core::ops::Range;

use fallible_collections2::btree_map;
use fallible_collections2::vec_deque;
use fallible_collections2::{Alloc, BTreeMap, Vec as FVec, VecDeque};

/// A type whose equality panics, used to check that collections compare
/// lengths before elements.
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

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn evil_eq_works() {
    // Equal-length vectors compare their elements; `Evil::eq` panics, and the
    // panic is the test's own (not a `Vec` API panic), so catch it rather than
    // asserting with `#[should_panic]`.
    let v1 = FVec::from_array_in([Evil], Alloc::SYSTEM).unwrap();
    let v2 = FVec::from_array_in([Evil], Alloc::SYSTEM).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| v1 == v2));
    assert!(result.is_err());
}

#[test]
fn vec_evil_eq() {
    let v1 = FVec::from_array_in([Evil], Alloc::SYSTEM).unwrap();
    let v2 = FVec::from_array_in([Evil; 2], Alloc::SYSTEM).unwrap();
    assert!(!(v1 == v2));
}

#[test]
fn btreemap_evil_eq() {
    let m1 = BTreeMap::from_array_in([(0, Evil)], Alloc::SYSTEM).unwrap();
    let m2 = BTreeMap::from_array_in([(0, Evil), (1, Evil)], Alloc::SYSTEM).unwrap();
    assert!(!(m1 == m2));
}

// Adapted from `alloctests/tests/const_fns.rs`: our constructors take an
// allocator, but they remain usable in const context.
const EMPTY_VEC: FVec<usize> = FVec::new_in(Alloc::SYSTEM);
const EMPTY_MAP: BTreeMap<usize, usize> = BTreeMap::new_in(Alloc::SYSTEM);

#[test]
fn const_constructors() {
    assert!(EMPTY_VEC.is_empty());
    assert_eq!(EMPTY_MAP.len(), 0);
    assert!(EMPTY_MAP.is_empty());
}

fn require_sync<T: Sync>(_: T) {}
fn require_send_sync<T: Send + Sync>(_: T) {}

struct NotSend(#[allow(dead_code)] *const ());
unsafe impl Sync for NotSend {}

#[test]
fn btree_map_autotraits() {
    type M<'a> = BTreeMap<&'a u32, &'a u32>;

    require_send_sync(None::<btree_map::Iter<'_, &u32, &u32>>);
    require_sync(None::<btree_map::Iter<'_, u32, NotSend>>);
    require_send_sync(None::<M<'_>>);
    require_send_sync(
        None::<btree_map::ExtractIf<'_, &u32, &u32, Range<u32>, fn(&&u32, &mut &u32) -> bool>>,
    );
    require_send_sync(None::<btree_map::Entry<'_, &u32, &u32>>);
    require_send_sync(None::<btree_map::IntoIter<&u32, &u32>>);
    require_send_sync(None::<btree_map::IntoKeys<&u32, &u32>>);
    require_send_sync(None::<btree_map::IntoValues<&u32, &u32>>);
    require_send_sync(None::<btree_map::IterMut<'_, &u32, &u32>>);
    require_send_sync(None::<btree_map::Keys<'_, &u32, &u32>>);
    require_send_sync(None::<btree_map::OccupiedEntry<'_, &u32, &u32>>);
    require_send_sync(None::<btree_map::OccupiedError<'_, &u32, &u32>>);
    require_send_sync(None::<btree_map::Range<'_, &u32, &u32>>);
    require_send_sync(None::<btree_map::RangeMut<'_, &u32, &u32>>);
    require_send_sync(None::<btree_map::VacantEntry<'_, &u32, &u32>>);
    require_send_sync(None::<btree_map::Values<'_, &u32, &u32>>);
    require_send_sync(None::<btree_map::ValuesMut<'_, &u32, &u32>>);
}

#[test]
fn vec_deque_autotraits() {
    require_send_sync(None::<vec_deque::Drain<'_, &u32>>);
    require_send_sync(None::<vec_deque::IntoIter<&u32>>);
    require_send_sync(None::<vec_deque::Iter<'_, &u32>>);
    require_send_sync(None::<vec_deque::IterMut<'_, &u32>>);
    require_send_sync(None::<VecDeque<&u32>>);
}
