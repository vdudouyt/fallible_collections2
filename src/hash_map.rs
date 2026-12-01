//! Fallible port of `std::collections::HashMap` from Rust 1.99.0.
//!
//! The storage is the exact hashbrown SwissTable implementation embedded in
//! `src/hashbrown` (the version pinned by Rust 1.99.0), rewired to the
//! size-only [`Alloc`] through an `allocator-api2` adapter. Every operation
//! that can allocate or reallocate returns [`ReserveError`]:
//!
//! * [`HashMap::reserve`], [`HashMap::shrink_to_fit`], [`HashMap::shrink_to`],
//!   [`HashMap::insert`], [`HashMap::extend`], [`HashMap::clone_in`], and
//!   [`HashMap::from_iter_in`] are fallible.
//! * The entry API reserves eagerly in [`HashMap::entry`], so `entry` itself
//!   is fallible. Once an entry exists, its methods are infallible.
//!
//! There are no `new`/`with_capacity` constructors that hide an allocator;
//! use [`HashMap::new_in`], [`HashMap::with_capacity_in`],
//! [`HashMap::with_hasher_in`], or [`HashMap::with_capacity_and_hasher_in`].
//!
//! # Panics
//!
//! This wrapper is panic-free: it does not use `Index`/`IndexMut` (use
//! [`HashMap::get`], which returns `Option`), and operations that the standard
//! library documents as panicking report a [`Result`] instead. For example,
//! [`HashMap::get_disjoint_mut`] returns [`GetDisjointMutError::OverlappingKeys`]
//! rather than panicking when two query keys are equal.
//!
//! The vendored `hashbrown` implementation contains internal invariant
//! `panic!`/`unreachable!`/`assert!` sites that are only reachable if the
//! table's own invariants are broken. Those are third-party internals and are
//! out of scope for this port; non-panicking behavior is guaranteed for the
//! inputs accepted by the safe wrapper API.

use core::borrow::Borrow;
use core::fmt;
use core::hash::{BuildHasher, Hash};

use crate::hashbrown::TryReserveError as HashbrownReserveError;
use crate::hashbrown::hash_map as base;

use crate::alloc::Alloc;
use crate::raw_vec::ReserveError;

/// Re-export of hashbrown's default (foldhash-based) hash builder, which is
/// used as the default hasher for [`HashMap`].
pub use crate::hashbrown::DefaultHashBuilder;

/// A deterministic hasher equivalent in role to `std::hash::DefaultHasher`.
///
/// `std`'s type is SipHash-1-3; this port uses a small FNV-1a implementation
/// so that it is usable from `no_std` without pulling in the standard
/// library's random seeding machinery. It is only used when a caller
/// explicitly asks for [`core::hash::BuildHasherDefault`]`<DefaultHasher>`.
#[derive(Clone, Debug, Default)]
pub struct DefaultHasher(u64);

impl DefaultHasher {
    /// Creates a new deterministic hasher.
    #[inline]
    pub const fn new() -> Self {
        Self(0)
    }
}

impl core::hash::Hasher for DefaultHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut hash = if self.0 == 0 {
            0xcbf2_9ce4_8422_2325
        } else {
            self.0
        };
        for &byte in bytes {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.0 = hash;
    }
}

/// A random hasher builder, equivalent in spirit to `std::hash::RandomState`.
///
/// It is a thin wrapper around [`DefaultHashBuilder`] that additionally
/// provides the familiar [`RandomState::new`] constructor.
///
/// # Hash-flooding (HashDoS)
///
/// Unlike `std::hash::RandomState` (SipHash-1-3 with OS entropy), the
/// underlying foldhash seed is derived without an OS entropy source, so on a
/// `no_std` target without address-space randomization it can be **fully
/// deterministic for a given binary**. An attacker who can observe hash values
/// (or guess the seed) and controls map keys can then engineer hash
/// collisions, degrading lookups to O(n²) probing — a denial-of-service
/// vector, though not a memory-safety issue.
///
/// When keys are attacker-controlled and the target lacks ASLR, prefer an
/// explicitly keyed hasher, e.g. `HashMap<K, V, BuildHasherDefault<SipHasher>>`
/// from `core::hash` or another keyed `BuildHasher` of your choice.
#[derive(Clone, Debug, Default)]
pub struct RandomState(DefaultHashBuilder);

impl RandomState {
    /// Creates a new random hasher builder.
    #[inline]
    pub fn new() -> Self {
        Self(DefaultHashBuilder::default())
    }
}

