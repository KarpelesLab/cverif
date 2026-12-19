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
//! Nothing here decides a result but the one of the function given up, which says so.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicPtr, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// The reserve: enough for the functions in progress to reach their next look at
/// [`pressed`], and for one of them to unwind.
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

/// Set the reserve aside, if it is not.  Whether it is there.
fn reserve() -> bool {
    if !RESERVED.load(Relaxed).is_null() {
        return true;
    }
    // SAFETY: the layout has a nonzero size.
    let p = unsafe { System.alloc(layout()) };
    if p.is_null() {
        return false;
    }
    if RESERVED
        .compare_exchange(std::ptr::null_mut(), p, Relaxed, Relaxed)
        .is_err()
    {
        // SAFETY: `p` was allocated just above with this layout, and nothing else has it.
        unsafe { System.dealloc(p, layout()) };
    }
    true
}

/// Give the reserve back to the system.  Whether there was one.
fn release() -> bool {
    let p = RESERVED.swap(std::ptr::null_mut(), Relaxed);
    if p.is_null() {
        return false;
    }
    // SAFETY: `p` came from `System.alloc(layout())` in `reserve`, and the swap gave it to
    // this call alone.
    unsafe { System.dealloc(p, layout()) };
    true
}

fn press() {
    let _ = PRESSED_AT.compare_exchange(0, now_ms(), Relaxed, Relaxed);
    PRESSED.store(true, Relaxed);
}

/// The global allocator of the `cverif` executable: the system's, with what the module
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
        release();
        press();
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
            }
        }
        drop(waiting);
        // (One thread writes the line, and the others wait for it: the process ends when
        // the first of them returns.)
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        if !*said {
            say(size);
            *said = true;
        }
        std::ptr::null_mut()
    }
}

// SAFETY: every request is passed to the system allocator as it is, and what it returns is
// returned as it is; a failed request is only made again, with the same arguments.
unsafe impl GlobalAlloc for Reserve {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let mode = MODE.load(Relaxed);
        let fail = mode != READY && self.unusual(mode, l.size());
        // SAFETY: the caller's contract is that of `System.alloc`.
        let p = if fail {
            std::ptr::null_mut()
        } else {
            unsafe { System.alloc(l) }
        };
        if !p.is_null() {
            count(l.size() as isize);
            return p;
        }
        // SAFETY: as above.
        counted(l.size(), self.failed(l.size(), &|| unsafe { System.alloc(l) }))
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        // SAFETY: the caller's contract is that of `System.alloc_zeroed`.
        let p = unsafe { System.alloc_zeroed(l) };
        if !p.is_null() {
            count(l.size() as isize);
            return p;
        }
        // SAFETY: as above.
        counted(l.size(), self.failed(l.size(), &|| unsafe { System.alloc_zeroed(l) }))
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count(-(l.size() as isize));
        // SAFETY: the caller's contract is that of `System.dealloc`.
        unsafe { System.dealloc(p, l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        // SAFETY: the caller's contract is that of `System.realloc`; a failed `realloc`
        // leaves the block as it was, so it may be asked again.
        let mut q = unsafe { System.realloc(p, l, n) };
        if q.is_null() {
            // SAFETY: as above.
            q = self.failed(n, &|| unsafe { System.realloc(p, l, n) });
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
    if SLOT.with(|s| s.get()) == 0 {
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

// ----- the functions being verified, for the line written when nothing more can be done -----

/// A function's name, as far as it fits.
struct Slot {
    name: [u8; 96],
    len: usize,
}

const SLOT_COUNT: usize = 512;
static SLOTS: [Mutex<Slot>; SLOT_COUNT] = [const { Mutex::new(Slot { name: [0; 96], len: 0 }) }; SLOT_COUNT];

/// This thread verifies the function `name` until the value returned is dropped: the
/// function may be given up for memory (see [`answer`]), and is named if the process cannot
/// go on.
pub(crate) fn enter(name: &str) -> Entered {
    let outer = SLOT.with(|s| s.get());
    if outer != 0 {
        // (A verification within one: the outer function is the one in progress.)
        return Entered { slot: 0, outer };
    }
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
        SLOT.with(|c| c.set(i + 1));
        return Entered { slot: i + 1, outer };
    }
    // (More functions at once than slots: this one is not named, and is not given up.)
    Entered { slot: 0, outer }
}

pub(crate) struct Entered {
    slot: usize,
    outer: usize,
}

impl Drop for Entered {
    fn drop(&mut self) {
        settle();
        if self.slot != 0 {
            SLOTS[self.slot - 1].lock().unwrap_or_else(|e| e.into_inner()).len = 0;
            SLOT.with(|c| c.set(self.outer));
        }
    }
}

/// The line of the last resort, written to the standard error without allocating.
fn say(size: usize) {
    use std::io::Write;
    let mut buf = [0u8; 4096];
    let mut at = 0;
    let mut put = |bytes: &[u8]| {
        let n = bytes.len().min(buf.len() - at);
        buf[at..at + n].copy_from_slice(&bytes[..n]);
        at += n;
    };
    put(b"cverif: out of memory: an allocation of ");
    let mut digits = [0u8; 20];
    let mut k = digits.len();
    let mut v = size;
    loop {
        k -= 1;
        digits[k] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    put(&digits[k..]);
    put(
        b" bytes failed, and no function's verification could be given up for it. If the run ends here it \
          writes no report: what it had established is in the --progress log, if one was asked for. \
          Functions being verified:",
    );
    let mut any = false;
    for slot in SLOTS.iter() {
        let Ok(s) = slot.try_lock() else { continue };
        if s.len != 0 {
            put(if any { b", " } else { b" " });
            put(&s.name[..s.len]);
            any = true;
        }
    }
    if !any {
        put(b" none (the sources were being read, or the report written)");
    }
    put(b"\n");
    let _ = std::io::stderr().write_all(&buf[..at]);
}

#[cfg(test)]
mod tests {
    use super::STOPPED;

    #[test]
    fn the_words_say_the_result_is_of_the_run() {
        assert!(STOPPED.starts_with("out of memory"));
        assert!(STOPPED.contains("time limit"));
    }
}
