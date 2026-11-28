//! Fallible port of `alloc::collections::LinkedList` from Rust 1.99.0.
//!
//! The algorithms and layout invariants follow the standard library. The
//! generic `Allocator` parameter is replaced by the concrete, size-only
//! [`Alloc`], and every operation that allocates a node returns
//! [`ReserveError`].
//!
//! # Fallible API
//!
//! * Constructors take an allocator: [`LinkedList::new_in`]. There is no
//!   `new()` and no allocator-free `Default`.
//! * `push_front`, `push_back`, `push_front_mut`, `push_back_mut`,
//!   `insert_after`, `insert_before`, `extend`, `from_iter_in`, `clone_in`,
//!   and `clone_from_in` return `Result<_, ReserveError>`.
//! * `append` returns `Result<_, ListError>`: it does not allocate, but it
//!   refuses to merge lists that use different allocators (the merged nodes
//!   are later freed through `self`'s allocator).
//! * `split_off` and `remove` return `Result<_, ListError>` instead of
//!   panicking on an out-of-bounds index. Cursor operations that could not
//!   fail in std keep their `Option`/`()` results.
//! * The infallible `Clone`, `Extend`, `FromIterator`, `From`, and `Default`
//!   trait implementations are not provided because they cannot report an
//!   allocation failure. Inherent fallible replacements are provided where
//!   meaningful.
//!
//! # Panic freedom
//!
//! The library code in this module contains no `panic!`, `assert!`,
//! `unwrap`, `expect`, or `unreachable!`. The only unwinding that can occur
//! comes from user code (element destructors or `extract_if` predicates);
//! the list is kept consistent and allocation-safe in that case.

use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::iter::FusedIterator;
use core::marker::PhantomData;
use core::mem;
use core::ptr::{self, NonNull};

use crate::alloc::Alloc;
use crate::raw_vec::{self, ReserveError};

/// Error returned by list operations that can fail for a reason other than
/// allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListError {
    /// An index was outside the list bounds.
    OutOfBounds,
    /// Two lists that would exchange nodes use different allocators.
    AllocatorMismatch,
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ListError::OutOfBounds => f.write_str("index out of bounds"),
            ListError::AllocatorMismatch => f.write_str("allocator mismatch"),
        }
    }
}

impl core::error::Error for ListError {}

/// A doubly-linked list with owned nodes.
///
/// Allocating operations are fallible; see the [module documentation] for the
/// API differences from `std::collections::LinkedList`.
///
/// [module documentation]: self
pub struct LinkedList<T> {
    head: Option<NonNull<Node<T>>>,
    tail: Option<NonNull<Node<T>>>,
    len: usize,
    alloc: Alloc,
    marker: PhantomData<Node<T>>,
}

struct Node<T> {
    next: Option<NonNull<Node<T>>>,
    prev: Option<NonNull<Node<T>>>,
    element: T,
}

/// The detached `(head, tail, len)` triple of a list's nodes.
type NodeParts<T> = (NonNull<Node<T>>, NonNull<Node<T>>, usize);

impl<T> Node<T> {
    fn new(element: T) -> Self {
        Node {
            next: None,
            prev: None,
            element,
        }
    }

    /// Allocates a single node in `alloc` and moves `element` into it.
    ///
    /// On failure `element` is dropped and nothing is leaked.
    fn allocate_in(element: T, alloc: Alloc) -> Result<NonNull<Self>, ReserveError> {
        let node = raw_vec::allocate_raw::<Self>(alloc, 1)?;
        // SAFETY: `node` is a fresh allocation with room for exactly one
        // `Node<T>`.
        unsafe {
            node.as_ptr().write(Node::new(element));
        }
        Ok(node)
    }

    /// Frees a node, returning its element.
    ///
    /// The node allocation is released before this function returns, so a
    /// panicking destructor of `T` cannot leak the node.
    ///
    /// # Safety
    ///
    /// `node` must be a live node allocated by [`Node::allocate_in`] with
    /// `alloc`, and ownership of both the node and its element is transferred
    /// to this function.
    unsafe fn into_element(alloc: Alloc, node: NonNull<Self>) -> T {
        // SAFETY: the caller guarantees a live, initialized node.
        let element = unsafe { ptr::read(ptr::addr_of!((*node.as_ptr()).element)) };
        // SAFETY: the element was moved out, so only the allocation remains.
        unsafe { raw_vec::deallocate_raw(alloc, node) };
        element
    }

    /// Drops a node's element and frees the node.
    ///
    /// A guard frees the node allocation even if the element's destructor
    /// panics.
    ///
    /// # Safety
    ///
    /// `node` must be a live node allocated by [`Node::allocate_in`] with
    /// `alloc`, and ownership of both the node and its element is transferred
    /// to this function.
    unsafe fn free(alloc: Alloc, node: NonNull<Self>) {
        struct DeallocGuard<T> {
            alloc: Alloc,
            node: NonNull<Node<T>>,
        }

        impl<T> Drop for DeallocGuard<T> {
            fn drop(&mut self) {
                // SAFETY: the guard owns the allocation.
                unsafe { raw_vec::deallocate_raw(self.alloc, self.node) };
            }
        }

        let guard = DeallocGuard { alloc, node };
        // SAFETY: the caller guarantees a live, initialized element.
        unsafe { ptr::drop_in_place(ptr::addr_of_mut!((*node.as_ptr()).element)) };
        drop(guard);
    }
}

/// An iterator over the elements of a `LinkedList`.
///
/// This is created by [`LinkedList::iter`].
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct Iter<'a, T: 'a> {
    head: Option<NonNull<Node<T>>>,
    tail: Option<NonNull<Node<T>>>,
    len: usize,
    marker: PhantomData<&'a Node<T>>,
}

impl<T: fmt::Debug> fmt::Debug for Iter<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = mem::ManuallyDrop::new(LinkedList {
            head: self.head,
            tail: self.tail,
            len: self.len,
            alloc: Alloc::SYSTEM,
            marker: PhantomData,
        });
        f.debug_tuple("Iter")
            .field(&*list)
            .field(&self.len)
            .finish()
    }
}

impl<T> Clone for Iter<'_, T> {
    fn clone(&self) -> Self {
        Iter { ..*self }
    }
}

