//! Internal hash-table machinery for the fallible [`HashSet`](crate::HashSet).
//!
//! The standard library's `HashSet` is a thin wrapper over `HashMap`, which is
//! itself a wrapper over the `hashbrown` crate's Swiss-table implementation.
//! This port keeps the same public semantics but replaces the Swiss table with
//! a small, self-contained open-addressing table:
//!
//! * buckets are stored in a [`Vec<Option<T>>`](crate::Vec),
//! * collisions are resolved with linear probing,
//! * deletion uses backward-shift deletion (there are no tombstones),
//! * the maximum load factor is 7/8 for tables of 16 or more buckets, and one
//!   slot is always kept empty for smaller tables (matching `hashbrown`).
//!
//! Storing slots as `Option<T>` means that all element lifetime management is
//! handled by the already-tested fallible `Vec`, so this module contains no
//! unsafe code. Allocation is always fallible and reported through
//! [`ReserveError`].

use core::borrow::Borrow;
use core::fmt;
use core::hash::{BuildHasher, Hash, Hasher};
use core::mem;
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::alloc::Alloc;
use crate::raw_vec::ReserveError;
use crate::vec::Vec;

/// A `Hasher` with a seeded FNV-1a core and a final avalanche mix.
///
/// This is the hasher used by [`RandomState`]. It is *not* SipHash and is not
/// intended to be collision-resistant against adversarial input; see the
/// documentation of [`RandomState`].
#[derive(Clone, Copy)]
pub struct DefaultHasher {
    state: u64,
}

impl DefaultHasher {
    /// Creates a hasher with the default (unseeded) state.
    pub const fn new() -> Self {
        Self {
            state: 0xcbf2_9ce4_8422_2325,
        }
    }

    /// Creates a hasher initialized with `seed`.
    pub const fn with_seed(seed: u64) -> Self {
        Self { state: seed }
    }
}

impl Default for DefaultHasher {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for DefaultHasher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DefaultHasher").finish_non_exhaustive()
    }
}

impl Hasher for DefaultHasher {
    #[inline]
    fn finish(&self) -> u64 {
        // MurmurHash3 finalizer: spreads FNV's weak high bits.
        let mut x = self.state;
        x ^= x >> 33;
        x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
        x ^= x >> 33;
        x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        x ^= x >> 33;
        x
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        // FNV-1a. Multiple `write` calls concatenate, as `Hasher` requires.
        let mut state = self.state;
        for &byte in bytes {
            state ^= u64::from(byte);
            state = state.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.state = state;
    }
}

/// The default [`BuildHasher`] used by [`HashSet`](crate::HashSet).
///
/// # Deviation from the standard library
///
/// `std::collections::hash_map::RandomState` seeds itself from the operating
/// system's random source, which is unavailable in this `no_std` crate. This
/// port instead derives a per-instance seed from a process-global counter and
/// an address. The resulting hasher is well distributed for the collection's
/// own tests and ordinary use, but it is **not** resistant to hash-flooding
/// denial-of-service attacks. Users who care about that should supply their
/// own `BuildHasher` via [`HashSet::with_hasher_in`](crate::HashSet::with_hasher_in).
#[derive(Clone, Copy)]
pub struct RandomState {
    seed: u64,
}

impl RandomState {
    /// Creates a new `RandomState` with a per-instance seed.
    #[inline]
    pub fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let seq = COUNTER.fetch_add(0x9e37_79b9, Ordering::Relaxed) as u64;
        let address = &COUNTER as *const AtomicUsize as usize as u64;
        let seed = seq.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(17)
            ^ address
            ^ 0xcbf2_9ce4_8422_2325;
        // A zero state would make every FNV step start from zero and collapse
        // all inputs to the same hash; keep the seed non-zero.
        Self { seed: seed | 1 }
    }
}

impl Default for RandomState {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for RandomState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RandomState").finish_non_exhaustive()
    }
}

impl BuildHasher for RandomState {
    type Hasher = DefaultHasher;

    #[inline]
    fn build_hasher(&self) -> DefaultHasher {
        DefaultHasher::with_seed(self.seed)
    }
}

