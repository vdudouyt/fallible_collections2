//! Port of `library/alloctests/tests/sync.rs` from Rust 1.99.0, adapted to
//! this crate's fallible `Arc`/`Weak` API.
//!
//! See `arc_EXCLUSIONS.md` for tests that could not be ported.

use std::any::Any;
use std::ffi::c_void;
use std::mem::MaybeUninit;
use std::sync::Mutex;
use std::sync::atomic::Ordering::*;
use std::sync::atomic::{self, AtomicUsize};
use std::sync::mpsc::channel;
use std::thread;

use fallible_collections2::{Alloc, Arc, ArcWeak as Weak, Vec as FVec};

const A: Alloc = Alloc::SYSTEM;

fn arc<T>(value: T) -> Arc<T> {
    Arc::new_in(value, A).expect("allocation failed")
}

struct Canary(*mut AtomicUsize);

impl Drop for Canary {
    fn drop(&mut self) {
        unsafe {
            match *self {
                Canary(c) => {
                    (*c).fetch_add(1, SeqCst);
                }
            }
        }
    }
}

#[test]
fn manually_share_arc() {
    let v = vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    let arc_v = arc(v);

    let (tx, rx) = channel();

    let _t = thread::spawn(move || {
        let arc_v: Arc<std::vec::Vec<i32>> = rx.recv().unwrap();
        assert_eq!((*arc_v)[3], 4);
    });

    tx.send(arc_v.clone()).unwrap();

    assert_eq!((*arc_v)[2], 3);
    assert_eq!((*arc_v)[4], 5);
}

#[test]
fn test_arc_get_mut() {
    let mut x = arc(3);
    *Arc::get_mut(&mut x).unwrap() = 4;
    assert_eq!(*x, 4);
    let y = x.clone();
    assert!(Arc::get_mut(&mut x).is_none());
    drop(y);
    assert!(Arc::get_mut(&mut x).is_some());
    let _w = Arc::downgrade(&x);
    assert!(Arc::get_mut(&mut x).is_none());
}

#[test]
fn weak_counts() {
    assert_eq!(Weak::weak_count(&Weak::<u64>::new_in(A)), 0);
    assert_eq!(Weak::strong_count(&Weak::<u64>::new_in(A)), 0);

    let a = arc(0);
    let w = Arc::downgrade(&a);
    assert_eq!(Weak::strong_count(&w), 1);
    assert_eq!(Weak::weak_count(&w), 1);
    let w2 = w.clone();
    assert_eq!(Weak::strong_count(&w), 1);
    assert_eq!(Weak::weak_count(&w), 2);
    assert_eq!(Weak::strong_count(&w2), 1);
    assert_eq!(Weak::weak_count(&w2), 2);
    drop(w);
    assert_eq!(Weak::strong_count(&w2), 1);
    assert_eq!(Weak::weak_count(&w2), 1);
    let a2 = a.clone();
    assert_eq!(Weak::strong_count(&w2), 2);
    assert_eq!(Weak::weak_count(&w2), 1);
    drop(a2);
    drop(a);
    assert_eq!(Weak::strong_count(&w2), 0);
    assert_eq!(Weak::weak_count(&w2), 0);
    drop(w2);
}

#[test]
fn try_unwrap() {
    let x = arc(3);
    assert_eq!(Arc::try_unwrap(x), Ok(3));
    let x = arc(4);
    let _y = x.clone();
    assert_eq!(Arc::try_unwrap(x), Err(arc(4)));
    let x = arc(5);
    let _w = Arc::downgrade(&x);
    assert_eq!(Arc::try_unwrap(x), Ok(5));
}

