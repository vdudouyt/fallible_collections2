//! Ported and adapted from rust-lang/rust 1.99.0
//! (`library/std/src/ffi/os_str/tests.rs`), dual-licensed MIT OR Apache-2.0.
//!
//! Unix (`bytes` backend) tests are enabled. Windows/WTF-8 tests, `Rc`/`Arc`
//! conversions, `Default for OsString`, and the unstable `slice::Join`
//! implementation are documented in `tests/path_EXCLUSIONS.md`.

use fallible_collections2::{Alloc, Box, OsStr, OsString, ReserveError, Vec as FVec};

fn os(s: &str) -> OsString {
    OsString::from_str_in(s, Alloc::SYSTEM).unwrap()
}

fn osstr(bytes: &[u8]) -> &OsStr {
    unsafe { OsStr::from_encoded_bytes_unchecked(bytes) }
}

fn os_from_bytes(bytes: &[u8]) -> OsString {
    unsafe {
        OsString::from_encoded_bytes_unchecked(FVec::from_slice_in(bytes, Alloc::SYSTEM).unwrap())
    }
}

#[test]
fn test_os_string_with_capacity() {
    let os_string = OsString::with_capacity_in(0, Alloc::SYSTEM).unwrap();
    assert_eq!(0, os_string.capacity());

    let os_string = OsString::with_capacity_in(10, Alloc::SYSTEM).unwrap();
    assert_eq!(10, os_string.capacity());

    let mut os_string = OsString::with_capacity_in(0, Alloc::SYSTEM).unwrap();
    os_string.push("abc").unwrap();
    assert!(os_string.capacity() >= 3);
}

#[test]
fn test_os_string_clear() {
    let mut os_string = os("abc");
    assert_eq!(3, os_string.len());

    os_string.clear();
    assert_eq!(&os_string, "");
    assert_eq!(0, os_string.len());
}

#[test]
fn test_os_string_capacity() {
    let os_string = OsString::with_capacity_in(0, Alloc::SYSTEM).unwrap();
    assert_eq!(0, os_string.capacity());

    let os_string = OsString::with_capacity_in(10, Alloc::SYSTEM).unwrap();
    assert_eq!(10, os_string.capacity());

    let mut os_string = OsString::with_capacity_in(0, Alloc::SYSTEM).unwrap();
    os_string.push("abc").unwrap();
    assert!(os_string.capacity() >= 3);
}

#[test]
fn test_os_string_reserve() {
    let mut os_string = OsString::new_in(Alloc::SYSTEM);
    assert_eq!(os_string.capacity(), 0);

    os_string.reserve(2).unwrap();
    assert!(os_string.capacity() >= 2);

    for _ in 0..16 {
        os_string.push("a").unwrap();
    }

    assert!(os_string.capacity() >= 16);
    os_string.reserve(16).unwrap();
    assert!(os_string.capacity() >= 32);

    os_string.push("a").unwrap();

    os_string.reserve(16).unwrap();
    assert!(os_string.capacity() >= 33)
}

#[test]
fn test_os_string_reserve_exact() {
    let mut os_string = OsString::new_in(Alloc::SYSTEM);
    assert_eq!(os_string.capacity(), 0);

    os_string.reserve_exact(2).unwrap();
    assert!(os_string.capacity() >= 2);

    for _ in 0..16 {
        os_string.push("a").unwrap();
    }

    assert!(os_string.capacity() >= 16);
    os_string.reserve_exact(16).unwrap();
    assert!(os_string.capacity() >= 32);

    os_string.push("a").unwrap();

    os_string.reserve_exact(16).unwrap();
    assert!(os_string.capacity() >= 33)
}

#[test]
fn test_os_str_is_empty() {
    let mut os_string = OsString::new_in(Alloc::SYSTEM);
    assert!(os_string.is_empty());

    os_string.push("abc").unwrap();
    assert!(!os_string.is_empty());

    os_string.clear();
    assert!(os_string.is_empty());
}

#[test]
fn test_os_str_len() {
    let mut os_string = OsString::new_in(Alloc::SYSTEM);
    assert_eq!(0, os_string.len());

    os_string.push("abc").unwrap();
    assert_eq!(3, os_string.len());

    os_string.clear();
    assert_eq!(0, os_string.len());
}

