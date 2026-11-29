//! Fallible port of `alloc::collections::VecDeque` from Rust 1.99.0.
//!
//! The algorithms, invariants, and ring-buffer handling follow the standard
//! library. The generic allocator parameter is replaced by the concrete,
//! size-only [`Alloc`], and every operation that can allocate returns
//! [`ReserveError`].
//!
//! Unlike the standard library, no safe operation panics:
//!
//! * Indexed operations take `usize`s and return [`IndexError`] (or `None`)
//!   instead of panicking on out-of-bounds indices.
//! * Range-based operations return [`RangeError`] instead of panicking on an
//!   invalid range.
//! * Operations that both index/range and allocate return [`Error`], which
//!   combines those possibilities with [`ReserveError`].
//! * The panicking `Index`/`IndexMut` trait impls are not provided; use
//!   [`VecDeque::get`], [`VecDeque::get_mut`], or [`VecDeque::as_slices`].

use core::cmp::{self, Ordering};
use core::fmt;
use core::hash::{Hash, Hasher};
use core::iter::{repeat_n, repeat_with};
use core::mem::{self, ManuallyDrop};
use core::ops::{Bound, Range, RangeBounds};
use core::ptr;
use core::slice;

use crate::alloc::Alloc;
use crate::raw_vec::{RawVec, ReserveError};

mod drain;
mod extract_if;
mod into_iter;
mod iter;
mod iter_mut;
mod splice;

pub use drain::Drain;
pub use extract_if::ExtractIf;
pub use into_iter::IntoIter;
pub use iter::Iter;
pub use iter_mut::IterMut;
pub use splice::Splice;

use self::index::{WrappedIndex, wrap_index};

fn is_zst<T>() -> bool {
    mem::size_of::<T>() == 0
}

/// Error returned when an index is out of bounds for a deque operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexError {
    /// The index is not a valid position for the operation.
    ///
    /// For read/swap/remove-like operations this means `index >= len`; for
    /// insertion and splitting it means `index > len`.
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

/// Error returned when a range is invalid for a deque operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeError {
    /// The range's start bound is strictly greater than its end bound.
    StartGreaterThanEnd,
    /// The range's end bound is greater than the deque length.
    EndOutOfBounds,
    /// A range bound could not be represented as a `usize` index (for example
    /// `Excluded(usize::MAX)` as a start bound).
    Overflow,
}

impl fmt::Display for RangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RangeError::StartGreaterThanEnd => f.write_str("range start is greater than range end"),
            RangeError::EndOutOfBounds => f.write_str("range end is out of bounds"),
            RangeError::Overflow => f.write_str("range bound overflowed `usize`"),
        }
    }
}

impl core::error::Error for RangeError {}

/// Error returned by deque operations that may fail because of an invalid
/// index, an invalid range, or an allocation failure.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// An index was out of bounds.
    Index(IndexError),
    /// A range was invalid.
    Range(RangeError),
    /// The allocator could not provide the requested memory.
    Reserve(ReserveError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Index(err) => err.fmt(f),
            Error::Range(err) => err.fmt(f),
            Error::Reserve(err) => err.fmt(f),
        }
    }
}

impl core::error::Error for Error {}

impl From<IndexError> for Error {
    fn from(err: IndexError) -> Self {
        Error::Index(err)
    }
}

impl From<RangeError> for Error {
    fn from(err: RangeError) -> Self {
        Error::Range(err)
    }
}

impl From<ReserveError> for Error {
    fn from(err: ReserveError) -> Self {
        Error::Reserve(err)
    }
}

/// Normalizes a `RangeBounds<usize>` against a deque length without panicking.
fn checked_slice_range<R: RangeBounds<usize>>(
    range: R,
    len: usize,
) -> Result<Range<usize>, RangeError> {
    let start = match range.start_bound() {
        Bound::Included(&n) => n,
        Bound::Excluded(&n) => n.checked_add(1).ok_or(RangeError::Overflow)?,
        Bound::Unbounded => 0,
    };
    let end = match range.end_bound() {
        Bound::Included(&n) => n.checked_add(1).ok_or(RangeError::Overflow)?,
        Bound::Excluded(&n) => n,
        Bound::Unbounded => len,
    };
    if start > end {
        return Err(RangeError::StartGreaterThanEnd);
    }
    if end > len {
        return Err(RangeError::EndOutOfBounds);
    }
    Ok(start..end)
}

/// A double-ended queue implemented with a growable ring buffer.
///
/// Constructors require an explicit allocator: use [`VecDeque::new_in`] and
/// [`VecDeque::with_capacity_in`]. All allocating methods are fallible and
/// return [`ReserveError`] on failure.
pub struct VecDeque<T> {
    // `self[0]`, if it exists, is `buf[head]`.
    // `head < buf.capacity()`, unless `buf.capacity() == 0` when `head == 0`.
    head: WrappedIndex,
    // The number of initialized elements, starting from the one at `head` and
    // potentially wrapping around.
    len: usize,
    buf: RawVec<T>,
}

/// Runs the destructor for all items in the slice when it gets dropped (normally
/// or during unwinding).
struct Dropper<'a, T>(&'a mut [T]);

impl<T> Drop for Dropper<'_, T> {
    fn drop(&mut self) {
        // SAFETY: the slice is a valid initialized subslice of the deque.
        unsafe {
            ptr::drop_in_place(self.0);
        }
    }
}

impl<T> Drop for VecDeque<T> {
    fn drop(&mut self) {
        let (front, back) = self.as_mut_slices();
        // SAFETY: the two slices are disjoint, initialized, and together cover
        // every live element. `RawVec` frees the allocation afterwards.
        unsafe {
            let _back_dropper = Dropper(back);
            ptr::drop_in_place(front);
        }
    }
}

// SAFETY: the deque owns its elements and allocation; sending/sharing it is
// exactly as safe as sending/sharing the elements.
unsafe impl<T: Send> Send for VecDeque<T> {}
unsafe impl<T: Sync> Sync for VecDeque<T> {}

impl<T> VecDeque<T> {
    ////////////////////////////////////////////////////////////////////////
    // Constructors
    ////////////////////////////////////////////////////////////////////////

    /// Constructs an empty deque using the given allocator.
    #[inline]
    pub const fn new_in(alloc: Alloc) -> Self {
        VecDeque {
            head: WrappedIndex::zero(),
            len: 0,
            buf: RawVec::new_in(alloc),
        }
    }

    /// Constructs an empty deque with space for at least `capacity` elements.
    pub fn with_capacity_in(capacity: usize, alloc: Alloc) -> Result<Self, ReserveError> {
        Ok(VecDeque {
            head: WrappedIndex::zero(),
            len: 0,
            buf: RawVec::with_capacity_in(capacity, alloc)?,
        })
    }

    /// Creates a `VecDeque` from a raw allocation when the initialized part of
    /// that allocation forms a contiguous subslice thereof.
    ///
    /// # Safety
    ///
    /// All the usual requirements on the allocated memory like in
    /// `Vec::from_raw_parts_in`, but takes a *range* of elements that are
    /// initialized rather than only supporting `0..len`. Requires that
    /// `initialized.start <= initialized.end <= capacity`.
    pub unsafe fn from_contiguous_raw_parts_in(
        ptr: *mut T,
        initialized: Range<usize>,
        capacity: usize,
        alloc: Alloc,
    ) -> Self {
        debug_assert!(initialized.start <= initialized.end);
        debug_assert!(initialized.end <= capacity);

        // SAFETY: the caller guarantees the range is valid and the allocation
        // is valid for use in `RawVec`.
        unsafe {
            VecDeque {
                head: WrappedIndex::from_arbitrary_number(initialized.start),
                len: initialized.end - initialized.start,
                buf: RawVec::from_raw_parts_in(ptr, capacity, alloc),
            }
        }
    }

    /// Creates a `VecDeque` directly from a raw pointer, length, and capacity.
    ///
    /// # Safety
    ///
    /// See `VecDeque::from_raw_parts` in the standard library.
    pub unsafe fn from_raw_parts_in(
        ptr: *mut T,
        len: usize,
        capacity: usize,
        alloc: Alloc,
    ) -> Self {
        // SAFETY: guaranteed by the caller.
        unsafe { Self::from_contiguous_raw_parts_in(ptr, 0..len, capacity, alloc) }
    }

    ////////////////////////////////////////////////////////////////////////
    // Internal helpers
    ////////////////////////////////////////////////////////////////////////

    /// Marginally more convenient.
    #[inline]
    fn ptr(&self) -> *mut T {
        self.buf.ptr()
    }

    /// Appends an element to the buffer.
    ///
    /// # Safety
    ///
    /// May only be called if `deque.len() < deque.capacity()`.
    #[inline]
    unsafe fn push_unchecked(&mut self, element: T) {
        // SAFETY: because of the precondition, there is space in the logical
        // array after the last element.
        unsafe { self.buffer_write(self.to_wrapped_index(self.len), element) };
        // This can't overflow because `deque.len() < deque.capacity() <= usize::MAX`.
        self.len += 1;
    }

    /// Prepends an element to the buffer.
    ///
    /// # Safety
    ///
    /// May only be called if `deque.len() < deque.capacity()`.
    #[inline]
    unsafe fn push_front_unchecked(&mut self, element: T) {
        self.head = self.wrap_sub(self.head, 1);
        // SAFETY: the precondition guarantees there is space before the first
        // element (where `self.head` is now).
        unsafe { self.buffer_write(self.head, element) };
        self.len += 1;
    }

    /// Moves an element out of the buffer.
    #[inline]
    unsafe fn buffer_read(&mut self, off: WrappedIndex) -> T {
        // SAFETY: `off` refers to an initialized, in-bounds element.
        unsafe { ptr::read(self.ptr().add(off.as_index())) }
    }

    /// Writes an element into the buffer, returning a reference to it.
    ///
    /// # Safety
    ///
    /// May only be called if `off < self.capacity()`.
    #[inline]
    unsafe fn buffer_write(&mut self, off: WrappedIndex, value: T) -> &mut T {
        // SAFETY: `off` is in bounds and the slot is uninitialized or dead.
        unsafe {
            let ptr = self.ptr().add(off.as_index());
            ptr::write(ptr, value);
            &mut *ptr
        }
    }