#[test]
fn into_inner() {
    for _ in 0..100
    // ^ Increase chances of hitting potential race conditions
    {
        let x = arc(3);
        let y = Arc::clone(&x);
        let r_thread = thread::spawn(|| Arc::into_inner(x));
        let s_thread = thread::spawn(|| Arc::into_inner(y));
        let r = r_thread.join().expect("r_thread panicked");
        let s = s_thread.join().expect("s_thread panicked");
        assert!(
            matches!((r, s), (None, Some(3)) | (Some(3), None)),
            "assertion failed: unexpected result `{:?}`\
            \n  expected `(None, Some(3))` or `(Some(3), None)`",
            (r, s),
        );
    }

    let x = arc(3);
    assert_eq!(Arc::into_inner(x), Some(3));

    let x = arc(4);
    let y = Arc::clone(&x);
    assert_eq!(Arc::into_inner(x), None);
    assert_eq!(Arc::into_inner(y), Some(4));

    let x = arc(5);
    let _w = Arc::downgrade(&x);
    assert_eq!(Arc::into_inner(x), Some(5));
}

#[test]
fn into_from_raw() {
    let x = arc(Box::new("hello"));
    let y = x.clone();

    let x_ptr = Arc::into_raw(x);
    drop(y);
    unsafe {
        assert_eq!(**x_ptr, "hello");

        let x = Arc::from_raw_in(x_ptr, A);
        assert_eq!(**x, "hello");

        assert_eq!(Arc::try_unwrap(x).map(|x| *x), Ok("hello"));
    }
}

#[test]
fn test_into_from_raw_unsized() {
    use std::fmt::Display;

    let arc: Arc<str> = Arc::from_str_in("foo", A).unwrap();

    let ptr = Arc::into_raw(arc.clone());
    let arc2 = unsafe { Arc::from_raw_in(ptr, A) };

    assert_eq!(unsafe { &*ptr }, "foo");
    assert_eq!(arc, arc2);

    let arc: Arc<dyn Display> =
        unsafe { Arc::from_raw_in(Arc::into_raw(self::arc(123_i32)) as *const dyn Display, A) };

    let ptr = Arc::into_raw(arc.clone());
    let arc2 = unsafe { Arc::from_raw_in(ptr, A) };

    assert_eq!(unsafe { &*ptr }.to_string(), "123");
    assert_eq!(arc2.to_string(), "123");
}

#[test]
fn into_from_weak_raw() {
    let x = arc(Box::new("hello"));
    let y = Arc::downgrade(&x);

    let y_ptr = Weak::into_raw(y);
    unsafe {
        assert_eq!(**y_ptr, "hello");

        let y = Weak::from_raw_in(y_ptr, A);
        let y_up = Weak::upgrade(&y).unwrap();
        assert_eq!(**y_up, "hello");
        drop(y_up);

        assert_eq!(Arc::try_unwrap(x).map(|x| *x), Ok("hello"));
    }
}

#[test]
fn test_into_from_weak_raw_unsized() {
    use std::fmt::Display;

    let arc: Arc<str> = Arc::from_str_in("foo", A).unwrap();
    let weak: Weak<str> = Arc::downgrade(&arc);

    let ptr = Weak::into_raw(weak.clone());
    let weak2 = unsafe { Weak::from_raw_in(ptr, A) };

    assert_eq!(unsafe { &*ptr }, "foo");
    assert!(weak.ptr_eq(&weak2));

    let arc: Arc<dyn Display> =
        unsafe { Arc::from_raw_in(Arc::into_raw(self::arc(123_i32)) as *const dyn Display, A) };
    let weak: Weak<dyn Display> = Arc::downgrade(&arc);

    let ptr = Weak::into_raw(weak.clone());
    let weak2 = unsafe { Weak::from_raw_in(ptr, A) };

    assert_eq!(unsafe { &*ptr }.to_string(), "123");
    assert!(weak.ptr_eq(&weak2));
}

#[test]
fn test_cowarc_clone_make_mut() {
    let mut cow0 = arc(75);
    let mut cow1 = cow0.clone();
    let mut cow2 = cow1.clone();

    assert!(75 == *Arc::<i32>::make_mut(&mut cow0).unwrap());
    assert!(75 == *Arc::<i32>::make_mut(&mut cow1).unwrap());
    assert!(75 == *Arc::<i32>::make_mut(&mut cow2).unwrap());

    *Arc::<i32>::make_mut(&mut cow0).unwrap() += 1;
    *Arc::<i32>::make_mut(&mut cow1).unwrap() += 2;
    *Arc::<i32>::make_mut(&mut cow2).unwrap() += 3;

    assert!(76 == *cow0);
    assert!(77 == *cow1);
    assert!(78 == *cow2);

    // none should point to the same backing memory
    assert!(*cow0 != *cow1);
    assert!(*cow0 != *cow2);
    assert!(*cow1 != *cow2);
}

