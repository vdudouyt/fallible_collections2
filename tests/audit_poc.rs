//! Security-regression tests.
//!
//! These were originally proof-of-concept exploits from a security audit of
//! this crate. Each test now pins the *fixed* behavior:
//!
//! 1. `String::remove_matches` must validate the (safe, user-implementable)
//!    `Pattern` trait's output before using it as byte offsets.
//! 2. `Arc::make_mut` (weak branch) must *move* the value out of the old
//!    allocation instead of cloning it, so no destructor is skipped.
//! 3. `BTreeMap::__compact` must clean up the partially rebuilt tree and
//!    restore `length` when an allocation fails.
//! 4. `thread::spawn` must honor the closure type's alignment.
//! 5. Custom `Alloc` backends must receive the documented alignment contract.
//! 6. `splice` must not trust an iterator's untrusted upper size-hint bound.

use std::cell::Cell;
use std::ffi::c_void;

use fallible_collections2::alloc::Alloc;
use fallible_collections2::vec_deque::VecDeque;
use fallible_collections2::{Arc, BTreeMap, Pattern, String, Vec};

// ---------------------------------------------------------------------------
// Mock allocator with an injectable failure point (mirrors the pattern used
// by tests/linked_list_fallible.rs).
// ---------------------------------------------------------------------------

thread_local! {
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static FAIL_AT: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Fails the `k`th allocation from now (0 = the next one).
fn fail_after(k: usize) {
    let at = ALLOCS.with(Cell::get) + k;
    FAIL_AT.with(|c| c.set(Some(at)));
}

fn allow_allocations() {
    FAIL_AT.with(|c| c.set(None));
}

fn live() -> usize {
    LIVE.with(Cell::get)
}

unsafe extern "C" fn mock_malloc(size: usize) -> *mut c_void {
    let index = ALLOCS.with(|c| {
        let index = c.get();
        c.set(index + 1);
        index
    });
    if FAIL_AT.with(Cell::get) == Some(index) {
        core::ptr::null_mut()
    } else {
        let ptr = unsafe { libc::malloc(size) };
        if !ptr.is_null() {
            LIVE.with(|c| c.set(c.get() + 1));
        }
        ptr
    }
}

unsafe extern "C" fn mock_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    if FAIL_AT.with(Cell::get) == Some(ALLOCS.with(Cell::get)) {
        return core::ptr::null_mut();
    }
    unsafe { libc::realloc(ptr, size) }
}

unsafe extern "C" fn mock_free(ptr: *mut c_void) {
    if !ptr.is_null() {
        LIVE.with(|c| c.set(c.get() - 1));
    }
    unsafe { libc::free(ptr) }
}

const MOCK: Alloc = Alloc::new(mock_malloc, mock_realloc, mock_free);

// ---------------------------------------------------------------------------
// 1. `Pattern` output validation in `String::remove_matches`.
// ---------------------------------------------------------------------------

/// Returns a match that splits the second character of "a\u{E9}b"
/// (bytes `61 C3 A9 62`): using `(1, 2)` as raw byte offsets would leave an
/// orphan continuation byte behind, invalidating the `String`.
struct SplitChar;

impl Pattern for SplitChar {
    fn find_in(&self, _haystack: &str) -> Option<(usize, usize)> {
        Some((1, 2))
    }
    fn rfind_in(&self, _haystack: &str) -> Option<(usize, usize)> {
        Some((1, 2))
    }
}

struct OutOfBounds;

impl Pattern for OutOfBounds {
    fn find_in(&self, _haystack: &str) -> Option<(usize, usize)> {
        Some((usize::MAX - 1, usize::MAX))
    }
    fn rfind_in(&self, _haystack: &str) -> Option<(usize, usize)> {
        Some((usize::MAX - 1, usize::MAX))
    }
}

struct Reversed;

impl Pattern for Reversed {
    fn find_in(&self, _haystack: &str) -> Option<(usize, usize)> {
        // `start > end`: with the old loop this was an infinite loop.
        Some((2, 1))
    }
    fn rfind_in(&self, _haystack: &str) -> Option<(usize, usize)> {
        Some((2, 1))
    }
}

struct ZeroWidthAtGarbage;

impl Pattern for ZeroWidthAtGarbage {
    fn find_in(&self, haystack: &str) -> Option<(usize, usize)> {
        // Zero-width match at a non-boundary offset.
        if haystack.is_empty() {
            None
        } else {
            Some((2, 2))
        }
    }
    fn rfind_in(&self, haystack: &str) -> Option<(usize, usize)> {
        if haystack.is_empty() {
            None
        } else {
            Some((2, 2))
        }
    }
}

