//! Running out of memory without losing the run.
//!
//! A run over a whole image verifies many functions at once, and what one of them needs is
//! not known before it is tried.  When the machine (or the limit the process runs under)
//! has no more memory to give, Rust's answer is to abort the process: every result reached
//! in hours of work would be lost with it, and nothing would say which functions were being
//! verified.
//!
//! With [`Reserve`] as its global allocator (the `cverif` executable installs it), a process
//! instead does this when an allocation fails:
//!
//! 1. It frees a reserve of address space set aside at the first allocation, and tries
//!    again.  The allocation that failed, and those that follow, are served from it.
//! 2. It asks for a function's verification to be given up ([`pressed`]).  The function that
//!    answers (one that has built many terms; any, after a second) stops as it does at its
//!    cap on terms, by unwinding: it is `BOUNDED`, `out of memory` (see [`STOPPED`]), what it
//!    held is freed, the reserve is set aside again, and the run goes on with every other
//!    function.  Its result says that another run may end otherwise, and no cache keeps it.
//! 3. An allocation that still fails waits for that memory, a few seconds at most, asking
//!    again as it waits.
//! 4. If nothing comes, the allocation fails for good, which for most of them ends the
//!    process.  Before that a line on the standard error names the functions that were
//!    being verified ([`enter`]), written without allocating.
//!
//! On Linux an allocation also fails where the process has as many memory mappings as the
//! kernel gives one (`vm.max_map_count`), whatever memory is free.  Each allocation that
//! fails looks at that, and where it is so everything that says "out of memory" says that
//! too, and what to do about it ([`mappings_exhausted`]).
//!
//! A process can also be told to keep its memory under a limit ([`set_limit`]): it then
//! watches what it uses and backs off before an allocation fails or the system ends it, by
//! starting less at once and by giving functions up in the same way.
//!
//! Where the system's allocator is not fit for such a run (the C library of the `musl`
//! targets: each group of a few blocks is a memory mapping of its own there, and a run over
//! a large image reached the most mappings Linux gives a process with most of its memory
//! free), [`Reserve`] serves the blocks itself, out of large pieces it takes from the
//! system (see `heap`).  What a function given up frees is then free in the heap, and
//! seldom a whole piece that could go back to the system: where the system has no room
//! for the reserve again, it is set aside in the heap (see `Aside`).
//!
//! Nothing here decides a result but the one of the function given up, which says so.

mod heap;
mod pool;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicPtr, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// The reserve: enough for the functions in progress to reach their next look at
/// [`pressed`], and for one of them to unwind.  (A whole number of the heap's pieces: see
/// [`Aside`].)
const RESERVE: usize = 64 << 20;

/// How long a failed allocation waits for a function to give its memory up.
const WAIT_MS: u64 = 10_000;

/// A function with at least this many term nodes answers a request at once; a smaller one
/// only once the request is this old (giving a small one up frees little).
const BIG: usize = 200_000;
const SMALL_AFTER_MS: u64 = 1_000;

/// The detail of a function given up for memory.  (It names the time limit on purpose:
/// like a result the clock decided, this one is a fact about the run, not about the
/// function, and everything that sets such results apart looks for those words: the cache
/// does not keep it, and a check that ends so replaces no result.)
pub const STOPPED: &str = "out of memory: the process could not get more memory, and gave this function's verification \
     up to go on with the others (a limit of this run, like the time limit: another run, with more memory or \
     fewer threads, may end otherwise)";

/// The payload of the panic that gives a function up (see [`pressed`]).
pub(crate) struct Exhausted;

/// The memory mappings the process had when functions were last asked to give their memory
/// up, if that was for an allocation that failed with as many as the kernel gives a process
/// (0: it was not, see `note_mappings` and `press`); the same for the first allocation that
/// failed so in this process; and that many.
static REFUSED: AtomicUsize = AtomicUsize::new(0);
static EXHAUSTED: AtomicUsize = AtomicUsize::new(0);
static MOST_MAPPINGS: AtomicUsize = AtomicUsize::new(0);
/// For tests ([`pretend_mapping_limit`]): what is taken as the most mappings the kernel
/// gives a process (0: what it gives).
static TEST_MAPPINGS: AtomicUsize = AtomicUsize::new(0);

/// What follows the numbers where the mappings ran out.
const RAISE: &str = "), not memory: raise that limit with `sysctl -w vm.max_map_count=1048576`";

/// An allocation failed: whether the process has as many memory mappings as the kernel
/// gives one, which is then why (looked at before anything is freed for the allocation):
/// how many it has, or 0 if not so many.
///
/// As many: within a thousandth of the limit.  Linux refuses a new mapping above the limit
/// and the growth or the split of one a little below it, the count read has one line that
/// is no mapping of the process on some machines, and other threads map and unmap
/// meanwhile; a process that close to the limit is refused mappings in any case.
#[cold]
fn note_mappings() -> usize {
    let at_the_limit = os::mappings().and_then(|(count, most)| {
        let most = match TEST_MAPPINGS.load(Relaxed) {
            0 => most,
            pretended => pretended,
        };
        full(count, most).then_some((count, most))
    });
    let Some((count, most)) = at_the_limit else {
        return 0;
    };
    MOST_MAPPINGS.store(most, Relaxed);
    let _ = EXHAUSTED.compare_exchange(0, count, Relaxed, Relaxed);
    count
}

/// Whether `count` mappings are as many as a process that may have `most` gets (see
/// `note_mappings`).
fn full(count: usize, most: usize) -> bool {
    count.saturating_add(most / 1024 + 4) >= most
}

/// Whether an allocation failed in this process because the process had as many memory
/// mappings as the kernel gives one (Linux: `vm.max_map_count`), whatever memory was free:
/// the mappings it had then, and the most it may have.  The remedy is to raise that limit
/// (`sysctl -w vm.max_map_count=1048576`), not to give the run more memory.
pub fn mappings_exhausted() -> Option<(usize, usize)> {
    match EXHAUSTED.load(Relaxed) {
        0 => None,
        count => Some((count, MOST_MAPPINGS.load(Relaxed))),
    }
}

/// The memory mappings the process has now, and the most the kernel gives it (Linux: the
/// lines of `/proc/self/maps`, and `vm.max_map_count`); None where that is not known.
/// Read without allocating, as it is when an allocation has failed (the tests check that).
#[doc(hidden)]
pub fn mappings_now() -> Option<(usize, usize)> {
    os::mappings()
}

/// What is said where the mappings ran out: how many of how many, and what to do.
pub fn mappings_exhausted_note(count: usize, most: usize) -> String {
    format!("memory mappings exhausted ({count} of vm.max_map_count {most}{RAISE}")
}

/// For the tests of the executable (`CVERIF_TEST_MAP_LIMIT`): take `most` as the most
/// memory mappings the kernel gives a process, whatever that is (0: what it is).
#[doc(hidden)]
pub fn pretend_mapping_limit(most: usize) {
    TEST_MAPPINGS.store(most, Relaxed);
}

/// The detail of a function given up for memory on this thread: [`STOPPED`], and, where
/// the allocation that failed did so for the memory mappings of the process, that (see
/// [`mappings_exhausted`]; not where the watch of a limit asked for the function, which is
/// no failed allocation).  It starts with the words of [`STOPPED`], and has all of them.
pub(crate) fn stopped_detail() -> String {
    let asked = JOB.with(|j| j.get()) & JOB_ASKED != 0;
    match REFUSED.load(Relaxed) {
        count if count != 0 && !asked => {
            let note = mappings_exhausted_note(count, MOST_MAPPINGS.load(Relaxed));
            format!("{STOPPED}; {note}")
        }
        _ => STOPPED.to_string(),
    }
}