    /// Returns a slice pointer into the buffer.
    ///
    /// `range` must lie inside `0..self.capacity()`.
    #[inline]
    unsafe fn buffer_range(&self, range: Range<usize>) -> *mut [T] {
        // SAFETY: the range is in bounds.
        unsafe {
            ptr::slice_from_raw_parts_mut(self.ptr().add(range.start), range.end - range.start)
        }
    }

    /// Returns `true` if the buffer is at full capacity.
    #[inline]
    fn is_full(&self) -> bool {
        self.len == self.capacity()
    }

    /// Returns the index in the underlying buffer for a given logical element
    /// index + addend.
    #[inline]
    fn wrap_add(&self, idx: WrappedIndex, addend: usize) -> WrappedIndex {
        wrap_index(idx.as_index().wrapping_add(addend), self.capacity())
    }

    #[inline]
    fn to_wrapped_index(&self, idx: usize) -> WrappedIndex {
        self.wrap_add(self.head, idx)
    }

    /// Returns the index in the underlying buffer for a given logical element
    /// index - subtrahend.
    #[inline]
    fn wrap_sub(&self, idx: WrappedIndex, subtrahend: usize) -> WrappedIndex {
        wrap_index(
            idx.as_index()
                .wrapping_sub(subtrahend)
                .wrapping_add(self.capacity()),
            self.capacity(),
        )
    }

    /// Get source, destination and count (like the arguments to
    /// [`ptr::copy_nonoverlapping`]) for copying `count` values from index
    /// `src` to index `dst`. One of the ranges can wrap around the physical
    /// buffer, so two triples are returned.
    ///
    /// # Safety
    ///
    /// - Ranges must not overlap: `src.abs_diff(dst) >= count`.
    /// - Ranges must be in bounds of the logical buffer.
    /// - `head` must be in bounds.
    unsafe fn nonoverlapping_ranges(
        &mut self,
        src: usize,
        dst: usize,
        count: usize,
        head: WrappedIndex,
    ) -> [(*const T, *mut T, usize); 2] {
        debug_assert!(
            src.abs_diff(dst) >= count,
            "`src` and `dst` must not overlap. src={src} dst={dst} count={count}",
        );
        debug_assert!(
            src.max(dst) + count <= self.capacity(),
            "ranges must be in bounds. src={src} dst={dst} count={count} cap={}",
            self.capacity(),
        );

        let wrapped_src = self.wrap_add(head, src);
        let wrapped_dst = self.wrap_add(head, dst);

        let room_after_src = self.capacity() - wrapped_src.as_index();
        let room_after_dst = self.capacity() - wrapped_dst.as_index();

        let src_wraps = room_after_src < count;
        let dst_wraps = room_after_dst < count;

        debug_assert!(
            !(src_wraps && dst_wraps),
            "BUG: at most one of src and dst can wrap. src={src} dst={dst} count={count} cap={}",
            self.capacity(),
        );

        // SAFETY: all pointers point into the live allocation.
        unsafe {
            let ptr = self.ptr();
            let src_ptr = ptr.add(wrapped_src.as_index());
            let dst_ptr = ptr.add(wrapped_dst.as_index());

            if src_wraps {
                [
                    (src_ptr, dst_ptr, room_after_src),
                    (ptr, dst_ptr.add(room_after_src), count - room_after_src),
                ]
            } else if dst_wraps {
                [
                    (src_ptr, dst_ptr, room_after_dst),
                    (src_ptr.add(room_after_dst), ptr, count - room_after_dst),
                ]
            } else {
                [
                    (src_ptr, dst_ptr, count),
                    // Null pointers are fine as long as the count is 0.
                    (ptr::null(), ptr::null_mut(), 0),
                ]
            }
        }
    }

    /// Copies a contiguous block of memory `len` long from `src` to `dst`.
    #[inline]
    unsafe fn copy(&mut self, src: WrappedIndex, dst: WrappedIndex, len: usize) {
        debug_assert!(dst + len <= self.capacity());
        debug_assert!(src + len <= self.capacity());
        // SAFETY: both ranges are in bounds of the same allocation.
        unsafe {
            ptr::copy(
                self.ptr().add(src.as_index()),
                self.ptr().add(dst.as_index()),
                len,
            );
        }
    }

    /// Copies a contiguous block of memory `len` long from `src` to `dst`.
    #[inline]
    unsafe fn copy_nonoverlapping(&mut self, src: WrappedIndex, dst: WrappedIndex, len: usize) {
        debug_assert!(dst + len <= self.capacity());
        debug_assert!(src + len <= self.capacity());
        // SAFETY: both ranges are in bounds and non-overlapping.
        unsafe {
            ptr::copy_nonoverlapping(
                self.ptr().add(src.as_index()),
                self.ptr().add(dst.as_index()),
                len,
            );
        }
    }

    /// Copies a potentially wrapping block of memory `len` long from `src` to
    /// `dst`.
    ///
    /// `(abs(dst - src) + len)` must be no larger than `capacity()` (there
    /// must be at most one continuous overlapping region between `src` and
    /// `dst`).
    unsafe fn wrap_copy(&mut self, src: WrappedIndex, dst: WrappedIndex, len: usize) {
        debug_assert!(
            cmp::min(src.abs_diff(dst), self.capacity() - src.abs_diff(dst)) + len
                <= self.capacity(),
            "wrc dst={} src={} len={} cap={}",
            dst,
            src,
            len,
            self.capacity()
        );

        // If T is a ZST, don't do any copying.
        if is_zst::<T>() || src == dst || len == 0 {
            return;
        }

        let dst_after_src = self.wrap_sub(dst, src.as_index()) < len;

        let src_pre_wrap_len = self.capacity() - src.as_index();
        let dst_pre_wrap_len = self.capacity() - dst.as_index();
        let src_wraps = src_pre_wrap_len < len;
        let dst_wraps = dst_pre_wrap_len < len;

        match (dst_after_src, src_wraps, dst_wraps) {
            (_, false, false) => {
                // src doesn't wrap, dst doesn't wrap.
                // SAFETY: the caller guarantees a single overlapping region.
                unsafe {
                    self.copy(src, dst, len);
                }
            }
            (false, false, true) => {
                // dst before src, src doesn't wrap, dst wraps.
                // SAFETY: see above.
                unsafe {
                    self.copy(src, dst, dst_pre_wrap_len);
                    self.copy(
                        src.add(dst_pre_wrap_len),
                        WrappedIndex::zero(),
                        len - dst_pre_wrap_len,
                    );
                }
            }
            (true, false, true) => {
                // src before dst, src doesn't wrap, dst wraps.
                // SAFETY: see above.
                unsafe {
                    self.copy(
                        src.add(dst_pre_wrap_len),
                        WrappedIndex::zero(),
                        len - dst_pre_wrap_len,
                    );
                    self.copy(src, dst, dst_pre_wrap_len);
                }
            }
            (false, true, false) => {
                // dst before src, src wraps, dst doesn't wrap.
                // SAFETY: see above.
                unsafe {
                    self.copy(src, dst, src_pre_wrap_len);
                    self.copy(
                        WrappedIndex::zero(),
                        dst.add(src_pre_wrap_len),
                        len - src_pre_wrap_len,
                    );
                }
            }
            (true, true, false) => {
                // src before dst, src wraps, dst doesn't wrap.
                // SAFETY: see above.
                unsafe {
                    self.copy(
                        WrappedIndex::zero(),
                        dst.add(src_pre_wrap_len),
                        len - src_pre_wrap_len,
                    );
                    self.copy(src, dst, src_pre_wrap_len);
                }
            }
            (false, true, true) => {
                // dst before src, src wraps, dst wraps.
                debug_assert!(dst_pre_wrap_len > src_pre_wrap_len);
                let delta = dst_pre_wrap_len - src_pre_wrap_len;
                // SAFETY: see above.
                unsafe {
                    self.copy(src, dst, src_pre_wrap_len);
                    self.copy(WrappedIndex::zero(), dst.add(src_pre_wrap_len), delta);
                    self.copy(
                        WrappedIndex::from_arbitrary_number(delta),
                        WrappedIndex::zero(),
                        len - dst_pre_wrap_len,
                    );
                }
            }
            (true, true, true) => {
                // src before dst, src wraps, dst wraps.
                debug_assert!(src_pre_wrap_len > dst_pre_wrap_len);
                let delta = src_pre_wrap_len - dst_pre_wrap_len;
                // SAFETY: see above.
                unsafe {
                    self.copy(
                        WrappedIndex::zero(),
                        WrappedIndex::from_arbitrary_number(delta),
                        len - src_pre_wrap_len,
                    );
                    self.copy(
                        WrappedIndex::from_arbitrary_number(self.capacity() - delta),
                        WrappedIndex::zero(),
                        delta,
                    );
                    self.copy(src, dst, dst_pre_wrap_len);
                }
            }
        }
    }

    /// Copies all values from `src` to `dst`, wrapping around if needed.
    ///
    /// Assumes capacity is sufficient.
    #[inline]
    unsafe fn copy_slice(&mut self, dst: WrappedIndex, src: &[T]) {
        debug_assert!(src.len() <= self.capacity());
        let head_room = self.capacity() - dst.as_index();
        if src.len() <= head_room {
            // SAFETY: the destination range is in bounds and non-overlapping.
            unsafe {
                ptr::copy_nonoverlapping(src.as_ptr(), self.ptr().add(dst.as_index()), src.len());
            }
        } else {
            let (left, right) = src.split_at(head_room);
            // SAFETY: both destination ranges are in bounds.
            unsafe {
                ptr::copy_nonoverlapping(left.as_ptr(), self.ptr().add(dst.as_index()), left.len());
                ptr::copy_nonoverlapping(right.as_ptr(), self.ptr(), right.len());
            }
        }
    }

