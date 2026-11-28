//! Fallible port of `alloc::collections::btree_set` from Rust 1.99.0.
//!
//! # Deviations from the standard library
//!
//! * There is no `BTreeSet::new()`; use [`BTreeSet::new_in`] with an
//!   [`Alloc`].
//! * Every operation that may allocate returns `Result<_, ReserveError>`:
//!   `insert`, `replace`, `get_or_insert`, `get_or_insert_with`, the `Entry`
//!   insertion helpers, `append`, `split_off`, `extend`, `extend_ref`,
//!   `from_iter_in`, `from_array_in`, `clone_in`, `clone_from_in`, and cursor
//!   insertion.
//! * [`BTreeSet::range`] returns `Result<_, RangeError>` instead of panicking on
//!   an invalid range.
//! * The infallible `Clone`, `FromIterator`, `Extend`, `Default`, `From<[T; N]>`
//!   and set-operator traits are not implemented. Fallible inherent equivalents
//!   are provided (`clone_in`, `from_iter_in`, `from_array_in`, `extend`,
//!   `extend_ref`, and `*_in` set operations).
//!
//! The set is a thin wrapper around the fallible [`BTreeMap`] in this crate; no
//! node or search code is duplicated.

use core::borrow::Borrow;
use core::cmp::Ordering::{self, Equal, Greater, Less};
use core::cmp::{max, min};
use core::error::Error;
use core::fmt::{self, Debug};
use core::hash::{Hash, Hasher};
use core::iter::{FusedIterator, Peekable};
use core::ops::{Bound, RangeBounds};

use super::map::{self, BTreeMap, Keys};
use super::merge_iter::MergeIterInner;
use super::set_val::SetValZST;
use crate::alloc::Alloc;
use crate::raw_vec::ReserveError;

pub use super::map::{InsertError, UnorderedKeyError};

mod entry;

pub use entry::{Entry, OccupiedEntry, VacantEntry};

/// An ordered set based on a B-Tree.
///
/// See [`BTreeMap`]'s documentation for a detailed discussion of this
/// collection's performance benefits and drawbacks.
///
/// It is a logic error for an item to be modified in such a way that the item's
/// ordering relative to any other item, as determined by the [`Ord`] trait,
/// changes while it is in the set. The behavior resulting from such a logic
/// error is not specified, but will be encapsulated to the `BTreeSet` that
/// observed the logic error and not result in undefined behavior.
pub struct BTreeSet<T> {
    map: BTreeMap<T, SetValZST>,
}

/// Error returned by [`BTreeSet::range`] for an invalid range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RangeError {
    /// The range's start bound is greater than its end bound.
    StartGreaterThanEnd,
    /// Both bounds are `Excluded` and equal, which describes an empty range.
    EmptyExcludedRange,
}

impl fmt::Display for RangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RangeError::StartGreaterThanEnd => {
                f.write_str("range start is greater than range end in BTreeSet")
            }
            RangeError::EmptyExcludedRange => {
                f.write_str("range start and end are equal and excluded in BTreeSet")
            }
        }
    }
}

impl Error for RangeError {}

/// Error returned by [`BTreeSet::get_or_insert_with`].
#[derive(Debug)]
pub enum GetOrInsertError {
    /// The allocator could not provide memory for a new tree node.
    Reserve(ReserveError),
    /// The key produced by the closure does not compare equal to the query,
    /// so inserting it would break the set's uniqueness invariant.
    KeyMismatch,
}

impl From<ReserveError> for GetOrInsertError {
    fn from(error: ReserveError) -> Self {
        GetOrInsertError::Reserve(error)
    }
}

impl fmt::Display for GetOrInsertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GetOrInsertError::Reserve(error) => fmt::Display::fmt(error, f),
            GetOrInsertError::KeyMismatch => f.write_str("new value is not equal to the query"),
        }
    }
}

impl Error for GetOrInsertError {}

impl<T: Hash> Hash for BTreeSet<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.map.hash(state)
    }
}

impl<T: PartialEq> PartialEq for BTreeSet<T> {
    fn eq(&self, other: &BTreeSet<T>) -> bool {
        self.map.eq(&other.map)
    }
}

impl<T: Eq> Eq for BTreeSet<T> {}

impl<T: PartialOrd> PartialOrd for BTreeSet<T> {
    fn partial_cmp(&self, other: &BTreeSet<T>) -> Option<Ordering> {
        self.map.partial_cmp(&other.map)
    }
}

impl<T: Ord> Ord for BTreeSet<T> {
    fn cmp(&self, other: &BTreeSet<T>) -> Ordering {
        self.map.cmp(&other.map)
    }
}

impl<T: Debug> Debug for BTreeSet<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

/// An iterator over the items of a `BTreeSet`.
///
/// This `struct` is created by the [`iter`] method on [`BTreeSet`].
///
/// [`iter`]: BTreeSet::iter
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct Iter<'a, T: 'a> {
    iter: Keys<'a, T, SetValZST>,
}

impl<T: fmt::Debug> fmt::Debug for Iter<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Iter").field(&self.iter).finish()
    }
}

/// An owning iterator over the items of a `BTreeSet` in ascending order.
///
/// This `struct` is created by the [`into_iter`] method on [`BTreeSet`]
/// (provided by the [`IntoIterator`] trait).
///
/// [`into_iter`]: IntoIterator::into_iter
#[derive(Debug)]
pub struct IntoIter<T> {
    iter: map::IntoIter<T, SetValZST>,
}

/// An iterator over a sub-range of items in a `BTreeSet`.
///
/// This `struct` is created by the [`range`] method on [`BTreeSet`].
///
/// [`range`]: BTreeSet::range
#[must_use = "iterators are lazy and do nothing unless consumed"]
#[derive(Debug)]
pub struct Range<'a, T: 'a> {
    iter: map::Range<'a, T, SetValZST>,
}

