//! Allocation-controlled file helpers.
//!
//! Only the small surface c-ares needs is provided: read a whole file into a
//! caller-allocated byte buffer or string. Paths and contents use the supplied
//! [`Alloc`]; the operating system's `open`/`read`/`close` do not allocate
//! through this crate.

use crate::alloc::Alloc;
use crate::c_string::{CString, NewError};
use crate::raw_vec::ReserveError;
use crate::string::FromUtf8Error;
use crate::{String, Vec};

#[derive(Debug)]
pub enum Error {
    Alloc(ReserveError),
    InvalidPath(NewError),
    Os(i32),
    Utf8(FromUtf8Error),
}

impl From<ReserveError> for Error {
    fn from(value: ReserveError) -> Self { Self::Alloc(value) }
}
impl From<NewError> for Error {
    fn from(value: NewError) -> Self { Self::InvalidPath(value) }
}
impl From<FromUtf8Error> for Error {
    fn from(value: FromUtf8Error) -> Self { Self::Utf8(value) }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn last_errno() -> i32 { unsafe { *libc::__errno_location() } }

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
fn last_errno() -> i32 { unsafe { *libc::__error() } }

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd"
)))]
fn last_errno() -> i32 { unsafe { *libc::__errno_location() } }

/// Read a file into an allocator-backed byte vector.
pub fn read_to_end_in(path: &str, alloc: Alloc) -> Result<Vec<u8>, Error> {
    let path = CString::new_in(path.as_bytes(), alloc)?;
    let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(Error::Os(last_errno()));
    }

    let mut out = Vec::new_in(alloc);
    let mut chunk = [0u8; 8192];
    let result = loop {
        let n = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
        if n == 0 {
            break Ok(());
        }
        if n < 0 {
            let errno = last_errno();
            if errno == libc::EINTR {
                continue;
            }
            break Err(Error::Os(errno));
        }
        if let Err(e) = out.extend_from_slice(&chunk[..n as usize]) {
            break Err(Error::Alloc(e));
        }
    };
    let _ = unsafe { libc::close(fd) };
    result.map(|()| out)
}

/// Read a UTF-8 file into an allocator-backed string.
pub fn read_to_string_in(path: &str, alloc: Alloc) -> Result<String, Error> {
    let bytes = read_to_end_in(path, alloc)?;
    Ok(String::from_utf8(bytes)?)
}