#[test]
fn test_cowarc_clone_unique2() {
    let mut cow0 = arc(75);
    let cow1 = cow0.clone();
    let cow2 = cow1.clone();

    assert!(75 == *cow0);
    assert!(75 == *cow1);
    assert!(75 == *cow2);

    *Arc::<i32>::make_mut(&mut cow0).unwrap() += 1;
    assert!(76 == *cow0);
    assert!(75 == *cow1);
    assert!(75 == *cow2);

    // cow1 and cow2 should share the same contents
    // cow0 should have a unique reference
    assert!(*cow0 != *cow1);
    assert!(*cow0 != *cow2);
    assert!(*cow1 == *cow2);
}

#[test]
fn test_cowarc_clone_weak() {
    let mut cow0 = arc(75);
    let cow1_weak = Arc::downgrade(&cow0);

    assert!(75 == *cow0);
    assert!(75 == *cow1_weak.upgrade().unwrap());

    *Arc::<i32>::make_mut(&mut cow0).unwrap() += 1;

    assert!(76 == *cow0);
    assert!(cow1_weak.upgrade().is_none());
}

#[test]
fn test_live() {
    let x = arc(5);
    let y = Arc::downgrade(&x);
    assert!(y.upgrade().is_some());
}

#[test]
fn test_dead() {
    let x = arc(5);
    let y = Arc::downgrade(&x);
    drop(x);
    assert!(y.upgrade().is_none());
}

#[test]
fn weak_self_cyclic() {
    struct Cycle {
        x: Mutex<Option<Weak<Cycle>>>,
    }

    let a = arc(Cycle {
        x: Mutex::new(None),
    });
    let b = Arc::downgrade(&a.clone());
    *a.x.lock().unwrap() = Some(b);

    // hopefully we don't double-free (or leak)...
}

#[test]
fn drop_arc() {
    let mut canary = AtomicUsize::new(0);
    let x = arc(Canary(&mut canary as *mut AtomicUsize));
    drop(x);
    assert!(canary.load(Acquire) == 1);
}

#[test]
fn drop_arc_weak() {
    let mut canary = AtomicUsize::new(0);
    let arc = arc(Canary(&mut canary as *mut AtomicUsize));
    let arc_weak = Arc::downgrade(&arc);
    assert!(canary.load(Acquire) == 0);
    drop(arc);
    assert!(canary.load(Acquire) == 1);
    drop(arc_weak);
}

#[test]
fn test_strong_count() {
    let a = arc(0);
    assert!(Arc::strong_count(&a) == 1);
    let w = Arc::downgrade(&a);
    assert!(Arc::strong_count(&a) == 1);
    let b = w.upgrade().expect("");
    assert!(Arc::strong_count(&b) == 2);
    assert!(Arc::strong_count(&a) == 2);
    drop(w);
    drop(a);
    assert!(Arc::strong_count(&b) == 1);
    let c = b.clone();
    assert!(Arc::strong_count(&b) == 2);
    assert!(Arc::strong_count(&c) == 2);
}

#[test]
fn test_weak_count() {
    let a = arc(0);
    assert!(Arc::strong_count(&a) == 1);
    assert!(Arc::weak_count(&a) == 0);
    let w = Arc::downgrade(&a);
    assert!(Arc::strong_count(&a) == 1);
    assert!(Arc::weak_count(&a) == 1);
    let x = w.clone();
    assert!(Arc::weak_count(&a) == 2);
    drop(w);
    drop(x);
    assert!(Arc::strong_count(&a) == 1);
    assert!(Arc::weak_count(&a) == 0);
    let c = a.clone();
    assert!(Arc::strong_count(&a) == 2);
    assert!(Arc::weak_count(&a) == 0);
    let d = Arc::downgrade(&c);
    assert!(Arc::weak_count(&c) == 1);
    assert!(Arc::strong_count(&c) == 2);

    drop(a);
    drop(c);
    drop(d);
}

