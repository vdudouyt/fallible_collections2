//! Fallible port of `alloc::borrow::Cow` and `alloc::borrow::ToOwned` from
//! Rust 1.99.0.
//!
//! `std`'s `ToOwned` and `Clone` are infallible allocating traits, so this
//! crate does not implement them. Instead:
//!
//! * [`FallibleToOwned`] is the local replacement for `ToOwned`. Its
//!   [`to_owned_in`](FallibleToOwned::to_owned_in) and
//!   [`clone_into_in`](FallibleToOwned::clone_into_in) methods take an
//!   [`Alloc`] and return [`ReserveError`].
//! * [`Cow`]'s allocating methods take an `Alloc` and return `Result`:
//!   [`to_mut_in`](Cow::to_mut_in), [`into_owned_in`](Cow::into_owned_in),
//!   [`clone_in`](Cow::clone_in), and
//!   [`clone_from_in`](Cow::clone_from_in).
//!
//! Non-allocating APIs are preserved: [`Borrow`], [`Deref`], [`AsRef`],
//! `Debug`, `Display`, `PartialEq`/`Eq`, `PartialOrd`/`Ord`, and [`Hash`].
//! The `From` conversions from borrowed and already-owned values do not
//! allocate, so they are kept as ordinary `From` implementations.
//!
//! `Clone`, `ToOwned`, `Default`, `From<Cow> for owned collections`,
//! `FromIterator`, and `Add`/`AddAssign` cannot report allocation failure and
//! are therefore not implemented. Their fallible counterparts are the
//! inherent methods listed above (plus `Cow::<str>::add_in`,
//! `Cow::<str>::add_assign_in`, and their `Cow` right-hand-side variants).
//!
//! See `tests/cow_EXCLUSIONS.md` for the full porting record.

use core::borrow::Borrow;
use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::ops::Deref;

use crate::alloc::Alloc;
use crate::raw_vec::ReserveError;

use Cow::*;

/// A generalization of `Clone` to borrowed data that can fail to allocate.
///
/// This is the fallible counterpart of `std::borrow::ToOwned`:
///
/// * [`to_owned_in`](FallibleToOwned::to_owned_in) replaces `to_owned`.
/// * [`clone_into_in`](FallibleToOwned::clone_into_in) replaces `clone_into`.
///
/// Both take an [`Alloc`] and return [`ReserveError`] when the owned value
/// cannot be allocated. Implementations for already-sized `T: Clone` never
/// allocate and cannot fail, but they still accept an `Alloc` so that the
/// trait is uniform.
pub trait FallibleToOwned {
    /// The resulting type after obtaining ownership.
    type Owned: Borrow<Self>;

    /// Creates owned data from borrowed data, allocating with `alloc`.
    fn to_owned_in(&self, alloc: Alloc) -> Result<Self::Owned, ReserveError>;

    /// Uses borrowed data to replace owned data, allocating with `alloc` only
    /// when the owned data cannot be reused.
    ///
    /// The default implementation allocates the replacement before assigning,
    /// so `target` is left unchanged on allocation failure.
    fn clone_into_in(&self, target: &mut Self::Owned, alloc: Alloc) -> Result<(), ReserveError> {
        *target = self.to_owned_in(alloc)?;
        Ok(())
    }
}

/// Fallible counterpart of the standard library's blanket
/// `impl<T: Clone> ToOwned for T`.
///
/// `T` is implicitly `Sized`, so this does not overlap with the unsized
/// implementations for `str`, `[T]`, `CStr`, `OsStr`, and `Path`.
impl<T: Clone> FallibleToOwned for T {
    type Owned = T;

    fn to_owned_in(&self, _alloc: Alloc) -> Result<T, ReserveError> {
        Ok(self.clone())
    }

    fn clone_into_in(&self, target: &mut T, _alloc: Alloc) -> Result<(), ReserveError> {
        target.clone_from(self);
        Ok(())
    }
}