/// A lazy iterator producing elements in the difference of `BTreeSet`s.
///
/// This `struct` is created by the [`difference`] method on [`BTreeSet`].
///
/// [`difference`]: BTreeSet::difference
#[must_use = "this returns the difference as an iterator, \
              without modifying either input set"]
pub struct Difference<'a, T: 'a> {
    inner: DifferenceInner<'a, T>,
}

enum DifferenceInner<'a, T: 'a> {
    Stitch {
        // iterate all of `self` and some of `other`, spotting matches along the way
        self_iter: Iter<'a, T>,
        other_iter: Peekable<Iter<'a, T>>,
    },
    Search {
        // iterate `self`, look up in `other`
        self_iter: Iter<'a, T>,
        other_set: &'a BTreeSet<T>,
    },
    Iterate(Iter<'a, T>), // simply produce all elements in `self`
}

impl<T: Debug> Debug for DifferenceInner<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DifferenceInner::Stitch {
                self_iter,
                other_iter,
            } => f
                .debug_struct("Stitch")
                .field("self_iter", self_iter)
                .field("other_iter", other_iter)
                .finish(),
            DifferenceInner::Search {
                self_iter,
                other_set,
            } => f
                .debug_struct("Search")
                .field("self_iter", self_iter)
                .field("other_iter", other_set)
                .finish(),
            DifferenceInner::Iterate(x) => f.debug_tuple("Iterate").field(x).finish(),
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Difference<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Difference").field(&self.inner).finish()
    }
}

/// A lazy iterator producing elements in the symmetric difference of
/// `BTreeSet`s.
///
/// This `struct` is created by the [`symmetric_difference`] method on
/// [`BTreeSet`].
///
/// [`symmetric_difference`]: BTreeSet::symmetric_difference
#[must_use = "this returns the difference as an iterator, \
              without modifying either input set"]
pub struct SymmetricDifference<'a, T: 'a>(MergeIterInner<Iter<'a, T>>);

impl<T: fmt::Debug> fmt::Debug for SymmetricDifference<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SymmetricDifference").field(&self.0).finish()
    }
}

/// A lazy iterator producing elements in the intersection of `BTreeSet`s.
///
/// This `struct` is created by the [`intersection`] method on [`BTreeSet`].
///
/// [`intersection`]: BTreeSet::intersection
#[must_use = "this returns the intersection as an iterator, \
              without modifying either input set"]
pub struct Intersection<'a, T: 'a> {
    inner: IntersectionInner<'a, T>,
}

enum IntersectionInner<'a, T: 'a> {
    Stitch {
        // iterate similarly sized sets jointly, spotting matches along the way
        a: Iter<'a, T>,
        b: Iter<'a, T>,
    },
    Search {
        // iterate a small set, look up in the large set
        small_iter: Iter<'a, T>,
        large_set: &'a BTreeSet<T>,
    },
    Answer(Option<&'a T>), // return a specific element or emptiness
}

impl<T: Debug> Debug for IntersectionInner<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IntersectionInner::Stitch { a, b } => f
                .debug_struct("Stitch")
                .field("a", a)
                .field("b", b)
                .finish(),
            IntersectionInner::Search {
                small_iter,
                large_set,
            } => f
                .debug_struct("Search")
                .field("small_iter", small_iter)
                .field("large_set", large_set)
                .finish(),
            IntersectionInner::Answer(x) => f.debug_tuple("Answer").field(x).finish(),
        }
    }
}

impl<T: Debug> Debug for Intersection<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Intersection").field(&self.inner).finish()
    }
}

/// A lazy iterator producing elements in the union of `BTreeSet`s.
///
/// This `struct` is created by the [`union`] method on [`BTreeSet`].
///
/// [`union`]: BTreeSet::union
#[must_use = "this returns the union as an iterator, \
              without modifying either input set"]
pub struct Union<'a, T: 'a>(MergeIterInner<Iter<'a, T>>);

impl<T: fmt::Debug> fmt::Debug for Union<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Union").field(&self.0).finish()
    }
}

// This constant is used by functions that compare two sets.
// It estimates the relative size at which searching performs better
// than iterating, based on the benchmarks in
// https://github.com/ssomers/rust_bench_btreeset_intersection.
// It's used to divide rather than multiply sizes, to rule out overflow,
// and it's a power of two to make that division cheap.
const ITER_PERFORMANCE_TIPPING_SIZE_DIFF: usize = 16;

impl<T> BTreeSet<T> {
    /// Makes a new, empty `BTreeSet` using `alloc`.
    ///
    /// Does not allocate anything on its own.
    #[must_use]
    pub const fn new_in(alloc: Alloc) -> BTreeSet<T> {
        BTreeSet {
            map: BTreeMap::new_in(alloc),
        }
    }

    /// Clears the set, removing all elements.
    pub fn clear(&mut self) {
        self.map.clear()
    }

    /// Gets an iterator that visits the elements in the `BTreeSet` in
    /// ascending order.
    pub fn iter(&self) -> Iter<'_, T> {
        Iter {
            iter: self.map.keys(),
        }
    }

    /// Returns the number of elements in the set.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.map.len()
    }

    /// Returns `true` if the set contains no elements.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl<T: Ord> BTreeSet<T> {
    fn from_sorted_iter<I: Iterator<Item = T>>(
        iter: I,
        alloc: Alloc,
    ) -> Result<Self, ReserveError> {
        let iter = iter.map(|k| (k, SetValZST));
        Ok(BTreeSet {
            map: BTreeMap::bulk_build_from_sorted_iter(iter, alloc)?,
        })
    }

    /// Fallible equivalent of `FromIterator`.
    ///
    /// Equal elements are deduplicated. Because the crate does not depend on
    /// `alloc`'s stable sort, which of several equal-but-not-identical values
    /// is kept may differ from the standard library.
    pub fn from_iter_in<I: IntoIterator<Item = T>>(
        iter: I,
        alloc: Alloc,
    ) -> Result<Self, ReserveError> {
        Ok(BTreeSet {
            map: BTreeMap::from_iter_in(iter.into_iter().map(|k| (k, SetValZST)), alloc)?,
        })
    }

    /// Fallible equivalent of `From<[T; N]>`.
    ///
    /// If the array contains equal values, all but one are dropped; which one
    /// is kept may differ from the standard library (see [`from_iter_in`]).
    ///
    /// [`from_iter_in`]: BTreeSet::from_iter_in
    pub fn from_array_in<const N: usize>(arr: [T; N], alloc: Alloc) -> Result<Self, ReserveError> {
        Ok(BTreeSet {
            map: BTreeMap::from_array_in(arr.map(|k| (k, SetValZST)), alloc)?,
        })
    }
}

