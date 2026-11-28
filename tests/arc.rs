//! Port of `library/alloctests/tests/arc.rs` from Rust 1.99.0, adapted to this
//! crate's fallible `Arc` API.
//!
//! See `arc_EXCLUSIONS.md` for tests that could not be ported.

use std::any::Any;
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use fallible_collections2::{Alloc, Arc, ArcWeak as Weak, ReserveError};

const A: Alloc = Alloc::SYSTEM;

/// Small allocation helper used throughout the adapted tests.
fn arc<T>(value: T) -> Arc<T> {
    Arc::new_in(value, A).expect("allocation failed")
}

#[test]
fn uninhabited() {
    enum Void {}
    let mut a = Weak::<Void>::new_in(A);
    a = a.clone();
    assert!(a.upgrade().is_none());

    // Unsizing an empty Weak is expressed through a raw null pointer because
    // `CoerceUnsized` is unstable for a third-party smart pointer.
    let mut a: Weak<dyn Any> =
        unsafe { Weak::from_raw_in(std::ptr::null::<Void>() as *const dyn Any, A) };
    a = a.clone();
    assert!(a.upgrade().is_none());
}

#[test]
fn slice() {
    let a: Arc<[u32]> = Arc::from_array_in([3, 2, 1], A).unwrap();
    let b: Arc<[u32]> = Arc::from_slice_in(&[3, 2, 1][..], A).unwrap();
    assert_eq!(a, b);

    // Exercise a dangling-adjacent Weak with a DST.
    let mut a = Arc::downgrade(&a);
    a = a.clone();
    assert!(a.upgrade().is_some());
}

#[test]
fn trait_object() {
    let a: Arc<u32> = arc(4);
    let a: Arc<dyn Any> = unsafe { Arc::from_raw_in(Arc::into_raw(a) as *const dyn Any, A) };

    // Exercise `Weak` with a DST.
    let mut a = Arc::downgrade(&a);
    a = a.clone();
    assert!(a.upgrade().is_some());

    let mut b = Weak::<u32>::new_in(A);
    b = b.clone();
    assert!(b.upgrade().is_none());
    let mut b: Weak<dyn Any> =
        unsafe { Weak::from_raw_in(std::ptr::null::<u32>() as *const dyn Any, A) };
    b = b.clone();
    assert!(b.upgrade().is_none());
}

#[test]
fn float_nan_ne() {
    let x = arc(f32::NAN);
    assert!(x != x);
    assert!(!(x == x));
}

#[test]
fn partial_eq() {
    struct TestPEq(RefCell<usize>);
    impl PartialEq for TestPEq {
        fn eq(&self, other: &TestPEq) -> bool {
            *self.0.borrow_mut() += 1;
            *other.0.borrow_mut() += 1;
            true
        }
    }
    let x = arc(TestPEq(RefCell::new(0)));
    assert!(x == x);
    assert!(!(x != x));
    assert_eq!(*x.0.borrow(), 4);
}

#[test]
fn eq() {
    #[derive(Eq)]
    struct TestEq(RefCell<usize>);
    impl PartialEq for TestEq {
        fn eq(&self, other: &TestEq) -> bool {
            *self.0.borrow_mut() += 1;
            *other.0.borrow_mut() += 1;
            true
        }
    }
    let x = arc(TestEq(RefCell::new(0)));
    assert!(x == x);
    assert!(!(x != x));
    // std specializes `T: Eq` equality to short-circuit on pointer equality.
    // Stable Rust cannot express that specialization, so the payload is
    // always compared; the observable call count is therefore 4, not 0.
    assert_eq!(*x.0.borrow(), 4);
}

#[test]
fn eq_unsized() {
    #[derive(Eq)]
    struct TestEq<T: ?Sized>(RefCell<usize>, T);
    impl<T: ?Sized> PartialEq for TestEq<T> {
        fn eq(&self, other: &TestEq<T>) -> bool {
            *self.0.borrow_mut() += 1;
            *other.0.borrow_mut() += 1;
            true
        }
    }
    let x = arc(TestEq(RefCell::new(0), [0u8, 1, 2]));
    let x: Arc<TestEq<[u8]>> =
        unsafe { Arc::from_raw_in(Arc::into_raw(x) as *const TestEq<[u8]>, A) };
    assert!(x == x);
    assert!(!(x != x));
    // See `eq`: no `T: Eq` pointer short-circuit, so the payload is compared.
    assert_eq!(*x.0.borrow(), 4);
}

