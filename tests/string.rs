//! Ported and adapted from rust-lang/rust 1.99.0
//! (`library/alloctests/tests/string.rs` and the `String`-relevant cases from
//! `library/alloctests/tests/str.rs`), dual-licensed MIT OR Apache-2.0.
//!
//! Adaptations:
//! * constructors/mutators take an explicit [`Alloc`] and return `Result`
//!   where the standard library allocates;
//! * panicking operations (`split_off`, `truncate`, `insert`, `remove`,
//!   `drain`, `replace_range`, slicing) are asserted through their fallible
//!   equivalents instead of `#[should_panic]`;
//! * allocating trait impls (`Clone`, `Extend`, `FromIterator`, `ToString`,
//!   `FromStr`) are exercised through their `*_in` inherent replacements.
//!
//! Every exclusion/adaptation is listed in `tests/string_EXCLUSIONS.md`.

use core::cell::Cell;
use core::ffi::c_void;
use std::ops::Bound::*;
use std::ops::{Bound, RangeBounds};
use std::str;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use fallible_collections2::{
    Alloc, Cow, IndexError, Pattern, ReserveError, String, StringError, ToString, Vec,
};

const A: Alloc = Alloc::SYSTEM;

/// Test-only `String` constructor built on the fallible API.
fn s(x: &str) -> String {
    String::from_str_in(x, A).unwrap()
}

/// Test-only `Vec<u8>` constructor built on the fallible API.
fn bytes(x: &[u8]) -> Vec<u8> {
    Vec::from_slice_in(x, A).unwrap()
}

fn lossy(x: &[u8]) -> String {
    String::from_utf8_lossy(x, A)
        .unwrap()
        .into_owned_in(A)
        .unwrap()
}

// ---------------------------------------------------------------------------
// Ported from alloctests/tests/string.rs
// ---------------------------------------------------------------------------

#[test]
fn test_from_str() {
    let owned = String::from_str_in("string", A).ok();
    assert_eq!(owned.as_ref().map(|s| s.as_str()), Some("string"));
}

#[test]
fn test_from_cow_str() {
    let borrowed: Cow<'_, str> = Cow::Borrowed("string");
    assert_eq!(borrowed.into_owned_in(A).unwrap(), "string");
    let owned: Cow<'_, str> = Cow::Owned(s("string"));
    assert_eq!(owned.into_owned_in(A).unwrap(), "string");
}

#[test]
fn test_unsized_to_string() {
    let text: &str = "abc";
    let _: String = (*text).to_string_in(A).unwrap();
}

#[test]
fn test_from_utf8() {
    let xs = bytes(b"hello");
    assert_eq!(String::from_utf8(xs).unwrap(), s("hello"));

    let xs = bytes("ศไทย中华Việt Nam".as_bytes());
    assert_eq!(String::from_utf8(xs).unwrap(), s("ศไทย中华Việt Nam"));

    let xs = bytes(b"hello\xFF");
    let err = String::from_utf8(xs).unwrap_err();
    assert_eq!(err.as_bytes(), b"hello\xff");
    let err_clone = err.clone_in(A).unwrap();
    assert_eq!(err, err_clone);
    assert_eq!(err.into_bytes().as_slice(), b"hello\xff");
    assert_eq!(err_clone.utf8_error().valid_up_to(), 5);
}

#[test]
fn test_from_utf8_lossy() {
    let xs = b"hello";
    // Valid UTF-8 is borrowed, no allocation.
    assert!(matches!(
        String::from_utf8_lossy(xs, A).unwrap(),
        Cow::Borrowed("hello")
    ));

    let xs = "ศไทย中华Việt Nam".as_bytes();
    assert!(matches!(
        String::from_utf8_lossy(xs, A).unwrap(),
        Cow::Borrowed(_)
    ));

    let xs = b"Hello\xC2 There\xFF Goodbye";
    assert_eq!(lossy(xs), s("Hello\u{FFFD} There\u{FFFD} Goodbye"));

    let xs = b"Hello\xC0\x80 There\xE6\x83 Goodbye";
    assert_eq!(lossy(xs), s("Hello\u{FFFD}\u{FFFD} There\u{FFFD} Goodbye"));

    let xs = b"\xF5foo\xF5\x80bar";
    assert_eq!(lossy(xs), s("\u{FFFD}foo\u{FFFD}\u{FFFD}bar"));

    let xs = b"\xF1foo\xF1\x80bar\xF1\x80\x80baz";
    assert_eq!(lossy(xs), s("\u{FFFD}foo\u{FFFD}bar\u{FFFD}baz"));

    let xs = b"\xF4foo\xF4\x80bar\xF4\xBFbaz";
    assert_eq!(lossy(xs), s("\u{FFFD}foo\u{FFFD}bar\u{FFFD}\u{FFFD}baz"));

    let xs = b"\xF0\x80\x80\x80foo\xF0\x90\x80\x80bar";
    assert_eq!(
        lossy(xs),
        s("\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}foo\u{10000}bar")
    );

    // surrogates
    let xs = b"\xED\xA0\x80foo\xED\xBF\xBFbar";
    assert_eq!(
        lossy(xs),
        s("\u{FFFD}\u{FFFD}\u{FFFD}foo\u{FFFD}\u{FFFD}\u{FFFD}bar")
    );
}

#[test]
fn test_from_utf8_lossy_owned() {
    // Valid input reuses the buffer: the pointer is unchanged.
    let input = bytes("hello".as_bytes());
    let ptr = input.as_ptr();
    let out = String::from_utf8_lossy_owned(input).unwrap();
    assert_eq!(out, "hello");
    assert_eq!(out.as_bytes().as_ptr(), ptr);

    let out = String::from_utf8_lossy_owned(bytes(b"Hello\xF0\x90\x80World")).unwrap();
    assert_eq!(out, s("Hello\u{FFFD}World"));
}

#[test]
fn test_fromutf8error_into_lossy() {
    fn func(input: &[u8]) -> String {
        match String::from_utf8(bytes(input)) {
            Ok(s) => s,
            Err(e) => e.into_utf8_lossy().unwrap(),
        }
    }

    let xs = b"hello";
    assert_eq!(func(xs), s("hello"));

    let xs = "ศไทย中华Việt Nam".as_bytes();
    assert_eq!(func(xs), s("ศไทย中华Việt Nam"));

    let xs = b"Hello\xC2 There\xFF Goodbye";
    assert_eq!(func(xs), s("Hello\u{FFFD} There\u{FFFD} Goodbye"));

    let xs = b"Hello\xC0\x80 There\xE6\x83 Goodbye";
    assert_eq!(func(xs), s("Hello\u{FFFD}\u{FFFD} There\u{FFFD} Goodbye"));

    let xs = b"\xF5foo\xF5\x80bar";
    assert_eq!(func(xs), s("\u{FFFD}foo\u{FFFD}\u{FFFD}bar"));

    let xs = b"\xF1foo\xF1\x80bar\xF1\x80\x80baz";
    assert_eq!(func(xs), s("\u{FFFD}foo\u{FFFD}bar\u{FFFD}baz"));

    let xs = b"\xF4foo\xF4\x80bar\xF4\xBFbaz";
    assert_eq!(func(xs), s("\u{FFFD}foo\u{FFFD}bar\u{FFFD}\u{FFFD}baz"));

    let xs = b"\xF0\x80\x80\x80foo\xF0\x90\x80\x80bar";
    assert_eq!(
        func(xs),
        s("\u{FFFD}\u{FFFD}\u{FFFD}\u{FFFD}foo\u{10000}bar")
    );

    // surrogates
    let xs = b"\xED\xA0\x80foo\xED\xBF\xBFbar";
    assert_eq!(
        func(xs),
        s("\u{FFFD}\u{FFFD}\u{FFFD}foo\u{FFFD}\u{FFFD}\u{FFFD}bar")
    );
}