impl<T: Ord> BTreeSet<T> {
    /// Constructs a double-ended iterator over a sub-range of elements in the
    /// set.
    ///
    /// Returns [`RangeError::StartGreaterThanEnd`] if the range's start bound
    /// is greater than its end bound, and
    /// [`RangeError::EmptyExcludedRange`] if both bounds are `Excluded` and
    /// equal. Unlike the standard library, this never panics.
    pub fn range<K: ?Sized, R>(&self, range: R) -> Result<Range<'_, T>, RangeError>
    where
        K: Ord,
        T: Borrow<K> + Ord,
        R: RangeBounds<K>,
    {
        // Capture the bounds exactly once: a `RangeBounds` implementation is
        // allowed to return different bounds on each call, and passing the
        // captured pair on prevents such an implementation from defeating the
        // validation below.
        let start = range.start_bound();
        let end = range.end_bound();
        Self::check_bounds(start, end)?;
        Ok(Range {
            iter: self.map.range((start, end)),
        })
    }

    fn check_bounds<K: ?Sized + Ord>(start: Bound<&K>, end: Bound<&K>) -> Result<(), RangeError> {
        match (start, end) {
            (Bound::Excluded(s), Bound::Excluded(e)) if s == e => {
                Err(RangeError::EmptyExcludedRange)
            }
            (Bound::Included(s) | Bound::Excluded(s), Bound::Included(e) | Bound::Excluded(e))
                if s > e =>
            {
                Err(RangeError::StartGreaterThanEnd)
            }
            _ => Ok(()),
        }
    }

    /// Visits the elements representing the difference, i.e., the elements
    /// that are in `self` but not in `other`, in ascending order.
    pub fn difference<'a>(&'a self, other: &'a BTreeSet<T>) -> Difference<'a, T>
    where
        T: Ord,
    {
        if let Some(self_min) = self.first()
            && let Some(self_max) = self.last()
            && let Some(other_min) = other.first()
            && let Some(other_max) = other.last()
        {
            Difference {
                inner: match (self_min.cmp(other_max), self_max.cmp(other_min)) {
                    (Greater, _) | (_, Less) => DifferenceInner::Iterate(self.iter()),
                    (Equal, _) => {
                        let mut self_iter = self.iter();
                        self_iter.next();
                        DifferenceInner::Iterate(self_iter)
                    }
                    (_, Equal) => {
                        let mut self_iter = self.iter();
                        self_iter.next_back();
                        DifferenceInner::Iterate(self_iter)
                    }
                    _ if self.len() <= other.len() / ITER_PERFORMANCE_TIPPING_SIZE_DIFF => {
                        DifferenceInner::Search {
                            self_iter: self.iter(),
                            other_set: other,
                        }
                    }
                    _ => DifferenceInner::Stitch {
                        self_iter: self.iter(),
                        other_iter: other.iter().peekable(),
                    },
                },
            }
        } else {
            Difference {
                inner: DifferenceInner::Iterate(self.iter()),
            }
        }
    }

    /// Visits the elements representing the symmetric difference, i.e., the
    /// elements that are in `self` or in `other` but not in both, in ascending
    /// order.
    pub fn symmetric_difference<'a>(&'a self, other: &'a BTreeSet<T>) -> SymmetricDifference<'a, T>
    where
        T: Ord,
    {
        SymmetricDifference(MergeIterInner::new(self.iter(), other.iter()))
    }

    /// Visits the elements representing the intersection, i.e., the elements
    /// that are both in `self` and `other`, in ascending order.
    pub fn intersection<'a>(&'a self, other: &'a BTreeSet<T>) -> Intersection<'a, T>
    where
        T: Ord,
    {
        if let Some(self_min) = self.first()
            && let Some(self_max) = self.last()
            && let Some(other_min) = other.first()
            && let Some(other_max) = other.last()
        {
            Intersection {
                inner: match (self_min.cmp(other_max), self_max.cmp(other_min)) {
                    (Greater, _) | (_, Less) => IntersectionInner::Answer(None),
                    (Equal, _) => IntersectionInner::Answer(Some(self_min)),
                    (_, Equal) => IntersectionInner::Answer(Some(self_max)),
                    _ if self.len() <= other.len() / ITER_PERFORMANCE_TIPPING_SIZE_DIFF => {
                        IntersectionInner::Search {
                            small_iter: self.iter(),
                            large_set: other,
                        }
                    }
                    _ if other.len() <= self.len() / ITER_PERFORMANCE_TIPPING_SIZE_DIFF => {
                        IntersectionInner::Search {
                            small_iter: other.iter(),
                            large_set: self,
                        }
                    }
                    _ => IntersectionInner::Stitch {
                        a: self.iter(),
                        b: other.iter(),
                    },
                },
            }
        } else {
            Intersection {
                inner: IntersectionInner::Answer(None),
            }
        }
    }

    /// Visits the elements representing the union, i.e., all the elements in
    /// `self` or `other`, without duplicates, in ascending order.
    pub fn union<'a>(&'a self, other: &'a BTreeSet<T>) -> Union<'a, T>
    where
        T: Ord,
    {
        Union(MergeIterInner::new(self.iter(), other.iter()))
    }

    /// Returns `true` if the set contains an element equal to the value.
    pub fn contains<Q: ?Sized>(&self, value: &Q) -> bool
    where
        T: Borrow<Q> + Ord,
        Q: Ord,
    {
        self.map.contains_key(value)
    }

