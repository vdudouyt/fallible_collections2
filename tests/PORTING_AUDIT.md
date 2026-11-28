# Test-porting audit (Rust 1.99.0)

This records which 1.99.0 test sources were ported, so the test count can be
checked against the upstream tree.

## Per-container suites

| Type | Upstream test source(s) | Functions / generated tests | Status |
|---|---|---|---|
| `Vec` | `alloctests/tests/vec.rs`, `alloc/src/raw_vec/tests.rs` | 154 + 6 | All 154 `Vec` tests and all 6 `raw_vec` tests present by name; 137 of the upstream `Vec` tests are enabled and 17 are disabled (documented in `tests/EXCLUSIONS.md`), plus 2 panic-free regression tests. Upstream panic tests now assert errors; `Vec` no longer has `Index`/`IndexMut`. |
| `VecDeque` | `alloc/src/collections/vec_deque/tests.rs`, `alloctests/tests/vec_deque.rs` | 49 + 115 | All 164 present and enabled. The 7 `#[bench]` functions are not tests. Panicking index/range tests now assert `IndexError`/`RangeError`; `#[should_panic]` coverage was replaced. |
| `VecDeque` alloc-error / bounds | `alloctests/tests/vec_deque_alloc_error.rs` | 1 + 13 | Adapted to the fallible API as `shrink_failure_is_returned_not_unwound`, plus 13 allocation-failure and panic-free bounds tests. |
| `HashMap` | `std/src/collections/hash/map/tests.rs` | 52 | All ported; plus 10 fallible, 1 `eq_diff_len`, 1 Vec regression, and 1 panic-free `get_disjoint_mut` test. |
| `HashMap` (vendored hashbrown) | `vendor/hashbrown-0.17.1` (`src/map.rs`, `src/raw.rs`, `src/raw_entry.rs`, `src/table.rs`, `tests/*.rs`) | 105 unit + 8 integration + 275 doc-tests | Vendored tests included under `vendor/hashbrown/tests`; all pass. Run with `cargo test --manifest-path vendor/hashbrown/Cargo.toml`. |
| `HashSet` | `std/src/collections/hash/set/tests.rs` | 25 | All ported; plus selected hashbrown set/stress tests, 12 fallible tests, and 1 panic-free key-mismatch test. |
| `BTreeMap` | `alloc/src/collections/btree/map/tests.rs` | 117 attributes → 136 tests | All 136 generated tests present. Panic-free rewrite: `range`/`range_mut` return `Result<_, RangeError>`, `Index`/`IndexMut` are not implemented, and range panic tests assert `RangeError`. |
| `BTreeMap` internals | `btree/node/tests.rs`, `btree/borrow/tests.rs` | 3 + 1 | Ported as unit tests (`src/btree/node/tests.rs`, `src/btree/borrow/tests.rs`). |
| `Box` | `alloctests/tests/boxed.rs`, `misc_tests.rs`, `slice.rs` (Box cases), `test_boxed_hasher` | 22 | 21 enabled, 1 disabled (`InPlaceIterable` specialization). `ThinBox` (3 tests) is a separate, unrequested type. |
| `Rc` / `Weak` | `alloctests/tests/rc.rs` | 65 | All 65 functions present: 48 enabled, 17 disabled for stable/fallible limits. |
| `Arc` / `Weak` | `alloctests/tests/arc.rs`, `alloctests/tests/sync.rs` | 18 + 43 = 61 | All 61 functions present: 52 enabled, 9 not enabled (8 disabled + one Miri-only). |
| `String` | `alloctests/tests/string.rs`, String-relevant cases from `alloctests/tests/str.rs` | 60 + 7 | 59/60 String tests plus 7 String-relevant `str` tests; 99 tests total including 18 allocation-failure tests. `test_vectors` is excluded because it tests `format!` on std `Vec`. |
| `BTreeSet` | `btree/set/tests.rs`, `alloctests/tests/btree_set_hash.rs`, `eq_diff_len`, `autotraits` | 33 + 2 + 1 + 1 | All 33 upstream set tests enabled; 12 additional + 13 allocation-failure tests. No exclusions; range panic tests assert the shared `RangeError`, and `get_or_insert_with` reports `GetOrInsertError` instead of panicking. |
| `LinkedList` | `alloc/src/collections/linked_list/tests.rs`, `alloctests/tests/linked_list.rs`, `autotraits`, `eq_diff_len` | 41 + 1 + cross-cutting | 45 adapted std/regression tests + 12 additional + 15 allocation-failure tests. Only the `ExtractIf` autotrait assertion is excluded (std disables it too). |
| `CString` / `CStr` | `alloctests/tests/c_str.rs`, `c_str2.rs`, `c_str_alloc_error.rs` | 22 | All 22 enabled, including an adapted `into_rc`; 58 tests total including allocation-failure tests. |
| `PathBuf` / `Path` / `OsString` | `std/src/path/tests.rs`, `std/src/ffi/os_str/tests.rs` (Unix-relevant tests) | 39 + 30 | 29 path + 24 OS-string upstream tests adapted, plus additional and allocation-failure coverage (42 + 31 total). `to_string_lossy`/`into_string` are now ported. Windows/Cygwin/WTF-8-specific tests are excluded and documented. |
| `Cow` | `alloc/src/borrow.rs`, `alloctests/tests/borrow.rs`, `cow_str.rs`, Cow cases in `str.rs`/`vec.rs` | 6 + 5 + 3 | 14 upstream tests adapted; 42 tests total including 9 allocation-failure tests. |
| `BinaryHeap` | `alloc/src/collections/binary_heap/mod.rs`, `alloctests/tests/collections/binary_heap.rs`, `autotraits` | 34 + 1 | 33/34 std tests enabled; 35 total including autotraits, plus 14 allocation-failure tests. Only nightly in-place specialization excluded. |

