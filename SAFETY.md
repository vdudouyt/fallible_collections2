# Safety verification

This crate is mostly a port of `std` code with a custom, size-only allocator.
The unsafe-heavy paths are exercised by the normal suite, Miri, sanitizers,
Loom, fuzzing, and a 32-bit target.

## Local verification matrix

| Configuration | Command | Result |
|---|---|---|
| Stable debug | `cargo test` | 1240 passed |
| Stable release | `cargo test --release` | all passed |
| Vendored hashbrown | `cargo test --manifest-path vendor/hashbrown/Cargo.toml` | 113 tests + 275 doc-tests passed |
| Miri, Stacked Borrows | `cargo +nightly miri test` | full suite passed, including `arc_drop_dereferenceable_race` |
| Miri, VecDeque | `cargo +nightly miri test --test vec_deque --test vec_deque_fallible --lib` | passed |
| Miri, strict provenance | `MIRIFLAGS="-Zmiri-strict-provenance" cargo +nightly miri test --test fallible --test weak --test arc --test rc --test boxed --test btree_map --test string --test btree_set --test linked_list --test c_string --test path --test os_string --test cow --test binary_heap` | passed |
| Miri, vendored hashbrown | `cargo +nightly miri test --manifest-path vendor/hashbrown/Cargo.toml --lib` and the Miri-compatible integration tests (`equivalent_trait`, `hasher_unwind`, `serde`) | 103 unit + 7 integration tests passed, 2 ignored |
| AddressSanitizer | `ASAN_OPTIONS=allocator_may_return_null=1 RUSTFLAGS="-Zsanitizer=address" cargo +nightly test --tests` | all tests passed |
| ThreadSanitizer | `RUSTFLAGS="-Zsanitizer=thread" cargo +nightly test -Zbuild-std --test weak --test arc` | 53 passed |
| Loom | `cargo test --features loom --test loom_arc` | 3 models passed |
| Fuzzing | `cd fuzz && cargo +nightly fuzz run collections -- -max_total_time=30` | 298,648 runs, no crash |
| 32-bit (i686 musl) | `cargo test --target i686-unknown-linux-musl` | all tests passed |

## CI workflows

- `.github/workflows/tests.yml` — debug, release, Loom, vendored hashbrown.
- `.github/workflows/miri.yml` — full Stacked Borrows Miri, strict provenance,
  vendored hashbrown under Miri, and the Miri-only Arc test.
- `.github/workflows/sanitizers.yml` — ASan (all tests) and TSan (Arc/Weak).
- `.github/workflows/cross.yml` — i686 musl tests.
- `.github/workflows/fuzz.yml` — short fuzz run of the collection model.

## Known limitations

- Miri, ASan, TSan, Loom, and fuzzing are evidence, not a proof of soundness.
- User-supplied `malloc`/`realloc`/`free` callbacks are part of the caller's
  unsafe contract. Correctness of third-party allocator implementations is out
  of scope for this crate.
- Rust has no supported `-Zsanitizer=undefined`; UBSan is not available. ASan,
  TSan, Miri, and overflow/debug assertions are used instead.
- Tree Borrows is not run in CI: both the full suite and even the subset take
  too long. Miri coverage uses Stacked Borrows (full suite) and strict
  provenance on the allocation-heavy suites.
- Miri skips `#[cfg_attr(miri, ignore)]` OOM-signalling tests and runs only the
  tested code paths.
- Vendored hashbrown `rayon` integration tests are not Miri-compatible: the
  rayon/crossbeam-epoch global worker pool leaves threads running when the
  Miri process ends. They run under ASan and the normal suite. Upstream already
  marks `set.rs` and `hasher.rs` as `cfg(not(miri))`.

## Panic freedom

`VecDeque` has no panic path reachable from safe code:

- Out-of-bounds indices are reported through `IndexError` or `Option`; range
  failures through `RangeError`; combined index/range + allocation failures
  through `VecDequeError`.
- `Index`/`IndexMut` are not implemented, so there is no implicit panicking
  indexing.
- `slice_range` is replaced by a checked helper. Range endpoints that overflow
  `usize` are reported as `RangeError::Overflow`.

The remaining `debug_assert!` calls check internal `VecDeque` invariants (valid
head/length, non-overlapping copy ranges, rotation amounts at most half the
length) and preconditions of `unsafe` helpers. They are not reachable from safe
APIs: they fire only if an internal invariant is broken. The `unsafe`
constructors (`from_raw_parts_in`, `from_contiguous_raw_parts_in`) and the
`unsafe` helpers likewise require their documented preconditions, which are the
caller's responsibility.