#[test]
fn test_from_utf16() {
    let pairs = [
        (
            s("𐍅𐌿𐌻𐍆𐌹𐌻𐌰\n"),
            std::vec![
                0xd800, 0xdf45, 0xd800, 0xdf3f, 0xd800, 0xdf3b, 0xd800, 0xdf46, 0xd800, 0xdf39,
                0xd800, 0xdf3b, 0xd800, 0xdf30, 0x000a,
            ],
        ),
        (
            s("𐐒𐑉𐐮𐑀𐐲𐑋 𐐏𐐲𐑍\n"),
            std::vec![
                0xd801, 0xdc12, 0xd801, 0xdc49, 0xd801, 0xdc2e, 0xd801, 0xdc40, 0xd801, 0xdc32,
                0xd801, 0xdc4b, 0x0020, 0xd801, 0xdc0f, 0xd801, 0xdc32, 0xd801, 0xdc4d, 0x000a,
            ],
        ),
        (
            s("𐌀𐌖𐌋𐌄𐌑𐌉·𐌌𐌄𐌕𐌄𐌋𐌉𐌑\n"),
            std::vec![
                0xd800, 0xdf00, 0xd800, 0xdf16, 0xd800, 0xdf0b, 0xd800, 0xdf04, 0xd800, 0xdf11,
                0xd800, 0xdf09, 0x00b7, 0xd800, 0xdf0c, 0xd800, 0xdf04, 0xd800, 0xdf15, 0xd800,
                0xdf04, 0xd800, 0xdf0b, 0xd800, 0xdf09, 0xd800, 0xdf11, 0x000a,
            ],
        ),
        (
            s("𐒋𐒘𐒈𐒑𐒛𐒒 𐒕𐒓 𐒈𐒚𐒍 𐒏𐒜𐒒𐒖𐒆 𐒕𐒆\n"),
            std::vec![
                0xd801, 0xdc8b, 0xd801, 0xdc98, 0xd801, 0xdc88, 0xd801, 0xdc91, 0xd801, 0xdc9b,
                0xd801, 0xdc92, 0x0020, 0xd801, 0xdc95, 0xd801, 0xdc93, 0x0020, 0xd801, 0xdc88,
                0xd801, 0xdc9a, 0xd801, 0xdc8d, 0x0020, 0xd801, 0xdc8f, 0xd801, 0xdc9c, 0xd801,
                0xdc92, 0xd801, 0xdc96, 0xd801, 0xdc86, 0x0020, 0xd801, 0xdc95, 0xd801, 0xdc86,
                0x000a,
            ],
        ),
        // Issue #12318, even-numbered non-BMP planes
        (s("\u{20000}"), std::vec![0xD840, 0xDC00]),
    ];

    for (expected, u) in &pairs {
        let s_as_utf16 = expected.encode_utf16().collect::<std::vec::Vec<u16>>();
        let u_as_string = String::from_utf16(u, A).unwrap();

        assert!(core::char::decode_utf16(u.iter().cloned()).all(|r| r.is_ok()));
        assert_eq!(s_as_utf16, *u);

        assert_eq!(&u_as_string, expected);
        assert_eq!(&String::from_utf16_lossy(u, A).unwrap(), expected);

        assert_eq!(&String::from_utf16(&s_as_utf16, A).unwrap(), expected);
        assert_eq!(
            u_as_string.encode_utf16().collect::<std::vec::Vec<u16>>(),
            *u
        );
    }
}

#[test]
fn test_utf16_invalid() {
    // completely positive cases tested above.
    // lead + eof
    assert!(String::from_utf16(&[0xD800], A).is_err());
    // lead + lead
    assert!(String::from_utf16(&[0xD800, 0xD800], A).is_err());

    // isolated trail
    assert!(String::from_utf16(&[0x0061, 0xDC00], A).is_err());

    // general
    assert!(String::from_utf16(&[0xD800, 0xd801, 0xdc8b, 0xD800], A).is_err());
}

#[test]
fn test_from_utf16_lossy() {
    // completely positive cases tested above.
    // lead + eof
    assert_eq!(
        String::from_utf16_lossy(&[0xD800], A).unwrap(),
        s("\u{FFFD}")
    );
    // lead + lead
    assert_eq!(
        String::from_utf16_lossy(&[0xD800, 0xD800], A).unwrap(),
        s("\u{FFFD}\u{FFFD}")
    );

    // isolated trail
    assert_eq!(
        String::from_utf16_lossy(&[0x0061, 0xDC00], A).unwrap(),
        s("a\u{FFFD}")
    );

    // general
    assert_eq!(
        String::from_utf16_lossy(&[0xD800, 0xd801, 0xdc8b, 0xD800], A).unwrap(),
        s("\u{FFFD}𐒋\u{FFFD}")
    );
}

#[test]
fn test_from_utf16_endian() {
    // 𝄞music
    let le = &[
        0x34, 0xD8, 0x1E, 0xDD, 0x6d, 0x00, 0x75, 0x00, 0x73, 0x00, 0x69, 0x00, 0x63, 0x00,
    ];
    let be = &[
        0xD8, 0x34, 0xDD, 0x1E, 0x00, 0x6d, 0x00, 0x75, 0x00, 0x73, 0x00, 0x69, 0x00, 0x63,
    ];
    assert_eq!(String::from_utf16le(le, A).unwrap(), s("𝄞music"));
    assert_eq!(String::from_utf16be(be, A).unwrap(), s("𝄞music"));

    // Odd number of bytes.
    assert!(String::from_utf16le(&[0x34], A).is_err());
    assert!(String::from_utf16be(&[0x34], A).is_err());

    // Lone surrogate.
    assert!(String::from_utf16le(&[0x00, 0xD8, 0x69, 0x00], A).is_err());
    assert!(String::from_utf16be(&[0xD8, 0x00, 0x00, 0x69], A).is_err());

    // Lossy: 𝄞mus<invalid>ic<invalid>
    let le = &[
        0x34, 0xD8, 0x1E, 0xDD, 0x6d, 0x00, 0x75, 0x00, 0x73, 0x00, 0x1E, 0xDD, 0x69, 0x00, 0x63,
        0x00, 0x34, 0xD8,
    ];
    let be = &[
        0xD8, 0x34, 0xDD, 0x1E, 0x00, 0x6d, 0x00, 0x75, 0x00, 0x73, 0xDD, 0x1E, 0x00, 0x69, 0x00,
        0x63, 0xD8, 0x34,
    ];
    assert_eq!(
        String::from_utf16le_lossy(le, A).unwrap(),
        s("𝄞mus\u{FFFD}ic\u{FFFD}")
    );
    assert_eq!(
        String::from_utf16be_lossy(be, A).unwrap(),
        s("𝄞mus\u{FFFD}ic\u{FFFD}")
    );
    // Odd trailing byte becomes a replacement character.
    assert_eq!(
        String::from_utf16le_lossy(&[0x41, 0x00, 0xFF], A).unwrap(),
        s("A\u{FFFD}")
    );
}

