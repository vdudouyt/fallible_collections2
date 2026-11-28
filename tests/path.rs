//! Ported and adapted from rust-lang/rust 1.99.0
//! (`library/std/tests/path.rs`), dual-licensed MIT OR Apache-2.0.
//!
//! Unix (`bytes` backend) tests are enabled. Windows/Cygwin-specific tests and
//! APIs that need `std` (`absolute`, `canonicalize`, `Rc`/`Arc`, `Cow`,
//! `Clone`/`ToOwned`) are documented in `tests/path_EXCLUSIONS.md`.

use core::cmp::Ordering;
use std::hash::{DefaultHasher, Hash, Hasher};

use fallible_collections2::{
    Alloc, Box, Component, OsStr, OsString, Path, PathBuf, PathError, ReserveError,
};

/// Test-only helper: an owned path allocated by the system allocator.
fn pb(s: &str) -> PathBuf {
    PathBuf::from_str_in(s, Alloc::SYSTEM).unwrap()
}

/// Test-only helper: an owned OS string allocated by the system allocator.
fn os(s: &str) -> OsString {
    OsString::from_str_in(s, Alloc::SYSTEM).unwrap()
}

macro_rules! t (
    ($path:expr, iter: $iter:expr) => (
        {
            let path = Path::new($path);

            let comps = path.iter()
                .map(|p| p.to_str().unwrap().to_string())
                .collect::<Vec<String>>();
            let exp: &[&str] = &$iter;
            let exps = exp.iter().map(|s| s.to_string()).collect::<Vec<String>>();
            assert!(comps == exps, "iter: Expected {:?}, found {:?}",
                    exps, comps);

            let comps = Path::new($path).iter().rev()
                .map(|p| p.to_str().unwrap().to_string())
                .collect::<Vec<String>>();
            let exps = exps.into_iter().rev().collect::<Vec<String>>();
            assert!(comps == exps, "iter().rev(): Expected {:?}, found {:?}",
                    exps, comps);
        }
    );

    ($path:expr, has_root: $has_root:expr, is_absolute: $is_absolute:expr) => (
        {
            let path = Path::new($path);

            let act_root = path.has_root();
            assert!(act_root == $has_root, "has_root: Expected {:?}, found {:?}",
                    $has_root, act_root);

            let act_abs = path.is_absolute();
            assert!(act_abs == $is_absolute, "is_absolute: Expected {:?}, found {:?}",
                    $is_absolute, act_abs);
        }
    );

    ($path:expr, parent: $parent:expr, file_name: $file:expr) => (
        {
            let path = Path::new($path);

            let parent = path.parent().map(|p| p.to_str().unwrap());
            let exp_parent: Option<&str> = $parent;
            assert!(parent == exp_parent, "parent: Expected {:?}, found {:?}",
                    exp_parent, parent);

            let file = path.file_name().map(|p| p.to_str().unwrap());
            let exp_file: Option<&str> = $file;
            assert!(file == exp_file, "file_name: Expected {:?}, found {:?}",
                    exp_file, file);
        }
    );

    ($path:expr, file_stem: $file_stem:expr, extension: $extension:expr) => (
        {
            let path = Path::new($path);

            let stem = path.file_stem().map(|p| p.to_str().unwrap());
            let exp_stem: Option<&str> = $file_stem;
            assert!(stem == exp_stem, "file_stem: Expected {:?}, found {:?}",
                    exp_stem, stem);

            let ext = path.extension().map(|p| p.to_str().unwrap());
            let exp_ext: Option<&str> = $extension;
            assert!(ext == exp_ext, "extension: Expected {:?}, found {:?}",
                    exp_ext, ext);
        }
    );

    ($path:expr, file_prefix: $file_prefix:expr, extension: $extension:expr) => (
        {
            let path = Path::new($path);

            let prefix = path.file_prefix().map(|p| p.to_str().unwrap());
            let exp_prefix: Option<&str> = $file_prefix;
            assert!(prefix == exp_prefix, "file_prefix: Expected {:?}, found {:?}",
                    exp_prefix, prefix);

            let ext = path.extension().map(|p| p.to_str().unwrap());
            let exp_ext: Option<&str> = $extension;
            assert!(ext == exp_ext, "extension: Expected {:?}, found {:?}",
                    exp_ext, ext);
        }
    );

    ($path:expr, iter: $iter:expr,
                 has_root: $has_root:expr, is_absolute: $is_absolute:expr,
                 parent: $parent:expr, file_name: $file:expr,
                 file_stem: $file_stem:expr, extension: $extension:expr,
                 file_prefix: $file_prefix:expr) => (
        {
            t!($path, iter: $iter);
            t!($path, has_root: $has_root, is_absolute: $is_absolute);
            t!($path, parent: $parent, file_name: $file);
            t!($path, file_stem: $file_stem, extension: $extension);
            t!($path, file_prefix: $file_prefix, extension: $extension);
        }
    );
);

