//! Fallible port of `alloc::rc` from Rust 1.99.0.
//!
//! The reference-counting algorithms and unsafe invariants follow the standard
//! library. The generic allocator parameter is replaced by this crate's
//! concrete, size-only [`Alloc`], and every operation that can allocate returns
//! [`ReserveError`].
//!
//! # API deviations from `std`
//!
//! * Constructors take an explicit allocator and are fallible:
//!   [`Rc::new_in`], [`Rc::<[T]>::from_slice_in`],
//!   [`Rc::<[T]>::from_array_in`], [`Rc::<[T]>::from_vec_in`],
//!   [`Rc::<[T]>::from_iter_in`], [`Rc::<str>::from_str_in`], and friends.
//!   There is no `Rc::new`.
//! * Allocating trait implementations (`From`, `Default`, `FromIterator`) are
//!   not provided; their fallible inherent counterparts are listed above.
//! * [`Rc::make_mut`] is fallible and returns `Result<&mut T, ReserveError>`.
//!   The chosen name is `make_mut` (not `make_mut_in`/`try_make_mut`): the
//!   crate keeps the standard name and does not use a `try_` prefix. It takes
//!   no allocator argument because the `Rc` already stores one.
//! * Unsize coercion (`CoerceUnsized`/`Unsize`) is unstable in Rust, so
//!   `Rc<[T; N]> -> Rc<[T]>` and `Rc<T> -> Rc<dyn Trait>` coercions are not
//!   available. Build unsized values directly with the constructors above and
//!   use [`Rc::<[T]>::into_array`] / `TryFrom` for the array round-trip.
//! * Non-allocating trait implementations (`Clone`, `Deref`, `PartialEq`,
//!   `Eq`, `PartialOrd`, `Ord`, `Hash`, `Display`, `Debug`, `Pointer`,
//!   `Borrow`, `AsRef`, `TryFrom<Rc<[T]>>`) are ported unchanged.
//!
//! # Panic freedom
//!
//! No safe operation in this module panics. In particular:
//!
//! * [`Weak::as_ptr`] returns a dangling sentinel instead of panicking for the
//!   empty `Weak` produced by [`Weak::new_in`].
//! * Reference-count overflow in [`Rc::clone`](Clone::clone) or
//!   [`Rc::downgrade`] aborts the process through `libc::abort()` rather than
//!   panicking. This matches `std`, where exceeding the reference-count limit
//!   calls `abort`; aborting cannot unwind and leaves no partially-updated
//!   count behind. The only remaining `debug_assert!`s check internal
//!   invariants that cannot be violated through the safe API.
//!
//! `RcInner` is called `RcBox` here, matching the historical standard-library
//! name, and is kept private.

use core::borrow;
use core::cell::Cell;
use core::cmp::Ordering;
use core::ffi::c_void;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::marker::PhantomData;
use core::mem::{self, ManuallyDrop, MaybeUninit};
use core::mem::{align_of, size_of};
use core::num::NonZeroUsize;
use core::ops::Deref;
use core::ptr::{self, NonNull, addr_of, addr_of_mut};

use crate::alloc::Alloc;
use crate::raw_vec::ReserveError;
use crate::vec::Vec;

/// Bytes reserved in front of every `RcBox` allocation to store the base
/// pointer returned by the allocator.
///
/// The crate's [`Alloc`] can only deallocate by pointer (there is no layout
/// argument), and over-aligned allocations must be shifted, so every `RcBox`
/// records its allocator base pointer immediately before itself. This makes
/// deallocation independent of the pointee's size and alignment.
const BASE_HEADER: usize = size_of::<*mut c_void>();

/// The two reference-count cells at the start of every `RcBox`.
const RC_CELLS: usize = 2 * size_of::<usize>();

/// A `usize` slot immediately in front of the value field.
const VALUE_OFFSET_SLOT: usize = size_of::<usize>();

/// `RcBox` is at least 2-aligned (`usize` is only 1-aligned on AVR).
const MIN_RC_ALIGN: usize = 2;

/// The heap layout of an `RcBox<T>`.
///
/// This mirrors `RcInner<T>` from the standard library:
///
/// ```text
/// #[repr(C, align(2))]
/// struct RcBox<T: ?Sized> {
///     strong: Cell<usize>,
///     weak: Cell<usize>,
///     value_offset_slot: usize,
///     value: T,
/// }
/// ```
///
/// The extra `value_offset_slot` reserves the eight bytes immediately before
/// `value`. For values aligned to at most eight bytes the slot *is* the field;
/// for more-aligned values the slot lands in the padding between the field and
/// `value`. Writing the value offset there lets [`Rc::from_raw_in`] recover the
/// start of the `RcBox` from a data pointer without needing the unstable
/// `align_of_val_raw` or creating a reference to a possibly-dropped value.
#[repr(C, align(2))]
struct RcBox<T: ?Sized> {
    strong: Cell<usize>,
    weak: Cell<usize>,
    #[allow(dead_code)]
    value_offset_slot: usize,
    value: T,
}

#[derive(Clone, Copy)]
struct RcLayout {
    /// Size of the complete `RcBox<T>` (including tail padding).
    size: usize,
    /// Alignment of the complete `RcBox<T>`.
    align: usize,
    /// Offset of `value` from the start of the `RcBox<T>`.
    value_offset: usize,
}

fn capacity_overflow() -> ReserveError {
    ReserveError::CapacityOverflow
}

/// Terminates the process on reference-count overflow.
///
/// `Clone`/`downgrade` cannot report an error, and allowing the count to wrap
/// would free the allocation while references are still alive. Aborting is the
/// standard library's response and, unlike a panic, cannot unwind through user
/// code while a count is in an inconsistent state. `core::intrinsics::abort`
/// is unstable, so use the C entry point directly.
#[cold]
#[inline(never)]
fn abort_refcount_overflow() -> ! {
    unsafe { libc::abort() }
}

/// Rounds `n` up to a multiple of `align`, returning `None` on overflow.
fn align_up(n: usize, align: usize) -> Option<usize> {
    debug_assert!(align.is_power_of_two());
    n.checked_add(align - 1).map(|v| v & !(align - 1))
}

