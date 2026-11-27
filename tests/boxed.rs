//! Ported and adapted from rust-lang/rust 1.99.0.
//!
//! Sources:
//! * `library/alloctests/tests/boxed.rs`
//! * `library/alloctests/tests/misc_tests.rs` (test module for `boxed`)
//! * `library/alloctests/tests/lib.rs` (`test_boxed_hasher`)
//! * `library/alloctests/tests/slice.rs` (boxed-slice tests)
//!
//! Dual-licensed MIT OR Apache-2.0. See `tests/boxed_EXCLUSIONS.md` for the
//! tests that cannot be ported to the fallible, stable API.

// Most adaptations unwrap a `Result` because these tests use the system
// allocator and expect success. Allocation-failure behavior is tested
// separately below and in `tests/fallible.rs`.
#![allow(unused_must_use)]

use core::any::Any;
use core::cell::Cell;
use core::ffi::c_void;
use core::fmt;
use core::iter::{DoubleEndedIterator, ExactSizeIterator};
use core::ops::Deref;
use core::pin::Pin;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicUsize, Ordering};

use std::sync::Arc;

use fallible_collections2::{Alloc, Box, BoxedArrayIntoIter, ReserveError, Vec};

/// Test-only helper: box a value with the system allocator.
fn bx<T>(value: T) -> Box<T> {
    Box::new_in(value, Alloc::SYSTEM).unwrap()
}

/// Test-only `vec!`-like helper on the fallible API.
macro_rules! vec_in {
    () => { Vec::new_in(Alloc::SYSTEM) };
    ($elem:expr; $n:expr) => {
        Vec::from_elem_in($elem, $n, Alloc::SYSTEM).unwrap()
    };
    ($($x:expr),+ $(,)?) => {{
        let mut v = Vec::new_in(Alloc::SYSTEM);
        $( v.push($x).unwrap(); )+
        v
    }};
}

////////////////////////////////////////////////////////////////////////////
// alloctests/tests/boxed.rs
////////////////////////////////////////////////////////////////////////////

#[test]
fn uninitialized_zero_size_box() {
    let b = Box::<()>::new_uninit_in(Alloc::SYSTEM).unwrap();
    assert_eq!(
        &*b as *const _,
        NonNull::<core::mem::MaybeUninit<()>>::dangling().as_ptr(),
    );

    let s = Box::<[()]>::new_uninit_slice_in(4, Alloc::SYSTEM).unwrap();
    assert_eq!(
        s.as_ptr(),
        NonNull::<core::mem::MaybeUninit<()>>::dangling().as_ptr(),
    );

    let e = Box::<[String]>::new_uninit_slice_in(0, Alloc::SYSTEM).unwrap();
    assert_eq!(
        e.as_ptr(),
        NonNull::<core::mem::MaybeUninit<String>>::dangling().as_ptr(),
    );
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Dummy {
    _data: u8,
}

#[test]
fn box_clone_and_clone_from_equivalence() {
    for size in (0..8).map(|i| 2usize.pow(i)) {
        let control = Vec::from_elem_in(Dummy { _data: 42 }, size, Alloc::SYSTEM)
            .unwrap()
            .into_boxed_slice()
            .unwrap();
        let clone = control.clone_in(Alloc::SYSTEM).unwrap();
        let mut copy = Vec::from_elem_in(Dummy { _data: 84 }, size, Alloc::SYSTEM)
            .unwrap()
            .into_boxed_slice()
            .unwrap();
        copy.clone_from_in(&control, Alloc::SYSTEM).unwrap();
        assert_eq!(control, clone);
        assert_eq!(control, copy);
    }
}

/// This test might give a false positive in case the box reallocates,
/// but the allocator keeps the original pointer.
///
/// On the other hand, it won't give a false negative: If it fails, then the
/// memory was definitely not reused.
#[test]
fn box_clone_from_ptr_stability() {
    for size in (0..8).map(|i| 2usize.pow(i)) {
        let control = Vec::from_elem_in(Dummy { _data: 42 }, size, Alloc::SYSTEM)
            .unwrap()
            .into_boxed_slice()
            .unwrap();
        let mut copy = Vec::from_elem_in(Dummy { _data: 84 }, size, Alloc::SYSTEM)
            .unwrap()
            .into_boxed_slice()
            .unwrap();
        let copy_raw = copy.as_ptr();
        copy.clone_from_in(&control, Alloc::SYSTEM).unwrap();
        assert_eq!(copy.as_ptr(), copy_raw);
    }
}

#[test]
fn box_deref_lval() {
    let x = bx(Cell::new(5));
    x.set(1000);
    assert_eq!(x.get(), 1000);
}

// A minimal allocator that counts live allocations. Used by `panic_no_leak`.
static LIVE_ALLOCS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn counting_malloc(size: usize) -> *mut c_void {
    // SAFETY: `size` is forwarded from `Alloc::alloc`, whose contract requires
    // it to be non-zero.
    let ptr = unsafe { libc::malloc(size) };
    if !ptr.is_null() {
        LIVE_ALLOCS.fetch_add(1, Ordering::SeqCst);
    }
    ptr
}

unsafe extern "C" fn counting_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    // SAFETY: the caller guarantees `ptr` came from this allocator.
    unsafe { libc::realloc(ptr, size) }
}

