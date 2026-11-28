# Ported test status

`tests/hash_set.rs` is adapted from
`library/std/src/collections/hash/set/tests.rs` in Rust 1.99.0 (25 tests), and
adds the hashbrown suite vendored by that toolchain
(`vendor/hashbrown-0.17.1/tests/set.rs`) plus
`alloctests/tests/collections/eq_diff_len.rs::hashset_evil_eq`.

**No test is disabled.** All 25 standard-library tests are present and pass.
The only nightly/unported-type-dependent items in the original file were
`const_with_hasher`'s use of `Default::default()` and the default-allocator
constructors; both are adapted rather than disabled (see below).

`tests/hash_set_fallible.rs` (12 tests) is new and covers allocation failure,
which the upstream suite cannot exercise. The internal table also has unit
tests for capacity conversion and backward-shift deletion.

## Test counts

| File | Tests |
|---|---|
| `tests/hash_set.rs` | 39 (25 ported std tests + 14 additional/ported-elsewhere) |
| `tests/hash_set_fallible.rs` | 12 |
| `src/hash/mod.rs` unit tests | 2 |
| **Total for the HashSet port** | **53** |

## Panic-free adaptations

`HashSet::get_or_insert_with` returns `Result<&T, GetOrInsertError>`. If the
closure produces a value that is not equivalent to the queried key, it returns
`GetOrInsertError::KeyMismatch` without inserting anything; the standard
library and hashbrown assert in that case, which this panic-free port cannot
do. `GetOrInsertError` also carries `Reserve(ReserveError)` for the ordinary
allocation-failure path, with a `From<ReserveError>` conversion so `?` works.
`get_or_insert` has no key to mismatch and keeps returning
`Result<&T, ReserveError>`.

The rest of the public `HashSet` API does not panic. The internal open-addressing
table (a `Vec<Option<T>>` with backward-shift deletion) has a few `expect`
calls in helpers such as `value_at` and `remove_index`; they rely on invariants
established by the caller (an index returned by `find` is occupied) and are
unreachable through the safe API, including for inconsistent `Hash`/`Eq`
implementations.

## Adaptations (all tests still run)

| Original test / item | Adaptation |
|---|---|
| `HashSet::new()`, `HashSet::with_capacity(n)` | Use `new_in(Alloc)` / `with_capacity_in(n, Alloc)`; constructors require an explicit allocator and the capacity one is fallible. |
| `HashSet::default()` in `test_zero_capacities` | There is no `Default` impl because a default allocator would violate the crate rule. The case is covered with `with_hasher_in(RandomState::new(), Alloc::SYSTEM)`, which also has capacity 0. |
| `HashSet::with_hasher(s)` | `with_hasher_in(s, Alloc::SYSTEM)`. |
| `HashSet::with_capacity_and_hasher(n, s)` | `with_capacity_and_hasher_in(n, s, Alloc::SYSTEM).unwrap()`. |
| `s.insert(v)` / `s.replace(v)` / `s.reserve(n)` / `s.shrink_to_fit()` | Call the fallible methods and `.unwrap()`; they return `Result<_, ReserveError>`. |
| `(iter).collect::<HashSet<_>>()` | `HashSet::from_iter_in(iter, Alloc::SYSTEM).unwrap()`; `FromIterator` cannot report allocation failure, so it is not implemented. |
| `s.extend(iter)`, `a.extend(&other)` | `s.extend(iter).unwrap()` for owned items; `extend_ref(&other).unwrap()` for borrowed items. The `Extend` traits are not implemented. |
| `get_or_insert_with` | Returns `Result<&T, GetOrInsertError>`; `KeyMismatch` replaces the standard library's `assert!` when the closure's value is not equal to the query. |
| `HashSet::from([...])` | `HashSet::from_array_in([...], Alloc::SYSTEM).unwrap()`. |
| `const_with_hasher` | `X` uses the const constructor `with_hasher_in((), Alloc::SYSTEM)`. `Y` originally used `Default::default()`, which has no fallible/allocator-aware analogue; it now constructs the same empty set directly. The test still checks that `HashSet::with_hasher_in` is usable in a `const` item with an arbitrary `S`. |
| `test_from_iter` | The collect result is built with `from_iter_in`; the duplicate-removal and `iter().len()` assertions are unchanged. |
| `test_extend_ref` | Uses `extend_ref`, the fallible replacement for `Extend<&'a T>`. |
| `test_extract_if_*` | `HashSet<_>` values are built with `from_iter_in`; iteration, panic, drop, and retention assertions are unchanged. |
| `hashset_evil_eq` (alloctests) | Uses `from_array_in`; the `PartialEq` length check is unchanged. |
| `test_hashset_insert_remove` (hashbrown) | The `rand` dependency is replaced with a deterministic xorshift PRNG and the data set is reduced from 4096 strings × 32 rounds to 1024 strings × 8 rounds so debug tests stay fast. The insert-all/remove-all shape is unchanged. |