    /// Returns a reference to the element in the set, if any, that is equal to
    /// the value.
    pub fn get<Q: ?Sized>(&self, value: &Q) -> Option<&T>
    where
        T: Borrow<Q> + Ord,
        Q: Ord,
    {
        self.map.get_key_value(value).map(|(k, _)| k)
    }

    /// Returns `true` if `self` has no elements in common with `other`.
    #[must_use]
    pub fn is_disjoint(&self, other: &BTreeSet<T>) -> bool {
        self.intersection(other).next().is_none()
    }

    /// Returns `true` if the set is a subset of another.
    #[must_use]
    pub fn is_subset(&self, other: &BTreeSet<T>) -> bool {
        // Same result as self.difference(other).next().is_none()
        // but the code below is faster (hugely in some cases).
        if self.len() > other.len() {
            return false; // self has more elements than other
        }
        let (Some(self_min), Some(self_max)) = (self.first(), self.last()) else {
            return true; // self is empty
        };
        let (Some(other_min), Some(other_max)) = (other.first(), other.last()) else {
            return false; // other is empty
        };
        let mut self_iter = self.iter();
        match self_min.cmp(other_min) {
            Less => return false, // other does not contain self_min
            Equal => {
                self_iter.next(); // self_min is contained in other, so remove it
            }
            Greater => {} // other_min is not in self_iter (used below)
        };

        match self_max.cmp(other_max) {
            Greater => return false, // other does not contain self_max
            Equal => {
                self_iter.next_back(); // self_max is contained in other, so remove it
            }
            Less => {} // other_max is not in self_iter (used below)
        };
        if self_iter.len() <= other.len() / ITER_PERFORMANCE_TIPPING_SIZE_DIFF {
            self_iter.all(|e| other.contains(e))
        } else {
            let mut other_iter = other.iter();
            {
                // remove other_min and other_max as they are not in self_iter
                other_iter.next();
                other_iter.next_back();
            }
            self_iter.all(|self1| {
                for other1 in other_iter.by_ref() {
                    match other1.cmp(self1) {
                        Less => continue,        // skip over elements that are smaller
                        Equal => return true,    // self1 is in other
                        Greater => return false, // self1 is not in other
                    }
                }
                false
            })
        }
    }

    /// Returns `true` if the set is a superset of another.
    #[must_use]
    pub fn is_superset(&self, other: &BTreeSet<T>) -> bool {
        other.is_subset(self)
    }

    /// Returns a reference to the first element in the set, if any.
    #[must_use]
    pub fn first(&self) -> Option<&T> {
        self.map.first_key_value().map(|(k, _)| k)
    }

    /// Returns a reference to the last element in the set, if any.
    #[must_use]
    pub fn last(&self) -> Option<&T> {
        self.map.last_key_value().map(|(k, _)| k)
    }

    /// Removes the first element from the set and returns it, if any.
    pub fn pop_first(&mut self) -> Option<T> {
        self.map.pop_first().map(|kv| kv.0)
    }

    /// Removes the last element from the set and returns it, if any.
    pub fn pop_last(&mut self) -> Option<T> {
        self.map.pop_last().map(|kv| kv.0)
    }

    /// Adds a value to the set.
    ///
    /// Returns whether the value was newly inserted.
    pub fn insert(&mut self, value: T) -> Result<bool, ReserveError> {
        self.map.insert(value, SetValZST).map(|old| old.is_none())
    }

    /// Adds a value to the set, replacing the existing element, if any, that
    /// is equal to the value. Returns the replaced element.
    pub fn replace(&mut self, value: T) -> Result<Option<T>, ReserveError> {
        self.map.replace(value)
    }

    /// Inserts the given `value` into the set if it is not present, then
    /// returns a reference to the value in the set.
    pub fn get_or_insert(&mut self, value: T) -> Result<&T, ReserveError> {
        Ok(match self.map.entry(value) {
            map::Entry::Occupied(entry) => entry.into_key(),
            map::Entry::Vacant(entry) => entry.insert_entry(SetValZST)?.into_key(),
        })
    }

    /// Inserts a value computed from `f` into the set if the given `value` is
    /// not present, then returns a reference to the value in the set.
    ///
    /// Returns [`GetOrInsertError::KeyMismatch`] if `f(value)` does not compare
    /// equal to `value`; the standard library asserts instead, which this
    /// panic-free port cannot do.
    pub fn get_or_insert_with<Q: ?Sized, F>(
        &mut self,
        value: &Q,
        f: F,
    ) -> Result<&T, GetOrInsertError>
    where
        T: Borrow<Q>,
        Q: Ord,
        F: FnOnce(&Q) -> T,
    {
        if self.contains(value) {
            return match self.map.get_key_value(value) {
                Some((key, _)) => Ok(key),
                // Logically unreachable: `contains` just succeeded.
                None => Err(GetOrInsertError::KeyMismatch),
            };
        }
        let key = f(value);
        if key.borrow() != value {
            return Err(GetOrInsertError::KeyMismatch);
        }
        Ok(match self.map.entry(key) {
            map::Entry::Occupied(entry) => entry.into_key(),
            map::Entry::Vacant(entry) => entry.insert_entry(SetValZST)?.into_key(),
        })
    }

