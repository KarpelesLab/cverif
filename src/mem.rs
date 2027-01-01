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
//! 1. It frees the first part of a reserve of address space set aside at the first
//!    allocation, and tries again.  The allocation that failed, and those that follow, are
//!    served from it, and no function is given up yet: the functions in progress may all
//!    end in what the reserve gave.
//! 2. An allocation that still fails (the first part of the reserve is used up, or cannot
//!    serve it) waits for memory, a few seconds at most, and the function in progress that
//!    holds the most memory gives its verification up for it ([`pressed`]).  It stops at
//!    its next term as it does at its cap on terms, by unwinding (or where it next looks
//!    while it builds none: at a step of a path, in the solver's search, see [`look`]): it
//!    is `BOUNDED`, `out of
//!    memory` (see [`STOPPED`]), what it held is freed, the allocations that waited are
//!    served, the reserve is set aside again, and the run goes on with every other
//!    function.  Its result says that another run may end otherwise, and no cache keeps
//!    it.  If that was not enough, the next allocation that waits has the function that
//!    then holds the most.
//! 3. The function that holds the most may itself be waiting in a failed allocation, which
//!    nothing unwinds from (every function in progress is, where they run out of memory
//!    together).  Its allocation, and those it still makes that have no memory, are then
//!    served from the last part of the reserve, which is kept for that alone (see `Last`):
//!    it leaves its allocation with that, and gives up at its next term.
//! 4. If nothing comes (no function is in progress, or none that can give up: the
//!    allocation that one waits for is larger than what is left of the last part of the
//!    reserve), the allocation fails for good, which for most of them ends the process.
//!    Before that a line on the standard error names the functions that were being
//!    verified ([`enter`]), written without allocating.
//!
//! A function is given up for nothing else: not for having built few terms or many, not
//! for the time a request has waited, not for the first allocation that fails (the reserve
//! serves it), and not because the reserve could not be set aside again after another one
//! (it is, as soon as memory is free; until then an allocation that fails is one of step
//! 2).  See `choice`, which decides.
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
//! for the first part of the reserve again, it is set aside in the heap (see `Aside`).
//!
//! Not every piece of work is one the run needs.  A check of constant time made ahead of
//! its round (`verify::ct_ahead`) is work that nothing may come to need: its round makes
//! the check itself if it is not there.  What nothing may come to need goes first: such
//! work stops by itself as soon as memory is short ([`spare_stops`]), no function is asked
//! to give up before it has had the time to ([`spare`]), and it has no second turn.
//!
//! Nothing here decides a result but the one of the function given up, which says so.

mod heap;
mod pool;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Mutex;
use std::sync::atomic::{
    AtomicBool, AtomicIsize, AtomicPtr, AtomicU8, AtomicU64, AtomicUsize,
    Ordering::{Relaxed, SeqCst},
};

/// The reserve, in two parts.
///
/// The first is released when an allocation fails, for the functions in progress to go on
/// in, and to end in if it is enough: the room of one more chunk of the heap where the
/// heap serves the blocks (32 MiB, which the system gives in a little more), or of the
/// stack of a worker.  The last, of [`LAST`] bytes, is never released: the function that
/// is to give up while it waits in a failed allocation itself is served from it, and no
/// other (see `Last`).  It is what such a function takes from there to its next look at
/// [`pressed`]: the allocation it waits for, which is often a table that grows to twice
/// its size, and what follows (9 MiB at most where it was measured, on functions that
/// hold 45 MiB each).  What is kept so is not there for the functions to be verified in,
/// which is why it is no larger.
const RESERVE: usize = 64 << 20;
const LAST: usize = 16 << 20;

/// How long a failed allocation waits for a function to give its memory up.
const WAIT_MS: u64 = 10_000;

/// How long a function asked for an allocation that waits has to answer, before another one
/// is asked in its place (a function looks as it builds a term and in the loops of its
/// longest work, see [`look`], and does neither for a while in some of what it does).
const ANSWER_MS: u64 = 50;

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

/// 0 until the first allocation through [`Reserve`], which sets the reserve aside; then
/// [`READY`].  Above that, for the tests of the executable: `2 + n`, where the next
/// allocation of at least `n` bytes by a thread that verifies a function fails once (see
/// [`fail_one_allocation_of`]); and [`STARVING`], where every one does (see
/// [`starve_from_term`]).
static MODE: AtomicUsize = AtomicUsize::new(0);
const READY: usize = 1;
const STARVING: usize = usize::MAX;
/// Something is asked of a function in progress, or may be: each looks as it builds a term
/// (see [`pressed`], [`answer`] and `rest`).
static PRESSED: AtomicBool = AtomicBool::new(false);
/// The function asked to give up for a failed allocation (its `token`; 0: none; see
/// `choose`), and when it was asked ([`now_ms`]).
static CHOSEN: AtomicUsize = AtomicUsize::new(0);
static CHOSEN_AT: AtomicU64 = AtomicU64::new(0);
/// [`ask`] was called, and no function is chosen for it yet.
static OPEN: AtomicBool = AtomicBool::new(false);
/// Functions that answered and have not unwound yet: what they hold is not freed yet.
static UNWINDING: AtomicUsize = AtomicUsize::new(0);
/// Counts the functions that are over, given up or not: memory was freed since a value read.
static OVER_COUNT: AtomicUsize = AtomicUsize::new(0);
/// Functions given up.
static GIVEN_UP: AtomicUsize = AtomicUsize::new(0);
/// Interrupted attempts whose second turn returned a result.
static RETRIED: AtomicUsize = AtomicUsize::new(0);
/// The emergency line was written.
static SAID: Mutex<bool> = Mutex::new(false);
/// Threads that wait in a failed allocation (see `Reserve::failed`).
static WAITERS: AtomicUsize = AtomicUsize::new(0);
/// When the reserve was last tried to be set aside again at the end of a function.
static RESTORED_AT: AtomicU64 = AtomicU64::new(0);

/// A thread waiting in a failed allocation; `.0`: the slot, plus one, of the function it
/// verifies (0: none).
struct Waiting(usize);

impl Waiting {
    fn new(own: usize, size: usize) -> Waiting {
        if WAITERS.fetch_add(1, SeqCst) == 0 {
            // (No allocation waited: who did not answer the last one in time is asked as
            // any other for this one.)
            for flags in &FLAGS {
                flags.fetch_and(!PASSED, Relaxed);
            }
        }
        if own != 0 {
            WANTS[own - 1].store(size.max(1), SeqCst);
        }
        Waiting(own)
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if self.0 != 0 {
            WANTS[self.0 - 1].store(0, SeqCst);
            FLAGS[self.0 - 1].fetch_and(!STUCK, Relaxed);
        }
        WAITERS.fetch_sub(1, SeqCst);
    }
}

/// What names a function in progress to the others: the slot of the thread that verifies
/// it, plus one (`slot`, the low bits: at most [`SLOT_COUNT`]), and above that the turn of
/// that slot (see `TURNS`).  0: none.  A request made of a function is made of its token,
/// so one that was meant for a function is never answered by the next one in that slot,
/// which holds nothing yet.
fn token(slot: usize) -> usize {
    match slot {
        0 => 0,
        slot => token_of(slot, TURNS[slot - 1].load(SeqCst)),
    }
}

/// The token of the function in the slot `slot` less one at the turn `turn` of that slot.
fn token_of(slot: usize, turn: usize) -> usize {
    slot | (turn << TOKEN_SLOT_BITS)
}
const TOKEN_SLOT_BITS: u32 = 10;
const _: () = assert!(SLOT_COUNT < 1 << TOKEN_SLOT_BITS);

/// The slot, plus one, of the function that `token` names (0: none).
fn slot_of(token: usize) -> usize {
    token & ((1 << TOKEN_SLOT_BITS) - 1)
}

/// A function in progress, as the choice of the one to give up sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Candidate {
    /// Its `token`.
    token: usize,
    /// The bytes its verification holds (see `HELD`).
    held: isize,
    /// The bytes of the allocation its thread waits for in `Reserve::failed` (0: it does
    /// not wait, and gives up at its next term if asked).
    wants: usize,
    /// It waited, was to be served from the last part of the reserve, and that has not the
    /// room: nothing gets it to its next term.
    stuck: bool,
    /// Asked after the others: it has its second turn (see [`second_turn`]), or was asked
    /// for the allocation that waits and did not answer in time.
    later: bool,
}

/// Who gives up for an allocation that has no memory and waits for some (or for [`ask`]),
/// of the functions in progress `all`: the one that holds the most memory, whatever that
/// is, of those that can give up (ones that are to be asked later only if there is no
/// other; of two that hold as much, the first); None: no one can.
///
/// What a function holds is all that counts.  Not how many terms it built, nor since when
/// memory is short: a function that has just started and holds nothing is asked last, and
/// giving it up would free nothing (that was the cascade of issue #241: each function a
/// worker started was given up at its first term).  Not whether it is the one whose
/// allocation waits: the others are not there to pay for the largest one.
///
/// `last`: the largest allocation that the last part of the reserve can serve now (0:
/// none).  A function that waits in a failed allocation cannot unwind, and can give up only
/// if it is got out of there: it is chosen if the last part can serve what it waits for,
/// and is then served from it (see `Reserve::failed`).  Where every function in progress
/// waits, that is the only way on.
fn choice(all: impl Iterator<Item = Candidate>, last: usize) -> Option<Candidate> {
    let mut best: Option<Candidate> = None;
    for c in all {
        if c.stuck || c.wants > last {
            continue;
        }
        if best.is_none_or(|b| (!c.later, c.held) > (!b.later, b.held)) {
            best = Some(c);
        }
    }
    best
}

/// The functions in progress (see [`enter`]), as `choice` takes them.  Allocates nothing.
fn in_progress() -> impl Iterator<Item = Candidate> {
    let protected = PROTECTED.load(Relaxed);
    (0..SLOT_COUNT).filter_map(move |i| {
        // (The turn of a slot is odd while a function is in it.  Read first and last: what
        // is read between is of that function, or the slot is passed over.)
        let turn = TURNS[i].load(SeqCst);
        if turn & 1 == 0 {
            return None;
        }
        let flags = FLAGS[i].load(Relaxed);
        let candidate = Candidate {
            token: token_of(i + 1, turn),
            held: HELD[i].load(Relaxed),
            wants: WANTS[i].load(SeqCst),
            stuck: flags & STUCK != 0,
            later: i + 1 == protected || flags & PASSED != 0,
        };
        (TURNS[i].load(SeqCst) == turn).then_some(candidate)
    })
}

/// Ask the function that `choice` names to give up, if none is asked.  Whether one is asked
/// then.
fn choose() -> bool {
    if CHOSEN.load(SeqCst) != 0 {
        return true;
    }
    let Some(c) = choice(in_progress(), LAST_PART.serves()) else {
        return false;
    };
    if FLAGS[slot_of(c.token) - 1].load(Relaxed) & PASSED != 0 {
        // (Every one that can give up was asked and did not in time: once more, in the
        // same order.)
        for flags in &FLAGS {
            flags.fetch_and(!PASSED, Relaxed);
        }
    }
    if CHOSEN.compare_exchange(0, c.token, SeqCst, SeqCst).is_ok() {
        CHOSEN_AT.store(now_ms(), Relaxed);
        if token(slot_of(c.token)) != c.token {
            // (It was over meanwhile, and what it held is free: the allocation is tried
            // again before another one is asked.  `Entered::drop` ends the turn first and
            // takes the request back then, so one of the two sees the other.)
            let _ = CHOSEN.compare_exchange(c.token, 0, SeqCst, SeqCst);
        }
    }
    PRESSED.store(true, SeqCst);
    true
}

