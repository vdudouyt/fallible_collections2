//! Fallible port of `std::collections::HashSet` from Rust 1.99.0.
//!
//! The standard library implements `HashSet` as a `HashMap<T, ()>`, which in
//! turn wraps `hashbrown::HashSet`. This port keeps the public API and
//! semantics but implements the set on top of a self-contained open-addressing
//! table (so that it does not depend on a `HashMap` port).
//!
//! # Fallibility
//!
//! Every method that can allocate or reallocate returns
//! [`Result<_, ReserveError>`](crate::Result). This includes:
//!
//! * [`HashSet::insert`], [`HashSet::replace`], [`HashSet::get_or_insert`],
//!   [`HashSet::get_or_insert_with`], [`HashSet::entry`],
//! * [`HashSet::reserve`], [`HashSet::shrink_to_fit`],
//!   [`HashSet::shrink_to`],
//! * [`HashSet::extend`] and [`HashSet::extend_ref`],
//! * [`HashSet::with_capacity_in`],
//!   [`HashSet::with_capacity_and_hasher_in`],
//! * [`HashSet::from_iter_in`], [`HashSet::from_array_in`],
//! * [`HashSet::clone_in`].
//!
//! As required by this crate, constructors take an explicit [`Alloc`] and there
//! is no `new()`; instead use [`HashSet::new_in`]. The infallible
//! `FromIterator`, `Extend`, `From<[T; N]>`, and `Clone` traits are not
//! implemented because they cannot report allocation failure; the inherent
//! `*_in` methods above are their fallible equivalents.
//!
//! # Panics
//!
//! The public API is panic-free. [`HashSet::get_or_insert_with`] reports
//! [`GetOrInsertError::KeyMismatch`] when its closure returns a value that is
//! not equivalent to the queried key; the standard library asserts instead.
//! The internal table helpers contain a few `expect` calls that rely on
//! internally established invariants (an "occupied" slot really is occupied);
//! those paths are unreachable through the safe API and cannot be triggered by
//! user input or by a misbehaving `Hash`/`Eq` implementation.

use core::borrow::Borrow;
use core::fmt;
use core::hash::{BuildHasher, Hash};
use core::iter::{Chain, FusedIterator};

use crate::alloc::Alloc;
use crate::hash::HashTable;
use crate::hash_map::RandomState;
use crate::raw_vec::ReserveError;
use crate::vec::IntoIter as VecIntoIter;

/// Error returned by [`HashSet::get_or_insert_with`].
#[derive(Debug)]
pub enum GetOrInsertError {
    /// The allocator could not provide memory for a new element.
    Reserve(ReserveError),
    /// The value produced by the closure does not compare equal to the query,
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

impl core::error::Error for GetOrInsertError {}

/// A hash set implemented as a hash table with one value per slot.
///
/// See the [module documentation](self) for the fallible API.
pub struct HashSet<T, S = RandomState> {
    table: HashTable<T, S>,
}

////////////////////////////////////////////////////////////////////////////
// Constructors
////////////////////////////////////////////////////////////////////////////

impl<T> HashSet<T, RandomState> {
    /// Creates an empty `HashSet` using `alloc` for all allocations.
    ///
    /// The set is initially created with a capacity of 0, so it will not
    /// allocate until it is first inserted into.
    #[inline]
    #[must_use]
    pub fn new_in(alloc: Alloc) -> Self {
        Self {
            table: HashTable::new_in(RandomState::new(), alloc),
        }
    }

    /// Creates an empty `HashSet` with at least the specified capacity, using
    /// `alloc` for all allocations.
    ///
    /// Returns [`ReserveError::AllocationFailed`] if the allocation fails and
    /// [`ReserveError::CapacityOverflow`] if `capacity` is too large.
    #[inline]
    pub fn with_capacity_in(capacity: usize, alloc: Alloc) -> Result<Self, ReserveError> {
        Self::with_capacity_and_hasher_in(capacity, RandomState::new(), alloc)
    }
}

impl<T, S> HashSet<T, S> {
    /// Creates a new empty hash set which will use `hasher` to hash values and
    /// `alloc` to allocate memory.
    ///
    /// This constructor does not allocate, and is usable in `const` context:
    ///
    /// ```
    /// use core::hash::BuildHasherDefault;
    /// use fallible_collections2::{Alloc, DefaultHasher, HashSet};
    ///
    /// const EMPTY: HashSet<i32, BuildHasherDefault<DefaultHasher>> =
    ///     HashSet::with_hasher_in(BuildHasherDefault::new(), Alloc::SYSTEM);
    /// assert!(EMPTY.is_empty());
    /// ```
    #[inline]
    #[must_use]
    pub const fn with_hasher_in(hasher: S, alloc: Alloc) -> Self {
        Self {
            table: HashTable::new_in(hasher, alloc),
        }
    }

