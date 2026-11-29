//! Thread-safe reference-counting pointers, ported from `alloc::sync` in Rust
//! 1.99.0.
//!
//! The port follows this crate's fallible-allocation rules:
//!
//! * Constructors that allocate take an [`Alloc`] and return
//!   `Result<_, ReserveError>`: [`Arc::new_in`], [`Arc::new_cyclic_in`],
//!   [`Arc::<[T]>::from_slice_in`], [`Arc::<str>::from_str_in`], etc.
//! * Operations that may reallocate (`make_mut`) are fallible. `make_mut`
//!   keeps the standard library name and returns
//!   `Result<&mut T, ReserveError>` instead of aborting on allocation failure.
//! * [`Arc::clone`] / [`Weak::clone`] only touch the reference counts and stay
//!   infallible, exactly like the standard library.
//! * `Weak::new()` becomes [`Weak::new_in`]; the empty `Weak` does not allocate.
//!
//! # Panic freedom
//!
//! No safe operation in this module panics:
//!
//! * [`Weak::as_ptr`] returns `Option<*const T>`; the empty `Weak` created by
//!   [`Weak::new_in`] yields `None` instead of panicking. (This is the one
//!   signature change relative to `std`, where the empty case returns a null
//!   sentinel.)
//! * Reference-count overflow in [`Arc::clone`], [`Arc::downgrade`], or
//!   [`Weak::upgrade`] aborts through `libc::abort()` instead of panicking.
//!   `std` also aborts; a panic here could unwind while a count is wrapped and
//!   cause a use-after-free. The only remaining `debug_assert!`s check
//!   internal invariants that the safe API cannot violate.
//!
//! Allocating trait implementations from std (`From<T>`, `From<&[T]>`,
//! `FromIterator`, `Default`, ...) are deliberately not implemented because
//! they cannot report `ReserveError`. Their fallible inherent equivalents are
//! used instead (`from_slice_in`, `from_vec_in`, `from_iter_in`, ...).
//!
//! ## Layout
//!
//! `std` stores `NonNull<ArcInner<T>>` directly in `Arc`. This port stores a
//! thin pointer to the reference counts plus a (possibly fat) pointer to the
//! payload. That keeps all payload-metadata manipulation on stable Rust while
//! preserving the `repr(C)` `ArcInner<T>` layout for `into_raw`/`from_raw`.

use core::any::Any;
use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::hint;
use core::mem::{self, ManuallyDrop};
use core::ops::Deref;
use core::ptr::{self, NonNull};
use core::sync::atomic::AtomicUsize;
use core::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed, Release};

// Reference-count RMWs use `AcqRel` rather than `Release` followed by an
// `Acquire` fence. TSan does not model fences, and `AcqRel` provides the same
// (stronger) synchronization without producing a false-positive data race.
use crate::alloc::Alloc;
use crate::raw_vec::ReserveError;
use crate::vec::Vec;

/// A soft limit on the amount of references that may be made to an `Arc`.
///
/// Going above this limit aborts the process, exactly like `std`. It is not a
/// panic: aborting cannot unwind, so no destructor observes a wrapped count.
const MAX_REFCOUNT: usize = isize::MAX as usize;

/// Terminates the process instead of panicking on reference-count overflow.
///
/// `Clone`, `downgrade`, and `upgrade` cannot report an error, and a wrapped
/// count would free the allocation while references are still alive. `std`
/// aborts for the same reason. `core::intrinsics::abort` is unstable, so call
/// the C entry point directly.
#[cold]
#[inline(never)]
fn abort_refcount_overflow() -> ! {
    unsafe { libc::abort() }
}

/// The reference-counted allocation header.
///
/// This mirrors the standard library's `ArcInner` exactly: `repr(C)` keeps the
/// payload at the same offset as `std`, and `align(2)` matches its alignment
/// guarantee.
#[repr(C, align(2))]
pub(crate) struct ArcInner<T: ?Sized> {
    strong: AtomicUsize,
    weak: AtomicUsize,
    // The payload is addressed through `Arc::data`; this field exists so the
    // layout matches `std::sync::ArcInner`.
    #[allow(dead_code)]
    data: T,
}

// SAFETY: `ArcInner` only exposes thread-safe operations through `Arc`/`Weak`.
unsafe impl<T: ?Sized + Send + Sync> Send for ArcInner<T> {}
unsafe impl<T: ?Sized + Send + Sync> Sync for ArcInner<T> {}

/// Borrowed view of the reference counts.
///
/// The payload type is intentionally erased: only the `repr(C)` count fields
/// are ever accessed through this type, never the payload.
struct Counts<'a> {
    strong: &'a AtomicUsize,
    weak: &'a AtomicUsize,
}

/// A thread-safe reference-counting pointer.
///
/// See the module-level documentation for the fallible constructor names.
pub struct Arc<T: ?Sized> {
    /// Thin pointer to the `ArcInner` header (reference counts).
    inner: NonNull<ArcInner<()>>,
    /// Pointer to the payload, with metadata for DSTs.
    data: NonNull<T>,
    alloc: Alloc,
}

// SAFETY: `Arc<T>` is Send/Sync exactly when `T` is Send + Sync, like std.
unsafe impl<T: ?Sized + Send + Sync> Send for Arc<T> {}
unsafe impl<T: ?Sized + Send + Sync> Sync for Arc<T> {}

/// A non-owning version of [`Arc`].
pub struct Weak<T: ?Sized> {
    /// `None` for the empty `Weak` created by [`Weak::new_in`].
    inner: Option<NonNull<ArcInner<()>>>,
    /// Payload pointer. Null (possibly with null metadata) iff `inner` is
    /// `None`; keeping the raw pointer preserves DST metadata so that
    /// `into_raw` can round-trip an empty `Weak<[T]>`/`Weak<dyn Trait>`.
    data: *const T,
    alloc: Alloc,
}

