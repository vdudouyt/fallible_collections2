//! Fallible port of `alloc::collections::BinaryHeap` from Rust 1.99.0.
//!
//! The algorithms, `Hole` machinery and iterator types follow the standard
//! library. The generic `Allocator` parameter is replaced by the concrete,
//! size-only [`Alloc`], and every operation that can allocate returns
//! [`ReserveError`].
//!
//! # Fallible API
//!
//! * Constructors take an allocator: [`BinaryHeap::new_in`] and
//!   [`BinaryHeap::with_capacity_in`]. There is no `new()` and no
//!   allocator-free `Default`.
//! * `push`, `reserve`, `reserve_exact`, `shrink_to_fit`, `shrink_to`,
//!   `append`, `extend`, `from_iter_in`, `from_array_in`, `clone_in`,
//!   `clone_from_in`, and `with_capacity_in` return
//!   `Result<_, ReserveError>`.
//! * Non-allocating operations keep the standard names and results: `pop`,
//!   `pop_if`, `peek`, `peek_mut`, `into_vec`, `into_sorted_vec`, `drain`,
//!   `drain_sorted`, `retain`, `clear`, `iter`, `into_iter_sorted`.
//! * The infallible `Clone`, `Extend`, `FromIterator`, `Default`, and
//!   `From<[T; N]>` traits are not provided because they cannot report an
//!   allocation failure. Their fallible inherent replacements are the
//!   `*_in` methods above. `From<Vec<T>>` and `From<BinaryHeap<T>> for
//!   Vec<T>` are provided because they never allocate.
//!
//! # Panic freedom
//!
//! The library code in this module contains no `panic!`, `assert!`,
//! `debug_assert!`, `unwrap`, `expect`, or `unreachable!`. There are no
//! public-API panics: allocation failures are reported through
//! [`ReserveError`], and the non-allocating operations are total.
//!
//! As in the standard library, the ordering of elements is a *logic error*
//! if it is changed while they are in the heap (for example through interior
//! mutability). The resulting behavior is unspecified but memory-safe, and
//! may include incorrect results or leaks. A user-provided `Ord`
//! implementation may of course panic; this module does not add any
//! assertions about it and does not turn such panic into abort or undefined
//! behavior. The `Hole` type restores the moved-out element on unwind, so
//! the heap contents stay intact (in an arbitrary order) when a comparison
//! panics.

use core::fmt;
use core::iter::FusedIterator;
use core::mem::{self, ManuallyDrop, swap};
use core::num::NonZero;
use core::ops::{Deref, DerefMut};
use core::ptr;
use core::slice;

use crate::alloc::Alloc;
use crate::raw_vec::ReserveError;
use crate::vec::{self, Vec};

/// A priority queue implemented with a binary heap.
///
/// This is a max-heap. Allocating operations are fallible; see the
/// [module documentation] for the API differences from
/// `std::collections::BinaryHeap`.
///
/// [module documentation]: self
pub struct BinaryHeap<T> {
    data: Vec<T>,
}

/// Structure wrapping a mutable reference to the greatest item on a
/// `BinaryHeap`.
///
/// This `struct` is created by the [`peek_mut`] method on [`BinaryHeap`].
///
/// [`peek_mut`]: BinaryHeap::peek_mut
pub struct PeekMut<'a, T: 'a + Ord> {
    heap: &'a mut BinaryHeap<T>,
    // If a set_len + sift_down are required, this is Some. If a `&mut T` has
    // not yet been exposed to `peek_mut`'s caller, it is None.
    original_len: Option<NonZero<usize>>,
}

impl<T: Ord + fmt::Debug> fmt::Debug for PeekMut<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // SAFETY: `PeekMut` is only instantiated for non-empty heaps.
        let value = unsafe { self.heap.data.get_unchecked(0) };
        f.debug_tuple("PeekMut").field(value).finish()
    }
}

impl<T: Ord> Drop for PeekMut<'_, T> {
    fn drop(&mut self) {
        if let Some(original_len) = self.original_len {
            // SAFETY: That's how many elements were in the Vec at the time of
            // the `PeekMut::deref_mut` call, and therefore also at the time
            // of the `BinaryHeap::peek_mut` call. Since the `PeekMut` did not
            // end up getting leaked, we are now undoing the leak amplification
            // that `DerefMut` prepared for.
            unsafe { self.heap.data.set_len(original_len.get()) };

            // SAFETY: `PeekMut` is only instantiated for non-empty heaps.
            unsafe { self.heap.sift_down(0) };
        }
    }
}

impl<T: Ord> Deref for PeekMut<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: `PeekMut` is only instantiated for non-empty heaps.
        unsafe { self.heap.data.get_unchecked(0) }
    }
}

