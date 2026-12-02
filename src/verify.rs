//! Equivalence driver: for every source function present in the binary, explores
//! all paths of the C function and of the machine code under the same symbolic
//! inputs and proves that every observable effect is identical.

use crate::c::ast::{Program, Type, VOID};
use crate::c::exec::INDIRECT;
use crate::c::exec::asm::svc_regs;
use crate::c::exec::{CEnv, CExec};
use crate::hardfp::Word;
use crate::image::{Image, SymKind};
use crate::sym::{ArgLoc, Ctx, Event, Exposed, Limits, Mem, R, Stop, WordLoc, Write, arg_locs, arg_words};
use crate::term::{Env, T};
use crate::thumb::exec::{Callee, Exit, Machine, image_init};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

mod ct_hooks;
mod loops;
mod recursion;
use ct_hooks::{ct_event, ct_helper};

#[derive(Clone, Debug)]
pub struct Options {
    pub limits: Limits,
    /// Verify only these functions (all when empty).
    pub only: Vec<String>,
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
    /// Cap on the number of terms per function (memory guard).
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
    /// Assume that memory is only ever accessed with one type (no storage is reused for
    /// another type by storing to it): what compilers that do not implement the C rule
    /// for allocated storage rely on when they reorder two stores of different types.
    pub typed_memory: bool,
    /// Certify every UNSAT answer: the solver logs a clausal proof and the independent
    /// checker of [`crate::certify`] must accept it (`--certify`; on by default when the
    /// environment variable `CVERIF_CERTIFY` is set).  A function for which a check fails is
    /// `INCONCLUSIVE`, never `PROVED`.
    pub certify: bool,
    /// Assumption `no-snan`: floating-point values that enter from outside (parameters,
    /// memory, results of external calls, volatile reads) are not signalling NaNs; quiet NaNs
    /// remain possible.  Off by default.
    pub no_snan: bool,
    /// Constant-time verification: what the command line marks (see `crate::ct`).
    pub ct: crate::ct::Options,
    /// What the program and the command line mark, located in the image (set by `verify_with`).
    pub ct_spec: Option<std::sync::Arc<crate::ct::Spec>>,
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
            only: Vec::new(),
            time_limit: Duration::from_secs(300),
            jobs: 0,
            work_limit: 500_000,
            max_terms: 20_000_000,
            dump: 0,
            deadline: None,
            modular: true,
            typed_memory: false,
            check_solver: false,
            certify: certify_by_default(),
            mmio: DEFAULT_MMIO.to_vec(),
            no_snan: false,
            ct: Default::default(),
            ct_spec: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// How the result was obtained when not by symbolic execution (e.g. "by identity with the
    /// asm text" for a naked function).
    pub note: Option<String>,
    /// The `no-snan` assumption was applied: the function reads floating-point values from
    /// outside, and those were taken not to be signalling NaNs.
    pub no_snan: bool,
    /// For a function marked constant time: what was established about its timing.
    pub constant_time: Option<crate::ct::Outcome>,
}

/// An `asm` statement whose instructions could all be written in C.
#[derive(Clone, Debug, PartialEq, Eq)]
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
pub struct Report {
    pub funcs: Vec<FuncReport>,
    /// Source coverage points: (proved, total).
    pub src: (usize, usize),
    /// Code bytes of the binary: (proved, total).
    pub bin: (usize, usize),
    /// Binary functions that no verified path reaches: (name, size).
    pub unmatched: Vec<(String, u32)>,
    /// Source functions that have no symbol in the binary and were not reached through a caller.
    pub absent: Vec<String>,
    /// Initialised data that differs between source and binary.
    pub data_issues: Vec<String>,
    /// Number of source-defined objects whose initial contents were compared.
    pub data_checked: usize,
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
}

/// One source coverage point and whether a proved path goes through it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SrcPoint {
    pub file: String,
    pub line: u32,
    pub func: String,
    pub proved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    /// Zero as soon as anything provably differs.
    pub fn score(&self) -> f64 {
        if self.has_mismatch() {
            return 0.0;
        }
        50.0 * (self.src_coverage() + self.bin_coverage())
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

/// Stack words of variable arguments modelled for a variadic function under verification.
const VA_STACK_WORDS: u32 = 8;

struct Job<'a> {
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
    args: Vec<T>,
    stack_args: Vec<(u32, T)>,
    /// Structure arguments: (the C-side object, the words the caller passed).
    struct_args: Vec<(T, Vec<T>)>,
    /// Caller-provided memory for a structure result.
    ret_slot: Option<T>,
    lr0: T,
    mmio: &'a [(u32, u32)],
    /// Source-defined functions whose calls are events on both sides (see `callable`).
    opaque: std::sync::Arc<Vec<bool>>,
    /// The same by name (the names are unique among the functions of the image).
    opaque_names: HashMap<String, u32>,
    /// Calls are compared as events wherever possible, instead of following every callee.
    modular: bool,
    /// The solver's answers are certified (`Options::certify`).
    certify: bool,
    /// The opaque function (if any) behind each event of the source on the current path,
    /// and how many events the binary has matched: says which callee to follow instead
    /// when the comparison fails.
    trace: std::cell::RefCell<(Vec<Option<u32>>, usize)>,
    /// An opaque function the binary called where the source calls something else or nothing
    /// (a loop back to the function's own entry, a callee inlined in the source's callee).
    stray: std::cell::Cell<Option<u32>>,
    /// The targets of the source's calls through pointers on the current path, by event.
    targets: std::cell::RefCell<Vec<(usize, T)>>,
    /// Every opaque function some path of the source called.
    used: std::cell::RefCell<BTreeSet<u32>>,
    /// The call being matched is to another entry point of the library function the source
    /// calls: how the two relate.
    call_map: std::cell::RefCell<Option<CallMap>>,
    /// What the paths explored so far do to the stack frame after calls that may return twice.
    rt: std::cell::RefCell<Vec<RtPath>>,
    /// Routines written in assembly: the caller-saved registers each provably leaves alone.
    asm_keeps: std::cell::RefCell<HashMap<u32, u16>>,
    /// Recursive calls have the value the binary's code computes (see `CExec::machine_model`).
    self_model: bool,
    /// Constant-time obligations, for a function marked constant time.
    ct: Option<std::rc::Rc<std::cell::RefCell<crate::ct::Checker>>>,
}

/// A library entry point the binary calls in place of the function the source calls.
#[derive(Clone, Debug)]
struct CallMap {
    /// For each argument of the source's call, its position among the binary's arguments
    /// (which are all single words).
    pos: Vec<usize>,
    /// The entry point returns nothing: the binary cannot use the function's result.
    void: bool,
}

impl CallMap {
    /// The entry point `name` when the source calls `plain` with `n` arguments.
    fn of(name: &str, plain: &str, n: usize) -> Option<CallMap> {
        let aeabi = |stem: &str| {
            name.strip_prefix(stem)
                .is_some_and(|rest| matches!(rest, "" | "4" | "8"))
        };
        let (pos, void): (Vec<usize>, bool) = match plain {
            "memcpy" if n == 3 && aeabi("__aeabi_memcpy") => (vec![0, 1, 2], true),
            "memmove" if n == 3 && aeabi("__aeabi_memmove") => (vec![0, 1, 2], true),
            // `__aeabi_memset(dest, n, c)`.
            "memset" if n == 3 && aeabi("__aeabi_memset") => (vec![0, 2, 1], true),
            _ => {
                // `__snprintf_chk(s, n, flag, size of s, format, ...)`.
                let fortified = name.strip_prefix("__").and_then(|p| p.strip_suffix("_chk"));
                let &(_, at) = FORTIFIED_PRINTF
                    .iter()
                    .find(|f| f.0 == plain && fortified == Some(plain))?;
                ((0..n).map(|i| if i < at { i } else { i + 2 }).collect(), false)
            }
        };
        Some(CallMap { pos, void })
    }
}

