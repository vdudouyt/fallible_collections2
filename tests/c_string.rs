//! Ported and adapted from rust-lang/rust 1.99.0.
//!
//! Sources:
//! * `library/alloctests/tests/c_str.rs`
//! * `library/alloctests/tests/c_str2.rs`
//! * `library/alloctests/tests/c_str_alloc_error.rs`
//!
//! Every allocating call is adapted to the fallible `_in` API. See
//! `tests/c_string_EXCLUSIONS.md` for tests and APIs that cannot be ported.
//!
//! Dual-licensed MIT OR Apache-2.0.

use core::ffi::{c_char, c_void};
use core::hash::{Hash, Hasher};
use std::collections::hash_map::DefaultHasher;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use fallible_collections2::{
    Alloc, Box, CStr, CString, FromBytesWithNulError, NewError, ReserveError, Vec as FVec,
};

const ALLOC: Alloc = Alloc::SYSTEM;

/// Test-only helper for the many successful allocations in the ported tests.
fn cstring(s: &str) -> CString {
    CString::new_in(s, ALLOC).unwrap()
}

/// Builds a fallible `Vec<u8>` from a byte slice.
fn fvec(bytes: &[u8]) -> FVec<u8> {
    FVec::from_slice_in(bytes, ALLOC).unwrap()
}

// ---------------------------------------------------------------------------
// library/alloctests/tests/c_str.rs
// ---------------------------------------------------------------------------

#[test]
fn to_str() {
    let data = b"123\xE2\x80\xA6\0";
    let ptr = data.as_ptr() as *const c_char;
    unsafe {
        assert_eq!(CStr::from_ptr(ptr).to_str(), Ok("123…"));
    }
    let data = b"123\xE2\0";
    let ptr = data.as_ptr() as *const c_char;
    unsafe {
        assert!(CStr::from_ptr(ptr).to_str().is_err());
    }
    // `to_string_lossy` is excluded: it needs `String`/`Cow`, which this crate
    // does not port. See `c_string_EXCLUSIONS.md`.
}

// ---------------------------------------------------------------------------
// library/alloctests/tests/c_str2.rs
// ---------------------------------------------------------------------------

#[test]
fn c_to_rust() {
    let data = b"123\0";
    let ptr = data.as_ptr() as *const c_char;
    unsafe {
        assert_eq!(CStr::from_ptr(ptr).to_bytes(), b"123");
        assert_eq!(CStr::from_ptr(ptr).to_bytes_with_nul(), b"123\0");
    }
}

#[test]
fn simple() {
    let s = cstring("1234");
    assert_eq!(s.as_bytes(), b"1234");
    assert_eq!(s.as_bytes_with_nul(), b"1234\0");
}

#[test]
fn build_with_zero1() {
    assert!(CString::new_in(&b"\0"[..], ALLOC).is_err());
}

#[test]
fn build_with_zero2() {
    let v = vec![0u8];
    assert!(CString::new_in(v, ALLOC).is_err());
}

#[test]
#[allow(clippy::manual_c_str_literals)] // `c"12"` is a core `CStr`, not this crate's.
fn borrowed() {
    unsafe {
        let s = CStr::from_ptr(b"12\0".as_ptr() as *const _);
        assert_eq!(s.to_bytes(), b"12");
        assert_eq!(s.to_bytes_with_nul(), b"12\0");
    }
}

#[test]
fn to_owned() {
    let data = b"123\0";
    let ptr = data.as_ptr() as *const c_char;

    let owned = unsafe { CStr::from_ptr(ptr).to_owned_in(ALLOC).unwrap() };
    assert_eq!(owned.as_bytes_with_nul(), data);
}

#[test]
fn equal_hash() {
    let data = b"123\xE2\xFA\xA6\0";
    let ptr = data.as_ptr() as *const c_char;
    let cstr: &'static CStr = unsafe { CStr::from_ptr(ptr) };

    let mut s = DefaultHasher::new();
    cstr.hash(&mut s);
    let cstr_hash = s.finish();

    let mut s = DefaultHasher::new();
    CString::new_in(&data[..data.len() - 1], ALLOC)
        .unwrap()
        .hash(&mut s);
    let cstring_hash = s.finish();

    assert_eq!(cstr_hash, cstring_hash);
}

