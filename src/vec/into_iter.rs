use core::fmt;
use core::iter::FusedIterator;
use core::mem::MaybeUninit;
use core::num::NonZero;
use core::ptr::{self, NonNull};
use core::slice;

use crate::alloc::Alloc;
use crate::raw_vec::RawVec;

/// An iterator that moves out of a vector.
///
/// Created by [`Vec::into_iter`](crate::Vec::into_iter).
pub struct IntoIter<T> {
    /// Base of the allocation (needed for deallocation).
    buf: NonNull<T>,
    alloc: Alloc,
    /// Raw capacity; always zero for ZSTs.
    cap: usize,
    /// Front of the remaining elements.
    ptr: NonNull<T>,
    /// Number of remaining elements.
    len: usize,
}

impl<T> IntoIter<T> {
    pub(crate) fn new(buf: NonNull<T>, len: usize, cap: usize, alloc: Alloc) -> Self {
        Self {
            buf,
            alloc,
            cap,
            ptr: buf,
            len,
        }
    }

    /// Returns the remaining items as a slice.
    pub fn as_slice(&self) -> &[T] {
        // SAFETY: `ptr` points to `len` initialized elements.
        unsafe { slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }

    /// Returns the remaining items as a mutable slice.
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        // SAFETY: `ptr` points to `len` initialized elements.
        unsafe { slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }

    /// Returns the underlying allocator.
    pub fn allocator(&self) -> Alloc {
        self.alloc
    }

    /// Clones the remaining elements into a new iterator, using `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> crate::Result<Self>
    where
        T: Clone,
    {
        let mut vec = crate::Vec::with_capacity_in(self.len, alloc)?;
        for item in self.as_slice() {
            vec.push(item.clone())?;
        }
        Ok(vec.into_iter())
    }

    /// Skips `n` elements from the front, dropping them.
    ///
    /// Inherent stable equivalent of the nightly `Iterator::advance_by`.
    pub fn advance_by(&mut self, n: usize) -> Result<(), NonZero<usize>> {
        let step = self.len.min(n);
        // SAFETY: the first `step` elements are initialized.
        unsafe {
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(self.ptr.as_ptr(), step));
            self.ptr = NonNull::new_unchecked(self.ptr.as_ptr().add(step));
        }
        self.len -= step;
        NonZero::new(n - step).map_or(Ok(()), Err)
    }

    /// Skips `n` elements from the back, dropping them.
    ///
    /// Inherent stable equivalent of the nightly
    /// `DoubleEndedIterator::advance_back_by`.
    pub fn advance_back_by(&mut self, n: usize) -> Result<(), NonZero<usize>> {
        let step = self.len.min(n);
        let new_len = self.len - step;
        // SAFETY: the last `step` elements are initialized.
        unsafe {
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(
                self.ptr.as_ptr().add(new_len),
                step,
            ));
        }
        self.len = new_len;
        NonZero::new(n - step).map_or(Ok(()), Err)
    }

    /// Removes the next `N` elements and returns them as an array.
    ///
    /// On failure, returns an error borrowing the remaining elements (the
    /// standard library returns a partially-filled `array::IntoIter`, but that
    /// constructor is nightly-only).
    pub fn next_chunk<const N: usize>(&mut self) -> Result<[T; N], ChunkError<'_, T>> {
        if self.len < N {
            return Err(ChunkError {
                slice: self.as_slice(),
            });
        }
        let mut out: [MaybeUninit<T>; N] = [const { MaybeUninit::uninit() }; N];
        for (i, slot) in out.iter_mut().enumerate() {
            // SAFETY: `i < N <= len`.
            let value = unsafe { ptr::read(self.ptr.as_ptr().add(i)) };
            slot.write(value);
        }
        // SAFETY: `N <= len`.
        unsafe {
            self.ptr = NonNull::new_unchecked(self.ptr.as_ptr().add(N));
        }
        self.len -= N;
        // SAFETY: every slot was initialized above.
        Ok(unsafe { ptr::read(&out as *const [MaybeUninit<T>; N] as *const [T; N]) })
    }

    /// Removes the last `N` elements and returns them as an array.
    pub fn next_chunk_back<const N: usize>(&mut self) -> Result<[T; N], ChunkError<'_, T>> {
        if self.len < N {
            return Err(ChunkError {
                slice: self.as_slice(),
            });
        }
        self.len -= N;
        let mut out: [MaybeUninit<T>; N] = [const { MaybeUninit::uninit() }; N];
        for (i, slot) in out.iter_mut().enumerate() {
            // SAFETY: `i < N <= len before subtraction`.
            let value = unsafe { ptr::read(self.ptr.as_ptr().add(self.len + i)) };
            slot.write(value);
        }
        // SAFETY: every slot was initialized above.
        Ok(unsafe { ptr::read(&out as *const [MaybeUninit<T>; N] as *const [T; N]) })
    }
}

