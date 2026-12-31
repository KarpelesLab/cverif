//! Symbolic executor for Thumb-2 machine code.
//!
//! Executes decoded instructions over [`crate::term`] terms.  Branches are
//! decided through [`Ctx::branch`], so a path forks exactly where the path
//! condition does not determine the outcome.

use super::arch::{Arch, Need, Profile};
use super::decode::{Addr, Cond, DpOp, Insn, Offset, Op, Operand, ParOp, Reg, Shift, SysOp, decode};
use crate::image::Image;
use crate::sym::{Arm, BIN_FORWARD, Ctx, Mem, Open, R, Stop, UNINIT_EPOCH};
use crate::term::{Node, T, Terms};
use std::collections::{HashMap, HashSet};

/// Extent of the stack below the entry stack pointer that a function may own.
const FRAME: u64 = 1 << 20;

/// Memory the bytes the stack pointer rose past are read from (`Machine::release_stack`),
/// each release at a fresh base of its own.
const RELEASED_MEM: u32 = 0x6000_0000;

/// Memory the stack below the stack pointer is read from after a call where it held stores
/// at unknown places or ranges of unknown contents (`Machine::forget_unplaced_below_sp`).
const CLOBBERED_MEM: u32 = 0x6000_0001;

/// A range of the stack the stack pointer rose past (`Machine::release_stack`).
pub(crate) fn released(w: &crate::sym::Write) -> bool {
    w.havoc.is_some_and(|h| h.mem == RELEASED_MEM)
}

/// Is `mem` a memory that stands for bytes of the stack whose contents are unknown: those the
/// stack pointer rose past (`Machine::release_stack`), or those under it after a call
/// (`Machine::forget_unplaced_below_sp`)?
pub(crate) fn unknown_stack(mem: u32) -> bool {
    mem == RELEASED_MEM || mem == CLOBBERED_MEM
}

mod countdown;
mod fpu;

pub(crate) const MOV_PC: &str = "mov Rd, pc";

#[non_exhaustive]
pub enum Exit {
    /// Control returned to the caller (jump to the initial LR symbol).
    Return,
    /// The code calls (or tail-calls) a function that is external; `name` from the classifier.
    Call { name: String },
    /// UDF executed (what `__builtin_trap` compiles to).
    Trap,
    /// An unconditional branch to itself: the code stays here for ever, doing nothing more
    /// (what `for (;;) {}` compiles to).
    Hang,
    /// Stopped on arrival at a cut address (a loop head chosen by the driver).
    Cut(u32),
    /// A system instruction (`cpsid i`, `wfi`, `mrs r0, primask`, ...): an observable event the
    /// source must make with the same inline assembly statement.  `name` is the instruction
    /// without its register operand, `arg` the value of the register an MSR writes, `out` the
    /// register an MRS loads.  Execution resumes at the next instruction.
    Asm {
        name: String,
        arg: Option<T>,
        out: Option<Reg>,
    },
}

#[non_exhaustive]
pub enum Callee {
    Internal,
    External(String),
    /// Stop at a call with a return address, but follow an ordinary branch
    /// to the same target as internal code (e.g. a loop at the entry).
    OnCall(String),
    /// Code of the function `name`, compared as a call, that its code at `entry` jumps to
    /// past a test (GCC's partial inlining: `f` is left as a test and a jump to `f.part.0`,
    /// and a caller that made the test itself calls `f.part.0`).  Where the test at `entry`
    /// takes the jump with the machine's state as it is, the call is the call of `name`;
    /// elsewhere the code is followed (see `entry_test`).
    Piece {
        name: String,
        entry: u32,
    },
}

/// The condition under which the code at `entry`, run from a state whose registers are
/// `regs`, arrives at `to` in that very state (but for the program counter), or None if it
/// never does.
///
/// Why a call of `to` is then the call of the code at `entry`.  Only `CBZ`/`CBNZ`, `NOP` and
/// unconditional branches are run on the way: none of them writes a register (but the
/// program counter), the flags, the stack or memory, and none is conditional on the flags
/// (no IT block can start without an `IT`, which is not among them).  So on a path the
/// condition says is taken, the code at `entry` entered with any state arrives at `to` with
/// the same registers, flags, memory and return address, and from there runs the same
/// instructions as a call of `to` made with that state: the two calls do the same thing.
/// Paths that go anywhere else, or that run any other instruction, count as not arriving;
/// so the condition is only ever too strong (and is false where nothing is known).  Which
/// symbols are involved plays no part in this argument: a `to` that the code at `entry`
/// does not jump to gets a false condition.
pub(crate) fn entry_test(ctx: &mut Ctx, image: &Image, entry: u32, to: u32, regs: &[T; 16]) -> Option<T> {
    let (entry, to) = (entry & !1, to & !1);
    let f = ctx.tm.boolean(false);
    let t = ctx.tm.boolean(true);
    let mut out = f;
    let mut work = vec![(entry, t, 0u32)];
    while let Some((a, c, n)) = work.pop() {
        if a == to {
            out = ctx.tm.or(out, c);
            continue;
        }
        if n >= 8 || image.is_data_in_code(a) {
            continue;
        }
        let Some(insn) = (image.read(a, 4).or_else(|| image.read(a, 2))).and_then(|b| decode(b, a, false)) else {
            continue;
        };
        let next = a.wrapping_add(insn.len as u32);
        match insn.op {
            Op::Cbz { nonzero, rn, target } => {
                let zero = ctx.tm.konst(32, 0);
                let z = ctx.tm.eq(regs[rn as usize], zero);
                let taken = if nonzero { ctx.tm.not(z) } else { z };
                let not_taken = ctx.tm.not(taken);
                let ct = ctx.tm.and(c, taken);
                let cf = ctx.tm.and(c, not_taken);
                work.extend([(target, ct, n + 1), (next, cf, n + 1)]);
            }
            Op::B { cond: Cond::Al, target } => work.push((target, c, n + 1)),
            Op::Nop => work.push((next, c, n + 1)),
            _ => {}
        }
    }
    (out != f).then_some(out)
}

#[derive(Clone, Copy, PartialEq)]
enum Flags {
    /// Flags of `a - b` (CMP / SUBS).
    Cmp(T, T),
    /// Flags of the 64-bit `a - b` made by SUBS on the low words and SBCS on the high words:
    /// N, C and V are those of the 64-bit subtraction, Z says only that the high word of the
    /// difference is zero.
    Cmp64(T, T),
    Nzcv(T, T, T, T),
    /// Flags of a floating-point comparison `a ? b` copied from the FPSCR.
    Fcmp(T, T),
}

enum Flow {
    Next,
    /// Transfer control to the address given by a term.
    Jump(T),
    /// BL/BLX: like Jump, but an external target is a call that returns to the next instruction.
    CallTo(T),
    Exit(Exit),
}

/// Where assembly blocks are in the code being run: address -> (name, operand register,
/// where execution goes on).  See `Machine::blocks`.
pub type Blocks = HashMap<u32, (String, Option<Reg>, u32)>;

#[derive(Clone)]
pub struct Machine {
    pub regs: [T; 16],
    /// Floating-point registers `s0` through `s31`. `d<n>` is `s<2n+1>:s<2n>`.
    pub fregs: [T; 32],
    fpflags: fpu::FpFlags,
    /// The core has no floating-point unit and the image passes nothing in its registers
    /// (see [`Machine::set_core`]): the floating-point state is not part of what the code can
    /// observe, and is left as constants instead of unknowns made at every call.
    fp_absent: bool,
    /// The instructions the core has (see [`super::arch`]); an instruction it lacks traps.
    /// [`Profile::ANY`] unless set (see [`Machine::set_profile`]).
    pub profile: Profile,
    /// Why the last [`Exit::Trap`] happened when it was not a UDF: an instruction the core lacks.
    pub trap_why: Option<String>,
    /// Where the last [`Exit::Trap`] was an access the path condition holds misaligned
    /// though it does not fix its address: the condition that it is aligned (see
    /// `align_fault`), which the source's later accesses may yet promise.
    pub(crate) align_trap: Option<T>,
    /// The path is a sample, run only to see where it goes (`verify::loops::joins`, the
    /// steered search of `verify::loops::search`), from which nothing is concluded but where
    /// to cut and what to guess: an access whose alignment the path does not decide is taken
    /// to be aligned there, without a fork (see `align_fault`).
    pub(crate) sampling: bool,
    /// Registers the code read before writing them since this machine started (bit per
    /// register), and those it has written.  Reads made outside the instruction semantics
    /// (arguments of a call, the result) are not recorded.
    pub first_reads: std::cell::Cell<u16>,
    written: u16,
    pub mem: Mem,
    /// Executed instructions (address, length) on this path.
    pub covered: Vec<(u32, u8)>,
    /// Literal-pool / read-only bytes in executable segments that were read (address, length).
    pub data_covered: Vec<(u32, u8)>,
    flags: Flags,
    /// The APSR's GE flags (bits 19:16) as a 4-bit term, bit `i` that of lane byte `i`: set by
    /// the parallel additions and subtractions, read by SEL (DSP extension).
    ge: T,
    itstate: u8,
    pc: u32,
    /// The pending jump is an interworking branch (BX, BLX, a load into the PC): its target must
    /// have bit 0 set, since M-profile cores fault on a switch to ARM state.
    exchange: bool,
    /// Jump to perform when execution resumes (return of a tail-called external function).
    resume_jump: Option<T>,
    /// Entry points (even addresses, ascending) a computed branch may reach as a known function.
    pub targets: Vec<u32>,
    /// Accesses to volatile objects the source makes on this path, in order; `vol_pos` counts
    /// those the machine code has reproduced so far.
    pub vol: Vec<VolAccess>,
    pub vol_pos: usize,
    vol_err: Option<Stop>,
    /// Addresses of accesses found not to be the source's volatile access number `.0` (see
    /// `volatile_access`).
    vol_apart: Vec<(usize, T)>,
    /// The access `volatile_access` just matched is to this byte of the source's (wider)
    /// bit-field container.
    vol_narrow: Option<u8>,
    /// Stack pointer at entry and the size of the incoming stack arguments above it: the
    /// function owns the stack below `sp0 + stack_top` and nothing above.
    pub sp0: T,
    /// The entry privilege and use of MSP are still known on this path.
    /// Set only at a verified entry. Calls into opaque code, exceptions
    /// and blocks compared by identity invalidate that knowledge.
    pub(crate) privileged_msp: bool,
    pub clobbers: u32,
    pub stack_top: u32,
    /// Address ranges (first, last) of memory-mapped peripherals, where every access is observable.
    pub mmio: Vec<(u32, u32)>,
    /// Constant addresses (address, size) the source accesses through ordinary lvalues.
    pub plain: Vec<(u32, u32)>,
    /// The source's accesses through ordinary lvalues on this path, at any address: (address,
    /// size, a store) (see `CExec::plain_terms`).
    pub plain_terms: Vec<(T, u32, bool)>,
    /// Pointer values the source calls through as an event (a call of unknown code, or in
    /// modular mode of a function compared as a call): a branch to one is that call.
    pub known_indirect: Vec<T>,
    /// A branch to a pointer that is not pinned to one address is a call to unknown code
    /// (the source side does the same) instead of a case split over `targets`.
    pub modular: bool,
    /// Target of the pending call through a pointer to unknown code (`Exit::Call` named
    /// `INDIRECT`, or `NONSECURE` for BLXNS).
    pub indirect: Option<T>,
    /// The floating-point registers a VLSTM saved, for the VLLDM after it.
    pub(crate) vlstm: Option<[T; 32]>,
    /// Binary-to-binary comparison (see `bindiff`): data addresses are translated and data is
    /// read from another image; accesses to peripheral registers are recorded in `io`.
    pub remap: Option<Remap>,
    pub io: Vec<VolAccess>,
    /// Addresses at which a proof segment may end (loop cut points), or that are being watched.
    /// Inline assembly statements compared as blocks (see `c::ast::AsmBlock`): where each
    /// starts, the name of its event, the register of its operand and where execution goes
    /// on.  The block is not executed.  (An address inside a block is there too, under a name
    /// no event has: nothing may jump into the middle of one.)
    pub blocks: std::sync::Arc<Blocks>,
    pub cuts: Vec<u32>,
    /// Cut addresses at which an arrival counts only when the instruction executed just
    /// before is one of those listed (a copy of a loop head that is a boundary of the
    /// source's iterations only where some jumps reach it, see `verify::loops::Cut::m_from`):
    /// an arrival by any other way passes through like any other instruction.
    pub cut_from: Vec<(u32, Vec<u32>)>,
    /// The address of the instruction executed last on this path; None at the start, and
    /// after a region whose two sides were executed at once (where it is one of two).
    via: Option<u32>,
    /// Number of arrivals at cut addresses after which execution stops.
    pub cut_stop: usize,
    /// State at each arrival at a cut address.
    pub cut_snaps: Vec<MachSnap>,
    /// Execution starts at a cut address: the first instruction is not an arrival.
    pub at_start: bool,
    /// Targets of backward jumps taken so far.
    pub back_targets: Vec<u32>,
    /// The instructions of the function's code that lie on no cycle of it, in order (see
    /// `verify::loops::flow::acyclic`): a jump backwards from one of them to another goes
    /// round no loop, and does not end a path prefix at its first backward jump
    /// (`halt_back`).  (It is still noted as a jump back otherwise: as the target of one, the
    /// address is a candidate for a pairing like every other.)  Empty: every jump backwards
    /// ends a path prefix.
    pub acyclic: std::sync::Arc<Vec<u32>>,
    /// Addresses at which a basic block was entered so far: jump targets and what follows a
    /// conditional branch.
    pub leaders: Vec<u32>,
    /// Addresses calls to external code made so far return to.
    pub call_returns: Vec<u32>,
    /// Number of events (calls, system instructions) matched so far; kept by the driver.
    pub nev: u32,
    /// Exploration of a path prefix (`verify::loops`): the number of events after which
    /// the first backward jump ends the path, as an arrival at its target.
    pub halt_back: Option<u32>,
    /// With the function's control flow (each instruction's successors): a backward jump to
    /// an instruction the path has not visited ends such a path only where it closes a cycle
    /// (see `closes_cycle`; with no instruction in it, never).
    pub(crate) halt_graph: Option<std::sync::Arc<std::collections::BTreeMap<u32, Vec<u32>>>>,
    /// The target of the last jump taken: the path ran in a straight line from there.
    run_start: u32,
    /// Targets of backward jumps that do not end such a path (the heads of loops already cut).
    pub halt_avoid: Vec<u32>,
    /// The number of events after which the first backward jump's target is noted in
    /// `first_back` (the path goes on).
    pub watch_back: Option<u32>,
    pub first_back: Option<u32>,
    /// The jump that took `first_back`, and the branch decisions of the path made when it
    /// was taken (`Ctx::pos`).
    pub first_back_from: u32,
    pub(crate) first_back_pos: usize,
    /// A condition of the source, the last new one it branched on before it stopped at a cut
    /// point (see `verify::loops::Lazy::add_copy`), and the other new ones it branched on in
    /// that iteration (`watch_also`).  Once the binary has made a conditional branch on the
    /// first (the same term, either way round, or a test that decides it: `x == 39` taken
    /// says `x != 0`), and each time after that it makes one on another of them it had not
    /// made, `cond_hit` notes (the branch, where it went, the branch decisions made then);
    /// then it follows the binary's jumps, and its branches on what the path had decided,
    /// up to its first branch on something new (`hit_wait`): where the binary has made the
    /// source's decisions of the iteration and is about to test what the next one tests.
    pub watch_cond: Option<T>,
    pub watch_also: Vec<T>,
    pub cond_hit: Option<(u32, u32, usize)>,
    /// Which of `watch_cond` (first) and `watch_also` the binary has made.
    cond_seen: Vec<bool>,
    /// Since `cond_hit` was noted, the binary has made no conditional branch on a condition
    /// the path had not decided: what it does is still the rest of the source's iteration.
    hit_wait: bool,
    /// Since `cond_hit` was last noted, the binary jumped back, and then made a conditional
    /// branch (not on a constant): it went round a loop of its own past that place.
    pub round_after_hit: (bool, bool),
    /// The conditions the source decided in the segment that the path had not decided before
    /// (as the literals that hold, see `c::exec::CExec::iter_lits`): an arrival at a cut
    /// address entered by given ways (`cut_from`) counts only once the binary has made a
    /// conditional branch on each (`need_made`), see `verify::loops`, "Copies of a loop
    /// head entered by jumps".
    pub need: Vec<T>,
    need_made: Vec<bool>,
    /// The literals of the binary's conditional branches in the segment, once `need` is set.
    bin_lits: Vec<T>,
    /// Every conditional branch the binary made in the segment, in order: its condition and
    /// whether it was taken.  Where an arrival at a cut address stands among the decisions
    /// of the path (see `MachSnap::lits` and `verify::loops::loop_pairs`).
    pub branch_lits: Vec<(T, bool)>,
    /// How many conditions of the path condition (`Ctx::pc`) the source's run of the
    /// segment left: the binary's own decisions come after them.
    pub src_known: usize,
    /// How many conditions of the path condition (`Ctx::pc`) held where the segment started,
    /// before the source's decisions in it: with the binary's own decisions (`bin_lits`),
    /// what a decision of the source (`need`) may follow from (a question to the prover, and
    /// a signed test of the source matched by the binary's unsigned ones).  None: only a
    /// decision of the binary's in the same words, or on the same value with a constant,
    /// counts (see `verify::loops`, "One loop of the source, several of the binary", where
    /// it is set).
    pub(crate) need_known: Option<usize>,
    /// The segment ends at the first block the binary enters (by a branch or a jump) once it
    /// has made each of the source's decisions (`need`), or where that block lies on no cycle
    /// of the function, at the first instruction after it that does (`dyn_pending`): an
    /// arrival at a copy of the loop head, by that way (see `verify::loops`, "Copies of a
    /// loop head entered by jumps").
    pub dyn_end: bool,
    /// The binary has made the source's decisions and entered a block since, on code that
    /// lies on no cycle of the function (`acyclic`): the segment ends at the next instruction
    /// that does (see `dyn_end`).
    dyn_pending: bool,
    /// The instruction executed last was a branch or a jump.
    entered: bool,
    /// The store being executed also moves the stack pointer (a push).
    sp_store: bool,
    /// The address and size a load-exclusive marked for a store-exclusive (the local
    /// exclusive monitor), until a store-exclusive, CLREX or call clears it.
    monitor: Option<(T, u8)>,
    /// The store-release at this address has made its barrier (the `release` event, before
    /// the store) and is to make the store when execution resumes there.
    released: Option<u32>,
    /// Accesses to the function's stack since tracing was switched on.
    pub trace: Option<Vec<StackAcc>>,
    /// Address of the code the pending `Exit::Call` calls; None through a pointer to unknown code.
    pub call_addr: Option<u32>,
    /// The machine runs the text of an `asm` statement for the source side: an access to a
    /// peripheral register there has no meaning (rather than being a difference).
    pub asm_text: bool,
    /// Stop on a `mov Rd, pc` requested by an inline assembly statement.
    /// Otherwise PC reads are ordinary arithmetic in the binary.
    pub(crate) match_pc: bool,
    /// With `asm_text`: the text, `start..=end` (its end is where it falls through).  A table
    /// branch, whose target is only known as it runs, must stay in it.
    pub asm_range: (u32, u32),
    /// How often each instruction was executed, when counted.
    pub visits: Option<std::collections::HashMap<u32, u32>>,
    /// Every data access the code makes on the path, in order, when recorded: (address, size
    /// in bytes, a store).  Only complete without merged regions (`Ctx::merge` off): the
    /// accesses of a side run on a copy of the machine are not carried over.
    pub accesses: Option<Vec<(T, u8, bool)>>,
    /// Address of the instruction being executed (of the call, at an `Exit::Call`).
    pub at: u32,
    /// Constant-time obligations of the function being verified (see `crate::ct`).
    pub ct: Option<std::rc::Rc<std::cell::RefCell<crate::ct::Checker>>>,
    /// Executing an arm of a region being merged: stop (`Exit::Cut`) on arrival here.
    join: Option<u32>,
    /// Executing a piece of a region merged as a whole (`merge_dag`): stop (`Exit::Cut`) on
    /// arrival at any of these, but for the first instruction when `skip_stop`.
    stops: Option<std::sync::Arc<HashSet<u32>>>,
    skip_stop: bool,
    /// With `stops`: where the function the region is in returns to, when it is one the
    /// path called (see `merge_dag`).
    dag_ret: Option<u32>,
}

/// Most instructions in a conditional region of the machine code that is merged.
const MAX_REGION_INSNS: usize = 40;

/// Join address standing for "every way through the region returns".
const JOIN_EXIT: u32 = u32::MAX;

/// Where the instruction at `a` continues, as part of a conditional region: its successors
/// and whether it may leave the function (a return).  None for what a merged region cannot
/// contain: calls, backward branches and table branches (unless `back`: whether a backward
/// branch makes a cycle is then for the caller to check), system instructions, IT blocks.
///
/// What this says only chooses the regions that are tried: a region is merged only if each
/// of its ways, executed, arrives where they were to meet (`Machine::run_arm`), so a
/// successor missed here makes a merge fail, not a wrong one.
fn region_step(image: &Image, a: u32, back: bool) -> Option<(Vec<u32>, bool)> {
    if !image.segment_at(a).is_some_and(|s| s.exec) || image.is_data_in_code(a) {
        return None;
    }
    let bytes = image.read(a, 4).or_else(|| image.read(a, 2))?;
    let insn = decode(bytes, a, false)?;
    let next = a.wrapping_add(insn.len as u32);
    Some(match insn.op {
        Op::B { cond: Cond::Al, target } if target > a || back => (vec![target], false),
        Op::B { cond, target } if (target > a || back && target != a) && cond != Cond::Al => {
            (vec![next, target], false)
        }
        Op::Cbz { target, .. } if target > a => (vec![next, target], false),
        // A table that follows the instruction (`tbb [pc, rm]`), as compilers place it: it
        // ends where the code it jumps to begins.
        Op::TableBranch { rn: 15, half, .. } if back => (table_targets(image, a, half)?, false),
        // An IT block, as a whole: its instructions but the last go on to the next one.
        Op::It { .. } if back => {
            let (last, after, _) = it_block(image, a)?;
            match last.op {
                Op::B { target, .. } => (vec![after, target], false),
                Op::Bx { .. } | Op::Load { rt: 15, .. } | Op::Dp { rd: Some(15), .. } => (vec![after], true),
                Op::LoadMulti { regs, .. } if regs & 0x8000 != 0 => (vec![after], true),
                op if plain_op(&op) => (vec![after], false),
                _ => return None,
            }
        }
        Op::B { .. }
        | Op::Cbz { .. }
        | Op::Bl { .. }
        | Op::Blx { .. }
        | Op::TableBranch { .. }
        | Op::It { .. }
        | Op::Bkpt(_)
        | Op::Svc(_)
        | Op::Udf
        | Op::Sys(_)
        | Op::Unsupported(_) => return None,
        Op::Bx { .. } => (Vec::new(), true),
        Op::Load { rt: 15, .. } | Op::Dp { rd: Some(15), .. } => (Vec::new(), true),
        Op::LoadMulti { regs, .. } if regs & 0x8000 != 0 => (Vec::new(), true),
        Op::LoadDual { rt, rt2, .. } if rt == 15 || rt2 == 15 => return None,
        _ => (vec![next], false),
    })
}

/// The IT block whose `IT` instruction is at `a`, if every instruction of it but the last
/// goes on to the next one (`plain_op`): its last instruction, the address after it, the
/// address of the last.
fn it_block(image: &Image, a: u32) -> Option<(Insn, u32, u32)> {
    let insn = decode(image.read(a, 2)?, a, false)?;
    let Op::It { cond, mask } = insn.op else {
        return None;
    };
    // (As `Machine::run` steps through the block.)
    let mut st = (cond as u8) << 4 | (mask & 0xf);
    let mut at = a.wrapping_add(insn.len as u32);
    loop {
        if st & 0xf == 0 {
            return None;
        }
        st = if st & 7 == 0 {
            0
        } else {
            (st & 0xe0) | ((st << 1) & 0x1f)
        };
        if !image.segment_at(at).is_some_and(|s| s.exec) || image.is_data_in_code(at) {
            return None;
        }
        let i = decode(image.read(at, 4).or_else(|| image.read(at, 2))?, at, true)?;
        let next = at.wrapping_add(i.len as u32);
        if st & 0xf == 0 {
            return Some((i, next, at));
        }
        if !plain_op(&i.op) {
            return None;
        }
        at = next;
    }
}

/// An instruction that goes on to the next one: no branch, call, load into the pc or
/// exception, what `region_step` lets a merged region contain.
pub(crate) fn plain_op(op: &Op) -> bool {
    match *op {
        Op::B { .. }
        | Op::Cbz { .. }
        | Op::Bl { .. }
        | Op::Blx { .. }
        | Op::TableBranch { .. }
        | Op::It { .. }
        | Op::Bkpt(_)
        | Op::Svc(_)
        | Op::Udf
        | Op::Sys(_)
        | Op::Unsupported(_)
        | Op::Bx { .. }
        | Op::Load { rt: 15, .. }
        | Op::Dp { rd: Some(15), .. } => false,
        Op::LoadMulti { regs, .. } => regs & 0x8000 == 0,
        Op::LoadDual { rt, rt2, .. } => rt != 15 && rt2 != 15,
        _ => true,
    }
}

/// The address at which the two sides of a conditional branch (continuing at `next` and at
/// `target`) meet again, if what lies between is a few instructions without calls or
/// loops; `JOIN_EXIT` when both sides return from the function within that.  With it,
/// whether the region was found only by letting it branch backward or through a table
/// (`jump_join`): a compare-and-branch tree whose cases the compiler placed out of line
/// and that jump back to where the tree began, or a tree around a table branch.
fn region_join(image: &Image, next: u32, target: u32) -> Option<(u32, bool)> {
    if target > next
        && let Some(j) = region_join_with(image, &[next, target], MAX_REGION_INSNS, false)
    {
        return Some((j, false));
    }
    Some((jump_join(image, &[next, target])?, true))
}

/// The address where the ways `starts` of a computed jump meet again (see `region_join`).
/// The code a `switch` jumps to may branch back to a common exit placed before it, so
/// backward branches are allowed, as long as no instruction between the ways and their
/// meeting point can be reached again from itself.
fn jump_join(image: &Image, starts: &[u32]) -> Option<u32> {
    let cap = MAX_REGION_INSNS + 2 * starts.len();
    region_join_with(image, starts, cap, true)
}

/// Is the code from `starts` up to `join` free of cycles (with at most `cap` instructions)?
/// A depth-first search from the ways, up to the meeting point.
fn acyclic(image: &Image, starts: &[u32], join: u32, cap: usize) -> bool {
    // (0: being searched, 1: done)
    let mut state: HashMap<u32, u8> = HashMap::new();
    let mut stack: Vec<(u32, Vec<u32>)> = Vec::new();
    for &s in starts {
        if s == join || state.contains_key(&s) {
            continue;
        }
        state.insert(s, 0);
        let Some((succs, _)) = region_step(image, s, true) else {
            return false;
        };
        stack.push((s, succs));
        while let Some((a, succs)) = stack.last_mut() {
            let a = *a;
            match succs.pop() {
                None => {
                    state.insert(a, 1);
                    stack.pop();
                }
                Some(n) if n == join => {}
                Some(n) => match state.get(&n) {
                    Some(0) => return false,
                    Some(_) => {}
                    None => {
                        if state.len() > cap {
                            return false;
                        }
                        state.insert(n, 0);
                        let Some((next, _)) = region_step(image, n, true) else {
                            return false;
                        };
                        stack.push((n, next));
                    }
                },
            }
        }
    }
    true
}

/// `region_join` for the ways `starts` a transfer of control may continue at, with at most
/// `cap` instructions between them and the meeting point, and `back` as in `region_step`.
fn region_join_with(image: &Image, starts: &[u32], cap: usize, back: bool) -> Option<u32> {
    // Instructions reachable without passing `stop`, nearest first: (addresses, all of
    // them were found, one of them may leave the function).  None: not a region.
    let reach = |stop: u32, cap: usize| -> Option<(Vec<u32>, bool, bool)> {
        let mut seen: Vec<u32> = Vec::new();
        let mut set: HashSet<u32> = HashSet::new();
        let mut leaves = false;
        let mut queue: std::collections::VecDeque<u32> = starts.iter().copied().collect();
        while let Some(a) = queue.pop_front() {
            if a == stop || set.contains(&a) {
                continue;
            }
            if seen.len() >= cap {
                return Some((seen, false, leaves));
            }
            let (succs, exit) = region_step(image, a, back)?;
            leaves |= exit;
            seen.push(a);
            set.insert(a);
            queue.extend(succs);
        }
        Some((seen, true, leaves))
    };
    let mut near = match reach(JOIN_EXIT, cap) {
        Some(r) => r,
        // Something that cannot be merged lies ahead: there may still be a meeting point
        // before it.
        None => (collect_ahead(image, starts, cap, back), false, true),
    };
    near.0.sort_unstable();
    if !back {
        // Branches in a region only go forward, so the nearest address every way passes
        // is the lowest one that cuts the region off from the function's returns.
        for &j in &near.0 {
            if let Some((_, true, false)) = reach(j, cap) {
                return Some(j);
            }
        }
        return (near.1 && near.2).then_some(JOIN_EXIT);
    }
    // With backward branches the nearest is the one that cuts off the fewest instructions
    // (every other address every way passes lies beyond it), and the code up to it must
    // have no cycle, which a way could go round without ever arriving.
    let mut best: Option<(usize, u32)> = None;
    for &j in &near.0 {
        if let Some((r, true, false)) = reach(j, cap)
            && best.is_none_or(|b| r.len() < b.0)
            && acyclic(image, starts, j, cap)
        {
            best = Some((r.len(), j));
        }
    }
    match best {
        Some((_, j)) => Some(j),
        None => (near.1 && near.2 && acyclic(image, starts, JOIN_EXIT, cap)).then_some(JOIN_EXIT),
    }
}

/// The targets of the table branch at `a` whose table follows it (`tbb [pc, rm]`,
/// `tbh [pc, rm, lsl #1]`), the table taken to end where the first code it jumps to
/// begins.  (For finding regions only, see `region_step`: what the instruction does when
/// it is executed is read off the table as the index selects.)
pub(crate) fn table_targets(image: &Image, a: u32, half: bool) -> Option<Vec<u32>> {
    let base = a.wrapping_add(4);
    let esize = if half { 2u32 } else { 1 };
    let mut end = u32::MAX;
    let mut out: Vec<u32> = Vec::new();
    for i in 0..1024u32 {
        let e = base.wrapping_add(esize * i);
        if e >= end {
            break;
        }
        let b = image.read(e, esize)?;
        let entry = if half {
            u16::from_le_bytes([b[0], b[1]]) as u32
        } else {
            b[0] as u32
        };
        let t = base.wrapping_add(2 * entry);
        if t < e.wrapping_add(esize) {
            // (A byte table of an odd length is followed by a byte of padding.)
            if !half && e.wrapping_add(1) == end {
                break;
            }
            return None;
        }
        end = end.min(t);
        out.push(t);
    }
    if out.is_empty() || out.len() >= 1024 {
        return None;
    }
    out.sort_unstable();
    out.dedup();
    Some(out)
}

/// Addresses ahead of a conditional branch (or computed jump: the ways `starts`) that may be
/// where its sides meet: branch targets and fall-through addresses up to the first
/// instruction a region cannot contain, at most `cap` of them.
fn collect_ahead(image: &Image, starts: &[u32], cap: usize, back: bool) -> Vec<u32> {
    let mut seen: Vec<u32> = Vec::new();
    let mut queue: std::collections::VecDeque<u32> = starts.iter().copied().collect();
    while let Some(a) = queue.pop_front() {
        if seen.contains(&a) || seen.len() >= cap {
            continue;
        }
        seen.push(a);
        if let Some((succs, _)) = region_step(image, a, back) {
            queue.extend(succs);
        }
    }
    seen
}

/// Most instructions in a region merged as a whole (`Machine::merge_dag`).
const MAX_DAG_INSNS: usize = 400;

/// Most places at which the ways through a region merged as a whole may leave it.
const MAX_DAG_EXITS: usize = 8;