#[test]
pub fn test_decompositions_unix() {
    t!("",
    iter: [],
    has_root: false,
    is_absolute: false,
    parent: None,
    file_name: None,
    file_stem: None,
    extension: None,
    file_prefix: None
    );

    t!("foo",
    iter: ["foo"],
    has_root: false,
    is_absolute: false,
    parent: Some(""),
    file_name: Some("foo"),
    file_stem: Some("foo"),
    extension: None,
    file_prefix: Some("foo")
    );

    t!("/",
    iter: ["/"],
    has_root: true,
    is_absolute: true,
    parent: None,
    file_name: None,
    file_stem: None,
    extension: None,
    file_prefix: None
    );

    t!("/foo",
    iter: ["/", "foo"],
    has_root: true,
    is_absolute: true,
    parent: Some("/"),
    file_name: Some("foo"),
    file_stem: Some("foo"),
    extension: None,
    file_prefix: Some("foo")
    );

    t!("foo/",
    iter: ["foo"],
    has_root: false,
    is_absolute: false,
    parent: Some(""),
    file_name: Some("foo"),
    file_stem: Some("foo"),
    extension: None,
    file_prefix: Some("foo")
    );

    t!("/foo/",
    iter: ["/", "foo"],
    has_root: true,
    is_absolute: true,
    parent: Some("/"),
    file_name: Some("foo"),
    file_stem: Some("foo"),
    extension: None,
    file_prefix: Some("foo")
    );

    t!("foo/bar",
    iter: ["foo", "bar"],
    has_root: false,
    is_absolute: false,
    parent: Some("foo"),
    file_name: Some("bar"),
    file_stem: Some("bar"),
    extension: None,
    file_prefix: Some("bar")
    );

    t!("/foo/bar",
    iter: ["/", "foo", "bar"],
    has_root: true,
    is_absolute: true,
    parent: Some("/foo"),
    file_name: Some("bar"),
    file_stem: Some("bar"),
    extension: None,
    file_prefix: Some("bar")
    );

    t!("///foo///",
    iter: ["/", "foo"],
    has_root: true,
    is_absolute: true,
    parent: Some("/"),
    file_name: Some("foo"),
    file_stem: Some("foo"),
    extension: None,
    file_prefix: Some("foo")
    );

    t!("///foo///bar",
    iter: ["/", "foo", "bar"],
    has_root: true,
    is_absolute: true,
    parent: Some("///foo"),
    file_name: Some("bar"),
    file_stem: Some("bar"),
    extension: None,
    file_prefix: Some("bar")
    );

    t!("./.",
    iter: ["."],
    has_root: false,
    is_absolute: false,
    parent: Some(""),
    file_name: None,
    file_stem: None,
    extension: None,
    file_prefix: None
    );

    t!("/..",
    iter: ["/", ".."],
    has_root: true,
    is_absolute: true,
    parent: Some("/"),
    file_name: None,
    file_stem: None,
    extension: None,
    file_prefix: None
    );

    t!("../",
    iter: [".."],
    has_root: false,
    is_absolute: false,
    parent: Some(""),
    file_name: None,
    file_stem: None,
    extension: None,
    file_prefix: None
    );

    t!("foo/.",
    iter: ["foo"],
    has_root: false,
    is_absolute: false,
    parent: Some(""),
    file_name: Some("foo"),
    file_stem: Some("foo"),
    extension: None,
    file_prefix: Some("foo")
    );

    t!("foo/..",
    iter: ["foo", ".."],
    has_root: false,
    is_absolute: false,
    parent: Some("foo"),
    file_name: None,
    file_stem: None,
    extension: None,
    file_prefix: None
    );

    t!("foo/./",
    iter: ["foo"],
    has_root: false,
    is_absolute: false,
    parent: Some(""),
    file_name: Some("foo"),
    file_stem: Some("foo"),
    extension: None,
    file_prefix: Some("foo")
    );

    t!("foo/./bar",
    iter: ["foo", "bar"],
    has_root: false,
    is_absolute: false,
    parent: Some("foo"),
    file_name: Some("bar"),
    file_stem: Some("bar"),
    extension: None,
    file_prefix: Some("bar")
    );

    t!("foo/../",
    iter: ["foo", ".."],
    has_root: false,
    is_absolute: false,
    parent: Some("foo"),
    file_name: None,
    file_stem: None,
    extension: None,
    file_prefix: None
    );

    t!("foo/../bar",
    iter: ["foo", "..", "bar"],
    has_root: false,
    is_absolute: false,
    parent: Some("foo/.."),
    file_name: Some("bar"),
    file_stem: Some("bar"),
    extension: None,
    file_prefix: Some("bar")
    );

    t!("./a",
    iter: [".", "a"],
    has_root: false,
    is_absolute: false,
    parent: Some("."),
    file_name: Some("a"),
    file_stem: Some("a"),
    extension: None,
    file_prefix: Some("a")
    );

    t!(".",
    iter: ["."],
    has_root: false,
    is_absolute: false,
    parent: Some(""),
    file_name: None,
    file_stem: None,
    extension: None,
    file_prefix: None
    );

    t!("./",
    iter: ["."],
    has_root: false,
    is_absolute: false,
    parent: Some(""),
    file_name: None,
    file_stem: None,
    extension: None,
    file_prefix: None
    );

    t!("a/b",
    iter: ["a", "b"],
    has_root: false,
    is_absolute: false,
    parent: Some("a"),
    file_name: Some("b"),
    file_stem: Some("b"),
    extension: None,
    file_prefix: Some("b")
    );

    t!("a//b",
    iter: ["a", "b"],
    has_root: false,
    is_absolute: false,
    parent: Some("a"),
    file_name: Some("b"),
    file_stem: Some("b"),
    extension: None,
    file_prefix: Some("b")
    );

    t!("a/./b",
    iter: ["a", "b"],
    has_root: false,
    is_absolute: false,
    parent: Some("a"),
    file_name: Some("b"),
    file_stem: Some("b"),
    extension: None,
    file_prefix: Some("b")
    );

    t!("a/b/c",
    iter: ["a", "b", "c"],
    has_root: false,
    is_absolute: false,
    parent: Some("a/b"),
    file_name: Some("c"),
    file_stem: Some("c"),
    extension: None,
    file_prefix: Some("c")
    );

    t!(".foo",
    iter: [".foo"],
    has_root: false,
    is_absolute: false,
    parent: Some(""),
    file_name: Some(".foo"),
    file_stem: Some(".foo"),
    extension: None,
    file_prefix: Some(".foo")
    );

    t!("a/.foo",
    iter: ["a", ".foo"],
    has_root: false,
    is_absolute: false,
    parent: Some("a"),
    file_name: Some(".foo"),
    file_stem: Some(".foo"),
    extension: None,
    file_prefix: Some(".foo")
    );

    t!("a/.rustfmt.toml",
    iter: ["a", ".rustfmt.toml"],
    has_root: false,
    is_absolute: false,
    parent: Some("a"),
    file_name: Some(".rustfmt.toml"),
    file_stem: Some(".rustfmt"),
    extension: Some("toml"),
    file_prefix: Some(".rustfmt")
    );

    t!("a/.x.y.z",
    iter: ["a", ".x.y.z"],
    has_root: false,
    is_absolute: false,
    parent: Some("a"),
    file_name: Some(".x.y.z"),
    file_stem: Some(".x.y"),
    extension: Some("z"),
    file_prefix: Some(".x")
    );
}

