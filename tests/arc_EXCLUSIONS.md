# Ported Arc/Weak test status

`tests/arc.rs` is adapted from `library/alloctests/tests/arc.rs` and
`tests/weak.rs` from `library/alloctests/tests/sync.rs` in Rust 1.99.0.
There are 18 + 43 = 61 original tests. One additional test
(`new_uninit_and_zeroed`) was added for the `MaybeUninit` constructors.

Enabled and passing:

| File | Enabled | Original total |
|---|---|---|
| `tests/arc.rs` | 17 (16 original + 1 added) | 18 |
| `tests/weak.rs` | 36 | 43 |
| **Total original** | **52 of 61** | **61** |

Every disabled test is `#[cfg(any())]`-disabled in the source with the reason
inline. The remaining sections list them and the adaptations made to the
enabled tests.

## Disabled tests

| Test | Reason |
|---|---|
| `weak_may_dangle` (`arc.rs`) | Relies on `#[may_dangle]` on `Drop` (`dropck_eyepatch`), a nightly-only attribute. The test intentionally uses a self-referential `Weak<&str>` that only compiles with that attribute. |
| `test_unique_arc_weak` (`arc.rs`) | `UniqueArc` is gated behind the unstable `unique_rc_arc` feature and was not part of this port (Arc/Weak only). |
| `pin_coerce_unsized` (`arc.rs`, module) | Uses `CoerceUnsized` for both `Arc` and `UniqueArc`; `CoerceUnsized` is nightly-only and `UniqueArc` is unported. |
| `test_from_box` (`weak.rs`) | Requires `From<Box<T>> for Arc<T>`, which is not implemented (the `Box` port uses a different allocation/header layout). |
| `test_from_box_str` (`weak.rs`) | Requires the corresponding `From<Box<str>>` conversion, which is not implemented. |
| `test_from_box_slice` (`weak.rs`) | Requires the corresponding `From<Box<[T]>>` conversion, which is not implemented. |
| `test_from_box_trait` (`weak.rs`) | Requires the corresponding `From<Box<dyn Trait>>` conversion, which is not implemented. |
| `test_from_box_trait_zero_sized` (`weak.rs`) | Requires the corresponding `From<Box<dyn Trait>>` conversion (with a ZST payload), which is not implemented. |
| `test_maybe_thin_unsized` (`weak.rs`) | Exercises `Arc<CStr>` "maybe thin" DST support. This port does not provide `CStr` construction and only guarantees DST support for slices, `str`, and trait objects. |
| `arc_drop_dereferenceable_race` (`weak.rs`) | Still present but `#[cfg(miri)]`; it only runs under Miri, as in std, and was not run by the stable test command. |

These can be re-enabled when `Box`/`UniqueArc` are ported or when the crate is
allowed to use nightly features.

## API adaptations (tests still run)

