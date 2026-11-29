//! Fallible port of `alloc::string` from Rust 1.99.0.
//!
//! [`String`] is the same UTF-8 string type as in the standard library, built
//! on this crate's fallible [`Vec<u8>`](crate::Vec).
//!
//! Deviations forced by the crate's rules (see `tests/string_EXCLUSIONS.md`):
//!
//! * There is no `String::new`; use [`String::new_in`] with an [`Alloc`].
//! * Every operation that can allocate returns `Result` and keeps the std
//!   name: [`push`](String::push), [`push_str`](String::push_str),
//!   [`reserve`](String::reserve), [`shrink_to_fit`](String::shrink_to_fit),
//!   and so on.
//! * Operations that std implements by panicking are fallible or optional:
//!   [`truncate`](String::truncate) and [`drain`](String::drain) return
//!   `Result`, [`remove`](String::remove) returns `Result<char, _>`, and
//!   slicing is exposed through [`get`](String::get) / [`get_mut`](String::get_mut).
//! * Allocating trait implementations (`Clone`, `From`, `FromIterator`,
//!   `Extend`, `ToString::to_string`, `FromStr`, `Index`) are replaced by
//!   inherent `*_in`/`clone_in` methods that take an [`Alloc`].
//! * `std::borrow::Cow` lives in `alloc`, which this crate does not use, so
//!   [`from_utf8_lossy`](String::from_utf8_lossy) returns this crate's generic
//!   [`Cow<'_, str>`](crate::Cow).

use core::borrow::Borrow;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::iter::FusedIterator;
use core::ops::{Bound, Deref, DerefMut, Range, RangeBounds};
use core::ptr;
use core::str;
use core::str::Chars;

use crate::alloc::Alloc;
use crate::boxed::Box;
use crate::cow::{Cow, FallibleToOwned};
use crate::raw_vec::ReserveError;
use crate::vec::{self, Vec};

/// A possible error value when converting a `String` from a UTF-8 byte vector.
#[derive(Debug, PartialEq, Eq)]
pub struct FromUtf8Error {
    bytes: Vec<u8>,
    error: str::Utf8Error,
}

/// A possible error value when converting a `String` from UTF-16 data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FromUtf16Error {
    kind: FromUtf16ErrorKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FromUtf16ErrorKind {
    LoneSurrogate,
    OddBytes,
    Reserve(ReserveError),
}

/// The error type used by [`String::from_str_in`](String::from_str_in) and
/// similar conversions. `str` itself is always valid, so parsing cannot fail.
pub type ParseError = core::convert::Infallible;

/// Error returned when a byte index is not a valid position in a `String`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexError {
    /// The index (or range end) is greater than the length of the string.
    OutOfBounds,
    /// The index is not on a UTF-8 code-point boundary.
    NotCharBoundary,
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IndexError::OutOfBounds => f.write_str("byte index is out of bounds"),
            IndexError::NotCharBoundary => f.write_str("byte index is not a char boundary"),
        }
    }
}

impl core::error::Error for IndexError {}

/// Combined error for `String` operations that both validate an index and may
/// allocate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StringError {
    /// The requested index or range is invalid.
    Index(IndexError),
    /// The allocator could not provide memory.
    Reserve(ReserveError),
}

impl StringError {
    /// Returns the underlying allocation error, if this failure was caused by
    /// allocation.
    #[inline]
    pub const fn reserve_error(&self) -> Option<ReserveError> {
        match self {
            StringError::Reserve(e) => Some(*e),
            StringError::Index(_) => None,
        }
    }
}

impl From<ReserveError> for StringError {
    fn from(e: ReserveError) -> Self {
        StringError::Reserve(e)
    }
}

impl From<IndexError> for StringError {
    fn from(e: IndexError) -> Self {
        StringError::Index(e)
    }
}

impl From<crate::vec::VecError> for StringError {
    fn from(e: crate::vec::VecError) -> Self {
        match e {
            crate::vec::VecError::Index(_) | crate::vec::VecError::Range(_) => {
                // `String` validates its own indices and ranges, so these
                // variants only appear if an internal invariant is broken.
                StringError::Index(IndexError::OutOfBounds)
            }
            crate::vec::VecError::Reserve(e) => StringError::Reserve(e),
        }
    }
}

impl fmt::Display for StringError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StringError::Index(e) => fmt::Display::fmt(e, f),
            StringError::Reserve(e) => fmt::Display::fmt(e, f),
        }
    }
}

impl core::error::Error for StringError {}

/// Normalizes a [`RangeBounds<usize>`] against `len`.
///
/// Returns `None` where `core::slice::range` would panic.
fn resolve_range<R: RangeBounds<usize>>(range: R, len: usize) -> Option<Range<usize>> {
    let start = match range.start_bound() {
        Bound::Included(&n) => n,
        Bound::Excluded(&n) => n.checked_add(1)?,
        Bound::Unbounded => 0,
    };
    let end = match range.end_bound() {
        Bound::Included(&n) => n.checked_add(1)?,
        Bound::Excluded(&n) => n,
        Bound::Unbounded => len,
    };
    if start > end || end > len {
        None
    } else {
        Some(start..end)
    }
}

/// A UTF-8-encoded, growable string.
///
/// Constructors take an [`Alloc`]; there is no `String::new`. All operations
/// that may allocate are fallible and return [`ReserveError`].
#[derive(PartialEq, PartialOrd, Eq, Ord)]
pub struct String {
    vec: Vec<u8>,
}

impl String {
    ////////////////////////////////////////////////////////////////////////
    // Constructors
    ////////////////////////////////////////////////////////////////////////

    /// Creates a new empty `String` using `alloc`.
    #[inline]
    pub const fn new_in(alloc: Alloc) -> String {
        String {
            vec: Vec::new_in(alloc),
        }
    }

