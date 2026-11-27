# Ported `HashMap` test status

`tests/hash_map.rs` is adapted from:

* `library/std/src/collections/hash/map/tests.rs` (all 53 tests in Rust 1.99.0),
* the `hashmap_evil_eq` case from
  `library/alloctests/tests/collections/eq_diff_len.rs`,
* the `HashMap` portion of
  `zst_collections_iter_nth_back_regression` from
  `library/alloctests/tests/vec.rs`,
* 10 additional allocation-failure tests specific to this fallible port.

**Enabled: 65. Disabled: 0.**

Two standard attributes are preserved unchanged because they are
environment-dependent, not because a test was dropped: `test_try_reserve` is
`#[cfg_attr(miri, ignore)]` / `#[cfg_attr(target_os = "android", ignore)]`,
and the three `extract_if` panic tests are ignored when the panic strategy is
`abort`. These match the standard library test suite exactly.

## API adaptations (all tests still run)

| Test(s) | Adaptation |
|---|---|
| every test | Constructors take an explicit `Alloc`: `HashMap::new_in(Alloc::SYSTEM)`, `with_capacity_in`, `with_hasher_in`, `with_capacity_and_hasher_in`. |
| every test that inserts | `insert` returns `Result<Option<V>, ReserveError>` and is unwrapped. |
| `test_zero_capacities` | `Default` is deliberately not implemented (constructors must take an allocator). `HM::default()` became `with_hasher_in(RandomState::new(), Alloc::SYSTEM)`. `reserve(0)`/`shrink_to_fit()` are unwrapped. |
| `test_clone`, `test_into_iter_drops` | `Clone` is not implemented; use `clone_in(Alloc::SYSTEM)`. |
| `test_keys`, `test_values`, `test_values_mut`, `test_into_keys`, `test_into_values`, `test_from_iter`, `test_retain`, `test_extract_if::*`, `hashmap_evil_eq`, `zst_into_values_nth_regression` | `FromIterator`/`collect` is not implemented; use `HashMap::from_iter_in(iter, Alloc::SYSTEM)`. |
| `test_entry`, `test_entry_take_doesnt_corrupt`, `test_empty_entry`, `test_occupied_entry_key`, `test_vacant_entry_key` | `entry` is fallible because hashbrown's hasher-generic-free entry types reserve eagerly (this is how `std` implements the stable entry API). Entry results are unwrapped; methods on the entry are infallible. |
| `test_reserve_shrink_to_fit`, `test_capacity_not_less_than_len`, `test_zero_capacities` | `reserve`, `shrink_to_fit`, and `shrink_to` return `Result` and are unwrapped. |
| `test_try_reserve` | Calls the fallible `reserve` directly and matches `ReserveError::{CapacityOverflow, AllocationFailed}` instead of `TryReserveErrorKind`. |
| `test_entry_take_doesnt_corrupt` | Uses a small deterministic LCG instead of the `rand`/`test_rng` test helpers (keeps the port dependency-free; the test only needs a pseudo-random key sequence). |
| `test_extend_ref` | `Extend` is not implemented; calls the fallible inherent `extend` with `b.iter().map(|(&k, &v)| (k, v))`. |
| `from_array` | `From<[(K, V); N]>` is not implemented; uses `from_iter_in`. |
| `const_with_hasher` | Still constructs maps in `const` context via `with_hasher_in(..., Alloc::SYSTEM)` (the constructor is `const`). The final `Default::default()` case became an equivalent `with_hasher_in(BuildHasherDefault::new(), Alloc::SYSTEM)` because `Default` is not implemented. |
| `_assert_hashmap_is_unwind_safe` | Unchanged; confirms the wrapper is still `UnwindSafe`. |

## Deliberate API deviations

* `HashMap::entry` returns `Result<Entry, ReserveError>`. The standard
  signature is infallible because `std` aborts the process on allocation
  failure while creating a vacant entry. To report the failure, the entry must
  be created fallibly. Once created, `or_insert`, `or_insert_with`,
  `or_insert_with_key`, `or_default`, `insert_entry`, and all
  `OccupiedEntry`/`VacantEntry` methods are infallible.
* `try_reserve` is not implemented: `reserve` is already the fallible operation.
* The default hasher is hashbrown's foldhash-based `DefaultHashBuilder`
  (exposed as `RandomState`), not the standard library's SipHash-1-3
  `RandomState`, because the crate is `no_std`. The public `DefaultHasher` is
  a deterministic FNV-1a hasher provided for `BuildHasherDefault` users.
* `Clone`, `Default`, `From`, `FromIterator`, and `Extend` are not implemented
  as traits, matching the existing `Vec` port. Fallible inherent replacements
  are `clone_in`, `clone_from_in`, `from_iter_in`, and `extend`.
* Iterator types are re-exported aliases of the vendored hashbrown iterator
  types with the allocator parameter fixed to `Alloc`.
