//! Fallible ports of `alloc::ffi::CString` and `core::ffi::CStr` from Rust
//! 1.99.0.
//!
//! The representation and invariants follow the standard library:
//!
//! * [`CString`] owns a `Box<[u8]>` that is always non-empty, ends with a nul
//!   byte, and (for values built by safe constructors) contains no other nul.
//! * [`CStr`] is a `#[repr(transparent)]` wrapper around `[c_char]`.
//!
//! Differences from std, required by this crate's rules:
//!
//! * Every constructor that allocates takes an [`Alloc`] and is fallible.
//!   There is no `CString::new`, `Clone`, `ToOwned`, `Default`, or
//!   `From<&CStr>` implementation, because those cannot report allocation
//!   failure.
//! * [`CString::new_in`] validates the input *and* allocates, so it reports
//!   both failure modes through [`NewError`]. (std's `NulError` alone cannot
//!   represent an allocation failure.)
//! * APIs that need `String`, `Cow`, `Rc`, or `Arc` (`into_string`,
//!   `to_string_lossy`, `FromStr`, `TryFrom<CString> for String`, and the
//!   `Rc`/`Arc` conversions) are not ported. See
//!   `tests/c_string_EXCLUSIONS.md`.
//! * The panicking `Index<RangeFrom<usize>>` implementation for `CStr` is
//!   replaced by [`CStr::get`], which returns `Option<&CStr>`.
//! * `CStr::clone_into_in` does not reuse the target's spare capacity; it
//!   allocates a fresh buffer when the lengths differ. On allocation failure
//!   the target is left untouched and still valid (rather than unwinding).

use core::borrow::Borrow;
use core::ffi::c_char;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::mem::ManuallyDrop;
use core::num::NonZero;
use core::ops::{Deref, RangeFrom};
use core::ptr;
use core::slice;
use core::str::Utf8Error;

use crate::alloc::Alloc;
use crate::arc::Arc;
use crate::boxed::Box;
use crate::cow::{Cow, FallibleToOwned};
use crate::raw_vec::ReserveError;
use crate::rc::Rc;
use crate::string::String;
use crate::vec::Vec;

////////////////////////////////////////////////////////////////////////////////
// CStr
////////////////////////////////////////////////////////////////////////////////

/// A dynamically-sized view of a C string.
///
/// Ported from `core::ffi::CStr`. It can be constructed safely from a
/// nul-terminated byte slice ([`CStr::from_bytes_with_nul`]) or unsafely from
/// a raw pointer ([`CStr::from_ptr`]).
#[repr(transparent)]
pub struct CStr {
    inner: [c_char],
}

/// An error indicating that a nul byte was not in the expected position.
///
/// Ported from `core::ffi::FromBytesWithNulError`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FromBytesWithNulError {
    /// Data provided contains an interior nul byte at byte `position`.
    InteriorNul {
        /// The position of the interior nul byte.
        position: usize,
    },
    /// Data provided is not nul terminated.
    NotNulTerminated,
}

impl fmt::Display for FromBytesWithNulError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InteriorNul { position } => {
                write!(
                    f,
                    "data provided contains an interior nul byte at byte position {position}"
                )
            }
            Self::NotNulTerminated => f.write_str("data provided is not nul terminated"),
        }
    }
}

impl core::error::Error for FromBytesWithNulError {}

/// An error indicating that no nul byte was present.
///
/// Ported from `core::ffi::FromBytesUntilNulError`. Created by
/// [`CStr::from_bytes_until_nul`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FromBytesUntilNulError(());

impl fmt::Display for FromBytesUntilNulError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("data provided does not contain a nul")
    }
}

impl core::error::Error for FromBytesUntilNulError {}

/// Calculates the length of a nul-terminated string.
///
/// # Safety
///
/// `ptr` must be valid for reads of bytes up to and including the nul
/// terminator, and the nul must be within `isize::MAX` bytes of `ptr`.
#[inline]
const unsafe fn strlen(ptr: *const c_char) -> usize {
    let mut len = 0;
    // SAFETY: the caller guarantees a nul terminator exists within bounds.
    while unsafe { *ptr.add(len) } != 0 {
        len = len.saturating_add(1);
    }
    len
}

impl CStr {
    /// Wraps a raw C string with a safe C string wrapper.
    ///
    /// # Safety
    ///
    /// * The memory pointed to by `ptr` must contain a valid nul terminator at
    ///   the end of the string.
    /// * `ptr` must be valid for reads of bytes up to and including the nul
    ///   terminator; the whole range must be in a single allocation and `ptr`
    ///   must be non-null.
    /// * The memory must not be mutated for the duration of `'a`.
    /// * The nul terminator must be within `isize::MAX` bytes of `ptr`.
    #[inline]
    #[must_use]
    pub const unsafe fn from_ptr<'a>(ptr: *const c_char) -> &'a CStr {
        // SAFETY: guaranteed by the caller.
        let len = unsafe { strlen(ptr) };
        // SAFETY: the caller guarantees that the nul and everything before it
        // are readable, and that `len + 1` does not exceed `isize::MAX`.
        let bytes = unsafe { slice::from_raw_parts(ptr.cast::<u8>(), len.saturating_add(1)) };
        // SAFETY: the slice is nul-terminated, so the cast to `CStr` (which is
        // transparent over `[c_char]`) is valid.
        unsafe { Self::from_bytes_with_nul_unchecked(bytes) }
    }

