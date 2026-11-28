//! Ported and adapted from Rust 1.99.0.
//!
//! Sources:
//! * `library/alloc/src/collections/linked_list/tests.rs`
//! * `library/alloctests/tests/linked_list.rs`
//! * `library/alloctests/tests/autotraits.rs` (`test_linked_list`)
//! * `library/alloctests/tests/collections/eq_diff_len.rs` (`linkedlist_evil_eq`)
//! * `library/alloctests/tests/vec.rs`
//!   (`zst_collections_iter_nth_back_regression`, linked-list part)
//!
//! Dual-licensed MIT OR Apache-2.0. See `linked_list_EXCLUSIONS.md` for the
//! adaptations and for the one std test item that is intentionally excluded.

// The ported tests use the system allocator and unwrap successful
// allocations. Allocation-failure behavior is covered by
// `tests/linked_list_fallible.rs`.
#![allow(unused_must_use)]

use core::ffi::c_void;
use core::hash::{Hash, Hasher};
use std::hash::DefaultHasher;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use fallible_collections2::linked_list::{Cursor, CursorMut, IntoIter, Iter, IterMut, ListError};
use fallible_collections2::{Alloc, LinkedList};

const A: Alloc = Alloc::SYSTEM;

fn list_from<T: Clone>(v: &[T]) -> LinkedList<T> {
    LinkedList::from_iter_in(v.iter().cloned(), A).unwrap()
}

fn collect_list<I: IntoIterator>(iter: I) -> LinkedList<I::Item> {
    LinkedList::from_iter_in(iter, A).unwrap()
}

/// Starting from the head of the list, follow the next links while checking
/// the prev links and the cached length.
fn check_links<T>(list: &LinkedList<T>) {
    assert!(list.__check_links(), "inconsistent LinkedList links");
}

#[path = "support/crash_test.rs"]
#[allow(dead_code)]
mod crash_test;

use crash_test::{CrashTestDummy, Panic};

macro_rules! struct_with_counted_drop {
    ($struct_name:ident $(( $( $elt_ty:ty ),+ ))?, $drop_counter:ident $( => $drop_stmt:expr )? ) => {
        thread_local! { static $drop_counter: ::core::cell::Cell<u32> = const { ::core::cell::Cell::new(0) }; }

        #[derive(Clone, Debug, PartialEq)]
        struct $struct_name $(( $( $elt_ty ),+ ))?;

        impl ::std::ops::Drop for $struct_name {
            fn drop(&mut self) {
                $drop_counter.set($drop_counter.get() + 1);

                $($drop_stmt(self))?
            }
        }
    };
}

////////////////////////////////////////////////////////////////////////////
// alloc/src/collections/linked_list/tests.rs
////////////////////////////////////////////////////////////////////////////

#[test]
fn test_basic() {
    let mut m = LinkedList::<Box<i32>>::new_in(A);
    assert_eq!(m.pop_front(), None);
    assert_eq!(m.pop_back(), None);
    assert_eq!(m.pop_front(), None);
    m.push_front(Box::new(1)).unwrap();
    assert_eq!(m.pop_front(), Some(Box::new(1)));
    m.push_back(Box::new(2)).unwrap();
    m.push_back(Box::new(3)).unwrap();
    assert_eq!(m.len(), 2);
    assert_eq!(m.pop_front(), Some(Box::new(2)));
    assert_eq!(m.pop_front(), Some(Box::new(3)));
    assert_eq!(m.len(), 0);
    assert_eq!(m.pop_front(), None);
    m.push_back(Box::new(1)).unwrap();
    m.push_back(Box::new(3)).unwrap();
    m.push_back(Box::new(5)).unwrap();
    m.push_back(Box::new(7)).unwrap();
    assert_eq!(m.pop_front(), Some(Box::new(1)));

    let mut n = LinkedList::new_in(A);
    n.push_front(2).unwrap();
    n.push_front(3).unwrap();
    {
        assert_eq!(n.front().unwrap(), &3);
        let x = n.front_mut().unwrap();
        assert_eq!(*x, 3);
        *x = 0;
    }
    {
        assert_eq!(n.back().unwrap(), &2);
        let y = n.back_mut().unwrap();
        assert_eq!(*y, 2);
        *y = 1;
    }
    assert_eq!(n.pop_front(), Some(0));
    assert_eq!(n.pop_front(), Some(1));
}

fn generate_test() -> LinkedList<i32> {
    list_from(&[0, 1, 2, 3, 4, 5, 6])
}

#[test]
fn test_append() {
    // Empty to empty
    {
        let mut m = LinkedList::<i32>::new_in(A);
        let mut n = LinkedList::new_in(A);
        m.append(&mut n).unwrap();
        check_links(&m);
        assert_eq!(m.len(), 0);
        assert_eq!(n.len(), 0);
    }
    // Non-empty to empty
    {
        let mut m = LinkedList::new_in(A);
        let mut n = LinkedList::new_in(A);
        n.push_back(2).unwrap();
        m.append(&mut n).unwrap();
        check_links(&m);
        assert_eq!(m.len(), 1);
        assert_eq!(m.pop_back(), Some(2));
        assert_eq!(n.len(), 0);
        check_links(&m);
    }
    // Empty to non-empty
    {
        let mut m = LinkedList::new_in(A);
        let mut n = LinkedList::new_in(A);
        m.push_back(2).unwrap();
        m.append(&mut n).unwrap();
        check_links(&m);
        assert_eq!(m.len(), 1);
        assert_eq!(m.pop_back(), Some(2));
        check_links(&m);
    }

    // Non-empty to non-empty
    let v = vec![1, 2, 3, 4, 5];
    let u = vec![9, 8, 1, 2, 3, 4, 5];
    let mut m = list_from(&v);
    let mut n = list_from(&u);
    m.append(&mut n).unwrap();
    check_links(&m);
    let mut sum = v;
    sum.extend_from_slice(&u);
    assert_eq!(sum.len(), m.len());
    for elt in sum {
        assert_eq!(m.pop_front(), Some(elt))
    }
    assert_eq!(n.len(), 0);
    // Make sure the emptied list still works.
    n.push_back(3).unwrap();
    assert_eq!(n.len(), 1);
    assert_eq!(n.pop_front(), Some(3));
    check_links(&n);
}

#[test]
fn test_iterator() {
    let m = generate_test();
    for (i, elt) in m.iter().enumerate() {
        assert_eq!(i as i32, *elt);
    }
    let mut n = LinkedList::new_in(A);
    assert_eq!(n.iter().next(), None);
    n.push_front(4).unwrap();
    let mut it = n.iter();
    assert_eq!(it.size_hint(), (1, Some(1)));
    assert_eq!(it.next().unwrap(), &4);
    assert_eq!(it.size_hint(), (0, Some(0)));
    assert_eq!(it.next(), None);
}

