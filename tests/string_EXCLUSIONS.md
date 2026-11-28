# Ported `String` test status

`tests/string.rs` is adapted from Rust 1.99.0:

* `library/alloctests/tests/string.rs` — all 60 `#[test]` functions.
* `library/alloctests/tests/str.rs` — the 7 cases that exercise owned
  `String`s rather than the `str` primitive.

**Result: 99 tests, all passing.** 59 of the 60 `string.rs` tests are present
(one excluded, see below), 7 tests come from `str.rs`, 15 add coverage for
APIs the std suites do not reach, and 18 exercise allocation failure with a
mock `Alloc`. `cargo +nightly miri test --test string` passes all 99 with no
UB or leak reports.

The 12 `#[should_panic]` tests from the standard suite were converted into
error-returning assertions; no test in this file uses `#[should_panic]`.

## Excluded tests

| Test | Reason |
|---|---|
| `test_vectors` | Only exercises `std::format!` on `std::vec::Vec`; it does not touch `String` at all, and `format!` requires a global allocator. |

## Ported from `str.rs`

| Test | Notes |
|---|---|
| `test_collect` (as `test_collect_str`) | `chars().collect::<String>()` became `String::from_chars_in`. |
| `test_into_bytes` | Compares `Vec<u8>` with a byte slice. |
| `vec_str_conversions` | Builds both strings through the fallible constructors. |
| `test_into_string` | `Box<str>` round-trip through `into_boxed_str`/`from_boxed_str`. |
| `test_box_slice_clone` | `Box<str>::clone()` became `Box<str>::clone_in(Alloc)`. |
| `utf8` | Unchanged except for constructors. |
| `utf8_chars` | `collect()` became `from_chars_in`; the `invalid_from_utf8` lint is allowed on the literal cases from the std test. |

## `str.rs` tests not ported

`str.rs` tests the `str` primitive, which this crate does not reimplement
(string *slicing* and iteration come from `core::str` through `Deref`). The
following groups therefore do not apply to this port:

| Group (representative tests) | Reason |
|---|---|
| `test_le`, `test_find`, `test_rfind`, `test_find_str`, `test_contains*`, `test_starts_with`, `test_ends_with`, `test_is_empty`, `test_split*`, `test_lines`, `test_trim*`, `test_is_whitespace`, `test_to_lowercase`, `test_to_uppercase`, `test_word_to_titlecase`, `test_to_casefold_unnormalized`, `test_escape_*`, iterator tests (`test_iterator*`, `test_chars*`, `test_bytes*`, `test_char_indices*`, `mod pattern`, …) | These are `str` methods/iterators, available unchanged through `String`'s `Deref<Target = str>`. Re-porting them would test `core`, not this crate. |
| `mod slice_index`, `test_str_slice_*`, `test_split_at*`, `floor_char_boundary`, `ceil_char_boundary` | Indexing/slicing panics are deliberately replaced by `String::get`/`get_mut`; the fallible replacements are covered by `test_slicing`, `test_get_mut`, and `test_is_char_boundary`. |
| `test_is_utf8`, `test_const_is_utf8`, `from_utf8_mostly_ascii`, `const_from_utf8_mostly_ascii`, `from_utf8_error`, `test_str_from_utf8` | Exercise `core::str::from_utf8`; `String::from_utf8`'s validation path is covered by `test_from_utf8`. |
| `test_concat_*`, `test_join_*`, `test_repeat` | `str::concat`/`join`/`repeat` allocate with the global allocator. The `String` methods that feed them (`push_str`, `add`, `extend_str`) are covered instead. |
| `test_cow_from` | Covers `std::borrow::Cow`, not `String`; it is ported in `tests/cow.rs::test_cow_from_str`. The local conversions remain covered by `test_from_cow_str` and `test_from_utf8_lossy`. |
| `test_as_bytes`, `test_as_ptr`, `test_str_default`, `test_str_container`, `test_str_multiline`, `test_str_escapes`, `const_str_ptr`, `utf8_char_counts`, `test_unsafe_slice`, `test_copy_from_str`, `test_total_ord`, `different_str_pattern_forwarding_lifetimes` | `str`/const/formatting tests, or global-allocation-heavy (`format!`, `" ".repeat`). |

