//! Allocation-controlled, read-only environment access.
//!
//! On Unix, `getenv` is not synchronized with concurrent environment
//! mutation. Callers must not mutate the process environment while another
//! thread reads it.

use crate::alloc::Alloc;
use crate::c_string::{CString, NewError};
use crate::raw_vec::ReserveError;
use crate::string::FromUtf8Error;
use crate::{String, Vec};

#[derive(Debug)]
pub enum Error {
    Alloc(ReserveError),
    InvalidName(NewError),
    NotUnicode(FromUtf8Error),
}

impl From<ReserveError> for Error {
    fn from(value: ReserveError) -> Self { Self::Alloc(value) }
}
impl From<NewError> for Error {
    fn from(value: NewError) -> Self { Self::InvalidName(value) }
}
impl From<FromUtf8Error> for Error {
    fn from(value: FromUtf8Error) -> Self { Self::NotUnicode(value) }
}

/// Copy the value of `name` into allocator-backed storage.
///
/// Returns `Ok(None)` when the variable is unset.
pub fn var_in(name: &str, alloc: Alloc) -> Result<Option<String>, Error> {
    let name = CString::new_in(name.as_bytes(), alloc)?;
    let value = unsafe { libc::getenv(name.as_ptr()) };
    if value.is_null() {
        return Ok(None);
    }
    let bytes = unsafe { core::ffi::CStr::from_ptr(value) }.to_bytes();
    let mut out = Vec::new_in(alloc);
    out.extend_from_slice(bytes)?;
    Ok(Some(String::from_utf8(out)?))
}