#[test]
fn show_arc() {
    let a = arc(5);
    assert_eq!(format!("{a:?}"), "5");
}

// Make sure deriving works with Arc<T>.
#[derive(Eq, Ord, PartialEq, PartialOrd, Clone, Debug)]
struct _Foo {
    inner: Arc<i32>,
}

#[test]
fn test_unsized() {
    let x: Arc<[i32]> = Arc::from_array_in([1, 2, 3], A).unwrap();
    assert_eq!(format!("{x:?}"), "[1, 2, 3]");
    let y = Arc::downgrade(&x.clone());
    drop(x);
    assert!(y.upgrade().is_none());
}

#[test]
#[cfg(any())] // `CStr`-specific construction is outside this port's scope.
fn test_maybe_thin_unsized() {
    unimplemented!()
}

#[test]
fn test_from_owned() {
    let foo = 123;
    let foo_arc = arc(foo);
    assert!(123 == *foo_arc);
}

#[test]
fn test_new_weak() {
    let foo: Weak<usize> = Weak::new_in(A);
    assert!(foo.upgrade().is_none());
}

#[test]
fn weak_as_ptr_empty_is_none() {
    // Panic-free replacement for std's null sentinel: an empty `Weak` reports
    // `None`, while a live weak pointer reports `Some`.
    let empty: Weak<usize> = Weak::new_in(A);
    assert!(empty.as_ptr().is_none());
    assert!(Weak::into_raw(empty).is_null());

    let value = arc(7usize);
    let live = Arc::downgrade(&value);
    let ptr = live.as_ptr().expect("live weak pointer has a payload");
    assert_eq!(unsafe { *ptr }, 7);

    // `into_raw`/`from_raw_in` keep the empty encoding as a null pointer.
    let empty: Weak<usize> = Weak::new_in(A);
    let raw = Weak::into_raw(empty);
    let empty = unsafe { Weak::from_raw_in(raw, A) };
    assert!(empty.upgrade().is_none());
    assert!(empty.as_ptr().is_none());
}

#[test]
fn weak_empty_unsized_as_ptr_and_into_raw() {
    // An empty DST `Weak` must also stay panic-free: the raw-pointer
    // round-trip preserves the metadata instead of requiring a synthesized
    // null fat pointer.
    let empty: Weak<dyn Any> =
        unsafe { Weak::from_raw_in(std::ptr::null::<u8>() as *const dyn Any, A) };
    assert!(empty.as_ptr().is_none());
    assert!(empty.upgrade().is_none());

    let raw = Weak::into_raw(empty);
    assert!(raw.cast::<()>().is_null());
    let empty = unsafe { Weak::from_raw_in(raw, A) };
    assert!(empty.upgrade().is_none());
    assert!(empty.as_ptr().is_none());
}

#[test]
fn test_ptr_eq() {
    let five = arc(5);
    let same_five = five.clone();
    let other_five = arc(5);

    assert!(Arc::ptr_eq(&five, &same_five));
    assert!(!Arc::ptr_eq(&five, &other_five));
}

#[test]
fn test_weak_count_locked() {
    let mut a = arc(atomic::AtomicBool::new(false));
    let a2 = a.clone();
    let t = thread::spawn(move || {
        // Miri is too slow.
        let count = if cfg!(miri) { 1000 } else { 1000000 };
        for _i in 0..count {
            Arc::get_mut(&mut a);
        }
        a.store(true, SeqCst);
    });

    while !a2.load(SeqCst) {
        let n = Arc::weak_count(&a2);
        assert!(n < 2, "bad weak count: {}", n);
    }
    t.join().unwrap();
}

#[test]
fn test_from_str() {
    let r: Arc<str> = Arc::from_str_in("foo", A).unwrap();

    assert_eq!(&r[..], "foo");
}