// SAFETY: `Weak<T>` is Send/Sync exactly when `T` is Send + Sync, like std.
unsafe impl<T: ?Sized + Send + Sync> Send for Weak<T> {}
unsafe impl<T: ?Sized + Send + Sync> Sync for Weak<T> {}

impl<T: ?Sized> fmt::Debug for Weak<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("(Weak)")
    }
}

//////////////////////////////////////////////////////////////////////////////
// Allocation helpers
//////////////////////////////////////////////////////////////////////////////

/// Bytes reserved in front of every `ArcInner` allocation to store the base
/// pointer returned by the C allocator. Deallocation is size-free in this
/// crate, but an over-aligned payload may require shifting the `ArcInner`
/// pointer, so we always remember the original base.
const HEADER: usize = size_of::<*mut u8>();

#[inline]
fn align_up(addr: usize, align: usize) -> Option<usize> {
    debug_assert!(align.is_power_of_two());
    addr.checked_add(align - 1).map(|n| n & !(align - 1))
}

/// Allocates `layout.size()` bytes aligned to `layout.align()` from `alloc`.
///
/// The returned pointer is preceded by a [`HEADER`]-sized slot containing the
/// base pointer from the allocator.
unsafe fn allocate_raw(
    layout: core::alloc::Layout,
    alloc: Alloc,
) -> Result<NonNull<u8>, ReserveError> {
    let total = layout
        .size()
        .checked_add(layout.align() - 1)
        .and_then(|n| n.checked_add(HEADER))
        .ok_or(ReserveError::CapacityOverflow)?;
    if total > isize::MAX as usize {
        return Err(ReserveError::CapacityOverflow);
    }

    // SAFETY: `total` is non-zero.
    let base = unsafe { alloc.alloc(total) }.cast::<u8>();
    let base = NonNull::new(base).ok_or(ReserveError::AllocationFailed)?;
    let base_addr = base.as_ptr() as usize;

    let Some(start_addr) = base_addr
        .checked_add(HEADER)
        .and_then(|n| align_up(n, layout.align()))
    else {
        // SAFETY: `base` is a live allocation from `alloc`.
        unsafe { alloc.dealloc(base.as_ptr().cast()) };
        return Err(ReserveError::CapacityOverflow);
    };
    let padding = start_addr - base_addr;
    // Align by pointer arithmetic so the resulting pointer keeps the
    // provenance of `base`.
    // SAFETY: `padding <= align - 1 + HEADER`, which fits in `total`.
    let start = unsafe { base.as_ptr().add(padding) };

    // SAFETY: `start - HEADER >= base` and the slot is inside the allocation.
    // Use an unaligned write because the header slot is not necessarily
    // pointer-aligned for every payload alignment.
    unsafe {
        start
            .sub(HEADER)
            .cast::<*mut u8>()
            .write_unaligned(base.as_ptr());
    }

    // SAFETY: `start` is non-null and aligned.
    Ok(unsafe { NonNull::new_unchecked(start) })
}

/// Allocates an `ArcInner` header plus a payload with `value_layout`.
///
/// Returns the header pointer (thin) and the offset of the payload from the
/// header.
unsafe fn allocate_inner(
    value_layout: core::alloc::Layout,
    alloc: Alloc,
    strong: usize,
    weak: usize,
) -> Result<(NonNull<ArcInner<()>>, usize), ReserveError> {
    let (layout, offset) = core::alloc::Layout::new::<ArcInner<()>>()
        .extend(value_layout)
        .map_err(|_| ReserveError::CapacityOverflow)?;
    let layout = layout.pad_to_align();

    // SAFETY: layouts came from `extend`, which guarantees a valid allocation
    // layout.
    let raw = unsafe { allocate_raw(layout, alloc)? };
    // SAFETY: `raw` is non-null, properly aligned for `ArcInner<()>`, and large
    // enough for the header and payload.
    let inner = unsafe { NonNull::new_unchecked(raw.as_ptr().cast::<ArcInner<()>>()) };

    // SAFETY: freshly allocated storage.
    unsafe {
        ptr::addr_of_mut!((*inner.as_ptr()).strong).write(AtomicUsize::new(strong));
        ptr::addr_of_mut!((*inner.as_ptr()).weak).write(AtomicUsize::new(weak));
    }

    Ok((inner, offset))
}

/// Header pointer and payload pointer for a newly allocated slice.
type SliceAllocation<T> = (NonNull<ArcInner<()>>, NonNull<[T]>);

/// Allocates an `ArcInner` for a slice of `len` elements.
unsafe fn allocate_slice<T>(len: usize, alloc: Alloc) -> Result<SliceAllocation<T>, ReserveError> {
    let layout =
        core::alloc::Layout::array::<T>(len).map_err(|_| ReserveError::CapacityOverflow)?;
    // SAFETY: `layout` describes the slice payload.
    let (inner, offset) = unsafe { allocate_inner(layout, alloc, 1, 1)? };

    // SAFETY: the allocation is large enough for `len` elements at `offset`.
    let data = unsafe {
        let first = inner.as_ptr().cast::<u8>().add(offset).cast::<T>();
        NonNull::new_unchecked(ptr::slice_from_raw_parts_mut(first, len))
    };
    Ok((inner, data))
}

/// Deallocates the `ArcInner` allocation using the base pointer stored in the
/// header slot.
unsafe fn dealloc_inner(inner: NonNull<ArcInner<()>>, alloc: Alloc) {
    // SAFETY: every `ArcInner` was allocated by `allocate_raw`, which wrote the
    // base pointer immediately before the returned pointer.
    unsafe {
        let header = inner.as_ptr().cast::<u8>().sub(HEADER).cast::<*mut u8>();
        let base = header.read_unaligned();
        alloc.dealloc(base.cast());
    }
}

