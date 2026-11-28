//! Fallible port of `std::path`.
//!
//! The parsing and normalization algorithms are taken from Rust 1.99.0's
//! `library/std/src/path.rs`, using this crate's Unix (bytes) `OsStr` layer.
//! Allocating operations keep their standard names and return
//! [`ReserveError`]; constructors that need an allocator are named `*_in`.
//!
//! Deviatons forced by the fallible/panic-free rules:
//!
//! * `PathBuf::push`, `set_file_name`, the capacity methods, and the
//!   allocating `Path` helpers return `Result`.
//! * `set_extension` / `add_extension` return [`PathError`] because std panics
//!   when the extension contains a path separator.
//! * Filesystem/environment helpers (`absolute`, `canonicalize`, `metadata`,
//!   ...) are not ported; they need `std`.
//! * Windows prefixes and WTF-8 are not produced by the backend (see
//!   `tests/path_EXCLUSIONS.md`).

use core::borrow::Borrow;
use core::cmp;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::iter::FusedIterator;
use core::ops::{self, Deref, DerefMut};

use crate::alloc::Alloc;
use crate::boxed::Box;
use crate::cow::{Cow, FallibleToOwned};
use crate::ffi::{self, OsStr, OsString};
use crate::raw_vec::ReserveError;

//////////////////////////////////////////////////////////////////////////////
// Windows prefixes (kept for API completeness; never produced on Unix)
//////////////////////////////////////////////////////////////////////////////

/// Windows path prefixes, e.g., `C:` or `\\server\share`.
#[derive(Copy, Clone, Debug, Hash, PartialOrd, Ord, PartialEq, Eq)]
pub enum Prefix<'a> {
    /// Verbatim prefix, e.g., `\\?\cat_pics`.
    Verbatim(&'a OsStr),
    /// Verbatim UNC prefix, e.g., `\\?\UNC\server\share`.
    VerbatimUNC(&'a OsStr, &'a OsStr),
    /// Verbatim disk prefix, e.g., `\\?\C:`.
    VerbatimDisk(u8),
    /// Device namespace prefix, e.g., `\\.\COM42`.
    DeviceNS(&'a OsStr),
    /// UNC prefix, e.g., `\\server\share`.
    UNC(&'a OsStr, &'a OsStr),
    /// Prefix `C:` for the given disk drive.
    Disk(u8),
}

impl<'a> Prefix<'a> {
    fn len(&self) -> usize {
        fn os_str_len(s: &OsStr) -> usize {
            s.as_encoded_bytes().len()
        }
        match *self {
            Prefix::Verbatim(x) => 4 + os_str_len(x),
            Prefix::VerbatimUNC(x, y) => {
                8 + os_str_len(x)
                    + if os_str_len(y) > 0 {
                        1 + os_str_len(y)
                    } else {
                        0
                    }
            }
            Prefix::VerbatimDisk(_) => 6,
            Prefix::UNC(x, y) => {
                2 + os_str_len(x)
                    + if os_str_len(y) > 0 {
                        1 + os_str_len(y)
                    } else {
                        0
                    }
            }
            Prefix::DeviceNS(x) => 4 + os_str_len(x),
            Prefix::Disk(_) => 2,
        }
    }

    /// Determines if the prefix is verbatim, i.e., begins with `\\?\`.
    pub fn is_verbatim(&self) -> bool {
        matches!(
            *self,
            Prefix::Verbatim(_) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..)
        )
    }

    fn is_drive(&self) -> bool {
        matches!(*self, Prefix::Disk(_))
    }

    fn has_implicit_root(&self) -> bool {
        !self.is_drive()
    }
}

//////////////////////////////////////////////////////////////////////////////
// Platform parsing helpers (Unix backend)
//////////////////////////////////////////////////////////////////////////////

/// The only path separator on Unix.
const SEPARATOR: u8 = b'/';

/// Whether the platform has Windows-style prefixes.
const HAS_PREFIXES: bool = false;

fn is_sep_byte(b: u8) -> bool {
    b == SEPARATOR
}

fn is_verbatim_sep(b: u8) -> bool {
    b == SEPARATOR
}

fn parse_prefix(_: &OsStr) -> Option<Prefix<'_>> {
    None
}

/// Determines whether `c` is a path separator on the current platform.
pub const fn is_separator(c: char) -> bool {
    c.is_ascii() && c as u8 == SEPARATOR
}

/// The primary separator of path components (`/` on Unix).
pub const MAIN_SEPARATOR: char = '/';

/// The primary separator as a string (`/` on Unix).
pub const MAIN_SEPARATOR_STR: &str = "/";

//////////////////////////////////////////////////////////////////////////////
// Misc helpers
//////////////////////////////////////////////////////////////////////////////

fn iter_after<'a, 'b, I, J>(mut iter: I, mut prefix: J) -> Option<I>
where
    I: Iterator<Item = Component<'a>> + Clone,
    J: Iterator<Item = Component<'b>>,
{
    loop {
        let mut iter_next = iter.clone();
        match (iter_next.next(), prefix.next()) {
            (Some(ref x), Some(ref y)) if x == y => {}
            (Some(_), Some(_)) => return None,
            (Some(_), None) => return Some(iter),
            (None, None) => return Some(iter),
            (None, Some(_)) => return None,
        }
        iter = iter_next;
    }
}

fn has_physical_root(s: &[u8], prefix: Option<Prefix<'_>>) -> bool {
    let path = if let Some(p) = prefix {
        &s[p.len()..]
    } else {
        s
    };
    !path.is_empty() && is_sep_byte(path[0])
}

fn rsplit_file_at_dot(file: &OsStr) -> (Option<&OsStr>, Option<&OsStr>) {
    if file.as_encoded_bytes() == b".." {
        return (Some(file), None);
    }

    let mut iter = file.as_encoded_bytes().rsplitn(2, |b| *b == b'.');
    let after = iter.next();
    let before = iter.next();
    if before == Some(b"") {
        (Some(file), None)
    } else {
        // SAFETY: these are ASCII-bounded substrings of an existing `OsStr`.
        unsafe {
            (
                before.map(|s| OsStr::from_encoded_bytes_unchecked(s)),
                after.map(|s| OsStr::from_encoded_bytes_unchecked(s)),
            )
        }
    }
}

