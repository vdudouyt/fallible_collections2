# Ported BTreeSet test status

`tests/btree_set.rs` is adapted from
`library/alloc/src/collections/btree/set/tests.rs` in Rust 1.99.0.

* Tests in the upstream file: **33**.
* Enabled and passing here: **33**.
* Disabled or excluded: **0**.
* Additional tests in `tests/btree_set.rs` (ported from other upstream
  suites or added for this port): **12**.
* Total in `tests/btree_set.rs`: **45**.
* `tests/btree_set_fallible.rs`: **13** allocation-failure tests (not part of
  the upstream suite).

The upstream suite contains exactly two `#[should_panic]` tests, both for
range validation. They were converted into ordinary error-returning tests, as
required by this crate's panic-free rule (see below).

## Upstream tests and their adaptations

All upstream test names are preserved except `test_range_panic_1` and
`test_range_panic_2`, which became `test_range_error_1` and
`test_range_error_2` because the operation now returns an error instead of
panicking.

| Area | Adaptation |
|---|---|
| Constructors | `BTreeSet::new()` / `BTreeSet::default()` become `BTreeSet::new_in(Alloc::SYSTEM)` through the `new_set()` helper. |
| `insert` | Returns `Result<bool, ReserveError>`; tests unwrap. |
| `replace` | Returns `Result<Option<T>, ReserveError>`; tests unwrap. |
| Entry API | `Entry::insert`, `Entry::or_insert`, `VacantEntry::insert`, `get_or_insert`, and `get_or_insert_with` may allocate, so they return `Result`; tests unwrap. |
| `get_or_insert_with` | Returns `Result<&T, GetOrInsertError>`. The standard library asserts that the closure's key is equal to the query; this port reports `GetOrInsertError::KeyMismatch` instead of panicking, preserving the uniqueness/ordering invariant. |
| `append` / `split_off` | Return `Result`; tests unwrap. |
| `extend` | The infallible `Extend` trait is intentionally not implemented. `test_extend_ref` uses the inherent fallible `extend_ref`. |
| `FromIterator` / `From<[T; N]>` | Not implemented (they would be infallible allocating traits). Tests use `set_from_iter` / `set_from_array`, backed by `from_iter_in` / `from_array_in`. |
| `Clone` / `clone_from` | The infallible `Clone` trait is intentionally not implemented. Tests use `clone_in` / `clone_from_in`. The compile-time `test_ord_absence` helper also uses this form, so it still accepts non-`Ord` elements. |
| `range` | Returns `Result<Range, RangeError>` instead of panicking. `test_range_error_1` asserts `RangeError::StartGreaterThanEnd`; `test_range_error_2` asserts `RangeError::EmptyExcludedRange`. `RangeError` is defined alongside `BTreeMap` and re-exported here; the range bounds are captured once and validated by `BTreeMap::range` on the captured pair, so an adversarial `RangeBounds` implementation cannot make the inner map panic. |
| Cursors | Cursor insertion is fallible: unchecked insertion returns `Result<(), ReserveError>` and checked insertion returns `Result<(), InsertError>` (whose variants are `Unordered` and `Reserve`). |
| Set operators | `Sub`, `BitAnd`, `BitOr`, `BitXor`, `Default`, `FromIterator`, `From`, `Extend`, and `Clone` trait impls are not implemented because they allocate infallibly. Fallible inherent equivalents are added: `difference_in`, `intersection_in`, `symmetric_difference_in`, `union_in`. |
| `TrustedLen` | Not implemented: it is a nightly-only trait and would require an unstable impl. `ExactSizeIterator` and `FusedIterator` are implemented. |
| `IntoIter::default` | Not implemented: it would require an allocator default; obtain an empty one from an empty set. |
| Allocator generic | The crate's `Alloc` is a cheap-to-copy value stored in the wrapped map, so the set and cursor types do not carry an allocator type parameter. |