/// A mutable iterator over the elements of a `LinkedList`.
///
/// This is created by [`LinkedList::iter_mut`].
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct IterMut<'a, T: 'a> {
    head: Option<NonNull<Node<T>>>,
    tail: Option<NonNull<Node<T>>>,
    len: usize,
    marker: PhantomData<&'a mut Node<T>>,
}

impl<T: fmt::Debug> fmt::Debug for IterMut<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = mem::ManuallyDrop::new(LinkedList {
            head: self.head,
            tail: self.tail,
            len: self.len,
            alloc: Alloc::SYSTEM,
            marker: PhantomData,
        });
        f.debug_tuple("IterMut")
            .field(&*list)
            .field(&self.len)
            .finish()
    }
}

/// An owning iterator over the elements of a `LinkedList`.
///
/// This is created by calling `IntoIterator::into_iter` on a list.
pub struct IntoIter<T> {
    list: LinkedList<T>,
}

impl<T: fmt::Debug> fmt::Debug for IntoIter<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("IntoIter").field(&self.list).finish()
    }
}

impl<T> LinkedList<T> {
    /// Constructs an empty list using `alloc`.
    #[inline]
    pub const fn new_in(alloc: Alloc) -> Self {
        LinkedList {
            head: None,
            tail: None,
            len: 0,
            alloc,
            marker: PhantomData,
        }
    }

    /// Returns the allocator this list uses.
    #[inline]
    pub fn allocator(&self) -> Alloc {
        self.alloc
    }

    /// Moves all elements from `other` to the end of this list.
    ///
    /// Both lists must use the same allocator, because `self` will later free
    /// the transferred nodes. On mismatch nothing is changed and
    /// [`ListError::AllocatorMismatch`] is returned.
    pub fn append(&mut self, other: &mut Self) -> Result<(), ListError> {
        if !self.alloc.is_same(other.alloc) {
            return Err(ListError::AllocatorMismatch);
        }
        match self.tail {
            None => mem::swap(self, other),
            Some(mut tail) => {
                // `as_mut` is okay here because we have exclusive access to
                // the entirety of both lists.
                if let Some(mut other_head) = other.head.take() {
                    unsafe {
                        tail.as_mut().next = Some(other_head);
                        other_head.as_mut().prev = Some(tail);
                    }
                    self.tail = other.tail.take();
                    self.len += mem::replace(&mut other.len, 0);
                }
            }
        }
        Ok(())
    }