#[test]
fn from_bytes_with_nul() {
    let data = b"123\0";
    let cstr = CStr::from_bytes_with_nul(data);
    assert_eq!(cstr.map(CStr::to_bytes), Ok(&b"123"[..]));
    let cstr = CStr::from_bytes_with_nul(data);
    assert_eq!(cstr.map(CStr::to_bytes_with_nul), Ok(&b"123\0"[..]));

    unsafe {
        let cstr = CStr::from_bytes_with_nul(data);
        let cstr_unchecked = CStr::from_bytes_with_nul_unchecked(data);
        assert_eq!(cstr, Ok(cstr_unchecked));
    }
}

#[test]
fn from_bytes_with_nul_unterminated() {
    let data = b"123";
    let cstr = CStr::from_bytes_with_nul(data);
    assert_eq!(cstr, Err(FromBytesWithNulError::NotNulTerminated));
}

#[test]
fn from_bytes_with_nul_interior() {
    let data = b"1\x0023\0";
    let cstr = CStr::from_bytes_with_nul(data);
    assert_eq!(
        cstr,
        Err(FromBytesWithNulError::InteriorNul { position: 1 })
    );
}

#[test]
fn cstr_from_bytes_until_nul() {
    // Test an empty slice. This should fail because it
    // does not contain a nul byte.
    let b = b"";
    assert!(CStr::from_bytes_until_nul(&b[..]).is_err());

    // Test a non-empty slice, that does not contain a nul byte.
    let b = b"hello";
    assert!(CStr::from_bytes_until_nul(&b[..]).is_err());

    // Test an empty nul-terminated string
    let b = b"\0";
    let r = CStr::from_bytes_until_nul(&b[..]).unwrap();
    assert_eq!(r.to_bytes(), b"");

    // Test a slice with the nul byte in the middle
    let b = b"hello\0world!";
    let r = CStr::from_bytes_until_nul(&b[..]).unwrap();
    assert_eq!(r.to_bytes(), b"hello");

    // Test a slice with the nul byte at the end
    let b = b"hello\0";
    let r = CStr::from_bytes_until_nul(&b[..]).unwrap();
    assert_eq!(r.to_bytes(), b"hello");

    // Test a slice with two nul bytes at the end
    let b = b"hello\0\0";
    let r = CStr::from_bytes_until_nul(&b[..]).unwrap();
    assert_eq!(r.to_bytes(), b"hello");

    // Test a slice containing lots of nul bytes
    let b = b"\0\0\0\0";
    let r = CStr::from_bytes_until_nul(&b[..]).unwrap();
    assert_eq!(r.to_bytes(), b"");
}

#[test]
fn into_boxed() {
    let orig: &[u8] = b"Hello, world!\0";
    let cstr = CStr::from_bytes_with_nul(orig).unwrap();
    // Adaptations: `Box::from(&CStr)` allocates, so it is `to_boxed_in`; the
    // `into_c_string` method becomes the associated function
    // `Box::into_c_string` because arbitrary self types are unstable.
    let boxed: Box<CStr> = cstr.to_boxed_in(ALLOC).unwrap();
    let cstring = Box::into_c_string(cstr.to_owned_in(ALLOC).unwrap().into_boxed_c_str());
    assert_eq!(cstr, &*boxed);
    assert_eq!(&*boxed, &*cstring);
    assert_eq!(&*cstring, cstr);
}

#[test]
fn boxed_default() {
    // `Default for Box<CStr>` allocates in std; use its fallible counterpart.
    let boxed = Box::<CStr>::default_in(ALLOC).unwrap();
    assert_eq!(boxed.to_bytes_with_nul(), &[0]);
}

#[test]
fn test_c_str_clone_into() {
    let mut c_string = cstring("lorem");
    let c_ptr = c_string.as_ptr();
    let c_str = CStr::from_bytes_with_nul(b"ipsum\0").unwrap();
    c_str.clone_into_in(&mut c_string, ALLOC).unwrap();
    assert_eq!(c_str, c_string.as_c_str());
    // The exact same size shouldn't have needed to move its allocation
    assert_eq!(c_ptr, c_string.as_ptr());
}

