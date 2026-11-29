use core::ptr;

use super::{Drain, Vec};

/// A splicing iterator for `Vec`.
///
/// Created by [`Vec::splice`](crate::Vec::splice).
///
/// `splice` reserves capacity for the replacement iterator's lower size-hint
/// bound before returning, so dropping the guard normally does not allocate.
/// If an iterator yields more elements than its hint promised and the vector
/// cannot grow, the remaining replacement elements are dropped and the vector
/// is left in a consistent state.
#[derive(Debug)]
pub struct Splice<'a, I: Iterator> {
    pub(super) drain: Drain<'a, I::Item>,
    pub(super) replace_with: I,
}

impl<I: Iterator> Iterator for Splice<'_, I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<Self::Item> {
        self.drain.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.drain.size_hint()
    }
}

impl<I: Iterator> DoubleEndedIterator for Splice<'_, I> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.drain.next_back()
    }
}

impl<I: Iterator> ExactSizeIterator for Splice<'_, I> {}

impl<I: Iterator> Drop for Splice<'_, I> {
    fn drop(&mut self) {
        // Drain the removed range first.
        self.drain.by_ref().for_each(drop);
        // The remaining drain range is empty now; replace the iterator with an
        // empty slice so `Drain::drop` does not dereference stale pointers.
        self.drain.iter = [].iter();

        // SAFETY: the vector is alive; `fill` only writes into the hole left
        // by the drain (which is inside the capacity), and every `move_tail`
        // reserves before it copies. Failure paths leave a consistent vector:
        // the surplus replacement elements are dropped exactly once and
        // `Drain::drop` closes any remaining gap.
        unsafe {
            if self.drain.tail_len == 0 {
                let vec = self.drain.vec.as_mut();
                if vec.extend(self.replace_with.by_ref()).is_err() {
                    // OOM while growing during drop: discard the remainder.
                    self.replace_with.by_ref().for_each(drop);
                }
                return;
            }

            // First fill the hole left by the drain.
            if !self.drain.fill(&mut self.replace_with) {
                return;
            }

            // There may be more elements. Use the trusted lower size-hint
            // bound as an estimate; over-estimating is harmless because
            // `Drain::drop` moves the tail back over any unfilled gap.
            let (lower_bound, _upper_bound) = self.replace_with.size_hint();
            if lower_bound > 0 {
                if self.drain.move_tail(lower_bound).is_err() {
                    self.replace_with.by_ref().for_each(drop);
                    return;
                }
                if !self.drain.fill(&mut self.replace_with) {
                    return;
                }
            }

            // Collect any remaining elements, then move the tail once by the
            // exact count. The batched tail moves keep the number of element
            // copies linear (std's algorithm) instead of quadratic.
            let alloc = self.drain.vec.as_mut().allocator();
            let collected = match Vec::from_iter_in(self.replace_with.by_ref(), alloc) {
                Ok(collected) => collected,
                Err(_) => return,
            };
            let mut collected = collected.into_iter();
            // Now we have an exact count.
            if collected.len() > 0 {
                if self.drain.move_tail(collected.len()).is_err() {
                    // The collected elements are dropped by `collected`.
                    return;
                }
                let filled = self.drain.fill(&mut collected);
                debug_assert!(filled);
                debug_assert_eq!(collected.len(), 0);
            }
        }
        // `Drain::drop` now moves the tail back and restores the final length.
    }
}

impl<T> Drain<'_, T> {
    /// Fills the gap between `vec.len` and `tail_start` with items from
    /// `replace_with`. Returns `true` if the gap was filled completely (the
    /// iterator may or may not have more items); `false` if the iterator was
    /// exhausted first.
    ///
    /// # Safety
    ///
    /// The gap must be within the vector's capacity.
    pub(super) unsafe fn fill<I: Iterator<Item = T>>(&mut self, replace_with: &mut I) -> bool {
        // SAFETY: the caller guarantees the vector is alive.
        let vec = unsafe { self.vec.as_mut() };
        let range_start = vec.len;
        let range_end = self.tail_start;
        // The elements in this range are not initialized so we avoid creating
        // a slice.

        for idx in range_start..range_end {
            let Some(new_item) = replace_with.next() else {
                return false;
            };
            // SAFETY: `idx` is within the allocation.
            unsafe { vec.as_mut_ptr().add(idx).write(new_item) };
            vec.len += 1;
        }
        true
    }

    /// Makes room for `additional` more elements before the tail.
    ///
    /// # Safety
    ///
    /// `self.tail_start` and `self.tail_len` must describe a valid tail.
    pub(super) unsafe fn move_tail(
        &mut self,
        additional: usize,
    ) -> Result<(), crate::ReserveError> {
        // SAFETY: the caller guarantees the vector is alive.
        let vec = unsafe { self.vec.as_mut() };
        let len = self.tail_start + self.tail_len;
        // The `Drain` may have shortened the vector, so reserve relative to the
        // full original length.
        vec.buf.reserve(len, additional)?;

        let new_tail_start = self.tail_start + additional;
        // SAFETY: the tail is initialized and the new location is in bounds.
        unsafe {
            ptr::copy(
                vec.as_ptr().add(self.tail_start),
                vec.as_mut_ptr().add(new_tail_start),
                self.tail_len,
            );
        }
        self.tail_start = new_tail_start;
        Ok(())
    }
}
