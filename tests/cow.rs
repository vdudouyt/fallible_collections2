//! Ported and adapted from rust-lang/rust 1.99.0
//! (`library/alloctests/tests/borrow.rs`, `library/alloctests/tests/cow_str.rs`,
//! plus the `Cow` cases from `library/alloctests/tests/str.rs` and
//! `library/alloctests/tests/vec.rs`), dual-licensed MIT OR Apache-2.0.
//!
//! Adaptations:
//! * `ToOwned`, `Clone`, and `From<Cow>` for owned collections are allocating
//!   traits and are not implemented. They are exercised through
//!   [`FallibleToOwned`], [`Cow::to_mut_in`], [`Cow::into_owned_in`],
//!   [`Cow::clone_in`], and [`Cow::clone_from_in`].
//! * `Add`/`AddAssign` allocate, so the `Cow<str>` concatenation tests use
//!   [`Cow::add_in`], [`Cow::add_cow_in`], [`Cow::add_assign_in`], and
//!   [`Cow::add_assign_cow_in`].
//! * Tests that convert `Cow` into `Box`/`Rc`/`Arc` use the crate's fallible
//!   constructors after `into_owned_in`. `Rc`/`Arc<CStr>`, `Rc`/`Arc<OsStr>`,
//!   and `Rc`/`Arc<Path>` are not supported by this port.
//!
//! Every exclusion/adaptation is listed in `tests/cow_EXCLUSIONS.md`.

use core::borrow::Borrow;
use core::ffi::c_void;
use core::hash::{Hash, Hasher};
use std::collections::hash_map::DefaultHasher;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use fallible_collections2::{
    Alloc, Arc, Box, CStr, CString, Cow, FallibleToOwned, OsStr, OsString, Path, PathBuf, Rc,
    ReserveError, String, Vec,
};

const A: Alloc = Alloc::SYSTEM;

fn s(x: &str) -> String {
    String::from_str_in(x, A).unwrap()
}

fn ints(x: &[i32]) -> Vec<i32> {
    Vec::from_slice_in(x, A).unwrap()
}

fn c_string(x: &[u8]) -> CString {
    CString::new_in(x, A).unwrap()
}

fn os_string(x: &str) -> OsString {
    OsString::from_str_in(x, A).unwrap()
}

fn path_buf(x: &str) -> PathBuf {
    PathBuf::from_str_in(x, A).unwrap()
}

fn hash_of<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

// ---------------------------------------------------------------------------
// Ported from alloctests/tests/borrow.rs
// ---------------------------------------------------------------------------

fn cow_to_box_slice(cow: Cow<'_, [i32]>, alloc: Alloc) -> Result<Box<[i32]>, ReserveError> {
    match cow {
        Cow::Borrowed(slice) => Box::from_slice_in(slice, alloc),
        Cow::Owned(vec) => vec.into_boxed_slice(),
    }
}

fn cow_to_rc_slice(cow: Cow<'_, [i32]>, alloc: Alloc) -> Result<Rc<[i32]>, ReserveError> {
    match cow {
        Cow::Borrowed(slice) => Rc::from_slice_in(slice, alloc),
        Cow::Owned(vec) => Rc::from_vec_in(vec, alloc),
    }
}

fn cow_to_arc_slice(cow: Cow<'_, [i32]>, alloc: Alloc) -> Result<Arc<[i32]>, ReserveError> {
    match cow {
        Cow::Borrowed(slice) => Arc::from_slice_in(slice, alloc),
        Cow::Owned(vec) => Arc::from_vec_in(vec, alloc),
    }
}

fn cow_to_box_str(cow: Cow<'_, str>, alloc: Alloc) -> Result<Box<str>, ReserveError> {
    match cow {
        Cow::Borrowed(text) => Box::from_str_in(text, alloc),
        Cow::Owned(string) => string.into_boxed_str(),
    }
}

fn cow_to_rc_str(cow: Cow<'_, str>, alloc: Alloc) -> Result<Rc<str>, ReserveError> {
    match cow {
        Cow::Borrowed(text) => Rc::from_str_in(text, alloc),
        Cow::Owned(string) => Rc::from_str_in(string.as_str(), alloc),
    }
}

fn cow_to_arc_str(cow: Cow<'_, str>, alloc: Alloc) -> Result<Arc<str>, ReserveError> {
    match cow {
        Cow::Borrowed(text) => Arc::from_str_in(text, alloc),
        Cow::Owned(string) => Arc::from_str_in(string.as_str(), alloc),
    }
}