    /// Creates a new empty `String` with at least `capacity` bytes of buffer.
    #[inline]
    pub fn with_capacity_in(capacity: usize, alloc: Alloc) -> Result<String, ReserveError> {
        Ok(String {
            vec: Vec::with_capacity_in(capacity, alloc)?,
        })
    }

    /// Converts a vector of bytes to a `String`, checking that it is UTF-8.
    ///
    /// This cannot allocate, so it does not need a separate allocator
    /// parameter: the resulting `String` keeps the vector's allocator.
    #[inline]
    pub fn from_utf8(vec: Vec<u8>) -> Result<String, FromUtf8Error> {
        match str::from_utf8(&vec) {
            Ok(..) => Ok(String { vec }),
            Err(error) => Err(FromUtf8Error { bytes: vec, error }),
        }
    }

    /// Converts a vector of bytes to a `String` without checking UTF-8.
    ///
    /// # Safety
    ///
    /// `bytes` must contain valid UTF-8.
    #[inline]
    pub unsafe fn from_utf8_unchecked(bytes: Vec<u8>) -> String {
        String { vec: bytes }
    }

    /// Converts a slice of bytes to a string, replacing invalid UTF-8 with
    /// U+FFFD.
    pub fn from_utf8_lossy<'a>(v: &'a [u8], alloc: Alloc) -> Result<Cow<'a, str>, ReserveError> {
        if let Ok(s) = str::from_utf8(v) {
            return Ok(Cow::Borrowed(s));
        }
        let mut res = String::with_capacity_in(v.len(), alloc)?;
        push_str_lossy(&mut res, v)?;
        Ok(Cow::Owned(res))
    }

    /// Converts a byte vector to a string, replacing invalid UTF-8 with
    /// U+FFFD. Reuses the vector's allocation when it is already valid UTF-8.
    pub fn from_utf8_lossy_owned(v: Vec<u8>) -> Result<String, ReserveError> {
        if str::from_utf8(&v).is_ok() {
            // SAFETY: validated above.
            return Ok(unsafe { String::from_utf8_unchecked(v) });
        }
        let mut res = String::with_capacity_in(v.len(), v.allocator())?;
        push_str_lossy(&mut res, &v)?;
        Ok(res)
    }

    /// Decodes native-endian UTF-16 into a `String`, failing on invalid data.
    pub fn from_utf16(v: &[u16], alloc: Alloc) -> Result<String, FromUtf16Error> {
        from_utf16_iter(v.iter().copied(), alloc)
    }

    /// Decodes native-endian UTF-16 into a `String`, replacing invalid data
    /// with U+FFFD.
    pub fn from_utf16_lossy(v: &[u16], alloc: Alloc) -> Result<String, ReserveError> {
        from_utf16_lossy_iter(v.iter().copied(), alloc)
    }

    /// Decodes UTF-16LE bytes into a `String`, failing on invalid data.
    pub fn from_utf16le(v: &[u8], alloc: Alloc) -> Result<String, FromUtf16Error> {
        from_utf16_endian(v, alloc, true)
    }

    /// Decodes UTF-16LE bytes into a `String`, replacing invalid data with
    /// U+FFFD.
    pub fn from_utf16le_lossy(v: &[u8], alloc: Alloc) -> Result<String, ReserveError> {
        from_utf16_endian_lossy(v, alloc, true)
    }

    /// Decodes UTF-16BE bytes into a `String`, failing on invalid data.
    pub fn from_utf16be(v: &[u8], alloc: Alloc) -> Result<String, FromUtf16Error> {
        from_utf16_endian(v, alloc, false)
    }

    /// Decodes UTF-16BE bytes into a `String`, replacing invalid data with
    /// U+FFFD.
    pub fn from_utf16be_lossy(v: &[u8], alloc: Alloc) -> Result<String, ReserveError> {
        from_utf16_endian_lossy(v, alloc, false)
    }

    /// Copies `s` into a new `String`, allocating with `alloc`.
    pub fn from_str_in(s: &str, alloc: Alloc) -> Result<String, ReserveError> {
        let mut vec = Vec::with_capacity_in(s.len(), alloc)?;
        vec.extend_from_slice(s.as_bytes())?;
        // SAFETY: the bytes came from a `&str`.
        Ok(unsafe { String::from_utf8_unchecked(vec) })
    }

    /// Builds a `String` from an iterator of `char`s, allocating with `alloc`.
    pub fn from_chars_in<I>(iter: I, alloc: Alloc) -> Result<String, ReserveError>
    where
        I: IntoIterator<Item = char>,
    {
        let mut out = String::new_in(alloc);
        out.extend(iter)?;
        Ok(out)
    }

    /// Builds a `String` from an iterator of string slices, allocating with
    /// `alloc`.
    pub fn from_strs_in<'a, I>(iter: I, alloc: Alloc) -> Result<String, ReserveError>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut out = String::new_in(alloc);
        out.extend_str(iter)?;
        Ok(out)
    }

    /// Builds a one-character `String`, allocating with `alloc`.
    pub fn from_char_in(c: char, alloc: Alloc) -> Result<String, ReserveError> {
        let mut out = String::with_capacity_in(c.len_utf8(), alloc)?;
        out.push(c)?;
        Ok(out)
    }

    /// Converts a `Box<str>` into a `String` without allocating.
    pub fn from_boxed_str(s: Box<str>) -> String {
        let bytes = s.into_boxed_bytes();
        let vec = bytes.into_vec();
        // SAFETY: the boxed string was valid UTF-8.
        unsafe { String::from_utf8_unchecked(vec) }
    }

    ////////////////////////////////////////////////////////////////////////
    // Raw parts
    ////////////////////////////////////////////////////////////////////////

    /// Decomposes a `String` into its raw components plus its allocator.
    #[must_use = "losing the pointer will leak memory"]
    pub fn into_raw_parts_in(self) -> (*mut u8, usize, usize, Alloc) {
        self.vec.into_raw_parts_in()
    }

    /// Creates a `String` from a pointer, length, capacity and allocator.
    ///
    /// # Safety
    ///
    /// The pointer must satisfy the requirements of
    /// [`Vec::from_raw_parts_in`](crate::Vec::from_raw_parts_in) and the first
    /// `length` bytes must be valid UTF-8.
    #[inline]
    pub unsafe fn from_raw_parts_in(
        buf: *mut u8,
        length: usize,
        capacity: usize,
        alloc: Alloc,
    ) -> String {
        // SAFETY: guaranteed by the caller.
        String {
            vec: unsafe { Vec::from_raw_parts_in(buf, length, capacity, alloc) },
        }
    }

    ////////////////////////////////////////////////////////////////////////
    // Basic accessors
    ////////////////////////////////////////////////////////////////////////

    /// Returns the length of this `String` in bytes.
    #[inline]
    #[must_use]
    pub const fn len(&self) -> usize {
        self.vec.len()
    }

    /// Returns `true` if this `String` has length zero.
    #[inline]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns this `String`'s capacity in bytes.
    #[inline]
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.vec.capacity()
    }

    /// Returns a byte slice of this `String`'s contents.
    #[inline]
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8] {
        self.vec.as_slice()
    }

    /// Extracts a string slice containing the entire `String`.
    #[inline]
    #[must_use]
    pub const fn as_str(&self) -> &str {
        // SAFETY: `String` contents are always valid UTF-8.
        unsafe { str::from_utf8_unchecked(self.vec.as_slice()) }
    }

    /// Converts a `String` into a mutable string slice.
    #[inline]
    #[must_use]
    pub fn as_mut_str(&mut self) -> &mut str {
        // SAFETY: `String` contents are always valid UTF-8.
        unsafe { str::from_utf8_unchecked_mut(self.vec.as_mut_slice()) }
    }

    /// Returns a mutable reference to the contents of this `String`.
    ///
    /// # Safety
    ///
    /// The returned vector must be left containing valid UTF-8.
    #[inline]
    pub const unsafe fn as_mut_vec(&mut self) -> &mut Vec<u8> {
        &mut self.vec
    }

    /// Returns the underlying allocator.
    #[inline]
    pub const fn allocator(&self) -> Alloc {
        self.vec.allocator()
    }

    /// Returns `true` if `index` is on a UTF-8 code-point boundary.
    #[inline]
    #[must_use]
    pub fn is_char_boundary(&self, index: usize) -> bool {
        self.as_str().is_char_boundary(index)
    }

    /// Returns the substring for `range`, or `None` if the range is out of
    /// bounds or does not lie on character boundaries.
    #[must_use]
    pub fn get<R: RangeBounds<usize>>(&self, range: R) -> Option<&str> {
        let range = resolve_range(range, self.len())?;
        self.as_str().get(range)
    }

    /// Returns the mutable substring for `range`, or `None` if the range is
    /// out of bounds or does not lie on character boundaries.
    #[must_use]
    pub fn get_mut<R: RangeBounds<usize>>(&mut self, range: R) -> Option<&mut str> {
        let range = resolve_range(range, self.len())?;
        self.as_mut_str().get_mut(range)
    }

    ////////////////////////////////////////////////////////////////////////
    // Capacity management
    ////////////////////////////////////////////////////////////////////////

    /// Appends `string` to the end of this `String`.
    #[inline]
    pub fn push_str(&mut self, string: &str) -> Result<(), ReserveError> {
        self.vec.extend_from_slice(string.as_bytes())
    }

    /// Copies the `src` range to the end of the string.
    ///
    /// Returns [`IndexError`] if the range is invalid or is not on character
    /// boundaries, and [`ReserveError`] if the string must grow.
    pub fn extend_from_within<R>(&mut self, src: R) -> Result<(), StringError>
    where
        R: RangeBounds<usize>,
    {
        let Range { start, end } = resolve_range(src, self.len()).ok_or(IndexError::OutOfBounds)?;
        if !self.is_char_boundary(start) || !self.is_char_boundary(end) {
            return Err(IndexError::NotCharBoundary.into());
        }
        self.vec.extend_from_within(start..end)?;
        Ok(())
    }

    /// Reserves capacity for at least `additional` more bytes.
    #[inline]
    pub fn reserve(&mut self, additional: usize) -> Result<(), ReserveError> {
        self.vec.reserve(additional)
    }

    /// Reserves the minimum capacity for `additional` more bytes.
    #[inline]
    pub fn reserve_exact(&mut self, additional: usize) -> Result<(), ReserveError> {
        self.vec.reserve_exact(additional)
    }

    /// Shrinks the capacity of this `String` to match its length.
    #[inline]
    pub fn shrink_to_fit(&mut self) -> Result<(), ReserveError> {
        self.vec.shrink_to_fit()
    }

    /// Shrinks the capacity of this `String` with a lower bound.
    #[inline]
    pub fn shrink_to(&mut self, min_capacity: usize) -> Result<(), ReserveError> {
        self.vec.shrink_to(min_capacity)
    }

    /// Appends `ch` to the end of this `String`.
    #[inline]
    pub fn push(&mut self, ch: char) -> Result<(), ReserveError> {
        let len = self.len();
        let ch_len = ch.len_utf8();
        self.reserve(ch_len)?;

        let mut buf = [0u8; 4];
        let encoded = ch.encode_utf8(&mut buf).as_bytes();
        // SAFETY: `ch_len` bytes were just reserved at `len`, and `encode_utf8`
        // filled exactly `ch_len` bytes.
        unsafe {
            ptr::copy_nonoverlapping(encoded.as_ptr(), self.vec.as_mut_ptr().add(len), ch_len);
            self.vec.set_len(len + ch_len);
        }
        Ok(())
    }

    /// Shortens this `String` to `new_len` bytes.
    ///
    /// Returns [`IndexError::NotCharBoundary`] if `new_len` is not on a
    /// character boundary. Lengths past the end are a no-op, as in std.
    #[inline]
    pub fn truncate(&mut self, new_len: usize) -> Result<(), IndexError> {
        if new_len <= self.len() {
            if !self.is_char_boundary(new_len) {
                return Err(IndexError::NotCharBoundary);
            }
            self.vec.truncate(new_len);
        }
        Ok(())
    }

    /// Removes the last character from the string and returns it.
    #[inline]
    pub fn pop(&mut self) -> Option<char> {
        let ch = self.as_str().chars().next_back()?;
        let new_len = self.len() - ch.len_utf8();
        // SAFETY: `new_len` is the length of the unchanged prefix.
        unsafe { self.vec.set_len(new_len) };
        Some(ch)
    }

    /// Removes the character at byte position `idx` and returns it.
    ///
    /// Returns [`IndexError`] if `idx` is out of bounds or does not lie on a
    /// character boundary.
    #[inline]
    pub fn remove(&mut self, idx: usize) -> Result<char, IndexError> {
        if idx >= self.len() {
            return Err(IndexError::OutOfBounds);
        }
        if !self.is_char_boundary(idx) {
            return Err(IndexError::NotCharBoundary);
        }
        let ch = match self.as_str().get(idx..).and_then(|s| s.chars().next()) {
            Some(ch) => ch,
            None => return Err(IndexError::OutOfBounds),
        };
        let next = idx + ch.len_utf8();
        let len = self.len();
        // SAFETY: `next <= len`, and both are character boundaries.
        unsafe {
            ptr::copy(
                self.vec.as_ptr().add(next),
                self.vec.as_mut_ptr().add(idx),
                len - next,
            );
            self.vec.set_len(len - (next - idx));
        }
        Ok(ch)
    }

    /// Removes all non-overlapping matches of `pat`.
    ///
    /// This does not allocate, so it cannot fail.
    ///
    /// [`Pattern`] is a safe trait implemented by arbitrary user code. Its
    /// output is validated before use: a match that is out of bounds, not on
    /// char boundaries, or has `start > end` ends the removal instead of
    /// corrupting the string (which would break the UTF-8 invariant of every
    /// later `&str` view).
    pub fn remove_matches<P: Pattern>(&mut self, pat: P) {
        /// Returns the still-untouched suffix `[read, len)` as a `&str`.
        ///
        /// SAFETY: `read` must be a char boundary of the original string and
        /// `read <= len`. The compaction loop only ever writes to positions
        /// below the current `read`, so this suffix still holds the original
        /// bytes and is valid UTF-8.
        unsafe fn tail_str(vec: &Vec<u8>, read: usize, len: usize) -> &str {
            // SAFETY: the caller guarantees the suffix is valid UTF-8.
            unsafe {
                str::from_utf8_unchecked(core::slice::from_raw_parts(
                    vec.as_ptr().add(read),
                    len - read,
                ))
            }
        }

        let len = self.len();
        let mut read = 0;
        let mut write = 0;
        loop {
            // SAFETY: `read` starts at 0 (a boundary) and is only advanced by
            // validated boundaries and whole chars; the suffix is untouched.
            let tail = unsafe { tail_str(&self.vec, read, len) };
            let found = match pat.find_in(tail) {
                Some((rel_start, rel_end))
                    if rel_start <= rel_end
                        && rel_end <= tail.len()
                        && tail.is_char_boundary(rel_start)
                        && tail.is_char_boundary(rel_end) =>
                {
                    Some((rel_start, rel_end))
                }
                // A misbehaving `Pattern` implementation: stop instead of
                // using the offsets.
                _ => None,
            };
            let Some((rel_start, rel_end)) = found else {
                break;
            };
            let start = read + rel_start;
            let end = read + rel_end;
            if start > read {
                self.vec.as_mut_slice().copy_within(read..start, write);
                write += start - read;
                read = start;
            }
            if end == start {
                // Zero-width match: retain one character and move past it so
                // that empty patterns terminate. This matches std's
                // `remove_matches("")`, which leaves the string unchanged.
                // SAFETY: `read` is a boundary and the suffix is untouched.
                let ch_len = match unsafe { tail_str(&self.vec, read, len) }.chars().next() {
                    Some(ch) => ch.len_utf8(),
                    None => break,
                };
                self.vec
                    .as_mut_slice()
                    .copy_within(read..read + ch_len, write);
                write += ch_len;
                read += ch_len;
            } else {
                read = end;
            }
        }
        if read < len {
            self.vec.as_mut_slice().copy_within(read..len, write);
            write += len - read;
        }
        // SAFETY: `write` counts bytes copied from valid UTF-8 ranges.
        unsafe { self.vec.set_len(write) };
    }

    /// Retains only the characters for which `f` returns `true`.
    pub fn retain<F>(&mut self, mut f: F)
    where
        F: FnMut(char) -> bool,
    {
        struct SetLenOnDrop<'a> {
            s: &'a mut String,
            idx: usize,
            del_bytes: usize,
        }

        impl Drop for SetLenOnDrop<'_> {
            fn drop(&mut self) {
                let new_len = self.idx - self.del_bytes;
                // SAFETY: the retained prefix has been copied down and is valid
                // UTF-8; this also restores a valid length if `f` panics.
                unsafe { self.s.vec.set_len(new_len) };
            }
        }

        let len = self.len();
        let mut guard = SetLenOnDrop {
            s: self,
            idx: 0,
            del_bytes: 0,
        };

        while guard.idx < len {
            let ch = match guard
                .s
                .as_str()
                .get(guard.idx..len)
                .and_then(|s| s.chars().next())
            {
                Some(ch) => ch,
                None => break,
            };
            let ch_len = ch.len_utf8();

            if !f(ch) {
                guard.del_bytes += ch_len;
            } else if guard.del_bytes > 0 {
                let mut buf = [0u8; 4];
                let encoded = ch.encode_utf8(&mut buf).as_bytes();
                let dst = guard.idx - guard.del_bytes;
                if let Some(slot) = guard.s.vec.as_mut_slice().get_mut(dst..dst + ch_len) {
                    slot.copy_from_slice(encoded);
                }
            }

            guard.idx += ch_len;
        }

        drop(guard);
    }

    /// Inserts `ch` into this `String` at byte position `idx`.
    ///
    /// Returns an error if `idx` is out of bounds, is not a character
    /// boundary, or the string must grow.
    #[inline]
    pub fn insert(&mut self, idx: usize, ch: char) -> Result<(), StringError> {
        if idx > self.len() {
            return Err(IndexError::OutOfBounds.into());
        }
        if !self.is_char_boundary(idx) {
            return Err(IndexError::NotCharBoundary.into());
        }

        let len = self.len();
        let ch_len = ch.len_utf8();
        self.reserve(ch_len)?;

        let mut buf = [0u8; 4];
        let encoded = ch.encode_utf8(&mut buf).as_bytes();
        // SAFETY: room was reserved; move the tail, then write the encoding.
        unsafe {
            ptr::copy(
                self.vec.as_ptr().add(idx),
                self.vec.as_mut_ptr().add(idx + ch_len),
                len - idx,
            );
            ptr::copy_nonoverlapping(encoded.as_ptr(), self.vec.as_mut_ptr().add(idx), ch_len);
            self.vec.set_len(len + ch_len);
        }
        Ok(())
    }

    /// Inserts `string` into this `String` at byte position `idx`.
    ///
    /// Returns an error if `idx` is out of bounds, is not a character
    /// boundary, or the string must grow.
    #[inline]
    pub fn insert_str(&mut self, idx: usize, string: &str) -> Result<(), StringError> {
        if idx > self.len() {
            return Err(IndexError::OutOfBounds.into());
        }
        if !self.is_char_boundary(idx) {
            return Err(IndexError::NotCharBoundary.into());
        }

        let len = self.len();
        let amt = string.len();
        self.reserve(amt)?;

        // SAFETY: room was reserved; move the tail, then copy the new bytes.
        unsafe {
            ptr::copy(
                self.vec.as_ptr().add(idx),
                self.vec.as_mut_ptr().add(idx + amt),
                len - idx,
            );
            ptr::copy_nonoverlapping(string.as_ptr(), self.vec.as_mut_ptr().add(idx), amt);
            self.vec.set_len(len + amt);
        }
        Ok(())
    }

    /// Splits the string in two at `at`.
    ///
    /// `self` keeps `[0, at)` and the returned string gets `[at, len)`.
    /// Returns an error if `at` is out of bounds, is not a character boundary,
    /// or the new allocation fails.
    #[must_use = "use `truncate` if you don't need the other half"]
    pub fn split_off(&mut self, at: usize) -> Result<String, StringError> {
        if at > self.len() {
            return Err(IndexError::OutOfBounds.into());
        }
        if !self.is_char_boundary(at) {
            return Err(IndexError::NotCharBoundary.into());
        }
        let other = self.vec.split_off(at)?;
        // SAFETY: the suffix starts at a character boundary.
        Ok(unsafe { String::from_utf8_unchecked(other) })
    }

    /// Truncates this `String`, removing all contents but keeping capacity.
    #[inline]
    pub fn clear(&mut self) {
        self.vec.clear();
    }

    /// Removes the given range and returns an iterator over the removed
    /// characters.
    ///
    /// Returns [`IndexError`] if the range is out of bounds or does not lie on
    /// character boundaries.
    pub fn drain<R>(&mut self, range: R) -> Result<Drain<'_>, IndexError>
    where
        R: RangeBounds<usize>,
    {
        let Range { start, end } =
            resolve_range(range, self.len()).ok_or(IndexError::OutOfBounds)?;
        if !self.is_char_boundary(start) || !self.is_char_boundary(end) {
            return Err(IndexError::NotCharBoundary);
        }

        // Take out two simultaneous borrows. The `&mut String` is not touched
        // until the iterator is dropped.
        let self_ptr = self as *mut String;
        let chars_iter = match self.as_str().get(start..end) {
            Some(s) => s.chars(),
            None => "".chars(),
        };

        Ok(Drain {
            start,
            end,
            iter: chars_iter,
            string: self_ptr,
        })
    }

    /// Converts this `String` into an iterator over its `char`s.
    #[inline]
    #[must_use = "`self` will be dropped if the result is not used"]
    pub fn into_chars(self) -> IntoChars {
        IntoChars {
            bytes: self.into_bytes().into_iter(),
        }
    }

    /// Replaces `range` with `replace_with`.
    ///
    /// Returns an error if the range is out of bounds, does not lie on
    /// character boundaries, or the string must grow.
    pub fn replace_range<R>(&mut self, range: R, replace_with: &str) -> Result<(), StringError>
    where
        R: RangeBounds<usize>,
    {
        let Range { start, end } =
            resolve_range(range, self.len()).ok_or(IndexError::OutOfBounds)?;
        if !self.is_char_boundary(start) {
            return Err(IndexError::NotCharBoundary.into());
        }
        if !self.is_char_boundary(end) {
            return Err(IndexError::NotCharBoundary.into());
        }

        // `Vec::splice` reserves based on the exact size hint of
        // `replace_with.bytes()`, so dropping the guard does not allocate.
        let splice = self.vec.splice(start..end, replace_with.bytes())?;
        drop(splice);
        Ok(())
    }

    /// Replaces the leftmost occurrence of `from` with `to`, in place.
    pub fn replace_first<P: Pattern>(&mut self, from: P, to: &str) -> Result<(), StringError> {
        let (start, end) = match from.find_in(self.as_str()) {
            Some(found) => found,
            None => return Ok(()),
        };
        self.replace_range(start..end, to)
    }

    /// Replaces the rightmost occurrence of `from` with `to`, in place.
    pub fn replace_last<P: Pattern>(&mut self, from: P, to: &str) -> Result<(), StringError> {
        let (start, end) = match from.rfind_in(self.as_str()) {
            Some(found) => found,
            None => return Ok(()),
        };
        self.replace_range(start..end, to)
    }

    /// Converts this `String` into a `Box<str>`, discarding excess capacity.
    pub fn into_boxed_str(self) -> Result<Box<str>, ReserveError> {
        let slice = self.vec.into_boxed_slice()?;
        Ok(boxed_bytes_into_str(slice))
    }

    /// Consumes and leaks the `String`, returning a mutable string slice.
    #[inline]
    pub fn leak<'a>(self) -> &'a mut str {
        let mut me = core::mem::ManuallyDrop::new(self);
        let ptr = me.vec.as_mut_ptr();
        let len = me.vec.len();
        // SAFETY: the allocation is leaked and holds `len` valid UTF-8 bytes.
        unsafe { str::from_utf8_unchecked_mut(core::slice::from_raw_parts_mut(ptr, len)) }
    }

    ////////////////////////////////////////////////////////////////////////
    // Conversions that std exposes as traits
    ////////////////////////////////////////////////////////////////////////

    /// Converts a `String` into a byte vector.
    #[inline]
    #[must_use = "`self` will be dropped if the result is not used"]
    pub fn into_bytes(self) -> Vec<u8> {
        self.vec
    }

    /// Clones this `String`, allocating with `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<String, ReserveError> {
        Ok(String {
            vec: Vec::from_slice_in(self.as_bytes(), alloc)?,
        })
    }

    /// Clones the contents of `source` into `self`.
    pub fn clone_from_in(&mut self, source: &Self, alloc: Alloc) -> Result<(), ReserveError> {
        self.vec.clone_from_in(&source.vec, alloc)
    }

    /// Appends every character produced by `iter`.
    pub fn extend<I>(&mut self, iter: I) -> Result<(), ReserveError>
    where
        I: IntoIterator<Item = char>,
    {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        self.reserve(lower)?;
        for ch in iter {
            self.push(ch)?;
        }
        Ok(())
    }

    /// Appends every character referenced by `iter`.
    pub fn extend_ref<'a, I>(&mut self, iter: I) -> Result<(), ReserveError>
    where
        I: IntoIterator<Item = &'a char>,
    {
        self.extend(iter.into_iter().copied())
    }

    /// Appends every string slice produced by `iter`.
    pub fn extend_str<'a, I>(&mut self, iter: I) -> Result<(), ReserveError>
    where
        I: IntoIterator<Item = &'a str>,
    {
        for s in iter {
            self.push_str(s)?;
        }
        Ok(())
    }

    /// Fallible equivalent of `+=`; appends `other`.
    #[inline]
    pub fn add_assign(&mut self, other: &str) -> Result<(), ReserveError> {
        self.push_str(other)
    }

    /// Fallible equivalent of `+`; consumes `self` and appends `other`.
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn add(mut self, other: &str) -> Result<String, ReserveError> {
        self.push_str(other)?;
        Ok(self)
    }
}

