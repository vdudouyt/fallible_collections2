//! Fallible port of `std::ffi::{OsStr, OsString}`.
//!
//! This follows the standard library's Unix ("bytes") backend: an
//! `OsString` is a fallible [`Vec<u8>`] and an `OsStr` is a `[u8]`. On Unix
//! every byte sequence is a valid OS string, so no WTF-8 validation is needed.
//! The Windows-only WTF-8 backend and its platform-specific APIs are not
//! ported (see `tests/path_EXCLUSIONS.md`).
//!
//! Allocating operations keep their standard names and return
//! [`ReserveError`]; constructors that need an allocator are named `*_in`.
//! Operations that std rejects by panicking are either fallible (`Option`) or
//! omitted.

use core::borrow::Borrow;
use core::cmp;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::ops::{Deref, DerefMut, Index, IndexMut, RangeBounds, RangeFull};
use core::str;

use crate::alloc::Alloc;
use crate::boxed::Box;
use crate::cow::{Cow, FallibleToOwned};
use crate::raw_vec::ReserveError;
use crate::string::String;
use crate::vec::Vec;

/// An owned, mutable, platform-native string.
pub struct OsString {
    pub(crate) inner: Vec<u8>,
}

/// A borrowed reference to an OS string.
#[repr(transparent)]
pub struct OsStr {
    inner: [u8],
}

impl OsString {
    /// Constructs a new empty `OsString` using `alloc`.
    pub const fn new_in(alloc: Alloc) -> Self {
        Self {
            inner: Vec::new_in(alloc),
        }
    }

    /// Constructs an `OsString` from bytes that are already in the platform
    /// encoding.
    ///
    /// # Safety
    ///
    /// On this (Unix bytes) backend every byte sequence is valid, so this is
    /// safe in practice. The function keeps the standard library's `unsafe`
    /// signature because the encoding is platform-specific.
    pub unsafe fn from_encoded_bytes_unchecked(bytes: Vec<u8>) -> Self {
        Self { inner: bytes }
    }

    /// Creates a new `OsString` with at least the given capacity in `alloc`.
    pub fn with_capacity_in(capacity: usize, alloc: Alloc) -> Result<Self, ReserveError> {
        Ok(Self {
            inner: Vec::with_capacity_in(capacity, alloc)?,
        })
    }

    /// Copies a `&str` into a new `OsString` allocated by `alloc`.
    pub fn from_str_in(s: &str, alloc: Alloc) -> Result<Self, ReserveError> {
        Ok(Self {
            inner: Vec::from_slice_in(s.as_bytes(), alloc)?,
        })
    }

    /// Copies an `&OsStr` into a new `OsString` allocated by `alloc`.
    pub fn from_os_str_in(s: &OsStr, alloc: Alloc) -> Result<Self, ReserveError> {
        Ok(Self {
            inner: Vec::from_slice_in(&s.inner, alloc)?,
        })
    }