#[test]
pub fn test_stem_ext() {
    t!("foo", file_stem: Some("foo"), extension: None);
    t!("foo.", file_stem: Some("foo"), extension: Some(""));
    t!(".foo", file_stem: Some(".foo"), extension: None);
    t!("foo.txt", file_stem: Some("foo"), extension: Some("txt"));
    t!(
        "foo.bar.txt",
        file_stem: Some("foo.bar"),
        extension: Some("txt")
    );
    t!("foo.bar.", file_stem: Some("foo.bar"), extension: Some(""));
    t!(".", file_stem: None, extension: None);
    t!("..", file_stem: None, extension: None);
    t!(".x.y.z", file_stem: Some(".x.y"), extension: Some("z"));
    t!("..x.y.z", file_stem: Some("..x.y"), extension: Some("z"));
    t!("", file_stem: None, extension: None);
}

#[test]
pub fn test_prefix_ext() {
    t!("foo", file_prefix: Some("foo"), extension: None);
    t!("foo.", file_prefix: Some("foo"), extension: Some(""));
    t!(".foo", file_prefix: Some(".foo"), extension: None);
    t!("foo.txt", file_prefix: Some("foo"), extension: Some("txt"));
    t!("foo.bar.txt", file_prefix: Some("foo"), extension: Some("txt"));
    t!("foo.bar.", file_prefix: Some("foo"), extension: Some(""));
    t!(".", file_prefix: None, extension: None);
    t!("..", file_prefix: None, extension: None);
    t!(".x.y.z", file_prefix: Some(".x"), extension: Some("z"));
    t!("..x.y.z", file_prefix: Some("."), extension: Some("z"));
    t!("", file_prefix: None, extension: None);
}

#[test]
pub fn test_push() {
    macro_rules! tp (
        ($path:expr, $push:expr, $expected:expr) => ({
            let mut actual = pb($path);
            actual.push($push).unwrap();
            assert!(actual.to_str() == Some($expected),
                    "pushing {:?} onto {:?}: Expected {:?}, got {:?}",
                    $push, $path, $expected, actual.to_str().unwrap());
        });
    );

    tp!("", "foo", "foo");
    tp!("foo", "bar", "foo/bar");
    tp!("foo/", "bar", "foo/bar");
    tp!("foo//", "bar", "foo//bar");
    tp!("foo/.", "bar", "foo/./bar");
    tp!("foo./.", "bar", "foo././bar");
    tp!("foo", "", "foo/");
    tp!("foo", ".", "foo/.");
    tp!("foo", "..", "foo/..");
    tp!("foo", "/", "/");
    tp!("/foo/bar", "/", "/");
    tp!("/foo/bar", "/baz", "/baz");
    tp!("/foo/bar", "./baz", "/foo/bar/./baz");
}

#[test]
pub fn test_pop() {
    macro_rules! tp (
        ($path:expr, $expected:expr, $output:expr) => ({
            let mut actual = pb($path);
            let output = actual.pop();
            assert!(actual.to_str() == Some($expected) && output == $output,
                    "popping from {:?}: Expected {:?}/{:?}, got {:?}/{:?}",
                    $path, $expected, $output,
                    actual.to_str().unwrap(), output);
        });
    );

    tp!("", "", false);
    tp!("/", "/", false);
    tp!("foo", "", true);
    tp!(".", "", true);
    tp!("/foo", "/", true);
    tp!("/foo/bar", "/foo", true);
    tp!("foo/bar", "foo", true);
    tp!("foo/.", "", true);
    tp!("foo//bar", "foo", true);
}