fn split_file_at_dot(file: &OsStr) -> (&OsStr, Option<&OsStr>) {
    let slice = file.as_encoded_bytes();
    if slice == b".." {
        return (file, None);
    }
    let tail = match slice.get(1..) {
        Some(tail) => tail,
        None => return (file, None),
    };
    let i = match tail.iter().position(|b| *b == b'.') {
        Some(i) => i + 1,
        None => return (file, None),
    };
    let before = &slice[..i];
    let after = &slice[i + 1..];
    // SAFETY: ASCII-bounded substrings of an existing `OsStr`.
    unsafe {
        (
            OsStr::from_encoded_bytes_unchecked(before),
            Some(OsStr::from_encoded_bytes_unchecked(after)),
        )
    }
}

/// Checks whether the string is valid as a file extension.
fn validate_extension(extension: &OsStr) -> Result<(), PathError> {
    for &b in extension.as_encoded_bytes() {
        if is_sep_byte(b) {
            return Err(PathError::InvalidExtension);
        }
    }
    Ok(())
}

//////////////////////////////////////////////////////////////////////////////
// Errors
//////////////////////////////////////////////////////////////////////////////

/// An error from an allocating or validating path operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathError {
    /// An allocation failed or a capacity overflowed.
    Reserve(ReserveError),
    /// The supplied extension contains a path separator.
    InvalidExtension,
}

impl From<ReserveError> for PathError {
    fn from(error: ReserveError) -> Self {
        PathError::Reserve(error)
    }
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathError::Reserve(e) => fmt::Display::fmt(e, f),
            PathError::InvalidExtension => f.write_str("extension cannot contain path separators"),
        }
    }
}

impl core::error::Error for PathError {}

/// An error returned from `Path::strip_prefix` if the prefix was not found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StripPrefixError(());

impl fmt::Display for StripPrefixError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("prefix not found")
    }
}

impl core::error::Error for StripPrefixError {}

/// An error returned from `Path::normalize_lexically_in`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NormalizeError {
    /// A `..` component would escape the path's root.
    ParentDirOutsideRoot,
    /// An allocation failed while building the normalized path.
    Reserve(ReserveError),
}

impl From<ReserveError> for NormalizeError {
    fn from(error: ReserveError) -> Self {
        NormalizeError::Reserve(error)
    }
}

impl fmt::Display for NormalizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NormalizeError::ParentDirOutsideRoot => {
                f.write_str("parent reference `..` points outside of base directory")
            }
            NormalizeError::Reserve(e) => fmt::Display::fmt(e, f),
        }
    }
}

impl core::error::Error for NormalizeError {}

//////////////////////////////////////////////////////////////////////////////
// The core iterators
//////////////////////////////////////////////////////////////////////////////

#[derive(Copy, Clone, PartialEq, PartialOrd, Debug)]
enum State {
    Prefix = 0,
    StartDir = 1,
    Body = 2,
    Done = 3,
}

/// A structure wrapping a Windows path prefix and its raw representation.
#[derive(Copy, Clone, Eq, Debug)]
pub struct PrefixComponent<'a> {
    raw: &'a OsStr,
    parsed: Prefix<'a>,
}

impl<'a> PrefixComponent<'a> {
    /// Returns the parsed prefix data.
    pub fn kind(&self) -> Prefix<'a> {
        self.parsed
    }

    /// Returns the raw `OsStr` slice for this prefix.
    pub fn as_os_str(&self) -> &'a OsStr {
        self.raw
    }
}

impl<'a> PartialEq for PrefixComponent<'a> {
    fn eq(&self, other: &PrefixComponent<'a>) -> bool {
        self.parsed == other.parsed
    }
}

impl<'a> PartialOrd for PrefixComponent<'a> {
    fn partial_cmp(&self, other: &PrefixComponent<'a>) -> Option<cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PrefixComponent<'_> {
    fn cmp(&self, other: &Self) -> cmp::Ordering {
        Ord::cmp(&self.parsed, &other.parsed)
    }
}

impl Hash for PrefixComponent<'_> {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.parsed.hash(h);
    }
}

/// A single component of a path.
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Component<'a> {
    /// A Windows path prefix.
    Prefix(PrefixComponent<'a>),
    /// The root directory component.
    RootDir,
    /// The current directory, `.`.
    CurDir,
    /// The parent directory, `..`.
    ParentDir,
    /// A normal component.
    Normal(&'a OsStr),
}

impl<'a> Component<'a> {
    /// Extracts the underlying `OsStr` slice.
    pub fn as_os_str(self) -> &'a OsStr {
        match self {
            Component::Prefix(p) => p.as_os_str(),
            Component::RootDir => OsStr::new(MAIN_SEPARATOR_STR),
            Component::CurDir => OsStr::new("."),
            Component::ParentDir => OsStr::new(".."),
            Component::Normal(path) => path,
        }
    }
}

impl AsRef<OsStr> for Component<'_> {
    fn as_ref(&self) -> &OsStr {
        self.as_os_str()
    }
}

impl AsRef<Path> for Component<'_> {
    fn as_ref(&self) -> &Path {
        Path::new(self.as_os_str())
    }
}

/// An iterator over the `Component`s of a `Path`.
#[derive(Clone)]
pub struct Components<'a> {
    path: &'a [u8],
    prefix: Option<Prefix<'a>>,
    has_physical_root: bool,
    front: State,
    back: State,
}

/// An iterator over the `Component`s of a `Path`, as `OsStr` slices.
#[derive(Clone)]
pub struct Iter<'a> {
    inner: Components<'a>,
}

impl fmt::Debug for Components<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct DebugHelper<'a>(&'a Path);

        impl fmt::Debug for DebugHelper<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_list().entries(self.0.components()).finish()
            }
        }

        f.debug_tuple("Components")
            .field(&DebugHelper(self.as_path()))
            .finish()
    }
}

impl<'a> Components<'a> {
    fn prefix_len(&self) -> usize {
        if !HAS_PREFIXES {
            return 0;
        }
        self.prefix.as_ref().map(Prefix::len).unwrap_or(0)
    }

    fn prefix_verbatim(&self) -> bool {
        if !HAS_PREFIXES {
            return false;
        }
        self.prefix
            .as_ref()
            .map(Prefix::is_verbatim)
            .unwrap_or(false)
    }

