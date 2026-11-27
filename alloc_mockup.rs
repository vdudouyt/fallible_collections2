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

impl Alloc {
    /// Default backend: libc malloc/realloc/free.
    pub const SYSTEM: Self = Self {
        malloc: libc::malloc,
        realloc: libc::realloc,
        free: libc::free,
    };

    /// Build a custom allocator from the `ares_library_init_mem` callbacks.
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
    pub unsafe fn alloc(&self, size: usize) -> *mut c_void {
        unsafe { (self.malloc)(size) }
    }

    pub unsafe fn realloc(&self, ptr: *mut c_void, size: usize) -> *mut c_void {
        unsafe { (self.realloc)(ptr, size) }
    }

    /// Raw free. NULL is a no-op, matching C `free`.
    pub unsafe fn dealloc(&self, ptr: *mut c_void) {
        if !ptr.is_null() {
            unsafe { (self.free)(ptr) };
        }
    }
}