unsafe extern "C" fn counting_free(ptr: *mut c_void) {
    if !ptr.is_null() {
        LIVE_ALLOCS.fetch_sub(1, Ordering::SeqCst);
    }
    // SAFETY: the caller guarantees `ptr` came from this allocator and is
    // freed exactly once.
    unsafe { libc::free(ptr) }
}

const COUNTING: Alloc = Alloc::new(counting_malloc, counting_realloc, counting_free);

/// Test that a panic from a destructor does not leak the allocation.
#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn panic_no_leak() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    struct PanicOnDrop {
        _data: u8,
    }
    impl Drop for PanicOnDrop {
        fn drop(&mut self) {
            panic!("PanicOnDrop");
        }
    }

    LIVE_ALLOCS.store(0, Ordering::SeqCst);
    let b = Box::new_in(PanicOnDrop { _data: 42 }, COUNTING).unwrap();
    assert_eq!(LIVE_ALLOCS.load(Ordering::SeqCst), 1);

    let panic_message = catch_unwind(AssertUnwindSafe(|| drop(b))).unwrap_err();
    assert_eq!(
        *panic_message.downcast_ref::<&'static str>().unwrap(),
        "PanicOnDrop"
    );
    assert_eq!(LIVE_ALLOCS.load(Ordering::SeqCst), 0);
}

mod pin_coerce_unsized {
    use core::pin::Pin;

    use fallible_collections2::{Alloc, Box};

    trait MyTrait {
        fn action(&self) -> &str;
    }
    impl MyTrait for String {
        fn action(&self) -> &str {
            self
        }
    }
    struct MyStruct;
    impl MyTrait for MyStruct {
        fn action(&self) -> &str {
            "MyStruct"
        }
    }

    // Std relies on `CoerceUnsized`; our stable-compatible replacement takes
    // the coercion as a closure.
    fn pin_box<T: MyTrait + 'static>(arg: Pin<Box<T>>) -> Pin<Box<dyn MyTrait>> {
        // SAFETY: the box is only converted, never moved out of its pin.
        let boxed = unsafe { Pin::into_inner_unchecked(arg) };
        // SAFETY: `p as *mut dyn MyTrait` is a valid unsizing coercion.
        let boxed = unsafe { Box::into_unsized(boxed, |p| p as *mut dyn MyTrait) };
        Box::into_pin(boxed)
    }

    #[test]
    fn pin_coerce_unsized_box() {
        let my_string = "my string";
        let a_string = Box::pin_in(String::from(my_string), Alloc::SYSTEM).unwrap();
        let pin_box_str = pin_box(a_string);
        // `From<Box<T>> for Pin<Box<T>>` is also available.
        let from_impl: Pin<Box<i32>> = Box::new_in(1, Alloc::SYSTEM).unwrap().into();
        assert_eq!(*from_impl, 1);
        assert_eq!(pin_box_str.as_ref().action(), my_string);
        let a_struct = Box::pin_in(MyStruct, Alloc::SYSTEM).unwrap();
        let pin_box_struct = pin_box(a_struct);
        assert_eq!(pin_box_struct.as_ref().action(), "MyStruct");
    }
}

////////////////////////////////////////////////////////////////////////////
// alloctests/tests/misc_tests.rs
////////////////////////////////////////////////////////////////////////////

