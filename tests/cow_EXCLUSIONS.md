# Ported `Cow` test status

`tests/cow.rs` is adapted from Rust 1.99.0:

* `library/alloctests/tests/borrow.rs` — all 6 tests.
* `library/alloctests/tests/cow_str.rs` — all 5 tests.
* `library/alloctests/tests/str.rs` — `test_cow_from`.
* `library/alloctests/tests/vec.rs` — `test_cow_from` and `test_from_cow`.

**Result: 42 tests, all passing.** 14 are the ported/adapted standard tests
above and 28 add coverage for the generic API, every fallible `ToOwned`
implementation, and allocation failure. `cargo +nightly miri test --test cow`
passes all 42 with no UB or leak reports.

No test uses `#[should_panic]`; the standard suite has no `Cow` panic tests.

## Ported, adapted tests

| Standard test | Port | Adaptation |
|---|---|---|
| `borrow.rs::test_from_cow_slice` | `test_from_cow_slice` | `Box`/`Rc`/`Arc` conversions use `into_owned_in` followed by the crate's fallible constructors, because `From<Cow>` is an infallible allocating trait. |
| `borrow.rs::test_from_cow_str` | `test_from_cow_str` | Same; `Box<str>`, `Rc<str>`, and `Arc<str>` are all exercised. |
| `borrow.rs::test_from_cow_c_str` | `test_from_cow_c_str` | `Box<CStr>` is exercised. `Rc`/`Arc<CStr>` are not supported by this port (see exclusions). |
| `borrow.rs::test_from_cow_os_str` | `test_from_cow_os_str` | `Box<OsStr>` is exercised. `Rc`/`Arc<OsStr>` are not supported by this port. |
| `borrow.rs::test_from_cow_path` | `test_from_cow_path` | `Box<Path>` is exercised. `Rc`/`Arc<Path>` are not supported by this port. |
| `borrow.rs::cow_const` | `cow_const` | Unchanged; `is_borrowed`/`is_owned` are `const fn`. |
| `cow_str.rs::check_cow_add_cow` | `check_cow_add_cow` | `+` became `add_cow_in`; `assert_eq!` compares through `as_str()`. |
| `cow_str.rs::check_cow_add_str` | `check_cow_add_str` | `+` became `add_in`. |
| `cow_str.rs::check_cow_add_assign_cow` | `check_cow_add_assign_cow` | `+=` became `add_assign_cow_in`; panic branches became `matches!` assertions. |
| `cow_str.rs::check_cow_add_assign_str` | `check_cow_add_assign_str` | `+=` became `add_assign_in`. |
| `cow_str.rs::check_cow_clone_from` | `check_cow_clone_from` | `Clone::clone_from` became `clone_from_in`; `String::with_capacity` became `String::with_capacity_in`. |
| `str.rs::test_cow_from` | `test_cow_from_str` | `Cow::from` still works for the non-allocating borrowed/owned constructors; the owned side uses `clone_in` because `Clone` allocates. |
| `vec.rs::test_cow_from` | `test_cow_from_slice` | Same; owned vector is cloned with `Vec::clone_in`. |
| `vec.rs::test_from_cow` | `test_from_cow_slice_into_vec` | `Vec::from(Cow)` became `Cow::into_owned_in`. |

## Excluded APIs

| Standard API | Reason / replacement |
|---|---|
| `trait ToOwned`, and every `ToOwned` implementation | `to_owned` cannot take an `Alloc` or return `ReserveError`. Replaced by [`FallibleToOwned`](../src/cow.rs). |
| `Clone`/`Clone::clone_from` for `Cow` | Same reason. Replaced by `Cow::clone_in` and `Cow::clone_from_in`. |
| `Cow::to_mut`, `Cow::into_owned` | Replaced by `to_mut_in`, `into_owned_in`. |
| `Default for Cow` | Requires `B::Owned: Default`, and the ported owned types deliberately have no infallible/global-allocator `Default`. No test depends on it. |
| `FromIterator<T> for Cow<'_, [T]>` | Allocates; `Vec::from_iter_in` plus `Cow::Owned` gives the same result. |
| `Add`/`AddAssign` for `Cow<'_, str>` | Allocating operators cannot fail. Replaced by `add_in`, `add_cow_in`, `add_assign_in`, and `add_assign_cow_in`. |
| `From<Cow<'_, str>> for String`, `From<Cow<'_, CStr>> for CString`, `From<Cow<'_, OsStr>> for OsString`, `From<Cow<'_, Path>> for PathBuf` | Allocating conversions. Use `Cow::into_owned_in`, which returns the owned value directly. |
| `From<Cow<'_, [T]>> for Vec<T>` | Same; `into_owned_in` already returns `Vec<T>`. |
| `From<Cow>` for `Box<[T]>`, `Box<str>`, `Box<CStr>`, `Box<OsStr>`, `Box<Path>`, `Rc<[T]>`, `Rc<str>`, `Arc<[T]>`, `Arc<str>` | Same; the tests compose `into_owned_in` with the existing fallible constructors. |
| `From<Cow>` for `Rc<CStr>`, `Rc<OsStr>`, `Rc<Path>`, `Arc<CStr>`, `Arc<OsStr>`, `Arc<Path>` | This port has no `Rc`/`Arc` constructors for these unsized payloads, so the conversion cannot be expressed. The `Box` destinations are tested. |
| `From<Cow>` for `Box<dyn Error>` variants | The crate does not port `Box<dyn Error>`. |
| Cross-type `PartialEq` implementations (`Cow<str>` vs `str`/`&str`/`String`, `Cow<CStr>` vs `CStr`/`CString`) | Not implemented; tests compare the `Deref` target (for example `cow.as_str() == "text"`). `Cow`-to-`Cow` equality, ordering, hashing, `Debug`, and `Display` are ported unchanged. |
| `DerefPure` implementations | `DerefPure` is an unstable, unsafe marker; it is not needed by any stable API. |
| `Cow::is_borrowed`/`Cow::is_owned` gated behind `cow_is_borrowed` | Ported as stable `const fn`; the port does not use unstable feature gates. |

