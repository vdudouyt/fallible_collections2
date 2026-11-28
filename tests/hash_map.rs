//! Tests ported from `library/std/src/collections/hash/map/tests.rs` in Rust
//! 1.99.0, plus the `HashMap`-specific regression tests from
//! `library/alloctests/tests/` and a set of allocation-failure tests.
//!
//! The standard suite is adapted to this crate's fallible API:
//!
//! * constructors take an explicit `Alloc` (`new_in`, `with_capacity_in`, ...),
//! * `insert`, `reserve`, `shrink_to_fit`, `entry`, `extend`, `clone_in`, and
//!   `from_iter_in` return `Result` and are unwrapped where the std test did
//!   not expect failure,
//! * trait-based construction (`Default`, `From`, `FromIterator`, `Extend`,
//!   `Clone`) is replaced with the corresponding inherent `*_in` method.
//!
//! See `hash_map_EXCLUSIONS.md` for the few tests that are disabled.

use std::cell::{RefCell, UnsafeCell};
use std::hash::{BuildHasher, BuildHasherDefault, Hash};
use std::panic::{AssertUnwindSafe, UnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread_local;

use fallible_collections2::hash_map::{
    DefaultHasher,
    Entry::{Occupied, Vacant},
    HashMap, RandomState,
};
use fallible_collections2::{Alloc, ReserveError};

// https://github.com/rust-lang/rust/issues/62301
#[test]
fn _assert_hashmap_is_unwind_safe() {
    fn assert_unwind_safe<T: UnwindSafe>() {}
    assert_unwind_safe::<HashMap<(), UnsafeCell<()>>>();
}

#[test]
fn test_zero_capacities() {
    type HM = HashMap<i32, i32>;

    let m = HM::new_in(Alloc::SYSTEM);
    assert_eq!(m.capacity(), 0);

    // `Default` is deliberately not implemented: constructors must take an
    // allocator. Use the same hasher/builder state as `Default` would.
    let m: HM = HM::with_hasher_in(RandomState::new(), Alloc::SYSTEM);
    assert_eq!(m.capacity(), 0);

    let m: HM = HM::with_hasher_in(RandomState::new(), Alloc::SYSTEM);
    assert_eq!(m.capacity(), 0);

    let m = HM::with_capacity_in(0, Alloc::SYSTEM).unwrap();
    assert_eq!(m.capacity(), 0);

    let m = HM::with_capacity_and_hasher_in(0, RandomState::new(), Alloc::SYSTEM).unwrap();
    assert_eq!(m.capacity(), 0);

    let mut m = HM::new_in(Alloc::SYSTEM);
    m.insert(1, 1).unwrap();
    m.insert(2, 2).unwrap();
    m.remove(&1);
    m.remove(&2);
    m.shrink_to_fit().unwrap();
    assert_eq!(m.capacity(), 0);

    let mut m = HM::new_in(Alloc::SYSTEM);
    m.reserve(0).unwrap();
    assert_eq!(m.capacity(), 0);
}

#[test]
fn test_create_capacity_zero() {
    let mut m = HashMap::with_capacity_in(0, Alloc::SYSTEM).unwrap();

    assert!(m.insert(1, 1).unwrap().is_none());

    assert!(m.contains_key(&1));
    assert!(!m.contains_key(&0));
}

#[test]
fn test_insert() {
    let mut m = HashMap::new_in(Alloc::SYSTEM);
    assert_eq!(m.len(), 0);
    assert!(m.insert(1, 2).unwrap().is_none());
    assert_eq!(m.len(), 1);
    assert!(m.insert(2, 4).unwrap().is_none());
    assert_eq!(m.len(), 2);
    assert_eq!(*m.get(&1).unwrap(), 2);
    assert_eq!(*m.get(&2).unwrap(), 4);
}

#[test]
fn test_clone() {
    let mut m = HashMap::new_in(Alloc::SYSTEM);
    assert_eq!(m.len(), 0);
    assert!(m.insert(1, 2).unwrap().is_none());
    assert_eq!(m.len(), 1);
    assert!(m.insert(2, 4).unwrap().is_none());
    assert_eq!(m.len(), 2);
    let m2 = m.clone_in(Alloc::SYSTEM).unwrap();
    assert_eq!(*m2.get(&1).unwrap(), 2);
    assert_eq!(*m2.get(&2).unwrap(), 4);
    assert_eq!(m2.len(), 2);
}

thread_local! { static DROP_VECTOR: RefCell<Vec<i32>> = RefCell::new(Vec::new()) }

#[derive(Hash, PartialEq, Eq)]
struct Droppable {
    k: usize,
}

impl Droppable {
    fn new(k: usize) -> Droppable {
        DROP_VECTOR.with(|slot| {
            slot.borrow_mut()[k] += 1;
        });

        Droppable { k }
    }
}

impl Drop for Droppable {
    fn drop(&mut self) {
        DROP_VECTOR.with(|slot| {
            slot.borrow_mut()[self.k] -= 1;
        });
    }
}

impl Clone for Droppable {
    fn clone(&self) -> Droppable {
        Droppable::new(self.k)
    }
}

#[test]
fn test_drops() {
    DROP_VECTOR.with(|slot| {
        *slot.borrow_mut() = vec![0; 200];
    });

    {
        let mut m = HashMap::new_in(Alloc::SYSTEM);

        DROP_VECTOR.with(|v| {
            for i in 0..200 {
                assert_eq!(v.borrow()[i], 0);
            }
        });

        for i in 0..100 {
            let d1 = Droppable::new(i);
            let d2 = Droppable::new(i + 100);
            m.insert(d1, d2).unwrap();
        }

        DROP_VECTOR.with(|v| {
            for i in 0..200 {
                assert_eq!(v.borrow()[i], 1);
            }
        });

        for i in 0..50 {
            let k = Droppable::new(i);
            let v = m.remove(&k);

            assert!(v.is_some());

            DROP_VECTOR.with(|v| {
                assert_eq!(v.borrow()[i], 1);
                assert_eq!(v.borrow()[i + 100], 1);
            });
        }

        DROP_VECTOR.with(|v| {
            for i in 0..50 {
                assert_eq!(v.borrow()[i], 0);
                assert_eq!(v.borrow()[i + 100], 0);
            }

            for i in 50..100 {
                assert_eq!(v.borrow()[i], 1);
                assert_eq!(v.borrow()[i + 100], 1);
            }
        });
    }

    DROP_VECTOR.with(|v| {
        for i in 0..200 {
            assert_eq!(v.borrow()[i], 0);
        }
    });
}

#[test]
fn test_into_iter_drops() {
    DROP_VECTOR.with(|v| {
        *v.borrow_mut() = vec![0; 200];
    });

    let hm = {
        let mut hm = HashMap::new_in(Alloc::SYSTEM);

        DROP_VECTOR.with(|v| {
            for i in 0..200 {
                assert_eq!(v.borrow()[i], 0);
            }
        });

        for i in 0..100 {
            let d1 = Droppable::new(i);
            let d2 = Droppable::new(i + 100);
            hm.insert(d1, d2).unwrap();
        }

        DROP_VECTOR.with(|v| {
            for i in 0..200 {
                assert_eq!(v.borrow()[i], 1);
            }
        });

        hm
    };

    // By the way, ensure that cloning doesn't screw up the dropping.
    drop(hm.clone_in(Alloc::SYSTEM).unwrap());

    {
        let mut half = hm.into_iter().take(50);

        DROP_VECTOR.with(|v| {
            for i in 0..200 {
                assert_eq!(v.borrow()[i], 1);
            }
        });

        for _ in half.by_ref() {}

        DROP_VECTOR.with(|v| {
            let nk = (0..100).filter(|&i| v.borrow()[i] == 1).count();

            let nv = (0..100).filter(|&i| v.borrow()[i + 100] == 1).count();

            assert_eq!(nk, 50);
            assert_eq!(nv, 50);
        });
    };

    DROP_VECTOR.with(|v| {
        for i in 0..200 {
            assert_eq!(v.borrow()[i], 0);
        }
    });
}

#[test]
fn test_empty_remove() {
    let mut m: HashMap<i32, bool> = HashMap::new_in(Alloc::SYSTEM);
    assert_eq!(m.remove(&0), None);
}

#[test]
fn test_empty_entry() {
    let mut m: HashMap<i32, bool> = HashMap::new_in(Alloc::SYSTEM);
    match m.entry(0).unwrap() {
        Occupied(_) => panic!(),
        Vacant(_) => {}
    }
    assert!(*m.entry(0).unwrap().or_insert(true));
    assert_eq!(m.len(), 1);
}

#[test]
fn test_empty_iter() {
    let mut m: HashMap<i32, bool> = HashMap::new_in(Alloc::SYSTEM);
    assert_eq!(m.drain().next(), None);
    assert_eq!(m.keys().next(), None);
    assert_eq!(m.values().next(), None);
    assert_eq!(m.values_mut().next(), None);
    assert_eq!(m.iter().next(), None);
    assert_eq!(m.iter_mut().next(), None);
    assert_eq!(m.len(), 0);
    assert!(m.is_empty());
    assert_eq!(m.into_iter().next(), None);
}

#[test]
fn test_lots_of_insertions() {
    let mut m = HashMap::new_in(Alloc::SYSTEM);

    // Try this a few times to make sure we never screw up the hashmap's
    // internal state.
    let loops = if cfg!(miri) { 2 } else { 10 };
    for _ in 0..loops {
        assert!(m.is_empty());

        let count = if cfg!(miri) { 66 } else { 1001 };

        for i in 1..count {
            assert!(m.insert(i, i).unwrap().is_none());

            for j in 1..=i {
                let r = m.get(&j);
                assert_eq!(r, Some(&j));
            }

            for j in i + 1..count {
                let r = m.get(&j);
                assert_eq!(r, None);
            }
        }

        for i in count..(2 * count) {
            assert!(!m.contains_key(&i));
        }

        // remove forwards
        for i in 1..count {
            assert!(m.remove(&i).is_some());

            for j in 1..=i {
                assert!(!m.contains_key(&j));
            }

            for j in i + 1..count {
                assert!(m.contains_key(&j));
            }
        }

        for i in 1..count {
            assert!(!m.contains_key(&i));
        }

        for i in 1..count {
            assert!(m.insert(i, i).unwrap().is_none());
        }

        // remove backwards
        for i in (1..count).rev() {
            assert!(m.remove(&i).is_some());

            for j in i..count {
                assert!(!m.contains_key(&j));
            }

            for j in 1..i {
                assert!(m.contains_key(&j));
            }
        }
    }
}

#[test]
fn test_find_mut() {
    let mut m = HashMap::new_in(Alloc::SYSTEM);
    assert!(m.insert(1, 12).unwrap().is_none());
    assert!(m.insert(2, 8).unwrap().is_none());
    assert!(m.insert(5, 14).unwrap().is_none());
    let new = 100;
    match m.get_mut(&5) {
        None => panic!(),
        Some(x) => *x = new,
    }
    assert_eq!(m.get(&5), Some(&new));
}

#[test]
fn test_insert_overwrite() {
    let mut m = HashMap::new_in(Alloc::SYSTEM);
    assert!(m.insert(1, 2).unwrap().is_none());
    assert_eq!(*m.get(&1).unwrap(), 2);
    assert!(!m.insert(1, 3).unwrap().is_none());
    assert_eq!(*m.get(&1).unwrap(), 3);
}

#[test]
fn test_insert_conflicts() {
    let mut m = HashMap::with_capacity_in(4, Alloc::SYSTEM).unwrap();
    assert!(m.insert(1, 2).unwrap().is_none());
    assert!(m.insert(5, 3).unwrap().is_none());
    assert!(m.insert(9, 4).unwrap().is_none());
    assert_eq!(*m.get(&9).unwrap(), 4);
    assert_eq!(*m.get(&5).unwrap(), 3);
    assert_eq!(*m.get(&1).unwrap(), 2);
}

#[test]
fn test_conflict_remove() {
    let mut m = HashMap::with_capacity_in(4, Alloc::SYSTEM).unwrap();
    assert!(m.insert(1, 2).unwrap().is_none());
    assert_eq!(*m.get(&1).unwrap(), 2);
    assert!(m.insert(5, 3).unwrap().is_none());
    assert_eq!(*m.get(&1).unwrap(), 2);
    assert_eq!(*m.get(&5).unwrap(), 3);
    assert!(m.insert(9, 4).unwrap().is_none());
    assert_eq!(*m.get(&1).unwrap(), 2);
    assert_eq!(*m.get(&5).unwrap(), 3);
    assert_eq!(*m.get(&9).unwrap(), 4);
    assert!(m.remove(&1).is_some());
    assert_eq!(*m.get(&9).unwrap(), 4);
    assert_eq!(*m.get(&5).unwrap(), 3);
}

#[test]
fn test_is_empty() {
    let mut m = HashMap::with_capacity_in(4, Alloc::SYSTEM).unwrap();
    assert!(m.insert(1, 2).unwrap().is_none());
    assert!(!m.is_empty());
    assert!(m.remove(&1).is_some());
    assert!(m.is_empty());
}

#[test]
fn test_remove() {
    let mut m = HashMap::new_in(Alloc::SYSTEM);
    m.insert(1, 2).unwrap();
    assert_eq!(m.remove(&1), Some(2));
    assert_eq!(m.remove(&1), None);
}

#[test]
fn test_remove_entry() {
    let mut m = HashMap::new_in(Alloc::SYSTEM);
    m.insert(1, 2).unwrap();
    assert_eq!(m.remove_entry(&1), Some((1, 2)));
    assert_eq!(m.remove(&1), None);
}

#[test]
fn test_iterate() {
    let mut m = HashMap::with_capacity_in(4, Alloc::SYSTEM).unwrap();
    for i in 0..32 {
        assert!(m.insert(i, i * 2).unwrap().is_none());
    }
    assert_eq!(m.len(), 32);

    let mut observed: u32 = 0;

    for (k, v) in &m {
        assert_eq!(*v, *k * 2);
        observed |= 1 << *k;
    }
    assert_eq!(observed, 0xFFFF_FFFF);
}

#[test]
fn test_keys() {
    let pairs = [(1, 'a'), (2, 'b'), (3, 'c')];
    let map = HashMap::from_iter_in(pairs, Alloc::SYSTEM).unwrap();
    let keys: Vec<_> = map.keys().cloned().collect();
    assert_eq!(keys.len(), 3);
    assert!(keys.contains(&1));
    assert!(keys.contains(&2));
    assert!(keys.contains(&3));
}

#[test]
fn test_values() {
    let pairs = [(1, 'a'), (2, 'b'), (3, 'c')];
    let map = HashMap::from_iter_in(pairs, Alloc::SYSTEM).unwrap();
    let values: Vec<_> = map.values().cloned().collect();
    assert_eq!(values.len(), 3);
    assert!(values.contains(&'a'));
    assert!(values.contains(&'b'));
    assert!(values.contains(&'c'));
}

#[test]
fn test_values_mut() {
    let pairs = [(1, 1), (2, 2), (3, 3)];
    let mut map = HashMap::from_iter_in(pairs, Alloc::SYSTEM).unwrap();
    for value in map.values_mut() {
        *value = (*value) * 2
    }
    let values: Vec<_> = map.values().cloned().collect();
    assert_eq!(values.len(), 3);
    assert!(values.contains(&2));
    assert!(values.contains(&4));
    assert!(values.contains(&6));
}

#[test]
fn test_into_keys() {
    let pairs = [(1, 'a'), (2, 'b'), (3, 'c')];
    let map = HashMap::from_iter_in(pairs, Alloc::SYSTEM).unwrap();
    let keys: Vec<_> = map.into_keys().collect();

    assert_eq!(keys.len(), 3);
    assert!(keys.contains(&1));
    assert!(keys.contains(&2));
    assert!(keys.contains(&3));
}

#[test]
fn test_into_values() {
    let pairs = [(1, 'a'), (2, 'b'), (3, 'c')];
    let map = HashMap::from_iter_in(pairs, Alloc::SYSTEM).unwrap();
    let values: Vec<_> = map.into_values().collect();

    assert_eq!(values.len(), 3);
    assert!(values.contains(&'a'));
    assert!(values.contains(&'b'));
    assert!(values.contains(&'c'));
}

#[test]
fn test_find() {
    let mut m = HashMap::new_in(Alloc::SYSTEM);
    assert!(m.get(&1).is_none());
    m.insert(1, 2).unwrap();
    match m.get(&1) {
        None => panic!(),
        Some(v) => assert_eq!(*v, 2),
    }
}

#[test]
fn test_eq() {
    let mut m1 = HashMap::new_in(Alloc::SYSTEM);
    m1.insert(1, 2).unwrap();
    m1.insert(2, 3).unwrap();
    m1.insert(3, 4).unwrap();

    let mut m2 = HashMap::new_in(Alloc::SYSTEM);
    m2.insert(1, 2).unwrap();
    m2.insert(2, 3).unwrap();

    assert!(m1 != m2);

    m2.insert(3, 4).unwrap();

    assert_eq!(m1, m2);
}

#[test]
fn test_show() {
    let mut map = HashMap::new_in(Alloc::SYSTEM);
    let empty: HashMap<i32, i32> = HashMap::new_in(Alloc::SYSTEM);

    map.insert(1, 2).unwrap();
    map.insert(3, 4).unwrap();

    let map_str = format!("{map:?}");

    assert!(map_str == "{1: 2, 3: 4}" || map_str == "{3: 4, 1: 2}");
    assert_eq!(format!("{empty:?}"), "{}");
}

#[test]
fn test_reserve_shrink_to_fit() {
    let mut m = HashMap::new_in(Alloc::SYSTEM);
    m.insert(0, 0).unwrap();
    m.remove(&0);
    assert!(m.capacity() >= m.len());
    for i in 0..128 {
        m.insert(i, i).unwrap();
    }
    m.reserve(256).unwrap();

    let usable_cap = m.capacity();
    for i in 128..(128 + 256) {
        m.insert(i, i).unwrap();
        assert_eq!(m.capacity(), usable_cap);
    }

    for i in 100..(128 + 256) {
        assert_eq!(m.remove(&i), Some(i));
    }
    m.shrink_to_fit().unwrap();

    assert_eq!(m.len(), 100);
    assert!(!m.is_empty());
    assert!(m.capacity() >= m.len());

    for i in 0..100 {
        assert_eq!(m.remove(&i), Some(i));
    }
    m.shrink_to_fit().unwrap();
    m.insert(0, 0).unwrap();

    assert_eq!(m.len(), 1);
    assert!(m.capacity() >= m.len());
    assert_eq!(m.remove(&0), Some(0));
}

#[test]
fn test_from_iter() {
    let xs = [(1, 1), (2, 2), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6)];

    let map = HashMap::from_iter_in(xs.iter().cloned(), Alloc::SYSTEM).unwrap();

    for &(k, v) in &xs {
        assert_eq!(map.get(&k), Some(&v));
    }

    assert_eq!(map.iter().len(), xs.len() - 1);
}