/// A region of the machine code without cycles that the ways of a branch run through up to
/// where they leave it (see `Machine::merge_dag`), found from the code alone.
#[derive(Debug)]
pub(crate) struct Dag {
    /// Where the states of the ways are gathered (where the ways start, where two of them
    /// meet, the branches of the region and where those go), in an order in which every
    /// way through the region visits them.
    order: Vec<u32>,
    /// `order` and `exits`: where a piece of a way executed at once stops.
    stops: std::sync::Arc<HashSet<u32>>,
    /// Where the ways leave the region, in ascending order (`JOIN_EXIT`, last: they return
    /// from the function): an instruction a region cannot contain (see `region_step`), the
    /// branch whose ways these are, a loop cut point, or the head of a cycle.
    exits: Vec<u32>,
}

/// The region without cycles that the ways `starts` of the branch at `from` run through
/// before they leave it at one of a few places (see `Dag`), when there is one of at most
/// `MAX_DAG_INSNS` instructions in which ways meet.  `cuts`: loop cut points, where the
/// ways leave it.  Each time a cycle is found its head becomes a place to leave at.
///
/// As with `region_step`, this only chooses what is tried: the ways are executed, and
/// any that goes elsewhere than the region says makes the merge fail.
fn dag_region(image: &Image, from: u32, starts: &[u32], cuts: &[u32]) -> Option<Dag> {
    let mut forced: HashSet<u32> = cuts.iter().copied().collect();
    forced.insert(from);
    for _ in 0..8 {
        // The instructions of the region and their successors; the exits.
        let mut succ: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut exits: Vec<u32> = Vec::new();
        let mut leaves = false;
        let mut queue: std::collections::VecDeque<u32> = starts.iter().copied().collect();
        while let Some(a) = queue.pop_front() {
            if succ.contains_key(&a) || exits.contains(&a) {
                continue;
            }
            match (!forced.contains(&a)).then(|| region_step(image, a, true)).flatten() {
                None => {
                    exits.push(a);
                    if exits.len() > MAX_DAG_EXITS {
                        return None;
                    }
                }
                Some((next, exit)) => {
                    if succ.len() >= MAX_DAG_INSNS {
                        return None;
                    }
                    leaves |= exit;
                    queue.extend(next.iter().copied());
                    succ.insert(a, next);
                }
            }
        }
        // Instructions in an order in which every way visits them (the reverse of the order
        // in which a depth-first search leaves them), or the head of a cycle.
        let mut post: Vec<u32> = Vec::new();
        let mut state: HashMap<u32, bool> = HashMap::new(); // false: on the search's stack
        let mut head = None;
        'search: for &s in starts {
            if !succ.contains_key(&s) || state.contains_key(&s) {
                continue;
            }
            state.insert(s, false);
            let mut stack: Vec<(u32, usize)> = vec![(s, 0)];
            while let Some(&mut (a, ref mut i)) = stack.last_mut() {
                match succ[&a].get(*i).copied() {
                    None => {
                        state.insert(a, true);
                        post.push(a);
                        stack.pop();
                    }
                    Some(n) => {
                        *i += 1;
                        if !succ.contains_key(&n) {
                            continue;
                        }
                        match state.get(&n) {
                            Some(false) => {
                                head = Some(n);
                                break 'search;
                            }
                            Some(true) => {}
                            None => {
                                state.insert(n, false);
                                stack.push((n, 0));
                            }
                        }
                    }
                }
            }
        }
        if let Some(h) = head {
            forced.insert(h);
            continue;
        }
        post.reverse();
        exits.sort_unstable();
        if leaves {
            exits.push(JOIN_EXIT);
        }
        if exits.is_empty() || exits.len() > MAX_DAG_EXITS {
            return None;
        }
        // Where states are gathered, and how many ways reach each instruction (at most
        // `u32::MAX`): merging is worth it only if more ways reach the exits than there are
        // exits.
        let mut ways: HashMap<u32, u64> = HashMap::new();
        for &s in starts {
            *ways.entry(s).or_default() += 1;
        }
        let mut gather: HashSet<u32> = starts.iter().copied().collect();
        let mut into: HashMap<u32, u32> = HashMap::new();
        for &a in &post {
            let w = ways.get(&a).copied().unwrap_or(0);
            let split = is_split(image, a);
            for &n in &succ[&a] {
                let e = ways.entry(n).or_default();
                *e = (*e + w).min(u32::MAX as u64);
                *into.entry(n).or_default() += 1;
                if split {
                    gather.insert(n);
                }
            }
            if split {
                gather.insert(a);
            }
        }
        gather.extend(into.iter().filter(|x| *x.1 >= 2).map(|x| *x.0));
        let out: u64 = (exits.iter())
            .filter(|&&x| x != JOIN_EXIT)
            .map(|x| ways.get(x).copied().unwrap_or(0))
            .sum::<u64>()
            + (post.iter())
                .filter(|a| succ[a].is_empty())
                .map(|a| ways.get(a).copied().unwrap_or(0))
                .sum::<u64>();
        if out <= exits.len() as u64 {
            return None;
        }
        let order: Vec<u32> = post.into_iter().filter(|a| gather.contains(a)).collect();
        let mut stops: HashSet<u32> = order.iter().copied().collect();
        stops.extend(exits.iter().copied().filter(|&x| x != JOIN_EXIT));
        return Some(Dag {
            order,
            stops: std::sync::Arc::new(stops),
            exits,
        });
    }
    None
}

/// Is the instruction at `a` one at which a way through a region divides: a conditional
/// branch, `cbz`/`cbnz`, a table branch?
fn is_split(image: &Image, a: u32) -> bool {
    let Some(insn) = image
        .read(a, 4)
        .or_else(|| image.read(a, 2))
        .and_then(|b| decode(b, a, false))
    else {
        return false;
    };
    match insn.op {
        Op::B { cond, .. } => cond != Cond::Al,
        Op::Cbz { .. } | Op::TableBranch { .. } => true,
        Op::It { .. } => it_block(image, a).is_some_and(|(last, _, _)| !plain_op(&last.op)),
        _ => false,
    }
}

/// A condition as a disjunction of conjunctions of tests (see `Machine::gather`).
type Dnf = Vec<Vec<T>>;

/// Most conjunctions a condition of a state of a region merged as a whole is kept as; past
/// that it is one opaque test.
const MAX_DNF: usize = 256;

fn conj_term(tm: &mut Terms, conj: &[T]) -> T {
    let mut t = tm.tru();
    for &a in conj {
        t = tm.and(t, a);
    }
    t
}

fn dnf_term(tm: &mut Terms, dnf: &Dnf) -> T {
    let mut t = tm.fals();
    for k in dnf {
        let c = conj_term(tm, k);
        t = tm.or(t, c);
    }
    t
}

/// The conjunction of tests `conj`, the same where it holds: where it tests a term equal to
/// a constant, its other tests are of that constant instead (a test that holds then goes,
/// one that fails makes the conjunction impossible: None).
fn simplify_conj(tm: &mut Terms, conj: Vec<T>) -> Option<Vec<T>> {
    let mut map: HashMap<T, T> = HashMap::new();
    for &a in &conj {
        if let Node::Eq(l, k) = *tm.node(a)
            && tm.as_const(k).is_some()
            && tm.as_const(l).is_none()
        {
            if let Some(&k0) = map.get(&l)
                && k0 != k
            {
                return None;
            }
            map.insert(l, k);
        }
    }
    let mut out = Vec::new();
    for &a in &conj {
        let keep = match *tm.node(a) {
            Node::Eq(l, k) if map.get(&l) == Some(&k) => a,
            _ if map.is_empty() => a,
            _ => {
                let mut memo = HashMap::new();
                tm.subst(a, &map, &mut memo)
            }
        };
        match tm.as_const(keep) {
            Some(1) => {}
            Some(_) => return None,
            None => {
                if !out.contains(&keep) {
                    out.push(keep);
                }
            }
        }
    }
    // Tests that bound one term by constants: one that the others make hold goes, one they
    // make fail makes the conjunction impossible.
    let mut i = 0;
    while i < out.len() {
        let Some((l, set)) = bound_test(tm, out[i]) else {
            i += 1;
            continue;
        };
        let mut lo = 0u64;
        let mut hi = crate::term::mask(tm.width(l));
        for (j, &b) in out.iter().enumerate() {
            if j != i
                && let Some((l2, Bound::In(a2, b2))) = bound_test(tm, b)
                && l2 == l
            {
                lo = lo.max(a2);
                hi = hi.min(b2);
            }
        }
        if lo > hi {
            return None;
        }
        let (holds, fails) = match set {
            Bound::In(a, b) => (a <= lo && hi <= b, hi < a || b < lo),
            Bound::Out(a, b) => (hi < a || b < lo, a <= lo && hi <= b),
        };
        if fails {
            return None;
        }
        if holds {
            out.remove(i);
        } else {
            i += 1;
        }
    }
    Some(out)
}

/// The values a test of a term against constants leaves it: within or outside an interval.
#[derive(Clone, Copy)]
enum Bound {
    In(u64, u64),
    Out(u64, u64),
}

/// The term a test bounds and how (`l == k`, `l < k`, `l - c < n` and their negations).
fn bound_test(tm: &Terms, a: T) -> Option<(T, Bound)> {
    let (neg, e) = match *tm.node(a) {
        Node::Not(e) => (true, e),
        _ => (false, a),
    };
    let (l, lo, hi) = match *tm.node(e) {
        Node::Eq(l, k) if tm.as_const(l).is_none() => {
            let k = tm.as_const(k)?;
            (l, k, k)
        }
        Node::Ult(x, n) => {
            let n = tm.as_const(n)?;
            if n == 0 {
                return None;
            }
            match tm.node(x) {
                Node::Sum(ts, c) if ts.len() == 1 && ts[0].1 == 1 => {
                    let m = crate::term::mask(tm.width(x));
                    let start = c.wrapping_neg() & m;
                    let end = start.checked_add(n - 1).filter(|&e| e <= m)?;
                    (ts[0].0, start, end)
                }
                _ if tm.as_const(x).is_none() => (x, 0, n - 1),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some((l, if neg { Bound::Out(lo, hi) } else { Bound::In(lo, hi) }))
}

/// One access to the stack frame.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct StackAcc {
    pub write: bool,
    /// Offset from the entry stack pointer; None when it is not a constant.
    pub off: Option<i64>,
    pub size: u8,
    /// Number of events that preceded the access.
    pub ev: u32,
}

/// The machine state when control reached a cut address.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct MachSnap {
    /// Instruction by which this arrival was reached, if known.
    pub(crate) via: Option<u32>,
    pub pc: u32,
    pub regs: [T; 16],
    pub fregs: [T; 32],
    pub mem: Mem,
    /// Events matched before this arrival.
    pub nev: u32,
    /// Conditional branches made before this arrival (how many of `Machine::branch_lits`).
    pub lits: usize,
}

pub use crate::c::exec::{INDIRECT, VolAccess};

/// Translation of the address of a data access.
pub type AddrMap = std::sync::Arc<dyn Fn(&mut Ctx, T) -> T + Send + Sync>;

/// How a machine that is compared with another machine sees data memory.
#[derive(Clone)]
#[non_exhaustive]
pub struct Remap {
    /// Translation applied to the address of every data access.
    pub addr: AddrMap,
    /// Translation applied to the operands of a comparison: a constant that is a pointer of
    /// this machine's image, as the pointer to the same thing in the common address space.
    pub value: AddrMap,
    /// The image data is read from, in the translated address space.
    pub data: std::sync::Arc<Image>,
}

/// Most targets a computed jump may have (entries of a jump table).
const MAX_JUMP_TARGETS: usize = 512;

/// Most targets of a computed jump whose ways are merged (`Machine::merge_jump`).
const MAX_MERGED_TARGETS: usize = 64;

/// Initial-value function for binary-side memory: constant bytes from read-only image segments when
/// the address is constant (or pinned to one value by the path condition), otherwise a symbolic load.
pub fn image_init<'a>(
    image: &'a Image,
    epoch: u32,
    mut data_covered: Option<&'a mut Vec<(u32, u8)>>,
) -> impl FnMut(&mut Ctx, T, u8) -> T + 'a {
    move |ctx: &mut Ctx, addr: T, size: u8| {
        if ctx.region(addr).is_some() {
            return ctx.tm.load(UNINIT_EPOCH, addr, size);
        }
        let mut cv = ctx.tm.as_const(addr);
        if cv.is_none() {
            let (_, k) = ctx.tm.linear(addr);
            if image.read_const(k as u32, 1).is_some() {
                cv = ctx.unique_value(addr);
            }
        }
        if let Some(a) = cv
            && let Some(bytes) = image.read_const(a as u32, size as u32)
        {
            let mut v = 0u64;
            for (i, &b) in bytes.iter().enumerate() {
                v |= (b as u64) << (8 * i);
            }
            if (image.soft_bounds || image.segment_at(a as u32).is_some_and(|s| s.exec))
                && let Some(dc) = data_covered.as_deref_mut()
            {
                dc.push((a as u32, size));
            }
            return ctx.tm.konst(size * 8, v);
        }
        // Bytes of the image whose contents may change (`Image::set_unknown`), where a report
        // looks at them: a proved path that reads them shows them to be data, though not
        // what they hold.  In every kind of image alike (a word of code declared unknown in
        // an ELF file was listed as set aside where a raw image had it as read), and by what
        // the image records of the bytes made unknown, not by the name of their segment.
        if let Some(a) = cv
            && image.read(a as u32, size as u32).is_some()
            && image.segment_at(a as u32).is_some_and(|s| image.counts_when_read(s))
            && let Some(dc) = data_covered.as_deref_mut()
        {
            dc.push((a as u32, size));
        }
        ctx.input_load(epoch, addr, size)
    }
}

fn load(ctx: &mut Ctx, image: &Image, mem: &Mem, dc: &mut Vec<(u32, u8)>, addr: T, size: u8) -> T {
    let mut init = image_init(image, mem.epoch, Some(dc));
    // Read-only memory is never written: skip the write log (a store through an unknown
    // pointer would otherwise be considered a possible alias of every literal pool).
    if let Some(a) = ctx.tm.as_const(addr)
        && image.read_const(a as u32, size as u32).is_some()
    {
        return init(ctx, addr, size);
    }
    ctx.mem_read(mem, addr, size, &mut init)
}

/// The image's core has no floating-point unit and its calls follow the soft-float
/// standard: the floating-point state is constant (see [`Machine::set_core`]).
/// The value BLXNS leaves in the link register (`FNC_RETURN`): the return address itself is
/// kept on the secure stack, where the non-secure code cannot reach it.
pub(crate) const FNC_RETURN: u32 = 0xfeff_ffff;

pub(crate) fn fp_absent(image: &Image) -> bool {
    image.profile.allows(Need::Fp) == Some(false) && !image.hard_float
}

impl Machine {
    pub fn new(ctx: &mut Ctx, entry: u32, regs: [T; 16]) -> Machine {
        // The stack pointer is a multiple of 4 on every M-profile core, whoever ran before:
        // its bits [1:0] are zero (ARMv6-M, ARMv7-M B1.4.1; ARMv8-M RES0).  Where the entry
        // stack pointer is an input of its own, it is so (a push or pop does not fault, see
        // `align_fault`); a caller that knows more (the procedure call standard's 8 bytes at a
        // public interface) has said so already.
        if matches!(ctx.tm.node(regs[13]), Node::Sym(_)) && ctx.tm.known_zero(regs[13], 0) & 3 != 3 {
            ctx.tm.set_aligned(regs[13], 2);
        }
        let n = ctx.named_sym("flag.n", 1);
        let z = ctx.named_sym("flag.z", 1);
        let c = ctx.named_sym("flag.c", 1);
        let v = ctx.named_sym("flag.v", 1);
        let ge = ctx.named_sym("flag.ge", 4);
        let fregs = std::array::from_fn(|i| ctx.named_sym(&format!("s{i}"), 32));
        let fpflags = fpu::FpFlags::Nzcv(
            ctx.named_sym("fpflag.n", 1),
            ctx.named_sym("fpflag.z", 1),
            ctx.named_sym("fpflag.c", 1),
            ctx.named_sym("fpflag.v", 1),
        );
        Machine {
            asm_text: false,
            match_pc: false,
            asm_range: (0, 0),
            regs,
            fregs,
            fpflags,
            fp_absent: false,
            profile: Profile::ANY,
            trap_why: None,
            align_trap: None,
            sampling: false,
            first_reads: std::cell::Cell::new(0),
            written: 0,
            mem: Mem::default(),
            covered: Vec::new(),
            data_covered: Vec::new(),
            flags: Flags::Nzcv(n, z, c, v),
            ge,
            itstate: 0,
            exchange: false,
            pc: entry & !1,
            resume_jump: None,
            targets: Vec::new(),
            vol: Vec::new(),
            vol_pos: 0,
            vol_err: None,
            vol_apart: Vec::new(),
            vol_narrow: None,
            remap: None,
            io: Vec::new(),
            sp0: regs[13],
            privileged_msp: false,
            clobbers: 0,
            stack_top: 0,
            mmio: Vec::new(),
            plain: Vec::new(),
            plain_terms: Vec::new(),
            known_indirect: Vec::new(),
            modular: false,
            indirect: None,
            vlstm: None,
            blocks: Default::default(),
            cuts: Vec::new(),
            cut_from: Vec::new(),
            via: None,
            cut_stop: usize::MAX,
            cut_snaps: Vec::new(),
            at_start: false,
            back_targets: Vec::new(),
            acyclic: Default::default(),
            leaders: Vec::new(),
            call_returns: Vec::new(),
            nev: 0,
            halt_back: None,
            halt_graph: None,
            run_start: entry & !1,
            halt_avoid: Vec::new(),
            watch_back: None,
            first_back: None,
            first_back_from: 0,
            watch_cond: None,
            watch_also: Vec::new(),
            cond_hit: None,
            cond_seen: Vec::new(),
            hit_wait: false,
            round_after_hit: (false, false),
            need: Vec::new(),
            need_made: Vec::new(),
            bin_lits: Vec::new(),
            branch_lits: Vec::new(),
            src_known: 0,
            need_known: None,
            dyn_end: false,
            dyn_pending: false,
            entered: false,
            first_back_pos: 0,
            sp_store: false,
            monitor: None,
            released: None,
            trace: None,
            call_addr: None,
            join: None,
            stops: None,
            skip_stop: false,
            dag_ret: None,
            visits: None,
            accesses: None,
            at: entry & !1,
            ct: None,
        }
    }

    /// Values the time of the current instruction or the address it accesses depends on, for
    /// a run that records them (`Ctx::observed`): an address, the index of a table branch,
    /// the target of a computed jump, the operands of a division, of a long multiplication
    /// or of floating-point arithmetic (whatever the core: more than its timing model needs).
    pub(crate) fn observe(ctx: &mut Ctx, values: &[T]) {
        if let Some(o) = &mut ctx.observed {
            o.extend_from_slice(values);
        }
    }

    /// `t`, used by the current instruction as `what` says, must not depend on secrets.
    fn ct_require(&self, ctx: &mut Ctx, t: T, show: crate::ct::Show, what: &dyn Fn() -> String) {
        Self::observe(ctx, &[t]);
        if let Some(ct) = &self.ct {
            ct.borrow_mut().require(ctx, t, self.pc, show, what);
        }
    }

    /// The condition `c` of a conditional branch to `target` (else `next`), in a function
    /// checked as constant time: proved independent of the secrets, unless one arm only leads
    /// to a function declared not to return (see `ct::Checker::fatal_condition`).  Returns
    /// that arm (`true`: the target) when there is one.
    fn ct_branch(
        &self,
        ctx: &mut Ctx,
        image: &Image,
        c: T,
        target: u32,
        next: u32,
        what: &dyn Fn() -> String,
    ) -> Option<bool> {
        let ct = self.ct.as_ref()?;
        let spec = ct.borrow().spec().clone();
        let fatal = (spec.leads_to_noreturn(image, target).map(|n| (true, n)))
            .or_else(|| spec.leads_to_noreturn(image, next).map(|n| (false, n)));
        match &fatal {
            Some((_, name)) if ct.borrow_mut().fatal_condition(ctx, c, name) => {}
            _ => ct.borrow_mut().require_branch(ctx, c, self.pc, what),
        }
        fatal.map(|f| f.0)
    }

    /// The path took `arm` of a branch whose arm `fatal` only leads to a function declared not
    /// to return: nothing on it after this bears on a constant-time claim.  (Not inside a
    /// region whose arms are merged, which runs both.)
    fn ct_took(&self, ctx: &Ctx, fatal: Option<bool>, arm: bool) {
        if let Some(ct) = &self.ct
            && fatal == Some(arm)
            && ctx.guards.is_empty()
        {
            ct.borrow_mut().set_failing();
        }
    }

    /// Execute an instruction of an IT block whose condition `c` depends on secrets as a select:
    /// both outcomes take the same time, and the path does not fork on a secret.
    fn predicated(&mut self, ctx: &mut Ctx, image: &Image, insn: Insn, c: T) -> R<()> {
        let (regs, flags, ge) = (self.regs, self.flags, self.ge);
        let flow = self.exec(ctx, image, insn)?;
        if let Some(e) = self.vol_err.take() {
            return Err(e);
        }
        if !matches!(flow, Flow::Next) {
            return Err(Stop::Unsupported(format!(
                "conditional `{insn}` at {:#x} transfers control",
                self.pc
            )));
        }
        for (r, &old) in regs.iter().enumerate() {
            if self.regs[r] != old {
                self.regs[r] = ctx.tm.ite(c, self.regs[r], old);
            }
        }
        // (A stack pointer moved where `c` holds: see `release_stack`.)
        if self.regs[13] != regs[13] {
            self.release_stack(ctx, regs[13])?;
        }
        if self.flags != flags {
            let new = self.nzcv(ctx);
            self.flags = flags;
            let old = self.nzcv(ctx);
            let tm = &mut ctx.tm;
            self.flags = Flags::Nzcv(
                tm.ite(c, new.0, old.0),
                tm.ite(c, new.1, old.1),
                tm.ite(c, new.2, old.2),
                tm.ite(c, new.3, old.3),
            );
        }
        if self.ge != ge {
            self.ge = ctx.tm.ite(c, self.ge, ge);
        }
        Ok(())
    }

    fn trace_stack(&mut self, ctx: &mut Ctx, addr: T, size: u8, write: bool) {
        if self.trace.is_none() || ctx.region(addr) != ctx.region(self.sp0) {
            return;
        }
        let off = self
            .stack_off(ctx, addr)
            .and_then(|off| ctx.tm.as_const(off))
            .map(|d| d as u32 as i32 as i64);
        let ev = self.nev;
        if let Some(t) = &mut self.trace {
            t.push(StackAcc { write, off, size, ev });
        }
    }

    /// Replace the condition flags by unknown values.
    /// The terms the condition flags are made of: equal before and after means no
    /// instruction in between set them.
    pub fn flags_id(&self) -> [T; 4] {
        match self.flags {
            Flags::Cmp(a, b) => [a, b, T::MAX, T::MAX],
            Flags::Cmp64(a, b) => [a, b, T::MAX, T::MAX - 2],
            Flags::Fcmp(a, b) => [a, b, T::MAX, T::MAX - 1],
            Flags::Nzcv(n, z, c, v) => [n, z, c, v],
        }
    }

    /// The terms the floating-point flags (FPSCR.NZCV) are made of, as [`Machine::flags_id`]
    /// gives those of the condition flags (`T::MAX` where there is none).
    pub fn fpflags_id(&self) -> [T; 4] {
        match self.fpflags {
            fpu::FpFlags::Cmp(a, b) => [a, b, T::MAX, T::MAX],
            fpu::FpFlags::Nzcv(n, z, c, v) => [n, z, c, v],
        }
    }

    /// The term the GE flags are.
    pub(crate) fn ge_id(&self) -> T {
        self.ge
    }

    pub fn havoc_flags(&mut self, ctx: &mut Ctx, tag: &str) {
        let mut f = |what: &str| ctx.named_sym(&format!("{tag}.flag.{what}"), 1);
        self.flags = Flags::Nzcv(f("n"), f("z"), f("c"), f("v"));
        self.ge = ctx.named_sym(&format!("{tag}.flag.ge"), 4);
        if self.fp_absent {
            return;
        }
        let mut f = |what: &str| ctx.named_sym(&format!("{tag}.fpflag.{what}"), 1);
        self.fpflags = fpu::FpFlags::Nzcv(f("n"), f("z"), f("c"), f("v"));
    }

    /// Execute for the core the image is for (its build attributes, or `--cpu` / `--fpu`).
    pub fn set_profile(&mut self, image: &Image) {
        self.profile = image.profile;
    }

    /// [`Machine::set_profile`], and where the core has no floating-point unit and the image
    /// uses the base procedure call standard (soft float), the floating-point registers and
    /// flags become constants that calls leave alone, rather than unknowns made afresh at
    /// every call (twenty per call, which the loop analysis then carries as locations).
    ///
    /// Why that changes no verdict: the values of state nothing reads do not matter.  On such
    /// a core every instruction of the floating-point unit traps (NOCP, or HardFault on
    /// ARMv6-M) before it reads or writes anything: the executor refuses any instruction the
    /// profile does not allow (`lacking`), merged IT-block instructions included (see `run`).
    /// And with the soft-float standard no argument, result or callee-saved value lives in
    /// those registers: the driver reads them only for the hard-float standard
    /// (`hardfp`, `Job::hard`).  So no comparison, branch, address or value of the run can
    /// depend on them, and constants are as good as unknowns.  (Nor are they compared at the
    /// return as callee-saved registers: the core has no s16-s31 for a caller to find changed.)
    pub(crate) fn set_core(&mut self, ctx: &mut Ctx, image: &Image) {
        self.set_profile(image);
        if fp_absent(image) {
            self.fp_absent = true;
            let zero = ctx.tm.konst(32, 0);
            self.fregs = [zero; 32];
            let f = ctx.tm.fals();
            self.fpflags = fpu::FpFlags::Nzcv(f, f, f, f);
        }
    }

    /// The floating-point state is constant (see [`Machine::set_core`]).
    pub(crate) fn fp_absent(&self) -> bool {
        self.fp_absent
    }

    /// An instruction the core lacks, whose condition passed: the core faults (UsageFault
    /// UNDEFINSTR or NOCP; HardFault on ARMv6-M), which is a trap.  When it is not known
    /// whether the core has the instruction, the path cannot be followed.
    fn lacking(&mut self, need: Need, what: &str) -> R<Exit> {
        let why = format!("instruction `{what}` at {:#x} {}", self.pc, self.profile.refusal(need));
        if self.profile.allows(need) == Some(false) {
            self.trap_why = Some(why);
            Ok(Exit::Trap)
        } else {
            Err(Stop::Unsupported(why))
        }
    }

    pub fn read32(&mut self, ctx: &mut Ctx, image: &Image, addr: T) -> T {
        load(ctx, image, &self.mem, &mut self.data_covered, addr, 4)
    }

    /// The word at `addr` as memory holds it, without counting it as read by the code.
    pub fn peek32(&self, ctx: &mut Ctx, image: &Image, addr: T) -> T {
        load(ctx, image, &self.mem, &mut Vec::new(), addr, 4)
    }

    /// The driver is about to read these registers (bit per register) on the code's behalf:
    /// the arguments of a call.
    pub fn note_read(&self, mask: u16) {
        self.first_reads.set(self.first_reads.get() | mask & !self.written);
    }

    /// Address at which execution continues after the current exit.
    pub fn resume_pc(&self) -> u32 {
        self.pc
    }

    /// Nothing is pending that the registers, the flags and memory do not hold: no IT block,
    /// no jump to resume, no reservation of the exclusive monitor, no region being merged.
    /// A state that a loop head's generalisation (`verify::code_keeps`) may stand for.
    pub fn plain_state(&self) -> bool {
        self.itstate & 0xf == 0 && self.resume_jump.is_none() && self.monitor.is_none() && self.join.is_none()
    }

    /// At a call (`Exit::Call`): nothing is pending but the jump to resume of a tail call,
    /// which the call's return makes (a call clears the exclusive monitor).
    pub fn plain_call(&self) -> bool {
        self.itstate & 0xf == 0 && self.join.is_none()
    }

    /// Continue at `pc` in a state of which only `regs` and `mem` are known: the flags and
    /// the floating-point registers and flags are fresh unknowns named after `tag`.
    pub fn enter_generalised(&mut self, ctx: &mut Ctx, pc: u32, regs: [T; 16], mem: Mem, tag: &str) {
        let mut f = |what: &str, w: u8| ctx.named_sym(&format!("{tag}.{what}"), w);
        self.flags = Flags::Nzcv(f("n", 1), f("z", 1), f("c", 1), f("v", 1));
        self.ge = f("ge", 4);
        if !self.fp_absent {
            self.fpflags = fpu::FpFlags::Nzcv(f("fpn", 1), f("fpz", 1), f("fpc", 1), f("fpv", 1));
            for (i, r) in self.fregs.iter_mut().enumerate() {
                *r = ctx.named_sym(&format!("{tag}.s{i}"), 32);
            }
        }
        self.regs = regs;
        self.mem = mem;
        self.pc = pc & !1;
        self.at = pc & !1;
        self.itstate = 0;
        self.resume_jump = None;
        self.monitor = None;
    }

    /// At a call (`Exit::Call`): run the callee's code at `addr` on this path instead of
    /// taking the call as an event.  The call instruction set LR to its return address (a
    /// call), or LR is the one a tail call leaves the callee (the jump to resume is dropped:
    /// the callee's return makes it).
    pub fn follow_call(&mut self, addr: u32) {
        self.resume_jump = None;
        self.pc = addr & !1;
    }

    /// Continue at `addr` after a helper routine that preserves every register except LR and the flags.
    pub fn resume_at(&mut self, ctx: &mut Ctx, k: usize, addr: u32) {
        let clob = |ctx: &mut Ctx, what: &str, w: u8| ctx.event_sym(&format!("clob{k}.{what}"), w);
        self.regs[14] = clob(ctx, "lr", 32);
        self.regs[12] = clob(ctx, "r12", 32);
        self.written |= 1 << 12 | 1 << 14;
        let (n, z, c, v) = (
            clob(ctx, "n", 1),
            clob(ctx, "z", 1),
            clob(ctx, "c", 1),
            clob(ctx, "v", 1),
        );
        self.flags = Flags::Nzcv(n, z, c, v);
        self.ge = clob(ctx, "ge", 4);
        self.resume_jump = None;
        self.pc = addr;
        self.forget_below_sp(ctx);
    }

    pub fn finish_call(&mut self, ctx: &mut Ctx, k: usize, lo: Option<T>, hi: Option<T>) {
        let clob = |ctx: &mut Ctx, what: &str, w: u8| ctx.event_sym(&format!("clob{k}.{what}"), w);
        self.regs[0] = lo.unwrap_or_else(|| clob(ctx, "r0", 32));
        self.regs[1] = hi.unwrap_or_else(|| clob(ctx, "r1", 32));
        self.regs[2] = clob(ctx, "r2", 32);
        self.regs[3] = clob(ctx, "r3", 32);
        self.regs[12] = clob(ctx, "r12", 32);
        self.regs[14] = clob(ctx, "lr", 32);
        self.written |= 0xf | 1 << 12 | 1 << 14;
        let (n, z, c, v) = (
            clob(ctx, "n", 1),
            clob(ctx, "z", 1),
            clob(ctx, "c", 1),
            clob(ctx, "v", 1),
        );
        self.flags = Flags::Nzcv(n, z, c, v);
        // (The GE flags too: the procedure call standard has no callee keep them.)
        self.ge = clob(ctx, "ge", 4);
        self.clobber_fp(ctx, k);
        self.forget_below_sp(ctx);
        self.monitor = None;
    }

    /// A callee (or an interrupt) may overwrite the stack below the stack pointer: what the
    /// binary stored there before a call is gone when the call returns.  Plain stores are
    /// rewritten in place (below); stores through a pointer of unknown target and ranges of
    /// unknown contents that may lie there are hidden as a whole (`forget_unplaced_below_sp`).
    fn forget_below_sp(&mut self, ctx: &mut Ctx) {
        self.forget_unplaced_below_sp(ctx);
        let Some(sp) = ctx.tm.const_diff(self.regs[13], self.sp0) else {
            self.forget_below_dynamic_sp(ctx);
            return;
        };
        let sp = sp as u32 as i32 as i64;
        let sp0 = self.sp0;
        let Some(key) = ctx.region(sp0) else { return };
        let Some(log) = self.mem.private.get_mut(&key) else {
            return;
        };
        for w in log.iter_mut() {
            if w.guard.is_none()
                && w.havoc.is_none()
                && let Some(d) = ctx.tm.const_diff(w.addr, sp0)
                && (d as u32 as i32 as i64) < sp
            {
                self.clobbers += 1;
                // Bytes of the entry still above the stack pointer keep their value.  (The
                // others are unknown each on its own: one fresh value as wide as they are,
                // not a byte repeated, which would hold them equal.)
                let d = d as u32 as i32 as i64;
                let keep = (d + w.size as i64 - sp).clamp(0, w.size as i64) as u8;
                let dead = w.size - keep;
                let mut v = ctx.event_sym(&format!("clob.stack{}", self.clobbers), dead * 8);
                if keep > 0 {
                    let hi = ctx.tm.extract(w.val, dead * 8, keep * 8);
                    v = ctx.tm.concat(hi, v);
                }
                w.val = v;
            }
        }
    }