#[test]
fn pattern_validation_rejects_bad_offsets() {
    let cases: std::vec::Vec<(&str, Box<dyn Pattern>)> = std::vec![
        ("a\u{E9}b", Box::new(SplitChar)),
        ("a\u{E9}b", Box::new(OutOfBounds)),
        ("a\u{E9}b", Box::new(Reversed)),
        ("a\u{E9}b", Box::new(ZeroWidthAtGarbage)),
    ];
    for (input, pat) in cases {
        let mut s = String::from_str_in(input, Alloc::SYSTEM).unwrap();
        s.remove_matches(PatternByRef(&*pat));
        assert_eq!(s.as_str(), input, "string must be unchanged");
        assert!(std::str::from_utf8(s.as_bytes()).is_ok());
    }
}

/// Forwards to a `&dyn Pattern` so `remove_matches` can be called with it.
struct PatternByRef<'a>(&'a dyn Pattern);

impl Pattern for PatternByRef<'_> {
    fn find_in(&self, haystack: &str) -> Option<(usize, usize)> {
        self.0.find_in(haystack)
    }
    fn rfind_in(&self, haystack: &str) -> Option<(usize, usize)> {
        self.0.rfind_in(haystack)
    }
}

#[test]
fn pattern_remove_matches_still_works() {
    // Sanity: well-formed patterns behave like std.
    let mut s = String::from_str_in("abcabc", Alloc::SYSTEM).unwrap();
    s.remove_matches("b");
    assert_eq!(s.as_str(), "acac");

    let mut s = String::from_str_in("ééx", Alloc::SYSTEM).unwrap();
    s.remove_matches('é');
    assert_eq!(s.as_str(), "x");

    let mut s = String::from_str_in("hello", Alloc::SYSTEM).unwrap();
    s.remove_matches("");
    assert_eq!(s.as_str(), "hello");
}

// ---------------------------------------------------------------------------
// 2. `Arc::make_mut` weak branch: the value must be *moved* into the new
// allocation so the old allocation can be freed by the last `Weak` without
// skipping any destructor.
// ---------------------------------------------------------------------------

// Keep the counter per test thread: these tests run in parallel, and a shared
// counter would let one test observe another test's creations/drops.
thread_local! {
    static ALIVE: Cell<isize> = const { Cell::new(0) };
}

fn alive() -> isize {
    ALIVE.with(Cell::get)
}

#[derive(Clone)]
struct Tracked;

impl Tracked {
    fn new() -> Self {
        ALIVE.with(|c| c.set(c.get() + 1));
        Tracked
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        ALIVE.with(|c| c.set(c.get() - 1));
    }
}

#[test]
fn arc_make_mut_weak_branch_moves_value() {
    ALIVE.with(|c| c.set(0));
    let mut a = Arc::new_in(Tracked::new(), Alloc::SYSTEM).unwrap();
    let weak = Arc::downgrade(&a);
    *Arc::<Tracked>::make_mut(&mut a).unwrap() = Tracked::new();
    drop(a);
    drop(weak);
    // If the old value had been cloned instead of moved, one `Tracked`
    // instance would never be dropped and `ALIVE` would be 1.
    assert_eq!(alive(), 0);
}

/// `Tracked` inside an over-aligned wrapper: exercises the header-based
/// over-alignment path of the move under Miri.
#[repr(align(64))]
#[derive(Clone)]
struct OverAligned(Tracked);

#[test]
fn arc_make_mut_weak_branch_overaligned() {
    ALIVE.with(|c| c.set(0));
    let mut a = Arc::new_in(OverAligned(Tracked::new()), Alloc::SYSTEM).unwrap();
    let weak = Arc::downgrade(&a);
    let r = Arc::<OverAligned>::make_mut(&mut a).unwrap();
    assert_eq!((r as *const OverAligned).addr() % 64, 0);
    drop(a);
    drop(weak);
    assert_eq!(alive(), 0);
}

#[test]
fn arc_make_mut_weak_branch_moves_slice() {
    ALIVE.with(|c| c.set(0));
    let mut a = Arc::from_array_in([Tracked::new(), Tracked::new()], Alloc::SYSTEM).unwrap();
    let weak = Arc::downgrade(&a);
    Arc::<[Tracked]>::make_mut(&mut a).unwrap()[0] = Tracked::new();
    drop(a);
    drop(weak);
    assert_eq!(alive(), 0);
}