fn rc_layout(value_size: usize, value_align: usize) -> Result<RcLayout, ReserveError> {
    debug_assert!(value_align.is_power_of_two());

    let align = value_align.max(size_of::<usize>()).max(MIN_RC_ALIGN);
    let value_offset = align_up(
        RC_CELLS
            .checked_add(VALUE_OFFSET_SLOT)
            .ok_or_else(capacity_overflow)?,
        value_align,
    )
    .ok_or_else(capacity_overflow)?;
    let unrounded = value_offset
        .checked_add(value_size)
        .ok_or_else(capacity_overflow)?;
    let size = align_up(unrounded, align).ok_or_else(capacity_overflow)?;

    Ok(RcLayout {
        size,
        align,
        value_offset,
    })
}

/// A single-threaded reference-counting pointer.
///
/// See the module-level documentation in the crate root for the ported API and its
/// deviations from `std`.
pub struct Rc<T: ?Sized> {
    ptr: NonNull<RcBox<T>>,
    phantom: PhantomData<RcBox<T>>,
    alloc: Alloc,
}

/// A weak (non-owning) pointer to an `Rc` allocation.
pub struct Weak<T: ?Sized> {
    // `usize::MAX` is the dangling sentinel for `Weak::new_in`. A real `RcBox`
    // is at least 2-aligned, so this address can never be a real allocation.
    ptr: NonNull<RcBox<T>>,
    alloc: Alloc,
}

impl<T: ?Sized> Rc<T> {
    #[inline]
    fn inner(&self) -> &RcBox<T> {
        // SAFETY: while this `Rc` is alive the pointer is valid.
        unsafe { self.ptr.as_ref() }
    }

    #[inline]
    unsafe fn from_inner_in(ptr: NonNull<RcBox<T>>, alloc: Alloc) -> Self {
        Self {
            ptr,
            phantom: PhantomData,
            alloc,
        }
    }

    #[inline]
    unsafe fn from_ptr_in(ptr: *mut RcBox<T>, alloc: Alloc) -> Self {
        // SAFETY: the caller guarantees `ptr` is non-null.
        unsafe { Self::from_inner_in(NonNull::new_unchecked(ptr), alloc) }
    }

    #[inline]
    fn into_inner_with_allocator(this: Self) -> (NonNull<RcBox<T>>, Alloc) {
        let this = ManuallyDrop::new(this);
        (this.ptr, this.alloc)
    }

    /// Allocates an `RcBox<T>` for a value of the given size/alignment.
    ///
    /// `mem_to_rc_box` receives the data address of the (not yet initialized)
    /// `RcBox` and must attach the pointer metadata for `T`.
    unsafe fn allocate_for(
        value_size: usize,
        value_align: usize,
        alloc: Alloc,
        mem_to_rc_box: impl FnOnce(*mut u8) -> *mut RcBox<T>,
    ) -> Result<NonNull<RcBox<T>>, ReserveError> {
        let layout = rc_layout(value_size, value_align)?;

        // Reserve the base-pointer header and enough room to align the
        // `RcBox` inside the allocation.
        let total = BASE_HEADER
            .checked_add(layout.align - 1)
            .and_then(|n| n.checked_add(layout.size))
            .ok_or_else(capacity_overflow)?;
        if total > isize::MAX as usize {
            return Err(capacity_overflow());
        }

        // SAFETY: `total` is non-zero.
        let base = unsafe { alloc.alloc(total) };
        if base.is_null() {
            return Err(ReserveError::AllocationFailed);
        }

        // Align by pointer arithmetic so the resulting pointer keeps the
        // provenance of `base`. `total` already reserves `align - 1` bytes of
        // slack for this step.
        // SAFETY: `base` points to at least `total` bytes and `BASE_HEADER`
        // is smaller than `total`.
        let start = unsafe { base.cast::<u8>().add(BASE_HEADER) };
        let misalign = (start as usize) & (layout.align - 1);
        let padding = (layout.align - misalign) & (layout.align - 1);
        // SAFETY: the allocation has `layout.size() + padding` bytes after
        // `start`, and `padding < layout.align`.
        let rc_thin = unsafe { start.add(padding) };
        // SAFETY: the allocation is large enough for the header, and the
        // `RcBox` header fields all live in the first three words.
        unsafe {
            ptr::write_unaligned(rc_thin.sub(BASE_HEADER).cast::<*mut c_void>(), base);

            let counts = rc_thin.cast::<RcBox<()>>();
            ptr::write(addr_of_mut!((*counts).strong), Cell::new(1));
            ptr::write(addr_of_mut!((*counts).weak), Cell::new(1));
            ptr::write(
                addr_of_mut!((*counts).value_offset_slot),
                layout.value_offset,
            );

            // Also write the offset in the slot immediately before `value`.
            // For over-aligned values this is padding rather than the field.
            ptr::write_unaligned(
                rc_thin
                    .add(layout.value_offset - VALUE_OFFSET_SLOT)
                    .cast::<usize>(),
                layout.value_offset,
            );
        }

        let rc = mem_to_rc_box(rc_thin);
        // SAFETY: allocation succeeded and `rc` is non-null.
        Ok(unsafe { NonNull::new_unchecked(rc) })
    }

    // Non-inlined part of `drop`.
    #[inline(never)]
    unsafe fn drop_slow(&mut self) {
        // Reconstruct the implicit weak reference and let its destructor free
        // the allocation after the value has been dropped. This also frees the
        // allocation if the value's destructor panics.
        let _weak = Weak {
            ptr: self.ptr,
            alloc: self.alloc,
        };

        // SAFETY: this is the last strong reference, so the value is valid.
        unsafe {
            ptr::drop_in_place(addr_of_mut!((*self.ptr.as_ptr()).value));
        }
    }

    /// Returns the number of weak pointers, excluding the implicit one owned by
    /// the strong pointers.
    #[inline]
    pub fn weak_count(this: &Self) -> usize {
        this.inner().weak() - 1
    }

    /// Returns the number of strong pointers.
    #[inline]
    pub fn strong_count(this: &Self) -> usize {
        this.inner().strong()
    }

    #[inline]
    fn is_unique(this: &Self) -> bool {
        Rc::weak_count(this) == 0 && Rc::strong_count(this) == 1
    }