/// Error returned by [`IntoIter::next_chunk`] when too few elements remain.
pub struct ChunkError<'a, T> {
    slice: &'a [T],
}

impl<T> ChunkError<'_, T> {
    /// The elements that were not consumed.
    pub fn as_slice(&self) -> &[T] {
        self.slice
    }
}

impl<T: fmt::Debug> fmt::Debug for ChunkError<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ChunkError").field(&self.slice).finish()
    }
}

impl<T> AsRef<[T]> for IntoIter<T> {
    fn as_ref(&self) -> &[T] {
        self.as_slice()
    }
}

impl<T: fmt::Debug> fmt::Debug for IntoIter<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("IntoIter").field(&self.as_slice()).finish()
    }
}

// SAFETY: `IntoIter` owns its allocation, so it can be sent/shared just like
// the elements it contains.
unsafe impl<T: Send> Send for IntoIter<T> {}
unsafe impl<T: Sync> Sync for IntoIter<T> {}

impl<T> Iterator for IntoIter<T> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        // SAFETY: there is at least one remaining element.
        let item = unsafe { ptr::read(self.ptr.as_ptr()) };
        // SAFETY: advancing by one stays within (or just past) the allocation;
        // for ZSTs this is a no-op.
        self.ptr = unsafe { NonNull::new_unchecked(self.ptr.as_ptr().add(1)) };
        self.len -= 1;
        Some(item)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len, Some(self.len))
    }

    #[inline]
    fn count(self) -> usize {
        self.len
    }

    #[inline]
    fn last(mut self) -> Option<T> {
        self.next_back()
    }
}

impl<T> DoubleEndedIterator for IntoIter<T> {
    #[inline]
    fn next_back(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        self.len -= 1;
        // SAFETY: the element just before the end is initialized.
        Some(unsafe { ptr::read(self.ptr.as_ptr().add(self.len)) })
    }
}

impl<T> ExactSizeIterator for IntoIter<T> {
    fn len(&self) -> usize {
        self.len
    }
}

impl<T> FusedIterator for IntoIter<T> {}

impl<T> Drop for IntoIter<T> {
    fn drop(&mut self) {
        struct FreeBuf<T> {
            buf: NonNull<T>,
            cap: usize,
            alloc: Alloc,
        }

        impl<T> Drop for FreeBuf<T> {
            fn drop(&mut self) {
                // SAFETY: the pointer/capacity/allocator came from a `Vec`, and
                // this guard owns the allocation.
                unsafe {
                    drop(RawVec::from_raw_parts_in(
                        self.buf.as_ptr(),
                        self.cap,
                        self.alloc,
                    ));
                }
            }
        }

        let guard = FreeBuf {
            buf: self.buf,
            cap: self.cap,
            alloc: self.alloc,
        };

        // SAFETY: the remaining elements are initialized and not used again.
        unsafe {
            ptr::drop_in_place(ptr::slice_from_raw_parts_mut(self.ptr.as_ptr(), self.len));
        }
        // `guard` frees the allocation even if dropping an element panics.
        drop(guard);
    }
}