#[test]
fn test_size_hint() {
    let xs = [(1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6)];

    let map = HashMap::from_iter_in(xs.iter().cloned(), Alloc::SYSTEM).unwrap();

    let mut iter = map.iter();

    for _ in iter.by_ref().take(3) {}

    assert_eq!(iter.size_hint(), (3, Some(3)));
}

#[test]
fn test_iter_len() {
    let xs = [(1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6)];

    let map = HashMap::from_iter_in(xs.iter().cloned(), Alloc::SYSTEM).unwrap();

    let mut iter = map.iter();

    for _ in iter.by_ref().take(3) {}

    assert_eq!(iter.len(), 3);
}

#[test]
fn test_mut_size_hint() {
    let xs = [(1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6)];

    let mut map = HashMap::from_iter_in(xs.iter().cloned(), Alloc::SYSTEM).unwrap();

    let mut iter = map.iter_mut();

    for _ in iter.by_ref().take(3) {}

    assert_eq!(iter.size_hint(), (3, Some(3)));
}

#[test]
fn test_iter_mut_len() {
    let xs = [(1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6)];

    let mut map = HashMap::from_iter_in(xs.iter().cloned(), Alloc::SYSTEM).unwrap();

    let mut iter = map.iter_mut();

    for _ in iter.by_ref().take(3) {}

    assert_eq!(iter.len(), 3);
}