    /// Clones `self` into a new `OsString` allocated by `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError> {
        Self::from_os_str_in(self.as_os_str(), alloc)
    }

    /// Replaces the contents of `self` with `source`, preserving capacity when
    /// possible.
    pub fn clone_from_in(&mut self, source: &OsStr) -> Result<(), ReserveError> {
        // Reserve before clearing so allocation failure leaves `self`
        // unchanged.
        self.inner.reserve(source.len())?;
        self.inner.clear();
        self.inner.extend_from_slice(&source.inner)
    }

    /// Returns the allocator used by this string.
    pub const fn allocator(&self) -> Alloc {
        self.inner.allocator()
    }

    /// Converts to an `OsStr` slice.
    pub fn as_os_str(&self) -> &OsStr {
        OsStr::from_bytes(&self.inner)
    }

    /// Converts to a mutable `OsStr` slice.
    pub fn as_mut_os_str(&mut self) -> &mut OsStr {
        OsStr::from_bytes_mut(&mut self.inner)
    }

    /// Converts the `OsString` into its underlying byte vector.
    pub fn into_encoded_bytes(self) -> Vec<u8> {
        self.inner
    }

    /// Converts this OS string to a lossy UTF-8 [`Cow`].
    pub fn to_string_lossy(&self, alloc: Alloc) -> Result<Cow<'_, str>, ReserveError> {
        self.as_os_str().to_string_lossy(alloc)
    }

    /// Converts this OS string into a [`String`] if it is valid UTF-8;
    /// otherwise returns the original `OsString`.
    pub fn into_string(self) -> Result<String, OsString> {
        match String::from_utf8(self.inner) {
            Ok(s) => Ok(s),
            Err(error) => Err(OsString {
                inner: error.into_bytes(),
            }),
        }
    }

    /// Extends the string with `s`.
    pub fn push<T: AsRef<OsStr>>(&mut self, s: T) -> Result<(), ReserveError> {
        self.inner.extend_from_slice(s.as_ref().as_encoded_bytes())
    }

    /// Extends the string with a `&str`.
    pub fn push_str(&mut self, s: &str) -> Result<(), ReserveError> {
        self.inner.extend_from_slice(s.as_bytes())
    }

    /// Truncates the string to zero length.
    pub fn clear(&mut self) {
        self.inner.clear();
    }

    /// Returns the capacity in bytes.
    pub fn capacity(&self) -> usize {
        self.inner.capacity()
    }

    /// Reserves capacity for at least `additional` more bytes.
    pub fn reserve(&mut self, additional: usize) -> Result<(), ReserveError> {
        self.inner.reserve(additional)
    }

    /// Reserves the minimum capacity for `additional` more bytes.
    pub fn reserve_exact(&mut self, additional: usize) -> Result<(), ReserveError> {
        self.inner.reserve_exact(additional)
    }

    /// Shrinks the capacity as much as possible.
    pub fn shrink_to_fit(&mut self) -> Result<(), ReserveError> {
        self.inner.shrink_to_fit()
    }

    /// Shrinks the capacity to at least `min_capacity`.
    pub fn shrink_to(&mut self, min_capacity: usize) -> Result<(), ReserveError> {
        self.inner.shrink_to(min_capacity)
    }

    /// Truncates the string to `new_len` if that lies on a valid `OsStr`
    /// boundary and within the string. Returns whether it truncated.
    pub fn truncate(&mut self, new_len: usize) -> bool {
        if new_len <= self.len() && self.as_os_str().is_boundary(new_len) {
            self.inner.truncate(new_len);
            true
        } else {
            false
        }
    }

    /// Converts this string into a boxed `OsStr`.
    ///
    /// This may reallocate while shrinking excess capacity and is therefore
    /// fallible.
    pub fn into_boxed_os_str(self) -> Result<Box<OsStr>, ReserveError> {
        let boxed = self.inner.into_boxed_slice()?;
        // SAFETY: `OsStr` is `#[repr(transparent)]` over `[u8]`, so the boxed
        // slice has exactly the same layout and allocation.
        Ok(unsafe { core::mem::transmute::<Box<[u8]>, Box<OsStr>>(boxed) })
    }

    /// Consumes and leaks the `OsString`, returning a mutable reference.
    ///
    /// The allocation (including unused capacity) is leaked.
    pub fn leak<'a>(self) -> &'a mut OsStr {
        let (ptr, len, _cap, _alloc) = self.inner.into_raw_parts_in();
        // SAFETY: the allocation is leaked and the first `len` bytes are
        // initialized.
        let bytes = unsafe { core::slice::from_raw_parts_mut(ptr, len) };
        OsStr::from_bytes_mut(bytes)
    }
}

impl OsStr {
    /// Coerces into an `OsStr` slice.
    pub fn new<S: AsRef<OsStr> + ?Sized>(s: &S) -> &OsStr {
        s.as_ref()
    }