#[test]
pub fn test_set_file_name() {
    macro_rules! tfn (
        ($path:expr, $file:expr, $expected:expr) => ({
            let mut p = pb($path);
            p.set_file_name($file).unwrap();
            assert!(p.to_str() == Some($expected),
                    "setting file name of {:?} to {:?}: Expected {:?}, got {:?}",
                    $path, $file, $expected,
                    p.to_str().unwrap());
        });
    );

    tfn!("foo", "foo", "foo");
    tfn!("foo", "bar", "bar");
    tfn!("foo", "", "");
    tfn!("", "foo", "foo");
    tfn!(".", "foo", "./foo");
    tfn!("foo/", "bar", "bar");
    tfn!("foo/.", "bar", "bar");
    tfn!("..", "foo", "../foo");
    tfn!("foo/..", "bar", "foo/../bar");
    tfn!("/", "foo", "/foo");
}

#[test]
pub fn test_set_extension() {
    macro_rules! tfe (
        ($path:expr, $ext:expr, $expected:expr, $output:expr) => ({
            let mut p = pb($path);
            let output = p.set_extension($ext).unwrap();
            assert!(p.to_str() == Some($expected) && output == $output,
                    "setting extension of {:?} to {:?}: Expected {:?}/{:?}, got {:?}/{:?}",
                    $path, $ext, $expected, $output,
                    p.to_str().unwrap(), output);
        });
    );

    tfe!("foo", "txt", "foo.txt", true);
    tfe!("foo.bar", "txt", "foo.txt", true);
    tfe!("foo.bar.baz", "txt", "foo.bar.txt", true);
    tfe!(".test", "txt", ".test.txt", true);
    tfe!("foo.txt", "", "foo", true);
    tfe!("foo", "", "foo", true);
    tfe!("", "foo", "", false);
    tfe!(".", "foo", ".", false);
    tfe!("foo/", "bar", "foo.bar", true);
    tfe!("foo/.", "bar", "foo.bar", true);
    tfe!("..", "foo", "..", false);
    tfe!("foo/..", "bar", "foo/..", false);
    tfe!("/", "foo", "/", false);
}

#[test]
pub fn test_add_extension() {
    macro_rules! tfe (
        ($path:expr, $ext:expr, $expected:expr, $output:expr) => ({
            let mut p = pb($path);
            let output = p.add_extension($ext).unwrap();
            assert!(p.to_str() == Some($expected) && output == $output,
                    "adding extension of {:?} to {:?}: Expected {:?}/{:?}, got {:?}/{:?}",
                    $path, $ext, $expected, $output,
                    p.to_str().unwrap(), output);
        });
    );

    tfe!("foo", "txt", "foo.txt", true);
    tfe!("foo.bar", "txt", "foo.bar.txt", true);
    tfe!("foo.bar.baz", "txt", "foo.bar.baz.txt", true);
    tfe!(".test", "txt", ".test.txt", true);
    tfe!("foo.txt", "", "foo.txt", true);
    tfe!("foo", "", "foo", true);
    tfe!("", "foo", "", false);
    tfe!(".", "foo", ".", false);
    tfe!("foo/", "bar", "foo.bar", true);
    tfe!("foo/.", "bar", "foo.bar", true);
    tfe!("..", "foo", "..", false);
    tfe!("foo/..", "bar", "foo/..", false);
    tfe!("/", "foo", "/", false);
    tfe!("/foo.ext////", "bar", "/foo.ext.bar", true);
}

#[test]
pub fn test_with_extension() {
    macro_rules! twe (
        ($input:expr, $extension:expr, $expected:expr) => ({
            let input = Path::new($input);
            let output = input.with_extension_in($extension, Alloc::SYSTEM).unwrap();

            assert!(
                output.to_str() == Some($expected),
                "calling Path::new({:?}).with_extension({:?}): Expected {:?}, got {:?}",
                $input, $extension, $expected, output,
            );
        });
    );

    twe!("foo", "txt", "foo.txt");
    twe!("foo.bar", "txt", "foo.txt");
    twe!("foo.bar.baz", "txt", "foo.bar.txt");
    twe!(".test", "txt", ".test.txt");
    twe!("foo.txt", "", "foo");
    twe!("foo", "", "foo");
    twe!("", "foo", "");
    twe!(".", "foo", ".");
    twe!("foo/", "bar", "foo.bar");
    twe!("foo/.", "bar", "foo.bar");
    twe!("..", "foo", "..");
    twe!("foo/..", "bar", "foo/..");
    twe!("/", "foo", "/");
    twe!("aaa_aaa_aaa", "bbb_bbb", "aaa_aaa_aaa.bbb_bbb");
    twe!("bbb_bbb", "aaa_aaa_aaa", "bbb_bbb.aaa_aaa_aaa");
    twe!("ccc.aaa_aaa_aaa", "bbb_bbb", "ccc.bbb_bbb");
    twe!("ccc.bbb_bbb", "aaa_aaa_aaa", "ccc.aaa_aaa_aaa");
}

