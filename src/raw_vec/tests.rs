//! Tests ported and adapted from `alloc/src/raw_vec/tests.rs` (Rust 1.99.0).

use core::ffi::c_void;
use core::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use super::*;

#[test]
fn allocator_param() {
    // A dumb allocator that consumes a fixed amount of fuel before allocation
    // attempts start failing. We use it to check that `RawVec` actually goes
    // through the allocator when it reserves storage.
    static FUEL: Mutex<Option<usize>> = Mutex::new(None);
    static _SERIALIZE: Mutex<()> = Mutex::new(());

    unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
        let mut fuel = FUEL.lock().unwrap();
        match *fuel {
            Some(remaining) if size <= remaining => {
                *fuel = Some(remaining - size);
                unsafe { libc::malloc(size) }
            }
            _ => core::ptr::null_mut(),
        }
    }
    unsafe extern "C" fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
        let mut fuel = FUEL.lock().unwrap();
        match *fuel {
            Some(remaining) if size <= remaining => {
                *fuel = Some(remaining - size);
                unsafe { libc::realloc(ptr, size) }
            }
            _ => core::ptr::null_mut(),
        }
    }
    unsafe extern "C" fn free(ptr: *mut c_void) {
        unsafe { libc::free(ptr) }
    }

    let _guard = _SERIALIZE.lock().unwrap();
    *FUEL.lock().unwrap() = Some(500);

    let alloc = Alloc::new(malloc, realloc, free);
    let mut v: RawVec<u8> = RawVec::with_capacity_in(50, alloc).unwrap();
    assert_eq!(*FUEL.lock().unwrap(), Some(450));
    v.reserve(50, 150).unwrap(); // uses 50 + 150 = 200 units of fuel
    assert_eq!(*FUEL.lock().unwrap(), Some(250));
}

#[test]
fn reserve_does_not_overallocate() {
    {
        let mut v: RawVec<u32> = RawVec::new_in(Alloc::SYSTEM);
        // First, `reserve` allocates like `reserve_exact`.
        v.reserve(0, 9).unwrap();
        assert_eq!(9, v.capacity());
    }

    {
        let mut v: RawVec<u32> = RawVec::new_in(Alloc::SYSTEM);
        v.reserve(0, 7).unwrap();
        assert_eq!(7, v.capacity());
        // 97 is more than double of 7, so `reserve` works like `reserve_exact`.
        v.reserve(7, 90).unwrap();
        assert_eq!(97, v.capacity());
    }

    {
        let mut v: RawVec<u32> = RawVec::new_in(Alloc::SYSTEM);
        v.reserve(0, 12).unwrap();
        assert_eq!(12, v.capacity());
        v.reserve(12, 3).unwrap();
        // 3 is less than half of 12, so `reserve` must grow exponentially.
        assert!(v.capacity() >= 12 + 12 / 2);
    }
}

#[test]
fn zst() {
    const CAP_ERR: Result<(), ReserveError> = Err(ReserveError::CapacityOverflow);

    struct Zst;
    assert_eq!(size_of::<Zst>(), 0);

    let v: RawVec<Zst> = RawVec::new_in(Alloc::SYSTEM);
    zst_sanity(&v);

    let v: RawVec<Zst> = RawVec::with_capacity_in(100, Alloc::SYSTEM).unwrap();
    zst_sanity(&v);

    let mut v: RawVec<Zst> = RawVec::with_capacity_in(usize::MAX, Alloc::SYSTEM).unwrap();
    zst_sanity(&v);

    v.reserve(100, usize::MAX - 100).unwrap();
    zst_sanity(&v);

    v.reserve_exact(100, usize::MAX - 100).unwrap();
    zst_sanity(&v);

    // This used to panic; our API reports it as an error instead.
    assert_eq!(v.reserve(101, usize::MAX - 100), CAP_ERR);
    assert_eq!(v.reserve_exact(101, usize::MAX - 100), CAP_ERR);
    zst_sanity(&v);
}