/// Effective capacity of a table with `buckets` buckets.
///
/// Small tables (fewer than 16 buckets) keep one slot empty so that lookups
/// for absent keys always terminate; larger tables keep 1/8 of the slots
/// empty. This mirrors `hashbrown`'s `bucket_mask_to_capacity`.
#[inline]
pub(crate) fn capacity_for_buckets(buckets: usize) -> usize {
    if buckets < 16 {
        buckets.saturating_sub(1)
    } else {
        (buckets / 8) * 7
    }
}

/// Smallest power-of-two bucket count that can hold `capacity` elements.
///
/// Returns `None` when the bucket count would overflow `usize`.
#[inline]
pub(crate) fn buckets_for_capacity(capacity: usize) -> Option<usize> {
    if capacity == 0 {
        return Some(0);
    }
    let mut buckets = 4;
    while capacity_for_buckets(buckets) < capacity {
        buckets = buckets.checked_mul(2)?;
    }
    Some(buckets)
}

/// An open-addressing hash table storing one value per key.
pub(crate) struct HashTable<T, S> {
    /// Always contains exactly `bucket_count` entries, a power of two (or is
    /// empty).
    buckets: Vec<Option<T>>,
    len: usize,
    hasher: S,
    alloc: Alloc,
}

impl<T, S> HashTable<T, S> {
    pub(crate) const fn new_in(hasher: S, alloc: Alloc) -> Self {
        Self {
            buckets: Vec::new_in(alloc),
            len: 0,
            hasher,
            alloc,
        }
    }

    pub(crate) fn with_capacity_in(
        capacity: usize,
        hasher: S,
        alloc: Alloc,
    ) -> Result<Self, ReserveError> {
        let bucket_count = buckets_for_capacity(capacity).ok_or(ReserveError::CapacityOverflow)?;
        let mut buckets = Vec::with_capacity_in(bucket_count, alloc)?;
        buckets.resize_with(bucket_count, || None)?;
        Ok(Self {
            buckets,
            len: 0,
            hasher,
            alloc,
        })
    }

    #[inline]
    pub(crate) const fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub(crate) fn capacity(&self) -> usize {
        capacity_for_buckets(self.buckets.len())
    }

    #[inline]
    pub(crate) const fn allocator(&self) -> Alloc {
        self.alloc
    }

    #[inline]
    pub(crate) const fn hasher(&self) -> &S {
        &self.hasher
    }

    #[inline]
    pub(crate) fn slots(&self) -> &[Option<T>] {
        self.buckets.as_slice()
    }

    /// Returns a reference to the value at slot `index`, which must be full.
    #[inline]
    pub(crate) fn value_at(&self, index: usize) -> &T {
        self.buckets[index].as_ref().expect("slot is occupied")
    }

    /// Drops every element while keeping the allocation.
    pub(crate) fn clear(&mut self) {
        for slot in self.buckets.as_mut_slice() {
            *slot = None;
        }
        self.len = 0;
    }

    /// Takes the value out of `index`, if any, updating the element count.
    #[inline]
    pub(crate) fn take_slot(&mut self, index: usize) -> Option<T> {
        let value = self.buckets[index].take();
        if value.is_some() {
            self.len -= 1;
        }
        value
    }

    /// Moves the bucket array out, replacing it with an empty one. The table
    /// is left empty.
    pub(crate) fn take_buckets(&mut self) -> Vec<Option<T>> {
        self.len = 0;
        mem::replace(&mut self.buckets, Vec::new_in(self.alloc))
    }

    /// Inserts `value` into a slot previously returned by
    /// [`find_or_reserve`](Self::find_or_reserve) that was empty.
    pub(crate) fn insert_at(&mut self, index: usize, value: T) {
        debug_assert!(self.buckets[index].is_none());
        self.buckets[index] = Some(value);
        self.len += 1;
    }
}

