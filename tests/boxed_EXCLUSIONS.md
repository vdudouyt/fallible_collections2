# Box test status

`tests/boxed.rs` is adapted from the Rust 1.99.0 boxed tests:

* `library/alloctests/tests/boxed.rs` (all 6 tests)
* `library/alloctests/tests/misc_tests.rs`, whose module comment is literally
  "Test for `boxed` mod" (all 11 tests)
* `library/alloctests/tests/lib.rs::test_boxed_hasher`
* `library/alloctests/tests/slice.rs`: `test_to_vec`,
  `test_box_slice_clone`, and `test_box_slice_clone_panics`

**Adapted std tests: 21.** All are enabled (two are ignored only when the test
binary is built with `panic=abort`, matching the std attributes). **1 std test
is disabled** (listed below). The file additionally contains 22 tests for
constructors, raw conversion, over-aligned allocation, ZSTs, fallible
allocation, and the stable-only iterator entry points.

## Disabled tests

| Test | Reason |
|---|---|
| `library/alloctests/tests/slice.rs::test_in_place_iterator_specialization` | Asserts that `Box<[T]> -> Vec<T> -> IntoIter -> collect` reuses the same buffer through nightly `InPlaceIterable`/`SourceIter` specialization. This crate deliberately has no infallible `FromIterator`, and stable Rust cannot express that specialization. |
| `library/alloctests/tests/thin_box.rs` (entire file) | Tests `ThinBox`, which is not part of the `Box` port (it is a separate unstable type). |
| `library/alloctests/tests/vec.rs::test_box_zero_allocator` | Requires the unstable `allocator_api` and custom-allocator `Box<[T], &A>`; already excluded from the Vec port. `Box` in this crate takes the size-only `Alloc` by value. |

## Adapted assertions / API changes (tests still run)

| Test(s) | Adaptation |
|---|---|
| `uninitialized_zero_size_box`, `box_deref_lval`, `raw_*`, `deref`, `f64_slice`, `i64_slice`, `str_slice`, `boxed_slice_from_iter`, `test_to_vec`, `test_boxed_hasher` | Use `Box::new_in(value, Alloc::SYSTEM)`, `Box::new_uninit_in`, `Box::<[T]>::new_uninit_slice_in`, `Box::from_slice_in`, `Box::from_str_in`, and `Box::from_iter_in` instead of the allocation-free constructors / `From` / `FromIterator`. |
| `box_clone_and_clone_from_equivalence`, `box_clone_from_ptr_stability`, `test_box_slice_clone`, `test_array_from_slice` | Use fallible `Box::clone_in` / `Box::clone_from_in` instead of `Clone`; `test_array_from_slice` relies on the ported non-allocating `TryFrom<Box<[T]>> for Box<[T; N]>`. |
| `test_box_slice_clone_panics` | Same as above; the test verifies that already-cloned elements are dropped when a later clone panics. |
| `any_move`, `test_show`, `raw_trait`, `test_boxed_hasher`, `pin_coerce_unsized::pin_coerce_unsized_box` | Stable Rust does not allow `CoerceUnsized` for user-defined types, so `Box<T> -> Box<dyn Trait>` uses `Box::into_unsized(b, |p| p as *mut dyn Trait)`. The tests otherwise assert the same behavior. |
| `panic_no_leak` | Uses a size-only `Alloc` wrapper around libc `malloc`/`free` that counts live allocations, instead of `allocator_api`. |

## Not provided (infallible trait impls and unstable APIs)

These allocating `std` trait implementations cannot report failure and are
replaced by inherent fallible methods:

| std trait | fallible equivalent |
|---|---|
| `From<T> for Box<T>` | `Box::new_in` |
| `From<&[T]>` / `From<&mut [T]>` / `From<[T; N]>` for `Box<[T]>` | `Box::<[T]>::from_slice_in` / `from_array_in` |
| `From<&str>` / `From<&mut str>` for `Box<str>` | `Box::<str>::from_str_in` |
| `From<Vec<T>> for Box<[T]>` | `Vec::into_boxed_slice` / `Box::<[T]>::from_vec_in` |
| `FromIterator<_>` for `Box<[T]>` and `Box<str>` | `Box::from_iter_in` |
| `Clone for Box<T>` / `Box<[T]>` / `Box<str>` | `Box::clone_in`, `Box::clone_from_in` |
| `Default for Box<T>` | `Box::default_in` |
| `Default for Box<[T]>` / `Box<str>` / `Pin<Box<T>>` | Ported normally: these do not allocate (a dangling empty slice/string is used), so the std trait impls are available unchanged. |
| `From<E: Error> for Box<dyn Error>` (and `String`/`&str`/`Cow` variants) | Not ported; they allocate, and `Box<dyn Error>` itself is not implemented. |

Other unstable APIs that are intentionally omitted: `try_map` (requires
`Try`/`Residual`), `Box::into_unique` (`Unique`), `DerefPure`,
`CoerceUnsized`/`DispatchFromDyn`, `Fn`/`FnMut`/`FnOnce`/`AsyncFn*` and
`Coroutine` impls (unstable lang items), `Allocator` impl, and the nightly
`PinSafePointer`/`LegacyReceiver` impls. `Box::map` and `Box::take` are ported
in fallible form (`map` returns `Result`).

`Hasher for Box<H>` forwards the stable methods; the unstable
`write_length_prefix`/`write_str` extras are not forwarded (their default
implementations are used).

## Behavior deviations

* **Panic-free.** No safe `Box`/`BoxedArrayIntoIter` operation panics: all
  allocating operations return `Result`, length-mismatched conversions return
  `Err(original)`, and raw-pointer/metadata operations are `unsafe` with their
  preconditions documented. The only panics come from user code (an element
  `Clone`/`Drop`, an `Any` value's destructor, or a `Box::map` closure); the
  allocation is still freed in those cases.
* `Box<T>` stores the three-pointer (word-sized on this target: 24-byte)
  `Alloc` inline, so it is four words rather than std's one word. It is still
  non-null, aligned, and ABI-transparent for nothing; do not pass it through
  C `T*` boundaries as a single pointer.
* `Box::from_raw_in`/`Box::from_non_null_in` require the pointer to come from
  this crate's allocation path with the same `Alloc`, because over-aligned
  allocations store their base pointer in a header immediately before the
  data. The std contract (a pointer from any `Global` allocation) is not
  sufficient here.
* `IntoIterator` by value for `Box<[I]>` and `Box<[T; N]>`, and by mutable
  reference, would overlap stable Rust's blanket
  `impl<T: Iterator> IntoIterator for T`/`for &mut T` (std suppresses the
  overlap with unstable negative `!Iterator` impls). Inherent `into_iter`
  methods are provided for the value case; `IntoIterator for &Box<[I]>` and
  `&Box<[T; N]>` are implemented normally (shared references are not covered
  by the blanket impl).
* `Iterator for Box<I>::last` uses the fold-based fallback rather than std's
  sized-iterator specialization. Results are identical; only performance
  differs.
* `BoxedArrayIntoIter` does not implement `TrustedLen` or override the
  unstable `advance_by`/`advance_back_by`/`is_empty` methods.
* `Drop for Box<T>` is an ordinary `Drop` implementation (std relies on
  compiler drop glue ordering). A guard frees the allocation even when the
  contained value's destructor panics; `panic_no_leak` covers this.