#[test]
fn test_os_str_default() {
    let os_str: &OsStr = Default::default();
    assert_eq!("", os_str);
}

#[test]
fn into_boxed() {
    let orig = "Hello, world!";
    let os_str = OsStr::new(orig);
    let boxed: Box<OsStr> = os_str
        .to_os_string_in(Alloc::SYSTEM)
        .unwrap()
        .into_boxed_os_str()
        .unwrap();
    let os_string = OsStr::into_os_string(boxed);
    assert_eq!(os_str, &*os_string);
    assert_eq!(&*os_string, os_str);
}

#[test]
fn boxed_default() {
    let boxed = <Box<OsStr>>::default();
    assert!(boxed.is_empty());
}

#[test]
fn test_os_str_clone_into() {
    let mut os_string = OsString::with_capacity_in(123, Alloc::SYSTEM).unwrap();
    os_string.push("hello").unwrap();
    let os_str = OsStr::new("bonjour");
    os_string.clone_from_in(os_str).unwrap();
    assert_eq!(os_str, os_string);
    assert!(os_string.capacity() >= 123);
}

#[test]
fn slice_encoded_bytes() {
    let os_str = OsStr::new("123θგ🦀");
    let digits = os_str.slice_encoded_bytes(..3).unwrap();
    assert_eq!(digits, "123");
    let three = os_str.slice_encoded_bytes(2..3).unwrap();
    assert_eq!(three, "3");
    let theta = os_str.slice_encoded_bytes(3..5).unwrap();
    assert_eq!(theta, "θ");
    let gani = os_str.slice_encoded_bytes(5..8).unwrap();
    assert_eq!(gani, "გ");
    let crab = os_str.slice_encoded_bytes(8..).unwrap();
    assert_eq!(crab, "🦀");
}

#[test]
fn slice_out_of_bounds() {
    let crab = OsStr::new("🦀");
    assert!(crab.slice_encoded_bytes(..5).is_none());
}

#[test]
fn slice_mid_char() {
    let crab = OsStr::new("🦀");
    assert!(crab.slice_encoded_bytes(..2).is_none());
}

#[test]
fn slice_invalid_data() {
    let os_string = osstr(b"\xFF\xFF");
    assert!(os_string.slice_encoded_bytes(1..).is_none());
}

#[test]
fn slice_partial_utf8() {
    let part_crab = osstr(&"🦀".as_bytes()[..3]);
    let mut os_string = os_from_bytes(&[0xFF]);
    os_string.push(part_crab).unwrap();
    assert!(os_string.slice_encoded_bytes(1..).is_none());
}

#[test]
fn slice_invalid_edge() {
    let os_string = osstr(b"a\xFFa");
    assert_eq!(os_string.slice_encoded_bytes(..1).unwrap(), "a");
    assert_eq!(os_string.slice_encoded_bytes(1..).unwrap(), osstr(b"\xFFa"));
    assert_eq!(os_string.slice_encoded_bytes(..2).unwrap(), osstr(b"a\xFF"));
    assert_eq!(os_string.slice_encoded_bytes(2..).unwrap(), "a");

    let os_string = osstr(&"abc🦀".as_bytes()[..6]);
    assert_eq!(os_string.slice_encoded_bytes(..3).unwrap(), "abc");
    assert_eq!(
        os_string.slice_encoded_bytes(3..).unwrap(),
        osstr(b"\xF0\x9F\xA6")
    );

    let mut os_string = os_from_bytes(&[0xFF]);
    os_string.push("🦀").unwrap();
    assert_eq!(os_string.slice_encoded_bytes(..1).unwrap(), osstr(b"\xFF"));
    assert_eq!(os_string.slice_encoded_bytes(1..).unwrap(), "🦀");
}