    /// Creates a C string wrapper from a byte slice with any number of nuls.
    ///
    /// The resulting `CStr` ends at the first nul byte.
    pub fn from_bytes_until_nul(bytes: &[u8]) -> Result<&CStr, FromBytesUntilNulError> {
        match bytes.iter().position(|&b| b == 0) {
            Some(nul_pos) => {
                // `nul_pos < bytes.len()`, so `nul_pos + 1 <= bytes.len()`.
                match bytes.get(..nul_pos.saturating_add(1)) {
                    Some(subslice) => {
                        // SAFETY: the subslice ends with the first nul.
                        Ok(unsafe { Self::from_bytes_with_nul_unchecked(subslice) })
                    }
                    // Unreachable for a well-formed slice, but avoids a panic.
                    None => Err(FromBytesUntilNulError(())),
                }
            }
            None => Err(FromBytesUntilNulError(())),
        }
    }

    /// Creates a C string wrapper from a byte slice with exactly one nul byte,
    /// at the end.
    pub fn from_bytes_with_nul(bytes: &[u8]) -> Result<&Self, FromBytesWithNulError> {
        match bytes.iter().position(|&b| b == 0) {
            Some(nul_pos) if nul_pos.saturating_add(1) == bytes.len() => {
                // SAFETY: there is a single nul byte, at the end.
                Ok(unsafe { Self::from_bytes_with_nul_unchecked(bytes) })
            }
            Some(position) => Err(FromBytesWithNulError::InteriorNul { position }),
            None => Err(FromBytesWithNulError::NotNulTerminated),
        }
    }

    /// Unsafely creates a C string wrapper from a byte slice.
    ///
    /// # Safety
    ///
    /// The provided slice **must** be nul-terminated and must not contain any
    /// interior nul bytes.
    ///
    /// No runtime check is performed; unlike std there is not even a debug
    /// assertion, because this crate's public API is panic-free.
    #[inline]
    #[must_use]
    pub const unsafe fn from_bytes_with_nul_unchecked(bytes: &[u8]) -> &CStr {
        // SAFETY: `CStr` is transparent over `[c_char]`, and `c_char` is one
        // byte on every supported target. The caller guarantees the contents.
        unsafe { &*(bytes as *const [u8] as *const CStr) }
    }

    /// Returns the inner pointer to this C string.
    #[inline]
    #[must_use]
    pub const fn as_ptr(&self) -> *const c_char {
        self.inner.as_ptr()
    }

    /// Returns the length of `self`, not including the nul terminator.
    #[inline]
    #[must_use]
    pub const fn count_bytes(&self) -> usize {
        self.inner.len().saturating_sub(1)
    }