#[test]
fn test_from_cow_slice() {
    let slice: &[i32] = &[1, 2, 3];
    let owned = ints(slice);

    let borrowed_cow: Cow<'_, [i32]> = Cow::Borrowed(slice);
    let owned_cow: Cow<'_, [i32]> = Cow::Owned(owned.clone_in(A).unwrap());

    assert_eq!(
        cow_to_box_slice(borrowed_cow.clone_in(A).unwrap(), A)
            .unwrap()
            .as_ref(),
        slice
    );
    assert_eq!(
        cow_to_box_slice(owned_cow.clone_in(A).unwrap(), A)
            .unwrap()
            .as_ref(),
        slice
    );
    assert_eq!(
        cow_to_rc_slice(borrowed_cow.clone_in(A).unwrap(), A)
            .unwrap()
            .as_ref(),
        slice
    );
    assert_eq!(
        cow_to_rc_slice(owned_cow.clone_in(A).unwrap(), A)
            .unwrap()
            .as_ref(),
        slice
    );
    assert_eq!(
        cow_to_arc_slice(borrowed_cow.clone_in(A).unwrap(), A)
            .unwrap()
            .as_ref(),
        slice
    );
    assert_eq!(
        cow_to_arc_slice(owned_cow.clone_in(A).unwrap(), A)
            .unwrap()
            .as_ref(),
        slice
    );
}

#[test]
fn test_from_cow_str() {
    let text = "hello";
    let owned = s(text);

    let borrowed_cow: Cow<'_, str> = Cow::Borrowed(text);
    let owned_cow: Cow<'_, str> = Cow::Owned(owned.clone_in(A).unwrap());

    assert_eq!(
        &*cow_to_box_str(borrowed_cow.clone_in(A).unwrap(), A).unwrap(),
        text
    );
    assert_eq!(
        &*cow_to_box_str(owned_cow.clone_in(A).unwrap(), A).unwrap(),
        text
    );
    assert_eq!(
        &*cow_to_rc_str(borrowed_cow.clone_in(A).unwrap(), A).unwrap(),
        text
    );
    assert_eq!(
        &*cow_to_rc_str(owned_cow.clone_in(A).unwrap(), A).unwrap(),
        text
    );
    assert_eq!(
        &*cow_to_arc_str(borrowed_cow.clone_in(A).unwrap(), A).unwrap(),
        text
    );
    assert_eq!(
        &*cow_to_arc_str(owned_cow.clone_in(A).unwrap(), A).unwrap(),
        text
    );
}

#[test]
fn test_from_cow_c_str() {
    let c_str = CStr::from_bytes_with_nul(b"hello\0").unwrap();
    let owned = c_string(b"hello");

    let borrowed_cow: Cow<'_, CStr> = Cow::Borrowed(c_str);
    let owned_cow: Cow<'_, CStr> = Cow::Owned(owned.clone_in(A).unwrap());

    let boxed_borrowed = borrowed_cow
        .clone_in(A)
        .unwrap()
        .into_owned_in(A)
        .unwrap()
        .into_boxed_c_str();
    let boxed_owned = owned_cow
        .clone_in(A)
        .unwrap()
        .into_owned_in(A)
        .unwrap()
        .into_boxed_c_str();
    assert_eq!(boxed_borrowed.as_ref(), c_str);
    assert_eq!(boxed_owned.as_ref(), c_str);
}

#[test]
fn test_from_cow_os_str() {
    let os_str = OsStr::new("hello");
    let owned = os_string("hello");

    let borrowed_cow: Cow<'_, OsStr> = Cow::Borrowed(os_str);
    let owned_cow: Cow<'_, OsStr> = Cow::Owned(owned.clone_in(A).unwrap());

    let boxed_borrowed = borrowed_cow
        .clone_in(A)
        .unwrap()
        .into_owned_in(A)
        .unwrap()
        .into_boxed_os_str()
        .unwrap();
    let boxed_owned = owned_cow
        .clone_in(A)
        .unwrap()
        .into_owned_in(A)
        .unwrap()
        .into_boxed_os_str()
        .unwrap();
    assert_eq!(boxed_borrowed.as_ref(), os_str);
    assert_eq!(boxed_owned.as_ref(), os_str);
}

#[test]
fn test_from_cow_path() {
    let path = Path::new("hello");
    let owned = path_buf("hello");

    let borrowed_cow: Cow<'_, Path> = Cow::Borrowed(path);
    let owned_cow: Cow<'_, Path> = Cow::Owned(owned.clone_in(A).unwrap());

    let boxed_borrowed = borrowed_cow
        .clone_in(A)
        .unwrap()
        .into_owned_in(A)
        .unwrap()
        .into_boxed_path()
        .unwrap();
    let boxed_owned = owned_cow
        .clone_in(A)
        .unwrap()
        .into_owned_in(A)
        .unwrap()
        .into_boxed_path()
        .unwrap();
    assert_eq!(boxed_borrowed.as_ref(), path);
    assert_eq!(boxed_owned.as_ref(), path);
}

#[test]
fn cow_const() {
    // Test that the methods of `Cow` are usable in a const context.
    const COW: Cow<'_, str> = Cow::Borrowed("moo");

    const IS_BORROWED: bool = Cow::is_borrowed(&COW);
    assert!(IS_BORROWED);

    const IS_OWNED: bool = Cow::is_owned(&COW);
    assert!(!IS_OWNED);
}

// ---------------------------------------------------------------------------
// Ported from alloctests/tests/cow_str.rs
// ---------------------------------------------------------------------------

