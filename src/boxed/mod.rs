//! Fallible port of `alloc::boxed::Box` from Rust 1.99.0.
//!
//! The algorithms and layout invariants follow the standard library, adapted
//! to this crate's size-only [`Alloc`] and fallible allocation API:
//!
//! * Constructors take an [`Alloc`] and return [`ReserveError`] when the
//!   allocation fails (`Box::new_in(value, alloc)`).
//! * Allocating trait implementations (`Clone`, `From`, `FromIterator`, and
//!   `Default for Box<T>`) are replaced by inherent fallible methods
//!   (`clone_in`, `from_slice_in`, `from_iter_in`, `default_in`, ...).
//!   Non-allocating traits (`Deref`, `Debug`, `PartialEq`, `Hash`, `Borrow`,
//!   `Unpin`, `Default for Box<[T]>`/`Box<str>`, ...) are implemented
//!   normally.
//! * `Box<T>` stores the three-word [`Alloc`] inline, so it is larger than
//!   std's pointer-sized `Box`. It is still non-null and aligned.
//! * Stable Rust does not allow implementing `CoerceUnsized` for a
//!   user-defined type. Unsize coercions are therefore explicit:
//!   [`Box::into_unsized`] takes the coercion as a closure, for example
//!   `Box::into_unsized(b, |p| p as *mut dyn Trait)`.
//!
//! Allocation and deallocation go through the same over-alignment scheme as
//! the crate-internal `RawVec`, so `Box` and `Vec` can hand buffers to each
//! other.

use core::borrow::{Borrow, BorrowMut};
use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::mem::{self, MaybeUninit};
use core::ops::{Deref, DerefMut};
use core::pin::Pin;
use core::ptr::{self, NonNull};

use crate::alloc::Alloc;
use crate::raw_vec::{self, ReserveError};
use crate::vec::Vec;

mod convert;
mod iter;

pub use iter::BoxedArrayIntoIter;

/// A pointer type that uniquely owns a heap allocation of type `T`.
///
/// Construct with [`Box::new_in`] (or one of the uninitialized constructors);
/// there is no allocator-free `new`.
pub struct Box<T: ?Sized> {
    ptr: NonNull<T>,
    alloc: Alloc,
}

/// Frees a box's allocation even if dropping its contents panics.
struct DeallocGuard {
    alloc: Alloc,
    /// Pointer to the start of the value's storage.
    ptr: *mut u8,
    align: usize,
    size: usize,
}

impl Drop for DeallocGuard {
    fn drop(&mut self) {
        if self.size != 0 {
            // SAFETY: the guard is created from a live allocation made by
            // `raw_vec::allocate_raw`, and it is dropped exactly once.
            unsafe { raw_vec::deallocate_aligned(self.alloc, self.ptr, self.align) };
        }
    }
}

impl<T> Box<T> {
    /// Allocates memory in `alloc` and places `x` into it.
    ///
    /// This does not allocate if `T` is zero-sized.
    #[inline]
    pub fn new_in(x: T, alloc: Alloc) -> Result<Self, ReserveError> {
        let boxed = Self::new_uninit_in(alloc)?;
        // SAFETY: the allocation is fresh and large enough for `x`.
        unsafe {
            boxed.ptr.as_ptr().cast::<T>().write(x);
            Ok(boxed.assume_init())
        }
    }

    /// Constructs a new box with uninitialized contents in `alloc`.
    #[inline]
    pub fn new_uninit_in(alloc: Alloc) -> Result<Box<MaybeUninit<T>>, ReserveError> {
        let ptr = raw_vec::allocate_raw::<MaybeUninit<T>>(alloc, 1)?;
        // SAFETY: `ptr` is either dangling (ZST) or a valid allocation for
        // one `MaybeUninit<T>`.
        Ok(unsafe { Box::from_raw_in(ptr.as_ptr(), alloc) })
    }

    /// Constructs a new box with zeroed uninitialized contents in `alloc`.
    #[inline]
    pub fn new_zeroed_in(alloc: Alloc) -> Result<Box<MaybeUninit<T>>, ReserveError> {
        // SAFETY: zero is a valid bit pattern for `MaybeUninit<T>`.
        let ptr = unsafe { raw_vec::allocate_zeroed_raw::<MaybeUninit<T>>(alloc, 1) }?;
        // SAFETY: as in `new_uninit_in`.
        Ok(unsafe { Box::from_raw_in(ptr.as_ptr(), alloc) })
    }