    /// Returns `true` if `self.to_bytes()` has a length of 0.
    #[inline]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count_bytes() == 0
    }

    /// Converts this C string to a byte slice without the trailing nul.
    #[inline]
    #[must_use]
    pub fn to_bytes(&self) -> &[u8] {
        // The invariant guarantees at least the nul terminator.
        match self.to_bytes_with_nul().split_last() {
            Some((_, rest)) => rest,
            None => &[],
        }
    }

    /// Converts this C string to a byte slice including the trailing nul.
    #[inline]
    #[must_use]
    pub fn to_bytes_with_nul(&self) -> &[u8] {
        // SAFETY: `c_char` is one byte and the length metadata is unchanged.
        unsafe { slice::from_raw_parts(self.inner.as_ptr().cast::<u8>(), self.inner.len()) }
    }

    /// Yields a `&str` slice if the `CStr` contains valid UTF-8.
    #[inline]
    pub fn to_str(&self) -> Result<&str, Utf8Error> {
        core::str::from_utf8(self.to_bytes())
    }

    /// Converts this C string to a lossy UTF-8 [`Cow`].
    ///
    /// Valid UTF-8 is returned without allocating; invalid sequences are
    /// replaced with U+FFFD using `alloc` if an owned string is needed.
    pub fn to_string_lossy(&self, alloc: Alloc) -> Result<Cow<'_, str>, ReserveError> {
        String::from_utf8_lossy(self.to_bytes(), alloc)
    }

    /// Copies this `CStr` into an `Rc<CStr>`, allocating with `alloc`.
    pub fn to_rc_in(&self, alloc: Alloc) -> Result<Rc<CStr>, ReserveError> {
        let bytes: Rc<[u8]> = Rc::from_slice_in(self.to_bytes_with_nul(), alloc)?;
        // SAFETY: `CStr` is `#[repr(transparent)]` over `[c_char]`, which has
        // the same size, alignment, and metadata as `[u8]`.
        let ptr = Rc::into_raw(bytes) as *const CStr;
        // SAFETY: `ptr` came from an `Rc` allocation made with `alloc`.
        Ok(unsafe { Rc::from_raw_in(ptr, alloc) })
    }

    /// Copies this `CStr` into an `Arc<CStr>`, allocating with `alloc`.
    pub fn to_arc_in(&self, alloc: Alloc) -> Result<Arc<CStr>, ReserveError> {
        let bytes: Arc<[u8]> = Arc::from_slice_in(self.to_bytes_with_nul(), alloc)?;
        // SAFETY: see `to_rc_in`.
        let ptr = Arc::into_raw(bytes) as *const CStr;
        // SAFETY: `ptr` came from an `Arc` allocation made with `alloc`.
        Ok(unsafe { Arc::from_raw_in(ptr, alloc) })
    }

    /// Returns `self`. Mirrors the (unstable) std method.
    #[inline]
    pub const fn as_c_str(&self) -> &CStr {
        self
    }

    /// Returns the suffix starting at `index.start`, if it is in bounds.
    ///
    /// This is the checked replacement for std's panicking
    /// `Index<RangeFrom<usize>>` implementation. `index.start` must be less
    /// than the length including the nul terminator (the std rule).
    pub fn get(&self, index: RangeFrom<usize>) -> Option<&CStr> {
        let bytes = self.to_bytes_with_nul();
        if index.start < bytes.len() {
            let tail = bytes.get(index.start..)?;
            // SAFETY: a non-empty tail of a valid `CStr` is still a valid
            // `CStr`.
            Some(unsafe { CStr::from_bytes_with_nul_unchecked(tail) })
        } else {
            None
        }
    }

    /// Copies this C string into a new [`CString`], allocating with `alloc`.
    ///
    /// This is the fallible counterpart of `<CStr as ToOwned>::to_owned`.
    pub fn to_owned_in(&self, alloc: Alloc) -> Result<CString, ReserveError> {
        Ok(CString {
            inner: Box::<[u8]>::from_slice_in(self.to_bytes_with_nul(), alloc)?,
        })
    }

    /// Copies this C string into a new [`Box<CStr>`], allocating with `alloc`.
    ///
    /// This is the fallible counterpart of `Box::<CStr>::from(&CStr)`.
    pub fn to_boxed_in(&self, alloc: Alloc) -> Result<Box<CStr>, ReserveError> {
        let bytes = Box::<[u8]>::from_slice_in(self.to_bytes_with_nul(), alloc)?;
        let (raw, alloc) = Box::into_raw_with_allocator(bytes);
        // SAFETY: `CStr` and `[u8]` have the same layout, and ownership is
        // transferred to the new box.
        Ok(unsafe { Box::from_raw_in(raw as *mut CStr, alloc) })
    }

    /// Copies `self` into `target`, allocating with `alloc` when the lengths
    /// differ.
    ///
    /// This is the fallible counterpart of `<CStr as ToOwned>::clone_into`.
    /// On allocation failure `target` is left unchanged and remains a valid
    /// `CString` (its trailing nul byte is intact).
    pub fn clone_into_in(&self, target: &mut CString, alloc: Alloc) -> Result<(), ReserveError> {
        let src = self.to_bytes_with_nul();
        if target.inner.len() == src.len() {
            target.inner.copy_from_slice(src);
            Ok(())
        } else {
            // Allocate before touching `target`, so a failure cannot leave it
            // without a terminator.
            let inner = Box::<[u8]>::from_slice_in(src, alloc)?;
            target.inner = inner;
            Ok(())
        }
    }
}

impl Default for &CStr {
    /// The empty C string (`c""`), which does not allocate.
    fn default() -> Self {
        const EMPTY: &[u8] = b"\0";
        // SAFETY: `EMPTY` is a static nul-terminated byte slice.
        unsafe { CStr::from_bytes_with_nul_unchecked(EMPTY) }
    }
}

impl PartialEq for CStr {
    #[inline]
    fn eq(&self, other: &CStr) -> bool {
        self.to_bytes() == other.to_bytes()
    }
}

impl Eq for CStr {}

impl PartialEq<&Self> for CStr {
    #[inline]
    fn eq(&self, other: &&Self) -> bool {
        *self == **other
    }
}

impl PartialOrd for CStr {
    #[inline]
    fn partial_cmp(&self, other: &CStr) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CStr {
    #[inline]
    fn cmp(&self, other: &CStr) -> core::cmp::Ordering {
        self.to_bytes().cmp(other.to_bytes())
    }
}

impl Hash for CStr {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Hash the same representation as `CString` (which derives `Hash`
        // over its `Box<[u8]>`) so equal values hash equally.
        self.to_bytes_with_nul().hash(state);
    }
}

impl AsRef<CStr> for CStr {
    #[inline]
    fn as_ref(&self) -> &CStr {
        self
    }
}

impl fmt::Debug for CStr {
    /// Shows the bytes as a string, with invalid UTF-8 as hex escapes.
    ///
    /// This mirrors `core::bstr::ByteStr`'s `Debug` implementation, which is
    /// what std uses for `CStr`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"")?;
        for chunk in self.to_bytes().utf8_chunks() {
            for c in chunk.valid().chars() {
                match c {
                    '\0' => write!(f, "\\0")?,
                    '\x01'..='\x7f' => write!(f, "{}", (c as u8).escape_ascii())?,
                    _ => write!(f, "{}", c.escape_debug())?,
                }
            }
            write!(f, "{}", chunk.invalid().escape_ascii())?;
        }
        write!(f, "\"")
    }
}

