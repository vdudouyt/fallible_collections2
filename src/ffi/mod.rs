//! Fallible ports of the OS-string types used by [`crate::path`].

mod os_str;

pub use os_str::{Display, OsStr, OsString};