    /// Frobs the head and tail sections around to handle the fact that we just
    /// reallocated. Unsafe because it trusts `old_capacity`.
    #[inline]
    unsafe fn handle_capacity_increase(&mut self, old_capacity: usize) {
        let new_capacity = self.capacity();
        debug_assert!(new_capacity >= old_capacity);

        // Move the shortest contiguous section of the ring buffer.
        //
        // A: head + len <= old capacity, nothing to do.
        // B: head is near the end and the tail fits into the new space.
        // C: move the head slice to the end of the new buffer.
        //
        // can't use is_contiguous() because the capacity is already updated.
        if self.head <= old_capacity - self.len {
            // A
        } else {
            let head_len = old_capacity - self.head.as_index();
            let tail_len = self.len - head_len;
            if head_len > tail_len && new_capacity - old_capacity >= tail_len {
                // B
                // SAFETY: the tail is in bounds of the old and new buffers.
                unsafe {
                    self.copy_nonoverlapping(
                        WrappedIndex::zero(),
                        WrappedIndex::from_arbitrary_number(old_capacity),
                        tail_len,
                    );
                }
            } else {
                // C
                let new_head = WrappedIndex::from_arbitrary_number(new_capacity - head_len);
                // SAFETY: `new_head` is in bounds of the new buffer.
                unsafe {
                    // can't use copy_nonoverlapping here, because if e.g. head_len = 2
                    // and new_capacity = old_capacity + 1, then the heads overlap.
                    self.copy(self.head, new_head, head_len);
                }
                self.head = new_head;
            }
        }
        debug_assert!(self.head < self.capacity() || self.capacity() == 0);
    }

    /// Creates an iterator which uses a closure to determine if an element in
    /// the range should be removed.
    ///
    /// Returns [`RangeError`] if the range is invalid for this deque.
    pub fn extract_if<F, R>(
        &mut self,
        range: R,
        filter: F,
    ) -> Result<ExtractIf<'_, T, F>, RangeError>
    where
        F: FnMut(&mut T) -> bool,
        R: RangeBounds<usize>,
    {
        let range = checked_slice_range(range, self.len)?;
        Ok(ExtractIf::new(self, filter, range))
    }

    ////////////////////////////////////////////////////////////////////////
    // Basic accessors
    ////////////////////////////////////////////////////////////////////////

    /// Provides a reference to the element at the given index.
    pub fn get(&self, index: usize) -> Option<&T> {
        if index < self.len {
            // SAFETY: `index` is in bounds and the element is initialized.
            unsafe { Some(self.get_unchecked(index)) }
        } else {
            None
        }
    }

