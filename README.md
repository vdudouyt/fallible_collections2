# Fallible Collections-2
A fallible no-panic variant of standard Rust structs (forked from Rust 1.99.0 core library)

## Key concepts
* Forked from Rust Core Library rather than being reimplemented from scratch
* Strictly panic-free
* Allocation error (e.g. due to OOM) is just a return value
* Each struct supports custom allocators (malloc/free-shaped) with ``new_in()``.

I hope some day this (or any other acceptable solution) will become a part of Rust Core Library. Until that moment, this crate has a reason to exist. 

## Key differences with [fallible_collections](https://github.com/vcombey/fallible_collections)
* More complete implementation (includes ``Arc``s and others)
* Heavily tested with Miri
* Supports ``new_in()`` API
