# Vendored hashbrown tests

Rust 1.99.0 vendors `hashbrown` 0.17.1 under
`library/vendor/hashbrown-0.17.1`. The `HashMap` port uses that exact source
with fallible growth patches, so its own test suite is part of the ported
coverage.

The vendored tests are included under `vendor/hashbrown/tests/` and run with:

```sh
cargo test --manifest-path vendor/hashbrown/Cargo.toml
```

Observed result on this port:

- 105 unit tests (`src/lib.rs`)
- 2 `equivalent_trait`, 4 `hasher`, 1 `hasher_unwind`, 1 `set`
- 275 doc-tests

All pass. The `rayon` and `serde` integration tests compile to zero tests under
the default feature set, matching hashbrown's own configuration.
