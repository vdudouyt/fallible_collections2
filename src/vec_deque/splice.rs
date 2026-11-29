use super::Drain;
use crate::raw_vec::ReserveError;
use crate::vec::Vec;

/// A splicing iterator for `VecDeque`.
///
/// This struct is created by [`VecDeque::splice`](super::VecDeque::splice).
///
/// `splice` reserves capacity for the replacement iterator's lower size-hint
/// bound before returning. If the iterator yields more than promised and the
/// deque cannot grow while the guard is dropped, the remaining replacement
/// elements are dropped.
pub struct Splice<'a, I: Iterator + 'a> {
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
        // This will set `drain.remaining` to 0, so its drop won't try to read
        // deallocated memory on drop.
        self.drain.by_ref().for_each(drop);

        // At this point draining is done and the only remaining tasks are
        // splicing and moving things into the final place.
        //
        // SAFETY: the deque is alive for the duration of the splice, and the
        // reserved capacity covers the initial size hint.
        unsafe {
            let tail_len = self.drain.tail_len; // #elements behind the drain

            if tail_len == 0 {
                let deque = self.drain.deque.as_mut();
                if deque.extend(self.replace_with.by_ref()).is_err() {
                    // OOM while growing during drop: discard the remainder.
                    self.replace_with.by_ref().for_each(drop);
                }
                return;
            }

            // First fill the range left by `drain()`.
            if !self.drain.fill(&mut self.replace_with) {
                return;
            }

            // There may be more elements. Use the trusted lower size-hint
            // bound as an estimate; over-estimating is harmless because
            // `Drain::drop` moves the tail back over any unfilled gap.
            // `move_tail` is fallible; if it fails during drop, the remaining
            // replacement elements are discarded.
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
            let alloc = self.drain.deque.as_mut().allocator();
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
        // Let `Drain::drop` move the tail back if necessary and restore
        // `deque.len`.
    }
}

impl<'a, I> core::fmt::Debug for Splice<'a, I>
where
    I: Iterator + core::fmt::Debug,
    I::Item: core::fmt::Debug,
{
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Splice")
            .field("drain", &self.drain)
            .field("replace_with", &self.replace_with)
            .finish()
    }
}

/// Private helper methods for `Splice::drop`.
impl<T> Drain<'_, T> {
    /// The range from `self.deque.len` to `self.deque.len + self.drain_len`
    /// contains elements that have been moved out. Fill that range as much as
    /// possible with new elements from the `replace_with` iterator.
    ///
    /// Returns `true` if we filled the entire range (`replace_with.next()`
    /// didn't return `None`).
    ///
    /// # Safety
    ///
    /// `self.deque` must be valid. `self.deque.len + self.drain_len` must be
    /// at most the deque's capacity.
    unsafe fn fill<I: Iterator<Item = T>>(&mut self, replace_with: &mut I) -> bool {
        // SAFETY: the caller guarantees the deque is alive.
        let deque = unsafe { self.deque.as_mut() };
        let range_start = deque.len;
        let range_end = range_start + self.drain_len;

        for idx in range_start..range_end {
            if let Some(new_item) = replace_with.next() {
                let index = deque.to_wrapped_index(idx);
                // SAFETY: index is within the reserved capacity.
                unsafe { deque.buffer_write(index, new_item) };
                deque.len += 1;
                self.drain_len -= 1;
            } else {
                return false;
            }
        }
        true
    }

    /// Makes room for inserting `additional` more elements before the tail.
    ///
    /// # Safety
    ///
    /// `self.deque` must be valid.
    unsafe fn move_tail(&mut self, additional: usize) -> Result<(), ReserveError> {
        // SAFETY: the caller guarantees the deque is alive.
        let deque = unsafe { self.deque.as_mut() };

        // `Drain::new` modifies the deque's `len` directly with the start bound
        // of the range passed into `VecDeque::splice`. We reserve space based on
        // the actual length and adjust `len` right after the panicking region.
        let drain_start = deque.len;
        let tail_start = drain_start + self.drain_len;

        // Actual `VecDeque` len = `drain_start + tail_len + drain_len`.
        let actual_len = drain_start + self.tail_len + self.drain_len;
        let new_cap = actual_len
            .checked_add(additional)
            .ok_or(ReserveError::CapacityOverflow)?;
        let old_cap = deque.capacity();

        if new_cap > old_cap {
            deque.buf.reserve(actual_len, additional)?;
            // If `reserve` succeeds, set the `VecDeque` len to its actual len;
            // this is needed to set `deque.head` correctly in
            // `handle_capacity_increase`.
            deque.len = actual_len;
            // SAFETY: the buffer's new capacity is bigger than `old_cap`.
            unsafe {
                deque.handle_capacity_increase(old_cap);
            }
        }

        let new_tail_start = tail_start + additional;
        // SAFETY: the tail is initialized and the new location is in bounds.
        unsafe {
            deque.wrap_copy(
                deque.to_wrapped_index(tail_start),
                deque.to_wrapped_index(new_tail_start),
                self.tail_len,
            );
        }

        // Revert the `VecDeque` len to what it was before.
        deque.len = drain_start;
        self.drain_len += additional;
        Ok(())
    }
}