    /// Provides a forward iterator.
    #[inline]
    pub fn iter(&self) -> Iter<'_, T> {
        Iter {
            head: self.head,
            tail: self.tail,
            len: self.len,
            marker: PhantomData,
        }
    }

    /// Provides a forward iterator with mutable references.
    #[inline]
    pub fn iter_mut(&mut self) -> IterMut<'_, T> {
        IterMut {
            head: self.head,
            tail: self.tail,
            len: self.len,
            marker: PhantomData,
        }
    }

    /// Provides a cursor at the front element.
    ///
    /// The cursor points to the "ghost" non-element if the list is empty.
    #[inline]
    #[must_use]
    pub fn cursor_front(&self) -> Cursor<'_, T> {
        Cursor {
            index: 0,
            current: self.head,
            list: self,
        }
    }

    /// Provides a cursor with editing operations at the front element.
    ///
    /// The cursor points to the "ghost" non-element if the list is empty.
    #[inline]
    #[must_use]
    pub fn cursor_front_mut(&mut self) -> CursorMut<'_, T> {
        CursorMut {
            index: 0,
            current: self.head,
            list: self,
        }
    }

    /// Provides a cursor at the back element.
    ///
    /// The cursor points to the "ghost" non-element if the list is empty.
    #[inline]
    #[must_use]
    pub fn cursor_back(&self) -> Cursor<'_, T> {
        Cursor {
            index: self.len.saturating_sub(1),
            current: self.tail,
            list: self,
        }
    }

    /// Provides a cursor with editing operations at the back element.
    ///
    /// The cursor points to the "ghost" non-element if the list is empty.
    #[inline]
    #[must_use]
    pub fn cursor_back_mut(&mut self) -> CursorMut<'_, T> {
        CursorMut {
            index: self.len.saturating_sub(1),
            current: self.tail,
            list: self,
        }
    }

    /// Returns `true` if the list is empty.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.head.is_none()
    }

    /// Returns the number of elements in the list.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Removes all elements from the list.
    pub fn clear(&mut self) {
        while let Some(node) = self.pop_front_node() {
            // SAFETY: the node was unlinked from this list and belongs to us.
            unsafe { Node::free(self.alloc, node) };
        }
    }

    /// Returns `true` if the list contains an element equal to `x`.
    pub fn contains(&self, x: &T) -> bool
    where
        T: PartialEq<T>,
    {
        self.iter().any(|e| e == x)
    }

    /// Provides a reference to the front element, or `None` if the list is
    /// empty.
    #[inline]
    #[must_use]
    pub fn front(&self) -> Option<&T> {
        // SAFETY: `head` is either null or points to a live node.
        unsafe { self.head.as_ref().map(|node| &node.as_ref().element) }
    }

    /// Provides a mutable reference to the front element, or `None` if the
    /// list is empty.
    #[inline]
    #[must_use]
    pub fn front_mut(&mut self) -> Option<&mut T> {
        // SAFETY: `head` is either null or points to a live node that we
        // uniquely own.
        unsafe { self.head.as_mut().map(|node| &mut node.as_mut().element) }
    }

    /// Provides a reference to the back element, or `None` if the list is
    /// empty.
    #[inline]
    #[must_use]
    pub fn back(&self) -> Option<&T> {
        // SAFETY: `tail` is either null or points to a live node.
        unsafe { self.tail.as_ref().map(|node| &node.as_ref().element) }
    }

    /// Provides a mutable reference to the back element, or `None` if the list
    /// is empty.
    #[inline]
    #[must_use]
    pub fn back_mut(&mut self) -> Option<&mut T> {
        // SAFETY: `tail` is either null or points to a live node that we
        // uniquely own.
        unsafe { self.tail.as_mut().map(|node| &mut node.as_mut().element) }
    }

    /// Adds an element to the front of the list.
    ///
    /// Returns [`ReserveError`] if the node allocation fails; in that case
    /// the list is unchanged.
    pub fn push_front(&mut self, elt: T) -> Result<(), ReserveError> {
        let node = Node::allocate_in(elt, self.alloc)?;
        // SAFETY: `node` is a unique pointer to a node in `self.alloc`.
        unsafe { self.push_front_node(node) };
        Ok(())
    }

    /// Adds an element to the front of the list, returning a reference to it.
    pub fn push_front_mut(&mut self, elt: T) -> Result<&mut T, ReserveError> {
        let node = Node::allocate_in(elt, self.alloc)?;
        // SAFETY: `node` is a unique pointer to a node in `self.alloc`.
        unsafe {
            self.push_front_node(node);
            Ok(&mut (*node.as_ptr()).element)
        }
    }

    /// Removes and returns the first element, or `None` if the list is empty.
    pub fn pop_front(&mut self) -> Option<T> {
        let node = self.pop_front_node()?;
        // SAFETY: the node was unlinked from this list and belongs to us.
        Some(unsafe { Node::into_element(self.alloc, node) })
    }

    /// Adds an element to the back of the list.
    ///
    /// Returns [`ReserveError`] if the node allocation fails; in that case
    /// the list is unchanged.
    pub fn push_back(&mut self, elt: T) -> Result<(), ReserveError> {
        let node = Node::allocate_in(elt, self.alloc)?;
        // SAFETY: `node` is a unique pointer to a node in `self.alloc`.
        unsafe { self.push_back_node(node) };
        Ok(())
    }

    /// Adds an element to the back of the list, returning a reference to it.
    pub fn push_back_mut(&mut self, elt: T) -> Result<&mut T, ReserveError> {
        let node = Node::allocate_in(elt, self.alloc)?;
        // SAFETY: `node` is a unique pointer to a node in `self.alloc`.
        unsafe {
            self.push_back_node(node);
            Ok(&mut (*node.as_ptr()).element)
        }
    }

    /// Removes and returns the last element, or `None` if the list is empty.
    pub fn pop_back(&mut self) -> Option<T> {
        let node = self.pop_back_node()?;
        // SAFETY: the node was unlinked from this list and belongs to us.
        Some(unsafe { Node::into_element(self.alloc, node) })
    }

    /// Splits the list at the given index, returning everything from `at`
    /// onwards.
    ///
    /// Returns [`ListError::OutOfBounds`] (leaving the list unchanged) when
    /// `at > len` instead of panicking.
    pub fn split_off(&mut self, at: usize) -> Result<Self, ListError> {
        let len = self.len();
        if at > len {
            return Err(ListError::OutOfBounds);
        }
        if at == 0 {
            return Ok(mem::replace(self, Self::new_in(self.alloc)));
        } else if at == len {
            return Ok(Self::new_in(self.alloc));
        }

        // Iterate towards the `at - 1`th node, from whichever end is closer.
        let split_node = if at - 1 <= len - 1 - (at - 1) {
            let mut iter = self.iter_mut();
            for _ in 0..at - 1 {
                iter.next();
            }
            iter.head
        } else {
            let mut iter = self.iter_mut();
            for _ in 0..len - 1 - (at - 1) {
                iter.next_back();
            }
            iter.tail
        };
        // SAFETY: `0 < at < len`, so `split_node` is the node at `at - 1`.
        Ok(unsafe { self.split_off_after_node(split_node, at) })
    }

    /// Removes and returns the element at `at`.
    ///
    /// Returns [`ListError::OutOfBounds`] instead of panicking when
    /// `at >= len`.
    pub fn remove(&mut self, at: usize) -> Result<T, ListError> {
        let len = self.len();
        if at >= len {
            return Err(ListError::OutOfBounds);
        }

        // Iterate towards the node at `at`, from whichever end is closer.
        let offset_from_end = len - at - 1;
        let removed = if at <= offset_from_end {
            let mut cursor = self.cursor_front_mut();
            for _ in 0..at {
                cursor.move_next();
            }
            cursor.remove_current()
        } else {
            let mut cursor = self.cursor_back_mut();
            for _ in 0..offset_from_end {
                cursor.move_prev();
            }
            cursor.remove_current()
        };
        removed.ok_or(ListError::OutOfBounds)
    }

    /// Retains only the elements for which `f` returns `true`.
    pub fn retain<F>(&mut self, mut f: F)
    where
        F: FnMut(&mut T) -> bool,
    {
        let mut cursor = self.cursor_front_mut();
        while let Some(node) = cursor.current() {
            if !f(node) {
                cursor.remove_current();
            } else {
                cursor.move_next();
            }
        }
    }

    /// Creates an iterator that removes and yields elements for which `filter`
    /// returns `true`.
    ///
    /// If the iterator is dropped before it is exhausted, the remaining
    /// elements stay in the list.
    pub fn extract_if<F>(&mut self, filter: F) -> ExtractIf<'_, T, F>
    where
        F: FnMut(&mut T) -> bool,
    {
        let it = self.head;
        let old_len = self.len;
        ExtractIf {
            list: self,
            it,
            pred: filter,
            idx: 0,
            old_len,
        }
    }

    /// Builds a list from an iterator, allocating with `alloc`.
    pub fn from_iter_in<I>(iter: I, alloc: Alloc) -> Result<Self, ReserveError>
    where
        I: IntoIterator<Item = T>,
    {
        let mut list = Self::new_in(alloc);
        list.extend(iter)?;
        Ok(list)
    }

    /// Builds a list from an array, allocating with `alloc`.
    pub fn from_array_in<const N: usize>(
        array: [T; N],
        alloc: Alloc,
    ) -> Result<Self, ReserveError> {
        Self::from_iter_in(array, alloc)
    }

    /// Appends all elements produced by `iter` to the back of the list.
    ///
    /// If a node allocation fails, the elements appended so far remain in the
    /// list and the error is returned.
    pub fn extend<I>(&mut self, iter: I) -> Result<(), ReserveError>
    where
        I: IntoIterator<Item = T>,
    {
        for elt in iter {
            self.push_back(elt)?;
        }
        Ok(())
    }

    /// Copies every element of `iter` to the back of the list.
    ///
    /// This is the fallible counterpart of `Extend<&'a T>`.
    pub fn extend_ref<'a, I>(&mut self, iter: I) -> Result<(), ReserveError>
    where
        I: IntoIterator<Item = &'a T>,
        T: 'a + Copy,
    {
        for &elt in iter {
            self.push_back(elt)?;
        }
        Ok(())
    }

    /// Clones the list, allocating every node with `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError>
    where
        T: Clone,
    {
        let mut list = Self::new_in(alloc);
        list.extend(self.iter().cloned())?;
        Ok(list)
    }

    /// Overwrites `self` with a clone of `source`, reusing existing nodes where
    /// possible.
    ///
    /// New nodes needed for the extra elements are allocated with `self`'s
    /// allocator.
    pub fn clone_from_in(&mut self, source: &Self) -> Result<(), ReserveError>
    where
        T: Clone,
    {
        let mut source_iter = source.iter();
        for elem in self.iter_mut() {
            let Some(source_elem) = source_iter.next() else {
                break;
            };
            elem.clone_from(source_elem);
        }
        while self.len() > source.len() {
            self.pop_back();
        }
        if source_iter.len() > 0 {
            self.extend(source_iter.cloned())?;
        }
        Ok(())
    }

    ////////////////////////////////////////////////////////////////////////
    // Private node-linking helpers
    ////////////////////////////////////////////////////////////////////////

    /// Adds `node` to the front of the list.
    ///
    /// # Safety
    ///
    /// `node` must point to a valid, uniquely owned node allocated with this
    /// list's allocator. Ownership is transferred to the list.
    #[inline]
    unsafe fn push_front_node(&mut self, node: NonNull<Node<T>>) {
        // Take care not to create mutable references to whole nodes, to keep
        // references into `element` valid.
        unsafe {
            (*node.as_ptr()).next = self.head;
            (*node.as_ptr()).prev = None;
            let node = Some(node);

            match self.head {
                None => self.tail = node,
                Some(head) => (*head.as_ptr()).prev = node,
            }

            self.head = node;
            self.len += 1;
        }
    }

    /// Removes and returns the node at the front of the list.
    #[inline]
    fn pop_front_node(&mut self) -> Option<NonNull<Node<T>>> {
        let node = self.head?;
        // SAFETY: `node` is the live head of this list.
        unsafe {
            self.head = (*node.as_ptr()).next;

            match self.head {
                None => self.tail = None,
                Some(head) => (*head.as_ptr()).prev = None,
            }
        }

        self.len -= 1;
        Some(node)
    }

    /// Adds `node` to the back of the list.
    ///
    /// # Safety
    ///
    /// `node` must point to a valid, uniquely owned node allocated with this
    /// list's allocator. Ownership is transferred to the list.
    #[inline]
    unsafe fn push_back_node(&mut self, node: NonNull<Node<T>>) {
        // Take care not to create mutable references to whole nodes, to keep
        // references into `element` valid.
        unsafe {
            (*node.as_ptr()).next = None;
            (*node.as_ptr()).prev = self.tail;
            let node = Some(node);

            match self.tail {
                None => self.head = node,
                Some(tail) => (*tail.as_ptr()).next = node,
            }

            self.tail = node;
            self.len += 1;
        }
    }

    /// Removes and returns the node at the back of the list.
    #[inline]
    fn pop_back_node(&mut self) -> Option<NonNull<Node<T>>> {
        let node = self.tail?;
        // SAFETY: `node` is the live tail of this list.
        unsafe {
            self.tail = (*node.as_ptr()).prev;

            match self.tail {
                None => self.head = None,
                Some(tail) => (*tail.as_ptr()).next = None,
            }
        }

        self.len -= 1;
        Some(node)
    }

    /// Unlinks `node` from the list without freeing it.
    ///
    /// # Safety
    ///
    /// `node` must be a node currently linked into this list.
    #[inline]
    unsafe fn unlink_node(&mut self, mut node: NonNull<Node<T>>) {
        // SAFETY: the caller guarantees that this node belongs to the list and
        // that we have exclusive access to it.
        let node = unsafe { node.as_mut() };

        // Do not create mutable references overlapping `element`.
        match node.prev {
            Some(prev) => unsafe { (*prev.as_ptr()).next = node.next },
            None => self.head = node.next,
        };

        match node.next {
            Some(next) => unsafe { (*next.as_ptr()).prev = node.prev },
            None => self.tail = node.prev,
        };

        self.len -= 1;
    }

    /// Splices a series of nodes between two existing nodes.
    ///
    /// # Safety
    ///
    /// The nodes must belong to this list's allocator, and all arguments must
    /// describe a valid position in this list.
    #[inline]
    unsafe fn splice_nodes(
        &mut self,
        existing_prev: Option<NonNull<Node<T>>>,
        existing_next: Option<NonNull<Node<T>>>,
        mut splice_start: NonNull<Node<T>>,
        mut splice_end: NonNull<Node<T>>,
        splice_length: usize,
    ) {
        // Take care not to create multiple mutable references to whole nodes
        // at the same time, to keep references into `element` valid.
        if let Some(mut existing_prev) = existing_prev {
            unsafe {
                existing_prev.as_mut().next = Some(splice_start);
            }
        } else {
            self.head = Some(splice_start);
        }
        if let Some(mut existing_next) = existing_next {
            unsafe {
                existing_next.as_mut().prev = Some(splice_end);
            }
        } else {
            self.tail = Some(splice_end);
        }
        unsafe {
            splice_start.as_mut().prev = existing_prev;
            splice_end.as_mut().next = existing_next;
        }

        self.len += splice_length;
    }

    /// Detaches all nodes from the list.
    ///
    /// A non-empty list always has both a head and a tail. If that internal
    /// invariant were ever broken, returning `None` here is still memory-safe
    /// (the detached nodes would be leaked rather than freed with the wrong
    /// allocator).
    #[inline]
    fn detach_all_nodes(mut self) -> Option<NodeParts<T>> {
        let head = self.head.take()?;
        let tail = self.tail.take()?;
        let len = mem::replace(&mut self.len, 0);
        Some((head, tail, len))
    }

    /// # Safety
    ///
    /// `split_node` must be `None` or a node of this list, and `at` must be
    /// the number of nodes before it.
    #[inline]
    unsafe fn split_off_before_node(
        &mut self,
        split_node: Option<NonNull<Node<T>>>,
        at: usize,
    ) -> Self {
        // The split node is the new head node of the second part.
        if let Some(mut split_node) = split_node {
            let first_part_head;
            let first_part_tail;
            unsafe {
                first_part_tail = split_node.as_mut().prev.take();
            }
            if let Some(mut tail) = first_part_tail {
                unsafe {
                    tail.as_mut().next = None;
                }
                first_part_head = self.head;
            } else {
                first_part_head = None;
            }

            let first_part = LinkedList {
                head: first_part_head,
                tail: first_part_tail,
                len: at,
                alloc: self.alloc,
                marker: PhantomData,
            };

            // Fix the head pointer of the second part.
            self.head = Some(split_node);
            self.len -= at;

            first_part
        } else {
            mem::replace(self, LinkedList::new_in(self.alloc))
        }
    }

    /// # Safety
    ///
    /// `split_node` must be `None` or a node of this list, and `at` must be
    /// the number of nodes up to and including it.
    #[inline]
    unsafe fn split_off_after_node(
        &mut self,
        split_node: Option<NonNull<Node<T>>>,
        at: usize,
    ) -> Self {
        // The split node is the new tail node of the first part and owns the
        // head of the second part.
        if let Some(mut split_node) = split_node {
            let second_part_head;
            let second_part_tail;
            unsafe {
                second_part_head = split_node.as_mut().next.take();
            }
            if let Some(mut head) = second_part_head {
                unsafe {
                    head.as_mut().prev = None;
                }
                second_part_tail = self.tail;
            } else {
                second_part_tail = None;
            }

            let second_part = LinkedList {
                head: second_part_head,
                tail: second_part_tail,
                len: self.len - at,
                alloc: self.alloc,
                marker: PhantomData,
            };

            // Fix the tail pointer of the first part.
            self.tail = Some(split_node);
            self.len = at;

            second_part
        } else {
            mem::replace(self, LinkedList::new_in(self.alloc))
        }
    }

    ////////////////////////////////////////////////////////////////////////
    // Test-only inspection helpers
    ////////////////////////////////////////////////////////////////////////

    /// Verifies the list's internal links and returns `true` when they are
    /// consistent.
    ///
    /// This is a test helper; it is not part of the stable API.
    #[doc(hidden)]
    pub fn __check_links(&self) -> bool {
        let mut node = self.head;
        let mut prev = None;
        let mut len = 0;

        if node.is_none() {
            return self.tail.is_none() && self.len == 0;
        }

        while let Some(current) = node {
            // SAFETY: nodes in a list are live and valid.
            let current_ref = unsafe { current.as_ref() };
            if current_ref.prev != prev {
                return false;
            }
            prev = Some(current);
            node = current_ref.next;
            len += 1;
            if len > self.len {
                // A cycle; the length field cannot match.
                return false;
            }
        }

        self.tail == prev && self.len == len
    }
}