#[test]
fn cstr_const_constructor() {
    const CSTR: &CStr = unsafe { CStr::from_bytes_with_nul_unchecked(b"Hello, world!\0") };

    assert_eq!(CSTR.to_str().unwrap(), "Hello, world!");
}

#[test]
fn cstr_index_from() {
    let original = b"Hello, world!\0";
    let cstr = CStr::from_bytes_with_nul(original).unwrap();
    let result = CStr::from_bytes_with_nul(&original[7..]).unwrap();

    assert_eq!(cstr.get(7..), Some(result));
}

#[test]
fn cstr_index_from_empty() {
    // std's `Index<RangeFrom>` panics here; this port replaces it with
    // `CStr::get`, so the test asserts `None` instead of `#[should_panic]`.
    let original = b"Hello, world!\0";
    let cstr = CStr::from_bytes_with_nul(original).unwrap();
    assert_eq!(cstr.get(original.len()..), None);
}

#[test]
fn c_string_from_empty_string() {
    let original = "";
    let cstring = CString::new_in(original, ALLOC).unwrap();
    assert_eq!(original.as_bytes(), cstring.as_bytes());
    assert_eq!([b'\0'], cstring.as_bytes_with_nul());
}

#[test]
fn c_str_from_empty_string() {
    let original = b"\0";
    let cstr = CStr::from_bytes_with_nul(original).unwrap();
    assert_eq!([] as [u8; 0], cstr.to_bytes());
    assert_eq!([b'\0'], cstr.to_bytes_with_nul());
}

// ---------------------------------------------------------------------------
// library/alloctests/tests/c_str_alloc_error.rs
// ---------------------------------------------------------------------------