    /// Constructs a new `Pin<Box<T>>`, allocating in `alloc`.
    #[inline]
    pub fn pin_in(x: T, alloc: Alloc) -> Result<Pin<Self>, ReserveError> {
        Ok(Self::into_pin(Self::new_in(x, alloc)?))
    }

    /// Converts a `Box<T>` into a `Box<[T]>` in place.
    pub fn into_boxed_slice(boxed: Self) -> Box<[T]> {
        let (raw, alloc) = Self::into_raw_with_allocator(boxed);
        let slice = ptr::slice_from_raw_parts_mut(raw, 1);
        // SAFETY: the allocation has room for exactly one `T`, and the slice
        // has the same layout as `[T; 1]`.
        unsafe { Box::from_raw_in(slice, alloc) }
    }

    /// Consumes the box, returning the wrapped value.
    #[inline]
    pub fn into_inner(boxed: Self) -> T {
        let (raw, alloc) = Self::into_raw_with_allocator(boxed);
        // SAFETY: `raw` points to an initialized `T` that is still owned by
        // this function.
        let value = unsafe { raw.read() };
        // SAFETY: the allocation is still live; `raw` is non-null.
        unsafe { raw_vec::deallocate_raw(alloc, NonNull::new_unchecked(raw)) };
        value
    }

    /// Consumes the box without consuming its allocation, returning the value
    /// and a box over the uninitialized memory where it used to live.
    pub fn take(boxed: Self) -> (T, Box<MaybeUninit<T>>) {
        let (raw, alloc) = Self::into_raw_with_allocator(boxed);
        // SAFETY: `raw` points to an initialized `T`; after reading it the
        // allocation is reinterpreted as uninitialized.
        unsafe {
            let value = raw.read();
            let uninit = Box::from_raw_in(raw.cast::<MaybeUninit<T>>(), alloc);
            (value, uninit)
        }
    }

    /// Maps the value in a box, reusing the allocation when the layouts match.
    ///
    /// This is the fallible counterpart of std's unstable `Box::map`.
    pub fn map<U>(this: Self, f: impl FnOnce(T) -> U) -> Result<Box<U>, ReserveError> {
        if mem::size_of::<T>() == mem::size_of::<U>()
            && mem::align_of::<T>() == mem::align_of::<U>()
        {
            let (value, uninit) = Box::take(this);
            let mapped = f(value);
            let (raw, alloc) = Box::into_raw_with_allocator(uninit);
            // SAFETY: the old allocation is large enough and aligned for `U`,
            // and the old value has already been moved out.
            unsafe {
                let out = raw.cast::<U>();
                out.write(mapped);
                Ok(Box::from_raw_in(out, alloc))
            }
        } else {
            let alloc = Box::allocator(&this);
            Box::<U>::new_in(f(Box::into_inner(this)), alloc)
        }
    }

    /// Reinterprets the box as an unsized `Box<U>`.
    ///
    /// The closure must perform a valid unsizing coercion (`*mut T` to
    /// `*mut U`) for the value in the box. This replaces the standard
    /// library's `CoerceUnsized` implementation, which is not implementable
    /// for user-defined types on stable Rust.
    ///
    /// ```text
    /// let b = Box::new_in(5i32, Alloc::SYSTEM).unwrap();
    /// let b: Box<dyn Any> = unsafe { Box::into_unsized(b, |p| p as *mut dyn Any) };
    /// assert_eq!(*b.downcast::<i32>().unwrap(), 5);
    /// ```
    ///
    /// This pattern is exercised by `tests/boxed.rs` (`any_move`, `raw_trait`,
    /// and `pin_coerce_unsized_box`).
    ///
    /// # Safety
    ///
    /// The closure must return a pointer with the same address and allocation
    /// as its argument, with metadata obtained from a valid unsizing coercion
    /// of that value (for example `p as *mut dyn Trait` or
    /// `p as *mut [T; 1]`). It must not change the allocation's layout in a
    /// way that makes deallocation with the original allocation invalid.
    pub unsafe fn into_unsized<U: ?Sized>(
        this: Self,
        coerce: impl FnOnce(*mut T) -> *mut U,
    ) -> Box<U> {
        let (raw, alloc) = Self::into_raw_with_allocator(this);
        let unsized_ptr = coerce(raw);
        // SAFETY: the caller guarantees that `unsized_ptr` refers to the same
        // allocation with consistent metadata.
        unsafe { Box::from_raw_in(unsized_ptr, alloc) }
    }
}