impl Job<'_> {
    /// The opaque callee whose treatment as an event most likely made the current path
    /// fail: the one the binary was expected to call next, or else the last one it called.
    fn culprit(&self, ctx: &mut Ctx) -> Option<u32> {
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

/// Functions a caller may treat as an observable call instead of following their code: the
/// source defines them, the binary has their code under a symbol of exactly that name (not
/// a clone the compiler specialised, whose interface differs), and no other function symbol
/// shares the name.  Each is verified on its own against the standard calling convention.
fn callable(prog: &Program, image: &Image, env: &CEnv) -> Vec<bool> {
    let mut count: HashMap<&str, u32> = HashMap::new();
    let mut at: HashMap<u32, &str> = HashMap::new();
    for s in image.symbols.iter().filter(|s| s.kind == SymKind::Func) {
        *count.entry(s.name.as_str()).or_default() += 1;
        at.entry(s.addr).or_insert(s.name.as_str());
    }
    prog.funcs
        .iter()
        .enumerate()
        .map(|(fid, f)| {
            f.body.is_some()
                && f.ty.proto
                && env.func_addr[fid].is_some_and(|a| at.get(&a) == Some(&&*f.name))
                && count.get(&*f.name) == Some(&1)
        })
        .collect()
}

/// The caller-saved registers that the routine at `addr`, written in assembly, leaves as it
/// found them, as a bit mask.
///
/// A compiler that sees the routine in the same translation unit knows from the clobber lists
/// of its assembly statements which registers survive a call to it, and its callers rely on
/// that (gcc's `-fipa-ra`).  The registers counted here are those the routine's actual code
/// leaves unchanged on its one path from entry to return; a routine that branches on its
/// inputs, calls out or cannot be followed keeps nothing.
///
/// With `certify`, the solver's answers on the way are checked like those of a proof: a
/// rejected one is no answer, and the routine then keeps nothing.
fn asm_keeps(image: &Image, addr: u32, certify: bool) -> u16 {
    let mut ctx = Ctx::new(Limits::default());
    if certify {
        ctx.prover = crate::bv::Prover::configured(false, true);
    }
    let mut regs = [0 as T; 16];
    for (i, r) in regs.iter_mut().enumerate().take(13) {
        *r = ctx.named_sym(&format!("r{i}"), 32);
    }
    regs[13] = ctx.private_base("SP0");
    regs[14] = ctx.named_sym("LR0", 32);
    regs[15] = ctx.tm.konst(32, 0);
    let mut m = Machine::new(&mut ctx, addr, regs);
    m.set_profile(image);
    let classify = |_: u32| Callee::External("?".into());
    match m.run(&mut ctx, image, regs[14], &classify) {
        Ok(Exit::Return) if ctx.decisions.is_empty() && m.regs[13] == regs[13] => [0usize, 1, 2, 3, 12]
            .into_iter()
            .filter(|&i| m.regs[i] == regs[i])
            .fold(0, |mask, i| mask | 1 << i),
        _ => 0,
    }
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
///   function; a function for which it fails (a `volatile` local kept across the jump, or a
///   compiler unaware of the second return reusing a slot) is not reported as proved.
struct RtPath {
    /// Address the call returns to.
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

/// Record what a finished path did to the frame after each call that may return twice.
fn record_rt(
    ctx: &mut Ctx,
    job: &Job,
    m: &Machine,
    esc: &Escapes,
    sites: &[(u32, usize, String, Option<T>)],
    k: usize,
) {
    let Some(trace) = &m.trace else { return };
    for (site, start, name, ret) in sites {
        let reader = match ret {
            Some(r) => {
                let z = ctx.tm.konst(ctx.tm.width(*r), 0);
                let zero = ctx.tm.eq(*r, z);
                !ctx.implied(zero)
            }
            None => true,
        };
        let mut p = RtPath {
            site: *site,
            name: name.clone(),
            reads: Vec::new(),
            reads_unknown: false,
            writes: Vec::new(),
            writes_unknown: false,
            freed: i64::MIN,
        };
        let mut written: Vec<(i64, i64)> = Vec::new();
        for a in &trace[*start..] {
            match (a.write, a.off) {
                // A later call (see `mark_call`): the stack pointer there.
                (true, Some(o)) if a.size == 0 => p.freed = p.freed.max(o),
                (true, Some(o)) => {
                    written.push((o, o + a.size as i64));
                    if (a.ev as usize) < k {
                        p.writes.push((o, a.size));
                    }
                }
                (true, None) => p.writes_unknown |= (a.ev as usize) < k,
                (false, Some(o)) => {
                    let end = o + a.size as i64;
                    // Contents of objects the callee can reach are unknown-but-equal in the model.
                    let escaped = esc.map.values().any(|&(_, d, size)| o >= d && end <= d + size as i64);
                    if reader && !escaped && !written.iter().any(|&(lo, hi)| o >= lo && end <= hi) {
                        p.reads.push((o, a.size));
                    }
                }
                (false, None) => p.reads_unknown |= reader,
            }
        }
        job.rt.borrow_mut().push(p);
    }
}

/// Does some path read, after a call that may return twice, a stack slot that a path
/// overwrites between the first return and a later call?
fn rt_conflict(paths: &[RtPath]) -> Option<String> {
    for p in paths {
        let same = || paths.iter().filter(|q| q.site == p.site);
        let any_write = same().any(|q| q.writes_unknown || !q.writes.is_empty());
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

/// The memory the caller provides for a structure result ends with the structure: the binary
/// must not store past it.
fn check_result_slot(ctx: &mut Ctx, job: &Job, m: &Machine) -> R<()> {
    let Some(slot) = job.ret_slot else { return Ok(()) };
    let Some(log) = m.mem.private.get(&slot) else {
        return Ok(());
    };
    let f = &job.prog.funcs[job.fid as usize];
    let len = job.prog.size_of(f.ty.ret).unwrap_or(0) as u64;
    let stores: Vec<(T, u8)> = log.iter().map(|w| (w.addr, w.size)).collect();
    for (addr, size) in stores {
        let off = ctx.tm.sub(addr, slot);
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
                        "binary stores {size} byte(s) outside the {len}-byte result object (offset {o}) for {}",
                        witness(ctx, &env)
                    ),
                    Some(env),
                ));
            }
            Err(None) => {
                return Err(Stop::Inconclusive(
                    "a store relative to the result object: prover gave up on whether it stays inside".into(),
                ));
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
            (b.len() == 2 && b[0] == b'r' && b[1] <= b'3')
                || (b.first() == Some(&b's') && n[1..].parse::<u8>().is_ok_and(|i| i < 16))
                || n.starts_with("stk")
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

/// Prove that the source's value `c` and the binary's `b` are the same.  For a value of a
/// floating-point type (`float`) they are when the bits are the same or both are NaN: which NaN
/// an operation returns is left open.  The relaxed equality is the prover's goal, so a
/// counterexample is one for which it is false under exact arithmetic.
fn prove_eq_as(ctx: &mut Ctx, c: T, b: T, what: &str, float: bool) -> R<()> {
    if c == b {
        return Ok(());
    }
    let float = float && matches!(ctx.tm.width(c), 32 | 64) && ctx.tm.width(c) == ctx.tm.width(b);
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
    match ctx.check(e) {
        Ok(()) => Ok(()),
        Err(Some(env)) => {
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
                return Err(Stop::Unsupported(format!(
                    "{what}: the address of a local object escapes"
                )));
            }
            crate::explain::report::note_goal(c, b);
            let mut memo = Default::default();
            let (cv, bv) = (ctx.tm.eval(c, &env, &mut memo), ctx.tm.eval(b, &env, &mut memo));
            if float && ctx.tm.eval(e, &env, &mut memo) != 0 {
                // Never report what the relaxed equality accepts (a different NaN).
                return Err(Stop::Inconclusive(format!("{what}: counterexample not confirmed")));
            }
            // The address the source gives a function or object the binary does not contain.
            if [cv, bv]
                .iter()
                .any(|&v| ctx.tm.width(c) == 32 && crate::c::exec::NO_BINARY_ADDRESS.contains(&(v as u32)))
            {
                return Err(Stop::Unsupported(format!(
                    "{what}: uses the address of a function or object that the binary does not contain"
                )));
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
    let mut seen: HashSet<(T, u8)> = HashSet::new();
    let entries: Vec<(T, u8)> = c_log
        .iter()
        .chain(m.mem.world.iter())
        .map(|w| (w.addr, w.size))
        .collect();
    for (addr, size) in entries {
        if !seen.insert((addr, size)) || ctx.region(addr).is_some() {
            continue;
        }
        let env = job.env;
        let mut c_init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, c_epoch);
        let cv = ctx.read_world(c_log, addr, size, &mut c_init);
        let mut b_init = image_init(job.image, m.mem.epoch, None);
        let bv = ctx.read_world(&m.mem.world, addr, size, &mut b_init);
        if size == 4 && cv != bv && same_literal(ctx, job, cv, bv) {
            continue;
        }
        // The source's last store there was through a floating-point lvalue (and nothing it
        // stored since overlaps it): compared modulo NaN.
        let float = c_log
            .iter()
            .rev()
            .find(|w| match ctx.tm.const_diff(w.addr, addr) {
                Some(d) => {
                    let d = d as u32 as i32 as i64;
                    d < size as i64 && d + w.size as i64 > 0
                }
                None => true,
            })
            .is_some_and(|w| w.float && w.addr == addr && w.size == size);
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
        if ctx.tm.is_false(elsewhere) {
            eq(ctx, cv, bv, &what)?;
        } else if cv != bv {
            // Only required when the store did not land in an exposed local.
            let outside = ctx.tm.not(elsewhere);
            ctx.pc.push(outside);
            let r = eq(ctx, cv, bv, &what);
            ctx.pc.pop();
            r?;
        }
    }
    Ok(())
}

/// Where the binary keeps the C locals whose address is visible to external functions.
#[derive(Default)]
struct Escapes {
    /// C object base -> (address in the binary's frame, its offset from the initial SP, size).
    map: HashMap<T, (T, i64, u32)>,
    /// The same for objects of dynamic size: C object base -> (address in the binary's frame, size).
    dynamic: HashMap<T, (T, T)>,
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
    Err(Stop::Unsupported(format!(
        "{what}: the binary keeps {name} at {}, which contradicts what the source assumes about that address (its alignment, or that other pointers differ from it)",
        ctx.tm.show(bb)
    )))
}

/// The place the binary gives an object whose address a callee receives is aligned as the
/// object's type requires: the callee, compiled for that type, may rely on it (and an
/// unaligned word access faults on ARMv6-M).
fn aligned(ctx: &mut Ctx, bb: T, align: u32, name: &str, what: &str) -> R<()> {
    if align <= 1 {
        return Ok(());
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
            let top = job.stack_args.iter().map(|a| a.0 + 4).max().unwrap_or(0);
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

/// The bytes of the string literal a constant C-side pointer points into, from that pointer on.
fn literal_at<'a>(env: &'a CEnv<'a>, addr: u32) -> Option<&'a [u8]> {
    env.prog.strings.iter().zip(&env.str_addr).find_map(|(s, a)| {
        let o = addr.checked_sub((*a)?)? as usize;
        s.get(o..).filter(|r| !r.is_empty())
    })
}

/// Are `c` and `b` pointers to the same string literal?  The source's pointer is where cverif
/// located the literal; the binary may use any read-only copy of the same bytes (which copy is
/// used is not something a C program can rely on).
fn same_literal(ctx: &mut Ctx, job: &Job, c: T, b: T) -> bool {
    if ctx.tm.width(c) != 32 || ctx.tm.width(b) != 32 {
        return false;
    }
    if let (Some(ca), Some(ba)) = (ctx.tm.as_const(c), ctx.unique_value(b))
        && ca != ba
        && let Some(lit) = literal_at(job.env, ca as u32)
    {
        return job.image.read_const(ba as u32, lit.len() as u32) == Some(lit);
    }
    false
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
    if ctx.tm.width(c) != 32 {
        return prove_eq(ctx, c, b, what);
    }
    // Two different constant addresses of identical read-only string contents.
    if let (Some(ca), Some(ba)) = (ctx.tm.as_const(c), ctx.unique_value(b))
        && ca != ba
        && let Some(lit) = literal_at(job.env, ca as u32)
        && job.image.read_const(ba as u32, lit.len() as u32) == Some(lit)
    {
        return Ok(());
    }
    let Some((base, off)) = ctx.private_split(c) else {
        return prove_eq(ctx, c, b, what);
    };
    if let Some(&sid) = cx.str_bases.get(&base) {
        // A literal that was not located in the image by content search.
        let lit = &job.env.prog.strings[sid as usize];
        if let (Some(o), Some(ba)) = (ctx.tm.as_const(off), ctx.unique_value(b))
            && let Some(rest) = lit.get(o as usize..)
        {
            if job.image.read_const(ba as u32, rest.len() as u32) == Some(rest) {
                return Ok(());
            }
            return Err(Stop::Mismatch(
                format!("{what}: binary passes {ba:#x}, which does not hold the source's string literal"),
                None,
            ));
        }
        return prove_eq(ctx, c, b, what);
    }
    let Some(obj) = ev.escaped.iter().find(|e| e.base == base) else {
        return prove_eq(ctx, c, b, what);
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
                return Err(Stop::Unsupported(format!(
                    "{what}: source passes the address of local {name}, binary passes {} which is not a fixed stack slot",
                    ctx.tm.show(b)
                )));
            };
            let d = d as u32 as i32 as i64;
            let top = job.stack_args.iter().map(|a| a.0 as i64 + 4).max().unwrap_or(0);
            if d + obj.size as i64 > top {
                return Err(Stop::Mismatch(
                    format!(
                        "{what}: source passes the address of local {name}, binary passes a stack address outside its frame"
                    ),
                    None,
                ));
            }
            // Objects the callee can reach at the same time must not share storage.
            let live = |b: &T| ev.escaped.iter().any(|e| e.base == *b);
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
            esc.map.insert(base, (bb, d, obj.size));
            // From here on the source's object and the binary's stack slot are the same memory.
            can_bind(ctx, base, bb, name, what)?;
            let same = ctx.tm.eq(base, bb);
            ctx.pc.push(same);
            ctx.bound.insert(base);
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
                "{what}: source passes the address of local {name}, binary passes {} instead of {}",
                ctx.tm.show(b),
                ctx.tm.show(expect)
            ),
            None,
        )),
        Err(None) => Err(Stop::Inconclusive(format!("{what}: prover gave up"))),
    }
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
        return unsupported("union with floating-point members under the hard-float calling convention");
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
            Some((elem, count)) => crate::hardfp::Class::Vfp { elem, count },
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
            return class.is_some_and(|(elem, _)| ctx.tm.width(ev.args[i].0) == elem);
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
fn call_locs(ctx: &Ctx, ev: &Event, map: Option<&CallMap>) -> Vec<ArgLoc> {
    let widths: Vec<u8> = ev.args.iter().map(|a| ctx.tm.width(a.0).max(32)).collect();
    match map {
        Some(map) if map.pos.len() == widths.len() => {
            let mut theirs = vec![32u8; map.pos.iter().max().map_or(0, |m| m + 1)];
            for (&p, &w) in map.pos.iter().zip(&widths) {
                theirs[p] = w;
            }
            let locs = arg_locs(&theirs);
            map.pos.iter().map(|&p| locs[p]).collect()
        }
        _ => arg_locs(&widths),
    }
}

fn match_call(ctx: &mut Ctx, job: &Job, cx: &CExec, esc: &mut Escapes, m: &mut Machine, ev: &Event, k: usize) -> R<()> {
    let sp = m.regs[13];
    let hard = hard_call_words(ctx, job, ev)?;
    let locs = call_locs(ctx, ev, job.call_map.borrow().as_ref());
    for (i, (&(val, signed), loc)) in ev.args.iter().zip(locs).enumerate() {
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
        if float_arg(ctx, ev, i) && ctx.tm.width(expect) == ctx.tm.width(val) {
            // A floating-point argument: which NaN is passed is left open.
            prove_eq_as(ctx, expect, got, &what, true)?;
        } else {
            match_value(ctx, job, cx, esc, ev, (expect, got), &what)?;
        }
    }
    match_memory(ctx, job, cx, esc, m, ev, k)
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
    for obj in &ev.escaped {
        if obj.dynamic.is_some() {
            match_dynamic(ctx, job, cx, esc, m, ev, (obj, k))?;
            continue;
        }
        let name = obj.name.trim_start_matches('&');
        let Some(&(bb, d, _)) = esc.map.get(&obj.base) else {
            return Err(Stop::Unsupported(format!(
                "{}: local {name} is reachable by the callee but its place in the binary's frame is unknown",
                call_desc(ev, k)
            )));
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
        for &(off, size, v) in &obj.pre {
            let Some(v) = v else { continue };
            let a = ctx.tm.add_const(bb, off as u64);
            let mut init = image_init(job.image, m.mem.epoch, None);
            let bv = ctx.mem_read(&m.mem, a, size, &mut init);
            let what = format!("local {name} (offset {off}) at {}", call_desc(ev, k));
            match_value(ctx, job, cx, esc, ev, (v, bv), &what)?;
        }
    }
    Ok(())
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
            for loc in call_locs(ctx, ev, job.call_map.borrow().as_ref()) {
                match loc {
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
        for &(off, size, v) in &obj.post {
            let a = ctx.tm.add_const(bb, off as u64);
            ctx.mem_write(&mut m.mem, a, size, v);
        }
    }
}

/// The binary calls a memory helper the source does not call at this point (the compiler
/// turned a loop or an aggregate copy into a library call).  With a known length it is a
/// plain memory effect; apply it to the machine state.  Returns false if it cannot be modelled.
fn model_mem_call(ctx: &mut Ctx, job: &Job, m: &mut Machine, name: &str, count: &mut usize) -> bool {
    use crate::c::exec::{MAX_MEM_INLINE, mem_fill};
    let (r0, r1, r2) = (m.regs[0], m.regs[1], m.regs[2]);
    let zero = ctx.tm.konst(32, 0);
    // (destination, source or fill value, length, is a fill)
    let (dst, arg, len, fill) = match name {
        "memset" => (r0, r1, r2, true),
        "__aeabi_memset" | "__aeabi_memset4" | "__aeabi_memset8" => (r0, r2, r1, true),
        "__aeabi_memclr" | "__aeabi_memclr4" | "__aeabi_memclr8" => (r0, zero, r1, true),
        "memcpy" | "memmove" | "__aeabi_memcpy" | "__aeabi_memcpy4" | "__aeabi_memcpy8" | "__aeabi_memmove"
        | "__aeabi_memmove4" | "__aeabi_memmove8" => (r0, r1, r2, false),
        _ => return false,
    };
    let Some(n) = ctx.unique_value(len).filter(|&n| n <= MAX_MEM_INLINE) else {
        return false;
    };
    let n = n as u32;
    if fill {
        let byte = ctx.tm.trunc(arg, 8);
        mem_fill(ctx, &mut m.mem, dst, byte, n);
    } else {
        let mut chunks = Vec::new();
        let mut off = 0;
        while off < n {
            let sz = if n - off >= 4 { 4u8 } else { 1 };
            let a = ctx.tm.add_const(arg, off as u64);
            let mut init = image_init(job.image, m.mem.epoch, None);
            chunks.push((off, sz, ctx.mem_read(&m.mem, a, sz, &mut init)));
            off += sz as u32;
        }
        for (off, sz, v) in chunks {
            let a = ctx.tm.add_const(dst, off as u64);
            ctx.mem_write(&mut m.mem, a, sz, v);
        }
    }
    *count += 1;
    // mem* return the destination; the __aeabi_ variants return nothing.
    let ret = if name.starts_with("__aeabi") { None } else { Some(dst) };
    m.finish_call(ctx, 1000 + *count, ret, None);
    true
}

/// libgcc's Thumb-1 switch dispatchers: the jump table follows the call instruction and the
/// routine continues at the selected entry, preserving every register but LR.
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

/// The binary calls a library string function on read-only constants where the source side
/// evaluated the call itself (the compiler may fold such calls, or not).
fn model_string_call(ctx: &mut Ctx, job: &Job, m: &mut Machine, name: &str, count: &mut usize) -> bool {
    use crate::c::exec::{c_str, compare_result};
    // The read-only bytes from a constant address to the end of its segment.
    let rom = |ctx: &mut Ctx, t: T| -> Option<&[u8]> {
        let a = ctx.unique_value(t)? as u32;
        let s = job.image.segment_at(a).filter(|s| !s.writable)?;
        s.data.get((a - s.addr) as usize..)
    };
    let (r0, r1, r2) = (m.regs[0], m.regs[1], m.regs[2]);
    let v = match name {
        "strlen" => {
            let Some(s) = rom(ctx, r0).and_then(c_str) else {
                return false;
            };
            ctx.tm.konst(32, s.len() as u64)
        }
        "strcmp" => {
            let (Some(a), Some(b)) = (rom(ctx, r0).and_then(c_str), rom(ctx, r1).and_then(c_str)) else {
                return false;
            };
            compare_result(ctx, a, b)
        }
        "memcmp" => {
            let Some(n) = ctx.unique_value(r2) else { return false };
            let (Some(a), Some(b)) = (
                rom(ctx, r0).and_then(|s| s.get(..n as usize)),
                rom(ctx, r1).and_then(|s| s.get(..n as usize)),
            ) else {
                return false;
            };
            compare_result(ctx, a, b)
        }
        _ => return false,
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
            let c = tm.popcount(r[0]);
            let b = tm.extract(c, 0, 1);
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

/// The machine code must have made exactly the volatile accesses the source makes before its
/// event number `k` (all of them when the path ends).
fn check_volatile(ctx: &Ctx, cx: &CExec, m: &Machine, k: usize) -> R<()> {
    let due = cx.volatile.iter().filter(|a| a.event <= k).count();
    if m.vol_pos == due {
        return Ok(());
    }
    let a = &cx.volatile[m.vol_pos.min(due)];
    let what = if a.write { "write to" } else { "read of" };
    let at = ctx.tm.show(a.addr);
    Err(Stop::Mismatch(
        if m.vol_pos < due {
            format!(
                "binary omits the source's {}-byte {what} the volatile object at {at}",
                a.size
            )
        } else {
            format!(
                "binary performs the {}-byte {what} the volatile object at {at} too early",
                a.size
            )
        },
        None,
    ))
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
    m.set_profile(image);
    // Nothing is passed in the floating-point registers (the arguments are integers): they
    // hold unknown values, not those the function itself was entered with.
    for (i, f) in m.fregs.iter_mut().enumerate() {
        *f = ctx.event_sym(&format!("clobmm{k}.s{i}"), 32);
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
        stack.extend(crate::bv::Prover::children_of(ctx.tm.node(t)));
    }
    Ok(r0)
}

fn run_path(ctx: &mut Ctx, job: &Job) -> R<PathResult> {
    run_seg(ctx, job, &SegCtl::default()).map(|e| e.res)
}

/// State both sides start a proof segment from, when that is not the function entry.
struct SegInit {
    c_block: usize,
    c_mem: Mem,
    m_pc: u32,
    m_regs: [T; 16],
    m_fregs: [T; 32],
    m_mem: Mem,
    /// Prefix of the symbols standing for unknown flags.
    tag: String,
}

/// What a proof segment is: where it starts and where it may end besides the function's return.
#[derive(Default)]
struct SegCtl<'s> {
    init: Option<&'s SegInit>,
    /// Branch conditions of the source known to hold at the start: (expression, truth value).
    assume: Vec<(&'s crate::c::ast::Expr, bool)>,
    c_cuts: &'s [usize],
    m_cuts: &'s [u32],
    /// Arrivals at cut points after which the source stops (0: never, the cut points are only watched).
    stop: usize,
    /// The same for the machine code.
    m_stop: usize,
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
}

/// Condition on both states at a cut point (see `SegCtl::sync`); None if there is none.
type SyncKey<'s> = dyn Fn(&mut Ctx, &CExec, &Machine) -> Option<T> + 's;

/// Let the source, stopped at cut block `b`, run on until its `upto`-th arrival at a cut block
/// (counting all of them) or its return: (return value, halted, cut block).
fn c_resume(ctx: &mut Ctx, cx: &mut CExec, b: usize, upto: usize) -> R<(Option<T>, bool, Option<usize>)> {
    use crate::c::exec::BodyEnd;
    cx.cut_stop = upto;
    match cx.resume(ctx, b) {
        Ok(BodyEnd::Ret(r)) => Ok((r, false, None)),
        Ok(BodyEnd::Cut(b)) => Ok((None, false, Some(b))),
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
}

fn cut_error(what: &str) -> Stop {
    Stop::Unsupported(format!("loop proof: {what}"))
}

fn run_seg<'a>(ctx: &mut Ctx, job: &Job<'a>, ctl: &SegCtl) -> R<SegEnd<'a>> {
    use crate::c::exec::BodyEnd;
    let p = job.prog;
    let f = &p.funcs[job.fid as usize];
    let stop = if ctl.stop == 0 { usize::MAX } else { ctl.stop };
    let m_stop = if ctl.m_stop == 0 { usize::MAX } else { ctl.m_stop };
    // --- source side ---
    let mut cx = CExec::new(job.env);
    cx.opaque = job.opaque.clone();
    cx.modular = job.modular;
    *job.trace.borrow_mut() = (Vec::new(), 0);
    job.stray.set(None);
    job.targets.borrow_mut().clear();
    if job.self_model {
        let (image, entry, count) = (job.image, job.entry, std::cell::Cell::new(0u32));
        cx.machine_model = Some((
            job.fid,
            std::rc::Rc::new(move |ctx: &mut Ctx, args: &[T]| machine_value(ctx, image, entry, args, &count)),
        ));
    }
    cx.cut_blocks = ctl.c_cuts.to_vec();
    cx.cut_stop = stop;
    if ctl.init.is_none()
        && let Some(ct) = &job.ct
    {
        ct.borrow_mut().begin_entry(ctx);
    }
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
            cx.mem = init.c_mem.clone();
            cx.run_segment(ctx, job.fid, None, init.c_block, &ctl.assume)
        }
    };
    let (mut ret, mut halted, mut c_cut) = match c_end {
        Ok(BodyEnd::Ret(r)) => (r, false, None),
        Ok(BodyEnd::Cut(b)) => (None, false, Some(b)),
        Err(Stop::Halt) => (None, true, None),
        Err(e) => return Err(e),
    };
    crate::explain::report::note_source(&cx, ret, halted);
    if job.modular {
        *job.targets.borrow_mut() = cx.indirect.clone();
        job.used
            .borrow_mut()
            .extend((cx.events.iter()).filter_map(|ev| job.opaque_names.get(ev.name.as_str()).copied()));
        job.trace.borrow_mut().0 = (cx.events.iter())
            .map(|ev| job.opaque_names.get(ev.name.as_str()).copied())
            .collect();
    }
    // Arrivals of the source at cut points when it stopped.
    let stopped_at = cx.cut_snaps.len();
    // --- binary side ---
    let classify = |addr: u32| -> Callee {
        if let Some(name) = job.image.externals.get(&addr) {
            return Callee::External(name.clone());
        }
        if let Some(&fid) = job.env.addr_to_func.get(&addr)
            && job.opaque[fid as usize]
        {
            return Callee::External(p.funcs[fid as usize].name.to_string());
        }
        match job.image.func_at(addr) {
            Some(s) => {
                let has_body = p
                    .funcs
                    .iter()
                    .any(|f| f.body.is_some() && !f.opaque && *f.name == *base_name(&s.name));
                // Code the compiler factored out of several functions (machine outliner) has
                // no counterpart in the source: follow it like any other part of the caller.
                // The same goes for code that discovery found and nothing names.
                if has_body || s.name.starts_with("OUTLINED_FUNCTION_") || crate::discover::is_anonymous(&s.name) {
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
            for &(off, v) in &job.stack_args {
                let a = ctx.tm.add_const(job.regs[13], off as u64);
                ctx.mem_write(&mut m.mem, a, 4, v);
            }
            m
        }
        Some(init) => {
            let mut m = Machine::new(ctx, init.m_pc, init.m_regs);
            m.fregs = init.m_fregs;
            m.mem = init.m_mem.clone();
            // The frame is measured from the stack pointer at function entry, not from the
            // one at the loop head this path starts at.
            m.sp0 = job.regs[13];
            m.havoc_flags(ctx, &init.tag);
            m.at_start = true;
            m
        }
    };
    m.set_profile(job.image);
    m.cuts = ctl.m_cuts.to_vec();
    if ctl.visits {
        m.visits = Some(HashMap::new());
    }
    m.cut_stop = m_stop;
    m.ct = job.ct.clone();
    m.targets = job.env.targets.iter().map(|t| t.0).collect();
    m.known_indirect = cx.indirect.iter().map(|t| t.1).collect();
    m.modular = job.modular;
    m.vol = cx.volatile.clone();
    m.mmio = job.mmio.to_vec();
    m.plain = cx.plain_accesses(ctx);
    m.stack_top = job.stack_args.iter().map(|a| a.0 + 4).max().unwrap_or(0);
    let mut k = 0usize;
    let mut helper_calls = 0usize;
    let mut esc = Escapes::default();
    // Calls that may return twice made so far: (return address, position in the machine's
    // trace of stack accesses, callee, the symbol standing for the value returned).
    let mut rt_sites: Vec<(u32, usize, String, Option<T>)> = Vec::new();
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
                    });
                }
                esc.map.get(&e.base).map(|&(bb, _, size)| Exposed {
                    base: bb,
                    size,
                    dyn_size: None,
                    since: e.since,
                })
            })
            .collect()
    };
    loop {
        job.trace.borrow_mut().1 = k;
        m.nev = k as u32;
        match m.run(ctx, job.image, job.lr0, &classify)? {
            Exit::Asm { name, arg, out } => {
                check_result_slot(ctx, job, &m)?;
                let full = format!("asm:{name}");
                // (an `svc` event also names the registers its handler is given and returns)
                let Some(ev) = cx
                    .events
                    .get(k)
                    .filter(|ev| ev.asm.is_some() && svc_regs(&ev.name).0 == full)
                else {
                    return Err(Stop::Mismatch(
                        match cx.events.get(k) {
                            Some(ev) => format!("binary executes `{name}` where the source is {}", doing(ev)),
                            None => format!("binary executes `{name}`, which the source does not do at this point"),
                        },
                        None,
                    ));
                };
                check_volatile(ctx, &cx, &m, k)?;
                let (_, svc_in, svc_out) = svc_regs(&ev.name);
                let arg = match arg {
                    None if !svc_in.is_empty() => {
                        // The registers an `svc` hands to its handler, as one value.
                        let vals: Vec<T> = svc_in.iter().map(|&r| m.regs[r as usize]).collect();
                        if ev.args.len() != vals.len() {
                            return Err(Stop::Mismatch(
                                format!("binary executes `{name}` with different operands than the source"),
                                None,
                            ));
                        }
                        for (i, (&(want, _), &got)) in ev.args.iter().zip(&vals).enumerate() {
                            let what = format!("register r{} handed to `{name}` (event #{})", svc_in[i], k + 1);
                            prove_eq(ctx, want, got, &what)?;
                        }
                        None
                    }
                    a => a,
                };
                let svc_args = !svc_in.is_empty();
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
                    m.regs[rd as usize] = ctx.tm.resize(sym, 32, false);
                }
                // What the handler of an `svc` hands back, the same unknowns as in the source.
                for (j, r) in svc_out.into_iter().enumerate() {
                    m.regs[r as usize] = ctx.event_sym(&format!("clob.asm{k}.out{j}"), 32);
                }
                k += 1;
            }
            Exit::Call { name } => {
                let called = m.call_addr.take();
                // A fortified library call (`__memcpy_chk(d, s, n, size of d)`) is the plain
                // call the source makes: it differs only where the plain one would overflow
                // the destination, which is undefined.  The size is the compiler's knowledge.
                let differs = cx.events.get(k).filter(|ev| ev.name != name);
                let map = differs.and_then(|ev| CallMap::of(&name, &ev.name, ev.args.len()));
                let plain = (name.strip_prefix("__").and_then(|n| n.strip_suffix("_chk"))).map(str::to_string);
                let plain = plain.as_deref();
                let name = match (differs, &map, plain) {
                    (Some(ev), Some(_), _) => ev.name.clone(),
                    (_, _, Some(plain))
                        if cx.events.get(k).is_none_or(|ev| ev.name != name) && FORTIFIED.contains(&plain) =>
                    {
                        plain.to_string()
                    }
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
                // The size the binary passes decides when the fortified function refuses to
                // run: it must not refuse a call the source defines.
                let fortified = match plain {
                    Some(plain) if name == plain => fortified_size(ctx, job, &m, plain)?,
                    _ => None,
                };
                let void = map.as_ref().is_some_and(|m| m.void);
                *job.call_map.borrow_mut() = map;
                check_result_slot(ctx, job, &m)?;
                if let Some(ct) = &job.ct {
                    let from_source = cx.events.get(k).is_some_and(|ev| ev.name == name);
                    ct_helper(ctx, &mut ct.borrow_mut(), &m, &name, from_source);
                }
                if model_switch_helper(ctx, job, &mut m, &name, &mut helper_calls)? {
                    continue;
                }
                if cx.events.get(k).is_none_or(|ev| ev.name != name)
                    && (model_mem_call(ctx, job, &mut m, &name, &mut helper_calls)
                        || model_math_call(ctx, job.image, &mut m, &name, &mut helper_calls)
                        || model_runtime_call(ctx, &mut m, &name, &mut helper_calls)
                        || model_string_call(ctx, job, &mut m, &name, &mut helper_calls))
                {
                    if let Some((dest, size)) = fortified {
                        fortified_local(ctx, job, &esc, dest, size, &name)?;
                    }
                    continue;
                }
                // The call belongs to an iteration of the source beyond the cut point.
                while cx.events.len() <= k
                    && cx.cut_snaps.len() < stopped_at + ctl.finish
                    && let Some(b) = c_cut
                {
                    (ret, halted, c_cut) = {
                        let next = cx.cut_snaps.len() + 1;
                        c_resume(ctx, &mut cx, b, next)?
                    };
                    m.vol = cx.volatile.clone();
                    m.plain = cx.plain_accesses(ctx);
                    m.known_indirect = cx.indirect.iter().map(|t| t.1).collect();
                }
                crate::explain::report::note_call(&m, &name, cx.events.get(k).map(|e| e.args.len()));
                let Some(ev) = cx.events.get(k) else {
                    job.stray.set(job.opaque_names.get(name.as_str()).copied());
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
                    prove_eq(ctx, want, got, &format!("target of call #{} through a pointer", k + 1))?;
                } else if ev.name != name || ev.asm.is_some() {
                    if !job.opaque_names.contains_key(ev.name.as_str()) {
                        job.stray.set(job.opaque_names.get(name.as_str()).copied());
                    }
                    if name.starts_with("__") && name.ends_with("_chk") {
                        return Err(Stop::Unsupported(format!(
                            "fortified library call {name} where the source calls {}",
                            ev.name
                        )));
                    }
                    return Err(Stop::Mismatch(
                        format!("binary calls {name} where the source is {}", doing(ev)),
                        None,
                    ));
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
                match_call(ctx, job, &cx, &mut esc, &mut m, ev, k)?;
                if let Some((dest, size)) = fortified {
                    fortified_local(ctx, job, &esc, dest, size, &name)?;
                }
                if let Some(ct) = &job.ct {
                    ct_event(ctx, job, &mut ct.borrow_mut(), &mut m, ev, k, &name);
                }
                m.mem.world.clear();
                m.mem.epoch = ev.epoch + 1;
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
                    None => (None, None),
                    // The entry point the binary called returns nothing in r0.
                    Some(_) if void => (None, None),
                    Some(_) if fp_ret.is_some() => (None, None),
                    Some((sym, signed)) => {
                        if ctx.tm.width(sym) == 64 {
                            (Some(ctx.tm.extract(sym, 0, 32)), Some(ctx.tm.extract(sym, 32, 32)))
                        } else {
                            (Some(ctx.tm.resize(sym, 32, signed)), None)
                        }
                    }
                };
                after_call(ctx, job, &esc, &mut m, ev, k - 1)?;
                // A routine written in assembly in this program: its callers may rely on the
                // registers its code does not touch.
                // (The code analysed is the code this call reaches: two routines may share a name.)
                let keeps = match (
                    p.funcs.iter().find(|f| f.opaque && *f.name == *base_name(&name)),
                    called,
                ) {
                    (Some(_), Some(addr)) if !job.image.meta.weak_funcs.contains(&name) => *job
                        .asm_keeps
                        .borrow_mut()
                        .entry(addr)
                        .or_insert_with(|| asm_keeps(job.image, addr, job.certify)),
                    _ => 0,
                };
                let before = m.regs;
                m.finish_call(ctx, k - 1, lo, hi);
                for i in [0usize, 1, 2, 3, 12] {
                    let result = (i == 0 && lo.is_some()) || (i == 1 && hi.is_some());
                    if keeps >> i & 1 == 1 && !result {
                        m.regs[i] = before[i];
                    }
                }
                if let Some((sym, _)) = fp_ret {
                    let r = if ctx.tm.width(sym) == 64 {
                        crate::thumb::vfp::VReg::D(0)
                    } else {
                        crate::thumb::vfp::VReg::S(0)
                    };
                    m.set_vreg(ctx, r, sym);
                }
                if ev.returns_twice {
                    if ctl.init.is_some() || !ctl.c_cuts.is_empty() || !ctl.m_cuts.is_empty() {
                        return Err(cut_error("the loop calls a function that may return twice"));
                    }
                    let at = m.trace.get_or_insert_with(Vec::new).len();
                    rt_sites.push((m.resume_pc(), at, ev.name.clone(), ev.ret.map(|r| r.0)));
                }
            }
            Exit::Cut(pc) => {
                let Some(mut b) = c_cut else {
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
                            c_resume(ctx, &mut cx, b, next)?
                        };
                        let Some(next) = next else {
                            return Err(cut_error(
                                "the binary reaches a loop head where the source leaves the function",
                            ));
                        };
                        b = next;
                    }
                }
                if k != cx.events.len() {
                    return Err(cut_error("the binary reaches a loop head before the source's calls"));
                }
                check_volatile(ctx, &cx, &m, usize::MAX)?;
                let res = PathResult {
                    cov: cx.cov.clone(),
                    insns: m.covered.clone(),
                    data: m.data_covered.clone(),
                };
                return Ok(SegEnd {
                    res,
                    cut: Some((b, pc)),
                    cx,
                    m,
                });
            }
            Exit::Trap => {
                check_result_slot(ctx, job, &m)?;
                if ctl.finish > 0
                    && let Some(b) = c_cut
                {
                    c_cut = c_resume(ctx, &mut cx, b, stopped_at + ctl.finish + 1)?.2;
                }
                if c_cut.is_some() {
                    return Err(cut_error("the binary traps where the source reaches a loop head"));
                }
                // A UDF, or an instruction the core does not have.
                let how = match &m.trap_why {
                    Some(w) => format!(" ({w})"),
                    None => " (udf)".into(),
                };
                let Some(ev) = cx.events.get(k) else {
                    return Err(Stop::Mismatch(
                        format!("binary traps{how} where the source does not"),
                        None,
                    ));
                };
                if ev.name != "<trap>" {
                    return Err(Stop::Mismatch(
                        format!("binary traps{how} where the source is {}", doing(ev)),
                        None,
                    ));
                }
                check_volatile(ctx, &cx, &m, k)?;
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
                k += 1;
                break;
            }
            Exit::Return => {
                check_result_slot(ctx, job, &m)?;
                if ctl.finish > 0
                    && let Some(b) = c_cut
                {
                    (ret, halted, c_cut) = c_resume(ctx, &mut cx, b, stopped_at + ctl.finish + 1)?;
                }
                crate::explain::report::note_return(&m, ret.map(|v| ctx.tm.width(v)), job.hard && p.is_float(f.ty.ret));
                if c_cut.is_some() {
                    return Err(cut_error("the binary returns where the source reaches a loop head"));
                }
                if let Some(ev) = cx.events.get(k) {
                    return Err(Stop::Mismatch(format!("binary returns without {}", doing(ev)), None));
                }
                if halted {
                    return Err(Stop::Mismatch(
                        "binary returns where the source does not return".into(),
                        None,
                    ));
                }
                check_volatile(ctx, &cx, &m, usize::MAX)?;
                if let Some(v) = ret
                    && matches!(p.ty(f.ty.ret), Type::Record(_))
                {
                    // `v` is the address of the C-side result.  Compare the bits that hold values
                    // (padding is unspecified) with r0, or with the memory the caller provided.
                    let size = p.size_of(f.ty.ret).unwrap_or(0);
                    let mask = p.value_mask(f.ty.ret);
                    let mut off = 0;
                    while off < size {
                        let n = (size - off).min(4);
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
                            None if job.hard && crate::hardfp::hfa(p, f.ty.ret).is_ok_and(|h| h.is_some()) => {
                                ctx.tm.trunc(m.fregs[(off / 4) as usize], n as u8 * 8)
                            }
                            None => ctx.tm.trunc(m.regs[0], n as u8 * 8),
                        };
                        let k = ctx.tm.konst(n as u8 * 8, bits);
                        let (want, got) = (ctx.tm.and(want, k), ctx.tm.and(got, k));
                        prove_eq_as(
                            ctx,
                            want,
                            got,
                            &format!("bytes {off}..{} of the returned structure", off + n),
                            n == 4 && float_member_at(p, f.ty.ret, off),
                        )?;
                        off += n;
                    }
                    // The AAPCS does not require the callee to hand the result address back in r0
                    // (GCC does, clang does not), so r0 is not compared here.
                } else if let Some(v) = ret
                    && job.hard
                    && p.is_float(f.ty.ret)
                {
                    // Under the hard-float convention a floating-point result is in s0 / d0.
                    let got = if ctx.tm.width(v) == 64 {
                        ctx.tm.concat(m.fregs[1], m.fregs[0])
                    } else {
                        m.fregs[0]
                    };
                    prove_eq_as(ctx, v, got, "return value", true)?;
                } else if let Some(v) = ret {
                    let w = ctx.tm.width(v);
                    let float = p.is_float(f.ty.ret);
                    if w == 64 {
                        let got = ctx.tm.concat(m.regs[1], m.regs[0]);
                        prove_eq_as(ctx, v, got, "return value", float)?;
                    } else {
                        let expect = ctx.tm.resize(v, 32, p.is_signed(f.ty.ret));
                        if let Some((base, off)) = ctx.private_split(expect)
                            && let Some(&sid) = cx.str_bases.get(&base)
                            && let (Some(o), Some(ba)) = (ctx.tm.as_const(off), ctx.unique_value(m.regs[0]))
                            && let Some(rest) = job.env.prog.strings[sid as usize].get(o as usize..)
                        {
                            // A literal whose bytes are nowhere in the image as the source has them.
                            if job.image.read_const(ba as u32, rest.len() as u32) != Some(rest) {
                                return Err(Stop::Mismatch(
                                    format!(
                                        "return value: binary returns {ba:#x}, which does not hold the source's string literal"
                                    ),
                                    None,
                                ));
                            }
                        } else if !same_literal(ctx, job, expect, m.regs[0]) {
                            prove_eq_as(ctx, expect, m.regs[0], "return value", float)?;
                        }
                    }
                }
                compare_world(
                    ctx,
                    job,
                    &cx.mem.world,
                    cx.mem.epoch,
                    &cx.mem.exposed,
                    &m,
                    "memory at return",
                    &mut |ctx, c, b, what| prove_eq(ctx, c, b, what),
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
                for r in 16..32 {
                    prove_eq(
                        ctx,
                        job.fregs[r],
                        m.fregs[r],
                        &format!("callee-saved register s{r} at return"),
                    )?;
                }
                record_rt(ctx, job, &m, &esc, &rt_sites, k);
                let res = PathResult {
                    cov: cx.cov.clone(),
                    insns: m.covered.clone(),
                    data: m.data_covered.clone(),
                };
                return Ok(SegEnd { res, cut: None, cx, m });
            }
        }
    }
    // The path ended in a call that does not return.
    if c_cut.is_some() {
        return Err(cut_error("the binary stops where the source reaches a loop head"));
    }
    if k != cx.events.len() {
        return Err(Stop::Mismatch(
            "binary stops before the source's remaining calls".into(),
            None,
        ));
    }
    record_rt(ctx, job, &m, &esc, &rt_sites, k);
    let res = PathResult {
        cov: cx.cov.clone(),
        insns: m.covered.clone(),
        data: m.data_covered.clone(),
    };
    Ok(SegEnd { res, cut: None, cx, m })
}