    /// Returns a mutable reference into `this` if there are no other `Rc` or
    /// `Weak` pointers to the allocation.
    #[inline]
    pub fn get_mut(this: &mut Self) -> Option<&mut T> {
        if Rc::is_unique(this) {
            // SAFETY: uniqueness was just checked.
            unsafe { Some(Rc::get_mut_unchecked(this)) }
        } else {
            None
        }
    }

    /// Returns a mutable reference into `this` without checking uniqueness.
    ///
    /// # Safety
    ///
    /// If any other `Rc` or `Weak` pointers to the same allocation exist, they
    /// must not be dereferenced or have active borrows for the duration of the
    /// returned borrow, and their inner type must be exactly the same as this
    /// one.
    #[inline]
    pub unsafe fn get_mut_unchecked(this: &mut Self) -> &mut T {
        // Do not create a reference covering the count fields: `Weak` accesses
        // them independently.
        // SAFETY: guaranteed by the caller.
        unsafe { &mut (*this.ptr.as_ptr()).value }
    }

    /// Returns the allocator used by this `Rc`.
    #[inline]
    pub fn allocator(this: &Self) -> Alloc {
        this.alloc
    }

    /// Provides a raw pointer to the value.
    #[inline]
    pub fn as_ptr(this: &Self) -> *const T {
        let ptr: *mut RcBox<T> = NonNull::as_ptr(this.ptr);
        // SAFETY: this `Rc` keeps the allocation alive. Raw pointer
        // manipulation preserves provenance for `get_mut` after `from_raw`.
        unsafe { addr_of_mut!((*ptr).value) as *const T }
    }

    /// Consumes the `Rc`, returning the wrapped pointer.
    #[must_use = "losing the pointer will leak memory"]
    pub fn into_raw(this: Self) -> *const T {
        let this = ManuallyDrop::new(this);
        Self::as_ptr(&this)
    }

    /// Consumes the `Rc`, returning the wrapped pointer and allocator.
    #[must_use = "losing the pointer will leak memory"]
    pub fn into_raw_with_allocator(this: Self) -> (*const T, Alloc) {
        let this = ManuallyDrop::new(this);
        let ptr = Self::as_ptr(&this);
        (ptr, this.alloc)
    }

    /// Constructs an `Rc<T>` from a raw pointer.
    ///
    /// # Safety
    ///
    /// See `Rc::from_raw` in the standard library.
    pub unsafe fn from_raw(ptr: *const T) -> Self {
        // SAFETY: guaranteed by the caller.
        unsafe { Self::from_raw_in(ptr, Alloc::SYSTEM) }
    }

    /// Constructs an `Rc<T>` from a raw pointer and allocator.
    ///
    /// # Safety
    ///
    /// See `Rc::from_raw_in` in the standard library.
    pub unsafe fn from_raw_in(ptr: *const T, alloc: Alloc) -> Self {
        // SAFETY: guaranteed by the caller.
        let offset = unsafe { value_offset_of(ptr) };
        // `byte_sub` keeps the pointer metadata intact.
        let rc = unsafe { ptr.byte_sub(offset) as *mut RcBox<T> };
        // SAFETY: we recovered the original `RcBox` pointer.
        unsafe { Self::from_ptr_in(rc, alloc) }
    }

    /// Increments the strong reference count.
    ///
    /// # Safety
    ///
    /// The pointer must have come from `Rc::into_raw`/`into_raw_with_allocator`
    /// and the associated `Rc` must still be valid.
    pub unsafe fn increment_strong_count(ptr: *const T) {
        // SAFETY: guaranteed by the caller.
        unsafe { Self::increment_strong_count_in(ptr, Alloc::SYSTEM) }
    }

    /// Decrements the strong reference count.
    ///
    /// # Safety
    ///
    /// The pointer must have come from `Rc::into_raw`/`into_raw_with_allocator`
    /// and the associated `Rc` must still have at least one strong reference.
    pub unsafe fn decrement_strong_count(ptr: *const T) {
        // SAFETY: guaranteed by the caller.
        unsafe { Self::decrement_strong_count_in(ptr, Alloc::SYSTEM) }
    }

    /// Increments the strong reference count of the allocation behind `ptr`.
    ///
    /// # Safety
    ///
    /// See [`Rc::increment_strong_count`].
    pub unsafe fn increment_strong_count_in(ptr: *const T, alloc: Alloc) {
        // Wrap in `ManuallyDrop` so neither the temporary `Rc` nor the
        // incremented count is released.
        let rc = ManuallyDrop::new(unsafe { Rc::from_raw_in(ptr, alloc) });
        rc.inner().inc_strong();
    }

    /// Decrements the strong reference count of the allocation behind `ptr`.
    ///
    /// # Safety
    ///
    /// See [`Rc::decrement_strong_count`].
    pub unsafe fn decrement_strong_count_in(ptr: *const T, alloc: Alloc) {
        // SAFETY: guaranteed by the caller.
        unsafe { drop(Rc::from_raw_in(ptr, alloc)) }
    }

    /// Returns `true` if two `Rc`s point to the same allocation.
    #[inline]
    pub fn ptr_eq(this: &Self, other: &Self) -> bool {
        ptr::addr_eq(this.ptr.as_ptr(), other.ptr.as_ptr())
    }

    /// Creates a new `Weak` pointer to this allocation.
    #[must_use = "this returns a new `Weak` pointer, without modifying the original `Rc`"]
    pub fn downgrade(this: &Self) -> Weak<T> {
        this.inner().inc_weak();
        debug_assert!(!is_dangling(this.ptr.as_ptr()));
        Weak {
            ptr: this.ptr,
            alloc: this.alloc,
        }
    }

