# CString / CStr test status

`tests/c_string.rs` is adapted from the Rust 1.99.0 sources:

* `library/alloctests/tests/c_str.rs` (1 test)
* `library/alloctests/tests/c_str2.rs` (20 tests)
* `library/alloctests/tests/c_str_alloc_error.rs` (1 test)

**Ported/adapted std tests: 21 of 22.** One std test (`into_rc`) is replaced
by a documented exclusion. The file additionally contains 32 tests for the
fallible constructors, raw conversion, allocation failure, panic-free
replacement APIs, formatting, and large inputs.

Sources ported:

* `library/alloc/src/ffi/c_str.rs` (`CString`, `NulError`,
  `FromVecWithNulError`, `IntoStringError`, trait impls)
* `library/core/src/ffi/c_str.rs` (`CStr`, `FromBytesWithNulError`,
  `FromBytesUntilNulError`, `Bytes`)

## Excluded std tests

| Test | Reason |
|---|---|
| `c_str2.rs::into_rc` | Converts `CString`/`&CStr` into `Rc<CStr>`/`Arc<CStr>` via `From`. Those conversions allocate a fresh `RcBox`/`ArcInner`, so they cannot be infallible; implementing them would require global allocation or new fallible trait impls outside this port's scope. The equivalent direct conversions between `CString`, `CStr`, and `Box<CStr>` are covered. |

## Adapted std tests

| Test | Adaptation |
|---|---|
| `c_str.rs::to_str` | The `to_string_lossy` half is dropped: it returns `Cow<'_, str>` and needs an allocating conversion; `CStr::to_str` validation and the ported `Cow<'_, CStr>` APIs are unchanged. |
| `c_str2.rs::simple`, `c_string_from_empty_string` | `CString::new` → `CString::new_in(..., alloc)`. |
| `c_str2.rs::build_with_zero1`, `build_with_zero2` | `CString::new` → `CString::new_in`. |
| `c_str2.rs::to_owned` | `CStr::to_owned` → `CStr::to_owned_in(alloc)`. |
| `c_str2.rs::into_boxed` | `Box::from(&CStr)` → `CStr::to_boxed_in(alloc)`; `Box<CStr>::into_c_string()` → the associated function `Box::into_c_string(boxed)` (arbitrary self types are unstable). |
| `c_str2.rs::boxed_default` | `Default for Box<CStr>` allocates, so it is replaced by `Box::<CStr>::default_in(alloc)`. |
| `c_str2.rs::test_c_str_clone_into` | `ToOwned::clone_into` → `CStr::clone_into_in(target, alloc)`; the same-length fast path still preserves the pointer. |
| `c_str2.rs::cstr_index_from`, `cstr_index_from_empty` | `Index<RangeFrom<usize>>` panics out of bounds, which is forbidden by the panic-free rule. It is replaced by `CStr::get(range) -> Option<&CStr>`; the empty-index test asserts `None` instead of using `#[should_panic]`. |
| `c_str_alloc_error.rs::clone_into_alloc_failure_leaves_target_valid` | Uses the crate's `Alloc` mock (null-returning `malloc`/`realloc`) and asserts `Err(ReserveError::AllocationFailed)` instead of catching an unwind from a panicking global allocator. The invariant under test is unchanged: on failure the target still ends in its nul byte and keeps its contents. |

## Not provided (infallible / allocating trait impls)

These std trait implementations allocate and cannot report failure. They are
replaced by inherent fallible methods:

| std API | fallible equivalent |
|---|---|
| `CString::new`, `From<&str>` / `From<&[u8]>` / `From<Vec<u8>>` | `CString::new_in(t, alloc)` |
| `CString::from_vec_unchecked` | `CString::from_vec_in(v)` / `CString::from_vec_unchecked(v)` (both `Result`) |
| `CString::from_vec_with_nul_unchecked` | Ported unchanged; it performs no allocation because the buffer is adopted without shrinking. |
| `CString::from_vec_with_nul` | Ported unchanged (`Result<_, FromVecWithNulError>`); no allocation is needed. |
| `From<Vec<NonZero<u8>>> for CString` | `CString::from_vec_of_nonzero_in(v)` (fallible because the terminator may grow the vector) |
| `From<&CStr> for CString`, `ToOwned for CStr` | `CStr::to_owned_in(alloc)`, `CString::from_c_str_in(s, alloc)` |
| `Clone for CString` / `Clone::clone_from` | `CString::clone_in(alloc)` / `CString::clone_from_in(source, alloc)` |
| `Default for CString` | `CString::default_in(alloc)` |
| `From<&CStr>` / `From<&mut CStr>` / `From<Cow<CStr>>` for `Box<CStr>` | `CStr::to_boxed_in(alloc)` |
| `Clone for Box<CStr>`, `Default for Box<CStr>` | `Box::<CStr>::clone_in(alloc)`, `Box::<CStr>::default_in(alloc)` |
| `CStr::to_owned`, `ToOwned::clone_into` (infallible forms) | `CStr::to_owned_in`, `CStr::clone_into_in` |
| `CStr::into_c_string(self: Box<Self>)` | `Box::<CStr>::into_c_string(boxed)` |
| `CString::from_raw` / `into_raw` | `CString::from_raw_in(ptr, alloc)` / `into_raw` / `into_raw_with_allocator` (the custom allocator is size-free but not recoverable from the pointer, so `from_raw` needs it explicitly) |
| `Index<RangeFrom<usize>> for CStr` | `CStr::get(RangeFrom<usize>) -> Option<&CStr>` |