impl<T: Ord> DerefMut for PeekMut<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        let len = self.heap.len();
        if len > 1 {
            // Here we preemptively leak all the rest of the underlying vector
            // after the currently max element. If the caller mutates the
            // `&mut T` we're about to give them, and then leaks the
            // `PeekMut`, all these elements will remain leaked. If they don't
            // leak the `PeekMut`, then either `Drop` or `PeekMut::pop` will
            // un-leak the vector elements.
            //
            // This technique is described throughout several other places in
            // the standard library as "leak amplification".
            self.original_len = NonZero::new(len);
            // SAFETY: `len > 1`, so all this does for now is leak elements,
            // which is safe.
            unsafe { self.heap.data.set_len(1) };
        }

        // SAFETY: `PeekMut` is only instantiated for non-empty heaps.
        unsafe { self.heap.data.get_unchecked_mut(0) }
    }
}

impl<'a, T: Ord> PeekMut<'a, T> {
    /// Sifts the current element to its new position.
    ///
    /// Afterwards refers to the new element. Returns whether the element
    /// changed position.
    ///
    /// The condition can be used to upper bound all elements in the heap.
    /// When only few elements are affected, the heap's sort ensures this is
    /// faster than a reconstruction from the raw element list and requires no
    /// additional allocation.
    #[must_use = "is equivalent to dropping and getting a new PeekMut except for return information"]
    pub fn refresh(&mut self) -> bool {
        // The length of the underlying heap is unchanged by sifting down. The
        // value stored for leak amplification thus remains accurate. We erase
        // the leak amplification first because the operation is then
        // equivalent to constructing a new `PeekMut`, and secondly this avoids
        // any future complication where `original_len` being non-empty would
        // be interpreted as the heap having been leak amplified instead of
        // checking the heap itself.
        if let Some(original_len) = self.original_len.take() {
            // SAFETY: This is how many elements were in the Vec at the time of
            // the `BinaryHeap::peek_mut` call.
            unsafe { self.heap.data.set_len(original_len.get()) };

            // The length of the heap did not change by sifting, upholding our
            // own invariants.
            //
            // SAFETY: `PeekMut` is only instantiated for non-empty heaps.
            (unsafe { self.heap.sift_down(0) }) != 0
        } else {
            // The element was not modified through this `PeekMut` yet.
            false
        }
    }

    /// Removes the peeked value from the heap and returns it.
    pub fn pop(mut this: PeekMut<'a, T>) -> T {
        if let Some(original_len) = this.original_len.take() {
            // SAFETY: This is how many elements were in the Vec at the time of
            // the `BinaryHeap::peek_mut` call.
            unsafe { this.heap.data.set_len(original_len.get()) };

            // Unlike in `Drop`, here we don't also need to do a `sift_down`
            // even if the caller could've mutated the element. It is removed
            // from the heap on the next line and `pop` is not sensitive to
            // its value.
        }

        // SAFETY: Having a `PeekMut` proves that the associated binary heap is
        // non-empty, so the `pop` operation will not fail.
        unsafe { this.heap.pop_unchecked() }
    }
}

/// `RebuildOnDrop` rebuilds the tail of the heap when dropped. It is used to
/// keep the heap invariant intact if a comparison panics or an allocation
/// fails halfway through `retain`/`extend`/`clone_from_in`.
struct RebuildOnDrop<'a, T: Ord> {
    heap: &'a mut BinaryHeap<T>,
    rebuild_from: usize,
}

impl<T: Ord> Drop for RebuildOnDrop<'_, T> {
    fn drop(&mut self) {
        self.heap.rebuild_tail(self.rebuild_from);
    }
}

impl<T> BinaryHeap<T> {
    /// Creates an empty `BinaryHeap` as a max-heap, using `alloc` as the
    /// allocator.
    #[must_use]
    pub const fn new_in(alloc: Alloc) -> BinaryHeap<T> {
        BinaryHeap {
            data: Vec::new_in(alloc),
        }
    }

    /// Creates an empty `BinaryHeap` with at least the specified capacity,
    /// using `alloc` as the allocator.
    ///
    /// The binary heap will be able to hold at least `capacity` elements
    /// without reallocating. The allocator may reserve more space.
    pub fn with_capacity_in(capacity: usize, alloc: Alloc) -> Result<BinaryHeap<T>, ReserveError> {
        Ok(BinaryHeap {
            data: Vec::with_capacity_in(capacity, alloc)?,
        })
    }

    /// Creates a `BinaryHeap` using the supplied `vec`. This does not rebuild
    /// the heap, so `vec` must already be a max-heap.
    ///
    /// # Safety
    ///
    /// The supplied `vec` must be a max-heap, i.e. for all indices
    /// `0 < i < vec.len()`, `vec[(i - 1) / 2] >= vec[i]`.
    #[must_use]
    pub unsafe fn from_raw_vec(vec: Vec<T>) -> BinaryHeap<T> {
        BinaryHeap { data: vec }
    }

    /// Returns a reference to the underlying allocator.
    #[inline]
    pub const fn allocator(&self) -> Alloc {
        self.data.allocator()
    }

    /// Returns the length of the binary heap.
    #[must_use]
    #[inline]
    pub const fn len(&self) -> usize {
        self.data.len()
    }

    /// Checks if the binary heap is empty.
    #[must_use]
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the number of elements the binary heap can hold without
    /// reallocating.
    #[must_use]
    #[inline]
    pub const fn capacity(&self) -> usize {
        self.data.capacity()
    }