    fn prefix_remaining(&self) -> usize {
        if !HAS_PREFIXES {
            return 0;
        }
        if self.front == State::Prefix {
            self.prefix_len()
        } else {
            0
        }
    }

    fn len_before_body(&self) -> usize {
        let root = if self.front <= State::StartDir && self.has_physical_root {
            1
        } else {
            0
        };
        let cur_dir = if self.front <= State::StartDir && self.include_cur_dir() {
            1
        } else {
            0
        };
        self.prefix_remaining() + root + cur_dir
    }

    fn finished(&self) -> bool {
        self.front == State::Done || self.back == State::Done || self.front > self.back
    }

    fn is_sep_byte(&self, b: u8) -> bool {
        if self.prefix_verbatim() {
            is_verbatim_sep(b)
        } else {
            is_sep_byte(b)
        }
    }

    /// Extracts the slice corresponding to the portion of the path remaining
    /// for iteration.
    pub fn as_path(&self) -> &'a Path {
        let mut comps = self.clone();
        if comps.front == State::Body {
            comps.trim_left();
        }
        if comps.back == State::Body {
            comps.trim_right();
        }
        // SAFETY: `comps.path` is a byte range of the original path.
        unsafe { Path::from_u8_slice(comps.path) }
    }

    fn has_root(&self) -> bool {
        if self.has_physical_root {
            return true;
        }
        if HAS_PREFIXES
            && let Some(p) = self.prefix
            && p.has_implicit_root()
        {
            return true;
        }
        false
    }

    fn include_cur_dir(&self) -> bool {
        if self.has_root() {
            return false;
        }
        let slice = &self.path[self.prefix_remaining()..];
        match slice {
            [b'.'] => true,
            [b'.', b, ..] => self.is_sep_byte(*b),
            _ => false,
        }
    }

    unsafe fn parse_single_component<'b>(&self, comp: &'b [u8]) -> Option<Component<'b>> {
        match comp {
            b"." if HAS_PREFIXES && self.prefix_verbatim() => Some(Component::CurDir),
            b"." => None,
            b".." => Some(Component::ParentDir),
            b"" => None,
            _ => Some(Component::Normal(unsafe {
                OsStr::from_encoded_bytes_unchecked(comp)
            })),
        }
    }

    fn parse_next_component(&self) -> (usize, Option<Component<'a>>) {
        let (extra, comp) = match self.path.iter().position(|b| self.is_sep_byte(*b)) {
            None => (0, self.path),
            Some(i) => (1, &self.path[..i]),
        };
        // SAFETY: `comp` is a valid substring, split on a separator.
        (comp.len() + extra, unsafe {
            self.parse_single_component(comp)
        })
    }

    fn parse_next_component_back(&self) -> (usize, Option<Component<'a>>) {
        let start = self.len_before_body();
        let (extra, comp) = match self.path[start..]
            .iter()
            .rposition(|b| self.is_sep_byte(*b))
        {
            None => (0, &self.path[start..]),
            Some(i) => (1, &self.path[start + i + 1..]),
        };
        // SAFETY: `comp` is a valid substring, split on a separator.
        (comp.len() + extra, unsafe {
            self.parse_single_component(comp)
        })
    }

    fn trim_left(&mut self) {
        while !self.path.is_empty() {
            let (size, comp) = self.parse_next_component();
            if comp.is_some() {
                return;
            }
            self.path = &self.path[size..];
        }
    }

    fn trim_right(&mut self) {
        while self.path.len() > self.len_before_body() {
            let (size, comp) = self.parse_next_component_back();
            if comp.is_some() {
                return;
            }
            self.path = &self.path[..self.path.len() - size];
        }
    }
}

impl AsRef<Path> for Components<'_> {
    fn as_ref(&self) -> &Path {
        self.as_path()
    }
}

impl AsRef<OsStr> for Components<'_> {
    fn as_ref(&self) -> &OsStr {
        self.as_path().as_os_str()
    }
}

impl fmt::Debug for Iter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct DebugHelper<'a>(&'a Path);

        impl fmt::Debug for DebugHelper<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_list().entries(self.0.iter()).finish()
            }
        }

        f.debug_tuple("Iter")
            .field(&DebugHelper(self.as_path()))
            .finish()
    }
}

impl<'a> Iter<'a> {
    /// Extracts the slice corresponding to the portion of the path remaining.
    pub fn as_path(&self) -> &'a Path {
        self.inner.as_path()
    }
}

impl AsRef<Path> for Iter<'_> {
    fn as_ref(&self) -> &Path {
        self.as_path()
    }
}

impl AsRef<OsStr> for Iter<'_> {
    fn as_ref(&self) -> &OsStr {
        self.as_path().as_os_str()
    }
}

impl<'a> Iterator for Iter<'a> {
    type Item = &'a OsStr;

    fn next(&mut self) -> Option<&'a OsStr> {
        self.inner.next().map(Component::as_os_str)
    }
}

impl<'a> DoubleEndedIterator for Iter<'a> {
    fn next_back(&mut self) -> Option<&'a OsStr> {
        self.inner.next_back().map(Component::as_os_str)
    }
}

impl FusedIterator for Iter<'_> {}

impl<'a> Iterator for Components<'a> {
    type Item = Component<'a>;

    fn next(&mut self) -> Option<Component<'a>> {
        while !self.finished() {
            match self.front {
                State::Body if !self.path.is_empty() => {
                    let (size, comp) = self.parse_next_component();
                    self.path = &self.path[size..];
                    if comp.is_some() {
                        return comp;
                    }
                }
                State::Body => {
                    self.front = State::Done;
                }
                State::StartDir => {
                    self.front = State::Body;
                    if self.has_physical_root {
                        if !self.path.is_empty() {
                            self.path = &self.path[1..];
                            return Some(Component::RootDir);
                        }
                    } else if self.include_cur_dir() && !self.path.is_empty() {
                        self.path = &self.path[1..];
                        return Some(Component::CurDir);
                    }
                }
                State::Prefix => {
                    // No prefixes on this backend.
                    self.front = State::StartDir;
                }
                State::Done => break,
            }
        }
        None
    }
}