/// Nothing may be asked of the functions any more: they stop looking as they build terms,
/// unless something is.  (Whoever asks says what, then sets [`PRESSED`]: a request made
/// while this runs is seen here, or sets it after this cleared it.)
fn rest() {
    PRESSED.store(false, SeqCst);
    if CHOSEN.load(SeqCst) != 0
        || OPEN.load(SeqCst)
        || WATCHED_COUNT.load(SeqCst) != 0
        || TEST_TERMS.load(SeqCst) != 0
        || STARVE_AT.load(SeqCst) != 0
        || TEST_PAUSE_MS.load(SeqCst) != 0
    {
        PRESSED.store(true, SeqCst);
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
    /// The most a function verified on this thread held since [`most_from_here`] (see
    /// [`most_held`]).
    static MOST_HERE: Cell<isize> = const { Cell::new(0) };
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
/// the function has its second turn (see [`second_turn`]); the job is work that nothing may
/// come to need (see [`spare_job`]).
const IN_JOB: u8 = 1;
const JOB_STOPPED: u8 = 2;
const JOB_ASKED: u8 = 4;
const JOB_TURN: u8 = 8;
const JOB_SPARE: u8 = 16;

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
        let held = HELD[slot - 1].fetch_add(bytes, Relaxed) + bytes;
        if bytes > 0 {
            MOST[slot - 1].fetch_max(held, Relaxed);
        }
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

fn now_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64 + 1
}

/// A part of the reserve where the heap serves the blocks ([`OWN_HEAP`]) and the system
/// has no address space for it: memory of the heap, in pieces that no block is served from
/// while they are set aside.
///
/// The heap takes address space in chunks, and gives a chunk back only when no block is
/// left in it.  After an allocation failed for want of address space, the reserve was
/// given up and a function with it, what the function freed is free in the heap, but the
/// system seldom has the room of a reserve again.  Set aside in the heap, the reserve is
/// there as soon as the function's blocks are freed; given back to the heap, it serves the
/// blocks that had no memory (those of up to 8 MiB: a larger one is the system's).
///
/// Each piece is in its slot or with the one call that took it out or has not put it in
/// yet, so calls on several threads give no piece back twice; they can leave a part of the
/// reserve set aside, which the next call completes or gives back.
struct Aside<const N: usize>([AtomicPtr<u8>; N]);

impl<const N: usize> Aside<N> {
    const fn new() -> Aside<N> {
        Aside([const { AtomicPtr::new(std::ptr::null_mut()) }; N])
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

const _: () = assert!((RESERVE - LAST).is_multiple_of(heap::PIECE) && LAST < RESERVE);

/// The first part of the reserve, of `N` pieces of the heap ([`heap::PIECE`] bytes each):
/// one block of the system's allocator, or, where the heap serves the blocks
/// ([`OWN_HEAP`]) and the system has no room, pieces of the heap (see [`Aside`]).
struct Part<const N: usize> {
    /// The block of the system (null: none).
    block: AtomicPtr<u8>,
    aside: Aside<N>,
}

impl<const N: usize> Part<N> {
    const fn new() -> Part<N> {
        Part {
            block: AtomicPtr::new(std::ptr::null_mut()),
            aside: Aside::new(),
        }
    }

    fn layout() -> Layout {
        Layout::from_size_align(N * heap::PIECE, 4096).expect("a valid layout")
    }

    /// Whether it is set aside.
    fn there(&self) -> bool {
        !self.block.load(Relaxed).is_null() || (OWN_HEAP && self.aside.whole())
    }

    /// Set it aside, if it is not.  Whether it is there.
    fn set_aside(&self) -> bool {
        if self.there() {
            return true;
        }
        // SAFETY: the layout has a nonzero size.
        let p = unsafe { System.alloc(Self::layout()) };
        if p.is_null() {
            // (No address space for it: from the memory of the heap, where there is one.)
            return OWN_HEAP && self.aside.fill(&HEAP);
        }
        if self
            .block
            .compare_exchange(std::ptr::null_mut(), p, Relaxed, Relaxed)
            .is_err()
        {
            // SAFETY: `p` was allocated just above with this layout, and nothing else has it.
            unsafe { System.dealloc(p, Self::layout()) };
        } else if OWN_HEAP {
            // (What part of it was set aside in the heap before is not needed any more.)
            self.aside.empty(&HEAP);
        }
        true
    }

    /// Give it back: to the system, and to the heap what was set aside in it.  Whether
    /// there was something of it.
    fn release(&self) -> bool {
        let aside = OWN_HEAP && self.aside.empty(&HEAP);
        let p = self.block.swap(std::ptr::null_mut(), Relaxed);
        if p.is_null() {
            return aside;
        }
        // SAFETY: `p` came from `System.alloc(Self::layout())` in `set_aside`, and the swap
        // gave it to this call alone.
        unsafe { System.dealloc(p, Self::layout()) };
        true
    }
}

/// The last part of the reserve: memory that only a function that has to give up while it
/// waits in a failed allocation is served from.
///
/// Such a function cannot unwind from its allocation, so it must be given the memory it
/// waits for, and what it still needs to reach its next term and to unwind.  Memory given
/// back to the allocator for it would not do: the other threads take it as well (and where
/// the heap serves the blocks, what the function frees as it unwinds is then seldom next to
/// each other again, so the part could not be set aside a second time), and the C library
/// may keep it for the thread that gave it back.  So this part is one block of the system
/// that is never given back, and [`Reserve`] serves the blocks out of it itself: one after
/// the other, without a record for each.  A block freed gives its memory back only where
/// it is the last one handed out; when every block is freed the part is whole again.  The
/// function unwinds and frees what it took, so that is what happens.
///
/// A block is of this part exactly when its address is within it (`owns`), whatever its
/// layout: the heap and the system never see one.
///
/// What a function wrote in it stays resident memory (at most [`LAST`] bytes: nothing
/// gives it back to the system).  A block that would outlive the function that took it
/// (none did where this was measured: a function frees what it allocated) keeps its bytes
/// and what precedes them until it is freed, and the part serves that much less.
struct Last {
    /// The block ([`LAST`] bytes; null: none could be set aside yet).
    base: AtomicPtr<u8>,
    /// Where the next block handed out starts, from `base` (the high half), and how many
    /// blocks are handed out and not freed (the low half).
    state: AtomicU64,
}

impl Last {
    /// The largest alignment of a block it serves (that of its own block).
    const ALIGN: usize = 4096;

    const fn new() -> Last {
        Last {
            base: AtomicPtr::new(std::ptr::null_mut()),
            state: AtomicU64::new(0),
        }
    }

    fn layout() -> Layout {
        Layout::from_size_align(LAST, Self::ALIGN).expect("a valid layout")
    }

    /// Set it aside, if it is not.
    fn set_aside(&self) {
        if !self.base.load(Relaxed).is_null() {
            return;
        }
        // SAFETY: the layout has a nonzero size.
        let p = unsafe { System.alloc(Self::layout()) };
        if !p.is_null()
            && self
                .base
                .compare_exchange(std::ptr::null_mut(), p, SeqCst, SeqCst)
                .is_err()
        {
            // SAFETY: `p` was allocated just above with this layout, and nothing else has it.
            unsafe { System.dealloc(p, Self::layout()) };
        }
    }

    /// The largest allocation it can serve now, of any alignment it serves (0: none).
    fn serves(&self) -> usize {
        if self.base.load(Relaxed).is_null() {
            return 0;
        }
        let next = (self.state.load(SeqCst) >> 32) as usize;
        (LAST - next).saturating_sub(Self::ALIGN)
    }

    /// A block of layout `l` out of it, of unspecified contents; null if it has not the
    /// room, or does not serve that alignment.
    fn take(&self, l: Layout) -> *mut u8 {
        let base = self.base.load(Relaxed);
        if base.is_null() || l.align() > Self::ALIGN {
            return std::ptr::null_mut();
        }
        let mut state = self.state.load(SeqCst);
        loop {
            let (next, live) = ((state >> 32) as usize, state as u32);
            let at = next.next_multiple_of(l.align());
            let Some(end) = at.checked_add(l.size()).filter(|&end| end <= LAST && live < u32::MAX) else {
                return std::ptr::null_mut();
            };
            let taken = ((end as u64) << 32) | u64::from(live + 1);
            match self.state.compare_exchange_weak(state, taken, SeqCst, SeqCst) {
                // SAFETY: `at + l.size() <= LAST`, the size of the block at `base`.
                Ok(_) => return unsafe { base.add(at) },
                Err(now) => state = now,
            }
        }
    }

    /// Whether the block at `p` is one of this part.
    #[inline]
    fn owns(&self, p: *mut u8) -> bool {
        let base = self.base.load(Relaxed) as usize;
        base != 0 && (p as usize).wrapping_sub(base) < LAST
    }

    /// The block of `size` bytes at `p`, which `take` returned (`owns(p)`), is freed.
    fn give(&self, p: *mut u8, size: usize) {
        let at = p as usize - self.base.load(Relaxed) as usize;
        let mut state = self.state.load(SeqCst);
        loop {
            let (next, live) = ((state >> 32) as usize, state as u32);
            if live == 0 {
                // (Not a block handed out: nothing the process computes can be trusted.)
                pool::corrupt();
            }
            let left = if live == 1 {
                0
            } else {
                // (The last one handed out: its memory is free again.)
                let next = if at + size == next { at } else { next };
                ((next as u64) << 32) | u64::from(live - 1)
            };
            match self.state.compare_exchange_weak(state, left, SeqCst, SeqCst) {
                Ok(_) => return,
                Err(now) => state = now,
            }
        }
    }
}

/// The first part of the reserve: memory of the system where it has the room (the heap can
/// take a chunk from it, a block too large for the heap is served from it, and so is the
/// stack of a thread).
static FIRST_PART: Part<{ (RESERVE - LAST) / heap::PIECE }> = Part::new();
static LAST_PART: Last = Last::new();

/// For tests ([`lose_the_reserve`]): the first part of the reserve is not set aside again.
static TEST_NO_FIRST: AtomicBool = AtomicBool::new(false);

/// Set aside what is not of the reserve, its last part first.
fn reserve() {
    LAST_PART.set_aside();
    if !(TEST_NO_FIRST.load(Relaxed) && MODE.load(Relaxed) != 0) {
        FIRST_PART.set_aside();
    }
}

/// A thread of the run could not be started, for want of address space for its stack
/// (`verify::start_workers`): the first part of the reserve is released for it, as it is
/// for an allocation that failed.  Whether there was one to release.  No function is asked
/// to give up for it; the reserve is set aside again when a function is over and there is
/// room.
pub(crate) fn make_room() -> bool {
    let first = FIRST_PART.release();
    if OWN_HEAP {
        HEAP.trim();
    }
    first
}

/// Set the reserve aside again, if there is memory for it, unless an allocation waits for
/// memory: what is free is for that one first, and the reserve is set aside again when the
/// last of them has left (see `Reserve::failed`).  (Its last part is never released: only
/// its first part is to set aside.)
fn restore() {
    if WAITERS.load(SeqCst) == 0 {
        reserve();
    }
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
        let own = SLOT.try_with(|s| s.get()).unwrap_or(0);
        if mode == STARVING {
            return starved(own);
        }
        size >= mode - 2 && own != 0 && MODE.compare_exchange(mode, READY, Relaxed, Relaxed).is_ok()
    }

    /// An allocation of `size` bytes failed; `again` tries it again, and `last` makes it out
    /// of the last part of the reserve (null: that has not the room).
    ///
    /// Nothing unwinds from here, and nothing is allocated: a function gives up at its
    /// next term, on its own thread (see [`answer`]).
    #[cold]
    fn failed(&self, size: usize, again: &dyn Fn() -> *mut u8, last: &dyn Fn() -> *mut u8) -> *mut u8 {
        let own = SLOT.try_with(|s| s.get()).unwrap_or(0);
        // (For tests: memory that is not there when the allocation is tried again either.)
        let again = &|| {
            if starved(own) { std::ptr::null_mut() } else { again() }
        };
        let refused = note_mappings();
        REFUSED.store(refused, Relaxed);
        // The first part of the reserve serves this allocation and those that follow, and
        // no function is given up for it.  (If it was not there, memory may have been freed
        // since the allocation failed.)
        FIRST_PART.release();
        if OWN_HEAP {
            // (What the heap keeps free can serve another size, or the system.)
            HEAP.trim();
        }
        let p = again();
        if !p.is_null() {
            return p;
        }
        // There is no memory for it: it waits for what a function frees, and one gives up
        // for it now.
        let waiting = Waiting::new(own, size);
        let me = token(own);
        let start = std::time::Instant::now();
        loop {
            let over = OVER_COUNT.load(SeqCst);
            let p = again();
            if !p.is_null() {
                return served(waiting, p);
            }
            // (A function that has answered and whose unwinding waits here is served as
            // the one that is asked.)
            let answered = own != 0 && FLAGS[own - 1].load(SeqCst) & ANSWERED != 0;
            // Who gives up for it.  (Not while a function that answered has not freed what
            // it held, nor if one was over since the allocation was tried: once more first.)
            if !answered && UNWINDING.load(SeqCst) == 0 && OVER_COUNT.load(SeqCst) == over {
                let asked = CHOSEN.load(SeqCst);
                let waited = now_ms().saturating_sub(CHOSEN_AT.load(Relaxed));
                if asked != 0 && asked != me {
                    let slot = slot_of(asked);
                    if token(slot) != asked {
                        // (It is over.)
                        let _ = CHOSEN.compare_exchange(asked, 0, SeqCst, SeqCst);
                    } else if waited >= ANSWER_MS && WANTS[slot - 1].load(SeqCst) == 0 {
                        // (It builds no term at present: another one, and this one after
                        // the others.)
                        FLAGS[slot - 1].fetch_or(PASSED, Relaxed);
                        let _ = CHOSEN.compare_exchange(asked, 0, SeqCst, SeqCst);
                    }
                }
                if !choose() {
                    // (No function is in progress, or none that can give up.)
                    break;
                }
            }
            if answered || (own != 0 && CHOSEN.load(SeqCst) == me) {
                // It is this one, which cannot unwind from here: it is served from the
                // last part of the reserve, to leave with and to reach its next term.
                let p = last();
                if !p.is_null() {
                    return served(waiting, p);
                }
                // (That has not the room: it is not one that can give up.)
                if FLAGS[own - 1].fetch_or(STUCK, Relaxed) & STUCK == 0 {
                    let _ = CHOSEN.compare_exchange(me, 0, SeqCst, SeqCst);
                    continue;
                }
            }
            if start.elapsed().as_millis() as u64 >= WAIT_MS {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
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

    /// `realloc` of a block of the last part of the reserve (see `Last`), which has no
    /// record of its own: it stays where it is if it is to be smaller, and else becomes a
    /// block as any other.
    ///
    /// # Safety
    ///
    /// The contract of [`GlobalAlloc::realloc`], and `LAST_PART.owns(p)`.
    #[cold]
    unsafe fn moved(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if n <= l.size() {
            count(n as isize - l.size() as isize);
            return p;
        }
        // SAFETY: the caller's contract: `n` is not 0 and fits a layout of this alignment.
        let q = unsafe { self.alloc(Layout::from_size_align_unchecked(n, l.align())) };
        if !q.is_null() {
            // SAFETY: both blocks have `l.size()` bytes or more, and are not the same one;
            // then the caller's contract for `dealloc`.
            unsafe {
                std::ptr::copy_nonoverlapping(p, q, l.size());
                self.dealloc(p, l);
            }
        }
        q
    }
}

/// An allocation that waited has `p`: if it was the last one that waited, the reserve is
/// set aside again (see `restore`).
fn served(waiting: Waiting, p: *mut u8) -> *mut u8 {
    drop(waiting);
    restore();
    p
}

/// For tests ([`starve_from_term`]): whether an allocation of the thread that verifies the
/// function of slot `own` less one (0: none) is to fail.
fn starved(own: usize) -> bool {
    MODE.load(Relaxed) == STARVING && own != 0
}

/// [`starved`], of this thread.
#[inline]
fn starved_here() -> bool {
    MODE.load(Relaxed) == STARVING && starved(SLOT.try_with(|s| s.get()).unwrap_or(0))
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
// returns is returned as it is; a failed request is only made again, with the same arguments,
// or served from the last part of the reserve (see `Last`: a block of the size and alignment
// asked for, within one allocation of the system that is never freed, which no other block
// handed out and not freed overlaps).  A block of that part is known by its address, and is
// never passed to the system's allocator or to the heap.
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
        let again = || unsafe { alloc(l) };
        counted(l.size(), self.failed(l.size(), &again, &|| LAST_PART.take(l)))
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        // SAFETY: the caller's contract is that of `alloc_zeroed`.
        let p = if starved_here() {
            std::ptr::null_mut()
        } else {
            unsafe { alloc_zeroed(l) }
        };
        if !p.is_null() {
            count(l.size() as isize);
            return p;
        }
        // SAFETY: as above.
        let again = || unsafe { alloc_zeroed(l) };
        let last = || {
            let p = LAST_PART.take(l);
            if !p.is_null() {
                // SAFETY: a block of `l.size()` bytes, which nothing else has.  (That part
                // may have held other blocks before.)
                unsafe { p.write_bytes(0, l.size()) };
            }
            p
        };
        counted(l.size(), self.failed(l.size(), &again, &last))
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count(-(l.size() as isize));
        if LAST_PART.owns(p) {
            return LAST_PART.give(p, l.size());
        }
        // SAFETY: the caller's contract is that of `dealloc`.
        unsafe { dealloc(p, l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if LAST_PART.owns(p) {
            // SAFETY: the caller's contract, and the block is of that part.
            return unsafe { self.moved(p, l, n) };
        }
        // SAFETY: the caller's contract is that of `realloc`; a failed `realloc` leaves the
        // block as it was, so it may be asked again.
        let mut q = if starved_here() {
            std::ptr::null_mut()
        } else {
            unsafe { realloc(p, l, n) }
        };
        if q.is_null() {
            // SAFETY: as above.
            let again = || unsafe { realloc(p, l, n) };
            // (Out of the last part of the reserve: a new block, what the old one held,
            // and the old one freed, as `realloc` does where it moves a block.)
            let last = || {
                // SAFETY: the caller's contract: `n` is not 0 and fits a layout of this
                // alignment.
                let q = LAST_PART.take(unsafe { Layout::from_size_align_unchecked(n, l.align()) });
                if !q.is_null() {
                    // SAFETY: both blocks have that many bytes and are not the same one;
                    // `p` is a block of layout `l` of the allocator below, freed once.
                    unsafe {
                        std::ptr::copy_nonoverlapping(p, q, l.size().min(n));
                        dealloc(p, l);
                    }
                }
                q
            };
            q = self.failed(n, &again, &last);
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

/// A function looks whether it is asked to give its memory up where its work builds no
/// term: at each step of a path and wherever it looks at its clock, at each round of the
/// solver's search, at each term it turns into a circuit (one load, as [`pressed`]; then
/// [`answer`]).
///
/// A function that only looked as it built a term went on for as long as such work lasted,
/// whatever was asked of it and whatever it allocated, and the watch of a limit waited for
/// it (issue #256).  It unwinds from here as it does from a term: what its verification
/// owns goes with it, and nothing of that is used afterwards (see `verify::ThreadState`).
#[inline]
pub(crate) fn look() {
    if PRESSED.load(Relaxed) {
        answer_at(false);
    }
}

/// A function saw [`pressed`] as it was about to build a term: give it up (a panic whose
/// payload is [`Exhausted`], which `verify::caught_limit` turns into its result) if this
/// thread verifies one (see [`enter`]) and it is the one asked.
///
/// The one asked for a failed allocation is chosen by the thread of that allocation (see
/// `choose`), or here for a request of [`ask`]; the watch of a limit names its own.  The
/// others go on, and stop looking when nothing is asked any more.
#[cold]
pub(crate) fn answer() {
    answer_at(true);
}

/// [`answer`]; `term`: at a term, not between two (see [`look`]).
#[cold]
fn answer_at(term: bool) {
    let own = SLOT.with(|s| s.get());
    if own == 0 {
        return;
    }
    // (What the tests count is the terms, as they did before a function looked anywhere
    // else; with `count_looks`, every look.)
    let counted = term || TEST_LOOKS.load(Relaxed);
    if counted && STARVE_AT.load(Relaxed) != 0 {
        starve_at_this_term();
    }
    if TEST_TERMS.load(Relaxed) != 0 {
        if counted {
            answer_test();
        }
        return;
    }
    if FLAGS[own - 1].load(Relaxed) & PAUSING != 0 {
        pause(own);
    }
    if OPEN.load(SeqCst) && CHOSEN.load(SeqCst) == 0 && OPEN.swap(false, SeqCst) {
        // (This function is in progress: there is one to choose.)
        choose();
    }
    let chosen = CHOSEN.load(SeqCst);
    if chosen != 0 && chosen == token(own) && CHOSEN.compare_exchange(chosen, 0, SeqCst, SeqCst).is_ok() {
        rest();
        give_up(own);
    }
    // (The watch of a limit names the functions: one it asks answers, and has a second turn.)
    if FLAGS[own - 1].load(SeqCst) & WATCHED != 0 && unwatch(own, true) {
        rest();
        JOB.with(|j| j.set(j.get() | JOB_ASKED));
        give_up(own);
    }
    if WATCHED_COUNT.load(SeqCst) == 0 && CHOSEN.load(SeqCst) == 0 && !OPEN.load(SeqCst) {
        rest();
    }
}

/// The function of slot `own` less one, which this thread verifies, gives up: unwind.
/// Until [`given_up`] says that what it held is freed, no other function is asked for an
/// allocation that waits.
fn give_up(own: usize) -> ! {
    if FLAGS[own - 1].fetch_or(ANSWERED, SeqCst) & ANSWERED == 0 {
        UNWINDING.fetch_add(1, SeqCst);
    }
    // (Since when it unwinds, for the watch of a limit: see `Watched`.)
    ASKED_AT[own - 1].store(now_ms(), Relaxed);
    std::panic::panic_any(Exhausted)
}

/// The function of slot `own` less one is over (0: of no slot): if it had answered, it has
/// unwound.
fn over(own: usize) {
    // (Counted first: an allocation that waits sees that one is over, or that it has not
    // unwound yet, and in neither case asks another function before it has tried again.)
    OVER_COUNT.fetch_add(1, SeqCst);
    if own != 0 && FLAGS[own - 1].fetch_and(!ANSWERED, SeqCst) & ANSWERED != 0 {
        UNWINDING.fetch_sub(1, SeqCst);
    }
}

/// A function was given up and what it held is freed: set the reserve aside again (see
/// `restore`).
///
/// Where the reserve cannot be set aside again (neither the system nor the heap has that
/// much free while other functions are in progress), no other function is given up for
/// it: one that held little would free nothing, and each in its turn would be asked, to
/// the smallest.  It is set aside when a function is over and there is room; until then an
/// allocation that fails has no first part to be served from, waits, and the function that
/// holds the most gives up for it (see `Reserve::failed`).
pub(crate) fn given_up() {
    GIVEN_UP.fetch_add(1, Relaxed);
    JOB.with(|j| {
        if j.get() & IN_JOB != 0 {
            j.set(j.get() | JOB_STOPPED);
        }
    });
    // (For tests: the memory is there again, before the allocations that wait are tried.)
    let _ = MODE.compare_exchange(STARVING, READY, Relaxed, Relaxed);
    over(SLOT.with(|s| s.get()));
    if MODE.load(Relaxed) == 0 {
        // (Another allocator: there is no reserve.)
        return;
    }
    restore();
}

/// A worker starts a job (the verification of one function, in every way it is tried):
/// until the value returned is dropped, once the function was given up for memory it is
/// not tried further (see [`stopped`]).
pub(crate) fn job() -> Job {
    // (A job within one on the same thread is part of it.)
    Job(JOB.with(|j| j.get() == 0 && j.replace(IN_JOB) == 0))
}

/// This thread starts on a function of the run: [`most_held`] is of what it verifies from
/// here on.
pub(crate) fn most_from_here() {
    MOST_HERE.with(|m| m.set(0));
}

/// The most memory the verification of a function held on this thread since
/// [`most_from_here`], in every way it was tried (bytes: what the thread allocated less
/// what it freed since the function was entered, see [`enter`]); 0 where nothing was
/// verified since, or the allocator does not count.
pub(crate) fn most_held() -> usize {
    MOST_HERE.with(|m| m.get()).max(0) as usize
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
///
/// Never for work that nothing may come to need ([`spare_job`]): verified once more it
/// would take the memory again, and as the function asked last it would have every
/// function the run needs asked before it.
pub(crate) fn second_turn() -> bool {
    let state = JOB.with(|j| j.get());
    if !turns_again(state) || LIMIT.load(Relaxed) == 0 {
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

/// Whether a job in the state `state` (the bits of `JOB`), whose function was given up, may
/// have a second turn under a limit: the watch of the limit asked for it, it has not had
/// one, and it is work of the run, not work that nothing may come to need.
fn turns_again(state: u8) -> bool {
    state & IN_JOB != 0 && state & JOB_ASKED != 0 && state & (JOB_TURN | JOB_SPARE) == 0
}

// ----- work that nothing may come to need -----

/// Pieces of work in progress that nothing may come to need (see [`spare`]).
static SPARE: AtomicUsize = AtomicUsize::new(0);

/// How long no function is asked to give up while work that nothing may come to need is in
/// progress, from when it was to stop: what a stop takes (such work looks at its clock at
/// each step of a path and in the loops of its longest work, and ends there), with room.
/// No longer: work that does not stop in that time looks at nothing at present, and the
/// functions in progress are not left to take memory while it is waited for (issue #256).
const SPARE_MS: u64 = 200;

/// A piece of work that nothing may come to need is in progress until the value returned
/// is dropped: a check of constant time made ahead of its round, while no round waits for
/// it (`verify::ct_ahead`).
///
/// What nothing may come to need goes first.  Such work stops by itself once memory is
/// short ([`spare_stops`]), which frees what it holds, and the watch of a limit asks no
/// function to give up while some is in progress and has had less than [`SPARE_MS`] to
/// stop (`spare_first`).  Without that, a function the run needs was asked while a check
/// that nothing needed went on beside it, or that check was itself asked as a function,
/// ended `out of memory`, and had a second turn before which the others are asked.
pub(crate) fn spare() -> Spare {
    Spare::counted(&SPARE)
}

/// See [`spare`]: counted in `.0` until it is dropped.
pub(crate) struct Spare(&'static AtomicUsize);

impl Spare {
    fn counted(count: &'static AtomicUsize) -> Spare {
        count.fetch_add(1, SeqCst);
        Spare(count)
    }
}

impl Drop for Spare {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

/// The job of this thread ([`job`]) is work that nothing may come to need (see [`spare`]):
/// given up for memory, it has no second turn ([`second_turn`]).
pub(crate) fn spare_job() {
    JOB.with(|j| {
        if j.get() & IN_JOB != 0 {
            j.set(j.get() | JOB_SPARE);
        }
    });
}

/// Whether work that nothing may come to need is to stop, and none to start: the memory in
/// use is above the first mark of a limit ([`short`]), or an allocation failed and the run
/// goes on in its reserve or waits for memory (the module's description, steps 1 and 2).
/// In both cases this is so before any function is asked to give up: the first mark is
/// below the one at which the watch asks, and the reserve is released before an allocation
/// waits.  A few loads, for a thread that makes such work to look at with its clock.
pub(crate) fn spare_stops() -> bool {
    short_now() || WAITERS.load(Relaxed) != 0 || (MODE.load(Relaxed) != 0 && !FIRST_PART.there())
}

/// Whether the watch of a limit asks no function to give up yet: work that nothing may come
/// to need was in progress when the memory in use was seen above the first mark, `since`
/// (by [`now_ms`]; 0: there is none, or the memory in use is below the mark), is still, and
/// that is less than [`SPARE_MS`] before `now`.
fn spare_first(since: u64, now: u64) -> bool {
    since != 0 && now.saturating_sub(since) < SPARE_MS
}

/// How many functions were given up for memory in this process so far.
pub fn functions_given_up() -> usize {
    GIVEN_UP.load(Relaxed)
}

/// Record a completed second turn. Claiming the turn alone is insufficient
/// because the run deadline can still prevent it from starting.
pub(crate) fn retry_finished() {
    RETRIED.fetch_add(1, Relaxed);
}

/// How many of the attempts counted by [`functions_given_up`] produced a
/// result on retry. The result may still be bounded by other limits.
pub fn completed_memory_retries() -> usize {
    RETRIED.load(Relaxed)
}

/// Ask for a function's verification to be given up, as an allocation that has no memory
/// does (for a program that watches its own memory, and for tests): the function in
/// progress that holds the most memory gives up at its next term, whatever it holds; if
/// none is in progress, the first that builds a term then.
pub fn ask() {
    // (What an allocation that failed before found is not why this is asked.)
    REFUSED.store(0, Relaxed);
    OPEN.store(true, SeqCst);
    PRESSED.store(true, SeqCst);
}

/// For the tests of the executable (`CVERIF_TEST_ALLOC_FAIL`): the next allocation of at
/// least `bytes` bytes made through [`Reserve`] by a thread that verifies a function fails,
/// once, as if the system had no memory for it.  (Tried again it is served, and the first
/// part of the reserve is released for it: no function is given up for an allocation that
/// the reserve serves, see the module's description.)
#[doc(hidden)]
pub fn fail_one_allocation_of(bytes: usize) {
    MODE.store(bytes.saturating_add(2).min(STARVING - 1), Relaxed);
}

/// For tests ([`starve_from_term`]): the terms still to build, by threads that verify a
/// function, before their allocations fail (0: no such test).
static STARVE_AT: AtomicUsize = AtomicUsize::new(0);

/// For the tests of the executable (the second field of `CVERIF_TEST_STARVE`): the first
/// part of the reserve, once released, is not set aside again, as where neither the system
/// nor the heap has the room for it after a function was given up.
#[doc(hidden)]
pub fn lose_the_reserve() {
    TEST_NO_FIRST.store(true, Relaxed);
}

/// For the tests of the executable (`CVERIF_TEST_STARVE`): from the `term`-th new term
/// built from now on, counting those of every thread that verifies a function, every
/// allocation made through [`Reserve`] by such a thread fails, also when it is tried again,
/// as where the system has no memory at all and none comes back: the threads that verify
/// functions all come to wait in a failed allocation, at once.  The one that gives up is
/// served from the last part of the reserve alone, to its next term and as it unwinds (see
/// `Reserve::failed`).  It lasts until a function has been given up.  `term` 0 ends it.
#[doc(hidden)]
pub fn starve_from_term(term: usize) {
    if term == 0 {
        let _ = MODE.compare_exchange(STARVING, READY, Relaxed, Relaxed);
    }
    STARVE_AT.store(term, SeqCst);
    PRESSED.store(true, SeqCst);
    if term == 0 {
        rest();
    }
}

/// [`answer`] under [`starve_from_term`].
#[cold]
fn starve_at_this_term() {
    let mut left = STARVE_AT.load(SeqCst);
    while left != 0 {
        match STARVE_AT.compare_exchange(left, left - 1, SeqCst, SeqCst) {
            Ok(_) => {
                if left == 1 {
                    MODE.store(STARVING, Relaxed);
                }
                break;
            }
            Err(now) => left = now,
        }
    }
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
    TEST_TERMS.store(every, SeqCst);
    if every == 0 {
        rest();
    }
    if TEST_ASKED.load(Relaxed) {
        JOB.with(|j| j.set(j.get() | JOB_ASKED));
    }
    // (The function had worked for that long: `give_up_after`.)
    std::thread::sleep(std::time::Duration::from_millis(TEST_TURN_MS.load(Relaxed)));
    give_up(SLOT.with(|s| s.get()));
}

/// For tests (`CVERIF_TEST_GIVE_UP` of the executable): the function whose verification
/// builds the `term`-th new term from now, counting those of every thread that verifies a
/// function, is given up there, as it is when memory runs out; then, with `every` not 0,
/// the one that builds every `every`-th term after it.  With `asked`, as the watch of a
/// limit asks: under a limit ([`set_limit`]) the function has its second turn.  `term` 0
/// ends it.  (A term is where a function is given up most of the time, see [`pressed`];
/// with [`count_looks`] every place where it looks is counted, see [`look`].)
#[doc(hidden)]
pub fn give_up_at_term(term: usize, every: usize, asked: bool) {
    TEST_EVERY.store(every, Relaxed);
    TEST_ASKED.store(asked, Relaxed);
    TEST_TERMS.store(term, SeqCst);
    PRESSED.store(true, SeqCst);
    if term == 0 {
        rest();
    }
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

/// For tests ([`count_looks`]): what [`give_up_at_term`] and [`starve_from_term`] count is
/// every look of a function, not only its terms.
static TEST_LOOKS: AtomicBool = AtomicBool::new(false);

/// For tests: [`give_up_at_term`] and [`starve_from_term`] count every place where a
/// function looks whether it is asked to give up (see [`look`]: the steps of its paths,
/// the rounds of the solver's search, the terms it turns into circuits), not only the
/// terms it builds, so that a function is given up at those as well.
#[doc(hidden)]
pub fn count_looks(on: bool) {
    TEST_LOOKS.store(on, Relaxed);
}

/// For tests ([`pause_function`]): the function that goes on without looking; for how long
/// (milliseconds; 0: no such test); the bytes it takes first; and until how many more
/// functions have been given up (0: for the whole time).
static TEST_PAUSE: Mutex<Option<String>> = Mutex::new(None);
static TEST_PAUSE_MS: AtomicU64 = AtomicU64::new(0);
static TEST_PAUSE_HELD: AtomicUsize = AtomicUsize::new(0);
static TEST_PAUSE_UNTIL: AtomicUsize = AtomicUsize::new(0);
/// For tests ([`pause_spare_only`]): the function pauses only where its verification is
/// work that nothing may come to need.
static TEST_PAUSE_SPARE: AtomicBool = AtomicBool::new(false);

/// For the tests of the executable (`CVERIF_TEST_PAUSE=name:ms`, with
/// `CVERIF_TEST_PAUSE_HELD` and `CVERIF_TEST_PAUSE_UNTIL`): at its first look (see
/// [`look`]) the verification of the function `name` takes `held` bytes of memory and goes
/// on for `ms` milliseconds without looking whether it is asked to give up, as one whose
/// work builds no term and makes no step for that long, or that waits for another thread:
/// nothing that is asked of it meanwhile is answered, and what it holds stays held.  It
/// looks again earlier once `given_up` more functions have been given up (0: not earlier),
/// so that a run in which the others are asked in its place does not last the whole time.
/// Once in a run, and said on the standard error.  `ms` 0 ends it.
#[doc(hidden)]
pub fn pause_function(name: &str, ms: u64, held: usize, given_up: usize) {
    *TEST_PAUSE.lock().unwrap_or_else(|e| e.into_inner()) = (ms != 0).then(|| name.to_string());
    TEST_PAUSE_HELD.store(held, SeqCst);
    TEST_PAUSE_UNTIL.store(given_up, SeqCst);
    TEST_PAUSE_MS.store(ms, SeqCst);
    // (Every function looks from now on: that one is to see where it is.)
    PRESSED.store(true, SeqCst);
    if ms == 0 {
        rest();
    }
}

/// For the tests of the executable (`CVERIF_TEST_PAUSE_SPARE`): the function of
/// [`pause_function`] pauses only in a verification of it that is work nothing may come to
/// need ([`spare_job`]: a check of constant time made ahead of its round), not in the
/// first one the run makes of it.  Such work looks at its clock while it is paused, and at
/// nothing else, so the pause ends when it is stopped.
#[doc(hidden)]
pub fn pause_spare_only(on: bool) {
    TEST_PAUSE_SPARE.store(on, SeqCst);
}

/// [`enter`] under [`pause_function`]: whether `name` is the function to pause, here.
#[cold]
fn pauses(name: &str) -> bool {
    if TEST_PAUSE_SPARE.load(SeqCst) && JOB.with(|j| j.get()) & JOB_SPARE == 0 {
        return false;
    }
    TEST_PAUSE.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(name)
}

/// [`answer`] under [`pause_function`], by the function to pause.
#[cold]
fn pause(own: usize) {
    FLAGS[own - 1].fetch_and(!PAUSING, SeqCst);
    // (Once in a run: no function is paused after this one.)
    let ms = TEST_PAUSE_MS.swap(0, SeqCst);
    if ms == 0 {
        return;
    }
    let until = TEST_PAUSE_UNTIL.load(SeqCst);
    // A test block can by itself close the admission gate. Let the
    // requested number of workers enter before allocating it, or the
    // test would wait for a worker it had prevented from starting.
    if let Some(workers) = std::env::var("CVERIF_TEST_PAUSE_WORKERS")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
    {
        let start = std::time::Instant::now();
        while IN_PROGRESS.load(Relaxed) < workers
            && start.elapsed() < std::time::Duration::from_millis(ms)
            && !crate::timing::wall_reached()
        {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    // (Written to, so that it is memory the process has; and counted now, not when the
    // thread next says what it allocated.)
    let block = vec![1u8; TEST_PAUSE_HELD.load(SeqCst)];
    settle();
    eprintln!(
        "cverif: test: a function goes on without looking, holding {} bytes",
        block.len()
    );
    let (start, from) = (std::time::Instant::now(), GIVEN_UP.load(Relaxed));
    // (Not past the deadline of the run, as nothing a function does is.)
    while start.elapsed().as_millis() < ms as u128
        && !crate::timing::wall_reached()
        && (until == 0 || GIVEN_UP.load(Relaxed) - from < until)
    {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    eprintln!(
        "cverif: test: the function looks again after {} ms, {} function(s) given up meanwhile",
        start.elapsed().as_millis(),
        GIVEN_UP.load(Relaxed) - from
    );
    drop(block);
    settle();
    rest();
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
/// The watch of the limit has looked at the memory in use (see `short_now`).
static LOOKED: AtomicBool = AtomicBool::new(false);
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
/// as it unwinds shows before the next is asked.  (And at most, while the memory in use is
/// above the mark: the next is asked then whether or not the last one has given up.)
const ASK_MS: u64 = 100;
/// How long the function that has its second turn is spared while another one that the
/// watch asked has not given up, or has not freed what it held (see `next_asked`).
const PATIENCE_MS: u64 = 1000;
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
/// made through [`Reserve`] ([`live_bytes`]) and, on Linux, its anonymous memory, resident
/// and swapped out (`RssAnon` and `VmSwap` in `/proc/self/status`), which also has what the
/// allocator below keeps and the stacks.  A thread started here (once) looks at both every
/// few milliseconds, and
///
/// * above three quarters of the limit (see `marks`), no function's verification starts
///   while another is in progress ([`admit`]): the run goes on with less at once, down to
///   one.  The source files are read fewer at once so as to stay below that mark
///   ([`admit_reading`]);
/// * above seven eighths, a function's verification is given up, as when an allocation
///   fails (the module's description): the one that holds the most memory, if that is at
///   least an eighth of the margin (4 MB or more; less with more than eight functions in
///   progress, see `least_held`), then every tenth of a second the one that holds the most
///   of those not asked yet, for as long as the memory in use stays above the mark,
///   whether or not those asked before have given up (see `press_next`).  A function given
///   up so is verified once more by the worker that has it, after those given up before
///   it, and is then the last one asked (see `second_turn` and `next_asked`): it ends `out
///   of memory` only if the limit is too small for it beside what the other functions in
///   progress hold once each of them that holds enough to be asked has been;
/// * with glibc (`malloc_trim`) and with the heap of the `musl` targets, memory the
///   allocator holds free is given back to the system when the memory in use is above the
///   first mark and well above what is allocated.
///
/// Nothing is promised: the memory in use between two looks, what a single function or the
/// reading of a single source file needs before it can be stopped (the reading of the
/// sources cannot be given up at all; a function is stopped where it looks, see [`look`]),
/// and with another allocator than [`Reserve`] the whole of it, are not held back.  Whether
/// the limit holds on a given run is for the documentation of the command
/// (`docs/limits.md`) to qualify and for the run to show: when the memory in use passes
/// the limit, the run says so on the standard error with what holds it (`say_over`).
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

fn capacity(budget: usize, limit: usize, used: usize) -> usize {
    if budget == 0 {
        return usize::MAX;
    }
    let mut workers = budget.saturating_sub(used) / PROOF_GROWTH;
    if limit != 0 {
        // Leave the margin for work already running. Starting a batch that
        // fits only above the second mark can make the watch stop a proof
        // before the allocator returns the memory its peers have freed.
        let high = marks(limit).1;
        // A small limit can be less than one large proof's allowance.
        // Leave room for several smaller proofs to run together there.
        let growth = (high / 8).clamp(1, PROOF_GROWTH);
        workers = workers.min(high.saturating_sub(used) / growth);
    }
    workers.max(1)
}

/// The worker pool checks this under its lock before starting a job.
/// Deadline shares and progress events also sample it during a run.
pub(crate) fn parallel_capacity() -> usize {
    capacity(
        PARALLEL_BUDGET.load(Relaxed),
        limit(),
        USED.load(Relaxed).max(live_bytes()),
    )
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
/// in allocations or, on Linux, its anonymous memory, resident and swapped out, if that is
/// more.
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

/// Whether the memory in use was above the first mark of the limit when its watch last
/// looked (see [`set_limit`]): nothing new starts then while something is in progress.
/// False without a limit.
pub fn short() -> bool {
    short_now()
}

/// [`short`].  Before the watch has looked for the first time, which is some milliseconds
/// after the limit is set, the memory in use is looked at here: a run that has read its
/// sources in less time than that, and holds more than the mark with them, starts its
/// first functions one at a time as well.
fn short_now() -> bool {
    let limit = LIMIT.load(Relaxed);
    if limit == 0 {
        return false;
    }
    if !LOOKED.load(Relaxed) {
        OVER.store(in_use() > marks(limit).0, Relaxed);
    }
    OVER.load(Relaxed)
}

/// How often the watch of the limit asked for a function's verification to be given up.
pub fn times_asked() -> usize {
    ASKED.load(Relaxed)
}

fn watch_limit() {
    let (mut trimmed, mut trim_ms, mut asked) = (0u64, 0u64, 0u64);
    let (mut said, mut said_at) = (0usize, 0u64);
    // (Since when work that nothing may come to need is in progress with the memory in use
    // above the first mark: see `spare_first`.)
    let mut spare_since = 0u64;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(WATCH_MS));
        let limit = LIMIT.load(Relaxed);
        let budget = PARALLEL_BUDGET.load(Relaxed);
        if limit == 0 && WATCHED_COUNT.load(SeqCst) != 0 {
            // (No limit any more: nothing is asked.)
            withdraw();
        }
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
        // (Not too often between the marks; above the second, before every request.  Nor
        // for most of the watch's time, where it takes long: the watch sees nothing while
        // the allocator gives memory back.)
        let now = now_ms();
        let apart = (if used > high { ASK_MS / 2 } else { 500 }).max(4 * trim_ms);
        let pressure = used > gate && used.saturating_sub(live) > limit / 32;
        let idle_pages = budget != 0 && used > budget / 2 && used.saturating_sub(live) > budget / 8;
        if (pressure || idle_pages) && now.saturating_sub(trimmed) >= apart && trim() {
            trimmed = now_ms();
            trim_ms = trimmed.saturating_sub(now);
            used = in_use();
        }
        USED.store(used, Relaxed);
        if limit == 0 {
            continue;
        }
        PEAK_USED.fetch_max(used, Relaxed);
        OVER.store(used > gate, Relaxed);
        LOOKED.store(true, Relaxed);
        // (From here on work that nothing may come to need stops: see `spare_stops`.)
        if used <= gate || SPARE.load(SeqCst) == 0 {
            spare_since = 0;
        } else if spare_since == 0 {
            spare_since = now.max(1);
        }
        // (Said where the run has not held the limit, with what holds the memory; and again
        // for each quarter of the limit it goes further, a second apart at least.)
        if used > limit && used > said.saturating_add(limit / 4) && (said_at == 0 || now - said_at >= 1000) {
            (said, said_at) = (used, now.max(1));
            say_over(limit, used);
        }
        if used <= high {
            // (Below the second mark again: what was asked and not answered is asked no more.)
            if WATCHED_COUNT.load(SeqCst) != 0 {
                withdraw();
            }
            continue;
        }
        // What nothing may come to need goes first: it is stopping, and no function is
        // asked until it has stopped or has had the time to (see `spare`).
        if spare_first(spare_since, now_ms()) {
            continue;
        }
        // One more function is asked, that far after the last one: what that one frees as
        // it unwinds shows first.  Whether or not it has given up: one that has not looks
        // at nothing at present (or its thread waits for another, or for the processor),
        // and waiting for it left every other function in progress to take memory for as
        // long as that lasted, without a bound (issue #256: a run reached three times its
        // limit and more).  It stays asked, and gives up when it looks, unless the memory
        // in use is below the mark again by then.  Above the limit itself the function in
        // its second turn is not spared for one that does not answer (see `next_asked`).
        let now = now_ms();
        if now.saturating_sub(asked) >= ASK_MS && press_next(limit - high, now, used <= limit) {
            asked = now;
            ASKED.fetch_add(1, Relaxed);
        }
    }
}

/// The memory in use, `used`, is over the limit `limit`: say so on the standard error, and
/// what holds it, as far as the run knows: what is allocated, what of the process is
/// resident and swapped out, what the verification of each function in progress holds (the
/// largest first; and whether the watch has asked it to give up and it has not yet), and
/// what is held by none of them.  (On the watch's thread, which may allocate: nothing
/// failed.)
#[cold]
fn say_over(limit: usize, used: usize) {
    use std::fmt::Write;
    const MOST_NAMED: usize = 24;
    let live = live_bytes();
    let (resident, swapped) = os::resident_and_swapped();
    let now = now_ms();
    let mut held: Vec<(usize, String, Option<u64>)> = Vec::new();
    for (i, slot) in SLOTS.iter().enumerate() {
        let Ok(s) = slot.try_lock() else { continue };
        if s.len != 0 {
            let asked = FLAGS[i].load(Relaxed) & WATCHED != 0;
            held.push((
                HELD[i].load(Relaxed).max(0) as usize,
                String::from_utf8_lossy(&s.name[..s.len]).into_owned(),
                asked.then(|| now.saturating_sub(ASKED_AT[i].load(Relaxed))),
            ));
        }
    }
    held.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let by_functions: usize = held.iter().map(|h| h.0).sum();
    let mut text = format!(
        "cverif: warning: the memory in use is over the limit of the run: {} MB of {} MB ({} MB allocated",
        used >> 20,
        limit >> 20,
        live >> 20
    );
    if resident != 0 || swapped != 0 {
        let _ = write!(
            text,
            "; {} MB resident, {} MB swapped out",
            resident >> 20,
            swapped >> 20
        );
    }
    text.push_str("). ");
    if held.is_empty() {
        text.push_str("No function is being verified");
    } else {
        text.push_str("The functions being verified hold: ");
        for (k, (bytes, name, asked)) in held.iter().take(MOST_NAMED).enumerate() {
            let _ = write!(text, "{}{name} {} MB", if k == 0 { "" } else { ", " }, bytes >> 20);
            if let Some(ms) = asked {
                let _ = write!(text, " (asked to give up {ms} ms ago)");
            }
        }
        if held.len() > MOST_NAMED {
            let _ = write!(text, ", and {} more", held.len() - MOST_NAMED);
        }
    }
    let _ = write!(
        text,
        "; {} MB allocated are held by none of them (the program, the results so far, work that is not the \
         verification of a function)",
        live.saturating_sub(by_functions) >> 20
    );
    eprintln!("{text}");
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
            // (One always goes on: the one that finds nothing in progress, and takes that
            // place as it finds it, so that of two that look in the same instant one
            // starts and not both.)
            if IN_PROGRESS.compare_exchange(0, 1, Relaxed, Relaxed).is_ok() {
                return Admitted;
            }
            // (Nor past the deadline of the run, for the function this thread verifies:
            // what is let start then ends at its first look at the clock.)
            if crate::timing::wall_reached() {
                break;
            }
            if !short_now() {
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
    /// The anonymous memory of the process, resident and swapped out (0 if it cannot be
    /// read).
    pub(super) fn resident() -> usize {
        let (resident, swapped) = resident_and_swapped();
        resident.saturating_add(swapped)
    }

    /// The resident anonymous memory of the process, and what of its anonymous memory is
    /// swapped out (`RssAnon` and `VmSwap` of `/proc/self/status`; 0 for what cannot be
    /// read).  Read without allocating.
    ///
    /// Both count: a page swapped out is memory the process uses as much as one that is
    /// resident, and a process that the system swaps out has less and less resident the
    /// more it takes (issue #256: 10 GB of a process three times over its limit were
    /// swapped out).
    pub(super) fn resident_and_swapped() -> (usize, usize) {
        use std::io::Read;
        let mut buf = [0u8; 4096];
        let Ok(mut f) = std::fs::File::open("/proc/self/status") else {
            return (0, 0);
        };
        let mut n = 0;
        while n < buf.len() {
            match f.read(&mut buf[n..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => n += k,
            }
        }
        // (What does not fit the array is past both fields.)
        std::str::from_utf8(&buf[..n]).map_or((0, 0), status_fields)
    }

    /// `RssAnon` and `VmSwap` of the text of `/proc/self/status`, in bytes.
    pub(super) fn status_fields(text: &str) -> (usize, usize) {
        let bytes = |key: &str| field(text, key).map_or(0, |kb| kb.saturating_mul(1024));
        (bytes("RssAnon:"), bytes("VmSwap:"))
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

    pub(super) fn resident_and_swapped() -> (usize, usize) {
        (0, 0)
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
/// For each slot, the most `HELD` was for the function in it.
static MOST: [AtomicIsize; SLOT_COUNT] = [const { AtomicIsize::new(0) }; SLOT_COUNT];
/// How many functions the watch of the limit asks to give up at present (their slots have
/// `WATCHED`: see `press_next`; a failed allocation asks with `CHOSEN`, see [`answer`]).
static WATCHED_COUNT: AtomicUsize = AtomicUsize::new(0);
/// For each slot, when the watch asked its function and, once that one has given up, since
/// when it unwinds ([`now_ms`]).
static ASKED_AT: [AtomicU64; SLOT_COUNT] = [const { AtomicU64::new(0) }; SLOT_COUNT];
/// The longest a function that the watch asked went on before it gave up, or ended, or
/// was asked no more (milliseconds).
static SLOWEST_MS: AtomicU64 = AtomicU64::new(0);
/// For each slot, how many times a function was entered in it or left it: odd while one is
/// in progress there (see `token`).
static TURNS: [AtomicUsize; SLOT_COUNT] = [const { AtomicUsize::new(0) }; SLOT_COUNT];
/// For each slot, the bytes of the allocation its thread waits for in `Reserve::failed`
/// (0: it does not wait there).
static WANTS: [AtomicUsize; SLOT_COUNT] = [const { AtomicUsize::new(0) }; SLOT_COUNT];
/// For each slot, what is noted of its function while allocations fail (see `Candidate`):
/// it is `STUCK`; it was `PASSED` over, having not answered in time; it has `ANSWERED` and
/// not unwound yet (see `give_up`).  And under a limit: the watch asks it to give up
/// (`WATCHED`, see `press_next`).  For tests: it is to go on for a while without looking
/// (`PAUSING`, see [`pause_function`]).
static FLAGS: [AtomicU8; SLOT_COUNT] = [const { AtomicU8::new(0) }; SLOT_COUNT];
const STUCK: u8 = 1;
const PASSED: u8 = 2;
const ANSWERED: u8 = 4;
const WATCHED: u8 = 8;
const PAUSING: u8 = 16;

/// A function in progress, as the watch of a limit sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Watched {
    /// Its slot, plus one, and the turn of that slot (see `token`).
    slot: usize,
    turn: usize,
    /// The bytes its verification holds (see `HELD`).
    held: isize,
    /// The watch asks it to give up, and it has not yet.
    asked: bool,
    /// It has given up and is unwinding: what it holds is being freed.
    unwinding: bool,
    /// How long ago the watch asked it or, if it is unwinding, it gave up (milliseconds).
    ago: u64,
    /// It has its second turn (see [`second_turn`]): asked after the others.
    later: bool,
}

/// The functions in progress, as `next_asked` takes them.  Allocates nothing.
fn watched(now: u64) -> impl Iterator<Item = Watched> {
    let protected = PROTECTED.load(Relaxed);
    (0..SLOT_COUNT).filter_map(move |i| {
        // (As `in_progress` reads a slot.)
        let turn = TURNS[i].load(SeqCst);
        if turn & 1 == 0 {
            return None;
        }
        let flags = FLAGS[i].load(SeqCst);
        let w = Watched {
            slot: i + 1,
            turn,
            held: HELD[i].load(Relaxed),
            asked: flags & WATCHED != 0,
            unwinding: flags & ANSWERED != 0,
            ago: now.saturating_sub(ASKED_AT[i].load(Relaxed)),
            later: i + 1 == protected,
        };
        (TURNS[i].load(SeqCst) == turn).then_some(w)
    })
}

/// The least a function must hold for the watch to ask it, under a limit whose second mark
/// is `margin` below it, with `in_progress` functions in progress: an eighth of the margin,
/// and less where more than eight are in progress, so that those which are never asked hold
/// less than the margin together.  (Giving up one that holds less frees nothing to speak
/// of: where the memory in use is what the program itself takes, or what the allocator
/// cannot give back, the functions that need little are verified all the same.)
fn least_held(margin: usize, in_progress: usize) -> usize {
    margin / in_progress.max(8)
}

/// Who the watch of a limit asks next to give up, of the functions in progress `all`: the
/// one that holds the most memory of those that hold `least` bytes or more and are not
/// asked yet (nor unwinding: what such a one holds is being freed); of two that hold as
/// much, the first; None: no one.
///
/// The function that has its second turn is the last one asked (see [`second_turn`]):
/// only where no other one can be, and none that was asked less than [`PATIENCE_MS`] ago
/// has still to free what it held (it is unwinding) or, if `patient`, to give up.  It is
/// asked then, whatever else is in progress: a function that holds less than `least` is
/// never asked, and one that does not answer (its work looks at nothing at present, or it
/// waits for another thread) frees nothing, while the function in its second turn went on
/// taking memory past the limit for as long as either was in progress (issue #256).
/// `patient` is for the memory in use between the second mark and the limit, which is
/// what the margin is for; above the limit a function that has not answered is not waited
/// for at all.
fn next_asked(all: impl Iterator<Item = Watched>, least: usize, patient: bool) -> Option<Watched> {
    let (mut best, mut last, mut awaited) = (None::<Watched>, None, false);
    for w in all {
        if w.held < least as isize {
            continue;
        }
        if w.unwinding {
            awaited |= !w.later && w.ago < PATIENCE_MS;
        } else if w.asked {
            awaited |= patient && !w.later && w.ago < PATIENCE_MS;
        } else if w.later {
            last = Some(w);
        } else if best.is_none_or(|b| w.held > b.held) {
            best = Some(w);
        }
    }
    best.or(last.filter(|_| !awaited))
}

/// Ask one more function in progress to give up (see `next_asked`), under a limit whose
/// second mark is `margin` below it.  Whether one was asked.
fn press_next(margin: usize, now: u64, patient: bool) -> bool {
    let least = least_held(margin, watched(now).count());
    let Some(w) = next_asked(watched(now), least, patient) else {
        return false;
    };
    let i = w.slot - 1;
    ASKED_AT[i].store(now, Relaxed);
    if FLAGS[i].fetch_or(WATCHED, SeqCst) & WATCHED == 0 {
        WATCHED_COUNT.fetch_add(1, SeqCst);
    }
    if TURNS[i].load(SeqCst) != w.turn {
        // (It was over meanwhile, and what it held is free: nothing is asked of the slot,
        // nor of the next function in it.  `Entered::drop` ends the turn first and takes
        // the request back then, so one of the two sees the other.)
        unwatch(w.slot, false);
        return false;
    }
    PRESSED.store(true, SeqCst);
    true
}

/// What the watch asked of the function in the slot `slot` less one is asked no more (it
/// gives up, it is over, or the memory in use is below the mark again), if it was asked.
/// Whether it was.  `timed`: how long the function went on since it was asked counts for
/// [`slowest_answer_ms`].
fn unwatch(slot: usize, timed: bool) -> bool {
    let was = FLAGS[slot - 1].fetch_and(!WATCHED, SeqCst) & WATCHED != 0;
    if was {
        WATCHED_COUNT.fetch_sub(1, SeqCst);
        if timed {
            let took = now_ms().saturating_sub(ASKED_AT[slot - 1].load(Relaxed));
            SLOWEST_MS.fetch_max(took, Relaxed);
        }
    }
    was
}

/// The memory in use is below the second mark again: no function is asked any more.
fn withdraw() {
    for slot in 1..=SLOT_COUNT {
        if FLAGS[slot - 1].load(SeqCst) & WATCHED != 0 {
            unwatch(slot, true);
        }
    }
    rest();
}

/// The longest a function that the watch of the limit asked to give up went on before it
/// did (or ended, or was asked no more because memory was free again), in milliseconds: a
/// function looks as it builds a term, at each step of a path and at each conflict of the
/// solver, so more than some tens of milliseconds says that it was in work that does none
/// of these, during which the limit could not hold it back.
pub fn slowest_answer_ms() -> u64 {
    SLOWEST_MS.load(Relaxed)
}

/// What the verification of each function in progress holds: its name (as far as it is
/// kept: 96 bytes) and the bytes its thread allocated less those it freed since the
/// function was entered, the one that holds the most first.  For what is said of the memory
/// of a run (the progress log, the warning when a limit is passed): it allocates, so it is
/// not for where an allocation failed.
pub fn held_by_functions() -> Vec<(String, usize)> {
    let mut all = Vec::new();
    for (i, slot) in SLOTS.iter().enumerate() {
        let Ok(s) = slot.try_lock() else { continue };
        if s.len != 0 {
            let name = String::from_utf8_lossy(&s.name[..s.len]).into_owned();
            all.push((name, HELD[i].load(Relaxed).max(0) as usize));
        }
    }
    all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    all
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
        MOST[i].store(0, Relaxed);
        WANTS[i].store(0, SeqCst);
        // (What the watch asked of a function that was in the slot is not asked of this one.)
        if FLAGS[i].swap(0, SeqCst) & WATCHED != 0 {
            WATCHED_COUNT.fetch_sub(1, SeqCst);
        }
        if TEST_PAUSE_MS.load(Relaxed) != 0 && pauses(name) {
            FLAGS[i].fetch_or(PAUSING, SeqCst);
        }
        TURNS[i].fetch_add(1, SeqCst);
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
            // (A request for this function has no one to answer it any more; what it held
            // is freed as it ends, which is what it was asked for.  The turn ends first, and
            // the request is taken back then: see `choose` and `press_next`.)
            let was = token(self.slot);
            TURNS[self.slot - 1].fetch_add(1, SeqCst);
            let watched = unwatch(self.slot, true);
            let chosen = CHOSEN.compare_exchange(was, 0, SeqCst, SeqCst).is_ok();
            if watched || chosen {
                rest();
            }
            over(self.slot);
            let most = MOST[self.slot - 1].load(Relaxed);
            let _ = MOST_HERE.try_with(|m| m.set(m.get().max(most)));
            let _ = PROTECTED.compare_exchange(self.slot, 0, Relaxed, Relaxed);
            SLOTS[self.slot - 1].lock().unwrap_or_else(|e| e.into_inner()).len = 0;
            SLOT.with(|c| c.set(self.outer));
            // The reserve, if a part of it was released and could not be set aside since:
            // there may be room now.  (Not at the end of each of many small functions.)
            if MODE.load(Relaxed) != 0 && !FIRST_PART.there() {
                let (last, now) = (RESTORED_AT.load(Relaxed), now_ms());
                if now.saturating_sub(last) >= 20 && RESTORED_AT.compare_exchange(last, now, Relaxed, Relaxed).is_ok() {
                    restore();
                }
            }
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
    use std::alloc::Layout;
    use std::sync::atomic::Ordering::{Relaxed, SeqCst};

    /// What nothing may come to need goes first.  The watch of a limit asks no function to
    /// give up while such work is in progress and was told to stop less than `SPARE_MS`
    /// ago; where there is none, or it did not stop in that time (it looks at nothing),
    /// the functions are asked as they always were: none is waited for without a bound.
    #[test]
    fn no_function_is_asked_while_work_nothing_needs_has_the_time_to_stop() {
        use super::{SPARE_MS, spare_first};
        // (No such work in progress above the mark: nothing to wait for.)
        assert!(!spare_first(0, 0) && !spare_first(0, 10_000));
        // Told to stop at 5000: not yet, for as long as a stop may take.
        assert!(spare_first(5000, 5000) && spare_first(5000, 5000 + SPARE_MS - 1));
        assert!(!spare_first(5000, 5000 + SPARE_MS) && !spare_first(5000, 60_000));
        // (A clock read before the mark was taken: not "long ago".)
        assert!(spare_first(5000, 4999));
    }

    /// A function given up because the watch of a limit asked it is verified once more,
    /// once.  Work that nothing may come to need is not: its second turn would take the
    /// memory again, and would be the function asked last.
    #[test]
    fn work_nothing_needs_has_no_second_turn() {
        use super::{IN_JOB, JOB_ASKED, JOB_SPARE, JOB_STOPPED, JOB_TURN, turns_again};
        assert!(turns_again(IN_JOB | JOB_ASKED));
        assert!(turns_again(IN_JOB | JOB_ASKED | JOB_STOPPED));
        assert!(!turns_again(IN_JOB | JOB_ASKED | JOB_SPARE));
        assert!(!turns_again(IN_JOB | JOB_ASKED | JOB_STOPPED | JOB_SPARE));
        // (As before: not in a job, not asked by the watch, a second turn had.)
        assert!(!turns_again(JOB_ASKED) && !turns_again(IN_JOB) && !turns_again(IN_JOB | JOB_STOPPED));
        assert!(!turns_again(IN_JOB | JOB_ASKED | JOB_TURN));
        // The mark is the job's: set in one, gone with it, and not set outside one.
        let state = || super::JOB.with(|j| j.get());
        super::spare_job();
        assert_eq!(state(), 0, "no job on this thread");
        let job = super::job();
        assert!(job.outermost());
        super::spare_job();
        assert_eq!(state(), IN_JOB | JOB_SPARE);
        assert!(!super::second_turn());
        drop(job);
        assert_eq!(state(), 0);
    }

    /// Work that nothing may come to need is counted while it is in progress, on whatever
    /// way it ends.
    #[test]
    fn work_nothing_needs_is_counted_until_it_is_over() {
        use super::Spare;
        // (A count of the test's own: other tests of this process make such work.)
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let (a, b) = (Spare::counted(&COUNT), Spare::counted(&COUNT));
        assert_eq!(COUNT.load(SeqCst), 2);
        drop(a);
        assert_eq!(COUNT.load(SeqCst), 1);
        let unwound = std::panic::catch_unwind(move || {
            let _held = b;
            std::panic::resume_unwind(Box::new(()));
        });
        assert!(unwound.is_err());
        assert_eq!(COUNT.load(SeqCst), 0);
        // (The run's: counted while held.)
        let held = super::spare();
        assert!(super::SPARE.load(SeqCst) >= 1);
        drop(held);
        // Without a limit, with the reserve where it is and no allocation waiting, such
        // work is not to stop.  (The tests run with the system's allocator: no reserve.)
        if super::limit() == 0 && super::MODE.load(Relaxed) == 0 {
            assert!(!super::spare_stops());
        }
    }

    #[test]
    fn worker_budget_leaves_room_for_growth_and_always_admits_one() {
        use super::{PROOF_GROWTH, capacity};
        let budget = 5 * PROOF_GROWTH;
        assert_eq!(capacity(0, 0, budget), usize::MAX);
        assert_eq!(capacity(budget, 0, 0), 5);
        assert_eq!(capacity(budget, 0, PROOF_GROWTH + 1), 3);
        assert_eq!(capacity(budget, 0, budget), 1);
        assert_eq!(capacity(budget, 0, usize::MAX), 1);
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn parallel_proofs_leave_the_margin_below_the_memory_limit() {
        use super::capacity;
        let budget = 8192 << 20;
        let used = 4563 << 20;
        // Nine workers each adding 384 MiB would pass the second mark
        // (7168 MiB), although the run would still fit in the budget.
        assert_eq!(capacity(budget, budget, used), 6);
        assert_eq!(capacity(budget, budget, 7168 << 20), 1);
        assert_eq!(capacity(budget, budget, usize::MAX), 1);
        assert_eq!(capacity(budget, 2 * budget, used), 9);
        assert_eq!(capacity(budget, 0, used), 9);
        assert_eq!(capacity(0, budget, used), usize::MAX);
        assert_eq!(capacity(0, 0, used), usize::MAX);
    }

    #[test]
    fn small_limits_allow_small_proofs_to_share_the_room_left() {
        use super::{PROOF_GROWTH, capacity, marks};
        let budget = 8 * PROOF_GROWTH;
        let limit = 100 << 20;
        let (gate, high) = marks(limit);
        assert_eq!(capacity(budget, limit, 0), 8);
        assert_eq!(capacity(budget, limit, high / 2), 4);
        assert_eq!(capacity(budget, limit, gate), 3);
        assert_eq!(capacity(budget, limit, high), 1);
        assert_eq!(capacity(budget, limit, usize::MAX), 1);
        // A smaller scheduling budget still applies independently.
        assert_eq!(capacity(2 * PROOF_GROWTH, limit, 0), 2);
        assert_eq!(capacity(budget, 1, 0), 1);
        assert_eq!(capacity(budget, 1, 1), 1);
    }

    #[test]
    fn the_words_say_the_result_is_of_the_run() {
        assert!(STOPPED.starts_with("out of memory"));
        assert!(crate::timing::of_the_run(STOPPED));
        // (No allocation failed for the mappings in the tests of this library.)
        assert_eq!(super::stopped_detail(), STOPPED);
    }

    /// Who gives up for an allocation that waits (`choice`): the function that holds the
    /// most, and one that waits itself only where the last part of the reserve gets it
    /// out of its allocation.
    #[test]
    fn the_function_that_holds_the_most_gives_up() {
        use super::{Candidate, choice};
        let running = |token: usize, held: isize| Candidate {
            token,
            held,
            wants: 0,
            stuck: false,
            later: false,
        };
        let waiting = |token, held, wants| Candidate {
            wants,
            ..running(token, held)
        };
        let pick = |all: &[Candidate], last: usize| choice(all.iter().copied(), last).map(|c| c.token);
        assert_eq!(pick(&[], 1 << 20), None, "no function in progress");
        // The one that holds the most, wherever it is among them; of two, the first.
        assert_eq!(pick(&[running(1, 10), running(2, 30), running(3, 20)], 0), Some(2));
        assert_eq!(pick(&[running(1, 30), running(2, 10)], 0), Some(1));
        assert_eq!(pick(&[running(4, 8), running(5, 8)], 0), Some(4));
        // Whatever it holds: the allocation waits, and nothing else frees memory.
        assert_eq!(pick(&[running(7, 0)], 0), Some(7));
        // Not one that has just started, while another holds something (issue #241: every
        // function started after one was given up was given up at its first term).
        assert_eq!(pick(&[running(1, 0), running(2, 0), running(3, 5 << 20)], 0), Some(3));
        assert_eq!(pick(&[running(1, 0), running(2, 1)], 0), Some(2));
        // One that waits in a failed allocation: only if the last part serves what it
        // waits for.  It is not passed over for the others because it waits.
        assert_eq!(pick(&[waiting(1, 50, 4096), running(2, 10)], 4096), Some(1));
        assert_eq!(pick(&[waiting(1, 50, 4097), running(2, 10)], 4096), Some(2));
        assert_eq!(pick(&[waiting(1, 50, 4096), running(2, 10)], 0), Some(2));
        // Every function in progress waits (they ran out of memory together): the one
        // that holds the most of those that can be served; without the last part, no one.
        let all = [
            waiting(1, 20, 100),
            waiting(2, 40, 100),
            waiting(3, 30, 100),
            waiting(4, 60, 1 << 30),
        ];
        assert_eq!(pick(&all, 1 << 20), Some(2));
        assert_eq!(pick(&all, 99), None);
        assert_eq!(pick(&all, 0), None);
        // Never one that the last part could not serve.
        let stuck = Candidate {
            stuck: true,
            ..waiting(2, 40, 100)
        };
        assert_eq!(pick(&[waiting(1, 20, 100), stuck], 1 << 20), Some(1));
        assert_eq!(pick(&[stuck], 1 << 20), None);
        // One that is asked after the others: only where there is no other that can.
        let later = Candidate {
            later: true,
            ..running(1, 90)
        };
        assert_eq!(pick(&[later, running(2, 1)], 0), Some(2));
        assert_eq!(pick(&[later], 0), Some(1));
        assert_eq!(pick(&[later, waiting(2, 5, 100)], 0), Some(1));
        assert_eq!(pick(&[later, waiting(2, 5, 100)], 100), Some(2));
    }

    /// A request names a function by its slot and the turn of that slot (`token`): the
    /// next function in the slot is another one, and no function is none.
    #[test]
    fn a_request_is_made_of_one_function_not_of_its_slot() {
        use super::{SLOT_COUNT, slot_of, token, token_of};
        assert_eq!((token(0), slot_of(0)), (0, 0));
        for slot in [1, 2, SLOT_COUNT] {
            let mut seen = Vec::new();
            for turn in [1, 3, 5, 1001] {
                let t = token_of(slot, turn);
                assert_ne!(t, 0);
                assert_eq!(slot_of(t), slot, "turn {turn}");
                assert!(!seen.contains(&t), "turn {turn}");
                seen.push(t);
            }
            assert_ne!(token_of(slot, 1), token_of(slot % SLOT_COUNT + 1, 1));
        }
    }

    /// Who the watch of a limit asks next (`next_asked`): the function that holds the most
    /// of those not asked yet, one after the other whether or not those asked have given
    /// up, and the one that has its second turn when no other can be asked (#256: the
    /// watch waited for the one function it had asked, however long that went on, and never
    /// asked the function in its second turn while another was in progress).
    #[test]
    fn the_watch_asks_the_next_function_when_one_does_not_answer() {
        use super::{PATIENCE_MS, Watched, next_asked};
        let running = |slot: usize, held: isize| Watched {
            slot,
            turn: 1,
            held,
            asked: false,
            unwinding: false,
            ago: u64::MAX,
            later: false,
        };
        let asked = |slot, held, ago| Watched {
            asked: true,
            ago,
            ..running(slot, held)
        };
        let unwinding = |slot, held, ago| Watched {
            unwinding: true,
            ago,
            ..running(slot, held)
        };
        let later = |slot, held| Watched {
            later: true,
            ..running(slot, held)
        };
        let pick = |all: &[Watched], least: usize| next_asked(all.iter().copied(), least, true).map(|w| w.slot);
        // (Above the limit itself: see below.)
        let over = |all: &[Watched], least: usize| next_asked(all.iter().copied(), least, false).map(|w| w.slot);
        assert_eq!(pick(&[], 0), None, "no function in progress");
        // The one that holds the most, wherever it is among them; of two, the first.
        assert_eq!(pick(&[running(1, 10), running(2, 30), running(3, 20)], 5), Some(2));
        assert_eq!(pick(&[running(4, 8), running(5, 8)], 5), Some(4));
        // Not one that holds less than the least: giving it up frees nothing.
        assert_eq!(pick(&[running(1, 4), running(2, 3)], 5), None);
        assert_eq!(pick(&[running(1, 4), running(2, 5)], 5), Some(2));
        // One that was asked and has not given up is not waited for: the next is asked,
        // whatever the first holds and however long ago it was asked.  (It was the only
        // one asked, for as long as it went on.)
        for ago in [0, 49, 50, PATIENCE_MS, 1 << 40] {
            let deaf = asked(2, 300, ago);
            assert_eq!(pick(&[running(1, 10), deaf, running(3, 20)], 5), Some(3), "{ago} ms");
            assert_eq!(pick(&[asked(1, 10, ago), deaf, running(3, 20)], 5), Some(3), "{ago} ms");
            assert_eq!(pick(&[asked(1, 10, ago), deaf, asked(3, 20, ago)], 5), None, "{ago} ms");
            // Nor is one that unwinds asked again: what it holds is being freed.
            assert_eq!(pick(&[unwinding(1, 100, ago), running(3, 20)], 5), Some(3), "{ago} ms");
            assert_eq!(pick(&[unwinding(1, 100, ago)], 5), None, "{ago} ms");
        }
        // The function that has its second turn is the last one asked: not while another
        // can be, whatever each holds.
        assert_eq!(pick(&[later(1, 900), running(2, 10)], 5), Some(2));
        assert_eq!(pick(&[running(2, 10), later(1, 900)], 5), Some(2));
        // It is asked when it is alone (as it always was) ...
        assert_eq!(pick(&[later(1, 900)], 5), Some(1));
        assert_eq!(pick(&[later(1, 4)], 5), None, "it holds nothing to speak of");
        // ... and when the others hold too little to be asked: it was never asked while
        // one of them was in progress, and took memory without a bound for that long.
        assert_eq!(pick(&[later(1, 900), running(2, 4), running(3, 1)], 5), Some(1));
        // While another one that was asked a moment ago has still to give up, or to free
        // what it held, the function in its second turn is spared ...
        for ago in [0, 1, PATIENCE_MS - 1] {
            assert_eq!(pick(&[later(1, 900), asked(2, 10, ago)], 5), None, "{ago} ms");
            assert_eq!(pick(&[later(1, 900), unwinding(2, 10, ago)], 5), None, "{ago} ms");
            assert_eq!(
                pick(&[asked(2, 10, ago), later(1, 900), running(3, 2)], 5),
                None,
                "{ago} ms"
            );
        }
        // ... but not for longer: one that does not answer frees nothing, and the memory
        // in use stays above the mark while the function in its second turn takes more.
        for ago in [PATIENCE_MS, PATIENCE_MS + 1, 1 << 40] {
            assert_eq!(pick(&[later(1, 900), asked(2, 10, ago)], 5), Some(1), "{ago} ms");
            assert_eq!(pick(&[later(1, 900), unwinding(2, 10, ago)], 5), Some(1), "{ago} ms");
            // (Of several, each must have had its time.)
            assert_eq!(
                pick(&[later(1, 900), asked(2, 10, ago), asked(3, 10, 0)], 5),
                None,
                "{ago} ms"
            );
        }
        // Above the limit itself, one that has not given up is not waited for at all; one
        // that is unwinding still is, for what it holds is being freed.
        for ago in [0, 1, PATIENCE_MS - 1] {
            assert_eq!(over(&[later(1, 900), asked(2, 10, ago)], 5), Some(1), "{ago} ms");
            assert_eq!(over(&[later(1, 900), unwinding(2, 10, ago)], 5), None, "{ago} ms");
            assert_eq!(
                over(&[later(1, 900), asked(2, 10, ago), running(3, 9)], 5),
                Some(3),
                "{ago} ms"
            );
        }
        assert_eq!(over(&[later(1, 900), unwinding(2, 10, PATIENCE_MS)], 5), Some(1));
        // One that was asked and holds too little now is not what is waited for.
        assert_eq!(pick(&[later(1, 900), asked(2, 4, 0)], 5), Some(1));
        // A function in its second turn that was asked is asked once, as any other.
        let again = Watched {
            later: true,
            ..asked(1, 900, 0)
        };
        assert_eq!(pick(&[again], 5), None);
        assert_eq!(pick(&[again, running(2, 10)], 5), Some(2));
    }

    /// The least a function holds to be asked (`least_held`): an eighth of the margin, and
    /// less with more functions in progress, so that those never asked hold less than the
    /// margin together whatever `-j` (#256: with 18 at once under a limit of 32 GB, they
    /// could hold 9 GB that no request would free, with 4 GB of margin).
    #[test]
    fn the_functions_that_are_never_asked_hold_less_than_the_margin_together() {
        use super::{least_held, marks};
        for limit in [100usize << 20, 1 << 30, 32 << 30] {
            let (gate, high) = marks(limit);
            let margin = limit - high;
            assert_eq!(high - gate, margin);
            for n in [0usize, 1, 2, 8] {
                assert_eq!(least_held(margin, n), margin / 8, "{limit} {n}");
            }
            for n in [9usize, 18, 64, 512] {
                let least = least_held(margin, n);
                assert!(least <= margin / 8 && least > 0, "{limit} {n}");
                // (Each of them holds less than `least`.)
                assert!(n * least <= margin, "{limit} {n}");
            }
        }
    }

    /// What is compared with a limit has what the system swapped out (`status_fields`):
    /// a process that is swapped out has less resident the more it takes.
    #[cfg(target_os = "linux")]
    #[test]
    fn memory_swapped_out_is_in_use_as_much_as_resident_memory() {
        use super::os::{resident, resident_and_swapped, status_fields};
        let status = "Name:\tcverif\nVmPeak:\t  999999 kB\nVmHWM:\t   88888 kB\nVmRSS:\t    7000 kB\n\
                      RssAnon:\t    5000 kB\nRssFile:\t    2000 kB\nRssShmem:\t       0 kB\nVmData:\t   77777 kB\n\
                      VmSwap:\t    3000 kB\nThreads:\t5\n";
        assert_eq!(status_fields(status), (5000 << 10, 3000 << 10));
        // (Lines ending as the files of another system do; a field that is not there.)
        assert_eq!(status_fields(&status.replace('\n', "\r\n")), (5000 << 10, 3000 << 10));
        assert_eq!(status_fields("RssAnon:\t   12 kB\n"), (12 << 10, 0));
        assert_eq!(status_fields("VmSwap:\t   12 kB\n"), (0, 12 << 10));
        assert_eq!(status_fields(""), (0, 0));
        // This process: it has resident memory, and both are what `resident` adds up.
        assert!(resident_and_swapped().0 > 0);
        assert!(resident() > 0);
    }

    /// The last part of the reserve (`Last`): blocks of the layouts asked for, apart from
    /// each other and within it; whole again when all are freed.
    #[test]
    fn the_last_part_of_the_reserve_serves_blocks_and_is_whole_when_they_are_freed() {
        use super::{LAST, Last};
        static PART: Last = Last::new();
        let layout = |size, align| Layout::from_size_align(size, align).unwrap();
        let state = |next: u64, live: u64| (next << 32) | live;
        // Not set aside: it serves nothing, and no block is its own.
        assert_eq!(PART.serves(), 0);
        assert!(PART.take(layout(16, 8)).is_null());
        assert!(!PART.owns(std::ptr::null_mut()) && !PART.owns(std::ptr::dangling_mut::<u64>().cast()));
        PART.set_aside();
        let base = PART.base.load(Relaxed);
        assert!(!base.is_null() && (base as usize).is_multiple_of(Last::ALIGN));
        PART.set_aside();
        assert_eq!(PART.base.load(Relaxed), base, "set aside once");
        assert_eq!(PART.serves(), LAST - Last::ALIGN);
        // Blocks: where their alignment puts them, one after the other.
        let a = PART.take(layout(100, 1));
        let b = PART.take(layout(4096, 4096));
        let c = PART.take(layout(24, 8));
        assert_eq!(
            (a as usize, b as usize, c as usize),
            (base as usize, base as usize + 4096, base as usize + 8192)
        );
        assert_eq!(PART.state.load(SeqCst), state(8192 + 24, 3));
        for (p, n) in [(a, 100), (b, 4096), (c, 24)] {
            assert!(PART.owns(p) && PART.owns(p.wrapping_add(n - 1)));
            // SAFETY: a block of `n` bytes that `take` returned.
            unsafe { p.write_bytes(0xa5, n) };
        }
        assert!(!PART.owns(base.wrapping_sub(1)) && !PART.owns(base.wrapping_add(LAST)));
        assert!(PART.owns(base.wrapping_add(LAST - 1)));
        // What it does not serve: a larger alignment than its own, more than it has left.
        assert!(PART.take(layout(8, 2 * Last::ALIGN)).is_null());
        assert!(PART.take(layout(LAST - 8192, 1)).is_null());
        assert_eq!(PART.state.load(SeqCst), state(8192 + 24, 3), "nothing was taken");
        assert_eq!(PART.serves(), LAST - (8192 + 24) - Last::ALIGN);
        // Freed: the last one handed out gives its memory back, another one does not.
        PART.give(a, 100);
        assert_eq!(PART.state.load(SeqCst), state(8192 + 24, 2));
        PART.give(c, 24);
        assert_eq!(PART.state.load(SeqCst), state(8192, 1));
        let d = PART.take(layout(8, 8));
        assert_eq!(d, c);
        PART.give(d, 8);
        // The last block freed: the part is whole.
        PART.give(b, 4096);
        assert_eq!(PART.state.load(SeqCst), 0);
        assert_eq!(PART.serves(), LAST - Last::ALIGN);
        // All of it in one block.
        let all = PART.take(layout(LAST, Last::ALIGN));
        assert_eq!(all, base);
        assert_eq!(PART.serves(), 0);
        assert!(PART.take(layout(1, 1)).is_null());
        PART.give(all, LAST);
        assert_eq!(PART.state.load(SeqCst), 0);
        // Threads at once: the blocks of each are its own (what it wrote is there when it
        // frees them), and the part is whole when all are freed.  (A block freed gives its
        // memory back only if it is the last one handed out, which with four threads is
        // seldom: each takes a block in two rounds of three, of 700 bytes and what aligns
        // it at most, so the part has the room in every order.)
        const _: () = assert!(4 * (6_000 * 2 / 3) * (700 + 16) < LAST);
        std::thread::scope(|s| {
            for t in 0..4u8 {
                s.spawn(move || {
                    let mut held: Vec<(*mut u8, usize)> = Vec::new();
                    let mut x = 0x9e37_79b9_u32.wrapping_mul(u32::from(t) + 1);
                    for round in 0..6_000 {
                        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        let size = 1 + (x >> 8) as usize % 700;
                        if round % 3 != 2 {
                            let p = PART.take(layout(size, 1 << ((x >> 4) % 5)));
                            assert!(!p.is_null(), "the part has the room for these");
                            assert!((p as usize).is_multiple_of(1 << ((x >> 4) % 5)));
                            // SAFETY: a block of `size` bytes that `take` returned.
                            unsafe { p.write_bytes(t + 1, size) };
                            held.push((p, size));
                        }
                        if round % 3 == 2 || held.len() > 64 {
                            let (p, size) = held.swap_remove((x >> 20) as usize % held.len());
                            // SAFETY: as written above, by this thread alone.
                            let whole = unsafe { std::slice::from_raw_parts(p, size) };
                            assert!(whole.iter().all(|&b| b == t + 1), "another block was written over it");
                            PART.give(p, size);
                        }
                    }
                    for (p, size) in held {
                        PART.give(p, size);
                    }
                });
            }
        });
        assert_eq!(PART.state.load(SeqCst), 0, "whole again");
    }

    /// The allocator frees and resizes a block of the last part of the reserve itself: the
    /// allocator below never sees one.
    #[test]
    fn a_block_of_the_last_part_is_freed_and_resized_as_any_other() {
        use super::{LAST_PART, Reserve};
        use std::alloc::GlobalAlloc;
        let layout = |size| Layout::from_size_align(size, 8).unwrap();
        // (As the first allocation of a process with this allocator does.)
        LAST_PART.set_aside();
        let p = LAST_PART.take(layout(1000));
        assert!(LAST_PART.owns(p));
        // SAFETY: blocks of the sizes given, each passed on once with the layout it has.
        unsafe {
            for i in 0..1000 {
                p.add(i).write(i as u8);
            }
            // Smaller: it stays where it is.
            let q = Reserve.realloc(p, layout(1000), 600);
            assert_eq!(q, p);
            // Larger: a block as any other, with what it held.
            let r = Reserve.realloc(q, layout(600), 100_000);
            assert!(!r.is_null() && !LAST_PART.owns(r));
            assert!((0..600).all(|i| r.add(i).read() == i as u8));
            assert_eq!(LAST_PART.state.load(SeqCst), 0, "and the part has its memory back");
            Reserve.dealloc(r, layout(100_000));
            // Freed through the allocator.
            let p = LAST_PART.take(layout(64));
            assert_ne!(LAST_PART.state.load(SeqCst), 0);
            Reserve.dealloc(p, layout(64));
            assert_eq!(LAST_PART.state.load(SeqCst), 0);
        }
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
        static ASIDE: Aside<{ RESERVE / heap::PIECE }> = Aside::new();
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
