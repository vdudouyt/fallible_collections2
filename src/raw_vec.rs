//! A low-level growable buffer, ported from `alloc::raw_vec` in Rust 1.99.0.
//!
//! The std implementation is generic over `A: Allocator` and works with
//! `Layout`s. This port uses the size-only [`Alloc`] API instead, and adds an
//! over-alignment path for types whose alignment exceeds C `malloc`'s
//! guaranteed alignment (`max_align_t`).
//!
//! # Panic-freedom
//!
//! Every fallible condition (capacity overflow, allocation failure) is reported
//! through [`ReserveError`]. The `debug_assert!`s in this module encode
//! preconditions that are either guaranteed by construction (such as
//! `new_cap > self.cap` in `grow_to`) or by the `# Safety` contract of a
//! private/`unsafe` helper; they cannot be reached from the crate's safe API,
//! and they compile away in release builds.

use core::cmp;
use core::ffi::c_void;
use core::fmt;
use core::mem::{align_of, size_of};
use core::ptr::{self, NonNull};

use crate::alloc::Alloc;

#[cfg(test)]
mod tests;

/// Error returned by every fallible allocation/reallocation operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReserveError {
    /// The requested capacity would overflow `isize::MAX` bytes.
    CapacityOverflow,
    /// The allocator returned a null pointer.
    AllocationFailed,
}

impl fmt::Display for ReserveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReserveError::CapacityOverflow => f.write_str("capacity overflow"),
            ReserveError::AllocationFailed => f.write_str("memory allocation failed"),
        }
    }
}

impl core::error::Error for ReserveError {}

impl ReserveError {
    /// Returns the kind of error. Provided for ported tests that used
    /// `TryReserveError::kind`.
    #[inline]
    pub const fn kind(&self) -> Self {
        *self
    }
}

/// Alignment guaranteed by C `malloc`/`realloc`.
const MALLOC_ALIGN: usize = align_of::<libc::max_align_t>();

/// Allocates `size` bytes aligned to `align` using the C-style [`Alloc`].
///
/// This is the building block used by containers (such as the B-tree nodes)
/// that do not own a [`RawVec`]. For alignments above C `malloc`'s guaranteed
/// alignment the allocation is over-allocated and a header stores the base
/// pointer, so that [`dealloc_bytes`] can free it knowing only the alignment.
pub(crate) fn alloc_bytes(
    alloc: Alloc,
    size: usize,
    align: usize,
) -> Result<NonNull<u8>, ReserveError> {
    debug_assert!(size > 0);
    debug_assert!(align.is_power_of_two());

    if align <= MALLOC_ALIGN {
        if size > isize::MAX as usize {
            return Err(ReserveError::CapacityOverflow);
        }
        // SAFETY: `size` is non-zero.
        let raw = unsafe { alloc.alloc(size) };
        if raw.is_null() {
            return Err(ReserveError::AllocationFailed);
        }
        // SAFETY: non-null and `malloc` provides `MALLOC_ALIGN` alignment.
        return Ok(unsafe { NonNull::new_unchecked(raw.cast::<u8>()) });
    }

    let total = size
        .checked_add(align)
        .and_then(|n| n.checked_add(HEADER))
        .ok_or(ReserveError::CapacityOverflow)?;
    if total > isize::MAX as usize {
        return Err(ReserveError::CapacityOverflow);
    }

    // SAFETY: `total` is non-zero.
    let base = unsafe { alloc.alloc(total) };
    if base.is_null() {
        return Err(ReserveError::AllocationFailed);
    }
    let base_ptr = base.cast::<u8>();
    let base_addr = base_ptr as usize;
    let start = match base_addr
        .checked_add(HEADER)
        .and_then(|n| n.checked_add(align - 1))
    {
        Some(start) => start,
        None => {
            // SAFETY: `base` is a live allocation.
            unsafe { alloc.dealloc(base) };
            return Err(ReserveError::CapacityOverflow);
        }
    };
    let data_addr = start & !(align - 1);
    // Align by pointer arithmetic so the resulting pointer keeps the
    // provenance of `base`.
    let padding = data_addr - base_addr;
    // SAFETY: `padding` is within the `HEADER + align - 1` slack included in
    // `total`.
    let data = unsafe { base_ptr.add(padding) };

    // SAFETY: `data - HEADER >= base`, and the write is unaligned-safe.
    unsafe {
        let header = data.cast::<*mut c_void>().sub(1);
        ptr::write_unaligned(header, base);
    }
    // SAFETY: non-null and aligned by construction.
    Ok(unsafe { NonNull::new_unchecked(data) })
}