    /// Gets the given value's corresponding entry in the set for in-place
    /// manipulation.
    pub fn entry(&mut self, value: T) -> Entry<'_, T> {
        match self.map.entry(value) {
            map::Entry::Occupied(entry) => Entry::Occupied(OccupiedEntry { inner: entry }),
            map::Entry::Vacant(entry) => Entry::Vacant(VacantEntry { inner: entry }),
        }
    }

    /// If the set contains an element equal to the value, removes it from the
    /// set and drops it. Returns whether such an element was present.
    pub fn remove<Q: ?Sized>(&mut self, value: &Q) -> bool
    where
        T: Borrow<Q> + Ord,
        Q: Ord,
    {
        self.map.remove(value).is_some()
    }

    /// Removes and returns the element in the set, if any, that is equal to
    /// the value.
    pub fn take<Q: ?Sized>(&mut self, value: &Q) -> Option<T>
    where
        T: Borrow<Q> + Ord,
        Q: Ord,
    {
        self.map.remove_entry(value).map(|(k, _)| k)
    }

    /// Retains only the elements specified by the predicate.
    pub fn retain<F>(&mut self, mut f: F)
    where
        F: FnMut(&T) -> bool,
    {
        self.extract_if(.., |v| !f(v)).for_each(drop);
    }

    /// Moves all elements from `other` into `self`, leaving `other` empty.
    pub fn append(&mut self, other: &mut Self) -> Result<(), ReserveError> {
        self.map.append(&mut other.map)
    }

    /// Splits the collection into two at the value. Returns a new collection
    /// with all elements greater than or equal to the value.
    pub fn split_off<Q: ?Sized + Ord>(&mut self, value: &Q) -> Result<Self, ReserveError>
    where
        T: Borrow<Q>,
    {
        Ok(BTreeSet {
            map: self.map.split_off(value)?,
        })
    }

    /// Creates an iterator that visits elements in the specified range in
    /// ascending order and uses a closure to determine if an element should be
    /// removed.
    pub fn extract_if<F, R>(&mut self, range: R, pred: F) -> ExtractIf<'_, T, R, F>
    where
        R: RangeBounds<T>,
        F: FnMut(&T) -> bool,
    {
        let (inner, alloc) = self.map.extract_if_inner(range);
        ExtractIf { pred, inner, alloc }
    }

    /// Returns a [`Cursor`] pointing at the gap before the smallest element
    /// greater than the given bound.
    pub fn lower_bound<Q: ?Sized>(&self, bound: Bound<&Q>) -> Cursor<'_, T>
    where
        T: Borrow<Q>,
        Q: Ord,
    {
        Cursor {
            inner: self.map.lower_bound(bound),
        }
    }

    /// Returns a [`CursorMut`] pointing at the gap before the smallest element
    /// greater than the given bound.
    pub fn lower_bound_mut<Q: ?Sized>(&mut self, bound: Bound<&Q>) -> CursorMut<'_, T>
    where
        T: Borrow<Q>,
        Q: Ord,
    {
        CursorMut {
            inner: self.map.lower_bound_mut(bound),
        }
    }

    /// Returns a [`Cursor`] pointing at the gap after the greatest element
    /// smaller than the given bound.
    pub fn upper_bound<Q: ?Sized>(&self, bound: Bound<&Q>) -> Cursor<'_, T>
    where
        T: Borrow<Q>,
        Q: Ord,
    {
        Cursor {
            inner: self.map.upper_bound(bound),
        }
    }

    /// Returns a [`CursorMut`] pointing at the gap after the greatest element
    /// smaller than the given bound.
    pub fn upper_bound_mut<Q: ?Sized>(&mut self, bound: Bound<&Q>) -> CursorMut<'_, T>
    where
        T: Borrow<Q>,
        Q: Ord,
    {
        CursorMut {
            inner: self.map.upper_bound_mut(bound),
        }
    }
}

impl<T: Clone> BTreeSet<T> {
    /// Fallible equivalent of `Clone`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError> {
        Ok(BTreeSet {
            map: self.map.clone_in(alloc)?,
        })
    }

    /// Fallible equivalent of `Clone::clone_from`.
    pub fn clone_from_in(&mut self, source: &Self, alloc: Alloc) -> Result<(), ReserveError> {
        *self = source.clone_in(alloc)?;
        Ok(())
    }
}

impl<T: Ord> BTreeSet<T> {
    /// Fallible equivalent of `Extend`.
    pub fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) -> Result<(), ReserveError> {
        for elem in iter {
            self.insert(elem)?;
        }
        Ok(())
    }

    /// Fallible equivalent of `Extend<&T>` for `Copy` elements.
    pub fn extend_ref<'a, I>(&mut self, iter: I) -> Result<(), ReserveError>
    where
        T: Copy + 'a,
        I: IntoIterator<Item = &'a T>,
    {
        for &elem in iter {
            self.insert(elem)?;
        }
        Ok(())
    }
}

impl<T: Ord + Clone> BTreeSet<T> {
    /// Fallible equivalent of `&self - other`.
    pub fn difference_in(&self, other: &Self, alloc: Alloc) -> Result<Self, ReserveError> {
        Self::from_sorted_iter(self.difference(other).cloned(), alloc)
    }

    /// Fallible equivalent of `&self & other`.
    pub fn intersection_in(&self, other: &Self, alloc: Alloc) -> Result<Self, ReserveError> {
        Self::from_sorted_iter(self.intersection(other).cloned(), alloc)
    }

    /// Fallible equivalent of `&self ^ other`.
    pub fn symmetric_difference_in(
        &self,
        other: &Self,
        alloc: Alloc,
    ) -> Result<Self, ReserveError> {
        Self::from_sorted_iter(self.symmetric_difference(other).cloned(), alloc)
    }

    /// Fallible equivalent of `&self | other`.
    pub fn union_in(&self, other: &Self, alloc: Alloc) -> Result<Self, ReserveError> {
        Self::from_sorted_iter(self.union(other).cloned(), alloc)
    }
}

impl<T> IntoIterator for BTreeSet<T> {
    type Item = T;
    type IntoIter = IntoIter<T>;

    /// Gets an iterator for moving out the `BTreeSet`'s contents in ascending
    /// order.
    fn into_iter(self) -> IntoIter<T> {
        IntoIter {
            iter: self.map.into_iter(),
        }
    }
}

impl<'a, T> IntoIterator for &'a BTreeSet<T> {
    type Item = &'a T;
    type IntoIter = Iter<'a, T>;

    fn into_iter(self) -> Iter<'a, T> {
        self.iter()
    }
}

/// This `struct` is created by the [`extract_if`] method on [`BTreeSet`].
///
/// [`extract_if`]: BTreeSet::extract_if
#[must_use = "iterators are lazy and do nothing unless consumed; \
    use `retain` or `extract_if().for_each(drop)` to remove and discard elements"]