/// Reverses the payload offset to find the `ArcInner` header.
///
/// # Safety
///
/// `ptr` must point to (and have valid metadata for) a previously valid
/// payload of an `ArcInner<T>`.
unsafe fn data_offset<T: ?Sized>(ptr: *const T) -> usize {
    // SAFETY: the caller guarantees the pointer has valid metadata.
    let align = unsafe { core::alloc::Layout::for_value_raw(ptr).align() };
    let header = size_of::<ArcInner<()>>();
    // A valid `Layout` has a non-zero power-of-two alignment, for which
    // `header + align - 1` cannot overflow `usize`; use wrapping arithmetic
    // anyway so that a violated `unsafe` precondition cannot turn into a
    // panic.
    let mask = align.wrapping_sub(1);
    header.wrapping_add(mask) & !mask
}

//////////////////////////////////////////////////////////////////////////////
// Sized constructors
//////////////////////////////////////////////////////////////////////////////

impl<T> Arc<T> {
    /// Constructs a new `Arc<T>` using `alloc`.
    ///
    /// This is the fallible counterpart of `Arc::new`; the standard library
    /// name is kept but allocation failure is reported as `ReserveError`.
    #[inline]
    pub fn new_in(data: T, alloc: Alloc) -> Result<Arc<T>, ReserveError> {
        // Strong references collectively own one implicit weak reference, so
        // the weak count starts at 1 (see std `sync.rs`).
        // SAFETY: `T` is sized.
        let (inner, offset) =
            unsafe { allocate_inner(core::alloc::Layout::new::<T>(), alloc, 1, 1)? };
        // SAFETY: the allocation has room for a `T` at `offset`.
        let data_ptr = unsafe { inner.as_ptr().cast::<u8>().add(offset).cast::<T>() };
        // SAFETY: `data_ptr` is valid for writes.
        unsafe { ptr::write(data_ptr, data) };
        // SAFETY: `data_ptr` is non-null and aligned.
        let data = unsafe { NonNull::new_unchecked(data_ptr) };
        Ok(Arc { inner, data, alloc })
    }

    /// Constructs a new `Arc<T>` while giving you a [`Weak<T>`] to the
    /// allocation, allowing `T` to hold a weak pointer to itself.
    ///
    /// Fallible counterpart of `Arc::new_cyclic`.
    #[inline]
    pub fn new_cyclic_in<F>(data_fn: F, alloc: Alloc) -> Result<Arc<T>, ReserveError>
    where
        F: FnOnce(&Weak<T>) -> T,
    {
        // Build the inner in the "uninitialized" state with a single weak
        // reference.
        // SAFETY: `T` is sized.
        let (inner, offset) =
            unsafe { allocate_inner(core::alloc::Layout::new::<T>(), alloc, 0, 1)? };
        // SAFETY: the allocation has room for a `T` at `offset`.
        let data_ptr = unsafe { inner.as_ptr().cast::<u8>().add(offset).cast::<T>() };
        // SAFETY: non-null and aligned.
        let data = unsafe { NonNull::new_unchecked(data_ptr) };

        let weak = Weak {
            inner: Some(inner),
            data: data.as_ptr(),
            alloc,
        };

        // If `data_fn` panics, `weak` is dropped and releases the allocation.
        let value = data_fn(&weak);

        // SAFETY: the allocation is still alive because `weak` is alive.
        unsafe {
            ptr::write(data_ptr, value);
            // Release pairs with the Acquire in `Weak::upgrade`.
            let prev = (*inner.as_ptr()).strong.fetch_add(1, Release);
            debug_assert_eq!(prev, 0, "No prior strong references should exist");
        }

        // The strong references now collectively own the implicit weak
        // reference; forget the temporary `Weak`.
        mem::forget(weak);

        Ok(Arc { inner, data, alloc })
    }

    /// Constructs a new `Arc` with uninitialized contents using `alloc`.
    #[inline]
    pub fn new_uninit_in(alloc: Alloc) -> Result<Arc<mem::MaybeUninit<T>>, ReserveError> {
        // SAFETY: `MaybeUninit<T>` has the same layout as `T`.
        let (inner, offset) =
            unsafe { allocate_inner(core::alloc::Layout::new::<T>(), alloc, 1, 1)? };
        // SAFETY: non-null and aligned for `MaybeUninit<T>`.
        let data = unsafe {
            NonNull::new_unchecked(
                inner
                    .as_ptr()
                    .cast::<u8>()
                    .add(offset)
                    .cast::<mem::MaybeUninit<T>>(),
            )
        };
        Ok(Arc { inner, data, alloc })
    }

    /// Constructs a new `Arc` with zeroed contents using `alloc`.
    #[inline]
    pub fn new_zeroed_in(alloc: Alloc) -> Result<Arc<mem::MaybeUninit<T>>, ReserveError> {
        let arc = Self::new_uninit_in(alloc)?;
        // SAFETY: the payload is exclusively owned and uninitialized.
        unsafe {
            ptr::write_bytes(arc.data.as_ptr().cast::<u8>(), 0, size_of::<T>());
        }
        Ok(arc)
    }

    /// Returns the inner value if this is the unique strong reference.
    ///
    /// This succeeds even if weak references are still alive.
    #[inline]
    pub fn try_unwrap(this: Self) -> Result<T, Self> {
        if this
            .counts()
            .strong
            .compare_exchange(1, 0, Acquire, Relaxed)
            .is_err()
        {
            return Err(this);
        }

        let this = ManuallyDrop::new(this);
        // SAFETY: we just took ownership of the only strong reference, so the
        // payload is initialized and not aliased.
        let value = unsafe { ptr::read(this.data.as_ptr()) };
        let _weak = Weak {
            inner: Some(this.inner),
            data: this.data.as_ptr(),
            alloc: this.alloc,
        };
        Ok(value)
    }

    /// Returns the inner value if this is the unique strong reference,
    /// otherwise `None` (dropping this `Arc`).
    #[inline]
    pub fn into_inner(this: Self) -> Option<T> {
        let this = ManuallyDrop::new(this);
        if this.counts().strong.fetch_sub(1, AcqRel) != 1 {
            return None;
        }

        // SAFETY: the fetch_sub took ownership of the last strong reference and
        // the data is initialized.
        let value = unsafe { ptr::read(this.data.as_ptr()) };
        let _weak = Weak {
            inner: Some(this.inner),
            data: this.data.as_ptr(),
            alloc: this.alloc,
        };
        Some(value)
    }
}

