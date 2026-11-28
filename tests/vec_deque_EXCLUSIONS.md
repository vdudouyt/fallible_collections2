# Ported `VecDeque` test status

`tests/vec_deque.rs` is adapted from Rust 1.99.0:

* `library/alloc/src/collections/vec_deque/tests.rs` (inline unit tests)
* `library/alloctests/tests/vec_deque.rs` (integration tests)

All 49 inline `#[test]` functions and all 115 external `#[test]` functions
(164 total) are present and pass. The 7 `#[bench]` functions are the only
excluded items; see below. `tests/vec_deque_fallible.rs` adds 14 tests for
allocation-failure and bounds-error behavior, which the standard-library suite
does not cover.

## Disabled tests

| Test(s) | Reason |
|---|---|
| `bench_push_back_100`, `bench_push_front_100`, `bench_pop_back_100`, `bench_pop_front_100`, `bench_retain_whole_10000`, `bench_retain_odd_10000`, `bench_retain_half_10000` | These are `#[bench]` functions, not tests. They require the unstable `test` crate and `#[bench]` attribute. The operations they measure are exhaustively covered by the functional tests. |

No functional test is disabled. In particular, tests that use `Box`
(`issue_53529`) run against `std::boxed::Box`, and panic-unwinding tests run
normally on this host.

## Adapted tests (still enabled)

| Test(s) | Adaptation |
|---|---|
| Every test | `VecDeque::new()` / `VecDeque::with_capacity(n)` became `new_in(Alloc::SYSTEM)` / `with_capacity_in(n, Alloc::SYSTEM).unwrap()`. Every allocating method (`push_*`, `insert`, `reserve*`, `extend*`, `prepend*`, `append`, `resize*`, `split_off`, `splice`, `shrink_to*`, `extend_from_within`, `prepend_from_within`) got `.unwrap()`. |
| `test_try_reserve`, `test_try_reserve_exact`, `test_try_reserve_inline`, `test_try_reserve_exact_inline` | `try_reserve*` is folded into the fallible `reserve*`; error checks use `ReserveError`/`ReserveError::kind` (which returns `Self`). |
| `test_reserve_exact_panic`, `test_append_zst_capacity_overflow` | The standard library panics; the fallible API returns `Err(ReserveError::CapacityOverflow)`, so the tests assert the error instead of `#[should_panic]`. |
| `test_index`, `test_index_out_of_bounds` | `Index`/`IndexMut` are not implemented because they would panic. Tests use `get`/`get_mut` and assert `Some`/`None`. |
| `test_range_start_overflow`, `test_range_end_overflow` | Range overflow returns `Err(RangeError::Overflow)` instead of panicking; tests assert the error variant. |
| `test_splice_out_of_bounds`, `test_splice_inclusive_out_of_bounds` | `splice` returns `Err(DequeError::Range(RangeError::EndOutOfBounds))`; the deque is unchanged. |
| `truncate_to_range_start_greater_than_end`, `truncate_to_range_end_past_len`, `truncate_to_range_start_past_len`, `truncate_to_range_inclusive_end_overflow` | `truncate_to_range` returns `Err(RangeError::...)`; the deque is unchanged. |
| `test_swap_panic`, `test_rotate_left_panic`, `test_rotate_right_panic` | `swap`/`rotate_*` return `Err(IndexError::OutOfBounds)`; the deque is unchanged. |
| `test_drain`, `test_drain_leak`, `test_drain_inline`, `test_extend_impl` | `drain` is fallible; every drain call got `.unwrap()` for ranges the test knows are valid. |
| `extract_if_*` | `extract_if` is fallible; valid ranges use `.unwrap()`. Invalid-range behavior is covered by `tests/vec_deque_fallible.rs`. |
| `test_range`, `test_range_mut` | `range`/`range_mut` are fallible; valid ranges use `.unwrap()`. |
| All `.clone()` / `clone_from` uses | The crate has no infallible `Clone` impl. Tests use `clone_in(Alloc::SYSTEM)` (via a local `clone_deque()` helper) and `clone_from_in`. |
| All `From`/`Into`/`FromIterator`/`Extend` uses | The crate provides fallible inherent replacements. Tests use a local `ToDeque` trait (`from_vec_in`, `from_array_in`, `from_iter_in`), `collect_deque()`, and inherent `extend`. `Vec::from(deque)` became `deque.into_vec()`. |
| `test_extend_basic`, `test_extend_trusted_len` | Both call the same fallible `extend`; there is no `TrustedLen` specialization on stable. The two test names are kept. |
| `test_collect_from_into_iter_keeps_allocation` | The `VecDeque::IntoIter` path asserts O(1) allocation reuse (`IntoIter::into_vecdeque`). The `Vec::IntoIter` path checks contents only because `FromIterator` specialization is unavailable on stable. |
| `test_from_vec`, `test_vec_from_vecdeque`, `test_from_zero_sized_vec` | Use this crate's `Vec` with `from_vec_in` / `into_vec` / `clone_in` rather than the standard `From` impls. |
| `test_append_permutations` | Compares against a slice (`correct[..]`) instead of a `std::vec::Vec`, because there is intentionally no `PartialEq<std::vec::Vec>` impl. |
| `assert_covariance` | Uses `fallible_collections2::vec_deque::Drain`, which is covariant over `T` like the standard library type. |
| `test_hash`, `test_hash_after_rotation`, `issue_80303` | Use a local `hash()` helper (std `DefaultHasher`) instead of the alloctests' `crate::hash`. |
| Tests asserting internal layout (`test_swap_front_back_remove`, `test_insert`, `test_remove`, `test_range*`, `test_drain*`, `test_shrink_to*`, `test_split_off`, `make_contiguous_*`) | These are integration tests and cannot name private fields. `VecDeque` exposes three `#[doc(hidden)]` helpers: `__set_head_for_test` (fallible, returns `Result`), `__head_for_test`, and `__raw_capacity_for_test`. The exhaustive loops are preserved. `tester.len = 0` became `tester.clear()` followed by the head setter; `list.is_contiguous()` was replaced by `!list.as_slices().1.is_empty()`. |
| `struct_with_counted_drop!` / `CrashTestDummy` | The alloctests helper macros/types are not available outside the standard library; equivalent local definitions are in `tests/vec_deque.rs`. |
| `assert_matches!` | Replaced by a local `assert_matches!` macro built on `matches!`, since `std::assert_matches` is unstable. |

