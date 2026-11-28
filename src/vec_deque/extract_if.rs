use core::ops::{Range, RangeBounds};
use core::{fmt, ptr};

use super::{VecDeque, slice_range};

/// An iterator which uses a closure to determine if an element should be
/// removed.
///
/// This struct is created by
/// [`VecDeque::extract_if`](super::VecDeque::extract_if).
#[must_use = "iterators are lazy and do nothing unless consumed; \
    use `retain_mut` or `extract_if().for_each(drop)` to remove and discard elements"]
pub struct ExtractIf<'a, T, F> {
    vec: &'a mut VecDeque<T>,
    /// The index of the item that will be inspected by the next call to
    /// `next`.
    idx: usize,
    /// Elements at and beyond this point will be retained.
    end: usize,
    /// The number of items that have been drained (removed) thus far.
    del: usize,
    /// The original length of `vec` prior to draining.
    old_len: usize,
    /// The filter test predicate.
    pred: F,
}

impl<'a, T, F> ExtractIf<'a, T, F> {
    pub(super) fn new<R: RangeBounds<usize>>(vec: &'a mut VecDeque<T>, pred: F, range: R) -> Self {
        let old_len = vec.len();
        let Range { start, end } = slice_range(range, old_len);

        // Guard against the deque getting leaked (leak amplification).
        vec.len = 0;
        ExtractIf {
            vec,
            idx: start,
            del: 0,
            end,
            old_len,
            pred,
        }
    }

    /// Returns a reference to the underlying allocator.
    #[inline]
    pub fn allocator(&self) -> crate::Alloc {
        self.vec.allocator()
    }
}

impl<T, F> Iterator for ExtractIf<'_, T, F>
where
    F: FnMut(&mut T) -> bool,
{
    type Item = T;

    fn next(&mut self) -> Option<T> {
        while self.idx < self.end {
            let i = self.idx;
            // SAFETY:
            //  We know that `i < self.end` from the if guard and that
            //  `self.end <= self.old_len`. Therefore `i` points to an element
            //  within `vec`. The i-th element is valid because each element is
            //  visited at most once and it is the first time we access vec[i].
            let idx = self.vec.to_wrapped_index(i);
            let cur = unsafe { &mut *self.vec.ptr().add(idx.as_index()) };
            let drained = (self.pred)(cur);
            // Update the index *after* the predicate is called. If the index
            // is updated prior and the predicate panics, the element at this
            // index would be leaked.
            self.idx += 1;
            if drained {
                self.del += 1;
                // SAFETY: we never touch this element again after returning it.
                return Some(unsafe { ptr::read(cur) });
            } else if self.del > 0 {
                let hole_slot = self.vec.to_wrapped_index(i - self.del);
                // SAFETY: `self.del > 0`, so the hole slot must not overlap
                // with the current element.
                unsafe { self.vec.wrap_copy(idx, hole_slot, 1) };
            }
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.end - self.idx))
    }
}

impl<T, F> Drop for ExtractIf<'_, T, F> {
    fn drop(&mut self) {
        if self.del > 0 {
            let src = self.vec.to_wrapped_index(self.idx);
            let dst = self.vec.to_wrapped_index(self.idx - self.del);
            let len = self.old_len - self.idx;
            // SAFETY: trailing unchecked items must be valid since we never
            // touch them.
            unsafe { self.vec.wrap_copy(src, dst, len) };
        }
        self.vec.len = self.old_len - self.del;
    }
}

impl<T, F> fmt::Debug for ExtractIf<'_, T, F>
where
    T: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let peek = if self.idx < self.end {
            let idx = self.vec.to_wrapped_index(self.idx);
            // This has to use pointer arithmetic as `self.vec[self.idx]` or
            // `self.vec.get_unchecked(self.idx)` wouldn't work since we
            // temporarily set the length of `self.vec` to zero.
            //
            // SAFETY: `idx` is valid for indexing the buffer, and this element
            // has not been inspected/moved out yet.
            Some(unsafe { &*self.vec.ptr().add(idx.as_index()) })
        } else {
            None
        };
        f.debug_struct("ExtractIf")
            .field("peek", &peek)
            .finish_non_exhaustive()
    }
}