#[test]
fn check_cow_add_cow() {
    let borrowed1: Cow<'_, str> = Cow::Borrowed("Hello, ");
    let borrowed2: Cow<'_, str> = Cow::Borrowed("World!");
    let borrow_empty: Cow<'_, str> = Cow::Borrowed("");

    let owned1: Cow<'_, str> = Cow::Owned(s("Hi, "));
    let owned2: Cow<'_, str> = Cow::Owned(s("Rustaceans!"));
    let owned_empty: Cow<'_, str> = Cow::Owned(String::new_in(A));

    assert_eq!(
        borrowed1
            .clone_in(A)
            .unwrap()
            .add_cow_in(borrowed2.clone_in(A).unwrap(), A)
            .unwrap()
            .as_str(),
        "Hello, World!"
    );
    assert_eq!(
        borrowed1
            .clone_in(A)
            .unwrap()
            .add_cow_in(owned2.clone_in(A).unwrap(), A)
            .unwrap()
            .as_str(),
        "Hello, Rustaceans!"
    );
    assert_eq!(
        owned1
            .clone_in(A)
            .unwrap()
            .add_cow_in(borrowed2.clone_in(A).unwrap(), A)
            .unwrap()
            .as_str(),
        "Hi, World!"
    );
    assert_eq!(
        owned1
            .clone_in(A)
            .unwrap()
            .add_cow_in(owned2.clone_in(A).unwrap(), A)
            .unwrap()
            .as_str(),
        "Hi, Rustaceans!"
    );

    assert!(matches!(
        borrowed1
            .clone_in(A)
            .unwrap()
            .add_cow_in(borrow_empty.clone_in(A).unwrap(), A)
            .unwrap(),
        Cow::Borrowed(_)
    ));
    assert!(matches!(
        borrow_empty
            .clone_in(A)
            .unwrap()
            .add_cow_in(borrowed1.clone_in(A).unwrap(), A)
            .unwrap(),
        Cow::Borrowed(_)
    ));
    assert!(matches!(
        borrowed1
            .clone_in(A)
            .unwrap()
            .add_cow_in(owned_empty.clone_in(A).unwrap(), A)
            .unwrap(),
        Cow::Borrowed(_)
    ));
    assert!(matches!(
        owned_empty
            .clone_in(A)
            .unwrap()
            .add_cow_in(borrowed1.clone_in(A).unwrap(), A)
            .unwrap(),
        Cow::Borrowed(_)
    ));
}

#[test]
fn check_cow_add_str() {
    let borrowed: Cow<'_, str> = Cow::Borrowed("Hello, ");
    let borrow_empty: Cow<'_, str> = Cow::Borrowed("");

    let owned: Cow<'_, str> = Cow::Owned(s("Hi, "));
    let owned_empty: Cow<'_, str> = Cow::Owned(String::new_in(A));

    assert_eq!(
        borrowed
            .clone_in(A)
            .unwrap()
            .add_in("World!", A)
            .unwrap()
            .as_str(),
        "Hello, World!"
    );
    assert_eq!(
        owned
            .clone_in(A)
            .unwrap()
            .add_in("World!", A)
            .unwrap()
            .as_str(),
        "Hi, World!"
    );

    assert!(matches!(
        borrowed.clone_in(A).unwrap().add_in("", A).unwrap(),
        Cow::Borrowed(_)
    ));
    assert!(matches!(
        borrow_empty
            .clone_in(A)
            .unwrap()
            .add_in("Hello, ", A)
            .unwrap(),
        Cow::Borrowed(_)
    ));
    assert!(matches!(
        owned_empty
            .clone_in(A)
            .unwrap()
            .add_in("Hello, ", A)
            .unwrap(),
        Cow::Borrowed(_)
    ));
}

#[test]
fn check_cow_add_assign_cow() {
    let mut borrowed1: Cow<'_, str> = Cow::Borrowed("Hello, ");
    let borrowed2: Cow<'_, str> = Cow::Borrowed("World!");
    let borrow_empty: Cow<'_, str> = Cow::Borrowed("");

    let mut owned1: Cow<'_, str> = Cow::Owned(s("Hi, "));
    let owned2: Cow<'_, str> = Cow::Owned(s("Rustaceans!"));
    let owned_empty: Cow<'_, str> = Cow::Owned(String::new_in(A));

    let mut value = borrowed1.clone_in(A).unwrap();
    value
        .add_assign_cow_in(borrow_empty.clone_in(A).unwrap(), A)
        .unwrap();
    assert_eq!(value.as_str(), "Hello, ");
    assert!(matches!(value, Cow::Borrowed(_)));

    let mut value = borrow_empty.clone_in(A).unwrap();
    value
        .add_assign_cow_in(borrowed1.clone_in(A).unwrap(), A)
        .unwrap();
    assert_eq!(value.as_str(), "Hello, ");
    assert!(matches!(value, Cow::Borrowed(_)));

    let mut value = borrowed1.clone_in(A).unwrap();
    value
        .add_assign_cow_in(owned_empty.clone_in(A).unwrap(), A)
        .unwrap();
    assert_eq!(value.as_str(), "Hello, ");
    assert!(matches!(value, Cow::Borrowed(_)));

    let mut value = owned_empty.clone_in(A).unwrap();
    value
        .add_assign_cow_in(borrowed1.clone_in(A).unwrap(), A)
        .unwrap();
    assert_eq!(value.as_str(), "Hello, ");
    assert!(matches!(value, Cow::Borrowed(_)));

    owned1
        .add_assign_cow_in(borrowed2.clone_in(A).unwrap(), A)
        .unwrap();
    borrowed1
        .add_assign_cow_in(owned2.clone_in(A).unwrap(), A)
        .unwrap();

    assert_eq!(owned1.as_str(), "Hi, World!");
    assert_eq!(borrowed1.as_str(), "Hello, Rustaceans!");
}