////////////////////////////////////////////////////////////////////////////////
// Errors
////////////////////////////////////////////////////////////////////////////////

/// An error indicating that an interior nul byte was found.
///
/// Ported from `alloc::ffi::NulError`. The bytes are kept so that they can be
/// recovered with [`NulError::into_vec`]. Unlike std this type is not `Clone`,
/// because cloning the bytes allocates and cannot report failure.
#[derive(PartialEq, Eq, Debug)]
pub struct NulError(usize, Vec<u8>);

impl NulError {
    /// Returns the position of the nul byte that caused the failure.
    #[must_use]
    pub fn nul_position(&self) -> usize {
        self.0
    }

    /// Consumes this error, returning the underlying bytes.
    #[must_use = "`self` will be dropped if the result is not used"]
    pub fn into_vec(self) -> Vec<u8> {
        self.1
    }
}

impl fmt::Display for NulError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "nul byte found in provided data at position: {}", self.0)
    }
}

impl core::error::Error for NulError {}

/// Error returned by [`CString::new_in`].
///
/// std's `CString::new` can only fail because of an interior nul byte, so it
/// returns `NulError`. Our constructor also allocates, so allocation failures
/// are represented separately.
#[derive(PartialEq, Eq, Debug)]
pub enum NewError {
    /// The input contained an interior nul byte.
    Nul(NulError),
    /// The allocator could not provide memory.
    Reserve(ReserveError),
}

impl NewError {
    /// If this is a [`NewError::Nul`], returns the position of the nul byte.
    #[must_use]
    pub fn nul_position(&self) -> Option<usize> {
        match self {
            NewError::Nul(e) => Some(e.nul_position()),
            NewError::Reserve(_) => None,
        }
    }

    /// Converts into the underlying [`NulError`], if any.
    pub fn into_nul_error(self) -> Result<NulError, ReserveError> {
        match self {
            NewError::Nul(e) => Ok(e),
            NewError::Reserve(e) => Err(e),
        }
    }
}

impl From<NulError> for NewError {
    fn from(e: NulError) -> Self {
        NewError::Nul(e)
    }
}

impl From<ReserveError> for NewError {
    fn from(e: ReserveError) -> Self {
        NewError::Reserve(e)
    }
}

impl fmt::Display for NewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NewError::Nul(e) => fmt::Display::fmt(e, f),
            NewError::Reserve(e) => fmt::Display::fmt(e, f),
        }
    }
}

impl core::error::Error for NewError {}

#[derive(PartialEq, Eq, Debug)]
enum FromBytesWithNulErrorKind {
    InteriorNul(usize),
    NotNulTerminated,
}

/// An error indicating that a nul byte was not in the expected position, when
/// converting a [`Vec<u8>`] into a [`CString`].
///
/// Ported from `alloc::ffi::FromVecWithNulError`. The bytes are retained so
/// they can be recovered with [`FromVecWithNulError::into_bytes`]. Not `Clone`
/// for the same reason as [`NulError`].
#[derive(PartialEq, Eq, Debug)]
pub struct FromVecWithNulError {
    error_kind: FromBytesWithNulErrorKind,
    bytes: Vec<u8>,
}

impl FromVecWithNulError {
    /// Returns a slice of the bytes that were attempted to be converted.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }

    /// Consumes this error, returning the bytes that were attempted to be
    /// converted.
    #[must_use = "`self` will be dropped if the result is not used"]
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

impl fmt::Display for FromVecWithNulError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.error_kind {
            FromBytesWithNulErrorKind::InteriorNul(pos) => {
                write!(
                    f,
                    "data provided contains an interior nul byte at pos {pos}"
                )
            }
            FromBytesWithNulErrorKind::NotNulTerminated => {
                f.write_str("data provided is not nul terminated")
            }
        }
    }
}

impl core::error::Error for FromVecWithNulError {}

/// Error returned by [`CString::into_string`].
#[derive(Debug)]
pub struct IntoStringError {
    cstring: CString,
    error: Utf8Error,
}

impl IntoStringError {
    /// Returns the original `CString`, unchanged.
    #[must_use]
    pub fn into_cstring(self) -> CString {
        self.cstring
    }

    /// Returns the UTF-8 validation error.
    #[must_use]
    pub fn utf8_error(&self) -> Utf8Error {
        self.error
    }

    /// Returns the original bytes, including the trailing nul.
    #[must_use]
    pub fn into_vec(self) -> Vec<u8> {
        self.cstring.into_bytes_with_nul()
    }
}

