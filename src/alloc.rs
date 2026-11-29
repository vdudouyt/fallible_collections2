//! Allocator API used by the collections in this crate.
//!
//! This mirrors `alloc_mockup.rs`: a cheap-to-copy, C-style allocator. Unlike
//! `allocator_api`, deallocation only needs the pointer (not the layout/size).

use core::alloc::Layout;
use core::ffi::c_void;
use core::mem::{align_of, size_of};
use core::ptr::{self, NonNull};

use allocator_api2::alloc::{AllocError, Allocator};

pub type MallocFn = unsafe extern "C" fn(usize) -> *mut c_void;
pub type ReallocFn = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;
pub type FreeFn = unsafe extern "C" fn(*mut c_void);

/// The C-style allocator. Cheap to copy; this is the value passed around to
/// objects/containers that need to allocate.
#[derive(Clone, Copy)]
pub struct Alloc {
    malloc: MallocFn,
    realloc: ReallocFn,
    free: FreeFn,
}

impl core::fmt::Debug for Alloc {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Alloc").finish_non_exhaustive()
    }
}

impl Alloc {
    /// Default backend: libc malloc/realloc/free.
    pub const SYSTEM: Self = Self {
        malloc: libc::malloc,
        realloc: libc::realloc,
        free: libc::free,
    };

    /// Build a custom allocator from the `ares_library_init_mem` callbacks.
    ///
    /// # Contract
    ///
    /// `malloc` and `realloc` are trusted to behave like their C namesakes.
    /// In particular, every pointer they return (non-null) must be **aligned
    /// to at least `align_of::<libc::max_align_t>()`** (16 on most 64-bit
    /// targets, 8 on most 32-bit ones) and valid for the requested size. This
    /// crate's *safe* collection code assumes that guarantee: a custom
    /// allocator returning under-aligned pointers would turn plain
    /// `Vec<u64>::push` into a misaligned (undefined) access. The alignment
    /// is checked with `debug_assert!` in debug builds.
    ///
    /// In a real implementation, missing `realloc` must NOT silently keep
    /// `libc::realloc`: libc's realloc may not be valid for a pointer returned
    /// by a custom `malloc`. Either require all three callbacks, or provide a
    /// fallback that uses the custom malloc + copy + custom free.
    pub const fn new(malloc: MallocFn, realloc: ReallocFn, free: FreeFn) -> Self {
        Self {
            malloc,
            realloc,
            free,
        }
    }

    /// Raw allocation. No layout/alignment metadata is kept here; C-style
    /// allocators only need a size.
    ///
    /// # Safety
    ///
    /// `size` must be non-zero. The returned pointer is either null or points
    /// to at least `size` accessible bytes **aligned to
    /// `align_of::<libc::max_align_t>()`** (see [`Alloc::new`]); the caller
    /// must check for null.
    pub unsafe fn alloc(&self, size: usize) -> *mut c_void {
        let raw = unsafe { (self.malloc)(size) };
        // Miri's C heap intentionally returns under-aligned pointers for
        // small sizes to stress code, so the contract check only runs
        // outside the interpreter.
        if !cfg!(miri) {
            debug_assert!(raw.is_null() || raw.addr() % MALLOC_ALIGN == 0);
        }
        raw
    }

    /// Raw reallocation.
    ///
    /// # Safety
    ///
    /// `ptr` must have been returned by this allocator's `malloc`/`realloc`
    /// (or be null) and `size` must be non-zero. On failure the original
    /// allocation is left untouched and null is returned. A non-null result
    /// must be aligned to `align_of::<libc::max_align_t>()`, like `malloc`.
    pub unsafe fn realloc(&self, ptr: *mut c_void, size: usize) -> *mut c_void {
        let raw = unsafe { (self.realloc)(ptr, size) };
        // See `alloc` for why the contract check is skipped under Miri.
        if !cfg!(miri) {
            debug_assert!(raw.is_null() || raw.addr() % MALLOC_ALIGN == 0);
        }
        raw
    }

    /// Raw free. NULL is a no-op, matching C `free`.
    ///
    /// # Safety
    ///
    /// `ptr` must have been returned by this allocator and not freed before.
    pub unsafe fn dealloc(&self, ptr: *mut c_void) {
        if !ptr.is_null() {
            unsafe { (self.free)(ptr) };
        }
    }

    pub fn malloc_fn(&self) -> MallocFn {
        self.malloc
    }
    pub fn realloc_fn(&self) -> ReallocFn {
        self.realloc
    }
    pub fn free_fn(&self) -> FreeFn {
        self.free
    }

    /// Deallocate a pointer produced by [`Allocator::allocate`](allocator_api2::alloc::Allocator::allocate)
    /// using its original layout. Needed when ownership metadata travels with
    /// the allocation rather than in a container.
    ///
    /// # Safety
    /// `ptr` and `layout` must match a previous allocation from this `Alloc`.
    pub unsafe fn dealloc_layout(&self, ptr: NonNull<u8>, layout: Layout) {
        unsafe { <Self as Allocator>::deallocate(self, ptr, layout) }
    }