impl<T> Drop for LinkedList<T> {
    fn drop(&mut self) {
        struct DropGuard<'a, T>(&'a mut LinkedList<T>);

        impl<T> Drop for DropGuard<'_, T> {
            fn drop(&mut self) {
                // Continue the same loop. This only runs when a destructor has
                // panicked. It keeps freeing the remaining nodes instead of
                // leaking them.
                while let Some(node) = self.0.pop_front_node() {
                    // SAFETY: the node was unlinked and belongs to this list.
                    unsafe { Node::free(self.0.alloc, node) };
                }
            }
        }

        let guard = DropGuard(self);
        while let Some(node) = guard.0.pop_front_node() {
            // SAFETY: the node was unlinked and belongs to this list.
            unsafe { Node::free(guard.0.alloc, node) };
        }
        mem::forget(guard);
    }
}

////////////////////////////////////////////////////////////////////////////
// Read-only iterator
////////////////////////////////////////////////////////////////////////////

impl<'a, T> Iterator for Iter<'a, T> {
    type Item = &'a T;

    #[inline]
    fn next(&mut self) -> Option<&'a T> {
        if self.len == 0 {
            None
        } else {
            self.head.map(|node| unsafe {
                // Need an unbound lifetime to get `'a`.
                let node = &*node.as_ptr();
                self.len -= 1;
                self.head = node.next;
                &node.element
            })
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len, Some(self.len))
    }

    #[inline]
    fn last(mut self) -> Option<&'a T> {
        self.next_back()
    }
}