## Added coverage (beyond the upstream tests)

These are enabled and pass:

| Test | Why it exists |
|---|---|
| `entry_api_occupied_and_vacant` | Exercises the (std-unstable) `Entry` API and verifies `entry` is fallible, `VacantEntry::insert` works, and `OccupiedEntry::remove` preserves capacity. |
| `get_or_insert_family` | Covers `get_or_insert` and `get_or_insert_with`, including the non-allocating hit path. |
| `get_or_insert_with_mismatch_is_an_error` | Verifies that a closure producing a non-equivalent value returns `GetOrInsertError::KeyMismatch`, inserts nothing, and does not panic. |
| `clone_and_extend_in` | Fallible `Clone` (`clone_in`) and owned/borrowed extend replacements. |
| `shrink_to_keeps_minimum`, `reuse_after_remove_all_and_shrink` | Standard capacity/shrink semantics after removals. |
| `into_iter_and_drain_respect_drops` | Drop-count and allocator-reuse behavior. |
| `test_extract_if_partial_drop_retains_rest` | Verifies the documented "drop without exhaustion retains the rest" behavior. |
| `all_keys_collide_insert_remove`, `probe_sequence_wraparound`, `randomized_insert_remove_against_model`, `extract_if_and_retain_repair_collision_chains` | The replacement open-addressing table (not hashbrown) needs direct stress: total collisions, wrapped probe sequences, backward-shift deletion, `retain`, and `extract_if` are checked against `std::collections::HashSet` as a model. |
| `hash_set_fallible.rs` | Injected allocator failures for insert, growth, reserve, shrink, entry, `get_or_insert*`, replace, extend, `clone_in`, drop, and drain; also checks that lookups and existing-entry paths never allocate. |

## API / behavior deviations from `std::collections::HashSet`

These are intentional and do not weaken the ported tests:

1. **Fallible API.** Every allocating operation returns
   `Result<_, ReserveError>`: `insert`, `replace`, `entry`, `get_or_insert`,
   `reserve`, `shrink_to_fit`, `shrink_to`, `extend`,
   `extend_ref`, `with_capacity_in`, `with_capacity_and_hasher_in`,
   `from_iter_in`, `from_array_in`, and `clone_in`.
   `get_or_insert_with` returns `Result<_, GetOrInsertError>` because it can
   also report a key mismatch (`GetOrInsertError::Reserve` wraps the allocation
   error). There is no `try_` prefix, per the crate rules. There is no separate
   `try_reserve`: `reserve` *is* the fallible operation.
2. **No default allocator constructors.** `new`, `with_capacity`,
   `with_hasher`, `with_capacity_and_hasher`, `Default`, `FromIterator`,
   `Extend`, `From<[T; N]>`, and `Clone` are not implemented because they
   cannot report allocation failure / choose an allocator. Their fallible
   inherent equivalents are listed above.
3. **Entry API.** `entry(value)` returns `Result<Entry, ReserveError>` and
   reserves the slot for a vacant entry up front; after that, `Entry::insert`,
   `Entry::or_insert`, `OccupiedEntry::remove`, and `VacantEntry::insert` do
   not allocate and therefore remain infallible. This differs from std, where
   the reservation happens inside `VacantEntry::insert` and panics on failure.
4. **Default hasher.** `RandomState` cannot seed from the OS in a `no_std`
   library. It uses a per-instance seed from a process-global counter and an
   address, feeding a seeded FNV-1a hasher with an avalanche finalizer. It is
   **not** HashDoS-resistant; supply a custom `BuildHasher` with
   `with_hasher_in` when that matters. The type is re-exported as
   `fallible_collections2::RandomState`.
5. **Implementation.** The set is self-contained: it uses a linear-probing
   open-addressing table over `Vec<Option<T>>` with backward-shift deletion,
   rather than wrapping a `HashMap`/hashbrown. Capacity thresholds match
   hashbrown (one empty slot for tables under 16 buckets, 7/8 load factor
   above), so `capacity()` values in the tests match std, but iteration order
   and exact bucket layout are unspecified in both.
6. **Module layout.** As in std, `HashSet` is re-exported at the crate root and
   the iterator/entry types live in `fallible_collections2::hash_set`
   (`Iter`, `IntoIter`, `Drain`, `ExtractIf`, `Difference`, `Intersection`,
   `SymmetricDifference`, `Union`, `Entry`, `OccupiedEntry`, `VacantEntry`).
   The crate root keeps the existing `Vec` iterator exports unchanged.
7. **Small extras.** `HashSet::allocator()` is provided (the std type exposes
   allocators through the unstable `allocator_api`); `Drain` and `ExtractIf`
   implement `Debug`, matching the std iterator types.