impl fmt::Display for IntoStringError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.error, f)
    }
}

impl core::error::Error for IntoStringError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        Some(&self.error)
    }
}

////////////////////////////////////////////////////////////////////////////////
// CString
////////////////////////////////////////////////////////////////////////////////

/// An owned, C-compatible, nul-terminated string with no nul bytes in the
/// middle.
///
/// # Invariants
///
/// 1. `inner` is non-empty and ends with a nul byte.
/// 2. Safe constructors also guarantee that no other nul byte is present.
///
/// Construct with [`CString::new_in`], [`CString::with_capacity_in`],
/// [`CString::from_vec_unchecked`], or [`CString::from_vec_with_nul`].
/// Every allocating operation is fallible and keeps the std name.
#[derive(PartialEq, PartialOrd, Eq, Ord)]
pub struct CString {
    inner: Box<[u8]>,
}

/// Converts a `Vec<u8>` into a `Box<[u8]>` without shrinking.
///
/// Our allocator's deallocation is size-free, so keeping a larger allocation
/// behind a shorter boxed slice is sound. This lets constructors avoid a
/// fallible reallocation and matches std's zero-copy behavior.
fn vec_into_box_no_shrink(v: Vec<u8>) -> Box<[u8]> {
    let me = ManuallyDrop::new(v);
    let len = me.len();
    let ptr = me.as_ptr() as *mut u8;
    let alloc = me.allocator();
    let slice = ptr::slice_from_raw_parts_mut(ptr, len);
    // SAFETY: the buffer holds `len` initialized bytes, and ownership of the
    // allocation is transferred to the box.
    unsafe { Box::from_raw_in(slice, alloc) }
}

impl CString {
    /// Creates a new C-compatible string from a container of bytes.
    ///
    /// This is the fallible counterpart of `CString::new`: it copies `t` into
    /// a buffer allocated with `alloc`, checks for interior nul bytes, and
    /// appends the trailing nul.
    ///
    /// # Errors
    ///
    /// * [`NewError::Nul`] if the input contains an interior nul byte. The
    ///   error carries the copied bytes and the byte position.
    /// * [`NewError::Reserve`] if the allocation fails.
    pub fn new_in<T: AsRef<[u8]>>(t: T, alloc: Alloc) -> Result<CString, NewError> {
        let bytes = t.as_ref();
        let capacity = bytes
            .len()
            .checked_add(1)
            .ok_or(NewError::Reserve(ReserveError::CapacityOverflow))?;

        // Allocate before validating, like std's specialization: this keeps
        // the allocation path in one place and preserves the bytes in the
        // returned `NulError`.
        let mut buffer = Vec::with_capacity_in(capacity, alloc).map_err(NewError::Reserve)?;
        buffer.extend_from_slice(bytes).map_err(NewError::Reserve)?;

        match bytes.iter().position(|&b| b == 0) {
            Some(i) => Err(NewError::Nul(NulError(i, buffer))),
            None => {
                // Capacity was reserved for the terminator.
                buffer.push(0).map_err(NewError::Reserve)?;
                // SAFETY: `buffer` ends with exactly one nul byte.
                Ok(unsafe { CString::from_vec_with_nul_unchecked(buffer) })
            }
        }
    }

    /// Creates an empty `CString` with at least `capacity` bytes of storage,
    /// allocated with `alloc`.
    ///
    /// The observable length is 1 (the nul terminator). Because `CString`
    /// stores a `Box<[u8]>`, the spare capacity is not exposed by later
    /// operations, but the initial allocation is sized as requested.
    pub fn with_capacity_in(capacity: usize, alloc: Alloc) -> Result<Self, ReserveError> {
        let capacity = capacity.max(1);
        let mut buffer = Vec::with_capacity_in(capacity, alloc)?;
        buffer.push(0)?;
        // SAFETY: the buffer contains exactly one nul byte, at the end.
        Ok(unsafe { Self::from_vec_with_nul_unchecked(buffer) })
    }

    /// Creates a C-compatible string by consuming a byte vector, without
    /// checking for interior nul bytes.
    ///
    /// A trailing nul byte is appended by this function, growing the vector
    /// (with its own allocator) if necessary.
    ///
    /// # Safety
    ///
    /// `v` must not contain any nul bytes.
    pub unsafe fn from_vec_in(mut v: Vec<u8>) -> Result<Self, ReserveError> {
        v.push(0)?;
        // SAFETY: the caller guarantees there were no interior nuls, and we
        // just appended the terminator.
        Ok(unsafe { Self::from_vec_with_nul_unchecked(v) })
    }

    /// Fallible counterpart of `CString::from_vec_unchecked`.
    ///
    /// This is an alias for [`CString::from_vec_in`] that keeps the standard
    /// library name; the vector carries its own allocator, so there is no
    /// separate `Alloc` parameter.
    ///
    /// # Safety
    ///
    /// `v` must not contain any nul bytes.
    #[inline]
    pub unsafe fn from_vec_unchecked(v: Vec<u8>) -> Result<Self, ReserveError> {
        // SAFETY: guaranteed by the caller.
        unsafe { Self::from_vec_in(v) }
    }

