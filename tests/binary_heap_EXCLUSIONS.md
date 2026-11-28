# `BinaryHeap` test status

`tests/binary_heap.rs` is adapted from Rust 1.99.0:

* `library/alloctests/tests/collections/binary_heap.rs` — all 34 `#[test]`
  functions.
* `library/alloctests/tests/autotraits.rs` — `test_binary_heap`.
* `library/alloc/src/collections/binary_heap/mod.rs` — the unstable
  `PeekMut::refresh` API's documented behavior.

**Ported std tests: 33 of 34.** One std test is excluded (see below).
`tests/binary_heap.rs` contains 35 tests: the 33 ported tests (including the
adapted `test_trusted_len`), plus `test_peek_mut_refresh` and the autotrait
test. `tests/binary_heap_fallible.rs`
contains 14 allocation-failure tests that the std suite cannot express.

## Excluded std test

| Item | Reason |
|---|---|
| `test_in_place_iterator_specialization` | This test asserts pointer identity across `Vec -> BinaryHeap -> Vec` and depends on the unstable `SourceIter`/`InPlaceIterable`/`AsVecIntoIter` specialization traits. Those traits are not nameable by this crate, and the fallible `from_iter_in` path always builds a fresh `Vec` through `Vec::from_iter_in` (it cannot reuse a source allocation). The memory-safety property the test hints at (no element loss during collect) is covered by `test_from_iter`, `test_into_iter_collect`, and the allocation-failure tests. |

## Adapted tests (all still run)

| Test(s) | Adaptation |
|---|---|
| Every test | `BinaryHeap::new()` became `BinaryHeap::new_in(Alloc::SYSTEM)`. `BinaryHeap::from(iterable)` became `heap_from(iterable)` (`from_iter_in(...).unwrap()`). |
| Every allocating call | `push`, `extend`, `append`, and all `*_in` constructors are unwrapped. Allocation-failure behavior lives in `tests/binary_heap_fallible.rs`. |
| `test_exact_size_iterator`, `test_peek_and_pop`, `test_to_vec`, `panic_safe` | `heap.clone()` became `heap.clone_in(Alloc::SYSTEM).unwrap()`; there is no infallible `Clone` impl. |
| `test_trusted_len` | `std::iter::TrustedLen` is unstable and cannot be named. The adapted test (`check_exact_size_hints`) asserts the same observable contract: `size_hint` lower == upper and `ExactSizeIterator::len` agree for `IntoIterSorted` and `DrainSorted`. |
| `test_extend_ref` | There is no infallible `Extend<&T>` impl (extending allocates). The test extends with the owned item type instead. |
| `test_to_vec`, `check_to_vec` | This crate's `Vec` does not implement `PartialEq<std::vec::Vec<_>>`, so comparisons use `as_slice()`. |
| `panic_safe` | `rand::seq::SliceRandom::shuffle` replaced by a small Fisher-Yates helper over the crate's `DeterministicRng`; `crate::test_rng()` replaced by `DeterministicRng::new()`. The rest of the test is unchanged, including the `DROP_COUNTER` and comparison-panic integrity checks. |
| `test_drain_sorted_leak`, `test_retain_catch_unwind`, `panic_safe` | Still guarded by `cfg_attr(not(panic = "unwind"), ignore)`, as in std. They use `catch_unwind`; there are no `#[should_panic]` tests. |
| `assert_covariance` | Kept; `binary_heap::Drain` is covariant in both the borrow and the element lifetime, like std. |
| All tests | `assert!`/`assert_eq!`/`unwrap` are used only in test code. The library module itself contains none. |

## Added tests

* `test_peek_mut_refresh` ports the behavior documented for the unstable
  `PeekMut::refresh` (present in the 1.99.0 source) and checks both the
  "element is still the maximum" and "element moved down" cases without
  allocating.
* `test_binary_heap_autotraits` ports `autotraits.rs::test_binary_heap`
  (`BinaryHeap`, `Drain`, `DrainSorted`, `IntoIter`, `IntoIterSorted`, `Iter`,
  `PeekMut` are `Send + Sync` for `T = &u32`). The module supplies explicit
  `unsafe impl`s because the underlying crate `Vec`/`RawVec` store `NonNull`
  and do not themselves carry `Send`/`Sync` impls.

## API differences that affect the port