impl<T> Box<MaybeUninit<T>> {
    /// Converts to `Box<T>`.
    ///
    /// # Safety
    ///
    /// The value must be fully initialized.
    #[inline]
    pub unsafe fn assume_init(self) -> Box<T> {
        let (raw, alloc) = Box::into_raw_with_allocator(self);
        // SAFETY: `MaybeUninit<T>` has the same layout as `T`, and the caller
        // guarantees initialization.
        unsafe { Box::from_raw_in(raw.cast::<T>(), alloc) }
    }

    /// Writes `value` into the box and returns the initialized box.
    #[inline]
    pub fn write(boxed: Self, value: T) -> Box<T> {
        // SAFETY: the box is valid for writes and becomes initialized.
        unsafe {
            boxed.ptr.as_ptr().write(MaybeUninit::new(value));
            boxed.assume_init()
        }
    }
}

impl<T> Box<[MaybeUninit<T>]> {
    /// Converts to `Box<[T]>`.
    ///
    /// # Safety
    ///
    /// All elements must be fully initialized.
    #[inline]
    pub unsafe fn assume_init(self) -> Box<[T]> {
        let len = self.len();
        let (raw, alloc) = Box::into_raw_with_allocator(self);
        let ptr = raw as *mut MaybeUninit<T>;
        let slice = ptr::slice_from_raw_parts_mut(ptr.cast::<T>(), len);
        // SAFETY: `[MaybeUninit<T>]` has the same layout as `[T]`.
        unsafe { Box::from_raw_in(slice, alloc) }
    }
}

impl<T> Box<[T]> {
    /// Constructs a new boxed slice with uninitialized contents in `alloc`.
    pub fn new_uninit_slice_in(
        len: usize,
        alloc: Alloc,
    ) -> Result<Box<[MaybeUninit<T>]>, ReserveError> {
        let ptr = raw_vec::allocate_raw::<MaybeUninit<T>>(alloc, len)?;
        let slice = ptr::slice_from_raw_parts_mut(ptr.as_ptr(), len);
        // SAFETY: the allocation holds `len` uninitialized elements.
        Ok(unsafe { Box::from_raw_in(slice, alloc) })
    }

    /// Constructs a new boxed slice with zeroed contents in `alloc`.
    pub fn new_zeroed_slice_in(
        len: usize,
        alloc: Alloc,
    ) -> Result<Box<[MaybeUninit<T>]>, ReserveError> {
        // SAFETY: zero is a valid bit pattern for `MaybeUninit<T>`.
        let ptr = unsafe { raw_vec::allocate_zeroed_raw::<MaybeUninit<T>>(alloc, len) }?;
        let slice = ptr::slice_from_raw_parts_mut(ptr.as_ptr(), len);
        // SAFETY: the allocation holds `len` zeroed elements.
        Ok(unsafe { Box::from_raw_in(slice, alloc) })
    }

    /// Converts the boxed slice into a boxed array.
    ///
    /// Returns the original box in `Err` when the lengths do not match.
    pub fn into_array<const N: usize>(self) -> Result<Box<[T; N]>, Self> {
        if self.len() == N {
            let (raw, alloc) = Self::into_raw_with_allocator(self);
            // SAFETY: the slice has exactly `N` elements, so its layout is
            // the layout of `[T; N]`.
            Ok(unsafe { Box::from_raw_in(raw as *mut [T; N], alloc) })
        } else {
            Err(self)
        }
    }

    /// Consumes the boxed slice and returns a [`Vec`] with the same elements.
    ///
    /// The allocation is reused; the resulting vector's capacity equals its
    /// length.
    pub fn into_vec(self) -> Vec<T> {
        let len = self.len();
        let (raw, alloc) = Self::into_raw_with_allocator(self);
        let ptr = raw as *mut T;
        // SAFETY: the allocation holds exactly `len` initialized elements.
        unsafe { Vec::from_raw_parts_in(ptr, len, len, alloc) }
    }
}