impl<'a, T> DoubleEndedIterator for Iter<'a, T> {
    #[inline]
    fn next_back(&mut self) -> Option<&'a T> {
        if self.len == 0 {
            None
        } else {
            self.tail.map(|node| unsafe {
                // Need an unbound lifetime to get `'a`.
                let node = &*node.as_ptr();
                self.len -= 1;
                self.tail = node.prev;
                &node.element
            })
        }
    }
}

impl<T> ExactSizeIterator for Iter<'_, T> {}

impl<T> FusedIterator for Iter<'_, T> {}

impl<T> Default for Iter<'_, T> {
    fn default() -> Self {
        Iter {
            head: None,
            tail: None,
            len: 0,
            marker: PhantomData,
        }
    }
}

////////////////////////////////////////////////////////////////////////////
// Mutable iterator
////////////////////////////////////////////////////////////////////////////

impl<'a, T> Iterator for IterMut<'a, T> {
    type Item = &'a mut T;

    #[inline]
    fn next(&mut self) -> Option<&'a mut T> {
        if self.len == 0 {
            None
        } else {
            self.head.map(|node| unsafe {
                // Need an unbound lifetime to get `'a`.
                let node = &mut *node.as_ptr();
                self.len -= 1;
                self.head = node.next;
                &mut node.element
            })
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len, Some(self.len))
    }

    #[inline]
    fn last(mut self) -> Option<&'a mut T> {
        self.next_back()
    }
}

impl<'a, T> DoubleEndedIterator for IterMut<'a, T> {
    #[inline]
    fn next_back(&mut self) -> Option<&'a mut T> {
        if self.len == 0 {
            None
        } else {
            self.tail.map(|node| unsafe {
                // Need an unbound lifetime to get `'a`.
                let node = &mut *node.as_ptr();
                self.len -= 1;
                self.tail = node.prev;
                &mut node.element
            })
        }
    }
}

