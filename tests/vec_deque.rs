//! Ported from Rust 1.99.0:
//! - `library/alloc/src/collections/vec_deque/tests.rs`
//! - `library/alloctests/tests/vec_deque.rs`
//!
//! Adapted to this crate's fallible API: allocating operations return
//! `Result<_, ReserveError>` and constructors take an explicit allocator.
//! See `vec_deque_EXCLUSIONS.md` for the few tests that are disabled or whose
//! assertions were adapted.

use core::cell::Cell;
use core::num::NonZero;
use core::ops::Bound::*;
use core::ops::RangeBounds;
use std::fmt::Debug;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};

use fallible_collections2::ReserveError::{self, CapacityOverflow};
use fallible_collections2::vec_deque::{Drain, Error as DequeError, IndexError, RangeError};
use fallible_collections2::{Alloc, Vec as FVec, VecDeque};

const A: Alloc = Alloc::SYSTEM;

use Taggy::*;
use Taggypar::*;

/// Test-only conversion helpers for the `From` implementations that the crate
/// deliberately does not provide (they would allocate infallibly).
trait ToDeque<T> {
    fn to_deque(self) -> VecDeque<T>;
}

impl<T> ToDeque<T> for std::vec::Vec<T> {
    fn to_deque(self) -> VecDeque<T> {
        VecDeque::from_iter_in(self, A).unwrap()
    }
}

impl<T> ToDeque<T> for FVec<T> {
    fn to_deque(self) -> VecDeque<T> {
        VecDeque::from_vec_in(self)
    }
}

impl<T, const N: usize> ToDeque<T> for [T; N] {
    fn to_deque(self) -> VecDeque<T> {
        VecDeque::from_array_in(self, A).unwrap()
    }
}

trait CollectDeque<T> {
    fn collect_deque(self) -> VecDeque<T>;
}

impl<T, I: Iterator<Item = T>> CollectDeque<T> for I {
    fn collect_deque(self) -> VecDeque<T> {
        VecDeque::from_iter_in(self, A).unwrap()
    }
}

trait CloneDeque {
    fn clone_deque(&self) -> Self;
}

impl<T: Clone> CloneDeque for VecDeque<T> {
    fn clone_deque(&self) -> Self {
        self.clone_in(A).unwrap()
    }
}

fn hash<T: Hash>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

macro_rules! assert_matches {
    ($e:expr, $p:pat $(, $msg:expr)? $(,)?) => {
        assert!(matches!($e, $p) $(, $msg)?)
    };
}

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

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Panic {
    Never,
    InDrop,
}

struct CrashTestDummy {
    id: usize,
    dropped: AtomicUsize,
}

impl CrashTestDummy {
    fn new(id: usize) -> Self {
        CrashTestDummy {
            id,
            dropped: AtomicUsize::new(0),
        }
    }

    fn spawn(&self, panic: Panic) -> Instance<'_> {
        Instance {
            origin: self,
            panic,
        }
    }

    fn dropped(&self) -> usize {
        self.dropped.load(Ordering::SeqCst)
    }
}

struct Instance<'a> {
    origin: &'a CrashTestDummy,
    panic: Panic,
}

impl Drop for Instance<'_> {
    fn drop(&mut self) {
        self.origin.dropped.fetch_add(1, Ordering::SeqCst);
        if self.panic == Panic::InDrop {
            panic!("panic in `drop`");
        }
    }
}

#[allow(dead_code)]
impl Instance<'_> {
    fn id(&self) -> usize {
        self.origin.id
    }
}

#[test]
fn test_simple() {
    let mut d = VecDeque::new_in(A);
    assert_eq!(d.len(), 0);
    d.push_front(17).unwrap();
    d.push_front(42).unwrap();
    d.push_back(137).unwrap();
    assert_eq!(d.len(), 3);
    d.push_back(137).unwrap();
    assert_eq!(d.len(), 4);
    assert_eq!(*d.front().unwrap(), 42);
    assert_eq!(*d.back().unwrap(), 137);
    let mut i = d.pop_front();
    assert_eq!(i, Some(42));
    i = d.pop_back();
    assert_eq!(i, Some(137));
    i = d.pop_back();
    assert_eq!(i, Some(137));
    i = d.pop_back();
    assert_eq!(i, Some(17));
    assert_eq!(d.len(), 0);
    d.push_back(3).unwrap();
    assert_eq!(d.len(), 1);
    d.push_front(2).unwrap();
    assert_eq!(d.len(), 2);
    d.push_back(4).unwrap();
    assert_eq!(d.len(), 3);
    d.push_front(1).unwrap();
    assert_eq!(d.len(), 4);
    assert_eq!(*d.get(0).unwrap(), 1);
    assert_eq!(*d.get(1).unwrap(), 2);
    assert_eq!(*d.get(2).unwrap(), 3);
    assert_eq!(*d.get(3).unwrap(), 4);
}

fn test_parameterized<T: Clone + PartialEq + Debug>(a: T, b: T, c: T, d: T) {
    let mut deq = VecDeque::new_in(A);
    assert_eq!(deq.len(), 0);
    deq.push_front(a.clone()).unwrap();
    deq.push_front(b.clone()).unwrap();
    deq.push_back(c.clone()).unwrap();
    assert_eq!(deq.len(), 3);
    deq.push_back(d.clone()).unwrap();
    assert_eq!(deq.len(), 4);
    assert_eq!((*deq.front().unwrap()).clone(), b.clone());
    assert_eq!((*deq.back().unwrap()).clone(), d.clone());
    assert_eq!(deq.pop_front().unwrap(), b.clone());
    assert_eq!(deq.pop_back().unwrap(), d.clone());
    assert_eq!(deq.pop_back().unwrap(), c.clone());
    assert_eq!(deq.pop_back().unwrap(), a.clone());
    assert_eq!(deq.len(), 0);
    deq.push_back(c.clone()).unwrap();
    assert_eq!(deq.len(), 1);
    deq.push_front(b.clone()).unwrap();
    assert_eq!(deq.len(), 2);
    deq.push_back(d.clone()).unwrap();
    assert_eq!(deq.len(), 3);
    deq.push_front(a.clone()).unwrap();
    assert_eq!(deq.len(), 4);
    assert_eq!(deq.get(0).unwrap().clone(), a.clone());
    assert_eq!(deq.get(1).unwrap().clone(), b.clone());
    assert_eq!(deq.get(2).unwrap().clone(), c.clone());
    assert_eq!(deq.get(3).unwrap().clone(), d.clone());
}

#[test]
fn test_pop_if() {
    let mut deq: VecDeque<_> = vec![0, 1, 2, 3, 4].to_deque();
    let pred = |x: &mut i32| *x % 2 == 0;

    assert_eq!(deq.pop_front_if(pred), Some(0));
    assert_eq!(deq, [1, 2, 3, 4]);

    assert_eq!(deq.pop_front_if(pred), None);
    assert_eq!(deq, [1, 2, 3, 4]);

    assert_eq!(deq.pop_back_if(pred), Some(4));
    assert_eq!(deq, [1, 2, 3]);

    assert_eq!(deq.pop_back_if(pred), None);
    assert_eq!(deq, [1, 2, 3]);
}

#[test]
fn test_pop_if_empty() {
    let mut deq = VecDeque::<i32>::new_in(A);
    assert_eq!(deq.pop_front_if(|_| true), None);
    assert_eq!(deq.pop_back_if(|_| true), None);
    assert!(deq.is_empty());
}

#[test]
fn test_pop_if_mutates() {
    let mut v: VecDeque<_> = vec![-1, 1].to_deque();
    let pred = |x: &mut i32| {
        *x *= 2;
        false
    };
    assert_eq!(v.pop_front_if(pred), None);
    assert_eq!(v, [-2, 1]);
    assert_eq!(v.pop_back_if(pred), None);
    assert_eq!(v, [-2, 2]);
}

#[test]
fn test_push_front_grow() {
    let mut deq = VecDeque::new_in(A);
    for i in 0..66 {
        deq.push_front(i).unwrap();
    }
    assert_eq!(deq.len(), 66);

    for i in 0..66 {
        assert_eq!(*deq.get(i).unwrap(), 65 - i);
    }

    let mut deq = VecDeque::new_in(A);
    for i in 0..66 {
        deq.push_back(i).unwrap();
    }

    for i in 0..66 {
        assert_eq!(*deq.get(i).unwrap(), i);
    }
}

#[test]
fn test_index() {
    let mut deq = VecDeque::new_in(A);
    for i in 1..4 {
        deq.push_front(i).unwrap();
    }
    assert_eq!(deq.get(1), Some(&2));
}

#[test]
fn test_index_out_of_bounds() {
    let mut deq = VecDeque::new_in(A);
    for i in 1..4 {
        deq.push_front(i).unwrap();
    }
    assert_eq!(deq.get(3), None);
    assert_eq!(deq.get_mut(3), None);
}

#[test]
fn test_range_start_overflow() {
    let deq = ToDeque::to_deque(vec![1, 2, 3]);
    assert!(matches!(
        deq.range((Included(0), Included(usize::MAX))),
        Err(RangeError::Overflow)
    ));
}

#[test]
fn test_range_end_overflow() {
    let deq = ToDeque::to_deque(vec![1, 2, 3]);
    assert!(matches!(
        deq.range((Excluded(usize::MAX), Included(0))),
        Err(RangeError::Overflow)
    ));
}

#[derive(Clone, PartialEq, Debug)]
enum Taggy {
    One(i32),
    Two(i32, i32),
    Three(i32, i32, i32),
}

#[derive(Clone, PartialEq, Debug)]
enum Taggypar<T> {
    Onepar(T),
    Twopar(T, T),
    Threepar(T, T, T),
}

#[derive(Clone, PartialEq, Debug)]
struct RecCy {
    x: i32,
    y: i32,
    t: Taggy,
}

#[test]
fn test_param_int() {
    test_parameterized::<i32>(5, 72, 64, 175);
}

#[test]
fn test_param_taggy() {
    test_parameterized::<Taggy>(One(1), Two(1, 2), Three(1, 2, 3), Two(17, 42));
}

#[test]
fn test_param_taggypar() {
    test_parameterized::<Taggypar<i32>>(
        Onepar::<i32>(1),
        Twopar::<i32>(1, 2),
        Threepar::<i32>(1, 2, 3),
        Twopar::<i32>(17, 42),
    );
}

#[test]
fn test_param_reccy() {
    let reccy1 = RecCy {
        x: 1,
        y: 2,
        t: One(1),
    };
    let reccy2 = RecCy {
        x: 345,
        y: 2,
        t: Two(1, 2),
    };
    let reccy3 = RecCy {
        x: 1,
        y: 777,
        t: Three(1, 2, 3),
    };
    let reccy4 = RecCy {
        x: 19,
        y: 252,
        t: Two(17, 42),
    };
    test_parameterized::<RecCy>(reccy1, reccy2, reccy3, reccy4);
}

#[test]
fn test_with_capacity() {
    let mut d = VecDeque::with_capacity_in(0, A).unwrap();
    d.push_back(1).unwrap();
    assert_eq!(d.len(), 1);
    let mut d = VecDeque::with_capacity_in(50, A).unwrap();
    d.push_back(1).unwrap();
    assert_eq!(d.len(), 1);
}

#[test]
fn test_with_capacity_non_power_two() {
    let mut d3 = VecDeque::with_capacity_in(3, A).unwrap();
    d3.push_back(1).unwrap();

    // X = None, | = lo
    // [|1, X, X]
    assert_eq!(d3.pop_front(), Some(1));
    // [X, |X, X]
    assert_eq!(d3.front(), None);

    // [X, |3, X]
    d3.push_back(3).unwrap();
    // [X, |3, 6]
    d3.push_back(6).unwrap();
    // [X, X, |6]
    assert_eq!(d3.pop_front(), Some(3));

    // Pushing the lo past half way point to trigger
    // the 'B' scenario for growth
    // [9, X, |6]
    d3.push_back(9).unwrap();
    // [9, 12, |6]
    d3.push_back(12).unwrap();

    d3.push_back(15).unwrap();
    // There used to be a bug here about how the
    // VecDeque made growth assumptions about the
    // underlying Vec which didn't hold and lead
    // to corruption.
    // (Vec grows to next power of two)
    // good- [9, 12, 15, X, X, X, X, |6]
    // bug-  [15, 12, X, X, X, |6, X, X]
    assert_eq!(d3.pop_front(), Some(6));

    // Which leads us to the following state which
    // would be a failure case.
    // bug-  [15, 12, X, X, X, X, |X, X]
    assert_eq!(d3.front(), Some(&9));
}

#[test]
fn test_reserve_exact() {
    let mut d = VecDeque::new_in(A);
    d.push_back(0).unwrap();
    d.reserve_exact(50).unwrap();
    assert!(d.capacity() >= 51);
}

#[test]
fn test_reserve() {
    let mut d = VecDeque::new_in(A);
    d.push_back(0).unwrap();
    d.reserve(50).unwrap();
    assert!(d.capacity() >= 51);
}

#[test]
fn test_swap() {
    let mut d: VecDeque<_> = (0..5).collect_deque();
    d.pop_front();
    d.swap(0, 3).unwrap();
    assert_eq!(d.iter().cloned().collect::<Vec<_>>(), [4, 2, 3, 1]);
}

#[test]
fn test_iter() {
    let mut d = VecDeque::new_in(A);
    assert_eq!(d.iter().next(), None);
    assert_eq!(d.iter().size_hint(), (0, Some(0)));

    for i in 0..5 {
        d.push_back(i).unwrap();
    }
    {
        let b: &[_] = &[&0, &1, &2, &3, &4];
        assert_eq!(d.iter().collect::<Vec<_>>(), b);
    }

    for i in 6..9 {
        d.push_front(i).unwrap();
    }
    {
        let b: &[_] = &[&8, &7, &6, &0, &1, &2, &3, &4];
        assert_eq!(d.iter().collect::<Vec<_>>(), b);
    }

    let mut it = d.iter();
    let mut len = d.len();
    loop {
        match it.next() {
            None => break,
            _ => {
                len -= 1;
                assert_eq!(it.size_hint(), (len, Some(len)))
            }
        }
    }
}

#[test]
fn test_rev_iter() {
    let mut d = VecDeque::new_in(A);
    assert_eq!(d.iter().rev().next(), None);

    for i in 0..5 {
        d.push_back(i).unwrap();
    }
    {
        let b: &[_] = &[&4, &3, &2, &1, &0];
        assert_eq!(d.iter().rev().collect::<Vec<_>>(), b);
    }

    for i in 6..9 {
        d.push_front(i).unwrap();
    }
    let b: &[_] = &[&4, &3, &2, &1, &0, &6, &7, &8];
    assert_eq!(d.iter().rev().collect::<Vec<_>>(), b);
}

#[test]
fn test_mut_rev_iter_wrap() {
    let mut d = VecDeque::with_capacity_in(3, A).unwrap();
    assert!(d.iter_mut().rev().next().is_none());

    d.push_back(1).unwrap();
    d.push_back(2).unwrap();
    d.push_back(3).unwrap();
    assert_eq!(d.pop_front(), Some(1));
    d.push_back(4).unwrap();

    assert_eq!(
        d.iter_mut().rev().map(|x| *x).collect::<Vec<_>>(),
        vec![4, 3, 2]
    );
}

#[test]
fn test_mut_iter() {
    let mut d = VecDeque::new_in(A);
    assert!(d.iter_mut().next().is_none());

    for i in 0..3 {
        d.push_front(i).unwrap();
    }

    for (i, elt) in d.iter_mut().enumerate() {
        assert_eq!(*elt, 2 - i);
        *elt = i;
    }

    {
        let mut it = d.iter_mut();
        assert_eq!(*it.next().unwrap(), 0);
        assert_eq!(*it.next().unwrap(), 1);
        assert_eq!(*it.next().unwrap(), 2);
        assert!(it.next().is_none());
    }
}

#[test]
fn test_mut_rev_iter() {
    let mut d = VecDeque::new_in(A);
    assert!(d.iter_mut().rev().next().is_none());

    for i in 0..3 {
        d.push_front(i).unwrap();
    }

    for (i, elt) in d.iter_mut().rev().enumerate() {
        assert_eq!(*elt, i);
        *elt = i;
    }

    {
        let mut it = d.iter_mut().rev();
        assert_eq!(*it.next().unwrap(), 0);
        assert_eq!(*it.next().unwrap(), 1);
        assert_eq!(*it.next().unwrap(), 2);
        assert!(it.next().is_none());
    }
}