/// Builds a `String` from any value implementing [`fmt::Display`].
///
/// This is the fallible replacement for `std::string::ToString`: because the
/// crate has no global allocator, the destination allocator is explicit.
pub trait ToString {
    /// Formats `self` into a new `String` using `alloc`.
    fn to_string_in(&self, alloc: Alloc) -> Result<String, ReserveError>;
}

impl<T: fmt::Display + ?Sized> ToString for T {
    #[inline]
    fn to_string_in(&self, alloc: Alloc) -> Result<String, ReserveError> {
        struct Writer<'a> {
            buf: &'a mut String,
            err: Option<ReserveError>,
        }

        impl fmt::Write for Writer<'_> {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                match self.buf.push_str(s) {
                    Ok(()) => Ok(()),
                    Err(e) => {
                        self.err = Some(e);
                        Err(fmt::Error)
                    }
                }
            }
        }

        let mut buf = String::new_in(alloc);
        let mut writer = Writer {
            buf: &mut buf,
            err: None,
        };
        match fmt::write(&mut writer, format_args!("{}", self)) {
            Ok(()) => Ok(buf),
            Err(_) => Err(match writer.err {
                Some(e) => e,
                // A well-behaved `Display` implementation never returns an
                // error after our writer filled the buffer.
                None => ReserveError::AllocationFailed,
            }),
        }
    }
}

