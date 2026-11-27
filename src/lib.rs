//! Fallible ports of Rust standard-library collections.
//!
//! Every operation that can allocate or reallocate is fallible: it returns
//! [`Result<_, ReserveError>`] instead of aborting or panicking on allocation
//! failure. Fallible operations keep the standard library name (no `try_`
//! prefix), and there are no `new()` constructors -- only `new_in(allocator)`.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod alloc;
pub mod arc;
pub mod boxed;
mod hash;
pub mod hash_map;
pub mod hash_set;
mod raw_vec;
mod rc;
mod vec;
pub mod vec_deque;

pub use alloc::Alloc;
pub use arc::{Arc, Weak as ArcWeak};
pub use boxed::{Box, BoxedArrayIntoIter};
pub use hash_map::{DefaultHasher, HashMap, RandomState};
pub use hash_set::HashSet;
pub use raw_vec::ReserveError;
pub use rc::{Rc, Weak};
pub use vec::{ChunkError, Drain, ExtractIf, IntoIter, PeekMut, Splice, Vec};
pub use vec_deque::VecDeque;

/// Convenience alias for results produced by this crate's fallible
/// collections.
pub type Result<T, E = ReserveError> = core::result::Result<T, E>;