    /// The same when the stack pointer is at a computed distance from its value at entry (after
    /// `alloca` or the allocation of a variable-length array): a stored value survives only if
    /// its address is proved to be at or above the stack pointer.
    fn forget_below_dynamic_sp(&mut self, ctx: &mut Ctx) {
        let (sp, sp0) = (self.regs[13], self.sp0);
        let Some(key) = ctx.region(sp0) else { return };
        let Some(log) = self.mem.private.get(&key) else {
            return;
        };
        let addrs: Vec<T> = log
            .iter()
            .filter(|w| w.guard.is_none() && w.havoc.is_none())
            .map(|w| w.addr)
            .collect();
        let psp = self.frame_pos(ctx, sp);
        // Addresses at constant offsets: one proof for the lowest covers them all.
        let lowest = addrs
            .iter()
            .filter_map(|&a| ctx.tm.const_diff(a, sp0).map(|d| d as u32 as i32 as i64))
            .min();
        let fixed_safe = match lowest {
            Some(d) => {
                let p = ctx.tm.konst(32, (FRAME as i64 + d) as u64);
                let ok = ctx.tm.ule(psp, p);
                ctx.check(ok).is_ok()
            }
            None => true,
        };
        let mut verdict: HashMap<T, bool> = HashMap::new();
        for a in addrs {
            if verdict.contains_key(&a) {
                continue;
            }
            let safe = if ctx.tm.const_diff(a, sp0).is_some() && fixed_safe {
                true
            } else {
                let p = self.frame_pos(ctx, a);
                let ok = ctx.tm.ule(psp, p);
                ctx.check(ok).is_ok()
            };
            verdict.insert(a, safe);
        }
        let Some(log) = self.mem.private.get_mut(&key) else {
            return;
        };
        for w in log.iter_mut() {
            if w.guard.is_none() && w.havoc.is_none() && verdict.get(&w.addr) == Some(&false) {
                self.clobbers += 1;
                w.val = ctx.event_sym(&format!("clob.stack{}", self.clobbers), w.size * 8);
            }
        }
    }

    /// `forget_below_sp` for the entries of the stack's log that are not plain stores at an
    /// address of their own: a store through a pointer of unknown target (which lands, if in
    /// this memory, inside the object of its guard, at or above the object's start) and a
    /// range of unknown contents (from its base up).  Where one of them may start below the
    /// stack pointer, everything below the stack pointer (the 2^31 bytes under it) is laid
    /// over with unknown contents of its own (memory `CLOBBERED_MEM` at a fresh base, as in
    /// `release_stack`), newer than every entry, so no read finds what such an entry held
    /// there.  Bytes at or above the stack pointer are apart from that range.  (The ranges
    /// the stack pointer released, `release_stack`, are unknown already; what lies under
    /// them is what this forgets, for the reads that see through them.)  An entry is left
    /// alone only where its start is shown at or above the stack pointer: at known offsets,
    /// or by the prover in frame positions, as `forget_below_dynamic_sp` does.
    fn forget_unplaced_below_sp(&mut self, ctx: &mut Ctx) {
        let (sp, sp0) = (self.regs[13], self.sp0);
        let Some(key) = ctx.region(sp0) else { return };
        let Some(log) = self.mem.private.get(&key) else {
            return;
        };
        let starts: Vec<T> = log
            .iter()
            .filter_map(|w| match (w.guard, w.havoc) {
                (_, Some(_)) if released(w) => None,
                (Some((gb, _)), _) => Some(gb),
                (None, Some(_)) => Some(w.addr),
                (None, None) => None,
            })
            .collect();
        if starts.is_empty() {
            return;
        }
        let spd = ctx.tm.const_diff(sp, sp0).map(|d| d as u32 as i32 as i64);
        let mut seen = HashSet::new();
        let mut below = false;
        for a in starts {
            if !seen.insert(a) {
                continue;
            }
            let above = match (spd, ctx.tm.const_diff(a, sp0)) {
                (Some(s), Some(d)) => d as u32 as i32 as i64 >= s,
                _ => {
                    let (psp, pa) = (self.frame_pos(ctx, sp), self.frame_pos(ctx, a));
                    let ok = ctx.tm.ule(psp, pa);
                    ctx.check(ok).is_ok()
                }
            };
            if !above {
                below = true;
                break;
            }
        }
        if below {
            self.clobbers += 1;
            let canon = ctx.event_sym(&format!("clob.under{}", self.clobbers), 32);
            let base = ctx.tm.add_const(sp, 0x8000_0000);
            let size = ctx.tm.konst(32, 0x8000_0000);
            ctx.mem_havoc(&mut self.mem, base, size, CLOBBERED_MEM, canon);
        }
    }

    /// The stack pointer moved, from `old` to where it is now.  Where it rose, the bytes
    /// between the two are below it now: from then on an exception may push its frame over
    /// them at any time (ARMv7-M B1.5.6, ARMv6-M B1.5.6, ARMv8-M B3.19: the frame is stored
    /// below the stack pointer the exception finds), so once the stack pointer comes back
    /// down over them they hold whatever the handler left, not what the code stored there.
    /// The model makes them so at the rise: each of those bytes is unknown from here on.
    ///
    /// Why this is enough.  The bytes below the stack pointer are the only ones an
    /// exception overwrites; a byte joins them only when the stack pointer rises past it,
    /// which is here (every instruction that writes the stack pointer comes through `run`
    /// or `predicated`).  A store made to it afterwards, while it is below the stack pointer
    /// (a hazard, `check_above_sp`) or once the stack pointer is back below it, is newer
    /// than the release and read as any store.
    ///
    /// The bytes passed are covered by a range of unknown contents (`Ctx::mem_havoc`):
    /// memory `RELEASED_MEM` read from a fresh base of its own, which nothing else reads
    /// from (should another read alias it, the proof holds for the contents chosen apart as
    /// well, so for every content).  It hides every older store and range, and never-written
    /// bytes too (two reads of one uninitialised byte would otherwise be equal across the
    /// release).  Where the distance moved is not a known constant its length is the
    /// distance where the stack pointer rose and zero where it fell.
    ///
    /// A read below the stack pointer is a hazard, verified in the model in which no
    /// exception is taken (see `check_above_sp`): it reads through these ranges (`rd_mem`),
    /// finding what was stored before the release, as before this was modelled.  Every
    /// other read finds the unknown bytes.
    ///
    /// A stack pointer that leaves the function's stack (not at an offset from the entry
    /// one) cannot be followed: unsupported.
    fn release_stack(&mut self, ctx: &mut Ctx, old: T) -> R<()> {
        let new = self.regs[13];
        if new == old {
            return Ok(());
        }
        let sp0 = self.sp0;
        // (A machine started at a stack pointer that is a known number has no function stack
        // at all: the stack is plain memory, no access is checked against the stack pointer
        // (`check_above_sp`) and no call forgets what lies below it (`forget_below_sp`).  It
        // is the bare instruction set without exceptions, which the executor's own tests
        // compare with QEMU's.  The verifier never starts one: its entry stack pointer is
        // always a private base (`SP0`), and an inline asm text's starts at unknown values
        // (and refuses every instruction that names the stack pointer).  So a move between two
        // known numbers is followed as the instruction set defines it; any other move off the
        // function's stack is refused below.)
        if ctx.tm.as_const(sp0).is_some() && ctx.tm.as_const(old).is_some() && ctx.tm.as_const(new).is_some() {
            return Ok(());
        }
        if self.stack_off(ctx, old).is_none() || self.stack_off(ctx, new).is_none() {
            return Err(Stop::Unsupported(format!(
                "instruction at {:#x} moves the stack pointer off the function's stack",
                self.pc
            )));
        }
        if ctx.region(sp0).is_none() {
            return Err(Stop::Unsupported(format!(
                "instruction at {:#x} moves a stack pointer of no known stack",
                self.pc
            )));
        }
        // (A move by a known distance: down, nothing to do; up, that many bytes.)
        if let Some(d) = ctx.tm.const_diff(new, old)
            && d as u32 as i32 <= 0
        {
            return Ok(());
        }
        // (Frame positions are in the order of the addresses while both stack pointers lie
        // in one stretch of the address space that does not wrap: the old one at most
        // `FRAME` bytes below the entry one and less than 2^30 above it, the new one
        // anywhere above it.  Where the old one may lie outside that, the stack pointer is
        // taken as possibly risen: the range released is then the distance as it is, which
        // forgets more than was released, never less.)
        let rise = match ctx.tm.const_diff(new, old) {
            Some(_) => ctx.tm.tru(),
            None => {
                let (po, pn) = (self.frame_pos(ctx, old), self.frame_pos(ctx, new));
                let up = ctx.tm.ult(po, pn);
                let lim = ctx.tm.konst(32, FRAME + (1 << 30));
                let sane = ctx.tm.ult(po, lim);
                let odd = ctx.tm.not(sane);
                ctx.tm.or(up, odd)
            }
        };
        let fell = ctx.tm.not(rise);
        if ctx.tm.is_true(fell) || ctx.implied(fell) {
            return Ok(());
        }
        let dist = ctx.tm.sub(new, old);
        let size = if ctx.tm.is_true(rise) || ctx.implied(rise) {
            dist
        } else {
            let zero = ctx.tm.konst(32, 0);
            ctx.tm.ite(rise, dist, zero)
        };
        self.release_havoc(ctx, old, size);
        Ok(())
    }

    /// `release_stack` by a range of unknown contents of `size` bytes at `base`.
    fn release_havoc(&mut self, ctx: &mut Ctx, base: T, size: T) {
        self.clobbers += 1;
        let canon = ctx.event_sym(&format!("released{}", self.clobbers), 32);
        ctx.mem_havoc(&mut self.mem, base, size, RELEASED_MEM, canon);
    }

    /// Position of a stack address in the span the function may own: its distance from
    /// `FRAME` bytes below the entry stack pointer.
    fn frame_pos(&self, ctx: &mut Ctx, a: T) -> T {
        let d = ctx.tm.sub(a, self.sp0);
        ctx.tm.add_const(d, FRAME)
    }

    /// The base of the function's stack: the private base the entry stack pointer is at an
    /// offset from.  That is `sp0` itself, except where the low bits of the stack pointer
    /// are taken case by case (`sp_phase` in `verify`): `sp0` is then that base plus a
    /// known phase.
    fn stack_base(&self, ctx: &mut Ctx) -> Option<T> {
        ctx.private_split(self.sp0).map(|(b, _)| b)
    }

    /// `x - sp0` where `x` is an address on the function's stack (at an offset from the
    /// stack's base, `stack_base`, which mentions no private base), else None.  Offsets
    /// from the entry stack pointer, not from the base, whatever the phase: every check
    /// against the stack pointer (`const_diff(sp, sp0)`, `frame_pos`) measures from `sp0`.
    fn stack_off(&self, ctx: &mut Ctx, x: T) -> Option<T> {
        let root = self.stack_base(ctx)?;
        let (b, _) = ctx.private_split(x)?;
        (b == root).then(|| ctx.tm.sub(x, self.sp0))
    }

    /// `(x >> k) << k` for an address `x` in the frame: the entry stack pointer is a multiple
    /// of 8, so rounding down rounds the offset.  (Compilers align a stack pointer they moved
    /// by a computed amount; without this the result no longer reads as a frame address.)
    /// The offset rounded is the one from the stack's base (`stack_base`), itself a multiple
    /// of 8: the entry stack pointer where no phase is taken, a multiple of `2^bits`
    /// (`bits` >= 4) where one is (`sp_phase` in `verify`).
    fn realign(&self, ctx: &mut Ctx, x: T, k: u8) -> Option<T> {
        if !(1..=3).contains(&k) {
            return None;
        }
        let (base, off) = ctx.private_split(x)?;
        if Some(base) != self.stack_base(ctx) {
            return None;
        }
        let hi = ctx.tm.extract(off, k, 32 - k);
        let lo = ctx.tm.konst(k, 0);
        let off = ctx.tm.concat(hi, lo);
        Some(ctx.tm.add(base, off))
    }

    /// Rewrite the parts `((x >> k) << k)` of a sum whose `x` is a frame address.
    fn realigned(&self, ctx: &mut Ctx, t: T) -> T {
        let (terms, k0) = ctx.tm.linear(t);
        let mut rest = Vec::with_capacity(terms.len());
        let mut found = Vec::new();
        for (x, c) in terms {
            let k = c.trailing_zeros() as u8;
            let inner = match ctx.tm.node(x) {
                Node::ZExt(e) if c == 1 << k && (1..=3).contains(&k) => match ctx.tm.node(*e) {
                    Node::Extract(y, lo) if *lo == k && ctx.tm.width(*e) == 32 - k => Some(*y),
                    _ => None,
                },
                _ => None,
            };
            match inner.and_then(|y| self.realign(ctx, y, k)) {
                Some(r) => found.push(r),
                None => rest.push((x, c)),
            }
        }
        if found.is_empty() {
            return t;
        }
        let mut out = ctx.tm.mk_sum(32, rest, k0);
        for r in found {
            out = ctx.tm.add(out, r);
        }
        out
    }

    /// A store into the stack must stay inside what the function owns: its own frame and its
    /// incoming stack arguments.
    fn check_stack_write(&mut self, ctx: &mut Ctx, addr: T, size: u8) {
        if self.vol_err.is_some() {
            return;
        }
        // (Offset from the entry stack pointer, whatever the phase: see `stack_off`.)
        let Some(off) = self.stack_off(ctx, addr) else {
            return;
        };
        let top = self.stack_top as i64;
        let err = match ctx.tm.as_const(off) {
            Some(d) => {
                let d = d as u32 as i32 as i64;
                // (the same bound as for a computed offset below: an address a gigabyte away
                // from the stack pointer is not in the frame, whichever way it is reached)
                (d + size as i64 > top || d < -(1 << 20)).then(|| Stop::Mismatch(
                    format!(
                        "binary stores {size} byte(s) at offset {d} from its entry stack pointer, outside its own frame (instruction at {:#x})",
                        self.pc
                    ),
                    None,
                ))
            }
            None => {
                // off + FRAME < FRAME + top - size + 1, unsigned: within [-FRAME, top - size].
                let lhs = ctx.tm.add_const(off, FRAME);
                let lim = ctx.tm.konst(32, (FRAME as i64 + top - size as i64 + 1) as u64);
                let ok = ctx.tm.ult(lhs, lim);
                match ctx.check(ok) {
                    Ok(()) => None,
                    Err(Some(env)) => Some(Stop::Mismatch(
                        format!(
                            "binary stores {size} byte(s) at {} which may lie in its caller's frame (instruction at {:#x})",
                            ctx.tm.show(addr),
                            self.pc
                        ),
                        Some(env),
                    )),
                    Err(None) => Some(Stop::Inconclusive(
                        "store through a computed stack address: prover gave up".into(),
                    )),
                }
            }
        };
        if let Some(e) = err {
            self.vol_err = Some(e);
            return;
        }
        let _ = self.check_above_sp(ctx, addr, size, true);
    }

    /// An access to the stack should be at or above the stack pointer: the procedure call
    /// standard gives a function nothing below it, and an interrupt may overwrite what is
    /// there at any time.  (An instruction that stores and moves the stack pointer at once, a
    /// push, is exempt.)
    ///
    /// Between two calls and with no exception taken, memory below the stack pointer holds
    /// what was stored there like any other, and that is how the model runs it: such an
    /// access does not make the binary compute anything else than the source, so it is
    /// recorded as a hazard next to the verdict.  With `strict_stack` it is a difference.
    /// What is below the stack pointer does not survive a call either way
    /// (`forget_below_sp`), and what a callee must be able to reach has to be above it.
    /// Nor does it survive for a read made once the stack pointer is back below it
    /// (`release_stack`).  True if the access was recorded as a hazard.
    fn check_above_sp(&mut self, ctx: &mut Ctx, addr: T, size: u8, write: bool) -> bool {
        if self.vol_err.is_some() || self.sp_store {
            return false;
        }
        // (Offset from the entry stack pointer, whatever the phase: see `stack_off`.)
        let Some(off) = self.stack_off(ctx, addr) else {
            return false;
        };
        let sp = self.regs[13];
        let verb = if write { "stores" } else { "reads" };
        let hazard = crate::sym::Hazard {
            pc: self.pc,
            size,
            write,
        };
        if let (Some(d), Some(spd)) = (ctx.tm.as_const(off), ctx.tm.const_diff(sp, self.sp0)) {
            let (d, spd) = (d as u32 as i32, spd as u32 as i32);
            if d < spd && !ctx.limits.strict_stack {
                ctx.hazards.insert(hazard);
                return true;
            } else if d < spd {
                self.vol_err = Some(Stop::Mismatch(
                    format!(
                        "binary {verb} {size} byte(s) at offset {d} from its entry stack pointer, below its stack pointer (at offset {spd}; instruction at {:#x})",
                        self.pc
                    ),
                    None,
                ));
            }
            return false;
        }
        let (psp, pa) = (self.frame_pos(ctx, sp), self.frame_pos(ctx, addr));
        let ok = ctx.tm.ule(psp, pa);
        match ctx.check(ok) {
            Ok(()) => {}
            Err(_) if !ctx.limits.strict_stack => {
                // Not shown to be at or above the stack pointer.
                ctx.hazards.insert(hazard);
                return true;
            }
            Err(Some(env)) => {
                self.vol_err = Some(Stop::Mismatch(
                    format!(
                        "binary {verb} {size} byte(s) at {} which may lie below its stack pointer {} (instruction at {:#x})",
                        ctx.tm.show(addr),
                        ctx.tm.show(sp),
                        self.pc
                    ),
                    Some(env),
                ));
            }
            Err(None) => {
                self.vol_err = Some(Stop::Inconclusive(
                    "access relative to a computed stack pointer: prover gave up".into(),
                ));
            }
        }
        false
    }

    /// Overwrite the Z and C flags (a run-time routine that reports through them).
    pub fn set_zc(&mut self, ctx: &mut Ctx, z: T, c: T) {
        let (n, _, _, v) = self.nzcv(ctx);
        self.flags = Flags::Nzcv(n, z, c, v);
    }

    // ----- registers and flags ----------------------------------------------

    fn reg(&self, ctx: &mut Ctx, r: Reg) -> T {
        if r == 15 {
            ctx.tm.konst(32, self.pc.wrapping_add(4) as u64)
        } else {
            if self.written >> r & 1 == 0 {
                self.first_reads.set(self.first_reads.get() | 1 << r);
            }
            self.regs[r as usize]
        }
    }

    /// Write a register other than the PC.
    fn put(&mut self, r: Reg, v: T) {
        self.written |= 1 << r;
        self.regs[r as usize] = v;
    }
    /// Write a register; writing the PC is a jump.
    fn set(&mut self, r: Reg, v: T) -> Flow {
        if r == 15 {
            Flow::Jump(v)
        } else {
            self.put(r, v);
            Flow::Next
        }
    }

    /// The operands of a comparison, as a machine under comparison with another sees them.
    fn compared(&self, ctx: &mut Ctx, x: T, y: T) -> (T, T) {
        match &self.remap {
            Some(r) => ((r.value)(ctx, x), (r.value)(ctx, y)),
            None => (x, y),
        }
    }

    /// The operands of a subtraction or exclusive or of a value that is not a constant with
    /// one that is: a comparison written without the flags (`p - &object` is zero when the
    /// two are equal), so the constant is seen as `compared` sees it.  A constant minus a
    /// constant is arithmetic on an address of this image and stays what it is.
    fn told_apart(&self, ctx: &mut Ctx, x: T, y: T) -> (T, T) {
        if self.remap.is_none() || ctx.tm.width(x) != 32 {
            return (x, y);
        }
        match (ctx.tm.as_const(x).is_some(), ctx.tm.as_const(y).is_some()) {
            (false, true) | (true, false) => self.compared(ctx, x, y),
            _ => (x, y),
        }
    }

    /// The condition flags N, Z, C, V as terms.
    pub(crate) fn flag_terms(&self, ctx: &mut Ctx) -> [T; 4] {
        let (n, z, c, v) = self.nzcv(ctx);
        [n, z, c, v]
    }

    fn nzcv(&self, ctx: &mut Ctx) -> (T, T, T, T) {
        match self.flags {
            Flags::Nzcv(n, z, c, v) => (n, z, c, v),
            Flags::Fcmp(a, b) => {
                let tm = &mut ctx.tm;
                let lt = crate::fp::lt(tm, a, b);
                let eq = crate::fp::eq(tm, a, b);
                let un = crate::fp::unordered(tm, a, b);
                (lt, eq, tm.not(lt), un)
            }
            Flags::Cmp(a, b) => {
                let tm = &mut ctx.tm;
                let r = tm.sub(a, b);
                let n = tm.extract(r, 31, 1);
                let z = tm.eq(a, b);
                let lt = tm.ult(a, b);
                let c = tm.not(lt);
                let x1 = tm.xor(a, b);
                let x2 = tm.xor(a, r);
                let o = tm.and(x1, x2);
                let v = tm.extract(o, 31, 1);
                (n, z, c, v)
            }
            Flags::Cmp64(a, b) => {
                let tm = &mut ctx.tm;
                let r = tm.sub(a, b);
                let n = tm.extract(r, 63, 1);
                let hi = tm.extract(r, 32, 32);
                let zero = tm.konst(32, 0);
                let z = tm.eq(hi, zero);
                let lt = tm.ult(a, b);
                let c = tm.not(lt);
                let x1 = tm.xor(a, b);
                let x2 = tm.xor(a, r);
                let o = tm.and(x1, x2);
                let v = tm.extract(o, 63, 1);
                (n, z, c, v)
            }
        }
    }

    fn carry(&self, ctx: &mut Ctx) -> T {
        self.nzcv(ctx).2
    }

    fn set_nz(&mut self, ctx: &mut Ctx, res: T, carry: Option<T>) {
        let (_, _, c, v) = self.nzcv(ctx);
        let n = ctx.tm.extract(res, 31, 1);
        let zero = ctx.tm.konst(32, 0);
        let z = ctx.tm.eq(res, zero);
        self.flags = Flags::Nzcv(n, z, carry.unwrap_or(c), v);
    }

    fn cond_term(&self, ctx: &mut Ctx, cond: Cond) -> T {
        if cond == Cond::Al {
            return ctx.tm.tru();
        }
        if let Flags::Fcmp(a, b) = self.flags {
            return Self::fcmp_cond(ctx, a, b, cond);
        }
        if let Flags::Cmp(a, b) = self.flags {
            let tm = &mut ctx.tm;
            let neg = |tm: &mut crate::term::Terms, t: T| tm.not(t);
            match cond {
                Cond::Eq => return tm.eq(a, b),
                Cond::Ne => return tm.ne(a, b),
                Cond::Cs => {
                    let t = tm.ult(a, b);
                    return neg(tm, t);
                }
                Cond::Cc => return tm.ult(a, b),
                Cond::Hi => return tm.ult(b, a),
                Cond::Ls => {
                    let t = tm.ult(b, a);
                    return neg(tm, t);
                }
                Cond::Ge => {
                    let t = tm.slt(a, b);
                    return neg(tm, t);
                }
                Cond::Lt => return tm.slt(a, b),
                Cond::Gt => return tm.slt(b, a),
                Cond::Le => {
                    let t = tm.slt(b, a);
                    return neg(tm, t);
                }
                _ => {}
            }
        }
        // (the conditions of a 64-bit comparison that do not read Z, as comparisons of the
        // double words)
        if let Flags::Cmp64(a, b) = self.flags {
            let tm = &mut ctx.tm;
            match cond {
                Cond::Cs => {
                    let t = tm.ult(a, b);
                    return tm.not(t);
                }
                Cond::Cc => return tm.ult(a, b),
                Cond::Ge => {
                    let t = tm.slt(a, b);
                    return tm.not(t);
                }
                Cond::Lt => return tm.slt(a, b),
                _ => {}
            }
        }
        let (n, z, c, v) = self.nzcv(ctx);
        let tm = &mut ctx.tm;
        match cond {
            Cond::Eq => z,
            Cond::Ne => tm.not(z),
            Cond::Cs => c,
            Cond::Cc => tm.not(c),
            Cond::Mi => n,
            Cond::Pl => tm.not(n),
            Cond::Vs => v,
            Cond::Vc => tm.not(v),
            Cond::Hi => {
                let nz = tm.not(z);
                tm.and(c, nz)
            }
            Cond::Ls => {
                let nc = tm.not(c);
                tm.or(nc, z)
            }
            Cond::Ge => tm.eq(n, v),
            Cond::Lt => tm.xor(n, v),
            Cond::Gt => {
                let e = tm.eq(n, v);
                let nz = tm.not(z);
                tm.and(nz, e)
            }
            Cond::Le => {
                let x = tm.xor(n, v);
                tm.or(z, x)
            }
            Cond::Al => tm.tru(),
        }
    }

    // ----- operands -----------------------------------------------------------

    /// Rotate right by a constant 1..=31.
    fn ror_c(ctx: &mut Ctx, x: T, n: u8) -> T {
        let n = n % 32;
        if n == 0 {
            return x;
        }
        let lo = ctx.tm.extract(x, 0, n);
        let hi = ctx.tm.extract(x, n, 32 - n);
        ctx.tm.concat(lo, hi)
    }

    /// Value of a shifted register and the shifter carry-out (None = carry unchanged).
    fn shifted(&self, ctx: &mut Ctx, x: T, shift: Shift, amount: u8, want_carry: bool) -> (T, Option<T>) {
        let bit = |ctx: &mut Ctx, i: u8| {
            if want_carry {
                Some(ctx.tm.extract(x, i, 1))
            } else {
                None
            }
        };
        match shift {
            Shift::Lsl => {
                if amount == 0 {
                    (x, None)
                } else if amount >= 32 {
                    let c = if amount == 32 {
                        bit(ctx, 0)
                    } else {
                        want_carry.then(|| ctx.tm.fals())
                    };
                    (ctx.tm.konst(32, 0), c)
                } else {
                    let res = ctx.tm.shl_c(x, amount as u32);
                    (self.realigned(ctx, res), bit(ctx, 32 - amount))
                }
            }
            Shift::Lsr => {
                if amount == 0 {
                    (x, None)
                } else if amount >= 32 {
                    let c = if amount == 32 {
                        bit(ctx, 31)
                    } else {
                        want_carry.then(|| ctx.tm.fals())
                    };
                    (ctx.tm.konst(32, 0), c)
                } else {
                    (ctx.tm.lshr_c(x, amount as u32), bit(ctx, amount - 1))
                }
            }
            Shift::Asr => {
                if amount == 0 {
                    (x, None)
                } else {
                    let a = amount.min(32);
                    (ctx.tm.ashr_c(x, a.min(31) as u32), bit(ctx, a - 1))
                }
            }
            Shift::Ror => {
                if amount.is_multiple_of(32) {
                    (x, if amount == 0 { None } else { bit(ctx, 31) })
                } else {
                    (Self::ror_c(ctx, x, amount), bit(ctx, (amount % 32) - 1))
                }
            }
            Shift::Rrx => {
                let c = self.carry(ctx);
                let hi = ctx.tm.extract(x, 1, 31);
                (ctx.tm.concat(c, hi), bit(ctx, 0))
            }
        }
    }

    fn operand(&self, ctx: &mut Ctx, src: Operand, want_carry: bool) -> (T, Option<T>) {
        match src {
            Operand::Imm { value, carry } => (ctx.tm.konst(32, value as u64), carry.map(|c| ctx.tm.boolean(c))),
            Operand::Reg { rm, shift, amount } => {
                let x = self.reg(ctx, rm);
                self.shifted(ctx, x, shift, amount, want_carry)
            }
        }
    }

    /// x + y + cin with flags, through a 33-bit sum.
    fn add_carry(&mut self, ctx: &mut Ctx, x: T, y: T, cin: T, s: bool) -> T {
        let tm = &mut ctx.tm;
        let (x33, y33, c33) = (tm.zext(x, 33), tm.zext(y, 33), tm.zext(cin, 33));
        let s1 = tm.add(x33, y33);
        let sum = tm.add(s1, c33);
        let res = tm.extract(sum, 0, 32);
        if s {
            let c = tm.extract(sum, 32, 1);
            let n = tm.extract(res, 31, 1);
            let zero = tm.konst(32, 0);
            let z = tm.eq(res, zero);
            let x1 = tm.xor(x, res);
            let x2 = tm.xor(y, res);
            let o = tm.and(x1, x2);
            let v = tm.extract(o, 31, 1);
            self.flags = Flags::Nzcv(n, z, c, v);
        }
        res
    }

    fn dp(&mut self, ctx: &mut Ctx, op: DpOp, s: bool, rd: Option<Reg>, rn: Option<Reg>, src: Operand) -> Flow {
        let logical = matches!(
            op,
            DpOp::And | DpOp::Eor | DpOp::Orr | DpOp::Orn | DpOp::Bic | DpOp::Mov | DpOp::Mvn
        );
        let (y, sh_carry) = self.operand(ctx, src, s && logical);
        let x = match rn {
            Some(r) => self.reg(ctx, r),
            None => ctx.tm.konst(32, 0),
        };
        let res = if logical {
            // Clearing the low bits of a frame address.
            let mask = match op {
                DpOp::And => ctx.tm.as_const(y).map(|c| !c & 0xffff_ffff),
                DpOp::Bic => ctx.tm.as_const(y),
                _ => None,
            };
            if let Some(k) = mask.filter(|c| matches!(c, 1 | 3 | 7)).map(|c| c.count_ones() as u8)
                && let Some(res) = self.realign(ctx, x, k)
            {
                if s {
                    self.set_nz(ctx, res, sh_carry);
                }
                return match rd {
                    Some(rd) => self.set(rd, res),
                    None => Flow::Next,
                };
            }
            // (A pointer told from a constant one by exclusive or.)
            let (x, y) = if op == DpOp::Eor {
                self.told_apart(ctx, x, y)
            } else {
                (x, y)
            };
            let tm = &mut ctx.tm;
            let res = match op {
                DpOp::And => tm.and(x, y),
                DpOp::Eor => tm.xor(x, y),
                DpOp::Orr => tm.or(x, y),
                DpOp::Orn => {
                    let ny = tm.not(y);
                    tm.or(x, ny)
                }
                DpOp::Bic => {
                    let ny = tm.not(y);
                    tm.and(x, ny)
                }
                DpOp::Mov => y,
                _ => tm.not(y),
            };
            if s {
                self.set_nz(ctx, res, sh_carry);
            }
            res
        } else {
            match op {
                DpOp::Sub => {
                    if s {
                        let (cx, cy) = self.compared(ctx, x, y);
                        self.flags = Flags::Cmp(cx, cy);
                    }
                    let (x, y) = self.told_apart(ctx, x, y);
                    ctx.tm.sub(x, y)
                }
                DpOp::Rsb => {
                    if s {
                        let (cx, cy) = self.compared(ctx, x, y);
                        self.flags = Flags::Cmp(cy, cx);
                    }
                    let (x, y) = self.told_apart(ctx, x, y);
                    ctx.tm.sub(y, x)
                }
                DpOp::Add => {
                    let imm = match src {
                        Operand::Imm { value, .. } if value != 0 && value != 0x8000_0000 => Some(value),
                        _ => None,
                    };
                    if let (true, Some(imm)) = (s, imm) {
                        // Same flags as comparing against the negated immediate.
                        let k = ctx.tm.konst(32, imm.wrapping_neg() as u64);
                        self.flags = Flags::Cmp(x, k);
                        ctx.tm.add(x, y)
                    } else if s {
                        let f = ctx.tm.fals();
                        self.add_carry(ctx, x, y, f, true)
                    } else {
                        ctx.tm.add(x, y)
                    }
                }
                DpOp::Adc => {
                    let c = self.carry(ctx);
                    self.add_carry(ctx, x, y, c, s)
                }
                _ => {
                    // Sbc
                    // (after SUBS on the low words: the flags of the double-word subtraction,
                    // which the borrow chain computes exactly, see `Flags::Cmp64`)
                    let low = match self.flags {
                        Flags::Cmp(xl, yl) if s && ctx.tm.width(xl) == 32 && ctx.tm.width(yl) == 32 => Some((xl, yl)),
                        _ => None,
                    };
                    // (and a double-word negation, `0 - y` made with RSBS and SBC, as the high
                    // word of the negated double word: 0 - y - borrow, where the borrow of
                    // `0 - yl` is the one of the double words.  Only a negation: the halves of
                    // other differences have forms of their own the terms recognise, such as
                    // the corrections of a division by a constant.  With a `remap` the flags
                    // hold the operands as they are compared, not as they are computed with.)
                    let exact = match self.flags {
                        Flags::Cmp(xl, yl)
                            if self.remap.is_none()
                                && ctx.tm.as_const(xl) == Some(0)
                                && ctx.tm.as_const(x) == Some(0)
                                && ctx.tm.width(yl) == 32 =>
                        {
                            Some((xl, yl))
                        }
                        _ => None,
                    };
                    let c = self.carry(ctx);
                    let ny = ctx.tm.not(y);
                    let mut res = self.add_carry(ctx, x, ny, c, s);
                    if let Some((xl, yl)) = exact {
                        let a = ctx.tm.concat(x, xl);
                        let b = ctx.tm.concat(y, yl);
                        let d = ctx.tm.sub(a, b);
                        res = ctx.tm.extract(d, 32, 32);
                    }
                    if let Some((xl, yl)) = low {
                        let (cx, cy) = self.compared(ctx, x, y);
                        let a = ctx.tm.concat(cx, xl);
                        let b = ctx.tm.concat(cy, yl);
                        self.flags = Flags::Cmp64(a, b);
                    }
                    res
                }
            }
        };
        match rd {
            Some(r) => self.set(r, res),
            None => Flow::Next,
        }
    }