#[test]
fn test_into_iter() {
    // Empty iter
    {
        let d: VecDeque<i32> = VecDeque::new_in(A);
        let mut iter = d.into_iter();

        assert_eq!(iter.size_hint(), (0, Some(0)));
        assert_eq!(iter.next(), None);
        assert_eq!(iter.size_hint(), (0, Some(0)));
    }

    // simple iter
    {
        let mut d = VecDeque::new_in(A);
        for i in 0..5 {
            d.push_back(i).unwrap();
        }

        let b = vec![0, 1, 2, 3, 4];
        assert_eq!(d.into_iter().collect::<Vec<_>>(), b);
    }

    // wrapped iter
    {
        let mut d = VecDeque::new_in(A);
        for i in 0..5 {
            d.push_back(i).unwrap();
        }
        for i in 6..9 {
            d.push_front(i).unwrap();
        }

        let b = vec![8, 7, 6, 0, 1, 2, 3, 4];
        assert_eq!(d.into_iter().collect::<Vec<_>>(), b);
    }

    // partially used
    {
        let mut d = VecDeque::new_in(A);
        for i in 0..5 {
            d.push_back(i).unwrap();
        }
        for i in 6..9 {
            d.push_front(i).unwrap();
        }

        let mut it = d.into_iter();
        assert_eq!(it.size_hint(), (8, Some(8)));
        assert_eq!(it.next(), Some(8));
        assert_eq!(it.size_hint(), (7, Some(7)));
        assert_eq!(it.next_back(), Some(4));
        assert_eq!(it.size_hint(), (6, Some(6)));
        assert_eq!(it.next(), Some(7));
        assert_eq!(it.size_hint(), (5, Some(5)));
    }

    // advance_by
    {
        let mut d = VecDeque::new_in(A);
        for i in 0..=4 {
            d.push_back(i).unwrap();
        }
        for i in 6..=8 {
            d.push_front(i).unwrap();
        }

        let mut it = d.into_iter();
        assert_eq!(it.advance_by(1), Ok(()));
        assert_eq!(it.next(), Some(7));
        assert_eq!(it.advance_back_by(1), Ok(()));
        assert_eq!(it.next_back(), Some(3));

        let mut it = ToDeque::to_deque(vec![1, 2, 3, 4, 5]).into_iter();
        assert_eq!(it.advance_by(10), Err(NonZero::new(5).unwrap()));
        let mut it = ToDeque::to_deque(vec![1, 2, 3, 4, 5]).into_iter();
        assert_eq!(it.advance_back_by(10), Err(NonZero::new(5).unwrap()));
    }
}

#[test]
fn test_drain() {
    // Empty iter
    {
        let mut d: VecDeque<i32> = VecDeque::new_in(A);

        {
            let mut iter = d.drain(..).unwrap();

            assert_eq!(iter.size_hint(), (0, Some(0)));
            assert_eq!(iter.next(), None);
            assert_eq!(iter.size_hint(), (0, Some(0)));
        }

        assert!(d.is_empty());
    }

    // simple iter
    {
        let mut d = VecDeque::new_in(A);
        for i in 0..5 {
            d.push_back(i).unwrap();
        }

        assert_eq!(d.drain(..).unwrap().collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
        assert!(d.is_empty());
    }

    // wrapped iter
    {
        let mut d = VecDeque::new_in(A);
        for i in 0..5 {
            d.push_back(i).unwrap();
        }
        for i in 6..9 {
            d.push_front(i).unwrap();
        }
        assert_eq!(
            d.drain(..).unwrap().collect::<Vec<_>>(),
            [8, 7, 6, 0, 1, 2, 3, 4]
        );
        assert!(d.is_empty());
    }

    // partially used
    {
        let mut d: VecDeque<_> = VecDeque::new_in(A);
        for i in 0..5 {
            d.push_back(i).unwrap();
        }
        for i in 6..9 {
            d.push_front(i).unwrap();
        }

        {
            let mut it = d.drain(..).unwrap();
            assert_eq!(it.size_hint(), (8, Some(8)));
            assert_eq!(it.next(), Some(8));
            assert_eq!(it.size_hint(), (7, Some(7)));
            assert_eq!(it.next_back(), Some(4));
            assert_eq!(it.size_hint(), (6, Some(6)));
            assert_eq!(it.next(), Some(7));
            assert_eq!(it.size_hint(), (5, Some(5)));
        }
        assert!(d.is_empty());
    }
}

#[test]
fn test_from_iter() {
    let v = vec![1, 2, 3, 4, 5, 6, 7];
    let deq: VecDeque<_> = v.iter().cloned().collect_deque();
    let u: Vec<_> = deq.iter().cloned().collect();
    assert_eq!(u, v);

    let seq = (0..).step_by(2).take(256);
    let deq: VecDeque<_> = seq.collect_deque();
    for (i, &x) in deq.iter().enumerate() {
        assert_eq!(2 * i, x);
    }
    assert_eq!(deq.len(), 256);
}

#[test]
fn test_clone() {
    let mut d = VecDeque::new_in(A);
    d.push_front(17).unwrap();
    d.push_front(42).unwrap();
    d.push_back(137).unwrap();
    d.push_back(137).unwrap();
    assert_eq!(d.len(), 4);
    let mut e = d.clone_deque();
    assert_eq!(e.len(), 4);
    while !d.is_empty() {
        assert_eq!(d.pop_back(), e.pop_back());
    }
    assert_eq!(d.len(), 0);
    assert_eq!(e.len(), 0);
}

#[test]
fn test_eq() {
    let mut d = VecDeque::new_in(A);
    assert!(d == VecDeque::with_capacity_in(0, A).unwrap());
    d.push_front(137).unwrap();
    d.push_front(17).unwrap();
    d.push_front(42).unwrap();
    d.push_back(137).unwrap();
    let mut e = VecDeque::with_capacity_in(0, A).unwrap();
    e.push_back(42).unwrap();
    e.push_back(17).unwrap();
    e.push_back(137).unwrap();
    e.push_back(137).unwrap();
    assert!(&e == &d);
    e.pop_back();
    e.push_back(0).unwrap();
    assert!(e != d);
    e.clear();
    assert!(e == VecDeque::new_in(A));
}

#[test]
fn test_partial_eq_array() {
    let d = VecDeque::<char>::new_in(A);
    assert!(d == []);

    let mut d = VecDeque::new_in(A);
    d.push_front('a').unwrap();
    assert!(d == ['a']);

    let mut d = VecDeque::new_in(A);
    d.push_back('a').unwrap();
    assert!(d == ['a']);

    let mut d = VecDeque::new_in(A);
    d.push_back('a').unwrap();
    d.push_back('b').unwrap();
    assert!(d == ['a', 'b']);
}

#[test]
fn test_hash() {
    let mut x = VecDeque::new_in(A);
    let mut y = VecDeque::new_in(A);

    x.push_back(1).unwrap();
    x.push_back(2).unwrap();
    x.push_back(3).unwrap();

    y.push_back(0).unwrap();
    y.push_back(1).unwrap();
    y.pop_front();
    y.push_back(2).unwrap();
    y.push_back(3).unwrap();

    assert!(hash(&x) == hash(&y));
}

#[test]
fn test_hash_after_rotation() {
    // test that two deques hash equal even if elements are laid out differently
    let len = 28;
    let mut ring: VecDeque<i32> = (0..len as i32).collect_deque();
    let orig = ring.clone_deque();
    for _ in 0..ring.capacity() {
        // shift values 1 step to the right by pop, sub one, push
        ring.pop_front();
        for elt in &mut ring {
            *elt -= 1;
        }
        ring.push_back(len - 1).unwrap();
        assert_eq!(hash(&orig), hash(&ring));
        assert_eq!(orig, ring);
        assert_eq!(ring, orig);
    }
}

#[test]
fn test_eq_after_rotation() {
    // test that two deques are equal even if elements are laid out differently
    let len = 28;
    let mut ring: VecDeque<i32> = (0..len as i32).collect_deque();
    let mut shifted = ring.clone_deque();
    for _ in 0..10 {
        // shift values 1 step to the right by pop, sub one, push
        ring.pop_front();
        for elt in &mut ring {
            *elt -= 1;
        }
        ring.push_back(len - 1).unwrap();
    }

    // try every shift
    for _ in 0..shifted.capacity() {
        shifted.pop_front();
        for elt in &mut shifted {
            *elt -= 1;
        }
        shifted.push_back(len - 1).unwrap();
        assert_eq!(shifted, ring);
        assert_eq!(ring, shifted);
    }
}

#[test]
fn test_ord() {
    let x = VecDeque::new_in(A);
    let mut y = VecDeque::new_in(A);
    y.push_back(1).unwrap();
    y.push_back(2).unwrap();
    y.push_back(3).unwrap();
    assert!(x < y);
    assert!(y > x);
    assert!(x <= x);
    assert!(x >= x);
}

#[test]
fn test_show() {
    let ringbuf: VecDeque<_> = (0..10).collect_deque();
    assert_eq!(format!("{ringbuf:?}"), "[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]");

    let ringbuf: VecDeque<_> = vec!["just", "one", "test", "more"]
        .iter()
        .cloned()
        .collect_deque();
    assert_eq!(
        format!("{ringbuf:?}"),
        "[\"just\", \"one\", \"test\", \"more\"]"
    );
}

#[test]
fn test_drop() {
    struct_with_counted_drop!(Elem, DROPS);

    let mut ring = VecDeque::new_in(A);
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

    let mut ring = VecDeque::new_in(A);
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

    let mut ring = VecDeque::new_in(A);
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

    let mut q = VecDeque::new_in(A);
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

#[test]
fn test_reserve_grow() {
    // test growth path A
    // [T o o H] -> [T o o H . . . . ]
    let mut ring = VecDeque::with_capacity_in(4, A).unwrap();
    for i in 0..3 {
        ring.push_back(i).unwrap();
    }
    ring.reserve(7).unwrap();
    for i in 0..3 {
        assert_eq!(ring.pop_front(), Some(i));
    }

    // test growth path B
    // [H T o o] -> [. T o o H . . . ]
    let mut ring = VecDeque::with_capacity_in(4, A).unwrap();
    for i in 0..1 {
        ring.push_back(i).unwrap();
        assert_eq!(ring.pop_front(), Some(i));
    }
    for i in 0..3 {
        ring.push_back(i).unwrap();
    }
    ring.reserve(7).unwrap();
    for i in 0..3 {
        assert_eq!(ring.pop_front(), Some(i));
    }

    // test growth path C
    // [o o H T] -> [o o H . . . . T ]
    let mut ring = VecDeque::with_capacity_in(4, A).unwrap();
    for i in 0..3 {
        ring.push_back(i).unwrap();
        assert_eq!(ring.pop_front(), Some(i));
    }
    for i in 0..3 {
        ring.push_back(i).unwrap();
    }
    ring.reserve(7).unwrap();
    for i in 0..3 {
        assert_eq!(ring.pop_front(), Some(i));
    }
}

#[test]
fn test_get() {
    let mut ring = VecDeque::new_in(A);
    ring.push_back(0).unwrap();
    assert_eq!(ring.get(0), Some(&0));
    assert_eq!(ring.get(1), None);

    ring.push_back(1).unwrap();
    assert_eq!(ring.get(0), Some(&0));
    assert_eq!(ring.get(1), Some(&1));
    assert_eq!(ring.get(2), None);

    ring.push_back(2).unwrap();
    assert_eq!(ring.get(0), Some(&0));
    assert_eq!(ring.get(1), Some(&1));
    assert_eq!(ring.get(2), Some(&2));
    assert_eq!(ring.get(3), None);

    assert_eq!(ring.pop_front(), Some(0));
    assert_eq!(ring.get(0), Some(&1));
    assert_eq!(ring.get(1), Some(&2));
    assert_eq!(ring.get(2), None);

    assert_eq!(ring.pop_front(), Some(1));
    assert_eq!(ring.get(0), Some(&2));
    assert_eq!(ring.get(1), None);

    assert_eq!(ring.pop_front(), Some(2));
    assert_eq!(ring.get(0), None);
    assert_eq!(ring.get(1), None);
}

#[test]
fn test_get_mut() {
    let mut ring = VecDeque::new_in(A);
    for i in 0..3 {
        ring.push_back(i).unwrap();
    }

    match ring.get_mut(1) {
        Some(x) => *x = -1,
        None => (),
    };

    assert_eq!(ring.get_mut(0), Some(&mut 0));
    assert_eq!(ring.get_mut(1), Some(&mut -1));
    assert_eq!(ring.get_mut(2), Some(&mut 2));
    assert_eq!(ring.get_mut(3), None);

    assert_eq!(ring.pop_front(), Some(0));
    assert_eq!(ring.get_mut(0), Some(&mut -1));
    assert_eq!(ring.get_mut(1), Some(&mut 2));
    assert_eq!(ring.get_mut(2), None);
}

#[test]
fn test_front() {
    let mut ring = VecDeque::new_in(A);
    ring.push_back(10).unwrap();
    ring.push_back(20).unwrap();
    assert_eq!(ring.front(), Some(&10));
    ring.pop_front();
    assert_eq!(ring.front(), Some(&20));
    ring.pop_front();
    assert_eq!(ring.front(), None);
}

#[test]
fn test_as_slices() {
    let mut ring: VecDeque<i32> = VecDeque::with_capacity_in(127, A).unwrap();
    let cap = ring.capacity() as i32;
    let first = cap / 2;
    let last = cap - first;
    for i in 0..first {
        ring.push_back(i).unwrap();

        let (left, right) = ring.as_slices();
        let expected: Vec<_> = (0..=i).collect();
        assert_eq!(left, &expected[..]);
        assert_eq!(right, []);
    }

    for j in -last..0 {
        ring.push_front(j).unwrap();
        let (left, right) = ring.as_slices();
        let expected_left: Vec<_> = (-last..=j).rev().collect();
        let expected_right: Vec<_> = (0..first).collect();
        assert_eq!(left, &expected_left[..]);
        assert_eq!(right, &expected_right[..]);
    }

    assert_eq!(ring.len() as i32, cap);
    assert_eq!(ring.capacity() as i32, cap);
}

#[test]
fn test_as_mut_slices() {
    let mut ring: VecDeque<i32> = VecDeque::with_capacity_in(127, A).unwrap();
    let cap = ring.capacity() as i32;
    let first = cap / 2;
    let last = cap - first;
    for i in 0..first {
        ring.push_back(i).unwrap();

        let (left, right) = ring.as_mut_slices();
        let expected: Vec<_> = (0..=i).collect();
        assert_eq!(left, &expected[..]);
        assert_eq!(right, []);
    }

    for j in -last..0 {
        ring.push_front(j).unwrap();
        let (left, right) = ring.as_mut_slices();
        let expected_left: Vec<_> = (-last..=j).rev().collect();
        let expected_right: Vec<_> = (0..first).collect();
        assert_eq!(left, &expected_left[..]);
        assert_eq!(right, &expected_right[..]);
    }

    assert_eq!(ring.len() as i32, cap);
    assert_eq!(ring.capacity() as i32, cap);
}

#[test]
fn test_append() {
    let mut a: VecDeque<_> = [1, 2, 3].into_iter().collect_deque();
    let mut b: VecDeque<_> = [4, 5, 6].into_iter().collect_deque();

    // normal append
    a.append(&mut b).unwrap();
    assert_eq!(a.iter().cloned().collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6]);
    assert_eq!(b.iter().cloned().collect::<Vec<_>>(), []);

    // append nothing to something
    a.append(&mut b).unwrap();
    assert_eq!(a.iter().cloned().collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6]);
    assert_eq!(b.iter().cloned().collect::<Vec<_>>(), []);

    // append something to nothing
    b.append(&mut a).unwrap();
    assert_eq!(b.iter().cloned().collect::<Vec<_>>(), [1, 2, 3, 4, 5, 6]);
    assert_eq!(a.iter().cloned().collect::<Vec<_>>(), []);
}