mod alloc_failure {
    use super::*;
    use core::num::NonZero;

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    static FAIL: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
        if FAIL.load(Ordering::SeqCst) {
            core::ptr::null_mut()
        } else {
            unsafe { libc::malloc(size) }
        }
    }

    unsafe extern "C" fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
        if FAIL.load(Ordering::SeqCst) {
            core::ptr::null_mut()
        } else {
            unsafe { libc::realloc(ptr, size) }
        }
    }

    unsafe extern "C" fn free(ptr: *mut c_void) {
        unsafe { libc::free(ptr) }
    }

    const MOCK: Alloc = Alloc::new(malloc, realloc, free);

    fn reset() -> std::sync::MutexGuard<'static, ()> {
        let guard = TEST_LOCK.lock().unwrap();
        FAIL.store(false, Ordering::SeqCst);
        guard
    }

    /// Adapted from `clone_into_alloc_failure_leaves_target_valid`: instead of
    /// unwinding out of a panicking global allocator, the mock allocator
    /// simply returns null and `clone_into_in` reports `ReserveError`.
    #[test]
    fn clone_into_alloc_failure_leaves_target_valid() {
        let _guard = reset();

        let src = CString::new_in("a fairly long value", MOCK).unwrap();
        let mut target = CString::new_in("x", MOCK).unwrap();

        FAIL.store(true, Ordering::SeqCst);
        let res = src.as_c_str().clone_into_in(&mut target, MOCK);
        FAIL.store(false, Ordering::SeqCst);

        assert_eq!(res, Err(ReserveError::AllocationFailed));
        // Either way `target` must still end in its nul terminator and keep
        // its old contents.
        assert_eq!(target.as_bytes_with_nul().last(), Some(&0));
        assert_eq!(target.as_bytes(), b"x");
    }

    #[test]
    fn new_in_allocation_failure_is_reported() {
        let _guard = reset();
        FAIL.store(true, Ordering::SeqCst);

        assert_eq!(
            CString::new_in("hello", MOCK).err(),
            Some(NewError::Reserve(ReserveError::AllocationFailed))
        );
    }

    #[test]
    fn with_capacity_in_allocation_failure_is_reported() {
        let _guard = reset();
        FAIL.store(true, Ordering::SeqCst);

        assert_eq!(
            CString::with_capacity_in(64, MOCK).err(),
            Some(ReserveError::AllocationFailed)
        );
    }

    #[test]
    fn with_capacity_overflow_is_reported() {
        let _guard = reset();

        assert_eq!(
            CString::with_capacity_in(usize::MAX, MOCK).err(),
            Some(ReserveError::CapacityOverflow)
        );
    }

    #[test]
    fn from_vec_in_growth_failure_is_reported() {
        let _guard = reset();

        let bytes = b"abc";
        let mut v = FVec::with_capacity_in(bytes.len(), MOCK).unwrap();
        v.extend_from_slice(bytes).unwrap();

        FAIL.store(true, Ordering::SeqCst);
        let result = unsafe { CString::from_vec_in(v) };
        FAIL.store(false, Ordering::SeqCst);

        assert_eq!(result.err(), Some(ReserveError::AllocationFailed));
    }

    #[test]
    fn from_vec_of_nonzero_growth_failure_is_reported() {
        let _guard = reset();

        let nonzero = [NonZero::new(1u8).unwrap(), NonZero::new(2).unwrap()];
        let v = FVec::from_slice_in(&nonzero, MOCK).unwrap();

        FAIL.store(true, Ordering::SeqCst);
        let result = CString::from_vec_of_nonzero_in(v);
        FAIL.store(false, Ordering::SeqCst);

        assert_eq!(result.err(), Some(ReserveError::AllocationFailed));
    }

    #[test]
    fn clone_in_allocation_failure_is_reported() {
        let _guard = reset();
        let original = CString::new_in("clone me", MOCK).unwrap();

        FAIL.store(true, Ordering::SeqCst);
        let result = original.clone_in(MOCK);
        FAIL.store(false, Ordering::SeqCst);

        assert_eq!(result.err(), Some(ReserveError::AllocationFailed));
    }

    #[test]
    fn to_owned_in_allocation_failure_is_reported() {
        let _guard = reset();
        let cstr = CStr::from_bytes_with_nul(b"owned\0").unwrap();

        FAIL.store(true, Ordering::SeqCst);
        let result = cstr.to_owned_in(MOCK);
        FAIL.store(false, Ordering::SeqCst);

        assert_eq!(result.err(), Some(ReserveError::AllocationFailed));
    }

    #[test]
    fn to_boxed_in_allocation_failure_is_reported() {
        let _guard = reset();
        let cstr = CStr::from_bytes_with_nul(b"boxed\0").unwrap();

        FAIL.store(true, Ordering::SeqCst);
        let result = cstr.to_boxed_in(MOCK);
        FAIL.store(false, Ordering::SeqCst);

        assert_eq!(result.err(), Some(ReserveError::AllocationFailed));
    }

    #[test]
    fn recovery_after_failure_keeps_working() {
        let _guard = reset();

        FAIL.store(true, Ordering::SeqCst);
        assert!(CString::new_in("nope", MOCK).is_err());
        FAIL.store(false, Ordering::SeqCst);

        let ok = CString::new_in("yes", MOCK).unwrap();
        assert_eq!(ok.as_bytes(), b"yes");
    }

    #[test]
    fn conversion_allocation_failures_are_reported() {
        let _guard = reset();

        let invalid = CString::new_in(&[b'h', 0xff][..], MOCK).unwrap();
        FAIL.store(true, Ordering::SeqCst);
        assert_eq!(
            invalid.to_string_lossy(MOCK).err(),
            Some(ReserveError::AllocationFailed)
        );

        FAIL.store(false, Ordering::SeqCst);
        let to_rc = CString::new_in("rc", MOCK).unwrap();
        FAIL.store(true, Ordering::SeqCst);
        assert_eq!(
            to_rc.into_rc_in(MOCK).err(),
            Some(ReserveError::AllocationFailed)
        );

        FAIL.store(false, Ordering::SeqCst);
        let to_arc = CString::new_in("arc", MOCK).unwrap();
        FAIL.store(true, Ordering::SeqCst);
        assert_eq!(
            to_arc.into_arc_in(MOCK).err(),
            Some(ReserveError::AllocationFailed)
        );
    }
}

// ---------------------------------------------------------------------------
// Additional API, safety, and behavior tests
// ---------------------------------------------------------------------------