#[test]
fn os_str_slice_at() {
    #[track_caller]
    fn slice_at_ok(input: &OsStr, index: usize, expected: (&str, &str)) {
        let expected = (OsStr::new(expected.0), OsStr::new(expected.1));
        assert_eq!(input.split_at(index), Some(expected));
        assert_eq!(input.split_at_checked(index), Some(expected));
    }

    let os_str = OsStr::new("123გ🦀4");
    slice_at_ok(os_str, 0, ("", "123გ🦀4"));
    slice_at_ok(os_str, 1, ("1", "23გ🦀4"));
    slice_at_ok(os_str, 2, ("12", "3გ🦀4"));
    slice_at_ok(os_str, 3, ("123", "გ🦀4"));
    slice_at_ok(os_str, 6, ("123გ", "🦀4"));
    slice_at_ok(os_str, 10, ("123გ🦀", "4"));
    slice_at_ok(os_str, 11, ("123გ🦀4", ""));

    assert!(os_str.split_at_checked(4).is_none());
    assert!(os_str.split_at_checked(5).is_none());
    assert!(os_str.split_at_checked(7).is_none());
    assert!(os_str.split_at_checked(8).is_none());
    assert!(os_str.split_at_checked(9).is_none());
    assert!(os_str.split_at_checked(12).is_none());
}

#[test]
fn os_str_slice_at_out_of_bounds() {
    let crab = OsStr::new("🦀");
    assert!(crab.split_at(5).is_none());
}

#[test]
fn os_str_slice_at_mid_char() {
    let crab = OsStr::new("🦀");
    assert!(crab.split_at(2).is_none());
}

#[test]
fn os_str_slice_at_unix() {
    let broken_utf8 = osstr(&"🦀".as_bytes()[..3]);
    let invalid = osstr(b"\xFF");

    let mut os_string = invalid.to_os_string_in(Alloc::SYSTEM).unwrap();
    os_string.push(broken_utf8).unwrap();
    assert_eq!(os_string.split_at_checked(1), None);

    let os_string = osstr(b"a\xFFa");
    assert_eq!(
        os_string.split_at_checked(1),
        Some(("a".as_ref(), osstr(b"\xFFa")))
    );
    assert_eq!(
        os_string.split_at_checked(2),
        Some((osstr(b"a\xFF"), "a".as_ref()))
    );

    let os_string = osstr(&"abc🦀".as_bytes()[..6]);
    assert_eq!(
        os_string.split_at_checked(3),
        Some(("abc".as_ref(), osstr(b"\xF0\x9F\xA6")))
    );

    let mut os_string = invalid.to_os_string_in(Alloc::SYSTEM).unwrap();
    os_string.push("🦀").unwrap();
    assert_eq!(
        os_string.split_at_checked(1),
        Some((invalid, "🦀".as_ref()))
    );
}

#[test]
fn debug() {
    let s = "'single quotes'";
    assert_eq!(format!("{:?}", OsStr::new(s)), format!("{:?}", s));
}

#[test]
fn slice_debug_output() {
    let input = osstr(b"\xF0hello,\tworld");
    let expected = r#""\xF0hello,\tworld""#;
    assert_eq!(format!("{input:?}"), expected);
}

#[test]
fn display_invalid_utf8() {
    assert_eq!(
        format!("{}", osstr(b"Hello\xC0\x80 There\xE6\x83 Goodbye")),
        "Hello\u{FFFD}\u{FFFD} There\u{FFFD} Goodbye"
    );
}

#[test]
fn display_lossy() {
    assert_eq!(format!("{}", OsStr::new("hello")), "hello");
    assert_eq!(format!("{:>7}", OsStr::new("hello")), "  hello");
    assert_eq!(format!("{:<7}", OsStr::new("hello")), "hello  ");
    assert_eq!(format!("{:#^7}", OsStr::new("hi")), "##hi###");
}

#[test]
fn ascii_helpers() {
    let mut s = os("Grüße, Jürgen ❤");
    s.make_ascii_lowercase();
    assert_eq!(s.as_os_str(), OsStr::new("grüße, jürgen ❤"));
    s.make_ascii_uppercase();
    assert_eq!(s.as_os_str(), OsStr::new("GRüßE, JüRGEN ❤"));

    let lower = s.as_os_str().to_ascii_lowercase_in(Alloc::SYSTEM).unwrap();
    assert_eq!(lower.as_os_str(), OsStr::new("grüße, jürgen ❤"));
    let upper = lower
        .as_os_str()
        .to_ascii_uppercase_in(Alloc::SYSTEM)
        .unwrap();
    assert_eq!(upper.as_os_str(), OsStr::new("GRüßE, JüRGEN ❤"));

    assert!(OsStr::new("hello!\n").is_ascii());
    assert!(!OsStr::new("Grüße").is_ascii());
}

//////////////////////////////////////////////////////////////////////////////
// Allocation-failure tests
//////////////////////////////////////////////////////////////////////////////

