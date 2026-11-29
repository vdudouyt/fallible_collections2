//! Fallible port of `alloc::vec::Vec` from Rust 1.99.0.
//!
//! The algorithms and unsafe invariants follow the standard library. The
//! generic allocator parameter is replaced by a concrete, size-only [`Alloc`],
//! and every operation that can allocate returns [`ReserveError`].
//!
//! The API is also panic-free: operations that the standard library panics on
//! (out-of-bounds indices, invalid ranges, length overflow) return an error
//! instead. See [`VecError`], [`IndexError`] and [`RangeError`].
//!
//! # Indexing
//!
//! [`Vec`] does not implement [`Index`](core::ops::Index) or
//! [`IndexMut`](core::ops::IndexMut) itself, so `v[i]` is not part of this
//! type's panic-free API. It still derefs to `[T]`, and the prelude's indexing
//! syntax therefore resolves to the *slice* implementations, which belong to
//! `core` and panic on out-of-bounds indices. Use [`Vec::get`],
//! [`Vec::get_mut`] and [`Vec::as_slice`] (all inherited from `[T]` or
//! inherent) when an index may be invalid.

use core::borrow::{Borrow, BorrowMut};
use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::mem::{self, ManuallyDrop, MaybeUninit};
use core::ops::{Bound, Deref, DerefMut, Range, RangeBounds};
use core::ptr::{self, NonNull};
use core::slice;

use crate::alloc::Alloc;
use crate::boxed::Box;
use crate::cow::{Cow, FallibleToOwned};
use crate::raw_vec::{RawVec, ReserveError};

mod drain;
mod extract_if;
mod into_iter;
mod peek_mut;
mod splice;

pub use drain::Drain;
pub use extract_if::ExtractIf;
pub use into_iter::{ChunkError, IntoIter};
pub use peek_mut::PeekMut;
pub use splice::Splice;

/// Error returned when an index is out of bounds for a [`Vec`] operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexError {
    /// The index is greater than or equal to the length (or, for
    /// [`Vec::insert`], strictly greater than the length).
    OutOfBounds,
}

impl fmt::Display for IndexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IndexError::OutOfBounds => f.write_str("index out of bounds"),
        }
    }
}

impl core::error::Error for IndexError {}

/// Error returned when a range is not valid for a [`Vec`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeError {
    /// The range's start bound is greater than its end bound.
    StartGreaterThanEnd,
    /// The range is out of bounds: a bound exceeds the length, or an inclusive
    /// bound is `usize::MAX` and would overflow when converted to an exclusive
    /// one.
    OutOfBounds,
}

impl fmt::Display for RangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RangeError::StartGreaterThanEnd => f.write_str("range start is greater than range end"),
            RangeError::OutOfBounds => f.write_str("range out of bounds"),
        }
    }
}

impl core::error::Error for RangeError {}

/// Combined error for [`Vec`] operations that validate an index or a range and
/// may also need to allocate.
///
/// Allocation failures are always reported as [`VecError::Reserve`] holding the
/// underlying [`ReserveError`]; [`VecError::reserve_error`] extracts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VecError {
    /// The supplied index was out of bounds.
    Index(IndexError),
    /// The supplied range was not valid for the vector's length.
    Range(RangeError),
    /// The allocator could not provide memory.
    Reserve(ReserveError),
}

impl VecError {
    /// Returns the underlying allocation error, if this failure was caused by
    /// allocation.
    #[inline]
    pub const fn reserve_error(&self) -> Option<ReserveError> {
        match self {
            VecError::Reserve(error) => Some(*error),
            VecError::Index(_) | VecError::Range(_) => None,
        }
    }
}

impl From<IndexError> for VecError {
    fn from(error: IndexError) -> Self {
        VecError::Index(error)
    }
}

impl From<RangeError> for VecError {
    fn from(error: RangeError) -> Self {
        VecError::Range(error)
    }
}

impl From<ReserveError> for VecError {
    fn from(error: ReserveError) -> Self {
        VecError::Reserve(error)
    }
}

