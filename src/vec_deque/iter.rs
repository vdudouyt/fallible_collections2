use core::iter::FusedIterator;
use core::num::NonZero;
use core::{fmt, mem, slice};

/// An iterator over the elements of a `VecDeque`.
///
/// This `struct` is created by [`VecDeque::iter`](super::VecDeque::iter).
pub struct Iter<'a, T: 'a> {
    i1: slice::Iter<'a, T>,
    i2: slice::Iter<'a, T>,
}

impl<'a, T> Iter<'a, T> {
    pub(super) fn new(i1: slice::Iter<'a, T>, i2: slice::Iter<'a, T>) -> Self {
        Self { i1, i2 }
    }

    /// Views the underlying data as a pair of subslices of the original data.
    pub fn as_slices(&self) -> (&'a [T], &'a [T]) {
        (self.i1.as_slice(), self.i2.as_slice())
    }

    /// Returns `true` if the iterator yields no elements.
    pub fn is_empty(&self) -> bool {
        self.i1.len() == 0 && self.i2.len() == 0
    }

    /// Advances the iterator by `n` elements.
    ///
    /// Inherent stable equivalent of the nightly `Iterator::advance_by`.
    pub fn advance_by(&mut self, n: usize) -> Result<(), NonZero<usize>> {
        let i1_len = self.i1.len();
        let step = n.min(i1_len);
        for _ in 0..step {
            self.i1.next();
        }
        let mut remaining = n - step;
        if remaining == 0 {
            return Ok(());
        }
        mem::swap(&mut self.i1, &mut self.i2);
        let i1_len = self.i1.len();
        let step = remaining.min(i1_len);
        for _ in 0..step {
            self.i1.next();
        }
        remaining -= step;
        NonZero::new(remaining).map_or(Ok(()), Err)
    }

    /// Advances the iterator from the back by `n` elements.
    ///
    /// Inherent stable equivalent of the nightly
    /// `DoubleEndedIterator::advance_back_by`.
    pub fn advance_back_by(&mut self, n: usize) -> Result<(), NonZero<usize>> {
        let i2_len = self.i2.len();
        let step = n.min(i2_len);
        for _ in 0..step {
            self.i2.next_back();
        }
        let mut remaining = n - step;
        if remaining == 0 {
            return Ok(());
        }
        mem::swap(&mut self.i1, &mut self.i2);
        let i2_len = self.i2.len();
        let step = remaining.min(i2_len);
        for _ in 0..step {
            self.i2.next_back();
        }
        remaining -= step;
        NonZero::new(remaining).map_or(Ok(()), Err)
    }
}

impl<T: fmt::Debug> fmt::Debug for Iter<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Iter")
            .field(&self.i1.as_slice())
            .field(&self.i2.as_slice())
            .finish()
    }
}

impl<T> Default for Iter<'_, T> {
    /// Creates an empty `vec_deque::Iter`.
    fn default() -> Self {
        Iter {
            i1: Default::default(),
            i2: Default::default(),
        }
    }
}

impl<T> Clone for Iter<'_, T> {
    fn clone(&self) -> Self {
        Iter {
            i1: self.i1.clone(),
            i2: self.i2.clone(),
        }
    }
}

impl<'a, T> Iterator for Iter<'a, T> {
    type Item = &'a T;

    #[inline]
    fn next(&mut self) -> Option<&'a T> {
        match self.i1.next() {
            Some(val) => Some(val),
            None => {
                // Most of the time, the iterator will either always call
                // `next()`, or always call `next_back()`. By swapping the
                // iterators once the first one is empty, we ensure that the
                // first branch is taken as often as possible.
                mem::swap(&mut self.i1, &mut self.i2);
                self.i1.next()
            }
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }

    fn fold<Acc, F>(self, accum: Acc, mut f: F) -> Acc
    where
        F: FnMut(Acc, Self::Item) -> Acc,
    {
        let accum = self.i1.fold(accum, &mut f);
        self.i2.fold(accum, &mut f)
    }

    #[inline]
    fn last(mut self) -> Option<&'a T> {
        self.next_back()
    }
}

impl<'a, T> DoubleEndedIterator for Iter<'a, T> {
    #[inline]
    fn next_back(&mut self) -> Option<&'a T> {
        match self.i2.next_back() {
            Some(val) => Some(val),
            None => {
                mem::swap(&mut self.i1, &mut self.i2);
                self.i2.next_back()
            }
        }
    }

    fn rfold<Acc, F>(self, accum: Acc, mut f: F) -> Acc
    where
        F: FnMut(Acc, Self::Item) -> Acc,
    {
        let accum = self.i2.rfold(accum, &mut f);
        self.i1.rfold(accum, &mut f)
    }
}

impl<T> ExactSizeIterator for Iter<'_, T> {
    fn len(&self) -> usize {
        self.i1.len() + self.i2.len()
    }
}

impl<T> FusedIterator for Iter<'_, T> {}