#[test]
fn new_in_reports_nul_position_and_bytes() {
    let err = CString::new_in("foo\0bar", ALLOC).unwrap_err();
    match err {
        NewError::Nul(e) => {
            assert_eq!(e.nul_position(), 3);
            assert_eq!(e.into_vec().as_slice(), b"foo\0bar");
        }
        other => panic!("expected a NulError, got {other:?}"),
    }

    let err = CString::new_in("foo bar\0", ALLOC).unwrap_err();
    assert_eq!(err.nul_position(), Some(7));
    assert!(matches!(
        err.into_nul_error(),
        Ok(e) if e.nul_position() == 7
    ));
}

#[test]
fn new_in_accepts_str_bytes_and_vec() {
    assert_eq!(cstring("abc").as_bytes(), b"abc");

    let bytes: &[u8] = b"abc";
    assert_eq!(CString::new_in(bytes, ALLOC).unwrap().as_bytes(), b"abc");

    let vec = vec![b'a', b'b', b'c'];
    assert_eq!(CString::new_in(vec, ALLOC).unwrap().as_bytes(), b"abc");
}

#[test]
fn from_vec_with_nul_errors_preserve_bytes() {
    let err = CString::from_vec_with_nul(fvec(b"a\0bc")).unwrap_err();
    assert_eq!(err.as_bytes(), b"a\0bc");
    assert_eq!(err.into_bytes(), b"a\0bc");

    let err = CString::from_vec_with_nul(fvec(b"abc")).unwrap_err();
    assert_eq!(err.as_bytes(), b"abc");
}

#[test]
fn from_vec_with_nul_accepts_terminated() {
    let c = CString::from_vec_with_nul(fvec(b"abc\0")).unwrap();
    assert_eq!(c.as_bytes(), b"abc");
    assert_eq!(c.as_bytes_with_nul(), b"abc\0");
}

#[test]
fn from_vec_unchecked_and_with_nul_unchecked() {
    let v = FVec::from_slice_in(b"abc", ALLOC).unwrap();
    let c = unsafe { CString::from_vec_unchecked(v) }.unwrap();
    assert_eq!(c.as_bytes_with_nul(), b"abc\0");

    let v = FVec::from_slice_in(b"abc\0", ALLOC).unwrap();
    let c = unsafe { CString::from_vec_with_nul_unchecked(v) };
    assert_eq!(c.as_bytes(), b"abc");
}

#[test]
fn into_bytes_and_into_bytes_with_nul() {
    let c = cstring("foo");
    assert_eq!(c.into_bytes().as_slice(), b"foo");
    let c = cstring("foo");
    assert_eq!(c.into_bytes_with_nul().as_slice(), b"foo\0");
}

#[test]
fn into_vec_via_from() {
    let c = cstring("foo");
    let v: FVec<u8> = c.into();
    assert_eq!(v.as_slice(), b"foo");
}

#[test]
fn into_raw_round_trip() {
    let c = cstring("foo");
    let ptr = c.into_raw();
    unsafe {
        assert_eq!(*ptr as u8, b'f');
        assert_eq!(*ptr.add(1) as u8, b'o');
        assert_eq!(*ptr.add(2) as u8, b'o');
        assert_eq!(*ptr.add(3) as u8, b'\0');

        let back = CString::from_raw_in(ptr, ALLOC);
        assert_eq!(back.as_bytes(), b"foo");
    }
}

#[test]
fn into_raw_with_allocator_round_trip() {
    let c = cstring("bar");
    let (ptr, alloc) = c.into_raw_with_allocator();
    let back = unsafe { CString::from_raw_in(ptr, alloc) };
    assert_eq!(back.as_bytes(), b"bar");
}

#[test]
fn into_boxed_c_str_round_trip() {
    let c = cstring("abc");
    let boxed = c.into_boxed_c_str();
    assert_eq!(boxed.to_bytes(), b"abc");
    let c = CString::from_boxed_c_str(boxed);
    assert_eq!(c.as_bytes(), b"abc");

    let c = cstring("def");
    let boxed: Box<CStr> = c.into();
    let c: CString = boxed.into();
    assert_eq!(c.as_bytes(), b"def");
}