impl BuildHasher for RandomState {
    type Hasher = <DefaultHashBuilder as BuildHasher>::Hasher;

    #[inline]
    fn build_hasher(&self) -> Self::Hasher {
        self.0.build_hasher()
    }
}

#[inline]
fn reserve_error(error: HashbrownReserveError) -> ReserveError {
    match error {
        HashbrownReserveError::CapacityOverflow => ReserveError::CapacityOverflow,
        HashbrownReserveError::AllocError { .. } => ReserveError::AllocationFailed,
    }
}

/// Error returned by [`HashMap::get_disjoint_mut`].
///
/// The standard library and `hashbrown` panic when the supplied keys are not
/// disjoint; this crate reports the condition instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GetDisjointMutError {
    /// Two or more of the supplied keys compare equal, so handing out mutable
    /// references to all of them would create aliasing references.
    OverlappingKeys,
}

impl fmt::Display for GetDisjointMutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GetDisjointMutError::OverlappingKeys => {
                f.write_str("keys passed to get_disjoint_mut are overlapping")
            }
        }
    }
}

impl core::error::Error for GetDisjointMutError {}

/// A hash map implemented with quadratic probing and SIMD lookup.
///
/// The API mirrors `std::collections::HashMap`, except that allocating
/// operations are fallible and require an explicit [`Alloc`].
pub struct HashMap<K, V, S = RandomState> {
    base: base::HashMap<K, V, S, Alloc>,
}

//////////////////////////////////////////////////////////////////////////////
// Constructors
//////////////////////////////////////////////////////////////////////////////

impl<K, V> HashMap<K, V, RandomState> {
    /// Creates an empty `HashMap` using the given allocator.
    #[inline]
    pub fn new_in(alloc: Alloc) -> Self {
        Self::with_hasher_in(RandomState::new(), alloc)
    }

    /// Creates an empty `HashMap` with at least the specified capacity, using
    /// the given allocator.
    #[inline]
    pub fn with_capacity_in(capacity: usize, alloc: Alloc) -> Result<Self, ReserveError>
    where
        K: Eq + Hash,
    {
        Self::with_capacity_and_hasher_in(capacity, RandomState::new(), alloc)
    }

    /// Builds a map by consuming an iterator, allocating with `alloc`.
    pub fn from_iter_in<I>(iter: I, alloc: Alloc) -> Result<Self, ReserveError>
    where
        K: Eq + Hash,
        I: IntoIterator<Item = (K, V)>,
    {
        let mut map = Self::new_in(alloc);
        map.extend(iter)?;
        Ok(map)
    }
}

impl<K, V, S> HashMap<K, V, S> {
    /// Creates an empty `HashMap` with the given hash builder and allocator.
    #[inline]
    pub const fn with_hasher_in(hash_builder: S, alloc: Alloc) -> Self {
        Self {
            base: base::HashMap::with_hasher_in(hash_builder, alloc),
        }
    }

    /// Creates an empty `HashMap` with at least the specified capacity, using
    /// `hash_builder` to hash the keys and `alloc` to allocate memory.
    #[inline]
    pub fn with_capacity_and_hasher_in(
        capacity: usize,
        hash_builder: S,
        alloc: Alloc,
    ) -> Result<Self, ReserveError>
    where
        K: Eq + Hash,
        S: BuildHasher,
    {
        let mut map = Self::with_hasher_in(hash_builder, alloc);
        map.reserve(capacity)?;
        Ok(map)
    }