static RESERVED: AtomicPtr<u8> = AtomicPtr::new(std::ptr::null_mut());
/// 0 until the first allocation through [`Reserve`], which sets the reserve aside; then
/// [`READY`].  Above that, for the tests of the executable: `2 + n`, where the next
/// allocation of at least `n` bytes by a thread that verifies a function fails once (see
/// [`fail_one_allocation_of`]).
static MODE: AtomicUsize = AtomicUsize::new(0);
const READY: usize = 1;
/// A function's verification is to be given up.
static PRESSED: AtomicBool = AtomicBool::new(false);
/// When it was first asked for (milliseconds since the first event; 0: not asked).
static PRESSED_AT: AtomicU64 = AtomicU64::new(0);
/// Functions given up.
static GIVEN_UP: AtomicUsize = AtomicUsize::new(0);
/// The emergency line was written.
static SAID: Mutex<bool> = Mutex::new(false);
/// Threads that verify a function and wait in a failed allocation (see `Reserve::failed`).
static WAITERS: AtomicUsize = AtomicUsize::new(0);

/// A thread waiting in a failed allocation.
struct Waiting(bool);

impl Waiting {
    fn new(verifying: bool) -> Waiting {
        if verifying {
            WAITERS.fetch_add(1, Relaxed);
        }
        Waiting(verifying)
    }

    /// Whether some function is in progress on a thread that is not waiting: one that can
    /// still be given up.
    fn for_some(&self) -> bool {
        let in_progress = (SLOTS.iter())
            .filter(|s| s.try_lock().map_or(true, |s| s.len != 0))
            .count();
        in_progress > WAITERS.load(Relaxed)
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if self.0 {
            WAITERS.fetch_sub(1, Relaxed);
        }
    }
}

thread_local! {
    /// The slot of the function this thread verifies (see [`enter`]), plus one; 0: none.
    static SLOT: Cell<usize> = const { Cell::new(0) };
    /// What this thread allocated less what it freed, as far as it has added it to [`LIVE`],
    /// and the most that was since the thread last set it (see [`admit_reading`]).
    static HELD_HERE: Cell<isize> = const { Cell::new(0) };
    static HIGH_HERE: Cell<isize> = const { Cell::new(0) };
    /// The state of this thread's job (see [`job`]): `IN_JOB` and what follows; 0: none.
    static JOB: Cell<u8> = const { Cell::new(0) };
    /// What this thread allocated less what it freed (bytes) since it last added that to
    /// [`LIVE`].
    static UNCOUNTED: Cell<isize> = const { Cell::new(0) };
}

/// The bytes allocated through [`Reserve`] and not freed, as far as the threads have said
/// (each keeps up to [`BATCH`] to itself, so that an allocation does not write to memory
/// every thread shares), and the most this was.
static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);
const BATCH: isize = 256 << 10;
/// The states of a thread's job (see [`job`]), as bits of `JOB`: the thread is in one; its
/// function was given up, and is not tried further; that was asked by the watch of a limit;
/// the function has its second turn (see [`second_turn`]).
const IN_JOB: u8 = 1;
const JOB_STOPPED: u8 = 2;
const JOB_ASKED: u8 = 4;
const JOB_TURN: u8 = 8;

/// This thread allocated (or, negative, freed) `bytes`.
#[inline]
fn count(bytes: isize) {
    // (A thread that is ending has no counter any more: it adds what it does directly.)
    let rest = UNCOUNTED.try_with(|u| {
        let n = u.get() + bytes;
        if n.abs() < BATCH {
            u.set(n);
            0
        } else {
            u.set(0);
            n
        }
    });
    match rest {
        Ok(0) => {}
        Ok(n) => add(n),
        Err(_) => add(bytes),
    }
}

#[cold]
fn add(bytes: isize) {
    let live = LIVE.fetch_add(bytes, Relaxed) + bytes;
    if bytes > 0 {
        PEAK.fetch_max(live, Relaxed);
    }
    let _ = HELD_HERE.try_with(|h| {
        h.set(h.get() + bytes);
        let _ = HIGH_HERE.try_with(|high| high.set(high.get().max(h.get())));
    });
    // (What the function this thread verifies holds: see `HELD`.)
    let slot = SLOT.try_with(|s| s.get()).unwrap_or(0);
    if slot != 0 {
        HELD[slot - 1].fetch_add(bytes, Relaxed);
    }
}

/// Add what this thread has not said yet to the count (a thread does when a function's
/// verification ends on it, so that what it holds back does not add up over a run).
fn settle() {
    let n = UNCOUNTED.try_with(|u| u.replace(0)).unwrap_or(0);
    if n != 0 {
        add(n);
    }
}

/// The bytes the process holds in allocations made through [`Reserve`] (0 with another
/// allocator), within a few hundred kilobytes for each thread.  What the allocator below it
/// keeps of freed memory, and what it adds to each allocation, are not in it.
pub fn live_bytes() -> usize {
    LIVE.load(Relaxed).max(0) as usize
}

/// The most [`live_bytes`] was in this process.
pub fn peak_bytes() -> usize {
    PEAK.load(Relaxed).max(0) as usize
}

fn layout() -> Layout {
    Layout::from_size_align(RESERVE, 4096).expect("a valid layout")
}

fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// The reserve where the heap serves the blocks ([`OWN_HEAP`]) and the system has no
/// address space for one: memory of the heap, in pieces that no block is served from while
/// they are set aside.
///
/// The heap takes address space in chunks, and gives a chunk back only when no block is
/// left in it.  After an allocation failed for want of address space, the reserve was
/// given up and a function with it, what the function freed is free in the heap, but the
/// system seldom has the room of a reserve again: it would be asked for after every
/// function given up, in vain, and each time another function would be given up for it
/// (see [`given_up`]), to the end of the run.  Set aside in the heap, the reserve is there
/// as soon as the function's blocks are freed; given back to the heap, it serves the
/// blocks that had no memory (those of up to 8 MiB: a larger one is the system's).
///
/// Each piece is in its slot or with the one call that took it out or has not put it in
/// yet, so calls on several threads give no piece back twice; they can leave a part of the
/// reserve set aside, which the next call completes or gives back.
struct Aside([AtomicPtr<u8>; RESERVE / heap::PIECE]);

impl Aside {
    const fn new() -> Aside {
        Aside([const { AtomicPtr::new(std::ptr::null_mut()) }; RESERVE / heap::PIECE])
    }

    /// Set aside the pieces that are not.  Whether all are then: if one cannot be, none
    /// stays (as the system gives its reserve whole or not at all: a part of one would
    /// keep from the blocks the memory an allocation may be waiting for).
    fn fill(&self, heap: &heap::Heap) -> bool {
        for slot in &self.0 {
            if !slot.load(Relaxed).is_null() {
                continue;
            }
            let p = heap.set_aside();
            if p.is_null() {
                self.empty(heap);
                return false;
            }
            if slot
                .compare_exchange(std::ptr::null_mut(), p, Relaxed, Relaxed)
                .is_err()
            {
                // SAFETY: `p` was set aside just above, and nothing else has it.
                unsafe { heap.take_back(p) };
            }
        }
        true
    }

    /// Whether every piece is set aside.
    fn whole(&self) -> bool {
        self.0.iter().all(|slot| !slot.load(Relaxed).is_null())
    }

    /// Give the pieces set aside back to the heap.  Whether there was one.
    fn empty(&self, heap: &heap::Heap) -> bool {
        let mut any = false;
        for slot in &self.0 {
            let p = slot.swap(std::ptr::null_mut(), Relaxed);
            if !p.is_null() {
                // SAFETY: `p` came from `set_aside` of this heap in `fill`, and the swap
                // gave it to this call alone.
                unsafe { heap.take_back(p) };
                any = true;
            }
        }
        any
    }
}

const _: () = assert!(RESERVE.is_multiple_of(heap::PIECE));