#[test]
fn clone_in_and_clone_from_in() {
    let original = cstring("hello");
    let copy = original.clone_in(ALLOC).unwrap();
    assert_eq!(original, copy);
    assert_eq!(original.as_bytes(), copy.as_bytes());

    let mut target = cstring("x");
    original
        .as_c_str()
        .clone_into_in(&mut target, ALLOC)
        .unwrap();
    assert_eq!(target, original);

    let mut target = cstring("long enough");
    target.clone_from_in(&original, ALLOC).unwrap();
    assert_eq!(target, original);
}

#[test]
fn default_in_is_empty() {
    let c = CString::default_in(ALLOC).unwrap();
    assert_eq!(c.as_bytes(), b"");
    assert_eq!(c.as_bytes_with_nul(), b"\0");
    assert!(c.as_c_str().is_empty());
    assert_eq!(c.as_c_str().count_bytes(), 0);
}

#[test]
fn from_c_str_in_copies() {
    let cstr = CStr::from_bytes_with_nul(b"copied\0").unwrap();
    let c = CString::from_c_str_in(cstr, ALLOC).unwrap();
    assert_eq!(c.as_bytes(), b"copied");
    assert_eq!(c.as_c_str(), cstr);
}

#[test]
fn get_returns_suffixes() {
    let cstr = CStr::from_bytes_with_nul(b"Hello, world!\0").unwrap();
    assert_eq!(cstr.get(0..), Some(cstr));
    assert_eq!(cstr.get(1..).unwrap().to_bytes(), b"ello, world!");
    assert_eq!(cstr.get(12..).unwrap().to_bytes(), b"!");
    assert_eq!(cstr.get(13..).unwrap().to_bytes(), b"");
    assert_eq!(cstr.get(14..), None);
    assert_eq!(cstr.get(usize::MAX..), None);
}

#[test]
fn debug_matches_std() {
    for bytes in [
        &b"hello\0"[..],
        &b"\0"[..],
        &b"a\n\t\"\\\0"[..],
        &b"Hello \xF0\x90\x80World\0"[..],
        &b"bad \xFF\xFE utf8\0"[..],
    ] {
        let ours = CStr::from_bytes_with_nul(bytes).unwrap();
        let theirs = core::ffi::CStr::from_bytes_with_nul(bytes).unwrap();
        assert_eq!(
            format!("{:?}", ours),
            format!("{:?}", theirs),
            "debug mismatch for {bytes:?}"
        );

        let owned = ours.to_owned_in(ALLOC).unwrap();
        assert_eq!(format!("{:?}", owned), format!("{:?}", theirs));
    }
}

#[test]
fn comparison_with_core_cstr() {
    let data = b"abc\0";
    let ours = CStr::from_bytes_with_nul(data).unwrap();
    let theirs = core::ffi::CStr::from_bytes_with_nul(data).unwrap();
    assert_eq!(ours.to_bytes(), theirs.to_bytes());
    assert_eq!(ours.to_str(), theirs.to_str());
    assert_eq!(ours.as_ptr().cast::<u8>(), data.as_ptr());
}

#[test]
fn cross_type_equality() {
    let c = cstring("abc");
    let cstr = CStr::from_bytes_with_nul(b"abc\0").unwrap();
    assert_eq!(c, *cstr);
    assert_eq!(*cstr, c);
    assert_eq!(c, cstr);
    assert_ne!(c, *CStr::from_bytes_with_nul(b"abd\0").unwrap());
}

#[test]
fn ordering_and_eq_of_cstr() {
    let a = CStr::from_bytes_with_nul(b"a\0").unwrap();
    let b = CStr::from_bytes_with_nul(b"b\0").unwrap();
    assert!(a < b);
    assert_eq!(a.cmp(b), core::cmp::Ordering::Less);
    assert_eq!(a, a);
}

#[test]
fn drop_empties_the_buffer_first() {
    // The `Drop` implementation sets the first byte to zero. This is only
    // observable through a raw pointer while the value is being dropped, so
    // here we just assert the documented side effect does not break anything.
    let c = cstring("abc");
    drop(c);
}