    /// Returns the number of elements the map can hold without reallocating.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.base.capacity()
    }

    /// Returns a reference to the map's hash builder.
    #[inline]
    pub fn hasher(&self) -> &S {
        self.base.hasher()
    }

    /// Returns the allocator used by this map.
    #[inline]
    pub fn allocator(&self) -> &Alloc {
        self.base.allocator()
    }

    /// Returns the number of elements in the map.
    #[inline]
    pub fn len(&self) -> usize {
        self.base.len()
    }

    /// Returns `true` if the map contains no elements.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.base.is_empty()
    }

    ////////////////////////////////////////////////////////////////////////
    // Iterators
    ////////////////////////////////////////////////////////////////////////

    /// An iterator visiting all keys in arbitrary order.
    #[inline]
    pub fn keys(&self) -> Keys<'_, K, V> {
        self.base.keys()
    }

    /// Creates a consuming iterator visiting all the keys in arbitrary order.
    #[inline]
    pub fn into_keys(self) -> IntoKeys<K, V> {
        self.base.into_keys()
    }

    /// An iterator visiting all values in arbitrary order.
    #[inline]
    pub fn values(&self) -> Values<'_, K, V> {
        self.base.values()
    }

    /// An iterator visiting all values mutably in arbitrary order.
    #[inline]
    pub fn values_mut(&mut self) -> ValuesMut<'_, K, V> {
        self.base.values_mut()
    }

    /// Creates a consuming iterator visiting all the values in arbitrary order.
    #[inline]
    pub fn into_values(self) -> IntoValues<K, V> {
        self.base.into_values()
    }

    /// An iterator visiting all key-value pairs in arbitrary order.
    #[inline]
    pub fn iter(&self) -> Iter<'_, K, V> {
        self.base.iter()
    }

    /// An iterator visiting all key-value pairs in arbitrary order, with
    /// mutable references to the values.
    #[inline]
    pub fn iter_mut(&mut self) -> IterMut<'_, K, V> {
        self.base.iter_mut()
    }

    /// Clears the map, returning all key-value pairs as an iterator.
    #[inline]
    pub fn drain(&mut self) -> Drain<'_, K, V> {
        self.base.drain()
    }

    /// Creates an iterator which uses a closure to determine if an element
    /// should be removed.
    #[inline]
    pub fn extract_if<F>(&mut self, pred: F) -> ExtractIf<'_, K, V, F>
    where
        F: FnMut(&K, &mut V) -> bool,
    {
        self.base.extract_if(pred)
    }

    /// Retains only the elements specified by the predicate.
    #[inline]
    pub fn retain<F>(&mut self, f: F)
    where
        F: FnMut(&K, &mut V) -> bool,
    {
        self.base.retain(f)
    }

    /// Clears the map, removing all key-value pairs. Keeps the allocated
    /// memory for reuse.
    #[inline]
    pub fn clear(&mut self) {
        self.base.clear();
    }
}

//////////////////////////////////////////////////////////////////////////////
// Fallible capacity management
//////////////////////////////////////////////////////////////////////////////