#[test]
pub fn test_with_added_extension() {
    macro_rules! twe (
        ($input:expr, $extension:expr, $expected:expr) => ({
            let input = Path::new($input);
            let output = input.with_added_extension_in($extension, Alloc::SYSTEM).unwrap();

            assert!(
                output.to_str() == Some($expected),
                "calling Path::new({:?}).with_added_extension({:?}): Expected {:?}, got {:?}",
                $input, $extension, $expected, output,
            );
        });
    );

    twe!("foo", "txt", "foo.txt");
    twe!("foo.bar", "txt", "foo.bar.txt");
    twe!("foo.bar.baz", "txt", "foo.bar.baz.txt");
    twe!(".test", "txt", ".test.txt");
    twe!("foo.txt", "", "foo.txt");
    twe!("foo", "", "foo");
    twe!("", "foo", "");
    twe!(".", "foo", ".");
    twe!("foo/", "bar", "foo.bar");
    twe!("foo/.", "bar", "foo.bar");
    twe!("..", "foo", "..");
    twe!("foo/..", "bar", "foo/..");
    twe!("/", "foo", "/");
    twe!("/foo.ext////", "bar", "/foo.ext.bar");
    twe!("aaa_aaa_aaa", "bbb_bbb", "aaa_aaa_aaa.bbb_bbb");
    twe!("bbb_bbb", "aaa_aaa_aaa", "bbb_bbb.aaa_aaa_aaa");
    twe!("ccc.aaa_aaa_aaa", "bbb_bbb", "ccc.aaa_aaa_aaa.bbb_bbb");
    twe!("ccc.bbb_bbb", "aaa_aaa_aaa", "ccc.bbb_bbb.aaa_aaa_aaa");
}

#[test]
fn test_eq_receivers() {
    let borrowed: &Path = Path::new("foo/bar");
    let mut owned = PathBuf::new_in(Alloc::SYSTEM);
    owned.push("foo").unwrap();
    owned.push("bar").unwrap();

    assert_eq!(borrowed, owned.as_path());
    assert_eq!(owned.as_path(), borrowed);
    assert_eq!(owned, pb("foo/bar"));
}

#[test]
pub fn test_compare() {
    fn hash<T: Hash>(t: T) -> u64 {
        let mut s = DefaultHasher::new();
        t.hash(&mut s);
        s.finish()
    }

    macro_rules! tc (
        ($path1:expr, $path2:expr, eq: $eq:expr,
         starts_with: $starts_with:expr, ends_with: $ends_with:expr,
         relative_from: $relative_from:expr) => ({
             let path1 = Path::new($path1);
             let path2 = Path::new($path2);

             let eq = path1 == path2;
             assert!(eq == $eq, "{:?} == {:?}, expected {:?}, got {:?}",
                     $path1, $path2, $eq, eq);
             assert!($eq == (hash(path1) == hash(path2)),
                     "{:?} == {:?}, expected {:?}, got {} and {}",
                     $path1, $path2, $eq, hash(path1), hash(path2));

             let starts_with = path1.starts_with(path2);
             assert!(starts_with == $starts_with,
                     "{:?}.starts_with({:?}), expected {:?}, got {:?}",
                     $path1, $path2, $starts_with, starts_with);

             let ends_with = path1.ends_with(path2);
             assert!(ends_with == $ends_with,
                     "{:?}.ends_with({:?}), expected {:?}, got {:?}",
                     $path1, $path2, $ends_with, ends_with);

             let relative_from = path1.strip_prefix(path2)
                                      .map(|p| p.to_str().unwrap())
                                      .ok();
             let exp: Option<&str> = $relative_from;
             assert!(relative_from == exp,
                     "{:?}.strip_prefix({:?}), expected {:?}, got {:?}",
                     $path1, $path2, exp, relative_from);
        });
    );

    tc!("", "", eq: true, starts_with: true, ends_with: true, relative_from: Some(""));
    tc!("foo", "", eq: false, starts_with: true, ends_with: true, relative_from: Some("foo"));
    tc!("", "foo", eq: false, starts_with: false, ends_with: false, relative_from: None);
    tc!("foo", "foo", eq: true, starts_with: true, ends_with: true, relative_from: Some(""));
    tc!("foo/", "foo", eq: true, starts_with: true, ends_with: true, relative_from: Some(""));
    tc!("foo//", "foo", eq: true, starts_with: true, ends_with: true, relative_from: Some(""));
    tc!("foo///", "foo", eq: true, starts_with: true, ends_with: true, relative_from: Some(""));
    tc!("foo/.", "foo", eq: true, starts_with: true, ends_with: true, relative_from: Some(""));
    tc!("foo/./bar", "foo/bar", eq: true, starts_with: true, ends_with: true, relative_from: Some(""));
    tc!("foo/.//bar", "foo/bar", eq: true, starts_with: true, ends_with: true, relative_from: Some(""));
    tc!("foo//./bar", "foo/bar", eq: true, starts_with: true, ends_with: true, relative_from: Some(""));
    tc!("foo/bar", "foo", eq: false, starts_with: true, ends_with: false, relative_from: Some("bar"));
    tc!("foo/bar", "foobar", eq: false, starts_with: false, ends_with: false, relative_from: None);
    tc!("foo/bar/baz", "foo/bar", eq: false, starts_with: true, ends_with: false, relative_from: Some("baz"));
    tc!("foo/bar", "foo/bar/baz", eq: false, starts_with: false, ends_with: false, relative_from: None);
    tc!("./foo/bar/", ".", eq: false, starts_with: true, ends_with: false, relative_from: Some("foo/bar"));
}

#[test]
fn test_components_debug() {
    let path = Path::new("/tmp");
    let mut components = path.components();

    let expected = "Components([RootDir, Normal(\"tmp\")])";
    assert_eq!(expected, format!("{components:?}"));

    let _ = components.next().unwrap();
    let expected = "Components([Normal(\"tmp\")])";
    assert_eq!(expected, format!("{components:?}"));

    let _ = components.next().unwrap();
    let expected = "Components([])";
    assert_eq!(expected, format!("{components:?}"));
}