static ASIDE: Aside = Aside::new();

/// Set the reserve aside, if it is not.  Whether it is there.
fn reserve() -> bool {
    if !RESERVED.load(Relaxed).is_null() || (OWN_HEAP && ASIDE.whole()) {
        return true;
    }
    // SAFETY: the layout has a nonzero size.
    let p = unsafe { System.alloc(layout()) };
    if p.is_null() {
        // (No address space for it: from the memory of the heap, where there is one.)
        return OWN_HEAP && ASIDE.fill(&HEAP);
    }
    if RESERVED
        .compare_exchange(std::ptr::null_mut(), p, Relaxed, Relaxed)
        .is_err()
    {
        // SAFETY: `p` was allocated just above with this layout, and nothing else has it.
        unsafe { System.dealloc(p, layout()) };
    } else if OWN_HEAP {
        // (What part of it was set aside in the heap before is not needed any more.)
        ASIDE.empty(&HEAP);
    }
    true
}

/// Give the reserve back to the system, and to the heap what was set aside in it.
/// Whether there was one.
fn release() -> bool {
    let aside = OWN_HEAP && ASIDE.empty(&HEAP);
    let p = RESERVED.swap(std::ptr::null_mut(), Relaxed);
    if p.is_null() {
        return aside;
    }
    // SAFETY: `p` came from `System.alloc(layout())` in `reserve`, and the swap gave it to
    // this call alone.
    unsafe { System.dealloc(p, layout()) };
    true
}

fn press() {
    let _ = PRESSED_AT.compare_exchange(0, now_ms(), Relaxed, Relaxed);
    // (Any function may answer, not the one the watch of a limit last chose.)
    TARGET.store(0, Relaxed);
    // (What an allocation that failed before found is not why this is asked: `failed` says
    // what its own found.)
    REFUSED.store(0, Relaxed);
    PRESSED.store(true, Relaxed);
}

/// The global allocator of the `cverif` executable: the system's (on the `musl` targets
/// one of its own, that takes memory from the system in large pieces), with what the module
/// describes when an allocation fails.
///
/// ```ignore
/// #[global_allocator]
/// static ALLOCATOR: cverif::mem::Reserve = cverif::mem::Reserve;
/// ```
pub struct Reserve;

impl Reserve {
    /// What an allocation of `size` bytes does where [`MODE`] is not [`READY`]: whether it
    /// is to fail (a test).
    #[cold]
    fn unusual(&self, mode: usize, size: usize) -> bool {
        if mode == 0 {
            reserve();
            let _ = MODE.compare_exchange(0, READY, Relaxed, Relaxed);
            return false;
        }
        size >= mode - 2
            && SLOT.try_with(|s| s.get()).unwrap_or(0) != 0
            && MODE.compare_exchange(mode, READY, Relaxed, Relaxed).is_ok()
    }

    /// An allocation of `size` bytes failed; `again` tries it again.
    #[cold]
    fn failed(&self, size: usize, again: &dyn Fn() -> *mut u8) -> *mut u8 {
        let refused = note_mappings();
        release();
        if OWN_HEAP {
            // (What the heap keeps free can serve another size, or the system.)
            HEAP.trim();
        }
        press();
        REFUSED.store(refused, Relaxed);
        let p = again();
        if !p.is_null() {
            return p;
        }
        // Wait for a function to give its memory up: while one is in progress on a thread
        // that is not itself waiting here (a thread cannot unwind out of its allocation).
        let own = SLOT.try_with(|s| s.get()).unwrap_or(0);
        let waiting = Waiting::new(own != 0);
        let start = std::time::Instant::now();
        let mut asked = 0;
        while waiting.for_some() && (start.elapsed().as_millis() as u64) < WAIT_MS {
            std::thread::sleep(std::time::Duration::from_millis(5));
            let p = again();
            if !p.is_null() {
                return p;
            }
            // (Each function given up answers one request: ask again while it lasts.)
            let waited = start.elapsed().as_millis() as u64;
            if waited / 250 > asked {
                asked = waited / 250;
                release();
                press();
                REFUSED.store(refused, Relaxed);
            }
        }
        drop(waiting);
        // (One thread writes the line, and the others wait for it: the process ends when
        // the first of them returns.)
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if !*said {
            say(size, refused);
            *said = true;
        }
        std::ptr::null_mut()
    }
}

/// Whether [`Reserve`] serves blocks from a heap of its own (see the module `heap`: every
/// block of up to 8 MiB) in place of the system's allocator.
///
/// On the `musl` targets, whose C library gives each group of a few small blocks, and each
/// block of 128 KiB or more, a memory mapping of its own, and has one lock for all blocks.
/// Measured with `-j 4` on the first 150 s of a run over an image (2 GB): 3143 mappings and
/// 656 functions proved with it, 78 mappings and 759 proved with the heap; and on four
/// functions that build many terms: 2611 mappings and 37 s, against 41 mappings and 3 s.
/// Not with the GNU C library, whose allocator keeps small blocks in a few large arenas,
/// raises the size from which a block is mapped on its own as such blocks are freed, and
/// has a cache for each thread: there the same runs hold 119 and 88 mappings and take the
/// time they take with the heap.  (The heap's locks are `std`'s, which on Linux allocate
/// nothing: a target where they do must not be added here.)
const OWN_HEAP: bool = cfg!(all(target_os = "linux", target_env = "musl"));

static HEAP: heap::Heap = heap::Heap::new();

/// The four functions of an allocator, from the heap or from the system (see [`OWN_HEAP`]).
///
/// # Safety
///
/// Those of the functions of [`GlobalAlloc`] they are named after; a block is freed or
/// resized by these functions only if it came from them.
#[inline]
unsafe fn alloc(l: Layout) -> *mut u8 {
    // SAFETY: the caller's contract.
    unsafe { if OWN_HEAP { HEAP.alloc(l) } else { System.alloc(l) } }
}

#[inline]
unsafe fn alloc_zeroed(l: Layout) -> *mut u8 {
    // SAFETY: the caller's contract.
    unsafe {
        if OWN_HEAP {
            HEAP.alloc_zeroed(l)
        } else {
            System.alloc_zeroed(l)
        }
    }
}

#[inline]
unsafe fn dealloc(p: *mut u8, l: Layout) {
    // SAFETY: the caller's contract.
    unsafe {
        if OWN_HEAP {
            HEAP.dealloc(p, l)
        } else {
            System.dealloc(p, l)
        }
    }
}

#[inline]
unsafe fn realloc(p: *mut u8, l: Layout, n: usize) -> *mut u8 {
    // SAFETY: the caller's contract.
    unsafe {
        if OWN_HEAP {
            HEAP.realloc(p, l, n)
        } else {
            System.realloc(p, l, n)
        }
    }
}

