//! Fallible ports of Rust standard-library collections.
//!
//! Every operation that can allocate or reallocate is fallible: it returns
//! [`Result<_, ReserveError>`] instead of aborting or panicking on allocation
//! failure. Fallible operations keep the standard library name (no `try_`
//! prefix), and there are no `new()` constructors -- only `new_in(allocator)`.
//!
//! # Allocator contract
//!
//! The custom [`Alloc`] is a C-style `malloc`/`realloc`/`free` callback set.
//! Safe code in this crate assumes every non-null pointer returned by those
//! callbacks is aligned to at least `align_of::<libc::max_align_t>()` and
//! valid for the requested size (exactly what C `malloc` guarantees). A
//! custom allocator that violates this turns fully safe code (e.g.
//! `Vec<u64>::push`) into undefined behavior; see [`Alloc::new`] for details.
//! The contract is checked with `debug_assert!` in debug builds.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]
// The embedded hashbrown source still contains cfg switches for features
// (`nightly`, `rayon`, `serde`, ...) that this crate intentionally does not
// expose.
#![allow(unexpected_cfgs)]

pub mod alloc;
pub mod arc;
pub mod binary_heap;
pub mod boxed;
mod btree;
pub mod c_string;
pub mod cow;
pub mod env;
pub mod ffi;
pub mod fs;
mod hash;
#[allow(unused_imports)]
mod hashbrown;
pub mod hash_map;
pub mod hash_set;
pub mod linked_list;
pub mod path;
mod raw_vec;
mod rc;
mod string;
pub mod thread;
mod vec;
pub mod vec_deque;

pub use alloc::Alloc;
pub use arc::{Arc, Weak as ArcWeak};
pub use binary_heap::BinaryHeap;
pub use boxed::{Box, BoxedArrayIntoIter};
pub use btree::{
    BTreeMap, BTreeSet, Entry, InsertError, OccupiedEntry, OccupiedError, RangeError,
    UnorderedKeyError, VacantEntry,
};
pub use c_string::{
    CStr, CString, FromBytesUntilNulError, FromBytesWithNulError, FromVecWithNulError, NewError,
    NulError,
};
pub use cow::{Cow, FallibleToOwned};
pub use ffi::{OsStr, OsString};
pub use hash_map::{DefaultHasher, GetDisjointMutError, HashMap, RandomState};
pub use hash_set::{GetOrInsertError, HashSet};
pub use linked_list::{LinkedList, ListError};
pub use path::{
    Ancestors, Component, Components, Display as PathDisplay, Iter as PathIter, NormalizeError,
    Path, PathBuf, PathError, Prefix, PrefixComponent, StripPrefixError,
};
pub use raw_vec::ReserveError;
pub use rc::{Rc, Weak};
pub use string::{
    Drain as StringDrain, FromUtf8Error, FromUtf16Error, IndexError, IntoChars, ParseError,
    Pattern, String, StringError, ToString,
};
pub use vec::{
    ChunkError, Drain, ExtractIf, IndexError as VecIndexError, IntoIter, PeekMut,
    RangeError as VecRangeError, Splice, Vec, VecError,
};
pub use vec_deque::{
    Error as VecDequeError, IndexError as VecDequeIndexError, RangeError as VecDequeRangeError,
    VecDeque,
};

/// Fallible B-tree map (module form, mirroring `std::collections::btree_map`).
pub mod btree_map {
    pub use crate::btree::{
        BTreeMap, Cursor, CursorMut, CursorMutKey, Entry, ExtractIf, InsertError, IntoIter,
        IntoKeys, IntoValues, Iter, IterMut, Keys, OccupiedEntry, OccupiedError, Range, RangeError,
        RangeMut, UnorderedKeyError, VacantEntry, Values, ValuesMut,
    };
}

/// Convenience alias for results produced by this crate's fallible
/// collections.
pub type Result<T, E = ReserveError> = core::result::Result<T, E>;

/// Fallible B-tree set (module form, mirroring `std::collections::btree_set`).
pub mod btree_set {
    pub use crate::btree::set::{
        BTreeSet, Cursor, CursorMut, CursorMutKey, Difference, Entry, ExtractIf, GetOrInsertError,
        InsertError, Intersection, IntoIter, Iter, OccupiedEntry, Range, RangeError,
        SymmetricDifference, Union, UnorderedKeyError, VacantEntry,
    };
}