#[test]
fn test_index() {
    let mut map = HashMap::new_in(Alloc::SYSTEM);

    map.insert(1, 2).unwrap();
    map.insert(2, 1).unwrap();
    map.insert(3, 4).unwrap();

    // `Index` is not implemented: indexing is a public-API panic. The
    // standard test's `map[&2]` becomes `get`.
    assert_eq!(map.get(&2), Some(&1));
}

#[test]
fn test_index_nonexistent() {
    let mut map = HashMap::new_in(Alloc::SYSTEM);

    map.insert(1, 2).unwrap();
    map.insert(2, 1).unwrap();
    map.insert(3, 4).unwrap();

    // The standard test is `#[should_panic]` because `Index` panics on a
    // missing key. Without `Index`, the equivalent panic-free observation is
    // that the lookup returns `None`.
    assert_eq!(map.get(&4), None);
}

#[test]
fn test_get_disjoint_mut() {
    let mut map = HashMap::new_in(Alloc::SYSTEM);
    map.insert(1, 10).unwrap();
    map.insert(2, 20).unwrap();

    {
        let [first, second, missing] = map.get_disjoint_mut([&1, &2, &3]).unwrap();
        assert_eq!(first, Some(&mut 10));
        assert_eq!(second, Some(&mut 20));
        assert_eq!(missing, None);
    }

    // Duplicate keys are reported, not a panic, and no references escape.
    assert_eq!(
        map.get_disjoint_mut([&1, &1]).err(),
        Some(fallible_collections2::hash_map::GetDisjointMutError::OverlappingKeys)
    );
    assert_eq!(
        map.get_disjoint_mut([&3, &3]).err(),
        Some(fallible_collections2::hash_map::GetDisjointMutError::OverlappingKeys)
    );

    // Missing keys still work when they are distinct.
    let [a, b] = map.get_disjoint_mut([&3, &4]).unwrap();
    assert!(a.is_none() && b.is_none());
}