    /// Creates an empty `HashSet` with at least the specified capacity, using
    /// `hasher` to hash values and `alloc` to allocate memory.
    #[inline]
    pub fn with_capacity_and_hasher_in(
        capacity: usize,
        hasher: S,
        alloc: Alloc,
    ) -> Result<Self, ReserveError> {
        Ok(Self {
            table: HashTable::with_capacity_in(capacity, hasher, alloc)?,
        })
    }

    ////////////////////////////////////////////////////////////////////////
    // Basic accessors
    ////////////////////////////////////////////////////////////////////////

    /// Returns the number of elements the set can hold without reallocating.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.table.capacity()
    }

    /// Returns the number of elements in the set.
    #[inline]
    pub fn len(&self) -> usize {
        self.table.len()
    }

    /// Returns `true` if the set contains no elements.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns a reference to the set's [`BuildHasher`].
    #[inline]
    pub fn hasher(&self) -> &S {
        self.table.hasher()
    }

    /// Returns the allocator used by the set.
    #[inline]
    pub fn allocator(&self) -> Alloc {
        self.table.allocator()
    }

    /// An iterator visiting all elements in arbitrary order.
    ///
    /// The iterator element type is `&'a T`.
    #[inline]
    pub fn iter(&self) -> Iter<'_, T> {
        Iter {
            inner: self.table.slots().iter(),
            remaining: self.table.len(),
        }
    }

    ////////////////////////////////////////////////////////////////////////
    // Removal
    ////////////////////////////////////////////////////////////////////////

    /// Clears the set, removing all values while keeping the allocation.
    #[inline]
    pub fn clear(&mut self) {
        self.table.clear();
    }

    /// Clears the set, returning all elements as an iterator.
    ///
    /// If the returned iterator is dropped before being fully consumed, it
    /// drops the remaining elements.
    #[inline]
    pub fn drain(&mut self) -> Drain<'_, T, S> {
        Drain {
            table: &mut self.table,
            index: 0,
        }
    }

    /// Creates an iterator which uses a closure to determine whether an
    /// element should be removed.
    ///
    /// If the closure returns `true`, the element is removed from the set and
    /// yielded. If it returns `false`, or panics, the element remains in the
    /// set and will not be yielded.
    ///
    /// If the returned iterator is not exhausted, the remaining elements are
    /// retained.
    #[inline]
    pub fn extract_if<F>(&mut self, pred: F) -> ExtractIf<'_, T, F, S>
    where
        F: FnMut(&T) -> bool,
    {
        ExtractIf {
            table: &mut self.table,
            pred,
            index: 0,
        }
    }
}

////////////////////////////////////////////////////////////////////////////
// Operations that hash or allocate
////////////////////////////////////////////////////////////////////////////