impl<T: Hash + Eq, S: BuildHasher> HashTable<T, S> {
    /// Replaces the contents with a fresh, empty table of `bucket_count`
    /// buckets, moving all existing values into it.
    ///
    /// The new allocation is made before any old element is touched, so a
    /// failed allocation leaves the table completely unchanged.
    fn rehash(&mut self, bucket_count: usize) -> Result<(), ReserveError> {
        let mut new_buckets = Vec::with_capacity_in(bucket_count, self.alloc)?;
        new_buckets.resize_with(bucket_count, || None)?;

        let old_buckets = mem::replace(&mut self.buckets, new_buckets);
        for value in old_buckets.into_iter().flatten() {
            let index = self.find_empty_index(&value);
            self.buckets[index] = Some(value);
        }
        debug_assert_eq!(
            self.len,
            self.buckets.iter().filter(|slot| slot.is_some()).count()
        );
        Ok(())
    }

    #[inline]
    fn grow(&mut self) -> Result<(), ReserveError> {
        let needed = self
            .len
            .checked_add(1)
            .ok_or(ReserveError::CapacityOverflow)?;
        let bucket_count = buckets_for_capacity(needed).ok_or(ReserveError::CapacityOverflow)?;
        self.rehash(bucket_count)
    }

    pub(crate) fn reserve(&mut self, additional: usize) -> Result<(), ReserveError> {
        let needed = self
            .len
            .checked_add(additional)
            .ok_or(ReserveError::CapacityOverflow)?;
        if needed <= self.capacity() {
            return Ok(());
        }
        let bucket_count = buckets_for_capacity(needed).ok_or(ReserveError::CapacityOverflow)?;
        self.rehash(bucket_count)
    }

    pub(crate) fn shrink_to_fit(&mut self) -> Result<(), ReserveError> {
        self.shrink_to(self.len)
    }

    pub(crate) fn shrink_to(&mut self, min_capacity: usize) -> Result<(), ReserveError> {
        let target = core::cmp::max(self.len, min_capacity);
        let bucket_count = buckets_for_capacity(target).ok_or(ReserveError::CapacityOverflow)?;
        if bucket_count >= self.buckets.len() {
            return Ok(());
        }
        self.rehash(bucket_count)
    }

    #[inline]
    fn hash_of<Q: Hash + ?Sized>(&self, value: &Q) -> u64 {
        self.hasher.hash_one(value)
    }