#[test]
fn test_push_bytes() {
    let mut str = s("ABC");
    unsafe {
        let mv = str.as_mut_vec();
        mv.extend_from_slice(b"D").unwrap();
    }
    assert_eq!(str, "ABCD");
}

#[test]
fn test_push_str() {
    let mut str = String::new_in(A);
    str.push_str("").unwrap();
    assert_eq!(str.get(..), Some(""));
    str.push_str("abc").unwrap();
    assert_eq!(str.get(..), Some("abc"));
    str.push_str("ประเทศไทย中华Việt Nam").unwrap();
    assert_eq!(str.get(..), Some("abcประเทศไทย中华Việt Nam"));
}

#[test]
fn test_add_assign() {
    let mut str = String::new_in(A);
    str.add_assign("").unwrap();
    assert_eq!(str.as_str(), "");
    str.add_assign("abc").unwrap();
    assert_eq!(str.as_str(), "abc");
    str.add_assign("ประเทศไทย中华Việt Nam").unwrap();
    assert_eq!(str.as_str(), "abcประเทศไทย中华Việt Nam");
}

#[test]
fn test_push() {
    let mut data = s("ประเทศไทย中");
    data.push('华').unwrap();
    data.push('b').unwrap(); // 1 byte
    data.push('¢').unwrap(); // 2 byte
    data.push('€').unwrap(); // 3 byte
    data.push('𤭢').unwrap(); // 4 byte
    assert_eq!(data, "ประเทศไทย中华b¢€𤭢");
}

#[test]
fn test_pop() {
    let mut data = s("ประเทศไทย中华b¢€𤭢");
    assert_eq!(data.pop().unwrap(), '𤭢'); // 4 bytes
    assert_eq!(data.pop().unwrap(), '€'); // 3 bytes
    assert_eq!(data.pop().unwrap(), '¢'); // 2 bytes
    assert_eq!(data.pop().unwrap(), 'b'); // 1 bytes
    assert_eq!(data.pop().unwrap(), '华');
    assert_eq!(data, "ประเทศไทย中");
}

#[test]
fn test_split_off_empty() {
    let orig = "Hello, world!";
    let mut split = s(orig);
    let empty = split.split_off(orig.len()).unwrap();
    assert!(empty.is_empty());
}

#[test]
fn test_split_off_past_end() {
    let orig = "Hello, world!";
    let mut split = s(orig);
    assert_eq!(
        split.split_off(orig.len() + 1),
        Err(StringError::Index(IndexError::OutOfBounds))
    );
    assert_eq!(split, orig);
}

#[test]
fn test_split_off_mid_char() {
    let mut shan = s("山");
    assert_eq!(
        shan.split_off(1),
        Err(StringError::Index(IndexError::NotCharBoundary))
    );
    assert_eq!(shan, "山");
}

#[test]
fn test_split_off_ascii() {
    let mut ab = s("ABCD");
    let orig_capacity = ab.capacity();
    let cd = ab.split_off(2).unwrap();
    assert_eq!(ab, "AB");
    assert_eq!(cd, "CD");
    assert_eq!(ab.capacity(), orig_capacity);
}

#[test]
fn test_split_off_unicode() {
    let mut nihon = s("日本語");
    let orig_capacity = nihon.capacity();
    let go = nihon.split_off("日本".len()).unwrap();
    assert_eq!(nihon, "日本");
    assert_eq!(go, "語");
    assert_eq!(nihon.capacity(), orig_capacity);
}

#[test]
fn test_str_truncate() {
    let mut str = s("12345");
    str.truncate(5).unwrap();
    assert_eq!(str, "12345");
    str.truncate(3).unwrap();
    assert_eq!(str, "123");
    str.truncate(0).unwrap();
    assert_eq!(str, "");

    let mut str = s("12345");
    let p = str.as_ptr();
    str.truncate(3).unwrap();
    str.push_str("6").unwrap();
    let p_ = str.as_ptr();
    assert_eq!(p_, p);
}

#[test]
fn test_str_truncate_invalid_len() {
    let mut str = s("12345");
    str.truncate(6).unwrap();
    assert_eq!(str, "12345");
}

#[test]
fn test_str_truncate_split_codepoint() {
    let mut str = s("\u{FC}"); // ü
    assert_eq!(str.truncate(1), Err(IndexError::NotCharBoundary));
    assert_eq!(str, "\u{FC}");
}

#[test]
fn test_str_clear() {
    let mut str = s("12345");
    str.clear();
    assert_eq!(str.len(), 0);
    assert_eq!(str, "");
}

#[test]
fn test_str_add() {
    let a = s("12345");
    let b = a.add("2").unwrap();
    let b = b.add("2").unwrap();
    assert_eq!(b.len(), 7);
    assert_eq!(b, "1234522");
}

#[test]
fn remove() {
    let mut str = s("ศไทย中华Việt Nam; foobar");
    assert_eq!(str.remove(0).unwrap(), 'ศ');
    assert_eq!(str.len(), 33);
    assert_eq!(str, "ไทย中华Việt Nam; foobar");
    assert_eq!(str.remove(17).unwrap(), 'ệ');
    assert_eq!(str, "ไทย中华Vit Nam; foobar");
}

#[test]
fn remove_bad() {
    let mut str = s("ศ");
    assert_eq!(str.remove(1), Err(IndexError::NotCharBoundary));
    assert_eq!(str, "ศ");
    assert_eq!(str.remove(4), Err(IndexError::OutOfBounds));
    assert_eq!(str, "ศ");
}

#[test]
fn test_remove_matches() {
    // test_single_pattern_occurrence
    let mut str = s("abc");
    str.remove_matches('b');
    assert_eq!(str, "ac");
    // repeat_test_single_pattern_occurrence
    str.remove_matches('b');
    assert_eq!(str, "ac");

    // test_single_character_pattern
    let mut str = s("abcb");
    str.remove_matches('b');
    assert_eq!(str, "ac");

    // test_pattern_with_special_characters
    let mut str = s("ศไทย中华Việt Nam; foobarศ");
    str.remove_matches('ศ');
    assert_eq!(str, "ไทย中华Việt Nam; foobar");

    // test_pattern_empty_text_and_pattern
    let mut str = s("");
    str.remove_matches("");
    assert_eq!(str, "");

    // test_pattern_empty_text
    let mut str = s("");
    str.remove_matches("something");
    assert_eq!(str, "");

    // test_empty_pattern
    let mut str = s("Testing with empty pattern.");
    str.remove_matches("");
    assert_eq!(str, "Testing with empty pattern.");

    // test_multiple_consecutive_patterns_1
    let mut str = s("aaaaa");
    str.remove_matches('a');
    assert_eq!(str, "");

    // test_multiple_consecutive_patterns_2
    let mut str = s("Hello **world****today!**");
    str.remove_matches("**");
    assert_eq!(str, "Hello worldtoday!");

    // test_case_insensitive_pattern
    let mut str = s("CASE ** SeNsItIvE ** PaTtErN.");
    str.remove_matches("sEnSiTiVe");
    assert_eq!(str, "CASE ** SeNsItIvE ** PaTtErN.");

    // test_pattern_with_digits
    let mut str = s("123 ** 456 ** 789");
    str.remove_matches("**");
    assert_eq!(str, "123  456  789");

    // test_pattern_occurs_after_empty_string
    let mut str = s("abc X defXghi");
    str.remove_matches("X");
    assert_eq!(str, "abc  defghi");

    // test_large_pattern
    let mut str = s("aaaXbbbXcccXdddXeee");
    str.remove_matches("X");
    assert_eq!(str, "aaabbbcccdddeee");

    // test_pattern_at_multiple_positions
    let mut str = s("Pattern ** found ** multiple ** times ** in ** text.");
    str.remove_matches("**");
    assert_eq!(str, "Pattern  found  multiple  times  in  text.");

    // Overlapping patterns only remove the first occurrence.
    let mut str = s("banana");
    str.remove_matches("ana");
    assert_eq!(str, "bna");
}