impl<'a> DoubleEndedIterator for Components<'a> {
    fn next_back(&mut self) -> Option<Component<'a>> {
        while !self.finished() {
            match self.back {
                State::Body if self.path.len() > self.len_before_body() => {
                    let (size, comp) = self.parse_next_component_back();
                    self.path = &self.path[..self.path.len() - size];
                    if comp.is_some() {
                        return comp;
                    }
                }
                State::Body => {
                    self.back = State::StartDir;
                }
                State::StartDir => {
                    self.back = if HAS_PREFIXES {
                        State::Prefix
                    } else {
                        State::Done
                    };
                    if self.has_physical_root {
                        self.path = &self.path[..self.path.len() - 1];
                        return Some(Component::RootDir);
                    } else if self.include_cur_dir() {
                        self.path = &self.path[..self.path.len() - 1];
                        return Some(Component::CurDir);
                    }
                }
                State::Prefix => {
                    self.back = State::Done;
                    return None;
                }
                State::Done => break,
            }
        }
        None
    }
}

impl FusedIterator for Components<'_> {}

impl PartialEq for Components<'_> {
    fn eq(&self, other: &Components<'_>) -> bool {
        if self.path.len() == other.path.len()
            && self.front == other.front
            && self.back == State::Body
            && other.back == State::Body
            && self.prefix_verbatim() == other.prefix_verbatim()
            && self.path == other.path
        {
            return true;
        }
        Iterator::eq(self.clone().rev(), other.clone().rev())
    }
}

impl Eq for Components<'_> {}

impl PartialOrd for Components<'_> {
    fn partial_cmp(&self, other: &Components<'_>) -> Option<cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Components<'_> {
    fn cmp(&self, other: &Self) -> cmp::Ordering {
        compare_components(self.clone(), other.clone())
    }
}

fn compare_components(mut left: Components<'_>, mut right: Components<'_>) -> cmp::Ordering {
    if left.prefix.is_none() && right.prefix.is_none() && left.front == right.front {
        let first_difference = match left.path.iter().zip(right.path).position(|(&a, &b)| a != b) {
            None if left.path.len() == right.path.len() => return cmp::Ordering::Equal,
            None => left.path.len().min(right.path.len()),
            Some(diff) => diff,
        };

        if let Some(previous_sep) = left.path[..first_difference]
            .iter()
            .rposition(|&b| left.is_sep_byte(b))
        {
            let mismatched_component_start = previous_sep + 1;
            left.path = &left.path[mismatched_component_start..];
            left.front = State::Body;
            right.path = &right.path[mismatched_component_start..];
            right.front = State::Body;
        }
    }
    Iterator::cmp(left, right)
}

/// An iterator over `Path` and its ancestors.
#[derive(Copy, Clone, Debug)]
pub struct Ancestors<'a> {
    next: Option<&'a Path>,
}

impl<'a> Iterator for Ancestors<'a> {
    type Item = &'a Path;

    fn next(&mut self) -> Option<Self::Item> {
        let next = self.next;
        self.next = next.and_then(Path::parent);
        next
    }
}

impl FusedIterator for Ancestors<'_> {}

//////////////////////////////////////////////////////////////////////////////
// PathBuf
//////////////////////////////////////////////////////////////////////////////

/// An owned, mutable path.
pub struct PathBuf {
    inner: OsString,
}

impl PathBuf {
    /// Allocates an empty `PathBuf` using `alloc`.
    pub const fn new_in(alloc: Alloc) -> Self {
        Self {
            inner: OsString::new_in(alloc),
        }
    }

    /// Creates a new `PathBuf` with at least the given capacity.
    pub fn with_capacity_in(capacity: usize, alloc: Alloc) -> Result<Self, ReserveError> {
        Ok(Self {
            inner: OsString::with_capacity_in(capacity, alloc)?,
        })
    }

    /// Copies a `&str` into a new `PathBuf` allocated by `alloc`.
    pub fn from_str_in(s: &str, alloc: Alloc) -> Result<Self, ReserveError> {
        Ok(Self {
            inner: OsString::from_str_in(s, alloc)?,
        })
    }

    /// Copies an `&OsStr` into a new `PathBuf` allocated by `alloc`.
    pub fn from_os_str_in(s: &OsStr, alloc: Alloc) -> Result<Self, ReserveError> {
        Ok(Self {
            inner: OsString::from_os_str_in(s, alloc)?,
        })
    }

    /// Copies a `&Path` into a new `PathBuf` allocated by `alloc`.
    pub fn from_path_in(path: &Path, alloc: Alloc) -> Result<Self, ReserveError> {
        Self::from_os_str_in(path.as_os_str(), alloc)
    }

    /// Wraps an existing `OsString` without allocating.
    pub fn from_os_string(os_string: OsString) -> Self {
        Self { inner: os_string }
    }

    /// Clones `self` into a new `PathBuf` allocated by `alloc`.
    pub fn clone_in(&self, alloc: Alloc) -> Result<Self, ReserveError> {
        Ok(Self {
            inner: self.inner.clone_in(alloc)?,
        })
    }

    /// Coerces to a `Path` slice.
    pub fn as_path(&self) -> &Path {
        Path::new(self.inner.as_os_str())
    }

    /// Consumes and leaks the `PathBuf`, returning a mutable `&Path`.
    pub fn leak<'a>(self) -> &'a mut Path {
        let inner = self.inner.leak();
        // SAFETY: `Path` is `#[repr(transparent)]` over `OsStr`.
        unsafe { Path::from_inner_mut(inner) }
    }

    /// Extends `self` with `path`.
    ///
    /// If `path` is absolute it replaces the current path.
    pub fn push<P: AsRef<Path>>(&mut self, path: P) -> Result<(), ReserveError> {
        self._push(path.as_ref())
    }

    fn _push(&mut self, path: &Path) -> Result<(), ReserveError> {
        let path_bytes = path.as_os_str().as_encoded_bytes();
        let is_absolute = path.is_absolute();
        let need_sep = !is_absolute
            && self
                .inner
                .as_encoded_bytes()
                .last()
                .map(|c| !is_sep_byte(*c))
                .unwrap_or(false);
        let additional = path_bytes.len() + usize::from(need_sep);
        // Reserve before mutating so a failure leaves `self` unchanged.
        self.inner.reserve(additional)?;
        if is_absolute {
            self.inner.clear();
        } else if need_sep {
            self.inner.push_str(MAIN_SEPARATOR_STR)?;
        }
        self.inner.push(path.as_os_str())
    }

