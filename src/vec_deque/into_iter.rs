use core::fmt;
use core::iter::FusedIterator;
use core::num::NonZero;

use super::VecDeque;
use crate::alloc::Alloc;

/// An owning iterator over the elements of a `VecDeque`.
///
/// This `struct` is created by the [`into_iter`](VecDeque::into_iter) method on
/// [`VecDeque`] (provided by the [`IntoIterator`] trait).
pub struct IntoIter<T> {
    inner: VecDeque<T>,
}

impl<T> IntoIter<T> {
    pub(super) fn new(inner: VecDeque<T>) -> Self {
        IntoIter { inner }
    }

    /// Returns the underlying deque back.
    pub fn into_vecdeque(self) -> VecDeque<T> {
        self.inner
    }

    /// Returns the remaining items as a pair of slices.
    pub fn as_slices(&self) -> (&[T], &[T]) {
        self.inner.as_slices()
    }

    /// Returns `true` if the iterator yields no elements.
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// Returns a reference to the underlying allocator.
    pub fn allocator(&self) -> Alloc {
        self.inner.allocator()
    }

    /// Clones the remaining elements into a new iterator, using `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> crate::Result<Self>
    where
        T: Clone,
    {
        Ok(IntoIter {
            inner: self.inner.clone_in(alloc)?,
        })
    }

    /// Skips `n` elements from the front, dropping them.
    ///
    /// Inherent stable equivalent of the nightly `Iterator::advance_by`.
    pub fn advance_by(&mut self, n: usize) -> Result<(), NonZero<usize>> {
        let len = self.inner.len;
        let rem = if len < n {
            self.inner.clear();
            n - len
        } else {
            // The range is always valid (`n <= len`).
            let _ = self.inner.drain(..n);
            0
        };
        NonZero::new(rem).map_or(Ok(()), Err)
    }

    /// Skips `n` elements from the back, dropping them.
    ///
    /// Inherent stable equivalent of the nightly
    /// `DoubleEndedIterator::advance_back_by`.
    pub fn advance_back_by(&mut self, n: usize) -> Result<(), NonZero<usize>> {
        let len = self.inner.len;
        let rem = if len < n {
            self.inner.clear();
            n - len
        } else {
            self.inner.truncate(len - n);
            0
        };
        NonZero::new(rem).map_or(Ok(()), Err)
    }
}

impl<T: fmt::Debug> fmt::Debug for IntoIter<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("IntoIter").field(&self.inner).finish()
    }
}

// SAFETY: `IntoIter` owns its allocation and elements.
unsafe impl<T: Send> Send for IntoIter<T> {}
unsafe impl<T: Sync> Sync for IntoIter<T> {}

impl<T> Iterator for IntoIter<T> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        self.inner.pop_front()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.inner.len();
        (len, Some(len))
    }

    #[inline]
    fn count(self) -> usize {
        self.inner.len
    }

    #[inline]
    fn last(mut self) -> Option<Self::Item> {
        self.inner.pop_back()
    }
}

impl<T> DoubleEndedIterator for IntoIter<T> {
    #[inline]
    fn next_back(&mut self) -> Option<T> {
        self.inner.pop_back()
    }
}

impl<T> ExactSizeIterator for IntoIter<T> {}

impl<T> FusedIterator for IntoIter<T> {}