    /// Returns `true` when both handles use the same allocation callbacks.
    ///
    /// Containers use this before transferring ownership of allocations
    /// between instances (for example `LinkedList::append`): freeing memory
    /// through different callbacks would violate the allocator contract.
    pub fn is_same(self, other: Self) -> bool {
        core::ptr::fn_addr_eq(self.malloc, other.malloc)
            && core::ptr::fn_addr_eq(self.realloc, other.realloc)
            && core::ptr::fn_addr_eq(self.free, other.free)
    }
}

/// Alignment guaranteed by C `malloc`/`realloc`.
const MALLOC_ALIGN: usize = align_of::<libc::max_align_t>();

/// Bytes reserved in front of an over-aligned allocation to store its base
/// pointer (needed because the raw [`Alloc`] API is size-free).
const HEADER: usize = size_of::<*mut c_void>();

/// Adapter that exposes the size-only [`Alloc`] through the `allocator-api2`
/// [`Allocator`] trait used by hashbrown.
///
/// `allocator-api2` passes a `Layout` to `deallocate`, which is enough to know
/// whether the allocation was padded without keeping any per-allocation state.
unsafe impl Allocator for Alloc {
    fn allocate(&self, layout: Layout) -> Result<NonNull<[u8]>, AllocError> {
        if layout.size() == 0 {
            // `NonNull::dangling` is aligned for `u8` only. Zero-sized requests
            // must still honor the requested alignment.
            // SAFETY: the address is non-zero and aligned; it is never read.
            let ptr = unsafe { NonNull::new_unchecked(layout.align() as *mut u8) };
            return Ok(NonNull::slice_from_raw_parts(ptr, 0));
        }

        if layout.align() <= MALLOC_ALIGN {
            // SAFETY: `layout.size()` is non-zero.
            let raw = unsafe { self.alloc(layout.size()) };
            let ptr = NonNull::new(raw.cast::<u8>()).ok_or(AllocError)?;
            return Ok(NonNull::slice_from_raw_parts(ptr, layout.size()));
        }

        // Over-allocate so we can align the returned pointer and still store
        // the original `malloc` result in front of it.
        let total = layout
            .size()
            .checked_add(layout.align() - 1)
            .and_then(|n| n.checked_add(HEADER))
            .ok_or(AllocError)?;
        if total > isize::MAX as usize {
            return Err(AllocError);
        }

        // SAFETY: `total` is non-zero.
        let base = unsafe { self.alloc(total) };
        if base.is_null() {
            return Err(AllocError);
        }
        let base_ptr = base.cast::<u8>();
        let base_addr = base_ptr as usize;
        // A `malloc` result beyond `isize::MAX` cannot be dereferenced anyway;
        // free it and report failure instead of risking wrapped arithmetic.
        let data_addr = if base_addr > isize::MAX as usize {
            None
        } else {
            base_addr
                .checked_add(HEADER)
                .and_then(|n| n.checked_add(layout.align() - 1))
                .map(|n| n & !(layout.align() - 1))
        };
        let Some(data_addr) = data_addr else {
            // SAFETY: `base` is a live allocation from this allocator.
            unsafe { self.dealloc(base) };
            return Err(AllocError);
        };
        // Align by pointer arithmetic so the resulting pointer keeps the
        // provenance of `base`.
        // SAFETY: `data_addr - base_addr <= HEADER + align - 1`, which is
        // covered by `total`.
        let data = unsafe { base_ptr.add(data_addr - base_addr) };

        // SAFETY: `data - HEADER >= base` and the write is unaligned-safe.
        unsafe {
            ptr::write_unaligned(data.sub(HEADER).cast::<*mut c_void>(), base);
        }
        // SAFETY: `data` is non-null and aligned by construction.
        let ptr = unsafe { NonNull::new_unchecked(data) };
        Ok(NonNull::slice_from_raw_parts(ptr, layout.size()))
    }

    unsafe fn deallocate(&self, ptr: NonNull<u8>, layout: Layout) {
        if layout.size() == 0 {
            return;
        }
        if layout.align() <= MALLOC_ALIGN {
            // SAFETY: the caller guarantees this pointer came from `allocate`.
            unsafe { self.dealloc(ptr.as_ptr().cast()) };
        } else {
            // SAFETY: over-aligned allocations store their base pointer in the
            // `HEADER` bytes before the aligned pointer.
            let header = unsafe { ptr.as_ptr().sub(HEADER) }.cast::<*mut c_void>();
            let base = unsafe { ptr::read_unaligned(header) };
            // SAFETY: `base` was returned by this allocator's `malloc`.
            unsafe { self.dealloc(base) };
        }
    }
}