/// A clone-on-write smart pointer.
///
/// `Cow` can enclose and provide immutable access to borrowed data, and clones
/// the data lazily when mutation or ownership is required.
///
/// The standard library versions of `to_owned`, `to_mut`, `into_owned`, and
/// `clone` allocate infallibly. Here they take an [`Alloc`] and return
/// [`ReserveError`]:
/// [`to_mut_in`](Cow::to_mut_in), [`into_owned_in`](Cow::into_owned_in),
/// [`clone_in`](Cow::clone_in), and [`clone_from_in`](Cow::clone_from_in).
pub enum Cow<'a, B: ?Sized + 'a>
where
    B: FallibleToOwned,
{
    /// Borrowed data.
    Borrowed(&'a B),

    /// Owned data.
    Owned(<B as FallibleToOwned>::Owned),
}

impl<'a, B: ?Sized + FallibleToOwned> Borrow<B> for Cow<'a, B> {
    fn borrow(&self) -> &B {
        self
    }
}

impl<B: ?Sized + FallibleToOwned> Cow<'_, B> {
    /// Returns `true` if the data is borrowed, i.e. if [`to_mut_in`] would
    /// require additional work.
    ///
    /// This is an associated function, so call it as `Cow::is_borrowed(&c)`
    /// to avoid conflicts with methods on the borrowed type.
    ///
    /// [`to_mut_in`]: Cow::to_mut_in
    #[must_use]
    pub const fn is_borrowed(c: &Self) -> bool {
        match *c {
            Borrowed(_) => true,
            Owned(_) => false,
        }
    }

    /// Returns `true` if the data is owned, i.e. if [`to_mut_in`] would be a
    /// no-op.
    ///
    /// This is an associated function, so call it as `Cow::is_owned(&c)` to
    /// avoid conflicts with methods on the borrowed type.
    ///
    /// [`to_mut_in`]: Cow::to_mut_in
    #[must_use]
    pub const fn is_owned(c: &Self) -> bool {
        !Cow::is_borrowed(c)
    }

    /// Acquires a mutable reference to the owned form of the data, allocating
    /// with `alloc` if it is borrowed.
    ///
    /// On allocation failure `self` is left unchanged and the error is
    /// returned.
    pub fn to_mut_in(&mut self, alloc: Alloc) -> Result<&mut B::Owned, ReserveError> {
        loop {
            match *self {
                Cow::Owned(ref mut owned) => return Ok(owned),
                Cow::Borrowed(borrowed) => {
                    let owned = borrowed.to_owned_in(alloc)?;
                    *self = Cow::Owned(owned);
                }
            }
        }
    }

    /// Extracts the owned data, allocating with `alloc` if it is borrowed.
    ///
    /// For a [`Cow::Owned`] the data is moved out without cloning.
    pub fn into_owned_in(self, alloc: Alloc) -> Result<B::Owned, ReserveError> {
        match self {
            Borrowed(borrowed) => borrowed.to_owned_in(alloc),
            Owned(owned) => Ok(owned),
        }
    }

    /// Clones the data, allocating with `alloc` only when it is owned.
    ///
    /// A borrowed `Cow` is returned unchanged without allocating.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError> {
        match *self {
            Borrowed(borrowed) => Ok(Borrowed(borrowed)),
            Owned(ref owned) => {
                let borrowed: &B = owned.borrow();
                Ok(Owned(borrowed.to_owned_in(alloc)?))
            }
        }
    }

    /// Clones `source` into `self`, reusing the existing owned allocation when
    /// both sides are owned.
    ///
    /// On allocation failure `self` remains a valid `Cow`.
    pub fn clone_from_in(&mut self, source: &Self, alloc: Alloc) -> Result<(), ReserveError> {
        if let (Cow::Owned(dest), Cow::Owned(src)) = (&mut *self, source) {
            return src.borrow().clone_into_in(dest, alloc);
        }
        *self = source.clone_in(alloc)?;
        Ok(())
    }
}

impl<T: ?Sized + FallibleToOwned> Deref for Cow<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        match *self {
            Borrowed(borrowed) => borrowed,
            Owned(ref owned) => owned.borrow(),
        }
    }
}

impl<B: ?Sized + FallibleToOwned> AsRef<B> for Cow<'_, B> {
    fn as_ref(&self) -> &B {
        self
    }
}

impl<B: ?Sized> Eq for Cow<'_, B> where B: Eq + FallibleToOwned {}

impl<B: ?Sized> Ord for Cow<'_, B>
where
    B: Ord + FallibleToOwned,
{
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        Ord::cmp(&**self, &**other)
    }
}