    /// Provides a mutable reference to the element at the given index.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut T> {
        if index < self.len {
            // SAFETY: `index` is in bounds and the element is initialized.
            unsafe { Some(self.get_unchecked_mut(index)) }
        } else {
            None
        }
    }

    /// # Safety
    ///
    /// `index` must be less than `self.len()`.
    #[inline]
    unsafe fn get_unchecked(&self, index: usize) -> &T {
        let idx = self.to_wrapped_index(index);
        // SAFETY: guaranteed by the caller.
        unsafe { &*self.ptr().add(idx.as_index()) }
    }

    /// # Safety
    ///
    /// `index` must be less than `self.len()`.
    #[inline]
    unsafe fn get_unchecked_mut(&mut self, index: usize) -> &mut T {
        let idx = self.to_wrapped_index(index);
        // SAFETY: guaranteed by the caller.
        unsafe { &mut *self.ptr().add(idx.as_index()) }
    }

    /// Swaps elements at indices `i` and `j`.
    ///
    /// Returns [`IndexError::OutOfBounds`] if either index is out of bounds.
    pub fn swap(&mut self, i: usize, j: usize) -> Result<(), IndexError> {
        if i < self.len() && j < self.len() {
            self.swap_unchecked(i, j);
            Ok(())
        } else {
            Err(IndexError::OutOfBounds)
        }
    }

    /// # Safety
    ///
    /// `i` and `j` must be less than `self.len()`.
    #[inline]
    fn swap_unchecked(&mut self, i: usize, j: usize) {
        let ri = self.to_wrapped_index(i);
        let rj = self.to_wrapped_index(j);
        // SAFETY: both indices are in bounds.
        unsafe { ptr::swap(self.ptr().add(ri.as_index()), self.ptr().add(rj.as_index())) }
    }

    /// Returns the number of elements the deque can hold without reallocating.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.buf.capacity()
    }

    /// Reserves the minimum capacity for at least `additional` more elements.
    pub fn reserve_exact(&mut self, additional: usize) -> Result<(), ReserveError> {
        let new_cap = self
            .len
            .checked_add(additional)
            .ok_or(ReserveError::CapacityOverflow)?;
        let old_cap = self.capacity();

        if new_cap > old_cap {
            self.buf.reserve_exact(self.len, additional)?;
            // SAFETY: the buffer just grew to at least `new_cap`.
            unsafe {
                self.handle_capacity_increase(old_cap);
            }
        }
        Ok(())
    }

    /// Reserves capacity for at least `additional` more elements.
    pub fn reserve(&mut self, additional: usize) -> Result<(), ReserveError> {
        let new_cap = self
            .len
            .checked_add(additional)
            .ok_or(ReserveError::CapacityOverflow)?;
        let old_cap = self.capacity();

        if new_cap > old_cap {
            self.buf.reserve(self.len, additional)?;
            // SAFETY: the buffer just grew to at least `new_cap`.
            unsafe {
                self.handle_capacity_increase(old_cap);
            }
        }
        Ok(())
    }

    /// Shrinks the capacity of the deque as much as possible.
    pub fn shrink_to_fit(&mut self) -> Result<(), ReserveError> {
        self.shrink_to(0)
    }

    /// Shrinks the capacity of the deque with a lower bound.
    pub fn shrink_to(&mut self, min_capacity: usize) -> Result<(), ReserveError> {
        let target_cap = min_capacity.max(self.len);

        // Never shrink ZSTs.
        if is_zst::<T>() || self.capacity() <= target_cap {
            return Ok(());
        }

        // There are three cases of interest:
        //   All elements are out of desired bounds.
        //   Elements are contiguous, and tail is out of desired bounds.
        //   Elements are discontiguous.
        //
        // At all other times, element positions are unaffected.

        // `head` and `len` are at most `isize::MAX` and `target_cap <
        // self.capacity()`, so nothing can overflow.
        let tail_outside = (target_cap + 1..=self.capacity()).contains(&(self.head + self.len));
        let old_head = self.head;

        if self.len == 0 {
            self.head = WrappedIndex::zero();
        } else if self.head.as_index() >= target_cap && tail_outside {
            // Head and tail are both out of bounds, so copy all of them to the
            // front.
            // SAFETY: non-overlapping because `self.head >= target_cap >= self.len`.
            unsafe {
                self.copy_nonoverlapping(self.head, WrappedIndex::zero(), self.len);
            }
            self.head = WrappedIndex::zero();
        } else if self.head < target_cap && tail_outside {
            // Head is in bounds, tail is out of bounds. Copy the overflowing
            // part to the beginning of the buffer.
            let len = self.head + self.len - target_cap;
            // SAFETY: `head < target_cap`, and `target_cap + len <= capacity`.
            unsafe {
                self.copy_nonoverlapping(
                    WrappedIndex::from_arbitrary_number(target_cap),
                    WrappedIndex::zero(),
                    len,
                );
            }
        } else if !self.is_contiguous() {
            // The head slice is at least partially out of bounds, tail is in
            // bounds. Copy the head backwards so it lines up with the target
            // capacity.
            let head_len = self.capacity() - self.head.as_index();

            // `head_len` is at least one, so `new_head` will be `< target_cap`.
            let new_head = WrappedIndex::from_arbitrary_number(target_cap - head_len);
            // SAFETY: the new head region is in bounds.
            unsafe {
                // can't use `copy_nonoverlapping()` here because the new and old
                // regions for the head might overlap.
                self.copy(self.head, new_head, head_len);
            }
            self.head = new_head;
        }

        if let Err(err) = self.buf.shrink_to_fit(target_cap) {
            // The allocation did not change, so undo the head rearrangement.
            // SAFETY: `abort_shrink` restores a consistent layout for the old
            // capacity.
            unsafe {
                self.abort_shrink(old_head, target_cap);
            }
            return Err(err);
        }

        debug_assert!(self.head < self.capacity() || self.capacity() == 0);
        debug_assert!(self.len <= self.capacity());
        Ok(())
    }

    /// Reverts the deque back into a consistent state in case `shrink_to`
    /// failed.
    ///
    /// # Safety
    ///
    /// `old_head` must be the head index before the rearrangement and
    /// `target_cap` the capacity that was attempted.
    unsafe fn abort_shrink(&mut self, old_head: WrappedIndex, target_cap: usize) {
        // Moral equivalent of self.head + self.len <= target_cap. Won't
        // overflow because `self.len <= target_cap`.
        if self.head <= target_cap - self.len {
            // The deque's buffer is contiguous, so no need to copy anything
            // around.
            return;
        }

        // `shrink_to` already copied the head to fit into the new capacity, so
        // this won't overflow.
        let head_len = target_cap - self.head.as_index();
        // `self.head > target_cap - self.len` => `self.len > target_cap -
        // self.head =: head_len`, so this must be positive.
        let tail_len = self.len - head_len;

        if tail_len <= cmp::min(head_len, self.capacity() - target_cap) {
            // There's enough spare capacity to copy the tail to the back.
            // SAFETY: the source and destination do not overlap.
            unsafe {
                self.copy_nonoverlapping(
                    WrappedIndex::zero(),
                    WrappedIndex::from_arbitrary_number(target_cap),
                    tail_len,
                );
            }
        } else {
            // The old and the new head slice can overlap.
            // SAFETY: both regions are in bounds of the old allocation.
            unsafe {
                self.copy(self.head, old_head, head_len);
                self.head = old_head;
            }
        }
    }

    /// Shortens the deque, keeping the first `len` elements and dropping the
    /// rest.
    pub fn truncate(&mut self, len: usize) {
        // SAFETY: any slice passed to `drop_in_place` is valid; the head of the
        // deque is moved before dropping so no value is dropped twice.
        unsafe {
            if len >= self.len {
                return;
            }

            let (front, back) = self.as_mut_slices();
            if len > front.len() {
                let begin = len - front.len();
                let drop_back = back.get_unchecked_mut(begin..) as *mut _;
                self.len = len;
                ptr::drop_in_place(drop_back);
            } else {
                let drop_back = back as *mut _;
                let drop_front = front.get_unchecked_mut(len..) as *mut _;
                self.len = len;

                // Make sure the second half is dropped even when a destructor
                // in the first one panics.
                let _back_dropper = Dropper(&mut *drop_back);
                ptr::drop_in_place(drop_front);
            }
        }
    }

    /// Shortens the deque, keeping the last `len` elements and dropping the
    /// rest.
    pub fn retain_back(&mut self, len: usize) {
        // SAFETY: see `truncate`. The head is moved before dropping.
        unsafe {
            if len >= self.len {
                return;
            }

            let (front, back) = self.as_mut_slices();
            if len > back.len() {
                // The 'back' slice remains unchanged.
                let end = front.len() - (len - back.len());
                let drop_front = front.get_unchecked_mut(..end) as *mut _;
                self.head = self.head.add(end);
                self.len = len;
                ptr::drop_in_place(drop_front);
            } else {
                let drop_front = front as *mut _;
                let end = back.len() - len;
                let drop_back = back.get_unchecked_mut(..end) as *mut _;
                self.head = self.to_wrapped_index(self.len - len);
                self.len = len;

                // Make sure the second half is dropped even when a destructor
                // in the first one panics.
                let _back_dropper = Dropper(&mut *drop_back);
                ptr::drop_in_place(drop_front);
            }
        }
    }

    /// Shortens the deque to the elements within `range`, dropping the rest.
    ///
    /// Returns [`RangeError`] if the range is invalid.
    pub fn truncate_to_range<R>(&mut self, range: R) -> Result<(), RangeError>
    where
        R: RangeBounds<usize>,
    {
        let Range { start, end } = checked_slice_range(range, self.len)?;

        if start == 0 && end == self.len {
            return Ok(());
        } else if start == end {
            self.clear();
            return Ok(());
        } else if start == 0 {
            self.truncate(end);
            return Ok(());
        } else if end == self.len {
            self.retain_back(self.len - start);
            return Ok(());
        }

        // Both the dropped prefix and the dropped suffix are non-empty. Plan up
        // to three physical slices to drop, then update head/len, then drop.
        let (front, back) = self.as_mut_slices();
        let flen = front.len();
        let blen = back.len();
        let fptr = front.as_mut_ptr();
        let bptr = back.as_mut_ptr();

        // SAFETY: all planned ranges are within the two initialized slices.
        unsafe {
            let (drop_a, drop_b, drop_c) = if end <= flen {
                let pre = ptr::slice_from_raw_parts_mut(fptr, start);
                let mid = ptr::slice_from_raw_parts_mut(fptr.add(end), flen - end);
                (pre, mid, Some(back as *mut [T]))
            } else if start >= flen {
                let mid = ptr::slice_from_raw_parts_mut(bptr, start - flen);
                let suf = ptr::slice_from_raw_parts_mut(bptr.add(end - flen), blen - (end - flen));
                (front as *mut [T], mid, Some(suf))
            } else {
                let pre = ptr::slice_from_raw_parts_mut(fptr, start);
                let suf = ptr::slice_from_raw_parts_mut(bptr.add(end - flen), blen - (end - flen));
                (pre, suf, None)
            };

            // Set these once only, then drop.
            self.head = self.to_wrapped_index(start);
            self.len = end - start;

            match drop_c {
                Some(c) => {
                    let _g_a = Dropper(&mut *drop_a);
                    let _g_b = Dropper(&mut *drop_b);
                    ptr::drop_in_place(c);
                }
                None => {
                    let _g_a = Dropper(&mut *drop_a);
                    ptr::drop_in_place(drop_b);
                }
            }
        }

        Ok(())
    }

    /// Returns a reference to the underlying allocator.
    #[inline]
    pub fn allocator(&self) -> Alloc {
        self.buf.allocator()
    }

    /// Returns a front-to-back iterator.
    pub fn iter(&self) -> Iter<'_, T> {
        let (a, b) = self.as_slices();
        Iter::new(a.iter(), b.iter())
    }

    /// Returns a front-to-back iterator that returns mutable references.
    pub fn iter_mut(&mut self) -> IterMut<'_, T> {
        let (a, b) = self.as_mut_slices();
        IterMut::new(a.iter_mut(), b.iter_mut())
    }

    /// Returns a pair of slices which contain, in order, the contents of the
    /// deque.
    #[inline]
    pub fn as_slices(&self) -> (&[T], &[T]) {
        let (a_range, b_range) = self.slice_ranges(0..self.len);
        // SAFETY: `slice_ranges` always returns valid ranges into the physical
        // buffer.
        unsafe { (&*self.buffer_range(a_range), &*self.buffer_range(b_range)) }
    }

    /// Returns a pair of mutable slices which contain, in order, the contents
    /// of the deque.
    #[inline]
    pub fn as_mut_slices(&mut self) -> (&mut [T], &mut [T]) {
        let (a_range, b_range) = self.slice_ranges(0..self.len);
        // SAFETY: `slice_ranges` always returns valid, disjoint ranges into the
        // physical buffer.
        unsafe {
            (
                &mut *self.buffer_range(a_range),
                &mut *self.buffer_range(b_range),
            )
        }
    }

    /// Returns the number of elements in the deque.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if the deque is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Given a range into the logical buffer of the deque, returns two ranges
    /// into the physical buffer that correspond to it.
    ///
    /// The caller must pass a range that has already been validated against
    /// `self.len()`. `range` must satisfy `start <= end`;
    /// `slice_ranges` does not panic.
    fn slice_ranges(&self, range: Range<usize>) -> (Range<usize>, Range<usize>) {
        let Range { start, end } = range;
        let len = end - start;

        if len == 0 {
            (0..0, 0..0)
        } else {
            let wrapped_start = self.to_wrapped_index(start);
            let head_len = self.capacity() - wrapped_start.as_index();

            if head_len >= len {
                (wrapped_start.as_index()..wrapped_start + len, 0..0)
            } else {
                let tail_len = len - head_len;
                (wrapped_start.as_index()..self.capacity(), 0..tail_len)
            }
        }
    }

    /// Creates an iterator that covers the specified range in the deque.
    ///
    /// Returns [`RangeError`] if the range is invalid for this deque.
    #[inline]
    pub fn range<R>(&self, range: R) -> Result<Iter<'_, T>, RangeError>
    where
        R: RangeBounds<usize>,
    {
        let range = checked_slice_range(range, self.len)?;
        let (a_range, b_range) = self.slice_ranges(range);
        // SAFETY: the ranges are valid ranges into the physical buffer.
        let a = unsafe { &*self.buffer_range(a_range) };
        let b = unsafe { &*self.buffer_range(b_range) };
        Ok(Iter::new(a.iter(), b.iter()))
    }

    /// Creates an iterator that covers the specified mutable range in the
    /// deque.
    ///
    /// Returns [`RangeError`] if the range is invalid for this deque.
    #[inline]
    pub fn range_mut<R>(&mut self, range: R) -> Result<IterMut<'_, T>, RangeError>
    where
        R: RangeBounds<usize>,
    {
        let range = checked_slice_range(range, self.len)?;
        let (a_range, b_range) = self.slice_ranges(range);
        // SAFETY: the ranges are valid, disjoint ranges into the physical
        // buffer.
        let a = unsafe { &mut *self.buffer_range(a_range) };
        let b = unsafe { &mut *self.buffer_range(b_range) };
        Ok(IterMut::new(a.iter_mut(), b.iter_mut()))
    }

    /// Removes the specified range from the deque in bulk, returning all
    /// removed elements as an iterator.
    ///
    /// Returns [`RangeError`] if the range is invalid for this deque.
    #[inline]
    pub fn drain<R>(&mut self, range: R) -> Result<Drain<'_, T>, RangeError>
    where
        R: RangeBounds<usize>,
    {
        // Memory safety: when the Drain is first created, the source deque is
        // shortened to make sure no uninitialized or moved-from elements are
        // accessible if the Drain's destructor never runs.
        let Range { start, end } = checked_slice_range(range, self.len)?;
        let drain_len = end - start;

        // SAFETY: `start..end` is a valid range within the deque.
        Ok(unsafe { Drain::new(self, start, drain_len) })
    }

    /// Creates a splicing iterator that replaces the specified range in the
    /// deque with the given `replace_with` iterator and yields the removed
    /// items.
    ///
    /// Capacity is reserved for the replacement iterator's lower size hint
    /// only (the upper bound is not a guarantee and is treated as untrusted).
    /// If the iterator yields more than promised and the deque cannot grow
    /// while the guard is dropped, the remaining replacement elements are
    /// dropped.
    ///
    /// Returns [`Error::Range`] if the range is invalid and
    /// [`Error::Reserve`] if the required capacity cannot be allocated.
    pub fn splice<R, I>(
        &mut self,
        range: R,
        replace_with: I,
    ) -> Result<Splice<'_, I::IntoIter>, Error>
    where
        R: RangeBounds<usize>,
        I: IntoIterator<Item = T>,
    {
        let Range { start, end } = checked_slice_range(range, self.len)?;
        let removed = end - start;

        let replace_with = replace_with.into_iter();
        let (lower, _upper) = replace_with.size_hint();
        // Reserve from the iterator's *lower* size-hint bound only: the upper
        // bound is not a guarantee and must be treated as untrusted, or a
        // lying hint would cause a spurious allocation failure. Elements
        // beyond the hint grow the deque fallibly in `Splice::drop`.
        // Current capacity already covers the elements about to be removed.
        self.reserve(lower.saturating_sub(removed))?;

        // SAFETY: `start..end` is a valid range within the deque.
        let drain = unsafe { Drain::new(self, start, removed) };
        Ok(Splice {
            drain,
            replace_with,
        })
    }

    /// Clears the deque, removing all values.
    #[inline]
    pub fn clear(&mut self) {
        self.truncate(0);
        // Not strictly necessary, but leaves things in a more consistent state.
        self.head = WrappedIndex::zero();
    }

    /// Returns `true` if the deque contains an element equal to the given
    /// value.
    pub fn contains(&self, x: &T) -> bool
    where
        T: PartialEq<T>,
    {
        let (a, b) = self.as_slices();
        a.contains(x) || b.contains(x)
    }

    /// Provides a reference to the front element, or `None` if the deque is
    /// empty.
    pub fn front(&self) -> Option<&T> {
        self.get(0)
    }

    /// Provides a mutable reference to the front element, or `None` if the
    /// deque is empty.
    pub fn front_mut(&mut self) -> Option<&mut T> {
        self.get_mut(0)
    }

    /// Provides a reference to the back element, or `None` if the deque is
    /// empty.
    pub fn back(&self) -> Option<&T> {
        self.get(self.len.wrapping_sub(1))
    }

    /// Provides a mutable reference to the back element, or `None` if the
    /// deque is empty.
    pub fn back_mut(&mut self) -> Option<&mut T> {
        self.get_mut(self.len.wrapping_sub(1))
    }

    /// Removes the first element and returns it, or `None` if the deque is
    /// empty.
    pub fn pop_front(&mut self) -> Option<T> {
        if self.is_empty() {
            None
        } else {
            let old_head = self.head;
            self.head = self.to_wrapped_index(1);
            self.len -= 1;
            // SAFETY: `old_head` refers to the initialized front element, which
            // is no longer part of the deque.
            unsafe { Some(self.buffer_read(old_head)) }
        }
    }

    /// Removes the last element from the deque and returns it, or `None` if it
    /// is empty.
    pub fn pop_back(&mut self) -> Option<T> {
        if self.is_empty() {
            None
        } else {
            self.len -= 1;
            // SAFETY: the element at `len` was initialized and is no longer
            // part of the deque.
            unsafe { Some(self.buffer_read(self.to_wrapped_index(self.len))) }
        }
    }

    /// Removes and returns the first element from the deque if the predicate
    /// returns `true`.
    pub fn pop_front_if(&mut self, predicate: impl FnOnce(&mut T) -> bool) -> Option<T> {
        let first = self.front_mut()?;
        if predicate(first) {
            self.pop_front()
        } else {
            None
        }
    }

    /// Removes and returns the last element from the deque if the predicate
    /// returns `true`.
    pub fn pop_back_if(&mut self, predicate: impl FnOnce(&mut T) -> bool) -> Option<T> {
        let last = self.back_mut()?;
        if predicate(last) {
            self.pop_back()
        } else {
            None
        }
    }

    /// Prepends an element to the deque.
    pub fn push_front(&mut self, value: T) -> Result<(), ReserveError> {
        let _ = self.push_front_mut(value)?;
        Ok(())
    }

    /// Prepends an element to the deque, returning a reference to it.
    pub fn push_front_mut(&mut self, value: T) -> Result<&mut T, ReserveError> {
        if self.is_full() {
            self.grow()?;
        }

        self.head = self.wrap_sub(self.head, 1);
        self.len += 1;
        // SAFETY: `self.head` is within range of the deque.
        unsafe { Ok(self.buffer_write(self.head, value)) }
    }

    /// Appends an element to the back of the deque.
    pub fn push_back(&mut self, value: T) -> Result<(), ReserveError> {
        let _ = self.push_back_mut(value)?;
        Ok(())
    }

    /// Appends an element to the back of the deque, returning a reference to
    /// it.
    pub fn push_back_mut(&mut self, value: T) -> Result<&mut T, ReserveError> {
        if self.is_full() {
            self.grow()?;
        }

        let len = self.len;
        self.len += 1;
        // SAFETY: `len` was the old length, and space was ensured above.
        unsafe { Ok(self.buffer_write(self.to_wrapped_index(len), value)) }
    }

    /// Prepends all contents of the iterator to the front of the deque. The
    /// order of the contents is preserved.
    pub fn prepend<I>(&mut self, other: I) -> Result<(), ReserveError>
    where
        I: IntoIterator<Item = T>,
        I::IntoIter: DoubleEndedIterator,
    {
        self.extend_front(other.into_iter().rev())
    }

    /// Prepends all contents of the iterator to the front of the deque, as if
    /// [`push_front`](Self::push_front) was called repeatedly.
    pub fn extend_front<I: IntoIterator<Item = T>>(&mut self, iter: I) -> Result<(), ReserveError> {
        let mut iter = iter.into_iter();

        // Moral equivalent of `for item in iter { self.push_front(item)?; }`.
        while let Some(element) = iter.next() {
            let (lower, _) = iter.size_hint();
            self.reserve(lower.saturating_add(1))?;

            // SAFETY: we just reserved space for at least one element.
            unsafe { self.push_front_unchecked(element) };

            // Inner loop to avoid repeatedly calling `reserve`.
            while self.len < self.capacity() {
                let Some(element) = iter.next() else {
                    return Ok(());
                };
                // SAFETY: the loop condition guarantees `self.len() < self.capacity()`.
                unsafe { self.push_front_unchecked(element) };
            }
        }
        Ok(())
    }

    #[inline]
    fn is_contiguous(&self) -> bool {
        // Do the calculation like this to avoid overflowing if
        // `len + head > usize::MAX`.
        self.head <= self.capacity() - self.len
    }

    /// Removes an element from anywhere in the deque and returns it, replacing
    /// it with the first element.
    ///
    /// This does not preserve ordering, but is *O*(1).
    pub fn swap_remove_front(&mut self, index: usize) -> Option<T> {
        let length = self.len;
        if index < length && index != 0 {
            self.swap_unchecked(index, 0);
        } else if index >= length {
            return None;
        }
        self.pop_front()
    }

    /// Removes an element from anywhere in the deque and returns it, replacing
    /// it with the last element.
    ///
    /// This does not preserve ordering, but is *O*(1).
    pub fn swap_remove_back(&mut self, index: usize) -> Option<T> {
        let length = self.len;
        if length > 0 && index < length - 1 {
            self.swap_unchecked(index, length - 1);
        } else if index >= length {
            return None;
        }
        self.pop_back()
    }

    /// Inserts an element at `index` within the deque, shifting all elements
    /// with indices greater than or equal to `index` towards the back.
    ///
    /// Returns [`Error::Index`] if `index` is strictly greater than the deque's
    /// length, or [`Error::Reserve`] if the deque must grow and allocation
    /// fails.
    pub fn insert(&mut self, index: usize, value: T) -> Result<(), Error> {
        let _ = self.insert_mut(index, value)?;
        Ok(())
    }

    /// Inserts an element at `index` within the deque, shifting all elements
    /// with indices greater than or equal to `index` towards the back, and
    /// returning a reference to it.
    ///
    /// Returns [`Error::Index`] if `index` is strictly greater than the deque's
    /// length, or [`Error::Reserve`] if the deque must grow and allocation
    /// fails.
    pub fn insert_mut(&mut self, index: usize, value: T) -> Result<&mut T, Error> {
        if index > self.len() {
            return Err(IndexError::OutOfBounds.into());
        }

        if self.is_full() {
            self.grow()?;
        }

        let k = self.len - index;
        if k < index {
            // `index + 1` can't overflow, because if index was usize::MAX, then
            // either the bounds check would've failed, or the deque would've
            // tried to grow past usize::MAX and returned an error.
            // SAFETY: see `remove()` for why this wrap_copy call is safe.
            unsafe {
                self.wrap_copy(
                    self.to_wrapped_index(index),
                    self.to_wrapped_index(index + 1),
                    k,
                );
                self.len += 1;
                Ok(self.buffer_write(self.to_wrapped_index(index), value))
            }
        } else {
            let old_head = self.head;
            self.head = self.wrap_sub(self.head, 1);
            // SAFETY: see `remove()` to see why the wrap_copy is safe.
            unsafe {
                self.wrap_copy(old_head, self.head, index);
                self.len += 1;
                Ok(self.buffer_write(self.to_wrapped_index(index), value))
            }
        }
    }

    /// Removes and returns the element at `index` from the deque. Whichever end
    /// is closer to the removal point will be moved to make room.
    ///
    /// Returns `None` if `index` is out of bounds.
    pub fn remove(&mut self, index: usize) -> Option<T> {
        if self.len <= index {
            return None;
        }

        let wrapped_idx = self.to_wrapped_index(index);

        // SAFETY: `wrapped_idx` is in bounds.
        let elem = unsafe { Some(self.buffer_read(wrapped_idx)) };

        let k = self.len - index - 1;
        // SAFETY: due to the if-condition, whichever wrap_copy gets called, its
        // length argument is at most `self.len / 2`, so there can't be more
        // than one overlapping area.
        if k < index {
            unsafe { self.wrap_copy(self.wrap_add(wrapped_idx, 1), wrapped_idx, k) };
            self.len -= 1;
        } else {
            let old_head = self.head;
            self.head = self.to_wrapped_index(1);
            unsafe { self.wrap_copy(old_head, self.head, index) };
            self.len -= 1;
        }

        elem
    }

    /// Splits the deque into two at the given index.
    ///
    /// Returns a newly allocated `VecDeque`. `self` contains elements
    /// `[0, at)`, and the returned deque contains elements `[at, len)`.
    ///
    /// Returns [`Error::Index`] if `at > len`, or [`Error::Reserve`] if the
    /// allocation for the new deque fails.
    #[inline]
    pub fn split_off(&mut self, at: usize) -> Result<Self, Error> {
        let len = self.len;
        if at > len {
            return Err(IndexError::OutOfBounds.into());
        }

        let other_len = len - at;
        let mut other = VecDeque::with_capacity_in(other_len, self.allocator())?;

        let (first_half, second_half) = self.as_slices();
        let first_len = first_half.len();
        let second_len = second_half.len();

        // SAFETY: `other` has room for `other_len` elements, and the source
        // ranges are initialized.
        unsafe {
            if at < first_len {
                // `at` lies in the first half.
                let amount_in_first = first_len - at;

                ptr::copy_nonoverlapping(first_half.as_ptr().add(at), other.ptr(), amount_in_first);

                // just take all of the second half.
                ptr::copy_nonoverlapping(
                    second_half.as_ptr(),
                    other.ptr().add(amount_in_first),
                    second_len,
                );
            } else {
                // `at` lies in the second half, need to factor in the elements
                // we skipped in the first half.
                let offset = at - first_len;
                let amount_in_second = second_len - offset;
                ptr::copy_nonoverlapping(
                    second_half.as_ptr().add(offset),
                    other.ptr(),
                    amount_in_second,
                );
            }
        }

        // Cleanup where the ends of the buffers are.
        self.len = at;
        other.len = other_len;

        Ok(other)
    }

    /// Moves all the elements of `other` into `self`, leaving `other` empty.
    ///
    /// Returns [`ReserveError::CapacityOverflow`] if the new number of elements
    /// would overflow a `usize`, or another [`ReserveError`] if allocation
    /// fails.
    #[inline]
    pub fn append(&mut self, other: &mut Self) -> Result<(), ReserveError> {
        if is_zst::<T>() {
            self.len = self
                .len
                .checked_add(other.len)
                .ok_or(ReserveError::CapacityOverflow)?;
            other.len = 0;
            other.head = WrappedIndex::zero();
            return Ok(());
        }

        self.reserve(other.len)?;
        // SAFETY: enough capacity was reserved, and the ranges are
        // non-overlapping because the two deques are distinct.
        unsafe {
            let (left, right) = other.as_slices();
            self.copy_slice(self.to_wrapped_index(self.len), left);
            self.copy_slice(self.to_wrapped_index(self.len + left.len()), right);
        }
        // SAFETY: update lengths after copying to avoid leaving doppelgangers
        // in case of panics.
        self.len += other.len;
        // Now that we own its values, forget everything in `other`.
        other.len = 0;
        other.head = WrappedIndex::zero();
        Ok(())
    }

    /// Retains only the elements specified by the predicate.
    pub fn retain<F>(&mut self, mut f: F)
    where
        F: FnMut(&T) -> bool,
    {
        self.retain_mut(|elem| f(elem));
    }

    /// Retains only the elements specified by the predicate, passing a mutable
    /// reference.
    pub fn retain_mut<F>(&mut self, mut f: F)
    where
        F: FnMut(&mut T) -> bool,
    {
        let len = self.len;
        let mut idx = 0;
        let mut cur = 0;

        // Stage 1: All values are retained.
        while cur < len {
            // SAFETY: `cur < len`.
            let keep = f(unsafe { self.get_unchecked_mut(cur) });
            if !keep {
                cur += 1;
                break;
            }
            cur += 1;
            idx += 1;
        }
        // Stage 2: Swap retained value into current idx.
        while cur < len {
            // SAFETY: `cur < len`.
            let keep = f(unsafe { self.get_unchecked_mut(cur) });
            if !keep {
                cur += 1;
                continue;
            }

            // SAFETY: `idx < cur < len`.
            self.swap_unchecked(idx, cur);
            cur += 1;
            idx += 1;
        }
        // Stage 3: Truncate all values after idx.
        if cur != idx {
            self.truncate(idx);
        }
    }

    // Double the buffer size. This method is inline(never), so we expect it to
    // only be called in cold paths.
    #[inline(never)]
    fn grow(&mut self) -> Result<(), ReserveError> {
        // Extend or possibly remove this assertion when valid use-cases for
        // growing the buffer without it being full emerge.
        debug_assert!(self.is_full());
        let old_cap = self.capacity();
        self.buf.reserve(self.len, 1)?;
        // SAFETY: the buffer just grew, and `old_cap` is the capacity before
        // the growth.
        unsafe {
            self.handle_capacity_increase(old_cap);
        }
        debug_assert!(!self.is_full());
        Ok(())
    }

    /// Modifies the deque in-place so that `len()` is equal to `new_len`,
    /// either by removing excess elements from the back or by appending
    /// elements generated by calling `generator` to the back.
    pub fn resize_with(
        &mut self,
        new_len: usize,
        generator: impl FnMut() -> T,
    ) -> Result<(), ReserveError> {
        let len = self.len;

        if new_len > len {
            self.extend(repeat_with(generator).take(new_len - len))
        } else {
            self.truncate(new_len);
            Ok(())
        }
    }

    /// Rearranges the internal storage of this deque so it is one contiguous
    /// slice, which is then returned.
    ///
    /// This method does not allocate and does not change the order of the
    /// inserted elements.
    pub fn make_contiguous(&mut self) -> &mut [T] {
        if is_zst::<T>() {
            self.head = WrappedIndex::zero();
        }

        if self.is_contiguous() {
            // SAFETY: the used part of the buffer is contiguous and
            // initialized.
            unsafe {
                return slice::from_raw_parts_mut(self.ptr().add(self.head.as_index()), self.len);
            }
        }

        let &mut Self { head, len, .. } = self;
        let ptr = self.ptr();
        let cap = self.capacity();

        let free = cap - len;
        let head_len = cap - head.as_index();

        // tail <= head < capacity.
        // head cannot be <= capacity, because we know that VecDeque is
        // non-empty, since it is not contiguous at this point.
        let tail = WrappedIndex::from_arbitrary_number(len - head_len);
        let tail_len = tail.as_index();

        if free >= head_len {
            // There is enough free space to copy the head in one go.
            //
            // from: DEFGH....ABC
            // to:   ABCDEFGH....
            // SAFETY: all ranges are in bounds.
            unsafe {
                self.copy(
                    WrappedIndex::zero(),
                    WrappedIndex::from_arbitrary_number(head_len),
                    tail_len,
                );
                self.copy_nonoverlapping(head, WrappedIndex::zero(), head_len);
            }

            self.head = WrappedIndex::zero();
        } else if free >= tail_len {
            // There is enough free space to copy the tail in one go.
            //
            // from: FGH....ABCDE
            // to:   ...ABCDEFGH.
            // SAFETY: all ranges are in bounds.
            unsafe {
                self.copy(head, tail, head_len);
                self.copy_nonoverlapping(WrappedIndex::zero(), tail.add(head_len), tail_len);
            }

            self.head = tail;
        } else {
            // `free` is smaller than both `head_len` and `tail_len`. Move the
            // slices next to each other and use `slice::rotate`.
            //
            // initially:   HIJK..ABCDEFG
            // step 1:      ..HIJKABCDEFG
            // step 2:      ..ABCDEFGHIJK
            if head_len > tail_len {
                // tail is shorter, so:
                //  1. copy tail forwards
                //  2. rotate used part of the buffer
                //  3. update head to point to the new beginning
                // SAFETY: the copied ranges are in bounds.
                unsafe {
                    if free != 0 {
                        self.copy(
                            WrappedIndex::zero(),
                            WrappedIndex::from_arbitrary_number(free),
                            tail_len,
                        );
                    }

                    let slice = &mut *self.buffer_range(free..self.capacity());
                    slice.rotate_left(tail_len);

                    self.head = WrappedIndex::from_arbitrary_number(free);
                }
            } else {
                // head is shorter, so:
                //  1. copy head backwards
                //  2. rotate used part of the buffer
                //  3. update head to the new beginning
                // SAFETY: the copied ranges are in bounds.
                unsafe {
                    if free != 0 {
                        self.copy(
                            self.head,
                            WrappedIndex::from_arbitrary_number(tail_len),
                            head_len,
                        );
                    }

                    let slice = &mut *self.buffer_range(0..self.len);
                    slice.rotate_right(head_len);

                    self.head = WrappedIndex::zero();
                }
            }
        }

        // SAFETY: the used part of the buffer is now contiguous and
        // initialized.
        unsafe { slice::from_raw_parts_mut(ptr.add(self.head.as_index()), self.len) }
    }

    /// Rotates the double-ended queue `n` places to the left.
    ///
    /// Returns [`IndexError::OutOfBounds`] if `n` is greater than `len()`. Note
    /// that `n == len()` does *not* fail and is a no-op rotation.
    pub fn rotate_left(&mut self, n: usize) -> Result<(), IndexError> {
        if n > self.len() {
            return Err(IndexError::OutOfBounds);
        }
        let k = self.len - n;
        if n <= k {
            // SAFETY: `n <= len / 2`.
            unsafe { self.rotate_left_inner(n) }
        } else {
            // SAFETY: `k <= len / 2`.
            unsafe { self.rotate_right_inner(k) }
        }
        Ok(())
    }

    /// Rotates the double-ended queue `n` places to the right.
    ///
    /// Returns [`IndexError::OutOfBounds`] if `n` is greater than `len()`. Note
    /// that `n == len()` does *not* fail and is a no-op rotation.
    pub fn rotate_right(&mut self, n: usize) -> Result<(), IndexError> {
        if n > self.len() {
            return Err(IndexError::OutOfBounds);
        }
        let k = self.len - n;
        if n <= k {
            // SAFETY: `n <= len / 2`.
            unsafe { self.rotate_right_inner(n) }
        } else {
            // SAFETY: `k <= len / 2`.
            unsafe { self.rotate_left_inner(k) }
        }
        Ok(())
    }

    // SAFETY: the following two methods require that the rotation amount be
    // less than half the length of the deque.
    //
    // `wrap_copy` requires that `min(x, capacity() - x) + copy_len <=
    // capacity()`, but then `min` is never more than half the capacity,
    // regardless of x, so it's sound to call here because we're calling with
    // something less than half the length, which is never above half the
    // capacity.

    unsafe fn rotate_left_inner(&mut self, mid: usize) {
        debug_assert!(mid * 2 <= self.len());
        // SAFETY: `mid <= len / 2`.
        unsafe {
            self.wrap_copy(self.head, self.to_wrapped_index(self.len), mid);
        }
        self.head = self.to_wrapped_index(mid);
    }

    unsafe fn rotate_right_inner(&mut self, k: usize) {
        debug_assert!(k * 2 <= self.len());
        self.head = self.wrap_sub(self.head, k);
        // SAFETY: `k <= len / 2`.
        unsafe {
            self.wrap_copy(self.to_wrapped_index(self.len), self.head, k);
        }
    }

    /// Binary searches this `VecDeque` for a given element.
    pub fn binary_search(&self, x: &T) -> Result<usize, usize>
    where
        T: Ord,
    {
        self.binary_search_by(|e| e.cmp(x))
    }

    /// Binary searches this `VecDeque` with a comparator function.
    pub fn binary_search_by<'a, F>(&'a self, mut f: F) -> Result<usize, usize>
    where
        F: FnMut(&'a T) -> Ordering,
    {
        let (front, back) = self.as_slices();
        let cmp_back = back.first().map(&mut f);

        if let Some(Ordering::Equal) = cmp_back {
            Ok(front.len())
        } else if let Some(Ordering::Less) = cmp_back {
            back.binary_search_by(f)
                .map(|idx| idx + front.len())
                .map_err(|idx| idx + front.len())
        } else {
            front.binary_search_by(f)
        }
    }

    /// Binary searches this `VecDeque` with a key extraction function.
    pub fn binary_search_by_key<'a, B, F>(&'a self, b: &B, mut f: F) -> Result<usize, usize>
    where
        F: FnMut(&'a T) -> B,
        B: Ord,
    {
        self.binary_search_by(|k| f(k).cmp(b))
    }

    /// Returns the index of the partition point according to the given
    /// predicate.
    pub fn partition_point<P>(&self, mut pred: P) -> usize
    where
        P: FnMut(&T) -> bool,
    {
        let (front, back) = self.as_slices();

        if let Some(true) = back.first().map(&mut pred) {
            back.partition_point(pred) + front.len()
        } else {
            front.partition_point(pred)
        }
    }

    ////////////////////////////////////////////////////////////////////////
    // Fallible trait replacements / conversions
    ////////////////////////////////////////////////////////////////////////

    /// Clones the deque, allocating with `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError>
    where
        T: Clone,
    {
        let mut deq = Self::with_capacity_in(self.len(), alloc)?;
        deq.extend(self.iter().cloned())?;
        Ok(deq)
    }

    /// Overwrites the contents of `self` with a clone of the contents of
    /// `source`.
    pub fn clone_from_in(&mut self, source: &Self, alloc: Alloc) -> Result<(), ReserveError>
    where
        T: Clone,
    {
        self.clear();
        if self.buf.raw_capacity() == 0 {
            // Adopt the requested allocator while the buffer is empty.
            self.buf = RawVec::new_in(alloc);
        }
        self.extend(source.iter().cloned())
    }

    /// Builds a deque by consuming an iterator, allocating with `alloc`.
    pub fn from_iter_in<I>(iter: I, alloc: Alloc) -> Result<Self, ReserveError>
    where
        I: IntoIterator<Item = T>,
    {
        let mut out = Self::new_in(alloc);
        out.extend(iter)?;
        Ok(out)
    }

    /// Builds a deque from an array, allocating with `alloc`.
    pub fn from_array_in<const N: usize>(
        array: [T; N],
        alloc: Alloc,
    ) -> Result<Self, ReserveError> {
        let mut deq = VecDeque::with_capacity_in(N, alloc)?;
        let arr = ManuallyDrop::new(array);
        if !is_zst::<T>() {
            // SAFETY: `deq` has enough capacity, and ownership is transferred
            // without running the array's destructor.
            unsafe {
                ptr::copy_nonoverlapping(arr.as_ptr(), deq.ptr(), N);
            }
        }
        deq.head = WrappedIndex::zero();
        deq.len = N;
        Ok(deq)
    }

    /// Converts a `Vec<T>` into a `VecDeque<T>` in *O*(1) time, reusing the
    /// vector's allocation.
    pub fn from_vec_in(other: crate::Vec<T>) -> Self {
        let (ptr, len, cap, alloc) = other.into_raw_parts_in();
        VecDeque {
            head: WrappedIndex::zero(),
            len,
            buf: unsafe { RawVec::from_raw_parts_in(ptr, cap, alloc) },
        }
    }

    /// Converts the deque into a `Vec<T>`.
    ///
    /// This never re-allocates, but does need *O*(*n*) data movement if the
    /// circular buffer doesn't happen to be at the beginning of the allocation.
    pub fn into_vec(self) -> crate::Vec<T> {
        let mut other = self;
        other.make_contiguous();

        // SAFETY: `other` is not used after this point; its allocation and
        // elements are transferred to the returned vector.
        unsafe {
            let other = ManuallyDrop::new(other);
            let buf = other.buf.ptr();
            let len = other.len();
            let cap = other.buf.raw_capacity();
            let alloc = other.buf.allocator();

            if !other.head.is_zero() {
                ptr::copy(buf.add(other.head.as_index()), buf, len);
            }
            crate::Vec::from_raw_parts_in(buf, len, cap, alloc)
        }
    }

    /// Replaces the deque's contents with a copy of `src` values.
    ///
    /// Returns [`Error::Range`] if `src` is invalid and [`Error::Reserve`] if
    /// the required capacity cannot be allocated.
    pub fn extend_from_within<R>(&mut self, src: R) -> Result<(), Error>
    where
        R: RangeBounds<usize>,
        T: Clone,
    {
        let range = checked_slice_range(src, self.len())?;
        self.reserve(range.len())?;

        // SAFETY:
        // - the given range is valid for indexing self,
        // - at least `range.len()` additional slots are available.
        unsafe {
            self.spec_extend_from_within(range);
        }
        Ok(())
    }

    /// Clones the elements at the range `src` and prepends them to the front.
    ///
    /// Returns [`Error::Range`] if `src` is invalid and [`Error::Reserve`] if
    /// the required capacity cannot be allocated.
    pub fn prepend_from_within<R>(&mut self, src: R) -> Result<(), Error>
    where
        R: RangeBounds<usize>,
        T: Clone,
    {
        let range = checked_slice_range(src, self.len())?;
        self.reserve(range.len())?;

        // SAFETY:
        // - the given range is valid for indexing self,
        // - at least `range.len()` additional slots are available.
        unsafe {
            self.spec_prepend_from_within(range);
        }
        Ok(())
    }

    /// # Safety
    ///
    /// `src.start <= src.end <= self.len()`, and the buffer has enough spare
    /// capacity for `src.len()` more elements.
    unsafe fn spec_extend_from_within(&mut self, src: Range<usize>)
    where
        T: Clone,
    {
        let dst = self.len();
        let count = src.end - src.start;
        let src = src.start;

        // SAFETY:
        // - ranges do not overlap: src entirely spans initialized values, dst
        //   entirely spans uninitialized values,
        // - ranges are in bounds: guaranteed by the caller.
        unsafe {
            let ranges = self.nonoverlapping_ranges(src, dst, count, self.head);

            // `len` is updated after every clone to prevent leaking and leave
            // the deque in the right state when a clone implementation panics.
            let mut remaining = count;
            for (src, dst, count) in ranges {
                let count = count.min(remaining);
                remaining -= count;
                for offset in 0..count {
                    dst.add(offset).write((*src.add(offset)).clone());
                    self.len += 1;
                }
            }
        }
    }

    /// # Safety
    ///
    /// `src.start <= src.end <= self.len()`, and the buffer has enough spare
    /// capacity for `src.len()` more elements.
    unsafe fn spec_prepend_from_within(&mut self, src: Range<usize>)
    where
        T: Clone,
    {
        let dst = 0;
        let count = src.end - src.start;
        let src = src.start + count;

        let new_head = self.wrap_sub(self.head, count);
        let cap = self.capacity();

        // SAFETY:
        // - ranges do not overlap: src entirely spans initialized values, dst
        //   entirely spans uninitialized values,
        // - ranges are in bounds: guaranteed by the caller.
        unsafe {
            let ranges = self.nonoverlapping_ranges(src, dst, count, new_head);

            // Cloning is done in reverse because we prepend to the front of the
            // deque; we can't get holes in the *logical* buffer. `head` and
            // `len` are updated after every clone to prevent leaking and leave
            // the deque in the right state when a clone implementation panics.
            let mut remaining = count;

            // Clone the first range.
            let (src, dst, count) = ranges[1];
            let count = count.min(remaining);
            remaining -= count;
            for offset in (0..count).rev() {
                dst.add(offset).write((*src.add(offset)).clone());
                self.head = self.head.sub(1);
                self.len += 1;
            }

            // Clone the second range.
            let (src, dst, count) = ranges[0];
            let count = count.min(remaining);
            let mut iter = (0..count).rev();
            if let Some(offset) = iter.next() {
                dst.add(offset).write((*src.add(offset)).clone());
                // After the first clone of the second range, wrap `head` around.
                if self.head.is_zero() {
                    // SAFETY: the wrapped index may be temporarily equal to the
                    // capacity even if it is not zero, because we subtract it one
                    // line below.
                    self.head = WrappedIndex::from_arbitrary_number(cap);
                }
                self.head = self.head.sub(1);
                self.len += 1;

                for offset in iter {
                    dst.add(offset).write((*src.add(offset)).clone());
                    self.head = self.head.sub(1);
                    self.len += 1;
                }
            }
        }
    }

    /// Extends the deque with the contents of an iterator.
    pub fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) -> Result<(), ReserveError> {
        let mut iter = iter.into_iter();

        // Moral equivalent of `for item in iter { self.push_back(item)?; }`.
        while let Some(element) = iter.next() {
            let (lower, _) = iter.size_hint();
            self.reserve(lower.saturating_add(1))?;

            // SAFETY: we just reserved space for at least one element.
            unsafe { self.push_unchecked(element) };

            // Inner loop to avoid repeatedly calling `reserve`.
            while self.len < self.capacity() {
                let Some(element) = iter.next() else {
                    return Ok(());
                };
                // SAFETY: the loop condition guarantees `self.len() < self.capacity()`.
                unsafe { self.push_unchecked(element) };
            }
        }
        Ok(())
    }

    /// Modifies the deque in-place so that `len()` is equal to `new_len`,
    /// either by removing excess elements or by appending clones of `value`.
    pub fn resize(&mut self, new_len: usize, value: T) -> Result<(), ReserveError>
    where
        T: Clone,
    {
        if new_len > self.len() {
            let extra = new_len - self.len();
            self.extend(repeat_n(value, extra))
        } else {
            self.truncate(new_len);
            Ok(())
        }
    }

    ////////////////////////////////////////////////////////////////////////
    // Test-only helpers
    ////////////////////////////////////////////////////////////////////////

    /// Overrides the head index of an empty deque. Used by the ported
    /// standard-library tests to exercise every physical layout.
    ///
    /// Returns [`IndexError::OutOfBounds`] if the deque is not empty or if
    /// `head > capacity`.
    #[doc(hidden)]
    pub fn __set_head_for_test(&mut self, head: usize) -> Result<(), IndexError> {
        if !self.is_empty() || head > self.capacity() {
            return Err(IndexError::OutOfBounds);
        }
        self.head = WrappedIndex::from_arbitrary_number(head);
        Ok(())
    }

    /// Returns the physical head index. Used by the ported standard-library
    /// tests.
    #[doc(hidden)]
    pub fn __head_for_test(&self) -> usize {
        self.head.as_index()
    }

    /// Returns the raw stored capacity (zero for ZSTs). Used by the ported
    /// standard-library tests.
    #[doc(hidden)]
    pub fn __raw_capacity_for_test(&self) -> usize {
        self.buf.raw_capacity()
    }
}

