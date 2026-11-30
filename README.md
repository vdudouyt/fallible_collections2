# Fallible Collections-2
A fallible no-panic variant of standard Rust structs (forked from Rust 1.99.0 core library)

## Key concepts
* Forked from Rust Core Library rather than reimplemented from scratch
* Strictly panic-free
* Allocation error (e.g. due to OOM) is just a return value
* Each struct supports custom allocators (malloc/free-shaped) with ``new_in()``.

I hope some day this (or any other acceptable solution) will become a part of Rust Core Library. Until that moment, this crate has a reason to exist. 

## Differences with [fallible_collections](https://github.com/vcombey/fallible_collections)
* More complete implementation (includes ``Arc``s and others)
* Heavily tested with Miri
* Supports ``new_in()`` API

## Usage
### Rule 1
Structs that do not trigger any allocations during construction have infallible constructors:
* ``Vec::new_in()``
* ``VecDeque::new_in()``
* ``BinaryHeap::new_in()``
* ``LinkedList::new_in()``
* ``String::new_in()``
* ``OsString::new_in()``
* ``PathBuf::new_in()``
* ``HashMap::new_in()``
* ``HashSet::new_in()``
* ``BTreeMap::new_in()``
* ``BTreeSet::new_in()``

Example:
```rust
let vec = Vec::new_in(allocator);
```

### Rule 2
Structs that trigger allocations during construction have fallible constructors:
* ``Vec::with_capacity_in()``
* ``VecDeque::with_capacity_in()``
* ``BinaryHeap::with_capacity_in()``
* ``String::with_capacity_in()``
* ``OsString::with_capacity_in()``
* ``PathBuf::with_capacity_in()``
* ``HashMap::with_capacity_in()``
* ``HashSet::with_capacity_in()``
* ``HashMap::with_capacity_and_hasher_in()``
* ``HashSet::with_capacity_and_hasher_in()``
* ``Box::new_in()``
* ``Rc::new_in()``
* ``Arc::new_in()``
* ``Arc::new_cyclic_in()``
* ``Rc::new_cyclic_in()``
* ``Arc::new_uninit_in()``
* ``Rc::new_uninit_in()``
* ``Arc::new_zeroed_in()``
* ``Rc::new_zeroed_in()``
* ``CString::new_in()``
* ``CString::with_capacity_in()``

Example:
```rust
let vec = Box::new_in(x, allocator)?;
```

Constructors defaulting to global allocator (e.g. ``Vec::new()`` / ``Box::new()?``) are not supported at all - although I may reconsider that in further releases.

### Rule 3
Any operations that may trigger allocations or be failed due to any other reason have fallible APIs.

Example:
```rust
vec.push(x)?;
```
I have deliberately chosen not to follow the core library's ``try_`` naming convention for depicting fallible operations as infallible operations, with an exception to the one that truly can't fail, are not supported (and never will be supported) by this crate in any way.

As you're probably already familiar with the core library, there's probably nothing more to know about. If you still have any questions, please don't hesistate to contact me.
