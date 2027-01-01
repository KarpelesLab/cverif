//! Naming discovered functions after the source, by proof.
//!
//! Cheap signatures (constants, strings, addresses of objects, calls to known helpers) only
//! *rank* the candidates for a source function.  A name is assigned when the equivalence proof
//! of the source function against the candidate succeeds: PROVED or BOUNDED, in either case
//! with at least one path verified. Objects without a symbol are located the same way:
//! an address the candidate uses is tried for each object the source function uses, and kept
//! if the proof goes through.
//!
//! Run-time helpers of the compiler (division, 64-bit arithmetic) have no source here.  They
//! are *recognised* by running them on test vectors, which is evidence and not proof; the
//! report says so.

use super::{Analysis, Discovery, Finding, Func, Match, Provenance};
use crate::c::ast::{Body, EK, Expr, OpKind, Program, Term, Type};
use crate::c::exec::CEnv;
use crate::image::{Image, SymKind, Symbol};
use crate::sym::{Ctx, Limits, Stop};
use crate::thumb::exec::{Callee, Exit, Machine};
use crate::verify::{Options as VerifyOptions, Preset, Status, run_jobs, trial};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Instant;

/// What the trials of one search for a source function may spend together, in units of
/// effort (see `verify::trial`): when a linker symbol is solved for, on an image of some
/// hundreds of functions, and otherwise.  A count, not a time: the names found do not depend
/// on the speed of the machine or on what else runs on it.  (These replace limits of 10, 20
/// and 60 seconds.  The searches on the test images and on MicroPython's stripped image that
/// those let finish finish within these; those they cut short, the trials of `main` and of
/// start-up code that clears and copies memory, are cut short by these too, and the same names
/// are found.)
const SEARCH_EFFORT_LINKER: u64 = 400_000;
const SEARCH_EFFORT_BIG: u64 = 400_000;
const SEARCH_EFFORT: u64 = 600_000;

// ----- running machine code on its own ----------------------------------------------------

fn new_ctx(limits: Limits, work: u64, image: &Image) -> Ctx {
    let mut ctx = Ctx::new(limits);
    // (Work units, not time: what is found does not depend on the speed of the machine.)
    ctx.set_budget(work, 4_000_000, None);
    ctx.prover.rom = image
        .segments
        .iter()
        .filter(|s| !s.writable)
        .map(|s| (s.addr, s.data.clone()))
        .collect();
    ctx
}

/// Symbolically execute the code at `entry` with every input unknown and report the
/// instructions executed and the read-only data read on any explored path, restricted to
/// nothing; the last value says whether every path was explored to its end.
#[allow(clippy::type_complexity)]
pub(super) fn trace(image: &Image, entry: u32, limit: u32) -> (BTreeSet<(u32, u8)>, BTreeSet<(u32, u8)>, bool) {
    let limits = Limits {
        max_depth: 24,
        max_paths: 600,
        max_steps: 4000,
        ..Limits::default()
    };
    let mut ctx = new_ctx(limits, 150_000, image);
    let mut regs = [0; 16];
    for (i, r) in regs.iter_mut().enumerate().take(13) {
        *r = ctx.named_sym(&format!("r{i}"), 32);
    }
    regs[13] = ctx.private_base("SP0");
    regs[14] = ctx.named_sym("LR0", 32);
    regs[15] = ctx.tm.konst(32, 0);
    let lr0 = regs[14];
    let classify = |addr: u32| -> Callee {
        let a = addr & !1;
        if a >= entry && a < limit {
            return Callee::Internal;
        }
        match image.func_at(a) {
            Some(s) => Callee::External(s.name.clone()),
            None => Callee::Internal,
        }
    };
    let (mut insns, mut data) = (BTreeSet::new(), BTreeSet::new());
    let mut complete = true;
    let mut explored = 0usize;
    loop {
        ctx.restart(&[]);
        explored += 1;
        let mut m = Machine::new(&mut ctx, entry, regs);
        let mut k = 0usize;
        loop {
            match m.run(&mut ctx, image, lr0, &classify) {
                Ok(Exit::Call { name }) => {
                    m.mem.world.clear();
                    m.mem.epoch += 1;
                    let ret = ctx.named_sym(&format!("ret{k}:{name}"), 32);
                    m.finish_call(&mut ctx, k, Some(ret), None);
                    k += 1;
                    if k > 32 {
                        complete = false;
                        break;
                    }
                }
                Ok(_) | Err(Stop::Undefined) | Err(Stop::Halt) => break,
                Err(_) => {
                    complete = false;
                    break;
                }
            }
        }
        insns.extend(m.covered.iter().copied());
        data.extend(m.data_covered.iter().copied());
        if ctx.check_deadline().is_err() || explored >= limits.max_paths {
            complete = false;
            break;
        }
        if !ctx.next_path() {
            break;
        }
    }
    (insns, data, complete)
}

/// Run the code at `entry` on concrete register values; r0-r3 at its return, if it returns
/// without touching anything unknown.
fn concrete(image: &Image, entry: u32, args: [u32; 4]) -> Option<[u32; 4]> {
    let limits = Limits {
        max_depth: 2,
        max_paths: 1,
        max_steps: 3000,
        ..Limits::default()
    };
    let mut ctx = new_ctx(limits, 60_000, image);
    let mut regs = [0; 16];
    for (i, r) in regs.iter_mut().enumerate().take(13) {
        *r = match args.get(i) {
            Some(v) => ctx.tm.konst(32, *v as u64),
            None => ctx.tm.konst(32, 0xa5a5_0000 + i as u64),
        };
    }
    regs[13] = ctx.private_base("SP0");
    regs[14] = ctx.named_sym("LR0", 32);
    regs[15] = ctx.tm.konst(32, 0);
    let lr0 = regs[14];
    let classify = |_: u32| Callee::Internal;
    ctx.restart(&[]);
    let mut m = Machine::new(&mut ctx, entry, regs);
    match m.run(&mut ctx, image, lr0, &classify) {
        Ok(Exit::Return) => {}
        _ => return None,
    }
    if !ctx.decisions.is_empty() || !m.mem.world.is_empty() {
        return None; // depended on something unknown, or wrote memory that is not its stack
    }
    let mut out = [0u32; 4];
    for (i, o) in out.iter_mut().enumerate() {
        *o = ctx.tm.as_const(m.regs[i])? as u32;
    }
    Some(out)
}

/// Run-time helpers that can be told apart by their results: (name, arguments -> expected
/// r0..r3 with a mask of the registers that count).
type Reference = fn([u32; 4]) -> Option<([u32; 4], u8)>;

fn u64of(lo: u32, hi: u32) -> u64 {
    (lo as u64) | ((hi as u64) << 32)
}

const HELPERS: &[(&str, Reference)] = &[
    ("__aeabi_uidivmod", |a| {
        (a[1] != 0).then(|| ([a[0] / a[1], a[0] % a[1], 0, 0], 0b11))
    }),
    ("__aeabi_idivmod", |a| {
        let (x, y) = (a[0] as i32, a[1] as i32);
        (y != 0 && !(x == i32::MIN && y == -1)).then(|| ([(x / y) as u32, (x % y) as u32, 0, 0], 0b11))
    }),
    ("__aeabi_uidiv", |a| (a[1] != 0).then(|| ([a[0] / a[1], 0, 0, 0], 0b1))),
    ("__aeabi_idiv", |a| {
        let (x, y) = (a[0] as i32, a[1] as i32);
        (y != 0 && !(x == i32::MIN && y == -1)).then(|| ([(x / y) as u32, 0, 0, 0], 0b1))
    }),
    ("__aeabi_lmul", |a| {
        let p = u64of(a[0], a[1]).wrapping_mul(u64of(a[2], a[3]));
        Some(([p as u32, (p >> 32) as u32, 0, 0], 0b11))
    }),
    ("__aeabi_llsl", |a| {
        let p = u64of(a[0], a[1]) << (a[2] & 63);
        (a[2] < 64).then_some(([p as u32, (p >> 32) as u32, 0, 0], 0b11))
    }),
    ("__aeabi_llsr", |a| {
        let p = u64of(a[0], a[1]) >> (a[2] & 63);
        (a[2] < 64).then_some(([p as u32, (p >> 32) as u32, 0, 0], 0b11))
    }),
    ("__aeabi_lasr", |a| {
        let p = ((u64of(a[0], a[1]) as i64) >> (a[2] & 63)) as u64;
        (a[2] < 64).then_some(([p as u32, (p >> 32) as u32, 0, 0], 0b11))
    }),
    ("__aeabi_uldivmod", |a| {
        let (x, y) = (u64of(a[0], a[1]), u64of(a[2], a[3]));
        (y != 0).then(|| {
            let (q, r) = (x / y, x % y);
            ([q as u32, (q >> 32) as u32, r as u32, (r >> 32) as u32], 0b1111)
        })
    }),
    ("__aeabi_ldivmod", |a| {
        let (x, y) = (u64of(a[0], a[1]) as i64, u64of(a[2], a[3]) as i64);
        (y != 0 && !(x == i64::MIN && y == -1)).then(|| {
            let (q, r) = ((x / y) as u64, (x % y) as u64);
            ([q as u32, (q >> 32) as u32, r as u32, (r >> 32) as u32], 0b1111)
        })
    }),
];

const VECTORS: &[[u32; 4]] = &[
    [1_000_003, 97, 12, 5],
    [0xffff_fff9, 7, 3, 0],
    [0x8000_0001, 0xffff_fffd, 33, 0xffff_ffff],
    [5, 0x7fff_ffff, 63, 1],
    [0, 3, 0, 9],
    [0xdead_beef, 0x0001_0000, 17, 0],
    [123_456_789, 1, 1, 0],
    [0x7fff_ffff, 2, 31, 0x8000_0000],
    [0xffff_ffff, 0xffff_ffff, 32, 0],
    [99, 100, 8, 0],
    [0x0012_3456, 0x0000_0123, 60, 0x10],
    [0xfedc_ba98, 0x7654_3210, 4, 2],
];

/// Functions that behave like a run-time helper on every test vector: (address, name, vectors).
pub fn recognise(image: &Image, funcs: &[Func]) -> Vec<(u32, &'static str, usize)> {
    let mut out = Vec::new();
    for f in funcs {
        if f.size > 4096 || !f.notes.is_empty() {
            continue;
        }
        // A helper computes on registers: no object, no peripheral.
        if f.consts.iter().any(|c| (0x1000_0000..=0xffff_ffff).contains(c)) {
            continue;
        }
        'helper: for (name, reference) in HELPERS {
            let mut agreed = 0usize;
            for v in VECTORS {
                let Some((want, mask)) = reference(*v) else { continue };
                let Some(got) = concrete(image, f.addr, *v) else {
                    continue 'helper;
                };
                if (0..4).any(|i| mask & (1 << i) != 0 && got[i] != want[i]) {
                    continue 'helper;
                }
                agreed += 1;
            }
            if agreed >= 8 {
                out.push((f.addr, *name, agreed));
                break;
            }
        }
    }
    out
}

// ----- signatures -------------------------------------------------------------------------

/// What a source function refers to (with the functions it calls, to a small depth).
#[derive(Default, Clone)]
pub(crate) struct SrcSig {
    pub(crate) consts: BTreeSet<u32>,
    pub(crate) strings: BTreeSet<u32>,
    pub(crate) globals: BTreeSet<u32>,
    /// Functions it names (calls, or takes the address of).
    pub(crate) callees: BTreeSet<u32>,
    /// It calls through a pointer.
    pub(crate) indirect: bool,
    /// It assigns to something (a local included), or has inline assembly.
    pub(crate) stores: bool,
}