#[test]
fn test_iterator_clone() {
    let mut n = LinkedList::new_in(A);
    n.push_back(2).unwrap();
    n.push_back(3).unwrap();
    n.push_back(4).unwrap();
    let mut it = n.iter();
    it.next();
    let mut jt = it.clone();
    assert_eq!(it.next(), jt.next());
    assert_eq!(it.next_back(), jt.next_back());
    assert_eq!(it.next(), jt.next());
}

#[test]
fn test_iterator_double_end() {
    let mut n = LinkedList::new_in(A);
    assert_eq!(n.iter().next(), None);
    n.push_front(4).unwrap();
    n.push_front(5).unwrap();
    n.push_front(6).unwrap();
    let mut it = n.iter();
    assert_eq!(it.size_hint(), (3, Some(3)));
    assert_eq!(it.next().unwrap(), &6);
    assert_eq!(it.size_hint(), (2, Some(2)));
    assert_eq!(it.next_back().unwrap(), &4);
    assert_eq!(it.size_hint(), (1, Some(1)));
    assert_eq!(it.next_back().unwrap(), &5);
    assert_eq!(it.next_back(), None);
    assert_eq!(it.next(), None);
}

#[test]
fn test_rev_iter() {
    let m = generate_test();
    for (i, elt) in m.iter().rev().enumerate() {
        assert_eq!((6 - i) as i32, *elt);
    }
    let mut n = LinkedList::new_in(A);
    assert_eq!(n.iter().rev().next(), None);
    n.push_front(4).unwrap();
    let mut it = n.iter().rev();
    assert_eq!(it.size_hint(), (1, Some(1)));
    assert_eq!(it.next().unwrap(), &4);
    assert_eq!(it.size_hint(), (0, Some(0)));
    assert_eq!(it.next(), None);
}

#[test]
fn test_mut_iter() {
    let mut m = generate_test();
    let mut len = m.len();
    for (i, elt) in m.iter_mut().enumerate() {
        assert_eq!(i as i32, *elt);
        len -= 1;
    }
    assert_eq!(len, 0);
    let mut n = LinkedList::new_in(A);
    assert!(n.iter_mut().next().is_none());
    n.push_front(4).unwrap();
    n.push_back(5).unwrap();
    let mut it = n.iter_mut();
    assert_eq!(it.size_hint(), (2, Some(2)));
    assert!(it.next().is_some());
    assert!(it.next().is_some());
    assert_eq!(it.size_hint(), (0, Some(0)));
    assert!(it.next().is_none());
}

#[test]
fn test_iterator_mut_double_end() {
    let mut n = LinkedList::new_in(A);
    assert!(n.iter_mut().next_back().is_none());
    n.push_front(4).unwrap();
    n.push_front(5).unwrap();
    n.push_front(6).unwrap();
    let mut it = n.iter_mut();
    assert_eq!(it.size_hint(), (3, Some(3)));
    assert_eq!(*it.next().unwrap(), 6);
    assert_eq!(it.size_hint(), (2, Some(2)));
    assert_eq!(*it.next_back().unwrap(), 4);
    assert_eq!(it.size_hint(), (1, Some(1)));
    assert_eq!(*it.next_back().unwrap(), 5);
    assert!(it.next_back().is_none());
    assert!(it.next().is_none());
}

#[test]
fn test_mut_rev_iter() {
    let mut m = generate_test();
    for (i, elt) in m.iter_mut().rev().enumerate() {
        assert_eq!((6 - i) as i32, *elt);
    }
    let mut n = LinkedList::new_in(A);
    assert!(n.iter_mut().rev().next().is_none());
    n.push_front(4).unwrap();
    let mut it = n.iter_mut().rev();
    assert!(it.next().is_some());
    assert!(it.next().is_none());
}

#[test]
fn test_clone_from() {
    // Short cloned from long
    {
        let v = vec![1, 2, 3, 4, 5];
        let u = vec![8, 7, 6, 2, 3, 4, 5];
        let mut m = list_from(&v);
        let n = list_from(&u);
        m.clone_from_in(&n).unwrap();
        check_links(&m);
        assert_eq!(m, n);
        for elt in u {
            assert_eq!(m.pop_front(), Some(elt))
        }
    }
    // Long cloned from short
    {
        let v = vec![1, 2, 3, 4, 5];
        let u = vec![6, 7, 8];
        let mut m = list_from(&v);
        let n = list_from(&u);
        m.clone_from_in(&n).unwrap();
        check_links(&m);
        assert_eq!(m, n);
        for elt in u {
            assert_eq!(m.pop_front(), Some(elt))
        }
    }
    // Two equal length lists
    {
        let v = vec![1, 2, 3, 4, 5];
        let u = vec![9, 8, 1, 2, 3];
        let mut m = list_from(&v);
        let n = list_from(&u);
        m.clone_from_in(&n).unwrap();
        check_links(&m);
        assert_eq!(m, n);
        for elt in u {
            assert_eq!(m.pop_front(), Some(elt))
        }
    }
}

#[test]
#[cfg_attr(target_os = "emscripten", ignore)]
fn test_send() {
    let n = list_from(&[1, 2, 3]);
    thread::spawn(move || {
        check_links(&n);
        let a: &[_] = &[&1, &2, &3];
        assert_eq!(a, &*n.iter().collect::<Vec<_>>());
    })
    .join()
    .ok()
    .unwrap();
}

#[test]
fn test_eq() {
    let mut n = list_from::<i32>(&[]);
    let mut m = list_from::<i32>(&[]);
    assert!(n == m);
    n.push_front(1).unwrap();
    assert!(n != m);
    m.push_back(1).unwrap();
    assert!(n == m);

    let n = list_from(&[2, 3, 4]);
    let m = list_from(&[1, 2, 3]);
    assert!(n != m);
}

#[test]
fn test_ord() {
    let n = list_from::<i32>(&[]);
    let m = list_from(&[1, 2, 3]);
    assert!(n < m);
    assert!(m > n);
    assert!(n <= n);
    assert!(n >= n);
}

#[test]
fn test_ord_nan() {
    let nan = 0.0f64 / 0.0;
    let n = list_from(&[nan]);
    let m = list_from(&[nan]);
    assert!(!(n < m));
    assert!(!(n > m));
    assert!(!(n <= m));
    assert!(!(n >= m));

    let n = list_from(&[nan]);
    let one = list_from(&[1.0f64]);
    assert!(!(n < one));
    assert!(!(n > one));
    assert!(!(n <= one));
    assert!(!(n >= one));

    let u = list_from(&[1.0f64, 2.0, nan]);
    let v = list_from(&[1.0f64, 2.0, 3.0]);
    assert!(!(u < v));
    assert!(!(u > v));
    assert!(!(u <= v));
    assert!(!(u >= v));

    let s = list_from(&[1.0f64, 2.0, 4.0, 2.0]);
    let t = list_from(&[1.0f64, 2.0, 3.0, 2.0]);
    assert!(!(s < t));
    assert!(s > one);
    assert!(!(s <= one));
    assert!(s >= one);
}