#[test]
fn test_entry() {
    let xs = [(1, 10), (2, 20), (3, 30), (4, 40), (5, 50), (6, 60)];

    let mut map = HashMap::from_iter_in(xs.iter().cloned(), Alloc::SYSTEM).unwrap();

    // Existing key (insert)
    match map.entry(1).unwrap() {
        Vacant(_) => unreachable!(),
        Occupied(mut view) => {
            assert_eq!(view.get(), &10);
            assert_eq!(view.insert(100), 10);
        }
    }
    assert_eq!(map.get(&1).unwrap(), &100);
    assert_eq!(map.len(), 6);

    // Existing key (update)
    match map.entry(2).unwrap() {
        Vacant(_) => unreachable!(),
        Occupied(mut view) => {
            let v = view.get_mut();
            let new_v = (*v) * 10;
            *v = new_v;
        }
    }
    assert_eq!(map.get(&2).unwrap(), &200);
    assert_eq!(map.len(), 6);

    // Existing key (take)
    match map.entry(3).unwrap() {
        Vacant(_) => unreachable!(),
        Occupied(view) => {
            assert_eq!(view.remove(), 30);
        }
    }
    assert_eq!(map.get(&3), None);
    assert_eq!(map.len(), 5);

    // Inexistent key (insert)
    match map.entry(10).unwrap() {
        Occupied(_) => unreachable!(),
        Vacant(view) => {
            assert_eq!(*view.insert(1000), 1000);
        }
    }
    assert_eq!(map.get(&10).unwrap(), &1000);
    assert_eq!(map.len(), 6);
}