/// A pattern that can be searched for inside a string.
///
/// This is a stable subset of `core::str::pattern::Pattern`, which is
/// unstable and therefore unavailable to this crate.
pub trait Pattern {
    /// Returns the leftmost match as `(start, end)` byte offsets.
    fn find_in(&self, haystack: &str) -> Option<(usize, usize)>;
    /// Returns the rightmost match as `(start, end)` byte offsets.
    fn rfind_in(&self, haystack: &str) -> Option<(usize, usize)>;
}

impl Pattern for char {
    #[inline]
    fn find_in(&self, haystack: &str) -> Option<(usize, usize)> {
        haystack
            .find(*self)
            .map(|start| (start, start + self.len_utf8()))
    }

    #[inline]
    fn rfind_in(&self, haystack: &str) -> Option<(usize, usize)> {
        haystack
            .rfind(*self)
            .map(|start| (start, start + self.len_utf8()))
    }
}

impl Pattern for &str {
    #[inline]
    fn find_in(&self, haystack: &str) -> Option<(usize, usize)> {
        haystack
            .find(*self)
            .map(|start| (start, start + self.len()))
    }

    #[inline]
    fn rfind_in(&self, haystack: &str) -> Option<(usize, usize)> {
        haystack
            .rfind(*self)
            .map(|start| (start, start + self.len()))
    }
}