    /// Truncates `self` to its parent. Returns `false` if there is no parent.
    pub fn pop(&mut self) -> bool {
        match self.parent().map(|p| p.as_u8_slice().len()) {
            Some(len) => {
                self.inner.truncate(len);
                true
            }
            None => false,
        }
    }

    /// Sets whether the path has a trailing separator.
    pub fn set_trailing_sep(&mut self, trailing_sep: bool) -> Result<(), ReserveError> {
        if trailing_sep {
            self.push_trailing_sep()
        } else {
            self.pop_trailing_sep();
            Ok(())
        }
    }

    /// Adds a trailing separator if there is not one already.
    pub fn push_trailing_sep(&mut self) -> Result<(), ReserveError> {
        if !self.has_trailing_sep() {
            self.push("")
        } else {
            Ok(())
        }
    }

    /// Removes trailing separators, if possible.
    pub fn pop_trailing_sep(&mut self) {
        self.inner
            .truncate(self.trim_trailing_sep().as_os_str().len());
    }

    /// Updates `self.file_name` to `file_name`.
    pub fn set_file_name<S: AsRef<OsStr>>(&mut self, file_name: S) -> Result<(), ReserveError> {
        self._set_file_name(file_name.as_ref())
    }

    fn _set_file_name(&mut self, file_name: &OsStr) -> Result<(), ReserveError> {
        // Reserve before popping so allocation failure leaves the path
        // unchanged. The extra byte covers a possible separator.
        self.inner.reserve(file_name.len() + 1)?;
        if self.file_name().is_some() {
            self.pop();
        }
        self.push(file_name)
    }

    /// Replaces `self.extension` with `extension`, or removes it if empty.
    pub fn set_extension<S: AsRef<OsStr>>(&mut self, extension: S) -> Result<bool, PathError> {
        self._set_extension(extension.as_ref())
    }

    fn _set_extension(&mut self, extension: &OsStr) -> Result<bool, PathError> {
        validate_extension(extension)?;

        let file_stem = match self.file_stem() {
            None => return Ok(false),
            Some(f) => f,
        };
        let new = extension.as_encoded_bytes();

        let start = self.inner.as_encoded_bytes().as_ptr().addr();
        let end_file_stem =
            file_stem.as_encoded_bytes().as_ptr().addr() + file_stem.as_encoded_bytes().len();
        let stem_len = end_file_stem.wrapping_sub(start);

        // Reserve before truncating so allocation failure leaves the path
        // unchanged.
        if !new.is_empty() {
            self.inner.reserve(new.len() + 1)?;
        }

        self.inner.truncate(stem_len);

        if !new.is_empty() {
            self.inner.push_str(".")?;
            self.inner.push(extension)?;
        }
        Ok(true)
    }

    /// Appends `extension` to `self.extension`.
    pub fn add_extension<S: AsRef<OsStr>>(&mut self, extension: S) -> Result<bool, PathError> {
        self._add_extension(extension.as_ref())
    }

    fn _add_extension(&mut self, extension: &OsStr) -> Result<bool, PathError> {
        validate_extension(extension)?;

        let file_name = match self.file_name() {
            None => return Ok(false),
            Some(f) => f,
        };
        let new = extension.as_encoded_bytes();

        let start = self.inner.as_encoded_bytes().as_ptr().addr();
        let end_file_name =
            file_name.as_encoded_bytes().as_ptr().addr() + file_name.as_encoded_bytes().len();
        let file_name_len = end_file_name.wrapping_sub(start);

        if !new.is_empty() {
            // Reserve before truncating so allocation failure leaves the path
            // unchanged.
            self.inner.reserve(new.len() + 1)?;
            self.inner.truncate(file_name_len);
            self.inner.push_str(".")?;
            self.inner.push(extension)?;
        }
        Ok(true)
    }

    /// Yields a mutable reference to the underlying `OsString`.
    pub fn as_mut_os_string(&mut self) -> &mut OsString {
        &mut self.inner
    }

    /// Consumes the `PathBuf`, yielding its internal `OsString`.
    pub fn into_os_string(self) -> OsString {
        self.inner
    }

    /// Converts this `PathBuf` into a boxed `Path`.
    pub fn into_boxed_path(self) -> Result<Box<Path>, ReserveError> {
        let boxed = self.inner.into_boxed_os_str()?;
        // SAFETY: `Path` is `#[repr(transparent)]` over `OsStr`.
        Ok(unsafe { core::mem::transmute::<Box<OsStr>, Box<Path>>(boxed) })
    }

    /// Returns the capacity of the underlying `OsString`.
    pub fn capacity(&self) -> usize {
        self.inner.capacity()
    }

    /// Clears the path.
    pub fn clear(&mut self) {
        self.inner.clear();
    }

    /// Reserves capacity for at least `additional` more bytes.
    pub fn reserve(&mut self, additional: usize) -> Result<(), ReserveError> {
        self.inner.reserve(additional)
    }

    /// Reserves the minimum capacity for `additional` more bytes.
    pub fn reserve_exact(&mut self, additional: usize) -> Result<(), ReserveError> {
        self.inner.reserve_exact(additional)
    }

    /// Shrinks the capacity as much as possible.
    pub fn shrink_to_fit(&mut self) -> Result<(), ReserveError> {
        self.inner.shrink_to_fit()
    }

    /// Shrinks the capacity to at least `min_capacity`.
    pub fn shrink_to(&mut self, min_capacity: usize) -> Result<(), ReserveError> {
        self.inner.shrink_to(min_capacity)
    }

    /// Appends all paths produced by `iter`.
    pub fn extend_in<P: AsRef<Path>>(
        &mut self,
        iter: impl IntoIterator<Item = P>,
    ) -> Result<(), ReserveError> {
        for path in iter {
            self.push(path)?;
        }
        Ok(())
    }

    /// Collects paths into a new `PathBuf` allocated by `alloc`.
    pub fn from_iter_in<P: AsRef<Path>>(
        iter: impl IntoIterator<Item = P>,
        alloc: Alloc,
    ) -> Result<Self, ReserveError> {
        let mut buf = Self::new_in(alloc);
        buf.extend_in(iter)?;
        Ok(buf)
    }
}

impl fmt::Debug for PathBuf {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.as_path(), formatter)
    }
}

impl Deref for PathBuf {
    type Target = Path;

    fn deref(&self) -> &Path {
        self.as_path()
    }
}

