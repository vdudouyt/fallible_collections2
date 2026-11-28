In this crate, we're porting the standard structures from Rust's standard library and rewiring them to match the following conditions:

* All operations that may trigger allocations/reallocations should be fallible without any extensions. For example, we have vec.push(elt)? but no vec.push(elt) like standard library
* Fallible operations has the same names as their infallible counterparts in the standard library with no "try_" prefix
* There's no ::new() constructors supported, only ::new_in(allocator)
* For allocators, we use a custom allocators API that you can see in alloc_mockup.rs. The main difference from allocator_api is that it doesn't requires providing size for deallocation.
* For each ported struct, take code from 1.99.0 standard library source code
* For each ported struct, also take all comprehensive tests from original 1.99.0 standard library source code and make sure all of them are passing for us
* no_std
* panic-free
* All ported structs/functions should have a comprehensive testing suite to prove complete production safeness against memory sound issues/UBs (Miri and others)