#[test]
fn test_append_permutations() {
    fn construct_vec_deque(
        push_back: usize,
        pop_back: usize,
        push_front: usize,
        pop_front: usize,
    ) -> VecDeque<usize> {
        let mut out = VecDeque::new_in(A);
        for a in 0..push_back {
            out.push_back(a).unwrap();
        }
        for b in 0..push_front {
            out.push_front(push_back + b).unwrap();
        }
        for _ in 0..pop_back {
            out.pop_back();
        }
        for _ in 0..pop_front {
            out.pop_front();
        }
        out
    }

    // Miri is too slow
    let max = if cfg!(miri) { 3 } else { 5 };

    // Many different permutations of both the `VecDeque` getting appended to
    // and the one getting appended are generated to check `append`.
    // This ensures all 6 code paths of `append` are tested.
    for src_push_back in 0..max {
        for src_push_front in 0..max {
            // doesn't pop more values than are pushed
            for src_pop_back in 0..(src_push_back + src_push_front) {
                for src_pop_front in 0..(src_push_back + src_push_front - src_pop_back) {
                    let src = construct_vec_deque(
                        src_push_back,
                        src_pop_back,
                        src_push_front,
                        src_pop_front,
                    );

                    for dst_push_back in 0..max {
                        for dst_push_front in 0..max {
                            for dst_pop_back in 0..(dst_push_back + dst_push_front) {
                                for dst_pop_front in
                                    0..(dst_push_back + dst_push_front - dst_pop_back)
                                {
                                    let mut dst = construct_vec_deque(
                                        dst_push_back,
                                        dst_pop_back,
                                        dst_push_front,
                                        dst_pop_front,
                                    );
                                    let mut src = src.clone_deque();

                                    // Assert that appending `src` to `dst` gives the same order
                                    // of values as iterating over both in sequence.
                                    let correct = dst
                                        .iter()
                                        .chain(src.iter())
                                        .cloned()
                                        .collect::<Vec<usize>>();
                                    dst.append(&mut src).unwrap();
                                    assert_eq!(dst, correct[..]);
                                    assert!(src.is_empty());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

struct DropCounter<'a> {
    count: &'a mut u32,
}

impl Drop for DropCounter<'_> {
    fn drop(&mut self) {
        *self.count += 1;
    }
}

#[test]
fn test_append_double_drop() {
    let (mut count_a, mut count_b) = (0, 0);
    {
        let mut a = VecDeque::new_in(A);
        let mut b = VecDeque::new_in(A);
        a.push_back(DropCounter {
            count: &mut count_a,
        })
        .unwrap();
        b.push_back(DropCounter {
            count: &mut count_b,
        })
        .unwrap();

        a.append(&mut b).unwrap();
    }
    assert_eq!(count_a, 1);
    assert_eq!(count_b, 1);
}

#[test]
fn test_append_zst_capacity_overflow() {
    let mut v = FVec::<()>::with_capacity_in(usize::MAX, A).unwrap();
    // note: using resize instead of set_len here would
    //       be *extremely* slow in unoptimized builds.
    // SAFETY: `v` has capacity `usize::MAX`, and no initialization
    //         is needed for empty tuples.
    unsafe { v.set_len(usize::MAX) };
    let mut v = VecDeque::from_vec_in(v);
    let mut w: VecDeque<()> = [()].to_deque();
    assert_eq!(v.append(&mut w), Err(ReserveError::CapacityOverflow));
}

#[test]
fn test_retain() {
    let mut buf = VecDeque::new_in(A);
    buf.extend(1..5).unwrap();
    buf.retain(|&x| x % 2 == 0);
    let v: Vec<_> = buf.into_iter().collect();
    assert_eq!(&v[..], &[2, 4]);
}

#[test]
fn test_extend_ref() {
    let mut v = VecDeque::new_in(A);
    v.push_back(1).unwrap();
    v.extend([2, 3, 4]).unwrap();

    assert_eq!(v.len(), 4);
    assert_eq!(*v.get(0).unwrap(), 1);
    assert_eq!(*v.get(1).unwrap(), 2);
    assert_eq!(*v.get(2).unwrap(), 3);
    assert_eq!(*v.get(3).unwrap(), 4);

    let mut w = VecDeque::new_in(A);
    w.push_back(5).unwrap();
    w.push_back(6).unwrap();
    v.extend(w.iter().cloned()).unwrap();

    assert_eq!(v.len(), 6);
    assert_eq!(*v.get(0).unwrap(), 1);
    assert_eq!(*v.get(1).unwrap(), 2);
    assert_eq!(*v.get(2).unwrap(), 3);
    assert_eq!(*v.get(3).unwrap(), 4);
    assert_eq!(*v.get(4).unwrap(), 5);
    assert_eq!(*v.get(5).unwrap(), 6);
}

#[test]
fn test_contains() {
    let mut v = VecDeque::new_in(A);
    v.extend([2, 3, 4]).unwrap();

    assert!(v.contains(&3));
    assert!(!v.contains(&1));

    v.clear();

    assert!(!v.contains(&3));
}

#[allow(dead_code)]
fn assert_covariance() {
    fn drain<'new>(d: Drain<'static, &'static str>) -> Drain<'new, &'new str> {
        d
    }
}

#[test]
fn test_is_empty() {
    let mut v = VecDeque::<i32>::new_in(A);
    assert!(v.is_empty());
    assert!(v.iter().is_empty());
    assert!(v.iter_mut().is_empty());
    v.extend([2, 3, 4]).unwrap();
    assert!(!v.is_empty());
    assert!(!v.iter().is_empty());
    assert!(!v.iter_mut().is_empty());
    while let Some(_) = v.pop_front() {
        assert_eq!(v.is_empty(), v.len() == 0);
        assert_eq!(v.iter().is_empty(), v.iter().len() == 0);
        assert_eq!(v.iter_mut().is_empty(), v.iter_mut().len() == 0);
    }
    assert!(v.is_empty());
    assert!(v.iter().is_empty());
    assert!(v.iter_mut().is_empty());
    assert!(v.into_iter().is_empty());
}

#[test]
fn test_reserve_exact_2() {
    // This is all the same as test_reserve

    let mut v = VecDeque::new_in(A);

    v.reserve_exact(2).unwrap();
    assert!(v.capacity() >= 2);

    for i in 0..16 {
        v.push_back(i).unwrap();
    }

    assert!(v.capacity() >= 16);
    v.reserve_exact(16).unwrap();
    assert!(v.capacity() >= 32);

    v.push_back(16).unwrap();

    v.reserve_exact(16).unwrap();
    assert!(v.capacity() >= 33)
}

#[test]
#[cfg_attr(miri, ignore)] // Miri does not support signalling OOM
fn test_try_with_capacity() {
    let vec: VecDeque<u32> = VecDeque::with_capacity_in(5, A).unwrap();
    assert_eq!(0, vec.len());
    assert!(vec.capacity() >= 5 && vec.capacity() <= isize::MAX as usize / 4);

    assert!(VecDeque::<u16>::with_capacity_in(isize::MAX as usize + 1, A).is_err());
}

#[test]
#[cfg_attr(miri, ignore)] // Miri does not support signalling OOM
fn test_try_reserve() {
    // These are the interesting cases:
    // * exactly isize::MAX should never trigger a CapacityOverflow (can be OOM)
    // * > isize::MAX should always fail
    //    * On 16/32-bit should CapacityOverflow
    //    * On 64-bit should OOM
    // * overflow may trigger when adding `len` to `cap` (in number of elements)
    // * overflow may trigger when multiplying `new_cap` by size_of::<T> (to get bytes)

    const MAX_CAP: usize = isize::MAX as usize;
    const MAX_USIZE: usize = usize::MAX;

    {
        // Note: basic stuff is checked by test_reserve
        let mut empty_bytes: VecDeque<u8> = VecDeque::new_in(A);

        // Check isize::MAX doesn't count as an overflow
        if let Err(CapacityOverflow) = empty_bytes.reserve(MAX_CAP).map_err(|e| e.kind()) {
            panic!("isize::MAX shouldn't trigger an overflow!");
        }
        // Play it again, frank! (just to be sure)
        if let Err(CapacityOverflow) = empty_bytes.reserve(MAX_CAP).map_err(|e| e.kind()) {
            panic!("isize::MAX shouldn't trigger an overflow!");
        }

        // Check isize::MAX + 1 does count as overflow
        assert_matches!(
            empty_bytes.reserve(MAX_CAP + 1).map_err(|e| e.kind()),
            Err(CapacityOverflow),
            "isize::MAX + 1 should trigger an overflow!"
        );

        // Check usize::MAX does count as overflow
        assert_matches!(
            empty_bytes.reserve(MAX_USIZE).map_err(|e| e.kind()),
            Err(CapacityOverflow),
            "usize::MAX should trigger an overflow!"
        );
    }

    {
        // Same basic idea, but with non-zero len
        let mut ten_bytes: VecDeque<u8> =
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10].into_iter().collect_deque();

        if let Err(CapacityOverflow) = ten_bytes.reserve(MAX_CAP - 10).map_err(|e| e.kind()) {
            panic!("isize::MAX shouldn't trigger an overflow!");
        }
        if let Err(CapacityOverflow) = ten_bytes.reserve(MAX_CAP - 10).map_err(|e| e.kind()) {
            panic!("isize::MAX shouldn't trigger an overflow!");
        }

        assert_matches!(
            ten_bytes.reserve(MAX_CAP - 9).map_err(|e| e.kind()),
            Err(CapacityOverflow),
            "isize::MAX + 1 should trigger an overflow!"
        );

        // Should always overflow in the add-to-len
        assert_matches!(
            ten_bytes.reserve(MAX_USIZE).map_err(|e| e.kind()),
            Err(CapacityOverflow),
            "usize::MAX should trigger an overflow!"
        );
    }

    {
        // Same basic idea, but with interesting type size
        let mut ten_u32s: VecDeque<u32> =
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10].into_iter().collect_deque();

        if let Err(CapacityOverflow) = ten_u32s.reserve(MAX_CAP / 4 - 10).map_err(|e| e.kind()) {
            panic!("isize::MAX shouldn't trigger an overflow!");
        }
        if let Err(CapacityOverflow) = ten_u32s.reserve(MAX_CAP / 4 - 10).map_err(|e| e.kind()) {
            panic!("isize::MAX shouldn't trigger an overflow!");
        }

        assert_matches!(
            ten_u32s.reserve(MAX_CAP / 4 - 9).map_err(|e| e.kind()),
            Err(CapacityOverflow),
            "isize::MAX + 1 should trigger an overflow!"
        );

        // Should fail in the mul-by-size
        assert_matches!(
            ten_u32s.reserve(MAX_USIZE - 20).map_err(|e| e.kind()),
            Err(CapacityOverflow),
            "usize::MAX should trigger an overflow!"
        );
    }
}

#[test]
#[cfg_attr(miri, ignore)] // Miri does not support signalling OOM
fn test_try_reserve_exact() {
    // This is exactly the same as test_reserve with the method changed.
    // See that test for comments.

    const MAX_CAP: usize = isize::MAX as usize;
    const MAX_USIZE: usize = usize::MAX;

    {
        let mut empty_bytes: VecDeque<u8> = VecDeque::new_in(A);

        if let Err(CapacityOverflow) = empty_bytes.reserve_exact(MAX_CAP).map_err(|e| e.kind()) {
            panic!("isize::MAX shouldn't trigger an overflow!");
        }
        if let Err(CapacityOverflow) = empty_bytes.reserve_exact(MAX_CAP).map_err(|e| e.kind()) {
            panic!("isize::MAX shouldn't trigger an overflow!");
        }

        assert_matches!(
            empty_bytes.reserve_exact(MAX_CAP + 1).map_err(|e| e.kind()),
            Err(CapacityOverflow),
            "isize::MAX + 1 should trigger an overflow!"
        );

        assert_matches!(
            empty_bytes.reserve_exact(MAX_USIZE).map_err(|e| e.kind()),
            Err(CapacityOverflow),
            "usize::MAX should trigger an overflow!"
        );
    }

    {
        let mut ten_bytes: VecDeque<u8> =
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10].into_iter().collect_deque();

        if let Err(CapacityOverflow) = ten_bytes.reserve_exact(MAX_CAP - 10).map_err(|e| e.kind()) {
            panic!("isize::MAX shouldn't trigger an overflow!");
        }
        if let Err(CapacityOverflow) = ten_bytes.reserve_exact(MAX_CAP - 10).map_err(|e| e.kind()) {
            panic!("isize::MAX shouldn't trigger an overflow!");
        }

        assert_matches!(
            ten_bytes.reserve_exact(MAX_CAP - 9).map_err(|e| e.kind()),
            Err(CapacityOverflow),
            "isize::MAX + 1 should trigger an overflow!"
        );

        assert_matches!(
            ten_bytes.reserve_exact(MAX_USIZE).map_err(|e| e.kind()),
            Err(CapacityOverflow),
            "usize::MAX should trigger an overflow!"
        );
    }

    {
        let mut ten_u32s: VecDeque<u32> =
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10].into_iter().collect_deque();

        if let Err(CapacityOverflow) = ten_u32s
            .reserve_exact(MAX_CAP / 4 - 10)
            .map_err(|e| e.kind())
        {
            panic!("isize::MAX shouldn't trigger an overflow!");
        }
        if let Err(CapacityOverflow) = ten_u32s
            .reserve_exact(MAX_CAP / 4 - 10)
            .map_err(|e| e.kind())
        {
            panic!("isize::MAX shouldn't trigger an overflow!");
        }

        assert_matches!(
            ten_u32s
                .reserve_exact(MAX_CAP / 4 - 9)
                .map_err(|e| e.kind()),
            Err(CapacityOverflow),
            "isize::MAX + 1 should trigger an overflow!"
        );

        assert_matches!(
            ten_u32s.reserve_exact(MAX_USIZE - 20).map_err(|e| e.kind()),
            Err(CapacityOverflow),
            "usize::MAX should trigger an overflow!"
        );
    }
}

#[test]
fn test_rotate_nop() {
    let mut v: VecDeque<_> = (0..10).collect_deque();
    assert_unchanged(&v);

    v.rotate_left(0).unwrap();
    assert_unchanged(&v);

    v.rotate_left(10).unwrap();
    assert_unchanged(&v);

    v.rotate_right(0).unwrap();
    assert_unchanged(&v);

    v.rotate_right(10).unwrap();
    assert_unchanged(&v);

    v.rotate_left(3).unwrap();
    v.rotate_right(3).unwrap();
    assert_unchanged(&v);

    v.rotate_right(3).unwrap();
    v.rotate_left(3).unwrap();
    assert_unchanged(&v);

    v.rotate_left(6).unwrap();
    v.rotate_right(6).unwrap();
    assert_unchanged(&v);

    v.rotate_right(6).unwrap();
    v.rotate_left(6).unwrap();
    assert_unchanged(&v);

    v.rotate_left(3).unwrap();
    v.rotate_left(7).unwrap();
    assert_unchanged(&v);

    v.rotate_right(4).unwrap();
    v.rotate_right(6).unwrap();
    assert_unchanged(&v);

    v.rotate_left(1).unwrap();
    v.rotate_left(2).unwrap();
    v.rotate_left(3).unwrap();
    v.rotate_left(4).unwrap();
    assert_unchanged(&v);

    v.rotate_right(1).unwrap();
    v.rotate_right(2).unwrap();
    v.rotate_right(3).unwrap();
    v.rotate_right(4).unwrap();
    assert_unchanged(&v);

    fn assert_unchanged(v: &VecDeque<i32>) {
        assert_eq!(v, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    }
}

#[test]
fn test_rotate_left_parts() {
    let mut v: VecDeque<_> = VecDeque::with_capacity_in(8, A).unwrap();
    v.extend(1..=7).unwrap();
    v.rotate_left(2).unwrap();
    assert_eq!(v.as_slices(), (&[3, 4, 5, 6, 7, 1][..], &[2][..]));
    v.rotate_left(2).unwrap();
    assert_eq!(v.as_slices(), (&[5, 6, 7, 1][..], &[2, 3, 4][..]));
    v.rotate_left(2).unwrap();
    assert_eq!(v.as_slices(), (&[7, 1][..], &[2, 3, 4, 5, 6][..]));
    v.rotate_left(2).unwrap();
    assert_eq!(v.as_slices(), (&[2, 3, 4, 5, 6, 7, 1][..], &[][..]));
    v.rotate_left(2).unwrap();
    assert_eq!(v.as_slices(), (&[4, 5, 6, 7, 1, 2][..], &[3][..]));
    v.rotate_left(2).unwrap();
    assert_eq!(v.as_slices(), (&[6, 7, 1, 2][..], &[3, 4, 5][..]));
    v.rotate_left(2).unwrap();
    assert_eq!(v.as_slices(), (&[1, 2][..], &[3, 4, 5, 6, 7][..]));
}

#[test]
fn test_rotate_right_parts() {
    let mut v: VecDeque<_> = VecDeque::with_capacity_in(8, A).unwrap();
    v.extend(1..=7).unwrap();
    v.rotate_right(2).unwrap();
    assert_eq!(v.as_slices(), (&[6, 7][..], &[1, 2, 3, 4, 5][..]));
    v.rotate_right(2).unwrap();
    assert_eq!(v.as_slices(), (&[4, 5, 6, 7][..], &[1, 2, 3][..]));
    v.rotate_right(2).unwrap();
    assert_eq!(v.as_slices(), (&[2, 3, 4, 5, 6, 7][..], &[1][..]));
    v.rotate_right(2).unwrap();
    assert_eq!(v.as_slices(), (&[7, 1, 2, 3, 4, 5, 6][..], &[][..]));
    v.rotate_right(2).unwrap();
    assert_eq!(v.as_slices(), (&[5, 6][..], &[7, 1, 2, 3, 4][..]));
    v.rotate_right(2).unwrap();
    assert_eq!(v.as_slices(), (&[3, 4, 5, 6][..], &[7, 1, 2][..]));
    v.rotate_right(2).unwrap();
    assert_eq!(v.as_slices(), (&[1, 2, 3, 4, 5, 6][..], &[7][..]));
}

#[test]
fn test_rotate_left_random() {
    let shifts = [
        6, 1, 0, 11, 12, 1, 11, 7, 9, 3, 6, 1, 4, 0, 5, 1, 3, 1, 12, 8, 3, 1, 11, 11, 9, 4, 12, 3,
        12, 9, 11, 1, 7, 9, 7, 2,
    ];
    let n = 12;
    let mut v: VecDeque<_> = (0..n).collect_deque();
    let mut total_shift = 0;
    for shift in shifts.iter().cloned() {
        v.rotate_left(shift).unwrap();
        total_shift += shift;
        for i in 0..n {
            assert_eq!(*v.get(i).unwrap(), (i + total_shift) % n);
        }
    }
}

#[test]
fn test_rotate_right_random() {
    let shifts = [
        6, 1, 0, 11, 12, 1, 11, 7, 9, 3, 6, 1, 4, 0, 5, 1, 3, 1, 12, 8, 3, 1, 11, 11, 9, 4, 12, 3,
        12, 9, 11, 1, 7, 9, 7, 2,
    ];
    let n = 12;
    let mut v: VecDeque<_> = (0..n).collect_deque();
    let mut total_shift = 0;
    for shift in shifts.iter().cloned() {
        v.rotate_right(shift).unwrap();
        total_shift += shift;
        for i in 0..n {
            assert_eq!(*v.get((i + total_shift) % n).unwrap(), i);
        }
    }
}

#[test]
fn test_try_fold_empty() {
    assert_eq!(
        Some(0),
        VecDeque::<u32>::new_in(A).iter().try_fold(0, |_, _| None)
    );
}

#[test]
fn test_try_fold_none() {
    let v: VecDeque<u32> = (0..12).collect_deque();
    assert_eq!(
        None,
        v.into_iter()
            .try_fold(0, |a, b| if b < 11 { Some(a + b) } else { None })
    );
}

#[test]
fn test_try_fold_ok() {
    let v: VecDeque<u32> = (0..12).collect_deque();
    assert_eq!(Ok::<_, ()>(66), v.into_iter().try_fold(0, |a, b| Ok(a + b)));
}

#[test]
fn test_try_fold_unit() {
    let v: VecDeque<()> = std::iter::repeat(()).take(42).collect_deque();
    assert_eq!(Some(()), v.into_iter().try_fold((), |(), ()| Some(())));
}

#[test]
fn test_try_fold_unit_none() {
    let v: VecDeque<()> = [(); 10].iter().cloned().collect_deque();
    let mut iter = v.into_iter();
    assert!(iter.try_fold((), |_, _| None).is_none());
    assert_eq!(iter.len(), 9);
}

#[test]
fn test_try_fold_rotated() {
    let mut v: VecDeque<_> = (0..12).collect_deque();
    for n in 0..10 {
        if n & 1 == 0 {
            v.rotate_left(n).unwrap();
        } else {
            v.rotate_right(n).unwrap();
        }
        assert_eq!(Ok::<_, ()>(66), v.iter().try_fold(0, |a, b| Ok(a + b)));
    }
}

#[test]
fn test_try_fold_moves_iter() {
    let v: VecDeque<_> = [10, 20, 30, 40, 100, 60, 70, 80, 90].iter().collect_deque();
    let mut iter = v.into_iter();
    assert_eq!(iter.try_fold(0_i8, |acc, &x| acc.checked_add(x)), None);
    assert_eq!(iter.next(), Some(&60));
}

#[test]
fn test_try_fold_exhaust_wrap() {
    let mut v = VecDeque::with_capacity_in(7, A).unwrap();
    v.push_back(1).unwrap();
    v.push_back(1).unwrap();
    v.push_back(1).unwrap();
    v.pop_front();
    v.pop_front();
    let mut iter = v.iter();
    let _ = iter.try_fold(0, |_, _| Some(1));
    assert!(iter.is_empty());
}

#[test]
fn test_try_fold_wraparound() {
    let mut v = VecDeque::with_capacity_in(8, A).unwrap();
    v.push_back(7).unwrap();
    v.push_back(8).unwrap();
    v.push_back(9).unwrap();
    v.push_front(2).unwrap();
    v.push_front(1).unwrap();
    let mut iter = v.iter();
    let _ = iter.find(|&&x| x == 2);
    assert_eq!(Some(&7), iter.next());
}

#[test]
fn test_try_rfold_rotated() {
    let mut v: VecDeque<_> = (0..12).collect_deque();
    for n in 0..10 {
        if n & 1 == 0 {
            v.rotate_left(n).unwrap();
        } else {
            v.rotate_right(n).unwrap();
        }
        assert_eq!(Ok::<_, ()>(66), v.iter().try_rfold(0, |a, b| Ok(a + b)));
    }
}

#[test]
fn test_try_rfold_moves_iter() {
    let v: VecDeque<_> = [10, 20, 30, 40, 100, 60, 70, 80, 90].iter().collect_deque();
    let mut iter = v.into_iter();
    assert_eq!(iter.try_rfold(0_i8, |acc, &x| acc.checked_add(x)), None);
    assert_eq!(iter.next_back(), Some(&70));
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn truncate_leak() {
    struct_with_counted_drop!(D(bool), DROPS => |this: &D| if this.0 { panic!("panic in `drop`"); } );

    let mut q = VecDeque::new_in(A);
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_front(D(true)).unwrap();
    q.push_front(D(false)).unwrap();
    q.push_front(D(false)).unwrap();

    catch_unwind(AssertUnwindSafe(|| q.truncate(1))).ok();

    assert_eq!(DROPS.get(), 7);
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn retain_back_leak() {
    struct_with_counted_drop!(D(bool), DROPS => |this: &D| if this.0 { panic!("panic in `drop`"); } );

    let mut q = VecDeque::new_in(A);
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_front(D(true)).unwrap();
    q.push_front(D(false)).unwrap();
    q.push_front(D(false)).unwrap();

    catch_unwind(AssertUnwindSafe(|| q.retain_back(1))).ok();

    assert_eq!(DROPS.get(), 7);
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn test_drain_leak() {
    struct_with_counted_drop!(D(u32, bool), DROPS => |this: &D| if this.1 { panic!("panic in `drop`"); } );

    let mut v = VecDeque::new_in(A);
    v.push_back(D(4, false)).unwrap();
    v.push_back(D(5, false)).unwrap();
    v.push_back(D(6, false)).unwrap();
    v.push_front(D(3, false)).unwrap();
    v.push_front(D(2, true)).unwrap();
    v.push_front(D(1, false)).unwrap();
    v.push_front(D(0, false)).unwrap();

    catch_unwind(AssertUnwindSafe(|| {
        v.drain(1..=4).unwrap();
    }))
    .ok();

    assert_eq!(DROPS.get(), 4);
    assert_eq!(v.len(), 3);
    drop(v);
    assert_eq!(DROPS.get(), 7);
}

#[test]
fn test_binary_search() {
    // Contiguous (front only) search:
    let deque: VecDeque<_> = vec![1, 2, 3, 5, 6].to_deque();
    assert!(deque.as_slices().1.is_empty());
    assert_eq!(deque.binary_search(&3), Ok(2));
    assert_eq!(deque.binary_search(&4), Err(3));

    // Split search (both front & back non-empty):
    let mut deque: VecDeque<_> = vec![5, 6].to_deque();
    deque.push_front(3).unwrap();
    deque.push_front(2).unwrap();
    deque.push_front(1).unwrap();
    deque.push_back(10).unwrap();
    assert!(!deque.as_slices().0.is_empty());
    assert!(!deque.as_slices().1.is_empty());
    assert_eq!(deque.binary_search(&0), Err(0));
    assert_eq!(deque.binary_search(&1), Ok(0));
    assert_eq!(deque.binary_search(&5), Ok(3));
    assert_eq!(deque.binary_search(&7), Err(5));
    assert_eq!(deque.binary_search(&20), Err(6));
}

#[test]
fn test_binary_search_by() {
    let deque: VecDeque<_> = vec![(1,), (2,), (3,), (5,), (6,)].to_deque();

    assert_eq!(deque.binary_search_by(|&(v,)| v.cmp(&3)), Ok(2));
    assert_eq!(deque.binary_search_by(|&(v,)| v.cmp(&4)), Err(3));
}

#[test]
fn test_binary_search_by_key() {
    let deque: VecDeque<_> = vec![(1,), (2,), (3,), (5,), (6,)].to_deque();

    assert_eq!(deque.binary_search_by_key(&3, |&(v,)| v), Ok(2));
    assert_eq!(deque.binary_search_by_key(&4, |&(v,)| v), Err(3));
}

#[test]
fn test_partition_point() {
    // Contiguous (front only) search:
    let deque: VecDeque<_> = vec![1, 2, 3, 5, 6].to_deque();
    assert!(deque.as_slices().1.is_empty());
    assert_eq!(deque.partition_point(|&v| v <= 3), 3);

    // Split search (both front & back non-empty):
    let mut deque: VecDeque<_> = vec![5, 6].to_deque();
    deque.push_front(3).unwrap();
    deque.push_front(2).unwrap();
    deque.push_front(1).unwrap();
    deque.push_back(10).unwrap();
    assert!(!deque.as_slices().0.is_empty());
    assert!(!deque.as_slices().1.is_empty());
    assert_eq!(deque.partition_point(|&v| v <= 5), 4);
}

#[test]
fn test_zero_sized_push() {
    const N: usize = 8;

    // Zero sized type
    struct Zst;

    // Test that for all possible sequences of push_front / push_back,
    // we end up with a deque of the correct size

    for len in 0..N {
        let mut tester = VecDeque::with_capacity_in(len, A).unwrap();
        assert_eq!(tester.len(), 0);
        assert!(tester.capacity() >= len);
        for case in 0..(1 << len) {
            assert_eq!(tester.len(), 0);
            for bit in 0..len {
                if case & (1 << bit) != 0 {
                    tester.push_front(Zst).unwrap();
                } else {
                    tester.push_back(Zst).unwrap();
                }
            }
            assert_eq!(tester.len(), len);
            assert_eq!(tester.iter().count(), len);
            tester.clear();
        }
    }
}

#[test]
fn test_from_zero_sized_vec() {
    let v = vec![(); 100];
    let queue = ToDeque::to_deque(v);
    assert_eq!(queue.len(), 100);
}

#[test]
fn test_resize_keeps_reserved_space_from_item() {
    let v = Vec::<i32>::with_capacity(1234);
    let mut d = VecDeque::new_in(A);
    d.resize(1, v).unwrap();
    assert_eq!(d.get(0).unwrap().capacity(), 1234);
}

#[test]
fn test_collect_from_into_iter_keeps_allocation() {
    // The `Vec`-sourced path cannot preserve the allocation on stable (there is
    // no `FromIterator` specialization), so only contents are checked there.
    let mut v = FVec::<i32>::with_capacity_in(13, A).unwrap();
    v.extend(0..7).unwrap();
    let mut it = v.into_iter();
    assert_eq!(it.next(), Some(0));
    assert_eq!(it.next(), Some(1));
    let collected = VecDeque::from_iter_in(it, A).unwrap();
    assert_eq!(
        collected.iter().copied().collect::<Vec<_>>(),
        [2, 3, 4, 5, 6]
    );

    // The `VecDeque::IntoIter` path recovers the original deque in O(1).
    let mut v = VecDeque::with_capacity_in(13, A).unwrap();
    v.extend(0..7).unwrap();
    let buf = v.as_slices().0.as_ptr();
    let last = v.get(v.len() - 1).unwrap() as *const i32;
    let mut it = v.into_iter();
    assert_eq!(it.next(), Some(0));
    assert_eq!(it.next(), Some(1));
    check(buf, last, it.into_vecdeque());

    fn check(buf: *const i32, last: *const i32, mut v: VecDeque<i32>) {
        assert_eq!(v.capacity(), 13);
        assert_eq!(v.as_slices().0.as_ptr(), buf.wrapping_add(2));
        assert_eq!(v.get(v.len() - 1).unwrap() as *const _, last);

        assert_eq!(v.as_slices(), ([2, 3, 4, 5, 6].as_slice(), [].as_slice()));
        v.push_front(7).unwrap();
        assert_eq!(
            v.as_slices(),
            ([7, 2, 3, 4, 5, 6].as_slice(), [].as_slice())
        );
        v.push_front(8).unwrap();
        assert_eq!(
            v.as_slices(),
            ([8, 7, 2, 3, 4, 5, 6].as_slice(), [].as_slice())
        );

        // Now that we've added things in place of the two that we removed from
        // the front of the iterator, we're back to matching the buffer pointer.
        assert_eq!(v.as_slices().0.as_ptr(), buf);
        assert_eq!(v.get(v.len() - 1).unwrap() as *const _, last);

        v.push_front(9).unwrap();
        assert_eq!(
            v.as_slices(),
            ([9].as_slice(), [8, 7, 2, 3, 4, 5, 6].as_slice())
        );
        assert_eq!(v.capacity(), 13);
    }
}

#[test]
fn test_retain_back() {
    let mut v = VecDeque::with_capacity_in(13, A).unwrap();
    v.extend(0..7).unwrap();
    assert_eq!(
        v.as_slices(),
        ([0, 1, 2, 3, 4, 5, 6].as_slice(), [].as_slice())
    );
    v.retain_back(10);
    assert_eq!(v.len(), 7);
    assert_eq!(
        v.as_slices(),
        ([0, 1, 2, 3, 4, 5, 6].as_slice(), [].as_slice())
    );
    v.retain_back(7);
    assert_eq!(v.len(), 7);
    assert_eq!(
        v.as_slices(),
        ([0, 1, 2, 3, 4, 5, 6].as_slice(), [].as_slice())
    );
    v.retain_back(3);
    assert_eq!(v.as_slices(), ([4, 5, 6].as_slice(), [].as_slice()));
    assert_eq!(v.len(), 3);
    v.retain_back(0);
    assert_eq!(v.as_slices(), ([].as_slice(), [].as_slice()));
    assert_eq!(v.len(), 0);

    v.clear();
    v.extend(0..7).unwrap();
    assert_eq!(
        v.as_slices(),
        ([0, 1, 2, 3, 4, 5, 6].as_slice(), [].as_slice())
    );
    v.push_front(9).unwrap();
    v.push_front(8).unwrap();
    v.push_front(7).unwrap();
    assert_eq!(
        v.as_slices(),
        ([7, 8, 9].as_slice(), [0, 1, 2, 3, 4, 5, 6].as_slice())
    );
    v.retain_back(12);
    assert_eq!(
        v.as_slices(),
        ([7, 8, 9].as_slice(), [0, 1, 2, 3, 4, 5, 6].as_slice())
    );
    v.retain_back(10);
    assert_eq!(
        v.as_slices(),
        ([7, 8, 9].as_slice(), [0, 1, 2, 3, 4, 5, 6].as_slice())
    );
    v.retain_back(8);
    assert_eq!(
        v.as_slices(),
        ([9].as_slice(), [0, 1, 2, 3, 4, 5, 6].as_slice())
    );
    v.retain_back(5);
    assert_eq!(v.as_slices(), ([2, 3, 4, 5, 6].as_slice(), [].as_slice()));
}

#[test]
fn test_extend_from_within() {
    let mut v = VecDeque::with_capacity_in(8, A).unwrap();
    v.extend(0..6).unwrap();
    v.retain_back(4);
    assert_eq!(v, [2, 3, 4, 5]);
    v.extend_from_within(1..4).unwrap();
    assert_eq!(v, [2, 3, 4, 5, 3, 4, 5]);
    // check it really wrapped
    assert_eq!(
        v.as_slices(),
        ([2, 3, 4, 5, 3, 4].as_slice(), [5].as_slice())
    );
    v.extend_from_within(1..=2).unwrap();
    assert_eq!(v, [2, 3, 4, 5, 3, 4, 5, 3, 4]);
    v.extend_from_within(..3).unwrap();
    assert_eq!(v, [2, 3, 4, 5, 3, 4, 5, 3, 4, 2, 3, 4]);
}

/// Struct that allows tracking clone and drop calls and can be set to panic on calling clone.
struct CloneTracker<'a> {
    id: usize,
    // Counters can be set to None if not needed.
    clone: Option<&'a Cell<u32>>,
    drop: Option<&'a Cell<u32>>,
    panic: bool,
}

impl<'a> CloneTracker<'a> {
    pub const DUMMY: Self = Self {
        id: 999,
        clone: None,
        drop: None,
        panic: false,
    };
}

impl<'a> Clone for CloneTracker<'a> {
    fn clone(&self) -> Self {
        if self.panic {
            panic!();
        }

        if let Some(clone_count) = self.clone {
            clone_count.update(|c| c + 1);
        }

        Self {
            id: self.id,
            clone: self.clone,
            drop: self.drop,
            panic: false,
        }
    }
}

impl<'a> Drop for CloneTracker<'a> {
    fn drop(&mut self) {
        if let Some(drop_count) = self.drop {
            drop_count.update(|c| c + 1);
        }
    }
}

#[test]
fn test_extend_from_within_clone() {
    let clone_counts = [const { Cell::new(0) }; 4];
    let mut v = VecDeque::with_capacity_in(10, A).unwrap();
    // insert 2 dummy elements to have the buffer wrap later
    v.extend([CloneTracker::DUMMY; 2]).unwrap();
    v.extend(
        clone_counts
            .iter()
            .enumerate()
            .map(|(id, clone_count)| CloneTracker {
                id,
                clone: Some(clone_count),
                drop: None,
                panic: false,
            }),
    )
    .unwrap();
    // remove the dummy elements
    v.retain_back(4);
    assert_eq!(v.iter().map(|tr| tr.id).collect::<Vec<_>>(), [0, 1, 2, 3]);

    v.extend_from_within(2..).unwrap();
    assert_eq!(
        v.iter().map(|tr| tr.id).collect::<Vec<_>>(),
        [0, 1, 2, 3, 2, 3]
    );
    // elements at index 2 and 3 should have been cloned once
    assert_eq!(clone_counts.each_ref().map(Cell::get), [0, 0, 1, 1]);
    // it is important that the deque wraps because of this operation, we want to test if wrapping is handled correctly
    v.extend_from_within(1..5).unwrap();
    // total length is 10, 8 in the first part and 2 in the second part
    assert_eq!(v.as_slices().0.len(), 8);
    assert_eq!(
        v.iter().map(|tr| tr.id).collect::<Vec<_>>(),
        [0, 1, 2, 3, 2, 3, 1, 2, 3, 2]
    );
    // the new elements are from indices 1, 2, 3 and 2, those elements should have their clone count
    // incremented (clone count at index 2 gets incremented twice so ends up at 3)
    assert_eq!(clone_counts.each_ref().map(Cell::get), [0, 1, 3, 2]);
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn test_extend_from_within_clone_panic() {
    let clone_counts = [const { Cell::new(0) }; 4];
    let drop_count = Cell::new(0);
    let mut v = VecDeque::with_capacity_in(8, A).unwrap();
    // insert 2 dummy elements to have the buffer wrap later
    v.extend([CloneTracker::DUMMY; 2]).unwrap();
    v.extend(
        clone_counts
            .iter()
            .enumerate()
            .map(|(id, clone_count)| CloneTracker {
                id,
                clone: Some(clone_count),
                drop: Some(&drop_count),
                panic: false,
            }),
    )
    .unwrap();
    // remove the dummy elements
    v.retain_back(4);
    assert_eq!(v.iter().map(|tr| tr.id).collect::<Vec<_>>(), [0, 1, 2, 3]);

    // panic after wrapping
    v.get_mut(2).unwrap().panic = true;
    catch_unwind(AssertUnwindSafe(|| {
        v.extend_from_within(..).unwrap();
    }))
    .unwrap_err();
    v.get_mut(2).unwrap().panic = false;
    assert_eq!(
        v.iter().map(|tr| tr.id).collect::<Vec<_>>(),
        [0, 1, 2, 3, 0, 1]
    );
    // the first 2 elements were cloned
    assert_eq!(clone_counts.each_ref().map(Cell::get), [1, 1, 0, 0]);
    // nothing should have been dropped
    assert_eq!(drop_count.get(), 0);

    v.retain_back(2);
    assert_eq!(drop_count.get(), 4);
    assert_eq!(v.iter().map(|tr| tr.id).collect::<Vec<_>>(), [0, 1]);

    // panic before wrapping
    v.get_mut(1).unwrap().panic = true;
    catch_unwind(AssertUnwindSafe(|| {
        v.extend_from_within(..).unwrap();
    }))
    .unwrap_err();
    v.get_mut(1).unwrap().panic = false;
    assert_eq!(v.iter().map(|tr| tr.id).collect::<Vec<_>>(), [0, 1, 0]);
    // only the first element was cloned
    assert_eq!(clone_counts.each_ref().map(Cell::get), [2, 1, 0, 0]);
    // nothing more should have been dropped
    assert_eq!(drop_count.get(), 4);
}

#[test]
fn test_prepend_from_within() {
    let mut v = VecDeque::with_capacity_in(8, A).unwrap();
    v.extend(0..6).unwrap();
    v.retain_back(4);
    v.prepend_from_within(..=0).unwrap();
    assert_eq!(v.as_slices(), ([2, 2, 3, 4, 5].as_slice(), [].as_slice()));
    v.prepend_from_within(2..).unwrap();
    assert_eq!(
        v.as_slices(),
        ([3, 4].as_slice(), [5, 2, 2, 3, 4, 5].as_slice())
    );
    v.prepend_from_within(..).unwrap();
    assert_eq!(v, [[3, 4, 5, 2, 2, 3, 4, 5]; 2].as_flattened());
}

#[test]
fn test_prepend_from_within_clone() {
    let clone_counts = [const { Cell::new(0) }; 4];
    // insert 2 dummy elements to have the buffer wrap later
    let mut v = VecDeque::with_capacity_in(10, A).unwrap();
    v.extend([CloneTracker::DUMMY; 2]).unwrap();
    v.extend(
        clone_counts
            .iter()
            .enumerate()
            .map(|(id, clone_count)| CloneTracker {
                id,
                clone: Some(clone_count),
                drop: None,
                panic: false,
            }),
    )
    .unwrap();
    // remove the dummy elements
    v.retain_back(4);
    assert_eq!(v.iter().map(|tr| tr.id).collect::<Vec<_>>(), [0, 1, 2, 3]);

    v.prepend_from_within(..2).unwrap();
    assert_eq!(
        v.iter().map(|tr| tr.id).collect::<Vec<_>>(),
        [0, 1, 0, 1, 2, 3]
    );
    v.prepend_from_within(1..5).unwrap();
    assert_eq!(
        v.iter().map(|tr| tr.id).collect::<Vec<_>>(),
        [1, 0, 1, 2, 0, 1, 0, 1, 2, 3]
    );
    // count the number of each element and subtract one (clone should have been called n-1 times if we have n elements)
    // example: 0 appears 3 times so should have been cloned twice, 1 appears 4 times so cloned 3 times, etc
    assert_eq!(clone_counts.each_ref().map(Cell::get), [2, 3, 1, 0]);
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn test_prepend_from_within_clone_panic() {
    let clone_counts = [const { Cell::new(0) }; 4];
    let drop_count = Cell::new(0);
    let mut v = VecDeque::with_capacity_in(8, A).unwrap();
    // insert 2 dummy elements to have the buffer wrap later
    v.extend([CloneTracker::DUMMY; 2]).unwrap();
    v.extend(
        clone_counts
            .iter()
            .enumerate()
            .map(|(id, clone_count)| CloneTracker {
                id,
                clone: Some(clone_count),
                drop: Some(&drop_count),
                panic: false,
            }),
    )
    .unwrap();
    // remove the dummy elements
    v.retain_back(4);
    assert_eq!(v.iter().map(|tr| tr.id).collect::<Vec<_>>(), [0, 1, 2, 3]);

    // panic after wrapping
    v.get_mut(1).unwrap().panic = true;
    catch_unwind(AssertUnwindSafe(|| {
        v.prepend_from_within(..).unwrap();
    }))
    .unwrap_err();
    v.get_mut(1).unwrap().panic = false;
    assert_eq!(
        v.iter().map(|tr| tr.id).collect::<Vec<_>>(),
        [2, 3, 0, 1, 2, 3]
    );
    // the last 2 elements were cloned
    assert_eq!(clone_counts.each_ref().map(Cell::get), [0, 0, 1, 1]);
    // nothing should have been dropped
    assert_eq!(drop_count.get(), 0);

    v.retain_back(2);
    assert_eq!(drop_count.get(), 4);
    assert_eq!(v.iter().map(|tr| tr.id).collect::<Vec<_>>(), [2, 3]);

    // panic before wrapping
    v.get_mut(0).unwrap().panic = true;
    catch_unwind(AssertUnwindSafe(|| {
        v.prepend_from_within(..).unwrap();
    }))
    .unwrap_err();
    v.get_mut(0).unwrap().panic = false;
    assert_eq!(v.iter().map(|tr| tr.id).collect::<Vec<_>>(), [3, 2, 3]);
    // only the first element was cloned
    assert_eq!(clone_counts.each_ref().map(Cell::get), [0, 0, 1, 2]);
    // nothing more should have been dropped
    assert_eq!(drop_count.get(), 4);
}

#[test]
fn test_extend_and_prepend_from_within() {
    let mut v = ('0'..='9').map(String::from).collect_deque();
    v.retain_back(5);
    v.extend_from_within(4..).unwrap();
    v.prepend_from_within(..2).unwrap();
    assert_eq!(v.iter().map(|s| &**s).collect::<String>(), "56567899");
    v.clear();
    v.extend(['1', '2', '3'].map(String::from)).unwrap();
    v.prepend_from_within(..).unwrap();
    v.extend_from_within(..).unwrap();
    assert_eq!(v.iter().map(|s| &**s).collect::<String>(), "123123123123");
}

#[test]
fn test_extend_front() {
    let mut v = VecDeque::new_in(A);
    v.extend_front(0..3).unwrap();
    assert_eq!(v, [2, 1, 0]);
    v.extend_front(3..6).unwrap();
    assert_eq!(v, [5, 4, 3, 2, 1, 0]);
    v.prepend([1; 4]).unwrap();
    assert_eq!(v, [1, 1, 1, 1, 5, 4, 3, 2, 1, 0]);

    let mut v = VecDeque::with_capacity_in(8, A).unwrap();
    let cap = v.capacity();
    v.extend(0..4).unwrap();
    v.retain_back(2);
    v.extend_front(4..8).unwrap();
    assert_eq!(v.as_slices(), ([7, 6].as_slice(), [5, 4, 2, 3].as_slice()));
    assert_eq!(v.capacity(), cap);

    let mut v = VecDeque::new_in(A);
    v.extend_front([]).unwrap();
    v.extend_front(None).unwrap();
    v.extend_front(vec![]).unwrap();
    v.prepend([]).unwrap();
    v.prepend(None).unwrap();
    v.prepend(vec![]).unwrap();
    assert_eq!(v.capacity(), 0);
    v.extend_front(Some(123)).unwrap();
    assert_eq!(v, [123]);
}

#[test]
fn test_extend_front_specialization_vec_into_iter() {
    // trigger 4 code paths: all combinations of prepend and extend_front, wrap and no wrap
    let mut v = VecDeque::with_capacity_in(4, A).unwrap();
    v.prepend(vec![1, 2, 3]).unwrap();
    assert_eq!(v, [1, 2, 3]);
    v.pop_back();
    // this should wrap around the physical buffer
    v.prepend(vec![-1, 0]).unwrap();
    // check it really wrapped
    assert_eq!(v.as_slices(), ([-1].as_slice(), [0, 1, 2].as_slice()));

    let mut v = VecDeque::with_capacity_in(4, A).unwrap();
    v.extend_front(vec![1, 2, 3]).unwrap();
    assert_eq!(v, [3, 2, 1]);
    v.pop_back();
    // this should wrap around the physical buffer
    v.extend_front(vec![4, 5]).unwrap();
    // check it really wrapped
    assert_eq!(v.as_slices(), ([5].as_slice(), [4, 3, 2].as_slice()));
}

#[test]
fn test_extend_front_specialization_copy_slice() {
    // trigger 4 code paths: all combinations of prepend and extend_front, wrap and no wrap
    let mut v = VecDeque::with_capacity_in(4, A).unwrap();
    v.prepend([1, 2, 3].as_slice().iter().copied()).unwrap();
    assert_eq!(v, [1, 2, 3]);
    v.pop_back();
    // this should wrap around the physical buffer
    v.prepend([-1, 0].as_slice().iter().copied()).unwrap();
    // check it really wrapped
    assert_eq!(v.as_slices(), ([-1].as_slice(), [0, 1, 2].as_slice()));

    let mut v = VecDeque::with_capacity_in(4, A).unwrap();
    v.extend_front([1, 2, 3].as_slice().iter().copied())
        .unwrap();
    assert_eq!(v, [3, 2, 1]);
    v.pop_back();
    // this should wrap around the physical buffer
    v.extend_front([4, 5].as_slice().iter().copied()).unwrap();
    // check it really wrapped
    assert_eq!(v.as_slices(), ([5].as_slice(), [4, 3, 2].as_slice()));
}

#[test]
fn test_extend_front_specialization_deque_drain() {
    // trigger 8 code paths: all combinations of prepend and extend_front, wrap and no wrap (src deque), wrap and no wrap (dst deque)

    /// Get deque containing `[1, 2, 3, 4]`, possibly wrapping in the middle (between the 2 and 3).
    fn test_deque(wrap: bool) -> VecDeque<i32> {
        if wrap {
            let mut v = VecDeque::with_capacity_in(4, A).unwrap();
            v.extend([3, 4]).unwrap();
            v.prepend([1, 2]).unwrap();
            assert_eq!(v.as_slices(), ([1, 2].as_slice(), [3, 4].as_slice()));
            v
        } else {
            ToDeque::to_deque([1, 2, 3, 4])
        }
    }

    // prepend, v2.head == 0

    let mut v1 = VecDeque::with_capacity_in(7, A).unwrap();

    let mut v2 = test_deque(false);
    v1.prepend(v2.drain(..).unwrap()).unwrap();
    // drain removes all elements but keeps the buffer
    assert_eq!(v2, []);
    assert!(v2.capacity() >= 4);

    assert_eq!(v1, [1, 2, 3, 4]);
    v1.pop_back();

    let mut v2 = test_deque(false);
    // this should wrap around the physical buffer
    v1.prepend(v2.drain(..).unwrap()).unwrap();
    // drain removes all elements but keeps the buffer
    assert_eq!(v2, []);
    assert!(v2.capacity() >= 4);

    // check it really wrapped
    assert_eq!(
        v1.as_slices(),
        ([1].as_slice(), [2, 3, 4, 1, 2, 3].as_slice())
    );

    // extend_front, v2.head == 0

    let mut v1 = VecDeque::with_capacity_in(7, A).unwrap();

    let mut v2 = test_deque(false);
    v1.extend_front(v2.drain(..).unwrap()).unwrap();
    // drain removes all elements but keeps the buffer
    assert_eq!(v2, []);
    assert!(v2.capacity() >= 4);

    assert_eq!(v1, [4, 3, 2, 1]);
    v1.pop_back();

    let mut v2 = test_deque(false);
    // this should wrap around the physical buffer
    v1.extend_front(v2.drain(..).unwrap()).unwrap();
    // drain removes all elements but keeps the buffer
    assert_eq!(v2, []);
    assert!(v2.capacity() >= 4);

    // check it really wrapped
    assert_eq!(
        v1.as_slices(),
        ([4].as_slice(), [3, 2, 1, 4, 3, 2].as_slice())
    );

    // prepend, v2.head != 0

    let mut v1 = VecDeque::with_capacity_in(7, A).unwrap();

    let mut v2 = test_deque(true);
    v1.prepend(v2.drain(..).unwrap()).unwrap();
    // drain removes all elements but keeps the buffer
    assert_eq!(v2, []);
    assert!(v2.capacity() >= 4);

    assert_eq!(v1, [1, 2, 3, 4]);
    v1.pop_back();

    let mut v2 = test_deque(true);
    // this should wrap around the physical buffer
    v1.prepend(v2.drain(..).unwrap()).unwrap();
    // drain removes all elements but keeps the buffer
    assert_eq!(v2, []);
    assert!(v2.capacity() >= 4);

    // check it really wrapped
    assert_eq!(
        v1.as_slices(),
        ([1].as_slice(), [2, 3, 4, 1, 2, 3].as_slice())
    );

    // extend_front, v2.head != 0

    let mut v1 = VecDeque::with_capacity_in(7, A).unwrap();

    let mut v2 = test_deque(true);
    v1.extend_front(v2.drain(..).unwrap()).unwrap();
    // drain removes all elements but keeps the buffer
    assert_eq!(v2, []);
    assert!(v2.capacity() >= 4);

    assert_eq!(v1, [4, 3, 2, 1]);
    v1.pop_back();

    let mut v2 = test_deque(true);
    // this should wrap around the physical buffer
    v1.extend_front(v2.drain(..).unwrap()).unwrap();
    // drain removes all elements but keeps the buffer
    assert_eq!(v2, []);
    assert!(v2.capacity() >= 4);

    // check it really wrapped
    assert_eq!(
        v1.as_slices(),
        ([4].as_slice(), [3, 2, 1, 4, 3, 2].as_slice())
    );
}

#[test]
fn test_splice() {
    let mut v = ToDeque::to_deque(vec![1, 2, 3, 4, 5]);
    let a = [10, 11, 12];
    v.splice(2..4, a).unwrap();
    assert_eq!(v, &[1, 2, 10, 11, 12, 5]);
    v.splice(1..3, Some(20)).unwrap();
    assert_eq!(v, &[1, 20, 11, 12, 5]);
}

#[test]
fn test_splice_inclusive_range() {
    let mut v = ToDeque::to_deque(vec![1, 2, 3, 4, 5]);
    let a = [10, 11, 12];
    let t1: Vec<_> = v.splice(2..=3, a).unwrap().collect();
    assert_eq!(v, &[1, 2, 10, 11, 12, 5]);
    assert_eq!(t1, &[3, 4]);
    let t2: Vec<_> = v.splice(1..=2, Some(20)).unwrap().collect();
    assert_eq!(v, &[1, 20, 11, 12, 5]);
    assert_eq!(t2, &[2, 10]);
}

#[test]
fn test_splice_inclusive_range2() {
    let mut v = ToDeque::to_deque(vec![1, 2, 10, 11, 12, 5]);
    let t2: Vec<_> = v.splice(1..=2, Some(20)).unwrap().collect();
    assert_eq!(v, &[1, 20, 11, 12, 5]);
    assert_eq!(t2, &[2, 10]);
}

#[test]
fn test_splice_out_of_bounds() {
    let mut v = ToDeque::to_deque(vec![1, 2, 3, 4, 5]);
    let a = [10, 11, 12];
    assert!(matches!(
        v.splice(5..6, a),
        Err(DequeError::Range(RangeError::EndOutOfBounds))
    ));
    assert_eq!(v, &[1, 2, 3, 4, 5]);
}

#[test]
fn test_splice_inclusive_out_of_bounds() {
    let mut v = ToDeque::to_deque(vec![1, 2, 3, 4, 5]);
    let a = [10, 11, 12];
    assert!(matches!(
        v.splice(5..=5, a),
        Err(DequeError::Range(RangeError::EndOutOfBounds))
    ));
    assert_eq!(v, &[1, 2, 3, 4, 5]);
}

#[test]
fn test_splice_items_zero_sized() {
    let mut vec = ToDeque::to_deque(vec![(), (), ()]);
    let vec2 = ToDeque::to_deque(vec![]);
    let t: Vec<_> = vec.splice(1..2, vec2.iter().cloned()).unwrap().collect();
    assert_eq!(vec, &[(), ()]);
    assert_eq!(t, &[()]);
}

#[test]
fn test_splice_unbounded() {
    let mut vec = ToDeque::to_deque(vec![1, 2, 3, 4, 5]);
    let t: Vec<_> = vec.splice(.., None).unwrap().collect();
    assert_eq!(vec, &[]);
    assert_eq!(t, &[1, 2, 3, 4, 5]);
}

#[test]
fn test_splice_forget() {
    let mut v = ToDeque::to_deque(vec![1, 2, 3, 4, 5]);
    let a = [10, 11, 12];
    std::mem::forget(v.splice(2..4, a).unwrap());
    assert_eq!(v, &[1, 2]);
}

#[test]
fn test_splice_wrapping() {
    let mut vec = VecDeque::with_capacity_in(10, A).unwrap();
    vec.push_front(7u8).unwrap();
    vec.push_back(9).unwrap();

    vec.splice(1..1, [8]).unwrap();

    assert_eq!(vec.into_vec(), [7, 8, 9]);
}

#[test]
fn test_splice_wrapping_and_resize() {
    let mut vec = VecDeque::new_in(A);

    for i in [1; 6] {
        vec.push_front(i).unwrap();
    }

    vec.splice(1..1, [2, 3, 4]).unwrap();

    assert_eq!(vec.into_vec(), [1, 2, 3, 4, 1, 1, 1, 1, 1])
}

#[test]
fn truncate_to_range_basic() {
    // no-op
    let mut v: VecDeque<_> = (0..6).collect_deque();
    v.truncate_to_range(..).unwrap();
    assert_eq!(v, [0, 1, 2, 3, 4, 5]);

    // clear
    let mut v: VecDeque<_> = (0..6).collect_deque();
    v.truncate_to_range(3..3).unwrap();
    assert_eq!(v, [] as [i32; 0]);

    // truncate
    let mut v: VecDeque<_> = (0..6).collect_deque();
    v.truncate_to_range(..3).unwrap();
    assert_eq!(v, [0, 1, 2]);

    // truncate front
    let mut v: VecDeque<_> = (0..6).collect_deque();
    v.truncate_to_range(2..).unwrap();
    assert_eq!(v, [2, 3, 4, 5]);

    let mut v: VecDeque<_> = (0..6).collect_deque();
    v.truncate_to_range(2..5).unwrap();
    assert_eq!(v, [2, 3, 4]);

    let mut v: VecDeque<_> = (0..6).collect_deque();
    v.truncate_to_range(3..=5).unwrap();
    assert_eq!(v, [3, 4, 5]);

    let mut v: VecDeque<_> = (0..6).collect_deque();
    v.truncate_to_range(..=3).unwrap();
    assert_eq!(v, [0, 1, 2, 3]);
}

fn make_wrapped() -> VecDeque<i32> {
    let mut v = VecDeque::new_in(A);
    v.extend(0..5).unwrap();
    v.push_front(-1).unwrap();
    v.push_front(-2).unwrap();
    v.push_front(-3).unwrap();
    assert_eq!(
        v.as_slices(),
        ([-3, -2, -1].as_slice(), [0, 1, 2, 3, 4].as_slice())
    );
    v
}

#[test]
fn truncate_to_range_kept_in_front() {
    let mut v = make_wrapped();
    v.truncate_to_range(1..3).unwrap();
    assert_eq!(v, [-2, -1]);
}

#[test]
fn truncate_to_range_kept_in_back() {
    let mut v = make_wrapped();
    v.truncate_to_range(4..7).unwrap();
    assert_eq!(v, [1, 2, 3]);
}

#[test]
fn truncate_to_range_kept_straddles() {
    let mut v = make_wrapped();
    v.truncate_to_range(1..6).unwrap();
    assert_eq!(v, [-2, -1, 0, 1, 2]);
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn truncate_to_range_leak() {
    struct_with_counted_drop!(D(bool), DROPS => |this: &D| if this.0 { panic!("panic in `drop`"); } );

    let mut q = VecDeque::new_in(A);
    q.push_back(D(true)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_back(D(false)).unwrap();
    q.push_front(D(false)).unwrap();
    q.push_front(D(false)).unwrap();
    q.push_front(D(false)).unwrap();

    catch_unwind(AssertUnwindSafe(|| q.truncate_to_range(4..7).unwrap())).ok();

    assert_eq!(DROPS.get(), 5);
}

#[test]
fn truncate_to_range_calls_drop() {
    static DROPPED: AtomicUsize = AtomicUsize::new(0);

    #[derive(Debug)]
    struct Foo(u8);

    impl Drop for Foo {
        fn drop(&mut self) {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }

    let mut deque: VecDeque<_> = (0..12).map(Foo).collect_deque();
    deque.truncate_to_range(1..5).unwrap();
    assert!(deque.iter().map(|x| x.0).eq([1, 2, 3, 4]));
    assert_eq!(8, DROPPED.load(Ordering::Relaxed));
}

#[test]
fn truncate_to_range_start_greater_than_end() {
    let mut v: VecDeque<_> = (0..6).collect_deque();
    #[allow(clippy::reversed_empty_ranges)]
    let result = v.truncate_to_range(4..2);
    assert_eq!(result, Err(RangeError::StartGreaterThanEnd));
    assert_eq!(v, [0, 1, 2, 3, 4, 5]);
}

#[test]
fn truncate_to_range_end_past_len() {
    let mut v: VecDeque<_> = (0..6).collect_deque();
    assert_eq!(v.truncate_to_range(2..7), Err(RangeError::EndOutOfBounds));
    assert_eq!(v, [0, 1, 2, 3, 4, 5]);
}

#[test]
fn truncate_to_range_start_past_len() {
    let mut v: VecDeque<_> = (0..6).collect_deque();
    assert_eq!(v.truncate_to_range(7..8), Err(RangeError::EndOutOfBounds));
    assert_eq!(v, [0, 1, 2, 3, 4, 5]);
}

#[test]
fn truncate_to_range_inclusive_end_overflow() {
    let mut v: VecDeque<_> = (0..6).collect_deque();
    assert_eq!(
        v.truncate_to_range(0..=usize::MAX),
        Err(RangeError::Overflow)
    );
    assert_eq!(v, [0, 1, 2, 3, 4, 5]);
}

#[test]
fn test_swap_front_back_remove() {
    fn test(back: bool) {
        // This test checks that every single combination of tail position and length is tested.
        // Capacity 15 should be large enough to cover every case.
        let mut tester = VecDeque::with_capacity_in(15, A).unwrap();
        let usable_cap = tester.capacity();
        let final_len = usable_cap / 2;

        for len in 0..final_len {
            let expected: VecDeque<_> = if back {
                (0..len).collect_deque()
            } else {
                (0..len).rev().collect_deque()
            };
            for head_pos in 0..usable_cap {
                tester.clear();
                tester.__set_head_for_test(head_pos).unwrap();
                if back {
                    for i in 0..len * 2 {
                        tester.push_front(i).unwrap();
                    }
                    for i in 0..len {
                        assert_eq!(tester.swap_remove_back(i), Some(len * 2 - 1 - i));
                    }
                } else {
                    for i in 0..len * 2 {
                        tester.push_back(i).unwrap();
                    }
                    for i in 0..len {
                        let idx = tester.len() - 1 - i;
                        assert_eq!(tester.swap_remove_front(idx), Some(len * 2 - 1 - i));
                    }
                }
                assert!(tester.__head_for_test() <= tester.capacity());
                assert!(tester.len() <= tester.capacity());
                assert_eq!(tester, expected);
            }
        }
    }
    test(true);
    test(false);
}

#[test]
fn test_insert() {
    // This test checks that every single combination of tail position, length, and
    // insertion position is tested. Capacity 15 should be large enough to cover every case.

    let mut tester = VecDeque::with_capacity_in(15, A).unwrap();
    // can't guarantee we got 15, so have to get what we got.
    // 15 would be great, but we will definitely get 2^k - 1, for k >= 4, or else
    // this test isn't covering what it wants to
    let cap = tester.capacity();

    // len is the length *after* insertion
    let minlen = if cfg!(miri) { cap - 1 } else { 1 }; // Miri is too slow
    for len in minlen..cap {
        // 0, 1, 2, .., len - 1
        let expected = (0..).take(len).collect_deque();
        for head_pos in 0..cap {
            for to_insert in 0..len {
                tester.clear();
                tester.__set_head_for_test(head_pos).unwrap();
                for i in 0..len {
                    if i != to_insert {
                        tester.push_back(i).unwrap();
                    }
                }
                tester.insert(to_insert, to_insert).unwrap();
                assert!(tester.__head_for_test() <= tester.capacity());
                assert!(tester.len() <= tester.capacity());
                assert_eq!(tester, expected);
            }
        }
    }
}

#[test]
fn test_get_inline() {
    let mut tester = VecDeque::new_in(A);
    tester.push_back(1).unwrap();
    tester.push_back(2).unwrap();
    tester.push_back(3).unwrap();

    assert_eq!(tester.len(), 3);

    assert_eq!(tester.get(1), Some(&2));
    assert_eq!(tester.get(2), Some(&3));
    assert_eq!(tester.get(0), Some(&1));
    assert_eq!(tester.get(3), None);

    tester.remove(0);

    assert_eq!(tester.len(), 2);
    assert_eq!(tester.get(0), Some(&2));
    assert_eq!(tester.get(1), Some(&3));
    assert_eq!(tester.get(2), None);
}

#[test]
fn test_get_mut_inline() {
    let mut tester = VecDeque::new_in(A);
    tester.push_back(1).unwrap();
    tester.push_back(2).unwrap();
    tester.push_back(3).unwrap();

    assert_eq!(tester.len(), 3);

    if let Some(elem) = tester.get_mut(0) {
        assert_eq!(*elem, 1);
        *elem = 10;
    }

    if let Some(elem) = tester.get_mut(2) {
        assert_eq!(*elem, 3);
        *elem = 30;
    }

    assert_eq!(tester.get(0), Some(&10));
    assert_eq!(tester.get(2), Some(&30));
    assert_eq!(tester.get_mut(3), None);

    tester.remove(2);

    assert_eq!(tester.len(), 2);
    assert_eq!(tester.get(0), Some(&10));
    assert_eq!(tester.get(1), Some(&2));
    assert_eq!(tester.get(2), None);
}

#[test]
fn test_swap_inline() {
    let mut tester = VecDeque::new_in(A);
    tester.push_back(1).unwrap();
    tester.push_back(2).unwrap();
    tester.push_back(3).unwrap();

    assert_eq!(tester, [1, 2, 3]);

    tester.swap(0, 0).unwrap();
    assert_eq!(tester, [1, 2, 3]);
    tester.swap(0, 1).unwrap();
    assert_eq!(tester, [2, 1, 3]);
    tester.swap(2, 1).unwrap();
    assert_eq!(tester, [2, 3, 1]);
    tester.swap(1, 2).unwrap();
    assert_eq!(tester, [2, 1, 3]);
    tester.swap(0, 2).unwrap();
    assert_eq!(tester, [3, 1, 2]);
    tester.swap(2, 2).unwrap();
    assert_eq!(tester, [3, 1, 2]);
}

#[test]
fn test_swap_panic() {
    let mut tester = VecDeque::new_in(A);
    tester.push_back(1).unwrap();
    tester.push_back(2).unwrap();
    tester.push_back(3).unwrap();
    assert_eq!(tester.swap(2, 3), Err(IndexError::OutOfBounds));
    assert_eq!(tester.swap(3, 2), Err(IndexError::OutOfBounds));
    assert_eq!(tester, [1, 2, 3]);
}

#[test]
fn test_reserve_exact_basic_inline() {
    let mut tester: VecDeque<i32> = VecDeque::with_capacity_in(1, A).unwrap();
    assert_eq!(tester.capacity(), 1);
    tester.reserve_exact(50).unwrap();
    assert_eq!(tester.capacity(), 50);
    tester.reserve_exact(40).unwrap();
    // reserving won't shrink the buffer
    assert_eq!(tester.capacity(), 50);
    tester.reserve_exact(200).unwrap();
    assert_eq!(tester.capacity(), 200);
}

#[test]
fn test_reserve_exact_panic() {
    let mut tester: VecDeque<i32> = VecDeque::new_in(A);
    assert_eq!(
        tester.reserve_exact(usize::MAX),
        Err(ReserveError::CapacityOverflow)
    );
}

#[test]
fn test_try_reserve_exact_inline() {
    let mut tester: VecDeque<i32> = VecDeque::with_capacity_in(1, A).unwrap();
    assert!(tester.capacity() == 1);
    assert_eq!(tester.reserve_exact(100), Ok(()));
    assert!(tester.capacity() >= 100);
    assert_eq!(tester.reserve_exact(50), Ok(()));
    assert!(tester.capacity() >= 100);
    assert_eq!(tester.reserve_exact(200), Ok(()));
    assert!(tester.capacity() >= 200);
    assert_eq!(tester.reserve_exact(0), Ok(()));
    assert!(tester.capacity() >= 200);
    assert!(tester.reserve_exact(usize::MAX).is_err());
}

#[test]
fn test_try_reserve_inline() {
    let mut tester: VecDeque<i32> = VecDeque::with_capacity_in(1, A).unwrap();
    assert!(tester.capacity() == 1);
    assert_eq!(tester.reserve(100), Ok(()));
    assert!(tester.capacity() >= 100);
    assert_eq!(tester.reserve(50), Ok(()));
    assert!(tester.capacity() >= 100);
    assert_eq!(tester.reserve(200), Ok(()));
    assert!(tester.capacity() >= 200);
    assert_eq!(tester.reserve(0), Ok(()));
    assert!(tester.capacity() >= 200);
    assert!(tester.reserve(usize::MAX).is_err());
}

#[test]
fn test_contains_inline() {
    let mut tester = VecDeque::new_in(A);
    tester.push_back(1).unwrap();
    tester.push_back(2).unwrap();
    tester.push_back(3).unwrap();

    assert!(tester.contains(&1));
    assert!(tester.contains(&3));
    assert!(!tester.contains(&0));
    assert!(!tester.contains(&4));
    tester.remove(0);
    assert!(!tester.contains(&1));
    assert!(tester.contains(&2));
    assert!(tester.contains(&3));
}

#[test]
fn test_rotate_left_right() {
    let mut tester: VecDeque<_> = (1..=10).collect_deque();
    tester.reserve(1).unwrap();

    assert_eq!(tester.len(), 10);

    tester.rotate_left(0).unwrap();
    assert_eq!(tester, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);

    tester.rotate_right(0).unwrap();
    assert_eq!(tester, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);

    tester.rotate_left(3).unwrap();
    assert_eq!(tester, [4, 5, 6, 7, 8, 9, 10, 1, 2, 3]);

    tester.rotate_right(5).unwrap();
    assert_eq!(tester, [9, 10, 1, 2, 3, 4, 5, 6, 7, 8]);

    tester.rotate_left(tester.len()).unwrap();
    assert_eq!(tester, [9, 10, 1, 2, 3, 4, 5, 6, 7, 8]);

    tester.rotate_right(tester.len()).unwrap();
    assert_eq!(tester, [9, 10, 1, 2, 3, 4, 5, 6, 7, 8]);

    tester.rotate_left(1).unwrap();
    assert_eq!(tester, [10, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
}

#[test]
fn test_rotate_left_panic() {
    let mut tester: VecDeque<_> = (1..=10).collect_deque();
    assert_eq!(
        tester.rotate_left(tester.len() + 1),
        Err(IndexError::OutOfBounds)
    );
    assert_eq!(tester, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
}

#[test]
fn test_rotate_right_panic() {
    let mut tester: VecDeque<_> = (1..=10).collect_deque();
    assert_eq!(
        tester.rotate_right(tester.len() + 1),
        Err(IndexError::OutOfBounds)
    );
    assert_eq!(tester, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
}

#[test]
fn test_binary_search_inline() {
    // If the given VecDeque is not sorted, the returned result is unspecified and meaningless,
    // as this method performs a binary search.

    let tester: VecDeque<_> = [0, 1, 1, 2, 3, 5, 8, 13, 21, 34, 55].to_deque();

    assert_eq!(tester.binary_search(&0), Ok(0));
    assert_eq!(tester.binary_search(&5), Ok(5));
    assert_eq!(tester.binary_search(&55), Ok(10));
    assert_eq!(tester.binary_search(&4), Err(5));
    assert_eq!(tester.binary_search(&-1), Err(0));
    assert!(matches!(tester.binary_search(&1), Ok(1..=2)));

    let tester: VecDeque<_> = [1, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3, 3].to_deque();
    assert_eq!(tester.binary_search(&1), Ok(0));
    assert!(matches!(tester.binary_search(&2), Ok(1..=4)));
    assert!(matches!(tester.binary_search(&3), Ok(5..=13)));
    assert_eq!(tester.binary_search(&-2), Err(0));
    assert_eq!(tester.binary_search(&0), Err(0));
    assert_eq!(tester.binary_search(&4), Err(14));
    assert_eq!(tester.binary_search(&5), Err(14));
}

#[test]
fn test_binary_search_by_inline() {
    // If the given VecDeque is not sorted, the returned result is unspecified and meaningless,
    // as this method performs a binary search.

    let tester: VecDeque<_> = [0, 1, 1, 2, 3, 5, 8, 13, 21, 34, 55].to_deque();

    assert_eq!(tester.binary_search_by(|x| x.cmp(&0)), Ok(0));
    assert_eq!(tester.binary_search_by(|x| x.cmp(&5)), Ok(5));
    assert_eq!(tester.binary_search_by(|x| x.cmp(&55)), Ok(10));
    assert_eq!(tester.binary_search_by(|x| x.cmp(&4)), Err(5));
    assert_eq!(tester.binary_search_by(|x| x.cmp(&-1)), Err(0));
    assert!(matches!(tester.binary_search_by(|x| x.cmp(&1)), Ok(1..=2)));
}

#[test]
fn test_binary_search_key() {
    // If the given VecDeque is not sorted, the returned result is unspecified and meaningless,
    // as this method performs a binary search.

    let tester: VecDeque<_> = [
        (-1, 0),
        (2, 10),
        (6, 5),
        (7, 1),
        (8, 10),
        (10, 2),
        (20, 3),
        (24, 5),
        (25, 18),
        (28, 13),
        (31, 21),
        (32, 4),
        (54, 25),
    ]
    .to_deque();

    assert_eq!(tester.binary_search_by_key(&-1, |&(a, _b)| a), Ok(0));
    assert_eq!(tester.binary_search_by_key(&8, |&(a, _b)| a), Ok(4));
    assert_eq!(tester.binary_search_by_key(&25, |&(a, _b)| a), Ok(8));
    assert_eq!(tester.binary_search_by_key(&54, |&(a, _b)| a), Ok(12));
    assert_eq!(tester.binary_search_by_key(&-2, |&(a, _b)| a), Err(0));
    assert_eq!(tester.binary_search_by_key(&1, |&(a, _b)| a), Err(1));
    assert_eq!(tester.binary_search_by_key(&4, |&(a, _b)| a), Err(2));
    assert_eq!(tester.binary_search_by_key(&13, |&(a, _b)| a), Err(6));
    assert_eq!(tester.binary_search_by_key(&55, |&(a, _b)| a), Err(13));
    assert_eq!(tester.binary_search_by_key(&100, |&(a, _b)| a), Err(13));

    let tester: VecDeque<_> = [
        (0, 0),
        (2, 1),
        (6, 1),
        (5, 1),
        (3, 1),
        (1, 2),
        (2, 3),
        (4, 5),
        (5, 8),
        (8, 13),
        (1, 21),
        (2, 34),
        (4, 55),
    ]
    .to_deque();

    assert_eq!(tester.binary_search_by_key(&0, |&(_a, b)| b), Ok(0));
    assert!(matches!(
        tester.binary_search_by_key(&1, |&(_a, b)| b),
        Ok(1..=4)
    ));
    assert_eq!(tester.binary_search_by_key(&8, |&(_a, b)| b), Ok(8));
    assert_eq!(tester.binary_search_by_key(&13, |&(_a, b)| b), Ok(9));
    assert_eq!(tester.binary_search_by_key(&55, |&(_a, b)| b), Ok(12));
    assert_eq!(tester.binary_search_by_key(&-1, |&(_a, b)| b), Err(0));
    assert_eq!(tester.binary_search_by_key(&4, |&(_a, b)| b), Err(7));
    assert_eq!(tester.binary_search_by_key(&56, |&(_a, b)| b), Err(13));
    assert_eq!(tester.binary_search_by_key(&100, |&(_a, b)| b), Err(13));
}

#[test]
fn make_contiguous_big_head() {
    let mut tester = VecDeque::with_capacity_in(15, A).unwrap();

    for i in 0..3 {
        tester.push_back(i).unwrap();
    }

    for i in 3..10 {
        tester.push_front(i).unwrap();
    }

    // 012......9876543
    assert_eq!(tester.capacity(), 15);
    assert_eq!(
        (&[9, 8, 7, 6, 5, 4, 3] as &[_], &[0, 1, 2] as &[_]),
        tester.as_slices()
    );

    let expected_start = tester.as_slices().1.len();
    tester.make_contiguous();
    assert_eq!(tester.__head_for_test(), expected_start);
    assert_eq!(
        (&[9, 8, 7, 6, 5, 4, 3, 0, 1, 2] as &[_], &[] as &[_]),
        tester.as_slices()
    );
}

#[test]
fn make_contiguous_big_tail() {
    let mut tester = VecDeque::with_capacity_in(15, A).unwrap();

    for i in 0..8 {
        tester.push_back(i).unwrap();
    }

    for i in 8..10 {
        tester.push_front(i).unwrap();
    }

    // 01234567......98
    let expected_start = 0;
    tester.make_contiguous();
    assert_eq!(tester.__head_for_test(), expected_start);
    assert_eq!(
        (&[9, 8, 0, 1, 2, 3, 4, 5, 6, 7] as &[_], &[] as &[_]),
        tester.as_slices()
    );
}

#[test]
fn make_contiguous_small_free() {
    let mut tester = VecDeque::with_capacity_in(16, A).unwrap();

    for i in b'A'..b'I' {
        tester.push_back(i as char).unwrap();
    }

    for i in b'I'..b'N' {
        tester.push_front(i as char).unwrap();
    }

    assert_eq!(
        tester,
        [
            'M', 'L', 'K', 'J', 'I', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H'
        ]
    );

    // ABCDEFGH...MLKJI
    let expected_start = 0;
    tester.make_contiguous();
    assert_eq!(tester.__head_for_test(), expected_start);
    assert_eq!(
        (
            &[
                'M', 'L', 'K', 'J', 'I', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H'
            ] as &[_],
            &[] as &[_]
        ),
        tester.as_slices()
    );

    tester.clear();
    for i in b'I'..b'N' {
        tester.push_back(i as char).unwrap();
    }

    for i in b'A'..b'I' {
        tester.push_front(i as char).unwrap();
    }

    // IJKLM...HGFEDCBA
    let expected_start = 3;
    tester.make_contiguous();
    assert_eq!(tester.__head_for_test(), expected_start);
    assert_eq!(
        (
            &[
                'H', 'G', 'F', 'E', 'D', 'C', 'B', 'A', 'I', 'J', 'K', 'L', 'M'
            ] as &[_],
            &[] as &[_]
        ),
        tester.as_slices()
    );
}

#[test]
fn make_contiguous_head_to_end() {
    let mut tester = VecDeque::with_capacity_in(16, A).unwrap();

    for i in b'A'..b'L' {
        tester.push_back(i as char).unwrap();
    }

    for i in b'L'..b'Q' {
        tester.push_front(i as char).unwrap();
    }

    assert_eq!(
        tester,
        [
            'P', 'O', 'N', 'M', 'L', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K'
        ]
    );

    // ABCDEFGHIJKPONML
    let expected_start = 0;
    tester.make_contiguous();
    assert_eq!(tester.__head_for_test(), expected_start);
    assert_eq!(
        (
            &[
                'P', 'O', 'N', 'M', 'L', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K'
            ] as &[_],
            &[] as &[_]
        ),
        tester.as_slices()
    );

    tester.clear();
    for i in b'L'..b'Q' {
        tester.push_back(i as char).unwrap();
    }

    for i in b'A'..b'L' {
        tester.push_front(i as char).unwrap();
    }

    // LMNOPKJIHGFEDCBA
    let expected_start = 0;
    tester.make_contiguous();
    assert_eq!(tester.__head_for_test(), expected_start);
    assert_eq!(
        (
            &[
                'K', 'J', 'I', 'H', 'G', 'F', 'E', 'D', 'C', 'B', 'A', 'L', 'M', 'N', 'O', 'P'
            ] as &[_],
            &[] as &[_]
        ),
        tester.as_slices()
    );
}

#[test]
fn make_contiguous_head_to_end_2() {
    // Another test case for #79808, taken from #80293.

    let mut dq = VecDeque::from_iter_in(0..6, A).unwrap();
    dq.pop_front();
    dq.pop_front();
    dq.push_back(6).unwrap();
    dq.push_back(7).unwrap();
    dq.push_back(8).unwrap();
    dq.make_contiguous();
    let collected: Vec<_> = dq.iter().copied().collect();
    assert_eq!(dq.as_slices(), (&collected[..], &[] as &[_]));
}

#[test]
fn test_remove() {
    // This test checks that every single combination of tail position, length, and
    // removal position is tested. Capacity 15 should be large enough to cover every case.

    let mut tester = VecDeque::with_capacity_in(15, A).unwrap();
    // can't guarantee we got 15, so have to get what we got.
    // 15 would be great, but we will definitely get 2^k - 1, for k >= 4, or else
    // this test isn't covering what it wants to
    let cap = tester.capacity();

    // len is the length *after* removal
    let minlen = if cfg!(miri) { cap - 2 } else { 0 }; // Miri is too slow
    for len in minlen..cap - 1 {
        // 0, 1, 2, .., len - 1
        let expected = (0..).take(len).collect_deque();
        for head_pos in 0..cap {
            for to_remove in 0..=len {
                tester.clear();
                tester.__set_head_for_test(head_pos).unwrap();
                for i in 0..len {
                    if i == to_remove {
                        tester.push_back(1234).unwrap();
                    }
                    tester.push_back(i).unwrap();
                }
                if to_remove == len {
                    tester.push_back(1234).unwrap();
                }
                tester.remove(to_remove);
                assert!(tester.__head_for_test() <= tester.capacity());
                assert!(tester.len() <= tester.capacity());
                assert_eq!(tester, expected);
            }
        }
    }
}

#[test]
fn test_range() {
    let mut tester: VecDeque<usize> = VecDeque::with_capacity_in(7, A).unwrap();

    let cap = tester.capacity();
    let minlen = if cfg!(miri) { cap - 1 } else { 0 }; // Miri is too slow
    for len in minlen..=cap {
        for head in 0..=cap {
            for start in 0..=len {
                for end in start..=len {
                    tester.clear();
                    tester.__set_head_for_test(head).unwrap();
                    for i in 0..len {
                        tester.push_back(i).unwrap();
                    }

                    // Check that we iterate over the correct values
                    let range: VecDeque<_> =
                        tester.range(start..end).unwrap().copied().collect_deque();
                    let expected: VecDeque<_> = (start..end).collect_deque();
                    assert_eq!(range, expected);
                }
            }
        }
    }
}

#[test]
fn test_range_mut() {
    let mut tester: VecDeque<usize> = VecDeque::with_capacity_in(7, A).unwrap();

    let cap = tester.capacity();
    for len in 0..=cap {
        for head in 0..=cap {
            for start in 0..=len {
                for end in start..=len {
                    tester.clear();
                    tester.__set_head_for_test(head).unwrap();
                    for i in 0..len {
                        tester.push_back(i).unwrap();
                    }

                    let head_was = tester.__head_for_test();
                    let len_was = tester.len();

                    // Check that we iterate over the correct values
                    let range: VecDeque<_> = tester
                        .range_mut(start..end)
                        .unwrap()
                        .map(|v| *v)
                        .collect_deque();
                    let expected: VecDeque<_> = (start..end).collect_deque();
                    assert_eq!(range, expected);

                    // We shouldn't have changed the capacity or made the
                    // head or tail out of bounds
                    assert_eq!(tester.capacity(), cap);
                    assert_eq!(tester.__head_for_test(), head_was);
                    assert_eq!(tester.len(), len_was);
                }
            }
        }
    }
}

#[test]
fn test_drain_inline() {
    let mut tester: VecDeque<usize> = VecDeque::with_capacity_in(7, A).unwrap();

    let cap = tester.capacity();
    for len in 0..=cap {
        for head in 0..cap {
            for drain_start in 0..=len {
                for drain_end in drain_start..=len {
                    tester.clear();
                    tester.__set_head_for_test(head).unwrap();
                    for i in 0..len {
                        tester.push_back(i).unwrap();
                    }

                    // Check that we drain the correct values
                    let drained: VecDeque<_> = tester
                        .drain(drain_start..drain_end)
                        .unwrap()
                        .collect_deque();
                    let drained_expected: VecDeque<_> = (drain_start..drain_end).collect_deque();
                    assert_eq!(drained, drained_expected);

                    // We shouldn't have changed the capacity or made the
                    // head or tail out of bounds
                    assert_eq!(tester.capacity(), cap);
                    assert!(tester.__head_for_test() <= tester.capacity());
                    assert!(tester.len() <= tester.capacity());

                    // We should see the correct values in the VecDeque
                    let expected: VecDeque<_> =
                        (0..drain_start).chain(drain_end..len).collect_deque();
                    assert_eq!(expected, tester);
                }
            }
        }
    }
}

#[test]
fn issue_108453() {
    let mut deque = VecDeque::with_capacity_in(10, A).unwrap();

    deque.push_back(1u8).unwrap();
    deque.push_back(2).unwrap();
    deque.push_back(3).unwrap();

    deque.push_front(10).unwrap();
    deque.push_front(9).unwrap();

    deque.shrink_to(9).unwrap();

    assert_eq!(deque.into_iter().collect::<Vec<_>>(), vec![9, 10, 1, 2, 3]);
}

#[test]
fn test_shrink_to() {
    // test deques with capacity 16 with all possible head positions, lengths and target capacities.
    let cap = 16;

    for len in 0..cap {
        for head in 0..cap {
            let expected = (1..=len).collect_deque();

            for target_cap in len..cap {
                let mut deque = VecDeque::with_capacity_in(cap, A).unwrap();
                // currently, `with_capacity` always allocates the exact capacity if it's greater than 8.
                assert_eq!(deque.capacity(), cap);

                // we can let the head point anywhere in the buffer since the deque is empty.
                deque.__set_head_for_test(head).unwrap();
                deque.extend(1..=len).unwrap();

                deque.shrink_to(target_cap).unwrap();

                assert_eq!(deque, expected);
            }
        }
    }
}

#[test]
fn test_shrink_to_fit() {
    // This test checks that every single combination of head and tail position,
    // is tested. Capacity 15 should be large enough to cover every case.

    let mut tester = VecDeque::with_capacity_in(15, A).unwrap();
    // can't guarantee we got 15, so have to get what we got.
    // 15 would be great, but we will definitely get 2^k - 1, for k >= 4, or else
    // this test isn't covering what it wants to
    let cap = tester.capacity();
    tester.reserve(63).unwrap();
    let max_cap = tester.capacity();

    for len in 0..=cap {
        // 0, 1, 2, .., len - 1
        let expected = (0..).take(len).collect_deque();
        for head_pos in 0..=max_cap {
            tester.reserve(head_pos).unwrap();
            tester.clear();
            tester.__set_head_for_test(head_pos).unwrap();
            tester.reserve(63).unwrap();
            for i in 0..len {
                tester.push_back(i).unwrap();
            }
            tester.shrink_to_fit().unwrap();
            assert!(tester.capacity() <= cap);
            assert!(tester.__head_for_test() <= tester.capacity());
            assert!(tester.len() <= tester.capacity());
            assert_eq!(tester, expected);
        }
    }
}

#[test]
fn test_split_off() {
    // This test checks that every single combination of tail position, length, and
    // split position is tested. Capacity 15 should be large enough to cover every case.

    let mut tester = VecDeque::with_capacity_in(15, A).unwrap();
    // can't guarantee we got 15, so have to get what we got.
    // 15 would be great, but we will definitely get 2^k - 1, for k >= 4, or else
    // this test isn't covering what it wants to
    let cap = tester.capacity();

    // len is the length *before* splitting
    let minlen = if cfg!(miri) { cap - 1 } else { 0 }; // Miri is too slow
    for len in minlen..cap {
        // index to split at
        for at in 0..=len {
            // 0, 1, 2, .., at - 1 (may be empty)
            let expected_self = (0..).take(at).collect_deque();
            // at, at + 1, .., len - 1 (may be empty)
            let expected_other = (at..).take(len - at).collect_deque();

            for head_pos in 0..cap {
                tester.clear();
                tester.__set_head_for_test(head_pos).unwrap();
                for i in 0..len {
                    tester.push_back(i).unwrap();
                }
                let result = tester.split_off(at).unwrap();
                assert!(tester.__head_for_test() <= tester.capacity());
                assert!(tester.len() <= tester.capacity());
                assert!(result.__head_for_test() <= result.capacity());
                assert!(result.len() <= result.capacity());
                assert_eq!(tester, expected_self);
                assert_eq!(result, expected_other);
            }
        }
    }
}

#[test]
fn test_from_vec() {
    for cap in 0..35 {
        for len in 0..=cap {
            let mut vec = FVec::<usize>::with_capacity_in(cap, A).unwrap();
            vec.extend(0..len).unwrap();

            let vd = VecDeque::from_vec_in(vec.clone_in(A).unwrap());
            assert_eq!(vd.len(), vec.len());
            assert!(vd.into_iter().eq(vec));
        }
    }
}

#[test]
fn test_extend_basic() {
    test_extend_impl(false);
}

#[test]
fn test_extend_trusted_len() {
    test_extend_impl(true);
}

fn test_extend_impl(trusted_len: bool) {
    struct VecDequeTester {
        test: VecDeque<usize>,
        expected: VecDeque<usize>,
        trusted_len: bool,
    }

    impl VecDequeTester {
        fn new(trusted_len: bool) -> Self {
            Self {
                test: VecDeque::new_in(A),
                expected: VecDeque::new_in(A),
                trusted_len,
            }
        }

        fn test_extend<I>(&mut self, iter: I)
        where
            I: Iterator<Item = usize> + Clone,
        {
            struct BasicIterator<I>(I);
            impl<I> Iterator for BasicIterator<I>
            where
                I: Iterator<Item = usize>,
            {
                type Item = usize;

                fn next(&mut self) -> Option<Self::Item> {
                    self.0.next()
                }
            }

            if self.trusted_len {
                self.test.extend(iter.clone()).unwrap();
            } else {
                self.test.extend(BasicIterator(iter.clone())).unwrap();
            }

            for item in iter {
                self.expected.push_back(item).unwrap()
            }

            assert_eq!(self.test, self.expected);
        }

        fn drain<R: RangeBounds<usize> + Clone>(&mut self, range: R) {
            self.test.drain(range.clone()).unwrap();
            self.expected.drain(range).unwrap();

            assert_eq!(self.test, self.expected);
        }

        fn clear(&mut self) {
            self.test.clear();
            self.expected.clear();
        }

        fn remaining_capacity(&self) -> usize {
            self.test.capacity() - self.test.len()
        }
    }

    let mut tester = VecDequeTester::new(trusted_len);

    // Initial capacity
    tester.test_extend(0..tester.remaining_capacity());

    // Grow
    tester.test_extend(1024..2048);

    // Wrap around
    tester.drain(..128);

    tester.test_extend(0..tester.remaining_capacity());

    // Continue
    tester.drain(256..);
    tester.test_extend(4096..8196);

    tester.clear();

    // Start again
    tester.test_extend(0..32);
}

#[test]
fn test_from_array() {
    fn test<const N: usize>() {
        let mut array: [usize; N] = [0; N];

        for i in 0..N {
            array[i] = i;
        }

        let deq: VecDeque<_> = array.to_deque();

        for i in 0..N {
            assert_eq!(*deq.get(i).unwrap(), i);
        }

        assert_eq!(deq.len(), N);
    }
    test::<0>();
    test::<1>();
    test::<2>();
    test::<32>();
    test::<35>();
}

#[test]
fn test_vec_from_vecdeque() {
    fn create_vec_and_test_convert(capacity: usize, offset: usize, len: usize) {
        let mut vd = VecDeque::with_capacity_in(capacity, A).unwrap();
        for _ in 0..offset {
            vd.push_back(0).unwrap();
            vd.pop_front();
        }
        vd.extend(0..len).unwrap();

        let vec = vd.clone_in(A).unwrap().into_vec();
        assert_eq!(vec.len(), vd.len());
        assert!(vec.into_iter().eq(vd));
    }

    // Miri is too slow
    let max_pwr = if cfg!(miri) { 5 } else { 7 };

    for cap_pwr in 0..max_pwr {
        // Make capacity as a (2^x)-1, so that the ring size is 2^x
        let cap = (2i32.pow(cap_pwr) - 1) as usize;

        // In these cases there is enough free space to solve it with copies
        for len in 0..((cap + 1) / 2) {
            // Test contiguous cases
            for offset in 0..(cap - len) {
                create_vec_and_test_convert(cap, offset, len)
            }

            // Test cases where block at end of buffer is bigger than block at start
            for offset in (cap - len)..(cap - (len / 2)) {
                create_vec_and_test_convert(cap, offset, len)
            }

            // Test cases where block at start of buffer is bigger than block at end
            for offset in (cap - (len / 2))..cap {
                create_vec_and_test_convert(cap, offset, len)
            }
        }

        // Now there's not (necessarily) space to straighten the ring with simple copies,
        // the ring will use swapping when:
        // (cap + 1 - offset) > (cap + 1 - len) && (len - (cap + 1 - offset)) > (cap + 1 - len))
        //  right block size  >   free space    &&      left block size       >    free space
        for len in ((cap + 1) / 2)..cap {
            // Test contiguous cases
            for offset in 0..(cap - len) {
                create_vec_and_test_convert(cap, offset, len)
            }

            // Test cases where block at end of buffer is bigger than block at start
            for offset in (cap - len)..(cap - (len / 2)) {
                create_vec_and_test_convert(cap, offset, len)
            }

            // Test cases where block at start of buffer is bigger than block at end
            for offset in (cap - (len / 2))..cap {
                create_vec_and_test_convert(cap, offset, len)
            }
        }
    }
}

#[test]
fn test_clone_from() {
    let m = vec![1; 8];
    let n = vec![2; 12];
    let limit = if cfg!(miri) { 4 } else { 8 }; // Miri is too slow
    for pfv in 0..limit {
        for pfu in 0..limit {
            for longer in 0..2 {
                let (vr, ur) = if longer == 0 { (&m, &n) } else { (&n, &m) };
                let mut v = ToDeque::to_deque(vr.clone());
                for _ in 0..pfv {
                    v.push_front(1).unwrap();
                }
                let mut u = ToDeque::to_deque(ur.clone());
                for _ in 0..pfu {
                    u.push_front(2).unwrap();
                }
                v.clone_from_in(&u, A).unwrap();
                assert_eq!(&v, &u);
            }
        }
    }
}

#[test]
fn test_vec_deque_truncate_drop() {
    struct_with_counted_drop!(Elem, DROPS);

    const LEN: usize = 5;
    for push_front in 0..=LEN {
        let mut tester = VecDeque::with_capacity_in(LEN, A).unwrap();
        for index in 0..LEN {
            if index < push_front {
                tester.push_front(Elem).unwrap();
            } else {
                tester.push_back(Elem).unwrap();
            }
        }
        assert_eq!(DROPS.get(), 0);
        tester.truncate(3);
        assert_eq!(DROPS.get(), 2);
        tester.truncate(0);
        assert_eq!(DROPS.get(), 5);
        DROPS.set(0);
    }
}

#[test]
fn issue_53529() {
    let mut dst = VecDeque::new_in(A);
    dst.push_front(Box::new(1)).unwrap();
    dst.push_front(Box::new(2)).unwrap();
    assert_eq!(*dst.pop_back().unwrap(), 1);

    let mut src = VecDeque::new_in(A);
    src.push_front(Box::new(2)).unwrap();
    dst.append(&mut src).unwrap();
    for a in dst {
        assert_eq!(*a, 2);
    }
}

#[test]
fn issue_80303() {
    use core::iter;
    use core::num::Wrapping;

    // This is a valid, albeit rather bad hash function implementation.
    struct SimpleHasher(Wrapping<u64>);

    impl Hasher for SimpleHasher {
        fn finish(&self) -> u64 {
            self.0.0
        }

        fn write(&mut self, bytes: &[u8]) {
            // This particular implementation hashes value 24 in addition to bytes.
            // Such an implementation is valid as Hasher only guarantees equivalence
            // for the exact same set of calls to its methods.
            for &v in iter::once(&24).chain(bytes) {
                self.0 = Wrapping(31) * self.0 + Wrapping(u64::from(v));
            }
        }
    }

    fn hash_code(value: impl Hash) -> u64 {
        let mut hasher = SimpleHasher(Wrapping(1));
        value.hash(&mut hasher);
        hasher.finish()
    }

    // This creates two deques for which values returned by as_slices
    // method differ.
    let vda: VecDeque<u8> = (0..10).collect_deque();
    let mut vdb = VecDeque::with_capacity_in(10, A).unwrap();
    vdb.extend(5..10).unwrap();
    (0..5).rev().for_each(|elem| vdb.push_front(elem).unwrap());
    assert_ne!(vda.as_slices(), vdb.as_slices());
    assert_eq!(vda, vdb);
    assert_eq!(hash_code(vda), hash_code(vdb));
}

#[test]
fn extract_if_test() {
    let mut m: VecDeque<u32> = ToDeque::to_deque([1, 2, 3, 4, 5, 6]);
    let deleted = m.extract_if(.., |v| *v < 4).unwrap().collect::<Vec<_>>();

    assert_eq!(deleted, &[1, 2, 3]);
    assert_eq!(m, &[4, 5, 6]);
}

#[test]
fn drain_to_empty_test() {
    let mut m: VecDeque<u32> = ToDeque::to_deque([1, 2, 3, 4, 5, 6]);
    let deleted = m.extract_if(.., |_| true).unwrap().collect::<Vec<_>>();

    assert_eq!(deleted, &[1, 2, 3, 4, 5, 6]);
    assert_eq!(m, &[]);
}

#[test]
fn extract_if_empty() {
    let mut list: VecDeque<i32> = VecDeque::new_in(A);

    {
        let mut iter = list.extract_if(.., |_| true).unwrap();
        assert_eq!(iter.size_hint(), (0, Some(0)));
        assert_eq!(iter.next(), None);
        assert_eq!(iter.size_hint(), (0, Some(0)));
        assert_eq!(iter.next(), None);
        assert_eq!(iter.size_hint(), (0, Some(0)));
    }

    assert_eq!(list.len(), 0);
    assert!(list.is_empty());
}

#[test]
fn extract_if_zst() {
    let mut list: VecDeque<_> = [(), (), (), (), ()].into_iter().collect_deque();
    let initial_len = list.len();
    let mut count = 0;

    {
        let mut iter = list.extract_if(.., |_| true).unwrap();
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
    assert!(list.is_empty());
}

#[test]
fn extract_if_false() {
    let mut list: VecDeque<_> = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10].into_iter().collect_deque();

    let initial_len = list.len();
    let mut count = 0;

    {
        let mut iter = list.extract_if(.., |_| false).unwrap();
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
        list.iter().copied().collect::<Vec<_>>(),
        vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
    );
}

#[test]
fn extract_if_true() {
    let mut list: VecDeque<_> = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10].into_iter().collect_deque();

    let initial_len = list.len();
    let mut count = 0;

    {
        let mut iter = list.extract_if(.., |_| true).unwrap();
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
    assert!(list.is_empty());
}

#[test]
fn extract_if_non_contiguous() {
    let mut list = [
        1, 2, 4, 6, 7, 9, 11, 13, 15, 17, 18, 20, 22, 24, 26, 27, 29, 31, 33, 34, 35, 36, 37, 39,
    ]
    .into_iter()
    .collect_deque();
    list.rotate_left(3).unwrap();

    assert!(!list.as_slices().1.is_empty());
    assert_eq!(
        list,
        [
            6, 7, 9, 11, 13, 15, 17, 18, 20, 22, 24, 26, 27, 29, 31, 33, 34, 35, 36, 37, 39, 1, 2,
            4
        ]
    );

    let removed = list
        .extract_if(.., |x| *x % 2 == 0)
        .unwrap()
        .collect::<Vec<_>>();
    assert_eq!(removed.len(), 10);
    assert_eq!(removed, vec![6, 18, 20, 22, 24, 26, 34, 36, 2, 4]);

    assert_eq!(list.len(), 14);
    assert_eq!(
        list.iter().copied().collect::<Vec<_>>(),
        vec![7, 9, 11, 13, 15, 17, 27, 29, 31, 33, 35, 37, 39, 1]
    );
}

#[test]
fn extract_if_complex() {
    {
        //                [+xxx++++++xxxxx++++x+x++]
        let mut list = [
            1, 2, 4, 6, 7, 9, 11, 13, 15, 17, 18, 20, 22, 24, 26, 27, 29, 31, 33, 34, 35, 36, 37,
            39,
        ]
        .into_iter()
        .collect_deque();

        let removed = list
            .extract_if(.., |x| *x % 2 == 0)
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(removed.len(), 10);
        assert_eq!(removed, vec![2, 4, 6, 18, 20, 22, 24, 26, 34, 36]);

        assert_eq!(list.len(), 14);
        assert_eq!(
            list.iter().copied().collect::<Vec<_>>(),
            vec![1, 7, 9, 11, 13, 15, 17, 27, 29, 31, 33, 35, 37, 39]
        );
    }

    {
        // [xxx++++++xxxxx++++x+x++]
        let mut list = [
            2, 4, 6, 7, 9, 11, 13, 15, 17, 18, 20, 22, 24, 26, 27, 29, 31, 33, 34, 35, 36, 37, 39,
        ]
        .into_iter()
        .collect_deque();

        let removed = list
            .extract_if(.., |x| *x % 2 == 0)
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(removed.len(), 10);
        assert_eq!(removed, vec![2, 4, 6, 18, 20, 22, 24, 26, 34, 36]);

        assert_eq!(list.len(), 13);
        assert_eq!(
            list.iter().copied().collect::<Vec<_>>(),
            vec![7, 9, 11, 13, 15, 17, 27, 29, 31, 33, 35, 37, 39]
        );
    }

    {
        // [xxx++++++xxxxx++++x+x]
        let mut list = [
            2, 4, 6, 7, 9, 11, 13, 15, 17, 18, 20, 22, 24, 26, 27, 29, 31, 33, 34, 35, 36,
        ]
        .into_iter()
        .collect_deque();

        let removed = list
            .extract_if(.., |x| *x % 2 == 0)
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(removed.len(), 10);
        assert_eq!(removed, vec![2, 4, 6, 18, 20, 22, 24, 26, 34, 36]);

        assert_eq!(list.len(), 11);
        assert_eq!(
            list.iter().copied().collect::<Vec<_>>(),
            vec![7, 9, 11, 13, 15, 17, 27, 29, 31, 33, 35]
        );
    }

    {
        // [xxxxxxxxxx+++++++++++]
        let mut list = [
            2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 1, 3, 5, 7, 9, 11, 13, 15, 17, 19,
        ]
        .into_iter()
        .collect_deque();

        let removed = list
            .extract_if(.., |x| *x % 2 == 0)
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(removed.len(), 10);
        assert_eq!(removed, vec![2, 4, 6, 8, 10, 12, 14, 16, 18, 20]);

        assert_eq!(list.len(), 10);
        assert_eq!(
            list.iter().copied().collect::<Vec<_>>(),
            vec![1, 3, 5, 7, 9, 11, 13, 15, 17, 19]
        );
    }

    {
        // [+++++++++++xxxxxxxxxx]
        let mut list = [
            1, 3, 5, 7, 9, 11, 13, 15, 17, 19, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20,
        ]
        .into_iter()
        .collect_deque();

        let removed = list
            .extract_if(.., |x| *x % 2 == 0)
            .unwrap()
            .collect::<Vec<_>>();
        assert_eq!(removed.len(), 10);
        assert_eq!(removed, vec![2, 4, 6, 8, 10, 12, 14, 16, 18, 20]);

        assert_eq!(list.len(), 10);
        assert_eq!(
            list.iter().copied().collect::<Vec<_>>(),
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
    let mut q = VecDeque::new_in(A);
    q.push_back(d3.spawn(Panic::Never)).unwrap();
    q.push_back(d4.spawn(Panic::Never)).unwrap();
    q.push_back(d5.spawn(Panic::Never)).unwrap();
    q.push_back(d6.spawn(Panic::Never)).unwrap();
    q.push_back(d7.spawn(Panic::Never)).unwrap();
    q.push_front(d2.spawn(Panic::Never)).unwrap();
    q.push_front(d1.spawn(Panic::InDrop)).unwrap();
    q.push_front(d0.spawn(Panic::Never)).unwrap();

    catch_unwind(AssertUnwindSafe(|| {
        q.extract_if(.., |_| true).unwrap().for_each(drop)
    }))
    .unwrap_err();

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

    let mut q = VecDeque::new_in(A);
    q.push_back(D(3)).unwrap();
    q.push_back(D(4)).unwrap();
    q.push_back(D(5)).unwrap();
    q.push_back(D(6)).unwrap();
    q.push_back(D(7)).unwrap();
    q.push_front(D(2)).unwrap();
    q.push_front(D(1)).unwrap();
    q.push_front(D(0)).unwrap();

    _ = catch_unwind(AssertUnwindSafe(|| {
        q.extract_if(.., |item| if item.0 >= 2 { panic!() } else { true })
            .unwrap()
            .for_each(drop)
    }));

    assert_eq!(DROPS.get(), 2); // 0 and 1
    assert_eq!(q.len(), 6);
}