#[test]
fn test_26021() {
    // There was a bug in split_off that failed to null out the RHS's head's
    // prev pointer. This caused the RHS's dtor to walk up into the LHS at
    // drop and delete all of its nodes.
    //
    // https://github.com/rust-lang/rust/issues/26021
    let mut v1 = LinkedList::new_in(A);
    v1.push_front(1).unwrap();
    v1.push_front(1).unwrap();
    v1.push_front(1).unwrap();
    v1.push_front(1).unwrap();
    let _ = v1.split_off(3).unwrap();
    assert_eq!(v1.len(), 3);

    assert_eq!(v1.iter().len(), 3);
    assert_eq!(v1.iter().collect::<Vec<_>>().len(), 3);
}

#[test]
fn test_split_off() {
    let mut v1 = LinkedList::new_in(A);
    v1.push_front(1).unwrap();
    v1.push_front(1).unwrap();
    v1.push_front(1).unwrap();
    v1.push_front(1).unwrap();

    // test all splits
    for ix in 0..1 + v1.len() {
        let mut a = v1.clone_in(A).unwrap();
        let b = a.split_off(ix).unwrap();
        check_links(&a);
        check_links(&b);
        a.extend(b).unwrap();
        assert_eq!(v1, a);
    }
}

#[test]
fn test_split_off_2() {
    // singleton
    {
        let mut m = LinkedList::new_in(A);
        m.push_back(1).unwrap();

        let p = m.split_off(0).unwrap();
        assert_eq!(m.len(), 0);
        assert_eq!(p.len(), 1);
        assert_eq!(p.back(), Some(&1));
        assert_eq!(p.front(), Some(&1));
    }

    // not singleton, forwards
    {
        let u = vec![1, 2, 3, 4, 5];
        let mut m = list_from(&u);
        let mut n = m.split_off(2).unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(n.len(), 3);
        for elt in 1..3 {
            assert_eq!(m.pop_front(), Some(elt));
        }
        for elt in 3..6 {
            assert_eq!(n.pop_front(), Some(elt));
        }
    }
    // not singleton, backwards
    {
        let u = vec![1, 2, 3, 4, 5];
        let mut m = list_from(&u);
        let mut n = m.split_off(4).unwrap();
        assert_eq!(m.len(), 4);
        assert_eq!(n.len(), 1);
        for elt in 1..5 {
            assert_eq!(m.pop_front(), Some(elt));
        }
        for elt in 5..6 {
            assert_eq!(n.pop_front(), Some(elt));
        }
    }

    // no-op on the last index
    {
        let mut m = LinkedList::new_in(A);
        m.push_back(1).unwrap();

        let p = m.split_off(1).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(p.len(), 0);
        assert_eq!(m.back(), Some(&1));
        assert_eq!(m.front(), Some(&1));
    }
}

#[test]
fn test_split_off_out_of_bounds() {
    let mut m = list_from(&[1, 2, 3]);
    assert_eq!(m.split_off(4), Err(ListError::OutOfBounds));
    assert_eq!(m.iter().copied().collect::<Vec<_>>(), [1, 2, 3]);
    check_links(&m);
}

#[test]
fn test_remove_out_of_bounds() {
    let mut m = list_from(&[1, 2, 3]);
    assert_eq!(m.remove(3), Err(ListError::OutOfBounds));
    assert_eq!(m.iter().copied().collect::<Vec<_>>(), [1, 2, 3]);
    check_links(&m);
}

/// Small deterministic xorshift generator; the standard tests use `rand`.
struct TestRng(u32);

impl TestRng {
    fn new() -> Self {
        TestRng(0x193a_6754)
    }

    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
}

fn fuzz_test(sz: i32, rng: &mut TestRng) {
    let mut m: LinkedList<_> = LinkedList::new_in(A);
    let mut v = vec![];
    for i in 0..sz {
        check_links(&m);
        let r: u8 = rng.next_u32() as u8;
        match r % 6 {
            0 => {
                m.pop_back();
                v.pop();
            }
            1 => {
                if !v.is_empty() {
                    m.pop_front();
                    v.remove(0);
                }
            }
            2 | 4 => {
                m.push_front(-i).unwrap();
                v.insert(0, -i);
            }
            3 | 5 | _ => {
                m.push_back(i).unwrap();
                v.push(i);
            }
        }
    }

    check_links(&m);

    let mut i = 0;
    for (a, &b) in m.into_iter().zip(&v) {
        i += 1;
        assert_eq!(a, b);
    }
    assert_eq!(i, v.len());
}

#[test]
fn test_fuzz() {
    let mut rng = TestRng::new();
    for _ in 0..25 {
        fuzz_test(3, &mut rng);
        fuzz_test(16, &mut rng);
        #[cfg(not(miri))] // Miri is too slow
        fuzz_test(189, &mut rng);
    }
}

#[test]
fn test_show() {
    let list: LinkedList<_> = collect_list(0..10);
    assert_eq!(format!("{list:?}"), "[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]");

    let list: LinkedList<_> = collect_list(["just", "one", "test", "more"]);
    assert_eq!(
        format!("{list:?}"),
        "[\"just\", \"one\", \"test\", \"more\"]"
    );
}

#[test]
fn extract_if_test() {
    let mut m: LinkedList<u32> = LinkedList::new_in(A);
    m.extend_ref(&[1, 2, 3, 4, 5, 6]).unwrap();
    let deleted = m.extract_if(|v| *v < 4).collect::<Vec<_>>();

    check_links(&m);

    assert_eq!(deleted, &[1, 2, 3]);
    assert_eq!(m.into_iter().collect::<Vec<_>>(), &[4, 5, 6]);
}

#[test]
fn drain_to_empty_test() {
    let mut m: LinkedList<u32> = LinkedList::new_in(A);
    m.extend_ref(&[1, 2, 3, 4, 5, 6]).unwrap();
    let deleted = m.extract_if(|_| true).collect::<Vec<_>>();

    check_links(&m);

    assert_eq!(deleted, &[1, 2, 3, 4, 5, 6]);
    assert_eq!(m.into_iter().collect::<Vec<_>>(), &[]);
}