//////////////////////////////////////////////////////////////////////////////
// Slice and string constructors
//////////////////////////////////////////////////////////////////////////////

impl<T> Arc<[T]> {
    /// Allocates an `Arc<[T]>` and fills it by cloning `slice`.
    #[inline]
    pub fn from_slice_in(slice: &[T], alloc: Alloc) -> Result<Arc<[T]>, ReserveError>
    where
        T: Clone,
    {
        let vec = Vec::from_slice_in(slice, alloc)?;
        Self::from_vec_in(vec, alloc)
    }

    /// Allocates an `Arc<[T]>` by moving the elements of `vec` into it.
    pub fn from_vec_in(vec: Vec<T>, alloc: Alloc) -> Result<Arc<[T]>, ReserveError> {
        let len = vec.len();
        // Allocate first so that `vec` is still dropped normally on failure.
        // SAFETY: `len` elements are allocated for the payload.
        let (inner, data) = unsafe { allocate_slice::<T>(len, alloc)? };

        let (ptr, _len, cap, vec_alloc) = vec.into_raw_parts_in();
        // SAFETY: `vec` owned `len` initialized elements; ownership is moved to
        // the new allocation by a bytewise copy.
        unsafe {
            ptr::copy_nonoverlapping(ptr, data.as_ptr().cast::<T>(), len);
        }
        // Free the old buffer without dropping the moved elements.
        // SAFETY: `ptr` came from `vec.into_raw_parts_in`; length is 0 so no
        // elements are dropped.
        drop(unsafe { Vec::from_raw_parts_in(ptr, 0, cap, vec_alloc) });

        Ok(Arc { inner, data, alloc })
    }

    /// Allocates an `Arc<[T]>` from an array.
    #[inline]
    pub fn from_array_in<const N: usize>(
        array: [T; N],
        alloc: Alloc,
    ) -> Result<Arc<[T]>, ReserveError> {
        let vec = Vec::from_array_in(array, alloc)?;
        Self::from_vec_in(vec, alloc)
    }

    /// Allocates an `Arc<[T]>` from an iterator.
    pub fn from_iter_in<I>(iter: I, alloc: Alloc) -> Result<Arc<[T]>, ReserveError>
    where
        I: IntoIterator<Item = T>,
    {
        let vec = Vec::from_iter_in(iter, alloc)?;
        Self::from_vec_in(vec, alloc)
    }

    /// Constructs a new `Arc<[T]>` with uninitialized contents.
    #[inline]
    pub fn new_uninit_slice_in(
        len: usize,
        alloc: Alloc,
    ) -> Result<Arc<[mem::MaybeUninit<T>]>, ReserveError> {
        // SAFETY: `MaybeUninit<T>` has the same layout as `T`.
        let (inner, data) = unsafe { allocate_slice::<mem::MaybeUninit<T>>(len, alloc)? };
        Ok(Arc { inner, data, alloc })
    }

    /// Constructs a new `Arc<[T]>` with zeroed contents.
    #[inline]
    pub fn new_zeroed_slice_in(
        len: usize,
        alloc: Alloc,
    ) -> Result<Arc<[mem::MaybeUninit<T>]>, ReserveError> {
        let arc = Self::new_uninit_slice_in(len, alloc)?;
        // SAFETY: the payload is exclusively owned and uninitialized.
        unsafe {
            ptr::write_bytes(
                arc.data.as_ptr().cast::<mem::MaybeUninit<T>>().cast::<u8>(),
                0,
                size_of::<T>().wrapping_mul(len),
            );
        }
        Ok(arc)
    }

    /// Converts the reference-counted slice into a reference-counted array
    /// without reallocating.
    pub fn into_array<const N: usize>(self) -> Result<Arc<[T; N]>, Self> {
        if self.len() == N {
            let alloc = self.alloc;
            let ptr = Arc::into_raw(self).cast::<[T; N]>();
            // SAFETY: a slice of length `N` has the same layout as `[T; N]`
            // and the pointer came from `Arc::into_raw`.
            Ok(unsafe { Arc::from_raw_in(ptr, alloc) })
        } else {
            Err(self)
        }
    }

    /// Creates a mutable reference, cloning the slice if it is shared.
    ///
    /// Fallible counterpart of `Arc::make_mut` for slices: cloning may
    /// allocate, so allocation failure is returned as `ReserveError`.
    pub fn make_mut(this: &mut Self) -> Result<&mut [T], ReserveError>
    where
        T: Clone,
    {
        if this
            .counts()
            .strong
            .compare_exchange(1, 0, Acquire, Relaxed)
            .is_err()
        {
            let new = Arc::<[T]>::from_slice_in(this, this.alloc)?;
            *this = new;
        } else if this.counts().weak.load(Relaxed) != 1 {
            let guard = StrongGuard {
                strong: this.counts().strong,
            };
            // See the sized `make_mut`: move (do not clone) the payload into
            // a fresh allocation; the old allocation is freed by the last
            // `Weak` without dropping the elements, which is only correct
            // after a bytewise move.
            let len = (**this).len();
            // SAFETY: `len` elements are allocated for the payload.
            let (inner, data) = unsafe { allocate_slice::<T>(len, this.alloc)? };
            // SAFETY: the old payload is valid for reads of `len` elements
            // and the new allocation for writes; the source bytes become
            // moved-out and are never dropped.
            let new = unsafe {
                ptr::copy_nonoverlapping(
                    this.data.as_ptr().cast::<u8>(),
                    data.as_ptr().cast::<u8>(),
                    // `allocate_slice` already computed `Layout::array::<T>(len)`
                    // successfully, so the byte length cannot overflow.
                    size_of::<T>().wrapping_mul(len),
                );
                Arc {
                    inner,
                    data,
                    alloc: this.alloc,
                }
            };
            mem::forget(guard);
            let _weak = Weak {
                inner: Some(this.inner),
                data: this.data.as_ptr(),
                alloc: this.alloc,
            };
            // SAFETY: `this` is overwritten without dropping the old `Arc`,
            // whose implicit weak reference is now owned by `_weak`.
            unsafe { ptr::write(this, new) };
        } else {
            this.counts().strong.store(1, Release);
        }

        // SAFETY: unique ownership was established above.
        Ok(unsafe { Self::get_mut_unchecked(this) })
    }
}