/// What the body of function `fid` itself refers to.
pub(crate) fn refs(prog: &Program, fid: u32) -> SrcSig {
    let mut one = SrcSig::default();
    if let Some(body) = &prog.funcs[fid as usize].body {
        walk_body(body, &mut one);
    }
    one
}

fn walk_expr(e: &Expr, sig: &mut SrcSig) {
    if matches!(
        e.kind,
        EK::Assign(..) | EK::AssignOp(..) | EK::Asm(_) | EK::AsmBlock(_) | EK::VaStart(_) | EK::Compound { .. }
    ) {
        sig.stores = true;
    }
    match &e.kind {
        EK::Const(c) => {
            if *c >= 0x100 {
                sig.consts.insert(*c as u32);
            }
        }
        EK::Str(s) => {
            sig.strings.insert(*s);
        }
        EK::Global(g) => {
            sig.globals.insert(*g);
        }
        EK::Func(f) => {
            sig.callees.insert(*f);
        }
        EK::FConst(_)
        | EK::EntryReg(_)
        | EK::LabelAddr(_)
        | EK::Local(_)
        | EK::Prev
        | EK::VlaLive(_)
        | EK::ScopeEnd(_)
        | EK::RoundEnd(_) => {}
        EK::Asm(a) => a.outputs.iter().chain(&a.inputs).for_each(|o| walk_expr(&o.expr, sig)),
        EK::AsmBlock(a) => a.input.iter().for_each(|x| walk_expr(x, sig)),
        EK::Alloca(a, ..) => walk_expr(a, sig),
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
        | EK::VaArg(a) => walk_expr(a, sig),
        EK::Bin(_, a, b)
        | EK::PtrAdd(a, b, _)
        | EK::PtrDiff(a, b, _)
        | EK::LogAnd(a, b)
        | EK::LogOr(a, b)
        | EK::Comma(a, b)
        | EK::Assign(a, b)
        | EK::AssignOp(a, b, _) => {
            walk_expr(a, sig);
            walk_expr(b, sig);
        }
        EK::Cond(a, b, c) => {
            walk_expr(a, sig);
            walk_expr(b, sig);
            walk_expr(c, sig);
        }
        EK::Compound { items, .. } => items.iter().for_each(|(_, x)| walk_expr(x, sig)),
        EK::Call(f, args) => {
            let direct = match &f.kind {
                EK::Func(_) => true,
                EK::Addr(x) => matches!(x.kind, EK::Func(_)),
                _ => false,
            };
            sig.indirect |= !direct;
            walk_expr(f, sig);
            args.iter().for_each(|x| walk_expr(x, sig));
        }
    }
}

fn walk_body(b: &Body, sig: &mut SrcSig) {
    for blk in &b.blocks {
        for op in &blk.ops {
            match &op.kind {
                OpKind::Eval(e) => walk_expr(e, sig),
                OpKind::Init { items, .. } => items.iter().for_each(|(_, x)| walk_expr(x, sig)),
            }
        }
        match &blk.term {
            Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => walk_expr(e, sig),
            _ => {}
        }
    }
}

fn src_sig(prog: &Program, fid: u32) -> SrcSig {
    let mut sig = SrcSig::default();
    let mut seen: HashSet<u32> = HashSet::new();
    let mut work = vec![(fid, 0)];
    while let Some((f, depth)) = work.pop() {
        if !seen.insert(f) {
            continue;
        }
        let Some(body) = &prog.funcs[f as usize].body else {
            continue;
        };
        let mut one = SrcSig::default();
        walk_body(body, &mut one);
        if depth < 4 {
            work.extend(one.callees.iter().map(|c| (*c, depth + 1)));
        }
        sig.consts.extend(one.consts);
        sig.strings.extend(one.strings);
        sig.globals.extend(one.globals);
        sig.callees.extend(one.callees);
    }
    sig
}

/// Constants a function of the binary forms, with those of the anonymous functions it calls.
fn bin_consts(
    funcs: &BTreeMap<u32, &Func>,
    named: &HashMap<u32, String>,
    addr: u32,
) -> (BTreeSet<u32>, BTreeSet<String>) {
    let mut consts = BTreeSet::new();
    let mut calls = BTreeSet::new();
    let mut seen: HashSet<u32> = HashSet::new();
    let mut work = vec![(addr, 0)];
    while let Some((a, depth)) = work.pop() {
        if !seen.insert(a) {
            continue;
        }
        let Some(f) = funcs.get(&a) else { continue };
        consts.extend(f.consts.iter().copied());
        for c in &f.calls {
            match named.get(c) {
                Some(n) => {
                    calls.insert(n.clone());
                }
                None if depth < 3 => work.push((*c, depth + 1)),
                None => {}
            }
        }
    }
    (consts, calls)
}

// ----- the matcher ------------------------------------------------------------------------

/// What matching decides.
#[derive(Default)]
#[non_exhaustive]
pub struct Outcome {
    pub matches: Vec<Match>,
    /// Objects located for the source: (name, address, size).
    pub objects: Vec<(String, u32, u32)>,
    /// Symbols the source only declares (a linker script defines them) whose value was
    /// inferred: (name, address, from what).
    pub inferred: Vec<(String, u32, String)>,
    /// Candidates each unmatched source function was tried against without success.
    pub tried: HashMap<u32, BTreeSet<u32>>,
    /// What the attempt at the best-ranked candidate ended in, for each of them.
    pub last: HashMap<u32, String>,
    pub findings: Vec<Finding>,
    /// Source functions no code was matched to, and what the attempts ended in.
    pub not_found: Vec<(String, String)>,
    /// How verification has to place the source's functions and objects.
    pub preset: Preset,
    /// Entry points that the proofs establish and discovery did not have: (address, name).
    pub new_entries: Vec<(u32, String)>,
    /// Given function symbols that are wrong: (name, given address).
    pub dropped: Vec<(String, u32)>,
}

/// What one trial gave: status, paths, the callees compared as calls, the unnamed functions
/// taken for source functions, and its effort.
type TrialResult = (Status, usize, Vec<String>, Vec<(String, u32)>, u64);

/// Trials that failed, by what they were given, for the second run of the matcher (see
/// `discover_with_source`).
///
/// That run works on the table the first one extended: what discovery adds to it (functions
/// that proofs placed where nothing reached, what those call, run-time helpers recognised
/// there, neighbours of the names added) changes the symbols of the image the trials run on,
/// and nothing else.  Most of its trials are the trials of the first run again, and most of
/// the time goes to those that fail (the search for a second address where a proved function
/// fits goes through every candidate).  A trial that failed is taken from here when the
/// second run makes it with the same environment (every placement, as text, see
/// `CEnv::fingerprint`), the same options, at the same address, on an image that is the same
/// apart from the symbols and literal pools outside the code at that address.
///
/// Only failures are kept: a name is only ever given by a trial that succeeded in the run that
/// gives it, so what is taken from here can cost a name, never give a wrong one.  (The
/// discovery tests and MicroPython's image give the same names with and without it.)  A trial
/// that a time limit cut short depends on the clock and is not kept.
#[derive(Default)]
pub(crate) struct Failed {
    done: std::sync::Mutex<HashMap<String, TrialResult>>,
}

impl Failed {
    fn get(&self, key: &str) -> Option<TrialResult> {
        self.done.lock().unwrap_or_else(|e| e.into_inner()).get(key).cloned()
    }

    fn keep(&self, key: String, r: &TrialResult) {
        if is_good(&r.0, r.1).is_none() && !r.0.detail().contains("time limit") {
            self.done
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, r.clone());
        }
    }
}

/// What the keys of [`Failed`] hold of the image, apart from the code at an address: all but
/// the function symbols and the literal pools.
fn image_key(image: &Image) -> String {
    let Image {
        segments,
        symbols,
        externals,
        callback_addresses: _, // Initializer-only facts never affect a body trial.
        data_ranges: _,
        comment,
        producer,
        short_enums,
        static_base,
        rwpi,
        needs_static_base,
        relocatable,
        owners,
        meta,
        hard_float,
        soft_bounds,
        set_aside,
        profile,
        lines,
        units,
        undef_relocs,
        tags,
        changing,
        unknown,
        cuts,
        unknown_code,
        placement: _,
        weak_undefined,
        weak_unapplied,
        weak_null,
        declared,
    } = image;
    let mut d = crate::cache::Digest::new();
    for s in segments {
        d.bytes(format!("{} {:#x} {} {} {:?}", s.name, s.addr, s.writable, s.exec, s.load_addr).as_bytes());
        d.bytes(&s.data);
    }
    let objects: Vec<&Symbol> = symbols.iter().filter(|s| s.kind != SymKind::Func).collect();
    let mut ext: Vec<(&u32, &String)> = externals.iter().collect();
    ext.sort();
    d.bytes(
        format!(
            "{objects:?};{ext:?};{comment:?};{producer:?};{short_enums:?};{static_base:?};{rwpi:?};\
             {needs_static_base:?};{relocatable:?};{owners:?};{meta:?};{hard_float:?};{soft_bounds:?};\
             {set_aside:?};{profile:?};{lines:?};{units:?};{undef_relocs:?};{tags:?};{changing:?};{unknown:?};\
             {cuts:?};{unknown_code:?};{weak_undefined:?};{weak_unapplied:?};{weak_null:?};{declared:?}"
        )
        .as_bytes(),
    );
    d.hex()
}

/// Result of trying one source function.
#[derive(Default)]
struct Try {
    fid: u32,
    /// (address, proved?, paths, objects placed for it)
    #[allow(clippy::type_complexity)]
    hit: Option<(u32, bool, usize, Vec<(u32, u32)>)>,
    /// Candidates tried.
    tried: BTreeSet<u32>,
    /// Further candidates the proof succeeds for.
    also: Vec<u32>,
    trials: usize,
    last: String,
    /// The callees the successful proof compared as calls.
    modulo: Vec<String>,
    /// Unnamed functions the successful proof took for functions of the source.
    bound: Vec<(String, u32)>,
}

/// The functions `fid` refers to directly (calls, or takes the address of).
fn direct_callees(prog: &Program, fid: u32) -> BTreeSet<u32> {
    let mut one = SrcSig::default();
    if let Some(body) = &prog.funcs[fid as usize].body {
        walk_body(body, &mut one);
    }
    one.callees
}

/// The functions whose calls a trial proof compares as calls: those placed at an address no
/// other source function is placed at.
///
/// `unplaced`: also those that have no address yet.  The source then calls them by name, and
/// the proof takes the unnamed function the binary calls at that point for them (see
/// `verify::trial_unifying`).
fn callable_of(prog: &Program, env: &CEnv, unplaced: bool) -> Vec<bool> {
    let mut count: HashMap<u32, u32> = HashMap::new();
    for (fid, f) in prog.funcs.iter().enumerate() {
        if let (true, Some(a)) = (f.body.is_some(), env.func_addr[fid]) {
            *count.entry(a).or_default() += 1;
        }
    }
    (prog.funcs.iter().enumerate())
        .map(|(fid, f)| f.body.is_some() && f.ty.proto && env.func_addr[fid].map_or(unplaced, |a| count[&a] == 1))
        .collect()
}