    /// Finds the slot containing a value equal to `value`.
    pub(crate) fn find<Q>(&self, value: &Q) -> Option<usize>
    where
        T: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        if self.buckets.is_empty() {
            return None;
        }
        let mask = self.buckets.len() - 1;
        let mut index = self.hash_of(value) as usize & mask;
        loop {
            match &self.buckets[index] {
                None => return None,
                Some(existing) if existing.borrow() == value => return Some(index),
                Some(_) => {}
            }
            index = (index + 1) & mask;
        }
    }

    /// Finds the first empty slot in `value`'s probe sequence.
    ///
    /// The caller must have checked that `value` is absent and that the table
    /// has at least one empty slot.
    fn find_empty_index<Q>(&self, value: &Q) -> usize
    where
        T: Borrow<Q>,
        Q: Hash + ?Sized,
    {
        let mask = self.buckets.len() - 1;
        let mut index = self.hash_of(value) as usize & mask;
        loop {
            if self.buckets[index].is_none() {
                return index;
            }
            index = (index + 1) & mask;
        }
    }

    /// Returns the slot of an equal value if present, otherwise reserves room
    /// for one more element and returns the slot where it should be inserted.
    pub(crate) fn find_or_reserve<Q>(&mut self, value: &Q) -> Result<usize, ReserveError>
    where
        T: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        if let Some(index) = self.find(value) {
            return Ok(index);
        }
        if self.len == self.capacity() {
            self.grow()?;
        }
        Ok(self.find_empty_index(value))
    }

    pub(crate) fn insert(&mut self, value: T) -> Result<bool, ReserveError> {
        let index = self.find_or_reserve(&value)?;
        if self.buckets[index].is_some() {
            return Ok(false);
        }
        self.insert_at(index, value);
        Ok(true)
    }

    pub(crate) fn replace(&mut self, value: T) -> Result<Option<T>, ReserveError> {
        let index = self.find_or_reserve(&value)?;
        match &mut self.buckets[index] {
            Some(existing) => Ok(Some(mem::replace(existing, value))),
            None => {
                self.insert_at(index, value);
                Ok(None)
            }
        }
    }

    pub(crate) fn get<Q>(&self, value: &Q) -> Option<&T>
    where
        T: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.find(value).map(|index| self.value_at(index))
    }

    /// Removes and returns the value equal to `value`, if any.
    pub(crate) fn remove<Q>(&mut self, value: &Q) -> Option<T>
    where
        T: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let index = self.find(value)?;
        Some(self.remove_index(index))
    }

    /// Removes the value at `index`, then repairs the probe sequence with
    /// backward-shift deletion.
    pub(crate) fn remove_index(&mut self, index: usize) -> T {
        let value = self.buckets[index]
            .take()
            .expect("remove_index called on an empty slot");
        self.len -= 1;
        self.backshift(index);
        value
    }

    pub(crate) fn backshift(&mut self, hole: usize) {
        let mask = self.buckets.len() - 1;
        let mut hole = hole;
        let mut index = (hole + 1) & mask;
        loop {
            let home = match &self.buckets[index] {
                None => break,
                Some(value) => self.hash_of(value) as usize & mask,
            };
            if can_move_back(hole, home, index) {
                let moved = self.buckets[index]
                    .take()
                    .expect("slot was checked to be occupied");
                self.buckets[hole] = Some(moved);
                hole = index;
            }
            index = (index + 1) & mask;
        }
        debug_assert!(self.buckets[hole].is_none());
    }

    pub(crate) fn retain<F>(&mut self, mut f: F)
    where
        F: FnMut(&T) -> bool,
    {
        let mut index = 0;
        while index < self.buckets.len() {
            let keep = match &self.buckets[index] {
                Some(value) => f(value),
                None => {
                    index += 1;
                    continue;
                }
            };
            if keep {
                index += 1;
            } else {
                // Backward shifting may move an unvisited element into this
                // slot, so do not advance.
                drop(self.remove_index(index));
            }
        }
    }
}

/// Whether the entry at `index` can be moved into the empty `hole` without
/// breaking its probe sequence.
#[inline]
fn can_move_back(hole: usize, home: usize, index: usize) -> bool {
    // `hole` must lie on the cyclic probe interval `[home, index)`.
    if home <= index {
        home <= hole && hole < index
    } else {
        hole >= home || hole < index
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_table_matches_hashbrown() {
        assert_eq!(capacity_for_buckets(0), 0);
        assert_eq!(capacity_for_buckets(4), 3);
        assert_eq!(capacity_for_buckets(8), 7);
        assert_eq!(capacity_for_buckets(16), 14);
        assert_eq!(capacity_for_buckets(32), 28);
        assert_eq!(buckets_for_capacity(0), Some(0));
        assert_eq!(buckets_for_capacity(1), Some(4));
        assert_eq!(buckets_for_capacity(3), Some(4));
        assert_eq!(buckets_for_capacity(4), Some(8));
        assert_eq!(buckets_for_capacity(14), Some(16));
        assert_eq!(buckets_for_capacity(15), Some(32));
        assert_eq!(buckets_for_capacity(usize::MAX), None);
    }

    #[test]
    fn can_move_back_conditions() {
        // hole < index
        assert!(can_move_back(1, 1, 3));
        assert!(can_move_back(1, 0, 3));
        assert!(!can_move_back(1, 2, 3));
        assert!(!can_move_back(1, 3, 3));
        // home > index means the probe sequence wrapped around.
        assert!(can_move_back(6, 5, 3));
        assert!(!can_move_back(6, 0, 3));
        assert!(!can_move_back(6, 7, 3));
        assert!(!can_move_back(6, 3, 3));
        // hole > index (hole was reached after wrapping)
        assert!(can_move_back(6, 6, 3));
        assert!(!can_move_back(6, 0, 0));
    }
}