#[test]
fn check_cow_add_assign_str() {
    let mut borrowed: Cow<'_, str> = Cow::Borrowed("Hello, ");
    let borrow_empty: Cow<'_, str> = Cow::Borrowed("");

    let mut owned: Cow<'_, str> = Cow::Owned(s("Hi, "));
    let owned_empty: Cow<'_, str> = Cow::Owned(String::new_in(A));

    let mut value = borrowed.clone_in(A).unwrap();
    value.add_assign_in("", A).unwrap();
    assert_eq!(value.as_str(), "Hello, ");
    assert!(matches!(value, Cow::Borrowed(_)));

    let mut value = borrow_empty.clone_in(A).unwrap();
    value.add_assign_in("World!", A).unwrap();
    assert_eq!(value.as_str(), "World!");
    assert!(matches!(value, Cow::Borrowed(_)));

    let mut value = owned_empty.clone_in(A).unwrap();
    value.add_assign_in("World!", A).unwrap();
    assert_eq!(value.as_str(), "World!");
    assert!(matches!(value, Cow::Borrowed(_)));

    owned.add_assign_in("World!", A).unwrap();
    borrowed.add_assign_in("World!", A).unwrap();

    assert_eq!(owned.as_str(), "Hi, World!");
    assert_eq!(borrowed.as_str(), "Hello, World!");
}

#[test]
fn check_cow_clone_from() {
    let mut c1: Cow<'_, str> = Cow::Owned(String::with_capacity_in(25, A).unwrap());
    let source = "hi";
    let c2: Cow<'_, str> = Cow::Owned(s(source));
    c1.clone_from_in(&c2, A).unwrap();
    assert!(c1.into_owned_in(A).unwrap().capacity() >= 25);

    let mut c3: Cow<'_, str> = Cow::Borrowed("bye");
    c3.clone_from_in(&c2, A).unwrap();
    assert_eq!(c3, c2);
}

// ---------------------------------------------------------------------------
// Ported from alloctests/tests/str.rs and alloctests/tests/vec.rs
// ---------------------------------------------------------------------------

#[test]
fn test_cow_from_str() {
    let borrowed: &str = "borrowed";
    let owned = s("owned");

    let borrowed_cow: Cow<'_, str> = Cow::from(borrowed);
    let owned_cow: Cow<'_, str> = Cow::from(owned.clone_in(A).unwrap());
    assert!(matches!(borrowed_cow, Cow::Borrowed(_)));
    assert!(matches!(owned_cow, Cow::Owned(_)));
    assert_eq!(borrowed_cow.as_str(), "borrowed");
    assert_eq!(owned_cow.as_str(), "owned");
}

#[test]
fn test_cow_from_slice() {
    let borrowed: &[&str] = &["borrowed", "(slice)"];
    let owned = Vec::from_slice_in(&["owned", "(vec)"], A).unwrap();

    let borrowed_cow: Cow<'_, [&str]> = Cow::from(borrowed);
    let owned_cow: Cow<'_, [&str]> = Cow::from(owned.clone_in(A).unwrap());

    assert!(matches!(borrowed_cow, Cow::Borrowed(_)));
    assert!(matches!(owned_cow, Cow::Owned(_)));
    assert_eq!(&*borrowed_cow, borrowed);
    assert_eq!(&*owned_cow, owned.as_slice());
}

#[test]
fn test_from_cow_slice_into_vec() {
    let borrowed: &[&str] = &["borrowed", "(slice)"];
    let owned = Vec::from_slice_in(&["owned", "(vec)"], A).unwrap();

    let from_borrowed: Vec<&str> = Cow::Borrowed(borrowed).into_owned_in(A).unwrap();
    let from_owned: Vec<&str> = Cow::<[&str]>::Owned(owned.clone_in(A).unwrap())
        .into_owned_in(A)
        .unwrap();
    assert_eq!(from_borrowed.as_slice(), borrowed);
    assert_eq!(from_owned.as_slice(), owned.as_slice());
}

// ---------------------------------------------------------------------------
// Core `Cow` owned/borrowed API
// ---------------------------------------------------------------------------

#[test]
fn cow_is_borrowed_and_is_owned() {
    let text = "hello";
    let borrowed: Cow<'_, str> = Cow::Borrowed(text);
    let owned: Cow<'_, str> = Cow::Owned(s(text));

    assert!(Cow::is_borrowed(&borrowed));
    assert!(!Cow::is_owned(&borrowed));
    assert!(!Cow::is_borrowed(&owned));
    assert!(Cow::is_owned(&owned));
}