#[test]
fn test_owned_clone() {
    let a = bx(5);
    let b: Box<i32> = a.clone_in(Alloc::SYSTEM).unwrap();
    assert!(a == b);
}

#[derive(Debug, PartialEq, Eq)]
struct Test;

#[test]
fn any_move() {
    let a: Box<dyn Any> = unsafe { Box::into_unsized(bx(8), |p| p as *mut dyn Any) };
    let b: Box<dyn Any> = unsafe { Box::into_unsized(bx(Test), |p| p as *mut dyn Any) };

    let a: Box<i32> = a.downcast::<i32>().unwrap();
    assert_eq!(*a, 8);

    let b: Box<Test> = b.downcast::<Test>().unwrap();
    assert_eq!(*b, Test);

    let a: Box<dyn Any> = unsafe { Box::into_unsized(bx(8), |p| p as *mut dyn Any) };
    let b: Box<dyn Any> = unsafe { Box::into_unsized(bx(Test), |p| p as *mut dyn Any) };

    assert!(a.downcast::<Box<i32>>().is_err());
    assert!(b.downcast::<Box<Test>>().is_err());
}

#[test]
fn test_show() {
    let a: Box<dyn Any> = unsafe { Box::into_unsized(bx(8), |p| p as *mut dyn Any) };
    let b: Box<dyn Any> = unsafe { Box::into_unsized(bx(Test), |p| p as *mut dyn Any) };
    let a_str = format!("{a:?}");
    let b_str = format!("{b:?}");
    assert_eq!(a_str, "Any { .. }");
    assert_eq!(b_str, "Any { .. }");

    static EIGHT: usize = 8;
    static TEST: Test = Test;
    let a = &EIGHT as &dyn Any;
    let b = &TEST as &dyn Any;
    let s = format!("{a:?}");
    assert_eq!(s, "Any { .. }");
    let s = format!("{b:?}");
    assert_eq!(s, "Any { .. }");
}

#[test]
fn deref() {
    fn homura<T: Deref<Target = i32>>(_: T) {}
    homura(bx(765));
}

#[test]
fn raw_sized() {
    let x = bx(17);
    let p = Box::into_raw(x);
    unsafe {
        assert_eq!(17, *p);
        *p = 19;
        let y = Box::from_raw_in(p, Alloc::SYSTEM);
        assert_eq!(19, *y);
    }
}

#[test]
fn raw_trait() {
    trait Foo {
        fn get(&self) -> u32;
        fn set(&mut self, value: u32);
    }

    struct Bar(u32);

    impl Foo for Bar {
        fn get(&self) -> u32 {
            self.0
        }

        fn set(&mut self, value: u32) {
            self.0 = value;
        }
    }

    let x: Box<dyn Foo> = unsafe { Box::into_unsized(bx(Bar(17)), |p| p as *mut dyn Foo) };
    let p = Box::into_raw(x);
    unsafe {
        assert_eq!(17, (*p).get());
        (*p).set(19);
        let y: Box<dyn Foo> = Box::from_raw_in(p, Alloc::SYSTEM);
        assert_eq!(19, y.get());
    }
}

#[test]
fn f64_slice() {
    let slice: &[f64] = &[-1.0, 0.0, 1.0, f64::INFINITY];
    let boxed: Box<[f64]> = Box::from_slice_in(slice, Alloc::SYSTEM).unwrap();
    assert_eq!(&*boxed, slice)
}

#[test]
fn i64_slice() {
    let slice: &[i64] = &[i64::MIN, -2, -1, 0, 1, 2, i64::MAX];
    let boxed: Box<[i64]> = Box::from_slice_in(slice, Alloc::SYSTEM).unwrap();
    assert_eq!(&*boxed, slice)
}

#[test]
fn str_slice() {
    let s = "Hello, world!";
    let boxed: Box<str> = Box::from_str_in(s, Alloc::SYSTEM).unwrap();
    assert_eq!(&*boxed, s)
}

#[test]
fn boxed_slice_from_iter() {
    let iter = 0..100;
    let boxed: Box<[u32]> = Box::<[u32]>::from_iter_in(iter, Alloc::SYSTEM).unwrap();
    assert_eq!(boxed.len(), 100);
    assert_eq!(boxed[7], 7);
}