## Adapted tests (still enabled)

| Test(s) | Adaptation |
|---|---|
| Every test | `String::new()`/`String::from(s)` became `String::new_in(Alloc)`/`String::from_str_in(s, Alloc)`. Every allocating call (`push`, `push_str`, `insert*`, `reserve*`, `shrink_to*`, `split_off`, `replace_range`, `extend_from_within`, `extend*`, `add*`, `into_boxed_str`, `clone*`) returns `Result` and is unwrapped in the test. |
| `test_from_str` | `"…".parse()` became `String::from_str_in`. The `FromStr` trait cannot take an allocator. |
| `test_from_cow_str` | Uses the local `Cow` and `Cow::into_owned_in`; `From<Cow>` cannot take an allocator. |
| `test_unsized_to_string`, `test_simple_types`, `test_from_char`, `test_str_concat` | `ToString::to_string`/`From<char>`/`format!` allocate without an allocator parameter. They became `ToString::to_string_in`, `String::from_char_in`, and `String::add`. |
| `test_split_off_past_end`, `test_split_off_mid_char` | `#[should_panic]` replaced by `Err(StringError::Index(IndexError::…))` plus an unchanged-state assertion. |
| `test_str_truncate_split_codepoint` | `#[should_panic]` replaced by `Err(IndexError::NotCharBoundary)`. |
| `remove_bad`, `insert_bad1`, `insert_bad2` | `#[should_panic]` replaced by `IndexError::NotCharBoundary` / `OutOfBounds` assertions. |
| `test_drain_start_overflow`, `test_drain_end_overflow` | `#[should_panic]` replaced by `Err(IndexError::OutOfBounds)`; the string is asserted unchanged. |
| `test_replace_range_{start,end}_char_boundary`, `test_replace_range_{,inclusive_}out_of_bounds`, `test_replace_range_{start,end}_overflow` | `#[should_panic]` replaced by the corresponding `StringError`/`IndexError`. The "evil `RangeBounds`" tests are kept unchanged and check one-shot bound evaluation. |
| `test_slicing` | `&s[..]` etc. became `s.get(..)`, with additional `None` cases for out-of-bounds and mid-code-point ranges. |
| `test_from_iterator` | `chars().collect::<String>()`, `Extend<char>`, `Extend<&str>`, and `Extend<Vec<&str>>` became `from_chars_in`, `extend`, `from_strs_in`, and `extend_str`. |
| `test_drain` | `drain(..).collect::<String>()` became `String::from_chars_in(drain, Alloc)`; ignored drains use `.unwrap()`. |
| `test_extend_ref` | `extend(&['b','a','r'])` became `extend_ref(&['b','a','r'])` because `extend` is the owned-`char` method (mirroring `Vec`). |
| `test_try_with_capacity`, `test_try_reserve`, `test_try_reserve_exact` | Folded into the fallible `with_capacity_in`/`reserve`/`reserve_exact`. The `isize::MAX` cases use the always-failing mock allocator so no real `isize::MAX` allocation is attempted (Miri reports those as resource exhaustion); overflow cases still assert `ReserveError::CapacityOverflow`. |
| `test_retain` | Kept, including the panic-in-predicate case, which proves the string is still valid UTF-8 afterwards. `#[cfg_attr(not(panic = "unwind"), ignore)]` is retained from std. |

## API deviations recorded by the port