impl<T, S> HashSet<T, S>
where
    T: Eq + Hash,
    S: BuildHasher,
{
    /// Reserves capacity for at least `additional` more elements.
    pub fn reserve(&mut self, additional: usize) -> Result<(), ReserveError> {
        self.table.reserve(additional)
    }

    /// Shrinks the capacity of the set as much as possible.
    pub fn shrink_to_fit(&mut self) -> Result<(), ReserveError> {
        self.table.shrink_to_fit()
    }

    /// Shrinks the capacity of the set with a lower bound.
    ///
    /// The capacity will remain at least as large as both the length and the
    /// supplied value.
    pub fn shrink_to(&mut self, min_capacity: usize) -> Result<(), ReserveError> {
        self.table.shrink_to(min_capacity)
    }

    /// Retains only the elements specified by the predicate.
    pub fn retain<F>(&mut self, f: F)
    where
        F: FnMut(&T) -> bool,
    {
        self.table.retain(f);
    }

    /// Returns `true` if the set contains a value.
    ///
    /// The value may be any borrowed form of the set's value type, but `Hash`
    /// and `Eq` on the borrowed form must match those for the value type.
    #[inline]
    pub fn contains<Q>(&self, value: &Q) -> bool
    where
        T: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.table.find(value).is_some()
    }

    /// Returns a reference to the value in the set, if any, that is equal to
    /// the given value.
    #[inline]
    pub fn get<Q>(&self, value: &Q) -> Option<&T>
    where
        T: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.table.get(value)
    }

    /// Adds a value to the set.
    ///
    /// Returns whether the value was newly inserted. If the set already
    /// contained an equal value, it is not replaced and `false` is returned.
    #[inline]
    pub fn insert(&mut self, value: T) -> Result<bool, ReserveError> {
        self.table.insert(value)
    }

    /// Adds a value to the set, replacing the existing value, if any, that is
    /// equal to the given one. Returns the replaced value.
    #[inline]
    pub fn replace(&mut self, value: T) -> Result<Option<T>, ReserveError> {
        self.table.replace(value)
    }

    /// Removes a value from the set. Returns whether the value was present.
    #[inline]
    pub fn remove<Q>(&mut self, value: &Q) -> bool
    where
        T: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.table.remove(value).is_some()
    }

    /// Removes and returns the value in the set, if any, that is equal to the
    /// given one.
    #[inline]
    pub fn take<Q>(&mut self, value: &Q) -> Option<T>
    where
        T: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.table.remove(value)
    }

    /// Inserts a value into the set if it is not present, then returns a
    /// reference to the value in the set.
    #[inline]
    pub fn get_or_insert(&mut self, value: T) -> Result<&T, ReserveError> {
        Ok(match self.entry(value)? {
            Entry::Occupied(entry) => entry.into_ref(),
            Entry::Vacant(entry) => entry.insert_entry().into_ref(),
        })
    }

    /// Inserts a value computed from `f` into the set if `value` is not
    /// present, then returns a reference to the value in the set.
    ///
    /// Returns [`GetOrInsertError::KeyMismatch`] if `f(value)` does not compare
    /// equal to `value`; the standard library asserts instead. Inserting a
    /// value that is not equivalent to the query would break the set's
    /// uniqueness invariant, so nothing is inserted in that case.
    pub fn get_or_insert_with<Q, F>(&mut self, value: &Q, f: F) -> Result<&T, GetOrInsertError>
    where
        T: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
        F: FnOnce(&Q) -> T,
    {
        if let Some(index) = self.table.find(value) {
            return Ok(self.table.value_at(index));
        }
        let new_value = f(value);
        if new_value.borrow() != value {
            return Err(GetOrInsertError::KeyMismatch);
        }
        let index = self.table.find_or_reserve::<T>(&new_value)?;
        if self.table.slots()[index].is_none() {
            self.table.insert_at(index, new_value);
        }
        Ok(self.table.value_at(index))
    }

    /// Gets the given value's corresponding entry in the set for in-place
    /// manipulation.
    ///
    /// Unlike the standard library's `entry`, this method is fallible because
    /// a vacant entry reserves room for the new value up front.
    pub fn entry(&mut self, value: T) -> Result<Entry<'_, T, S>, ReserveError> {
        let index = self.table.find_or_reserve(&value)?;
        if self.table.slots()[index].is_some() {
            Ok(Entry::Occupied(OccupiedEntry {
                table: &mut self.table,
                index,
            }))
        } else {
            Ok(Entry::Vacant(VacantEntry {
                table: &mut self.table,
                index,
                value,
            }))
        }
    }

    /// Returns `true` if the set has no elements in common with `other`.
    pub fn is_disjoint(&self, other: &HashSet<T, S>) -> bool {
        self.iter().all(|value| !other.contains(value))
    }

    /// Returns `true` if the set is a subset of `other`.
    pub fn is_subset(&self, other: &HashSet<T, S>) -> bool {
        if self.len() > other.len() {
            return false;
        }
        self.iter().all(|value| other.contains(value))
    }

    /// Returns `true` if the set is a superset of `other`.
    pub fn is_superset(&self, other: &HashSet<T, S>) -> bool {
        other.is_subset(self)
    }

    /// Visits the values representing the difference.
    #[inline]
    pub fn difference<'a>(&'a self, other: &'a HashSet<T, S>) -> Difference<'a, T, S> {
        Difference {
            iter: self.iter(),
            other,
        }
    }

    /// Visits the values representing the symmetric difference.
    #[inline]
    pub fn symmetric_difference<'a>(
        &'a self,
        other: &'a HashSet<T, S>,
    ) -> SymmetricDifference<'a, T, S> {
        SymmetricDifference {
            iter: self.difference(other).chain(other.difference(self)),
        }
    }

    /// Visits the values representing the intersection.
    #[inline]
    pub fn intersection<'a>(&'a self, other: &'a HashSet<T, S>) -> Intersection<'a, T, S> {
        if self.len() <= other.len() {
            Intersection {
                iter: self.iter(),
                other,
            }
        } else {
            Intersection {
                iter: other.iter(),
                other: self,
            }
        }
    }

    /// Visits the values representing the union.
    #[inline]
    pub fn union<'a>(&'a self, other: &'a HashSet<T, S>) -> Union<'a, T, S> {
        if self.len() >= other.len() {
            Union {
                iter: self.iter().chain(other.difference(self)),
            }
        } else {
            Union {
                iter: other.iter().chain(self.difference(other)),
            }
        }
    }

    ////////////////////////////////////////////////////////////////////////
    // Fallible trait replacements
    ////////////////////////////////////////////////////////////////////////

    /// Adds all elements yielded by `iter` to the set.
    ///
    /// This is the fallible replacement for `Extend<T>`. It reserves the
    /// iterator's lower size hint up front, so an exhausted allocator is
    /// reported before any element is inserted.
    pub fn extend<I>(&mut self, iter: I) -> Result<(), ReserveError>
    where
        I: IntoIterator<Item = T>,
    {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        self.reserve(lower)?;
        for value in iter {
            self.insert(value)?;
        }
        Ok(())
    }

    /// Adds clones of the elements yielded by `iter` to the set.
    ///
    /// This is the fallible replacement for `Extend<&'a T>`; use it when the
    /// values are borrowed (`set.extend_ref(&other)`).
    pub fn extend_ref<'a, I>(&mut self, iter: I) -> Result<(), ReserveError>
    where
        T: 'a + Clone,
        I: IntoIterator<Item = &'a T>,
    {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        self.reserve(lower)?;
        for value in iter {
            self.insert(value.clone())?;
        }
        Ok(())
    }
}