#[test]
fn test_array_from_slice() {
    let v = vec_in![1, 2, 3];
    let r: Box<[u32]> = v.into_boxed_slice().unwrap();

    let a: Result<Box<[u32; 3]>, _> = r.clone_in(Alloc::SYSTEM).unwrap().try_into();
    assert!(a.is_ok());

    let a: Result<Box<[u32; 2]>, _> = r.clone_in(Alloc::SYSTEM).unwrap().try_into();
    assert!(a.is_err());
}

////////////////////////////////////////////////////////////////////////////
// alloctests/tests/lib.rs (Box<dyn Hasher>)
////////////////////////////////////////////////////////////////////////////

fn hash<T: std::hash::Hash>(t: &T) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::Hasher;
    let mut s = DefaultHasher::new();
    t.hash(&mut s);
    s.finish()
}

#[test]
fn test_boxed_hasher() {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::Hasher;

    let ordinary_hash = hash(&5u32);

    let mut hasher_1 = bx(DefaultHasher::new());
    use std::hash::Hash;
    5u32.hash(&mut hasher_1);
    assert_eq!(ordinary_hash, hasher_1.finish());

    let mut hasher_2: Box<dyn Hasher> =
        unsafe { Box::into_unsized(bx(DefaultHasher::new()), |p| p as *mut dyn Hasher) };
    5u32.hash(&mut hasher_2);
    assert_eq!(ordinary_hash, hasher_2.finish());
}

////////////////////////////////////////////////////////////////////////////
// alloctests/tests/slice.rs (boxed-slice tests)
////////////////////////////////////////////////////////////////////////////

#[test]
fn test_to_vec() {
    let xs: Box<[i32]> = Box::from_array_in([1, 2, 3], Alloc::SYSTEM).unwrap();
    let ys = xs.to_vec_in(Alloc::SYSTEM).unwrap();
    assert_eq!(ys, [1, 2, 3]);
}

#[test]
fn test_box_slice_clone() {
    let data = std::vec![std::vec![0, 1], std::vec![0], std::vec![1]];
    let boxed: Box<[std::vec::Vec<i32>]> = Box::from_slice_in(&data, Alloc::SYSTEM).unwrap();
    let data2 = boxed
        .clone_in(Alloc::SYSTEM)
        .unwrap()
        .to_vec_in(Alloc::SYSTEM)
        .unwrap();

    assert_eq!(&*data2, &data[..]);
}