#[test]
fn cow_to_mut_borrowed_clones_lazily() {
    let mut cow: Cow<'_, str> = Cow::Borrowed("foo");
    assert!(Cow::is_borrowed(&cow));

    cow.to_mut_in(A).unwrap().push_str("bar").unwrap();
    assert!(Cow::is_owned(&cow));
    assert_eq!(cow.as_str(), "foobar");

    // A second `to_mut_in` must not allocate or change the content.
    cow.to_mut_in(A).unwrap().push('!').unwrap();
    assert_eq!(cow.as_str(), "foobar!");
}

#[test]
fn cow_to_mut_owned_is_noop() {
    let mut cow: Cow<'_, str> = Cow::Owned(s("hello"));
    let before = cow.as_str().as_ptr();
    let after = cow.to_mut_in(A).unwrap().as_ptr();
    assert_eq!(before, after);
}

#[test]
fn cow_into_owned_moves_owned_string() {
    let mut original = String::with_capacity_in(32, A).unwrap();
    original.push_str("hello").unwrap();
    let capacity = original.capacity();
    let cow: Cow<'_, str> = Cow::Owned(original);
    let owned = cow.into_owned_in(A).unwrap();
    assert_eq!(owned.as_str(), "hello");
    assert_eq!(owned.capacity(), capacity);
}

#[test]
fn cow_into_owned_borrowed_allocates() {
    let cow: Cow<'_, str> = Cow::Borrowed("hello");
    let owned = cow.into_owned_in(A).unwrap();
    assert_eq!(owned.as_str(), "hello");
}

#[test]
fn cow_clone_in_borrowed_stays_borrowed() {
    let text = "hello";
    let cow: Cow<'_, str> = Cow::Borrowed(text);
    let cloned = cow.clone_in(A).unwrap();
    assert!(
        clone_into_borrowed(&cloned).is_some(),
        "borrowed Cow must clone without allocating"
    );
    let borrowed = clone_into_borrowed(&cloned).unwrap();
    assert_eq!(borrowed.as_ptr(), text.as_ptr());
}

fn clone_into_borrowed<'a, 'b>(cow: &'b Cow<'a, str>) -> Option<&'a str> {
    match *cow {
        Cow::Borrowed(text) => Some(text),
        Cow::Owned(_) => None,
    }
}

#[test]
fn cow_clone_in_owned_clones_value() {
    let cow: Cow<'_, str> = Cow::Owned(s("hello"));
    let cloned = cow.clone_in(A).unwrap();
    assert!(matches!(cloned, Cow::Owned(_)));
    assert_eq!(cloned.as_str(), "hello");
}

#[test]
fn cow_clone_from_combinations() {
    let borrowed_source: Cow<'_, str> = Cow::Borrowed("borrowed");
    let owned_source: Cow<'_, str> = Cow::Owned(s("owned"));

    let mut borrowed_target: Cow<'_, str> = Cow::Borrowed("target");
    borrowed_target.clone_from_in(&borrowed_source, A).unwrap();
    assert!(matches!(borrowed_target, Cow::Borrowed(_)));
    assert_eq!(borrowed_target.as_str(), "borrowed");

    let mut borrowed_target: Cow<'_, str> = Cow::Borrowed("target");
    borrowed_target.clone_from_in(&owned_source, A).unwrap();
    assert!(matches!(borrowed_target, Cow::Owned(_)));
    assert_eq!(borrowed_target.as_str(), "owned");

    let mut owned_target: Cow<'_, str> = Cow::Owned(s("target"));
    owned_target.clone_from_in(&borrowed_source, A).unwrap();
    // std's `clone_from` replaces an owned target with a clone of the
    // borrowed source, and cloning a borrowed `Cow` stays borrowed.
    assert!(matches!(owned_target, Cow::Borrowed(_)));
    assert_eq!(owned_target.as_str(), "borrowed");

    let mut owned_target: Cow<'_, str> = Cow::Owned(s("target"));
    owned_target.clone_from_in(&owned_source, A).unwrap();
    assert!(matches!(owned_target, Cow::Owned(_)));
    assert_eq!(owned_target.as_str(), "owned");
}

#[test]
fn cow_deref_as_ref_and_borrow() {
    let cow: Cow<'_, str> = Cow::Borrowed("hello");
    let deref: &str = &cow;
    let as_ref: &str = cow.as_ref();
    let borrow: &str = cow.borrow();

    assert_eq!(deref, "hello");
    assert_eq!(as_ref, "hello");
    assert_eq!(borrow, "hello");
    assert_eq!(&*cow, "hello");
}

#[test]
fn cow_display_debug_eq_ord_hash() {
    let borrowed: Cow<'_, str> = Cow::Borrowed("abc");
    let owned: Cow<'_, str> = Cow::Owned(s("abc"));

    assert_eq!(format!("{borrowed}"), "abc");
    assert_eq!(format!("{owned}"), "abc");
    assert_eq!(format!("{borrowed:?}"), "\"abc\"");
    assert_eq!(format!("{owned:?}"), "\"abc\"");

    assert_eq!(borrowed, owned);
    assert!(Cow::Borrowed("abc") < Cow::Borrowed("abd"));
    assert!(Cow::Borrowed("abc") <= Cow::Borrowed("abc"));
    assert_eq!(
        Cow::Borrowed("abc").cmp(&Cow::Borrowed("abc")),
        core::cmp::Ordering::Equal
    );
    assert_eq!(
        Cow::Borrowed("abc").partial_cmp(&Cow::Borrowed("abd")),
        Some(core::cmp::Ordering::Less)
    );

    assert_eq!(hash_of(&borrowed), hash_of("abc"));
    assert_eq!(hash_of(&owned), hash_of("abc"));
}