impl<T, S> HashSet<T, S>
where
    T: Clone + Eq + Hash,
    S: Clone + BuildHasher,
{
    /// Clones the set, allocating with `alloc`.
    ///
    /// This is the fallible replacement for the `Clone` trait, which cannot
    /// report allocation failure.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError> {
        let mut out = Self::with_capacity_and_hasher_in(self.len(), self.hasher().clone(), alloc)?;
        for value in self {
            out.insert(value.clone())?;
        }
        Ok(out)
    }
}

impl<T> HashSet<T, RandomState>
where
    T: Eq + Hash,
{
    /// Builds a set by consuming an iterator, allocating with `alloc`.
    ///
    /// This is the fallible replacement for `FromIterator`.
    pub fn from_iter_in<I>(iter: I, alloc: Alloc) -> Result<Self, ReserveError>
    where
        I: IntoIterator<Item = T>,
    {
        let mut set = Self::new_in(alloc);
        set.extend(iter)?;
        Ok(set)
    }

    /// Builds a set from an array, allocating with `alloc`.
    ///
    /// This is the fallible replacement for `From<[T; N]>`.
    pub fn from_array_in<const N: usize>(
        array: [T; N],
        alloc: Alloc,
    ) -> Result<Self, ReserveError> {
        Self::from_iter_in(array, alloc)
    }
}

////////////////////////////////////////////////////////////////////////////
// Formatting, comparison, and consuming conversion
////////////////////////////////////////////////////////////////////////////

impl<T: fmt::Debug, S> fmt::Debug for HashSet<T, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.iter()).finish()
    }
}

impl<T, S> PartialEq for HashSet<T, S>
where
    T: Eq + Hash,
    S: BuildHasher,
{
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().all(|value| other.contains(value))
    }
}

impl<T, S> Eq for HashSet<T, S>
where
    T: Eq + Hash,
    S: BuildHasher,
{
}

impl<T, S> IntoIterator for HashSet<T, S> {
    type Item = T;
    type IntoIter = IntoIter<T>;