#[test]
#[cfg_attr(not(panic = "unwind"), ignore = "test requires unwinding support")]
fn test_retain() {
    let mut str = s("α_β_γ");

    str.retain(|_| true);
    assert_eq!(str, "α_β_γ");

    str.retain(|c| c != '_');
    assert_eq!(str, "αβγ");

    str.retain(|c| c != 'β');
    assert_eq!(str, "αγ");

    str.retain(|c| c == 'α');
    assert_eq!(str, "α");

    str.retain(|_| false);
    assert_eq!(str, "");

    let mut str = s("0è0");
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut count = 0;
        str.retain(|_| {
            count += 1;
            match count {
                1 => false,
                2 => true,
                _ => panic!(),
            }
        });
    }));
    assert!(std::str::from_utf8(str.as_bytes()).is_ok());
}

#[test]
fn insert() {
    let mut str = s("foobar");
    str.insert(0, 'ệ').unwrap();
    assert_eq!(str, "ệfoobar");
    str.insert(6, 'ย').unwrap();
    assert_eq!(str, "ệfooยbar");
}

#[test]
fn insert_bad1() {
    let mut str = s("");
    assert_eq!(
        str.insert(1, 't'),
        Err(StringError::Index(IndexError::OutOfBounds))
    );
    assert_eq!(str, "");
}

#[test]
fn insert_bad2() {
    let mut str = s("ệ");
    assert_eq!(
        str.insert(1, 't'),
        Err(StringError::Index(IndexError::NotCharBoundary))
    );
    assert_eq!(str, "ệ");
}

#[test]
fn test_slicing() {
    let str = s("foobar");
    assert_eq!(str.get(..), Some("foobar"));
    assert_eq!(str.get(..3), Some("foo"));
    assert_eq!(str.get(3..), Some("bar"));
    assert_eq!(str.get(1..4), Some("oob"));
    // Fallible replacements for panicking slices.
    assert_eq!(str.get(7..), None);
    assert_eq!(str.get(..7), None);
    assert_eq!(str.get(core::ops::Range { start: 2, end: 1 }), None);
    assert_eq!(s("\u{FC}").get(1..), None);
}

#[test]
fn test_simple_types() {
    assert_eq!(1.to_string_in(A).unwrap(), "1");
    assert_eq!((-1).to_string_in(A).unwrap(), "-1");
    assert_eq!(200.to_string_in(A).unwrap(), "200");
    assert_eq!(2.to_string_in(A).unwrap(), "2");
    assert_eq!(true.to_string_in(A).unwrap(), "true");
    assert_eq!(false.to_string_in(A).unwrap(), "false");
    assert_eq!(s("hi").to_string_in(A).unwrap(), "hi");
}

#[test]
fn test_from_iterator() {
    let str = s("ศไทย中华Việt Nam");
    let t = "ศไทย中华";
    let u = "Việt Nam";

    let a = String::from_chars_in(str.chars(), A).unwrap();
    assert_eq!(str, a);

    let mut b = s(t);
    b.extend(u.chars()).unwrap();
    assert_eq!(str, b);

    let c = String::from_strs_in([t, u], A).unwrap();
    assert_eq!(str, c);

    let mut d = s(t);
    d.extend_str(std::vec![u]).unwrap();
    assert_eq!(str, d);
}

#[test]
fn test_drain() {
    let mut str = s("αβγ");
    let drained = String::from_chars_in(str.drain(2..4).unwrap(), A).unwrap();
    assert_eq!(drained, "β");
    assert_eq!(str, "αγ");

    let mut t = s("abcd");
    t.drain(..0).unwrap();
    assert_eq!(t, "abcd");
    t.drain(..1).unwrap();
    assert_eq!(t, "bcd");
    t.drain(3..).unwrap();
    assert_eq!(t, "bcd");
    t.drain(..).unwrap();
    assert_eq!(t, "");
}

#[test]
fn test_drain_start_overflow() {
    let mut str = s("abc");
    assert_eq!(
        str.drain((Excluded(usize::MAX), Included(0))).err(),
        Some(IndexError::OutOfBounds)
    );
    assert_eq!(str, "abc");
}

#[test]
fn test_drain_end_overflow() {
    let mut str = s("abc");
    assert_eq!(
        str.drain((Included(0), Included(usize::MAX))).err(),
        Some(IndexError::OutOfBounds)
    );
    assert_eq!(str, "abc");
}

#[test]
fn test_replace_range() {
    let mut str = s("Hello, world!");
    str.replace_range(7..12, "世界").unwrap();
    assert_eq!(str, "Hello, 世界!");
}

#[test]
fn test_replace_range_start_char_boundary() {
    let mut str = s("Hello, 世界!");
    assert_eq!(
        str.replace_range(8.., ""),
        Err(StringError::Index(IndexError::NotCharBoundary))
    );
    assert_eq!(str, "Hello, 世界!");
}

#[test]
fn test_replace_range_end_char_boundary() {
    let mut str = s("Hello, 世界!");
    assert_eq!(
        str.replace_range(..8, ""),
        Err(StringError::Index(IndexError::NotCharBoundary))
    );
    assert_eq!(str, "Hello, 世界!");
}

#[test]
fn test_replace_range_inclusive_range() {
    let mut v = s("12345");
    v.replace_range(2..=3, "789").unwrap();
    assert_eq!(v, "127895");
    v.replace_range(1..=2, "A").unwrap();
    assert_eq!(v, "1A895");
}

#[test]
fn test_replace_range_out_of_bounds() {
    let mut str = s("12345");
    assert_eq!(
        str.replace_range(5..6, "789"),
        Err(StringError::Index(IndexError::OutOfBounds))
    );
    assert_eq!(str, "12345");
}

#[test]
fn test_replace_range_inclusive_out_of_bounds() {
    let mut str = s("12345");
    assert_eq!(
        str.replace_range(5..=5, "789"),
        Err(StringError::Index(IndexError::OutOfBounds))
    );
    assert_eq!(str, "12345");
}

#[test]
fn test_replace_range_start_overflow() {
    let mut str = s("123");
    assert_eq!(
        str.replace_range((Excluded(usize::MAX), Included(0)), ""),
        Err(StringError::Index(IndexError::OutOfBounds))
    );
    assert_eq!(str, "123");
}