#[test]
fn cow_generic_sized_type_uses_blanket_impl() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Point {
        x: i32,
        y: i32,
    }

    let point = Point { x: 1, y: 2 };
    let mut cow: Cow<'_, Point> = Cow::Borrowed(&point);
    assert!(Cow::is_borrowed(&cow));
    assert_eq!(*cow, point);

    // The blanket `T: Clone` impl never allocates, even with a failing
    // allocator once the mock is enabled below.
    cow.to_mut_in(A).unwrap().x = 3;
    assert!(Cow::is_owned(&cow));
    assert_eq!(*cow, Point { x: 3, y: 2 });

    let cloned = cow.clone_in(A).unwrap();
    assert_eq!(cloned, cow);
    assert_eq!(cloned.into_owned_in(A).unwrap(), Point { x: 3, y: 2 });
}

#[test]
fn cow_from_other_source_types() {
    let text = s("hello");
    let borrowed_from_string: Cow<'_, str> = Cow::from(&text);
    assert!(matches!(borrowed_from_string, Cow::Borrowed(_)));
    assert_eq!(borrowed_from_string.as_str(), "hello");

    let array: &[i32; 3] = &[1, 2, 3];
    let from_array: Cow<'_, [i32]> = Cow::from(array);
    assert!(matches!(from_array, Cow::Borrowed(_)));
    assert_eq!(&*from_array, &[1, 2, 3]);

    let vec = ints(&[4, 5, 6]);
    let from_vec_ref: Cow<'_, [i32]> = Cow::from(&vec);
    assert!(matches!(from_vec_ref, Cow::Borrowed(_)));
    assert_eq!(&*from_vec_ref, vec.as_slice());

    let c_string = c_string(b"hello");
    let from_c_string: Cow<'_, CStr> = Cow::from(&c_string);
    assert!(matches!(from_c_string, Cow::Borrowed(_)));
    assert_eq!(from_c_string.to_bytes(), b"hello");

    let os_string = os_string("hello");
    let from_os_string: Cow<'_, OsStr> = Cow::from(&os_string);
    assert!(matches!(from_os_string, Cow::Borrowed(_)));
    assert_eq!(from_os_string.as_encoded_bytes(), b"hello");

    let path_buf = path_buf("hello");
    let from_path_buf: Cow<'_, Path> = Cow::from(&path_buf);
    assert!(matches!(from_path_buf, Cow::Borrowed(_)));
    assert_eq!(from_path_buf.as_os_str().as_encoded_bytes(), b"hello");
}

// ---------------------------------------------------------------------------
// `FallibleToOwned` implementations
// ---------------------------------------------------------------------------

#[test]
fn fallible_to_owned_str() {
    let owned = <str as FallibleToOwned>::to_owned_in("hello", A).unwrap();
    assert_eq!(owned.as_str(), "hello");

    let mut target = String::with_capacity_in(32, A).unwrap();
    target.push_str("old").unwrap();
    let capacity = target.capacity();
    <str as FallibleToOwned>::clone_into_in("hi", &mut target, A).unwrap();
    assert_eq!(target.as_str(), "hi");
    assert_eq!(target.capacity(), capacity);
}

#[test]
fn fallible_to_owned_slice() {
    let owned = <[i32] as FallibleToOwned>::to_owned_in(&[1, 2, 3], A).unwrap();
    assert_eq!(owned.as_slice(), &[1, 2, 3]);

    let mut target = Vec::with_capacity_in(8, A).unwrap();
    target.extend_from_slice(&[9]).unwrap();
    let capacity = target.capacity();
    <[i32] as FallibleToOwned>::clone_into_in(&[4, 5], &mut target, A).unwrap();
    assert_eq!(target.as_slice(), &[4, 5]);
    assert_eq!(target.capacity(), capacity);
}

#[test]
fn fallible_to_owned_c_str() {
    let source = CStr::from_bytes_with_nul(b"hello\0").unwrap();
    let owned = <CStr as FallibleToOwned>::to_owned_in(source, A).unwrap();
    assert_eq!(owned.as_c_str(), source);

    let mut target = c_string(b"bye");
    <CStr as FallibleToOwned>::clone_into_in(source, &mut target, A).unwrap();
    assert_eq!(target.as_c_str(), source);
}

#[test]
fn fallible_to_owned_os_str() {
    let source = OsStr::new("hello");
    let owned = <OsStr as FallibleToOwned>::to_owned_in(source, A).unwrap();
    assert_eq!(owned.as_os_str(), source);

    let mut target = os_string("bye");
    <OsStr as FallibleToOwned>::clone_into_in(source, &mut target, A).unwrap();
    assert_eq!(target.as_os_str(), source);
}