    /// Returns a slice of all values in the underlying vector, in arbitrary
    /// order.
    #[must_use]
    #[inline]
    pub const fn as_slice(&self) -> &[T] {
        self.data.as_slice()
    }

    /// Returns a mutable slice of all values in the underlying vector.
    ///
    /// # Safety
    ///
    /// The caller must ensure that the slice remains a max-heap, i.e. for all
    /// indices `0 < i < slice.len()`, `slice[(i - 1) / 2] >= slice[i]`,
    /// before the borrow ends and the binary heap is used.
    #[must_use]
    #[inline]
    pub unsafe fn as_mut_slice(&mut self) -> &mut [T] {
        self.data.as_mut_slice()
    }

    /// Consumes the `BinaryHeap` and returns the underlying vector in
    /// arbitrary order.
    #[must_use = "`self` will be dropped if the result is not used"]
    #[inline]
    pub fn into_vec(self) -> Vec<T> {
        self.data
    }

    /// Reserves the minimum capacity for at least `additional` elements more
    /// than the current length.
    ///
    /// Unlike [`reserve`](Self::reserve), this will not deliberately
    /// over-allocate to speculatively avoid frequent allocations. Does nothing
    /// if the capacity is already sufficient. Returns [`ReserveError`] if the
    /// capacity overflows or the allocator reports a failure; the contents of
    /// the heap are preserved in that case.
    pub fn reserve_exact(&mut self, additional: usize) -> Result<(), ReserveError> {
        self.data.reserve_exact(additional)
    }

    /// Reserves capacity for at least `additional` elements more than the
    /// current length.
    ///
    /// The allocator may reserve more space to speculatively avoid frequent
    /// allocations. Does nothing if the capacity is already sufficient.
    /// Returns [`ReserveError`] if the capacity overflows or the allocator
    /// reports a failure; the contents of the heap are preserved in that case.
    pub fn reserve(&mut self, additional: usize) -> Result<(), ReserveError> {
        self.data.reserve(additional)
    }

    /// Discards as much additional capacity as possible.
    ///
    /// Shrinking may reallocate, so this is fallible. On error the heap and
    /// its allocation are left untouched.
    pub fn shrink_to_fit(&mut self) -> Result<(), ReserveError> {
        self.data.shrink_to_fit()
    }

    /// Discards capacity with a lower bound.
    ///
    /// The capacity will remain at least as large as both the length and the
    /// supplied value. If the current capacity is less than the lower limit,
    /// this is a no-op. Shrinking may reallocate, so this is fallible.
    #[inline]
    pub fn shrink_to(&mut self, min_capacity: usize) -> Result<(), ReserveError> {
        self.data.shrink_to(min_capacity)
    }

    /// Returns an iterator visiting all values in the underlying vector, in
    /// arbitrary order.
    #[inline]
    pub fn iter(&self) -> Iter<'_, T> {
        Iter {
            iter: self.data.as_slice().iter(),
        }
    }

    /// Clears the binary heap, returning an iterator over the removed
    /// elements in arbitrary order. If the iterator is dropped before being
    /// fully consumed, it drops the remaining elements in arbitrary order.
    #[inline]
    pub fn drain(&mut self) -> Drain<'_, T> {
        let len = self.data.len();
        // SAFETY: the full range `0..len` is always valid.
        Drain {
            iter: unsafe { self.data.drain_unchecked(0, len) },
        }
    }

    /// Drops all items from the binary heap.
    #[inline]
    pub fn clear(&mut self) {
        self.data.clear();
    }
}

impl<T: Clone> BinaryHeap<T> {
    /// Clones the heap, allocating with `alloc`.
    ///
    /// The data is already a max-heap, so the clone is one as well and no
    /// rebuilding is needed.
    pub fn clone_in(&self, alloc: Alloc) -> Result<BinaryHeap<T>, ReserveError> {
        Ok(BinaryHeap {
            data: self.data.clone_in(alloc)?,
        })
    }
}

impl<T: Ord> BinaryHeap<T> {
    /// Creates a `BinaryHeap` from an iterator, allocating with `alloc`.
    pub fn from_iter_in<I>(iter: I, alloc: Alloc) -> Result<BinaryHeap<T>, ReserveError>
    where
        I: IntoIterator<Item = T>,
    {
        let data = Vec::from_iter_in(iter, alloc)?;
        Ok(Self::from(data))
    }

    /// Creates a `BinaryHeap` from an array, allocating with `alloc`.
    pub fn from_array_in<const N: usize>(
        array: [T; N],
        alloc: Alloc,
    ) -> Result<BinaryHeap<T>, ReserveError> {
        let data = Vec::from_array_in(array, alloc)?;
        Ok(Self::from(data))
    }