struct FuncOutcome {
    report: FuncReport,
    cov: BTreeSet<u32>,
    bytes: BTreeSet<u32>,
}

/// Verify one function.  See [`verify_modular`]; a function that calls itself and is not
/// proved that way is also tried with its tail calls to itself turned into the loop the
/// binary may have made of them (see [`recursion::tail_calls_as_loop`]), and then with each
/// recursive call given the value the binary's code computes on its arguments, for a binary
/// that computes the recursion another way (a closed form; see `CExec::machine_model`).
fn verify_function(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    let o = verify_calls(prog, image, env, fid, opts);
    ct_hooks::ct_settle(o, || {
        let plain = Options {
            ct_spec: None,
            ..opts.clone()
        };
        verify_calls(prog, image, env, fid, &plain)
    })
}

/// Verify one function: modularly, and for a recursive one by induction over the recursion.
fn verify_calls(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    let o = verify_modular(prog, image, env, fid, opts);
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
        let o2 = verify_modular(&p2, image, &env2, fid, opts);
        if o2.report.status == Status::Proved {
            return add(o2);
        }
    }
    // The other callees are compared as calls as far as they can be (the recursive call is
    // not: it has the binary's value).
    let mut opaque = if opts.modular { env.callable.clone() } else { Vec::new() };
    opaque.resize(prog.funcs.len(), false);
    opaque[fid as usize] = false;
    let modular = opaque.iter().any(|&b| b);
    let o2 = verify_attempt(
        prog,
        image,
        env,
        fid,
        opts,
        (std::sync::Arc::new(opaque), modular),
        true,
    )
    .0;
    if std::env::var_os("CVERIF_DEBUG").is_some() {
        eprintln!("self model: {:?}", o2.report.status);
    }
    if o2.report.status == Status::Proved {
        return add(o2);
    }
    o
}