#[test]
fn test_entry_take_doesnt_corrupt() {
    // Test for #19292. The standard test uses `rand`; a small deterministic
    // LCG keeps this dependency-free while exercising the same sequence of
    // insertions, removals and entry lookups.
    fn check(m: &HashMap<i32, ()>) {
        for k in m.keys() {
            assert!(m.contains_key(k), "{k} is in keys() but not in the map?");
        }
    }

    struct Lcg(u64);
    impl Lcg {
        fn gen_range_neg10_10(&mut self) -> i32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (((self.0 >> 33) % 20) as i32) - 10
        }
    }

    let mut m = HashMap::new_in(Alloc::SYSTEM);
    let mut rng = Lcg(0x1234_5678_9abc_def0);

    // Populate the map with some items.
    for _ in 0..50 {
        let x = rng.gen_range_neg10_10();
        m.insert(x, ()).unwrap();
    }

    for _ in 0..1000 {
        let x = rng.gen_range_neg10_10();
        match m.entry(x).unwrap() {
            Vacant(_) => {}
            Occupied(e) => {
                e.remove();
            }
        }

        check(&m);
    }
}

#[test]
fn test_extend_ref() {
    let mut a = HashMap::new_in(Alloc::SYSTEM);
    a.insert(1, "one").unwrap();
    let mut b = HashMap::new_in(Alloc::SYSTEM);
    b.insert(2, "two").unwrap();
    b.insert(3, "three").unwrap();

    a.extend(b.iter().map(|(&k, &v)| (k, v))).unwrap();

    assert_eq!(a.len(), 3);
    assert_eq!(a.get(&1), Some(&"one"));
    assert_eq!(a.get(&2), Some(&"two"));
    assert_eq!(a.get(&3), Some(&"three"));
}

#[test]
fn test_capacity_not_less_than_len() {
    let mut a = HashMap::new_in(Alloc::SYSTEM);
    let mut item = 0;

    for _ in 0..116 {
        a.insert(item, 0).unwrap();
        item += 1;
    }

    assert!(a.capacity() > a.len());

    let free = a.capacity() - a.len();
    for _ in 0..free {
        a.insert(item, 0).unwrap();
        item += 1;
    }

    assert_eq!(a.len(), a.capacity());

    // Insert at capacity should cause allocation.
    a.insert(item, 0).unwrap();
    assert!(a.capacity() > a.len());
}

#[test]
fn test_occupied_entry_key() {
    let mut a = HashMap::new_in(Alloc::SYSTEM);
    let key = "hello there";
    let value = "value goes here";
    assert!(a.is_empty());
    a.insert(key, value).unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(a.get(key), Some(&value));

    match a.entry(key).unwrap() {
        Vacant(_) => panic!(),
        Occupied(e) => assert_eq!(key, *e.key()),
    }
    assert_eq!(a.len(), 1);
    assert_eq!(a.get(key), Some(&value));
}

#[test]
fn test_vacant_entry_key() {
    let mut a = HashMap::new_in(Alloc::SYSTEM);
    let key = "hello there";
    let value = "value goes here";

    assert!(a.is_empty());
    match a.entry(key).unwrap() {
        Occupied(_) => panic!(),
        Vacant(e) => {
            assert_eq!(key, *e.key());
            e.insert(value);
        }
    }
    assert_eq!(a.len(), 1);
    assert_eq!(a.get(key), Some(&value));
}

#[test]
fn test_retain() {
    let mut map = HashMap::from_iter_in((0..100).map(|x| (x, x * 10)), Alloc::SYSTEM).unwrap();

    map.retain(|&k, _| k % 2 == 0);
    assert_eq!(map.len(), 50);
    assert_eq!(map.get(&2), Some(&20));
    assert_eq!(map.get(&4), Some(&40));
    assert_eq!(map.get(&6), Some(&60));
}