    /// Converts a vector that already ends with a nul byte into a `CString`,
    /// without checking the invariants.
    ///
    /// # Safety
    ///
    /// `v` must have one nul byte as its last element, and no other nul byte.
    #[must_use]
    pub unsafe fn from_vec_with_nul_unchecked(v: Vec<u8>) -> Self {
        Self {
            inner: vec_into_box_no_shrink(v),
        }
    }

    /// Converts a vector into a `CString`, checking that it contains exactly
    /// one nul byte, at the end.
    pub fn from_vec_with_nul(v: Vec<u8>) -> Result<Self, FromVecWithNulError> {
        match v.as_slice().iter().position(|&b| b == 0) {
            Some(nul_pos) if nul_pos.saturating_add(1) == v.len() => {
                // SAFETY: there is exactly one nul byte, at the end.
                Ok(unsafe { Self::from_vec_with_nul_unchecked(v) })
            }
            Some(nul_pos) => Err(FromVecWithNulError {
                error_kind: FromBytesWithNulErrorKind::InteriorNul(nul_pos),
                bytes: v,
            }),
            None => Err(FromVecWithNulError {
                error_kind: FromBytesWithNulErrorKind::NotNulTerminated,
                bytes: v,
            }),
        }
    }

    /// Converts a `Vec<NonZero<u8>>` into a `CString` without checking for
    /// interior nul bytes.
    ///
    /// The type-level invariant of `NonZero<u8>` guarantees there are none;
    /// only the trailing nul is appended, which may allocate.
    pub fn from_vec_of_nonzero_in(v: Vec<NonZero<u8>>) -> Result<Self, ReserveError> {
        let (ptr, len, cap, alloc) = v.into_raw_parts_in();
        // SAFETY: `NonZero<u8>` has the same layout as `u8`, and ownership of
        // the buffer is transferred.
        let bytes: Vec<u8> = unsafe { Vec::from_raw_parts_in(ptr.cast::<u8>(), len, cap, alloc) };
        // SAFETY: `NonZero<u8>` values are never zero.
        unsafe { Self::from_vec_in(bytes) }
    }

    /// Retakes ownership of a `CString` that was transferred to C via
    /// [`CString::into_raw`], using `alloc` as the allocator.
    ///
    /// The length is recalculated with `strlen`.
    ///
    /// # Safety
    ///
    /// `ptr` must come from [`CString::into_raw`]/
    /// [`CString::into_raw_with_allocator`] on a string built with `alloc`,
    /// must not be dangling, and the memory must not be accessed through any
    /// other pointer while the returned `CString` lives. The string's length
    /// must not have been modified.
    #[must_use = "call `drop(from_raw_in(ptr, alloc))` if you intend to drop the `CString`"]
    pub unsafe fn from_raw_in(ptr: *mut c_char, alloc: Alloc) -> CString {
        // SAFETY: the caller guarantees a valid nul-terminated string.
        let len = unsafe { strlen(ptr) };
        let len = len.saturating_add(1);
        let slice = ptr::slice_from_raw_parts_mut(ptr.cast::<u8>(), len);
        CString {
            // SAFETY: the pointer came from this crate's allocation path and
            // ownership is transferred.
            inner: unsafe { Box::from_raw_in(slice, alloc) },
        }
    }

    /// Consumes the `CString` and transfers ownership to a C caller.
    ///
    /// The allocator is not recoverable from the pointer; use
    /// [`CString::into_raw_with_allocator`] if you need it for a later
    /// [`CString::from_raw_in`].
    #[inline]
    #[must_use = "`self` will be dropped if the result is not used"]
    pub fn into_raw(self) -> *mut c_char {
        let (raw, _alloc) = Box::into_raw_with_allocator(self.into_inner());
        raw as *mut c_char
    }

    /// Consumes the `CString`, returning the raw pointer and its allocator.
    #[must_use = "losing the pointer will leak memory"]
    #[inline]
    pub fn into_raw_with_allocator(self) -> (*mut c_char, Alloc) {
        let (raw, alloc) = Box::into_raw_with_allocator(self.into_inner());
        (raw as *mut c_char, alloc)
    }

    /// Consumes the `CString` and returns the underlying bytes without the
    /// trailing nul terminator.
    #[must_use = "`self` will be dropped if the result is not used"]
    pub fn into_bytes(self) -> Vec<u8> {
        let mut vec = self.into_inner().into_vec();
        let _nul = vec.pop();
        vec
    }

    /// Consumes the `CString` and returns the underlying bytes including the
    /// trailing nul terminator.
    #[must_use = "`self` will be dropped if the result is not used"]
    pub fn into_bytes_with_nul(self) -> Vec<u8> {
        self.into_inner().into_vec()
    }

