# Test-porting audit (Rust 1.99.0)

This records which 1.99.0 test sources were ported, so the test count can be
checked against the upstream tree.

## Per-container suites

| Type | Upstream test source(s) | Functions / generated tests | Status |
|---|---|---|---|
| `Vec` | `alloctests/tests/vec.rs`, `alloc/src/raw_vec/tests.rs` | 154 + 6 | All 154 `Vec` tests and all 6 `raw_vec` tests present by name; 137 `Vec` tests enabled, 17 disabled (documented in `tests/EXCLUSIONS.md`). The two upstream ZST reserve-panic tests keep their names but assert `Err(CapacityOverflow)`. |
| `VecDeque` | `alloc/src/collections/vec_deque/tests.rs`, `alloctests/tests/vec_deque.rs` | 49 + 115 | All 164 present and enabled. The 7 `#[bench]` functions are not tests. |
| `VecDeque` alloc-error | `alloctests/tests/vec_deque_alloc_error.rs` | 1 | Adapted to the fallible API as `shrink_failure_is_returned_not_unwound` (the upstream test expects `handle_alloc_error` to unwind; ours returns `Err`). |
| `HashMap` | `std/src/collections/hash/map/tests.rs` | 52 | All ported; plus 10 fallible, 1 `eq_diff_len`, 1 Vec regression test. |
| `HashMap` (vendored hashbrown) | `vendor/hashbrown-0.17.1` (`src/map.rs`, `src/raw.rs`, `src/raw_entry.rs`, `src/table.rs`, `tests/*.rs`) | 105 unit + 8 integration + 275 doc-tests | Vendored tests included under `vendor/hashbrown/tests`; all pass. Run with `cargo test --manifest-path vendor/hashbrown/Cargo.toml`. |
| `HashSet` | `std/src/collections/hash/set/tests.rs` | 25 | All ported; plus selected hashbrown set/stress tests and 12 fallible tests. |
| `BTreeMap` | `alloc/src/collections/btree/map/tests.rs` | 117 attributes → 136 tests | All 136 generated tests present. |
| `BTreeMap` internals | `btree/node/tests.rs`, `btree/borrow/tests.rs` | 3 + 1 | Ported as unit tests (`src/btree/node/tests.rs`, `src/btree/borrow/tests.rs`). |
| `Box` | `alloctests/tests/boxed.rs`, `misc_tests.rs`, `slice.rs` (Box cases), `test_boxed_hasher` | 22 | 21 enabled, 1 disabled (`InPlaceIterable` specialization). `ThinBox` (3 tests) is a separate, unrequested type. |
| `Rc` / `Weak` | `alloctests/tests/rc.rs` | 65 | All 65 functions present: 48 enabled, 17 disabled for stable/fallible limits. |
| `Arc` / `Weak` | `alloctests/tests/arc.rs`, `alloctests/tests/sync.rs` | 18 + 43 = 61 | All 61 functions present: 52 enabled, 9 not enabled (8 disabled + one Miri-only). |

## Cross-cutting tests

| Source | Tests | Status |
|---|---|---|
| `alloctests/tests/collections/eq_diff_len.rs` | 7 | Relevant cases ported: `vec_evil_eq`, `hashmap_evil_eq`, `hashset_evil_eq`, `btreemap_evil_eq`. The others are for unrequested `BTreeSet`/`LinkedList` or the shared helper. |
| `alloctests/tests/autotraits.rs` | 5 | Relevant cases ported: `test_btree_map`, `test_vec_deque`. The others are for unrequested `BTreeSet`/`BinaryHeap`/`LinkedList`. |
| `alloctests/tests/const_fns.rs` | 1 | Adapted for `Vec::new_in` and `BTreeMap::new_in` in const context. |

Not ported because the type was not requested: `BTreeSet` (33 + 2 tests),
`ThinBox` (3), `LinkedList`, `BinaryHeap`, `String`, `Cow`.

## Totals

- Top-level crate (`cargo test`): **786 tests**, all passing.
- Vendored hashbrown (`cargo test --manifest-path vendor/hashbrown/Cargo.toml`):
  **113 tests + 275 doc-tests**, all passing.
- Combined: **899 test functions + 275 hashbrown doc-tests**.

The Miri-only Arc test `arc_drop_dereferenceable_race` is present under
`#[cfg(miri)]` and passes under `cargo +nightly miri test --test weak
arc_drop_dereferenceable_race`.

Some tests are `#[cfg(any())]`-disabled or exclude nightly-only behavior; every
one is listed with its reason in the per-container `tests/*_EXCLUSIONS.md`
files.