    /// Converts bytes in the platform encoding to an `OsStr` without checking
    /// them.
    ///
    /// # Safety
    ///
    /// On this (Unix bytes) backend every byte sequence is valid. The
    /// standard library's `unsafe` signature is kept for API compatibility.
    pub unsafe fn from_encoded_bytes_unchecked(bytes: &[u8]) -> &Self {
        Self::from_bytes(bytes)
    }

    /// Converts a byte slice to an `OsStr`.
    ///
    /// This is the safe Unix-specific operation; every byte sequence is valid.
    pub fn from_bytes(bytes: &[u8]) -> &Self {
        // SAFETY: `OsStr` is `#[repr(transparent)]` over `[u8]`.
        unsafe { core::mem::transmute::<&[u8], &OsStr>(bytes) }
    }

    /// Converts a mutable byte slice to a mutable `OsStr`.
    pub fn from_bytes_mut(bytes: &mut [u8]) -> &mut Self {
        // SAFETY: `OsStr` is `#[repr(transparent)]` over `[u8]`.
        unsafe { core::mem::transmute::<&mut [u8], &mut OsStr>(bytes) }
    }

    /// Returns the bytes of the platform encoding.
    pub fn as_encoded_bytes(&self) -> &[u8] {
        &self.inner
    }

    /// Returns `&str` if the contents are valid UTF-8.
    pub fn to_str(&self) -> Option<&str> {
        str::from_utf8(&self.inner).ok()
    }

