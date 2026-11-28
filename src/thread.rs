//! Minimal native-thread launcher with allocator-controlled Rust bookkeeping.
//!
//! The pthread implementation may still allocate its own descriptor/TLS/stack
//! bookkeeping. The closure and this crate's per-thread argument are allocated
//! through the supplied [`Alloc`].

use core::mem;
use core::ptr;

use crate::alloc::Alloc;

pub struct JoinHandle {
    id: libc::pthread_t,
}

unsafe impl Send for JoinHandle {}

struct ThreadArg<F> {
    alloc: Alloc,
    f: F,
}

/// Spawn `f` on a new native thread. Returns the pthread error number on
/// failure (`ENOMEM` for our own argument allocation).
pub fn spawn<F>(f: F, alloc: Alloc) -> Result<JoinHandle, i32>
where
    F: FnOnce() + Send + 'static,
{
    let ptr = unsafe { alloc.alloc(mem::size_of::<ThreadArg<F>>().max(1)) }
        .cast::<ThreadArg<F>>();
    if ptr.is_null() {
        return Err(libc::ENOMEM);
    }
    unsafe { ptr.write(ThreadArg { alloc, f }) };

    let mut id: libc::pthread_t = unsafe { mem::zeroed() };
    let rc = unsafe { libc::pthread_create(&mut id, ptr::null(), start::<F>, ptr.cast()) };
    if rc != 0 {
        unsafe {
            drop(ptr.read());
            alloc.dealloc(ptr.cast());
        }
        return Err(rc);
    }
    Ok(JoinHandle { id })
}

extern "C" fn start<F: FnOnce()>(raw: *mut libc::c_void) -> *mut libc::c_void {
    let arg = unsafe { ptr::read(raw as *mut ThreadArg<F>) };
    let alloc = arg.alloc;
    (arg.f)();
    unsafe { alloc.dealloc(raw) };
    ptr::null_mut()
}

impl JoinHandle {
    /// Block until the thread exits. Returns the pthread error, if any.
    pub fn join(self) -> Result<(), i32> {
        let rc = unsafe { libc::pthread_join(self.id, ptr::null_mut()) };
        if rc == 0 { Ok(()) } else { Err(rc) }
    }
}

impl Drop for JoinHandle {
    fn drop(&mut self) {
        unsafe { libc::pthread_detach(self.id) };
    }
}
