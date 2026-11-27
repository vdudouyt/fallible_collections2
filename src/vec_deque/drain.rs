use core::iter::FusedIterator;
use core::marker::PhantomData;
use core::mem;
use core::ptr::NonNull;
use core::{fmt, ptr};

use super::VecDeque;
use super::index::WrappedIndex;

/// A draining iterator over the elements of a `VecDeque`.
///
/// This `struct` is created by [`VecDeque::drain`](super::VecDeque::drain).
pub struct Drain<'a, T: 'a> {
    // We can't just use a `&mut VecDeque<T>`, as that would make `Drain`
    // invariant over `T` and we want it to be covariant instead.
    pub(super) deque: NonNull<VecDeque<T>>,
    // `drain_start` is stored in `deque.len`.
    pub(super) drain_len: usize,
    // Index into the logical array, not the physical one (always lies in
    // `[0..deque.len)`).
    pub(super) idx: usize,
    // Number of elements after the drained range.
    pub(super) tail_len: usize,
    pub(super) remaining: usize,
    // Needed to make `Drain` covariant over `T`.
    _marker: PhantomData<&'a T>,
}

impl<'a, T> Drain<'a, T> {
    pub(super) unsafe fn new(
        deque: &'a mut VecDeque<T>,
        drain_start: usize,
        drain_len: usize,
    ) -> Self {
        let orig_len = mem::replace(&mut deque.len, drain_start);
        let tail_len = orig_len - drain_start - drain_len;
        Drain {
            deque: NonNull::from(deque),
            drain_len,
            idx: drain_start,
            tail_len,
            remaining: drain_len,
            _marker: PhantomData,
        }
    }

    /// Only returns pointers to the slices, as that's all we need to drop
    /// them. May only be called if `self.remaining != 0`.
    pub(super) unsafe fn as_slices(&self) -> (*mut [T], *mut [T]) {
        // SAFETY: the deque is alive for the duration of the drain.
        unsafe {
            let deque = self.deque.as_ref();

            // We know that `self.idx + self.remaining <= deque.len <=
            // usize::MAX`, so this won't overflow.
            let logical_remaining_range = self.idx..self.idx + self.remaining;

            // SAFETY: `logical_remaining_range` represents the range into the
            // logical buffer of elements that haven't been drained yet, so
            // they're all initialized.
            let (a_range, b_range) =
                deque.slice_ranges(logical_remaining_range.clone(), logical_remaining_range.end);
            (deque.buffer_range(a_range), deque.buffer_range(b_range))
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Drain<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Drain")
            .field(&self.drain_len)
            .field(&self.idx)
            .field(&self.tail_len)
            .field(&self.remaining)
            .finish()
    }
}

// SAFETY: same bounds as the standard library's `Drain`.
unsafe impl<T: Sync> Sync for Drain<'_, T> {}
unsafe impl<T: Send> Send for Drain<'_, T> {}

impl<T> Drop for Drain<'_, T> {
    fn drop(&mut self) {
        struct DropGuard<'r, 'a, T>(&'r mut Drain<'a, T>);

        let guard = DropGuard(self);

        if mem::needs_drop::<T>() && guard.0.remaining != 0 {
            // SAFETY: we just checked that `self.remaining != 0`.
            unsafe {
                let (front, back) = guard.0.as_slices();
                // Since idx is a logical index, we don't need to worry about
                // wrapping.
                guard.0.idx += front.len();
                guard.0.remaining -= front.len();
                ptr::drop_in_place(front);
                guard.0.remaining = 0;
                ptr::drop_in_place(back);
            }
        }

        // Dropping `guard` handles moving the remaining elements into place.
        impl<T> Drop for DropGuard<'_, '_, T> {
            #[inline]
            fn drop(&mut self) {
                if mem::needs_drop::<T>() && self.0.remaining != 0 {
                    // SAFETY: we just checked that `self.remaining != 0`.
                    unsafe {
                        let (front, back) = self.0.as_slices();
                        ptr::drop_in_place(front);
                        ptr::drop_in_place(back);
                    }
                }

                // SAFETY: the deque outlives the drain.
                let source_deque = unsafe { self.0.deque.as_mut() };

                let drain_len = self.0.drain_len;
                let head_len = source_deque.len; // #elements in front of the drain
                let tail_len = self.0.tail_len; // #elements behind the drain
                let new_len = head_len + tail_len;

                if mem::size_of::<T>() == 0 {
                    // No need to copy around any memory if `T` is a ZST.
                    source_deque.len = new_len;
                    return;
                }

                // Fill the hole left by the drain with as few writes as
                // possible.
                //
                // H = "head index" = `deque.head`
                // h = elements in front of the drain
                // d = elements in the drain
                // t = elements behind the drain
                if head_len != 0 && tail_len != 0 {
                    join_head_and_tail_wrapping(source_deque, drain_len, head_len, tail_len);
                    #[cold]
                    fn join_head_and_tail_wrapping<T>(
                        source_deque: &mut VecDeque<T>,
                        drain_len: usize,
                        head_len: usize,
                        tail_len: usize,
                    ) {
                        // Pick whether to move the head or the tail here.
                        let (src, dst, len);
                        if head_len < tail_len {
                            src = source_deque.head;
                            dst = source_deque.to_wrapped_index(drain_len);
                            len = head_len;
                        } else {
                            src = source_deque.to_wrapped_index(head_len + drain_len);
                            dst = source_deque.to_wrapped_index(head_len);
                            len = tail_len;
                        };

                        // SAFETY: `wrap_copy` is safe here because the copied
                        // range is at most half the buffer.
                        unsafe {
                            source_deque.wrap_copy(src, dst, len);
                        }
                    }
                }

                if new_len == 0 {
                    // Special case: if the entire deque was drained, reset the
                    // head back to 0, like `.clear()` does.
                    source_deque.head = WrappedIndex::zero();
                } else if head_len < tail_len {
                    // If we moved the head above, then adjust the head index.
                    source_deque.head = source_deque.to_wrapped_index(drain_len);
                }
                source_deque.len = new_len;
            }
        }
    }
}

impl<T> Iterator for Drain<'_, T> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        if self.remaining == 0 {
            return None;
        }
        // SAFETY: `idx` refers to an initialized, not-yet-drained element.
        let wrapped_idx = unsafe { self.deque.as_ref().to_wrapped_index(self.idx) };
        self.idx += 1;
        self.remaining -= 1;
        // SAFETY: see above.
        Some(unsafe { self.deque.as_mut().buffer_read(wrapped_idx) })
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.remaining;
        (len, Some(len))
    }
}

impl<T> DoubleEndedIterator for Drain<'_, T> {
    #[inline]
    fn next_back(&mut self) -> Option<T> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        // SAFETY: `idx + remaining` refers to an initialized element.
        let wrapped_idx = unsafe {
            self.deque
                .as_ref()
                .to_wrapped_index(self.idx + self.remaining)
        };
        Some(unsafe { self.deque.as_mut().buffer_read(wrapped_idx) })
    }
}

impl<T> ExactSizeIterator for Drain<'_, T> {}

impl<T> FusedIterator for Drain<'_, T> {}