    /// Overwrites the contents of `self` with a clone of the contents of
    /// `source`, allocating with `alloc`.
    ///
    /// If an allocation or clone fails, the heap is rebuilt from whatever
    /// elements were copied before the failure, so the heap invariant is
    /// preserved (the partially copied elements need not be the same set as
    /// `source`).
    pub fn clone_from_in(&mut self, source: &Self, alloc: Alloc) -> Result<(), ReserveError>
    where
        T: Clone,
    {
        // `Vec::clone_from_in` clears `self` first, so on failure the heap can
        // contain an arbitrary prefix of cloned elements. `rebuild_tail(0)`
        // turns that prefix into a valid heap both on success and on unwind.
        let guard = RebuildOnDrop {
            rebuild_from: 0,
            heap: self,
        };
        guard.heap.data.clone_from_in(&source.data, alloc)
    }

    /// Returns a mutable reference to the greatest item in the binary heap, or
    /// `None` if it is empty.
    ///
    /// Note: If the `PeekMut` value is leaked, some heap elements might get
    /// leaked along with it, but the remaining elements will remain a valid
    /// heap.
    pub fn peek_mut(&mut self) -> Option<PeekMut<'_, T>> {
        if self.is_empty() {
            None
        } else {
            Some(PeekMut {
                heap: self,
                original_len: None,
            })
        }
    }

    /// Removes the greatest item from the binary heap and returns it, or
    /// `None` if it is empty.
    pub fn pop(&mut self) -> Option<T> {
        if self.is_empty() {
            None
        } else {
            // SAFETY: just checked that the heap is non-empty.
            Some(unsafe { self.pop_unchecked() })
        }
    }

    /// Removes the greatest item.
    ///
    /// # Safety
    ///
    /// The heap must be non-empty.
    unsafe fn pop_unchecked(&mut self) -> T {
        let len = self.data.len();
        // SAFETY: the caller guarantees `len > 0`, and the last element is
        // initialized.
        unsafe { self.data.set_len(len - 1) };
        // SAFETY: `len - 1 < len` and that slot is still initialized.
        let mut item = unsafe { ptr::read(self.data.as_ptr().add(len - 1)) };
        if len > 1 {
            // SAFETY: `len > 1` means the remaining heap is non-empty, so
            // `data[0]` is initialized and distinct from the moved-out slot.
            unsafe { ptr::swap(&mut item, self.data.as_mut_ptr()) };
            // SAFETY: index 0 is within the remaining heap.
            unsafe { self.sift_down_to_bottom(0) };
        }
        item
    }

    /// Removes and returns the greatest item from the binary heap if the
    /// predicate returns `true`, or `None` if the predicate returns `false`
    /// or the heap is empty (the predicate will not be called in that case).
    pub fn pop_if(&mut self, predicate: impl FnOnce(&T) -> bool) -> Option<T> {
        let first = self.peek()?;
        if predicate(first) { self.pop() } else { None }
    }

    /// Pushes an item onto the binary heap.
    ///
    /// If the allocation fails, [`ReserveError`] is returned, the item is
    /// dropped, and the heap is unchanged.
    pub fn push(&mut self, item: T) -> Result<(), ReserveError> {
        let old_len = self.len();
        self.data.push(item)?;
        // SAFETY: Since we pushed a new item it means that
        // `old_len = self.len() - 1 < self.len()`.
        unsafe { self.sift_up(0, old_len) };
        Ok(())
    }

    /// Consumes the `BinaryHeap` and returns a vector in sorted (ascending)
    /// order.
    #[must_use = "`self` will be dropped if the result is not used"]
    pub fn into_sorted_vec(mut self) -> Vec<T> {
        let mut end = self.len();
        while end > 1 {
            end -= 1;
            // SAFETY: `end` goes from `self.len() - 1` to 1 (both included),
            // so it's always a valid index to access. It is safe to access
            // index 0 (i.e. `ptr`), because `1 <= end < self.len()`, which
            // means `self.len() >= 2`.
            unsafe {
                let ptr = self.data.as_mut_ptr();
                ptr::swap(ptr, ptr.add(end));
            }
            // SAFETY: `end` goes from `self.len() - 1` to 1 (both included)
            // so `0 < end < self.len()`.
            unsafe { self.sift_down_range(0, end) };
        }
        self.into_vec()
    }

    /// Moves all the elements of `other` into `self`, leaving `other` empty.
    ///
    /// If the allocation fails, [`ReserveError`] is returned. Both heaps
    /// remain valid max-heaps (their contents may have been swapped as part of
    /// the standard library's size optimization).
    pub fn append(&mut self, other: &mut Self) -> Result<(), ReserveError> {
        if self.len() < other.len() {
            swap(self, other);
        }

        let start = self.data.len();

        self.data.append(&mut other.data)?;

        self.rebuild_tail(start);
        Ok(())
    }

    /// Clears the binary heap, returning an iterator over the removed elements
    /// in heap order. If the iterator is dropped before being fully consumed,
    /// it drops the remaining elements in heap order.
    #[inline]
    pub fn drain_sorted(&mut self) -> DrainSorted<'_, T> {
        DrainSorted { inner: self }
    }

    /// Retains only the elements specified by the predicate.
    ///
    /// In other words, removes all elements `e` for which `f(&e)` returns
    /// `false`. The elements are visited in unsorted (and unspecified) order.
    pub fn retain<F>(&mut self, mut f: F)
    where
        F: FnMut(&T) -> bool,
    {
        // `rebuild_from` will be updated to the first touched element below,
        // and the rebuild will only be done for the tail.
        let mut guard = RebuildOnDrop {
            rebuild_from: self.len(),
            heap: self,
        };
        let mut i = 0;

        guard.heap.data.retain(|e| {
            let keep = f(e);
            if !keep && i < guard.rebuild_from {
                guard.rebuild_from = i;
            }
            i += 1;
            keep
        });
    }

    /// Returns an iterator which retrieves elements in heap order.
    ///
    /// This method consumes the original heap.
    pub fn into_iter_sorted(self) -> IntoIterSorted<T> {
        IntoIterSorted { inner: self }
    }

    /// Pushes all elements produced by an iterator onto the binary heap.
    ///
    /// If an allocation fails, [`ReserveError`] is returned. Elements that
    /// were already appended are kept and the heap invariant is restored
    /// before returning.
    pub fn extend<I: IntoIterator<Item = T>>(&mut self, iter: I) -> Result<(), ReserveError> {
        let guard = RebuildOnDrop {
            rebuild_from: self.len(),
            heap: self,
        };
        guard.heap.data.extend(iter)
    }

    /// Returns the greatest item in the binary heap, or `None` if it is empty.
    #[must_use]
    #[inline]
    pub fn peek(&self) -> Option<&T> {
        self.data.first()
    }

    // The implementations of `sift_up` and `sift_down` use unsafe blocks in
    // order to move an element out of the vector (leaving behind a hole),
    // shift along the others and move the removed element back into the
    // vector at the final location of the hole.
    //
    // The `Hole` type is used to represent this, and makes sure the hole is
    // filled back at the end of its scope, even on panic. Using a hole reduces
    // the constant factor compared to using swaps, which involves twice as
    // many moves.

    /// # Safety
    ///
    /// The caller must guarantee that `pos < self.len()`.
    ///
    /// Returns the new position of the element.
    unsafe fn sift_up(&mut self, start: usize, pos: usize) -> usize {
        // Take out the value at `pos` and create a hole.
        // SAFETY: The caller guarantees that `pos < self.len()`.
        let mut hole = unsafe { Hole::new(&mut self.data, pos) };

        while hole.pos() > start {
            let parent = (hole.pos() - 1) / 2;

            // SAFETY: `hole.pos() > start >= 0`, which means
            // `hole.pos() > 0` and so `hole.pos() - 1` can't underflow.
            // This guarantees that `parent < hole.pos()` so it's a valid
            // index and also `!= hole.pos()`.
            if hole.element() <= unsafe { hole.get(parent) } {
                break;
            }

            // SAFETY: Same as above.
            unsafe { hole.move_to(parent) };
        }

        hole.pos()
    }

    /// Takes an element at `pos` and moves it down the heap while its
    /// children are larger.
    ///
    /// Returns the new position of the element.
    ///
    /// # Safety
    ///
    /// The caller must guarantee that `pos < end <= self.len()`.
    unsafe fn sift_down_range(&mut self, pos: usize, end: usize) -> usize {
        // SAFETY: The caller guarantees that `pos < end <= self.len()`.
        let mut hole = unsafe { Hole::new(&mut self.data, pos) };
        // Saturating arithmetic keeps the `2 * pos + 1` computation total even
        // for the theoretical ZST case where `len` approaches `usize::MAX`.
        // For every realistic length this is identical to `2 * pos + 1`.
        let mut child = hole.pos().saturating_mul(2).saturating_add(1);

        // Loop invariant: `child == 2 * hole.pos() + 1`.
        while child <= end.saturating_sub(2) {
            // Compare with the greater of the two children.
            //
            // SAFETY: `child < end - 1 < self.len()` and
            // `child + 1 < end <= self.len()`, so they're valid indices.
            // `child == 2 * hole.pos() + 1 != hole.pos()` and
            // `child + 1 == 2 * hole.pos() + 2 != hole.pos()`.
            child += unsafe { hole.get(child) <= hole.get(child + 1) } as usize;

            // If we are already in order, stop.
            //
            // SAFETY: `child` is now either the old `child` or the old
            // `child + 1`. We already proved that both are `< self.len()` and
            // `!= hole.pos()`.
            if hole.element() >= unsafe { hole.get(child) } {
                return hole.pos();
            }

            // SAFETY: Same as above.
            unsafe { hole.move_to(child) };
            child = hole.pos().saturating_mul(2).saturating_add(1);
        }

        // SAFETY: `&&` short circuits, which means that in the second
        // condition it's already true that `child == end - 1 < self.len()`.
        // `end > 0` because the caller guarantees `pos < end`.
        if child == end - 1 && hole.element() < unsafe { hole.get(child) } {
            // SAFETY: `child` is already proven to be a valid index and
            // `child == 2 * hole.pos() + 1 != hole.pos()`.
            unsafe { hole.move_to(child) };
        }

        hole.pos()
    }

    /// # Safety
    ///
    /// The caller must guarantee that `pos < self.len()`.
    unsafe fn sift_down(&mut self, pos: usize) -> usize {
        let len = self.len();
        // SAFETY: `pos < len` is guaranteed by the caller, and obviously
        // `len = self.len() <= self.len()`.
        unsafe { self.sift_down_range(pos, len) }
    }

    /// Takes an element at `pos` and moves it all the way down the heap, then
    /// sifts it up to its position.
    ///
    /// Note: This is faster when the element is known to be large / should be
    /// closer to the bottom.
    ///
    /// # Safety
    ///
    /// The caller must guarantee that `pos < self.len()`.
    unsafe fn sift_down_to_bottom(&mut self, mut pos: usize) {
        let end = self.len();
        let start = pos;

        // SAFETY: The caller guarantees that `pos < self.len()`.
        let mut hole = unsafe { Hole::new(&mut self.data, pos) };
        let mut child = hole.pos().saturating_mul(2).saturating_add(1);

        // Loop invariant: `child == 2 * hole.pos() + 1`.
        while child <= end.saturating_sub(2) {
            // SAFETY: `child < end - 1 < self.len()` and
            // `child + 1 < end <= self.len()`, so they're valid indices.
            // `child == 2 * hole.pos() + 1 != hole.pos()` and
            // `child + 1 == 2 * hole.pos() + 2 != hole.pos()`.
            child += unsafe { hole.get(child) <= hole.get(child + 1) } as usize;

            // SAFETY: Same as above.
            unsafe { hole.move_to(child) };
            child = hole.pos().saturating_mul(2).saturating_add(1);
        }

        // `end > 0` because the caller guarantees `pos < end`.
        if child == end - 1 {
            // SAFETY: `child == end - 1 < self.len()`, so it's a valid index
            // and `child == 2 * hole.pos() + 1 != hole.pos()`.
            unsafe { hole.move_to(child) };
        }
        pos = hole.pos();
        drop(hole);

        // SAFETY: `pos` is the position in the hole and was already proven to
        // be a valid index.
        unsafe { self.sift_up(start, pos) };
    }

    /// Rebuild assuming `data[0..start]` is still a proper heap.
    fn rebuild_tail(&mut self, start: usize) {
        if start == self.len() {
            return;
        }

        let tail_len = self.len() - start;

        #[inline(always)]
        fn log2_fast(x: usize) -> usize {
            // `x` is only used when it is positive; `max(1)` keeps this total
            // even if a future caller violates that.
            (usize::BITS - x.max(1).leading_zeros() - 1) as usize
        }

        // `rebuild` takes `O(self.len())` operations and about
        // `2 * self.len()` comparisons in the worst case while repeating
        // `sift_up` takes `O(tail_len * log(start))` operations and about
        // `1 * tail_len * log_2(start)` comparisons in the worst case,
        // assuming `start >= tail_len`. For larger heaps, the crossover point
        // no longer follows this reasoning and was determined empirically.
        let better_to_rebuild = if start < tail_len {
            true
        } else if self.len() <= 2048 {
            2 * self.len() < tail_len * log2_fast(start)
        } else {
            2 * self.len() < tail_len * 11
        };

        if better_to_rebuild {
            self.rebuild();
        } else {
            for i in start..self.len() {
                // SAFETY: The index `i` is always less than `self.len()`.
                unsafe { self.sift_up(0, i) };
            }
        }
    }

    fn rebuild(&mut self) {
        let mut n = self.len() / 2;
        while n > 0 {
            n -= 1;
            // SAFETY: `n` starts from `self.len() / 2` and goes down to 0.
            // The only case when `!(n < self.len())` is if `self.len() == 0`,
            // but it's ruled out by the loop condition.
            unsafe { self.sift_down(n) };
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for BinaryHeap<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// Hole represents a hole in a slice i.e., an index without valid value
/// (because it was moved from or duplicated).
///
/// In drop, `Hole` will restore the slice by filling the hole position with
/// the value that was originally removed.
struct Hole<'a, T: 'a> {
    data: &'a mut [T],
    elt: ManuallyDrop<T>,
    pos: usize,
}

impl<'a, T> Hole<'a, T> {
    /// Creates a new `Hole` at index `pos`.
    ///
    /// # Safety
    ///
    /// `pos` must be within the data slice.
    #[inline]
    unsafe fn new(data: &'a mut [T], pos: usize) -> Self {
        // SAFETY: `pos` is inside the slice by the caller's contract.
        let elt = unsafe { ptr::read(data.get_unchecked(pos)) };
        Hole {
            data,
            elt: ManuallyDrop::new(elt),
            pos,
        }
    }

    #[inline]
    fn pos(&self) -> usize {
        self.pos
    }

    /// Returns a reference to the element removed.
    #[inline]
    fn element(&self) -> &T {
        &self.elt
    }

    /// Returns a reference to the element at `index`.
    ///
    /// # Safety
    ///
    /// `index` must be within the data slice and not equal to `pos`.
    #[inline]
    unsafe fn get(&self, index: usize) -> &T {
        // SAFETY: guaranteed by the caller.
        unsafe { self.data.get_unchecked(index) }
    }

    /// Moves the hole to a new location.
    ///
    /// # Safety
    ///
    /// `index` must be within the data slice and not equal to `pos`.
    #[inline]
    unsafe fn move_to(&mut self, index: usize) {
        unsafe {
            let ptr = self.data.as_mut_ptr();
            let index_ptr: *const _ = ptr.add(index);
            let hole_ptr = ptr.add(self.pos);
            ptr::copy_nonoverlapping(index_ptr, hole_ptr, 1);
        }
        self.pos = index;
    }
}

impl<T> Drop for Hole<'_, T> {
    #[inline]
    fn drop(&mut self) {
        // Fill the hole again.
        // SAFETY: `self.pos` is a valid index (invariant of `Hole`).
        unsafe {
            let pos = self.pos;
            ptr::copy_nonoverlapping(&*self.elt, self.data.get_unchecked_mut(pos), 1);
        }
    }
}

/// An iterator over the elements of a `BinaryHeap`.
///
/// This `struct` is created by [`BinaryHeap::iter()`].
pub struct Iter<'a, T: 'a> {
    iter: slice::Iter<'a, T>,
}

impl<T> Default for Iter<'_, T> {
    /// Creates an empty `binary_heap::Iter`.
    fn default() -> Self {
        Iter {
            iter: Default::default(),
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Iter<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Iter").field(&self.iter.as_slice()).finish()
    }
}

impl<T> Clone for Iter<'_, T> {
    fn clone(&self) -> Self {
        Iter {
            iter: self.iter.clone(),
        }
    }
}