impl<K, V, S> HashMap<K, V, S>
where
    K: Eq + Hash,
    S: BuildHasher,
{
    /// Reserves capacity for at least `additional` more elements.
    pub fn reserve(&mut self, additional: usize) -> Result<(), ReserveError> {
        self.base.try_reserve(additional).map_err(reserve_error)
    }

    /// Shrinks the capacity of the map as much as possible.
    pub fn shrink_to_fit(&mut self) -> Result<(), ReserveError> {
        self.base.try_shrink_to_fit().map_err(reserve_error)
    }

    /// Shrinks the capacity of the map with a lower limit.
    pub fn shrink_to(&mut self, min_capacity: usize) -> Result<(), ReserveError> {
        self.base.try_shrink_to(min_capacity).map_err(reserve_error)
    }

    /// Gets the given key's corresponding entry in the map for in-place
    /// manipulation.
    ///
    /// This is fallible because the entry API must reserve space eagerly for
    /// a potential insertion (the entry types are not generic over the hasher,
    /// mirroring the standard library's implementation).
    #[inline]
    pub fn entry(&mut self, key: K) -> Result<Entry<'_, K, V>, ReserveError> {
        self.base
            .try_rustc_entry(key)
            .map(Entry::from_base)
            .map_err(reserve_error)
    }

    /// Returns a reference to the value corresponding to the key.
    #[inline]
    pub fn get<Q>(&self, k: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.base.get(k)
    }

    /// Returns the key-value pair corresponding to the supplied key.
    #[inline]
    pub fn get_key_value<Q>(&self, k: &Q) -> Option<(&K, &V)>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.base.get_key_value(k)
    }

    /// Returns the key-value pair corresponding to the supplied key, with a
    /// mutable reference to the value.
    #[inline]
    pub fn get_key_value_mut<Q>(&mut self, k: &Q) -> Option<(&K, &mut V)>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.base.get_key_value_mut(k)
    }

    /// Returns `true` if the map contains a value for the specified key.
    #[inline]
    pub fn contains_key<Q>(&self, k: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.base.contains_key(k)
    }

    /// Returns a mutable reference to the value corresponding to the key.
    #[inline]
    pub fn get_mut<Q>(&mut self, k: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.base.get_mut(k)
    }

    /// Returns mutable references to the values corresponding to the given
    /// keys, requiring the keys to be disjoint.
    ///
    /// Returns [`GetDisjointMutError::OverlappingKeys`] if any two of the
    /// supplied keys compare equal, rather than panicking like the standard
    /// library. A key that is not present yields `None` in its position.
    #[inline]
    pub fn get_disjoint_mut<Q, const N: usize>(
        &mut self,
        ks: [&Q; N],
    ) -> Result<[Option<&mut V>; N], GetDisjointMutError>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        for (index, key) in ks.iter().enumerate() {
            if ks[..index].iter().any(|other| other == key) {
                return Err(GetDisjointMutError::OverlappingKeys);
            }
        }
        // Every key is distinct, so hashbrown's internal duplicate check cannot
        // observe two references to the same bucket and therefore cannot panic.
        Ok(self.base.get_disjoint_mut(ks))
    }

    /// Returns mutable references to the values corresponding to the given
    /// keys without checking that the keys are disjoint.
    ///
    /// # Safety
    ///
    /// The keys must be disjoint.
    #[inline]
    pub unsafe fn get_disjoint_unchecked_mut<Q, const N: usize>(
        &mut self,
        ks: [&Q; N],
    ) -> [Option<&mut V>; N]
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        // SAFETY: guaranteed by the caller.
        unsafe { self.base.get_disjoint_unchecked_mut(ks) }
    }

    /// Inserts a key-value pair into the map.
    ///
    /// Returns the old value if the key was already present. Updating an
    /// existing key never allocates, matching the standard library.
    pub fn insert(&mut self, k: K, v: V) -> Result<Option<V>, ReserveError> {
        // `try_rustc_entry` only reserves when the key is absent, so replacing
        // a value at full capacity cannot spuriously report an allocation
        // failure.
        match self.base.try_rustc_entry(k).map_err(reserve_error)? {
            base::RustcEntry::Occupied(mut entry) => Ok(Some(entry.insert(v))),
            base::RustcEntry::Vacant(entry) => {
                entry.insert(v);
                Ok(None)
            }
        }
    }

    /// Removes a key from the map, returning the value at the key if the key
    /// was previously in the map.
    #[inline]
    pub fn remove<Q>(&mut self, k: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.base.remove(k)
    }

    /// Removes a key from the map, returning the stored key and value if the
    /// key was previously in the map.
    #[inline]
    pub fn remove_entry<Q>(&mut self, k: &Q) -> Option<(K, V)>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.base.remove_entry(k)
    }

    /// Inserts all key-value pairs from the iterator.
    ///
    /// This is the fallible replacement for the `Extend` trait impl.
    pub fn extend<I>(&mut self, iter: I) -> Result<(), ReserveError>
    where
        I: IntoIterator<Item = (K, V)>,
    {
        let iter = iter.into_iter();
        let hint = iter.size_hint().0;
        let reserve = if self.is_empty() {
            hint
        } else {
            hint.div_ceil(2)
        };
        self.reserve(reserve)?;
        for (k, v) in iter {
            self.insert(k, v)?;
        }
        Ok(())
    }

    /// Clones the map, allocating with `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError>
    where
        K: Clone,
        V: Clone,
        S: Clone,
    {
        let mut out = Self::with_hasher_in(self.hasher().clone(), alloc);
        out.reserve(self.len())?;
        for (k, v) in self.iter() {
            out.insert(k.clone(), v.clone())?;
        }
        Ok(out)
    }

    /// Clones the contents of `source` into `self`, allocating with `alloc`.
    pub fn clone_from_in(&mut self, source: &Self, alloc: Alloc) -> Result<(), ReserveError>
    where
        K: Clone,
        V: Clone,
        S: Clone,
    {
        *self = source.clone_in(alloc)?;
        Ok(())
    }
}

//////////////////////////////////////////////////////////////////////////////
// Trait impls that do not allocate
//////////////////////////////////////////////////////////////////////////////

impl<K, V, S> PartialEq for HashMap<K, V, S>
where
    K: Eq + Hash,
    V: PartialEq,
    S: BuildHasher,
{
    fn eq(&self, other: &HashMap<K, V, S>) -> bool {
        if self.len() != other.len() {
            return false;
        }

        self.iter()
            .all(|(key, value)| other.get(key).is_some_and(|v| *value == *v))
    }
}

impl<K, V, S> Eq for HashMap<K, V, S>
where
    K: Eq + Hash,
    V: Eq,
    S: BuildHasher,
{
}