impl DerefMut for PathBuf {
    fn deref_mut(&mut self) -> &mut Path {
        // SAFETY: `Path` is `#[repr(transparent)]` over `OsStr`, and
        // `OsString` derefs to a mutable `OsStr` over the same buffer.
        unsafe { Path::from_inner_mut(self.inner.as_mut_os_str()) }
    }
}

impl Borrow<Path> for PathBuf {
    fn borrow(&self) -> &Path {
        self.as_path()
    }
}

impl AsRef<OsStr> for PathBuf {
    fn as_ref(&self) -> &OsStr {
        self.inner.as_os_str()
    }
}

impl AsRef<Path> for PathBuf {
    fn as_ref(&self) -> &Path {
        self.as_path()
    }
}

impl PartialEq for PathBuf {
    fn eq(&self, other: &PathBuf) -> bool {
        self.as_path() == other.as_path()
    }
}

impl Eq for PathBuf {}

impl PartialOrd for PathBuf {
    fn partial_cmp(&self, other: &PathBuf) -> Option<cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PathBuf {
    fn cmp(&self, other: &PathBuf) -> cmp::Ordering {
        self.as_path().cmp(other.as_path())
    }
}

impl Hash for PathBuf {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.as_path().hash(h)
    }
}

impl<'a> IntoIterator for &'a PathBuf {
    type Item = &'a OsStr;
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Iter<'a> {
        self.iter()
    }
}

//////////////////////////////////////////////////////////////////////////////
// Path
//////////////////////////////////////////////////////////////////////////////

/// A borrowed, immutable path.
#[repr(transparent)]
pub struct Path {
    inner: OsStr,
}

impl Path {
    /// Constructs a `Path` from a string-like slice.
    pub fn new<S: AsRef<OsStr> + ?Sized>(s: &S) -> &Path {
        // SAFETY: `Path` is `#[repr(transparent)]` over `OsStr`.
        unsafe { core::mem::transmute::<&OsStr, &Path>(s.as_ref()) }
    }

    unsafe fn from_u8_slice(s: &[u8]) -> &Path {
        // SAFETY: the caller guarantees the bytes are from an `OsStr`.
        unsafe { Path::new(OsStr::from_encoded_bytes_unchecked(s)) }
    }

    unsafe fn from_inner_mut(inner: &mut OsStr) -> &mut Path {
        // SAFETY: `Path` is `#[repr(transparent)]` over `OsStr`.
        unsafe { core::mem::transmute::<&mut OsStr, &mut Path>(inner) }
    }

    pub(crate) fn as_u8_slice(&self) -> &[u8] {
        self.inner.as_encoded_bytes()
    }

    /// Yields the underlying `OsStr` slice.
    pub fn as_os_str(&self) -> &OsStr {
        &self.inner
    }

    /// Yields a mutable reference to the underlying `OsStr` slice.
    pub fn as_mut_os_str(&mut self) -> &mut OsStr {
        &mut self.inner
    }

    /// Yields `&str` if the path is valid Unicode.
    pub fn to_str(&self) -> Option<&str> {
        self.inner.to_str()
    }

