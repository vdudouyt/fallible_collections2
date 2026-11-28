# `LinkedList` test status

`tests/linked_list.rs` is adapted from Rust 1.99.0:

* `library/alloc/src/collections/linked_list/tests.rs` — all 41 `#[test]`
  functions.
* `library/alloctests/tests/linked_list.rs` — `test_hash`.
* `library/alloctests/tests/autotraits.rs` — `test_linked_list`.
* `library/alloctests/tests/collections/eq_diff_len.rs` —
  `linkedlist_evil_eq`.
* `library/alloctests/tests/vec.rs` —
  `zst_collections_iter_nth_back_regression` (the `LinkedList` part).

**Adapted std tests: 45. Excluded std test items: 1** (the `ExtractIf`
autotrait assertion, which std itself has commented out with a `FIXME`; see
below). There are no `#[bench]` functions for `LinkedList`.

`tests/linked_list.rs` additionally contains 12 tests for the fallible bounds
API, allocator-mismatch handling, `remove_current_as_list`, early-dropped
`extract_if`, `push_*_mut` references, over-aligned elements, iterator
defaults, debug formatting, the allocator accessor, and iterator trait
bounds. `tests/linked_list_fallible.rs` adds 15 allocation-failure tests,
which the standard-library suite cannot express.

## The excluded item

| Item | Reason |
|---|---|
| `autotraits.rs::test_linked_list` — `require_send_sync::<ExtractIf<...>>` | The std source comments this assertion out with a `FIXME`. `ExtractIf` contains `Option<NonNull<Node<T>>>`, and `NonNull` is not `Send`/`Sync`; the std type does not add explicit unsafe impls either. The rest of the autotrait assertions (list, `Iter`, `IterMut`, `IntoIter`, `Cursor`, `CursorMut`) run unchanged. |

`Drain` and `FrontBackSplitIter` do not exist for `LinkedList` in Rust
1.99.0 (they are not present in
`library/alloc/src/collections/linked_list.rs`), so there is nothing to port.
Draining is provided by `extract_if`.

## Adapted tests (all still run)

| Test(s) | Adaptation |
|---|---|
| Every test | `LinkedList::new()` became `new_in(Alloc::SYSTEM)`. Every allocating operation (`push_front`, `push_back`, `push_front_mut`, `push_back_mut`, `insert_after`, `insert_before`, `extend`, `from_iter_in`, `clone_in`, `clone_from_in`) is unwrapped. |
| All `.collect::<LinkedList<_>>()` / `From<[T; N]>` | Replaced by `LinkedList::from_iter_in(..., A)` / `from_array_in(..., A)` via the local `list_from`/`collect_list` helpers. |
| All `.clone()` on lists | `LinkedList::clone_in(Alloc::SYSTEM)`. |
| All `Extend`/`Extend<&T>` uses | Inherent fallible `extend` (owned items) and `extend_ref` (`&T where T: Copy`). |
| `test_append`, `test_extend` | `append` returns `Result<(), ListError>` because it must reject merging lists with different allocators. `test_extend` notes that std's `append` specialization is not observable; the resulting contents are identical. |
| `test_split_off`, `test_split_off_2`, `test_26021`, `test_clone_from` | `split_off` returns `Result<LinkedList<T>, ListError>` (`OutOfBounds` instead of a panic); the tests unwrap the successful splits. |
| `test_cursor_mut_insert`, `test_cursor_push_front_back`, `test_cursor_pop_front_back`, `test_cursor_pop_front_index` | Cursor allocation/insertion methods are unwrapped. `c.index` (a private field in std) is asserted through `CursorMut::__index_for_test`, a `#[doc(hidden)]` helper, because the public `index()` returns `None` at the ghost element while the raw field is still meaningful. |
| `test_allocator` | The unstable `allocator_api` custom allocator was replaced by a counting `Alloc` (`malloc`/`free` callbacks around libc). It asserts that a node is allocated by `push_back` and freed by `remove`/drop. |
| `test_allocator`-adjacent new tests | `test_append_allocator_mismatch` and `test_splice_allocator_mismatch` verify that node ownership is never transferred between distinct allocator callbacks. |
| `test_fuzz` | Uses a local deterministic xorshift RNG instead of the std `rand::RngCore`. |
| `test_hash` | Uses `std::hash::DefaultHasher` instead of the alloctests' private `crate::hash` helper. |
| `check_links` | The private-field link walk became `LinkedList::__check_links()`, a `#[doc(hidden)]` helper. It checks `prev`/`next` consistency, head/tail, and the cached length, with a cycle guard. |
| `extract_if_drop_panic_leak` | Uses `tests/support/crash_test.rs` (the same `CrashTestDummy` helper as other ports). |
| `extract_if_pred_panic_leak`, `test_drop_panic` | Keep the std `catch_unwind` behavior and the `panic=abort` ignore attributes. |
| `linkedlist_evil_eq` | Builds lists with `from_array_in`. `PartialEq` still checks length before comparing elements, so `Evil::eq` is never called. |
| `zst_collections_iter_nth_back_regression` | Only the `LinkedList` portion is present; the other collection portions belong to their own ports. |
| `test_linked_list_autotraits` | Uses `require_send_sync::<T>()` type assertions rather than the std async-block helper; the set of types is otherwise identical minus `ExtractIf`. |

## API deviations (not missing tests)

The fallible, panic-free API intentionally differs from
`std::collections::LinkedList`:

* Constructors: only `new_in(alloc)`. `new()` and `Default` are not provided.
* Not implemented as traits because they allocate infallibly: `Clone`,
  `Extend`, `FromIterator`, `From<[T; N]>`, `Default`. Inherent replacements:
  `clone_in`, `clone_from_in`, `extend`, `extend_ref`, `from_iter_in`,
  `from_array_in`.
* `push_front`, `push_back`, `push_front_mut`, `push_back_mut`,
  `insert_after`, `insert_before` return `Result<(), ReserveError>`.
* `split_off` returns `Result<Self, ListError>` and `remove` returns
  `Result<T, ListError>`; `ListError::OutOfBounds` replaces the std panics.
* `append`, `splice_after`, and `splice_before` return
  `Result<(), ListError>` so that lists backed by different allocators cannot
  exchange nodes.
* `IntoIter<T>` has no `Default` impl: constructing it would require choosing
  an allocator behind the caller's back. `Iter`/`IterMut` keep their
  `Default` impls (they do not allocate).
* The std `#[may_dangle]` attribute on `Drop for LinkedList` is nightly-only,
  so drop-check may be stricter for self-referential types.
* `Drop`, `clear`, and `extract_if` keep the std behavior when an element
  destructor or the `extract_if` predicate panics: remaining nodes are still
  freed and the list stays internally consistent.
* `Hash` uses `self.len().hash(state)` because
  `Hasher::write_length_prefix` is unstable. This is identical for hashers
  that use the default implementation, but a custom `Hasher` that overrides
  the unstable method will not observe the length prefix from `LinkedList`.
* Rust 1.99.0 has no `LinkedList::insert`; positional insertion is provided
  by `CursorMut::insert_after` / `insert_before` (both fallible here) and by
  `push_front` / `push_back`. `remove` is the only indexed mutation in the
  std source and is ported with an `OutOfBounds` result.