impl<K, V, S> fmt::Debug for HashMap<K, V, S>
where
    K: fmt::Debug,
    V: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl<'a, K, V, S> IntoIterator for &'a HashMap<K, V, S> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;

    #[inline]
    fn into_iter(self) -> Iter<'a, K, V> {
        self.iter()
    }
}

impl<'a, K, V, S> IntoIterator for &'a mut HashMap<K, V, S> {
    type Item = (&'a K, &'a mut V);
    type IntoIter = IterMut<'a, K, V>;

    #[inline]
    fn into_iter(self) -> IterMut<'a, K, V> {
        self.iter_mut()
    }
}

impl<K, V, S> IntoIterator for HashMap<K, V, S> {
    type Item = (K, V);
    type IntoIter = IntoIter<K, V>;

    #[inline]
    fn into_iter(self) -> IntoIter<K, V> {
        self.base.into_iter()
    }
}

//////////////////////////////////////////////////////////////////////////////
// Iterator type aliases
//////////////////////////////////////////////////////////////////////////////

/// An iterator over the entries of a [`HashMap`].
pub type Iter<'a, K, V> = base::Iter<'a, K, V>;
/// A mutable iterator over the entries of a [`HashMap`].
pub type IterMut<'a, K, V> = base::IterMut<'a, K, V>;
/// An owning iterator over the entries of a [`HashMap`].
pub type IntoIter<K, V> = base::IntoIter<K, V, Alloc>;
/// An iterator over the keys of a [`HashMap`].
pub type Keys<'a, K, V> = base::Keys<'a, K, V>;
/// An iterator over the values of a [`HashMap`].
pub type Values<'a, K, V> = base::Values<'a, K, V>;
/// A mutable iterator over the values of a [`HashMap`].
pub type ValuesMut<'a, K, V> = base::ValuesMut<'a, K, V>;
/// An owning iterator over the keys of a [`HashMap`].
pub type IntoKeys<K, V> = base::IntoKeys<K, V, Alloc>;
/// An owning iterator over the values of a [`HashMap`].
pub type IntoValues<K, V> = base::IntoValues<K, V, Alloc>;
/// A draining iterator for [`HashMap`].
pub type Drain<'a, K, V> = base::Drain<'a, K, V, Alloc>;
/// An iterator produced by [`HashMap::extract_if`].
pub type ExtractIf<'a, K, V, F> = base::ExtractIf<'a, K, V, F, Alloc>;

//////////////////////////////////////////////////////////////////////////////
// Entry API
//////////////////////////////////////////////////////////////////////////////

/// A view into a single entry in a map, which may either be vacant or
/// occupied.
pub enum Entry<'a, K, V> {
    /// An occupied entry.
    Occupied(OccupiedEntry<'a, K, V>),
    /// A vacant entry.
    Vacant(VacantEntry<'a, K, V>),
}

impl<'a, K, V> Entry<'a, K, V> {
    fn from_base(entry: base::RustcEntry<'a, K, V, Alloc>) -> Self {
        match entry {
            base::RustcEntry::Occupied(entry) => Entry::Occupied(OccupiedEntry { base: entry }),
            base::RustcEntry::Vacant(entry) => Entry::Vacant(VacantEntry { base: entry }),
        }
    }

    /// Ensures a value is in the entry by inserting the default if empty, and
    /// returns a mutable reference to the value in the entry.
    #[inline]
    pub fn or_insert(self, default: V) -> &'a mut V {
        match self {
            Entry::Occupied(entry) => entry.base.into_mut(),
            Entry::Vacant(entry) => entry.base.insert(default),
        }
    }

    /// Ensures a value is in the entry by inserting the result of the default
    /// function if empty, and returns a mutable reference to the value in the
    /// entry.
    #[inline]
    pub fn or_insert_with<F: FnOnce() -> V>(self, default: F) -> &'a mut V {
        match self {
            Entry::Occupied(entry) => entry.base.into_mut(),
            Entry::Vacant(entry) => entry.base.insert(default()),
        }
    }

    /// Ensures a value is in the entry by inserting, if empty, the result of
    /// the default function, which is given a reference to the key.
    #[inline]
    pub fn or_insert_with_key<F: FnOnce(&K) -> V>(self, default: F) -> &'a mut V {
        match self {
            Entry::Occupied(entry) => entry.base.into_mut(),
            Entry::Vacant(entry) => {
                let value = default(entry.base.key());
                entry.base.insert(value)
            }
        }
    }

    /// Returns a reference to this entry's key.
    #[inline]
    pub fn key(&self) -> &K {
        match self {
            Entry::Occupied(entry) => entry.key(),
            Entry::Vacant(entry) => entry.key(),
        }
    }

    /// Provides in-place mutable access to an occupied entry before any
    /// potential inserts into the map.
    #[inline]
    pub fn and_modify<F>(self, f: F) -> Self
    where
        F: FnOnce(&mut V),
    {
        match self {
            Entry::Occupied(mut entry) => {
                f(entry.get_mut());
                Entry::Occupied(entry)
            }
            Entry::Vacant(entry) => Entry::Vacant(entry),
        }
    }

    /// Sets the value of the entry, and returns an [`OccupiedEntry`].
    #[inline]
    pub fn insert_entry(self, value: V) -> OccupiedEntry<'a, K, V> {
        match self {
            Entry::Occupied(mut entry) => {
                entry.insert(value);
                entry
            }
            Entry::Vacant(entry) => OccupiedEntry {
                base: entry.base.insert_entry(value),
            },
        }
    }
}

