# `Rc`/`Weak` port status

`tests/rc.rs` is adapted from `library/alloctests/tests/rc.rs` in Rust 1.99.0.
It contains all 65 `#[test]` functions from that file; 48 are enabled and 17
are `#[cfg(any())]`-disabled with the reasons below. `tests/rc_fallible.rs`
adds allocation-failure coverage that the standard suite does not have, and
`tests/rc_api.rs` adds coverage for ported stable methods (`new_uninit*`,
`new_zeroed*`, `as_ptr`, `get_mut_unchecked`, count manipulation, and
`into_array`) that the upstream test file does not exercise.

There is no separate `weak.rs` in the 1.99.0 test tree; `Weak` is covered by
the `rc.rs` tests.

## Disabled tests

| Test(s) | Reason |
|---|---|
| `trait_object` | Requires unsize coercion (`Rc<u32> -> Rc<dyn Any>`, `Weak<u32> -> Weak<dyn Any>`). `CoerceUnsized`/`Unsize` are unstable (`#![feature(coerce_unsized)]`), so a custom `Rc` cannot opt in on stable. There is also no constructor for trait-object values. |
| `eq` | The std implementation specializes `PartialEq` for `T: Eq` (`RcEqIdent`) so that two pointers to the same allocation do not call the inner `PartialEq` at all. Stable Rust has no specialization. The port compares the inner values unconditionally, which is semantically correct but changes the comparison count that this test asserts. See also `float_nan_ne` and `partial_eq`, which are enabled and verify the required `PartialEq` behavior. |
| `eq_unsized` | Both `eq`'s specialization issue and unsize coercion `Rc<TestEq<[u8; 3]>> -> Rc<TestEq<[u8]>>`. |
| `weak_may_dangle` | Requires `#[may_dangle]` on `Drop for Weak` (nightly `dropck_eyepatch`). Without it the test does not compile, because the borrow checker assumes `Weak<'a>`'s destructor may access `&'a str`. |
| `test_maybe_thin_unsized` | Constructing `Rc<CStr>` requires unsize coercion (or a dedicated `CStr` constructor). `CStr` is not a ported container. |
| `test_from_box` | `From<Box<T>> for Rc<T>` moves a `Box` allocation into the `Rc`. `From<Box<T>>` is not implemented: the ported `Box` and the reference-counted types use different allocation/header layouts, so this would require reallocation. |
| `test_from_box_str` | Requires the corresponding `From<Box<_>>` conversion, which is not implemented. |
| `test_from_box_slice` | Requires the corresponding `From<Box<_>>` conversion, which is not implemented. |
| `test_from_box_trait` | Requires `From<Box<_>>` plus trait-object unsizing, neither of which is implemented. |
| `test_from_box_trait_zero_sized` | Requires `From<Box<_>>` plus trait-object unsizing, neither of which is implemented. |
| `test_downcast` | Requires `Rc<dyn Any>` (unsize coercion) and the `Any` downcast API for `Rc<dyn Any>`, which cannot be constructed on stable without `CoerceUnsized`. |
| `test_unique_rc_weak` | `UniqueRc` is unstable (`unique_rc_arc`) and was outside the assigned port (`Rc`, `Weak`, `RcBox`). |
| `test_unique_rc_drop_weak` | Same `UniqueRc` dependency. |
| `test_unique_rc_drops_contents` | Same `UniqueRc` dependency. |
| `test_unique_rc_with_alloc_drops_contents` | Same `UniqueRc` dependency. |
| `test_unique_rc_weak_clone_holding_ref` | Same `UniqueRc` dependency. |
| `test_unique_rc_unsizing_coercion` | Same `UniqueRc` dependency, plus unsize coercion. |
| `mod pin_coerce_unsized` (not a `#[test]`) | Exercises `Pin` coercion for `Rc`/`UniqueRc`; `Pin` coercion support for custom pointers (`PinSafePointer`/`pin_coerce_unsized_trait`) and `UniqueRc` are unstable. |

## Adapted tests (still enabled)