#[test]
fn fallible_to_owned_path() {
    let source = Path::new("hello");
    let owned = <Path as FallibleToOwned>::to_owned_in(source, A).unwrap();
    assert_eq!(owned.as_path(), source);

    let mut target = path_buf("bye");
    <Path as FallibleToOwned>::clone_into_in(source, &mut target, A).unwrap();
    assert_eq!(target.as_path(), source);
}

#[test]
fn fallible_to_owned_borrow_roundtrip() {
    fn borrow_owned<B>(borrowed: &B, alloc: Alloc) -> Result<(), ReserveError>
    where
        B: ?Sized + FallibleToOwned + PartialEq + core::fmt::Debug,
    {
        let owned = borrowed.to_owned_in(alloc)?;
        let roundtrip: &B = owned.borrow();
        assert_eq!(roundtrip, borrowed);
        Ok(())
    }

    borrow_owned("hello", A).unwrap();
    borrow_owned(&[1, 2, 3][..], A).unwrap();
    borrow_owned(CStr::from_bytes_with_nul(b"hello\0").unwrap(), A).unwrap();
    borrow_owned(OsStr::new("hello"), A).unwrap();
    borrow_owned(Path::new("hello"), A).unwrap();
}

// ---------------------------------------------------------------------------
// Allocation-failure coverage
// ---------------------------------------------------------------------------

static TEST_LOCK: Mutex<()> = Mutex::new(());
static FAIL_NEXT: AtomicBool = AtomicBool::new(false);
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static REALLOCS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn mock_malloc(size: usize) -> *mut c_void {
    ALLOCS.fetch_add(1, Ordering::SeqCst);
    if FAIL_NEXT.load(Ordering::SeqCst) {
        core::ptr::null_mut()
    } else {
        unsafe { libc::malloc(size) }
    }
}

unsafe extern "C" fn mock_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    REALLOCS.fetch_add(1, Ordering::SeqCst);
    if FAIL_NEXT.load(Ordering::SeqCst) {
        core::ptr::null_mut()
    } else {
        unsafe { libc::realloc(ptr, size) }
    }
}

unsafe extern "C" fn mock_free(ptr: *mut c_void) {
    unsafe { libc::free(ptr) }
}

const MOCK: Alloc = Alloc::new(mock_malloc, mock_realloc, mock_free);

fn reset() -> std::sync::MutexGuard<'static, ()> {
    let guard = TEST_LOCK.lock().unwrap();
    ALLOCS.store(0, Ordering::SeqCst);
    REALLOCS.store(0, Ordering::SeqCst);
    FAIL_NEXT.store(false, Ordering::SeqCst);
    guard
}

fn fail() {
    FAIL_NEXT.store(true, Ordering::SeqCst);
}

fn recover() {
    FAIL_NEXT.store(false, Ordering::SeqCst);
}