/// A trial can exclude every source path as undefined, for instance
/// when a proposed placement of a pointer makes it null. Any code
/// satisfies that proof, so it cannot identify a function or an object.
fn is_good(status: &Status, paths: usize) -> Option<bool> {
    match status {
        Status::Proved if paths > 0 => Some(true),
        Status::Bounded(_) if paths > 0 => Some(false),
        _ => None,
    }
}

/// The image trial proofs run on: every discovered function has a symbol, so that calls
/// between them are followed (anonymous functions) or matched by name (helpers, externals).
fn trial_image(base: &Image, d: &Discovery, helpers: &[(u32, &'static str, usize)], extra: &[(u32, u32)]) -> Image {
    let mut img = Image {
        segments: base
            .segments
            .iter()
            .map(|s| crate::image::Segment {
                exec: s.exec || (base.soft_bounds && !s.writable),
                ..s.clone()
            })
            .collect(),
        externals: base.externals.clone(),
        static_base: base.static_base,
        short_enums: base.short_enums,
        hard_float: base.hard_float,
        soft_bounds: base.soft_bounds,
        profile: base.profile,
        ..Default::default()
    };
    let mut at: BTreeSet<u32> = BTreeSet::new();
    for &(a, name, _) in helpers {
        let size = d.funcs.iter().find(|f| f.addr == a).map_or(2, |f| f.size.max(2));
        img.symbols.push(Symbol {
            name: name.to_string(),
            addr: a,
            size,
            kind: SymKind::Func,
            global: true,
            file: None,
        });
        at.insert(a);
    }
    for f in &d.funcs {
        if !at.insert(f.addr) {
            continue;
        }
        // Given names are not relied upon here: whether they are right is what is being tested.
        img.symbols.push(Symbol {
            name: if super::is_helper_name(&f.name) {
                f.name.clone()
            } else {
                format!("fn_{:08x}", f.addr)
            },
            addr: f.addr,
            size: f.size.max(2),
            kind: SymKind::Func,
            global: true,
            file: None,
        });
        img.data_ranges.extend(f.pools.iter().copied());
    }
    for &(a, size) in extra {
        if at.insert(a) {
            img.symbols.push(Symbol {
                name: format!("sub_{a:08x}"),
                addr: a,
                size,
                kind: SymKind::Func,
                global: true,
                file: None,
            });
        }
    }
    img.symbols
        .extend(base.symbols.iter().filter(|s| s.kind != SymKind::Func).cloned());
    img.symbols.sort_by_key(|s| (s.addr, s.kind != SymKind::Func));
    img.data_ranges.sort();
    img
}

/// Name the functions of `a` after the source `prog`.  `given` is the image as the user gave
/// it (its function symbols are tested, not trusted).
///
/// `prior`: candidates that an earlier run already tried in vain for a source function.
pub fn run(
    prog: &Program,
    given: &Image,
    a: &Analysis,
    vopts: &VerifyOptions,
    prior: &HashMap<u32, BTreeSet<u32>>,
    prior_last: &HashMap<u32, String>,
) -> Outcome {
    run_with(prog, given, a, vopts, prior, prior_last, &Failed::default())
}

/// [`run`], with the trials that failed in an earlier run over the same program in `failed`
/// (and those that fail in this one added to it).
pub(crate) fn run_with(
    prog: &Program,
    given: &Image,
    a: &Analysis,
    vopts: &VerifyOptions,
    prior: &HashMap<u32, BTreeSet<u32>>,
    prior_last: &HashMap<u32, String>,
    failed: &Failed,
) -> Outcome {
    let d = &a.discovery;
    let mut out = Outcome::default();
    let funcs: BTreeMap<u32, &Func> = d.funcs.iter().map(|f| (f.addr, f)).collect();

    // Helpers of the compiler's run-time library, by test vectors.
    let probe = trial_image(given, d, &[], &[]);
    let anonymous: Vec<Func> = d
        .funcs
        .iter()
        .filter(|f| super::is_anonymous(&f.name))
        .cloned()
        .collect();
    let helpers = recognise(&probe, &anonymous);
    for &(addr, name, n) in &helpers {
        out.matches.push(Match {
            source: name.to_string(),
            addr,
            how: "recognised",
            also: Vec::new(),
            detail: format!("agrees with {name} on {n} test vectors; not proved"),
        });
    }
    let mut named: HashMap<u32, String> = helpers.iter().map(|h| (h.0, h.1.to_string())).collect();
    for f in &d.funcs {
        if super::is_helper_name(&f.name) {
            named.entry(f.addr).or_insert(f.name.clone());
        }
    }

    // Speculative neighbours of given symbols: an address that is off by an instruction or two.
    let mut extra: Vec<(u32, u32)> = Vec::new();
    for s in given.symbols.iter().filter(|s| s.kind == SymKind::Func) {
        for delta in [-4i32, -2, 2, 4] {
            let c = s.addr.wrapping_add(delta as u32);
            if !funcs.contains_key(&c) && given.read_const(c, 2).is_some() {
                let end = funcs
                    .range(c + 1..)
                    .next()
                    .map_or(c + 2, |(e, f)| if *e <= s.addr { e + f.size } else { *e });
                extra.push((c, end.saturating_sub(c).max(2)));
            }
        }
    }
    extra.sort();
    extra.dedup_by_key(|e| e.0);
    let image = trial_image(given, d, &helpers, &extra);

    let mut env = CEnv::new(prog, &image);
    // Functions: nothing is placed by name.
    // (A function defined in a header is one function here, however many units include it.)
    let mut seen_defs: HashSet<(&str, &str, u32)> = HashSet::new();
    let todo: Vec<u32> = (0..prog.funcs.len() as u32)
        .filter(|&f| prog.funcs[f as usize].body.is_some())
        .filter(|&f| {
            let func = &prog.funcs[f as usize];
            let file = prog.files.get(func.loc.file as usize).map_or("", |s| s.as_str());
            !func.is_static || seen_defs.insert((&*func.name, file, func.loc.line))
        })
        .collect();
    for f in 0..prog.funcs.len() as u32 {
        if prog.funcs[f as usize].body.is_some() {
            env.set_func(f, None);
        }
    }
    let given_addr = |fid: u32| -> Option<u32> {
        let f = &prog.funcs[fid as usize];
        let mut it = given
            .symbols
            .iter()
            .filter(|s| s.kind == SymKind::Func && s.name == *f.name);
        match (it.next(), it.next()) {
            (Some(s), None) => Some(s.addr),
            _ => None,
        }
    };
    let sigs: HashMap<u32, SrcSig> = todo.iter().map(|&f| (f, src_sig(prog, f))).collect();
    let bsig: BTreeMap<u32, (BTreeSet<u32>, BTreeSet<String>)> = d
        .funcs
        .iter()
        .map(|f| (f.addr, bin_consts(&funcs, &named, f.addr)))
        .collect();
    let big = d.funcs.len() > 400;
    // (A trial only has to tell the right candidate from the wrong ones; the verification
    // that follows has the full budget.)
    let trial_opts = {
        let mut o = vopts.clone();
        o.only = Vec::new();
        o.dump = 0;
        o.work_limit = o.work_limit.min(if big { 8_000 } else { 30_000 });
        o.limits.max_paths = o.limits.max_paths.min(if big { 120 } else { 300 });
        o
    };

    let full_opts = {
        let mut o = vopts.clone();
        o.only = Vec::new();
        o.dump = 0;
        o.cache = None;
        o.work_limit = o.work_limit.min(60_000);
        o
    };
    // What the keys of `failed` share in this run.
    let run_key = format!("{};{trial_opts:?};{full_opts:?};{big}", image_key(&image));
    let mut claimed: BTreeMap<u32, Vec<u32>> = BTreeMap::new(); // address -> source functions
    let mut done: HashMap<u32, Try> = HashMap::new();
    let mut pending: Vec<u32> = todo.clone();
    let mut bound_objs: BTreeMap<u32, u32> = BTreeMap::new(); // global -> address, placed by a proof

    // Anchors: what the constant data of the source says, before any proof.  The functions
    // named this way are hypotheses; each is then put to the proof like any candidate.
    let starts: BTreeSet<u32> = (d.funcs.iter())
        .filter(|f| f.provenance != Provenance::Speculative && !super::is_helper_name(&f.name))
        .map(|f| f.addr)
        .collect();
    let mut code: Vec<(u32, u32)> = (d.funcs.iter())
        .flat_map(|f| f.code.iter().chain(&f.pools).copied())
        .collect();
    code.sort();
    let anchors = super::anchor::anchor(prog, given, &starts, &code, &funcs);
    let mut hyp: HashMap<u32, (u32, String)> = HashMap::new();
    // Functions no proof can name, placed by the calls of the functions around them.
    let mut by_calls: BTreeMap<u32, (u32, String)> = BTreeMap::new();
    let mut hyp_calls: HashSet<u32> = HashSet::new();
    for (&g, &at) in &anchors.globals {
        env.set_global(&image, g, at);
        bound_objs.insert(g, at);
    }
    for (&f, (at, why)) in &anchors.funcs {
        if given_addr(f).is_some_and(|g| g != *at) {
            continue; // the given table is tested by proof, below
        }
        env.set_func(f, Some(*at));
        if prog.funcs[f as usize].body.is_some() {
            hyp.insert(f, (*at, why.clone()));
            claimed.entry(*at).or_default().push(f);
        }
    }
    crate::timing::mark("discover: anchors");
    if std::env::var_os("CVERIF_TIMING").is_some() {
        eprintln!(
            "discover: {} objects and {} functions located by the source's constant data",
            anchors.globals.len(),
            hyp.len()
        );
    }
    // The call graphs of both sides: a matched function narrows down what it calls and what
    // calls it.
    // (Ordered: the callers of a function are looked at in order, and the last one to pin
    // a target decides; the order of a hashed map would change from run to run.)
    let direct: BTreeMap<u32, BTreeSet<u32>> = todo.iter().map(|&f| (f, direct_callees(prog, f))).collect();
    let mut src_callers: HashMap<u32, Vec<u32>> = HashMap::new();
    for (&f, cs) in &direct {
        for &c in cs {
            src_callers.entry(c).or_default().push(f);
        }
    }
    let mut bin_callers: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for f in &d.funcs {
        for &c in &f.calls {
            bin_callers.entry(c).or_default().insert(f.addr);
        }
    }
    // What a function was last tried with: it is tried again only when that changed.
    let mut tried_with: HashMap<u32, (usize, Vec<u32>)> = HashMap::new();
    let mut attempts: HashMap<u32, usize> = HashMap::new();
    // Functions given their final attempt once the callees are placed or the
    // graph has stopped growing.
    let mut last_chance: HashSet<u32> = HashSet::new();
    let mut fallback = false;
    // (Set when `--timeout` stopped the rounds: what was not found then may be found by a run
    // given more time, and says so.)
    let mut time_up = false;
    for round in 0..if big { 48 } else { 6 } {
        if pending.is_empty() {
            break;
        }
        // Functions that no proof can name (no body in the source, written in assembly, or
        // using something that is not modelled): where the functions placed so far agree on
        // what they call.  Evidence only; the proofs of their callers then rest on it.
        loop {
            let mut placed = false;
            for g in 0..prog.funcs.len() as u32 {
                let fg = &prog.funcs[g as usize];
                if env.func_addr[g as usize].is_some()
                    || (fg.body.is_some() && !fg.opaque && fg.unsupported.is_none())
                    || (fg.body.is_some() && !todo.contains(&g))
                {
                    continue;
                }
                let free = |a: &u32| funcs.contains_key(a) && claimed.get(a).is_none_or(|c| c.is_empty());
                let mut votes: BTreeMap<u32, usize> = BTreeMap::new();
                let mut callers = 0usize;
                let mut pinned: Option<u32> = None;
                for c in src_callers.get(&g).into_iter().flatten().filter(|c| **c != g) {
                    let Some(bf) = env.func_addr[*c as usize].and_then(|a| funcs.get(&a)) else {
                        continue;
                    };
                    callers += 1;
                    let targets: BTreeSet<u32> = bf.calls.iter().copied().filter(|t| free(t)).collect();
                    for t in &targets {
                        *votes.entry(*t).or_default() += 1;
                    }
                    // The one callee of this caller that has no address, and the one call
                    // target that has no name.
                    let unplaced = direct[c]
                        .iter()
                        .filter(|x| env.func_addr[**x as usize].is_none())
                        .count();
                    if unplaced == 1 && targets.len() == 1 {
                        pinned = targets.first().copied();
                    }
                }
                let mut order: Vec<(usize, u32)> = votes.iter().map(|(a, n)| (*n, *a)).collect();
                order.sort_by(|a, b| b.cmp(a));
                let pick = match order[..] {
                    [] => None,
                    [(n, a)] if n >= 2 || pinned == Some(a) => Some((a, n)),
                    [(n, a), (m, _), ..] if (n >= 2 && n > m && 2 * n >= callers) || pinned == Some(a) => Some((a, n)),
                    _ => None,
                };
                if let Some((addr, n)) = pick {
                    env.set_func(g, Some(addr));
                    claimed.entry(addr).or_default().push(g);
                    by_calls.insert(
                        g,
                        (
                            addr,
                            format!("called where the source calls it by {n} of the {callers} functions placed so far that call it; not proved"),
                        ),
                    );
                    placed = true;
                }
            }
            if !placed {
                break;
            }
        }
        env.callable = callable_of(prog, &env, big);
        let mut plan: HashMap<u32, Vec<(u32, i32)>> = HashMap::new();
        for &f in &pending {
            if let Some((a, _)) = hyp.get(&f) {
                plan.insert(f, vec![(*a, 1000)]);
                continue;
            }
            let mut votes: BTreeMap<u32, i32> = BTreeMap::new();
            let free = |a: &u32| funcs.contains_key(a) && claimed.get(a).is_none_or(|c| c.is_empty());
            for c in src_callers.get(&f).into_iter().flatten().filter(|c| **c != f) {
                if let Some(f) = env.func_addr[*c as usize].and_then(|a| funcs.get(&a)) {
                    for t in f.calls.iter().filter(|t| free(t)).collect::<BTreeSet<_>>() {
                        *votes.entry(*t).or_default() += 1;
                    }
                }
            }
            for g in direct[&f].iter().filter(|g| **g != f) {
                if let Some(cs) = env.func_addr[*g as usize].and_then(|a| bin_callers.get(&a)) {
                    for c in cs.iter().filter(|c| free(c)) {
                        *votes.entry(*c).or_default() += 1;
                    }
                }
            }
            if !votes.is_empty() {
                plan.insert(f, votes.into_iter().collect());
            }
        }
        let known = |env: &CEnv, f: u32| {
            direct[&f]
                .iter()
                .filter(|g| env.func_addr[**g as usize].is_some())
                .count()
        };
        let key = |env: &CEnv, f: u32| {
            let mut c: Vec<u32> = plan
                .get(&f)
                .map(|v| v.iter().map(|x| x.0).collect())
                .unwrap_or_default();
            c.sort();
            (known(env, f), c)
        };
        // Every function the source defines and calls directly has an address: the state in
        // which a trial is most likely to succeed, since a call to an unnamed function is only
        // taken for the source's call where the source makes one at that point (see
        // `verify::trial_unifying`), and code after a call the source never returns from has
        // none (MicroPython's nlr_jump, whose binary goes on past its call of nlr_jump_fail).
        // A function whose attempts ran out before its callees were all placed gets one more
        // in that state, so that what is found does not depend on the round in which its
        // callees happened to be named.  (Scheduling only: a name still comes from a trial
        // that succeeded.)
        let complete = |env: &CEnv, f: u32| {
            direct[&f]
                .iter()
                .all(|g| *g == f || prog.funcs[*g as usize].body.is_none() || env.func_addr[*g as usize].is_some())
        };
        let mut batch: Vec<u32> = (pending.iter().copied())
            .filter(|f| !big || plan.contains_key(f))
            .filter(|f| !big || tried_with.get(f) != Some(&key(&env, *f)))
            .filter(|f| {
                !big || attempts.get(f).is_none_or(|n| *n < 3) || (complete(&env, *f) && !last_chance.contains(f))
            })
            .collect();
        if batch.is_empty() && big && !fallback {
            // Nothing the data or the call graph points at is left: by resemblance alone.
            fallback = true;
            batch = pending.iter().copied().filter(|f| !plan.contains_key(f)).collect();
        }
        if batch.is_empty() && big {
            // The graph has stopped growing even after fallback. Inlined callees
            // may never receive an address. Use the reserved final attempt if the
            // candidates or known callees changed since the last trial.
            batch = pending
                .iter()
                .copied()
                .filter(|f| plan.contains_key(f) && !last_chance.contains(f))
                .filter(|f| tried_with.get(f) != Some(&key(&env, *f)))
                .collect();
        }
        if batch.is_empty() {
            break;
        }
        for &f in &batch {
            tried_with.insert(f, key(&env, f));
            let n = attempts.entry(f).or_default();
            if *n >= 3 {
                last_chance.insert(f);
            }
            *n += 1;
        }
        if vopts.deadline.is_some_and(|d| Instant::now() > d) {
            eprintln!("discover: time is up after {round} round(s): the names found so far are kept");
            time_up = true;
            break;
        }
        if big || std::env::var_os("CVERIF_TIMING").is_some() {
            eprintln!(
                "discover: round {round}: {} of {} unmatched functions tried, {} matched so far",
                batch.len(),
                pending.len(),
                done.values().filter(|t| t.hit.is_some()).count()
            );
        }
        let waiting: Vec<u32> = pending.iter().copied().filter(|f| !batch.contains(f)).collect();
        pending = batch;
        // Fewest unknown objects first within a round (they are placed for the others).
        let unknown = |env: &CEnv, f: u32| {
            sigs[&f]
                .globals
                .iter()
                .filter(|g| env.global_addr[**g as usize].is_none())
                .count()
        };
        pending.sort_by_key(|&f| (unknown(&env, f), f));
        let results = run_jobs(&pending, vopts.jobs, |fid| {
            crate::verify::caught(|| {
                try_function(
                    prog,
                    &image,
                    &env,
                    fid,
                    &sigs[&fid],
                    &funcs,
                    &bsig,
                    &claimed,
                    given_addr(fid),
                    prior.get(&fid),
                    &extra,
                    (&trial_opts, &full_opts),
                    big,
                    round,
                    plan.get(&fid).map(|v| &v[..]),
                    (failed, &run_key),
                )
            })
            // A defect of the tool leaves the one function unplaced, with the reason.
            .unwrap_or_else(|what| Try {
                fid,
                last: crate::verify::internal_error(&what),
                ..Try::default()
            })
        });
        let mut next = waiting;
        let mut progress = false;
        for t in results {
            let fid = t.fid;
            match &t.hit {
                Some((addr, _, _, objs)) => {
                    // Two functions of this round may want the same code or the same object.
                    // (A symbol the source only declares owns no storage: it may share its address.)
                    let owns = |g: u32| prog.globals[g as usize].defined;
                    let clash_obj = objs.iter().any(|(g, a)| {
                        bound_objs.get(g).is_some_and(|x| x != a)
                            || (owns(*g) && bound_objs.iter().any(|(g2, a2)| g2 != g && a2 == a && owns(*g2)))
                    });
                    let clash_fn = claimed.get(addr).is_some_and(|c| !c.is_empty()) && round < 4 && !t.also.is_empty();
                    if clash_obj || clash_fn {
                        next.push(fid);
                        continue;
                    }
                    for &(g, at) in objs {
                        if bound_objs.insert(g, at).is_none() {
                            env.set_global(&image, g, at);
                            if !prog.globals[g as usize].defined {
                                out.inferred.push((
                                    prog.globals[g as usize].name.to_string(),
                                    at,
                                    format!(
                                        "from the constants of {}, whose proof against the source needs it",
                                        prog.funcs[fid as usize].name
                                    ),
                                ));
                            }
                        }
                    }
                    let c = claimed.entry(*addr).or_default();
                    if !c.contains(&fid) {
                        c.push(fid);
                    }
                    env.set_func(fid, Some(*addr));
                    progress = true;
                    // What the proof took the unnamed functions it calls for: hypotheses,
                    // put to the proof in their turn where the source has a body for them.
                    for (name, at) in &t.bound {
                        if claimed.get(at).is_some_and(|c| !c.is_empty()) {
                            continue;
                        }
                        let why = format!(
                            "called by {} where the source calls it (the proof of {} at {addr:#x} goes through on that assumption); not proved",
                            prog.funcs[fid as usize].name, prog.funcs[fid as usize].name
                        );
                        for g in 0..prog.funcs.len() as u32 {
                            let fg = &prog.funcs[g as usize];
                            if *fg.name != **name || env.func_addr[g as usize].is_some() {
                                continue;
                            }
                            env.set_func(g, Some(*at));
                            claimed.entry(*at).or_default().push(g);
                            if fg.body.is_some() && !fg.opaque && fg.unsupported.is_none() && todo.contains(&g) {
                                hyp.insert(g, (*at, why.clone()));
                                hyp_calls.insert(g);
                            } else if fg.body.is_none() || todo.contains(&g) {
                                by_calls.insert(g, (*at, why.clone()));
                            }
                        }
                    }
                    done.insert(fid, t);
                }
                None => {
                    // A hypothesis from the calls of another function that the proof refutes.
                    if hyp_calls.contains(&fid)
                        && t.last.starts_with("MISMATCH")
                        && let Some((at, _)) = hyp.remove(&fid)
                    {
                        hyp_calls.remove(&fid);
                        env.set_func(fid, None);
                        if let Some(c) = claimed.get_mut(&at) {
                            c.retain(|x| *x != fid);
                        }
                    }
                    next.push(fid);
                    done.insert(fid, t);
                }
            }
        }
        pending = next;
        crate::timing::mark("discover: round");
        if !progress && !big {
            break;
        }
    }
    // A wrapper may have been inlined everywhere, leaving just its callee in
    // the image. Once the wrapper has claimed the address the callee gets no
    // more votes for it. Try the callee independently before settle_names
    // decides whether the proof singles out one name. Limit this extra trial
    // to a single same-signature callee also used elsewhere, and require both
    // proofs to succeed without assuming the identities of any calls.
    for &fid in &todo {
        if vopts.deadline.is_some_and(|d| Instant::now() > d) {
            break;
        }
        let Some(t) = done.get(&fid) else { continue };
        let Some((addr, true, ..)) = t.hit else { continue };
        if !t.modulo.is_empty() || !t.also.is_empty() || direct[&fid].len() != 1 {
            continue;
        }
        let g = *direct[&fid].first().unwrap();
        if !sigs.contains_key(&g)
            || env.func_addr[g as usize].is_some()
            || prog.funcs[fid as usize].ty != prog.funcs[g as usize].ty
            || !src_callers[&g].iter().any(|&other| other != fid && other != g)
            || given_addr(fid).is_some()
            || given_addr(g).is_some()
        {
            continue;
        }
        let mut e = env.clone();
        e.set_func(fid, None);
        e.set_func(g, Some(addr));
        e.callable = callable_of(prog, &e, false);
        let result = crate::verify::caught(|| trial(prog, &image, &e, g, &trial_opts));
        if let Ok((Status::Proved, paths, calls, _)) = result
            && paths > 0
            && calls.is_empty()
        {
            let hit = done.entry(g).or_insert_with(|| Try {
                fid: g,
                ..Try::default()
            });
            hit.hit = Some((addr, true, paths, Vec::new()));
            hit.trials += 1;
            hit.tried.insert(addr);
            env.set_func(g, Some(addr));
        }
    }
    // Proofs that compared calls as calls rest on the names of the callees.  Those that
    // rest only on functions that are themselves proved are proved outright (the greatest
    // such set: a recursive function rests on itself).
    let name_of = |fid: u32| prog.funcs[fid as usize].name.to_string();
    let mut solid: BTreeSet<String> = (done.iter())
        .filter(|(_, t)| matches!(t.hit, Some((_, true, ..))))
        .map(|(f, _)| name_of(*f))
        .collect();
    loop {
        let drop: Vec<String> = (done.iter())
            .filter(|(f, t)| solid.contains(&name_of(**f)) && t.modulo.iter().any(|m| !solid.contains(m)))
            .map(|(f, _)| name_of(*f))
            .collect();
        if drop.is_empty() {
            break;
        }
        for d in drop {
            solid.remove(&d);
        }
    }

    // A bounded trial may stop before the first call that distinguishes two
    // functions. Be cautious when a direct machine call has a proved target
    // absent even from the source's transitive signature and no caller agrees.
    let proved: BTreeSet<_> = done
        .values()
        .filter_map(|t| match t.hit {
            Some((a, true, ..)) => Some(a),
            _ => None,
        })
        .collect();
    let unsupported_call = |fid: u32, at: u32| {
        let supported = src_callers.get(&fid).into_iter().flatten().any(|caller| {
            *caller != fid
                && bin_callers
                    .get(&at)
                    .is_some_and(|cs| cs.iter().any(|a| claimed.get(a).is_some_and(|fs| fs.contains(caller))))
        });
        if supported {
            return None;
        }
        funcs.get(&at)?.calls.iter().copied().find(|a| {
            proved.contains(a)
                && claimed
                    .get(a)
                    .is_some_and(|fs| !fs.is_empty() && fs.iter().all(|f| !sigs[&fid].callees.contains(f)))
        })
    };
    // Results.
    let mut tentative = BTreeMap::new();
    for &fid in &todo {
        let f = &prog.funcs[fid as usize];
        let ga = given_addr(fid);
        let Some(t) = done.get_mut(&fid) else { continue };
        // Partial agreement does not identify a function when several
        // candidates fit the same code. Keep an independently supplied
        // address or one inferred from data or callers.
        if let Some((at, false, ..)) = t.hit
            && ga != Some(at)
            && hyp.get(&fid).is_none_or(|h| h.0 != at)
        {
            let unsupported = if claimed.get(&at).is_some_and(|fs| fs.iter().any(|&other| other != fid)) {
                Some(format!("another function also matches the bounded search at {at:#x}"))
            } else {
                unsupported_call(fid, at).map(|c| {
                    format!("no caller confirms the bounded match at {at:#x}, which calls {c:#x} outside the source signature")
                })
            };
            if let Some(reason) = unsupported {
                t.hit = None;
                t.last = reason;
                env.set_func(fid, None);
            } else {
                tentative.insert(at, name_of(fid));
            }
        }
        if t.last.is_empty()
            && let Some(l) = prior_last.get(&fid)
        {
            t.last = l.clone();
        }
        let t = &*t;
        match &t.hit {
            Some((addr, proved, paths, _)) => {
                out.preset.funcs.push((fid, *addr));
                let rests: Vec<&str> = (t.modulo.iter())
                    .filter(|m| !solid.contains(*m))
                    .map(|m| m.as_str())
                    .collect();
                let how = match (*proved, rests.is_empty()) {
                    (true, true) => "proved",
                    (true, false) => "conditional",
                    (false, _) => "bounded",
                };
                out.matches.push(Match {
                    source: f.name.to_string(),
                    addr: *addr,
                    how,
                    also: t.also.clone(),
                    detail: match how {
                        "proved" => format!("{paths} path(s)"),
                        "conditional" => format!(
                            "{paths} path(s), taking the functions it calls to be what the data or the call graph suggests, which is not proved for: {}",
                            rests.join(", ")
                        ),
                        _ => format!("no difference on the {paths} path(s) explored"),
                    },
                });
                if !funcs.contains_key(addr) {
                    out.new_entries.push((*addr, f.name.to_string()));
                }
                match ga {
                    Some(g) if g != *addr => {
                        let other = given
                            .symbols
                            .iter()
                            .find(|s| s.kind == SymKind::Func && s.addr == *addr && s.name != *f.name);
                        let (kind, text) = match other {
                            Some(o) => (
                                "swapped",
                                format!(
                                    "symbol {} is given at {g:#x}, where the proof against its source fails; the proof succeeds at {addr:#x}, which the table calls {}: corrected",
                                    f.name, o.name
                                ),
                            ),
                            None => (
                                "wrong-address",
                                format!(
                                    "symbol {} is given at {g:#x}, where the proof against its source fails; the proof succeeds at {addr:#x}: corrected",
                                    f.name
                                ),
                            ),
                        };
                        out.findings.push(Finding {
                            addr: g,
                            name: f.name.to_string(),
                            kind,
                            text,
                        });
                        out.dropped.push((f.name.to_string(), g));
                    }
                    _ => {}
                }
            }
            None => {
                match ga {
                    Some(g) if funcs.contains_key(&g) => {
                        // Not confirmed, not refuted elsewhere: the given name stays, and
                        // verification will say what is wrong with it.
                        out.preset.funcs.push((fid, g));
                        out.matches.push(Match {
                            source: f.name.to_string(),
                            addr: g,
                            how: "given",
                            also: Vec::new(),
                            detail: format!("not confirmed by proof: {}", t.last),
                        });
                        if t.last.starts_with("MISMATCH") {
                            out.findings.push(Finding {
                                addr: g,
                                name: f.name.to_string(),
                                kind: "proof-fails",
                                text: format!(
                                    "symbol {} at {g:#x}: the proof against its source fails ({}), and no other function of the image fits",
                                    f.name, t.last
                                ),
                            });
                        }
                    }
                    _ if by_calls.contains_key(&fid) => {
                        let (at, why) = &by_calls[&fid];
                        out.preset.funcs.push((fid, *at));
                        out.matches.push(Match {
                            source: f.name.to_string(),
                            addr: *at,
                            how: "by-calls",
                            also: Vec::new(),
                            detail: why.clone(),
                        });
                    }
                    _ if hyp.contains_key(&fid) => {
                        let (at, why) = &hyp[&fid];
                        out.preset.funcs.push((fid, *at));
                        out.matches.push(Match {
                            source: f.name.to_string(),
                            addr: *at,
                            how: if hyp_calls.contains(&fid) {
                                "by-calls"
                            } else {
                                "by-data"
                            },
                            also: Vec::new(),
                            detail: format!(
                                "{why}; not proved{}{}",
                                if t.last.is_empty() { "" } else { ": " },
                                t.last
                            ),
                        });
                    }
                    _ => {
                        let tried = t.trials + prior.get(&fid).map_or(0, |p| p.len());
                        let why = match (tried, t.last.is_empty()) {
                            (0, false) => t.last.clone(),
                            (0, true) => "no candidate".to_string(),
                            (n, true) => format!("{n} candidate(s) tried"),
                            (n, false) => format!("{n} candidate(s) tried; the best-ranked one: {}", t.last),
                        };
                        let why = match time_up {
                            true => format!("{why}; time limit (--timeout) reached before every candidate was tried"),
                            false => why,
                        };
                        out.not_found.push((f.name.to_string(), why))
                    }
                }
            }
        }
    }
    for (g, (at, why)) in &by_calls {
        if prog.funcs[*g as usize].body.is_none() {
            out.matches.push(Match {
                source: prog.funcs[*g as usize].name.to_string(),
                addr: *at,
                how: "by-calls",
                also: Vec::new(),
                detail: why.clone(),
            });
        }
    }
    let obj_size = |g: usize| {
        if prog.globals[g].defined {
            prog.size_of(prog.globals[g].ty).unwrap_or(0)
        } else {
            0
        }
    };
    for (g, at) in &bound_objs {
        out.preset.globals.push((*g, *at));
        out.objects
            .push((prog.globals[*g as usize].name.to_string(), *at, obj_size(*g as usize)));
        let name = prog.globals[*g as usize].name.to_string();
        if !prog.globals[*g as usize].defined && !out.inferred.iter().any(|i| i.0 == name) {
            out.inferred.push((
                name,
                *at,
                "the image holds this address where the initialised data of the source holds the symbol".to_string(),
            ));
        }
    }
    for (fid, t) in &done {
        if t.hit.is_none() {
            let mut all = prior.get(fid).cloned().unwrap_or_default();
            all.extend(t.tried.iter().copied());
            out.tried.insert(*fid, all);
            out.last.insert(*fid, t.last.clone());
        }
    }
    by_data(prog, given, d, &funcs, &mut env, &mut out);
    // Constant objects nothing placed yet: by their contents, now that the functions they
    // point to have addresses.
    for (i, g) in prog.globals.iter().enumerate() {
        if env.global_addr[i].is_some() || !g.defined || !g.is_const {
            continue;
        }
        let Some(bytes) = env.init_bytes(i as u32) else {
            continue;
        };
        if bytes.len() < 8 {
            continue;
        }
        let align = prog.align_of(g.ty).max(1);
        let mut hits = Vec::new();
        for seg in given.segments.iter().filter(|s| !s.writable) {
            let mut from = 0usize;
            while from + bytes.len() <= seg.data.len() && hits.len() < 2 {
                match seg.data[from..].windows(bytes.len()).position(|w| w == bytes) {
                    Some(o) => {
                        let at = seg.addr + (from + o) as u32;
                        if at.is_multiple_of(align) {
                            hits.push(at);
                        }
                        from += o + 1;
                    }
                    None => break,
                }
            }
        }
        if let [at] = hits[..] {
            env.set_global(given, i as u32, at);
            out.preset.globals.push((i as u32, at));
            out.objects.push((g.name.to_string(), at, obj_size(i)));
        }
    }
    settle_names(prog, &mut out, &tentative);
    out
}

/// A source function that returns nothing, calls nothing and assigns to nothing: any code
/// without effects is "equivalent" to it.
fn vacuous(prog: &Program, fid: u32) -> bool {
    let f = &prog.funcs[fid as usize];
    let sig = refs(prog, fid);
    f.ty.ret == crate::c::ast::VOID && !f.ty.variadic && sig.callees.is_empty() && !sig.indirect && !sig.stores
}

/// Names that the proofs do not single out are not given as proved: a match of a function
/// without observable behaviour is `weak` (it places nothing), and of several source
/// functions matched to one address the unproved ones give way to the proved one.
fn settle_names(prog: &Program, out: &mut Outcome, tentative: &BTreeMap<u32, String>) {
    let fid_of = |name: &str| prog.funcs.iter().position(|f| &*f.name == name && f.body.is_some());
    let strength = |how: &str| match how {
        "given" => 5,
        "proved" => 4,
        "conditional" => 3,
        "bounded" | "ambiguous" => 2,
        "by-data" | "by-calls" => 1,
        _ => 0,
    };
    let mut unplace: Vec<(String, u32)> = Vec::new();
    for m in out.matches.iter_mut() {
        if matches!(m.how, "proved" | "conditional" | "bounded")
            && fid_of(&m.source).is_some_and(|f| vacuous(prog, f as u32))
        {
            m.how = "weak";
            m.detail = format!(
                "the source function has no observable behaviour, and so has any code without effects: not a name for this address; {}",
                m.detail
            );
            unplace.push((m.source.clone(), m.addr));
        }
    }
    // A proof that succeeds at several addresses names none of them: the source has
    // functions that behave alike (or the linker folded them), and which is which is not
    // something a proof of equivalence can say.
    for m in out.matches.iter_mut() {
        if matches!(m.how, "proved" | "conditional") && !m.also.is_empty() {
            m.how = "ambiguous";
        }
    }
    let mut best: HashMap<u32, i32> = HashMap::new();
    for m in out.matches.iter().filter(|m| m.how != "weak" && m.how != "recognised") {
        let e = best.entry(m.addr).or_insert(0);
        *e = (*e).max(strength(m.how));
    }
    // The data pass can place another callback after the first check for
    // competing bounded matches. A name with independent evidence stays.
    let from_data: BTreeSet<_> = out
        .matches
        .iter()
        .filter(|m| m.how == "by-data")
        .map(|m| m.addr)
        .collect();
    let mut kept = Vec::new();
    for m in std::mem::take(&mut out.matches) {
        let top = best.get(&m.addr).copied().unwrap_or(0);
        if m.how == "bounded" && from_data.contains(&m.addr) && tentative.get(&m.addr) == Some(&m.source) {
            out.not_found.push((
                m.source.clone(),
                format!("the data places another function at the bounded match at {:#x}", m.addr),
            ));
            unplace.push((m.source.clone(), m.addr));
        } else if m.how != "weak" && m.how != "recognised" && strength(m.how) < top && top >= 3 {
            out.not_found.push((
                m.source.clone(),
                format!(
                    "the {} match at {:#x} gives way to a proved match of another function there",
                    m.how, m.addr
                ),
            ));
            unplace.push((m.source.clone(), m.addr));
        } else {
            kept.push(m);
        }
    }
    out.matches = kept;
    // Several functions proved at one address behave alike (identical functions folded by
    // the linker, or one of them inlined everywhere and the other kept): the code is one of
    // them, and the proofs do not say which.
    let mut at: HashMap<u32, Vec<String>> = HashMap::new();
    for m in out
        .matches
        .iter()
        .filter(|m| matches!(m.how, "proved" | "conditional" | "ambiguous"))
    {
        at.entry(m.addr).or_default().push(m.source.clone());
    }
    for m in out
        .matches
        .iter_mut()
        .filter(|m| matches!(m.how, "proved" | "conditional" | "ambiguous"))
    {
        let others: Vec<&str> = (at[&m.addr].iter())
            .filter(|n| **n != m.source)
            .map(|n| n.as_str())
            .collect();
        if !others.is_empty() {
            m.how = "ambiguous";
            m.detail = format!("{}; also proved here: {}", m.detail, others.join(", "));
        }
    }
    out.preset.funcs.retain(|(fid, addr)| {
        !unplace
            .iter()
            .any(|(n, a)| a == addr && *n == *prog.funcs[*fid as usize].name)
    });
    out.new_entries
        .retain(|(addr, name)| !unplace.iter().any(|(n, a)| a == addr && n == name));
}

#[allow(clippy::too_many_arguments)]
fn try_function(
    prog: &Program,
    image: &Image,
    env: &CEnv,
    fid: u32,
    sig: &SrcSig,
    funcs: &BTreeMap<u32, &Func>,
    bsig: &BTreeMap<u32, (BTreeSet<u32>, BTreeSet<String>)>,
    claimed: &BTreeMap<u32, Vec<u32>>,
    given: Option<u32>,
    skip: Option<&BTreeSet<u32>>,
    extra: &[(u32, u32)],
    (opts, full): (&VerifyOptions, &VerifyOptions),
    big: bool,
    round: usize,
    plan: Option<&[(u32, i32)]>,
    (failed, run_key): (&Failed, &str),
) -> Try {
    let f = &prog.funcs[fid as usize];
    // A trial, or its failure in an earlier run (see `Failed`).
    let run = |e: &CEnv, o: &VerifyOptions| -> TrialResult {
        // The key: everything the trial is given, but of the image's function symbols and
        // literal pools only those over the code at the address tried (and the next symbol).
        let addr = e.func_addr[fid as usize].unwrap_or(0);
        let end = image.func_at(addr).map_or(addr + 2, |s| addr + s.size.max(2));
        let mut text = format!("{run_key};{fid};{addr:#x};{};", std::ptr::eq(o, full));
        for s in image.symbols.iter().filter(|s| s.kind == SymKind::Func) {
            if (s.addr < end && s.addr.wrapping_add(s.size) > addr) || s.addr == end {
                text += &format!("{s:?};");
            }
        }
        for r in image.data_ranges.iter().filter(|r| r.0 < end && r.1 > addr) {
            text += &format!("{r:?};");
        }
        let _ = e.fingerprint(&mut text);
        let mut key = crate::cache::Digest::new();
        key.bytes(text.as_bytes());
        let key = key.hex();
        if let Some(r) = failed.get(&key) {
            return r;
        }
        let r = if big {
            crate::verify::trial_unifying(prog, image, e, fid, o)
        } else {
            let (s, p, m, w) = trial(prog, image, e, fid, o);
            (s, p, m, Vec::new(), w)
        };
        failed.keep(key, &r);
        r
    };
    let mut t = Try { fid, ..Try::default() };
    if f.unsupported.is_some() {
        t.last = "the source function uses something this tool does not model".into();
        return t;
    }
    // On large images the signature includes callees to rank candidates.
    // A wrapper may call them without using their globals itself. Start
    // with the objects it names directly. The trial still has to resolve
    // every object it actually uses, including in followed callees.
    let direct = big.then(|| refs(prog, fid));
    let unbound: Vec<u32> = direct
        .as_ref()
        .unwrap_or(sig)
        .globals
        .iter()
        .copied()
        .filter(|g| env.global_addr[*g as usize].is_none())
        .collect();
    // Symbols the source only declares (a linker script defines them: `_sdata`, `_ebss`, the
    // top of the stack) have no contents to find them by and own no storage.  Their
    // addresses are among the constants of the code that uses them: they are solved for,
    // as the unknowns of the proof.
    let linker = |g: u32| !prog.globals[g as usize].defined;
    let n_linker = unbound.iter().filter(|g| linker(**g)).count();
    if unbound.len() - n_linker > 3 || n_linker > 6 {
        t.last = format!("uses {} objects that have not been located", unbound.len());
        return t;
    }
    // Addresses that hold another object of the source (a declaration without a definition,
    // such as a linker-script symbol, owns no storage and may share its address).
    let taken: BTreeSet<u32> = env
        .global_addr
        .iter()
        .enumerate()
        .filter(|(g, _)| prog.globals[*g].defined)
        .filter_map(|(_, a)| *a)
        .collect();
    let externs: BTreeSet<&str> = sig
        .callees
        .iter()
        .filter(|c| prog.funcs[**c as usize].body.is_none())
        .map(|c| &*prog.funcs[*c as usize].name)
        .collect();

    // Rank the candidates.
    let mut ranked: Vec<(bool, i32, u32)> = Vec::new();
    let _ = round;
    for (&addr, func) in funcs {
        if super::is_helper_name(&func.name) {
            continue;
        }
        // What the data or the call graph points at, where they point at anything.
        let vote = plan.and_then(|p| p.iter().find(|x| x.0 == addr)).map(|x| x.1);
        if big && plan.is_some() && vote.is_none() && given != Some(addr) {
            continue;
        }
        let (consts, calls) = &bsig[&addr];
        let mut score = 0i32;
        for s in &sig.strings {
            let lit = &prog.strings[*s as usize];
            if lit.len() < 2 {
                continue;
            }
            let hit = consts
                .iter()
                .any(|c| image.read_const(*c, lit.len() as u32) == Some(&lit[..]));
            score += if hit { 6 } else { -3 };
        }
        for c in &sig.consts {
            if consts.contains(c) {
                score += if *c >= 0x4000_0000 { 6 } else { 3 };
            } else if *c >= 0x4000_0000 {
                score -= 2;
            }
        }
        for g in &sig.globals {
            match env.global_addr[*g as usize] {
                Some(a) => {
                    let size = prog.size_of(prog.globals[*g as usize].ty).unwrap_or(1).max(1);
                    let hit = consts.range(a..a.saturating_add(size)).next().is_some();
                    score += if hit { 5 } else { -2 };
                }
                None => {
                    if !consts.iter().any(|c| !taken.contains(c)) {
                        score -= 6;
                    }
                }
            }
        }
        for e in &externs {
            score += if calls.contains(*e) { 5 } else { -4 };
        }
        if given == Some(addr) {
            score += 100;
        }
        score += 8 * vote.unwrap_or(0);
        if func.provenance == Provenance::Speculative {
            score -= 4;
        }
        ranked.push((
            claimed.get(&addr).is_some_and(|c| c.iter().any(|x| *x != fid)),
            -score,
            addr,
        ));
    }
    if let Some(g) = given {
        for &(a, _) in extra {
            if a.abs_diff(g) <= 4 {
                ranked.push((false, -50, a));
            }
        }
    }
    ranked.sort();
    let keep = match (big, plan.is_some()) {
        (true, true) => 5,
        (true, false) => 3,
        _ => 48,
    };
    // (Solving for linker symbols multiplies the trials: only the best candidates, briefly.)
    ranked.truncate(if n_linker > 0 { keep.min(2) } else { keep });

    // What the trials of this search may spend in all.
    let budget = if n_linker > 0 {
        SEARCH_EFFORT_LINKER
    } else if big {
        SEARCH_EFFORT_BIG
    } else {
        SEARCH_EFFORT
    };
    let mut spent = 0u64;
    for &(_, _, addr) in &ranked {
        if spent >= budget {
            break;
        }
        if skip.is_some_and(|s| s.contains(&addr)) {
            continue;
        }
        t.tried.insert(addr);
        let consts: Vec<u32> = match bsig.get(&addr) {
            Some(b) => b.0.iter().copied().collect(),
            None => {
                // A neighbour of a given symbol: the constants of the function it is next to.
                bsig.range(..addr)
                    .next_back()
                    .map(|b| b.1.0.iter().copied().collect())
                    .unwrap_or_default()
            }
        };
        // Constant objects that have no address of their own yet (the source's copy stands in
        // for them): where the candidate uses an address that holds exactly their contents,
        // that is the object.
        let mut fixed: Vec<(u32, u32)> = Vec::new();
        for &g in &sig.globals {
            if let Some(a) = env.global_addr[g as usize]
                && env.is_synthetic(a)
                && prog.size_of(prog.globals[g as usize].ty).is_some_and(|n| n >= 2)
                && let Some(at) = consts
                    .iter()
                    .copied()
                    .find(|c| !taken.contains(c) && env.matches_at(image, g, *c))
            {
                fixed.push((g, at));
            }
        }
        // Candidate addresses for each unlocated object.
        let mut choices: Vec<Vec<u32>> = Vec::new();
        for &g in &unbound {
            let gl = &prog.globals[g as usize];
            let mut c: Vec<u32> = Vec::new();
            if linker(g) {
                // Any address the candidate holds: of the image, or of memory.  (Two such
                // symbols may be one address: an empty section.)
                c.extend(consts.iter().copied().filter(|a| {
                    a.is_multiple_of(prog.align_of(gl.ty).max(1))
                        && (image.segment_at(*a).is_some() || (0x1000_0000..0x4000_0000).contains(a))
                }));
                c.truncate(8);
            } else if gl.is_const && gl.defined {
                // By content, among the addresses the candidate uses.
                c.extend(consts.iter().copied().filter(|a| env.matches_at(image, g, *a)));
            } else {
                let ram =
                    |a: u32| image.segment_at(a).is_none_or(|s| s.writable) && (0x1000_0000..0x4000_0000).contains(&a);
                let mut offs: Vec<u32> = vec![0];
                if let Type::Record(r) = prog.ty(prog.unqual(gl.ty)) {
                    offs.extend(
                        prog.records[*r as usize]
                            .fields
                            .iter()
                            .map(|f| f.offset)
                            .filter(|o| *o > 0),
                    );
                }
                offs.dedup();
                for off in offs {
                    for a in consts.iter().copied().filter(|a| ram(*a)) {
                        let at = a.wrapping_sub(off);
                        if !taken.contains(&at) && !c.contains(&at) && at.is_multiple_of(prog.align_of(gl.ty).max(1)) {
                            c.push(at);
                        }
                    }
                }
            }
            c.truncate(6);
            choices.push(c);
        }
        if choices.iter().any(|c| c.is_empty()) {
            continue;
        }
        // (Symbols come in pairs at most: a start and an end.  Code with fewer addresses
        // than half of them is not the code that uses them.)
        let addresses: BTreeSet<u32> = (unbound.iter().zip(&choices))
            .filter(|(g, _)| linker(**g))
            .flat_map(|(_, c)| c.iter().copied())
            .collect();
        if n_linker > 0 && addresses.len() * 2 < n_linker {
            continue;
        }
        // Enumerate assignments (distinct addresses), a bounded number of them.  With linker
        // symbols there are many: only those that give the symbols rising addresses in the
        // order of their declaration are tried (start before end, data before bss), and a
        // match that is only bounded does not end the search for one that is proved.
        let mut order: Vec<Vec<usize>> = Vec::new();
        if n_linker > 0 {
            let mut idx = vec![0usize; choices.len()];
            'all: loop {
                order.push(idx.clone());
                if order.len() >= 40_000 {
                    break;
                }
                let mut i = 0;
                loop {
                    if i == idx.len() {
                        break 'all;
                    }
                    idx[i] += 1;
                    if idx[i] < choices[i].len() {
                        break;
                    }
                    idx[i] = 0;
                    i += 1;
                }
            }
            let rising = |idx: &Vec<usize>| {
                let at: Vec<u32> = (unbound.iter().zip(idx).enumerate())
                    .filter(|(_, (g, _))| linker(**g))
                    .map(|(i, (_, k))| choices[i][*k])
                    .collect();
                at.windows(2).all(|w| w[0] <= w[1])
            };
            order.retain(rising);
            order.reverse();
            if order.is_empty() {
                continue;
            }
            // Code that holds an address uses it: the assignments that leave none of the
            // addresses out are tried first (they are few).
            let all = |idx: &Vec<usize>| {
                let used: BTreeSet<u32> = (unbound.iter().zip(idx).enumerate())
                    .filter(|(_, (g, _))| linker(**g))
                    .map(|(i, (_, k))| choices[i][*k])
                    .collect();
                used.len() == addresses.len()
            };
            order.sort_by_key(all);
        }
        let max_trials = if n_linker > 0 { 12 } else { 16 };
        let mut idx = order.pop().unwrap_or_else(|| vec![0usize; choices.len()]);
        let mut tried = 0usize;
        'assign: loop {
            let mut pick: Vec<(u32, u32)> = unbound
                .iter()
                .zip(&idx)
                .enumerate()
                .map(|(i, (g, k))| (*g, choices[i][*k]))
                .collect();
            pick.extend(fixed.iter().copied());
            let storage: Vec<u32> = pick.iter().filter(|p| !linker(p.0)).map(|p| p.1).collect();
            let distinct = storage.iter().collect::<BTreeSet<_>>().len() == storage.len();
            if distinct {
                let mut e = env.clone();
                for &(g, at) in &pick {
                    e.set_global(image, g, at);
                }
                e.set_func(fid, Some(addr));
                let mut result = run(&e, opts);
                spent += result.4;
                // A trial that ran out of its small budget says little: such a candidate is
                // kept only if the full budget finds no difference either. The longer
                // trial can reach more calls, so take its dependencies and bindings too.
                if big && matches!(result.0, Status::Bounded(_)) && result.1 > 0 {
                    result = run(&e, full);
                    spent += result.4;
                }
                let (status, paths, mut modulo, bound, _) = result;
                modulo.extend(bound.iter().map(|b| b.0.clone()));
                t.trials += 1;
                tried += 1;
                match is_good(&status, paths) {
                    Some(proved) => {
                        match &t.hit {
                            None => {
                                t.hit = Some((addr, proved, paths, pick.clone()));
                                t.modulo = modulo;
                                t.bound = bound;
                            }
                            Some((first, was_proved, ..)) => {
                                if proved && !*was_proved {
                                    let old = *first;
                                    t.hit = Some((addr, proved, paths, pick.clone()));
                                    t.modulo = modulo;
                                    t.bound = bound;
                                    if old != addr {
                                        t.also.push(old);
                                    }
                                } else if *first != addr && !t.also.contains(&addr) {
                                    t.also.push(addr);
                                }
                            }
                        }
                        // (Linker symbols: another assignment may be the one that is proved.)
                        if proved || n_linker == 0 {
                            break 'assign;
                        }
                    }
                    None => {
                        if given == Some(addr) || t.last.is_empty() {
                            t.last = match status {
                                Status::Proved => "no defined path verified at this placement".into(),
                                _ => format!("{}: {}", status.label(), status.detail()),
                            };
                        }
                    }
                }
            }
            // Next assignment.
            if tried >= max_trials || spent >= budget {
                break 'assign;
            }
            if n_linker > 0 {
                match order.pop() {
                    Some(next) => idx = next,
                    None => break 'assign,
                }
                continue;
            }
            let mut i = 0;
            loop {
                if i == idx.len() {
                    break 'assign;
                }
                idx[i] += 1;
                if idx[i] < choices[i].len() {
                    break;
                }
                idx[i] = 0;
                i += 1;
            }
        }
        // A proof at the address the table gives settles it.  Otherwise one more candidate
        // that fits is looked for, to report the ambiguity (not to change the choice).
        if let Some((at, true, ..)) = t.hit
            && (given == Some(at) || !t.also.is_empty() || big)
        {
            break;
        }
    }
    t
}