#[test]
fn test_cursor_move_peek() {
    let mut m: LinkedList<u32> = LinkedList::new_in(A);
    m.extend_ref(&[1, 2, 3, 4, 5, 6]).unwrap();
    let mut cursor = m.cursor_front();
    assert_eq!(cursor.current(), Some(&1));
    assert_eq!(cursor.peek_next(), Some(&2));
    assert_eq!(cursor.peek_prev(), None);
    assert_eq!(cursor.index(), Some(0));
    cursor.move_prev();
    assert_eq!(cursor.current(), None);
    assert_eq!(cursor.peek_next(), Some(&1));
    assert_eq!(cursor.peek_prev(), Some(&6));
    assert_eq!(cursor.index(), None);
    cursor.move_next();
    cursor.move_next();
    assert_eq!(cursor.current(), Some(&2));
    assert_eq!(cursor.peek_next(), Some(&3));
    assert_eq!(cursor.peek_prev(), Some(&1));
    assert_eq!(cursor.index(), Some(1));

    let mut cursor = m.cursor_back();
    assert_eq!(cursor.current(), Some(&6));
    assert_eq!(cursor.peek_next(), None);
    assert_eq!(cursor.peek_prev(), Some(&5));
    assert_eq!(cursor.index(), Some(5));
    cursor.move_next();
    assert_eq!(cursor.current(), None);
    assert_eq!(cursor.peek_next(), Some(&1));
    assert_eq!(cursor.peek_prev(), Some(&6));
    assert_eq!(cursor.index(), None);
    cursor.move_prev();
    cursor.move_prev();
    assert_eq!(cursor.current(), Some(&5));
    assert_eq!(cursor.peek_next(), Some(&6));
    assert_eq!(cursor.peek_prev(), Some(&4));
    assert_eq!(cursor.index(), Some(4));

    let mut m: LinkedList<u32> = LinkedList::new_in(A);
    m.extend_ref(&[1, 2, 3, 4, 5, 6]).unwrap();
    let mut cursor = m.cursor_front_mut();
    assert_eq!(cursor.current(), Some(&mut 1));
    assert_eq!(cursor.peek_next(), Some(&mut 2));
    assert_eq!(cursor.peek_prev(), None);
    assert_eq!(cursor.index(), Some(0));
    cursor.move_prev();
    assert_eq!(cursor.current(), None);
    assert_eq!(cursor.peek_next(), Some(&mut 1));
    assert_eq!(cursor.peek_prev(), Some(&mut 6));
    assert_eq!(cursor.index(), None);
    cursor.move_next();
    cursor.move_next();
    assert_eq!(cursor.current(), Some(&mut 2));
    assert_eq!(cursor.peek_next(), Some(&mut 3));
    assert_eq!(cursor.peek_prev(), Some(&mut 1));
    assert_eq!(cursor.index(), Some(1));
    let mut cursor2 = cursor.as_cursor();
    assert_eq!(cursor2.current(), Some(&2));
    assert_eq!(cursor2.index(), Some(1));
    cursor2.move_next();
    assert_eq!(cursor2.current(), Some(&3));
    assert_eq!(cursor2.index(), Some(2));
    assert_eq!(cursor.current(), Some(&mut 2));
    assert_eq!(cursor.index(), Some(1));

    let mut m: LinkedList<u32> = LinkedList::new_in(A);
    m.extend_ref(&[1, 2, 3, 4, 5, 6]).unwrap();
    let mut cursor = m.cursor_back_mut();
    assert_eq!(cursor.current(), Some(&mut 6));
    assert_eq!(cursor.peek_next(), None);
    assert_eq!(cursor.peek_prev(), Some(&mut 5));
    assert_eq!(cursor.index(), Some(5));
    cursor.move_next();
    assert_eq!(cursor.current(), None);
    assert_eq!(cursor.peek_next(), Some(&mut 1));
    assert_eq!(cursor.peek_prev(), Some(&mut 6));
    assert_eq!(cursor.index(), None);
    cursor.move_prev();
    cursor.move_prev();
    assert_eq!(cursor.current(), Some(&mut 5));
    assert_eq!(cursor.peek_next(), Some(&mut 6));
    assert_eq!(cursor.peek_prev(), Some(&mut 4));
    assert_eq!(cursor.index(), Some(4));
    let mut cursor2 = cursor.as_cursor();
    assert_eq!(cursor2.current(), Some(&5));
    assert_eq!(cursor2.index(), Some(4));
    cursor2.move_prev();
    assert_eq!(cursor2.current(), Some(&4));
    assert_eq!(cursor2.index(), Some(3));
    assert_eq!(cursor.current(), Some(&mut 5));
    assert_eq!(cursor.index(), Some(4));
}

#[test]
fn test_cursor_mut_insert() {
    let mut m: LinkedList<u32> = LinkedList::new_in(A);
    m.extend_ref(&[1, 2, 3, 4, 5, 6]).unwrap();
    let mut cursor = m.cursor_front_mut();
    cursor.insert_before(7).unwrap();
    cursor.insert_after(8).unwrap();
    check_links(&m);
    assert_eq!(
        m.iter().cloned().collect::<Vec<_>>(),
        &[7, 1, 8, 2, 3, 4, 5, 6]
    );
    let mut cursor = m.cursor_front_mut();
    cursor.move_prev();
    cursor.insert_before(9).unwrap();
    cursor.insert_after(10).unwrap();
    check_links(&m);
    assert_eq!(
        m.iter().cloned().collect::<Vec<_>>(),
        &[10, 7, 1, 8, 2, 3, 4, 5, 6, 9]
    );
    let mut cursor = m.cursor_front_mut();
    cursor.move_prev();
    assert_eq!(cursor.remove_current(), None);
    cursor.move_next();
    cursor.move_next();
    assert_eq!(cursor.remove_current(), Some(7));
    cursor.move_prev();
    cursor.move_prev();
    cursor.move_prev();
    assert_eq!(cursor.remove_current(), Some(9));
    cursor.move_next();
    assert_eq!(cursor.remove_current(), Some(10));
    check_links(&m);
    assert_eq!(
        m.iter().cloned().collect::<Vec<_>>(),
        &[1, 8, 2, 3, 4, 5, 6]
    );
    let mut cursor = m.cursor_front_mut();
    let mut p: LinkedList<u32> = LinkedList::new_in(A);
    p.extend_ref(&[100, 101, 102, 103]).unwrap();
    let mut q: LinkedList<u32> = LinkedList::new_in(A);
    q.extend_ref(&[200, 201, 202, 203]).unwrap();
    cursor.splice_after(p).unwrap();
    cursor.splice_before(q).unwrap();
    check_links(&m);
    assert_eq!(
        m.iter().cloned().collect::<Vec<_>>(),
        &[200, 201, 202, 203, 1, 100, 101, 102, 103, 8, 2, 3, 4, 5, 6]
    );
    let mut cursor = m.cursor_front_mut();
    cursor.move_prev();
    let tmp = cursor.split_before();
    assert_eq!(m.into_iter().collect::<Vec<_>>(), &[]);
    m = tmp;
    let mut cursor = m.cursor_front_mut();
    cursor.move_next();
    cursor.move_next();
    cursor.move_next();
    cursor.move_next();
    cursor.move_next();
    cursor.move_next();
    let tmp = cursor.split_after();
    assert_eq!(
        tmp.into_iter().collect::<Vec<_>>(),
        &[102, 103, 8, 2, 3, 4, 5, 6]
    );
    check_links(&m);
    assert_eq!(
        m.iter().cloned().collect::<Vec<_>>(),
        &[200, 201, 202, 203, 1, 100, 101]
    );
}

