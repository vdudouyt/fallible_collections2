use core::fmt;
use core::ops::{Range, RangeBounds};
use core::{ptr, slice};

use super::{RangeError, Vec, slice_range};

/// An iterator which uses a closure to determine if an element should be
/// removed.
pub struct ExtractIf<'a, T, F> {
    vec: &'a mut Vec<T>,
    /// Index of the item that will be inspected by the next call to `next`.
    idx: usize,
    /// Elements at and beyond this point will be retained.
    end: usize,
    /// Number of items drained so far.
    del: usize,
    /// Original length of `vec` before draining.
    old_len: usize,
    pred: F,
}

impl<'a, T, F> ExtractIf<'a, T, F> {
    pub(super) fn new<R: RangeBounds<usize>>(
        vec: &'a mut Vec<T>,
        pred: F,
        range: R,
    ) -> Result<Self, RangeError> {
        let old_len = vec.len();
        let Range { start, end } = slice_range(range, old_len)?;

        // Guard against the vec getting leaked (leak amplification).
        // SAFETY: `start..end` is a valid range within the vector.
        unsafe {
            vec.set_len(0);
        }
        Ok(ExtractIf {
            vec,
            idx: start,
            del: 0,
            end,
            old_len,
            pred,
        })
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
            // SAFETY: `i < end <= old_len`, and `i` is visited at most once.
            let cur = unsafe { &mut *self.vec.as_mut_ptr().add(i) };
            let drained = (self.pred)(cur);
            // Update the index after the predicate is called. If the predicate
            // panics, the element at this index is not leaked.
            self.idx += 1;
            if drained {
                self.del += 1;
                // SAFETY: this element is never touched again.
                return Some(unsafe { ptr::read(cur) });
            } else if self.del > 0 {
                // SAFETY: the hole slot does not overlap the current element.
                unsafe {
                    let hole_slot = self.vec.as_mut_ptr().add(i - self.del);
                    ptr::copy_nonoverlapping(cur, hole_slot, 1);
                }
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
            // SAFETY: trailing unchecked items are valid since we never touch
            // them.
            unsafe {
                ptr::copy(
                    self.vec.as_ptr().add(self.idx),
                    self.vec.as_mut_ptr().add(self.idx - self.del),
                    self.old_len - self.idx,
                );
            }
        }
        // SAFETY: after filling holes, all items are contiguous.
        unsafe {
            self.vec.set_len(self.old_len - self.del);
        }
    }
}

impl<T, F> fmt::Debug for ExtractIf<'_, T, F>
where
    T: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let start = self.vec.as_ptr();

        // SAFETY: the first `idx - del` elements are valid.
        let retained = unsafe { slice::from_raw_parts(start, self.idx - self.del) };

        // SAFETY: elements from `idx` onward have not been modified.
        let valid_tail =
            unsafe { slice::from_raw_parts(start.add(self.idx), self.old_len - self.idx) };

        // SAFETY: `end - idx <= old_len - idx`.
        let (remainder, skipped_tail) =
            unsafe { valid_tail.split_at_unchecked(self.end - self.idx) };

        f.debug_struct("ExtractIf")
            .field("retained", &retained)
            .field("remainder", &remainder)
            .field("skipped_tail", &skipped_tail)
            .finish_non_exhaustive()
    }
}