#[test]
fn eq_unsized_slice() {
    let a: Arc<[()]> = Arc::from_array_in([(); 3], A).unwrap();
    let ptr: *const () = Arc::into_raw(a.clone()).cast();
    // `cast_slice` is unstable; build the same fat pointer directly.
    let b: Arc<[()]> = unsafe { Arc::from_raw_in(std::ptr::slice_from_raw_parts(ptr, 42), A) };
    assert!(a == a);
    assert!(!(a != a));
    assert!(a != b);
    assert!(!(a == b));
}

const SHARED_ITER_MAX: u16 = 100;

#[test]
fn shared_from_iter_normal() {
    {
        // `Filter` is never `TrustedLen`, so this exercises the general path.
        let iter = (0..SHARED_ITER_MAX).filter(|x| x % 2 == 0).map(Box::new);

        let vec = iter.clone().collect::<std::vec::Vec<_>>();
        let rc: Arc<[Box<u16>]> = Arc::from_iter_in(iter, A).unwrap();
        assert_eq!(&*vec, &*rc);

        {
            let _rc_2 = rc.clone();
            let _rc_3 = rc.clone();
            let _rc_4 = Arc::downgrade(&_rc_3);
        }
    }
}

#[test]
fn shared_from_iter_trustedlen_normal() {
    {
        let iter = (0..SHARED_ITER_MAX).map(Box::new);

        let vec = iter.clone().collect::<std::vec::Vec<_>>();
        let rc: Arc<[Box<u16>]> = Arc::from_iter_in(iter, A).unwrap();
        assert_eq!(&*vec, &*rc);
        assert_eq!(
            size_of::<Box<u16>>() * SHARED_ITER_MAX as usize,
            size_of_val(&*rc)
        );

        {
            let _rc_2 = rc.clone();
            let _rc_3 = rc.clone();
            let _rc_4 = Arc::downgrade(&_rc_3);
        }
    }

    {
        let iter = (0..SHARED_ITER_MAX).map(drop);
        let vec = iter.clone().collect::<std::vec::Vec<_>>();
        let rc: Arc<[()]> = Arc::from_iter_in(iter, A).unwrap();
        assert_eq!(&*vec, &*rc);
        assert_eq!(0, size_of_val(&*rc));
        {
            let _rc_2 = rc.clone();
            let _rc_3 = rc.clone();
            let _rc_4 = Arc::downgrade(&_rc_3);
        }
    }
}

// `should_panic` is intentional: the panic is raised by the user iterator
// closure supplied to the library, not by the library API itself.
#[test]
#[should_panic = "I've almost got 99 problems."]
fn shared_from_iter_trustedlen_panic() {
    let iter = (0..SHARED_ITER_MAX).map(|val| match val {
        98 => panic!("I've almost got 99 problems."),
        _ => Box::new(val),
    });
    let _ = Arc::<[Box<u16>]>::from_iter_in(iter, A);

    panic!("I am unreachable.");
}

#[test]
fn shared_from_iter_trustedlen_no_fuse() {
    struct Iter(std::vec::IntoIter<Option<Box<u8>>>);

    impl Iterator for Iter {
        fn size_hint(&self) -> (usize, Option<usize>) {
            (2, Some(2))
        }

        type Item = Box<u8>;

        fn next(&mut self) -> Option<Self::Item> {
            self.0.next().flatten()
        }
    }

    let vec = vec![
        Some(Box::new(42)),
        Some(Box::new(24)),
        None,
        Some(Box::new(12)),
    ];
    let iter = Iter(vec.into_iter());
    assert_eq!(
        &[Box::new(42), Box::new(24)],
        &*Arc::from_iter_in(iter, A).unwrap()
    );
}

#[test]
#[cfg(any())] // requires nightly `#[may_dangle]` (`dropck_eyepatch`).
fn weak_may_dangle() {
    fn hmm<'a>(val: &'a mut Weak<&'a str>) -> Weak<&'a str> {
        val.clone()
    }

    let mut val = Weak::new_in(A);
    hmm(&mut val);
}