/// Verify one function.  Calls to functions that are verified on their own are first
/// compared as events; where that fails because the compiler did not treat a callee as a
/// black box (it inlined it, or relied on what it does), that callee is followed on both
/// sides instead, and as a last resort every callee is, as far as the budget goes.
///
/// A function that calls itself is proved by induction over the depth of recursion in the
/// same way: its recursive calls are events, assumed to compute what the source function
/// computes, which is what the proof establishes (partial correctness, as for loops).
fn verify_modular(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> FuncOutcome {
    // Callees followed on both sides when comparing their calls does not do: all but those
    // the linker may replace.
    let pinned = |f: usize| env.replaceable.get(f).copied().unwrap_or(false);
    let none = std::sync::Arc::new((0..prog.funcs.len()).map(pinned).collect::<Vec<bool>>());
    if std::env::var_os("CVERIF_DEBUG").is_some() {
        eprintln!("verifying {}", prog.funcs[fid as usize].name);
    }
    if !opts.modular || env.callable.is_empty() {
        return verify_attempt(prog, image, env, fid, opts, (none, false), false).0;
    }
    let start = Instant::now();
    let mut opaque = env.callable.clone();
    // The induction hypothesis: the binary's recursive calls go to the code being verified.
    if !prog.funcs[fid as usize].opaque && direct_callees(prog, fid).contains(&fid) {
        opaque[fid as usize] = true;
    }
    let mut spent = (0u64, 0u64, 0u64);
    let finish = |mut o: FuncOutcome, spent: (u64, u64, u64)| {
        o.report.millis = start.elapsed().as_millis();
        o.report.sat_calls += spent.0;
        o.report.conflicts += spent.1;
        o.report.work += spent.2;
        o
    };
    for _ in 0..MODULAR_RETRIES {
        let (o, culprit) = verify_attempt(
            prog,
            image,
            env,
            fid,
            opts,
            (std::sync::Arc::new(opaque.clone()), true),
            false,
        );
        let Some(c) = culprit else { return finish(o, spent) };
        spent = (
            spent.0 + o.report.sat_calls,
            spent.1 + o.report.conflicts,
            spent.2 + o.report.work,
        );
        if pinned(c as usize) {
            // The callee to follow is one the linker may replace: the attempt stands, and is
            // run to its end (an attempt that names a callee stops early).
            let o = verify_attempt(prog, image, env, fid, opts, (std::sync::Arc::new(opaque), false), false).0;
            return finish(o, spent);
        }
        opaque[c as usize] = false;
    }
    let o = verify_attempt(prog, image, env, fid, opts, (none, false), false).0;
    finish(o, spent)
}

/// A fortified library call (`__memcpy_chk(d, s, n, size)`) in the binary where the source
/// makes the plain call: the function stops the program when the operation needs more than
/// `size` bytes, so `size` must be at least what is left of the destination object, or the
/// binary would stop where the source goes on.  Settled here when the size is "unknown", when
/// the length is provably within it, or when the destination is a static object; otherwise
/// the destination and the size are returned, for a local object (`fortified_local`).
fn fortified_size(ctx: &mut Ctx, job: &Job, m: &Machine, plain: &str) -> R<Option<(T, u64)>> {
    // (register holding the length, register holding the size of the destination)
    let (len, size) = match plain {
        "memcpy" | "memmove" | "mempcpy" | "memset" | "strncpy" | "stpncpy" => (Some(2), 3),
        "strncat" => (None, 3),
        "snprintf" | "vsnprintf" => (Some(1), 3),
        _ => (None, 2),
    };
    let os = m.regs[size];
    let Some(os) = ctx.tm.as_const(os) else {
        return Err(Stop::Unsupported(format!(
            "fortified library call __{plain}_chk: the size of the destination is not a constant"
        )));
    };
    if os == 0xffff_ffff {
        return Ok(None);
    }
    if let Some(len) = len {
        let k = ctx.tm.konst(32, os);
        let fits = ctx.tm.ule(m.regs[len], k);
        if ctx.implied(fits) {
            return Ok(None);
        }
    }
    let dest = m.regs[0];
    if let Some(a) = ctx.tm.as_const(dest) {
        let whole = (job.image.symbols.iter())
            .filter(|s| s.kind == SymKind::Object && s.size > 0)
            .find(|s| (s.addr as u64..s.addr as u64 + s.size as u64).contains(&a));
        return match whole {
            Some(s) if os >= s.addr as u64 + s.size as u64 - a => Ok(None),
            _ => Err(Stop::Unsupported(format!(
                "fortified library call __{plain}_chk: it stops the program beyond {os} bytes, which may be less than the destination holds"
            ))),
        };
    }
    Ok(Some((dest, os)))
}

/// The rest of `fortified_size`, for a destination in the function's frame: once the
/// arguments are matched, the local objects the callee can reach have a known place.
fn fortified_local(ctx: &mut Ctx, job: &Job, esc: &Escapes, dest: T, os: u64, name: &str) -> R<()> {
    if let Some(off) = ctx.tm.const_diff(dest, job.regs[13]) {
        let off = off as u32 as i32 as i64;
        if (esc.map.values())
            .any(|&(_, d, size)| d <= off && off < d + size as i64 && os as i64 >= d + size as i64 - off)
        {
            return Ok(());
        }
    }
    Err(Stop::Unsupported(format!(
        "fortified form of library call {name}: it stops the program beyond {os} bytes, which may be less than the destination holds"
    )))
}

fn vacuity_audit() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CVERIF_CHECK_VACUOUS").is_some())
}

