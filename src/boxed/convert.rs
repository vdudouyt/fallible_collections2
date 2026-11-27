//! Conversions and downcasting for `Box`, adapted from
//! `alloc/src/boxed/convert.rs` in Rust 1.99.0.
//!
//! Allocating conversions (`From<T>`, `From<&[T]>`, `From<&str>`,
//! `From<[T; N]>`, `From<Vec<T>>`) cannot report allocation failure, so they
//! are provided as fallible inherent methods on `Box` instead:
//!
//! | std trait impl | this crate |
//! |---|---|
//! | `From<T> for Box<T>` | `Box::new_in` |
//! | `From<&[T]> for Box<[T]>` | `Box::<[T]>::from_slice_in` |
//! | `From<[T; N]> for Box<[T]>` | `Box::<[T]>::from_array_in` |
//! | `From<&str> for Box<str>` | `Box::<str>::from_str_in` |
//! | `From<Vec<T>> for Box<[T]>` | `Vec::into_boxed_slice` |
//! | `FromIterator` | `Box::from_iter_in` |
//!
//! The non-allocating conversions and downcasts are ported normally.

use core::any::Any;
use core::error::Error;

use super::Box;

impl<T, const N: usize> TryFrom<Box<[T]>> for Box<[T; N]> {
    type Error = Box<[T]>;

    /// Attempts to convert a `Box<[T]>` into a `Box<[T; N]>` in place.
    ///
    /// Returns the original `Box<[T]>` when the lengths differ.
    fn try_from(boxed_slice: Box<[T]>) -> Result<Self, Self::Error> {
        if boxed_slice.len() == N {
            let (raw, alloc) = Box::into_raw_with_allocator(boxed_slice);
            // SAFETY: a slice of exactly `N` elements has the layout of
            // `[T; N]`.
            Ok(unsafe { Box::from_raw_in(raw as *mut [T; N], alloc) })
        } else {
            Err(boxed_slice)
        }
    }
}

impl From<Box<str>> for Box<[u8]> {
    /// Converts a `Box<str>` into a `Box<[u8]>` without reallocating.
    fn from(s: Box<str>) -> Self {
        s.into_boxed_bytes()
    }
}

impl<T> Box<[T]> {
    /// Converts a [`Vec`](crate::Vec) into a boxed slice, reusing its
    /// allocation.
    ///
    /// This is the fallible counterpart of `From<Vec<T>> for Box<[T]>`.
    pub fn from_vec_in(vec: crate::Vec<T>) -> Result<Self, crate::ReserveError> {
        vec.into_boxed_slice()
    }
}

impl Box<dyn Any> {
    /// Attempts to downcast the box to a concrete type.
    pub fn downcast<T: Any>(self) -> Result<Box<T>, Self> {
        if self.is::<T>() {
            // SAFETY: `is` established that the value is a `T`.
            unsafe { Ok(self.downcast_unchecked::<T>()) }
        } else {
            Err(self)
        }
    }

    /// Downcasts the box to a concrete type without checking.
    ///
    /// # Safety
    ///
    /// The contained value must be of type `T`.
    pub unsafe fn downcast_unchecked<T: Any>(self) -> Box<T> {
        debug_assert!(self.is::<T>());
        let (raw, alloc) = Box::into_raw_with_allocator(self);
        // SAFETY: guaranteed by the caller.
        unsafe { Box::from_raw_in(raw as *mut T, alloc) }
    }
}

impl Box<dyn Any + Send> {
    /// Attempts to downcast the box to a concrete type.
    pub fn downcast<T: Any>(self) -> Result<Box<T>, Self> {
        if self.is::<T>() {
            // SAFETY: `is` established that the value is a `T`.
            unsafe { Ok(self.downcast_unchecked::<T>()) }
        } else {
            Err(self)
        }
    }

    /// Downcasts the box to a concrete type without checking.
    ///
    /// # Safety
    ///
    /// The contained value must be of type `T`.
    pub unsafe fn downcast_unchecked<T: Any>(self) -> Box<T> {
        debug_assert!(self.is::<T>());
        let (raw, alloc) = Box::into_raw_with_allocator(self);
        // SAFETY: guaranteed by the caller.
        unsafe { Box::from_raw_in(raw as *mut T, alloc) }
    }
}

impl Box<dyn Any + Send + Sync> {
    /// Attempts to downcast the box to a concrete type.
    pub fn downcast<T: Any>(self) -> Result<Box<T>, Self> {
        if self.is::<T>() {
            // SAFETY: `is` established that the value is a `T`.
            unsafe { Ok(self.downcast_unchecked::<T>()) }
        } else {
            Err(self)
        }
    }

    /// Downcasts the box to a concrete type without checking.
    ///
    /// # Safety
    ///
    /// The contained value must be of type `T`.
    pub unsafe fn downcast_unchecked<T: Any>(self) -> Box<T> {
        debug_assert!(self.is::<T>());
        let (raw, alloc) = Box::into_raw_with_allocator(self);
        // SAFETY: guaranteed by the caller.
        unsafe { Box::from_raw_in(raw as *mut T, alloc) }
    }
}

impl Box<dyn Error> {
    /// Attempts to downcast the box to a concrete error type.
    pub fn downcast<T: Error + 'static>(self) -> Result<Box<T>, Box<dyn Error>> {
        if self.is::<T>() {
            let (raw, alloc) = Box::into_raw_with_allocator(self);
            // SAFETY: `is` established that the value is a `T`.
            Ok(unsafe { Box::from_raw_in(raw as *mut T, alloc) })
        } else {
            Err(self)
        }
    }
}

impl Box<dyn Error + Send> {
    /// Attempts to downcast the box to a concrete error type.
    pub fn downcast<T: Error + 'static>(self) -> Result<Box<T>, Box<dyn Error + Send>> {
        if self.is::<T>() {
            let (raw, alloc) = Box::into_raw_with_allocator(self);
            // SAFETY: `is` established that the value is a `T`.
            Ok(unsafe { Box::from_raw_in(raw as *mut T, alloc) })
        } else {
            Err(self)
        }
    }
}

impl Box<dyn Error + Send + Sync> {
    /// Attempts to downcast the box to a concrete error type.
    pub fn downcast<T: Error + 'static>(self) -> Result<Box<T>, Box<dyn Error + Send + Sync>> {
        if self.is::<T>() {
            let (raw, alloc) = Box::into_raw_with_allocator(self);
            // SAFETY: `is` established that the value is a `T`.
            Ok(unsafe { Box::from_raw_in(raw as *mut T, alloc) })
        } else {
            Err(self)
        }
    }
}