#[test]
fn arc_make_mut_weak_branch_moves_str() {
    let mut a = Arc::from_str_in("hello", Alloc::SYSTEM).unwrap();
    let weak = Arc::downgrade(&a);
    {
        let r = Arc::<str>::make_mut(&mut a).unwrap();
        assert_eq!(r, "hello", "payload must be moved intact");
        r.make_ascii_uppercase();
    }
    drop(a);
    drop(weak);
}

// ---------------------------------------------------------------------------
// 3. `BTreeMap::__compact`: allocation failure must not leak the partially
// rebuilt tree nor corrupt `length`.
// ---------------------------------------------------------------------------

#[test]
fn btree_compact_failure_leaves_no_leak_and_consistent_len() {
    // Fail the allocation at successive offsets inside `__compact`: the very
    // first allocation (`Root::new`) and each node split inside `bulk_push`.
    for offset in 0..16 {
        let mut map: BTreeMap<u32, u32> = BTreeMap::new_in(MOCK);
        for i in 0..100 {
            map.insert(i, i).unwrap();
        }
        fail_after(offset);
        let _ = map.__compact();
        allow_allocations();

        // `length` must match the tree contents.
        assert_eq!(
            map.len(),
            map.iter().count(),
            "offset {offset}: length corrupted"
        );
        // The map stays fully usable: insert and iterate again.
        map.insert(u32::MAX, u32::MAX).unwrap();
        let count = map.iter().count();
        assert_eq!(map.len(), count, "offset {offset}: after re-insert");
        drop(map);
        // No node leaked: every allocation is freed again.
        assert_eq!(live(), 0, "offset {offset}: leaked nodes");
    }
}

#[test]
fn btree_compact_success_roundtrip() {
    let mut map: BTreeMap<u32, u32> = BTreeMap::new_in(MOCK);
    for i in 0..200 {
        map.insert(i, i * 2).unwrap();
    }
    map.__compact().unwrap();
    assert_eq!(map.len(), 200);
    for (k, v) in map.iter() {
        assert_eq!(*v, *k * 2);
    }
    drop(map);
    assert_eq!(live(), 0);
}

// ---------------------------------------------------------------------------
// 4. `thread::spawn` must honor `align_of::<ThreadArg<F>>()`.
//
// Not runnable under Miri (raw `pthread_create` is not supported there).
// ---------------------------------------------------------------------------

#[cfg(not(miri))]
mod thread_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    #[repr(align(4096))]
    #[derive(Clone, Copy)]
    struct PageAligned {
        payload: u64,
    }

    #[test]
    fn spawn_writes_overaligned_closure_correctly() {
        static OBSERVED_MOD: AtomicUsize = AtomicUsize::new(usize::MAX);
        static OBSERVED_PAYLOAD: AtomicUsize = AtomicUsize::new(0);
        let aligned = PageAligned { payload: 42 };
        let handle = fallible_collections2::thread::spawn(
            move || {
                OBSERVED_PAYLOAD.store(aligned.payload as usize, SeqCst);
                OBSERVED_MOD.store((&aligned as *const PageAligned).addr() % 4096, SeqCst);
            },
            Alloc::SYSTEM,
        )
        .expect("spawn failed");
        handle.join().expect("join failed");
        assert_eq!(OBSERVED_MOD.load(SeqCst), 0, "closure payload misaligned");
        assert_eq!(OBSERVED_PAYLOAD.load(SeqCst), 42);
    }

    #[test]
    fn spawn_failure_path_frees_the_argument() {
        use fallible_collections2::thread::spawn;
        // Force the argument allocation itself to fail; the closure must be
        // dropped exactly once on that path.
        static DROPS: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C" fn fail_malloc(_size: usize) -> *mut c_void {
            core::ptr::null_mut()
        }
        unsafe extern "C" fn noop_realloc(ptr: *mut c_void, _size: usize) -> *mut c_void {
            ptr
        }
        unsafe extern "C" fn noop_free(_ptr: *mut c_void) {}
        const FAILING: Alloc = Alloc::new(fail_malloc, noop_realloc, noop_free);

        struct Tracked;
        impl Drop for Tracked {
            fn drop(&mut self) {
                DROPS.fetch_add(1, SeqCst);
            }
        }
        let captured = Tracked;
        let err = match spawn(move || drop(captured), FAILING) {
            Err(err) => err,
            Ok(_) => panic!("spawn should have failed"),
        };
        assert_eq!(err, libc::ENOMEM);
        // The closure was dropped when the argument allocation failed.
        assert_eq!(DROPS.load(SeqCst), 1);
    }
}