    /// Converts this C string to a lossy UTF-8 [`Cow`].
    pub fn to_string_lossy(&self, alloc: Alloc) -> Result<Cow<'_, str>, ReserveError> {
        self.as_c_str().to_string_lossy(alloc)
    }

    /// Converts this `CString` into an `Rc<CStr>`, allocating with `alloc`.
    ///
    /// This is the fallible counterpart of std's `CString::into_rc`.
    pub fn into_rc_in(self, alloc: Alloc) -> Result<Rc<CStr>, ReserveError> {
        let bytes: Rc<[u8]> = Rc::from_slice_in(self.as_bytes_with_nul(), alloc)?;
        drop(self);
        // SAFETY: `CStr` is `#[repr(transparent)]` over `[c_char]`, and
        // `c_char` has the same size/alignment as `u8`; the pointed-to region
        // has `len` bytes. The fat-pointer metadata is the byte length in both
        // cases.
        let ptr = Rc::into_raw(bytes) as *const CStr;
        // SAFETY: `ptr` came from an `Rc` allocation made with `alloc`.
        Ok(unsafe { Rc::from_raw_in(ptr, alloc) })
    }

    /// Converts this `CString` into an `Arc<CStr>`, allocating with `alloc`.
    pub fn into_arc_in(self, alloc: Alloc) -> Result<Arc<CStr>, ReserveError> {
        let bytes: Arc<[u8]> = Arc::from_slice_in(self.as_bytes_with_nul(), alloc)?;
        drop(self);
        // SAFETY: see `into_rc_in`.
        let ptr = Arc::into_raw(bytes) as *const CStr;
        // SAFETY: `ptr` came from an `Arc` allocation made with `alloc`.
        Ok(unsafe { Arc::from_raw_in(ptr, alloc) })
    }

    /// Consumes the `CString` and converts it into a [`String`] without
    /// allocating or revalidating the bytes twice.
    ///
    /// If the contents are not valid UTF-8, the original `CString` is returned
    /// in the error.
    pub fn into_string(self) -> Result<String, IntoStringError> {
        let mut bytes = self.into_bytes_with_nul();
        let payload_len = bytes.len() - 1;
        match core::str::from_utf8(&bytes[..payload_len]) {
            Ok(_) => {
                let _nul = bytes.pop();
                // SAFETY: the prefix was just validated as UTF-8, and the
                // trailing nul byte was removed.
                Ok(unsafe { String::from_utf8_unchecked(bytes) })
            }
            Err(error) => Err(IntoStringError {
                // SAFETY: the buffer still ends in its original nul byte.
                cstring: unsafe { CString::from_vec_with_nul_unchecked(bytes) },
                error,
            }),
        }
    }

    /// Returns the contents as a byte slice without the trailing nul.
    #[inline]
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        // The invariant guarantees at least the nul terminator.
        match self.inner.split_last() {
            Some((_, rest)) => rest,
            None => &[],
        }
    }

    /// Returns the contents as a byte slice including the trailing nul.
    #[inline]
    #[must_use]
    pub fn as_bytes_with_nul(&self) -> &[u8] {
        self.inner.as_ref()
    }

    /// Extracts a [`CStr`] slice containing the entire string.
    #[inline]
    #[must_use]
    pub fn as_c_str(&self) -> &CStr {
        // SAFETY: the inner buffer is non-empty, nul-terminated, and contains
        // only one nul byte.
        unsafe { CStr::from_bytes_with_nul_unchecked(self.as_bytes_with_nul()) }
    }

    /// Returns the allocator used by this string.
    #[inline]
    pub fn allocator(&self) -> Alloc {
        Box::allocator(&self.inner)
    }

    /// Converts this `CString` into a boxed [`CStr`] without reallocating.
    #[must_use = "`self` will be dropped if the result is not used"]
    pub fn into_boxed_c_str(self) -> Box<CStr> {
        let (raw, alloc) = Box::into_raw_with_allocator(self.into_inner());
        // SAFETY: `CStr` has the same layout as `[u8]`, and ownership of the
        // allocation is transferred.
        unsafe { Box::from_raw_in(raw as *mut CStr, alloc) }
    }

    /// Converts a [`Box<CStr>`] into a `CString` without reallocating.
    #[must_use]
    pub fn from_boxed_c_str(s: Box<CStr>) -> CString {
        let (raw, alloc) = Box::into_raw_with_allocator(s);
        let slice = raw as *mut [u8];
        CString {
            // SAFETY: `[u8]` has the same layout as `CStr`, and ownership of
            // the allocation is transferred.
            inner: unsafe { Box::from_raw_in(slice, alloc) },
        }
    }

    /// Copies `s` into a new `CString`, allocating with `alloc`.
    ///
    /// This is the fallible counterpart of `From<&CStr> for CString`.
    pub fn from_c_str_in(s: &CStr, alloc: Alloc) -> Result<CString, ReserveError> {
        s.to_owned_in(alloc)
    }

    /// Creates an empty `CString`, allocating with `alloc`.
    ///
    /// This is the fallible counterpart of `Default for CString`.
    pub fn default_in(alloc: Alloc) -> Result<CString, ReserveError> {
        let empty: &CStr = Default::default();
        empty.to_owned_in(alloc)
    }

    /// Clones this string, allocating with `alloc`.
    ///
    /// This is the fallible counterpart of `Clone for CString`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<CString, ReserveError> {
        Ok(CString {
            inner: Box::<[u8]>::from_slice_in(self.as_bytes_with_nul(), alloc)?,
        })
    }

    /// Clones `source` into `self`, allocating with `alloc` when needed.
    ///
    /// This is the fallible counterpart of `Clone::clone_from`. On allocation
    /// failure `self` is left unchanged and valid.
    pub fn clone_from_in(&mut self, source: &CString, alloc: Alloc) -> Result<(), ReserveError> {
        source.as_c_str().clone_into_in(self, alloc)
    }

    /// Consumes the `CString`, returning the inner boxed bytes.
    #[inline]
    fn into_inner(self) -> Box<[u8]> {
        let this = ManuallyDrop::new(self);
        // SAFETY: `this` is never dropped, so reading the field moves it out
        // exactly once.
        unsafe { ptr::read(&this.inner) }
    }
}