    /// Shared implementation of the fallible clone-on-write `make_mut`.
    fn make_mut_impl<C, M>(
        this: &mut Self,
        value_size: usize,
        value_align: usize,
        clone: C,
        mem_to_rc_box: M,
    ) -> Result<&mut T, ReserveError>
    where
        C: FnOnce(&T, Alloc) -> Result<Rc<T>, ReserveError>,
        M: FnOnce(*mut u8) -> *mut RcBox<T>,
    {
        let alloc = this.alloc;

        if Rc::strong_count(this) != 1 {
            // There are other strong references; clone the value into a fresh
            // allocation. On failure `this` is left untouched.
            *this = clone(&**this, alloc)?;
        } else if Rc::weak_count(this) != 0 {
            // We are the only strong reference, so the value can be moved into
            // a fresh allocation and the weak references detached. Allocate
            // first so an allocation failure leaves `this` unchanged.
            let new_ptr =
                unsafe { Rc::<T>::allocate_for(value_size, value_align, alloc, mem_to_rc_box) }?;

            // SAFETY: the value is valid; the new allocation is large enough.
            unsafe {
                let src = addr_of!((*this.ptr.as_ptr()).value).cast::<u8>();
                let dst = addr_of_mut!((*new_ptr.as_ptr()).value).cast::<u8>();
                ptr::copy_nonoverlapping(src, dst, value_size);

                // The data is now owned by the new `Rc`.
                this.inner().dec_strong();
                // Drop the implicit strong-weak reference; any remaining weak
                // references will free the old allocation.
                this.inner().dec_weak();

                ptr::write(this, Rc::from_inner_in(new_ptr, alloc));
            }
        }

        // SAFETY: at this point the strong count is 1 and `this` is mutable, so
        // this is the only reference to the value.
        Ok(unsafe { &mut this.ptr.as_mut().value })
    }
}

impl<T> Rc<T> {
    /// Constructs a new `Rc<T>` using `alloc`.
    ///
    /// This replaces `Rc::new` and is fallible because it allocates.
    pub fn new_in(value: T, alloc: Alloc) -> Result<Self, ReserveError> {
        // SAFETY: we write the value immediately after allocating its storage.
        unsafe {
            let ptr = Self::allocate_for(size_of::<T>(), align_of::<T>(), alloc, |p| {
                p.cast::<RcBox<T>>()
            })?;
            ptr::write(addr_of_mut!((*ptr.as_ptr()).value), value);
            Ok(Self::from_inner_in(ptr, alloc))
        }
    }

    /// Constructs a new `Rc<T>` with uninitialized contents.
    pub fn new_uninit_in(alloc: Alloc) -> Result<Rc<MaybeUninit<T>>, ReserveError> {
        // SAFETY: uninitialized storage is exactly what is requested.
        unsafe {
            let ptr =
                Rc::<MaybeUninit<T>>::allocate_for(size_of::<T>(), align_of::<T>(), alloc, |p| {
                    p.cast::<RcBox<MaybeUninit<T>>>()
                })?;
            Ok(Rc::from_inner_in(ptr, alloc))
        }
    }

    /// Constructs a new `Rc<T>` with contents zero-initialized as
    /// `MaybeUninit<T>` bytes.
    pub fn new_zeroed_in(alloc: Alloc) -> Result<Rc<MaybeUninit<T>>, ReserveError> {
        // SAFETY: the value bytes are entirely within the allocation.
        unsafe {
            let ptr =
                Rc::<MaybeUninit<T>>::allocate_for(size_of::<T>(), align_of::<T>(), alloc, |p| {
                    p.cast::<RcBox<MaybeUninit<T>>>()
                })?;
            ptr::write_bytes(
                addr_of_mut!((*ptr.as_ptr()).value).cast::<u8>(),
                0,
                size_of::<T>(),
            );
            Ok(Rc::from_inner_in(ptr, alloc))
        }
    }

    /// Constructs a new `Rc<T>` while providing a `Weak<T>` for self-referential
    /// values.
    ///
    /// This is the fallible counterpart of `Rc::new_cyclic_in`. If `data_fn`
    /// panics, the allocation is released before unwinding.
    pub fn new_cyclic_in<F>(data_fn: F, alloc: Alloc) -> Result<Self, ReserveError>
    where
        F: FnOnce(&Weak<T>) -> T,
    {
        // SAFETY: the value is written before it can be observed by any
        // successful strong reference.
        unsafe {
            let ptr = Self::allocate_for(size_of::<T>(), align_of::<T>(), alloc, |p| {
                p.cast::<RcBox<T>>()
            })?;

            // No strong references exist until `data_fn` returns.
            (*ptr.as_ptr()).strong.set(0);

            // This `Weak` owns the implicit weak reference. If `data_fn` panics
            // it is dropped, which deallocates the allocation.
            let weak = Weak { ptr, alloc };
            let data = data_fn(&weak);

            ptr::write(addr_of_mut!((*ptr.as_ptr()).value), data);
            (*ptr.as_ptr()).strong.set(1);

            // Strong references collectively own the implicit weak reference.
            mem::forget(weak);

            Ok(Self::from_inner_in(ptr, alloc))
        }
    }

    /// Returns the value if there is exactly one strong reference.
    #[inline]
    pub fn try_unwrap(this: Self) -> Result<T, Self> {
        if Rc::strong_count(&this) == 1 {
            let this = ManuallyDrop::new(this);

            // SAFETY: we have the only strong reference, so moving the value
            // out is sound.
            let val: T = unsafe { ptr::read(addr_of!((*this.ptr.as_ptr()).value)) };

            // SAFETY: mark the allocation as having no strong references and
            // drop the implicit weak reference.
            this.inner().dec_strong();
            let _weak = Weak {
                ptr: this.ptr,
                alloc: this.alloc,
            };

            Ok(val)
        } else {
            Err(this)
        }
    }

    /// Returns the value if there is exactly one strong reference, otherwise
    /// drops the `Rc` and returns `None`.
    #[inline]
    pub fn into_inner(this: Self) -> Option<T> {
        Rc::try_unwrap(this).ok()
    }

    /// If there is only one strong reference, unwraps the value; otherwise
    /// clones it.
    #[inline]
    pub fn unwrap_or_clone(this: Self) -> T
    where
        T: Clone,
    {
        Rc::try_unwrap(this).unwrap_or_else(|rc| (*rc).clone())
    }
}

/// Clone-on-write support for [`Rc::make_mut`].
///
/// This trait fills the role of the unstable `CloneToUninit` used by `std`.
/// It is private; all `T: Clone` values, `[T]` slices, and `str` implement it.
trait RcMakeMut {
    fn value_size(&self) -> Result<usize, ReserveError>;
    fn value_align(&self) -> usize;
    fn metadata(&self) -> usize;
    fn clone_in(&self, alloc: Alloc) -> Result<Rc<Self>, ReserveError>;
    fn rc_box_from_thin(thin: *mut u8, metadata: usize) -> *mut RcBox<Self>;
}