#[test]
fn test_iter_debug() {
    let path = Path::new("/tmp");
    let mut iter = path.iter();

    let expected = "Iter([\"/\", \"tmp\"])";
    assert_eq!(expected, format!("{iter:?}"));

    let _ = iter.next().unwrap();
    let expected = "Iter([\"tmp\"])";
    assert_eq!(expected, format!("{iter:?}"));

    let _ = iter.next().unwrap();
    let expected = "Iter([])";
    assert_eq!(expected, format!("{iter:?}"));
}

#[test]
fn into_boxed() {
    let orig: &str = "some/sort/of/path";
    let path = Path::new(orig);
    let boxed: Box<Path> = path
        .to_path_buf_in(Alloc::SYSTEM)
        .unwrap()
        .into_boxed_path()
        .unwrap();
    assert_eq!(path, &*boxed);
    let path_buf = Path::into_path_buf(boxed);
    assert_eq!(&*path_buf, path);
}

#[test]
fn display_format_flags() {
    assert_eq!(format!("a{:#<5}b", Path::new("").display()), "a#####b");
    assert_eq!(format!("a{:#<5}b", Path::new("a").display()), "aa####b");
}

#[test]
fn display_path_with_padding_no_align() {
    assert_eq!(
        format!("{:10}", Path::new("/foo/bar").display()),
        "/foo/bar  "
    );
}

#[test]
fn display_path_with_padding_align_left() {
    assert_eq!(
        format!("{:<10}", Path::new("/foo/bar").display()),
        "/foo/bar  "
    );
}

#[test]
fn display_path_with_padding_align_right() {
    assert_eq!(
        format!("{:>10}", Path::new("/foo/bar").display()),
        "  /foo/bar"
    );
}

#[test]
fn display_path_with_padding_align_center() {
    assert_eq!(
        format!("{:^10}", Path::new("/foo/bar").display()),
        " /foo/bar "
    );
}

#[test]
fn test_ord() {
    macro_rules! ord(
        ($ord:ident, $left:expr, $right:expr) => ({
            let left = Path::new($left);
            let right = Path::new($right);
            assert_eq!(left.cmp(right), Ordering::$ord);
            if Ordering::$ord == Ordering::Equal {
                assert_eq!(left, right);

                let mut hasher = DefaultHasher::new();
                left.hash(&mut hasher);
                let left_hash = hasher.finish();
                hasher = DefaultHasher::new();
                right.hash(&mut hasher);
                let right_hash = hasher.finish();
                assert_eq!(left_hash, right_hash, "hashes for {:?} and {:?} must match", left, right);
            } else {
                assert_ne!(left, right);
            }
        });
    );

    ord!(Less, "1", "2");
    ord!(Less, "/foo/bar", "/foo./bar");
    ord!(Less, "foo/bar", "foo/bar.");
    ord!(Equal, "foo/./bar", "foo/bar/");
    ord!(Equal, "foo/bar", "foo/bar/.");
    ord!(Equal, "foo/bar", "foo/bar//");
}

#[test]
fn test_extension_path_sep() {
    let mut path = pb("path/to/file");
    let before = path.clone_in(Alloc::SYSTEM).unwrap();
    assert_eq!(
        path.set_extension("d/../../../../../etc/passwd"),
        Err(PathError::InvalidExtension)
    );
    assert_eq!(path, before);
}

#[test]
fn test_extension_path_sep_alternate() {
    let mut path = pb("path/to/file");
    path.set_extension("d\\test").unwrap();
    assert_eq!(path, pb("path/to/file.d\\test"));
}

#[test]
fn test_only_separators() {
    let path = Path::new("/////");
    assert!(path.has_root());
    assert_eq!(path.iter().count(), 1);
    assert_eq!(path.parent(), None);
}

#[test]
fn test_non_ascii_unicode() {
    let path = Path::new("/tmp/❤/🚀/file.txt");
    assert!(path.to_str().is_some());
    assert_eq!(path.file_name(), Some(OsStr::new("file.txt")));
}

#[test]
fn test_embedded_newline() {
    let path = Path::new("foo\nbar");
    assert_eq!(path.file_name(), Some(OsStr::new("foo\nbar")));
    assert_eq!(path.to_str(), Some("foo\nbar"));
}

#[test]
fn normalize_lexically() {
    #[track_caller]
    fn check_ok(a: &str, b: &str) {
        assert_eq!(
            Path::new(a).normalize_lexically_in(Alloc::SYSTEM).unwrap(),
            pb(b)
        );
    }

    #[track_caller]
    fn check_err(a: &str) {
        assert!(Path::new(a).normalize_lexically_in(Alloc::SYSTEM).is_err());
    }

    check_ok("a", "a");
    check_ok("./a", "./a");
    check_ok("a/b/c", "a/b/c");
    check_ok("a/././b/./c/.", "a/b/c");
    check_ok("a/../c", "c");
    check_ok("./a/b", "./a/b");
    check_ok("a/../b/c/..", "b");

    check_err("..");
    check_err("../..");
    check_err("a/../..");
    check_err("a/../../b");
    check_err("a/../../b/c");
    check_err("a/../b/../..");

    check_err("/..");
    check_err("/a/../..");
}

#[test]
fn compare_path_like_to_str_like() {
    let path_buf = pb("x");
    let path = Path::new("x");
    assert!(path == "x");
    assert!("x" == path);
    assert!(&path_buf == "x");
    assert!("x" == &path_buf);
    assert!(path_buf == pb("x"));
}