impl<'a, T> Iterator for Iter<'a, T> {
    type Item = &'a T;

    #[inline]
    fn next(&mut self) -> Option<&'a T> {
        self.iter.next()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }

    #[inline]
    fn last(self) -> Option<&'a T> {
        self.iter.last()
    }
}

impl<'a, T> DoubleEndedIterator for Iter<'a, T> {
    #[inline]
    fn next_back(&mut self) -> Option<&'a T> {
        self.iter.next_back()
    }
}

impl<T> ExactSizeIterator for Iter<'_, T> {}

impl<T> FusedIterator for Iter<'_, T> {}

/// An owning iterator over the elements of a `BinaryHeap`.
///
/// This `struct` is created by `BinaryHeap::into_iter` (provided by the
/// [`IntoIterator`] trait).
///
/// Unlike the standard library, this iterator is not `Clone`: cloning it
/// allocates, and the infallible `Clone` trait cannot report allocation
/// failure. Use [`IntoIter::clone_in`] instead.
pub struct IntoIter<T> {
    iter: vec::IntoIter<T>,
}

impl<T> IntoIter<T> {
    /// Returns a reference to the underlying allocator.
    pub fn allocator(&self) -> Alloc {
        self.iter.allocator()
    }

    /// Clones the remaining elements into a new iterator, allocating with
    /// `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError>
    where
        T: Clone,
    {
        Ok(IntoIter {
            iter: self.iter.clone_in(alloc)?,
        })
    }
}

