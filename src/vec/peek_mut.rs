use core::fmt;
use core::ops::{Deref, DerefMut};

use super::Vec;

/// A mutable reference to the last element of a [`Vec`].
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
    pub fn pop(this: Self) -> T {
        // SAFETY: `PeekMut` is only constructed for a non-empty vector.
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