impl<T: Clone> Box<[T]> {
    /// Clones the slice into a new box, allocating with `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError> {
        let vec = Vec::from_slice_in(self, alloc)?;
        vec.into_boxed_slice()
    }

    /// Copies `source`'s contents into `self`, allocating only when the
    /// lengths differ.
    pub fn clone_from_in(&mut self, source: &Self, alloc: Alloc) -> Result<(), ReserveError> {
        if self.len() == source.len() {
            self.clone_from_slice(source);
            Ok(())
        } else {
            *self = source.clone_in(alloc)?;
            Ok(())
        }
    }

    /// Builds a boxed slice by cloning `slice`, allocating with `alloc`.
    pub fn from_slice_in(slice: &[T], alloc: Alloc) -> Result<Self, ReserveError> {
        let vec = Vec::from_slice_in(slice, alloc)?;
        vec.into_boxed_slice()
    }

    /// Builds a boxed slice from an array, allocating with `alloc`.
    pub fn from_array_in<const N: usize>(
        array: [T; N],
        alloc: Alloc,
    ) -> Result<Self, ReserveError> {
        let boxed = Box::new_in(array, alloc)?;
        let (raw, alloc) = Box::into_raw_with_allocator(boxed);
        let slice = ptr::slice_from_raw_parts_mut(raw as *mut T, N);
        // SAFETY: the array and slice have identical layouts.
        Ok(unsafe { Box::from_raw_in(slice, alloc) })
    }

    /// Builds a boxed slice by consuming an iterator, allocating with `alloc`.
    pub fn from_iter_in<I>(iter: I, alloc: Alloc) -> Result<Self, ReserveError>
    where
        I: IntoIterator<Item = T>,
    {
        Vec::from_iter_in(iter, alloc)?.into_boxed_slice()
    }

    /// Copies the slice into a new [`Vec`], allocating with `alloc`.
    pub fn to_vec_in(&self, alloc: Alloc) -> Result<Vec<T>, ReserveError> {
        Vec::from_slice_in(self, alloc)
    }
}

impl Box<str> {
    /// Builds a boxed string by copying `s`, allocating with `alloc`.
    pub fn from_str_in(s: &str, alloc: Alloc) -> Result<Self, ReserveError> {
        let mut bytes = Vec::new_in(alloc);
        bytes.extend_from_slice(s.as_bytes())?;
        let bytes = bytes.into_boxed_slice()?;
        // SAFETY: `s` was valid UTF-8 and was copied verbatim.
        Ok(unsafe { boxed_bytes_into_str(bytes) })
    }

    /// Clones the string into a new box, allocating with `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError> {
        Self::from_str_in(self, alloc)
    }

    /// Builds a boxed string by encoding characters, allocating with `alloc`.
    pub fn from_iter_in<I>(iter: I, alloc: Alloc) -> Result<Self, ReserveError>
    where
        I: IntoIterator<Item = char>,
    {
        let mut bytes = Vec::new_in(alloc);
        let mut buf = [0u8; 4];
        for c in iter {
            bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes())?;
        }
        let bytes = bytes.into_boxed_slice()?;
        // SAFETY: the bytes come from `char::encode_utf8`.
        Ok(unsafe { boxed_bytes_into_str(bytes) })
    }

    /// Converts the boxed string into boxed bytes without reallocating.
    pub fn into_boxed_bytes(self) -> Box<[u8]> {
        let len = self.len();
        let (raw, alloc) = Box::into_raw_with_allocator(self);
        let slice = ptr::slice_from_raw_parts_mut(raw as *mut u8, len);
        // SAFETY: a `str` is a `[u8]` with the same length and layout.
        unsafe { Box::from_raw_in(slice, alloc) }
    }
}

/// # Safety
///
/// `bytes` must contain valid UTF-8.
unsafe fn boxed_bytes_into_str(bytes: Box<[u8]>) -> Box<str> {
    let len = bytes.len();
    let (raw, alloc) = Box::into_raw_with_allocator(bytes);
    let slice = ptr::slice_from_raw_parts_mut(raw as *mut u8, len);
    // SAFETY: an empty slice is valid UTF-8; the caller guarantees the
    // non-empty case.
    let s = unsafe { core::str::from_utf8_unchecked_mut(&mut *slice) };
    let ptr: *mut str = s;
    // SAFETY: the pointer and allocator came from a live box.
    unsafe { Box::from_raw_in(ptr, alloc) }
}