pub struct ExtractIf<'a, T, R, F> {
    pred: F,
    inner: map::ExtractIfInner<'a, T, SetValZST, R>,
    /// The BTreeSet will outlive this iterator, so drop order of `alloc` does
    /// not matter here.
    alloc: Alloc,
}

impl<T, R, F> fmt::Debug for ExtractIf<'_, T, R, F>
where
    T: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtractIf")
            .field("peek", &self.inner.peek().map(|(k, _)| k))
            .finish_non_exhaustive()
    }
}

impl<T, R, F> Iterator for ExtractIf<'_, T, R, F>
where
    T: PartialOrd,
    R: RangeBounds<T>,
    F: FnMut(&T) -> bool,
{
    type Item = T;

    fn next(&mut self) -> Option<T> {
        let pred = &mut self.pred;
        let mut mapped_pred = |k: &T, _v: &mut SetValZST| pred(k);
        self.inner
            .next(&mut mapped_pred, self.alloc)
            .map(|(k, _)| k)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<T, R, F> FusedIterator for ExtractIf<'_, T, R, F>
where
    T: PartialOrd,
    R: RangeBounds<T>,
    F: FnMut(&T) -> bool,
{
}

impl<T> Clone for Iter<'_, T> {
    fn clone(&self) -> Self {
        Iter {
            iter: self.iter.clone(),
        }
    }
}

impl<'a, T> Iterator for Iter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        self.iter.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }

    fn last(mut self) -> Option<&'a T> {
        self.next_back()
    }

    fn min(mut self) -> Option<&'a T>
    where
        &'a T: Ord,
    {
        self.next()
    }

    fn max(mut self) -> Option<&'a T>
    where
        &'a T: Ord,
    {
        self.next_back()
    }
}

impl<'a, T> DoubleEndedIterator for Iter<'a, T> {
    fn next_back(&mut self) -> Option<&'a T> {
        self.iter.next_back()
    }
}

impl<T> ExactSizeIterator for Iter<'_, T> {
    fn len(&self) -> usize {
        self.iter.len()
    }
}

impl<T> FusedIterator for Iter<'_, T> {}

impl<T> Default for Iter<'_, T> {
    /// Creates an empty `btree_set::Iter`.
    fn default() -> Self {
        Iter {
            iter: Default::default(),
        }
    }
}

impl<T> Iterator for IntoIter<T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        self.iter.next().map(|(k, _)| k)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }
}

impl<T> DoubleEndedIterator for IntoIter<T> {
    fn next_back(&mut self) -> Option<T> {
        self.iter.next_back().map(|(k, _)| k)
    }
}

impl<T> ExactSizeIterator for IntoIter<T> {
    fn len(&self) -> usize {
        self.iter.len()
    }
}

impl<T> FusedIterator for IntoIter<T> {}

impl<T> Clone for Range<'_, T> {
    fn clone(&self) -> Self {
        Range {
            iter: self.iter.clone(),
        }
    }
}

impl<'a, T> Iterator for Range<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        self.iter.next().map(|(k, _)| k)
    }

    fn last(mut self) -> Option<&'a T> {
        self.next_back()
    }

    fn min(mut self) -> Option<&'a T>
    where
        &'a T: Ord,
    {
        self.next()
    }

    fn max(mut self) -> Option<&'a T>
    where
        &'a T: Ord,
    {
        self.next_back()
    }
}

impl<'a, T> DoubleEndedIterator for Range<'a, T> {
    fn next_back(&mut self) -> Option<&'a T> {
        self.iter.next_back().map(|(k, _)| k)
    }
}

impl<T> FusedIterator for Range<'_, T> {}

impl<T> Default for Range<'_, T> {
    /// Creates an empty `btree_set::Range`.
    fn default() -> Self {
        Range {
            iter: Default::default(),
        }
    }
}

impl<T> Clone for Difference<'_, T> {
    fn clone(&self) -> Self {
        Difference {
            inner: match &self.inner {
                DifferenceInner::Stitch {
                    self_iter,
                    other_iter,
                } => DifferenceInner::Stitch {
                    self_iter: self_iter.clone(),
                    other_iter: other_iter.clone(),
                },
                DifferenceInner::Search {
                    self_iter,
                    other_set,
                } => DifferenceInner::Search {
                    self_iter: self_iter.clone(),
                    other_set,
                },
                DifferenceInner::Iterate(iter) => DifferenceInner::Iterate(iter.clone()),
            },
        }
    }
}

impl<'a, T: Ord> Iterator for Difference<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        match &mut self.inner {
            DifferenceInner::Stitch {
                self_iter,
                other_iter,
            } => {
                let mut self_next = self_iter.next()?;
                loop {
                    match other_iter
                        .peek()
                        .map_or(Less, |other_next| self_next.cmp(other_next))
                    {
                        Less => return Some(self_next),
                        Equal => {
                            self_next = self_iter.next()?;
                            other_iter.next();
                        }
                        Greater => {
                            other_iter.next();
                        }
                    }
                }
            }
            DifferenceInner::Search {
                self_iter,
                other_set,
            } => loop {
                let self_next = self_iter.next()?;
                if !other_set.contains(&self_next) {
                    return Some(self_next);
                }
            },
            DifferenceInner::Iterate(iter) => iter.next(),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let (self_len, other_len) = match &self.inner {
            DifferenceInner::Stitch {
                self_iter,
                other_iter,
            } => (self_iter.len(), other_iter.len()),
            DifferenceInner::Search {
                self_iter,
                other_set,
            } => (self_iter.len(), other_set.len()),
            DifferenceInner::Iterate(iter) => (iter.len(), 0),
        };
        (self_len.saturating_sub(other_len), Some(self_len))
    }

    fn min(mut self) -> Option<&'a T> {
        self.next()
    }
}

impl<T: Ord> FusedIterator for Difference<'_, T> {}