/// Frees an allocation produced by [`alloc_bytes`].
///
/// # Safety
///
/// `ptr` must come from [`alloc_bytes`] with the same `alloc` and `align`, and
/// must not have been freed before.
pub(crate) unsafe fn dealloc_bytes(alloc: Alloc, ptr: NonNull<u8>, align: usize) {
    debug_assert!(align.is_power_of_two());
    if align <= MALLOC_ALIGN {
        // SAFETY: guaranteed by the caller.
        unsafe { alloc.dealloc(ptr.as_ptr().cast()) };
    } else {
        // SAFETY: `ptr - HEADER` holds the base pointer written by
        // `alloc_bytes`.
        let header = unsafe { ptr.as_ptr().cast::<*mut c_void>().sub(1) };
        let base = unsafe { ptr::read_unaligned(header) };
        // SAFETY: `base` is the live allocation.
        unsafe { alloc.dealloc(base) };
    }
}

/// Bytes reserved in front of an over-aligned allocation to store its base
/// pointer (needed because deallocation is size-free).
const HEADER: usize = size_of::<*mut c_void>();

const fn is_zst<T>() -> bool {
    size_of::<T>() == 0
}

const fn needs_padding<T>() -> bool {
    align_of::<T>() > MALLOC_ALIGN
}

/// Allocates room for `cap` contiguous `T`s (or returns a dangling pointer
/// when nothing needs to be allocated).
///
/// This is the same allocation path used by [`RawVec`], exposed for `Box` so
/// that both types agree on the over-alignment scheme.
pub(crate) fn allocate_raw<T>(alloc: Alloc, cap: usize) -> Result<NonNull<T>, ReserveError> {
    if cap == 0 || is_zst::<T>() {
        Ok(NonNull::dangling())
    } else {
        RawVec::<T>::allocate(alloc, cap)
    }
}

/// Like [`allocate_raw`], but fills the allocation with zero bytes.
///
/// # Safety
///
/// `T` must be a type for which all-zero bytes are a valid (initialized or
/// uninitialized-but-in-bounds) representation. This is used only with
/// `MaybeUninit<T>` and `u8`, where it is always valid.
pub(crate) unsafe fn allocate_zeroed_raw<T>(
    alloc: Alloc,
    cap: usize,
) -> Result<NonNull<T>, ReserveError> {
    let ptr = allocate_raw::<T>(alloc, cap)?;
    if cap != 0 && !is_zst::<T>() {
        // SAFETY: the allocation is valid for `cap * size_of::<T>()` bytes,
        // and the caller guarantees zeroing is a valid representation.
        unsafe { ptr.as_ptr().write_bytes(0, cap) };
    }
    Ok(ptr)
}

/// Frees an allocation produced by [`allocate_raw`].
///
/// # Safety
///
/// `ptr` must come from [`allocate_raw`] with the same `T` and `alloc`, and
/// must not have been freed yet. Unlike `RawVec`, this does not need the
/// capacity because the custom allocator's `free` is size-free.
pub(crate) unsafe fn deallocate_raw<T>(alloc: Alloc, ptr: NonNull<T>) {
    if is_zst::<T>() {
        return;
    }
    unsafe { deallocate_aligned(alloc, ptr.as_ptr().cast(), align_of::<T>()) };
}