impl<T: Clone> Box<T> {
    /// Clones the value into a new box, allocating with `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError> {
        Self::new_in((**self).clone(), alloc)
    }

    /// Copies `source`'s value into `self` without allocating.
    pub fn clone_from(&mut self, source: &Self) {
        (**self).clone_from(&**source);
    }
}

impl<T: Default> Box<T> {
    /// Creates a box containing `T::default()`, allocating with `alloc`.
    ///
    /// This replaces the allocating `Default` trait implementation.
    pub fn default_in(alloc: Alloc) -> Result<Self, ReserveError> {
        Self::new_in(T::default(), alloc)
    }
}

// The remaining `Default` implementations do not allocate, so they can match
// std exactly.
impl<T> Default for Box<[T]> {
    /// Creates an empty `[T]` inside a `Box`.
    #[inline]
    fn default() -> Self {
        let slice = ptr::slice_from_raw_parts_mut(NonNull::<T>::dangling().as_ptr(), 0);
        // SAFETY: a zero-length slice is valid even from a dangling pointer.
        // A `Default` box cannot fail, so it uses a dangling empty slice;
        // `Alloc::SYSTEM` is never asked to allocate for it.
        unsafe { Box::from_raw_in(slice, Alloc::SYSTEM) }
    }
}

impl Default for Box<str> {
    /// Creates an empty string inside a `Box`.
    #[inline]
    fn default() -> Self {
        let slice = ptr::slice_from_raw_parts_mut(NonNull::<u8>::dangling().as_ptr(), 0);
        // SAFETY: an empty slice is valid UTF-8.
        let s = unsafe { core::str::from_utf8_unchecked_mut(&mut *slice) };
        let str_ptr: *mut str = s;
        // SAFETY: the pointer is a valid empty `str`; no allocation exists.
        unsafe { Box::from_raw_in(str_ptr, Alloc::SYSTEM) }
    }
}

impl<T: ?Sized> Default for Pin<Box<T>>
where
    Box<T>: Default,
{
    #[inline]
    fn default() -> Self {
        Box::into_pin(Box::<T>::default())
    }
}

impl<T> Box<[T]> {
    /// Creates an empty boxed slice.
    ///
    /// This is the fallible form of [`Box::<[T]>::default`]; it also serves as
    /// the replacement for the std `Default` implementation when an explicit
    /// allocator is desired.
    pub fn default_in(alloc: Alloc) -> Result<Self, ReserveError> {
        let slice = ptr::slice_from_raw_parts_mut(NonNull::<T>::dangling().as_ptr(), 0);
        // SAFETY: a zero-length slice is valid even from a dangling pointer.
        Ok(unsafe { Box::from_raw_in(slice, alloc) })
    }
}

impl Box<str> {
    /// Creates an empty boxed string.
    ///
    /// This is the fallible form of [`Box::<str>::default`]; it also serves as
    /// the replacement for the std `Default` implementation when an explicit
    /// allocator is desired.
    pub fn default_in(alloc: Alloc) -> Result<Self, ReserveError> {
        Self::from_str_in("", alloc)
    }
}

////////////////////////////////////////////////////////////////////////////
// Raw pointer conversions
////////////////////////////////////////////////////////////////////////////

impl<T: ?Sized> Box<T> {
    /// Constructs a box from a raw pointer allocated by `alloc`.
    ///
    /// # Safety
    ///
    /// `raw` must point to a valid value of `T` whose allocation was produced
    /// by this crate's allocation path (`Box::into_raw`/`Box::into_raw_with_allocator`,
    /// `Vec::into_boxed_slice`, or `raw_vec::allocate_raw` with the exact
    /// layout of `T`) using `alloc`, and ownership must be transferred. For
    /// over-aligned `T`, the allocation must include this crate's header.
    #[inline]
    pub unsafe fn from_raw_in(raw: *mut T, alloc: Alloc) -> Self {
        Self {
            // SAFETY: `Box` pointers are always non-null.
            ptr: unsafe { NonNull::new_unchecked(raw) },
            alloc,
        }
    }