    fn into_iter(mut self) -> IntoIter<T> {
        let remaining = self.table.len();
        let buckets = self.table.take_buckets();
        IntoIter {
            inner: buckets.into_iter(),
            remaining,
        }
    }
}

impl<'a, T, S> IntoIterator for &'a HashSet<T, S> {
    type Item = &'a T;
    type IntoIter = Iter<'a, T>;

    fn into_iter(self) -> Iter<'a, T> {
        self.iter()
    }
}

////////////////////////////////////////////////////////////////////////////
// Iterators
////////////////////////////////////////////////////////////////////////////

/// An iterator over the items of a [`HashSet`].
///
/// Created by [`HashSet::iter`].
pub struct Iter<'a, T> {
    inner: core::slice::Iter<'a, Option<T>>,
    remaining: usize,
}

impl<'a, T> Iterator for Iter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<&'a T> {
        loop {
            if let Some(value) = self.inner.next()? {
                self.remaining -= 1;
                return Some(value);
            }
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }

    #[inline]
    fn count(self) -> usize {
        self.remaining
    }
}

impl<T> ExactSizeIterator for Iter<'_, T> {
    #[inline]
    fn len(&self) -> usize {
        self.remaining
    }
}

impl<T> FusedIterator for Iter<'_, T> {}

impl<T> Clone for Iter<'_, T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            remaining: self.remaining,
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Iter<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

/// An owning iterator over the items of a [`HashSet`].
///
/// Created by the [`IntoIterator`] implementation for [`HashSet`].
pub struct IntoIter<T> {
    inner: VecIntoIter<Option<T>>,
    remaining: usize,
}

impl<T> Iterator for IntoIter<T> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        loop {
            if let Some(value) = self.inner.next()? {
                self.remaining -= 1;
                return Some(value);
            }
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }

    #[inline]
    fn count(self) -> usize {
        self.remaining
    }
}

impl<T> ExactSizeIterator for IntoIter<T> {
    #[inline]
    fn len(&self) -> usize {
        self.remaining
    }
}

impl<T> FusedIterator for IntoIter<T> {}

impl<T: fmt::Debug> fmt::Debug for IntoIter<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut list = f.debug_list();
        for value in self.inner.as_slice().iter().flatten() {
            list.entry(value);
        }
        list.finish()
    }
}

/// A draining iterator over the items of a [`HashSet`].
///
/// Created by [`HashSet::drain`]. Dropping the iterator drops any remaining
/// elements and leaves the set empty.
pub struct Drain<'a, T, S> {
    table: &'a mut HashTable<T, S>,
    index: usize,
}

impl<T, S> Iterator for Drain<'_, T, S> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        while self.index < self.table.slots().len() {
            let index = self.index;
            self.index += 1;
            if let Some(value) = self.table.take_slot(index) {
                return Some(value);
            }
        }
        None
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.table.len(), Some(self.table.len()))
    }
}

impl<T, S> ExactSizeIterator for Drain<'_, T, S> {
    #[inline]
    fn len(&self) -> usize {
        self.table.len()
    }
}

impl<T, S> FusedIterator for Drain<'_, T, S> {}

impl<T, S> Drop for Drain<'_, T, S> {
    fn drop(&mut self) {
        self.table.clear();
    }
}

impl<T: fmt::Debug, S> fmt::Debug for Drain<'_, T, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let entries = self.table.slots()[self.index..]
            .iter()
            .filter_map(|slot| slot.as_ref());
        f.debug_list().entries(entries).finish()
    }
}

/// A draining, filtering iterator over the items of a [`HashSet`].
///
/// Created by [`HashSet::extract_if`]. If the iterator is dropped before being
/// exhausted, the remaining elements are retained in the set.
#[must_use = "iterators are lazy and do nothing unless consumed; \
    use `retain` to remove and discard elements"]
pub struct ExtractIf<'a, T, F, S> {
    table: &'a mut HashTable<T, S>,
    pred: F,
    index: usize,
}