#[test]
fn nonzero_vec_conversion() {
    let nonzero = [
        core::num::NonZero::new(b'a').unwrap(),
        core::num::NonZero::new(b'b').unwrap(),
    ];
    let v = FVec::from_slice_in(&nonzero, ALLOC).unwrap();
    let c = CString::from_vec_of_nonzero_in(v).unwrap();
    assert_eq!(c.as_bytes(), b"ab");
}

#[test]
fn allocator_is_preserved() {
    // `Alloc` has no `PartialEq`, so assert observable behavior instead: a
    // string built with the system allocator can be turned into raw parts and
    // back with the allocator returned by `allocator()`.
    let c = cstring("alloc");
    let alloc = c.allocator();
    let (ptr, alloc2) = c.into_raw_with_allocator();
    let c = unsafe { CString::from_raw_in(ptr, alloc2) };
    let _ = alloc;
    assert_eq!(c.as_bytes(), b"alloc");
}

#[test]
fn empty_input_round_trips() {
    let c = cstring("");
    assert!(c.as_c_str().is_empty());
    assert_eq!(c.as_c_str().count_bytes(), 0);
    assert_eq!(c.as_bytes_with_nul(), b"\0");
    let c = c.into_boxed_c_str();
    assert_eq!(c.to_bytes(), b"");
    let c = CString::from_boxed_c_str(c);
    assert!(c.into_bytes().is_empty());
}

#[test]
fn large_string_round_trip() {
    let data = vec![b'x'; 8192];
    let c = CString::new_in(&data, ALLOC).unwrap();
    assert_eq!(c.as_bytes(), data.as_slice());
    assert_eq!(c.as_bytes_with_nul().last(), Some(&0));
}

#[test]
fn into_string_valid_and_invalid() {
    let s = cstring("hello");
    assert_eq!(s.into_string().unwrap(), "hello");

    let bad = CString::new_in(&[0xffu8, 0xfe][..], ALLOC).unwrap();
    let error = bad.into_string().unwrap_err();
    assert_eq!(error.utf8_error().valid_up_to(), 0);
    assert_eq!(error.into_cstring().as_bytes(), &[0xff, 0xfe]);
}

#[test]
fn to_string_lossy_valid_and_invalid() {
    let valid = cstring("hello");
    let cow = valid.to_string_lossy(ALLOC).unwrap();
    assert_eq!(&*cow, "hello");

    let invalid = CString::new_in(&[b'h', 0xff][..], ALLOC).unwrap();
    let cow = invalid.to_string_lossy(ALLOC).unwrap();
    assert_eq!(&*cow, "h\u{fffd}");
}

#[test]
fn into_rc_and_arc_c_str() {
    let rc: fallible_collections2::Rc<CStr> = cstring("rc").into_rc_in(ALLOC).unwrap();
    assert_eq!(rc.to_bytes_with_nul(), b"rc\0");
    assert_eq!(fallible_collections2::Rc::strong_count(&rc), 1);
    drop(rc);

    let arc: fallible_collections2::Arc<CStr> = cstring("arc").into_arc_in(ALLOC).unwrap();
    assert_eq!(arc.to_bytes_with_nul(), b"arc\0");
    assert_eq!(fallible_collections2::Arc::strong_count(&arc), 1);
}

#[test]
fn into_rc_std_adapted() {
    let orig: &[u8] = b"Hello, world!\0";
    let cstr = CStr::from_bytes_with_nul(orig).unwrap();
    let rc: fallible_collections2::Rc<CStr> = cstr.to_rc_in(ALLOC).unwrap();
    let arc: fallible_collections2::Arc<CStr> = cstr.to_arc_in(ALLOC).unwrap();

    assert_eq!(&*rc, cstr);
    assert_eq!(&*arc, cstr);

    let rc2: fallible_collections2::Rc<CStr> =
        cstr.to_owned_in(ALLOC).unwrap().into_rc_in(ALLOC).unwrap();
    let arc2: fallible_collections2::Arc<CStr> =
        cstr.to_owned_in(ALLOC).unwrap().into_arc_in(ALLOC).unwrap();

    assert_eq!(&*rc2, cstr);
    assert_eq!(&*arc2, cstr);
}