#[test]
fn test_trim_trailing_sep() {
    assert_eq!(
        Path::new("/").trim_trailing_sep().as_os_str(),
        OsStr::new("/")
    );
    assert_eq!(
        Path::new("//").trim_trailing_sep().as_os_str(),
        OsStr::new("//")
    );
    assert_eq!(
        Path::new("").trim_trailing_sep().as_os_str(),
        OsStr::new("")
    );
    assert_eq!(
        Path::new(".").trim_trailing_sep().as_os_str(),
        OsStr::new(".")
    );
    assert_eq!(
        Path::new("./").trim_trailing_sep().as_os_str(),
        OsStr::new(".")
    );
    assert_eq!(
        Path::new(".//").trim_trailing_sep().as_os_str(),
        OsStr::new(".")
    );
    assert_eq!(
        Path::new("..").trim_trailing_sep().as_os_str(),
        OsStr::new("..")
    );
    assert_eq!(
        Path::new("../").trim_trailing_sep().as_os_str(),
        OsStr::new("..")
    );
    assert_eq!(
        Path::new("..//").trim_trailing_sep().as_os_str(),
        OsStr::new("..")
    );
}

#[test]
fn trailing_sep_helpers() {
    let mut p = pb("dir");
    assert!(!p.has_trailing_sep());
    p.push_trailing_sep().unwrap();
    assert!(p.has_trailing_sep());
    assert_eq!(p.as_os_str(), OsStr::new("dir/"));
    p.push_trailing_sep().unwrap();
    assert_eq!(p.as_os_str(), OsStr::new("dir/"));
    p.pop_trailing_sep();
    assert_eq!(p.as_os_str(), OsStr::new("dir"));

    let mut root = pb("/");
    assert!(root.has_trailing_sep());
    root.pop_trailing_sep();
    assert_eq!(root.as_os_str(), OsStr::new("/"));

    p.set_trailing_sep(true).unwrap();
    assert!(p.has_trailing_sep());
    p.set_trailing_sep(false).unwrap();
    assert!(!p.has_trailing_sep());

    assert_eq!(
        Path::new("dir")
            .with_trailing_sep_in(Alloc::SYSTEM)
            .unwrap(),
        pb("dir/")
    );
    assert_eq!(
        Path::new("dir/")
            .with_trailing_sep_in(Alloc::SYSTEM)
            .unwrap(),
        pb("dir/")
    );
}

#[test]
fn iter_and_ancestors() {
    let path = Path::new("/foo/bar");
    let mut it = path.iter();
    assert_eq!(it.as_path(), path);
    assert_eq!(it.next(), Some(OsStr::new("/")));
    assert_eq!(it.as_path(), Path::new("foo/bar"));
    assert_eq!(it.next_back(), Some(OsStr::new("bar")));
    assert_eq!(it.as_path(), Path::new("foo"));

    let ancestors = Path::new("/foo/bar").ancestors().collect::<Vec<_>>();
    assert_eq!(
        ancestors,
        [Path::new("/foo/bar"), Path::new("/foo"), Path::new("/")]
    );

    let comps = Path::new("/foo/bar").components();
    let rest = comps.skip(2).collect::<Vec<_>>();
    assert_eq!(rest, [Component::Normal(OsStr::new("bar"))]);
}

#[test]
fn pathbuf_from_iter_and_os_string_round_trip() {
    let p = PathBuf::from_iter_in(["a", "b", "c"], Alloc::SYSTEM).unwrap();
    assert_eq!(p.as_os_str(), OsStr::new("a/b/c"));

    let mut s = p.into_os_string();
    assert_eq!(s.as_encoded_bytes(), b"a/b/c");
    s.truncate(3);
    assert_eq!(s.as_os_str(), OsStr::new("a/b"));
    assert!(!s.truncate(100));

    let mut p = PathBuf::from_os_string(s);
    assert_eq!(p.as_os_str(), OsStr::new("a/b"));
    p.clear();
    assert!(p.is_empty());
}

#[test]
fn os_string_helpers() {
    let mut s = os("foo");
    s.push("bar").unwrap();
    s.push(OsStr::new("baz")).unwrap();
    assert_eq!(s.as_os_str(), OsStr::new("foobarbaz"));
    assert_eq!(s.len(), 9);
    assert!(!s.is_empty());

    let mut t = os("Hello");
    t.make_ascii_lowercase();
    assert_eq!(t.as_os_str(), OsStr::new("hello"));
    t.make_ascii_uppercase();
    assert_eq!(t.as_os_str(), OsStr::new("HELLO"));

    assert!(OsStr::new("Ferris").eq_ignore_ascii_case("FERRIS"));
    assert!(!OsStr::new("Ferrös").eq_ignore_ascii_case("FERRÖS"));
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
static REALLOCS: AtomicUsize = AtomicUsize::new(0);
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
    REALLOCS.fetch_add(1, AtomicOrdering::SeqCst);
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
    REALLOCS.store(0, AtomicOrdering::SeqCst);
    FREES.store(0, AtomicOrdering::SeqCst);
    FAIL_NEXT.store(false, AtomicOrdering::SeqCst);
    guard
}