impl<T> ExactSizeIterator for IterMut<'_, T> {}

impl<T> FusedIterator for IterMut<'_, T> {}

impl<T> Default for IterMut<'_, T> {
    fn default() -> Self {
        IterMut {
            head: None,
            tail: None,
            len: 0,
            marker: PhantomData,
        }
    }
}

////////////////////////////////////////////////////////////////////////////
// Cursor
////////////////////////////////////////////////////////////////////////////

/// A cursor over a `LinkedList`.
///
/// Cursors always rest between two elements and index in a logically circular
/// way. The "ghost" non-element yields `None` between the head and tail.
pub struct Cursor<'a, T: 'a> {
    index: usize,
    current: Option<NonNull<Node<T>>>,
    list: &'a LinkedList<T>,
}

impl<T> Clone for Cursor<'_, T> {
    fn clone(&self) -> Self {
        let Cursor {
            index,
            current,
            list,
        } = *self;
        Cursor {
            index,
            current,
            list,
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for Cursor<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Cursor")
            .field(&self.list)
            .field(&self.index())
            .finish()
    }
}

impl<'a, T> Cursor<'a, T> {
    /// Returns the cursor position index, or `None` at the ghost element.
    #[must_use]
    pub fn index(&self) -> Option<usize> {
        let _ = self.current?;
        Some(self.index)
    }

    /// Moves the cursor to the next element.
    pub fn move_next(&mut self) {
        match self.current.take() {
            // No current element: move to the head of the list.
            None => {
                self.current = self.list.head;
                self.index = 0;
            }
            // Move to the next element.
            Some(current) => unsafe {
                self.current = (*current.as_ptr()).next;
                self.index = self.index.saturating_add(1);
            },
        }
    }

    /// Moves the cursor to the previous element.
    pub fn move_prev(&mut self) {
        match self.current.take() {
            // No current element: move to the tail of the list.
            None => {
                self.current = self.list.tail;
                self.index = self.list.len().saturating_sub(1);
            }
            // Move to the previous element.
            Some(current) => unsafe {
                self.current = (*current.as_ptr()).prev;
                self.index = match self.index.checked_sub(1) {
                    Some(index) => index,
                    None => self.list.len(),
                };
            },
        }
    }

    /// Returns a reference to the current element, or `None` at the ghost
    /// element.
    #[must_use]
    pub fn current(&self) -> Option<&'a T> {
        // SAFETY: `current` is null or points to a live node in `list`.
        unsafe { self.current.map(|current| &(*current.as_ptr()).element) }
    }

    /// Returns a reference to the next element.
    #[must_use]
    pub fn peek_next(&self) -> Option<&'a T> {
        unsafe {
            let next = match self.current {
                None => self.list.head,
                Some(current) => (*current.as_ptr()).next,
            };
            next.map(|next| &(*next.as_ptr()).element)
        }
    }

    /// Returns a reference to the previous element.
    #[must_use]
    pub fn peek_prev(&self) -> Option<&'a T> {
        unsafe {
            let prev = match self.current {
                None => self.list.tail,
                Some(current) => (*current.as_ptr()).prev,
            };
            prev.map(|prev| &(*prev.as_ptr()).element)
        }
    }

    /// Provides a reference to the front element of the cursor's parent list.
    #[must_use]
    pub fn front(&self) -> Option<&'a T> {
        self.list.front()
    }

    /// Provides a reference to the back element of the cursor's parent list.
    #[must_use]
    pub fn back(&self) -> Option<&'a T> {
        self.list.back()
    }

    /// Provides a reference to the cursor's parent list.
    #[must_use]
    #[inline(always)]
    pub fn as_list(&self) -> &'a LinkedList<T> {
        self.list
    }
}

////////////////////////////////////////////////////////////////////////////
// Mutable cursor
////////////////////////////////////////////////////////////////////////////

/// A cursor over a `LinkedList` with editing operations.
pub struct CursorMut<'a, T: 'a> {
    index: usize,
    current: Option<NonNull<Node<T>>>,
    list: &'a mut LinkedList<T>,
}

impl<T: fmt::Debug> fmt::Debug for CursorMut<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CursorMut")
            .field(&self.list)
            .field(&self.index())
            .finish()
    }
}

impl<'a, T> CursorMut<'a, T> {
    /// Returns the cursor position index, or `None` at the ghost element.
    #[must_use]
    pub fn index(&self) -> Option<usize> {
        let _ = self.current?;
        Some(self.index)
    }

    /// Returns the raw index field, even at the ghost element.
    ///
    /// This is a test helper; it is not part of the stable API.
    #[doc(hidden)]
    pub fn __index_for_test(&self) -> usize {
        self.index
    }

    /// Moves the cursor to the next element.
    pub fn move_next(&mut self) {
        match self.current.take() {
            None => {
                self.current = self.list.head;
                self.index = 0;
            }
            Some(current) => unsafe {
                self.current = (*current.as_ptr()).next;
                self.index = self.index.saturating_add(1);
            },
        }
    }

    /// Moves the cursor to the previous element.
    pub fn move_prev(&mut self) {
        match self.current.take() {
            None => {
                self.current = self.list.tail;
                self.index = self.list.len().saturating_sub(1);
            }
            Some(current) => unsafe {
                self.current = (*current.as_ptr()).prev;
                self.index = match self.index.checked_sub(1) {
                    Some(index) => index,
                    None => self.list.len(),
                };
            },
        }
    }

    /// Returns a mutable reference to the current element, or `None` at the
    /// ghost element.
    #[must_use]
    pub fn current(&mut self) -> Option<&mut T> {
        // SAFETY: `current` is null or points to a live node in `list`, which
        // we exclusively borrow.
        unsafe { self.current.map(|current| &mut (*current.as_ptr()).element) }
    }

    /// Returns a mutable reference to the next element.
    #[must_use]
    pub fn peek_next(&mut self) -> Option<&mut T> {
        unsafe {
            let next = match self.current {
                None => self.list.head,
                Some(current) => (*current.as_ptr()).next,
            };
            next.map(|next| &mut (*next.as_ptr()).element)
        }
    }