impl fmt::Display for VecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VecError::Index(error) => fmt::Display::fmt(error, f),
            VecError::Range(error) => fmt::Display::fmt(error, f),
            VecError::Reserve(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl core::error::Error for VecError {}

/// Normalize a `RangeBounds<usize>` against a slice length.
///
/// Returns [`RangeError`] where `core::slice::range` would panic, so that no
/// range check in this module can panic.
pub(crate) fn slice_range<R: RangeBounds<usize>>(
    range: R,
    len: usize,
) -> Result<Range<usize>, RangeError> {
    let start = match range.start_bound() {
        Bound::Included(&n) => n,
        // An exclusive start of `usize::MAX` cannot be represented.
        Bound::Excluded(&n) => n.checked_add(1).ok_or(RangeError::OutOfBounds)?,
        Bound::Unbounded => 0,
    };
    let end = match range.end_bound() {
        // An inclusive end of `usize::MAX` cannot be represented.
        Bound::Included(&n) => n.checked_add(1).ok_or(RangeError::OutOfBounds)?,
        Bound::Excluded(&n) => n,
        Bound::Unbounded => len,
    };
    if start > len || end > len {
        return Err(RangeError::OutOfBounds);
    }
    if start > end {
        return Err(RangeError::StartGreaterThanEnd);
    }
    Ok(Range { start, end })
}

/// A contiguous growable array type with heap-allocated contents.
///
/// Constructors require an explicit allocator: use [`Vec::new_in`],
/// [`Vec::with_capacity_in`], and friends. All allocating methods are fallible
/// and return [`ReserveError`] on failure.
///
/// # Panics
///
/// The inherent API of this type is panic-free. `Vec` derefs to `[T]`, so
/// indexing syntax (`v[i]`, `&v[a..b]`) still resolves to `core`'s slice
/// `Index` implementations, which panic on invalid indices; prefer `get`,
/// `get_mut` and `as_slice` when an index or range may be invalid.
pub struct Vec<T> {
    buf: RawVec<T>,
    len: usize,
}

impl<T> Vec<T> {
    ////////////////////////////////////////////////////////////////////////
    // Constructors
    ////////////////////////////////////////////////////////////////////////

    /// Constructs a new, empty `Vec<T>` using the given allocator.
    pub const fn new_in(alloc: Alloc) -> Self {
        Self {
            buf: RawVec::new_in(alloc),
            len: 0,
        }
    }

    /// Constructs a new, empty `Vec<T>` with at least the specified capacity,
    /// using the given allocator.
    pub fn with_capacity_in(capacity: usize, alloc: Alloc) -> Result<Self, ReserveError> {
        Ok(Self {
            buf: RawVec::with_capacity_in(capacity, alloc)?,
            len: 0,
        })
    }

    /// Creates a `Vec<T>` directly from a raw pointer, length, and capacity.
    ///
    /// # Safety
    ///
    /// See `Vec::from_raw_parts` in the standard library.
    pub unsafe fn from_raw_parts_in(
        ptr: *mut T,
        length: usize,
        capacity: usize,
        alloc: Alloc,
    ) -> Self {
        // SAFETY: guaranteed by the caller.
        let buf = unsafe { RawVec::from_raw_parts_in(ptr, capacity, alloc) };
        Self { buf, len: length }
    }

    /// Decomposes a `Vec<T>` into its raw components.
    pub fn into_raw_parts_in(self) -> (*mut T, usize, usize, Alloc) {
        let me = ManuallyDrop::new(self);
        let ptr = me.buf.ptr();
        let len = me.len;
        let cap = me.buf.raw_capacity();
        let alloc = me.buf.allocator();
        (ptr, len, cap, alloc)
    }

    ////////////////////////////////////////////////////////////////////////
    // Basic accessors
    ////////////////////////////////////////////////////////////////////////

    /// Returns the number of elements in the vector.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if the vector contains no elements.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the total number of elements the vector can hold without
    /// reallocating.
    #[inline]
    pub const fn capacity(&self) -> usize {
        self.buf.capacity()
    }

    /// Returns a raw pointer to the vector's buffer.
    #[inline]
    pub const fn as_ptr(&self) -> *const T {
        self.buf.ptr()
    }

    /// Returns a raw mutable pointer to the vector's buffer.
    #[inline]
    pub fn as_mut_ptr(&mut self) -> *mut T {
        self.buf.ptr()
    }

    /// Extracts a slice containing the entire vector.
    #[inline]
    pub const fn as_slice(&self) -> &[T] {
        // SAFETY: the first `len` elements are initialized.
        unsafe { slice::from_raw_parts(self.as_ptr(), self.len) }
    }

    /// Extracts a mutable slice containing the entire vector.
    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        // SAFETY: the first `len` elements are initialized.
        unsafe { slice::from_raw_parts_mut(self.as_mut_ptr(), self.len) }
    }

    /// Returns a reference to the underlying allocator.
    #[inline]
    pub const fn allocator(&self) -> Alloc {
        self.buf.allocator()
    }

    /// Returns the remaining spare capacity of the vector as a slice of
    /// `MaybeUninit<T>`.
    #[inline]
    pub fn spare_capacity_mut(&mut self) -> &mut [MaybeUninit<T>] {
        // SAFETY: the memory beyond `len` is allocated and uninitialized.
        unsafe {
            slice::from_raw_parts_mut(
                self.as_mut_ptr().add(self.len) as *mut MaybeUninit<T>,
                self.capacity() - self.len,
            )
        }
    }

    ////////////////////////////////////////////////////////////////////////
    // Length manipulation
    ////////////////////////////////////////////////////////////////////////

    /// Forces the length of the vector to `new_len`.
    ///
    /// # Safety
    ///
    /// `new_len` must be less than or equal to `capacity()`, and the elements
    /// at `len..new_len` must be initialized.
    #[inline]
    pub unsafe fn set_len(&mut self, new_len: usize) {
        // Debug-only check of the caller's `# Safety` obligation. This is not a
        // panic on any safe input: every safe caller in this crate proves the
        // bound before calling `set_len`.
        debug_assert!(new_len <= self.capacity());
        self.len = new_len;
    }

    /// Shortens the vector, keeping the first `len` elements and dropping the
    /// rest.
    pub fn truncate(&mut self, len: usize) {
        // This is safe and convenient but not exactly optimal: dropping all at
        // once could be faster. The standard library's version is similar.
        let remaining = self.len.saturating_sub(len);
        if remaining > 0 {
            let tail = unsafe { self.as_mut_ptr().add(len) };
            // SAFETY: setting the length before dropping prevents a double
            // drop if an element's `Drop` panics.
            self.len = len;
            unsafe { ptr::drop_in_place(ptr::slice_from_raw_parts_mut(tail, remaining)) };
        }
    }

    /// Clears the vector, removing all values while keeping the allocation.
    pub fn clear(&mut self) {
        let elems: *mut [T] = self.as_mut_slice();
        // SAFETY: see `truncate`.
        unsafe {
            self.len = 0;
            ptr::drop_in_place(elems);
        }
    }

    ////////////////////////////////////////////////////////////////////////
    // Capacity management
    ////////////////////////////////////////////////////////////////////////

    /// Reserves capacity for at least `additional` more elements.
    pub fn reserve(&mut self, additional: usize) -> Result<(), ReserveError> {
        self.buf.reserve(self.len, additional)
    }

    /// Reserves the minimum capacity for exactly `additional` more elements.
    pub fn reserve_exact(&mut self, additional: usize) -> Result<(), ReserveError> {
        self.buf.reserve_exact(self.len, additional)
    }

    /// Shrinks the capacity as much as possible.
    pub fn shrink_to_fit(&mut self) -> Result<(), ReserveError> {
        self.buf.shrink_to_fit(self.len)
    }

    /// Shrinks the capacity to `min_capacity`, but not below the current
    /// length.
    pub fn shrink_to(&mut self, min_capacity: usize) -> Result<(), ReserveError> {
        let min_capacity = core::cmp::max(self.len, min_capacity);
        self.buf.shrink_to_fit(min_capacity)
    }

    ////////////////////////////////////////////////////////////////////////
    // Adding and removing elements
    ////////////////////////////////////////////////////////////////////////

    /// Appends an element to the back of a collection.
    pub fn push(&mut self, value: T) -> Result<(), ReserveError> {
        self.reserve(1)?;
        // SAFETY: we just reserved space for one more element.
        unsafe {
            self.as_mut_ptr().add(self.len).write(value);
            self.len += 1;
        }
        Ok(())
    }

    /// Appends an element and returns a reference to it if there is sufficient
    /// spare capacity, otherwise returns the element back.
    ///
    /// Unlike [`push`](Self::push), this never reallocates.
    pub fn push_within_capacity(&mut self, value: T) -> Result<&mut T, T> {
        if self.len == self.capacity() {
            return Err(value);
        }
        // SAFETY: there is at least one spare slot.
        unsafe {
            let end = self.as_mut_ptr().add(self.len);
            end.write(value);
            self.len += 1;
            Ok(&mut *end)
        }
    }

    /// Removes the last element from a vector and returns it, or `None` if it
    /// is empty.
    pub fn pop(&mut self) -> Option<T> {
        if self.len == 0 {
            None
        } else {
            self.len -= 1;
            // SAFETY: the old last element was initialized and is no longer
            // considered part of the vector.
            Some(unsafe { ptr::read(self.as_ptr().add(self.len)) })
        }
    }

    /// Removes and returns the last element if the predicate returns `true`.
    pub fn pop_if(&mut self, predicate: impl FnOnce(&mut T) -> bool) -> Option<T> {
        if let Some(last) = self.last_mut()
            && predicate(last)
        {
            return self.pop();
        }
        None
    }

    /// Inserts an element at position `index`, shifting all elements after it
    /// to the right.
    ///
    /// # Errors
    ///
    /// Returns [`VecError::Index`] if `index > len`, and [`VecError::Reserve`]
    /// if the vector must grow and the allocator fails.
    pub fn insert(&mut self, index: usize, element: T) -> Result<(), VecError> {
        let len = self.len;
        if index > len {
            return Err(IndexError::OutOfBounds.into());
        }
        self.reserve(1)?;
        // SAFETY: `index <= len` and we have room for one more element.
        unsafe {
            let p = self.as_mut_ptr().add(index);
            ptr::copy(p, p.add(1), len - index);
            ptr::write(p, element);
            self.len += 1;
        }
        Ok(())
    }

    /// Removes and returns the element at position `index`, shifting all
    /// elements after it to the left.
    ///
    /// # Errors
    ///
    /// Returns [`IndexError::OutOfBounds`] if `index >= len`.
    pub fn remove(&mut self, index: usize) -> Result<T, IndexError> {
        let len = self.len;
        if index >= len {
            return Err(IndexError::OutOfBounds);
        }
        // SAFETY: `index < len`.
        unsafe {
            let ret;
            {
                let p = self.as_mut_ptr().add(index);
                ret = ptr::read(p);
                ptr::copy(p.add(1), p, len - index - 1);
            }
            self.set_len(len - 1);
            Ok(ret)
        }
    }

    /// Removes an element from the vector and returns it.
    ///
    /// The removed element is replaced by the last element.
    ///
    /// # Errors
    ///
    /// Returns [`IndexError::OutOfBounds`] if `index >= len`.
    pub fn swap_remove(&mut self, index: usize) -> Result<T, IndexError> {
        if index >= self.len {
            return Err(IndexError::OutOfBounds);
        }
        // SAFETY: `index < len`. `ptr::copy` handles the case where `index` is
        // the last element (copying a location onto itself).
        unsafe {
            let value = ptr::read(self.as_ptr().add(index));
            ptr::copy(
                self.as_ptr().add(self.len - 1),
                self.as_mut_ptr().add(index),
                1,
            );
            self.len -= 1;
            Ok(value)
        }
    }

    /// Moves all the elements of `other` into `self`, leaving `other` empty.
    pub fn append(&mut self, other: &mut Self) -> Result<(), ReserveError> {
        if other.is_empty() {
            other.clear();
            return Ok(());
        }
        self.reserve(other.len)?;
        // SAFETY: both buffers are valid, and we have enough capacity.
        unsafe {
            ptr::copy_nonoverlapping(other.as_ptr(), self.as_mut_ptr().add(self.len), other.len);
            self.len += other.len;
            other.set_len(0);
        }
        Ok(())
    }

    ////////////////////////////////////////////////////////////////////////
    // Bulk operations
    ////////////////////////////////////////////////////////////////////////

    /// Resizes the vector so that its length equals `new_len`, filling new
    /// slots with clones of `value`.
    pub fn resize(&mut self, new_len: usize, value: T) -> Result<(), ReserveError>
    where
        T: Clone,
    {
        let len = self.len;
        if new_len > len {
            self.extend_with(new_len - len, value)
        } else {
            self.truncate(new_len);
            Ok(())
        }
    }

    /// Resizes the vector, filling new slots with the result of `f`.
    pub fn resize_with<F>(&mut self, new_len: usize, mut f: F) -> Result<(), ReserveError>
    where
        F: FnMut() -> T,
    {
        if new_len > self.len {
            self.reserve(new_len - self.len)?;
            while self.len < new_len {
                let value = f();
                // SAFETY: capacity was reserved above.
                unsafe {
                    self.as_mut_ptr().add(self.len).write(value);
                    self.len += 1;
                }
            }
            Ok(())
        } else {
            self.truncate(new_len);
            Ok(())
        }
    }

    fn extend_with(&mut self, n: usize, value: T) -> Result<(), ReserveError>
    where
        T: Clone,
    {
        self.reserve(n)?;
        for _ in 1..n {
            self.push(value.clone())?;
        }
        if n > 0 {
            self.push(value)?;
        }
        Ok(())
    }

    /// Clones and appends all elements in a slice to the vector.
    pub fn extend_from_slice(&mut self, other: &[T]) -> Result<(), ReserveError>
    where
        T: Clone,
    {
        self.reserve(other.len())?;
        for item in other {
            self.push(item.clone())?;
        }
        Ok(())
    }

    /// Clones and appends a range of elements from within the vector.
    ///
    /// # Errors
    ///
    /// Returns [`VecError::Range`] if `src` is not a valid range for the
    /// current length, and [`VecError::Reserve`] if the vector must grow and
    /// the allocator fails.
    pub fn extend_from_within<R>(&mut self, src: R) -> Result<(), VecError>
    where
        R: RangeBounds<usize>,
        T: Clone,
    {
        let range = slice_range(src, self.len)?;
        self.reserve(range.len())?;
        // SAFETY: the source range is in bounds; we increment `len` as each
        // element becomes initialized so a panic in `clone` leaves the vector
        // in a consistent state.
        unsafe {
            let src_ptr = self.as_ptr().add(range.start);
            let dst = self.as_mut_ptr().add(self.len);
            for i in 0..range.len() {
                let value = (*src_ptr.add(i)).clone();
                dst.add(i).write(value);
                self.len += 1;
            }
        }
        Ok(())
    }

    /// Appends all elements produced by an iterator.
    pub fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) -> Result<(), ReserveError> {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        self.reserve(lower)?;
        for item in iter {
            self.push(item)?;
        }
        Ok(())
    }

    /// Splits the collection into two at the given index.
    ///
    /// # Errors
    ///
    /// Returns [`VecError::Index`] if `at > len`, and [`VecError::Reserve`] if
    /// the new vector's allocation fails.
    pub fn split_off(&mut self, at: usize) -> Result<Self, VecError> {
        if at > self.len {
            return Err(IndexError::OutOfBounds.into());
        }
        let other_len = self.len - at;
        let mut other = Self::with_capacity_in(other_len, self.buf.allocator())?;
        // SAFETY: `at <= len`, and `other` has room for `other_len`.
        unsafe {
            ptr::copy_nonoverlapping(self.as_ptr().add(at), other.as_mut_ptr(), other_len);
            self.len = at;
            other.set_len(other_len);
        }
        Ok(other)
    }

    /// Removes the subslice indicated by the given range and returns a
    /// double-ended iterator over it.
    ///
    /// # Errors
    ///
    /// Returns [`RangeError`] if `range` is not a valid range for the current
    /// length.
    pub fn drain<R>(&mut self, range: R) -> Result<Drain<'_, T>, RangeError>
    where
        R: RangeBounds<usize>,
    {
        let len = self.len();
        let Range { start, end } = slice_range(range, len)?;
        // SAFETY: the range was just checked against `len`.
        Ok(unsafe { self.drain_unchecked(start, end) })
    }

    /// Removes `start..end` and returns an iterator over it.
    ///
    /// # Safety
    ///
    /// `start <= end <= self.len()` must hold.
    pub(crate) unsafe fn drain_unchecked(&mut self, start: usize, end: usize) -> Drain<'_, T> {
        let len = self.len();
        debug_assert!(start <= end && end <= len);
        // SAFETY: the caller guarantees the range is in bounds. Shorten the
        // vector first so that a leaked `Drain` cannot expose moved-out
        // elements.
        unsafe {
            self.set_len(start);
            let range_slice = slice::from_raw_parts(self.as_ptr().add(start), end - start);
            Drain {
                tail_start: end,
                tail_len: len - end,
                iter: range_slice.iter(),
                vec: NonNull::from(self),
            }
        }
    }

    /// Converts the vector into a boxed slice, discarding excess capacity.
    ///
    /// Unlike std this is fallible: shrinking the buffer may need to
    /// reallocate, and allocation failure is reported as an error. On error
    /// the vector is dropped normally.
    pub fn into_boxed_slice(mut self) -> Result<Box<[T]>, ReserveError> {
        self.buf.shrink_to_fit(self.len)?;
        let me = mem::ManuallyDrop::new(self);
        let len = me.len;
        let ptr = me.buf.ptr();
        let alloc = me.buf.allocator();
        let slice = ptr::slice_from_raw_parts_mut(ptr, len);
        // SAFETY: the buffer holds exactly `len` initialized elements, and
        // ownership of the allocation is transferred to the box.
        Ok(unsafe { Box::from_raw_in(slice, alloc) })
    }

    /// Consumes the vector and returns a mutable slice backed by its buffer.
    pub fn leak(&mut self) -> &mut [T] {
        let len = self.len;
        let ptr = self.as_mut_ptr();
        let alloc = self.buf.allocator();
        // Forget the elements and the buffer, but leave `self` in a valid empty
        // state. Only the allocation is leaked; the elements stay alive in it.
        self.len = 0;
        let buf = mem::replace(&mut self.buf, RawVec::new_in(alloc));
        mem::forget(buf);
        // SAFETY: the allocation is leaked and remains valid for `'a`.
        unsafe { slice::from_raw_parts_mut(ptr, len) }
    }
    pub fn peek_mut(&mut self) -> Option<PeekMut<'_, T>> {
        PeekMut::new(self)
    }

    ////////////////////////////////////////////////////////////////////////
    // retain / dedup
    ////////////////////////////////////////////////////////////////////////

    /// Retains only the elements specified by the predicate.
    pub fn retain<F>(&mut self, mut f: F)
    where
        F: FnMut(&T) -> bool,
    {
        self.retain_mut(|elem| f(elem));
    }

    /// Retains only the elements specified by the predicate, passing a mutable
    /// reference to each element.
    pub fn retain_mut<F>(&mut self, mut f: F)
    where
        F: FnMut(&mut T) -> bool,
    {
        let original_len = self.len();
        if original_len == 0 {
            return;
        }

        struct PanicGuard<'a, T> {
            v: &'a mut Vec<T>,
            read: usize,
            write: usize,
            original_len: usize,
        }

        impl<T> Drop for PanicGuard<'_, T> {
            #[cold]
            fn drop(&mut self) {
                let remaining = self.original_len - self.read;
                // SAFETY: trailing unchecked items are valid.
                unsafe {
                    ptr::copy(
                        self.v.as_ptr().add(self.read),
                        self.v.as_mut_ptr().add(self.write),
                        remaining,
                    );
                    self.v.set_len(self.write + remaining);
                }
            }
        }

        let mut read = 0;
        loop {
            // SAFETY: `read < original_len`.
            let cur = unsafe { &mut *self.as_mut_ptr().add(read) };
            if !f(cur) {
                break;
            }
            read += 1;
            if read == original_len {
                return;
            }
        }

        let mut g = PanicGuard {
            v: self,
            read: read + 1,
            write: read,
            original_len,
        };
        // SAFETY: `read < original_len`.
        unsafe { ptr::drop_in_place(g.v.as_mut_ptr().add(read)) };

        while g.read < g.original_len {
            // SAFETY: `read < original_len`.
            let cur = unsafe { &mut *g.v.as_mut_ptr().add(g.read) };
            if !f(cur) {
                g.read += 1;
                unsafe { ptr::drop_in_place(cur) };
            } else {
                // SAFETY: `read > write`, so the slots do not overlap.
                unsafe {
                    let hole = g.v.as_mut_ptr().add(g.write);
                    ptr::copy_nonoverlapping(cur, hole, 1);
                }
                g.write += 1;
                g.read += 1;
            }
        }

        // SAFETY: `write <= original_len`.
        unsafe { g.v.set_len(g.write) };
        mem::forget(g);
    }

    /// Removes all but the first of consecutive elements that resolve to the
    /// same key.
    #[inline]
    pub fn dedup_by_key<F, K>(&mut self, mut key: F)
    where
        F: FnMut(&mut T) -> K,
        K: PartialEq,
    {
        self.dedup_by(|a, b| key(a) == key(b));
    }

    /// Removes all but the first of consecutive elements that are equal
    /// according to the given predicate.
    pub fn dedup_by<F>(&mut self, mut same_bucket: F)
    where
        F: FnMut(&mut T, &mut T) -> bool,
    {
        let len = self.len();
        if len <= 1 {
            return;
        }

        let mut first_duplicate_idx: usize = 1;
        let start = self.as_mut_ptr();
        while first_duplicate_idx != len {
            // SAFETY: `first_duplicate_idx` is in `[1, len)`.
            let found_duplicate = unsafe {
                let prev = start.add(first_duplicate_idx.wrapping_sub(1));
                let current = start.add(first_duplicate_idx);
                same_bucket(&mut *current, &mut *prev)
            };
            if found_duplicate {
                break;
            }
            first_duplicate_idx += 1;
        }
        if first_duplicate_idx == len {
            return;
        }

        struct FillGapOnDrop<'a, T> {
            read: usize,
            write: usize,
            vec: &'a mut Vec<T>,
        }

        impl<T> Drop for FillGapOnDrop<'_, T> {
            fn drop(&mut self) {
                // SAFETY: `read > write`, and both are in bounds.
                unsafe {
                    let ptr = self.vec.as_mut_ptr();
                    let len = self.vec.len();
                    let items_left = len.wrapping_sub(self.read);
                    let dropped_ptr = ptr.add(self.write);
                    let valid_ptr = ptr.add(self.read);
                    ptr::copy(valid_ptr, dropped_ptr, items_left);
                    let dropped = self.read.wrapping_sub(self.write);
                    self.vec.set_len(len - dropped);
                }
            }
        }

        let mut gap = FillGapOnDrop {
            read: first_duplicate_idx + 1,
            write: first_duplicate_idx,
            vec: self,
        };
        // SAFETY: `first_duplicate_idx < len`.
        unsafe { ptr::drop_in_place(start.add(first_duplicate_idx)) };

        // SAFETY: `read`, `write`, and `write - 1` are in bounds.
        unsafe {
            while gap.read < len {
                let read_ptr = start.add(gap.read);
                let prev_ptr = start.add(gap.write.wrapping_sub(1));
                let found_duplicate = same_bucket(&mut *read_ptr, &mut *prev_ptr);
                if found_duplicate {
                    gap.read += 1;
                    ptr::drop_in_place(read_ptr);
                } else {
                    let write_ptr = start.add(gap.write);
                    ptr::copy_nonoverlapping(read_ptr, write_ptr, 1);
                    gap.write += 1;
                    gap.read += 1;
                }
            }
            gap.vec.set_len(gap.write);
            mem::forget(gap);
        }
    }

    /// Removes consecutive repeated elements.
    #[inline]
    pub fn dedup(&mut self)
    where
        T: PartialEq,
    {
        self.dedup_by(|a, b| a == b);
    }

    ////////////////////////////////////////////////////////////////////////
    // Splice / extract_if
    ////////////////////////////////////////////////////////////////////////

    /// Creates a splicing iterator that replaces the specified range with the
    /// given iterator.
    ///
    /// Capacity is reserved for the replacement iterator's lower size hint
    /// only (the upper bound is not a guarantee and is treated as untrusted).
    /// If the iterator yields more than promised and the vector cannot grow
    /// while the guard is dropped, the remaining replacement elements are
    /// dropped.
    ///
    /// # Errors
    ///
    /// Returns [`VecError::Range`] if `range` is not valid for the current
    /// length, and [`VecError::Reserve`] if the reservation fails.
    pub fn splice<R, I>(
        &mut self,
        range: R,
        replace_with: I,
    ) -> Result<Splice<'_, I::IntoIter>, VecError>
    where
        R: RangeBounds<usize>,
        I: IntoIterator<Item = T>,
    {
        let len = self.len;
        let Range { start, end } = slice_range(range, len)?;
        let removed = end - start;

        let replace_with = replace_with.into_iter();
        let (lower, _upper) = replace_with.size_hint();
        // Reserve from the iterator's *lower* size-hint bound only. The upper
        // bound is not a guarantee (unlike the lower bound, which is, exactly
        // as `Vec::from_iter` and `Extend` already rely on) and must be
        // treated as untrusted: an iterator reporting a huge upper bound
        // would otherwise turn `splice` into a spurious allocation failure.
        // Extra elements beyond the hint are accommodated fallibly by
        // `Splice::drop`.
        self.reserve(lower.saturating_sub(removed))?;

        Ok(Splice {
            // SAFETY: `start..end` was checked against `len` above.
            drain: unsafe { self.drain_unchecked(start, end) },
            replace_with,
        })
    }

    /// Creates an iterator that removes every element in the given range for
    /// which the predicate returns `true`.
    ///
    /// # Errors
    ///
    /// Returns [`RangeError`] if `range` is not a valid range for the current
    /// length.
    pub fn extract_if<F, R>(
        &mut self,
        range: R,
        filter: F,
    ) -> Result<ExtractIf<'_, T, F>, RangeError>
    where
        F: FnMut(&mut T) -> bool,
        R: RangeBounds<usize>,
    {
        ExtractIf::new(self, filter, range)
    }

    ////////////////////////////////////////////////////////////////////////
    // Fallible trait replacements
    ////////////////////////////////////////////////////////////////////////

    /// Clones the vector, allocating with `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError>
    where
        T: Clone,
    {
        let mut out = Self::with_capacity_in(self.len, alloc)?;
        for item in self {
            out.push(item.clone())?;
        }
        Ok(out)
    }

    /// Clones the contents of `source` into `self`.
    pub fn clone_from_in(&mut self, source: &Self, alloc: Alloc) -> Result<(), ReserveError>
    where
        T: Clone,
    {
        self.clear();
        if self.capacity() == 0 {
            self.buf = RawVec::new_in(alloc);
        }
        self.reserve(source.len())?;
        for item in source {
            self.push(item.clone())?;
        }
        Ok(())
    }

    /// Builds a vector by cloning a slice, allocating with `alloc`.
    pub fn from_slice_in(slice: &[T], alloc: Alloc) -> Result<Self, ReserveError>
    where
        T: Clone,
    {
        let mut out = Self::with_capacity_in(slice.len(), alloc)?;
        out.extend_from_slice(slice)?;
        Ok(out)
    }

    /// Builds a vector from an array, allocating with `alloc`.
    pub fn from_array_in<const N: usize>(
        array: [T; N],
        alloc: Alloc,
    ) -> Result<Self, ReserveError> {
        Self::from_iter_in(array, alloc)
    }

    /// Builds a vector by consuming an iterator, allocating with `alloc`.
    pub fn from_iter_in<I>(iter: I, alloc: Alloc) -> Result<Self, ReserveError>
    where
        I: IntoIterator<Item = T>,
    {
        let mut out = Self::new_in(alloc);
        out.extend(iter)?;
        Ok(out)
    }

    /// Creates a vector with `n` clones of `elem`, allocating with `alloc`.
    pub fn from_elem_in(elem: T, n: usize, alloc: Alloc) -> Result<Self, ReserveError>
    where
        T: Clone,
    {
        let mut out = Self::with_capacity_in(n, alloc)?;
        out.extend_with(n, elem)?;
        Ok(out)
    }

    /// Creates a vector of length `n`, filling element `i` with `f(i)`.
    pub fn from_fn_in<F>(n: usize, mut f: F, alloc: Alloc) -> Result<Self, ReserveError>
    where
        F: FnMut(usize) -> T,
    {
        let mut out = Self::with_capacity_in(n, alloc)?;
        for i in 0..n {
            let value = f(i);
            // SAFETY: capacity for `n` elements was reserved, and `i < n`.
            unsafe {
                out.as_mut_ptr().add(i).write(value);
                out.len += 1;
            }
        }
        Ok(out)
    }
}