/// Test that a panic from a destructor does not leak the allocation.
#[test]
fn panic_no_leak() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    static ALLOCS: AtomicUsize = AtomicUsize::new(0);
    static FREES: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
        ALLOCS.fetch_add(1, SeqCst);
        unsafe { libc::malloc(size) }
    }
    unsafe extern "C" fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
        unsafe { libc::realloc(ptr, size) }
    }
    unsafe extern "C" fn free(ptr: *mut c_void) {
        FREES.fetch_add(1, SeqCst);
        unsafe { libc::free(ptr) }
    }
    const MOCK: Alloc = Alloc::new(malloc, realloc, free);

    struct PanicOnDrop;
    impl Drop for PanicOnDrop {
        fn drop(&mut self) {
            panic!("PanicOnDrop");
        }
    }

    let rc = Arc::new_in(PanicOnDrop, MOCK).unwrap();
    assert_eq!(ALLOCS.load(SeqCst) - FREES.load(SeqCst), 1);

    let panic_message = catch_unwind(AssertUnwindSafe(|| drop(rc))).unwrap_err();
    assert_eq!(
        *panic_message.downcast_ref::<&'static str>().unwrap(),
        "PanicOnDrop"
    );
    assert_eq!(ALLOCS.load(SeqCst), FREES.load(SeqCst));
}

/// This is similar to the doc-test for `Arc::make_mut()`, but on an unsized
/// type (slice).
#[test]
fn make_mut_unsized() {
    let mut data: Arc<[i32]> = Arc::from_slice_in(&[10, 20, 30], A).unwrap();

    Arc::<[i32]>::make_mut(&mut data).unwrap()[0] += 1; // Won't clone anything
    let mut other_data = Arc::clone(&data); // Won't clone inner data
    Arc::<[i32]>::make_mut(&mut data).unwrap()[1] += 1; // Clones inner data
    Arc::<[i32]>::make_mut(&mut data).unwrap()[2] += 1; // Won't clone anything
    Arc::<[i32]>::make_mut(&mut other_data).unwrap()[0] *= 10; // Won't clone anything

    // Now `data` and `other_data` point to different allocations.
    assert_eq!(*data, [11, 21, 31]);
    assert_eq!(*other_data, [110, 20, 30]);
}

#[test]
#[cfg(any())] // `UniqueArc` is unstable and has not been ported.
fn test_unique_arc_weak() {
    unimplemented!()
}

#[allow(unused)]
mod pin_coerce_unsized {
    // `CoerceUnsized` and `UniqueArc` are unstable; the standard test cannot
    // be expressed on stable Rust.
}

/// Test that `Arc::make_mut` does not forget an allocator when it steals the
/// data.
#[test]
fn issue_158875_make_mut_dont_leak_allocator() {
    static ALLOCS: AtomicUsize = AtomicUsize::new(0);
    static FREES: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
        ALLOCS.fetch_add(1, SeqCst);
        unsafe { libc::malloc(size) }
    }
    unsafe extern "C" fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
        unsafe { libc::realloc(ptr, size) }
    }
    unsafe extern "C" fn free(ptr: *mut c_void) {
        FREES.fetch_add(1, SeqCst);
        unsafe { libc::free(ptr) }
    }
    const MOCK: Alloc = Alloc::new(malloc, realloc, free);

    {
        let mut arc = Arc::new_in(123, MOCK).unwrap();
        let weak = Arc::downgrade(&arc); // create a weak so make_mut steals the data
        let _ = Arc::<i32>::make_mut(&mut arc).unwrap();
        assert_eq!(weak.upgrade(), None);
    }

    // If this fails, an allocation (and the data in it) leaked.
    assert_eq!(ALLOCS.load(SeqCst), FREES.load(SeqCst));
}

#[test]
fn new_uninit_slice_capacity_overflow() {
    // std panics with "capacity overflow"; the fallible API reports it.
    assert_eq!(
        Arc::<[u8]>::new_uninit_slice_in(isize::MAX as usize, A).err(),
        Some(ReserveError::CapacityOverflow)
    );
}

#[test]
fn new_uninit_and_zeroed() {
    let mut five = Arc::<u32>::new_uninit_in(A).unwrap();
    Arc::get_mut(&mut five).unwrap().write(5);
    let five = unsafe { five.assume_init() };
    assert_eq!(*five, 5);

    let zero = Arc::<u32>::new_zeroed_in(A).unwrap();
    let zero = unsafe { zero.assume_init() };
    assert_eq!(*zero, 0);

    let values: Arc<[MaybeUninit<u32>]> = Arc::<[u32]>::new_uninit_slice_in(3, A).unwrap();
    let mut values = values;
    {
        let data = Arc::get_mut(&mut values).unwrap();
        data[0].write(1);
        data[1].write(2);
        data[2].write(3);
    }
    let values = unsafe { values.assume_init() };
    assert_eq!(*values, [1, 2, 3]);

    let zeroed = unsafe {
        Arc::<[u32]>::new_zeroed_slice_in(3, A)
            .unwrap()
            .assume_init()
    };
    assert_eq!(*zeroed, [0, 0, 0]);
}
