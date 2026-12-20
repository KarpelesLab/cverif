//! Equivalence driver: for every source function present in the binary, explores
//! all paths of the C function and of the machine code under the same symbolic
//! inputs and proves that every observable effect is identical.

use crate::c::ast::{Program, Type, VOID};
use crate::c::exec::asm::svc_regs;
use crate::c::exec::{CEnv, CExec, KeepsMemo};
use crate::c::exec::{INDIRECT, NONSECURE};
use crate::hardfp::Word;
use crate::image::{Image, SymKind};
use crate::sym::{ArgLoc, Ctx, Event, Exposed, Limits, LogIndex, Mem, R, Stop, WordLoc, Write, arg_locs, arg_words};
use crate::term::{Env, T};
use crate::thumb::exec::{Callee, Exit, MOV_PC, Machine, image_init};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

mod ct_hooks;
mod div64;
mod euclid;
mod leaf_writes;
mod loops;
mod poly;
mod progress;
pub(crate) mod qualify;
mod recursion;
use ct_hooks::{ct_event, ct_helper};

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Options {
    pub limits: Limits,
    /// (Set by the verifier.)  The function is compared with a clone that is not handed
    /// this parameter: see `bind_clones`.
    pub dropped: Option<u32>,
    /// (Set by the verifier.)  Verify the copy of the function that the image has at this
    /// address instead of the one the function is bound to: see `resolve_ambiguous`.
    pub at: Option<u32>,
    /// Verify only these functions (all when empty). See [`Report::unmatched_only`].
    pub only: Vec<String>,
    /// Assembly source files (name, text): the routines they define are compared with the
    /// binary instruction by instruction.
    pub asm_sources: Vec<(String, String)>,
    /// The names (as in `asm_sources`) of the assembly files the build is known to give to
    /// the assembler as they are, without the C preprocessor: a `#` where a statement may
    /// start is a comment there, whatever follows it.  Of any other file a `#` line is taken
    /// as a comment only where it is one with and without the preprocessor.
    pub asm_plain: HashSet<String>,
    /// Wall-clock budget per function: a safety net behind `work_limit`, which normally
    /// stops a function first and does so reproducibly.
    pub time_limit: Duration,
    /// Address ranges (first, last) of memory-mapped peripherals: the binary may access them
    /// only where the source does.
    pub mmio: Vec<(u32, u32)>,
    /// Worker threads (0 = one per available CPU).
    pub jobs: usize,
    /// Budget per function in deterministic work units: one per term built plus one per
    /// thousand solver propagations.  Unlike `time_limit` it gives the same result on a
    /// fast and on a slow machine; `time_limit` remains as a safety net.
    pub work_limit: u64,
    /// Optional work budget per library contract attempt, including comparisons
    /// with a reference body. None keeps the routine-specific defaults.
    pub library_work_limit: Option<u64>,
    /// Cap on the terms per function (memory guard), in units of a term node (a sum counts
    /// one more per operand): held at every term built, a function that reaches it is
    /// `BOUNDED` with `memory limit` (see `term::Terms::set_weight_cap`).  It counts what is
    /// built, so where it stops does not depend on the machine.
    pub max_terms: usize,
    /// Summarise up to this many paths of every verified function (see `FuncReport::detail`).
    pub dump: usize,
    /// Give up on everything still running or not yet started at this instant.
    pub deadline: Option<Instant>,
    /// Have the SAT solver double-check each of its answers (slow; for tests).
    pub check_solver: bool,
    /// Compare calls to functions that are verified on their own as events before falling
    /// back to following the callee on both sides.
    pub modular: bool,
    /// Allow merging small conditional regions into if-then-else terms on both sides.
    /// Usually tried after path-by-path exploration runs out of budget. For Rust loops
    /// with repeated short conditionals, try merging first (see `verify_in_order`).
    pub merge: bool,
    /// Explore with merged regions only, with the whole budget (`--merge-only`): what the
    /// merged exploration says by itself, for measurements and for the tests of merging.
    pub merge_only: bool,
    /// Where the exploration path by path runs out of budget without finding a difference,
    /// try once more with the function cut into segments at the points where its paths join
    /// (`--no-joins` turns it off; see `verify::loops::joins`).
    pub joins: bool,
    /// Which of the evaluation orders the language leaves open the source is run with
    /// (`sym::ORDER_*`).  Set by the driver: a difference found with one order is reported
    /// only if the other orders do not prove the function.
    pub order: u8,
    /// Keep results in this directory and reuse those whose key still fits (see `cache`).
    pub cache: Option<std::path::PathBuf>,
    /// Append a line of JSON to this file as each function's verification starts and ends
    /// (`-`: write them to the standard error), so that a run that is stopped leaves what it
    /// established behind (see `progress`).  The order of the lines depends on the threads.
    pub progress: Option<std::path::PathBuf>,
    /// Which type-based aliasing rules the source is held to (`-fno-strict-aliasing` turns
    /// them off).
    pub aliasing: crate::c::exec::Aliasing,
    /// Certify every UNSAT answer: the solver logs a clausal proof and the independent
    /// checker of [`crate::certify`] must accept it (`--certify`; on by default when the
    /// environment variable `CVERIF_CERTIFY` is set).  A function for which a check fails is
    /// `INCONCLUSIVE`, never `PROVED`.
    pub certify: bool,
    /// Assumption `no-snan`: floating-point values that enter from outside (parameters,
    /// memory, results of external calls, volatile reads) are not signalling NaNs; quiet NaNs
    /// remain possible.  Off by default.
    pub no_snan: bool,
    /// Compare Rust panic paths through a core panic import or a linked spin loop.
    /// Assumes panic=abort and unobservable diagnostic arguments.
    pub rust_panic_abort: bool,
    /// Constant-time verification: what the command line marks (see `crate::ct`).
    pub ct: crate::ct::Options,
    /// What the program and the command line mark, located in the image (set by `verify_with`).
    pub ct_spec: Option<std::sync::Arc<crate::ct::Spec>>,
    /// Functions that run in a frame their caller set up (`--caller-frame NAME:N`, the mark
    /// `caller-frame=N` of a symbol table): (name, N).  The `N` bytes at and above the entry
    /// stack pointer are the function's own for as long as it runs, as its frame is: a fact
    /// the user states, which the function's result names (see `CallerFrame`).  Several
    /// entries for one name: the largest counts.
    pub caller_frames: Vec<(String, u32)>,
    /// (Set by the verifier.)  The library contracts (see `library_contracts`) are settled
    /// apart from the function (while it is verified, or for a result kept in the cache): the
    /// assumption about the program's library functions is left to `settle_library`, once
    /// their outcome is known.
    defer_library: bool,
    /// (Set by the verifier.)  The floating-point contraction plan the source is run with
    /// (`sym::CONTRACT_*`): a difference found without contraction is reported only if no
    /// plan proves the function (see `verify_function`).
    contract: u8,
    /// (Set by the verifier.)  The entry stack pointer is a multiple of `2^bits` plus
    /// `phase` (see `verify_function`): (bits, phase).
    sp_phase: Option<(u8, u32)>,
    /// (Set by the verifier.)  For another reading of the program (see `readings`): the
    /// library contracts the first reading settled, kept for the functions it does not
    /// change.
    known_library: Option<std::sync::Arc<KnownLibrary>>,
    /// (Set by the verifier.)  Under a run deadline, the count of the checks of the first
    /// part that are in progress, which the other functions make room for (see `Spare`).
    pub(crate) spare: Option<std::sync::Arc<Spare>>,
}

/// With a run deadline and functions marked constant time, the marked functions and the
/// checks of the functions they give secrets to (the first part, see `verify_placed`) come
/// before every other function.  They do not always keep every worker busy: a round of
/// checks ends with its slowest one.  So the other functions are started on the workers the
/// checks leave idle.
///
/// This is the pool of those workers: `threads` threads (`-j`), which make the checks of
/// the first part's rounds (`Spare::checks`) and verify the other functions, the checks
/// first.  One pool for both, for two reasons (issue #191).  Never more than `-j` functions
/// are verified at once, since a function is verified by a worker: what a function needs of
/// memory is not known before it is tried, and a run is given as many threads as its memory
/// allows.  And the memory a function's verification frees is used by the next function on
/// that thread, whichever kind it is: an allocator that keeps memory per thread (glibc's
/// does: an arena for each) otherwise holds what the threads of one kind freed while those
/// of the other kind ask the system for more.
///
/// So that a round of checks need not wait for the functions already started, those take at
/// most half of the workers while the first part runs, and the checks have the others.
pub(crate) struct Spare {
    threads: usize,
    /// The process-wide cap on functions in progress (see `Permit`), for the checks.
    cap: usize,
    state: std::sync::Mutex<SpareState>,
    changed: std::sync::Condvar,
}

impl std::fmt::Debug for Spare {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Spare")
            .field("threads", &self.threads)
            .finish_non_exhaustive()
    }
}

struct SpareState {
    /// The first part is not over.
    first: bool,
    /// The round of checks the first part is waiting for.
    round: Option<Round>,
    /// Checks of that round not finished yet.
    pending: usize,
    /// Of those, the ones in progress.
    checks: usize,
    /// Other functions in progress.
    running: usize,
    /// Other functions not started yet, and how many there were.
    others: usize,
    total: usize,
    /// What a worker's job panicked with (the first one): raised again where the pool is
    /// used, as the panic of a thread is where it is joined.
    panic: Option<Box<dyn std::any::Any + Send>>,
}

/// The checks of one round.
#[derive(Clone, Copy)]
struct Round {
    /// Makes check `i`.  (Not really `'static`: see `Spare::checks`.)
    work: &'static (dyn Fn(usize) + Sync),
    /// The next check to start, and how many there are.
    next: usize,
    count: usize,
}

/// What a worker does next (see `Spare::next`).
enum Work {
    /// A check of the first part: `Spare::check` makes it.
    Check(CheckJob),
    /// The other function of this position in the queue, to be given back with `Spare::put`.
    Other(usize),
}

/// A check of the first part taken by a worker.
struct CheckJob {
    work: &'static (dyn Fn(usize) + Sync),
    index: usize,
}

impl Spare {
    /// A pool of `threads` workers with `others` other functions to verify.
    fn new(threads: usize, others: usize) -> Spare {
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        Spare {
            threads,
            cap: threads.max(cpus),
            state: std::sync::Mutex::new(SpareState {
                first: true,
                round: None,
                pending: 0,
                checks: 0,
                running: 0,
                others,
                total: others,
                panic: None,
            }),
            changed: std::sync::Condvar::new(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, SpareState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait<'a>(&self, s: std::sync::MutexGuard<'a, SpareState>) -> std::sync::MutexGuard<'a, SpareState> {
        self.changed.wait(s).unwrap_or_else(|e| e.into_inner())
    }

    /// Make the `count` checks of a round of the first part on the workers, and return what
    /// `work` returns for each, in order (as `run_jobs` does on threads of its own).  The
    /// workers must be running (see `Spare::next`).
    pub(crate) fn checks<R: Send>(&self, count: usize, work: impl Fn(usize) -> R + Sync) -> Vec<R> {
        let results: std::sync::Mutex<Vec<Option<R>>> = std::sync::Mutex::new((0..count).map(|_| None).collect());
        let run = |i: usize| {
            let r = work(i);
            results.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
        };
        {
            let s = self.state();
            if s.round.is_some() || !s.first {
                // (A round within a round, or after the workers were let go: there is none
                // to give it to.)
                drop(s);
                (0..count).for_each(&run);
                return collect(results);
            }
        }
        /// Ends the round: no check of it starts any more, and those in progress are waited
        /// for.  (On every way out of `checks`, also by a panic.)
        struct End<'a>(&'a Spare);
        impl Drop for End<'_> {
            fn drop(&mut self) {
                let mut s = self.0.state();
                if let Some(r) = &mut s.round {
                    r.next = r.count;
                }
                while s.checks > 0 {
                    s = self.0.wait(s);
                }
                (s.round, s.pending) = (None, 0);
                self.0.changed.notify_all();
            }
        }
        let run: &(dyn Fn(usize) + Sync) = &run;
        // SAFETY: only the lifetime of the reference changes.  The workers have the
        // reference from `SpareState::round` alone, call it only between taking a check
        // (`next`, which counts it in `checks`) and giving it back (`check`, which calls it
        // and only then counts it out), and `End`, declared after `run` and what it
        // borrows, is dropped before them on every way out of this function: it waits until
        // no check is in progress and removes the round.  So no call is made, or in
        // progress, once `run` is gone.
        let work: &'static (dyn Fn(usize) + Sync) =
            unsafe { std::mem::transmute::<&(dyn Fn(usize) + Sync), &'static (dyn Fn(usize) + Sync)>(run) };
        let end = End(self);
        let mut s = self.state();
        (s.round, s.pending) = (Some(Round { work, next: 0, count }), count);
        self.changed.notify_all();
        while s.pending > 0 {
            s = self.wait(s);
        }
        let panic = s.panic.take();
        drop(s);
        drop(end);
        if let Some(e) = panic {
            std::panic::resume_unwind(e);
        }
        collect(results)
    }

    /// The first part is over: every worker is for the other functions, and a worker that
    /// finds none left ends.
    fn release(&self) {
        self.state().first = false;
        self.changed.notify_all();
    }

    /// How many of the other functions may be in progress: while the first part runs, what
    /// its checks leave, and half of the workers at most, for the checks of its next round.
    fn room(&self, s: &SpareState) -> usize {
        if s.first {
            (self.threads / 2).min(self.threads.saturating_sub(s.pending))
        } else {
            self.threads
        }
    }

    /// What the worker that calls this does next, once there is something for it: a check
    /// of the first part if one waits, else another function if it may start.  None when
    /// the first part is over and no other function is left: the worker ends.
    fn next(&self) -> Option<Work> {
        let mut s = self.state();
        loop {
            if let Some(r) = &mut s.round
                && r.next < r.count
            {
                let job = CheckJob {
                    work: r.work,
                    index: r.next,
                };
                r.next += 1;
                s.checks += 1;
                return Some(Work::Check(job));
            }
            if s.others > 0 && s.running < self.room(&s) {
                s.others -= 1;
                s.running += 1;
                return Some(Work::Other(s.total - s.others - 1));
            }
            if !s.first && s.others == 0 {
                return None;
            }
            s = self.wait(s);
        }
    }

    /// Make a check taken with `next`.
    fn check(&self, job: CheckJob) {
        let permit = Permit::acquire(self.cap);
        let in_job = start_job();
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (job.work)(job.index)));
        drop(in_job);
        drop(permit);
        let mut s = self.state();
        if let Err(e) = done {
            s.panic.get_or_insert(e);
        }
        s.checks -= 1;
        s.pending -= 1;
        self.changed.notify_all();
    }

    /// The other function taken with `next` is over; `panic`: what it panicked with.  After
    /// a panic no other function starts.
    fn put(&self, panic: Option<Box<dyn std::any::Any + Send>>) {
        let mut s = self.state();
        s.running -= 1;
        if let Some(e) = panic {
            s.others = 0;
            s.panic.get_or_insert(e);
        }
        self.changed.notify_all();
    }

    /// The loop of a worker: `other(i)` verifies the other function of position `i`.
    fn serve(&self, other: impl Fn(usize)) {
        while let Some(work) = self.next() {
            match work {
                Work::Check(job) => self.check(job),
                Work::Other(i) => {
                    let _job = start_job();
                    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| other(i)));
                    self.put(done.err());
                }
            }
        }
    }

    /// The workers have ended: raise what one of their jobs panicked with, if any did.
    fn finish(&self) {
        if let Some(e) = self.state().panic.take() {
            std::panic::resume_unwind(e);
        }
    }
}

fn collect<R>(results: std::sync::Mutex<Vec<Option<R>>>) -> Vec<R> {
    (results.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter())
        .map(|r| r.expect("every item was processed"))
        .collect()
}

/// See `Options::known_library`.
#[derive(Debug, Default)]
struct KnownLibrary {
    /// By (name, unit): the outcome of `library_contract`.
    outcomes: HashMap<(String, u16), (bool, Vec<String>)>,
    /// The functions the reading changes, by (name, unit).
    changed: HashSet<(String, u16)>,
}

/// Whether `Options::default()` certifies: `CVERIF_CERTIFY` is set and not `0`.
pub fn certify_by_default() -> bool {
    std::env::var_os("CVERIF_CERTIFY").is_some_and(|v| !v.is_empty() && v != "0")
}

/// Peripheral address ranges of the ARMv6-M / ARMv7-M / ARMv8-M memory map: device peripherals
/// and the private peripheral bus with the vendor region above it.
pub const DEFAULT_MMIO: [(u32, u32); 2] = [(0x4000_0000, 0x5fff_ffff), (0xe000_0000, 0xffff_ffff)];

impl Default for Options {
    fn default() -> Self {
        Options {
            limits: Limits::default(),
            dropped: None,
            at: None,
            only: Vec::new(),
            asm_sources: Vec::new(),
            asm_plain: HashSet::new(),
            time_limit: Duration::from_secs(300),
            jobs: 0,
            work_limit: 500_000,
            library_work_limit: None,
            max_terms: 20_000_000,
            dump: 0,
            deadline: None,
            modular: true,
            merge: true,
            merge_only: false,
            joins: true,
            order: 0,
            aliasing: Default::default(),
            check_solver: false,
            certify: certify_by_default(),
            cache: None,
            progress: None,
            mmio: DEFAULT_MMIO.to_vec(),
            no_snan: false,
            rust_panic_abort: false,
            ct: Default::default(),
            ct_spec: None,
            caller_frames: Vec::new(),
            defer_library: false,
            contract: crate::sym::CONTRACT_NONE,
            sp_phase: None,
            known_library: None,
            spare: None,
        }
    }
}

impl Options {
    pub(crate) fn deadline_for(&self, start: Instant) -> Option<Instant> {
        self.deadline
            .into_iter()
            .chain(start.checked_add(self.time_limit))
            .min()
    }

    /// Anchor the per-function limit once. Retries for other build options,
    /// call boundaries and clone interfaces all spend the same allowance.
    fn for_function(&self, start: Instant) -> std::borrow::Cow<'_, Self> {
        let deadline = self.deadline_for(start);
        if deadline == self.deadline {
            std::borrow::Cow::Borrowed(self)
        } else {
            std::borrow::Cow::Owned(Self {
                deadline,
                ..self.clone()
            })
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Status {
    /// Every path of the function was explored and proved equivalent.
    Proved,
    /// No difference found, but exploration hit a limit (e.g. an unbounded loop).
    Bounded(String),
    /// The machine code provably behaves differently from the source.
    Mismatch(String),
    /// The prover gave up on some obligation.
    Inconclusive(String),
    /// The function uses something the tool does not model yet.
    Unsupported(String),
    /// A function marked constant time whose machine code provably is not: a branch, an
    /// address or the operand of a variable-latency instruction depends on its secrets.
    CtViolation(String),
}

impl Status {
    pub fn label(&self) -> &'static str {
        match self {
            Status::Proved => "PROVED",
            Status::Bounded(_) => "BOUNDED",
            Status::Mismatch(_) => "MISMATCH",
            Status::Inconclusive(_) => "INCONCLUSIVE",
            Status::Unsupported(_) => "UNSUPPORTED",
            Status::CtViolation(_) => "CT-VIOLATION",
        }
    }

    pub fn detail(&self) -> &str {
        match self {
            Status::Proved => "",
            Status::Bounded(s)
            | Status::Mismatch(s)
            | Status::Inconclusive(s)
            | Status::Unsupported(s)
            | Status::CtViolation(s) => s,
        }
    }
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct FuncReport {
    pub name: String,
    pub addr: u32,
    pub size: u32,
    pub status: Status,
    /// Paths proved equivalent.
    pub paths: usize,
    /// Paths on which the source has undefined behaviour (nothing to prove).
    pub undefined_paths: usize,
    pub millis: u128,
    /// Solver effort: SAT calls and conflicts.
    pub sat_calls: u64,
    pub conflicts: u64,
    /// Deterministic work units spent (see `Options::work_limit`).
    pub work: u64,
    /// Certification of the solver's UNSAT answers (all zero without `Options::certify`).
    pub cert: crate::bv::CertStats,
    /// Why the function is not proved, and the path summaries that were asked for.
    pub detail: Option<Box<crate::explain::FuncDetail>>,
    /// Functions this one calls that were compared as calls, not followed, with the verdict
    /// each got on its own: the result holds provided they behave as their source says.
    pub modulo: Vec<(String, String)>,
    /// Proved, and so is (in the same sense) everything in `modulo`.
    pub unconditional: bool,
    /// The result was taken from the cache (see `Options::cache`), not established by this run.
    pub cached: bool,
    /// Assumptions beyond the letter of the C standard that a proof of this function needed:
    /// `strict-aliasing` is the compilers' reading of the aliasing rules (see
    /// `c::exec::Aliasing::Compiler`).
    pub assumes: Vec<String>,
    /// The function was only verified for the argument values its callers pass (a function
    /// with internal linkage whose address is not taken): which ones, in words.
    pub given: Option<String>,
    /// Accesses below the stack pointer on the paths explored (see `sym::Hazard`).
    pub hazards: Vec<crate::sym::Hazard>,
    /// The function is written in assembly and was compared instruction by instruction with
    /// its source (see `thumb::asm`), not as C.
    pub assembly: bool,
    /// The function is a routine of the C library or of the compiler's run-time library that
    /// the image has without source, verified against what the name promises (see
    /// `library`): what that is, in words.
    pub library: Option<&'static str>,
    /// How the result was obtained when not by symbolic execution (e.g. "by identity with the
    /// asm text" for a naked function).
    pub note: Option<String>,
    /// The `no-snan` assumption was applied: the function reads floating-point values from
    /// outside, and those were taken not to be signalling NaNs.
    pub no_snan: bool,
    /// For a function marked constant time: what was established about its timing.
    pub constant_time: Option<crate::ct::Outcome>,
    /// Calls were compared as the library's for these functions the program defines, while
    /// whether those are the library's was still being settled (see `Options::defer_library`):
    /// the place in `assumes` where that assumption goes, and the functions.
    pub(crate) library_pending: Option<(usize, Vec<u32>)>,
    /// For a routine of the library proved only for blocks aligned to this many bytes (see
    /// `qualify::with_align`): what every call that a result rests on it for must be proved
    /// to pass (see `unproved_library`).  1 where it is proved for every block.
    pub(crate) given_align: u32,
    /// For each routine of the library with blocks for arguments (see `qualify::block_args`)
    /// that the binary calls: the alignment that every such call on every path is proved to
    /// pass its blocks with, in bytes (1 where nothing more is proved of one).
    pub(crate) call_align: Vec<(String, u32)>,
    /// The widening helper was verified only for non-signalling inputs.
    pub(crate) given_no_snan: bool,
    /// All calls to binary32 widening helpers were proved to exclude
    /// signalling NaNs. Missing evidence, including on a cache hit, is false.
    pub(crate) widen_non_snan: bool,
}

/// An `asm` statement whose instructions could all be written in C.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AsmLint {
    pub file: String,
    pub line: u32,
    pub func: String,
    /// The instructions (mnemonics) of the statement.
    pub insns: Vec<String>,
    /// The C to write instead, when the statement is a known idiom.
    pub suggestion: Option<String>,
}

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Report {
    pub funcs: Vec<FuncReport>,
    /// Names in [`Options::only`] that selected no function, once each in request order.
    pub unmatched_only: Vec<String>,
    /// The aliasing rules the source was held to: `compiler`, `standard` or `off`.
    pub aliasing: &'static str,
    /// Source coverage points: (proved, total).
    pub src: (usize, usize),
    /// Code bytes of the binary: (proved, total).
    pub bin: (usize, usize),
    /// Of the proved bytes, those that are constants equal to the source's (initial values of
    /// objects and string literals) rather than code or data a proved path reads.
    pub bin_constants: usize,
    /// Library functions the program defines itself and whose definition was found not to do
    /// what the library's does, although its callers were compiled to rely on that.
    pub library_differs: Vec<String>,
    /// Library routines of the image that results rest on (see `FuncReport::modulo`) and whose
    /// code was not verified, because cverif has no statement of what they do: (name, size).
    pub library_trusted: Vec<(String, u32)>,
    /// Linker stubs between a call and its target, each proved to be a jump there.
    pub veneers: usize,
    /// Binary functions that no verified path reaches: (name, size).
    pub unmatched: Vec<(String, u32)>,
    /// Source functions with no code in the binary: no symbol, and nothing that has code calls
    /// them.  Each definition once; their statements are outside the source total.
    pub absent: Vec<String>,
    /// How many coverage points the `absent` functions have.
    pub absent_points: usize,
    /// Statements of functions that do have code which a constant condition rules out
    /// (`if (0)`, a feature configured out): no code exists for them, so they are outside the
    /// source total.  (file, line, function).
    pub src_no_code: Vec<(String, u32, String)>,
    /// Initialised data that differs between source and binary.
    pub data_issues: Vec<String>,
    /// Source global for each difference. Two local objects in different
    /// units can have the same name, and the name can contain punctuation.
    pub(crate) data_issue_objects: Vec<usize>,
    /// Number of source-defined objects whose initial contents were compared.
    pub data_checked: usize,
    /// Incomplete data comparisons, including unsupported Rust static initializers
    /// and function or GNU label addresses whose exact values are unknown.
    /// These do not count as differences.
    pub data_unverified: Vec<String>,
    /// Source lines never reached by a proved path: (file, line).
    pub uncovered_lines: Vec<(String, u32)>,
    /// Every source coverage point (a statement or a branch condition), in source order.
    pub src_points: Vec<SrcPoint>,
    /// The executable segments as maximal address ranges of one state, in address order.
    /// Where the image does not say what is code (`Image::soft_bounds`), every loaded byte.
    pub bin_ranges: Vec<BinRange>,
    /// Source files the front end could not parse, with the error: their functions were
    /// not verified (filled in by the caller that parsed the sources).
    pub skipped_sources: Vec<(String, String)>,
    /// Ranges left out of the binary total because someone says they are data: (start, end, why).
    pub set_aside: Vec<(u32, u32, String)>,
    /// Bytes outside the known code that nothing accounts for (counted as unproved).
    pub unexplained: usize,
    /// With `Options::certify`: certification of the solver's answers, all functions together.
    pub cert: Option<crate::bv::CertStats>,
    /// Inline assembly that could be written in C (does not affect the score).
    pub asm_lints: Vec<AsmLint>,
    /// The `no-snan` assumption was in force.
    pub no_snan: bool,
    /// What the reading of the source assumes of the build, as (name, meaning): see
    /// `c::Options::assumptions` (filled in by the caller that parsed the sources).
    pub source_assumptions: Vec<(String, String)>,
    /// What the source was read as (`c::target::Target::describe`), where the caller knows
    /// (filled in by the caller that parsed the sources).
    pub source_read_as: Option<String>,
}

/// One source coverage point and whether a proved path goes through it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SrcPoint {
    pub file: String,
    pub line: u32,
    pub func: String,
    pub proved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ByteState {
    /// On a proved path (instructions executed, literal-pool and table data read).
    Proved,
    /// Code or data in code that no proved path accounts for.
    Unproved,
    /// Alignment padding between functions; not counted in the coverage.
    Padding,
    /// Taken to be data on somebody's word (declared by the user, or classified by discovery
    /// with evidence): listed with the reason in `Report::set_aside`, not counted.
    SetAside,
}

impl ByteState {
    pub fn label(self) -> &'static str {
        match self {
            ByteState::Proved => "proved",
            ByteState::Unproved => "unproved",
            ByteState::Padding => "padding",
            ByteState::SetAside => "set-aside",
        }
    }
}

/// Addresses `start..end` of the binary, all in the same state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BinRange {
    pub start: u32,
    pub end: u32,
    pub state: ByteState,
}

impl Report {
    pub fn src_coverage(&self) -> f64 {
        if self.src.1 == 0 {
            0.0
        } else {
            self.src.0 as f64 / self.src.1 as f64
        }
    }

    pub fn bin_coverage(&self) -> f64 {
        if self.bin.1 == 0 {
            0.0
        } else {
            self.bin.0 as f64 / self.bin.1 as f64
        }
    }

    pub fn has_mismatch(&self) -> bool {
        !self.data_issues.is_empty()
            || self
                .funcs
                .iter()
                .any(|f| matches!(f.status, Status::Mismatch(_) | Status::CtViolation(_)))
    }

    /// 0..=100: how much of the source and of the binary is accounted for by proofs.
    /// Zero if anything provably differs or the selection is incomplete.
    pub fn score(&self) -> f64 {
        if self.has_mismatch() || !self.unmatched_only.is_empty() {
            return 0.0;
        }
        50.0 * (self.src_coverage() + self.bin_coverage())
    }
}

/// Track original selectors, before display names acquire copy addresses.
/// Additional checks of callees or alternate readings are not selections.
pub(crate) struct Selection<'a> {
    only: &'a [String],
    missing: HashSet<&'a str>,
}

impl<'a> Selection<'a> {
    pub(crate) fn new(only: &'a [String]) -> Self {
        Self {
            only,
            missing: only.iter().map(String::as_str).collect(),
        }
    }

    pub(crate) fn matched(&mut self, name: &str) {
        self.missing.remove(name);
    }

    pub(crate) fn unmatched(mut self) -> Vec<String> {
        self.only
            .iter()
            .filter(|n| self.missing.remove(n.as_str()))
            .cloned()
            .collect()
    }
}

/// Extent of the stack below the entry stack pointer that no pointer argument can point into.
const FRAME_SPAN: u32 = 1 << 20;

/// Strip GCC's function-clone suffixes (`.constprop.0`, `.isra.0`, `.part.0`, `.cold`).
fn base_name(name: &str) -> &str {
    match name.find('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

struct PathResult {
    cov: Vec<u32>,
    insns: Vec<(u32, u8)>,
    data: Vec<(u32, u8)>,
}

/// What a proved path covers: what both sides executed outright, and of the regions that
/// were merged the arms some input of the path takes.
fn path_result(ctx: &mut Ctx, cx: &CExec, m: &Machine) -> PathResult {
    let mut res = PathResult {
        cov: cx.cov.clone(),
        insns: m.covered.clone(),
        data: m.data_covered.clone(),
    };
    for arm in ctx.feasible_arms() {
        res.cov.extend(arm.cov);
        res.insns.extend(arm.insns);
        res.data.extend(arm.data);
    }
    res
}

/// Stack words of variable arguments modelled for a variadic function under verification.
const VA_STACK_WORDS: u32 = 8;

/// Where the paths of a function put one local: every place one of them gave it, and the
/// place under which a pair of paths was ruled out (see `Job::places`).
type Places = (BTreeSet<i64>, Option<i64>);

struct Job<'a> {
    /// Where the function's assembly blocks are in its code (see `Machine::blocks`).
    blocks: std::sync::Arc<crate::thumb::exec::Blocks>,
    prog: &'a Program,
    image: &'a Image,
    env: &'a CEnv<'a>,
    fid: u32,
    entry: u32,
    regs: [T; 16],
    /// Floating-point registers at entry.
    fregs: [T; 32],
    /// The hard-float calling convention applies to the function's own arguments and result.
    hard: bool,
    /// What the build asks of the stack protector in this function (see `Protector`).
    protector: Protector,
    args: Vec<T>,
    stack_args: Vec<(u32, T)>,
    /// The caller frame declared for the function (`Options::caller_frames`), in bytes from
    /// the entry stack pointer up; 0 if none.  See `frame_top`.
    caller_frame: u32,
    /// Structure arguments: (the C-side object, the words the caller passed).
    struct_args: Vec<(T, Vec<T>)>,
    /// Native Rust by-value aggregate copies shared at entry. Index in
    /// struct_args and exact byte extent (the last word can be partial).
    copy_slots: Vec<(usize, u32)>,
    /// Caller-provided memory for a structure result.
    ret_slot: Option<T>,
    lr0: T,
    mmio: &'a [(u32, u32)],
    /// Source-defined functions whose calls are events on both sides (see `callable`).
    opaque: std::sync::Arc<Vec<bool>>,
    /// The same by name (the names are unique among the functions of the image).
    opaque_names: HashMap<String, u32>,
    /// Opaque functions whose code the binary enters past their first test (see
    /// `entered_past`).
    entered_past: std::sync::Arc<Vec<bool>>,
    inline_at: Option<CallSite>,
    calls: CallMode,
    /// The solver's answers are certified (`Options::certify`).
    certify: bool,
    /// Functions may be cut where their paths join (`Options::joins`, without merging).
    joins: bool,
    /// The opaque function (if any) behind each event of the source on the current path,
    /// and how many events the binary has matched: says which callee to follow instead
    /// when the comparison fails.
    trace: std::cell::RefCell<(Vec<Option<u32>>, usize)>,
    /// The binary called the next source event before the current one.
    swapped: std::cell::Cell<Option<usize>>,
    /// An opaque function to follow after an unexpected call or a difference in an argument
    /// computed across an earlier call (see `argument_culprit`).
    stray: std::cell::Cell<Option<u32>>,
    /// A routine a call was taken for the source's division by (see `division_call`) whose
    /// code is proved to return the quotient but not the remainder: a difference found is
    /// then no proof of one (what the binary reads in r1 after the call is not known).
    partial_division: std::cell::RefCell<Option<String>>,
    /// The targets of the source's calls through pointers on the current path, by event.
    targets: std::cell::RefCell<Vec<(usize, T)>>,
    /// Every opaque function some path of the source called.
    used: std::cell::RefCell<BTreeSet<u32>>,
    /// The further copies of opaque functions (see `CEnv::copies`) that some path of the
    /// binary called, by address.
    used_at: std::cell::RefCell<BTreeSet<u32>>,
    /// Names given to several addresses (see `CEnv::one_name`) under which a call was compared.
    one_name_used: std::cell::RefCell<BTreeSet<String>>,
    /// By name of a called function: the one function of the program of that name with a
    /// body, if there is exactly one (see `called_private`), as found the first time.
    body_by_name: std::cell::RefCell<HashMap<String, Option<usize>>>,
    /// `frame_depth(image, entry)`, once computed (it reads the function's code).
    frame_depth: std::cell::OnceCell<i64>,
    /// By local (the name of its base address): the places in the frame the paths explored
    /// so far gave it, and the one place under which a pair of paths was ruled out (see
    /// `bind_parting_branches` and `Job::note_place`).
    places: std::cell::RefCell<BTreeMap<String, Places>>,
    /// The instructions of the function's code on no cycle of it (`Machine::acyclic`), set by
    /// `loops::prove`.
    acyclic: std::cell::OnceCell<std::sync::Arc<Vec<u32>>>,
    /// By name: whether the program has a function of that name (as found the first time).
    has_func: std::cell::RefCell<HashMap<String, bool>>,
    /// Library routines the image has code for and no source, whose meaning some path relied
    /// on (see `library`).
    lib_used: std::cell::RefCell<BTreeSet<String>>,
    /// For each routine of `lib_used` with blocks for arguments: the alignment the binary's
    /// calls of it are proved to pass them with, the least over the calls (see
    /// `note_call_align`).
    lib_align: std::cell::RefCell<BTreeMap<String, u32>>,
    /// None before the first widening call. A single unproved argument
    /// leaves this false on all subsequent paths.
    widen_non_snan: std::cell::Cell<Option<bool>>,
    /// A binary call was given the meaning of a routine whose code is not in the input, as
    /// `CEnv::unlinked_as_library` has it (see `HYPOTHETICAL`).
    hypothetical: std::cell::Cell<bool>,
    /// The call being matched is to another entry point of the library function the source
    /// calls: how the two relate.
    call_map: std::cell::RefCell<Option<CallMap>>,
    /// The result of the function under verification is used by none of its callers and is
    /// not compared.
    result_unused: bool,
    /// What the paths explored so far do to the stack frame after calls that may return twice.
    rt: std::cell::RefCell<Vec<RtPath>>,
    /// The volatile locals of the source some path reads or writes after such a call (see
    /// `CExec::rt_volatile`).
    rt_volatile: std::cell::RefCell<Vec<(Option<u32>, bool)>>,
    /// The source of the function may make a call that may return twice (itself or in a
    /// function it calls).
    rt_fn: bool,
    /// Its locals that may be worth modelling at such a call (`CExec::rt_cands`).
    rt_cands: RtCandidates,
    /// Where the binary keeps those it models; None until decided (see `rt_probe`).
    rt_map: std::cell::RefCell<Option<RtMap>>,
    /// Routines of the program the binary calls, by address: the caller-saved registers each
    /// provably leaves alone (`code_keeps`).
    asm_keeps: std::cell::RefCell<HashMap<u32, Kept>>,
    /// Linked leaves' possible writes through r0, by code address.
    leaf_writes: std::cell::RefCell<HashMap<u32, Option<u32>>>,
    /// Recursive calls have the value the binary's code computes (see `CExec::machine_model`).
    self_model: bool,
    /// Constant-time obligations, for a function marked constant time.
    ct: Option<std::rc::Rc<std::cell::RefCell<crate::ct::Checker>>>,
    /// The last segment failed because one side arrived at a cut point and the other did not:
    /// (the source's cut point, the binary's cut address), whichever was reached.
    cut_miss: std::cell::Cell<(Option<usize>, Option<u32>)>,
    /// The loop block a segment's source arrived at twice, and the branch decisions made by
    /// then (`SegCtl::revisit`).
    revisited: std::cell::Cell<Option<(usize, usize)>>,
    /// Where the binary may have a copy of the loop head the source stopped at (see
    /// `loops::Lazy::add_copy`).
    copy_miss: std::cell::Cell<Option<CopyMiss>>,
    /// Watch for a reason to retry a modular proof by induction. A mismatch
    /// between calls from the entry (`run_seg`) or a local kept across a
    /// helper in a step (`match_memory`) suggests which callee to follow.
    /// A step need not be reachable, so this only chooses a new attempt.
    watch: std::cell::Cell<bool>,
    found: std::cell::Cell<Option<(u32, String)>>,
}

/// The source stopped at a cut point and the binary went on: where the binary may have a copy
/// of the loop head (see `loops::Lazy::add_copy`).
#[derive(Clone, Copy, Debug)]
struct CopyMiss {
    /// The source's cut block, and the branch decisions made when it stopped there.
    block: usize,
    at: usize,
    /// A duplicated call where the binary began another iteration.
    call: Option<u32>,
    /// The target of the first backward jump the binary took after the source's last event,
    /// with the branch decisions made when it took it, and the jump.
    back: Option<(u32, usize, u32)>,
    /// Where the binary went on after its own branch on the condition of the source's last
    /// branch, the branch decisions made by then, and that branch.
    test: Option<(u32, usize, u32)>,
    /// After that branch, the binary went round a loop of its own (`Machine::round_after_hit`).
    went_round: bool,
}

/// A library entry point the binary calls in place of the function the source calls.
#[derive(Clone, Debug)]
struct CallMap {
    /// For each argument of the source's call, its position among the binary's arguments
    /// (which are all single words); `GONE` for an argument the entry point does not take
    /// because it stands for one value of it, zero (`__aeabi_memclr`); `DROPPED` for one it
    /// does not take because it makes no difference (see `beyond_literal`).
    pos: Vec<usize>,
    /// The entry point returns nothing: the binary cannot use the function's result.
    void: bool,
    /// A fortified `printf` function: the register that holds its flag.
    flag: Option<usize>,
    /// `memchr` for `strchr` in a string constant: the third register holds the length of
    /// the string in the first, with its terminator.
    whole_string: bool,
    /// `strcmp` for `strncmp(s, t, n)` where one of the strings is a string literal and `n`
    /// reaches beyond its terminator: the comparison stops at the terminator or before it
    /// either way (C11 7.24.4.4), so the bound makes no difference to what is compared.
    beyond_literal: bool,
    /// `strcpy(d, s)` (or `memcpy(d, s, strlen(s) + 1)` for a string literal `s`) for
    /// `sprintf(d, "%s", s)`, `snprintf(d, n, "%s", s)` and the same with a format without
    /// conversions as `s`, where the string fits in `n`: what GCC folds them to (see
    /// `printf_copy`).
    printf_copy: bool,
    /// `strlen(s)` for `strchr(s, c)` or `strrchr(s, c)` where `c` is a null character: the
    /// character found is the terminator (C11 7.24.5.2, 7.24.5.5: the terminating null
    /// character is part of the string, and the only null one), so the pointer returned is
    /// `s` plus the string's length, which the binary adds itself (GCC and clang fold the
    /// call so).  The entry point's value is the offset the source's value is `s` plus (see
    /// `CExec::searched_at`).
    terminator: bool,
    /// An output function of the C library for another one that writes the same: `puts` for
    /// `printf("...\n")`, `fwrite` for `fputs` of a string literal (see `output_call`, which
    /// checks what is written and says where the binary passes the source's arguments).
    output: bool,
}

/// See `CallMap::pos`.
const GONE: usize = usize::MAX;
const DROPPED: usize = usize::MAX - 1;

/// What a result that relies on `strncmp` being `strcmp` (see `CallMap::beyond_literal`)
/// says it assumes: the magnitude of either result is the library's to choose.
const STRNCMP_AS_STRCMP: &str = "strncmp with a bound beyond the end of a string literal returns what strcmp returns";

impl CallMap {
    /// The entry point `name` when the source calls `plain` with `n` arguments.
    fn of(name: &str, plain: &str, n: usize) -> Option<CallMap> {
        let aeabi = |stem: &str| {
            name.strip_prefix(stem)
                .is_some_and(|rest| matches!(rest, "" | "4" | "8"))
        };
        let mut flag = None;
        let (pos, void): (Vec<usize>, bool) = match plain {
            "memcpy" if n == 3 && aeabi("__aeabi_memcpy") => (vec![0, 1, 2], true),
            "memmove" if n == 3 && aeabi("__aeabi_memmove") => (vec![0, 1, 2], true),
            // `__aeabi_memset(dest, n, c)`.
            "memset" if n == 3 && aeabi("__aeabi_memset") => (vec![0, 2, 1], true),
            // `__aeabi_memclr(dest, n)` is `memset(dest, 0, n)`.
            "memset" if n == 3 && aeabi("__aeabi_memclr") => (vec![0, GONE, 1], true),
            // `strchr(s, c)` in a string whose length the compiler knows is
            // `memchr(s, c, strlen(s) + 1)`: the terminator is part of what `strchr` searches.
            "strchr" if n == 2 && name == "memchr" => {
                return Some(CallMap {
                    pos: vec![0, 1],
                    void: false,
                    flag: None,
                    whole_string: true,
                    beyond_literal: false,
                    printf_copy: false,
                    terminator: false,
                    output: false,
                });
            }
            // `strchr(s, 0)` is `s + strlen(s)`: the null character searched for is the
            // terminator (see `terminator`; the argument it stands for is compared with zero).
            "strchr" | "strrchr" if n == 2 && name == "strlen" => {
                return Some(CallMap {
                    pos: vec![0, GONE],
                    void: false,
                    flag: None,
                    whole_string: false,
                    beyond_literal: false,
                    printf_copy: false,
                    terminator: true,
                    output: false,
                });
            }
            // (Which call it is, and that it writes the same, is `output_call`'s to say.)
            "printf" | "vprintf" | "fprintf" | "fputs" | "puts" if output_entry(plain, name) => {
                return Some(CallMap {
                    pos: vec![DROPPED; n],
                    void: true,
                    flag: None,
                    whole_string: false,
                    beyond_literal: false,
                    printf_copy: false,
                    terminator: false,
                    output: true,
                });
            }
            "strncmp" if n == 3 && name == "strcmp" => {
                return Some(CallMap {
                    pos: vec![0, 1, DROPPED],
                    void: false,
                    flag: None,
                    whole_string: false,
                    beyond_literal: true,
                    printf_copy: false,
                    terminator: false,
                    output: false,
                });
            }
            // The string copied comes after the destination; the bound and a format of
            // `"%s"` make no difference where the string fits (checked at the call: see
            // `printf_copy`).
            "sprintf" | "snprintf" if matches!(name, "strcpy" | "memcpy") => {
                let pos = match (plain, n) {
                    ("sprintf", 2) => vec![0, 1],
                    ("sprintf", 3) | ("snprintf", 3) => vec![0, DROPPED, 1],
                    ("snprintf", 4) => vec![0, DROPPED, DROPPED, 1],
                    _ => return None,
                };
                return Some(CallMap {
                    pos,
                    void: true,
                    flag: None,
                    whole_string: false,
                    beyond_literal: false,
                    printf_copy: true,
                    terminator: false,
                    output: false,
                });
            }
            _ => {
                // `__snprintf_chk(s, n, flag, size of s, format, ...)`.
                let fortified = name.strip_prefix("__").and_then(|p| p.strip_suffix("_chk"));
                let &(_, at) = FORTIFIED_PRINTF
                    .iter()
                    .find(|f| f.0 == plain && fortified == Some(plain))?;
                flag = Some(at);
                ((0..n).map(|i| if i < at { i } else { i + 2 }).collect(), false)
            }
        };
        Some(CallMap {
            pos,
            void,
            flag,
            whole_string: false,
            beyond_literal: false,
            printf_copy: false,
            terminator: false,
            output: false,
        })
    }
}

impl Job<'_> {
    /// Where the stack the function owns ends, as an offset from the entry stack pointer:
    /// above its incoming stack arguments, or above the caller frame declared for it
    /// (`Options::caller_frames`), whichever is higher.  Everything below is the function's
    /// frame: its stores there are its own scratch, which nothing reads after it returns,
    /// and its locals may be placed there.
    ///
    /// For a declared caller frame that is the user's statement (named in the result, see
    /// `CallerFrame`): the region at `[sp0, sp0 + N)` is memory of the function's caller
    /// that the caller lets this function use as its own for as long as it runs, and does
    /// not read back once it returns.  Under that statement the region is exactly part of
    /// the function's frame, and the frame's rules are sound for it: what the function
    /// reads there before writing it is unknown (`image_init` gives never-written stack
    /// memory a value of its own, equal to nothing the source computes), what it writes
    /// there is not part of what it does as seen from outside, and a store one byte above
    /// it is still a store into the caller's frame (`Machine::check_stack_write`).
    fn frame_top(&self) -> u32 {
        let args = self.stack_args.iter().map(|a| a.0 + 4).max().unwrap_or(0);
        args.max(self.caller_frame)
    }

    /// A path gives the local `name` the place `d` bytes from the entry stack pointer.  Where
    /// a pair of paths was ruled out because the local is elsewhere (`bind_parting_branches`),
    /// no path may be proved with it here: the two results would hold for different choices
    /// of the one address, and no single execution of the program would be behind them.
    fn note_place(&self, name: &str, d: i64, what: &str) -> R<()> {
        let name = name.trim_start_matches('&');
        let mut places = self.places.borrow_mut();
        let e = places.entry(name.to_string()).or_default();
        if e.1.is_some_and(|p| p != d) {
            return Err(Stop::Unsupported(format!(
                "{what}: the binary keeps local {name} at different places of its frame on different paths, and a branch depends on its address"
            )));
        }
        e.0.insert(d);
        Ok(())
    }

    /// Is `f` an internal function whose result none of its callers uses, with a local
    /// symbol in the binary?
    fn unused_result(&self, f: u32) -> bool {
        unused_result(self.env, self.image, f)
    }

    /// The opaque callee whose treatment as an event most likely made the current path
    /// fail: the one the binary was expected to call next, or else the last one it called.
    fn culprit(&self, ctx: &mut Ctx) -> Option<u32> {
        // An attempt that is not to be retried has no culprit: its failures are the result.
        // (Without this an attempt with callees the linker may replace, run to its end,
        // stopped at the first failure and was read as having proved the function.)
        if self.calls != CallMode::Retry {
            return None;
        }
        if let Some(f) = self.stray.get() {
            return Some(f);
        }
        let t = self.trace.borrow();
        // The source calls through a pointer that is one function on this path: the binary,
        // having tested for it, may have that function's code inline.
        if let Some(&(_, target)) = self.targets.borrow().iter().find(|x| x.0 == t.1)
            && let Some(v) = ctx.unique_value(target)
            && let Some(f) = (0..self.opaque.len())
                .find(|&f| self.opaque[f] && self.env.func_addr[f].is_some_and(|a| (a | 1) as u64 == v))
        {
            return Some(f as u32);
        }
        t.0.iter().take(t.1 + 1).rev().find_map(|f| *f)
    }
}

/// Function symbols that share an address are names of one piece of code, and a call is
/// identified by the code it reaches, not by the name written at the call site.
///
/// A function the source only declares, whose symbol is where a function the source defines
/// was placed, is that definition under another name (`__attribute__((alias))`, an alias made
/// by the linker): calls to it are calls to the definition.  Where no definition is known,
/// every name of the address stands for the first one in the symbol table, which is how the
/// binary's side of a call is named.  A weak symbol is left alone: the linker may still put
/// other code behind that name.
fn aliases(prog: &Program, image: &Image, env: &mut CEnv) {
    let funcs = || image.symbols.iter().filter(|s| s.kind == SymKind::Func);
    let weak = |n: &str| image.meta.weak_funcs.iter().any(|w| w == n);
    let mut count: HashMap<&str, u32> = HashMap::new();
    let mut first: HashMap<u32, &str> = HashMap::new();
    for s in funcs() {
        *count.entry(s.name.as_str()).or_default() += 1;
        // (The name `Image::func_at` gives: the one the binary's side of a call gets.)
        if let Some(f) = image.func_at(s.addr) {
            first.entry(s.addr).or_insert(f.name.as_str());
        }
    }
    for s in funcs() {
        let to = first[&s.addr];
        // (Code the source defines is known by the function placed there, not by a name.)
        if env.addr_to_func.contains_key(&s.addr) || env.copies.contains_key(&s.addr) {
            continue;
        }
        if to != s.name && count[s.name.as_str()] == 1 && !weak(&s.name) && !weak(to) {
            env.canon.insert(s.name.clone(), to.to_string());
        }
    }
    env.alias_of = vec![None; prog.funcs.len()];
    for (fid, f) in prog.funcs.iter().enumerate() {
        if f.body.is_some() || f.is_static || weak(&f.name) {
            continue;
        }
        if count.get(&*f.name) != Some(&1) {
            continue;
        }
        let Some(addr) = image.func(&f.name).map(|s| s.addr) else {
            continue;
        };
        // (Also where a further copy of the definition was placed: see `resolve_ambiguous`.)
        let Some(&def) = env.addr_to_func.get(&addr).or_else(|| env.copies.get(&addr)) else {
            continue;
        };
        let d = &prog.funcs[def as usize];
        if def as usize != fid && d.body.is_some() && prog.funcs_may_be_compatible(&f.ty, &d.ty, 0) {
            env.alias_of[fid] = Some(def);
        }
    }
}

/// For each function, the first function of the program whose definition is the same as its
/// own: the same type, the same parameters and locals (by type, whatever their names), the
/// same attributes that change what a call means, and the same body statement for
/// statement (the same operations on the same objects and callees, string literals by their
/// contents), only where it is written differing.  Itself if no earlier one is.  Only
/// functions compared as calls (`callable`) are grouped.
///
/// GCC's identical code folding (`-fipa-icf`, on at `-O2` and `-Os`) keeps one of two such
/// functions and makes callers of the other call the one kept (`system_exit_fatal` where the
/// source calls `__fatal_error`).  Two definitions alike in all of the above compute the
/// same thing from the same arguments and memory, in every state: the call of one is the
/// call of the other (see `same_code_call`).
fn same_definitions(prog: &Program, callable: &[bool]) -> Vec<u32> {
    let mut first: HashMap<String, u32> = HashMap::new();
    (0..prog.funcs.len() as u32)
        .map(|fid| {
            match callable
                .get(fid as usize)
                .copied()
                .unwrap_or(false)
                .then(|| code_key(prog, fid))
                .flatten()
            {
                Some(key) => *first.entry(key).or_insert(fid),
                None => fid,
            }
        })
        .collect()
}

/// The definition of function `fid` as text in which what `same_definitions` disregards (where
/// the code is written, the names of its locals) does not appear, or `None` for a function
/// that is not plain C (assembly, a body the front end cannot model, a `naked` function).
fn code_key(prog: &Program, fid: u32) -> Option<String> {
    use std::fmt::Write;
    let f = &prog.funcs[fid as usize];
    let body = f.body.as_ref()?;
    if f.opaque || f.asm.is_some() || f.unsupported.is_some() || f.naked || !f.asm_blocks.is_empty() {
        return None;
    }
    let raw = format!("{body:?}");
    if raw.contains("Asm(") || raw.contains("AsmBlock(") {
        return None;
    }
    let mut key = String::new();
    let locals: Vec<crate::c::ast::TypeId> = f.locals.iter().map(|l| l.ty).collect();
    let flags = (
        prog.noreturn.contains(&f.name),
        prog.returns_twice.contains(&f.name),
        prog.naked.contains(&f.name),
        prog.constant_time.contains(&f.name),
        prog.secret_params.get(&f.name),
        (0..f.nparams as u32)
            .filter(|&i| prog.restrict_params.contains(&(fid, i)))
            .collect::<Vec<_>>(),
    );
    let _ = write!(key, "{:?};{};{};{locals:?};{flags:?};", f.ty, f.nparams, f.variadic_def);
    // (Locations and coverage points name where the code is written; a string literal is
    // given by its contents, which is all a pointer to it is compared by.)
    // Scan for the three markers together. Searching the whole suffix
    // again for a rare or absent Str( at every location made this step
    // quadratic in large function bodies, delaying the first runtime job.
    let mut rest = raw.as_str();
    for (at, _) in raw.match_indices(['L', 'c', 'S']) {
        let consumed = raw.len() - rest.len();
        if at < consumed {
            continue;
        }
        let tail = &raw[at..];
        let Some(pat) = ["Loc { ", "cov: ", "Str("].into_iter().find(|p| tail.starts_with(p)) else {
            continue;
        };
        key.push_str(&rest[..at - consumed]);
        rest = &tail[pat.len()..];
        match pat {
            "Loc { " => {
                key.push_str("Loc");
                rest = &rest[rest.find('}').map_or(rest.len(), |j| j + 1)..];
            }
            "cov: " => {
                key.push_str("cov");
                rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            }
            _ => {
                let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
                match rest[..digits].parse::<usize>().ok().and_then(|n| prog.strings.get(n)) {
                    Some(bytes) => {
                        let _ = write!(key, "Str({bytes:?}");
                        rest = &rest[digits..];
                    }
                    None => key.push_str("Str("),
                }
            }
        }
    }
    key.push_str(rest);
    Some(key)
}

/// The binary calls `called` where the source calls `want`, two functions of the program
/// with the same definition (see `same_definitions`), both compared as calls: the call the source
/// makes, its arguments compared as for `want` (the same parameter types are passed the
/// same way).  Returns the function called.  The result then rests on the verdict of the
/// code the binary calls, `called` verified against its own source (`Job::used`), as for
/// any callee compared as a call; that source being the same as `want`'s, the call does
/// what the source's does.  Not where the linker may replace either definition: the code
/// that runs is then not the one the source shows.
fn same_code_call(job: &Job, want: &str, called: &str) -> Option<u32> {
    let (&f, &t) = (job.opaque_names.get(want)?, job.opaque_names.get(called)?);
    let replaceable = |g: u32| job.env.replaceable.get(g as usize).copied().unwrap_or(false);
    let class = |g: u32| job.env.same_code.get(g as usize).copied();
    (f != t && class(f).is_some() && class(f) == class(t) && !replaceable(f) && !replaceable(t)).then_some(t)
}

/// Functions a caller may treat as an observable call instead of following their code: the
/// source defines them, the binary has their code under a symbol of exactly that name (not
/// a clone the compiler specialised, whose interface differs), and no other function symbol
/// shares the name.  Each is verified on its own against the standard calling convention.
fn callable(prog: &Program, image: &Image, env: &CEnv) -> Vec<bool> {
    let mut count: HashMap<&str, u32> = HashMap::new();
    // (Every name the code at an address has: aliases share it.)
    let mut at: HashSet<(u32, &str)> = HashSet::new();
    for s in image.symbols.iter().filter(|s| s.kind == SymKind::Func) {
        *count.entry(s.name.as_str()).or_default() += 1;
        at.insert((s.addr, s.name.as_str()));
    }
    prog.funcs
        .iter()
        .enumerate()
        .map(|(fid, f)| {
            f.body.is_some()
                && f.ty.proto
                // Follow a NonNull callee on both sides. A generic call
                // event would allow zero as its returned pointer.
                && !prog.rust.get(&(fid as u32)).is_some_and(|abi| abi.non_null_values)
                && env.func_addr[fid].is_some_and(|a| {
                    // (Of identical functions folded into one piece of code, one stands for
                    // that code in calls; the others are followed.)
                    at.contains(&(a, &*f.name)) && env.addr_to_func.get(&a) == Some(&(fid as u32))
                })
                && (count.get(&*f.name) == Some(&1)
                    // (Several symbols of that name, each a copy of this function that is
                    // verified on its own: see `resolve_ambiguous`.)
                    || (image.symbols.iter())
                        .filter(|s| s.kind == SymKind::Func && s.name == *f.name)
                        .all(|s| env.func_addr[fid] == Some(s.addr) || env.copies.get(&s.addr) == Some(&(fid as u32))))
        })
        .collect()
}

/// The caller frame declared for the function `name` (`Options::caller_frames`): the
/// largest of the sizes given for it, 0 if none.
fn caller_frame(opts: &Options, name: &str) -> u32 {
    (opts.caller_frames.iter())
        .filter(|c| c.0 == name)
        .map(|c| c.1)
        .max()
        .unwrap_or(0)
}

/// The assumption a result rests on where a caller frame was declared for its function
/// (see `Job::frame_top`).
pub(crate) fn caller_frame_assumption(name: &str, size: u32) -> String {
    format!("caller frame of {size} bytes for {name}")
}

/// How a further copy of a function is listed: `name @ address`.
pub(crate) fn copy_name(name: &str, addr: u32) -> String {
    format!("{name} @ {addr:#x}")
}

/// What a result says it assumes where the binary's code on the paths verified is held in
/// writable memory: a function the linker script places in RAM (`.data`, `.ramfunc`,
/// `.relocate` where its flags say writable), or a linker stub there.
///
/// The image says what such memory holds when the program is loaded (or once the startup
/// code has copied it from its load address), not what it holds when the code runs: the
/// program can write there.  The instructions are nevertheless the image's, as code is
/// everywhere else, and so are the constants of the function's own literal pool, which are
/// part of the same code object (`Image::own_literal`): no more than those, and both on
/// this one condition, which no part of the verification establishes.  Other bytes of the
/// same memory (the program's variables) keep unknown contents.
pub(crate) const RAM_CODE: &str = "code in writable memory, with the constants of its literal pools, is what the image loads there when it runs (nothing has written it)";

/// Linker stubs: code the linker put between a call and a function that the call
/// instruction cannot reach (`__f_veneer`), or any other piece of code that does nothing
/// but go on at a fixed address.  A call to such a stub is a call to its target.
///
/// What makes a stub one is what its code does, not its name: run from its first
/// instruction with every register unknown, it reaches, without a choice, a jump to one
/// constant address outside itself, with every register but `ip` (which the procedure call
/// standard gives to exactly this use between a call and its target), the stack pointer,
/// the link register and the flags as they were, and having stored nothing but below the
/// stack pointer (a scratch slot it has released again).  Whatever the target then does,
/// it does as if called directly.
pub(crate) fn veneers(image: &Image) -> HashMap<u32, u32> {
    let mut out = HashMap::new();
    for sym in &image.symbols {
        if sym.kind != SymKind::Func || sym.size == 0 || sym.size > 32 || image.externals.contains_key(&sym.addr) {
            continue;
        }
        let (lo, hi) = (sym.addr & !1, (sym.addr & !1) + sym.size);
        if !image.segment_at(lo).is_some_and(|s| s.exec) {
            continue;
        }
        // A stub makes no decision: the run stops at the first branch that needs one (a
        // small function with a loop over its inputs would otherwise be followed round the
        // loop with a solver call per iteration and no budget).
        // (`CVERIF_WORKPROF`: a run of its own, not the work of the function under way.)
        let _prof = crate::workprof::begin();
        let mut ctx = Ctx::new(Limits {
            max_depth: 0,
            max_steps: 256,
            ..Limits::default()
        });
        let mut regs = [0 as T; 16];
        for (i, r) in regs.iter_mut().enumerate().take(13) {
            *r = ctx.named_sym(&format!("r{i}"), 32);
        }
        regs[13] = ctx.private_base("SP0");
        regs[14] = ctx.named_sym("LR0", 32);
        regs[15] = ctx.tm.konst(32, 0);
        let mut m = Machine::new(&mut ctx, lo, regs);
        let flags = m.flags_id();
        let target = std::cell::Cell::new(None);
        let classify = |a: u32| {
            if (lo..hi).contains(&a) {
                Callee::Internal
            } else {
                target.set(Some(a));
                Callee::External("?".into())
            }
        };
        let Ok(Exit::Call { .. }) = m.run(&mut ctx, image, regs[14], &classify) else {
            continue;
        };
        let kept = (0..15).all(|i| i == 12 || m.regs[i] == regs[i]);
        // (A slot the stub pushed and popped again is, once the stack pointer has risen past
        // it, a range of unknown contents (`Machine::release_stack`): it too must lie wholly
        // below the entry stack pointer, which it does where it starts below it and is no
        // longer than the distance; it stores nothing the caller can read.)
        let below = |ctx: &mut Ctx, w: &crate::sym::Write| {
            let d = ctx.tm.const_diff(w.addr, regs[13]).map(|d| d as u32 as i32 as i64);
            match w.havoc {
                None => d.is_some_and(|d| d < 0),
                Some(_) => {
                    crate::thumb::exec::released(w)
                        && d.is_some_and(|d| d < 0)
                        && ctx
                            .tm
                            .as_const(w.val)
                            .is_some_and(|n| d.is_some_and(|d| d + n as i64 <= 0))
                }
            }
        };
        // (By base, in order: the terms `below` builds do not depend on a hashed map's order.)
        let mut bases: Vec<&T> = m.mem.private.keys().collect();
        bases.sort_unstable();
        let stores: Vec<crate::sym::Write> = bases.iter().flat_map(|b| &m.mem.private[*b]).cloned().collect();
        if kept
            && ctx.decisions.is_empty()
            && m.flags_id() == flags
            && m.mem.world.is_empty()
            && stores.iter().all(|w| below(&mut ctx, w))
            && let Some(t) = target.get()
            && (image.segment_at(t & !1).is_some_and(|s| s.exec) || abs_func(image, t & !1))
        {
            out.insert(lo, t & !1);
        }
    }
    out
}

/// Whether `addr` is a function of another image that an absolute symbol of this linked
/// image names (see `Image::externals`): a stub may jump there, as the linker's long-branch
/// veneer to a secure gateway of a separately linked image does (`ldr.w pc, [pc]` and the
/// gateway's address).  The address is checked, not the name: the stub's literal is the
/// address the symbol gives.
fn abs_func(image: &Image, addr: u32) -> bool {
    !image.relocatable && image.segment_at(addr).is_none() && image.externals.contains_key(&addr)
}

/// The name a call to `called` goes by, where the classifier named it `target` after where
/// a stub there jumps (see `veneers`).
///
/// A stub that is a function of its own, with external linkage (a library's `memcpy` that
/// tail-jumps to the routine doing the work, `explicit_bzero` jumping to `bzero`), is also
/// called by its own name: the call is the call of the symbol at the address the binary
/// calls, the very symbol the source names.  Both names are right: the stub was proved to
/// reach its target with the arguments, stack and return address untouched, so calling it is
/// calling the target, and the binary calls the address that carries the stub's name.  The
/// one the source has at this call is taken (`event`); with no call of either name in the
/// source, a stub's name that has a meaning of its own (a memory routine the compiler calls
/// for an aggregate, a library function) is taken, since what the code at the address
/// does is verified under that name (a library routine is followed through the stub to its
/// target).  Linker stubs (`__f_veneer`) are local symbols and keep the target's name.
fn stub_name(job: &Job, called: Option<u32>, event: Option<&Event>, target: String) -> String {
    let Some(at) = called.map(|a| a & !1).filter(|a| job.env.veneers.contains_key(a)) else {
        return target;
    };
    if event.is_some_and(|ev| ev.name == target) {
        return target;
    }
    // rust-lld can localize the ABI wrapper itself. Keep that entry
    // as the dependency when the code actually calls it and the name
    // identifies one address. Its contract must be proved through the
    // jump into compiler_builtins, just as for a global memory routine.
    if job.prog.rust.contains_key(&job.fid)
        && let Some(stub) = job.image.func_at(at)
        && !stub.global
        && RUST_COPIES.contains(&stub.name.as_str())
        && library_code(job.image, job.env, &stub.name)
        && !job
            .image
            .symbols
            .iter()
            .any(|s| s.kind == SymKind::Func && s.name == stub.name && s.addr != at)
    {
        return stub.name.clone();
    }
    let mut own = (job.image.symbols.iter())
        .filter(|s| s.kind == SymKind::Func && s.global && s.addr & !1 == at && s.name != target);
    // The source evaluates modeled math calls directly, so there need
    // not be a matching call event. Keep the dependency on the named
    // entry even when its target is a private implementation (#209).
    let known = |n: &str| {
        crate::library::spec(n).is_some() || crate::fp::math_signature(n).is_some() || n.starts_with("__aeabi_")
    };
    match event {
        Some(ev) if own.clone().any(|s| s.name == ev.name) => ev.name.clone(),
        _ => own.find(|s| known(&s.name)).map_or(target, |s| s.name.clone()),
    }
}

/// libgcc's routine through which GCC makes a call into the non-secure state.
const NS_HELPER: &str = "__gnu_cmse_nonsecure_call";

/// A call of [`NS_HELPER`] where the source's next event is a call through a pointer to a
/// `cmse_nonsecure_call` function type: GCC passes the target in r4, with bit 0 cleared, and
/// the arguments in r0-r3 (it refuses a non-secure call with arguments on the stack).  The
/// call is the source's: its target is r4 (compared with the pointer, bit 0 cleared, as the
/// source's event holds it), its arguments r0-r3, its result r0-r1, as for any call through
/// a pointer.
///
/// What the routine does is not taken from its name: its code in the image is proved to make
/// exactly that call (`qualify`, `Contract::NsCall`: one `BLXNS` of r4 with r0-r3 as passed,
/// every other register and the flags holding a constant or the target, the call's r0-r1
/// returned, r4-r11 and the stack pointer kept), and the result rests on that proof like on
/// any library routine's (`unproved_library`).  Without the routine's code (an object file
/// not linked) nothing says what the call does, and the function is not verified.  The call
/// itself is one through a pointer: its callee keeps r4-r11 and the stack pointer, as cverif
/// has every callee do, and may write what an unknown callee may write (code in the
/// non-secure state can reach less, not more).  A binary that calls through a pointer
/// directly where the source makes a non-secure call, or the helper where the source calls
/// through an ordinary pointer, calls something else: the event names differ and the call is
/// a difference.
///
/// The argument registers the call does not use must not carry the secure caller's data into
/// the non-secure state (the routine passes r0-r3 as they are): each holds the target, as GCC
/// leaves them, or a constant; anything else is a difference.
fn nonsecure_call(ctx: &mut Ctx, job: &Job, m: &mut Machine, ev: &Event) -> R<()> {
    let mut used = 0u8;
    for loc in call_locs(ctx, ev, None).into_iter().flatten() {
        match loc {
            ArgLoc::Reg(n) => used |= 1 << n,
            ArgLoc::RegPair(n) => used |= 3 << n,
            ArgLoc::Stack(_) | ArgLoc::Stack64(_) => {}
        }
    }
    for i in (0..4).filter(|i| used >> i & 1 == 0) {
        if m.regs[i] != m.regs[4] && ctx.tm.as_const(m.regs[i]).is_none() {
            return Err(Stop::Mismatch(
                format!(
                    "binary leaves r{i} uncleared at a call into the non-secure state, where the source passes nothing in it"
                ),
                None,
            ));
        }
    }
    if !library_code(job.image, job.env, NS_HELPER) {
        return Err(Stop::Unsupported(format!(
            "binary calls {NS_HELPER} into the non-secure state, and the input has no code of it to verify"
        )));
    }
    m.indirect = Some(m.regs[4]);
    m.note_read(1 << 4);
    job.lib_used.borrow_mut().insert(NS_HELPER.to_string());
    Ok(())
}

/// The caller-saved registers that the routine at `addr` leaves as it found them, as a bit
/// mask: those that every path of its code from its entry to its return leaves unchanged.
///
/// A compiler that sees the routine (in the same translation unit, or the clobber lists of an
/// assembly routine's statements) knows which registers survive a call to it, and its callers
/// rely on that (gcc's `-fipa-ra`, ARM Compiler 5).  What is counted here is a property of the
/// code the call reaches in the image, whatever the source says the routine does: every path
/// of that code is run, and a register is kept only if it holds the value it had at the entry
/// wherever the code returns with the stack pointer as it was.  The routine's code is its
/// symbol's extent; a routine that jumps out of it (but for a call, below), has more paths
/// than a few dozen, or code that cannot be followed keeps nothing.  This is sound because
/// the call executes exactly that code (the address is the one the binary branches to, in the
/// image every proof is about, and a weak routine, which the link may replace, is never
/// analysed), and the paths run include every one the code can take: a path no input takes
/// only removes registers.
///
/// Loops.  A path stops at the first backward jump it takes (`Machine::halt_back`): a cycle
/// of the code cannot only go forward, so it has one, and each path runs code without a
/// cycle.  Every run of the routine is then a chain of such paths: the first from the entry,
/// each next one from the target of the backward jump that ended the one before (a loop
/// head).  Each loop head has a state of its own (`HeadState`), the join of every arrival
/// seen there: a register, or a word of the stack frame at a constant offset from the entry
/// stack pointer, is known when every arrival leaves the same value in it and that value is
/// fixed for the whole run (a constant, the entry value of a register, or the entry stack
/// pointer plus a constant); everything else (the other registers and frame words, the
/// flags, the floating-point state, world memory) is an unknown of its own.  The paths from
/// each head are run from that state, and what they arrive with at heads is joined in, until
/// no head's state changes (a join only forgets, so this ends).  By induction along the
/// chain, the state of a run at each arrival at a head is one the head's state stands for
/// (an unknown stands for every value), so the returns run include those of every run of the
/// routine, and a register is kept only if all of them leave it as it was.  Two things are
/// refused (the routine then keeps nothing), so that no store into the frame is mistaken for
/// a store elsewhere: forgetting a value computed from the stack pointer (a store through it
/// would no longer be seen to land in the frame), a store into the frame at a place that is
/// not constant, or under a condition, or to a frame object exposed to unknown code, and a
/// frame address stored to world memory (a store through a pointer loaded back from there
/// would be taken for a store to world memory).
///
/// The stack pointer in a loop.  It is a register like the others: a head keeps it only
/// where every arrival has it at the same distance from the entry one, and a loop whose
/// ways around leave it at different depths forgets a frame address and is refused.  The
/// bytes it rises past (a `pop`, an `add sp`) are unknown from then on (an exception may
/// overwrite them, `Machine::release_stack`); they are at a known place, so their words
/// are frame words of unknown contents at the heads the path arrives at (#194: a routine
/// that saves r0 at its entry, pushes and pops in its loop and restores r0 after it keeps
/// r0, the saved word being the same at every arrival and the words below it unknown).
/// Refused where such a range covers a frame address stored before: read back from below
/// the stack pointer, it would be an unknown that a store through is not seen to land in
/// the frame.
///
/// Unknown stack contents.  A word read from the stack where its contents are unknown (the
/// bytes below the entry stack pointer that nothing stored to since the entry, those the
/// stack pointer rose past, those under it at a call) is an arbitrary word: whatever ran
/// before left it there, and it may be an address in the frame (`stack_garbage`).  A store
/// through an address that depends on one is therefore no store to world memory, and the
/// routine keeps nothing; a load through it yields such a word again.  Such a word is
/// followed as a value: through registers and frame words, into the state of a loop head
/// (the unknown that stands there for a register or frame word some arrival left one in is
/// one too), and it is refused where it would be lost sight of: in a register at a call
/// (the callee could store through it), and in world memory at a loop head or a call (it
/// would be loaded back as a word of world memory); and a path that branched on one is
/// refused at a loop head and at a call (constants chosen by its bits, joined at the head,
/// would make it up again in an unknown that is taken for none).  A jump or a call through
/// one, or a stack pointer set from one, cannot be followed, and keeps nothing as before.
/// An address of the frame is as unknown as such a word, and a path that branched on one is
/// refused at a loop head and at a call alike (a loop that tests the stack pointer bit by
/// bit builds a frame address of constants).
///
/// What a routine is handed.  The registers at the entry, the words at and above the entry
/// stack pointer (the caller's frame: what it passes on the stack) and the words of world
/// memory are taken for words that are no address of the stack below the entry stack pointer,
/// where the routine's frame will be: a store through one of them, or through a word
/// computed or loaded from them, is a store elsewhere.  This is an assumption about the code
/// that ran before, which the routine's own code cannot show.  It is checked of the code that
/// is at hand, the caller: a caller analysed here is refused where a register, the flags or
/// a word of its frame that the callee reads (`Kept::args`) holds a frame address or an
/// arbitrary word, or where the callee reads a word of the frame the caller never stored to;
/// and the function under verification may rely only on registers independently shown
/// untouched where it hands the routine such a word (`keeps_at_call`). It is not checked
/// of world memory as the routine finds it, nor
/// of what the caller's own caller handed it: there it rests on the program (a pointer to an
/// object whose lifetime ended, or to no object, is no pointer a C program may use, and the
/// stack below the stack pointer holds no object).  No bound of an object is assumed: a
/// frame address handed to a callee, or left in world memory, keeps nothing.
///
/// What a callee hands back.  The same holds of what a callee leaves: a register it
/// returns with another value in, the flags, world memory.  A routine that returns with an
/// address of its frame (its caller's frame is next to it) or an arbitrary word in one of
/// r0-r3, r12 and lr, in the flags or the floating-point state, or in world memory, or
/// after a branch on one (its constants are chosen by that word's bits), is noted to
/// (`Kept::loose`), and its caller takes what it finds there after the call for an arbitrary
/// word, like the words under the stack pointer (world memory from then on, calls and loop
/// heads included).  The words of the caller's frame a routine may change (a store at or
/// above its entry stack pointer, or the stack pointer risen past them: `Kept::writes`) are
/// arbitrary words to the caller after the call, and a saved register read back from one is
/// not kept.  A callee nothing is known of (its analysis failed, or it keeps no register)
/// may store through an arbitrary word of its own, into the caller's frame: its caller
/// keeps nothing.
///
/// Calls.  A call from the routine to code of the image outside it (or a jump to it, a tail
/// call) is what every call is to the verifier (`Machine::finish_call`: r0-r3, r12, lr, the
/// flags and the caller-saved floating-point state are clobbered, the stack below the stack
/// pointer and world memory may be overwritten, the rest is kept as the procedure call
/// standard has it), except that the caller-saved registers the callee keeps, by this same
/// analysis one level down (at most `KEEPS_DEPTH` levels; a weak callee, or one that is no
/// function's entry, keeps nothing), keep their values.  Refused when some register or frame
/// word holds an address in the frame: the callee could store through it.  (See "What a
/// routine is handed" and "What a callee hands back" for the rest.)
///
/// A call back to the entry with a return address uses induction on the depth of
/// a returning execution (#177). Assume a set of registers survives each such call,
/// and check that every return leaves all of them unchanged, including returns
/// without a recursive call. If any are lost, repeat with the smaller set: a path
/// depending on a register a recursive call changes may now be possible. Only a
/// set that passes this check can be shared with callers. A branch back to the
/// entry without a link is still a loop, with its usual head state.
///
/// With `certify`, the solver's answers on the way are checked like those of a proof: a
/// rejected one is no answer, and the routine then keeps nothing.
///
/// What the analysis of a routine finds depends only on the image, the routine's address, the
/// level of calls it is entered at (`KEEPS_DEPTH` cuts deeper calls off) and `certify`: each
/// result is kept in `memo`, for the other calls to the routine, whichever function under
/// verification and whichever routine makes them.  (So the analysis of a routine that is
/// called from many places, or many times by a routine it is called from, is done once.)
fn code_keeps(image: &Image, memo: &KeepsMemo, addr: u32, certify: bool) -> Kept {
    code_keeps_at(image, memo, addr, certify, 0)
}

/// What `code_keeps` finds of a routine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Kept {
    /// The registers among r0-r3 and r12 (a bit each) that every return leaves as they were
    /// at the entry.
    pub(crate) keep: u16,
    /// Subset of `keep` proved without any assumption on the incoming
    /// words. Used only at calls from the function under verification.
    untouched: u16,
    /// Where a return may leave an address of the stack (see `code_keeps`, "What a callee
    /// hands back"): a bit for each of r0-r3, r12 and lr, `Kept::FLAGS`, `Kept::WORLD`.
    loose: u16,
    /// The words of its caller's frame the routine reads: bit i for the word 4*i bytes above
    /// the entry stack pointer, bit 31 for every word further up.
    args: u32,
    /// Those it may leave with other contents (it stores there, or lets the stack pointer
    /// rise past them), likewise.
    writes: u32,
}

impl Kept {
    /// The flags and the floating-point state.
    const FLAGS: u16 = 1 << 13;
    /// World memory.
    const WORLD: u16 = 1 << 15;
    /// Nothing is known of the routine: it keeps no register, and may store anywhere.
    const NOTHING: Kept = Kept {
        keep: 0,
        untouched: 0,
        loose: !0,
        args: !0,
        writes: !0,
    };
}

/// The words at and above the entry stack pointer `sp0` (the caller's frame) that the path
/// of `m` may have changed, as `Kept::writes` has them.
fn caller_words_changed(ctx: &mut Ctx, m: &Machine, sp0: T) -> u32 {
    let mut out = 0u32;
    for w in m.mem.private.get(&sp0).into_iter().flatten() {
        let size = match w.havoc {
            None => Some(w.size.max(1) as i64),
            Some(h) if crate::thumb::exec::released(w) => ctx.tm.as_const(h.size).map(|n| n as i64),
            // (What a call left under the stack pointer, which is never above the entry one
            // at a call.)
            Some(h) if crate::thumb::exec::unknown_stack(h.mem) => continue,
            Some(_) => None,
        };
        let at = ctx.tm.const_diff(w.addr, sp0).map(|d| d as u32 as i32 as i64);
        let (Some(d), Some(n)) = (at, size) else { return !0 };
        if !(0..=0x1_0000).contains(&n) {
            return !0;
        }
        let mut o = d.max(0) & !3;
        while o < d + n {
            out |= 1 << (o / 4).min(31);
            o += 4;
        }
    }
    out
}

/// A straight-line leaf can leave a register alone regardless of what
/// its arguments point to (#203). Check the instruction destinations,
/// including address writeback, independently of the symbolic run.
/// A register saved and restored through memory is *written*, so it
/// still needs the ordinary checks on what can alias the saved slot.
fn untouched_leaf(image: &Image, addr: u32, mut keep: u16) -> Option<u16> {
    use crate::thumb::{assembler::regs_of, decode::Op, decode::decode, exec::plain_op};

    let size = image.func_at(addr)?.size;
    let end = addr.checked_add(size)?;
    // Use the same bytes as each individual instruction fetch, even
    // when the image has overlapping segments or embedded data.
    if u64::from(end) > image.code_span(addr)?.1 {
        return None;
    }
    let mut code = image.read_const(addr, size)?;
    let mut pc = addr;
    while pc < end {
        let insn = decode(code, pc, false)?;
        if matches!(insn.op, Op::Bx { rm: 14 }) {
            return Some(keep);
        }
        let (read, written) = regs_of(&insn.op)?;
        if !plain_op(&insn.op) || read & (1 << 13) != 0 || written >> 13 != 0 {
            return None;
        }
        keep &= !written;
        code = code.get(insn.len as usize..)?;
        pc += u32::from(insn.len);
    }
    None
}

/// The registers of `kept.keep` a caller may rely on at a call whose state is `m`: only
/// `untouched` where the caller hands the routine a word of unknown stack contents, in
/// a register or in a word of its frame the routine reads (`Kept::args`).  The analysis of
/// the routine took what it is handed for words that are no address of its frame.
fn keeps_at_call(ctx: &mut Ctx, image: &Image, m: &Machine, kept: Kept) -> u16 {
    if kept.args >> 31 != 0 {
        return 0;
    }
    if kept.keep == kept.untouched {
        return kept.keep;
    }
    let mut handed: Vec<T> = m.regs[..13].to_vec();
    handed.extend(m.fregs);
    handed.extend(m.flags_id());
    handed.extend(m.fpflags_id());
    handed.push(m.ge_id());
    handed.retain(|&v| (v as usize) < ctx.tm.len());
    let mut init = image_init(image, m.mem.epoch, None);
    for i in (0..31).filter(|i| kept.args >> i & 1 == 1) {
        let a = ctx.tm.add_const(m.regs[13], 4 * i as u64);
        handed.push(ctx.mem_read(&m.mem, a, 4, &mut init));
    }
    if stack_garbage_among(ctx, m.sp0, &Loose::default(), &handed) {
        return kept.untouched;
    }
    kept.keep
}

/// The unknowns and the memories that stand for arbitrary words (see `stack_garbage`).
#[derive(Default)]
struct Loose {
    /// What stands for such a word at a loop head, or after a call.
    syms: HashSet<T>,
    /// The states of world memory (`Mem::epoch`) that may hold one.
    epochs: HashSet<u32>,
}

/// Levels of calls `code_keeps` follows into the routines a routine calls.
const KEEPS_DEPTH: u32 = 2;

/// What `code_keeps` knows at a loop head of the routine: each register (but the program
/// counter), and each word of the frame some path stored to (by offset from the entry stack
/// pointer), holds the value given on every arrival, or None for an unknown.
struct HeadState {
    regs: [Option<T>; 15],
    words: BTreeMap<i64, Option<T>>,
    /// The registers (a bit each) and the frame words that some arrival left a value read
    /// from unknown stack contents in (`stack_garbage`): where unknown, an arbitrary word.
    loose_regs: u16,
    loose_words: BTreeSet<i64>,
    /// Some arrival has world memory hold such a word.
    loose_world: bool,
}

fn code_keeps_at(image: &Image, memo: &KeepsMemo, addr: u32, certify: bool, depth: u32) -> Kept {
    let key = (addr, depth, certify);
    if let Some(&k) = memo.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return k;
    }
    // (What a recursive call is assumed to do: keep r0-r3 and r12, hand nothing back, read
    // nothing of its caller's frame.)
    let mut assumed = Kept {
        keep: 0x100f,
        untouched: 0,
        loose: 0,
        args: 0,
        writes: 0,
    };
    let mut k = loop {
        let mut recursive = false;
        let kept = code_keeps_run(image, memo, addr, certify, depth, assumed, &mut recursive);
        if !recursive || kept.keep == 0 {
            break kept;
        }
        // (By induction on the depth of the recursion, what was assumed holds of every call
        // when the run that assumed it finds no more.)
        let next = Kept {
            keep: kept.keep,
            untouched: 0,
            loose: assumed.loose | kept.loose,
            args: assumed.args | kept.args,
            writes: assumed.writes | kept.writes,
        };
        if next == assumed {
            break assumed;
        }
        assumed = next;
    };
    if depth == 0 && k.keep != 0 && k.args == 0 && k.writes == 0 {
        k.untouched = untouched_leaf(image, addr, k.keep).unwrap_or(0);
    }
    if std::env::var_os("CVERIF_DEBUG_KEEPS").is_some() {
        eprintln!(
            "keeps {addr:#x} depth {depth}: {:#06x} loose {:#06x} args {:#x} writes {:#x}",
            k.keep, k.loose, k.args, k.writes
        );
    }
    memo.lock().unwrap_or_else(|e| e.into_inner()).insert(key, k);
    k
}

fn code_keeps_run(
    image: &Image,
    memo: &KeepsMemo,
    addr: u32,
    certify: bool,
    depth: u32,
    assumed: Kept,
    recursive: &mut bool,
) -> Kept {
    const MAX_PATHS: usize = 64;
    const MAX_HEADS: usize = 8;
    let Some(end) = image.func_at(addr).map(|s| addr.wrapping_add(s.size.max(2))) else {
        return Kept::NOTHING;
    };
    // (`CVERIF_WORKPROF`: a run of its own, not the work of the function under way.)
    let _prof = crate::workprof::begin();
    let mut ctx = Ctx::new(Limits {
        max_depth: 12,
        max_steps: 2_000,
        ..Limits::default()
    });
    if certify {
        ctx.prover = crate::bv::Prover::configured(false, true);
    }
    ctx.set_budget(20_000, ctx.max_terms, None);
    let mut regs = [0 as T; 16];
    for (i, r) in regs.iter_mut().enumerate().take(13) {
        *r = ctx.named_sym(&format!("r{i}"), 32);
    }
    regs[13] = ctx.private_base("SP0");
    regs[14] = ctx.named_sym("LR0", 32);
    regs[15] = ctx.tm.konst(32, 0);
    let sp0 = regs[13];
    let mut keep = assumed.keep;
    // Where a return may leave an address of the stack (`Kept::loose`), and the words of the
    // caller's frame the routine's callees read (`Kept::args`).
    let (mut hands, mut args, mut writes) = (0u16, 0u32, 0u32);
    // A value fixed for the whole run (see above).
    let fixed =
        |ctx: &mut Ctx, v: T| ctx.tm.as_const(v).is_some() || regs.contains(&v) || ctx.tm.const_diff(v, sp0).is_some();
    // Computed from the address of the frame.
    let frame_addr = |ctx: &Ctx, v: T| !ctx.address_bases(v).is_empty();
    // The unknowns that stand for arbitrary words (see `stack_garbage`).
    let mut loose = Loose::default();
    let mut heads: Vec<(u32, HeadState)> = Vec::new();
    // Where paths are to be run from: the entry (None), or a loop head whose state changed.
    let mut work: Vec<Option<u32>> = vec![None];
    let (mut paths, mut round, mut calls) = (0usize, 0u32, 0usize);
    while let Some(start) = work.pop() {
        round += 1;
        let tag = format!("keeps.head{round}");
        let from_head = match start {
            None => None,
            Some(t) => {
                let h = &heads.iter().find(|h| h.0 == t).expect("a head to run from is known").1;
                let mut r = regs;
                for (i, v) in h.regs.iter().enumerate() {
                    r[i] = v.unwrap_or_else(|| {
                        let u = ctx.named_sym(&format!("{tag}.r{i}"), 32);
                        if h.loose_regs >> i & 1 == 1 {
                            loose.syms.insert(u);
                        }
                        u
                    });
                }
                // World memory: unknown contents of their own.
                let mut mem = Mem {
                    epoch: 0x4000_0000 + round,
                    ..Mem::default()
                };
                for (&o, v) in &h.words {
                    let v = v.unwrap_or_else(|| {
                        let u = ctx.named_sym(&format!("{tag}.w{o}"), 32);
                        if h.loose_words.contains(&o) {
                            loose.syms.insert(u);
                        }
                        u
                    });
                    let a = ctx.tm.add_const(sp0, o as u64);
                    ctx.mem_write(&mut mem, a, 4, v);
                }
                if h.loose_world {
                    loose.epochs.insert(mem.epoch);
                }
                Some((t, r, mem, h.loose_world))
            }
        };
        loop {
            ctx.restart(&[]);
            let mut m = Machine::new(&mut ctx, addr, regs);
            m.set_profile(image);
            // (Every backward jump ends the path, as an arrival at its target.)
            m.halt_back = Some(0);
            // World memory may hold an arbitrary word (a callee left one there).
            let mut loose_world = false;
            if let Some((t, r, mem, lw)) = &from_head {
                m.enter_generalised(&mut ctx, *t, *r, mem.clone(), &tag);
                loose_world = *lw;
            }
            // Follow internal branches, stopping at calls back to the entry.
            let classify = |a: u32| {
                if a == addr {
                    Callee::OnCall(format!("{a}"))
                } else if a > addr && a < end {
                    Callee::Internal
                } else {
                    Callee::External(format!("{a}"))
                }
            };
            loop {
                let r = m.run(&mut ctx, image, regs[14], &classify);
                writes |= caller_words_changed(&mut ctx, &m, sp0);
                // (A frame address stored to world memory: a store through a pointer of
                // unknown origin, or the callee's, could land in the frame.)
                if m.mem.world.iter().any(|w| frame_addr(&ctx, w.val)) {
                    return Kept::NOTHING;
                }
                // (A store through an arbitrary word: it may be an address in the frame,
                // which this store is not seen to land in.)
                if m.mem.world.iter().any(|w| stack_garbage(&mut ctx, sp0, &loose, w.addr)) {
                    return Kept::NOTHING;
                }
                // (World memory is forgotten at a loop head and at a call: an arbitrary word
                // stored there would be loaded back as a word of world memory.)
                if matches!(r, Ok(Exit::Cut(_) | Exit::Call { .. })) {
                    if m.mem.world.iter().any(|w| stack_garbage(&mut ctx, sp0, &loose, w.val)) {
                        return Kept::NOTHING;
                    }
                    // (So are the flags and the floating-point registers at a loop head, and
                    // a callee is given them: neither a frame address nor an arbitrary word
                    // may be there.  Nor may the path have branched on an arbitrary word:
                    // what a loop, or a chain of calls, builds of constants chosen by its
                    // bits is that word, in unknowns that are taken for none.)
                    let mut carried: Vec<T> = m.fregs.to_vec();
                    carried.extend(m.flags_id());
                    carried.extend(m.fpflags_id());
                    carried.push(m.ge_id());
                    carried.retain(|&v| (v as usize) < ctx.tm.len());
                    if carried
                        .iter()
                        .any(|&v| frame_addr(&ctx, v) || stack_garbage(&mut ctx, sp0, &loose, v))
                    {
                        return Kept::NOTHING;
                    }
                    // (Nor on an address of the frame, which is as unknown as such a word.)
                    let conds = ctx.pc.clone();
                    if conds
                        .iter()
                        .any(|&c| frame_addr(&ctx, c) || stack_garbage(&mut ctx, sp0, &loose, c))
                    {
                        return Kept::NOTHING;
                    }
                }
                match r {
                    Ok(Exit::Return) if m.regs[13] == sp0 => {
                        for i in [0usize, 1, 2, 3, 12] {
                            if m.regs[i] != regs[i] {
                                keep &= !(1 << i);
                            }
                        }
                        // What the return hands back that may be an address of the stack: an
                        // address of this frame (its caller's frame is next to it) or an
                        // arbitrary word, in a register the caller takes a new value from, in
                        // the flags or in world memory; all of them where the path branched
                        // on one (the constants it returns are chosen by its bits).
                        let at_return = m.regs;
                        for (i, &v) in at_return.iter().enumerate().take(15) {
                            if i != 13 && (frame_addr(&ctx, v) || stack_garbage(&mut ctx, sp0, &loose, v)) {
                                // (A callee-saved register is taken to come back unchanged.)
                                if !matches!(i, 0..=3 | 12 | 14) {
                                    return Kept::NOTHING;
                                }
                                hands |= 1 << i;
                            }
                        }
                        let mut carried: Vec<T> = m.fregs.to_vec();
                        carried.extend(m.flags_id());
                        carried.extend(m.fpflags_id());
                        carried.push(m.ge_id());
                        carried.retain(|&v| (v as usize) < ctx.tm.len());
                        if carried
                            .iter()
                            .any(|&v| frame_addr(&ctx, v) || stack_garbage(&mut ctx, sp0, &loose, v))
                        {
                            hands |= Kept::FLAGS;
                        }
                        if loose_world || m.mem.world.iter().any(|w| stack_garbage(&mut ctx, sp0, &loose, w.val)) {
                            hands |= Kept::WORLD;
                        }
                        let conds = ctx.pc.clone();
                        if conds
                            .iter()
                            .any(|&c| frame_addr(&ctx, c) || stack_garbage(&mut ctx, sp0, &loose, c))
                        {
                            hands = !0;
                        }
                        break;
                    }
                    // (A run that stays here for ever never returns, nor one that traps: a UDF,
                    // or an access that may be misaligned on the way, see
                    // `Machine::align_fault`, whose other way is a run of its own.)
                    Ok(Exit::Hang | Exit::Trap) => break,
                    Ok(Exit::Cut(t)) => {
                        let Some(arrival) = head_arrival(&mut ctx, image, &m, sp0, &heads, t) else {
                            return Kept::NOTHING;
                        };
                        let changed = match heads.iter_mut().find(|h| h.0 == t) {
                            Some(h) => {
                                let Some(changed) = head_join(&mut ctx, &mut h.1, &arrival, &fixed, &frame_addr) else {
                                    return Kept::NOTHING;
                                };
                                let world = loose_world && !h.1.loose_world;
                                h.1.loose_world |= loose_world;
                                changed | world | head_loosen(&mut ctx, &mut h.1, &arrival, sp0, &loose)
                            }
                            None => {
                                if heads.len() >= MAX_HEADS {
                                    return Kept::NOTHING;
                                }
                                let mut h = HeadState {
                                    regs: [None; 15],
                                    words: BTreeMap::new(),
                                    loose_regs: 0,
                                    loose_words: BTreeSet::new(),
                                    loose_world,
                                };
                                for (i, &v) in arrival.0.iter().enumerate() {
                                    if fixed(&mut ctx, v) {
                                        h.regs[i] = Some(v);
                                    } else if frame_addr(&ctx, v) {
                                        return Kept::NOTHING;
                                    }
                                }
                                for (&o, &v) in &arrival.1 {
                                    if fixed(&mut ctx, v) {
                                        h.words.insert(o, Some(v));
                                    } else if frame_addr(&ctx, v) {
                                        return Kept::NOTHING;
                                    } else {
                                        h.words.insert(o, None);
                                    }
                                }
                                head_loosen(&mut ctx, &mut h, &arrival, sp0, &loose);
                                heads.push((t, h));
                                true
                            }
                        };
                        if changed && !work.contains(&Some(t)) {
                            work.push(Some(t));
                        }
                        break;
                    }
                    Ok(Exit::Call { name }) => {
                        let Ok(callee) = name.parse::<u32>() else {
                            return Kept::NOTHING;
                        };
                        if callee != addr && depth >= KEEPS_DEPTH {
                            return Kept::NOTHING;
                        }
                        let weak = image
                            .func_at(callee)
                            .is_none_or(|s| image.meta.weak_funcs.contains(&s.name));
                        if weak || !m.mem.exposed.is_empty() || !m.plain_call() {
                            return Kept::NOTHING;
                        }
                        // (The callee could store through an address in the frame, or through
                        // an arbitrary word, which may be one.)
                        if (0..13)
                            .any(|i| frame_addr(&ctx, m.regs[i]) || stack_garbage(&mut ctx, sp0, &loose, m.regs[i]))
                        {
                            return Kept::NOTHING;
                        }
                        let Some(words) = frame_words(&mut ctx, image, &m, sp0, &[]) else {
                            return Kept::NOTHING;
                        };
                        if words.values().any(|&v| frame_addr(&ctx, v)) {
                            return Kept::NOTHING;
                        }
                        let kept = if callee == addr {
                            *recursive = true;
                            assumed
                        } else {
                            code_keeps_at(image, memo, callee, certify, depth + 1)
                        };
                        // (A callee nothing is known of may store through an arbitrary word
                        // of its own, into this frame.)
                        if kept.keep == 0 {
                            return Kept::NOTHING;
                        }
                        // The words the callee reads above its entry stack pointer: this
                        // routine's caller's, which this routine then reads too, or words of
                        // this frame, which must have been stored to since the entry, and
                        // with no arbitrary word (the callee takes them for words that are no
                        // address of its frame).
                        let Some(top) = ctx.tm.const_diff(m.regs[13], sp0).map(|d| d as u32 as i32 as i64) else {
                            return Kept::NOTHING;
                        };
                        // (Under the entry stack pointer: what a call leaves under the stack
                        // pointer is then no word of the caller's.)
                        if top > 0 || top % 4 != 0 || kept.writes >> 31 != 0 {
                            return Kept::NOTHING;
                        }
                        let mut read: Vec<i64> = (0..31)
                            .filter(|i| kept.args >> i & 1 == 1)
                            .map(|i| top + 4 * i)
                            .collect();
                        if kept.args >> 31 != 0 {
                            // (Words without bound: every word of this frame, and beyond.)
                            args = !0;
                            read.extend((top + 124..0).step_by(4));
                        }
                        for o in read {
                            match words.get(&o) {
                                Some(&v) if stack_garbage(&mut ctx, sp0, &loose, v) => return Kept::NOTHING,
                                Some(_) => {}
                                None if o >= 0 => args |= 1 << (o / 4).min(31),
                                None => return Kept::NOTHING,
                            }
                        }
                        calls += 1;
                        let before = m.regs;
                        let frame = |m: &Machine| -> Vec<T> {
                            (m.mem.private.get(&sp0).into_iter().flatten()).map(|w| w.val).collect()
                        };
                        let state = |ctx: &Ctx, m: &Machine| -> Vec<T> {
                            let mut c: Vec<T> = m.fregs.to_vec();
                            c.extend(m.flags_id());
                            c.extend(m.fpflags_id());
                            c.push(m.ge_id());
                            c.retain(|&v| (v as usize) < ctx.tm.len());
                            c
                        };
                        let stored = unknowns(&ctx, &frame(&m));
                        let carried = unknowns(&ctx, &state(&ctx, &m));
                        m.finish_call(&mut ctx, 5000 + calls, None, None);
                        // (What the call left in the words under the stack pointer: unknowns
                        // that stand for arbitrary words.)
                        loose.syms.extend(unknowns(&ctx, &frame(&m)).difference(&stored));
                        // (And what the callee hands back that may be an address of the
                        // stack: see the return, above.)
                        for i in [0usize, 1, 2, 3, 12, 14] {
                            if kept.loose >> i & 1 == 1 {
                                loose.syms.insert(m.regs[i]);
                            }
                        }
                        if kept.loose & Kept::FLAGS != 0 {
                            let after = unknowns(&ctx, &state(&ctx, &m));
                            loose.syms.extend(after.difference(&carried));
                        }
                        // (The words above its entry stack pointer the callee may change
                        // hold any word from here on.)
                        for i in (0..31).filter(|i| kept.writes >> i & 1 == 1) {
                            let u = ctx.named_sym(&format!("keeps.call{calls}.w{i}"), 32);
                            loose.syms.insert(u);
                            let a = ctx.tm.add_const(m.regs[13], 4 * i as u64);
                            ctx.mem_write(&mut m.mem, a, 4, u);
                        }
                        for i in [0usize, 1, 2, 3, 12] {
                            if kept.keep >> i & 1 == 1 {
                                m.regs[i] = before[i];
                            }
                        }
                        m.mem.world.clear();
                        m.mem.epoch = 0x2000_0000 + calls as u32;
                        loose_world |= kept.loose & Kept::WORLD != 0;
                        if loose_world {
                            loose.epochs.insert(m.mem.epoch);
                        }
                    }
                    _ => return Kept::NOTHING,
                }
            }
            paths += 1;
            if ctx.prover.cert.failure.is_some() || keep == 0 || paths > MAX_PATHS {
                return Kept::NOTHING;
            }
            if !ctx.next_path() {
                break;
            }
        }
    }
    // The words of the caller's frame the routine's own code reads: the reads of the stack
    // as it was at the entry, at and above the entry stack pointer.
    for x in 0..ctx.tm.len() as T {
        if let crate::term::Node::Load(mem, at) = *ctx.tm.node(x)
            && mem == crate::sym::UNINIT_EPOCH
            && ctx.region(at).is_some()
        {
            match ctx.tm.const_diff(at, sp0).map(|d| d as u32 as i32 as i64) {
                Some(d) if d >= 0 => args |= 1 << (d / 4).min(31),
                Some(_) => {}
                None => args = !0,
            }
        }
    }
    Kept {
        keep,
        untouched: 0,
        loose: hands,
        args,
        writes,
    }
}

/// Does `v` depend on a word read from stack memory whose contents are unknown?  Such a word
/// is arbitrary: it may be any address, one in the routine's frame included (the address of a
/// slot a register is saved in, left there by this run or by code that ran before), so a
/// store through it is not a store to world memory (see `code_keeps`).  These are: a read of
/// bytes below the entry stack pointer that nothing stored to since the entry, a read of the
/// bytes the stack pointer rose past or of those under it at a call (`unknown_stack`), an
/// unknown of `loose` (what stands for such a word at a loop head, or after a call), and
/// what is loaded through an address that depends on one (it may be read from the frame,
/// which may hold an address of the frame).  The bytes at and above the entry stack pointer
/// are the caller's: what it passes on the stack, a word like those it passes in registers.
fn stack_garbage(ctx: &mut Ctx, sp0: T, loose: &Loose, v: T) -> bool {
    stack_garbage_among(ctx, sp0, loose, &[v])
}

/// `stack_garbage` of any of `vs` (what they share is looked at once).
fn stack_garbage_among(ctx: &mut Ctx, sp0: T, loose: &Loose, vs: &[T]) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vs.to_vec();
    while let Some(x) = stack.pop() {
        if !seen.insert(x) {
            continue;
        }
        if loose.syms.contains(&x) {
            return true;
        }
        if let crate::term::Node::Load(mem, at) = *ctx.tm.node(x) {
            if crate::thumb::exec::unknown_stack(mem) || loose.epochs.contains(&mem) {
                return true;
            }
            if ctx.region(at).is_some() {
                // (Private memory read as it was at the entry.)
                match ctx.tm.const_diff(at, sp0) {
                    Some(d) if d as u32 as i32 >= 0 => continue,
                    _ => return true,
                }
            }
        }
        crate::bv::Prover::push_children(ctx.tm.node(x), &mut stack);
    }
    false
}

/// The unknowns the values `vs` are made of.
fn unknowns(ctx: &Ctx, vs: &[T]) -> HashSet<T> {
    let mut out = HashSet::new();
    let mut seen = HashSet::new();
    let mut stack = vs.to_vec();
    while let Some(x) = stack.pop() {
        if !seen.insert(x) {
            continue;
        }
        let n = ctx.tm.node(x);
        if matches!(n, crate::term::Node::Sym(_)) {
            out.insert(x);
        }
        crate::bv::Prover::push_children(n, &mut stack);
    }
    out
}

/// Note in a loop head's state the registers and frame words an arrival leaves a word of
/// unknown stack contents in (`stack_garbage`): whether the state changed.
fn head_loosen(ctx: &mut Ctx, h: &mut HeadState, arrival: &([T; 15], BTreeMap<i64, T>), sp0: T, loose: &Loose) -> bool {
    let mut changed = false;
    for (i, &v) in arrival.0.iter().enumerate() {
        if h.loose_regs >> i & 1 == 0 && stack_garbage(ctx, sp0, loose, v) {
            h.loose_regs |= 1 << i;
            changed = true;
        }
    }
    for (&o, &v) in &arrival.1 {
        if !h.loose_words.contains(&o) && stack_garbage(ctx, sp0, loose, v) {
            h.loose_words.insert(o);
            changed = true;
        }
    }
    changed
}

/// The words of the frame stored to on the path of `m` or that the stack pointer rose past
/// (and those `also` lists), at constant offsets from the entry stack pointer, with their
/// values; None if a store to the frame is not at a constant offset, or is conditional, or
/// the stack pointer rose past a frame address stored before or by a distance that is not
/// known, or memory other than the frame is private (see `code_keeps`).
fn frame_words(ctx: &mut Ctx, image: &Image, m: &Machine, sp0: T, also: &[i64]) -> Option<BTreeMap<i64, T>> {
    if m.mem.private.keys().any(|&k| k != sp0) {
        return None;
    }
    /// Bytes of the largest released range that is taken word by word.
    const MAX_RELEASED: i64 = 4096;
    let mut offs: BTreeSet<i64> = also.iter().copied().collect();
    let log = m.mem.private.get(&sp0).map(|l| l.as_slice()).unwrap_or_default();
    for (i, w) in log.iter().enumerate() {
        if w.guard.is_some() {
            return None;
        }
        let d = ctx.tm.const_diff(w.addr, sp0)? as u32 as i32 as i64;
        let size = match w.havoc {
            None => w.size.max(1) as i64,
            // The bytes the stack pointer rose past (a `pop`, `add sp`): a range of unknown
            // contents at a known place, whose words are frame words like those stored to.
            Some(h) if crate::thumb::exec::released(w) => {
                let n = ctx.tm.as_const(h.size)? as i64;
                if !(0..=MAX_RELEASED).contains(&n) {
                    return None;
                }
                if n == 0 {
                    continue;
                }
                // (A frame address stored there before would be forgotten.)
                for old in &log[..i] {
                    if old.havoc.is_some() || ctx.address_bases(old.val).is_empty() {
                        continue;
                    }
                    let o = ctx.tm.const_diff(old.addr, sp0)? as u32 as i32 as i64;
                    if o < d + n && d < o + old.size.max(1) as i64 {
                        return None;
                    }
                }
                n
            }
            Some(_) => return None,
        };
        let (lo, hi) = (d.div_euclid(4), (d + size - 1).div_euclid(4));
        offs.extend((lo..=hi).map(|o| o * 4));
    }
    let mut out = BTreeMap::new();
    for o in offs {
        let a = ctx.tm.add_const(sp0, o as u64);
        let mut init = image_init(image, m.mem.epoch, None);
        out.insert(o, ctx.mem_read(&m.mem, a, 4, &mut init));
    }
    Some(out)
}

/// The state of `m` on its arrival at the loop head `t` (see `code_keeps`): its registers
/// (but the program counter) and the words of the frame stored to, on this path or on the
/// arrivals before.  None where nothing is to be kept.
fn head_arrival(
    ctx: &mut Ctx,
    image: &Image,
    m: &Machine,
    sp0: T,
    heads: &[(u32, HeadState)],
    t: u32,
) -> Option<([T; 15], BTreeMap<i64, T>)> {
    if !m.plain_state() || !m.mem.exposed.is_empty() {
        return None;
    }
    let before: Vec<i64> = heads
        .iter()
        .find(|h| h.0 == t)
        .map(|h| h.1.words.keys().copied().collect())
        .unwrap_or_default();
    let words = frame_words(ctx, image, m, sp0, &before)?;
    let mut r = [0 as T; 15];
    r.copy_from_slice(&m.regs[..15]);
    Some((r, words))
}

/// Join an arrival into a loop head's state: whether the state changed, or None where a value
/// computed from the frame's address would be forgotten (see `code_keeps`).
fn head_join(
    ctx: &mut Ctx,
    h: &mut HeadState,
    arrival: &([T; 15], BTreeMap<i64, T>),
    fixed: &dyn Fn(&mut Ctx, T) -> bool,
    frame_addr: &dyn Fn(&Ctx, T) -> bool,
) -> Option<bool> {
    let mut changed = false;
    let mut join = |ctx: &mut Ctx, old: Option<Option<T>>, v: T| -> Option<Option<T>> {
        let new = match old {
            Some(Some(a)) if a == v => Some(a),
            None if fixed(ctx, v) => Some(v),
            _ => None,
        };
        if new.is_none() && (frame_addr(ctx, v) || old.flatten().is_some_and(|a| frame_addr(ctx, a))) {
            return None;
        }
        changed |= old != Some(new);
        Some(new)
    };
    for (i, &v) in arrival.0.iter().enumerate() {
        h.regs[i] = join(ctx, Some(h.regs[i]), v)?;
    }
    for (&o, &v) in &arrival.1 {
        let new = join(ctx, h.words.get(&o).copied(), v)?;
        h.words.insert(o, new);
    }
    Some(changed)
}

/// Calls that may return a second time (`setjmp`, MicroPython's `nlr_push`).
///
/// Such a call is modelled as an ordinary call to unknown code that returns an unknown value,
/// and each path that continues from it is proved like any other.  That proof is about the
/// *first* return.  The second return — a callee of a later call jumps back — resumes the same
/// code in a state that differs from the one the proof started from, and the proof carries
/// over only as far as the two states agree on what the path uses:
///
/// * Callee-saved registers and the stack pointer are those of the first return: restoring
///   them is the contract of the routine (assumed, it is assembly).  Caller-saved registers
///   and flags are unknown in both.
/// * World memory is whatever the code that ran in between left there.  The proof assumes
///   nothing about it (every call havocs it), and the two sides agree on it because the paths
///   that ran in between were proved up to the call that jumped.
/// * Locals whose address the callee can reach hold unknown but equal contents on both sides.
/// * The source's other locals hold their values of the first return if the program did not
///   modify them since, and indeterminate values otherwise (C11 7.13.2.1p3): assuming the old
///   values, as the proof does, is one of the behaviours the standard allows.
/// * The binary's stack frame is *not* restored.  A slot the path reads after the call must
///   therefore still hold what it held at the first return: no path may store to it between
///   the first return and a later call.  This is checked here, across all paths of the
///   function; a function for which it fails (a compiler unaware of the second return reusing
///   a slot) is not reported as proved.
/// * Except for the locals of the function whose value at the second return is *modelled*:
///   volatile locals, which then have the value last stored (C11 7.13.2.1p3), and locals
///   assigned after the call whose frame cell the binary updates.  For each such local `x` in
///   frame cell `c` (`rt_probe` decides which cell): on the path of the second return, the
///   source's `x` and the binary's `c` both hold one unknown `u` (`CExec::rt_locals`), and at
///   every call that may jump back — every call after the first return, and every call of a
///   path that starts inside a loop — `c` must hold the value of `x` (`rt_check`), unless `x`
///   is not volatile and was assigned since the latest such call (its value is then
///   indeterminate after the jump, any value will do).  So at the jump `c` holds `x` or `x`
///   may be anything, and both are `u` for some `u`.  Reads of `c` after the call are not
///   subject to the check of the previous point.  A volatile local that is not modelled and
///   is both read after such a call and written before a later one keeps the function from
///   being proved (`rt_volatile_stale`).
/// * Inside a loop proved by induction (`loops`), a call made in an earlier iteration may
///   return a second time after any store of a later one: every path that starts at a loop
///   head records its stores under `RT_ANY`, which the check holds against the reads after
///   every such call.  A path on which the call may have returned a second time and that
///   arrives at a loop head is proved to satisfy the relation there in the state of the
///   first return; the frame cells the relation constrains count as read after the call
///   (`loops::rt_arrivals_read`).
/// * The call may be made by a function inlined into the one under verification (or followed
///   into, on both sides).  The argument is the same, with one more fact: once the source
///   activation that made the call has ended, jumping back to it is undefined (C11
///   7.13.2.1p2).  So only stores and calls made before that activation ends can precede a
///   second return; what the code does to the stack afterwards is not held against it.  The
///   reads after the call are all checked, whichever activation makes them.
struct RtPath {
    /// Address the call returns to (`RT_ANY` for a path that starts inside a loop: see
    /// `record_rt`).
    site: u32,
    name: String,
    /// Stack ranges (offset from the entry stack pointer, size) the path reads after the call
    /// without having written them since, if the call may have returned a non-zero value on
    /// it (a second return never yields zero).
    reads: Vec<(i64, u8)>,
    reads_unknown: bool,
    /// Stack ranges the path stores to after the call and before a later call.
    writes: Vec<(i64, u8)>,
    writes_unknown: bool,
    /// The highest stack pointer (offset from the entry stack pointer) at a later call:
    /// whatever lies below it then is the callee's to overwrite.
    freed: i64,
}

/// The site of the paths that start inside a loop: what they store may precede a second
/// return of any call made in an earlier iteration.
const RT_ANY: u32 = u32::MAX;

/// A call that may return twice, made on the current path.
struct RtSite {
    /// Address the call returns to.
    site: u32,
    /// Position in the machine's trace of stack accesses after the call.
    at: usize,
    name: String,
    /// The symbol standing for the value returned.
    ret: Option<T>,
    /// Index of the event.
    ev: usize,
    /// Frame cells (offset from the entry stack pointer, size) holding locals whose value at
    /// the second return the path models (see `CExec::rt_model`): their reads are not
    /// subject to the check of `rt_conflict`.
    modelled: Vec<(i64, u8)>,
    /// Frame ranges reachable by this call. A local handed out only later
    /// cannot justify a read of the same slot just after this call.
    escaped: Vec<(i64, i64)>,
}

/// Where the binary keeps the locals of the source whose value at a second return is modelled
/// (see `RtPath`): (source slot, size, offset from the entry stack
/// pointer).  Decided once per function, before the paths are explored (`rt_probe`).
type RtMap = Vec<(u32, u8, i64)>;

/// Record what a finished path did to the frame after each call that may return twice.  A
/// path that starts inside a loop (`step`) also records every store and call it makes under
/// `RT_ANY`: a call made in an earlier iteration may return a second time after them.
/// Returns, for each such call after which the path arrives at a loop head having read
/// nothing since (it may be the second return), the call and the frame cells written since.
fn record_rt(
    ctx: &mut Ctx,
    job: &Job,
    m: &Machine,
    sites: &[RtSite],
    ended: &[(usize, usize)],
    k: usize,
    step: bool,
) -> Vec<RtReader> {
    let Some(trace) = &m.trace else { return Vec::new() };
    let mut readers = Vec::new();
    if step {
        let mut p = RtPath {
            site: RT_ANY,
            name: String::new(),
            reads: Vec::new(),
            reads_unknown: false,
            writes: Vec::new(),
            writes_unknown: false,
            freed: i64::MIN,
        };
        for a in trace {
            match (a.write, a.off) {
                (true, Some(o)) if a.size == 0 => p.freed = p.freed.max(o),
                (true, Some(o)) => p.writes.push((o, a.size)),
                (true, None) => p.writes_unknown = true,
                (false, _) => {}
            }
        }
        job.rt.borrow_mut().push(p);
    }
    for s in sites {
        // Once the activation that made the call has ended in the source, a jump back to it
        // is undefined: only what happens before that can precede a second return.
        let k = (ended.iter().find(|e| e.0 == s.ev)).map_or(k, |e| e.1.min(k));
        let reader = match s.ret {
            Some(r) => {
                let z = ctx.tm.konst(ctx.tm.width(r), 0);
                let zero = ctx.tm.eq(r, z);
                !ctx.implied(zero)
            }
            None => true,
        };
        let mut p = RtPath {
            site: s.site,
            name: s.name.clone(),
            reads: Vec::new(),
            reads_unknown: false,
            writes: Vec::new(),
            writes_unknown: false,
            freed: i64::MIN,
        };
        let mut after = RtReader {
            site: s.site,
            name: s.name.clone(),
            written: Vec::new(),
            modelled: s.modelled.clone(),
            escaped: s.escaped.clone(),
        };
        for a in &trace[s.at..] {
            match (a.write, a.off) {
                // A later call (see `mark_call`): the stack pointer there.
                (true, Some(o)) if a.size == 0 => {
                    if (a.ev as usize) < k {
                        p.freed = p.freed.max(o)
                    }
                }
                (true, Some(o)) => {
                    after.written.push((o, o + a.size as i64));
                    if (a.ev as usize) < k {
                        p.writes.push((o, a.size));
                    }
                }
                (true, None) => p.writes_unknown |= (a.ev as usize) < k,
                (false, Some(o)) => {
                    if reader {
                        p.reads.extend(after.read(o, a.size));
                    }
                }
                (false, None) => p.reads_unknown |= reader,
            }
        }
        if reader {
            readers.push(after);
        }
        job.rt.borrow_mut().push(p);
    }
    readers
}

/// A path that arrives at a loop head after a call that may have returned a second time on
/// it: the relation of the loop head then describes a state that was computed from the
/// first return.  The frame cells the relation constrains are read there (see
/// `loops::rt_arrivals_read`).
#[derive(Clone)]
struct RtReader {
    site: u32,
    name: String,
    /// Frame cells the path wrote after the call: [start, end) offsets.
    written: Vec<(i64, i64)>,
    modelled: Vec<(i64, u8)>,
    /// Frame cells of objects the callee can reach: [start, end) offsets.
    escaped: Vec<(i64, i64)>,
}

impl RtReader {
    /// A word load (including a pop) can span several narrow members and
    /// padding. Check every byte not already accounted for on this path.
    fn read(&self, off: i64, size: u8) -> impl Iterator<Item = (i64, u8)> + '_ {
        (off..off + i64::from(size)).filter_map(|at| {
            let covered = |r: &(i64, i64)| at >= r.0 && at < r.1;
            let modelled = self.modelled.iter().any(|&(d, n)| at >= d && at < d + i64::from(n));
            (!modelled && !self.written.iter().any(covered) && !self.escaped.iter().any(covered)).then_some((at, 1))
        })
    }

    /// Record the reads of the frame cells a relation constrains at the loop head.
    fn record(&self, job: &Job, cells: &[(i64, u8)]) {
        let reads: Vec<(i64, u8)> = cells.iter().flat_map(|&(o, n)| self.read(o, n)).collect();
        if !reads.is_empty() {
            job.rt.borrow_mut().push(RtPath {
                site: self.site,
                name: self.name.clone(),
                reads,
                reads_unknown: false,
                writes: Vec::new(),
                writes_unknown: false,
                freed: i64::MIN,
            });
        }
    }
}

/// Does some path read, after a call that may return twice, a stack slot that a path
/// overwrites between the first return and a later call?
fn rt_conflict(paths: &[RtPath]) -> Option<String> {
    for p in paths {
        let same = || paths.iter().filter(|q| q.site == p.site || q.site == RT_ANY);
        let any_write = same().any(|q| q.writes_unknown || q.freed != i64::MIN || !q.writes.is_empty());
        let hit = if p.reads_unknown && any_write || !p.reads.is_empty() && same().any(|q| q.writes_unknown) {
            Some("a computed stack address".to_string())
        } else {
            p.reads.iter().find_map(|&(o, n)| {
                (same().any(|q| o < q.freed)
                    || same()
                        .flat_map(|q| q.writes.iter())
                        .any(|&(w, wn)| o < w + wn as i64 && w < o + n as i64))
                .then(|| format!("offset {o} from the entry stack pointer"))
            })
        };
        if let Some(at) = hit {
            return Some(format!(
                "{} may return a second time: the code after it reads the stack frame at {at}, which the function overwrites or releases before a later call (the frame is not restored by the jump back)",
                p.name
            ));
        }
    }
    None
}

/// Where the binary keeps, at a call that may return twice, the locals of the source listed
/// with their values (`CExec::rt_locals`): the frame cell of the local's size that holds a
/// value provably equal to the local's and that no other local claims.  A local whose value
/// may be the address of a private object is not placed (its value after the second return
/// would be a pointer the model does not see as one).
///
/// A local that is not volatile is placed only if the function's code has more than one
/// store to its cell (as addressed from the stack pointer of the call).  The model is needed
/// only where the cell changes after the call; otherwise the value of the first return is the
/// one the cell has, and placing a local in a cell that merely held a copy of it at the call
/// would fail the checks at later calls.  (Whatever is chosen, the checks keep it sound.)
fn rt_find(ctx: &mut Ctx, job: &Job, m: &Machine, locals: &[crate::c::exec::RtLocal]) -> RtMap {
    let sp0 = job.regs[13];
    let here = ctx.tm.const_diff(m.regs[13], sp0).map(|d| d as u32 as i32 as i64);
    let stores = sp_stores(job.image, job.entry);
    let f = &job.prog.funcs[job.fid as usize];
    let mut cells: BTreeSet<(i64, u8)> = BTreeSet::new();
    for w in m.mem.private.get(&sp0).into_iter().flatten() {
        if w.havoc.is_none()
            && w.guard.is_none()
            && let Some((b, off)) = ctx.private_split(w.addr)
            && b == sp0
            && let Some(o) = ctx.tm.as_const(off)
        {
            cells.insert((o as u32 as i32 as i64, w.size));
        }
    }
    let mut found: Vec<(u32, u8, i64)> = Vec::new();
    let mut claimed: Vec<(i64, u8)> = Vec::new();
    for &(i, size, old, _) in locals {
        if loops::may_point_private(ctx, old) {
            continue;
        }
        // Additional slots following the locals are volatile members.
        let volatile = f.locals.get(i as usize).is_none_or(|l| job.prog.is_volatile(l.ty));
        let mut hits = Vec::new();
        for &(o, n) in &cells {
            if n != size {
                continue;
            }
            if !volatile && here.is_none_or(|d| stores.iter().filter(|&&s| s == o - d).count() < 2) {
                continue;
            }
            let v = rt_cell(ctx, job, m, o, size);
            let eq = ctx.tm.eq(v, old);
            if v == old || ctx.implied(eq) {
                hits.push(o);
            }
        }
        if let [o] = hits[..] {
            // A word and a narrower cell starting inside it cannot hold
            // two independent unknowns on the second return.
            let overlaps = |d: i64, n: u8| d < o + i64::from(size) && o < d + i64::from(n);
            if claimed.iter().any(|&(d, n)| overlaps(d, n)) {
                found.retain(|&(_, n, d)| !overlaps(d, n));
            } else {
                found.push((i, size, o));
            }
            claimed.push((o, size));
        }
    }
    found
}

/// The offsets from the stack pointer of the function's stores to its frame (`str`, `strh`,
/// `strb`, `strd` with the stack pointer as base and no write-back), one per store.
fn sp_stores(image: &Image, addr: u32) -> Vec<i64> {
    use crate::thumb::decode::{Addr, Offset, Op, decode};
    let mut out = Vec::new();
    let Some(f) = image.func_at(addr & !1) else { return out };
    let (mut a, end) = (f.addr, f.addr + f.size);
    while a < end {
        if image.is_data_in_code(a) {
            a += 2;
            continue;
        }
        let Some(insn) = image
            .read(a, 4)
            .or_else(|| image.read(a, 2))
            .and_then(|b| decode(b, a, false))
        else {
            break;
        };
        let base = |addr: &Addr| match *addr {
            Addr::Base {
                rn: 13,
                offset: Offset::Imm(o),
                index: true,
                wback: false,
            } => Some(o as i64),
            _ => None,
        };
        match &insn.op {
            Op::Store { addr, .. } => out.extend(base(addr)),
            Op::StoreDual { addr, .. } => {
                if let Some(o) = base(addr) {
                    out.extend([o, o + 4]);
                }
            }
            _ => {}
        }
        a += insn.len as u32;
    }
    out
}

/// The binary's frame cell `off` bytes from the entry stack pointer.
fn rt_cell(ctx: &mut Ctx, job: &Job, m: &Machine, off: i64, size: u8) -> T {
    let a = ctx.tm.add_const(job.regs[13], off as u64);
    let mut init = image_init(job.image, m.mem.epoch, None);
    ctx.mem_read(&m.mem, a, size, &mut init)
}

/// At a call: the frame cell of each modelled local holds the value the source's local has.
/// The callee may jump back to a call that may return twice, whose second return the paths
/// after it model with the local and the cell holding the same unknown value (see `RtPath`).
fn rt_check(ctx: &mut Ctx, job: &Job, m: &Machine, map: &RtMap, vals: &[(u32, T)], what: &str) -> R<()> {
    for &(i, v) in vals {
        let Some(&(_, size, off)) = map.iter().find(|x| x.0 == i) else {
            continue;
        };
        let cell = rt_cell(ctx, job, m, off, size);
        let eq = ctx.tm.eq(cell, v);
        if loops::may_point_private(ctx, v) || cell != v && !ctx.implied(eq) {
            let f = &job.prog.funcs[job.fid as usize];
            let name = job.rt_cands.members.name(f, i);
            return Err(Stop::Inconclusive(format!(
                "a call may return a second time, and at {what} the binary's frame at offset {off} from the entry stack pointer may not hold the value of `{name}`, which the model of that return assumes"
            )));
        }
    }
    Ok(())
}

/// A callee can change a slot it can reach before jumping back, even if it
/// held the right value on entry. Check after matching the call, when the
/// reachable objects have been placed in the frame.
fn rt_private(ctx: &mut Ctx, job: &Job, map: &RtMap, esc: &Escapes, ev: &Event) -> R<()> {
    for &(_, size, off) in map {
        for obj in &ev.escaped {
            let separate = if let Some(&(_, d, n)) = esc.map.get(&obj.base) {
                d >= off + i64::from(size) || off >= d + i64::from(n)
            } else if let Some(&(b, n)) = esc.dynamic.get(&obj.base) {
                let pos = ctx.tm.konst(32, (FRAME_SPAN as i64 + off) as u64);
                let len = ctx.tm.konst(32, u64::from(size));
                let other = frame_pos(ctx, job, b);
                let ok = apart(ctx, pos, len, other, n);
                ctx.implied(ok)
            } else {
                false
            };
            if !separate {
                return Err(Stop::Inconclusive(format!(
                    "a call may return a second time, and {} can reach the modelled frame slot at offset {off}",
                    ev.name
                )));
            }
        }
    }
    Ok(())
}

fn assume_slot_alignment(ctx: &mut Ctx, pre: &mut Vec<T>, slot: T, align: u32) {
    if align > 1 {
        let bits = align.trailing_zeros() as u8;
        let low = ctx.tm.extract(slot, 0, bits);
        let zero = ctx.tm.konst(bits, 0);
        pre.push(ctx.tm.eq(low, zero));
    }
}

/// The binary may write caller-provided private storage only within its
/// exact extent. A by-value argument copy is dead on return, while each
/// value byte of a result is also compared against the source.
fn check_caller_slots(ctx: &mut Ctx, job: &Job, m: &Machine) -> R<()> {
    if let Some(slot) = job.ret_slot {
        let f = &job.prog.funcs[job.fid as usize];
        let len = job.prog.size_of(f.ty.ret).unwrap_or(0);
        check_slot(ctx, m, slot, len, "result")?;
    }
    for &(arg, len) in &job.copy_slots {
        check_slot(ctx, m, job.struct_args[arg].0, len, "by-value argument")?;
    }
    Ok(())
}

fn check_slot(ctx: &mut Ctx, m: &Machine, slot: T, len: u32, kind: &str) -> R<()> {
    let Some(log) = m.mem.private.get(&slot) else {
        return Ok(());
    };
    let len = u64::from(len);
    for w in log {
        let size = w.size;
        let off = ctx.tm.sub(w.addr, slot);
        if let Some(o) = ctx.tm.as_const(off)
            && o + size as u64 <= len
        {
            continue;
        }
        let ok = if size as u64 <= len {
            let lim = ctx.tm.konst(32, len - size as u64 + 1);
            ctx.tm.ult(off, lim)
        } else {
            ctx.tm.konst(1, 0)
        };
        match ctx.check(ok) {
            Ok(()) => {}
            Err(Some(env)) => {
                let mut memo = Default::default();
                let o = ctx.tm.eval(off, &env, &mut memo) as u32 as i32;
                return Err(Stop::Mismatch(
                    format!(
                        "binary stores {size} byte(s) outside the {len}-byte {kind} object (offset {o}) for {}",
                        witness(ctx, &env)
                    ),
                    Some(env),
                ));
            }
            Err(None) => {
                return Err(Stop::Inconclusive(format!(
                    "a store relative to the {kind} object: prover gave up on whether it stays inside"
                )));
            }
        }
    }
    Ok(())
}

fn witness(ctx: &Ctx, env: &Env) -> String {
    let mut items: Vec<(String, u64)> = env
        .syms
        .iter()
        .map(|(id, v)| (ctx.tm.sym_name(*id).to_string(), *v))
        .filter(|(n, _)| {
            let b = n.as_bytes();
            // A GNU file-scope register variable can make any of r4-r11 an input too.
            (b.first() == Some(&b'r') && n[1..].parse::<u8>().is_ok_and(|i| i < 12))
                || (b.first() == Some(&b's') && n[1..].parse::<u8>().is_ok_and(|i| i < 16))
                || n.starts_with("stk")
                || n.starts_with("copy_arg")
                || n.starts_with("ret")
        })
        .collect();
    items.sort();
    let mut parts: Vec<String> = items.iter().map(|(n, v)| format!("{n}={v:#x}")).collect();
    let mut mem: Vec<(u64, u8)> = env
        .mem
        .iter()
        .filter(|((m, _), _)| *m < 0x8000_0000)
        .map(|((_, a), v)| (*a, *v))
        .collect();
    mem.sort();
    for (a, v) in mem.iter().take(8) {
        parts.push(format!("mem[{a:#x}]={v:#04x}"));
    }
    if parts.is_empty() {
        "any input".into()
    } else {
        parts.join(" ")
    }
}

fn prove_eq(ctx: &mut Ctx, c: T, b: T, what: &str) -> R<()> {
    prove_eq_as(ctx, c, b, what, false)
}

/// A data enum's ordinary record contains only its common tag. The
/// observable payload bytes depend on that tag, even for a packed
/// register result. Native scalar pairs can also split across core
/// and VFP registers, regardless of the offsets in the memory layout.
fn prove_enum_result(
    ctx: &mut Ctx,
    job: &Job,
    cx: &mut CExec,
    m: &Machine,
    value: T,
    layout: &crate::rust::variant::Layout,
) -> R<()> {
    let p = job.prog;
    let ty = p.funcs[job.fid as usize].ty.ret;
    let pair = crate::rust::tagged::native_word_pair(p, job.fid, ty);
    let binary = |ctx: &mut Ctx, offset: u32, ty| {
        let bits = p.bits(ty);
        if let Some(slot) = job.ret_slot {
            let addr = ctx.tm.add_const(slot, u64::from(offset));
            let mut init = image_init(job.image, m.mem.epoch, None);
            ctx.mem_read(&m.mem, addr, bits / 8, &mut init)
        } else if let Some([tag, _]) = pair {
            if offset == 0 && tag.ty == crate::c::ast::BOOL {
                let bit = ctx.tm.trunc(m.regs[0], 1);
                ctx.tm.zext(bit, bits)
            } else {
                let reg = if job.hard && p.is_float(ty) {
                    m.fregs[0]
                } else {
                    m.regs[usize::from(offset != 0)]
                };
                ctx.tm.trunc(reg, bits)
            }
        } else {
            ctx.tm.extract(m.regs[0], offset as u8 * 8, bits)
        }
    };
    let mut pending = vec![(layout, 0u32, ctx.tm.tru())];
    while let Some((layout, base, parent)) = pending.pop() {
        let bits = p.bits(layout.tag_ty);
        let addr = ctx.tm.add_const(value, u64::from(base));
        let tag = cx.read_bytes(ctx, addr, bits / 8);
        let got = binary(ctx, base, layout.tag_ty);
        // A nested tag is observable only if its enclosing alternative
        // is live. Include every outer tag in the guard on each field.
        let actual = ctx.tm.ite(parent, got, tag);
        prove_eq(ctx, tag, actual, "Rust return discriminant")?;
        for (k, fields) in &layout.variants {
            let v = ctx.tm.konst(bits, *k);
            let selected = ctx.tm.eq(tag, v);
            let active = ctx.tm.and(parent, selected);
            if ctx.tm.as_const(active) == Some(0) {
                continue;
            }
            for f in fields {
                let offset = base + f.offset;
                if let Some(inner) = p.rust_data_enums.get(&f.ty) {
                    pending.push((inner, offset, active));
                    continue;
                }
                let addr = ctx.tm.add_const(value, u64::from(offset));
                let want = cx.read_bytes(ctx, addr, p.bits(f.ty) / 8);
                let got = binary(ctx, offset, f.ty);
                let actual = ctx.tm.ite(active, got, want);
                prove_eq(
                    ctx,
                    want,
                    actual,
                    &format!("Rust return payload field {} at offset {offset}", f.name),
                )?;
            }
        }
    }
    Ok(())
}

/// Most questions `Ctx::prove_eq_by_cases` asks for one comparison.
const CASES_BUDGET: usize = 2048;

/// GCC can divide a clamped signed value with an unsigned shift and
/// divide (#138). The shift can be part of the divisor. Compare the
/// original dividends, requiring the path to establish nonnegativity and
/// the same positive divisor. Otherwise keep the ordinary equality check.
fn same_nonnegative_quotient(ctx: &mut Ctx, c: T, b: T) -> bool {
    let crate::term::Node::SDiv(x, k) = *ctx.tm.node(c) else {
        return false;
    };
    let Some(d) = ctx.tm.as_const(k) else { return false };
    let w = ctx.tm.width(x);
    if d == 0 || d >> (w - 1) != 0 || ctx.tm.width(b) != w {
        return false;
    }
    let Some((y, divisor, _)) = ctx.tm.as_quotient(b, 0) else {
        return false;
    };
    if divisor != u128::from(d) || ctx.tm.width(y) != w {
        return false;
    }
    let zero = ctx.tm.konst(w, 0);
    let neg = ctx.tm.slt(x, zero);
    let nonnegative = ctx.tm.not(neg);
    let same = ctx.tm.eq(x, y);
    let valid = ctx.tm.and(nonnegative, same);
    ctx.check(valid).is_ok()
}

/// Before comparing two divisions bit by bit, try proving the one differing
/// read equal. The replacement must make the terms identical, the reads must
/// be the same size in the same memory, and this path must prove their
/// addresses equal. Otherwise leave the original comparison to the solver.
fn same_quotient_inputs(ctx: &mut Ctx, c: T, b: T) -> bool {
    use crate::term::Node;
    let reads = |t| {
        let q = match *ctx.tm.node(t) {
            Node::Extract(q, 0) => q,
            _ => t,
        };
        if !matches!(ctx.tm.node(q), Node::UDiv(..) | Node::SDiv(..)) {
            return None;
        }
        let (mut seen, mut stack, mut loads) = (HashSet::new(), vec![q], BTreeSet::new());
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            // Bound the extra work on comparisons that cannot use this shortcut.
            if seen.len() > 128 {
                return None;
            }
            let n = ctx.tm.node(x);
            if matches!(n, Node::Load(..)) {
                loads.insert(x);
            } else {
                crate::bv::Prover::push_children(n, &mut stack);
            }
        }
        Some(loads)
    };
    let (Some(l), Some(r)) = (reads(c), reads(b)) else {
        return false;
    };
    let (mut left, mut right) = (l.difference(&r), r.difference(&l));
    let (Some(&x), Some(&y)) = (left.next(), right.next()) else {
        return false;
    };
    if left.next().is_some() || right.next().is_some() || ctx.tm.width(x) != ctx.tm.width(y) {
        return false;
    }
    let (&Node::Load(mx, ax), &Node::Load(my, ay)) = (ctx.tm.node(x), ctx.tm.node(y)) else {
        return false;
    };
    if mx != my || ctx.tm.width(ax) != ctx.tm.width(ay) {
        return false;
    }
    if ctx.tm.subst(c, &HashMap::from([(x, y)]), &mut HashMap::new()) != b {
        return false;
    }
    let same_address = ctx.tm.eq(ax, ay);
    ctx.check(same_address).is_ok()
}

/// After a loop writes one slice and reads another, each byte of a load can
/// have a long chain of choices, one per possible alias. Try proving that
/// all those stores miss, and that the remaining loads read the same address
/// in the same snapshot. Otherwise compare the original values as usual.
fn same_unaliased_loads(ctx: &mut Ctx, c: T, b: T) -> bool {
    use crate::term::{Node, Terms};

    // Only remove choices guarded by the same address difference equalling
    // a constant. Collect an interval containing every one of those offsets.
    fn strip(tm: &mut Terms, mut t: T, range: &mut Option<(T, i32, i32)>, left: &mut usize) -> Option<T> {
        while let Node::Ite(cond, _, rest) = *tm.node(t) {
            *left = left.checked_sub(1)?;
            let Node::Eq(d, k) = *tm.node(cond) else { return None };
            let offset = tm.as_const(k)? as i32;
            let (delta, low, high) = range.get_or_insert((d, offset, offset));
            if tm.width(d) != 32 || *delta != d {
                return None;
            }
            *low = (*low).min(offset);
            *high = (*high).max(offset);
            t = rest;
        }
        match *tm.node(t) {
            Node::Concat(hi, lo) => {
                let hi = strip(tm, hi, range, left)?;
                let lo = strip(tm, lo, range, left)?;
                Some(tm.concat(hi, lo))
            }
            Node::Load(..) => Some(t),
            _ => None,
        }
    }

    if !ctx.rust_seen || ![c, b].iter().any(|&v| matches!(ctx.tm.node(v), Node::Concat(..))) {
        return false;
    }
    // Bound the scan and reserve the extra query for long chains.
    const MAX_CHOICES: usize = 512;
    let mut range = None;
    let mut left = MAX_CHOICES;
    let Some(x) = strip(&mut ctx.tm, c, &mut range, &mut left) else {
        return false;
    };
    let Some(y) = strip(&mut ctx.tm, b, &mut range, &mut left) else {
        return false;
    };
    let Some((delta, low, high)) = range else { return false };
    let (&Node::Load(mx, ax), &Node::Load(my, ay)) = (ctx.tm.node(x), ctx.tm.node(y)) else {
        return false;
    };
    if MAX_CHOICES - left < 8 || mx != my || ctx.tm.width(x) != ctx.tm.width(y) || ctx.tm.width(ax) != ctx.tm.width(ay)
    {
        return false;
    }
    // For each possible hit, delta - low lies in [0, high - low] modulo
    // 2^32, even when the signed offsets straddle zero.
    let first = ctx.tm.konst(32, low as u64);
    let span = ctx.tm.konst(32, (i64::from(high) - i64::from(low)) as u64);
    let shift = ctx.tm.sub(delta, first);
    let apart = ctx.tm.ult(span, shift);
    let same = ctx.tm.eq(ax, ay);
    let required = ctx.tm.and(apart, same);
    ctx.implied_briefly(required)
}

/// Prove that the source's value `c` and the binary's `b` are the same.  For a value of a
/// C floating-point type (`float`) they are when the bits are the same or both are NaN.
/// After entering Rust, compare the results of the shared arithmetic model bit for bit.
/// In particular, Rust bit conversions preserve a NaN's sign and payload.
fn prove_eq_as(ctx: &mut Ctx, c: T, b: T, what: &str, float: bool) -> R<()> {
    // (a path run only to see where it goes, see `Ctx::no_compare`)
    if c == b || ctx.no_compare {
        return Ok(());
    }
    let float = float && !ctx.rust_seen && matches!(ctx.tm.width(c), 32 | 64) && ctx.tm.width(c) == ctx.tm.width(b);
    let e = if float {
        crate::fp::same_value(&mut ctx.tm, c, b)
    } else {
        ctx.tm.eq(c, b)
    };
    if std::env::var("CVERIF_DEBUG").is_ok_and(|v| v == "2") {
        eprintln!(
            "solver {what}:\n  source: {}\n  binary: {}",
            ctx.tm.show(c),
            ctx.tm.show(b)
        );
        for (n, l) in [("pc", ctx.pc.clone()), ("ub", ctx.ub.clone())] {
            for t in l {
                eprintln!("  {n}: {}", ctx.tm.show(t));
            }
        }
    }
    // (Values of regions merged as a whole: by cases on the tests they share first.)
    let mut budget = CASES_BUDGET;
    if ctx.merge && !float && ctx.prove_eq_by_cases(c, b, &mut budget, true) {
        return Ok(());
    }
    if !float
        && (same_nonnegative_quotient(ctx, c, b) || same_quotient_inputs(ctx, c, b) || same_unaliased_loads(ctx, c, b))
    {
        return Ok(());
    }
    match ctx.check(e) {
        Ok(()) => Ok(()),
        Err(Some(mut env)) => {
            if ctx.mentions_unspecified(c) || ctx.mentions_unspecified(b) {
                return Err(Stop::Unsupported(format!(
                    "{what}: depends on the unspecified magnitude of a string comparison result"
                )));
            }
            // An object or function the source uses could not be located in the image: its
            // address is a free symbol on the source side, and no comparison involving it means anything.
            if let Some(name) = env
                .syms
                .keys()
                .map(|id| ctx.tm.sym_name(*id))
                .filter(|n| n.starts_with('&') && (n.contains("#g") || n.contains("#f")))
                .min()
            {
                let name = name[1..].rsplit_once('#').map_or(&name[1..], |p| p.0);
                return Err(Stop::Unsupported(format!(
                    "{what}: uses `{name}`, which could not be located in the binary (no symbol, or several candidates)"
                )));
            }
            if ctx.mentions_unbound_private(c) || ctx.mentions_unbound_private(b) {
                // A read of never-written memory mentions the address of the object it reads,
                // but the value is the object's indeterminate contents, not its address.
                if ctx.unbound_address_used(c) || ctx.unbound_address_used(b) {
                    return Err(Stop::Unsupported(format!(
                        "{what}: the address of a local object escapes"
                    )));
                }
                // (Where the counterexample reaches such a read: a variable index into an
                // object written whole leaves one in the term that no index in range selects.)
                if ctx.uninit_reached(c, &env) {
                    return Err(Stop::Unsupported(format!(
                        "{what}: computed from the indeterminate contents of a local the source never wrote"
                    )));
                }
                // Left: the binary's value is read from a part of its frame it never wrote,
                // where the source's value is determinate.  Whatever was there (a value left
                // by an earlier call, by an interrupt handler) is not the source's value on
                // every input: a difference like any other.
            }
            crate::explain::report::note_goal(c, b);
            let mut memo = Default::default();
            let (cv, bv) = (ctx.tm.eval(c, &env, &mut memo), ctx.tm.eval(b, &env, &mut memo));
            if float && ctx.tm.eval(e, &env, &mut memo) != 0 {
                // Never report what the relaxed equality accepts (a different NaN).
                return Err(Stop::Inconclusive(format!("{what}: counterexample not confirmed")));
            }
            // The address the source gives a function or object the binary does not contain.
            // A value in that range may also be a coincidence of the model (a value returned by
            // a call or read from memory that the solver happened to pick there), so the
            // difference is put down to such an address only if every difference has one: the
            // solver is asked again for a counterexample in which neither value lies in the
            // range, and that one, if there is one, is a difference the invented addresses play
            // no part in.  Either answer is a verdict that proves nothing (UNSUPPORTED or
            // MISMATCH), so this choice cannot make a wrong proof.
            let wide = ctx.tm.width(c) == 32;
            let ghost = |v: u64| wide && crate::c::exec::NO_BINARY_ADDRESS.contains(&(v as u32));
            let (cv, bv) = if ghost(cv) || ghost(bv) {
                let unsupported = || {
                    Err(Stop::Unsupported(format!(
                        "{what}: uses the address of a function or object that the binary does not contain"
                    )))
                };
                let range = crate::c::exec::NO_BINARY_ADDRESS;
                let mut goal = e;
                for t in [c, b] {
                    if ctx.tm.width(t) == 32 {
                        let lo = ctx.tm.konst(32, u64::from(range.start));
                        let off = ctx.tm.sub(t, lo);
                        let len = ctx.tm.konst(32, u64::from(range.end - range.start));
                        let inside = ctx.tm.ult(off, len);
                        goal = ctx.tm.or(goal, inside);
                    }
                }
                match ctx.check(goal) {
                    Err(Some(other)) => env = other,
                    _ => return unsupported(),
                }
                memo = Default::default();
                let (cv, bv) = (ctx.tm.eval(c, &env, &mut memo), ctx.tm.eval(b, &env, &mut memo));
                if ghost(cv) || ghost(bv) || ctx.tm.eval(e, &env, &mut memo) != 0 {
                    return unsupported();
                }
                (cv, bv)
            } else {
                (cv, bv)
            };
            // The source's pointer to a function and the binary's pointer to another copy
            // of it (see `resolve_ambiguous`): the same function, but not the same value.
            // Whether the program can tell (it compares or stores such pointers) is not
            // examined.
            let group =
                |v: u64| COPIES.with(|c| c.borrow().iter().find(|g| g.0 == (v as u32 & !1)).map(|g| g.1.clone()));
            if let (Some(g), Some(h)) = (group(cv), group(bv))
                && g == h
            {
                return Err(Stop::Unsupported(format!(
                    "{what}: the binary uses the address {bv:#x} of `{g}`, which the image has at several addresses, where the source's `{g}` is {cv:#x}"
                )));
            }
            // A sparse counterexample can leave one side of a register
            // comparison at its default. Show the actual entry values used
            // to evaluate both sides, including implicit register inputs.
            for (&t, &v) in &memo {
                if let crate::term::Node::Sym(id) = *ctx.tm.node(t)
                    && ctx
                        .tm
                        .sym_name(id)
                        .strip_prefix('r')
                        .and_then(|s| s.parse::<u8>().ok())
                        .is_some_and(|i| i < 12)
                {
                    env.syms.entry(id).or_insert(v);
                }
            }
            Err(Stop::Mismatch(
                format!(
                    "{what}: source gives {cv:#x}, binary gives {bv:#x} for {}",
                    witness(ctx, &env)
                ),
                Some(env),
            ))
        }
        Err(None) => {
            if std::env::var_os("CVERIF_DEBUG").is_some() {
                eprintln!(
                    "inconclusive {what}:\n  source: {}\n  binary: {}",
                    ctx.tm.show(c),
                    ctx.tm.show(b)
                );
            }
            crate::explain::report::note_goal(c, b);
            Err(Stop::Inconclusive(format!("{what}: prover gave up")))
        }
    }
}

/// Is there a `float` (a 4-byte floating-point member) at byte `off` of a value of type `t`?
fn float_member_at(prog: &Program, t: crate::c::ast::TypeId, off: u32) -> bool {
    match prog.ty(t) {
        Type::Float { size: 4 } => off == 0,
        Type::Array(e, Some(n)) => {
            let es = prog.size_of(*e).unwrap_or(0);
            es > 0 && off / es < *n && float_member_at(prog, *e, off % es)
        }
        Type::Record(r) => {
            let rec = &prog.records[*r as usize];
            !rec.is_union
                && rec.fields.iter().any(|f| {
                    f.bits.is_none()
                        && off >= f.offset
                        && off - f.offset < prog.size_of(f.ty).unwrap_or(0)
                        && float_member_at(prog, f.ty, off - f.offset)
                })
        }
        _ => false,
    }
}

/// Prove that world memory is the same on both sides for every location either side wrote.
///
/// `exposed` lists the source's local objects that pointers of unknown origin may point into:
/// a store through such a pointer that lands in one of them is not a store to world memory
/// (the object's contents are compared separately).
#[allow(clippy::too_many_arguments)]
fn compare_world(
    ctx: &mut Ctx,
    job: &Job,
    c_log: &[Write],
    c_epoch: u32,
    exposed: &[Exposed],
    m: &Machine,
    what: &str,
    eq: &mut dyn FnMut(&mut Ctx, T, T, &str) -> R<()>,
) -> R<()> {
    compare_world_besides(ctx, job, c_log, c_epoch, exposed, m, (&[], &mut None), what, eq)
}

/// A compiler can pack a run of byte stores into wider stores or
/// reorder the stores within the run. Its bytes have distinct addresses,
/// so it suffices to check each byte exactly once. Keep the runs in
/// order: a later run may overlap an earlier one at any offset.
fn same_packed_bytes(ctx: &mut Ctx, mut bytes: &[Write], packed: &[Write]) -> R<bool> {
    let mut stores = packed.iter();
    let mut seen = Vec::new();
    while let Some(first) = bytes.first() {
        let base = first.addr;
        seen.clear();
        for b in bytes {
            if seen.len().is_multiple_of(64) {
                ctx.check_deadline()?;
            }
            if b.size != 1 || b.guard.is_some() || b.havoc.is_some() || ctx.tm.width(b.addr) != 32 {
                return Ok(false);
            }
            if ctx.tm.const_diff_by_forms(b.addr, base) != Ok(Some(seen.len() as u64)) {
                break;
            }
            seen.push(false);
        }
        let (run, rest) = bytes.split_at(seen.len());
        let mut done = 0;
        while done < run.len() {
            ctx.check_deadline()?;
            let Some(w) = stores.next() else { return Ok(false) };
            if w.guard.is_some()
                || w.havoc.is_some()
                || !(1..=8).contains(&w.size)
                || ctx.tm.width(w.val) != w.size * 8
                || ctx.tm.width(w.addr) != 32
            {
                return Ok(false);
            }
            let offset = match ctx.tm.const_diff_by_forms(w.addr, base) {
                Ok(Some(k)) if k < run.len() as u64 => k as usize,
                Ok(Some(_)) => return Ok(false),
                _ => {
                    // An alignment prefix can leave the first word's
                    // offset fixed only by the path condition.
                    let next = ctx.tm.eq(w.addr, run[done].addr);
                    if !ctx.implied_briefly(next) {
                        return Ok(false);
                    }
                    done
                }
            };
            if usize::from(w.size) > run.len() - offset {
                return Ok(false);
            }
            for i in 0..w.size {
                let at = offset + usize::from(i);
                if seen[at] || ctx.tm.extract(w.val, i * 8, 8) != run[at].val {
                    return Ok(false);
                }
                seen[at] = true;
            }
            done += usize::from(w.size);
        }
        bytes = rest;
    }
    Ok(stores.next().is_none())
}

/// A sufficient test before reading every cell back through both logs. If
/// the stores agree in order, every written byte has the same last writer
/// even when several symbolic addresses overlap. The usual comparison
/// handles different store orders, widths and inconclusive equalities.
fn same_stores(ctx: &mut Ctx, source: &[Write], binary: &[Write]) -> R<bool> {
    if source.len() > binary.len() {
        return same_packed_bytes(ctx, source, binary);
    }
    if source.len() < binary.len() {
        return same_packed_bytes(ctx, binary, source);
    }
    if source.len() < 2 {
        return Ok(false);
    }
    // Fixed offsets into a single object are cheap to read back. Avoid
    // spending solver work on intermediate values for those writes.
    if source
        .iter()
        .all(|w| matches!(ctx.tm.const_diff_by_forms(w.addr, source[0].addr), Ok(Some(_))))
    {
        return Ok(false);
    }
    let pairs = source.iter().zip(binary);
    if !pairs.clone().all(|(a, b)| {
        a.size == b.size && a.guard.is_none() && b.guard.is_none() && a.havoc.is_none() && b.havoc.is_none()
    }) {
        return Ok(false);
    }
    for (a, b) in pairs {
        for (x, y) in [(a.addr, b.addr), (a.val, b.val)] {
            if x == y {
                continue;
            }
            if ctx.tm.width(x) != ctx.tm.width(y) {
                return Ok(false);
            }
            ctx.check_deadline()?;
            let eq = ctx.tm.eq(x, y);
            if !ctx.implied_briefly(eq) {
                return same_packed_bytes(ctx, source, binary);
            }
        }
    }
    Ok(true)
}

/// A cell of memory: its address and its size in bytes.
type Cell = (T, u8);

/// `compare_world`, except that the binary's bytes in the cells `held` (address, size) are
/// not compared: a relation at a loop head that leaves them free (see `loops::Cut::held`).
/// Every other byte either side wrote is compared, those of a cell that may partly overlap a
/// held one included: an entry that may overlap a held cell without being it is compared
/// where it is apart from every held cell if it is proved to be either one of them or apart
/// from all, and everywhere otherwise (then the bytes it covers inside a held cell are
/// compared too, which asks more than the relation needs).  Only a loop head may pass held
/// cells: every event that external code can observe (a call, a return, a trap) compares all
/// of memory.  The cell whose values differ, when they do, is left in `failed`.
#[allow(clippy::too_many_arguments)]
fn compare_world_besides(
    ctx: &mut Ctx,
    job: &Job,
    c_log: &[Write],
    c_epoch: u32,
    exposed: &[Exposed],
    m: &Machine,
    (held, failed): (&[Cell], &mut Option<Cell>),
    what: &str,
    eq: &mut dyn FnMut(&mut Ctx, T, T, &str) -> R<()>,
) -> R<()> {
    if held.is_empty() && exposed.is_empty() && same_stores(ctx, c_log, &m.mem.world)? {
        return Ok(());
    }
    let mut seen: HashSet<(T, u8)> = HashSet::new();
    let entries: Vec<(T, u8)> = c_log
        .iter()
        .chain(m.mem.world.iter())
        .map(|w| (w.addr, w.size))
        .collect();
    // (Reads at constant addresses settled without a look at every entry: a block filled at
    // a fixed address leaves thousands, see `sym::LogIndex`.)
    let (c_idx, m_idx) = (LogIndex::new(&ctx.tm, c_log), LogIndex::new(&ctx.tm, &m.mem.world));
    for (addr, size) in entries {
        // A read through a long log of possibly overlapping stores
        // can itself build thousands of terms between instructions.
        ctx.check_deadline()?;
        if !seen.insert((addr, size)) || ctx.region(addr).is_some() {
            continue;
        }
        if held.contains(&(addr, size)) {
            continue;
        }
        // Under `besides`, the entry is apart from every held cell (and is compared); where
        // it is not, it is exactly one of them (and is not).
        let mut besides = ctx.tm.tru();
        let mut is_held = ctx.tm.fals();
        for &(a, s) in held {
            let apart = held_apart(ctx, addr, size, a, s);
            if ctx.tm.is_true(apart) {
                continue;
            }
            besides = ctx.tm.and(besides, apart);
            if s == size {
                let same = ctx.tm.eq(addr, a);
                is_held = ctx.tm.or(is_held, same);
            }
        }
        if !ctx.tm.is_true(besides) {
            let either = ctx.tm.or(besides, is_held);
            if !(ctx.tm.is_true(either) || ctx.implied(either)) {
                // An entry that may lie partly inside a held cell (a byte stored through a
                // pointer that may point into the word the binary keeps in a register): its
                // bytes are compared wherever it lands, those inside the held cell included.
                // That asks more than the relation needs, never less: the binary's bytes in a
                // held cell are free only where no other entry covers them.
                besides = ctx.tm.tru();
            } else if ctx.tm.is_false(besides) {
                continue;
            }
        }
        // (Where each side's stores through pointers of unknown target land, if they may
        // land here: see `Ctx::alias_split`.)
        ctx.alias_split_indexed(c_log, &c_idx, addr, size)?;
        ctx.alias_split_indexed(&m.mem.world, &m_idx, addr, size)?;
        let env = job.env;
        let mut c_init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, c_epoch);
        let cv = ctx.read_world_indexed(c_log, &c_idx, addr, size, &mut c_init)?;
        ctx.check_deadline()?;
        let mut b_init = image_init(job.image, m.mem.epoch, None);
        let bv = ctx.read_world_indexed(&m.mem.world, &m_idx, addr, size, &mut b_init)?;
        ctx.check_deadline()?;
        if size == 4 && cv != bv && same_literal(ctx, job, cv, bv) {
            continue;
        }
        // The source's last store there was through a floating-point lvalue (and nothing it
        // stored since overlaps it): compared modulo NaN.
        // (The index says which that is where it knows: every newer entry is at a constant
        // address apart from the cell.)
        let newest = match ctx.log_start(&c_idx, addr, size) {
            Some(n) => n.checked_sub(1).map(|j| &c_log[j]),
            None => c_log.iter().rev().find(|w| match ctx.tm.const_diff(w.addr, addr) {
                Some(d) => {
                    let d = d as u32 as i32 as i64;
                    d < size as i64 && d + w.size as i64 > 0
                }
                None => true,
            }),
        };
        let float = newest.is_some_and(|w| w.float && w.addr == addr && w.size == size);
        let mut eq = |ctx: &mut Ctx, c: T, b: T, what: &str| {
            if float {
                prove_eq_as(ctx, c, b, what, true)
            } else {
                eq(ctx, c, b, what)
            }
        };
        crate::explain::report::note_addr(addr);
        let at = ctx.tm.show(addr);
        let what = format!("{what}: {size}-byte value stored at {at}");
        let mut elsewhere = ctx.tm.fals();
        for e in exposed {
            if ctx.may_point_into(addr, e) {
                let inside = ctx.inside(addr, e);
                elsewhere = ctx.tm.or(elsewhere, inside);
            }
        }
        // (Not a held cell: see above.)
        let apart = !ctx.tm.is_true(besides);
        if apart {
            ctx.pc.push(besides);
        }
        let r = if ctx.tm.is_false(elsewhere) {
            eq(ctx, cv, bv, &what)
        } else if cv != bv {
            // Only required when the store did not land in an exposed local.
            let outside = ctx.tm.not(elsewhere);
            ctx.pc.push(outside);
            let r = eq(ctx, cv, bv, &what);
            ctx.pc.pop();
            r
        } else {
            Ok(())
        };
        if apart {
            ctx.pc.pop();
        }
        if r.is_err() {
            *failed = Some((addr, size));
        }
        r?;
    }
    Ok(())
}

/// The `size`-byte cell at `addr` and the `s`-byte cell at `a` share no byte (addresses wrap).
fn held_apart(ctx: &mut Ctx, addr: T, size: u8, a: T, s: u8) -> T {
    if let Some(d) = ctx.tm.const_diff(addr, a) {
        let d = d as u32;
        let apart = d >= s as u32 && d.wrapping_neg() >= size as u32;
        return if apart { ctx.tm.tru() } else { ctx.tm.fals() };
    }
    let w = ctx.tm.width(addr);
    let d1 = ctx.tm.sub(addr, a);
    let d2 = ctx.tm.sub(a, addr);
    let s1 = ctx.tm.konst(w, s as u64);
    let s2 = ctx.tm.konst(w, size as u64);
    let x = ctx.tm.ule(s1, d1);
    let y = ctx.tm.ule(s2, d2);
    ctx.tm.and(x, y)
}

/// World memory where both sides enter a loop that never ends and does nothing.
///
/// No part of the C program reads memory again, so a compiler may drop the plain stores made
/// on the way in, and GCC does.  An interrupt handler or a debugger still sees that memory:
/// what the binary does store there must be what the source stores, and where it stores
/// nothing the result says that it relies on nobody looking (`Ctx::hang_dropped`).  Objects
/// local to the function are not compared, whether or not their address was given away.
fn hang_world(ctx: &mut Ctx, job: &Job, ev: &Event, m: &Machine) -> R<()> {
    let mut seen: HashSet<(T, u8)> = HashSet::new();
    let entries: Vec<(T, u8, bool)> = (ev.writes.iter().map(|w| (w.addr, w.size, true)))
        .chain(m.mem.world.iter().map(|w| (w.addr, w.size, false)))
        .collect();
    let c_idx = LogIndex::new(&ctx.tm, &ev.writes);
    let m_idx = LogIndex::new(&ctx.tm, &m.mem.world);
    for (addr, size, source) in entries {
        ctx.check_deadline()?;
        if !seen.insert((addr, size)) || ctx.region(addr).is_some() {
            continue;
        }
        let (env, epoch) = (job.env, ev.epoch);
        let mut c_init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, epoch);
        let cv = ctx.read_world_indexed(&ev.writes, &c_idx, addr, size, &mut c_init)?;
        ctx.check_deadline()?;
        let mut b_init = image_init(job.image, m.mem.epoch, None);
        let bv = ctx.read_world_indexed(&m.mem.world, &m_idx, addr, size, &mut b_init)?;
        ctx.check_deadline()?;
        if cv == bv || (size == 4 && same_literal(ctx, job, cv, bv)) {
            continue;
        }
        if ev.exposed.iter().any(|e| ctx.may_point_into(addr, e)) {
            continue; // possibly a local object
        }
        // The binary stores nothing here: the source's store was dropped.
        let mut b_init = image_init(job.image, m.mem.epoch, None);
        let before = ctx.read_world(&[], addr, size, &mut b_init);
        if source && before == bv {
            let same = ctx.tm.eq(cv, bv);
            if !ctx.implied(same) {
                ctx.hang_dropped = true;
            }
            continue;
        }
        crate::explain::report::note_addr(addr);
        let at = ctx.tm.show(addr);
        prove_eq(
            ctx,
            cv,
            bv,
            &format!("memory where the function loops for ever: {size}-byte value stored at {at}"),
        )?;
    }
    Ok(())
}

/// Where the binary keeps the C locals whose address is visible to external functions.
#[derive(Default)]
struct Escapes {
    /// C object base -> (address in the binary's frame, its offset from the initial SP, size).
    /// (Ordered maps: the checks that objects lie apart build terms and ask the solver in the
    /// order of these, which must not depend on a hasher's seed.)
    map: BTreeMap<T, (T, i64, u32)>,
    /// The same for objects of dynamic size: C object base -> (address in the binary's frame, size).
    dynamic: BTreeMap<T, (T, T)>,
    /// The binary's stack pointer at the event being matched: a local the callee can reach
    /// lies above it.
    sp: Option<T>,
    /// At the call being matched, the base of a local the source's callee is given a
    /// pointer to in an argument the binary's call does not take: the list of arguments of
    /// `vprintf` where the binary calls `puts` (see `match_memory`).
    unseen: Option<T>,
}

/// Position of a stack address in the megabyte-and-a-bit the function may own: its distance
/// from `FRAME_SPAN` below the entry stack pointer.  Unsigned comparisons of such positions
/// are comparisons of the addresses.
fn frame_pos(ctx: &mut Ctx, job: &Job, a: T) -> T {
    let d = ctx.tm.sub(a, job.regs[13]);
    ctx.tm.add_const(d, FRAME_SPAN as u64)
}

/// Prove a requirement on where the binary keeps things in its frame.
fn frame_rule(ctx: &mut Ctx, cond: T, what: impl Fn() -> String) -> R<()> {
    match ctx.check(cond) {
        Ok(()) => Ok(()),
        Err(Some(env)) => Err(Stop::Mismatch(what(), Some(env))),
        Err(None) => Err(Stop::Inconclusive(format!("{}: prover gave up", what()))),
    }
}

/// The source's object at `base` is about to be identified with the binary's storage at `bb`.
/// What the source run assumed about the object's address (it is aligned for the accesses
/// made through pointers, it differs from other pointers) must be able to hold there:
/// otherwise the identification would make the path condition contradictory and everything
/// after it provable.
fn can_bind(ctx: &mut Ctx, base: T, bb: T, name: &str, what: &str) -> R<()> {
    let differ = ctx.tm.ne(base, bb);
    if ctx.check(differ).is_err() {
        return Ok(());
    }
    // They cannot be equal.  (Unless nothing can: a path on which the source's behaviour is
    // undefined whatever the inputs are, which says nothing about this object.)
    let never = ctx.tm.fals();
    if ctx.check(never).is_ok() {
        return Ok(());
    }
    if std::env::var("CVERIF_DEBUG").is_ok_and(|v| v == "2") {
        eprintln!("cannot bind {} to {}:", ctx.tm.show(base), ctx.tm.show(bb));
        for (n, l) in [("pc", ctx.pc.clone()), ("ub", ctx.ub.clone())] {
            for t in l {
                eprintln!("  {n}: {}", ctx.tm.show(t));
            }
        }
    }
    Err(Stop::Unsupported(format!(
        "{what}: the binary keeps {name} at {}, which contradicts what the source assumes about that address (its alignment, or that other pointers differ from it)",
        ctx.tm.show(bb)
    )))
}

/// A value the function leaves behind (its result, or something it stored) that is computed
/// from the address of one of its local variables, as a routine that measures the stack does.
/// The standard does not say where a local lives, so the source's value is whatever the
/// implementation's choice of address makes it: the binary is right if its value is the
/// source's for *some* place in its own frame that could hold the variable.  Such a place is
/// looked for (an input on which the two sides agree gives the candidate), checked (a fixed
/// offset from the entry stack pointer, inside the frame the function's code can allocate,
/// aligned for the type, apart from the places of the other locals whose address is out),
/// and then the two addresses are one: every later comparison on the path uses the same place.
/// The candidate may be a wrong guess when the value does not determine the place: a
/// difference found after binding is therefore not reported as one (see `eq_at_return`).
fn bind_dangling(
    ctx: &mut Ctx,
    job: &Job,
    cx: &crate::c::exec::CExec,
    esc: &mut Escapes,
    c: T,
    b: T,
    what: &str,
) -> R<()> {
    for _ in 0..4 {
        let mut found = None;
        let (mut seen, mut stack) = (HashSet::new(), vec![c]);
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if ctx.private_bases.contains(&x) && !ctx.bound.contains(&x) {
                found = Some(x);
                break;
            }
            // (Where a read of never-written memory reads is no value computed from the address.)
            let n = ctx.tm.node(x);
            if !matches!(n, crate::term::Node::Load(m, _) if *m >= crate::sym::UNINIT_EPOCH) {
                crate::bv::Prover::push_children(n, &mut stack);
            }
        }
        let Some(base) = found else { return Ok(()) };
        let Some((size, align, name)) = cx.local_shapes.get(&base).cloned() else {
            return Ok(());
        };
        let name = name.trim_start_matches('&');
        let sp0 = job.regs[13];
        let top = job.frame_top() as i64;
        let depth = *job.frame_depth.get_or_init(|| frame_depth(job.image, job.entry));
        let fits = |ctx: &mut Ctx, d: i64| -> Option<T> {
            if d + size as i64 > top
                || d < -depth
                || esc
                    .map
                    .values()
                    .any(|&(_, d2, s2)| d < d2 + s2 as i64 && d2 < d + size as i64)
            {
                return None;
            }
            let bb = ctx.tm.add_const(sp0, d as u64);
            // (The stack pointer is aligned to 8 bytes at the entry of a function.)
            if d.rem_euclid(align as i64) != 0 || can_bind(ctx, base, bb, name, what).is_err() {
                return None;
            }
            Some(bb)
        };
        // A place the binary's value is computed from (its bytes, when the source stores the
        // bytes of the address), if the two values agree there.
        let mut chosen = None;
        for d in slot_candidates(ctx, job, b) {
            let Some(bb) = fits(ctx, d) else { continue };
            let same = ctx.tm.eq(base, bb);
            let agree = ctx.tm.eq(c, b);
            ctx.pc.push(same);
            let ok = ctx.check(agree).is_ok();
            ctx.pc.pop();
            if ok {
                chosen = Some((bb, d));
                break;
            }
        }
        let (bb, d) = match chosen {
            Some(x) => x,
            None => {
                let differ = ctx.tm.ne(c, b);
                let Err(Some(env)) = ctx.check(differ) else {
                    return Ok(());
                };
                let mut memo = Default::default();
                let d = ctx
                    .tm
                    .eval(base, &env, &mut memo)
                    .wrapping_sub(ctx.tm.eval(sp0, &env, &mut memo));
                let d = d as u32 as i32 as i64;
                let Some(bb) = fits(ctx, d) else { return Ok(()) };
                (bb, d)
            }
        };
        job.note_place(name, d, what)?;
        esc.map.insert(base, (bb, d, size));
        let same = ctx.tm.eq(base, bb);
        ctx.pc.push(same);
        ctx.bound.insert(base);
        ctx.bound.insert(sp0);
    }
    Ok(())
}

/// How far below its entry stack pointer the function at `addr` can bring the stack pointer
/// by its own instructions: the sum of everything they subtract from it (an over-estimate of
/// the frame), or the whole span when the stack pointer is set in a way this does not follow.
fn frame_depth(image: &Image, addr: u32) -> i64 {
    use crate::thumb::decode::{Addr, DpOp, Offset, Op, Operand, decode};
    let Some(f) = image.func_at(addr & !1) else { return 0 };
    let (mut a, end, mut depth) = (f.addr, f.addr + f.size, 0i64);
    while a < end {
        if image.is_data_in_code(a) {
            a += 2;
            continue;
        }
        let Some(insn) = image
            .read(a, 4)
            .or_else(|| image.read(a, 2))
            .and_then(|b| decode(b, a, false))
        else {
            break;
        };
        match insn.op {
            Op::StoreMulti {
                rn: 13,
                regs,
                wback: true,
                ..
            } => depth += 4 * regs.count_ones() as i64,
            Op::Dp {
                op: DpOp::Sub,
                rd: Some(13),
                rn: Some(13),
                src: Operand::Imm { value, .. },
                ..
            } => depth += value as i64,
            Op::Dp {
                op: DpOp::Add,
                rd: Some(13),
                rn: Some(13),
                src: Operand::Imm { .. },
                ..
            } => {}
            Op::Store {
                addr:
                    Addr::Base {
                        rn: 13,
                        offset: Offset::Imm(o),
                        wback: true,
                        ..
                    },
                ..
            }
            | Op::StoreDual {
                addr:
                    Addr::Base {
                        rn: 13,
                        offset: Offset::Imm(o),
                        wback: true,
                        ..
                    },
                ..
            } => depth += (-(o as i64)).max(0),
            Op::Dp { rd: Some(13), .. } | Op::Load { rt: 13, .. } => return FRAME_SPAN as i64,
            _ => {}
        }
        a += insn.len as u32;
    }
    depth
}

/// Compare a value the function leaves behind, which may depend on where a local lives.
fn eq_at_return(
    ctx: &mut Ctx,
    job: &Job,
    cx: &crate::c::exec::CExec,
    esc: &mut Escapes,
    c: T,
    b: T,
    what: &str,
) -> R<()> {
    let Some((c, b)) = determinate_part(ctx, c, b) else {
        return Ok(());
    };
    if !ctx.mentions_unbound_private(c) {
        return prove_eq(ctx, c, b, what);
    }
    // An address met only as the place of a read of never-written memory is not part of
    // the value, and nothing is bound for it: `prove_eq` then reports a counterexample only
    // where it reaches no such read, and that one is a difference.
    let computed = ctx.unbound_address_used(c) || ctx.unbound_address_used(b);
    bind_dangling(ctx, job, cx, esc, c, b, what)?;
    match prove_eq(ctx, c, b, what) {
        Err(Stop::Mismatch(..)) if computed => Err(Stop::Unsupported(format!(
            "{what}: the address of a local object escapes"
        ))),
        r => r,
    }
}

/// The place the binary gives an object whose address a callee receives is aligned as the
/// object's type requires: the callee, compiled for that type, may rely on it (and an
/// unaligned word access faults on ARMv6-M).
fn aligned(ctx: &mut Ctx, bb: T, align: u32, name: &str, what: &str) -> R<()> {
    if align <= 1 {
        return Ok(());
    }
    // A constant distance from a stack pointer the path condition keeps 8-byte aligned (at
    // the entry of the function): settled without the solver, which on a long path may not
    // have the budget left for it.
    if align <= 8
        && let Some((base, off)) = ctx.private_split(bb)
        && let Some(d) = ctx.tm.as_const(off)
    {
        let low = ctx.tm.extract(base, 0, 3);
        let z3 = ctx.tm.konst(3, 0);
        let eight = ctx.tm.eq(low, z3);
        if ctx.pc.contains(&eight) && d % align as u64 == 0 {
            return Ok(());
        }
    }
    let mask = ctx.tm.konst(32, align as u64 - 1);
    let low = ctx.tm.and(bb, mask);
    let zero = ctx.tm.konst(32, 0);
    let ok = ctx.tm.eq(low, zero);
    frame_rule(ctx, ok, || {
        format!("{what}: the binary keeps {name} at an address that is not aligned to {align} bytes")
    })
}

/// `[a, a + an)` and `[b, b + bn)` do not overlap, for frame positions.
fn apart(ctx: &mut Ctx, a: T, an: T, b: T, bn: T) -> T {
    let ae = ctx.tm.add(a, an);
    let be = ctx.tm.add(b, bn);
    let x = ctx.tm.ule(ae, b);
    let y = ctx.tm.ule(be, a);
    ctx.tm.or(x, y)
}

/// The binary passes `b` where the source passes the address `base + off` of an object of
/// dynamic size (a variable-length array, an `alloca` block).  The first time, this fixes where
/// the binary keeps the object: it must lie in the function's own frame, be aligned like any
/// allocation and not share storage with another local the callee can reach.
fn bind_dynamic(
    ctx: &mut Ctx,
    job: &Job,
    esc: &mut Escapes,
    ev: &Event,
    obj: &crate::sym::Escaped,
    (off, b): (T, T),
    what: &str,
) -> R<()> {
    let name = obj.name.trim_start_matches('&');
    let size = obj.dynamic.as_ref().expect("dynamic object").size;
    let bb = match esc.dynamic.get(&obj.base) {
        Some(e) => e.0,
        None => {
            let bb = ctx.tm.sub(b, off);
            let sp0 = job.regs[13];
            if !matches!(ctx.private_split(bb), Some((base, _)) if base == sp0) {
                return Err(Stop::Unsupported(format!(
                    "{what}: source passes the address of {name}, binary passes {} which is not an address in its stack frame",
                    ctx.tm.show(b)
                )));
            }
            let top = job.frame_top();
            let pos = frame_pos(ctx, job, bb);
            let lim = ctx.tm.konst(32, (FRAME_SPAN + top) as u64);
            let below = ctx.tm.ule(pos, lim);
            let room = ctx.tm.sub(lim, pos);
            let fits = ctx.tm.ule(size, room);
            let inside = ctx.tm.and(below, fits);
            frame_rule(ctx, inside, || {
                format!("{what}: source passes the address of {name}, binary passes a stack address outside its frame")
            })?;
            // Objects the callee can reach at the same time must not share storage.
            let live = |b: &T| ev.escaped.iter().any(|e| e.base == *b);
            let mut others: Vec<(T, T)> = Vec::new();
            for (b2, &(_, d2, s2)) in esc.map.iter().filter(|(b2, _)| live(b2)) {
                let _ = b2;
                let p2 = ctx.tm.konst(32, (FRAME_SPAN as i64 + d2) as u64);
                let n2 = ctx.tm.konst(32, s2 as u64);
                others.push((p2, n2));
            }
            for (_, &(bb2, s2)) in esc.dynamic.iter().filter(|(b2, _)| live(b2)) {
                others.push((frame_pos(ctx, job, bb2), s2));
            }
            for (p2, n2) in others {
                let ok = apart(ctx, pos, size, p2, n2);
                frame_rule(ctx, ok, || {
                    format!("{what}: binary places {name} over another local visible to the callee")
                })?;
            }
            aligned(ctx, bb, obj.align, name, what)?;
            esc.dynamic.insert(obj.base, (bb, size));
            // From here on the source's object and the binary's stack block are the same memory.
            can_bind(ctx, obj.base, bb, name, what)?;
            let same = ctx.tm.eq(obj.base, bb);
            ctx.pc.push(same);
            ctx.bound.insert(obj.base);
            ctx.bound.insert(sp0);
            bb
        }
    };
    let expect = ctx.tm.add(bb, off);
    if expect == b {
        return Ok(());
    }
    let e = ctx.tm.eq(expect, b);
    match ctx.check(e) {
        Ok(()) => Ok(()),
        Err(Some(_)) => Err(Stop::Mismatch(
            format!(
                "{what}: source passes the address of {name}, binary passes {} instead of {}",
                ctx.tm.show(b),
                ctx.tm.show(expect)
            ),
            None,
        )),
        Err(None) => Err(Stop::Inconclusive(format!("{what}: prover gave up"))),
    }
}

/// An object of dynamic size the callee of event `k` can reach holds the same contents on both
/// sides, wherever either side stored something.  Bytes the source never wrote are
/// indeterminate and are not compared.
fn match_dynamic(
    ctx: &mut Ctx,
    job: &Job,
    cx: &CExec,
    esc: &mut Escapes,
    m: &mut Machine,
    ev: &Event,
    (obj, k): (&crate::sym::Escaped, usize),
) -> R<()> {
    let name = obj.name.trim_start_matches('&');
    let dy = obj.dynamic.as_ref().expect("dynamic object");
    let Some(&(bb, size)) = esc.dynamic.get(&obj.base) else {
        return Err(Stop::Unsupported(format!(
            "call #{} to {}: {name} is reachable by the callee but its place in the binary's frame is unknown",
            k + 1,
            ev.name
        )));
    };
    // The object must still be inside the live part of the frame.
    let sp = m.regs[13];
    let (psp, pbb) = (frame_pos(ctx, job, sp), frame_pos(ctx, job, bb));
    let live = ctx.tm.ule(psp, pbb);
    frame_rule(ctx, live, || {
        format!("call #{} to {}: {name} lies below the stack pointer", k + 1, ev.name)
    })?;
    // Where to look: (offset in the object, size, whether the location is known to be inside).
    let mut locs: Vec<(T, u8, bool)> = Vec::new();
    for w in dy.log.iter().filter(|w| w.havoc.is_none()) {
        let off = ctx.tm.sub(w.addr, obj.base);
        let known = w.guard.is_none();
        if !locs.contains(&(off, w.size, known)) {
            locs.push((off, w.size, known));
        }
    }
    let stack: Vec<(T, u8)> = ctx
        .region(bb)
        .and_then(|r| m.mem.private.get(&r))
        .map(|log| {
            log.iter()
                .filter(|w| w.havoc.is_none())
                .map(|w| (w.addr, w.size))
                .collect()
        })
        .unwrap_or_default();
    for (addr, n) in stack {
        let off = ctx.tm.sub(addr, bb);
        if locs.iter().any(|l| l.0 == off && l.1 == n) {
            continue;
        }
        // A store wholly outside the object is none of its contents.
        let nk = ctx.tm.konst(32, n as u64);
        let after = ctx.tm.ule(size, off);
        let back = ctx.tm.sub(bb, addr);
        let before = ctx.tm.ule(nk, back);
        let outside = ctx.tm.and(after, before);
        if ctx.implied(outside) {
            continue;
        }
        // One that may straddle an end of the object is looked at byte by byte.
        for j in 0..n {
            let o = ctx.tm.add_const(off, j as u64);
            if !locs.iter().any(|l| l.0 == o && l.1 == 1) {
                locs.push((o, 1, false));
            }
        }
    }
    for (off, n, known) in locs {
        let ca = ctx.tm.add(obj.base, off);
        let mut c_init = |ctx: &mut Ctx, a: T, s: u8| ctx.tm.load(crate::sym::UNINIT_EPOCH, a, s);
        let cv = ctx.read_world(&dy.log, ca, n, &mut c_init);
        let parts: Vec<(T, u8, T)> = if !ctx.mentions_uninit(cv) {
            vec![(off, n, cv)]
        } else {
            (0..n)
                .filter_map(|j| {
                    let o = ctx.tm.add_const(off, j as u64);
                    let a = ctx.tm.add_const(ca, j as u64);
                    let b = ctx.read_world(&dy.log, a, 1, &mut c_init);
                    (!ctx.mentions_uninit(b)).then_some((o, 1, b))
                })
                .collect()
        };
        for (off, n, cv) in parts {
            let ba = ctx.tm.add(bb, off);
            let mut init = image_init(job.image, m.mem.epoch, None);
            let bv = ctx.mem_read(&m.mem, ba, n, &mut init);
            if cv == bv {
                continue;
            }
            let what = format!("{name} (offset {}) at call #{} to {}", ctx.tm.show(off), k + 1, ev.name);
            if known {
                match_value(ctx, job, cx, esc, ev, (cv, bv), &what)?;
            } else {
                let nk = ctx.tm.konst(32, n as u64);
                let fits = ctx.tm.ule(nk, size);
                let room = ctx.tm.sub(size, nk);
                let low = ctx.tm.ule(off, room);
                let inside = ctx.tm.and(fits, low);
                ctx.pc.push(inside);
                let r = match_value(ctx, job, cx, esc, ev, (cv, bv), &what);
                ctx.pc.pop();
                r?;
            }
        }
    }
    Ok(())
}

/// At a loop head, the source's object of dynamic size `base` (its write log `c_log`) and the
/// binary's block for it at `bb` (in `m_mem`) hold the same contents, wherever either side
/// stored something since the segment began, `size` bytes from those addresses.  Bytes the
/// source never wrote are indeterminate and are not compared: whatever the binary holds there
/// is one of the values they may have.  (As at a call that hands the object over, see
/// `match_dynamic`; the step then starts with both the same unknown, `loops::start_state`.)
fn dyn_agree(
    ctx: &mut Ctx,
    job: &Job,
    (c_log, m_mem): (&[crate::sym::Write], &Mem),
    (base, bb, size): (T, T, T),
    name: &str,
) -> R<()> {
    let name = name.trim_start_matches('&');
    // Where to look: (offset in the object, size, whether the location is known to be inside).
    let mut locs: Vec<(T, u8, bool)> = Vec::new();
    for w in c_log.iter().filter(|w| w.havoc.is_none()) {
        let off = ctx.tm.sub(w.addr, base);
        let known = w.guard.is_none();
        if !locs.contains(&(off, w.size, known)) {
            locs.push((off, w.size, known));
        }
    }
    let stack: Vec<(T, u8)> = ctx
        .region(bb)
        .and_then(|r| m_mem.private.get(&r))
        .map(|log| {
            log.iter()
                .filter(|w| w.havoc.is_none())
                .map(|w| (w.addr, w.size))
                .collect()
        })
        .unwrap_or_default();
    for (addr, n) in stack {
        let off = ctx.tm.sub(addr, bb);
        if locs.iter().any(|l| l.0 == off && l.1 == n) {
            continue;
        }
        // A store wholly outside the block is none of its contents.
        let nk = ctx.tm.konst(32, n as u64);
        let after = ctx.tm.ule(size, off);
        let back = ctx.tm.sub(bb, addr);
        let before = ctx.tm.ule(nk, back);
        let outside = ctx.tm.and(after, before);
        if ctx.implied(outside) {
            continue;
        }
        for j in 0..n {
            let o = ctx.tm.add_const(off, j as u64);
            if !locs.iter().any(|l| l.0 == o && l.1 == 1) {
                locs.push((o, 1, false));
            }
        }
    }
    for (off, n, known) in locs {
        let ca = ctx.tm.add(base, off);
        let mut c_init = |ctx: &mut Ctx, a: T, s: u8| ctx.tm.load(crate::sym::UNINIT_EPOCH, a, s);
        let cv = ctx.read_world(c_log, ca, n, &mut c_init);
        let parts: Vec<(T, u8, T)> = if !ctx.mentions_uninit(cv) {
            vec![(off, n, cv)]
        } else {
            (0..n)
                .filter_map(|j| {
                    let o = ctx.tm.add_const(off, j as u64);
                    let a = ctx.tm.add_const(ca, j as u64);
                    let b = ctx.read_world(c_log, a, 1, &mut c_init);
                    (!ctx.mentions_uninit(b)).then_some((o, 1, b))
                })
                .collect()
        };
        for (off, n, cv) in parts {
            let ba = ctx.tm.add(bb, off);
            let mut init = image_init(job.image, m_mem.epoch, None);
            let bv = ctx.mem_read(m_mem, ba, n, &mut init);
            if cv == bv {
                continue;
            }
            let what = format!("{name} (offset {}) at a loop head", ctx.tm.show(off));
            if known {
                prove_eq(ctx, cv, bv, &what)?;
            } else {
                let nk = ctx.tm.konst(32, n as u64);
                let fits = ctx.tm.ule(nk, size);
                let room = ctx.tm.sub(size, nk);
                let low = ctx.tm.ule(off, room);
                let inside = ctx.tm.and(fits, low);
                ctx.pc.push(inside);
                let r = prove_eq(ctx, cv, bv, &what);
                ctx.pc.pop();
                r?;
            }
        }
    }
    Ok(())
}

/// The bytes of the string literal a constant C-side pointer points into, from that pointer on.
/// Of several literals located there (one may be the tail of another, or a data pointer may
/// have placed one inside another), the longest rest: a copy of it is a copy of each.
fn literal_at<'a>(env: &'a CEnv<'a>, addr: u32) -> Option<&'a [u8]> {
    (env.prog.strings.iter().zip(&env.str_addr))
        .filter_map(|(s, a)| {
            let o = addr.checked_sub((*a)?)? as usize;
            s.get(o..).filter(|r| !r.is_empty())
        })
        .max_by_key(|r| r.len())
}

/// Are `c` and `b` pointers to the same string literal?  The source's pointer is where cverif
/// located the literal; the binary may use any read-only copy of the same bytes (which copy is
/// used is not something a C program can rely on), but one in bytes that are no object of the
/// program (`c::exec::holds_literal`).
fn same_literal(ctx: &mut Ctx, job: &Job, c: T, b: T) -> bool {
    if ctx.tm.width(c) != 32 || ctx.tm.width(b) != 32 {
        return false;
    }
    // The solver is asked for the binary's value only once the source's is known to be the
    // address of a literal: `unique_value` is a query, and an expensive one on a product.
    if c != b
        && let Some(ca) = ctx.tm.as_const(c)
        && let Some(lit) = literal_at(job.env, ca as u32)
        && let Some(ba) = ctx.unique_value(b)
        && ca != ba
    {
        return job.env.holds_literal(job.image, ba as u32, lit);
    }
    false
}

/// The part of a value the source hands to the outside world (an argument, a result, a byte
/// of memory a callee or the caller can read) that the binary must reproduce: the source's
/// value `c` without the bytes that are the contents of never-written local memory, and the
/// binary's `b` without the same bytes.  `None` when every byte of `c` is such a byte.
///
/// Sound because such a byte holds an indeterminate value (C11 6.7.9p10, 6.2.4p6): a byte
/// (`unsigned char`, which every object can be copied as, 6.2.6.1p4) has no trap
/// representation, so its value is unspecified (3.19.3), and every value is one the source
/// may hand over.  Each read of it may give a different one (WG14's answer to DR 451): the
/// copy the binary hands over need not be consistent with another use of the same byte, and
/// any use the source makes of it other than copying it whole (arithmetic on it, a bit of it,
/// a branch on it) is no byte of that kind, stays in the comparison and is compared.  A value
/// read from such memory only as a plain copy (a member of a struct copied whole that the
/// source never set, padding, a local passed before it is written) is what compilers drop or
/// pass as whatever a register holds.  Only whole bytes go: the bits of the value that are
/// not indeterminate (the zero upper bytes of a promoted `unsigned char`) are compared.
fn determinate_part(ctx: &mut Ctx, c: T, b: T) -> Option<(T, T)> {
    use crate::term::Node;
    let w = ctx.tm.width(c);
    if !ctx.mentions_uninit(c) || !w.is_multiple_of(8) || ctx.tm.width(b) != w {
        return Some((c, b));
    }
    let mut kept: Option<(T, T)> = None;
    for j in 0..w / 8 {
        let cj = ctx.tm.extract(c, 8 * j, 8);
        if matches!(ctx.tm.node(cj), Node::Load(m, _) if *m >= crate::sym::UNINIT_EPOCH) {
            continue;
        }
        let bj = ctx.tm.extract(b, 8 * j, 8);
        kept = Some(match kept {
            None => (cj, bj),
            Some((ck, bk)) => (ctx.tm.concat(cj, ck), ctx.tm.concat(bj, bk)),
        });
    }
    kept
}

/// Compare a pointer `c` the source hands over with the binary's `b`, when `c` points to a
/// string literal: two different constant addresses of identical read-only string contents
/// are equal (`same_literal`), and a literal that was not located in the image (a private
/// object of the source's, `CExec::str_bases`) is wherever the binary's pointer is, if the
/// bytes there are the literal's rest.  None when `c` is no such pointer.
///
/// A difference in a literal whose text a not_sure answer decides (`Program::not_sure_strings`)
/// says so (`NOT_SURE_LITERAL`): it is what this reading of the source passes, and no callee
/// is followed to settle it (see `not_sure_difference`).
fn literal_pointer(ctx: &mut Ctx, job: &Job, cx: &CExec, (c, b): (T, T), what: &str) -> Option<R<()>> {
    if same_literal(ctx, job, c, b) {
        return Some(Ok(()));
    }
    let prog = job.env.prog;
    // A located literal of that kind, passed as another pointer that is no copy of it.
    if ctx.tm.width(c) == 32
        && ctx.tm.width(b) == 32
        && let Some(ca) = ctx.tm.as_const(c)
        && (prog.not_sure_strings.iter()).any(|&sid| {
            let len = prog.strings[sid as usize].len() as u64;
            job.env.str_addr[sid as usize].is_some_and(|a| (a as u64..a as u64 + len).contains(&ca))
        })
        && let Some(ba) = ctx.unique_value(b)
        && ba != ca
    {
        return Some(Err(Stop::Mismatch(
            format!(
                "{what}: binary passes {ba:#x} where the source passes {ca:#x}, a string literal{NOT_SURE_LITERAL}"
            ),
            None,
        )));
    }
    let (base, off) = ctx.private_split(c)?;
    let &sid = cx.str_bases.get(&base)?;
    // A literal that was not located in the image by content search.
    let lit = &prog.strings[sid as usize];
    if let Some(o) = ctx.tm.as_const(off)
        && let Some(ba) = ctx.unique_value(b)
        && let Some(rest) = lit.get(o as usize..)
    {
        if job.env.holds_literal(job.image, ba as u32, rest) {
            return Some(Ok(()));
        }
        let decided = if prog.not_sure_strings.contains(&sid) {
            NOT_SURE_LITERAL
        } else {
            ""
        };
        return Some(Err(Stop::Mismatch(
            format!("{what}: binary passes {ba:#x}, which does not hold the source's string literal{decided}"),
            None,
        )));
    }
    Some(prove_eq(ctx, c, b, what))
}

/// What the reason of a difference in a string literal whose text a not_sure answer decides
/// says (see `literal_pointer`).
const NOT_SURE_LITERAL: &str = " (whose text a not_sure answer decides)";

/// What an INCONCLUSIVE result adds to such a difference (see `not_sure_difference`).
const NOT_FOLLOWED: &str = "; the callee is not followed for it";

/// Whether `e`, the failure of an attempt that compared calls as calls, is a difference in a
/// string literal whose text a not_sure answer decides.  Where the attempt has a callee it
/// could follow to settle it, the callee is not followed and the path is INCONCLUSIVE.
///
/// The value is what this reading of the source hands over: in another reading the literal
/// holds other bytes (`__FILE__` where a header falls back to it for a `__FILE_NAME__` the
/// compiler may predefine, and the binary passes the base name).  Following the callee would
/// take it on both sides with the two values as deep as its callees go (Trezor's `ensure`:
/// `__fatal_error`, its error screen, the reboot), for every caller, at a cost of minutes per
/// function, to find the difference again there.  Not following it is sound: an INCONCLUSIVE
/// path keeps the function from being PROVED in this reading, and so in every reading
/// (`readings` merges them: proved under the other one, INCONCLUSIVE naming both).  It is no
/// difference either: a difference an attempt that compares calls as calls finds may lie on a
/// path the callees' real results rule out, which only following them shows (Trezor's
/// bootloader `main`, where the binary makes another call there).  Without a callee to follow
/// (the attempt that follows them all, or a callee with no code), the difference stands.
fn not_sure_difference(e: &Stop) -> bool {
    matches!(e, Stop::Mismatch(w, _) if w.contains(NOT_SURE_LITERAL))
}

/// A live stack slot cannot overlap an object of static storage duration.
/// Supply this fact lazily, for the pair a counterexample puts together
/// (issue #152). Use only a bound, fixed-size slot and the actual bytes of
/// a definition in the image. The rest of a writable segment, including
/// gaps between objects and space reserved for the stack, stays available.
fn static_separation(ctx: &mut Ctx, job: &Job, esc: &Escapes, ev: &Event, model: &Env) -> Option<T> {
    let mut memo = Default::default();
    for obj in &ev.escaped {
        let Some(&(bb, _, size)) = esc.map.get(&obj.base) else {
            continue;
        };
        if size == 0 || obj.dynamic.is_some() {
            continue;
        }
        let base = ctx.tm.eval(bb, model, &mut memo) as u32;
        let Some(end) = base.checked_add(size) else { continue };
        for (g, &addr) in job.prog.globals.iter().zip(&job.env.global_addr) {
            let Some(addr) = addr else { continue };
            if !g.defined || addr >= end || job.env.is_synthetic(addr) {
                continue;
            }
            let Some(n) = job.prog.size_of(g.ty) else { continue };
            if n == 0
                || addr.checked_add(n).is_none_or(|top| top <= base)
                || !job.image.segment_at(addr).is_some_and(|s| s.writable)
                || job.image.read(addr, n).is_none()
                || !job
                    .image
                    .symbols
                    .iter()
                    .any(|s| s.kind == SymKind::Object && s.addr == addr && s.size >= n)
            {
                continue;
            }
            let len = ctx.tm.konst(32, size as u64);
            let a = ctx.tm.konst(32, addr as u64);
            let n = ctx.tm.konst(32, n as u64);
            return Some(apart(ctx, bb, len, a, n));
        }
    }
    None
}

/// Compare a value the source hands to the outside world with the binary's.  Besides plain
/// equality this accepts pointers that correspond: the address of a C local against its slot in
/// the binary's stack frame (the correspondence is fixed the first time it is seen), and string
/// literals against any read-only copy of the same bytes.
fn match_value(
    ctx: &mut Ctx,
    job: &Job,
    cx: &CExec,
    esc: &mut Escapes,
    ev: &Event,
    (c, b): (T, T),
    what: &str,
) -> R<()> {
    if c == b {
        return Ok(());
    }
    let Some((c, b)) = determinate_part(ctx, c, b) else {
        return Ok(());
    };
    let prove = |ctx: &mut Ctx, esc: &Escapes| {
        let mut result = prove_eq(ctx, c, b, what);
        while let Err(Stop::Mismatch(_, Some(model))) = &result
            && let Some(fact) = static_separation(ctx, job, esc, ev, model)
            && !ctx.pc.contains(&fact)
        {
            ctx.pc.push(fact);
            result = prove_eq(ctx, c, b, what);
        }
        result
    };
    if ctx.tm.width(c) != 32 {
        bind_from_bits(ctx, job, esc, &ev.escaped, (c, b), what)?;
        return prove(ctx, esc);
    }
    if let Some(r) = literal_pointer(ctx, job, cx, (c, b), what) {
        return r;
    }
    let Some((base, off)) = ctx.private_split(c) else {
        bind_from_bits(ctx, job, esc, &ev.escaped, (c, b), what)?;
        return prove(ctx, esc);
    };
    let Some(obj) = ev.escaped.iter().find(|e| e.base == base) else {
        return prove(ctx, esc);
    };
    if obj.dynamic.is_some() {
        return bind_dynamic(ctx, job, esc, ev, obj, (off, b), what);
    }
    let name = obj.name.trim_start_matches('&');
    let bb = match esc.map.get(&base) {
        Some(e) => e.0,
        None => {
            let bb = ctx.tm.sub(b, off);
            let sp0 = job.regs[13];
            // (the path may pin an offset that is not a constant as a term: a frame laid out
            // after an allocation whose size the path determines)
            let rel = ctx.tm.sub(bb, sp0);
            let Some(d) = ctx.unique_value(rel) else {
                // A missing store can leave the old word of a global where
                // the source exposes a local's address. Its value might be
                // a stack address on some inputs, but a feasible null value
                // rules out every placement. Do not use a path selected by
                // the still unknown address of that local as a witness.
                if obj.size > 0
                    && ctx.tm.as_const(off) == Some(0)
                    && matches!(ctx.tm.node(b), crate::term::Node::Load(_, a) if ctx.tm.as_const(*a).is_some())
                    && !ctx.pc.iter().any(|&p| ctx.address_bases(p).contains(&base))
                {
                    let nonnull = ctx.tm.nonzero(b);
                    if let Err(Some(witness)) = ctx.check(nonnull) {
                        return Err(Stop::Mismatch(
                            format!("{what}: source passes the address of local {name}, binary passes null"),
                            Some(witness),
                        ));
                    }
                }
                UNPLACED.with(|u| u.set(true));
                return Err(Stop::Unsupported(format!(
                    "{what}: source passes the address of local {name}, binary passes {} which is not a fixed stack slot",
                    ctx.tm.show(b)
                )));
            };
            let d = d as u32 as i32 as i64;
            bind_slot(ctx, job, esc, &ev.escaped, obj, (bb, d), what)?
        }
    };
    let expect = ctx.tm.add(bb, off);
    if expect == b {
        return Ok(());
    }
    let e = ctx.tm.eq(expect, b);
    match ctx.check(e) {
        Ok(()) => Ok(()),
        Err(Some(_)) => Err(Stop::Mismatch(
            format!(
                "{what}: source passes the address of local {name}, binary passes {} instead of {}",
                ctx.tm.show(b),
                ctx.tm.show(expect)
            ),
            None,
        )),
        Err(None) => Err(Stop::Inconclusive(format!("{what}: prover gave up"))),
    }
}

/// A supervisor call without a `memory` clobber is given `want`, a pointer into a local whose
/// place in the binary's frame is not known yet: say so and stop.
///
/// Such a statement declares that it reads and writes no memory, so the compiler may leave
/// the local unstored at the instruction (GCC does) and use its old value after it.  The
/// source then records no contents for the handler to see, and nothing ties the local to a
/// stack slot.  A local placed by an earlier call or by a statement with the clobber is
/// compared as any pointer is.
fn unplaced_without_clobber(ctx: &mut Ctx, cx: &CExec, esc: &Escapes, ev: &Event, want: T, what: &str) -> R<()> {
    // (not on a path run only to see where it goes, which compares nothing)
    if ev.asm != Some(false) || ctx.no_compare || ctx.tm.width(want) != 32 {
        return Ok(());
    }
    let Some((base, _)) = ctx.private_split(want) else {
        return Ok(());
    };
    if esc.map.contains_key(&base) || esc.dynamic.contains_key(&base) {
        return Ok(());
    }
    let Some((_, _, name)) = cx.local_shapes.get(&base) else {
        return Ok(());
    };
    let name = name.trim_start_matches('&');
    Err(Stop::Unsupported(format!(
        "{what}: the address of local {name} is passed by a statement without a \"memory\" clobber, which declares that the handler neither reads nor writes the local"
    )))
}

/// Places in the frame (offsets from the entry stack pointer) that the binary's value `b` is
/// computed from: `SP0 + d` itself, or the low bits of it (`SP0[7:0] + d`, the low byte of
/// such an address).  Candidates only: whoever uses one checks it.
fn slot_candidates(ctx: &mut Ctx, job: &Job, b: T) -> Vec<i64> {
    use crate::term::Node;
    let sp0 = job.regs[13];
    let mut out: Vec<i64> = Vec::new();
    let (mut seen, mut stack) = (HashSet::new(), vec![b]);
    while let Some(x) = stack.pop() {
        if !seen.insert(x) || seen.len() > 256 {
            continue;
        }
        let w = ctx.tm.width(x);
        let d = if w == 32 {
            ctx.tm.const_diff(x, sp0).map(|d| d as u32 as i32 as i64)
        } else if let Node::Sum(ts, k) = ctx.tm.node(x).clone()
            && w < 32
            && ts.len() == 1
            && ts[0].1 == 1
            && ctx.tm.extract(sp0, 0, w) == ts[0].0
        {
            // The low w bits of SP0 + d, d sign-extended (a frame is small).
            Some(((k << (64 - w)) as i64) >> (64 - w))
        } else {
            None
        };
        if let Some(d) = d {
            if d.unsigned_abs() <= FRAME_SPAN as u64 && !out.contains(&d) {
                out.push(d);
            }
            continue;
        }
        let n = ctx.tm.node(x);
        if !matches!(n, crate::term::Node::Load(..)) {
            crate::bv::Prover::push_children(n, &mut stack);
        }
    }
    out
}

/// The source's value `c` is computed from the address of a local in `escaped` (those the
/// callee of the event being matched can reach; some bits of it: one byte of a pointer written
/// out a byte at a time, a pointer with a tag in its low bits) and the place of that local in the binary's frame is not fixed yet.  Look for
/// the place in the frame for which the binary's value `b` is the source's, and fix it there
/// (see `bind_slot`, which checks that the place can hold the local).  When no place is found,
/// or several would do (the value does not tell them apart, as a single byte of the address in
/// a large frame does not), nothing is fixed, and the comparison that follows reports the escape.
///
/// Sound for whichever place is chosen: the standard leaves the address of a local open, so
/// the binary may choose any place that can hold it, and from then on the source's object and
/// the binary's slot are one memory, whose contents are compared wherever the outside world can
/// see them.  Requiring the place to be the only one keeps a difference found afterwards a real
/// one: no other choice of the binary's would have made the values agree.
fn bind_from_bits(
    ctx: &mut Ctx,
    job: &Job,
    esc: &mut Escapes,
    escaped: &[crate::sym::Escaped],
    (c, b): (T, T),
    what: &str,
) -> R<()> {
    for base in ctx.address_bases(c) {
        let Some(obj) = escaped.iter().find(|e| e.base == base) else {
            continue;
        };
        if obj.dynamic.is_some() || esc.map.contains_key(&base) || ctx.bound.contains(&base) {
            continue;
        }
        let sp0 = job.regs[13];
        let top = job.frame_top() as i64;
        // Between the stack pointer at the call (below it, the callee's own frame would be over
        // the local) and the top of the frame; or as deep as the function's code can take the
        // stack pointer, when the one at the call is not a known distance from the entry's.
        let depth = match esc.sp.and_then(|sp| ctx.tm.const_diff(sp, sp0)) {
            Some(d) => -(d as u32 as i32 as i64),
            None => *job.frame_depth.get_or_init(|| frame_depth(job.image, job.entry)),
        }
        .min(FRAME_SPAN as i64);
        if top - (obj.size as i64) < -depth {
            continue;
        }
        // The places the local could have: inside the frame, aligned for its type.
        let rel = ctx.tm.sub(base, sp0);
        let pos = ctx.tm.add_const(rel, FRAME_SPAN as u64);
        let lo = ctx.tm.konst(32, (FRAME_SPAN as i64 - depth) as u64);
        let hi = ctx.tm.konst(32, (FRAME_SPAN as i64 + top - obj.size as i64) as u64);
        let above = ctx.tm.ule(lo, pos);
        let below = ctx.tm.ule(pos, hi);
        let mask = ctx.tm.konst(32, obj.align.clamp(1, 8) as u64 - 1);
        let low = ctx.tm.and(rel, mask);
        let zero = ctx.tm.konst(32, 0);
        let al = ctx.tm.eq(low, zero);
        let agree = ctx.tm.eq(c, b);
        let mut want = ctx.tm.and(above, below);
        want = ctx.tm.and(want, al);
        want = ctx.tm.and(want, agree);
        let mut cands = slot_candidates(ctx, job, b);
        // Failing those, a place for which the solver finds the two values equal on some input.
        let not_want = ctx.tm.not(want);
        if let Err(Some(env)) = ctx.check(not_want) {
            let mut memo = Default::default();
            let d = ctx.tm.eval(rel, &env, &mut memo) as u32 as i32 as i64;
            if !cands.contains(&d) {
                cands.push(d);
            }
        }
        for d in cands {
            // (The entry stack pointer is aligned to 8 bytes: an offset that is not aligned for
            // the local gives an address that is not.)
            if d.rem_euclid(obj.align.clamp(1, 8) as i64) != 0 {
                continue;
            }
            let bb = ctx.tm.add_const(sp0, d as u64);
            let same = ctx.tm.eq(base, bb);
            ctx.pc.push(same);
            let fits = ctx.check(agree).is_ok();
            ctx.pc.pop();
            if !fits {
                continue;
            }
            // The only place: no other one in the frame makes the values agree on any input.
            let other = ctx.tm.ne(base, bb);
            let elsewhere = ctx.tm.and(want, other);
            let never = ctx.tm.not(elsewhere);
            if ctx.check(never).is_err() {
                break;
            }
            return match bind_slot(ctx, job, esc, escaped, obj, (bb, d), what) {
                Ok(_) => Ok(()),
                Err(Stop::Mismatch(m, _)) => Err(Stop::Unsupported(format!(
                    "{m} (a place found from a value computed from the address of the local)"
                ))),
                Err(e) => Err(e),
            };
        }
    }
    Ok(())
}

/// The two sides part ways here: the binary calls, returns or stops where the source's next
/// event is `ev` (or where the source has no event left, `ev` `None`), and the source's path
/// condition depends on the address of a local whose place in the binary's frame is not fixed
/// yet.  Such a path condition comes from reading the address back as data: the source stored
/// it in world memory (`g = (const uint8_t[]){...}`) and then read bytes through a pointer of
/// unknown origin that may point at that word (the operand of a `memcmp` the binary expands
/// inline, #55).  The source run gives the address a free value, so for one input its branch
/// may go either way, and the binary, which reads back the address it chose, seems to take the
/// other branch.
///
/// Where the world memory the source holds at that point (at `ev`, or at the end of the path)
/// has the local's address at a fixed location and the binary's world memory there holds a
/// place in its frame, that place is fixed as the local's (see `bind_from_bits`: the only
/// place in the frame for which the two values agree, inside the frame, aligned for the local,
/// apart from the locals placed already, and one the source's assumptions about the address
/// allow).  Sound for whichever place is chosen, as there: the standard leaves the address of a
/// local open, and a binary matched with the source for one place it could have is matched
/// with an execution of the program.  It is the place the binary's own world memory gives the
/// local, the one the comparison of that location fixes (`bind_from_bits` at a call,
/// `eq_at_return` at the return) on the paths of the binary that do not part ways here.
///
/// The checks that place the local are made under the source's path condition (the first
/// `src_pc` facts) and the places fixed already (the equalities of `esc`), never under the
/// binary's branch decisions: those are what is being decided, and under them the placement
/// may be contradictory, which would make every check hold.  The caller then reports the
/// difference as before (`Stop::Mismatch` without a witness), and the driver asks whether some
/// input takes the path: if none does with the local at that place, no execution of the
/// program with the local where the binary keeps it takes the two paths together, and the
/// path is dropped (`Stop::Undefined`); otherwise the witness has the local at the binary's own
/// place, the only one for which the two sides agree on the stored address, and the
/// difference is a real one.
///
/// Where no such place is found, or the placement fails a check, nothing is fixed and the
/// difference is reported as before: this only ever turns a difference into a dropped path
/// where the binary's own placement rules the path out.
#[allow(clippy::too_many_arguments)]
fn bind_at_parting(
    ctx: &mut Ctx,
    job: &Job,
    cx: &crate::c::exec::CExec,
    esc: &mut Escapes,
    m: &Machine,
    ev: Option<&Event>,
    src_pc: usize,
) -> bool {
    bind_parting_stored(ctx, job, cx, esc, m, ev, src_pc);
    bind_parting_branches(ctx, job, cx, esc, ev, src_pc)
}

/// The two sides part ways (see `bind_at_parting`) and a branch of the source was decided by
/// the address of a local whose place in the binary's frame is not fixed: a routine that
/// measures the stack compares `top - (char *)&local` with a limit (MicroPython's
/// `mp_stack_check`, #197).  The source run gives the address a free value, so its branch may
/// go either way on one input, while the binary, which computes the address from its stack
/// pointer, goes one way.
///
/// The standard does not say where a local lives: the binary is right if what it does is
/// what the source does with the local at *some* place the binary's frame can hold it, the
/// same place on every path.  The places looked at are those the binary's own branch
/// decisions on this path are computed from (`sp0 + d`).  One is taken where, with the local
/// there, no input takes the source's path and the binary's together: it is then fixed as the
/// local's (`bind_slot`: inside the frame the function's code allocates, aligned for the
/// type, apart from the other locals placed, and a place the source's assumptions about the
/// address allow, all checked without the binary's decisions), and the path is dropped as
/// one no input takes (the function answers true, and the caller stops with
/// `Stop::Undefined`).
///
/// What keeps this sound is that the place is one for the whole function (`Job::places`):
/// a pair of paths is only ever ruled out under the one place recorded for the local, and a
/// path that places the same local elsewhere, by any of the other ways (`bind_slot` at a
/// call, `bind_dangling` at the return), is not proved.  So with the local at the recorded
/// place, every input takes a pair of paths that was compared, and those were proved for
/// whatever the address is (the local still free) or for that very place.  A binary whose
/// branch goes the other way, or that tests one place and passes another, is left with a
/// pair of paths some input takes with the local at its place, and that is reported.
///
/// Where no place rules the path out, nothing is fixed and the difference is reported as
/// before.
fn bind_parting_branches(
    ctx: &mut Ctx,
    job: &Job,
    cx: &crate::c::exec::CExec,
    esc: &mut Escapes,
    ev: Option<&Event>,
    src_pc: usize,
) -> bool {
    /// Most locals placed together, places tried for each and questions asked of the solver.
    const BASES: usize = 4;
    const PLACES: usize = 6;
    const QUESTIONS: usize = 48;
    if ctx.no_compare || src_pc > ctx.pc.len() {
        return false;
    }
    // The locals the source's branches were decided by, not placed yet.
    let mut bases: Vec<T> = Vec::new();
    for i in 0..src_pc {
        let t = ctx.pc[i];
        if !ctx.unbound_address_used(t) {
            continue;
        }
        for base in ctx.address_bases(t) {
            if !ctx.bound.contains(&base)
                && !esc.map.contains_key(&base)
                && !bases.contains(&base)
                && cx.local_shapes.contains_key(&base)
            {
                bases.push(base);
            }
        }
    }
    if bases.is_empty() || bases.len() > BASES {
        return false;
    }
    let sp0 = job.regs[13];
    let top = job.frame_top() as i64;
    let depth = (*job.frame_depth.get_or_init(|| frame_depth(job.image, job.entry))).min(FRAME_SPAN as i64);
    // The binary's decisions (and the places fixed on the way), apart from the source's.
    let rest = ctx.pc.split_off(src_pc);
    // The places the binary's decisions are computed from.
    let mut seen_places: Vec<i64> = Vec::new();
    for &t in &rest {
        // (An equality that places a local is no decision of the binary's.)
        if esc.map.iter().any(|(&b, &(bb, _, _))| ctx.tm.eq(b, bb) == t) {
            continue;
        }
        for d in slot_candidates(ctx, job, t).into_iter().chain(sum_places(ctx, sp0, t)) {
            if !seen_places.contains(&d) {
                seen_places.push(d);
            }
        }
    }
    // For each local, those that could hold it; the one place the function's other paths
    // gave it, where they did.
    let mut shapes: Vec<crate::sym::Escaped> = Vec::new();
    let mut cands: Vec<Vec<i64>> = Vec::new();
    for &base in &bases {
        let Some((size, align, name)) = cx.local_shapes.get(&base).cloned() else {
            continue;
        };
        let known = job.places.borrow().get(name.trim_start_matches('&')).cloned();
        let mut ds: Vec<i64> = match known {
            Some((_, Some(p))) => vec![p],
            Some((all, None)) if all.len() == 1 => all.into_iter().collect(),
            Some((all, None)) if all.len() > 1 => Vec::new(),
            _ => {
                // The binary's place may be that of a part of the local (an element of an
                // array, a member): the local is then as far below it as the source's own
                // decisions are from the local's address.
                let mut within: Vec<i64> = vec![0];
                for i in 0..src_pc {
                    for o in sum_places(ctx, base, ctx.pc[i]) {
                        if (0..size as i64).contains(&o) && !within.contains(&o) {
                            within.push(o);
                        }
                    }
                }
                let mut ds = Vec::new();
                for &d in &seen_places {
                    for &o in &within {
                        if !ds.contains(&(d - o)) {
                            ds.push(d - o);
                        }
                    }
                }
                ds
            }
        };
        ds.retain(|&d| d + size as i64 <= top && d >= -depth && d.rem_euclid(align.clamp(1, 8) as i64) == 0);
        ds.truncate(PLACES);
        if ds.is_empty() {
            continue;
        }
        shapes.push(crate::sym::Escaped {
            base,
            size,
            align,
            dynamic: None,
            name,
            pre: Vec::new(),
            post: Vec::new(),
            ty: None,
        });
        cands.push(ds);
    }
    // The fewest locals whose places rule the path out: first each alone, then two together,
    // and so on (two copies of an inlined routine each have their local).
    let n = shapes.len();
    if n == 0 {
        ctx.pc.extend(rest);
        return false;
    }
    // (A path no input takes wherever the locals are says nothing about their places.)
    ctx.pc.extend(rest.iter().copied());
    let never = ctx.tm.fals();
    let dead = ctx.check(never).is_ok();
    ctx.pc.truncate(src_pc);
    if dead {
        ctx.pc.extend(rest);
        return false;
    }
    let mut asked = 0usize;
    let mut chosen: Option<Vec<(usize, i64)>> = None;
    'search: for k in 1..=n {
        for set in 1u32..1 << n {
            if set.count_ones() as usize != k {
                continue;
            }
            let members: Vec<usize> = (0..n).filter(|i| set >> i & 1 == 1).collect();
            let mut pick = vec![0usize; k];
            loop {
                let places: Vec<(usize, i64)> = members.iter().zip(&pick).map(|(&i, &j)| (i, cands[i][j])).collect();
                // (Two locals of the source are two objects: never over one another here.)
                let apart = places.iter().enumerate().all(|(x, &(i, d))| {
                    places[..x]
                        .iter()
                        .all(|&(i2, d2)| d + shapes[i].size as i64 <= d2 || d2 + shapes[i2].size as i64 <= d)
                });
                if apart {
                    asked += 1;
                    if asked > QUESTIONS {
                        break 'search;
                    }
                    // The path condition with the locals at those places: each address
                    // replaced by its place, which says the same as adding the equalities
                    // (the addresses are free symbols) and leaves the solver two sides that
                    // read alike.
                    let mut at: HashMap<T, T> = HashMap::new();
                    for &(i, d) in &places {
                        at.insert(shapes[i].base, ctx.tm.add_const(sp0, d as u64));
                    }
                    let mut memo = HashMap::new();
                    let source: Vec<T> = ctx.pc.clone();
                    for t in ctx.pc.iter_mut() {
                        *t = ctx.tm.subst(*t, &at, &mut memo);
                    }
                    for &t in &rest {
                        let t = ctx.tm.subst(t, &at, &mut memo);
                        ctx.pc.push(t);
                    }
                    let never = ctx.tm.fals();
                    let ruled_out = ctx.check(never).is_ok();
                    ctx.pc = source;
                    if ruled_out {
                        chosen = Some(places);
                        break 'search;
                    }
                }
                // (The next choice of places for these locals.)
                let mut x = 0;
                while x < k {
                    pick[x] += 1;
                    if pick[x] < cands[members[x]].len() {
                        break;
                    }
                    pick[x] = 0;
                    x += 1;
                }
                if x == k {
                    break;
                }
            }
        }
    }
    let Some(places) = chosen else {
        ctx.pc.extend(rest);
        return false;
    };
    // Fix them, under the source's path condition and the places fixed already; all of
    // them or none.
    let placed: Vec<T> = (esc.map.iter())
        .map(|(&base, &(bb, _, _))| ctx.tm.eq(base, bb))
        .filter(|t| rest.contains(t))
        .collect();
    let before = ctx.pc.len();
    ctx.pc.extend(placed.iter().copied());
    // The locals a place must keep apart from: those the callee of `ev` can reach, every
    // local placed already and those placed here.
    let mut escaped: Vec<crate::sym::Escaped> = ev.map(|ev| ev.escaped.clone()).unwrap_or_default();
    let mut whole = true;
    for &base in esc.map.keys() {
        if escaped.iter().any(|e| e.base == base) {
            continue;
        }
        match cx.local_shapes.get(&base).cloned() {
            Some((size, align, name)) => escaped.push(crate::sym::Escaped {
                base,
                size,
                align,
                dynamic: None,
                name,
                pre: Vec::new(),
                post: Vec::new(),
                ty: None,
            }),
            // (A placed local of unknown shape: it could not be kept apart from.)
            None => whole = false,
        }
    }
    for &(i, _) in &places {
        if !escaped.iter().any(|e| e.base == shapes[i].base) {
            escaped.push(shapes[i].clone());
        }
    }
    let sp = esc.sp.take();
    let sp_bound = ctx.bound.contains(&sp0);
    let n_fixed = ctx.pc.len();
    let mut done: Vec<T> = Vec::new();
    let mut ok = whole;
    for &(i, d) in &places {
        if !ok {
            break;
        }
        let obj = &shapes[i];
        let bb = ctx.tm.add_const(sp0, d as u64);
        let what = format!(
            "where the two sides part: a branch decided by the address of {}",
            obj.name
        );
        done.push(obj.base);
        ok = bind_slot(ctx, job, esc, &escaped, obj, (bb, d), &what).is_ok();
    }
    esc.sp = sp;
    let fixed: Vec<T> = ctx.pc.drain(n_fixed..).collect();
    ctx.pc.truncate(before);
    ctx.pc.extend(rest);
    if !ok {
        for base in done {
            esc.map.remove(&base);
            ctx.bound.remove(&base);
        }
        if !sp_bound {
            ctx.bound.remove(&sp0);
        }
        return false;
    }
    ctx.pc.extend(fixed);
    let mut rec = job.places.borrow_mut();
    for &(i, d) in &places {
        if let Some(e) = rec.get_mut(shapes[i].name.trim_start_matches('&')) {
            e.1 = Some(d);
        }
    }
    true
}

/// Places in the frame (offsets from the entry stack pointer `sp0`) that `t` may be computed
/// from, where the address is one term of a sum: `x - (sp0 + d)` is kept as `x - sp0 - d`, in
/// which `sp0 + d` is no term of its own (see `slot_candidates` for those that are).  The same
/// for the offsets from another base address.  Candidates only: whoever uses one checks it.
fn sum_places(ctx: &Ctx, sp0: T, t: T) -> Vec<i64> {
    use crate::term::Node;
    let mut out: Vec<i64> = Vec::new();
    let (mut seen, mut stack) = (HashSet::new(), vec![t]);
    while let Some(x) = stack.pop() {
        if !seen.insert(x) || seen.len() > 256 {
            continue;
        }
        let n = ctx.tm.node(x);
        if let Node::Sum(ts, k) = n
            && ctx.tm.width(x) == 32
            && let Some(&(_, coeff)) = ts.iter().find(|p| p.0 == sp0)
        {
            let k = *k as u32 as i32 as i64;
            let d = match coeff as u32 {
                1 => Some(k),
                u32::MAX => Some(-k),
                _ => None,
            };
            if let Some(d) = d.filter(|d| d.unsigned_abs() <= FRAME_SPAN as u64 && !out.contains(d)) {
                out.push(d);
            }
        }
        if !matches!(n, Node::Load(..)) {
            crate::bv::Prover::push_children(n, &mut stack);
        }
    }
    out
}

/// The part of `bind_at_parting` that places a local from its address stored in world memory.
#[allow(clippy::too_many_arguments)]
fn bind_parting_stored(
    ctx: &mut Ctx,
    job: &Job,
    cx: &crate::c::exec::CExec,
    esc: &mut Escapes,
    m: &Machine,
    ev: Option<&Event>,
    src_pc: usize,
) {
    if ctx.no_compare || src_pc > ctx.pc.len() || !ctx.pc.iter().any(|&t| ctx.unbound_address_used(t)) {
        return;
    }
    let (writes, epoch) = match ev {
        Some(ev) => (&ev.writes[..], ev.epoch),
        None => (&cx.mem.world[..], cx.mem.epoch),
    };
    // (Each fixed location the source wrote, once; the value it holds there.)
    let mut seen: HashSet<(T, u8)> = HashSet::new();
    let mut pairs: Vec<(T, T, T)> = Vec::new();
    for w in writes {
        if w.havoc.is_some() || w.float || ctx.tm.as_const(w.addr).is_none() || !seen.insert((w.addr, w.size)) {
            continue;
        }
        let env = job.env;
        let mut c_init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, epoch);
        let cv = ctx.read_world(writes, w.addr, w.size, &mut c_init);
        if !ctx.unbound_address_used(cv) {
            continue;
        }
        let mut b_init = image_init(job.image, m.mem.epoch, None);
        let bv = ctx.read_world(&m.mem.world, w.addr, w.size, &mut b_init);
        pairs.push((w.addr, cv, bv));
    }
    if pairs.is_empty() {
        return;
    }
    // The locals that may be placed, and those the place must keep apart from: those the
    // callee of `ev` can reach, every local placed already (whether or not it is still live)
    // and the locals whose address the source left in world memory.  (Only `base`, `size`,
    // `align`, `name` and `dynamic` are looked at.)
    let mut escaped: Vec<crate::sym::Escaped> = ev.map(|ev| ev.escaped.clone()).unwrap_or_default();
    let mut bases: Vec<T> = esc.map.keys().copied().collect();
    for &(_, cv, _) in &pairs {
        bases.extend(ctx.address_bases(cv));
    }
    for base in bases {
        if escaped.iter().any(|e| e.base == base) {
            continue;
        }
        match cx.local_shapes.get(&base).cloned() {
            Some((size, align, name)) => escaped.push(crate::sym::Escaped {
                base,
                size,
                align,
                dynamic: None,
                name,
                pre: Vec::new(),
                post: Vec::new(),
                ty: None,
            }),
            // (A placed local of unknown shape: nothing is placed, as it could not be kept
            // apart from it.)
            None if esc.map.contains_key(&base) => return,
            None => {}
        }
    }
    // The source's path condition and the places fixed so far, without the binary's branches.
    let rest = ctx.pc.split_off(src_pc);
    let placed: Vec<T> = (esc.map.iter())
        .map(|(&base, &(bb, _, _))| ctx.tm.eq(base, bb))
        .filter(|t| rest.contains(t))
        .collect();
    let before = ctx.pc.len();
    ctx.pc.extend(placed.iter().copied());
    // (Not a call being matched: the whole frame the function's code can allocate.)
    let sp = esc.sp.take();
    let mut fixed = Vec::new();
    for (addr, cv, bv) in pairs {
        if !ctx.unbound_address_used(cv) {
            continue;
        }
        let what = format!("where the two sides part: value stored at {}", ctx.tm.show(addr));
        let n = ctx.pc.len();
        let ok = bind_from_bits(ctx, job, esc, &escaped, (cv, bv), &what).is_ok();
        // (What `bind_slot` added: the equalities that place the locals.)
        fixed.extend(ctx.pc.drain(n..));
        if !ok {
            break;
        }
    }
    esc.sp = sp;
    ctx.pc.truncate(before);
    ctx.pc.extend(rest);
    ctx.pc.extend(fixed);
}

/// Fix where the binary keeps the source's local `obj`, one of `escaped` (the locals the callee
/// of the event being matched can reach): at `bb`, `d` bytes from the entry stack pointer.  The
/// place must be inside the frame the function may use, apart from the other locals the callee
/// can reach at the same time and aligned for the object's type; from then on the source's
/// object and the binary's slot are the same memory (the path condition says the addresses are
/// equal).
///
/// Any such place will do: the standard does not say where a local lives, only that it lives
/// apart from every other object, and the comparisons made afterwards (the object's contents
/// wherever the outside world can see them) hold the binary to its choice.
#[allow(clippy::too_many_arguments)]
fn bind_slot(
    ctx: &mut Ctx,
    job: &Job,
    esc: &mut Escapes,
    escaped: &[crate::sym::Escaped],
    obj: &crate::sym::Escaped,
    (bb, d): (T, i64),
    what: &str,
) -> R<T> {
    let name = obj.name.trim_start_matches('&');
    let base = obj.base;
    let sp0 = job.regs[13];
    let top = job.frame_top() as i64;
    if d + obj.size as i64 > top {
        return Err(Stop::Mismatch(
            format!(
                "{what}: source passes the address of local {name}, binary passes a stack address outside its frame"
            ),
            None,
        ));
    }
    // Objects the callee can reach at the same time must not share storage.
    let live = |b: &T| escaped.iter().any(|e| e.base == *b);
    if esc
        .map
        .iter()
        .any(|(b2, &(_, d2, s2))| live(b2) && d < d2 + s2 as i64 && d2 < d + obj.size as i64)
    {
        return Err(Stop::Mismatch(
            format!("{what}: binary places local {name} over another local visible to the callee"),
            None,
        ));
    }
    let live_dyn: Vec<(T, T)> = esc.dynamic.iter().filter(|(b2, _)| live(b2)).map(|(_, v)| *v).collect();
    for (bb2, s2) in live_dyn {
        let p = ctx.tm.konst(32, (FRAME_SPAN as i64 + d) as u64);
        let n = ctx.tm.konst(32, obj.size as u64);
        let p2 = frame_pos(ctx, job, bb2);
        let ok = apart(ctx, p, n, p2, s2);
        frame_rule(ctx, ok, || {
            format!("{what}: binary places local {name} over another local visible to the callee")
        })?;
    }
    let bb = if ctx.tm.const_diff(bb, sp0).is_some() {
        bb
    } else {
        ctx.tm.add_const(sp0, d as u64)
    };
    aligned(ctx, bb, obj.align, name, what)?;
    job.note_place(name, d, what)?;
    esc.map.insert(base, (bb, d, obj.size));
    // From here on the source's object and the binary's stack slot are the same memory.
    can_bind(ctx, base, bb, name, what)?;
    let same = ctx.tm.eq(base, bb);
    ctx.pc.push(same);
    ctx.bound.insert(base);
    ctx.bound.insert(sp0);
    Ok(bb)
}

/// What the source does at an event, for messages: "calling f", "executing `cpsid i`".
fn doing(ev: &Event) -> String {
    match ev.name.strip_prefix("asm:") {
        Some(insn) if ev.asm.is_some() => format!("executing `{insn}`"),
        _ => format!("calling {}", ev.name),
    }
}

/// "call #3 to f", or "`cpsid i` (event #3)" for a system instruction of an `asm` statement.
fn call_desc(ev: &Event, k: usize) -> String {
    match ev.name.strip_prefix("asm:") {
        Some(insn) if ev.asm.is_some() => format!("`{insn}` (event #{})", k + 1),
        _ => format!("call #{} to {}", k + 1, ev.name),
    }
}

/// Where each entry of `ev.args` travels when the call follows the hard-float convention, or
/// None when the base convention applies (a soft-float image, a variadic callee, a library
/// entry point standing for the source's callee: `__aeabi_memset` and the fortified calls take
/// integer arguments only).
fn hard_call_words(ctx: &Ctx, job: &Job, ev: &Event) -> R<Option<Vec<Vec<Word>>>> {
    if !job.image.hard_float || ev.fp.variadic || job.call_map.borrow().is_some() {
        return Ok(None);
    }
    let unsupported = |what: &str| Err(Stop::Unsupported(format!("call to {}: {what}", ev.name)));
    if ev.fp.unmodelled {
        return unsupported(ev.fp.unmodelled_why.unwrap_or(crate::hardfp::UNMODELLED));
    }
    // A structure larger than four bytes comes back through memory under the base convention
    // (the source passes its address), in floating-point registers under this one.
    if ev.fp.ret.is_some() && ev.ret.is_none() && !ev.noreturn {
        return unsupported("homogeneous floating-point aggregate returned under the hard-float calling convention");
    }
    if ev.fp.groups.iter().map(|g| g.0).sum::<usize>() != ev.args.len() {
        return unsupported("arguments not understood for the hard-float calling convention");
    }
    let words_of = |t: T| ctx.tm.width(t).max(32) as u32 / 32;
    let mut classes = Vec::new();
    let mut k = 0;
    for &(n, class) in &ev.fp.groups {
        let entries = &ev.args[k..k + n];
        classes.push(match class {
            Some(class) => crate::hardfp::vfp_class(class),
            None => crate::hardfp::Class::Core {
                words: entries.iter().map(|a| words_of(a.0)).sum::<u32>().max(1),
                align8: entries.first().is_some_and(|a| ctx.tm.width(a.0) == 64),
            },
        });
        k += n;
    }
    // Split each argument's words among its entries.
    let mut out = Vec::with_capacity(ev.args.len());
    let mut k = 0;
    for (&(n, _), words) in ev.fp.groups.iter().zip(crate::hardfp::arg_words(&classes, 0)) {
        let mut pos = 0;
        for a in &ev.args[k..k + n] {
            let c = (words_of(a.0) as usize).min(words.len() - pos);
            out.push(words[pos..pos + c].to_vec());
            pos += c;
        }
        k += n;
    }
    Ok(Some(out))
}

/// Is entry `i` of `ev.args` a whole floating-point value (a `float` or `double` argument, or
/// an element of a homogeneous floating-point aggregate passed as such)?
fn float_arg(ctx: &Ctx, ev: &Event, i: usize) -> bool {
    let mut k = 0;
    for &(n, class) in &ev.fp.groups {
        if i < k + n {
            // (A vector in a D or Q register has the count 0: its bits are compared.)
            return class.is_some_and(|(elem, count)| count != 0 && ctx.tm.width(ev.args[i].0) == elem);
        }
        k += n;
    }
    false
}

/// The value of an argument passed in the given words.
fn read_words(ctx: &mut Ctx, image: &Image, m: &mut Machine, words: &[Word]) -> T {
    let sp = m.regs[13];
    let mut v: Option<T> = None;
    for w in words {
        let x = match *w {
            Word::Reg(n) => m.regs[n as usize],
            Word::S(n) => m.fregs[n as usize],
            Word::Stack(off) => {
                let a = ctx.tm.add_const(sp, off as u64);
                m.read32(ctx, image, a)
            }
        };
        v = Some(match v {
            None => x,
            Some(lo) => ctx.tm.concat(x, lo),
        });
    }
    v.expect("an argument has at least one word")
}

/// Where the binary passes each argument of the source's call.
fn call_locs(ctx: &Ctx, ev: &Event, map: Option<&CallMap>) -> Vec<Option<ArgLoc>> {
    let widths: Vec<u8> = ev.args.iter().map(|a| ctx.tm.width(a.0).max(32)).collect();
    match map {
        Some(map) if map.pos.len() == widths.len() => {
            let n = (map.pos.iter()).filter(|&&p| p < DROPPED).max().map_or(0, |m| m + 1);
            let mut theirs = vec![32u8; n];
            for (&p, &w) in map.pos.iter().zip(&widths) {
                if p < DROPPED {
                    theirs[p] = w;
                }
            }
            let locs = arg_locs(&theirs);
            map.pos.iter().map(|&p| (p < DROPPED).then(|| locs[p])).collect()
        }
        _ => arg_locs(&widths).into_iter().map(Some).collect(),
    }
}

/// Whether parameter `i` of function `f` is one its body never uses, in a function only
/// its translation unit can call (`c::callers::Callers::unused_params`).
///
/// Such an argument is not compared where a call to the function is compared as a call,
/// and the function is verified for any value of it.  Sound: the source function does the
/// same whatever the argument is (it never reads it), and the proof of the binary's code
/// of the function covers every value of the register or stack word that carries it,
/// since nothing is assumed of the parameter (not even what the callers pass); so whatever
/// the binary's caller leaves there, the call does what the source's call does.  (clang
/// drops such an argument: `compile_scope_func_lambda_param`'s last parameter, read only
/// by an `assert`, is never passed.)  A callee whose own result is "as called from its
/// callers" is followed in them, not compared as a call, so nothing rests on this there.
fn unused_param(env: &CEnv, f: u32, i: usize) -> bool {
    (env.callers.unused_params.get(f as usize)).is_some_and(|u| u.get(i).copied().unwrap_or(false))
}

/// The function of the program the call event `ev` calls, when it is one with internal
/// linkage that only its translation unit can call and the binary has it under its own
/// name, as a local symbol: the one function of that name with a body.
fn called_private(job: &Job, ev: &Event) -> Option<u32> {
    if ev.asm.is_some() {
        return None;
    }
    let p = job.prog;
    // (The program does not change while the function is verified: the walk over every
    // function of the program is made once per name.)
    let known = job.body_by_name.borrow().get(&ev.name).copied();
    let f = match known {
        Some(f) => f,
        None => {
            let mut defs = (p.funcs.iter().enumerate()).filter(|(_, g)| g.body.is_some() && *g.name == *ev.name);
            let f = match (defs.next(), defs.next()) {
                (Some((f, _)), None) => Some(f),
                _ => None,
            };
            job.body_by_name.borrow_mut().insert(ev.name.clone(), f);
            f
        }
    }?;
    let local = job.env.func_addr[f]
        .and_then(|a| job.image.func_at(a))
        .is_some_and(|s| !s.global);
    (local && job.env.callers.private.get(f).copied().unwrap_or(false) && !job.env.clones.contains_key(&(f as u32)))
        .then_some(f as u32)
}

/// Prefer following the call that could have changed a local if the source reloads it for
/// a later call and the binary uses the value from before that call. GCC can keep the
/// value across a helper that updates other fields. This only chooses a retry. Following
/// the helper still requires both sides to agree on its effects and on the later call.
fn argument_culprit(ctx: &Ctx, job: &Job, earlier: &[Event], expect: T, got: T) -> Option<u32> {
    earlier.iter().rev().find_map(|call| {
        let &fid = job.opaque_names.get(&call.name)?;
        if !job.prog.funcs[fid as usize].is_static {
            return None;
        }
        let changed = call.escaped.iter().any(|obj| {
            obj.post.iter().any(|&(off, size, after)| {
                ctx.mentions(expect, after)
                    && !ctx.mentions(got, after)
                    && obj
                        .pre
                        .iter()
                        .any(|&(o, s, before)| o == off && s == size && before.is_some_and(|v| ctx.mentions(got, v)))
            })
        });
        changed.then_some(fid)
    })
}

fn match_call(ctx: &mut Ctx, job: &Job, cx: &CExec, esc: &mut Escapes, m: &mut Machine, ev: &Event, k: usize) -> R<()> {
    let sp = m.regs[13];
    esc.sp = Some(sp);
    let hard = hard_call_words(ctx, job, ev)?;
    let locs = call_locs(ctx, ev, job.call_map.borrow().as_ref());
    let dropped: Vec<bool> = match job.call_map.borrow().as_ref() {
        Some(map) if map.pos.len() == ev.args.len() => map.pos.iter().map(|&p| p == DROPPED).collect(),
        _ => vec![false; ev.args.len()],
    };
    let callee = called_private(job, ev);
    for (i, (&(val, signed), loc)) in ev.args.iter().zip(locs).enumerate() {
        if dropped[i] {
            // (Checked where the entry point was chosen: see `CallMap::beyond_literal`.)
            continue;
        }
        if callee.is_some_and(|f| unused_param(job.env, f, i)) {
            continue;
        }
        let Some(loc) = loc else {
            // The entry point the binary calls stands for a zero here: a fill byte.
            let byte = ctx.tm.trunc(val, 8);
            let zero = ctx.tm.konst(8, 0);
            prove_eq(
                ctx,
                byte,
                zero,
                &format!("argument {} of call #{} to {}", i + 1, k + 1, ev.name),
            )?;
            continue;
        };
        let (expect, got) = match (&hard, loc) {
            (Some(words), _) => {
                let got = read_words(ctx, job.image, m, &words[i]);
                (ctx.tm.resize(val, ctx.tm.width(got), signed), got)
            }
            (None, ArgLoc::Reg(n)) => (ctx.tm.resize(val, 32, signed), m.regs[n as usize]),
            (None, ArgLoc::RegPair(n)) => (val, ctx.tm.concat(m.regs[n as usize + 1], m.regs[n as usize])),
            (None, ArgLoc::Stack(off)) => {
                let a = ctx.tm.add_const(sp, off as u64);
                (ctx.tm.resize(val, 32, signed), m.read32(ctx, job.image, a))
            }
            (None, ArgLoc::Stack64(off)) => {
                let a = ctx.tm.add_const(sp, off as u64);
                let lo = m.read32(ctx, job.image, a);
                let a = ctx.tm.add_const(sp, off as u64 + 4);
                let hi = m.read32(ctx, job.image, a);
                (val, ctx.tm.concat(hi, lo))
            }
        };
        let what = format!("argument {} of call #{} to {}", i + 1, k + 1, ev.name);
        let (expect, got) = match ev.arg_masks.iter().find(|m| m.0 == i) {
            Some(&(_, mask)) => {
                let km = ctx.tm.konst(ctx.tm.width(expect), mask);
                (ctx.tm.and(expect, km), ctx.tm.and(got, km))
            }
            None => (expect, got),
        };
        let checked = if float_arg(ctx, ev, i) && ctx.tm.width(expect) == ctx.tm.width(val) {
            // A floating-point argument: which NaN is passed is left open.
            prove_eq_as(ctx, expect, got, &what, true)
        } else {
            match_value(ctx, job, cx, esc, ev, (expect, got), &what)
        };
        if matches!(checked, Err(Stop::Mismatch(..)))
            && job.calls == CallMode::Retry
            && let Some(fid) = argument_culprit(ctx, job, &cx.events[..k], expect, got)
        {
            job.stray.set(Some(fid));
        }
        checked?;
    }
    // The list of arguments of a `vprintf` whose format has no conversions, where the
    // binary calls `puts` or `putchar` with the characters (see `output_call`): the local
    // the list points into is not handed to the binary's callee.
    esc.unseen = match job.call_map.borrow().as_ref() {
        Some(map) if map.output && ev.name == "vprintf" && ev.args.len() == 2 && dropped[1] => Some(ev.args[1].0)
            .filter(|&ap| ctx.tm.width(ap) == 32)
            .and_then(|ap| ctx.private_split(ap))
            .map(|(base, _)| base),
        _ => None,
    };
    let matched = match_memory(ctx, job, cx, esc, m, ev, k);
    esc.unseen = None;
    matched
}

/// The bytes of a local that the call `ev` writes without reading them: (the local's
/// base, lo, hi), for a call of the C library's `memcpy`, `memset` or `strncpy` into bytes
/// [lo, hi) of a local, a constant offset and length (one the source found to write
/// nothing else, `Event::keeps_world`).  Such a call writes every byte of [dst, dst + n), and
/// exactly those (C11 7.24.2.1, 7.24.6.1, 7.24.2.4: `strncpy` appends null characters until
/// `n` are written), and reads none of them: `memset` reads no memory, and a `memcpy` or
/// `strncpy` whose source overlaps its destination has undefined behaviour (7.24.2.1p2,
/// 7.24.2.4p2), so on a path the source defines the bytes it copies lie elsewhere.  What
/// those bytes held before the call is then seen by no one: the callee overwrites them before
/// it returns, and both sides continue with the same contents (see `after_escaped`).  So
/// they need not be the same at the call: GCC drops a store to them (`b[4] = 0` before
/// `strncpy(b + 4, s, 8)`).  (Not `memmove`, which may read them.)
fn overwritten(ctx: &mut Ctx, job: &Job, ev: &Event) -> Option<(T, u32, u32)> {
    let copy = job.env.hosted
        && ev.keeps_world
        && ev.asm.is_none()
        && !ev.noreturn
        && !ev.returns_twice
        && ev.args.len() == 3
        && matches!(ev.name.as_str(), "memcpy" | "memset" | "strncpy");
    if !copy {
        return None;
    }
    let (base, off) = ctx.private_split(ev.args[0].0)?;
    let lo = u32::try_from(ctx.tm.as_const(off)?).ok()?;
    let n = u32::try_from(ctx.tm.as_const(ev.args[2].0)?).ok()?;
    Some((base, lo, lo.checked_add(n)?))
}

/// Memory as the callee of event `k` sees it must be the same on both sides.
fn match_memory(
    ctx: &mut Ctx,
    job: &Job,
    cx: &CExec,
    esc: &mut Escapes,
    m: &mut Machine,
    ev: &Event,
    k: usize,
) -> R<()> {
    let sp = m.regs[13];
    esc.sp = Some(sp);
    // World memory first: a pointer to a local stored there tells where the binary keeps the local.
    compare_world(
        ctx,
        job,
        &ev.writes,
        ev.epoch,
        &ev.exposed,
        m,
        &format!("memory at {}", call_desc(ev, k)),
        &mut |ctx, c, b, what| match_value(ctx, job, cx, esc, ev, (c, b), what),
    )?;
    // Locals the callee can reach must hold the same contents on both sides.
    let unplaced = |name: &str| {
        Stop::Unsupported(format!(
            "{}: local {name} is reachable by the callee but its place in the binary's frame is unknown",
            call_desc(ev, k)
        ))
    };
    let mut unseen = None;
    for obj in &ev.escaped {
        if obj.dynamic.is_some() {
            match_dynamic(ctx, job, cx, esc, m, ev, (obj, k))?;
            continue;
        }
        let name = obj.name.trim_start_matches('&');
        let Some(&(bb, d, _)) = esc.map.get(&obj.base) else {
            // A local the source's `vprintf` is given as its list of arguments, where the
            // binary calls `puts` (`Escapes::unseen`).  The format has no conversions, so the
            // library's `vprintf` takes no argument from the list (C11 7.21.6.1: the
            // arguments are fetched by the conversions; `OUTPUT_AS_LIBRARY` is what the
            // result says it rests on) and neither reads nor writes the local, and the
            // binary's callee, which is given no pointer to it, cannot.  That holds only if
            // no other way leads to the local: it has no place in the binary's frame yet,
            // so no earlier call was given it and no pointer to it is in the world's memory
            // (either would have placed it), and nothing compared at this call may place
            // it either, which is looked at once more after the other locals.  The source
            // then goes on with contents of the local that nothing binds: what it reads
            // there later the binary must compute for every value.
            if esc.unseen == Some(obj.base) && unseen.is_none() {
                unseen = Some(obj);
                continue;
            }
            return Err(unplaced(name));
        };
        // The object must still be inside the live part of the frame.
        if let Some(s) = ctx.tm.const_diff(sp, job.regs[13])
            && d < s as u32 as i32 as i64
        {
            return Err(Stop::Mismatch(
                format!("{}: local {name} lies below the stack pointer", call_desc(ev, k)),
                None,
            ));
        }
        let over = overwritten(ctx, job, ev).filter(|o| o.0 == obj.base);
        for &(off, size, v) in &obj.pre {
            let Some(v) = v else { continue };
            if over.is_some_and(|(_, lo, hi)| lo <= off && off + size as u32 <= hi) {
                // (Bytes the callee writes and never reads: see `overwritten`.)
                continue;
            }
            let a = ctx.tm.add_const(bb, off as u64);
            let mut init = image_init(job.image, m.mem.epoch, None);
            let bv = ctx.mem_read(&m.mem, a, size, &mut init);
            let v = indet_as_binary(ctx, job, esc, m, v);
            let what = format!("local {name} (offset {off}) at {}", call_desc(ev, k));
            let checked = match_value(ctx, job, cx, esc, ev, (v, bv), &what);
            if let Err(Stop::Mismatch(why, _)) = &checked
                && job.calls == CallMode::Retry
                && let Some(fid) = argument_culprit(ctx, job, &cx.events[..k], v, bv)
            {
                // The earlier helper may have left the field alone. In a
                // loop this may first show up in a step. Retry from the
                // entry with that helper's actual effects on both sides.
                job.stray.set(Some(fid));
                if job.watch.get() {
                    job.found.set(Some((fid, why.clone())));
                    ctx.abandon = true;
                }
            }
            checked?;
        }
    }
    // (A pointer to the local was found in what the callee can reach after all.)
    if let Some(obj) = unseen.filter(|obj| esc.map.contains_key(&obj.base)) {
        return Err(unplaced(obj.name.trim_start_matches('&')));
    }
    Ok(())
}

/// The source's contents `v` of a local handed to a callee, with each symbol that stands for
/// contents a merged region left indeterminate on one of its ways (`Ctx::indet_join`)
/// replaced by what the binary holds at that symbol's place now.  On that way the source's
/// contents are indeterminate, which the comparison made path by path does not compare
/// (`CExec::escapes`), and what the binary holds there is one of the values they may have;
/// on the other way the symbol is not chosen and the comparison is the one made path by
/// path.  A symbol whose place the binary's frame does not show is left as it is: the
/// binary must then agree whatever its value, which is more than is needed.
fn indet_as_binary(ctx: &mut Ctx, job: &Job, esc: &Escapes, m: &Machine, v: T) -> T {
    let xs = ctx.indet_in(v);
    if xs.is_empty() {
        return v;
    }
    let mut map: HashMap<T, T> = HashMap::new();
    for (x, addr, size) in xs {
        let Some((base, off)) = ctx.private_split(addr) else {
            continue;
        };
        let (Some(off), Some(&(bb, _, _))) = (ctx.tm.as_const(off), esc.map.get(&base)) else {
            continue;
        };
        let a = ctx.tm.add_const(bb, off);
        let mut init = image_init(job.image, m.mem.epoch, None);
        let bx = ctx.mem_read(&m.mem, a, size, &mut init);
        map.insert(x, bx);
    }
    let mut memo = HashMap::new();
    ctx.tm.subst(v, &map, &mut memo)
}

/// Effects of an external call that returned, on the binary's private memory: the callee may have
/// written to every local it can reach (both sides continue with the same fresh contents) and to
/// its own stack arguments.
fn after_call(ctx: &mut Ctx, job: &Job, esc: &Escapes, m: &mut Machine, ev: &Event, k: usize) -> R<()> {
    after_escaped(ctx, esc, m, ev);
    let sp = m.regs[13];
    let mut stack_words = Vec::new();
    match hard_call_words(ctx, job, ev)? {
        Some(words) => {
            stack_words.extend(words.iter().flatten().filter_map(|w| match *w {
                Word::Stack(off) => Some(off),
                _ => None,
            }));
        }
        None => {
            let locs = call_locs(ctx, ev, job.call_map.borrow().as_ref());
            // (A function of the program that never uses its last parameters leaves the
            // stack words that would carry them alone: see `verify_function`.)
            let callee = called_private(job, ev);
            let keep = |i: usize| callee.is_some_and(|f| unused_param(job.env, f, i));
            let kept = (0..locs.len()).rev().take_while(|&i| keep(i)).count();
            for loc in locs[..locs.len() - kept].iter().flatten() {
                match *loc {
                    ArgLoc::Stack(off) => stack_words.push(off),
                    ArgLoc::Stack64(off) => stack_words.extend([off, off + 4]),
                    _ => {}
                }
            }
        }
    }
    for off in stack_words {
        let v = ctx.event_sym(&format!("clob{k}.stk{off}"), 32);
        let a = ctx.tm.add_const(sp, off as u64);
        ctx.mem_write(&mut m.mem, a, 4, v);
    }
    Ok(())
}

/// The callee of an event may have written to every local it can reach: both sides continue
/// with the same fresh contents.
fn after_escaped(ctx: &mut Ctx, esc: &Escapes, m: &mut Machine, ev: &Event) {
    for obj in &ev.escaped {
        if let Some(dy) = &obj.dynamic {
            if let (Some(id), Some(&(bb, size))) = (dy.havoc, esc.dynamic.get(&obj.base)) {
                ctx.mem_havoc(&mut m.mem, bb, size, id, obj.base);
            }
            continue;
        }
        let Some(&(bb, _, _)) = esc.map.get(&obj.base) else {
            continue;
        };
        for p @ &(off, size, v) in &obj.post {
            if obj.kept(p) {
                // (Not written by the call: the binary's own contents, equal to the source's.)
                continue;
            }
            let a = ctx.tm.add_const(bb, off as u64);
            ctx.mem_write(&mut m.mem, a, size, v);
        }
    }
}

/// Native Rust can copy part of a by-value argument directly into the
/// return buffer. The caller supplies distinct private objects, but their
/// symbolic base addresses alone do not express non-overlap. Use that ABI
/// guarantee only for fixed subranges wholly inside two different slots.
fn separate_caller_slots(ctx: &Ctx, job: &Job, dst: T, src: T, n: u64) -> bool {
    if job.copy_slots.is_empty() {
        return false;
    }
    let containing = |addr| {
        let (terms, off) = ctx.tm.linear(addr);
        let &[(base, 1)] = terms.as_slice() else { return None };
        let len = if Some(base) == job.ret_slot {
            job.prog.size_of(job.prog.funcs[job.fid as usize].ty.ret)?
        } else {
            job.copy_slots.iter().find(|(i, _)| job.struct_args[*i].0 == base)?.1
        };
        (off.checked_add(n)? <= u64::from(len)).then_some(base)
    };
    matches!((containing(dst), containing(src)), (Some(a), Some(b)) if a != b)
}

/// The binary calls a memory helper the source does not call at this point (the compiler
/// turned a loop or an aggregate copy into a library call).  With a known length it is a
/// plain memory effect; apply it to the machine state.  Returns false if it cannot be modelled.
fn model_mem_call(ctx: &mut Ctx, job: &Job, m: &mut Machine, name: &str, count: &mut usize) -> R<bool> {
    use crate::c::exec::{MAX_MEM_FIXED, MAX_MEM_INLINE, mem_fill};
    let (r0, r1, r2) = (m.regs[0], m.regs[1], m.regs[2]);
    let zero = ctx.tm.konst(32, 0);
    // (destination, source or fill value, length, is a fill)
    let (dst, arg, len, fill) = match name {
        "memset" => (r0, r1, r2, true),
        "__aeabi_memset" | "__aeabi_memset4" | "__aeabi_memset8" => (r0, r2, r1, true),
        "__aeabi_memclr" | "__aeabi_memclr4" | "__aeabi_memclr8" => (r0, zero, r1, true),
        "memcpy" | "memmove" | "__aeabi_memcpy" | "__aeabi_memcpy4" | "__aeabi_memcpy8" | "__aeabi_memmove"
        | "__aeabi_memmove4" | "__aeabi_memmove8" => (r0, r1, r2, false),
        // A string constant copied: its bytes and the terminator (see `c::exec::literal_copy`).
        "strcpy" if job.env.hosted && !defined(job, name) => {
            let Some(n) = rom_string(ctx, job, r1) else {
                return Ok(false);
            };
            (r0, r1, ctx.tm.konst(32, n.len() as u64 + 1), false)
        }
        _ => return Ok(false),
    };
    // (A length that is a choice made by a merged region is one length on each side of it.)
    let len = ctx.settle(len)?;
    // (A block at a fixed address may be longer: start-up code clears and copies whole
    // sections, where the source has loops with constant bounds.)
    // (Asked only for a long one.)
    let Some(n) = ctx.unique_value(len).filter(|&n| n <= MAX_MEM_FIXED) else {
        return Ok(false);
    };
    // (Also a long one into the function's own frame: GCC clears a large local initialised
    // with `= {0}`, or copies its initialiser from a constant template, with a call, where
    // the source stores every byte of the initialiser itself, as many stores as here.  The
    // length decides only what the model costs: the effect is what the routine does either
    // way.)
    if n > MAX_MEM_INLINE
        && !(ctx.unique_value(dst).is_some() && (fill || ctx.unique_value(arg).is_some()))
        && ctx.region(dst).is_none()
    {
        return Ok(false);
    }
    // A copy that is not `memmove`'s is modelled only where its blocks are the same or
    // apart on every input of the path: the routine's result where they overlap otherwise
    // is the library's to choose (C11 7.24.2.1p2, 7.24.2.3p2), and the model below, which
    // reads the whole source before it writes, is `memmove`'s.  (The same block: GCC's
    // structure assignment, `*p = *q` with `p` possibly `q`, which every implementation
    // copies to itself.)  Otherwise the call is matched as the call it is.
    // (Nor where one block is in a private object, the function's frame, and the other is
    // not and cannot point into it: memory of the world and private memory are apart in the
    // whole model, see `sym::Mem`, which reads and writes them as such.)
    let parted = |ctx: &Ctx, a: T, b: T| {
        let r = ctx.region(a);
        r.is_some()
            && ctx.region(b).is_none()
            && !(m.mem.exposed.iter()).any(|e| ctx.region(e.base) == r && ctx.may_point_into(b, e))
    };
    if !fill
        && !name.contains("memmove")
        && n > 0
        && dst != arg
        && !parted(ctx, dst, arg)
        && !parted(ctx, arg, dst)
        && !separate_caller_slots(ctx, job, dst, arg, n)
    {
        let nk = ctx.tm.konst(32, n);
        let up = ctx.tm.sub(arg, dst);
        let down = ctx.tm.sub(dst, arg);
        let above = ctx.tm.ule(nk, up);
        let below = ctx.tm.ule(nk, down);
        let apart = ctx.tm.and(above, below);
        let same = ctx.tm.eq(dst, arg);
        let mut ok = ctx.tm.or(same, apart);
        // (Or one block is in a private object and the other is an address of the world that
        // may point into objects of that region that external code was given (#123: the
        // pointer an unfollowed callee wrote into a local it was given, read after the
        // call).  Where the world block lies wholly outside each of those objects, every
        // byte of it is world memory, which the model keeps apart from private memory as
        // `parted` does: a world address reaches an object of the frame only from inside one
        // that was exposed (`Ctx::mem_read`, `Ctx::mem_write`).  Then no byte the model below
        // reads is one it writes, which is all the order of reads and writes, `memmove`'s or
        // `memcpy`'s, could change.  Only where the world block may touch such an object must
        // the two blocks be apart as numbers, which the disjunction asks then.  (The
        // source's copy lies wholly inside such an object or apart from it, as a condition
        // for its defined behaviour: `CExec::range_in_object`.))
        for (p, w) in [(dst, arg), (arg, dst)] {
            let Some(r) = ctx.region(p).filter(|_| ctx.region(w).is_none()) else {
                continue;
            };
            let reach: Vec<(T, Option<T>, u32)> = (m.mem.exposed.iter())
                .filter(|e| ctx.region(e.base) == Some(r) && ctx.may_point_into(w, e))
                .map(|e| (e.base, e.dyn_size, e.size))
                .collect();
            let mut outside = ctx.tm.tru();
            for (base, dyn_size, fixed) in reach {
                // [w, w + n) and [base, base + size) apart on the circle of addresses.
                let size = match dyn_size {
                    Some(s) => s,
                    None => ctx.tm.konst(32, fixed as u64),
                };
                let off = ctx.tm.sub(w, base);
                let back = ctx.tm.sub(base, w);
                let after = ctx.tm.ule(size, off);
                let before = ctx.tm.ule(nk, back);
                let clear = ctx.tm.and(after, before);
                outside = ctx.tm.and(outside, clear);
            }
            ok = ctx.tm.or(ok, outside);
        }
        if !ctx.tm.is_true(ok) && ctx.check(ok).is_err() {
            return Ok(false);
        }
    }
    let n = n as u32;
    if let Some(ct) = &job.ct {
        // (Bytes that depend on the secrets copied out of the function's frame: see `ct::Checker::stored`.)
        let mut ct = ct.borrow_mut();
        // (And into memory declared public: see `ct::Checker::store_declared_public`.)
        let declared = ct.declares_public();
        for off in (0..n).filter(|_| declared) {
            let a = ctx.tm.add_const(dst, off as u64);
            let v = if fill {
                arg
            } else {
                let b = ctx.tm.add_const(arg, off as u64);
                let mut init = image_init(job.image, m.mem.epoch, None);
                ctx.mem_read(&m.mem, b, 1, &mut init)
            };
            ct.store_declared_public(ctx, a, 1, v, m.at);
        }
        // (Every byte of the block is written: see `ct::Checker::wrote`.)
        ct.wrote(ctx, dst, n);
        if fill {
            ct.stored_bytes(ctx, dst, arg, n);
        } else if ctx.region(dst).is_none() && !ct.dirty {
            for off in 0..n {
                let a = ctx.tm.add_const(arg, off as u64);
                let mut init = image_init(job.image, m.mem.epoch, None);
                let v = ctx.mem_read(&m.mem, a, 1, &mut init);
                let d = ctx.tm.add_const(dst, off as u64);
                ct.stored(ctx, d, v);
            }
        }
    }
    if fill {
        let byte = ctx.tm.trunc(arg, 8);
        mem_fill(ctx, &mut m.mem, dst, byte, n);
    } else {
        let mut chunks = Vec::new();
        let mut off = 0;
        // (From a fixed address to one: in words of eight bytes, see `c::exec::mem_fill`.)
        let fixed = ctx.tm.as_const(dst).is_some() && ctx.tm.as_const(arg).is_some();
        while off < n {
            let sz = if fixed && n - off >= 8 {
                8u8
            } else if n - off >= 4 {
                4
            } else {
                1
            };
            let a = if fixed {
                crate::c::exec::const_at(ctx, arg, off)
            } else {
                ctx.tm.add_const(arg, off as u64)
            };
            let mut init = image_init(job.image, m.mem.epoch, None);
            chunks.push((off, sz, ctx.mem_read(&m.mem, a, sz, &mut init)));
            off += sz as u32;
        }
        if ctx.tm.as_const(dst).is_some() {
            // (To a fixed address: the stores made at once, see `Ctx::mem_write_consts`.)
            let writes: Vec<(T, u8, T)> = (chunks.into_iter())
                .map(|(off, sz, v)| (crate::c::exec::const_at(ctx, dst, off), sz, v))
                .collect();
            ctx.mem_write_consts(&mut m.mem, &writes);
        } else {
            for (off, sz, v) in chunks {
                let a = ctx.tm.add_const(dst, off as u64);
                ctx.mem_write(&mut m.mem, a, sz, v);
            }
        }
    }
    *count += 1;
    // mem* return the destination; the __aeabi_ variants return nothing.
    let ret = if name.starts_with("__aeabi") { None } else { Some(dst) };
    m.finish_call(ctx, 1000 + *count, ret, None);
    Ok(true)
}

/// The source calls `memmove` where the binary calls `memcpy` (GCC's, where it knows the two
/// blocks to be apart, as two distinct objects are), and the blocks the binary's call is
/// given are apart, or empty, on every input of the path: the call then does what
/// `memmove` does (C11 7.24.2.1-2 differ only where the blocks overlap), and is matched
/// with the source's as that call.  Its arguments are compared with the source's as any
/// call's are (#97: a copy longer than `MAX_MEM_FIXED` is such a call).
fn copy_apart(ctx: &mut Ctx, source: &str, binary: &str, m: &Machine) -> bool {
    if source != "memmove" || binary != "memcpy" {
        return false;
    }
    let (d, s, n) = (m.regs[0], m.regs[1], m.regs[2]);
    let zero = ctx.tm.konst(32, 0);
    let empty = ctx.tm.eq(n, zero);
    let up = ctx.tm.sub(s, d);
    let down = ctx.tm.sub(d, s);
    let above = ctx.tm.ule(n, up);
    let below = ctx.tm.ule(n, down);
    let apart = ctx.tm.and(above, below);
    let ok = ctx.tm.or(empty, apart);
    ctx.check(ok).is_ok()
}

/// The program defines a function of this name: its calls are what its body says.
fn defined(job: &Job, name: &str) -> bool {
    job.prog.funcs.iter().any(|f| &*f.name == name && f.body.is_some())
}

/// The string at the constant address `t` in read-only memory of the image, without its
/// terminator.
fn rom_string<'i>(ctx: &mut Ctx, job: &Job<'i>, t: T) -> Option<&'i [u8]> {
    let a = ctx.unique_value(t)? as u32;
    let s = job.image.segment_at(a).filter(|s| !s.writable)?;
    crate::c::exec::c_str(s.data.get((a - s.addr) as usize..)?)
}

/// The binary calls `sprintf` or `snprintf` to format a string constant alone, which the
/// source made the memory effect it is (see `c::exec::literal_copy`, where what it writes and
/// returns is set out): the same effect here.  The format and the string are read from
/// read-only memory of the image, the bound must be a constant.
fn model_printf_call(ctx: &mut Ctx, job: &Job, m: &mut Machine, name: &str, count: &mut usize) -> bool {
    if !job.env.hosted || defined(job, name) {
        return false;
    }
    let (dst, bound, fmt) = match name {
        "sprintf" => (m.regs[0], None, 1),
        "snprintf" => match ctx.unique_value(m.regs[1]) {
            Some(n) => (m.regs[0], Some(n), 2),
            None => return false,
        },
        _ => return false,
    };
    let Some(f) = rom_string(ctx, job, m.regs[fmt]) else {
        return false;
    };
    let text = match f {
        b"%s" => match rom_string(ctx, job, m.regs[fmt + 1]) {
            Some(s) => s,
            None => return false,
        },
        f if !f.contains(&b'%') => f,
        _ => return false,
    };
    let len = text.len() as u64;
    let copied = match bound {
        None => len,
        Some(0) => 0,
        Some(n) => len.min(n - 1),
    };
    let written = if bound == Some(0) { 0 } else { copied + 1 };
    if written > crate::c::exec::MAX_MEM_INLINE {
        return false;
    }
    for i in 0..written {
        let byte = text.get(i as usize).copied().filter(|_| i < copied).unwrap_or(0);
        let a = ctx.tm.add_const(dst, i);
        let v = ctx.tm.konst(8, byte as u64);
        ctx.mem_write(&mut m.mem, a, 1, v);
    }
    *count += 1;
    let r = ctx.tm.konst(32, len);
    m.finish_call(ctx, 1000 + *count, Some(r), None);
    true
}

/// ARM Compiler 5's (armcc) Thumb-1 switch dispatchers (`__ARM_common_switch8` and its
/// siblings): the caller puts the value in r3 and the table of cases follows its `bl`.  These
/// are not modelled: a call of one is followed like a jump into code of the caller, and its
/// instructions are executed on the caller's path (the push of its scratch registers, the
/// reads of the table at the return address, the bound check, the computed `bx` whose targets
/// the table gives, the pop).  The name only chooses to follow the call; what the call does
/// is what the code in the image does, so a helper that reads the wrong entry, picks the
/// wrong default or clobbers a register is a difference in the caller like any other, and
/// nothing is assumed of the helper or of the layout of its table.  (The helper has no source
/// counterpart and makes no call the source could see: following it cannot hide an event.)
fn is_followed_switch_helper(name: &str) -> bool {
    name.starts_with("__ARM_common_switch") || name.starts_with("__gnu_thumb1_case_")
}

/// Is the code at `addr` (a call's target) a switch dispatcher to follow as code (see
/// `is_followed_switch_helper`)?  Decided at the address the call reaches, by the names the
/// image and the program give to that very code: any function symbol at the address, and the
/// program's function placed there (a dispatcher the program defines itself, in C, as a naked
/// function or in assembly, is verified on its own against its source like any function, and
/// is followed in its callers like libgcc's).  Never by a lookup of the name elsewhere in the
/// image: what runs is the code at the address.  (The name only chooses to follow the call,
/// which is sound whatever the code does: its instructions are what the caller's path
/// executes.)
fn switch_helper_at(job: &Job, addr: u32) -> bool {
    if job.image.segment_at(addr).is_none() {
        return false;
    }
    (job.image.symbols.iter())
        .any(|s| s.kind == crate::image::SymKind::Func && s.addr == addr && is_followed_switch_helper(&s.name))
        || (job.env.addr_to_func.get(&addr).or_else(|| job.env.copies.get(&addr)))
            .is_some_and(|&f| is_followed_switch_helper(&job.prog.funcs[f as usize].name))
}

/// Code that may be a GNU C nested function of the source kept out of line by GCC (`put.0`,
/// `put.0.isra.0`, `_putc.1.constprop.0`, ...: the name of a nested function of some function
/// of the source, then `.N`), which the enclosing function calls with its frame in the static
/// chain register (r12).  The source runs a nested function's body in place at each call (see
/// `c::parse`, `nested_call`), so such a call has no counterpart among the source's calls: it
/// is followed like a jump into code of the caller, and the callee's instructions are executed
/// on the caller's path with the machine's state as the caller left it, r12 included, so that
/// its reads and writes through the static chain land in the caller's frame as the caller's
/// stores put them there.
///
/// Why this is sound: the name only chooses to follow the call, nothing else.  What the call
/// does is what the bytes at the address do, executed instruction by instruction like the
/// caller's own (a callee that writes the wrong frame slot, ignores a bound, or does something
/// else altogether is a difference in the caller like any other); whatever GCC did to the
/// parameters (`.isra`, `.constprop`) is in those bytes too.  A call the followed code makes
/// is compared as the caller's own call, so following cannot hide an event.  And a name that
/// proposes code that is not that nested function (another function's nested function of the
/// same name, or anything else) at worst gives a difference or no proof: following is never
/// a reason for a proof by itself.
fn is_nested_out_of_line(p: &Program, name: &str) -> bool {
    let mut parts = name.split('.');
    let (Some(stem), Some(n)) = (parts.next(), parts.next()) else {
        return false;
    };
    !stem.is_empty()
        && !n.is_empty()
        && n.bytes().all(|c| c.is_ascii_digit())
        && p.funcs.iter().any(|f| f.nested.iter().any(|x| **x == *stem))
}

/// A call of one of libgcc's Thumb-1 switch dispatchers (`__gnu_thumb1_case_uqi` and its
/// siblings) that reaches no code of the input: an object file not linked with libgcc.  Where
/// the call's target has code (libgcc's, or the program's own definition), the call is
/// followed like a jump into the caller and its instructions are executed on the caller's path
/// (`switch_helper_at`, before this is reached): what the dispatch does is what the code does,
/// never what the name promises.  So a call that gets here reaches no code at all: nothing
/// says where it continues, and the function is not verified, but for a result that is never
/// a proof (`CEnv::unlinked_as_library`, see `HYPOTHETICAL`).  Code under the same name
/// elsewhere in the image is not the code this call reaches, and gives it no meaning.
fn unlinked_switch_helper(ctx: &mut Ctx, job: &Job, m: &mut Machine, name: &str, count: &mut usize) -> R<bool> {
    if !name.starts_with("__gnu_thumb1_case_") {
        return Ok(false);
    }
    if !(job.env.unlinked_as_library && job.env.lib_unresolved.contains(name)) {
        return Err(Stop::Unsupported(format!(
            "switch dispatch through {name}, whose code is not in the input (link the image with libgcc)"
        )));
    }
    job.hypothetical.set(true);
    model_switch_helper(ctx, job, m, name, count)
}

/// What libgcc's Thumb-1 switch dispatchers do, by their names: the jump table follows the
/// call instruction and the routine continues at the selected entry, preserving every
/// register but LR.  (Only for a call that reaches no code: see `unlinked_switch_helper`.)
fn model_switch_helper(ctx: &mut Ctx, job: &Job, m: &mut Machine, name: &str, count: &mut usize) -> R<bool> {
    let (esize, signed) = match name {
        "__gnu_thumb1_case_sqi" => (1u32, true),
        "__gnu_thumb1_case_uqi" => (1, false),
        "__gnu_thumb1_case_shi" => (2, true),
        "__gnu_thumb1_case_uhi" => (2, false),
        "__gnu_thumb1_case_si" => (4, true),
        _ => return Ok(false),
    };
    let ret = m.resume_pc();
    let idx = m.regs[0];
    let mut found = None;
    for i in 0..1024u32 {
        let k = ctx.tm.konst(32, i as u64);
        let e = ctx.tm.eq(idx, k);
        if ctx.branch(e)? {
            found = Some(i);
            break;
        }
    }
    let Some(i) = found else {
        return Err(Stop::Unsupported(format!(
            "switch table with more than 1024 entries at {ret:#x}"
        )));
    };
    // Word tables are aligned and hold offsets from the table; the others hold half the offset from the return address.
    let base = if esize == 4 { (ret + 3) & !3 } else { ret };
    let eaddr = base + esize * i;
    let Some(bytes) = job.image.read_const(eaddr, esize) else {
        return Err(Stop::Unsupported(format!(
            "switch table entry outside the image at {eaddr:#x}"
        )));
    };
    let mut v = 0u32;
    for (j, &b) in bytes.iter().enumerate() {
        v |= (b as u32) << (8 * j);
    }
    let target = match (esize, signed) {
        (4, _) => base.wrapping_add(v),
        (1, true) => ret.wrapping_add((v as u8 as i8 as i32 as u32) << 1),
        (2, true) => ret.wrapping_add((v as u16 as i16 as i32 as u32) << 1),
        _ => ret.wrapping_add(v << 1),
    };
    m.data_covered.push((eaddr, esize as u8));
    *count += 1;
    m.resume_at(ctx, 1000 + *count, target);
    Ok(true)
}

/// The binary calls a library string function on read-only constants (`strchr`: on any
/// string whose bytes are known, see `string_call_value`) where the source side evaluated
/// the call itself (the compiler may fold such calls, or not).
fn model_string_call(ctx: &mut Ctx, job: &Job, m: &mut Machine, name: &str, count: &mut usize) -> bool {
    let Some(v) = string_call_value(ctx, job, m, name) else {
        return false;
    };
    *count += 1;
    m.finish_call(ctx, 1000 + *count, Some(v), None);
    true
}

/// Rust byte and string comparisons may call memcmp even for three
/// bytes. Compute the comparison from the binary's arguments and memory.
/// The library contract specifies the sign only. A fresh unspecified
/// magnitude leaves every result of the right sign possible.
fn rust_memcmp(ctx: &mut Ctx, job: &Job, m: &mut Machine, count: &mut usize) -> R<()> {
    let len = ctx.settle(m.regs[2])?;
    let Some(n) = ctx.unique_value(len).filter(|&n| n <= crate::c::exec::MAX_MEM_INLINE) else {
        return Err(Stop::Unsupported("Rust memcmp needs a bounded byte count".into()));
    };
    let mut init = image_init(job.image, m.mem.epoch, None);
    let mut equal = ctx.tm.tru();
    let mut less = ctx.tm.fals();
    for i in 0..n {
        let a = ctx.tm.add_const(m.regs[0], i);
        let b = ctx.tm.add_const(m.regs[1], i);
        let x = ctx.mem_read(&m.mem, a, 1, &mut init);
        let y = ctx.mem_read(&m.mem, b, 1, &mut init);
        let smaller = ctx.tm.ult(x, y);
        let first = ctx.tm.and(equal, smaller);
        less = ctx.tm.or(less, first);
        let same = ctx.tm.eq(x, y);
        equal = ctx.tm.and(equal, same);
    }
    *count += 1;
    let bits = ctx.event_sym(&format!("memcmp{count}"), 32);
    ctx.unspecified.insert(bits);
    let sign = ctx.tm.konst(32, 1 << 31);
    let mask = ctx.tm.konst(32, 0x7fff_ffff);
    let negative = ctx.tm.or(bits, sign);
    let positive = ctx.tm.and(bits, mask);
    let nz = ctx.tm.nonzero(positive);
    let one = ctx.tm.konst(32, 1);
    let positive = ctx.tm.ite(nz, positive, one);
    let unequal = ctx.tm.ite(less, negative, positive);
    let zero = ctx.tm.konst(32, 0);
    let value = ctx.tm.ite(equal, zero, unequal);
    m.finish_call(ctx, 1000 + *count, Some(value), None);
    Ok(())
}

/// The value of the binary's call of a library string function on read-only constants (see
/// `model_string_call`), None where it is not one.
fn string_call_value(ctx: &mut Ctx, job: &Job, m: &Machine, name: &str) -> Option<T> {
    use crate::c::exec::{c_str, compare_result};
    // The read-only bytes from a constant address to the end of its segment.
    let rom = |ctx: &mut Ctx, t: T| -> Option<&[u8]> {
        let a = ctx.unique_value(t)? as u32;
        let s = job.image.segment_at(a).filter(|s| !s.writable)?;
        s.data.get((a - s.addr) as usize..)
    };
    // A string whose every byte up to its terminator the machine's memory holds as a constant
    // on this path (a local buffer the function filled itself, issue #141), where it is not
    // read-only data.  The call's value is then what the routine's specification gives for
    // those bytes: the routine is the library's (the caller checks that its code is proved
    // against `library::SPECS`, or makes the function `no_code`), it writes nothing and its
    // result depends on the bytes it reads alone (C11 7.24.5.2), so the call changes the
    // result register and the clobbered ones and nothing else.  A byte that is not one
    // constant (an unknown input, a choice between values, an uninitialised object) leaves
    // the call alone.  This models the binary by itself, whatever the source did: a binary
    // that searches other bytes gets their value, compared with the source's where it is
    // used.
    let known_str = |ctx: &mut Ctx, t: T| -> Option<Vec<u8>> {
        if let Some(s) = rom(ctx, t).and_then(c_str) {
            return Some(s.to_vec());
        }
        let mut init = image_init(job.image, m.mem.epoch, None);
        let mut s = Vec::new();
        for i in 0..256u64 {
            let a = ctx.tm.add_const(t, i);
            let b = ctx.mem_read(&m.mem, a, 1, &mut init);
            match ctx.tm.as_const(b)? {
                0 => return Some(s),
                c => s.push(c as u8),
            }
        }
        None
    };
    let (r0, r1, r2) = (m.regs[0], m.regs[1], m.regs[2]);
    let v = match name {
        "strlen" => {
            let s = rom(ctx, r0).and_then(c_str)?;
            ctx.tm.konst(32, s.len() as u64)
        }
        "strchr" => {
            let (Some(c), Some(s)) = (ctx.unique_value(r1), known_str(ctx, r0)) else {
                return None;
            };
            match crate::c::exec::strchr_index(&s, c) {
                Some(i) => ctx.tm.add_const(r0, i as u64),
                None => ctx.tm.konst(32, 0),
            }
        }
        "strcmp" => {
            let a = rom(ctx, r0).and_then(c_str)?.to_vec();
            let b = rom(ctx, r1).and_then(c_str)?;
            compare_result(ctx, &a, b)
        }
        "memcmp" => {
            let n = ctx.unique_value(r2)?;
            let a = rom(ctx, r0).and_then(|s| s.get(..n as usize))?.to_vec();
            let b = rom(ctx, r1).and_then(|s| s.get(..n as usize))?;
            compare_result(ctx, &a, b)
        }
        _ => return None,
    };
    Some(v)
}

/// Is the binary's call of `name` one the source made no call for, having computed its value
/// itself: a call of the C library's `strlen`, `strcmp` or `memcmp` on read-only constants
/// whose value is one the source folded on this path (`CExec::folded`, issue #80)?
///
/// A compiler folds such a call where it sees both literals (GCC inlining `isTendermint`
/// into its caller) and makes it where it does not (the literal passed down to a callee left
/// out of line): the binary's call then comes where the source's next event is another call,
/// or a call of the same name on other arguments.  Such a call is taken for the library
/// computation it is (`model_string_call`): these functions write nothing and their result
/// depends on the bytes they read alone (C11 7.24, see `c::exec::PURE_LIBRARY`), so the
/// call changes nothing but the result register, and the value it is given is the one the
/// source computed for the same bytes (`compare_result` names its symbol after them: other
/// literals give another symbol, of its own sign).  Leaving the call out of the comparison
/// therefore proves nothing the binary does not do: where the binary uses the result, it is
/// compared with the source's use of the folded value; a call on other literals has another
/// value and is found to differ where that matters.  A call of the same name the source
/// makes next on the same constants is matched with it as usual.
fn folded_string_call(ctx: &mut Ctx, job: &Job, cx: &CExec, m: &Machine, name: &str, k: usize) -> bool {
    if !cx.folded.iter().any(|f| f.0 == name) {
        return false;
    }
    if let Some(ev) = cx.events.get(k).filter(|ev| ev.name == name)
        && ev.args.len() <= 4
        && (ev.args.iter().enumerate()).all(|(i, a)| {
            ctx.tm
                .as_const(a.0)
                .is_some_and(|c| ctx.unique_value(m.regs[i]) == Some(c))
        })
    {
        return false;
    }
    string_call_value(ctx, job, m, name).is_some_and(|v| cx.folded.iter().any(|f| f.0 == name && f.1 == v))
}

/// Where the binary keeps the locals an event lets the outside world reach (see `run_seg`).
type ExposedFn<'a> = dyn Fn(&Escapes, &Event) -> Vec<Exposed> + 'a;

/// What a routine of the atomic library (libatomic, libgcc's `__sync_*`) does, by name:
/// the operation, the size of the object, and the memory order it is given (None: in the
/// argument registers, after the object and the operands; `__sync_*` routines are full
/// barriers, `__sync_lock_test_and_set` an acquire one).
fn atomic_routine(name: &str) -> Option<(AtomicOp, u8, Option<u64>)> {
    if name == "__atomic_test_and_set" {
        return Some((AtomicOp::TestAndSet, 1, None));
    }
    let (stem, size) = name.rsplit_once('_')?;
    let size: u8 = match size {
        "1" => 1,
        "2" => 2,
        "4" => 4,
        _ => return None,
    };
    let bin = |o: &str| -> Option<BinOp> {
        Some(match o {
            "add" => BinOp::Add,
            "sub" => BinOp::Sub,
            "and" => BinOp::And,
            "or" => BinOp::Or,
            "xor" => BinOp::Xor,
            "nand" => BinOp::Nand,
            _ => return None,
        })
    };
    if let Some(rest) = stem.strip_prefix("__atomic_") {
        let op = match rest {
            "load" => AtomicOp::Load,
            "store" => AtomicOp::Store,
            "exchange" => AtomicOp::Exchange,
            "compare_exchange" => AtomicOp::Cmpxchg,
            _ => match rest.strip_prefix("fetch_") {
                Some(o) => AtomicOp::Rmw(bin(o)?, false),
                None => AtomicOp::Rmw(bin(rest.strip_suffix("_fetch")?)?, true),
            },
        };
        return Some((op, size, None));
    }
    let rest = stem.strip_prefix("__sync_")?;
    let op = match rest {
        "lock_test_and_set" => return Some((AtomicOp::Exchange, size, Some(2))),
        "val_compare_and_swap" => AtomicOp::Cas(true),
        "bool_compare_and_swap" => AtomicOp::Cas(false),
        _ => match rest.strip_prefix("fetch_and_") {
            Some(o) => AtomicOp::Rmw(bin(o)?, false),
            None => AtomicOp::Rmw(bin(rest.strip_suffix("_and_fetch")?)?, true),
        },
    };
    Some((op, size, Some(5)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BinOp {
    Add,
    Sub,
    And,
    Or,
    Xor,
    Nand,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AtomicOp {
    Load,
    Store,
    Exchange,
    TestAndSet,
    /// The operation, and whether the new value is returned (else the old).
    Rmw(BinOp, bool),
    /// `__sync` compare-and-swap: the old value is returned (else whether it swapped).
    Cas(bool),
    /// `__atomic_compare_exchange_N`.
    Cmpxchg,
}

/// The binary calls a routine of the atomic library where the source makes the atomic
/// operation itself (see `c::parse::atomic_text`: GCC and clang call these on cores without
/// exclusive accesses): the call is that operation, with the barriers its memory order
/// gives.  Each barrier the routine gives is matched with the source's barrier at that point
/// if it has one (a routine given a weaker order than the source's leaves the source's
/// barrier unmatched: a difference); the read and the write are the binary's accesses to the
/// object, compared with the source's like any.  The result rests on the routine of the
/// image doing what its name says, which nothing proves: such a result is not PROVED (see
/// `unproved_library`).
fn model_atomic_call(
    ctx: &mut Ctx,
    job: &Job,
    (cx, esc, exposed): (&CExec, &mut Escapes, &ExposedFn),
    m: &mut Machine,
    name: &str,
    k: &mut usize,
    count: &mut usize,
) -> R<bool> {
    let Some((op, size, fixed)) = atomic_routine(name) else {
        if name.starts_with("__atomic_compare_exchange") || name.starts_with("__atomic_") && name.ends_with("_8") {
            return Err(Stop::Unsupported(format!(
                "binary calls the atomic library's {name}, which is not modelled"
            )));
        }
        return Ok(false);
    };
    // (Not the program's own routine of that name: its code is what it does.)
    if job.prog.funcs.iter().any(|f| &*f.name == name && f.body.is_some()) {
        return Ok(false);
    }
    let r = m.regs;
    let mo_reg = match op {
        AtomicOp::Load | AtomicOp::TestAndSet => 1,
        AtomicOp::Cmpxchg => 3,
        _ => 2,
    };
    let mo = match fixed {
        Some(mo) => mo,
        None => ctx.unique_value(r[mo_reg]).unwrap_or(5),
    };
    let release = matches!(mo, 3..=5);
    let acquire = matches!(mo, 1 | 2 | 4 | 5);
    // The source's barrier at this point, if the routine gives one and the source has one.
    let mut fence = |ctx: &mut Ctx, m: &mut Machine, k: &mut usize, flexible: bool| -> R<()> {
        let due = cx.volatile.iter().filter(|a| a.event <= *k).count();
        let Some(ev) = cx.events.get(*k).filter(|ev| {
            ev.asm == Some(true) && (ev.name == "asm:dmb" || (flexible && ev.name == crate::c::exec::FLEXIBLE_FENCE))
        }) else {
            return Ok(());
        };
        if m.vol_pos != due {
            return Ok(());
        }
        match_memory(ctx, job, cx, esc, m, ev, *k)?;
        m.mem.world.clear();
        m.mem.epoch = ev.epoch + 1;
        m.mem.exposed = exposed(esc, ev);
        after_escaped(ctx, esc, m, ev);
        *k += 1;
        Ok(())
    };
    let p = r[0];
    let w = |ctx: &mut Ctx, v: T| ctx.tm.resize(v, size * 8, false);
    let ret = match op {
        AtomicOp::Load => {
            let v = m.rd_mem(ctx, job.image, p, size)?;
            if acquire {
                fence(ctx, m, k, false)?;
            }
            v
        }
        AtomicOp::Store => {
            if release {
                fence(ctx, m, k, false)?;
            }
            let v = w(ctx, r[1]);
            m.wr_mem(ctx, p, size, v);
            if mo == 5 {
                fence(ctx, m, k, false)?;
            }
            ctx.tm.konst(32, 0)
        }
        AtomicOp::Exchange | AtomicOp::TestAndSet | AtomicOp::Rmw(..) => {
            if release {
                fence(ctx, m, k, false)?;
            }
            let old = m.rd_mem(ctx, job.image, p, size)?;
            let v = match op {
                AtomicOp::TestAndSet => ctx.tm.konst(8, 1),
                _ => w(ctx, r[1]),
            };
            let new = match op {
                AtomicOp::Rmw(b, _) => match b {
                    BinOp::Add => ctx.tm.add(old, v),
                    BinOp::Sub => ctx.tm.sub(old, v),
                    BinOp::And => ctx.tm.and(old, v),
                    BinOp::Or => ctx.tm.or(old, v),
                    BinOp::Xor => ctx.tm.xor(old, v),
                    BinOp::Nand => {
                        let a = ctx.tm.and(old, v);
                        ctx.tm.not(a)
                    }
                },
                _ => v,
            };
            m.wr_mem(ctx, p, size, new);
            if acquire {
                fence(ctx, m, k, false)?;
            }
            if matches!(op, AtomicOp::Rmw(_, true)) { new } else { old }
        }
        // (object, expected value's address, desired value, order, order on failure)
        AtomicOp::Cmpxchg => {
            let des = w(ctx, r[2]);
            let mut init = image_init(job.image, m.mem.epoch, None);
            let f = ctx.mem_read(&m.mem, r[13], 4, &mut init);
            let fail_acquire = matches!(ctx.unique_value(f).unwrap_or(5), 1 | 2 | 4 | 5);
            let want = m.rd_mem(ctx, job.image, r[1], size)?;
            let old = m.rd_mem(ctx, job.image, p, size)?;
            let same = ctx.tm.eq(old, want);
            if ctx.branch(same)? {
                if release {
                    fence(ctx, m, k, true)?;
                }
                m.wr_mem(ctx, p, size, des);
                if acquire {
                    fence(ctx, m, k, false)?;
                }
                ctx.tm.konst(32, 1)
            } else {
                if fail_acquire {
                    fence(ctx, m, k, false)?;
                }
                m.wr_mem(ctx, r[1], size, old);
                ctx.tm.konst(32, 0)
            }
        }
        AtomicOp::Cas(val) => {
            let (want, des) = (w(ctx, r[1]), w(ctx, r[2]));
            let old = m.rd_mem(ctx, job.image, p, size)?;
            let same = ctx.tm.eq(old, want);
            if ctx.branch(same)? {
                fence(ctx, m, k, true)?;
                m.wr_mem(ctx, p, size, des);
            }
            fence(ctx, m, k, false)?;
            if val {
                old
            } else {
                let one = ctx.tm.konst(32, 1);
                let zero = ctx.tm.konst(32, 0);
                ctx.tm.ite(same, one, zero)
            }
        }
    };
    ctx.library_values
        .insert("atomic routines: the operation their name says");
    let ret = ctx.tm.resize(ret, 32, false);
    *count += 1;
    m.finish_call(ctx, 1000 + *count, Some(ret), None);
    Ok(true)
}

/// A call of a pure library function the binary made and the source matched.
struct PureSeen {
    name: String,
    /// The argument registers at the call.
    args: Vec<T>,
    /// The value it returned (the source's symbol).
    ret: T,
    /// The source event the binary was at after it.
    next: usize,
    /// Library routines modelled so far, but for calls taken as the value of an earlier one.
    helpers: usize,
    /// The machine's counts of stores to memory when it returned.
    stores: u64,
    private: HashMap<T, u64>,
}

/// One of the C library's pure functions (`c::exec::PURE_LIBRARY`), in a hosted program that
/// does not define it, or defines it as one its callers take for the library's
/// (`CEnv::is_library`).
fn pure_library(job: &Job, name: &str) -> bool {
    job.env.hosted
        && crate::c::exec::PURE_LIBRARY.iter().any(|x| x.0 == name)
        && !(job.prog.funcs.iter().enumerate())
            .any(|(i, f)| &*f.name == name && f.body.is_some() && !job.env.library.get(i).copied().unwrap_or(false))
}

/// Is `name` a function of the program whose source computes a value from its arguments and
/// the memory it reads and changes nothing, compared as a call here (the binary side of
/// `CExec::own_pure`: what the source's code says, never its name)?  The binary's code for
/// it stands for that source, as for every call compared as a call (the result rests on it,
/// `modulo`), so two of the binary's calls with the same arguments over the same memory
/// return the same value, as two of the source's do (`pure_repeat`).  The source reads a
/// repeated call so only where the callee is in the caller's translation unit; the binary's
/// repeated call is taken so for any such callee: what makes it true is the callee, not
/// what the compiler of the caller saw.
fn own_pure_callee(job: &Job, name: &str) -> bool {
    let p = job.prog;
    let Some(fid) = p.funcs.iter().position(|f| &*f.name == name && f.body.is_some()) else {
        return false;
    };
    let f = &p.funcs[fid];
    job.opaque.get(fid).copied().unwrap_or(false)
        && !job.env.library.get(fid).copied().unwrap_or(false)
        && !job.env.replaceable.get(fid).copied().unwrap_or(false)
        && job.env.writes_nothing.get(fid).copied().unwrap_or(false)
        && !p.noreturn.contains(&f.name)
        && !p.returns_twice.contains(&f.name)
        && !crate::c::exec::RETURNS_TWICE.contains(&name)
}

/// A function whose second call with the same arguments over the same memory returns what
/// the first did: one of the C library's pure functions (`pure_library`) or one of the
/// program's (`own_pure_callee`).
fn pure_callee(job: &Job, name: &str) -> bool {
    pure_library(job, name) || own_pure_callee(job, name)
}

/// The binary calls a pure library function again with the same arguments where the source,
/// having read the second call as the value of the first (see `c::exec::PURE_LIBRARY`), makes
/// no call: the call is that value.  Only where the binary has stored nothing since the first
/// call returned to memory the function can read, modelled no other routine and the source
/// made no other call in between: the same argument registers over the same memory, which
/// the library function only reads, give the same result.  What it can read: world memory
/// (any store there counts), and of the binary's private memory (its frame) the objects an
/// argument's address is computed from or that are exposed (a pointer of unknown origin may
/// point into them): these functions read the bytes their arguments point to and nothing
/// else, so a store to a slot of the frame no argument can reach (a register spilled between
/// the calls: GCC for Cortex-M0+) changes nothing they read.  (Another call taken
/// as such a value is no other routine: it changes nothing, and GCC, having turned a recursion
/// on swapped arguments into a loop, calls `strlen` again on both: `nem_mosaicCompare`.)
/// `repeats` counts the calls taken so, among the routines `count` counts.
fn pure_repeat(
    ctx: &mut Ctx,
    job: &Job,
    m: &mut Machine,
    name: &str,
    (k, events): (usize, &[Event]),
    seen: &[PureSeen],
    (count, repeats): (&mut usize, &mut usize),
) -> bool {
    let Some(s) = pure_repeat_of(ctx, job, m, name, (k, events), seen, *count - *repeats) else {
        return false;
    };
    // (What the library's function is relied on for; the program's own rests on its code,
    // compared as a call where it was first called.)
    if pure_library(job, name) {
        let what = (crate::c::exec::PURE_LIBRARY.iter())
            .find(|x| x.0 == name)
            .map(|x| x.1)
            .expect("a pure function");
        ctx.library_values.insert(what);
    }
    let r = s.ret;
    *count += 1;
    *repeats += 1;
    m.finish_call(ctx, 1000 + *count, Some(r), None);
    // (Not a routine that changes the record: the next repeat compares with the same call.)
    true
}

/// Does the binary pass the arguments of the source's next event `ev`, a call of the function
/// it calls now: the same terms in the argument registers, or values the path condition
/// makes equal?  Where it does not and the call is one the binary makes again over unchanged
/// memory, the call is taken as the earlier call's value (`pure_repeat`) even though the
/// source's next call is to the same function: the source, having read the call as that
/// value, goes on to another call of the function, with other arguments (`strlen(p->pin)`
/// made again at a loop head where the source reused it and calls `strlen(matrix)` next:
/// KeepKey's `pin_request`, issue #76).  Taking the call so is sound whatever the source does
/// next (`pure_repeat` says why: the value is the one the call returns); this only chooses
/// which of two sound readings is tried, and the source's call, left for a later call of the
/// binary, must still be matched by one.  Where the arguments are the same, the call is the
/// source's, as it always was.  (An argument that is not one register is taken as the same.)
fn same_call(ctx: &mut Ctx, m: &Machine, ev: &Event) -> bool {
    if ev.args.len() > 4 || ev.args.iter().any(|&(a, _)| ctx.tm.width(a) > 32) {
        return true;
    }
    let pairs: Vec<(T, T)> = (ev.args.iter().enumerate())
        .map(|(i, &(a, signed))| (ctx.tm.resize(a, 32, signed), m.regs[i]))
        .filter(|(a, r)| a != r)
        .collect();
    if pairs.is_empty() {
        return true;
    }
    let mut all = ctx.tm.konst(1, 1);
    for (a, r) in pairs {
        let e = ctx.tm.eq(a, r);
        all = ctx.tm.and(all, e);
    }
    ctx.implied_briefly(all)
}

/// Does world memory as the binary has it now provably differ from the memory the source's
/// call `ev` sees, at one of the last places the source stored to before it?  Then the call
/// the binary makes now cannot be compared as the source's `ev`, and where it is one the
/// binary makes again over unchanged memory, it is taken as that earlier call's value
/// (`pure_repeat`, sound whatever the source does next) although the arguments are the same:
/// clang calls `strlen` at the end of every round of `for (i = 0; i < strlen(s); i++)`, also
/// of those that stored nothing, where the source, which takes those calls as the value of
/// the one before, makes its next call after a round that stores into the string.  This only
/// chooses which reading is tried, and only where the other cannot succeed.
fn not_its_memory(ctx: &mut Ctx, job: &Job, m: &Machine, ev: &Event) -> bool {
    let env = job.env;
    let epoch = ev.epoch;
    if m.mem.epoch != epoch {
        return false;
    }
    let from = ev.writes.len().saturating_sub(16);
    for w in &ev.writes[from..] {
        if w.havoc.is_some() || w.guard.is_some() || ctx.region(w.addr).is_some() {
            continue;
        }
        let mut c_init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, epoch);
        let theirs = ctx.read_world(&ev.writes, w.addr, w.size, &mut c_init);
        let mut b_init = image_init(job.image, m.mem.epoch, None);
        let ours = ctx.read_world(&m.mem.world, w.addr, w.size, &mut b_init);
        let other = ctx.tm.ne(theirs, ours);
        if ctx.implied_briefly(other) {
            return true;
        }
    }
    false
}

/// The earlier call whose value a call of `name` the binary makes now is (see `pure_repeat`),
/// with `helpers` routines modelled so far that were no such call.
fn pure_repeat_of<'s>(
    ctx: &Ctx,
    job: &Job,
    m: &Machine,
    name: &str,
    (k, events): (usize, &[Event]),
    seen: &'s [PureSeen],
    helpers: usize,
) -> Option<&'s PureSeen> {
    if !pure_callee(job, name) {
        return None;
    }
    // (The source's events since are calls of pure functions too, which change nothing.)
    let only_pure = |from: usize| {
        (events.get(from..k)).is_some_and(|e| e.iter().all(|e| e.asm.is_none() && pure_callee(job, &e.name)))
    };
    // (The private objects the call can read.)
    let reach = |n: usize| {
        let mut r: Vec<T> = (m.mem.exposed.iter()).filter_map(|e| ctx.region(e.base)).collect();
        for &a in &m.regs[..n] {
            r.extend(ctx.address_bases(a).into_iter().filter_map(|b| ctx.region(b)));
        }
        r
    };
    let unchanged = |s: &PureSeen| {
        let reach = reach(s.args.len());
        let count = |m: &HashMap<T, u64>, r: &T| m.get(r).copied().unwrap_or(0);
        (s.private.keys().chain(m.mem.private_stores.keys()))
            .all(|r| !reach.contains(r) || count(&s.private, r) == count(&m.mem.private_stores, r))
    };
    seen.iter().rev().find(|s| {
        s.name == name
            && s.next <= k
            && only_pure(s.next)
            && s.helpers == helpers
            && s.stores == m.mem.stores
            && s.args.iter().enumerate().all(|(i, &a)| m.regs[i] == a)
            && unchanged(s)
    })
}

/// Can the binary leave out the source's event `ev`?  A call of one of the C library's pure
/// functions that writes no memory (`c::exec::PURE_WRITES_NOTHING`, an assumption the source
/// named when it made the call: world memory and the locals it reaches are as they were
/// after it, on the source's side) has no effect but its result, which the source names
/// with a symbol of its own (`ret<k>:<name>`).  Where the binary makes no such call, nothing
/// binds that symbol: every comparison that follows must hold for every value it may take,
/// constrained only by what the C standard says of the function's result
/// (`CExec::pure_facts`), all of which the real call's value satisfies.  So the binary that
/// computes the same outputs without the call computes them for the value the call would have
/// returned too: GCC computes `strlen(s) == 0` as `s[0] == 0` (Trezor One, KeepKey, OneKey).
/// A binary whose outputs depend on the result in any other way is found to differ for some
/// value the facts allow.  (A call that does not return, may return twice, or is an `asm`
/// statement is never left out.)
fn skippable(job: &Job, ev: &Event) -> bool {
    ev.asm.is_none()
        && ev.keeps_world
        && !ev.noreturn
        && !ev.returns_twice
        && (ev.can_elide
            || pure_library(job, &ev.name) && crate::c::exec::PURE_WRITES_NOTHING.iter().any(|x| x.0 == ev.name))
}

/// Where the binary calls `name` and the source's next event `k` is a call of the same pure
/// library function that the binary may leave out (see `skippable`), followed (after other
/// such calls only) by another call of it, `j`, between which the source stored to world
/// memory: `j` if the binary's world memory is provably the source's at `j` but not at `k`
/// (every store the source made between the two holds in the binary's memory now, one of them
/// a value that is not provably what the source's memory held there at `k`); `k` otherwise.
///
/// clang makes the first round of `for (i = 0; i < strlen(s); i++)` test `s[0] != 0` instead
/// of calling `strlen` (the C standard's `strlen(s) > 0`), and makes its first call at the end
/// of that round, after the round's stores: the call is the source's second one.  Matched with
/// the first, the memory compared differs, a false difference.  Leaving the first out is
/// sound for the reason any such call is (`skippable`: the result the source uses is
/// constrained only by what the standard says of it, and the binary must compute what the
/// source does for every such value); matching the binary's call with `j` is then the usual
/// comparison of a call, arguments and memory included.  The choice only decides which of
/// the two sound readings is tried, and it is made only where the other one cannot succeed
/// (the memory the source's call at `k` sees is not provably the binary's).  (`expanded`: the
/// call may be something else, see `skip_pure`.)
fn skip_stale_pure(
    ctx: &mut Ctx,
    job: &Job,
    m: &Machine,
    events: &[Event],
    k: usize,
    name: &str,
    expanded: bool,
) -> usize {
    let Some(ev) = events.get(k) else { return k };
    if expanded || ev.name != name || !skippable(job, ev) {
        return k;
    }
    let mut j = k + 1;
    while let Some(e) = events.get(j)
        && e.name != name
        && skippable(job, e)
    {
        j += 1;
    }
    let Some(later) = events.get(j).filter(|e| e.name == name) else {
        return k;
    };
    // The source's log at `j` is the one at `k` with the stores made in between after it.
    let n = ev.writes.len();
    if later.epoch != ev.epoch
        || later.writes.len() <= n
        || later.writes.len() - n > 16
        || (ev.writes.iter().zip(&later.writes)).any(|(a, b)| (a.addr, a.size, a.val) != (b.addr, b.size, b.val))
    {
        return k;
    }
    let env = job.env;
    let epoch = ev.epoch;
    let mut differs = false;
    for w in &later.writes[n..] {
        if w.havoc.is_some() || w.guard.is_some() || ctx.region(w.addr).is_some() {
            return k;
        }
        let mut c_init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, epoch);
        let before = ctx.read_world(&ev.writes, w.addr, w.size, &mut c_init);
        let mut c_init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, epoch);
        let after = ctx.read_world(&later.writes, w.addr, w.size, &mut c_init);
        let mut b_init = image_init(job.image, m.mem.epoch, None);
        let now = ctx.read_world(&m.mem.world, w.addr, w.size, &mut b_init);
        let held = ctx.tm.eq(now, after);
        if !ctx.implied_briefly(held) {
            return k;
        }
        if !differs {
            let same = ctx.tm.eq(before, after);
            differs = !ctx.tm.is_true(same) && !ctx.implied_briefly(same);
        }
    }
    if differs { j } else { k }
}

/// Where the binary calls `name` and the source's next events, from `k`, are calls of pure
/// library functions it may leave out (see `skippable`) followed by a call of `name`: the
/// event of that call.  `k` itself if there is none, or if the call is something else the
/// binary may do here: the value of an earlier pure call it makes again (`repeat`), or one of
/// the memory routines the source may have expanded (`expanded`).
fn skip_pure(job: &Job, events: &[Event], k: usize, name: &str, repeat: bool, expanded: bool) -> usize {
    if repeat || expanded || name.starts_with('?') {
        return k;
    }
    let mut j = k;
    while let Some(ev) = events.get(j)
        && ev.name != name
        && CallMap::of(name, &ev.name, ev.args.len()).is_none()
        && skippable(job, ev)
    {
        j += 1;
    }
    match events.get(j) {
        Some(ev) if j > k && (ev.name == name || CallMap::of(name, &ev.name, ev.args.len()).is_some()) => j,
        _ => k,
    }
}

/// What a result that relies on a `printf` call being a copy (see `printf_copy`) says it
/// assumes.
const PRINTF_AS_COPY: &str = "sprintf and snprintf with a format of \"%s\" alone, or without conversions, write what strcpy writes when the string fits";

/// The binary calls `entry`, `strcpy` or `memcpy`, where the source calls `sprintf` or
/// `snprintf` (see `CallMap::printf_copy`): GCC folds `sprintf(d, "%s", s)` to `strcpy(d, s)`,
/// `snprintf(d, n, "%s", s)` to it where `s` is a string of known length less than `n`
/// (OneKey's `snprintf(dot_start + 6, 5, "%s", " CFX")`), the same with a format without
/// conversions as `s`, and the copy of a string literal to `memcpy` of its bytes and its
/// terminator.
///
/// The same call where the format is a string literal that is `"%s"` with one more argument,
/// or has no `%` at all with none, and for `snprintf` the bound `n` a constant greater than the
/// length of `s`, a string literal: then each writes the characters of `s` and a null
/// character after them, nothing else (C11 7.21.6.6, 7.21.6.5: with `n` greater than the
/// length, nothing is cut), as `strcpy(d, s)` does (7.24.2.3) and `memcpy` of those bytes.  A
/// copy between overlapping objects is undefined for all of them.  The arguments the binary
/// passes are then compared with the source's (the destination, the string) as for any call,
/// and so is the memory the callee sees; what the call does to memory is the source's event
/// on both sides.  The result differs (a length, the destination): the binary is given none
/// (`CallMap::void`), so a source that uses it is not followed.  That the library's functions
/// do what the standard says is the named assumption.
fn printf_copy(ctx: &mut Ctx, cx: &CExec, m: &Machine, ev: &Event, entry: &str) -> R<()> {
    use crate::c::exec::c_str;
    let fail = |why: &str| {
        Err(Stop::Mismatch(
            format!("binary calls {entry} where the source calls {}, {why}", ev.name),
            None,
        ))
    };
    let snprintf = ev.name == "snprintf";
    let at = if snprintf { 2 } else { 1 };
    let Some(fmt) = ev.args.get(at).and_then(|a| cx.literal(ctx, a.0)).and_then(c_str) else {
        return fail("with a format that is not a string literal");
    };
    // The string copied: the argument of `"%s"`, or the format itself.
    let copied = match (fmt, ev.args.len() - at) {
        (b"%s", 2) => ev.args[at + 1].0,
        (f, 1) if !f.contains(&b'%') => ev.args[at].0,
        _ => return fail("with a format that does not copy one string"),
    };
    let lit = cx.literal(ctx, copied).and_then(c_str).map(<[u8]>::len);
    if snprintf {
        match (ctx.tm.as_const(ev.args[1].0), lit) {
            (Some(n), Some(len)) if (len as u64) < n => {}
            _ => return fail("with a string that may not fit"),
        }
    }
    if entry == "memcpy" {
        let Some(len) = lit else {
            return fail("of a string whose length is not known");
        };
        if ctx.unique_value(m.regs[2]) != Some(len as u64 + 1) {
            return fail("with a length other than that of the string and its terminator");
        }
    }
    ctx.library_values.insert(PRINTF_AS_COPY);
    Ok(())
}

/// Is `entry` an output function of the C library the compilers call in place of `plain`
/// (see `output_call`)?
fn output_entry(plain: &str, entry: &str) -> bool {
    matches!(
        (plain, entry),
        ("printf" | "vprintf", "puts" | "putchar")
            | ("fprintf", "fputs" | "fputc" | "fwrite")
            | ("fputs", "fputc" | "fwrite")
            | ("puts", "putchar")
    )
}

/// What a result that relies on a call of one output function being a call of another (see
/// `output_call`) says it assumes.
const OUTPUT_AS_LIBRARY: &str =
    "printf, puts, putchar, fprintf, fputs, fputc and fwrite are the C library's (a hosted build)";

/// What a proof that took such a call for the source's in a unit whose options are not known
/// relied on: it is verified again with the functions read as no built-ins there (see
/// `verify_following`), and the result never states it.
const OUTPUT_GUESS: &str = "output functions are the compiler's built-ins (options not recorded)";

/// What the source's call of an output function writes, where the compilers know.
enum Output {
    /// These bytes.
    Bytes(Vec<u8>),
    /// The string that argument of the source's call points to.
    Str(usize),
    /// That string and a new-line character.
    Line(usize),
    /// That argument, an `int`, converted to `unsigned char`.
    Char(usize),
}

/// The binary calls `entry` where the source calls another output function of the C library
/// (`ev`, see `CallMap::output`): is the binary's call one that writes what the source's
/// writes, to the same stream?  Then `map.pos` says where the binary passes the arguments of
/// the source's call that the two have in common (the stream, a string, a character), which
/// are compared as the arguments of any call, as is the memory the callee sees.  Otherwise
/// why not, and the call is the call of another function it would be without this.
///
/// GCC and clang make these calls (checked with GCC 16.2 and clang 22.1 for ARM, at every
/// level for GCC and from `-O1` for clang), only where the value of the source's call is not
/// used:
///
/// * `printf` (and for GCC `vprintf`) with a format without `%`: `puts` of the format
///   without its last character where that is a new-line and the format is longer,
///   `putchar` where the format is one character; the same for `printf("%s", "literal")`
///   and `printf("%s\n", "literal")` with what they write;
/// * `printf("%s\n", s)`: `puts(s)`; `printf("%c", c)`: `putchar(c)`;
/// * `fprintf(f, format)` with a format without `%`, `fprintf(f, "%s", "literal")` and
///   `fputs("literal", f)`: `fwrite` of the characters (`fwrite(s, 1, n, f)` for GCC,
///   `fwrite(s, n, 1, f)` for clang), `fputc` of the only one, or `fputs` (GCC at `-Os`);
/// * `fprintf(f, "%s", s)`: `fputs(s, f)`; `fprintf(f, "%c", c)`: `fputc(c, f)`;
/// * clang: `printf("%%")` as `putchar('%')` and `puts("")` as `putchar('\n')`.
///
/// Neither does so where the source's function is not its built-in: under `-ffreestanding`,
/// `-fno-builtin` or `-fno-builtin-printf` (for the function called in the source; turning
/// off the one called instead, `-fno-builtin-puts`, changes nothing for either, but for
/// clang's `fwrite`, and is not asked: the calls write the same whichever the compiler).
///
/// Why the calls are the same.  In a hosted program these names are the C library's (C11
/// 7.1.3: reserved for use as identifiers with external linkage), and the library's
/// functions write as the standard says: `printf` and `fprintf` write the characters of a
/// format without conversions as they are, `%%` as one `%`, the string of a `%s` without
/// its terminator, and the `int` of a `%c` converted to `unsigned char` (7.21.6.1);
/// `puts(s)` writes the string and a new-line character to `stdout` (7.21.7.9); `fputs(s,
/// f)` writes the string (7.21.7.4); `putchar(c)` and `fputc(c, f)` write `c` converted to
/// `unsigned char` (7.21.7.3, 7.21.7.8); `fwrite(p, size, n, f)` writes the `size * n`
/// characters at `p` as by calls of `fputc` (7.21.8.2).  So the two calls write the same
/// characters to the same stream wherever both are defined, and they differ only in the
/// value they return, which the binary is given none of (`CallMap::void`): a source that
/// uses the value of its call is not matched by the binary's.  That the functions are the
/// library's is the named assumption (`OUTPUT_AS_LIBRARY`), and a fact of the build: taken
/// where the options of the unit say the function is the compiler's built-in, refused where
/// they say it is not, and where they are not known the function is verified both ways
/// (`OUTPUT_GUESS`).
///
/// What is checked here, on this path: the format is a string literal of the source of one
/// of the forms above, with the arguments it takes and no other; where the characters
/// written are known (`Output::Bytes`), the binary's pointer is one constant address at
/// which the image holds exactly those characters in read-only bytes of the program (for
/// `puts` and `fputs`, followed by a null character; for `puts`, without the new-line the
/// source's end with), the lengths `fwrite` is given multiply to their number, and the
/// character `putchar` or `fputc` is given is the one.
fn output_call(
    ctx: &mut Ctx,
    job: &Job,
    cx: &CExec,
    m: &Machine,
    ev: &Event,
    entry: &str,
    map: &mut CallMap,
) -> Result<(), String> {
    use crate::c::ast::output_builtin;
    use crate::c::exec::c_str;
    // The function the source calls is the compiler's built-in where the call is made.
    let (off, unknown) = ev.builtins_off;
    if off & output_builtin(&ev.name) != 0 {
        return Err(format!(
            "{} is not the compiler's built-in function here: -ffreestanding or -fno-builtin",
            ev.name
        ));
    }
    if unknown && crate::c::exec::no_builtins_guessed() {
        return Err(format!(
            "{} may not be the compiler's built-in function here: the options of the unit are not known",
            ev.name
        ));
    }
    // And is declared as the library's: with external linkage and the library's type.
    let p = job.prog;
    let params = match ev.name.as_str() {
        "printf" | "puts" => 1,
        _ => 2,
    };
    if !p.output_declared(&ev.name) {
        return Err(format!("{} is not declared as the C library's function", ev.name));
    }
    // (A string literal, or another string of constants: see `Event::strings`.)
    let literal = |ctx: &mut Ctx, i: usize| {
        let lit = cx.literal(ctx, ev.args[i].0).and_then(c_str).map(<[u8]>::to_vec);
        lit.or_else(|| ev.strings.iter().find(|s| s.0 == i).map(|s| s.1.clone()))
    };
    // The stream written to (None: `stdout`), and what is written.
    let (stream, format) = match ev.name.as_str() {
        "fprintf" => (Some(0), Some(1)),
        "fputs" => (Some(1), None),
        "puts" => (None, None),
        _ => (None, Some(0)),
    };
    let count = ev.args.len();
    if count < params {
        return Err("with fewer arguments than the library's function takes".into());
    }
    let out = match format {
        Some(at) => {
            let Some(text) = literal(ctx, at) else {
                return Err("with a format that is not a string literal".into());
            };
            let rest = if ev.name == "vprintf" { 0 } else { count - at - 1 };
            if ev.name == "vprintf" && (count != 2 || text.contains(&b'%')) {
                return Err("with a format that has conversions".into());
            }
            // (The list of arguments is not passed on.  Where a local object is reached
            // through it, which the source's call could change and the binary's cannot,
            // matching the call asks for its place in the binary's frame, and finds none.)
            // (One word each: a string, a character.)
            if rest == 1 && ctx.tm.width(ev.args[at + 1].0) > 32 {
                return Err("with an argument that is not one word".into());
            }
            match (text.as_slice(), rest) {
                (t, 0) if !t.contains(&b'%') => Output::Bytes(text),
                (b"%%", 0) => Output::Bytes(b"%".to_vec()),
                (b"%s", 1) => match literal(ctx, at + 1) {
                    Some(s) => Output::Bytes(s),
                    None => Output::Str(at + 1),
                },
                (b"%s\n", 1) => match literal(ctx, at + 1) {
                    Some(mut s) => {
                        s.push(b'\n');
                        Output::Bytes(s)
                    }
                    None => Output::Line(at + 1),
                },
                (b"%c", 1) => Output::Char(at + 1),
                _ => return Err("with a format and arguments the compilers leave to it".into()),
            }
        }
        None if count != params => return Err("with other arguments than the library's function takes".into()),
        None => match (literal(ctx, 0), ev.name.as_str()) {
            (Some(mut s), "puts") => {
                s.push(b'\n');
                Output::Bytes(s)
            }
            (Some(s), _) => Output::Bytes(s),
            (None, "puts") => Output::Line(0),
            (None, _) => Output::Str(0),
        },
    };
    // The same characters, in read-only bytes of the program at the one address the binary
    // passes in r0.
    let held = |ctx: &mut Ctx, bytes: &[u8]| {
        ctx.unique_value(m.regs[0])
            .is_some_and(|a| job.env.holds_literal(job.image, a as u32, bytes))
    };
    let terminated = |bytes: &[u8]| [bytes, &[0]].concat();
    let character = |ctx: &mut Ctx, c: u8| {
        let low = ctx.tm.trunc(m.regs[0], 8);
        ctx.unique_value(low) == Some(c as u64)
    };
    let mut pos = vec![DROPPED; count];
    // (Where the binary's function takes the stream.)
    let at_stream = match (entry, stream) {
        ("puts" | "putchar", None) => None,
        ("fputs" | "fputc", Some(_)) => Some(1),
        ("fwrite", Some(_)) => Some(3),
        _ => return Err("which writes to another stream".into()),
    };
    if let (Some(from), Some(to)) = (stream, at_stream) {
        pos[from] = to;
    }
    match (entry, out) {
        ("puts", Output::Line(i)) | ("fputs", Output::Str(i)) | ("putchar" | "fputc", Output::Char(i)) => pos[i] = 0,
        ("puts", Output::Bytes(b)) => match b.split_last() {
            Some((b'\n', line)) if held(ctx, &terminated(line)) => {}
            Some((b'\n', _)) => return Err("of another string than the source's without its new-line".into()),
            _ => return Err("where the source's writes no new-line at the end".into()),
        },
        // (Of the empty string too: clang's `fputs("", f)` for `fprintf(f, "%s", "")`.)
        ("fputs", Output::Bytes(b)) => {
            if !held(ctx, &terminated(&b)) {
                return Err("of another string".into());
            }
        }
        ("putchar" | "fputc", Output::Bytes(b)) => match b[..] {
            [c] if character(ctx, c) => {}
            [_] => return Err("of another character".into()),
            _ => return Err("where the source's does not write one character".into()),
        },
        ("fwrite", Output::Bytes(b)) if !b.is_empty() => {
            let n = b.len() as u64;
            let sizes = (ctx.unique_value(m.regs[1]), ctx.unique_value(m.regs[2]));
            if sizes != (Some(1), Some(n)) && sizes != (Some(n), Some(1)) {
                return Err("of another number of characters".into());
            }
            if !held(ctx, &b) {
                return Err("of other characters".into());
            }
        }
        _ => return Err("which writes something else".into()),
    }
    map.pos = pos;
    ctx.output_rewritten = true;
    ctx.output_guessed |= unknown;
    Ok(())
}

/// May the binary's call of `name` be the source's call `ev` of an output function that
/// writes nothing, which the binary may also leave out (see `CExec::silent_output`)?  Only
/// where it writes nothing either: a call of the same function with the source's format (or
/// string) at the one constant address it passes, in read-only bytes of the program, or of
/// a function the compilers call in its place that writes the same (`output_call`).  (A
/// call of any other function is not asked about here: `skip_pure` goes past the source's
/// call for it.)  Answering no only makes the source's call one the binary left out, which
/// it may: the binary's call is then compared with a later one of the source.
fn silent_call(ctx: &mut Ctx, job: &Job, cx: &CExec, m: &Machine, ev: &Event, name: &str) -> bool {
    if ev.name != name {
        return match CallMap::of(name, &ev.name, ev.args.len()) {
            Some(mut map) if map.output => output_call(ctx, job, cx, m, ev, name, &mut map).is_ok(),
            _ => true,
        };
    }
    // (The format, and the string of a `"%s"`: `fputs` and `vprintf` have the one string.)
    let at = usize::from(name == "fprintf");
    let last = if matches!(name, "printf" | "fprintf") {
        ev.args.len()
    } else {
        1
    };
    (at..last).all(|i| {
        let text = (cx
            .literal(ctx, ev.args[i].0)
            .and_then(crate::c::exec::c_str)
            .map(<[u8]>::to_vec))
        .or_else(|| ev.strings.iter().find(|s| s.0 == i).map(|s| s.1.clone()));
        i < 4
            && text.is_some_and(|text| {
                ctx.unique_value(m.regs[i])
                    .is_some_and(|a| job.env.holds_literal(job.image, a as u32, &[&text[..], &[0]].concat()))
            })
    })
}

/// Where the binary calls `name`, the source's next event `k` is a call of the same pure
/// library function it may leave out (see `skippable`) with arguments other than the
/// binary's, and a later one `j` of such calls, all of them so up to it, is one with the
/// binary's arguments: `j`, which `CExec::commute_pure` may make come first.  GCC at -O2
/// makes the two `strlen` calls of `nem_mosaicCompare` in the other order (Trezor One,
/// OneKey).
///
/// Which event is taken decides only which comparisons are made, never that they hold: the
/// binary's call is still matched with that event as with any other (its arguments, and the
/// memory the callee sees, against the source's at that call, see `match_call`), and the
/// result it returns is then the value of that call, a function of nothing else.  The
/// events passed over stay, to be matched with the binary's later calls or left out as any
/// other such call may be; that the order of these calls is not observable is
/// `CExec::commute_pure`'s to establish.  (The arguments are asked of the solver only where
/// they are not the same terms.)
fn commute_target(ctx: &mut Ctx, job: &Job, m: &Machine, events: &[Event], k: usize, name: &str) -> Option<usize> {
    if ctx.no_compare {
        return None;
    }
    // (Arguments in r0 to r3, each a word.)
    let plain = |ctx: &Ctx, ev: &Event| {
        ev.args.len() <= 4 && !ev.fp.variadic && ev.args.iter().all(|a| ctx.tm.width(a.0) <= 32)
    };
    let usable =
        |ctx: &Ctx, ev: &Event| ev.name == name && skippable(job, ev) && ev.escaped.is_empty() && plain(ctx, ev);
    let first = events.get(k)?;
    if !usable(ctx, first) {
        return None;
    }
    let same_args = |ctx: &mut Ctx, ev: &Event, fast: bool| {
        ev.args.iter().enumerate().all(|(i, &(v, signed))| {
            let v = ctx.tm.resize(v, 32, signed);
            // (Of an argument of which only some bits are compared, those bits: what
            // `match_call` compares.)
            let (v, r) = match ev.arg_masks.iter().find(|x| x.0 == i) {
                Some(&(_, mask)) => {
                    let km = ctx.tm.konst(32, mask);
                    (ctx.tm.and(v, km), ctx.tm.and(m.regs[i], km))
                }
                None => (v, m.regs[i]),
            };
            v == r
                || (!fast && {
                    let e = ctx.tm.eq(v, r);
                    ctx.check(e).is_ok()
                })
        })
    };
    if same_args(ctx, first, true) {
        return None;
    }
    let mut run = k + 1;
    while events
        .get(run)
        .is_some_and(|ev| skippable(job, ev) && ev.escaped.is_empty())
    {
        run += 1;
    }
    let cands: Vec<usize> = (k + 1..run).filter(|&j| usable(ctx, &events[j])).collect();
    if cands.is_empty() {
        return None;
    }
    if let Some(&j) = cands.iter().find(|&&j| same_args(ctx, &events[j], true)) {
        return Some(j);
    }
    if same_args(ctx, first, false) {
        return None;
    }
    cands.into_iter().find(|&j| same_args(ctx, &events[j], false))
}

/// The library's absolute-value routines, with whether the value is 64 bits wide (in `r0`,
/// `r1`) rather than 32 (in `r0`).
pub(crate) fn abs_routine(name: &str) -> Option<bool> {
    match name {
        "abs" | "labs" => Some(false),
        "llabs" | "imaxabs" => Some(true),
        _ => None,
    }
}

/// The binary calls a library function whose value the source side computed itself (see
/// `c::exec::library_value`): the call is that value.
fn model_value_call(ctx: &mut Ctx, job: &Job, m: &mut Machine, name: &str, count: &mut usize) -> bool {
    // (Not a function of that name the program defines: its calls are what its body says.)
    if job.prog.funcs.iter().any(|f| &*f.name == name && f.body.is_some()) {
        return false;
    }
    let (r0, r1, r2) = (m.regs[0], m.regs[1], m.regs[2]);
    // The absolute value, which the source computes itself for a call of `abs`, `labs`,
    // `llabs` or `imaxabs` it does not define, hosted or freestanding (`c::exec`'s
    // built-ins): a freestanding compiler (`-ffreestanding`, `-fno-builtin`) calls the
    // library's function instead (#88).  The call is that value (with the same
    // representable-argument condition the source assumes), and the result rests on the code
    // the image has under that name computing it: the routine is verified against its text
    // (`library::SPECS`) and listed among what the result rests on (`FuncReport::modulo`),
    // or, without code in the image, trusted under the assumption named here for a
    // freestanding program (whose library the C standard does not describe; a hosted one's
    // is the standard's, C11 7.22.6.1).  The arguments are compared where the calling
    // convention puts them, and the routine's clobbers are unknown, as for any call: a
    // binary that takes the absolute value of another value, or calls another function, is
    // still found different.
    if let Some(wide) = abs_routine(name) {
        let v = if wide { ctx.tm.concat(r1, r0) } else { r0 };
        let w = ctx.tm.width(v);
        let z = ctx.tm.konst(w, 0);
        let neg = ctx.tm.slt(v, z);
        let n = ctx.tm.neg(v);
        let a = ctx.tm.ite(neg, n, v);
        if !job.env.hosted && !library_code(job.image, job.env, name) {
            ctx.library_values.insert(match name {
                "abs" => "abs returns the absolute value (freestanding)",
                "labs" => "labs returns the absolute value (freestanding)",
                "llabs" => "llabs returns the absolute value (freestanding)",
                _ => "imaxabs returns the absolute value (freestanding)",
            });
        }
        *count += 1;
        if wide {
            let (lo, hi) = (ctx.tm.extract(a, 0, 32), ctx.tm.extract(a, 32, 32));
            m.finish_call(ctx, 1000 + *count, Some(lo), Some(hi));
        } else {
            m.finish_call(ctx, 1000 + *count, Some(a), None);
        }
        return true;
    }
    if !job.env.hosted {
        return false;
    }
    let v = match name {
        "memcmp" | "bcmp" if ctx.unique_value(r2) == Some(1) => {
            let mut init = image_init(job.image, m.mem.epoch, None);
            let a = ctx.mem_read(&m.mem, r0, 1, &mut init);
            let b = ctx.mem_read(&m.mem, r1, 1, &mut init);
            ctx.library_values
                .insert("memcmp of one byte returns the difference of the two bytes");
            crate::c::exec::byte_difference(ctx, a, b)
        }
        // A string compared with the empty string (a constant one), which the source
        // computes itself (see `c::exec::STRCMP_EMPTY`).
        "strcmp" => {
            // (A constant address of a null byte in read-only memory is an empty string.)
            let empty = |ctx: &mut Ctx, t: T| {
                ctx.unique_value(t)
                    .is_some_and(|a| job.image.read_const(a as u32, 1) == Some(&[0][..]))
            };
            let (e0, e1) = (empty(ctx, r0), empty(ctx, r1));
            if e0 == e1 {
                return false;
            }
            let mut init = image_init(job.image, m.mem.epoch, None);
            let other = if e0 { r1 } else { r0 };
            let c = ctx.mem_read(&m.mem, other, 1, &mut init);
            let z = ctx.tm.konst(8, 0);
            ctx.library_values.insert(crate::c::exec::STRCMP_EMPTY);
            // (The call is no event: nothing it could write is made unknown.)
            ctx.library_values.insert("strcmp writes no memory");
            if e0 {
                crate::c::exec::byte_difference(ctx, z, c)
            } else {
                crate::c::exec::byte_difference(ctx, c, z)
            }
        }
        _ => {
            let Some(v) = crate::c::exec::library_value(ctx, name, r0) else {
                return false;
            };
            match name {
                "isdigit" => drop(ctx.library_values.insert("isdigit returns 1 for a digit")),
                "isascii" => drop(ctx.library_values.insert("isascii returns 1 for a character below 128")),
                _ => {}
            }
            v
        }
    };
    *count += 1;
    m.finish_call(ctx, 1000 + *count, Some(v), None);
    true
}

/// The binary calls a compiler runtime routine (libgcc / AEABI) where the source has an operator:
/// apply the routine's defined result to the machine state.  Division by zero follows the term
/// convention; the source's own no-undefined-behaviour conditions exclude it.
/// A call to a `<math.h>` function that is an IEEE operation (`sqrtf`, `fma`, `floor`, ...; see
/// [`crate::fp::math_call`]), with arguments and result where the image's calling convention
/// puts them.  The source side gives the same functions the same meaning.
pub(crate) fn model_math_call(ctx: &mut Ctx, image: &Image, m: &mut Machine, name: &str, count: &mut usize) -> bool {
    use crate::hardfp::Class;
    let Some((_, n, w)) = crate::fp::math_signature(name) else {
        return false;
    };
    let class = if image.hard_float {
        Class::Vfp { elem: w, count: 1 }
    } else {
        Class::Core {
            words: w as u32 / 32,
            align8: w == 64,
        }
    };
    let args: Vec<T> = crate::hardfp::arg_words(&vec![class; n], 0)
        .iter()
        .map(|words| read_words(ctx, image, m, words))
        .collect();
    let Some(v) = crate::fp::math_call(&mut ctx.tm, name, &args) else {
        return false;
    };
    *count += 1;
    if image.hard_float {
        m.finish_call(ctx, 1000 + *count, None, None);
        let r = if w == 64 {
            crate::thumb::vfp::VReg::D(0)
        } else {
            crate::thumb::vfp::VReg::S(0)
        };
        m.set_vreg(ctx, r, v);
    } else if w == 64 {
        let (lo, hi) = (ctx.tm.extract(v, 0, 32), ctx.tm.extract(v, 32, 32));
        m.finish_call(ctx, 1000 + *count, Some(lo), Some(hi));
    } else {
        m.finish_call(ctx, 1000 + *count, Some(v), None);
    }
    true
}

/// The address a call reaches, through a linker veneer if present.
fn call_target(job: &Job, called: Option<u32>) -> Option<u32> {
    let at = called? & !1;
    Some(job.env.veneers.get(&at).copied().unwrap_or(at))
}

/// Which source division a named runtime helper could implement. Only a proof
/// of the code at the actual target can establish that it does.
fn runtime_division(name: &str) -> Option<u8> {
    use crate::c::exec::division_kind;
    match qualify::contract(name)? {
        qualify::Contract::Divide { signed, .. } => Some(division_kind(32, signed)),
        qualify::Contract::Divide64 { signed } => Some(division_kind(64, signed)),
        _ => None,
    }
}

/// The binary calls the routine at `called` where the source makes no call of it, on a path
/// where the source divides (`divides`, the kinds of `CExec::divides`): the source's `/` or
/// `%`, done by a routine, as on a core without a divide instruction (#131).  Ok where the
/// call was applied to the machine as that division; Err says why not.
///
/// Nothing here is taken from the routine's name (it may be libgcc's `__aeabi_uidiv`, a
/// wrapper of the program's that checks the divisor first, or anything at all): the code at
/// the address the call reaches is proved to meet the division contract (`qualify::divide`:
/// for every dividend and every divisor the contract covers, it returns the quotient in r0,
/// and the remainder in r1 where that is proved too, keeps what the procedure call standard
/// has a callee keep, and accesses no memory but its own frame).  So, given a divisor the
/// contract covers on this path (proved here, not assumed), the call does what the operator
/// does, and is applied as such (`model_runtime_call`): the comparison with the source goes on
/// as for a divide instruction.  Which contract is tried (the signedness of the source's
/// divisions) is only a choice: a routine proved to meet any of them computes it.
///
/// Where the quotient is proved and the remainder is not, r1 is left as any callee leaves
/// it (unknown), and a difference the function is then found to have is not claimed: it may
/// come from what the binary read there (`Job::partial_division`).
///
/// A 64-bit division of the source (`DIV_WIDE_*`) is tried against the 64-bit contract
/// (`div64`: the quotient in r1:r0 and the remainder in r3:r2 of r1:r0 by r3:r2 for every
/// divisor it covers, the callee-saved registers kept, no memory but the routine's frame),
/// proved of the code whatever its name, and applied as the run-time ABI's `__aeabi_uldivmod`
/// or `__aeabi_ldivmod` (the contract's meaning) where the divisor is covered on the path.
///
/// Where the code is not proved to divide (another routine, one the proof cannot follow, a
/// divisor that may be zero), nothing is known of what the
/// call computes: the result rests on an unproved routine, which `stray_division` reports as
/// INCONCLUSIVE naming it, and as a difference only where the routine is shown not to divide
/// (`qualify::refuted_division`: an input on which it returns something else).
fn division_call(
    ctx: &mut Ctx,
    job: &Job,
    m: &mut Machine,
    (called, name): (Option<u32>, &str),
    divides: u8,
    count: &mut usize,
) -> Result<(), String> {
    use crate::c::exec::{DIV_SIGNED, DIV_UNSIGNED, DIV_WIDE_SIGNED, DIV_WIDE_UNSIGNED};
    let Some(at) = call_target(job, called) else {
        return Err("a call through a pointer".into());
    };
    let deadline = ctx.deadline;
    let proved = |c, work| {
        let proof = job.env.dividers.lock().unwrap().entry((at, c)).or_default().clone();
        proof.get_or_prove(deadline, || qualified(job.image, at, &[c], work, deadline, None))
    };
    let mut why = String::from("no division contract covers the source's division");
    // A 64-bit division: the routine proved to meet the 64-bit contract (`div64`), the
    // dividend in r1:r0 and the divisor in r3:r2 as the run-time ABI passes them.
    for signed in [false, true] {
        if divides & if signed { DIV_WIDE_SIGNED } else { DIV_WIDE_UNSIGNED } == 0 {
            continue;
        }
        let c = qualify::Contract::Divide64 { signed };
        if let Err(e) = proved(c, DIVIDE64_WORK) {
            why = e;
            continue;
        }
        let n = ctx.tm.concat(m.regs[1], m.regs[0]);
        let d = ctx.tm.concat(m.regs[3], m.regs[2]);
        let zero = ctx.tm.konst(64, 0);
        let dz = ctx.tm.eq(d, zero);
        let mut ok = ctx.tm.not(dz);
        if signed {
            let (min, m1) = (ctx.tm.konst(64, 1 << 63), ctx.tm.konst(64, u64::MAX));
            let (a, b) = (ctx.tm.eq(n, min), ctx.tm.eq(d, m1));
            let both = ctx.tm.and(a, b);
            let fine = ctx.tm.not(both);
            ok = ctx.tm.and(ok, fine);
        }
        if !ctx.implied(ok) {
            return Err("a divisor the division contract does not cover may be given to it here".into());
        }
        // (The contract's meaning, by the name of the run-time ABI's routine that has it.)
        let meaning = if signed { "__aeabi_ldivmod" } else { "__aeabi_uldivmod" };
        let applied = model_runtime_call(ctx, m, meaning, count);
        debug_assert!(applied);
        return Ok(());
    }
    for signed in [false, true] {
        if divides & if signed { DIV_SIGNED } else { DIV_UNSIGNED } == 0 {
            continue;
        }
        let proved = |rem| proved(qualify::Contract::Divide { signed, rem }, DIVIDE_WORK);
        // For a named divmod entry prove both registers in one pass (#172).
        // Repeating the long division proof for r0 alone can use up the deadline.
        let divmod = qualify::contract(name) == Some(qualify::Contract::Divide { signed, rem: true });
        if let Err(e) = proved(divmod) {
            why = e;
            continue;
        }
        // The 32-bit contract includes signed overflow with a wrapping quotient.
        let zero = ctx.tm.konst(32, 0);
        let ok = ctx.tm.ne(m.regs[1], zero);
        if !ctx.implied(ok) {
            return Err("a divisor the division contract does not cover may be given to it here".into());
        }
        // (The contract's meaning, by the name of the run-time ABI's routine that has it: a
        // key of `model_runtime_call`'s table, never the name of the routine called.)
        let rem = divmod || proved(true).is_ok();
        if !rem {
            job.partial_division
                .borrow_mut()
                .get_or_insert_with(|| name.to_string());
        }
        let meaning = match (signed, rem) {
            (false, false) => "__aeabi_uidiv",
            (false, true) => "__aeabi_uidivmod",
            (true, false) => "__aeabi_idiv",
            (true, true) => "__aeabi_idivmod",
        };
        let applied = model_runtime_call(ctx, m, meaning, count);
        debug_assert!(applied);
        return Ok(());
    }
    Err(why)
}

/// The kinds of division (`CExec::divides`) a call of `name` the binary makes where the
/// source does not may stand for (see `stray_division`): none where the source itself calls
/// `name` on this path.  Such a call is the source's own call of that function, made out of
/// the place the source makes it (calls in another order, one call more or less, a
/// difference): the comparison of calls decides it as for any other function, and it is
/// never taken for a division.  (Only fewer calls are taken for divisions so: what is then
/// proved needs no division routine, and what is not stays unproved, as before such calls
/// were taken for divisions at all.  A compiler makes a division a call of its run-time
/// routine, which a C source does not call by name for its `/` and `%`.)
fn division_kinds(cx: &CExec, name: &str) -> u8 {
    if cx.events.iter().any(|e| e.name == name) {
        0
    } else {
        cx.divides
    }
}

/// `division_call` for a call (address, name) the source does not make here: true where it
/// was applied as the source's division; false where the source does not divide on this path
/// (the call is compared as any); INCONCLUSIVE where the routine is not proved to divide, a
/// MISMATCH where it is shown not to.
fn stray_division(
    ctx: &mut Ctx,
    job: &Job,
    m: &mut Machine,
    (called, name): (Option<u32>, &str),
    divides: u8,
    count: &mut usize,
) -> R<bool> {
    // (A jump back to the function's own entry is the function's own loop, not a routine it
    // divides with: compared as it was.)
    if divides == 0 || call_target(job, called).is_some_and(|a| a & !1 == job.entry & !1) {
        return Ok(false);
    }
    if crate::timing::deadline_reached(ctx.deadline) {
        return Err(Stop::Truncated("time limit".into()));
    }
    // A routine shown to compute something else is a call the source does not make, a
    // difference; that is asked first (a few runs, once for each routine), so that the proof
    // is attempted only of a routine that may divide.
    if let Some(shown) = division_refuted(job, called, divides) {
        return Err(Stop::Mismatch(
            format!("binary calls {name} where the source divides, and its code does not divide: {shown}"),
            None,
        ));
    }
    match division_call(ctx, job, m, (called, name), divides, count) {
        Ok(()) => Ok(true),
        Err(why) if why.contains("time limit") => Err(Stop::Truncated("time limit".into())),
        Err(why) => Err(Stop::Inconclusive(format!(
            "binary calls {name} where the source divides, and its code is not proved to divide: {why}"
        ))),
    }
}

/// Is the routine at `called` shown not to divide as the source does on this path (in any of
/// the kinds `divides`, see `qualify::refuted_division`)?  Says on what input.
fn division_refuted(job: &Job, called: Option<u32>, divides: u8) -> Option<String> {
    use crate::c::exec::{DIV_SIGNED, DIV_UNSIGNED, DIV_WIDE};
    let at = call_target(job, called)?;
    if divides & DIV_WIDE != 0 {
        return None;
    }
    let shown: Option<Vec<String>> = [(DIV_UNSIGNED, false), (DIV_SIGNED, true)]
        .iter()
        .filter(|(bit, _)| divides & bit != 0)
        .map(|&(_, signed)| {
            let once = job.env.refutes.lock().unwrap().entry((at, signed)).or_default().clone();
            once.get_or_init(|| qualify::refuted_division(job.image, at, signed))
                .clone()
        })
        .collect();
    shown.map(|s| s.join("; "))
}

pub(crate) fn model_runtime_call(ctx: &mut Ctx, m: &mut Machine, name: &str, count: &mut usize) -> bool {
    let r = m.regs;
    // Soft-float arithmetic, comparisons and conversions.
    if let Some(o) = crate::fp::runtime_call(&mut ctx.tm, name, [r[0], r[1], r[2], r[3]]) {
        *count += 1;
        match o {
            crate::fp::Outcome::Value(v) if ctx.tm.width(v) == 64 => {
                let (lo, hi) = (ctx.tm.extract(v, 0, 32), ctx.tm.extract(v, 32, 32));
                m.finish_call(ctx, 1000 + *count, Some(lo), Some(hi));
            }
            crate::fp::Outcome::Value(v) => m.finish_call(ctx, 1000 + *count, Some(v), None),
            crate::fp::Outcome::Flags { z, c } => {
                m.finish_call(ctx, 1000 + *count, Some(r[0]), Some(r[1]));
                m.regs[2] = r[2];
                m.regs[3] = r[3];
                m.set_zc(ctx, z, c);
            }
        }
        return true;
    }
    // Where the routine's result is not defined (a zero divisor: the library raises
    // __aeabi_idiv0 and returns what that returns; a zero operand of a bit count) the binary
    // gets a value nothing is known about.  When the source performs the same operation its
    // own no-undefined-behaviour condition excludes the case; when it does not, the binary is
    // not allowed to rely on what the routine happens to return.
    let undefined_at: Option<T> = {
        let tm = &mut ctx.tm;
        match name {
            "__aeabi_uidiv" | "__udivsi3" | "__aeabi_idiv" | "__divsi3" | "__umodsi3" | "__modsi3"
            | "__aeabi_uidivmod" | "__aeabi_idivmod" => Some(r[1]),
            "__aeabi_uldivmod" | "__aeabi_ldivmod" | "__udivdi3" | "__divdi3" | "__umoddi3" | "__moddi3" => {
                Some(tm.concat(r[3], r[2]))
            }
            "__clzsi2" | "__ctzsi2" => Some(r[0]),
            // (`__builtin_clzll`, `__builtin_ctzll`, the texts `library` proves the routines
            // against, are undefined for zero, so the routines are proved for every other
            // argument only.  Soundness: a call with zero therefore gets a value nothing is
            // known about, and no result rests on what the routine returns there.)
            "__clzdi2" | "__ctzdi2" => Some(tm.concat(r[1], r[0])),
            _ => None,
        }
    };
    let unknown: Option<(T, [T; 4])> = undefined_at.and_then(|v| {
        let zero = ctx.tm.konst(ctx.tm.width(v), 0);
        let z = ctx.tm.eq(v, zero);
        let nz = ctx.tm.not(z);
        if ctx.implied(nz) {
            // Excluded on this path (typically by the source's own division).
            return None;
        }
        // The same routine called with the same arguments returns the same thing, whatever it
        // is: the unknown is named after the argument terms, not after the call.
        let key = format!("{}.{}.{}.{}", r[0], r[1], r[2], r[3]);
        Some((
            z,
            std::array::from_fn(|i| ctx.named_sym(&format!("undefined.{name}.{key}.r{i}"), 32)),
        ))
    });
    let tm = &mut ctx.tm;
    let a64 = tm.concat(r[1], r[0]);
    let b64 = tm.concat(r[3], r[2]);
    let halves = |tm: &mut crate::term::Terms, v: T| (tm.extract(v, 0, 32), tm.extract(v, 32, 32));
    // Results for r0..r3; None leaves the register clobbered.
    let mut out: [Option<T>; 4] = [None; 4];
    match name {
        "__aeabi_uidiv" | "__udivsi3" => out[0] = Some(tm.udiv(r[0], r[1])),
        "__aeabi_idiv" | "__divsi3" => out[0] = Some(tm.sdiv(r[0], r[1])),
        "__umodsi3" => out[0] = Some(tm.urem(r[0], r[1])),
        "__modsi3" => out[0] = Some(tm.srem(r[0], r[1])),
        "__aeabi_uidivmod" => {
            out[0] = Some(tm.udiv(r[0], r[1]));
            out[1] = Some(tm.urem(r[0], r[1]));
        }
        "__aeabi_idivmod" => {
            out[0] = Some(tm.sdiv(r[0], r[1]));
            out[1] = Some(tm.srem(r[0], r[1]));
        }
        "__aeabi_uldivmod" | "__aeabi_ldivmod" => {
            let signed = name == "__aeabi_ldivmod";
            let q = if signed { tm.sdiv(a64, b64) } else { tm.udiv(a64, b64) };
            let rem = if signed { tm.srem(a64, b64) } else { tm.urem(a64, b64) };
            let (q0, q1) = halves(tm, q);
            let (r0, r1) = halves(tm, rem);
            out = [Some(q0), Some(q1), Some(r0), Some(r1)];
        }
        "__udivdi3" | "__divdi3" | "__umoddi3" | "__moddi3" | "__aeabi_lmul" | "__muldi3" => {
            let v = match name {
                "__udivdi3" => tm.udiv(a64, b64),
                "__divdi3" => tm.sdiv(a64, b64),
                "__umoddi3" => tm.urem(a64, b64),
                "__moddi3" => tm.srem(a64, b64),
                _ => crate::sym::mul64(tm, a64, b64),
            };
            let (lo, hi) = halves(tm, v);
            out[0] = Some(lo);
            out[1] = Some(hi);
        }
        "__aeabi_llsl" | "__aeabi_llsr" | "__aeabi_lasr" | "__ashldi3" | "__lshrdi3" | "__ashrdi3" => {
            let amt = tm.zext(r[2], 64);
            let v = match name {
                "__aeabi_llsl" | "__ashldi3" => tm.shl(a64, amt),
                "__aeabi_llsr" | "__lshrdi3" => tm.lshr(a64, amt),
                _ => tm.ashr(a64, amt),
            };
            let (lo, hi) = halves(tm, v);
            out[0] = Some(lo);
            out[1] = Some(hi);
        }
        "__aeabi_lcmp" | "__aeabi_ulcmp" => {
            let signed = name == "__aeabi_lcmp";
            let lt = if signed { tm.slt(a64, b64) } else { tm.ult(a64, b64) };
            let gt = if signed { tm.slt(b64, a64) } else { tm.ult(b64, a64) };
            let g = tm.zext(gt, 32);
            let m1 = tm.konst(32, 0xffff_ffff);
            out[0] = Some(tm.ite(lt, m1, g));
        }
        "__clzsi2" => out[0] = Some(tm.clz(r[0])),
        "__ctzsi2" => out[0] = Some(tm.ctz(r[0])),
        "__popcountsi2" => out[0] = Some(tm.popcount(r[0])),
        "__bswapsi2" => out[0] = Some(tm.bswap(r[0])),
        "__paritysi2" => {
            let b = tm.parity(r[0]);
            out[0] = Some(tm.zext(b, 32));
        }
        "__ffsdi2" => {
            let v = tm.concat(r[1], r[0]);
            out[0] = Some(crate::c::exec::ffs(tm, v));
        }
        "__clrsbsi2" => out[0] = Some(crate::c::exec::clrsb(tm, r[0])),
        "__clrsbdi2" => {
            let v = tm.concat(r[1], r[0]);
            out[0] = Some(crate::c::exec::clrsb(tm, v));
        }
        "__paritydi2" => {
            let v = tm.concat(r[1], r[0]);
            let b = tm.parity(v);
            out[0] = Some(tm.zext(b, 32));
        }
        "__ffssi2" => {
            let c = tm.ctz(r[0]);
            let c1 = tm.add_const(c, 1);
            let z = tm.konst(32, 0);
            let nz = tm.nonzero(r[0]);
            out[0] = Some(tm.ite(nz, c1, z));
        }
        "__clzdi2" | "__ctzdi2" | "__popcountdi2" => {
            let v = tm.concat(r[1], r[0]);
            let c = match name {
                "__clzdi2" => tm.clz(v),
                "__ctzdi2" => tm.ctz(v),
                _ => tm.popcount(v),
            };
            out[0] = Some(tm.trunc(c, 32));
        }
        _ => return false,
    }
    if let Some((z, fresh)) = unknown {
        for (o, f) in out.iter_mut().zip(fresh) {
            if let Some(v) = *o {
                *o = Some(tm.ite(z, f, v));
            }
        }
    }
    *count += 1;
    m.finish_call(ctx, 1000 + *count, out[0], out[1]);
    for (i, v) in out.iter().enumerate().take(4).skip(2) {
        if let Some(v) = *v {
            m.regs[i] = v;
        }
    }
    true
}

fn check_rust_panic(ctx: &mut Ctx, job: &Job, cx: &CExec, m: &Machine, k: usize) -> R<()> {
    check_caller_slots(ctx, job, m)?;
    let down = ctx.tm.sub(job.regs[13], m.regs[13]);
    let span = ctx.tm.konst(32, FRAME_SPAN.into());
    let in_frame = ctx.tm.ule(down, span);
    frame_rule(ctx, in_frame, || {
        "stack pointer outside the function's frame at Rust panic".into()
    })?;
    let ev = &cx.events[k];
    check_volatile(ctx, cx, m, usize::MAX)?;
    compare_world(
        ctx,
        job,
        &ev.writes,
        ev.epoch,
        &ev.exposed,
        m,
        "memory at Rust panic",
        &mut |ctx, c, b, what| prove_eq(ctx, c, b, what),
    )
}

/// Execute the linked panic path. Each transfer outside the current function
/// must enter another panic routine, so a returning handler cannot borrow a
/// subsequent loop in the caller. Only private stack writes are expected.
fn linked_rust_panic(ctx: &mut Ctx, job: &Job, m: &mut Machine, mut at: u32) -> R<()> {
    use crate::thumb::decode::{Op, decode};
    let image = job.image;
    let stores = m.mem.stores;
    let unknown = || Stop::Unsupported("linked Rust panic does not end in a known spin loop".into());
    let mut first = true;
    loop {
        // A resolved register jump could be a return. Require a direct
        // transfer to the exact symbol whose code we are about to run.
        let bytes = image
            .read(m.at, 4)
            .or_else(|| image.read(m.at, 2))
            .ok_or_else(unknown)?;
        let insn = decode(bytes, m.at, false).ok_or_else(unknown)?;
        if !matches!(insn.op, Op::Bl { target } | Op::B { target, .. } if target == at) {
            return Err(unknown());
        }
        let mut labels = image.symbols.iter().filter(|s| s.kind == SymKind::Func && s.addr == at);
        let s = labels.next().ok_or_else(unknown)?;
        if labels.next().is_some()
            || !code_at(image, at)
            || !m.plain_call()
            || m.indirect.is_some()
            || !(crate::rust::symbols::panic_import(&s.name)
                || (!first && crate::rust::symbols::panic_handler(&s.name)))
        {
            return Err(unknown());
        }
        first = false;
        let end = at.checked_add(s.size).ok_or_else(unknown)?;
        // LLVM can share straight-line instruction sequences between
        // assert_failed shims. Execute these as part of the current
        // routine, but require the exit itself to be in the panic code.
        let outlined = |s: &crate::image::Symbol| s.kind == SymKind::Func && s.name.starts_with("OUTLINED_FUNCTION_");
        let classify = |target| {
            if (at..end).contains(&target) || image.func_at(target).is_some_and(outlined) {
                Callee::Internal
            } else {
                Callee::External(String::new())
            }
        };
        let start = m.covered.len();
        m.follow_call(at);
        let exit = m.run(ctx, image, job.lr0, &classify)?;
        if m.mem.stores != stores
            || !(at..end).contains(&m.at)
            || m.covered[start..].iter().any(|&(pc, len)| {
                let inside = |s: &crate::image::Symbol| {
                    pc >= s.addr && u64::from(pc) + u64::from(len) <= u64::from(s.addr) + u64::from(s.size)
                };
                !inside(s) && !image.symbols.iter().any(|f| outlined(f) && inside(f))
            })
        {
            return Err(unknown());
        }
        match exit {
            Exit::Call { .. } => at = m.call_addr.take().ok_or_else(unknown)?,
            Exit::Hang if m.plain_state() => return Ok(()),
            Exit::Asm { name, .. } if name == "yield" && m.plain_state() => {
                return rust_panic_spin(image, m, end).ok_or_else(unknown);
            }
            _ => return Err(unknown()),
        }
    }
}

/// A spin_loop() hint can be unrolled. After the first YIELD require only
/// 16-bit YIELD or NOP instructions and an unconditional branch into them.
fn rust_panic_spin(image: &Image, m: &mut Machine, end: u32) -> Option<()> {
    use crate::thumb::decode::{Cond, Op, decode};
    let mut pc = m.resume_pc();
    let first = m.at;
    if pc != first.checked_add(2)? || image.read_const(first, 2)? != [0x10, 0xbf] {
        return None;
    }
    let (_, limit) = image.code_span(first)?;
    for _ in 0..16 {
        let next = pc.checked_add(2)?;
        if next > end || u64::from(next) > limit {
            return None;
        }
        let bytes = image.read_const(pc, 2)?;
        m.covered.push((pc, 2));
        if !matches!(bytes, [0x10 | 0x00, 0xbf]) {
            return match decode(bytes, pc, false)?.op {
                Op::B { cond: Cond::Al, target } if (first..=pc).contains(&target) => Some(()),
                _ => None,
            };
        }
        pc = next;
    }
    None
}

/// The machine code must have made exactly the volatile accesses the source makes before its
/// event number `k` (all of them when the path ends).
///
/// An access of the binary that `volatile_access` could not prove to be the source's next
/// one was taken for an access to other memory: where the source's access is then missing,
/// that is a difference only on an input where the addresses differ.  Such an input is asked
/// for again here, under everything the path now assumes: it is the counterexample.  Where
/// there is none (the path's later conditions make the addresses equal), or the prover gives
/// up, the binary may well have made the access, so nothing is concluded.  (Without this, a
/// binary that read the source's register through a pointer table the analysis did not see
/// the contents of was reported as omitting the read.)
fn check_volatile(ctx: &mut Ctx, cx: &CExec, m: &Machine, k: usize) -> R<()> {
    let due = cx.volatile.iter().filter(|a| a.event <= k).count();
    if m.vol_pos == due {
        return Ok(());
    }
    let a = &cx.volatile[m.vol_pos.min(due)];
    let what = if a.write { "write to" } else { "read of" };
    let at = ctx.tm.show(a.addr);
    if m.vol_pos > due {
        return Err(Stop::Mismatch(
            format!(
                "binary performs the {}-byte {what} the volatile object at {at} too early",
                a.size
            ),
            None,
        ));
    }
    let why = format!(
        "binary omits the source's {}-byte {what} the volatile object at {at}",
        a.size
    );
    let apart = m.apart_from(m.vol_pos);
    if apart.is_empty() {
        return Err(Stop::Mismatch(why, None));
    }
    // (A counterexample to "one of them is the source's access".)
    let mut some = ctx.tm.fals();
    for x in apart {
        let eq = ctx.tm.eq(x, a.addr);
        some = ctx.tm.or(some, eq);
    }
    match ctx.check(some) {
        Err(Some(env)) => Err(Stop::Mismatch(why, Some(env))),
        Ok(()) | Err(None) => Err(Stop::Inconclusive(format!(
            "{why}, unless an access to an address not proved to be another is it"
        ))),
    }
}

/// The value in r0 the binary's code for the function at `entry` returns on the given argument
/// registers, if it computes it from them alone: no call, no store outside its frame, no
/// load from memory it did not write.
fn machine_value(ctx: &mut Ctx, image: &Image, entry: u32, args: &[T], count: &std::cell::Cell<u32>) -> R<T> {
    let k = count.get();
    count.set(k + 1);
    let mut regs = [ctx.tm.konst(32, 0); 16];
    for (i, r) in regs.iter_mut().enumerate().take(13) {
        *r = match args.get(i) {
            Some(&a) => a,
            None => ctx.event_sym(&format!("clobmm{k}.r{i}"), 32),
        };
    }
    regs[13] = ctx.private_base(&format!("&mm{k}.sp#mm"));
    let lr = ctx.event_sym(&format!("clobmm{k}.lr"), 32);
    regs[14] = lr;
    let span = image.func_at(entry).map_or(2, |s| s.size.max(2));
    let classify = |addr: u32| {
        if addr >= entry && addr < entry + span {
            Callee::Internal
        } else {
            Callee::External(format!("{addr:#x}"))
        }
    };
    let mut m = Machine::new(ctx, entry, regs);
    m.set_core(ctx, image);
    // Nothing is passed in the floating-point registers (the arguments are integers): they
    // hold unknown values, not those the function itself was entered with.
    if !m.fp_absent() {
        for (i, f) in m.fregs.iter_mut().enumerate() {
            *f = ctx.event_sym(&format!("clobmm{k}.s{i}"), 32);
        }
    }
    m.sp0 = regs[13];
    let not_a_value = || cut_error("the binary's code for the function does more than compute a value");
    match m.run(ctx, image, lr, &classify)? {
        Exit::Return => {}
        _ => return Err(not_a_value()),
    }
    if !m.mem.world.is_empty() {
        return Err(not_a_value());
    }
    let r0 = m.regs[0];
    let mut seen = HashSet::new();
    let mut stack = vec![r0];
    while let Some(t) = stack.pop() {
        if !seen.insert(t) {
            continue;
        }
        if matches!(ctx.tm.node(t), crate::term::Node::Load(..)) || ctx.mentions_private(t) {
            return Err(not_a_value());
        }
        crate::bv::Prover::push_children(ctx.tm.node(t), &mut stack);
    }
    Ok(r0)
}

#[derive(Default)]
struct RtCandidates {
    slots: std::rc::Rc<[(u32, u8)]>,
    members: crate::c::exec::RtMembers,
}

/// Does the source of function `fid` (or of a function it calls that is followed rather than
/// compared as a call, to any depth) mention a function that may return twice?  And, if the
/// function mentions one itself, which of its own locals are candidates for the model of the
/// value at the second return (see `RtPath`): scalars of one, two or four bytes that are
/// volatile or assigned somewhere besides their declaration (a local that keeps the value of
/// its declaration has that value at the second return as at the first).  (A call compared as
/// a call runs the callee's activation to its end: a jump back into it afterwards is
/// undefined, so what it calls does not return twice into this function.)
fn rt_locals_of(p: &Program, fid: u32, opaque: &[bool]) -> (bool, RtCandidates) {
    use crate::c::ast::{EK, Expr, OpKind, Term};
    fn walk(e: &Expr, names: &mut Vec<u32>, assigned: &mut HashSet<u32>) {
        match &e.kind {
            EK::Func(id) => names.push(*id),
            EK::Assign(l, _) | EK::AssignOp(l, _, _) => {
                if let EK::Local(i) = l.kind {
                    assigned.insert(i);
                }
            }
            _ => {}
        }
        for c in e.children() {
            walk(c, names, assigned);
        }
    }
    let each = |f: u32, names: &mut Vec<u32>, assigned: &mut HashSet<u32>| {
        let Some(body) = &p.funcs[f as usize].body else { return };
        for b in &body.blocks {
            for op in &b.ops {
                match &op.kind {
                    OpKind::Eval(e) => walk(e, names, assigned),
                    OpKind::Init { items, .. } => items.iter().for_each(|i| walk(&i.1, names, assigned)),
                }
            }
            match &b.term {
                Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => walk(e, names, assigned),
                _ => {}
            }
        }
    };
    let twice = |f: u32| {
        let name = &*p.funcs[f as usize].name;
        crate::c::exec::RETURNS_TWICE.contains(&name) || p.returns_twice.contains(name)
    };
    let mut own_assigned = HashSet::new();
    let mut seen = HashSet::from([fid]);
    let mut work = vec![fid];
    let (mut any, mut own) = (false, false);
    while let Some(f) = work.pop() {
        let mut names = Vec::new();
        let mut assigned = HashSet::new();
        each(f, &mut names, &mut assigned);
        if f == fid {
            own_assigned = assigned;
        }
        for g in names {
            any |= twice(g);
            own |= f == fid && twice(g);
            if !opaque.get(g as usize).copied().unwrap_or(false) && seen.insert(g) {
                work.push(g);
            }
        }
    }
    if !own {
        return (any, RtCandidates::default());
    }
    let f = &p.funcs[fid as usize];
    let mut cands: Vec<(u32, u8)> = (f.locals.iter().enumerate())
        .filter_map(|(i, l)| {
            let size = p.size_of(l.ty)?;
            (p.is_scalar(l.ty)
                && matches!(size, 1 | 2 | 4)
                && (p.is_volatile(l.ty) || own_assigned.contains(&(i as u32))))
            .then_some((i as u32, size as u8))
        })
        .collect();
    let members = crate::c::exec::RtMembers::collect(p, f, &mut cands);
    (
        any,
        RtCandidates {
            slots: cands.into(),
            members,
        },
    )
}

/// Decide where the binary keeps the candidate locals at a call that may return twice (see
/// `RtPath`): paths are run until one reaches such a call made by the function itself, and
/// the frame cells holding the locals' values there are taken (`rt_find`).  Nothing is proved
/// by these paths.  A wrong choice costs a proof, never soundness: every call after such a
/// call must find each modelled local in its cell (`rt_check`).
fn rt_probe(ctx: &mut Ctx, job: &Job, pre: &[T]) {
    if !job.rt_fn || job.rt_cands.slots.is_empty() {
        return;
    }
    let saved = ctx.limits.max_depth;
    ctx.limits.max_depth = saved.min(12);
    ctx.decisions.clear();
    for _ in 0..64 {
        ctx.restart(pre);
        crate::explain::report::begin_path(pre.len());
        let ctl = SegCtl {
            probe: true,
            ..SegCtl::default()
        };
        let _ = run_seg(ctx, job, &ctl);
        if job.rt_map.borrow().is_some() || ctx.check_deadline().is_err() || !ctx.next_path() {
            break;
        }
    }
    ctx.decisions.clear();
    ctx.limits.max_depth = saved;
    job.rt_map.borrow_mut().get_or_insert_with(Vec::new);
    if std::env::var_os("CVERIF_DEBUG").is_some() {
        let f = &job.prog.funcs[job.fid as usize];
        let show = |list: &[(u32, u8)]| -> Vec<String> {
            (list.iter()).map(|&(i, _)| job.rt_cands.members.name(f, i)).collect()
        };
        let map: Vec<String> = (job.rt_map.borrow().iter().flatten())
            .map(|&(i, _, o)| format!("{} at {o}", job.rt_cands.members.name(f, i)))
            .collect();
        eprintln!(
            "returns twice: candidates {:?}, placed {:?}",
            show(&job.rt_cands.slots),
            map
        );
    }
    job.rt.borrow_mut().clear();
    job.rt_volatile.borrow_mut().clear();
}

/// A volatile local read after a call that may return twice and written before a later call,
/// whose value at the second return the path does not model: the value read there is the
/// one stored, not the one of the first return that the proof assumed.
fn rt_volatile_stale(acc: &[(Option<u32>, bool)]) -> bool {
    acc.iter()
        .any(|&(r, w)| !w && acc.iter().any(|&(x, w2)| w2 && (r.is_none() || x.is_none())))
}

fn run_path(ctx: &mut Ctx, job: &Job) -> R<PathResult> {
    run_seg(ctx, job, &SegCtl::default()).map(|e| e.res)
}

/// State both sides start a proof segment from, when that is not the function entry.
struct SegInit {
    prior: Vec<crate::c::exec::Prior>,
    /// The binary's accesses to its frame are recorded (`Machine::trace`): the start state
    /// has cells whose reads are checked (see `loops::stale_cell_read`).
    trace: bool,
    c_block: usize,
    c_mem: Mem,
    m_pc: u32,
    m_regs: [T; 16],
    m_fregs: [T; 32],
    m_mem: Mem,
    /// What else is known of the start state (see `loops::start_state`).
    also: Vec<T>,
    /// What else is known of it in the compilers' model of the language (`Ctx::model`).
    model: Vec<T>,
    /// Prefix of the symbols standing for unknown flags.
    tag: String,
    /// Locals of the source that external code can reach at the start, and where the binary
    /// keeps them.
    exposed: Vec<ExposedLocal>,
    /// Values of the start state that cannot be the address of any of those locals (see
    /// `loops::old_loc`).
    old: Vec<T>,
    /// Objects of dynamic size live at the start (see `loops::DynCut`).
    dyns: Vec<DynStart>,
    /// Calls of pure library functions whose values the source knows at the start (name,
    /// arguments, value: see `loops::PureFact`).
    pures: Vec<(String, Vec<T>, T)>,
    /// Those of them the binary knows too (see `loops::PureFact`).
    m_pures: Vec<(String, Vec<T>, T)>,
}

/// An object of dynamic size a segment starts with: the source's object, the address of the
/// binary's block for it, whether external code can reach it.  The contents of both are the
/// same unknown (`loops::start_state`).
#[derive(Clone, Debug)]
struct DynStart {
    obj: crate::c::exec::DynObj,
    at: T,
    exposed: bool,
}

/// A local object of the source whose address external code has seen, with the place the
/// binary gives it: `at` bytes from the stack pointer at function entry.
#[derive(Clone, Debug, PartialEq)]
struct ExposedLocal {
    base: T,
    at: i64,
    size: u32,
    align: u32,
    name: String,
}

/// What a proof segment is: where it starts and where it may end besides the function's return.
#[derive(Clone, Default)]
struct SegCtl<'s> {
    init: Option<&'s SegInit>,
    /// Branch conditions of the source known to hold at the start: (expression, truth value).
    /// (the activation whose locals they are of, see `loops::Cut::frames`)
    assume: Vec<(usize, &'s crate::c::ast::Expr, bool)>,
    c_cuts: &'s [usize],
    /// Call stacks of the cut points inside followed functions (`CExec::cut_chains`).
    chains: &'s [Vec<crate::c::exec::Site>],
    m_cuts: &'s [u32],
    /// Candidate addresses for copies of calls at the start of loop bodies.
    call_copies: Option<&'s std::collections::BTreeMap<usize, Vec<u32>>>,
    /// Cut addresses at which only arrivals by the instructions listed count (see
    /// `Machine::cut_from`).
    m_from: &'s [(u32, Vec<u32>)],
    /// Arrivals at cut points after which the source stops (0: never, the cut points are only watched).
    stop: usize,
    /// The same for the machine code.
    m_stop: usize,
    /// Exploration of a path prefix: the source stops at its `stop`-th arrival at this block
    /// alone, and the machine code at the first backward jump it takes once it has made all
    /// the source's calls (with `sample`: where it would do more than the source did, see
    /// there).  Nothing is proved by such a path; it only shows where to cut.
    prefix: Option<usize>,
    /// Targets of backward jumps at which such a path does not end.
    halt_avoid: &'s [u32],
    /// With the function's control flow: the path prefix ends at a backward jump to an
    /// instruction it has not visited only where the jump closes a cycle (see
    /// `Machine::halt_graph`).
    halt_graph: Option<std::sync::Arc<std::collections::BTreeMap<u32, Vec<u32>>>>,
    /// Such a path ends where the machine code arrives at its cut address, not at its first
    /// backward jump.
    to_cut: bool,
    /// The source may run on past the cut point at which it stopped when the machine code goes
    /// on to make a call the source has not made yet, or leaves the function: the segment then
    /// ends at the return of both sides (a remainder loop, after the unrolled loop is left).
    /// At most this many further arrivals at a cut point (a remainder is shorter than a round
    /// of the unrolled loop); 0: never.
    finish: usize,
    /// When the machine code arrives at its cut point, the source moves on to the first of its
    /// arrivals at which this condition holds (the iteration of the source that corresponds
    /// to the machine's is found by value, not by count: a remainder loop run first).
    sync: Option<&'s SyncKey<'s>>,
    /// Count how often each instruction of the machine code is executed.
    visits: bool,
    /// Blocks of loops without a cut point: the first the source arrives at twice is left in
    /// `Job::revisited`, whether the path ends well or not (see `loops::attempt`).
    revisit: &'s [usize],
    /// Blocks of loops given a cut point in the current round of an attempt: a path that
    /// arrives at one a second time stops there (`c::exec::PENDING`, see `loops::attempt`).
    pending: &'s [usize],
    /// The path only looks for where the binary keeps the source's locals at the first call
    /// that may return twice (see `rt_probe`), and stops there.
    probe: bool,
    /// A sample of a path prefix (`loops::joins`): the source stops at its `stop`-th arrival at
    /// a cut point, and the machine code where it would do more than the source did (an event
    /// beyond the source's, or a return).  Nothing is proved by such a path either.
    sample: bool,
    /// A sample directed to cut points of the source (`c::exec::Steer`).
    steer: Option<crate::c::exec::Steer>,
    /// Where the source leaves the function, no arrival of the binary at a cut address
    /// counts: the binary has to leave it as well (see `verify::loops`, "Copies of a loop
    /// head entered by jumps").
    pass_on_return: bool,
    /// Where the source stopped at one of these cut blocks, the binary's segment ends at the
    /// first block it enters once it has made the source's decisions of the segment, wherever
    /// that is (`Machine::dyn_end`), and nowhere else.  (Empty: every segment ends at the cut
    /// addresses.)
    dyn_copies: &'s [usize],
    /// The segments are those of an attempt where the binary's loop may go round without
    /// passing a cut address (see `verify::loops`, "One loop of the source, several of the
    /// binary"): where they end where the binary has made the source's decisions, a decision
    /// may also be made in other words (`Machine::need_known`).
    split: bool,
    /// Cut blocks at which the source stops only at its arrival there of the number given
    /// (with `stop` 1, see `CExec::cut_leads`); empty: `stop` alone says where.
    leads: &'s [(usize, usize)],
}

/// Condition on both states at a cut point (see `SegCtl::sync`); None if there is none.
type SyncKey<'s> = dyn Fn(&mut Ctx, &CExec, &Machine) -> Option<T> + 's;

/// Let the source, stopped at cut block `b`, run on until its `upto`-th arrival at a cut block
/// (counting all of them) or its return: (return value, halted, cut block).
fn c_resume(ctx: &mut Ctx, cx: &mut CExec, b: usize, upto: usize) -> R<(Option<T>, bool, Option<usize>)> {
    use crate::c::exec::BodyEnd;
    cx.cut_stop = upto;
    cx.cut_leads.clear();
    match cx.resume(ctx, b) {
        Ok(BodyEnd::Ret(r)) => Ok((r, false, None)),
        Ok(BodyEnd::Cut(b)) => Ok((None, false, Some(b))),
        Ok(BodyEnd::Join) => Err(Stop::Unsupported("a merged region across a loop head".into())),
        Err(Stop::Halt) => Ok((None, true, None)),
        Err(e) => Err(e),
    }
}

struct SegEnd<'a> {
    res: PathResult,
    /// Both sides stopped at cut points: (source block, machine address).
    cut: Option<(usize, u32)>,
    cx: CExec<'a>,
    m: Machine,
    /// Where the binary keeps the locals external code can reach: (object, offset from the
    /// entry stack pointer, size).
    bound: Vec<(T, i64, u32)>,
    /// Where the binary keeps the objects of dynamic size that were bound: (object, address
    /// in the binary's frame, size).
    bound_dyn: Vec<(T, T, T)>,
    /// Calls that may have returned a second time before the path arrived at a loop head.
    rt_readers: Vec<RtReader>,
}

/// `c_resume` while the binary has made the source's first `k` events and `v` volatile
/// accesses: the conditions the source records from here on are held back as at the start
/// (see `hold_ub`).  A source that runs into undefined behaviour on the way ends there, its
/// last condition false (see `run_seg_body`): the binary must still make the calls and
/// volatile accesses the source made before.
fn c_resume_held(
    ctx: &mut Ctx,
    job: &Job,
    cx: &mut CExec,
    b: usize,
    upto: usize,
    k: usize,
    v: usize,
) -> R<(Option<T>, bool, Option<usize>)> {
    let from = ctx.ub.len();
    let r = match c_resume(ctx, cx, b, upto) {
        Err(Stop::Undefined) => {
            let never = ctx.tm.fals();
            ctx.ub.push(never);
            Ok((None, false, None))
        }
        r => r,
    };
    hold_ub(ctx, job, cx, from, k, v)?;
    r
}

/// Hold back the source's conditions of definedness from position `from` of `Ctx::ub` on
/// that it recorded after an event or volatile access the binary has not made yet (the
/// binary has made the first `k` events and `v` volatile accesses): see `Ctx::ub_held`.
///
/// A call the binary may leave out (`skippable`: a pure function of a hosted program's C
/// library, which writes nothing, does not fail to return, cannot return twice and is no
/// `asm`) is no point where the program may stop: the C standard defines it to return, with
/// a result, and its own undefined behaviour (a string without a terminator) is at the call.
/// So what the source must not do after such a call holds from the last event before it
/// that is such a point: each such call is given the length of `ub` of the event after it
/// (none: never reached), so that a condition counts only the events before it that may
/// stop.  (The lengths stay in order, the events counted for a condition stay the first
/// ones, as `Ctx::ub_hold` takes them.)  Without this, a binary that leaves the call out
/// never gets past it: GCC computes `memcmp(p, "TRZC", 4) != 0` inline and reads `a[3]`
/// where the source does so after a `strncmp` whose result it no longer needs, and was
/// compared as if the standard's facts of the result and the alignment of `a` did not hold.
fn hold_ub(ctx: &mut Ctx, job: &Job, cx: &CExec, from: usize, k: usize, v: usize) -> R<()> {
    let mut events: Vec<usize> = cx.events.iter().map(|e| e.ub_len).collect();
    let mut next = usize::MAX;
    for (n, e) in events.iter_mut().zip(&cx.events).rev() {
        if skippable(job, e) {
            *n = next;
        } else {
            next = *n;
        }
    }
    let vols: Vec<usize> = cx.volatile.iter().map(|a| a.ub_len).collect();
    ctx.ub_hold(from, &events, &vols, k, v)
}

fn cut_error(what: &str) -> Stop {
    Stop::Unsupported(format!("loop proof: {what}"))
}

fn run_seg<'a>(ctx: &mut Ctx, job: &Job<'a>, ctl: &SegCtl) -> R<SegEnd<'a>> {
    // (Conditions a segment that stopped short left held belong to that segment's
    // conditions, which the caller may since have replaced: they are not put back.)
    ctx.ub_held.clear();
    ctx.ub_delayed = false;
    let r = run_seg_body(ctx, job, ctl);
    // A path the binary could not be followed on, on which conditions of the source were
    // held back for a while (see `Ctx::ub_held`): the binary's branches were taken without
    // them, so it may have gone where no input the source defines takes it, which those
    // conditions would have ruled out at the branch.  Such a path is dropped, as one
    // ruled out at its branch is: no input takes it under what holds where it stopped
    // (and that is all the source's conditions recorded before the binary's last event or
    // volatile access). A call mismatch without a witness can have the same cause.
    // In particular, a source dereference after a call can rule out the path on
    // which the two sides would make different calls next. Check only the facts
    // released so far, before restoring any conditions held past that next call.
    let r = match r {
        Err(e @ (Stop::Unsupported(_) | Stop::Mismatch(_, None))) if ctx.ub_delayed => {
            let never = ctx.tm.fals();
            match ctx.check(never) {
                Ok(()) => Err(Stop::Undefined),
                _ => Err(e),
            }
        }
        r => r,
    };
    // A segment that ended well has had every condition of the source given back (the
    // binary made all its events and volatile accesses); one that stopped short keeps
    // those it had not reached held, so that a difference found on it is asked about
    // (`verify_attempt`) with what held where the binary was.  (`Ctx::restart` drops them.)
    if r.is_ok() {
        ctx.ub_restore();
    }
    // Under a proof by induction of a modular attempt: a path from the function's entry on
    // which the binary calls a function where the source calls another one, and which some
    // input takes.  It is a path of the function as it is (a segment from the entry runs
    // both sides as the exploration path by path does, until a cut point), and the two
    // sides differ on it: no proof by induction of the attempt can be had, and the
    // exploration path by path that follows a failed one meets such a path and names the
    // callee to follow.  The induction is abandoned at once (`Ctx::abandon`) instead of
    // running to the end of its budget.  This only ends a search early: no verdict is
    // concluded from the path, and the attempt goes on as after any failed induction.
    // (Only a source that is calling: one stopped at a cut point while the binary calls
    // is the cut's doing, not the function's.)
    // This includes calls through pointers. When the compiler has inlined
    // the one possible target on this path, follow that function too.
    if job.watch.get()
        && ctl.init.is_none()
        && let Err(Stop::Mismatch(why, model)) = &r
        && ((why.starts_with("binary calls ") && why.contains(" where the source is calling "))
            || why.starts_with("target of call #"))
        && job.culprit(ctx).is_some()
    {
        let feasible = model.is_some() || {
            let never = ctx.tm.fals();
            matches!(ctx.check(never), Err(Some(_)))
        };
        if feasible && let Some(c) = job.culprit(ctx) {
            job.found.set(Some((c, why.clone())));
            ctx.abandon = true;
        }
    }
    r
}

fn run_seg_body<'a>(ctx: &mut Ctx, job: &Job<'a>, ctl: &SegCtl) -> R<SegEnd<'a>> {
    use crate::c::exec::BodyEnd;
    let p = job.prog;
    let f = &p.funcs[job.fid as usize];
    let stop = if ctl.stop == 0 { usize::MAX } else { ctl.stop };
    let m_stop = if ctl.m_stop == 0 { usize::MAX } else { ctl.m_stop };
    // --- source side ---
    let mut cx = CExec::new(job.env);
    cx.return_address = Some(job.lr0);
    if p.register_inputs.contains(&job.fid) {
        cx.register_inputs = Some(std::array::from_fn(|i| job.regs[i + 4]));
    }
    cx.search_split = job.ct.is_none();
    cx.opaque = job.opaque.clone();
    cx.entered_past = job.entered_past.clone();
    cx.inline_at = job.inline_at;
    cx.modular = job.calls != CallMode::Follow;
    // (Where a followed function may end in the stack protector's check: see `protector_abort`.)
    cx.note_returns = ctx.stack_guard.is_some();
    *job.trace.borrow_mut() = (Vec::new(), 0);
    job.swapped.set(None);
    job.stray.set(None);
    job.cut_miss.set((None, None));
    job.targets.borrow_mut().clear();
    if job.self_model {
        let (image, entry, count) = (job.image, job.entry, std::cell::Cell::new(0u32));
        cx.machine_model = Some((
            job.fid,
            std::rc::Rc::new(move |ctx: &mut Ctx, args: &[T]| machine_value(ctx, image, entry, args, &count)),
        ));
    }
    cx.cut_blocks = ctl.c_cuts.to_vec();
    cx.cut_points = ctl.c_cuts.iter().any(|&c| crate::c::exec::point_parts(c).1 > 0);
    cx.cut_chains = ctl.chains.to_vec();
    cx.cut_stop = stop;
    cx.cut_leads = ctl.leads.to_vec();
    if let Some(ct) = &job.ct {
        // (Whatever the last path or segment ended in.)
        ct.borrow_mut().begin_path();
        if ctl.init.is_none() {
            ct.borrow_mut().begin_entry(ctx);
        }
    }
    cx.cut_only = ctl.prefix;
    cx.revisit_watch = ctl.revisit.to_vec();
    cx.pending_stop = ctl.pending.to_vec();
    cx.steer = ctl.steer.clone();
    // (The points where the order of evaluation is open are told apart by where the
    // segment starts, see `Ctx::order_point`.)
    ctx.order_scope = ctl
        .init
        .map_or(0, |i| 1 + ((i.c_block as u64) << 32 | u64::from(i.m_pc)));
    let rt_map: RtMap = job.rt_map.borrow().clone().unwrap_or_default();
    if job.rt_fn {
        cx.rt_cands = job.rt_cands.slots.clone();
        cx.rt_members = job.rt_cands.members.clone();
        cx.rt_model = rt_map.iter().map(|x| (x.0, x.1)).collect();
        cx.rt_watch_all = ctl.init.is_some();
        cx.rt_probe = ctl.probe;
    }
    // (the path condition at the start of the segment, before the source's decisions in it)
    let mut seg_known = ctx.pc.len();
    let c_end = match ctl.init {
        None => {
            for (base, words) in &job.struct_args {
                for (i, &w) in words.iter().enumerate() {
                    let a = ctx.tm.add_const(*base, 4 * i as u64);
                    ctx.mem_write(&mut cx.mem, a, 4, w);
                }
            }
            cx.run_segment(ctx, job.fid, Some(&job.args), 0, &[])
        }
        Some(init) => {
            ctx.pc.extend_from_slice(&init.also);
            // Every arrival at the cut already checked these places. Bind before
            // running the source so its branches use the same addresses.
            for e in &init.exposed {
                let sp0 = job.regs[13];
                let bb = ctx.tm.add_const(sp0, e.at as u64);
                let name = e.name.trim_start_matches('&');
                aligned(ctx, bb, e.align, name, "loop head")?;
                can_bind(ctx, e.base, bb, name, "loop head")?;
                let same = ctx.tm.eq(e.base, bb);
                ctx.pc.push(same);
                ctx.bound.insert(e.base);
                ctx.bound.insert(sp0);
            }
            seg_known = ctx.pc.len();
            for &f in &init.model {
                ctx.assume_model(f)?;
            }
            cx.mem = init.c_mem.clone();
            let dyn_out = init.dyns.iter().filter(|d| d.exposed).map(|d| d.obj.base);
            cx.set_escaped(init.exposed.iter().map(|e| e.base).chain(dyn_out).collect());
            cx.set_start_dyns(init.dyns.iter().map(|d| d.obj.clone()).collect());
            cx.prior.clone_from(&init.prior);
            for (name, args, r) in &init.pures {
                cx.carry_pure(name, args.clone(), *r);
            }
            cx.run_segment(ctx, job.fid, None, init.c_block, &ctl.assume)
        }
    };
    job.revisited.set(cx.revisited);
    if let Some(ct) = &job.ct {
        ct.borrow_mut().declassify(ctx, &cx.declassified);
    }
    job.copy_miss.set(None);
    // (the branch decisions made when the source stopped at a cut point)
    let mut stop_pos = 0;
    let (mut ret, mut halted, mut c_cut) = match c_end {
        Ok(BodyEnd::Ret(r)) => (r, false, None),
        Ok(BodyEnd::Cut(b)) => (None, false, Some(b)),
        Ok(BodyEnd::Join) => unreachable!("a segment does not end inside a merged region"),
        Err(Stop::Halt) => (None, true, None),
        // The source's path ends in undefined behaviour after it made calls or volatile
        // accesses: what it did up to the last of them is defined (see `Ctx::ub_held`), and
        // the binary must do the same up to there.  The path's conditions of definedness end
        // with one that is false, held back until the binary has made all of them; then
        // the path is dropped as before.  (A path of a sample or a prefix proves nothing and
        // is dropped at once, as before.)
        Err(Stop::Undefined)
            if !ctl.sample && ctl.prefix.is_none() && (!cx.events.is_empty() || !cx.volatile.is_empty()) =>
        {
            let never = ctx.tm.fals();
            ctx.ub.push(never);
            (None, false, None)
        }
        Err(e) => return Err(e),
    };
    crate::explain::report::note_source(&cx, ret, halted);
    if job.calls != CallMode::Follow {
        *job.targets.borrow_mut() = cx.indirect.clone();
        // Note a dependency on an optional call or a particular copy of a function when
        // the binary's call is matched.
        job.used.borrow_mut().extend(
            (cx.events.iter())
                .filter(|ev| !ev.can_elide)
                .filter_map(|ev| job.opaque_names.get(ev.name.as_str()).copied())
                .filter(|f| !job.env.copies.values().any(|c| c == f)),
        );
        job.trace.borrow_mut().0 = (cx.events.iter())
            .map(|ev| job.opaque_names.get(ev.name.as_str()).copied())
            .collect();
    }
    // Arrivals of the source at cut points when it stopped.
    let stopped_at = cx.cut_snaps.len();
    // (The source's path condition ends here: see `bind_at_parting`.)
    let src_pc = ctx.pc.len();
    // The binary starts before the source's first event and volatile access: what the
    // source must not do after either does not hold for it yet (see `Ctx::ub_held`).
    hold_ub(ctx, job, &cx, 0, 0, 0)?;
    // --- binary side ---
    // Thumbv6-M can keep a local call-and-return wrapper around
    // compiler_builtins' memory routines, where Thumbv7-M uses a tail
    // jump. For short, directly modeled copies and moves, execute the
    // actual instructions, including copies via a temporary on the
    // stack during a rotation. Keep source events matched to contracts.
    let no_events = cx.events.is_empty();
    let direct_copy = |s: &crate::image::Symbol| {
        no_events
            && !s.global
            && (matches!(
                s.name.as_str(),
                "__aeabi_memmove"
                    | "__aeabi_memmove4"
                    | "__aeabi_memmove8"
                    | "__aeabi_memcpy"
                    | "__aeabi_memcpy4"
                    | "__aeabi_memcpy8"
            ) || crate::rust::symbols::compiler_memcpy(&s.name))
    };
    let classify = |addr: u32| -> Callee {
        // (A call to a linker stub is a call to where the stub goes.)
        let addr = job.env.veneers.get(&addr).copied().unwrap_or(addr);
        if let Some(name) = job.image.externals.get(&addr) {
            return Callee::External(name.clone());
        }
        if job.env.follow_code {
            return Callee::Internal;
        }
        // A switch dispatcher whose code is at the call's target: followed as code (see
        // `is_followed_switch_helper`), wherever that code comes from (libgcc's archive, or the
        // program's own definition, in C, a naked function or assembly, verified on its own
        // against its source).  Before the program's functions compared as calls: the table
        // after the call is no return address, so the call cannot be compared as one.
        if switch_helper_at(job, addr) {
            return Callee::Internal;
        }
        // (Also at any further address the image has that function's code under its name:
        // the call is the one the source makes whichever copy it reaches.)
        if let Some(&fid) = (job.env.addr_to_func.get(&addr)).or_else(|| job.env.copies.get(&addr))
            && job.opaque[fid as usize]
        {
            return Callee::External(p.funcs[fid as usize].name.to_string());
        }
        // A piece of a function compared as a call (`f.part.0`, `f.cold`, see `Code`), which
        // a caller calls where it made the test `f` makes at its entry: the call is that of `f`
        // where the test at `f`'s entry leads to it (`Machine::jump` decides that, from the
        // machine's state: the name only says which entry to try).  Not in `f`'s own proof,
        // where the jump from its entry to its piece is the code being verified: taking it
        // for a call of `f` would assume what is being proved.
        if let Some(s) = job.image.func_at(addr)
            && s.addr & !1 == addr
            && s.name.split('.').skip(1).any(|w| w == "part" || w == "cold")
        {
            let base = base_name(&s.name);
            let mut owners = (0..p.funcs.len()).filter(|&f| *p.funcs[f].name == *base && p.funcs[f].body.is_some());
            if let (Some(f), None) = (owners.next(), owners.next())
                && f as u32 != job.fid
                && job.opaque[f]
                && !job.env.clones.contains_key(&(f as u32))
                && let Some(entry) = job.env.func_addr[f]
                && job.env.addr_to_func.get(&(entry & !1)) == Some(&(f as u32))
            {
                return Callee::Piece {
                    name: p.funcs[f].name.to_string(),
                    entry: entry & !1,
                };
            }
        }
        match job.image.func_at(addr) {
            Some(s) => {
                let has_body = p
                    .funcs
                    .iter()
                    .any(|f| f.body.is_some() && !f.opaque && *f.name == *base_name(&s.name))
                    // (The first symbol at the address may be another name of that code.)
                    || (job.env.addr_to_func.get(&addr).or_else(|| job.env.copies.get(&addr)))
                        .is_some_and(|&f| p.funcs[f as usize].body.is_some() && !p.funcs[f as usize].opaque);
                // Code the compiler factored out of several functions (machine outliner) has
                // no counterpart in the source: follow it like any other part of the caller.
                // The same goes for code that discovery found and nothing names.
                if job.calls != CallMode::Follow
                    && crate::discover::is_anonymous(&s.name)
                    && UNIFIED.with(|u| u.borrow().is_some())
                {
                    // Discovery: which function of the source this is, is what is being found out.
                    return Callee::External(format!("?{addr:08x}"));
                }
                if has_body
                    || s.name.starts_with("OUTLINED_FUNCTION_")
                    || (p.rust.contains_key(&job.fid)
                        && s.addr & !1 == addr
                        && code_at(job.image, addr)
                        && (crate::rust::symbols::follow_code(&s.name) || direct_copy(s)))
                    || crate::discover::is_anonymous(&s.name)
                    || (s.addr & !1 == addr && is_nested_out_of_line(p, &s.name))
                {
                    Callee::Internal
                } else {
                    Callee::External(s.name.clone())
                }
            }
            None => Callee::Internal,
        }
    };
    let mut m = match ctl.init {
        None => {
            let mut m = Machine::new(ctx, job.entry, job.regs);
            m.blocks = job.blocks.clone();
            for &(off, v) in &job.stack_args {
                let a = ctx.tm.add_const(job.regs[13], off as u64);
                ctx.mem_write(&mut m.mem, a, 4, v);
            }
            for &(arg, len) in &job.copy_slots {
                let (base, words) = &job.struct_args[arg];
                for (i, &word) in words.iter().enumerate() {
                    let off = i as u32 * 4;
                    let bytes = (len - off).min(4) as u8;
                    let addr = ctx.tm.add_const(*base, u64::from(off));
                    let value = ctx.tm.trunc(word, bytes * 8);
                    ctx.mem_write(&mut m.mem, addr, bytes, value);
                }
            }
            m
        }
        Some(init) => {
            let mut m = Machine::new(ctx, init.m_pc, init.m_regs);
            m.set_core(ctx, job.image);
            if !m.fp_absent() {
                m.fregs = init.m_fregs;
            }
            m.blocks = job.blocks.clone();
            m.mem = init.m_mem.clone();
            // The frame is measured from the stack pointer at function entry, not from the
            // one at the loop head this path starts at.
            m.sp0 = job.regs[13];
            m.havoc_flags(ctx, &init.tag);
            m.at_start = true;
            m
        }
    };
    m.set_core(ctx, job.image);
    m.sampling = ctl.sample || ctx.no_compare;
    if let Some(a) = job.acyclic.get() {
        m.acyclic = a.clone();
    }
    m.src_known = ctx.pc.len();
    // (the segment ends where the binary has made the source's decisions, see `dyn_copies`)
    let dyn_here = c_cut.is_some_and(|b| ctl.dyn_copies.contains(&b));
    m.cuts = if dyn_here || (ctl.pass_on_return && c_cut.is_none() && !halted) {
        Vec::new()
    } else if !ctl.dyn_copies.is_empty() {
        // (The addresses of the cut points of blocks whose segments end where the binary has
        // made the source's decisions are arrived at only so: where the source stopped at
        // another block, the binary passing one of them is no arrival.)
        (ctl.m_cuts.iter().zip(ctl.c_cuts))
            .filter(|(_, b)| !ctl.dyn_copies.contains(b))
            .map(|(&pc, _)| pc)
            .collect()
    } else {
        ctl.m_cuts.to_vec()
    };
    m.cut_from = ctl.m_from.to_vec();
    if dyn_here {
        m.need = cx.iter_lits.clone();
        if ctl.split {
            m.need_known = Some(seg_known);
        }
    }
    if ctl.visits || ctl.halt_graph.is_some() {
        m.visits = Some(HashMap::new());
    }
    m.cut_stop = m_stop;
    m.ct = job.ct.clone();
    if ctl.init.is_some_and(|i| i.trace) {
        m.trace = Some(Vec::new());
    }
    if job.rt_fn && ctl.init.is_some() {
        // (A call made in an earlier iteration may return a second time: see `record_rt`.)
        m.trace = Some(Vec::new());
    }
    if ctl.prefix.is_some() && !ctl.sample && !ctl.to_cut {
        m.halt_back = Some(cx.events.len() as u32);
        m.halt_avoid = ctl.halt_avoid.to_vec();
        m.halt_graph = ctl.halt_graph.clone();
    }
    m.targets = job.env.targets.iter().map(|t| t.0).collect();
    m.known_indirect = cx.indirect.iter().map(|t| t.1).collect();
    m.modular = job.calls != CallMode::Follow;
    m.vol = cx.volatile.clone();
    m.mmio = job.mmio.to_vec();
    m.plain = cx.plain_accesses(ctx);
    m.plain_terms = cx.plain_terms();
    m.stack_top = job.frame_top();
    let mut k = 0usize;
    let mut helper_calls = 0usize;
    // Of those, calls taken as the value of an earlier pure library call (see `pure_repeat`).
    let mut pure_repeats = 0usize;
    // Calls of the C library's pure functions the binary made, as matched with the source's
    // (see `pure_repeat`).
    let mut pure_seen: Vec<PureSeen> = Vec::new();
    // A step starts with the values of pure calls its relation gives (see `loops::PureFact`):
    // a call the binary makes with the same arguments over the same memory, before any other
    // routine, returns that value, as one it made itself (see `pure_repeat`).
    if let Some(init) = ctl.init {
        for (name, args, r) in &init.m_pures {
            pure_seen.push(PureSeen {
                name: name.clone(),
                args: args.clone(),
                ret: *r,
                next: 0,
                helpers: 0,
                stores: m.mem.stores,
                private: m.mem.private_stores.clone(),
            });
        }
    }
    // The source's memory calls (`CExec::inline_mem`) the binary's calls were taken for.
    let mut inline_taken: Vec<usize> = Vec::new();
    let mut esc = Escapes::default();
    if let Some(init) = ctl.init {
        // The segment starts with these locals already visible to external code, at the
        // places the relation of the cut point gives them.  The source's object and the
        // binary's stack slot are the same memory, as after the call that first exposed one.
        for e in &init.exposed {
            let sp0 = job.regs[13];
            let bb = ctx.tm.add_const(sp0, e.at as u64);
            job.note_place(&e.name, e.at, "loop head")?;
            esc.map.insert(e.base, (bb, e.at, e.size));
            m.mem.exposed.push(Exposed {
                base: bb,
                size: e.size,
                dyn_size: None,
                since: 0,
                since_event: 0,
                alias: Some(e.base),
                old: init.old.clone(),
            });
        }
        // The objects of dynamic size live at the start are bound to the blocks the relation
        // gives them, as the arrivals were (see `loops::arrive`).
        for d in &init.dyns {
            let sp0 = job.regs[13];
            let (base, size, at) = (d.obj.base, d.obj.size, d.at);
            let name = d.obj.name.trim_start_matches('&');
            let max = ctx.tm.konst(32, crate::c::exec::MAX_DYN as u64);
            let fits = ctx.tm.ule(size, max);
            ctx.pc.push(fits);
            aligned(ctx, at, d.obj.align, name, "loop head")?;
            esc.dynamic.insert(base, (at, size));
            can_bind(ctx, base, at, name, "loop head")?;
            let same = ctx.tm.eq(base, at);
            ctx.pc.push(same);
            ctx.bound.insert(base);
            ctx.bound.insert(sp0);
            if d.exposed {
                m.mem.exposed.push(Exposed {
                    base: at,
                    size: 0,
                    dyn_size: Some(size),
                    since: 0,
                    since_event: 0,
                    alias: None,
                    old: Vec::new(),
                });
            }
        }
    }
    // Calls that may return twice made so far: (return address, position in the machine's
    // trace of stack accesses, callee, the symbol standing for the value returned).
    let mut rt_sites: Vec<RtSite> = Vec::new();
    // The binary's copies of the locals the outside world can reach after an event.
    let exposed_in_binary = |esc: &Escapes, ev: &Event| -> Vec<Exposed> {
        ev.exposed
            .iter()
            .filter_map(|e| {
                if let Some(&(bb, size)) = esc.dynamic.get(&e.base) {
                    return Some(Exposed {
                        base: bb,
                        size: 0,
                        dyn_size: Some(size),
                        since: e.since,
                        since_event: e.since_event,
                        alias: None,
                        old: Vec::new(),
                    });
                }
                esc.map.get(&e.base).map(|&(bb, _, size)| Exposed {
                    base: bb,
                    size,
                    dyn_size: None,
                    since: e.since,
                    since_event: e.since_event,
                    alias: Some(e.base),
                    old: e.old.clone(),
                })
            })
            .collect()
    };
    loop {
        job.trace.borrow_mut().1 = k;
        m.nev = k as u32;
        // (What the source must not do once the binary has made its events and volatile
        // accesses so far: see `Ctx::ub_held`.)
        if ctx.ub_release(k, m.vol_pos) {
            return Err(Stop::Undefined);
        }
        if cx.fell_off && k == cx.events.len() {
            // The source ran off the end of a naked function: the binary has done all the
            // source did, and what either does next is not defined.
            compare_world(
                ctx,
                job,
                &cx.mem.world,
                cx.mem.epoch,
                &cx.mem.exposed,
                &m,
                "memory where the naked function ends",
                &mut |ctx, c, b, what| prove_eq(ctx, c, b, what),
            )?;
            break;
        }
        // (Where the source stopped at a cut point: the binary's first backward jump once it
        // has made the source's calls, a copy of the loop head if it never arrives at the
        // cut address, see `loops::Lazy`.)
        if c_cut.is_some() && k == cx.events.len() && m.watch_back.is_none() {
            m.watch_back = Some(k as u32);
            m.watch_cond = cx.last_br.and(cx.last_cond);
            m.watch_also = cx.iter_conds.clone();
            m.dyn_end = dyn_here;
            stop_pos = ctx.pos;
        }
        m.match_pc = cx
            .events
            .get(k)
            .is_some_and(|ev| ev.asm.is_some() && ev.name.strip_prefix("asm:") == Some(MOV_PC));
        let run = m.run(ctx, job.image, job.lr0, &classify);
        if let Some(block) = c_cut
            && (m.first_back.is_some() || m.cond_hit.is_some())
        {
            job.copy_miss.set(Some(CopyMiss {
                block,
                at: stop_pos,
                call: None,
                back: m.first_back.map(|pc| (pc, m.first_back_pos, m.first_back_from)),
                test: m.cond_hit.map(|(via, pc, at)| (pc, at, via)),
                went_round: m.round_after_hit == (true, true),
            }));
        }
        let exit = match run {
            // (A sample whose machine code wanders off once the source has stopped: what it
            // showed up to the source's last event is what counts.)
            Err(Stop::Truncated(_)) if ctl.sample && c_cut.is_some() && ctx.check_deadline().is_ok() => {
                let res = path_result(ctx, &cx, &m);
                return Ok(SegEnd {
                    res,
                    cut: None,
                    cx,
                    m,
                    bound: esc.map.iter().map(|(b, v)| (*b, v.1, v.2)).collect(),
                    bound_dyn: esc.dynamic.iter().map(|(b, v)| (*b, v.0, v.1)).collect(),
                    rt_readers: Vec::new(),
                });
            }
            r => r?,
        };
        if ctl.sample
            && c_cut.is_some()
            && k == cx.events.len()
            && matches!(
                exit,
                Exit::Call { .. } | Exit::Asm { .. } | Exit::Return | Exit::Trap | Exit::Hang
            )
        {
            let res = path_result(ctx, &cx, &m);
            return Ok(SegEnd {
                res,
                cut: None,
                cx,
                m,
                bound: esc.map.iter().map(|(b, v)| (*b, v.1, v.2)).collect(),
                bound_dyn: esc.dynamic.iter().map(|(b, v)| (*b, v.0, v.1)).collect(),
                rt_readers: Vec::new(),
            });
        }
        match exit {
            Exit::Asm { name, arg, out } => {
                // A barrier is matched with the source's next event if that is one and the
                // binary has made the volatile accesses the source makes before it (before
                // the write of a compare-and-exchange, also where it has yet to make the
                // read: see `c::exec::FLEXIBLE_FENCE`).  Any other barrier is one the source
                // does not ask for: it changes nothing a single thread sees, and is passed
                // over.
                let mut early_read = false;
                if name == "dmb" {
                    let due = cx.volatile.iter().filter(|a| a.event <= k).count();
                    let read_last = due > 0 && cx.volatile.get(due - 1).is_some_and(|a| !a.write && a.half == 0);
                    let fits = match cx.events.get(k).filter(|ev| ev.asm.is_some()) {
                        Some(ev) if ev.name == "asm:dmb" => m.vol_pos == due,
                        Some(ev) if ev.name == crate::c::exec::FLEXIBLE_FENCE => {
                            early_read = m.vol_pos + 1 == due && read_last;
                            m.vol_pos == due || early_read
                        }
                        _ => false,
                    };
                    if !fits {
                        continue;
                    }
                }
                // The acquire side of a load-acquire and the release side of a store-release
                // (ARMv8-M) likewise: matched with the source's barrier of that kind (an atomic
                // access's, see `c::exec`), else passed over.  Neither stands for a `dmb`.
                if name == "acquire" || name == "release" {
                    let due = cx.volatile.iter().filter(|a| a.event <= k).count();
                    let want = format!("asm:{name}");
                    let fits =
                        cx.events.get(k).is_some_and(|ev| ev.asm.is_some() && ev.name == want) && m.vol_pos == due;
                    if !fits {
                        continue;
                    }
                }
                m.note_read(0xffff);
                check_caller_slots(ctx, job, &m)?;
                let full = format!("asm:{name}");
                // (an `svc` event also names the registers its handler is given and returns)
                let Some(ev) = cx.events.get(k).filter(|ev| {
                    ev.asm.is_some()
                        && (svc_regs(&ev.name).0 == full
                            || (name == "dmb" && ev.name == crate::c::exec::FLEXIBLE_FENCE))
                }) else {
                    return Err(Stop::Mismatch(
                        match cx.events.get(k) {
                            Some(ev) => format!("binary executes `{name}` where the source is {}", doing(ev)),
                            None => format!("binary executes `{name}`, which the source does not do at this point"),
                        },
                        None,
                    ));
                };
                if !early_read {
                    check_volatile(ctx, &cx, &m, k)?;
                }
                let (_, svc_in, svc_out) = svc_regs(&ev.name);
                let arg = match arg {
                    None if !svc_in.is_empty() => {
                        if ev.args.len() != svc_in.len() {
                            return Err(Stop::Mismatch(
                                format!("binary executes `{name}` with different operands than the source"),
                                None,
                            ));
                        }
                        // As for call arguments, bind any local handed to the handler to
                        // its live stack slot before match_memory checks its contents.
                        // Only an event with a memory clobber records escaped objects.
                        esc.sp = Some(m.regs[13]);
                        for (&(want, _), &r) in ev.args.iter().zip(&svc_in) {
                            let what = format!("register r{r} handed to `{name}` (event #{})", k + 1);
                            unplaced_without_clobber(ctx, &cx, &esc, ev, want, &what)?;
                            match_value(ctx, job, &cx, &mut esc, ev, (want, m.regs[r as usize]), &what)?;
                        }
                        None
                    }
                    a => a,
                };
                let svc_args = !svc_in.is_empty();
                if let Some((_, vals)) = cx.rt_snaps.iter().find(|s| s.0 == k) {
                    rt_check(ctx, job, &m, &rt_map, vals, &format!("`{name}`"))?;
                }
                match (arg, ev.args.first()) {
                    _ if svc_args => {}
                    (Some(got), Some(&(want, _))) => {
                        let want = ctx.tm.resize(want, 32, false);
                        prove_eq(ctx, want, got, &format!("value written by `{name}` (event #{})", k + 1))?;
                    }
                    (None, None) => {}
                    _ => {
                        return Err(Stop::Mismatch(
                            format!("binary executes `{name}` with different operands than the source"),
                            None,
                        ));
                    }
                }
                if ev.asm == Some(true) {
                    // The statement clobbers memory: what was stored before it must be in
                    // place, and nothing read before it is known afterwards.
                    match_memory(ctx, job, &cx, &mut esc, &mut m, ev, k)?;
                    m.mem.world.clear();
                    m.mem.epoch = ev.epoch + 1;
                    m.mem.exposed = exposed_in_binary(&esc, ev);
                    after_escaped(ctx, &esc, &mut m, ev);
                }
                if let Some(rd) = out {
                    let Some((sym, _)) = ev.ret else {
                        return Err(Stop::Mismatch(
                            format!("binary executes `{name}` with different operands than the source"),
                            None,
                        ));
                    };
                    if name == MOV_PC {
                        // The source ran at a synthetic address. Bind its
                        // fresh result to this instruction's Thumb PC (+4),
                        // including bit 1, wherever this path reached it.
                        let same = ctx.tm.eq(sym, m.regs[rd as usize]);
                        ctx.pc.push(same);
                    } else {
                        m.regs[rd as usize] = ctx.tm.resize(sym, 32, false);
                    }
                }
                // What the handler of an `svc` hands back, the same unknowns as in the source.
                for (j, r) in svc_out.into_iter().enumerate() {
                    m.regs[r as usize] = ctx.event_sym(&format!("clob.asm{k}.out{j}"), 32);
                }
                k += 1;
                // (A block of assembly that does not come back: see `c::ast::AsmBlock`.)
                if ev.noreturn {
                    break;
                }
            }
            Exit::Call { name } => {
                // For a naked body made of calls, only handle the case
                // that passes the entry stack on unchanged (see
                // `naked_noreturn_calls`). In particular, the called
                // function receives the entry alignment.
                if f.opaque && p.naked.contains(&f.name) && m.regs[13] != job.regs[13] {
                    return Err(Stop::Unsupported(
                        "naked function changes the stack pointer before a call".into(),
                    ));
                }
                // Calls of pure library functions the binary leaves out (see `skip_pure`).
                {
                    let repeat = pure_repeat_of(
                        ctx,
                        job,
                        &m,
                        &name,
                        (k, &cx.events),
                        &pure_seen,
                        helper_calls - pure_repeats,
                    )
                    .is_some();
                    // (A memory routine or a run-time helper may stand for what the source
                    // does inline.)
                    let expanded = cx
                        .inline_mem
                        .iter()
                        .any(|x| x.0 == k && !crate::c::exec::is_local_fill(x.1))
                        || name.starts_with("__")
                        || matches!(name.as_str(), "memcpy" | "memmove" | "memset");
                    k = skip_stale_pure(ctx, job, &m, &cx.events, k, &name, repeat || expanded);
                    k = skip_pure(job, &cx.events, k, &name, repeat, expanded);
                    // Calls of pure library functions the binary makes in another order (see
                    // `commute_target`).
                    if !repeat
                        && !expanded
                        && let Some(j) = commute_target(ctx, job, &m, &cx.events, k, &name)
                    {
                        cx.commute_pure(ctx, k, j);
                    }
                }
                // A call of an output function that writes nothing, which the binary may
                // leave out (see `CExec::silent_output`), before a call of an output function
                // the binary does make: `skip_pure` stops at it.  Where the binary's call
                // is not that one (`silent_call`), the source's was left out and the
                // binary's is a later one.
                while let Some(ev) = cx.events.get(k)
                    && ev.can_elide
                    && crate::c::ast::output_builtin(&ev.name) != 0
                    && skippable(job, ev)
                    && !silent_call(ctx, job, &cx, &m, ev, &name)
                {
                    k += 1;
                    k = skip_pure(job, &cx.events, k, &name, false, false);
                }
                // (the callee reads its arguments: where it is the function the source calls
                // here, those in the registers its words take, r0 to r3 otherwise)
                let words = cx.events.get(k).filter(|ev| ev.name == name).and_then(|ev| {
                    let plain = ev.args.len() <= 4
                        && ev.args.iter().all(|a| ctx.tm.width(a.0) <= 32)
                        && !ev.fp.variadic
                        && !ev.fp.unmodelled
                        && ev.fp.groups.len() == ev.args.len()
                        && ev.fp.groups.iter().all(|g| *g == (1, None));
                    plain.then_some(ev.args.len())
                });
                m.note_read(words.map_or(0x000f, |n| (1u16 << n) - 1));
                let name = if name.starts_with('?') {
                    unify_call(job, &name, cx.events.get(k))?
                } else {
                    name
                };
                let called = m.call_addr.take();
                // (A call through a linker stub held in writable memory is a call of the
                // stub's target on the terms any code there is run: see `RAM_CODE`.)
                ctx.ram_code |= called.map(|a| a & !1).is_some_and(|a| {
                    job.env.veneers.contains_key(&a) && job.image.segment_at(a).is_some_and(|s| s.writable)
                });
                let name = stub_name(job, called, cx.events.get(k), name);
                // A call into the non-secure state, made through libgcc's helper: the source's
                // call through a `cmse_nonsecure_call` pointer (see `nonsecure_call`).
                let nonsecure = name == NS_HELPER && cx.events.get(k).is_some_and(|ev| ev.name == NONSECURE);
                let name = if nonsecure {
                    nonsecure_call(ctx, job, &mut m, &cx.events[k])?;
                    NONSECURE.to_string()
                } else {
                    name
                };
                // (The source's callee folded into one of the same definition: see
                // `same_code_call`.)
                let name = match cx.events.get(k).filter(|ev| ev.name != name && ev.asm.is_none()) {
                    Some(ev) => match same_code_call(job, &ev.name, &name) {
                        Some(t) => {
                            job.used.borrow_mut().insert(t);
                            ev.name.clone()
                        }
                        None => name,
                    },
                    None => name,
                };
                // A fortified library call (`__memcpy_chk(d, s, n, size of d)`) is the plain
                // call the source makes: it differs only where the plain one would overflow
                // the destination, which is undefined.  The size is the compiler's knowledge.
                // (Not a call the source folded, which is not the source's next one: see
                // `folded_string_call`.)
                let folded = folded_string_call(ctx, job, &cx, &m, &name, k);
                let differs = cx.events.get(k).filter(|ev| ev.name != name && !folded);
                let mut map = differs.and_then(|ev| CallMap::of(&name, &ev.name, ev.args.len()));
                // Another output function of the library than the source's: the same call
                // only if it writes the same (`output_call`); otherwise the call of another
                // function, with why it is not taken for the source's.
                let mut output_why = None;
                if let Some(mut out) = map.take_if(|map| map.output) {
                    match output_call(ctx, job, &cx, &m, &cx.events[k], &name, &mut out) {
                        Ok(()) => map = Some(out),
                        Err(why) => output_why = Some(why),
                    }
                }
                let plain = (name.strip_prefix("__").and_then(|n| n.strip_suffix("_chk"))).map(str::to_string);
                let plain = plain.as_deref();
                // A fortified library call (`__memcpy_chk(d, s, n, size)`) where the source makes
                // the plain one (`memcpy(d, s, n)`): what the routine does is what its code
                // does, run on this path, its check of the size and then whatever it calls to
                // do the work, matched with the source's call as any call is.  Its name only
                // proposes the relation, which nothing here assumes: a `__memcpy_chk` that also
                // stores elsewhere is a difference like a store of the caller.  Without its code
                // (an object file not linked) nothing says what it does.
                //
                // The routine refuses (stops the program, or returns without copying) where the
                // operation needs more than `size` bytes, and the compiler passes for `size`
                // what it knows is left of the destination object.  Where the source's call is
                // the plain one with a length, into an object whose rest the source knows (a
                // static, or a local at a known offset), a length beyond that rest is undefined
                // (C11 7.24.1p1, and the program's own `memcpy` stores beyond its object): that
                // is assumed of the source's length, as any condition of the source being
                // defined, never of the binary's.  The routine's test of the binary's length is
                // followed as code: where the binary's length is the source's (which matching
                // the call the routine makes shows) and `size` covers the rest of the object,
                // the routine does not refuse; where it does refuse on a path the source
                // defines, the binary differs there, and is found to.
                if let Some(plain) = plain
                    && FORTIFIED.contains(&plain)
                    && cx.events.get(k).is_none_or(|ev| ev.name != name)
                {
                    let Some(at) = called.filter(|&a| code_at(job.image, a)) else {
                        return Err(Stop::Unsupported(format!(
                            "fortified library call {name}, whose code is not in the input, where the source calls {plain}"
                        )));
                    };
                    if let Some(ev) = cx.events.get(k).filter(|ev| ev.name == plain && ev.args.len() == 3)
                        && fortified_len(plain).is_some()
                        && let Some(rest) = object_rest(ctx, job, &cx, ev.args[0].0)
                    {
                        let rest = ctx.tm.konst(32, rest);
                        let fits = ctx.tm.ule(ev.args[2].0, rest);
                        ctx.assume(fits)?;
                    }
                    m.follow_call(at);
                    continue;
                }
                // An entry point of the library in place of the function the source calls is
                // that function only by what the two names mean: the meaning of the entry point
                // is taken from the code the call reaches, verified against it, which the result
                // rests on.  Without that code (an object file) the call is another function's.
                // (Not an output function for another: neither has a meaning taken from its
                // code, and what the two being the same rests on is named, see `output_call`.)
                if map.as_ref().is_some_and(|map| !map.output) {
                    if !library_meaning(job, &name) {
                        return Err(Stop::Unsupported(format!(
                            "binary calls {name} where the source calls {}, and the input has no code of {name} to verify",
                            cx.events[k].name
                        )));
                    }
                    note_meaning(job, &name);
                }
                // (The entry point the binary calls, where it stands for the source's function.)
                let entry = name.clone();
                let name = match (differs, &map) {
                    (Some(ev), Some(_)) => ev.name.clone(),
                    _ => name,
                };
                // After a call that may return twice, the stack below the stack pointer of a
                // later call is no longer the function's to read back.
                if let Some(t) = &mut m.trace {
                    let off = ctx.tm.const_diff(m.regs[13], job.regs[13]);
                    t.push(crate::thumb::exec::StackAcc {
                        write: true,
                        off: off.map(|d| d as u32 as i32 as i64),
                        size: 0,
                        ev: k as u32,
                    });
                }
                if let Some(at) = map.as_ref().and_then(|m| m.flag) {
                    fortified_flag(ctx, job, &m, &name, at)?;
                }
                if map.as_ref().is_some_and(|m| m.whole_string) {
                    let whole = (ctx.unique_value(m.regs[0]))
                        .and_then(|a| {
                            let a = a as u32;
                            let s = job.image.segment_at(a).filter(|s| !s.writable)?;
                            crate::c::exec::c_str(s.data.get((a - s.addr) as usize..)?)
                        })
                        .map(|s| s.len() as u64 + 1);
                    if whole.is_none() || ctx.unique_value(m.regs[2]) != whole {
                        return Err(Stop::Mismatch(
                            "binary calls memchr where the source calls strchr, on other than the whole string"
                                .to_string(),
                            None,
                        ));
                    }
                }
                if map.as_ref().is_some_and(|m| m.beyond_literal) {
                    let ev = &cx.events[k];
                    let beyond = |ctx: &mut Ctx, s: T| {
                        let n = ctx.tm.as_const(ev.args[2].0)?;
                        let lit = literal_at(job.env, ctx.tm.as_const(s)? as u32)?;
                        let len = crate::c::exec::c_str(lit)?.len() as u64;
                        Some(n > len)
                    };
                    if beyond(ctx, ev.args[1].0).or_else(|| beyond(ctx, ev.args[0].0)) != Some(true) {
                        return Err(Stop::Mismatch(
                            "binary calls strcmp where the source calls strncmp, with a bound that may stop the comparison"
                                .to_string(),
                            None,
                        ));
                    }
                    ctx.library_values.insert(STRNCMP_AS_STRCMP);
                }
                if map.as_ref().is_some_and(|m| m.printf_copy) {
                    printf_copy(ctx, &cx, &m, &cx.events[k], &entry)?;
                }
                let void = map.as_ref().is_some_and(|m| m.void);
                // `strcpy` and `memcpy` return their destination (C11 7.24.2.3, 7.24.2.1),
                // which GCC uses where it folded a `printf` call to them (see `printf_copy`).
                let dest = map.as_ref().is_some_and(|map| map.printf_copy).then_some(m.regs[0]);
                *job.call_map.borrow_mut() = map;
                check_caller_slots(ctx, job, &m)?;
                // (The library's `abs` with code in the image, called where the source computes
                // the value: see `ct_hooks::ct_value_routine`.)
                let mut value_routine = None;
                if let Some(ct) = &job.ct {
                    let from_source = cx.events.get(k).is_some_and(|ev| ev.name == name);
                    match abs_routine(&name) {
                        Some(wide)
                            if !from_source
                                && library_code(job.image, job.env, &name)
                                && job.prog.funcs.iter().all(|f| *f.name != *name || f.body.is_none()) =>
                        {
                            let passed = ct_hooks::ct_value_routine(ctx, &mut ct.borrow_mut(), &m, &name, wide);
                            value_routine = passed.then_some(wide);
                        }
                        _ => ct_helper(
                            ctx,
                            job,
                            &mut ct.borrow_mut(),
                            &m,
                            &name,
                            from_source,
                            (
                                library_code(job.image, job.env, &name),
                                crate::ct::mem_policy(&name).is_some() && library_meaning(job, &name),
                            ),
                        ),
                    }
                }
                if unlinked_switch_helper(ctx, job, &mut m, &name, &mut helper_calls)? {
                    continue;
                }
                // What follows may give the call the meaning of a library routine of its name
                // (a value, a memory effect): only where the call reaches code of that routine,
                // which is verified against the meaning (`library_routine`) and listed among
                // what the result rests on.  Without it (an object file), the call is one of
                // an unknown function: where the source makes no call of it, the function is
                // not verified.
                let meaning = library_meaning(job, &name);
                // (A routine with a text in `library` that the binary calls is listed among what
                // the result rests on, whatever is made of the call.)
                if crate::library::spec(&name).is_some() && library_code(job.image, job.env, &name) {
                    job.lib_used.borrow_mut().insert(name.clone());
                    note_call_align(ctx, job, &m, &name);
                    // Use the actual argument on this path. Even under
                    // --assume no-snan, code can manufacture one internally.
                    if crate::library::WIDEN.contains(&name.as_str()) && job.widen_non_snan.get() != Some(false) {
                        let signaling = crate::fp::is_snan(&mut ctx.tm, m.regs[0]);
                        let ok = ctx.tm.not(signaling);
                        job.widen_non_snan.set(Some(ctx.implied(ok)));
                    }
                }
                let no_code = |name: &str| {
                    Stop::Unsupported(format!(
                        "binary calls {name}, whose code is not in the input, for what the source does itself"
                    ))
                };
                if p.rust.contains_key(&job.fid)
                    && crate::rust::symbols::runtime_helper(&name)
                    && cx.events.get(k).is_none_or(|ev| ev.name != name)
                    && called.is_none_or(|a| !code_at(job.image, a))
                {
                    return Err(no_code(&name));
                }
                // Some soft-float rustc targets lower min/max to C23
                // helpers with different choices for signed zeros and
                // NaNs. We have no verified contract for those calls.
                if ctx.rust.float_minmax
                    && matches!(
                        name.as_str(),
                        "fminimum_num" | "fminimum_numf" | "fmaximum_num" | "fmaximum_numf"
                    )
                    && cx.events.get(k).is_none_or(|ev| ev.name != name)
                {
                    return Err(Stop::Unsupported(format!(
                        "Rust floating-point helper {name} has no verified contract"
                    )));
                }
                // (A routine of the atomic library the source makes no call of, whose code
                // is not here: nothing says what the call does.)
                if cx.events.get(k).is_none_or(|ev| ev.name != name)
                    && !meaning
                    && atomic_routine(&name).is_some()
                    && !job.prog.funcs.iter().any(|f| *f.name == *name && f.body.is_some())
                {
                    return Err(no_code(&name));
                }
                if cx.events.get(k).is_none_or(|ev| ev.name != name)
                    && meaning
                    && model_atomic_call(
                        ctx,
                        job,
                        (&cx, &mut esc, &exposed_in_binary),
                        &mut m,
                        &name,
                        &mut k,
                        &mut helper_calls,
                    )?
                {
                    note_meaning(job, &name);
                    continue;
                }
                let other = match cx.events.get(k) {
                    Some(ev) if ev.name == name => {
                        (pure_repeat_of(
                            ctx,
                            job,
                            &m,
                            &name,
                            (k, &cx.events),
                            &pure_seen,
                            helper_calls - pure_repeats,
                        ))
                        .is_some()
                            && (!same_call(ctx, &m, ev) || not_its_memory(ctx, job, &m, ev))
                    }
                    _ => true,
                };
                let own = !meaning && own_pure_callee(job, &name);
                if other
                    && (meaning || own)
                    && pure_repeat(
                        ctx,
                        job,
                        &mut m,
                        &name,
                        (k, &cx.events),
                        &pure_seen,
                        (&mut helper_calls, &mut pure_repeats),
                    )
                {
                    if !own {
                        note_meaning(job, &name);
                    }
                    continue;
                }
                // A compiler-generated fill or copy may call the program's own
                // implementation (#176). Without a library contract, retry with
                // that body open on both sides, before modelling any stores.
                // The usual retry rules keep replaceable callees opaque.
                if !meaning
                    && matches!(name.as_str(), "memset" | "memcpy" | "memmove")
                    && cx.events.get(k).is_none_or(|ev| ev.name != name)
                    && let Some(at) = call_target(job, called).filter(|&a| code_at(job.image, a))
                    && let Some(&fid) = job.env.addr_to_func.get(&at).or_else(|| job.env.copies.get(&at))
                    && job.opaque[fid as usize]
                    && p.funcs[fid as usize].body.is_some()
                {
                    job.stray.set(Some(fid));
                    return Err(Stop::Unsupported(format!(
                        "binary calls the program's {name} where the source makes no such call"
                    )));
                }
                // A call of `memcpy`, `memmove` or `memset` of a known length that the source
                // made as a memory effect since its last event (`CExec::inline_mem`), where
                // the source's next event is a call of the same name (with another length):
                // the binary's call is the one the source expanded.  GCC calls the library
                // for a short copy at -Os where an unaligned access is not allowed, and
                // expands the same copy inline elsewhere.  (Applying the routine's effect to
                // the binary is what the call does either way: which comparison is made
                // decides only whether the code is found equal, never that it is.)
                // (The length is asked of the solver only where the source made such a call
                // here: every other call of the same name as the source's next event is matched
                // as the call it is, without a query whose cost and model would change how the
                // rest of the path is explored.)
                // (Or the clearing of an object the source's initialiser gives zeros, which
                // GCC makes a call of `memset` of the object's size, and clang one of
                // `__aeabi_memclr`, where the source's next event is a `memset`: see
                // `CExec::init_object`.  Or GCC's fill of a local the source leaves
                // uninitialised, under `-ftrivial-auto-var-init=`, made at any time after the
                // function is entered: see `CExec::enter`.)
                // (The routine the binary calls: one of the run-time ABI where it stands for the
                // source's `memset` or `memcpy`, with its own order of arguments.)
                let routine = if job.call_map.borrow().is_some() {
                    entry.clone()
                } else {
                    name.clone()
                };
                let aeabi_fill = routine.starts_with("__aeabi_memclr") || routine.starts_with("__aeabi_memset");
                // A stack destination and length alone cannot distinguish a
                // partial initialiser from an explicit call on another local.
                // Without a contract, compare the call and its arguments first.
                // A mapped entry point already passed the contract check above.
                let local_fill = name == "memset" && (meaning || routine != name);
                let candidate = |i: usize, x: &(usize, &str, u64)| {
                    !inline_taken.contains(&i)
                        && match x.1 {
                            crate::c::exec::ZERO_INIT => x.0 == k && local_fill,
                            crate::c::exec::AUTO_FILL => x.0 <= k && local_fill,
                            _ => x.0 == k && x.1 == name,
                        }
                };
                let inlined = (cx.events.get(k).is_some_and(|ev| ev.name == name)
                    && cx.inline_mem.iter().enumerate().any(|(i, x)| candidate(i, x)))
                .then(|| {
                    // A branch *after* a VLA fill can pin its length to the size of
                    // another local (or less, #205). Prefer the source event when
                    // both calls pass the very same symbolic array length. The
                    // ordinary call comparison still checks the destination, fill
                    // byte and length, and binds the array to the binary's frame.
                    let len = m.regs[if aeabi_fill { 1 } else { 2 }];
                    let ev = &cx.events[k];
                    if local_fill
                        && ctx.tm.as_const(len).is_none()
                        && let [(dst, _), _, (size, _)] = ev.args.as_slice()
                        && *size == len
                        && ev
                            .escaped
                            .iter()
                            .any(|obj| obj.base == *dst && obj.dynamic.as_ref().is_some_and(|d| d.size == len))
                    {
                        return None;
                    }
                    // (`strcpy` of a string constant: its length and terminator.)
                    let n = match name.as_str() {
                        "strcpy" => rom_string(ctx, job, m.regs[1])?.len() as u64 + 1,
                        _ => ctx.unique_value(len)?,
                    };
                    (cx.inline_mem.iter().enumerate())
                        .position(|(i, x)| candidate(i, x) && x.2 == n)
                        // (Or a clear of part of the object, into the binary's frame: GCC
                        // clears only the members an initialiser does not name, `{ .a = x }`,
                        // and stores the named ones itself (#97).  As above, the routine's
                        // effect is applied to the binary whichever call it is taken for, and
                        // the object's contents are compared as the source gives them.)
                        .or_else(|| {
                            (n > 0 && ctx.region(m.regs[0]).is_some())
                                .then(|| {
                                    (cx.inline_mem.iter().enumerate()).position(|(i, x)| {
                                        candidate(i, x) && crate::c::exec::is_local_fill(x.1) && n < x.2
                                    })
                                })
                                .flatten()
                        })
                })
                .flatten();
                if inlined.is_some() && !library_meaning(job, &routine) {
                    return Err(no_code(&routine));
                }
                if let Some(i) = inlined
                    && model_mem_call(ctx, job, &mut m, &routine, &mut helper_calls)?
                {
                    inline_taken.push(i);
                    note_meaning(job, &routine);
                    continue;
                }
                if name == "memcmp"
                    && !defined(job, &name)
                    && cx.events.get(k).is_none_or(|ev| ev.name != name)
                    && cx
                        .inline_mem
                        .iter()
                        .any(|&(event, what, _)| event == k && what == "memcmp")
                {
                    if !meaning {
                        return Err(no_code(&name));
                    }
                    rust_memcmp(ctx, job, &mut m, &mut helper_calls)?;
                    note_meaning(job, &name);
                    continue;
                }
                if folded && !meaning {
                    return Err(no_code(&name));
                }
                if folded && model_string_call(ctx, job, &mut m, &name, &mut helper_calls) {
                    note_meaning(job, &name);
                    continue;
                }
                // A supplied definition makes this a program function. Its own
                // verdict compares it with that source, which need not implement
                // division. For an implicit / or % prove the linked code against
                // the ABI contract before any runtime model changes registers (#172).
                if !meaning
                    && cx.events.get(k).is_none_or(|ev| ev.name != name)
                    && let Some(kind) = runtime_division(&name)
                    && let Some(at) = call_target(job, called).filter(|&a| code_at(job.image, a))
                {
                    if division_kinds(&cx, &name) & kind == kind
                        && stray_division(ctx, job, &mut m, (called, &name), kind, &mut helper_calls)?
                    {
                        continue;
                    }
                    return Err(Stop::Unsupported(format!(
                        "binary calls {name} at {at:#x} without a matching source division or call"
                    )));
                }
                if cx.events.get(k).is_none_or(|ev| ev.name != name)
                    && (model_mem_call(ctx, job, &mut m, &name, &mut helper_calls)?
                        || model_math_call(ctx, job.image, &mut m, &name, &mut helper_calls)
                        || model_runtime_call(ctx, &mut m, &name, &mut helper_calls)
                        || model_string_call(ctx, job, &mut m, &name, &mut helper_calls)
                        || model_printf_call(ctx, job, &mut m, &name, &mut helper_calls)
                        || model_value_call(ctx, job, &mut m, &name, &mut helper_calls))
                {
                    if !meaning {
                        return Err(no_code(&name));
                    }
                    if let (Some(ct), Some(wide)) = (&job.ct, value_routine) {
                        ct_hooks::ct_value_results(ctx, &mut ct.borrow_mut(), 1000 + helper_calls, wide);
                    }
                    note_meaning(job, &name);
                    continue;
                }
                // The call belongs to an iteration of the source beyond the cut point.
                while cx.events.len() <= k
                    && cx.cut_snaps.len() < stopped_at + ctl.finish
                    && let Some(b) = c_cut
                {
                    (ret, halted, c_cut) = {
                        let next = cx.cut_snaps.len() + 1;
                        c_resume_held(ctx, job, &mut cx, b, next, k, m.vol_pos)?
                    };
                    m.vol = cx.volatile.clone();
                    m.plain = cx.plain_accesses(ctx);
                    m.plain_terms = cx.plain_terms();
                    m.known_indirect = cx.indirect.iter().map(|t| t.1).collect();
                }
                // The source stopped on a failing Rust check. Compare the
                // complete observable prefix before the abort, as at a trap.
                if cx.rust_panicked && k + 1 == cx.events.len() && halted {
                    if job.ct.is_some() || m.indirect.is_some() {
                        return Err(Stop::Unsupported(
                            "Rust panic call requires a direct non-CT check".into(),
                        ));
                    }
                    // rustc sometimes emits a local formatting shim
                    // before the call into core (e.g. assert_eq!).
                    if let Some(at) = called.filter(|&a| code_at(job.image, a)) {
                        if job.image.relocatable || !crate::rust::symbols::panic_import(&name) {
                            m.follow_call(at);
                            continue;
                        }
                        check_rust_panic(ctx, job, &cx, &m, k)?;
                        linked_rust_panic(ctx, job, &mut m, at)?;
                    } else if called.and_then(|a| job.image.externals.get(&a)) != Some(&name)
                        || !job.env.lib_unresolved.contains(&name)
                        || !crate::rust::symbols::panic_import(&name)
                    {
                        return Err(Stop::Unsupported(format!(
                            "unrecognized call {name} on Rust panic path"
                        )));
                    }
                    check_rust_panic(ctx, job, &cx, &m, k)?;
                    ctx.rust.panic_abort = true;
                    k += 1;
                    break;
                }
                // The stack protector's call where the guard changed (see `protector_abort`).
                if let Some(n) = protector_abort(ctx, job, &cx, &m, k, c_cut.is_some() || halted, &name)? {
                    // Both executions stop at this earlier return. A later
                    // loop head on the source path is never reached.
                    c_cut = None;
                    k = n;
                    break;
                }
                crate::explain::report::note_call(&m, &name, cx.events.get(k).map(|e| e.args.len()));
                // A call the source does not make here, on a path where the source divides:
                // the division, where the code it reaches is proved to divide (see
                // `stray_division`).  Asked only where the call is otherwise a difference (just
                // below).
                // (The callee to follow instead, see `culprit`, is set first: a result that rests
                // on an unproved routine is tried again following it, as a difference is.)
                let stray_before = job.stray.get();
                let Some(ev) = cx.events.get(k) else {
                    job.stray.set(job.opaque_names.get(name.as_str()).copied());
                    let kinds = division_kinds(&cx, &name);
                    if stray_division(ctx, job, &mut m, (called, &name), kinds, &mut helper_calls)? {
                        job.stray.set(stray_before);
                        continue;
                    }
                    if c_cut.is_none() {
                        if bind_at_parting(ctx, job, &cx, &mut esc, &m, None, src_pc) {
                            return Err(Stop::Undefined);
                        }
                    } else {
                        // The source stopped before this event. A join retry can drop
                        // that destination cut and check the joined segment again.
                        job.cut_miss.set((c_cut, None));
                        if let Some(block) = c_cut
                            && ((job.rt_fn
                                && (crate::c::exec::RETURNS_TWICE.contains(&name.as_str())
                                    || p.returns_twice.contains(name.as_str())))
                                || ctl
                                    .call_copies
                                    .and_then(|c| c.get(&block))
                                    .is_some_and(|pcs| pcs.contains(&m.at)))
                        {
                            job.copy_miss.set(Some(CopyMiss {
                                block,
                                at: ctx.pos,
                                call: Some(m.at),
                                back: None,
                                test: None,
                                went_round: false,
                            }));
                        }
                    }
                    return Err(Stop::Mismatch(
                        format!("binary calls {name}, which the source does not call at this point"),
                        None,
                    ));
                };
                // The source calls through a pointer where the binary, having narrowed the
                // pointer down, calls a function directly: the same call if the pointer is
                // that function on this path.
                let direct = (ev.name == INDIRECT && name != INDIRECT && m.indirect.is_none())
                    .then(|| job.opaque_names.get(name.as_str()))
                    .flatten()
                    .and_then(|&fid| job.env.func_addr[fid as usize]);
                if let Some(addr) = direct {
                    let want = cx
                        .indirect
                        .iter()
                        .find(|t| t.0 == k)
                        .expect("indirect event has a target")
                        .1;
                    let got = ctx.tm.konst(32, (addr | 1) as u64);
                    let same = prove_eq(ctx, want, got, &format!("target of call #{} through a pointer", k + 1));
                    if same.is_err() && ctx.unique_value(want).is_none() {
                        // Not that function: then the binary calls one whose body does what
                        // the source does here (the compiler found two functions to be the
                        // same code and made one call the other).  Its code is followed.
                        // (A pointer that is one function here is that function inlined: see
                        // `culprit`.)
                        job.stray.set(job.opaque_names.get(name.as_str()).copied());
                    }
                    same?;
                } else if (ev.name != name && !(ev.asm.is_none() && copy_apart(ctx, &ev.name, &name, &m)))
                    || ev.asm.is_some()
                {
                    if !job.opaque_names.contains_key(ev.name.as_str()) {
                        job.stray.set(job.opaque_names.get(name.as_str()).copied());
                    }
                    if name.starts_with("__") && name.ends_with("_chk") {
                        return Err(Stop::Unsupported(format!(
                            "fortified library call {name} where the source calls {}",
                            ev.name
                        )));
                    }
                    let kinds = division_kinds(&cx, &name);
                    if stray_division(ctx, job, &mut m, (called, &name), kinds, &mut helper_calls)? {
                        job.stray.set(stray_before);
                        continue;
                    }
                    if std::env::var_os("CVERIF_DEBUG").is_some() {
                        eprintln!(
                            "  binary calls {name} at {:#x} (target {:?}, segment {}) where the source is {}",
                            m.resume_pc(),
                            m.indirect.map(|t| ctx.tm.show(t)),
                            ctx.seg,
                            doing(ev)
                        );
                    }
                    if bind_at_parting(ctx, job, &cx, &mut esc, &m, Some(ev), src_pc) {
                        return Err(Stop::Undefined);
                    }
                    PARTED_AT.with(|p| p.set(Some(m.resume_pc())));
                    let site = ev.origin.filter(|&(f, loc)| {
                        cx.events[..k]
                            .iter()
                            .any(|e| e.origin.is_some_and(|(g, l)| f == g && loc != l))
                    });
                    PARTED_SITE.with(|p| p.set(site));
                    if cx.events.get(k + 1).is_some_and(|next| next.name == name) {
                        job.swapped.set(Some(k));
                    }
                    let why = output_why.map_or(String::new(), |why| format!(" ({why})"));
                    return Err(Stop::Mismatch(
                        format!("binary calls {name} where the source is {}{why}", doing(ev)),
                        None,
                    ));
                }
                // A Rust intrinsic is a memory effect. Even a matching
                // plain memcpy, memmove or memset call needs a contract.
                if ev.rust_memory {
                    if !library_verified(job, &entry) {
                        return Err(no_code(&entry));
                    }
                    // The alignment belongs to the actual Arm entry point,
                    // even when the arguments match a plain C library call.
                    if name != entry {
                        note_call_align(ctx, job, &m, &entry);
                    }
                }
                // Which code the proof rests on, where the name stands for several addresses.
                if let Some(&fid) = job.opaque_names.get(name.as_str()) {
                    let has_copies = job.env.copies.values().any(|&c| c == fid);
                    match called {
                        _ if !has_copies => {
                            if ev.can_elide {
                                job.used.borrow_mut().insert(fid);
                            }
                        }
                        Some(a) if job.env.copies.get(&a) == Some(&fid) => {
                            job.used_at.borrow_mut().insert(a);
                        }
                        Some(a) if job.env.func_addr[fid as usize] == Some(a) => {
                            job.used.borrow_mut().insert(fid);
                        }
                        _ => {
                            job.used.borrow_mut().insert(fid);
                            let all = (job.env.copies.iter()).filter(|c| *c.1 == fid).map(|c| *c.0);
                            job.used_at.borrow_mut().extend(all);
                        }
                    }
                }
                if job.env.one_name.contains_key(name.as_str()) {
                    job.one_name_used.borrow_mut().insert(name.clone());
                }
                check_volatile(ctx, &cx, &m, k)?;
                if ctx.tm.const_diff(m.regs[13], job.regs[13]).is_none() {
                    // A stack pointer moved by a computed amount: the callee's frame starts
                    // there, so it must be below everything the caller of this function owns.
                    let down = ctx.tm.sub(job.regs[13], m.regs[13]);
                    let span = ctx.tm.konst(32, FRAME_SPAN as u64);
                    let ok = ctx.tm.ule(down, span);
                    frame_rule(ctx, ok, || {
                        format!(
                            "stack pointer at call #{} to {name}: it may lie outside the function's own frame",
                            k + 1
                        )
                    })?;
                }
                if let Some(got) = m.indirect.take() {
                    let want = cx
                        .indirect
                        .iter()
                        .find(|t| t.0 == k)
                        .expect("indirect event has a target")
                        .1;
                    prove_eq(ctx, want, got, &format!("target of call #{} through a pointer", k + 1))?;
                }
                let rt_snap = cx.rt_snaps.iter().find(|s| s.0 == k);
                if let Some((_, vals)) = rt_snap {
                    rt_check(ctx, job, &m, &rt_map, vals, &format!("call #{} to {name}", k + 1))?;
                }
                // The locals the source lists at a call that may return twice: where the binary
                // keeps them is decided at the first such call reached (see `rt_probe`), and
                // the path that may be the second return gives the cell the local's value.
                let mut rt_modelled: Vec<(i64, u8, T)> = Vec::new();
                if ev.returns_twice
                    && let Some((_, locals)) = cx.rt_locals.iter().find(|l| l.0 == k)
                {
                    if ctl.probe && job.rt_map.borrow().is_none() {
                        *job.rt_map.borrow_mut() = Some(rt_find(ctx, job, &m, locals));
                        return Err(Stop::Halt);
                    }
                    for &(i, _, old, u) in locals {
                        if u == old {
                            continue;
                        }
                        let Some(&(_, size, off)) = rt_map.iter().find(|x| x.0 == i) else {
                            return Err(Stop::Inconclusive(
                                "a call may return a second time, and a local the source models at it has no place in the binary's frame".into(),
                            ));
                        };
                        rt_modelled.push((off, size, u));
                    }
                }
                match_call(ctx, job, &cx, &mut esc, &mut m, ev, k)?;
                if rt_snap.is_some() || !rt_modelled.is_empty() {
                    rt_private(ctx, job, &rt_map, &esc, ev)?;
                }
                // (A call the source gave a meaning of the library rests on the code it
                // reaches: the source gives none where there is none, see
                // `CEnv::library_here`.)
                if ev.library {
                    note_meaning(job, &entry);
                }
                // (Read again with the calls of routines the input has no code of taken for
                // the library's, see `verify_attempt`: a call of one the binary makes is one
                // whatever the source made of it may rest on, so the result is no proof.)
                if job.env.unlinked_as_library && job.env.lib_unresolved.contains(&entry) {
                    job.hypothetical.set(true);
                }
                // A routine of this program (written in assembly, or in C in the same
                // translation unit): its callers may rely on the registers its code does not
                // touch.  (The code analysed is the code this call reaches: two routines may
                // share a name.  A weak one may be replaced by another at link time.)
                let base = base_name(&name);
                let known = job.has_func.borrow().get(base).copied();
                let has = known.unwrap_or_else(|| {
                    let has = p.funcs.iter().any(|f| *f.name == *base);
                    job.has_func.borrow_mut().insert(base.to_string(), has);
                    has
                });
                let keeps = match (has, called) {
                    (true, Some(addr)) if !job.image.meta.weak_funcs.contains(&name) => {
                        let kept = *job
                            .asm_keeps
                            .borrow_mut()
                            .entry(addr)
                            .or_insert_with(|| code_keeps(job.image, &job.env.keeps, addr, job.certify));
                        // (Looked at here, before the call's effects on memory are applied:
                        // what the callee is handed is what the binary has at the call.)
                        keeps_at_call(ctx, job.image, &m, kept)
                    }
                    _ => 0,
                };
                if let Some(ct) = &job.ct {
                    ct_event(ctx, job, &mut ct.borrow_mut(), &mut m, ev, k, &name, &entry, called);
                }
                if ev.keeps_world {
                    // (World memory as it was, on both sides.)
                    m.mem.epoch = ev.epoch;
                } else {
                    // What the call cannot reach keeps the binary's own contents (equal to
                    // the source's, which keeps its own: see `CExec::world_copy`).
                    let kept: Vec<T> = (ev.kept.iter())
                        .map(|&(a, n)| {
                            let mut init = image_init(job.image, m.mem.epoch, None);
                            ctx.mem_read(&m.mem, a, n, &mut init)
                        })
                        .collect();
                    // So do the bytes the source stored or loaded outside the range a copy,
                    // fill or string call writes (see `CExec::world_outside`): the binary's own contents there,
                    // under the same test of overlap, which its call obeys as the source's
                    // does.  (Not where the store may land in a local the binary exposed:
                    // memory after the call is read there, which is never wrong.)
                    let mut outside: Vec<(T, u8, T)> = Vec::new();
                    for &(a, n) in &ev.outside {
                        if m.mem.exposed.iter().any(|e| ctx.may_point_into(a, e)) {
                            continue;
                        }
                        let mut init = image_init(job.image, m.mem.epoch, None);
                        outside.push((a, n, ctx.mem_read(&m.mem, a, n, &mut init)));
                    }
                    m.mem.world.clear();
                    m.mem.epoch = ev.epoch + 1;
                    // (After a fill, the range holds its byte: the binary's call is the one
                    // matched with the source's, its arguments compared, see `Ctx::filled`.)
                    m.mem.fill = ev.fill.map(|(d, n, b)| (m.mem.epoch, d, n, b));
                    if let Some((dst, len)) = ev.range {
                        for (a, n, v) in outside {
                            let mut init = image_init(job.image, m.mem.epoch, None);
                            let after = ctx.mem_read(&m.mem, a, n, &mut init);
                            let v = crate::c::exec::outside_value(ctx, a, n, v, after, dst, len);
                            ctx.mem_write(&mut m.mem, a, n, v);
                        }
                    }
                    for (&(a, n), v) in ev.kept.iter().zip(kept) {
                        ctx.mem_write(&mut m.mem, a, n, v);
                    }
                }
                m.mem.exposed = exposed_in_binary(&esc, ev);
                k += 1;
                if ev.noreturn {
                    break;
                }
                // A floating-point result comes back in s0 / d0 under the hard-float convention.
                let fp_ret = ev
                    .ret
                    .filter(|_| ev.fp.ret.is_some() && hard_call_words(ctx, job, ev).is_ok_and(|h| h.is_some()));
                let (lo, hi) = match ev.ret {
                    None => (dest, None),
                    // The entry point the binary called returns nothing in r0 (or its
                    // destination, which is not the source's result).
                    Some(_) if void => (dest, None),
                    Some(_) if fp_ret.is_some() => (None, None),
                    // An internal function whose result no caller uses: the binary's need
                    // not compute it (see `c::callers`).
                    Some(_) if (job.opaque_names.get(name.as_str())).is_some_and(|&f| job.unused_result(f)) => {
                        (None, None)
                    }
                    // A pointer into what the call searched: the binary's pointer plus the
                    // source's offset (see `CExec::searched_at`).  (The argument the binary
                    // passed in r0, which `match_call` proved to be the source's.)
                    Some(_) if let Some((0, o)) = ev.ret_at => {
                        if call_locs(ctx, ev, job.call_map.borrow().as_ref()).first() != Some(&Some(ArgLoc::Reg(0))) {
                            return Err(Stop::Unsupported(format!(
                                "the pointer {name} searches is not passed in r0"
                            )));
                        }
                        // (`strlen` for a search of the terminator returns the offset alone:
                        // see `CallMap::terminator`.)
                        if job.call_map.borrow().as_ref().is_some_and(|c| c.terminator) {
                            (Some(o), None)
                        } else {
                            (Some(ctx.tm.add(m.regs[0], o)), None)
                        }
                    }
                    // (A search whose value is not a pointer into what it searched: a
                    // constant-time check, see `CExec::search_split`.  The binary's length is
                    // then no value the source has.)
                    Some(_) if job.call_map.borrow().as_ref().is_some_and(|c| c.terminator) => {
                        return Err(Stop::Unsupported(format!(
                            "binary calls {entry} where the source calls {name}, whose value is not modelled as a pointer into the string here"
                        )));
                    }
                    Some((sym, signed)) => {
                        if ctx.tm.width(sym) == 64 {
                            (Some(ctx.tm.extract(sym, 0, 32)), Some(ctx.tm.extract(sym, 32, 32)))
                        } else {
                            (Some(ctx.tm.resize(sym, 32, signed)), None)
                        }
                    }
                };
                after_call(ctx, job, &esc, &mut m, ev, k - 1)?;
                let before = m.regs;
                let args: Vec<T> = m.regs[..ev.args.len().min(4)].to_vec();
                m.finish_call(ctx, k - 1, lo, hi);
                if let Some(r) = lo
                    && ev.args.len() <= 4
                    && hi.is_none()
                    && pure_callee(job, &name)
                {
                    pure_seen.push(PureSeen {
                        name: name.clone(),
                        args,
                        ret: r,
                        next: k,
                        helpers: helper_calls - pure_repeats,
                        stores: m.mem.stores,
                        private: m.mem.private_stores.clone(),
                    });
                }
                for i in [0usize, 1, 2, 3, 12] {
                    let result = (i == 0 && lo.is_some()) || (i == 1 && hi.is_some());
                    if keeps >> i & 1 == 1 && !result {
                        m.regs[i] = before[i];
                    }
                }
                // A 128-bit vector result: r2 and r3 hold its second half (AAPCS32 §6.4).
                if let Some(high) = ev.ret_high.filter(|_| lo.is_some() && hi.is_some()) {
                    m.regs[2] = ctx.tm.extract(high, 0, 32);
                    m.regs[3] = ctx.tm.extract(high, 32, 32);
                }
                if let Some((sym, _)) = fp_ret {
                    let r = if ctx.tm.width(sym) == 64 {
                        crate::thumb::vfp::VReg::D(0)
                    } else {
                        crate::thumb::vfp::VReg::S(0)
                    };
                    m.set_vreg(ctx, r, sym);
                }
                // A 128-bit vector result in d0-d1 (the hard-float variant as GCC applies it).
                if let Some(high) = ev.ret_high.filter(|_| fp_ret.is_some()) {
                    m.set_vreg(ctx, crate::thumb::vfp::VReg::D(1), high);
                }
                if ev.returns_twice {
                    // After the second return the frame cells of the modelled locals hold
                    // what they held when the later call jumped back: the same unknown as the
                    // source's locals (the C side decided which return this is).
                    for &(off, size, u) in &rt_modelled {
                        let a = ctx.tm.add_const(job.regs[13], off as u64);
                        ctx.mem_write(&mut m.mem, a, size, u);
                    }
                    let at = m.trace.get_or_insert_with(Vec::new).len();
                    rt_sites.push(RtSite {
                        site: m.resume_pc(),
                        at,
                        name: ev.name.clone(),
                        ret: ev.ret.map(|r| r.0),
                        ev: k - 1,
                        modelled: rt_modelled.iter().map(|x| (x.0, x.1)).collect(),
                        escaped: ev
                            .escaped
                            .iter()
                            .filter_map(|o| esc.map.get(&o.base))
                            .map(|&(_, d, size)| (d, d + size as i64))
                            .collect(),
                    });
                }
            }
            Exit::Cut(pc) => {
                let Some(mut b) = c_cut else {
                    if std::env::var_os("CVERIF_DEBUG_PATHS").is_some() {
                        let mut trail: Vec<u32> = Vec::new();
                        let mut next = None;
                        for &(a, l) in &m.covered {
                            if next != Some(a) {
                                trail.push(a);
                            }
                            next = Some(a + l as u32);
                        }
                        eprintln!("    binary at {pc:#x}, source returned; binary went {trail:x?}");
                    }
                    job.cut_miss.set((None, Some(pc)));
                    return Err(cut_error(
                        "the binary reaches a loop head where the source leaves the function",
                    ));
                };
                if let Some(key) = ctl.sync {
                    loop {
                        let Some(cond) = key(ctx, &cx, &m) else {
                            return Err(cut_error(
                                "no way to tell which iteration of the source the binary is in",
                            ));
                        };
                        if ctx.branch(cond)? {
                            break;
                        }
                        let (_, _, next) = {
                            let next = cx.cut_snaps.len() + 1;
                            c_resume_held(ctx, job, &mut cx, b, next, k, m.vol_pos)?
                        };
                        let Some(next) = next else {
                            return Err(cut_error(
                                "the binary reaches a loop head where the source leaves the function",
                            ));
                        };
                        b = next;
                    }
                }
                // (Calls of pure library functions the binary leaves out: see `skippable`.)
                while cx.events.get(k).is_some_and(|ev| skippable(job, ev)) {
                    k += 1;
                }
                if k != cx.events.len() {
                    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                        eprintln!(
                            "segment: binary at cut {pc:#x} after {k} events, source at {:?} after {} ({:?})",
                            c_cut.map(crate::c::exec::point_parts),
                            cx.events.len(),
                            cx.events.iter().map(|e| e.name.as_str()).collect::<Vec<_>>()
                        );
                    }
                    job.cut_miss.set((None, Some(pc)));
                    return Err(cut_error("the binary reaches a loop head before the source's calls"));
                }
                check_volatile(ctx, &cx, &m, usize::MAX)?;
                if ctx.ub_release(k, m.vol_pos) {
                    return Err(Stop::Undefined);
                }
                // A call in the next segment can jump back. Include stores
                // made after the last call of this segment (event index k).
                let rt_readers = record_rt(ctx, job, &m, &rt_sites, &cx.rt_ended, k + 1, ctl.init.is_some());
                job.rt_volatile.borrow_mut().extend(cx.rt_volatile.iter().copied());
                let res = path_result(ctx, &cx, &m);
                return Ok(SegEnd {
                    res,
                    cut: Some((b, pc)),
                    cx,
                    m,
                    bound: esc.map.iter().map(|(b, v)| (*b, v.1, v.2)).collect(),
                    bound_dyn: esc.dynamic.iter().map(|(b, v)| (*b, v.0, v.1)).collect(),
                    rt_readers,
                });
            }
            ref e @ (Exit::Trap | Exit::Hang) => {
                let (does, name) = match e {
                    Exit::Trap => ("traps (udf)", "<trap>"),
                    _ => ("loops for ever", "<hang>"),
                };
                check_caller_slots(ctx, job, &m)?;
                // A binary's access the path holds misaligned (`Machine::align_fault`) where
                // the source, stopped at a loop head, has not yet made the access that promises
                // the address aligned (the binary's segment may do the work of several of the
                // source's iterations, or the source make its access later): the source runs
                // on, a few arrivals at loop heads at most, until its conditions of
                // definedness hold the address aligned (the path is then one no input the
                // source defines takes: dropped) or it returns.  Its decisions on the way are
                // the path's, as with `SegCtl::finish`; the other ways are other paths.
                if matches!(e, Exit::Trap)
                    && let Some(ok) = m.align_trap
                {
                    let mut more = 0;
                    while let Some(b) = c_cut
                        && more < 2
                        && !ctx.implied(ok)
                    {
                        let upto = cx.cut_snaps.len() + 1;
                        c_cut = c_resume_held(ctx, job, &mut cx, b, upto, k, m.vol_pos)?.2;
                        more += 1;
                    }
                    let undefined = ctx.implied(ok);
                    if std::env::var_os("CVERIF_DEBUG_ALIGN").is_some() {
                        eprintln!(
                            "align trap at {:#x}: source at {:?} after {} events ({more} more arrivals), undefined {undefined}",
                            m.resume_pc(),
                            c_cut.map(crate::c::exec::point_parts),
                            cx.events.len(),
                        );
                    }
                    if undefined {
                        return Err(Stop::Undefined);
                    }
                }
                if ctl.finish > 0
                    && let Some(b) = c_cut
                {
                    c_cut = c_resume_held(ctx, job, &mut cx, b, stopped_at + ctl.finish + 1, k, m.vol_pos)?.2;
                }
                if c_cut.is_some() {
                    job.cut_miss.set((c_cut, None));
                    return Err(cut_error(&format!(
                        "the binary {does} where the source reaches a loop head"
                    )));
                }
                // A UDF, or an instruction the core does not have.
                let does: String = match (e, &m.trap_why) {
                    (Exit::Trap, Some(w)) => format!("traps ({w})"),
                    _ => does.to_string(),
                };
                let Some(ev) = cx.events.get(k) else {
                    if bind_at_parting(ctx, job, &cx, &mut esc, &m, None, src_pc) {
                        return Err(Stop::Undefined);
                    }
                    return Err(Stop::Mismatch(format!("binary {does} where the source does not"), None));
                };
                if ev.name != name {
                    if bind_at_parting(ctx, job, &cx, &mut esc, &m, Some(ev), src_pc) {
                        return Err(Stop::Undefined);
                    }
                    return Err(Stop::Mismatch(
                        format!("binary {does} where the source is {}", doing(ev)),
                        None,
                    ));
                }
                check_volatile(ctx, &cx, &m, k)?;
                if matches!(e, Exit::Hang) {
                    hang_world(ctx, job, ev, &m)?;
                } else {
                    compare_world(
                        ctx,
                        job,
                        &ev.writes,
                        ev.epoch,
                        &ev.exposed,
                        &m,
                        "memory at trap",
                        &mut |ctx, c, b, what| prove_eq(ctx, c, b, what),
                    )?;
                }
                k += 1;
                break;
            }
            Exit::Return => {
                check_caller_slots(ctx, job, &m)?;
                if ctl.finish > 0
                    && let Some(b) = c_cut
                {
                    (ret, halted, c_cut) =
                        c_resume_held(ctx, job, &mut cx, b, stopped_at + ctl.finish + 1, k, m.vol_pos)?;
                }
                let ret_ty = crate::rust::unwrap_transparent(p, f.ty.ret);
                let width = ret.map(|v| {
                    if ret_ty == f.ty.ret {
                        ctx.tm.width(v)
                    } else {
                        p.bits(ret_ty)
                    }
                });
                crate::explain::report::note_return(&m, width, job.hard && p.is_float(ret_ty));
                if c_cut.is_some() {
                    if std::env::var_os("CVERIF_DEBUG_LOOPS").is_some() {
                        eprintln!(
                            "segment: binary returns at {:#x} after {k} events, source at {:?} after {} events, {} arrivals",
                            m.resume_pc(),
                            c_cut.map(crate::c::exec::point_parts),
                            cx.events.len(),
                            cx.cut_snaps.len()
                        );
                    }
                    job.cut_miss.set((c_cut, None));
                    return Err(cut_error("the binary returns where the source reaches a loop head"));
                }
                // (Calls of pure library functions the binary leaves out: see `skippable`.)
                while cx.events.get(k).is_some_and(|ev| skippable(job, ev)) {
                    k += 1;
                }
                if let Some(ev) = cx.events.get(k) {
                    if bind_at_parting(ctx, job, &cx, &mut esc, &m, Some(ev), src_pc) {
                        return Err(Stop::Undefined);
                    }
                    if ev.rust_memory {
                        return Err(Stop::Unsupported(
                            "Rust operation needs a matching memory helper".into(),
                        ));
                    }
                    return Err(Stop::Mismatch(format!("binary returns without {}", doing(ev)), None));
                }
                if halted {
                    return Err(Stop::Mismatch(
                        "binary returns where the source does not return".into(),
                        None,
                    ));
                }
                check_volatile(ctx, &cx, &m, usize::MAX)?;
                // (The binary has made every event and volatile access of the source.)
                if ctx.ub_release(k, m.vol_pos) {
                    return Err(Stop::Undefined);
                }
                // A transparent wrapper is a record in the source, but
                // returns exactly as the scalar stored at offset zero.
                if ret_ty != f.ty.ret {
                    ret = ret.map(|addr| cx.read_bytes(ctx, addr, p.bits(ret_ty) / 8));
                }
                if let Some(v) = ret
                    && let Some((_, set)) = crate::rust::tagged::thin_variant(p, ret_ty)
                {
                    let (ptr, _) = cx.borrow_result_word(ctx, v, 4, set);
                    prove_eq(ctx, ptr, m.regs[0], "Rust borrowed variant return address")?;
                } else if let Some(v) = ret
                    && crate::rust::native_slice_result(p, job.fid)
                {
                    // Check both words, including the observable pointer
                    // of an empty subslice. There is no hidden result slot.
                    let (ptr, len, active) = cx.slice_result_words(ctx, v, ret_ty);
                    let expected = active.map_or(len, |has_view| ctx.tm.ite(has_view, len, m.regs[1]));
                    prove_eq(ctx, expected, m.regs[1], "Rust slice return length")?;
                    // An unlocated literal has a private source address.
                    // Compare the actual bytes at the binary's address for
                    // a whole, nonempty literal. Subslice pointers remain
                    // observable, including those at the end of an array.
                    let what = "Rust slice return address";
                    if let Some((base, off)) = ctx.private_split(ptr)
                        && let Some(&sid) = cx.str_bases.get(&base)
                        && ctx.tm.as_const(off) == Some(0)
                        && let Some(n) = ctx.tm.as_const(len)
                        && n > 0
                        && n == p.strings[sid as usize].len() as u64
                        && let Some(check) = literal_pointer(ctx, job, &cx, (ptr, m.regs[0]), what)
                    {
                        check?;
                    } else {
                        prove_eq(ctx, ptr, m.regs[0], what)?;
                    }
                } else if let Some(v) = ret
                    && let Some(layout) = p.rust_data_enums.get(&ret_ty)
                {
                    prove_enum_result(ctx, job, &mut cx, &m, v, layout)?;
                } else if let Some(v) = ret
                    && let Some(fields) = crate::rust::tagged::native_word_pair(p, job.fid, ret_ty)
                {
                    // Under AAPCS-VFP each register bank starts at zero.
                    // In particular (u32, f32) and (f32, u32) both use
                    // r0 for the integer and s0 for the float.
                    let mut core = m.regs.iter();
                    let mut vfp = m.fregs.iter();
                    for field in fields {
                        let addr = ctx.tm.add_const(v, u64::from(field.offset));
                        let bits = p.bits(field.ty);
                        let value = cx.read_bytes(ctx, addr, bits / 8);
                        let regs = if job.hard && p.is_float(field.ty) {
                            &mut vfp
                        } else {
                            &mut core
                        };
                        let reg = *regs.next().unwrap();
                        let got = if crate::rust::tagged::boolean_scalar(p, field.ty) {
                            // A register pair returns an unextended i1. A Rust
                            // caller masks bit zero. An i1 in a memory result
                            // still occupies a full byte, checked below.
                            let bit = ctx.tm.trunc(reg, 1);
                            ctx.tm.zext(bit, bits)
                        } else {
                            ctx.tm.trunc(reg, bits)
                        };
                        if p.rust_non_null.contains_key(&field.ty) {
                            let valid = ctx.tm.nonzero(got);
                            let yes = ctx.tm.konst(1, 1);
                            prove_eq(ctx, yes, valid, "Rust NonNull slice result validity")?;
                        }
                        let expected = if field.offset == 4 && crate::rust::tagged::non_null_slice_option(p, ret_ty) {
                            // r0 was checked first. A zero address selects
                            // None and leaves the entire r1 unspecified.
                            let present = ctx.tm.nonzero(m.regs[0]);
                            ctx.tm.ite(present, value, got)
                        } else {
                            value
                        };
                        prove_eq(ctx, expected, got, &format!("Rust return field {}", field.name))?;
                    }
                } else if let Some(v) = ret
                    && crate::rust::tagged::tag_only(p, ret_ty)
                {
                    let tag = cx.read_bytes(ctx, v, 1);
                    let tag = ctx.tm.zext(tag, 32);
                    prove_eq(ctx, tag, m.regs[0], "Rust return discriminant")?;
                } else if let Some(v) = ret
                    && let Some(bytes) = crate::rust::tagged::pair_bytes(p, ret_ty)
                {
                    let tag_addr = ctx.tm.add_const(v, bytes as u64);
                    let tag = cx.read_bytes(ctx, tag_addr, 1);
                    // rustc returns {i1, i8}, {i16, i16} or {i32, i32}
                    // in separate registers. Only the low bits carry data.
                    let bits = bytes * 8;
                    let tag_bits = if bytes == 1 { 1 } else { bits };
                    let tag = ctx.tm.resize(tag, tag_bits, false);
                    // Under an explicit payload-only calling convention,
                    // verify the source tag against the declared variant.
                    // Never infer a convention by trying both registers.
                    let variant = p.rust.get(&job.fid).and_then(|a| a.return_variant);
                    let (got_tag, payload_reg) = match variant {
                        Some(v) => (ctx.tm.konst(tag_bits, v.tag()), m.regs[0]),
                        None => (ctx.tm.trunc(m.regs[0], tag_bits), m.regs[1]),
                    };
                    prove_eq(ctx, tag, got_tag, "Rust return discriminant")?;
                    // On a unit or None path the payload word is unspecified.
                    let value = cx.read_bytes(ctx, v, bytes);
                    let payload = ctx.tm.trunc(payload_reg, bits);
                    let present = ctx.tm.nonzero(tag);
                    let got = match p.rust_results.get(&ret_ty) {
                        None if p.rust_polls.contains_key(&ret_ty) => ctx.tm.ite(present, value, payload),
                        Some(&(_, err)) if crate::rust::tagged::unit(p, err) => ctx.tm.ite(present, value, payload),
                        Some(&(ok, _)) if crate::rust::tagged::unit(p, ok) => ctx.tm.ite(present, payload, value),
                        None => ctx.tm.ite(present, payload, value),
                        Some(_) => payload,
                    };
                    prove_eq(ctx, value, got, "Rust return payload")?;
                } else if let Some(v) = ret
                    && p.is_vector(ret_ty)
                {
                    // AAPCS32 §6.4 returns a 64-bit containerized vector in r0-r1
                    // and a 128-bit one in r0-r3, as if loaded from the address of
                    // its first lane.
                    // Under the hard-float variant, where the compiler applies it to
                    // vectors (GCC), they are d0, or d0-d1: s0-s3 word by word.
                    let words = p.size_of(ret_ty).unwrap_or(16) as usize / 4;
                    let vfp = job.hard && crate::hardfp::candidate(p, ret_ty).is_ok_and(|c| c.is_some());
                    // (A lane of 32 bits is one register; other lanes are parts of
                    // one or span two.)
                    let unit = if p.vector_lane_size(ret_ty) == Some(4) {
                        "lane"
                    } else {
                        "word"
                    };
                    for i in 0..words {
                        let (got, reg) = if vfp { (m.fregs[i], 's') } else { (m.regs[i], 'r') };
                        let a = ctx.tm.add_const(v, 4 * i as u64);
                        let want = cx.read_bytes(ctx, a, 4);
                        prove_eq(ctx, want, got, &format!("vector return {unit} {i} ({reg}{i})"))?;
                    }
                } else if let Some(v) = ret
                    && matches!(p.ty(ret_ty), Type::Record(_))
                {
                    // `v` is the address of the C-side result.  Compare the bits that hold values
                    // (padding is unspecified) with r0, or with the memory the caller provided.
                    let size = p.size_of(ret_ty).unwrap_or(0);
                    let mask = p.value_mask(ret_ty);
                    let native_layout = crate::rust::native_result_layout(p, job.fid, ret_ty);
                    let mut off = 0;
                    while off < size {
                        let mut n = (size - off).min(4);
                        if p.rust.contains_key(&job.fid) {
                            // Under both Rust and C calling conventions,
                            // avoid reading uninitialized padding along with
                            // a field. An altered field must give a concrete
                            // mismatch even when the enclosing word has a gap.
                            if mask[off as usize] == 0 {
                                off += 1;
                                continue;
                            }
                            n = (1..n).find(|i| mask[(off + i) as usize] == 0).unwrap_or(n);
                        }
                        let bits = (0..n).fold(0u64, |b, i| b | (mask[(off + i) as usize] as u64) << (8 * i));
                        let a = ctx.tm.add_const(v, off as u64);
                        let want = cx.read_bytes(ctx, a, n as u8);
                        let got = match job.ret_slot {
                            Some(slot) => {
                                let a = ctx.tm.add_const(slot, off as u64);
                                let mut init = image_init(job.image, m.mem.epoch, None);
                                ctx.mem_read(&m.mem, a, n as u8, &mut init)
                            }
                            // A homogeneous floating-point aggregate comes back in s0-s3 / d0-d3.
                            None if job.hard
                                && !native_layout
                                && crate::hardfp::hfa(p, ret_ty).is_ok_and(|h| h.is_some()) =>
                            {
                                ctx.tm.trunc(m.fregs[(off / 4) as usize], n as u8 * 8)
                            }
                            None => ctx.tm.extract(m.regs[0], off as u8 * 8, n as u8 * 8),
                        };
                        let k = ctx.tm.konst(n as u8 * 8, bits);
                        let (want, got) = (ctx.tm.and(want, k), ctx.tm.and(got, k));
                        prove_eq_as(
                            ctx,
                            want,
                            got,
                            &format!("bytes {off}..{} of the returned structure", off + n),
                            n == 4 && float_member_at(p, ret_ty, off),
                        )?;
                        off += n;
                    }
                    // The AAPCS does not require the callee to hand the result address back in r0
                    // (GCC does, clang does not), so r0 is not compared here.
                } else if let Some(v) = ret
                    && !job.result_unused
                    && job.hard
                    && p.is_float(ret_ty)
                {
                    // Under the hard-float convention a floating-point result is in s0 / d0.
                    let got = if ctx.tm.width(v) == 64 {
                        ctx.tm.concat(m.fregs[1], m.fregs[0])
                    } else {
                        m.fregs[0]
                    };
                    prove_eq_as(ctx, v, got, "return value", true)?;
                } else if let Some(v) = ret.filter(|_| !job.result_unused) {
                    let w = ctx.tm.width(v);
                    let float = p.is_float(ret_ty);
                    if p.rust_non_null.contains_key(&ret_ty) {
                        let valid = ctx.tm.nonzero(m.regs[0]);
                        let yes = ctx.tm.konst(1, 1);
                        prove_eq(ctx, yes, valid, "Rust NonNull result validity")?;
                    }
                    if crate::rust::nonzero::base(ret_ty).is_some() {
                        let raw = if w == 64 {
                            ctx.tm.concat(m.regs[1], m.regs[0])
                        } else {
                            ctx.tm.trunc(m.regs[0], w)
                        };
                        let valid = ctx.tm.nonzero(raw);
                        let yes = ctx.tm.konst(1, 1);
                        prove_eq(ctx, yes, valid, "Rust NonZero result validity")?;
                    }
                    if w < 32
                        && !crate::rust::tagged::boolean_scalar(p, ret_ty)
                        && p.rust.get(&job.fid).is_some_and(|a| a.narrow_abi)
                    {
                        let got = ctx.tm.trunc(m.regs[0], w);
                        prove_eq(ctx, v, got, "Rust narrow return value")?;
                    } else if w == 64 {
                        let got = ctx.tm.concat(m.regs[1], m.regs[0]);
                        prove_eq_as(ctx, v, got, "return value", float)?;
                    } else {
                        let expect = ctx.tm.resize(v, 32, p.is_signed(ret_ty));
                        if let Some((base, off)) = ctx.private_split(expect)
                            && let Some(&sid) = cx.str_bases.get(&base)
                            && let Some(o) = ctx.tm.as_const(off)
                            && let Some(ba) = ctx.unique_value(m.regs[0])
                            && let Some(rest) = job.env.prog.strings[sid as usize].get(o as usize..)
                        {
                            // A literal whose bytes are nowhere in the image as the source has them.
                            if !job.env.holds_literal(job.image, ba as u32, rest) {
                                return Err(Stop::Mismatch(
                                    format!(
                                        "return value: binary returns {ba:#x}, which does not hold the source's string literal"
                                    ),
                                    None,
                                ));
                            }
                        } else if !same_literal(ctx, job, expect, m.regs[0]) {
                            if float {
                                prove_eq_as(ctx, expect, m.regs[0], "return value", true)?;
                            } else {
                                eq_at_return(ctx, job, &cx, &mut esc, expect, m.regs[0], "return value")?;
                            }
                        }
                    }
                }
                if let Some(ct) = &job.ct {
                    ct_hooks::ct_return(ctx, job, &mut ct.borrow_mut(), &m, ret);
                }
                compare_world(
                    ctx,
                    job,
                    &cx.mem.world,
                    cx.mem.epoch,
                    &cx.mem.exposed,
                    &m,
                    "memory at return",
                    &mut |ctx, c, b, what| eq_at_return(ctx, job, &cx, &mut esc, c, b, what),
                )?;
                for r in (4..=11).chain([13]) {
                    let name = if r == 13 { "sp".to_string() } else { format!("r{r}") };
                    if r == 13
                        && let Some(d) = ctx.tm.const_diff(m.regs[13], job.regs[13])
                        && d != 0
                    {
                        return Err(Stop::Mismatch(
                            format!(
                                "stack pointer at return: the binary leaves it {} bytes from its value at entry",
                                d as u32 as i32
                            ),
                            None,
                        ));
                    }
                    prove_eq(
                        ctx,
                        job.regs[r],
                        m.regs[r],
                        &format!("callee-saved register {name} at return"),
                    )?;
                }
                // (A core without a floating-point unit has no s16-s31 for the caller to find
                // changed: see `Machine::set_core`.)
                for r in (16..32).filter(|_| !m.fp_absent()) {
                    prove_eq(
                        ctx,
                        job.fregs[r],
                        m.fregs[r],
                        &format!("callee-saved register s{r} at return"),
                    )?;
                }
                record_rt(ctx, job, &m, &rt_sites, &cx.rt_ended, k, ctl.init.is_some());
                job.rt_volatile.borrow_mut().extend(cx.rt_volatile.iter().copied());
                let res = path_result(ctx, &cx, &m);
                return Ok(SegEnd {
                    res,
                    cut: None,
                    cx,
                    m,
                    bound: esc.map.iter().map(|(b, v)| (*b, v.1, v.2)).collect(),
                    bound_dyn: esc.dynamic.iter().map(|(b, v)| (*b, v.0, v.1)).collect(),
                    rt_readers: Vec::new(),
                });
            }
        }
    }
    // The path ended in a call that does not return.
    if c_cut.is_some() {
        job.cut_miss.set((c_cut, None));
        return Err(cut_error("the binary stops where the source reaches a loop head"));
    }
    if k != cx.events.len() {
        return Err(Stop::Mismatch(
            "binary stops before the source's remaining calls".into(),
            None,
        ));
    }
    record_rt(ctx, job, &m, &rt_sites, &cx.rt_ended, k, ctl.init.is_some());
    job.rt_volatile.borrow_mut().extend(cx.rt_volatile.iter().copied());
    let res = path_result(ctx, &cx, &m);
    Ok(SegEnd {
        res,
        cut: None,
        cx,
        m,
        bound: esc.map.iter().map(|(b, v)| (*b, v.1, v.2)).collect(),
        bound_dyn: esc.dynamic.iter().map(|(b, v)| (*b, v.0, v.1)).collect(),
        rt_readers: Vec::new(),
    })
}

struct FuncOutcome {
    report: FuncReport,
    cov: BTreeSet<u32>,
    bytes: BTreeSet<u32>,
}

fn assembly_report(image: &Image, name: &str, addr: u32, status: Status, ranges: &[(u32, u32)]) -> FuncOutcome {
    FuncOutcome {
        report: FuncReport {
            name: name.to_string(),
            addr,
            size: image.func_at(addr & !1).map_or(0, |s| s.size),
            paths: matches!(status, Status::Proved) as usize,
            status,
            undefined_paths: 0,
            millis: 0,
            sat_calls: 0,
            conflicts: 0,
            work: 0,
            detail: None,
            modulo: Vec::new(),
            unconditional: false,
            cached: false,
            assumes: Vec::new(),
            given: None,
            hazards: Vec::new(),
            assembly: true,
            library: None,
            library_pending: None,
            given_align: 1,
            call_align: Vec::new(),
            given_no_snan: false,
            widen_non_snan: false,
            note: None,
            no_snan: false,
            constant_time: None,
            cert: Default::default(),
        },
        cov: BTreeSet::new(),
        bytes: ranges.iter().flat_map(|&(a, b)| a..b).collect(),
    }
}

/// The detail of a function that the run deadline (`Options::deadline`) left no time to start.
pub(crate) const NOT_STARTED: &str = "time limit; not started: run deadline reached";

impl FuncReport {
    /// The run deadline came before this function was started: nothing was checked.
    pub fn not_started(&self) -> bool {
        self.status.detail().starts_with(NOT_STARTED)
    }
}

fn run_deadline_reached(opts: &Options) -> bool {
    opts.deadline.is_some_and(|d| Instant::now() >= d)
}

/// The result of a function (or of its copy at `at`) that was not started.  Nothing
/// is claimed: no path, no coverage, and for a function checked as constant time
/// a claim that says it was not checked.
fn not_started(prog: &Program, image: &Image, env: &CEnv, fid: u32, at: Option<u32>, opts: &Options) -> FuncOutcome {
    let f = &prog.funcs[fid as usize];
    let own = env.func_addr[fid as usize];
    let addr = at.or(own).unwrap_or(0);
    let name = match at {
        Some(a) if own != Some(a) => copy_name(&f.name, a),
        _ => f.name.to_string(),
    };
    let mut o = assembly_report(image, &name, addr, Status::Bounded(NOT_STARTED.into()), &[]);
    o.report.addr = image.func_at(addr).map_or(addr, |s| s.addr);
    o.report.assembly = false;
    o.report.detail = Some(Box::new(crate::explain::FuncDetail {
        explanation: Some(crate::explain::report::limit_only("time limit")),
        paths: Vec::new(),
        skipped_paths: 0,
    }));
    if opts.ct_spec.as_ref().is_some_and(|s| s.marked(&f.name).is_some()) {
        o.report.constant_time = Some(ct_hooks::ct_unchecked(ct_hooks::CT_NOT_STARTED));
    }
    o
}

/// Use the same assembler for a whole body of basic assembly during
/// symbol resolution and for each address in the final report.
fn assembly_body(image: &Image, name: &str, addr: u32, text: &str) -> FuncOutcome {
    match crate::thumb::asm::parse(text) {
        Ok(src) => assembly_outcome(image, name, addr, assembly_compare(image, addr, &src)),
        Err(e) => assembly_report(image, name, addr, Status::Unsupported(format!("assembly: {e}")), &[]),
    }
}

/// The comparison of the routine at `addr` with the whole of the assembly text `src` (a
/// function of a C file made of assembly statements).
fn assembly_compare(
    image: &Image,
    addr: u32,
    src: &crate::thumb::asm::Source,
) -> Result<crate::thumb::asm::Matched, crate::thumb::asm::Fail> {
    // The older syntax (which GCC uses for inline assembly on processors without Thumb-2)
    // writes the flag-setting 16-bit instructions without the `s`.
    let lenient = !src.unified && image.thumb1_only();
    crate::thumb::asm::compare(image, &src.lines, addr & !1, lenient)
}

/// The outcome of the comparison `m` of the routine at `addr` with its assembly statements
/// (see `thumb::asm`):
/// PROVED when every instruction, branch target, literal and data byte of the binary is the
/// source's and the binary has nothing more, MISMATCH with the first difference otherwise.
fn assembly_outcome(
    image: &Image,
    name: &str,
    addr: u32,
    m: Result<crate::thumb::asm::Matched, crate::thumb::asm::Fail>,
) -> FuncOutcome {
    use crate::thumb::asm::Fail;
    let addr = addr & !1;
    let m = match m {
        Ok(m) => m,
        Err(Fail::Differs(why)) => return assembly_report(image, name, addr, Status::Mismatch(why), &[]),
        Err(Fail::Unsupported(why)) => {
            return assembly_report(image, name, addr, Status::Unsupported(format!("assembly: {why}")), &[]);
        }
    };
    // What the symbol covers beyond the source's statements: literals that were compared,
    // or padding.
    let end = addr + image.func_at(addr).map_or(0, |s| s.size);
    let mut ranges = m.ranges.clone();
    let mut a = m.end;
    while a < end {
        if m.ranges.iter().any(|r| a >= r.0 && a < r.1) {
            a += 1;
            continue;
        }
        let n = if a & 1 == 0 && a + 1 < end { 2 } else { 1 };
        let fill = image.read(a, n).is_some_and(|b| {
            b.iter().all(|&x| x == 0) || (n == 2 && matches!(u16::from_le_bytes([b[0], b[1]]), 0xbf00 | 0x46c0))
        });
        // (After an instruction that never falls through, whatever the compiler left there
        // is not reached from the routine; it is not counted as verified either.)
        if !fill && m.closed {
            a += n;
            continue;
        }
        if !fill {
            return assembly_report(
                image,
                name,
                addr,
                Status::Mismatch(format!(
                    "the binary has code or data at {a:#x} that the assembly source does not have"
                )),
                &[],
            );
        }
        ranges.push((a, a + n));
        a += n;
    }
    assembly_report(image, name, addr, Status::Proved, &ranges)
}

/// The routines of the assembly source files given: every label that is a function of the
/// image and that the C sources do not define.
fn assembly_files(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    opts: &Options,
    selection: &mut Selection<'_>,
) -> Vec<FuncOutcome> {
    use crate::thumb::asm::Item;
    let mut out = Vec::new();
    if opts.asm_sources.is_empty() {
        return out;
    }
    let mut entries: HashMap<&str, Vec<u32>> = HashMap::new();
    for sym in image.symbols.iter().filter(|s| s.kind == SymKind::Func) {
        entries.entry(&sym.name).or_default().push(sym.addr);
    }
    for addresses in entries.values_mut() {
        addresses.sort_unstable();
        addresses.dedup();
    }
    // An alias may select a routine whose first label and other definitions
    // use a different name. Retain all its definitions for the linker rules.
    let requested: HashSet<u32> = opts
        .only
        .iter()
        .filter_map(|n| entries.get(n.as_str()))
        .flatten()
        .copied()
        .collect();
    let mut selected = HashSet::new();
    // The routine at an address is the first label found for it, and that label of the
    // files after it: a name several files define is one the linker kept one definition of.
    let mut seen: HashMap<u32, (usize, String)> = HashMap::new();
    let mut found: Vec<Definition> = Vec::new();
    for (nfile, (file, text)) in opts.asm_sources.iter().enumerate() {
        let parsed = if opts.asm_plain.contains(file) {
            crate::thumb::asm::parse_plain(text)
        } else {
            crate::thumb::asm::parse(text)
        };
        let src = match parsed {
            Ok(s) => s,
            Err(e) => {
                eprintln!("cverif: warning: {file}: {e}; its routines are not verified");
                continue;
            }
        };
        // The same section may be present more than once in a raw image.
        // Match its named entries in address order. Keep a separate binding
        // and pool for each copy, including when only one name is requested.
        let mut copies = vec![(HashMap::new(), Vec::new())];
        for l in &src.lines {
            if let Item::Label(name) = &l.item
                && let Some(addresses) = entries.get(name.as_str())
                && addresses.len() > 1
            {
                if addresses.len() > copies.len() {
                    copies.resize_with(addresses.len(), || (HashMap::new(), Vec::new()));
                }
                for ((bindings, _), &addr) in copies.iter_mut().zip(addresses) {
                    bindings.insert(name.as_str(), addr);
                }
            }
        }
        let defined = |n: &str| {
            (prog.funcs.iter().enumerate())
                .any(|(i, f)| *f.name == *n && f.body.is_some() && env.func_addr[i].is_some())
        };
        // The older syntax (which GCC uses for inline assembly on processors without
        // Thumb-2) writes the flag-setting 16-bit instructions without the `s`.
        let lenient = !src.unified && image.thumb1_only();
        // The literal words of the routines compared so far, each with the index of its
        // statement, whose comparison succeeded: where the section's pool is placed after
        // a later routine, these words are the source's there (see
        // `thumb::asm::compare_in_section`).  Every routine is compared for this, also
        // those `--only` leaves out of the report.
        for i in 0..src.lines.len() {
            let Item::Label(name) = &src.lines[i].item else {
                continue;
            };
            let Some(addresses) = entries.get(name.as_str()) else {
                continue;
            };
            if defined(name) {
                continue;
            }
            for (copy, &addr) in addresses.iter().enumerate() {
                // Several names for one entry (aliases): one routine.
                match seen.get(&addr) {
                    Some((f, n)) if *f == nfile || n != name => continue,
                    _ => drop(seen.insert(addr, (nfile, name.clone()))),
                }
                let (bindings, placed) = &mut copies[copy];
                // Up to the next routine: a label that is a function at another address, or a
                // change of section.
                let mut j = i + 1;
                while j < src.lines.len() {
                    match &src.lines[j].item {
                        Item::Section => break,
                        Item::Label(n) if entries.get(n.as_str()).is_some_and(|v| !v.contains(&addr)) => break,
                        _ => j += 1,
                    }
                }
                // The words of the section not placed yet: those of statements after the last
                // `.ltorg` / `.pool` (or change of section, whose words go to another pool)
                // before this routine.  They are placed at this routine's first `.ltorg`, or
                // after it when nothing of the section follows it in the file (GNU `as` places
                // a section's last pool at the end of the file, after the section's last
                // statement).  A section entered again further on is not followed: its words
                // are not offered here, and a pool that holds them is a MISMATCH, never a
                // wrong PROVED.
                let since = (0..i)
                    .rev()
                    .find(|&k| matches!(src.lines[k].item, Item::Pool | Item::Section))
                    .map_or(0, |k| k + 1);
                let pending: Vec<u32> = (placed.iter())
                    .filter(|&&(k, _)| k >= since && k < i)
                    .map(|&(_, a)| a)
                    .collect();
                let flush_at_end = j == src.lines.len() || matches!(src.lines[j].item, Item::Section);
                let m = crate::thumb::asm::compare_in_section(
                    image,
                    &src.lines[i..j],
                    addr,
                    lenient,
                    &pending,
                    flush_at_end,
                    bindings,
                );
                if let Ok(m) = &m {
                    placed.extend(m.literals.iter().map(|&(k, a)| (i + k, a)));
                }
                if !opts.only.is_empty() {
                    if !requested.contains(&addr) {
                        continue;
                    }
                    // Consecutive source labels at this entry are aliases.
                    // A binary symbol alone does not select the routine.
                    for line in &src.lines[i..j] {
                        let Item::Label(label) = &line.item else { break };
                        if opts.only.contains(label)
                            && entries.get(label.as_str()).is_some_and(|v| v.contains(&addr))
                            && !defined(label)
                        {
                            selection.matched(label);
                            selected.insert(addr);
                        }
                    }
                }
                let display = if copy == 0 { name.clone() } else { copy_name(name, addr) };
                found.push(Definition {
                    addr,
                    file,
                    weak: src.weak.contains(name),
                    global: src.globals.contains(name),
                    outcome: assembly_outcome(image, &display, addr, m),
                });
            }
        }
    }
    // One result per address: that of the definition the linker kept.
    let mut at: HashMap<u32, usize> = HashMap::new();
    let mut groups: Vec<Vec<Definition>> = Vec::new();
    for d in found {
        if !opts.only.is_empty() && !selected.contains(&d.addr) {
            continue;
        }
        let g = *at.entry(d.addr).or_insert(groups.len());
        if g == groups.len() {
            groups.push(Vec::new());
        }
        groups[g].push(d);
    }
    out.extend(groups.into_iter().map(kept_definition));
    out
}

/// A definition of a routine in an assembly file, compared with the code the image has for
/// its name.
struct Definition<'a> {
    addr: u32,
    file: &'a str,
    /// Declared `.weak`.
    weak: bool,
    /// Declared `.global` and not `.weak`.
    global: bool,
    outcome: FuncOutcome,
}

/// The result for a routine that the assembly files `defs` each define, under one name: the
/// linker kept one of the definitions, and the binary must be that one.
///
/// Where one definition is global and every other is weak, the linker keeps the global one
/// whatever the order of the objects (as of two C definitions, one of them
/// `__attribute__((weak))`): the binary is compared with it alone, and code that is one of the
/// weak definitions is a MISMATCH.  Otherwise the sources do not say which was kept (of weak
/// definitions the first object linked wins; of two global ones only one was linked, and so of
/// labels that are neither): the result is PROVED when the binary is, instruction for
/// instruction, one of them, and the first one's difference when it is none.
fn kept_definition(mut defs: Vec<Definition>) -> FuncOutcome {
    if defs.len() == 1 {
        return defs.pop().unwrap().outcome;
    }
    for d in &mut defs {
        d.global &= !d.weak;
    }
    let proved = |d: &Definition| d.outcome.report.status == Status::Proved;
    let global = defs.iter().position(|d| d.global);
    let rest_weak = defs.iter().filter(|d| d.weak).count() == defs.len() - 1;
    let n = defs.len();
    if let (Some(g), true) = (global, rest_weak) {
        let other = defs.iter().find(|d| d.weak && proved(d)).map(|d| d.file.to_string());
        let mut o = defs.swap_remove(g);
        match (&mut o.outcome.report.status, other) {
            (Status::Proved, _) => o.outcome.report.note = Some(format!("the definition of {}", o.file)),
            (Status::Mismatch(why), Some(other)) => {
                why.push_str(&format!(
                    " (compared with the definition of {}, which is not weak; the binary has the weak one of {other})",
                    o.file
                ));
            }
            (Status::Mismatch(why) | Status::Unsupported(why), _) => {
                why.push_str(&format!(" (the definition of {}, which is not weak)", o.file));
            }
            _ => {}
        }
        return o.outcome;
    }
    let k = defs.iter().position(proved).unwrap_or(0);
    let mut o = defs.swap_remove(k);
    match &mut o.outcome.report.status {
        Status::Proved => o.outcome.report.note = Some(format!("the definition of {}", o.file)),
        Status::Mismatch(why) | Status::Unsupported(why) => {
            why.push_str(&format!(
                " (the definition of {}; the binary is none of the {n} definitions the sources have)",
                o.file
            ));
        }
        _ => {}
    }
    o.outcome
}

/// Where the inline assembly statements of `f` that are compared as blocks (see
/// `c::ast::AsmBlock`) are in its machine code: each must be there exactly once, instruction
/// for instruction, with some register in place of its operand.  Also the bytes they occupy.
#[allow(clippy::type_complexity)]
fn locate_blocks(
    image: &Image,
    f: &crate::c::ast::Func,
    sym: &crate::image::Symbol,
) -> Result<(HashMap<u32, (String, Option<u8>, u32)>, Vec<(u32, u32)>), String> {
    let (mut blocks, mut bytes) = (HashMap::new(), Vec::new());
    for b in &f.asm_blocks {
        let regs: Vec<Option<u8>> = match (b.operand, b.low || image.thumb1_only()) {
            (false, _) => vec![None],
            (true, true) => (0..8).map(Some).collect(),
            (true, false) => (0..13).chain([14]).map(Some).collect(),
        };
        let mut found = Vec::new();
        for r in regs {
            let text = crate::c::parse::asm_operand(&b.text, &format!("r{}", r.unwrap_or(0)));
            let src = crate::thumb::asm::parse(&text).map_err(|e| format!("inline assembly {}: {e}", b.name))?;
            let lenient = !src.unified && image.thumb1_only();
            for a in (sym.addr..sym.addr + sym.size).step_by(2) {
                if !image.is_data_in_code(a)
                    && let Ok(m) = crate::thumb::asm::compare(image, &src.lines, a, lenient)
                {
                    found.push((a, r, m));
                }
            }
        }
        let [(a, r, m)] = &found[..] else {
            return Err(format!(
                "inline assembly {}: {} in the code of {}",
                b.name,
                if found.is_empty() {
                    "these instructions are not"
                } else {
                    "these instructions are more than once"
                },
                f.name
            ));
        };
        if b.sets_sp && *a != sym.addr {
            return Err(format!(
                "inline assembly {}: not the first thing the binary's {} does",
                b.name, f.name
            ));
        }
        let first_end = m.ranges.first().map_or(*a, |r| r.1);
        for &(lo, _) in m.ranges.iter().filter(|r| r.0 > *a && r.0 < m.end) {
            blocks
                .entry(lo)
                .or_insert(("<the middle of an assembly statement>".to_string(), None, lo));
        }
        blocks.insert(*a, (b.name.to_string(), *r, if b.sets_sp { first_end } else { *a }));
        bytes.extend(m.ranges.iter().copied());
    }
    Ok((blocks, bytes))
}

/// Verify one function.  Calls to functions that are verified on their own are first
/// compared as events; where that fails because the compiler did not treat a callee as a
/// black box (it inlined it, or relied on what it does), that callee is followed on both
/// sides instead, and as a last resort every callee is, as far as the budget goes.
/// The build facts a proof may rely on where the image does not record them, each read the
/// way that asks least of the binary first: (what the proof states it relied on, the
/// `c::exec::STRICT_*` bit that reads it the way that asks most, the first reading, the
/// other), see `verify_function`.
const BUILD_GUESSES: [(&str, u8, &str, &str); 5] = [
    (
        "strict-aliasing",
        crate::c::exec::STRICT_ISO_ALIASING,
        "accesses through incompatible types never meet (the compilers' aliasing rule beyond ISO C's effective types)",
        "only ISO C's effective-type rules hold",
    ),
    (
        OVERFLOW_ASSUMPTION,
        crate::c::exec::STRICT_WRAP,
        "signed overflow is undefined",
        "signed overflow wraps around (-fwrapv)",
    ),
    (
        CONTRACTION_GUESS,
        crate::c::exec::STRICT_NO_CONTRACT,
        "floating-point expressions may be contracted",
        "they may not (-ffp-contract=off)",
    ),
    (
        ALIASING_GUESS,
        crate::c::exec::STRICT_TYPELESS,
        "accesses through incompatible types do not meet (strict aliasing)",
        "they may (-fno-strict-aliasing)",
    ),
    (
        OUTPUT_GUESS,
        crate::c::exec::STRICT_NO_BUILTIN,
        "printf and the other output functions are the compiler's built-ins (a hosted build)",
        "they are not (-ffreestanding or -fno-builtin; say which build it is with -fhosted, -ffreestanding or --options)",
    ),
];

/// What a proof that needed the compilers' aliasing model only in code GCC is known to have
/// built with strict aliasing relied on: GCC's rule, which the units' options (recorded, or
/// given on cverif's command line) turn on (see `c::GccFacts::aliasing`).  Not verified
/// again: a fact of the build, not a guess.
pub const GCC_ALIASING: &str = "strict-aliasing (GCC's rule: the units' options turn it on)";

/// What a proof that assumed something because of the types of accesses (strict aliasing),
/// in a program some of whose units' options are not recorded, relied on: it is verified
/// again without any type-based rule (see `verify_function`), and the result never states
/// it.
const ALIASING_GUESS: &str = "strict aliasing (options not recorded)";

/// What the result of a function rests on where the source it was compared with is of a
/// unit that names something the compiler decides (`__GNUC__`, the type behind `int32_t`...)
/// and has no record of its compiler, nor `--compiler`: the unit is read as built by `c`,
/// the one compiler the image names, which nothing of the unit's own says (see
/// `c::unit_compiler`).
fn assumed_compiler(c: crate::c::target::Compiler) -> String {
    format!("{} {ASSUMED_COMPILER}", c.name())
}

/// How the assumption of `assumed_compiler` ends, after the compiler's name: a MISMATCH
/// that rests on it says so on its line too.
pub const ASSUMED_COMPILER: &str = "built its unit, which has no record of its compiler: the only one the image names";

/// What a proof that fused products in a unit where nothing records whether contraction is
/// allowed relied on: it is verified again with contraction off there (see
/// `verify_function`), and the result never states it.
const CONTRACTION_GUESS: &str = "floating-point contraction allowed";

/// Verify a function: see `verify_aligned`.  An outcome that a wall-clock deadline may have
/// decided says `time limit` (see `clock_labelled`).
fn verify_function(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    let budget = opts.for_function(Instant::now());
    clock_labelled(|| verify_aligned(prog, image, env, fid, &budget))
}

/// `o` was verified under the reading of an unknown build fact that asks least of the binary
/// (signed overflow undefined, ...), and relied on it (`assumption`, which it names); `again`
/// is the same function verified under the reading that asks most (`-fwrapv`, ...), whose
/// paths include every path of the first with the same values, and more (what the first
/// excludes as undefined behaviour the second gives a meaning): what proves the second proves
/// the first.  cverif does not know which reading the build made (the image does not record
/// it), so the result is the weaker of the two, as for the readings of the source (see
/// `readings`): proved only if proved under both, and then nothing is assumed of the build.
/// Proved under the first only, it is INCONCLUSIVE (not_sure), naming both, also where the
/// second is BOUNDED: a BOUNDED result that does not say it is a proof under one reading
/// only hides why the function is not proved (issue #132: a function GCC compiled relying on
/// strict aliasing, BOUNDED with "0 paths proved" where the binary differs, under
/// `-fno-strict-aliasing`, at a call whose callee the budget could not follow).  BOUNDED
/// under both, it is the weaker of the two: no difference found within the bounds under
/// either.
///
/// When the verdicts agree, keep the second run's evidence together.  Even equal verdicts
/// can have different path counts, explanations, callees and coverage (issue #170).
fn both_ways(o: &mut FuncOutcome, mut again: FuncOutcome, assumptions: &[&str], first: &str, other: &str) {
    let agreed = matches!(
        (&o.report.status, &again.report.status),
        (Status::Proved, Status::Proved) | (Status::Bounded(_), Status::Bounded(_))
    );
    let only_first_bounded = matches!(o.report.status, Status::Bounded(_)) && again.report.status == Status::Proved;
    if agreed || only_first_bounded {
        // Keep the first run's bounded verdict and paths when only it ran out of budget.
        // In either case the constant-time check must cover the second run's paths, or
        // declare the result unsettled if that check is missing.
        let missing_check = o.report.constant_time.is_some() && again.report.constant_time.is_none();
        if only_first_bounded || missing_check {
            ct_strictest(o, again.report.constant_time.take(), other);
        } else {
            std::mem::swap(o, &mut again);
        }
        for x in again.report.assumes {
            if !o.report.assumes.contains(&x) {
                o.report.assumes.push(x);
            }
        }
    } else {
        let a = &again.report.status;
        o.report.status = Status::Inconclusive(format!(
            "not_sure: proved where {first}, but where {other}: {}: {}",
            a.label(),
            a.detail()
        ));
        o.cov.clear();
        o.bytes.clear();
        ct_hooks::ct_unsettled(&mut o.report);
    }
    o.report.assumes.retain(|a| !assumptions.contains(&a.as_str()));
    o.report.millis += again.report.millis;
    o.report.sat_calls += again.report.sat_calls;
    o.report.conflicts += again.report.conflicts;
    o.report.work += again.report.work;
    o.report.cert.add(&again.report.cert);
}

/// Whether two constant-time results say the same to every caller: the claim, and all that
/// callers' checks and claims read of it (see `ct_hooks::ct_auto` and `ct_callees`).
fn ct_same_summary(a: &crate::ct::Outcome, b: &crate::ct::Outcome) -> bool {
    let rests = |o: &crate::ct::Outcome| o.rests_on.iter().map(|r| r.0.clone()).collect::<BTreeSet<String>>();
    a.claim == b.claim
        && rests(a) == rests(b)
        && a.needs == b.needs
        && a.later == b.later
        && a.dirty == b.dirty
        && a.dirty_params == b.dirty_params
        && a.nonnull_stores == b.nonnull_stores
        && a.store_masks == b.store_masks
        && a.fixed_stores == b.fixed_stores
        && a.writes == b.writes
        && a.assumed_written == b.assumed_written
        && a.wants_written == b.wants_written
        && a.fatal == b.fatal
        && a.assumed_clean == b.assumed_clean
        && a.public_return == b.public_return
        && a.return_word == b.return_word
        && a.used_words == b.used_words
        && a.assumed_public_return == b.assumed_public_return
        && a.assumed_public == b.assumed_public
}

/// Where `both_ways` keeps the first report, use the check made under the reading that
/// asks most (`again`).  Even when both verdicts agree, the checks need not.  The first
/// reading took the paths it excludes as undefined (signed overflow, which `-fwrapv`
/// gives a meaning) for paths no run takes, and its check never
/// saw what the binary does on them, a branch on a secret, a secret given to a callee or left
/// in memory.  The second's paths are every path of the first with the same values, and
/// more: what its check establishes holds under either reading, and what it records (the
/// callees given secrets, what is left in memory, ...) is what callers must be checked
/// against.  Kept, the first's claim was "constant time" for a function that, built with
/// `-fwrapv`, gives a secret to a callee that branches on it, and its callers' claims rested
/// on it.  A second run with no check at all establishes nothing.
fn ct_strictest(o: &mut FuncOutcome, again: Option<crate::ct::Outcome>, other: &str) {
    if o.report.constant_time.is_none() {
        return;
    }
    match again {
        Some(c) => o.report.constant_time = Some(c),
        None => {
            if let Some(c) = &mut o.report.constant_time {
                c.claim = "inconclusive";
                c.note = format!("constant time not checked where {other}");
            }
            if matches!(o.report.status, Status::Proved | Status::Bounded(_)) {
                o.report.status = Status::Inconclusive(format!("not_sure: constant time not checked where {other}"));
                o.cov.clear();
                o.bytes.clear();
            }
        }
    }
}

/// Run `run`, and if a wall-clock deadline was reached meanwhile (a solver query given up on
/// because of it, or a check of `Ctx::check_deadline`; see `timing::clocked`), make its
/// outcome say `time limit`.  Everything else an outcome rests on is a function of the inputs
/// and the options (the work limit is counted, not timed): this is the one way the same run
/// can end otherwise, and it is said, so that the cache does not keep the outcome
/// (`Cache::put`) and the reader knows not to expect it again.  A proof stands however long
/// it took, and a difference comes with an input that shows it: those are left as they are.
fn clock_labelled(run: impl FnOnce() -> FuncOutcome) -> FuncOutcome {
    let (mut o, struck) = crate::timing::clocked(run);
    if struck {
        time_limited(&mut o.report, false);
        // No path explored says nothing about timing: the claim is not a bounded one.
        let r = &mut o.report;
        if r.paths == 0
            && matches!(r.status, Status::Bounded(_))
            && let Some(c) = r.constant_time.as_mut().filter(|c| c.claim == "bounded")
        {
            c.claim = "inconclusive";
            c.note = "constant time not checked: time limit reached before any path was explored".into();
        }
    }
    o
}

/// Make an outcome that a wall-clock deadline may have decided say `time limit` (see
/// `clock_labelled`); a `MISMATCH` as well with `mismatch` (where the clock decided whether
/// it stands, not what it shows).
fn time_limited(r: &mut FuncReport, mismatch: bool) {
    let bounded = matches!(r.status, Status::Bounded(_));
    match &mut r.status {
        Status::Bounded(why) | Status::Inconclusive(why) | Status::Unsupported(why) => {
            *why = crate::timing::time_limited(why, bounded);
        }
        Status::Mismatch(why) if mismatch => *why = crate::timing::time_limited(why, false),
        _ => return,
    }
    if bounded && let Some(e) = r.detail.as_mut().and_then(|d| d.explanation.as_mut()) {
        e.reason = "time limit".into();
    }
}

/// Verify a function: see `verify_contracted`, and below for the stack pointer's low bits.
fn verify_aligned(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    let was = UNPLACED.with(|u| u.replace(false));
    let first = verify_contracted(prog, image, env, fid, opts);
    // (A `BOUNDED` first verdict too where a call's argument was the address of a local that
    // the binary placed by rounding (`UNPLACED`): comparing the calls then failed, and
    // following the callees instead ran out of budget.  Which functions are split decides
    // what can be proved, never whether a proof holds.)
    let unplaced = UNPLACED.with(|u| u.replace(was)) && matches!(first.report.status, Status::Bounded(_));
    if !(unplaced
        || matches!(
            first.report.status,
            Status::Mismatch(_) | Status::Inconclusive(_) | Status::Unsupported(_)
        ))
        || opts.sp_phase.is_some()
        || opts.dump != 0
    {
        return first;
    }
    let Some(bits) = realigns(image, env, fid, opts) else {
        return first;
    };
    // The procedure call standard keeps the stack pointer a multiple of 8 at a public
    // interface, no more: a local aligned on 16 bytes or more is placed by rounding a
    // stack address down at run time (`bic rN, rN, #15`), and where it lands relative to
    // the entry stack pointer depends on the bits of that pointer above bit 2.  So the
    // function is verified once for each value those bits can have, the stack pointer being
    // a multiple of `2^bits` plus 0, 8, ..., `2^bits - 8`: in each case the local is at a
    // fixed place in the frame.  The cases together are every stack pointer the
    // convention allows, so the function is proved if each case is, and a difference in
    // one is a difference.
    let cases = 1u32 << (bits - 3);
    let mut out: Option<FuncOutcome> = None;
    let mut assumes: Vec<String> = Vec::new();
    let mut hazards: Vec<crate::sym::Hazard> = Vec::new();
    let mut cost = (
        first.report.millis,
        first.report.sat_calls,
        first.report.conflicts,
        first.report.work,
    );
    for k in 0..cases {
        let o = verify_contracted(
            prog,
            image,
            env,
            fid,
            &Options {
                sp_phase: Some((bits, 8 * k)),
                ..opts.clone()
            },
        );
        cost = (
            cost.0 + o.report.millis,
            cost.1 + o.report.sat_calls,
            cost.2 + o.report.conflicts,
            cost.3 + o.report.work,
        );
        let proved = o.report.status == Status::Proved;
        for a in &o.report.assumes {
            if !assumes.contains(a) {
                assumes.push(a.clone());
            }
        }
        // (An access below the stack pointer in any case is one of the function's.)
        for h in &o.report.hazards {
            if !hazards.contains(h) {
                hazards.push(*h);
            }
        }
        if !proved {
            // (A case not proved gives the verdict: a difference, or an open question,
            // which the first verdict, found without the cases, does not settle either.
            // Where that was `BOUNDED`, it stands unless a case differs: what it explored
            // covers every case.)
            out = (!unplaced || matches!(o.report.status, Status::Mismatch(_))).then_some(o);
            break;
        }
        out.get_or_insert(o);
    }
    let mut out = out.unwrap_or(first);
    if out.report.status == Status::Proved {
        out.report.assumes = assumes;
        hazards.sort();
        out.report.hazards = hazards;
    }
    (
        out.report.millis,
        out.report.sat_calls,
        out.report.conflicts,
        out.report.work,
    ) = cost;
    out
}

/// The number of low bits of the stack pointer the function rounds a stack address down
/// to (4 to 6: a local aligned on 16 to 64 bytes), if its code does that: a `bic` of the
/// low bits, an `and` with their complement, a `bfc` of them, or a logical shift right
/// followed by a shift left by the same amount.  (It only chooses the functions the
/// verifier splits on the bits of the stack pointer, which is sound whatever it says: see
/// `verify_function`.)
fn realigns(image: &Image, env: &CEnv, fid: u32, opts: &Options) -> Option<u8> {
    use crate::thumb::decode::{DpOp, Op, Operand, Shift, decode};
    let sym = (opts.at.or(env.func_addr[fid as usize])).and_then(|a| image.func_at(a))?;
    let start = sym.addr & !1;
    let end = start.saturating_add(sym.size.min(1 << 16));
    let mut best = 0u8;
    let mut shifted = Vec::new();
    let mut pc = start;
    while pc < end {
        let Some(bytes) = image.read(pc, 4).or_else(|| image.read(pc, 2)) else {
            break;
        };
        let Some(insn) = decode(bytes, pc, false) else {
            pc += 2;
            continue;
        };
        if let Op::Bfc { lsb: 0, width, .. } = insn.op
            && (4..=6).contains(&width)
        {
            best = best.max(width);
        }
        if let Op::Dp { op, src, rd, .. } = insn.op {
            let k = match (op, src) {
                (DpOp::Bic, Operand::Imm { value, .. }) if value.wrapping_add(1).is_power_of_two() => {
                    value.trailing_ones() as u8
                }
                (DpOp::And, Operand::Imm { value, .. }) if (!value).wrapping_add(1).is_power_of_two() => {
                    (!value).trailing_ones() as u8
                }
                // (The register a shift right by `amount` wrote, shifted back left.)
                (
                    DpOp::Mov,
                    Operand::Reg {
                        shift: Shift::Lsr,
                        amount,
                        ..
                    },
                ) => {
                    if let Some(rd) = rd {
                        shifted.push((rd, amount));
                    }
                    0
                }
                (
                    DpOp::Mov,
                    Operand::Reg {
                        shift: Shift::Lsl,
                        amount,
                        rm,
                    },
                ) if shifted.contains(&(rm, amount)) => amount,
                _ => 0,
            };
            if (4..=6).contains(&k) {
                best = best.max(k);
            }
        }
        pc += insn.len as u32;
    }
    (best >= 4).then_some(best)
}

/// Verify a function; where the source run as written (every product rounded on its own)
/// differs from the binary and the source has sums the build lets the compiler contract
/// (C11 6.5p8; with `-ffp-contract=fast`, any product that flows into a sum), run it again
/// with products fused (see `CExec::contraction`).  Each sum of each path is then read with a
/// product fused or with none (`Ctx::contract_point`): with the product the plan names (the
/// left one of two, then the right one) unless the machine code was seen to compute another
/// of the sum's values, and with another one where the path fails (`Ctx::flip_contract`).
/// The compiler chose; a binary that is the source under such choices is the source.  (Also
/// where the prover could not decide: a product by 2 fused with a sum is the sum of two sums
/// but for overflow, where both are infinite, which the prover cannot see through functions
/// it knows nothing about.)  As for the orders of evaluation, a difference is one under
/// every plan, and a plan under which nothing could be decided leaves the question open.
fn verify_contracted(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    let outer = CONTRACT_SEEN.with(|m| m.replace(0));

    let mut first = verify_orders(prog, image, env, fid, opts);
    let seen = CONTRACT_SEEN.with(|m| m.replace(outer));
    if !matches!(first.report.status, Status::Mismatch(_) | Status::Inconclusive(_))
        || seen == 0
        || opts.contract != crate::sym::CONTRACT_NONE
        || opts.dump != 0
    {
        return first;
    }
    let mut plans = vec![crate::sym::CONTRACT_LEFT];
    if seen & crate::sym::CONTRACT_SEEN_TWO != 0 {
        plans.push(crate::sym::CONTRACT_RIGHT);
    }
    let mut undecided: Option<FuncOutcome> = None;
    let mut chosen: Option<FuncOutcome> = None;
    for contract in plans {
        let other = verify_orders(
            prog,
            image,
            env,
            fid,
            &Options {
                contract,
                ..opts.clone()
            },
        );
        first.report.millis += other.report.millis;
        first.report.sat_calls += other.report.sat_calls;
        first.report.conflicts += other.report.conflicts;
        first.report.work += other.report.work;
        if other.report.status == Status::Proved {
            chosen = Some(other);
            break;
        }
        if !matches!(other.report.status, Status::Mismatch(_)) && undecided.is_none() {
            undecided = Some(other);
        }
    }
    // (A first verdict that is itself undecided stands unless a plan proves the function.)
    if !matches!(first.report.status, Status::Mismatch(_)) {
        undecided = None;
    }
    if let Some(mut other) = chosen.or(undecided) {
        other.report.millis = first.report.millis;
        other.report.sat_calls = first.report.sat_calls;
        other.report.conflicts = first.report.conflicts;
        other.report.work = first.report.work;
        first = other;
    }
    first
}

fn verify_orders(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    let outer = ORDER_SEEN.with(|m| m.replace(0));
    let mut first = verify_in_order(prog, image, env, fid, opts);
    let seen = ORDER_SEEN.with(|m| m.replace(outer));
    // The language leaves some orders of evaluation open, and the compiler chose: a binary
    // that differs from the source run in one order is the source's all the same if it is
    // the source run in another.  The other orders are tried where they could be told apart.
    if matches!(first.report.status, Status::Mismatch(_)) && seen != 0 && opts.order == 0 && opts.dump == 0 {
        let mut orders: Vec<u8> = (1..32u8).filter(|o| o & !seen == 0).collect();
        orders.sort_by_key(|o| (o.count_ones(), *o));
        // A difference is one in every order: an order in which nothing could be decided
        // leaves the question open, and that is then the verdict.
        let mut undecided: Option<FuncOutcome> = None;
        let mut chosen: Option<FuncOutcome> = None;
        for order in orders.into_iter().take(ORDERS_TRIED) {
            let other = verify_in_order(
                prog,
                image,
                env,
                fid,
                &Options {
                    order,
                    merge: false,
                    ..opts.clone()
                },
            );
            first.report.millis += other.report.millis;
            first.report.sat_calls += other.report.sat_calls;
            first.report.conflicts += other.report.conflicts;
            first.report.work += other.report.work;
            if other.report.status == Status::Proved {
                chosen = Some(other);
                break;
            }
            if !matches!(other.report.status, Status::Mismatch(_)) && undecided.is_none() {
                undecided = Some(other);
            }
        }
        if let Some(other) = chosen.or(undecided) {
            let spent = (
                first.report.millis,
                first.report.sat_calls,
                first.report.conflicts,
                first.report.work,
            );
            first = other;
            (
                first.report.millis,
                first.report.sat_calls,
                first.report.conflicts,
                first.report.work,
            ) = spent;
        }
        ORDER_SEEN.with(|m| m.set(outer));
    }
    first
}

/// Orders of evaluation tried after the usual one before a difference is reported.
const ORDERS_TRIED: usize = 15;

thread_local! {
    /// The kinds of expression (`sym::ORDER_*`) where the order of evaluation could be told
    /// apart in the attempts of the function being verified.
    static ORDER_SEEN: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    /// What the source of the function being verified offered to contract in its attempts
    /// (`sym::CONTRACT_SEEN_*`).
    static CONTRACT_SEEN: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// A loop unrolled four ways with one conditional instruction per
/// element opens at least sixteen paths per group when the tests are
/// independent. This scan only chooses which proof to try first.
fn predicated_loop(image: &Image, s: &crate::image::Symbol) -> bool {
    use crate::thumb::decode::{Cond, Op, decode};
    let Some(code) = image.read(s.addr, s.size) else {
        return false;
    };
    let mut sites = [None; 4];
    let mut skips = [None; 3];
    let mut offset = 0;
    while let Some(bytes) = code.get(offset..) {
        let pc = s.addr.wrapping_add(offset as u32);
        let Some(insn) = decode(bytes, pc, false) else { break };
        match insn.op {
            Op::It { mask: 8, .. } => {
                sites.rotate_left(1);
                sites[3] = Some(pc);
            }
            Op::B { target, .. } if target >= s.addr && sites[0].is_some_and(|at| target <= at) => return true,
            // Thumb-1 uses a branch over a single halfword instead of
            // IT. The fourth test can jump back to the last store.
            Op::B { cond, target } if cond != Cond::Al && target == pc.wrapping_add(4) && insn.len == 2 => {
                skips.rotate_left(1);
                skips[2] = Some((pc, cond));
            }
            Op::B { cond, target }
                if target >= s.addr && skips.iter().all(|s| s.is_some_and(|(at, c)| target <= at && c == cond)) =>
            {
                return true;
            }
            _ => {}
        }
        offset += insn.len as usize;
    }
    false
}

fn verify_in_order(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    let run = |opts: &Options| {
        guarded(prog, env, fid, opts, || {
            // (For the tests of `guarded`.)
            if std::env::var("CVERIF_TEST_PANIC").is_ok_and(|n| n == *prog.funcs[fid as usize].name) {
                panic!("requested by CVERIF_TEST_PANIC");
            }
            verify_ct(prog, image, env, fid, opts)
        })
    };
    // (A dump shows what each path computes: one path per way through, then.)
    if !opts.merge || opts.dump > 0 {
        return run(&Options {
            merge: false,
            ..opts.clone()
        });
    }
    if opts.merge_only {
        let merged = run(&Options {
            merge: true,
            ..opts.clone()
        });
        // (A difference is only ever reported from an exploration path by path, whose
        // counterexample names one way through the function.)
        if !matches!(merged.report.status, Status::Mismatch(_)) {
            return merged;
        }
        return run(&Options {
            merge: false,
            ..opts.clone()
        });
    }
    // Rustc unrolls byte transformations with short conditionals. Try
    // the merged proof first there, with the same share it would get as
    // a retry. A failure still leaves the full path-by-path budget and
    // only that exploration can report a difference.
    let try_merged = || {
        run(&Options {
            work_limit: opts.work_limit / MERGE_SHARE,
            ..opts.clone()
        })
    };
    let prefer_merge = opts.ct_spec.is_none()
        && prog.rust.contains_key(&fid)
        && prog.funcs[fid as usize]
            .body
            .as_ref()
            .is_some_and(|b| b.blocks.len() > 1)
        && opts
            .at
            .or(env.func_addr[fid as usize])
            .and_then(|a| image.func_at(a))
            .is_some_and(|s| predicated_loop(image, s));
    let mut early = prefer_merge.then(try_merged);
    if let Some(proved) = early.take_if(|o| o.report.status == Status::Proved) {
        return proved;
    }
    // Merging conditional regions trades paths for larger terms, and what is then asked of
    // the prover at once can be harder than the paths were one by one; a few things are
    // also only recognised on a path that pins a value down.  So the exploration path by
    // path normally comes first, with the whole budget, and its verdict stands whenever it is one:
    // a proof, a difference, something unsupported. Only where it runs out of budget and
    // at least two thirds of the paths it opened were opened at regions that merging joins
    // does an exploration with merging get a share of the budget on top (measured on
    // MicroPython: every function merging proves is of that kind, one function in ten of
    // those left open is, and trying it on all of them cost a fifth of the run time for
    // nothing).  It counts if it is a proof, or if neither is complete and it got further.
    MERGED.with(|m| m.set((0, 0)));
    let plain = run(&Options {
        merge: false,
        ..opts.clone()
    });
    let (mergeable, forks) = MERGED.with(|m| m.replace((0, 0)));
    let open = matches!(plain.report.status, Status::Bounded(_) | Status::Inconclusive(_));
    if std::env::var_os("CVERIF_DEBUG").is_some() {
        eprintln!("policy: {mergeable} of {forks} forks at regions merging joins; open {open}");
    }
    if early.is_none() && (!open || mergeable * 3 < forks * 2 || mergeable == 0) {
        return plain;
    }
    let merged = early.unwrap_or_else(try_merged);
    let further = |o: &FuncOutcome| o.cov.len() + o.bytes.len();
    let both_bounded =
        matches!(merged.report.status, Status::Bounded(_)) && matches!(plain.report.status, Status::Bounded(_));
    let better = merged.report.status == Status::Proved || (both_bounded && further(&merged) > further(&plain));
    let (mut kept, other) = if better { (merged, plain) } else { (plain, merged) };
    kept.report.millis += other.report.millis;
    kept.report.sat_calls += other.report.sat_calls;
    kept.report.conflicts += other.report.conflicts;
    kept.report.work += other.report.work;
    kept
}

/// The proof cut at joins gets this fraction of a function's work budget on top of it (the
/// whole of it: a function large enough to need the cuts pays for sampling paths to each of
/// its joins before the segments).
const JOIN_SHARE: u64 = 1;

/// The exploration with merged regions gets this fraction of a function's work budget.
const MERGE_SHARE: u64 = 4;

thread_local! {
    /// The functions the image has at several addresses, for the function being verified
    /// on this thread: (address, name) of every copy.
    static COPIES: std::cell::RefCell<Vec<(u32, String)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Of the current function's exploration path by path: paths opened at regions that
    /// merging joins, and paths opened in all (see `verify_function`).
    static MERGED: std::cell::Cell<(u32, u32)> = const { std::cell::Cell::new((0, 0)) };
    /// Where the last panic of this thread happened and what it said (see `guarded`).
    static LAST_PANIC: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// This thread is inside `guarded`: its panics are caught and reported there.
    static GUARDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What the verification of a function keeps on its thread while it runs, apart from what
/// it owns (terms, solver, paths): the modes it is read under and what its attempts have
/// noted for the next one.
///
/// A verification can end by unwinding from wherever it builds a term (its cap on terms,
/// memory running out: `mem::answer`) and, where the verifier has a defect, from anywhere
/// (`internal_error`), and its thread goes on: with the same function once more
/// (`mem::second_turn`), with the rest of the function that was verifying this one, with
/// the next function.  None of them may see what the one given up left here, so
/// `caught_limit` puts back what there was before the run, and a worker starts each job
/// from nothing (`start_job`).  A mode set for a scope is also put back by that scope
/// itself, on every way out of it (`c::exec::under_strictest`, `in_trial`,
/// `trial_unifying`, `timing::clocked`).
///
/// Every `thread_local!` of the crate is either here or said in `THREAD_LOCALS` to need
/// no such care: a test compares that list with the sources.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ThreadState {
    strictest: u8,
    order_seen: u8,
    contract_seen: u8,
    merged: (u32, u32),
    gave_up: bool,
    culprit_why: Option<String>,
    parted_at: Option<u32>,
    parted_site: Option<CallSite>,
    unplaced: bool,
    trial: bool,
    /// (`UNIFIED` is set; what it holds is one attempt's, see `restore`.)
    unifying: bool,
}

impl ThreadState {
    pub(crate) fn save() -> ThreadState {
        ThreadState {
            strictest: crate::c::exec::strictest_state(),
            order_seen: ORDER_SEEN.with(|m| m.get()),
            contract_seen: CONTRACT_SEEN.with(|m| m.get()),
            merged: MERGED.with(|m| m.get()),
            gave_up: GAVE_UP.with(|g| g.get()),
            culprit_why: CULPRIT_WHY.with(|w| w.borrow().clone()),
            parted_at: PARTED_AT.with(|p| p.get()),
            parted_site: PARTED_SITE.with(|p| p.get()),
            unplaced: UNPLACED.with(|u| u.get()),
            trial: TRIAL.with(|t| t.get()),
            unifying: UNIFIED.with(|u| u.borrow().is_some()),
        }
    }

    /// Make the thread's state this one.  (Which unnamed functions an attempt took for
    /// which, `UNIFIED`, is that attempt's: none are left.)
    pub(crate) fn restore(self) {
        crate::c::exec::restore_strictest(self.strictest);
        ORDER_SEEN.with(|m| m.set(self.order_seen));
        CONTRACT_SEEN.with(|m| m.set(self.contract_seen));
        MERGED.with(|m| m.set(self.merged));
        GAVE_UP.with(|g| g.set(self.gave_up));
        CULPRIT_WHY.with(|w| *w.borrow_mut() = self.culprit_why);
        PARTED_AT.with(|p| p.set(self.parted_at));
        PARTED_SITE.with(|p| p.set(self.parted_site));
        UNPLACED.with(|u| u.set(self.unplaced));
        TRIAL.with(|t| t.set(self.trial));
        UNIFIED.with(|u| *u.borrow_mut() = self.unifying.then(BTreeMap::new));
    }
}

/// A worker starts a job (see `mem::job`): if it is one of its own, not part of the job
/// the thread is in, nothing of the jobs the thread had before is left for it (see
/// `ThreadState`).
fn start_job() -> crate::mem::Job {
    let job = crate::mem::job();
    if job.outermost() {
        ThreadState::default().restore();
        // (What each attempt writes before it reads it: nothing of the last job's either.)
        COPIES.with(|c| c.borrow_mut().clear());
        crate::explain::report::forget();
    }
    job
}

/// Every `thread_local!` of the crate, by file and name, and why a verification that ends
/// by unwinding leaves nothing in it for what its thread does next (see `ThreadState`; a
/// test compares the list with the sources, so that one added is thought about):
///
/// * `state`: in `ThreadState`, put back after a run that unwound and at the start of a job;
/// * `scope`: set and put back by a value that is dropped on every way out;
/// * `attempt`: written at the start of each attempt or analysis before anything reads it;
/// * `count`: only ever added to, and read as a difference over a run that ended;
/// * `fixed`: never written after it is first read.
#[cfg(test)]
const THREAD_LOCALS: &[(&str, &str, &str)] = &[
    ("bindiff.rs", "MODELS", "attempt"),
    ("bindiff.rs", "REPLAY", "scope"),
    ("c/exec.rs", "STRICTEST", "state"),
    ("explain/report.rs", "TRACK", "attempt"),
    // (The allocator's own: `SLOT` and `JOB` by `mem::Entered` and `mem::Job`; the others
    // count what the thread allocated and freed, whatever it was for.)
    ("mem.rs", "HELD_HERE", "count"),
    ("mem.rs", "HIGH_HERE", "count"),
    ("mem.rs", "JOB", "scope"),
    ("mem.rs", "SLOT", "scope"),
    ("mem.rs", "UNCOUNTED", "count"),
    ("sym.rs", "ON", "fixed"),
    // (Put back, with what struck meanwhile, by `timing::clocked`; nothing reads it
    // outside one.)
    ("timing.rs", "CLOCK_STRUCK", "scope"),
    ("verify.rs", "CONTRACT_SEEN", "state"),
    ("verify.rs", "COPIES", "attempt"),
    ("verify.rs", "CULPRIT_WHY", "state"),
    ("verify.rs", "GAVE_UP", "state"),
    // (Set around a catch by `caught_limit`, and written by the panic that is caught.)
    ("verify.rs", "GUARDED", "scope"),
    ("verify.rs", "LAST_PANIC", "attempt"),
    ("verify.rs", "LOG_SCANS", "count"),
    ("verify.rs", "MERGED", "state"),
    ("verify.rs", "ORDER_SEEN", "state"),
    ("verify.rs", "PARTED_AT", "state"),
    ("verify.rs", "PARTED_SITE", "state"),
    ("verify.rs", "TRIAL", "state"),
    ("verify.rs", "UNIFIED", "state"),
    ("verify.rs", "UNPLACED", "state"),
    // (`CVERIF_WORKPROF`, a diagnostic: set aside and put back by `workprof::Scope`.)
    ("workprof.rs", "NOTES", "scope"),
    ("workprof.rs", "P", "scope"),
    ("workprof.rs", "SAVED", "scope"),
];

/// Run `run`; if it panics, the message and the place of the panic instead of its result.
///
/// A defect of the verifier itself must not take the whole run down, nor pass for a result:
/// whoever was working on one function reports that function as undecided with the defect
/// named (`internal_error`), and goes on with the others.  (`CVERIF_DEBUG` keeps the usual
/// panic report and backtrace as well.)
pub(crate) fn caught<R>(run: impl FnOnce() -> R) -> Result<R, String> {
    caught_limit(run).map_err(|e| match e {
        Failure::Memory(cap) => memory_limit(cap),
        Failure::Exhausted => crate::mem::STOPPED.to_string(),
        Failure::Panic(what) => what,
    })
}

/// How a run that `caught_limit` watched failed.
pub(crate) enum Failure {
    /// The terms it built reached their cap (see `term::Terms::set_weight_cap`): this many
    /// units of a node.
    Memory(usize),
    /// The process ran out of memory, and this run was given up for it (see `mem`): a fact
    /// about the run, like a time limit that struck.
    Exhausted,
    /// A defect: what `caught` says of it.
    Panic(String),
}

/// What is said of a function whose terms reached their cap (see `Failure::Memory`).
pub(crate) fn memory_limit(cap: usize) -> String {
    format!("memory limit ({cap} term nodes)")
}

/// `caught`, telling the stop at the cap on terms (`Failure::Memory`), which is a limit of
/// the verification like its work limit, from a defect.
pub(crate) fn caught_limit<R>(run: impl FnOnce() -> R) -> Result<R, Failure> {
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let usual = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // (The stop at the cap on terms is no defect: nothing to record or report.)
            if (info.payload().is::<crate::term::MemoryLimit>() || info.payload().is::<crate::mem::Exhausted>())
                && GUARDED.with(|g| g.get())
            {
                return;
            }
            let what = (info.payload().downcast_ref::<&str>().map(|s| s.to_string()))
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".to_string());
            let at = info
                .location()
                .map(|l| format!(" at {}:{}", l.file(), l.line()))
                .unwrap_or_default();
            // (Any other panic, such as a failed assertion of a test that uses this
            // library, is reported as usual.)
            if !GUARDED.with(|g| g.get()) {
                return usual(info);
            }
            let via = call_chain(&std::backtrace::Backtrace::force_capture().to_string());
            LAST_PANIC.with(|p| *p.borrow_mut() = Some(format!("{what}{at}{via}")));
            if std::env::var_os("CVERIF_DEBUG").is_some() {
                usual(info);
            }
        }));
    });
    let before = ThreadState::save();
    let outer = GUARDED.with(|g| g.replace(true));
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
    GUARDED.with(|g| g.set(outer));
    if caught.is_err() {
        // (What the run left half done on this thread is not for what the thread does
        // next: the same function once more, the rest of its caller, another function.)
        before.restore();
    }
    caught.map_err(|payload| match payload.downcast_ref::<crate::term::MemoryLimit>() {
        Some(m) => Failure::Memory(m.cap),
        None if payload.is::<crate::mem::Exhausted>() => {
            // (What the run held is freed by now.  The result depends on the run, as one
            // the clock decided does: whatever watches for those sees it.)
            crate::mem::given_up();
            crate::timing::clock_struck();
            Failure::Exhausted
        }
        None => Failure::Panic(
            LAST_PANIC
                .with(|p| p.borrow_mut().take())
                .unwrap_or_else(|| "panic".to_string()),
        ),
    })
}

/// The verifier's own functions on the way to a panic, innermost first (", called from a <
/// b < c"), out of a backtrace's text: what tells one defect from another when only the
/// message comes back in a report.  Empty when the executable carries no symbol names.
fn call_chain(backtrace: &str) -> String {
    let mut names: Vec<&str> = Vec::new();
    for line in backtrace.lines() {
        // Frame lines read "  12: path::to::function"; the "at file:line" lines are skipped.
        let Some((n, name)) = line.trim().split_once(": ") else {
            continue;
        };
        if n.parse::<u32>().is_err() || !name.starts_with("cverif::") {
            continue;
        }
        let name = name.trim_start_matches("cverif::");
        let name = name.split("::{{closure}}").next().unwrap_or(name);
        // (The hook itself, and the constructors whose caller is already named.)
        if name.starts_with("verify::caught") || name.starts_with("verify::guarded") {
            if names.is_empty() {
                continue;
            }
            break;
        }
        if names.last() != Some(&name) {
            names.push(name);
        }
        if names.len() == 8 {
            break;
        }
    }
    if names.is_empty() {
        String::new()
    } else {
        format!(", called from {}", names.join(" < "))
    }
}

/// What is said of a function the verifier failed on (see `caught`).
pub(crate) fn internal_error(what: &str) -> String {
    format!(
        "internal error in cverif {} ({what}); this is a defect of the verifier, not a property of the \
         function: please report it",
        env!("CARGO_PKG_VERSION")
    )
}

/// `caught` for the verification of one function: INCONCLUSIVE with the defect named.
///
/// `opts`: of a function marked constant time whose verification ended so, the timing was
/// not checked, and its result says that (as `not_started` does), instead of nothing.
fn guarded(prog: &Program, env: &CEnv, fid: u32, opts: &Options, run: impl Fn() -> FuncOutcome) -> FuncOutcome {
    let start = Instant::now();
    // (For an attempt that is made again from the start: whether the clock had struck.
    // What else an attempt given up leaves on this thread, `caught_limit` has put back.)
    let clock = crate::timing::clock_state();
    // (The function is in progress: named if the process cannot go on, and the one given
    // up if memory runs out, see `mem`.)
    let entered = crate::mem::enter(&prog.funcs[fid as usize].name);
    // (A function given up for memory is not tried another way by the worker that has it:
    // it would take again what was freed for the others.)
    let mut caught = if crate::mem::stopped() {
        crate::timing::clock_struck();
        Err(Failure::Exhausted)
    } else {
        caught_limit(&run)
    };
    drop(entered);
    // Given up under a limit on the run's memory because it held the most of the functions
    // in progress: it is verified once more, from the start, as the last one to be given
    // up (see `mem::second_turn`, which waits for its turn).
    if matches!(caught, Err(Failure::Exhausted)) && crate::mem::second_turn() {
        crate::timing::restore_clock(clock);
        let entered = crate::mem::enter(&prog.funcs[fid as usize].name);
        caught = caught_limit(&run);
        drop(entered);
    }
    match caught {
        Ok(o) => o,
        Err(failure) => {
            let f = &prog.funcs[fid as usize];
            let addr = env.func_addr[fid as usize].unwrap_or(0);
            FuncOutcome {
                report: FuncReport {
                    name: f.name.to_string(),
                    addr,
                    size: 0,
                    // A stop at the cap on terms is a limit reached, like the work limit:
                    // nothing was proved or refuted past it.
                    status: match failure {
                        Failure::Memory(cap) => Status::Bounded(memory_limit(cap)),
                        Failure::Exhausted => Status::Bounded(crate::mem::STOPPED.to_string()),
                        Failure::Panic(what) => Status::Inconclusive(internal_error(&what)),
                    },
                    paths: 0,
                    undefined_paths: 0,
                    millis: start.elapsed().as_millis(),
                    sat_calls: 0,
                    conflicts: 0,
                    work: 0,
                    detail: None,
                    modulo: Vec::new(),
                    unconditional: false,
                    cached: false,
                    assumes: Vec::new(),
                    given: None,
                    hazards: Vec::new(),
                    assembly: false,
                    library: None,
                    library_pending: None,
                    given_align: 1,
                    call_align: Vec::new(),
                    given_no_snan: false,
                    widen_non_snan: false,
                    note: None,
                    no_snan: false,
                    constant_time: (opts.ct_spec.as_ref())
                        .is_some_and(|s| s.marked(&f.name).is_some())
                        .then(|| ct_hooks::ct_unchecked(ct_hooks::CT_GIVEN_UP)),
                    cert: Default::default(),
                },
                cov: BTreeSet::new(),
                bytes: BTreeSet::new(),
            }
        }
    }
}

/// Verify one function under its constant-time obligations, if any (see `ct_hooks::ct_settle`).
/// See [`verify_following`]; a function that calls itself and is not
/// proved that way is also tried with its tail calls to itself turned into the loop the
/// binary may have made of them (see [`recursion::tail_calls_as_loop`]), and then with each
/// recursive call given the value the binary's code computes on its arguments, for a binary
/// that computes the recursion another way (a closed form; see `CExec::machine_model`).
fn verify_ct(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    let o = verify_calls(prog, image, env, fid, opts);
    ct_hooks::ct_settle(o, || {
        let plain = Options {
            ct_spec: None,
            ..opts.clone()
        };
        verify_calls(prog, image, env, fid, &plain)
    })
}

const RUST_COPIES: &[&str] = &["memcpy", "__aeabi_memcpy", "__aeabi_memcpy4", "__aeabi_memcpy8"];
const ARM_FILLS: &[&str] = &["__aeabi_memset", "__aeabi_memset4", "__aeabi_memset8"];

/// Direct calls and jumps in a symbol, including tail calls through linker
/// stubs. This scan only chooses work to try. The proof uses the executed code.
fn branch_targets(image: &Image, s: &crate::image::Symbol, mut visit: impl FnMut(u32)) {
    use crate::thumb::decode::{Op, decode};
    let mut a = s.addr;
    while a < s.addr.saturating_add(s.size) {
        let Some(bytes) = image.read(a, 4).or_else(|| image.read(a, 2)) else {
            break;
        };
        let Some(insn) = decode(bytes, a, false) else {
            a = a.saturating_add(2);
            continue;
        };
        if let Op::Bl { target } | Op::B { target, .. } = insn.op {
            visit(target & !1);
        }
        a = a.saturating_add(insn.len as u32);
    }
}

/// The library functions used for loop rewrites the binary's code for `fid` calls or
/// jumps to.  (Only which rewriting of the source is tried depends on it, never a proof.)
fn idiom_calls(image: &Image, env: &CEnv, fid: u32, opts: &Options) -> Vec<&'static str> {
    let Some(s) = opts.at.or(env.func_addr[fid as usize]).and_then(|a| image.func_at(a)) else {
        return Vec::new();
    };
    let named = |t: u32| -> Option<&'static str> {
        let name = (image.externals.get(&t).or_else(|| image.externals.get(&(t | 1))))
            .map(String::as_str)
            .or_else(|| image.func_at(t).filter(|f| f.addr == t).map(|f| f.name.as_str()))?;
        crate::c::idioms::IDIOM_FUNCS
            .iter()
            .chain(RUST_COPIES)
            .chain(ARM_FILLS)
            .copied()
            .find(|&n| n == name)
    };
    let mut out = Vec::new();
    branch_targets(image, s, |target| {
        // A Rust ABI wrapper can be a veneer whose target has only a
        // mangled name. The call still reaches the wrapper, and its
        // library contract is checked through the jump (see stub_name).
        for at in std::iter::once(target).chain(env.veneers.get(&target).copied()) {
            if let Some(n) = named(at)
                && !out.contains(&n)
            {
                out.push(n);
            }
        }
    });
    out
}

/// A function whose binary calls a library function that a loop of the source computes
/// (`c::idioms`) is verified against the source with such loops rewritten into the call,
/// before it is verified against the source as it is.  The rewritten source means what the
/// source means (see `c::idioms` for why), where the library function computes what the C
/// standard says.  The result rests on the function's code in the image, verified against the
/// function's text (`library::SPECS`, listed among what the result rests on as for any call
/// of it).  Without it (an object file), the call the binary makes is one of an unknown
/// function, which no loop of the source is.
///
/// Returns the outcome (a proof, else a bound, if either rewriting gives one) and the effort
/// spent on the attempts it does not come from (milliseconds, solver calls, conflicts, work);
/// `None` if the binary calls none of those functions or the source has no such loop.
fn idiom_attempt(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    fid: u32,
    opts: &Options,
) -> Option<(Option<FuncOutcome>, Effort)> {
    let called: Vec<&'static str> = (idiom_calls(image, env, fid, opts).into_iter())
        .filter(|n| library_code(image, env, n))
        // For Rust's fill_with, LLVM can replace the whole loop with
        // an Arm runtime call. Try the ordinary memset rewrite only
        // after checking that the actual entry point has code. Call
        // comparison checks the ABI argument order and the dependency.
        .filter_map(|n| {
            if ARM_FILLS.contains(&n) {
                prog.rust.contains_key(&fid).then_some("memset")
            } else {
                Some(n)
            }
        })
        .collect();
    let mut want = crate::c::idioms::rewritable(prog, &called);
    let copy = want.iter().any(|n| RUST_COPIES.contains(n))
        && prog.funcs.iter().any(|f| &*f.name == "__builtin_rust.zip_copy");
    want.retain(|n| !RUST_COPIES.contains(n));
    if !copy && want.is_empty() {
        return None;
    }
    // The function and what it may follow: the functions it calls, and theirs.
    let mut funcs = vec![fid];
    let mut i = 0;
    while i < funcs.len() && funcs.len() < 256 {
        for g in direct_callees(prog, funcs[i]) {
            if !funcs.contains(&g) {
                funcs.push(g);
            }
        }
        i += 1;
    }
    let mut spent = (0, 0, 0, 0);
    let mut best: Option<FuncOutcome> = None;
    let mut tried = false;
    // A Rust zip loop with identical byte order on both sides. Its
    // bound carries the actual arguments. Only use a successful proof,
    // so e.g. a different loop in this function can remain inline.
    if copy
        && funcs
            .iter()
            .any(|&i| &*prog.funcs[i as usize].name == "__builtin_rust.zip_copy")
    {
        let mut env2 = env.clone();
        env2.rust_zip_copies = true;
        let attempt = verify_following(prog, image, &env2, fid, opts, &[]);
        let r = &attempt.report;
        if r.status == Status::Proved {
            return Some((Some(attempt), spent));
        }
        spent = (r.millis, r.sat_calls, r.conflicts, r.work);
        tried = true;
    }
    if want.is_empty() {
        return tried.then_some((None, spent));
    }
    // The call made from the loop's first byte, or from its second after the first round.
    for peel in [false, true] {
        let Some(p2) = crate::c::idioms::loops_as_calls(prog, &want, peel, &funcs) else {
            break;
        };
        let mut env2 = env.clone();
        env2.prog = &p2;
        grow_env(&mut env2, prog.funcs.len(), p2.funcs.len());
        let o2 = verify_following(&p2, image, &env2, fid, opts, &[]);
        if std::env::var_os("CVERIF_DEBUG").is_some() {
            eprintln!("idioms {want:?} (peel {peel}): {:?}", o2.report.status);
        }
        tried = true;
        let proved = o2.report.status == Status::Proved;
        let other = if proved || (matches!(o2.report.status, Status::Bounded(_)) && best.is_none()) {
            best.replace(o2)
        } else {
            Some(o2)
        };
        if let Some(r) = other.as_ref().map(|o| &o.report) {
            spent = (
                spent.0 + r.millis,
                spent.1 + r.sat_calls,
                spent.2 + r.conflicts,
                spent.3 + r.work,
            );
        }
        if proved {
            break;
        }
    }
    if !tried {
        return None;
    }
    Some((best, spent))
}

/// Effort spent on a verification: milliseconds, solver calls, conflicts, work.
type Effort = (u128, u64, u64, u64);

/// `o` with the effort `a` and `b` (milliseconds, solver calls, conflicts, work) added to its own.
fn with_spent(mut o: FuncOutcome, a: Effort, b: Effort) -> FuncOutcome {
    let r = &mut o.report;
    r.millis += a.0 + b.0;
    r.sat_calls += a.1 + b.1;
    r.conflicts += a.2 + b.2;
    r.work += a.3 + b.3;
    o
}

/// `env`, made for a program of `old` functions, for the same program with functions added
/// up to `new` (declarations only, see `c::idioms`): nothing is known of the new ones.
fn grow_env(env: &mut CEnv, old: usize, new: usize) {
    if old == new {
        return;
    }
    fn grow<T: Clone>(v: &mut Vec<T>, old: usize, new: usize, x: T) {
        if v.len() == old {
            v.resize(new, x);
        }
    }
    grow(&mut env.func_addr, old, new, None);
    grow(&mut env.callable, old, new, false);
    grow(&mut env.library, old, new, false);
    grow(&mut env.alias_of, old, new, None);
    grow(&mut env.borrowed, old, new, Vec::new());
    grow(&mut env.nonzero_result, old, new, false);
    grow(&mut env.result_range, old, new, Default::default());
    grow(&mut env.writes_nothing, old, new, false);
    grow(&mut env.replaceable, old, new, false);
    grow(&mut env.library_proved, old, new, false);
    if env.same_code.len() == old {
        env.same_code.extend(old as u32..new as u32);
    }
    let c = &mut env.callers;
    grow(&mut c.given, old, new, Vec::new());
    grow(&mut c.below, old, new, Vec::new());
    grow(&mut c.private, old, new, false);
    grow(&mut c.nonzero, old, new, Vec::new());
    grow(&mut c.nonzero_address, old, new, Vec::new());
    grow(&mut c.alignment, old, new, Vec::new());
    grow(&mut c.callers, old, new, Vec::new());
    grow(&mut c.result_unused, old, new, false);
    grow(&mut c.unused_params, old, new, Vec::new());
}

/// Verify one function: modularly, and for a recursive one by induction over the recursion.
fn verify_calls(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    // (With the loops the binary has as library calls made calls, then as they are: see
    // `idiom_attempt`.  The second outcome is taken where the first does not prove, unless it
    // finds a difference where the first does not.)
    let first = idiom_attempt(prog, image, env, fid, opts);
    let o = match first {
        Some((Some(o), spent)) if o.report.status == Status::Proved => with_spent(o, spent, (0, 0, 0, 0)),
        Some((first, spent)) => {
            let o = verify_following(prog, image, env, fid, opts, &[]);
            let own = (o.report.millis, o.report.sat_calls, o.report.conflicts, o.report.work);
            match first {
                Some(f) if matches!(o.report.status, Status::Mismatch(_)) => with_spent(f, spent, own),
                Some(f) => {
                    let r = &f.report;
                    with_spent(o, spent, (r.millis, r.sat_calls, r.conflicts, r.work))
                }
                None => with_spent(o, spent, (0, 0, 0, 0)),
            }
        }
        None => verify_following(prog, image, env, fid, opts, &[]),
    };
    let f = &prog.funcs[fid as usize];
    if o.report.status == Status::Proved || f.opaque || !direct_callees(prog, fid).contains(&fid) {
        return o;
    }
    let add = |mut o2: FuncOutcome| {
        o2.report.millis += o.report.millis;
        o2.report.sat_calls += o.report.sat_calls;
        o2.report.conflicts += o.report.conflicts;
        o2.report.work += o.report.work;
        o2
    };
    if let Some(p2) = recursion::tail_calls_as_loop(prog, fid) {
        let mut env2 = env.clone();
        env2.prog = &p2;
        let o2 = verify_following(&p2, image, &env2, fid, opts, &[]);
        if o2.report.status == Status::Proved {
            return add(o2);
        }
    }
    // The other callees are compared as calls as far as they can be (the recursive call is
    // not: it has the binary's value).
    let mut opaque = if opts.modular { env.callable.clone() } else { Vec::new() };
    opaque.resize(prog.funcs.len(), false);
    opaque[fid as usize] = false;
    // An attempt that names a callee to follow stops at the path where the two sides call
    // different functions (or where the induction met one), before the paths it has not
    // explored yet: its status is still the one it started with, and says nothing.  Only an
    // attempt that ran to its end proves the function (taken as a proof, a binary that calls
    // `h` where the source calls `g` was reported PROVED with 0 paths).  The callee named is
    // followed and the attempt made again, as `verify_following_once` does: following a
    // callee is the source's own meaning of the call, so which ones are followed decides
    // what can be proved, never whether a proof holds.
    let mut spent: Effort = (0, 0, 0, 0);
    for _ in 0..MODULAR_RETRIES {
        let calls = if opaque.iter().any(|&b| b) {
            CallMode::Retry
        } else {
            CallMode::Follow
        };
        let (o2, culprit) = verify_attempt(
            prog,
            image,
            env,
            fid,
            opts,
            (std::sync::Arc::new(opaque.clone()), calls, None),
            true,
        );
        if std::env::var_os("CVERIF_DEBUG").is_some() {
            eprintln!(
                "self model: {:?} (callee named to follow: {culprit:?})",
                o2.report.status
            );
        }
        let Some(c) = culprit else {
            if o2.report.status == Status::Proved {
                return add(with_spent(o2, spent, (0, 0, 0, 0)));
            }
            break;
        };
        let r = &o2.report;
        spent = (
            spent.0 + r.millis,
            spent.1 + r.sat_calls,
            spent.2 + r.conflicts,
            spent.3 + r.work,
        );
        // (Not one the linker may replace, nor one the model cannot follow: see `pinned` in
        // `verify_following_once`.  Its call stays a call, and the attempt is no proof.)
        let cu = c as usize;
        if c == fid
            || !opaque.get(cu).copied().unwrap_or(false)
            || env.replaceable.get(cu).copied().unwrap_or(false)
            || prog.funcs[cu].unsupported.is_some()
            || prog.funcs[cu].asm.is_some()
            || !prog.funcs[cu].asm_blocks.is_empty()
            || &*prog.funcs[cu].name == "__stack_chk_fail"
        {
            break;
        }
        opaque[c as usize] = false;
    }
    o
}

/// The same with the callees in `follow` never compared as calls.
///
/// A function that calls itself is proved by induction over the depth of recursion in the
/// same way: its recursive calls are events, assumed to compute what the source function
/// computes, which is what the proof establishes (partial correctness, as for loops).
///
/// A result that relied on a build fact the image does not record, read the way that asks
/// least of the binary (signed overflow undefined: no `-fwrapv`; floating-point
/// contraction allowed; strict aliasing: see `BUILD_GUESSES`), is verified again with every
/// such fact read the way that asks most (`-fwrapv`, `-ffp-contract=off`,
/// `-fno-strict-aliasing`), and is the weaker of the two (`both_ways`).  The second reading's
/// paths are the first's with the same values, and more: what the first excludes as
/// undefined, or lets the binary compute otherwise, the second gives one meaning.  So what
/// proves the second proves every combination of the readings, and where it does, nothing is
/// assumed of the build.  (Every verification goes through here, whatever it is part of.)
fn verify_following(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    fid: u32,
    opts: &Options,
    follow: &[u32],
) -> FuncOutcome {
    let mut o = verify_following_once(prog, image, env, fid, opts, follow);
    let guessed: Vec<&(&'static str, u8, &'static str, &'static str)> = (BUILD_GUESSES.iter())
        .filter(|g| o.report.assumes.iter().any(|a| a == g.0))
        .collect();
    if matches!(o.report.status, Status::Proved | Status::Bounded(_)) && !guessed.is_empty() {
        // (All of them, whichever the first proof relied on: a build may have been made
        // with every one of them so, and the second proof then meets no other guess.)
        let bits = BUILD_GUESSES.iter().fold(0, |b, g| b | g.1);
        let again =
            crate::c::exec::under_strictest(bits, || verify_following_once(prog, image, env, fid, opts, follow));
        let first: Vec<&str> = guessed.iter().map(|g| g.2).collect();
        let other: Vec<&str> = guessed.iter().map(|g| g.3).collect();
        let all: Vec<&str> = BUILD_GUESSES.iter().map(|g| g.0).collect();
        both_ways(&mut o, again, &all, &first.join(" and "), &other.join(" and "));
    }
    o
}

fn verify_following_once(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    fid: u32,
    opts: &Options,
    follow: &[u32],
) -> FuncOutcome {
    // Callees followed on both sides when comparing their calls does not do: all but those
    // the linker may replace, and those the model cannot execute (inline assembly, an
    // unmodelled construct, assembly compared as a block, which is looked for in that
    // function's own code) where the binary has them under their own symbol: their calls
    // stay events whatever the mode, and they are reported on their own as unverified.
    // The program's own `__stack_chk_fail`, in code built with a stack protector, is not
    // followed either: the binary calls it where its canary check fails, which the source
    // asks for only through its options (see `Protector`, `protector_abort`), and following
    // it would report the first call of its body (the handler's `layoutDialog`, `memzero`)
    // instead of the call itself.
    // (Comparing a call as a call is always sound; this only keeps the report right.)
    let protected = stack_guard(image).is_some();
    let pinned = |f: usize| {
        env.replaceable.get(f).copied().unwrap_or(false)
            || (protected && f as u32 != fid && &*prog.funcs[f].name == "__stack_chk_fail")
            || (f as u32 != fid
                && (prog.funcs[f].unsupported.is_some()
                    || prog.funcs[f].asm.is_some()
                    || !prog.funcs[f].asm_blocks.is_empty())
                && env.callable.get(f).copied().unwrap_or(false))
    };
    let none = std::sync::Arc::new((0..prog.funcs.len()).map(pinned).collect::<Vec<bool>>());
    if std::env::var_os("CVERIF_DEBUG").is_some() {
        eprintln!("verifying {}", prog.funcs[fid as usize].name);
    }
    if !opts.modular || env.callable.is_empty() {
        // Every callee is followed, but a call to one of the program's own `memcpy`,
        // `memmove` or `memset` is first taken for the library call the compiler may have
        // made of it (see `CEnv::is_library`).
        let lib: Vec<bool> = (env.library.iter().enumerate())
            .map(|(i, &l)| l && !follow.contains(&(i as u32)))
            .collect();
        if lib.iter().any(|&l| l) {
            let (o, culprit) = verify_attempt(
                prog,
                image,
                env,
                fid,
                opts,
                (std::sync::Arc::new(lib), CallMode::Retry, None),
                false,
            );
            if culprit.is_none() {
                return o;
            }
        }
        return verify_attempt(prog, image, env, fid, opts, (none, CallMode::Follow, None), false).0;
    }
    let start = Instant::now();
    let mut opaque = env.callable.clone();
    // The induction hypothesis: the binary's recursive calls go to the code being verified.
    if !prog.funcs[fid as usize].opaque && direct_callees(prog, fid).contains(&fid) {
        opaque[fid as usize] = true;
    }
    for &f in follow {
        opaque[f as usize] = false;
    }
    // A callee the source may call (from the function or from what it follows on the way)
    // that the binary's code never calls, directly or otherwise, is code the binary has inline
    // or has folded away (the program's own `strcmp` on constant strings): its calls cannot
    // be compared as calls, so the source follows it from the first attempt instead of after
    // an attempt that fails at one of them, on a path the budget may not let it reach.
    // (Following a callee instead of comparing its call is the source's own meaning either
    // way: which callees are followed decides what can be proved, never whether a proof
    // holds.)
    if let Some(code) = (opts.at.or(env.func_addr[fid as usize]))
        .and_then(|a| image.func_at(a))
        .and_then(|s| binary_callees(image, &env.veneers, Code::of(image, s)))
    {
        for f in source_callees(prog, image, env, &opaque, fid) {
            let addrs = env.func_addr[f as usize]
                .into_iter()
                .chain(env.copies.iter().filter(|c| *c.1 == f).map(|c| *c.0));
            let fu = f as usize;
            if f != fid
                && opaque[fu]
                && !pinned(fu)
                && !env.library.get(fu).copied().unwrap_or(false)
                && !env.clones.contains_key(&f)
                && !code.iter().any(|&a| {
                    image
                        .func_at(a)
                        .is_some_and(|s| base_name(&s.name) == &*prog.funcs[fu].name)
                })
                && !addrs.into_iter().any(|a| code.contains(&(a & !1)))
                // (Nor one of the same definition as a function the binary calls: the call
                // of one is the call of the other, see `same_code_call`.)
                && !(0..prog.funcs.len()).any(|g| {
                    g != fu
                        && opaque[g]
                        && env.same_code.get(g).is_some_and(|c| Some(c) == env.same_code.get(fu))
                        && !env.replaceable.get(g).copied().unwrap_or(false)
                        && !env.replaceable.get(fu).copied().unwrap_or(false)
                        && env.func_addr[g].is_some_and(|a| code.contains(&(a & !1)))
                })
            {
                if std::env::var_os("CVERIF_DEBUG").is_some() {
                    eprintln!("  following {}: the binary's code never calls it", prog.funcs[fu].name);
                }
                opaque[fu] = false;
            }
        }
    }
    let mut spent = (0u64, 0u64, 0u64);
    let finish = |mut o: FuncOutcome, spent: (u64, u64, u64)| {
        o.report.millis = start.elapsed().as_millis();
        o.report.sat_calls += spent.0;
        o.report.conflicts += spent.1;
        o.report.work += spent.2;
        o
    };
    // The callees compared as calls when the prover first gave up on a path: following the
    // callee it had just returned from is then a guess, and where the guess leads to no
    // verdict either (the callee may be one the model cannot follow here), that attempt is
    // the result: it names what was not settled.
    let mut unsettled: Option<Vec<bool>> = None;
    let settle = |o: FuncOutcome, unsettled: Option<Vec<bool>>, spent: &mut (u64, u64, u64)| match unsettled {
        Some(opaque) if matches!(o.report.status, Status::Unsupported(_) | Status::Inconclusive(_)) => {
            *spent = (
                spent.0 + o.report.sat_calls,
                spent.1 + o.report.conflicts,
                spent.2 + o.report.work,
            );
            verify_attempt(
                prog,
                image,
                env,
                fid,
                opts,
                (std::sync::Arc::new(opaque), CallMode::Finish, None),
                false,
            )
            .0
        }
        _ => o,
    };
    // (why the first attempt that named a callee to follow failed)
    let mut first_why: Option<String> = None;
    // Where the binary was at each attempt's failure, while every one failed at a call the
    // binary made where the source was doing something else: `Some(None)` once one did not.
    let mut parted: Option<Option<u32>> = None;
    let mut tried_site = false;
    for _ in 0..MODULAR_RETRIES {
        GAVE_UP.with(|g| g.set(false));
        CULPRIT_WHY.with(|w| w.borrow_mut().take());
        PARTED_AT.with(|p| p.set(None));
        PARTED_SITE.with(|p| p.set(None));
        let (o, culprit) = verify_attempt(
            prog,
            image,
            env,
            fid,
            opts,
            (std::sync::Arc::new(opaque.clone()), CallMode::Retry, None),
            false,
        );
        let Some(c) = culprit else {
            let o = settle(o, unsettled, &mut spent);
            return finish(with_culprit(prog, fid, o, &first_why), spent);
        };
        let why_now = CULPRIT_WHY.with(|w| w.borrow_mut().take());
        let at = PARTED_AT.with(|p| p.take());
        parted = match (parted, at) {
            (None, Some(a)) => Some(Some(a)),
            (Some(Some(b)), Some(a)) if a == b => Some(Some(a)),
            _ => Some(None),
        };
        // A call the binary makes to a routine whose code is not in the input, for what the
        // source does itself: no callee the source follows changes that, and nothing is
        // proved (rather than the budget spent following them).
        if let Some(why) = why_now.as_ref().filter(|w| NO_CODE.iter().any(|n| w.contains(n))) {
            let mut o = o;
            o.report.status = Status::Unsupported(why.split(" for ").next().unwrap_or(why).to_string());
            o.cov.clear();
            o.bytes.clear();
            return finish(o, spent);
        }
        if first_why.is_none() {
            first_why = why_now;
        }
        if unsettled.is_none() && GAVE_UP.with(|g| g.get()) {
            unsettled = Some(opaque.clone());
        }
        if std::env::var_os("CVERIF_DEBUG").is_some() {
            eprintln!("  following {}", prog.funcs[c as usize].name);
        }
        spent = (
            spent.0 + o.report.sat_calls,
            spent.1 + o.report.conflicts,
            spent.2 + o.report.work,
        );
        if pinned(c as usize) {
            // The callee to follow is one that cannot be followed: the attempt stands, and
            // is run to its end (an attempt that names a callee stops early).
            let o = verify_attempt(
                prog,
                image,
                env,
                fid,
                opts,
                (std::sync::Arc::new(opaque), CallMode::Finish, None),
                false,
            )
            .0;
            let o = settle(o, unsettled, &mut spent);
            return finish(with_culprit(prog, fid, o, &first_why), spent);
        }
        // GCC can expand the call whose argument is known on this
        // branch while keeping the earlier one. Following both calls
        // would explore all the callee's branches at that earlier site.
        // Try following this one alone before following the function
        // everywhere. The binary's direct calls still need to match.
        if !tried_site
            && let Some((f, loc)) = PARTED_SITE.with(|p| p.take())
            && f == c
            && f != fid
            // Return-twice analysis still sees this callee as opaque.
            && !rt_locals_of(prog, f, &opaque).0
        {
            if std::env::var_os("CVERIF_DEBUG").is_some() {
                eprintln!("  following only the call at {loc:?}");
            }
            tried_site = true;
            let (trial, culprit) = verify_attempt(
                prog,
                image,
                env,
                fid,
                opts,
                (std::sync::Arc::new(opaque.clone()), CallMode::Retry, Some((f, loc))),
                false,
            );
            if culprit.is_none() && trial.report.status == Status::Proved {
                return finish(trial, spent);
            }
            spent.0 += trial.report.sat_calls;
            spent.1 += trial.report.conflicts;
            spent.2 += trial.report.work;
        }
        opaque[c as usize] = false;
    }
    // Every callee followed one after the other left the binary at the same call, which it
    // makes where the source was doing something else (the stack protector's handler,
    // called where the source calls a function that the binary calls after its check): what
    // the source follows has not brought the two any closer there, and following every
    // callee is not likely to either.  That attempt gets a share of the budget instead of
    // all of it (where its search ends then, it says so: it is bounded).  Whatever the budget,
    // it proves only what it proves.
    let shared;
    let opts = if let Some(Some(_)) = parted {
        shared = Options {
            work_limit: opts.work_limit / FOLLOW_SHARE,
            limits: crate::sym::Limits {
                max_paths: (opts.limits.max_paths / FOLLOW_SHARE as usize).max(1),
                ..opts.limits
            },
            ..opts.clone()
        };
        &shared
    } else {
        opts
    };
    let o = verify_attempt(prog, image, env, fid, opts, (none, CallMode::Follow, None), false).0;
    if std::env::var_os("CVERIF_DEBUG").is_some() {
        eprintln!(
            "following every callee {}{}: {} work {} first {:?}",
            prog.funcs[fid as usize].name,
            if matches!(parted, Some(Some(_))) {
                " (shared)"
            } else {
                ""
            },
            o.report.status.label(),
            o.report.work,
            first_why.as_deref().map(|w| w.chars().take(80).collect::<String>())
        );
    }
    let o = settle(o, unsettled, &mut spent);
    finish(with_culprit(prog, fid, o, &first_why), spent)
}

/// The register of a fortified library call's length, for the functions of `FORTIFIED` that
/// take one (the size of the destination is in r3 for those).
fn fortified_len(plain: &str) -> Option<usize> {
    matches!(
        plain,
        "memcpy" | "memmove" | "mempcpy" | "memset" | "strncpy" | "stpncpy"
    )
    .then_some(2)
}

/// What is left, from the source's pointer `p` on, of the object it points into, where the
/// source knows: a static of the program (its definition's size at the address the image
/// gives it), or a local of this path at a constant offset.
fn object_rest(ctx: &mut Ctx, job: &Job, cx: &CExec, p: T) -> Option<u64> {
    if let Some(a) = ctx.tm.as_const(p) {
        let prog = job.prog;
        return (0..prog.globals.len()).find_map(|g| {
            let at = job.env.global_addr[g]? as u64;
            let n = prog.size_of(prog.globals[g].ty).filter(|&n| n > 0)? as u64;
            (at..at + n).contains(&a).then_some(at + n - a)
        });
    }
    let (base, off) = ctx.private_split(p)?;
    let off = ctx.tm.as_const(off)?;
    let size = cx.local_shapes.get(&base)?.0 as u64;
    (off <= size).then_some(size - off)
}

/// The flag of a fortified `printf` function (`__snprintf_chk(s, n, flag, size, format, ...)`)
/// in the binary where the source makes the plain call: above zero, the function refuses
/// `%n` in a format held in writable memory, so the flag is part of what is called.  It must
/// be one the source passes to the fortified form of that function; a source that only
/// makes plain calls was not read the way it was compiled.
fn fortified_flag(ctx: &mut Ctx, job: &Job, m: &Machine, plain: &str, at: usize) -> R<()> {
    let wanted: Vec<Option<u32>> = (job.prog.fortify_flags.iter())
        .filter(|f| &*f.0 == plain)
        .map(|f| f.1)
        .collect();
    if wanted.is_empty() {
        return Err(Stop::Unsupported(format!(
            "fortified library call __{plain}_chk where the source calls {plain}: it was compiled with a _FORTIFY_SOURCE the source was not read with (pass the same -D)"
        )));
    }
    if wanted.contains(&None) {
        return Err(Stop::Unsupported(format!(
            "fortified library call __{plain}_chk: the flag the source passes is not a constant"
        )));
    }
    let got = ctx.tm.as_const(m.regs[at]);
    if got.is_some_and(|g| wanted.contains(&Some(g as u32))) {
        return Ok(());
    }
    let wanted: Vec<String> = wanted.iter().flatten().map(|w| w.to_string()).collect();
    let got = got.map_or("a value that is not a constant".to_string(), |g| g.to_string());
    Err(Stop::Mismatch(
        format!(
            "binary passes the flag {got} to __{plain}_chk where the source passes {}",
            wanted.join(" or ")
        ),
        None,
    ))
}

fn vacuity_audit() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CVERIF_CHECK_VACUOUS").is_some())
}

/// Is there code of the image at `addr` (a call's target): an executable segment, not an
/// address an undefined symbol of an object file was given.
fn code_at(image: &Image, addr: u32) -> bool {
    let a = addr & !1;
    !image.externals.contains_key(&a)
        && !image.externals.contains_key(&(a | 1))
        && image.segment_at(a).is_some_and(|s| s.exec)
}

/// Library functions with a fortified variant taking the size of the destination last.
const FORTIFIED: [&str; 10] = [
    "memcpy", "memmove", "mempcpy", "memset", "strcpy", "stpcpy", "strcat", "strncpy", "stpncpy", "strncat",
];

/// `printf` functions with a fortified variant, and where it takes a flag and the size of
/// the destination.
const FORTIFIED_PRINTF: [(&str, usize); 4] = [("sprintf", 1), ("vsprintf", 1), ("snprintf", 2), ("vsnprintf", 2)];

thread_local! {
    /// The attempt in progress named a callee to follow because the prover gave up on a path
    /// (not because the two sides differed there).
    static GAVE_UP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Why the attempt in progress named a callee to follow: what failed where the call was
    /// compared as a call.
    static CULPRIT_WHY: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// Where the binary was (the address of its call) when it last called a function where
    /// the source was doing something else (see `verify_following_once`).
    static PARTED_AT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    /// Source call the binary may have expanded after an earlier call
    /// of the same function at a different location.
    static PARTED_SITE: std::cell::Cell<Option<CallSite>> = const {std::cell::Cell::new(None)};
    /// The binary passed the address of a local at a place in the frame that depends on the
    /// stack pointer's value, since this was last cleared (see `verify_aligned`).
    static UNPLACED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The attempt that follows every callee, after callees followed one after the other all
/// left the binary at the same call (see `verify_following_once`), gets this fraction of a
/// function's budget (work and paths).
const FOLLOW_SHARE: u64 = 4;

/// Where a function is not proved after the source followed callees whose calls failed to
/// compare: the first such failure, which is what to look at (an attempt that follows a
/// callee the binary calls has both sides run it, and may then stop at its loop or the
/// budget, which says nothing of the call).  Said after the rest of the detail.
fn with_culprit(prog: &Program, fid: u32, mut o: FuncOutcome, first: &Option<String>) -> FuncOutcome {
    // An object that could not be located, met only where a callee was followed after the
    // calls compared as calls differed (a write-only static of the callee's unit, two levels
    // down), and not one the function's own source names: what is not settled is in the
    // callee, which is verified (and reported) on its own.  INCONCLUSIVE, naming both, rather
    // than UNSUPPORTED.  (Either way nothing is proved.)
    if let (Status::Unsupported(u), Some(why)) = (&o.report.status, first)
        && let Some(name) = unlocated_name(u)
        && unlocated_name(why).is_none()
        && !names_global(prog, fid, name)
    {
        let why = why.split(" for ").next().unwrap_or(why);
        let why: String = why.chars().take(200).collect();
        o.report.status = Status::Inconclusive(format!("{u}, in a callee followed{CALLS_COMPARED}{why}"));
    }
    if let (Status::Bounded(d), Some(why)) = (&mut o.report.status, first) {
        // (the reason without its counterexample)
        let why = why.split(" for ").next().unwrap_or(why);
        let why: String = why.chars().take(200).collect();
        d.push_str(&format!("{CALLS_COMPARED}{why}"));
    }
    o
}

/// The object a reason says could not be located in the binary (see `prove_eq`).
fn unlocated_name(why: &str) -> Option<&str> {
    let (_, rest) = why.split_once("uses `")?;
    let (name, rest) = rest.split_once('`')?;
    rest.starts_with(", which could not be located").then_some(name)
}

/// Whether the source of function `fid` names a global object called `name`.
fn names_global(prog: &Program, fid: u32, name: &str) -> bool {
    fn walk(p: &Program, e: &crate::c::ast::Expr, name: &str) -> bool {
        if let crate::c::ast::EK::Global(g) = e.kind
            && &*p.globals[g as usize].name == name
        {
            return true;
        }
        e.children().into_iter().any(|x| walk(p, x, name))
    }
    let f = &prog.funcs[fid as usize];
    f.body.as_ref().is_some_and(|b| b.exprs().any(|e| walk(prog, e, name)))
}

/// How the detail of a `BOUNDED` result introduces the failure of the attempt that compared
/// calls as calls (see `with_culprit`).
const CALLS_COMPARED: &str = "; calls compared first: ";

const RUST_CORE_PATHS: &str = "Rust core paths and std re-exports refer to the standard core library";

/// Whether the attempt that compared calls as calls found the binary passing another value
/// to a call than the source does (the calls themselves in step): what a function compiled
/// for its callers with another calling convention shows (see `private_conventions`).
fn argument_differed(status: &Status) -> bool {
    matches!(status, Status::Bounded(d) if d.split(CALLS_COMPARED).nth(1).is_some_and(|w| w.starts_with("argument ")))
}

/// What the reason of a failure says where the binary calls a routine whose code is not in
/// the input for what the source does (see `verify_modular`).
const NO_CODE: [&str; 2] = ["and the input has no code of", "whose code is not in the input"];

/// Callees followed one after the other before every callee is followed.
const MODULAR_RETRIES: usize = 6;

fn unused_result(env: &CEnv, image: &Image, f: u32) -> bool {
    env.callers.result_unused.get(f as usize).copied().unwrap_or(false)
        && env.func_addr[f as usize]
            .and_then(|a| image.func_at(a))
            .is_some_and(|s| !s.global)
}

type CallSite = (u32, crate::c::lex::Loc);

/// Finishing an interrupted modular attempt must keep comparing indirect
/// calls as events on both sides. Enumerating all targets on that last pass
/// can enter a callback whose helpers are still opaque while its binary
/// has inlined them, spuriously reporting a missing call (#138).
#[derive(Clone, Copy, PartialEq, Eq)]
enum CallMode {
    /// Stop early if a callee should be followed instead.
    Retry,
    /// Keep the same modular call policy, exploring to a verdict.
    Finish,
    /// Follow the callees, including possible targets of function pointers.
    Follow,
}

/// One attempt with the given set of opaque callees.  Also returns the callee to follow
/// instead when the attempt failed in a way that treating it as an event could explain.
fn verify_attempt(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    fid: u32,
    opts: &Options,
    (opaque, calls, inline_at): (std::sync::Arc<Vec<bool>>, CallMode, Option<CallSite>),
    self_model: bool,
) -> (FuncOutcome, Option<u32>) {
    let f = &prog.funcs[fid as usize];
    // (`CVERIF_WORKPROF`: this function's profile, apart from that of a caller under way.)
    let _prof = crate::workprof::begin();
    COPIES.with(|c| {
        *c.borrow_mut() = (env.copies.iter())
            .flat_map(|(&a, &f)| [Some(a), env.func_addr[f as usize]].map(|x| (x, f)))
            .filter_map(|(a, f)| Some((a?, prog.funcs[f as usize].name.to_string())))
            .chain(env.several.iter().cloned())
            .collect();
    });
    let sym = (opts.at.or(env.func_addr[fid as usize]))
        .and_then(|a| image.func_at(a))
        .expect("entry has a symbol");
    let start = Instant::now();
    let mut out = FuncOutcome {
        report: FuncReport {
            name: match opts.at {
                Some(a) if env.func_addr[fid as usize] != Some(a) => copy_name(&f.name, a),
                _ => f.name.to_string(),
            },
            addr: sym.addr,
            size: sym.size,
            status: Status::Proved,
            paths: 0,
            undefined_paths: 0,
            millis: 0,
            sat_calls: 0,
            conflicts: 0,
            work: 0,
            cert: Default::default(),
            detail: None,
            modulo: Vec::new(),
            unconditional: false,
            note: None,
            no_snan: false,
            constant_time: None,
            cached: false,
            assumes: Vec::new(),
            given: None,
            hazards: Vec::new(),
            assembly: false,
            library: None,
            library_pending: None,
            given_align: 1,
            call_align: Vec::new(),
            given_no_snan: false,
            widen_non_snan: false,
        },
        cov: BTreeSet::new(),
        bytes: BTreeSet::new(),
    };
    if let Some(variant) = prog.rust.get(&fid).and_then(|a| a.return_variant) {
        if sym.global {
            out.report.status = Status::Unsupported("--rust-return requires a local Rust symbol".into());
            return (out, None);
        }
        out.report.assumes.push(format!(
            "Rust {} returns only the {variant:?} payload in r0, with no tag word",
            f.name
        ));
    }
    if prog.naked.contains(&f.name) && !naked_noreturn_calls(prog, f) {
        verify_naked(prog, image, env, fid, sym, &mut out);
        if out.report.status == Status::Proved && prog.rust.contains_key(&fid) {
            out.report.assumes.push(RUST_CORE_PATHS.into());
            if opts.ct_spec.as_ref().is_some_and(|s| s.is_ct(&f.name)) {
                out.report.status = Status::Inconclusive("assembly identity does not establish constant time".into());
            }
        }
        out.report.millis = start.elapsed().as_millis();
        return (out, None);
    }
    let blocks = match locate_blocks(image, f, sym) {
        Ok((blocks, ranges)) => {
            out.bytes.extend(ranges.iter().flat_map(|&(a, b)| a..b));
            blocks
        }
        Err(why) => {
            out.report.status = Status::Unsupported(why);
            return (out, None);
        }
    };
    let mut ctx = Ctx::new(opts.limits);
    ctx.no_snan = opts.no_snan;
    ctx.stack_guard = stack_guard(image);
    ctx.merge = opts.merge;
    // Diagnostic arguments and unresolved panic handlers are outside the abort
    // contract. They may themselves observe a secret.
    ctx.rust_panic_abort = opts.rust_panic_abort && opts.ct_spec.is_none();
    ctx.profile = std::env::var_os("CVERIF_DEBUG").is_some();
    ctx.order = opts.order;
    ctx.contract = opts.contract;
    // Paths are split on where a store through a pointer of unknown target lands
    // (`Ctx::alias_split`) only in a function with a loop of its own.  Without a loop, a
    // later read of the bytes holds the choice once per store the path made, a number the
    // path bounds, and keeping the choice costs less than the up to `n + m` paths each split
    // makes (MicroPython's `qstr_from_strn`: twice the paths).  In a loop, the choices nest
    // once per iteration, which is what the split is for.  (Either way the reads are exact:
    // the split only chooses how the same values are written.)
    ctx.split_aliases &= f.body.as_ref().is_some_and(loops::has_loop);
    // (Each attempt assumes afresh which unnamed functions are which.)
    UNIFIED.with(|u| {
        if let Some(map) = u.borrow_mut().as_mut() {
            map.clear();
        }
    });
    crate::explain::report::begin_function(opts.dump);
    // Explanations of the first path that failed in each way.
    let mut why_inconclusive: Option<crate::explain::Explanation> = None;
    let mut why_bounded: Option<crate::explain::Explanation> = None;
    let mut why_mismatch: Option<crate::explain::Explanation> = None;
    if opts.check_solver || opts.certify {
        ctx.prover = crate::bv::Prover::configured(opts.check_solver, opts.certify);
    }
    ctx.set_budget(opts.work_limit, opts.max_terms, opts.deadline_for(start));
    ctx.prover.rom = image
        .segments
        .iter()
        .filter(|s| !s.writable)
        .map(|s| (s.addr, s.data.clone()))
        .collect();
    // Objects nothing can modify hold their initial contents on the binary side as well.
    ctx.prover.rom.extend(env.frozen.iter().cloned());
    // Signature check.
    let scalar = |t| prog.is_scalar(t);
    let record = |t| matches!(prog.ty(t), Type::Record(_)) && prog.size_of(t).is_some_and(|s| s > 0);
    let passable = |t| scalar(t) || record(t);
    if !(f.ty.ret == VOID || passable(f.ty.ret)) || !f.ty.params.iter().all(|&t| passable(t)) {
        out.report.status = Status::Unsupported("non-integer parameter or return type".into());
        return (out, None);
    }
    // The hard-float convention passes floating-point values and homogeneous aggregates of them
    // in s0-s15; variadic functions use the base convention throughout.
    let hard = image.hard_float && !f.variadic_def;
    let indirect_copy = |t| crate::rust::native_copy(prog, fid, t) && prog.size_of(t).is_some_and(|n| n > 4);
    // A clone can omit a parameter, leaving the others where the calling
    // convention puts them without it. The source's omitted value is free.
    let dropped = opts.dropped.map(|d| d as usize);
    // A native scalar pair passes as two independent scalar arguments.
    // Classify each separately so a doubleword can require alignment even
    // inside a pair, and the two fields can straddle registers and stack.
    let physical =
        f.ty.params
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != dropped)
            .flat_map(|(_, &t)| match crate::rust::tagged::native_scalar_pair(prog, fid, t) {
                Some([a, b]) => [Some(a.ty), Some(b.ty)],
                None => {
                    let physical = crate::rust::tagged::borrow_variant(prog, t)
                        .map_or_else(|| crate::rust::unwrap_transparent(prog, t), |(view, _)| view);
                    [Some(physical), None]
                }
            })
            .flatten();
    let mut classes = Vec::new();
    let mut shapes = Vec::new();
    // The caller location is a trailing word in the native ABI, absent
    // from source expressions. Keep its register or stack value free.
    let tracked = prog.rust.get(&fid).is_some_and(|a| a.track_caller);
    for t in physical.chain(tracked.then_some(crate::c::ast::UINT)) {
        let (size, align8) = if crate::rust::tagged::pair(prog, t) {
            (8, false)
        } else if indirect_copy(t) {
            (4, false)
        } else {
            (prog.size_of(t).unwrap_or(4), prog.natural_align_of(t) == 8)
        };
        shapes.push((size, align8));
        if let Some(why) = prog.vector_call_refused(t) {
            out.report.status = Status::Unsupported(why.into());
            return (out, None);
        }
        match crate::hardfp::candidate(prog, t) {
            Ok(Some(class)) if hard && !crate::rust::native_copy(prog, fid, t) => {
                classes.push(crate::hardfp::vfp_class(class))
            }
            Ok(_) => {
                classes.push(crate::hardfp::Class::Core {
                    words: size.div_ceil(4).max(1),
                    align8,
                });
            }
            Err(crate::hardfp::UnionFp) if hard => {
                out.report.status = Status::Unsupported(crate::hardfp::unmodelled(prog, t).into());
                return (out, None);
            }
            Err(crate::hardfp::UnionFp) => {}
        }
    }
    if let Some(why) = prog.vector_call_refused(f.ty.ret) {
        out.report.status = Status::Unsupported(why.into());
        return (out, None);
    }
    let native_result_layout = crate::rust::native_result_layout(prog, fid, f.ty.ret);
    let ret_fp = match crate::hardfp::candidate(prog, f.ty.ret) {
        Ok(r) => r.filter(|_| hard && !native_result_layout),
        Err(crate::hardfp::UnionFp) if hard => {
            out.report.status = Status::Unsupported(crate::hardfp::unmodelled(prog, f.ty.ret).into());
            return (out, None);
        }
        Err(crate::hardfp::UnionFp) => None,
    };
    // Shared symbolic inputs.
    let mut regs = [0 as T; 16];
    for (i, r) in regs.iter_mut().enumerate().take(13) {
        *r = ctx.named_sym(&format!("r{i}"), 32);
    }
    if let Some(sb) = image.static_base {
        // Read-write position independence: r9 holds the base of the data area.
        regs[9] = ctx.tm.konst(32, sb as u64);
    }
    regs[13] = ctx.private_base("SP0");
    // (One case of the low bits of the stack pointer: see `verify_function`.)
    let sp_bits = match opts.sp_phase {
        Some((bits, phase)) => {
            ctx.tm.set_aligned(regs[13], bits);
            regs[13] = ctx.tm.add_const(regs[13], phase as u64);
            bits
        }
        None => 3,
    };
    regs[14] = ctx.named_sym("LR0", 32);
    regs[15] = ctx.tm.konst(32, 0);
    let fregs: [T; 32] = std::array::from_fn(|i| ctx.named_sym(&format!("s{i}"), 32));
    let lr0 = regs[14];
    let mut pre = Vec::new();
    // The public interface keeps the stack 8-byte aligned.
    let low = ctx.tm.extract(regs[13], 0, 3);
    let z3 = ctx.tm.konst(3, 0);
    pre.push(ctx.tm.eq(low, z3));
    // The stack is not at the very bottom or top of the address space: no address in the
    // function's frame or in its incoming arguments is null or wraps around.
    let floor = ctx.tm.konst(32, 2 * FRAME_SPAN as u64);
    let ceil = ctx.tm.konst(32, (FRAME_SPAN as u64).wrapping_neg() & 0xffff_ffff);
    pre.push(ctx.tm.ule(floor, regs[13]));
    pre.push(ctx.tm.ule(regs[13], ceil));
    // What every store to a static written by name only leaves in it (see `CEnv::ranges`).
    for &(addr, size, signed, lo, hi) in &env.ranges {
        if crate::c::exec::NO_BINARY_ADDRESS.contains(&addr) {
            continue;
        }
        let a = ctx.tm.konst(32, addr as u64);
        let v = ctx.tm.load(0, a, size);
        let w = size * 8;
        let m = if w >= 64 { u64::MAX } else { (1u64 << w) - 1 };
        let (l, h) = (ctx.tm.konst(w, lo as u64 & m), ctx.tm.konst(w, hi as u64 & m));
        let (c1, c2) = if signed {
            (ctx.tm.sle(l, v), ctx.tm.sle(v, h))
        } else {
            (ctx.tm.ule(l, v), ctx.tm.ule(v, h))
        };
        pre.push(ctx.tm.and(c1, c2));
    }
    if sp_bits == 3 {
        ctx.tm.set_aligned(regs[13], 3);
    }
    // Nor is it in read-only memory of the image (code, constants): the frame is written.
    // (A pointer into a table of constants is then not a pointer into a local: see
    // `Ctx::stack_facts`.)
    ctx.stack_facts.clear();
    for seg in image.segments.iter().filter(|s| !s.writable && !s.data.is_empty()) {
        let lo = seg.addr as u64;
        let hi = lo + seg.data.len() as u64;
        if hi + FRAME_SPAN as u64 > 0xffff_ffff || lo < FRAME_SPAN as u64 {
            continue;
        }
        // [SP0 - FRAME_SPAN, SP0 + FRAME_SPAN) is below the segment or above it.
        let below = ctx.tm.konst(32, lo - FRAME_SPAN as u64);
        let above = ctx.tm.konst(32, hi + FRAME_SPAN as u64);
        let a = ctx.tm.ule(regs[13], below);
        let b = ctx.tm.ule(above, regs[13]);
        let apart = ctx.tm.or(a, b);
        ctx.stack_facts.push(apart);
    }
    // A structure larger than four bytes is returned in memory the caller provides: r0 holds
    // its address.  The caller guarantees that nothing else designates that memory, so it is
    // modelled as a private object.
    let ret_slot = if prog.base_result_buffer(f.ty.ret).is_some()
        && !prog.rust_transparent.contains_key(&f.ty.ret)
        && !crate::rust::native_slice_result(prog, fid)
        && crate::rust::tagged::thin_variant(prog, f.ty.ret).is_none()
        && !crate::rust::tagged::pair(prog, f.ty.ret)
        && crate::rust::tagged::native_word_pair(prog, fid, f.ty.ret).is_none()
        && ret_fp.is_none()
    {
        let slot = ctx.private_base("RET0");
        regs[0] = slot;
        // Rust guarantees the type's alignment for native results and
        // C ABI data enums. A byte array can begin at any address.
        let align = if native_result_layout || prog.rust_data_enums.contains_key(&f.ty.ret) {
            prog.align_of(f.ty.ret)
        } else {
            4
        };
        assume_slot_alignment(&mut ctx, &mut pre, slot, align);
        Some(slot)
    } else {
        None
    };
    let mut args = Vec::new();
    let mut stack_args = Vec::new();
    let mut struct_args = Vec::new();
    let mut copy_slots = Vec::new();
    // The words that carry each parameter (for the constant-time checker).
    let mut param_words: Vec<Vec<T>> = Vec::new();
    let first_reg = ret_slot.is_some() as u8;
    let all_locs: Vec<Vec<Word>> = if hard {
        crate::hardfp::arg_words(&classes, first_reg)
    } else {
        arg_words(&shapes, first_reg)
            .into_iter()
            .map(|l| {
                l.into_iter()
                    .map(|w| match w {
                        WordLoc::Reg(n) => Word::Reg(n),
                        WordLoc::Stack(o) => Word::Stack(o),
                    })
                    .collect()
            })
            .collect()
    };
    let mut places = all_locs.into_iter();
    // (the parameter each word of `stack_args` carries)
    let mut stack_owner: Vec<usize> = Vec::new();
    for (i, &ty) in f.ty.params.iter().enumerate() {
        if Some(i) == dropped {
            let w = prog.bits(ty);
            let vw = if crate::rust::tagged::boolean_scalar(prog, ty) {
                1
            } else {
                w
            };
            let narrow = ctx.named_sym(&format!("unpassed{i}:{vw}"), vw);
            args.push(ctx.tm.resize(narrow, w, false));
            continue;
        }
        let Some(mut locs) = places.next() else { break };
        let fields = crate::rust::tagged::native_scalar_pair(prog, fid, ty);
        if fields.is_some() {
            locs.extend(places.next().unwrap());
        }
        let mut words: Vec<T> = locs
            .iter()
            .map(|loc| match *loc {
                Word::Reg(n) => regs[n as usize],
                Word::S(n) => fregs[n as usize],
                Word::Stack(off) => {
                    let s = ctx.named_sym(&format!("stk{off}"), 32);
                    stack_args.push((off, s));
                    stack_owner.push(i);
                    s
                }
            })
            .collect();
        if indirect_copy(ty) {
            // The caller hands over a private copy. Its contents, not its
            // address, are the value inputs (including for constant time).
            let base = ctx.private_base(&format!("&arg{i}"));
            let size = prog.size_of(ty).unwrap();
            assume_slot_alignment(&mut ctx, &mut pre, base, prog.align_of(ty));
            match locs.as_slice() {
                [Word::Reg(n)] => regs[*n as usize] = base,
                [Word::Stack(_)] => stack_args.last_mut().unwrap().1 = base,
                _ => unreachable!(),
            }
            let data: Vec<_> = (0..size.div_ceil(4))
                .map(|j| ctx.named_sym(&format!("copy_arg{i}.{j}"), 32))
                .collect();
            crate::rust::nonzero::assume_array(prog, ty, &mut ctx.tm, &data, &mut pre);
            crate::rust::variant::assume_input(prog, ty, &mut ctx.tm, &data, &mut pre);
            crate::rust::tagged::assume_enum_fields(prog, fid, ty, &mut ctx.tm, &data, &mut pre);
            param_words.push(data.clone());
            copy_slots.push((struct_args.len(), size));
            struct_args.push((base, data));
            args.push(base);
            continue;
        }
        // Native Rust leaves upper bits of narrow integers unspecified.
        // Under the C ABI a transparent integer wrapper inherits the
        // field's extension, unlike a record with a single field.
        let carrier = crate::rust::unwrap_transparent(prog, ty);
        let w = prog.bits(carrier);
        let is_bool = crate::rust::tagged::boolean_scalar(prog, carrier);
        let unextended = !is_bool && prog.rust.get(&fid).is_some_and(|a| a.narrow_abi);
        if w < 32 && !unextended && locs.len() == 1 && !matches!(locs[0], Word::S(_)) {
            // The caller passes narrow arguments already extended to a full register: the
            // word *is* the extension of a narrow value (a fact the terms can then use, which
            // a side condition on a 32-bit symbol would hide from the normaliser).
            let (name, vw) = match locs[0] {
                Word::Reg(n) | Word::S(n) => (format!("r{n}"), if is_bool { 1 } else { w }),
                Word::Stack(off) => (format!("stk{off}"), if is_bool { 1 } else { w }),
            };
            let narrow = ctx.named_sym(&format!("{name}:{vw}"), vw);
            let v = ctx.tm.resize(narrow, w, false);
            let word = ctx.tm.resize(v, 32, prog.is_signed(carrier));
            match locs[0] {
                Word::Reg(n) | Word::S(n) => regs[n as usize] = word,
                Word::Stack(off) => {
                    if let Some(slot) = stack_args.iter_mut().rev().find(|s| s.0 == off) {
                        slot.1 = word;
                    }
                }
            }
            words[0] = word;
        }
        crate::rust::nonzero::assume_array(prog, ty, &mut ctx.tm, &words, &mut pre);
        param_words.push(words.clone());
        if record(ty) {
            // Passed by value: the C side sees an object holding the words the caller passed.
            let base = ctx.private_base(&format!("&arg{i}"));
            if let Some([a, b]) = fields {
                // A NonNull slice is a pair with a nonzero first word.
                // Its raw length has no reference or allocation bound.
                if prog.rust_non_null.contains_key(&a.ty) {
                    pre.push(ctx.tm.nonzero(words[0]));
                }
                // Unlike pair results, each incoming i1 is zero extended
                // to its whole word. Check before packing narrow fields or
                // inserting a gap next to a 64-bit field in the source.
                for (field, word) in [(a, words[0]), (b, *words.last().unwrap())] {
                    if field.ty == crate::c::ast::BOOL
                        || !prog.rust_data_enums.contains_key(&ty)
                            && crate::rust::tagged::boolean_scalar(prog, field.ty)
                    {
                        let one = ctx.tm.konst(32, 1);
                        pre.push(ctx.tm.ule(word, one));
                    }
                }
            }
            if let Some([a, b]) = fields
                && b.offset == 8
                && prog.bits(a.ty) <= 32
            {
                // A small field followed by a doubleword has a gap in
                // the source object, even when passed without a gap.
                words.insert(1, ctx.named_sym(&format!("padding_arg{i}"), 32));
            } else if let Some([_, b]) = fields
                && b.offset < 4
            {
                // Two small fields can share a word in the source object.
                // Only their low bits carry values, padding is unspecified.
                let split = (b.offset * 8) as u8;
                let lo = ctx.tm.trunc(words[0], split);
                let hi = ctx.tm.trunc(words[1], 32 - split);
                words[0] = ctx.tm.concat(hi, lo);
                words.pop();
            }
            if let Some((inner, set)) = crate::rust::tagged::borrow_variant(prog, ty) {
                // Only the pointer and (for a slice) length travel across
                // the ABI. Rebuild the logical tag from the pointer.
                if let Some(size) = crate::rust::borrow_size(prog, inner) {
                    let end = ctx.tm.add_const(words[0], size.into());
                    pre.push(ctx.tm.ule(words[0], end));
                }
                let live = ctx.tm.nonzero(words[0]);
                let flag = if set { live } else { ctx.tm.not(live) };
                words.push(ctx.tm.zext(flag, 32));
            }
            let pair = crate::rust::tagged::pair_bytes(prog, ty);
            if pair.is_some() || crate::rust::tagged::tag_only(prog, ty) {
                // The i1 parameter is zero extended. For i16 the upper
                // half of the argument register remains unconstrained.
                let bits = if pair == Some(2) { 16 } else { 32 };
                let tag = ctx.tm.trunc(words[0], bits);
                let one = ctx.tm.konst(bits, 1);
                pre.push(ctx.tm.ule(tag, one));
            }
            if let Some(bytes) = pair {
                // Discriminant first in the ABI, payload first in the IR.
                words.swap(0, 1);
                if bytes < 4 {
                    let split = bytes * 8;
                    let payload = ctx.tm.trunc(words[0], split);
                    let tag = ctx.tm.trunc(words[1], 32 - split);
                    words[0] = ctx.tm.concat(tag, payload);
                    words.pop();
                }
            }
            crate::rust::variant::assume_input(prog, ty, &mut ctx.tm, &words, &mut pre);
            crate::rust::tagged::assume_enum_fields(prog, fid, ty, &mut ctx.tm, &words, &mut pre);
            struct_args.push((base, words));
            args.push(base);
            continue;
        }
        let raw = if words.len() == 2 {
            ctx.tm.concat(words[1], words[0])
        } else {
            words[0]
        };
        let v = ctx.tm.trunc(raw, w);
        if let Some(empty) = crate::rust::tagged::char_empty(prog, ty) {
            let scalar = crate::rust::character::valid(&mut ctx.tm, v);
            let word = ctx.tm.konst(32, empty);
            let absent = ctx.tm.eq(v, word);
            pre.push(ctx.tm.or(scalar, absent));
        }
        if crate::rust::tagged::bool_niche(prog, ty) {
            let max = ctx.tm.konst(8, crate::rust::tagged::EMPTY_BOOL);
            pre.push(ctx.tm.ule(v, max));
        }
        if let Some((tags, empty)) = crate::rust::tagged::enum_niche(prog, ty) {
            let word = ctx.tm.konst(w, empty);
            let mut valid = ctx.tm.eq(v, word);
            for &tag in tags {
                let word = ctx.tm.konst(w, tag);
                let matches = ctx.tm.eq(v, word);
                valid = ctx.tm.or(valid, matches);
            }
            pre.push(valid);
        }
        // Bare NonZero and NonNull inputs exclude zero. An optional
        // input with the same width uses zero to select the None branch.
        if crate::rust::nonzero::base(ty).is_some() || prog.rust_non_null.contains_key(&ty) {
            pre.push(ctx.tm.nonzero(v));
        }
        if prog.is_ptr(ty) {
            // A pointer the caller passes cannot point into stack the function has yet to allocate.
            let below = ctx.tm.add_const(regs[13], (FRAME_SPAN as u64).wrapping_neg());
            let d = ctx.tm.sub(v, below);
            let span = ctx.tm.konst(32, FRAME_SPAN as u64);
            pre.push(ctx.tm.ule(span, d));
        }
        args.push(v);
    }
    // A function that can only be entered from the calls in its translation unit is
    // verified for the argument values those calls pass: the compiler specialises it for
    // them (see `c::callers` for why that is the whole truth).
    if !sym.global
        && let Some(given) = env.callers.given.get(fid as usize)
    {
        let mut said = Vec::new();
        for (i, set) in given.iter().enumerate() {
            // (A parameter the function never uses is verified for any value: a call
            // compared as a call does not compare it, see `unused_param`.)
            if unused_param(env, fid, i) {
                continue;
            }
            let name = || {
                f.locals
                    .get(i)
                    .map_or_else(|| format!("argument {}", i + 1), |l| l.name.to_string())
            };
            let bound = (env.callers.below.get(fid as usize)).and_then(|b| b.get(i).copied().flatten());
            if let (None, Some(bound), Some(&v)) = (set, bound, args.get(i))
                && ctx.tm.width(v) == 32
            {
                let k = ctx.tm.konst(32, bound);
                pre.push(ctx.tm.ult(v, k));
                said.push(format!("{} < {bound}", name()));
            }
            if let Some(&align) = env.callers.alignment.get(fid as usize).and_then(|a| a.get(i))
                && align > 1
                && let Some(&v) = args.get(i)
                && ctx.tm.width(v) == 32
            {
                let bits = align.trailing_zeros() as u8;
                let low = ctx.tm.extract(v, 0, bits);
                let zero = ctx.tm.konst(bits, 0);
                pre.push(ctx.tm.eq(low, zero));
                said.push(format!("{} aligned to {align} bytes", name()));
            }
            let nonzero = (env.callers.nonzero.get(fid as usize)).is_some_and(|b| b.get(i).copied().unwrap_or(false));
            if let (None, true, Some(&v)) = (set, nonzero, args.get(i)) {
                let z = ctx.tm.konst(ctx.tm.width(v), 0);
                let eq = ctx.tm.eq(v, z);
                pre.push(ctx.tm.not(eq));
                // (Nonzero because a call passes an address: the C rule that makes it so is
                // named, see `c::callers::address_nonzero`.)
                let address =
                    (env.callers.nonzero_address.get(fid as usize)).is_some_and(|b| b.get(i).copied().unwrap_or(false));
                said.push(if address {
                    format!("{} != 0 (an object's address)", name())
                } else {
                    format!("{} != 0", name())
                });
            }
            let (Some(set), Some(&v)) = (set, args.get(i)) else {
                continue;
            };
            let w = ctx.tm.width(v);
            let mut any = ctx.tm.fals();
            for &c in set {
                let k = ctx.tm.konst(w, c);
                let eq = ctx.tm.eq(v, k);
                any = ctx.tm.or(any, eq);
            }
            pre.push(any);
            let vals: Vec<String> = set.iter().map(|c| c.to_string()).collect();
            let name = f
                .locals
                .get(i)
                .map_or_else(|| format!("argument {}", i + 1), |l| l.name.to_string());
            said.push(match (set.first(), set.last()) {
                (Some(&a), Some(&b)) if set.len() > 2 && b - a + 1 == set.len() as u64 => format!("{name} in {a}..{b}"),
                _ if set.len() == 1 => format!("{name} = {}", vals[0]),
                _ => format!("{name} in {{{}}}", vals.join(", ")),
            });
        }
        if !said.is_empty() {
            out.report.given = Some(format!("for {}: all callers", said.join(", ")));
        }
    }
    let result_unused = unused_result(env, image, fid);
    if result_unused {
        let said = "result not compared: no caller uses it".to_string();
        out.report.given = Some(match out.report.given.take() {
            Some(g) => format!("{g}; {said}"),
            None => said,
        });
    }
    if f.variadic_def {
        // The variable arguments: whatever the caller left in the remaining argument
        // registers and in the first stack words after the named arguments.
        let start = crate::c::exec::va_start_word(&shapes, ret_slot.is_some() as u8);
        for w in start..start.max(4) + VA_STACK_WORDS {
            if w < 4 {
                args.push(regs[w as usize]);
            } else {
                let off = (w - 4) * 4;
                let s = ctx.named_sym(&format!("stk{off}"), 32);
                stack_args.push((off, s));
                args.push(s);
            }
        }
    }
    // The stack words at the end of the incoming arguments that carry parameters the
    // function never uses are not its own (see `unused_param`): a caller that does not pass
    // them (clang) keeps its own data there, so the function is held to leave them alone,
    // like the caller's frame above them, and a call to it compared as a call keeps them.
    if !sym.global && dropped.is_none() && !f.variadic_def {
        while stack_owner.last().is_some_and(|&i| unused_param(env, fid, i)) {
            stack_owner.pop();
            stack_args.pop();
        }
    }
    if tracked && let Some([Word::Stack(off)]) = places.next().as_deref() {
        stack_args.push((*off, ctx.named_sym(&format!("stk{off}"), 32)));
    }
    let ct = ct_hooks::ct_setup(&mut ctx, opts, prog, fid, &args, &param_words, &pre, &regs);
    let (rt_fn, rt_cands) = rt_locals_of(prog, fid, &opaque);
    let job = Job {
        prog,
        image,
        env,
        fid,
        entry: sym.addr,
        regs,
        fregs,
        hard,
        args,
        stack_args,
        caller_frame: caller_frame(opts, &f.name),
        struct_args,
        copy_slots,
        ret_slot,
        lr0,
        mmio: &opts.mmio,
        blocks: std::sync::Arc::new(blocks),
        opaque_names: (opaque.iter().enumerate())
            .filter(|o| *o.1)
            .map(|(i, _)| (prog.funcs[i].name.to_string(), i as u32))
            .collect(),
        inline_at,
        entered_past: std::sync::Arc::new(entered_past(prog, image, env, fid, sym.addr, &opaque)),
        opaque,
        calls,
        certify: opts.certify,
        joins: opts.joins && !opts.merge,
        trace: Default::default(),
        swapped: Default::default(),
        stray: Default::default(),
        partial_division: Default::default(),
        targets: Default::default(),
        used: Default::default(),
        used_at: Default::default(),
        one_name_used: Default::default(),
        body_by_name: Default::default(),
        frame_depth: Default::default(),
        places: Default::default(),
        acyclic: Default::default(),
        has_func: Default::default(),
        lib_used: Default::default(),
        lib_align: Default::default(),
        widen_non_snan: Default::default(),
        hypothetical: Default::default(),
        call_map: Default::default(),
        result_unused,
        protector: protector(prog, image, fid),
        rt: Default::default(),
        rt_volatile: Default::default(),
        rt_fn,
        rt_cands,
        rt_map: Default::default(),
        asm_keeps: Default::default(),
        leaf_writes: Default::default(),
        self_model,
        ct,
        cut_miss: Default::default(),
        revisited: Default::default(),
        copy_miss: Default::default(),
        watch: Default::default(),
        found: Default::default(),
    };
    let mut retry: Option<u32> = None;
    let mut bounded: Option<String> = None;
    let mut inconclusive: Option<String> = None;
    let mut explored = 0usize;
    // Iterative deepening on the number of undetermined branches per path, so that loops with an
    // input-dependent trip count are proved for small counts first.
    let max_depth = opts.limits.max_depth;
    let mut schedule: Vec<usize> = [1, 2, 3, 4, 6, 8, 12, 16, 24, 32]
        .into_iter()
        .filter(|&d| d < max_depth)
        .collect();
    schedule.push(max_depth);
    let mut best_paths = 0usize;
    let mut join_retry = None;
    let mut tried_induction = false;
    let mut induction_depth = 3;
    let mut by_induction = false;
    let mut induction_failure: Option<loops::Failure> = None;
    rt_probe(&mut ctx, &job, &pre);
    // (`CVERIF_WORKPROF`: the work done when each phase began, printed with the profile.)
    let mut marks: Vec<(String, u64)> = vec![("paths".into(), ctx.work())];
    'rounds: for (round, &depth) in schedule.iter().enumerate() {
        ctx.limits.max_depth = depth;
        ctx.decisions.clear();
        let mut depth_hit = false;
        inconclusive = None;
        why_inconclusive = None;
        crate::explain::report::begin_round();
        job.rt.borrow_mut().clear();
        job.rt_volatile.borrow_mut().clear();
        out.report.paths = 0;
        out.report.undefined_paths = 0;
        loop {
            ctx.restart(&pre);
            crate::explain::report::begin_path(pre.len());
            explored += 1;
            let res = match run_path(&mut ctx, &job) {
                // A difference in the shape of the two executions (one side calls or returns
                // where the other does not) comes without a witness.  Branches are followed
                // without asking whether the path as a whole is still feasible, so make sure
                // some input takes this path before reporting it.
                Err(Stop::Mismatch(why, None)) => {
                    let never = ctx.tm.fals();
                    match ctx.check(never) {
                        Ok(()) => Err(Stop::Undefined),
                        Err(Some(env)) => Err(Stop::Mismatch(why, Some(env))),
                        Err(None) => Err(Stop::Inconclusive(format!(
                            "{why}: prover gave up on whether the path is feasible"
                        ))),
                    }
                }
                r => r,
            };
            crate::explain::report::end_path(&ctx, Some(prog), fid, &res);
            // Audit aid (`CVERIF_CHECK_VACUOUS=1`): a path counted as proved although no input
            // takes it under the assumptions made is reported; it proves nothing.
            if res.is_ok() && vacuity_audit() {
                let never = ctx.tm.fals();
                if ctx.check(never).is_ok() {
                    let pc = ctx.pc.clone();
                    let plain = matches!(ctx.prover.prove(&mut ctx.tm, &pc, never), crate::bv::Verdict::Proved);
                    eprintln!(
                        "vacuous: {}: a proved path that no input takes ({})",
                        f.name,
                        if plain {
                            "its branch conditions contradict each other"
                        } else {
                            "only because of what the source is assumed not to do"
                        }
                    );
                }
            }
            // A difference on a path where the order of evaluation the language leaves open
            // could be told apart: the path's subtree again, in the other order there (see
            // `Ctx::flip_order`). A different callee usually calls for following its
            // body. If the binary calls the other operand first, try that exact
            // order before expanding either callee (#150).
            // Likewise where the source fused a product the binary did not, or the reverse, in
            // a unit whose build leaves that to the compiler (see `Ctx::flip_contract`).
            if matches!(res, Err(Stop::Mismatch(..) | Stop::Inconclusive(..))) && ctx.flip_contract() {
                if std::env::var_os("CVERIF_DEBUG").is_some() {
                    eprintln!("contraction changed after {:?}", res.as_ref().err());
                }
                continue;
            }
            if let Err(Stop::Mismatch(why, _)) = &res
                && if why.starts_with("binary calls") {
                    job.swapped.get().is_some_and(|k| ctx.flip_calls(k))
                } else {
                    ctx.flip_order()
                }
            {
                if std::env::var_os("CVERIF_DEBUG").is_some() {
                    eprintln!("order turned round after {:?}", res.as_ref().err());
                }
                continue;
            }
            match res {
                Ok(r) => {
                    out.report.paths += 1;
                    out.cov.extend(r.cov);
                    for (a, n) in r.insns.into_iter().chain(r.data) {
                        out.bytes.extend(a..a + n as u32);
                    }
                }
                Err(Stop::Undefined) => out.report.undefined_paths += 1,
                Err(Stop::Halt) => unreachable!("Halt is handled by run_path"),
                Err(Stop::Truncated(why)) => {
                    if why == "branch depth limit" {
                        depth_hit = true;
                        if round + 1 == schedule.len() && why_bounded.is_none() && bounded.is_none() {
                            // Where the exploration gave up: usually inside the loop it cannot bound.
                            why_bounded = Some(crate::explain::report::capture(
                                &ctx,
                                Some(prog),
                                fid,
                                "bounded",
                                &why,
                                None,
                            ));
                        }
                    } else {
                        if bounded.is_none() {
                            why_bounded = Some(crate::explain::report::capture(
                                &ctx,
                                Some(prog),
                                fid,
                                "bounded",
                                &why,
                                None,
                            ));
                        }
                        bounded.get_or_insert(why);
                    }
                }
                // (A difference in a literal a not_sure answer decides, where a callee could
                // be followed: not followed, and no difference either, see
                // `not_sure_difference`.)
                Err(e @ Stop::Mismatch(..)) if not_sure_difference(&e) && job.culprit(&mut ctx).is_some() => {
                    let Stop::Mismatch(why, _) = e else { unreachable!() };
                    let why = format!("{why}{NOT_FOLLOWED}");
                    if inconclusive.is_none() {
                        why_inconclusive = Some(crate::explain::report::capture(
                            &ctx,
                            Some(prog),
                            fid,
                            "inconclusive",
                            &why,
                            None,
                        ));
                    }
                    inconclusive.get_or_insert(why);
                }
                Err(e @ (Stop::Mismatch(..) | Stop::Unsupported(_))) if job.culprit(&mut ctx).is_some() => {
                    if std::env::var_os("CVERIF_DEBUG").is_some() {
                        match &e {
                            Stop::Mismatch(w, _) => eprintln!("  attempt failed: mismatch: {w}"),
                            Stop::Unsupported(w) => eprintln!("  attempt failed: unsupported: {w}"),
                            _ => {}
                        }
                    }
                    if let Stop::Mismatch(w, _) | Stop::Unsupported(w) = &e {
                        CULPRIT_WHY.with(|c| *c.borrow_mut() = Some(w.clone()));
                    }
                    retry = job.culprit(&mut ctx);
                    marks.push(("culprit".into(), ctx.work()));
                    break 'rounds;
                }
                Err(Stop::Inconclusive(why)) if ctx.check_deadline().is_ok() && job.culprit(&mut ctx).is_some() => {
                    if std::env::var_os("CVERIF_DEBUG").is_some() {
                        eprintln!("  attempt failed: inconclusive: {why}");
                    }
                    CULPRIT_WHY.with(|c| *c.borrow_mut() = Some(why.clone()));
                    GAVE_UP.with(|g| g.set(true));
                    retry = job.culprit(&mut ctx);
                    marks.push(("culprit".into(), ctx.work()));
                    break 'rounds;
                }
                Err(Stop::Inconclusive(why)) => {
                    // A prover that gave up because the function's budget ran out is a
                    // limit, not a hard obligation.
                    match ctx.check_deadline() {
                        Err(Stop::Truncated(limit)) => {
                            if bounded.is_none() {
                                // The goal the prover was working on when the budget ran out.
                                let mut e =
                                    crate::explain::report::capture(&ctx, Some(prog), fid, "inconclusive", &why, None);
                                e.outcome = "bounded".into();
                                why_bounded = Some(e);
                            }
                            bounded.get_or_insert(limit);
                        }
                        _ => {
                            if inconclusive.is_none() {
                                why_inconclusive = Some(crate::explain::report::capture(
                                    &ctx,
                                    Some(prog),
                                    fid,
                                    "inconclusive",
                                    &why,
                                    None,
                                ));
                            }
                            inconclusive.get_or_insert(why);
                        }
                    }
                }
                Err(Stop::Mismatch(why, model)) => {
                    why_mismatch = Some(crate::explain::report::capture(
                        &ctx,
                        Some(prog),
                        fid,
                        "mismatch",
                        &why,
                        model.as_deref(),
                    ));
                    // A difference found while an object or function the source uses could not be
                    // located in the image (its address was a free symbol on the source side)
                    // says nothing about the code.
                    let unlocated = ctx
                        .names()
                        .filter(|n| n.starts_with('&') && (n.contains("#g") || n.contains("#f")))
                        .min()
                        .map(|n| n[1..].rsplit_once('#').map_or(&n[1..], |p| p.0).to_string());
                    out.report.status = match unlocated {
                        Some(name) => Status::Unsupported(format!(
                            "uses `{name}`, which could not be located in the binary (no symbol, or several candidates)"
                        )),
                        None => Status::Mismatch(why),
                    };
                    break 'rounds;
                }
                Err(Stop::Unsupported(why)) => {
                    out.report.status = Status::Unsupported(why);
                    break 'rounds;
                }
            }
            best_paths = best_paths.max(out.report.paths);
            if let Err(Stop::Truncated(limit)) = ctx.check_deadline() {
                bounded.get_or_insert(limit);
                break 'rounds;
            }
            if explored >= opts.limits.max_paths {
                bounded.get_or_insert_with(|| "path limit".into());
                break 'rounds;
            }
            if !ctx.next_path() {
                break;
            }
        }
        if crate::workprof::enabled() {
            marks.push((format!("d{depth}:{}:{}", out.report.paths, explored), ctx.work()));
        }
        if !depth_hit {
            break;
        }
        // A loop whose trip count depends on the input: try a proof by induction once the
        // shallow paths have shown no difference.
        let last = round + 1 == schedule.len();
        if !tried_induction && bounded.is_none() && inconclusive.is_none() && (depth >= induction_depth || last) {
            // Before guessing a loop relation, try depths four and
            // six if there is room for both rounds. Forward branches
            // alone can be alignment prefixes and tails around a
            // fixed-count loop. A missing second Rust scan can also
            // take two more decisions to expose than the first scan.
            let forward_only = out.report.paths > 0
                && ctx.forks[crate::sym::BIN_FORWARD] != 0
                && ctx
                    .forks
                    .iter()
                    .enumerate()
                    .all(|(i, &n)| i == crate::sym::BIN_FORWARD || n == 0);
            if depth == 3
                && !last
                && !ctx.merge
                && job.ct.is_none()
                && opts.limits.max_paths.saturating_sub(explored) > (1 << 4) + (1 << 6)
                && (forward_only || (prog.rust.contains_key(&fid) && loops::extra_machine_loop(&job, sym)))
            {
                induction_depth = 6;
                continue;
            }
            tried_induction = true;
            // The attempt gets half of what is left of the budget in work.
            let saved = (ctx.work_limit, ctx.max_terms, ctx.deadline);
            let now = Instant::now();
            // (Half of the time left only where work is not limited: with a work limit, the
            // deadline stays the safety net it is, and the outcome does not depend on how
            // busy the machine is.)
            let half_time = match saved.0 {
                u64::MAX => saved.2.map(|d| if d > now { now + (d - now) / 2 } else { d }),
                _ => saved.2,
            };
            let used = ctx.work();
            let half_work = match saved.0 {
                u64::MAX => u64::MAX,
                limit => used + limit.saturating_sub(used) / 2,
            };
            ctx.set_budget(half_work, saved.1, half_time);
            if std::env::var_os("CVERIF_DEBUG").is_some() {
                eprintln!(
                    "induction: from work {used} of {}, depth {depth}, {explored} paths explored",
                    saved.0
                );
            }
            marks.push(("induction".into(), ctx.work()));
            ctx.prof_enter(|| "induction".into());
            job.watch.set(job.calls == CallMode::Retry);
            let stores = job.ct.as_ref().map(|ct| ct_hooks::StoreCheckpoint::save(&ct.borrow()));
            let proof = loops::prove(&mut ctx, &job, &pre, Code::of_job(&job, sym), &mut join_retry);
            job.watch.set(false);
            ctx.abandon = false;
            ctx.prof_exit();
            marks.push(("after-induction".into(), ctx.work()));
            if std::env::var_os("CVERIF_DEBUG").is_some() {
                eprintln!("induction: done at work {}", ctx.work());
            }
            // (The stage that cuts at path prefixes has an allowance of its own, see
            // `loops::prove`: what it used beyond the half is not taken from the rest.)
            let over = ctx.work().saturating_sub(half_work);
            ctx.set_budget(saved.0.saturating_add(over), saved.1, saved.2);
            let mut proof = proof;
            let found = job.found.take().filter(|_| proof.is_err());
            if found.is_some() {
                proof = Err(loops::Failure::calls_differ());
                // An abandoned induction leaves the exploration that goes on after it what
                // it would have had after one that ran to the end of its half: no more.
                let left = saved.0.saturating_sub(half_work);
                ctx.set_budget(saved.0.min(ctx.work().saturating_add(left)), saved.1, saved.2);
            }
            if let Some(ct) = &job.ct {
                ct.borrow_mut().end_steps(&mut ctx);
            }
            // What the prover gave up on under the reduced budget is not settled.
            ctx.prover.forget_unknown();
            match proof {
                Ok(proof) => {
                    out.report.paths += proof.paths;
                    out.cov.extend(proof.cov);
                    for (a, n) in proof.bytes {
                        out.bytes.extend(a..a + n as u32);
                    }
                    by_induction = true;
                    break;
                }
                Err(f) => {
                    if let Some((stores, ct)) = stores.zip(job.ct.as_ref()) {
                        stores.restore(&mut ct.borrow_mut());
                    }
                    induction_failure = Some(f);
                }
            }
            // Retry with the callee suggested by the induction before a
            // path-by-path exploration can exhaust the budget. Nothing is
            // concluded from the failed attempt, including where the hint
            // came from a step whose starting state was only a guess.
            if let Some((c, why)) = found {
                if std::env::var_os("CVERIF_DEBUG").is_some() {
                    eprintln!("  attempt failed in the induction: mismatch: {why}");
                }
                CULPRIT_WHY.with(|w| *w.borrow_mut() = Some(why));
                retry = Some(c);
                marks.push(("culprit".into(), ctx.work()));
                break 'rounds;
            }
        }
        if last {
            bounded.get_or_insert_with(|| format!("loop bound ({depth} branches per path)"));
        }
    }
    out.report.paths = out.report.paths.max(best_paths);
    // Out of budget path by path, with no difference seen: try once more cut into segments
    // at the points where the paths join (see `loops::joins`), with an allowance of its own.
    let mut join_failure: Option<loops::Failure> = None;
    if out.report.status == Status::Proved
        && retry.is_none()
        && inconclusive.is_none()
        && bounded.is_some()
        && opts.joins
        && !opts.merge
        && opts.work_limit != u64::MAX
        // With no fork and no induction plan to retry, sampling paths
        // for joins just repeats the one path that used up the budget.
        && (join_retry.is_some()
            || ctx.forks.iter().any(|&n| n != 0)
            || !matches!(bounded.as_deref(), Some("work limit" | "time limit")))
    {
        let saved = (ctx.work_limit, ctx.max_terms, ctx.deadline);
        ctx.set_budget(ctx.work() + opts.work_limit / JOIN_SHARE, saved.1, saved.2);
        ctx.prover.forget_unknown();
        let rt_before = (job.rt.borrow().len(), job.rt_volatile.borrow().len());
        // (Where the paths of the function fork is a profile of its exploration path by path,
        // which decides whether merging is tried: not of the paths sampled to cut it.)
        let profile = (ctx.forks, ctx.fork_whys.clone());
        marks.push(("joins".into(), ctx.work()));
        ctx.prof_enter(|| "joins".into());
        let stores = job.ct.as_ref().map(|ct| ct_hooks::StoreCheckpoint::save(&ct.borrow()));
        let mut proof = loops::joins::prove(&mut ctx, &job, &pre, Code::of_job(&job, sym), join_retry);
        ctx.prof_exit();
        if let Some(ct) = &job.ct {
            // (The segments from cut points were checked as loop steps are.)
            ct.borrow_mut().end_steps(&mut ctx);
        }
        (ctx.forks, ctx.fork_whys) = profile;
        ctx.set_budget(saved.0, saved.1, saved.2);
        ctx.prover.forget_unknown();
        // A segment that went through a call that may return twice saw that call from a state
        // the relation allows, not from the entry: what the checks of the second return
        // recorded there is not about the function's paths, and no proof is claimed.
        if (job.rt.borrow().len(), job.rt_volatile.borrow().len()) != rt_before {
            job.rt.borrow_mut().truncate(rt_before.0);
            job.rt_volatile.borrow_mut().truncate(rt_before.1);
            if proof.is_ok() {
                proof = Err(loops::Failure::returns_twice());
            }
        }
        match proof {
            Ok(proof) => {
                out.report.paths = proof.paths;
                out.cov.extend(proof.cov);
                for (a, n) in proof.bytes {
                    out.bytes.extend(a..a + n as u32);
                }
                bounded = None;
                marks.push(("by-joins".into(), ctx.work()));
            }
            Err(f) => {
                if std::env::var_os("CVERIF_DEBUG").is_some() {
                    eprintln!("join cuts: {f:?}");
                }
                if let Some((stores, ct)) = stores.zip(job.ct.as_ref()) {
                    stores.restore(&mut ct.borrow_mut());
                }
                join_failure = Some(f);
            }
        }
    }
    let mut induction_note: Option<(&'static str, String)> = None;
    // An attempt that names a callee to follow stopped at the first path where the two sides
    // call different functions (or where the induction met one), before the paths it had not
    // explored: the status it started with says nothing of those.  It is no proof, whoever
    // reads it (a caller that took it for one reported a binary calling `h` where the source
    // calls `g` PROVED with 0 paths).  The callers that retry read only the callee named.
    if let Some(c) = retry
        && matches!(out.report.status, Status::Proved | Status::Bounded(_))
    {
        out.report.status = Status::Inconclusive(format!(
            "attempt stopped to follow {} before exploring every path",
            prog.funcs[c as usize].name
        ));
        out.cov.clear();
        out.bytes.clear();
    }
    if out.report.status == Status::Proved {
        if let Some(why) = rt_conflict(&job.rt.borrow()) {
            // The proofs of the paths hold for the first return only: none of them counts.
            out.report.status = Status::Inconclusive(why);
            out.cov.clear();
            out.bytes.clear();
        } else if rt_volatile_stale(&job.rt_volatile.borrow()) {
            // A binary that does not read the frame there (it took the value of the first
            // return from a register) passes the check above and is wrong.
            out.report.status = Status::Inconclusive(
                "a call may return a second time: the source reads a volatile local after it and stores to one before a later call, so the value read is the stored one, which the comparison of the first return does not show"
                    .into(),
            );
            out.cov.clear();
            out.bytes.clear();
        } else if let Some(why) = inconclusive {
            out.report.status = Status::Inconclusive(why);
        } else if let Some(why) = bounded {
            // Why the loop was not proved for every trip count.
            let (code, detail) = match &induction_failure {
                Some(f) => (f.code, f.detail.clone()),
                None if tried_induction => ("unsupported-shape", String::new()),
                None => (
                    "not-attempted",
                    format!("{} reached first", why.split(" (").next().unwrap_or(&why)),
                ),
            };
            induction_note = Some((code, detail.clone()));
            let sep = if detail.is_empty() { "" } else { ": " };
            // (and why cutting the function at its joins did not prove it)
            let joins = join_failure.map_or(String::new(), |f| format!("; joins {}", f.code));
            out.report.status = Status::Bounded(format!(
                "{why}; {} paths proved; induction {code}{sep}{detail}{joins}",
                out.report.paths
            ));
        }
    }
    out.report.cert = ctx.prover.cert.clone();
    if let Some(why) = &out.report.cert.failure
        && matches!(out.report.status, Status::Proved | Status::Bounded(_))
    {
        // An UNSAT answer the proof may rest on was not confirmed: claim nothing.
        eprintln!(
            "cverif: CERTIFICATION FAILED in {}: the independent checker rejected an UNSAT answer \
             of the SAT solver ({why}); the function is reported INCONCLUSIVE.  This is a bug in \
             cverif's solver: please report it.",
            f.name
        );
        out.report.status = Status::Inconclusive(format!("certification failed: {why}"));
        why_inconclusive = Some(crate::explain::Explanation {
            outcome: "inconclusive".into(),
            goal: "other".into(),
            what: "certification of the SAT solver's answers".into(),
            reason: format!("certification failed: {why}"),
            ..Default::default()
        });
        out.cov.clear();
        out.bytes.clear();
    }
    ct_hooks::ct_verdict(&job, &mut out, by_induction);
    // A difference found where a call was taken for a division by a routine whose code is not
    // proved to return the remainder: it may come from what the binary read of r1 after the
    // call, which nothing says (see `division_call`).
    if let Status::Mismatch(why) = &out.report.status
        && let Some(name) = job.partial_division.borrow().as_ref()
    {
        out.report.status = Status::Inconclusive(format!(
            "{why}; the binary calls {name} for a division, whose code is not proved to return the remainder in r1"
        ));
    }
    // A difference found by a function that uses a structure whose parts are placed by a
    // choice the image does not confirm may come from that choice, not from the code.
    if matches!(out.report.status, Status::Mismatch(_))
        && let Some(g) = crate::c::exec::uses_unsure_split(prog, env, fid)
    {
        out.report.status = Status::Unsupported(format!(
            "uses `{}`, which the binary holds as separate objects that its bytes do not tell apart (a difference was found under one placement of them)",
            prog.globals[g as usize].name
        ));
    }
    // A difference found where the source called a function of the C library whose code the
    // input lacks (an object file not linked with it): read as a call of an unknown function,
    // which is all the input says of it, while the compiler may have relied on what the
    // library promises (a value kept across `strncpy` past the bytes it writes).  Read again
    // with those calls taken for the library's on both sides: a difference that is still
    // there is one under what the library promises, which is the most a compiler may rely
    // on, and stands; otherwise no difference is shown, and nothing is proved.
    //
    // A freestanding program too (`-ffreestanding` recorded), whose calls of the library's
    // functions are given no meaning, whether the code is here or not: what the call reaches
    // may well be the library's (C23 makes these functions of `<string.h>` part of a
    // freestanding implementation, and GCC and clang require `memcpy`, `memmove`, `memset`
    // and `memcmp` of one, with their standard meaning, and rely on it), so a difference
    // that the library's meaning removes is not one under every reading of the call, and it
    // is not shown either.  It is read again as a hosted program (where the library's
    // meaning is given), and only a difference that still stands is kept: a result proved
    // or bounded so is not one of this program (a freestanding program's calls may reach
    // another routine), and nothing is proved.
    if let Status::Mismatch(why) = &out.report.status
        && !ctx.unlinked_library.is_empty()
        && !env.unlinked_as_library
    {
        let mut as_library = env.clone();
        as_library.unlinked_as_library = true;
        as_library.hosted = true;
        let again = verify_function(prog, image, &as_library, fid, opts);
        let relied = again.report.assumes.iter().any(|a| a == HYPOTHETICAL);
        if let Status::Mismatch(_) = &again.report.status {
            out.report.status = again.report.status;
        } else if matches!(again.report.status, Status::Proved | Status::Bounded(_)) && !relied && env.hosted {
            // The source's calls read as the library's (what the standard says they mean),
            // and no binary call relied on code that is not here (the binary made none of
            // them: it did the work itself): a result like any other.
            out.report = again.report;
            out.cov = again.cov;
            out.bytes = again.bytes;
        } else {
            let names: Vec<&str> = ctx.unlinked_library.iter().map(|n| n.as_str()).collect();
            let whose = if env.hosted {
                "whose code is not in the input"
            } else {
                "which a freestanding program's call is not given"
            };
            out.report.status = Status::Inconclusive(format!(
                "{why}; the binary may rely on what the C library promises of {}, {whose}",
                names.join(", ")
            ));
        }
        why_mismatch = None;
    }
    if matches!(out.report.status, Status::Mismatch(_) | Status::Unsupported(_)) {
        // Nothing about this function counts as verified.
        out.cov.clear();
        out.bytes.clear();
    }
    let explanation = match &out.report.status {
        Status::Mismatch(_) => why_mismatch,
        Status::Inconclusive(_) => why_inconclusive,
        Status::Bounded(why) => {
            let limit = why.split(';').next().unwrap_or(why);
            let mut e = why_bounded.unwrap_or_else(|| crate::explain::report::limit_only(limit));
            e.reason = limit.to_string();
            e.induction = Some(tried_induction);
            if let Some((code, detail)) = &induction_note {
                e.induction_code = code.to_string();
                e.induction_detail = detail.clone();
            }
            Some(e)
        }
        _ => None,
    };
    let (paths, skipped_paths) = crate::explain::report::take_paths();
    if explanation.is_some() || !paths.is_empty() {
        out.report.detail = Some(Box::new(crate::explain::FuncDetail {
            explanation,
            paths,
            skipped_paths,
        }));
    }
    out.report.millis = start.elapsed().as_millis();
    let (_, sat_calls, conflicts, props) = ctx.prover.counters();
    out.report.sat_calls = sat_calls;
    out.report.conflicts = conflicts;
    out.report.work = props / 1000 + ctx.tm.len() as u64;
    LOG_SCANS.with(|c| c.set(c.get() + ctx.log_scans));
    if crate::workprof::enabled() {
        crate::workprof::dump(&sym.name, ctx.tm.len() as u64, props);
        let by = if by_induction { " by-induction" } else { "" };
        let marks: Vec<String> = marks.iter().map(|(k, w)| format!("{k}@{w}")).collect();
        let status = format!("{:?}", out.report.status);
        let status = status.split(['(', ' ']).next().unwrap_or("");
        let notes = crate::workprof::take_notes();
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!(" | {}", notes.join(" "))
        };
        eprintln!(
            "workphases {}: {status}{by} {} end@{}{notes}",
            sym.name,
            marks.join(" "),
            ctx.work()
        );
    }
    // A proof that needed the compilers' model: where every condition of it was assumed of
    // code GCC is known to have built with strict aliasing (or the ISO C rules are already
    // taken everywhere else, the second reading of `verify_following`), it rests on GCC's
    // rule, a fact of the build; otherwise it is verified again (`BUILD_GUESSES`).
    if ctx.model_used {
        out.report.assumes.push(
            if !ctx.model_unbacked || crate::c::exec::iso_rules_only() {
                GCC_ALIASING
            } else {
                "strict-aliasing"
            }
            .into(),
        );
    }
    // The program defines the function itself and its calls were compared as the library's:
    // an assumption unless the definition was proved to be the library function.
    if opts.defer_library {
        if !ctx.library_used.is_empty() {
            let used = ctx.library_used.iter().copied().collect();
            out.report.library_pending = Some((out.report.assumes.len(), used));
        }
    } else if let Some(what) = library_assumption(env, &ctx.library_used) {
        unsettled_library(&mut out.report, what);
    }
    if !ctx.abi_calls.is_empty() {
        let names: Vec<&str> = ctx.abi_calls.iter().map(|n| n.as_str()).collect();
        out.report.assumes.push(format!(
            "the calling convention's meaning for a call to {}, declared here with another type than it is defined with",
            names.join(", ")
        ));
    }
    // (What `ctx.library_values` records of the library's routines is no assumption: the
    // binary's call that relied on it reaches the routine's code, which the result rests on
    // (`modulo`), or the program's own definition, which `library_assumption` covers.)
    if ctx.narrow_bitfield && matches!(out.report.status, Status::Proved | Status::Bounded(_)) {
        out.report.assumes.push(NARROW_BITFIELD.into());
    }
    if ctx.exclusive_kept && matches!(out.report.status, Status::Proved | Status::Bounded(_)) {
        out.report
            .assumes
            .push("no exception between a load-exclusive and its store-exclusive".into());
    }
    for ty in &ctx.rust_layouts {
        let layout = &prog.rust_layouts[ty];
        if !out.report.assumes.contains(layout) {
            out.report.assumes.push(layout.clone());
        }
    }
    if ctx.rust.panic_abort {
        out.report.assumes.push(
            "Rust panic=abort, ignoring diagnostic arguments and assuming unresolved core panic imports terminate"
                .into(),
        );
    }
    if ctx.rust.unchecked {
        out.report.assumes.push("Rust -C overflow-checks=off".into());
    }
    if ctx.rust.str_boundary {
        out.report
            .assumes
            .push("Rust str values do not start with a UTF-8 continuation byte".into());
    }
    if ctx.rust.non_null_dangling {
        out.report
            .assumes
            .push("Rust NonNull::<T>::dangling() uses the address align_of::<T>()".into());
    }
    if ctx.rust.nonzero_values {
        out.report
            .assumes
            .push("Rust NonZero values use one nonzero integer of the underlying width".into());
    }
    if ctx.rust.nonzero_option {
        out.report
            .assumes
            .push("Rust variants with a NonZero payload and an empty alternative use the underlying integer with zero for None, Pending or the unit arm of Result".into());
    }
    if ctx.rust.char_values {
        out.report
            .assumes
            .push("Rust char values are Unicode scalar values".into());
    }
    if ctx.rust.enum_values {
        out.report
            .assumes
            .push("Rust enum values have valid discriminants".into());
    }
    if ctx.rust.atomic_access {
        out.report
            .assumes
            .push("Rust atomic operations use the single-threaded access and barrier model".into());
    }
    if ctx.rust.object_abi {
        out.report.assumes.push("Rust trait references use data and vtable words. After three header words the vtable uses rustc supertrait order, declaration order within each trait and upcast pointers for secondary nonempty traits".into());
    }
    if ctx.rust.transparent_abi {
        out.report
            .assumes
            .push("Rust repr(transparent) wrappers use the ABI of their scalar field".into());
    }
    if ctx.rust.integer_pair_abi {
        out.report
            .assumes
            .push("Rust native integer pairs pass separate scalar arguments in field order with doubleword alignment for 64-bit fields. Results use the low bits of r0 and r1 or an 8-byte aligned private buffer via r0 for pairs containing a 64-bit field".into());
    }
    if ctx.rust.bool_pair_abi {
        out.report.assumes.push("Rust native pairs with bool or a repr(u8) enum with exactly the tags 0 and 1 pass separate scalar arguments with that field zero-extended. The field in a result uses bit 0 of its register or a full byte in a private buffer via r0 for pairs containing a 64-bit field".into());
    }
    if ctx.rust.float_pair_abi {
        let registers = if hard {
            "separate core and VFP registers"
        } else {
            "r0 and r1"
        };
        out.report.assumes.push(format!("Rust native pairs with floats pass separate scalar arguments in field order. Results use {registers} or an 8-byte aligned private buffer via r0 when either field is 64 bits"));
    }
    if ctx.rust.narrow_abi {
        out.report
            .assumes
            .push("Rust native 8-bit and 16-bit integer arguments and results use only the low bits".into());
    }
    if ctx.rust.boolean_enum_abi {
        out.report
            .assumes
            .push("Standalone Rust repr(u8) enums with discriminants 0 and 1 use a full zero-extended word".into());
    }
    if ctx.rust.int128_abi {
        out.report.assumes.push("Rust native 128-bit integers pass as two aligned 64-bit halves, low half first, and return through an 8-byte aligned buffer in r0".into());
    }
    if ctx.rust.wide_abi {
        out.report
            .assumes
            .push("Rust 64-bit integers use AAPCS doubleword alignment and word order".into());
    }
    if ctx.rust.float_minmax {
        out.report
            .assumes
            .push("Rust floating-point min and max choose the second operand for tied zeros and for two NaNs".into());
    }
    if ctx.rust.float_signum {
        out.report
            .assumes
            .push("Rust floating-point signum returns the canonical positive quiet NaN for NaNs".into());
    }
    if ctx.rust.float_abi {
        let pcs = if image.hard_float { "AAPCS-VFP" } else { "base AAPCS" };
        out.report
            .assumes
            .push(format!("Rust native f32 and f64 arguments and results use {pcs}"));
    }
    if ctx.rust.bool_niche_abi {
        out.report.assumes.push("Rust variants with a bool and an empty arm use byte values 0 for false, 1 for true and 2 for the empty arm".into());
    }
    if ctx.rust.unit_tag_abi {
        out.report
            .assumes
            .push("Rust unit variants use a zero-extended boolean tag".into());
    }
    if ctx.rust.pair_abi {
        out.report
            .assumes
            .push("Rust variants use separate tag and payload words (u8: i1 tag, u16: i16 tag, u32: i32 tag)".into());
    }
    if ctx.rust.poll_abi {
        out.report
            .assumes
            .push("Rust Poll with an explicit tag uses tag 0 for Ready and 1 for Pending".into());
    }
    if ctx.rust.pin_poll {
        out.report
            .assumes
            .push("Rust Future::poll receives Pin<&mut Self> and &mut Context as pointer words".into());
    }
    if ctx.rust.pin_drop {
        out.report
            .assumes
            .push("Rust core matches the supplied rust-src and Pin<&mut Self> uses one pointer word".into());
    }
    if ctx.rust.core_paths {
        out.report.assumes.push(RUST_CORE_PATHS.into());
    }
    if ctx.rust.native_tagged_abi {
        out.report.assumes.push(
            "For native Rust Option, Result and Poll with an explicit tag, the leading unsigned tag is as wide as the smallest non-unit payload. Each payload follows at its own natural alignment".into(),
        );
    }
    if ctx.rust.native_enum_abi {
        out.report.assumes.push(
            "Rust native data enums with a common scalar payload pass separate tag and payload scalars. \
             A u8 tag with values 0 and 1 is zero-extended on entry and returns in bit 0. \
             Pairs containing a 64-bit field return through an aligned buffer in r0. \
             Other enum layouts use one core word up to four bytes and private aligned buffers above four bytes"
                .into(),
        );
    }
    if ctx.rust.c_enum_abi {
        out.report.assumes.push("Rust data enums under the C ABI use AAPCS aggregates and return through an aligned buffer in r0 above four bytes".into());
    }
    if ctx.rust.native_enum_abi || ctx.rust.c_enum_abi {
        out.report.assumes.push(
            "Rust data enum inputs have valid active fields. Only the tag and active fields are observable in results"
                .into(),
        );
    }
    if ctx.rust.native_record_abi {
        out.report.assumes.push(
            "Rust native numeric aggregates with one or at least three fields, including fieldless enums with integer representations, use declaration order, one core word up to four bytes \
             and distinct private aligned buffers above four bytes (argument copies by pointer, result space in r0)"
                .into(),
        );
    }
    if ctx.rust.native_array_abi {
        out.report.assumes.push(
            "Rust native array aggregate layout uses one core word up to four bytes and distinct private \
             element-aligned buffers above four bytes (argument copies by pointer, result space in r0)"
                .into(),
        );
    }
    if ctx.rust.array_abi {
        out.report
            .assumes
            .push("Rust arrays passed by value use AAPCS aggregate layout".into());
    }
    if ctx.rust.slice_abi {
        out.report.assumes.push(
            "Present Rust slice arguments use a non-null data pointer followed by a 32-bit length, span at most isize::MAX bytes and have a non-wrapping one-past address, including with the C ABI"
                .into(),
        );
    }
    if ctx.rust.slice_disjoint {
        out.report.assumes.push("External Rust primitive slice and str arguments have disjoint byte ranges when either is a mutable slice. Empty slices may share addresses".into());
    }
    if ctx.rust.record_disjoint {
        out.report.assumes.push("Explicit Rust references to the same nonempty aggregate or 128-bit integer type have disjoint byte ranges on entry when either is mutable".into());
    }
    if ctx.rust.fixed_borrow_extent {
        out.report
            .assumes
            .push("Rust fixed array references are non-null and their one-past addresses do not wrap".into());
    }
    if ctx.rust.thin_variant_abi {
        out.report.assumes.push("Rust borrowed variants with a sized pointee use one pointer word. Null denotes the empty arm. Present references are non-null and their one-past addresses do not wrap".into());
    }
    if ctx.rust.slice_variant_abi {
        out.report.assumes.push("Rust native Option, Poll and unit Result slice or str variants use a null pointer for the absent view, with an unspecified length".into());
    }
    if ctx.rust.slice_return_abi {
        out.report.assumes.push(
            "Rust native slice and str results use r0 for the data pointer and r1 for the element count or byte length"
                .into(),
        );
    }
    if ctx.rust.track_caller {
        out.report
            .assumes
            .push("Rust #[track_caller] passes the caller location as a final native argument word".into());
    }
    if ctx.rust.native_abi {
        out.report
            .assumes
            .push("Rust word arguments and results use AAPCS".into());
    }
    if ctx.overflow_guessed && matches!(out.report.status, Status::Proved | Status::Bounded(_)) {
        out.report.assumes.push(OVERFLOW_ASSUMPTION.into());
    }
    if ctx.hang_dropped {
        out.report
            .assumes
            .push("nothing reads what the source stores before a loop that never ends".into());
    }
    out.report.hazards = ctx.hazards.iter().copied().collect();
    let joinable = ctx.fork_whys.get(crate::c::exec::MERGEABLE).copied().unwrap_or(0);
    MERGED.with(|m| m.set((m.get().0 + joinable, m.get().1 + ctx.forks.iter().sum::<u32>())));
    ORDER_SEEN.with(|m| m.set(m.get() | ctx.order_seen));
    CONTRACT_SEEN.with(|m| m.set(m.get() | ctx.contract_seen));
    if ctx.contract_guessed && matches!(out.report.status, Status::Proved | Status::Bounded(_)) {
        out.report.assumes.push(CONTRACTION_GUESS.into());
    }
    if ctx.aliasing_guessed && matches!(out.report.status, Status::Proved | Status::Bounded(_)) {
        out.report.assumes.push(ALIASING_GUESS.into());
    }
    // (A difference found under the assumption rests on it as a proof does: a unit another
    // compiler built may have been read otherwise.)
    if let Some(c) = ctx.compiler_assumed
        && matches!(
            out.report.status,
            Status::Proved | Status::Bounded(_) | Status::Mismatch(_)
        )
    {
        out.report.assumes.push(assumed_compiler(c));
    }
    if ctx.ram_code && matches!(out.report.status, Status::Proved | Status::Bounded(_)) {
        out.report.assumes.push(RAM_CODE.into());
    }
    if ctx.output_rewritten && matches!(out.report.status, Status::Proved | Status::Bounded(_)) {
        out.report.assumes.push(OUTPUT_AS_LIBRARY.into());
        if ctx.output_guessed {
            out.report.assumes.push(OUTPUT_GUESS.into());
        }
    }
    if std::env::var_os("CVERIF_DEBUG").is_some() {
        eprintln!(
            "attempt: {:?} after {} ms: {} terms, {} thousand propagations, {} solver calls, {} paths explored, retry {:?}",
            out.report.status,
            out.report.millis,
            ctx.tm.len(),
            props / 1000,
            sat_calls,
            explored,
            retry.map(|f| &*prog.funcs[f as usize].name)
        );
        let forks: Vec<String> = (crate::sym::FORK_KINDS.iter().zip(&ctx.forks))
            .filter(|f| *f.1 > 0)
            .map(|(k, n)| format!("{k} {n}"))
            .collect();
        eprintln!(
            "forks: {}; merged {} regions, gave up on {}; unmerged {:?}",
            forks.join(", "),
            ctx.merges.0,
            ctx.merges.1,
            ctx.fork_whys
        );
    }
    out.report.modulo = (job.used.borrow().iter())
        .map(|&f| (prog.funcs[f as usize].name.to_string(), String::new()))
        .collect();
    out.report.no_snan = ctx.snan_assumed;
    for &a in job.used_at.borrow().iter() {
        let name = copy_name(&prog.funcs[env.copies[&a] as usize].name, a);
        out.report.modulo.push((name, String::new()));
    }
    if job.hypothetical.get() {
        out.report.assumes.push(HYPOTHETICAL.into());
    }
    if job.caller_frame > 0 {
        out.report.assumes.push(caller_frame_assumption(
            &prog.funcs[fid as usize].name,
            job.caller_frame,
        ));
    }
    for name in job.lib_used.borrow().iter() {
        if !out.report.modulo.iter().any(|m| m.0 == *name) && *name != *prog.funcs[fid as usize].name {
            out.report.modulo.push((name.clone(), String::new()));
        }
    }
    out.report.call_align = (job.lib_align.borrow().iter()).map(|(n, &a)| (n.clone(), a)).collect();
    out.report.widen_non_snan = job.widen_non_snan.get() == Some(true);
    for name in job.one_name_used.borrow().iter() {
        out.report.assumes.push(format!(
            "the {} addresses named {name} are one function",
            env.one_name[name]
        ));
    }
    (out, retry)
}

/// The other readings of the program (`Program::readings`): what only the compiler knows
/// (a feature query, `defined(__has_builtin)`, a predefined macro of its own tables) is
/// not_sure, and the units whose source depends on it were read under each answer (see
/// `c::readings`).  The compiler read the source under one of them, which cverif does not
/// know, so a result holds of the source only if it holds under every reading: each
/// function a reading changes (its own source, or what its verification reads of its unit)
/// is verified again under it, and its result is the weaker of the two.  Proved only if
/// proved under both (the branches mean the same: the binary is the source's whichever the
/// compiler took); a difference only if a difference under both; otherwise INCONCLUSIVE (or
/// UNSUPPORTED where cverif cannot verify the other reading), naming the readings, and
/// nothing of it counts as proved.  The objects' initial values are compared under each
/// reading too. Only an object that differs under every reading is a
/// definite difference, even if the differing offsets vary (#212).
///
/// Then the callers.  A function that calls a changed one (directly or not, in any unit)
/// may have been proved following that callee's code, or what its source says (the range of
/// its result...).  The caller is verified again under the readings that change the callee,
/// with the same weakest result, also where the callee is proved under every reading: its
/// binary is then each reading's on the inputs that reading defines, but an input that only
/// the other reading defines (the first divides by zero there) was no path of the caller's
/// proof, and the caller's binary may do anything there.  (A caller whose own source differs too is not verified
/// under the combinations: UNSUPPORTED.)
///
/// A function whose source depends on more not_sure answers than cverif reads it under
/// (`Program::not_sure`) is UNSUPPORTED.
#[allow(clippy::too_many_arguments)]
fn readings(
    env: &CEnv,
    image: &Image,
    opts: &Options,
    preset: &Preset,
    known: &HashMap<(String, u16), (bool, Vec<String>)>,
    outs: &mut [FuncOutcome],
    fids: &[u32],
    report: &mut Report,
) -> HashSet<usize> {
    let prog = env.prog;
    if prog.readings.is_empty() && prog.not_sure.is_empty() && prog.not_sure_data.is_empty() {
        return HashSet::new();
    }
    // A global's index may change between readings. Use the unit and
    // name to compare verdicts, independent of the bytes or offsets.
    let key_of = |p: &Program, i: usize| (p.global_unit.get(i).copied().unwrap_or(0), p.globals[i].name.clone());
    let differences = |p: &Program, r: &Report| {
        r.data_issue_objects
            .iter()
            .map(|&i| key_of(p, i))
            .collect::<BTreeSet<_>>()
    };
    let first_data = differences(prog, report);
    let mut unsettled = BTreeMap::new();
    let mut unread = prog.not_sure_data.clone();
    let unit_of = |f: u32| prog.func_def_unit.get(f as usize).copied().flatten();
    let ok = |s: &Status| matches!(s, Status::Proved | Status::Bounded(_));
    // Verify `names` under the program `other` (a reading) and keep for each of `outs`
    // listed in `which` (name, unit, the reading's answers, the first's) the weaker result.
    let mut merge = |other_prog: &Program,
                     changed: &[(std::sync::Arc<str>, u16)],
                     which: &[(&str, u16, &str, &str)],
                     data: Option<&str>,
                     outs: &mut [FuncOutcome]| {
        let names: BTreeSet<String> = which.iter().map(|w| w.0.to_string()).collect();
        // (Discovery's placements, by name and unit in the other program.)
        let place = |fid: u32| {
            let f = &prog.funcs[fid as usize];
            let unit = prog.func_unit.get(fid as usize);
            (other_prog.funcs.iter().enumerate())
                .position(|(i, g)| g.name == f.name && other_prog.func_unit.get(i) == unit)
                .map(|i| i as u32)
        };
        let other_preset = Preset {
            funcs: (preset.funcs.iter())
                .filter_map(|&(f, a)| Some((place(f)?, a)))
                .collect(),
            globals: Vec::new(),
        };
        let other_opts = Options {
            only: if names.is_empty() {
                // (Only the objects are compared again: a name no function has.)
                vec![String::from("\u{0}")]
            } else {
                names.into_iter().collect()
            },
            known_library: Some(std::sync::Arc::new(KnownLibrary {
                outcomes: known.clone(),
                changed: changed.iter().map(|(n, u)| (n.to_string(), *u)).collect(),
            })),
            // (The log has each function's result once, from the first reading.)
            progress: None,
            ..opts.clone()
        };
        let other = verify_with(other_prog, image, &other_opts, &other_preset);
        if let Some(what) = data {
            let other_data = differences(other_prog, &other);
            for key in first_data.symmetric_difference(&other_data) {
                unsettled.entry(key.clone()).or_insert_with(|| {
                    let result = if first_data.contains(key) {
                        "no difference established"
                    } else {
                        "initial value differs"
                    };
                    format!(
                        "{}: not_sure: readings disagree on initial data ({result} where {what})",
                        key.1
                    )
                });
            }
            for d in &other.data_unverified {
                if !report.data_unverified.contains(d) {
                    report.data_unverified.push(d.clone());
                }
            }
        }
        for (o, fid) in outs.iter_mut().zip(fids) {
            let Some(unit) = unit_of(*fid) else { continue };
            let Some(&(_, _, what, first)) = which.iter().find(|w| w.1 == unit && w.0 == &*o.report.name) else {
                continue;
            };
            let alt = (other.funcs.iter()).find(|f| f.name == o.report.name && f.addr == o.report.addr);
            if std::env::var_os("CVERIF_DEBUG_READINGS").is_some() {
                eprintln!(
                    "readings: merge {}: {:?} with {:?}",
                    o.report.name,
                    o.report.status,
                    alt.map(|a| &a.status)
                );
            }
            let labelled = format!("{first} ({})", o.report.status.label());
            let status = match alt {
                None if ok(&o.report.status) => Some(Status::Inconclusive(format!(
                    "not_sure: proved where {labelled}, but where {what} the source does not define it"
                ))),
                None => None,
                Some(a) => match (&o.report.status, &a.status) {
                    (Status::Proved, Status::Proved) => None,
                    // (Bounded under the other reading only: not proved, and the result says
                    // why, naming both, as `both_ways` does.)
                    (Status::Proved, Status::Bounded(_)) => Some(Status::Inconclusive(format!(
                        "not_sure: proved where {first}, but where {what}: {}: {}",
                        a.status.label(),
                        a.status.detail()
                    ))),
                    (s, Status::Unsupported(why)) if ok(s) => Some(Status::Unsupported(format!(
                        "not_sure: where {what}: {why} (proved where {first})"
                    ))),
                    (s, t) if ok(s) && !ok(t) => Some(Status::Inconclusive(format!(
                        "not_sure: proved where {first}, but where {what}: {}: {}",
                        t.label(),
                        t.detail()
                    ))),
                    (Status::Mismatch(why), t) if ok(t) => Some(Status::Inconclusive(format!(
                        "not_sure: where {first}: MISMATCH: {why}; but proved where {what}"
                    ))),
                    // A difference under one reading only, the other undecided: the compiler
                    // may have read the source the other way, so neither a difference nor a
                    // proof.
                    (Status::Mismatch(why), t) if !matches!(t, Status::Mismatch(_)) => {
                        Some(Status::Inconclusive(format!(
                            "not_sure: where {first}: MISMATCH: {why}; but where {what}: {}: {}",
                            t.label(),
                            t.detail()
                        )))
                    }
                    // (Undecided where the other reading proves it: the result names both.)
                    (Status::Inconclusive(why), t) if ok(t) => Some(Status::Inconclusive(format!(
                        "not_sure: where {first}: INCONCLUSIVE: {why}; but where {what}: {}",
                        t.label()
                    ))),
                    (s, Status::Mismatch(why)) if !ok(s) && !matches!(s, Status::Mismatch(_)) => {
                        Some(Status::Inconclusive(format!(
                            "not_sure: where {what}: MISMATCH: {why}; but where {first}: {}: {}",
                            s.label(),
                            s.detail()
                        )))
                    }
                    _ => None,
                },
            };
            if let Some(a) = alt {
                o.report.widen_non_snan = safe_widening_calls(&o.report) && safe_widening_calls(a);
                for m in &a.modulo {
                    if !o.report.modulo.iter().any(|x| x.0 == m.0) {
                        o.report.modulo.push(m.clone());
                    }
                }
                merge_call_align(&mut o.report.call_align, &a.call_align);
                for x in &a.assumes {
                    if !o.report.assumes.contains(x) {
                        o.report.assumes.push(x.clone());
                    }
                }
            }
            // Constant time: what the first reading's check found must hold under this one.
            // That check took the paths its source leaves undefined (a division by zero, an
            // overflow) for paths no run takes; this reading may define them, and the binary's
            // code there may branch on a secret or give it to a callee.  The other reading's
            // result counts only if its check is the same check (not one made for callers,
            // which the run of the other reading does not make: `checked_for`), and found the
            // same of everything callers read of it.  Otherwise the claim is not established.
            let ct_kept = match (&o.report.constant_time, alt) {
                (Some(c), _) if !matches!(c.claim, "proved" | "bounded") => true,
                (None, _) => true,
                (Some(c), Some(a)) => {
                    c.checked_for.is_empty() && a.constant_time.as_ref().is_some_and(|x| ct_same_summary(c, x))
                }
                (Some(_), None) => false,
            };
            let status = match status {
                None if !ct_kept && ok(&o.report.status) => Some(Status::Inconclusive(format!(
                    "not_sure: proved where {labelled}, but constant time is not established where {what}"
                ))),
                s => s,
            };
            if !ct_kept && let Some(c) = &mut o.report.constant_time {
                c.claim = "inconclusive";
                c.note = "constant time not established under every reading of the build or source".into();
            }
            if let Some(s) = status {
                if !ok(&s) {
                    // (Nothing of it is proved.)
                    o.cov.clear();
                    o.bytes.clear();
                }
                o.report.status = s;
                ct_hooks::ct_unsettled(&mut o.report);
            }
        }
    };
    let unsupported = |o: &mut FuncOutcome, why: String| {
        o.cov.clear();
        o.bytes.clear();
        o.report.status = Status::Unsupported(why);
    };
    // What the binary has code of (a function it inlined everywhere it has none: what
    // follows it is its callers' code), and what is proved.
    let in_binary: HashSet<(String, u16)> = (outs.iter().zip(fids))
        .filter_map(|(o, f)| Some((o.report.name.clone(), unit_of(*f)?)))
        .collect();
    let proved = |outs: &[FuncOutcome]| -> HashSet<(String, u16)> {
        (outs.iter().zip(fids))
            .filter(|(o, _)| o.report.status == Status::Proved)
            .filter_map(|(o, f)| Some((o.report.name.clone(), unit_of(*f)?)))
            .collect()
    };
    let key = |n: &str, u: u16| (n.to_string(), u);
    // Per reading: the functions it changes, or whose callers it may change, that are not
    // known to mean the same under it (not proved under every reading, or without code of
    // their own), and the callers verified under it so far.
    // (Every function a reading changes, also one proved under every reading: the caller's
    // proof read the first reading's source of it, and a path on which that source is
    // undefined (a division by zero) was no path of the caller's, while the other reading
    // may define it.  Proved under both, the callee's binary is each reading's on the inputs
    // that reading defines, not the first's where only the other defines them, and the
    // caller's binary was checked on none of those inputs.  Taken as meaning the same, a
    // caller that returns something else at such an input was PROVED.)
    let mut differ: Vec<HashSet<(String, u16)>> = (prog.readings.iter())
        .map(|r| (r.funcs.iter()).map(|(n, u, ..)| key(n, *u)).collect())
        .collect();
    let mut done: Vec<HashSet<(String, u16)>> = vec![HashSet::new(); prog.readings.len()];
    let mut first_round = true;
    loop {
        let good = proved(outs);
        if !first_round {
            // (What the last round verified and did not prove, and the changed functions
            // not proved, may differ.)
            for ((r, differ), done) in prog.readings.iter().zip(&mut differ).zip(&done) {
                for (n, u, ..) in &r.funcs {
                    if !good.contains(&key(n, *u)) {
                        differ.insert(key(n, *u));
                    }
                }
                for k in done {
                    if !good.contains(k) {
                        differ.insert(k.clone());
                    }
                }
            }
        }
        let mut any = false;
        for (i, r) in prog.readings.iter().enumerate() {
            // The callers due: one that calls what may differ.  One without code of its
            // own may differ in turn, at once (its callers follow its code).
            let mut due: Vec<&crate::c::ast::ReadingCaller> = Vec::new();
            loop {
                let more: Vec<&crate::c::ast::ReadingCaller> = (r.callers.iter())
                    .filter(|c| !done[i].contains(&key(&c.name, c.unit)))
                    .filter(|c| c.direct.iter().any(|g| differ[i].contains(&key(&g.0, g.1))))
                    .collect();
                if more.is_empty() {
                    break;
                }
                for c in more {
                    done[i].insert(key(&c.name, c.unit));
                    if in_binary.contains(&key(&c.name, c.unit)) {
                        due.push(c);
                    } else {
                        differ[i].insert(key(&c.name, c.unit));
                    }
                }
            }
            // (One whose own source differs too, under its own unit's readings, is not
            // verified under the combinations.)
            let (own, due): (Vec<_>, Vec<_>) = due.into_iter().partition(|c| c.combined);
            for c in own {
                for (o, fid) in outs.iter_mut().zip(fids) {
                    if unit_of(*fid) == Some(c.unit) && *o.report.name == *c.name && ok(&o.report.status) {
                        unsupported(
                            o,
                            format!(
                                "not_sure: its source differs between readings, and so does that of a function it calls that is not proved under every reading ({}): not verified under their combinations",
                                c.what
                            ),
                        );
                    }
                }
            }
            let mut which: Vec<(&str, u16, &str, &str)> = (due.iter())
                .map(|c| (&*c.name, c.unit, c.what.as_str(), c.first.as_str()))
                .collect();
            let data = first_round && !r.data.is_empty();
            if first_round {
                which.extend(
                    (r.funcs.iter())
                        .filter(|(n, u, ..)| in_binary.contains(&key(n, *u)))
                        .map(|(n, u, w, f)| (&**n, *u, w.as_str(), f.as_str())),
                );
            }
            if which.is_empty() && !data {
                continue;
            }
            if std::env::var_os("CVERIF_DEBUG_READINGS").is_some() {
                let names: Vec<&str> = which.iter().map(|w| w.0).collect();
                eprintln!(
                    "readings: verifying under reading {i} ({}){}: {}",
                    r.what.chars().take(120).collect::<String>(),
                    if first_round { "" } else { ", callers" },
                    names.join(" ")
                );
            }
            any = true;
            match (r.prog)() {
                Ok(other) => merge(&other, &r.changed, &which, data.then_some(r.what.as_str()), outs),
                Err(e) => {
                    if data {
                        let why = format!("not_sure: where {}, cverif cannot read the program: {e}", r.what);
                        unread.extend(r.data.iter().map(|&i| (i, why.clone())));
                    }
                    for (o, fid) in outs.iter_mut().zip(fids) {
                        let unit = unit_of(*fid);
                        if let Some(w) = which.iter().find(|w| Some(w.1) == unit && w.0 == &*o.report.name) {
                            unsupported(
                                o,
                                format!("not_sure: where {}, cverif cannot read the program: {e}", w.2),
                            );
                        }
                    }
                }
            }
        }
        if !any && !first_round {
            break;
        }
        first_round = false;
    }
    for (o, fid) in outs.iter_mut().zip(fids) {
        if let Some((_, why)) = prog.not_sure.iter().find(|(f, _)| f == fid) {
            unsupported(o, why.clone());
        }
    }
    for (i, why) in unread {
        if env.global_addr[i].is_some_and(|a| !env.is_synthetic(a)) {
            let key = key_of(prog, i);
            let message = format!("{}: {why}", key.1);
            unsettled.entry(key).or_insert(message);
        }
    }
    if unsettled.is_empty() {
        return HashSet::new();
    }
    let uncertain: HashSet<_> = (0..prog.globals.len())
        .filter(|&i| unsettled.contains_key(&key_of(prog, i)))
        .collect();
    let owners = std::mem::take(&mut report.data_issue_objects);
    for (i, d) in owners.into_iter().zip(std::mem::take(&mut report.data_issues)) {
        if !uncertain.contains(&i) {
            report.data_issue_objects.push(i);
            report.data_issues.push(d);
        }
    }
    report.data_unverified.extend(unsettled.into_values());
    uncertain
}

/// Where the code reads the stack protector's guard, in an image built with one (that calls
/// `__stack_chk_fail`): the address of the object `__stack_chk_guard`, or in a relocatable
/// object where it is undefined, the address the loader gave its symbol (with bit 0 set, as
/// for any undefined symbol of no type).
fn stack_guard(image: &Image) -> Option<u32> {
    let protected =
        image.func("__stack_chk_fail").is_some() || image.externals.values().any(|n| n == "__stack_chk_fail");
    if !protected {
        return None;
    }
    (image.object("__stack_chk_guard").map(|s| s.addr)).or_else(|| {
        // (The lowest address of the name, if it has several: not the first in a hashed
        // map's order.)
        (image.externals.iter())
            .filter(|(_, n)| *n == "__stack_chk_guard")
            .map(|(&a, _)| a | 1)
            .min()
    })
}

/// What the build asks of the stack protector in the function verified.
///
/// A unit built with `-fstack-protector` (`-strong`, `-explicit`, `-all`) means more than its
/// C text: the option asks the compiler to add a check to the functions it protects, which
/// calls `__stack_chk_fail` instead of returning where the canary the function copied from
/// the guard (`__stack_chk_guard`, the global the option's ABI names) no longer matches
/// ("if a guard check fails, an error message is printed and the program exits").  On a run
/// the source defines, the canary in the frame is overwritten by nothing; the check can only
/// fail where the guard itself changed while the function ran, and whether it does then is
/// the compiler's choice (which functions it protects, whether it reads the guard again at
/// the check: GCC does, clang may compare with the value it read on entry).  So the build's
/// meaning of a protected function is its C text, except that where the guard's contents
/// did not stay the same while it ran, it may call `__stack_chk_fail` instead of returning.
/// The option is recorded in the image (`DW_AT_producer`, with `-g`; clang with
/// `-grecord-command-line`), or given to cverif: its meaning is then part of what the source
/// means, as `-fwrapv` is.  Nothing is assumed of the guard: its bytes are memory like any
/// other, on both sides, and every store and fill of either side reaches them where its
/// address allows.
///
/// - `Off`: no protector is asked for (`-fno-stack-protector`, none given, the function is
///   declared `no_stack_protector`, or it is a library routine checked against its reference
///   text), or the image has no guard: the function means its C text alone, and a call of
///   `__stack_chk_fail` the source does not make is a difference.
/// - `May`: a protector is asked for: the binary's call is accepted where the guard changed
///   (see `protector_abort`).  A binary that skips the check returns as the C text does,
///   which is the build's meaning too (the check does not fire on any run the source
///   defines unless the guard changes, and where it does, firing is the compiler's choice).
/// - `Unknown`: the image has a guard but the unit's options are not recorded: whether a
///   protector was asked for is not known.  Every reading must agree, so a call of
///   `__stack_chk_fail` where the guard may have changed is not proved (the reading without
///   a protector returns there); such a path is inconclusive, not a difference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protector {
    Off,
    May,
    Unknown,
}

/// The `Protector` of function `fid` (the options of the unit that defines it).
fn protector(prog: &Program, image: &Image, fid: u32) -> Protector {
    if stack_guard(image).is_none() {
        return Protector::Off;
    }
    let f = &prog.funcs[fid as usize];
    let unit = prog.func_def_unit.get(fid as usize).copied().flatten();
    let by_options = if prog.no_stack_protector.contains(&f.name) {
        Protector::Off
    } else {
        match unit.and_then(|u| prog.unit_ssp.get(u as usize).copied()) {
            Some(Some(0)) => Protector::Off,
            Some(Some(_)) => Protector::May,
            _ => Protector::Unknown,
        }
    };
    // An `optimize` attribute that names the stack protector, or a `#pragma GCC optimize`
    // that does and is in force where the function is declared: GCC builds the function
    // with what it names, whatever the unit's options, and clang ignores both and goes by
    // the unit's options.  (Measured with GCC 13, 14, 15 and 16.2.1 and clang 22:
    // `"no-stack-protector"` in a unit built with `-fstack-protector-all` leaves no check,
    // `"stack-protector-all"` in a unit built without adds one; the pragma reaches a
    // function one of whose declarations in the unit, at file scope or in a block, lies
    // after it and before the `pop_options` or `reset_options` that ends it, wherever the
    // function is defined; `no_stack_protector` on a function still leaves no check.)
    let Some(asks) = prog.optimize_ssp.get(&f.name) else {
        return by_options;
    };
    let asked = |a: &Option<bool>| match a {
        Some(false) => Protector::Off,
        Some(true) => Protector::May,
        None => Protector::Unknown,
    };
    // Where GCC is known to have built the unit that defines the function (its own
    // records, or `--compiler`; a version measured), GCC's rule is the function's: what
    // that unit's declarations ask.
    let gcc = (unit.and_then(|u| prog.unit_gcc_facts.get(u as usize)))
        .and_then(|facts| facts.gcc)
        .is_some_and(|(major, _)| (13..=16).contains(&major));
    if gcc {
        return match asks.iter().find(|a| Some(a.0) == unit).map(|a| asked(&a.1)) {
            None => by_options,
            Some(Protector::Off) => Protector::Off,
            // (With `no_stack_protector` beside an option that asks for one: not measured
            // in every form.)
            Some(_) if prog.no_stack_protector.contains(&f.name) => Protector::Unknown,
            Some(p) => p,
        };
    }
    // Otherwise which compiler built the function is not known: where the two readings
    // differ, whether a protector was asked for is not known either.
    if asks.iter().all(|a| asked(&a.1) == by_options) {
        by_options
    } else {
        Protector::Unknown
    }
}

/// The binary calls the stack protector's failure handler `name` at event `k` of the source
/// (`cut`: the source's path stops at a loop head; `halted`: it ends in a call that does not
/// return, or otherwise stops for good; neither: it returned).  Where the build's meaning
/// (`Protector`) has the source call it there, the path ends in that call: the number of the
/// source's events it stands for.  None where it does not (the caller reports the
/// difference).
///
/// Soundness.  The call is the protector's (`May`) only
/// - at the end of the source's path: every call of the source made, or every one but the
///   last with nothing written after it, a call given no object of the frame (the check is
///   made where the function's frame is released, which comes before a call made as a tail
///   call, and only such a call can be made after the frame is gone), with the volatile accesses and
///   the memory the handler sees (every byte either side wrote) the same on both sides;
/// - where the path condition implies that the guard's bytes did not stay the same while the
///   function ran: in the source's memory as one of its earlier calls saw them, or as they
///   are now (the binary's memory, proved the same as the source's just before), they
///   differ from those at entry.  (Not the binary's memory between those points, where it
///   may differ from the source's: a binary that changes the guard and puts it back has the
///   source do nothing of the kind.)  A call where the guard may be intact is a difference;
/// - where `__stack_chk_fail` does not come back: its code in the image never returns (see
///   `never_returns`), or the image has no code of it (a relocatable object), where the result
///   rests on it as on any callee whose code is elsewhere (`modulo`).  Code of it that may
///   return leaves the path inconclusive: the build's meaning is that the program exits there.
///
/// Elsewhere, the call may be that of a function the source follows (see `returned_abort`),
/// or the check made before the source's last call, a sibling call (see `tail_abort`).
///
/// Where the source has not returned (`no_return`: after the point of the binary's call
/// it goes on into `__fatal_error`, a loop cut or a loop that never ends), only the check that ends a
/// function the source follows can be the build's meaning there (`returned_abort`, issue
/// #140: Trezor's `set_wipe_code`, followed inside `storage_wipe`, whose `ensure` calls
/// `__fatal_error` where it fails): that reading asks nothing of what the source does after
/// the followed function returned, which neither side then does (the program ends in the
/// handler).  The end of the source's path and the check before its last call, a sibling
/// call, are the function verified releasing its frame, which a path that does not return
/// never reaches.  (A difference `returned_abort` finds there is left to the caller, which
/// reports the binary's call where the source does something else, as before.)
#[allow(clippy::too_many_arguments)]
fn protector_abort(
    ctx: &mut Ctx,
    job: &Job,
    cx: &CExec,
    m: &Machine,
    k: usize,
    no_return: bool,
    name: &str,
) -> R<Option<usize>> {
    if name != crate::ct::STACK_CHK_FAIL {
        return Ok(None);
    }
    let Some(g) = ctx.stack_guard else {
        return Ok(None);
    };
    let env = job.env;
    let ga = ctx.tm.konst(32, g as u64);
    // (Each difference both as `(entry ^ v) != 0`, the form of GCC's `eors` test, and as
    // `entry != v`, that of a `cmp`: the path's condition then shows it without the solver
    // relating two forms of a large value.)
    let zero = ctx.tm.konst(32, 0);
    let differs = |ctx: &mut Ctx, entry: T, v: T| {
        let x = ctx.tm.xor(entry, v);
        let same = ctx.tm.eq(x, zero);
        let by_xor = ctx.tm.not(same);
        let by_cmp = ctx.tm.ne(entry, v);
        ctx.tm.or(by_xor, by_cmp)
    };
    // The guard's bytes in world memory `writes` of snapshot `epoch`.
    let guard_in = |ctx: &mut Ctx, writes: &[crate::sym::Write], epoch: u32| {
        ctx.read_world(writes, ga, 4, &mut |ctx: &mut Ctx, a: T, s: u8| {
            env.initial(ctx, a, s, epoch)
        })
    };
    let retry = |r: &R<Option<usize>>| matches!(r, Ok(None) | Err(Stop::Mismatch(..)));
    if no_return {
        // A segment ending at a loop head can still have a completed
        // call before it (#138). As on a non-returning path, only the
        // returns of followed functions can account for the handler.
        // (The check before the last call of a function the source follows, a sibling call,
        // ends that function too: see `followed_tail_abort`.)
        let r = returned_abort(ctx, job, cx, m, k, name, &guard_in, &differs);
        if !retry(&r) {
            return r;
        }
        return match followed_tail_abort(ctx, job, cx, m, k, name, &guard_in, &differs) {
            Err(Stop::Mismatch(..)) => Ok(None),
            r => r,
        };
    }
    let last = if job.protector == Protector::Off {
        None
    } else if k == cx.events.len() {
        Some(None)
    } else if k + 1 == cx.events.len()
        && cx.mem.world.is_empty()
        && cx.events[k].asm.is_none()
        && !cx.events[k].noreturn
        && !cx.events[k].returns_twice
        // (A callee that may reach an object of the frame cannot be called after the frame
        // is released: the check made before it is not at the function's exit point.)
        && cx.events[k].escaped.is_empty()
    {
        Some(Some(&cx.events[k]))
    } else {
        None
    };
    // Each reading under which the build may call the handler here is tried in turn, until
    // one accepts the binary's call: the end of the source's path, the end of a function
    // the source follows (see `returned_abort`: also where every call was made, a followed
    // function then having returned last), and the check before the source's last call
    // (see `tail_abort`).  Each is sound on its own; a difference under one of them, or a
    // point that is none of them, leaves the others to try.  (Where none accepts it, the
    // first one's answer is given.)
    let first = match last {
        None => returned_abort(ctx, job, cx, m, k, name, &guard_in, &differs),
        Some(last) => end_abort(ctx, job, cx, m, k, last, name, &guard_in, &differs),
    };
    if !retry(&first) {
        return first;
    }
    if last.is_some() {
        let r = returned_abort(ctx, job, cx, m, k, name, &guard_in, &differs);
        if !retry(&r) {
            return r;
        }
    }
    let r = tail_abort(ctx, job, cx, m, k, name, &guard_in, &differs);
    if !retry(&r) {
        return r;
    }
    let r = followed_tail_abort(ctx, job, cx, m, k, name, &guard_in, &differs);
    if !retry(&r) {
        return r;
    }
    first
}

/// The binary calls the stack protector's handler `name` at the end of the source's path
/// (`last`: None where every call of the source was made, the last call where every one but
/// it was, with nothing written after it).  See `protector_abort`.
#[allow(clippy::too_many_arguments)]
fn end_abort(
    ctx: &mut Ctx,
    job: &Job,
    cx: &CExec,
    m: &Machine,
    k: usize,
    last: Option<&Event>,
    name: &str,
    guard_in: &dyn Fn(&mut Ctx, &[crate::sym::Write], u32) -> T,
    differs: &dyn Fn(&mut Ctx, T, T) -> T,
) -> R<Option<usize>> {
    // The memory the handler sees, the same on both sides.
    match last {
        None => {
            check_volatile(ctx, cx, m, usize::MAX)?;
            compare_world(
                ctx,
                job,
                &cx.mem.world,
                cx.mem.epoch,
                &cx.mem.exposed,
                m,
                "memory at the call of __stack_chk_fail",
                &mut |ctx, c, b, what| prove_eq(ctx, c, b, what),
            )?;
        }
        Some(ev) => {
            check_volatile(ctx, cx, m, k)?;
            compare_world(
                ctx,
                job,
                &ev.writes,
                ev.epoch,
                &ev.exposed,
                m,
                "memory at the call of __stack_chk_fail",
                &mut |ctx, c, b, what| prove_eq(ctx, c, b, what),
            )?;
        }
    }
    // The guard's bytes at entry, in the source's memory as each of its earlier calls saw
    // them, and now (the binary's memory, which is the source's: compared above).
    if !guard_changed(ctx, job, cx, m, k, None, guard_in, differs) {
        return Ok(None);
    }
    protector_handler(job, job.protector, cx, name)
}

/// Does the path condition imply that the guard's bytes did not stay the same while the
/// function verified ran, up to the binary's call of the handler at event `k` of the
/// source?  They differ from those at entry in the source's memory as one of its first `k`
/// calls saw them, in `also` (a snapshot of the source's world memory: writes since it, and
/// its epoch), or in the binary's memory now (which the caller has proved the same as the
/// source's at that point).
#[allow(clippy::too_many_arguments)]
fn guard_changed(
    ctx: &mut Ctx,
    job: &Job,
    cx: &CExec,
    m: &Machine,
    k: usize,
    also: Option<(&[crate::sym::Write], u32)>,
    guard_in: &dyn Fn(&mut Ctx, &[crate::sym::Write], u32) -> T,
    differs: &dyn Fn(&mut Ctx, T, T) -> T,
) -> bool {
    let Some(g) = ctx.stack_guard else {
        return false;
    };
    let ga = ctx.tm.konst(32, g as u64);
    let entry = job.env.initial(ctx, ga, 4, 0);
    let mut init = image_init(job.image, m.mem.epoch, None);
    let now = ctx.mem_read(&m.mem, ga, 4, &mut init);
    let mut changed = differs(ctx, entry, now);
    for ev in &cx.events[..k.min(cx.events.len())] {
        let v = guard_in(ctx, &ev.writes, ev.epoch);
        let ne = differs(ctx, entry, v);
        changed = ctx.tm.or(changed, ne);
    }
    if let Some((writes, epoch)) = also {
        let v = guard_in(ctx, writes, epoch);
        let ne = differs(ctx, entry, v);
        changed = ctx.tm.or(changed, ne);
    }
    ctx.implied(changed)
}

/// The binary calls the stack protector's handler `name` at event `k` of the source, before
/// the source's last call (GCC 13's check before a sibling call that ends the function:
/// `b.w memset`, `bx r3`, issue #138), where neither `end_abort` nor `returned_abort`
/// accepts it.
///
/// Soundness.  The build's meaning of a protected function is its C text, except that where
/// the guard did not keep its contents while it ran, it may call `__stack_chk_fail` instead
/// of returning (see `Protector`), the check being made where the function's frame is
/// released.  Where the function's last observable action is a call it makes itself, its
/// frame may be released before that call (a sibling call: the callee then returns to the
/// function's caller), and the check made there: the function has then reached its exit
/// point, and the callee runs after it.  So the call of the handler there, which ends the
/// program, is the build's meaning only where a failure was already reachable at that point:
/// the guard changed before the call, not by the callee (a change the callee makes is seen
/// only by a check after it, which `end_abort` covers).  The binary's call is accepted only
/// - where the source's last call (`CExec::tail_call`) is one the function verified made
///   itself, not one a function it follows made, and it returned (not a call that does not
///   return, nor one that may return twice), one that can be made after the frame is
///   released: no argument points into an object of the frame, no call it makes is given
///   one (`Event::escaped`). Where a local's address escaped earlier, a callee the source
///   follows must have no argument or access that might reach it, no calls out and no
///   volatile accesses. Nothing observable was done after the call on the path, which
///   then returned (`ended`): the same calls, volatile accesses, stores to world
///   memory and to exposed objects, and exposed objects, at the return as just after the call
///   (`CExec::observed`: a merged region whose arms made a call leaves no last call);
/// - where the binary has made every call of the source before that one and none after
///   (`k`), every volatile access before it and none after, and the memory the handler sees
///   (world memory as the source has it just before the call) is the same on both sides;
/// - where the path condition implies that the guard's bytes changed before the call: in
///   the source's memory as one of its earlier calls saw them, or just before the call (the
///   binary's memory now, proved the same);
/// - where the function's unit asks for the protector, and `__stack_chk_fail` does not come
///   back (`protector_handler`).
///
/// A binary that calls the handler where the guard may be intact, before a call that is not
/// the last thing the function does, or with the callee's effects or anything else
/// missing or extra, is not accepted here; one that skips the check returns as the C text
/// does, which is the build's meaning (see `Protector`).
#[allow(clippy::too_many_arguments)]
fn tail_abort(
    ctx: &mut Ctx,
    job: &Job,
    cx: &CExec,
    m: &Machine,
    k: usize,
    name: &str,
    guard_in: &dyn Fn(&mut Ctx, &[crate::sym::Write], u32) -> T,
    differs: &dyn Fn(&mut Ctx, T, T) -> T,
) -> R<Option<usize>> {
    if job.protector == Protector::Off {
        return Ok(None);
    }
    let Some(t) = &cx.tail_call else {
        return Ok(None);
    };
    if t.after.is_none() || t.after != cx.end_observed || t.event != k || t.volatile != m.vol_pos {
        return Ok(None);
    }
    compare_world(
        ctx,
        job,
        &t.writes,
        t.epoch,
        &t.exposed,
        m,
        "memory at the call of __stack_chk_fail",
        &mut |ctx, c, b, what| prove_eq(ctx, c, b, what),
    )?;
    if !guard_changed(ctx, job, cx, m, k, Some((&t.writes, t.epoch)), guard_in, differs) {
        return Ok(None);
    }
    protector_handler(job, job.protector, cx, name)
}

/// The binary calls the stack protector's handler `name` at event `k` of the source, where
/// the end of the source's path does not account for it (or the function verified has no
/// protector; also where every call of the source was made, the source then doing more
/// after the function returned, issue #138): the check that ends a function the source follows, inlined in neither (GCC 10's `sha256_Init.part.0`,
/// the piece of `sha256_Init` past its test of a null context, called by `sha256_Raw` where
/// the source's `sha256_Init` is followed, issue #120).  `guard_in` reads the guard's bytes
/// in a snapshot of world memory, `differs` says two values of them differ.
///
/// Soundness.  Each function means its C text, except that a function whose unit's options
/// ask for the protector may, where the guard did not keep its contents while it ran, call
/// `__stack_chk_fail` instead of returning (see `Protector`); that holds of a function the
/// source follows as of the one verified, and `__stack_chk_fail` not returning, the program
/// ends there.  So the binary's call is accepted only
/// - where the source has just returned from a function `f` it follows (`CExec::returns`):
///   every call of the source up to that point made (`k`, none after), every volatile access
///   up to it made (none after), and the memory the handler sees, world memory as the source
///   has it as `f` returns, the same on both sides.  What the source does after `f` returns
///   is then not done by either side: the program ends;
/// - where `f`'s unit asks for the protector (`protector`: `Unknown` leaves the path
///   inconclusive, `Off` is no such point);
/// - where the path condition implies that the guard's bytes did not stay the same while `f`
///   ran: in the source's memory as `f` was entered, they differ from those as one of the
///   calls made in `f` saw them, or as `f` returns;
/// - where `__stack_chk_fail` does not come back (as in `protector_abort`).
///
/// Several functions may return at that point (one followed inside another, or one after
/// another with no call between): it is enough that one of them may end in the call there,
/// since the binary's run is then one the build means, whichever function's code makes the
/// call.  Where the guard may be intact, or nothing returned there, the call is a difference.
#[allow(clippy::too_many_arguments)]
fn returned_abort(
    ctx: &mut Ctx,
    job: &Job,
    cx: &CExec,
    m: &Machine,
    k: usize,
    name: &str,
    guard_in: &dyn Fn(&mut Ctx, &[crate::sym::Write], u32) -> T,
    differs: &dyn Fn(&mut Ctx, T, T) -> T,
) -> R<Option<usize>> {
    followed_abort(ctx, job, cx, m, k, name, guard_in, differs, false)
}

/// The binary calls the stack protector's handler `name` at event `k` of the source, before
/// the last call a function the source follows made itself (a sibling call that ends it),
/// where the other readings do not account for it: GCC's check before `b.w
/// systimer_set_periodic` at the end of Trezor's `random_delays_init`, followed inside `main`
/// because its definition has no prototype (`void random_delays_init()`).  This is
/// `tail_abort` for a function the source follows, as `returned_abort` is `end_abort` for one.
///
/// Soundness.  Each function means its C text, except that a function whose unit's options
/// ask for the protector may, where the guard did not keep its contents while it ran, call
/// `__stack_chk_fail` instead of returning (see `Protector`), the check being made where its
/// frame is released, which may come before a call that is the last thing it does (see
/// `tail_abort`); that holds of a function the source follows as of the one verified, and
/// `__stack_chk_fail` not returning, the program ends there.  So the binary's call is
/// accepted only
/// - where a function `f` the source follows returned on the path (`CExec::returns`), and
///   its last call (`Returned::tail`) is one `f` made itself, not one a function it follows
///   made, a call that returned (not one that does not return, nor one that may return
///   twice), given no object of any frame (no argument points into one, no call it makes is
///   given one: `Event::escaped`; a callee the source follows not one where the address of
///   such an object was given away before), with nothing observable done after it until `f`
///   returned: the same calls, volatile accesses, stores to world memory and to exposed
///   objects, and exposed objects, at `f`'s return as just after the call.  So `f` may
///   release its frame just before that call, and only the callee runs after the check;
/// - where the binary has made every call of the source before that one and none after
///   (`k`), every volatile access before it and none after, and the memory the handler
///   sees (world memory as the source has it just before the call) is the same on both
///   sides.  What the source does from that call on is then done by neither side: the
///   program ends;
/// - where `f`'s unit asks for the protector (`protector`: `Unknown` leaves the path
///   inconclusive, `Off` is no such point);
/// - where the path condition implies that the guard's bytes changed while `f` ran, before
///   that call: in the source's memory as `f` was entered, they differ from those as one of
///   the calls made in `f` before it saw them, or as they are just before it (a change the
///   callee makes is seen only by a check after it, which `returned_abort` covers);
/// - where `__stack_chk_fail` does not come back (`protector_handler`).
///
/// A binary that calls the handler where the guard may be intact, before a call that is not
/// the last thing `f` does, or with anything else missing or extra, is not accepted here.
#[allow(clippy::too_many_arguments)]
fn followed_tail_abort(
    ctx: &mut Ctx,
    job: &Job,
    cx: &CExec,
    m: &Machine,
    k: usize,
    name: &str,
    guard_in: &dyn Fn(&mut Ctx, &[crate::sym::Write], u32) -> T,
    differs: &dyn Fn(&mut Ctx, T, T) -> T,
) -> R<Option<usize>> {
    followed_abort(ctx, job, cx, m, k, name, guard_in, differs, true)
}

/// Check each eligible return, or each point just before a sibling call. Several
/// followed functions can finish with the same call and volatile counts, but
/// different memory. In particular an inlined wrapper may store a result after
/// the nested callee's check (issue #153). Keep the first difference if none fit.
#[allow(clippy::too_many_arguments)]
fn followed_abort(
    ctx: &mut Ctx,
    job: &Job,
    cx: &CExec,
    m: &Machine,
    k: usize,
    name: &str,
    guard_in: &dyn Fn(&mut Ctx, &[crate::sym::Write], u32) -> T,
    differs: &dyn Fn(&mut Ctx, T, T) -> T,
    tail: bool,
) -> R<Option<usize>> {
    let mut first = None;
    for r in cx.returns.iter().rev() {
        let (writes, epoch, exposed) = if tail {
            let Some(t) = &r.tail else { continue };
            if t.event != k || t.volatile != m.vol_pos || k < r.entered || k > r.event {
                continue;
            }
            (&t.writes, t.epoch, &t.exposed)
        } else {
            if r.event != k || r.volatile != m.vol_pos {
                continue;
            }
            (&r.writes, r.epoch, &r.exposed)
        };
        let protector = protector(job.prog, job.image, r.fid);
        if protector == Protector::Off {
            continue;
        }
        let entry = guard_in(ctx, &r.entry.0, r.entry.1);
        let now = guard_in(ctx, writes, epoch);
        let mut changed = differs(ctx, entry, now);
        for ev in &cx.events[r.entered..k] {
            let v = guard_in(ctx, &ev.writes, ev.epoch);
            let ne = differs(ctx, entry, v);
            changed = ctx.tm.or(changed, ne);
        }
        if !ctx.implied(changed) {
            continue;
        }
        match compare_world(
            ctx,
            job,
            writes,
            epoch,
            exposed,
            m,
            "memory at the call of __stack_chk_fail",
            &mut |ctx, c, b, what| prove_eq(ctx, c, b, what),
        ) {
            Ok(()) => return protector_handler(job, protector, cx, name),
            Err(e @ Stop::Mismatch(..)) => {
                first.get_or_insert(e);
            }
            Err(e) => return Err(e),
        }
    }
    first.map_or(Ok(None), Err)
}

/// The end of `protector_abort` and `returned_abort`, where the guard changed while a
/// function whose build has protector `protector` ran: the path ends in the binary's call of
/// the handler `name` where it never comes back.
fn protector_handler(job: &Job, protector: Protector, cx: &CExec, name: &str) -> R<Option<usize>> {
    // (Under the reading without a protector the call is a difference; under the other it is
    // the source's: not a difference, not a proof.)
    if protector == Protector::Unknown {
        return Err(Stop::Inconclusive(
            "the binary calls __stack_chk_fail where __stack_chk_guard may have changed, and the unit's options are \
             not recorded (build with -g): whether a stack protector is part of the build is not known"
                .into(),
        ));
    }
    match job.image.func(name) {
        Some(sym) => {
            if !never_returns(job.image, sym.addr, 4, &mut HashMap::new()) {
                return Err(Stop::Inconclusive(
                    "the binary calls __stack_chk_fail where __stack_chk_guard changed, and its code may return".into(),
                ));
            }
        }
        None => {
            job.lib_used.borrow_mut().insert(name.to_string());
        }
    }
    Ok(Some(cx.events.len()))
}

/// Does the code at `entry` never come back to its caller?  Every instruction it can reach
/// (both ways of every conditional branch, every instruction of an IT block whether it
/// executes or not, the instruction after every call except a call of code that never
/// returns either, up to `depth` calls deep) writes no register but r0-r14 and memory: no
/// return, no computed jump (one may go anywhere, the return address included), no exception
/// raised on purpose (`svc`, `bkpt`, `udf`: a handler may resume anywhere), nothing the
/// decoder does not know.  An unconditional branch to itself, or any loop, stays.  Calls it
/// makes are taken to come back to the instruction after them or not at all, as every call
/// the verifier compares is (the calling convention).  At most 4096 instructions.
fn never_returns(image: &Image, entry: u32, depth: u32, memo: &mut HashMap<u32, bool>) -> bool {
    use crate::thumb::decode::{Cond, Op, decode};
    let entry = entry & !1;
    if let Some(&r) = memo.get(&entry) {
        return r;
    }
    // (Until known: a call back into code being looked at is taken to return.)
    memo.insert(entry, false);
    let mut seen: HashSet<(u32, u8)> = HashSet::new();
    let mut work = vec![(entry, 0u8)];
    let mut ok = true;
    'walk: while let Some((a, it)) = work.pop() {
        if !seen.insert((a, it)) {
            continue;
        }
        if seen.len() > 4096 {
            ok = false;
            break;
        }
        let Some(insn) = image
            .read(a, 4)
            .or_else(|| image.read(a, 2))
            .and_then(|b| decode(b, a, it > 0))
        else {
            ok = false;
            break;
        };
        let next = a.wrapping_add(insn.len as u32);
        let after = it.saturating_sub(1);
        let pc = |r: u8| r == 15;
        match insn.op {
            Op::It { mask, .. } => {
                // (the number of instructions the block holds: 4 minus the trailing zeros of the mask)
                let n = 4 - (mask & 0xf).trailing_zeros().min(4) as u8;
                work.push((next, n));
                continue 'walk;
            }
            Op::B { cond, target } => {
                work.push((target & !1, 0));
                if cond != Cond::Al || it > 0 {
                    work.push((next, after));
                }
                continue 'walk;
            }
            Op::Cbz { target, .. } => {
                work.push((target & !1, 0));
                work.push((next, after));
                continue 'walk;
            }
            Op::Bl { target } => {
                if depth > 0 && it == 0 && never_returns(image, target, depth - 1, memo) {
                    continue 'walk;
                }
            }
            Op::Blx { rm } if !pc(rm) => {}
            Op::Dp { rd, .. } if rd != Some(15) => {}
            Op::ShiftReg { rd, .. }
            | Op::Movt { rd, .. }
            | Op::Adr { rd, .. }
            | Op::Mul { rd, .. }
            | Op::Mla { rd, .. }
            | Op::MulHalves { rd, .. }
            | Op::MulHigh { rd, .. }
            | Op::Mls { rd, .. }
            | Op::Div { rd, .. }
            | Op::Bfi { rd, .. }
            | Op::Bfc { rd, .. }
            | Op::Bfx { rd, .. }
            | Op::Extend { rd, .. }
            | Op::Extend16 { rd, .. }
            | Op::Pack { rd, .. }
            | Op::QAddSub { rd, .. }
            | Op::Parallel { rd, .. }
            | Op::ParallelSat { rd, .. }
            | Op::Sel { rd, .. }
            | Op::Clz { rd, .. }
            | Op::Rbit { rd, .. }
            | Op::Rev { rd, .. }
            | Op::Rev16 { rd, .. }
            | Op::Revsh { rd, .. }
            | Op::Sat { rd, .. }
                if !pc(rd) => {}
            Op::MulLong { rdlo, rdhi, .. } | Op::Umaal { rdlo, rdhi, .. } if !pc(rdlo) && !pc(rdhi) => {}
            Op::Load { rt, .. } | Op::LoadExcl { rt, .. } | Op::LoadAcq { rt, .. } if !pc(rt) => {}
            Op::LoadDual { rt, rt2, .. } if !pc(rt) && !pc(rt2) => {}
            Op::LoadMulti { regs, .. } if regs & 0x8000 == 0 => {}
            Op::StoreExcl { rd, .. } if !pc(rd) => {}
            Op::StoreRel { status, .. } if status != Some(15) => {}
            Op::Store { .. } | Op::StoreDual { .. } | Op::StoreMulti { .. } | Op::ClearExcl | Op::Nop => {}
            Op::Sys(_) | Op::Vfp(_) => {}
            _ => {
                ok = false;
                break;
            }
        }
        work.push((next, after));
    }
    memo.insert(entry, ok);
    ok
}

/// A naked function has no compiler-generated return sequence. Check
/// a straight line of ordinary C calls with the usual ABI, provided the
/// final call cannot return. Keep it opaque to its callers. In particular,
/// do not use the stack-switch rule for falling off the end.
fn naked_noreturn_calls(prog: &Program, f: &crate::c::ast::Func) -> bool {
    use crate::c::ast::{EK, Expr, OpKind, Term};
    fn plain(e: &Expr) -> bool {
        !matches!(e.kind, EK::Asm(_) | EK::AsmBlock(_) | EK::Call(..)) && e.children().into_iter().all(plain)
    }
    if !prog.noreturn.contains(&f.name)
        || f.ty.ret != VOID
        || f.ty.variadic
        || f.unsupported.is_some()
        || f.asm.is_some()
        || !f.asm_blocks.is_empty()
    {
        return false;
    }
    let Some(body) = &f.body else { return false };
    let [b] = body.blocks.as_slice() else { return false };
    if !matches!(b.term, Term::Ret(None)) || b.term_cov != crate::c::lower::NO_COV {
        return false;
    }
    let mut diverges = false;
    for op in &b.ops {
        let OpKind::Eval(Expr {
            kind: EK::Call(callee, args),
            ..
        }) = &op.kind
        else {
            return false;
        };
        let EK::Addr(target) = &callee.kind else { return false };
        let EK::Func(id) = target.kind else { return false };
        if diverges || !args.iter().all(plain) {
            return false;
        }
        diverges = prog.noreturn.contains(&prog.funcs[id as usize].name);
    }
    diverges
}

/// Other naked functions are verified by identity: the body must consist of `asm` statements only,
/// and the binary's bytes must be the assembled text (branches, literal loads and data words
/// that refer to symbols must refer to those symbols).  Nothing is executed.
fn verify_naked(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    fid: u32,
    sym: &crate::image::Symbol,
    out: &mut FuncOutcome,
) {
    use crate::c::ast::{EK, OpKind, Term};
    use crate::thumb::assembler::{Syntax, Target, match_identity, parse};
    let f = &prog.funcs[fid as usize];
    let body = f.body.as_ref().expect("verified functions have a body");
    let mut text = String::new();
    let mut cov = Vec::new();
    let unsupported = |out: &mut FuncOutcome, why: String| {
        out.report.status = Status::Unsupported(why);
    };
    if let Some(why) = &f.unsupported {
        return unsupported(out, why.clone());
    }
    for b in &body.blocks {
        for op in &b.ops {
            match &op.kind {
                OpKind::Eval(e) if matches!(e.kind, EK::Asm(_)) => {
                    let EK::Asm(a) = &e.kind else { unreachable!() };
                    match crate::c::exec::asm::linked_naked_text(a, env, image) {
                        Ok(t) => {
                            text.push_str(&t);
                            text.push('\n');
                        }
                        Err(why) => return unsupported(out, format!("naked function: {why}")),
                    }
                    cov.push(op.cov);
                }
                _ => {
                    return unsupported(out, format!("naked function with C statements (line {})", op.loc.line));
                }
            }
        }
        match &b.term {
            Term::Ret(None) | Term::Jump(_) | Term::Unreachable => {}
            _ => return unsupported(out, "naked function with C statements".into()),
        }
        if b.term_cov != crate::c::lower::NO_COV {
            cov.push(b.term_cov);
        }
    }
    let stmts = match parse(&text) {
        Ok(s) => s,
        Err(why) => return unsupported(out, format!("naked function: {why}")),
    };
    let read = |a: u32, n: u32| image.read(a, n).map(<[u8]>::to_vec);
    // A Rust sym operand names one particular function. Other units
    // may define local symbols of the same name at different addresses.
    let unresolved = std::cell::Cell::new(false);
    let sym_is = |name: &str, add: i64, v: u32| {
        let defs = image.symbols.iter().filter(|s| s.name == name);
        let imports = image.externals.iter().filter(|(_, n)| *n == name);
        if prog.rust.contains_key(&fid) {
            // A literal stores the exact address, including the Thumb
            // bit for function pointers. For a direct branch the matcher
            // itself checks the target with that bit set as well.
            let mut values = defs
                .map(|s| match s.kind {
                    SymKind::Func => Some(s.addr | 1),
                    SymKind::Object => Some(s.addr),
                    SymKind::Other => None,
                })
                .chain(imports.map(|(&a, _)| Some(a | 1)));
            if let Some(Some(word)) = values.next()
                && values.all(|v| v == Some(word))
            {
                return word.wrapping_add(add as u32) == v;
            }
            unresolved.set(true);
            return false;
        }
        let mut cands: Vec<u32> = defs.flat_map(|s| [s.addr, s.addr | 1]).collect();
        cands.extend(imports.flat_map(|(&a, _)| [a & !1, a | 1]));
        cands.iter().any(|&c| c.wrapping_add(add as u32) == v)
    };
    let first = env.asm_target;
    let other = Target {
        syntax: match first.syntax {
            Syntax::Divided => Syntax::Unified,
            Syntax::Unified => Syntax::Divided,
        },
        ..first
    };
    let end = sym.addr + sym.size;
    let mut why = String::new();
    for t in [first, other] {
        let matched = match_identity(&stmts, t, sym.addr, end, &read, &sym_is);
        if unresolved.get() {
            return unsupported(out, "Rust naked assembly: missing or ambiguous symbol".into());
        }
        match matched {
            Ok(id) => {
                out.report.status = Status::Proved;
                out.report.paths = 1;
                out.report.note = Some("by identity with the asm text".into());
                out.cov.extend(cov);
                for (a, n) in id.covered {
                    out.bytes.extend(a..a + n);
                }
                return;
            }
            Err(e) if why.is_empty() => why = e,
            Err(_) => {}
        }
    }
    out.report.status = Status::Mismatch(format!("naked function: {why}"));
}

/// Inline assembly of the functions verified (and the functions they call) that could be
/// written in C.
fn asm_lints(prog: &Program, env: &CEnv, roots: &[u32]) -> Vec<AsmLint> {
    use crate::c::ast::{EK, Expr, OpKind, Term};
    fn walk<'p>(e: &'p Expr, out: &mut Vec<&'p Expr>) {
        out.push(e);
        match &e.kind {
            EK::Deref(a)
            | EK::Member(a, _)
            | EK::BitField(a, ..)
            | EK::Bits(a, ..)
            | EK::Addr(a)
            | EK::Load(a)
            | EK::Cast(a)
            | EK::Neg(a)
            | EK::BitNot(a)
            | EK::LogNot(a)
            | EK::VaStart(a)
            | EK::VaArg(a) => walk(a, out),
            EK::Bin(_, a, b)
            | EK::PtrAdd(a, b, _)
            | EK::PtrDiff(a, b, _)
            | EK::LogAnd(a, b)
            | EK::LogOr(a, b)
            | EK::Comma(a, b)
            | EK::Assign(a, b)
            | EK::AssignOp(a, b, _) => {
                walk(a, out);
                walk(b, out);
            }
            EK::Cond(a, b, c) => {
                walk(a, out);
                walk(b, out);
                walk(c, out);
            }
            EK::Compound { items, .. } => items.iter().for_each(|(_, x)| walk(x, out)),
            EK::Call(f, args) => {
                walk(f, out);
                args.iter().for_each(|x| walk(x, out));
            }
            EK::Asm(a) => a.outputs.iter().chain(&a.inputs).for_each(|o| walk(&o.expr, out)),
            _ => {}
        }
    }
    let mut seen: HashSet<u32> = HashSet::new();
    let mut todo: Vec<u32> = roots.to_vec();
    let mut lints = Vec::new();
    let mut at: HashSet<(u16, u32, String)> = HashSet::new();
    while let Some(fid) = todo.pop() {
        if !seen.insert(fid) {
            continue;
        }
        let f = &prog.funcs[fid as usize];
        let Some(body) = &f.body else { continue };
        if prog.naked.contains(&f.name) {
            // The assembly of a naked function is the function: nothing to write in C.
            continue;
        }
        let mut exprs = Vec::new();
        for b in &body.blocks {
            for op in &b.ops {
                match &op.kind {
                    OpKind::Eval(e) => walk(e, &mut exprs),
                    OpKind::Init { items, .. } => items.iter().for_each(|(_, x)| walk(x, &mut exprs)),
                }
            }
            if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &b.term {
                walk(e, &mut exprs);
            }
        }
        for e in exprs {
            match &e.kind {
                EK::Func(g) => todo.push(*g),
                EK::Asm(a) if !prog.rust.contains_key(&fid) => {
                    if !at.insert((e.loc.file, e.loc.line, a.template.clone())) {
                        continue;
                    }
                    if let Some(insns) = crate::c::exec::asm::ordinary_mnemonics(a, env.asm_target) {
                        lints.push(AsmLint {
                            file: prog.files.get(e.loc.file as usize).cloned().unwrap_or_default(),
                            line: e.loc.line,
                            func: f.name.to_string(),
                            suggestion: asm_suggestion(&insns),
                            insns,
                        });
                    }
                }
                _ => {}
            }
        }
    }
    lints.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    lints
}

/// The C idiom for a single-instruction asm statement.
fn asm_suggestion(insns: &[String]) -> Option<String> {
    let [one] = insns else {
        return None;
    };
    Some(
        match one.as_str() {
            "rev" => "__builtin_bswap32(x)",
            "rev16" => "__builtin_bswap32(x) rotated by 16, or ((x >> 8) & 0x00ff00ff) | ((x & 0x00ff00ff) << 8)",
            "revsh" => "(int16_t)__builtin_bswap16(x)",
            "clz" => "x ? __builtin_clz(x) : 32",
            "rbit" => "a bit-reversal loop (compilers recognise it), or __builtin_bitreverse32(x) with clang",
            "ssat" => "a clamp: x < MIN ? MIN : x > MAX ? MAX : x",
            "usat" => "a clamp: x < 0 ? 0 : x > MAX ? MAX : x",
            "ror" => "(x >> n) | (x << (32 - n))",
            "mul" | "mla" | "mls" => "plain C multiplication",
            "umull" | "smull" | "umlal" | "smlal" => "a 64-bit multiplication: (uint64_t)a * b",
            "udiv" | "sdiv" => "the `/` operator",
            "add" | "sub" | "adc" | "sbc" | "rsb" | "neg" | "and" | "orr" | "eor" | "bic" | "orn" | "mvn" | "mov" => {
                "plain C arithmetic"
            }
            "lsl" | "lsr" | "asr" => "the `<<` and `>>` operators",
            "uxtb" | "uxth" | "sxtb" | "sxth" => "a cast to a narrower integer type",
            "ubfx" | "sbfx" | "bfi" | "bfc" => "shifts and masks (compilers emit bit-field instructions for them)",
            "ldr" | "ldrb" | "ldrh" | "ldrsb" | "ldrsh" | "str" | "strb" | "strh" | "ldrd" | "strd" | "ldm" | "stm" => {
                "a (volatile) pointer access"
            }
            _ => return None,
        }
        .to_string(),
    )
}

/// Compare the initial contents of every source-defined object with the binary.
fn check_data(prog: &Program, image: &Image, env: &CEnv, uncertain: &HashMap<u32, Vec<u32>>, report: &mut Report) {
    let mut observed = HashMap::new();
    report.data_issues.extend(env.data_notes.iter().cloned());
    report.data_issue_objects.extend_from_slice(&env.data_note_objects);
    report
        .data_unverified
        .extend(prog.rust_unverified_statics.iter().cloned());
    for (i, g) in prog.globals.iter().enumerate() {
        if !g.defined {
            continue;
        }
        let Some(addr) = env.global_addr[i] else { continue };
        let mut differs = |message| {
            report.data_issue_objects.push(i);
            report.data_issues.push(message);
        };
        let mut pointers = Vec::new();
        let Some((expect, labels)) = env.init_bytes_except(i as u32, |off, fid, add| {
            let Some(addresses) = uncertain.get(&fid) else {
                return false;
            };
            pointers.push((off, fid, add, addresses));
            true
        }) else {
            continue;
        };
        let Some(got) = image.read(addr, expect.len() as u32) else {
            if env.is_synthetic(addr) {
                // The compiler folded every use of the object: it has no storage to compare.
                continue;
            }
            // No loaded part of the image holds the object, so there are no bytes to compare
            // its initialiser with: it is left out of the comparison (as not compared, never as
            // equal) when
            // - its initialiser is all zero (an object without one included, C11 6.7.9p10):
            //   zero-initialised storage outside the file is cleared by startup code, which
            //   no image of RAM shows (a `NOLOAD` .bss copied out by `objcopy -O binary`); or
            // - the image describes no RAM at all (a raw image whose only writable parts are
            //   ranges `Image::set_unknown` took from the file's own bytes, issue #61): RAM
            //   contents, initialised data copied from flash included, are not part of the file.
            // Neither choice touches a function's proof: a read of memory outside the image is
            // a read of unknown contents.  Nonzero contents an image with RAM of its own (ELF
            // sections, a linker map) does not hold stay a difference.
            let only_file = |s: &crate::image::Segment| {
                let end = s.addr as u64 + s.data.len() as u64;
                !s.writable || (image.unknown.iter()).any(|&(lo, hi)| lo <= s.addr && end <= hi as u64)
            };
            if (labels.is_empty() && pointers.is_empty() && expect.iter().all(|&b| b == 0))
                || image.segments.iter().all(only_file)
            {
                continue;
            }
            differs(format!("{}: object at {addr:#x} is outside the image", g.name));
            continue;
        };
        report.data_checked += 1;
        // The order in which equally good bodies were bound is not
        // evidence for an address. Compare the whole relocation, including
        // its Thumb bit and addend. Every use of one function must agree.
        let mut skip = vec![false; expect.len()];
        let mut unverified = Vec::new();
        for (off, fid, add, addresses) in pointers {
            let o = off as usize;
            let Some(word) = got.get(o..o + 4) else { continue };
            skip[o..o + 4].fill(true);
            let ptr = u32::from_le_bytes(word.try_into().unwrap()).wrapping_sub(add as u32);
            let name = &prog.funcs[fid as usize].name;
            if !addresses.iter().any(|a| a | 1 == ptr) {
                differs(format!(
                    "{}: function pointer at offset {off} gives {ptr:#x} for `{name}`, outside its candidate addresses",
                    g.name
                ));
            } else if let Some(&other) = observed.get(&fid)
                && other != ptr
            {
                differs(format!(
                    "{}: function pointer at offset {off} gives {ptr:#x} for `{name}`, another pointer gives {other:#x}",
                    g.name
                ));
            } else {
                observed.insert(fid, ptr);
                unverified.push((off, format!("`{name}`")));
            }
        }
        if !unverified.is_empty() {
            unverified.sort();
            report.data_unverified.push(format!(
                "{}: cannot determine the function address for {}",
                g.name,
                summarize_words(&unverified)
            ));
        }
        // The words that hold the address of a label (GNU labels as values: `static const
        // void *const table[] = { &&op_add, ... }`, the dispatch table of a threaded
        // interpreter).  The address is the place in the binary's code where the compiler put
        // the label's statement, and nothing ties a place to a label short of verifying the
        // computed goto that jumps there, which is not modelled.  So such a word is not
        // compared with anything: it must only be in the code of the function the label is in
        // (GCC does not inline or clone a function whose label addresses a static object
        // holds; a part split off as `f.cold` or `f.part.N` counts as its code), as an address
        // with or without the Thumb bit, which rules out a word that cannot be the label's at
        // all.  What remains is listed as not verified, never taken as equal.
        let mut unverified: Vec<(u32, String)> = Vec::new();
        // (offset, word, (function, label)) of the label words so far.
        let mut seen: Vec<(u32, u32, (u32, &str))> = Vec::new();
        for (off, f, label) in &labels {
            let o = *off as usize;
            let Some(w) = got.get(o..o + 4) else { continue };
            skip[o..o + 4].fill(true);
            let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]) & !1;
            let fname = &*prog.funcs[*f as usize].name;
            let code: Vec<(u32, u32)> = (image.symbols.iter())
                .filter(|s| s.kind == SymKind::Func && base_name(&s.name) == fname)
                .map(|s| (s.addr & !1, (s.addr & !1) + s.size))
                .chain(
                    env.func_addr[*f as usize]
                        .and_then(|a| image.func_at(a))
                        .map(|s| (s.addr & !1, (s.addr & !1) + s.size)),
                )
                .collect();
            // (One label has one address: the compiler does not duplicate a statement whose
            // address is taken.)
            if let Some(&(o2, w2, _)) = seen.iter().find(|x| x.2 == (*f, &**label) && x.1 != w) {
                differs(format!(
                    "{}: the words at offsets {o2} and {off} differ ({w2:#x}, {w:#x}) where both hold \
                     the address of label `{label}`",
                    g.name
                ));
                continue;
            }
            seen.push((*off, w, (*f, &**label)));
            if code.is_empty() {
                unverified.push((*off, format!("&&{label} (no code of {fname} in the binary)")));
            } else if code.iter().any(|&(lo, hi)| w >= lo && w <= hi) {
                unverified.push((*off, format!("&&{label}")));
            } else {
                differs(format!(
                    "{}: the word at offset {off} is {w:#x}, which is not in the code of {fname}, where its \
                     initializer's label `{label}` is",
                    g.name
                ));
            }
        }
        if !unverified.is_empty() {
            unverified.sort();
            report.data_unverified.push(format!(
                "{}: {} word(s) hold label addresses of {}, each checked only to be in its code, not tied to its label: {}",
                g.name,
                unverified.len(),
                prog.funcs[labels[0].1 as usize].name,
                summarize_words(&unverified)
            ));
        }
        if let Some(off) = (expect.iter().zip(got).enumerate()).position(|(k, (a, b))| !skip[k] && a != b) {
            differs(format!(
                "{}: initial value differs at offset {off}: source has {:#04x}, binary has {:#04x}",
                g.name, expect[off], got[off]
            ));
        }
    }
}

/// The unresolved words of an object as a short list. Runs of one symbol at
/// consecutive words are given as a range of offsets, and the list stops after a few.
fn summarize_words(words: &[(u32, String)]) -> String {
    let mut runs: Vec<(u32, u32, &str)> = Vec::new();
    for (off, what) in words {
        match runs.last_mut() {
            Some(r) if r.2 == what && r.1 + 4 == *off => r.1 = *off,
            _ => runs.push((*off, *off, what)),
        }
    }
    let mut parts: Vec<String> = (runs.iter().take(6))
        .map(|&(a, b, w)| {
            if a == b {
                format!("{w} at {a}")
            } else {
                format!("{w} at {a}..{}", b + 4)
            }
        })
        .collect();
    if runs.len() > 6 {
        parts.push(format!("and {} more", runs.len() - 6));
    }
    parts.join(", ")
}

/// The assumption of a proof in which the binary accessed a volatile bit-field through a
/// narrower unit of its container (see `thumb::exec::Machine::narrow_field_access`).
pub const NARROW_BITFIELD: &str = "volatile bit-field: an access to the byte or halfword of its container that holds it \
     is the access to it (GCC narrows a store whose container reaches past the bit-fields)";

/// Work units spent on a library routine that was not asked for by name (see `library_jobs`).
/// (libgcc's `__popcountsi2`, the bit-parallel count, takes between 4000 and 8000 against
/// `__builtin_popcount`; its `__clrsbdi2` for ARMv6-M, 26 paths, some 5000.)
const LIBRARY_WORK: u64 = 10_000;

/// The 64-bit integer conversion helpers normalize a pair of words. On
/// ARMv6-M, inlining two software leading-zero counts exposes over a
/// thousand paths before the final rounding and carry.
const WIDE_FLOAT_WORK: u64 = 80_000;

/// Work units of a short trial: of a candidate address (`resolve_ambiguous`), of a clone under
/// an interface (`bind_clones`), and twice that for a program's library function against a
/// reference routine (`library_contract`).  These trials are bounded in work units only, like
/// any verification (the wall-clock `time_limit` stays a safety net): a bound in time would
/// make their outcome, and with it the verdicts of the functions that rest on it, depend on
/// how busy the machine is.  (About what the five seconds of wall-clock time they had before
/// gave, at the median rate of some 20 units per millisecond measured on MicroPython.)
const TRIAL_WORK: u64 = 100_000;

/// The binary's call of `name` was given the meaning of the library routine of that name
/// (see `library_meaning`): the result rests on the routine's code, where it is a routine of
/// the image.  (The program's own definition is settled by `library_contracts`.)
fn note_meaning(job: &Job, name: &str) {
    if library_code(job.image, job.env, name) {
        job.lib_used.borrow_mut().insert(name.to_string());
    } else if job.env.unlinked_as_library && !library_verified(job, name) {
        // (Only under `CEnv::unlinked_as_library`, whose results are never proofs: see
        // `HYPOTHETICAL`.  Anywhere else the meaning is not given: `library_meaning`, and the
        // source's reading of the call, `CEnv::library_here`.)
        job.hypothetical.set(true);
    }
}

/// The binary calls `name`, a routine of the library whose code is in the image: where its
/// contract has blocks for arguments (a copy or a fill, `qualify::block_args`), the alignment
/// the call passes them with on this path, as far as proved, kept as the least over the
/// function's calls (`Job::lib_align`, then `FuncReport::call_align`).
///
/// What it is for: the routine may be proved only for blocks aligned to 2, 4 or 8 bytes
/// (`qualify::with_align`, chosen by what its code is proved to do, never by its name); a
/// result that rests on it is PROVED only where every call it rests on is proved to pass
/// blocks aligned so (`unproved_library`).  An alignment is proved here as an access's is
/// (`Machine::align_fault`): from the low bits of the address the terms fix, or implied by
/// the path's conditions and the source's conditions of definedness that hold at the call:
/// a condition the source recorded after an event or a volatile access the binary has not
/// yet made (the call itself, where the source makes it) is held back (`Ctx::ub_held`), so
/// an access the source makes only after the call, past a point where the program may
/// stop, does not excuse a trap at the call.  Anything else counts
/// as 1 (no alignment), which asks the routine to be proved for every block.
fn note_call_align(ctx: &mut Ctx, job: &Job, m: &Machine, name: &str) {
    // (Nothing is noted for a name with no contract of a copy or a fill: a call by it is then
    // taken as passing unaligned blocks, which only asks more of the routine.)
    if qualify::contract(name).is_none_or(|c| qualify::block_args(c).is_empty()) {
        return;
    }
    let Some(sym) = job.image.func(name) else {
        return;
    };
    let regs: BTreeSet<usize> = (qualify::contracts_at(job.image, sym.addr, None).into_iter())
        .flat_map(qualify::block_args)
        .collect();
    if regs.is_empty() {
        return;
    }
    let proved = |ctx: &mut Ctx, v: T, align: u32| {
        let mask = align as u64 - 1;
        if ctx.tm.known_zero(v, 0) & mask == mask {
            return true;
        }
        let bits = align.trailing_zeros() as u8;
        let low = ctx.tm.extract(v, 0, bits);
        let zero = ctx.tm.konst(bits, 0);
        let ok = ctx.tm.eq(low, zero);
        match ctx.tm.as_const(ok) {
            Some(c) => c != 0,
            None => ctx.implied(ok),
        }
    };
    let mut align = 8;
    for &r in &regs {
        let v = m.regs[r];
        let a = if proved(ctx, v, 4) {
            if align >= 8 && proved(ctx, v, 8) { 8 } else { 4 }
        } else if proved(ctx, v, 2) {
            2
        } else {
            1
        };
        align = align.min(a);
    }
    let mut kept = job.lib_align.borrow_mut();
    let e = kept.entry(name.to_string()).or_insert(align);
    *e = (*e).min(align);
}

/// `into` with the alignments of `from` (see `FuncReport::call_align`): the least of the
/// two for a routine both have calls of, the one there is otherwise.
fn merge_call_align(into: &mut Vec<(String, u32)>, from: &[(String, u32)]) {
    for (name, a) in from {
        match into.iter_mut().find(|x| x.0 == *name) {
            Some(x) => x.1 = x.1.min(*a),
            None => into.push((name.clone(), *a)),
        }
    }
}

/// Does the binary's call of `name` reach code verified against the meaning of the library
/// routine of that name (see `library_meaning`)?
fn library_verified(job: &Job, name: &str) -> bool {
    library_code(job.image, job.env, name)
        || (job.prog.funcs.iter().enumerate())
            .any(|(i, f)| *f.name == *name && job.env.library.get(i).copied().unwrap_or(false))
}

/// May the binary's call of `name` be given the meaning of the library routine of that name?
/// Where the call reaches code that is verified against that meaning: a routine of the image
/// without source (`library_code`, verified by `library_routine`), or the program's own
/// definition its callers take for the library's (`CEnv::is_library`, verified by
/// `library_contract`, or the code its calls reach by `qualify`).
///
/// Nowhere else (no code: an object file; or the program's own definition of another name,
/// which is verified against its source and not against the name): the call is a call of an
/// unknown function, compared as a call where the source makes it, and a call the binary
/// makes for what the source does itself needs an independent proof of the code
/// it reaches (see `stray_division`).
fn library_meaning(job: &Job, name: &str) -> bool {
    if library_verified(job, name) {
        return true;
    }
    let hypothetical = job.env.unlinked_as_library && job.env.lib_unresolved.contains(name);
    if hypothetical {
        job.hypothetical.set(true);
    }
    hypothetical
}

/// What a result verified under `CEnv::unlinked_as_library` says where a binary call relied
/// on a routine whose code is not in the input: such a result is never a proof (see
/// `verify_attempt`), and this is never reported.
const HYPOTHETICAL: &str = "(a routine whose code is not in the input taken for the library's)";

/// Does the image have code under the name of a library routine, with no source for it in
/// the program?  (An object file that only refers to the routine has no code to speak of.)
fn library_code(image: &Image, env: &CEnv, name: &str) -> bool {
    image.func(name).is_some_and(|s| {
        !image.externals.contains_key(&s.addr)
            && !env.addr_to_func.contains_key(&s.addr)
            && !env.copies.contains_key(&s.addr)
            && image.segment_at(s.addr).is_some_and(|g| g.exec)
    })
}

/// The symbol includes the name as well as its address. An ordinary
/// functional proof cannot fill a later request to check timing.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct LibraryJob {
    symbol: u32,
    timing: bool,
}

/// A declaration whose wrappers could borrow their pointer if the
/// linked wipe proves its contract. Never infer this from a name alone.
/// In particular a declaration and a definition in separate units, a
/// replaceable target, or an ambiguous symbol must not qualify (#74).
fn wipe_job(prog: &Program, image: &Image, env: &CEnv) -> Option<(usize, LibraryJob)> {
    const NAME: &str = "explicit_bzero";
    if image.relocatable
        || image.meta.weak_funcs.iter().any(|n| n == NAME)
        || image.externals.values().any(|n| n == NAME)
        || !library_code(image, env, NAME)
    {
        return None;
    }
    let mut symbols = image.symbols.iter().enumerate().filter(|(_, s)| s.name == NAME);
    let (symbol, sym) = symbols.next()?;
    let mut funcs = prog.funcs.iter().enumerate().filter(|(_, f)| &*f.name == NAME);
    let (fid, f) = funcs.next()?;
    let [d, n] = f.ty.params.as_slice() else { return None };
    if symbols.next().is_some()
        || !sym.global
        || env.func_addr[fid] != Some(sym.addr)
        || funcs.next().is_some()
        || f.body.is_some()
        || f.is_static
        || !f.ty.proto
        || f.ty.variadic
        || f.ty.ret != VOID
        || prog.pointee(*d) != Some(VOID)
        || !matches!(
            prog.ty(prog.unqual(*n)),
            Type::Int {
                size: 4,
                signed: false,
                ..
            }
        )
    {
        return None;
    }
    Some((
        fid,
        LibraryJob {
            symbol: symbol as u32,
            timing: true,
        },
    ))
}

/// A bounded timing result is separate from the functional proof.
/// Require a complete proof for every alignment, with no open calls
/// or assumptions, before using the wipe's memory effect.
fn proved_wipe(r: &FuncReport) -> bool {
    matches!(r.status, Status::Proved)
        && r.library.is_some()
        && r.given_align <= 1
        && r.given.is_none()
        && r.assumes.is_empty()
        && r.modulo.is_empty()
}

/// Select the library symbols that results rest on, and those with a
/// reference implementation and no source declaration. With `relied`
/// still unknown, include declared routines that might be needed too.
///
/// What a verdict means.  PROVED: for every argument the routine's contract covers, the code
/// returns and stores what the contract says (and calls nothing else that is observable);
/// callers that relied on the name rest on a proved function, like on any callee.  MISMATCH:
/// the code does something else for the arguments shown; every result resting on the name
/// says so.  Anything else (a loop the tool cannot relate to the contract, a budget) leaves
/// the routine unverified, and the results that rest on it are not unconditional.
///
/// A routine whose contract only fixes the sign of the result (`library::Kind::Sign`) is
/// compared with one conforming implementation: a proof is a proof, a difference is not a
/// defect and is reported as no verdict.
fn library_jobs(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    opts: &Options,
    relied: Option<&BTreeSet<String>>,
    ct_relied: &BTreeSet<&str>,
) -> Vec<LibraryJob> {
    // The final report checks timing for direct marks and routines
    // actually given secrets.
    let check_ct = |name: &str| {
        opts.ct_spec
            .as_ref()
            .is_some_and(|s| s.is_ct(name) || ct_relied.contains(name))
    };
    // Before the callers run under --timeout, queue linked routines
    // with either reference text or a proof against a contract alone.
    // A declaration alone doesn't say whether the compiler kept a call.
    let early = relied.is_none();
    let mut todo = Vec::new();
    let mut seen = HashSet::new();
    for (i, sym) in image.symbols.iter().enumerate() {
        let name = sym.name.as_str();
        if sym.kind != SymKind::Func || !library_code(image, env, name) {
            continue;
        }
        let timing = check_ct(name);
        let selected = early
            || relied.is_some_and(|names| names.contains(name))
            || ct_relied.contains(name)
            || opts.only.iter().any(|o| o == name)
            || (opts.only.is_empty() && timing);
        let wanted = match crate::library::spec(name) {
            // A call into the non-secure state and 64-bit division routines
            // have no reference text. Only the functional contract is proved.
            None => {
                selected
                    && matches!(
                        qualify::contract(name),
                        Some(qualify::Contract::NsCall | qualify::Contract::Divide64 { .. })
                    )
            }
            Some(_) => selected || (opts.only.is_empty() && prog.funcs.iter().all(|f| *f.name != *name)),
        };
        if !wanted || !seen.insert((sym.addr, name)) {
            continue;
        }
        let symbol = i as u32;
        // Normally one verdict per address under the name calls use.
        // Check timing under each name requested, with its own reference
        // text and parameter marks. Aliases can have different prototypes.
        if timing || image.func_at(sym.addr).is_some_and(|s| s.name == name) {
            todo.push(LibraryJob { symbol, timing });
        }
        // For a memory or absolute-value routine, a caller may request
        // timing even without a direct mark. Its policy is already known
        // (see `library_routine`), so do that check early as well (#149).
        // Keep both keys: a plain proof says nothing about timing, and an
        // unused timing check must not affect the functional verdict.
        if early
            && !timing
            && opts.ct_spec.is_some()
            && (crate::ct::mem_policy(name).is_some() || abs_routine(name).is_some())
        {
            todo.push(LibraryJob { symbol, timing: true });
        }
    }
    todo
}

/// With a run deadline, start the runtime proofs before the callers (#149).
/// For `--only`, follow direct calls and tail jumps from the selected code,
/// including its copies and the callees that may later receive secrets.
/// The final list still comes from the callers' actual dependencies, so a
/// missed indirect call gets its ordinary late check and unused jobs vanish.
fn priority_library_jobs(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    opts: &Options,
    selected: &[u32],
) -> Vec<LibraryJob> {
    let mut jobs = if opts.deadline.is_some() {
        library_jobs(prog, image, env, opts, None, &BTreeSet::new())
    } else if opts.ct_spec.is_some()
        && opts.modular
        && !opts.ct.no_callees
        && let Some((fid, job)) = wipe_job(prog, image, env)
        && env.callers.callers.get(fid).is_some_and(|c| !c.is_empty())
    {
        // Its memory effect can inform the callers' timing checks.
        vec![job]
    } else {
        return Vec::new();
    };
    if !opts.only.is_empty() {
        let code: HashMap<_, _> = image
            .symbols
            .iter()
            .filter(|s| s.kind == SymKind::Func)
            .map(|s| (s.addr, s))
            .collect();
        let mut pending: Vec<_> = selected.iter().filter_map(|&fid| env.func_addr[fid as usize]).collect();
        pending.extend(
            env.copies
                .iter()
                .filter_map(|(&a, f)| selected.contains(f).then_some(a)),
        );
        let mut seen = HashSet::new();
        while let Some(a) = pending.pop() {
            if !seen.insert(a) {
                continue;
            }
            // A global stub can be called under its own contract or
            // its target's (explicit_bzero -> bzero, see stub_name).
            pending.extend(env.veneers.get(&a));
            if let Some(s) = code.get(&a) {
                branch_targets(image, s, |target| {
                    if code.contains_key(&target) && !seen.contains(&target) {
                        pending.push(target);
                    }
                });
            }
        }
        jobs.retain(|j| {
            let s = &image.symbols[j.symbol as usize];
            seen.contains(&s.addr) || opts.only.contains(&s.name)
        });
    }
    jobs.sort_by_key(|j| image.symbols[j.symbol as usize].size);
    jobs
}

/// The verdict for the library symbol `known` (see `library_jobs`).
fn library_routine(
    image: &Image,
    aliasing: crate::c::exec::Aliasing,
    opts: &Options,
    copts: &crate::c::Options,
    known: &crate::image::Symbol,
    kept: Option<&crate::cache::Qualified>,
) -> Option<FuncOutcome> {
    let start = Instant::now();
    // All attempts for this symbol share the same budget, including the
    // fallback to an aligned contract after the text comparison (#149).
    let deadline = opts.deadline_for(start);
    let name = known.name.as_str();
    // (The run-time ABI's floating-point routines take their arguments by the base standard,
    // in the core registers, whatever the program's (RTABI 3.1.1): on a hard-float image the
    // text, read with the image's standard, would be another function.)
    if image.hard_float && (name.starts_with("__aeabi_fcmp") || name.starts_with("__aeabi_dcmp")) {
        return None;
    }
    let Some(spec) = crate::library::spec(name) else {
        let c = qualify::contract(name)?;
        let (work, what) = match c {
            qualify::Contract::Divide64 { .. } => (DIVIDE64_WORK, "64-bit division"),
            _ => (QUALIFY_WORK, "a call into the non-secure state"),
        };
        let contracts = qualify::contracts_at(image, known.addr, None);
        let contracts = if contracts.contains(&c) { contracts } else { vec![c] };
        let work = opts.library_work_limit.unwrap_or(work);
        let status = match qualified(image, known.addr, &contracts, work, deadline, kept) {
            Ok(()) => Status::Proved,
            Err(why) if why.contains("time limit") => Status::Bounded(why),
            Err(why) => Status::Inconclusive(format!("not proved to meet its contract: {why}")),
        };
        let mut o = assembly_report(image, name, known.addr, status, &[]);
        o.report.assembly = false;
        o.report.library = Some(what);
        o.report.millis = start.elapsed().as_millis();
        if matches!(o.report.status, Status::Proved) {
            o.bytes = (known.addr & !1..(known.addr & !1) + known.size).collect();
        }
        return Some(o);
    };
    let named = opts.only.iter().any(|o| o == name);
    let wide_float = matches!(
        spec.names[0],
        "__aeabi_l2f" | "__aeabi_ul2f" | "__aeabi_l2d" | "__aeabi_ul2d"
    );
    // Some libgcc implementations build the conversion out of software
    // double addition and multiplication, for which we have no contracts.
    // Leave these callers unproved by default. An explicit request for
    // the routine still checks its code, following every nested call.
    if wide_float
        && !named
        && binary_callees(image, &HashMap::new(), Code::of(image, known)).is_some_and(|calls| {
            calls.into_iter().any(|addr| {
                image.func_at(addr).is_some_and(|f| {
                    matches!(
                        f.name.as_str(),
                        "__aeabi_dadd" | "__aeabi_dmul" | "__adddf3" | "__muldf3"
                    )
                })
            })
        })
    {
        return None;
    }
    // A division routine without a divide instruction: unrolled steps of long division,
    // which the comparison with the text's quotient cannot prove (the equivalence of two
    // divider circuits), proved against the contract step by step (`euclid`).
    // Where that is not proved, the comparison with the text all the same: it finds the
    // inputs a wrong routine differs on.
    //
    // This shortcut proves only the result. An explicit timing request
    // or a caller giving the routine secrets still needs the text check.
    // An alias might have a different contract. A proof against all
    // available contracts covers this name only when its own is among
    // them. A routine with only a reference text needs the text check.
    let contracts = if qualify::contract(name).is_some() {
        qualify::contracts_at(image, known.addr, None)
    } else {
        Vec::new()
    };
    let divides = contracts.iter().any(|c| matches!(c, qualify::Contract::Divide { .. }));
    // With an explicit library budget, try the specialized proof first
    // for block routines. Otherwise the reference byte loop can spend
    // the entire shared time limit on a word-copy implementation (#213).
    let blocks = opts.library_work_limit.is_some() && contracts.iter().any(|&c| !qualify::block_args(c).is_empty());
    let mut unproved = None;
    if (divides || blocks) && opts.ct_spec.is_none() {
        let work = opts.library_work_limit.unwrap_or(DIVIDE_WORK);
        let why = qualified(image, known.addr, &contracts, work, deadline, kept).err();
        let Some(why) = why else {
            let mut o = assembly_report(image, name, known.addr, Status::Proved, &[]);
            o.report.assembly = false;
            o.report.library = Some(spec.what);
            o.report.millis = start.elapsed().as_millis();
            o.bytes = (known.addr & !1..(known.addr & !1) + known.size).collect();
            return Some(o);
        };
        unproved = Some(why);
    }
    let prepare = |text: &str| -> Option<(Program, usize)> {
        let mut lib = crate::c::parse_text("<library>", text, copts).ok()?;
        // The reference text is the routine's meaning, compiled by no one: no stack protector
        // is part of it (see `Protector`), whatever the program's units were built with.  A
        // routine whose code checks the guard where its fill reached it differs from it there.
        lib.unit_ssp.iter_mut().for_each(|s| *s = Some(0));
        let fid = lib.funcs.iter().position(|f| *f.name == *name && f.body.is_some())?;
        Some((lib, fid))
    };
    let text = crate::library::source(name).expect("a routine with a text");
    let (lib, fid) = prepare(&text)?;
    // Not the whole budget of a function of the program, unless the routine is asked
    // for by name: the routines that can be proved at all are proved with little, and
    // the others (a division routine against the quotient) would take all of any.
    let o = Options {
        only: Vec::new(),
        // Prove the helper for its full domain first, independently of
        // any assumption on external floating-point inputs of the program.
        no_snan: opts.no_snan && !crate::library::WIDEN.contains(&name),
        cache: None,
        jobs: 1,
        dump: 0,
        at: None,
        deadline,
        work_limit: opts.library_work_limit.unwrap_or(if named {
            opts.work_limit
        } else if wide_float {
            opts.work_limit.min(WIDE_FLOAT_WORK)
        } else {
            opts.work_limit.min(LIBRARY_WORK)
        }),
        // An absolute-value routine is checked as constant time with its parameter
        // secret: a constant-time caller may give it secrets (see
        // `ct_hooks::ct_value_routine`), and its claim rests on this one.
        ct_spec: match &opts.ct_spec {
            // A memory routine is checked as constant time with the bytes behind its
            // pointers (and its fill byte) secret: a constant-time caller may give it
            // secrets that way (`ct::mem_policy`), and its claim rests on this one.
            Some(spec) if let Some(policy) = crate::ct::mem_policy(name) => {
                let marks = (0..lib.funcs[fid].ty.params.len())
                    .map(|i| crate::ct::Mark {
                        value: policy.get(i) == Some(&crate::ct::Arg::Value),
                        pointee: policy.get(i) == Some(&crate::ct::Arg::Pointee),
                        ..Default::default()
                    })
                    .collect();
                let need = crate::ct::Need {
                    marks,
                    ..Default::default()
                };
                let need: HashMap<String, crate::ct::Need> = [(name.to_string(), need)].into();
                Some(std::sync::Arc::new(spec.with_callees(&need)))
            }
            Some(spec) if abs_routine(name).is_some() => {
                let need = crate::ct::Need {
                    marks: vec![
                        crate::ct::Mark {
                            value: true,
                            ..Default::default()
                        };
                        lib.funcs[fid].ty.params.len()
                    ],
                    ..Default::default()
                };
                let need: HashMap<String, crate::ct::Need> = [(name.to_string(), need)].into();
                Some(std::sync::Arc::new(spec.with_callees(&need)))
            }
            other => other.clone(),
        },
        ..opts.clone()
    };
    let check = |lib: &Program, fid: usize| {
        let mut lenv = CEnv::new(lib, image);
        lenv.aliasing = aliasing;
        lenv.follow_code = true;
        lenv.set_func(fid as u32, Some(known.addr & !1));
        lenv.callers = crate::c::callers::callers_except(lib, &vec![true; lib.funcs.len()]);
        verify_function(lib, image, &lenv, fid as u32, &o)
    };
    let mut r = check(&lib, fid);
    // (What a mark on the routine itself asks for, beyond what its callers give it.)
    let marked = opts.ct_spec.as_ref().and_then(|spec| spec.marked(name));
    if matches!(r.report.status, Status::Mismatch(_))
        && let Some(restricted) = crate::library::nonsignaling_widen(name)
    {
        let (lib, fid) = prepare(&restricted)?;
        r = check(&lib, fid);
        if r.report.status == Status::Proved {
            r.report.given_no_snan = true;
            r.report.given = Some("for every input except signalling NaNs".into());
        }
    }
    // Not proved against the text (a loop of another shape: words where the text has
    // bytes): the code against the routine's contract, by proof (see `qualify`).
    // This proves only the functional contract. A timing claim the comparison left
    // bounded gets a proof of its own (`timing_by_contract`); any other is kept as it is
    // for callers that gave the routine secrets.
    if divides
        && let Some(why) = unproved.take()
        && !matches!(
            r.report.status,
            Status::Proved | Status::Mismatch(_) | Status::CtViolation(_)
        )
    {
        r.report.status = if why.contains("time limit") {
            Status::Bounded(why)
        } else {
            Status::Inconclusive(format!("not proved to meet its contract: {why}"))
        };
    }
    let work = opts.library_work_limit.unwrap_or(QUALIFY_WORK);
    let mut why = None;
    if !matches!(
        r.report.status,
        Status::Proved | Status::Mismatch(_) | Status::CtViolation(_)
    ) && !divides
    {
        // (A timing proof is the proof of the contract as well: it is not made twice.)
        let timed = timing_by_contract(
            &mut r.report,
            image,
            known.addr,
            &contracts,
            None,
            marked.as_ref(),
            work,
            deadline,
            kept,
        );
        match timed
            .or_else(|| unproved.map(Err))
            .unwrap_or_else(|| qualified(image, known.addr, &contracts, work, deadline, kept))
        {
            Ok(()) => {
                r.report.status = Status::Proved;
                r.report.assumes.clear();
            }
            Err(e) if e.contains("time limit") => r.report.status = Status::Bounded(e),
            Err(e) => why = Some(e),
        }
    }
    // If the proof for every block fails, report the first alignment proved among
    // 2, 4 or 8 bytes (see `qualify::with_align`).  Tried where the proof for every block
    // failed on an access taken misaligned, or where the comparison with the text found a
    // difference (which may be a trap on a misaligned block: `__aeabi_memclr4` storing words).
    // Rust's memmove can exhaust the proof budget on its unaligned paths without
    // any such fault. Try word alignment then: it removes the shifted copies
    // from both directions. The name only chooses which proof to try.
    //
    // Soundness.  The routine is then proved to meet its contract for every argument whose
    // blocks are aligned so, and its report says what it is given (`given_align`); a result
    // that rests on it is PROVED only where every call of it the binary makes is proved to
    // pass blocks aligned so (`unproved_library`, from `note_call_align`).  A difference the
    // comparison found is at blocks that are not (were it at aligned ones, the proof would
    // be wrong), so it is no difference at a call a result rests on.
    let alignments: &[u32] = if matches!(r.report.status, Status::Mismatch(_))
        || why.as_ref().is_some_and(|w| w.contains(qualify::MISALIGNED))
    {
        &[2, 4, 8]
    } else if why.is_some() && matches!(name, "__aeabi_memmove4" | "__aeabi_memmove8") {
        &[4, 8]
    } else {
        &[]
    };
    if !matches!(r.report.status, Status::Proved | Status::CtViolation(_)) && !divides {
        for &align in alignments {
            let Some(given) = (contracts.iter())
                .map(|&c| qualify::with_align(c, align))
                .collect::<Option<Vec<_>>>()
            else {
                break;
            };
            let timed = timing_by_contract(
                &mut r.report,
                image,
                known.addr,
                &given,
                Some(align),
                marked.as_ref(),
                work,
                deadline,
                kept,
            );
            match timed.unwrap_or_else(|| qualified(image, known.addr, &given, work, deadline, kept)) {
                Ok(()) => {
                    r.report.status = Status::Proved;
                    r.report.assumes.clear();
                    // A mismatch outside the aligned contract stopped
                    // the timing check. Its claim stays inconclusive.
                    if let Some(ct) = &mut r.report.constant_time
                        && ct.claim == "inconclusive"
                    {
                        ct.note = "constant time not established for aligned blocks".into();
                    }
                    r.report.given_align = align;
                    r.report.given = Some(format!(
                        "for blocks aligned to {align} bytes: a result resting on it is proved only where its calls pass such blocks"
                    ));
                    break;
                }
                Err(e) if e.contains("time limit") => {
                    // The difference may be outside the aligned contract.
                    r.report.status = Status::Bounded(e);
                    break;
                }
                Err(e) if e.contains(qualify::MISALIGNED) => {}
                Err(_) => break,
            }
        }
    }
    r.cov.clear();
    r.report.library = Some(spec.what);
    r.report.detail = None;
    r.report.millis = start.elapsed().as_millis();
    if spec.kind == crate::library::Kind::Sign
        && let Status::Mismatch(why) = &r.report.status
    {
        r.report.status = Status::Inconclusive(format!(
            "not the reference implementation, and the contract leaves the returned value open ({why})"
        ));
    }
    Some(r)
}

/// A memory routine whose comparison with the text explored only some paths (words where
/// the text has bytes: no induction pairs the loops) has a constant-time claim for those
/// paths only, and one that the comparison found to differ from the text outside the
/// precondition it is then proved under (a word access to a misaligned block) has none.
/// The proof of its code against its contract (`qualify`) covers every path: made
/// recording what the time depends on (`qualify::constant_time`), it establishes the claim
/// for every argument the contract covers.
///
/// Returns `None` where no such proof is asked for: the contracts are still to be proved
/// (`qualified`).  Otherwise the outcome of the proof of the routine against each of
/// `contracts`, which is the one `qualified` would give (the same proof: it is not made
/// twice), whether or not it also established the claim.  An outcome the clock did not cut
/// short is kept in `store`, as `qualified` keeps its own.
///
/// Soundness.  The claim asked of the routine is the one of `ct::mem_policy`: the bytes
/// behind its pointers and its fill value secret, the pointers and the length public.  The
/// proof shows more: the time depends on nothing but the registers of the pointers and of
/// the length, the stack pointer and the return address, whatever memory and every other
/// register hold.  A mark on the routine itself (`marked`) may ask for more, the value of a
/// pointer or of the length secret: the proof says nothing of that, and is not made.  Nor
/// is it where a register the proof takes as public carries what the policy lets be secret.
/// It stands on its own, not on the paths the comparison explored, so it may replace a
/// claim that says less: a bounded one, and, for contracts with an alignment precondition
/// (`aligned`), one the comparison did not establish (it stopped at a difference, which is
/// at blocks the precondition excludes, or gave up).  The claim then holds for the blocks
/// the precondition admits, as the note says, and a caller's claim rests on it only where
/// the caller is proved to pass such blocks (`unproved_library`: a caller that is not is
/// not PROVED, whatever its timing).  A violation found on the explored paths is kept, and
/// so is every claim where the proof finds the time to depend on more (the claim is one
/// about the explored paths, or none, as before).  What the claim says of the routine's
/// effects is the contract's, which callers take from `ct::mem_write`, not from the
/// explored paths.
#[allow(clippy::too_many_arguments)]
fn timing_by_contract(
    r: &mut FuncReport,
    image: &Image,
    addr: u32,
    contracts: &[qualify::Contract],
    aligned: Option<u32>,
    marked: Option<&crate::ct::Need>,
    work: u64,
    deadline: Option<Instant>,
    store: Option<&crate::cache::Qualified>,
) -> Option<Result<(), String>> {
    use crate::ct::Arg;
    let ct = r.constant_time.as_mut()?;
    let policy = crate::ct::mem_policy(&r.name)?;
    if contracts.is_empty() || ct.violation.is_some() {
        return None;
    }
    let public = |i: usize| matches!(policy.get(i), Some(Arg::Pointee | Arg::Length));
    // (Every contract a copy or a fill: the proof is made for no other.)
    if !contracts.iter().all(|&c| {
        let args = qualify::public_args(c);
        !args.is_empty() && args.into_iter().all(public)
    }) || marked.is_some_and(|need| need.marks.iter().enumerate().any(|(i, m)| m.value && public(i)))
    {
        return None;
    }
    // (What follows the note, the runs a claim excludes or what it assumes public, stays.)
    let rest = match ct.claim {
        "bounded" => [
            "constant time on the explored paths only",
            "constant time on the explored loop iterations only",
        ]
        .iter()
        .find_map(|n| ct.note.strip_prefix(n))?,
        "inconclusive"
            if aligned.is_some()
                && matches!(
                    ct.note.as_str(),
                    "constant time not checked: the binary differs from the source" | "constant time not established"
                ) =>
        {
            ""
        }
        _ => return None,
    };
    let note = match aligned {
        Some(align) => format!("constant time for blocks aligned to {align} bytes{rest}"),
        None => format!("constant time{rest}"),
    };
    // (Every contract is proved, as `qualified` proves them, whatever the time of an
    // earlier one depends on.)
    let (proof, clocked) = crate::timing::clocked(|| {
        let mut constant = true;
        for &c in contracts {
            constant &= qualify::constant_time(image, addr, c, work, deadline)?;
        }
        Ok(constant)
    });
    if clocked && proof.is_err() {
        return Some(Err("time limit".into()));
    }
    let outcome = proof.as_ref().map(|_| ()).map_err(String::clone);
    if let Some(c) = store {
        c.put(addr, &contracts, work, &outcome);
    }
    if proof == Ok(true) {
        ct.claim = "proved";
        ct.note = note;
    }
    Some(outcome)
}

fn safe_widening_calls(f: &FuncReport) -> bool {
    f.widen_non_snan
        || !f
            .modulo
            .iter()
            .any(|(name, _)| crate::library::WIDEN.contains(&name.as_str()))
}

/// A result that rests on a routine of the image without source (`library_code`) rests on
/// the meaning its call was given (a quotient, a sum of floating-point values, a copy of
/// memory, a call into the non-secure state): that meaning is the routine's only where its
/// code is PROVED to have it (`library_routine`).  Where it is not (no contract to prove it
/// against, or a proof that did not come through), nothing verified gives the call the
/// meaning the comparison used, and a result PROVED on it is not a proof: it is
/// INCONCLUSIVE, naming the routine.  (A program's function called as a call is different:
/// both sides call the same code, and the comparison assumes nothing of what it does.)
///
/// A routine proved only for blocks aligned to `A` bytes (`FuncReport::given_align`, see
/// `qualify::with_align`) is proved to have the meaning only at a call that passes blocks
/// aligned so: a result that rests on it is PROVED only where every call of it the binary
/// makes on every path is proved to (`FuncReport::call_align`, see `note_call_align`).  At
/// any other call the routine may trap or do anything: what the comparison gave the call
/// is not proved, and the result is INCONCLUSIVE, naming the routine and the alignment.
///
/// So with such a routine's constant-time claim, which is one for blocks aligned so (see
/// `timing_by_contract`): the claim of a function that gives the routine secrets rests on
/// it only where its calls are proved to pass such blocks.  Where they are not, nothing
/// is established of the time the routine takes there, and the function's claim, whatever
/// its own code showed (but a violation), is not established.
fn unproved_library(image: &Image, env: &CEnv, funcs: &mut [FuncReport]) {
    let verdict: HashMap<_, _> = (funcs.iter())
        .map(|f| {
            (
                f.name.clone(),
                (f.status.label(), f.status.detail().contains("time limit")),
            )
        })
        .collect();
    let given: HashMap<String, u32> = (funcs.iter())
        .filter(|f| f.given_align > 1)
        .map(|f| (f.name.clone(), f.given_align))
        .collect();
    let restricted: HashSet<String> = funcs
        .iter()
        .filter(|f| f.given_no_snan)
        .map(|f| f.name.clone())
        .collect();
    for f in funcs.iter_mut() {
        let passed = |name: &str| f.call_align.iter().find(|c| c.0 == name).map_or(1, |c| c.1);
        if let Some(ct) = &mut f.constant_time
            && matches!(ct.claim, "proved" | "bounded")
            && let Some((n, a)) = (ct.rests_on.iter()).filter(|r| r.0 != f.name).find_map(|r| {
                given
                    .get(&r.0)
                    .filter(|&&a| passed(&r.0) < a)
                    .map(|&a| (r.0.clone(), a))
            })
        {
            ct.claim = "inconclusive";
            ct.note = format!(
                "constant time not established: it rests on {n}, constant time for blocks aligned to {a} bytes, which a call here is not proved to pass"
            );
        }
        if !matches!(f.status, Status::Proved) {
            continue;
        }
        let open: Vec<String> = (f.modulo.iter())
            .filter(|m| m.0 != f.name && library_code(image, env, &m.0))
            .filter_map(|m| match verdict.get(&m.0) {
                None => Some(format!("{} (no contract its code is proved against)", m.0)),
                Some(&("PROVED", _)) if restricted.contains(&m.0) && !f.widen_non_snan => Some(format!(
                    "{} (a call may pass a signalling NaN, outside its proved contract)",
                    m.0
                )),
                Some(&("PROVED", _)) => match given.get(&m.0) {
                    Some(&a) if passed(&m.0) < a => Some(format!(
                        "{} (proved only for blocks aligned to {a} bytes, which a call here is not proved to pass)",
                        m.0
                    )),
                    _ => None,
                },
                Some(&(status, clocked)) => {
                    let time = if clocked { ", time limit" } else { "" };
                    Some(format!("{} ({status} against its contract{time})", m.0))
                }
            })
            .collect();
        if !open.is_empty() {
            f.status = Status::Inconclusive(format!(
                "rests on what the run-time routine{} {} do{}, whose code is not proved to do it",
                if open.len() > 1 { "s" } else { "" },
                open.join(", "),
                if open.len() > 1 { "" } else { "es" },
            ));
        }
    }
}

/// Plain implementations of the library functions a program may define itself, as Thumb code
/// for any core: what the C library promises of `memset`, `memmove` and `strlen` for every
/// argument, and of `memcpy` for blocks that do not overlap (copying forwards, or as
/// `memmove` does).
const LIBRARY_REFERENCE: [(&str, &[u16]); 5] = [
    // r3 = 0; while (r3 != n) { d[r3] = c; r3++; } return d;
    ("memset", &[0x2300, 0x4293, 0xd100, 0x4770, 0x54c1, 0x3301, 0xe7f9]),
    // r3 = 0; while (r3 != n) { d[r3] = s[r3]; r3++; } return d;
    (
        "memcpy",
        &[0xb510, 0x2300, 0x4293, 0xd100, 0xbd10, 0x5ccc, 0x54c4, 0x3301, 0xe7f8],
    ),
    // if (d - s >= n) forwards as above; else while (n) { n--; d[n] = s[n]; } return d;
    (
        "memmove",
        &[
            0xb510, 0x1a43, 0x4293, 0xd206, 0x2a00, 0xd100, 0xbd10, 0x3a01, 0x5c8c, 0x5484, 0xe7f8, 0x2300, 0x4293,
            0xd100, 0xbd10, 0x5ccc, 0x54c4, 0x3301, 0xe7f8,
        ],
    ),
    // (`memcpy` may also be a `memmove`.)
    ("memcpy", &[]),
    // r3 = s; while (*r3) r3++; return r3 - s;
    (
        "strlen",
        &[0x0003, 0x781a, 0x2a00, 0xd001, 0x3301, 0xe7fa, 0x1a18, 0x4770],
    ),
];

/// Does the program's own `memcpy`, `memmove`, `memset` or `strlen` do what the C library's does?
///
/// Callers of these names were compiled for the library's meaning (see `CEnv::is_library`),
/// and their calls are compared as the library's.  That is an assumption about the program's
/// definition, which this settles where it can: the definition is verified, like any function
/// against its code, against a plain implementation of the library function.  Proved, the
/// assumption is a fact; a difference found is reported with every result that relied on the
/// function; anything else leaves the assumption standing.  (No difference is claimed for
/// `memcpy`, which may do as it likes with overlapping blocks.)
fn library_contracts(prog: &Program, image: &Image, env: &mut CEnv, opts: &Options) -> Vec<(u32, (bool, Vec<String>))> {
    let fids = library_fids(prog, env);
    let code = library_code_of(env, &fids);
    let outcomes = library_outcomes(prog, image, &code, &fids, env.aliasing, opts, true);
    let kept = fids.iter().copied().zip(outcomes.iter().cloned()).collect();
    record_library(prog, env, &fids, outcomes);
    kept
}

/// Where the image has code of each of `fids`: its address and those of its further copies.
fn library_code_of(env: &CEnv, fids: &[u32]) -> HashMap<u32, Vec<u32>> {
    (fids.iter())
        .map(|&f| {
            let mut at: Vec<u32> = env.func_addr.get(f as usize).copied().flatten().into_iter().collect();
            let mut more: Vec<u32> = (env.copies.iter()).filter(|c| *c.1 == f).map(|c| *c.0).collect();
            more.sort_unstable();
            at.extend(more);
            (f, at)
        })
        .collect()
}

/// Work units for proving that a routine of the image meets a library contract (see
/// `qualify`): bounded in work, not in time, so that the outcome does not depend on the
/// machine's load.  (newlib's `memcpy` for ARMv7-M, 64 bytes an iteration, takes some
/// 410 000.)
const QUALIFY_WORK: u64 = 600_000;

/// The same for a division routine (`euclid`): some hundred cut arrivals, each a handful of
/// small questions.
const DIVIDE_WORK: u64 = 4_000_000;

/// The same for a 64-bit division routine (`div64`), and for each case of the signs of a
/// signed one.  (compiler_builtins' unsigned division, proved, takes some 350 000, its signed
/// division at most 700 000 a case; libgcc's for ARMv8-M Mainline, not proved, went on to
/// 3 000 000 in four and a half minutes, in every image it is linked into.)
const DIVIDE64_WORK: u64 = 1_000_000;

/// Where the outcomes of `qualified` are kept across runs: under the cache directory, for
/// the runs that keep results (see `cache::Qualified`).
fn qualified_store(image: &Image, opts: &Options) -> Option<crate::cache::Qualified> {
    match &opts.cache {
        Some(dir) if opts.dump == 0 && !opts.certify => crate::cache::Qualified::open(dir, image, opts).ok(),
        _ => None,
    }
}

/// Is the routine at `addr` proved to meet each of `contracts` within `work` (see
/// `qualify`)?  `Err` says why not. An outcome the clock did not cut short can be reused.
fn qualified(
    image: &Image,
    addr: u32,
    contracts: &[qualify::Contract],
    work: u64,
    deadline: Option<Instant>,
    store: Option<&crate::cache::Qualified>,
) -> Result<(), String> {
    if contracts.is_empty() {
        return Err("no contract".into());
    }
    if let Some(kept) = store.and_then(|c| c.get(addr, &contracts, work)) {
        return kept;
    }
    let (r, clocked) = crate::timing::clocked(|| {
        contracts
            .iter()
            .try_for_each(|&c| qualify::qualify(image, addr, c, work, deadline))
    });
    if clocked && r.is_err() {
        return Err("time limit".into());
    }
    if let Some(c) = store {
        c.put(addr, &contracts, work, &r);
    }
    r
}

/// Is the code of the program's library function `fid` at every address the image has it
/// (`at`) proved to meet the contract of the library function of its name (see `qualify`)?
///
/// Why that settles what `library_contract` settles.  The callers of the function were
/// compiled for the library's meaning, and their calls are compared as the library's (see
/// `CEnv::is_library`): what the binary's call does is what the code at the address it calls
/// does, and that code is proved here to do what the library's function does for every
/// argument the library's contract covers (a call outside it is undefined in the source as
/// well).  So a caller compared under that meaning does in the binary what the comparison
/// says, whatever the definition's source is.
fn library_qualified(
    prog: &Program,
    image: &Image,
    fid: u32,
    at: &[u32],
    opts: &Options,
    store: Option<&crate::cache::Qualified>,
) -> bool {
    let name = &*prog.funcs[fid as usize].name;
    !at.is_empty()
        && at.iter().all(|&a| {
            let contracts = qualify::contracts_at(image, a, Some(name));
            let work = opts.library_work_limit.unwrap_or(QUALIFY_WORK);
            qualified(image, a, &contracts, work, opts.deadline, store).is_ok()
        })
}

/// The functions `library_contracts` checks.
fn library_fids(prog: &Program, env: &CEnv) -> Vec<u32> {
    (0..prog.funcs.len() as u32)
        .filter(|&f| env.library.get(f as usize).copied().unwrap_or(false))
        .collect()
}

/// The outcome of `library_contract` for each of `fids`.  `permits`: the threads count
/// against the process-wide limit (see `Permit`).
fn library_outcomes(
    prog: &Program,
    image: &Image,
    code: &HashMap<u32, Vec<u32>>,
    fids: &[u32],
    aliasing: crate::c::exec::Aliasing,
    opts: &Options,
    permits: bool,
) -> Vec<(bool, Vec<String>)> {
    // (Of another reading of the program: what the first reading settled of a function it
    // does not change is the same, its source and everything it names being the same.)
    if let Some(known) = &opts.known_library {
        let key = |f: u32| {
            let unit = (prog.func_def_unit.get(f as usize).copied().flatten())
                .or_else(|| prog.func_unit.get(f as usize).copied())
                .unwrap_or(0);
            (prog.funcs[f as usize].name.to_string(), unit)
        };
        let reuse = |f: u32| {
            let k = key(f);
            (!known.changed.contains(&k))
                .then(|| known.outcomes.get(&k).cloned())
                .flatten()
        };
        let rest: Vec<u32> = fids.iter().copied().filter(|&f| reuse(f).is_none()).collect();
        let fresh = Options {
            known_library: None,
            ..opts.clone()
        };
        let mut computed = library_outcomes(prog, image, code, &rest, aliasing, &fresh, permits).into_iter();
        return (fids.iter())
            .map(|&f| reuse(f).unwrap_or_else(|| computed.next().unwrap_or_default()))
            .collect();
    }
    // Each function is compared with the references in a fresh environment of its own,
    // so the functions are independent of each other: they are checked side by side and the
    // outcomes recorded in the order of the functions, as one after the other would.
    // (Kept in the cache, under the same conditions as the results of functions, when there
    // is one: see `cache::Contracts`.)
    let store = match &opts.cache {
        Some(dir) if opts.dump == 0 && !opts.certify && !opts.no_snan && opts.ct_spec.is_none() => {
            crate::cache::Contracts::open(dir, prog, opts).ok()
        }
        _ => None,
    };
    let kept = if fids.is_empty() {
        None
    } else {
        qualified_store(image, opts)
    };
    run_jobs_with(fids, opts.jobs, permits, |fid| {
        // All reference comparisons and fallback checks of every copy
        // belong to the same routine and share its deadline (#149).
        let opts = opts.for_function(Instant::now());
        let opts = opts.as_ref();
        let outcome = match store.as_ref().and_then(|c| c.get(fid, aliasing)) {
            Some(kept) => kept,
            None => {
                let (outcome, clocked) = library_contract(prog, fid, aliasing, opts);
                if let Some(c) = &store
                    && !clocked
                {
                    c.put(fid, aliasing, &outcome);
                }
                outcome
            }
        };
        // Not proved from the source: the code the binary's calls reach, against the contract.
        if !outcome.0
            && library_qualified(
                prog,
                image,
                fid,
                code.get(&fid).map_or(&[], |v| v.as_slice()),
                opts,
                kept.as_ref(),
            )
        {
            return (true, Vec::new());
        }
        outcome
    })
}

/// Record the outcomes of `library_contracts` in the environment.
fn record_library(prog: &Program, env: &mut CEnv, fids: &[u32], outcomes: Vec<(bool, Vec<String>)>) {
    env.library_proved = vec![false; prog.funcs.len()];
    for (&fid, (proved, differs)) in fids.iter().zip(outcomes) {
        if proved {
            env.library_proved[fid as usize] = true;
        } else {
            env.library_differs.extend(differs.into_iter().map(|why| (fid, why)));
        }
    }
}

/// What a result assumes where it relied on signed overflow being undefined in code of a
/// unit whose options are not known (no `-g` record, no `--options`): that the unit was not
/// built with `-fwrapv`, under which the binary must wrap around on those paths.
pub const OVERFLOW_ASSUMPTION: &str = "signed overflow is undefined (no -fwrapv)";

/// What a result whose calls to the program's functions `used` were compared as the library's
/// assumes about them, given the outcome of the library contracts in `env`: nothing if every
/// one was proved to be the library's function.
fn library_assumption<'a>(env: &CEnv, used: impl IntoIterator<Item = &'a u32> + Copy) -> Option<String> {
    let proved = |f: &u32| env.library_proved.get(*f as usize).copied().unwrap_or(false);
    if let Some((_, how)) = (env.library_differs.iter()).find(|d| used.into_iter().any(|f| *f == d.0)) {
        Some(format!(
            "the library's meaning for a function the program defines, though {how}"
        ))
    } else if used.into_iter().any(|f| !proved(f)) {
        Some("the library's meaning for a function the program defines".into())
    } else {
        None
    }
}

/// The assumption a result verified under `Options::defer_library` makes about the program's
/// library functions, now that the library contracts are settled in `env`: put where
/// `verify_attempt` would have put it.
fn settle_library(r: &mut FuncReport, env: &CEnv) {
    if let Some((at, used)) = r.library_pending.take()
        && let Some(what) = library_assumption(env, &used)
    {
        unsettled_library(r, what.clone());
        // (In the place `verify_attempt` would have put it.)
        if let Some(i) = r.assumes.iter().rposition(|a| *a == what) {
            let a = r.assumes.remove(i);
            r.assumes.insert(at.min(r.assumes.len()), a);
        }
    }
}

/// A result whose calls were compared as those of the library function of the name, where
/// the program's own definition was not proved to be that function (`what`, from
/// `library_assumption`): the result rests on a meaning no code was verified to have, which
/// it names; it is not established.
fn unsettled_library(r: &mut FuncReport, what: String) {
    if matches!(r.status, Status::Proved | Status::Bounded(_)) {
        r.status = Status::Inconclusive(format!("rests on {what}"));
    }
    r.assumes.push(what);
}

/// Whether the program's function `fid` is proved to be one of the library's reference
/// routines of its name, and if not, how it differs from them; and whether a time limit
/// struck (the outcome then depends on the clock).
fn library_contract(
    prog: &Program,
    fid: u32,
    aliasing: crate::c::exec::Aliasing,
    opts: &Options,
) -> ((bool, Vec<String>), bool) {
    let mut differs = Vec::new();
    let mut clocked = false;
    let name = &*prog.funcs[fid as usize].name;
    for (i, (which, code)) in LIBRARY_REFERENCE.iter().enumerate() {
        if *which != name {
            continue;
        }
        let code = if code.is_empty() { LIBRARY_REFERENCE[2].1 } else { code };
        const AT: u32 = 0x0800_0000;
        let reference = Image {
            segments: vec![crate::image::Segment {
                name: ".text".into(),
                addr: AT,
                data: code.iter().flat_map(|h| h.to_le_bytes()).collect(),
                writable: false,
                exec: true,
                load_addr: None,
            }],
            symbols: vec![crate::image::Symbol {
                name: name.to_string(),
                addr: AT,
                size: 2 * code.len() as u32,
                kind: SymKind::Func,
                global: true,
                file: None,
            }],
            ..Default::default()
        };
        let mut renv = CEnv::new(prog, &reference);
        renv.aliasing = aliasing;
        if renv.func_addr[fid as usize] != Some(AT) {
            continue;
        }
        let o = Options {
            only: Vec::new(),
            cache: None,
            jobs: 1,
            dump: 0,
            // (Bounded in work, not in time, so that the outcome does not depend on the
            // machine's load: see `TRIAL_WORK`.)
            work_limit: opts.library_work_limit.unwrap_or(opts.work_limit.min(2 * TRIAL_WORK)),
            ..opts.clone()
        };
        let r = verify_function(prog, &reference, &renv, fid, &o).report;
        clocked |= r.status.detail().contains("time limit");
        match r.status {
            Status::Proved if r.assumes.is_empty() => return ((true, Vec::new()), clocked),
            Status::Mismatch(why) if name != "memcpy" && !LIBRARY_REFERENCE[i].1.is_empty() => {
                differs.push(format!("the program's {name} differs from the library's ({why})"));
            }
            _ => {}
        }
    }
    ((false, differs), clocked)
}

/// A function GCC kept only as a clone with another interface (`f.isra.0`: a parameter
/// dropped or replaced by what it points to; `f.constprop.0`: a parameter that is the same
/// constant at every call removed) is verified against that clone.
///
/// What is claimed.  Callers do not rely on it: a caller of a clone follows the clone's
/// code as part of its own (see `classify`), so the proof of the clone only vouches for the
/// clone's own instructions, and the claim is "this code is the source function, entered
/// with the remaining arguments in the registers the calling convention gives them, for
/// any value of the parameter that is not passed" (any value its callers pass, when the
/// source shows them all: `c::callers`).  The interface is not recorded in the image, so
/// the candidates are tried: every parameter passed, or one not passed.  A wrong candidate
/// makes a different claim, which is false and found false unless the source does not
/// depend on the difference.  A clone whose interface is none of these stays what it was:
/// code followed from its callers.
///
/// Only for a function that cannot be entered from outside its translation unit, with one
/// definition of that name and one clone of it in the image; not for the pieces of a
/// function (`.part`, `.cold`), which are not functions.
fn bind_clones(prog: &Program, image: &Image, env: &mut CEnv) {
    for (fid, f) in prog.funcs.iter().enumerate() {
        if f.body.is_none()
            || env.func_addr[fid].is_some()
            || !env.callers.private.get(fid).copied().unwrap_or(false)
            || f.variadic_def
            || !f.asm_blocks.is_empty()
            || prog
                .funcs
                .iter()
                .filter(|g| g.body.is_some() && g.name == f.name)
                .count()
                != 1
        {
            continue;
        }
        let mut clones = image.symbols.iter().filter(|s| {
            s.kind == SymKind::Func
                && s.size > 0
                && s.name.strip_prefix(&*f.name).is_some_and(|rest| {
                    let mut parts = rest.split('.');
                    parts.next() == Some("")
                        && rest.len() > 1
                        && parts.all(|p| p == "isra" || p == "constprop" || p.bytes().all(|b| b.is_ascii_digit()))
                })
        });
        let (Some(c), None) = (clones.next(), clones.next()) else {
            continue;
        };
        if env.addr_to_func.contains_key(&c.addr) {
            continue;
        }
        env.func_addr[fid] = Some(c.addr);
        env.clones.insert(fid as u32, c.name.clone());
    }
}

/// When the interface trials of `clones` clones must be over, under a run deadline at `end`:
/// they run before the queue of the `functions` functions, on the same `jobs` threads, and
/// get the share of the time left that their turns on those threads are of all the turns.
/// What they leave unused goes to the functions.
fn clone_trial_deadline(now: Instant, end: Instant, clones: usize, functions: usize, jobs: usize) -> Instant {
    let turns = |n: usize| n.div_ceil(jobs.max(1)) as u32;
    let remaining = end.saturating_duration_since(now);
    end.min(now + remaining * turns(clones) / (turns(clones) + turns(functions)).max(1))
}

/// Verify a function against its clone (`bind_clones`): the first interface under which
/// the code is the function.
fn verify_clone(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    // (Which interface is kept depends on how the trials ended: one a deadline decided
    // makes the choice depend on the clock.)
    let budget = opts.for_function(Instant::now());
    clock_labelled(|| verify_clone_trials(prog, image, env, fid, &budget))
}

/// The interfaces a clone of `fid` is tried under, in the order of preference: every
/// parameter passed, or one not passed (`Options::dropped`), the last parameter first.
fn clone_interfaces(prog: &Program, fid: u32) -> Vec<Option<u32>> {
    let f = &prog.funcs[fid as usize];
    let n = f.ty.params.len() as u32;
    let scalar = |d: u32| {
        let ty = f.ty.params[d as usize];
        prog.size_of(ty).unwrap_or(8) <= 4 && prog.is_scalar(ty)
    };
    std::iter::once(None)
        .chain((0..n).rev().filter(|&d| scalar(d)).map(Some))
        .collect()
}

/// Whether the code is the function under the interface this outcome was reached with.
fn clone_fits(o: &FuncOutcome) -> bool {
    match o.report.status {
        Status::Proved => true,
        Status::Bounded(_) => o.report.paths > 0,
        _ => false,
    }
}

/// How the trial of one interface of a clone ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Trial {
    /// The code is the function under this interface.
    Fits,
    /// It is not, or the work allowed did not show it.
    Fails,
    /// The clock decided, or left no time to start.
    Open,
}

/// The clones (`bound`, see `bind_clones`) that are the function under no interface:
/// `true` for each one that stays code its callers follow, with no verdict of its own.
///
/// A trial is a short attempt (`TRIAL_WORK`) at one interface of one clone.  The trials do
/// not depend on one another: each is made with every clone of `bound` still bound, and a
/// clone is kept if any of its interfaces fits.  So they run on the worker threads
/// (`clone_trials`), and the answer is the same on any number of threads.
///
/// `end`: under a run deadline, when the trials must be over.  A clone whose trials the
/// clock cut short, or that were not started in time, is not ruled out: it is kept, and
/// gets a normal attempt in the main queue, whose result says what was found (#149).
fn rejected_clones(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    bound: &[u32],
    trial: &Options,
    end: Option<Instant>,
) -> Vec<bool> {
    let interfaces: Vec<Vec<Option<u32>>> = bound.iter().map(|&f| clone_interfaces(prog, f)).collect();
    let trial = Options {
        deadline: end.or(trial.deadline),
        ..trial.clone()
    };
    let found = clone_trials(&interfaces, trial.jobs, |i, dropped| {
        if end.is_some() && run_deadline_reached(&trial) {
            return Trial::Open;
        }
        let one = Options {
            dropped,
            ..trial.clone()
        };
        let (o, clocked) = crate::timing::clocked(|| verify_function(prog, image, env, bound[i], &one));
        match clone_fits(&o) {
            true => Trial::Fits,
            false if clocked => Trial::Open,
            false => Trial::Fails,
        }
    });
    (found.iter())
        .map(|&t| t == Trial::Fails || (t == Trial::Open && end.is_none()))
        .collect()
}

/// Try the interfaces of each clone (`interfaces[i]`, the first one being every parameter
/// passed) on `jobs` threads: `Fits` if one fits, else `Open` if the clock decided one,
/// else `Fails`.  What is found does not depend on the threads or on the order: a trial is
/// only left out where another interface of its clone fits already.
fn clone_trials(
    interfaces: &[Vec<Option<u32>>],
    jobs: usize,
    attempt: impl Fn(usize, Option<u32>) -> Trial + Sync,
) -> Vec<Trial> {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    let flags = || -> Vec<AtomicBool> { interfaces.iter().map(|_| AtomicBool::new(false)).collect() };
    let (fits, open) = (flags(), flags());
    let run = |items: &[(usize, Option<u32>)]| {
        run_jobs_with_state(
            items,
            jobs,
            true,
            || (),
            |_, &(i, dropped)| {
                if fits[i].load(Relaxed) {
                    return;
                }
                match attempt(i, dropped) {
                    Trial::Fits => fits[i].store(true, Relaxed),
                    Trial::Open => open[i].store(true, Relaxed),
                    Trial::Fails => {}
                }
            },
        );
    };
    // Every parameter passed, which most clones fit, before anything else is started: a
    // trial that has begun is not stopped when another interface of its clone fits.
    let whole: Vec<(usize, Option<u32>)> = (interfaces.iter().enumerate())
        .filter_map(|(i, c)| Some((i, *c.first()?)))
        .collect();
    run(&whole);
    let others: Vec<(usize, Option<u32>)> = (interfaces.iter().enumerate())
        .filter(|(i, _)| !fits[*i].load(Relaxed))
        .flat_map(|(i, c)| c.iter().skip(1).map(move |&d| (i, d)))
        .collect();
    run(&others);
    (fits.iter().zip(&open))
        .map(|(fits, open)| match (fits.load(Relaxed), open.load(Relaxed)) {
            (true, _) => Trial::Fits,
            (false, true) => Trial::Open,
            (false, false) => Trial::Fails,
        })
        .collect()
}

fn verify_clone_trials(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    let f = &prog.funcs[fid as usize];
    let mut first = None;
    for dropped in clone_interfaces(prog, fid) {
        let trial = Options {
            dropped,
            ..opts.clone()
        };
        let mut o = verify_function(prog, image, env, fid, &trial);
        if clone_fits(&o) {
            let how = match dropped {
                Some(d) => format!(
                    "as {}, which is not passed {}",
                    env.clones[&fid],
                    f.locals
                        .get(d as usize)
                        .map_or_else(|| format!("argument {}", d + 1), |l| l.name.to_string())
                ),
                None => format!("as {}", env.clones[&fid]),
            };
            o.report.given = Some(match o.report.given.take() {
                Some(g) => format!("{how}; {g}"),
                None => how,
            });
            return o;
        }
        first.get_or_insert(o);
    }
    let mut o = first.expect("one candidate at least");
    // (Under no interface tried: nothing is known about this code but that callers reach it.)
    o.report.status = Status::Unsupported(format!(
        "the binary has this function as {}, a clone whose interface could not be determined",
        env.clones[&fid]
    ));
    o
}

/// Internal-linkage functions that several symbols of the image could be (the same static name
/// in several translation units, and no record of which file a symbol comes from): try each
/// candidate and keep the assignment under which the code proves to be the function.
///
/// # One name, several addresses
///
/// A source function may also be in the image more than once under its own name, so that no
/// single address is "the" function: the source's `foo(); bar(); foo();` is `bl A; bl bar;
/// bl B`.  Nothing is chosen.  One candidate becomes the function's address (`func_addr`), the
/// others its copies (`CEnv::copies`), and:
///
/// * each address is verified against the source on its own, with its own verdict;
/// * a call of the binary to any of them is, where calls are compared as calls, the event
///   the source's call to the function is (`classify`), and the caller records which
///   address the call went to (`Job::used`, `Job::used_at`): its proof rests on the verdicts
///   of exactly those, like on any callee compared as a call (`modulo`).  This is the usual
///   modular argument: "the caller does what the source does if the code its calls reach
///   does what `foo` does", with the premise discharged per address;
/// * where calls are followed instead, the code at the address the binary calls is
///   executed against the source's body, which needs no premise at all;
/// * a function fitted to its callers (`c::callers`) is fitted to the callers of the
///   *source* function, a superset of the callers of each copy.
///
/// A candidate the trial refutes is not a copy: nothing is claimed about it, and a call to
/// it is always followed.  The value of a pointer to the function is the first address on the
/// source's side; a binary that holds another copy's address there is not proved equal
/// (`prove_eq` reports it as unsupported).
///
/// Return the remaining possible addresses for initialised pointers. The
/// pairing used to verify bodies need not establish pointer identity.
fn resolve_ambiguous(prog: &Program, image: &Image, env: &mut CEnv, opts: &Options) -> HashMap<u32, Vec<u32>> {
    let pending = std::mem::take(&mut env.ambiguous);
    if pending.is_empty() {
        return HashMap::new();
    }
    // (The library contracts are not settled yet: what a trial rests on of them is the
    // result's to state, not the trial's to judge.)
    let trial = Options {
        only: Vec::new(),
        work_limit: opts.work_limit.min(TRIAL_WORK),
        defer_library: true,
        ..opts.clone()
    };
    let unique = |fid: u32| {
        let name = &prog.funcs[fid as usize].name;
        prog.funcs
            .iter()
            .filter(|g| g.body.is_some() && g.name == *name)
            .count()
            == 1
    };
    // Per function: the candidates the short trial finds to be the function, and those it
    // leaves undecided (a function too large for the trial, or one the model cannot execute).
    let check = |env: &mut CEnv, (fid, cands): &(u32, Vec<u32>)| {
        let (mut ok, mut open) = (Vec::new(), Vec::new());
        let f = &prog.funcs[*fid as usize];
        // A single assembly definition names every exact copy. A changed
        // instruction must get a verdict too, as with a standalone .s file.
        let all_asm = f.asm.is_some() && unique(*fid);
        for &a in cands {
            if all_asm
                && image
                    .symbols
                    .iter()
                    .any(|s| s.kind == SymKind::Func && s.addr == a && s.name == *f.name)
            {
                open.push(a);
                continue;
            }
            let o = if let Some(text) = &f.asm {
                assembly_body(image, &f.name, a, text)
            } else {
                env.func_addr[*fid as usize] = Some(a);
                verify_function(prog, image, env, *fid, &trial)
            };
            match o.report.status {
                Status::Proved => ok.push(a),
                Status::Bounded(_) if o.report.paths > 0 => ok.push(a),
                Status::Mismatch(_) => {}
                _ => open.push(a),
            }
        }
        env.func_addr[*fid as usize] = None;
        (*fid, ok, open)
    };
    // set_func removed preset bindings from pending. The trials change only
    // their own slot and restore it before the next group. Give each worker
    // a private environment and collect groups in input order so ties in
    // the stable sort keep the same priority. Under a shared deadline, keep
    // the serial order that decides which trials have time to run.
    let mut fits = if pending.len() == 1 || opts.jobs == 1 || opts.deadline.is_some() {
        pending.iter().map(|group| check(env, group)).collect()
    } else {
        run_jobs_with_state(&pending, opts.jobs, true, || env.clone(), check)
    };
    // Most constrained first; identical bodies may fit several symbols, any pairing will do.
    fits.sort_by_key(|f| (f.1.len(), f.2.len()));
    let mut taken: HashSet<u32> = HashSet::new();
    for (fid, ok, _) in &fits {
        if let Some(&a) = ok.iter().find(|a| !taken.contains(a)) {
            taken.insert(a);
            env.bind_func(*fid, a);
        }
    }
    // The only function of its name, with candidates the trial could not decide: one of
    // them is where the function is verified in full, rather than nowhere.
    for (fid, _, open) in &fits {
        if env.func_addr[*fid as usize].is_none()
            && unique(*fid)
            && let Some(&a) = open.iter().find(|a| !taken.contains(a))
        {
            taken.insert(a);
            env.bind_func(*fid, a);
        }
    }
    // The other symbols of that name: the image has the function's code more than once (a
    // copy per translation unit, a symbol table that calls several addresses by the one
    // name).  Each such address is verified against the source on its own (`verify_with`,
    // listed as `name @ address`), and a call the binary makes to any of them is the call
    // the source makes to the function: the proof of the caller then rests on the verdict
    // of the copy its call reaches, as it rests on the verdict of any callee compared as a
    // call.  An address the trial found *not* to be the function (a clone specialised for
    // some callers, or wrong code) is no copy: it has no verdict of its own, calls to it
    // are followed, and the callers are what they are with that code.
    for (fid, ok, open) in &fits {
        if env.func_addr[*fid as usize].is_none() {
            continue;
        }
        for &a in ok.iter().chain(open.iter().filter(|_| unique(*fid))) {
            if taken.insert(a) {
                env.copies.insert(a, *fid);
            }
        }
    }
    // The same address can fit several definitions even when no definition
    // has a second copy. Keep undecided candidates, too. The absence of a
    // counterexample in a short trial does not establish ownership (#168).
    let mut seen = HashSet::new();
    let mut shared = HashSet::new();
    for (_, ok, open) in &fits {
        for &addr in ok.iter().chain(open) {
            if !seen.insert(addr) {
                shared.insert(addr);
            }
        }
    }
    let mut unresolved = HashMap::new();
    for (fid, mut ok, open) in fits {
        if open.is_empty() && matches!(ok.as_slice(), [a] if !shared.contains(a)) {
            continue;
        }
        ok.extend(open);
        if !ok.is_empty() {
            unresolved.insert(fid, ok);
        }
    }
    unresolved
}

/// Do the `size` bytes at `a` and at `b` hold the same instructions: equal bytes, except that
/// a `bl` or `b.w` goes to the same place (the same absolute address outside the code, the
/// same offset inside it)?  A literal load must stay inside the code compared.
fn same_code(image: &Image, a: u32, b: u32, size: u32) -> bool {
    let (Some(x), Some(y)) = (image.read(a, size), image.read(b, size)) else {
        return false;
    };
    if size < 2 {
        return false;
    }
    // (What a load relative to the pc reads depends on the alignment of the instruction.)
    let aligned = (a ^ b) & 3 == 0;
    let hw = |d: &[u8], i: usize| d.get(i..i + 2).map(|h| u16::from_le_bytes([h[0], h[1]]) as u32);
    let target = |h1: u32, h2: u32, at: u32| {
        let (sbit, j1, j2) = (h1 >> 10 & 1, h2 >> 13 & 1, h2 >> 11 & 1);
        let (i1, i2) = (1 - (j1 ^ sbit), 1 - (j2 ^ sbit));
        let imm = sbit << 24 | i1 << 23 | i2 << 22 | (h1 & 0x3ff) << 12 | (h2 & 0x7ff) << 1;
        at.wrapping_add(4).wrapping_add(((imm << 7) as i32 >> 7) as u32)
    };
    let mut i = 0usize;
    while i + 2 <= size as usize {
        let (Some(h1), Some(g1)) = (hw(x, i), hw(y, i)) else {
            return false;
        };
        if h1 >> 11 < 0x1d {
            // (`ldr rX, [pc, #n]`: the literal must be part of what is compared.)
            if h1 & 0xf800 == 0x4800 || h1 & 0xf800 == 0xa000 {
                let lit = ((i as u32 + 4) & !3) + (h1 & 0xff) * 4;
                if !aligned || lit + 4 > size {
                    return false;
                }
            }
            if h1 != g1 {
                return false;
            }
            i += 2;
            continue;
        }
        let (Some(h2), Some(g2)) = (hw(x, i + 2), hw(y, i + 2)) else {
            return false;
        };
        if h1 & 0xf800 == 0xf000 && h2 & 0x9000 == 0x9000 && g1 & 0xf800 == 0xf000 && g2 & 0x9000 == 0x9000 {
            let (ta, tb) = (target(h1, h2, a + i as u32), target(g1, g2, b + i as u32));
            let inside = |t: u32, base: u32| t >= base && t < base + size;
            let same = if inside(ta, a) || inside(tb, b) {
                ta.wrapping_sub(a) == tb.wrapping_sub(b)
            } else {
                ta == tb
            };
            if !same || (h2 ^ g2) & 0x5000 != 0 {
                return false;
            }
        } else if (h1, h2) != (g1, g2) || h1 & 0xff7f == 0xf85f || h1 & 0xfbff == 0xf20f || h1 & 0xfbff == 0xf2af {
            // (Anything else is the same bytes; a literal load or address relative to
            // the pc in a wide encoding is not followed: not the same.)
            return false;
        }
        i += 4;
    }
    true
}

/// Names the symbol table gives to several addresses where the source defines no function
/// of that name (`CEnv::one_name`).
///
/// A call the source makes to `f` and a call the binary makes to an address named `f` are
/// compared by that name.  With several addresses under the name, that takes them for one
/// function.  Where they hold the same instructions they are; otherwise the names are the
/// only evidence, and every result that compares a call under the name says so.
fn several_addresses(prog: &Program, image: &Image, env: &mut CEnv, uncertain: &mut HashMap<u32, Vec<u32>>) {
    let mut by_name: BTreeMap<&str, Vec<(u32, u32)>> = BTreeMap::new();
    for s in image.symbols.iter().filter(|s| s.kind == SymKind::Func) {
        let at = by_name.entry(s.name.as_str()).or_default();
        if !at.iter().any(|x| x.0 == s.addr) {
            at.push((s.addr, s.size));
        }
    }
    for (name, at) in by_name {
        if at.len() < 2 || prog.funcs.iter().any(|f| f.body.is_some() && *f.name == *name) {
            continue;
        }
        // Even identical instructions have distinct pointer values.
        // Without a definition there is no body to try at each address.
        for (i, f) in prog.funcs.iter().enumerate() {
            if *f.name == *name {
                uncertain.insert(i as u32, at.iter().map(|x| x.0).collect());
            }
        }
        env.several.extend(at.iter().map(|x| (x.0, name.to_string())));
        let (a, size) = at[0];
        if !at[1..]
            .iter()
            .all(|&(b, sz)| sz == size && same_code(image, a, b, size))
        {
            env.one_name.insert(name.to_string(), at.len() as u32);
        }
    }
}

/// Terms are built and walked recursively. Reserve more stack for the CLI
/// driver, which also parses the input, than for each worker in a full pool.
const MAIN_STACK: usize = 64 << 20;
const WORKER_STACK: usize = 32 << 20;

fn verification_stack(minimum: usize, configured: Option<&str>) -> usize {
    configured.and_then(|s| s.parse().ok()).unwrap_or(0).max(minimum)
}

fn verification_thread(name: String, minimum: usize) -> std::thread::Builder {
    // An explicit stack size overrides the standard library's RUST_MIN_STACK.
    let configured = std::env::var("RUST_MIN_STACK").ok();
    std::thread::Builder::new()
        .name(name)
        .stack_size(verification_stack(minimum, configured.as_deref()))
}

/// Create the main verification thread builder used by the CLI.
pub fn main_thread() -> std::thread::Builder {
    verification_thread("cverif-main".into(), MAIN_STACK)
}

/// Process-wide limit on functions being verified at once, so that several `verify` calls
/// running concurrently (as in the test suite) share the CPUs instead of each starting one
/// thread per CPU.
struct Permit;

static RUNNING: std::sync::Mutex<usize> = std::sync::Mutex::new(0);
static FREED: std::sync::Condvar = std::sync::Condvar::new();

impl Permit {
    fn acquire(cap: usize) -> Permit {
        let mut n = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        while *n >= cap {
            n = FREED.wait(n).unwrap_or_else(|e| e.into_inner());
        }
        *n += 1;
        Permit
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        FREED.notify_one();
    }
}

/// Run `work` on every item, on up to `jobs` threads (0 = one per CPU), and return the results
/// in the order of the items.  Each call is independent: it builds its own term store and
/// solver and only reads the shared program and image.
pub(crate) fn run_jobs<R: Send>(items: &[u32], jobs: usize, work: impl Fn(u32) -> R + Sync) -> Vec<R> {
    run_jobs_with(items, jobs, true, work)
}

/// [`run_jobs`], with each call holding a `Permit` while it runs if `permits` is set.
fn run_jobs_with<R: Send>(items: &[u32], jobs: usize, permits: bool, work: impl Fn(u32) -> R + Sync) -> Vec<R> {
    run_jobs_with_state(items, jobs, permits, || (), |_, &item| work(item))
}

/// A worker that needs private scratch space can reuse it for all its jobs.
/// Initialize it only once the worker has an item and permission to start.
fn run_jobs_with_state<I: Sync, S, R: Send>(
    items: &[I],
    jobs: usize,
    permits: bool,
    init: impl Fn() -> S + Sync,
    work: impl Fn(&mut S, &I) -> R + Sync,
) -> Vec<R> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
    let jobs = match jobs {
        0 => cpus,
        n => n,
    }
    .min(items.len().max(1));
    let cap = jobs.max(cpus);
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<R>>> = Mutex::new(items.iter().map(|_| None).collect());
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..jobs)
            .map(|i| {
                verification_thread(format!("cverif-worker-{}", i + 1), WORKER_STACK)
                    .spawn_scoped(s, || {
                        let mut state = None;
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            let Some(item) = items.get(i) else { break };
                            let permit = permits.then(|| Permit::acquire(cap));
                            let job = start_job();
                            let r = work(state.get_or_insert_with(&init), item);
                            drop(job);
                            drop(permit);
                            results.lock().unwrap()[i] = Some(r);
                        }
                    })
                    .expect("spawn verification thread")
            })
            .collect();
        for h in handles {
            if let Err(e) = h.join() {
                std::panic::resume_unwind(e);
            }
        }
    });
    results
        .into_inner()
        .unwrap()
        .into_iter()
        .map(|r| r.expect("every item was processed"))
        .collect()
}

/// The order in which a queue starts `items` (positions in `items`), given what
/// each is expected to cost.  Without a run deadline the longest go first, so that
/// the threads finish together.  With one (`cheap_first`) the cheapest go first:
/// what the deadline cuts is then the most expensive work, and what the cheap
/// functions leave of their share of the time goes to the expensive ones.
/// Functions of the same cost keep their order.
fn schedule(items: &[u32], cheap_first: bool, size: impl Fn(u32) -> u64) -> Vec<u32> {
    let mut order: Vec<u32> = (0..items.len() as u32).collect();
    if cheap_first {
        order.sort_by_key(|&i| size(items[i as usize]));
    } else {
        order.sort_by_key(|&i| std::cmp::Reverse(size(items[i as usize])));
    }
    order
}

/// Put runtime proofs at the front of the same queue, shortest code
/// first. A worker can start the next application job as soon as
/// these checks have started, without waiting for them all to finish.
/// Keep source outcomes in their original order.
fn run_scheduled<R: Send>(
    items: &[u32],
    jobs: usize,
    cheap_first: bool,
    size: impl Fn(u32) -> u64,
    work: impl Fn(u32) -> R + Sync,
    first: &[LibraryJob],
    runtime: impl Fn(LibraryJob) -> Option<R> + Sync,
) -> (Vec<R>, HashMap<LibraryJob, Option<R>>) {
    let order = schedule(items, cheap_first, size);
    let queue: Vec<u32> = (0..(first.len() + items.len()) as u32).collect();
    let mut outs = run_jobs(&queue, jobs, |i| {
        let i = i as usize;
        if let Some(&job) = first.get(i) {
            runtime(job)
        } else {
            Some(work(items[order[i - first.len()] as usize]))
        }
    });
    let early = first.iter().copied().zip(outs.drain(..first.len())).collect();
    let mut slots: Vec<_> = items.iter().map(|_| None).collect();
    for (i, o) in order.into_iter().zip(outs) {
        slots[i as usize] = o;
    }
    (
        slots.into_iter().map(|o| o.expect("every item was run")).collect(),
        early,
    )
}

/// Size in bytes of the code the function `fid` is bound to (0 if none).
fn code_size(image: &Image, env: &CEnv, fid: u32) -> u32 {
    (env.func_addr[fid as usize])
        .and_then(|a| image.func_at(a))
        .map_or(0, |s| s.size)
}

/// Where source functions and objects are in the image, decided outside the symbol table
/// (by discovery): (index in `Program::funcs` / `Program::globals`, address).
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Preset {
    pub funcs: Vec<(u32, u32)>,
    pub globals: Vec<(u32, u32)>,
}

/// One equivalence proof of source function `fid` against the code `env` places it at, for
/// discovery to try candidates with: the status and the number of paths proved.
///
/// With `env.callable` set, calls to those functions are compared as calls; the third value
/// names the callees the result rests on.  The last is the effort the trial took (see
/// [`effort`]): discovery bounds a search by it, so that what it finds does not depend on time.
pub(crate) fn trial(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    fid: u32,
    opts: &Options,
) -> (Status, usize, Vec<String>, u64) {
    let s0 = LOG_SCANS.with(|c| c.get());
    let o = in_trial(|| verify_function(prog, image, env, fid, opts));
    let scans = LOG_SCANS.with(|c| c.get()) - s0;
    let modulo = o.report.modulo.into_iter().map(|m| m.0).collect();
    (o.report.status, o.report.paths, modulo, effort(o.report.work, scans))
}

/// The effort of a trial: its work units, and a unit per thousand entries of the memory logs
/// it looked at (start-up code that clears or copies memory word by word walks logs that grow
/// at every store, and builds few terms doing so).
fn effort(work: u64, scans: u64) -> u64 {
    work + scans / 1000
}

thread_local! {
    /// Memory-log entries scanned by the functions verified on this thread (see
    /// `Ctx::log_scans`): with work units, the effort of a discovery trial.
    static LOG_SCANS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

thread_local! {
    /// Set during a trial of a source function at an address of the binary (discovery).
    static TRIAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` as a trial (see `TRIAL`).
fn in_trial<V>(f: impl FnOnce() -> V) -> V {
    /// (Whichever way `f` is left: see `ThreadState`.)
    struct Was(bool);
    impl Drop for Was {
        fn drop(&mut self) {
            TRIAL.with(|t| t.set(self.0));
        }
    }
    let _was = Was(TRIAL.with(|t| t.replace(true)));
    f()
}

/// Is a discovery trial under way?  A source function is then tried at addresses that may be
/// another function's: the loops of the functions it calls are not cut there (followed into
/// `main`, a start-up routine whose copy loops do nothing in the image's initial state is
/// `main`'s code, which names nothing).
pub(super) fn trying() -> bool {
    TRIAL.with(|t| t.get())
}

thread_local! {
    /// Set during [`trial_unifying`]: the functions of the source that the proof under way
    /// took the unnamed functions of the binary for, by name.
    static UNIFIED: std::cell::RefCell<Option<BTreeMap<String, u32>>> = const { std::cell::RefCell::new(None) };
}

/// [`trial`] for an image in which most functions have no name yet.  A call of the binary to
/// an unnamed function is taken for the call the source makes at that point, if that is a
/// call to a function that has no address yet, and compared as such (same arguments, same
/// memory); the pairs this assumes come back with the result.  The proof then says: the code
/// is the source function *if* those functions are what the proof took them for.
pub(crate) fn trial_unifying(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    fid: u32,
    opts: &Options,
) -> (Status, usize, Vec<String>, Vec<(String, u32)>, u64) {
    /// (No unnamed function is taken for one of the source once this is left, whichever
    /// way: see `ThreadState`.)
    struct Unifying;
    impl Drop for Unifying {
        fn drop(&mut self) {
            UNIFIED.with(|u| u.borrow_mut().take());
        }
    }
    UNIFIED.with(|u| *u.borrow_mut() = Some(BTreeMap::new()));
    let unifying = Unifying;
    let s0 = LOG_SCANS.with(|c| c.get());
    let o = in_trial(|| verify_function(prog, image, env, fid, opts));
    let scans = LOG_SCANS.with(|c| c.get()) - s0;
    let bound = UNIFIED.with(|u| u.borrow_mut().take()).unwrap_or_default();
    drop(unifying);
    let modulo = o.report.modulo.into_iter().map(|m| m.0).collect();
    (
        o.report.status,
        o.report.paths,
        modulo,
        bound.into_iter().collect(),
        effort(o.report.work, scans),
    )
}

/// The name a call of the binary to the unnamed function `wild` (`?address`) goes by: that of
/// the function the source calls at this point, where the two can be the same function.
fn unify_call(job: &Job, wild: &str, ev: Option<&Event>) -> R<String> {
    let addr = u32::from_str_radix(&wild[1..], 16).unwrap_or(0);
    let fail = || {
        Err(Stop::Mismatch(
            format!(
                "binary calls the unnamed function at {addr:#x} where the source does not call a function that has no address yet"
            ),
            None,
        ))
    };
    let Some(ev) = ev.filter(|ev| ev.asm.is_none() && ev.name != INDIRECT && ev.name != NONSECURE) else {
        return fail();
    };
    let mut named = job
        .prog
        .funcs
        .iter()
        .enumerate()
        .filter(|(_, f)| *f.name == *ev.name)
        .peekable();
    if named.peek().is_none() || named.any(|(i, _)| job.env.func_addr[i].is_some()) {
        return fail();
    }
    let ok = UNIFIED.with(|u| {
        let mut u = u.borrow_mut();
        let Some(map) = u.as_mut() else { return false };
        match map.get(&ev.name) {
            Some(a) => *a == addr,
            None if map.values().any(|a| *a == addr) => false,
            None => {
                map.insert(ev.name.clone(), addr);
                true
            }
        }
    });
    if ok { Ok(ev.name.clone()) } else { fail() }
}

/// The image with the objects whose contents may change taken out of its read-only memory.
///
/// Memory the image marks read-only holds its bytes for every proof (they are what the
/// program finds there).  That is right for code, for objects defined `const` and for the
/// compiler's own constants, but not for an object that a raw image, whose segments say
/// nothing of sections, places among them while the source declares it without `const` (or
/// with `volatile`), or while its symbol table puts it in a writable section: a
/// configuration word in flash that the firmware reprograms, a calibration value that
/// differs per device.  Its contents are unknown when a function is entered, as those of
/// initialised data of an ELF file are; reading the image's bytes instead would prove the
/// code for that one value only.  (Sound in the direction that matters: it only takes
/// knowledge away.  An object the source defines `const` keeps its bytes whatever the
/// table says: modifying it is undefined, C11 6.7.3p6, and the source's initialiser, which
/// the image's bytes are compared with, is its value.)  Not over code: a table that puts
/// an object there is wrong about one of them.  None when nothing changes.
fn unknown_objects(prog: &Program, image: &Image) -> Option<Image> {
    let firm = |s: &crate::image::Symbol| {
        prog.globals
            .iter()
            .any(|g| g.is_const && !g.is_volatile && g.defined && *g.name == *s.name)
    };
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    // A modifiable object with internal linkage is left out: every access to it is in its own
    // unit, so the compiler that put it in read-only memory has seen that nothing writes it
    // and may use its initial value in place of a read (as clang folds a never-written static
    // array); the image holds what the source's initialiser says, which is what its reads
    // give.  An object with external linkage may be written by code the compiler did not see,
    // or by the firmware reprogramming its flash, so its reads stay reads of unknown contents.
    for g in prog
        .globals
        .iter()
        .filter(|g| (!g.is_const && !g.is_static) || g.is_volatile)
    {
        let Some(s) = image.object(&g.name) else { continue };
        if let Some(size) = prog.size_of(g.ty).filter(|&n| n > 0).or((s.size > 0).then_some(s.size)) {
            ranges.push((s.addr, s.addr.saturating_add(size)));
        }
    }
    for s in image.symbols.iter().filter(|s| s.kind == SymKind::Object && s.size > 0) {
        if image.changing.binary_search(&s.addr).is_ok() && !firm(s) {
            ranges.push((s.addr, s.addr.saturating_add(s.size)));
        }
    }
    let mut out: Option<Image> = None;
    for (lo, hi) in ranges {
        let img = out.as_ref().unwrap_or(image);
        let mut met =
            (img.segments.iter()).filter(|x| x.addr < hi && (lo as u64) < x.addr as u64 + x.data.len() as u64);
        if !met.clone().any(|x| !x.writable) || met.any(|x| x.exec) {
            continue;
        }
        out.get_or_insert_with(|| image.clone()).set_unknown(lo, hi);
    }
    out
}

pub fn verify(prog: &Program, image: &Image, opts: &Options) -> Report {
    verify_with(prog, image, opts, &Preset::default())
}

/// [`verify`] with some functions and objects placed by `preset` instead of by their symbols.
///
/// A relocatable object is verified twice, with its sections placed by cverif in two ways
/// (see `Image::relaid`): what holds of the object holds wherever the linker puts them, and
/// a value the object holds as a constant where the source has an address that only one of
/// the placements happens to give is found out by the other.  Each result is the worse of
/// the two, and what each counts as proved (source points, code bytes) is what both prove.
pub fn verify_with(prog: &Program, image: &Image, opts: &Options, preset: &Preset) -> Report {
    let first = verify_placed(prog, image, opts, preset);
    let Some(second) = image.relaid() else {
        return first;
    };
    let (other, moved) = match second {
        Ok(s) => s,
        Err(e) => return unplaced(first, &e),
    };
    let preset = Preset {
        funcs: preset.funcs.iter().map(|&(f, a)| (f, moved.there(a))).collect(),
        globals: preset.globals.iter().map(|&(g, a)| (g, moved.there(a))).collect(),
    };
    let second = verify_placed(prog, &other, opts, &preset);
    both_placements(first, second, &moved)
}

/// How bad a status is, for the worse of two.
fn badness(s: &Status) -> u8 {
    match s {
        Status::Proved => 0,
        Status::Bounded(_) => 1,
        Status::Inconclusive(_) | Status::Unsupported(_) => 2,
        Status::CtViolation(_) => 3,
        Status::Mismatch(_) => 4,
    }
}

/// The results of a relocatable object that could not be placed a second time: nothing in
/// it is proved.
fn unplaced(mut r: Report, why: &str) -> Report {
    for f in &mut r.funcs {
        if badness(&f.status) < 2 {
            f.status = Status::Inconclusive(format!("relocatable object: {why}"));
            f.unconditional = false;
        }
    }
    for p in &mut r.src_points {
        p.proved = false;
    }
    for b in &mut r.bin_ranges {
        if b.state == ByteState::Proved {
            b.state = ByteState::Unproved;
        }
    }
    recount(&mut r);
    r
}

/// The results of the two placements of a relocatable object (`second` with the addresses
/// of the second placement, which `moved` relates to the first), as one: each function's
/// status is the worse of its two, and a source point or a code byte is proved where both
/// prove it.
fn both_placements(mut first: Report, second: Report, moved: &crate::image::Moved) -> Report {
    let key = |name: &str, addr: u32, back: bool| {
        let a = if back { moved.back(addr) } else { addr };
        let base = name.strip_suffix(&format!(" @ {addr:#x}")).map(|b| copy_name(b, a));
        (base.unwrap_or_else(|| name.to_string()), a)
    };
    let mut theirs: HashMap<(String, u32), &FuncReport> = HashMap::new();
    for f in &second.funcs {
        theirs.entry(key(&f.name, f.addr, true)).or_insert(f);
    }
    let mut changed = false;
    // (A result the run decided, not the function alone: a time limit, memory.)
    let of_the_run = |s: &Status| crate::timing::of_the_run(s.detail());
    for f in &mut first.funcs {
        let other = theirs.get(&key(&f.name, f.addr, false));
        // What is claimed of the function's timing is claimed of the object wherever it is
        // placed: the weaker of the two claims, and none where the other placement has none.
        if let Some(mine) = &mut f.constant_time {
            let rank = |c: &crate::ct::Outcome| {
                let claims = ["proved", "bounded", "inconclusive", "violation"];
                claims.iter().position(|k| *k == c.claim).unwrap_or(2)
            };
            match other.map(|o| &o.constant_time) {
                Some(Some(theirs)) if rank(theirs) > rank(mine) => *mine = theirs.clone(),
                Some(Some(_)) => {}
                _ if rank(mine) < 2 => {
                    mine.claim = "inconclusive";
                    mine.note = "constant time not checked with the sections of the object placed elsewhere".into();
                }
                _ => {}
            }
        }
        let limited = of_the_run(&f.status) || other.is_some_and(|o| of_the_run(&o.status));
        let worse = match other {
            // (Of two results that a limit left open, the one of the run: it says that
            // another run may end otherwise, which is then so of the object.)
            Some(o) => match badness(&o.status).cmp(&badness(&f.status)) {
                std::cmp::Ordering::Greater => true,
                std::cmp::Ordering::Equal => {
                    matches!(f.status, Status::Bounded(_)) && of_the_run(&o.status) && !of_the_run(&f.status)
                }
                std::cmp::Ordering::Less => false,
            },
            // (A function the second placement has no result for is not proved there.)
            None => badness(&f.status) < 2,
        };
        if worse {
            changed = true;
            f.unconditional = false;
            match other {
                Some(o) => {
                    f.status = o.status.clone();
                    f.detail = o.detail.clone();
                    f.note = Some(match &o.note {
                        Some(n) => format!("{n}; with the sections of the object placed elsewhere"),
                        None => "with the sections of the object placed elsewhere".to_string(),
                    });
                }
                None => {
                    f.status =
                        Status::Inconclusive("not verified with the sections of the object placed elsewhere".into());
                    f.detail = None;
                }
            }
        }
        // One placement's result is one of the run, and the other's stands for both: where
        // that one leaves the question open, the run decided that it is all that is said
        // (the placement given up may have shown a difference), and it says so.  (A
        // difference shown stands whatever the other placement would have found.)
        if limited {
            time_limited(f, false);
        }
    }
    if changed {
        // What each result rests on, and what is proved outright, again.
        let verdict: HashMap<String, String> = (first.funcs.iter())
            .map(|f| (f.name.clone(), f.status.label().to_string()))
            .collect();
        for f in &mut first.funcs {
            for m in &mut f.modulo {
                if let Some(v) = verdict.get(&m.0) {
                    m.1 = v.clone();
                }
            }
        }
        let solid: HashSet<String> = (first.funcs.iter())
            .filter(|f| f.unconditional)
            .map(|f| f.name.clone())
            .collect();
        let mut solid: HashSet<String> = solid
            .into_iter()
            .filter(|n| first.funcs.iter().filter(|f| f.name == *n).all(|f| f.unconditional))
            .collect();
        loop {
            let drop: Vec<String> = (first.funcs.iter())
                .filter(|f| solid.contains(&f.name) && f.modulo.iter().any(|m| !solid.contains(&m.0)))
                .map(|f| f.name.clone())
                .collect();
            if drop.is_empty() {
                break;
            }
            for d in drop {
                solid.remove(&d);
            }
        }
        for f in &mut first.funcs {
            f.unconditional &= solid.contains(&f.name);
        }
    }
    // Source points: the same in both (one program), in the same order.
    if first.src_points.len() == second.src_points.len() {
        for (p, q) in first.src_points.iter_mut().zip(&second.src_points) {
            changed |= p.proved && !q.proved;
            p.proved &= q.proved;
        }
    } else {
        changed = true;
        for p in &mut first.src_points {
            p.proved = false;
        }
    }
    // Code bytes: proved where the second placement proves the byte it moved there.
    let proved_there = |a: u32| {
        let i = second.bin_ranges.partition_point(|r| r.end <= a);
        second
            .bin_ranges
            .get(i)
            .is_some_and(|r| r.start <= a && r.state == ByteState::Proved)
    };
    let mut ranges: Vec<BinRange> = Vec::with_capacity(first.bin_ranges.len());
    for r in &first.bin_ranges {
        for a in r.start..r.end {
            let state = if r.state == ByteState::Proved && !proved_there(moved.there(a)) {
                changed = true;
                ByteState::Unproved
            } else {
                r.state
            };
            match ranges.last_mut() {
                Some(l) if l.end == a && l.state == state => l.end += 1,
                _ => ranges.push(BinRange {
                    start: a,
                    end: a + 1,
                    state,
                }),
            }
        }
    }
    first.bin_ranges = ranges;
    // (A difference in an object's initial value both find is reported once, as the first
    // placement has it.)
    let had: HashSet<_> = first.data_issue_objects.iter().copied().collect();
    for (i, d) in second.data_issue_objects.into_iter().zip(second.data_issues) {
        if !had.contains(&i) {
            first.data_issue_objects.push(i);
            first.data_issues.push(d);
        }
    }
    for d in second.data_unverified {
        if !first.data_unverified.contains(&d) {
            first.data_unverified.push(d);
        }
    }
    for d in second.library_differs {
        if !first.library_differs.contains(&d) {
            first.library_differs.push(d);
        }
    }
    first.unexplained = first.unexplained.max(second.unexplained);
    if changed {
        recount(&mut first);
    }
    first
}

/// The totals of a report, from its source points and code bytes.
fn recount(r: &mut Report) {
    r.src = (r.src_points.iter().filter(|p| p.proved).count(), r.src_points.len());
    let mut hit: HashSet<(&str, u32)> = HashSet::new();
    for p in r.src_points.iter().filter(|p| p.proved) {
        hit.insert((&p.file, p.line));
    }
    let mut lines: BTreeSet<(String, u32)> = BTreeSet::new();
    for p in r.src_points.iter().filter(|p| !p.proved) {
        if !hit.contains(&(p.file.as_str(), p.line)) {
            lines.insert((p.file.clone(), p.line));
        }
    }
    r.uncovered_lines = lines.into_iter().collect();
    let count = |s: ByteState| -> usize {
        (r.bin_ranges.iter())
            .filter(|b| b.state == s)
            .map(|b| (b.end - b.start) as usize)
            .sum()
    };
    let proved = count(ByteState::Proved);
    r.bin = (proved, proved + count(ByteState::Unproved));
}

fn verify_placed(prog: &Program, image: &Image, opts: &Options, preset: &Preset) -> Report {
    // A unit built without strict aliasing holds the program to no type-based rule,
    // whatever cverif was told (see `exec::effective_aliasing`).
    let unaliased;
    let opts = match crate::c::exec::effective_aliasing(prog, opts.aliasing) {
        a if a != opts.aliasing => {
            unaliased = Options {
                aliasing: a,
                ..opts.clone()
            };
            &unaliased
        }
        _ => opts,
    };
    // Objects the source declares but does not define are undefined symbols of a relocatable
    // object: give them storage of their own.
    let externs: Vec<(&str, Option<u32>)> = prog
        .globals
        .iter()
        .filter(|g| !g.defined && !g.is_static && image.object(&g.name).is_none())
        .map(|g| (&*g.name, prog.size_of(g.ty).filter(|&s| s > 0)))
        .collect();
    // So is the stack protector's guard of a unit built with one, which the option names (see
    // `stack_guard`): a global variable of a pointer's size and alignment that the canary is
    // copied from, an object of the option's meaning as `extern int x;` is of the source's.
    // (Left at the loader's slot, it would have a function's Thumb bit, and the binary's
    // word load of it would be misaligned: see `Machine::align_fault`.)
    let mut externs = externs;
    if stack_guard(image).is_some()
        && image.object("__stack_chk_guard").is_none()
        && !externs.iter().any(|e| e.0 == "__stack_chk_guard")
    {
        externs.push(("__stack_chk_guard", Some(4)));
    }
    let relocated = image.with_extern_objects(&externs);
    let image = relocated.as_ref().unwrap_or(image);
    // Routines of hand-written assembly whose labels have no type: the functions the source
    // declares by those names (see `Image::with_untyped_entries`).
    let names: Vec<&str> = prog.funcs.iter().map(|f| &*f.name).collect();
    let entries = image.with_untyped_entries(&names);
    let image = entries.as_ref().unwrap_or(image);
    let unknown = unknown_objects(prog, image);
    let image = unknown.as_ref().unwrap_or(image);
    let mut env = CEnv::new(prog, image);
    env.aliasing = opts.aliasing;
    for &(g, a) in &preset.globals {
        env.set_global(image, g, a);
    }
    for &(f, a) in &preset.funcs {
        if image.func_at(a).is_some() {
            env.set_func(f, Some(a));
        }
    }
    // (A function of the source that only jumps to another one is a function, with an
    // address of its own that the program may compare and store; a stub is code the source
    // does not have.)
    env.veneers = veneers(image);
    env.veneers
        .retain(|at, _| !env.addr_to_func.contains_key(at) && !env.copies.contains_key(at));
    crate::timing::mark("source environment");
    let mut uncertain = resolve_ambiguous(prog, image, &mut env, opts);
    aliases(prog, image, &mut env);
    several_addresses(prog, image, &mut env, &mut uncertain);
    for &(fid, addr) in &preset.funcs {
        if image.func_at(addr).is_some() {
            uncertain.remove(&fid);
        }
    }
    crate::timing::mark("resolve ambiguous");
    let mut events = callable(prog, image, &env);
    // A function declared to run in its caller's frame (`Options::caller_frames`) is not
    // compared as a call: its result rests on the statement that the region above its entry
    // stack pointer is its own while it runs, which a caller's would then rest on too,
    // without naming it.  A call to it is followed instead: its code then runs in the
    // caller's own frame, under the caller's rules, and assumes nothing.
    for (e, f) in events.iter_mut().zip(&prog.funcs) {
        if caller_frame(opts, &f.name) > 0 {
            *e = false;
        }
    }
    env.library = (events.iter().enumerate())
        .map(|(i, &c)| c && env.is_library(&prog.funcs[i]))
        .collect();
    // The library contracts only bear on the assumptions results state (see
    // `settle_library`), not on how a function is verified: they are checked while the
    // functions are (on threads of their own, so that they are not queued behind the
    // functions), and each result is completed once they are settled.  (Not with a single
    // thread, which is asked for one thing at a time: there they are checked first.)  With a
    // cache, results are kept as they are before they are completed, and completed the same
    // way when they are reused: whether a key fits does not depend on the contracts.
    let library = library_fids(prog, &env);
    let library_aliasing = env.aliasing;
    let defer_library = (opts.cache.is_some() || opts.jobs != 1) && !library.is_empty();
    // (What the library contracts gave, for the other readings of the program.)
    let mut settled: Vec<(u32, (bool, Vec<String>))> = Vec::new();
    let concurrent = defer_library && opts.jobs != 1;
    if !defer_library {
        settled = library_contracts(prog, image, &mut env, opts);
    }
    let library_code_at = library_code_of(&env, &library);
    let first = (defer_library && !concurrent)
        .then(|| library_outcomes(prog, image, &library_code_at, &library, library_aliasing, opts, true));
    crate::timing::mark("library contracts");
    if !image.meta.weak_funcs.is_empty() {
        env.replaceable = (prog.funcs.iter().zip(&events))
            .map(|(f, &c)| c && image.meta.weak_funcs.iter().any(|w| **w == *f.name))
            .collect();
    }
    // Functions marked constant time: what is secret, and where it is.
    let with_ct;
    let opts = match crate::ct::Spec::new(prog, image, &env.global_addr, &opts.ct) {
        Some(spec) => {
            with_ct = Options {
                ct_spec: Some(std::sync::Arc::new(spec)),
                ..opts.clone()
            };
            &with_ct
        }
        None => opts,
    };
    // A function the source defines and this image only refers to (an object of the program
    // that is not part of it): the code the call reaches is not here, and the call is
    // compared as a call, like one to a function that is only declared.
    let elsewhere: Vec<bool> = (prog.funcs.iter().enumerate())
        .map(|(i, f)| {
            f.body.is_some()
                && !f.is_static
                && env.func_addr[i].is_none()
                && image.meta.undefined.iter().any(|u| **u == *f.name)
        })
        .collect();
    if elsewhere.contains(&true) {
        env.replaceable.resize(prog.funcs.len(), false);
        for (r, e) in env.replaceable.iter_mut().zip(&elsewhere) {
            *r |= *e;
        }
    }
    if opts.modular {
        env.borrowed = crate::c::borrow::borrowed_params_except(prog, &env.replaceable);
        env.nonzero_result = crate::c::results::nonzero_results(
            prog,
            &env.replaceable,
            crate::c::exec::NORETURN,
            crate::c::exec::RETURNS_TWICE,
        );
        env.result_range = crate::c::results::result_ranges(
            prog,
            &env.replaceable,
            crate::c::exec::NORETURN,
            crate::c::exec::RETURNS_TWICE,
        );
        env.writes_nothing = crate::c::results::writes_nothing(prog, &env.replaceable);
    }
    crate::timing::mark("callable");
    if opts.modular {
        env.callable = events.iter().zip(&elsewhere).map(|(&c, &e)| c || e).collect();
        env.same_code = same_definitions(prog, &env.callable);
    }
    env.aliasing = opts.aliasing;
    crate::timing::mark("same definitions");
    // A function with internal linkage that another, global symbol names as well (an alias)
    // can be called from anywhere.
    let exported: Vec<bool> = (env.func_addr.iter().enumerate())
        .map(|(fid, a)| {
            a.is_some_and(|a| {
                image.symbols.iter().any(|s| {
                    s.global
                        && s.kind == crate::image::SymKind::Func
                        && (s.addr == a || env.copies.get(&s.addr) == Some(&(fid as u32)))
                })
            })
        })
        .collect();
    env.callers = crate::c::callers::callers_except(prog, &exported);
    crate::timing::mark("caller facts");
    bind_clones(prog, image, &mut env);
    // A clone that is the function under no interface tried stays what it was before:
    // code its callers follow, with no verdict of its own.
    // (The library contracts may not be settled yet: what a trial rests on of them is the
    // result's to state, not the trial's to judge.)
    let trial = Options {
        only: Vec::new(),
        work_limit: opts.work_limit.min(TRIAL_WORK),
        defer_library: true,
        ..opts.clone()
    };
    let mut bound: Vec<u32> = env.clones.keys().copied().collect();
    bound.sort_unstable();
    let unbind = |env: &mut CEnv, fid: u32| {
        env.func_addr[fid as usize] = None;
        env.clones.remove(&fid);
    };
    // (A clone that is not asked for has no verdict of its own.)
    if !opts.only.is_empty() {
        let listed = |fid: &u32| opts.only.iter().any(|n| **n == *prog.funcs[*fid as usize].name);
        let (asked, others): (Vec<u32>, Vec<u32>) = bound.iter().partition(|fid| listed(fid));
        for fid in others {
            unbind(&mut env, fid);
        }
        bound = asked;
    }
    let jobs = match opts.jobs {
        0 => std::thread::available_parallelism().map_or(1, |n| n.get()),
        n => n,
    };
    // The trials are part of the run: with a run deadline they have a share of the time
    // left, and the functions (those marked constant time first) have the rest.
    let trials_end = (opts.deadline.filter(|_| opts.only.is_empty())).map(|end| {
        let functions = env.func_addr.iter().flatten().count();
        clone_trial_deadline(Instant::now(), end, bound.len(), functions, jobs)
    });
    let rejected = rejected_clones(prog, image, &env, &bound, &trial, trials_end);
    for (&fid, rejected) in bound.iter().zip(rejected) {
        if rejected {
            unbind(&mut env, fid);
        }
    }
    crate::timing::mark("clone trials");
    // Functions given secrets by constant-time functions are checked as constant time for
    // them where their code is here (see `ct_hooks::ct_auto`).
    let with_bodies;
    let opts = match &opts.ct_spec {
        Some(spec) if !opts.ct.no_callees => {
            let mut spec = (**spec).clone();
            spec.set_bodies(ct_hooks::ct_bodies(prog, image, &env));
            with_bodies = Options {
                ct_spec: Some(std::sync::Arc::new(spec)),
                ..opts.clone()
            };
            &with_bodies
        }
        _ => opts,
    };
    let mut report = Report {
        no_snan: opts.no_snan,
        aliasing: match opts.aliasing {
            crate::c::exec::Aliasing::Compiler => "compiler",
            crate::c::exec::Aliasing::Standard => "standard",
            crate::c::exec::Aliasing::Off => "off",
        },
        ..Default::default()
    };
    let mut cov: BTreeSet<u32> = BTreeSet::new();
    let mut bytes: BTreeSet<u32> = BTreeSet::new();
    let mut selection = Selection::new(&opts.only);
    // A compatible declaration bound by aliases() to this definition
    // selects the same check. Do not accept arbitrary symbols at its address.
    let mut by_alias = HashSet::new();
    if !opts.only.is_empty() {
        for (f, def) in prog.funcs.iter().zip(&env.alias_of) {
            if let Some(fid) = *def
                && env.func_addr[fid as usize].is_some()
                && opts.only.iter().any(|n| **n == *f.name)
            {
                by_alias.insert(fid);
                selection.matched(&f.name);
            }
        }
    }
    let todo: Vec<u32> = prog
        .funcs
        .iter()
        .enumerate()
        .filter(|(fid, f)| f.body.is_some() && env.func_addr[*fid].is_some())
        .filter(|(fid, f)| {
            opts.only.is_empty() || by_alias.contains(&(*fid as u32)) || opts.only.iter().any(|n| **n == *f.name)
        })
        .map(|(fid, _)| fid as u32)
        .collect();
    // Results kept from earlier runs, where everything they can depend on is unchanged.
    // (Not when path summaries are asked for: those are not stored.)
    let cache = match &opts.cache {
        // (Nor under options whose results the cache does not record: certified answers,
        // the `no-snan` assumption, constant-time obligations.)
        Some(dir) if opts.dump == 0 && !opts.certify && !opts.no_snan && opts.ct_spec.is_none() => {
            match crate::cache::Cache::open(dir, prog, image, &env, opts) {
                Ok(c) => Some(c),
                Err(e) => {
                    eprintln!("cverif: warning: cache {}: {e}; not used", dir.display());
                    None
                }
            }
        }
        // (Said once a run: a run may verify more than once, as discovery does.)
        Some(dir) if opts.dump == 0 => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                let why = if opts.certify {
                    "certified answers"
                } else if opts.no_snan {
                    "the no-snan assumption"
                } else {
                    "constant-time obligations (functions marked constant time)"
                };
                eprintln!(
                    "cverif: warning: cache {}: not used: the cache does not record results under {why}",
                    dir.display()
                );
            });
            None
        }
        _ => None,
    };
    crate::timing::mark("cache keys");
    let fopts = Options {
        defer_library,
        ..opts.clone()
    };
    // Under `--timeout`, a function started with n functions still to start (itself
    // included) on j threads gets at most j/n of the time left, so that every function is
    // tried before the deadline instead of the first ones taking all of it; what a function
    // leaves unused goes to those started after it.
    // (`queued`: the functions of the current queue not started yet.)
    let queued = std::sync::atomic::AtomicIsize::new(todo.len() as isize);
    let threads = jobs.min(todo.len().max(1));
    // (`queue_end`: when the current queue has to stop, see `ct_end` below.)
    let queue_end = std::sync::Mutex::new(opts.deadline);
    let share_until = |deadline: Option<Instant>| -> Option<Options> {
        use std::sync::atomic::Ordering::Relaxed;
        let deadline = deadline?;
        let left = queued.fetch_sub(1, Relaxed).max(1) as usize;
        let remaining = deadline.saturating_duration_since(Instant::now());
        let share = remaining.checked_mul(threads as u32).map_or_else(
            || remaining / left as u32 * threads.min(left) as u32,
            |scaled| scaled / left as u32,
        );
        (share < fopts.time_limit || Some(deadline) != fopts.deadline).then(|| Options {
            time_limit: share.min(fopts.time_limit),
            deadline: Some(deadline),
            ..fopts.clone()
        })
    };
    let fair_share = || share_until(*queue_end.lock().unwrap());
    let progress = progress::Progress::open(opts.progress.as_deref());
    // (A routine written in assembly: compared with its text, which costs nothing.)
    let assembly = |env: &CEnv, fid: u32| {
        let (Some(text), Some(addr)) = (&prog.funcs[fid as usize].asm, env.func_addr[fid as usize]) else {
            return None;
        };
        let name = &prog.funcs[fid as usize].name;
        Some(assembly_body(image, name, addr, text))
    };
    // A function the run deadline leaves no time to start says so, and is
    // not verified at all: nothing is claimed of it, and nothing is kept (#181).
    let attempt = |env: &CEnv, fid: u32, fopts: &Options| {
        if run_deadline_reached(fopts) {
            not_started(prog, image, env, fid, None, fopts)
        } else if env.clones.contains_key(&fid) {
            verify_clone(prog, image, env, fid, fopts)
        } else {
            verify_function(prog, image, env, fid, fopts)
        }
    };
    let one = |fid: u32| {
        let shared = fair_share();
        let fopts = shared.as_ref().unwrap_or(&fopts);
        if let Some(o) = assembly(&env, fid) {
            return o;
        }
        // (Not kept for a function with assembly blocks: their literals may lie outside
        // the code the key covers.)
        let key = (cache.as_ref())
            .filter(|_| prog.funcs[fid as usize].asm_blocks.is_empty() && !env.clones.contains_key(&fid))
            .and_then(|c| c.key(fid));
        if let (Some(c), Some(k)) = (&cache, &key)
            && let Some(e) = c.get(k)
            && *e.report.name == *prog.funcs[fid as usize].name
        {
            let mut report = e.report;
            // (The limit that was hit is kept; the terms left undecided are not.)
            if let Status::Bounded(why) = &report.status {
                let limit = why.split(';').next().unwrap_or(why);
                report.detail = Some(Box::new(crate::explain::FuncDetail {
                    explanation: Some(crate::explain::report::limit_only(limit)),
                    paths: Vec::new(),
                    skipped_paths: 0,
                }));
            }
            return FuncOutcome {
                report,
                cov: e.cov,
                bytes: e.bytes,
            };
        }
        let (o, struck) = crate::timing::clocked(|| attempt(&env, fid, fopts));
        // A difference or an undecided proof comes with an explanation that is not stored:
        // those are established afresh every time.  So is what the run decided (its clock,
        // its memory: `struck`, whatever the words of the result), but a proof, which
        // stands however it was reached.
        if let (Some(c), Some(k)) = (&cache, &key)
            && matches!(
                o.report.status,
                Status::Proved | Status::Bounded(_) | Status::Unsupported(_)
            )
            && o.report.note.is_none()
            && (!struck || o.report.status == Status::Proved)
        {
            c.put(
                k,
                &crate::cache::Entry {
                    report: o.report.clone(),
                    cov: o.cov.clone(),
                    bytes: o.bytes.clone(),
                },
            );
        }
        o
    };
    // The time each function is expected to take, so that the long ones are started first
    // (last with a run deadline, see `schedule`):
    // what it took in the last run that kept its results in the cache, or else in proportion
    // to its size.  (Only the order changes: each function is verified on its own.)
    let costs = cache.as_ref().map(|c| c.costs()).unwrap_or_default();
    let known = |fid: u32| costs.get(&*prog.funcs[fid as usize].name).copied();
    let (millis, size) = (todo.iter())
        .filter_map(|&f| Some((known(f)?, code_size(image, &env, f) as u64)))
        .fold((0, 0), |(m, s), (fm, fs)| (m + fm, s + fs));
    let estimate = |fid: u32| match known(fid) {
        // (In thousandths of a millisecond, for the sizes to be told apart.)
        Some(ms) => ms * 1000,
        None if millis > 0 && size > 0 => code_size(image, &env, fid) as u64 * millis * 1000 / size,
        None => code_size(image, &env, fid) as u64,
    };
    // (Each function's start and end in the progress log, as they happen.)
    let one = |fid: u32| {
        if progress.on() {
            progress.start(&prog.funcs[fid as usize].name, env.func_addr[fid as usize].unwrap_or(0));
        }
        let o = one(fid);
        progress.done(&o.report);
        o
    };
    let plain = Options {
        ct_spec: None,
        ..opts.clone()
    };
    let copts = crate::c::Options::for_image(image);
    let kept = std::sync::OnceLock::new();
    let runtime = |job: LibraryJob| {
        let sym = &image.symbols[job.symbol as usize];
        let store = kept.get_or_init(|| qualified_store(image, opts));
        let opts = if job.timing { opts } else { &plain };
        let (mut outcome, clocked) =
            crate::timing::clocked(|| library_routine(image, library_aliasing, opts, &copts, sym, store.as_ref()));
        if clocked && let Some(o) = &mut outcome {
            time_limited(&mut o.report, false);
        }
        outcome
    };
    let priority = priority_library_jobs(prog, image, &env, opts, &todo);
    // With a run deadline, the functions marked constant time go first: they,
    // their copies and every callee they give secrets to (`ct_auto`) are settled
    // before the other functions are started, so that the deadline cuts those (#181).
    let marked = |fid: u32| (opts.ct_spec.as_ref()).is_some_and(|s| s.is_ct(&prog.funcs[fid as usize].name));
    let (now, later) = match opts.deadline {
        Some(_) if todo.iter().any(|&f| marked(f)) => todo.iter().partition(|&&f| marked(f)),
        _ => (todo.clone(), Vec::new()),
    };
    queued.store(now.len() as isize, std::sync::atomic::Ordering::Relaxed);
    // The marked functions and the checks of their callees get at most half of the
    // time left: the other functions keep the rest, and what the first leave unused.
    let ct_end = (opts.deadline.filter(|_| !later.is_empty())).map(|end| {
        let start = Instant::now();
        start + end.saturating_duration_since(start) / 2
    });
    let ct_opts = Options {
        deadline: ct_end.or(opts.deadline),
        ..opts.clone()
    };
    *queue_end.lock().unwrap() = ct_opts.deadline;
    let cheap_first = opts.deadline.is_some();
    let ((mut outs, mut early), contracts) = std::thread::scope(|s| {
        let contracts = concurrent.then(|| {
            s.spawn(|| library_outcomes(prog, image, &library_code_at, &library, library_aliasing, opts, false))
        });
        let outs = run_scheduled(&now, opts.jobs, cheap_first, estimate, one, &priority, runtime);
        let contracts = contracts.map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)));
        (outs, contracts.or(first))
    });
    if !later.is_empty() {
        let mut ran = std::mem::take(&mut outs).into_iter();
        outs = (todo.iter())
            .map(|&f| match marked(f) {
                true => ran.next().expect("every marked function was run"),
                false => not_started(prog, image, &env, f, None, opts),
            })
            .collect();
    }
    if let Some(c) = &cache {
        c.record_costs(
            (todo.iter().zip(&outs))
                .filter(|(_, o)| !o.report.not_started())
                .map(|(&f, o)| (&*prog.funcs[f as usize].name, o.report.millis as u64)),
        );
    }
    if let Some(outcomes) = contracts {
        settled = library.iter().copied().zip(outcomes.iter().cloned()).collect();
        record_library(prog, &mut env, &library, outcomes);
        for o in &mut outs {
            settle_library(&mut o.report, &env);
        }
    }
    // A call that only borrowed a local cannot expose it to later
    // calls. Otherwise a getter returning a public context pointer
    // could appear to point into that stack buffer (#74). Recheck
    // affected marked callers before merging their callee requests.
    if opts.ct_spec.is_some()
        && opts.modular
        && !opts.ct.no_callees
        && let Some((fid, job)) = wipe_job(prog, image, &env)
        && let Some(Some(o)) = early.get(&job)
        && proved_wipe(&o.report)
    {
        let borrowed = crate::c::borrow::borrowed_params_with_wipe(prog, &env.replaceable, Some(fid));
        let changed: HashSet<_> = (0..prog.funcs.len())
            .filter(|&i| borrowed[i] != env.borrowed[i])
            .map(|i| &*prog.funcs[i].name)
            .collect();
        env.borrowed = borrowed;
        let again: Vec<_> = (0..outs.len() as u32)
            .filter(|&i| {
                let r = &outs[i as usize].report;
                r.constant_time.is_some()
                    && !matches!(r.status, Status::Mismatch(_))
                    && r.modulo.iter().any(|(name, _)| changed.contains(name.as_str()))
            })
            .collect();
        let results = run_jobs(&again, opts.jobs, |i| {
            let fid = todo[i as usize];
            if env.clones.contains_key(&fid) {
                verify_clone(prog, image, &env, fid, &ct_opts)
            } else {
                verify_function(prog, image, &env, fid, &ct_opts)
            }
        });
        for (i, o) in again.into_iter().zip(results) {
            if !o.report.status.detail().contains("time limit") {
                outs[i as usize] = o;
            }
        }
    }
    let env = env;
    report.library_differs = env.library_differs.iter().map(|d| d.1.clone()).collect();
    private_conventions(prog, image, &env, opts, &todo, &mut outs, None);
    // A function verified for what its callers pass (or without its result) is only as good
    // as the proofs that the binary's callers pass what the source passes: it rests on them.
    // The further copies of functions the image has more than once, each against the source.
    let mut more: Vec<(u32, u32)> = (env.copies.iter())
        .filter(|c| todo.contains(c.1) && !later.contains(c.1))
        .map(|(&a, &f)| (a, f))
        .collect();
    more.sort_unstable();
    let addrs: Vec<u32> = more.iter().map(|c| c.0).collect();
    let copy = |a: u32| {
        let fid = env.copies[&a];
        if progress.on() {
            progress.start(&copy_name(&prog.funcs[fid as usize].name, a), a);
        }
        // (A routine written in assembly is compared with its text there as well.)
        let end = *queue_end.lock().unwrap();
        let opts = &Options {
            deadline: end,
            ..opts.clone()
        };
        let o = if run_deadline_reached(opts) {
            not_started(prog, image, &env, fid, Some(a), opts)
        } else if let Some(text) = &prog.funcs[fid as usize].asm {
            let name = copy_name(&prog.funcs[fid as usize].name, a);
            assembly_body(image, &name, a, text)
        } else {
            let at = Options {
                at: Some(a),
                ..opts.clone()
            };
            verify_function(prog, image, &env, fid, &at)
        };
        progress.done(&o.report);
        o
    };
    let copies = run_jobs(&addrs, opts.jobs, copy);
    let mut fids: Vec<u32> = todo.iter().copied().chain(more.iter().map(|c| c.1)).collect();
    outs.extend(copies);
    let mut ats: Vec<Option<u32>> = (todo.iter().map(|_| None))
        .chain(more.iter().map(|c| Some(c.0)))
        .collect();
    let waiting = |o: &FuncOutcome| matches!(&o.report.status, Status::Bounded(why) if why == NOT_STARTED);
    let callee_checks = opts.ct_spec.is_some() && !opts.ct.no_callees;
    if later.is_empty() {
        if callee_checks {
            ct_hooks::ct_auto(prog, image, &env, &ct_opts, &mut outs, &mut fids, &mut ats);
        }
    } else {
        // The later queue: every function still waiting, cheapest first, then their copies.
        // Its functions start now, on the workers that the checks of callees leave idle
        // (`Spare`: one pool of threads makes both), and have every worker once those are
        // over.  A function they verify that the checks of callees settle as well keeps
        // the result of those checks.
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
        let mut order: Vec<u32> = (0..todo.len() as u32).filter(|&i| waiting(&outs[i as usize])).collect();
        order.sort_by_key(|&i| code_size(image, &env, todo[i as usize]));
        queued.store(order.len() as isize, Relaxed);
        let spare = std::sync::Arc::new(Spare::new(jobs, order.len()));
        let stage = Options {
            spare: Some(spare.clone()),
            ..ct_opts.clone()
        };
        // (`settled[i]`: the first part gave function `i` a result; `logged[i]`: the
        // progress log has it.)
        let flags = || -> Vec<AtomicBool> { todo.iter().map(|_| AtomicBool::new(false)).collect() };
        let (settled, logged) = (flags(), flags());
        let found: std::sync::Mutex<Vec<(u32, FuncOutcome)>> = std::sync::Mutex::new(Vec::new());
        let other = |k: usize| {
            let i = order[k];
            if settled[i as usize].load(Relaxed) {
                queued.fetch_sub(1, Relaxed);
                return;
            }
            let fid = todo[i as usize];
            logged[i as usize].store(true, Relaxed);
            if progress.on() {
                progress.start(&prog.funcs[fid as usize].name, env.func_addr[fid as usize].unwrap_or(0));
            }
            let shared = share_until(opts.deadline);
            let fopts = shared.as_ref().unwrap_or(&fopts);
            let o = assembly(&env, fid).unwrap_or_else(|| attempt(&env, fid, fopts));
            progress.done(&o.report);
            found.lock().unwrap().push((i, o));
        };
        let rest_set = std::thread::scope(|s| {
            let workers: Vec<_> = (0..jobs)
                .map(|k| {
                    verification_thread(format!("cverif-worker-{}", k + 1), WORKER_STACK)
                        .spawn_scoped(s, || spare.serve(other))
                        .expect("spawn verification thread")
                })
                .collect();
            // (The other functions get every worker when the first part ends, however it
            // ends.)
            struct Release<'a>(&'a Spare);
            impl Drop for Release<'_> {
                fn drop(&mut self) {
                    self.0.release();
                }
            }
            let first_part = Release(&spare);
            if callee_checks {
                ct_hooks::ct_auto(prog, image, &env, &stage, &mut outs, &mut fids, &mut ats);
            }
            crate::timing::mark("constant-time functions and callees");
            *queue_end.lock().unwrap() = opts.deadline;
            let rest_set: Vec<u32> = (0..todo.len() as u32).filter(|&i| waiting(&outs[i as usize])).collect();
            // (The callees settled with the marked functions are done: the log says so.)
            for (i, (o, &fid)) in outs.iter().zip(&todo).enumerate() {
                if !marked(fid) && !waiting(o) {
                    settled[i].store(true, Relaxed);
                    if progress.on() && !logged[i].load(Relaxed) {
                        progress.start(&o.report.name, o.report.addr);
                        progress.done(&o.report);
                    }
                }
            }
            drop(first_part);
            for h in workers {
                if let Err(e) = h.join() {
                    std::panic::resume_unwind(e);
                }
            }
            spare.finish();
            rest_set
        });
        let mut done = found.into_inner().unwrap();
        done.retain(|(i, _)| waiting(&outs[*i as usize]));
        done.sort_by_key(|d| d.0);
        let (rest, done): (Vec<u32>, Vec<FuncOutcome>) = done.into_iter().unzip();
        for (&i, mut o) in rest.iter().zip(done) {
            settle_library(&mut o.report, &env);
            outs[i as usize] = o;
        }
        private_conventions(prog, image, &env, opts, &todo, &mut outs[..todo.len()], Some(&rest_set));
        // (A copy the first part had no time to start is tried again with the others.)
        let n = todo.len();
        for k in (n..outs.len()).rev() {
            if waiting(&outs[k]) && ats[k].is_some() && todo.contains(&fids[k]) {
                outs.remove(k);
                fids.remove(k);
                ats.remove(k);
            }
        }
        let mut more: Vec<(u32, u32)> = (env.copies.iter())
            .filter(|c| todo.contains(c.1) && !fids.iter().zip(&ats).any(|(f, a)| f == c.1 && *a == Some(*c.0)))
            .map(|(&a, &f)| (a, f))
            .collect();
        more.sort_unstable();
        let addrs: Vec<u32> = more.iter().map(|c| c.0).collect();
        outs.extend(run_jobs(&addrs, opts.jobs, copy));
        fids.extend(more.iter().map(|c| c.1));
        ats.extend(more.iter().map(|c| Some(c.0)));
        // The report's order is that of a run with one queue: the functions, their
        // copies by address, then what the checks of callees added.
        let mut tail: Vec<_> = (outs.drain(n..).zip(fids.drain(n..)).zip(ats.drain(n..))).collect();
        tail.sort_by_key(|((_, fid), at)| match at {
            Some(a) if todo.contains(fid) => (0, *a),
            _ => (1, 0),
        });
        for ((o, fid), at) in tail {
            outs.push(o);
            fids.push(fid);
            ats.push(at);
        }
    }
    progress.end();
    for (o, &fid) in outs.iter_mut().zip(&fids) {
        if o.report.given.is_none() {
            continue;
        }
        let (mut seen, mut stack) = (HashSet::new(), env.callers.callers[fid as usize].clone());
        while let Some(c) = stack.pop() {
            if c == fid || !seen.insert(c) {
                continue;
            }
            if env.func_addr[c as usize].is_some() {
                let name = prog.funcs[c as usize].name.to_string();
                if !o.report.modulo.iter().any(|m| m.0 == name) {
                    o.report.modulo.push((name, String::new()));
                }
            } else {
                stack.extend(env.callers.callers[c as usize].iter().copied());
            }
        }
    }
    let known: HashMap<(String, u16), (bool, Vec<String>)> = (settled.into_iter())
        .map(|(f, o)| {
            let unit = (prog.func_def_unit.get(f as usize).copied().flatten())
                .or_else(|| prog.func_unit.get(f as usize).copied())
                .unwrap_or(0);
            ((prog.funcs[f as usize].name.to_string(), unit), o)
        })
        .collect();
    check_data(prog, image, &env, &uncertain, &mut report);
    let uncertain_data = readings(&env, image, opts, preset, &known, &mut outs, &fids, &mut report);
    for o in outs {
        cov.extend(o.cov);
        bytes.extend(o.bytes);
        report.funcs.push(o.report);
    }
    for &fid in &todo {
        selection.matched(&prog.funcs[fid as usize].name);
    }
    for o in assembly_files(prog, image, &env, opts, &mut selection) {
        bytes.extend(o.bytes);
        report.funcs.push(o.report);
    }
    // A linker stub is proved to be one by what its code does (see `veneers`).
    for &at in env.veneers.keys() {
        if let Some(s) = image.func_at(at) {
            bytes.extend(at..at + s.size);
        }
    }
    report.veneers = env.veneers.len();
    let relied: BTreeSet<String> = (report.funcs.iter())
        .flat_map(|f| f.modulo.iter().map(|m| m.0.clone()))
        .filter(|n| library_code(image, &env, n))
        .collect();
    let ct_relied = (report.funcs.iter())
        .filter_map(|f| f.constant_time.as_ref())
        .flat_map(|ct| ct.rests_on.iter().map(|(name, _)| name.as_str()))
        .collect();
    // Keep only the checks the actual dependencies call for. Reuse
    // only exact jobs, including the timing obligation.
    let routines = library_jobs(prog, image, &env, opts, Some(&relied), &ct_relied);
    let remaining: Vec<u32> = (0..routines.len() as u32)
        .filter(|&i| !early.contains_key(&routines[i as usize]))
        .collect();
    if !remaining.is_empty() {
        let late = run_jobs(&remaining, opts.jobs, |i| runtime(routines[i as usize]));
        early.extend(remaining.into_iter().map(|i| routines[i as usize]).zip(late));
    }
    for o in routines
        .into_iter()
        .filter_map(|j| early.remove(&j).expect("every routine was checked"))
    {
        selection.matched(&o.report.name);
        bytes.extend(o.bytes);
        report.funcs.push(o.report);
    }
    report.unmatched_only = selection.unmatched();
    crate::timing::mark("library routines");
    crate::timing::mark("verify functions");
    unproved_library(image, &env, &mut report.funcs);
    // A functional contract can hold while the timing check a caller
    // needs is bounded. Settle those callers before recording verdicts
    // on call edges and computing which proofs are unconditional.
    if let Some(spec) = &opts.ct_spec {
        ct_hooks::ct_library_requests(&mut report, spec);
    }
    ct_hooks::ct_callees(prog, image, &env, opts, &mut report);
    // What each result rests on: the verdicts of the callees compared as calls.
    let verdict: HashMap<String, String> = (report.funcs.iter())
        .map(|f| (f.name.clone(), f.status.label().to_string()))
        .collect();
    for f in &mut report.funcs {
        for m in &mut f.modulo {
            m.1 = verdict.get(&m.0).cloned().unwrap_or_else(|| "NOT VERIFIED".to_string());
        }
    }
    let trusted: BTreeSet<&String> = (report.funcs.iter())
        .flat_map(|f| f.modulo.iter().map(|m| &m.0))
        .filter(|n| !verdict.contains_key(*n) && library_code(image, &env, n))
        .collect();
    report.library_trusted = (trusted.into_iter())
        .map(|n| (n.clone(), image.func(n).map_or(0, |s| s.size)))
        .collect();
    // Proved outright: the greatest set of proved functions closed under "calls" (a
    // recursive function rests on itself, which is the usual induction).  Calls are by name:
    // a name several functions have (statics of several units) is solid only if all of them
    // are proved.
    let mut solid: HashSet<String> = (report.funcs.iter())
        .filter(|f| matches!(f.status, Status::Proved))
        .map(|f| f.name.clone())
        .collect();
    for f in &report.funcs {
        if !matches!(f.status, Status::Proved) {
            solid.remove(&f.name);
        }
    }
    loop {
        let drop: Vec<String> = (report.funcs.iter())
            .filter(|f| solid.contains(&f.name) && f.modulo.iter().any(|m| !solid.contains(&m.0)))
            .map(|f| f.name.clone())
            .collect();
        if drop.is_empty() {
            break;
        }
        for d in drop {
            solid.remove(&d);
        }
    }
    for f in &mut report.funcs {
        f.unconditional = matches!(f.status, Status::Proved) && solid.contains(&f.name);
    }
    if opts.certify {
        let mut total = crate::bv::CertStats::default();
        for f in &report.funcs {
            total.add(&f.cert);
        }
        report.cert = Some(total);
    }
    report.asm_lints = asm_lints(prog, &env, &todo);
    crate::timing::mark("check data");

    // Source coverage.
    //
    // What is counted is each *definition* once.  A function defined in a header is one
    // function however many translation units include it, so its copies are one set of
    // points, proved where any copy is.  A definition that has no code in the image (no
    // symbol, and no function that has code calls it, directly or through others without
    // code) is outside the total and listed: the linker dropped it or nothing uses it.  One
    // without a symbol that something with code calls was inlined: its points count, and are
    // proved through its callers.  Statements under a condition that is a constant zero have
    // no code either and are counted apart.
    let nf = prog.funcs.len();
    let mut first: Vec<u32> = vec![u32::MAX; nf];
    let mut npoints: Vec<u32> = vec![0; nf];
    // (The points of a weak definition a strong one replaced are no part of any.)
    let live = |c: usize| !prog.cov_dropped.contains(&(c as u32));
    for (c, (fid, _)) in prog.cov_info.iter().enumerate() {
        if !live(c) {
            continue;
        }
        first[*fid as usize] = first[*fid as usize].min(c as u32);
        npoints[*fid as usize] += 1;
    }
    let mut rep_of: HashMap<(&str, u16, u32, u32), u32> = HashMap::new();
    let rep: Vec<u32> = (0..nf)
        .map(|f| {
            let func = &prog.funcs[f];
            *rep_of
                .entry((&*func.name, func.loc.file, func.loc.line, npoints[f]))
                .or_insert(f as u32)
        })
        .collect();
    let point_rep = |c: u32| {
        let f = prog.cov_info[c as usize].0 as usize;
        first[rep[f] as usize] + (c - first[f])
    };
    let proved_points: HashSet<u32> = cov.iter().map(|&c| point_rep(c)).collect();
    // Which functions have code: their own, or (found to a fixed point) inside a caller that has.
    let mut has_code: Vec<bool> = (0..nf).map(|f| env.func_addr[f].is_some()).collect();
    for &c in &cov {
        has_code[prog.cov_info[c as usize].0 as usize] = true;
    }
    // (A function the image calls as an external one is not inlined: its code is elsewhere.)
    let external: HashSet<&str> = image.externals.values().map(|n| n.as_str()).collect();
    loop {
        let mut changed = false;
        for f in 0..nf {
            if !has_code[f]
                && (prog.funcs[f].is_static || !external.contains(&*prog.funcs[f].name))
                && env
                    .callers
                    .callers
                    .get(f)
                    .is_some_and(|cs| cs.iter().any(|&c| has_code[c as usize]))
            {
                has_code[f] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut def_has_code = vec![false; nf];
    for f in 0..nf {
        def_has_code[rep[f] as usize] |= has_code[f];
    }
    let mut lines: BTreeSet<(String, u32)> = BTreeSet::new();
    let mut hit: HashSet<(u16, u32)> = HashSet::new();
    for &c in &proved_points {
        let loc = prog.cov_info[c as usize].1;
        hit.insert((loc.file, loc.line));
    }
    let file_of = |loc: &crate::c::lex::Loc| prog.files.get(loc.file as usize).cloned().unwrap_or_default();
    let mut absent: Vec<(String, String, u32)> = Vec::new();
    for (fid, f) in prog.funcs.iter().enumerate() {
        if f.body.is_some() && rep[fid] == fid as u32 && !def_has_code[fid] {
            absent.push((f.name.to_string(), file_of(&f.loc), npoints[fid]));
        }
    }
    report.absent_points = absent.iter().map(|a| a.2 as usize).sum();
    report.absent = absent.into_iter().map(|a| a.0).collect();
    for (c, (fid, loc)) in prog.cov_info.iter().enumerate() {
        let fid = *fid as usize;
        if rep[fid] != fid as u32 || !def_has_code[fid] || !live(c) {
            continue;
        }
        let proved = proved_points.contains(&(c as u32));
        if !proved && prog.cov_dead.get(c).copied().unwrap_or(false) {
            report
                .src_no_code
                .push((file_of(loc), loc.line, prog.funcs[fid].name.to_string()));
            continue;
        }
        if !proved && !hit.contains(&(loc.file, loc.line)) {
            lines.insert((file_of(loc), loc.line));
        }
        report.src_points.push(SrcPoint {
            file: file_of(loc),
            line: loc.line,
            func: prog.funcs[fid].name.to_string(),
            proved,
        });
    }
    report.uncovered_lines = lines.into_iter().collect();
    report.src = (
        report.src_points.iter().filter(|p| p.proved).count(),
        report.src_points.len(),
    );

    // Binary coverage: code bytes are everything in executable segments except alignment padding.
    // Where the boundaries between code and data are not authoritative, the other loaded bytes
    // count as well unless something accounts for them: a proved path reads them, they equal
    // the source's initial value of an object or a string literal, or they were set aside.
    let mut total = 0usize;
    let mut proved = 0usize;
    // Constants live among the code wherever the linker script puts read-only data in the
    // text section: a byte that equals the source's initial value of the object or string
    // literal placed there is accounted for, as data.
    let mut constants: HashSet<u32> = HashSet::new();
    for (i, g) in prog.globals.iter().enumerate() {
        if let (true, Some(addr), Some(expect)) = (g.defined, env.global_addr[i], env.init_bytes(i as u32))
            && image.read(addr, expect.len() as u32) == Some(&expect[..])
        {
            constants.extend(addr..addr + expect.len() as u32);
        }
    }
    for (addr, expect) in &env.rom {
        if image.read(*addr, expect.len() as u32) == Some(&expect[..]) {
            constants.extend(*addr..*addr + expect.len() as u32);
        }
    }
    // An initializer that only the first reading matches cannot account
    // for code bytes, even when also present in the read-only map.
    for i in uncertain_data {
        if let (Some(addr), Some(size)) = (env.global_addr[i], prog.size_of(prog.globals[i].ty))
            && image.read(addr, size).is_some()
        {
            for a in addr..addr.saturating_add(size) {
                constants.remove(&a);
            }
        }
    }
    constants.retain(|a| !bytes.contains(a));
    report.bin_constants = (image.segments.iter())
        .filter(|s| s.exec || image.soft_bounds)
        .map(|s| {
            constants
                .iter()
                .filter(|&&a| a >= s.addr && ((a - s.addr) as usize) < s.data.len())
                .count()
        })
        .sum();
    let aside = |a: u32| image.set_aside.iter().find(|r| a >= r.0 && a < r.1);
    let proved_funcs: Vec<(u32, u32)> = (report.funcs.iter())
        .filter(|f| f.status == Status::Proved)
        .map(|f| (f.addr & !1, (f.addr & !1) + f.size))
        .collect();
    let table_padding = branch_table_padding(image, &bytes, &proved_funcs);
    bytes.extend(constants);
    for seg in image.segments.iter().filter(|s| s.exec || image.soft_bounds) {
        // Zero-initialised memory is not in the files.  (Bytes of a raw image that are data
        // whose contents may change are: they count as other bytes of the image do.)
        if !seg.exec && seg.writable && seg.load_addr.is_none() && seg.name != "raw" {
            continue;
        }
        let in_func = |a: u32| {
            image
                .symbols
                .iter()
                .any(|s| s.kind == SymKind::Func && a >= s.addr && a - s.addr < s.size)
        };
        let mut o = 0usize;
        while o < seg.data.len() {
            let a = seg.addr + o as u32;
            let n = if o + 1 < seg.data.len() { 2 } else { 1 };
            let hw = if n == 2 {
                u16::from_le_bytes([seg.data[o], seg.data[o + 1]])
            } else {
                seg.data[o] as u16
            };
            let covered = (0..n as u32).filter(|i| bytes.contains(&(a + i))).count();
            let fill = if seg.exec {
                matches!(hw, 0 | 0xbf00 | 0x46c0)
            } else {
                matches!(hw, 0 | 0xffff) || (n == 1 && matches!(hw, 0 | 0xff))
            };
            // Fill between functions is padding.  Inside a function it is code like any
            // other, with one exception: the halfword that aligns a literal pool (the image
            // marks the pool as data right after it) in a function every path of which was
            // explored without reaching it.
            let dead_fill = |a: u32| {
                a % 4 == 2
                    && image.data_ranges.iter().any(|d| d.0 == a + 2)
                    && proved_funcs.iter().any(|&(lo, hi)| a >= lo && a < hi)
            };
            let padding = covered == 0 && fill && (!in_func(a) || dead_fill(a));
            let set_aside = !padding && (0..n as u32).all(|i| !bytes.contains(&(a + i)) && aside(a + i).is_some());
            for i in 0..n as u32 {
                // A lone zero byte next to a constant aligns what follows.
                let lone = covered == 1 && n == 2 && !in_func(a) && seg.data[o + i as usize] == 0;
                let state = if padding || (!bytes.contains(&(a + i)) && (lone || table_padding.contains(&(a + i)))) {
                    ByteState::Padding
                } else if set_aside {
                    ByteState::SetAside
                } else if bytes.contains(&(a + i)) {
                    ByteState::Proved
                } else {
                    ByteState::Unproved
                };
                match state {
                    ByteState::Proved => {
                        total += 1;
                        proved += 1;
                    }
                    ByteState::Unproved => {
                        total += 1;
                        if !seg.exec {
                            report.unexplained += 1;
                        }
                    }
                    _ => {}
                }
                match report.bin_ranges.last_mut() {
                    Some(r) if r.end == a + i && r.state == state => r.end += 1,
                    _ => report.bin_ranges.push(BinRange {
                        start: a + i,
                        end: a + i + 1,
                        state,
                    }),
                }
            }
            o += n;
        }
    }
    report.bin = (proved, total);
    for r in &report.bin_ranges {
        if r.state == ByteState::SetAside {
            let why = aside(r.start).map(|x| x.2.clone()).unwrap_or_default();
            report.set_aside.push((r.start, r.end, why));
        }
    }
    for s in image.symbols.iter().filter(|s| s.kind == SymKind::Func && s.size > 0) {
        if image.segment_at(s.addr).is_some() && !(s.addr..s.addr + s.size).any(|a| bytes.contains(&a)) {
            let verified = report.funcs.iter().any(|f| f.name == s.name);
            if !verified {
                report.unmatched.push((s.name.clone(), s.size));
            }
        }
    }
    report
}

/// GCC can emit a separate data mapping symbol for the zero byte aligning an odd-sized
/// `tbb` table. Require a proved branch and every table entry, with the first target at
/// the return to code immediately after the alignment byte.
fn branch_table_padding(image: &Image, bytes: &BTreeSet<u32>, proved_funcs: &[(u32, u32)]) -> HashSet<u32> {
    use crate::thumb::decode::{Op, decode};

    image
        .data_ranges
        .iter()
        .filter_map(|&(start, end)| {
            let at = start.checked_sub(4)?;
            let tail = end.checked_sub(1)?;
            if start >= tail
                || start % 2 != 0
                || bytes.contains(&tail)
                || image.read(tail, 1) != Some(&[0])
                || !image.data_ranges.contains(&(tail, end))
                || image.is_data_in_code(at)
                || image.is_data_in_code(end)
                || !proved_funcs.iter().any(|&(lo, hi)| lo <= at && end < hi)
                || !matches!(
                    decode(image.read(at, 4)?, at, false)?.op,
                    Op::TableBranch {
                        rn: 15,
                        half: false,
                        ..
                    }
                )
                || crate::thumb::exec::table_targets(image, at, false)?.first() != Some(&end)
                || !(at..tail).all(|a| bytes.contains(&a))
                || !bytes.contains(&end)
            {
                return None;
            }
            Some(tail)
        })
        .collect()
}

/// Where a function's machine code is: the span of its symbol, and the spans of the pieces
/// of it the compiler placed under symbols of their own that its code jumps to (GCC's partial
/// inlining leaves `f` as a test and a tail jump to `f.part.0`, which holds the loops; a
/// `f.cold` piece holds the unlikely paths).  A piece is not a function (it is entered with
/// a jump, with the registers and the stack as `f` left them), so its code is the function's.
///
/// Used only to tell which of the binary's jumps are those of the function's own loops (where
/// induction looks for cut points, see `loops`) and which callees its code calls; never in a
/// proof: what a path does is what the machine code it executes does, wherever it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Code {
    spans: [(u32, u32); 4],
    n: u8,
}

impl Code {
    /// The span of one symbol (an empty code for an empty span).
    pub(crate) fn span(start: u32, end: u32) -> Code {
        let mut c = Code::default();
        if start < end {
            c.spans[0] = (start, end);
            c.n = 1;
        }
        c
    }

    /// The function's symbol and the pieces of it its code jumps to (as far as its jumps are
    /// followed from the entry, through the pieces too: at most three pieces).
    pub(crate) fn of(image: &Image, sym: &crate::image::Symbol) -> Code {
        Code::of_following(image, sym, |_| false)
    }

    /// Include code the executor follows in place of a call. Rust can
    /// outline a slice scan into a core helper, leaving only a branch in
    /// the caller. Its loop heads are candidates for induction too.
    fn of_job(job: &Job, sym: &crate::image::Symbol) -> Code {
        let rust = job.prog.rust.contains_key(&job.fid);
        Code::of_following(job.image, sym, |name| {
            job.env.follow_code || rust && crate::rust::symbols::runtime_helper(name)
        })
    }

    /// As well as the pieces of the function, consider functions it
    /// calls or jumps to when `follow` selects them. A library routine
    /// checked against its own text follows every call, including weak
    /// wrappers for compiler_builtins. Only the search for cut points
    /// uses these spans. A proof must still execute the code.
    fn of_following(image: &Image, sym: &crate::image::Symbol, follow: impl Fn(&str) -> bool) -> Code {
        use crate::thumb::decode::{Cond, Op, decode};
        let mut c = Code::span(sym.addr, sym.addr + sym.size.max(2));
        // (A piece is named after the function it was split from: `f.part.0`, `f.cold`,
        // `f.constprop.0.part.0`.)
        let piece = |a: u32| {
            image.symbols.iter().find(|s| {
                s.kind == SymKind::Func && s.size > 0 && s.addr == a && {
                    let mut words = s.name.split('.').skip(1);
                    follow(&s.name) || words.any(|w| w == "part" || w == "cold")
                }
            })
        };
        let mut seen: BTreeSet<u32> = BTreeSet::new();
        let mut work = vec![sym.addr];
        while let Some(a) = work.pop() {
            if !c.contains(a) {
                match piece(a) {
                    Some(p) if (c.n as usize) < c.spans.len() => {
                        c.spans[c.n as usize] = (p.addr, p.addr + p.size);
                        c.n += 1;
                    }
                    _ => continue,
                }
            }
            if image.is_data_in_code(a) || seen.len() > 20_000 || !seen.insert(a) {
                continue;
            }
            let Some(insn) = image
                .read(a, 4)
                .or_else(|| image.read(a, 2))
                .and_then(|b| decode(b, a, false))
            else {
                continue;
            };
            let next = a.wrapping_add(insn.len as u32);
            match insn.op {
                Op::B { cond: Cond::Al, target } => work.push(target),
                Op::B { target, .. } | Op::Cbz { target, .. } => work.extend([target, next]),
                Op::Bl { target } if piece(target).is_some() => work.extend([target, next]),
                Op::Bx { .. } | Op::TableBranch { .. } | Op::Udf => {}
                Op::Load { rt: 15, .. } | Op::Dp { rd: Some(15), .. } => {}
                Op::LoadMulti { regs, .. } if regs & 0x8000 != 0 => {}
                _ => work.push(next),
            }
        }
        c
    }

    pub(crate) fn contains(&self, a: u32) -> bool {
        self.spans[..self.n as usize].iter().any(|&(s, e)| a >= s && a < e)
    }

    /// The entry: the start of the function's own symbol.
    pub(crate) fn start(&self) -> u32 {
        self.spans[0].0
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.n == 0
    }
}

/// The addresses the machine code in `range` calls directly (`BL`), found by following its
/// branches from the start of the range.  None where it may transfer control elsewhere in a
/// way that names no address: a call or a jump through a register, a load into the program
/// counter, a branch out of the range (a tail call, or code of the function placed elsewhere),
/// a call to an address that is not the start of a function (a veneer), or code that cannot
/// be decoded.  A call to a linker stub (see `veneers`: proved one by what its code does)
/// is also a call of the stub's target: both addresses are in the set, as the call is
/// compared as a call of the target (see `classify` in `run_seg_body`).  Used only to choose
/// which callees the source follows (see `verify_following`) and to name the obstacle where
/// a loop has no cut, never in a proof.
fn binary_callees(image: &Image, veneers: &HashMap<u32, u32>, range: Code) -> Option<BTreeSet<u32>> {
    use crate::thumb::decode::{Cond, Op, decode};
    let inside = |a: u32| range.contains(a);
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    let mut out = BTreeSet::new();
    let mut work = vec![range.start()];
    while let Some(a) = work.pop() {
        if !inside(a) {
            return None;
        }
        if image.is_data_in_code(a) || !seen.insert(a) {
            continue;
        }
        if seen.len() > 20_000 {
            return None;
        }
        let insn = image
            .read(a, 4)
            .or_else(|| image.read(a, 2))
            .and_then(|b| decode(b, a, false))?;
        let next = a.wrapping_add(insn.len as u32);
        match insn.op {
            Op::B { cond: Cond::Al, target } => work.push(target),
            Op::B { target, .. } | Op::Cbz { target, .. } => work.extend([target, next]),
            Op::Bl { target } => {
                // (not a veneer or other code without a symbol of its own)
                image.func_at(target)?;
                out.insert(target & !1);
                out.extend(veneers.get(&(target & !1)));
                work.push(next);
                // (a piece of a function, `Code::of`: its calls are made on the way too)
                if inside(target) {
                    work.push(target);
                }
            }
            Op::Bx { rm: 14 } | Op::Udf => {}
            Op::LoadMulti { regs, .. } if regs & 0x8000 != 0 => {}
            Op::TableBranch { .. } | Op::Bx { .. } | Op::Blx { .. } => return None,
            Op::Load { rt: 15, .. } | Op::Dp { rd: Some(15), .. } => return None,
            _ => work.push(next),
        }
    }
    Some(out)
}

/// The functions compared as calls (`opaque`) whose code the binary's code for `fid` (at
/// `entry`) enters past the test they make first: it calls or jumps to a piece of one (`g.part.N`,
/// `g.cold`, see `Code`) and never to its entry, on the way through its own code, its own
/// pieces and the clones it follows (`g.constprop.N`, `g.isra.N`).  Used only to choose where
/// the source follows such a callee (see `CExec::entered_past`), never in a proof.
fn entered_past(prog: &Program, image: &Image, env: &CEnv, fid: u32, entry: u32, opaque: &[bool]) -> Vec<bool> {
    use crate::thumb::decode::{Cond, Op, decode};
    let mut out = vec![false; prog.funcs.len()];
    let entry = entry & !1;
    let Some(own) = image.func_at(entry).map(|s| base_name(&s.name).to_string()) else {
        return out;
    };
    let words = |s: &str| s.split('.').skip(1).map(str::to_string).collect::<Vec<_>>();
    let mut entries: BTreeSet<u32> = BTreeSet::new();
    let mut pieces: BTreeSet<u32> = BTreeSet::new();
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    let mut work = vec![entry];
    // (where a branch or call goes: on, or one of the places noted)
    let mut visit = |t: u32, work: &mut Vec<u32>, call: bool| match image.func_at(t).filter(|s| s.addr & !1 == t) {
        Some(s) if s.addr & !1 != entry => {
            let w = words(&s.name);
            if w.iter().any(|w| w == "part" || w == "cold") {
                if base_name(&s.name) == own {
                    work.push(t);
                } else {
                    pieces.insert(t);
                }
            } else if !w.is_empty()
                && w.iter()
                    .all(|w| w == "constprop" || w == "isra" || w.bytes().all(|b| b.is_ascii_digit()))
            {
                work.push(t);
            } else {
                entries.insert(t);
            }
        }
        Some(_) => work.push(t),
        None if !call => work.push(t),
        None => {}
    };
    while let Some(a) = work.pop() {
        if image.is_data_in_code(a) || seen.len() > 20_000 || !seen.insert(a) {
            continue;
        }
        let Some(insn) = (image.read(a, 4).or_else(|| image.read(a, 2))).and_then(|b| decode(b, a, false)) else {
            continue;
        };
        let next = a.wrapping_add(insn.len as u32);
        match insn.op {
            Op::B { cond: Cond::Al, target } => visit(target, &mut work, false),
            Op::B { target, .. } | Op::Cbz { target, .. } => work.extend([target, next]),
            Op::Bl { target } => {
                visit(target & !1, &mut work, true);
                work.push(next);
            }
            Op::Bx { .. } | Op::Blx { .. } | Op::TableBranch { .. } | Op::Udf => {}
            Op::Load { rt: 15, .. } | Op::Dp { rd: Some(15), .. } => {}
            Op::LoadMulti { regs, .. } if regs & 0x8000 != 0 => {}
            _ => work.push(next),
        }
    }
    for &t in &pieces {
        let Some(s) = image.func_at(t) else { continue };
        let base = base_name(&s.name);
        for (g, f) in prog.funcs.iter().enumerate() {
            if *f.name == *base
                && g as u32 != fid
                && opaque.get(g).copied().unwrap_or(false)
                && env.func_addr[g].is_some_and(|e| !entries.contains(&(e & !1)))
            {
                out[g] = true;
            }
        }
    }
    out
}

/// The functions the source may call, as calls, from `fid`: the callees of `fid` and of
/// every function it follows (not `opaque`) on the way that the binary has no code of its
/// own for (inline everywhere: no address, no copy, no clone), that are themselves `opaque`.
fn source_callees(prog: &Program, image: &Image, env: &CEnv, opaque: &[bool], fid: u32) -> BTreeSet<u32> {
    // (A clone of a function, `f.constprop.0`, is code of its own for `f`.)
    let named: HashSet<&str> = (image.symbols.iter())
        .filter(|s| s.kind == SymKind::Func)
        .map(|s| base_name(&s.name))
        .collect();
    let mut out = BTreeSet::new();
    let mut seen = BTreeSet::from([fid]);
    let mut work = vec![fid];
    while let Some(f) = work.pop() {
        for g in direct_callees(prog, f) {
            let gu = g as usize;
            if opaque.get(gu).copied().unwrap_or(false) {
                out.insert(g);
            } else if prog.funcs[gu].body.is_some()
                && env.func_addr[gu].is_none()
                && !env.clones.contains_key(&g)
                && !env.copies.values().any(|&c| c == g)
                && !named.contains(&*prog.funcs[gu].name)
                && seen.insert(g)
                && seen.len() < 200
            {
                work.push(g);
            }
        }
    }
    out
}

/// Functions called directly from the body of `fid`.
pub(crate) fn direct_callees(prog: &Program, fid: u32) -> BTreeSet<u32> {
    use crate::c::ast::{EK, Expr, OpKind, Term};
    fn walk(e: &Expr, out: &mut BTreeSet<u32>) {
        if let EK::Call(callee, args) = &e.kind {
            if let EK::Addr(f) = &callee.kind
                && let EK::Func(id) = f.kind
            {
                out.insert(id);
            }
            walk(callee, out);
            for a in args {
                walk(a, out);
            }
            return;
        }
        match &e.kind {
            EK::Deref(x)
            | EK::Member(x, _)
            | EK::BitField(x, ..)
            | EK::Bits(x, ..)
            | EK::Addr(x)
            | EK::Load(x)
            | EK::Cast(x)
            | EK::Neg(x)
            | EK::BitNot(x)
            | EK::LogNot(x)
            | EK::VaStart(x)
            | EK::VaArg(x)
            | EK::Alloca(x, ..) => walk(x, out),
            EK::Asm(a) => a.outputs.iter().chain(&a.inputs).for_each(|o| walk(&o.expr, out)),
            EK::Bin(_, a, b)
            | EK::PtrAdd(a, b, _)
            | EK::PtrDiff(a, b, _)
            | EK::LogAnd(a, b)
            | EK::LogOr(a, b)
            | EK::Comma(a, b)
            | EK::Assign(a, b)
            | EK::AssignOp(a, b, _) => {
                walk(a, out);
                walk(b, out);
            }
            EK::Cond(a, b, c) => {
                walk(a, out);
                walk(b, out);
                walk(c, out);
            }
            EK::Compound { items, .. } => items.iter().for_each(|i| walk(&i.1, out)),
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    let Some(body) = &prog.funcs[fid as usize].body else {
        return out;
    };
    for b in &body.blocks {
        for op in &b.ops {
            match &op.kind {
                OpKind::Eval(e) => walk(e, &mut out),
                OpKind::Init { items, .. } => items.iter().for_each(|i| walk(&i.1, &mut out)),
            }
        }
        match &b.term {
            Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => walk(e, &mut out),
            _ => {}
        }
    }
    out
}

/// Only consider Rust specializations in a complete relocatable object.
/// Every function symbol needs a source body. Keep just local entries
/// with no aliases and ignore objects that may have assembly callers.
fn private_rust_entries(prog: &Program, image: &Image, env: &CEnv, opts: &Options) -> HashSet<u32> {
    if !image.relocatable
        || !opts.asm_sources.is_empty()
        || !prog.file_asm.is_empty()
        || prog.funcs.iter().any(|f| f.asm.is_some() || !f.asm_blocks.is_empty())
    {
        return HashSet::new();
    }
    let starts: HashSet<_> = env
        .func_addr
        .iter()
        .zip(&prog.funcs)
        .filter_map(|(&a, f)| f.body.as_ref().and(a))
        .collect();
    let mut local = HashSet::new();
    let mut seen = HashSet::new();
    for s in image.symbols.iter().filter(|s| s.kind == SymKind::Func) {
        if !starts.contains(&s.addr) {
            return HashSet::new();
        }
        if seen.insert(s.addr) && !s.global {
            local.insert(s.addr);
        } else {
            local.remove(&s.addr);
        }
    }
    local
}

/// Rustc can specialize a private generic helper for constant arguments
/// without renaming it. Require one known, selected direct caller. The
/// C linkage and argument assumptions do not apply to Rust functions.
fn private_rust_call(prog: &Program, env: &CEnv, fid: u32, todo: &[u32]) -> bool {
    let i = fid as usize;
    let [caller] = env.callers.callers[i].as_slice() else {
        return false;
    };
    prog.rust.get(&fid).is_some_and(|r| r.private_generic)
        && env.callers.called_directly[i]
        && env.callers.direct_in_read[i]
        && todo.contains(caller)
        && prog.rust.contains_key(caller)
        && env.func_addr[*caller as usize] != env.func_addr[i]
        && !env.copies.values().any(|f| f == caller || *f == fid)
}

/// Functions with internal linkage that differ from their source when compared on their own.
///
/// How a function is called that only the calls of its translation unit can enter is the
/// compiler's business: clang drops an argument the function does not use, or the result
/// when every caller ignores it, and keeps the symbol's name.  Compared under the source's
/// signature such a function differs, yet nothing is wrong.  What is meaningful is the
/// function together with its callers, so each caller is verified again with the function
/// followed on both sides:
///
/// * every caller is proved: the function does what its source says wherever it is
///   called, and is reported proved as called;
/// * a caller differs: the difference stands;
/// * otherwise the function is inconclusive, since a difference in the convention and a
///   wrong function cannot be told apart.
///
/// A function not proved within the budget whose calls, compared as calls, differed in an
/// argument (`argument_differed`) is verified through its callers the same way, and only
/// becomes proved: if a caller is not proved it keeps its own result.  (Whatever the trigger,
/// the result comes from proofs of the callers with the function's code followed on both
/// sides, which rest on nothing the function's own attempt found.)
fn private_conventions(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    opts: &Options,
    todo: &[u32],
    outs: &mut [FuncOutcome],
    only: Option<&[u32]>,
) {
    let rust_entries = std::cell::LazyCell::new(|| private_rust_entries(prog, image, env, opts));
    let info = &env.callers;
    let verified = |f: u32| prog.funcs[f as usize].body.is_some() && env.func_addr[f as usize].is_some();
    // (`only`: the positions in `todo` to look at, and the only results to replace: the
    // others are settled, see the later queue of `verify_placed`.)
    let open = |k: usize| only.is_none_or(|o| o.contains(&(k as u32)));
    for i in 0..todo.len() {
        if !open(i) {
            continue;
        }
        let fid = todo[i];
        // (A function not proved within the budget whose calls, compared as calls, differed
        // only in an argument is looked at the same way: clang drops the parameters that
        // every caller passes the same constant to and moves the others down, so that
        // compared under the source's signature it passes the wrong register on, and
        // following its callees instead runs out of budget.  Its result is replaced only if
        // every caller is then proved; otherwise it stays what it was.)
        let bounded = argument_differed(&outs[i].report.status);
        let why = match &outs[i].report.status {
            Status::Mismatch(why) => why.clone(),
            _ if bounded => String::new(),
            _ => continue,
        };
        let Some(addr) = env.func_addr[fid as usize] else {
            continue;
        };
        let local = image.func_at(addr).is_some_and(|s| !s.global);
        let rust = local && private_rust_call(prog, env, fid, todo) && rust_entries.contains(&addr);
        if !local || !(rust || info.private.get(fid as usize).copied().unwrap_or(false)) {
            continue;
        }
        // The callers that exist in the binary; a caller that does not (it was inlined) is
        // part of its own callers.  So is a caller that is itself only entered from its own
        // callers and is not proved on its own: the compiler may have specialised it to them
        // as well, and followed with this function it would differ for the same reason it
        // differs alone.  It is followed from its callers too.
        let unproved = |c: u32| {
            todo.iter()
                .position(|&t| t == c)
                .is_some_and(|k| outs[k].report.status != Status::Proved)
        };
        let mut follow = vec![fid];
        let (mut callers, mut seen, mut stack) = (Vec::new(), HashSet::new(), info.callers[fid as usize].clone());
        while let Some(c) = stack.pop() {
            if c == fid || !seen.insert(c) {
                continue;
            }
            let private = info.private.get(c as usize).copied().unwrap_or(false);
            if verified(c) && !(private && unproved(c)) {
                callers.push(c);
            } else {
                if verified(c) {
                    follow.push(c);
                }
                stack.extend(info.callers[c as usize].iter().copied());
            }
        }
        if callers.is_empty() {
            continue;
        }
        callers.sort_unstable();
        let again = run_jobs(&callers, opts.jobs, |c| {
            crate::timing::clocked(|| {
                guarded(prog, env, c, opts, || {
                    verify_following(prog, image, env, c, opts, &follow)
                })
            })
        });
        // (Whether the result is replaced may then depend on the clock: it says so.)
        let struck = again.iter().any(|o| o.1);
        let again: Vec<FuncOutcome> = again.into_iter().map(|o| o.0).collect();
        // A compiler can optimize the entire call away. For a private
        // Rust instance, require a successful replay that reached both
        // the helper's source body and its actual machine entry.
        let proved = again.iter().all(|o| o.report.status == Status::Proved);
        let reached = |o: &FuncOutcome| {
            o.bytes.contains(&addr)
                && o.cov
                    .iter()
                    .any(|&p| prog.cov_info.get(p as usize).is_some_and(|&(f, _)| f == fid))
        };
        if (bounded || rust) && !proved || rust && !again.iter().all(reached) {
            if struck {
                time_limited(&mut outs[i].report, true);
            }
            continue;
        }
        if again.iter().any(|o| matches!(o.report.status, Status::Mismatch(_))) {
            if struck {
                time_limited(&mut outs[i].report, true);
            }
            continue;
        }
        let names: Vec<String> = callers
            .iter()
            .map(|&c| prog.funcs[c as usize].name.to_string())
            .collect();
        if proved {
            let mut modulo: Vec<(String, String)> = Vec::new();
            let mut call_align: Vec<(String, u32)> = Vec::new();
            let mut widen_non_snan = true;
            // (What the callers' proofs rest on is what this one rests on: it is theirs.)
            let mut assumes: Vec<String> = Vec::new();
            let mut paths = 0;
            for (o, &c) in again.into_iter().zip(&callers) {
                paths += o.report.paths;
                for m in &o.report.modulo {
                    if !modulo.contains(m) {
                        modulo.push(m.clone());
                    }
                }
                for a in &o.report.assumes {
                    if !assumes.contains(a) {
                        assumes.push(a.clone());
                    }
                }
                merge_call_align(&mut call_align, &o.report.call_align);
                widen_non_snan &= safe_widening_calls(&o.report);
                match todo.iter().position(|&t| t == c).filter(|&k| open(k)) {
                    Some(k) => outs[k] = o,
                    None => {
                        outs[i].cov.extend(o.cov);
                        outs[i].bytes.extend(o.bytes);
                    }
                }
            }
            let r = &mut outs[i].report;
            r.status = Status::Proved;
            r.paths = paths;
            r.modulo = modulo;
            r.assumes = assumes;
            r.call_align = call_align;
            r.widen_non_snan = widen_non_snan;
            r.detail = None;
            r.given = Some(format!(
                "as called from {}: the compiler changed how this internal function is called",
                names.join(", ")
            ));
        } else {
            let r = &mut outs[i].report;
            r.status = Status::Inconclusive(format!(
                "an internal function the compiler may call in its own way: on its own it differs ({why}), and followed from its callers ({}) not all of them are proved",
                names.join(", ")
            ));
            if struck {
                time_limited(r, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// Every `thread_local` of the sources is in `THREAD_LOCALS`, and nothing else is: one
    /// that is added has to be given a place there, which is where it is asked what a
    /// verification that unwinds leaves in it (see `ThreadState`).
    #[test]
    fn every_thread_local_is_accounted_for() {
        fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).expect("read src").flatten() {
                let p = e.path();
                if p.is_dir() {
                    files(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut all = Vec::new();
        files(&src, &mut all);
        let opening = concat!("thread_local", "! {");
        let mut found: Vec<(String, String)> = Vec::new();
        for path in all {
            let text = std::fs::read_to_string(&path).expect("read a source file");
            let file = path.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
            let mut inside: Option<usize> = None;
            for line in text.lines() {
                let code = line.trim_start();
                let indent = line.len() - code.len();
                if code.starts_with("//") {
                    continue;
                }
                match inside {
                    None if code.starts_with(opening) => inside = Some(indent),
                    Some(at) if indent <= at && code.starts_with('}') => inside = None,
                    Some(_) => {
                        if let Some(rest) = code.strip_prefix("static ") {
                            let name: String = rest.chars().take_while(|c| *c != ':').collect();
                            found.push((file.clone(), name.trim().to_string()));
                        }
                    }
                    None => assert!(
                        !code.contains(concat!("thread_local", "!")),
                        "{file}: a thread_local this test does not read: {line}"
                    ),
                }
            }
        }
        found.sort();
        let listed: Vec<(String, String)> = (super::THREAD_LOCALS.iter())
            .map(|l| (l.0.to_string(), l.1.to_string()))
            .collect();
        assert_eq!(found, listed, "the thread_local of the sources, and `THREAD_LOCALS`");
        for l in super::THREAD_LOCALS {
            assert!(["state", "scope", "attempt", "count", "fixed"].contains(&l.2), "{l:?}");
        }
    }

    /// A run that unwinds leaves the thread as it found it (`ThreadState`): whatever the
    /// run had set, and for every way it can unwind.
    #[test]
    fn a_run_that_unwinds_leaves_the_thread_as_it_was() {
        use super::ThreadState;
        let other = || {
            let mut t = ThreadState::save();
            t.strictest ^= crate::c::exec::STRICT_ISO_ALIASING;
            t.order_seen ^= 1;
            t.contract_seen ^= 1;
            t.merged = (t.merged.0 + 1, t.merged.1 + 2);
            t.gave_up ^= true;
            t.culprit_why = Some("why".into());
            t.parted_at = Some(8);
            t.parted_site = None;
            t.unplaced ^= true;
            t.trial ^= true;
            t.unifying ^= true;
            t
        };
        std::thread::spawn(move || {
            let clean = ThreadState::save();
            assert_eq!(clean, ThreadState::default(), "a new thread");
            assert_ne!(other(), clean);
            // (At the cap on terms, for memory, and by a defect.)
            for way in 0..3 {
                let r = super::caught_limit(|| {
                    other().restore();
                    crate::c::exec::under_strictest(crate::c::exec::STRICT_NO_BUILTIN, || {
                        super::in_trial(|| {
                            crate::timing::clocked(|| match way {
                                0 => std::panic::panic_any(crate::term::MemoryLimit { cap: 1 }),
                                1 => std::panic::panic_any(crate::mem::Exhausted),
                                _ => panic!("a defect"),
                            })
                        })
                    })
                });
                assert!(r.is_err());
                assert_eq!(ThreadState::save(), clean, "way {way}");
            }
            // A state that is not the default one is put back as well (a function verified
            // within another), and a scope puts its own mode back when it is left so.
            other().restore();
            let within = ThreadState::save();
            let r = std::panic::catch_unwind(|| {
                crate::c::exec::under_strictest(0xff, || super::in_trial(|| panic!("a defect")))
            });
            assert!(r.is_err());
            assert_eq!(ThreadState::save(), within);
            assert!(super::caught_limit(|| ThreadState::default().restore()).is_ok());
            assert_eq!(
                ThreadState::save(),
                ThreadState::default(),
                "a run that ends keeps what it set"
            );
            // A job of the thread's own starts from nothing.
            other().restore();
            drop(super::start_job());
            assert_eq!(ThreadState::save(), clean);
        })
        .join()
        .expect("the checks");
    }

    /// What the clock struck in a run that unwinds is not lost, and what it had struck
    /// before is put back (`timing::clocked`).
    #[test]
    fn a_run_that_unwinds_keeps_what_the_clock_struck() {
        use crate::timing::{clock_state, clock_struck, clocked, restore_clock};
        std::thread::spawn(|| {
            for (before, during) in [(false, false), (true, false), (false, true), (true, true)] {
                restore_clock(before);
                let r = std::panic::catch_unwind(|| {
                    clocked(|| {
                        if during {
                            clock_struck();
                        }
                        std::panic::resume_unwind(Box::new(()))
                    })
                });
                assert!(r.is_err());
                assert_eq!(clock_state(), before || during, "{before} {during}");
            }
        })
        .join()
        .expect("the checks");
    }

    #[test]
    fn leaf_registers_independent_of_incoming_stack_words() {
        use super::{Image, code_keeps, untouched_leaf};
        let image = |words: &[u16]| {
            let bytes: Vec<_> = words.iter().copied().flat_map(u16::to_le_bytes).collect();
            Image::from_raw(&bytes, 0x1000, "00001000 T helper\n").unwrap()
        };
        // ldr r3,[r0]; add r3,r1; str r3,[r0]; bx lr
        let add = image(&[0x6803, 0x440b, 0x6003, 0x4770]);
        let kept = code_keeps(&add, &Default::default(), 0x1000, true);
        assert_eq!(kept.keep, 0x1007);
        assert_eq!(kept.untouched, kept.keep);
        // stmia r2!,{r0}; subs r2,#4; bx lr. Writeback counts even
        // when the symbolic proof sees the original value at return.
        let update = image(&[0xc201, 0x3a04, 0x4770]);
        let kept = code_keeps(&update, &Default::default(), 0x1000, true);
        assert_ne!(kept.keep & 4, 0);
        assert_eq!(kept.untouched, kept.keep & !4);
        for words in [
            &[0xb401, 0x600a, 0xbc01, 0x4770][..], // save r0; str r2,[r1]; restore r0
            &[0x9800, 0x4770],                     // load from caller's frame
            &[0x468e, 0x4770],                     // mov lr,r1
            &[0xd000, 0x2001, 0x4770],             // conditional branch
            &[0xbf08, 0x4770],                     // IT EQ; BXEQ LR
            &[0xf000, 0xf800, 0x4770],             // call
            &[0x6803],                             // no return
        ] {
            assert_eq!(untouched_leaf(&image(words), 0x1000, 0x100f), None, "{words:x?}");
        }
    }

    /// A loop can carry a frame address in r3 back to the entry. Treating
    /// this branch as a recursive call would reject it as an escaping address.
    #[test]
    fn branch_back_to_entry_keeps_the_loop_state() {
        use super::{Image, code_keeps};
        // mov r3,sp; subs r0,#1; bne 1000; bx lr
        let code = [0x466b, 0x3801, 0xd1fc, 0x4770];
        let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
        let image = Image::from_raw(&bytes, 0x1000, "00001000 T loop_fn\n").unwrap();
        assert_eq!(code_keeps(&image, &Default::default(), 0x1000, false).keep, 0x1006); // r1, r2, r12
    }

    #[test]
    fn verification_thread_stacks_and_names() {
        use super::{MAIN_STACK, WORKER_STACK, main_thread, run_jobs, verification_stack};
        for minimum in [MAIN_STACK, WORKER_STACK] {
            for value in [None, Some(""), Some("-1"), Some("8M"), Some("0"), Some("2097152")] {
                assert_eq!(verification_stack(minimum, value), minimum);
            }
            assert_eq!(verification_stack(minimum, Some("134217728")), 128 << 20);
        }
        let current = || std::thread::current().name().unwrap().to_owned();
        assert_eq!(main_thread().spawn(current).unwrap().join().unwrap(), "cverif-main");
        assert_eq!(run_jobs(&[0], 1, |_| current()), ["cverif-worker-1"]);
    }

    /// The program can supply a routine under a standard name. A
    /// fallback proof of its code must use the same deadline as the
    /// comparison against the reference implementation (#149).
    #[test]
    fn library_code_fallback_respects_both_deadlines() {
        use super::{CEnv, Duration, Image, Instant, LIBRARY_REFERENCE, Options, library_outcomes};
        let (_, code) = LIBRARY_REFERENCE.iter().find(|(name, _)| *name == "memcpy").unwrap();
        let bytes: Vec<_> = code.iter().flat_map(|h| h.to_le_bytes()).collect();
        let image = Image::from_raw(&bytes, 0x1000, "1000 T memcpy\n").unwrap();
        // Force the source comparison to fail. The actual bytes still
        // satisfy the contract and would rescue it with time remaining.
        let src = "void *memcpy(void *d, const void *s, unsigned n) { return d; }";
        let prog = crate::c::parse_text("app.c", src, &Default::default()).unwrap();
        let env = CEnv::new(&prog, &image);
        let fid = prog.funcs.iter().position(|f| &*f.name == "memcpy").unwrap() as u32;
        let code = [(fid, vec![0x1000])].into();
        let run = |opts: &Options| library_outcomes(&prog, &image, &code, &[fid], env.aliasing, opts, false)[0].0;
        assert!(run(&Options::default()));
        let mut opts = Options {
            deadline: Some(Instant::now()),
            ..Options::default()
        };
        assert!(!run(&opts));
        opts.deadline = None;
        opts.time_limit = Duration::ZERO;
        assert!(!run(&opts));
    }

    #[test]
    fn retries_share_the_function_deadline() {
        use super::{Duration, Instant, Options};
        let start = Instant::now();
        let limit = Duration::from_secs(12);
        let retry = start + Duration::from_secs(7);
        let mut opts = Options {
            time_limit: limit,
            ..Options::default()
        };
        for total in [None, Some(9), Some(20)] {
            opts.deadline = total.map(|secs| start + Duration::from_secs(secs));
            let first = opts.for_function(start);
            let expected = start + Duration::from_secs(total.unwrap_or(12).min(12));
            assert_eq!(first.deadline_for(retry), Some(expected));
            assert_eq!(first.for_function(retry).deadline_for(expected), Some(expected));
        }
    }

    #[test]
    fn clone_trials_leave_time_for_the_runtime_queue() {
        use super::{Duration, Instant, clone_trial_deadline};
        let now = Instant::now();
        let end = now + Duration::from_secs(10);
        // The trials of six clones take two turns of four threads, the 31 source
        // functions eight.
        let first = clone_trial_deadline(now, end, 6, 31, 4);
        assert_eq!(first - now, Duration::from_secs(2));
        // (No clone: no time.)
        assert_eq!(clone_trial_deadline(now, end, 0, 31, 4), now);
        assert_eq!(clone_trial_deadline(end, end, 1, 1, 1), end);
    }

    /// The trials of the clones run side by side, and find the same on any number of
    /// threads.  (No clock: the first test only ends once four trials are in progress at
    /// the same time, which trials made one after the other never are.)
    #[test]
    fn clone_trials_run_on_the_worker_threads() {
        use super::{Trial, clone_trials};
        use std::sync::{Condvar, Mutex};
        let whole = vec![vec![None]; 4];
        let (inside, all) = (Mutex::new(0), Condvar::new());
        let found = clone_trials(&whole, 4, |_, _| {
            let mut n = inside.lock().unwrap();
            *n += 1;
            all.notify_all();
            let (n, late) = all
                .wait_timeout_while(n, std::time::Duration::from_secs(120), |n| *n < 4)
                .unwrap();
            assert!(!late.timed_out(), "only {} of 4 trials were started together", *n);
            Trial::Fits
        });
        assert_eq!(found, vec![Trial::Fits; 4]);
    }

    #[test]
    fn clone_trials_find_the_same_on_any_number_of_threads() {
        use super::{Trial, clone_trials};
        use std::sync::Mutex;
        // (Clone, the interfaces it has, and how the trial of each ends.)
        let interfaces = vec![
            vec![None],
            vec![None, Some(1), Some(0)],
            vec![None, Some(2), Some(1), Some(0)],
            vec![None, Some(0)],
            vec![None, Some(1), Some(0)],
        ];
        let ends = |i: usize, dropped: Option<u32>| match (i, dropped) {
            (0, _) | (1, Some(0)) | (4, Some(1)) => Trial::Fits,
            (3, Some(0)) | (4, None) => Trial::Open,
            _ => Trial::Fails,
        };
        let want = vec![Trial::Fits, Trial::Fits, Trial::Fails, Trial::Open, Trial::Fits];
        for jobs in [1, 2, 3, 16] {
            let tried = Mutex::new(Vec::new());
            let found = clone_trials(&interfaces, jobs, |i, dropped| {
                tried.lock().unwrap().push((i, dropped));
                ends(i, dropped)
            });
            assert_eq!(found, want, "{jobs} threads");
            let tried = tried.into_inner().unwrap();
            // A clone that fits with every parameter passed is tried under nothing else,
            // and no interface is tried twice.
            assert_eq!(tried.iter().filter(|t| t.0 == 0).count(), 1, "{jobs} threads");
            let mut once = tried.clone();
            once.sort_unstable();
            once.dedup();
            assert_eq!(once.len(), tried.len(), "{jobs} threads");
            // Every interface of a clone that fits none is tried.
            assert_eq!(tried.iter().filter(|t| t.0 == 2).count(), 4, "{jobs} threads");
        }
    }

    /// The other functions only take the workers that the checks of the first part leave
    /// idle, and every worker once it is over.
    #[test]
    fn other_functions_take_the_workers_the_first_part_leaves_idle() {
        use super::{Spare, Work};
        // How many other functions start now (and give them back).
        let taken = |spare: &Spare| {
            let mut n = 0;
            loop {
                let s = spare.state();
                if s.others == 0 || s.running >= spare.room(&s) {
                    break;
                }
                drop(s);
                assert!(matches!(spare.next(), Some(Work::Other(_))));
                n += 1;
            }
            for _ in 0..n {
                spare.put(None);
            }
            spare.state().others += n;
            n
        };
        let spare = Spare::new(8, 100);
        // (Between its rounds the first part keeps half of the workers, for the checks of
        // its next round: those never wait for a function already started.)
        assert_eq!(taken(&spare), 4);
        spare.state().pending = 6;
        assert_eq!(taken(&spare), 2);
        spare.state().pending = 5;
        assert_eq!(taken(&spare), 3);
        spare.state().pending = 4;
        assert_eq!(taken(&spare), 4);
        // A round of more checks than workers leaves none, until its last ones.
        spare.state().pending = 17;
        assert_eq!(taken(&spare), 0);
        spare.state().pending = 5;
        assert_eq!(taken(&spare), 3);
        spare.state().pending = 0;
        spare.release();
        assert_eq!(taken(&spare), 8);
        // One thread: nothing else is started while the first part runs.
        let one = Spare::new(1, 100);
        assert_eq!(taken(&one), 0);
        one.release();
        assert_eq!(taken(&one), 1);
    }

    /// One pool of workers makes the checks of the first part and verifies the other
    /// functions: never more jobs in progress than workers, the checks before the others,
    /// every job once, and the results of a round in the order of its checks.
    #[test]
    fn one_pool_makes_the_checks_and_the_other_functions() {
        use super::Spare;
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        for (threads, others) in [(1, 5), (2, 9), (4, 40), (8, 3), (4, 0)] {
            let spare = Spare::new(threads, others);
            let (now, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let (others_now, others_most_first) = (AtomicUsize::new(0), AtomicUsize::new(0));
            let first = std::sync::atomic::AtomicBool::new(true);
            let job = |other: bool| {
                let n = now.fetch_add(1, SeqCst) + 1;
                most.fetch_max(n, SeqCst);
                if other {
                    let n = others_now.fetch_add(1, SeqCst) + 1;
                    if first.load(SeqCst) {
                        others_most_first.fetch_max(n, SeqCst);
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
                if other {
                    others_now.fetch_sub(1, SeqCst);
                }
                now.fetch_sub(1, SeqCst);
            };
            let done: Vec<AtomicUsize> = (0..others).map(|_| AtomicUsize::new(0)).collect();
            let ids = std::sync::Mutex::new(std::collections::HashSet::new());
            std::thread::scope(|s| {
                let workers: Vec<_> = (0..threads)
                    .map(|_| {
                        s.spawn(|| {
                            spare.serve(|i| {
                                ids.lock().unwrap().insert(std::thread::current().id());
                                job(true);
                                done[i].fetch_add(1, SeqCst);
                            })
                        })
                    })
                    .collect();
                for round in [3usize, 0, 17, 1] {
                    let r = spare.checks(round, |i| {
                        ids.lock().unwrap().insert(std::thread::current().id());
                        job(false);
                        i * 10 + round
                    });
                    assert_eq!(r, (0..round).map(|i| i * 10 + round).collect::<Vec<_>>());
                }
                first.store(false, SeqCst);
                spare.release();
                // (After the first part a round is made by its caller: no worker is promised.)
                assert_eq!(spare.checks(2, |i| i), [0, 1]);
                for w in workers {
                    w.join().unwrap();
                }
                spare.finish();
            });
            assert!(most.load(SeqCst) <= threads, "{threads} workers: {most:?} jobs at once");
            assert!(others_most_first.load(SeqCst) <= threads / 2, "{threads} workers");
            assert!(done.iter().all(|d| d.load(SeqCst) == 1), "every other function once");
            // (Every job ran on a worker: nothing else was started.)
            assert!(ids.lock().unwrap().len() <= threads);
        }
    }

    /// A check that panics ends its round with that panic, once the checks in progress are
    /// over; so does another function, where the workers are joined.
    #[test]
    fn a_panic_in_the_pool_is_raised_where_the_pool_is_used() {
        use super::Spare;
        let quiet = |f: &mut dyn FnMut()| std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        let spare = Spare::new(2, 3);
        std::thread::scope(|s| {
            let workers: Vec<_> = (0..2).map(|_| s.spawn(|| spare.serve(|_| ()))).collect();
            let r = quiet(&mut || {
                spare.checks(4, |i| {
                    if i == 1 {
                        std::panic::resume_unwind(Box::new("check"));
                    }
                });
            });
            assert_eq!(*r.unwrap_err().downcast::<&str>().unwrap(), "check");
            // (The pool still works.)
            assert_eq!(spare.checks(3, |i| i + 1), [1, 2, 3]);
            spare.release();
            for w in workers {
                w.join().unwrap();
            }
        });
        let spare = Spare::new(2, 3);
        std::thread::scope(|s| {
            let workers: Vec<_> = (0..2)
                .map(|_| s.spawn(|| spare.serve(|_| std::panic::resume_unwind(Box::new("other")))))
                .collect();
            spare.release();
            for w in workers {
                w.join().unwrap();
            }
        });
        let r = quiet(&mut || spare.finish());
        assert_eq!(*r.unwrap_err().downcast::<&str>().unwrap(), "other");
    }

    #[test]
    fn runtime_proofs_start_before_application_work() {
        use super::{LibraryJob, run_scheduled};
        let order = std::sync::Mutex::new(Vec::new());
        let record = |id| {
            order.lock().unwrap().push(id);
            id
        };
        let routine = LibraryJob {
            symbol: 1,
            timing: false,
        };
        let (source, early) = run_scheduled(&[2, 4, 3], 1, false, u64::from, record, &[routine], |job| {
            Some(record(job.symbol))
        });
        assert_eq!(std::mem::take(&mut *order.lock().unwrap()), [1, 4, 3, 2]);
        assert_eq!(source, [2, 4, 3]);
        // With a run deadline the cheapest application work starts first (#181).
        let (source, _) = run_scheduled(&[2, 4, 3], 1, true, u64::from, record, &[routine], |job| {
            Some(record(job.symbol))
        });
        assert_eq!(order.into_inner().unwrap(), [1, 2, 3, 4]);
        assert_eq!(source, [2, 4, 3]);
        assert_eq!(early[&routine], Some(1));
        assert!(!early.contains_key(&LibraryJob {
            timing: true,
            ..routine
        }));
    }

    /// A deadline reached while checking callers leaves no time to run
    /// any job missing from the initial queue. Check the exact keys the
    /// callers request, including a timing check under an alias (#149).
    #[test]
    fn runtime_queue_covers_late_timing_and_contract_requests() {
        use super::{CEnv, Image, Options, library_jobs};
        let image = Image::from_raw(
            &[0; 16],
            0x1000,
            "1000 T memcpy\n1002 T bzero\n1002 T explicit_bzero\n1004 T __aeabi_uldivmod\n\
             1006 T abs\n1008 T __gnu_cmse_nonsecure_call\n100a T strcmp\n",
        )
        .unwrap();
        let prog = crate::c::parse_text("app.c", "void entry(void) {}", &Default::default()).unwrap();
        let env = CEnv::new(&prog, &image);
        let mut opts = Options::default();
        opts.ct.funcs.push(("entry".into(), vec![]));
        opts.ct_spec = Some(crate::ct::Spec::new(&prog, &image, &[], &opts.ct).unwrap().into());
        let early = library_jobs(&prog, &image, &env, &opts, None, &Default::default());
        let relied = ["__aeabi_uldivmod", "__gnu_cmse_nonsecure_call"]
            .map(String::from)
            .into();
        let timed = ["memcpy", "explicit_bzero", "abs"].into();
        let late = library_jobs(&prog, &image, &env, &opts, Some(&relied), &timed);
        let key = |j: &super::LibraryJob| (image.symbols[j.symbol as usize].name.as_str(), j.timing);
        for job in &late {
            assert!(early.contains(job), "missing early proof for {:?}", key(job));
        }
        for name in timed {
            assert!(late.iter().map(key).any(|k| k == (name, true)));
        }
        for name in &relied {
            assert!(late.iter().map(key).any(|k| k == (name.as_str(), false)));
        }
        // An unrelated mark does not add timing claims or unused helpers
        // to the report. Ordinary calls still get a separate plain check.
        let plain = library_jobs(
            &prog,
            &image,
            &env,
            &opts,
            Some(&Default::default()),
            &Default::default(),
        );
        assert!(plain.iter().all(|j| early.contains(j) && !j.timing));
        assert!(plain.iter().map(key).any(|k| k == ("memcpy", false)));
        assert!(!plain.iter().map(key).any(|(n, _)| relied.contains(n)));
        assert!(!early.iter().map(key).any(|k| k == ("strcmp", true)));
    }

    /// A focused run can use its entire deadline on the selected functions or
    /// their timing checks. Queue the exact dependencies up front, including a
    /// jump through a wrapper, a linker stub and another copy of the caller.
    #[test]
    fn focused_runtime_queue_follows_calls_and_tail_jumps() {
        use super::{CEnv, Duration, Image, Instant, Options, library_jobs, priority_library_jobs};
        let code = [
            0xf000u16, 0xf806, // 1000 bl 1010 (memcpy)
            0xf000, 0xf806, // 1004 bl 1014 (__aeabi_uldivmod)
            0xe000, 0x4770, // 1008 b 100c (wrapper)
            0xe005, 0x4770, // 100c b 101a (stub for explicit_bzero)
            0x4770, 0x4770, 0x4770, 0x4770, 0x4770, 0x4770, 0xe7ff, 0x4770, // 101c b 101e (abs)
        ];
        let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
        let image = Image::from_raw(
            &bytes,
            0x1000,
            "1000 T entry\n100c T wrapper\n1010 T memcpy\n1012 T bzero\n\
             1014 T __aeabi_uldivmod\n1016 T __aeabi_ldivmod\n1018 T strcmp\n101a T explicit_bzero\n\
             101c T copy\n101e T abs\n",
        )
        .unwrap();
        let prog = crate::c::parse_text("app.c", "void entry(void) {}", &Default::default()).unwrap();
        let mut env = CEnv::new(&prog, &image);
        let entry = prog.funcs.iter().position(|f| &*f.name == "entry").unwrap() as u32;
        env.copies.insert(0x101c, entry);
        env.veneers.insert(0x101a, 0x1012);
        let mut opts = Options {
            only: ["entry", "strcmp"].map(String::from).into(),
            ..Default::default()
        };
        opts.ct.funcs.push(("entry".into(), vec![]));
        opts.ct_spec = Some(crate::ct::Spec::new(&prog, &image, &[], &opts.ct).unwrap().into());
        assert!(priority_library_jobs(&prog, &image, &env, &opts, &[entry]).is_empty());
        opts.deadline = Some(Instant::now() + Duration::from_secs(1));
        let early = priority_library_jobs(&prog, &image, &env, &opts, &[entry]);
        let relied = ["__aeabi_uldivmod", "memcpy"].map(String::from).into();
        let timed = ["explicit_bzero", "bzero", "abs"].into();
        let late = library_jobs(&prog, &image, &env, &opts, Some(&relied), &timed);
        assert_eq!(late.len(), 6);
        for job in late {
            assert!(
                early.contains(&job),
                "missing {}",
                image.symbols[job.symbol as usize].name
            );
        }
        let has = |name, timing| {
            early
                .iter()
                .any(|j| image.symbols[j.symbol as usize].name == name && j.timing == timing)
        };
        assert!(has("memcpy", true));
        assert!(!has("__aeabi_ldivmod", false));
    }

    #[test]
    fn signed_and_unsigned_quotients_need_the_same_nonnegative_dividend() {
        use super::{Ctx, Limits, same_nonnegative_quotient};

        let mut ctx = Ctx::new(Limits::default());
        let x = ctx.tm.sym("x", 32);
        let y = ctx.tm.sym("y", 32);
        let k = ctx.tm.konst(32, 1000);
        let source = ctx.tm.sdiv(x, k);
        let binary = ctx.tm.udiv(x, k);
        let other = ctx.tm.udiv(y, k);
        let d = ctx.tm.konst(32, 500);
        let changed = ctx.tm.udiv(x, d);

        assert!(!same_nonnegative_quotient(&mut ctx, source, binary));
        let zero = ctx.tm.konst(32, 0);
        let negative = ctx.tm.slt(x, zero);
        let nonnegative = ctx.tm.not(negative);
        ctx.assume(nonnegative).unwrap();
        assert!(same_nonnegative_quotient(&mut ctx, source, binary));
        assert!(!same_nonnegative_quotient(&mut ctx, source, other));
        assert!(!same_nonnegative_quotient(&mut ctx, source, changed));
        let same = ctx.tm.eq(x, y);
        ctx.assume(same).unwrap();
        assert!(same_nonnegative_quotient(&mut ctx, source, other));
    }

    #[test]
    fn conditional_byte_loads_need_every_store_to_miss() {
        use super::{Ctx, Limits, Stop, prove_eq, same_unaliased_loads};

        // A halfword whose high byte may have been overwritten. The offsets
        // straddle zero, and both endpoints are possible overwrites.
        for offset in [-5i32, -4, -1, 0, 3, 4] {
            let mut ctx = Ctx::new(Limits::default());
            ctx.rust_seen = true;
            let a = ctx.tm.sym("a", 32);
            let b = ctx.tm.sym("b", 32);
            let delta = ctx.tm.sym("delta", 32);
            let addr = ctx.tm.add_const(a, 1);
            let mut hi = ctx.tm.load(0, addr, 1);
            let new = ctx.tm.konst(8, 42);
            for d in -4i32..=3 {
                let k = ctx.tm.konst(32, d as u64);
                let guard = ctx.tm.eq(delta, k);
                hi = ctx.tm.ite(guard, new, hi);
            }
            let lo = ctx.tm.load(0, a, 1);
            let value = ctx.tm.concat(hi, lo);
            let expected = ctx.tm.load(0, b, 2);
            let later = ctx.tm.load(1, b, 2);
            let k = ctx.tm.konst(32, offset as u64);
            let fixed = ctx.tm.eq(delta, k);
            ctx.assume(fixed).unwrap();
            assert!(!same_unaliased_loads(&mut ctx, value, expected));
            let same = ctx.tm.eq(a, b);
            ctx.assume(same).unwrap();
            assert!(!same_unaliased_loads(&mut ctx, value, later));
            let hit = (-4..=3).contains(&offset);
            assert_eq!(same_unaliased_loads(&mut ctx, value, expected), !hit);
            let result = prove_eq(&mut ctx, value, expected, "halfword");
            if hit {
                assert!(matches!(result, Err(Stop::Mismatch(..))));
            } else {
                result.unwrap();
            }
        }
    }

    #[test]
    fn division_depends_on_one_read() {
        use super::{Ctx, Limits, T, same_quotient_inputs};

        let mut ctx = Ctx::new(Limits::default());
        let a = ctx.tm.sym("a", 32);
        let b = ctx.tm.sym("b", 32);
        let byte = ctx.tm.load(0, a, 1);
        let other = ctx.tm.load(0, b, 1);
        let later = ctx.tm.load(1, b, 1);
        let word = ctx.tm.load(0, b, 2);
        let quotient = |ctx: &mut Ctx, v: T, d| {
            let k = ctx.tm.konst(ctx.tm.width(v), d);
            ctx.tm.udiv(v, k)
        };
        let source = quotient(&mut ctx, byte, 3);
        let binary = quotient(&mut ctx, other, 3);
        let stale = quotient(&mut ctx, later, 3);
        let wide = quotient(&mut ctx, word, 3);
        let low = ctx.tm.trunc(wide, 8);
        let changed = quotient(&mut ctx, other, 5);

        // Knowing only that the formulas use the same divisor is insufficient.
        assert!(!same_quotient_inputs(&mut ctx, source, binary));
        let same = ctx.tm.eq(a, b);
        ctx.assume(same).unwrap();
        assert!(same_quotient_inputs(&mut ctx, source, binary));
        assert!(!same_quotient_inputs(&mut ctx, source, stale));
        assert!(!same_quotient_inputs(&mut ctx, source, low));
        assert!(!same_quotient_inputs(&mut ctx, source, changed));
    }

    /// An outcome a wall-clock deadline may have decided (here: a solver query stopped by it,
    /// which leaves no `time limit` of its own in the outcome) says `time limit`, so that the
    /// cache does not keep it; a proof and an outcome the clock did not touch are as they were.
    #[test]
    fn an_outcome_the_clock_may_have_decided_says_so() {
        use super::{FuncOutcome, FuncReport, Status};
        let outcome = |status: Status| FuncOutcome {
            report: FuncReport {
                name: "f".into(),
                addr: 0,
                size: 0,
                status,
                paths: 0,
                undefined_paths: 0,
                millis: 0,
                sat_calls: 0,
                conflicts: 0,
                work: 0,
                detail: None,
                modulo: Vec::new(),
                unconditional: false,
                cached: false,
                assumes: Vec::new(),
                given: None,
                hazards: Vec::new(),
                assembly: false,
                library: None,
                library_pending: None,
                given_align: 1,
                call_align: Vec::new(),
                given_no_snan: false,
                widen_non_snan: false,
                note: None,
                no_snan: false,
                constant_time: None,
                cert: Default::default(),
            },
            cov: Default::default(),
            bytes: Default::default(),
        };
        let struck = |status: Status| {
            super::clock_labelled(|| {
                crate::timing::clock_struck();
                outcome(status)
            })
            .report
            .status
        };
        assert_eq!(
            struck(Status::Bounded("work limit; 3 paths proved".into())),
            Status::Bounded("time limit; work limit; 3 paths proved".into())
        );
        let s = struck(Status::Inconclusive("the prover gave up".into()));
        assert!(
            matches!(&s, Status::Inconclusive(w) if w.starts_with("the prover gave up") && w.contains("time limit")),
            "{s:?}"
        );
        assert_eq!(struck(Status::Proved), Status::Proved);
        assert_eq!(
            struck(Status::Bounded("time limit; 2 paths proved".into())),
            Status::Bounded("time limit; 2 paths proved".into())
        );
        let calm = super::clock_labelled(|| outcome(Status::Bounded("work limit; 3 paths proved".into())));
        assert_eq!(calm.report.status, Status::Bounded("work limit; 3 paths proved".into()));
        // (Nested: the enclosing run sees what struck in the inner one.)
        let (_, outer) = crate::timing::clocked(|| struck(Status::Proved));
        assert!(outer);
    }

    /// An ill-formed term is reported where it was built, not where the constructor checks
    /// it, with the functions that led there.
    #[test]
    fn ill_formed_term_names_its_caller() {
        let what = super::caught(|| {
            let mut tm = crate::term::Terms::new();
            let byte = tm.konst(8, 0x5a);
            tm.extract(byte, 0, 32)
        })
        .expect_err("a 32-bit slice of a byte is refused");
        assert!(what.contains("bits 0..32 taken from a 8-bit value"), "{what}");
        assert!(
            what.contains(concat!(" at ", file!(), ":")),
            "the caller's place: {what}"
        );
        assert!(!what.contains("term.rs"), "not the constructor's: {what}");
        let chain = super::call_chain("   3: cverif::c::exec::load\n   4: cverif::verify::caught::<x>\n");
        assert_eq!(chain, ", called from c::exec::load");
    }
}