    fn shift_reg(&mut self, ctx: &mut Ctx, shift: Shift, s: bool, rd: Reg, rn: Reg, rm: Reg) -> Flow {
        let x = self.reg(ctx, rn);
        let m = self.reg(ctx, rm);
        let low = ctx.tm.extract(m, 0, 8);
        let amt = ctx.tm.zext(low, 32);
        let amt64 = ctx.tm.zext(low, 64);
        let zero32 = ctx.tm.konst(32, 0);
        let (res, carry) = match shift {
            Shift::Lsl => {
                let res = ctx.tm.shl(x, amt);
                let c = s.then(|| {
                    let wide = ctx.tm.zext(x, 64);
                    let sh = ctx.tm.shl(wide, amt64);
                    ctx.tm.extract(sh, 32, 1)
                });
                (res, c)
            }
            Shift::Lsr | Shift::Asr => {
                let res = if shift == Shift::Lsr {
                    ctx.tm.lshr(x, amt)
                } else {
                    ctx.tm.ashr(x, amt)
                };
                let c = s.then(|| {
                    let wide = ctx.tm.concat(x, zero32);
                    let sh = if shift == Shift::Lsr {
                        ctx.tm.lshr(wide, amt64)
                    } else {
                        ctx.tm.ashr(wide, amt64)
                    };
                    ctx.tm.extract(sh, 31, 1)
                });
                (res, c)
            }
            _ => {
                // Ror
                let k31 = ctx.tm.konst(32, 31);
                let n = ctx.tm.and(amt, k31);
                let nn = ctx.tm.neg(n);
                let back = ctx.tm.and(nn, k31);
                let a = ctx.tm.lshr(x, n);
                let b = ctx.tm.shl(x, back);
                let res = ctx.tm.or(a, b);
                let c = s.then(|| ctx.tm.extract(res, 31, 1));
                (res, c)
            }
        };
        if s {
            let old = self.carry(ctx);
            let is0 = ctx.tm.eq(amt, zero32);
            let c = ctx.tm.ite(is0, old, carry.unwrap());
            self.set_nz(ctx, res, Some(c));
        }
        self.set(rd, res)
    }

    // ----- memory ---------------------------------------------------------------

    fn address(&self, ctx: &mut Ctx, a: Addr) -> R<(T, Option<(Reg, T)>)> {
        Ok(match a {
            Addr::Lit(x) => (ctx.tm.konst(32, x as u64), None),
            Addr::Base {
                rn,
                offset,
                index,
                wback,
            } => {
                let base = self.reg(ctx, rn);
                let off = match offset {
                    Offset::Imm(i) => ctx.tm.konst(32, i as u32 as u64),
                    Offset::Reg { rm, shift } => {
                        let m = self.reg(ctx, rm);
                        ctx.tm.shl_c(m, shift as u32)
                    }
                };
                // (An address is not left a choice between the sides of a merged region.)
                let base = ctx.settle(base)?;
                let sum = ctx.tm.add(base, off);
                let sum = ctx.settle(sum)?;
                (if index { sum } else { base }, wback.then_some((rn, sum)))
            }
        })
    }

    /// Addresses of the accesses `volatile_access` could not prove to be the source's volatile
    /// access number `k` (taken for accesses to other memory).
    pub fn apart_from(&self, k: usize) -> Vec<T> {
        (self.vol_apart.iter()).filter(|a| a.0 == k).map(|a| a.1).collect()
    }

    /// Is this access one to a volatile object of the source?  Some(true): it is the next
    /// access the source makes, of the same kind and size.  Some(false): it touches a volatile
    /// object in some other way (recorded as an error).  None: ordinary memory.
    fn volatile_access(&mut self, ctx: &mut Ctx, addr: T, size: u8, write: bool) -> Option<bool> {
        if ctx.region(addr).is_some() {
            return None;
        }
        if let Some(next) = self.vol.get(self.vol_pos)
            && next.addr == addr
            && next.size == size
            && next.write == write
        {
            return Some(true);
        }
        if self.high_word_first(ctx, addr, size, write) {
            return Some(true);
        }
        if let Some(d) = self.narrow_field_access(ctx, addr, size, write) {
            self.vol_narrow = Some(d);
            ctx.narrow_bitfield = true;
            return Some(true);
        }
        // The source's next access by another term for the same address: the path makes
        // them equal (an index the branch taken fixes, which the binary has folded into a
        // constant, or a register address loaded from memory that a comparison on the path
        // fixed, which the binary uses as the constant: before the peripheral-range test
        // below, which would take it for an access the source does not make), or the
        // assumptions do (a pointer to the peripheral, loaded from memory before a store of
        // another type, that the binary keeps where the source loads it again).  The same
        // access, then: the equality is proved on this path under the conditions for defined
        // behaviour, so the binary touches exactly the object the source does.  A proof that
        // rests on the compilers' aliasing rules says so (see `Ctx::check`).
        if let Some(next) = self.vol.get(self.vol_pos)
            && next.size == size
            && next.write == write
            && ctx.tm.const_diff(addr, next.addr).is_none()
            && !self.vol_apart.contains(&(self.vol_pos, addr))
        {
            let same = ctx.tm.eq(addr, next.addr);
            if ctx.check(same).is_ok() {
                return Some(true);
            }
            self.vol_apart.push((self.vol_pos, addr));
        }
        // A peripheral register: every access is observable, so the binary may make only those
        // the source makes.  (An address the source accesses through an ordinary lvalue is
        // ordinary memory as far as the source is concerned.)
        if let Some(a) = ctx.tm.as_const(addr) {
            let (a, end) = (a as u32, (a as u32).wrapping_add(size as u32 - 1));
            if self.mmio.iter().any(|&(lo, hi)| a <= hi && end >= lo)
                && !self
                    .plain
                    .iter()
                    .any(|&(pa, ps)| a >= pa && end <= pa.wrapping_add(ps - 1))
            {
                let what = if write { "writes" } else { "reads" };
                if self.asm_text {
                    self.vol_err.get_or_insert(Stop::Unsupported(format!(
                        "inline asm {what} the peripheral register at {a:#x}"
                    )));
                    return Some(false);
                }
                self.vol_err.get_or_insert(Stop::Mismatch(
                    format!(
                        "binary {what} {size} byte(s) of the peripheral register at {a:#x} (instruction at {:#x}) where the source makes no such access",
                        self.pc
                    ),
                    None,
                ));
                return Some(false);
            }
        }
        if self.vol.is_empty() {
            return None;
        }
        let touches = |ctx: &mut Ctx, a: &VolAccess| match ctx.tm.const_diff(addr, a.addr) {
            Some(d) => {
                let d = d as u32 as i32 as i64;
                d < a.size as i64 && d + size as i64 > 0
            }
            None => false,
        };
        let vol = std::mem::take(&mut self.vol);
        let hit = vol
            .iter()
            .find(|a| touches(ctx, a))
            .map(|a| (a.field.is_some(), a.size, a.narrow.is_some()));
        self.vol = vol;
        let (field, container, narrow) = hit?;
        // An object the source also accesses through an ordinary lvalue on this path: a read
        // there of the binary's, or a write where the source also stores through an ordinary
        // lvalue, that is not the source's next volatile access is an ordinary access.
        // Volatility belongs to the access (the lvalue's type), not to the object, unless the
        // object is defined volatile, and an ordinary access to one defined volatile is
        // undefined (C11 6.7.3p6): under the assumption that the source has no undefined
        // behaviour the object is ordinary memory, which the compiler may read, or write as the
        // source does, as it likes (5.1.2.3p6 makes observable only the volatile accesses, which
        // the binary must still make, each the source's next one, in order, of the same size
        // and value; a missing one is still found at the next event or at the end).  The source's
        // volatile stores give the object its value in memory on both sides (`CExec::
        // volatile_write`, `wr_mem`), so a read is of what the abstract machine holds there, and
        // a binary that writes the object where the source does not, or writes another value, is
        // still found out (an extra store where the source makes none through an ordinary lvalue
        // stays an error: it may be a second volatile store).  Addresses in a peripheral range
        // were decided above.
        if !field && self.plain_covers(ctx, addr, size, write) && self.ordinary_stores(ctx, addr, size) {
            return None;
        }
        let at = ctx.tm.show(addr);
        let what = if write { "writes" } else { "reads" };
        // (Say which rule a volatile bit-field's accesses are held to.)
        let rule = if field && narrow {
            format!(
                " (the source accesses a volatile bit-field there through its {container}-byte container, as the AAPCS asks; \
                 the container reaching past the bit-fields, a narrower access is taken for it as GCC makes one: \
                 the source's next access, of the same kind, inside the bit-fields' region and holding the whole field)"
            )
        } else if field {
            format!(
                " (the source accesses a volatile bit-field there through its {container}-byte container, as the AAPCS asks; \
                 the container holds no bytes past the bit-fields, so GCC keeps to it and no narrower access is taken for it)"
            )
        } else {
            String::new()
        };
        self.vol_err.get_or_insert(Stop::Mismatch(
            format!(
                "binary {what} {size} byte(s) of the volatile object at {at} (instruction at {:#x}) where the source does not{rule}",
                self.pc
            ),
            None,
        ));
        Some(false)
    }

    /// Do the source's ordinary accesses on this path (stores, for `write`) cover the `size`
    /// bytes at `addr`?  Decided on the terms: the same base at a constant offset.
    fn plain_covers(&self, ctx: &mut Ctx, addr: T, size: u8, write: bool) -> bool {
        let plain: Vec<(T, u32, bool)> = (self.plain_terms.iter()).filter(|p| p.2 || !write).copied().collect();
        crate::c::exec::covers(ctx, &plain, addr, size as u32)
    }

    /// Are all the source's volatile stores on this path that touch the `size` bytes at `addr`
    /// (by the terms) stores to ordinary memory, made there on both sides
    /// (`VolAccess::ordinary`)?  Then memory holds what the abstract machine holds there
    /// at every point, for an ordinary access of the binary's to read or overwrite.
    fn ordinary_stores(&self, ctx: &mut Ctx, addr: T, size: u8) -> bool {
        self.vol.iter().all(|a| {
            let touches = ctx.tm.const_diff(addr, a.addr).is_some_and(|d| {
                let d = d as u32 as i32 as i64;
                d < a.size as i64 && d + size as i64 > 0
            });
            !touches || !a.write || (a.ordinary && a.field.is_none())
        })
    }

    /// Is this access the high word of the source's next access, to a volatile 64-bit integer,
    /// made before the low one?  Then the two words swap places in the list, and the low word
    /// must be the binary's very next volatile access.
    ///
    /// The source's access is two word events, low then high, with nothing between them (see
    /// `CExec::volatile_size`: how a 64-bit volatile access is split is the implementation's
    /// choice, C11 6.7.3p7, and clang makes the high word first where GCC makes the low one
    /// first).  Taking them in the binary's order changes neither which accesses are made nor
    /// the value each one reads or must write: the binary still makes exactly the two words
    /// of the source's access, one right after the other.
    fn high_word_first(&mut self, ctx: &mut Ctx, addr: T, size: u8, write: bool) -> bool {
        let k = self.vol_pos;
        let (Some(lo), Some(hi)) = (self.vol.get(k), self.vol.get(k + 1)) else {
            return false;
        };
        if lo.half != 1 || hi.half != 2 || size != 4 || hi.write != write {
            return false;
        }
        let same = hi.addr == addr || ctx.tm.const_diff(addr, lo.addr) == Some(4) || {
            // (Another term for the same address: see `volatile_access`.)
            ctx.tm.const_diff(addr, hi.addr).is_none() && !self.vol_apart.contains(&(usize::MAX - k, addr)) && {
                let e = ctx.tm.eq(addr, hi.addr);
                let ok = ctx.check(e).is_ok();
                if !ok {
                    self.vol_apart.push((usize::MAX - k, addr));
                }
                ok
            }
        };
        if same {
            self.vol.swap(k, k + 1);
            // (What was found of the two positions no longer holds of what is there now.)
            self.vol_apart.retain(|&(j, _)| j != k + 1 && j != usize::MAX - k);
        }
        same
    }

    /// The binary's access of `size` bytes at `addr` as the source's next one, an access to the
    /// container of a volatile bit-field, through a narrower unit of it: the offset of that
    /// unit in the container.
    ///
    /// The source accesses a volatile bit-field through its container, the naturally aligned
    /// unit of its declared type that holds it (AAPCS, "volatile bit-fields": the
    /// `-fstrict-volatile-bitfields` GCC applies by default on ARM), see
    /// `CExec::vbf_container`.  What constitutes an access to a volatile object is
    /// implementation-defined (C11 6.7.3p7), and so is the unit a bit-field is allocated in
    /// (6.7.2.1p11): GCC does not keep to the container where an access to it would reach
    /// past the "bit region" of the bit-fields' run (C11 3.14's memory location: the adjacent
    /// bit-fields, held in the smallest integer mode that does not reach the next member,
    /// see `Record::bit_region`): `strict_volatile_bitfield_p` refuses such a store, which
    /// is then made as `-fno-strict-volatile-bitfields` would, through a unit inside the
    /// region (GCC's loads have no region and keep to the container).  A `uint32_t` field of
    /// 1 bit at the end of a structure is written with `ldrb` / `bfi` / `strb`.  So, there
    /// and only there (`VolAccess::narrow`, the part of the container inside the region,
    /// set by `CExec::vbf_container`), under a named assumption (`Ctx::narrow_bitfield`),
    /// the next access of the source may be made through a byte or naturally aligned
    /// halfword of that part which holds every bit of the field: one access for one, of the
    /// same kind and in the same order, never wider than the container nor beside the field.
    /// Where the container stays inside the region the AAPCS access is the only one, as
    /// before.  A read is given the bytes of the
    /// source's read it covers; a write must write the bytes of the source's write it covers,
    /// and the source's write must leave the other bytes as its preceding read of the
    /// container found them (`wr_mem` checks it), so that the bytes the binary does not
    /// write are the ones the source writes back unchanged.
    fn narrow_field_access(&mut self, ctx: &mut Ctx, addr: T, size: u8, write: bool) -> Option<u8> {
        let next = self.vol.get(self.vol_pos)?;
        let (shift, width) = next.field?;
        let (first, end) = next.narrow?;
        if next.write != write || !matches!(size, 1 | 2) || size >= next.size {
            return None;
        }
        let d = ctx.tm.const_diff(addr, next.addr)? as u32;
        if d >= next.size as u32 {
            return None;
        }
        let (lo, hi) = (8 * d, 8 * (d + size as u32));
        (d >= first as u32
            && d + size as u32 <= end as u32
            && d.is_multiple_of(size as u32)
            && lo <= shift as u32
            && shift as u32 + width as u32 <= hi)
            .then_some(d as u8)
    }

    /// A data access of a machine under comparison: the translated address, and whether it is
    /// one to a peripheral register.
    fn remapped(&self, ctx: &mut Ctx, r: &Remap, addr: T, size: u8) -> (T, bool) {
        let addr = (r.addr)(ctx, addr);
        let io = ctx.tm.as_const(addr).is_some_and(|a| {
            let (a, end) = (a as u32, (a as u32).wrapping_add(size as u32 - 1));
            self.mmio.iter().any(|&(lo, hi)| a <= hi && end >= lo)
        });
        (addr, io)
    }

    pub(crate) fn rd_mem(&mut self, ctx: &mut Ctx, image: &Image, addr: T, size: u8) -> R<T> {
        self.ct_require(ctx, addr, crate::ct::Show::Value, &|| {
            format!("the address of a {size}-byte load depends on secrets")
        });
        if let Some(acc) = &mut self.accesses {
            acc.push((addr, size, false));
        }
        if let Some(r) = self.remap.clone() {
            let (addr, io) = self.remapped(ctx, &r, addr, size);
            if io {
                // Every read of a peripheral register yields a new value: the n-th access of
                // either machine gets the same one.
                let val = ctx.named_sym(&format!("io{}", self.io.len()), size * 8);
                let event = 0;
                self.io.push(VolAccess {
                    write: false,
                    addr,
                    size,
                    val,
                    event,
                    float: false,
                    field: None,
                    narrow: None,
                    half: 0,
                    ordinary: false,
                    ub_len: 0,
                });
                return Ok(val);
            }
            return Ok(load(ctx, &r.data, &self.mem, &mut self.data_covered, addr, size));
        }
        if self.volatile_access(ctx, addr, size, false) == Some(true) {
            self.vol_pos += 1;
            // (What the source must not do after this access holds from now on: see
            // `Ctx::ub_held`.)
            if ctx.ub_release(self.nev as usize, self.vol_pos) {
                return Err(Stop::Undefined);
            }
            let v = self.vol[self.vol_pos - 1].val;
            if let Some(d) = self.vol_narrow.take() {
                // (The bytes of the source's read of the container that the access covers.)
                return Ok(ctx.tm.extract(v, 8 * d, 8 * size));
            }
            return Ok(v);
        }
        // A constant of the literal pool of the function that is running, in writable
        // memory (see `Image::own_literal`): what the image loads there, as the function's
        // instructions are.  (Not a word this path stored to itself.)
        if let Some(a) = ctx.tm.as_const(addr).map(|a| a as u32)
            && let Some(bytes) = image.own_literal(self.pc, a, size as u32)
            && !self.mem.world.iter().any(|w| {
                w.havoc.is_none()
                    && ctx.tm.as_const(w.addr).is_some_and(|at| {
                        (at as u32) < a.wrapping_add(size as u32) && a < (at as u32).wrapping_add(w.size as u32)
                    })
            })
        {
            let v = bytes.iter().rev().fold(0u64, |v, &b| v << 8 | b as u64);
            ctx.ram_code = true;
            self.data_covered.push((a, size));
            return Ok(ctx.tm.konst(size * 8, v));
        }
        let hazard = self.check_above_sp(ctx, addr, size, false);
        self.trace_stack(ctx, addr, size, false);
        // (Read-only memory is read without the write log, see `load`.)
        if !ctx
            .tm
            .as_const(addr)
            .is_some_and(|a| image.read_const(a as u32, size as u32).is_some())
        {
            ctx.alias_split(&self.mem.world, addr, size)?;
        }
        // A read below the stack pointer, verified where no exception is taken: through the
        // ranges the stack pointer released (see `release_stack`).
        if hazard
            && let Some(key) = ctx.region(self.sp0)
            && let Some(log) = self.mem.private.get(&key)
            && log.iter().any(released)
        {
            let kept: Vec<_> = log.iter().filter(|w| !released(w)).cloned().collect();
            let all = self.mem.private.insert(key, kept);
            let v = load(ctx, image, &self.mem, &mut self.data_covered, addr, size);
            if let Some(all) = all {
                self.mem.private.insert(key, all);
            }
            return Ok(v);
        }
        Ok(load(ctx, image, &self.mem, &mut self.data_covered, addr, size))
    }

    pub(crate) fn wr_mem(&mut self, ctx: &mut Ctx, addr: T, size: u8, val: T) {
        self.ct_require(ctx, addr, crate::ct::Show::Value, &|| {
            format!("the address of a {size}-byte store depends on secrets")
        });
        if let Some(acc) = &mut self.accesses {
            acc.push((addr, size, true));
        }
        let mut addr = addr;
        if let Some(r) = self.remap.clone() {
            let (a, io) = self.remapped(ctx, &r, addr, size);
            if io {
                let event = 0;
                self.io.push(VolAccess {
                    write: true,
                    addr: a,
                    size,
                    val,
                    event,
                    float: false,
                    field: None,
                    narrow: None,
                    half: 0,
                    ordinary: false,
                    ub_len: 0,
                });
                return;
            }
            addr = a;
        }
        if self.volatile_access(ctx, addr, size, true) == Some(true) {
            // The value written is observable: it must be the one the source writes.
            let mut want = self.vol[self.vol_pos].val;
            let float = self.vol[self.vol_pos].float;
            if let Some(d) = self.vol_narrow.take() {
                // A narrower unit of a bit-field's container (see `narrow_field_access`): the
                // bytes it covers, and the source writes the others back as it read them.
                let k = self.vol_pos;
                let src = &self.vol[k];
                let (full, bits) = (src.val, 8 * src.size);
                let (lo, hi) = (8 * d, 8 * (d + size));
                let read = (k.checked_sub(1).map(|j| &self.vol[j]))
                    .filter(|r| !r.write && r.addr == src.addr && r.size == src.size && r.field == src.field)
                    .map(|r| r.val);
                let kept = read.map(|r| {
                    let mut eq = ctx.tm.konst(1, 1);
                    for (a, b) in [(0, lo), (hi, bits)] {
                        if b > a {
                            let x = ctx.tm.extract(full, a, b - a);
                            let y = ctx.tm.extract(r, a, b - a);
                            let e = ctx.tm.eq(x, y);
                            eq = ctx.tm.and(eq, e);
                        }
                    }
                    eq
                });
                let same = match kept.map(|e| ctx.check(e)) {
                    Some(Ok(())) => true,
                    Some(Err(None)) => {
                        self.vol_err.get_or_insert(Stop::Inconclusive(
                            "value written to a volatile bit-field: prover gave up".into(),
                        ));
                        self.vol_pos += 1;
                        return;
                    }
                    Some(Err(Some(_))) | None => false,
                };
                if !same {
                    let at = ctx.tm.show(addr);
                    self.vol_err.get_or_insert(Stop::Mismatch(
                        format!(
                            "binary writes {size} byte(s) of the volatile bit-field container at {at} (instruction at {:#x}) \
                             where the source writes all {} bytes of it, not as it read them",
                            self.pc,
                            bits / 8
                        ),
                        None,
                    ));
                    self.vol_pos += 1;
                    return;
                }
                want = ctx.tm.extract(full, lo, 8 * size);
            }
            self.vol_pos += 1;
            if want != val {
                // A floating-point object: which NaN is written is left open.
                let e = if float && !ctx.rust_seen {
                    crate::fp::same_value(&mut ctx.tm, want, val)
                } else {
                    ctx.tm.eq(want, val)
                };
                match ctx.check(e) {
                    Ok(()) => {}
                    Err(Some(env)) => {
                        let mut memo = Default::default();
                        let (w, g) = (ctx.tm.eval(want, &env, &mut memo), ctx.tm.eval(val, &env, &mut memo));
                        let at = ctx.tm.show(addr);
                        self.vol_err.get_or_insert(Stop::Mismatch(
                            format!("value written to the volatile object at {at}: source writes {w:#x}, binary writes {g:#x}"),
                            Some(env),
                        ));
                    }
                    Err(None) => {
                        self.vol_err.get_or_insert(Stop::Inconclusive(
                            "value written to a volatile object: prover gave up".into(),
                        ));
                    }
                }
            }
            // (What the source must not do after this access holds from now on: see
            // `Ctx::ub_held`.  Where that ends its path, the path ends here.)
            if ctx.ub_release(self.nev as usize, self.vol_pos) {
                self.vol_err.get_or_insert(Stop::Undefined);
            }
            // (A store to ordinary memory: the object holds the value written, as on the
            // source side, see `CExec::volatile_write`.)
            if self.vol[self.vol_pos - 1].ordinary {
                ctx.mem_write(&mut self.mem, addr, size, val);
            }
            return;
        }
        self.check_stack_write(ctx, addr, size);
        self.trace_stack(ctx, addr, size, true);
        if let Some(ct) = &self.ct {
            let mut ct = ct.borrow_mut();
            ct.store_declared_public(ctx, addr, size as u32, val, self.pc);
            ct.stored(ctx, addr, val);
            ct.wrote(ctx, addr, size as u32);
        }
        ctx.mem_write(&mut self.mem, addr, size, val);
    }

    // ----- execution --------------------------------------------------------------

    fn exec(&mut self, ctx: &mut Ctx, image: &Image, insn: Insn) -> R<Flow> {
        if !crate::workprof::enabled() {
            return self.exec_inner(ctx, image, insn);
        }
        let pushed = crate::workprof::enter_unique("thumb-exec", ctx.tm.len() as u64, ctx.prover.counters().3);
        let r = self.exec_inner(ctx, image, insn);
        if pushed {
            ctx.prof_exit();
        }
        r
    }