/// Frees an allocation whose alignment is only known at runtime.
///
/// This is used by `Box<T: ?Sized>`, where `align_of_val` supplies the
/// alignment. For over-aligned values the base pointer is stored immediately
/// before the data pointer.
///
/// # Safety
///
/// `ptr` must come from an allocation made by [`allocate_raw`] with the same
/// effective alignment, and must not have been freed yet.
pub(crate) unsafe fn deallocate_aligned(alloc: Alloc, ptr: *mut u8, align: usize) {
    if align > MALLOC_ALIGN {
        // SAFETY: `allocate_raw` stored the base pointer immediately before
        // the (aligned) data pointer.
        unsafe {
            let header = ptr.cast::<*mut c_void>().sub(1);
            let base = ptr::read_unaligned(header);
            alloc.dealloc(base);
        }
    } else {
        // SAFETY: guaranteed by the caller.
        unsafe { alloc.dealloc(ptr.cast()) };
    }
}

/// Tiny vectors are dumb. Skip to:
/// - 8 if the element size is 1, because any heap allocator is likely
///   to round up a request of less than 8 bytes to at least 8 bytes.
/// - 4 if elements are moderate-sized (<= 1 KiB).
/// - 1 otherwise, to avoid wasting too much space for very short vectors.
const fn min_non_zero_cap(size: usize) -> usize {
    if size == 1 {
        8
    } else if size <= 1024 {
        4
    } else {
        1
    }
}

/// Owns a heap allocation for a contiguous array of `T`.
///
/// * Produces a dangling pointer for zero-sized types and zero-capacity
///   buffers.
/// * Never frees a dangling pointer.
/// * Reports all capacity overflows and allocation failures through
///   [`ReserveError`].
pub(crate) struct RawVec<T> {
    ptr: NonNull<T>,
    /// Never used for ZSTs; `capacity()` returns `usize::MAX` in that case.
    /// Must always be `<= isize::MAX / size_of::<T>()`.
    cap: usize,
    alloc: Alloc,
}

impl<T> RawVec<T> {
    pub(crate) const fn new_in(alloc: Alloc) -> Self {
        Self {
            ptr: NonNull::dangling(),
            cap: 0,
            alloc,
        }
    }

    pub(crate) fn with_capacity_in(capacity: usize, alloc: Alloc) -> Result<Self, ReserveError> {
        let mut this = Self::new_in(alloc);
        if capacity != 0 && !is_zst::<T>() {
            this.grow_to(capacity)?;
        }
        Ok(this)
    }

    /// # Safety
    ///
    /// `ptr` must have been allocated by `alloc` with room for `cap` elements
    /// (or be dangling when `cap` is zero). Ownership is transferred.
    pub(crate) unsafe fn from_raw_parts_in(ptr: *mut T, cap: usize, alloc: Alloc) -> Self {
        let cap = if is_zst::<T>() { 0 } else { cap };
        Self {
            // SAFETY: the caller guarantees `ptr` is non-null and aligned.
            ptr: unsafe { NonNull::new_unchecked(ptr) },
            cap,
            alloc,
        }
    }

    #[inline]
    pub(crate) const fn ptr(&self) -> *mut T {
        self.ptr.as_ptr()
    }

    #[inline]
    pub(crate) const fn non_null(&self) -> NonNull<T> {
        self.ptr
    }

    /// Always `usize::MAX` for zero-sized types.
    #[inline]
    pub(crate) const fn capacity(&self) -> usize {
        if is_zst::<T>() { usize::MAX } else { self.cap }
    }

    /// The raw stored capacity (zero for ZSTs).
    #[inline]
    pub(crate) const fn raw_capacity(&self) -> usize {
        self.cap
    }

    #[inline]
    pub(crate) const fn allocator(&self) -> Alloc {
        self.alloc
    }