| Standard API | Port | Reason |
|---|---|---|
| `String::new`, `with_capacity` | `new_in(alloc)`, `with_capacity_in(cap, alloc)` | No global allocator; constructors take `Alloc`. |
| `try_with_capacity`, `try_reserve`, `try_reserve_exact` | Removed; `with_capacity_in`, `reserve`, `reserve_exact` are already fallible | No `try_` prefix, per crate rules. |
| `truncate`, `split_off`, `insert`, `insert_str`, `replace_range`, `extend_from_within`, `drain`, `remove` | Return `Result`/`Option` (`IndexError`, `StringError`, `ReserveError`) | Panic-free. `truncate(len > self.len())` stays a successful no-op like std. |
| `Index`/`IndexMut` for `String` | Removed; `get`/`get_mut` provided | Indexing panics off code-point boundaries. `Deref<Target = str>` still gives read-only `str` methods. |
| `Clone`, `clone_from`, `Default` | `clone_in(alloc)`, `clone_from_in(source, alloc)`; no `Default` | Allocating trait methods cannot take an `Alloc`. |
| `From<&str>`, `From<&mut str>`, `From<&String>`, `From<Box<str>>`, `From<char>`, `From<Cow<str>>`, `From<String> for Box<str>`, `TryFrom<Vec<u8>>` | `from_str_in`, `from_boxed_str`, `from_char_in`, `into_boxed_str` | Allocating conversions take an `Alloc`; non-allocating box/vec conversions keep their natural names. |
| `FromIterator`, `Extend`, `ToString`, `FromStr` | `from_chars_in`, `from_strs_in`, `extend`, `extend_ref`, `extend_str`, `to_string_in`, `from_str_in` | Trait signatures cannot be fallible or allocator-aware. |
| `Add`/`AddAssign` | `add`, `add_assign` (both fallible) | `+`/`+=` cannot fail. |
| `String::from_utf8_lossy` returning `std::borrow::Cow` | Takes `Alloc`, returns `crate::Cow<'_, str>` (`Borrowed`/`Owned`) | The crate's `Cow` is allocator-aware and fallible; `alloc::borrow::Cow` requires the `alloc` crate, which is not linked. |
| `From<Box<str>> for String`, `From<String> for Box<str>`, `From<String> for Vec<u8>`, `TryFrom<Vec<u8>>` | `from_boxed_str`, `into_boxed_str`, `into_bytes`, `from_utf8` keep the std names | These conversions do not allocate (or reuse an allocation that already carries its `Alloc`), so no extra allocator parameter is needed. |
| `fmt::Write for String` | Preserved | The trait cannot return `ReserveError`; on allocation failure it returns `fmt::Error`. `ToString::to_string_in` uses an internal writer that records the exact `ReserveError` instead. |
| `remove_matches`/`replace_first`/`replace_last` bound by `core::str::pattern::Pattern` | Bound by the local `Pattern` trait, implemented for `char`, `&str`, `String`, `&String` | `Pattern` is unstable and unusable on stable. Closure patterns are not supported. `remove_matches` is allocation-free (single left-to-right pass), so it stays infallible. |
| `FromUtf16Error` | Also carries a `ReserveError` variant, exposed through `reserve_error()` | UTF-16 conversion has two failure modes: invalid data and allocation failure. |
| `into_raw_parts` / `from_raw_parts` | `into_raw_parts_in` (4-tuple with `Alloc`) / `from_raw_parts_in` | The size-only `Alloc` must travel with the pointer. |

## Allocation-failure coverage

All 18 tests at the end of `tests/string.rs` use a C mock whose `malloc` and
`realloc` can return null. They assert `ReserveError` (directly or through
`StringError`/`FromUtf16Error`) and that the original contents, length, and
capacity are unchanged, and that the same value remains usable once the
allocator recovers. Covered operations: `with_capacity_in`, `from_str_in`,
`push`, `push_str`, `insert`, `insert_str`, `reserve`, `reserve_exact`,
`shrink_to_fit`, `split_off`, `replace_range`, `extend_from_within`,
`into_boxed_str`, `clone_in`, `from_utf8_lossy`, `from_utf16`, and
`to_string_in`, plus a mixed-operation round trip under the mock allocator.

## Miri

`cargo +nightly miri test --test string` runs the whole file (including the
mock-allocator and `cargo`-style formatting tests) with no UB, aliasing,
use-after-free, or leak reports. No test is `#[cfg(miri)]`-skipped.