The port includes the standard library's `set_val.rs` marker (`SetValZST`) and
`merge_iter.rs` helper, which are needed by the set representation and by
`union` / `symmetric_difference`. The underlying node/search code is entirely
reused from the existing fallible `BTreeMap` port.

## Additional tests in `tests/btree_set.rs`

| Test | Source / purpose |
|---|---|
| `test_hash` | `alloctests/tests/btree_set_hash.rs` |
| `test_hash_prefix_free` | `alloctests/tests/btree_set_hash.rs` |
| `btreeset_evil_eq` | `alloctests/tests/collections/eq_diff_len.rs` |
| `test_entry_api` | Exercises the ported entry API. |
| `test_get_or_insert` | Exercises `get_or_insert` / `get_or_insert_with`, including the panic-free mismatch error. |
| `test_into_iter_double_ended` | Double-ended/exact-size `IntoIter` behaviour. |
| `test_default_iters` | `Default` for `Iter` and `Range`. |
| `test_range_ok` | Valid ranges and empty-intersection ranges. |
| `test_set_operations_in` | Fallible `*_in` set-algebra equivalents. |
| `test_cursor_bounds_and_removal` | `lower_bound` / `upper_bound` cursors, removal, unchecked insertion. |
| `test_cursor_ordered_insertion` | Checked cursor insertion accepts ordered keys and rejects unordered ones. |
| `test_cursor_mutable_key` | `CursorMut::with_mutable_key` / `CursorMutKey`. |

The compile-time helpers `assert_covariance`, `assert_sync`, `assert_send`, and
`assert_derives` are also ported; `assert_sync`/`assert_send` are adapted to
the crate's allocator-free set type.

## Allocation-failure coverage

`tests/btree_set_fallible.rs` uses a mock `Alloc` that fails the *n*-th
allocation, and asserts:

* `insert` reports `ReserveError`, leaves the length and contents unchanged,
  passes `__check_invariants`, and leaves the set usable. Tested for every node
  allocation offset on a 200-element tree.
* `Entry::or_insert` / `VacantEntry::insert` report failure without inserting
  an element.
* `get_or_insert` / `get_or_insert_with` report failure without inserting.
* `replace` on an empty set reports failure and leaves it empty; replacing an
  existing element never allocates.
* `append` failure leaves the destination valid and usable (the source may be
  partially drained, matching the map contract).
* `split_off` failure leaves the original set byte-for-byte unchanged.
* `clone_in`, `from_iter_in`, and `from_array_in` report failure and leave the
  source unchanged.
* `extend` reports failure and leaves a valid prefix.
* `remove`, `retain`, and `clear` do not allocate and work with a failing
  allocator.
* Cursor insertion failure restores the cursor position and leaves the set
  empty.
* `difference_in`, `intersection_in`, `symmetric_difference_in`, and
  `union_in` report failure without mutating either input.
* Valid and invalid ranges never allocate or panic.

## Verification

* `cargo test`: all tests pass, including 45 in `tests/btree_set.rs` and 13 in
  `tests/btree_set_fallible.rs`.
* `cargo clippy --lib -- -D warnings`: clean.
* `cargo +nightly miri test --test btree_map --test btree_set --test
  btree_fallible --test btree_set_fallible --lib`: all B-tree suites pass with
  no UB diagnostics.

## Panic-free audit

`BTreeSet` has no `panic!`, `assert!`, `unwrap`, `expect`, or `unreachable!`
in its safe-API paths. The set-level operations that can fail already return
`Result`/`Option`:

* `range` → `Result<_, RangeError>`
* `get_or_insert_with` → `Result<_, GetOrInsertError>` (`KeyMismatch` replaces
  the standard library's assertion that the produced value equals the query)
* cursor `insert_after` / `insert_before` → `Result<_, InsertError>`
* cursor navigation and removal → `Option`

The shared node/search internals retain the standard library's hard invariant
checks (for example node capacity and equal-height descent). Those are private
and cannot be triggered by a safe set operation; `SAFETY.md` records the
reasoning.