impl Pattern for String {
    #[inline]
    fn find_in(&self, haystack: &str) -> Option<(usize, usize)> {
        self.as_str().find_in(haystack)
    }

    #[inline]
    fn rfind_in(&self, haystack: &str) -> Option<(usize, usize)> {
        self.as_str().rfind_in(haystack)
    }
}

impl Pattern for &String {
    #[inline]
    fn find_in(&self, haystack: &str) -> Option<(usize, usize)> {
        self.as_str().find_in(haystack)
    }

    #[inline]
    fn rfind_in(&self, haystack: &str) -> Option<(usize, usize)> {
        self.as_str().rfind_in(haystack)
    }
}

/// Fallible counterpart of `impl ToOwned for str` from the standard library.
impl FallibleToOwned for str {
    type Owned = String;

    fn to_owned_in(&self, alloc: Alloc) -> Result<String, ReserveError> {
        String::from_str_in(self, alloc)
    }

    fn clone_into_in(&self, target: &mut String, _alloc: Alloc) -> Result<(), ReserveError> {
        // Reserve before clearing so a failure leaves `target` unchanged.
        target.reserve(self.len())?;
        target.clear();
        target.push_str(self)
    }
}

impl Borrow<str> for String {
    #[inline]
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl<'a> From<&'a str> for Cow<'a, str> {
    fn from(s: &'a str) -> Self {
        Cow::Borrowed(s)
    }
}