impl<T: Clone> RcMakeMut for T {
    fn value_size(&self) -> Result<usize, ReserveError> {
        Ok(size_of::<T>())
    }

    fn value_align(&self) -> usize {
        align_of::<T>()
    }

    fn metadata(&self) -> usize {
        0
    }

    fn clone_in(&self, alloc: Alloc) -> Result<Rc<Self>, ReserveError> {
        Rc::new_in(self.clone(), alloc)
    }

    fn rc_box_from_thin(thin: *mut u8, _metadata: usize) -> *mut RcBox<Self> {
        thin.cast()
    }
}

impl<T: Clone> RcMakeMut for [T] {
    fn value_size(&self) -> Result<usize, ReserveError> {
        self.len()
            .checked_mul(size_of::<T>())
            .ok_or_else(capacity_overflow)
    }

    fn value_align(&self) -> usize {
        align_of::<T>()
    }

    fn metadata(&self) -> usize {
        self.len()
    }

    fn clone_in(&self, alloc: Alloc) -> Result<Rc<Self>, ReserveError> {
        Rc::<[T]>::from_slice_in(self, alloc)
    }

    fn rc_box_from_thin(thin: *mut u8, metadata: usize) -> *mut RcBox<Self> {
        slice_rc_ptr::<T>(thin, metadata)
    }
}

impl RcMakeMut for str {
    fn value_size(&self) -> Result<usize, ReserveError> {
        Ok(self.len())
    }

    fn value_align(&self) -> usize {
        1
    }

    fn metadata(&self) -> usize {
        self.len()
    }

    fn clone_in(&self, alloc: Alloc) -> Result<Rc<Self>, ReserveError> {
        Rc::<str>::from_str_in(self, alloc)
    }

    fn rc_box_from_thin(thin: *mut u8, metadata: usize) -> *mut RcBox<Self> {
        str_rc_ptr(thin, metadata)
    }
}

#[allow(private_bounds)]
impl<T: ?Sized + RcMakeMut> Rc<T> {
    /// Makes a mutable reference into `this`, cloning the value if necessary.
    ///
    /// Unlike `std`, this operation may allocate and therefore returns
    /// [`ReserveError`] on failure. On failure `this` is left unchanged.
    pub fn make_mut(this: &mut Self) -> Result<&mut T, ReserveError> {
        let value_size = (**this).value_size()?;
        let value_align = (**this).value_align();
        let metadata = (**this).metadata();

        Self::make_mut_impl(
            this,
            value_size,
            value_align,
            |value, alloc| value.clone_in(alloc),
            |thin| T::rc_box_from_thin(thin, metadata),
        )
    }
}

impl<T> Rc<[T]> {
    /// Constructs an `Rc<[T]>` by cloning a slice into a new allocation.
    ///
    /// This is the fallible counterpart of `From<&[T]> for Rc<[T]>`.
    pub fn from_slice_in(slice: &[T], alloc: Alloc) -> Result<Self, ReserveError>
    where
        T: Clone,
    {
        let len = slice.len();
        let value_size = len
            .checked_mul(size_of::<T>())
            .ok_or_else(capacity_overflow)?;

        // SAFETY: the allocation has room for `len` values.
        unsafe {
            let ptr = Self::allocate_for(value_size, align_of::<T>(), alloc, |p| {
                slice_rc_ptr::<T>(p, len)
            })?;

            let mut guard = SliceInitGuard {
                ptr,
                init: 0,
                alloc,
            };
            let dst = addr_of_mut!((*ptr.as_ptr()).value).cast::<T>();

            for (i, item) in slice.iter().enumerate() {
                ptr::write(dst.add(i), item.clone());
                guard.init += 1;
            }

            // All elements are initialized; the `Rc` now owns the allocation.
            mem::forget(guard);
            Ok(Self::from_inner_in(ptr, alloc))
        }
    }

    /// Constructs an `Rc<[T]>` by moving an array into a fresh allocation.
    ///
    /// This is the fallible counterpart of `From<[T; N]> for Rc<[T]>`.
    pub fn from_array_in<const N: usize>(
        value: [T; N],
        alloc: Alloc,
    ) -> Result<Self, ReserveError> {
        let value_size = N
            .checked_mul(size_of::<T>())
            .ok_or_else(capacity_overflow)?;

        // SAFETY: the allocation has room for `N` values.
        unsafe {
            let ptr = Self::allocate_for(value_size, align_of::<T>(), alloc, |p| {
                slice_rc_ptr::<T>(p, N)
            })?;

            let value = ManuallyDrop::new(value);
            let dst = addr_of_mut!((*ptr.as_ptr()).value).cast::<T>();
            ptr::copy_nonoverlapping(value.as_ptr(), dst, N);

            Ok(Self::from_inner_in(ptr, alloc))
        }
    }

    /// Constructs an `Rc<[T]>` by moving the elements of a `Vec<T>`.
    ///
    /// The vector's own allocation is released after the elements have been
    /// moved. The new `Rc` uses `alloc`.
    pub fn from_vec_in(value: Vec<T>, alloc: Alloc) -> Result<Self, ReserveError> {
        let len = value.len();
        let value_size = len
            .checked_mul(size_of::<T>())
            .ok_or_else(capacity_overflow)?;

        // Allocate first so an allocation failure simply drops `value`.
        // SAFETY: the allocation has room for `len` values.
        let ptr = unsafe {
            Self::allocate_for(value_size, align_of::<T>(), alloc, |p| {
                slice_rc_ptr::<T>(p, len)
            })?
        };

        // SAFETY: we move the vector's elements into the new allocation and
        // then free the old buffer without dropping them.
        unsafe {
            let (vec_ptr, vec_len, vec_cap, vec_alloc) = value.into_raw_parts_in();
            debug_assert_eq!(vec_len, len);

            let dst = addr_of_mut!((*ptr.as_ptr()).value).cast::<T>();
            ptr::copy_nonoverlapping(vec_ptr, dst, len);

            drop(Vec::<T>::from_raw_parts_in(vec_ptr, 0, vec_cap, vec_alloc));
            Ok(Self::from_inner_in(ptr, alloc))
        }
    }