impl Arc<str> {
    /// Allocates an `Arc<str>` by copying `s`.
    #[inline]
    pub fn from_str_in(s: &str, alloc: Alloc) -> Result<Arc<str>, ReserveError> {
        let bytes = Arc::<[u8]>::from_slice_in(s.as_bytes(), alloc)?;
        let alloc = bytes.alloc;
        let ptr = Arc::into_raw(bytes) as *const str;
        // SAFETY: `str` has the same layout as `[u8]`.
        Ok(unsafe { Arc::from_raw_in(ptr, alloc) })
    }

    /// Creates a mutable reference, cloning the string if it is shared.
    pub fn make_mut(this: &mut Self) -> Result<&mut str, ReserveError> {
        if this
            .counts()
            .strong
            .compare_exchange(1, 0, Acquire, Relaxed)
            .is_err()
        {
            let new = Arc::<str>::from_str_in(this, this.alloc)?;
            *this = new;
        } else if this.counts().weak.load(Relaxed) != 1 {
            let guard = StrongGuard {
                strong: this.counts().strong,
            };
            // See the sized `make_mut`: move (do not clone) the payload into
            // a fresh allocation; the old allocation is freed by the last
            // `Weak` without dropping anything, which is only correct after
            // a bytewise move.
            let len = (**this).len();
            // SAFETY: `str` has the layout of `[u8]` of the same length.
            let (inner, data) = unsafe { allocate_slice::<u8>(len, this.alloc)? };
            // SAFETY: the old payload is valid for reads of `len` bytes and
            // the new allocation for writes; the source bytes become
            // moved-out and are never dropped.
            let new = unsafe {
                ptr::copy_nonoverlapping(
                    this.data.as_ptr().cast::<u8>(),
                    data.as_ptr().cast::<u8>(),
                    len,
                );
                // SAFETY: `str` and `[u8]` share the same metadata layout, so
                // the fat-pointer cast preserves the length.
                let data = NonNull::new_unchecked(data.as_ptr() as *mut str);
                Arc {
                    inner,
                    data,
                    alloc: this.alloc,
                }
            };
            mem::forget(guard);
            let _weak = Weak {
                inner: Some(this.inner),
                data: this.data.as_ptr(),
                alloc: this.alloc,
            };
            // SAFETY: as in the slice `make_mut`.
            unsafe { ptr::write(this, new) };
        } else {
            this.counts().strong.store(1, Release);
        }

        // SAFETY: unique ownership was established above.
        Ok(unsafe { Self::get_mut_unchecked(this) })
    }
}

impl<T> Arc<mem::MaybeUninit<T>> {
    /// Converts to `Arc<T>`.
    ///
    /// # Safety
    ///
    /// The contained value must be fully initialized.
    #[inline]
    pub unsafe fn assume_init(self) -> Arc<T> {
        let alloc = self.alloc;
        let ptr = Arc::into_raw(self).cast::<T>();
        // SAFETY: the caller guarantees initialization; layouts match.
        unsafe { Arc::from_raw_in(ptr, alloc) }
    }
}

impl<T> Arc<[mem::MaybeUninit<T>]> {
    /// Converts to `Arc<[T]>`.
    ///
    /// # Safety
    ///
    /// All contained values must be fully initialized.
    #[inline]
    pub unsafe fn assume_init(self) -> Arc<[T]> {
        let alloc = self.alloc;
        let ptr = Arc::into_raw(self) as *const [T];
        // SAFETY: the caller guarantees initialization; layouts match.
        unsafe { Arc::from_raw_in(ptr, alloc) }
    }
}

/// Restores the strong count if a `make_mut` clone fails or panics.
struct StrongGuard<'a> {
    strong: &'a AtomicUsize,
}

impl Drop for StrongGuard<'_> {
    fn drop(&mut self) {
        self.strong.store(1, Release);
    }
}

//////////////////////////////////////////////////////////////////////////////
// Raw pointer conversions
//////////////////////////////////////////////////////////////////////////////

impl<T: ?Sized> Arc<T> {
    /// Constructs an `Arc<T>` from a raw pointer and an allocator.
    ///
    /// # Safety
    ///
    /// `ptr` must have been returned by [`Arc::into_raw`] (or
    /// [`Arc::into_raw_with_allocator`]) for the same allocator.
    #[inline]
    pub unsafe fn from_raw_in(ptr: *const T, alloc: Alloc) -> Self {
        // SAFETY: the caller guarantees `ptr` came from an Arc allocation.
        let offset = unsafe { data_offset(ptr) };
        // SAFETY: reversing the payload offset yields the allocation header.
        let inner = unsafe {
            NonNull::new_unchecked(
                (ptr.cast::<u8>() as *mut u8)
                    .sub(offset)
                    .cast::<ArcInner<()>>(),
            )
        };
        // SAFETY: `ptr` is non-null.
        let data = unsafe { NonNull::new_unchecked(ptr.cast_mut()) };
        Arc { inner, data, alloc }
    }

    /// Consumes the `Arc`, returning the wrapped pointer.
    #[must_use = "losing the pointer will leak memory"]
    #[inline]
    pub fn into_raw(this: Self) -> *const T {
        let this = ManuallyDrop::new(this);
        this.data.as_ptr()
    }

    /// Consumes the `Arc`, returning the wrapped pointer and allocator.
    #[must_use = "losing the pointer will leak memory"]
    #[inline]
    pub fn into_raw_with_allocator(this: Self) -> (*const T, Alloc) {
        let this = ManuallyDrop::new(this);
        (this.data.as_ptr(), this.alloc)
    }