    #[inline]
    fn needs_to_grow(&self, len: usize, additional: usize) -> bool {
        additional > self.capacity().wrapping_sub(len)
    }

    /// Ensures the buffer can hold `len + additional` elements, growing
    /// geometrically.
    #[inline]
    pub(crate) fn reserve(&mut self, len: usize, additional: usize) -> Result<(), ReserveError> {
        if self.needs_to_grow(len, additional) {
            self.grow_amortized(len, additional)?;
        }
        Ok(())
    }

    /// Ensures the buffer can hold `len + additional` elements, growing to
    /// exactly the required capacity.
    #[inline]
    pub(crate) fn reserve_exact(
        &mut self,
        len: usize,
        additional: usize,
    ) -> Result<(), ReserveError> {
        if self.needs_to_grow(len, additional) {
            self.grow_exact(len, additional)?;
        }
        Ok(())
    }

    fn grow_amortized(&mut self, len: usize, additional: usize) -> Result<(), ReserveError> {
        debug_assert!(additional > 0);
        if is_zst::<T>() {
            // `capacity()` is `usize::MAX` for ZSTs, so reaching here means the
            // requested length overflowed.
            return Err(ReserveError::CapacityOverflow);
        }

        let required_cap = len
            .checked_add(additional)
            .ok_or(ReserveError::CapacityOverflow)?;
        // This guarantees exponential growth. Doubling cannot overflow because
        // `cap <= isize::MAX` and `cap` is `usize`.
        let cap = cmp::max(self.cap.saturating_mul(2), required_cap);
        let cap = cmp::max(min_non_zero_cap(size_of::<T>()), cap);
        self.grow_to(cap)
    }

    fn grow_exact(&mut self, len: usize, additional: usize) -> Result<(), ReserveError> {
        if is_zst::<T>() {
            return Err(ReserveError::CapacityOverflow);
        }
        let cap = len
            .checked_add(additional)
            .ok_or(ReserveError::CapacityOverflow)?;
        self.grow_to(cap)
    }

    fn byte_size(cap: usize) -> Result<usize, ReserveError> {
        let size = size_of::<T>()
            .checked_mul(cap)
            .ok_or(ReserveError::CapacityOverflow)?;
        if size > isize::MAX as usize {
            return Err(ReserveError::CapacityOverflow);
        }
        Ok(size)
    }

    fn grow_to(&mut self, new_cap: usize) -> Result<(), ReserveError> {
        debug_assert!(new_cap > self.cap);
        let new_size = Self::byte_size(new_cap)?;

        if self.cap == 0 {
            self.ptr = Self::allocate(self.alloc, new_cap)?;
        } else if !needs_padding::<T>() {
            // SAFETY: `self.ptr` was allocated by `self.alloc`, and `new_size`
            // is non-zero (we have a non-zero capacity and non-ZST).
            let raw = unsafe { self.alloc.realloc(self.ptr.as_ptr().cast(), new_size) };
            if raw.is_null() {
                return Err(ReserveError::AllocationFailed);
            }
            // SAFETY: non-null, and the allocation is at least `new_cap`
            // elements large.
            self.ptr = unsafe { NonNull::new_unchecked(raw.cast::<T>()) };
        } else {
            let new_ptr = Self::allocate(self.alloc, new_cap)?;
            // SAFETY: the old allocation holds `self.cap` initialized bytes.
            unsafe {
                ptr::copy_nonoverlapping(
                    self.ptr.as_ptr().cast::<u8>(),
                    new_ptr.as_ptr().cast::<u8>(),
                    self.cap * size_of::<T>(),
                );
            }
            self.deallocate();
            self.ptr = new_ptr;
        }
        self.cap = new_cap;
        Ok(())
    }