// ---------------------------------------------------------------------------
// 5. Alignment contract of `Alloc` and its `Allocator` implementation.
// ---------------------------------------------------------------------------

#[test]
fn system_alloc_alignment_contract() {
    for size in [1usize, 3, 8, 64, 1000] {
        let ptr = unsafe { Alloc::SYSTEM.alloc(size) };
        assert!(!ptr.is_null());
        // Miri's C heap intentionally returns under-aligned pointers for
        // small sizes, so the `max_align_t` contract is only checked on real
        // allocators.
        if !cfg!(miri) {
            assert_eq!(ptr.addr() % core::mem::align_of::<libc::max_align_t>(), 0);
        }
        unsafe { Alloc::SYSTEM.dealloc(ptr) };
    }
}

#[test]
fn allocator_impl_overaligned_roundtrip() {
    use allocator_api2::alloc::{AllocError, Allocator};
    use core::alloc::Layout;
    use core::ptr::NonNull;

    fn roundtrip(align: usize) {
        let layout = Layout::from_size_align(128, align).unwrap();
        let Ok(ptr): Result<NonNull<[u8]>, AllocError> = MOCK.allocate(layout) else {
            panic!("allocate failed for align {align}");
        };
        let data = ptr.cast::<u8>().as_ptr();
        assert_eq!(data as usize % align, 0, "align {align}");
        unsafe {
            for i in 0..128 {
                data.add(i).write(i as u8);
            }
            for i in 0..128 {
                assert_eq!(data.add(i).read(), i as u8);
            }
            MOCK.deallocate(NonNull::new_unchecked(data), layout);
        }
    }
    // malloc-grade and over-aligned allocations (the header path).
    roundtrip(1);
    roundtrip(core::mem::align_of::<libc::max_align_t>());
    roundtrip(32);
    roundtrip(256);
    roundtrip(4096);
    assert_eq!(live(), 0);
}

// ---------------------------------------------------------------------------
// 6. `splice` must not trust untrusted upper size hints.
// ---------------------------------------------------------------------------

/// Yields three items but advertises an unbounded upper size hint.
struct LyingIter {
    remaining: usize,
}

impl Iterator for LyingIter {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        if self.remaining == 0 {
            None
        } else {
            self.remaining -= 1;
            Some(100 + self.remaining as u32)
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(usize::MAX))
    }
}

#[test]
fn vec_splice_ignores_untrusted_upper_hint() {
    let mut v = Vec::from_slice_in(&[0u32, 1, 2, 3, 4], Alloc::SYSTEM).unwrap();
    let splice = v.splice(1..3, LyingIter { remaining: 3 }).unwrap();
    drop(splice);
    assert_eq!(v.as_slice(), &[0, 102, 101, 100, 3, 4]);
}

#[test]
fn vecdeque_splice_ignores_untrusted_upper_hint() {
    let mut d: VecDeque<u32> = VecDeque::from_array_in([0, 1, 2, 3, 4], Alloc::SYSTEM).unwrap();
    let splice = d.splice(1..3, LyingIter { remaining: 3 }).unwrap();
    drop(splice);
    let out: std::vec::Vec<u32> = d.iter().copied().collect();
    assert_eq!(out.as_slice(), &[0, 102, 101, 100, 3, 4]);
}

#[test]
fn vec_splice_grows_beyond_hint() {
    // An iterator yielding far more than its (zero) lower hint: the batched
    // `Splice::drop` must still place every element correctly.
    let mut v = Vec::from_slice_in(&[0u32, 1, 2], Alloc::SYSTEM).unwrap();
    let splice = v
        .splice(1..2, std::iter::repeat_n(7u32, 500).filter(|_| true))
        .unwrap();
    drop(splice);
    let mut expected = vec![0u32];
    expected.extend(std::iter::repeat_n(7u32, 500));
    expected.push(2);
    assert_eq!(v.as_slice(), expected.as_slice());
}

#[test]
fn vecdeque_splice_grows_beyond_hint() {
    let mut d: VecDeque<u32> = VecDeque::from_array_in([0, 1, 2], Alloc::SYSTEM).unwrap();
    let splice = d
        .splice(1..2, std::iter::repeat_n(7u32, 500).filter(|_| true))
        .unwrap();
    drop(splice);
    let out: std::vec::Vec<u32> = d.iter().copied().collect();
    let mut expected = vec![0u32];
    expected.extend(std::iter::repeat_n(7u32, 500));
    expected.push(2);
    assert_eq!(out.as_slice(), expected.as_slice());
}