/// Apply what matching decided to the discovery: names, provenance, findings.
pub fn apply(d: &mut Discovery, out: &Outcome) {
    d.matches = out.matches.clone();
    d.objects = out.objects.clone();
    d.inferred = out.inferred.clone();
    d.findings.extend(out.findings.iter().cloned());
    d.not_found = out.not_found.iter().map(|n| n.0.clone()).collect();
    d.not_found_why = out.not_found.iter().map(|n| n.1.clone()).collect();
    for m in out.matches.iter().filter(|m| m.how != "weak") {
        let Some(f) = d.funcs.iter_mut().find(|f| f.addr == m.addr) else {
            continue;
        };
        let wrong_name = out.dropped.iter().any(|(n, _)| *n == f.name);
        if super::is_anonymous(&f.name)
            || wrong_name
            || (m.how != "given"
                && f.provenance == Provenance::Given
                && f.name != m.source
                && out.dropped.iter().any(|(n, _)| *n == m.source))
        {
            if wrong_name || f.provenance == Provenance::Given {
                f.provenance = Provenance::Corrected;
            } else if f.provenance == Provenance::Speculative && m.how == "recognised" {
                continue;
            }
            f.name = m.source.clone();
        }
    }
    let matched: BTreeSet<u32> = d.matches.iter().map(|m| m.addr).collect();
    d.binary_only = d
        .funcs
        .iter()
        .filter(|f| f.provenance != Provenance::Speculative && !matched.contains(&f.addr))
        .map(|f| f.addr)
        .collect();
}