## Cross-cutting tests

| Source | Tests | Status |
|---|---|---|
| `alloctests/tests/collections/eq_diff_len.rs` | 7 | Relevant cases ported: `vec_evil_eq`, `hashmap_evil_eq`, `hashset_evil_eq`, `btreemap_evil_eq`, `btreeset_evil_eq`, `linkedlist_evil_eq`. |
| `alloctests/tests/autotraits.rs` | 5 | All five cases ported: `BTreeMap`, `BTreeSet`, `LinkedList`, `VecDeque`, and `BinaryHeap`. |
| `alloctests/tests/const_fns.rs` | 1 | Adapted for `Vec::new_in` and `BTreeMap::new_in` in const context. |
| Panic-free audit (`Box`, `Rc`/`Weak`, `Arc`/`Weak`) | — | All public safe operations in these modules avoid `panic!`/indexing/`assert!`/`unwrap`/`expect`. `arc::Weak::as_ptr` returns `Option<*const T>` (`None` for an empty weak pointer); `rc::Weak::as_ptr` returns the documented dangling sentinel. Allocation failures are `Result`s. Reference-count overflow aborts via `libc::abort()` rather than panic, matching `std`. The remaining `#[should_panic]` tests assert panics from *user* `Clone`/iterator code, not from the library API. |

Not ported yet: `ThinBox` (unstable).

## Totals

- Top-level crate (`cargo test`): **1248 tests**, all passing.
- Vendored hashbrown (`cargo test --manifest-path vendor/hashbrown/Cargo.toml`):
  **113 tests + 275 doc-tests**, all passing.
- Combined: **1354 test functions + 275 hashbrown doc-tests**.

The Miri-only Arc test `arc_drop_dereferenceable_race` is present under
`#[cfg(miri)]` and passes under `cargo +nightly miri test --test weak
arc_drop_dereferenceable_race`.

Some tests are `#[cfg(any())]`-disabled or exclude nightly-only behavior; every
one is listed with its reason in the per-container `tests/*_EXCLUSIONS.md`
files.