    /// Shrinks the allocation to hold `cap` elements. Never grows.
    pub(crate) fn shrink_to_fit(&mut self, cap: usize) -> Result<(), ReserveError> {
        if is_zst::<T>() || cap >= self.cap {
            return Ok(());
        }

        if cap == 0 {
            self.deallocate();
            self.ptr = NonNull::dangling();
            self.cap = 0;
            return Ok(());
        }

        let new_size = Self::byte_size(cap)?;
        if !needs_padding::<T>() {
            // SAFETY: `self.ptr` is a live allocation and `new_size` is
            // non-zero and no larger than the current allocation.
            let raw = unsafe { self.alloc.realloc(self.ptr.as_ptr().cast(), new_size) };
            if raw.is_null() {
                // Shrinking failed; keep the old allocation untouched.
                return Err(ReserveError::AllocationFailed);
            }
            // SAFETY: non-null.
            self.ptr = unsafe { NonNull::new_unchecked(raw.cast::<T>()) };
        } else {
            let new_ptr = Self::allocate(self.alloc, cap)?;
            // SAFETY: we copy only the bytes that fit in the new allocation.
            unsafe {
                ptr::copy_nonoverlapping(
                    self.ptr.as_ptr().cast::<u8>(),
                    new_ptr.as_ptr().cast::<u8>(),
                    new_size,
                );
            }
            self.deallocate();
            self.ptr = new_ptr;
        }
        self.cap = cap;
        Ok(())
    }

    fn allocate(alloc: Alloc, cap: usize) -> Result<NonNull<T>, ReserveError> {
        debug_assert!(cap > 0 && !is_zst::<T>());
        let size = Self::byte_size(cap)?;

        if !needs_padding::<T>() {
            // SAFETY: `size` is non-zero.
            let raw = unsafe { alloc.alloc(size) };
            if raw.is_null() {
                return Err(ReserveError::AllocationFailed);
            }
            // SAFETY: non-null and suitably aligned for `T`.
            Ok(unsafe { NonNull::new_unchecked(raw.cast::<T>()) })
        } else {
            // Over-allocating: leave room for `HEADER` bytes of padding so
            // that `align_up(base + HEADER, align) + size <= base + total`.
            let total = size
                .checked_add(align_of::<T>())
                .and_then(|n| n.checked_add(HEADER))
                .ok_or(ReserveError::CapacityOverflow)?;
            if total > isize::MAX as usize {
                return Err(ReserveError::CapacityOverflow);
            }

            // SAFETY: `total` is non-zero.
            let base = unsafe { alloc.alloc(total) };
            if base.is_null() {
                return Err(ReserveError::AllocationFailed);
            }
            let base_ptr = base.cast::<u8>();
            let base_addr = base_ptr as usize;
            let start = match base_addr
                .checked_add(HEADER)
                .and_then(|n| n.checked_add(align_of::<T>() - 1))
            {
                Some(start) => start,
                None => {
                    unsafe { alloc.dealloc(base) };
                    return Err(ReserveError::CapacityOverflow);
                }
            };
            let data_addr = start & !(align_of::<T>() - 1);
            // Align by pointer arithmetic so the resulting pointer keeps the
            // provenance of `base`.
            let padding = data_addr - base_addr;
            // SAFETY: `padding` is within the `align + HEADER` slack that was
            // included in `total`.
            let data = unsafe { base_ptr.add(padding) }.cast::<T>();

            // SAFETY: `data - HEADER >= base`, and the write is unaligned-safe.
            unsafe {
                let header = data.cast::<*mut c_void>().sub(1);
                ptr::write_unaligned(header, base);
            }
            // SAFETY: non-null and aligned by construction.
            Ok(unsafe { NonNull::new_unchecked(data) })
        }
    }

    fn deallocate(&mut self) {
        if self.cap == 0 || is_zst::<T>() {
            return;
        }
        // SAFETY: `self.ptr` is a live allocation from `self.alloc`.
        unsafe { deallocate_aligned(self.alloc, self.ptr.as_ptr().cast(), align_of::<T>()) };
    }
}

impl<T> Drop for RawVec<T> {
    fn drop(&mut self) {
        self.deallocate();
    }
}
