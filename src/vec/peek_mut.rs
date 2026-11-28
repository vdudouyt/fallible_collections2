use core::fmt;
use core::ops::{Deref, DerefMut};

use super::Vec;

/// A mutable reference to the last element of a [`Vec`].
///
/// The guard can only be built for a non-empty vector ([`Vec::peek_mut`]
/// returns `None` otherwise) and it borrows the vector exclusively, so the
/// vector cannot become empty while the guard is alive. The `unchecked`
/// accesses below therefore rely on that invariant instead of panicking.
pub struct PeekMut<'a, T> {
    vec: &'a mut Vec<T>,
}

impl<'a, T> PeekMut<'a, T> {
    pub(super) fn new(vec: &'a mut Vec<T>) -> Option<Self> {
        if vec.is_empty() {
            None
        } else {
            Some(Self { vec })
        }
    }

    /// Removes the peeked value from the vector and returns it.
    ///
    /// This never panics: see the invariant documented on [`PeekMut`].
    pub fn pop(this: Self) -> T {
        // SAFETY: `PeekMut` is only constructed for a non-empty vector, and the
        // exclusive borrow prevents any other safe code from emptying it.
        unsafe { this.vec.pop().unwrap_unchecked() }
    }
}

impl<T: fmt::Debug> fmt::Debug for PeekMut<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PeekMut").field(self.deref()).finish()
    }
}

impl<T> Deref for PeekMut<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        let idx = self.vec.len() - 1;
        // SAFETY: `PeekMut` is only constructed for a non-empty vector.
        unsafe { self.vec.get_unchecked(idx) }
    }
}

impl<T> DerefMut for PeekMut<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        let idx = self.vec.len() - 1;
        // SAFETY: `PeekMut` is only constructed for a non-empty vector.
        unsafe { self.vec.get_unchecked_mut(idx) }
    }
}
