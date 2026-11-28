# Ported test status

`tests/vec.rs` is adapted from `library/alloctests/tests/vec.rs` in Rust
1.99.0. All tests compile and pass except the items below, which are
`#[cfg(any())]`-disabled with the reason shown.

## Deferred or not expressible with this API

| Test | Reason |
|---|---|
| `test_box_zero_allocator` | Exercises the unstable `allocator_api` with a custom-allocator `Box`; this crate's `Box` takes the size-only `Alloc` by value, so the test cannot be expressed. |
| `test_cow_from` | Ported in `tests/cow.rs::test_cow_from_slice`; `Cow` conversions are now covered by the generic `Cow` port. |
| `test_from_cow` | Ported in `tests/cow.rs::test_from_cow_slice_into_vec`. |

`test_into_boxed_slice` is now enabled: the `Box` port added
`Vec::into_boxed_slice`. The `Cow`-related tests above are re-enabled in
`tests/cow.rs` with fallible conversions.

## Not portable to the fallible, stable API

| Test(s) | Reason |
|---|---|
| `test_from_iter_specialization`, `test_from_iter_specialization_with_iterator_adapters`, `test_from_iter_specialization_head_tail_drop`, `test_from_iter_specialization_panic_during_iteration_drops`, `test_from_iter_specialization_panic_during_drop_doesnt_leak`, `test_from_iter_partially_drained_in_place_specialization`, `test_in_place_specialization_step_up_down`, `test_collect_after_iterator_clone`, `test_flatten_clone` | These assert nightly `FromIterator`/`InPlaceIterable` specialization behavior (in-place buffer reuse, `SourceIter`, `IntoIter: Clone`). We deliberately do not implement the infallible `FromIterator`/`Clone` traits, so there is no specialization to observe. Equivalent fallible behavior is provided by `Vec::from_iter_in` and `IntoIter::clone_in`. |
| `const_heap`, `const_heap_vec_macro`, `const_make_global_empty_or_zst_regression` | Require const-evaluation allocation (`const_make_global`). C `malloc` cannot run in a const context. |
| `test_vec_cycle`, `test_vec_cycle_wrapped` | These rely on `#[may_dangle]` on `Vec`'s `Drop` impl (nightly `dropck_eyepatch`), which lets a self-referential struct hold a `Vec` of references to itself. That attribute is unstable. |

## Adapted assertions (tests still run)

| Test | Adaptation |
|---|---|
| `test_small_vec_struct` | `Vec<T>` stores the three-pointer `Alloc` inline, so it is 6 words (48 bytes) instead of std's 3 words. |
| `test_try_reserve`, `test_try_reserve_exact` | Call the fallible `reserve`/`reserve_exact` directly; `ReserveError::kind()` exists for the ported assertions. |
| `test_try_with_capacity` | Calls `with_capacity_in`, which is already fallible. |
| `test_into_iter_drop_allocator` | Our `Alloc` is `Copy` with no destructor; the test checks that the buffer's `free` callback runs. |
| `from_into_inner` | The pointer-reuse assertion is dropped because `from_iter_in` does not specialize for `IntoIter`. |
| `test_partition`, `test_zip_unzip` | Use small fallible helpers instead of the infallible `Iterator::partition`/`unzip` (which need `Extend`/`FromIterator`). |
| `test_vec_dedup` | Uses an independent `naive_dedup` helper instead of the unstable `slice::partition_dedup`. |
| `test_extend_ref` | Uses `extend_from_slice` (our `extend` takes owned items). |
| `test_into_iter_next_chunk*`, `test_into_iter_advance_by` | `IntoIter` provides stable inherent equivalents (`next_chunk`, `next_chunk_back`, `advance_by`, `advance_back_by`); the error type borrows the remaining elements. |
| `test_into_iter_clone` | Uses std's `array::IntoIter` clone; the Vec sink is collected with `collect_in`. |

## Panic-free API adaptations

`Vec` and `RawVec` no longer panic on bad input. Operations that the standard
library panics on return an error instead, so the upstream `#[should_panic]`
tests now assert errors. `Vec` also no longer implements `Index`/`IndexMut`
itself (it still derefs to `[T]`; see below).

| Test | Adaptation |
|---|---|
| `test_index_out_of_bounds`, `test_slice_out_of_bounds_1`..`5` | Use the slice `get`/`get_mut` accessors, which return `Option`; `test_indexing` and `test_index` use `get`/`as_slice`. |
| `test_swap_remove_empty`, `max_remove`, `max_swap_remove` | Assert `Err(VecIndexError::OutOfBounds)`. |
| `max_insert` | Asserts `Err(VecError::Index(VecIndexError::OutOfBounds))`. |
| `test_drain_out_of_bounds`, `test_drain_inclusive_out_of_bounds`, `test_drain_index_overflow`, `test_drain_start_overflow`, `test_drain_end_overflow` | Assert `Err(VecRangeError::OutOfBounds)`. |
| `test_splice_out_of_bounds`, `test_splice_inclusive_out_of_bounds`, `max_splice` | Assert `Err(VecError::Range(VecRangeError::OutOfBounds))`. |
| `extract_if_out_of_bounds` | Asserts `Err(VecRangeError::OutOfBounds)`; the vector is unchanged. |
| `test_extend_from_within_out_of_rande` | Asserts `Err(VecError::Range(VecRangeError::OutOfBounds))`. |
| `test_into_flattened_size_overflow` | Returns `Err(ReserveError::CapacityOverflow)`; the elements are dropped and the allocation released. |
| `test_vec_truncate_fail` | The panic comes from the element's `Drop`, not from `Vec`, so it is wrapped in `catch_unwind`. |
| `test_try_remove` | Renamed to `test_remove`; the non-std `try_remove` helper was removed in favour of `remove` returning `Result<T, IndexError>`. |

Additional tests introduced by the port: `test_drain_start_greater_than_end`
covers `RangeError::StartGreaterThanEnd`, and `vec_index_and_range_errors`
checks that every index/range error path leaves the vector untouched.

### Indexing

`Vec` keeps `Deref<Target = [T]>` (a plain, non-panicking conversion) but drops
its own `Index`/`IndexMut` impls. Writing `v[i]` still compiles: the expression
resolves to `core`'s slice `Index` impl through the deref, and *that* impl
panics on out-of-bounds indices. Slice trait panics belong to `core::slice`, not
to this crate, and every inherent `Vec` operation is panic-free. Tests use
`get`/`get_mut`/`as_slice` when an index may be invalid.

## `raw_vec` tests

`src/raw_vec/tests.rs` is adapted from `alloc/src/raw_vec/tests.rs`. The ZST
reserve panic tests became error-returning assertions, and the allocator test
uses a fuel-bounded C allocator. The `niches` test notes that nested
`Option<...>` packing differs because std uses the internal `UsizeNoHighBit`
capacity niche, unavailable on stable.