| std 1.99.0 | This port |
|---|---|
| `new()` | `new_in(alloc)` (no allocator-free constructor). |
| `with_capacity(cap)` | `with_capacity_in(cap, alloc) -> Result<_, ReserveError>`. |
| `push`, `reserve`, `reserve_exact`, `append`, `extend`, `shrink_to_fit`, `shrink_to` | Same names, return `Result<_, ReserveError>`. |
| `from_iter`, `From<[T; N]>` | `from_iter_in(iter, alloc)`, `from_array_in(array, alloc)`, both fallible. |
| `Clone::clone`, `Clone::clone_from` | `clone_in(alloc)`, `clone_from_in(&source, alloc)`, both fallible. |
| `Extend`, `Extend<&T>`, `FromIterator`, `Default` | Not implemented: these infallible traits cannot report allocation failure. |
| `IntoIter: Clone`, `IntoIterSorted: Clone` | Not implemented. Use `IntoIter::clone_in(alloc)` / `IntoIterSorted::clone_in(alloc)`. |
| `IntoIter: Default` | Not implemented: the wrapped `vec::IntoIter` has no public empty constructor. `Iter: Default` is implemented. |
| `pop`, `pop_if`, `peek`, `peek_mut`, `into_vec`, `into_sorted_vec`, `drain`, `drain_sorted`, `retain`, `clear`, `iter`, `into_iter_sorted` | Unchanged and infallible. |
| `From<Vec<T>>` / `From<BinaryHeap<T>> for Vec<T>` | Implemented; neither allocates. |
| `as_mut_slice`, `from_raw_vec` | Implemented with the std signatures (still `unsafe`). |

## Panic-free deviations

The standard implementation indexes `data[0]`, calls
`pop().unwrap_unchecked()` in `PeekMut::pop`, and uses `debug_assert!` in
`Hole`. Those constructs were replaced:

* `peek` uses `data.first()`; `PeekMut` dereferences use `get_unchecked(0)`
  guarded by the type invariant that a `PeekMut` only exists for a non-empty
  heap.
* `PeekMut::pop` uses a private `unsafe fn pop_unchecked` that reads the last
  element and updates the length without an `Option`.
* `Hole` keeps only `# Safety` comments; no debug assertions remain.
* Child-index arithmetic uses saturating operations, keeping
  `2 * pos + 1` total even for the theoretical ZST case where a heap can have
  a length near `usize::MAX`.
* No public operation converts a bounds/ordering problem into a panic. The
  only panics that can occur come from user code: a user `Ord`/`PartialOrd`
  implementation, an element destructor, or a `retain` predicate. As in std,
  changing the ordering of elements while they are in the heap is a logic
  error: results may be incorrect and elements may be leaked, but behavior is
  memory-safe. The `Hole` type restores moved-out elements during unwinding,
  and `RebuildOnDrop` re-establishes the heap invariant after a failed or
  unwound `retain`/`extend`/`clone_from_in`.

## Allocation-failure coverage

`tests/binary_heap_fallible.rs` installs a mock `Alloc` backed by
`libc` with two failure modes: fail the next call, or allow `n` successful
allocations and then fail. It covers:

| Operation | Test |
|---|---|
| `with_capacity_in` | `with_capacity_failure` (also checks zero-capacity never allocates) |
| `push` (first allocation) | `push_failure_leaves_heap_empty` |
| `push` (reallocation) | `push_realloc_failure_preserves_existing_elements` |
| `reserve`, `reserve_exact` | `reserve_failure_preserves_contents` |
| `shrink_to_fit`, `shrink_to` | `shrink_failure_preserves_contents` |
| `extend` before/after partial append | `extend_failure_restores_heap` |
| `from_iter_in` | `from_iter_failure` |
| `from_array_in` | `from_array_failure` |
| `clone_in` | `clone_failure_preserves_original` |
| `clone_from_in` | `clone_from_failure_leaves_valid_heap` |
| `append` (no swap and with swap) | `append_failure_preserves_both_heaps`, `append_failure_after_swap_preserves_both_heaps` |
| `peek_mut` after a failed push | `peek_mut_still_works_after_failed_push` |
| ZST allocation behavior | `zst_heap_never_allocates` |

Every test asserts the returned `ReserveError`, that no panic/abort occurs,
and that the max-heap invariant still holds (`assert_max_heap`). Where an
operation is allowed to keep a partial prefix (`extend`, `clone_from_in`),
the test checks the invariant after the failure and then reuses the heap.