fn zst_sanity<T>(v: &RawVec<T>) {
    assert_eq!(v.capacity(), usize::MAX);
    assert_eq!(v.ptr(), core::ptr::NonNull::<T>::dangling().as_ptr());
}

#[test]
fn niches() {
    type R = RawVec<u8>;
    type O1 = Option<R>;
    type O2 = Option<O1>;
    type O3 = Option<O2>;

    let baseline = size_of::<R>();
    // `NonNull` provides a niche, so one `Option` layer is free.
    assert_eq!(size_of::<O1>(), baseline);
    // std uses the internal `UsizeNoHighBit` capacity type, whose wide niche
    // supports nested option packing. On stable we store a plain `usize`, so
    // each additional `Option` layer costs one word.
    assert_eq!(size_of::<O2>(), baseline + size_of::<usize>());
    assert_eq!(size_of::<O3>(), baseline + size_of::<usize>());
}

#[test]
fn failing_allocator_is_fallible() {
    unsafe extern "C" fn malloc(_size: usize) -> *mut c_void {
        core::ptr::null_mut()
    }
    unsafe extern "C" fn realloc(_ptr: *mut c_void, _size: usize) -> *mut c_void {
        core::ptr::null_mut()
    }
    unsafe extern "C" fn free(_ptr: *mut c_void) {}

    let alloc = Alloc::new(malloc, realloc, free);
    assert_eq!(
        RawVec::<u8>::with_capacity_in(10, alloc).err(),
        Some(ReserveError::AllocationFailed)
    );
}

#[test]
fn counting_allocator_reallocates_and_frees() {
    static ALLOCS: AtomicUsize = AtomicUsize::new(0);
    static REALLOCS: AtomicUsize = AtomicUsize::new(0);
    static FREES: AtomicUsize = AtomicUsize::new(0);
    static _SERIALIZE: Mutex<()> = Mutex::new(());

    unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
        ALLOCS.fetch_add(1, Ordering::SeqCst);
        unsafe { libc::malloc(size) }
    }
    unsafe extern "C" fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
        REALLOCS.fetch_add(1, Ordering::SeqCst);
        unsafe { libc::realloc(ptr, size) }
    }
    unsafe extern "C" fn free(ptr: *mut c_void) {
        FREES.fetch_add(1, Ordering::SeqCst);
        unsafe { libc::free(ptr) }
    }

    let _guard = _SERIALIZE.lock().unwrap();
    ALLOCS.store(0, Ordering::SeqCst);
    REALLOCS.store(0, Ordering::SeqCst);
    FREES.store(0, Ordering::SeqCst);

    let alloc = Alloc::new(malloc, realloc, free);
    {
        let mut v: RawVec<u8> = RawVec::new_in(alloc);
        v.reserve(0, 4).unwrap();
        // `min_non_zero_cap` rounds one-byte elements up to 8.
        assert_eq!(v.capacity(), 8);
        v.reserve(8, 100).unwrap();
        assert!(v.capacity() >= 104);
        assert_eq!(v.capacity() % 2, 0);
    }

    assert_eq!(ALLOCS.load(Ordering::SeqCst), 1);
    assert_eq!(REALLOCS.load(Ordering::SeqCst), 1);
    assert_eq!(FREES.load(Ordering::SeqCst), 1);
}

// The upstream tests `zst_reserve_panic` and `zst_reserve_exact_panic` expect
// a panic. The fallible API reports the same condition as an error instead, so
// the tests keep their upstream names and assert the error.
#[test]
fn zst_reserve_panic() {
    struct Zst;
    let mut v: RawVec<Zst> = RawVec::new_in(Alloc::SYSTEM);
    assert_eq!(
        v.reserve(101, usize::MAX - 100),
        Err(ReserveError::CapacityOverflow)
    );
    zst_sanity(&v);
}

#[test]
fn zst_reserve_exact_panic() {
    struct Zst;
    let mut v: RawVec<Zst> = RawVec::new_in(Alloc::SYSTEM);
    assert_eq!(
        v.reserve_exact(101, usize::MAX - 100),
        Err(ReserveError::CapacityOverflow)
    );
    zst_sanity(&v);
}