// `Default` is intentionally not implemented: constructors require an explicit
// allocator.

////////////////////////////////////////////////////////////////////////////
// Formatting / comparison / hashing / indexing
////////////////////////////////////////////////////////////////////////////

impl<T: PartialEq> PartialEq for VecDeque<T> {
    fn eq(&self, other: &Self) -> bool {
        if self.len != other.len() {
            return false;
        }
        let (sa, sb) = self.as_slices();
        let (oa, ob) = other.as_slices();
        if sa.len() == oa.len() {
            sa == oa && sb == ob
        } else if sa.len() < oa.len() {
            // Always divisible in three sections, for example:
            // self:  [a b c|d e f]
            // other: [0 1 2 3|4 5]
            // front = 3, mid = 1,
            // [a b c] == [0 1 2] && [d] == [3] && [e f] == [4 5]
            let front = sa.len();
            let mid = oa.len() - front;

            let (oa_front, oa_mid) = oa.split_at(front);
            let (sb_mid, sb_back) = sb.split_at(mid);
            debug_assert_eq!(sa.len(), oa_front.len());
            debug_assert_eq!(sb_mid.len(), oa_mid.len());
            debug_assert_eq!(sb_back.len(), ob.len());
            sa == oa_front && sb_mid == oa_mid && sb_back == ob
        } else {
            let front = oa.len();
            let mid = sa.len() - front;

            let (sa_front, sa_mid) = sa.split_at(front);
            let (ob_mid, ob_back) = ob.split_at(mid);
            debug_assert_eq!(sa_front.len(), oa.len());
            debug_assert_eq!(sa_mid.len(), ob_mid.len());
            debug_assert_eq!(sb.len(), ob_back.len());
            sa_front == oa && sa_mid == ob_mid && sb == ob_back
        }
    }
}