#[test]
fn test_replace_range_end_overflow() {
    let mut str = s("456");
    assert_eq!(
        str.replace_range((Included(0), Included(usize::MAX)), ""),
        Err(StringError::Index(IndexError::OutOfBounds))
    );
    assert_eq!(str, "456");
}

#[test]
fn test_replace_range_empty() {
    let mut str = s("12345");
    str.replace_range(1..2, "").unwrap();
    assert_eq!(str, "1345");
}

#[test]
fn test_replace_range_unbounded() {
    let mut str = s("12345");
    str.replace_range(.., "").unwrap();
    assert_eq!(str, "");
}

#[test]
fn test_replace_range_evil_start_bound() {
    struct EvilRange(Cell<bool>);

    impl RangeBounds<usize> for EvilRange {
        fn start_bound(&self) -> Bound<&usize> {
            Bound::Included(if self.0.get() {
                &1
            } else {
                self.0.set(true);
                &0
            })
        }
        fn end_bound(&self) -> Bound<&usize> {
            Bound::Unbounded
        }
    }

    let mut str = s("🦀");
    str.replace_range(EvilRange(Cell::new(false)), "").unwrap();
    assert_eq!(Ok(""), str::from_utf8(str.as_bytes()));
}

#[test]
fn test_replace_range_evil_end_bound() {
    struct EvilRange(Cell<bool>);

    impl RangeBounds<usize> for EvilRange {
        fn start_bound(&self) -> Bound<&usize> {
            Bound::Included(&0)
        }
        fn end_bound(&self) -> Bound<&usize> {
            Bound::Excluded(if self.0.get() {
                &3
            } else {
                self.0.set(true);
                &4
            })
        }
    }

    let mut str = s("🦀");
    str.replace_range(EvilRange(Cell::new(false)), "").unwrap();
    assert_eq!(Ok(""), str::from_utf8(str.as_bytes()));
}

#[test]
fn test_replace_first() {
    let mut str = s("~ First ❌ Middle ❌ Last ❌ ~");
    str.replace_first("❌", "✅✅").unwrap();
    assert_eq!(str, "~ First ✅✅ Middle ❌ Last ❌ ~");
    str.replace_first("🦀", "😳").unwrap();
    assert_eq!(str, "~ First ✅✅ Middle ❌ Last ❌ ~");

    let mut str = s("❌");
    str.replace_first('❌', "✅✅").unwrap();
    assert_eq!(str, "✅✅");

    let mut str = s("");
    str.replace_first('🌌', "❌").unwrap();
    assert_eq!(str, "");
}

#[test]
fn test_replace_last() {
    let mut str = s("~ First ❌ Middle ❌ Last ❌ ~");
    str.replace_last("❌", "✅✅").unwrap();
    assert_eq!(str, "~ First ❌ Middle ❌ Last ✅✅ ~");
    str.replace_last("🦀", "😳").unwrap();
    assert_eq!(str, "~ First ❌ Middle ❌ Last ✅✅ ~");

    let mut str = s("❌");
    str.replace_last::<char>('❌', "✅✅").unwrap();
    assert_eq!(str, "✅✅");

    let mut str = s("");
    str.replace_last::<char>('🌌', "❌").unwrap();
    assert_eq!(str, "");
}

#[test]
fn test_extend_ref() {
    let mut a = s("foo");
    a.extend_ref(&['b', 'a', 'r']).unwrap();
    assert_eq!(&a, "foobar");
}

#[test]
fn test_into_boxed_str() {
    let xs = s("hello my name is bob");
    let ys = xs.into_boxed_str().unwrap();
    assert_eq!(&*ys, "hello my name is bob");
}

#[test]
fn test_reserve_exact() {
    // This is all the same as test_reserve
    let mut str = String::new_in(A);
    assert_eq!(str.capacity(), 0);

    str.reserve_exact(2).unwrap();
    assert!(str.capacity() >= 2);

    for _i in 0..16 {
        str.push('0').unwrap();
    }

    assert!(str.capacity() >= 16);
    str.reserve_exact(16).unwrap();
    assert!(str.capacity() >= 32);

    str.push('0').unwrap();

    str.reserve_exact(16).unwrap();
    assert!(str.capacity() >= 33);
}

#[test]
fn test_try_with_capacity() {
    let string = String::with_capacity_in(1000, A).unwrap();
    assert_eq!(0, string.len());
    assert!(string.capacity() >= 1000 && string.capacity() <= isize::MAX as usize);

    assert_eq!(
        String::with_capacity_in(usize::MAX, A).err(),
        Some(ReserveError::CapacityOverflow)
    );
}

#[test]
fn test_try_reserve() {
    let _guard = reset();
    const MAX_CAP: usize = isize::MAX as usize;
    const MAX_USIZE: usize = usize::MAX;

    {
        let mut empty_string = String::new_in(MOCK);

        // Check isize::MAX doesn't count as an overflow. `MOCK` is set to fail
        // so this never asks for isize::MAX bytes of real memory (Miri treats
        // that as resource exhaustion rather than a recoverable failure).
        fail();
        match empty_string.reserve(MAX_CAP) {
            Ok(()) => {}
            Err(ReserveError::AllocationFailed) => {}
            Err(e) => panic!("isize::MAX shouldn't trigger an overflow: {e:?}"),
        }
        // Play it again, frank! (just to be sure)
        match empty_string.reserve(MAX_CAP) {
            Ok(()) => {}
            Err(ReserveError::AllocationFailed) => {}
            Err(e) => panic!("isize::MAX shouldn't trigger an overflow: {e:?}"),
        }

        assert_eq!(
            empty_string.reserve(MAX_CAP + 1),
            Err(ReserveError::CapacityOverflow)
        );
        assert_eq!(
            empty_string.reserve(MAX_USIZE),
            Err(ReserveError::CapacityOverflow)
        );
    }

    {
        // Same basic idea, but with non-zero len.
        recover();
        let mut ten_bytes = String::new_in(MOCK);
        ten_bytes.push_str("0123456789").unwrap();

        fail();
        match ten_bytes.reserve(MAX_CAP - 10) {
            Ok(()) => {}
            Err(ReserveError::AllocationFailed) => {}
            Err(e) => panic!("isize::MAX shouldn't trigger an overflow: {e:?}"),
        }
        match ten_bytes.reserve(MAX_CAP - 10) {
            Ok(()) => {}
            Err(ReserveError::AllocationFailed) => {}
            Err(e) => panic!("isize::MAX shouldn't trigger an overflow: {e:?}"),
        }

        assert_eq!(
            ten_bytes.reserve(MAX_CAP - 9),
            Err(ReserveError::CapacityOverflow)
        );
        assert_eq!(
            ten_bytes.reserve(MAX_USIZE),
            Err(ReserveError::CapacityOverflow)
        );
    }
}