    /// Converts this OS string to a lossy UTF-8 [`Cow`].
    pub fn to_string_lossy(&self, alloc: Alloc) -> Result<Cow<'_, str>, ReserveError> {
        String::from_utf8_lossy(self.as_encoded_bytes(), alloc)
    }

    /// Copies the slice into an owned `OsString` allocated by `alloc`.
    pub fn to_os_string_in(&self, alloc: Alloc) -> Result<OsString, ReserveError> {
        OsString::from_os_str_in(self, alloc)
    }

    /// Checks whether the string is empty.
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Returns the length in bytes of the platform encoding.
    pub fn len(&self) -> usize {
        self.inner.len()
    }

    /// Converts a boxed `OsStr` into an `OsString` without copying.
    pub fn into_os_string(boxed: Box<Self>) -> OsString {
        // SAFETY: `OsStr` is `#[repr(transparent)]` over `[u8]`.
        let boxed = unsafe { core::mem::transmute::<Box<OsStr>, Box<[u8]>>(boxed) };
        OsString {
            inner: Box::into_vec(boxed),
        }
    }

    /// Divides the string at `mid`, returning `None` if `mid` is out of bounds
    /// or not on an `OsStr` boundary.
    ///
    /// (std's `split_at` panics; this port is fallible.)
    pub fn split_at(&self, mid: usize) -> Option<(&OsStr, &OsStr)> {
        self.split_at_checked(mid)
    }

    /// Divides the string at `mid` if it is a valid `OsStr` boundary.
    pub fn split_at_checked(&self, mid: usize) -> Option<(&OsStr, &OsStr)> {
        if !self.is_boundary(mid) {
            return None;
        }
        let bytes = self.as_encoded_bytes();
        // SAFETY: `is_boundary` checked the index, and the original slice is
        // in bounds for this split.
        let (first, second) = unsafe {
            (
                bytes.get_unchecked(..mid),
                bytes.get_unchecked(mid..bytes.len()),
            )
        };
        Some((Self::from_bytes(first), Self::from_bytes(second)))
    }

    /// Takes a subslice using a range whose endpoints must lie on `OsStr`
    /// boundaries. Returns `None` instead of panicking for invalid ranges.
    ///
    /// (std's `slice_encoded_bytes` panics; this port is fallible.)
    pub fn slice_encoded_bytes<R: RangeBounds<usize>>(&self, range: R) -> Option<&Self> {
        let len = self.len();
        let start = match range.start_bound() {
            core::ops::Bound::Included(&n) => n,
            core::ops::Bound::Excluded(&n) => n.checked_add(1)?,
            core::ops::Bound::Unbounded => 0,
        };
        let end = match range.end_bound() {
            core::ops::Bound::Included(&n) => n.checked_add(1)?,
            core::ops::Bound::Excluded(&n) => n,
            core::ops::Bound::Unbounded => len,
        };
        if start > end || end > len {
            return None;
        }
        if !self.is_boundary(start) || !self.is_boundary(end) {
            return None;
        }
        Some(Self::from_bytes(&self.inner[start..end]))
    }

    /// Returns whether `index` is a public `OsStr` boundary.
    fn is_boundary(&self, index: usize) -> bool {
        if index == 0 || index == self.inner.len() {
            return true;
        }
        if index < self.inner.len()
            && (self.inner[index - 1].is_ascii() || self.inner[index].is_ascii())
        {
            return true;
        }

        // UTF-8 takes at most 4 bytes per code point; match std's check.
        let (before, after) = match self.inner.split_at_checked(index) {
            Some(parts) => parts,
            None => return false,
        };
        let after = after.get(..4).unwrap_or(after);
        match str::from_utf8(after) {
            Ok(_) => return true,
            Err(err) if err.valid_up_to() != 0 => return true,
            Err(_) => {}
        }
        for len in 2..=4.min(index) {
            let before = &before[index - len..];
            if str::from_utf8(before).is_ok() {
                return true;
            }
        }
        false
    }

    /// Converts this string to its ASCII lower case equivalent in place.
    pub fn make_ascii_lowercase(&mut self) {
        self.inner.make_ascii_lowercase()
    }

    /// Converts this string to its ASCII upper case equivalent in place.
    pub fn make_ascii_uppercase(&mut self) {
        self.inner.make_ascii_uppercase()
    }

    /// Returns an ASCII-lowercase copy allocated by `alloc`.
    pub fn to_ascii_lowercase_in(&self, alloc: Alloc) -> Result<OsString, ReserveError> {
        let mut inner = Vec::from_slice_in(&self.inner, alloc)?;
        for b in inner.as_mut_slice() {
            *b = b.to_ascii_lowercase();
        }
        Ok(OsString { inner })
    }

    /// Returns an ASCII-uppercase copy allocated by `alloc`.
    pub fn to_ascii_uppercase_in(&self, alloc: Alloc) -> Result<OsString, ReserveError> {
        let mut inner = Vec::from_slice_in(&self.inner, alloc)?;
        for b in inner.as_mut_slice() {
            *b = b.to_ascii_uppercase();
        }
        Ok(OsString { inner })
    }

    /// Checks if all bytes are ASCII.
    pub fn is_ascii(&self) -> bool {
        self.inner.is_ascii()
    }

    /// ASCII case-insensitive comparison.
    pub fn eq_ignore_ascii_case<S: AsRef<OsStr>>(&self, other: S) -> bool {
        self.inner
            .eq_ignore_ascii_case(other.as_ref().as_encoded_bytes())
    }

    /// Returns an object that implements `Display` lossily.
    pub fn display(&self) -> Display<'_> {
        Display { os_str: self }
    }

    /// Returns the same string as `&OsStr`.
    pub fn as_os_str(&self) -> &OsStr {
        self
    }
}

// NOTE: `Clone` for `OsString` is intentionally not implemented: it would
// have to allocate infallibly. Use `OsString::clone_in` instead.

impl Default for &OsStr {
    fn default() -> Self {
        OsStr::new("")
    }
}

impl Default for Box<OsStr> {
    fn default() -> Self {
        let boxed = Box::<[u8]>::default();
        // SAFETY: `OsStr` is `#[repr(transparent)]` over `[u8]`.
        unsafe { core::mem::transmute::<Box<[u8]>, Box<OsStr>>(boxed) }
    }
}

impl Index<RangeFull> for OsString {
    type Output = OsStr;

    fn index(&self, _index: RangeFull) -> &OsStr {
        self.as_os_str()
    }
}