impl<T: Eq> Eq for VecDeque<T> {}

macro_rules! impl_partial_eq_slice {
    ([$($vars:tt)*] $rhs:ty, $($constraints:tt)*) => {
        impl<T, U, $($vars)*> PartialEq<$rhs> for VecDeque<T>
        where
            T: PartialEq<U>,
            $($constraints)*
        {
            fn eq(&self, other: &$rhs) -> bool {
                if self.len() != other.len() {
                    return false;
                }
                let (sa, sb) = self.as_slices();
                let (oa, ob) = other[..].split_at(sa.len());
                sa == oa && sb == ob
            }
        }
    };
}

impl_partial_eq_slice! { [] [U], }
impl_partial_eq_slice! { [] &[U], }
impl_partial_eq_slice! { [] &mut [U], }
impl_partial_eq_slice! { [const N: usize] [U; N], }
impl_partial_eq_slice! { [const N: usize] &[U; N], }
impl_partial_eq_slice! { [const N: usize] &mut [U; N], }

fn slice_eq_vecdeque<T, U>(lhs: &[T], rhs: &VecDeque<U>) -> bool
where
    T: PartialEq<U>,
{
    if lhs.len() != rhs.len() {
        return false;
    }
    let (ra, rb) = rhs.as_slices();
    let (la, lb) = lhs.split_at(ra.len());
    la == ra && lb == rb
}

