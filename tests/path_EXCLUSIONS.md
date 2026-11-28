# Path / OsStr test status and exclusions

`tests/path.rs` and `tests/os_string.rs` are adapted from Rust 1.99.0:

* `library/std/tests/path.rs` — all Unix-applicable tests.
* `library/std/src/ffi/os_str/tests.rs` — all Unix-applicable tests.
* `library/std/src/sys/os_str/bytes/tests.rs` — both tests
  (`slice_debug_output`, `display`).

**Adapted std tests: 29 path + 24 OS-string = 53.** The files additionally
contain 12 path tests and 6 OS-string tests for the new fallible APIs, ASCII
helpers, lossy display, and allocation failure. In total the two integration
test binaries contain **41 + 30 = 71 tests**.

Source/target versions: Rust 1.99.0 (`b940084d7`), Unix `bytes` OS-string
backend (`Vec<u8>` / `[u8]`).

## Excluded path tests

| Test | Reason |
|---|---|
| `into` | Uses `From<Cow<'_, Path>>` conversions. `Cow` and `FallibleToOwned` are now ported, but the allocating `From` trait cannot propagate allocation failure; use `Cow::into_owned_in` and the fallible `PathBuf` constructors instead. |
| `test_pathbuf_leak` | The test frees the leaked buffer with `std::string::String::from_raw_parts`, which assumes the Rust global allocator. This crate's buffer was allocated by the explicit `Alloc`; freeing it through the global allocator is not a sound contract and Miri would flag/reject it. `PathBuf::leak` itself is still provided and exercised indirectly by the code path; a safe reclaim API is a TODO. |
| `test_decompositions_windows` | Windows path syntax/prefixes. The port uses std's Unix `bytes` backend and never produces `Prefix` components. |
| `test_decompositions_cygwin` | Cygwin-specific path syntax; not a supported target for this backend. |
| `test_pop` (Windows cases) | Windows prefixes/drive-relative paths; Unix cases are ported. |
| `test_set_file_name` (Windows cases) | Windows separator/prefix cases; Unix cases are ported. |
| `test_compare` (Windows cases) | Windows prefix/case-sensitivity cases; Unix cases are ported. |
| `test_clone_into` | `ToOwned::clone_into` is an infallible trait method. The equivalent fallible operation (`OsString::clone_from_in`) is tested in `tests/os_string.rs::test_os_str_clone_into`. |
| `into_rc` | `Rc<Path>`/`Arc<Path>` conversions are not ported (allocating `Rc`/`Arc` constructors already have fallible equivalents, but the `From`/`ToOwned` trait impls cannot be fallible). |
| `test_unix_absolute` | `path::absolute` reads the current directory through `std::env`; the crate is `no_std` and does not port filesystem/environment APIs. |
| `test_windows_absolute` | Same as above, plus Windows-only. |
| `test_extension_path_sep` | std asserts a panic. This port is panic-free: `set_extension` returns `PathError::InvalidExtension`, and the adapted test asserts the error and that the path is unchanged. |
| `test_extension_path_sep_alternate` (Windows) | Windows separator is rejected by the same rule; the Unix version (backslash is a normal character) is ported. |
| `clone_to_uninit` | Uses the unstable `CloneToUninit` trait. Not available on stable and not part of the port. |
| `test_eq_receivers` (`Cow` receiver variants) | `Cow<'_, Path>` now exists, but the cross-type `PartialEq` implementations are not ported (they cannot be expressed without the `Cow` conversion traits). The borrow/owned receiver comparisons are ported. |
| `normalize_lexically` (Windows cases) | Windows prefix/root cases. The Unix cases are ported through `normalize_lexically_in`. |
| `compare_path_like_to_str_like` (`String` cases) | The crate is `no_std` and has no `String` type. The `str`/`Path`/`PathBuf` comparisons are ported. |
| `test_trim_trailing_sep` (Windows/Cygwin cases) | Windows separator/drive cases; Unix cases are ported. |
| Filesystem tests/methods (`metadata`, `symlink_metadata`, `canonicalize`, `read_link`, `read_dir`, `exists`, `is_file`, `is_dir`, `is_symlink`, `try_exists`, `absolute`) | These require `std::fs`/`std::env`; the crate is `no_std`. They have no allocation-free or fallible-without-std meaning in this port. |

## Excluded OS-string tests