Note: `CString::new_in` returns `NewError`, not `NulError`, because std's
`NulError` cannot represent an allocation failure. `NulError` itself is ported
as a struct with `nul_position` and `into_vec`.

## Not ported because they need infallible allocating trait impls

`String` and `Cow` now exist, but the standard `FromStr`/`ToOwned`/`From<Cow>`
traits cannot propagate `ReserveError`, so the following APIs are omitted
(their fallible `*_in` counterparts are used instead):

* `CString::into_string`, `IntoStringError`
* `CStr::to_string_lossy`
* `impl FromStr for CString`
* `impl TryFrom<CString> for String`
* `impl From<Cow<'_, CStr>> for CString`, `impl From<CString> for Cow<'_, CStr>`,
  `impl From<&'_ CStr> for Cow<'_, CStr>`, `impl From<&'_ CString> for Cow<'_, CStr>`
  (`Cow::into_owned_in`, `Cow::from(&CStr)`, and `Cow::from(CString)` cover the
  behaviour with explicit fallibility)
* `impl From<CString> for Arc<CStr>`, `impl From<&CStr> for Arc<CStr>`,
  `impl From<CString> for Rc<CStr>`, `impl From<&CStr> for Rc<CStr>`,
  `impl Default for Rc<CStr>`
* The `PartialEq<Cow<'_, CStr>>` family (compare through `Deref`)
* `impl fmt::Display for CString` (std only provides it indirectly through
  `Deref`/lossy conversion)
* `core::error::Error::source` for `IntoStringError` (type not ported)

Unstable APIs are likewise omitted: `CStr::bytes` / `Bytes`,
`CStr::display`, the `cstr_display`/`cstr_bytes` features, and the
`const_eval_select`-based debug assertions inside
`CStr::from_bytes_with_nul_unchecked`.

## Behavior deviations

* **Panic-free.** `CStr::from_bytes_with_nul_unchecked` performs no runtime
  or debug check; its precondition is documented and the function is `unsafe`.
  No ported API panics on invalid input; error cases return `Result`/`Option`.
* **`NulError` / `FromVecWithNulError` are not `Clone`.** Cloning them would
  clone a `Vec<u8>` with the global allocator and cannot be made fallible
  without adding allocation to `Clone`.
* **`CStr::clone_into_in` does not reuse the target's spare capacity.** It
  returns the same observable result and preserves the pointer on the
  equal-length path, but a different-length copy allocates a fresh buffer.
  This is what makes allocation failure trivially panic-free.
* **`CString::with_capacity_in` capacity is not observable.** The value stores
  a `Box<[u8]>` like std, so after construction the boxed slice reports only
  its length. The allocation still has the requested size (deallocation is
  size-free in this crate).
* **`CString::allocator()` exists**; std's `CString` does not expose one
  because the `Global` allocator is implicit.
* **`CString::from_raw_in` needs an allocator.** std's `from_raw` can recover
  it from the global allocator; this crate's `Alloc` is not stored in the
  allocation. Use `into_raw_with_allocator` when the pointer crosses C code.
* `CStr::from_bytes_with_nul`/`from_bytes_until_nul` are not `const fn`
  (std's are); the byte search uses `iter().position`, which is not
  const-stable. `CStr::from_ptr` and `from_bytes_with_nul_unchecked` remain
  `const` (the `cstr_const_constructor` test exercises the latter).
* `CStr`'s `Debug` output matches std exactly (verified against
  `core::ffi::CStr` for valid UTF-8, escapes, and invalid bytes), but it is
  implemented directly rather than through the unstable `core::bstr` type.
