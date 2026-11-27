use core::ptr;

use super::Drain;

/// A splicing iterator for `Vec`.
///
/// Created by [`Vec::splice`](crate::Vec::splice).
///
/// `splice` reserves capacity for the replacement iterator's upper size hint
/// (or lower hint if there is no upper bound) before returning, so dropping the
/// guard normally does not allocate. If an iterator yields more elements than
/// its hint promised and the vector cannot grow, the remaining replacement
/// elements are dropped and the vector is left in a consistent state.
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

        // SAFETY: the vector is alive, and `splice` reserved capacity based on
        // the replacement iterator's size hint.
        unsafe {
            if self.drain.tail_len == 0 {
                let vec = self.drain.vec.as_mut();
                if vec.extend(self.replace_with.by_ref()).is_err() {
                    // OOM while growing during drop: discard the remainder.
                    self.replace_with.by_ref().for_each(drop);
                }
                return;
            }

            // Fill the hole, then make room for one more element at a time.
            // The initial reservation means `move_tail` normally has enough
            // capacity and does not allocate.
            loop {
                let filled = self.drain.fill(&mut self.replace_with);
                if !filled {
                    break;
                }
                if self.drain.move_tail(1).is_err() {
                    // OOM while growing during drop: discard the remainder.
                    self.replace_with.by_ref().for_each(drop);
                    break;
                }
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