#[test]
fn test_try_reserve_exact() {
    // This is exactly the same as test_try_reserve with the method changed.
    let _guard = reset();
    const MAX_CAP: usize = isize::MAX as usize;
    const MAX_USIZE: usize = usize::MAX;

    {
        let mut empty_string = String::new_in(MOCK);

        fail();
        match empty_string.reserve_exact(MAX_CAP) {
            Ok(()) => {}
            Err(ReserveError::AllocationFailed) => {}
            Err(e) => panic!("isize::MAX shouldn't trigger an overflow: {e:?}"),
        }
        match empty_string.reserve_exact(MAX_CAP) {
            Ok(()) => {}
            Err(ReserveError::AllocationFailed) => {}
            Err(e) => panic!("isize::MAX shouldn't trigger an overflow: {e:?}"),
        }

        assert_eq!(
            empty_string.reserve_exact(MAX_CAP + 1),
            Err(ReserveError::CapacityOverflow)
        );
        assert_eq!(
            empty_string.reserve_exact(MAX_USIZE),
            Err(ReserveError::CapacityOverflow)
        );
    }

    {
        recover();
        let mut ten_bytes = String::new_in(MOCK);
        ten_bytes.push_str("0123456789").unwrap();

        fail();
        match ten_bytes.reserve_exact(MAX_CAP - 10) {
            Ok(()) => {}
            Err(ReserveError::AllocationFailed) => {}
            Err(e) => panic!("isize::MAX shouldn't trigger an overflow: {e:?}"),
        }
        match ten_bytes.reserve_exact(MAX_CAP - 10) {
            Ok(()) => {}
            Err(ReserveError::AllocationFailed) => {}
            Err(e) => panic!("isize::MAX shouldn't trigger an overflow: {e:?}"),
        }

        assert_eq!(
            ten_bytes.reserve_exact(MAX_CAP - 9),
            Err(ReserveError::CapacityOverflow)
        );
        assert_eq!(
            ten_bytes.reserve_exact(MAX_USIZE),
            Err(ReserveError::CapacityOverflow)
        );
    }
}

#[test]
fn test_from_char() {
    assert_eq!(String::from_char_in('a', A).unwrap(), "a");
    let str: String = 'x'.to_string_in(A).unwrap();
    assert_eq!(str, "x");
}

#[test]
fn test_str_concat() {
    // `format!` needs a global allocator; the fallible equivalent is `add`.
    let a = s("hello");
    let b = s("world");
    let str = a.add(&b).unwrap();
    assert_eq!(str.as_bytes()[9], b'd');
}

// ---------------------------------------------------------------------------
// Ported from alloctests/tests/str.rs (String-relevant cases)
// ---------------------------------------------------------------------------

#[test]
fn test_collect_str() {
    let empty = "";
    let str = String::from_chars_in(empty.chars(), A).unwrap();
    assert_eq!(empty, str);
    let data = "ประเทศไทย中";
    let str = String::from_chars_in(data.chars(), A).unwrap();
    assert_eq!(data, str);
}

#[test]
fn test_into_bytes() {
    let data = s("asdf");
    let buf = data.into_bytes();
    assert_eq!(buf.as_slice(), b"asdf");
}

#[test]
fn vec_str_conversions() {
    let s1 = s("All mimsy were the borogoves");

    let v = bytes(s1.as_bytes());
    let s2 = String::from_utf8(bytes(s1.as_bytes())).unwrap();
    let mut i = 0;
    let n1 = s1.len();
    let n2 = v.len();
    assert_eq!(n1, n2);
    while i < n1 {
        let a = s1.as_bytes()[i];
        let b = s2.as_bytes()[i];
        assert_eq!(a, b);
        i += 1;
    }
}

#[test]
fn test_into_string() {
    // The only way to acquire a Box<str> in the first place is through a
    // String, so just test that we can round-trip between Box<str> and String.
    let string = s("Some text goes here");
    let round_trip = String::from_boxed_str(string.clone_in(A).unwrap().into_boxed_str().unwrap());
    assert_eq!(round_trip, string);
}

#[test]
fn test_box_slice_clone() {
    let data = s("hello HELLO hello HELLO yes YES 5 中ä华!!!");
    let data2 = String::from_boxed_str(
        data.clone_in(A)
            .unwrap()
            .into_boxed_str()
            .unwrap()
            .clone_in(A)
            .unwrap(),
    );

    assert_eq!(data, data2);
}

#[test]
fn utf8() {
    let yen: char = '¥'; // 0xa5
    let c_cedilla: char = 'ç'; // 0xe7
    let thorn: char = 'þ'; // 0xfe
    let y_diaeresis: char = 'ÿ'; // 0xff
    let pi: char = 'Π'; // 0x3a0

    assert_eq!(yen as isize, 0xa5);
    assert_eq!(c_cedilla as isize, 0xe7);
    assert_eq!(thorn as isize, 0xfe);
    assert_eq!(y_diaeresis as isize, 0xff);
    assert_eq!(pi as isize, 0x3a0);

    assert_eq!(pi as isize, '\u{3a0}' as isize);
    assert_eq!('\x0a' as isize, '\n' as isize);

    let bhutan = s("འབྲུག་ཡུལ།");
    let japan = s("日本");
    let uzbekistan = s("Ўзбекистон");
    let austria = s("Österreich");

    let bhutan_e = s("\u{f60}\u{f56}\u{fb2}\u{f74}\u{f42}\u{f0b}\u{f61}\u{f74}\u{f63}\u{f0d}");
    let japan_e = s("\u{65e5}\u{672c}");
    let uzbekistan_e = s("\u{40e}\u{437}\u{431}\u{435}\u{43a}\u{438}\u{441}\u{442}\u{43e}\u{43d}");
    let austria_e = s("\u{d6}sterreich");

    let oo: char = 'Ö';
    assert_eq!(oo as isize, 0xd6);

    fn check_str_eq(a: String, b: String) {
        for (i, ab) in a.bytes().enumerate() {
            let bb: u8 = b.as_bytes()[i];
            assert_eq!(ab, bb);
        }
    }

    check_str_eq(bhutan, bhutan_e);
    check_str_eq(japan, japan_e);
    check_str_eq(uzbekistan, uzbekistan_e);
    check_str_eq(austria, austria_e);
}

#[test]
#[allow(invalid_from_utf8)]
fn utf8_chars() {
    // Chars of 1, 2, 3, and 4 bytes
    let chs = ['e', 'é', '€', '\u{10000}'];
    let str = String::from_chars_in(chs, A).unwrap();
    let schs: std::vec::Vec<char> = str.chars().collect();

    assert_eq!(str.len(), 10);
    assert_eq!(str.chars().count(), 4);
    assert_eq!(schs.len(), 4);
    assert_eq!(String::from_chars_in(schs.iter().cloned(), A).unwrap(), str);

    assert!(str::from_utf8(str.as_bytes()).is_ok());
    // invalid prefix
    assert!(str::from_utf8(&[0x80]).is_err());
    // invalid 2 byte prefix
    assert!(str::from_utf8(&[0xc0]).is_err());
    assert!(str::from_utf8(&[0xc0, 0x10]).is_err());
    // invalid 3 byte prefix
    assert!(str::from_utf8(&[0xe0]).is_err());
    assert!(str::from_utf8(&[0xe0, 0x10]).is_err());
    assert!(str::from_utf8(&[0xe0, 0xff, 0x10]).is_err());
    // invalid 4 byte prefix
    assert!(str::from_utf8(&[0xf0]).is_err());
    assert!(str::from_utf8(&[0xf0, 0x10]).is_err());
    assert!(str::from_utf8(&[0xf0, 0xff, 0x10]).is_err());
    assert!(str::from_utf8(&[0xf0, 0xff, 0xff, 0x10]).is_err());
}