| Test | Adaptation |
|---|---|
| `uninhabited` | Keeps the `Weak<Void>` dangling/clone/upgrade assertions; the `Weak<dyn Any>` unsizing half is excluded with `trait_object`. |
| `slice` | Uses `Rc::<[u32]>::from_array_in` and `from_slice_in` instead of `Rc<[u32; 3]> -> Rc<[u32]>` unsizing coercion. |
| `eq_unsized_slice` | Builds the two `Rc<[()]>` values with `from_slice_in` (different lengths) instead of forging slice metadata with unstable `ptr::cast_slice`. |
| `shared_from_iter_normal` | Uses the fallible `Rc::<[T]>::from_iter_in` instead of `Iterator::collect`. |
| `shared_from_iter_trustedlen_normal`, `shared_from_iter_trustedlen_panic`, `shared_from_iter_trustedlen_no_fuse` | Uses `from_iter_in`; the `TrustedLen` marker/specialization path is not available on stable. The observable behavior (contents, ZST handling, panic cleanup) is still checked. |
| `panic_no_leak` | Uses a counting `Alloc` with this crate's allocator API instead of `std::alloc::Allocator`. |
| `test_into_from_raw_unsized` | Keeps the `Rc<str>` raw round-trip; the `Rc<dyn Display>` half needs unsize coercion and is excluded. |
| `test_into_from_weak_raw_unsized` | Keeps the `Rc<str>`/`Weak<str>` raw round-trip; the `dyn Display` half is excluded. |
| `test_cowrc_clone_make_unique`, `test_cowrc_clone_unique2`, `test_cowrc_clone_weak`, `test_cowrc_unsized` | `Rc::make_mut` is fallible, so calls are followed by `.unwrap()`. |
| `test_from_owned` | Uses `Rc::new_in(value, Alloc::SYSTEM)` instead of the allocating `From<T>` impl. |
| `test_new_weak`, `weak_counts` | Uses `Weak::new_in(Alloc::SYSTEM)` instead of `Weak::new`. |
| `test_from_str` | Uses `Rc::<str>::from_str_in`. |
| `test_copy_from_slice`, `test_clone_from_slice`, `test_clone_from_slice_panic` | Use `Rc::<[T]>::from_slice_in` instead of `From<&[T]>`. |
| `test_from_vec` | Builds the source with our `Vec::from_array_in` and uses `Rc::<[T]>::from_vec_in`. |
| `test_array_from_slice` | Uses `Rc::<[T]>::into_array` through the ported `TryFrom` impl. |
| `test_rc_cyclic_with_*` | Uses the fallible `Rc::new_cyclic_in(.., Alloc::SYSTEM)`. |
| `issue_158875_make_mut_dont_leak_allocator` | The original checks a reference-counted allocator value; our `Alloc` is a plain `Copy` C-allocator, so the test instead verifies with a counting allocator that `make_mut`'s steal path frees both allocations. |
| `new_uninit_slice_capacity_overflow` | Layout overflow is reported as `Err(ReserveError::CapacityOverflow)` instead of panicking with `"capacity overflow"`. |

## API differences from `std::rc`

* `Rc::new(value)` is `Rc::new_in(value, alloc) -> Result<_, ReserveError>`.
* All allocating constructors/conversions are fallible inherent methods:
  `Rc::<[T]>::from_slice_in`, `from_array_in`, `from_vec_in`, `from_iter_in`,
  `Rc::<str>::from_str_in`, `new_uninit_in`, `new_zeroed_in`,
  `new_uninit_slice_in`, `new_zeroed_slice_in`, `new_cyclic_in`.
  `From`, `Default`, and `FromIterator` impls are intentionally absent.
* `Rc::make_mut(this) -> Result<&mut T, ReserveError>`. It keeps the std name
  (no `try_` prefix). A private `RcMakeMut` trait stands in for the unstable
  `CloneToUninit`: it is implemented for `T: Clone`, `[T] where T: Clone`, and
  `str`.
* Unsize coercions (`Rc<[T; N]> -> Rc<[T]>`, `Rc<T> -> Rc<dyn Trait>`) are not
  available because `CoerceUnsized`/`Unsize` are unstable. Use the direct
  constructors and `Rc::<[T]>::into_array` instead.
* `Rc::allocator(this)` and `Weak::allocator(&self)` return `Alloc` by value
  (the crate allocator is `Copy`) rather than `&A`.
* `Weak::new()` is `Weak::new_in(alloc)`; there is no `Default for Weak`.
* `PartialEq` does not have the `T: Eq` pointer-equality fast path (stable Rust
  has no specialization). Results are unchanged.
* **Panic-free.** No safe `Rc`/`Weak` operation panics. `Weak::as_ptr` on the
  empty `Weak` from `Weak::new_in` returns the dangling sentinel pointer
  (`usize::MAX as *const T`), like `std`. `Rc::make_mut`, the constructors, and
  `Rc::<[T]>::into_array` report failure as `Result`.
* Reference-count overflow in `Rc::clone`/`Rc::downgrade` aborts the process
  through `libc::abort()`; it does not panic and cannot unwind. This matches
  `std`, which aborts on overflow. The count is not allowed to wrap, so no
  allocation can be freed while a reference is still alive. Only internal
  `debug_assert!`s (for invariants the safe API cannot break) remain.
* Over-aligned values are supported by over-allocating and storing the
  allocator base pointer immediately before `RcBox`; deallocation remains
  size-free as required by this crate's `Alloc` API.