/// Library functions with a fortified variant taking the size of the destination last.
const FORTIFIED: [&str; 10] = [
    "memcpy", "memmove", "mempcpy", "memset", "strcpy", "stpcpy", "strcat", "strncpy", "stpncpy", "strncat",
];

/// `printf` functions with a fortified variant, and where it takes a flag and the size of
/// the destination.
const FORTIFIED_PRINTF: [(&str, usize); 4] = [("sprintf", 1), ("vsprintf", 1), ("snprintf", 2), ("vsnprintf", 2)];

/// Callees followed one after the other before every callee is followed.
const MODULAR_RETRIES: usize = 6;

/// One attempt with the given set of opaque callees.  Also returns the callee to follow
/// instead when the attempt failed in a way that treating it as an event could explain.
fn verify_attempt(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    fid: u32,
    opts: &Options,
    (opaque, modular): (std::sync::Arc<Vec<bool>>, bool),
    self_model: bool,
) -> (FuncOutcome, Option<u32>) {
    let f = &prog.funcs[fid as usize];
    let sym = env.func_addr[fid as usize]
        .and_then(|a| image.func_at(a))
        .expect("entry has a symbol");
    let start = Instant::now();
    let mut out = FuncOutcome {
        report: FuncReport {
            name: f.name.to_string(),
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
        },
        cov: BTreeSet::new(),
        bytes: BTreeSet::new(),
    };
    if prog.naked.contains(&f.name) {
        verify_naked(prog, image, env, fid, sym, &mut out);
        out.report.millis = start.elapsed().as_millis();
        return (out, None);
    }
    let mut ctx = Ctx::new(opts.limits);
    ctx.no_snan = opts.no_snan;
    crate::explain::report::begin_function(opts.dump);
    // Explanations of the first path that failed in each way.
    let mut why_inconclusive: Option<crate::explain::Explanation> = None;
    let mut why_bounded: Option<crate::explain::Explanation> = None;
    let mut why_mismatch: Option<crate::explain::Explanation> = None;
    if opts.check_solver || opts.certify {
        ctx.prover = crate::bv::Prover::configured(opts.check_solver, opts.certify);
    }
    let mut deadline = start + opts.time_limit;
    if let Some(d) = opts.deadline {
        deadline = deadline.min(d);
    }
    ctx.set_budget(opts.work_limit, opts.max_terms, Some(deadline));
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
    let mut classes = Vec::new();
    for &t in &f.ty.params {
        match crate::hardfp::hfa(prog, t) {
            Ok(Some((elem, count))) if hard => classes.push(crate::hardfp::Class::Vfp { elem, count }),
            Ok(_) => classes.push(crate::hardfp::Class::Core {
                words: prog.size_of(t).unwrap_or(4).div_ceil(4).max(1),
                align8: prog.align_of(t) == 8,
            }),
            Err(crate::hardfp::UnionFp) if hard => {
                out.report.status = Status::Unsupported(
                    "union with floating-point members under the hard-float calling convention".into(),
                );
                return (out, None);
            }
            Err(crate::hardfp::UnionFp) => {}
        }
    }
    let ret_fp = match crate::hardfp::hfa(prog, f.ty.ret) {
        Ok(r) => r.filter(|_| hard),
        Err(crate::hardfp::UnionFp) if hard => {
            out.report.status =
                Status::Unsupported("union with floating-point members under the hard-float calling convention".into());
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
    ctx.tm.set_aligned(regs[13], 3);
    // A structure larger than four bytes is returned in memory the caller provides: r0 holds
    // its address.  The caller guarantees that nothing else designates that memory, so it is
    // modelled as a private object.
    let ret_slot = if record(f.ty.ret) && prog.size_of(f.ty.ret).unwrap_or(0) > 4 && ret_fp.is_none() {
        let slot = ctx.private_base("RET0");
        regs[0] = slot;
        let low = ctx.tm.extract(slot, 0, 2);
        let z2 = ctx.tm.konst(2, 0);
        pre.push(ctx.tm.eq(low, z2));
        Some(slot)
    } else {
        None
    };
    let shapes: Vec<(u32, bool)> =
        f.ty.params
            .iter()
            .map(|&t| (prog.size_of(t).unwrap_or(4), prog.align_of(t) == 8))
            .collect();
    let mut args = Vec::new();
    let mut stack_args = Vec::new();
    let mut struct_args = Vec::new();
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
    for (i, (&ty, locs)) in f.ty.params.iter().zip(all_locs).enumerate() {
        let words: Vec<T> = locs
            .iter()
            .map(|loc| match *loc {
                Word::Reg(n) => regs[n as usize],
                Word::S(n) => fregs[n as usize],
                Word::Stack(off) => {
                    let s = ctx.named_sym(&format!("stk{off}"), 32);
                    stack_args.push((off, s));
                    s
                }
            })
            .collect();
        param_words.push(words.clone());
        if record(ty) {
            // Passed by value: the C side sees an object holding the words the caller passed.
            let base = ctx.private_base(&format!("&arg{i}"));
            struct_args.push((base, words));
            args.push(base);
            continue;
        }
        let raw = if words.len() == 2 {
            ctx.tm.concat(words[1], words[0])
        } else {
            words[0]
        };
        let w = prog.bits(ty);
        if w < 32 && locs.len() == 1 && !matches!(locs[0], Word::S(_)) {
            // The caller passes narrow arguments already extended to a full register: the
            // word *is* the extension of a narrow value (a fact the terms can then use, which
            // a side condition on a 32-bit symbol would hide from the normaliser).
            let is_bool = ty == crate::c::ast::BOOL;
            let (name, vw) = match locs[0] {
                Word::Reg(n) | Word::S(n) => (format!("r{n}"), if is_bool { 1 } else { w }),
                Word::Stack(off) => (format!("stk{off}"), if is_bool { 1 } else { w }),
            };
            let narrow = ctx.named_sym(&format!("{name}:{vw}"), vw);
            let v = ctx.tm.resize(narrow, w, false);
            let word = ctx.tm.resize(v, 32, prog.is_signed(ty));
            match locs[0] {
                Word::Reg(n) | Word::S(n) => regs[n as usize] = word,
                Word::Stack(off) => {
                    if let Some(slot) = stack_args.iter_mut().rev().find(|s| s.0 == off) {
                        slot.1 = word;
                    }
                }
            }
            args.push(v);
            continue;
        }
        let v = ctx.tm.trunc(raw, w);
        if prog.is_ptr(ty) {
            // A pointer the caller passes cannot point into stack the function has yet to allocate.
            let below = ctx.tm.add_const(regs[13], (FRAME_SPAN as u64).wrapping_neg());
            let d = ctx.tm.sub(v, below);
            let span = ctx.tm.konst(32, FRAME_SPAN as u64);
            pre.push(ctx.tm.ule(span, d));
        }
        args.push(v);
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
    let ct = ct_hooks::ct_setup(&mut ctx, opts, prog, fid, &args, &param_words, &pre);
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
        struct_args,
        ret_slot,
        lr0,
        mmio: &opts.mmio,
        opaque_names: (opaque.iter().enumerate())
            .filter(|o| *o.1)
            .map(|(i, _)| (prog.funcs[i].name.to_string(), i as u32))
            .collect(),
        opaque,
        modular,
        certify: opts.certify,
        trace: Default::default(),
        stray: Default::default(),
        targets: Default::default(),
        used: Default::default(),
        call_map: Default::default(),
        rt: Default::default(),
        asm_keeps: Default::default(),
        self_model,
        ct,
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
    let mut tried_induction = false;
    let mut by_induction = false;
    'rounds: for (round, &depth) in schedule.iter().enumerate() {
        ctx.limits.max_depth = depth;
        ctx.decisions.clear();
        let mut depth_hit = false;
        inconclusive = None;
        why_inconclusive = None;
        crate::explain::report::begin_round();
        job.rt.borrow_mut().clear();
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
                Err(Stop::Mismatch(..) | Stop::Unsupported(_)) if job.culprit(&mut ctx).is_some() => {
                    retry = job.culprit(&mut ctx);
                    break 'rounds;
                }
                Err(Stop::Inconclusive(_)) if ctx.check_deadline().is_ok() && job.culprit(&mut ctx).is_some() => {
                    retry = job.culprit(&mut ctx);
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
        if !depth_hit {
            break;
        }
        // A loop whose trip count depends on the input: try a proof by induction once the
        // shallow paths have shown no difference.
        let last = round + 1 == schedule.len();
        if !tried_induction && bounded.is_none() && inconclusive.is_none() && (depth >= 3 || last) {
            tried_induction = true;
            // The attempt gets half of what is left of the budget, in work and in time.
            let saved = (ctx.work_limit, ctx.max_terms, ctx.deadline);
            let now = Instant::now();
            let half_time = saved.2.map(|d| if d > now { now + (d - now) / 2 } else { d });
            let used = ctx.work();
            let half_work = match saved.0 {
                u64::MAX => u64::MAX,
                limit => used + limit.saturating_sub(used) / 2,
            };
            ctx.set_budget(half_work, saved.1, half_time);
            let proof = loops::prove(&mut ctx, &job, &pre, (sym.addr, sym.addr + sym.size.max(2)));
            ctx.set_budget(saved.0, saved.1, saved.2);
            if let Some(ct) = &job.ct {
                ct.borrow_mut().end_steps(&mut ctx);
            }
            // What the prover gave up on under the reduced budget is not settled.
            ctx.prover.forget_unknown();
            if let Some(proof) = proof {
                out.report.paths += proof.paths;
                out.cov.extend(proof.cov);
                for (a, n) in proof.bytes {
                    out.bytes.extend(a..a + n as u32);
                }
                by_induction = true;
                break;
            }
        }
        if last {
            bounded.get_or_insert_with(|| format!("loop bound ({depth} branches per path)"));
        }
    }
    out.report.paths = out.report.paths.max(best_paths);
    if out.report.status == Status::Proved {
        if let Some(why) = rt_conflict(&job.rt.borrow()) {
            // The proofs of the paths hold for the first return only: none of them counts.
            out.report.status = Status::Inconclusive(why);
            out.cov.clear();
            out.bytes.clear();
        } else if let Some(why) = inconclusive {
            out.report.status = Status::Inconclusive(why);
        } else if let Some(why) = bounded {
            out.report.status = Status::Bounded(format!("{why}; {} paths proved", out.report.paths));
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
    // A garbage result (the address of a stack slot) of a function whose result no caller uses
    // shows up as a local whose address escapes.
    let specialised = match &out.report.status {
        Status::Mismatch(why) => Some(why.clone()),
        Status::Unsupported(why) if why.ends_with("the address of a local object escapes") => Some(why.clone()),
        _ => None,
    };
    if let Some(why) = specialised
        && internal_direct_only(prog, fid)
    {
        // The difference may lie outside what the callers pass or use; they are verified with
        // this code, and a difference that matters shows up there.
        out.report.status = Status::Inconclusive(format!(
            "{SPECIALISED} ({why}), but a static function called only directly may be \
             specialised to its callers: verified through them"
        ));
        why_inconclusive = why_mismatch.take().map(|mut e| {
            e.outcome = "inconclusive".into();
            e
        });
    }
    ct_hooks::ct_verdict(&job, &mut out, by_induction);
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
    out.report.modulo = (job.used.borrow().iter())
        .map(|&f| (prog.funcs[f as usize].name.to_string(), String::new()))
        .collect();
    out.report.no_snan = ctx.snan_assumed;
    (out, retry)
}

/// A naked function is verified by identity: its body must consist of `asm` statements only,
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
    use crate::thumb::asm::{Syntax, Target, match_identity, parse};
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
                    match crate::c::exec::asm::naked_text(a) {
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
    let sym_is = |name: &str, add: i64, v: u32| {
        let mut cands: Vec<u32> = image
            .symbols
            .iter()
            .filter(|s| s.name == name)
            .flat_map(|s| [s.addr, s.addr | 1])
            .collect();
        cands.extend(
            image
                .externals
                .iter()
                .filter(|(_, n)| *n == name)
                .flat_map(|(&a, _)| [a & !1, a | 1]),
        );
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
        match match_identity(&stmts, t, sym.addr, end, &read, &sym_is) {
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
                EK::Asm(a) => {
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
fn check_data(prog: &Program, image: &Image, env: &CEnv, report: &mut Report) {
    report.data_issues.extend(env.data_notes.iter().cloned());
    for (i, g) in prog.globals.iter().enumerate() {
        if !g.defined {
            continue;
        }
        let Some(addr) = env.global_addr[i] else { continue };
        let Some(expect) = env.init_bytes(i as u32) else {
            continue;
        };
        let Some(got) = image.read(addr, expect.len() as u32) else {
            if env.is_synthetic(addr) {
                // The compiler folded every use of the object: it has no storage to compare.
                continue;
            }
            if image.segments.iter().all(|s| !s.writable) {
                // Raw image: RAM contents are not part of the file.
                continue;
            }
            report
                .data_issues
                .push(format!("{}: object at {addr:#x} is outside the image", g.name));
            continue;
        };
        report.data_checked += 1;
        if let Some(off) = expect.iter().zip(got).position(|(a, b)| a != b) {
            report.data_issues.push(format!(
                "{}: initial value differs at offset {off}: source has {:#04x}, binary has {:#04x}",
                g.name, expect[off], got[off]
            ));
        }
    }
}

/// Internal-linkage functions that several symbols of the image could be (the same static name
/// in several translation units, and no record of which file a symbol comes from): try each
/// candidate and keep the assignment under which the code proves to be the function.
fn resolve_ambiguous(prog: &Program, image: &Image, env: &mut CEnv, opts: &Options) {
    let pending = std::mem::take(&mut env.ambiguous);
    if pending.is_empty() {
        return;
    }
    let trial = Options {
        only: Vec::new(),
        time_limit: opts.time_limit.min(Duration::from_secs(5)),
        ..opts.clone()
    };
    let mut fits: Vec<(u32, Vec<u32>)> = Vec::new();
    for (fid, cands) in &pending {
        let mut ok = Vec::new();
        for &a in cands {
            env.func_addr[*fid as usize] = Some(a);
            let o = verify_function(prog, image, env, *fid, &trial);
            let good = match o.report.status {
                Status::Proved => true,
                Status::Bounded(_) => o.report.paths > 0,
                _ => false,
            };
            if good {
                ok.push(a);
            }
        }
        env.func_addr[*fid as usize] = None;
        fits.push((*fid, ok));
    }
    // Most constrained first; identical bodies may fit several symbols, any pairing will do.
    fits.sort_by_key(|f| f.1.len());
    let mut taken: HashSet<u32> = HashSet::new();
    for (fid, ok) in fits {
        if let Some(&a) = ok.iter().find(|a| !taken.contains(a)) {
            taken.insert(a);
            env.bind_func(fid, a);
        }
    }
}

/// Stack size of a verification thread.  Terms are built and walked recursively and a long
/// path nests them deeply.  The whole test suite passes with 2 MB; this leaves a wide margin
/// while keeping a full pool of workers small enough to run under an address-space limit.
const WORKER_STACK: usize = 32 << 20;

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
            .map(|_| {
                std::thread::Builder::new()
                    .stack_size(WORKER_STACK)
                    .spawn_scoped(s, || {
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            let Some(&item) = items.get(i) else { break };
                            let permit = Permit::acquire(cap);
                            let r = work(item);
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

/// Where source functions and objects are in the image, decided outside the symbol table
/// (by discovery): (index in `Program::funcs` / `Program::globals`, address).
#[derive(Clone, Debug, Default)]
pub struct Preset {
    pub funcs: Vec<(u32, u32)>,
    pub globals: Vec<(u32, u32)>,
}

/// One equivalence proof of source function `fid` against the code `env` places it at, for
/// discovery to try candidates with: the status and the number of paths proved.
pub(crate) fn trial(prog: &Program, image: &Image, env: &CEnv, fid: u32, opts: &Options) -> (Status, usize) {
    let o = verify_function(prog, image, env, fid, opts);
    (o.report.status, o.report.paths)
}

pub fn verify(prog: &Program, image: &Image, opts: &Options) -> Report {
    verify_with(prog, image, opts, &Preset::default())
}

/// [`verify`] with some functions and objects placed by `preset` instead of by their symbols.
pub fn verify_with(prog: &Program, image: &Image, opts: &Options, preset: &Preset) -> Report {
    // Objects the source declares but does not define are undefined symbols of a relocatable
    // object: give them storage of their own.
    let externs: Vec<(&str, Option<u32>)> = prog
        .globals
        .iter()
        .filter(|g| !g.defined && !g.is_static && image.object(&g.name).is_none())
        .map(|g| (&*g.name, prog.size_of(g.ty).filter(|&s| s > 0)))
        .collect();
    let relocated = image.with_extern_objects(&externs);
    let image = relocated.as_ref().unwrap_or(image);
    let mut env = CEnv::new(prog, image);
    for &(g, a) in &preset.globals {
        env.set_global(image, g, a);
    }
    for &(f, a) in &preset.funcs {
        if image.func_at(a).is_some() {
            env.set_func(f, Some(a));
        }
    }
    resolve_ambiguous(prog, image, &mut env, opts);
    let events = callable(prog, image, &env);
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
    if opts.modular {
        env.callable = events;
    }
    env.typed_memory = opts.typed_memory;
    let mut report = Report {
        no_snan: opts.no_snan,
        ..Default::default()
    };
    let mut cov: BTreeSet<u32> = BTreeSet::new();
    let mut bytes: BTreeSet<u32> = BTreeSet::new();
    let todo: Vec<u32> = prog
        .funcs
        .iter()
        .enumerate()
        .filter(|(fid, f)| f.body.is_some() && env.func_addr[*fid].is_some())
        .filter(|(_, f)| opts.only.is_empty() || opts.only.iter().any(|n| **n == *f.name))
        .map(|(fid, _)| fid as u32)
        .collect();
    // A static function called only directly may be specialised to its callers, so on its own
    // a difference is only inconclusive (see `internal_direct_only`).  Its callers must then
    // not compare calls to it as events: they follow its code and verify it in context, where
    // a difference does count.  Such functions go first, until no more of them is set aside
    // (a result that compared a call to a function set aside since is redone).
    let specialised: HashSet<u32> = if opts.modular {
        todo.iter()
            .copied()
            .filter(|&f| internal_direct_only(prog, f))
            .collect()
    } else {
        HashSet::new()
    };
    let mut done: HashMap<u32, FuncOutcome> = HashMap::new();
    let mut again: Vec<u32> = todo.iter().copied().filter(|f| specialised.contains(f)).collect();
    while !again.is_empty() {
        for (&fid, o) in again.iter().zip(run_jobs(&again, opts.jobs, |fid| {
            verify_function(prog, image, &env, fid, opts)
        })) {
            done.insert(fid, o);
        }
        let mut aside: HashSet<String> = HashSet::new();
        for (&fid, o) in &done {
            if env.callable[fid as usize]
                && matches!(&o.report.status, Status::Inconclusive(why) if why.starts_with(SPECIALISED))
            {
                env.callable[fid as usize] = false;
                aside.insert(prog.funcs[fid as usize].name.to_string());
            }
        }
        again = (done.iter())
            .filter(|(_, o)| o.report.modulo.iter().any(|m| aside.contains(&m.0)))
            .map(|(&fid, _)| fid)
            .collect();
        again.sort_unstable();
    }
    let env = env;
    let rest: Vec<u32> = todo.iter().copied().filter(|f| !specialised.contains(f)).collect();
    for (&fid, o) in rest.iter().zip(run_jobs(&rest, opts.jobs, |fid| {
        verify_function(prog, image, &env, fid, opts)
    })) {
        done.insert(fid, o);
    }
    let outs: Vec<FuncOutcome> = todo
        .iter()
        .map(|f| done.remove(f).expect("every function verified"))
        .collect();
    for o in outs {
        cov.extend(o.cov);
        bytes.extend(o.bytes);
        report.funcs.push(o.report);
    }
    // What each result rests on: the verdicts of the callees compared as calls.
    let verdict: HashMap<String, String> = (report.funcs.iter())
        .map(|f| (f.name.clone(), f.status.label().to_string()))
        .collect();
    for f in &mut report.funcs {
        for m in &mut f.modulo {
            m.1 = verdict.get(&m.0).cloned().unwrap_or_else(|| "NOT VERIFIED".to_string());
        }
    }
    // Proved outright: the greatest set of proved functions closed under "calls" (a
    // recursive function rests on itself, which is the usual induction).
    let mut solid: HashSet<String> = (report.funcs.iter())
        .filter(|f| matches!(f.status, Status::Proved))
        .map(|f| f.name.clone())
        .collect();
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
        f.unconditional = solid.contains(&f.name);
    }
    if opts.certify {
        let mut total = crate::bv::CertStats::default();
        for f in &report.funcs {
            total.add(&f.cert);
        }
        report.cert = Some(total);
    }
    ct_hooks::ct_callees(&mut report);
    check_data(prog, image, &env, &mut report);
    report.asm_lints = asm_lints(prog, &env, &todo);

    // Source coverage.
    report.src = (cov.len(), prog.ncov as usize);
    let mut lines: BTreeSet<(String, u32)> = BTreeSet::new();
    let mut hit: HashSet<(u16, u32)> = HashSet::new();
    for &c in &cov {
        let loc = prog.cov_info[c as usize].1;
        hit.insert((loc.file, loc.line));
    }
    for (c, (_, loc)) in prog.cov_info.iter().enumerate() {
        if !cov.contains(&(c as u32)) && !hit.contains(&(loc.file, loc.line)) {
            lines.insert((prog.files.get(loc.file as usize).cloned().unwrap_or_default(), loc.line));
        }
    }
    report.uncovered_lines = lines.into_iter().collect();
    for (c, (fid, loc)) in prog.cov_info.iter().enumerate() {
        // Only functions that were candidates for verification have meaningful points.
        report.src_points.push(SrcPoint {
            file: prog.files.get(loc.file as usize).cloned().unwrap_or_default(),
            line: loc.line,
            func: prog.funcs[*fid as usize].name.to_string(),
            proved: cov.contains(&(c as u32)),
        });
    }
    let reached_funcs: HashSet<u32> = cov.iter().map(|&c| prog.cov_info[c as usize].0).collect();
    for (fid, f) in prog.funcs.iter().enumerate() {
        if f.body.is_some() && env.func_addr[fid].is_none() && !reached_funcs.contains(&(fid as u32)) {
            report.absent.push(f.name.to_string());
        }
    }

    // Binary coverage: code bytes are everything in executable segments except alignment padding.
    // Where the boundaries between code and data are not authoritative, the other loaded bytes
    // count as well unless something accounts for them: a proved path reads them, they equal
    // the source's initial value of an object or a string literal, or they were set aside.
    let mut total = 0usize;
    let mut proved = 0usize;
    if image.soft_bounds {
        for (i, g) in prog.globals.iter().enumerate() {
            if let (true, Some(addr), Some(expect)) = (g.defined, env.global_addr[i], env.init_bytes(i as u32))
                && image.read(addr, expect.len() as u32) == Some(&expect[..])
            {
                bytes.extend(addr..addr + expect.len() as u32);
            }
        }
        for (addr, expect) in &env.rom {
            if image.read(*addr, expect.len() as u32) == Some(&expect[..]) {
                bytes.extend(*addr..*addr + expect.len() as u32);
            }
        }
    }
    let aside = |a: u32| image.set_aside.iter().find(|r| a >= r.0 && a < r.1);
    for seg in image.segments.iter().filter(|s| s.exec || image.soft_bounds) {
        if !seg.exec && seg.writable && seg.load_addr.is_none() {
            continue; // zero-initialised memory: not in the files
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
            let padding = covered == 0 && !in_func(a) && fill;
            let set_aside = !padding && (0..n as u32).all(|i| !bytes.contains(&(a + i)) && aside(a + i).is_some());
            if !padding && !set_aside {
                total += n;
                proved += covered;
                if !seg.exec {
                    report.unexplained += n - covered;
                }
            }
            for i in 0..n as u32 {
                let state = if padding {
                    ByteState::Padding
                } else if set_aside {
                    ByteState::SetAside
                } else if bytes.contains(&(a + i)) {
                    ByteState::Proved
                } else {
                    ByteState::Unproved
                };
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

/// How the verdict of a function that differs on its own but may be specialised to its
/// callers (see [`internal_direct_only`]) begins.
const SPECIALISED: &str = "differs when called on its own";

/// Is `fid` a function with internal linkage that the program only ever calls directly?  Its
/// callers are then all in its translation unit, and compilers specialise such a function to
/// them: they propagate the ranges of the arguments its callers pass, drop the result when no
/// caller uses it, remove unused parameters.  Its own code is only meaningful through its
/// callers (which follow calls into it), not for arbitrary arguments.
fn internal_direct_only(prog: &Program, fid: u32) -> bool {
    use crate::c::ast::{EK, Expr, OpKind, SymRef, Term};
    fn taken(e: &Expr, fid: u32, name: &str) -> bool {
        match &e.kind {
            EK::Func(f) => *f == fid,
            EK::Call(callee, args) => {
                let direct = matches!(&callee.kind, EK::Addr(f) if matches!(f.kind, EK::Func(_)));
                (!direct && taken(callee, fid, name)) || args.iter().any(|a| taken(a, fid, name))
            }
            EK::Const(_) | EK::FConst(_) | EK::Str(_) | EK::Local(_) | EK::Global(_) | EK::Prev | EK::VlaLive(_) => {
                false
            }
            EK::Deref(a)
            | EK::Member(a, _)
            | EK::BitField(a, ..)
            | EK::Bits(a, ..)
            | EK::Addr(a)
            | EK::Load(a)
            | EK::Cast(a)
            | EK::Neg(a)
            | EK::BitNot(a)
            | EK::VaStart(a)
            | EK::VaArg(a)
            | EK::LogNot(a)
            | EK::Alloca(a, ..) => taken(a, fid, name),
            EK::Bin(_, a, b)
            | EK::PtrAdd(a, b, _)
            | EK::PtrDiff(a, b, _)
            | EK::LogAnd(a, b)
            | EK::LogOr(a, b)
            | EK::Comma(a, b)
            | EK::Assign(a, b)
            | EK::AssignOp(a, b, _) => taken(a, fid, name) || taken(b, fid, name),
            EK::Cond(a, b, c) => taken(a, fid, name) || taken(b, fid, name) || taken(c, fid, name),
            EK::Compound { items, .. } => items.iter().any(|(_, x)| taken(x, fid, name)),
            // Assembly may name the function (`bl name`) or receive its address.
            EK::Asm(a) => {
                a.template
                    .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$' || c == '.'))
                    .any(|w| w == name)
                    || a.outputs.iter().chain(&a.inputs).any(|o| taken(&o.expr, fid, name))
            }
        }
    }
    let f = &prog.funcs[fid as usize];
    let name: &str = &f.name;
    if !f.is_static {
        return false;
    }
    let in_init = prog.globals.iter().any(|g| {
        g.init
            .as_ref()
            .is_some_and(|i| i.relocs.iter().any(|(_, s, _)| *s == SymRef::Func(fid)))
    });
    if in_init {
        return false;
    }
    !prog.funcs.iter().filter_map(|g| g.body.as_ref()).any(|body| {
        body.blocks.iter().any(|b| {
            b.ops.iter().any(|op| match &op.kind {
                OpKind::Eval(e) => taken(e, fid, name),
                OpKind::Init { items, .. } => items.iter().any(|(_, x)| taken(x, fid, name)),
            }) || matches!(&b.term, Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) if taken(e, fid, name))
        })
    })
}