#[test]
#[cfg_attr(miri, ignore)] // Miri does not support signalling OOM
#[cfg_attr(target_os = "android", ignore)] // Android used in CI has a broken dlmalloc
fn test_try_reserve() {
    let mut empty_bytes: HashMap<u8, u8> = HashMap::new_in(Alloc::SYSTEM);

    const MAX_USIZE: usize = usize::MAX;

    assert!(
        matches!(
            empty_bytes.reserve(MAX_USIZE),
            Err(ReserveError::CapacityOverflow)
        ),
        "usize::MAX should trigger an overflow!"
    );

    if let Err(ReserveError::AllocationFailed) = empty_bytes.reserve(MAX_USIZE / 16) {
    } else {
        // This may succeed if there is enough free memory. Attempt to
        // allocate a few more hashmaps to ensure the allocation will fail.
        let mut empty_bytes2: HashMap<u8, u8> = HashMap::new_in(Alloc::SYSTEM);
        let _ = empty_bytes2.reserve(MAX_USIZE / 16);
        let mut empty_bytes3: HashMap<u8, u8> = HashMap::new_in(Alloc::SYSTEM);
        let _ = empty_bytes3.reserve(MAX_USIZE / 16);
        let mut empty_bytes4: HashMap<u8, u8> = HashMap::new_in(Alloc::SYSTEM);
        assert!(
            matches!(
                empty_bytes4.reserve(MAX_USIZE / 16),
                Err(ReserveError::AllocationFailed)
            ),
            "usize::MAX / 16 should trigger an OOM!"
        );
    }
}

mod test_extract_if {
    use super::*;

    trait EqSorted: Iterator {
        fn eq_sorted<I: IntoIterator<Item = Self::Item>>(self, other: I) -> bool;
    }

    impl<T: Iterator> EqSorted for T
    where
        T::Item: Eq + Ord,
    {
        fn eq_sorted<I: IntoIterator<Item = Self::Item>>(self, other: I) -> bool {
            let mut v: Vec<_> = self.collect();
            v.sort_unstable();
            v.into_iter().eq(other)
        }
    }

    #[test]
    fn empty() {
        let mut map: HashMap<i32, i32> = HashMap::new_in(Alloc::SYSTEM);
        map.extract_if(|_, _| unreachable!("there's nothing to decide on"))
            .for_each(drop);
        assert!(map.is_empty());
    }

    #[test]
    fn consuming_nothing() {
        let pairs = (0..3).map(|i| (i, i));
        let mut map = HashMap::from_iter_in(pairs, Alloc::SYSTEM).unwrap();
        assert!(map.extract_if(|_, _| false).eq_sorted(std::iter::empty()));
        assert_eq!(map.len(), 3);
    }

    #[test]
    fn consuming_all() {
        let pairs = (0..3).map(|i| (i, i));
        let mut map = HashMap::from_iter_in(pairs.clone(), Alloc::SYSTEM).unwrap();
        assert!(map.extract_if(|_, _| true).eq_sorted(pairs));
        assert!(map.is_empty());
    }

    #[test]
    fn mutating_and_keeping() {
        let pairs = (0..3).map(|i| (i, i));
        let mut map = HashMap::from_iter_in(pairs, Alloc::SYSTEM).unwrap();
        assert!(
            map.extract_if(|_, v| {
                *v += 6;
                false
            })
            .eq_sorted(std::iter::empty())
        );
        assert!(map.keys().copied().eq_sorted(0..3));
        assert!(map.values().copied().eq_sorted(6..9));
    }

    #[test]
    fn mutating_and_removing() {
        let pairs = (0..3).map(|i| (i, i));
        let mut map = HashMap::from_iter_in(pairs, Alloc::SYSTEM).unwrap();
        assert!(
            map.extract_if(|_, v| {
                *v += 6;
                true
            })
            .eq_sorted((0..3).map(|i| (i, i + 6)))
        );
        assert!(map.is_empty());
    }

    #[test]
    #[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
    fn drop_panic_leak() {
        static PREDS: AtomicUsize = AtomicUsize::new(0);
        static DROPS: AtomicUsize = AtomicUsize::new(0);

        struct D;
        impl Drop for D {
            fn drop(&mut self) {
                if DROPS.fetch_add(1, Ordering::SeqCst) == 1 {
                    panic!("panic in `drop`");
                }
            }
        }

        let map = HashMap::from_iter_in((0..3).map(|i| (i, D)), Alloc::SYSTEM).unwrap();
        let mut map = map;

        catch_unwind(move || {
            map.extract_if(|_, _| {
                PREDS.fetch_add(1, Ordering::SeqCst);
                true
            })
            .for_each(drop)
        })
        .unwrap_err();

        assert_eq!(PREDS.load(Ordering::SeqCst), 2);
        assert_eq!(DROPS.load(Ordering::SeqCst), 3);
    }

    #[test]
    #[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
    fn pred_panic_leak() {
        static PREDS: AtomicUsize = AtomicUsize::new(0);
        static DROPS: AtomicUsize = AtomicUsize::new(0);

        struct D;
        impl Drop for D {
            fn drop(&mut self) {
                DROPS.fetch_add(1, Ordering::SeqCst);
            }
        }

        let mut map = HashMap::from_iter_in((0..3).map(|i| (i, D)), Alloc::SYSTEM).unwrap();

        catch_unwind(AssertUnwindSafe(|| {
            map.extract_if(|_, _| match PREDS.fetch_add(1, Ordering::SeqCst) {
                0 => true,
                _ => panic!(),
            })
            .for_each(drop)
        }))
        .unwrap_err();

        assert_eq!(PREDS.load(Ordering::SeqCst), 2);
        assert_eq!(DROPS.load(Ordering::SeqCst), 1);
        assert_eq!(map.len(), 2);
    }