impl<T, const N: usize> Vec<[T; N]> {
    /// Flattens a `Vec<[T; N]>` into a `Vec<T>`.
    ///
    /// # Errors
    ///
    /// Returns [`ReserveError::CapacityOverflow`] if the flattened length or
    /// capacity cannot be represented. The original elements are dropped and
    /// the allocation is released in that case.
    pub fn into_flattened(self) -> Result<Vec<T>, ReserveError> {
        let (ptr, len, cap, alloc) = self.into_raw_parts_in();
        // The allocation holds `cap * N` elements of `T`; the flat length is
        // `len * N`. Both products can be made to overflow by padding the
        // vector with zero-sized elements, which used to panic.
        let (new_len, new_cap) = match (len.checked_mul(N), cap.checked_mul(N)) {
            (Some(new_len), Some(new_cap)) => (new_len, new_cap),
            _ => {
                // SAFETY: these are exactly the raw parts that `self` produced,
                // so rebuilding the vector takes ownership of the allocation
                // and drops the elements exactly once.
                drop(unsafe { Vec::<[T; N]>::from_raw_parts_in(ptr, len, cap, alloc) });
                return Err(ReserveError::CapacityOverflow);
            }
        };
        // SAFETY: `ptr` was allocated by `alloc` for `cap * size_of::<[T; N]>()`
        // bytes, which equals `new_cap * size_of::<T>()`.
        Ok(unsafe { Vec::<T>::from_raw_parts_in(ptr.cast(), new_len, new_cap, alloc) })
    }
}