    /// Collects an iterator into an `Rc<[T]>`.
    ///
    /// This is the fallible counterpart of `FromIterator<T> for Rc<[T]>`. It
    /// collects through [`Vec`] first, so no nightly `TrustedLen`
    /// specialization is used.
    pub fn from_iter_in<I>(iter: I, alloc: Alloc) -> Result<Self, ReserveError>
    where
        I: IntoIterator<Item = T>,
    {
        let vec = Vec::from_iter_in(iter, alloc)?;
        Self::from_vec_in(vec, alloc)
    }

    /// Constructs a reference-counted slice with uninitialized contents.
    pub fn new_uninit_slice_in(
        len: usize,
        alloc: Alloc,
    ) -> Result<Rc<[MaybeUninit<T>]>, ReserveError> {
        let value_size = len
            .checked_mul(size_of::<T>())
            .ok_or_else(capacity_overflow)?;

        // SAFETY: the allocation has room for `len` uninitialized values.
        unsafe {
            let ptr =
                Rc::<[MaybeUninit<T>]>::allocate_for(value_size, align_of::<T>(), alloc, |p| {
                    slice_rc_ptr::<MaybeUninit<T>>(p, len)
                })?;
            Ok(Rc::from_inner_in(ptr, alloc))
        }
    }

    /// Constructs a zero-filled reference-counted slice.
    pub fn new_zeroed_slice_in(
        len: usize,
        alloc: Alloc,
    ) -> Result<Rc<[MaybeUninit<T>]>, ReserveError> {
        let value_size = len
            .checked_mul(size_of::<T>())
            .ok_or_else(capacity_overflow)?;

        // SAFETY: the value bytes are entirely within the allocation.
        unsafe {
            let ptr =
                Rc::<[MaybeUninit<T>]>::allocate_for(value_size, align_of::<T>(), alloc, |p| {
                    slice_rc_ptr::<MaybeUninit<T>>(p, len)
                })?;
            ptr::write_bytes(
                addr_of_mut!((*ptr.as_ptr()).value).cast::<u8>(),
                0,
                value_size,
            );
            Ok(Rc::from_inner_in(ptr, alloc))
        }
    }

    /// Converts the reference-counted slice into a reference-counted array
    /// without reallocating.
    ///
    /// Returns the original `Rc<[T]>` if its length is not `N`.
    pub fn into_array<const N: usize>(self) -> Result<Rc<[T; N]>, Self> {
        if self.len() == N {
            let (ptr, alloc) = Self::into_raw_with_allocator(self);
            let ptr = ptr.cast::<T>() as *const [T; N];
            // SAFETY: the slice and array have identical layout, and `ptr`
            // still owns the allocation.
            Ok(unsafe { Rc::from_raw_in(ptr, alloc) })
        } else {
            Err(self)
        }
    }
}

impl Rc<str> {
    /// Constructs an `Rc<str>` by copying a string slice.
    ///
    /// This is the fallible counterpart of `From<&str> for Rc<str>`.
    pub fn from_str_in(value: &str, alloc: Alloc) -> Result<Self, ReserveError> {
        let len = value.len();

        // SAFETY: the allocation has room for `len` bytes.
        unsafe {
            let ptr = Self::allocate_for(len, 1, alloc, |p| str_rc_ptr(p, len))?;
            ptr::copy_nonoverlapping(
                value.as_ptr(),
                addr_of_mut!((*ptr.as_ptr()).value).cast::<u8>(),
                len,
            );
            Ok(Self::from_inner_in(ptr, alloc))
        }
    }
}

impl<T> Rc<MaybeUninit<T>> {
    /// Converts to `Rc<T>`.
    ///
    /// # Safety
    ///
    /// The value must be fully initialized.
    pub unsafe fn assume_init(self) -> Rc<T> {
        let (ptr, alloc) = Rc::into_inner_with_allocator(self);
        // SAFETY: guaranteed by the caller; the layout is unchanged.
        unsafe { Rc::from_inner_in(ptr.cast(), alloc) }
    }
}

impl<T> Rc<[MaybeUninit<T>]> {
    /// Converts to `Rc<[T]>`.
    ///
    /// # Safety
    ///
    /// All elements must be fully initialized.
    pub unsafe fn assume_init(self) -> Rc<[T]> {
        let (ptr, alloc) = Rc::into_inner_with_allocator(self);
        // SAFETY: guaranteed by the caller; the metadata is unchanged.
        unsafe {
            Rc::from_inner_in(
                NonNull::new_unchecked(ptr.as_ptr() as *mut RcBox<[T]>),
                alloc,
            )
        }
    }
}

/// Drop guard used while cloning a slice into a fresh `RcBox`.
struct SliceInitGuard<T> {
    ptr: NonNull<RcBox<[T]>>,
    init: usize,
    alloc: Alloc,
}

impl<T> Drop for SliceInitGuard<T> {
    fn drop(&mut self) {
        // SAFETY: `init` elements have been initialized; the allocation is
        // still owned by the guard.
        unsafe {
            let value = addr_of_mut!((*self.ptr.as_ptr()).value).cast::<T>();
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(value, self.init));
            dealloc_rc(self.ptr, self.alloc);
        }
    }
}

impl<T: ?Sized> Deref for Rc<T> {
    type Target = T;

    #[inline(always)]
    fn deref(&self) -> &T {
        &self.inner().value
    }
}

impl<T: ?Sized> Drop for Rc<T> {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: `self` is a valid strong reference.
        unsafe {
            self.inner().dec_strong();
            if self.inner().strong() == 0 {
                self.drop_slow();
            }
        }
    }
}

impl<T: ?Sized> Clone for Rc<T> {
    /// Makes a clone of the `Rc` pointer, incrementing the strong count.
    ///
    /// Reference counting does not allocate, so this stays infallible.
    #[inline]
    fn clone(&self) -> Self {
        self.inner().inc_strong();
        // SAFETY: the pointer is valid while `self` is alive.
        unsafe { Self::from_inner_in(self.ptr, self.alloc) }
    }
}