impl<T> Clone for SymmetricDifference<'_, T> {
    fn clone(&self) -> Self {
        SymmetricDifference(self.0.clone())
    }
}

impl<'a, T: Ord> Iterator for SymmetricDifference<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        loop {
            let (a_next, b_next) = self.0.nexts(Self::Item::cmp);
            if a_next.and(b_next).is_none() {
                return a_next.or(b_next);
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let (a_len, b_len) = self.0.lens();
        (0, Some(a_len.saturating_add(b_len)))
    }

    fn min(mut self) -> Option<&'a T> {
        self.next()
    }
}

impl<T: Ord> FusedIterator for SymmetricDifference<'_, T> {}

impl<T> Clone for Intersection<'_, T> {
    fn clone(&self) -> Self {
        Intersection {
            inner: match &self.inner {
                IntersectionInner::Stitch { a, b } => IntersectionInner::Stitch {
                    a: a.clone(),
                    b: b.clone(),
                },
                IntersectionInner::Search {
                    small_iter,
                    large_set,
                } => IntersectionInner::Search {
                    small_iter: small_iter.clone(),
                    large_set,
                },
                IntersectionInner::Answer(answer) => IntersectionInner::Answer(*answer),
            },
        }
    }
}

impl<'a, T: Ord> Iterator for Intersection<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        match &mut self.inner {
            IntersectionInner::Stitch { a, b } => {
                let mut a_next = a.next()?;
                let mut b_next = b.next()?;
                loop {
                    match a_next.cmp(b_next) {
                        Less => a_next = a.next()?,
                        Greater => b_next = b.next()?,
                        Equal => return Some(a_next),
                    }
                }
            }
            IntersectionInner::Search {
                small_iter,
                large_set,
            } => loop {
                let small_next = small_iter.next()?;
                if large_set.contains(&small_next) {
                    return Some(small_next);
                }
            },
            IntersectionInner::Answer(answer) => answer.take(),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.inner {
            IntersectionInner::Stitch { a, b } => (0, Some(min(a.len(), b.len()))),
            IntersectionInner::Search { small_iter, .. } => (0, Some(small_iter.len())),
            IntersectionInner::Answer(None) => (0, Some(0)),
            IntersectionInner::Answer(Some(_)) => (1, Some(1)),
        }
    }

    fn min(mut self) -> Option<&'a T> {
        self.next()
    }
}

impl<T: Ord> FusedIterator for Intersection<'_, T> {}

impl<T> Clone for Union<'_, T> {
    fn clone(&self) -> Self {
        Union(self.0.clone())
    }
}

impl<'a, T: Ord> Iterator for Union<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        let (a_next, b_next) = self.0.nexts(Self::Item::cmp);
        a_next.or(b_next)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let (a_len, b_len) = self.0.lens();
        (max(a_len, b_len), Some(a_len.saturating_add(b_len)))
    }

    fn min(mut self) -> Option<&'a T> {
        self.next()
    }
}

impl<T: Ord> FusedIterator for Union<'_, T> {}

/// A cursor over a `BTreeSet`.
///
/// A `Cursor` is like an iterator, except that it can freely seek back-and-forth.
///
/// A `Cursor` is created with the [`BTreeSet::lower_bound`] and
/// [`BTreeSet::upper_bound`] methods.
#[derive(Clone)]
pub struct Cursor<'a, K: 'a> {
    inner: map::Cursor<'a, K, SetValZST>,
}

impl<K: Debug> Debug for Cursor<'_, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Cursor")
    }
}

/// A cursor over a `BTreeSet` with editing operations.
///
/// A `CursorMut` is created with the [`BTreeSet::lower_bound_mut`] and
/// [`BTreeSet::upper_bound_mut`] methods.
pub struct CursorMut<'a, K: 'a> {
    inner: map::CursorMut<'a, K, SetValZST>,
}

impl<K: Debug> Debug for CursorMut<'_, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CursorMut")
    }
}

/// A cursor over a `BTreeSet` with editing operations, and which allows
/// mutating elements.
///
/// # Safety
///
/// Since this cursor allows mutating elements, you must ensure that the
/// `BTreeSet` invariants are maintained. Specifically:
///
/// * The newly inserted element must be unique in the tree.
/// * All elements in the tree must remain in sorted order.
pub struct CursorMutKey<'a, K: 'a> {
    inner: map::CursorMutKey<'a, K, SetValZST>,
}

impl<K: Debug> Debug for CursorMutKey<'_, K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CursorMutKey")
    }
}

impl<'a, K> Cursor<'a, K> {
    /// Advances the cursor to the next gap, returning the element that it
    /// moved over.
    pub fn next(&mut self) -> Option<&'a K> {
        self.inner.next().map(|(k, _)| k)
    }

    /// Advances the cursor to the previous gap, returning the element that it
    /// moved over.
    pub fn prev(&mut self) -> Option<&'a K> {
        self.inner.prev().map(|(k, _)| k)
    }

    /// Returns a reference to the next element without moving the cursor.
    pub fn peek_next(&self) -> Option<&'a K> {
        self.inner.peek_next().map(|(k, _)| k)
    }

    /// Returns a reference to the previous element without moving the cursor.
    pub fn peek_prev(&self) -> Option<&'a K> {
        self.inner.peek_prev().map(|(k, _)| k)
    }
}

impl<'a, T> CursorMut<'a, T> {
    /// Advances the cursor to the next gap, returning the element that it
    /// moved over.
    pub fn next(&mut self) -> Option<&T> {
        self.inner.next().map(|(k, _)| k)
    }

    /// Advances the cursor to the previous gap, returning the element that it
    /// moved over.
    pub fn prev(&mut self) -> Option<&T> {
        self.inner.prev().map(|(k, _)| k)
    }

    /// Returns a reference to the next element without moving the cursor.
    pub fn peek_next(&mut self) -> Option<&T> {
        self.inner.peek_next().map(|(k, _)| k)
    }