impl IndexMut<RangeFull> for OsString {
    fn index_mut(&mut self, _index: RangeFull) -> &mut OsStr {
        self.as_mut_os_str()
    }
}

impl Deref for OsString {
    type Target = OsStr;

    fn deref(&self) -> &OsStr {
        self.as_os_str()
    }
}

impl DerefMut for OsString {
    fn deref_mut(&mut self) -> &mut OsStr {
        self.as_mut_os_str()
    }
}

impl fmt::Debug for OsString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, formatter)
    }
}

impl fmt::Debug for OsStr {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("\"")?;
        for chunk in self.inner.utf8_chunks() {
            for c in chunk.valid().chars() {
                // std's `OsStr` debug escapes double quotes but not single
                // quotes; `char::escape_debug` escapes both, so special-case
                // the single quote.
                if c == '\'' {
                    formatter.write_str("'")?;
                } else {
                    for esc in c.escape_debug() {
                        formatter.write_str(esc.encode_utf8(&mut [0; 4]))?;
                    }
                }
            }
            for &b in chunk.invalid() {
                write!(formatter, "\\x{:02X}", b)?;
            }
        }
        formatter.write_str("\"")
    }
}

impl fmt::Display for OsStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_lossy(f, &self.inner)
    }
}

/// Writes `bytes` lossily, honoring the formatter's padding options.
fn write_lossy(f: &mut fmt::Formatter<'_>, bytes: &[u8]) -> fmt::Result {
    if let Ok(s) = str::from_utf8(bytes) {
        return f.pad(s);
    }

    fn width(bytes: &[u8]) -> usize {
        let mut n = 0;
        for chunk in bytes.utf8_chunks() {
            n += chunk.valid().chars().count();
            if !chunk.invalid().is_empty() {
                n += 1;
            }
        }
        n
    }

    let text_width = width(bytes);
    let pad = f.width().unwrap_or(0).saturating_sub(text_width);
    let (left, right) = match f.align() {
        Some(fmt::Alignment::Right) => (pad, 0),
        Some(fmt::Alignment::Center) => (pad / 2, pad - pad / 2),
        _ => (0, pad),
    };
    for _ in 0..left {
        f.write_str(f.fill().encode_utf8(&mut [0; 4]))?;
    }
    for chunk in bytes.utf8_chunks() {
        f.write_str(chunk.valid())?;
        if !chunk.invalid().is_empty() {
            f.write_str("\u{FFFD}")?;
        }
    }
    for _ in 0..right {
        f.write_str(f.fill().encode_utf8(&mut [0; 4]))?;
    }
    Ok(())
}

impl fmt::Debug for Display<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.os_str, f)
    }
}

impl fmt::Display for Display<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.os_str, f)
    }
}

/// Helper struct for safely printing an `OsStr` with `{}`.
pub struct Display<'a> {
    os_str: &'a OsStr,
}

impl PartialEq for OsString {
    fn eq(&self, other: &OsString) -> bool {
        **self == **other
    }
}

impl PartialEq<str> for OsString {
    fn eq(&self, other: &str) -> bool {
        **self == *other
    }
}

impl PartialEq<OsString> for str {
    fn eq(&self, other: &OsString) -> bool {
        *self == **other
    }
}

impl Eq for OsString {}

impl PartialEq for OsStr {
    fn eq(&self, other: &OsStr) -> bool {
        self.as_encoded_bytes() == other.as_encoded_bytes()
    }
}

impl PartialEq<str> for OsStr {
    fn eq(&self, other: &str) -> bool {
        self.as_encoded_bytes() == other.as_bytes()
    }
}

impl PartialEq<OsStr> for str {
    fn eq(&self, other: &OsStr) -> bool {
        self.as_bytes() == other.as_encoded_bytes()
    }
}

impl Eq for OsStr {}