#[test]
fn test_copy_from_slice() {
    let s: &[u32] = &[1, 2, 3];
    let r: Arc<[u32]> = Arc::from_slice_in(s, A).unwrap();

    assert_eq!(&r[..], [1, 2, 3]);
}

#[test]
fn test_clone_from_slice() {
    #[derive(Clone, Debug, Eq, PartialEq)]
    struct X(u32);

    let s: &[X] = &[X(1), X(2), X(3)];
    let r: Arc<[X]> = Arc::from_slice_in(s, A).unwrap();

    assert_eq!(&r[..], s);
}

// `should_panic` is intentional: the panic is raised by the user
// `Clone` implementation, not by the library API itself.
#[test]
#[should_panic]
fn test_clone_from_slice_panic() {
    use std::string::{String, ToString};

    struct Fail(u32, String);

    impl Clone for Fail {
        fn clone(&self) -> Fail {
            if self.0 == 2 {
                panic!();
            }
            Fail(self.0, self.1.clone())
        }
    }

    let s: &[Fail] = &[
        Fail(0, "foo".to_string()),
        Fail(1, "bar".to_string()),
        Fail(2, "baz".to_string()),
    ];

    // Should panic, but not cause memory corruption.
    let _r: Arc<[Fail]> = Arc::from_slice_in(s, A).unwrap();
}

#[test]
#[cfg(any())] // `From<Box<_>>` is not implemented.
fn test_from_box() {
    unimplemented!()
}

#[test]
#[cfg(any())] // `From<Box<_>>` is not implemented.
fn test_from_box_str() {
    unimplemented!()
}

#[test]
#[cfg(any())] // `From<Box<_>>` is not implemented.
fn test_from_box_slice() {
    unimplemented!()
}

#[test]
#[cfg(any())] // `From<Box<_>>` is not implemented.
fn test_from_box_trait() {
    unimplemented!()
}

#[test]
#[cfg(any())] // `From<Box<_>>` is not implemented.
fn test_from_box_trait_zero_sized() {
    unimplemented!()
}

#[test]
fn test_from_vec() {
    let v = FVec::from_slice_in(&[1u32, 2, 3], A).unwrap();
    let r: Arc<[u32]> = Arc::from_vec_in(v, A).unwrap();

    assert_eq!(&r[..], [1, 2, 3]);
}

#[test]
fn test_downcast() {
    use std::any::Any;

    let r1: Arc<dyn Any + Send + Sync> = unsafe {
        Arc::from_raw_in(
            Arc::into_raw(self::arc(i32::MAX)) as *const (dyn Any + Send + Sync),
            A,
        )
    };
    let r2: Arc<dyn Any + Send + Sync> = unsafe {
        Arc::from_raw_in(
            Arc::into_raw(self::arc("abc")) as *const (dyn Any + Send + Sync),
            A,
        )
    };

    assert!(r1.clone().downcast::<u32>().is_err());

    let r1i32 = r1.downcast::<i32>();
    assert!(r1i32.is_ok());
    assert_eq!(r1i32.unwrap(), arc(i32::MAX));

    assert!(r2.clone().downcast::<i32>().is_err());

    let r2str = r2.downcast::<&'static str>();
    assert!(r2str.is_ok());
    assert_eq!(r2str.unwrap(), arc("abc"));
}

#[test]
fn test_array_from_slice() {
    let v = FVec::from_slice_in(&[1u32, 2, 3], A).unwrap();
    let r: Arc<[u32]> = Arc::from_vec_in(v, A).unwrap();

    let a: Result<Arc<[u32; 3]>, _> = r.clone().into_array::<3>();
    assert!(a.is_ok());

    let a: Result<Arc<[u32; 2]>, _> = r.clone().into_array::<2>();
    assert!(a.is_err());
}