#[test]
fn pathbuf_with_capacity_failure() {
    let _guard = reset();
    FAIL_NEXT.store(true, AtomicOrdering::SeqCst);
    assert_eq!(
        PathBuf::with_capacity_in(16, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );

    FAIL_NEXT.store(false, AtomicOrdering::SeqCst);
    let mut p = PathBuf::with_capacity_in(16, MOCK).unwrap();
    p.push("foo").unwrap();
    assert_eq!(p.as_os_str(), OsStr::new("foo"));
}

#[test]
fn pathbuf_capacity_overflow() {
    let _guard = reset();
    assert_eq!(
        PathBuf::with_capacity_in(usize::MAX, MOCK).err(),
        Some(ReserveError::CapacityOverflow)
    );
    assert_eq!(ALLOCS.load(AtomicOrdering::SeqCst), 0);
}

#[test]
fn pathbuf_push_failure_leaves_state_unchanged() {
    let _guard = reset();
    let mut p = PathBuf::with_capacity_in(3, MOCK).unwrap();
    p.push("foo").unwrap();
    let cap = p.capacity();

    FAIL_NEXT.store(true, AtomicOrdering::SeqCst);
    assert_eq!(p.push("bar"), Err(ReserveError::AllocationFailed));
    assert_eq!(p.as_os_str(), OsStr::new("foo"));
    assert_eq!(p.capacity(), cap);

    // An absolute push reserves before clearing, so a failed push does not
    // destroy the old path either.
    assert_eq!(p.push("/baz"), Err(ReserveError::AllocationFailed));
    assert_eq!(p.as_os_str(), OsStr::new("foo"));

    FAIL_NEXT.store(false, AtomicOrdering::SeqCst);
    p.push("/baz").unwrap();
    assert_eq!(p.as_os_str(), OsStr::new("/baz"));
}

#[test]
fn pathbuf_set_extension_failure_leaves_state_unchanged() {
    let _guard = reset();
    let mut p = PathBuf::new_in(MOCK);
    p.push("foo.txt").unwrap();
    let before = p.clone_in(MOCK).unwrap();

    FAIL_NEXT.store(true, AtomicOrdering::SeqCst);
    assert_eq!(
        p.set_extension("a_very_long_extension"),
        Err(PathError::Reserve(ReserveError::AllocationFailed))
    );
    assert_eq!(p, before);

    assert_eq!(
        p.add_extension("a_very_long_extension"),
        Err(PathError::Reserve(ReserveError::AllocationFailed))
    );
    assert_eq!(p, before);

    FAIL_NEXT.store(false, AtomicOrdering::SeqCst);
    assert!(p.set_extension("rs").unwrap());
    assert_eq!(p.as_os_str(), OsStr::new("foo.rs"));
}

#[test]
fn pathbuf_set_file_name_failure_leaves_state_unchanged() {
    let _guard = reset();
    let mut p = PathBuf::with_capacity_in(3, MOCK).unwrap();
    p.push("foo").unwrap();

    FAIL_NEXT.store(true, AtomicOrdering::SeqCst);
    assert_eq!(
        p.set_file_name("a_very_long_file_name"),
        Err(ReserveError::AllocationFailed)
    );
    assert_eq!(p.as_os_str(), OsStr::new("foo"));

    FAIL_NEXT.store(false, AtomicOrdering::SeqCst);
    p.set_file_name("bar").unwrap();
    assert_eq!(p.as_os_str(), OsStr::new("bar"));
}

#[test]
fn pathbuf_join_and_copy_failure() {
    let _guard = reset();
    let path = Path::new("/foo/bar");
    FAIL_NEXT.store(true, AtomicOrdering::SeqCst);
    assert_eq!(
        path.to_path_buf_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(
        path.join_in("baz", MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );

    FAIL_NEXT.store(false, AtomicOrdering::SeqCst);
    let joined = path.join_in("baz", MOCK).unwrap();
    assert_eq!(joined.as_os_str(), OsStr::new("/foo/bar/baz"));
}

#[test]
fn pathbuf_into_boxed_failure_does_not_panic() {
    let _guard = reset();
    let mut p = PathBuf::with_capacity_in(64, MOCK).unwrap();
    p.push("foo").unwrap();

    FAIL_NEXT.store(true, AtomicOrdering::SeqCst);
    assert_eq!(
        p.into_boxed_path().err(),
        Some(ReserveError::AllocationFailed)
    );
}

#[test]
fn os_string_allocation_failures() {
    let _guard = reset();
    FAIL_NEXT.store(true, AtomicOrdering::SeqCst);

    assert_eq!(
        OsString::with_capacity_in(16, MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(
        OsString::from_str_in("hello", MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );
    assert_eq!(
        OsStr::new("hello").to_os_string_in(MOCK).err(),
        Some(ReserveError::AllocationFailed)
    );

    let mut s = OsString::new_in(MOCK);
    assert_eq!(s.push("hello"), Err(ReserveError::AllocationFailed));
    assert!(s.is_empty());

    FAIL_NEXT.store(false, AtomicOrdering::SeqCst);
    s.push("hello").unwrap();
    assert_eq!(s.as_os_str(), OsStr::new("hello"));
}

#[test]
fn path_to_string_lossy() {
    let valid = pb("valid/π");
    let cow = valid.to_string_lossy(Alloc::SYSTEM).unwrap();
    assert_eq!(&*cow, "valid/π");

    let invalid = Path::new(OsStr::from_bytes(b"bad/\xff"));
    let cow = invalid.to_string_lossy(Alloc::SYSTEM).unwrap();
    assert_eq!(&*cow, "bad/\u{fffd}");
}