#[test]
#[allow(unused_must_use)] // here, we care about the side effects of cloning
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn test_box_slice_clone_panics() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Canary {
        count: Arc<AtomicUsize>,
        panics: bool,
    }

    impl Drop for Canary {
        fn drop(&mut self) {
            self.count.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl Clone for Canary {
        fn clone(&self) -> Self {
            if self.panics {
                panic!()
            }

            Canary {
                count: self.count.clone(),
                panics: self.panics,
            }
        }
    }

    let drop_count = Arc::new(AtomicUsize::new(0));
    let canary = Canary {
        count: drop_count.clone(),
        panics: false,
    };
    let panic = Canary {
        count: drop_count.clone(),
        panics: true,
    };

    std::panic::catch_unwind(move || {
        // When xs is dropped, +5.
        let xs = vec_in![
            canary.clone(),
            canary.clone(),
            canary.clone(),
            panic,
            canary
        ]
        .into_boxed_slice()
        .unwrap();

        // When panic is cloned, +3.
        let _ = xs.clone_in(Alloc::SYSTEM);
    })
    .unwrap_err();

    // Total = 8
    assert_eq!(drop_count.load(Ordering::SeqCst), 8);
}

////////////////////////////////////////////////////////////////////////////
// Additional coverage for constructors, conversions, and drop behavior
////////////////////////////////////////////////////////////////////////////

#[test]
fn new_zeroed() {
    let zero = Box::<u32>::new_zeroed_in(Alloc::SYSTEM).unwrap();
    // SAFETY: zeroed memory is a valid `u32`.
    let zero = unsafe { zero.assume_init() };
    assert_eq!(*zero, 0);

    let values = Box::<[u32]>::new_zeroed_slice_in(3, Alloc::SYSTEM).unwrap();
    // SAFETY: zeroed memory is valid for all three elements.
    let values = unsafe { values.assume_init() };
    assert_eq!(*values, [0, 0, 0]);
}

#[test]
fn uninit_write() {
    let mut five = Box::<u32>::new_uninit_in(Alloc::SYSTEM).unwrap();
    five.write(5);
    // SAFETY: we just initialized it.
    let five = unsafe { five.assume_init() };
    assert_eq!(*five, 5);

    let big = Box::<[usize; 4]>::new_uninit_in(Alloc::SYSTEM).unwrap();
    let big = Box::write(big, [0, 1, 2, 3]);
    assert_eq!(&*big, &[0, 1, 2, 3]);
}

#[test]
fn take_and_reuse_allocation() {
    let c = bx(5);
    let ptr = Box::as_ptr(&c);
    let (value, uninit) = Box::take(c);
    assert_eq!(value, 5);
    let c = Box::write(uninit, 6);
    assert_eq!(*c, 6);
    assert_eq!(Box::as_ptr(&c), ptr);
}

#[test]
fn map_reuses_and_moves() {
    // Same size/alignment: reuse the allocation.
    let b = bx(7i32);
    let ptr = Box::as_ptr(&b) as usize;
    let mapped = Box::map(b, |i| i as u32 + 1).unwrap();
    assert_eq!(*mapped, 8);
    assert_eq!(Box::as_ptr(&mapped) as usize, ptr);

    // Different layout: allocate anew.
    let b = bx(7i32);
    let mapped = Box::map(b, |i| i as i64 + 1).unwrap();
    assert_eq!(*mapped, 8i64);
}

#[test]
fn into_inner_and_leak() {
    assert_eq!(Box::into_inner(bx(41)), 41);

    let leaked: &'static mut usize = Box::leak(bx(41usize));
    *leaked += 1;
    assert_eq!(*leaked, 42);

    // Reclaim the intentionally leaked allocation so sanitizer runs stay
    // leak-free. (Unlike std, this is sound here because we know the
    // allocation came from `Box` and `Alloc::SYSTEM`.)
    let ptr: *mut usize = leaked;
    unsafe { drop(Box::from_raw_in(ptr, Alloc::SYSTEM)) };
}

#[test]
fn raw_with_allocator_roundtrip() {
    let x = Box::new_in(String::from("Hello"), Alloc::SYSTEM).unwrap();
    let (ptr, alloc) = Box::into_raw_with_allocator(x);
    // SAFETY: `ptr` came from a box allocated with `alloc`.
    let x = unsafe { Box::from_raw_in(ptr, alloc) };
    assert_eq!(&*x, "Hello");

    let x = Box::new_in(17u8, Alloc::SYSTEM).unwrap();
    let (nn, alloc) = Box::into_non_null_with_allocator(x);
    // SAFETY: `nn` came from a box allocated with `alloc`.
    let x = unsafe { Box::from_non_null_in(nn, alloc) };
    assert_eq!(*x, 17);
}

#[test]
fn as_ptr_alias_rules() {
    unsafe {
        let mut b = bx(0i32);
        let ptr1 = Box::as_mut_ptr(&mut b);
        ptr1.write(1);
        let ptr2 = Box::as_mut_ptr(&mut b);
        ptr2.write(2);
        // Notably, the write to `ptr2` did *not* invalidate `ptr1`:
        ptr1.write(3);
        assert_eq!(*b, 3);

        let non_null = Box::as_non_null(&mut b);
        assert_eq!(non_null.as_ptr(), Box::as_mut_ptr(&mut b));
    }
}

#[test]
fn box_into_boxed_slice() {
    let b = Box::new_in(7u32, Alloc::SYSTEM).unwrap();
    let s: Box<[u32]> = Box::into_boxed_slice(b);
    assert_eq!(&*s, &[7]);
}

#[test]
fn box_slice_into_array() {
    let s: Box<[u32]> = Box::from_array_in([1, 2, 3], Alloc::SYSTEM).unwrap();
    let a: Box<[u32; 3]> = s.into_array().unwrap();
    assert_eq!(*a, [1, 2, 3]);

    let s: Box<[u32]> = Box::from_array_in([1, 2], Alloc::SYSTEM).unwrap();
    let s = s.into_array::<3>().unwrap_err();
    assert_eq!(&*s, &[1, 2]);
}

#[test]
fn str_box_conversions() {
    let b: Box<str> = Box::from_str_in("hello", Alloc::SYSTEM).unwrap();
    let clone = b.clone_in(Alloc::SYSTEM).unwrap();
    assert_eq!(&*clone, "hello");
    let bytes: Box<[u8]> = b.into_boxed_bytes();
    assert_eq!(&*bytes, b"hello");

    let b: Box<str> = Box::from_str_in("bytes", Alloc::SYSTEM).unwrap();
    let bytes: Box<[u8]> = Box::from(b);
    assert_eq!(&*bytes, b"bytes");

    let from_chars: Box<str> = Box::<str>::from_iter_in("hello".chars(), Alloc::SYSTEM).unwrap();
    assert_eq!(&*from_chars, "hello");
}

#[test]
fn default_in_variants() {
    let b: Box<String> = Box::<String>::default_in(Alloc::SYSTEM).unwrap();
    assert_eq!(&*b, "");

    let s: Box<[u8]> = Box::<[u8]>::default_in(Alloc::SYSTEM).unwrap();
    assert!(s.is_empty());

    let s: Box<str> = Box::<str>::default_in(Alloc::SYSTEM).unwrap();
    assert_eq!(&*s, "");

    // The non-allocating `Default` impls from std are available unchanged.
    let s: Box<[u8]> = Default::default();
    assert!(s.is_empty());
    let s: Box<str> = Default::default();
    assert_eq!(&*s, "");
    let p: Pin<Box<[u8]>> = Default::default();
    assert!(p.is_empty());
}

#[test]
fn boxed_slice_into_iter_preserves_allocation() {
    let s: Box<[i32]> = Box::from_array_in([1, 2, 3], Alloc::SYSTEM).unwrap();
    let ptr = s.as_ptr();
    let mut it = s.into_iter();
    assert_eq!(it.as_slice().as_ptr(), ptr);
    assert_eq!(it.next(), Some(1));
    assert_eq!(it.next_back(), Some(3));
    assert_eq!(it.as_slice(), &[2]);
    assert_eq!(it.len(), 1);
}

#[test]
fn boxed_array_into_iter() {
    let s: Box<[i32; 4]> = Box::new_in([1, 2, 3, 4], Alloc::SYSTEM).unwrap();
    let it: BoxedArrayIntoIter<i32, 4> = s.into_iter();
    assert_eq!(it.as_slice(), &[1, 2, 3, 4]);
    let collected: std::vec::Vec<i32> = it.collect();
    assert_eq!(collected, [1, 2, 3, 4]);
}

#[test]
fn boxed_slice_reference_iteration() {
    let s: Box<[i32]> = Box::from_array_in([1, 2, 3], Alloc::SYSTEM).unwrap();
    let mut sum = 0;
    for x in &s {
        sum += *x;
    }
    assert_eq!(sum, 6);

    let arr: Box<[i32; 3]> = Box::new_in([1, 2, 3], Alloc::SYSTEM).unwrap();
    assert_eq!((&arr).into_iter().copied().sum::<i32>(), 6);

    let mut s = s;
    for x in s.iter_mut() {
        *x *= 2;
    }
    assert_eq!(&*s, &[2, 4, 6]);
}

#[test]
fn boxed_iterator_impls() {
    // Sized iterator: also exercises DoubleEnded/ExactSize.
    let mut ranged = bx(0..5);
    assert_eq!(ranged.next(), Some(0));
    assert_eq!(ranged.next_back(), Some(4));
    assert_eq!(ranged.len(), 3);
    assert_eq!(ranged.size_hint(), (3, Some(3)));
    assert_eq!(ranged.nth(1), Some(2));

    // Unsized iterator object.
    let iter = vec_in![1i32, 2, 3].into_iter();
    let b: Box<dyn Iterator<Item = i32>> =
        unsafe { Box::into_unsized(bx(iter), |p| p as *mut dyn Iterator<Item = i32>) };
    assert_eq!(b.last(), Some(3));
}

#[test]
fn box_slice_drops_elements() {
    static DROPS: AtomicUsize = AtomicUsize::new(0);

    struct Counted;
    impl Drop for Counted {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::SeqCst);
        }
    }
    impl Clone for Counted {
        fn clone(&self) -> Self {
            Counted
        }
    }

    DROPS.store(0, Ordering::SeqCst);
    {
        let _s: Box<[Counted]> = vec_in![Counted, Counted, Counted]
            .into_boxed_slice()
            .unwrap();
    }
    assert_eq!(DROPS.load(Ordering::SeqCst), 3);
}