#[test]
fn test_cursor_push_front_back() {
    let mut ll: LinkedList<u32> = LinkedList::new_in(A);
    ll.extend_ref(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]).unwrap();
    let mut c = ll.cursor_front_mut();
    assert_eq!(c.current(), Some(&mut 1));
    assert_eq!(c.index(), Some(0));
    c.push_front(0).unwrap();
    assert_eq!(c.current(), Some(&mut 1));
    assert_eq!(c.peek_prev(), Some(&mut 0));
    assert_eq!(c.index(), Some(1));
    c.push_back(11).unwrap();
    drop(c);
    let p = ll.cursor_back().front().unwrap();
    assert_eq!(p, &0);
    assert_eq!(ll, collect_list(0..12));
    check_links(&ll);
}

#[test]
fn test_cursor_pop_front_back() {
    let mut ll: LinkedList<u32> = LinkedList::new_in(A);
    ll.extend_ref(&[1, 2, 3, 4, 5, 6]).unwrap();
    let mut c = ll.cursor_back_mut();
    assert_eq!(c.pop_front(), Some(1));
    c.move_prev();
    c.move_prev();
    c.move_prev();
    assert_eq!(c.pop_back(), Some(6));
    let c = c.as_cursor();
    assert_eq!(c.front(), Some(&2));
    assert_eq!(c.back(), Some(&5));
    assert_eq!(c.index(), Some(1));
    drop(c);
    assert_eq!(ll, collect_list(2..6));
    check_links(&ll);
    let mut c = ll.cursor_back_mut();
    assert_eq!(c.current(), Some(&mut 5));
    assert_eq!(c.__index_for_test(), 3);
    assert_eq!(c.pop_back(), Some(5));
    assert_eq!(c.current(), None);
    assert_eq!(c.__index_for_test(), 3);
    assert_eq!(c.pop_back(), Some(4));
    assert_eq!(c.current(), None);
    assert_eq!(c.__index_for_test(), 2);
}

#[test]
fn test_cursor_pop_front_index() {
    // Regression test for issue #147616: `pop_front` was not correctly
    // updating the cursor index when the cursor was pointing to the front.

    // Test case 1: pop_front when cursor is not at front, then at front
    let mut ll: LinkedList<u32> = LinkedList::new_in(A);
    ll.extend_ref(&[0, 1, 2]).unwrap();
    let mut c = ll.cursor_front_mut();

    c.move_next();
    assert_eq!(c.index(), Some(1));
    assert_eq!(c.current(), Some(&mut 1));

    // Pop front when cursor is not at front - index should decrement
    c.pop_front();
    assert_eq!(c.index(), Some(0));
    assert_eq!(c.current(), Some(&mut 1));

    // Now cursor is at front, pop_front again - index should remain 0
    c.pop_front();
    assert_eq!(c.index(), Some(0));
    assert_eq!(c.current(), Some(&mut 2));
    check_links(&ll);

    // Test case 2: minimal reproduction - cursor at front, pop_front
    let mut ll: LinkedList<u32> = LinkedList::new_in(A);
    ll.extend_ref(&[0, 1]).unwrap();
    let mut c = ll.cursor_front_mut();

    assert_eq!(c.index(), Some(0));
    assert_eq!(c.current(), Some(&mut 0));

    // Pop front when cursor is at front - should move to next and index stays 0
    c.pop_front();
    assert_eq!(c.index(), Some(0));
    assert_eq!(c.current(), Some(&mut 1));
    check_links(&ll);

    // Test case 3: single element list
    let mut ll: LinkedList<u32> = LinkedList::new_in(A);
    ll.push_back(42).unwrap();
    let mut c = ll.cursor_front_mut();

    assert_eq!(c.index(), Some(0));
    assert_eq!(c.current(), Some(&mut 42));

    // Pop the only element - cursor should be at ghost node with index 0
    c.pop_front();
    assert_eq!(c.index(), None);
    assert_eq!(c.current(), None);
    check_links(&ll);
}

#[test]
fn test_extend_ref() {
    let mut a = LinkedList::new_in(A);
    a.push_back(1).unwrap();

    a.extend_ref(&[2, 3, 4]).unwrap();

    assert_eq!(a.len(), 4);
    assert_eq!(a, list_from(&[1, 2, 3, 4]));

    let mut b = LinkedList::new_in(A);
    b.push_back(5).unwrap();
    b.push_back(6).unwrap();
    a.extend_ref(&b).unwrap();

    assert_eq!(a.len(), 6);
    assert_eq!(a, list_from(&[1, 2, 3, 4, 5, 6]));
}

#[test]
fn test_extend() {
    let mut a = LinkedList::new_in(A);
    a.push_back(1).unwrap();
    a.extend(vec![2, 3, 4]).unwrap(); // uses iterator

    assert_eq!(a.len(), 4);
    assert!(a.iter().eq(&[1, 2, 3, 4]));

    let b: LinkedList<_> = collect_list([5, 6, 7]);
    a.extend(b).unwrap(); // specializes to `append` in std; pushes here

    assert_eq!(a.len(), 7);
    assert!(a.iter().eq(&[1, 2, 3, 4, 5, 6, 7]));
}

#[test]
fn test_contains() {
    let mut l = LinkedList::new_in(A);
    l.extend_ref(&[2, 3, 4]).unwrap();

    assert!(l.contains(&3));
    assert!(!l.contains(&1));

    l.clear();

    assert!(!l.contains(&3));
}

#[test]
fn extract_if_empty() {
    let mut list: LinkedList<i32> = LinkedList::new_in(A);

    {
        let mut iter = list.extract_if(|_| true);
        assert_eq!(iter.size_hint(), (0, Some(0)));
        assert_eq!(iter.next(), None);
        assert_eq!(iter.size_hint(), (0, Some(0)));
        assert_eq!(iter.next(), None);
        assert_eq!(iter.size_hint(), (0, Some(0)));
    }

    assert_eq!(list.len(), 0);
    assert_eq!(list.into_iter().collect::<Vec<_>>(), vec![]);
}