#[test]
fn test_arc_cyclic_with_zero_refs() {
    struct ZeroRefs {
        inner: Weak<ZeroRefs>,
    }
    let zero_refs = Arc::new_cyclic_in(
        |inner| {
            assert_eq!(inner.strong_count(), 0);
            assert!(inner.upgrade().is_none());
            ZeroRefs {
                inner: Weak::new_in(A),
            }
        },
        A,
    )
    .unwrap();

    assert_eq!(Arc::strong_count(&zero_refs), 1);
    assert_eq!(Arc::weak_count(&zero_refs), 0);
    assert_eq!(zero_refs.inner.strong_count(), 0);
    assert_eq!(zero_refs.inner.weak_count(), 0);
}

#[test]
fn test_arc_new_cyclic_one_ref() {
    struct OneRef {
        inner: Weak<OneRef>,
    }
    let one_ref = Arc::new_cyclic_in(
        |inner| {
            assert_eq!(inner.strong_count(), 0);
            assert!(inner.upgrade().is_none());
            OneRef {
                inner: inner.clone(),
            }
        },
        A,
    )
    .unwrap();

    assert_eq!(Arc::strong_count(&one_ref), 1);
    assert_eq!(Arc::weak_count(&one_ref), 1);

    let one_ref2 = Weak::upgrade(&one_ref.inner).unwrap();
    assert!(Arc::ptr_eq(&one_ref, &one_ref2));

    assert_eq!(Arc::strong_count(&one_ref), 2);
    assert_eq!(Arc::weak_count(&one_ref), 1);
}

#[test]
fn test_arc_cyclic_two_refs() {
    struct TwoRefs {
        inner1: Weak<TwoRefs>,
        inner2: Weak<TwoRefs>,
    }
    let two_refs = Arc::new_cyclic_in(
        |inner| {
            assert_eq!(inner.strong_count(), 0);
            assert!(inner.upgrade().is_none());

            let inner1 = inner.clone();
            let inner2 = inner1.clone();

            TwoRefs { inner1, inner2 }
        },
        A,
    )
    .unwrap();

    assert_eq!(Arc::strong_count(&two_refs), 1);
    assert_eq!(Arc::weak_count(&two_refs), 2);

    let two_refs1 = Weak::upgrade(&two_refs.inner1).unwrap();
    assert!(Arc::ptr_eq(&two_refs, &two_refs1));

    let two_refs2 = Weak::upgrade(&two_refs.inner2).unwrap();
    assert!(Arc::ptr_eq(&two_refs, &two_refs2));

    assert_eq!(Arc::strong_count(&two_refs), 3);
    assert_eq!(Arc::weak_count(&two_refs), 2);
}

/// Test for Arc::drop bug (https://github.com/rust-lang/rust/issues/55005)
#[test]
#[cfg(miri)] // relies on Stacked Borrows in Miri
fn arc_drop_dereferenceable_race() {
    for _ in 0..750 {
        let arc_1 = arc(());
        let arc_2 = arc_1.clone();
        let thread = thread::spawn(|| drop(arc_2));
        // Spin a bit; makes the race more likely to appear.
        let mut i = 0;
        while i < 256 {
            i += 1;
        }
        drop(arc_1);
        thread.join().unwrap();
    }
}

#[test]
fn arc_doesnt_leak_allocator() {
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
        let arc: Arc<dyn Any + Send + Sync> = unsafe {
            Arc::from_raw_in(
                Arc::into_raw(Arc::new_in(5usize, MOCK).unwrap()) as *const (dyn Any + Send + Sync),
                MOCK,
            )
        };
        drop(arc.downcast::<usize>().unwrap());

        let arc: Arc<dyn Any + Send + Sync> = unsafe {
            Arc::from_raw_in(
                Arc::into_raw(Arc::new_in(5usize, MOCK).unwrap()) as *const (dyn Any + Send + Sync),
                MOCK,
            )
        };
        drop(unsafe { arc.downcast_unchecked::<usize>() });

        let arc = Arc::new_in(MaybeUninit::<usize>::new(5usize), MOCK).unwrap();
        drop(unsafe { arc.assume_init() });

        let arc: Arc<[MaybeUninit<usize>]> = Arc::new_zeroed_slice_in(5, MOCK).unwrap();
        drop(unsafe { arc.assume_init() });
    }

    assert_eq!(ALLOCS.load(SeqCst), FREES.load(SeqCst));
}
