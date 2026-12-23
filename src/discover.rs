//! Discovery: find the code of an image that has no symbol table, or an incomplete or wrong one.
//!
//! The result separates what is certain from what is guessed:
//!
//! * **certain**: code reached by following control flow from entry points that the hardware or
//!   the user defines (the Cortex-M vector table, symbols given by the user), the literal pools
//!   and jump tables that this code reads;
//! * **referenced**: bytes whose address certain code loads (data, with the loading instruction
//!   as evidence);
//! * **speculative**: everything else.  Unreached bytes get a heuristic "looks like Thumb code"
//!   score; nothing is ever called code because of the score alone.
//!
//! With sources, anonymous functions are then named by *proof*: a discovered function gets the
//! name of a source function only if the equivalence proof of the two succeeds (see
//! [`matcher`]).

use crate::image::{Image, Segment, SymKind, Symbol};
use crate::inputs;
use crate::thumb::decode::{Addr, DpOp, Insn, Offset, Op, Operand, Shift, decode};
use crate::thumb::strict::unpredictable;
use crate::thumb::vfp::VfpOp;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

mod anchor;
pub mod matcher;
mod values;

/// How a function (or a symbol) came to be in the recovered table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Provenance {
    /// In the symbol table given by the user, and consistent with the code.
    Given,
    /// In the symbol table given by the user, with its address or size changed.
    Corrected,
    /// Found by following control flow from a certain entry point.
    Discovered,
    /// A guess: unreached bytes that decode as a well-formed function.
    Speculative,
}

impl Provenance {
    pub fn label(self) -> &'static str {
        match self {
            Provenance::Given => "given",
            Provenance::Corrected => "corrected",
            Provenance::Discovered => "discovered",
            Provenance::Speculative => "speculative",
        }
    }
}

/// An entry point and why it is one.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Root {
    pub addr: u32,
    pub why: String,
    pub certain: bool,
}

/// A function of the image.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Func {
    pub addr: u32,
    /// From the entry to the end of the last block or literal pool that belongs to it.
    pub size: u32,
    pub name: String,
    pub provenance: Provenance,
    /// Why this is a function entry.
    pub why: String,
    /// Instruction ranges and data-in-code ranges (literal pools, jump tables).
    pub code: Vec<(u32, u32)>,
    pub pools: Vec<(u32, u32)>,
    /// Targets of its direct calls and tail calls, in address order of the call sites.
    pub calls: Vec<u32>,
    /// No path through it returns to the caller.
    pub noreturn: bool,
    /// Something about it that could not be analysed.
    pub notes: Vec<String>,
    /// Constants it forms that may be addresses (literal-pool words, movw/movt pairs,
    /// pc-relative addresses, and those plus the constant offset of an access).
    pub consts: Vec<u32>,
}

/// A name discovery made up for a function nothing names: `fn_<address>` (certain) or
/// `sub_<address>` (a guess).
pub fn is_anonymous(name: &str) -> bool {
    ["fn_", "sub_"].iter().any(|p| {
        name.strip_prefix(p)
            .is_some_and(|h| h.len() == 8 && h.bytes().all(|c| c.is_ascii_hexdigit()))
    })
}

/// A function of the compiler's run-time library, which verification models by name.
pub fn is_helper_name(name: &str) -> bool {
    name.starts_with("__aeabi_")
        || name.starts_with("__gnu_thumb1_case_")
        || (name.starts_with("__") && name.ends_with("i3"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    /// Instructions reached from an entry point.
    Code,
    /// Literal pool or jump table read by reached code.
    Pool,
    /// The vector table.
    Vectors,
    /// Bytes whose address reached code loads.
    DataRef,
    /// Words that are all addresses inside the image or RAM.
    PointerTable,
    /// Fill between functions or sections.
    Padding,
    /// Printable text ending in NUL.
    String,
    /// Nothing is known.
    Unknown,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Code => "code",
            Kind::Pool => "literal-pool",
            Kind::Vectors => "vector-table",
            Kind::DataRef => "data-referenced",
            Kind::PointerTable => "pointer-table",
            Kind::Padding => "padding",
            Kind::String => "likely-string",
            Kind::Unknown => "unknown",
        }
    }
}

/// A classified address range.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Range {
    pub start: u32,
    pub end: u32,
    pub kind: Kind,
    /// True when the classification follows from reached code, false when it is a guess from
    /// the contents alone.
    pub certain: bool,
    pub evidence: String,
    /// Heuristic 0..1 "looks like Thumb code", for ranges no code was found in.
    pub score: Option<f32>,
}

/// Something wrong (or missing) in the symbol table that was given.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Finding {
    pub addr: u32,
    pub name: String,
    /// `missing`, `wrong-size`, `wrong-address`, `mid-instruction`, `data-covers-code`,
    /// `overlap`, `not-code`, `proof-fails`, `swapped`, `data-or-code` (bytes referenced as
    /// data that decode as code).
    pub kind: &'static str,
    pub text: String,
}

/// A discovered function identified as a source function.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Match {
    pub source: String,
    pub addr: u32,
    /// `proved`, `bounded` (no difference on the paths explored), `recognised` (a run-time
    /// helper identified by test vectors, not proved) or `given` (the name comes from the
    /// user's table and was not contradicted).
    pub how: &'static str,
    /// Other functions the proof succeeds for as well (identical code).
    pub also: Vec<u32>,
    pub detail: String,
}

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Discovery {
    pub roots: Vec<Root>,
    pub funcs: Vec<Func>,
    pub ranges: Vec<Range>,
    pub findings: Vec<Finding>,
    pub matches: Vec<Match>,
    /// Source functions with a body for which no code was found.
    pub not_found: Vec<String>,
    /// What the attempts to match each of them ended in (same order).
    pub not_found_why: Vec<String>,
    /// Functions of the image that no source function was matched to.
    pub binary_only: Vec<u32>,
    /// Address and number of entries of the vector table, if one was recognised.
    pub vectors: Option<(u32, usize)>,
    pub notes: Vec<String>,
    /// Objects located for the source (name, address): a guess confirmed by the proofs that use them.
    pub objects: Vec<(String, u32, u32)>,
    /// Symbols the source only declares (linker-script symbols) whose value was inferred:
    /// (name, address, from what).
    pub inferred: Vec<(String, u32, String)>,
}

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Options {
    /// Address of the vector table (default: the lowest address of the image).
    pub vectors: Option<u32>,
    /// Do not look for a vector table.
    pub no_vectors: bool,
    /// Sizes as the user's table states them, where the loader has since filled in missing
    /// ones: (name, address, size).
    pub given_sizes: Vec<(String, u32, u32)>,
}

/// Load an image for discovery: an ELF file as it is, anything else as flat memory in which
/// nothing is known to be code or data.  `symtabs` may be empty.
pub fn open(
    binary: &[u8],
    base: u32,
    extra: &[(Vec<u8>, u32)],
    symtabs: &[String],
    opts: &mut Options,
) -> Result<Image, String> {
    if inputs::sniff(binary) == inputs::Format::Elf {
        return inputs::load(binary, base, extra, symtabs, None);
    }
    let mut info = inputs::SymInfo::default();
    for t in symtabs {
        info.merge(inputs::parse_symbols(t)?);
    }
    opts.given_sizes = info
        .symbols
        .iter()
        .filter(|s| s.kind == SymKind::Func)
        .map(|s| (s.name.clone(), s.addr, s.size))
        .collect();
    let mut regions = inputs::regions_of(binary, base)?;
    for (bytes, addr) in extra {
        regions.extend(inputs::regions_of(bytes, *addr)?);
    }
    let mut img = inputs::build_image(regions, &info)?;
    inputs::attach_tags(&mut img, &info.tags)?;
    flatten(&mut img);
    Ok(img)
}

/// Merge the read-only pieces of a raw image back into whole regions that may all hold code.
fn flatten(img: &mut Image) {
    let mut out: Vec<Segment> = Vec::new();
    img.segments.sort_by_key(|s| (s.writable, s.addr));
    for s in std::mem::take(&mut img.segments) {
        match out.last_mut() {
            Some(p) if !p.writable && !s.writable && p.addr + p.data.len() as u32 == s.addr => {
                p.data.extend_from_slice(&s.data);
            }
            _ => out.push(Segment {
                exec: !s.writable,
                name: if s.writable { s.name.clone() } else { "raw".into() },
                ..s
            }),
        }
    }
    out.sort_by_key(|s| s.addr);
    img.segments = out;
    img.soft_bounds = true;
}