impl<T: ?Sized + PartialEq> PartialEq for Rc<T> {
    /// Compares the inner values.
    ///
    /// Unlike `std`, stable Rust cannot specialize this for `T: Eq` to skip
    /// the comparison when both pointers are equal. The result is identical;
    /// only the comparison-count optimization is absent.
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: ?Sized + Eq> Eq for Rc<T> {}

impl<T: ?Sized + PartialOrd> PartialOrd for Rc<T> {
    #[inline(always)]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        (**self).partial_cmp(&**other)
    }

    #[inline(always)]
    fn lt(&self, other: &Self) -> bool {
        **self < **other
    }

    #[inline(always)]
    fn le(&self, other: &Self) -> bool {
        **self <= **other
    }

    #[inline(always)]
    fn gt(&self, other: &Self) -> bool {
        **self > **other
    }

    #[inline(always)]
    fn ge(&self, other: &Self) -> bool {
        **self >= **other
    }
}

impl<T: ?Sized + Ord> Ord for Rc<T> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        (**self).cmp(&**other)
    }
}

impl<T: ?Sized + Hash> Hash for Rc<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl<T: ?Sized + fmt::Display> fmt::Display for Rc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for Rc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<T: ?Sized> fmt::Pointer for Rc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Pointer::fmt(&Self::as_ptr(self), f)
    }
}

impl<T: ?Sized> borrow::Borrow<T> for Rc<T> {
    fn borrow(&self) -> &T {
        self
    }
}

impl<T: ?Sized> AsRef<T> for Rc<T> {
    fn as_ref(&self) -> &T {
        self
    }
}

impl<T, const N: usize> TryFrom<Rc<[T]>> for Rc<[T; N]> {
    type Error = Rc<[T]>;

    fn try_from(slice: Rc<[T]>) -> Result<Self, Self::Error> {
        slice.into_array()
    }
}

impl From<Rc<str>> for Rc<[u8]> {
    fn from(rc: Rc<str>) -> Self {
        let len = rc.len();
        let (ptr, alloc) = Rc::into_raw_with_allocator(rc);
        let bytes = ptr::slice_from_raw_parts_mut(ptr as *mut u8, len);
        // SAFETY: `str` and `[u8]` have identical layout; ownership moves.
        unsafe { Rc::from_raw_in(bytes, alloc) }
    }
}

impl<T> Weak<T> {
    /// Constructs a new `Weak<T>` without allocating.
    ///
    /// Calling [`Weak::upgrade`] on the result always returns `None`.
    #[inline]
    #[must_use]
    pub const fn new_in(alloc: Alloc) -> Self {
        // `usize::MAX` is not a valid `RcBox` address because `RcBox` is at
        // least 2-aligned.
        Self {
            ptr: NonNull::without_provenance(NonZeroUsize::MAX),
            alloc,
        }
    }
}

impl<T: ?Sized> Weak<T> {
    /// Returns the allocator used by this `Weak`.
    #[inline]
    pub fn allocator(&self) -> Alloc {
        self.alloc
    }

    /// Returns a raw pointer to the value, or the dangling sentinel for a
    /// `Weak::new_in` pointer.
    ///
    /// The pointer is only valid while strong references exist.
    #[must_use]
    pub fn as_ptr(&self) -> *const T {
        let ptr: *mut RcBox<T> = NonNull::as_ptr(self.ptr);

        if is_dangling(ptr) {
            ptr as *const T
        } else {
            // SAFETY: if not dangling, the allocation is still held alive by
            // this weak reference.
            unsafe { addr_of_mut!((*ptr).value) as *const T }
        }
    }

    /// Consumes the `Weak`, returning the wrapped pointer.
    #[must_use = "losing the pointer will leak memory"]
    pub fn into_raw(self) -> *const T {
        ManuallyDrop::new(self).as_ptr()
    }

    /// Consumes the `Weak`, returning the wrapped pointer and allocator.
    #[must_use = "losing the pointer will leak memory"]
    pub fn into_raw_with_allocator(self) -> (*const T, Alloc) {
        let this = ManuallyDrop::new(self);
        let ptr = this.as_ptr();
        (ptr, this.alloc)
    }

    /// Constructs a `Weak<T>` from a raw pointer.
    ///
    /// # Safety
    ///
    /// See `Weak::from_raw` in the standard library.
    pub unsafe fn from_raw(ptr: *const T) -> Self {
        // SAFETY: guaranteed by the caller.
        unsafe { Self::from_raw_in(ptr, Alloc::SYSTEM) }
    }

    /// Constructs a `Weak<T>` from a raw pointer and allocator.
    ///
    /// # Safety
    ///
    /// See `Weak::from_raw_in` in the standard library.
    pub unsafe fn from_raw_in(ptr: *const T, alloc: Alloc) -> Self {
        let ptr = if is_dangling(ptr) {
            ptr as *mut RcBox<T>
        } else {
            // SAFETY: guaranteed by the caller.
            let offset = unsafe { value_offset_of(ptr) };
            // SAFETY: the pointer originated from a `Weak`.
            unsafe { ptr.byte_sub(offset) as *mut RcBox<T> }
        };

        // SAFETY: we recovered the original `RcBox` pointer (or the sentinel).
        Self {
            ptr: unsafe { NonNull::new_unchecked(ptr) },
            alloc,
        }
    }

    /// Attempts to upgrade this `Weak` to an `Rc`.
    #[must_use = "this returns a new `Rc`, without modifying the original weak pointer"]
    pub fn upgrade(&self) -> Option<Rc<T>> {
        let inner = self.inner()?;
        if inner.strong() == 0 {
            None
        } else {
            inner.inc_strong();
            // SAFETY: the strong count was non-zero, so the allocation and
            // value are alive.
            Some(unsafe { Rc::from_inner_in(self.ptr, self.alloc) })
        }
    }

    /// Returns the number of strong pointers, or zero for a dangling `Weak`.
    #[must_use]
    pub fn strong_count(&self) -> usize {
        if let Some(inner) = self.inner() {
            inner.strong()
        } else {
            0
        }
    }

    /// Returns the number of weak pointers, or zero when no strong pointers
    /// remain (or for a dangling `Weak`).
    #[must_use]
    pub fn weak_count(&self) -> usize {
        if let Some(inner) = self.inner() {
            if inner.strong() > 0 {
                inner.weak() - 1
            } else {
                0
            }
        } else {
            0
        }
    }