    /// Provides a raw pointer to the data.
    #[must_use]
    #[inline]
    pub fn as_ptr(this: &Self) -> *const T {
        this.data.as_ptr()
    }

    /// Returns a reference to the underlying allocator.
    #[inline]
    pub fn allocator(this: &Self) -> &Alloc {
        &this.alloc
    }

    /// Increments the strong count associated with `ptr`.
    ///
    /// # Safety
    ///
    /// Same requirements as [`Arc::from_raw_in`].
    #[inline]
    pub unsafe fn increment_strong_count_in(ptr: *const T, alloc: Alloc) {
        // SAFETY: guaranteed by the caller.
        let arc = ManuallyDrop::new(unsafe { Arc::from_raw_in(ptr, alloc) });
        let _clone: ManuallyDrop<_> = ManuallyDrop::new((*arc).clone());
    }

    /// Decrements the strong count associated with `ptr`.
    ///
    /// # Safety
    ///
    /// Same requirements as [`Arc::from_raw_in`], and the strong count must be
    /// at least one.
    #[inline]
    pub unsafe fn decrement_strong_count_in(ptr: *const T, alloc: Alloc) {
        // SAFETY: guaranteed by the caller.
        drop(unsafe { Arc::from_raw_in(ptr, alloc) });
    }

    #[inline]
    fn counts(&self) -> Counts<'_> {
        // SAFETY: while any `Arc` is alive the header is valid, and the count
        // fields are initialized for every `ArcInner<T>`.
        unsafe {
            Counts {
                strong: &*ptr::addr_of!((*self.inner.as_ptr()).strong),
                weak: &*ptr::addr_of!((*self.inner.as_ptr()).weak),
            }
        }
    }

    #[inline(never)]
    unsafe fn drop_slow(&mut self) {
        // Own the implicit weak reference first so the allocation is released
        // even if `T::drop` panics.
        let _weak = Weak {
            inner: Some(self.inner),
            data: self.data.as_ptr(),
            alloc: self.alloc,
        };

        // SAFETY: we own the last strong reference; the payload is initialized.
        unsafe { ptr::drop_in_place(self.data.as_ptr()) };
    }

    /// Returns `true` if two `Arc`s point to the same allocation.
    #[must_use]
    #[inline]
    pub fn ptr_eq(this: &Self, other: &Self) -> bool {
        this.inner == other.inner
    }

    /// Returns the number of strong pointers.
    #[must_use]
    #[inline]
    pub fn strong_count(this: &Self) -> usize {
        this.counts().strong.load(Relaxed)
    }

    /// Returns the number of weak pointers, not counting the implicit weak
    /// reference owned by the strong pointers.
    #[must_use]
    #[inline]
    pub fn weak_count(this: &Self) -> usize {
        let cnt = this.counts().weak.load(Relaxed);
        if cnt == usize::MAX { 0 } else { cnt - 1 }
    }

    /// Creates a new [`Weak`] pointer to this allocation.
    #[must_use]
    pub fn downgrade(this: &Self) -> Weak<T> {
        let mut cur = this.counts().weak.load(Relaxed);
        loop {
            if cur == usize::MAX {
                hint::spin_loop();
                cur = this.counts().weak.load(Relaxed);
                continue;
            }
            if cur > MAX_REFCOUNT {
                abort_refcount_overflow();
            }
            match this
                .counts()
                .weak
                .compare_exchange_weak(cur, cur + 1, Acquire, Relaxed)
            {
                Ok(_) => {
                    return Weak {
                        inner: Some(this.inner),
                        data: this.data.as_ptr(),
                        alloc: this.alloc,
                    };
                }
                Err(old) => cur = old,
            }
        }
    }

    /// Returns a mutable reference if there are no other `Arc` or `Weak`
    /// pointers.
    #[inline]
    pub fn get_mut(this: &mut Self) -> Option<&mut T> {
        if Self::is_unique(this) {
            // SAFETY: uniqueness was just checked.
            unsafe { Some(Self::get_mut_unchecked(this)) }
        } else {
            None
        }
    }

    /// Returns a mutable reference without checking uniqueness.
    ///
    /// # Safety
    ///
    /// No other `Arc` or `Weak` pointers may be dereferenced while the returned
    /// borrow is live.
    #[inline]
    pub unsafe fn get_mut_unchecked(this: &mut Self) -> &mut T {
        // SAFETY: the caller guarantees uniqueness of the payload.
        unsafe { &mut *this.data.as_ptr() }
    }

    /// Returns `true` if this is the unique reference (strong and weak).
    #[inline]
    pub fn is_unique(this: &Self) -> bool {
        if this
            .counts()
            .weak
            .compare_exchange(1, usize::MAX, Acquire, Relaxed)
            .is_ok()
        {
            let unique = this.counts().strong.load(Acquire) == 1;
            this.counts().weak.store(1, Release);
            unique
        } else {
            false
        }
    }
}