    /// Constructs a box from a non-null pointer allocated by `alloc`.
    ///
    /// # Safety
    ///
    /// Same requirements as [`Box::from_raw_in`].
    #[inline]
    pub unsafe fn from_non_null_in(raw: NonNull<T>, alloc: Alloc) -> Self {
        // SAFETY: guaranteed by the caller.
        unsafe { Self::from_raw_in(raw.as_ptr(), alloc) }
    }

    /// Consumes the box, returning the raw pointer and its allocator.
    #[must_use = "losing the pointer will leak memory"]
    #[inline]
    pub fn into_raw_with_allocator(b: Self) -> (*mut T, Alloc) {
        let b = mem::ManuallyDrop::new(b);
        (b.ptr.as_ptr(), b.alloc)
    }

    /// Consumes the box, returning a non-null pointer and its allocator.
    #[must_use = "losing the pointer will leak memory"]
    #[inline]
    pub fn into_non_null_with_allocator(b: Self) -> (NonNull<T>, Alloc) {
        let (raw, alloc) = Self::into_raw_with_allocator(b);
        // SAFETY: `Box` is guaranteed to be non-null.
        unsafe { (NonNull::new_unchecked(raw), alloc) }
    }

    /// Consumes the box, returning the raw pointer.
    #[must_use = "losing the pointer will leak memory"]
    #[inline]
    pub fn into_raw(b: Self) -> *mut T {
        Self::into_raw_with_allocator(b).0
    }

    /// Consumes the box, returning the non-null pointer.
    #[must_use = "losing the pointer will leak memory"]
    #[inline]
    pub fn into_non_null(b: Self) -> NonNull<T> {
        Self::into_non_null_with_allocator(b).0
    }

    /// Returns a raw pointer to the box's contents.
    #[must_use]
    #[inline]
    pub fn as_ptr(b: &Self) -> *const T {
        b.ptr.as_ptr()
    }

    /// Returns a raw mutable pointer to the box's contents.
    #[must_use]
    #[inline]
    pub fn as_mut_ptr(b: &mut Self) -> *mut T {
        b.ptr.as_ptr()
    }

    /// Returns a non-null pointer to the box's contents.
    #[must_use]
    #[inline]
    pub fn as_non_null(b: &mut Self) -> NonNull<T> {
        b.ptr
    }

    /// Returns the allocator used by the box.
    #[inline]
    pub fn allocator(b: &Self) -> Alloc {
        b.alloc
    }

    /// Consumes and leaks the box, returning a mutable reference.
    #[inline]
    pub fn leak<'a>(b: Self) -> &'a mut T {
        let (raw, _alloc) = Self::into_raw_with_allocator(b);
        // SAFETY: the allocation is leaked and stays valid forever.
        unsafe { &mut *raw }
    }

    /// Converts the box into a `Pin<Box<T>>`.
    #[inline]
    pub fn into_pin(boxed: Self) -> Pin<Self> {
        // SAFETY: this is the standard library's contract: a `Box` can be
        // pinned without moving its contents.
        unsafe { Pin::new_unchecked(boxed) }
    }
}

////////////////////////////////////////////////////////////////////////////
// Drop
////////////////////////////////////////////////////////////////////////////

impl<T: ?Sized> Drop for Box<T> {
    fn drop(&mut self) {
        let raw = self.ptr.as_ptr();
        // SAFETY: `raw` points to a live, initialized `T` owned by this box.
        let (size, align) = unsafe { (mem::size_of_val(&*raw), mem::align_of_val(&*raw)) };
        let guard = DeallocGuard {
            alloc: self.alloc,
            ptr: raw.cast(),
            align,
            size,
        };
        // SAFETY: we own the value and drop it exactly once. The guard frees
        // the allocation even if this destructor unwinds.
        unsafe { ptr::drop_in_place(raw) };
        drop(guard);
    }
}

////////////////////////////////////////////////////////////////////////////
// Deref / Borrow / AsRef
////////////////////////////////////////////////////////////////////////////

impl<T: ?Sized> Deref for Box<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: the box owns a valid `T`.
        unsafe { self.ptr.as_ref() }
    }
}