impl<T: fmt::Debug> fmt::Debug for IntoIter<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("IntoIter")
            .field(&self.iter.as_slice())
            .finish()
    }
}

impl<T> Iterator for IntoIter<T> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        self.iter.next()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }
}

impl<T> DoubleEndedIterator for IntoIter<T> {
    #[inline]
    fn next_back(&mut self) -> Option<T> {
        self.iter.next_back()
    }
}

impl<T> ExactSizeIterator for IntoIter<T> {}

impl<T> FusedIterator for IntoIter<T> {}

/// An iterator which retrieves elements from a `BinaryHeap` in heap order.
///
/// This `struct` is created by [`BinaryHeap::into_iter_sorted()`].
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct IntoIterSorted<T> {
    inner: BinaryHeap<T>,
}

impl<T> IntoIterSorted<T> {
    /// Returns a reference to the underlying allocator.
    pub fn allocator(&self) -> Alloc {
        self.inner.allocator()
    }

    /// Clones the remaining elements, allocating with `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError>
    where
        T: Clone + Ord,
    {
        Ok(IntoIterSorted {
            inner: self.inner.clone_in(alloc)?,
        })
    }
}

impl<T: fmt::Debug> fmt::Debug for IntoIterSorted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("IntoIterSorted").field(&self.inner).finish()
    }
}