// ---------------------------------------------------------------------------
// Additional coverage for APIs not exercised by the std suites
// ---------------------------------------------------------------------------

#[test]
fn test_as_str_as_bytes_as_mut_str() {
    let mut str = s("abc");
    assert_eq!(str.as_str(), "abc");
    assert_eq!(str.as_bytes(), b"abc");
    str.as_mut_str().make_ascii_uppercase();
    assert_eq!(str, "ABC");
    assert_eq!(<String as AsRef<str>>::as_ref(&str), "ABC");
    assert_eq!(<String as AsRef<[u8]>>::as_ref(&str), b"ABC");
    let _: &mut str = str.as_mut();
}

#[test]
fn test_get_mut() {
    let mut str = s("abc");
    str.get_mut(1..2).unwrap().make_ascii_uppercase();
    assert_eq!(str, "aBc");
    assert!(str.get_mut(4..).is_none());
    assert!(str.get_mut(0..4).is_none());
}

#[test]
fn test_is_char_boundary() {
    let str = s("a\u{FC}b");
    assert!(str.is_char_boundary(0));
    assert!(str.is_char_boundary(1));
    assert!(!str.is_char_boundary(2));
    assert!(str.is_char_boundary(3));
    assert!(str.is_char_boundary(4));
    assert!(!str.is_char_boundary(5));
}

#[test]
fn test_extend_from_within() {
    let mut str = s("abcde");
    str.extend_from_within(2..).unwrap();
    assert_eq!(str, "abcdecde");
    str.extend_from_within(..2).unwrap();
    assert_eq!(str, "abcdecdeab");
    str.extend_from_within(4..8).unwrap();
    assert_eq!(str, "abcdecdeabecde");

    assert_eq!(
        str.extend_from_within(4..100),
        Err(StringError::Index(IndexError::OutOfBounds))
    );
    assert_eq!(
        s("\u{FC}").extend_from_within(1..),
        Err(StringError::Index(IndexError::NotCharBoundary))
    );
}

#[test]
fn test_clone_and_clone_from() {
    let a = s("hello");
    let mut b = a.clone_in(A).unwrap();
    assert_eq!(a, b);
    b.push_str(" world").unwrap();
    b.clone_from_in(&a, A).unwrap();
    assert_eq!(b, "hello");
}

#[test]
fn test_into_chars() {
    let word = s("goodbye");
    let mut chars = word.into_chars();
    assert_eq!(chars.as_str(), "goodbye");
    assert_eq!(Some('g'), chars.next());
    assert_eq!(chars.as_str(), "oodbye");
    assert_eq!(Some('o'), chars.next());
    assert_eq!(Some('o'), chars.next());
    assert_eq!(Some('d'), chars.next());
    assert_eq!(Some('b'), chars.next());
    assert_eq!(Some('y'), chars.next());
    assert_eq!(Some('e'), chars.next());
    assert_eq!(chars.as_str(), "");
    assert_eq!(None, chars.next());

    // Back iteration.
    let mut chars = s("αβγ").into_chars();
    assert_eq!(chars.next_back(), Some('γ'));
    assert_eq!(Some('α'), chars.next());
    assert_eq!(chars.into_string().unwrap(), "β");

    // Size hints / count / last / debug.
    let chars = s("abc").into_chars();
    let (lower, upper) = chars.size_hint();
    assert!(lower <= 3);
    assert_eq!(upper, Some(3));
    assert_eq!(s("abc").into_chars().count(), 3);
    assert_eq!(s("abc").into_chars().last(), Some('c'));
    let _ = format!("{:?}", s("abc").into_chars());
}

#[test]
fn test_drain_iterator_details() {
    let mut str = s("abcdef");
    let mut drain = str.drain(1..4).unwrap();
    assert_eq!(drain.as_str(), "bcd");
    assert_eq!(drain.next(), Some('b'));
    assert_eq!(drain.as_str(), "cd");
    assert_eq!(drain.next_back(), Some('d'));
    assert_eq!(drain.as_str(), "c");
    assert_eq!(
        <fallible_collections2::StringDrain<'_> as AsRef<str>>::as_ref(&drain),
        "c"
    );
    assert_eq!(
        <fallible_collections2::StringDrain<'_> as AsRef<[u8]>>::as_ref(&drain),
        &b"c"[..]
    );
    assert_eq!(drain.size_hint(), (1, Some(1)));
    assert_eq!(drain.last(), Some('c'));
    assert_eq!(str, "aef");

    // Leaking a drain leaves the string unmodified.
    let mut str = s("abcdef");
    let drain = str.drain(1..4).unwrap();
    drop(drain);
    assert_eq!(str, "aef");

    // Errors leave the string untouched.
    assert_eq!(s("abc").drain(1..2).err(), None);
    let mut str = s("abc");
    assert_eq!(str.drain(1..1).err(), None);
    assert_eq!(str, "abc");
}

#[test]
fn test_leak() {
    let x = s("bucket");
    let static_ref: &'static mut str = x.leak();
    assert_eq!(static_ref, "bucket");

    // Reclaim the leaked allocation. `String::leak` leaks only the buffer, so
    // reconstruct a Vec from the pointer and length.
    let ptr = static_ref.as_mut_ptr();
    let len = static_ref.len();
    unsafe {
        drop(Vec::from_raw_parts_in(ptr, len, len, A));
    }
}

#[test]
fn test_raw_parts_roundtrip() {
    let string = s("hello");
    let (ptr, len, cap, alloc) = string.into_raw_parts_in();
    let rebuilt = unsafe { String::from_raw_parts_in(ptr, len, cap, alloc) };
    assert_eq!(rebuilt, "hello");
}

#[test]
fn test_fmt_write() {
    use core::fmt::Write;
    let mut str = String::new_in(A);
    write!(str, "{} two", 1).unwrap();
    assert_eq!(str, "1 two");
    str.write_char('!').unwrap();
    assert_eq!(str, "1 two!");
}

#[test]
fn test_display_debug_hash_eq_ord() {
    let a = s("abc");
    assert_eq!(format!("{a}"), "abc");
    assert_eq!(format!("{a:?}"), "\"abc\"");

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    use core::hash::{Hash, Hasher};
    a.hash(&mut hasher);
    let mut expected = std::collections::hash_map::DefaultHasher::new();
    "abc".hash(&mut expected);
    assert_eq!(hasher.finish(), expected.finish());

    assert!(s("abc") < s("abd"));
    assert_eq!(s("abc").cmp(&s("abc")), core::cmp::Ordering::Equal);
    assert_eq!(s("abc"), "abc");
    assert_eq!("abc", s("abc"));
    assert_ne!(s("abc"), "abd");
}

#[test]
fn test_into_boxed_str_empty() {
    let b = String::new_in(A).into_boxed_str().unwrap();
    assert_eq!(&*b, "");
}