////////////////////////////////////////////////////////////////////////////
// Drop
////////////////////////////////////////////////////////////////////////////

impl<T> Drop for Vec<T> {
    fn drop(&mut self) {
        // SAFETY: the first `len` elements are initialized. `RawVec`'s drop
        // frees the allocation afterwards.
        unsafe { ptr::drop_in_place(self.as_mut_slice()) };
    }
}

////////////////////////////////////////////////////////////////////////////
// Deref / AsRef / Borrow
////////////////////////////////////////////////////////////////////////////

// NOTE: `Vec` deliberately does not implement `Index`/`IndexMut`. Those impls
// in the standard library panic on out-of-bounds indices, and this port is
// panic-free: use `get`, `get_mut`, `as_slice` or `as_mut_slice` instead.
//
// `Deref` to `[T]` is kept because it is a plain, non-panicking conversion.
// It does mean that `v[i]` still compiles: the expression resolves to the
// `core` slice indexing impl, which panics inside `core::slice`, not in this
// crate's code. That is a slice operation on `[T]`, not a `Vec` operation.

impl<T> Deref for Vec<T> {
    type Target = [T];

    #[inline]
    fn deref(&self) -> &[T] {
        self.as_slice()
    }
}

impl<T> DerefMut for Vec<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut [T] {
        self.as_mut_slice()
    }
}