impl PartialOrd for OsString {
    fn partial_cmp(&self, other: &OsString) -> Option<cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialOrd<str> for OsString {
    fn partial_cmp(&self, other: &str) -> Option<cmp::Ordering> {
        (**self).partial_cmp(other)
    }
}

impl Ord for OsString {
    fn cmp(&self, other: &OsString) -> cmp::Ordering {
        (**self).cmp(&**other)
    }
}

impl PartialOrd for OsStr {
    fn partial_cmp(&self, other: &OsStr) -> Option<cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialOrd<str> for OsStr {
    fn partial_cmp(&self, other: &str) -> Option<cmp::Ordering> {
        Some(self.as_encoded_bytes().cmp(other.as_bytes()))
    }
}

impl Ord for OsStr {
    fn cmp(&self, other: &OsStr) -> cmp::Ordering {
        self.as_encoded_bytes().cmp(other.as_encoded_bytes())
    }
}

impl Hash for OsString {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (**self).hash(state)
    }
}

impl Hash for OsStr {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_encoded_bytes().hash(state)
    }
}

impl Borrow<OsStr> for OsString {
    fn borrow(&self) -> &OsStr {
        self.as_os_str()
    }
}

impl AsRef<OsStr> for OsStr {
    fn as_ref(&self) -> &OsStr {
        self
    }
}

impl AsRef<OsStr> for OsString {
    fn as_ref(&self) -> &OsStr {
        self.as_os_str()
    }
}

impl AsRef<OsStr> for str {
    fn as_ref(&self) -> &OsStr {
        OsStr::from_bytes(self.as_bytes())
    }
}

impl<'a> TryFrom<&'a OsStr> for &'a str {
    type Error = str::Utf8Error;

    fn try_from(value: &'a OsStr) -> Result<Self, Self::Error> {
        str::from_utf8(value.as_encoded_bytes())
    }
}

macro_rules! impl_cmp_os_str {
    ($lhs:ty, $rhs:ty) => {
        impl PartialEq<$rhs> for $lhs {
            fn eq(&self, other: &$rhs) -> bool {
                <OsStr as PartialEq>::eq(self, other)
            }
        }

        impl PartialEq<$lhs> for $rhs {
            fn eq(&self, other: &$lhs) -> bool {
                <OsStr as PartialEq>::eq(self, other)
            }
        }

        impl PartialOrd<$rhs> for $lhs {
            fn partial_cmp(&self, other: &$rhs) -> Option<cmp::Ordering> {
                <OsStr as PartialOrd>::partial_cmp(self, other)
            }
        }

        impl PartialOrd<$lhs> for $rhs {
            fn partial_cmp(&self, other: &$lhs) -> Option<cmp::Ordering> {
                <OsStr as PartialOrd>::partial_cmp(self, other)
            }
        }
    };
}

impl_cmp_os_str!(OsString, OsStr);
impl_cmp_os_str!(OsString, &OsStr);

////////////////////////////////////////////////////////////////////////////////
// Fallible `ToOwned` support
////////////////////////////////////////////////////////////////////////////////

/// Fallible counterpart of `impl ToOwned for OsStr` from the standard library.
impl FallibleToOwned for OsStr {
    type Owned = OsString;

    fn to_owned_in(&self, alloc: Alloc) -> Result<OsString, ReserveError> {
        self.to_os_string_in(alloc)
    }

    fn clone_into_in(&self, target: &mut OsString, _alloc: Alloc) -> Result<(), ReserveError> {
        // `clone_into` reuses the target's own allocator and spare capacity.
        target.clone_from_in(self)
    }
}

impl<'a> From<&'a OsStr> for Cow<'a, OsStr> {
    fn from(s: &'a OsStr) -> Self {
        Cow::Borrowed(s)
    }
}

impl From<OsString> for Cow<'_, OsStr> {
    fn from(s: OsString) -> Self {
        Cow::Owned(s)
    }
}

impl<'a> From<&'a OsString> for Cow<'a, OsStr> {
    fn from(s: &'a OsString) -> Self {
        Cow::Borrowed(s.as_os_str())
    }
}