/// Functions named by the source's data: a constant object of the source that holds function
/// addresses (a vector table, a table of handlers) and is found in the image with every
/// address a function entry, the ones already matched in their places.  The functions in the
/// other places get their names from the table: evidence, not proof.
fn by_data(
    prog: &Program,
    given: &Image,
    d: &Discovery,
    funcs: &BTreeMap<u32, &Func>,
    env: &mut CEnv,
    out: &mut Outcome,
) {
    use crate::c::ast::SymRef;
    let read = |a: u32| {
        given
            .read_const(a, 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    for (gi, g) in prog.globals.iter().enumerate() {
        let Some(init) = g.init.as_ref().filter(|_| g.defined && g.is_const) else {
            continue;
        };
        let nfuncs = init.relocs.iter().filter(|r| matches!(r.1, SymRef::Func(_))).count();
        let Some(size) = prog.size_of(g.ty).filter(|_| nfuncs >= 2) else {
            continue;
        };
        let fits = |env: &CEnv, at: u32| -> Option<usize> {
            let have = given.read_const(at, size)?;
            let mut agree = 0usize;
            let mut covered = vec![false; size as usize];
            for (off, target, add) in &init.relocs {
                let w = read(at + off)?.wrapping_sub(*add as u32);
                covered.get_mut(*off as usize..*off as usize + 4)?.fill(true);
                match target {
                    SymRef::Func(f) => {
                        if w & 1 == 0 || !funcs.contains_key(&(w & !1)) {
                            return None;
                        }
                        match env.func_addr[*f as usize] {
                            Some(a) if a == w & !1 => agree += 1,
                            Some(_) => return None,
                            None => {}
                        }
                    }
                    SymRef::Global(o) => {
                        if env.global_addr[*o as usize].is_some_and(|a| a != w) {
                            return None;
                        }
                    }
                    SymRef::Str(_) | SymRef::Label(..) => {}
                }
            }
            let same = (0..size as usize).all(|i| covered[i] || init.bytes.get(i).copied().unwrap_or(0) == have[i]);
            same.then_some(agree)
        };
        let mut places: Vec<(u32, usize)> = Vec::new();
        match env.global_addr[gi].filter(|a| !env.is_synthetic(*a)) {
            Some(at) => places.extend(fits(env, at).map(|n| (at, n))),
            None => {
                for seg in given.segments.iter().filter(|s| !s.writable) {
                    let mut at = seg.addr.next_multiple_of(4);
                    while at + size <= seg.addr + seg.data.len() as u32 && places.len() < 2 {
                        if let Some(n) = fits(env, at)
                            && (n >= 1 || d.vectors.is_some_and(|v| v.0 == at))
                        {
                            places.push((at, n));
                        }
                        at += 4;
                    }
                }
            }
        }
        let [(at, _)] = places[..] else { continue };
        if env.global_addr[gi] != Some(at) {
            env.set_global(given, gi as u32, at);
            out.preset.globals.push((gi as u32, at));
            out.objects.push((g.name.to_string(), at, size));
        }
        for (off, target, add) in &init.relocs {
            let Some(w) = read(at + off).map(|w| w.wrapping_sub(*add as u32)) else {
                continue;
            };
            match target {
                SymRef::Func(f) if env.func_addr[*f as usize].is_none() => {
                    let name = prog.funcs[*f as usize].name.to_string();
                    env.set_func(*f, Some(w & !1));
                    if prog.funcs[*f as usize].body.is_some() {
                        out.preset.funcs.push((*f, w & !1));
                        out.not_found.retain(|n| n.0 != name);
                    }
                    out.matches.push(Match {
                        source: name,
                        addr: w & !1,
                        how: "by-data",
                        also: Vec::new(),
                        detail: format!(
                            "the source stores its address at {}+{off}, found at {:#x}; not proved",
                            g.name,
                            at + off
                        ),
                    });
                }
                SymRef::Global(o) if env.global_addr[*o as usize].is_none() => {
                    env.set_global(given, *o, w);
                    out.preset.globals.push((*o, w));
                    let og = &prog.globals[*o as usize];
                    let size = if og.defined {
                        prog.size_of(og.ty).unwrap_or(0)
                    } else {
                        0
                    };
                    if !og.defined {
                        out.inferred.push((
                            og.name.to_string(),
                            w,
                            format!(
                                "the source stores its address at {}+{off}, found at {:#x}",
                                g.name,
                                at + off
                            ),
                        ));
                    }
                    out.objects.push((og.name.to_string(), w, size));
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Taking the literal for the address of p makes p null. A source
    /// dereference then excludes every path. Taking its address still
    /// has a defined result, which the instructions here return.
    #[test]
    fn a_vacuous_proof_places_neither_function_nor_object() {
        let mut opts = crate::discover::Options::default();
        let image = crate::discover::open(
            // ldr r0, [pc, #0]; bx lr; .word 0x08000008; .word 0
            &[0, 0x48, 0x70, 0x47, 8, 0, 0, 8, 0, 0, 0, 0],
            0x0800_0000,
            &[],
            &["08000000 00000008 T fn_08000000".into()],
            &mut opts,
        )
        .unwrap();
        let discover = |text| {
            let prog = crate::c::parse_text("null.c", text, &crate::c::Options::for_image(&image)).unwrap();
            crate::discover::discover_with_source(&image, &prog, &opts, &VerifyOptions::default())
        };
        let (a, preset) = discover("extern int *p; int read_value(void) { return *p; }");
        assert!(a.discovery.matches.is_empty(), "{:?}", a.discovery.matches);
        assert!(a.discovery.inferred.is_empty());
        assert!(preset.funcs.is_empty() && preset.globals.is_empty());

        let (a, _) = discover("extern int *p; int **address(void) { return &p; }");
        assert!(
            a.discovery
                .matches
                .iter()
                .any(|m| m.source == "address" && m.how == "proved")
        );
        assert!(
            a.discovery
                .inferred
                .iter()
                .any(|(name, at, _)| name == "p" && *at == 0x0800_0008)
        );
    }

    /// The search for the target stopped earlier, leaving only the
    /// wrapper matched. A call with a changed result is not forwarding.
    #[test]
    fn forwarding_alias() {
        let addr = 0x0800_0000;
        let mut opts = crate::discover::Options::default();
        let image = crate::discover::open(
            &[5, 0x30, 0x70, 0x47], // adds r0, #5; bx lr
            addr,
            &[],
            &["08000000 00000004 T fn_08000000".to_string()],
            &mut opts,
        )
        .unwrap();
        let analysis = crate::discover::discover(&image, &opts);
        for (offset, ret, how) in [(5, "target(x)", "ambiguous"), (6, "target(x) - 1", "proved")] {
            let text = format!(
                "static unsigned target(unsigned x) {{ return x + {offset}; }}
                 static unsigned wrapper(unsigned x) {{ return {ret}; }}
                 unsigned other(unsigned x) {{ return target(x) + 1; }}"
            );
            let prog = crate::c::parse_text("forward.c", &text, &crate::c::Options::for_image(&image)).unwrap();
            let target = prog.funcs.iter().position(|f| &*f.name == "target").unwrap() as u32;
            let prior = HashMap::from([(target, BTreeSet::from([addr]))]);
            let out = run(
                &prog,
                &image,
                &analysis,
                &VerifyOptions::default(),
                &prior,
                &HashMap::new(),
            );
            assert!(
                out.matches
                    .iter()
                    .any(|m| m.source == "wrapper" && m.addr == addr && m.how == how),
                "{:?}",
                out.matches
            );
            assert_eq!(
                out.matches
                    .iter()
                    .any(|m| m.source == "target" && m.addr == addr && m.how == "ambiguous"),
                offset == 5
            );
        }
    }

    /// The first path returns immediately. Only the longer trial sees
    /// the tail call to an unnamed routine. Its global has no address
    /// in the image, so the caller's proof must depend on that binding.
    #[test]
    fn retry_keeps_late_callee() {
        let at = 0x0800_0000;
        let mut opts = crate::discover::Options::default();
        let img = crate::discover::open(
            // Compare r0 with zero, return if nonzero, otherwise tail-call
            // a routine that adds one. Nothing establishes that z is one.
            &[0, 0x28, 0, 0xd0, 0x70, 0x47, 0xff, 0xe7, 1, 0x30, 0x70, 0x47],
            at,
            &[],
            &["08000000 00000008 T fn_08000000\n08000008 00000004 T fn_08000008".into()],
            &mut opts,
        )
        .unwrap();
        let a = crate::discover::discover(&img, &opts);
        let prog = crate::c::parse_text(
            "retry.c",
            "extern unsigned z;
             unsigned later(unsigned x) { return x + z; }
             unsigned f(unsigned x) { if (x) return x; return later(x); }",
            &crate::c::Options::for_image(&img),
        )
        .unwrap();
        let fid = prog.funcs.iter().position(|f| &*f.name == "f").unwrap() as u32;
        let mut env = CEnv::new(&prog, &img);
        env.callable = callable_of(&prog, &env, true);
        let full = VerifyOptions::default();
        let mut first = full.clone();
        first.limits.max_paths = 1;
        let t = try_function(
            &prog,
            &img,
            &env,
            fid,
            &src_sig(&prog, fid),
            &BTreeMap::from([(at, &a.discovery.funcs[0])]),
            &BTreeMap::from([(at, Default::default())]),
            &BTreeMap::new(),
            None,
            None,
            &[],
            (&first, &full),
            true,
            0,
            None,
            (&Failed::default(), ""),
        );
        assert!(matches!(t.hit, Some((_, true, 2, _))), "{:?} {}", t.hit, t.last);
        assert_eq!(t.bound, [("later".into(), at + 8)]);
        assert!(t.modulo.iter().any(|name| name == "later"));
    }

    #[test]
    fn late_table_evidence_competes_with_bounded_names() {
        let prog = crate::c::parse_text(
            "late.c",
            "unsigned f(unsigned x) { return x; }
             unsigned g(unsigned x) { return x + 1; }",
            &crate::c::Options::default(),
        )
        .unwrap();
        let addr = 0x0800_0000;
        for independent in [false, true] {
            let mut out = Outcome::default();
            for (name, how) in [("f", "bounded"), ("g", "by-data")] {
                let fid = prog.funcs.iter().position(|f| &*f.name == name).unwrap() as u32;
                out.preset.funcs.push((fid, addr));
                out.matches.push(Match {
                    source: name.into(),
                    addr,
                    how,
                    also: Vec::new(),
                    detail: String::new(),
                });
            }
            let mut tentative = BTreeMap::new();
            if !independent {
                tentative.insert(addr, "f".into());
            }
            settle_names(&prog, &mut out, &tentative);
            assert!(out.matches.iter().any(|m| m.source == "g"));
            assert_eq!(out.matches.iter().any(|m| m.source == "f"), independent);
            assert_eq!(out.preset.funcs.len(), 1 + independent as usize);
        }
    }

    #[test]
    fn bounded_trial_misses_a_named_call() {
        let mut opts = crate::discover::Options::default();
        let image = crate::discover::open(
            // Two early returns, then a tail call to helper on the third path.
            &[
                1, 0x28, 0, 0xd9, 0x70, 0x47, // cmp r0, #1; bls small; bx lr
                0, 0x28, 1, 0xd0, 2, 0x30, 0x70, 0x47, // small: cmp r0, #0; beq zero; adds r0, #2; bx lr
                0xff, 0xe7, 1, 0x30, 0x70, 0x47, // zero: b helper; helper: adds r0, #1; bx lr
            ],
            0x0800_0000,
            &[],
            &["08000000 00000010 T fn_08000000\n08000010 00000004 T helper".into()],
            &mut opts,
        )
        .unwrap();
        for (tail, supported) in [("2", false), ("helper(x)", true)] {
            let text = format!(
                "unsigned helper(unsigned x) {{ return x + 1; }}
                 unsigned f(unsigned x) {{ if (x > 1) return x; if (x) return x + 2; return {tail}; }}"
            );
            let prog = crate::c::parse_text("bounded.c", &text, &crate::c::Options::for_image(&image)).unwrap();
            let mut verify = VerifyOptions::default();
            verify.limits.max_paths = 2;
            let (a, _) = crate::discover::discover_with_source(&image, &prog, &opts, &verify);
            let named = a
                .discovery
                .matches
                .iter()
                .any(|m| m.source == "f" && m.how == "bounded");
            assert_eq!(named, supported, "{:?}", a.discovery.matches);
            if !supported {
                assert!(
                    a.discovery
                        .not_found_why
                        .iter()
                        .any(|why| why.contains("outside the source signature"))
                );
            }
        }
    }

    /// Both candidates return x on the first path. Neither has yet
    /// proved what the code does for zero.
    #[test]
    fn overlapping_bounded_names() {
        let addr = 0x0800_0000;
        let mut opts = crate::discover::Options::default();
        let image = crate::discover::open(
            // cmp r0, #0; beq zero; bx lr; zero: adds r0, #1; bx lr
            &[0, 0x28, 0, 0xd0, 0x70, 0x47, 1, 0x30, 0x70, 0x47],
            addr,
            &[],
            &["08000000 0000000a T fn_08000000".into()],
            &mut opts,
        )
        .unwrap();
        let prog = crate::c::parse_text(
            "bounded.c",
            "unsigned f(unsigned x) { if (x) return x; return 1; }
             unsigned g(unsigned x) { if (x) return x; return 2; }",
            &crate::c::Options::for_image(&image),
        )
        .unwrap();
        let mut verify = VerifyOptions::default();
        verify.limits.max_paths = 1;
        let (a, preset) = crate::discover::discover_with_source(&image, &prog, &opts, &verify);
        assert!(a.discovery.matches.is_empty(), "{:?}", a.discovery.matches);
        assert!(preset.funcs.is_empty());
        assert_eq!(a.discovery.not_found.len(), 2);
        assert!(
            a.discovery
                .not_found_why
                .iter()
                .all(|s| s.contains("another function also matches"))
        );
        verify.limits.max_paths = 2;
        let (a, _) = crate::discover::discover_with_source(&image, &prog, &opts, &verify);
        assert!(
            a.discovery.matches.iter().any(|m| m.source == "f" && m.how == "proved"),
            "{:?}",
            a.discovery.matches
        );
    }
}