    fn exec_inner(&mut self, ctx: &mut Ctx, image: &Image, insn: Insn) -> R<Flow> {
        let next = self.pc.wrapping_add(insn.len as u32);
        if self.match_pc
            && let Some(rd) = insn.mov_from_pc()
        {
            let pc = self.reg(ctx, 15);
            self.put(rd, pc);
            return Ok(Flow::Exit(Exit::Asm {
                name: MOV_PC.into(),
                arg: None,
                out: Some(rd),
            }));
        }
        Ok(match insn.op {
            Op::Dp { op, s, rd, rn, src } => self.dp(ctx, op, s, rd, rn, src),
            Op::ShiftReg { shift, s, rd, rn, rm } => self.shift_reg(ctx, shift, s, rd, rn, rm),
            Op::Movt { rd, imm } => {
                let x = self.reg(ctx, rd);
                let lo = ctx.tm.extract(x, 0, 16);
                let hi = ctx.tm.konst(16, imm as u64);
                let v = ctx.tm.concat(hi, lo);
                self.set(rd, v)
            }
            Op::Adr { rd, target } => {
                let v = ctx.tm.konst(32, target as u64);
                self.set(rd, v)
            }
            Op::Mul { s, rd, rn, rm } => {
                let (a, b) = (self.reg(ctx, rn), self.reg(ctx, rm));
                let v = ctx.tm.mul(a, b);
                if s {
                    self.set_nz(ctx, v, None);
                }
                self.set(rd, v)
            }
            Op::Mla { rd, rn, rm, ra } | Op::Mls { rd, rn, rm, ra } => {
                let (a, b, acc) = (self.reg(ctx, rn), self.reg(ctx, rm), self.reg(ctx, ra));
                let p = ctx.tm.mul(a, b);
                let v = if matches!(insn.op, Op::Mla { .. }) {
                    ctx.tm.add(acc, p)
                } else {
                    ctx.tm.sub(acc, p)
                };
                self.set(rd, v)
            }
            Op::MulHalves {
                rd,
                rn,
                rm,
                ra,
                n_top,
                m_top,
            } => {
                let (a, b) = (self.reg(ctx, rn), self.reg(ctx, rm));
                let a = ctx.tm.extract(a, if n_top { 16 } else { 0 }, 16);
                let b = ctx.tm.extract(b, if m_top { 16 } else { 0 }, 16);
                let (a, b) = (ctx.tm.sext(a, 32), ctx.tm.sext(b, 32));
                let mut v = ctx.tm.mul(a, b);
                if let Some(ra) = ra {
                    // The Q flag an overflowing accumulation sets is not observable from C.
                    let acc = self.reg(ctx, ra);
                    v = ctx.tm.add(v, acc);
                }
                self.set(rd, v)
            }
            Op::MulLong { rdlo, rdhi, rn, rm, .. } | Op::Umaal { rdlo, rdhi, rn, rm } => {
                let signed = matches!(insn.op, Op::MulLong { signed: true, .. });
                let accumulate = !matches!(insn.op, Op::MulLong { accumulate: false, .. });
                let (a, b) = (self.reg(ctx, rn), self.reg(ctx, rm));
                Self::observe(ctx, &[a, b]);
                if accumulate {
                    Self::observe(ctx, &[self.regs[rdlo as usize], self.regs[rdhi as usize]]);
                }
                if let Some(ct) = &self.ct {
                    let mut ops = vec![a, b];
                    if accumulate {
                        ops.extend([self.regs[rdlo as usize], self.regs[rdhi as usize]]);
                    }
                    ct.borrow_mut()
                        .variable_latency(ctx, &insn.op, &ops, self.pc, &|| insn.to_string());
                }
                let (a, b) = (ctx.tm.resize(a, 64, signed), ctx.tm.resize(b, 64, signed));
                let mut p = ctx.tm.mul(a, b);
                if accumulate {
                    let (lo, hi) = (self.reg(ctx, rdlo), self.reg(ctx, rdhi));
                    let acc = if matches!(insn.op, Op::Umaal { .. }) {
                        let (lo, hi) = (ctx.tm.zext(lo, 64), ctx.tm.zext(hi, 64));
                        ctx.tm.add(lo, hi)
                    } else {
                        ctx.tm.concat(hi, lo)
                    };
                    p = ctx.tm.add(p, acc);
                }
                let (lo, hi) = (ctx.tm.extract(p, 0, 32), ctx.tm.extract(p, 32, 32));
                self.put(rdlo, lo);
                self.put(rdhi, hi);
                Flow::Next
            }
            Op::MulHigh {
                rd,
                rn,
                rm,
                ra,
                sub,
                round,
            } => {
                let (a, b) = (self.reg(ctx, rn), self.reg(ctx, rm));
                let (a, b) = (ctx.tm.resize(a, 64, true), ctx.tm.resize(b, 64, true));
                let p = ctx.tm.mul(a, b);
                let mut v = match ra {
                    Some(ra) => {
                        let hi = self.reg(ctx, ra);
                        let zero = ctx.tm.konst(32, 0);
                        let acc = ctx.tm.concat(hi, zero);
                        if sub { ctx.tm.sub(acc, p) } else { ctx.tm.add(acc, p) }
                    }
                    None => p,
                };
                if round {
                    v = ctx.tm.add_const(v, 0x8000_0000);
                }
                let hi = ctx.tm.extract(v, 32, 32);
                self.set(rd, hi)
            }
            Op::Div { signed, rd, rn, rm } => {
                let (a, b) = (self.reg(ctx, rn), self.reg(ctx, rm));
                Self::observe(ctx, &[a, b]);
                if let Some(ct) = &self.ct {
                    ct.borrow_mut()
                        .variable_latency(ctx, &insn.op, &[a, b], self.pc, &|| insn.to_string());
                }
                let v = if signed {
                    ctx.tm.sdiv(a, b)
                } else if let Some(tab) = &ctx.opaque_div {
                    match tab.iter().find(|x| x.1 == a && x.2 == b) {
                        Some(x) => x.0,
                        None => {
                            let q = ctx.named_sym(&format!("udiv.{a}.{b}"), 32);
                            ctx.opaque_div.as_mut().expect("set").push((q, a, b));
                            q
                        }
                    }
                } else {
                    ctx.tm.udiv(a, b)
                };
                self.set(rd, v)
            }
            Op::Load { rt, size, signed, addr } => {
                let (a, wb) = self.address(ctx, addr)?;
                if self.align_fault(ctx, a, size, false)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                let v = self.rd_mem(ctx, image, a, size)?;
                if rt == 15
                    && size == 4
                    && self.remap.is_none()
                    && !self.sampling
                    && let Addr::Base {
                        rn,
                        offset: Offset::Reg { rm, shift: 2 },
                        index: true,
                        wback: false,
                    } = addr
                    && matches!(ctx.tm.node(v), Node::Load(_, read) if *read == a)
                {
                    self.cover_jump_table(ctx, image, (rn, rm), a);
                }
                let v = ctx.tm.resize(v, 32, signed);
                if let Some((r, nv)) = wb {
                    self.put(r, nv);
                }
                self.exchange = rt == 15;
                self.set(rt, v)
            }
            Op::Store { rt, size, addr } => {
                let (a, wb) = self.address(ctx, addr)?;
                if self.align_fault(ctx, a, size, false)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                let v = self.reg(ctx, rt);
                let v = ctx.tm.trunc(v, size * 8);
                self.sp_store = matches!(wb, Some((13, _)));
                self.wr_mem(ctx, a, size, v);
                self.sp_store = false;
                if let Some((r, nv)) = wb {
                    self.put(r, nv);
                }
                Flow::Next
            }
            Op::LoadExcl { rt, rn, imm, size } => {
                let base = self.reg(ctx, rn);
                let a = ctx.tm.add_const(base, imm as u64);
                // (An exclusive access always faults where it is not aligned.)
                if self.align_fault(ctx, a, size, true)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                let v = self.rd_mem(ctx, image, a, size)?;
                self.monitor = Some((a, size));
                let v = ctx.tm.resize(v, 32, false);
                self.set(rt, v)
            }
            // The store succeeds where it follows a load-exclusive of the same address and size
            // with no CLREX or call in between, and fails (storing nothing) where nothing is
            // marked.  An exception taken between the two clears the mark (ARMv7-M A3.4.4) and
            // makes the store fail, and the compilers' code then goes round its loop again: the
            // run where none is taken is the one compared, and a result that relies on it says
            // so (`Ctx::exclusive_kept`).  The store-exclusive to another address than the one
            // marked is IMPLEMENTATION DEFINED: not modelled.
            Op::StoreExcl { rd, rt, rn, imm, size } => {
                let base = self.reg(ctx, rn);
                let a = ctx.tm.add_const(base, imm as u64);
                if self.align_fault(ctx, a, size, true)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                return self.store_exclusive(ctx, rd, rt, a, size);
            }
            Op::ClearExcl => {
                self.monitor = None;
                Flow::Next
            }
            // Load-acquire (ARMv8-M): the load, then the event `acquire`, which stands for the
            // acquire side of the access: no later access is made before it.  It is matched
            // with the source's acquire barrier of an atomic access (see `c::exec`, where the
            // compilers' code for ARMv8-M uses these instructions) and is otherwise passed over,
            // as an unrequested `dmb` is (see `verify`): it adds order a single thread does not
            // see.  It never stands for a `dmb` the source asks for.
            Op::LoadAcq { rt, rn, size, excl } => {
                let a = self.reg(ctx, rn);
                // (These accesses always fault where they are not aligned.)
                if self.align_fault(ctx, a, size, true)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                let v = self.rd_mem(ctx, image, a, size)?;
                if excl {
                    self.monitor = Some((a, size));
                }
                let v = ctx.tm.resize(v, 32, false);
                self.put(rt, v);
                Flow::Exit(Exit::Asm {
                    name: "acquire".into(),
                    arg: None,
                    out: None,
                })
            }
            // Store-release: the event `release` (every earlier access is made before the
            // store), then, when execution resumes at the same instruction (see `run`), the
            // store, made as by STR or STREX.
            Op::StoreRel { status, rt, rn, size } => {
                if self.released != Some(self.pc) {
                    self.released = Some(self.pc);
                    return Ok(Flow::Exit(Exit::Asm {
                        name: "release".into(),
                        arg: None,
                        out: None,
                    }));
                }
                self.released = None;
                let a = self.reg(ctx, rn);
                if self.align_fault(ctx, a, size, true)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                let Some(rd) = status else {
                    let v = self.reg(ctx, rt);
                    let v = ctx.tm.trunc(v, size * 8);
                    self.wr_mem(ctx, a, size, v);
                    return Ok(Flow::Next);
                };
                return self.store_exclusive(ctx, rd, rt, a, size);
            }
            Op::LoadDual { rt, rt2, addr } => {
                let (a, wb) = self.address(ctx, addr)?;
                if self.align_fault(ctx, a, 4, true)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                let a2 = ctx.tm.add_const(a, 4);
                let v1 = self.rd_mem(ctx, image, a, 4)?;
                let v2 = self.rd_mem(ctx, image, a2, 4)?;
                if let Some((r, nv)) = wb {
                    self.put(r, nv);
                }
                self.put(rt, v1);
                self.put(rt2, v2);
                Flow::Next
            }
            Op::StoreDual { rt, rt2, addr } => {
                let (a, wb) = self.address(ctx, addr)?;
                if self.align_fault(ctx, a, 4, true)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                let a2 = ctx.tm.add_const(a, 4);
                let (v1, v2) = (self.reg(ctx, rt), self.reg(ctx, rt2));
                self.sp_store = matches!(wb, Some((13, _)));
                self.wr_mem(ctx, a, 4, v1);
                self.wr_mem(ctx, a2, 4, v2);
                self.sp_store = false;
                if let Some((r, nv)) = wb {
                    self.put(r, nv);
                }
                Flow::Next
            }
            Op::LoadMulti {
                rn,
                regs,
                wback,
                before,
            } => {
                let n = regs.count_ones() as u64;
                let base = self.reg(ctx, rn);
                let base = ctx.settle(base)?;
                if self.align_fault(ctx, base, 4, true)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                let start = if before {
                    ctx.tm.add_const(base, (4 * n).wrapping_neg())
                } else {
                    base
                };
                let end = if before { start } else { ctx.tm.add_const(base, 4 * n) };
                let mut vals = Vec::new();
                let mut k = 0u64;
                for r in 0..16u8 {
                    if regs >> r & 1 == 1 {
                        let a = ctx.tm.add_const(start, 4 * k);
                        vals.push((r, self.rd_mem(ctx, image, a, 4)?));
                        k += 1;
                    }
                }
                if wback {
                    self.put(rn, end);
                }
                let mut flow = Flow::Next;
                for (r, v) in vals {
                    if let Flow::Jump(t) = self.set(r, v) {
                        self.exchange = true;
                        flow = Flow::Jump(t);
                    }
                }
                flow
            }
            Op::StoreMulti {
                rn,
                regs,
                wback,
                before,
            } => {
                let n = regs.count_ones() as u64;
                let base = self.reg(ctx, rn);
                let base = ctx.settle(base)?;
                if self.align_fault(ctx, base, 4, true)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                let start = if before {
                    ctx.tm.add_const(base, (4 * n).wrapping_neg())
                } else {
                    base
                };
                let end = if before { start } else { ctx.tm.add_const(base, 4 * n) };
                let mut k = 0u64;
                self.sp_store = rn == 13 && wback;
                for r in 0..16u8 {
                    if regs >> r & 1 == 1 {
                        let a = ctx.tm.add_const(start, 4 * k);
                        let v = self.reg(ctx, r);
                        self.wr_mem(ctx, a, 4, v);
                        k += 1;
                    }
                }
                self.sp_store = false;
                if wback {
                    self.put(rn, end);
                }
                Flow::Next
            }
            Op::B { cond: Cond::Al, target } if target == self.pc && self.itstate == 0 => Flow::Exit(Exit::Hang),
            Op::B { cond, target } => {
                self.entered = true;
                let c = self.cond_term(ctx, cond);
                let fatal = if cond != Cond::Al {
                    self.ct_branch(ctx, image, c, target, next, &|| {
                        format!("the condition of the branch `{insn}` depends on secrets")
                    })
                } else {
                    None
                };
                self.leader(next);
                ctx.fork_kind = if target > self.pc { BIN_FORWARD } else { 8 };
                let known = ctx.pc.len();
                let taken = ctx.branch(c)?;
                let fresh = self.watch_cond.is_some() && ctx.pc.len() > known;
                self.ct_took(ctx, fatal, taken);
                self.note_made(ctx, c, taken);
                self.note_cond(ctx, c, fresh, taken, if taken { target } else { next });
                if taken {
                    Flow::Jump(ctx.tm.konst(32, target as u64))
                } else {
                    Flow::Next
                }
            }
            Op::Bl { target } => {
                self.regs[14] = ctx.tm.konst(32, (next | 1) as u64);
                Flow::CallTo(ctx.tm.konst(32, target as u64))
            }
            Op::Bx { rm } => {
                self.exchange = true;
                Flow::Jump(self.reg(ctx, rm))
            }
            Op::Blx { rm } => {
                self.exchange = true;
                let t = self.reg(ctx, rm);
                self.regs[14] = ctx.tm.konst(32, (next | 1) as u64);
                Flow::CallTo(t)
            }
            Op::Cbz { nonzero, rn, target } => {
                self.entered = true;
                let v = self.reg(ctx, rn);
                let zero = ctx.tm.konst(32, 0);
                let z = ctx.tm.eq(v, zero);
                let c = if nonzero { ctx.tm.not(z) } else { z };
                let fatal = self.ct_branch(ctx, image, c, target, next, &|| {
                    format!("the condition of the branch `{insn}` depends on secrets")
                });
                self.leader(next);
                ctx.fork_kind = if target > self.pc { BIN_FORWARD } else { 8 };
                let known = ctx.pc.len();
                let taken = ctx.branch(c)?;
                let fresh = self.watch_cond.is_some() && ctx.pc.len() > known;
                self.ct_took(ctx, fatal, taken);
                self.note_made(ctx, c, taken);
                self.note_cond(ctx, c, fresh, taken, if taken { target } else { next });
                if taken {
                    Flow::Jump(ctx.tm.konst(32, target as u64))
                } else {
                    Flow::Next
                }
            }
            Op::TableBranch { rn, rm, half } => {
                let base = self.reg(ctx, rn);
                let Some(base) = ctx.tm.as_const(base) else {
                    return Err(Stop::Unsupported(format!(
                        "table branch with a symbolic base at {:#x}",
                        self.pc
                    )));
                };
                let idx = self.reg(ctx, rm);
                self.ct_require(ctx, idx, crate::ct::Show::Value, &|| {
                    format!("the index of the table branch `{insn}` depends on secrets")
                });
                let groups = self.table_groups(ctx, image, base as u32, idx, half)?;
                let esize = if half { 2u32 } else { 1 };
                let mut found = None;
                for (cond, entry, members) in &groups {
                    ctx.fork_kind = 10;
                    if ctx.branch(*cond)? {
                        found = Some((*entry, members));
                        break;
                    }
                }
                let Some((entry, members)) = found else {
                    return Err(Stop::Inconclusive(format!(
                        "table branch at {:#x}: no entry selected",
                        self.pc
                    )));
                };
                for &i in members {
                    self.data_covered
                        .push(((base as u32).wrapping_add(esize * i), esize as u8));
                }
                let target = self.pc.wrapping_add(4).wrapping_add(2 * entry);
                if self.asm_text && !(self.asm_range.0..=self.asm_range.1).contains(&target) {
                    return Err(Stop::Unsupported(format!(
                        "table branch at {:#x} leaves the asm text",
                        self.pc
                    )));
                }
                Flow::Jump(ctx.tm.konst(32, target as u64))
            }
            Op::It { cond, mask } => {
                self.itstate = (cond as u8) << 4 | (mask & 0xf);
                Flow::Next
            }
            Op::Bfi { rd, rn, lsb, width }
            | Op::Bfx {
                signed: _,
                rd,
                rn,
                lsb,
                width,
            } => {
                let src = self.reg(ctx, rn);
                if let Op::Bfx { signed, .. } = insn.op {
                    let f = ctx.tm.extract(src, lsb, width);
                    let v = ctx.tm.resize(f, 32, signed);
                    return Ok(self.set(rd, v));
                }
                let mid = ctx.tm.extract(src, 0, width);
                let v = self.insert_field(ctx, rd, mid, lsb, width);
                self.set(rd, v)
            }
            Op::Bfc { rd, lsb, width } => {
                let mid = ctx.tm.konst(width, 0);
                let v = self.insert_field(ctx, rd, mid, lsb, width);
                self.set(rd, v)
            }
            Op::Pack {
                top,
                rd,
                rn,
                rm,
                amount,
            } => {
                let (a, b) = (self.reg(ctx, rn), self.reg(ctx, rm));
                let v = if top {
                    let n = ctx.tm.konst(32, if amount == 0 { 31 } else { amount as u64 });
                    let s = ctx.tm.ashr(b, n);
                    let (hi, lo) = (ctx.tm.extract(a, 16, 16), ctx.tm.extract(s, 0, 16));
                    ctx.tm.concat(hi, lo)
                } else {
                    let n = ctx.tm.konst(32, amount as u64);
                    let s = ctx.tm.shl(b, n);
                    let (hi, lo) = (ctx.tm.extract(s, 16, 16), ctx.tm.extract(a, 0, 16));
                    ctx.tm.concat(hi, lo)
                };
                self.set(rd, v)
            }
            // ARMv7-M A7.7 (SADD8 ... USUB8): each lane computed one bit wider than it is, its
            // operands extended as the instruction's signedness says; the lane's GE flags are
            // the result's sign (signed: >= 0) or its carry (unsigned addition: >= 2^w) or its
            // absence of borrow (unsigned subtraction: >= 0), all three the top bit of the wide
            // result, inverted where the result is to be non-negative.
            Op::Parallel { op, signed, rd, rn, rm } | Op::ParallelSat { op, signed, rd, rn, rm } => {
                let saturate = matches!(insn.op, Op::ParallelSat { .. });
                let (a, b) = (self.reg(ctx, rn), self.reg(ctx, rm));
                // (width, lane of rn, lane of rm, subtract) per lane, low lane first.
                let half = |lo_n: u8, lo_m: u8, sub: bool| (16u8, lo_n, lo_m, sub);
                let lanes: Vec<(u8, u8, u8, bool)> = match op {
                    ParOp::Add8 => (0..4).map(|i| (8, 8 * i, 8 * i, false)).collect(),
                    ParOp::Sub8 => (0..4).map(|i| (8, 8 * i, 8 * i, true)).collect(),
                    ParOp::Add16 => vec![half(0, 0, false), half(16, 16, false)],
                    ParOp::Sub16 => vec![half(0, 0, true), half(16, 16, true)],
                    ParOp::Asx => vec![half(0, 16, true), half(16, 0, false)],
                    ParOp::Sax => vec![half(0, 16, false), half(16, 0, true)],
                };
                let mut result: Option<T> = None;
                let mut ge: Option<T> = None;
                for (w, ln, lm, sub) in lanes {
                    let (x, y) = (ctx.tm.extract(a, ln, w), ctx.tm.extract(b, lm, w));
                    let (x, y) = if signed {
                        (ctx.tm.sext(x, w + 1), ctx.tm.sext(y, w + 1))
                    } else {
                        (ctx.tm.zext(x, w + 1), ctx.tm.zext(y, w + 1))
                    };
                    let r = if sub { ctx.tm.sub(x, y) } else { ctx.tm.add(x, y) };
                    let top = ctx.tm.extract(r, w, 1);
                    let mut low = ctx.tm.extract(r, 0, w);
                    if saturate {
                        // For signed lanes the two top bits of the wide
                        // result disagree exactly when it does not fit.
                        let (overflow, limit) = if signed {
                            let sign = ctx.tm.extract(low, w - 1, 1);
                            let overflow = ctx.tm.xor(top, sign);
                            let min = ctx.tm.konst(w, 1 << (w - 1));
                            let max = ctx.tm.konst(w, mask(w - 1));
                            (overflow, ctx.tm.ite(top, min, max))
                        } else {
                            (top, ctx.tm.konst(w, if sub { 0 } else { mask(w) }))
                        };
                        low = ctx.tm.ite(overflow, limit, low);
                    }
                    result = Some(match result {
                        None => low,
                        Some(lo) => ctx.tm.concat(low, lo),
                    });
                    if saturate {
                        continue;
                    }
                    // A halfword lane sets two GE flags.
                    let flag = if !signed && !sub { top } else { ctx.tm.not(top) };
                    for _ in 0..w / 8 {
                        ge = Some(match ge {
                            None => flag,
                            Some(lo) => ctx.tm.concat(flag, lo),
                        });
                    }
                }
                if let Some(flags) = ge {
                    self.ge = flags;
                }
                self.set(rd, result.expect("a lane"))
            }
            Op::QAddSub {
                rd,
                rm,
                rn,
                sub,
                double,
            } => {
                // A widened operation cannot wrap. Saturate each result
                // independently. As for SSAT, no modelled instruction reads Q.
                let clamp = |ctx: &mut Ctx, v| {
                    let tm = &mut ctx.tm;
                    let lo = tm.konst(33, 0x1_8000_0000);
                    let hi = tm.konst(33, 0x7fff_ffff);
                    let (low, high) = (tm.slt(v, lo), tm.slt(hi, v));
                    let v = tm.ite(high, hi, v);
                    tm.ite(low, lo, v)
                };
                let (x, y) = (self.reg(ctx, rm), self.reg(ctx, rn));
                let (x, mut y) = (ctx.tm.sext(x, 33), ctx.tm.sext(y, 33));
                if double {
                    let twice = ctx.tm.add(y, y);
                    y = clamp(ctx, twice);
                }
                let sum = if sub { ctx.tm.sub(x, y) } else { ctx.tm.add(x, y) };
                let res = clamp(ctx, sum);
                self.set(rd, ctx.tm.trunc(res, 32))
            }
            Op::Sel { rd, rn, rm } => {
                let (a, b) = (self.reg(ctx, rn), self.reg(ctx, rm));
                let mut result: Option<T> = None;
                for i in 0..4u8 {
                    let g = ctx.tm.extract(self.ge, i, 1);
                    let (x, y) = (ctx.tm.extract(a, 8 * i, 8), ctx.tm.extract(b, 8 * i, 8));
                    let byte = ctx.tm.ite(g, x, y);
                    result = Some(match result {
                        None => byte,
                        Some(lo) => ctx.tm.concat(byte, lo),
                    });
                }
                self.set(rd, result.expect("four bytes"))
            }
            Op::Extend16 {
                signed,
                rd,
                rn,
                rm,
                rotation,
            } => {
                let x = self.reg(ctx, rm);
                let x = Self::ror_c(ctx, x, rotation);
                let (b0, b2) = (ctx.tm.extract(x, 0, 8), ctx.tm.extract(x, 16, 8));
                let (mut lo, mut hi) = (ctx.tm.resize(b0, 16, signed), ctx.tm.resize(b2, 16, signed));
                if let Some(rn) = rn {
                    let a = self.reg(ctx, rn);
                    let (alo, ahi) = (ctx.tm.extract(a, 0, 16), ctx.tm.extract(a, 16, 16));
                    lo = ctx.tm.add(alo, lo);
                    hi = ctx.tm.add(ahi, hi);
                }
                let v = ctx.tm.concat(hi, lo);
                self.set(rd, v)
            }
            Op::Extend {
                signed,
                size,
                rd,
                rn,
                rm,
                rotation,
            } => {
                let x = self.reg(ctx, rm);
                let x = Self::ror_c(ctx, x, rotation);
                let low = ctx.tm.extract(x, 0, size * 8);
                let mut v = ctx.tm.resize(low, 32, signed);
                if let Some(rn) = rn {
                    let a = self.reg(ctx, rn);
                    v = ctx.tm.add(a, v);
                }
                self.set(rd, v)
            }
            Op::Clz { rd, rm } => {
                let x = self.reg(ctx, rm);
                let v = ctx.tm.clz(x);
                self.set(rd, v)
            }
            Op::Rbit { rd, rm } => {
                let x = self.reg(ctx, rm);
                let mut acc = ctx.tm.extract(x, 31, 1);
                for i in 1..32u8 {
                    let b = ctx.tm.extract(x, 31 - i, 1);
                    acc = ctx.tm.concat(b, acc);
                }
                self.set(rd, acc)
            }
            Op::Rev { rd, rm } => {
                let x = self.reg(ctx, rm);
                let v = Self::bytes(ctx, x, &[3, 2, 1, 0]);
                self.set(rd, v)
            }
            Op::Rev16 { rd, rm } => {
                let x = self.reg(ctx, rm);
                let v = Self::bytes(ctx, x, &[1, 0, 3, 2]);
                self.set(rd, v)
            }
            Op::Revsh { rd, rm } => {
                let x = self.reg(ctx, rm);
                let h = Self::bytes(ctx, x, &[1, 0]);
                let v = ctx.tm.sext(h, 32);
                self.set(rd, v)
            }
            Op::Sat {
                signed,
                rd,
                rn,
                bits,
                shift,
                amount,
            } => {
                let x = self.reg(ctx, rn);
                let (v, _) = self.shifted(ctx, x, shift, amount, false);
                let tm = &mut ctx.tm;
                let (lo, hi) = if signed {
                    let b = bits.clamp(1, 32) as u32;
                    let hi = ((1u64 << (b - 1)) - 1) as u32;
                    (!hi, hi)
                } else {
                    (
                        0,
                        if bits >= 32 {
                            u32::MAX
                        } else {
                            ((1u64 << bits) - 1) as u32
                        },
                    )
                };
                let (klo, khi) = (tm.konst(32, lo as u64), tm.konst(32, hi as u64));
                let below = tm.slt(v, klo);
                let res = if !signed && bits >= 31 {
                    // The upper bound is not representable as a signed comparison bound: only clamp negatives.
                    tm.ite(below, klo, v)
                } else {
                    let above = tm.slt(khi, v);
                    let inner = tm.ite(above, khi, v);
                    tm.ite(below, klo, inner)
                };
                self.set(rd, res)
            }
            Op::Vfp(v) => self.exec_vfp(ctx, image, v)?,
            Op::Nop => Flow::Next,
            Op::Udf => Flow::Exit(Exit::Trap),
            // An exception is taken here (or, for the instructions below that wait for one or
            // let one in, may well be): its frame goes below the stack pointer, and what the
            // code kept there is gone, as after a call.
            Op::Bkpt(n) => {
                self.privileged_msp = false;
                self.forget_below_sp(ctx);
                Flow::Exit(Exit::Asm {
                    name: format!("bkpt {n}"),
                    arg: None,
                    out: None,
                })
            }
            Op::Svc(n) => {
                self.privileged_msp = false;
                self.forget_below_sp(ctx);
                Flow::Exit(Exit::Asm {
                    name: format!("svc {n}"),
                    arg: None,
                    out: None,
                })
            }
            // BLXNS: a call of the address in the register (into the non-secure state where
            // its bit 0 is clear), returning to the next instruction: the call is an exit of
            // its own name, with the target as for a call through a pointer, which the driver
            // finishes as any call (see `qualify`, which proves libgcc's routine making it).
            Op::Sys(SysOp::Blxns { rm }) => {
                self.privileged_msp = false;
                self.entered = true;
                self.indirect = Some(self.reg(ctx, rm));
                self.call_addr = None;
                self.regs[14] = ctx.tm.konst(32, FNC_RETURN as u64);
                self.pc = next;
                return Ok(Flow::Exit(Exit::Call {
                    name: crate::c::exec::NONSECURE.to_string(),
                }));
            }
            // VLSTM / VLLDM.  Without a floating-point unit (the core's records) both are no
            // operations (ARMv8-M).  With one, VLSTM stores the secure floating-point state (if
            // the secure state has one) and clears the registers, so that the non-secure code
            // called next finds none of it; VLLDM brings it back.  Modelled so: the registers
            // are kept by the machine, not in the frame, and are zero until VLLDM, which
            // restores them.  (Where the secure state has no floating-point context the
            // instructions do nothing, and the registers hold nothing of it to find or keep.)
            Op::Sys(SysOp::Vlsm { load, .. }) => {
                if self.profile.allows(Need::V8M) == Some(false) {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                if !self.fp_absent && self.profile.allows(Need::Fp) != Some(false) {
                    if load {
                        let Some(saved) = self.vlstm.take() else {
                            return Err(Stop::Unsupported(format!(
                                "instruction `{insn}` at {:#x} with no VLSTM before it",
                                self.pc
                            )));
                        };
                        self.fregs = saved;
                    } else {
                        self.vlstm = Some(self.fregs);
                        let zero = ctx.tm.konst(32, 0);
                        self.fregs = [zero; 32];
                    }
                }
                Flow::Next
            }
            // MSR APSR_nzcvq: N, Z, C, V from bits 31 to 28.  (Q, bit 27, is not modelled: no
            // instruction the executor runs reads it.)
            Op::Sys(SysOp::MsrApsr { rn }) => {
                let v = self.reg(ctx, rn);
                let bit = |ctx: &mut Ctx, i: u8| ctx.tm.extract(v, i, 1);
                self.flags = Flags::Nzcv(bit(ctx, 31), bit(ctx, 30), bit(ctx, 29), bit(ctx, 28));
                Flow::Next
            }
            Op::Sys(op) => {
                let Some(name) = op.event_name() else {
                    return Err(Stop::Unsupported(format!("instruction `{insn}` at {:#x}", self.pc)));
                };
                let (arg, out) = match op {
                    SysOp::Mrs { rd, .. } => (None, Some(rd)),
                    // A privileged write to the inactive PSP is observable
                    // but leaves r13 (MSP) and the current frame unchanged.
                    SysOp::Msr { sysm: 9, rn } if self.privileged_msp => {
                        ctx.used_privileged_msp = true;
                        (Some(self.reg(ctx, rn)), None)
                    }
                    SysOp::Msr { sysm: 9, .. } => {
                        let why = if ctx.privileged_msp {
                            "privilege or active stack is no longer known"
                        } else {
                            "switching stacks is not modelled (inactive PSP requires --assume privileged-msp)"
                        };
                        return Err(Stop::Unsupported(if self.asm_text {
                            format!("inline asm `{insn}`: {why}")
                        } else {
                            format!("instruction `{insn}` at {:#x}: {why}", self.pc)
                        }));
                    }
                    SysOp::Msr { sysm: 8 | 20, .. } => {
                        return Err(Stop::Unsupported(format!(
                            "instruction `{insn}` at {:#x}: switching stacks is not modelled",
                            self.pc
                        )));
                    }
                    SysOp::Msr { rn, .. } => (Some(self.reg(ctx, rn)), None),
                    _ => (None, None),
                };
                self.forget_below_sp(ctx);
                Flow::Exit(Exit::Asm { name, arg, out })
            }
            Op::Unsupported(_) => {
                return Err(Stop::Unsupported(format!("instruction `{insn}` at {:#x}", self.pc)));
            }
        })
    }

    /// Assemble a value from bytes of `x`: `order[k]` is the source byte index of result byte `k`.
    fn bytes(ctx: &mut Ctx, x: T, order: &[u8]) -> T {
        let mut acc = ctx.tm.extract(x, order[0] * 8, 8);
        for &o in &order[1..] {
            let b = ctx.tm.extract(x, o * 8, 8);
            acc = ctx.tm.concat(b, acc);
        }
        acc
    }

    fn insert_field(&self, ctx: &mut Ctx, rd: Reg, mid: T, lsb: u8, width: u8) -> T {
        let old = self.reg(ctx, rd);
        let mut v = mid;
        if lsb > 0 {
            let lo = ctx.tm.extract(old, 0, lsb);
            v = ctx.tm.concat(v, lo);
        }
        if lsb + width < 32 {
            let hi = ctx.tm.extract(old, lsb + width, 32 - lsb - width);
            v = ctx.tm.concat(hi, v);
        }
        v
    }

    /// A switch can load the same address into pc from several different
    /// words. `image_init` records a load at a unique address. For an indexed
    /// jump with the address still symbolic, count just those table words
    /// selected by some input of the completed path, like arms of a merge.
    ///
    /// The words asked about are those the path leaves the index (`rm`) a way to: the table
    /// has as many entries as the smallest bound the path condition puts on the index, as
    /// that of a table branch has (`table_groups`).  That is a fact of the path, the same in
    /// every kind of image: a raw image, which marks no data among its code, was left
    /// without the entries that share a destination, which the same code in an ELF file was
    /// credited with (issue #274).  Only where the path puts no bound on the index are the
    /// words asked about those the image marks as data from the table's base on (a `$d`
    /// mapping symbol).  Either only chooses the questions: a word is counted when an input
    /// of the completed path reads it (`Ctx::feasible_arms`), never for being in the range.
    fn cover_jump_table(&self, ctx: &mut Ctx, image: &Image, (rn, rm): (Reg, Reg), addr: T) {
        let Some(base) = ctx.tm.as_const(self.regs[rn as usize]).map(|v| v as u32) else {
            return;
        };
        let end = match Self::index_bound(ctx, self.regs[rm as usize]) {
            Some(n) => base.saturating_add(4 * n),
            // The same data marker can also cover literals or alignment before the table.
            None => match image.data_ranges.iter().find(|&&(lo, hi)| lo <= base && base < hi) {
                Some(&(_, end)) => end,
                None => return,
            },
        };
        let outer = ctx.guard();
        for at in (base..end).step_by(4).take(MAX_JUMP_TARGETS) {
            if end - at < 4 || image.read_const(at, 4).is_none() {
                break;
            }
            let word = ctx.tm.konst(32, at as u64);
            let selected = ctx.tm.eq(addr, word);
            let guard = ctx.tm.and(outer, selected);
            ctx.arms.push(Arm {
                guard,
                cov: Vec::new(),
                insns: Vec::new(),
                data: vec![(at, 4)],
                table_entry: true,
            });
        }
    }

    /// The smallest bound the path condition puts on `idx`, up to `MAX_JUMP_TARGETS`: the
    /// number of values it leaves an index that counts from zero.  None when it puts none.
    ///
    /// Asked for what a report counts, not for a proof: the questions leave no trace
    /// (whether a proof relied on the compilers' model is as it was).
    fn index_bound(ctx: &mut Ctx, idx: T) -> Option<u32> {
        let model_used = ctx.model_used;
        let bounded = |ctx: &mut Ctx, n: u32| {
            let k = ctx.tm.konst(32, n as u64);
            let c = ctx.tm.ult(idx, k);
            ctx.implied(c)
        };
        let most = MAX_JUMP_TARGETS as u32;
        let mut hi = 1u32;
        while hi <= most && !bounded(ctx, hi) {
            hi *= 2;
        }
        let mut found = None;
        if hi <= most {
            let mut lo = hi / 2; // not a bound (or zero)
            while lo + 1 < hi {
                let mid = (lo + hi) / 2;
                if bounded(ctx, mid) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            found = Some(hi);
        }
        ctx.model_used = model_used;
        found
    }

    /// The entries of the table branch whose table is at `base` (bytes, or halfwords if
    /// `half`) and index `idx`, grouped by target: (the condition on the index under which
    /// the entry is one of the group's, the entry, the indices).  The conditions are apart,
    /// and on the path the index is one of the table's (the table has as many entries as
    /// the smallest bound the path puts on the index).
    fn table_groups(
        &mut self,
        ctx: &mut Ctx,
        image: &Image,
        base: u32,
        idx: T,
        half: bool,
    ) -> R<Vec<(T, u32, Vec<u32>)>> {
        // Number of entries: the smallest bound the path condition puts on the index.
        let bounded = |ctx: &mut Ctx, n: u32| {
            let k = ctx.tm.konst(32, n as u64);
            let c = ctx.tm.ult(idx, k);
            ctx.implied(c)
        };
        let mut hi = 1u32;
        while hi <= 1024 && !bounded(ctx, hi) {
            hi *= 2;
        }
        if hi > 1024 {
            return Err(Stop::Unsupported(format!(
                "table branch with more than 1024 entries at {:#x}",
                self.pc
            )));
        }
        let mut lo = hi / 2; // not a bound (or zero)
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if bounded(ctx, mid) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        // Group the entries by target, so that a path forks once per target and not once per entry.
        let esize = if half { 2u32 } else { 1 };
        let mut groups: std::collections::BTreeMap<u32, Vec<u32>> = std::collections::BTreeMap::new();
        for i in 0..hi {
            let eaddr = base.wrapping_add(esize * i);
            let Some(bytes) = image.read(eaddr, esize) else {
                return Err(Stop::Unsupported(format!(
                    "branch table outside the image at {eaddr:#x}"
                )));
            };
            let entry = if half {
                u16::from_le_bytes([bytes[0], bytes[1]]) as u32
            } else {
                bytes[0] as u32
            };
            groups.entry(entry).or_default().push(i);
        }
        let mut out = Vec::new();
        for (entry, members) in groups {
            // Disjunction over runs of consecutive indices.
            let mut cond = ctx.tm.konst(1, 0);
            let mut j = 0;
            while j < members.len() {
                let start = members[j];
                let mut len = 1u32;
                while j + (len as usize) < members.len() && members[j + len as usize] == start + len {
                    len += 1;
                }
                let off = ctx.tm.add_const(idx, (start as u64).wrapping_neg());
                let k = ctx.tm.konst(32, len as u64);
                let c = ctx.tm.ult(off, k);
                cond = ctx.tm.or(cond, c);
                j += len as usize;
            }
            out.push((cond, entry, members));
        }
        Ok(out)
    }

    /// Every value the computed target `target` may have on the path, in order, when it is
    /// sure to be in the image's code; None when it may be elsewhere.
    fn code_targets(&mut self, ctx: &mut Ctx, image: &Image, target: T) -> R<Option<Vec<u64>>> {
        // First whether the target is between the first and the end of the last code
        // segment: an input that puts it outside is one that puts it outside every code
        // segment, and the answer is the same as below without a test per segment (a
        // relocatable object has a section per function: hundreds of terms, built anew for
        // every target, a pointer read from memory most often).  Anything but such an input
        // (proved inside, or the solver gave up) goes on to the test per segment, so the
        // outcome is the one that test gives; the question leaves no trace (whether a proof
        // relied on the compilers' model is as it was).
        let mut exec = image.segments.iter().filter(|s| s.exec);
        if let Some(first) = exec.next() {
            let (mut lo, mut hi) = (first.addr as u64, first.addr as u64 + first.data.len() as u64);
            let mut several = false;
            for s in exec {
                several = true;
                lo = lo.min(s.addr as u64);
                hi = hi.max(s.addr as u64 + s.data.len() as u64);
            }
            if several && hi - lo < 1 << 32 {
                let off = ctx.tm.add_const(target, lo.wrapping_neg());
                let len = ctx.tm.konst(32, hi - lo);
                let inside = ctx.tm.ult(off, len);
                let model_used = ctx.model_used;
                let outside = matches!(ctx.check(inside), Err(Some(_)));
                ctx.model_used = model_used;
                if outside {
                    return Ok(None);
                }
            }
        }
        let mut in_code = ctx.tm.fals();
        for s in image.segments.iter().filter(|s| s.exec) {
            let base = ctx.tm.konst(32, s.addr as u64);
            let off = ctx.tm.sub(target, base);
            let len = ctx.tm.konst(32, s.data.len() as u64);
            let inside = ctx.tm.ult(off, len);
            in_code = ctx.tm.or(in_code, inside);
        }
        if !ctx.implied(in_code) {
            return Ok(None);
        }
        let mut values: Vec<u64> = Vec::new();
        let mut known = ctx.tm.fals();
        loop {
            ctx.check_deadline()?;
            match ctx.check(known) {
                Ok(()) => break,
                Err(Some(env)) => {
                    let v = ctx.tm.eval(target, &env, &mut Default::default());
                    if values.contains(&v) || values.len() >= MAX_JUMP_TARGETS {
                        return Err(Stop::Unsupported(format!(
                            "computed jump at {:#x} with too many possible targets",
                            self.pc
                        )));
                    }
                    values.push(v);
                    let k = ctx.tm.konst(32, v);
                    let e = ctx.tm.eq(target, k);
                    known = ctx.tm.or(known, e);
                }
                Err(None) => {
                    return Err(Stop::Inconclusive(format!(
                        "targets of the computed jump at {:#x}: prover gave up",
                        self.pc
                    )));
                }
            }
        }
        values.sort_unstable();
        Ok(Some(values))
    }

    /// A computed jump (`target`, not a call) to one of a few places in the function that
    /// meet again a little further on, as a `switch` compiled to a table of addresses or of
    /// offsets does: run every way at once, up to where they meet, and continue with one
    /// state in which what they left differently is a choice on the target.  Returns
    /// whether every way returned from the function, if that was done; if not (the state
    /// untouched), the target's values if they were listed (for `resolve_target`).
    ///
    /// The ways are merged one at a time, as the conditional branch "to the first target,
    /// or else the jump to the rest" (`merge_sides`, which joins the two sides exactly or
    /// refuses), the last way without a condition of its own: `code_targets` proved that
    /// on this path the target is one of the values it lists, so where it is none of the
    /// others it is the last.  Each way runs from the address the jump would go to, as the
    /// path that `resolve_target` would have opened for that value does.
    #[allow(clippy::too_many_arguments)]
    fn merge_jump(
        &mut self,
        ctx: &mut Ctx,
        image: &Image,
        lr0: T,
        classify: &dyn Fn(u32) -> Callee,
        target: T,
        exchange: bool,
    ) -> R<Result<bool, Option<Vec<u64>>>> {
        // (Not where a jump back is watched for, as a loop's: see `jump`.  The ways may
        // jump back.)
        if self.halt_back.is_some() || self.watch_back.is_some() || self.hit_wait || self.cond_hit.is_some() {
            return Ok(Err(None));
        }
        if ctx.unique_value(target).is_some() {
            return Ok(Err(None));
        }
        // (A call through a pointer the source calls through: see `resolve_target`.)
        for t in self.known_indirect.clone() {
            let same = ctx.tm.eq(target, t);
            if t == target || ctx.implied(same) {
                return Ok(Err(None));
            }
        }
        let Some(values) = self.code_targets(ctx, image, target)? else {
            return Ok(Err(None));
        };
        if values.len() < 2 || values.len() > MAX_MERGED_TARGETS {
            return Ok(Err(Some(values)));
        }
        // (way, whether it may be merged)
        let mut ways: Vec<((T, u32), bool)> = (values.iter())
            .map(|&v| {
                let k = ctx.tm.konst(32, v);
                let addr = v as u32 & !1;
                let fits = !(exchange && v & 1 == 0)
                    && matches!(classify(addr), Callee::Internal)
                    && image.segment_at(addr).is_some_and(|s| s.exec)
                    && !image.is_data_in_code(addr);
                ((ctx.tm.eq(target, k), addr), fits)
            })
            .collect();
        let starts = |ways: &[((T, u32), bool)]| -> Vec<u32> { ways.iter().map(|w| w.0.1).collect() };
        let mut join = None;
        if ways.iter().all(|w| w.1) {
            join = jump_join(image, &starts(&ways));
        }
        if join.is_none() {
            // The enumeration may list a value the target cannot have (it reads the value off
            // a model, and may not see there what a load from the image gives): such a way
            // can be left out, the target is still one of the others.  (Asked only when the
            // ways do not meet as they are: each is a question to the prover.)
            let n = ways.len();
            ways.retain(|w| ctx.probe(w.0.0) != Open::Known(false));
            if ways.len() == n || ways.len() < 2 || ways.iter().any(|w| !w.1) {
                return Ok(Err(Some(values)));
            }
            join = jump_join(image, &starts(&ways));
        }
        let Some(join) = join else {
            return Ok(Err(Some(values)));
        };
        let ways: Vec<(T, u32)> = ways.into_iter().map(|w| w.0).collect();
        match self.merge_to(ctx, image, lr0, classify, &ways, join)? {
            Some(returned) => Ok(Ok(returned)),
            None => Ok(Err(Some(values))),
        }
    }

    /// A table branch (`tbb`, `tbh`) at `pc`, its ways merged as `merge_jump` merges those of
    /// a computed jump: the groups of entries of the table (`table_groups`) partition the
    /// values the path leaves the index, so where the index is in none of the other groups
    /// it is in the last.  None (the state untouched) when not merged.
    #[allow(clippy::too_many_arguments)]
    fn merge_table(
        &mut self,
        ctx: &mut Ctx,
        image: &Image,
        lr0: T,
        classify: &dyn Fn(u32) -> Callee,
        pc: u32,
        (rn, rm, half): (Reg, Reg, bool),
    ) -> R<Option<bool>> {
        if self.halt_back.is_some()
            || self.watch_back.is_some()
            || self.hit_wait
            || self.cond_hit.is_some()
            || self.asm_text
            || self.itstate != 0
        {
            return Ok(None);
        }
        let base = self.reg(ctx, rn);
        let Some(base) = ctx.tm.as_const(base) else {
            return Ok(None);
        };
        let idx = self.reg(ctx, rm);
        let groups = self.table_groups(ctx, image, base as u32, idx, half)?;
        if groups.len() < 2 || groups.len() > MAX_MERGED_TARGETS {
            return Ok(None);
        }
        let ways: Vec<(T, u32)> = (groups.iter())
            .map(|(c, entry, _)| (*c, pc.wrapping_add(4).wrapping_add(2 * entry)))
            .collect();
        if ways.iter().any(|w| !matches!(classify(w.1), Callee::Internal)) {
            return Ok(None);
        }
        let starts: Vec<u32> = ways.iter().map(|w| w.1).collect();
        let Some(join) = jump_join(image, &starts) else {
            return Ok(None);
        };
        let done = self.merge_to(ctx, image, lr0, classify, &ways, join)?;
        if done.is_some() {
            let esize = if half { 2u32 } else { 1 };
            for (_, _, members) in &groups {
                for &i in members {
                    self.data_covered
                        .push(((base as u32).wrapping_add(esize * i), esize as u8));
                }
            }
        }
        Ok(done)
    }

    /// Merge the ways of a transfer of control to one of `ways` (condition, address) up to
    /// `join` (see `merge_jump`): whether every way returned, or None with the state
    /// untouched if not merged.
    fn merge_to(
        &mut self,
        ctx: &mut Ctx,
        image: &Image,
        lr0: T,
        classify: &dyn Fn(u32) -> Callee,
        ways: &[(T, u32)],
        mut join: u32,
    ) -> R<Option<bool>> {
        // Ways that each return, in a function the path called (the link register holds a
        // constant address of the code, not the return address of the function being
        // verified): they meet where that call returns.  (Any address may be where the arms
        // stop: an arm that does not stop there is not merged.)
        if join == JOIN_EXIT
            && let Some(back) = ctx.tm.as_const(self.regs[14])
            && image.segment_at(back as u32 & !1).is_some_and(|s| s.exec)
        {
            join = back as u32 & !1;
        }
        let base = self.clone();
        let narms = ctx.arms.len();
        let Some(returned) = self.merge_ways(ctx, image, lr0, classify, ways, join)? else {
            ctx.arms.truncate(narms);
            *self = base;
            return Ok(None);
        };
        for w in ways {
            self.leader(w.1);
        }
        if join != JOIN_EXIT {
            self.leader(join);
            self.pc = join;
        }
        self.via = None;
        Ok(Some(returned))
    }

    /// The jump to one of `ways` (condition, address), every condition but the last one's
    /// undecided, merged up to `join` (see `merge_jump`).
    fn merge_ways(
        &mut self,
        ctx: &mut Ctx,
        image: &Image,
        lr0: T,
        classify: &dyn Fn(u32) -> Callee,
        ways: &[(T, u32)],
        join: u32,
    ) -> R<Option<bool>> {
        let [(c, first), rest @ ..] = ways else {
            return Ok(None);
        };
        if rest.is_empty() {
            return Ok(self.run_arm(ctx, image, lr0, classify, *first, join));
        }
        match ctx.probe(*c) {
            Open::Known(true) => return Ok(self.run_arm(ctx, image, lr0, classify, *first, join)),
            Open::Known(false) => return self.merge_ways(ctx, image, lr0, classify, rest, join),
            Open::Unsure => return Ok(None),
            Open::Both => {}
        }
        self.merge_sides(ctx, *c, image, &mut |m: &mut Self, ctx: &mut Ctx, taken: bool| {
            if taken {
                m.run_arm(ctx, image, lr0, classify, *first, join)
            } else {
                m.merge_ways(ctx, image, lr0, classify, rest, join).ok().flatten()
            }
        })
    }

    /// The address a non-constant branch target designates, splitting the path when several
    /// are possible.  None when the target is a pointer to unknown code.
    ///
    /// * A value pinned by the path condition is used as is.
    /// * A target that can only be an address inside the code of the image (a jump table of
    ///   absolute addresses, a table of functions) is resolved by enumerating every feasible
    ///   value with the prover; the path forks over them in ascending order.
    /// * Any other pointer may designate one of the known functions (tried in ascending
    ///   order, as the C executor does) or code the image does not contain.
    ///
    /// `listed`: the values `code_targets` gave for the target, if it was asked already.
    fn resolve_target(&mut self, ctx: &mut Ctx, image: &Image, target: T, listed: Option<Vec<u64>>) -> R<Option<u64>> {
        if let Some(v) = ctx.unique_value(target) {
            return Ok(Some(v));
        }
        // The value of a pointer the source calls through on this path as a call of unknown
        // code (`known_indirect`): the binary transfers control to the same address, so it is
        // that call, compared as the event it is on both sides (same target, same arguments,
        // same memory), without telling the possible targets apart.  Sound whatever the
        // address is: the event's comparison proves the binary's target equal to the
        // source's (`target of call #k through a pointer`), and code reached through equal
        // addresses is the same code.  (Telling them apart instead splits the path once per
        // function a table of pointers in the code holds: a dispatch through such a table,
        // `compile_function[kind](comp, pns)`, is then a chain of as many branches.)
        for t in self.known_indirect.clone() {
            let same = ctx.tm.eq(target, t);
            if t == target || ctx.implied(same) {
                return Ok(None);
            }
        }
        let values = match listed {
            Some(v) => Some(v),
            None => self.code_targets(ctx, image, target)?,
        };
        if let Some(values) = values {
            for &v in &values {
                let k = ctx.tm.konst(32, v);
                let c = ctx.tm.eq(target, k);
                if ctx.branch(c)? {
                    return Ok(Some(v));
                }
            }
            // Every feasible value was refused: the path is infeasible.
            return Err(Stop::Undefined);
        }
        if self.modular {
            return Ok(None);
        }
        for t in self.targets.clone() {
            let v = (t | 1) as u64;
            let k = ctx.tm.konst(32, v);
            let c = ctx.tm.eq(target, k);
            if ctx.branch(c)? {
                return Ok(Some(v));
            }
        }
        Ok(None)
    }

    /// Perform a control transfer.  Returns Some(exit) if execution leaves the machine.
    fn jump(
        &mut self,
        ctx: &mut Ctx,
        image: &Image,
        target: T,
        lr0: T,
        classify: &dyn Fn(u32) -> Callee,
        ret_to: Option<u32>,
    ) -> R<Option<Exit>> {
        let exchange = std::mem::take(&mut self.exchange);
        if target == lr0 {
            return Ok(Some(Exit::Return));
        }
        let v = match ctx.tm.as_const(target) {
            Some(v) => v,
            None => {
                self.ct_require(ctx, target, crate::ct::Show::Value, &|| {
                    "the target of a computed jump or call depends on secrets".to_string()
                });
                let ret = ctx.tm.eq(target, lr0);
                if ctx.implied(ret) {
                    return Ok(Some(Exit::Return));
                }
                let mut listed = None;
                if ctx.merge && self.ct.is_none() && ret_to.is_none() {
                    match self.merge_jump(ctx, image, lr0, classify, target, exchange)? {
                        Ok(returned) => return Ok(returned.then_some(Exit::Return)),
                        Err(values) => listed = values,
                    }
                }
                match self.resolve_target(ctx, image, target, listed)? {
                    Some(v) => v,
                    None => {
                        // A pointer to unknown code: the call is an observable event.
                        self.privileged_msp = false;
                        self.indirect = Some(target);
                        self.call_addr = None;
                        match ret_to {
                            Some(next) => self.pc = next,
                            None => self.resume_jump = Some(self.regs[14]),
                        }
                        return Ok(Some(Exit::Call {
                            name: INDIRECT.to_string(),
                        }));
                    }
                }
            }
        };
        if exchange && v & 1 == 0 {
            return Err(Stop::Unsupported(format!(
                "interworking branch at {:#x} to {v:#x}: the Thumb bit is clear",
                self.pc
            )));
        }
        let addr = v as u32 & !1;
        // (The code a call of a piece is the call of: the function's entry, see below.)
        let mut called = addr;
        let target_kind = classify(addr);
        if matches!(self.pc.checked_sub(addr), Some(8 | 16))
            && ret_to.is_none()
            && matches!(target_kind, Callee::Internal)
        {
            self.countdown(ctx, image, addr)?;
        }
        let callee = match target_kind {
            Callee::OnCall(_) if ret_to.is_none() => Callee::Internal,
            // A piece of a function compared as a call: where the test the function makes at
            // its entry leads to the piece with the state as it is, calling (or jumping to) the
            // piece does what calling (jumping to) the function does, and so it is that call
            // (see `entry_test`); where it does not, the piece's own code is run.  The path
            // forks if the state does not decide it, so neither side is assumed.
            Callee::Piece { name, entry } => match entry_test(ctx, image, entry, addr, &self.regs) {
                Some(c) if ctx.branch(c)? => {
                    called = entry & !1;
                    Callee::External(name)
                }
                _ => Callee::Internal,
            },
            c => c,
        };
        match callee {
            Callee::Piece { .. } => unreachable!("a piece is decided above"),
            Callee::Internal => {
                let back = addr <= self.pc && ret_to.is_none();
                // (A jump from code on no cycle to code on no cycle goes round no loop: see
                // `acyclic`.)
                let round = back
                    && !(self.acyclic.binary_search(&addr).is_ok() && self.acyclic.binary_search(&self.pc).is_ok());
                if back && !self.back_targets.contains(&addr) {
                    self.back_targets.push(addr);
                }
                if ret_to.is_none() {
                    self.leader(addr);
                }
                if back && self.first_back.is_none() && self.watch_back == Some(self.nev) {
                    self.first_back = Some(addr);
                    self.first_back_from = self.pc;
                    self.first_back_pos = ctx.pos;
                }
                if back && self.cond_hit.is_some() {
                    self.round_after_hit.0 = true;
                }
                if self.hit_wait && ret_to.is_none() {
                    self.cond_hit = Some((self.pc, addr, ctx.pos));
                }
                let from = std::mem::replace(&mut self.pc, addr);
                let run_start = std::mem::replace(&mut self.run_start, addr);
                if round
                    && self.halt_back == Some(self.nev)
                    && !self.halt_avoid.contains(&addr)
                    && self.halt_graph.as_ref().is_none_or(|g| {
                        self.visits.as_ref().is_some_and(|v| v.contains_key(&addr))
                            || closes_cycle(g, self.visits.as_ref(), (run_start, from), addr)
                    })
                {
                    if self.cuts.contains(&addr) {
                        self.cut_snaps.push(MachSnap {
                            via: self.via,
                            pc: addr,
                            regs: self.regs,
                            fregs: self.fregs,
                            mem: ctx.cut_memory(&self.mem)?,
                            nev: self.nev,
                            lits: self.branch_lits.len(),
                        });
                    }
                    return Ok(Some(Exit::Cut(addr)));
                }
                Ok(None)
            }
            Callee::External(name) | Callee::OnCall(name) => {
                self.privileged_msp = false;
                match ret_to {
                    Some(next) => {
                        self.pc = next;
                        if !self.call_returns.contains(&next) {
                            self.call_returns.push(next);
                        }
                    }
                    // Tail call: when the callee returns, control goes to the current LR.
                    None => self.resume_jump = Some(self.regs[14]),
                }
                self.call_addr = Some(called);
                Ok(Some(Exit::Call { name }))
            }
        }
    }

    /// The store of a store-exclusive (STREX, STLEX) at `a`: made where the monitor marks
    /// that address and size; `rd` = 0 if it stored, 1 if not.
    fn store_exclusive(&mut self, ctx: &mut Ctx, rd: Reg, rt: Reg, a: T, size: u8) -> R<Flow> {
        let status = match self.monitor.take() {
            None => 1,
            Some((m, ms)) if ms == size && ctx.tm.const_diff(a, m) == Some(0) => {
                let v = self.reg(ctx, rt);
                let v = ctx.tm.trunc(v, size * 8);
                self.wr_mem(ctx, a, size, v);
                ctx.exclusive_kept = true;
                0
            }
            Some(_) => {
                return Err(Stop::Unsupported(format!(
                    "store-exclusive at {:#x} to another place than the load-exclusive before it",
                    self.pc
                )));
            }
        };
        let v = ctx.tm.konst(32, status);
        Ok(self.set(rd, v))
    }

    /// Does the access of an instruction at `addr`, which must be a multiple of `align` (a
    /// power of two) for the instruction not to fault, fault on this path?  Forks the path
    /// where the path condition does not decide it: the misaligned way is a trap (a
    /// UsageFault or, on ARMv6-M, a HardFault), which the source must then make too.
    ///
    /// Which accesses fault where (ARMv7-M A3.2.1, ARMv6-M A3.2, ARMv8-M B6.3, "Alignment
    /// behavior"): LDM, STM, PUSH, POP, LDRD, STRD, the exclusive and acquire / release
    /// accesses and the floating-point loads and stores fault at an address that is not a
    /// multiple of their element size on every M-profile core (`always`).  A halfword or word
    /// LDR, STR, LDRH, STRH (`always` false) faults on ARMv6-M and ARMv8-M Baseline, which
    /// have no unaligned access at all, and on ARMv7-M and ARMv8-M Mainline where
    /// CCR.UNALIGN_TRP is set.  The image's build attributes may say that its code makes
    /// such accesses (`Profile::unaligned`, `Tag_CPU_unaligned_access`, which GCC and clang
    /// record unless `-mno-unaligned-access`): they declare a core that makes them, as they
    /// declare its architecture, and the access does not fault there.  Nothing else in the
    /// image shows that bit: it resets to 0, but start-up code, a boot loader that ran before
    /// the image, or a debugger may set it, and whether code of the image writes it (a store
    /// to 0xE000ED14, through an address it may compute in any way) is not something a
    /// reading of the image settles. For a raw binary, --unalign-trp-clear
    /// declares the setting explicitly. Without either declaration the
    /// access may fault on every core.  A function is proved only where its accesses that
    /// may fault are aligned on every path the source defines.
    ///
    /// Why the cheap answers are exact: the low bits of `addr` are a term (`low`); where it is
    /// a constant (a constant address, a constant distance from the entry stack pointer,
    /// whose low three bits are zero under the AAPCS, see `Terms::set_aligned`, or a sum of
    /// multiples of `align`, see `Terms::known_zero`) it is the answer.  Otherwise `low == 0`
    /// is looked for among the path's conditions and the source's conditions of definedness
    /// (`Ctx::ub`, where an access through a pointer to a type of alignment `a` puts that the
    /// address is a multiple of `a`, C11 6.3.2.3p7): one there, or one that says that a
    /// wider field of the same term is zero, implies it; this is what `Ctx::branch` would find
    /// with the solver.  Anything else is the branch.  Only a path the source defines is
    /// compared at all, so a misaligned way the source's conditions rule out is never taken.
    pub(crate) fn align_fault(&mut self, ctx: &mut Ctx, addr: T, align: u8, always: bool) -> R<bool> {
        self.align_trap = None;
        if align <= 1 || !always && self.profile.unaligned && self.profile.arch.is_some_and(Arch::mainline) {
            return Ok(false);
        }
        let bits = align.trailing_zeros() as u8;
        let mask = align as u64 - 1;
        if ctx.tm.known_zero(addr, 0) & mask == mask {
            return Ok(false);
        }
        let low = ctx.tm.extract(addr, 0, bits);
        let mut open = None;
        let aligned = match ctx.tm.as_const(low) {
            Some(v) => v == 0,
            None => {
                let zero = ctx.tm.konst(bits, 0);
                let ok = ctx.tm.eq(low, zero);
                if ctx.tm.is_true(ok) || known_fact(ctx, ok) || field_zero(ctx, low) {
                    true
                } else if self.sampling {
                    // (A sample proves nothing, and every guess it suggests is checked by
                    // the base case and the step, on every path, where the access forks as
                    // below.  Its misaligned way, a trap, ends the sample where it shows
                    // nothing of the loops; the branch would also take one of the sample's
                    // decisions, and so move every later decision of the pattern it follows
                    // to another branch: the samples would no longer be those of the
                    // function without the access.)
                    true
                } else {
                    ctx.fork_kind = 0;
                    // (The trap ends the path at once: see `Ctx::uncounted`.)
                    ctx.next_uncounted = true;
                    let r = ctx.branch(ok)?;
                    if std::env::var_os("CVERIF_DEBUG_ALIGN").is_some() {
                        eprintln!("align {:#x}: {} -> {r}", self.pc, ctx.tm.show(addr));
                    }
                    // (A way chosen after a sample of the inputs, see `Ctx::branch`, which
                    // need not meet the source's conditions of definedness: where they hold
                    // the address aligned, no input the source defines takes it.)
                    if !r && ctx.implied(ok) {
                        return Err(Stop::Undefined);
                    }
                    open = Some(ok);
                    r
                }
            }
        };
        if aligned {
            return Ok(false);
        }
        self.align_trap = open;
        let core = match self.profile.arch {
            _ if always => "on every M-profile core".to_string(),
            Some(a @ (Arch::V6M | Arch::V8MBase)) => format!("on {}", a.name()),
            Some(a) => format!(
                "on {} where CCR.UNALIGN_TRP is set (the build attributes do not declare unaligned accesses)",
                a.name()
            ),
            None => "on ARMv6-M, and elsewhere where CCR.UNALIGN_TRP is set".to_string(),
        };
        self.trap_why = Some(format!(
            "the access at {:#x} is at an address that is not a multiple of {align}, which faults {core}",
            self.pc
        ));
        Ok(true)
    }

    /// Bits [1:0] of SP are SBZP: writing a non-zero value to them is UNPREDICTABLE (ARMv7-M
    /// A5.1.3; the pseudocode, ARMv6-M and ARMv8-M ignore them, so `add sp, #2` leaves SP as it
    /// was).  The stack pointer is word-aligned at entry, so a change by a multiple of four keeps
    /// it aligned.
    ///
    /// Ok when the value written is a multiple of 4 on every input of the path; Err(true) when
    /// the solver found an input where it is not, Err(false) when it could not decide.
    ///
    /// Why the cheap answers are exact: `before` is the stack pointer as it was, itself
    /// checked when it was written (or the entry value, a multiple of 4 on every M-profile core
    /// and of 8 at a public interface), so a constant change keeps it aligned exactly when the
    /// change is a multiple of 4.  `Terms::known_zero` reads the low bits off the term's form:
    /// a sum is a multiple of `2^k` where every summand is (`sp - (n << 5)`: the entry stack
    /// pointer, a multiple of 8 by what the run was started with, see `Terms::set_aligned`,
    /// minus the frame's constant and a multiple of 32), whatever the path did before, loops
    /// included.  The facts it rests on are those of the path's start, which `Ctx::pc` holds
    /// too, so it answers only what the solver would, without depending on whether the solver
    /// is still able to answer (a function's solver that has reached its size cap answers
    /// nothing, and the write was then refused as possibly unaligned).
    fn sp_stays_aligned(&self, ctx: &mut Ctx, before: T) -> Result<(), bool> {
        let sp = self.regs[13];
        let yes = |b: bool| if b { Ok(()) } else { Err(true) };
        if let Some(d) = ctx.tm.const_diff(sp, before) {
            return yes(d & 3 == 0);
        }
        if let Some(v) = ctx.tm.as_const(sp) {
            return yes(v & 3 == 0);
        }
        if ctx.tm.known_zero(sp, 0) & 3 == 3 {
            return Ok(());
        }
        let low = ctx.tm.extract(sp, 0, 2);
        let zero = ctx.tm.konst(2, 0);
        let aligned = ctx.tm.eq(low, zero);
        ctx.check(aligned).map_err(|e| e.is_some())
    }

    /// Execute both sides of the branch on `cond`, which the path leaves undetermined (the
    /// caller asked), to `ways.1` when it holds, to `ways.0` otherwise, up to `join` and
    /// continue with one state in which every register, flag and memory cell the sides left
    /// differently is a choice on `cond`.
    /// Some(true): both sides returned from the function.  None, with the state untouched,
    /// when the region is not merged (see `CExec::merge_arms`); the caller then branches.
    #[allow(clippy::too_many_arguments)]
    fn merge_branch(
        &mut self,
        ctx: &mut Ctx,
        image: &Image,
        lr0: T,
        classify: &dyn Fn(u32) -> Callee,
        cond: T,
        ways: (u32, u32),
        join: u32,
    ) -> R<Option<bool>> {
        self.merge_sides(ctx, cond, image, &mut |m: &mut Self, ctx: &mut Ctx, taken: bool| {
            m.run_arm(ctx, image, lr0, classify, if taken { ways.1 } else { ways.0 }, join)
        })
    }

    /// Run the machine from `start` as an arm of a region that ends at `join`: whether it
    /// returned from the function (`JOIN_EXIT`), or None if it ended elsewhere.
    fn run_arm(
        &mut self,
        ctx: &mut Ctx,
        image: &Image,
        lr0: T,
        classify: &dyn Fn(u32) -> Callee,
        start: u32,
        join: u32,
    ) -> Option<bool> {
        let outer = self.join;
        let stops = self.stops.take();
        self.pc = start;
        self.join = Some(join);
        let r = self.run(ctx, image, lr0, classify);
        self.join = outer;
        self.stops = stops;
        ctx.merge_note(|| {
            format!(
                "binary arm {start:#x}..{join:#x}: {}",
                match &r {
                    Ok(Exit::Cut(a)) => format!("stops at {a:#x}"),
                    Ok(Exit::Return) => "returns".into(),
                    Ok(_) => "leaves".into(),
                    Err(e) => format!("{e:?}"),
                }
            )
        });
        match r {
            Ok(Exit::Cut(a)) if a == join => Some(false),
            Ok(Exit::Return) if join == JOIN_EXIT => Some(true),
            _ => None,
        }
    }

    /// What the machine code is doing where it recurses (see `stack::check`).
    const MERGING: &str = "following the machine code through branches that join again, one inside the other";

    /// `merge_branch` with `side` running the side taken where `cond` holds (true) or not
    /// (false), from the state before the branch: how it ended (see `run_arm`).
    fn merge_sides(
        &mut self,
        ctx: &mut Ctx,
        cond: T,
        image: &Image,
        side: &mut dyn FnMut(&mut Self, &mut Ctx, bool) -> Option<bool>,
    ) -> R<Option<bool>> {
        // (The ways of a jump table are merged one inside the other: `merge_ways`.)
        crate::stack::check(Self::MERGING);
        ctx.check_deadline()?;
        let narms = ctx.arms.len();
        let base = self.clone();
        let outer = ctx.guard();
        let n = ctx.tm.not(cond);
        let mut ends = Vec::new();
        let mut taken = None;
        let mut clean = true;
        for (g, way) in [(cond, true), (n, false)] {
            let mark = ctx.arm_begin(g);
            let end = side(self, ctx, way);
            // (The machine code has no undefined behaviour to assume away.)
            clean &= ctx.arm_end(&mark).is_empty();
            ends.push(end);
            if taken.is_none() {
                taken = Some(std::mem::replace(self, base.clone()));
            }
        }
        let a = taken.expect("two arms were run");
        let done = match (ends[0], ends[1]) {
            (Some(x), Some(y)) if x == y && clean && self.join_state(ctx, image, cond, outer, &base, a) => Some(x),
            _ => None,
        };
        match done {
            Some(_) => ctx.merge_done(),
            None => {
                ctx.merge_note(|| format!("binary: not merged at {:#x}", base.pc));
                ctx.arms.truncate(narms);
                *self = base;
                ctx.merges.1 += 1;
            }
        }
        Ok(done)
    }

    /// The branch at `from` to one of `ways` (condition, address; the conditions apart, and
    /// on the path one of them holds), when the ways run through a region without cycles
    /// (`dag_region`) that they leave at a few places: every way at once.  Returns whether
    /// the ways returned from the function, the state being then the one they leave, or,
    /// continuing where they leave the region, the state at one of those places, the path
    /// divided over them; None with the state untouched if this was not done.
    ///
    /// Why the state is exact.  Each state kept while the region is gone through stands
    /// with a condition (relative to the path) under which it is the state of the machine
    /// at its address: the ways' own at their starts.  An instruction where the way
    /// divides gives each of the places it may go to the state as it is, under the
    /// condition with the instruction's own for going there (a condition the prover says
    /// cannot hold, there, is left out: no way goes there).  The instructions up to the next
    /// place where states are gathered are executed under the condition (`Ctx::arm_begin`:
    /// nothing in between may divide the path).  Where several states arrive at one place,
    /// their conditions are apart (each way divides into conditions apart), and the state
    /// there is the one or the other according to them (`join_state`, which joins the two
    /// exactly or refuses), under the disjunction.  The places are taken in an order in
    /// which every way through the region visits them, so each is taken once every state
    /// that arrives there has (a way that goes elsewhere than the region says, or to a
    /// place already taken, makes the merge fail).  Where the ways leave the region every
    /// way has arrived, so the conditions of the states there cover the path: one left at a
    /// single place is the state; at several, the path divides over their conditions, the
    /// last needing none of its own.
    #[allow(clippy::too_many_arguments)]
    fn merge_dag(
        &mut self,
        ctx: &mut Ctx,
        image: &Image,
        lr0: T,
        classify: &dyn Fn(u32) -> Callee,
        from: u32,
        ways: &[(T, u32)],
    ) -> R<Option<bool>> {
        // (A region may jump back: not where a jump back is watched for, as a loop's.)
        if self.halt_back.is_some()
            || self.watch_back.is_some()
            || self.hit_wait
            || self.cond_hit.is_some()
            || self.asm_text
            || self.itstate != 0
            || self.stops.is_some()
        {
            return Ok(None);
        }
        let dag = match ctx.bin_dags.get(&from) {
            Some((cuts, d)) if *cuts == self.cuts => d.clone(),
            _ => {
                let starts: Vec<u32> = ways.iter().map(|w| w.1).collect();
                let d = dag_region(image, from, &starts, &self.cuts).map(std::sync::Arc::new);
                ctx.bin_dags.insert(from, (self.cuts.clone(), d.clone()));
                d
            }
        };
        let Some(dag) = dag else {
            return Ok(None);
        };
        ctx.check_deadline()?;
        let saved = self.clone();
        // Ways that return, in a function the path called (the link register holds a constant
        // address of the code, not the return address of the function being verified): they
        // arrive where that call returns (see `merge_to`).
        let mut base = self.clone();
        if dag.exits.contains(&JOIN_EXIT)
            && let Some(back) = ctx.tm.as_const(self.regs[14])
            && image.segment_at(back as u32 & !1).is_some_and(|s| s.exec)
        {
            base.dag_ret = Some(back as u32 & !1);
        }
        let narms = ctx.arms.len();
        let outer = ctx.guard();
        let Some(groups) = self.walk_dag(ctx, image, lr0, classify, &dag, &base, outer, ways) else {
            ctx.merge_note(|| format!("binary: region at {from:#x} not merged as a whole"));
            ctx.arms.truncate(narms);
            *self = saved;
            ctx.merges.1 += 1;
            return Ok(None);
        };
        ctx.merge_note(|| {
            format!(
                "binary: region at {from:#x} ({} places, exits {:x?}) merged, left at {:x?}",
                dag.order.len(),
                dag.exits,
                groups.iter().map(|g| g.0).collect::<Vec<_>>()
            )
        });
        ctx.merge_done();
        let n = groups.len();
        for (i, (at, g, m)) in groups.into_iter().enumerate() {
            if i + 1 < n {
                ctx.fork_kind = BIN_FORWARD;
                if !ctx.branch(g)? {
                    continue;
                }
            }
            *self = m;
            self.via = None;
            self.dag_ret = None;
            if at == JOIN_EXIT {
                return Ok(Some(true));
            }
            self.pc = at;
            self.leader(at);
            return Ok(Some(false));
        }
        unreachable!("the last place is taken without a condition")
    }

    /// Go through the region `dag` (see `merge_dag`) from `base`: for each place the ways
    /// leave it at (ascending), the condition under which they do and the state there.
    #[allow(clippy::too_many_arguments)]
    fn walk_dag(
        &self,
        ctx: &mut Ctx,
        image: &Image,
        lr0: T,
        classify: &dyn Fn(u32) -> Callee,
        dag: &Dag,
        base: &Self,
        outer: T,
        ways: &[(T, u32)],
    ) -> Option<Vec<(u32, T, Self)>> {
        let mut pending: HashMap<u32, Vec<(Dnf, Self)>> = HashMap::new();
        let mut taken: HashSet<u32> = HashSet::new();
        for &(c, a) in ways {
            if ctx.probe(c) == Open::Known(false) {
                continue;
            }
            let mut m = base.clone();
            m.pc = a;
            m.leader(a);
            pending.entry(a).or_default().push((vec![vec![c]], m));
        }
        for &at in &dag.order {
            let Some(states) = pending.remove(&at) else {
                continue;
            };
            taken.insert(at);
            let (dnf, mut m) = Self::gather(ctx, image, outer, base, states)?;
            let g = dnf_term(&mut ctx.tm, &dnf);
            m.pc = at;
            let mark = ctx.arm_begin(g);
            let next = m.dag_piece(ctx, image, lr0, classify, dag, base);
            let clean = ctx.arm_end(&mark).is_empty();
            let next = next.filter(|_| clean)?;
            for (c, a, mut s) in next {
                if taken.contains(&a)
                    || !(a == JOIN_EXIT || dag.stops.contains(&a) || base.dag_ret == Some(a))
                    || s.itstate != 0
                {
                    return None;
                }
                // (A conjunction the test makes impossible is no way at all.)
                let mut d: Dnf = Vec::new();
                for conj in &dnf {
                    let mut k = conj.clone();
                    if !ctx.tm.is_true(c) {
                        k.push(c);
                    }
                    if let Some(k) = simplify_conj(&mut ctx.tm, k) {
                        d.push(k);
                    }
                }
                if d.is_empty() {
                    continue;
                }
                if d.len() > MAX_DNF {
                    let t = dnf_term(&mut ctx.tm, &d);
                    d = vec![vec![t]];
                }
                if a != JOIN_EXIT {
                    s.pc = a;
                    s.leader(a);
                }
                pending.entry(a).or_default().push((d, s));
            }
        }
        let mut out = Vec::new();
        for &x in base.dag_ret.iter().chain(&dag.exits) {
            if let Some(states) = pending.remove(&x) {
                let (dnf, m) = Self::gather(ctx, image, outer, base, states)?;
                let g = dnf_term(&mut ctx.tm, &dnf);
                out.push((x, g, m));
            }
        }
        (pending.is_empty() && !out.is_empty()).then_some(out)
    }

    /// The states `states` (condition as a disjunction of conjunctions, state) that arrive
    /// at one place of a region merged as a whole, from `base`, as one (`decide`), under the
    /// disjunction of their conditions.
    fn gather(ctx: &mut Ctx, image: &Image, outer: T, base: &Self, states: Vec<(Dnf, Self)>) -> Option<(Dnf, Self)> {
        if states.len() == 1 {
            return states.into_iter().next();
        }
        ctx.check_deadline().ok()?;
        let mut all: Dnf = Vec::new();
        let mut links: Vec<(Vec<T>, usize)> = Vec::new();
        let mut ms: Vec<Self> = Vec::new();
        for (i, (d, m)) in states.into_iter().enumerate() {
            for k in &d {
                links.push((k.clone(), i));
            }
            all.extend(d);
            ms.push(m);
        }
        let all_g = dnf_term(&mut ctx.tm, &all);
        let within = ctx.tm.and(outer, all_g);
        let mut budget = 4 * links.len() + 16;
        let mut m = Self::decide(ctx, image, within, base, &ms, links, &mut budget)?;
        m.via = None;
        // Where the ways that arrive cover all that the tests they share leave (the ways
        // of a `switch` meeting after it), those tests are the condition.
        let mut common: Vec<T> = all[0].clone();
        common.retain(|a| all.iter().all(|k| k.contains(a)));
        if all.iter().any(|k| k.len() > common.len()) {
            let c = conj_term(&mut ctx.tm, &common);
            let nc = ctx.tm.not(c);
            let covered = ctx.tm.or(nc, all_g);
            if ctx.implied_briefly(covered) {
                all = vec![common];
            }
        }
        if all.len() > MAX_DNF {
            all = vec![vec![all_g]];
        }
        Some((all, m))
    }

    /// The state that is `states[i]` where a conjunction `links` pairs with `i` holds, the
    /// conjunctions apart and one of them holding wherever `context` does (with the
    /// condition of the path); `budget` bounds the states joined.
    ///
    /// Tests every conjunction makes hold in the context and go.  Where the conjunctions
    /// test a term equal to constants, the state is a choice on that term, the term last
    /// tested first: "where it is the first constant, the state of the conjunctions that
    /// hold then (the term replaced by the constant in their tests), or else where it is the
    /// next, ..., or else the state of those that test no equality of the term" (the tests
    /// that it is none of the constants hold there); the last choice needs no condition of
    /// its own, the context being covered.  Otherwise a chain "the state of the first
    /// conjunction where it holds, or else the next one's", the least plain last without
    /// its condition.  States chosen by tests of one value against constants (a `switch`)
    /// come out so as the source's choices by its cases do (`Terms::ite` puts such
    /// chains in order), whatever tree of comparisons the compiler made of it.
    #[allow(clippy::too_many_arguments)]
    fn decide(
        ctx: &mut Ctx,
        image: &Image,
        context: T,
        base: &Self,
        states: &[Self],
        links: Vec<(Vec<T>, usize)>,
        budget: &mut usize,
    ) -> Option<Self> {
        // (One level for each value tested of those the ways were chosen by: see `stack`.)
        crate::stack::check(Self::MERGING);
        let first = links.first()?.1;
        if links.iter().all(|l| l.1 == first) {
            return Some(states[first].clone());
        }
        let mut common: Vec<T> = links[0].0.clone();
        common.retain(|a| links.iter().all(|l| l.0.contains(a)));
        let links: Vec<(Vec<T>, usize)> = (links.into_iter())
            .map(|(k, i)| (k.into_iter().filter(|a| !common.contains(a)).collect(), i))
            .collect();
        // Of the terms tested equal to constants, the one most of the conjunctions test (the
        // value of the `switch` whose ways meet here: those of earlier ones have met before),
        // the one tested last among those.
        let mut score: Vec<(T, usize, usize)> = Vec::new();
        for (k, _) in &links {
            for (pos, &a) in k.iter().enumerate() {
                if let Node::Eq(l, c) = *ctx.tm.node(a)
                    && ctx.tm.as_const(c).is_some()
                    && !score.iter().any(|s| s.0 == l)
                {
                    score.push((l, 0, pos));
                }
            }
        }
        for s in score.iter_mut() {
            for (k, _) in &links {
                let mut tests = false;
                for (pos, &a) in k.iter().enumerate() {
                    if let Some((l, b)) = bound_test(&ctx.tm, a)
                        && l == s.0
                    {
                        tests = true;
                        if matches!(b, Bound::In(x, y) if x == y) {
                            s.2 = s.2.max(pos);
                        }
                    }
                }
                s.1 += tests as usize;
            }
        }
        let subject = score.iter().max_by_key(|s| (s.1, s.2)).map(|s| s.0);
        let mut parts: Vec<(Option<T>, Self)> = Vec::new();
        match subject {
            Some(l) => {
                let mut ks: Vec<T> = Vec::new();
                let mut tests: Vec<T> = Vec::new();
                for (k, _) in &links {
                    for &a in k {
                        if let Node::Eq(l2, c) = *ctx.tm.node(a)
                            && l2 == l
                            && ctx.tm.as_const(c).is_some()
                            && !ks.contains(&c)
                        {
                            ks.push(c);
                            tests.push(a);
                        }
                    }
                }
                let mut none = context;
                for &eq in &tests {
                    let mut sub: Vec<(Vec<T>, usize)> = Vec::new();
                    for (k, i) in &links {
                        let mut k2 = k.clone();
                        k2.push(eq);
                        if let Some(mut k2) = simplify_conj(&mut ctx.tm, k2) {
                            k2.retain(|&a| a != eq);
                            sub.push((k2, *i));
                        }
                    }
                    let ne = ctx.tm.not(eq);
                    none = ctx.tm.and(none, ne);
                    if sub.is_empty() {
                        continue;
                    }
                    *budget = budget.checked_sub(1)?;
                    let within = ctx.tm.and(context, eq);
                    parts.push((Some(eq), Self::decide(ctx, image, within, base, states, sub, budget)?));
                }
                let negs: Vec<T> = tests.iter().map(|&eq| ctx.tm.not(eq)).collect();
                let rest: Vec<(Vec<T>, usize)> = (links.iter())
                    .filter(|(k, _)| !k.iter().any(|a| tests.contains(a)))
                    .map(|(k, i)| (k.iter().copied().filter(|a| !negs.contains(a)).collect(), *i))
                    .collect();
                if !rest.is_empty() {
                    *budget = budget.checked_sub(1)?;
                    parts.push((None, Self::decide(ctx, image, none, base, states, rest, budget)?));
                }
            }
            None => {
                // The state without a condition: the one whose conjunctions are the least
                // plain (a `default` is what no test of a single value chose).
                let plain = |i: usize| {
                    let ks = links.iter().filter(|l| l.1 == i);
                    (ks.clone().count(), ks.map(|l| l.0.len()).max().unwrap_or(0))
                };
                let mut last = first;
                for l in &links {
                    if plain(l.1) >= plain(last) {
                        last = l.1;
                    }
                }
                for (k, i) in &links {
                    if *i != last {
                        let c = conj_term(&mut ctx.tm, k);
                        parts.push((Some(c), states[*i].clone()));
                    }
                }
                parts.push((None, states[last].clone()));
            }
        }
        // The chain, from its end: where the links before one do not hold, its state where
        // it does, the rest's elsewhere.
        let (_, mut acc) = parts.pop()?;
        let mut before = vec![ctx.tm.fals()];
        for (c, _) in &parts {
            let b = ctx.tm.or(*before.last()?, (*c)?);
            before.push(b);
        }
        for (j, (c, m)) in parts.into_iter().enumerate().rev() {
            let c = c?;
            *budget = budget.checked_sub(1)?;
            let nb = ctx.tm.not(before[j]);
            let here = ctx.tm.and(context, nb);
            if !acc.join_state(ctx, image, c, here, base, m) {
                return None;
            }
        }
        Some(acc)
    }

    /// Execute the region `dag` (see `merge_dag`) from this state, at a place where states
    /// are gathered, up to the next such places: where it goes, each with the condition
    /// (under the arm's) of going there and the state there; None if it did something a
    /// merge cannot contain.
    #[allow(clippy::too_many_arguments)]
    fn dag_piece(
        mut self,
        ctx: &mut Ctx,
        image: &Image,
        lr0: T,
        classify: &dyn Fn(u32) -> Callee,
        dag: &Dag,
        base: &Self,
    ) -> Option<Vec<(T, u32, Self)>> {
        let at = self.pc;
        let insn = image
            .read(at, 4)
            .or_else(|| image.read(at, 2))
            .and_then(|b| decode(b, at, false))?;
        let next = at.wrapping_add(insn.len as u32);
        let ways: Vec<(T, u32)> = match insn.op {
            Op::B { cond, target } if cond != Cond::Al => {
                let c = self.cond_term(ctx, cond);
                let n = ctx.tm.not(c);
                vec![(c, target), (n, next)]
            }
            Op::Cbz { nonzero, rn, target } => {
                let v = self.reg(ctx, rn);
                let zero = ctx.tm.konst(32, 0);
                let z = ctx.tm.eq(v, zero);
                let c = if nonzero { ctx.tm.not(z) } else { z };
                let n = ctx.tm.not(c);
                vec![(c, target), (n, next)]
            }
            Op::TableBranch { rn, rm, half } => {
                let tb = self.reg(ctx, rn);
                let tb = ctx.tm.as_const(tb)? as u32;
                let idx = self.reg(ctx, rm);
                let groups = self.table_groups(ctx, image, tb, idx, half).ok()?;
                let esize = if half { 2u32 } else { 1 };
                for (_, _, members) in &groups {
                    for &i in members {
                        self.data_covered.push((tb.wrapping_add(esize * i), esize as u8));
                    }
                }
                (groups.iter())
                    .map(|(c, entry, _)| (*c, at.wrapping_add(4).wrapping_add(2 * entry)))
                    .collect()
            }
            Op::It { .. } if is_split(image, at) => {
                // An IT block whose last instruction transfers control: the block up to it,
                // then the ways on whether its condition holds, each executed under it (where
                // the block's conditions are decided).
                let (_, _, last) = it_block(image, at)?;
                let outer = self.join.replace(last);
                let r = self.dag_run(ctx, image, lr0, classify, dag, base);
                self.join = outer;
                if !matches!(r, Some((Some(a), _)) if a == last) || self.itstate & 0xf == 0 {
                    return None;
                }
                let c = self.cond_term(ctx, Cond::from_bits(self.itstate >> 4));
                let n = ctx.tm.not(c);
                let mut out = Vec::new();
                for g in [c, n] {
                    if ctx.probe(g) == Open::Known(false) {
                        continue;
                    }
                    let mut m = self.clone();
                    let mark = ctx.arm_begin(g);
                    let r = m.dag_run(ctx, image, lr0, classify, dag, base);
                    let clean = ctx.arm_end(&mark).is_empty();
                    match r {
                        Some((Some(a), true)) if clean && (dag.stops.contains(&a) || m.dag_ret == Some(a)) => {
                            out.push((g, a, m))
                        }
                        Some((None, true)) if clean => out.push((g, JOIN_EXIT, m)),
                        _ => return None,
                    }
                }
                return Some(out);
            }
            _ => {
                let tru = ctx.tm.tru();
                return match self.dag_run(ctx, image, lr0, classify, dag, base)? {
                    (Some(a), true) if dag.stops.contains(&a) || self.dag_ret == Some(a) => Some(vec![(tru, a, self)]),
                    (None, true) => Some(vec![(tru, JOIN_EXIT, self)]),
                    _ => None,
                };
            }
        };
        // The dividing instruction itself.
        ctx.step().ok()?;
        self.covered.push((at, insn.len));
        self.leader(next);
        let mut out = Vec::new();
        for (c, a) in ways {
            match ctx.probe(c) {
                Open::Known(false) => {}
                Open::Known(true) => return Some(vec![(ctx.tm.tru(), a, self)]),
                _ => out.push((c, a, self.clone())),
            }
        }
        Some(out)
    }

    /// Run this state from its address as a piece of the region `dag` up to the next place
    /// where it stops (Some) or a return (None), and whether it did nothing a merge cannot
    /// contain on the way; None for any other end.
    fn dag_run(
        &mut self,
        ctx: &mut Ctx,
        image: &Image,
        lr0: T,
        classify: &dyn Fn(u32) -> Callee,
        dag: &Dag,
        base: &Self,
    ) -> Option<(Option<u32>, bool)> {
        self.stops = Some(dag.stops.clone());
        self.skip_stop = true;
        let r = self.run(ctx, image, lr0, classify);
        self.stops = None;
        self.skip_stop = false;
        let same = self.cut_snaps.len() == base.cut_snaps.len()
            && self.io.len() == base.io.len()
            && self.nev == base.nev
            && self.indirect.is_none()
            && self.resume_jump.is_none()
            && self.vol_err.is_none()
            && self.trap_why.is_none();
        match r {
            Ok(Exit::Cut(a)) => Some((Some(a), same)),
            Ok(Exit::Return) if self.itstate == 0 => Some((None, same)),
            _ => None,
        }
    }

    /// An instruction of an IT block whose condition `cond` is undetermined: execute it and
    /// keep its effects where the condition holds.  False when that is not possible (the
    /// state is untouched).
    fn merge_conditional(&mut self, ctx: &mut Ctx, image: &Image, cond: T, insn: &Insn) -> R<bool> {
        if ctx.probe(cond) != Open::Both {
            return Ok(false);
        }
        let base = self.clone();
        let outer = ctx.guard();
        let narms = ctx.arms.len();
        let mark = ctx.arm_begin(cond);
        let r = self.exec(ctx, image, *insn);
        let clean = ctx.arm_end(&mark).is_empty();
        let a = std::mem::replace(self, base.clone());
        // The instruction itself was counted before its condition was looked at.
        let ok = matches!(r, Ok(Flow::Next))
            && clean
            && a.vol_err.is_none()
            && self.join_state(ctx, image, cond, outer, &base, a);
        if ok {
            ctx.merge_done();
        } else {
            ctx.arms.truncate(narms);
            ctx.merges.1 += 1;
            *self = base;
        }
        Ok(ok)
    }

    /// Make this state, left by the side on which `cond` is false, the state after the
    /// region whose other side left `a`.  False if the sides differ in more than the values
    /// of registers, flags and a few memory cells.
    fn join_state(&mut self, ctx: &mut Ctx, image: &Image, cond: T, outer: T, base: &Self, a: Self) -> bool {
        let b = &*self;
        let same = b.itstate == base.itstate
            && a.itstate == base.itstate
            && a.exchange == b.exchange
            && a.resume_jump.is_none()
            && b.resume_jump.is_none()
            && a.vol_pos == base.vol_pos
            && b.vol_pos == base.vol_pos
            && a.vol_err.is_none()
            && b.vol_err.is_none()
            && a.clobbers == b.clobbers
            && a.io.len() == base.io.len()
            && b.io.len() == base.io.len()
            && a.cut_snaps.len() == base.cut_snaps.len()
            && b.cut_snaps.len() == base.cut_snaps.len()
            && a.nev == b.nev
            && a.sp_store == b.sp_store
            && a.monitor == b.monitor
            && a.released == b.released
            && a.indirect.is_none()
            && b.indirect.is_none()
            && a.call_addr == b.call_addr
            && a.at_start == b.at_start
            && a.trace.as_ref().map(Vec::len) == base.trace.as_ref().map(Vec::len)
            && b.trace.as_ref().map(Vec::len) == base.trace.as_ref().map(Vec::len)
            && a.regs[13] == b.regs[13]
            && a.fpflags == b.fpflags
            && a.trap_why.is_none()
            && b.trap_why.is_none();
        if !same {
            return false;
        }
        // (The targets of backward jumps either side made: candidates for loop cut points,
        // see `back_targets`; only the ways of a computed jump may make one.)
        for &t in &a.back_targets {
            if !self.back_targets.contains(&t) {
                self.back_targets.push(t);
            }
        }
        let mut fregs = self.fregs;
        for (r, &x) in fregs.iter_mut().zip(&a.fregs) {
            match ctx.join_value(cond, x, *r) {
                Some(v) => *r = v,
                None => return false,
            }
        }
        let mut regs = self.regs;
        for (r, &x) in regs.iter_mut().zip(&a.regs) {
            match ctx.join_value(cond, x, *r) {
                Some(v) => *r = v,
                None => return false,
            }
        }
        let flags = match (a.flags, self.flags) {
            (Flags::Cmp(x1, y1), Flags::Cmp(x2, y2)) if x1 == x2 && y1 == y2 => a.flags,
            (Flags::Cmp64(x1, y1), Flags::Cmp64(x2, y2)) if x1 == x2 && y1 == y2 => a.flags,
            _ => {
                let (n1, z1, c1, v1) = a.nzcv(ctx);
                let (n2, z2, c2, v2) = self.nzcv(ctx);
                let tm = &mut ctx.tm;
                Flags::Nzcv(
                    tm.ite(cond, n1, n2),
                    tm.ite(cond, z1, z2),
                    tm.ite(cond, c1, c2),
                    tm.ite(cond, v1, v2),
                )
            }
        };
        let mut scratch = Vec::new();
        let mut read = |ctx: &mut Ctx, m: &Mem, addr: T, size: u8| load(ctx, image, m, &mut scratch, addr, size);
        let Some(mem) = ctx.join_mem(cond, &base.mem, &a.mem, &self.mem, false, &mut read) else {
            return false;
        };
        self.mem = mem;
        self.regs = regs;
        self.fregs = fregs;
        self.flags = flags;
        if self.ge != a.ge {
            self.ge = ctx.tm.ite(cond, a.ge, self.ge);
        }
        // What each side executed counts where some input takes that side.
        let n = ctx.tm.not(cond);
        let (ni, nd) = (base.covered.len(), base.data_covered.len());
        let mut a = a;
        let sides = [
            (cond, a.covered.split_off(ni), a.data_covered.split_off(nd)),
            (n, self.covered.split_off(ni), self.data_covered.split_off(nd)),
        ];
        for (g, insns, data) in sides {
            let guard = ctx.tm.and(outer, g);
            ctx.arms.push(Arm {
                guard,
                cov: Vec::new(),
                insns,
                data,
                table_entry: false,
            });
        }
        for l in a.leaders {
            self.leader(l);
        }
        true
    }

    /// The instruction executed last on this path (see `via`).
    pub fn via(&self) -> Option<u32> {
        self.via
    }

    /// Does an arrival at cut address `pc` count, by the instruction just executed (see
    /// `cut_from`)?
    fn counts_at(&self, pc: u32) -> bool {
        match self.cut_from.iter().find(|c| c.0 == pc) {
            Some((_, from)) => self.via.is_some_and(|v| from.contains(&v)),
            None => true,
        }
    }

    /// Has the binary made each of the source's decisions (`need`)?
    fn made_all(&self) -> bool {
        self.need.is_empty() || (self.need_made.len() == self.need.len() && self.need_made.iter().all(|&m| m))
    }

    /// The binary made a conditional branch on `c`, `taken` or not: of the source's decisions
    /// (`need`), those it makes are made: the same condition, or one the binary's decisions
    /// on the same value decide (`c == 39` taken says `c != 0`; `c == 93` says `c < 94`, the
    /// binary halving the cases of a `switch` at other places than the source).
    fn note_made(&mut self, ctx: &mut Ctx, c: T, taken: bool) {
        self.branch_lits.push((c, taken));
        if self.need.is_empty() {
            return;
        }
        if self.need_made.len() != self.need.len() {
            self.need_made = vec![false; self.need.len()];
        }
        let n = ctx.tm.not(c);
        let lit = if taken { c } else { n };
        self.bin_lits.push(lit);
        let signed = self.need_known.is_some();
        let new = lit_set(ctx, lit, signed);
        for k in 0..self.need.len() {
            let x = self.need[k];
            if self.need_made[k] {
                continue;
            }
            if x == c || x == n {
                self.need_made[k] = true;
                continue;
            }
            let (Some((v, w, _)), Some((xv, _, want))) = (new.as_ref(), lit_set(ctx, x, signed)) else {
                continue;
            };
            if *v != xv {
                continue;
            }
            // (what the binary's decisions on that value leave of it)
            let mut have = vec![(0, mask(*w))];
            for &b in &self.bin_lits {
                if let Some((bv, _, set)) = lit_set(ctx, b, signed)
                    && bv == xv
                {
                    have = intersect(&have, &set);
                }
            }
            if subset(&have, &want) {
                self.need_made[k] = true;
                continue;
            }
            // (Or what the path knows of the value besides: the source's `c >= 10` signed, the
            // binary's unsigned, on a remainder the path bounds below 2^31.  A question to the
            // prover, whose "unknown" leaves the decision to be made, as where it does not
            // follow.)
            let Some(known) = self.need_known else {
                continue;
            };
            let mut known = ctx.pc[..known.min(ctx.pc.len())].to_vec();
            known.extend_from_slice(&self.bin_lits);
            let v = ctx.prove_in("need", &known, x);
            if std::env::var_os("CVERIF_DEBUG_NEED").is_some() {
                eprintln!(
                    "    need asked: {} {:?}",
                    ctx.tm.show(x),
                    matches!(v, crate::bv::Verdict::Proved)
                );
            }
            if matches!(v, crate::bv::Verdict::Proved) {
                self.need_made[k] = true;
            }
        }
        if std::env::var_os("CVERIF_DEBUG_NEED").is_some() {
            let left: Vec<String> = (self.need.iter().zip(&self.need_made))
                .filter(|p| !*p.1)
                .map(|p| ctx.tm.show(*p.0))
                .collect();
            eprintln!("    need at {:#x}: {} left {left:?}", self.pc, ctx.tm.show(lit));
        }
    }

    /// The conditional branch being executed, on `c` (`fresh`: which the path had not decided
    /// before, so that `Ctx::branch` recorded a decision; a test the path implies, if not in
    /// the same words, as the binary's test of a bound the source has already tested, is not
    /// fresh), goes to `to` (`taken` or not): noted as `watch_cond` says.
    fn note_cond(&mut self, ctx: &mut Ctx, c: T, fresh: bool, taken: bool, to: u32) {
        let Some(w) = self.watch_cond else {
            return;
        };
        if self.cond_seen.len() != self.watch_also.len() + 1 {
            self.cond_seen = vec![false; self.watch_also.len() + 1];
        }
        let n = ctx.tm.not(c);
        let lit = if taken { c } else { n };
        let mut new = false;
        for (k, &x) in std::iter::once(&w).chain(&self.watch_also).enumerate() {
            if !self.cond_seen[k] && (x == c || x == n || (k == 0 && decides_nonzero(ctx, lit, x))) {
                self.cond_seen[k] = true;
                new = true;
            }
        }
        if std::env::var_os("CVERIF_DEBUG_PATHS").is_some() {
            eprintln!(
                "    cond at {:#x}: {} (watching {}, seen {:?})",
                self.pc,
                ctx.tm.show(c),
                ctx.tm.show(w),
                self.cond_seen
            );
        }
        if new && self.cond_seen[0] {
            self.cond_hit = Some((self.pc, to, ctx.pos));
            self.hit_wait = true;
            self.round_after_hit = (false, false);
        } else if fresh {
            self.hit_wait = false;
            if self.round_after_hit.0 {
                self.round_after_hit.1 = true;
            }
        } else if self.hit_wait {
            self.cond_hit = Some((self.pc, to, ctx.pos));
        }
    }

    fn leader(&mut self, addr: u32) {
        if !self.leaders.contains(&addr) {
            self.leaders.push(addr);
        }
    }

    pub fn run(&mut self, ctx: &mut Ctx, image: &Image, lr0: T, classify: &dyn Fn(u32) -> Callee) -> R<Exit> {
        // (An arm of a branch that joins again is run from inside the run that reached the
        // branch, and so on for the branches in it: as deep as the code nests them.)
        crate::stack::check(Self::MERGING);
        if let Some(t) = self.resume_jump.take()
            && let Some(exit) = self.jump(ctx, image, t, lr0, classify, None)?
        {
            return Ok(exit);
        }
        // Addresses known to be code: in an executable segment, outside data in code.
        let mut code = (0u64, 0u64);
        loop {
            ctx.step()?;
            let pc = self.pc;
            // (Resuming a store-release after its barrier: the instruction was reached already.)
            let resumed = self.released == Some(pc);
            if self.join == Some(pc) && !resumed {
                return Ok(Exit::Cut(pc));
            }
            let skip = std::mem::take(&mut self.skip_stop);
            if !resumed
                && !skip
                && self
                    .stops
                    .as_ref()
                    .is_some_and(|s| s.contains(&pc) || self.dag_ret == Some(pc))
            {
                return Ok(Exit::Cut(pc));
            }
            // (Code around the last address checked needs no check: see `Image::code_span`.)
            if !(code.0..code.1).contains(&(pc as u64)) {
                match image.code_span(pc) {
                    Some(span) => code = span,
                    None => return Err(Stop::Unsupported(format!("execution reaches non-code address {pc:#x}"))),
                }
                // Code in writable memory is run as the image loads it: what the result
                // then rests on (see `verify::RAM_CODE`).  (The span lies in one segment.)
                ctx.ram_code |= image.segment_at(pc).is_some_and(|s| s.writable);
            }
            let in_it = self.itstate & 0xf != 0;
            if let Some(v) = &mut self.visits {
                *v.entry(pc).or_default() += 1;
            }
            if !self.blocks.is_empty()
                && let Some((name, r, next)) = self.blocks.get(&pc).cloned()
            {
                // (The statement is the source's whenever it is reached: one the binary has
                // in an IT block, and passes over when the condition does not hold, is not.)
                if in_it {
                    return Err(Stop::Unsupported(format!(
                        "inline assembly {name}: its instructions are in an IT block of the binary at {pc:#x}"
                    )));
                }
                self.privileged_msp = false;
                let arg = r.map(|r| self.regs[r as usize]);
                self.pc = next;
                return Ok(Exit::Asm { name, arg, out: None });
            }
            if !self.cuts.is_empty() && !resumed {
                if !self.at_start && !in_it && self.cuts.contains(&pc) && self.counts_at(pc) {
                    self.cut_snaps.push(MachSnap {
                        via: self.via,
                        pc,
                        regs: self.regs,
                        fregs: self.fregs,
                        mem: ctx.cut_memory(&self.mem)?,
                        nev: self.nev,
                        lits: self.branch_lits.len(),
                    });
                    if self.cut_snaps.len() >= self.cut_stop {
                        return Ok(Exit::Cut(pc));
                    }
                }
                self.at_start = false;
            }
            // (A block entered once the decisions are made, on code outside every cycle of
            // the function (the iteration a compiler peeled off the front of the loop, the
            // code before it): the segment ends at the first instruction after it that is on
            // a cycle, a place the binary's loop comes back to, see `dyn_end`.)
            if self.dyn_end && self.entered && !in_it && !resumed && self.made_all() {
                self.dyn_pending = true;
            }
            if self.dyn_pending && !in_it && !resumed && self.acyclic.binary_search(&pc).is_err() {
                self.cut_snaps.push(MachSnap {
                    via: self.via,
                    pc,
                    regs: self.regs,
                    fregs: self.fregs,
                    mem: ctx.cut_memory(&self.mem)?,
                    nev: self.nev,
                    lits: self.branch_lits.len(),
                });
                return Ok(Exit::Cut(pc));
            }
            self.entered = false;
            let bytes = image.read(pc, 4).or_else(|| image.read(pc, 2));
            let Some(insn) = bytes.and_then(|b| decode(b, pc, in_it)) else {
                return Err(Stop::Unsupported(format!("truncated instruction at {pc:#x}")));
            };
            let mut need = Need::V6M;
            if let Some(b) = bytes {
                let hw = |o: usize| b.get(o + 1).map_or(0, |&h| u32::from(u16::from_le_bytes([b[o], h])));
                need = super::arch::need(hw(0), (insn.len == 4).then(|| hw(2)));
                // On a core without the instruction the encoding is UNDEFINED, whatever a
                // larger core would make of it.
                // Except BXNS / BLXNS (`0100 0111 x Rm 100`): before ARMv8-M that space is BX /
                // BLX with its should-be-zero bits 2:0 not zero, which ARMv6-M and ARMv7-M
                // leave UNPREDICTABLE (DDI0419 / DDI0403, BX and BLX (register) T1), not
                // UNDEFINED: a core may branch, call or fault, so no outcome is the core's.
                let older_bx = need == Need::V8M && insn.len == 2 && self.profile.allows(need) == Some(false);
                if older_bx
                    || self.profile.allows(need) == Some(true)
                        && super::strict::unpredictable(hw(0), if insn.len == 4 { hw(2) } else { 0 }, self.itstate)
                {
                    return Err(Stop::Unsupported(format!(
                        "instruction at {pc:#x} is architecturally unpredictable"
                    )));
                }
            }
            if in_it && matches!(insn.op, Op::LoadAcq { .. } | Op::StoreRel { .. }) {
                return Err(Stop::Unsupported(format!(
                    "load-acquire / store-release at {pc:#x} in an IT block is not modelled"
                )));
            }
            if !resumed {
                self.covered.push((pc, insn.len));
            }
            self.at = pc;
            self.via = Some(pc);
            crate::explain::report::at_bin(ctx.pc.len(), pc);
            let next = pc.wrapping_add(insn.len as u32);
            if in_it {
                let cond = Cond::from_bits(self.itstate >> 4);
                self.itstate = if self.itstate & 7 == 0 {
                    0
                } else {
                    (self.itstate & 0xe0) | ((self.itstate << 1) & 0x1f)
                };
                let c = self.cond_term(ctx, cond);
                // This and the rest of the block run under the same condition, the last
                // instruction of the block transfers control (a conditional return, with the
                // stack released before it: `itt eq; addeq sp, #8; popeq {r7, pc}`) and the
                // code after the block only leads to a function declared not to return: a
                // branch to that function when the condition fails (see
                // `ct::Checker::fatal_condition`).  (Where the condition fails, every
                // instruction left in the block is skipped and the code after it runs.)
                let transfers = |op: &Op| match *op {
                    Op::Bx { .. } | Op::Blx { .. } | Op::B { .. } | Op::Bl { .. } => true,
                    Op::LoadMulti { regs, .. } => regs >> 15 & 1 == 1,
                    Op::Load { rt, .. } => rt == 15,
                    Op::Dp { rd, .. } => rd == Some(15),
                    _ => false,
                };
                let block_end = || -> Option<(Op, u32)> {
                    let (mut st, mut last, mut a) = (self.itstate, insn.op, next);
                    while st != 0 {
                        if Cond::from_bits(st >> 4) != cond {
                            return None;
                        }
                        let i = image
                            .read(a, 4)
                            .or_else(|| image.read(a, 2))
                            .and_then(|b| decode(b, a, true))?;
                        (last, a) = (i.op, a.wrapping_add(i.len as u32));
                        st = if st & 7 == 0 {
                            0
                        } else {
                            (st & 0xe0) | ((st << 1) & 0x1f)
                        };
                    }
                    Some((last, a))
                };
                let fatal = match &self.ct {
                    Some(ct) => match block_end() {
                        Some((last, after)) if transfers(&last) => {
                            let spec = ct.borrow().spec().clone();
                            spec.leads_to_noreturn(image, after)
                                .map(|name| ct.borrow_mut().fatal_condition(ctx, c, &name))
                        }
                        _ => None,
                    },
                    None => None,
                };
                // An instruction the core lacks is not run under its condition as a select or
                // a merge: where the condition passes it traps, which the fork below finds
                // (the check after it), and it reads nothing of the state the core does not
                // have (see `set_core`).
                let runnable = self.profile.allows(need) == Some(true);
                let select = match &self.ct {
                    Some(_) if fatal.is_some() || !runnable => false,
                    Some(ct) => ct.borrow_mut().it_condition(ctx, c, pc, &insn.op, &|| insn.to_string()),
                    None => false,
                };
                if select {
                    self.predicated(ctx, image, insn, c)?;
                    self.pc = next;
                    continue;
                }
                if ctx.merge && self.ct.is_none() && runnable && self.merge_conditional(ctx, image, c, &insn)? {
                    self.pc = next;
                    continue;
                }
                ctx.fork_kind = 9;
                if !ctx.merge && self.ct.is_none() && plain_op(&insn.op) {
                    // (For `verify::verify_in_order`: a fork `merge_conditional` may join.
                    // Predicated moves where the source computes a comparison as a value
                    // open a path each, 2^n for n of them, when merging joins them all.)
                    ctx.fork_why = Some(crate::c::exec::MERGEABLE);
                }
                let taken = ctx.branch(c)?;
                self.note_made(ctx, c, taken);
                self.ct_took(ctx, fatal.map(|_| false), taken);
                if !taken {
                    self.pc = next;
                    continue;
                }
            } else if ctx.merge && self.ct.is_none() {
                // A short branch over code without calls or loops: both sides at once.
                // (Not under constant-time obligations: each branch condition is checked.)
                let branch = match insn.op {
                    Op::B { cond, target } if cond != Cond::Al && target != pc => {
                        Some((self.cond_term(ctx, cond), target))
                    }
                    Op::Cbz { nonzero, rn, target } if target > pc => {
                        let v = self.reg(ctx, rn);
                        let zero = ctx.tm.konst(32, 0);
                        let z = ctx.tm.eq(v, zero);
                        Some((if nonzero { ctx.tm.not(z) } else { z }, target))
                    }
                    _ => None,
                };
                if let Some((c, target)) = branch {
                    let join = match ctx.bin_joins.get(&pc) {
                        Some(j) => *j,
                        None => {
                            let j = region_join(image, next, target);
                            if j.is_some_and(|j| j.1) {
                                ctx.bin_back.insert(pc);
                            }
                            let j = j.map(|j| j.0);
                            ctx.bin_joins.insert(pc, j);
                            j
                        }
                    };
                    // (A region that may jump back is not merged where a jump back is
                    // watched for, as a loop's: see `jump`.)
                    let watched = self.halt_back.is_some()
                        || self.watch_back.is_some()
                        || self.hit_wait
                        || self.cond_hit.is_some();
                    let join = join.filter(|_| !(watched && ctx.bin_back.contains(&pc)));
                    let open = (join.is_some() || !watched) && ctx.probe(c) == Open::Both;
                    // The region the sides run through, as a whole (where they do not meet
                    // again at one place, or meet only after other branches).
                    if open && !watched {
                        let n = ctx.tm.not(c);
                        if let Some(returned) =
                            self.merge_dag(ctx, image, lr0, classify, pc, &[(c, target), (n, next)])?
                        {
                            if returned {
                                return Ok(Exit::Return);
                            }
                            continue;
                        }
                    }
                    if open
                        && let Some(join) = join
                        && let Some(returned) = self.merge_branch(ctx, image, lr0, classify, c, (next, target), join)?
                    {
                        self.leader(next);
                        if returned {
                            return Ok(Exit::Return);
                        }
                        self.leader(join);
                        self.pc = join;
                        self.via = None;
                        continue;
                    }
                }
            }
            // Decided once the condition has passed: an UNDEFINED instruction that fails its
            // condition in an IT block is a NOP (ARMv7-M A7.3.2), and NOCP is raised only by
            // instructions that pass theirs.
            if self.profile.allows(need) != Some(true) {
                return self.lacking(need, &insn.to_string());
            }
            if ctx.merge
                && self.ct.is_none()
                && let Op::TableBranch { rn, rm, half } = insn.op
                && let Some(returned) = self.merge_table(ctx, image, lr0, classify, pc, (rn, rm, half))?
            {
                if returned {
                    return Ok(Exit::Return);
                }
                continue;
            }
            let sp_before = self.regs[13];
            let flow = self.exec(ctx, image, insn)?;
            if let Some(e) = self.vol_err.take() {
                return Err(e);
            }
            if self.regs[13] != sp_before {
                if let Err(refuted) = self.sp_stays_aligned(ctx, sp_before) {
                    return Err(if refuted {
                        Stop::Unsupported(format!(
                            "instruction at {pc:#x} may write an unaligned value to the stack pointer (UNPREDICTABLE)"
                        ))
                    } else {
                        Stop::Inconclusive(format!(
                            "whether the value instruction at {pc:#x} writes to the stack pointer is aligned is not decided"
                        ))
                    });
                }
                // (Not where the function returns to its caller: nothing it left on its stack
                // is read again by it.)
                if !matches!(flow, Flow::Jump(t) if t == lr0) {
                    self.release_stack(ctx, sp_before)?;
                }
            }
            let exit = match flow {
                Flow::Next => {
                    self.pc = next;
                    None
                }
                Flow::Jump(t) => self.jump(ctx, image, t, lr0, classify, None)?,
                Flow::CallTo(t) => self.jump(ctx, image, t, lr0, classify, Some(next))?,
                Flow::Exit(e) => {
                    // (A store-release that has made its barrier resumes at itself.)
                    if matches!(e, Exit::Asm { .. }) && self.released != Some(pc) {
                        self.pc = next;
                    }
                    Some(e)
                }
            };
            if let Some(e) = exit {
                return Ok(e);
            }
        }
    }
}

/// `low` is the low `w` bits of a term `x` (`x[0..w]`), and the path's conditions or the
/// source's conditions of definedness hold that a wider low field of `x` is zero, which
/// holds that `low` is (each of its bits is one of that field's).
fn field_zero(ctx: &mut Ctx, low: T) -> bool {
    let Node::Extract(x, 0) = *ctx.tm.node(low) else {
        return false;
    };
    let w = ctx.tm.width(low);
    for k in w + 1..=w.saturating_add(4).min(ctx.tm.width(x)) {
        let f = ctx.tm.extract(x, 0, k);
        let zero = ctx.tm.konst(k, 0);
        let ok = ctx.tm.eq(f, zero);
        if known_fact(ctx, ok) {
            return true;
        }
    }
    false
}

/// `c` is one of the path's conditions, or of the source's conditions of definedness by the
/// letter of the standard (not one of the compilers' model, `Ctx::model`, which a proof uses
/// only last and says so).
fn known_fact(ctx: &Ctx, c: T) -> bool {
    ctx.pc.contains(&c) || ctx.ub.contains(&c) && !ctx.model.contains(&c)
}

/// Sets of unsigned values: intervals `lo..=hi`, in order and apart.
type Intervals = Vec<(u64, u64)>;

/// The values (as unsigned, intervals of `lo..=hi` in order) that a comparison of a value with
/// a constant (`v == k`, `v < k`, `k < v`, unsigned, or the negation of one) leaves the value:
/// (the value, its width, the intervals).  A signed comparison only with `signed`.
fn lit_set(ctx: &Ctx, lit: T, signed: bool) -> Option<(T, u8, Intervals)> {
    let (neg, e) = match *ctx.tm.node(lit) {
        Node::Not(e) => (true, e),
        _ => (false, lit),
    };
    let (v, set) = match *ctx.tm.node(e) {
        Node::Eq(a, b) => match (ctx.tm.as_const(a), ctx.tm.as_const(b)) {
            (None, Some(k)) => (a, vec![(k, k)]),
            (Some(k), None) => (b, vec![(k, k)]),
            _ => return None,
        },
        Node::Ult(a, b) => match (ctx.tm.as_const(a), ctx.tm.as_const(b)) {
            (None, Some(0)) => (a, Vec::new()),
            (None, Some(k)) => (a, vec![(0, k - 1)]),
            (Some(k), None) if k == mask(ctx.tm.width(b)) => (b, Vec::new()),
            (Some(k), None) => (b, vec![(k + 1, mask(ctx.tm.width(b)))]),
            _ => return None,
        },
        // (signed: as unsigned values, the negative ones are the upper half)
        Node::Slt(a, b) if signed => {
            let (v, k, below) = match (ctx.tm.as_const(a), ctx.tm.as_const(b)) {
                (None, Some(k)) => (a, k, true),
                (Some(k), None) => (b, k, false),
                _ => return None,
            };
            let m = mask(ctx.tm.width(v));
            if m == 0 {
                return None;
            }
            let half = (m >> 1) + 1;
            // (the values of `v <s k`, as unsigned)
            let lt = |k: u64| -> Intervals {
                match k {
                    k if k == half => Vec::new(),
                    0 => vec![(half, m)],
                    k if k < half => vec![(0, k - 1), (half, m)],
                    k => vec![(half, k - 1)],
                }
            };
            if below {
                (v, lt(k))
            } else if k == half - 1 {
                // (`INT_MAX <s v`: never)
                (v, Vec::new())
            } else {
                // (`k <s v` is `!(v <s k + 1)`)
                (v, complement(&lt((k + 1) & m), m))
            }
        }
        _ => return None,
    };
    let w = ctx.tm.width(v);
    if w > 64 {
        return None;
    }
    let set = if neg { complement(&set, mask(w)) } else { set };
    Some((v, w, set))
}

/// All ones in the low `w` bits.
fn mask(w: u8) -> u64 {
    if w >= 64 { u64::MAX } else { (1u64 << w) - 1 }
}

/// The values up to `max` outside the intervals `set` (in order).
fn complement(set: &[(u64, u64)], max: u64) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let mut next = Some(0u64);
    for &(lo, hi) in set {
        if let Some(n) = next
            && n < lo
        {
            out.push((n, lo - 1));
        }
        next = hi.checked_add(1).filter(|&h| h <= max);
    }
    if let Some(n) = next {
        out.push((n, max));
    }
    out
}

/// The values in both `a` and `b` (intervals in order).
fn intersect(a: &[(u64, u64)], b: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    for &(alo, ahi) in a {
        for &(blo, bhi) in b {
            let (lo, hi) = (alo.max(blo), ahi.min(bhi));
            if lo <= hi {
                out.push((lo, hi));
            }
        }
    }
    out.sort_unstable();
    out
}

/// Is every value of `a` one of `b`?
fn subset(a: &[(u64, u64)], b: &[(u64, u64)]) -> bool {
    a.iter().all(|&(lo, hi)| {
        // (`b`'s intervals are in order and apart: the one that holds `lo` must reach `hi`)
        b.iter().any(|&(blo, bhi)| blo <= lo && hi <= bhi)
    })
}

/// Does `lit` holding say that `x` holds, where `x` is `!(v == 0)` and `lit` is `v == k` for a
/// constant `k` other than 0 (a byte tested against a character, which says that it is not
/// the terminating 0 a string loop tests for)?
fn decides_nonzero(ctx: &Ctx, lit: T, x: T) -> bool {
    let Node::Not(e) = *ctx.tm.node(x) else {
        return false;
    };
    let Node::Eq(v, z) = *ctx.tm.node(e) else {
        return false;
    };
    let v = match (ctx.tm.as_const(z), ctx.tm.as_const(v)) {
        (Some(0), _) => v,
        (_, Some(0)) => z,
        _ => return false,
    };
    let Node::Eq(a, b) = *ctx.tm.node(lit) else {
        return false;
    };
    (a == v && ctx.tm.as_const(b).is_some_and(|k| k != 0)) || (b == v && ctx.tm.as_const(a).is_some_and(|k| k != 0))
}

/// Does the jump from `from` back to `to`, an instruction the path has not visited, close a
/// cycle of `g` of its own: can the code at `to` come back to `from` without passing an
/// instruction the path visited, other than those it ran through in a straight line to
/// `from` (from `run_start`)?  A loop the binary enters at its test, at the bottom (`b test;
/// body: ...; test: ...; bne body`), is closed by the test's jump back to the body; code laid
/// out earlier that a jump back joins (an arm of a test placed out of line, jumping back to
/// what follows the test) comes back only through code the path has run, as the head of an
/// enclosing loop.  Only where a path prefix ends (`Machine::halt_back`).
fn closes_cycle(
    g: &std::collections::BTreeMap<u32, Vec<u32>>,
    visits: Option<&HashMap<u32, u32>>,
    (run_start, from): (u32, u32),
    to: u32,
) -> bool {
    let passable = |a: u32| (run_start..=from).contains(&a) || !visits.is_some_and(|v| v.contains_key(&a));
    let mut seen: HashSet<u32> = HashSet::from([to]);
    let mut work = vec![to];
    while let Some(a) = work.pop() {
        for &b in g.get(&a).into_iter().flatten() {
            if b == from {
                return true;
            }
            if passable(b) && seen.insert(b) {
                work.push(b);
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sym::Limits;
    use crate::term::Env;
    use std::process::Command;

    /// `simplify_conj` keeps the conjunction it is given, on every value of the term the
    /// tests bound (equalities, comparisons, ranges as table branches test them, negations).
    #[test]
    fn simplified_conjunctions() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 8);
        let y = tm.sym("y", 8);
        let Node::Sym(xid) = *tm.node(x) else { unreachable!() };
        let Node::Sym(yid) = *tm.node(y) else { unreachable!() };
        let k = |tm: &mut Terms, v: u64| tm.konst(8, v);
        let mut atoms: Vec<T> = Vec::new();
        for v in [3u64, 7, 40, 100] {
            let c = k(&mut tm, v);
            let e = tm.eq(x, c);
            atoms.push(e);
            let n = tm.not(e);
            atoms.push(n);
            let u = tm.ult(x, c);
            atoms.push(u);
            let n = tm.not(u);
            atoms.push(n);
            let s = tm.add_const(x, v.wrapping_neg() & 0xff);
            let three = k(&mut tm, 3);
            let r = tm.ult(s, three);
            atoms.push(r);
            let n = tm.not(r);
            atoms.push(n);
        }
        let c5 = k(&mut tm, 5);
        let ye = tm.eq(y, c5);
        atoms.push(ye);
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..3000 {
            let n = 1 + (next() % 4) as usize;
            let conj: Vec<T> = (0..n).map(|_| atoms[(next() % atoms.len() as u64) as usize]).collect();
            let whole = conj_term(&mut tm, &conj);
            let simple = simplify_conj(&mut tm, conj.clone()).map(|c| conj_term(&mut tm, &c));
            for xv in 0..256u64 {
                for yv in [5u64, 6] {
                    let mut env = Env::default();
                    env.syms.insert(xid, xv);
                    env.syms.insert(yid, yv);
                    let want = tm.eval(whole, &env, &mut Default::default());
                    let got = simple.map_or(0, |s| tm.eval(s, &env, &mut Default::default()));
                    assert_eq!(got, want, "{} at x = {xv}, y = {yv}", tm.show(whole));
                }
            }
        }
    }

    const OPTS: &[&str] = &["-O0", "-O1", "-O2", "-Os"];

    fn have_gcc() -> bool {
        Command::new("arm-none-eabi-gcc")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    fn compile(name: &str, src: &str, opt: &str) -> Image {
        let dir = std::env::temp_dir().join(format!("cverif-exec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let c = dir.join(format!("{name}{opt}.c"));
        let o = dir.join(format!("{name}{opt}.o"));
        std::fs::write(&c, src).unwrap();
        let st = Command::new("arm-none-eabi-gcc")
            .args(["-mthumb", "-mcpu=cortex-m3", "-c", opt, "-o"])
            .arg(&o)
            .arg(&c)
            .status()
            .unwrap();
        assert!(st.success(), "gcc failed for {name} {opt}");
        Image::from_elf(&std::fs::read(&o).unwrap()).unwrap()
    }

    struct Setup {
        m: Machine,
        init: [T; 16],
        lr0: T,
    }

    fn setup(ctx: &mut Ctx, image: &Image, func: &str) -> Setup {
        let mut regs = [0; 16];
        for (i, r) in regs.iter_mut().enumerate().take(13) {
            *r = ctx.named_sym(&format!("r{i}"), 32);
        }
        regs[13] = ctx.private_base("SP0");
        regs[14] = ctx.named_sym("LR0", 32);
        regs[15] = regs[14];
        let entry = image.func(func).unwrap_or_else(|| panic!("no symbol {func}")).addr;
        Setup {
            m: Machine::new(ctx, entry, regs),
            init: regs,
            lr0: regs[14],
        }
    }

    fn classify(image: &Image) -> impl Fn(u32) -> Callee + '_ {
        |a| match image.externals.get(&a) {
            Some(n) => Callee::External(n.clone()),
            None => Callee::Internal,
        }
    }

    fn check_eq(ctx: &mut Ctx, got: T, want: T, what: &str) {
        let e = ctx.tm.eq(got, want);
        if ctx.check(e).is_err() {
            panic!("{what}: got {} want {}", ctx.tm.show(got), ctx.tm.show(want));
        }
    }

    fn check_saved(ctx: &mut Ctx, s: &Setup, what: &str) {
        for r in (4..=11).chain([13]) {
            check_eq(ctx, s.m.regs[r], s.init[r], &format!("{what}: r{r} preserved"));
        }
    }

    /// Run every path of `func` to its return and check r0 against `want(ctx, initial regs)`.
    fn check_fn(name: &str, src: &str, func: &str, want: &dyn Fn(&mut Ctx, &[T; 16]) -> T) {
        if !have_gcc() {
            return;
        }
        for opt in OPTS {
            let image = compile(name, src, opt);
            let mut ctx = Ctx::new(Limits::default());
            let mut paths = 0;
            loop {
                ctx.restart(&[]);
                let mut s = setup(&mut ctx, &image, func);
                let what = format!("{func} {opt} path {paths}");
                match s.m.run(&mut ctx, &image, s.lr0, &classify(&image)) {
                    Ok(Exit::Return) => {}
                    Ok(_) => panic!("{what}: unexpected exit"),
                    Err(e) => panic!("{what}: {e:?}"),
                }
                let w = want(&mut ctx, &s.init);
                check_eq(&mut ctx, s.m.regs[0], w, &what);
                check_saved(&mut ctx, &s, &what);
                assert!(!s.m.covered.is_empty());
                paths += 1;
                if !ctx.next_path() {
                    break;
                }
            }
        }
    }

    /// A switch compiled to a table of absolute addresses placed after the code
    /// (`adr r3, table; ldr pc, [r3, r0, lsl #2]`), as older GCC versions emit at -O0.
    #[test]
    fn absolute_jump_table() {
        let code: [u16; 24] = [
            0x2803, // 00: cmp r0, #3
            0xd80b, // 02: bhi 1c
            0xa301, // 04: adr r3, 0c
            0xf853, 0xf020, // 06: ldr.w pc, [r3, r0, lsl #2]
            0xbf00, // 0a: nop
            0x0021, 0x0001, 0x0025, 0x0001, 0x0029, 0x0001, 0x002d, 0x0001, // 0c: table
            0x2000, 0x4770, // 1c: movs r0, #0; bx lr
            0x200a, 0x4770, // 20: movs r0, #10; bx lr
            0x2014, 0x4770, // 24: movs r0, #20; bx lr
            0x201e, 0x4770, // 28: movs r0, #30; bx lr
            0x2028, 0x4770, // 2c: movs r0, #40; bx lr
        ];
        let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
        let image = Image::from_raw(&bytes, 0x10000, "00010001 00000030 T sw").unwrap();
        let mut ctx = Ctx::new(Limits::default());
        ctx.prover.rom = vec![(0x10000, bytes.clone())];
        let mut results = Vec::new();
        loop {
            ctx.restart(&[]);
            let mut s = setup(&mut ctx, &image, "sw");
            match s.m.run(&mut ctx, &image, s.lr0, &classify(&image)) {
                Ok(Exit::Return) => {}
                Ok(_) => panic!("unexpected exit"),
                Err(e) => panic!("{e:?}"),
            }
            // On every path the result is the constant selected by the argument.
            let r = ctx.tm.as_const(s.m.regs[0]).expect("constant result");
            let x = ctx.unique_value(s.init[0]);
            match r {
                0 => assert!(x.is_none()),
                _ => assert_eq!(x, Some(r / 10 - 1)),
            }
            results.push(r);
            if !ctx.next_path() {
                break;
            }
        }
        results.sort_unstable();
        assert_eq!(results, [0, 10, 20, 30, 40]);
    }

    #[test]
    fn add() {
        check_fn("add", "int f(int a, int b) { return a + b; }", "f", &|ctx, r| {
            ctx.tm.add(r[0], r[1])
        });
    }

    #[test]
    fn max() {
        check_fn(
            "max",
            "int f(int a, int b) { return a > b ? a : b; }",
            "f",
            &|ctx, r| {
                let c = ctx.tm.slt(r[1], r[0]);
                ctx.tm.ite(c, r[0], r[1])
            },
        );
    }

    #[test]
    fn loop_sum() {
        let src = "int f(int a) { int s = 0; for (int i = 0; i < 10; i++) s += a + i; return s; }";
        check_fn("loop", src, "f", &|ctx, r| {
            let t = ctx.tm.scale(r[0], 10);
            ctx.tm.add_const(t, 45)
        });
    }

    #[test]
    fn switch_table() {
        if !have_gcc() {
            return;
        }
        let src = "int f(unsigned x) { switch (x) { case 0: return 11; case 1: return 22; case 2: return 37;\n\
                   case 3: return 41; case 4: return 59; case 5: return 63; case 6: return 2; default: return 7; } }";
        let vals = [11u64, 22, 37, 41, 59, 63, 2, 7, 7];
        for opt in OPTS {
            let image = compile("switch", src, opt);
            let mut ctx = Ctx::new(Limits::default());
            // The selector is pinned per case, as the C side's path condition would do: this exercises
            // both TBB/TBH dispatch and lookups in a read-only table at a path-determined address.
            for (x, want) in vals.iter().enumerate() {
                let r0 = ctx.named_sym("r0", 32);
                let k = ctx.tm.konst(32, if x == 8 { 0x8000_0000 } else { x as u64 });
                let pre = ctx.tm.eq(r0, k);
                ctx.decisions.clear();
                ctx.restart(&[pre]);
                let mut s = setup(&mut ctx, &image, "f");
                let what = format!("switch {opt} x={x}");
                assert!(
                    matches!(s.m.run(&mut ctx, &image, s.lr0, &classify(&image)), Ok(Exit::Return)),
                    "{what}"
                );
                let w = ctx.tm.konst(32, *want);
                check_eq(&mut ctx, s.m.regs[0], w, &what);
                check_saved(&mut ctx, &s, &what);
                assert!(!ctx.next_path(), "{what}: selector pinned, expected a single path");
            }
        }
    }

    #[test]
    fn bit_ops() {
        let src = "unsigned f(unsigned x, unsigned n) { n &= 31; unsigned r = (x << n) | (x >> ((32 - n) & 31));\n\
                   return __builtin_bswap32(r) ^ ((x >> 5) & 0x3f) ^ (unsigned)(signed char)x; }";
        check_fn("bits", src, "f", &|ctx, r| {
            let tm = &mut ctx.tm;
            let k31 = tm.konst(32, 31);
            let n = tm.and(r[1], k31);
            let nn = tm.neg(n);
            let back = tm.and(nn, k31);
            let a = tm.shl(r[0], n);
            let b = tm.lshr(r[0], back);
            let rot = tm.or(a, b);
            let mut sw = tm.extract(rot, 24, 8);
            for i in [2u8, 1, 0] {
                let byte = tm.extract(rot, i * 8, 8);
                sw = tm.concat(byte, sw);
            }
            let f = tm.extract(r[0], 5, 6);
            let f = tm.zext(f, 32);
            let sb = tm.extract(r[0], 0, 8);
            let sb = tm.sext(sb, 32);
            let t = tm.xor(sw, f);
            tm.xor(t, sb)
        });
    }

    #[test]
    fn division() {
        let src = "int f(int a, int b) { return a / b + (unsigned)a / (unsigned)b; }";
        check_fn("div", src, "f", &|ctx, r| {
            let tm = &mut ctx.tm;
            let q = tm.sdiv(r[0], r[1]);
            let u = tm.udiv(r[0], r[1]);
            tm.add(q, u)
        });
    }

    #[test]
    fn add64() {
        if !have_gcc() {
            return;
        }
        let src = "unsigned long long f(unsigned long long a, unsigned long long b) { return a + b * 3; }";
        for opt in OPTS {
            let image = compile("add64", src, opt);
            let mut ctx = Ctx::new(Limits::default());
            ctx.restart(&[]);
            let mut s = setup(&mut ctx, &image, "f");
            assert!(matches!(
                s.m.run(&mut ctx, &image, s.lr0, &classify(&image)),
                Ok(Exit::Return)
            ));
            let a = ctx.tm.concat(s.init[1], s.init[0]);
            let b = ctx.tm.concat(s.init[3], s.init[2]);
            let b3 = ctx.tm.scale(b, 3);
            let want = ctx.tm.add(a, b3);
            let got = ctx.tm.concat(s.m.regs[1], s.m.regs[0]);
            check_eq(&mut ctx, got, want, &format!("add64 {opt}"));
            check_saved(&mut ctx, &s, &format!("add64 {opt}"));
            assert!(!ctx.next_path());
        }
    }

    #[test]
    fn memory_and_globals() {
        if !have_gcc() {
            return;
        }
        let src = "int g; const int tbl[4] = {5, 6, 7, 8};\n\
                   int f(int *p, int i) { int old = *p; *p = old + tbl[2]; g = i; return old + p[1]; }";
        for opt in OPTS {
            let image = compile("mem", src, opt);
            let mut ctx = Ctx::new(Limits::default());
            // Precondition: p points below the image, so *p and p[1] cannot alias the global.
            let r0 = ctx.named_sym("r0", 32);
            let lim = ctx.tm.konst(32, 0x8000);
            let pre = ctx.tm.ult(r0, lim);
            ctx.restart(&[pre]);
            let mut s = setup(&mut ctx, &image, "f");
            assert!(matches!(
                s.m.run(&mut ctx, &image, s.lr0, &classify(&image)),
                Ok(Exit::Return)
            ));
            let what = format!("mem {opt}");
            let p = s.init[0];
            let old = ctx.tm.load(0, p, 4);
            let p4 = ctx.tm.add_const(p, 4);
            let p1 = ctx.tm.load(0, p4, 4);
            let want = ctx.tm.add(old, p1);
            check_eq(&mut ctx, s.m.regs[0], want, &what);
            let stored = s.m.read32(&mut ctx, &image, p);
            let want = ctx.tm.add_const(old, 7);
            check_eq(&mut ctx, stored, want, &what);
            let ga = ctx.tm.konst(32, image.object("g").unwrap().addr as u64);
            let gv = s.m.read32(&mut ctx, &image, ga);
            check_eq(&mut ctx, gv, s.init[1], &what);
            check_saved(&mut ctx, &s, &what);
        }
    }

    #[test]
    fn external_calls() {
        if !have_gcc() {
            return;
        }
        let src = "int ext(int); int f(int a) { return ext(a + 1) + 2; } int g(int a) { return ext(a + 1); }";
        for opt in OPTS {
            let image = compile("ext", src, opt);
            for (func, add) in [("f", 2u64), ("g", 0)] {
                let mut ctx = Ctx::new(Limits::default());
                ctx.restart(&[]);
                let mut s = setup(&mut ctx, &image, func);
                let what = format!("{func} {opt}");
                match s.m.run(&mut ctx, &image, s.lr0, &classify(&image)) {
                    Ok(Exit::Call { name }) => assert_eq!(name, "ext"),
                    _ => panic!("{what}: expected a call"),
                }
                let want = ctx.tm.add_const(s.init[0], 1);
                check_eq(&mut ctx, s.m.regs[0], want, &what);
                let ret = ctx.named_sym("ret0", 32);
                s.m.finish_call(&mut ctx, 0, Some(ret), None);
                assert!(
                    matches!(s.m.run(&mut ctx, &image, s.lr0, &classify(&image)), Ok(Exit::Return)),
                    "{what}"
                );
                let want = ctx.tm.add_const(ret, add);
                check_eq(&mut ctx, s.m.regs[0], want, &what);
                check_saved(&mut ctx, &s, &what);
            }
        }
    }

    #[test]
    fn trap() {
        if !have_gcc() {
            return;
        }
        let image = compile("trap", "void f(void) { __builtin_trap(); }", "-O2");
        let mut ctx = Ctx::new(Limits::default());
        ctx.restart(&[]);
        let mut s = setup(&mut ctx, &image, "f");
        assert!(matches!(
            s.m.run(&mut ctx, &image, s.lr0, &classify(&image)),
            Ok(Exit::Trap)
        ));
    }
}