#[test]
fn to_mut_allocation_failure_keeps_borrowed_cow_valid() {
    let _guard = reset();
    let mut cow: Cow<'_, str> = Cow::Borrowed("hello");

    fail();
    assert_eq!(
        cow.to_mut_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert!(Cow::is_borrowed(&cow));
    assert_eq!(cow.as_str(), "hello");

    recover();
    cow.to_mut_in(MOCK).unwrap().push_str(" world").unwrap();
    assert_eq!(cow.as_str(), "hello world");
}

#[test]
fn to_mut_on_owned_never_allocates() {
    let _guard = reset();
    let source = String::with_capacity_in(32, MOCK).unwrap();
    let mut cow: Cow<'_, str> = Cow::Owned(source);
    cow.to_mut_in(A).unwrap().push_str("hello").unwrap();

    fail();
    cow.to_mut_in(MOCK).unwrap().push('!').unwrap();
    assert_eq!(cow.as_str(), "hello!");
}

#[test]
fn into_owned_allocation_failure_is_reported() {
    let _guard = reset();
    fail();
    let borrowed: Cow<'_, str> = Cow::Borrowed("hello");
    assert_eq!(
        borrowed.into_owned_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );

    // Moving an owned value must not allocate, even with a failing allocator.
    let owned: Cow<'_, str> = Cow::Owned(String::from_str_in("hello", A).unwrap());
    assert_eq!(owned.into_owned_in(MOCK).unwrap().as_str(), "hello");

    recover();
    let borrowed: Cow<'_, str> = Cow::Borrowed("hello");
    assert_eq!(borrowed.into_owned_in(MOCK).unwrap().as_str(), "hello");
}

#[test]
fn clone_in_allocation_failure_leaves_source_valid() {
    let _guard = reset();
    let cow: Cow<'_, str> = Cow::Owned(String::from_str_in("hello", A).unwrap());

    fail();
    assert_eq!(
        cow.clone_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(cow.as_str(), "hello");
    assert!(Cow::is_owned(&cow));

    // Cloning a borrowed `Cow` does not allocate.
    let borrowed: Cow<'_, str> = Cow::Borrowed("hello");
    let cloned = borrowed.clone_in(MOCK).unwrap();
    assert!(matches!(cloned, Cow::Borrowed(_)));

    recover();
    let cloned = cow.clone_in(MOCK).unwrap();
    assert_eq!(cloned.as_str(), "hello");
}

#[test]
fn clone_from_allocation_failure_leaves_targets_valid() {
    let _guard = reset();
    let source: Cow<'_, str> = Cow::Owned(String::from_str_in("hello", A).unwrap());

    let mut borrowed_target: Cow<'_, str> = Cow::Borrowed("bye");
    fail();
    assert_eq!(
        borrowed_target.clone_from_in(&source, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert!(Cow::is_borrowed(&borrowed_target));
    assert_eq!(borrowed_target.as_str(), "bye");

    let mut owned_target: Cow<'_, str> = Cow::Owned(String::new_in(MOCK));
    assert_eq!(
        owned_target.clone_from_in(&source, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert!(Cow::is_owned(&owned_target));
    assert_eq!(owned_target.as_str(), "");

    recover();
    borrowed_target.clone_from_in(&source, MOCK).unwrap();
    owned_target.clone_from_in(&source, MOCK).unwrap();
    assert_eq!(borrowed_target.as_str(), "hello");
    assert_eq!(owned_target.as_str(), "hello");
}

#[test]
fn add_assign_allocation_failure_leaves_borrowed_cow_valid() {
    let _guard = reset();
    let mut cow: Cow<'_, str> = Cow::Borrowed("Hello, ");

    fail();
    assert_eq!(
        cow.add_assign_in("World!", MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert!(Cow::is_borrowed(&cow));
    assert_eq!(cow.as_str(), "Hello, ");

    assert_eq!(
        cow.add_assign_cow_in(Cow::Borrowed("World!"), MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert!(Cow::is_borrowed(&cow));
    assert_eq!(cow.as_str(), "Hello, ");

    recover();
    cow.add_assign_in("World!", MOCK).unwrap();
    assert_eq!(cow.as_str(), "Hello, World!");
}

#[test]
fn add_to_empty_never_allocates() {
    let _guard = reset();
    fail();

    let result = Cow::Borrowed("").add_in("World!", MOCK).unwrap();
    assert!(matches!(result, Cow::Borrowed(_)));
    assert_eq!(result.as_str(), "World!");

    let result = Cow::Borrowed("")
        .add_cow_in(Cow::Borrowed("World!"), MOCK)
        .unwrap();
    assert!(matches!(result, Cow::Borrowed(_)));
    assert_eq!(result.as_str(), "World!");
}

#[test]
fn slice_to_mut_allocation_failure_keeps_borrowed_cow_valid() {
    let _guard = reset();
    let values = [1, 2, 3];
    let mut cow: Cow<'_, [i32]> = Cow::Borrowed(&values);

    fail();
    assert_eq!(
        cow.to_mut_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert!(Cow::is_borrowed(&cow));
    assert_eq!(&*cow, &values);

    recover();
    cow.to_mut_in(MOCK).unwrap().push(4).unwrap();
    assert_eq!(&*cow, &[1, 2, 3, 4]);
}

#[test]
fn c_str_os_str_path_allocation_failure_is_reported() {
    let _guard = reset();

    let c_str = CStr::from_bytes_with_nul(b"hello\0").unwrap();
    let mut c_cow: Cow<'_, CStr> = Cow::Borrowed(c_str);
    fail();
    assert_eq!(
        c_cow.to_mut_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert!(Cow::is_borrowed(&c_cow));
    assert_eq!(c_cow.to_bytes(), b"hello");
    recover();
    c_cow.to_mut_in(MOCK).unwrap();
    assert_eq!(c_cow.to_bytes(), b"hello");

    let os_str = OsStr::new("hello");
    let mut os_cow: Cow<'_, OsStr> = Cow::Borrowed(os_str);
    fail();
    assert_eq!(
        os_cow.to_mut_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert!(Cow::is_borrowed(&os_cow));
    assert_eq!(os_cow.as_encoded_bytes(), b"hello");
    recover();
    os_cow.to_mut_in(MOCK).unwrap();
    assert_eq!(os_cow.as_encoded_bytes(), b"hello");

    let path = Path::new("hello");
    let mut path_cow: Cow<'_, Path> = Cow::Borrowed(path);
    fail();
    assert_eq!(
        path_cow.to_mut_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert!(Cow::is_borrowed(&path_cow));
    assert_eq!(path_cow.as_os_str().as_encoded_bytes(), b"hello");
    recover();
    path_cow.to_mut_in(MOCK).unwrap();
    assert_eq!(path_cow.as_os_str().as_encoded_bytes(), b"hello");
}

#[test]
fn allocation_counting_for_non_allocating_paths() {
    let _guard = reset();

    let borrowed: Cow<'_, str> = Cow::Borrowed("hello");
    let _ = borrowed.clone_in(MOCK).unwrap();
    let _ = Cow::is_borrowed(&borrowed);
    let _ = Cow::is_owned(&borrowed);
    let _ = borrowed.as_str();
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0);

    let borrowed_slice: Cow<'_, [i32]> = Cow::Borrowed(&[1, 2, 3]);
    let _ = borrowed_slice.clone_in(MOCK).unwrap();
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0);

    let owned: Cow<'_, str> = Cow::Owned(String::from_str_in("hello", A).unwrap());
    let _ = owned.into_owned_in(MOCK).unwrap();
    assert_eq!(ALLOCS.load(Ordering::SeqCst), 0);
}