impl Drop for CString {
    /// Turns the buffer into an empty string before freeing it, so a
    /// use-after-free through a stale `&CStr` sees `"\0"` instead of
    /// arbitrary data. Mirrors std.
    #[inline]
    fn drop(&mut self) {
        if let Some(first) = self.inner.first_mut() {
            *first = 0;
        }
    }
}

impl Hash for CString {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Match `CStr`'s hashing (bytes including the terminator).
        self.as_bytes_with_nul().hash(state);
    }
}

impl Deref for CString {
    type Target = CStr;

    #[inline]
    fn deref(&self) -> &CStr {
        self.as_c_str()
    }
}

impl Borrow<CStr> for CString {
    #[inline]
    fn borrow(&self) -> &CStr {
        self
    }
}

impl AsRef<CStr> for CString {
    #[inline]
    fn as_ref(&self) -> &CStr {
        self
    }
}

impl fmt::Debug for CString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_c_str(), f)
    }
}

impl From<CString> for Vec<u8> {
    #[inline]
    fn from(s: CString) -> Vec<u8> {
        s.into_bytes()
    }
}

impl From<CString> for Box<CStr> {
    #[inline]
    fn from(s: CString) -> Box<CStr> {
        s.into_boxed_c_str()
    }
}

impl From<Box<CStr>> for CString {
    #[inline]
    fn from(s: Box<CStr>) -> CString {
        CString::from_boxed_c_str(s)
    }
}

impl PartialEq<CStr> for CString {
    #[inline]
    fn eq(&self, other: &CStr) -> bool {
        **self == *other
    }
}

impl PartialEq<&CStr> for CString {
    #[inline]
    fn eq(&self, other: &&CStr) -> bool {
        **self == **other
    }
}

impl PartialEq<CString> for CStr {
    #[inline]
    fn eq(&self, other: &CString) -> bool {
        *self == **other
    }
}

////////////////////////////////////////////////////////////////////////////////
// Box<CStr> helpers
////////////////////////////////////////////////////////////////////////////////

impl Box<CStr> {
    /// Creates an empty boxed C string, allocating with `alloc`.
    ///
    /// Fallible counterpart of `Default for Box<CStr>`.
    pub fn default_in(alloc: Alloc) -> Result<Self, ReserveError> {
        let empty: &CStr = Default::default();
        empty.to_boxed_in(alloc)
    }

    /// Clones the boxed C string, allocating with `alloc`.
    ///
    /// Fallible counterpart of `Clone for Box<CStr>`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError> {
        self.as_ref().to_boxed_in(alloc)
    }

    /// Converts a `Box<CStr>` into a `CString` without reallocating.
    ///
    /// Fallible counterpart of `CStr::into_c_string`; provided as an
    /// associated function because arbitrary self types are not stable.
    #[must_use]
    pub fn into_c_string(this: Self) -> CString {
        CString::from_boxed_c_str(this)
    }
}

////////////////////////////////////////////////////////////////////////////////
// Fallible `ToOwned` support
////////////////////////////////////////////////////////////////////////////////

/// Fallible counterpart of `impl ToOwned for CStr` from the standard library.
impl FallibleToOwned for CStr {
    type Owned = CString;

    fn to_owned_in(&self, alloc: Alloc) -> Result<CString, ReserveError> {
        CStr::to_owned_in(self, alloc)
    }

    fn clone_into_in(&self, target: &mut CString, alloc: Alloc) -> Result<(), ReserveError> {
        CStr::clone_into_in(self, target, alloc)
    }
}

impl<'a> From<&'a CStr> for Cow<'a, CStr> {
    fn from(s: &'a CStr) -> Self {
        Cow::Borrowed(s)
    }
}

impl From<CString> for Cow<'_, CStr> {
    fn from(s: CString) -> Self {
        Cow::Owned(s)
    }
}

impl<'a> From<&'a CString> for Cow<'a, CStr> {
    fn from(s: &'a CString) -> Self {
        Cow::Borrowed(s.as_c_str())
    }
}