    // Same as above, but attempt to use the iterator again after the panic in the predicate
    #[test]
    #[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
    fn pred_panic_reuse() {
        static PREDS: AtomicUsize = AtomicUsize::new(0);
        static DROPS: AtomicUsize = AtomicUsize::new(0);

        struct D;
        impl Drop for D {
            fn drop(&mut self) {
                DROPS.fetch_add(1, Ordering::SeqCst);
            }
        }

        let mut map = HashMap::from_iter_in((0..3).map(|i| (i, D)), Alloc::SYSTEM).unwrap();

        {
            let mut it = map.extract_if(|_, _| match PREDS.fetch_add(1, Ordering::SeqCst) {
                0 => true,
                _ => panic!(),
            });
            catch_unwind(AssertUnwindSafe(|| while it.next().is_some() {})).unwrap_err();
            // Iterator behavior after a panic is explicitly unspecified,
            // so this is just the current implementation:
            let result = catch_unwind(AssertUnwindSafe(|| it.next()));
            assert!(result.is_err());
        }

        assert_eq!(PREDS.load(Ordering::SeqCst), 3);
        assert_eq!(DROPS.load(Ordering::SeqCst), 1);
        assert_eq!(map.len(), 2);
    }
}

#[test]
fn from_array() {
    let map = HashMap::from_iter_in([(1, 2), (3, 4)], Alloc::SYSTEM).unwrap();
    let unordered_duplicates =
        HashMap::from_iter_in([(3, 4), (1, 2), (1, 2)], Alloc::SYSTEM).unwrap();
    assert_eq!(map, unordered_duplicates);

    // This next line must infer the hasher type parameter. If you make a
    // change that causes this line to no longer infer, that's a problem!
    let _must_not_require_type_annotation = HashMap::from_iter_in([(1, 2)], Alloc::SYSTEM).unwrap();
}

#[test]
fn const_with_hasher() {
    // The standard test uses `HashMap::with_hasher` (and `Default`) without an
    // allocator. This port requires the allocator argument, but the
    // constructor remains `const`.
    const X: HashMap<(), (), BuildHasherDefault<DefaultHasher>> =
        HashMap::with_hasher_in(BuildHasherDefault::new(), Alloc::SYSTEM);
    let mut x = X;
    assert_eq!(x.len(), 0);
    x.insert((), ()).unwrap();
    assert_eq!(x.len(), 1);

    // It *is* possible to do this without using the `BuildHasherDefault` type.
    struct MyBuildDefaultHasher;
    impl BuildHasher for MyBuildDefaultHasher {
        type Hasher = DefaultHasher;

        fn build_hasher(&self) -> Self::Hasher {
            DefaultHasher::new()
        }
    }

    const Y: HashMap<(), (), MyBuildDefaultHasher> =
        HashMap::with_hasher_in(MyBuildDefaultHasher, Alloc::SYSTEM);
    let mut y = Y;
    assert_eq!(y.len(), 0);
    y.insert((), ()).unwrap();
    assert_eq!(y.len(), 1);

    const Z: HashMap<(), (), BuildHasherDefault<DefaultHasher>> =
        HashMap::with_hasher_in(BuildHasherDefault::new(), Alloc::SYSTEM);
    assert_eq!(X, Z);
}

// Regression test from `library/alloctests/tests/collections/eq_diff_len.rs`:
// `PartialEq` must not compare elements when the lengths differ.
#[test]
fn hashmap_evil_eq() {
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

    let m1 = HashMap::from_iter_in([(0, Evil)], Alloc::SYSTEM).unwrap();
    let m2 = HashMap::from_iter_in([(0, Evil), (1, Evil)], Alloc::SYSTEM).unwrap();

    assert_eq!(false, m1 == m2);
}

// Regression test from `library/alloctests/tests/vec.rs` (HashMap portion of
// `zst_collections_iter_nth_back_regression`).
#[test]
fn zst_into_values_nth_regression() {
    #[repr(align(8))]
    #[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Clone, Copy)]
    struct Thing;

    let mut hash_map = HashMap::new_in(Alloc::SYSTEM);
    hash_map.insert(1, Thing).unwrap();
    hash_map.insert(2, Thing).unwrap();
    let _ = hash_map.into_values().nth(1);
}

// ---------------------------------------------------------------------------
// Allocation-failure tests
// ---------------------------------------------------------------------------