impl<T, F, S> Iterator for ExtractIf<'_, T, F, S>
where
    T: Hash + Eq,
    S: BuildHasher,
    F: FnMut(&T) -> bool,
{
    type Item = T;

    fn next(&mut self) -> Option<T> {
        while self.index < self.table.slots().len() {
            let index = self.index;
            let remove = match &self.table.slots()[index] {
                Some(value) => (self.pred)(value),
                None => {
                    self.index += 1;
                    continue;
                }
            };
            if remove {
                let value = match self.table.take_slot(index) {
                    Some(value) => value,
                    // The slot was just observed to be occupied above; this
                    // arm is unreachable but keeps the iterator panic-free.
                    None => {
                        self.index += 1;
                        continue;
                    }
                };
                // Remove the hole so that lookups for later elements in the
                // probe sequence continue to work. Backward shifting may move
                // an unvisited element into this slot, so do not advance.
                self.table.backshift(index);
                return Some(value);
            }
            self.index += 1;
        }
        None
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.table.len()))
    }
}

impl<T, F, S> FusedIterator for ExtractIf<'_, T, F, S>
where
    T: Hash + Eq,
    S: BuildHasher,
    F: FnMut(&T) -> bool,
{
}

impl<T: fmt::Debug, F, S> fmt::Debug for ExtractIf<'_, T, F, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let entries = self.table.slots().iter().filter_map(|slot| slot.as_ref());
        f.debug_list().entries(entries).finish()
    }
}

////////////////////////////////////////////////////////////////////////////
// Set-operation iterators
////////////////////////////////////////////////////////////////////////////

/// A lazy iterator producing elements in the difference of [`HashSet`]s.
pub struct Difference<'a, T, S> {
    iter: Iter<'a, T>,
    other: &'a HashSet<T, S>,
}

impl<'a, T, S> Iterator for Difference<'a, T, S>
where
    T: Eq + Hash,
    S: BuildHasher,
{
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let value = self.iter.next()?;
            if !self.other.contains(value) {
                return Some(value);
            }
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let (_, upper) = self.iter.size_hint();
        (0, upper)
    }
}

impl<T, S> FusedIterator for Difference<'_, T, S>
where
    T: Eq + Hash,
    S: BuildHasher,
{
}

impl<T, S> Clone for Difference<'_, T, S> {
    fn clone(&self) -> Self {
        Self {
            iter: self.iter.clone(),
            other: self.other,
        }
    }
}

impl<T, S> fmt::Debug for Difference<'_, T, S>
where
    T: fmt::Debug + Eq + Hash,
    S: BuildHasher,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

/// A lazy iterator producing elements in the intersection of [`HashSet`]s.
pub struct Intersection<'a, T, S> {
    iter: Iter<'a, T>,
    other: &'a HashSet<T, S>,
}

impl<'a, T, S> Iterator for Intersection<'a, T, S>
where
    T: Eq + Hash,
    S: BuildHasher,
{
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let value = self.iter.next()?;
            if self.other.contains(value) {
                return Some(value);
            }
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let (_, upper) = self.iter.size_hint();
        (0, upper)
    }
}

impl<T, S> FusedIterator for Intersection<'_, T, S>
where
    T: Eq + Hash,
    S: BuildHasher,
{
}

impl<T, S> Clone for Intersection<'_, T, S> {
    fn clone(&self) -> Self {
        Self {
            iter: self.iter.clone(),
            other: self.other,
        }
    }
}

impl<T, S> fmt::Debug for Intersection<'_, T, S>
where
    T: fmt::Debug + Eq + Hash,
    S: BuildHasher,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

/// A lazy iterator producing elements in the symmetric difference of
/// [`HashSet`]s.
pub struct SymmetricDifference<'a, T, S> {
    iter: Chain<Difference<'a, T, S>, Difference<'a, T, S>>,
}

impl<'a, T, S> Iterator for SymmetricDifference<'a, T, S>
where
    T: Eq + Hash,
    S: BuildHasher,
{
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        self.iter.next()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }
}

impl<T, S> FusedIterator for SymmetricDifference<'_, T, S>
where
    T: Eq + Hash,
    S: BuildHasher,
{
}

impl<T, S> Clone for SymmetricDifference<'_, T, S> {
    fn clone(&self) -> Self {
        Self {
            iter: self.iter.clone(),
        }
    }
}

impl<T, S> fmt::Debug for SymmetricDifference<'_, T, S>
where
    T: fmt::Debug + Eq + Hash,
    S: BuildHasher,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

/// A lazy iterator producing elements in the union of [`HashSet`]s.
pub struct Union<'a, T, S> {
    iter: Chain<Iter<'a, T>, Difference<'a, T, S>>,
}