impl From<String> for Cow<'_, str> {
    fn from(s: String) -> Self {
        Cow::Owned(s)
    }
}

impl<'a> From<&'a String> for Cow<'a, str> {
    fn from(s: &'a String) -> Self {
        Cow::Borrowed(s.as_str())
    }
}

impl FromUtf8Error {
    /// Returns the bytes that failed to validate.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }

    /// Converts the bytes into a `String` lossily, replacing invalid UTF-8
    /// sequences with U+FFFD.
    pub fn into_utf8_lossy(self) -> Result<String, ReserveError> {
        let mut res = String::with_capacity_in(self.bytes.len(), self.bytes.allocator())?;
        push_str_lossy(&mut res, &self.bytes)?;
        Ok(res)
    }

    /// Returns the bytes that failed to validate, consuming the error.
    #[must_use = "`self` will be dropped if the result is not used"]
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Returns details about the conversion failure.
    #[must_use]
    pub fn utf8_error(&self) -> str::Utf8Error {
        self.error
    }

    /// Clones this error, allocating with `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError> {
        Ok(FromUtf8Error {
            bytes: Vec::from_slice_in(self.bytes.as_slice(), alloc)?,
            error: self.error,
        })
    }
}

impl FromUtf16Error {
    /// Returns the underlying allocation error, if this failure was caused by
    /// allocation.
    #[must_use]
    pub const fn reserve_error(&self) -> Option<ReserveError> {
        match self.kind {
            FromUtf16ErrorKind::Reserve(e) => Some(e),
            _ => None,
        }
    }
}