#[test]
fn extract_if_zst() {
    let mut list: LinkedList<_> = collect_list([(), (), (), (), ()]);
    let initial_len = list.len();
    let mut count = 0;

    {
        let mut iter = list.extract_if(|_| true);
        assert_eq!(iter.size_hint(), (0, Some(initial_len)));
        while let Some(_) = iter.next() {
            count += 1;
            assert_eq!(iter.size_hint(), (0, Some(initial_len - count)));
        }
        assert_eq!(iter.size_hint(), (0, Some(0)));
        assert_eq!(iter.next(), None);
        assert_eq!(iter.size_hint(), (0, Some(0)));
    }

    assert_eq!(count, initial_len);
    assert_eq!(list.len(), 0);
    assert_eq!(list.into_iter().collect::<Vec<_>>(), vec![]);
}

#[test]
fn extract_if_false() {
    let mut list: LinkedList<_> = collect_list([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);

    let initial_len = list.len();
    let mut count = 0;

    {
        let mut iter = list.extract_if(|_| false);
        assert_eq!(iter.size_hint(), (0, Some(initial_len)));
        for _ in iter.by_ref() {
            count += 1;
        }
        assert_eq!(iter.size_hint(), (0, Some(0)));
        assert_eq!(iter.next(), None);
        assert_eq!(iter.size_hint(), (0, Some(0)));
    }

    assert_eq!(count, 0);
    assert_eq!(list.len(), initial_len);
    assert_eq!(
        list.into_iter().collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
    );
}

#[test]
fn extract_if_true() {
    let mut list: LinkedList<_> = collect_list([1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);

    let initial_len = list.len();
    let mut count = 0;

    {
        let mut iter = list.extract_if(|_| true);
        assert_eq!(iter.size_hint(), (0, Some(initial_len)));
        while let Some(_) = iter.next() {
            count += 1;
            assert_eq!(iter.size_hint(), (0, Some(initial_len - count)));
        }
        assert_eq!(iter.size_hint(), (0, Some(0)));
        assert_eq!(iter.next(), None);
        assert_eq!(iter.size_hint(), (0, Some(0)));
    }

    assert_eq!(count, initial_len);
    assert_eq!(list.len(), 0);
    assert_eq!(list.into_iter().collect::<Vec<_>>(), vec![]);
}

#[test]
fn extract_if_complex() {
    {
        //                [+xxx++++++xxxxx++++x+x++]
        let mut list = collect_list([
            1, 2, 4, 6, 7, 9, 11, 13, 15, 17, 18, 20, 22, 24, 26, 27, 29, 31, 33, 34, 35, 36, 37,
            39,
        ]);

        let removed = list.extract_if(|x| *x % 2 == 0).collect::<Vec<_>>();
        assert_eq!(removed.len(), 10);
        assert_eq!(removed, vec![2, 4, 6, 18, 20, 22, 24, 26, 34, 36]);

        assert_eq!(list.len(), 14);
        assert_eq!(
            list.into_iter().collect::<Vec<_>>(),
            vec![1, 7, 9, 11, 13, 15, 17, 27, 29, 31, 33, 35, 37, 39]
        );
    }

    {
        // [xxx++++++xxxxx++++x+x++]
        let mut list = collect_list([
            2, 4, 6, 7, 9, 11, 13, 15, 17, 18, 20, 22, 24, 26, 27, 29, 31, 33, 34, 35, 36, 37, 39,
        ]);

        let removed = list.extract_if(|x| *x % 2 == 0).collect::<Vec<_>>();
        assert_eq!(removed.len(), 10);
        assert_eq!(removed, vec![2, 4, 6, 18, 20, 22, 24, 26, 34, 36]);

        assert_eq!(list.len(), 13);
        assert_eq!(
            list.into_iter().collect::<Vec<_>>(),
            vec![7, 9, 11, 13, 15, 17, 27, 29, 31, 33, 35, 37, 39]
        );
    }

    {
        // [xxx++++++xxxxx++++x+x]
        let mut list = collect_list([
            2, 4, 6, 7, 9, 11, 13, 15, 17, 18, 20, 22, 24, 26, 27, 29, 31, 33, 34, 35, 36,
        ]);

        let removed = list.extract_if(|x| *x % 2 == 0).collect::<Vec<_>>();
        assert_eq!(removed.len(), 10);
        assert_eq!(removed, vec![2, 4, 6, 18, 20, 22, 24, 26, 34, 36]);

        assert_eq!(list.len(), 11);
        assert_eq!(
            list.into_iter().collect::<Vec<_>>(),
            vec![7, 9, 11, 13, 15, 17, 27, 29, 31, 33, 35]
        );
    }

    {
        // [xxxxxxxxxx+++++++++++]
        let mut list = collect_list([
            2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 1, 3, 5, 7, 9, 11, 13, 15, 17, 19,
        ]);

        let removed = list.extract_if(|x| *x % 2 == 0).collect::<Vec<_>>();
        assert_eq!(removed.len(), 10);
        assert_eq!(removed, vec![2, 4, 6, 8, 10, 12, 14, 16, 18, 20]);

        assert_eq!(list.len(), 10);
        assert_eq!(
            list.into_iter().collect::<Vec<_>>(),
            vec![1, 3, 5, 7, 9, 11, 13, 15, 17, 19]
        );
    }

    {
        // [+++++++++++xxxxxxxxxx]
        let mut list = collect_list([
            1, 3, 5, 7, 9, 11, 13, 15, 17, 19, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20,
        ]);

        let removed = list.extract_if(|x| *x % 2 == 0).collect::<Vec<_>>();
        assert_eq!(removed.len(), 10);
        assert_eq!(removed, vec![2, 4, 6, 8, 10, 12, 14, 16, 18, 20]);

        assert_eq!(list.len(), 10);
        assert_eq!(
            list.into_iter().collect::<Vec<_>>(),
            vec![1, 3, 5, 7, 9, 11, 13, 15, 17, 19]
        );
    }
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn extract_if_drop_panic_leak() {
    let d0 = CrashTestDummy::new(0);
    let d1 = CrashTestDummy::new(1);
    let d2 = CrashTestDummy::new(2);
    let d3 = CrashTestDummy::new(3);
    let d4 = CrashTestDummy::new(4);
    let d5 = CrashTestDummy::new(5);
    let d6 = CrashTestDummy::new(6);
    let d7 = CrashTestDummy::new(7);
    let mut q = LinkedList::new_in(A);
    q.push_back(d3.spawn(Panic::Never)).unwrap();
    q.push_back(d4.spawn(Panic::Never)).unwrap();
    q.push_back(d5.spawn(Panic::Never)).unwrap();
    q.push_back(d6.spawn(Panic::Never)).unwrap();
    q.push_back(d7.spawn(Panic::Never)).unwrap();
    q.push_front(d2.spawn(Panic::Never)).unwrap();
    q.push_front(d1.spawn(Panic::InDrop)).unwrap();
    q.push_front(d0.spawn(Panic::Never)).unwrap();

    catch_unwind(AssertUnwindSafe(|| q.extract_if(|_| true).for_each(drop))).unwrap_err();

    assert_eq!(d0.dropped(), 1);
    assert_eq!(d1.dropped(), 1);
    assert_eq!(d2.dropped(), 0);
    assert_eq!(d3.dropped(), 0);
    assert_eq!(d4.dropped(), 0);
    assert_eq!(d5.dropped(), 0);
    assert_eq!(d6.dropped(), 0);
    assert_eq!(d7.dropped(), 0);
    drop(q);
    assert_eq!(d2.dropped(), 1);
    assert_eq!(d3.dropped(), 1);
    assert_eq!(d4.dropped(), 1);
    assert_eq!(d5.dropped(), 1);
    assert_eq!(d6.dropped(), 1);
    assert_eq!(d7.dropped(), 1);
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn extract_if_pred_panic_leak() {
    struct_with_counted_drop!(D(u32), DROPS);

    let mut q = LinkedList::new_in(A);
    q.push_back(D(3)).unwrap();
    q.push_back(D(4)).unwrap();
    q.push_back(D(5)).unwrap();
    q.push_back(D(6)).unwrap();
    q.push_back(D(7)).unwrap();
    q.push_front(D(2)).unwrap();
    q.push_front(D(1)).unwrap();
    q.push_front(D(0)).unwrap();

    _ = catch_unwind(AssertUnwindSafe(|| {
        q.extract_if(|item| if item.0 >= 2 { panic!() } else { true })
            .for_each(drop)
    }));

    assert_eq!(DROPS.get(), 2); // 0 and 1
    assert_eq!(q.len(), 6);
}

#[test]
fn test_drop() {
    struct_with_counted_drop!(Elem, DROPS);

    let mut ring = LinkedList::new_in(A);
    ring.push_back(Elem).unwrap();
    ring.push_front(Elem).unwrap();
    ring.push_back(Elem).unwrap();
    ring.push_front(Elem).unwrap();
    drop(ring);

    assert_eq!(DROPS.get(), 4);
}

#[test]
fn test_drop_with_pop() {
    struct_with_counted_drop!(Elem, DROPS);

    let mut ring = LinkedList::new_in(A);
    ring.push_back(Elem).unwrap();
    ring.push_front(Elem).unwrap();
    ring.push_back(Elem).unwrap();
    ring.push_front(Elem).unwrap();

    drop(ring.pop_back());
    drop(ring.pop_front());
    assert_eq!(DROPS.get(), 2);

    drop(ring);
    assert_eq!(DROPS.get(), 4);
}

#[test]
fn test_drop_clear() {
    struct_with_counted_drop!(Elem, DROPS);

    let mut ring = LinkedList::new_in(A);
    ring.push_back(Elem).unwrap();
    ring.push_front(Elem).unwrap();
    ring.push_back(Elem).unwrap();
    ring.push_front(Elem).unwrap();
    ring.clear();
    assert_eq!(DROPS.get(), 4);

    drop(ring);
    assert_eq!(DROPS.get(), 4);
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn test_drop_panic() {
    struct_with_counted_drop!(D(bool), DROPS => |this: &D| if this.0 { panic!("panic in `drop`"); } );

    let mut q = LinkedList::new_in(A);
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_front(D(false)).unwrap();
    q.push_front(D(false)).unwrap();
    q.push_front(D(true)).unwrap();

    catch_unwind(move || drop(q)).ok();

    assert_eq!(DROPS.get(), 8);
}

static COUNTING_ALLOCS: AtomicUsize = AtomicUsize::new(0);
static COUNTING_FREES: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn counting_malloc(size: usize) -> *mut c_void {
    COUNTING_ALLOCS.fetch_add(1, Ordering::SeqCst);
    unsafe { libc::malloc(size) }
}

unsafe extern "C" fn counting_free(ptr: *mut c_void) {
    COUNTING_FREES.fetch_add(1, Ordering::SeqCst);
    unsafe { libc::free(ptr) }
}

const COUNTING: Alloc = Alloc::new(counting_malloc, libc::realloc, counting_free);

#[test]
fn test_allocator() {
    COUNTING_ALLOCS.store(0, Ordering::SeqCst);
    COUNTING_FREES.store(0, Ordering::SeqCst);
    {
        let mut list = LinkedList::new_in(COUNTING);
        list.push_back(5u32).unwrap();
        list.remove(0).unwrap();
    }

    assert!(COUNTING_ALLOCS.load(Ordering::SeqCst) > 0);
    assert_eq!(
        COUNTING_ALLOCS.load(Ordering::SeqCst),
        COUNTING_FREES.load(Ordering::SeqCst)
    );
}

/// A second, distinct allocator used to check allocator-mismatch handling.
unsafe extern "C" fn other_malloc(size: usize) -> *mut c_void {
    unsafe { libc::malloc(size) }
}

unsafe extern "C" fn other_free(ptr: *mut c_void) {
    unsafe { libc::free(ptr) }
}

const OTHER: Alloc = Alloc::new(other_malloc, libc::realloc, other_free);

#[test]
fn test_append_allocator_mismatch() {
    let mut a = list_from(&[1, 2, 3]);
    let mut b = LinkedList::new_in(OTHER);
    b.push_back(4).unwrap();

    assert_eq!(a.append(&mut b), Err(ListError::AllocatorMismatch));
    assert_eq!(a.iter().copied().collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(b.iter().copied().collect::<Vec<_>>(), [4]);
    check_links(&a);
    check_links(&b);
}

#[test]
fn test_splice_allocator_mismatch() {
    let mut a = list_from(&[1, 2, 3]);
    let mut b = LinkedList::new_in(OTHER);
    b.push_back(4).unwrap();

    {
        let mut cursor = a.cursor_front_mut();
        assert_eq!(cursor.splice_after(b), Err(ListError::AllocatorMismatch));
    }
    assert_eq!(a.iter().copied().collect::<Vec<_>>(), [1, 2, 3]);
    check_links(&a);

    let mut b = LinkedList::new_in(OTHER);
    b.push_back(4).unwrap();
    {
        let mut cursor = a.cursor_front_mut();
        assert_eq!(cursor.splice_before(b), Err(ListError::AllocatorMismatch));
    }
    assert_eq!(a.iter().copied().collect::<Vec<_>>(), [1, 2, 3]);
    check_links(&a);
}

#[test]
fn test_cursor_remove_current_as_list() {
    let mut list = list_from(&[1, 2, 3]);
    let single = {
        let mut cursor = list.cursor_front_mut();
        cursor.move_next();
        cursor.remove_current_as_list().unwrap()
    };
    check_links(&list);
    check_links(&single);
    assert_eq!(list.iter().copied().collect::<Vec<_>>(), [1, 3]);
    assert_eq!(single.into_iter().collect::<Vec<_>>(), [2]);
}

#[test]
fn test_extract_if_dropped_early_retains_rest() {
    let mut list = collect_list(1..=10);
    {
        let mut iter = list.extract_if(|x| *x % 2 == 0);
        assert_eq!(iter.next(), Some(2));
        // Dropping the iterator must retain every remaining element.
    }
    check_links(&list);
    assert_eq!(
        list.into_iter().collect::<Vec<_>>(),
        [1, 3, 4, 5, 6, 7, 8, 9, 10]
    );
}

#[test]
fn test_push_mut_references() {
    let mut list = collect_list([1, 2, 3]);
    *list.push_front_mut(0).unwrap() += 10;
    *list.push_back_mut(4).unwrap() += 10;
    check_links(&list);
    assert_eq!(list.iter().copied().collect::<Vec<_>>(), [10, 1, 2, 3, 14]);
}

#[test]
fn test_overaligned_elements() {
    #[repr(align(256))]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Aligned(u64);

    let mut list = LinkedList::new_in(A);
    for i in 0..100 {
        list.push_back(Aligned(i)).unwrap();
    }
    check_links(&list);
    assert_eq!(list.len(), 100);
    for (i, item) in list.iter().enumerate() {
        assert_eq!(*item, Aligned(i as u64));
    }
    assert_eq!(list.pop_front(), Some(Aligned(0)));
    list.push_front(Aligned(999)).unwrap();
    check_links(&list);
    assert_eq!(list.front(), Some(&Aligned(999)));
}

#[test]
fn test_default_iterators() {
    let iter: Iter<'_, u8> = Default::default();
    assert_eq!(iter.len(), 0);
    let iter: IterMut<'_, u8> = Default::default();
    assert_eq!(iter.len(), 0);
}

#[test]
fn test_debug_impls() {
    let list = list_from(&[1, 2]);
    assert_eq!(format!("{list:?}"), "[1, 2]");
    assert_eq!(format!("{:?}", list.iter()), "Iter([1, 2], 2)");
    assert_eq!(
        format!("{:?}", list.cursor_front()),
        "Cursor([1, 2], Some(0))"
    );

    let mut list_mut = list_from(&[1, 2]);
    assert_eq!(format!("{:?}", list_mut.iter_mut()), "IterMut([1, 2], 2)");
    assert_eq!(
        format!("{:?}", list_mut.cursor_front_mut()),
        "CursorMut([1, 2], Some(0))"
    );

    let mut list_extract = list_from(&[1, 2]);
    let extract = list_extract.extract_if(|_| false);
    assert_eq!(format!("{extract:?}"), "ExtractIf { peek: Some(1), .. }");
    drop(extract);

    assert_eq!(format!("{:?}", list.into_iter()), "IntoIter([1, 2])");
}

#[test]
fn test_allocator_accessor() {
    assert!(list_from(&[1]).allocator().is_same(A));
    assert!(!list_from(&[1]).allocator().is_same(OTHER));
}

#[test]
fn test_exact_size_and_fused() {
    fn assert_exact_fused<I: ExactSizeIterator + core::iter::FusedIterator>(_: &I) {}

    let list = list_from(&[1, 2, 3]);
    assert_exact_fused(&list.iter());
    let mut list = list;
    assert_exact_fused(&list.iter_mut());
    assert_exact_fused(&list.clone_in(A).unwrap().into_iter());
}

////////////////////////////////////////////////////////////////////////////
// alloctests/tests/linked_list.rs
////////////////////////////////////////////////////////////////////////////

fn hash<T: Hash>(x: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    x.hash(&mut hasher);
    hasher.finish()
}

#[test]
fn test_hash() {
    let mut x = LinkedList::new_in(A);
    let mut y = LinkedList::new_in(A);

    assert!(hash(&x) == hash(&y));

    x.push_back(1).unwrap();
    x.push_back(2).unwrap();
    x.push_back(3).unwrap();

    y.push_front(3).unwrap();
    y.push_front(2).unwrap();
    y.push_front(1).unwrap();

    assert!(hash(&x) == hash(&y));
}

////////////////////////////////////////////////////////////////////////////
// alloctests/tests/autotraits.rs
////////////////////////////////////////////////////////////////////////////

#[test]
fn test_linked_list_autotraits() {
    fn require_send_sync<T: Send + Sync>() {}

    require_send_sync::<Cursor<'static, &'static u32>>();
    require_send_sync::<CursorMut<'static, &'static u32>>();
    require_send_sync::<IntoIter<&'static u32>>();
    require_send_sync::<Iter<'static, &'static u32>>();
    require_send_sync::<IterMut<'static, &'static u32>>();
    require_send_sync::<LinkedList<&'static u32>>();

    // std's autotraits test has a FIXME and does not check `ExtractIf`
    // (it contains a `NonNull`, which is not `Send`/`Sync`). We mirror that
    // exclusion; see `linked_list_EXCLUSIONS.md`.
}

////////////////////////////////////////////////////////////////////////////
// alloctests/tests/collections/eq_diff_len.rs
////////////////////////////////////////////////////////////////////////////

/// This intentionally has a panicking `PartialEq` impl, to test that
/// `LinkedList::eq` does not compare elements when the lengths differ.
#[derive(Debug, Clone, Copy, Hash)]
struct Evil;

impl PartialEq for Evil {
    fn eq(&self, _: &Self) -> bool {
        panic!("Evil::eq is evil");
    }
}
impl Eq for Evil {}

impl PartialOrd for Evil {
    fn partial_cmp(&self, _: &Self) -> Option<core::cmp::Ordering> {
        Some(core::cmp::Ordering::Equal)
    }
}

impl Ord for Evil {
    fn cmp(&self, _: &Self) -> core::cmp::Ordering {
        core::cmp::Ordering::Equal
    }
}

#[test]
fn linkedlist_evil_eq() {
    let m1 = LinkedList::from_array_in([Evil], A).unwrap();
    let m2 = LinkedList::from_array_in([Evil; 2], A).unwrap();

    assert_eq!(false, m1 == m2);
}

////////////////////////////////////////////////////////////////////////////
// alloctests/tests/vec.rs
////////////////////////////////////////////////////////////////////////////

#[test]
fn zst_collections_iter_nth_back_regression() {
    // Regression test for Undefined Behavior (UB) caused by
    // `IntoIter::nth_back` (#148682) with high-aligned zero-sized types.
    #[repr(align(8))]
    #[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Clone, Copy)]
    struct Thing;

    let mut list = LinkedList::new_in(A);
    list.push_back(Thing).unwrap();
    list.push_back(Thing).unwrap();
    let _ = list.into_iter().nth_back(1);
}