impl<T> AsRef<[T]> for Vec<T> {
    #[inline]
    fn as_ref(&self) -> &[T] {
        self.as_slice()
    }
}

impl<T> AsMut<[T]> for Vec<T> {
    #[inline]
    fn as_mut(&mut self) -> &mut [T] {
        self.as_mut_slice()
    }
}

impl<T> Borrow<[T]> for Vec<T> {
    #[inline]
    fn borrow(&self) -> &[T] {
        self.as_slice()
    }
}

impl<T> BorrowMut<[T]> for Vec<T> {
    #[inline]
    fn borrow_mut(&mut self) -> &mut [T] {
        self.as_mut_slice()
    }
}

////////////////////////////////////////////////////////////////////////////
// Formatting / comparison / hashing
////////////////////////////////////////////////////////////////////////////

impl<T: fmt::Debug> fmt::Debug for Vec<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<T, U> PartialEq<Vec<U>> for Vec<T>
where
    T: PartialEq<U>,
{
    #[inline]
    fn eq(&self, other: &Vec<U>) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl<T, U> PartialEq<[U]> for Vec<T>
where
    T: PartialEq<U>,
{
    #[inline]
    fn eq(&self, other: &[U]) -> bool {
        self.as_slice() == other
    }
}

impl<T, U> PartialEq<&[U]> for Vec<T>
where
    T: PartialEq<U>,
{
    #[inline]
    fn eq(&self, other: &&[U]) -> bool {
        self.as_slice() == *other
    }
}

impl<T, U> PartialEq<&mut [U]> for Vec<T>
where
    T: PartialEq<U>,
{
    #[inline]
    fn eq(&self, other: &&mut [U]) -> bool {
        self.as_slice() == *other
    }
}

impl<T, U, const N: usize> PartialEq<[U; N]> for Vec<T>
where
    T: PartialEq<U>,
{
    #[inline]
    fn eq(&self, other: &[U; N]) -> bool {
        self.as_slice() == &other[..]
    }
}

impl<T, U, const N: usize> PartialEq<&[U; N]> for Vec<T>
where
    T: PartialEq<U>,
{
    #[inline]
    fn eq(&self, other: &&[U; N]) -> bool {
        self.as_slice() == &other[..]
    }
}

impl<T, U> PartialEq<Vec<U>> for &[T]
where
    T: PartialEq<U>,
{
    #[inline]
    fn eq(&self, other: &Vec<U>) -> bool {
        *self == other.as_slice()
    }
}

impl<T, U> PartialEq<Vec<U>> for &mut [T]
where
    T: PartialEq<U>,
{
    #[inline]
    fn eq(&self, other: &Vec<U>) -> bool {
        **self == *other.as_slice()
    }
}

impl<T: Eq> Eq for Vec<T> {}

impl<T: PartialOrd> PartialOrd for Vec<T> {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        PartialOrd::partial_cmp(self.as_slice(), other.as_slice())
    }
}