impl<T, U> PartialEq<VecDeque<U>> for [T]
where
    T: PartialEq<U>,
{
    fn eq(&self, other: &VecDeque<U>) -> bool {
        slice_eq_vecdeque(self, other)
    }
}

impl<T, U> PartialEq<VecDeque<U>> for &[T]
where
    T: PartialEq<U>,
{
    fn eq(&self, other: &VecDeque<U>) -> bool {
        slice_eq_vecdeque(self, other)
    }
}

impl<T, U> PartialEq<VecDeque<U>> for &mut [T]
where
    T: PartialEq<U>,
{
    fn eq(&self, other: &VecDeque<U>) -> bool {
        slice_eq_vecdeque(self, other)
    }
}

impl<T, U, const N: usize> PartialEq<VecDeque<U>> for [T; N]
where
    T: PartialEq<U>,
{
    fn eq(&self, other: &VecDeque<U>) -> bool {
        slice_eq_vecdeque(&self[..], other)
    }
}

impl<T, U, const N: usize> PartialEq<VecDeque<U>> for &[T; N]
where
    T: PartialEq<U>,
{
    fn eq(&self, other: &VecDeque<U>) -> bool {
        slice_eq_vecdeque(&self[..], other)
    }
}

impl<T, U, const N: usize> PartialEq<VecDeque<U>> for &mut [T; N]
where
    T: PartialEq<U>,
{
    fn eq(&self, other: &VecDeque<U>) -> bool {
        slice_eq_vecdeque(&self[..], other)
    }
}

