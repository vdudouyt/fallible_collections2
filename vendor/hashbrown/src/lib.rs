//! Standalone wrapper around the copy of hashbrown embedded in the main crate.
//!
//! `fallible-collections2` includes this source directly (`src/hashbrown`) so
//! it can be published without depending on a registry version. This package
//! exists only to keep hashbrown's own test suite runnable:
//!
//! ```text
//! cargo test --manifest-path vendor/hashbrown/Cargo.toml
//! ```

#![cfg_attr(not(doc), no_std)]
#![cfg_attr(
    feature = "nightly",
    feature(
        core_intrinsics,
        dropck_eyepatch,
        min_specialization,
        trivial_clone,
        extend_one,
        allocator_api,
        strict_provenance_lints
    )
)]
#![cfg_attr(feature = "nightly", warn(fuzzy_provenance_casts))]
#![cfg_attr(feature = "rustc-dep-of-std", feature(rustc_attrs))]
#![cfg_attr(feature = "nightly", expect(internal_features))]
#![cfg_attr(
    all(feature = "nightly", target_arch = "loongarch64"),
    feature(stdarch_loongarch)
)]
#![cfg_attr(
    all(feature = "nightly", feature = "default-hasher"),
    feature(hasher_prefixfree_extras)
)]

#[cfg(test)]
#[macro_use]
extern crate std;

#[path = "../../../src/hashbrown/mod.rs"]
mod hashbrown;

pub use hashbrown::*;