impl<T: Ord> Ord for Vec<T> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        Ord::cmp(self.as_slice(), other.as_slice())
    }
}

impl<T: Hash> Hash for Vec<T> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        Hash::hash(self.as_slice(), state)
    }
}

////////////////////////////////////////////////////////////////////////////
// IntoIterator
////////////////////////////////////////////////////////////////////////////

impl<T> IntoIterator for Vec<T> {
    type Item = T;
    type IntoIter = IntoIter<T>;

    fn into_iter(self) -> Self::IntoIter {
        let me = ManuallyDrop::new(self);
        IntoIter::new(
            me.buf.non_null(),
            me.len,
            me.buf.raw_capacity(),
            me.buf.allocator(),
        )
    }
}

impl<'a, T> IntoIterator for &'a Vec<T> {
    type Item = &'a T;
    type IntoIter = slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

impl<'a, T> IntoIterator for &'a mut Vec<T> {
    type Item = &'a mut T;
    type IntoIter = slice::IterMut<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.as_mut_slice().iter_mut()
    }
}

////////////////////////////////////////////////////////////////////////////
// Fallible `ToOwned` support
////////////////////////////////////////////////////////////////////////////

/// Fallible counterpart of `impl<T: Clone> ToOwned for [T]` from the standard
/// library.
impl<T: Clone> FallibleToOwned for [T] {
    type Owned = Vec<T>;

    fn to_owned_in(&self, alloc: Alloc) -> Result<Vec<T>, ReserveError> {
        Vec::from_slice_in(self, alloc)
    }

    fn clone_into_in(&self, target: &mut Vec<T>, _alloc: Alloc) -> Result<(), ReserveError> {
        // Reserve before clearing so a failure leaves `target` unchanged.
        target.reserve(self.len())?;
        target.clear();
        target.extend_from_slice(self)
    }
}

impl<'a, T: Clone> From<&'a [T]> for Cow<'a, [T]> {
    fn from(s: &'a [T]) -> Self {
        Cow::Borrowed(s)
    }
}

impl<'a, T: Clone, const N: usize> From<&'a [T; N]> for Cow<'a, [T]> {
    fn from(s: &'a [T; N]) -> Self {
        Cow::Borrowed(s as &[_])
    }
}

impl<'a, T: Clone> From<Vec<T>> for Cow<'a, [T]> {
    fn from(v: Vec<T>) -> Self {
        Cow::Owned(v)
    }
}

impl<'a, T: Clone> From<&'a Vec<T>> for Cow<'a, [T]> {
    fn from(v: &'a Vec<T>) -> Self {
        Cow::Borrowed(v.as_slice())
    }
}