#[test]
fn over_aligned_allocation() {
    #[repr(align(64))]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Aligned(u64);

    let b = bx(Aligned(7));
    assert_eq!(Box::as_ptr(&b) as usize % 64, 0);
    assert_eq!(*b, Aligned(7));

    let slice = [Aligned(1), Aligned(2), Aligned(3)];
    let s: Box<[Aligned]> = Box::from_slice_in(&slice, Alloc::SYSTEM).unwrap();
    assert_eq!(s.as_ptr() as usize % 64, 0);
    assert_eq!(&*s, &slice);
    let back = s.to_vec_in(Alloc::SYSTEM).unwrap();
    assert_eq!(back, slice);

    // Trait objects report alignment through `align_of_val`, which must agree
    // with the allocation's over-alignment header on drop.
    trait AlignedTrait {}
    impl AlignedTrait for Aligned {}
    let t: Box<dyn AlignedTrait> =
        unsafe { Box::into_unsized(bx(Aligned(4)), |p| p as *mut dyn AlignedTrait) };
    drop(t);
}

#[test]
fn zst_box() {
    let b = bx(());
    assert_eq!(*b, ());
    assert_eq!(core::mem::size_of_val(&*b), 0);
    drop(b);

    let s: Box<[()]> =
        Box::<[()]>::from_iter_in(core::iter::repeat_n((), 10), Alloc::SYSTEM).unwrap();
    assert_eq!(s.len(), 10);
    assert_eq!(s.into_iter().count(), 10);
}