    /// Returns a mutable reference to the previous element.
    #[must_use]
    pub fn peek_prev(&mut self) -> Option<&mut T> {
        unsafe {
            let prev = match self.current {
                None => self.list.tail,
                Some(current) => (*current.as_ptr()).prev,
            };
            prev.map(|prev| &mut (*prev.as_ptr()).element)
        }
    }

    /// Returns a read-only cursor pointing to the current element.
    #[must_use]
    pub fn as_cursor(&self) -> Cursor<'_, T> {
        Cursor {
            list: self.list,
            current: self.current,
            index: self.index,
        }
    }

    /// Provides a read-only reference to the cursor's parent list.
    #[must_use]
    #[inline(always)]
    pub fn as_list(&self) -> &LinkedList<T> {
        self.list
    }

    /// Inserts the elements from `list` after the current one.
    ///
    /// Returns [`ListError::AllocatorMismatch`] if `list` uses a different
    /// allocator; in that case both lists are unchanged.
    pub fn splice_after(&mut self, list: LinkedList<T>) -> Result<(), ListError> {
        if !self.list.alloc.is_same(list.alloc) {
            return Err(ListError::AllocatorMismatch);
        }
        if let Some((splice_head, splice_tail, splice_len)) = list.detach_all_nodes() {
            unsafe {
                let node_next = match self.current {
                    None => self.list.head,
                    Some(node) => (*node.as_ptr()).next,
                };
                self.list.splice_nodes(
                    self.current,
                    node_next,
                    splice_head,
                    splice_tail,
                    splice_len,
                );
                if self.current.is_none() {
                    // The ghost non-element's index changed.
                    self.index = self.list.len;
                }
            }
        }
        Ok(())
    }

    /// Inserts the elements from `list` before the current one.
    ///
    /// Returns [`ListError::AllocatorMismatch`] if `list` uses a different
    /// allocator; in that case both lists are unchanged.
    pub fn splice_before(&mut self, list: LinkedList<T>) -> Result<(), ListError> {
        if !self.list.alloc.is_same(list.alloc) {
            return Err(ListError::AllocatorMismatch);
        }
        if let Some((splice_head, splice_tail, splice_len)) = list.detach_all_nodes() {
            unsafe {
                let node_prev = match self.current {
                    None => self.list.tail,
                    Some(node) => (*node.as_ptr()).prev,
                };
                self.list.splice_nodes(
                    node_prev,
                    self.current,
                    splice_head,
                    splice_tail,
                    splice_len,
                );
                self.index = self.index.saturating_add(splice_len);
            }
        }
        Ok(())
    }

    /// Inserts a new element after the current one.
    pub fn insert_after(&mut self, item: T) -> Result<(), ReserveError> {
        let spliced_node = Node::allocate_in(item, self.list.alloc)?;
        unsafe {
            let node_next = match self.current {
                None => self.list.head,
                Some(node) => (*node.as_ptr()).next,
            };
            self.list
                .splice_nodes(self.current, node_next, spliced_node, spliced_node, 1);
            if self.current.is_none() {
                // The ghost non-element's index changed.
                self.index = self.list.len;
            }
        }
        Ok(())
    }

    /// Inserts a new element before the current one.
    pub fn insert_before(&mut self, item: T) -> Result<(), ReserveError> {
        let spliced_node = Node::allocate_in(item, self.list.alloc)?;
        unsafe {
            let node_prev = match self.current {
                None => self.list.tail,
                Some(node) => (*node.as_ptr()).prev,
            };
            self.list
                .splice_nodes(node_prev, self.current, spliced_node, spliced_node, 1);
            self.index = self.index.saturating_add(1);
        }
        Ok(())
    }

    /// Removes the current element and returns it.
    ///
    /// The cursor is moved to the next element. Returns `None` if the cursor
    /// is at the ghost element.
    pub fn remove_current(&mut self) -> Option<T> {
        let unlinked_node = self.current?;
        unsafe {
            self.current = (*unlinked_node.as_ptr()).next;
            self.list.unlink_node(unlinked_node);
            Some(Node::into_element(self.list.alloc, unlinked_node))
        }
    }

    /// Removes the current element as a new single-element list, without
    /// deallocating its node.
    pub fn remove_current_as_list(&mut self) -> Option<LinkedList<T>> {
        let unlinked_node = self.current?;
        unsafe {
            self.current = (*unlinked_node.as_ptr()).next;
            self.list.unlink_node(unlinked_node);

            (*unlinked_node.as_ptr()).prev = None;
            (*unlinked_node.as_ptr()).next = None;
            Some(LinkedList {
                head: Some(unlinked_node),
                tail: Some(unlinked_node),
                len: 1,
                alloc: self.list.alloc,
                marker: PhantomData,
            })
        }
    }

    /// Splits the list after the current element.
    pub fn split_after(&mut self) -> LinkedList<T> {
        let split_off_idx = if self.index == self.list.len {
            0
        } else {
            self.index + 1
        };
        if self.index == self.list.len {
            // The ghost non-element's index changed to 0.
            self.index = 0;
        }
        unsafe { self.list.split_off_after_node(self.current, split_off_idx) }
    }

    /// Splits the list before the current element.
    pub fn split_before(&mut self) -> LinkedList<T> {
        let split_off_idx = self.index;
        self.index = 0;
        unsafe { self.list.split_off_before_node(self.current, split_off_idx) }
    }

    /// Appends an element to the front of the cursor's parent list.
    pub fn push_front(&mut self, elt: T) -> Result<(), ReserveError> {
        // `push_front` does not move other nodes, so `current` remains valid.
        self.list.push_front(elt)?;
        self.index = self.index.saturating_add(1);
        Ok(())
    }

    /// Appends an element to the back of the cursor's parent list.
    pub fn push_back(&mut self, elt: T) -> Result<(), ReserveError> {
        // `push_back` does not move other nodes, so `current` remains valid.
        self.list.push_back(elt)?;
        if self.current.is_none() {
            self.index = self.index.saturating_add(1);
        }
        Ok(())
    }

    /// Removes the first element from the cursor's parent list.
    pub fn pop_front(&mut self) -> Option<T> {
        if self.list.is_empty() {
            None
        } else {
            if self.list.head == self.current {
                self.move_next();
            }
            self.index = self.index.saturating_sub(1);
            self.list.pop_front()
        }
    }

    /// Removes the last element from the cursor's parent list.
    pub fn pop_back(&mut self) -> Option<T> {
        if self.list.is_empty() {
            None
        } else {
            if self.list.tail == self.current {
                self.current = None;
            } else if self.current.is_none() {
                self.index = self.list.len - 1;
            }
            self.list.pop_back()
        }
    }

    /// Provides a reference to the front element of the cursor's parent list.
    #[must_use]
    pub fn front(&self) -> Option<&T> {
        self.list.front()
    }

    /// Provides a mutable reference to the front element of the parent list.
    #[must_use]
    pub fn front_mut(&mut self) -> Option<&mut T> {
        self.list.front_mut()
    }

    /// Provides a reference to the back element of the cursor's parent list.
    #[must_use]
    pub fn back(&self) -> Option<&T> {
        self.list.back()
    }

    /// Provides a mutable reference to the back element of the parent list.
    #[must_use]
    pub fn back_mut(&mut self) -> Option<&mut T> {
        self.list.back_mut()
    }
}