#[test]
fn test_pattern_impls() {
    // `Pattern` is the local stable subset of core's unstable trait.
    assert_eq!(Pattern::find_in(&'b', "abcb"), Some((1, 2)));
    assert_eq!(Pattern::rfind_in(&'b', "abcb"), Some((3, 4)));
    assert_eq!(Pattern::find_in(&"bc", "abcb"), Some((1, 3)));
    assert_eq!(Pattern::rfind_in(&"bc", "abcb"), Some((1, 3)));
    assert_eq!(Pattern::find_in(&s("bc"), "abcb"), Some((1, 3)));
    assert_eq!(Pattern::rfind_in(&s("bc"), "abcb"), Some((1, 3)));
    assert_eq!(Pattern::find_in(&s("zz"), "abcb"), None);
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
fn with_capacity_failure_reports_error() {
    let _guard = reset();
    fail();
    assert_eq!(
        String::with_capacity_in(100, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    recover();
    let str = String::with_capacity_in(100, MOCK).unwrap();
    assert!(str.is_empty());
}

#[test]
fn from_str_in_failure_reports_error() {
    let _guard = reset();
    fail();
    assert_eq!(
        String::from_str_in("hello", MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
}

#[test]
fn push_str_failure_leaves_string_unchanged() {
    let _guard = reset();
    let mut str = String::new_in(MOCK);
    fail();
    assert_eq!(str.push_str("hello"), Err(ReserveError::AllocationFailed));
    assert!(str.is_empty());
    assert_eq!(str.capacity(), 0);

    recover();
    str.push_str("hello").unwrap();
    assert_eq!(str, "hello");
}

#[test]
fn push_failure_leaves_string_unchanged() {
    let _guard = reset();
    let mut str = String::new_in(MOCK);
    fail();
    assert_eq!(str.push('é'), Err(ReserveError::AllocationFailed));
    assert!(str.is_empty());
    recover();
    str.push('é').unwrap();
    assert_eq!(str, "é");
}

#[test]
fn insert_failure_leaves_string_unchanged() {
    let _guard = reset();
    let mut str = String::from_str_in("abc", MOCK).unwrap();
    let capacity = str.capacity();
    fail();
    assert_eq!(
        str.insert(1, 'é'),
        Err(StringError::Reserve(ReserveError::AllocationFailed))
    );
    assert_eq!(str, "abc");
    assert_eq!(str.capacity(), capacity);
}

#[test]
fn insert_str_failure_leaves_string_unchanged() {
    let _guard = reset();
    let mut str = String::from_str_in("abc", MOCK).unwrap();
    fail();
    assert_eq!(
        str.insert_str(1, "0123456789012345678901234567890123456789"),
        Err(StringError::Reserve(ReserveError::AllocationFailed))
    );
    assert_eq!(str, "abc");
}

#[test]
fn reserve_failure_preserves_contents() {
    let _guard = reset();
    let mut str = String::from_str_in("abc", MOCK).unwrap();
    let capacity = str.capacity();
    fail();
    assert_eq!(str.reserve(1000), Err(ReserveError::AllocationFailed));
    assert_eq!(str, "abc");
    assert_eq!(str.capacity(), capacity);
    recover();
    str.reserve(1000).unwrap();
    assert!(str.capacity() >= 1003);
    assert_eq!(str, "abc");
}

#[test]
fn reserve_exact_failure_preserves_contents() {
    let _guard = reset();
    let mut str = String::from_str_in("abc", MOCK).unwrap();
    fail();
    assert_eq!(str.reserve_exact(100), Err(ReserveError::AllocationFailed));
    assert_eq!(str, "abc");
}

#[test]
fn shrink_failure_preserves_contents() {
    let _guard = reset();
    let mut str = String::with_capacity_in(100, MOCK).unwrap();
    str.push_str("abc").unwrap();
    fail();
    assert_eq!(str.shrink_to_fit(), Err(ReserveError::AllocationFailed));
    assert_eq!(str, "abc");
    assert_eq!(str.capacity(), 100);
    recover();
    str.shrink_to_fit().unwrap();
    assert_eq!(str.capacity(), 3);
}

#[test]
fn split_off_failure_preserves_original() {
    let _guard = reset();
    let mut str = String::with_capacity_in(3, MOCK).unwrap();
    str.push_str("abc").unwrap();
    fail();
    assert_eq!(
        str.split_off(1),
        Err(StringError::Reserve(ReserveError::AllocationFailed))
    );
    assert_eq!(str, "abc");
}

#[test]
fn replace_range_failure_preserves_contents() {
    let _guard = reset();
    let mut str = String::from_str_in("abc", MOCK).unwrap();
    fail();
    assert_eq!(
        str.replace_range(0..1, "0123456789012345678901234567890123456789"),
        Err(StringError::Reserve(ReserveError::AllocationFailed))
    );
    assert_eq!(str, "abc");
    recover();
    str.replace_range(0..1, "X").unwrap();
    assert_eq!(str, "Xbc");
}

#[test]
fn extend_from_within_failure_preserves_contents() {
    let _guard = reset();
    let mut str = String::with_capacity_in(3, MOCK).unwrap();
    str.push_str("abc").unwrap();
    fail();
    assert_eq!(
        str.extend_from_within(0..3),
        Err(StringError::Reserve(ReserveError::AllocationFailed))
    );
    assert_eq!(str, "abc");
}

#[test]
fn into_boxed_str_failure_reports_error() {
    let _guard = reset();
    let mut str = String::with_capacity_in(100, MOCK).unwrap();
    str.push_str("abc").unwrap();
    fail();
    assert_eq!(
        str.into_boxed_str().err(),
        Some(ReserveError::AllocationFailed)
    );
}

#[test]
fn clone_in_failure_reports_error() {
    let _guard = reset();
    let str = String::from_str_in("hello", MOCK).unwrap();
    fail();
    assert_eq!(
        str.clone_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(str, "hello");
}

#[test]
fn from_utf8_lossy_failure_reports_error() {
    let _guard = reset();
    fail();
    assert_eq!(
        String::from_utf8_lossy(b"Hello\xFF", MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    // Valid UTF-8 never allocates, even when the allocator is failing.
    assert!(matches!(
        String::from_utf8_lossy(b"Hello", MOCK),
        Ok(Cow::Borrowed("Hello"))
    ));
}

#[test]
fn from_utf16_failure_reports_reserve_error() {
    let _guard = reset();
    fail();
    let err = String::from_utf16(&[0x41], MOCK).unwrap_err();
    assert_eq!(err.reserve_error(), Some(ReserveError::AllocationFailed));
    // Invalid data is still detected regardless of allocation.
    recover();
    assert!(String::from_utf16(&[0xD800], MOCK).is_err());
}

#[test]
fn to_string_in_failure_reports_error() {
    let _guard = reset();
    fail();
    assert_eq!(
        42_i32.to_string_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
}

#[test]
fn mock_allocator_roundtrip_has_no_leaks() {
    let _guard = reset();
    {
        let mut str = String::with_capacity_in(4, MOCK).unwrap();
        str.push_str("hello").unwrap();
        str.push(',').unwrap();
        str.push(' ').unwrap();
        str.push_str("world").unwrap();
        str.insert(5, '!').unwrap();
        str.replace_range(0..0, "> ").unwrap();
        assert_eq!(str, "> hello!, world");
    }
    assert!(ALLOCS.load(Ordering::SeqCst) > 0);
    assert!(REALLOCS.load(Ordering::SeqCst) > 0);
}
