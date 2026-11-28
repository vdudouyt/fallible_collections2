//! Fallible port of `alloc::collections::btree_map` from Rust 1.99.0.
//!
//! # Deviations from the standard library
//!
//! * There is no `BTreeMap::new()`; use [`BTreeMap::new_in`] with an
//!   [`Alloc`](crate::Alloc).
//! * Every method that may allocate returns `Result<_, ReserveError>`:
//!   `insert`, `try_insert`, `append`, `merge`, `split_off`, the `Entry`
//!   insertion helpers, and cursor insertion. `remove`, `clear`, `retain`,
//!   `extract_if`, and all iterators do not allocate.
//! * The infallible `Clone`, `FromIterator`, `Extend`, `Default`, and
//!   `From<[(K, V); N]>` traits are not implemented. Fallible equivalents are
//!   provided as inherent methods: [`BTreeMap::clone_in`],
//!   [`BTreeMap::clone_from_in`], [`BTreeMap::from_iter_in`],
//!   [`BTreeMap::from_array_in`], [`BTreeMap::extend`], and
//!   [`BTreeMap::extend_ref`].
//! * Insertion counts the nodes it will need and allocates them *before*
//!   mutating the tree. A failed insert therefore leaves the map's contents
//!   (and shape) unchanged. `split_off` is likewise atomic. On allocation
//!   failure, `append`/`merge` may drop elements of the source map that had not
//!   been merged yet; the destination map always remains valid.
//! * `BTreeMap::try_insert` returns `Result<Result<&mut V, OccupiedError>, ReserveError>`
//!   so that allocation failure and key collision are both reportable.
//! * [`BTreeMap::range`] and [`BTreeMap::range_mut`] return
//!   `Result<_, RangeError>` instead of panicking on an impossible range.
//! * `Index`/`IndexMut` are not implemented; use [`BTreeMap::get`] and
//!   [`BTreeMap::get_mut`], which return `Option`.
//! * Cursor insertions return `Result<_, InsertError>` (`Unordered` or
//!   `Reserve`); cursor navigation and removal return `Option`.
//!
//! The port intentionally omits unstable-only entry helpers
//! (`or_try_insert_with`, `or_try_insert_with_key`).

// The port keeps the standard library's structure verbatim where possible;
// these lints fire on that upstream style rather than on new code.
#![allow(
    clippy::clone_on_copy,
    clippy::collapsible_if,
    clippy::doc_lazy_continuation,
    clippy::multiple_bound_locations,
    clippy::needless_borrow,
    clippy::needless_lifetimes,
    clippy::question_mark,
    clippy::should_implement_trait,
    clippy::type_complexity,
    clippy::unnecessary_mut_passed
)]

mod append;
mod borrow;
mod dedup_sorted_iter;
mod fix;
mod map;
mod mem;
mod merge_iter;
mod navigate;
mod node;
mod remove;
mod search;
pub(crate) mod set;
mod set_val;
mod split;

pub use map::{
    BTreeMap, Cursor, CursorMut, CursorMutKey, Entry, ExtractIf, InsertError, IntoIter, IntoKeys,
    IntoValues, Iter, IterMut, Keys, OccupiedEntry, OccupiedError, Range, RangeError, RangeMut,
    UnorderedKeyError, VacantEntry, Values, ValuesMut,
};
pub use set::BTreeSet;