    /// Converts this path to a lossy UTF-8 [`Cow`].
    pub fn to_string_lossy(&self, alloc: Alloc) -> Result<Cow<'_, str>, ReserveError> {
        self.inner.to_string_lossy(alloc)
    }

    /// Converts this path into an owned `PathBuf` allocated by `alloc`.
    pub fn to_path_buf_in(&self, alloc: Alloc) -> Result<PathBuf, ReserveError> {
        PathBuf::from_os_str_in(self.as_os_str(), alloc)
    }

    /// Returns `true` if the path is absolute.
    pub fn is_absolute(&self) -> bool {
        self.has_root()
    }

    /// Returns `true` if the path is relative.
    pub fn is_relative(&self) -> bool {
        !self.is_absolute()
    }

    /// Returns `true` if the path has a root.
    pub fn has_root(&self) -> bool {
        self.components().has_root()
    }

    /// Returns the path without its final component, if there is one.
    pub fn parent(&self) -> Option<&Path> {
        let mut comps = self.components();
        let comp = comps.next_back();
        comp.and_then(|p| match p {
            Component::Normal(_) | Component::CurDir | Component::ParentDir => {
                Some(comps.as_path())
            }
            _ => None,
        })
    }

    /// Produces an iterator over `Path` and its ancestors.
    pub fn ancestors(&self) -> Ancestors<'_> {
        Ancestors { next: Some(self) }
    }

    /// Returns the final component of the path, if there is one.
    pub fn file_name(&self) -> Option<&OsStr> {
        self.components().next_back().and_then(|p| match p {
            Component::Normal(p) => Some(p),
            _ => None,
        })
    }

    /// Returns a path that, when joined onto `base`, yields `self`.
    pub fn strip_prefix<P: AsRef<Path>>(&self, base: P) -> Result<&Path, StripPrefixError> {
        self._strip_prefix(base.as_ref())
    }

    fn _strip_prefix(&self, base: &Path) -> Result<&Path, StripPrefixError> {
        iter_after(self.components(), base.components())
            .map(|c| c.as_path())
            .ok_or(StripPrefixError(()))
    }

    /// Returns a path with the optional prefix removed.
    pub fn trim_prefix<P: AsRef<Path>>(&self, base: P) -> &Path {
        self._strip_prefix(base.as_ref()).unwrap_or(self)
    }

    /// Determines whether `base` is a prefix of `self`.
    pub fn starts_with<P: AsRef<Path>>(&self, base: P) -> bool {
        iter_after(self.components(), base.as_ref().components()).is_some()
    }

    /// Determines whether `child` is a suffix of `self`.
    pub fn ends_with<P: AsRef<Path>>(&self, child: P) -> bool {
        iter_after(self.components().rev(), child.as_ref().components().rev()).is_some()
    }

    /// Checks whether the path is empty.
    pub fn is_empty(&self) -> bool {
        self.as_os_str().is_empty()
    }

    /// Extracts the stem (non-extension) portion of `file_name`.
    pub fn file_stem(&self) -> Option<&OsStr> {
        self.file_name()
            .map(rsplit_file_at_dot)
            .and_then(|(before, after)| before.or(after))
    }

    /// Extracts the portion of `file_name` before the first non-leading dot.
    pub fn file_prefix(&self) -> Option<&OsStr> {
        self.file_name()
            .map(split_file_at_dot)
            .map(|(before, _after)| before)
    }

    /// Extracts the extension (without the leading dot) of `file_name`.
    pub fn extension(&self) -> Option<&OsStr> {
        self.file_name()
            .map(rsplit_file_at_dot)
            .and_then(|(before, after)| before.and(after))
    }

    /// Checks whether the path ends in a trailing separator.
    pub fn has_trailing_sep(&self) -> bool {
        self.as_os_str()
            .as_encoded_bytes()
            .last()
            .copied()
            .is_some_and(is_sep_byte)
    }

    /// Ensures that a path has a trailing separator, allocating if necessary.
    pub fn with_trailing_sep_in(&self, alloc: Alloc) -> Result<PathBuf, ReserveError> {
        if self.has_trailing_sep() {
            self.to_path_buf_in(alloc)
        } else {
            self.join_in("", alloc)
        }
    }

    /// Trims trailing separators from a path, if possible.
    pub fn trim_trailing_sep(&self) -> &Path {
        if self.has_trailing_sep() && (!self.has_root() || self.parent().is_some()) {
            let mut bytes = self.inner.as_encoded_bytes();
            while let Some((last, init)) = bytes.split_last()
                && is_sep_byte(*last)
            {
                bytes = init;
            }
            // SAFETY: trimming trailing ASCII bytes retains `OsStr` validity.
            Path::new(unsafe { OsStr::from_encoded_bytes_unchecked(bytes) })
        } else {
            self
        }
    }

    /// Creates an owned `PathBuf` with `path` adjoined to `self`.
    pub fn join_in<P: AsRef<Path>>(&self, path: P, alloc: Alloc) -> Result<PathBuf, ReserveError> {
        let mut buf = self.to_path_buf_in(alloc)?;
        buf.push(path)?;
        Ok(buf)
    }

    /// Creates an owned `PathBuf` like `self` but with the given file name.
    pub fn with_file_name_in<S: AsRef<OsStr>>(
        &self,
        file_name: S,
        alloc: Alloc,
    ) -> Result<PathBuf, ReserveError> {
        let mut buf = self.to_path_buf_in(alloc)?;
        buf.set_file_name(file_name)?;
        Ok(buf)
    }

    /// Creates an owned `PathBuf` like `self` but with the given extension.
    pub fn with_extension_in<S: AsRef<OsStr>>(
        &self,
        extension: S,
        alloc: Alloc,
    ) -> Result<PathBuf, PathError> {
        let extension = extension.as_ref();
        let self_len = self.as_os_str().len();
        let self_bytes = self.as_os_str().as_encoded_bytes();

        let (new_capacity, slice_to_copy) = match self.extension() {
            None => {
                let capacity = self_len
                    .checked_add(extension.len())
                    .and_then(|n| n.checked_add(1))
                    .ok_or(ReserveError::CapacityOverflow)?;
                (capacity, self_bytes)
            }
            Some(previous_extension) => {
                let keep = self_len - previous_extension.len();
                let capacity = keep
                    .checked_add(extension.len())
                    .ok_or(ReserveError::CapacityOverflow)?;
                (capacity, &self_bytes[..keep])
            }
        };

        let mut new_path = PathBuf::with_capacity_in(new_capacity, alloc)?;
        new_path.inner.push(OsStr::from_bytes(slice_to_copy))?;
        new_path.set_extension(extension)?;
        Ok(new_path)
    }

    /// Creates an owned `PathBuf` like `self` but with the extension added.
    pub fn with_added_extension_in<S: AsRef<OsStr>>(
        &self,
        extension: S,
        alloc: Alloc,
    ) -> Result<PathBuf, PathError> {
        let mut new_path = self.to_path_buf_in(alloc)?;
        new_path.add_extension(extension)?;
        Ok(new_path)
    }

    /// Produces an iterator over the `Component`s of the path.
    pub fn components(&self) -> Components<'_> {
        let prefix = parse_prefix(self.as_os_str());
        Components {
            path: self.as_u8_slice(),
            prefix,
            has_physical_root: has_physical_root(self.as_u8_slice(), prefix),
            front: if HAS_PREFIXES {
                State::Prefix
            } else {
                State::StartDir
            },
            back: State::Body,
        }
    }

    /// Produces an iterator over the path's components as `OsStr` slices.
    pub fn iter(&self) -> Iter<'_> {
        Iter {
            inner: self.components(),
        }
    }

    /// Returns an object that implements `Display` for safely printing paths.
    pub fn display(&self) -> Display<'_> {
        Display {
            inner: self.inner.display(),
        }
    }

    /// Returns the same path as `&Path`.
    pub fn as_path(&self) -> &Path {
        self
    }

    /// Converts a `Box<Path>` into a `PathBuf` without copying.
    pub fn into_path_buf(boxed: Box<Self>) -> PathBuf {
        // SAFETY: `Path` is `#[repr(transparent)]` over `OsStr`.
        let boxed = unsafe { core::mem::transmute::<Box<Path>, Box<OsStr>>(boxed) };
        PathBuf::from_os_string(OsStr::into_os_string(boxed))
    }

    /// Normalizes the path lexically, resolving `.` and `..` components.
    pub fn normalize_lexically_in(&self, alloc: Alloc) -> Result<PathBuf, NormalizeError> {
        let mut lexical = PathBuf::new_in(alloc);
        let mut iter = self.components().peekable();

        let root = match iter.peek() {
            Some(Component::ParentDir) => return Err(NormalizeError::ParentDirOutsideRoot),
            Some(p @ Component::RootDir) | Some(p @ Component::CurDir) => {
                lexical.push(p)?;
                iter.next();
                lexical.as_os_str().len()
            }
            Some(Component::Prefix(prefix)) => {
                lexical.push(prefix.as_os_str())?;
                iter.next();
                if let Some(p @ Component::RootDir) = iter.peek() {
                    lexical.push(p)?;
                    iter.next();
                }
                lexical.as_os_str().len()
            }
            None => return Ok(PathBuf::new_in(alloc)),
            Some(Component::Normal(_)) => 0,
        };

        for component in iter {
            match component {
                Component::RootDir => return Err(NormalizeError::ParentDirOutsideRoot),
                Component::Prefix(_) => return Err(NormalizeError::ParentDirOutsideRoot),
                Component::CurDir => continue,
                Component::ParentDir => {
                    if lexical.as_os_str().len() == root {
                        return Err(NormalizeError::ParentDirOutsideRoot);
                    }
                    lexical.pop();
                }
                Component::Normal(path) => lexical.push(path)?,
            }
        }
        Ok(lexical)
    }
}