| Test(s) | Adaptation |
|---|---|
| All `Arc::new(...)` / `Weak::new()` calls | `Arc::new_in(value, alloc)?` and `Weak::new_in(alloc)`; tests use `Alloc::SYSTEM` plus a small `arc(value)` helper that unwraps. |
| `uninhabited`, `trait_object` | Raw-pointer coercion replaces `CoerceUnsized` (which cannot be implemented on stable). Empty `Weak<Void>`/`Weak<u32>` are converted through a null fat pointer and `Weak::from_raw_in`. |
| `slice`, `test_unsized` | `Arc<[T; N]> -> Arc<[T]>` unsizing is replaced by `Arc::from_array_in` / `Arc::from_slice_in`. |
| `eq_unsized` | The unsizing coercion is replaced by `Arc::into_raw(...) as *const TestEq<[u8]>` and `Arc::from_raw_in`. |
| `eq_unsized_slice` | `ptr.cast_slice` is unstable; the fat pointer is rebuilt with `ptr::slice_from_raw_parts`. |
| `eq`, `eq_unsized` | std specializes `PartialEq` for `T: Eq` and returns early on pointer equality. Stable Rust cannot express that specialization, so the payload is always compared; the observable `RefCell` call count is 4 instead of 0. |
| `shared_from_iter_*` | `FromIterator`/`TrustedLen` specialization is not available. Tests call the fallible `Arc::<[T]>::from_iter_in`; the no-fuse and panic tests still exercise the same iterator behavior. |
| `test_from_str`, `test_copy_from_slice`, `test_clone_from_slice`, `test_clone_from_slice_panic` | `From<&str>` / `From<&[T]>` are replaced by `from_str_in` / `from_slice_in`. |
| `test_from_vec`, `test_array_from_slice` | Uses this crate's fallible `Vec` + `Arc::from_vec_in`; `TryFrom<Arc<[T]>> for Arc<[T; N]>` is replaced by the inherent `into_array::<N>()`. |
| `test_downcast` | `Arc<dyn Any + Send + Sync>` is built with a raw pointer cast instead of the unsizing coercion. |
| `test_into_from_raw_unsized`, `test_into_from_weak_raw_unsized` | Same raw-pointer cast for `Arc<dyn Display>`; `from_raw`/`from_raw_in` take an explicit `Alloc`. |
| `test_cowarc_clone_make_mut`, `test_cowarc_clone_unique2`, `test_cowarc_clone_weak`, `make_mut_unsized`, `issue_158875_make_mut_dont_leak_allocator` | `make_mut` returns `Result<&mut T, ReserveError>`; results are unwrapped. Because the same inherent name is defined for sized `T`, `[T]`, and `str`, fully-qualified calls use `Arc::<T>::make_mut` / `Arc::<[T]>::make_mut`. |
| `panic_no_leak`, `issue_158875_make_mut_dont_leak_allocator`, `arc_doesnt_leak_allocator` | Use this crate's custom `Alloc` with counting `malloc`/`free` callbacks instead of `std::alloc::Allocator`. The tests assert balanced allocation/free counts. |
| `new_uninit_slice_capacity_overflow` | The fallible constructor returns `Err(ReserveError::CapacityOverflow)` instead of panicking. |
| `_Foo` derive helper | `Default` was removed from the derive list because this crate has no infallible `Default for Arc<T>` (it would have to allocate with an implicit global allocator). |
| `show_arc`, `test_unsized` | Unchanged apart from construction. |

## Behavioural / API deviations from std

* `Arc`/`Weak` are not generic over an allocator: they store the crate's
  `Copy`-able [`Alloc`](../src/alloc.rs) internally.
* Constructors that allocate return `Result<_, ReserveError>` and keep the std
  name without a `try_` prefix (`new_in`, `new_cyclic_in`, `from_slice_in`,
  `from_vec_in`, `from_iter_in`, `new_uninit_slice_in`, ...).
* Allocating trait impls (`From`, `FromIterator`, `Default`) are intentionally
  absent; use the inherent fallible methods instead. `Clone` for `Arc`/`Weak`
  is refcount-only, so it stays infallible.
* `CoerceUnsized` is nightly-only, so unsizing must be done through
  `Arc::into_raw`/`Arc::from_raw_in` or through the typed constructors.
* `Arc::make_mut` returns `Result<&mut T, ReserveError>` because cloning may
  allocate. The same name is used for the sized, slice, and `str` impls, so a
  fully-qualified call on a DST should use turbofish
  (`Arc::<[T]>::make_mut(...)`).
* `Weak::new_in` represents the empty `Weak` with `None` internally.
  **`Weak::as_ptr` returns `Option<*const T>`**: `None` for the empty `Weak`
  (std returns a null sentinel pointer) and `Some(ptr)` for a live weak
  pointer. This is the only signature change made for the panic-free rule.
  `Weak::into_raw`/`into_raw_with_allocator` still return a null pointer for
  the empty `Weak`, and `Weak::from_raw_in` accepts null as that encoding.
* **Panic-free.** No safe `Arc`/`Weak` operation panics. Constructors,
  `make_mut`, and `Arc::<[T]>::into_array` report failure as `Result`.
  Reference-count overflow in `Arc::clone`, `Arc::downgrade`, or
  `Weak::upgrade` aborts through `libc::abort()`; it does not panic and cannot
  unwind. This matches `std`, which aborts in `Arc::clone`; a wrapped count
  would otherwise free the allocation while references are still alive. Only
  internal `debug_assert!`s (for invariants the safe API cannot break) remain.
* `UniqueArc`, `Arc::new_cyclic`'s infallible form, `Arc::map`/`try_map`,
  `Arc<CStr>` defaults, `Default` statics for empty slices, and the nightly
  `CloneToUninit`-based `clone_from_ref` helpers are not ported.
* `Arc`/`Weak` store an extra thin header pointer and the `Alloc` value, so
  their size differs from std's three-word `Arc` (the `Alloc` is three
  pointers and `Arc` keeps a thin header pointer plus a payload pointer).