mod fallible {
    use super::*;
    use std::ffi::c_void;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    static FAIL_NEXT: AtomicBool = AtomicBool::new(false);
    static ALLOCS: AtomicUsize = AtomicUsize::new(0);
    static FREES: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
        ALLOCS.fetch_add(1, Ordering::SeqCst);
        if FAIL_NEXT.load(Ordering::SeqCst) {
            std::ptr::null_mut()
        } else {
            unsafe { libc::malloc(size) }
        }
    }

    unsafe extern "C" fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
        if FAIL_NEXT.load(Ordering::SeqCst) {
            std::ptr::null_mut()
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

    #[test]
    fn insert_failure_leaves_map_unchanged() {
        let _guard = reset();
        FAIL_NEXT.store(true, Ordering::SeqCst);

        let mut map = HashMap::<u64, u64>::new_in(MOCK);
        assert_eq!(map.insert(1, 2), Err(ReserveError::AllocationFailed));
        assert!(map.is_empty());
        assert_eq!(map.capacity(), 0);

        // Once the allocator recovers the same map can be used again.
        FAIL_NEXT.store(false, Ordering::SeqCst);
        map.insert(1, 2).unwrap();
        assert_eq!(map.get(&1), Some(&2));
    }

    #[test]
    fn reserve_failure_preserves_contents() {
        let _guard = reset();

        let mut map = HashMap::<u32, u32>::new_in(MOCK);
        for i in 0..4 {
            map.insert(i, i * 2).unwrap();
        }
        let capacity = map.capacity();

        FAIL_NEXT.store(true, Ordering::SeqCst);
        assert_eq!(map.reserve(1000), Err(ReserveError::AllocationFailed));
        assert_eq!(map.len(), 4);
        for i in 0..4 {
            assert_eq!(map.get(&i), Some(&(i * 2)));
        }
        assert_eq!(map.capacity(), capacity);

        FAIL_NEXT.store(false, Ordering::SeqCst);
        map.reserve(1000).unwrap();
        assert!(map.capacity() >= 1004);
    }

    #[test]
    fn with_capacity_failure_is_reported() {
        let _guard = reset();
        FAIL_NEXT.store(true, Ordering::SeqCst);

        assert_eq!(
            HashMap::<u64, u64>::with_capacity_in(1000, MOCK).err(),
            Some(ReserveError::AllocationFailed)
        );
    }

    #[test]
    fn capacity_overflow_is_reported() {
        let _guard = reset();

        assert_eq!(
            HashMap::<u64, u64>::with_capacity_in(usize::MAX, MOCK).err(),
            Some(ReserveError::CapacityOverflow)
        );
        // No allocation should have been attempted.
        assert_eq!(ALLOCS.load(Ordering::SeqCst), 0);

        let mut map = HashMap::<u64, u64>::new_in(MOCK);
        assert_eq!(map.reserve(usize::MAX), Err(ReserveError::CapacityOverflow));
    }

    #[test]
    fn updating_existing_key_at_capacity_does_not_allocate() {
        let _guard = reset();

        let mut map = HashMap::<u32, u32>::with_capacity_in(16, MOCK).unwrap();
        let capacity = map.capacity();
        for i in 0..capacity as u32 {
            map.insert(i, i).unwrap();
        }
        assert_eq!(map.len(), capacity);

        // Replacing a value never needs more memory, even when the table has
        // no growth left. If this path tried to reserve, the failure would
        // surface here.
        FAIL_NEXT.store(true, Ordering::SeqCst);
        assert_eq!(map.insert(0, 100).unwrap(), Some(0));
        assert_eq!(map.get(&0), Some(&100));

        // A genuinely new key still reports the failure.
        assert_eq!(map.insert(u32::MAX, 1), Err(ReserveError::AllocationFailed));
        assert_eq!(map.len(), capacity);
    }

    #[test]
    fn entry_failure_is_reported() {
        let _guard = reset();
        FAIL_NEXT.store(true, Ordering::SeqCst);

        let mut map = HashMap::<u32, u32>::new_in(MOCK);
        assert_eq!(map.entry(1).err(), Some(ReserveError::AllocationFailed));
        assert!(map.is_empty());

        FAIL_NEXT.store(false, Ordering::SeqCst);
        assert_eq!(*map.entry(1).unwrap().or_insert(10), 10);
    }

    #[test]
    fn shrink_failure_preserves_contents() {
        let _guard = reset();

        let mut map = HashMap::<u32, u32>::with_capacity_in(100, MOCK).unwrap();
        for i in 0..4 {
            map.insert(i, i).unwrap();
        }
        let capacity = map.capacity();

        FAIL_NEXT.store(true, Ordering::SeqCst);
        assert_eq!(map.shrink_to_fit(), Err(ReserveError::AllocationFailed));
        assert_eq!(map.len(), 4);
        assert_eq!(map.capacity(), capacity);

        FAIL_NEXT.store(false, Ordering::SeqCst);
        map.shrink_to_fit().unwrap();
        assert!(map.capacity() >= 4);
        for i in 0..4 {
            assert_eq!(map.get(&i), Some(&i));
        }
    }

    #[test]
    fn clone_failure_is_reported() {
        let _guard = reset();

        let mut map = HashMap::<u32, u32>::new_in(MOCK);
        for i in 0..4 {
            map.insert(i, i).unwrap();
        }

        FAIL_NEXT.store(true, Ordering::SeqCst);
        assert_eq!(
            map.clone_in(MOCK).err(),
            Some(ReserveError::AllocationFailed)
        );
        assert_eq!(map.len(), 4);
    }

    #[test]
    fn map_is_freed_with_mock_allocator() {
        let _guard = reset();

        let frees_before = FREES.load(Ordering::SeqCst);
        {
            let mut map = HashMap::<u32, u32>::new_in(MOCK);
            for i in 0..100 {
                map.insert(i, i).unwrap();
            }
            assert!(ALLOCS.load(Ordering::SeqCst) > 0);
        }
        assert!(FREES.load(Ordering::SeqCst) > frees_before);
    }

    #[test]
    fn overaligned_entries_are_supported() {
        let _guard = reset();

        #[repr(align(256))]
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        struct Aligned(u64);

        let mut map = HashMap::<Aligned, Aligned>::new_in(MOCK);
        for i in 0..1000 {
            map.insert(Aligned(i), Aligned(i + 1)).unwrap();
        }
        for i in 0..1000 {
            assert_eq!(map.get(&Aligned(i)), Some(&Aligned(i + 1)));
        }
        assert_eq!(map.len(), 1000);

        drop(map);
    }
}
