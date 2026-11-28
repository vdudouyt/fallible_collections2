//! Fallible `BTreeSet` entry API.
//!
//! Ported from `alloc/src/collections/btree/set/entry.rs` (Rust 1.99.0).
//! Every insertion helper returns `Result<_, ReserveError>` because it may
//! allocate a tree node.

use core::fmt::{self, Debug};

use Entry::*;

use super::{SetValZST, map};
use crate::raw_vec::ReserveError;

/// A view into a single entry in a set, which may either be vacant or occupied.
///
/// This `enum` is constructed from the [`entry`] method on [`BTreeSet`].
///
/// [`BTreeSet`]: super::BTreeSet
/// [`entry`]: crate::BTreeSet::entry
pub enum Entry<'a, T: 'a> {
    /// An occupied entry.
    Occupied(OccupiedEntry<'a, T>),

    /// A vacant entry.
    Vacant(VacantEntry<'a, T>),
}

impl<T: Debug + Ord> Debug for Entry<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Vacant(ref v) => f.debug_tuple("Entry").field(v).finish(),
            Occupied(ref o) => f.debug_tuple("Entry").field(o).finish(),
        }
    }
}

/// A view into an occupied entry in a `BTreeSet`.
/// It is part of the [`Entry`] enum.
pub struct OccupiedEntry<'a, T> {
    pub(super) inner: map::OccupiedEntry<'a, T, SetValZST>,
}

impl<T: Debug + Ord> Debug for OccupiedEntry<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OccupiedEntry")
            .field("value", self.get())
            .finish()
    }
}

/// A view into a vacant entry in a `BTreeSet`.
/// It is part of the [`Entry`] enum.
pub struct VacantEntry<'a, T> {
    pub(super) inner: map::VacantEntry<'a, T, SetValZST>,
}

impl<T: Debug + Ord> Debug for VacantEntry<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("VacantEntry").field(self.get()).finish()
    }
}

impl<'a, T: Ord> Entry<'a, T> {
    /// Sets the value of the entry, and returns an `OccupiedEntry`.
    #[inline]
    pub fn insert(self) -> Result<OccupiedEntry<'a, T>, ReserveError> {
        match self {
            Occupied(entry) => Ok(entry),
            Vacant(entry) => entry.insert_entry(),
        }
    }

    /// Ensures a value is in the entry by inserting if it was vacant.
    #[inline]
    pub fn or_insert(self) -> Result<(), ReserveError> {
        if let Vacant(entry) = self {
            entry.insert()?;
        }
        Ok(())
    }

    /// Returns a reference to this entry's value.
    #[inline]
    pub fn get(&self) -> &T {
        match *self {
            Occupied(ref entry) => entry.get(),
            Vacant(ref entry) => entry.get(),
        }
    }
}

impl<'a, T: Ord> OccupiedEntry<'a, T> {
    /// Gets a reference to the value in the entry.
    #[inline]
    #[must_use]
    pub fn get(&self) -> &T {
        self.inner.key()
    }

    /// Takes the value out of the entry, and returns it.
    #[inline]
    pub fn remove(self) -> T {
        self.inner.remove_entry().0
    }
}

impl<'a, T: Ord> VacantEntry<'a, T> {
    /// Gets a reference to the value that would be used when inserting through
    /// the `VacantEntry`.
    #[inline]
    #[must_use]
    pub fn get(&self) -> &T {
        self.inner.key()
    }

    /// Take ownership of the value.
    #[inline]
    pub fn into_value(self) -> T {
        self.inner.into_key()
    }

    /// Sets the value of the entry with the `VacantEntry`'s value.
    #[inline]
    pub fn insert(self) -> Result<(), ReserveError> {
        self.inner.insert(SetValZST).map(|_| ())
    }

    #[inline]
    fn insert_entry(self) -> Result<OccupiedEntry<'a, T>, ReserveError> {
        Ok(OccupiedEntry {
            inner: self.inner.insert_entry(SetValZST)?,
        })
    }
}