impl<T: Ord> Iterator for IntoIterSorted<T> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        self.inner.pop()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let exact = self.inner.len();
        (exact, Some(exact))
    }
}

impl<T: Ord> ExactSizeIterator for IntoIterSorted<T> {}

impl<T: Ord> FusedIterator for IntoIterSorted<T> {}

/// A draining iterator over the elements of a `BinaryHeap`.
///
/// This `struct` is created by [`BinaryHeap::drain()`].
pub struct Drain<'a, T: 'a> {
    iter: vec::Drain<'a, T>,
}

impl<T: fmt::Debug> fmt::Debug for Drain<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Drain").field(&self.iter.as_slice()).finish()
    }
}

impl<T> Drain<'_, T> {
    /// Returns a reference to the underlying allocator.
    pub fn allocator(&self) -> Alloc {
        self.iter.allocator()
    }
}

impl<T> Iterator for Drain<'_, T> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        self.iter.next()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }
}

impl<T> DoubleEndedIterator for Drain<'_, T> {
    #[inline]
    fn next_back(&mut self) -> Option<T> {
        self.iter.next_back()
    }
}

impl<T> ExactSizeIterator for Drain<'_, T> {}

impl<T> FusedIterator for Drain<'_, T> {}

/// A draining iterator over the elements of a `BinaryHeap` in heap order.
///
/// This `struct` is created by [`BinaryHeap::drain_sorted()`].
pub struct DrainSorted<'a, T: Ord> {
    inner: &'a mut BinaryHeap<T>,
}

