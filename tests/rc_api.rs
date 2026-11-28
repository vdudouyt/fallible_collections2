//! Extra coverage for ported `Rc`/`Weak` methods that are not exercised by the
//! upstream `rc.rs` test file.

use fallible_collections2::{Alloc, Rc, Weak};

const A: Alloc = Alloc::SYSTEM;

#[test]
fn uninit_roundtrip() {
    let mut rc = Rc::<u32>::new_uninit_in(A).unwrap();
    Rc::get_mut(&mut rc).unwrap().write(5);
    let rc = unsafe { rc.assume_init() };
    assert_eq!(*rc, 5);
}

#[test]
fn zeroed_roundtrip() {
    let zero = Rc::<u32>::new_zeroed_in(A).unwrap();
    let zero = unsafe { zero.assume_init() };
    assert_eq!(*zero, 0);
}

#[test]
fn uninit_slice_roundtrip() {
    let mut values = Rc::<[u32]>::new_uninit_slice_in(3, A).unwrap();
    {
        let data = Rc::get_mut(&mut values).unwrap();
        data[0].write(1);
        data[1].write(2);
        data[2].write(3);
    }
    let values = unsafe { values.assume_init() };
    assert_eq!(&*values, &[1, 2, 3]);
}

#[test]
fn zeroed_slice_roundtrip() {
    let values = Rc::<[u32]>::new_zeroed_slice_in(3, A).unwrap();
    let values = unsafe { values.assume_init() };
    assert_eq!(&*values, &[0, 0, 0]);
}

#[test]
fn as_ptr_and_get_mut_unchecked() {
    let mut rc = Rc::new_in(7u32, A).unwrap();
    assert_eq!(unsafe { *Rc::as_ptr(&rc) }, 7);
    unsafe {
        *Rc::get_mut_unchecked(&mut rc) = 9;
    }
    assert_eq!(*rc, 9);
}

#[test]
fn increment_and_decrement_strong_count() {
    let rc = Rc::new_in(3u32, A).unwrap();
    let ptr = Rc::into_raw(rc);
    unsafe {
        Rc::increment_strong_count(ptr);
        let rc = Rc::from_raw(ptr);
        assert_eq!(Rc::strong_count(&rc), 2);
        Rc::decrement_strong_count(ptr);
        assert_eq!(Rc::strong_count(&rc), 1);
        drop(rc);
    }
}

#[test]
fn str_make_mut_and_into_bytes() {
    let mut rc = Rc::<str>::from_str_in("hello", A).unwrap();
    rc = {
        // Cloning keeps the allocation shared, forcing `make_mut` to clone.
        let shared = rc.clone();
        Rc::make_mut(&mut rc).unwrap().make_ascii_uppercase();
        drop(shared);
        rc
    };
    assert_eq!(&*rc, "HELLO");

    let bytes: Rc<[u8]> = Rc::from(rc);
    assert_eq!(&*bytes, b"HELLO");
}

#[test]
fn weak_as_ptr_roundtrip() {
    let rc = Rc::new_in(11u32, A).unwrap();
    let weak = Rc::downgrade(&rc);
    let ptr = weak.as_ptr();
    assert_eq!(unsafe { *ptr }, 11);

    let raw = Weak::into_raw(weak);
    let weak = unsafe { Weak::from_raw(raw) };
    assert_eq!(*weak.upgrade().unwrap(), 11);
}

#[test]
fn weak_as_ptr_empty_is_dangling_sentinel() {
    // The empty `Weak` uses the documented dangling sentinel rather than
    // panicking; `RcBox` is at least 2-aligned, so this address is never real.
    let empty: Weak<u32> = Weak::new_in(A);
    assert_eq!(empty.as_ptr().cast::<()>() as usize, usize::MAX);
    assert!(empty.upgrade().is_none());
    assert_eq!(empty.strong_count(), 0);
    assert_eq!(empty.weak_count(), 0);
}

#[test]
fn slice_into_array_and_back() {
    let slice: Rc<[u32]> = Rc::<[u32]>::from_slice_in(&[1, 2, 3], A).unwrap();
    let array: Rc<[u32; 3]> = slice.into_array().unwrap();
    assert_eq!(*array, [1, 2, 3]);

    let slice: Rc<[u32]> = Rc::<[u32]>::from_slice_in(&[4, 5], A).unwrap();
    let too_short = slice.into_array::<3>();
    assert!(too_short.is_err());
}

#[repr(align(256))]
#[derive(Debug, PartialEq, Eq)]
struct OverAligned(u64);

#[test]
fn overaligned_raw_roundtrip() {
    let rc = Rc::new_in(OverAligned(5), A).unwrap();
    let ptr = Rc::into_raw(rc);
    assert_eq!(ptr as usize % 256, 0);
    let rc = unsafe { Rc::from_raw(ptr) };
    assert_eq!(*rc, OverAligned(5));

    let weak = Rc::downgrade(&rc);
    let raw = Weak::into_raw(weak);
    let weak = unsafe { Weak::from_raw(raw) };
    assert_eq!(*weak.upgrade().unwrap(), OverAligned(5));
}