## API deviations recorded by the port

| Standard API | Port | Reason |
|---|---|---|
| `Cow<'a, B>` where `B: ToOwned` | `Cow<'a, B>` where `B: FallibleToOwned` | The ownership trait must be allocator-aware and fallible. |
| `ToOwned::to_owned`, `ToOwned::clone_into` | `FallibleToOwned::to_owned_in(Alloc)`, `FallibleToOwned::clone_into_in(Alloc)` | Both return `Result<_, ReserveError>`. |
| `impl<T: Clone> ToOwned for T` | `impl<T: Clone> FallibleToOwned for T` | Same blanket rule; unsized types do not overlap. |
| `ToOwned for str`, `[T]`, `CStr`, `OsStr`, `Path` | `FallibleToOwned` implementations in `string.rs`, `vec/mod.rs`, `c_string.rs`, `ffi/os_str.rs`, and `path.rs` | `str`/`[T]`/`CStr`/`OsStr`/`Path` remain unsized, so they coexist with the blanket impl. |
| `String: Borrow<str>`, `Vec<T>: Borrow<[T]>`, `OsString: Borrow<OsStr>` | Added (`CString`/`PathBuf` already had them) | Required by `FallibleToOwned::Owned: Borrow<Self>` and `Deref`; non-allocating. |
| `Cow::to_mut`, `Cow::into_owned`, `Cow::clone`, `Cow::clone_from` | `to_mut_in`, `into_owned_in`, `clone_in`, `clone_from_in` | Every allocating operation takes an `Alloc` and returns `Result<_, ReserveError>`. |
| `Cow<str>::as_str` convenience | Kept and now takes `self: &Cow<'_, str>` | Preserves the string port's previous local `Cow` API and `String::from_utf8_lossy` callers. |

## Allocation-failure coverage

The nine tests below use a C mock whose `malloc` and `realloc` can return
null. They assert `ReserveError::AllocationFailed`, verify that the original
borrowed/owned value remains valid and unchanged where the API promises it,
and recover by re-running the operation:

| Test | Operations |
|---|---|
| `to_mut_allocation_failure_keeps_borrowed_cow_valid` | `to_mut_in` on `Cow<str>`. |
| `to_mut_on_owned_never_allocates` | `to_mut_in` on an already-owned `Cow<str>` succeeds with a failing allocator. |
| `into_owned_allocation_failure_is_reported` | `into_owned_in` for borrowed (fails) and owned (moves, never allocates). |
| `clone_in_allocation_failure_leaves_source_valid` | `clone_in` for owned (fails, source valid) and borrowed (never allocates). |
| `clone_from_allocation_failure_leaves_targets_valid` | `clone_from_in` into borrowed and owned targets; both stay valid, then recover. |
| `add_assign_allocation_failure_leaves_borrowed_cow_valid` | `add_assign_in`/`add_assign_cow_in` on a non-empty borrowed `Cow<str>`. |
| `add_to_empty_never_allocates` | `add_in`/`add_cow_in` under a failing allocator when no allocation is required. |
| `slice_to_mut_allocation_failure_keeps_borrowed_cow_valid` | `to_mut_in` on `Cow<[i32]>`. |
| `c_str_os_str_path_allocation_failure_is_reported` | `to_mut_in` on `Cow<CStr>`, `Cow<OsStr>`, and `Cow<Path>`, followed by recovery. |

`allocation_counting_for_non_allocating_paths` also uses the mock's counters to
prove that borrowed cloning, predicates, dereferencing, and moving an owned
value perform zero allocations.

## Miri

`cargo +nightly miri test --test cow` runs all 42 tests under Stacked Borrows,
including the mock-allocator failure cases, with no UB, aliasing, use-after-free,
or leak reports. No test is `#[cfg(miri)]`-skipped.