| Test | Reason |
|---|---|
| `test_os_string_leak` | Same allocator-reclaim problem as `test_pathbuf_leak`. |
| `test_os_string_join` | Tests `[S]::join`, which is implemented via the unstable `alloc::slice::Join` trait and allocates infallibly. A fallible `join` helper is not part of the core `PathBuf` requirement. |
| `test_os_string_default` | `Default for OsString` would have to choose an allocator (`Alloc::SYSTEM`) and is therefore omitted under the "no `new()`, only `new_in(allocator)`" rule. `Default for &OsStr` and `Default for Box<OsStr>` do not allocate and are ported. |
| `into_rc` | `Rc<OsStr>`/`Arc<OsStr>` conversions are not ported (see path `into_rc`). |
| `slice_between_surrogates`, `slice_surrogate_edge`, `os_str_slice_at_windows` | Windows WTF-8/surrogate cases. |
| `clone_to_uninit` | Unstable `CloneToUninit`; not part of the port. |
| `test_os_str_slice_at*` panic forms | std's `split_at`/`slice_encoded_bytes` panic on invalid boundaries/ranges. The port returns `Option`, so the tests assert `None` instead of `#[should_panic]`. |

## Not provided (infallible allocating traits/APIs)

The following std APIs allocate and therefore cannot be implemented
infallibly. They are replaced by `*_in` / fallible equivalents:

| std API | fallible equivalent |
|---|---|
| `OsString::new`, `OsString::with_capacity` | `OsString::new_in`, `with_capacity_in` |
| `From<&str>` / `From<&OsStr>` / `From<String>` for `OsString` | `from_str_in`, `from_os_str_in` |
| `Clone for OsString` / `PathBuf` | `clone_in`, `clone_from_in` |
| `Default for OsString` / `PathBuf` | `new_in(alloc)` |
| `PathBuf::new`, `PathBuf::with_capacity` | `new_in`, `with_capacity_in` |
| `From<...> for PathBuf`, `FromStr for PathBuf` | `from_str_in`, `from_os_str_in`, `from_path_in`, `from_os_string` (non-allocating) |
| `Path::to_path_buf`, `Clone for Path` / `ToOwned` | `to_path_buf_in`, `clone_in` |
| `Path::join`, `with_file_name`, `with_extension`, `with_added_extension`, `with_trailing_sep` | `join_in`, `with_file_name_in`, `with_extension_in`, `with_added_extension_in`, `with_trailing_sep_in` |
| `Extend` / `FromIterator` for `PathBuf` and `OsString` | `extend_in`, `from_iter_in` |
| `fmt::Write for OsString` | `push_str` (returns `Result`) |
| `OsStr::to_os_string` | `to_os_string_in` |
| `OsStr::to_string_lossy`, `Path::to_string_lossy` | Not ported: lossy conversion must allocate a `String` on invalid data, and this crate has no fallible string type. `to_str()` and `as_encoded_bytes()` are available; `Display` implements lossy formatting without allocating. |
| `OsString::into_string`, `PathBuf::into_string` | Require `String` (see above). |
| `PathBuf::into_boxed_path`, `OsString::into_boxed_os_str` | Provided but fallible (`Result<Box<...>, ReserveError>`) because shrinking the buffer may reallocate. |
| `Path::absolute`, `normalize_lexically` | `normalize_lexically_in` is provided; `absolute` needs `std::env`. |
| `Rc`/`Arc`/`Cow` conversions and comparisons | Not ported (infallible trait impls). |

## API deviations forced by panic-free / fallible rules

* `PathBuf::push`, `set_file_name`, `reserve`, `reserve_exact`,
  `shrink_to_fit`, `shrink_to`, `set_trailing_sep`, `push_trailing_sep`,
  `extend_in`, `PathBuf::with_capacity_in`, `Path::to_path_buf_in`,
  `Path::join_in`, `Path::with_file_name_in`, `Path::normalize_lexically_in`
  return `Result<_, ReserveError>` (or `NormalizeError`).
* `PathBuf::set_extension` / `add_extension` return
  `Result<bool, PathError>`; `PathError` distinguishes allocation failure from
  a separator-containing extension (std panics in the latter case).
* `Path::with_extension_in` / `with_added_extension_in` return
  `Result<PathBuf, PathError>`.
* `PathBuf::into_boxed_path` and `OsString::into_boxed_os_str` return
  `Result<_, ReserveError>`.
* `OsStr::split_at` returns `Option`; `OsStr::slice_encoded_bytes` returns
  `Option<&OsStr>`; `OsString::truncate` returns `bool` (std panics on an
  invalid boundary).
* All `new()` constructors are absent; `new_in(alloc)` is the only
  constructor.

## Platform scope

The OS-string layer follows std's Unix `bytes` backend: `OsString` is a
fallible `Vec<u8>` and `OsStr` is `[u8]`; every byte sequence is valid. The
Windows WTF-8 backend (surrogate encoding, the `Prefix` parser, and Windows
separator rules) is not ported. `Prefix`/`PrefixComponent` are present for API
completeness, but `parse_prefix` always returns `None`, matching Unix std.