impl<'a, 'b, B: ?Sized, C: ?Sized> PartialEq<Cow<'b, C>> for Cow<'a, B>
where
    B: PartialEq<C> + FallibleToOwned,
    C: FallibleToOwned,
{
    #[inline]
    fn eq(&self, other: &Cow<'b, C>) -> bool {
        PartialEq::eq(&**self, &**other)
    }
}

impl<'a, B: ?Sized> PartialOrd for Cow<'a, B>
where
    B: PartialOrd + FallibleToOwned,
{
    #[inline]
    fn partial_cmp(&self, other: &Cow<'a, B>) -> Option<Ordering> {
        PartialOrd::partial_cmp(&**self, &**other)
    }
}

impl<B: ?Sized> fmt::Debug for Cow<'_, B>
where
    B: fmt::Debug + FallibleToOwned<Owned: fmt::Debug>,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Borrowed(ref borrowed) => fmt::Debug::fmt(borrowed, f),
            Owned(ref owned) => fmt::Debug::fmt(owned, f),
        }
    }
}

impl<B: ?Sized> fmt::Display for Cow<'_, B>
where
    B: fmt::Display + FallibleToOwned<Owned: fmt::Display>,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Borrowed(ref borrowed) => fmt::Display::fmt(borrowed, f),
            Owned(ref owned) => fmt::Display::fmt(owned, f),
        }
    }
}

impl<B: ?Sized> Hash for Cow<'_, B>
where
    B: Hash + FallibleToOwned,
{
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        Hash::hash(&**self, state)
    }
}

impl<'a> Cow<'a, str> {
    /// Returns the borrowed string.
    ///
    /// This convenience method mirrors the inherent `as_str` that this crate
    /// previously exposed for its string-only `Cow`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self
    }

    /// Concatenates `rhs` onto `self`, allocating with `alloc` when needed.
    ///
    /// Fallible counterpart of `impl Add<&'a str> for Cow<'a, str>`. Empty
    /// inputs are handled without allocating, exactly like the standard
    /// library.
    pub fn add_in(self, rhs: &'a str, alloc: Alloc) -> Result<Self, ReserveError> {
        let mut this = self;
        this.add_assign_in(rhs, alloc)?;
        Ok(this)
    }

    /// Concatenates the `Cow` `rhs` onto `self`, allocating with `alloc` when
    /// needed.
    ///
    /// Fallible counterpart of `impl Add<Cow<'a, str>> for Cow<'a, str>`.
    pub fn add_cow_in(self, rhs: Cow<'a, str>, alloc: Alloc) -> Result<Self, ReserveError> {
        let mut this = self;
        this.add_assign_cow_in(rhs, alloc)?;
        Ok(this)
    }

    /// Appends `rhs`, allocating with `alloc` when needed.
    ///
    /// Fallible counterpart of `impl AddAssign<&'a str> for Cow<'a, str>`.
    pub fn add_assign_in(&mut self, rhs: &'a str, alloc: Alloc) -> Result<(), ReserveError> {
        if self.is_empty() {
            *self = Cow::Borrowed(rhs);
            return Ok(());
        }
        if rhs.is_empty() {
            return Ok(());
        }
        if let Cow::Borrowed(lhs) = *self {
            let capacity = lhs
                .len()
                .checked_add(rhs.len())
                .ok_or(ReserveError::CapacityOverflow)?;
            let mut string = crate::string::String::with_capacity_in(capacity, alloc)?;
            string.push_str(lhs)?;
            *self = Cow::Owned(string);
        }
        self.to_mut_in(alloc)?.push_str(rhs)
    }

    /// Appends the `Cow` `rhs`, allocating with `alloc` when needed.
    ///
    /// Fallible counterpart of `impl AddAssign<Cow<'a, str>> for Cow<'a, str>`.
    pub fn add_assign_cow_in(
        &mut self,
        rhs: Cow<'a, str>,
        alloc: Alloc,
    ) -> Result<(), ReserveError> {
        if self.is_empty() {
            *self = rhs;
            return Ok(());
        }
        if rhs.is_empty() {
            return Ok(());
        }
        if let Cow::Borrowed(lhs) = *self {
            let capacity = lhs
                .len()
                .checked_add(rhs.len())
                .ok_or(ReserveError::CapacityOverflow)?;
            let mut string = crate::string::String::with_capacity_in(capacity, alloc)?;
            string.push_str(lhs)?;
            *self = Cow::Owned(string);
        }
        self.to_mut_in(alloc)?.push_str(&rhs)
    }
}