impl<T: Clone> Arc<T> {
    /// Makes a mutable reference into the given `Arc`.
    ///
    /// If the value is shared, it is cloned into a new allocation. If the
    /// value is unique but weak references exist, it is *moved* into a new
    /// allocation (like std), so no destructor is skipped. Unlike the
    /// standard library, cloning may allocate and therefore this method
    /// returns `Result<&mut T, ReserveError>`.
    #[inline]
    pub fn make_mut(this: &mut Self) -> Result<&mut T, ReserveError> {
        if this
            .counts()
            .strong
            .compare_exchange(1, 0, Acquire, Relaxed)
            .is_err()
        {
            let new = Arc::new_in((**this).clone(), this.alloc)?;
            *this = new;
        } else if this.counts().weak.load(Relaxed) != 1 {
            let guard = StrongGuard {
                strong: this.counts().strong,
            };
            // We removed the last strong ref, but there are additional weak
            // refs remaining. We'll move the contents to a new allocation
            // without dropping them, exactly like std: the old allocation is
            // freed by the last `Weak` without running `T::drop`, which is
            // only correct if the value was *moved* out bytewise rather than
            // cloned (a clone would leak the old value's owned resources).
            // SAFETY: `T` is sized.
            let (inner, offset) =
                unsafe { allocate_inner(core::alloc::Layout::new::<T>(), this.alloc, 1, 1)? };
            // SAFETY: the new allocation has room for a `T` at `offset`; the
            // move leaves the old payload as moved-out bytes that are never
            // dropped (the last `Weak` frees the allocation raw).
            let new = unsafe {
                let dst = inner.as_ptr().cast::<u8>().add(offset);
                ptr::copy_nonoverlapping(this.data.as_ptr().cast::<u8>(), dst, size_of::<T>());
                let data = NonNull::new_unchecked(dst.cast::<T>());
                Arc {
                    inner,
                    data,
                    alloc: this.alloc,
                }
            };
            mem::forget(guard);

            let _weak = Weak {
                inner: Some(this.inner),
                data: this.data.as_ptr(),
                alloc: this.alloc,
            };
            // SAFETY: overwrite without dropping the old zero-strong `Arc`.
            unsafe { ptr::write(this, new) };
        } else {
            this.counts().strong.store(1, Release);
        }

        // SAFETY: unique ownership was established above.
        Ok(unsafe { Self::get_mut_unchecked(this) })
    }

    /// Returns the inner value if unique, otherwise clones it.
    #[inline]
    pub fn unwrap_or_clone(this: Self) -> Result<T, ReserveError> {
        match Arc::try_unwrap(this) {
            Ok(value) => Ok(value),
            Err(arc) => Ok((*arc).clone()),
        }
    }
}

impl Arc<dyn Any + Send + Sync> {
    /// Attempts to downcast to a concrete type.
    #[inline]
    pub fn downcast<T>(self) -> Result<Arc<T>, Self>
    where
        T: Any + Send + Sync,
    {
        if (*self).is::<T>() {
            let alloc = self.alloc;
            let ptr = Arc::into_raw(self).cast::<T>();
            // SAFETY: the type check succeeded and layouts match.
            Ok(unsafe { Arc::from_raw_in(ptr, alloc) })
        } else {
            Err(self)
        }
    }

    /// Downcasts without checking the type.
    ///
    /// # Safety
    ///
    /// The contained value must be of type `T`.
    #[inline]
    pub unsafe fn downcast_unchecked<T>(self) -> Arc<T>
    where
        T: Any + Send + Sync,
    {
        let alloc = self.alloc;
        let ptr = Arc::into_raw(self).cast::<T>();
        // SAFETY: guaranteed by the caller.
        unsafe { Arc::from_raw_in(ptr, alloc) }
    }
}

//////////////////////////////////////////////////////////////////////////////
// Trait implementations
//////////////////////////////////////////////////////////////////////////////

impl<T: ?Sized> Clone for Arc<T> {
    #[inline]
    fn clone(&self) -> Arc<T> {
        let old_size = self.counts().strong.fetch_add(1, Relaxed);
        if old_size > MAX_REFCOUNT {
            abort_refcount_overflow();
        }
        Arc {
            inner: self.inner,
            data: self.data,
            alloc: self.alloc,
        }
    }
}

impl<T: ?Sized> Deref for Arc<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: an `Arc` guarantees a live payload.
        unsafe { self.data.as_ref() }
    }
}

impl<T: ?Sized> Drop for Arc<T> {
    #[inline]
    fn drop(&mut self) {
        if self.counts().strong.fetch_sub(1, AcqRel) != 1 {
            return;
        }
        // SAFETY: we own the last strong reference.
        unsafe { self.drop_slow() };
    }
}

impl<T: ?Sized + PartialEq> PartialEq for Arc<T> {
    #[inline]
    fn eq(&self, other: &Arc<T>) -> bool {
        // std specializes this for `T: Eq` and short-circuits when the
        // pointers match. Stable Rust cannot express that specialization, so
        // we always compare the payload.
        **self == **other
    }
}

impl<T: ?Sized + Eq> Eq for Arc<T> {}

impl<T: ?Sized + PartialOrd> PartialOrd for Arc<T> {
    fn partial_cmp(&self, other: &Arc<T>) -> Option<Ordering> {
        (**self).partial_cmp(&**other)
    }

    fn lt(&self, other: &Arc<T>) -> bool {
        **self < **other
    }

    fn le(&self, other: &Arc<T>) -> bool {
        **self <= **other
    }

    fn gt(&self, other: &Arc<T>) -> bool {
        **self > **other
    }

    fn ge(&self, other: &Arc<T>) -> bool {
        **self >= **other
    }
}

impl<T: ?Sized + Ord> Ord for Arc<T> {
    fn cmp(&self, other: &Arc<T>) -> Ordering {
        (**self).cmp(&**other)
    }
}

impl<T: ?Sized + Hash> Hash for Arc<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (**self).hash(state)
    }
}

impl<T: ?Sized + fmt::Display> fmt::Display for Arc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for Arc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<T: ?Sized> fmt::Pointer for Arc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Pointer::fmt(&self.data.as_ptr(), f)
    }
}

impl<T: ?Sized> core::borrow::Borrow<T> for Arc<T> {
    fn borrow(&self) -> &T {
        self
    }
}

impl<T: ?Sized> AsRef<T> for Arc<T> {
    fn as_ref(&self) -> &T {
        self
    }
}

impl<T: ?Sized> Unpin for Arc<T> {}

impl<T: ?Sized + core::error::Error> core::error::Error for Arc<T> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        core::error::Error::source(&**self)
    }
}

//////////////////////////////////////////////////////////////////////////////
// Weak
//////////////////////////////////////////////////////////////////////////////

impl<T> Weak<T> {
    /// Constructs a new `Weak<T>` without allocating.
    ///
    /// This is the allocator-taking counterpart of `Weak::new`; upgrading the
    /// result always returns `None`.
    #[inline]
    pub fn new_in(alloc: Alloc) -> Weak<T> {
        Weak {
            inner: None,
            data: ptr::null(),
            alloc,
        }
    }
}