impl<'a, T, S> Iterator for Union<'a, T, S>
where
    T: Eq + Hash,
    S: BuildHasher,
{
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        self.iter.next()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }

    #[inline]
    fn count(self) -> usize {
        self.iter.count()
    }
}

impl<T, S> FusedIterator for Union<'_, T, S>
where
    T: Eq + Hash,
    S: BuildHasher,
{
}

impl<T, S> Clone for Union<'_, T, S> {
    fn clone(&self) -> Self {
        Self {
            iter: self.iter.clone(),
        }
    }
}

impl<T, S> fmt::Debug for Union<'_, T, S>
where
    T: fmt::Debug + Eq + Hash,
    S: BuildHasher,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

////////////////////////////////////////////////////////////////////////////
// Entry API
////////////////////////////////////////////////////////////////////////////

/// A view into a single entry in a set, which may either be vacant or
/// occupied.
///
/// Constructed from [`HashSet::entry`].
pub enum Entry<'a, T, S> {
    /// An occupied entry.
    Occupied(OccupiedEntry<'a, T, S>),
    /// A vacant entry.
    Vacant(VacantEntry<'a, T, S>),
}

impl<T: fmt::Debug, S> fmt::Debug for Entry<'_, T, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Entry::Vacant(entry) => f.debug_tuple("Entry").field(entry).finish(),
            Entry::Occupied(entry) => f.debug_tuple("Entry").field(entry).finish(),
        }
    }
}

impl<'a, T, S> Entry<'a, T, S>
where
    T: Hash,
    S: BuildHasher,
{
    /// Sets the value of the entry and returns an occupied entry.
    pub fn insert(self) -> OccupiedEntry<'a, T, S> {
        match self {
            Entry::Occupied(entry) => entry,
            Entry::Vacant(entry) => entry.insert_entry(),
        }
    }

    /// Ensures a value is in the entry, inserting it if the entry was vacant.
    pub fn or_insert(self) {
        if let Entry::Vacant(entry) = self {
            entry.insert();
        }
    }

    /// Returns a reference to this entry's value.
    pub fn get(&self) -> &T {
        match self {
            Entry::Occupied(entry) => entry.get(),
            Entry::Vacant(entry) => entry.get(),
        }
    }
}

/// A view into an occupied entry in a [`HashSet`].
pub struct OccupiedEntry<'a, T, S> {
    table: &'a mut HashTable<T, S>,
    index: usize,
}

impl<T: fmt::Debug, S> fmt::Debug for OccupiedEntry<'_, T, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OccupiedEntry")
            .field("value", self.get())
            .finish()
    }
}

impl<'a, T, S> OccupiedEntry<'a, T, S> {
    /// Gets a reference to the value in the entry.
    pub fn get(&self) -> &T {
        self.table.value_at(self.index)
    }

    /// Converts the entry into a reference to the value in the set.
    pub fn into_ref(self) -> &'a T {
        let table: &'a HashTable<T, S> = self.table;
        table.value_at(self.index)
    }

    /// Takes the value out of the entry and returns it.
    ///
    /// Keeps the allocated memory for reuse.
    pub fn remove(self) -> T
    where
        T: Hash + Eq,
        S: BuildHasher,
    {
        self.table.remove_index(self.index)
    }
}

/// A view into a vacant entry in a [`HashSet`].
pub struct VacantEntry<'a, T, S> {
    table: &'a mut HashTable<T, S>,
    index: usize,
    value: T,
}

impl<T: fmt::Debug, S> fmt::Debug for VacantEntry<'_, T, S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("VacantEntry").field(&self.value).finish()
    }
}

impl<'a, T, S> VacantEntry<'a, T, S> {
    /// Gets a reference to the value that would be used when inserting
    /// through this entry.
    pub fn get(&self) -> &T {
        &self.value
    }

    /// Takes ownership of the value.
    pub fn into_value(self) -> T {
        self.value
    }

    /// Inserts the entry's value into the set.
    pub fn insert(self)
    where
        T: Hash,
        S: BuildHasher,
    {
        self.insert_entry();
    }

    fn insert_entry(self) -> OccupiedEntry<'a, T, S>
    where
        T: Hash,
        S: BuildHasher,
    {
        let Self {
            table,
            index,
            value,
        } = self;
        table.insert_at(index, value);
        OccupiedEntry { table, index }
    }
}