    #[inline]
    fn inner(&self) -> Option<WeakInner<'_>> {
        if is_dangling(self.ptr.as_ptr()) {
            None
        } else {
            // Do not create a reference covering the value: it may already be
            // dropped while weak references remain.
            // SAFETY: the allocation is kept alive by this weak reference.
            Some(unsafe {
                let ptr = self.ptr.as_ptr();
                WeakInner {
                    strong: &(*ptr).strong,
                    weak: &(*ptr).weak,
                }
            })
        }
    }

    /// Returns `true` if the two `Weak`s point to the same allocation, or both
    /// are dangling.
    #[inline]
    #[must_use]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        ptr::addr_eq(self.ptr.as_ptr(), other.ptr.as_ptr())
    }
}

impl<T: ?Sized> Drop for Weak<T> {
    fn drop(&mut self) {
        let Some(inner) = self.inner() else {
            return;
        };

        inner.dec_weak();
        // The weak count starts at 1 and only reaches zero once the strong
        // pointers have all disappeared.
        if inner.weak() == 0 {
            // SAFETY: this was the last weak reference.
            unsafe { dealloc_rc(self.ptr, self.alloc) };
        }
    }
}

impl<T: ?Sized> Clone for Weak<T> {
    /// Makes a clone of the `Weak` pointer, incrementing the weak count.
    #[inline]
    fn clone(&self) -> Self {
        if let Some(inner) = self.inner() {
            inner.inc_weak();
        }
        Self {
            ptr: self.ptr,
            alloc: self.alloc,
        }
    }
}

impl<T: ?Sized> fmt::Debug for Weak<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "(Weak)")
    }
}

/// Returns `true` for the sentinel used by `Weak::new_in`.
fn is_dangling<T: ?Sized>(ptr: *const T) -> bool {
    ptr.cast::<()>().addr() == usize::MAX
}

/// Builds a `*mut RcBox<[T]>` from the thin `RcBox` address and slice length.
///
/// `ptr::from_raw_parts` is still unstable, so use the stable slice-pointer
/// constructor as a metadata carrier and cast to the custom DST type.
fn slice_rc_ptr<T>(data: *mut u8, len: usize) -> *mut RcBox<[T]> {
    ptr::slice_from_raw_parts_mut(data.cast::<T>(), len) as *mut RcBox<[T]>
}

/// Builds a `*mut RcBox<str>` from the thin `RcBox` address and byte length.
fn str_rc_ptr(data: *mut u8, len: usize) -> *mut RcBox<str> {
    ptr::slice_from_raw_parts_mut(data, len) as *mut RcBox<str>
}

/// Reads the value offset stored immediately before a value pointer.
///
/// # Safety
///
/// `ptr` must be a value pointer previously produced by `Rc::as_ptr`/`into_raw`
/// on an `Rc` created by this crate.
unsafe fn value_offset_of<T: ?Sized>(ptr: *const T) -> usize {
    let thin = ptr.cast::<u8>();
    // SAFETY: the slot was initialized at allocation time.
    unsafe { ptr::read_unaligned(thin.sub(VALUE_OFFSET_SLOT).cast::<usize>()) }
}

/// Deallocates the allocation that owns `ptr`.
///
/// # Safety
///
/// `ptr` must point to an `RcBox` allocated by [`Rc::allocate_for`] with
/// `alloc`, and this must be the last reference.
unsafe fn dealloc_rc<T: ?Sized>(ptr: NonNull<RcBox<T>>, alloc: Alloc) {
    let thin = ptr.as_ptr() as *mut u8;
    // SAFETY: the base pointer was stored at allocation time.
    let base = unsafe { ptr::read_unaligned(thin.sub(BASE_HEADER).cast::<*mut c_void>()) };
    // SAFETY: `base` is the original allocation.
    unsafe { alloc.dealloc(base) };
}

/// Helper type that accesses only the reference counts, without making any
/// assertions about the (possibly dropped) value.
struct WeakInner<'a> {
    weak: &'a Cell<usize>,
    strong: &'a Cell<usize>,
}

impl<'a> RcInnerPtr for WeakInner<'a> {
    #[inline(always)]
    fn weak_ref(&self) -> &Cell<usize> {
        self.weak
    }

    #[inline(always)]
    fn strong_ref(&self) -> &Cell<usize> {
        self.strong
    }
}

impl<T: ?Sized> RcInnerPtr for RcBox<T> {
    #[inline(always)]
    fn weak_ref(&self) -> &Cell<usize> {
        &self.weak
    }

    #[inline(always)]
    fn strong_ref(&self) -> &Cell<usize> {
        &self.strong
    }
}

/// Reference-count operations shared by `RcBox` and `WeakInner`.
trait RcInnerPtr {
    fn weak_ref(&self) -> &Cell<usize>;
    fn strong_ref(&self) -> &Cell<usize>;

    #[inline]
    fn strong(&self) -> usize {
        self.strong_ref().get()
    }

    #[inline]
    fn inc_strong(&self) {
        let strong = self.strong();
        debug_assert!(strong != 0, "strong count must be non-zero to increment");
        let strong = strong.wrapping_add(1);
        self.strong_ref().set(strong);

        // Abort on overflow instead of dropping the value while other
        // references still exist. Aborting never unwinds, so no `Drop` can
        // observe the wrapped count.
        if strong == 0 {
            abort_refcount_overflow();
        }
    }

    #[inline]
    fn dec_strong(&self) {
        let strong = self.strong();
        debug_assert!(strong != 0, "strong count underflow");
        self.strong_ref().set(strong - 1);
    }

    #[inline]
    fn weak(&self) -> usize {
        self.weak_ref().get()
    }

    #[inline]
    fn inc_weak(&self) {
        let weak = self.weak();
        debug_assert!(weak != 0, "weak count must be non-zero to increment");
        let weak = weak.wrapping_add(1);
        self.weak_ref().set(weak);

        if weak == 0 {
            abort_refcount_overflow();
        }
    }

    #[inline]
    fn dec_weak(&self) {
        let weak = self.weak();
        debug_assert!(weak != 0, "weak count underflow");
        self.weak_ref().set(weak - 1);
    }
}