impl fmt::Debug for Path {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, formatter)
    }
}

/// Helper struct for safely printing paths with `{}`.
pub struct Display<'a> {
    inner: ffi::Display<'a>,
}

impl fmt::Debug for Display<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.inner, f)
    }
}

impl fmt::Display for Display<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.inner, f)
    }
}

impl PartialEq for Path {
    fn eq(&self, other: &Path) -> bool {
        self.components() == other.components()
    }
}

impl PartialEq<str> for Path {
    fn eq(&self, other: &str) -> bool {
        self == Path::new(other)
    }
}

impl PartialEq<Path> for str {
    fn eq(&self, other: &Path) -> bool {
        Path::new(self) == other
    }
}

impl PartialEq<OsStr> for Path {
    fn eq(&self, other: &OsStr) -> bool {
        self == Path::new(other)
    }
}

impl PartialEq<Path> for OsStr {
    fn eq(&self, other: &Path) -> bool {
        Path::new(self) == other
    }
}

impl PartialEq<Path> for PathBuf {
    fn eq(&self, other: &Path) -> bool {
        self.as_path() == other
    }
}

impl PartialEq<PathBuf> for Path {
    fn eq(&self, other: &PathBuf) -> bool {
        self == other.as_path()
    }
}

impl PartialOrd<Path> for PathBuf {
    fn partial_cmp(&self, other: &Path) -> Option<cmp::Ordering> {
        Some(self.as_path().cmp(other))
    }
}

impl PartialOrd<PathBuf> for Path {
    fn partial_cmp(&self, other: &PathBuf) -> Option<cmp::Ordering> {
        Some(self.cmp(other.as_path()))
    }
}

impl PartialEq<str> for PathBuf {
    fn eq(&self, other: &str) -> bool {
        self.as_path() == other
    }
}

impl PartialEq<PathBuf> for str {
    fn eq(&self, other: &PathBuf) -> bool {
        other.as_path() == self
    }
}

impl PartialEq<OsStr> for PathBuf {
    fn eq(&self, other: &OsStr) -> bool {
        self.as_path() == other
    }
}

impl PartialEq<PathBuf> for OsStr {
    fn eq(&self, other: &PathBuf) -> bool {
        other.as_path() == self
    }
}

impl Eq for Path {}

impl Hash for Path {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let bytes = self.as_u8_slice();
        let mut component_start = 0;
        let mut chunk_bits: usize = 0;

        for i in 0..bytes.len() {
            if is_sep_byte(bytes[i]) {
                if i > component_start {
                    let to_hash = &bytes[component_start..i];
                    chunk_bits = chunk_bits.wrapping_add(to_hash.len());
                    chunk_bits = chunk_bits.rotate_right(2);
                    h.write(to_hash);
                }
                component_start = i + 1;
                let tail = &bytes[component_start..];
                component_start += match tail {
                    [b'.'] => 1,
                    [b'.', sep, ..] if is_sep_byte(*sep) => 1,
                    _ => 0,
                };
            }
        }
        if component_start < bytes.len() {
            let to_hash = &bytes[component_start..];
            chunk_bits = chunk_bits.wrapping_add(to_hash.len());
            chunk_bits = chunk_bits.rotate_right(2);
            h.write(to_hash);
        }
        h.write_usize(chunk_bits);
    }
}

impl PartialOrd for Path {
    fn partial_cmp(&self, other: &Path) -> Option<cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Path {
    fn cmp(&self, other: &Path) -> cmp::Ordering {
        compare_components(self.components(), other.components())
    }
}

impl AsRef<OsStr> for Path {
    fn as_ref(&self) -> &OsStr {
        &self.inner
    }
}

impl AsRef<Path> for Path {
    fn as_ref(&self) -> &Path {
        self
    }
}

impl AsRef<Path> for OsStr {
    fn as_ref(&self) -> &Path {
        Path::new(self)
    }
}

impl AsRef<Path> for OsString {
    fn as_ref(&self) -> &Path {
        Path::new(self)
    }
}

impl AsRef<Path> for str {
    fn as_ref(&self) -> &Path {
        Path::new(self)
    }
}

impl<'a> IntoIterator for &'a Path {
    type Item = &'a OsStr;
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Iter<'a> {
        self.iter()
    }
}

impl ops::Index<ops::RangeFull> for Path {
    type Output = OsStr;

    fn index(&self, _index: ops::RangeFull) -> &OsStr {
        &self.inner
    }
}

impl ops::Index<ops::RangeFull> for PathBuf {
    type Output = Path;

    fn index(&self, _index: ops::RangeFull) -> &Path {
        self.as_path()
    }
}

impl ops::IndexMut<ops::RangeFull> for PathBuf {
    fn index_mut(&mut self, _index: ops::RangeFull) -> &mut Path {
        self
    }
}

//////////////////////////////////////////////////////////////////////////////
// Fallible `ToOwned` support
//////////////////////////////////////////////////////////////////////////////

/// Fallible counterpart of `impl ToOwned for Path` from the standard library.
impl FallibleToOwned for Path {
    type Owned = PathBuf;

    fn to_owned_in(&self, alloc: Alloc) -> Result<PathBuf, ReserveError> {
        self.to_path_buf_in(alloc)
    }

    fn clone_into_in(&self, target: &mut PathBuf, _alloc: Alloc) -> Result<(), ReserveError> {
        // `clone_into` reuses the target's own allocator and spare capacity.
        target.inner.clone_from_in(self.as_os_str())
    }
}

impl<'a> From<&'a Path> for Cow<'a, Path> {
    fn from(s: &'a Path) -> Self {
        Cow::Borrowed(s)
    }
}

impl From<PathBuf> for Cow<'_, Path> {
    fn from(s: PathBuf) -> Self {
        Cow::Owned(s)
    }
}

impl<'a> From<&'a PathBuf> for Cow<'a, Path> {
    fn from(s: &'a PathBuf) -> Self {
        Cow::Borrowed(s.as_path())
    }
}