#[test]
fn empty_slices_and_strings() {
    let s: Box<[u32]> = Box::from_slice_in(&[], Alloc::SYSTEM).unwrap();
    assert!(s.is_empty());
    assert_eq!(s.into_vec().len(), 0);

    let s: Box<str> = Box::from_str_in("", Alloc::SYSTEM).unwrap();
    assert!(s.is_empty());
    assert_eq!(&*s, "");
}

#[test]
fn error_downcast() {
    #[derive(Debug)]
    struct MyError;

    impl fmt::Display for MyError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("my error")
        }
    }
    impl core::error::Error for MyError {}

    let e: Box<dyn core::error::Error> =
        unsafe { Box::into_unsized(bx(MyError), |p| p as *mut dyn core::error::Error) };
    assert_eq!(e.to_string(), "my error");
    let e: Box<MyError> = e.downcast::<MyError>().unwrap();
    assert_eq!(e.to_string(), "my error");

    // The `Error for Box<E>` impl forwards `source`.
    let boxed = bx(MyError);
    assert!(core::error::Error::source(&boxed).is_none());
}

#[test]
fn vec_into_boxed_slice_reuses_allocation() {
    let mut v = Vec::with_capacity_in(3, Alloc::SYSTEM).unwrap();
    for i in 0..3 {
        v.push(i).unwrap();
    }
    let ptr = v.as_ptr();
    let s = v.into_boxed_slice().unwrap();
    assert_eq!(s.as_ptr(), ptr);
    assert_eq!(&*s, &[0, 1, 2]);
}

#[test]
fn allocation_failure_is_reported() {
    static FAIL: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn failing_malloc(size: usize) -> *mut c_void {
        if FAIL.load(Ordering::SeqCst) != 0 {
            core::ptr::null_mut()
        } else {
            // SAFETY: forwarded from `Alloc::alloc`, which requires non-zero.
            unsafe { libc::malloc(size) }
        }
    }

    const FAILING: Alloc = Alloc::new(failing_malloc, libc::realloc, libc::free);

    FAIL.store(1, Ordering::SeqCst);
    assert_eq!(
        Box::new_in(1u64, FAILING).unwrap_err(),
        ReserveError::AllocationFailed
    );
    assert_eq!(
        Box::<[u64]>::new_uninit_slice_in(8, FAILING).unwrap_err(),
        ReserveError::AllocationFailed
    );
    assert_eq!(
        Box::<str>::from_str_in("hello", FAILING).unwrap_err(),
        ReserveError::AllocationFailed
    );

    FAIL.store(0, Ordering::SeqCst);
    assert_eq!(*Box::new_in(1u64, FAILING).unwrap(), 1);
}