impl<'a, K, V: Default> Entry<'a, K, V> {
    /// Ensures a value is in the entry by inserting the default value if
    /// empty, and returns a mutable reference to the value in the entry.
    #[inline]
    pub fn or_default(self) -> &'a mut V {
        match self {
            Entry::Occupied(entry) => entry.base.into_mut(),
            Entry::Vacant(entry) => entry.base.insert(Default::default()),
        }
    }
}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for Entry<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Entry::Vacant(entry) => f.debug_tuple("Entry").field(entry).finish(),
            Entry::Occupied(entry) => f.debug_tuple("Entry").field(entry).finish(),
        }
    }
}

/// A view into an occupied entry in a [`HashMap`].
pub struct OccupiedEntry<'a, K, V> {
    base: base::RustcOccupiedEntry<'a, K, V, Alloc>,
}

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for OccupiedEntry<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OccupiedEntry")
            .field("key", self.key())
            .field("value", self.get())
            .finish_non_exhaustive()
    }
}

impl<'a, K, V> OccupiedEntry<'a, K, V> {
    /// Gets a reference to the key in the entry.
    #[inline]
    pub fn key(&self) -> &K {
        self.base.key()
    }

    /// Takes the ownership of the key and value from the map.
    #[inline]
    pub fn remove_entry(self) -> (K, V) {
        self.base.remove_entry()
    }

    /// Gets a reference to the value in the entry.
    #[inline]
    pub fn get(&self) -> &V {
        self.base.get()
    }

    /// Gets a mutable reference to the value in the entry.
    #[inline]
    pub fn get_mut(&mut self) -> &mut V {
        self.base.get_mut()
    }

    /// Converts the [`OccupiedEntry`] into a mutable reference to the value in
    /// the entry, with a lifetime bound to the map itself.
    #[inline]
    pub fn into_mut(self) -> &'a mut V {
        self.base.into_mut()
    }

    /// Sets the value of the entry, and returns the entry's old value.
    #[inline]
    pub fn insert(&mut self, value: V) -> V {
        self.base.insert(value)
    }

    /// Takes the value out of the entry, and returns it.
    #[inline]
    pub fn remove(self) -> V {
        self.base.remove()
    }
}

/// A view into a vacant entry in a [`HashMap`].
pub struct VacantEntry<'a, K, V> {
    base: base::RustcVacantEntry<'a, K, V, Alloc>,
}

impl<K: fmt::Debug, V> fmt::Debug for VacantEntry<'_, K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("VacantEntry").field(self.key()).finish()
    }
}

impl<'a, K, V> VacantEntry<'a, K, V> {
    /// Gets a reference to the key that would be used when inserting a value
    /// through the [`VacantEntry`].
    #[inline]
    pub fn key(&self) -> &K {
        self.base.key()
    }

    /// Takes ownership of the key.
    #[inline]
    pub fn into_key(self) -> K {
        self.base.into_key()
    }

    /// Sets the value of the entry with the [`VacantEntry`]'s key, and returns
    /// a mutable reference to it.
    #[inline]
    pub fn insert(self, value: V) -> &'a mut V {
        self.base.insert(value)
    }

    /// Sets the value of the entry with the [`VacantEntry`]'s key, and returns
    /// an [`OccupiedEntry`].
    #[inline]
    pub fn insert_entry(self, value: V) -> OccupiedEntry<'a, K, V> {
        OccupiedEntry {
            base: self.base.insert_entry(value),
        }
    }
}
