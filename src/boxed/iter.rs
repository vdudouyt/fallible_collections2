//! Iterator implementations for `Box`, ported from
//! `alloc/src/boxed/iter.rs` in Rust 1.99.0.

use core::iter::FusedIterator;
use core::pin::Pin;
use core::task::{Context, Poll};

use super::Box;
use crate::vec::IntoIter;

impl<I: Iterator + ?Sized> Iterator for Box<I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<I::Item> {
        (**self).next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (**self).size_hint()
    }

    fn nth(&mut self, n: usize) -> Option<I::Item> {
        (**self).nth(n)
    }

    fn last(self) -> Option<I::Item> {
        // The standard library specializes this for sized iterators; without
        // specialization the fold-based definition is the correct fallback.
        self.fold(None, |_, x| Some(x))
    }
}

impl<I: DoubleEndedIterator + ?Sized> DoubleEndedIterator for Box<I> {
    fn next_back(&mut self) -> Option<I::Item> {
        (**self).next_back()
    }

    fn nth_back(&mut self, n: usize) -> Option<I::Item> {
        (**self).nth_back(n)
    }
}

impl<I: ExactSizeIterator + ?Sized> ExactSizeIterator for Box<I> {
    fn len(&self) -> usize {
        (**self).len()
    }
}

impl<I: FusedIterator + ?Sized> FusedIterator for Box<I> {}

impl<I> Box<[I]> {
    /// Consumes the boxed slice, returning a by-value iterator.
    ///
    /// This is the inherent equivalent of std's
    /// `IntoIterator for Box<[I]>`. The value trait impl is impossible on
    /// stable Rust because it would overlap with the blanket
    /// `impl<T: Iterator> IntoIterator for T` (std uses a negative
    /// `!Iterator` impl to rule that out). Shared-reference iteration is
    /// available through the `IntoIterator for &Box<[I]>` impl below.
    #[allow(clippy::should_implement_trait)]
    pub fn into_iter(self) -> IntoIter<I> {
        self.into_vec().into_iter()
    }
}

impl<'a, I> IntoIterator for &'a Box<[I]> {
    type Item = &'a I;
    type IntoIter = core::slice::Iter<'a, I>;

    fn into_iter(self) -> core::slice::Iter<'a, I> {
        self.iter()
    }
}

/// A by-value `Box<[T; N]>` iterator.
pub struct BoxedArrayIntoIter<T, const N: usize> {
    inner: IntoIter<T>,
}

impl<T, const N: usize> BoxedArrayIntoIter<T, N> {
    /// Returns an immutable slice of all elements that have not been yielded
    /// yet.
    pub fn as_slice(&self) -> &[T] {
        self.inner.as_slice()
    }

    /// Returns a mutable slice of all elements that have not been yielded yet.
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        self.inner.as_mut_slice()
    }
}

impl<T, const N: usize> Iterator for BoxedArrayIntoIter<T, N> {
    type Item = T;

    fn next(&mut self) -> Option<Self::Item> {
        self.inner.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }

    #[inline]
    fn fold<Acc, Fold>(self, init: Acc, fold: Fold) -> Acc
    where
        Fold: FnMut(Acc, Self::Item) -> Acc,
    {
        self.inner.fold(init, fold)
    }

    fn count(self) -> usize {
        self.len()
    }

    fn last(mut self) -> Option<Self::Item> {
        self.next_back()
    }
}

impl<T, const N: usize> DoubleEndedIterator for BoxedArrayIntoIter<T, N> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.inner.next_back()
    }

    #[inline]
    fn rfold<Acc, Fold>(self, init: Acc, rfold: Fold) -> Acc
    where
        Fold: FnMut(Acc, Self::Item) -> Acc,
    {
        self.inner.rfold(init, rfold)
    }
}

impl<T, const N: usize> ExactSizeIterator for BoxedArrayIntoIter<T, N> {
    fn len(&self) -> usize {
        self.inner.len()
    }
}

impl<T, const N: usize> FusedIterator for BoxedArrayIntoIter<T, N> {}

impl<T: Clone, const N: usize> BoxedArrayIntoIter<T, N> {
    /// Clones the remaining elements, allocating with `alloc`.
    ///
    /// This is the fallible counterpart of the standard library's `Clone`
    /// implementation for `BoxedArrayIntoIter`.
    pub fn clone_in(&self, alloc: crate::Alloc) -> crate::Result<Self> {
        Ok(Self {
            inner: self.inner.clone_in(alloc)?,
        })
    }
}

impl<T: core::fmt::Debug, const N: usize> core::fmt::Debug for BoxedArrayIntoIter<T, N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("BoxedArrayIntoIter")
            .field(&self.as_slice())
            .finish()
    }
}

impl<T, const N: usize> Box<[T; N]> {
    /// Consumes the boxed array, returning a by-value iterator.
    ///
    /// This is the inherent equivalent of std's
    /// `IntoIterator for Box<[T; N]>`.
    #[allow(clippy::should_implement_trait)]
    pub fn into_iter(self) -> BoxedArrayIntoIter<T, N> {
        let (raw, alloc) = Box::into_raw_with_allocator(self);
        let slice = core::ptr::slice_from_raw_parts_mut(raw as *mut T, N);
        // SAFETY: the array and slice have identical layouts.
        let boxed: Box<[T]> = unsafe { Box::from_raw_in(slice, alloc) };
        BoxedArrayIntoIter {
            inner: boxed.into_vec().into_iter(),
        }
    }
}

impl<'a, T, const N: usize> IntoIterator for &'a Box<[T; N]> {
    type IntoIter = core::slice::Iter<'a, T>;
    type Item = &'a T;

    fn into_iter(self) -> core::slice::Iter<'a, T> {
        self.iter()
    }
}

// `Pin`-based `Future` and `AsyncIterator` forwarding, as in std. `Future` is
// stable; the coroutine and async-iterator traits are not.
impl<F: ?Sized + Future + Unpin> Future for Box<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        F::poll(Pin::new(&mut *self), cx)
    }
}