## API deviations

The fallible API intentionally differs from `std::collections::VecDeque`:

* Constructors: only `new_in(alloc)` and `with_capacity_in(capacity, alloc)`
  (the latter returns `Result`). `new()`/`with_capacity()`/`Default` are not
  provided.
* No safe operation panics. Bounds failures are reported with small error
  types exported from `fallible_collections2::vec_deque`:
  * `IndexError::OutOfBounds` for `swap`, `rotate_left`, `rotate_right`, and
    the test-only `__set_head_for_test`.
  * `RangeError::{StartGreaterThanEnd, EndOutOfBounds, Overflow}` for
    `range`, `range_mut`, `drain`, `extract_if`, and `truncate_to_range`.
  * `Error::{Index, Range, Reserve}` for operations that both index/range and
    allocate: `insert`, `insert_mut`, `split_off`, `splice`,
    `extend_from_within`, and `prepend_from_within`.
  * `remove`, `swap_remove_front`, and `swap_remove_back` return `Option<T>`,
    and `get`/`get_mut` return `Option<&T>`/`Option<&mut T>`.
* The panicking `Index<usize>`/`IndexMut<usize>` impls are not provided; use
  `get`/`get_mut` or `as_slices`/`as_mut_slices` instead. There is no `Deref`
  impl.
* `Clone`, `Extend`, `Extend<&T>`, `FromIterator`, `From<Vec>`, `From<[T; N]>`,
  and `Into<Vec>` are not implemented as traits because they can allocate
  infallibly. Inherent replacements are `clone_in`, `clone_from_in`, `extend`,
  `extend_front`, `prepend`, `from_iter_in`, `from_vec_in`, `from_array_in`,
  and `into_vec`.
* `reserve`/`reserve_exact`/`shrink_to`/`shrink_to_fit` return
  `Result<(), ReserveError>`.
* `try_reserve`/`try_reserve_exact` are not duplicated: the main methods are
  already fallible.
* `Splice` creation (`splice`) is fallible because it reserves capacity for the
  replacement iterator's size hint. If the replacement iterator lies about its
  size hint and the deque cannot grow while `Splice` is dropped, the remaining
  replacement elements are dropped.
* `Iterator::advance_by`/`advance_back_by` are unstable trait methods; `Iter`,
  `IterMut`, and `IntoIter` expose them as inherent methods. `Iter::is_empty`,
  `IterMut::is_empty`, and `IntoIter::is_empty` are likewise inherent.
* `IntoIter::into_chunk`/`next_chunk` specializations from the standard library
  are not overridden (they are unstable `Iterator` methods). The normal
  `Iterator` API is fully supported.
* `VecDeque` and its iterators implement the same `Send`/`Sync` bounds as the
  standard library.