use core::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};

static TEST_LOCK: Mutex<()> = Mutex::new(());
static FAIL_NEXT: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static FREES: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn mock_malloc(size: usize) -> *mut c_void {
    ALLOCS.fetch_add(1, AtomicOrdering::SeqCst);
    if FAIL_NEXT.load(AtomicOrdering::SeqCst) {
        core::ptr::null_mut()
    } else {
        unsafe { libc::malloc(size) }
    }
}

unsafe extern "C" fn mock_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    if FAIL_NEXT.load(AtomicOrdering::SeqCst) {
        core::ptr::null_mut()
    } else {
        unsafe { libc::realloc(ptr, size) }
    }
}

unsafe extern "C" fn mock_free(ptr: *mut c_void) {
    FREES.fetch_add(1, AtomicOrdering::SeqCst);
    unsafe { libc::free(ptr) }
}

const MOCK: Alloc = Alloc::new(mock_malloc, mock_realloc, mock_free);

fn reset() -> std::sync::MutexGuard<'static, ()> {
    let guard = TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    ALLOCS.store(0, AtomicOrdering::SeqCst);
    FREES.store(0, AtomicOrdering::SeqCst);
    FAIL_NEXT.store(false, AtomicOrdering::SeqCst);
    guard
}

#[test]
fn os_string_with_capacity_failure() {
    let _guard = reset();
    FAIL_NEXT.store(true, AtomicOrdering::SeqCst);
    assert_eq!(
        OsString::with_capacity_in(16, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );

    FAIL_NEXT.store(false, AtomicOrdering::SeqCst);
    let mut s = OsString::with_capacity_in(16, MOCK).unwrap();
    s.push("abc").unwrap();
    assert_eq!(s.as_os_str(), OsStr::new("abc"));
}

#[test]
fn os_string_capacity_overflow() {
    let _guard = reset();
    assert_eq!(
        OsString::with_capacity_in(usize::MAX, MOCK).err(),
        Some(ReserveError::CapacityOverflow)
    );
    assert_eq!(ALLOCS.load(AtomicOrdering::SeqCst), 0);
}

#[test]
fn os_string_push_failure_leaves_state_unchanged() {
    let _guard = reset();
    let mut s = OsString::with_capacity_in(3, MOCK).unwrap();
    s.push("foo").unwrap();
    let cap = s.capacity();

    FAIL_NEXT.store(true, AtomicOrdering::SeqCst);
    assert_eq!(s.push("bar"), Err(ReserveError::AllocationFailed));
    assert_eq!(s.as_os_str(), OsStr::new("foo"));
    assert_eq!(s.capacity(), cap);

    FAIL_NEXT.store(false, AtomicOrdering::SeqCst);
    s.push("bar").unwrap();
    assert_eq!(s.as_os_str(), OsStr::new("foobar"));
}

#[test]
fn os_string_clone_and_boxed_failure() {
    let _guard = reset();
    let s = os("hello");
    FAIL_NEXT.store(true, AtomicOrdering::SeqCst);
    assert_eq!(s.clone_in(MOCK).err(), Some(ReserveError::AllocationFailed));
    assert_eq!(
        s.as_os_str().to_os_string_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );

    // Shrinking into a box may need to reallocate.
    FAIL_NEXT.store(false, AtomicOrdering::SeqCst);
    let mut big = OsString::with_capacity_in(64, MOCK).unwrap();
    big.push("hello").unwrap();
    FAIL_NEXT.store(true, AtomicOrdering::SeqCst);
    assert_eq!(
        big.into_boxed_os_str().err(),
        Some(ReserveError::AllocationFailed)
    );
}

#[test]
fn os_string_to_string_lossy_and_into_string() {
    let valid = os("hello");
    let cow = valid.to_string_lossy(Alloc::SYSTEM).unwrap();
    assert_eq!(&*cow, "hello");
    assert_eq!(valid.into_string().unwrap(), "hello");

    let invalid = os_from_bytes(b"h\xff");
    let cow = invalid.to_string_lossy(Alloc::SYSTEM).unwrap();
    assert_eq!(&*cow, "h\u{fffd}");
    let invalid = os_from_bytes(b"h\xff");
    let returned = invalid.into_string().unwrap_err();
    assert_eq!(returned.as_encoded_bytes(), b"h\xff");
}