impl<T: ?Sized> DerefMut for Box<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: the box uniquely owns a valid `T`.
        unsafe { self.ptr.as_mut() }
    }
}

impl<T: ?Sized> Borrow<T> for Box<T> {
    #[inline]
    fn borrow(&self) -> &T {
        self
    }
}

impl<T: ?Sized> BorrowMut<T> for Box<T> {
    #[inline]
    fn borrow_mut(&mut self) -> &mut T {
        self
    }
}

impl<T: ?Sized> AsRef<T> for Box<T> {
    #[inline]
    fn as_ref(&self) -> &T {
        self
    }
}

impl<T: ?Sized> AsMut<T> for Box<T> {
    #[inline]
    fn as_mut(&mut self) -> &mut T {
        self
    }
}

// The allocator is a set of function pointers, and the box owns `T`.
unsafe impl<T: ?Sized + Send> Send for Box<T> {}
unsafe impl<T: ?Sized + Sync> Sync for Box<T> {}

impl<T: ?Sized> Unpin for Box<T> {}

impl<T: ?Sized> From<Box<T>> for Pin<Box<T>> {
    fn from(boxed: Box<T>) -> Self {
        Box::into_pin(boxed)
    }
}

////////////////////////////////////////////////////////////////////////////
// Formatting / comparison / hashing
////////////////////////////////////////////////////////////////////////////

impl<T: ?Sized + PartialEq> PartialEq for Box<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        PartialEq::eq(&**self, &**other)
    }
}

impl<T: ?Sized + PartialOrd> PartialOrd for Box<T> {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        PartialOrd::partial_cmp(&**self, &**other)
    }

    #[inline]
    fn lt(&self, other: &Self) -> bool {
        PartialOrd::lt(&**self, &**other)
    }

    #[inline]
    fn le(&self, other: &Self) -> bool {
        PartialOrd::le(&**self, &**other)
    }

    #[inline]
    fn ge(&self, other: &Self) -> bool {
        PartialOrd::ge(&**self, &**other)
    }

    #[inline]
    fn gt(&self, other: &Self) -> bool {
        PartialOrd::gt(&**self, &**other)
    }
}

impl<T: ?Sized + Ord> Ord for Box<T> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        Ord::cmp(&**self, &**other)
    }
}

impl<T: ?Sized + Eq> Eq for Box<T> {}

impl<T: ?Sized + Hash> Hash for Box<T> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl<T: ?Sized + Hasher> Hasher for Box<T> {
    fn finish(&self) -> u64 {
        (**self).finish()
    }

    fn write(&mut self, bytes: &[u8]) {
        (**self).write(bytes)
    }

    fn write_u8(&mut self, i: u8) {
        (**self).write_u8(i)
    }

    fn write_u16(&mut self, i: u16) {
        (**self).write_u16(i)
    }

    fn write_u32(&mut self, i: u32) {
        (**self).write_u32(i)
    }

    fn write_u64(&mut self, i: u64) {
        (**self).write_u64(i)
    }

    fn write_u128(&mut self, i: u128) {
        (**self).write_u128(i)
    }

    fn write_usize(&mut self, i: usize) {
        (**self).write_usize(i)
    }

    fn write_i8(&mut self, i: i8) {
        (**self).write_i8(i)
    }

    fn write_i16(&mut self, i: i16) {
        (**self).write_i16(i)
    }

    fn write_i32(&mut self, i: i32) {
        (**self).write_i32(i)
    }

    fn write_i64(&mut self, i: i64) {
        (**self).write_i64(i)
    }

    fn write_i128(&mut self, i: i128) {
        (**self).write_i128(i)
    }

    fn write_isize(&mut self, i: isize) {
        (**self).write_isize(i)
    }
}

impl<T: fmt::Display + ?Sized> fmt::Display for Box<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

impl<T: fmt::Debug + ?Sized> fmt::Debug for Box<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<T: ?Sized> fmt::Pointer for Box<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ptr: *const T = self.ptr.as_ptr();
        fmt::Pointer::fmt(&ptr, f)
    }
}

////////////////////////////////////////////////////////////////////////////
// Error
////////////////////////////////////////////////////////////////////////////

impl<E: core::error::Error> core::error::Error for Box<E> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        core::error::Error::source(&**self)
    }
}