    /// Returns a reference to the previous element without moving the cursor.
    pub fn peek_prev(&mut self) -> Option<&T> {
        self.inner.peek_prev().map(|(k, _)| k)
    }

    /// Returns a read-only cursor pointing to the same location as the
    /// `CursorMut`.
    pub fn as_cursor(&self) -> Cursor<'_, T> {
        Cursor {
            inner: self.inner.as_cursor(),
        }
    }

    /// Converts the cursor into a [`CursorMutKey`], which allows mutating
    /// elements in the tree.
    ///
    /// # Safety
    ///
    /// Since this cursor allows mutating elements, you must ensure that the
    /// `BTreeSet` invariants are maintained. Specifically:
    ///
    /// * The newly inserted element must be unique in the tree.
    /// * All elements in the tree must remain in sorted order.
    pub unsafe fn with_mutable_key(self) -> CursorMutKey<'a, T> {
        CursorMutKey {
            inner: unsafe { self.inner.with_mutable_key() },
        }
    }
}

impl<'a, T> CursorMutKey<'a, T> {
    /// Advances the cursor to the next gap, returning the element that it
    /// moved over.
    pub fn next(&mut self) -> Option<&mut T> {
        self.inner.next().map(|(k, _)| k)
    }

    /// Advances the cursor to the previous gap, returning the element that it
    /// moved over.
    pub fn prev(&mut self) -> Option<&mut T> {
        self.inner.prev().map(|(k, _)| k)
    }

    /// Returns a reference to the next element without moving the cursor.
    pub fn peek_next(&mut self) -> Option<&mut T> {
        self.inner.peek_next().map(|(k, _)| k)
    }

    /// Returns a reference to the previous element without moving the cursor.
    pub fn peek_prev(&mut self) -> Option<&mut T> {
        self.inner.peek_prev().map(|(k, _)| k)
    }

    /// Returns a read-only cursor pointing to the same location as the
    /// `CursorMutKey`.
    pub fn as_cursor(&self) -> Cursor<'_, T> {
        Cursor {
            inner: self.inner.as_cursor(),
        }
    }
}

impl<'a, T: Ord> CursorMut<'a, T> {
    /// Inserts a new element into the set in the gap that the cursor is
    /// currently pointing to.
    ///
    /// # Safety
    ///
    /// You must ensure that the `BTreeSet` invariants are maintained.
    pub unsafe fn insert_after_unchecked(&mut self, value: T) -> Result<(), ReserveError> {
        unsafe { self.inner.insert_after_unchecked(value, SetValZST) }
    }

    /// Inserts a new element into the set in the gap that the cursor is
    /// currently pointing to.
    ///
    /// # Safety
    ///
    /// You must ensure that the `BTreeSet` invariants are maintained.
    pub unsafe fn insert_before_unchecked(&mut self, value: T) -> Result<(), ReserveError> {
        unsafe { self.inner.insert_before_unchecked(value, SetValZST) }
    }

    /// Inserts a new element into the set in the gap that the cursor is
    /// currently pointing to.
    pub fn insert_after(&mut self, value: T) -> Result<(), InsertError> {
        self.inner.insert_after(value, SetValZST)
    }

    /// Inserts a new element into the set in the gap that the cursor is
    /// currently pointing to.
    pub fn insert_before(&mut self, value: T) -> Result<(), InsertError> {
        self.inner.insert_before(value, SetValZST)
    }

    /// Removes the next element from the `BTreeSet`.
    pub fn remove_next(&mut self) -> Option<T> {
        self.inner.remove_next().map(|(k, _)| k)
    }

    /// Removes the preceding element from the `BTreeSet`.
    pub fn remove_prev(&mut self) -> Option<T> {
        self.inner.remove_prev().map(|(k, _)| k)
    }
}

impl<'a, T: Ord> CursorMutKey<'a, T> {
    /// Inserts a new element into the set in the gap that the cursor is
    /// currently pointing to.
    ///
    /// # Safety
    ///
    /// You must ensure that the `BTreeSet` invariants are maintained.
    pub unsafe fn insert_after_unchecked(&mut self, value: T) -> Result<(), ReserveError> {
        unsafe { self.inner.insert_after_unchecked(value, SetValZST) }
    }

    /// Inserts a new element into the set in the gap that the cursor is
    /// currently pointing to.
    ///
    /// # Safety
    ///
    /// You must ensure that the `BTreeSet` invariants are maintained.
    pub unsafe fn insert_before_unchecked(&mut self, value: T) -> Result<(), ReserveError> {
        unsafe { self.inner.insert_before_unchecked(value, SetValZST) }
    }

    /// Inserts a new element into the set in the gap that the cursor is
    /// currently pointing to.
    pub fn insert_after(&mut self, value: T) -> Result<(), InsertError> {
        self.inner.insert_after(value, SetValZST)
    }

    /// Inserts a new element into the set in the gap that the cursor is
    /// currently pointing to.
    pub fn insert_before(&mut self, value: T) -> Result<(), InsertError> {
        self.inner.insert_before(value, SetValZST)
    }

    /// Removes the next element from the `BTreeSet`.
    pub fn remove_next(&mut self) -> Option<T> {
        self.inner.remove_next().map(|(k, _)| k)
    }

    /// Removes the preceding element from the `BTreeSet`.
    pub fn remove_prev(&mut self) -> Option<T> {
        self.inner.remove_prev().map(|(k, _)| k)
    }
}

impl<T: Ord> BTreeSet<T> {
    /// Hidden hook used by the integration test-suite to verify that the
    /// underlying tree still satisfies every invariant.
    #[doc(hidden)]
    pub fn __check_invariants(&self) {
        self.map.__check_invariants();
    }

    /// Hidden hook exposing the underlying tree height.
    #[doc(hidden)]
    pub fn __height(&self) -> Option<usize> {
        self.map.__height()
    }

    /// Hidden hook exposing the B-tree capacity.
    #[doc(hidden)]
    pub const fn __capacity() -> usize {
        BTreeMap::<T, SetValZST>::__capacity()
    }
}