fn word(img: &Image, a: u32) -> Option<u32> {
    let b = img.read_const(a, 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Is `a` inside memory that may hold code?
fn in_code_space(img: &Image, a: u32) -> bool {
    img.segment_at(a).is_some_and(|s| s.exec && !s.writable)
}

fn is_ram(img: &Image, a: u32) -> bool {
    (0x1000_0000..0x4000_0000).contains(&a) || img.segment_at(a).is_some_and(|s| s.writable)
}

// ----- recursive descent ----------------------------------------------------------------

/// A switch helper of libgcc (`__gnu_thumb1_case_*`) or of ARM Compiler 5
/// (`__ARM_common_switch8`): the table follows the call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CaseHelper {
    size: u8,
    signed: bool,
    /// armcc's form: the byte after the call is the number of cases N, the N case entries and
    /// the default entry follow it, and entry `e` goes to the address of N plus `2 * e`.
    counted: bool,
}

/// What exploring one function from its entry finds.
#[derive(Clone, Debug, Default)]
struct Body {
    insns: BTreeMap<u32, u8>,
    /// Data in code: (address, length, what reads it).
    pools: Vec<(u32, u32, String)>,
    /// (site, target) of direct calls; of jumps that leave the function.
    calls: Vec<(u32, u32)>,
    tails: Vec<(u32, u32)>,
    /// Constant values that may be addresses: (value, address of the instruction that forms it).
    consts: Vec<(u32, u32)>,
    /// Some path returns (or leaves through a jump whose target is unknown).
    returns: bool,
    /// The first thing that is not valid code, if any.
    bad: Option<(u32, String)>,
    /// Computed jumps whose targets are not known.
    unresolved: Vec<u32>,
    notes: Vec<String>,
    /// Calls to switch helpers: the table that follows was decoded.
    indirect_calls: usize,
    pushes_lr: bool,
    /// Every instruction, and whether it is conditional (inside an IT block).
    ops: Vec<(u32, Op, bool)>,
    /// Control transfers inside the function: (instruction, next instruction).
    edges: Vec<(u32, u32)>,
    /// Jumps through a computed register that are not returns.
    computed: Vec<Computed>,
}

/// A jump through a register (`bx rX`, `mov pc, rX`, `add pc, rX`) that is not a return
/// through lr and that no table pattern explains.
#[derive(Clone, Debug)]
struct Computed {
    site: u32,
    rm: u8,
    /// `add pc, rX`: the target is this plus the register.
    base: Option<u32>,
    /// What the jump is taken for if its targets are not found: one with unknown targets
    /// (true), or a return (the register was just set, as by `pop {r3}; bx r3`).
    unknown: bool,
    state: Resolution,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Resolution {
    Pending,
    /// The targets, followed as code of the function.
    Followed(BTreeSet<u32>),
    /// Not resolved: taken as before (see [`Computed::unknown`]).
    GivenUp,
    /// Followed, but paths found since bring values that are not targets: a jump with
    /// unknown targets as well.
    Incomplete,
}

struct Scan<'a> {
    img: &'a Image,
    /// Function entries (even addresses) and why.
    entries: BTreeMap<u32, (String, bool)>,
    noreturn: BTreeSet<u32>,
    helpers: BTreeMap<u32, CaseHelper>,
    /// Extra block starts found by symbolic execution: (function entry, address).
    extra: BTreeSet<(u32, u32)>,
    /// Table bytes found by symbolic execution: function entry -> (address, length).
    extra_data: BTreeMap<u32, Vec<(u32, u32)>>,
}

fn written(op: &Op) -> u16 {
    let r = |x: u8| 1u16 << x;
    let base = |a: &Addr| match a {
        Addr::Base { rn, wback: true, .. } => r(*rn),
        _ => 0,
    };
    match op {
        Op::Dp { rd, .. } => rd.map_or(0, r),
        Op::ShiftReg { rd, .. }
        | Op::Movt { rd, .. }
        | Op::Adr { rd, .. }
        | Op::Mul { rd, .. }
        | Op::Mla { rd, .. }
        | Op::MulHalves { rd, .. }
        | Op::Mls { rd, .. }
        | Op::Div { rd, .. }
        | Op::Bfi { rd, .. }
        | Op::Bfc { rd, .. }
        | Op::Bfx { rd, .. }
        | Op::Extend { rd, .. }
        | Op::Clz { rd, .. }
        | Op::Rbit { rd, .. }
        | Op::Rev { rd, .. }
        | Op::Rev16 { rd, .. }
        | Op::Revsh { rd, .. }
        | Op::Extend16 { rd, .. }
        | Op::Pack { rd, .. }
        | Op::MulHigh { rd, .. }
        | Op::QAddSub { rd, .. }
        | Op::Parallel { rd, .. }
        | Op::ParallelSat { rd, .. }
        | Op::Sel { rd, .. }
        | Op::Sat { rd, .. } => r(*rd),
        Op::MulLong { rdlo, rdhi, .. } | Op::Umaal { rdlo, rdhi, .. } => r(*rdlo) | r(*rdhi),
        Op::Load { rt, addr, .. } => r(*rt) | base(addr),
        Op::LoadDual { rt, rt2, addr } => r(*rt) | r(*rt2) | base(addr),
        Op::LoadExcl { rt, .. } => r(*rt),
        Op::StoreExcl { rd, .. } => r(*rd),
        Op::LoadAcq { rt, .. } => r(*rt),
        Op::StoreRel { status: Some(rd), .. } => r(*rd),
        Op::Store { addr, .. } | Op::StoreDual { addr, .. } => base(addr),
        Op::LoadMulti { rn, regs, .. } => *regs | r(*rn),
        Op::StoreMulti { rn, .. } => r(*rn),
        Op::Bl { .. } | Op::Blx { .. } => 0x500f,
        Op::Unsupported(_) => 0xffff,
        Op::Vfp(v) => match v {
            VfpOp::FromS { rt, .. } | VfpOp::FromScalar { rt, .. } => r(*rt),
            VfpOp::FromS2 { rt, rt2, .. } | VfpOp::FromD { rt, rt2, .. } => r(*rt) | r(*rt2),
            VfpOp::Mrs { rt } if *rt != 15 => r(*rt),
            VfpOp::LoadMulti { rn, wback: true, .. } | VfpOp::StoreMulti { rn, wback: true, .. } => r(*rn),
            _ => 0,
        },
        _ => 0,
    }
}

/// ITSTATE after one instruction.
fn it_advance(it: u8) -> u8 {
    if it & 7 == 0 {
        0
    } else {
        (it & 0xe0) | ((it << 1) & 0x1f)
    }
}

impl<'a> Scan<'a> {
    fn new(img: &'a Image) -> Scan<'a> {
        Scan {
            img,
            entries: BTreeMap::new(),
            noreturn: BTreeSet::new(),
            helpers: BTreeMap::new(),
            extra: BTreeSet::new(),
            extra_data: BTreeMap::new(),
        }
    }

    /// The end of the address range a function entered at `entry` may extend over: the next
    /// entry, or the end of its segment.
    fn limit(&self, entry: u32) -> u32 {
        let seg_end = self
            .img
            .segment_at(entry)
            .map_or(entry, |s| s.addr + s.data.len() as u32);
        self.entries
            .range(entry + 1..)
            .next()
            .map_or(seg_end, |(a, _)| (*a).min(seg_end))
    }

    /// Follow control flow from `entry`.  `strict`: stop at the first thing a compiler would
    /// not emit (used to validate guesses).
    fn explore(&self, entry: u32, strict: bool) -> Body {
        let limit = self.limit(entry);
        let mut b = Body::default();
        let mut work: Vec<u32> = vec![entry];
        work.extend(self.extra.range((entry, 0)..=(entry, u32::MAX)).map(|x| x.1));
        if let Some(d) = self.extra_data.get(&entry) {
            for &(a, n) in d {
                b.pools
                    .push((a, n, "table read on a path found by symbolic execution".into()));
            }
        }
        // The body before following the targets of a computed jump, to go back to if they do
        // not hold up as code.
        let mut before: Option<(Body, usize)> = None;
        let mut rounds = 0;
        loop {
            self.blocks(&mut b, &mut work, entry, limit, strict);
            // Targets that ran into something that is not code: they were not targets.
            if let Some((old, i)) = before.take()
                && b.bad.is_some()
                && old.bad.is_none()
            {
                b = old;
                let c = &mut b.computed[i];
                if matches!(c.state, Resolution::Followed(_)) {
                    c.state = Resolution::Incomplete;
                    b.unresolved.push(c.site);
                    b.returns = true;
                } else {
                    c.state = Resolution::GivenUp;
                }
            }
            rounds += 1;
            if rounds > 16 || !self.follow_computed(&mut b, entry, limit, &mut before, &mut work) {
                break;
            }
        }
        for c in &mut b.computed {
            match &c.state {
                Resolution::Followed(_) if rounds <= 16 => {}
                Resolution::Incomplete => {}
                Resolution::Followed(_) => {
                    // Not checked against the code found last.
                    c.state = Resolution::Incomplete;
                    b.unresolved.push(c.site);
                    b.returns = true;
                }
                _ => {
                    c.state = Resolution::GivenUp;
                    if c.unknown {
                        b.unresolved.push(c.site);
                    }
                    b.returns = true;
                }
            }
        }
        b
    }

    /// Decode the blocks queued on `work`, and those they lead to, into `b`.
    fn blocks(&self, b: &mut Body, work: &mut Vec<u32>, entry: u32, limit: u32, strict: bool) {
        let img = self.img;
        let inside = |t: u32| t >= entry && t < limit;
        while let Some(start) = work.pop() {
            let mut pc = start;
            let mut it: u8 = 0;
            let mut regs: [Option<u32>; 16] = [None; 16];
            // The last few instructions of the block, for the patterns around computed jumps.
            let mut recent: Vec<(u32, Op)> = Vec::new();
            loop {
                if b.insns.contains_key(&pc) {
                    break;
                }
                if pc != entry && self.entries.contains_key(&pc) {
                    // Falls through into another function.
                    b.tails.push((pc, pc));
                    break;
                }
                if b.pools.iter().any(|p| pc >= p.0 && pc < p.0 + p.1) {
                    b.bad.get_or_insert((pc, "execution runs into a literal pool".into()));
                    break;
                }
                let bytes = img.read_const(pc, 4).or_else(|| img.read_const(pc, 2));
                let Some(insn) = bytes
                    .filter(|_| in_code_space(img, pc))
                    .and_then(|x| decode(x, pc, it & 0xf != 0))
                else {
                    b.bad.get_or_insert((pc, "execution leaves the image".into()));
                    break;
                };
                let Insn { len, op } = insn;
                let raw = bytes.unwrap();
                let hw1 = u16::from_le_bytes([raw[0], raw[1]]) as u32;
                let hw2 = if len == 4 {
                    u16::from_le_bytes([raw[2], raw[3]]) as u32
                } else {
                    0
                };
                if unpredictable(hw1, hw2, it) {
                    b.bad.get_or_insert((pc, "UNPREDICTABLE encoding".into()));
                    break;
                }
                if matches!(op, Op::Unsupported(_)) && strict {
                    b.bad.get_or_insert((pc, "not an instruction this tool knows".into()));
                    break;
                }
                // A range another instruction already covers from a different alignment?
                if len == 4 && b.insns.contains_key(&(pc + 2)) {
                    b.bad
                        .get_or_insert((pc, "overlaps an instruction decoded from another path".into()));
                    break;
                }
                b.insns.insert(pc, len);
                let cond = it & 0xf != 0;
                b.ops.push((pc, op, cond));
                let queued = work.len();
                let next = pc + len as u32;
                let val = |regs: &[Option<u32>; 16], r: u8| if r == 15 { Some(pc + 4) } else { regs[r as usize] };
                let mut set: Option<(u8, u32, bool)> = None; // (register, value, may be an address)
                let mut stop = false;
                match op {
                    Op::It { cond: c, mask } => {
                        it = ((c as u8) << 4) | (mask & 0xf);
                        recent.push((pc, op));
                        b.edges.push((pc, next));
                        pc = next;
                        continue;
                    }
                    Op::Dp {
                        op: DpOp::Mov,
                        rd: Some(15),
                        src: Operand::Reg { rm, .. },
                        ..
                    } => {
                        if rm == 14 {
                            b.returns = true;
                        } else if !self.absolute_table(b, pc, rm, &recent, &regs, entry, limit, work) {
                            b.computed.push(Computed {
                                site: pc,
                                rm,
                                base: None,
                                unknown: true,
                                state: Resolution::Pending,
                            });
                        }
                        stop = true;
                    }
                    Op::Dp {
                        op: DpOp::Add,
                        rd: Some(15),
                        src: Operand::Reg { rm, .. },
                        ..
                    } => {
                        // add pc, rX: an inline table of offsets follows (clang, ARMv6-M).
                        let size = recent
                            .iter()
                            .rev()
                            .take(4)
                            .find_map(|(_, o)| match o {
                                Op::Load { rt, size, signed, .. } if *rt == rm => Some((*size, *signed)),
                                _ => None,
                            })
                            .unwrap_or((1, false));
                        if size.0 > 2 || !self.offset_table(b, pc, next, pc + 4, size, None, entry, limit, work) {
                            b.computed.push(Computed {
                                site: pc,
                                rm,
                                base: Some(pc + 4),
                                unknown: true,
                                state: Resolution::Pending,
                            });
                        }
                        stop = true;
                    }
                    Op::Dp {
                        op: dp,
                        rd: Some(d),
                        rn,
                        src,
                        ..
                    } if d != 15 => {
                        let s = match src {
                            Operand::Imm { value, .. } => Some(value),
                            Operand::Reg {
                                rm,
                                shift: Shift::Lsl,
                                amount,
                            } => val(&regs, rm).map(|v| v << amount),
                            Operand::Reg {
                                rm,
                                shift: Shift::Lsr,
                                amount,
                            } if amount > 0 && amount < 32 => val(&regs, rm).map(|v| v >> amount),
                            _ => None,
                        };
                        let pcrel = matches!(src, Operand::Reg { rm: 15, .. }) || rn == Some(15);
                        let v = match (dp, rn, s) {
                            (DpOp::Mov, _, Some(s)) => Some(s),
                            (DpOp::Add, Some(n), Some(s)) => val(&regs, n).map(|x| x.wrapping_add(s)),
                            (DpOp::Sub, Some(n), Some(s)) => val(&regs, n).map(|x| x.wrapping_sub(s)),
                            (DpOp::Orr, Some(n), Some(s)) => val(&regs, n).map(|x| x | s),
                            _ => None,
                        };
                        if let Some(v) = v {
                            set = Some((d, v, pcrel));
                        }
                    }
                    Op::Movt { rd, imm } => {
                        if let Some(lo) = regs[rd as usize] {
                            set = Some((rd, (lo & 0xffff) | ((imm as u32) << 16), true));
                        }
                    }
                    Op::Adr { rd, target } => set = Some((rd, target, true)),
                    Op::Load { rt, size, addr, .. } | Op::Store { rt, size, addr } => {
                        let is_load = matches!(op, Op::Load { .. });
                        let at = match addr {
                            Addr::Lit(a) => Some((a, true)),
                            Addr::Base {
                                rn,
                                offset: Offset::Imm(o),
                                index: true,
                                ..
                            } => val(&regs, rn).map(|x| (x.wrapping_add(o as u32), false)),
                            _ => None,
                        };
                        if let Some((a, lit)) = at {
                            if lit && is_load {
                                if !in_code_space(img, a) || img.read_const(a, size as u32).is_none() {
                                    b.bad.get_or_insert((pc, "literal load from outside the image".into()));
                                    break;
                                }
                                b.pools.push((a, size as u32, format!("literal loaded at {pc:#x}")));
                            } else {
                                b.consts.push((a, pc));
                            }
                            if is_load
                                && size == 4
                                && rt != 15
                                && let Some(w) = word(img, a)
                            {
                                set = Some((rt, w, true));
                            }
                        }
                        if is_load && rt == 15 {
                            // ldr pc, ...: a return (pop), or a jump through a table.
                            let pop = matches!(addr, Addr::Base { rn: 13, .. });
                            // `adr rn, table; ldr pc, [rn, rm, lsl #2]`: a jump through a
                            // table of addresses.
                            let table = match addr {
                                Addr::Base {
                                    rn,
                                    offset: Offset::Reg { .. },
                                    ..
                                } if rn != 13 && rn != 15 => regs[rn as usize],
                                _ => None,
                            };
                            let resolved = table.is_some_and(|t| self.table_at(b, pc, t, entry, limit, work));
                            if !pop && !resolved {
                                b.unresolved.push(pc);
                            }
                            b.returns = true;
                            stop = true;
                        }
                    }
                    Op::LoadDual { addr: Addr::Lit(a), .. } => {
                        b.pools.push((a, 8, format!("literal loaded at {pc:#x}")))
                    }
                    Op::Vfp(VfpOp::Ldr { vd, addr: Addr::Lit(a) }) => {
                        let size = if vd.is_double() { 8 } else { 4 };
                        if !in_code_space(img, a) || img.read_const(a, size).is_none() {
                            b.bad.get_or_insert((pc, "literal load from outside the image".into()));
                            break;
                        }
                        b.pools.push((a, size, format!("literal loaded at {pc:#x}")))
                    }
                    Op::LoadMulti { rn, regs: mask, .. } if mask & 0x8000 != 0 => {
                        if rn != 13 {
                            b.unresolved.push(pc);
                        }
                        b.returns = true;
                        stop = true;
                    }
                    Op::StoreMulti { rn: 13, regs: mask, .. } if mask & 0x4000 != 0 => b.pushes_lr = true,
                    Op::B { cond: c, target } => {
                        let always = matches!(c, crate::thumb::decode::Cond::Al) && !cond;
                        if !in_code_space(img, target) {
                            b.bad
                                .get_or_insert((pc, format!("branch to {target:#x}, outside the image")));
                            break;
                        }
                        // The next function can be reached only by a forward tail
                        // call. Look for a pop of lr immediately followed by an
                        // unconditional branch to a fresh push of lr.
                        let tail = always
                            && target > pc
                            && matches!(
                                recent.last(),
                                Some((_, Op::LoadMulti { rn: 13, regs, wback: true, before: false }))
                                    if regs & 0x4000 != 0
                            )
                            && img
                                .read_const(target, 4)
                                .and_then(|raw| decode(raw, target, false))
                                .is_some_and(|i| {
                                    matches!(
                                        i.op,
                                        Op::StoreMulti { rn: 13, regs, wback: true, before: true }
                                            if regs & 0x4000 != 0
                                    )
                                });
                        if inside(target) && !tail && !(target != entry && self.entries.contains_key(&target)) {
                            work.push(target);
                        } else {
                            b.tails.push((pc, target));
                        }
                        stop = always;
                    }
                    Op::Cbz { target, .. } => {
                        if inside(target) {
                            work.push(target);
                        } else {
                            b.bad
                                .get_or_insert((pc, format!("cbz to {target:#x}, outside the function")));
                            break;
                        }
                    }
                    Op::Bl { target } => {
                        if !in_code_space(img, target) {
                            if strict {
                                b.bad
                                    .get_or_insert((pc, format!("call to {target:#x}, outside the image")));
                                break;
                            }
                            b.notes
                                .push(format!("call at {pc:#x} to {target:#x}, outside the image"));
                        } else {
                            b.calls.push((pc, target));
                            if let Some(h) = self.helpers.get(&target) {
                                let base = next;
                                let resolved = if h.counted {
                                    self.counted_table(b, pc, base, entry, limit, work)
                                } else {
                                    self.offset_table(b, pc, base, base, (h.size, h.signed), None, entry, limit, work)
                                };
                                if !resolved {
                                    b.unresolved.push(pc);
                                }
                                stop = true;
                            } else if self.noreturn.contains(&target) && !cond {
                                stop = true;
                            }
                        }
                    }
                    Op::Bx { rm } => {
                        // (Leaving through another register after the frame is gone is a tail
                        // call through a pointer, not a jump inside the function.)
                        let frame_gone = recent.iter().rev().take(3).any(|(_, o)| match o {
                            Op::LoadMulti { rn: 13, regs: mask, .. } => mask & 0x4000 != 0,
                            _ => false,
                        });
                        if frame_gone {
                            b.indirect_calls += 1;
                            b.returns = true;
                        } else if rm == 14 {
                            b.returns = true;
                        } else {
                            // A jump through a register this block did not just set has an
                            // unknown target; one it did is taken for a return (`pop {r3};
                            // bx r3`) unless its values are found below.
                            let just_set = recent.iter().rev().take(3).any(|(_, o)| written(o) & (1 << rm) != 0);
                            b.computed.push(Computed {
                                site: pc,
                                rm,
                                base: None,
                                unknown: !just_set,
                                state: Resolution::Pending,
                            });
                        }
                        stop = true;
                    }
                    Op::Blx { .. } => b.indirect_calls += 1,
                    Op::TableBranch { rn, rm, half } => {
                        let bound = recent.iter().rev().take(6).find_map(|(_, o)| match o {
                            Op::Dp {
                                op: DpOp::Sub,
                                rd: None,
                                rn: Some(r),
                                src: Operand::Imm { value, .. },
                                ..
                            } if *r == rm => Some(*value as usize + 1),
                            _ => None,
                        });
                        let size = (if half { 2 } else { 1 }, false);
                        if rn != 15 || !self.offset_table(b, pc, next, next, size, bound, entry, limit, work) {
                            b.unresolved.push(pc);
                            b.returns = true;
                        }
                        stop = true;
                    }
                    Op::Udf | Op::Bkpt(_) => stop = true,
                    _ => {}
                }
                for &t in &work[queued..] {
                    b.edges.push((pc, t));
                }
                let w = written(&op);
                for (r, slot) in regs.iter_mut().enumerate() {
                    if w & (1 << r) != 0 {
                        *slot = None;
                    }
                }
                if let Some((r, v, addr)) = set
                    && !cond
                {
                    regs[r as usize] = Some(v);
                    if addr {
                        b.consts.push((v, pc));
                    }
                }
                recent.push((pc, op));
                if recent.len() > 8 {
                    recent.remove(0);
                }
                it = it_advance(it);
                if stop && !cond {
                    break;
                }
                if next >= limit && !self.entries.contains_key(&next) {
                    if in_code_space(img, next) {
                        b.tails.push((pc, next));
                    } else {
                        b.bad
                            .get_or_insert((pc, "execution runs off the end of the image".into()));
                    }
                    break;
                }
                b.edges.push((pc, next));
                pc = next;
            }
        }
    }

    /// The next computed jump of `b` whose targets can be found: queue them on `work` (and
    /// keep the body as it is in `before`, to go back to if they do not hold up as code).
    /// False when there is none.
    ///
    /// The targets are the values of the register at the jump (see [`values`]), taken only
    /// when they cannot be anything else than places inside this function: at least two of
    /// them (a single one is as much a tail call through a constant pointer), formed from
    /// the pc (an address in the code, not a constant loaded from memory, which a pointer to
    /// another function would be), each a Thumb address for `bx`, inside the range the
    /// function may extend over, not the entry of another function, and not inside an
    /// instruction or a pool already found.  A jump with any target outside, or into another
    /// function, stays what it was (a tail call or a return through a register, or a jump
    /// with unknown targets).  A jump followed before is checked again with the code found
    /// since: values that paths through it add are followed as well, and if they are not
    /// acceptable, the jump has targets that are unknown.
    fn follow_computed(
        &self,
        b: &mut Body,
        entry: u32,
        limit: u32,
        before: &mut Option<(Body, usize)>,
        work: &mut Vec<u32>,
    ) -> bool {
        let open = |c: &Computed| matches!(c.state, Resolution::Pending | Resolution::Followed(_));
        if !b.computed.iter().any(open) {
            return false;
        }
        // Without an instruction that reads the pc no value is an address in the code: `bx`
        // and `mov pc` need not be analysed (the common case of a pointer loaded from memory).
        let reads_pc = b.ops.iter().any(|(_, op, _)| match op {
            Op::Adr { .. } => true,
            Op::Dp { rn, src, .. } => rn == &Some(15) || matches!(src, Operand::Reg { rm: 15, .. }),
            _ => false,
        });
        if !reads_pc && b.computed.iter().all(|c| c.base.is_none()) {
            for c in &mut b.computed {
                if c.state == Resolution::Pending {
                    c.state = Resolution::GivenUp;
                }
            }
            return false;
        }
        let mut roots = vec![entry];
        roots.extend(self.extra.range((entry, 0)..=(entry, u32::MAX)).map(|x| x.1));
        let ops: BTreeMap<u32, (Op, bool)> = b.ops.iter().map(|(a, op, c)| (*a, (*op, *c))).collect();
        let Some(state) = values::values(&ops, &b.edges, &roots, written) else {
            for c in &mut b.computed {
                match c.state {
                    Resolution::Pending => c.state = Resolution::GivenUp,
                    Resolution::Followed(_) => {
                        c.state = Resolution::Incomplete;
                        b.unresolved.push(c.site);
                        b.returns = true;
                    }
                    _ => {}
                }
            }
            return false;
        };
        for i in 0..b.computed.len() {
            let c = &b.computed[i];
            if !open(c) {
                continue;
            }
            let targets = state.get(&c.site).and_then(|regs| match &regs[c.rm as usize] {
                values::Vals::Set(vals, pc) if vals.len() >= 2 && (*pc || c.base.is_some()) => {
                    let thumb = c.base.is_none() && matches!(ops.get(&c.site), Some((Op::Bx { .. }, _)));
                    let mut ts = BTreeSet::new();
                    for &v in vals {
                        if thumb && v & 1 == 0 {
                            return None;
                        }
                        let t = c.base.map_or(v, |base| base.wrapping_add(v)) & !1;
                        let inside_insn = b.insns.range(..t).next_back().is_some_and(|(a, n)| a + *n as u32 > t);
                        let in_pool = b.pools.iter().any(|p| t >= p.0 && t < p.0 + p.1);
                        if t < entry
                            || t >= limit
                            || (t != entry && self.entries.contains_key(&t))
                            || !in_code_space(self.img, t)
                            || inside_insn
                            || in_pool
                        {
                            return None;
                        }
                        ts.insert(t);
                    }
                    Some(ts)
                }
                _ => None,
            });
            let site = c.site;
            match (&c.state, targets) {
                (Resolution::Pending, None) => b.computed[i].state = Resolution::GivenUp,
                (Resolution::Followed(old), Some(ts)) if ts.is_subset(old) => {}
                (Resolution::Followed(_), None) => {
                    // A path found since brings values that are not targets.
                    b.computed[i].state = Resolution::Incomplete;
                    b.unresolved.push(site);
                    b.returns = true;
                }
                (_, Some(ts)) => {
                    *before = Some((b.clone(), i));
                    for &t in &ts {
                        b.edges.push((site, t));
                        if !b.insns.contains_key(&t) {
                            work.push(t);
                        }
                    }
                    b.computed[i].state = Resolution::Followed(ts);
                    return true;
                }
                (Resolution::GivenUp | Resolution::Incomplete, _) => {}
            }
        }
        false
    }

    /// An inline table of scaled offsets at `table`: entry `e` jumps to `base + 2 * e`.
    #[allow(clippy::too_many_arguments)]
    fn offset_table(
        &self,
        b: &mut Body,
        site: u32,
        table: u32,
        base: u32,
        (size, signed): (u8, bool),
        bound: Option<usize>,
        entry: u32,
        limit: u32,
        work: &mut Vec<u32>,
    ) -> bool {
        let size = size as u32;
        let mut targets = Vec::new();
        let mut min_target = limit;
        let mut i = 0u32;
        loop {
            let at = table + i * size;
            if at + size > min_target || bound.is_some_and(|n| i as usize >= n) || i >= 1024 {
                break;
            }
            let Some(raw) = self.img.read_const(at, size) else {
                break;
            };
            let mut e = if size == 1 {
                raw[0] as i64
            } else {
                u16::from_le_bytes([raw[0], raw[1]]) as i64
            };
            if signed {
                e = if size == 1 {
                    e as u8 as i8 as i64
                } else {
                    e as u16 as i16 as i64
                };
            }
            let t = base as i64 + 2 * e;
            if t < entry as i64 || t >= limit as i64 || (signed && t < table as i64 && t >= site as i64) {
                break;
            }
            let t = t as u32;
            if t >= table && t < at + size {
                break; // points into the table itself: padding after the last entry
            }
            if t > table {
                min_target = min_target.min(t);
            }
            targets.push(t);
            i += 1;
        }
        if targets.is_empty() {
            return false;
        }
        let len = (i * size).next_multiple_of(2);
        b.pools
            .push((table, len, format!("jump table of the computed jump at {site:#x}")));
        work.extend(targets);
        true
    }

    /// armcc's inline switch table at `t` (see `CaseHelper::counted`): the count, then that
    /// many case entries and the default entry, each going to `t + 2 * entry`.
    fn counted_table(&self, b: &mut Body, site: u32, t: u32, entry: u32, limit: u32, work: &mut Vec<u32>) -> bool {
        let Some(&[n]) = self.img.read_const(t, 1) else {
            return false;
        };
        let entries = n as usize + 1;
        let mut tb = Body::default();
        let mut targets = Vec::new();
        // (offset_table stops early at an entry that is not a target: all must be.)
        if !self.offset_table(
            &mut tb,
            site,
            t + 1,
            t,
            (1, false),
            Some(entries),
            entry,
            limit,
            &mut targets,
        ) || targets.len() != entries
        {
            return false;
        }
        b.pools.push((
            t,
            (1 + entries as u32).next_multiple_of(2),
            format!("jump table of the computed jump at {site:#x}"),
        ));
        work.extend(targets);
        true
    }

    /// `mov pc, rX` after `ldr rX, [table, index]`: a table of absolute addresses.
    #[allow(clippy::too_many_arguments)]
    fn absolute_table(
        &self,
        b: &mut Body,
        site: u32,
        rm: u8,
        recent: &[(u32, Op)],
        regs: &[Option<u32>; 16],
        entry: u32,
        limit: u32,
        work: &mut Vec<u32>,
    ) -> bool {
        let table = recent.iter().rev().take(4).find_map(|(_, o)| match o {
            Op::Load {
                rt,
                size: 4,
                addr:
                    Addr::Base {
                        rn,
                        offset: Offset::Reg { rm: idx, .. },
                        ..
                    },
                ..
            } if *rt == rm => regs[*rn as usize].or(regs[*idx as usize]),
            _ => None,
        });
        let Some(table) = table else { return false };
        self.table_at(b, site, table, entry, limit, work)
    }

    /// The targets of a computed jump through the table of code addresses at `table`.
    fn table_at(&self, b: &mut Body, site: u32, table: u32, entry: u32, limit: u32, work: &mut Vec<u32>) -> bool {
        let mut n = 0u32;
        let mut targets = Vec::new();
        while n < 1024 {
            let Some(w) = word(self.img, table + 4 * n) else { break };
            let t = w & !1;
            if w & 1 == 0 || t < entry || t >= limit {
                break;
            }
            if table >= entry
                && table < limit
                && table + 4 * n >= targets.iter().copied().filter(|x| *x > table).min().unwrap_or(limit)
            {
                break;
            }
            targets.push(t);
            n += 1;
        }
        if targets.is_empty() {
            return false;
        }
        b.pools.push((
            table,
            4 * n,
            format!("table of addresses of the computed jump at {site:#x}"),
        ));
        work.extend(targets);
        true
    }

    /// Is the function at `entry` ARM Compiler 5's `__ARM_common_switch8`, by what it does:
    /// it copies LR, reads a byte indexed by r3 (the entry of the case) and leaves by a jump
    /// through a register other than LR, calling nothing.  (A guess about the layout of the
    /// table, which only discovery uses: verification executes the helper's code.)
    fn armcc_switch(&self, entry: u32) -> Option<CaseHelper> {
        let mut pc = entry;
        let (mut from_lr, mut indexed) = (false, false);
        for _ in 0..16 {
            let insn = decode(self.img.read_const(pc, 2)?, pc, false)?;
            match insn.op {
                Op::Dp {
                    op: DpOp::Mov,
                    src: Operand::Reg { rm: 14, .. },
                    ..
                } => from_lr = true,
                Op::Load {
                    size: 1,
                    signed: false,
                    addr:
                        Addr::Base {
                            offset: Offset::Reg { rm: 3, .. },
                            ..
                        },
                    ..
                } => indexed = true,
                Op::Bx { rm } => {
                    return (from_lr && indexed && rm != 14).then_some(CaseHelper {
                        size: 1,
                        signed: false,
                        counted: true,
                    });
                }
                Op::Bl { .. } | Op::Blx { .. } | Op::Unsupported(_) => return None,
                Op::B { target, .. } if target <= pc => return None,
                _ => {}
            }
            pc += insn.len as u32;
        }
        None
    }

    /// Is the function at `entry` one of libgcc's switch helpers?
    fn case_helper(&self, entry: u32) -> Option<CaseHelper> {
        let mut pc = entry;
        let (mut from_lr, mut to_lr, mut load) = (false, false, None);
        for _ in 0..12 {
            let insn = decode(self.img.read_const(pc, 2)?, pc, false)?;
            match insn.op {
                Op::Dp {
                    op: DpOp::Mov,
                    rd: Some(1),
                    src: Operand::Reg { rm: 14, .. },
                    ..
                } => from_lr = true,
                Op::Dp {
                    op: DpOp::Add,
                    rd: Some(14),
                    src: Operand::Reg { rm: 1, .. },
                    ..
                } => to_lr = true,
                Op::Load {
                    rt: 1,
                    size,
                    signed,
                    addr:
                        Addr::Base {
                            rn: 1,
                            offset: Offset::Reg { rm: 0, .. },
                            ..
                        },
                } if size <= 2 => {
                    load = Some(CaseHelper {
                        size,
                        signed,
                        counted: false,
                    })
                }
                Op::Bx { rm: 14 } => return if from_lr && to_lr { load } else { None },
                Op::Bl { .. } | Op::B { .. } | Op::Blx { .. } | Op::Unsupported(_) => return None,
                _ => {}
            }
            pc += insn.len as u32;
        }
        None
    }

    /// Does `t` (not a known function) hold up as the start of one: well-formed code that
    /// returns, or ends in a jump to a known function, and calls nothing unknown?
    fn plausible(&mut self, t: u32, known: &BTreeSet<u32>) -> bool {
        if t & 1 != 0 || !in_code_space(self.img, t) {
            return false;
        }
        let had = self.entries.contains_key(&t);
        if !had {
            self.entries.insert(t, (String::new(), false));
        }
        let b = self.explore(t, true);
        if !had {
            self.entries.remove(&t);
        }
        b.bad.is_none()
            && b.unresolved.is_empty()
            && !b.insns.is_empty()
            && (b.returns || !b.tails.is_empty())
            && b.calls.iter().all(|(_, x)| known.contains(x))
            // (Library routines jump into the middle of one another.)
            && b.tails.iter().all(|(_, x)| known.range(..=*x).next_back().is_some_and(|k| x - k < 0x400))
    }

    fn add_entry(&mut self, addr: u32, why: String, certain: bool) -> bool {
        let addr = addr & !1;
        if !in_code_space(self.img, addr) {
            return false;
        }
        match self.entries.get_mut(&addr) {
            Some(e) => {
                if certain && !e.1 {
                    *e = (why, true);
                }
                false
            }
            None => {
                self.entries.insert(addr, (why, certain));
                true
            }
        }
    }

    /// Explore every entry until no new entry, switch helper or non-returning function appears.
    fn fixpoint(&mut self) -> BTreeMap<u32, Body> {
        let mut bodies: BTreeMap<u32, Body> = BTreeMap::new();
        for _round in 0..64 {
            let mut changed = false;
            bodies.clear();
            let entries: Vec<u32> = self.entries.keys().copied().collect();
            for &e in &entries {
                if !self.helpers.contains_key(&e)
                    && let Some(h) = self.case_helper(e).or_else(|| self.armcc_switch(e))
                {
                    self.helpers.insert(e, h);
                    changed = true;
                }
            }
            for &e in &entries {
                let certain = self.entries[&e].1;
                let body = self.explore(e, !certain);
                for &(site, t) in body.calls.iter().chain(&body.tails) {
                    if t != e {
                        let how = if body.calls.contains(&(site, t)) {
                            "called"
                        } else {
                            "jumped to"
                        };
                        changed |= self.add_entry(t, format!("{how} from {site:#x}"), certain);
                    }
                }
                bodies.insert(e, body);
            }
            // Functions that cannot return: no path reaches a return, and every way out is a
            // call or jump to a function that does not return either.
            let mut noreturn: BTreeSet<u32> = bodies
                .iter()
                .filter(|(_, b)| !b.returns && b.bad.is_none() && b.unresolved.is_empty())
                .map(|(e, _)| *e)
                .collect();
            loop {
                let drop: Vec<u32> = noreturn
                    .iter()
                    .copied()
                    .filter(|e| bodies[e].tails.iter().any(|(_, t)| !noreturn.contains(t)))
                    .collect();
                if drop.is_empty() {
                    break;
                }
                for e in drop {
                    noreturn.remove(&e);
                }
            }
            if !noreturn.is_subset(&self.noreturn) {
                self.noreturn.extend(noreturn);
                changed = true;
            }
            if !changed {
                break;
            }
        }
        bodies
    }
}

// ----- the vector table -----------------------------------------------------------------

/// A Cortex-M vector table at `at`: the number of entries, if the first two words are
/// plausible (an initial stack pointer in RAM, a reset handler inside the image).
fn vector_table(img: &Image, at: u32) -> Option<usize> {
    let sp = word(img, at)?;
    let reset = word(img, at + 4)?;
    let handler = |w: u32| w & 1 == 1 && in_code_space(img, w & !1);
    let sp_ok = sp.is_multiple_of(4) && sp != 0 && (is_ram(img, sp) || is_ram(img, sp.wrapping_sub(4)));
    if !sp_ok || !handler(reset) {
        return None;
    }
    let mut lowest = reset & !1;
    let mut n = 2usize;
    while n < 16 + 480 {
        let a = at + 4 * n as u32;
        if a >= lowest && lowest > at {
            break; // the table cannot run into the code of its own handlers
        }
        let Some(w) = word(img, a) else { break };
        if handler(w) {
            lowest = lowest.min(w & !1);
        } else if w != 0 && w != 0xffff_ffff {
            // Reserved entries are 0 (some tools write a checksum into one of them).
            if !(n < 16 && !in_code_space(img, w)) {
                break;
            }
        }
        n += 1;
    }
    // Trailing reserved words are not evidence of anything.
    while n > 2 && !word(img, at + 4 * (n as u32 - 1)).is_some_and(handler) {
        n -= 1;
    }
    Some(n)
}

// ----- classification of what the descent did not reach -----------------------------------

/// How much a byte range looks like Thumb code (0..1), and why.
///
/// Thumb is a dense encoding: most random halfwords decode as some instruction, so validity
/// alone says little.  The score rests on structure instead: the share of the range covered
/// by sequences that run from a plausible start to a return without anything a compiler would
/// not emit, with branches that stay in the range, plus calls that hit known functions.
pub fn code_score(img: &Image, start: u32, end: u32, known: &BTreeSet<u32>) -> (f32, String) {
    let len = end.saturating_sub(start);
    if len < 2 {
        return (0.0, "too short".into());
    }
    let mut scan = Scan::new(img);
    for &k in known {
        scan.entries.insert(k, (String::new(), true));
    }
    let mut clean = 0u32;
    let mut funcs = 0usize;
    let mut calls_known = 0usize;
    let mut returns = 0usize;
    let mut pc = start.next_multiple_of(2);
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    while pc + 2 <= end {
        if seen.contains(&pc) {
            pc += 2;
            continue;
        }
        scan.entries.insert(pc, (String::new(), false));
        let b = scan.explore(pc, true);
        scan.entries.remove(&pc);
        let within = b.insns.iter().all(|(a, n)| *a >= start && a + *n as u32 <= end);
        let ok = b.bad.is_none()
            && within
            && b.returns
            && b.unresolved.is_empty()
            && b.insns.len() >= 2
            && b.tails
                .iter()
                .all(|(_, t)| known.contains(t) || (*t >= start && *t < end))
            && b.pools.iter().all(|p| p.0 >= start && p.0 + p.1 <= end)
            && b.calls
                .iter()
                .all(|(_, t)| known.contains(t) || (*t >= start && *t < end) || scan.plausible(*t, known));
        if ok {
            funcs += 1;
            returns += 1;
            calls_known += b.calls.iter().filter(|(_, t)| known.contains(t)).count();
            for (a, n) in &b.insns {
                for x in *a..*a + *n as u32 {
                    if seen.insert(x) {
                        clean += 1;
                    }
                }
            }
            for p in &b.pools {
                for x in p.0..p.0 + p.1 {
                    if seen.insert(x) {
                        clean += 1;
                    }
                }
            }
            pc = b
                .insns
                .keys()
                .next_back()
                .map_or(pc + 2, |a| a + b.insns[a] as u32)
                .max(pc + 2);
        } else {
            pc += 2;
        }
    }
    let frac = clean as f32 / len as f32;
    // Diversity: fill patterns and tables repeat one halfword; code does not.
    let mut distinct: BTreeSet<u16> = BTreeSet::new();
    let mut total = 0usize;
    let mut a = start.next_multiple_of(2);
    while a + 2 <= end {
        if let Some(x) = img.read_const(a, 2) {
            distinct.insert(u16::from_le_bytes([x[0], x[1]]));
            total += 1;
        }
        a += 2;
    }
    let diversity = if total == 0 {
        0.0
    } else {
        (distinct.len() as f32 / total as f32).min(1.0)
    };
    let mut score =
        0.7 * frac + 0.15 * (returns.min(1) as f32) * frac.min(1.0) + 0.15 * (calls_known.min(2) as f32 / 2.0);
    if diversity < 0.25 {
        score *= diversity / 0.25;
    }
    let why = format!(
        "{:.0}% of the bytes form {funcs} well-formed sequence(s) ending in a return, {calls_known} call(s) to known functions",
        100.0 * frac
    );
    (score.clamp(0.0, 1.0), why)
}

fn printable(b: u8) -> bool {
    (0x20..0x7f).contains(&b) || matches!(b, b'\n' | b'\r' | b'\t')
}

/// Printable strings, each ending in NUL, possibly padded with NULs?
fn looks_like_strings(d: &[u8]) -> bool {
    if d.len() < 4 || *d.last().unwrap() != 0 {
        return false;
    }
    let mut run = 0usize;
    let mut longest = 0usize;
    for &b in d {
        if b == 0 {
            run = 0;
        } else if printable(b) {
            run += 1;
            longest = longest.max(run);
        } else {
            return false;
        }
    }
    longest >= 3
}

// ----- the driver -----------------------------------------------------------------------

/// What discovery works out about an image, before any source is consulted.
#[non_exhaustive]
pub struct Analysis {
    pub discovery: Discovery,
    /// The image with the recovered symbol table (see [`rebuild`]).
    pub image: Image,
}

/// Run discovery on `img` (as loaded by [`open`]); the symbols of `img` are the table given by
/// the user, possibly empty.
pub fn discover(img: &Image, opts: &Options) -> Analysis {
    let mut d = Discovery::default();
    let mut scan = Scan::new(img);

    // 1. Certain entry points.
    if !opts.no_vectors {
        let at = opts
            .vectors
            .or_else(|| img.segments.iter().filter(|s| !s.writable).map(|s| s.addr).min());
        match at.and_then(|at| Some((at, vector_table(img, at)?))) {
            Some((at, n)) => {
                d.vectors = Some((at, n));
                for i in 1..n as u32 {
                    let w = word(img, at + 4 * i).unwrap_or(0);
                    if w & 1 == 1 && in_code_space(img, w & !1) {
                        let why = if i == 1 {
                            "reset vector".to_string()
                        } else {
                            format!("vector {i} of the vector table at {at:#x}")
                        };
                        d.roots.push(Root {
                            addr: w & !1,
                            why: why.clone(),
                            certain: true,
                        });
                        scan.add_entry(w & !1, why, true);
                    }
                }
            }
            None => d.notes.push(match at {
                Some(at) => format!(
                    "no Cortex-M vector table at {at:#x} (the first word is not a stack pointer in RAM, or the second not a code address): give its address with --vectors, or entry points with --symbols"
                ),
                None => "the image has no read-only memory".into(),
            }),
        }
    }
    // Pass 1: what the hardware-defined entries reach, without trusting any symbol.
    let reached_first: BTreeMap<u32, u8> = {
        let bodies = scan.fixpoint();
        bodies
            .values()
            .flat_map(|b| b.insns.iter().map(|(a, n)| (*a, *n)))
            .collect()
    };
    let first_entries: BTreeSet<u32> = scan.entries.keys().copied().collect();

    // 2. Symbols given by the user: audited against pass 1, then used as entry points.
    let given: Vec<&Symbol> = img.symbols.iter().filter(|s| s.kind == SymKind::Func).collect();
    let mut renamed: HashMap<u32, (String, Provenance)> = HashMap::new();
    // Of several names for one address the one to go by: a sized symbol before a bare label,
    // an ordinary name before an assembler-local one.
    let mut given: Vec<&Symbol> = given;
    let stated = |s: &Symbol| {
        opts.given_sizes
            .iter()
            .find(|g| g.0 == s.name && g.1 == s.addr)
            .map_or(s.size, |g| g.2)
    };
    given.sort_by_key(|s| (s.addr, s.name.starts_with('.'), stated(s) == 0, s.name.clone()));
    for s in &given {
        if !in_code_space(img, s.addr) {
            continue;
        }
        if first_entries.contains(&s.addr) {
            renamed.entry(s.addr).or_insert((s.name.clone(), Provenance::Given));
            continue;
        }
        // Inside code that is already known: on an instruction boundary?
        let near = first_entries
            .iter()
            .copied()
            .filter(|e| e.abs_diff(s.addr) <= 8 && !given.iter().any(|g| g.addr == *e))
            .min_by_key(|e| e.abs_diff(s.addr));
        let inside_known = reached_first
            .range(s.addr.saturating_sub(3)..=s.addr)
            .any(|(a, n)| s.addr < a + *n as u32);
        if inside_known {
            let boundary = reached_first.contains_key(&s.addr);
            if let Some(e) = near {
                d.findings.push(Finding {
                    addr: s.addr,
                    name: s.name.clone(),
                    kind: "wrong-address",
                    text: format!(
                        "symbol {} is given at {:#x}, {} the function that is called at {e:#x}: corrected to {e:#x}",
                        s.name,
                        s.addr,
                        if boundary {
                            "inside"
                        } else {
                            "in the middle of an instruction of"
                        }
                    ),
                });
                renamed.insert(e, (s.name.clone(), Provenance::Corrected));
                continue;
            }
            if !boundary {
                d.findings.push(Finding {
                    addr: s.addr,
                    name: s.name.clone(),
                    kind: "mid-instruction",
                    text: format!(
                        "symbol {} is given at {:#x}, which is not an instruction boundary of the code around it: ignored",
                        s.name, s.addr
                    ),
                });
                continue;
            }
        }
        d.roots.push(Root {
            addr: s.addr,
            why: format!("symbol {} given by the user", s.name),
            certain: true,
        });
        scan.add_entry(s.addr, format!("symbol {} given by the user", s.name), true);
        renamed.entry(s.addr).or_insert((s.name.clone(), Provenance::Given));
    }
    let mut bodies = scan.fixpoint();

    // 3. Addresses taken: odd words in the literal pools of reached code, and odd words in
    // pointer tables this code refers to, that hold up as function entries.
    // (A table that a function with an unresolved computed jump refers to is in all
    // likelihood its jump table: step 4 resolves the jump first, then this step runs again.)
    for _outer in 0..4 {
        for _ in 0..16 {
            let mut cands: Vec<(u32, String)> = Vec::new();
            // Words of data that hold an address inside the image: certainly not code.
            let mut pointers: BTreeSet<u32> = BTreeSet::new();
            let text_at = |v: u32| {
                img.read_const(v, 6).is_some_and(|x| {
                    x[..4].iter().all(|c| printable(*c)) && x[4..].iter().all(|c| *c == 0 || printable(*c))
                })
            };
            for (e, b) in &bodies {
                if !scan.entries[e].1 || !b.unresolved.is_empty() {
                    continue;
                }
                for &(v, at) in &b.consts {
                    let t = v & !1;
                    // (An odd address may just as well be that of a string.)
                    let text = img.read_const(v, 6).is_some_and(|x| {
                        x[..4].iter().all(|c| printable(*c)) && x[4..].iter().all(|c| *c == 0 || printable(*c))
                    });
                    if v & 1 == 1 && in_code_space(img, t) && !scan.entries.contains_key(&t) && !text {
                        cands.push((t, format!("address taken at {at:#x}")));
                    }
                    // A table of code addresses that reached code refers to.
                    if v & 3 == 0 && in_code_space(img, v) && !covered(&bodies, v) {
                        let mut a = v;
                        let mut found = Vec::new();
                        while let Some(w) = word(img, a) {
                            if covered(&bodies, a)
                                || (a != v && bodies.values().any(|b| b.consts.iter().any(|c| c.0 == a)))
                            {
                                break;
                            }
                            if w & 1 == 1 && in_code_space(img, w & !1) {
                                found.push((w & !1, a));
                            } else if w != 0 {
                                break;
                            }
                            a += 4;
                        }
                        if found.len() >= 2 {
                            for (t, a) in found {
                                if !scan.entries.contains_key(&t) {
                                    cands.push((
                                        t,
                                        format!("entry at {a:#x} of the table of addresses loaded at {at:#x}"),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            // Data that reached code refers to, and the data that data points to in turn: the
            // objects of a program built around tables of function pointers.  An odd word there
            // that is an address inside the image is a candidate entry, held to the same test as
            // the others (it has to be well-formed code on its own, outside known code).
            {
                let code: BTreeSet<u32> = bodies
                    .values()
                    .flat_map(|b| {
                        let pools = b.pools.iter().flat_map(|(a, n, _)| *a..*a + *n);
                        b.insns.iter().flat_map(|(a, n)| *a..*a + *n as u32).chain(pools)
                    })
                    .collect();
                let vectors = d.vectors.map_or(0..0, |(at, n)| at..at + 4 * n as u32);
                let mut seen: BTreeSet<u32> = BTreeSet::new();
                let mut queue: Vec<(u32, u32)> = bodies
                    .iter()
                    .filter(|(e, b)| scan.entries[*e].1 && b.unresolved.is_empty())
                    .flat_map(|(_, b)| b.consts.iter().map(|c| (c.0 & !3, c.1)))
                    .collect();
                while let Some((from, loaded_at)) = queue.pop() {
                    let mut a = from;
                    while in_code_space(img, a) && !code.contains(&a) && !vectors.contains(&a) && seen.insert(a) {
                        let Some(w) = word(img, a) else { break };
                        let t = w & !1;
                        if in_code_space(img, t) {
                            pointers.insert(a);
                        }
                        if w & 1 == 1 && in_code_space(img, t) && !scan.entries.contains_key(&t) && !text_at(w) {
                            cands.push((
                                t,
                                format!("pointer at {a:#x}, in data reached from the address loaded at {loaded_at:#x}"),
                            ));
                        } else if w & 3 == 0 && in_code_space(img, w) && !code.contains(&w) && !seen.contains(&w) {
                            queue.push((w, loaded_at));
                        }
                        a += 4;
                    }
                }
            }
            let mut added = false;
            cands.sort();
            cands.dedup_by_key(|c| c.0);
            for (t, why) in cands {
                if scan.entries.contains_key(&t) {
                    continue;
                }
                // Not inside known code, and well-formed on its own.
                if covered(&bodies, t) {
                    d.notes.push(format!(
                        "{why}: {t:#x} lies inside known code and is not taken as a function entry"
                    ));
                    continue;
                }
                scan.entries.insert(t, (why.clone(), false));
                let b = scan.explore(t, true);
                scan.entries.remove(&t);
                let in_data = b
                    .insns
                    .iter()
                    .any(|(a, n)| pointers.range(a.saturating_sub(3)..a + *n as u32).next().is_some());
                if in_data {
                    d.notes.push(format!(
                        "{why}: not taken as a function entry (the code there would run into words that hold addresses)"
                    ));
                } else if b.bad.is_none() && !b.insns.is_empty() {
                    d.roots.push(Root {
                        addr: t,
                        why: why.clone(),
                        certain: true,
                    });
                    added |= scan.add_entry(t, why, true);
                    // Later candidates in this batch must respect the instructions and
                    // literal pools just discovered, as candidates in the next round do.
                    bodies.insert(t, b);
                } else if let Some((a, what)) = b.bad {
                    d.notes
                        .push(format!("{why}: not taken as a function entry ({what} at {a:#x})"));
                }
            }
            if !added {
                break;
            }
            bodies = scan.fixpoint();
        }

        // 4. Computed jumps the patterns did not resolve: ask the symbolic executor.
        let unresolved: Vec<u32> = bodies
            .iter()
            .filter(|(_, b)| !b.unresolved.is_empty())
            .map(|(e, _)| *e)
            .collect();
        let mut any = false;
        if !unresolved.is_empty() {
            let view = exec_view(img, &scan, &bodies);
            for e in unresolved {
                let limit = scan.limit(e);
                let (insns, data, complete) = matcher::trace(&view, e, limit);
                let known = &bodies[&e];
                for (a, _) in &insns {
                    if *a >= e && *a < limit && !known.insns.contains_key(a) {
                        any |= scan.extra.insert((e, *a));
                    }
                }
                let tables: Vec<(u32, u32)> = data
                    .iter()
                    .filter(|(a, _)| *a >= e && *a < limit)
                    .map(|(a, n)| (*a, *n as u32))
                    .collect();
                if !tables.is_empty() {
                    scan.extra_data.insert(e, tables);
                }
                if !complete {
                    d.notes.push(format!(
                    "computed jump in the function at {e:#x}: symbolic execution did not explore every path, some targets may be missing"
                ));
                }
            }
            if any {
                bodies = scan.fixpoint();
            }
        }
        if !any {
            break;
        }
    }

    // 5. Functions, with their extents.
    let mut byte: BTreeMap<u32, (Kind, u32)> = BTreeMap::new(); // address -> (kind, owning entry)
    for (e, b) in &bodies {
        for (a, n) in &b.insns {
            for x in *a..*a + *n as u32 {
                byte.insert(x, (Kind::Code, *e));
            }
        }
    }
    for (e, b) in &bodies {
        for (a, n, _) in &b.pools {
            for x in *a..*a + *n {
                byte.entry(x).or_insert((Kind::Pool, *e));
            }
        }
    }
    let known: BTreeSet<u32> = scan.entries.keys().copied().collect();
    for (e, b) in &bodies {
        let limit = scan.limit(*e);
        let end = byte
            .range(*e..limit)
            .filter(|(_, v)| v.1 == *e || v.0 == Kind::Pool)
            .map(|(a, _)| *a + 1)
            .max()
            .unwrap_or(*e);
        let (name, provenance) = renamed
            .get(e)
            .cloned()
            .unwrap_or_else(|| (format!("fn_{e:08x}"), Provenance::Discovered));
        let mut notes = b.notes.clone();
        if let Some((a, what)) = &b.bad {
            notes.push(format!("{what} at {a:#x}"));
        }
        for u in &b.unresolved {
            notes.push(format!("computed jump at {u:#x}: targets unknown"));
        }
        let mut calls: Vec<(u32, u32)> = b.calls.clone();
        calls.extend(b.tails.iter().filter(|(_, t)| *t != *e));
        calls.sort();
        d.funcs.push(Func {
            addr: *e,
            size: end - *e,
            name,
            provenance,
            why: scan.entries[e].0.clone(),
            code: runs(b.insns.iter().map(|(a, n)| (*a, *a + *n as u32))),
            pools: runs(b.pools.iter().map(|p| (p.0, p.0 + p.1))),
            calls: calls.into_iter().map(|c| c.1).collect(),
            noreturn: scan.noreturn.contains(e),
            notes,
            consts: b
                .consts
                .iter()
                .map(|c| c.0)
                .collect::<BTreeSet<u32>>()
                .into_iter()
                .collect(),
        });
    }

    // 6. Everything else.
    let mut refs: BTreeMap<u32, u32> = BTreeMap::new(); // referenced address -> instruction
    for b in bodies.values() {
        for &(v, at) in &b.consts {
            if img.segment_at(v).is_some_and(|s| !s.writable) && !byte.contains_key(&v) {
                refs.entry(v).or_insert(at);
            }
        }
    }
    let vec_range = d.vectors.map(|(at, n)| (at, at + 4 * n as u32));
    for seg in img.segments.iter().filter(|s| !s.writable) {
        let seg_end = seg.addr + seg.data.len() as u32;
        let mut a = seg.addr;
        while a < seg_end {
            if let Some(&(kind, owner)) = byte.get(&a) {
                let mut e = a;
                while e < seg_end && byte.get(&e) == Some(&(kind, owner)) {
                    e += 1;
                }
                let evidence = match kind {
                    Kind::Code => format!("reached from the function at {owner:#x}"),
                    _ => bodies[&owner]
                        .pools
                        .iter()
                        .find(|p| a >= p.0 && a < p.0 + p.1)
                        .map(|p| p.2.clone())
                        .unwrap_or_default(),
                };
                d.ranges.push(Range {
                    start: a,
                    end: e,
                    kind,
                    certain: true,
                    evidence,
                    score: None,
                });
                a = e;
                continue;
            }
            if let Some((v0, v1)) = vec_range
                && a >= v0
                && a < v1
            {
                let e = (a..v1.min(seg_end))
                    .find(|x| byte.contains_key(x))
                    .unwrap_or(v1.min(seg_end));
                d.ranges.push(Range {
                    start: a,
                    end: e,
                    kind: Kind::Vectors,
                    certain: true,
                    evidence: format!("vector table: initial stack pointer and {} vectors", (v1 - v0) / 4 - 1),
                    score: None,
                });
                a = e;
                continue;
            }
            // A gap: up to the next classified byte, the vector table or the next referenced address.
            let mut e = byte.range(a..seg_end).next().map_or(seg_end, |(x, _)| *x);
            if let Some((v0, _)) = vec_range
                && v0 > a
            {
                e = e.min(v0);
            }
            if let Some((r, _)) = refs.range(a + 1..e).next() {
                e = *r;
            }
            let data = &seg.data[(a - seg.addr) as usize..(e - seg.addr) as usize];
            d.ranges
                .extend(classify_gap(img, a, data, refs.get(&a).copied(), &known));
            a = e;
        }
    }

    // Unreached bytes inside the extent of a function are most likely its own.
    for r in d.ranges.iter_mut().filter(|r| r.kind == Kind::Unknown) {
        if let Some(f) = d.funcs.iter().find(|f| f.addr < r.start && r.end <= f.addr + f.size) {
            r.evidence = format!(
                "inside {} but not reached: dead code (after a call that does not return, say) or data; {}",
                f.name, r.evidence
            );
        }
    }

    // 7. Speculative functions: unknown ranges that look like code become candidates.
    let mut spec_scan = Scan::new(img);
    spec_scan.entries = scan.entries.clone();
    spec_scan.helpers = scan.helpers.clone();
    spec_scan.noreturn = scan.noreturn.clone();
    let unknown: Vec<(u32, u32, f32)> = d
        .ranges
        .iter()
        .filter(|r| matches!(r.kind, Kind::Unknown | Kind::DataRef))
        .map(|r| (r.start, r.end, r.score.unwrap_or(0.0)))
        .collect();
    // A long range may hold code and data side by side: its parts are judged one by one.
    const WINDOW: u32 = 128;
    let mut windows: HashMap<u32, f32> = HashMap::new();
    // Functions that only a guessed function calls: guesses as well.
    let mut pending: Vec<u32> = Vec::new();
    for (start, end, whole) in unknown {
        let mut pc = start.next_multiple_of(2);
        while pc + 2 <= end {
            let local = if whole >= 0.5 {
                whole
            } else if end - start <= WINDOW {
                0.0
            } else {
                let w = (pc - start) / WINDOW * WINDOW + start;
                *windows
                    .entry(w)
                    .or_insert_with(|| code_score(img, w, (w + WINDOW).min(end), &known).0)
            };
            if local < 0.35 {
                pc += 2;
                continue;
            }
            let strict = local < 0.5;
            // Alignment padding is not the start of a function.
            if img
                .read_const(pc, 2)
                .is_some_and(|x| matches!(u16::from_le_bytes([x[0], x[1]]), 0 | 0xbf00 | 0x46c0))
            {
                pc += 2;
                continue;
            }
            spec_scan
                .entries
                .insert(pc, ("unreached bytes that decode as a function".into(), false));
            let b = spec_scan.explore(pc, true);
            let last = b.insns.iter().map(|(a, n)| a + *n as u32).max().unwrap_or(pc);
            let ok = b.bad.is_none()
                && b.returns
                && b.unresolved.is_empty()
                && b.insns.len() >= if strict { 4 } else { 2 }
                && last <= end
                && b.calls
                    .iter()
                    .chain(&b.tails)
                    .all(|(_, t)| known.contains(t) || (*t >= start && *t < end) || spec_scan.plausible(*t, &known));
            if !ok {
                spec_scan.entries.remove(&pc);
                pc += 2;
                continue;
            }
            pending.extend(
                b.calls
                    .iter()
                    .map(|c| c.1)
                    .filter(|t| !known.contains(t) && !(*t >= start && *t < end)),
            );
            let pool_end = b
                .pools
                .iter()
                .map(|p| p.0 + p.1)
                .filter(|x| *x <= end)
                .max()
                .unwrap_or(last);
            let fend = last.max(pool_end);
            d.funcs.push(Func {
                addr: pc,
                size: fend - pc,
                name: format!("sub_{pc:08x}"),
                provenance: Provenance::Speculative,
                why: "unreached bytes that decode as a function ending in a return (a guess)".into(),
                code: runs(b.insns.iter().map(|(a, n)| (*a, *a + *n as u32))),
                pools: runs(b.pools.iter().map(|p| (p.0, p.0 + p.1))),
                calls: b.calls.iter().map(|c| c.1).collect(),
                noreturn: false,
                notes: Vec::new(),
                consts: b
                    .consts
                    .iter()
                    .map(|c| c.0)
                    .collect::<BTreeSet<u32>>()
                    .into_iter()
                    .collect(),
            });
            pc = fend.next_multiple_of(2).max(pc + 2);
        }
    }
    pending.sort_unstable();
    pending.dedup();
    for t in pending {
        if d.funcs.iter().any(|f| f.addr <= t && t < f.addr + f.size.max(2)) {
            continue;
        }
        spec_scan.entries.insert(
            t,
            ("called from unreached bytes that decode as a function".into(), false),
        );
        let b = spec_scan.explore(t, true);
        let last = b.insns.iter().map(|(a, n)| a + *n as u32).max().unwrap_or(t);
        if b.bad.is_some() || b.insns.is_empty() {
            spec_scan.entries.remove(&t);
            continue;
        }
        d.funcs.push(Func {
            addr: t,
            size: last - t,
            name: format!("sub_{t:08x}"),
            provenance: Provenance::Speculative,
            why: "called from unreached bytes that decode as a function (a guess)".into(),
            code: runs(b.insns.iter().map(|(a, n)| (*a, *a + *n as u32))),
            pools: Vec::new(),
            calls: b.calls.iter().map(|c| c.1).collect(),
            noreturn: false,
            notes: Vec::new(),
            consts: Vec::new(),
        });
    }
    d.funcs.sort_by_key(|f| f.addr);

    // 8. Audit of the given table against what was found.
    audit(img, opts, &mut d, &byte);

    let image = rebuild(img, &d);
    Analysis { discovery: d, image }
}

fn covered(bodies: &BTreeMap<u32, Body>, a: u32) -> bool {
    bodies.values().any(|b| {
        b.insns.range(a.saturating_sub(3)..=a).any(|(s, n)| a < s + *n as u32)
            || b.pools.iter().any(|p| a >= p.0 && a < p.0 + p.1)
    })
}

/// Merge ranges into maximal runs.
fn runs(it: impl Iterator<Item = (u32, u32)>) -> Vec<(u32, u32)> {
    let mut v: Vec<(u32, u32)> = it.collect();
    v.sort();
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (a, b) in v {
        match out.last_mut() {
            Some(l) if a <= l.1 => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// Classify bytes no code was found in.  `referenced`: the instruction that loads the address
/// of the first byte, if any.
fn classify_gap(img: &Image, start: u32, data: &[u8], referenced: Option<u32>, known: &BTreeSet<u32>) -> Vec<Range> {
    let end = start + data.len() as u32;
    let mut out = Vec::new();
    let mk = |start: u32, end: u32, kind: Kind, certain: bool, evidence: String, score: Option<f32>| Range {
        start,
        end,
        kind,
        certain,
        evidence,
        score,
    };
    let fill = |d: &[u8]| {
        d.iter().all(|&x| x == 0)
            || d.iter().all(|&x| x == 0xff)
            || (d.len().is_multiple_of(2)
                && start.is_multiple_of(2)
                && d.chunks(2)
                    .all(|c| matches!(u16::from_le_bytes([c[0], c[1]]), 0xbf00 | 0x46c0 | 0)))
    };
    // A reference says where an object starts, not where it ends: a function nothing reaches
    // may follow the object in the same gap.  A prologue that saves the return address, from
    // which the bytes to the end of the gap decode as a function that returns, ends the object.
    if referenced.is_some()
        && let Some(cut) = code_tail(img, start, end, known)
    {
        let at = (cut - start) as usize;
        out.extend(classify_gap(img, start, &data[..at], referenced, known));
        out.extend(classify_gap(img, cut, &data[at..], None, known));
        return out;
    }
    let refd = referenced.map(|at| format!("its address is loaded at {at:#x}"));
    if fill(data) && referenced.is_none() {
        out.push(mk(start, end, Kind::Padding, false, "fill bytes".into(), None));
        return out;
    }
    // Trailing fill is padding, not part of the object.
    let mut body = data.len();
    if referenced.is_none() || data.len() > 16 {
        while body > 0 && matches!(data[body - 1], 0 | 0xff) && body > data.len().saturating_sub(64) {
            body -= 1;
        }
        // Keep the NUL that ends a string.
        if body < data.len() && data[body] == 0 && body > 0 && printable(data[body - 1]) {
            body += 1;
        }
        if data.len() - body < 2 {
            body = data.len();
        }
    }
    let (d0, mid) = (&data[..body], start + body as u32);
    let words: Vec<u32> = if start.is_multiple_of(4) && d0.len().is_multiple_of(4) && d0.len() >= 8 {
        d0.chunks(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    } else {
        Vec::new()
    };
    let pointers = words
        .iter()
        .filter(|&&w| w != 0 && (img.segment_at(w & !1).is_some() || (0x2000_0000..0x2010_0000).contains(&w)))
        .count();
    let code_ptrs = words
        .iter()
        .filter(|&&w| w & 1 == 1 && known.contains(&(w & !1)))
        .count();
    let (score, why) = code_score(img, start, mid, known);
    let kind;
    let mut evidence;
    if !words.is_empty() && pointers == words.iter().filter(|&&w| w != 0).count() && pointers >= 2 {
        kind = Kind::PointerTable;
        evidence = format!(
            "{} words, all addresses inside the image or RAM ({code_ptrs} are entries of known functions)",
            words.len()
        );
    } else if looks_like_strings(d0) {
        kind = Kind::String;
        let text: String = d0
            .iter()
            .take(24)
            .map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' })
            .collect();
        evidence = format!("printable text ending in NUL: \"{text}\"");
    } else if referenced.is_some() {
        kind = Kind::DataRef;
        evidence = String::new();
    } else {
        kind = Kind::Unknown;
        evidence = if score >= 0.7 {
            format!("unreferenced, looks like code (score {score:.2}): possible dead or hidden function; {why}")
        } else if score >= 0.4 {
            format!("unreferenced, may be code (score {score:.2}); {why}")
        } else {
            format!("unreferenced, no evidence of code (score {score:.2})")
        };
    }
    match &refd {
        Some(r) if evidence.is_empty() => evidence = r.clone(),
        Some(r) => evidence = format!("{r}; {evidence}"),
        None => {}
    }
    if referenced.is_some() && score >= 0.7 && kind != Kind::Unknown {
        evidence.push_str(&format!("; but it looks like code (score {score:.2}): {why}"));
    }
    out.push(mk(start, mid, kind, referenced.is_some(), evidence, Some(score)));
    if mid < end {
        out.push(mk(mid, end, Kind::Padding, false, "fill bytes".into(), None));
    }
    out
}

/// Where, inside a gap whose first byte is referenced as data, code begins: the first
/// `push {.., lr}` at an even address after the start from which a function decodes cleanly,
/// returns and stays inside the gap.
fn code_tail(img: &Image, start: u32, end: u32, known: &BTreeSet<u32>) -> Option<u32> {
    let mut scan = Scan::new(img);
    for &k in known {
        scan.entries.insert(k, (String::new(), true));
    }
    let mut pc = (start + 1).next_multiple_of(2);
    while pc + 4 <= end {
        if img.read_const(pc, 2).is_some_and(|w| w[1] == 0xb5) {
            scan.entries.insert(pc, (String::new(), false));
            let b = scan.explore(pc, true);
            scan.entries.remove(&pc);
            let inside = |a: u32| a >= pc && a < end;
            if b.bad.is_none()
                && b.returns
                && b.unresolved.is_empty()
                && b.insns.len() >= 3
                && b.insns.iter().all(|(a, n)| inside(*a) && a + *n as u32 <= end)
                && b.pools.iter().all(|p| inside(p.0) && p.0 + p.1 <= end)
                && b.tails.iter().all(|(_, t)| known.contains(t) || inside(*t))
                && (b.calls.iter()).all(|(_, t)| known.contains(t) || inside(*t) || scan.plausible(*t, known))
            {
                return Some(pc);
            }
        }
        pc += 2;
    }
    None
}

/// Compare the symbol table that was given with what discovery found.
fn audit(img: &Image, opts: &Options, d: &mut Discovery, byte: &BTreeMap<u32, (Kind, u32)>) {
    let any_given = img.symbols.iter().any(|s| s.kind != SymKind::Other);
    let func_at = |d: &Discovery, a: u32| d.funcs.iter().position(|f| f.addr == a);
    // Bytes whose address is loaded as data and that decode as a function all the same: the
    // two readings contradict each other, and which one holds is not ours to decide.
    for r in &d.ranges {
        if matches!(r.kind, Kind::DataRef | Kind::PointerTable | Kind::String)
            && r.certain
            && r.score.is_some_and(|s| s >= 0.7)
        {
            d.findings.push(Finding {
                addr: r.start,
                name: String::new(),
                kind: "data-or-code",
                text: format!(
                    "{:#x}-{:#x} is classified {} and decodes as code as well: {}; not counted as data",
                    r.start,
                    r.end,
                    r.kind.label(),
                    r.evidence
                ),
            });
        }
    }
    for s in img.symbols.iter().filter(|s| s.kind == SymKind::Func) {
        let Some(i) = func_at(d, s.addr) else { continue };
        let f = &d.funcs[i];
        if f.name != s.name {
            continue; // an alias, or a symbol that was corrected away
        }
        let bad = f
            .notes
            .iter()
            .find(|n| n.contains("UNPREDICTABLE") || n.contains("leaves the image"));
        if let Some(n) = bad {
            d.findings.push(Finding {
                addr: s.addr,
                name: s.name.clone(),
                kind: "not-code",
                text: format!("symbol {} at {:#x} does not hold up as code: {n}", s.name, s.addr),
            });
        }
        // Sizes: the linker's size covers the code and its literal pools, as the extent does;
        // alignment padding belongs to neither.
        let stated = opts
            .given_sizes
            .iter()
            .find(|g| g.0 == s.name && g.1 == s.addr)
            .map_or(s.size, |g| g.2);
        // A larger size that takes in fragments other code jumps into (shared tails of
        // hand-written routines) is the table's to decide: the fragments join the function.
        if stated != u32::MAX && stated > f.size + 2 {
            let end = s.addr + stated;
            let inside: Vec<usize> = (0..d.funcs.len())
                .filter(|&j| d.funcs[j].addr > s.addr && d.funcs[j].addr < end)
                .collect();
            let fragments = inside.iter().all(|&j| {
                let x = &d.funcs[j];
                x.addr + x.size <= end && x.why.starts_with("jumped to") && is_anonymous(&x.name)
            });
            let filled = inside.iter().map(|&j| d.funcs[j].addr + d.funcs[j].size).max();
            if fragments && filled.is_some_and(|e| e + 2 >= end) {
                let mut code = Vec::new();
                let mut pools = Vec::new();
                for &j in inside.iter().rev() {
                    let x = d.funcs.remove(j);
                    code.extend(x.code);
                    pools.extend(x.pools);
                }
                let f = &mut d.funcs[i];
                f.code = runs(f.code.iter().copied().chain(code));
                f.pools = runs(f.pools.iter().copied().chain(pools));
                f.size = stated;
                continue;
            }
        }
        let f = &d.funcs[i];
        if stated != u32::MAX && (stated == 0 || stated.abs_diff(f.size) > 2) {
            let text = match stated {
                0 => format!("symbol {} has no size: the code extends over {} bytes", s.name, f.size),
                n => format!(
                    "symbol {} is given {n} bytes, the code reached from it extends over {} bytes",
                    s.name, f.size
                ),
            };
            // A size that is merely inferred from the next symbol is not a finding when it
            // agrees with the extent up to padding.
            d.findings.push(Finding {
                addr: s.addr,
                name: s.name.clone(),
                kind: "wrong-size",
                text,
            });
            d.funcs[i].provenance = d.funcs[i].provenance.max(Provenance::Corrected);
        }
    }
    if any_given {
        for f in d.funcs.iter().filter(|f| f.provenance == Provenance::Discovered) {
            d.findings.push(Finding {
                addr: f.addr,
                name: f.name.clone(),
                kind: "missing",
                text: format!(
                    "no symbol for the function at {:#x} ({} bytes; {})",
                    f.addr, f.size, f.why
                ),
            });
        }
    }
    for s in img.symbols.iter().filter(|s| s.kind == SymKind::Object && s.size > 0) {
        let code: Vec<u32> = byte
            .range(s.addr..s.addr + s.size)
            .filter(|(_, v)| v.0 == Kind::Code)
            .map(|(a, _)| *a)
            .collect();
        if let (Some(first), Some(last)) = (code.first(), code.last()) {
            d.findings.push(Finding {
                addr: s.addr,
                name: s.name.clone(),
                kind: "data-covers-code",
                text: format!(
                    "data symbol {} ({:#x}, {} bytes) covers code that is reached from an entry point: {first:#x}-{:#x}",
                    s.name,
                    s.addr,
                    s.size,
                    last + 1
                ),
            });
        }
    }
    let sized: Vec<&Symbol> = img
        .symbols
        .iter()
        .filter(|s| s.kind != SymKind::Other && s.size > 0 && img.segment_at(s.addr).is_some_and(|g| !g.writable))
        .collect();
    for (i, a) in sized.iter().enumerate() {
        for b in &sized[i + 1..] {
            if b.addr >= a.addr + a.size {
                break;
            }
            if b.addr != a.addr && a.kind == b.kind {
                d.findings.push(Finding {
                    addr: b.addr,
                    name: b.name.clone(),
                    kind: "overlap",
                    text: format!(
                        "symbols {} ({:#x}, {} bytes) and {} ({:#x}) overlap",
                        a.name, a.addr, a.size, b.name, b.addr
                    ),
                });
            }
        }
    }
}

/// An image the executor can run during discovery: every read-only byte may be executed.
fn exec_view(img: &Image, scan: &Scan, bodies: &BTreeMap<u32, Body>) -> Image {
    let mut v = Image {
        segments: img.segments.clone(),
        static_base: img.static_base,
        soft_bounds: img.soft_bounds,
        profile: img.profile,
        ..Default::default()
    };
    for e in scan.entries.keys() {
        if scan.helpers.contains_key(e) || !bodies.contains_key(e) {
            continue;
        }
        v.symbols.push(Symbol {
            name: format!("fn_{e:08x}"),
            addr: *e,
            size: scan.limit(*e) - *e,
            kind: SymKind::Func,
            global: true,
            file: None,
        });
    }
    v
}

/// The image with the recovered symbol table: functions as found (given names kept, new ones
/// named `fn_<address>`, guesses `sub_<address>`), literal pools marked as data in code.  In a
/// raw image the memory is cut into code (what the functions cover) and the rest; the rest is
/// counted by verification unless something accounts for it, and ranges that reached code
/// refers to as data are set aside with that evidence.
pub fn rebuild(img: &Image, d: &Discovery) -> Image {
    let mut out = Image {
        segments: Vec::new(),
        symbols: Vec::new(),
        data_ranges: Vec::new(),
        ..img.clone()
    };
    // Functions: speculative ones are listed but do not become symbols unless they were named.
    let mut names: BTreeSet<(u32, String)> = BTreeSet::new();
    for f in &d.funcs {
        if f.provenance == Provenance::Speculative && f.name.starts_with("sub_") {
            continue;
        }
        if names.insert((f.addr, f.name.clone())) {
            out.symbols.push(Symbol {
                name: f.name.clone(),
                addr: f.addr,
                size: f.size.max(2),
                kind: SymKind::Func,
                global: true,
                file: None,
            });
        }
        out.data_ranges.extend(f.pools.iter().copied());
    }
    // Other names for the same code (aliases, identical functions folded by the linker).
    for m in &d.matches {
        if let Some(f) = d.funcs.iter().find(|f| f.addr == m.addr)
            && names.insert((m.addr, m.source.clone()))
        {
            out.symbols.push(Symbol {
                name: m.source.clone(),
                addr: m.addr,
                size: f.size.max(2),
                kind: SymKind::Func,
                global: true,
                file: None,
            });
        }
    }
    for s in &img.symbols {
        match s.kind {
            SymKind::Func => {
                // Aliases of a function that was kept under another given name.
                if d.funcs
                    .iter()
                    .any(|f| f.addr == s.addr && f.provenance != Provenance::Speculative)
                    && names.insert((s.addr, s.name.clone()))
                    && !d
                        .findings
                        .iter()
                        .any(|x| x.name == s.name && matches!(x.kind, "wrong-address" | "mid-instruction" | "swapped"))
                {
                    let size = d.funcs.iter().find(|f| f.addr == s.addr).map_or(s.size, |f| f.size);
                    out.symbols.push(Symbol {
                        size: size.max(2),
                        ..s.clone()
                    });
                }
            }
            _ => out.symbols.push(s.clone()),
        }
    }
    for (name, addr, size) in &d.objects {
        if !out
            .symbols
            .iter()
            .any(|s| s.kind == SymKind::Object && s.name == *name && s.addr == *addr)
        {
            out.symbols.push(Symbol {
                name: name.clone(),
                addr: *addr,
                size: *size,
                kind: SymKind::Object,
                global: true,
                file: None,
            });
        }
    }
    if !img.soft_bounds {
        out.segments = img.segments.clone();
        out.data_ranges.extend(img.data_ranges.iter().copied());
        out.finish();
        return out;
    }
    // Cut the flat memory: executable where a function (not a guess) has code or pools.
    let mut code: Vec<(u32, u32)> = Vec::new();
    for f in d
        .funcs
        .iter()
        .filter(|f| out.symbols.iter().any(|s| s.kind == SymKind::Func && s.addr == f.addr))
    {
        code.extend(f.code.iter().copied());
        code.extend(f.pools.iter().copied());
    }
    let mut code = runs(code.into_iter());
    // Padding between two pieces of code stays with the code.
    let mut merged: Vec<(u32, u32)> = Vec::new();
    for (a, b) in code.drain(..) {
        match merged.last_mut() {
            Some(l)
                if a - l.1 <= 16
                    && img.read_const(l.1, a - l.1).is_some_and(|g| {
                        g.len().is_multiple_of(2)
                            && g.chunks(2)
                                .all(|c| matches!(u16::from_le_bytes([c[0], c[1]]), 0 | 0xbf00 | 0x46c0))
                    }) =>
            {
                l.1 = b
            }
            _ => merged.push((a, b)),
        }
    }
    for seg in &img.segments {
        if seg.writable {
            out.segments.push(seg.clone());
            continue;
        }
        let end = seg.addr + seg.data.len() as u32;
        let mut at = seg.addr;
        let piece = |a: u32, b: u32, exec: bool, out: &mut Image| {
            if a < b {
                out.segments.push(Segment {
                    name: if exec { "code".into() } else { "raw".into() },
                    addr: a,
                    data: seg.data[(a - seg.addr) as usize..(b - seg.addr) as usize].to_vec(),
                    writable: false,
                    exec,
                    // (Where the memory it is cut from is loaded from: a piece said to be
                    // loaded at its own address was not the rest, in the file, of the bytes
                    // `Image::set_unknown` made writable beside it, which say where they are.)
                    load_addr: seg.load_addr.map(|l| l.wrapping_add(a - seg.addr)),
                });
            }
        };
        for &(a, b) in merged.iter().filter(|r| r.0 >= seg.addr && r.1 <= end) {
            piece(at, a, false, &mut out);
            piece(a, b, true, &mut out);
            at = b;
        }
        piece(at, end, false, &mut out);
    }
    // Where code begins or ends, the memory is cut here, whatever `Image::set_unknown` cut
    // there before: the bytes it made writable and the code beside them are two pieces of
    // this image, as they are where nothing was made unknown, and not what is left of one
    // (which the record of a cut says of its two sides: `Image::read_across_cuts`).
    out.cuts.retain(|&c| {
        let ends = |s: &Segment| s.addr == c || s.addr as u64 + s.data.len() as u64 == c as u64;
        !out.segments.iter().any(|s| s.exec && ends(s))
    });
    for r in &d.ranges {
        let aside = match r.kind {
            Kind::Vectors => true,
            Kind::DataRef | Kind::PointerTable | Kind::String => r.certain && r.score.is_none_or(|s| s < 0.7),
            _ => false,
        };
        if aside {
            out.set_aside.push((
                r.start,
                r.end,
                format!("classified by discovery as {}: {}", r.kind.label(), r.evidence),
            ));
        }
    }
    out.finish();
    out
}

/// Discovery, then naming by proof against the source `prog`: the analysis with the names
/// applied, and how verification has to place the source's functions and objects.
pub fn discover_with_source(
    given: &Image,
    prog: &crate::c::ast::Program,
    opts: &Options,
    vopts: &crate::verify::Options,
) -> (Analysis, crate::verify::Preset) {
    let first_analysis = discover(given, opts);
    // (The second run below makes most trials of the first again: see `matcher::Failed`.)
    let failed = matcher::Failed::default();
    let first = matcher::run_with(
        prog,
        given,
        &first_analysis,
        vopts,
        &HashMap::new(),
        &HashMap::new(),
        &failed,
    );
    let has = |img: &Image, name: &str, addr: u32| {
        img.symbols
            .iter()
            .any(|s| s.kind == SymKind::Func && s.name == name && s.addr == addr)
    };
    // What the proofs establish becomes part of the table: functions that nothing reaches are
    // entry points once they are proved to be a source function, and what they call is then
    // reached too.
    let added: Vec<(u32, String)> = first
        .matches
        .iter()
        .filter(|m| matches!(m.how, "proved" | "conditional" | "bounded") && !has(given, &m.source, m.addr))
        // (Naming a function that discovery already has changes nothing about what is reached.)
        .filter(|m| {
            let known = first_analysis.discovery.funcs.iter().find(|f| f.addr == m.addr);
            !given.symbols.iter().all(|s| s.kind != SymKind::Func)
                || known.is_none_or(|f| f.provenance == Provenance::Speculative)
        })
        .map(|m| (m.addr, m.source.clone()))
        .collect();
    let (mut a, out, table) = if added.is_empty() && first.dropped.is_empty() {
        (first_analysis, first, given.clone())
    } else {
        let mut g2 = given.clone();
        g2.symbols
            .retain(|s| !(s.kind == SymKind::Func && first.dropped.iter().any(|d| d.0 == s.name && d.1 == s.addr)));
        let mut o2 = opts.clone();
        o2.given_sizes
            .retain(|g| !first.dropped.iter().any(|d| d.0 == g.0 && d.1 == g.1));
        for (addr, name) in &added {
            g2.symbols.push(Symbol {
                name: name.clone(),
                addr: *addr,
                size: 0,
                kind: SymKind::Func,
                global: true,
                file: None,
            });
            o2.given_sizes.push((name.clone(), *addr, u32::MAX));
        }
        g2.symbols
            .sort_by_key(|s| (s.addr, s.kind != SymKind::Func, s.name.clone()));
        let mut a2 = discover(&g2, &o2);
        let mut second = matcher::run_with(prog, &g2, &a2, vopts, &first.tried, &first.last, &failed);
        second.findings.extend(first.findings.iter().cloned());
        second.dropped = first.dropped.clone();
        for f in a2.discovery.funcs.iter_mut() {
            let Some((_, name)) = added.iter().find(|e| e.0 == f.addr && e.1 == f.name) else {
                continue;
            };
            if first.dropped.iter().any(|d| d.0 == *name) {
                f.provenance = Provenance::Corrected;
            } else {
                f.provenance = Provenance::Discovered;
                let before = first_analysis.discovery.funcs.iter().find(|x| x.addr == f.addr);
                f.why = match before {
                    Some(x) if x.provenance != Provenance::Speculative => x.why.clone(),
                    _ => {
                        let how = first
                            .matches
                            .iter()
                            .find(|m| m.addr == f.addr && m.source == *name)
                            .map(|m| m.how);
                        match how {
                            Some("proved") | None => {
                                format!(
                                    "not reached from any entry point; proved equivalent to the source function {name}"
                                )
                            }
                            Some(how) => format!(
                                "not reached from any entry point; taken to be the source function {name} ({how} match, not proved outright)"
                            ),
                        }
                    }
                };
            }
        }
        a2.discovery.roots.retain(|r| {
            !added
                .iter()
                .any(|e| r.why == format!("symbol {} given by the user", e.1))
        });
        (a2, second, g2)
    };
    matcher::apply(&mut a.discovery, &out);
    // What the given table lacks is judged against the table as it was given.
    a.discovery.findings.retain(|f| f.kind != "missing");
    if given.symbols.iter().any(|s| s.kind == SymKind::Func) {
        let missing: Vec<Finding> = a
            .discovery
            .funcs
            .iter()
            .filter(|f| {
                f.provenance != Provenance::Speculative
                    && !given
                        .symbols
                        .iter()
                        .any(|s| s.kind == SymKind::Func && s.addr == f.addr)
            })
            .map(|f| Finding {
                addr: f.addr,
                name: f.name.clone(),
                kind: "missing",
                text: format!(
                    "no symbol for the function at {:#x} ({} bytes; {}){}",
                    f.addr,
                    f.size,
                    f.why,
                    if is_anonymous(&f.name) {
                        String::new()
                    } else {
                        format!(": it is {}", f.name)
                    }
                ),
            })
            .collect();
        a.discovery.findings.extend(missing);
    }
    a.discovery.findings.sort_by_key(|f| (f.addr, f.kind));
    a.discovery
        .findings
        .dedup_by(|x, y| x.addr == y.addr && x.kind == y.kind && x.name == y.name);
    a.image = rebuild(&table, &a.discovery);
    (a, out.preset)
}

/// Most rounds of verification and retraction.
const MAX_RETRACTIONS: usize = 6;

/// Verify the source against the recovered table and take back the names that verification
/// refutes, until none is left: a name discovery chose is a hypothesis, and a MISMATCH at the
/// code it was given to says that the hypothesis is wrong (or that one about a function it
/// calls is: where the mismatch is about a call to a function whose name is not proved, that
/// name goes first).  Returns the last report and the names taken back.
pub fn settle(
    prog: &crate::c::ast::Program,
    a: &mut Analysis,
    preset: &mut crate::verify::Preset,
    vopts: &crate::verify::Options,
) -> (crate::verify::Report, Vec<(String, u32, String)>) {
    use crate::verify::Status;
    let mut retracted: Vec<(String, u32, String)> = Vec::new();
    for round in 0.. {
        let report = crate::verify::verify_with(prog, &a.image, vopts, preset);
        let d = &a.discovery;
        let guess = |name: &str, addr: u32| {
            d.matches
                .iter()
                .find(|m| m.source == name && m.addr == addr && !matches!(m.how, "given" | "recognised" | "weak"))
        };
        let mut drop: Vec<(String, u32, String)> = Vec::new();
        for f in &report.funcs {
            let Status::Mismatch(why) = &f.status else { continue };
            if guess(&f.name, f.addr).is_none() {
                continue;
            }
            // A call to a function whose name is itself not proved: that name first.
            let word = |text: &str, name: &str| {
                text.match_indices(name).any(|(i, _)| {
                    let b = text.as_bytes();
                    let id = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
                    (i == 0 || !id(b[i - 1])) && b.get(i + name.len()).is_none_or(|c| !id(*c))
                })
            };
            let callee = d.matches.iter().find(|m| {
                matches!(m.how, "bounded" | "ambiguous" | "by-data" | "by-calls")
                    && m.source != f.name
                    && word(why, &m.source)
            });
            // (Unless this function's own name is no better founded.)
            let own = guess(&f.name, f.addr).map_or("", |m| m.how);
            let callee = callee.filter(|_| matches!(own, "proved" | "conditional"));
            let (name, addr, text) = match callee {
                Some(m) => (
                    m.source.clone(),
                    m.addr,
                    format!(
                        "the {} name is refuted by the verification of {} ({why})",
                        m.how, f.name
                    ),
                ),
                None => (
                    f.name.clone(),
                    f.addr,
                    format!("verification against this code fails: {why}"),
                ),
            };
            if !drop.iter().any(|x| x.0 == name && x.1 == addr) {
                drop.push((name, addr, text));
            }
        }
        let late = vopts.deadline.is_some_and(|d| std::time::Instant::now() > d);
        if drop.is_empty() || round >= MAX_RETRACTIONS || late {
            if late && !drop.is_empty() {
                // (The clock decided that these names stay: said, as every outcome that
                // depends on it is.)
                a.discovery.notes.push(format!(
                    "time limit (--timeout) reached: {} name(s) the verification refutes not taken back",
                    drop.len()
                ));
            }
            return (report, retracted);
        }
        eprintln!(
            "discover: verification refutes {} name(s) (round {}): taken back, verifying again",
            drop.len(),
            round + 1
        );
        for (name, addr, why) in &drop {
            let d = &mut a.discovery;
            d.matches.retain(|m| !(m.source == *name && m.addr == *addr));
            d.not_found.push(name.clone());
            d.not_found_why.push(format!("name taken back from {addr:#x}: {why}"));
            let anon = format!("fn_{addr:08x}");
            // (Another name the proofs gave this address stays.)
            let other = d
                .matches
                .iter()
                .find(|m| m.addr == *addr && m.how != "weak")
                .map(|m| m.source.clone());
            for f in d.funcs.iter_mut().filter(|f| f.addr == *addr && f.name == *name) {
                f.name = other.clone().unwrap_or(anon.clone());
            }
            if !d.matches.iter().any(|m| m.addr == *addr) && !d.binary_only.contains(addr) {
                d.binary_only.push(*addr);
            }
            for s in a.image.symbols.iter_mut() {
                if s.kind == SymKind::Func && s.addr & !1 == *addr & !1 && s.name == *name {
                    s.name = other.clone().unwrap_or(anon.clone());
                }
            }
            preset
                .funcs
                .retain(|(fid, at)| !(at == addr && *prog.funcs[*fid as usize].name == **name));
        }
        retracted.extend(drop);
    }
    unreachable!()
}

/// The provenance that a table written by `--emit-symbols` records for each function symbol:
/// (address, name, provenance), for the lines that carry one.  A line without the column is
/// the user's own statement, like any line of a `--symbols` file.
pub fn provenance(table: &str) -> Vec<(u32, String, String)> {
    const KINDS: [&str; 4] = ["given", "corrected", "discovered", "speculative"];
    let mut out = Vec::new();
    for line in table.lines() {
        let Some((body, note)) = line.split_once('#') else {
            continue;
        };
        // address [size] type name [marks]
        let f: Vec<&str> = body.split_whitespace().collect();
        let Some(ty) = (1..f.len().min(3)).find(|&i| f[i].len() == 1 && f[i].eq_ignore_ascii_case("t")) else {
            continue;
        };
        let (Some(addr), Some(name)) = (f.first().and_then(|a| u32::from_str_radix(a, 16).ok()), f.get(ty + 1)) else {
            continue;
        };
        let prov = note.split(':').next().unwrap_or("").trim();
        if KINDS.iter().any(|k| prov == *k || prov.starts_with(&format!("{k},"))) {
            out.push((addr & !1, name.to_string(), prov.to_string()));
        }
    }
    out
}

/// What a verification rests on when its symbol table came from `--emit-symbols`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rests {
    /// Proved functions, those among them whose name the user did not give, and those whose
    /// name is not proved either.
    pub proved: usize,
    pub found: usize,
    pub soft: usize,
    /// Code bytes of the functions in `soft`.
    pub soft_bytes: u64,
    /// Binary coverage as reported, and with the proved bytes of the functions in `soft`
    /// left out: code under a name that nobody gave and nothing proves is not proved to be
    /// the code of that source function.  (proved bytes, total)
    pub bin: (usize, usize),
    pub bin_firm: (usize, usize),
}

/// Recount a report by the provenance of the names it was made with (`provenance`).
pub fn rests_on(report: &crate::verify::Report, prov: &[(u32, String, String)]) -> Rests {
    use crate::verify::{ByteState, Status};
    let of = |f: &crate::verify::FuncReport| {
        prov.iter()
            .find(|p| p.0 == f.addr & !1 && p.1 == f.name)
            .map(|p| p.2.as_str())
    };
    let mut r = Rests {
        bin: report.bin,
        ..Default::default()
    };
    let mut soft: Vec<(u32, u32)> = Vec::new();
    for f in report.funcs.iter().filter(|f| matches!(f.status, Status::Proved)) {
        r.proved += 1;
        let Some(p) = of(f) else { continue };
        if p.starts_with("given") || p.starts_with("corrected") {
            continue;
        }
        r.found += 1;
        if !provenance_is_firm(p) {
            r.soft += 1;
            r.soft_bytes += f.size as u64;
            soft.push((f.addr & !1, (f.addr & !1) + f.size));
        }
    }
    let mut lost = 0usize;
    for b in report.bin_ranges.iter().filter(|b| b.state == ByteState::Proved) {
        for &(lo, hi) in &soft {
            let (x, y) = (b.start.max(lo), b.end.min(hi));
            if x < y {
                lost += (y - x) as usize;
            }
        }
    }
    r.bin_firm = (report.bin.0.saturating_sub(lost), report.bin.1);
    r
}

/// Is a provenance one that the user's own table or a proof stands behind?
pub fn provenance_is_firm(prov: &str) -> bool {
    let mut parts = prov.split(',').map(str::trim);
    let kind = parts.next().unwrap_or("");
    let how: Vec<&str> = parts.collect();
    match kind {
        "given" | "corrected" => true,
        "discovered" => how.iter().any(|h| matches!(*h, "proved" | "given")),
        _ => false,
    }
}

/// Write a file so that a reader sees the old contents or the new ones, never a part.
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".tmp{}", std::process::id()));
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

// ----- output ---------------------------------------------------------------------------

/// The marks (constant time, caller frame) the given tables put on a name, as written after it (with a
/// leading space; empty when there are none): the parameters of every `ct` mark in one list.
fn marks_of(image: &Image, name: &str, kind: SymKind) -> String {
    let mut ct: Option<Vec<String>> = None;
    let mut secret = false;
    let mut public = false;
    let mut frame: Option<u32> = None;
    for t in image.tags.iter().filter(|t| t.name == name) {
        match &t.tag {
            inputs::Tag::ConstantTime(p) if kind == SymKind::Func => {
                let all = ct.get_or_insert_with(Vec::new);
                for p in p {
                    if !all.contains(p) {
                        all.push(p.clone());
                    }
                }
            }
            inputs::Tag::Secret if kind == SymKind::Object => secret = true,
            inputs::Tag::Public if kind == SymKind::Object => public = true,
            inputs::Tag::CallerFrame(n) if kind == SymKind::Func => frame = frame.max(Some(*n)),
            _ => {}
        }
    }
    let mut o = String::new();
    if let Some(p) = ct {
        let _ = write!(o, " {}", inputs::Tag::ConstantTime(p).text());
    }
    if secret {
        o.push_str(" secret");
    }
    if public {
        o.push_str(" public");
    }
    if let Some(n) = frame {
        let _ = write!(o, " {}", inputs::Tag::CallerFrame(n).text());
    }
    o
}

impl Discovery {
    /// The recovered symbol table in `nm` format, one line per symbol, with the provenance
    /// after the name (cverif reads the file back with `--symbols`; other tools read the
    /// first four columns).
    pub fn symbols_text(&self, image: &Image) -> String {
        let mut o = String::new();
        let _ = writeln!(o, "# symbol table recovered by cverif --discover");
        let _ = writeln!(o, "# address size type name  # provenance: reason");
        for f in &self.funcs {
            if f.provenance == Provenance::Speculative && is_anonymous(&f.name) {
                let _ = writeln!(
                    o,
                    "# {:08x} {:08x} t {}  # speculative: {}",
                    f.addr, f.size, f.name, f.why
                );
                continue;
            }
            let mut names: Vec<(String, String)> = vec![(f.name.clone(), f.provenance.label().to_string())];
            for m in self.matches.iter().filter(|m| m.addr == f.addr && m.how != "weak") {
                match names.iter_mut().find(|n| n.0 == m.source) {
                    Some(n) => n.1 = format!("{}, {}", n.1, m.how),
                    None => names.push((m.source.clone(), format!("{}, {}", f.provenance.label(), m.how))),
                }
            }
            // Other names the given table has for the same address.
            for s in image
                .symbols
                .iter()
                .filter(|s| s.kind == SymKind::Func && s.addr == f.addr)
            {
                let weak = (self.matches.iter()).any(|m| m.how == "weak" && m.addr == f.addr && m.source == s.name);
                if !weak && !names.iter().any(|n| n.0 == s.name) {
                    names.push((s.name.clone(), "given".to_string()));
                }
            }
            for (name, prov) in names {
                let marks = marks_of(image, &name, SymKind::Func);
                let _ = writeln!(o, "{:08x} {:08x} T {name}{marks}  # {prov}: {}", f.addr, f.size, f.why);
            }
        }
        for s in image.symbols.iter().filter(|s| s.kind != SymKind::Func) {
            let class = match (s.kind, image.segment_at(s.addr).is_some_and(|g| g.writable)) {
                (SymKind::Other, _) => 'A',
                (_, true) => 'D',
                (_, false) => 'R',
            };
            let prov = if self.inferred.iter().any(|o| o.0 == s.name) {
                "inferred (a linker symbol)"
            } else if self.objects.iter().any(|o| o.0 == s.name) {
                "located by the proofs that use it"
            } else {
                "given"
            };
            let marks = marks_of(image, &s.name, s.kind);
            if s.size > 0 {
                let _ = writeln!(o, "{:08x} {:08x} {class} {}{marks}  # {prov}", s.addr, s.size, s.name);
            } else {
                let _ = writeln!(o, "{:08x} {class} {}{marks}  # {prov}", s.addr, s.name);
            }
        }
        o
    }

    /// A map-like listing of every classified range in address order.
    pub fn map_text(&self) -> String {
        let mut o = String::new();
        let _ = writeln!(o, "memory map (address range, size, classification, evidence):");
        for r in &self.ranges {
            let name = match r.kind {
                Kind::Code | Kind::Pool => self
                    .funcs
                    .iter()
                    .rev()
                    .find(|f| f.addr <= r.start && r.start < f.addr + f.size.max(1))
                    .map(|f| format!(" <{}>", f.name))
                    .unwrap_or_default(),
                _ => String::new(),
            };
            let _ = writeln!(
                o,
                "  {:08x}-{:08x} {:>6}  {:<15} {}{}{}",
                r.start,
                r.end,
                r.end - r.start,
                r.kind.label(),
                if r.certain { "" } else { "(guess) " },
                r.evidence,
                name
            );
        }
        o
    }

    /// The report printed by `cverif --discover`.
    pub fn render(&self, verbose: bool) -> String {
        let mut o = String::new();
        let _ = writeln!(o, "discovery:");
        match self.vectors {
            Some((at, n)) => {
                let _ = writeln!(o, "  vector table at {at:#x}: {n} words");
            }
            None => {
                let _ = writeln!(o, "  no vector table");
            }
        }
        let count = |p: Provenance| self.funcs.iter().filter(|f| f.provenance == p).count();
        let _ = writeln!(
            o,
            "  functions: {} given, {} corrected, {} discovered (reached from an entry point, or proved against the source), {} speculative (guesses)",
            count(Provenance::Given),
            count(Provenance::Corrected),
            count(Provenance::Discovered),
            count(Provenance::Speculative)
        );
        let mut by: BTreeMap<&str, (u32, u32, usize)> = BTreeMap::new();
        for r in &self.ranges {
            let e = by.entry(r.kind.label()).or_default();
            e.0 += r.end - r.start;
            if !r.certain {
                e.1 += r.end - r.start;
            }
            e.2 += 1;
        }
        let _ = writeln!(o, "  bytes by classification:");
        for (k, (n, guess, ranges)) in &by {
            let g = if *guess > 0 && guess != n {
                format!(" ({guess} by guess)")
            } else if *guess > 0 {
                " (by guess from the contents)".into()
            } else {
                String::new()
            };
            let _ = writeln!(o, "    {k:<15} {n:>7} bytes in {ranges} range(s){g}");
        }
        for r in self
            .ranges
            .iter()
            .filter(|r| r.kind == Kind::Unknown || r.score.is_some_and(|s| s >= 0.7))
        {
            let _ = writeln!(
                o,
                "  {:#x}-{:#x} ({} bytes): {}",
                r.start,
                r.end,
                r.end - r.start,
                r.evidence
            );
        }
        for f in self.funcs.iter().filter(|f| !f.notes.is_empty()) {
            for n in &f.notes {
                let _ = writeln!(o, "  {} at {:#x}: {n}", f.name, f.addr);
            }
        }
        for n in &self.notes {
            let _ = writeln!(o, "  note: {n}");
        }
        if !self.findings.is_empty() {
            let _ = writeln!(o, "symbol table audit: {} finding(s)", self.findings.len());
            for f in &self.findings {
                let _ = writeln!(o, "  [{}] {}", f.kind, f.text);
            }
        }
        if !self.matches.is_empty() || !self.not_found.is_empty() {
            let n = |how: &str| self.matches.iter().filter(|m| m.how == how).count();
            if n("ambiguous") > 0 {
                let _ = writeln!(
                    o,
                    "ambiguous matches: {} source function(s) are proved at more than one address (functions that behave alike): the name is one of several that fit",
                    n("ambiguous")
                );
            }
            if n("weak") > 0 {
                let _ = writeln!(
                    o,
                    "weak matches: {} source function(s) without observable behaviour fit code that has none; no address is named after them",
                    n("weak")
                );
            }
            let _ = writeln!(
                o,
                "source matching: {} proved, {} proved given the names of their callees (conditional), {} bounded match(es), {} named by the source's data (not proved), {} named by the calls of their callers (not proved), {} recognised by test vectors (not proved), {} kept as given; {} source function(s) not found, {} function(s) of the binary without source",
                n("proved"),
                n("conditional"),
                n("bounded"),
                n("by-data"),
                n("by-calls"),
                n("recognised"),
                n("given"),
                self.not_found.len(),
                self.binary_only.len()
            );
            // What stands between the conditional names and a proof: the functions they
            // call whose own name is not proved, by how many rest on each.
            let mut blockers: BTreeMap<&str, usize> = BTreeMap::new();
            for m in self.matches.iter().filter(|m| m.how == "conditional") {
                if let Some((_, rest)) = m.detail.split_once("not proved for: ") {
                    for b in rest.split(", ") {
                        *blockers.entry(b.trim()).or_default() += 1;
                    }
                }
            }
            if !blockers.is_empty() {
                let how_of = |name: &str| {
                    (self.matches.iter())
                        .find(|m| m.source == name)
                        .map_or("not found", |m| m.how)
                };
                let mut v: Vec<(&str, usize)> = blockers.into_iter().collect();
                v.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(y.0)));
                let shown: Vec<String> = (v.iter().take(12))
                    .map(|(b, n)| format!("{b} ({}; {n})", how_of(b)))
                    .collect();
                let _ = writeln!(
                    o,
                    "  conditional on: {}{} (the name each rests on, how that name stands, and how many conditional names rest on it; a proof of one of these makes its callers proved)",
                    shown.join(", "),
                    if v.len() > 12 {
                        format!(", ... ({} in all)", v.len())
                    } else {
                        String::new()
                    }
                );
            }
            for m in &self.matches {
                if m.how == "given" && !verbose {
                    continue;
                }
                let also = if m.also.is_empty() {
                    String::new()
                } else {
                    format!(
                        " (the proof also succeeds at {})",
                        m.also.iter().map(|a| format!("{a:#x}")).collect::<Vec<_>>().join(", ")
                    )
                };
                let _ = writeln!(
                    o,
                    "  {:<10} {:#x} = {}{also}{}",
                    m.how,
                    m.addr,
                    m.source,
                    if m.detail.is_empty() {
                        String::new()
                    } else {
                        format!("  [{}]", m.detail)
                    }
                );
            }
            for (name, addr, _) in &self.objects {
                if self.inferred.iter().any(|i| i.0 == *name) {
                    continue;
                }
                let _ = writeln!(o, "  object     {addr:#x} = {name} (located by the proofs that use it)");
            }
            for (name, addr, how) in &self.inferred {
                let _ = writeln!(
                    o,
                    "  inferred   {name} = {addr:#x} (declared in the source and defined by the linker; {how})"
                );
            }
            for (i, s) in self.not_found.iter().enumerate() {
                match self.not_found_why.get(i).filter(|_| verbose) {
                    Some(why) => {
                        let _ = writeln!(o, "  not found: {s} ({why})");
                    }
                    None => {
                        let _ = writeln!(o, "  not found: {s}");
                    }
                }
            }
            for a in &self.binary_only {
                let f = self.funcs.iter().find(|f| f.addr == *a);
                let _ = writeln!(
                    o,
                    "  binary only: {} at {a:#x} ({} bytes)",
                    f.map_or("?", |f| f.name.as_str()),
                    f.map_or(0, |f| f.size)
                );
            }
        }
        if verbose {
            let _ = writeln!(o, "functions:");
            for f in &self.funcs {
                let _ = writeln!(
                    o,
                    "  {:08x} {:>5}  {:<12} {}{}  ({})",
                    f.addr,
                    f.size,
                    f.provenance.label(),
                    f.name,
                    if f.noreturn { " [does not return]" } else { "" },
                    f.why
                );
            }
            o.push_str(&self.map_text());
        }
        o
    }

    /// The `"discovery"` object of the JSON report.
    pub fn json(&self) -> String {
        let s = json_str;
        let mut o = String::from("{\n");
        match self.vectors {
            Some((at, n)) => {
                let _ = writeln!(o, "    \"vector_table\": {{\"address\":{at},\"words\":{n}}},");
            }
            None => o.push_str("    \"vector_table\": null,\n"),
        }
        let list = |items: Vec<String>| items.join(",\n      ");
        let _ = writeln!(
            o,
            "    \"roots\": [\n      {}\n    ],",
            list(
                self.roots
                    .iter()
                    .map(|r| format!(
                        "{{\"address\":{},\"why\":{},\"certain\":{}}}",
                        r.addr,
                        s(&r.why),
                        r.certain
                    ))
                    .collect()
            )
        );
        let _ = writeln!(
            o,
            "    \"functions\": [\n      {}\n    ],",
            list(
                self.funcs
                    .iter()
                    .map(|f| format!(
                        "{{\"address\":{},\"size\":{},\"name\":{},\"provenance\":\"{}\",\"why\":{},\"noreturn\":{},\"notes\":[{}]}}",
                        f.addr,
                        f.size,
                        s(&f.name),
                        f.provenance.label(),
                        s(&f.why),
                        f.noreturn,
                        f.notes.iter().map(|n| s(n)).collect::<Vec<_>>().join(",")
                    ))
                    .collect()
            )
        );
        let _ = writeln!(
            o,
            "    \"ranges\": [\n      {}\n    ],",
            list(
                self.ranges
                    .iter()
                    .map(|r| format!(
                        "{{\"start\":{},\"end\":{},\"kind\":\"{}\",\"certain\":{},\"evidence\":{},\"code_score\":{}}}",
                        r.start,
                        r.end,
                        r.kind.label(),
                        r.certain,
                        s(&r.evidence),
                        r.score.map_or("null".to_string(), |x| format!("{x:.2}"))
                    ))
                    .collect()
            )
        );
        let _ = writeln!(
            o,
            "    \"audit\": [\n      {}\n    ],",
            list(
                self.findings
                    .iter()
                    .map(|f| format!(
                        "{{\"kind\":\"{}\",\"address\":{},\"name\":{},\"text\":{}}}",
                        f.kind,
                        f.addr,
                        s(&f.name),
                        s(&f.text)
                    ))
                    .collect()
            )
        );
        let _ = writeln!(
            o,
            "    \"matches\": [\n      {}\n    ],",
            list(
                self.matches
                    .iter()
                    .map(|m| format!(
                        "{{\"source\":{},\"address\":{},\"how\":\"{}\",\"also\":[{}],\"detail\":{}}}",
                        s(&m.source),
                        m.addr,
                        m.how,
                        m.also.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(","),
                        s(&m.detail)
                    ))
                    .collect()
            )
        );
        let _ = writeln!(
            o,
            "    \"objects\": [{}],",
            self.objects
                .iter()
                .map(|(n, a, size)| format!("{{\"name\":{},\"address\":{a},\"size\":{size}}}", s(n)))
                .collect::<Vec<_>>()
                .join(",")
        );
        let _ = writeln!(
            o,
            "    \"source_functions_not_found\": [{}],",
            self.not_found.iter().map(|n| s(n)).collect::<Vec<_>>().join(",")
        );
        let _ = writeln!(
            o,
            "    \"binary_only\": [{}],",
            self.binary_only
                .iter()
                .map(|a| a.to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        let _ = writeln!(
            o,
            "    \"notes\": [{}]",
            self.notes.iter().map(|n| s(n)).collect::<Vec<_>>().join(",")
        );
        o.push_str("  }");
        o
    }
}

fn json_str(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

#[cfg(test)]
mod provenance_tests {
    use super::*;

    #[test]
    fn provenance_column_is_read_without_the_header() {
        let t = "08000100 00000010 T f  # discovered, proved: called from 0x8000000\n\
                 08000110 00000010 T g  # discovered, bounded: called from 0x8000000\n\
                 08000120 00000010 T fn_08000120  # discovered: called from 0x8000000\n\
                 08000130 00000010 T h\n\
                 08000140 00000010 T k  # given: symbol k given by the user\n\
                 08000150 00000010 T m ct=*key,0  # discovered, bounded: called from 0x8000000\n";
        let p = provenance(t);
        assert_eq!(p.len(), 5);
        let firm: Vec<bool> = p.iter().map(|x| provenance_is_firm(&x.2)).collect();
        assert_eq!(firm, [true, false, false, true, false]);
        // The marks of a function come between its name and the provenance.
        assert_eq!((p[4].0, p[4].1.as_str()), (0x0800_0150, "m"));
    }
}

#[cfg(test)]
mod rebuild_tests {
    use super::*;

    /// A function the table gives at `code`, with a literal pool after it if it has one.
    fn func(code: (u32, u32), pool: Option<(u32, u32)>) -> Func {
        Func {
            addr: code.0,
            size: pool.map_or(code.1, |p| p.1) - code.0,
            name: format!("f_{:x}", code.0),
            provenance: Provenance::Given,
            why: String::new(),
            code: vec![code],
            pools: pool.into_iter().collect(),
            calls: Vec::new(),
            noreturn: false,
            notes: Vec::new(),
            consts: Vec::new(),
        }
    }

    /// The image `rebuild` makes of memory with bytes declared unknown holds, in one piece or
    /// across the cuts it records, what its image of the same memory without them holds in
    /// one piece: the bytes between two functions, and no run of bytes across the place
    /// where code begins or ends.  `Image::set_unknown` runs first and records where it cut
    /// the memory, and `rebuild` cuts what is left into code and the rest:
    /// - where bytes made unknown end at a function, the record said that they and the code
    ///   are what is left of one piece, which they are not in this image (they were kept
    ///   apart by the names `rebuild` gives its pieces, and by nothing else);
    /// - a piece of memory that is loaded from elsewhere said that it is loaded where it
    ///   is, so that it was not the rest, in the file, of the unknown bytes beside it.
    #[test]
    fn memory_cut_into_code_and_the_rest_holds_what_it_does_without_unknown_bytes() {
        const AT: u32 = 0x2000_1000;
        const FROM: u32 = 0x0800_4000;
        let mut x = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % n) as u32
        };
        let bytes = (0..0x80u8).map(|k| k.wrapping_mul(29).wrapping_add(7));
        let mut memory = Segment::new("raw", AT, bytes.collect());
        (memory.exec, memory.load_addr) = (true, Some(FROM));
        let mut flat = Image::default();
        flat.segments.push(memory);
        flat.soft_bounds = true;
        let d = Discovery {
            funcs: vec![
                func((AT + 0x20, AT + 0x30), None),
                func((AT + 0x50, AT + 0x58), Some((AT + 0x58, AT + 0x5c))),
            ],
            ..Default::default()
        };
        let plain = rebuild(&flat, &d);
        let pieces: Vec<(u32, usize, bool)> = (plain.segments.iter())
            .map(|s| (s.addr - AT, s.data.len(), s.exec))
            .collect();
        let expected = [
            (0, 0x20, false),
            (0x20, 0x10, true),
            (0x30, 0x20, false),
            (0x50, 0xc, true),
            (0x5c, 0x24, false),
        ];
        assert_eq!(pieces, expected);
        // (Ranges of the bytes that are not code, as often as not from or to their ends.)
        let rest = [(0u32, 0x20u32), (0x30, 0x50), (0x5c, 0x80)];
        let mut joined = 0;
        for _ in 0..200 {
            let mut image = flat.clone();
            let mut ranges = Vec::new();
            for _ in 0..1 + next(4) {
                let (lo, hi) = rest[next(3) as usize];
                let mut place = || match next(3) {
                    0 => lo,
                    1 => hi,
                    _ => lo + next((hi - lo) as u64),
                };
                let (a, b) = (place(), place());
                image.set_unknown(AT + a.min(b), AT + a.max(b));
                ranges.push((a.min(b), a.max(b)));
            }
            let with = rebuild(&image, &d);
            for s in &with.segments {
                assert_eq!(s.load_addr, Some(FROM + (s.addr - AT)), "{ranges:x?}: {:#x}", s.addr);
                assert!(!s.exec || !s.writable, "{ranges:x?}: {:#x}", s.addr);
            }
            for a in AT - 4..AT + 0x84 {
                for n in 1..=0x30u32 {
                    let got = with.read_across_cuts(a, n);
                    assert_eq!(got.as_deref(), plain.read(a, n), "{ranges:x?}: {n} bytes at {a:#x}");
                    joined += matches!(got, Some(std::borrow::Cow::Owned(_))) as u32;
                }
            }
        }
        assert!(joined > 1000, "bytes are read across cuts: {joined}");
    }
}