impl<T: Ord> DrainSorted<'_, T> {
    /// Returns a reference to the underlying allocator.
    pub fn allocator(&self) -> Alloc {
        self.inner.allocator()
    }
}

impl<T: Ord + fmt::Debug> fmt::Debug for DrainSorted<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("DrainSorted").field(&self.inner).finish()
    }
}

impl<T: Ord> Drop for DrainSorted<'_, T> {
    /// Removes heap elements in heap order.
    fn drop(&mut self) {
        struct DropGuard<'r, 'a, T: Ord>(&'r mut DrainSorted<'a, T>);

        impl<T: Ord> Drop for DropGuard<'_, '_, T> {
            fn drop(&mut self) {
                while self.0.inner.pop().is_some() {}
            }
        }

        while let Some(item) = self.inner.pop() {
            let guard = DropGuard(self);
            drop(item);
            mem::forget(guard);
        }
    }
}

impl<T: Ord> Iterator for DrainSorted<'_, T> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        self.inner.pop()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let exact = self.inner.len();
        (exact, Some(exact))
    }
}

impl<T: Ord> ExactSizeIterator for DrainSorted<'_, T> {}

impl<T: Ord> FusedIterator for DrainSorted<'_, T> {}

impl<T: Ord> From<Vec<T>> for BinaryHeap<T> {
    /// Converts a `Vec<T>` into a `BinaryHeap<T>`.
    ///
    /// This conversion happens in-place, and has *O*(*n*) time complexity.
    fn from(vec: Vec<T>) -> BinaryHeap<T> {
        let mut heap = BinaryHeap { data: vec };
        heap.rebuild();
        heap
    }
}

impl<T> From<BinaryHeap<T>> for Vec<T> {
    /// Converts a `BinaryHeap<T>` into a `Vec<T>`.
    ///
    /// This conversion requires no data movement or allocation, and has
    /// constant time complexity.
    fn from(heap: BinaryHeap<T>) -> Vec<T> {
        heap.data
    }
}

impl<T> IntoIterator for BinaryHeap<T> {
    type Item = T;
    type IntoIter = IntoIter<T>;

    /// Creates a consuming iterator, that is, one that moves each value out of
    /// the binary heap in arbitrary order. The binary heap cannot be used
    /// after calling this.
    fn into_iter(self) -> IntoIter<T> {
        IntoIter {
            iter: self.data.into_iter(),
        }
    }
}

impl<'a, T> IntoIterator for &'a BinaryHeap<T> {
    type Item = &'a T;
    type IntoIter = Iter<'a, T>;

    fn into_iter(self) -> Iter<'a, T> {
        self.iter()
    }
}

////////////////////////////////////////////////////////////////////////////
// Auto traits
////////////////////////////////////////////////////////////////////////////

// The standard library derives these traits automatically. This port stores
// the buffer in a `Vec` whose `RawVec` uses `NonNull`, and the iterator types
// wrap the corresponding `vec` iterator types. Those raw pointers are
// processed with the usual ownership convention: a container may be sent to
// another thread when its elements may be, and shared through `&` when its
// elements may be shared.
unsafe impl<T: Send> Send for BinaryHeap<T> {}
unsafe impl<T: Sync> Sync for BinaryHeap<T> {}

unsafe impl<T: Send + Ord> Send for PeekMut<'_, T> {}
unsafe impl<T: Sync + Ord> Sync for PeekMut<'_, T> {}

unsafe impl<T: Send> Send for IntoIter<T> {}
unsafe impl<T: Sync> Sync for IntoIter<T> {}

unsafe impl<T: Send> Send for IntoIterSorted<T> {}
unsafe impl<T: Sync> Sync for IntoIterSorted<T> {}

unsafe impl<T: Sync> Send for Iter<'_, T> {}
unsafe impl<T: Sync> Sync for Iter<'_, T> {}

unsafe impl<T: Send> Send for Drain<'_, T> {}
unsafe impl<T: Sync> Sync for Drain<'_, T> {}

unsafe impl<T: Send + Ord> Send for DrainSorted<'_, T> {}
unsafe impl<T: Sync + Ord> Sync for DrainSorted<'_, T> {}