impl<T: ?Sized> Weak<T> {
    /// Converts a raw pointer previously created by [`Weak::into_raw`] back
    /// into `Weak<T>`.
    ///
    /// # Safety
    ///
    /// The pointer must have originated from [`Weak::into_raw`] and still own
    /// its weak reference.
    #[inline]
    pub unsafe fn from_raw_in(ptr: *const T, alloc: Alloc) -> Self {
        if ptr.cast::<()>().is_null() {
            // Preserve the (possibly DST) metadata of the null sentinel so
            // that an empty `Weak<[T]>`/`Weak<dyn Trait>` can be converted
            // back with `into_raw` without panicking.
            return Weak {
                inner: None,
                data: ptr,
                alloc,
            };
        }

        // SAFETY: the caller guarantees the pointer came from an Arc/Weak.
        let offset = unsafe { data_offset(ptr) };
        // SAFETY: reversing the payload offset yields the header.
        let inner = unsafe {
            NonNull::new_unchecked(
                (ptr.cast::<u8>() as *mut u8)
                    .sub(offset)
                    .cast::<ArcInner<()>>(),
            )
        };
        Weak {
            inner: Some(inner),
            data: ptr,
            alloc,
        }
    }

    /// Consumes the `Weak<T>` and turns it into a raw pointer.
    ///
    /// The empty `Weak` yields a null pointer, the encoding accepted by
    /// [`Weak::from_raw_in`].
    #[must_use = "losing the pointer will leak memory"]
    pub fn into_raw(self) -> *const T {
        ManuallyDrop::new(self).data
    }

    /// Consumes the `Weak<T>`, returning the pointer and allocator.
    ///
    /// For the empty `Weak` created by [`Weak::new_in`] the pointer is null;
    /// [`Weak::from_raw_in`] accepts null as that same empty value.
    #[must_use = "losing the pointer will leak memory"]
    pub fn into_raw_with_allocator(self) -> (*const T, Alloc) {
        let this = ManuallyDrop::new(self);
        (this.data, this.alloc)
    }

    /// Returns a raw pointer to the payload, or `None` for an empty `Weak`.
    ///
    /// The pointer is only valid while strong references exist. The empty
    /// `Weak` produced by [`Weak::new_in`] returns `None`; this replaces
    /// `std`'s null sentinel and, unlike the previous port, never panics.
    #[must_use]
    pub fn as_ptr(&self) -> Option<*const T> {
        if self.inner.is_some() {
            Some(self.data)
        } else {
            None
        }
    }

    /// Returns a reference to the underlying allocator.
    #[inline]
    pub fn allocator(&self) -> &Alloc {
        &self.alloc
    }

    #[inline]
    fn counts(&self) -> Option<Counts<'_>> {
        // SAFETY: `inner` is only `Some` while the allocation is alive, and the
        // count fields are initialized for every `ArcInner<T>`.
        self.inner.map(|ptr| unsafe {
            Counts {
                strong: &*ptr::addr_of!((*ptr.as_ptr()).strong),
                weak: &*ptr::addr_of!((*ptr.as_ptr()).weak),
            }
        })
    }

    /// Attempts to upgrade to an [`Arc`].
    pub fn upgrade(&self) -> Option<Arc<T>> {
        let inner_ptr = self.inner?;
        // SAFETY: `inner` is `Some`, so `data` is a live non-null payload
        // pointer produced by `from_raw_in` or `downgrade`.
        let data = unsafe { NonNull::new_unchecked(self.data.cast_mut()) };
        let strong = self.counts()?.strong;

        let mut cur = strong.load(Relaxed);
        loop {
            if cur == 0 {
                return None;
            }
            if cur > MAX_REFCOUNT {
                abort_refcount_overflow();
            }
            match strong.compare_exchange_weak(cur, cur + 1, Acquire, Relaxed) {
                Ok(_) => {
                    return Some(Arc {
                        inner: inner_ptr,
                        data,
                        alloc: self.alloc,
                    });
                }
                Err(old) => cur = old,
            }
        }
    }

    /// Returns the number of strong pointers, or 0 for an empty `Weak`.
    #[must_use]
    pub fn strong_count(&self) -> usize {
        match self.counts() {
            Some(inner) => inner.strong.load(Relaxed),
            None => 0,
        }
    }

    /// Returns an approximation of the number of weak pointers.
    #[must_use]
    pub fn weak_count(&self) -> usize {
        match self.counts() {
            Some(inner) => {
                let weak = inner.weak.load(Acquire);
                let strong = inner.strong.load(Relaxed);
                if strong == 0 { 0 } else { weak - 1 }
            }
            None => 0,
        }
    }

    /// Returns `true` if two `Weak`s point to the same allocation (including
    /// two empty `Weak`s).
    #[must_use]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        match (self.inner, other.inner) {
            (None, None) => true,
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }
}

impl<T: ?Sized> Clone for Weak<T> {
    #[inline]
    fn clone(&self) -> Weak<T> {
        if let Some(inner) = self.counts() {
            let old_size = inner.weak.fetch_add(1, Relaxed);
            if old_size > MAX_REFCOUNT {
                abort_refcount_overflow();
            }
        }
        Weak {
            inner: self.inner,
            data: self.data,
            alloc: self.alloc,
        }
    }
}

impl<T: ?Sized> Drop for Weak<T> {
    fn drop(&mut self) {
        let Some(inner_ptr) = self.inner else { return };
        // SAFETY: the allocation is kept alive by this weak reference.
        let weak = unsafe { &*ptr::addr_of!((*inner_ptr.as_ptr()).weak) };

        if weak.fetch_sub(1, AcqRel) == 1 {
            // SAFETY: this was the last weak reference.
            unsafe { dealloc_inner(inner_ptr, self.alloc) };
        }
    }
}

impl<T: ?Sized> Unpin for Weak<T> {}
