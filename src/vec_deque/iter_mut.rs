use core::iter::FusedIterator;
use core::num::NonZero;
use core::{fmt, mem, slice};

/// A mutable iterator over the elements of a `VecDeque`.
///
/// This `struct` is created by
/// [`VecDeque::iter_mut`](super::VecDeque::iter_mut).
pub struct IterMut<'a, T: 'a> {
    i1: slice::IterMut<'a, T>,
    i2: slice::IterMut<'a, T>,
}

/// # Safety
///
/// The iterator must have exclusive access to the elements it still yields.
unsafe fn mut_slice<'b, T>(iter: &'b mut slice::IterMut<'_, T>) -> &'b mut [T] {
    let slice = iter.as_slice();
    // SAFETY: guaranteed by the caller; the iterator owns the remaining range.
    unsafe { slice::from_raw_parts_mut(slice.as_ptr() as *mut T, slice.len()) }
}

impl<'a, T> IterMut<'a, T> {
    pub(super) fn new(i1: slice::IterMut<'a, T>, i2: slice::IterMut<'a, T>) -> Self {
        Self { i1, i2 }
    }

    /// Views the underlying data as a pair of subslices of the original data.
    pub fn into_slices(self) -> (&'a mut [T], &'a mut [T]) {
        (self.i1.into_slice(), self.i2.into_slice())
    }

    /// Views the underlying data as a pair of subslices of the original data.
    pub fn as_slices(&self) -> (&[T], &[T]) {
        (self.i1.as_slice(), self.i2.as_slice())
    }

    /// Returns `true` if the iterator yields no elements.
    pub fn is_empty(&self) -> bool {
        self.i1.as_slice().is_empty() && self.i2.as_slice().is_empty()
    }

    /// Views the underlying data as a pair of mutable subslices.
    pub fn as_mut_slices(&mut self) -> (&mut [T], &mut [T]) {
        // SAFETY: the iterator holds exclusive access to the remaining
        // elements, and the two iterators are disjoint.
        unsafe { (mut_slice(&mut self.i1), mut_slice(&mut self.i2)) }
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

impl<T: fmt::Debug> fmt::Debug for IterMut<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("IterMut")
            .field(&self.i1.as_slice())
            .field(&self.i2.as_slice())
            .finish()
    }
}

impl<T> Default for IterMut<'_, T> {
    /// Creates an empty `vec_deque::IterMut`.
    fn default() -> Self {
        IterMut {
            i1: Default::default(),
            i2: Default::default(),
        }
    }
}

impl<'a, T> Iterator for IterMut<'a, T> {
    type Item = &'a mut T;

    #[inline]
    fn next(&mut self) -> Option<&'a mut T> {
        match self.i1.next() {
            Some(val) => Some(val),
            None => {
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
    fn last(mut self) -> Option<&'a mut T> {
        self.next_back()
    }
}

impl<'a, T> DoubleEndedIterator for IterMut<'a, T> {
    #[inline]
    fn next_back(&mut self) -> Option<&'a mut T> {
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

impl<T> ExactSizeIterator for IterMut<'_, T> {
    fn len(&self) -> usize {
        self.i1.len() + self.i2.len()
    }
}

impl<T> FusedIterator for IterMut<'_, T> {}