impl fmt::Display for FromUtf8Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.error, f)
    }
}

impl fmt::Display for FromUtf16Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            FromUtf16ErrorKind::LoneSurrogate => {
                f.write_str("invalid utf-16: lone surrogate found")
            }
            FromUtf16ErrorKind::OddBytes => f.write_str("invalid utf-16: odd number of bytes"),
            FromUtf16ErrorKind::Reserve(e) => fmt::Display::fmt(&e, f),
        }
    }
}

impl core::error::Error for FromUtf8Error {}
impl core::error::Error for FromUtf16Error {}

impl fmt::Display for String {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

impl fmt::Debug for String {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl Hash for String {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl AsRef<str> for String {
    #[inline]
    fn as_ref(&self) -> &str {
        self
    }
}

impl AsMut<str> for String {
    #[inline]
    fn as_mut(&mut self) -> &mut str {
        self
    }
}

impl AsRef<[u8]> for String {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl Deref for String {
    type Target = str;

    #[inline]
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl DerefMut for String {
    #[inline]
    fn deref_mut(&mut self) -> &mut str {
        self.as_mut_str()
    }
}

impl PartialEq<str> for String {
    #[inline]
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for String {
    #[inline]
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for str {
    #[inline]
    fn eq(&self, other: &String) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<String> for &str {
    #[inline]
    fn eq(&self, other: &String) -> bool {
        *self == other.as_str()
    }
}

impl fmt::Write for String {
    #[inline]
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.push_str(s).map_err(|_| fmt::Error)
    }

    #[inline]
    fn write_char(&mut self, c: char) -> fmt::Result {
        self.push(c).map_err(|_| fmt::Error)
    }
}

/// A draining iterator for `String`.
pub struct Drain<'a> {
    /// Used as `&'a mut String` in the destructor.
    string: *mut String,
    /// Start of the part to remove.
    start: usize,
    /// End of the part to remove.
    end: usize,
    /// Remaining characters to yield.
    iter: Chars<'a>,
}

impl fmt::Debug for Drain<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Drain").field(&self.as_str()).finish()
    }
}

// SAFETY: `Drain` only holds a raw pointer to a `String` that it exclusively
// borrows for `'a`, plus a `Chars` iterator. Both are `Send`/`Sync` because the
// borrow guarantees exclusive access.
unsafe impl Send for Drain<'_> {}
unsafe impl Sync for Drain<'_> {}

impl Drop for Drain<'_> {
    fn drop(&mut self) {
        // SAFETY: the `String` outlives this iterator and is exclusively
        // borrowed by it; `start`/`end` were validated when it was created.
        unsafe {
            let s = &mut *self.string;
            let len = s.len();
            if self.start <= self.end && self.end <= len {
                let ptr = s.vec.as_mut_ptr();
                let tail = len - self.end;
                ptr::copy(ptr.add(self.end), ptr.add(self.start), tail);
                s.vec.set_len(len - (self.end - self.start));
            }
        }
    }
}

impl<'a> Drain<'a> {
    /// Returns the remaining (un-yielded) part of the drained range.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.iter.as_str()
    }
}

impl AsRef<str> for Drain<'_> {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<[u8]> for Drain<'_> {
    fn as_ref(&self) -> &[u8] {
        self.as_str().as_bytes()
    }
}

impl Iterator for Drain<'_> {
    type Item = char;

    #[inline]
    fn next(&mut self) -> Option<char> {
        self.iter.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }

    #[inline]
    fn last(mut self) -> Option<char> {
        self.next_back()
    }
}

impl DoubleEndedIterator for Drain<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<char> {
        self.iter.next_back()
    }
}

impl FusedIterator for Drain<'_> {}

/// An iterator over the `char`s of a `String`.
///
/// Created by [`String::into_chars`].
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct IntoChars {
    bytes: vec::IntoIter<u8>,
}

impl fmt::Debug for IntoChars {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("IntoChars").field(&self.as_str()).finish()
    }
}

impl IntoChars {
    /// Views the remaining data as a string slice.
    #[must_use]
    #[inline]
    pub fn as_str(&self) -> &str {
        // SAFETY: `bytes` always contains whole UTF-8 characters.
        unsafe { str::from_utf8_unchecked(self.bytes.as_slice()) }
    }

    /// Consumes the iterator, returning the remaining string.
    #[inline]
    pub fn into_string(self) -> Result<String, ReserveError> {
        let alloc = self.bytes.allocator();
        let slice = self.bytes.as_slice();
        let mut vec = Vec::with_capacity_in(slice.len(), alloc)?;
        vec.extend_from_slice(slice)?;
        // SAFETY: `bytes` always contains whole UTF-8 characters.
        Ok(unsafe { String::from_utf8_unchecked(vec) })
    }

    #[inline]
    fn iter(&self) -> str::CharIndices<'_> {
        self.as_str().char_indices()
    }
}

impl Iterator for IntoChars {
    type Item = char;

    #[inline]
    fn next(&mut self) -> Option<char> {
        let mut iter = self.iter();
        match iter.next() {
            None => None,
            Some((_, ch)) => {
                let offset = iter.offset();
                let _ = self.bytes.advance_by(offset);
                Some(ch)
            }
        }
    }

    #[inline]
    fn count(self) -> usize {
        self.iter().count()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter().size_hint()
    }

    #[inline]
    fn last(mut self) -> Option<char> {
        self.next_back()
    }
}

impl DoubleEndedIterator for IntoChars {
    #[inline]
    fn next_back(&mut self) -> Option<char> {
        let len = self.as_str().len();
        let mut iter = self.iter();
        match iter.next_back() {
            None => None,
            Some((idx, ch)) => {
                let _ = self.bytes.advance_back_by(len - idx);
                Some(ch)
            }
        }
    }
}

impl FusedIterator for IntoChars {}

/// Appends `bytes` to `out`, replacing every invalid UTF-8 sequence with
/// U+FFFD.
fn push_str_lossy(out: &mut String, bytes: &[u8]) -> Result<(), ReserveError> {
    const REPLACEMENT: &str = "\u{FFFD}";
    for chunk in bytes.utf8_chunks() {
        out.push_str(chunk.valid())?;
        if !chunk.invalid().is_empty() {
            out.push_str(REPLACEMENT)?;
        }
    }
    Ok(())
}

fn from_utf16_iter<I>(iter: I, alloc: Alloc) -> Result<String, FromUtf16Error>
where
    I: Iterator<Item = u16>,
{
    let (lower, _) = iter.size_hint();
    let mut ret = String::with_capacity_in(lower, alloc).map_err(|e| FromUtf16Error {
        kind: FromUtf16ErrorKind::Reserve(e),
    })?;
    for decoded in char::decode_utf16(iter) {
        match decoded {
            Ok(ch) => ret.push(ch).map_err(|e| FromUtf16Error {
                kind: FromUtf16ErrorKind::Reserve(e),
            })?,
            Err(_) => {
                return Err(FromUtf16Error {
                    kind: FromUtf16ErrorKind::LoneSurrogate,
                });
            }
        }
    }
    Ok(ret)
}

fn from_utf16_lossy_iter<I>(iter: I, alloc: Alloc) -> Result<String, ReserveError>
where
    I: Iterator<Item = u16>,
{
    let (lower, _) = iter.size_hint();
    let mut ret = String::with_capacity_in(lower, alloc)?;
    for decoded in char::decode_utf16(iter) {
        let ch = match decoded {
            Ok(ch) => ch,
            Err(_) => char::REPLACEMENT_CHARACTER,
        };
        ret.push(ch)?;
    }
    Ok(ret)
}

fn from_utf16_endian(
    v: &[u8],
    alloc: Alloc,
    little_endian: bool,
) -> Result<String, FromUtf16Error> {
    let (chunks, remainder) = v.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(FromUtf16Error {
            kind: FromUtf16ErrorKind::OddBytes,
        });
    }
    let iter = chunks.iter().map(move |chunk| {
        let pair = *chunk;
        if little_endian {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    from_utf16_iter(iter, alloc)
}

fn from_utf16_endian_lossy(
    v: &[u8],
    alloc: Alloc,
    little_endian: bool,
) -> Result<String, ReserveError> {
    let (chunks, remainder) = v.as_chunks::<2>();
    let iter = chunks.iter().map(move |chunk| {
        let pair = *chunk;
        if little_endian {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    let mut out = from_utf16_lossy_iter(iter, alloc)?;
    if !remainder.is_empty() {
        out.push(char::REPLACEMENT_CHARACTER)?;
    }
    Ok(out)
}

/// Reinterprets an owned boxed byte slice as a boxed string.
///
/// The caller must guarantee that `bytes` contains valid UTF-8.
fn boxed_bytes_into_str(bytes: Box<[u8]>) -> Box<str> {
    let len = bytes.len();
    let (raw, alloc) = Box::into_raw_with_allocator(bytes);
    let slice = ptr::slice_from_raw_parts_mut(raw as *mut u8, len);
    // SAFETY: the caller guarantees the contents are valid UTF-8.
    let s = unsafe { str::from_utf8_unchecked_mut(&mut *slice) };
    let str_ptr: *mut str = s;
    // SAFETY: the pointer and allocator came from a live box.
    unsafe { Box::from_raw_in(str_ptr, alloc) }
}