// SAFETY: every request is passed as it is to the system's allocator, or to the heap (which
// has the contract of one: see `heap`), always the same of the two in a process, and what it
// returns is returned as it is; a failed request is only made again, with the same arguments.
unsafe impl GlobalAlloc for Reserve {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let mode = MODE.load(Relaxed);
        let fail = mode != READY && self.unusual(mode, l.size());
        // SAFETY: the caller's contract is that of `alloc`.
        let p = if fail {
            std::ptr::null_mut()
        } else {
            unsafe { alloc(l) }
        };
        if !p.is_null() {
            count(l.size() as isize);
            return p;
        }
        // SAFETY: as above.
        counted(l.size(), self.failed(l.size(), &|| unsafe { alloc(l) }))
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        // SAFETY: the caller's contract is that of `alloc_zeroed`.
        let p = unsafe { alloc_zeroed(l) };
        if !p.is_null() {
            count(l.size() as isize);
            return p;
        }
        // SAFETY: as above.
        counted(l.size(), self.failed(l.size(), &|| unsafe { alloc_zeroed(l) }))
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count(-(l.size() as isize));
        // SAFETY: the caller's contract is that of `dealloc`.
        unsafe { dealloc(p, l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        // SAFETY: the caller's contract is that of `realloc`; a failed `realloc` leaves the
        // block as it was, so it may be asked again.
        let mut q = unsafe { realloc(p, l, n) };
        if q.is_null() {
            // SAFETY: as above.
            q = self.failed(n, &|| unsafe { realloc(p, l, n) });
        }
        if !q.is_null() {
            count(n as isize - l.size() as isize);
        }
        q
    }
}

/// An allocation of `size` bytes that first failed returned `p`.
fn counted(size: usize, p: *mut u8) -> *mut u8 {
    if !p.is_null() {
        count(size as isize);
    }
    p
}

/// Whether a function's verification is asked to give its memory up: looked at as each
/// term is built (one load).
#[inline]
pub(crate) fn pressed() -> bool {
    PRESSED.load(Relaxed)
}

/// A function that has built `weight` term nodes saw [`pressed`]: give it up (a panic whose
/// payload is [`Exhausted`], which `verify::caught_limit` turns into its result) if this
/// thread verifies one (see [`enter`]) and it is the one to answer.
#[cold]
pub(crate) fn answer(weight: usize) {
    let own = SLOT.with(|s| s.get());
    if own == 0 {
        return;
    }
    if TEST_TERMS.load(Relaxed) != 0 {
        return answer_test();
    }
    // (The watch of a limit names the function: that one answers, at once.)
    let target = TARGET.load(Relaxed);
    if target != 0 {
        if target == own && TARGET.compare_exchange(target, 0, Relaxed, Relaxed).is_ok() {
            PRESSED.store(false, Relaxed);
            JOB.with(|j| j.set(j.get() | JOB_ASKED));
            std::panic::panic_any(Exhausted);
        }
        return;
    }
    let since = PRESSED_AT.load(Relaxed);
    if weight < BIG && now_ms().saturating_sub(since) < SMALL_AFTER_MS {
        return;
    }
    if PRESSED.swap(false, Relaxed) {
        std::panic::panic_any(Exhausted);
    }
}

/// A function was given up and what it held is freed: set the reserve aside again.  While
/// that cannot be done, another one is asked for.
pub(crate) fn given_up() {
    GIVEN_UP.fetch_add(1, Relaxed);
    JOB.with(|j| {
        if j.get() & IN_JOB != 0 {
            j.set(j.get() | JOB_STOPPED);
        }
    });
    if MODE.load(Relaxed) == 0 {
        // (Another allocator: there is no reserve.)
        return;
    }
    if reserve() {
        PRESSED_AT.store(0, Relaxed);
    } else {
        PRESSED.store(true, Relaxed);
    }
}

/// A worker starts a job (the verification of one function, in every way it is tried):
/// until the value returned is dropped, once the function was given up for memory it is
/// not tried further (see [`stopped`]).
pub(crate) fn job() -> Job {
    // (A job within one on the same thread is part of it.)
    Job(JOB.with(|j| j.get() == 0 && j.replace(IN_JOB) == 0))
}

/// See [`job`].
pub(crate) struct Job(bool);

impl Job {
    /// Whether this is the thread's job itself, not a part of one (see [`job`]).
    pub(crate) fn outermost(&self) -> bool {
        self.0
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if self.0 && JOB.with(|j| j.replace(0)) & JOB_TURN != 0 {
            PROTECTED.store(0, Relaxed);
            TURN.store(false, Relaxed);
        }
    }
}

/// Whether the function of this thread's job was given up for memory: another attempt at
/// it would take the memory again that the others were left, and it is not made.
pub(crate) fn stopped() -> bool {
    JOB.with(|j| j.get()) & JOB_STOPPED != 0
}

/// One function at a time has a second turn.
static TURN: AtomicBool = AtomicBool::new(false);
/// The slot, plus one, of the function that has it (0: none).
static PROTECTED: AtomicUsize = AtomicUsize::new(0);

/// The function of this thread's job was given up: whether it is verified once more.
///
/// It is where the watch of a limit ([`set_limit`]) asked for it: the function held the
/// most memory of those in progress, which says that they did not fit together, not that
/// this one does not fit.  So it gets a second turn, when the functions given up before it
/// have had theirs (this waits for that), and for the rest of its job the watch asks the
/// other functions in progress first: it is given up again only when it is the last one
/// that can be, which says that the limit is too small for it.  (Not after a failed
/// allocation: then nothing is known of what a second turn would find.)
pub(crate) fn second_turn() -> bool {
    let state = JOB.with(|j| j.get());
    if state & IN_JOB == 0 || state & JOB_ASKED == 0 || state & JOB_TURN != 0 || LIMIT.load(Relaxed) == 0 {
        return false;
    }
    while TURN.compare_exchange(false, true, Relaxed, Relaxed).is_err() {
        // (Not past the deadline of the run: the function then stays given up.)
        if crate::timing::wall_reached() {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    JOB.with(|j| j.set(IN_JOB | JOB_TURN));
    true
}

/// How many functions were given up for memory in this process so far.
pub fn functions_given_up() -> usize {
    GIVEN_UP.load(Relaxed)
}

/// Ask for a function's verification to be given up, as a failed allocation does (for a
/// program that watches its own memory, and for tests).
pub fn ask() {
    press();
}

/// For the tests of the executable (`CVERIF_TEST_ALLOC_FAIL`): the next allocation of at
/// least `bytes` bytes made through [`Reserve`] by a thread that verifies a function fails,
/// once, as if the system had no memory for it.
#[doc(hidden)]
pub fn fail_one_allocation_of(bytes: usize) {
    MODE.store(bytes.saturating_add(2), Relaxed);
}

/// For tests ([`give_up_at_term`]): the terms still to build, by threads that verify a
/// function, before one is given up (0: no such test); after that one, every how many
/// (0: no more); and whether it is given up as the watch of a limit asks (`JOB_ASKED`).
static TEST_TERMS: AtomicUsize = AtomicUsize::new(0);
static TEST_EVERY: AtomicUsize = AtomicUsize::new(0);
static TEST_ASKED: AtomicBool = AtomicBool::new(false);
/// How long the turn in which a function is given up there lasts first (milliseconds), see
/// [`give_up_after`].
static TEST_TURN_MS: AtomicU64 = AtomicU64::new(0);

/// [`answer`] under [`give_up_at_term`].
#[cold]
fn answer_test() {
    let left = TEST_TERMS.fetch_sub(1, Relaxed);
    if left != 1 {
        if left == 0 {
            // (Another thread took the last one.)
            TEST_TERMS.store(0, Relaxed);
        }
        return;
    }
    let every = TEST_EVERY.load(Relaxed);
    TEST_TERMS.store(every, Relaxed);
    if every == 0 {
        PRESSED.store(false, Relaxed);
    }
    if TEST_ASKED.load(Relaxed) {
        JOB.with(|j| j.set(j.get() | JOB_ASKED));
    }
    // (The function had worked for that long: `give_up_after`.)
    std::thread::sleep(std::time::Duration::from_millis(TEST_TURN_MS.load(Relaxed)));
    std::panic::panic_any(Exhausted);
}

/// For tests (`CVERIF_TEST_GIVE_UP` of the executable): the function whose verification
/// builds the `term`-th new term from now, counting those of every thread that verifies a
/// function, is given up there, as it is when memory runs out; then, with `every` not 0,
/// the one that builds every `every`-th term after it.  With `asked`, as the watch of a
/// limit asks: under a limit ([`set_limit`]) the function has its second turn.  `term` 0
/// ends it.  (A term is where a function can be given up at all: see [`pressed`].)
#[doc(hidden)]
pub fn give_up_at_term(term: usize, every: usize, asked: bool) {
    TEST_EVERY.store(every, Relaxed);
    TEST_ASKED.store(asked, Relaxed);
    TEST_TERMS.store(term, Relaxed);
    PRESSED.store(term != 0, Relaxed);
}

/// For tests (the fourth field of `CVERIF_TEST_GIVE_UP`): a function that
/// [`give_up_at_term`] gives up first goes on for `ms` milliseconds, as one that memory
/// gives up after it has worked for that long.  The time is the function's own work, not a
/// wait: a second turn has it back (`verify::guarded`).
#[doc(hidden)]
pub fn give_up_after(ms: u64) {
    TEST_TURN_MS.store(ms, Relaxed);
}

/// For tests: the terms left before [`give_up_at_term`] gives a function up (0: none is
/// to be given up).
#[doc(hidden)]
pub fn test_terms_left() -> usize {
    TEST_TERMS.load(Relaxed)
}

/// For tests ([`hold_admission_of`]): the function whose verification waits before it
/// starts, and for how long (milliseconds; 0: no such test).
static TEST_HOLD: Mutex<Option<String>> = Mutex::new(None);
static TEST_HOLD_MS: AtomicU64 = AtomicU64::new(0);
/// How many more times it waits (`u64::MAX`: every time), see [`hold_attempts`].
static TEST_HOLD_LEFT: AtomicU64 = AtomicU64::new(u64::MAX);

/// For tests (`CVERIF_TEST_ADMIT_WAIT` of the executable): each time the verification of
/// the function `name` is about to start, in every way it is tried (see [`enter`]), it
/// first waits `ms` milliseconds, as it waits under a limit while memory is short
/// ([`admit`]), whatever the memory is.  `ms` 0 ends it.
#[doc(hidden)]
pub fn hold_admission_of(name: &str, ms: u64) {
    *TEST_HOLD.lock().unwrap_or_else(|e| e.into_inner()) = (ms != 0).then(|| name.to_string());
    TEST_HOLD_MS.store(ms, Relaxed);
}

/// For tests (`CVERIF_TEST_ADMIT_WAITS` of the executable): the function of
/// [`hold_admission_of`] waits only the next `attempts` times that its verification is
/// about to start, and starts at once after that: what the run does with a function once it
/// has waited (it is tried again later, in another way) is then seen with the function
/// verified.
#[doc(hidden)]
pub fn hold_attempts(attempts: u64) {
    TEST_HOLD_LEFT.store(attempts, Relaxed);
}

/// [`enter`] under [`hold_admission_of`].
#[cold]
fn hold(name: &str) {
    let held = {
        let of = TEST_HOLD.lock().unwrap_or_else(|e| e.into_inner());
        // (Counted down under `hold_attempts`, with the name held: no wait once none is left.)
        let left = TEST_HOLD_LEFT.load(Relaxed);
        let held = of.as_deref() == Some(name) && left != 0;
        if held && left != u64::MAX {
            TEST_HOLD_LEFT.store(left - 1, Relaxed);
        }
        held
    };
    if held {
        let end = std::time::Instant::now() + std::time::Duration::from_millis(TEST_HOLD_MS.load(Relaxed));
        // (As `admit` waits: not past the deadline of the run.)
        while std::time::Instant::now() < end && !crate::timing::wall_reached() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

// ----- a limit on the memory of the run -----

/// The limit on the memory of the process (bytes; 0: none), see [`set_limit`].
static LIMIT: AtomicUsize = AtomicUsize::new(0);
/// A target for scheduling only. A proof already started may grow past it.
static PARALLEL_BUDGET: AtomicUsize = AtomicUsize::new(0);
/// The memory in use (see `used`) is above the mark at which nothing new starts.
static OVER: AtomicBool = AtomicBool::new(false);
/// Functions being verified, and other work that takes memory (see [`admit`]).
static IN_PROGRESS: AtomicUsize = AtomicUsize::new(0);
/// When work that had to wait for memory was last let start ([`now_ms`]).
static ADMITTED_AT: AtomicU64 = AtomicU64::new(0);
/// The memory in use as the limit's watch last saw it.
static USED: AtomicUsize = AtomicUsize::new(0);
/// Source files being read (see [`admit_reading`]), and the most memory the reading of one
/// took so far (0: none was read to its end yet).
static READING: AtomicUsize = AtomicUsize::new(0);
static UNIT_BYTES: AtomicUsize = AtomicUsize::new(0);
/// The most the memory in use was, as the limit's watch saw it.
static PEAK_USED: AtomicUsize = AtomicUsize::new(0);
/// How often the watch asked for a function to be given up.
static ASKED: AtomicUsize = AtomicUsize::new(0);

/// How often the watch looks.
const WATCH_MS: u64 = 10;
/// The watch asks for a function to be given up this far apart at least: what one frees
/// as it unwinds shows before the next is asked.
const ASK_MS: u64 = 100;
/// Work that waited for memory starts this far apart: what each needs shows as it runs.
const APART_MS: u64 = 100;

/// The marks of a limit: above `.0` nothing new starts while something is in progress, and
/// above `.1` a function's verification is given up.  The margin below the limit is for
/// what is allocated between two looks of the watch and until a function asked has unwound.
fn marks(limit: usize) -> (usize, usize) {
    let margin = (limit / 8).max(32 << 20).min(limit / 3);
    (limit - 2 * margin, limit - margin)
}

/// Keep the memory of this process under `bytes`, as far as the run can (0: no limit).
///
/// What is kept under the limit is the memory the process uses: the bytes in allocations
/// made through [`Reserve`] ([`live_bytes`]) and, on Linux, its resident anonymous memory
/// (`RssAnon` in `/proc/self/status`), which also has what the allocator below keeps and the
/// stacks.  A thread started here (once) looks at both every few milliseconds, and
///
/// * above three quarters of the limit (see `marks`), no function's verification starts
///   while another is in progress ([`admit`]): the run goes on with less at once, down to
///   one.  The source files are read fewer at once so as to stay below that mark
///   ([`admit_reading`]);
/// * above seven eighths, a function's verification is given up, as when an allocation
///   fails (the module's description): the one that holds the most memory, if that is at
///   least an eighth of the margin (4 MB or more), then the next if that was not enough.  A function given up so is verified once more by the worker
///   that has it, after those given up before it, and is then the last one asked (see
///   `second_turn`): it ends `out of memory` only if the limit is too small for it with
///   nothing else in progress that could be given up;
/// * with glibc (`malloc_trim`) and with the heap of the `musl` targets, memory the
///   allocator holds free is given back to the system when resident memory is above the
///   first mark and well above what is allocated.
///
/// Nothing is promised: the memory in use between two looks, what a single function or the
/// reading of a single source file needs before it can be stopped (the reading of the
/// sources cannot be given up at all), and with another allocator than [`Reserve`] the
/// whole of it, are not held back.  Whether the limit holds on a given run is for the
/// documentation of the command (`docs/limits.md`) to qualify and for the run to show.
pub fn set_limit(bytes: usize) {
    LIMIT.store(bytes, Relaxed);
    if bytes == 0 {
        OVER.store(false, Relaxed);
        return;
    }
    start_watch();
}

/// Set a soft memory budget for parallel verification (0 disables it).
/// Unlike [`set_limit`], this never asks a worker to abandon a proof. Keep
/// enough headroom for the active workers to grow before the next job
/// finishes, even on hosts with very large or unlimited memory.
pub fn set_parallel_budget(bytes: usize) {
    PARALLEL_BUDGET.store(bytes, Relaxed);
    if bytes != 0 {
        start_watch();
    }
}

// A large proof can add several hundred MiB while its peers are still
// running. This is an allowance for growth, not a per-function limit.
const PROOF_GROWTH: usize = 384 << 20;

fn capacity(budget: usize, used: usize) -> usize {
    if budget == 0 {
        usize::MAX
    } else {
        (budget.saturating_sub(used) / PROOF_GROWTH).max(1)
    }
}

/// Called under the worker pool lock before a job starts its clock.
pub(crate) fn parallel_capacity() -> usize {
    capacity(PARALLEL_BUDGET.load(Relaxed), USED.load(Relaxed).max(live_bytes()))
}

fn start_watch() {
    static WATCH: std::sync::Once = std::sync::Once::new();
    WATCH.call_once(|| {
        let watch = std::thread::Builder::new()
            .name("cverif-memory".into())
            .stack_size(256 << 10);
        // (Without the thread the limit is not watched: a run as without one.)
        let _ = watch.spawn(watch_limit);
    });
}

/// The limit set with [`set_limit`] (0: none).
pub fn limit() -> usize {
    LIMIT.load(Relaxed)
}

/// The memory of the process that a limit is compared with (see [`set_limit`]): the bytes
/// in allocations or, on Linux, its resident anonymous memory if that is more.
pub fn in_use() -> usize {
    live_bytes().max(os::resident())
}

/// Give the memory the allocator holds free back to the system, where that can be asked
/// (the GNU C library's `malloc_trim`, and the heap of [`Reserve`] on the `musl` targets;
/// nothing elsewhere).
pub fn release_free() {
    trim();
}

/// See [`release_free`].  Whether it could be asked.
fn trim() -> bool {
    if OWN_HEAP {
        HEAP.trim();
        return true;
    }
    os::trim()
}

/// The marks of the limit set (see [`set_limit`]): the memory in use above which nothing
/// new starts, and above which a function is given up.  None without a limit.
pub fn limit_marks() -> Option<(usize, usize)> {
    match LIMIT.load(Relaxed) {
        0 => None,
        limit => Some(marks(limit)),
    }
}

/// The most memory the watch of the limit saw in use (0 without a limit).
pub fn peak_used() -> usize {
    PEAK_USED.load(Relaxed)
}

/// How often the watch of the limit asked for a function's verification to be given up.
pub fn times_asked() -> usize {
    ASKED.load(Relaxed)
}

fn watch_limit() {
    let (mut trimmed, mut asked) = (0u64, 0u64);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(WATCH_MS));
        let limit = LIMIT.load(Relaxed);
        let budget = PARALLEL_BUDGET.load(Relaxed);
        if limit == 0 && budget == 0 {
            continue;
        }
        let (gate, high) = if limit == 0 {
            (usize::MAX, usize::MAX)
        } else {
            marks(limit)
        };
        let live = live_bytes();
        let mut used = in_use();
        // (Free memory the allocator holds is no reason to hold work back, or to give a
        // function up: it goes back to the system first.)
        // (Not too often between the marks; above the second, before every request.)
        let now = now_ms();
        let apart = if used > high { ASK_MS / 2 } else { 500 };
        let pressure = used > gate && used.saturating_sub(live) > limit / 32;
        let idle_pages = budget != 0 && used > budget / 2 && used.saturating_sub(live) > budget / 8;
        if (pressure || idle_pages) && now.saturating_sub(trimmed) >= apart && trim() {
            trimmed = now_ms();
            used = in_use();
        }
        USED.store(used, Relaxed);
        if limit == 0 {
            continue;
        }
        PEAK_USED.fetch_max(used, Relaxed);
        OVER.store(used > gate, Relaxed);
        // (One at a time: the next once the one asked has answered, or is over.)
        let least = (limit - high) / 8;
        if used > high && now.saturating_sub(asked) >= ASK_MS && TARGET.load(Relaxed) == 0 && press_largest(least) {
            asked = now;
            ASKED.fetch_add(1, Relaxed);
        }
    }
}

/// Work that takes memory is about to start (the verification of a function): under a limit ([`set_limit`]) with the memory in use above its first
/// mark, wait until it is below, or until no other such work is in progress (one always
/// goes on, whatever the memory: a run ends).  The work is in progress until the value
/// returned is dropped.  It must not start other work that asks for this on other threads
/// and wait for it: that work could wait for this one.
pub(crate) fn admit() -> Admitted {
    if LIMIT.load(Relaxed) != 0 {
        let mut waited = false;
        loop {
            // (Nor past the deadline of the run, for the function this thread verifies:
            // what is let start then ends at its first look at the clock.)
            if IN_PROGRESS.load(Relaxed) == 0 || crate::timing::wall_reached() {
                break;
            }
            if !OVER.load(Relaxed) {
                if !waited {
                    break;
                }
                // (Those that waited start one after the other, not all at once.)
                let (last, now) = (ADMITTED_AT.load(Relaxed), now_ms());
                if now.saturating_sub(last) >= APART_MS
                    && ADMITTED_AT.compare_exchange(last, now, Relaxed, Relaxed).is_ok()
                {
                    break;
                }
            }
            waited = true;
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    IN_PROGRESS.fetch_add(1, Relaxed);
    Admitted
}

/// See [`admit`].
pub(crate) struct Admitted;

/// A source file is about to be read on this thread (until the value returned is dropped).
///
/// The reading of the sources cannot be given up, and every thread that reads holds one
/// file's tokens and declarations while it works, so under a limit ([`set_limit`]) what
/// can be done is to read fewer files at once.  How many is decided by what a file takes:
/// the first is read alone, and then one more starts only where the memory in use and the
/// most a file took so far, once for each file in progress and for the new one, stay below
/// the limit's first mark.  One is always in progress, whatever the memory.
pub(crate) fn admit_reading() -> Reading {
    let limit = LIMIT.load(Relaxed);
    if limit == 0 {
        return Reading(None);
    }
    let gate = marks(limit).0;
    loop {
        let n = READING.load(Relaxed);
        let unit = UNIT_BYTES.load(Relaxed);
        let fits =
            unit != 0 && !OVER.load(Relaxed) && USED.load(Relaxed).saturating_add((n + 1).saturating_mul(unit)) <= gate;
        if (n == 0 || fits) && READING.compare_exchange(n, n + 1, Relaxed, Relaxed).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    IN_PROGRESS.fetch_add(1, Relaxed);
    settle();
    let start = HELD_HERE.with(|h| h.get());
    HIGH_HERE.with(|h| h.set(start));
    Reading(Some(start))
}

/// See [`admit_reading`].
pub(crate) struct Reading(Option<isize>);

impl Drop for Reading {
    fn drop(&mut self) {
        let Some(start) = self.0 else { return };
        settle();
        let took = HIGH_HERE.with(|h| h.get()) - start;
        UNIT_BYTES.fetch_max(took.max(1) as usize, Relaxed);
        IN_PROGRESS.fetch_sub(1, Relaxed);
        READING.fetch_sub(1, Relaxed);
    }
}

impl Drop for Admitted {
    fn drop(&mut self) {
        IN_PROGRESS.fetch_sub(1, Relaxed);
    }
}

/// A size as the command line gives one: a number of bytes, or one with the suffix `K`,
/// `M`, `G` or `T` (powers of 1024; `KiB`, `kb`, `g` and the like are read the same).
pub fn parse_size(text: &str) -> Option<usize> {
    let t = text.trim();
    let digits = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
    let n: usize = t[..digits].parse().ok()?;
    let shift = match t[digits..].trim().to_ascii_lowercase().as_str() {
        "" | "b" => 0,
        "k" | "kb" | "kib" => 10,
        "m" | "mb" | "mib" => 20,
        "g" | "gb" | "gib" => 30,
        "t" | "tb" | "tib" => 40,
        _ => return None,
    };
    n.checked_mul(1usize.checked_shl(shift)?)
}

/// The limit the system sets on the memory of this process, and where it is from: the
/// smallest of the limits of its control group and of that group's ancestors (cgroup v2:
/// `memory.max`, `memory.high`) and of its limits on address space and data
/// (`RLIMIT_AS`, `RLIMIT_DATA`).  Linux only; None elsewhere and where there is none.
pub fn system_limit() -> Option<(usize, String)> {
    os::system_limit()
}

#[cfg(target_os = "linux")]
mod os {
    /// The resident anonymous memory of the process (0 if it cannot be read).
    pub(super) fn resident() -> usize {
        use std::io::Read;
        let mut buf = [0u8; 4096];
        let Ok(mut f) = std::fs::File::open("/proc/self/status") else {
            return 0;
        };
        let mut n = 0;
        while n < buf.len() {
            match f.read(&mut buf[n..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => n += k,
            }
        }
        (std::str::from_utf8(&buf[..n]).ok())
            .and_then(|text| field(text, "RssAnon:"))
            .map_or(0, |kb| kb.saturating_mul(1024))
    }

    /// The memory mappings of the process (the lines of `/proc/self/maps`) and the most
    /// the kernel gives a process (`vm.max_map_count`), read without allocating: opening
    /// a file of a short name and reading it into an array do not (`std` builds the name
    /// for the system on the stack up to 384 bytes).  None if either cannot be read.
    pub(super) fn mappings() -> Option<(usize, usize)> {
        use std::io::Read;
        let mut buf = [0u8; 4096];
        let mut maps = std::fs::File::open("/proc/self/maps").ok()?;
        let mut count = 0;
        loop {
            match maps.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => count += buf[..n].iter().filter(|&&b| b == b'\n').count(),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
        let mut most = std::fs::File::open("/proc/sys/vm/max_map_count").ok()?;
        let n = most.read(&mut buf).ok()?;
        Some((count, number(&buf[..n])?))
    }

    /// The number `text` starts with.
    fn number(text: &[u8]) -> Option<usize> {
        let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
        let mut n = 0usize;
        for b in &text[..digits] {
            n = n.checked_mul(10)?.checked_add((b - b'0') as usize)?;
        }
        (digits != 0).then_some(n)
    }

    /// The number after `key` at the start of a line of `text`.
    fn field(text: &str, key: &str) -> Option<usize> {
        let line = text.lines().find_map(|l| l.strip_prefix(key))?;
        line.split_whitespace().next()?.parse().ok()
    }

    /// Give the memory the allocator holds free back to the system.  Whether it could be
    /// asked.
    #[cfg(target_env = "gnu")]
    pub(super) fn trim() -> bool {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: `malloc_trim` of the GNU C library, which this target links and whose
        // `malloc` the system allocator is; it may be called at any time from any thread.
        unsafe { malloc_trim(0) };
        true
    }

    #[cfg(not(target_env = "gnu"))]
    pub(super) fn trim() -> bool {
        false
    }

    pub(super) fn system_limit() -> Option<(usize, String)> {
        let mut found: Option<(usize, String)> = None;
        let mut keep = |bytes: usize, what: String| {
            if found.as_ref().is_none_or(|f| bytes < f.0) {
                found = Some((bytes, what));
            }
        };
        if let Ok(limits) = std::fs::read_to_string("/proc/self/limits") {
            for (key, name) in [("Max address space", "RLIMIT_AS"), ("Max data size", "RLIMIT_DATA")] {
                if let Some(n) = field(&limits, key) {
                    keep(n, format!("the limit on {} ({name})", key[4..].trim()));
                }
            }
        }
        // (cgroup v2: one line `0::<path>`; the limits of the group and of every group
        // above it apply.)
        if let Ok(groups) = std::fs::read_to_string("/proc/self/cgroup")
            && let Some(path) = groups.lines().find_map(|l| l.strip_prefix("0::"))
        {
            let mut dir = std::path::PathBuf::from("/sys/fs/cgroup");
            let mut dirs = vec![dir.clone()];
            for part in path.split('/').filter(|p| !p.is_empty() && *p != "..") {
                dir.push(part);
                dirs.push(dir.clone());
            }
            for dir in dirs {
                for file in ["memory.max", "memory.high"] {
                    let read = std::fs::read_to_string(dir.join(file));
                    if let Some(n) = read.ok().and_then(|t| t.trim().parse::<usize>().ok()) {
                        keep(
                            n,
                            format!("{} of the control group ({})", file, dir.join(file).display()),
                        );
                    }
                }
            }
        }
        found
    }
}

#[cfg(not(target_os = "linux"))]
mod os {
    pub(super) fn resident() -> usize {
        0
    }

    pub(super) fn mappings() -> Option<(usize, usize)> {
        None
    }

    pub(super) fn trim() -> bool {
        false
    }

    pub(super) fn system_limit() -> Option<(usize, String)> {
        None
    }
}

// ----- the functions being verified, for the line written when nothing more can be done -----

/// A function's name, as far as it fits.
struct Slot {
    name: [u8; 96],
    len: usize,
}

const SLOT_COUNT: usize = 512;
static SLOTS: [Mutex<Slot>; SLOT_COUNT] = [const { Mutex::new(Slot { name: [0; 96], len: 0 }) }; SLOT_COUNT];
/// For each slot, the bytes its thread allocated less those it freed since the function
/// was entered: what the function's verification holds (a thread frees what it allocated).
static HELD: [AtomicIsize; SLOT_COUNT] = [const { AtomicIsize::new(0) }; SLOT_COUNT];
/// The slot, plus one, of the function the watch of the limit asks to give up (0: none; a
/// request made for a failed allocation is for any function, see [`answer`]).
static TARGET: AtomicUsize = AtomicUsize::new(0);

/// Ask the function in progress that holds the most memory to give up.  Whether there is
/// one that holds at least `least` bytes (giving up one that holds less frees nothing to
/// speak of: where the memory in use is what the program itself takes, or what the
/// allocator cannot give back, the functions that need little are verified all the same).
fn press_largest(least: usize) -> bool {
    // (The function that has its second turn is the last one asked: see `second_turn`.)
    let protected = PROTECTED.load(Relaxed);
    let largest = (0..SLOT_COUNT)
        .filter(|&i| SLOTS[i].try_lock().is_ok_and(|s| s.len != 0))
        .max_by_key(|&i| (i + 1 != protected, HELD[i].load(Relaxed)));
    let Some(i) = largest.filter(|&i| HELD[i].load(Relaxed) >= least as isize) else {
        return false;
    };
    TARGET.store(i + 1, Relaxed);
    PRESSED.store(true, Relaxed);
    true
}

/// This thread verifies the function `name` until the value returned is dropped: the
/// function may be given up for memory (see [`answer`]), and is named if the process cannot
/// go on.
pub(crate) fn enter(name: &str) -> Entered {
    let outer = SLOT.with(|s| s.get());
    if outer != 0 {
        // (A verification within one: the outer function is the one in progress.)
        return Entered {
            slot: 0,
            outer,
            _admitted: None,
        };
    }
    if TEST_HOLD_MS.load(Relaxed) != 0 {
        hold(name);
    }
    // (Under a limit on memory: not while there is too little, see `admit`.)
    let admitted = Some(admit());
    for (i, slot) in SLOTS.iter().enumerate() {
        let Ok(mut s) = slot.try_lock() else { continue };
        if s.len != 0 {
            continue;
        }
        let bytes = name.as_bytes();
        let mut n = bytes.len().min(s.name.len());
        while !name.is_char_boundary(n) {
            n -= 1;
        }
        s.name[..n].copy_from_slice(&bytes[..n]);
        // (An empty name still takes the slot.)
        if n == 0 {
            s.name[0] = b'?';
            n = 1;
        }
        s.len = n;
        settle();
        HELD[i].store(0, Relaxed);
        SLOT.with(|c| c.set(i + 1));
        if JOB.with(|j| j.get()) & JOB_TURN != 0 {
            PROTECTED.store(i + 1, Relaxed);
        }
        return Entered {
            slot: i + 1,
            outer,
            _admitted: admitted,
        };
    }
    // (More functions at once than slots: this one is not named, and is not given up.)
    Entered {
        slot: 0,
        outer,
        _admitted: admitted,
    }
}

pub(crate) struct Entered {
    slot: usize,
    outer: usize,
    /// (Held until the function is over.)
    _admitted: Option<Admitted>,
}

impl Drop for Entered {
    fn drop(&mut self) {
        settle();
        if self.slot != 0 {
            // (A request for this function has no one to answer it any more.)
            if TARGET.compare_exchange(self.slot, 0, Relaxed, Relaxed).is_ok() {
                PRESSED.store(false, Relaxed);
            }
            let _ = PROTECTED.compare_exchange(self.slot, 0, Relaxed, Relaxed);
            SLOTS[self.slot - 1].lock().unwrap_or_else(|e| e.into_inner()).len = 0;
            SLOT.with(|c| c.set(self.outer));
        }
    }
}

/// The digits of `v`, in `digits`.
fn decimal(mut v: usize, digits: &mut [u8; 20]) -> &[u8] {
    let mut k = digits.len();
    loop {
        k -= 1;
        digits[k] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    &digits[k..]
}

/// What [`say`] writes, as far as it fits.
struct Said {
    text: [u8; 4096],
    len: usize,
}

impl Said {
    fn put(&mut self, bytes: &[u8]) {
        let n = bytes.len().min(self.text.len() - self.len);
        self.text[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
    }
}

/// The line of the last resort, written to the standard error without allocating; and a
/// second one where it is the memory mappings that ran out (`refused` of them, see
/// `note_mappings`; 0: not those).
fn say(size: usize, refused: usize) {
    use std::io::Write;
    let mut said = Said {
        text: [0; 4096],
        len: 0,
    };
    let mut digits = [0u8; 20];
    said.put(b"cverif: out of memory: an allocation of ");
    said.put(decimal(size, &mut digits));
    said.put(
        b" bytes failed, and no function's verification could be given up for it. If the run ends here it \
          writes no report: what it had established is in the --progress log, if one was asked for. \
          Functions being verified:",
    );
    // (Room is kept for the second line, whatever the names take.)
    let names = said.text.len() - 256;
    let mut any = false;
    for slot in SLOTS.iter() {
        let Ok(s) = slot.try_lock() else { continue };
        if s.len != 0 && said.len + 2 + s.len <= names {
            said.put(if any { b", " } else { b" " });
            said.put(&s.name[..s.len]);
            any = true;
        }
    }
    if !any {
        said.put(b" none (the sources were being read, or the report written)");
    }
    said.put(b"\n");
    if refused != 0 {
        said.put(b"cverif: memory mappings exhausted (");
        said.put(decimal(refused, &mut digits));
        said.put(b" of vm.max_map_count ");
        said.put(decimal(MOST_MAPPINGS.load(Relaxed), &mut digits));
        said.put(RAISE.as_bytes());
        said.put(b"\n");
    }
    let _ = std::io::stderr().write_all(&said.text[..said.len]);
}

#[cfg(test)]
mod tests {
    use super::STOPPED;

    #[test]
    fn worker_budget_leaves_room_for_growth_and_always_admits_one() {
        use super::{PROOF_GROWTH, capacity};
        let budget = 5 * PROOF_GROWTH;
        assert_eq!(capacity(0, budget), usize::MAX);
        assert_eq!(capacity(budget, 0), 5);
        assert_eq!(capacity(budget, PROOF_GROWTH + 1), 3);
        assert_eq!(capacity(budget, budget), 1);
        assert_eq!(capacity(budget, usize::MAX), 1);
    }

    #[test]
    fn the_words_say_the_result_is_of_the_run() {
        assert!(STOPPED.starts_with("out of memory"));
        assert!(crate::timing::of_the_run(STOPPED));
        // (No allocation failed for the mappings in the tests of this library.)
        assert_eq!(super::stopped_detail(), STOPPED);
    }

    #[test]
    fn mappings_are_exhausted_at_the_limit_and_a_little_below_only() {
        use super::full;
        // Linux refuses a new mapping above the limit, and other changes a little below.
        for count in [65_463, 65_527, 65_530, 65_531, 65_532, 70_000] {
            assert!(full(count, 65_530), "{count}");
        }
        for count in [0, 60, 30_216, 60_000, 65_400] {
            assert!(!full(count, 65_530), "{count}");
        }
        assert!(full(1_048_000, 1_048_576) && !full(1_040_000, 1_048_576));
        assert!(full(60, 10) && !full(3, 10));
        assert_eq!(
            super::mappings_exhausted_note(65_531, 65_530),
            "memory mappings exhausted (65531 of vm.max_map_count 65530), not memory: raise that limit with \
             `sysctl -w vm.max_map_count=1048576`"
        );
        let mut digits = [0u8; 20];
        assert_eq!(super::decimal(0, &mut digits), b"0");
        assert_eq!(super::decimal(65_530, &mut digits), b"65530");
        assert_eq!(
            super::decimal(usize::MAX, &mut digits),
            usize::MAX.to_string().as_bytes()
        );
    }

    /// The reserve of a heap: set aside once, whole; given back, it is the heap's free
    /// memory; and a part of one (what calls on two threads can leave) is completed by the
    /// next call.
    #[test]
    fn the_reserve_of_a_heap_is_set_aside_in_it_and_given_back() {
        use super::{Aside, RESERVE, heap};
        static HEAP: heap::Heap = heap::Heap::new();
        static ASIDE: Aside = Aside::new();
        let units = RESERVE / (64 << 10);
        assert!(!ASIDE.empty(&HEAP), "none yet");
        assert!(!ASIDE.whole() && ASIDE.fill(&HEAP) && ASIDE.whole());
        let held = HEAP.held();
        assert_eq!(held.1, units);
        assert!(ASIDE.fill(&HEAP), "it is there");
        assert_eq!(HEAP.held(), held);
        // (A part of it: a piece given back while the others are set aside.)
        let p = ASIDE.0[5].swap(std::ptr::null_mut(), super::Relaxed);
        // SAFETY: a piece that `fill` set aside, taken out of its slot.
        unsafe { HEAP.take_back(p) };
        assert_eq!(HEAP.held().1, units - heap::PIECE / (64 << 10));
        assert!(!ASIDE.whole() && ASIDE.fill(&HEAP) && ASIDE.whole());
        assert_eq!(HEAP.held().1, units);
        assert!(ASIDE.empty(&HEAP));
        assert_eq!(HEAP.held().1, 0);
        assert!(!ASIDE.empty(&HEAP), "given back once");
        HEAP.trim();
        assert_eq!(HEAP.held(), (0, 0, 0));
    }

    /// What is read of the process is what the system says of it.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_mappings_of_the_process_are_counted() {
        // (Where `/proc` cannot be read, nothing is said of the mappings.)
        let (Ok(maps), Ok(most)) = (
            std::fs::read_to_string("/proc/self/maps"),
            std::fs::read_to_string("/proc/sys/vm/max_map_count"),
        ) else {
            assert_eq!(super::os::mappings(), None);
            return;
        };
        let (count, read) = super::os::mappings().expect("both files can be read");
        assert_eq!(read, most.trim().parse::<usize>().unwrap());
        // (Other tests of this process map and unmap memory meanwhile.)
        let lines = maps.lines().count();
        assert!(
            count >= 10 && count.abs_diff(lines) <= lines / 2 + 500,
            "{count} against {lines}"
        );
        assert!(!super::full(count, read), "{count} of {read}");
    }
}
