//! Minimal native-thread launcher with allocator-controlled Rust bookkeeping.
//!
//! The pthread implementation may still allocate its own descriptor/TLS/stack
//! bookkeeping. The closure and this crate's per-thread argument are allocated
//! through the supplied [`Alloc`].

use core::mem;
use core::mem::align_of;
use core::mem::size_of;
use core::ptr::{self, NonNull};

use crate::alloc::Alloc;
use crate::raw_vec::{alloc_bytes, dealloc_bytes};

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
    // Route through `alloc_bytes` so over-aligned closure types (e.g. a
    // closure capturing a `#[repr(align(32))]` value) get a properly aligned
    // allocation: the raw `Alloc::alloc` only guarantees `max_align_t`
    // alignment, which would make the `ThreadArg` write below a misaligned
    // (undefined) access.
    let ptr = alloc_bytes(alloc, size_of::<ThreadArg<F>>(), align_of::<ThreadArg<F>>())
        .map_err(|_| libc::ENOMEM)?;
    // SAFETY: `alloc_bytes` returned a pointer aligned and sized for
    // `ThreadArg<F>`; the payload is written before any other access.
    unsafe {
        ptr.as_ptr()
            .cast::<ThreadArg<F>>()
            .write(ThreadArg { alloc, f })
    };

    let mut id: libc::pthread_t = unsafe { mem::zeroed() };
    let rc = unsafe { libc::pthread_create(&mut id, ptr::null(), start::<F>, ptr.as_ptr().cast()) };
    if rc != 0 {
        // SAFETY: the argument was written above and `pthread_create` failed,
        // so no other thread can be reading it.
        unsafe {
            drop(ptr.as_ptr().cast::<ThreadArg<F>>().read());
            dealloc_bytes(alloc, ptr, align_of::<ThreadArg<F>>());
        }
        return Err(rc);
    }
    Ok(JoinHandle { id })
}

extern "C" fn start<F: FnOnce()>(raw: *mut libc::c_void) -> *mut libc::c_void {
    // SAFETY: `raw` points to the `ThreadArg<F>` allocated and written by
    // `spawn`; ownership is passed to this thread.
    let arg = unsafe { ptr::read(raw as *mut ThreadArg<F>) };
    let alloc = arg.alloc;
    let align = align_of::<ThreadArg<F>>();
    (arg.f)();
    // SAFETY: `raw` came from `alloc_bytes` with `align` and is freed exactly
    // once here; the argument was moved out above so nothing is dropped twice.
    unsafe { dealloc_bytes(alloc, NonNull::new_unchecked(raw.cast::<u8>()), align) };
    ptr::null_mut()
}

impl JoinHandle {
    /// Block until the thread exits. Returns the pthread error, if any.
    pub fn join(self) -> Result<(), i32> {
        let rc = unsafe { libc::pthread_join(self.id, ptr::null_mut()) };
        if rc == 0 {
            // The thread is gone and its (possibly recycled) id must not be
            // used again: consume the handle without running `Drop`, which
            // would call `pthread_detach` on the already-joined id.
            mem::forget(self);
            Ok(())
        } else {
            // The join failed and the thread is still running (e.g. `EDEADLK`
            // would be detected); detaching it on drop avoids a zombie.
            Err(rc)
        }
    }
}

impl Drop for JoinHandle {
    fn drop(&mut self) {
        // SAFETY: `self.id` is a live, unjoined thread: `join` forgets the
        // handle on success so this only runs for never-joined threads.
        unsafe { libc::pthread_detach(self.id) };
    }
}