impl<T: PartialOrd> PartialOrd for VecDeque<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.iter().partial_cmp(other.iter())
    }
}

impl<T: Ord> Ord for VecDeque<T> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.iter().cmp(other.iter())
    }
}

impl<T: Hash> Hash for VecDeque<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // `Hash::hash_slice` cannot be used on `as_slices()` because the split
        // point varies between otherwise identical deques.
        self.len.hash(state);
        self.iter().for_each(|elem| elem.hash(state));
    }
}

impl<T: fmt::Debug> fmt::Debug for VecDeque<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

////////////////////////////////////////////////////////////////////////////
// IntoIterator
////////////////////////////////////////////////////////////////////////////

impl<T> IntoIterator for VecDeque<T> {
    type Item = T;
    type IntoIter = IntoIter<T>;

    fn into_iter(self) -> IntoIter<T> {
        IntoIter::new(self)
    }
}

impl<'a, T> IntoIterator for &'a VecDeque<T> {
    type Item = &'a T;
    type IntoIter = Iter<'a, T>;

    fn into_iter(self) -> Iter<'a, T> {
        self.iter()
    }
}

impl<'a, T> IntoIterator for &'a mut VecDeque<T> {
    type Item = &'a mut T;
    type IntoIter = IterMut<'a, T>;

    fn into_iter(self) -> IterMut<'a, T> {
        self.iter_mut()
    }
}

////////////////////////////////////////////////////////////////////////////
// Wrapped index
////////////////////////////////////////////////////////////////////////////

// The code is separated into a module to make it harder to construct a
// `WrappedIndex` without going through wrapping.
mod index {
    use core::cmp::Ordering;

    /// Returns the index in the underlying buffer for a given logical element
    /// index.
    #[inline]
    pub(super) fn wrap_index(logical_index: usize, capacity: usize) -> WrappedIndex {
        debug_assert!(
            (logical_index == 0 && capacity == 0)
                || logical_index < capacity
                || (logical_index - capacity) < capacity
        );
        if logical_index >= capacity {
            WrappedIndex(logical_index - capacity)
        } else {
            WrappedIndex(logical_index)
        }
    }

    /// Represents an index that can be safely used to index the `VecDeque`
    /// buffer.
    ///
    /// The invariant of this index is that it is always `< VecDeque>` capacity,
    /// unless the `VecDeque` is empty (in that case the index can be 0 when the
    /// capacity is 0).
    #[derive(Copy, Clone, Debug, PartialOrd, Ord, PartialEq, Eq)]
    #[repr(transparent)]
    pub(super) struct WrappedIndex(usize);

    impl WrappedIndex {
        /// The newly constructed index has to be in-bounds for the `VecDeque`
        /// that uses the index.
        #[inline(always)]
        pub(super) fn from_arbitrary_number(index: usize) -> Self {
            Self(index)
        }

        /// # Safety
        ///
        /// The newly constructed index must still be in-bounds for the
        /// `VecDeque`.
        #[inline(always)]
        pub(super) unsafe fn add(self, offset: usize) -> Self {
            Self(self.0 + offset)
        }

        /// # Safety
        ///
        /// The newly constructed index must still be in-bounds for the
        /// `VecDeque`.
        #[inline(always)]
        pub(super) unsafe fn sub(self, offset: usize) -> Self {
            debug_assert!(self.0 >= offset);
            Self(self.0 - offset)
        }

        #[inline(always)]
        pub(super) const fn zero() -> Self {
            Self(0)
        }

        #[inline(always)]
        pub(super) fn abs_diff(self, other: Self) -> usize {
            self.0.abs_diff(other.0)
        }

        #[inline(always)]
        pub(super) fn as_index(self) -> usize {
            self.0
        }

        #[inline(always)]
        pub(super) fn is_zero(self) -> bool {
            self.0 == 0
        }
    }

    impl core::ops::Add<usize> for WrappedIndex {
        // The output might not be wrapped anymore.
        type Output = usize;

        #[inline(always)]
        fn add(self, rhs: usize) -> Self::Output {
            self.0 + rhs
        }
    }

    impl core::fmt::Display for WrappedIndex {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            self.0.fmt(f)
        }
    }

    impl PartialEq<usize> for WrappedIndex {
        #[inline(always)]
        fn eq(&self, other: &usize) -> bool {
            self.0.eq(other)
        }
    }

    impl PartialOrd<usize> for WrappedIndex {
        #[inline(always)]
        fn partial_cmp(&self, other: &usize) -> Option<Ordering> {
            self.0.partial_cmp(other)
        }
    }
}