////////////////////////////////////////////////////////////////////////////
// extract_if
////////////////////////////////////////////////////////////////////////////

/// An iterator that removes and yields elements selected by a predicate.
///
/// This is created by [`LinkedList::extract_if`].
#[must_use = "iterators are lazy and do nothing unless consumed; \
    use `extract_if().for_each(drop)` to remove and discard elements"]
pub struct ExtractIf<'a, T: 'a, F: 'a> {
    list: &'a mut LinkedList<T>,
    it: Option<NonNull<Node<T>>>,
    pred: F,
    idx: usize,
    old_len: usize,
}

impl<T, F> Iterator for ExtractIf<'_, T, F>
where
    F: FnMut(&mut T) -> bool,
{
    type Item = T;

    fn next(&mut self) -> Option<T> {
        while let Some(node) = self.it {
            unsafe {
                self.it = (*node.as_ptr()).next;
                self.idx = self.idx.saturating_add(1);

                if (self.pred)(&mut (*node.as_ptr()).element) {
                    // `unlink_node` is okay with aliasing `element` references.
                    self.list.unlink_node(node);
                    return Some(Node::into_element(self.list.alloc, node));
                }
            }
        }

        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.old_len.saturating_sub(self.idx)))
    }
}

impl<T, F> fmt::Debug for ExtractIf<'_, T, F>
where
    T: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // SAFETY: `it` is null or points to a live node in the borrowed list.
        let peek = self.it.map(|node| unsafe { &(*node.as_ptr()).element });
        f.debug_struct("ExtractIf")
            .field("peek", &peek)
            .finish_non_exhaustive()
    }
}

////////////////////////////////////////////////////////////////////////////
// Owning iterator
////////////////////////////////////////////////////////////////////////////

impl<T> Iterator for IntoIter<T> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        self.list.pop_front()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.list.len, Some(self.list.len))
    }
}

impl<T> DoubleEndedIterator for IntoIter<T> {
    #[inline]
    fn next_back(&mut self) -> Option<T> {
        self.list.pop_back()
    }
}

impl<T> ExactSizeIterator for IntoIter<T> {}

impl<T> FusedIterator for IntoIter<T> {}

impl<T> IntoIterator for LinkedList<T> {
    type Item = T;
    type IntoIter = IntoIter<T>;

    #[inline]
    fn into_iter(self) -> IntoIter<T> {
        IntoIter { list: self }
    }
}

impl<'a, T> IntoIterator for &'a LinkedList<T> {
    type Item = &'a T;
    type IntoIter = Iter<'a, T>;

    fn into_iter(self) -> Iter<'a, T> {
        self.iter()
    }
}

impl<'a, T> IntoIterator for &'a mut LinkedList<T> {
    type Item = &'a mut T;
    type IntoIter = IterMut<'a, T>;

    fn into_iter(self) -> IterMut<'a, T> {
        self.iter_mut()
    }
}

////////////////////////////////////////////////////////////////////////////
// Comparison, formatting, hashing
////////////////////////////////////////////////////////////////////////////

impl<T: PartialEq> PartialEq for LinkedList<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other)
    }
}

impl<T: Eq> Eq for LinkedList<T> {}

impl<T: PartialOrd> PartialOrd for LinkedList<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.iter().partial_cmp(other)
    }
}

impl<T: Ord> Ord for LinkedList<T> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.iter().cmp(other)
    }
}

impl<T: fmt::Debug> fmt::Debug for LinkedList<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self).finish()
    }
}

impl<T: Hash> Hash for LinkedList<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Equivalent to the standard library's `write_length_prefix` for
        // hashers that use the default implementation.
        self.len().hash(state);
        for elt in self {
            elt.hash(state);
        }
    }
}

////////////////////////////////////////////////////////////////////////////
// Auto traits
////////////////////////////////////////////////////////////////////////////

// The list owns its elements and the allocator is a plain set of function
// pointers, so these bounds are exactly the standard library's.
unsafe impl<T: Send> Send for LinkedList<T> {}
unsafe impl<T: Sync> Sync for LinkedList<T> {}

unsafe impl<T: Sync> Send for Iter<'_, T> {}
unsafe impl<T: Sync> Sync for Iter<'_, T> {}

unsafe impl<T: Send> Send for IterMut<'_, T> {}
unsafe impl<T: Sync> Sync for IterMut<'_, T> {}

unsafe impl<T: Sync> Send for Cursor<'_, T> {}
unsafe impl<T: Sync> Sync for Cursor<'_, T> {}

unsafe impl<T: Send> Send for CursorMut<'_, T> {}
unsafe impl<T: Sync> Sync for CursorMut<'_, T> {}

// Ensure that `LinkedList` and its read-only iterators are covariant in their
// type parameters.
#[allow(dead_code)]
fn assert_covariance() {
    fn a<'a>(x: LinkedList<&'static str>) -> LinkedList<&'a str> {
        x
    }
    fn b<'i, 'a>(x: Iter<'i, &'static str>) -> Iter<'i, &'a str> {
        x
    }
    fn c<'a>(x: IntoIter<&'static str>) -> IntoIter<&'a str> {
        x
    }
}
