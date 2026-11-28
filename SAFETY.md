# Safety verification

This crate is mostly a port of `std` code with a custom, size-only allocator.
The unsafe-heavy paths are exercised by the normal suite, Miri, sanitizers,
Loom, fuzzing, and a 32-bit target.

## Local verification matrix

| Configuration | Command | Result |
|---|---|---|
| Stable debug | `cargo test` | 788 passed |
| Stable release | `cargo test --release` | all passed |
| Vendored hashbrown | `cargo test --manifest-path vendor/hashbrown/Cargo.toml` | 113 tests + 275 doc-tests passed |
| Miri, Stacked Borrows | `cargo +nightly miri test` | full suite passed, including `arc_drop_dereferenceable_race` |
| Miri, Tree Borrows | `MIRIFLAGS="-Zmiri-tree-borrows" cargo +nightly miri test --test fallible --test weak --test arc --test rc --test boxed --test btree_map --test vec_deque --test vec` | passed |
| Miri, strict provenance | `MIRIFLAGS="-Zmiri-strict-provenance" cargo +nightly miri test --test fallible --test weak --test arc --test rc --test boxed --test btree_map` | passed |
| Miri, vendored hashbrown | `cargo +nightly miri test --manifest-path vendor/hashbrown/Cargo.toml --lib` | 103 passed, 2 ignored |
| AddressSanitizer | `ASAN_OPTIONS=allocator_may_return_null=1 RUSTFLAGS="-Zsanitizer=address" cargo +nightly test --tests` | all tests passed |
| ThreadSanitizer | `RUSTFLAGS="-Zsanitizer=thread" cargo +nightly test -Zbuild-std --test weak --test arc` | 53 passed |
| Loom | `cargo test --features loom --test loom_arc` | 3 models passed |
| Fuzzing | `cd fuzz && cargo +nightly fuzz run collections -- -max_total_time=30` | 298,648 runs, no crash |
| 32-bit (i686 musl) | `cargo test --target i686-unknown-linux-musl` | all tests passed |

## CI workflows

- `.github/workflows/tests.yml` — debug, release, Loom, vendored hashbrown.
- `.github/workflows/miri.yml` — full Stacked Borrows Miri, Tree Borrows,
  strict provenance, vendored hashbrown under Miri, and the Miri-only Arc test.
- `.github/workflows/sanitizers.yml` — ASan (all tests) and TSan (Arc/Weak).
- `.github/workflows/cross.yml` — i686 musl tests.
- `.github/workflows/fuzz.yml` — short fuzz run of the collection model.

## Known limitations

- Miri, ASan, TSan, Loom, and fuzzing are evidence, not a proof of soundness.
- The custom allocator callbacks are trusted. A `malloc`/`realloc`/`free`
  implementation that does not honor the documented contract can still cause
  undefined behavior.
- Rust has no supported `-Zsanitizer=undefined`; UBSan is not available. ASan,
  TSan, Miri, and overflow/debug assertions are used instead.
- Miri skips `#[cfg_attr(miri, ignore)]` OOM-signalling tests and runs only the
  tested code paths.
- The vendored hashbrown integration tests (as opposed to its unit tests) are
  not all run under Miri.
- The `panic-free` API rule is not yet implemented; the crate still has the
  documented indexing/bounds/refcount panics.
