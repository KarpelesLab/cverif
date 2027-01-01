//! Shared symbolic-execution context: path condition, branching through the
//! prover, deterministic path replay and the memory model used by both the C
//! and the machine-code executors.

use crate::bv::{Prover, Verdict};
use crate::fxhash::{FxHashMap, FxHashSet};
use crate::term::{Env, Node, T, Terms};
use std::collections::{HashMap, HashSet};

/// A call of `fabs`, `fmax` or `fmin` the source evaluated with what C11 leaves open of
/// its result left open (see `Ctx::c11_source`).
#[derive(Clone, Debug)]
pub(crate) struct C11Call {
    /// `fp::c11_signature` of the function: stem, number of arguments, width.
    pub(crate) sig: (&'static str, usize, u8),
    pub(crate) args: Vec<T>,
    /// The unknown that decides what the standard leaves open.
    pub(crate) open: T,
    pub(crate) value: T,
}

/// Why a path stopped before producing a comparable result.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Stop {
    /// Exploration limit reached; the path (and its subtree) is not verified.
    Truncated(String),
    /// A construct the tool does not model.
    Unsupported(String),
    /// The two sides provably differ; the environment is a concrete witness.
    Mismatch(String, Option<Box<Env>>),
    /// The prover could not decide an equality.
    Inconclusive(String),
    /// The C program has undefined behaviour on every input of this path.
    Undefined,
    /// The C program stopped by calling a function that does not return.
    Halt,
}

pub type R<V> = Result<V, Stop>;

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Write {
    pub addr: T,
    /// Size in bytes.
    pub size: u8,
    pub val: T,
    /// For a store through a pointer of unknown target recorded in a private log: the exposed
    /// object (base, size) it lands in, if it lands in private memory at all.
    pub guard: Option<(T, u32)>,
    /// Not a store but the replacement of a whole range by unknown contents (`size` and `val`
    /// are unused): the object at `addr` was handed to code that may have written all of it.
    pub havoc: Option<Havoc>,
    /// Stored through an lvalue of a floating-point type: observed as that type, the value is
    /// compared modulo NaN (see [`crate::fp::same_value`]).
    pub float: bool,
}

/// Unknown contents of an object of `size` bytes: the byte at offset `o` is the byte at
/// `canon + o` of memory `mem`.  Both sides use the same memory and canonical base for the
/// same object, so they read the same values without knowing them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Havoc {
    pub size: T,
    pub mem: u32,
    pub canon: T,
}

/// First identifier of the memories that stand for havocked objects of dynamic size.
pub const HAVOC_BASE: u32 = 0x4000_0000;

/// Bound of a guard that stands for an object of dynamic size.
pub const DYN_GUARD: u32 = 0x7fff_ffff;

/// A private object whose address is known to the outside world (it was passed to an external
/// function): pointers obtained after `since` may point into it.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Exposed {
    pub base: T,
    pub size: u32,
    /// Size in bytes of an object whose size is not a constant (`size` is then unused).
    pub dyn_size: Option<T>,
    /// First world-memory snapshot in which the address may be found.
    pub since: u32,
    /// One-based number of the first call that may return or write the
    /// address. Calls that leave world memory untouched count here too.
    pub(crate) since_event: u32,
    /// Another term for `base` that the path condition makes equal to it: the source's
    /// object, for the binary's copy of an object both sides share.  Reads through pointers of
    /// unknown target are then expressed relative to it, as the source's are, so that the
    /// two sides build the same terms where they read the same bytes.
    pub alias: Option<T>,
    /// Values that cannot be the address of the object whatever `since` says of them: values
    /// computed before any external code knew the address, which a loop carries unchanged
    /// into the states its step starts from (where the object counts as visible from the
    /// start, see `verify::loops`).
    pub old: Vec<T>,
}

/// Memory of one side: a write log for "world" memory (anything reachable by the
/// caller) and one per private object (stack frame, C locals).
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Mem {
    pub world: Vec<Write>,
    pub private: HashMap<T, Vec<Write>>,
    /// Snapshot id of world memory; bumped by every external call.
    pub epoch: u32,
    /// Private objects that pointers of unknown origin may point into.
    pub exposed: Vec<Exposed>,
    /// Stores made so far to world memory (and through pointers of unknown target): two
    /// points with the same count have the same world memory but for what events changed.
    pub stores: u64,
    /// The same per private object (writes and havocs), by region.
    pub private_stores: HashMap<T, u64>,
    /// World memory at snapshot `epoch` is that after a call of the library's `memset`
    /// (`Event::fill`): (epoch, destination, length, byte).  Each byte in [destination,
    /// destination + length) of that snapshot is the byte, the others are unknown as in any
    /// snapshot (see `Ctx::filled`).  Only for the snapshot it names: another epoch reads as
    /// any snapshot does.
    pub fill: Option<(u32, T, T, T)>,
}

/// Where the entries of a write log at constant addresses are, for reads at constant
/// addresses (`Ctx::read_world_indexed`): a log of a block filled or copied at a fixed
/// address has thousands, and each read would otherwise look at every newer one (#97).
///
/// Sound because it changes only where a read starts: `read_log` passes by every entry at
/// a constant address that shares no byte with a read at a constant address (their
/// difference is known, and apart), and nothing else, so a read that starts at the newest
/// entry that may matter (the newest at a constant address that shares a byte with it, where
/// no entry newer than that one is at an address that is not a constant) yields what the
/// read of the whole log yields.
#[derive(Default)]
pub(crate) struct LogIndex {
    /// (constant address, size) -> index of the newest entry with them.
    at: FxHashMap<(u64, u8), usize>,
    /// Index of the newest entry that is not at a constant 32-bit address (or is a
    /// havocked range, or may land in another object).
    unplaced: Option<usize>,
}

impl LogIndex {
    pub(crate) fn new(tm: &Terms, log: &[Write]) -> LogIndex {
        let mut idx = LogIndex::default();
        for (i, w) in log.iter().enumerate() {
            match tm.as_const(w.addr) {
                Some(c) if w.havoc.is_none() && w.guard.is_none() && tm.width(w.addr) == 32 => {
                    idx.at.insert((c, w.size), i);
                }
                _ => idx.unplaced = Some(i),
            }
        }
        idx
    }
}

/// An expression can spend most of its time in one load. Check the clock
/// inside that load, keeping the work budget at the same instruction
/// boundaries. The final memory comparison checks both within the log.
#[derive(Clone, Copy)]
enum ReadLimit {
    None,
    Time,
    Budget,
}

/// Times `read_log` asks whether two accesses are apart before it takes them as overlapping
/// without asking.
const DIS_ASKS: u8 = 2;

/// The solver's conflicts for a question `implied_briefly` asks.
const BRIEF_CONFLICTS: u64 = 2_000;

/// Reason of the stop of a path that would make more than `Limits::max_depth` decisions.
pub const DEPTH_LIMIT: &str = "branch depth limit";

/// Conflicts the solver is given to show a goal without the compiler's model of the
/// language, where ranges show it with the model (see `Ctx::check`).
const MODEL_SHORT_TRY: u64 = 1000;

/// Most conflicts the solver is allowed on a question asked without the conditions held
/// back (see `Ctx::prove_lazily`) before it is asked with all of them.
const LAZY_CONFLICTS: u64 = 200;

/// Most terms of a goal looked at for the conditions held back that are about it (see
/// `Ctx::prove_lazily`).
const NEAR_NODES: usize = 2048;

/// Most conditions held back that a question asked briefly is asked with from the start
/// because a term of their store's address is one of the goal's (see `Ctx::prove_lazily`).
const NEAR_MAX: usize = 4096;

/// How a condition held back is about the terms of a goal (see `Ctx::lazy_near`).
enum Near {
    No,
    /// Its store's address is one of the goal's terms.
    Address,
    /// Its store's address is a sum, one of whose terms is one of the goal's.
    Sum,
}

/// Snapshot id used for never-written private memory (uninitialised locals, stack).
pub const UNINIT_EPOCH: u32 = 0x8000_0000;

#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct Limits {
    /// Maximum number of undetermined branches on one path.
    pub max_depth: usize,
    /// Maximum number of paths per function.
    pub max_paths: usize,
    /// Maximum number of executed source blocks and machine instructions per path.
    pub max_steps: u64,
    pub max_call_depth: usize,
    /// An access below the stack pointer is a difference, not a hazard (`--strict-stack`).
    pub strict_stack: bool,
}

/// The binary reads or stores below its stack pointer.  Without interrupts that is as good
/// as any other memory until the next call; with them, an exception taken at that point
/// pushes its frame over the bytes.  Reported next to the verdict, which it does not change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub struct Hazard {
    /// The instruction.
    pub pc: u32,
    pub size: u8,
    pub write: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_depth: 40,
            max_paths: 2000,
            max_steps: 20_000,
            max_call_depth: 48,
            strict_stack: false,
        }
    }
}

/// What one arm of a merged region or one possible jump-table read covered.
/// See `Ctx::feasible_arms` for how coverage is checked on the completed path.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Arm {
    /// Conjunction of the conditions under which the arm is executed.
    pub guard: T,
    /// Coverage points of the source.
    pub cov: Vec<u32>,
    /// Instructions and literal data of the binary: (address, length).
    pub insns: Vec<(u32, u8)>,
    pub data: Vec<(u32, u8)>,
    /// An individual table entry needs a witness even if the branch target
    /// is known. A merged conditional load can also cover just data.
    pub(crate) table_entry: bool,
}

/// Most places the arms of a merged region may store to.
pub const MAX_JOIN_STORES: usize = 24;

/// Reason of the stop of an arm that would have had to open a new path.
pub const NO_FORK: &str = "merge: fork inside an arm";

/// What is known about a branch condition on the current path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Open {
    Known(bool),
    /// Both outcomes have a witness.
    Both,
    /// The prover gave up on one of the two questions.
    Unsure,
}

/// The state of the context an arm starts from.
pub struct ArmMark {
    pc: usize,
    ub: usize,
    arms: usize,
}

/// Kinds of branch that open a new path, for the profile printed under `CVERIF_DEBUG`.
pub const FORK_KINDS: [&str; 12] = [
    "other",
    "src-logical",
    "src-cond",
    "src-if",
    "src-switch",
    "src-callee",
    "src-in-callee",
    "bin-forward",
    "bin-backward",
    "bin-it",
    "bin-table",
    "bin-in-callee",
];

/// Index in `FORK_KINDS` for short-circuit source operands.
pub(crate) const SRC_LOGICAL: usize = 1;

/// Index in `FORK_KINDS` for a forward branch of the machine code.
pub(crate) const BIN_FORWARD: usize = 7;

/// The left side of a simple assignment is evaluated before the right side (the default
/// is the right side first).  C leaves the order of the two open (C11 6.5.16p3).
pub const ORDER_ASSIGN: u8 = 1;
/// The right operand of a binary operator is evaluated before the left one; of a pointer
/// and a count added (`p + n`, `t[i]`) or of two pointers subtracted, where one of the two
/// has a side effect, the second before the first.
pub const ORDER_OPERANDS: u8 = 2;

/// Contraction plans (see `Ctx::contract`): nothing is fused (the source as written, two
/// roundings); products are fused, sum by sum (`Ctx::contract_point`), the left one where
/// both operands are products and nothing says which; likewise, the right one.
pub const CONTRACT_NONE: u8 = 0;
pub const CONTRACT_LEFT: u8 = 1;
pub const CONTRACT_RIGHT: u8 = 2;
/// What `Ctx::contract_seen` records.
pub const CONTRACT_SEEN_ONE: u8 = 1;
pub const CONTRACT_SEEN_TWO: u8 = 2;
/// In `a op= b`, `b` is evaluated before `a` is read (the default reads `a` first), and
/// before the object `a` is found where finding it has a side effect (`t[n++] += b`: the
/// default finds it first).
pub const ORDER_COMPOUND: u8 = 4;
/// The arguments of a call are evaluated from the last to the first.
pub const ORDER_ARGS: u8 = 8;
/// In `a = *p` where finding `a` calls a function, `p` is evaluated before `a` is found and
/// `*p` is read after it (the default evaluates the two sides one after the other).  Of a
/// binary operator with a comma operator in an operand (`x + (a, b)`), what the comma
/// sequences before the operand's value (`a`) is evaluated before both operands.
pub const ORDER_SPLIT: u8 = 16;
/// The store of an assignment is made before the stores its operands make as side effects
/// (`*c = (*i)++` with `c` a byte of `*i`; the default makes the side effects first).  C
/// sequences the store after the values of the operands only (C11 6.5.16p3).  Tried by
/// itself, and such a point is turned round on its own (`Ctx::flip_order`) only then.
pub const ORDER_STORES: u8 = 32;
/// No order: the source is run only on the inputs where no store of an assignment shares
/// a byte with a store its operands make as a side effect, as a condition of the path.  On
/// those the order of `ORDER_STORES` is nothing a binary can show, so what differs there in
/// every other order differs.  Nothing else is concluded from such a run: it leaves inputs
/// out that C defines.
pub const ORDER_APART: u8 = 64;

/// Most order points turned round one by one per function (see `Ctx::flip_order`).
const ORDER_FLIPS: usize = 4;

/// How often the choice made at contraction points is changed in one exploration (see
/// `Ctx::flip_contract`).
const CONTRACT_FLIPS: usize = 256;
/// How many of those may be to a value the machine code was not seen to compute.
const CONTRACT_GUESSES: usize = 12;

/// A point of a path where the build lets the compiler fuse a product with the sum or
/// difference it flows into (see `Ctx::contract_point`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct ContractPoint {
    /// Branch decisions made before it.
    pos: usize,
    /// What the source did there: 0 nothing fused, 1 the left operand, 2 the right one.
    choice: u8,
    /// The value with nothing fused, with the left operand fused, with the right one.
    values: [Option<T>; 3],
}

/// A point of a path where the order of evaluation is open (see `Ctx::order_point`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct OrderPoint {
    /// The expression evaluated there.
    site: usize,
    /// Branch decisions made before it.
    pos: usize,
    /// Turned round by itself (`Ctx::order_flips`).
    flipped: bool,
    /// Both parts did something the other could tell apart.
    seen: bool,
    /// Index of the first of two calls, one in each operand.
    pub(crate) call_pair: Option<usize>,
}

/// An expression evaluated in the other order from some point of the exploration on (see
/// `Ctx::flip_order`): the evaluations of it that paths explored before had already made
/// keep the order they had.  Those are the ones down the decisions `spine` (the path being
/// explored then, up to the point turned round) of the same exploration: before its `n`-th
/// order point where the path had made all those decisions, anywhere before that otherwise.
#[derive(Clone, Debug)]
pub(crate) struct OrderPref {
    site: usize,
    scope: u64,
    spine: Vec<bool>,
    n: u32,
}

/// The orders of evaluation chosen (see `Ctx::orders`).
pub(crate) struct Orders {
    flips: HashSet<(u64, Vec<bool>, u32)>,
    prefs: Vec<OrderPref>,
}

/// What one `Ctx::flip_order` turned round: the point, and the expression from then on if
/// it was the first time.
pub(crate) struct OrderTurn {
    flip: (u64, Vec<bool>, u32),
    pref: Option<OrderPref>,
}

/// A set of terms as bits by term index.
#[derive(Clone, Default, Debug)]
pub(crate) struct TermBits(Vec<u64>);

impl TermBits {
    fn set(&mut self, t: T) {
        let i = t as usize / 64;
        if i >= self.0.len() {
            self.0.resize(i + 1, 0);
        }
        self.0[i] |= 1 << (t % 64);
    }

    fn has(&self, t: T) -> bool {
        self.0.get(t as usize / 64).is_some_and(|w| w >> (t % 64) & 1 == 1)
    }
}

pub struct Ctx {
    pub tm: Terms,
    pub prover: Prover,
    /// Path condition: preconditions and branch decisions.
    pub pc: Vec<T>,
    /// Facts about where the stack is that hold on every path, added to the path condition
    /// only once a path reads through a pointer that may point into a local (see
    /// `mem_read`): elsewhere they are only weight for the solver.
    pub stack_facts: Vec<T>,
    /// External Rust C strings, as (data pointer, one-past address).
    /// A null pointer denotes a missing optional argument.
    pub(crate) cstr_inputs: Vec<(T, T)>,
    /// Conditions under which the C program has defined behaviour on this path.
    pub ub: Vec<T>,
    /// Conditions of `ub` the binary may not be compared under yet, each replaced in `ub` by
    /// `true` until it may (see `ub_release`): (position in `ub`, the condition, the number of
    /// the source's events and of its volatile accesses made before the source recorded it).
    ///
    /// Undefined behaviour does not reach back past a point where the program may stop: a
    /// call to a function that may not return (it may exit, loop for ever, jump away), an
    /// inline assembly statement or a volatile access (a write to a register may reset the
    /// device).  The source's behaviour up to such a point is defined whatever comes after
    /// it, so the binary must do what the source does up to it, on every input that gets
    /// there without undefined behaviour, even where the source has undefined behaviour
    /// after it.  A condition of definedness the source records after one of its events or
    /// volatile accesses therefore holds for the binary only once the binary has made every
    /// event and volatile access the source made before recording it (and so got past it):
    /// until then it is held here, and the binary's path is compared without it.
    pub(crate) ub_held: Vec<(usize, T, u32, u32)>,
    /// Some condition was held back on the current segment (see `ub_held`).
    pub(crate) ub_delayed: bool,
    /// A concrete read-only address was left as a symbolic load on the
    /// source side. The solver may yet fix it to the image's bytes.
    pub(crate) symbolic_rom_read: bool,
    /// Conditions of `ub` the solver is asked without until a counterexample breaks one
    /// (see `prove_lazily`): a store through a pointer misses each read-only object, one
    /// condition per object and store, of which a question about anything else needs none.
    /// The set is of terms, not of a path's conditions: it only says how a condition that
    /// is in `ub` is used, never that one holds.
    /// With each, where it is `!(a + c <u n)` for 32-bit `a` (a store at `a` misses the `n`
    /// bytes at `-c`): `(a, c, n)`, which `lazy_holds` evaluates without the term.
    pub(crate) lazy: FxHashMap<T, Option<(T, u64, u64)>>,
    /// Those of `lazy` a counterexample broke once: asked with from then on, where `ub`
    /// holds them (the questions of one function meet the same few again and again).
    lazy_needed: TermBits,
    /// The terms of `lazy` (`all`), and those of them whose form is recorded (`plain`): bits
    /// by term, for the scans of every condition of the path that each question makes.
    lazy_bits: TermBits,
    lazy_plain: TermBits,
    /// The bytes of each string literal the binary does not hold, by the base of the
    /// private object that stands for it (see `CExec::str_addr`): what never-written memory
    /// of that object holds (see `literal_initial`).
    pub(crate) literals: FxHashMap<T, Vec<u8>>,
    /// The objects and functions of the program that the image gives no address, by the
    /// symbol their address is to the source (see `CExec::note_placeless`): the size of
    /// each in bytes, 1 for a function and for an object whose size is not known, and
    /// whether that is the size of an object, whose end is then known.  The address of
    /// every byte of one is not null, nor is the address one past the end of such an
    /// object (`CExec::not_null`).
    pub(crate) placeless: FxHashMap<T, (u32, bool)>,
    /// Those of `placeless` that stand for an object the program declares which is no
    /// other object of it and shares its storage with none (see `CExec::note_placeless`):
    /// no byte of it has the address of a byte of another object (C11 6.5.9p6).  A string
    /// literal's array (`literals`) is not among them: it may share its storage with
    /// another's (6.4.5p7).
    pub(crate) distinct: FxHashSet<T>,
    /// The comparisons of two addresses the source made whose result C leaves to where the
    /// implementation puts the objects, of which the image shows nothing (see
    /// `CExec::by_layout`): the terms of the comparison (equal, and not equal), with what
    /// it depends on.  The source's value is then either, and a difference found through
    /// one is none (`layout_dependent`).
    pub(crate) layout_open: Vec<(T, T, String)>,
    /// Assumption `no-snan`: floating-point values that enter from outside are not signalling
    /// NaNs (a precondition recorded with the undefined-behaviour conditions).
    pub no_snan: bool,
    /// The `no-snan` precondition was recorded for some value of this function.
    pub snan_assumed: bool,
    /// Entry condition supplied by the verifier, common to the source and binary.
    pub(crate) privileged_msp: bool,
    /// At least one MSR PSP required the entry condition.
    pub(crate) used_privileged_msp: bool,
    /// Those among `ub` that hold in the compiler's model of the language rather than by the
    /// letter of the standard (type-based aliasing as GCC and clang implement it).  They are
    /// the last resort of a proof, and a proof that needed one says so.
    pub model: HashSet<T>,
    /// A proof on this function needed one of the `model` conditions.
    pub model_used: bool,
    /// One of the `model` conditions was assumed of code not known to have been built with
    /// GCC's strict aliasing (`assume_model`, not `assume_model_backed`): a proof that
    /// needed the model is then verified again under ISO C's rules alone in such code (see
    /// `verify::verify_following`).
    pub(crate) model_unbacked: bool,
    /// A plain store the source makes before a loop that never ends is not in the binary.
    pub hang_dropped: bool,
    /// Signed overflow was assumed not to happen in code of a unit whose options are not
    /// known (see `c::exec::CExec::no_overflow`).
    pub(crate) overflow_guessed: bool,
    /// Assumptions of the Rust bodies this check has entered.
    pub(crate) rust: crate::rust::Assumptions,
    /// Borrowed record layouts used by the Rust bodies entered on this check.
    pub(crate) rust_layouts: std::collections::BTreeSet<crate::c::ast::TypeId>,
    /// This execution entered Rust source, where moving a float preserves
    /// the bits even for NaNs. Require bit-exact comparisons in that case.
    pub(crate) rust_seen: bool,
    /// Explore failing Rust runtime checks through the panic boundary.
    pub(crate) rust_panic_abort: bool,
    /// Address of `__stack_chk_guard` in an image built with a stack protector (see
    /// `verify::Protector`).  Its bytes are memory like any other, on both sides.
    pub stack_guard: Option<u32>,
    /// Monotone count of memory accesses which may reach an exposed object.
    /// Used to rule out releasing a frame before a followed call (#110).
    pub(crate) exposed_accesses: u64,
    /// Never set: nothing is assumed of the stack protector's guard any more (see
    /// `verify::Protector`).
    #[deprecated(
        since = "0.1.11",
        note = "never set: the stack protector's guard is not assumed to keep its value"
    )]
    pub guard_kept: bool,
    /// A store-exclusive of the binary was taken to succeed: no exception came between it
    /// and its load-exclusive (see `thumb::exec`).
    pub exclusive_kept: bool,
    /// No longer set: a call into the non-secure state through libgcc's helper rests on the
    /// proof of the helper's code (see `verify::nonsecure_call`), not on its name.  (Kept for
    /// the public interface.)
    pub nonsecure_helper: bool,
    /// Never set (see `guard_kept`).
    #[deprecated(
        since = "0.1.11",
        note = "never set: the stack protector's guard is not assumed to keep its value"
    )]
    pub guard_stored: bool,
    /// A volatile bit-field was accessed by the binary through a narrower unit of its
    /// container than the source's (see `thumb::exec::Machine::volatile_access`).
    pub narrow_bitfield: bool,
    /// A call to a function the program defines was given the C library's meaning for its
    /// name (a hosted program's `memcpy`, `memmove`, `memset`, `strcmp` of two literals).
    /// Which ones: the function's index.
    pub library_used: std::collections::BTreeSet<u32>,
    /// The binary calls a library function whose value the source side computed, where the
    /// library only promises less than the value compilers produce (`isdigit`: non-zero):
    /// the call was given that value.
    pub library_values: std::collections::BTreeSet<&'static str>,
    /// The source evaluated a call of `fabs`, `fmax` or `fmin` as the library's function of
    /// the image, with what C11 leaves open of its result left open (`fp::c11_math_call`,
    /// `CExec::c11_call`).
    pub(crate) c11_read: bool,
    /// The binary called a routine that was given that meaning (`verify::model_c11_call`).
    pub(crate) c11_called: bool,
    /// On this path: the unknowns (`fp::c11_open_name`) that stand for what a call of a
    /// routine the binary made leaves open.  Each stands for one call.  See
    /// `verify::model_c11_call`.
    pub(crate) c11_bound: FxHashSet<T>,
    /// On this path: the calls the source evaluated so (`c11_read`): the function
    /// (`fp::c11_signature`), the arguments, the unknown and the value.
    pub(crate) c11_source: Vec<C11Call>,
    /// Where a routine's code is held to the contract (`C11::Contract`): the unknown of the
    /// contract's one call, which the value the code returns is put in place of
    /// (`verify::c11_result`).
    pub(crate) c11_open: Option<T>,
    /// Functions called through a declaration whose type is not the one they are defined
    /// with: the call was given the meaning the calling convention gives it (see
    /// `CExec::through_abi`), which the language leaves undefined.
    pub abi_calls: std::collections::BTreeSet<String>,
    /// Incompatible external array and object declarations interpreted
    /// using the accessing unit's own type (#231).
    pub(crate) object_views: std::collections::BTreeSet<String>,
    /// Functions of the C library called on some path as functions of their own: their code
    /// is not in the input, which refers to it (an object file not linked with the library,
    /// see `c::exec::CEnv::library_here`), or the program is freestanding (whose calls are
    /// not given the library's meaning).  The compiler may have relied on what the library
    /// promises of them, which nothing here says.
    pub unlinked_library: std::collections::BTreeSet<String>,
    /// Those of them called as the compiler's built-in (`c::ast::Func::builtin`), read as a
    /// call because the input refers to the routine without having its code (see
    /// `c::exec::CEnv::unlinked_builtins`).
    pub(crate) unlinked_builtin: std::collections::BTreeSet<String>,
    /// Hosted allocation calls whose freshness or effects on memory the compiler may use.
    pub(crate) allocators: std::collections::BTreeSet<&'static str>,
    /// The allocation functions called where the alignment of what they return is the C
    /// library's promise (`c::exec::CExec::allocation_alignment`), and whether the program
    /// defines the function itself.
    pub(crate) aligned_allocators: std::collections::BTreeSet<(&'static str, bool)>,
    /// A call of one of them was given that promise (in a reading made with it).
    pub(crate) alignment_assumed: bool,
    /// A binary calloc call replacing a source malloc, for a retry.
    pub(crate) calloc_fold: Option<usize>,
    /// Whether the conditions of the current path are satisfiable together with the model
    /// conditions: (length of `pc`, length of `ub`, a checksum of both, answer).
    model_sat: Option<(usize, usize, u64, bool)>,
    /// Deciding on what a call left in a scratch register ends the path (`Stop::Halt`) and
    /// sets `dead_hit`: for a machine compared with another machine, whose callee does not
    /// return if the code after the call does that.
    pub dead_garbage: bool,
    pub dead_hit: bool,
    /// Differences set aside by a comparison of two machines, with the reason.
    pub notes: Vec<String>,
    /// Conditions under which a byte read is one that a store through another address
    /// expression wrote, when `track_overlaps` is set.
    pub track_overlaps: bool,
    pub overlaps: Vec<T>,
    pub decisions: Vec<bool>,
    /// The direction a directed sample of the function wants the branch about to be decided
    /// to take (see `verify::loops::joins`), set by the source side just before it asks: a
    /// decision at or after position `steer_from` takes it instead of the one replayed or the
    /// default, and is recorded as taken.  It chooses which path is run, never what holds on
    /// it: a direction the path condition rules out is not taken.
    pub steer: Option<bool>,
    pub steer_from: usize,
    /// A sample of a path (see `verify::loops::joins`): an input that takes the path so far
    /// (a model of the path condition, checked to satisfy its first `.1` conditions).  A
    /// branch is then decided without the solver where the model already goes the way
    /// wanted, and the solver is only asked whether the other way can be taken; a branch both
    /// of whose ways the path condition allows is not told apart from one it decides.  Only
    /// for sampling: nothing a sample shows is concluded from it.
    pub sample_model: Option<(Box<Env>, usize)>,
    /// Write log entries still available for snapshots while sampling joins.
    /// Both executors draw from this budget. Proof segments always use None.
    pub(crate) sample_writes_left: Option<usize>,
    /// The solver of the samples of the function (see `verify::loops::joins`), kept from one
    /// sample to the next: they ask the same questions again along the paths they share.
    pub(crate) sample_prover: Option<Box<Prover>>,
    /// With a sample model, a new decision that nothing steers goes the way the model goes
    /// (rather than the default way), so that a loop no goal is beyond is gone round as often
    /// as that input makes it go; and a way steering wants is taken where an input of the path
    /// condition alone goes it that the no-undefined-behaviour assumptions hold for (see
    /// `verify::loops::search`).
    pub follow_model: bool,
    /// Positions in `decisions` of the new decisions that went the model's way so (nothing
    /// steered them), and the position at which a directed sample reached its last goal.
    pub free: Vec<usize>,
    pub goals_at: Option<usize>,
    /// Paths run only to see where they go (the search for a path round the loops, see
    /// `verify::loops::search`): the two sides' values are not compared (`verify::prove_eq`
    /// holds without a question to the prover).  Such a path proves nothing, and nothing is
    /// concluded from it but where to cut and what to guess.
    pub no_compare: bool,
    /// What kind of branch is about to be decided (see `FORK_KINDS`), and how many new
    /// decisions each kind opened: a profile of where the paths of a function come from.
    pub fork_kind: usize,
    pub forks: [u32; FORK_KINDS.len()],
    /// The branch about to be decided does not count towards `Limits::max_depth`
    /// (`uncounted`); taken by the branch like `fork_kind`.
    pub(crate) next_uncounted: bool,
    /// Decisions of the path so far, up to `pos`, that do not count towards
    /// `Limits::max_depth`: those of an access that may be misaligned (see
    /// `thumb::exec::Machine::align_fault`), whose other way ends the binary's path at once
    /// (a trap).  The limit is a measure of how far an exploration goes into the program's
    /// own branches, and those it leaves deeper by one per such access: the same path, with
    /// these decisions left out, is explored at the same depth as without them.  The count is
    /// a function of the path's decisions (a replay counts the same), so that which paths
    /// are cut short by the limit stays a function of the decisions too.
    pub(crate) uncounted: usize,
    /// What is known of the source branch about to be decided: that merging could join its
    /// region (`c::exec::MERGEABLE`), or, under `CVERIF_DEBUG`, why not; and how many new
    /// decisions each kind opened.
    pub profile: bool,
    pub fork_why: Option<&'static str>,
    pub fork_whys: std::collections::BTreeMap<&'static str, u32>,
    /// Which of the orders the language leaves open the source is run with (`ORDER_*`).
    pub order: u8,
    /// The floating-point contraction plan the source is run with (`CONTRACT_*`): which
    /// products C11 6.5p8 lets the compiler fuse with the sum or difference they are an
    /// operand of, in units where the build allows it (see `CExec::contraction`).
    pub contract: u8,
    /// What the source offered to contract on the paths explored: `CONTRACT_SEEN_ONE` a sum
    /// or difference with a product operand, `CONTRACT_SEEN_TWO` one whose operands are both
    /// products.
    pub contract_seen: u8,
    /// No longer set: a product fused in a unit whose options record that contraction is
    /// allowed is the build's own meaning, and one fused where nothing records it sets
    /// `contract_guessed`.
    pub contract_used: Option<crate::c::FpContract>,
    /// A product was fused under the plan in a unit where nothing records whether
    /// contraction is allowed (see `c::exec::CExec::contraction`).
    pub(crate) contract_guessed: bool,
    /// Code of a unit whose reading rests on an assumed compiler was run (see
    /// `c::ast::Program::assumed_compiler`): which compiler.
    pub(crate) compiler_assumed: Option<crate::c::target::Compiler>,
    /// Values of the current path that are products the source computed where the build
    /// allows contraction of any product with any sum it flows into (`-ffp-contract=fast`):
    /// the value, without its sign, and operands whose rounded product it is (see
    /// `c::exec::CExec::note_product`).
    pub(crate) products: FxHashMap<T, (T, T)>,
    /// Each floating quotient on the current path and the strictest options
    /// of the units that computed it. For explaining a difference only.
    pub(crate) quotients: FxHashMap<T, crate::c::ReciprocalMath>,
    /// The sums, differences and fused multiply-adds the machine code computed, on any path
    /// so far: what the choice at a contraction point is made from (`contract_point`).
    pub(crate) machine_sums: FxHashSet<T>,
    /// The contraction points of the current path, in the order they were evaluated.
    pub(crate) contract_trail: Vec<ContractPoint>,
    /// The choice made at each contraction point: by (the segment's start, see
    /// `order_scope`; the branch decisions made before the point; its place among the
    /// contraction points of the path).
    pub(crate) contract_choices: HashMap<(u64, Vec<bool>, u32), u8>,
    /// The choices already made at each point since the choices before it were (a bit
    /// each), and how often a choice was changed (`flip_contract`).
    contract_tried: HashMap<(u64, Vec<bool>, u32), u8>,
    contract_flips: usize,
    contract_guesses: usize,
    /// A condition was assumed because of the types of the accesses (strict aliasing) in a
    /// program some of whose units' options are not recorded (see
    /// `c::exec::CExec::typed_rule`).
    pub(crate) aliasing_guessed: bool,
    /// The binary called another output function of the C library than the source, which
    /// writes the same (see `verify::output_call`).
    pub(crate) output_rewritten: bool,
    /// And did so in code of a unit whose options are not known: whether the function is
    /// the compiler's built-in there is a guess (see `verify::BUILD_GUESSES`).
    pub(crate) output_guessed: bool,
    /// Something was read by whether the program is hosted where nothing says whether it
    /// is (`c::exec::CEnv::hosted_known`): a call given, or not given, the C library's
    /// meaning, a fact of a static that holds of a hosted program only.  The result holds
    /// of the reading taken, and the function is verified under the other one too (see
    /// `verify::hosted_reading`).
    pub(crate) hosted_guessed: bool,
    /// The binary ran code held in writable memory, or read a constant of that code's own
    /// literal pool there, as the image loads them (see `verify::RAM_CODE`).
    pub(crate) ram_code: bool,
    /// Where another order could have been observed: the kinds of expression (`ORDER_*`)
    /// both of whose parts did something a callee or the outside world can tell apart.
    pub order_seen: u8,
    /// Those among `ub` that are no undefined behaviour of the source: the conditions under
    /// which two stores share no byte, in a run on those inputs only (`ORDER_APART`).  An
    /// explanation lists them with the path, not with what is assumed.
    pub(crate) apart: Vec<T>,
    /// The points of the current path where the language leaves the order of evaluation
    /// open, in the order they were evaluated (see `Ctx::order_point`).
    pub(crate) order_trail: Vec<OrderPoint>,
    /// The stage under way is to end at once (see `verify::Job::found`): every check of the
    /// budget fails while this is set.
    pub(crate) abandon: bool,
    /// The points evaluated in the other order than `order` says: (the segment's start, see
    /// `order_scope`; the branch decisions made before the point; its place among the
    /// points of the path).
    pub order_flips: HashSet<(u64, Vec<bool>, u32)>,
    /// Expressions evaluated in the other order than `order` says from some point of the
    /// exploration on (see `OrderPref`).
    pub(crate) order_prefs: Vec<OrderPref>,
    /// Where the paths being explored start (0: the function's entry), so that the points
    /// of different explorations are told apart.
    pub order_scope: u64,
    /// State merging is on: a small conditional region without calls is executed on both
    /// sides of its condition and the results joined into if-then-else terms, instead of
    /// one path per side.
    pub merge: bool,
    /// Where set, an unsigned divide instruction gives an unknown of its own instead of the
    /// quotient, recorded here as (unknown, dividend, divisor): the same for the same operand
    /// terms.  A run with it covers every execution (whatever the quotient is), and its
    /// results are made exact by substituting the quotients afterwards (see `div64`).
    pub(crate) opaque_div: Option<Vec<(T, T, T)>>,
    /// Inside an arm of such a region (nesting depth): a branch that would open a new path
    /// stops the arm instead (`Stop::Truncated(NO_FORK)`), and the region is then not merged.
    pub no_fork: u32,
    /// Conditions of the arms being executed, outermost first.
    pub guards: Vec<T>,
    /// What the arms of the regions merged on this path covered.
    pub arms: Vec<Arm>,
    /// Regions merged so far in this function, and attempts given up.
    pub merges: (u32, u32),
    /// Join points of conditional regions, found once per function: of the source (keyed by
    /// the address of the body and the block) and of the machine code (keyed by address).
    pub src_joins: HashMap<(usize, usize), Option<usize>>,
    pub bin_joins: HashMap<u32, Option<u32>>,
    /// The branches of `bin_joins` whose region was found only by letting it branch
    /// backward or through a table (see `thumb::exec::region_join`).
    pub(crate) bin_back: HashSet<u32>,
    /// Regions merged as a whole (`thumb::exec::Machine::merge_dag`), found once per function
    /// for each branch and set of loop cut points.
    pub(crate) bin_dags: HashMap<u32, (Vec<u32>, Option<std::sync::Arc<crate::thumb::exec::Dag>>)>,
    /// Conditions of the regions merged so far.
    pub merge_conds: HashSet<T>,
    /// What `Terms::resolve` found for the condition being joined on: (condition, where it
    /// holds, where it does not).
    join_memo: (T, FxHashMap<T, T>, FxHashMap<T, T>),
    /// The indeterminate contents the source's merged regions left on one way only (see
    /// `join_mem`): each symbol that stands for them, with the value the source reads in
    /// their place and that place (address, size).  Of the current path.
    indet: FxHashMap<T, T>,
    indet_at: FxHashMap<T, (T, u8)>,
    /// What `indet_read` made of the terms it was given (the symbols are fresh: a term made
    /// before one of them cannot contain it, so the entries stay right as symbols are added).
    indet_memo: FxHashMap<T, T>,
    pub pos: usize,
    pub steps: u64,
    /// Entries of the memory logs looked at by the stores and loads of every path so far: a
    /// measure of effort that work units miss (long logs are walked without building terms).
    pub log_scans: u64,
    pub limits: Limits,
    /// Accesses below the stack pointer seen on any path so far.
    pub hazards: std::collections::BTreeSet<Hazard>,
    /// When set: every value the time of the path under way or the addresses it accesses
    /// depend on, as the path meets them: the condition of each branch decided (`branch`),
    /// and what the machine adds (`thumb::exec::Machine::observe`).  See
    /// `verify::qualify::Q::leaks`.
    pub observed: Option<Vec<T>>,
    /// Base addresses of private objects.
    pub private_bases: HashSet<T>,
    /// Wall-clock deadline for the current function.
    pub deadline: Option<std::time::Instant>,
    /// Budget in deterministic work units (see `work`), so that results do not depend on
    /// the speed of the machine.
    pub work_limit: u64,
    /// Cap on the terms, as a memory guard: on their number between steps, and on what they
    /// take at every term built (see `Terms::set_weight_cap`).
    pub max_terms: usize,
    /// Symbols standing for values the C standard leaves unspecified beyond a constraint (the
    /// magnitude of a `strcmp` result): a proof may rely on the constraint but a refutation that
    /// depends on the symbol is not a real difference.
    pub unspecified: HashSet<T>,
    /// Tag of the proof segment being executed (0: a path from the function entry).  Symbols
    /// that stand for run-time events are named after it, so that the events of an arbitrary
    /// loop iteration are distinct from those that happened before the loop.
    pub seg: u32,
    /// Private objects of the source whose place in the binary's frame is known (see
    /// `verify::match_value`); a counterexample may then mention their addresses.
    pub bound: HashSet<T>,
    /// Symbols that come into existence during execution (results of calls, contents of memory
    /// a callee may have written): their one-based event number, or zero if always new.
    births: HashMap<T, u32>,
    /// The named symbols, by name: one per width (see `named_sym`).
    named: HashMap<String, Vec<T>>,
    /// Split a path on where a store through a pointer of unknown target lands before a read
    /// of a fixed address goes through it (see `alias_split`).  On by default; off with
    /// `CVERIF_NO_ALIAS_SPLIT` (a measurement aid).
    pub split_aliases: bool,
    /// Store addresses a split pinned to a constant on some path: (the equality, the
    /// constant).  Used only on a path whose condition holds the equality (see `pinned`).
    pins: FxHashMap<T, Vec<(T, T)>>,
    /// How often the path condition was found to let two accesses overlap (by the term saying
    /// they do not, see `read_log`), for this function.
    dis_refuted: FxHashMap<T, u8>,
    /// Whether a term holds a choice (`Ite`), by term (see `settled_form`).
    has_choice: FxHashMap<T, bool>,
    /// The conditions of the choices in a term, by term (see `settled_form`).
    choice_conds: FxHashMap<T, Vec<T>>,
    /// The plain facts the conditions in `settled` were looked at under (see `settled_form`).
    settled_for: Vec<T>,
    /// What the range reasoning made of choice conditions under `settled_for`.
    settled: FxHashMap<T, Option<bool>>,
    /// Buffers kept for their memory between questions (see `model_copy`, `equal_form`,
    /// `under_path_facts`): each is emptied before it is used.
    model_buf: FxHashSet<T>,
    eq_buf: FxHashMap<T, T>,
    memo_buf: FxHashMap<T, T>,
    /// The terms met by a walk of `nodes`, `loads`, `subterms` or `has_ite`.
    walk_buf: FxHashSet<T>,
    /// What `equal_form` read from the conditions it was last given.
    eq_memo: EqMemo,
}

/// The replacements `equal_form` found in a list of conditions, in the order it found them,
/// with the list: the path condition, and the conditions for defined behaviour it used.
#[derive(Default)]
struct EqMemo {
    valid: bool,
    pc: Vec<T>,
    ub: Vec<T>,
    entries: Vec<EqEntry>,
}

/// A replacement of `equal_form`: a term by another, or a symbol or load `x` of a longer
/// sum by the sum `ts + k` of `w` bits, which is made only for a goal that has `x`.
enum EqEntry {
    Put(T, T),
    Long { x: T, w: u8, ts: Vec<(T, u64)>, k: u64 },
}

impl Ctx {
    // (`guard_kept` and `guard_stored` are kept, never set, for the public API.)
    #[allow(deprecated)]
    pub fn new(limits: Limits) -> Ctx {
        Ctx {
            tm: Terms::new(),
            prover: Prover::new(),
            pc: Vec::new(),
            stack_facts: Vec::new(),
            cstr_inputs: Vec::new(),
            ub: Vec::new(),
            lazy: FxHashMap::default(),
            lazy_needed: TermBits::default(),
            lazy_bits: TermBits::default(),
            lazy_plain: TermBits::default(),
            literals: FxHashMap::default(),
            placeless: FxHashMap::default(),
            distinct: FxHashSet::default(),
            layout_open: Vec::new(),
            no_snan: false,
            snan_assumed: false,
            privileged_msp: false,
            used_privileged_msp: false,
            model: HashSet::new(),
            model_used: false,
            model_unbacked: false,
            library_used: Default::default(),
            library_values: Default::default(),
            c11_read: false,
            c11_called: false,
            c11_bound: FxHashSet::default(),
            c11_source: Vec::new(),
            c11_open: None,
            order: 0,
            contract: CONTRACT_NONE,
            contract_seen: 0,
            contract_used: None,
            contract_guessed: false,
            compiler_assumed: None,
            products: Default::default(),
            quotients: Default::default(),
            machine_sums: Default::default(),
            contract_trail: Vec::new(),
            contract_choices: HashMap::new(),
            contract_tried: HashMap::new(),
            contract_flips: 0,
            contract_guesses: 0,
            aliasing_guessed: false,
            output_rewritten: false,
            output_guessed: false,
            hosted_guessed: false,
            ram_code: false,
            order_seen: 0,
            apart: Vec::new(),
            order_trail: Vec::new(),
            abandon: false,
            order_flips: HashSet::new(),
            order_prefs: Vec::new(),
            order_scope: 0,
            abi_calls: Default::default(),
            object_views: Default::default(),
            unlinked_library: Default::default(),
            unlinked_builtin: Default::default(),
            allocators: Default::default(),
            aligned_allocators: Default::default(),
            alignment_assumed: false,
            calloc_fold: None,
            hang_dropped: false,
            overflow_guessed: false,
            rust: Default::default(),
            rust_layouts: Default::default(),
            rust_seen: false,
            rust_panic_abort: false,
            stack_guard: None,
            exposed_accesses: 0,
            guard_kept: false,
            exclusive_kept: false,
            nonsecure_helper: false,
            narrow_bitfield: false,
            guard_stored: false,
            model_sat: None,
            dead_garbage: false,
            dead_hit: false,
            notes: Vec::new(),
            track_overlaps: false,
            overlaps: Vec::new(),
            decisions: Vec::new(),
            steer: None,
            steer_from: usize::MAX,
            sample_model: None,
            sample_writes_left: None,
            sample_prover: None,
            ub_held: Vec::new(),
            ub_delayed: false,
            symbolic_rom_read: false,
            follow_model: false,
            free: Vec::new(),
            goals_at: None,
            no_compare: false,
            fork_kind: 0,
            forks: [0; FORK_KINDS.len()],
            next_uncounted: false,
            uncounted: 0,
            profile: false,
            fork_why: None,
            fork_whys: std::collections::BTreeMap::new(),
            merge: false,
            opaque_div: None,
            no_fork: 0,
            guards: Vec::new(),
            arms: Vec::new(),
            merges: (0, 0),
            src_joins: HashMap::new(),
            bin_joins: HashMap::new(),
            bin_back: HashSet::new(),
            bin_dags: HashMap::new(),
            merge_conds: HashSet::new(),
            join_memo: (T::MAX, FxHashMap::default(), FxHashMap::default()),
            indet: FxHashMap::default(),
            indet_at: FxHashMap::default(),
            indet_memo: FxHashMap::default(),
            pos: 0,
            steps: 0,
            log_scans: 0,
            limits,
            hazards: Default::default(),
            observed: None,
            private_bases: HashSet::new(),
            deadline: None,
            work_limit: u64::MAX,
            max_terms: usize::MAX,
            unspecified: HashSet::new(),
            seg: 0,
            bound: HashSet::new(),
            births: HashMap::new(),
            named: HashMap::new(),
            split_aliases: {
                static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
                *ON.get_or_init(|| std::env::var_os("CVERIF_NO_ALIAS_SPLIT").is_none())
            },
            pins: FxHashMap::default(),
            dis_refuted: FxHashMap::default(),
            has_choice: FxHashMap::default(),
            choice_conds: FxHashMap::default(),
            settled_for: Vec::new(),
            settled: FxHashMap::default(),
            model_buf: FxHashSet::default(),
            eq_buf: FxHashMap::default(),
            memo_buf: FxHashMap::default(),
            walk_buf: FxHashSet::default(),
            eq_memo: EqMemo::default(),
        }
    }

    /// Names of the named symbols created so far.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.named.keys().map(|k| k.as_str())
    }

    /// A symbol identified by name: the same name gives the same symbol on every path.
    ///
    /// The width is part of the identity: a name given at two widths is two symbols.  The
    /// same event name can stand for values of different types on different paths: the
    /// source's `k`-th event is `ret{k}:<indirect call>` whatever the callee returns, so one
    /// path's `k`-th call through a pointer may return a `uint8_t` and another path's a
    /// pointer.  The two results are unrelated values (they exist on different paths), so
    /// two symbols assume nothing that one would not; handing the first path's 8-bit symbol
    /// to the second path built a 32-bit object out of 8 bits (an ill-formed store, issue
    /// #71).
    pub fn named_sym(&mut self, name: &str, w: u8) -> T {
        if let Some(&t) = (self.named.get(name)).and_then(|ts| ts.iter().find(|&&t| self.tm.width(t) == w)) {
            return t;
        }
        let t = self.tm.sym(name, w);
        self.named.entry(name.to_string()).or_default().push(t);
        if let Some(b) = Self::birth_of(name) {
            self.births.insert(t, b);
        }
        t
    }

    /// The unknown `t` may hold anything a running path can have computed, the address of an
    /// object exposed to external code included.
    pub fn mark_young(&mut self, t: T) {
        self.births.insert(t, 0);
    }

    /// Symbols created while a path runs are named after the event that produces them:
    /// `ret{k}:…` and `esc{k}:…` exist from event `k + 1`; register garbage after a call
    /// (`clob…`) and values read from volatile objects (`vol…`) are treated as always new.
    fn birth_of(name: &str) -> Option<u32> {
        for prefix in ["ret", "esc"] {
            if let Some(rest) = name.strip_prefix(prefix) {
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                if !digits.is_empty() && rest[digits.len()..].starts_with(':') {
                    return Some(digits.parse::<u32>().unwrap_or(0).saturating_add(1));
                }
            }
        }
        if name.starts_with("clob") || name.starts_with("vol") {
            return Some(0);
        }
        None
    }

    /// Could the value `t` have been computed from something that only became available in
    /// world snapshot `since` or later (so that it may be the address of an object exposed then)?
    pub fn young(&self, t: T, since: u32) -> bool {
        self.young_besides(t, since, &[])
    }

    /// `young`, with the values in `old` (and what they are computed from) known not to be.
    pub fn young_besides(&self, t: T, since: u32, old: &[T]) -> bool {
        self.young_from(t, since, since, old)
    }

    /// Calls and world snapshots have separate counters. After a read-only
    /// call, comparing a return's event number to a snapshot number can make
    /// an earlier return appear to point into a local first exposed later.
    fn young_from(&self, t: T, since: u32, since_event: u32, old: &[T]) -> bool {
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) || old.contains(&x) {
                continue;
            }
            match self.tm.node(x) {
                crate::term::Node::Load(m, _) if *m >= since => return true,
                _ => {}
            }
            if let Some(&b) = self.births.get(&x)
                && (b == 0 || b >= since_event)
            {
                return true;
            }
            crate::bv::Prover::push_children(self.tm.node(x), &mut stack);
        }
        false
    }

    /// May a world address (one that is not syntactically inside a private object) point into
    /// the exposed object `e`?
    pub fn may_point_into(&self, addr: T, e: &Exposed) -> bool {
        self.young_from(addr, e.since, e.since_event, &e.old) || self.mentions_private(addr)
    }

    /// Is `addr` a multiple of `size` (a power of two) on this path?
    fn aligned_to(&mut self, addr: T, size: u8) -> bool {
        if let Some(a) = self.tm.as_const(addr) {
            return a % size as u64 == 0;
        }
        let bits = size.trailing_zeros() as u8;
        let low = self.tm.extract(addr, 0, bits);
        let zero = self.tm.konst(bits, 0);
        let goal = self.tm.eq(low, zero);
        self.implied(goal)
    }

    /// `addr` lies inside the exposed object.
    pub fn inside(&mut self, addr: T, e: &Exposed) -> T {
        self.inside_at(addr, e, e.base)
    }

    fn inside_at(&mut self, addr: T, e: &Exposed, base: T) -> T {
        let off = self.tm.sub(addr, base);
        let n = match e.dyn_size {
            Some(n) => n,
            None => self.tm.konst(32, e.size as u64),
        };
        self.tm.ult(off, n)
    }

    /// Replace the `size` bytes of the private object at `base` by the contents of memory `id`
    /// (unknown values, the same for whoever reads the same offset from `canon`).
    pub fn mem_havoc(&mut self, mem: &mut Mem, base: T, size: T, id: u32, canon: T) {
        let Some(r) = self.region(base) else { return };
        *mem.private_stores.entry(r).or_default() += 1;
        mem.private.entry(r).or_default().push(Write {
            addr: base,
            size: 0,
            val: size,
            guard: None,
            havoc: Some(Havoc { size, mem: id, canon }),
            float: false,
        });
    }

    /// How a read of `size` bytes at `addr` relates to a havocked range: (wholly inside,
    /// wholly outside).
    fn havoc_relation(&mut self, addr: T, size: u8, base: T, h: &Havoc) -> (T, T) {
        let off = self.tm.sub(addr, base);
        let n = self.tm.konst(32, size as u64);
        // inside: size <= S and off <= S - size
        let fits = self.tm.ule(n, h.size);
        let room = self.tm.sub(h.size, n);
        let low = self.tm.ule(off, room);
        let inside = self.tm.and(fits, low);
        // outside: at or after the end, or wholly before the start (base - addr >= size)
        let after = self.tm.ule(h.size, off);
        let back = self.tm.sub(base, addr);
        let before = self.tm.ule(n, back);
        let apart = self.tm.and(after, before);
        (inside, apart)
    }

    /// A symbol for a run-time event (a value read or returned), distinct per proof segment.
    pub fn event_sym(&mut self, name: &str, w: u8) -> T {
        if self.seg == 0 {
            self.named_sym(name, w)
        } else {
            let n = format!("{name}~{}", self.seg);
            self.named_sym(&n, w)
        }
    }

    pub fn private_base(&mut self, name: &str) -> T {
        let t = self.named_sym(name, 32);
        self.private_bases.insert(t);
        t
    }

    /// Start replaying from the beginning with the current decision vector.
    pub fn restart(&mut self, pre: &[T]) {
        self.pc.clear();
        self.pc.extend_from_slice(pre);
        self.ub.clear();
        self.apart.clear();
        self.symbolic_rom_read = false;
        self.ub_held.clear();
        self.model.clear();
        self.model_sat = None;
        self.bound.clear();
        self.pos = 0;
        self.uncounted = 0;
        self.next_uncounted = false;
        self.steps = 0;
        self.no_fork = 0;
        self.guards.clear();
        self.arms.clear();
        self.order_trail.clear();
        self.contract_trail.clear();
        self.products.clear();
        self.quotients.clear();
        self.c11_bound.clear();
        self.c11_source.clear();
        self.c11_open = None;
        self.order_scope = 0;
        self.free.clear();
        self.goals_at = None;
        self.indet.clear();
        self.indet_at.clear();
        self.indet_memo.clear();
    }

    /// A point of the path where the language leaves the order of evaluation of two parts
    /// of an expression open (`kind`, one of `ORDER_*`; `site`, the expression): true if they
    /// are evaluated in the other order than the default (see `ORDER_*`), and the point's
    /// index (for `order_noted`).
    ///
    /// The order is `order`, except where `flip_order` turned it round.  Which order is used
    /// is the source's choice, and C lets it choose anew at each evaluation (unsequenced or
    /// indeterminately sequenced, C11 6.5p2-3, 6.5.2.2p10, 6.5.16p3): a binary that behaves as
    /// the source does with *some* choice at each evaluation is correct.  Here the choice is a
    /// function of what the execution did before the point: of the branch decisions made
    /// before it and of its place among the points of the path.  Every execution of the
    /// source down the same decisions reaches the same point there, so as long as the
    /// function does not change, the paths explored are those of one source whose choices
    /// are fixed in advance, and every input takes one of them.  It changes only in
    /// `flip_order`, and only for evaluations no path explored before had made (or made on
    /// paths that are all explored again).
    pub fn order_point(&mut self, kind: u8, site: usize) -> (bool, usize) {
        let n = self.order_trail.len();
        let pos = self.pos.min(self.decisions.len());
        let made = &self.decisions[..pos];
        let mut other = self.order & kind != 0;
        for p in self.order_prefs.iter().filter(|p| p.site == site) {
            let before = p.scope == self.order_scope
                && p.spine.starts_with(made)
                && (made.len() < p.spine.len() || n as u32 <= p.n);
            other ^= !before;
        }
        let flipped =
            !self.order_flips.is_empty() && self.order_flips.contains(&(self.order_scope, made.to_vec(), n as u32));
        self.order_trail.push(OrderPoint {
            site,
            pos,
            flipped,
            seen: false,
            call_pair: None,
        });
        (other ^ flipped, n)
    }

    /// A point of the path where the build lets the compiler fuse a product with the sum or
    /// difference it is an operand of, or not (see `c::exec::CExec::contraction`): `plain`
    /// is the value with nothing fused, `fused` the value with the left operand fused and
    /// with the right one, where that operand is a product.  What the source does there: 0
    /// nothing is fused, 1 the left operand, 2 the right one.
    ///
    /// The compiler chose at each such evaluation, and a binary that behaves as the source
    /// does with *some* choice at each is correct.  As for the orders of evaluation
    /// (`order_point`), the choice is a function of what the execution did before the
    /// point: of the branch decisions made before it and of its place among the contraction
    /// points of the path, so the paths explored are those of one source whose choices are
    /// fixed, and every input takes one of them.  The first time a point is reached the
    /// choice is the plan's (a product fused, the right one under `right` where both are),
    /// unless the machine code was seen (on a path explored before) to compute one of the
    /// other values and not that one; it is then kept, and changes only in `flip_contract`.
    /// Which choice is made only decides which of the sources the build allows is compared:
    /// what the machine code did is a hint, never a reason to accept anything.
    pub(crate) fn contract_point(&mut self, plain: T, fused: [Option<T>; 2], right: bool) -> u8 {
        let n = self.contract_trail.len() as u32;
        let pos = self.pos.min(self.decisions.len());
        let key = (self.order_scope, self.decisions[..pos].to_vec(), n);
        let values = [Some(plain), fused[0], fused[1]];
        let plan = match (fused, right) {
            ([Some(_), None], _) | ([Some(_), Some(_)], false) => 1,
            ([None, Some(_)], _) | ([Some(_), Some(_)], true) => 2,
            ([None, None], _) => 0,
        };
        let choice = match self.contract_choices.get(&key) {
            Some(&c) if values[c as usize].is_some() => c,
            // (The point is no longer the one the choice was made at: an order of
            // evaluation was turned round before it.)
            Some(_) => plan,
            None => {
                let seen = self.contract_seen_by_machine(&values);
                let c = if seen & (1 << plan) != 0 || seen == 0 {
                    plan
                } else {
                    seen.trailing_zeros() as u8
                };
                self.contract_choices.insert(key.clone(), c);
                *self.contract_tried.entry(key).or_insert(0) |= 1 << c;
                c
            }
        };
        self.contract_trail.push(ContractPoint { pos, choice, values });
        choice
    }

    /// Which of the values of a contraction point the machine code computed: a bit each.
    fn contract_seen_by_machine(&self, values: &[Option<T>; 3]) -> u8 {
        (0..3u8)
            .filter(|&c| values[c as usize].is_some_and(|t| self.machine_sums.contains(&t)))
            .fold(0, |m, c| m | 1 << c)
    }

    /// The path failed: change the choice at the last contraction point of the path where
    /// the machine code is now known to have computed another of the point's values, one
    /// not tried there yet, and go back to the branch decisions made before the point, so
    /// that every path through it is explored again with the new choice (the next path is
    /// the first of them).  The choices at the points after it are made anew.  Where there
    /// is no such point, the last one whose value the machine code was not seen to compute
    /// is given another value not tried yet (the machine code may hold the same value in
    /// other terms, or as part of a fused one): a few times at most.  False if there is
    /// nothing to change.
    pub(crate) fn flip_contract(&mut self) -> bool {
        if self.contract_flips >= CONTRACT_FLIPS {
            return false;
        }
        for guess in [false, true] {
            if guess && self.contract_guesses >= CONTRACT_GUESSES {
                break;
            }
            for n in (0..self.contract_trail.len()).rev() {
                let ContractPoint { pos, choice, values } = self.contract_trail[n];
                if pos > self.decisions.len() {
                    continue;
                }
                let scope = self.order_scope;
                let spine = self.decisions[..pos].to_vec();
                let key = (scope, spine.clone(), n as u32);
                let tried = self.contract_tried.get(&key).copied().unwrap_or(0) | 1 << choice;
                let seen = self.contract_seen_by_machine(&values);
                let open = if guess {
                    if seen & (1 << choice) != 0 {
                        continue;
                    }
                    (0..3u8)
                        .filter(|&c| values[c as usize].is_some())
                        .fold(0, |m, c| m | 1 << c)
                        & !tried
                } else {
                    seen & !tried
                };
                if open == 0 {
                    continue;
                }
                let now = open.trailing_zeros() as u8;
                let after = |k: &(u64, Vec<bool>, u32)| {
                    k.0 == scope && k.1.starts_with(&spine) && (k.1.len() > spine.len() || k.2 > n as u32)
                };
                self.contract_choices.retain(|k, _| !after(k));
                self.contract_tried.retain(|k, _| !after(k));
                self.contract_tried.insert(key.clone(), tried | 1 << now);
                self.contract_choices.insert(key, now);
                self.contract_flips += 1;
                self.contract_guesses += guess as usize;
                self.decisions.truncate(pos);
                return true;
            }
        }
        false
    }

    /// The two parts evaluated at order point `idx` were both seen to do something the
    /// other could tell apart (see `CExec::note_order`).
    pub fn order_noted(&mut self, kind: u8, idx: usize) {
        self.order_seen |= kind;
        if let Some(p) = self.order_trail.get_mut(idx) {
            p.seen = true;
        }
    }

    /// The path failed: turn round the last order point of the path at which the other
    /// order could be told apart and that has not been turned round yet, and go back to the
    /// branch decisions made before it, so that every path through that point is explored
    /// again in the other order (the next path is the first of them).  The expression of
    /// the point is evaluated in the other order from then on, the first time it is turned
    /// round (a compiler mostly chooses one order for an expression): where it then
    /// differs, that one point is turned round by itself, a few at most.  False if there is
    /// nothing to turn round.
    ///
    /// The last such point of an expression never turned round is taken before one of an
    /// expression already turned round: for that one the other order was the compiler's
    /// elsewhere, and the difference is more likely another expression's.  (MicroPython's
    /// `str_rsplit` stores a call's result through `res->items` at two places, which GCC
    /// reads after the call: a path through both differed at the second after the first was
    /// turned round, and the last point, an evaluation of the first, was turned back, which
    /// spent the points that may be turned round one by one without ever turning the
    /// second.)  Which point is turned round only chooses the orders explored.
    ///
    /// The paths explored before went through the point with the other choice; those that
    /// share its decisions are all explored again.  Every evaluation those paths made that
    /// another path may make again (one down the decisions of the path being explored, up to
    /// the point) keeps its choice (`OrderPref`): the choice stays a function of the decisions
    /// before each point, as `order_point` requires.
    pub fn flip_order(&mut self) -> bool {
        self.turn_order().is_some()
    }

    /// `flip_order`, saying what it turned round.
    pub(crate) fn turn_order(&mut self) -> Option<OrderTurn> {
        let open = |p: &OrderPoint| p.seen && !p.flipped;
        let fresh = |p: &OrderPoint| open(p) && !self.order_prefs.iter().any(|q| q.site == p.site);
        let n = (self.order_trail.iter().rposition(fresh)).or_else(|| self.order_trail.iter().rposition(open))?;
        self.turn_at(n)
    }

    /// A call mismatch identified a particular pair of unsequenced operands.
    pub(crate) fn flip_calls(&mut self, event: usize) -> bool {
        let Some(n) = self
            .order_trail
            .iter()
            .rposition(|p| p.seen && !p.flipped && p.call_pair == Some(event))
        else {
            return false;
        };
        self.turn_at(n).is_some()
    }

    fn turn_at(&mut self, n: usize) -> Option<OrderTurn> {
        let OrderPoint { site, pos, .. } = self.order_trail[n];
        if pos > self.decisions.len() {
            return None;
        }
        let first = !self.order_prefs.iter().any(|p| p.site == site);
        if !first && self.order_flips.len() >= ORDER_FLIPS {
            return None;
        }
        let spine = self.decisions[..pos].to_vec();
        let flip = (self.order_scope, spine.clone(), n as u32);
        if !self.order_flips.insert(flip.clone()) {
            return None;
        }
        // (the point itself keeps the old order there and is turned round by its flip)
        let pref = first.then_some(OrderPref {
            site,
            scope: self.order_scope,
            spine,
            n: n as u32,
        });
        self.order_prefs.extend(pref.clone());
        self.decisions.truncate(pos);
        Some(OrderTurn { flip, pref })
    }

    /// The orders of evaluation chosen so far (see `flip_order`), for `set_orders`.
    pub(crate) fn orders(&self) -> Orders {
        Orders {
            flips: self.order_flips.clone(),
            prefs: self.order_prefs.clone(),
        }
    }

    /// Choose the orders of evaluation `orders` saved again, then turn round again what
    /// `turns` (made since, by `turn_order`) turned round: what else was turned round since
    /// is dropped.  An expression keeps one preference at most (`order_point` takes every
    /// preference of the expression into account, so that a second one would turn it back).
    ///
    /// Only for between explorations: the choice is then again a function of the execution
    /// before each point, fixed for the whole of the next exploration, as `order_point`
    /// requires.
    pub(crate) fn set_orders(&mut self, saved: Orders, turns: Vec<OrderTurn>) {
        self.order_flips = saved.flips;
        self.order_prefs = saved.prefs;
        for t in turns {
            self.order_flips.insert(t.flip);
            if let Some(p) = t.pref
                && !self.order_prefs.iter().any(|q| q.site == p.site)
            {
                self.order_prefs.push(p);
            }
        }
    }

    /// Advance the decision vector to the next unexplored path.  False when done.
    pub fn next_path(&mut self) -> bool {
        while let Some(last) = self.decisions.pop() {
            if last {
                self.decisions.push(false);
                return true;
            }
        }
        false
    }

    /// Charge the entire log before copying it. A cut must have the complete
    /// state of this arrival, even if it shares a long prefix with the last.
    pub(crate) fn cut_memory(&mut self, mem: &Mem) -> R<Mem> {
        if let Some(left) = &mut self.sample_writes_left {
            let writes = mem.world.len() + mem.private.values().map(Vec::len).sum::<usize>();
            if writes > *left {
                *left = 0;
                return Err(Stop::Truncated("join sample write limit".into()));
            }
            *left -= writes;
        }
        Ok(mem.clone())
    }

    pub fn step(&mut self) -> R<()> {
        self.steps += 1;
        if self.steps > self.limits.max_steps {
            return Err(Stop::Truncated(format!(
                "step limit (--max-steps {})",
                self.limits.max_steps
            )));
        }
        self.check_deadline()
    }

    /// Work done so far: one unit per term created and per thousand solver propagations.
    /// Deterministic for a given input, unlike elapsed time.
    pub fn work(&self) -> u64 {
        self.prover.counters().3 / 1000 + self.tm.len() as u64
    }

    /// Set the effort limits for the current function.
    pub fn set_budget(&mut self, work_limit: u64, max_terms: usize, deadline: Option<std::time::Instant>) {
        self.work_limit = work_limit;
        self.max_terms = max_terms;
        self.tm.set_weight_cap(max_terms);
        self.deadline = deadline;
        // The solver stops by itself when the whole budget has gone into propagation.
        self.prover.set_limits(work_limit.saturating_mul(1000), deadline);
    }

    pub fn check_deadline(&self) -> R<()> {
        crate::mem::look();
        if self.abandon {
            return Err(Stop::Truncated("abandoned".into()));
        }
        if self.tm.len() > self.max_terms {
            return Err(Stop::Truncated("term limit".into()));
        }
        if self.work_limit != u64::MAX && self.work() > self.work_limit {
            return Err(Stop::Truncated("work limit".into()));
        }
        self.check_time()
    }

    fn check_time(&self) -> R<()> {
        if crate::timing::deadline_reached(self.deadline) {
            return Err(Stop::Truncated("time limit".into()));
        }
        Ok(())
    }

    /// Open a scope of the work profile (`CVERIF_WORKPROF`, see `crate::workprof`).
    pub fn prof_enter(&self, label: impl FnOnce() -> String) {
        if crate::workprof::enabled() {
            crate::workprof::enter(label, self.tm.len() as u64, self.prover.counters().3);
        }
    }

    /// Close the innermost scope of the work profile.
    pub fn prof_exit(&self) {
        if crate::workprof::enabled() {
            crate::workprof::exit(self.tm.len() as u64, self.prover.counters().3);
        }
    }

    /// A question put to the prover directly (not through `check`): the same as
    /// `self.prover.prove`, with its work in a scope of the work profile of its own (`p@what`).
    pub fn prove_in(&mut self, what: &str, assumptions: &[T], goal: T) -> Verdict {
        self.prof_enter(|| format!("p@{what}"));
        let v = self.prover.prove(&mut self.tm, assumptions, goal);
        self.prof_exit();
        v
    }

    /// Ask the solver about the condition `u` of `ub` only once a counterexample breaks it
    /// (see `lazy`), with its form `(a, c, n)` if it is `!(a + c <u n)`, `a` 32 bits wide.
    pub(crate) fn mark_lazy(&mut self, u: T, form: Option<(T, u64, u64)>) {
        if form.is_some() {
            self.lazy_plain.set(u);
        }
        self.lazy_bits.set(u);
        self.lazy.entry(u).or_insert(form);
    }

    /// The terms `t` is made of, itself included, up to `cap` of them.
    /// (In the table `walk_buf` holds, emptied first: give it back when done.)
    fn subterms(&mut self, t: T, cap: usize) -> FxHashSet<T> {
        let mut seen = std::mem::take(&mut self.walk_buf);
        seen.clear();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if seen.len() >= cap {
                break;
            }
            if seen.insert(x) {
                stack.extend(Prover::children_of(self.tm.node(x)));
            }
        }
        seen
    }

    /// Whether the condition `u` of `lazy` is about a store whose address is made of the
    /// terms in `near`: its address itself, or a term of the sum it is.
    fn lazy_near(&self, u: T, near: &FxHashSet<T>) -> Near {
        let Some(&Some((a, _, _))) = self.lazy.get(&u) else {
            return Near::No;
        };
        if near.contains(&a) {
            return Near::Address;
        }
        match self.tm.node(a) {
            Node::Sum(ts, _) if ts.iter().any(|x| near.contains(&x.0)) => Near::Sum,
            _ => Near::No,
        }
    }

    /// Whether `env` satisfies the condition `u` of `lazy`: `Terms::eval` of it, or, for one
    /// whose form is recorded, the same computed from the value of the address alone (the
    /// address is evaluated once for all the objects a store must miss).
    fn lazy_holds(&self, u: T, env: &Env, memo: &mut FxHashMap<T, u64>) -> bool {
        match self.lazy.get(&u) {
            Some(&Some((a, c, n))) => {
                let v = self.tm.eval_in(a, env, memo);
                (v.wrapping_add(c) & 0xffff_ffff) >= n
            }
            _ => self.tm.eval_in(u, env, memo) == 1,
        }
    }

    /// `prover.prove(all, goal)` (with at most `cap` conflicts, if given), the conditions of
    /// `all` that are `lazy` held back until a counterexample breaks one.  The answer is the
    /// one the question with all of `all` has:
    ///
    /// - a proof from some of the assumptions is a proof from all of them (what follows from
    ///   fewer facts follows from more);
    /// - a counterexample is returned only once every condition held back evaluates to true
    ///   in it (`Terms::eval`, the terms' own meaning, which the solver's models are checked
    ///   against elsewhere too), so it satisfies all of `all` and refutes the goal: a
    ///   counterexample to the whole question.  One that breaks some is not returned: the
    ///   conditions it breaks are added and the question asked again, at most once per
    ///   condition held back, since each round adds one;
    /// - where the solver gives up, the question is asked again with every condition, as
    ///   it was asked before conditions were held back.
    ///
    /// So a satisfiable answer (a model of `all`) is as good as evidence that the
    /// assumptions can hold together as before (`model_consistent`, `follow_model`): it is
    /// a model of all of them.  With `what`, the work goes to a scope `p@what` of the work
    /// profile, as with `prove_in`.
    fn prove_lazily(&mut self, what: Option<&str>, all: &[T], goal: T, cap: Option<u64>) -> Verdict {
        let held_back = |ctx: &Ctx, &u: &T| ctx.lazy_bits.has(u) && !ctx.lazy_needed.has(u);
        let ask_all = self.lazy.is_empty() || !all.iter().any(|u| held_back(self, u));
        if let Some(w) = what {
            self.prof_enter(|| format!("p@{w}"));
        }
        let ask = |ctx: &mut Ctx, facts: &[T], cap: Option<u64>| match cap {
            Some(c) => ctx.prover.prove_capped(&mut ctx.tm, facts, goal, c),
            None => ctx.prover.prove(&mut ctx.tm, facts, goal),
        };
        let v = if ask_all {
            ask(self, all, cap)
        } else {
            // (Those about a store whose address is made of terms of the goal are asked with
            // from the start: they are the ones a question about that store needs, and
            // without them the solver meets counterexamples in read-only memory that it
            // refines byte by byte, or gives up.)
            let near = self.subterms(goal, NEAR_NODES);
            let mut facts: Vec<T> = Vec::with_capacity(all.len());
            let mut held: Vec<T> = Vec::new();
            // (In a question asked briefly (`implied_briefly`), those near the goal by a term
            // of their address's sum only, where there are more than `NEAR_MAX` of them, are
            // held back too, all together: a loop's stores through one pointer, `p + 4*i` for
            // every `i`, each with a condition per read-only object, made every question
            // about `p` carry thousands of them, and the solver spend its budget on them.  A
            // counterexample that breaks one of them has them all added at once, as they were
            // before, rather than a few at a time over as many rounds.  (Not in the other
            // questions, nor for fewer: checking every counterexample against them cost more
            // than it saved.)  Which conditions are held back decides only what the question
            // costs, never its answer: see above.)
            let mut crowd: Vec<T> = Vec::new();
            for &u in all {
                if !held_back(self, &u) {
                    facts.push(u);
                    continue;
                }
                match self.lazy_near(u, &near) {
                    Near::No => held.push(u),
                    Near::Address => facts.push(u),
                    Near::Sum => crowd.push(u),
                }
            }
            if crowd.len() <= NEAR_MAX || !self.prover.whole_budget {
                facts.append(&mut crowd);
            }
            self.walk_buf = near;
            loop {
                // (Without them, at most `LAZY_CONFLICTS` conflicts: a question that needs
                // them for its proof, and has no counterexample the solver finds at once,
                // is asked with all of them as before, rather than searched through first.)
                let short = Some(cap.unwrap_or(LAZY_CONFLICTS).min(LAZY_CONFLICTS));
                let v = if held.is_empty() && crowd.is_empty() {
                    ask(self, &facts, cap)
                } else {
                    ask(self, &facts, short)
                };
                match v {
                    Verdict::Proved => break Verdict::Proved,
                    Verdict::Refuted(env) => {
                        let mut memo = FxHashMap::default();
                        let before = held.len() + crowd.len();
                        let mut i = 0;
                        while i < held.len() {
                            if self.lazy_holds(held[i], &env, &mut memo) {
                                i += 1;
                            } else {
                                let u = held.swap_remove(i);
                                self.lazy_needed.set(u);
                                facts.push(u);
                            }
                        }
                        if crowd.iter().any(|&u| !self.lazy_holds(u, &env, &mut memo)) {
                            facts.append(&mut crowd);
                        }
                        if held.len() + crowd.len() == before {
                            break Verdict::Refuted(env);
                        }
                    }
                    Verdict::Unknown if held.is_empty() && crowd.is_empty() => break Verdict::Unknown,
                    Verdict::Unknown => {
                        facts.append(&mut held);
                        facts.append(&mut crowd);
                    }
                }
            }
        };
        if what.is_some() {
            self.prof_exit();
        }
        v
    }

    /// Does the path condition (with the no-undefined-behaviour assumptions if needed) imply `goal`?
    #[track_caller]
    pub fn implied(&mut self, goal: T) -> bool {
        self.check(goal).is_ok()
    }

    /// `implied`, with the solver allowed only `BRIEF_CONFLICTS` conflicts: for a question
    /// whose "no" only costs a simpler form (two accesses that may overlap are read as a
    /// choice, which is right whether or not they do).  A question the range reasoning or a
    /// short search settles is answered as before; one the solver would have to work hard
    /// on (the store's address is a sum of values loaded through the same structure, the
    /// path's facts large) is left open, and the choice kept.
    pub(crate) fn implied_briefly(&mut self, goal: T) -> bool {
        // (Once the function's result relies on the compilers' model anyway: where ranges
        // show the goal with the model's conditions and not without them, the solver's short
        // try without them, which `check` makes first, is skipped.  Two structures of
        // unrelated types, the question asked again at every read of one after a store into
        // the other, each time with another path condition.  The answer is the one `check`
        // gives where that try fails, and the result says it relies on the model as it did.)
        if self.model_used && self.ub.iter().any(|u| self.model.contains(u)) {
            let model = self.model_copy();
            let mut all = self.pc_and_room();
            all.extend(self.ub.iter().filter(|u| !model.contains(u)));
            self.model_buf = model;
            let mut every = self.pc_and_room();
            every.extend_from_slice(&self.ub);
            if !self.prover.ranges_imply(&self.tm, &all, goal)
                && self.prover.ranges_imply(&self.tm, &every, goal)
                && self.model_consistent()
            {
                return true;
            }
        }
        // With many access conditions and the compiler's aliasing model,
        // even one conflict can take thousands of propagations. Leave
        // more of the budget for the actual comparison. An undecided
        // simplification just keeps both arms of the memory read.
        let brief = if self.model_used && self.ub.len() >= 64 {
            BRIEF_CONFLICTS / 4
        } else {
            BRIEF_CONFLICTS
        };
        let full = self.prover.budget;
        self.prover.budget = full.min(brief);
        let whole = std::mem::replace(&mut self.prover.whole_budget, true);
        let r = self.implied(goal);
        self.prover.budget = full;
        self.prover.whole_budget = whole;
        r
    }

    /// Prove `goal` on this path.  On failure returns a counterexample if one exists (None = solver gave up).
    #[track_caller]
    pub fn check(&mut self, goal: T) -> Result<(), Option<Box<Env>>> {
        if self.tm.is_true(goal) {
            return Ok(());
        }
        if !crate::workprof::enabled() {
            return self.check_inner(goal);
        }
        let at = std::panic::Location::caller();
        self.prof_enter(|| format!("q@{}:{}", at.file().trim_start_matches("src/"), at.line()));
        let p0 = self.prover.counters().3;
        let r = self.check_inner(goal);
        let spent = self.prover.counters().3 - p0;
        if spent > crate::workprof::big_query() {
            let g = self.tm.show(goal);
            eprintln!(
                "workprof: query at {}:{} took {} kprops ({:?}), {} path facts, {} ub; goal [{}] {}",
                at.file(),
                at.line(),
                spent / 1000,
                r.as_ref().map_err(|e| e.is_some()),
                self.pc.len(),
                self.ub.len(),
                g.len(),
                g.chars()
                    .take(if std::env::var_os("CVERIF_WORKPROF_FULL").is_some() {
                        usize::MAX
                    } else {
                        3000
                    })
                    .collect::<String>()
            );
            if std::env::var_os("CVERIF_WORKPROF_DAG").is_some() {
                eprint!("{}", crate::workprof::dag(&self.tm, goal));
            }
            if std::env::var_os("CVERIF_WORKPROF_FACTS").is_some() {
                for (k, &f) in self.pc.iter().chain(self.ub.iter()).enumerate() {
                    let t = self.tm.show(f);
                    eprintln!("   fact{k} [{}] {}", t.len(), t.chars().take(400).collect::<String>());
                }
            }
        }
        crate::workprof::exit_as(
            match &r {
                Ok(()) => " =proved",
                Err(Some(_)) => " =refuted",
                Err(None) => " =unknown",
            },
            self.tm.len() as u64,
            self.prover.counters().3,
        );
        r
    }

    fn check_inner(&mut self, goal: T) -> Result<(), Option<Box<Env>>> {
        if self.tm.is_true(goal) {
            return Ok(());
        }
        // (Nothing below changes `model`.)
        let model = self.model_copy();
        let r = self.check_with(goal, &model);
        self.model_buf = model;
        r
    }

    /// `model` as a table with the fast hasher, for the lookups of one question: each of
    /// them looks up every condition of `ub` in it, several times over, and `model`'s own
    /// hasher made that a noticeable part of the run.  (Give the table back to `model_buf`
    /// when done, for its memory.)
    fn model_copy(&mut self) -> FxHashSet<T> {
        let mut m = std::mem::take(&mut self.model_buf);
        m.clear();
        m.extend(self.model.iter().copied());
        m
    }

    /// `check_inner`, with `model` copied (`model_copy`).
    fn check_with(&mut self, goal: T, model: &FxHashSet<T>) -> Result<(), Option<Box<Env>>> {
        // The question with the choices the path's plain facts settle made (see
        // `settled_form`), asked with the facts that hold such choices made too.
        if let Some((g, pc, ub)) = self.settled_form(goal, model) {
            let old_pc = std::mem::replace(&mut self.pc, pc);
            let old_ub = std::mem::replace(&mut self.ub, ub);
            let r = self.check_settled(g, model);
            self.pc = old_pc;
            self.ub = old_ub;
            return r;
        }
        self.check_settled(goal, model)
    }

    /// Prove `a == b` by cases on tests shared by their choices. For each
    /// test `k` found by `shared_choice`, assume `k` and `!k` in turn.
    /// Simplify both sides with `Terms::resolve` and compare again until
    /// the terms match or the prover compares them. The cases cover every input, so
    /// equality in each is equality.  False when not proved so (`budget` questions at
    /// most): nothing is concluded, the caller asks the prover the whole question.
    ///
    /// Merged regions make values chains of choices on the same tests in both programs, one
    /// computing an operation inside each case where the other applies it to the chains
    /// (`x ^ y` of two choices on a `switch`'s value against a choice of the results): by
    /// cases on the tests, these are the same terms.
    pub(crate) fn prove_eq_by_cases(&mut self, a: T, b: T, budget: &mut usize, top: bool) -> bool {
        if a == b {
            return true;
        }
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        let k = self.shared_choice(b, a).or_else(|| self.shared_choice(a, b));
        let Some(k) = k else {
            // (Without a choice the two share, the question is the whole one: the caller's.)
            if top {
                return false;
            }
            let e = self.tm.eq(a, b);
            return self.check(e).is_ok();
        };
        for v in [true, false] {
            let lit = if v { k } else { self.tm.not(k) };
            let mut m1 = HashMap::new();
            let a2 = self.tm.resolve(a, k, v, &mut m1);
            let mut m2 = HashMap::new();
            let b2 = self.tm.resolve(b, k, v, &mut m2);
            if a2 == a && b2 == b {
                return false;
            }
            if self.pc.contains(&self.tm.not(lit)) {
                continue;
            }
            self.pc.push(lit);
            self.model_sat = None;
            let ok = self.prove_eq_by_cases(a2, b2, budget, false);
            self.pc.pop();
            self.model_sat = None;
            if !ok {
                return false;
            }
        }
        true
    }

    /// Prefer the nearest choice in `t` with the same condition as a choice
    /// in `other`. A short-circuit guard can be one test on the source side
    /// and two nested tests in the binary (#302). In that case split on
    /// a shared operand. Both outcomes still have to prove equal.
    fn shared_choice(&mut self, t: T, other: T) -> Option<T> {
        let mut conds: FxHashSet<T> = FxHashSet::default();
        let mut seen = FxHashSet::default();
        let mut stack = vec![other];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) || seen.len() > 20_000 {
                continue;
            }
            if let Node::Ite(c, ..) = *self.tm.node(x) {
                conds.insert(c);
            }
            stack.extend(Prover::children_of(self.tm.node(x)));
        }
        let mut seen = FxHashSet::default();
        let mut queue: std::collections::VecDeque<T> = [t].into();
        let mut part = None;
        while let Some(x) = queue.pop_front() {
            if !seen.insert(x) || seen.len() > 20_000 {
                continue;
            }
            if let Node::Ite(c, ..) = *self.tm.node(x) {
                if conds.contains(&c) {
                    return Some(c);
                }
                if part.is_none()
                    && let Node::Or(a, b) | Node::And(a, b) = *self.tm.node(c)
                {
                    // Terms::ite moves a negation into the order of its arms.
                    part = [a, b].into_iter().find_map(|x| {
                        let test = match *self.tm.node(x) {
                            Node::Not(k) => k,
                            _ => x,
                        };
                        conds.contains(&test).then_some(test)
                    });
                }
            }
            queue.extend(Prover::children_of(self.tm.node(x)));
        }
        part
    }

    /// Does `t` hold a choice (`Ite`)?  (A term too large to look through counts as one.)
    fn has_ite(&mut self, t: T) -> bool {
        if let Some(&b) = self.has_choice.get(&t) {
            return b;
        }
        let mut seen = std::mem::take(&mut self.walk_buf);
        seen.clear();
        let mut stack = vec![t];
        let mut found = false;
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if seen.len() > 4096 || matches!(self.tm.node(x), Node::Ite(..)) || self.has_choice.get(&x) == Some(&true) {
                found = true;
                break;
            }
            if self.has_choice.get(&x) == Some(&false) {
                continue;
            }
            stack.extend(Prover::children_of(self.tm.node(x)));
        }
        self.walk_buf = seen;
        self.has_choice.insert(t, found);
        found
    }

    /// The conditions of the choices `t` holds (at most a few hundred).
    fn ite_conds(&mut self, t: T) -> Vec<T> {
        if let Some(v) = self.choice_conds.get(&t) {
            return v.clone();
        }
        let mut conds = Vec::new();
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) || seen.len() > 20_000 || conds.len() >= 256 {
                continue;
            }
            let node = self.tm.node(x);
            if let Node::Ite(c, _, _) = *node {
                conds.push(c);
            }
            stack.extend(Prover::children_of(node));
        }
        conds.sort_unstable();
        conds.dedup();
        self.choice_conds.insert(t, conds.clone());
        conds
    }

    /// The question with every choice whose condition the path's plain facts settle made,
    /// and the path condition and the standard's conditions for defined behaviour with the
    /// same choices made in those of them that hold choices; None where nothing is settled.
    ///
    /// A choice is often built before what settles it is known: a read through a pointer
    /// taken after a local's address was given away may land in the local (a choice on
    /// `p - &local <u 8`), and the source gives the local's address a value of its own only
    /// later, where the binary shows where it keeps it (`SP0 - &local == 0x20`); from then
    /// on the range reasoning sees that `p`, an input that lies outside the stack, misses it.
    /// The choice, left in every term built from the read, made each later question about
    /// those terms a long search over cases that cannot happen.
    ///
    /// Sound: the *plain* facts are the conditions of the path condition and the standard's
    /// conditions (not the compilers' model) that hold no choice, and only they are used to
    /// settle conditions, by the range reasoning (`ranges::implies`, exact: "proved" means
    /// they imply the condition).  A settled condition has its value wherever the plain facts
    /// hold, so replacing it by that constant (also inside the address of a load: a load at
    /// an address of the same value reads the same bytes) gives a term of the same value
    /// there.  The plain facts themselves are kept as they are, so each other fact keeps its
    /// value wherever all the facts hold, and the facts as rewritten hold for exactly the
    /// inputs for which they held before; the question has the same answer, and a
    /// counterexample to one is a counterexample to the other.  The compilers' model is
    /// neither used nor rewritten: whether a result needed it is told as before.  Where the
    /// standard's conditions are dropped (`check_plain`), the path condition as rewritten
    /// follows from the path condition and those conditions, so what follows from it
    /// follows from them too.
    fn settled_form(&mut self, goal: T, model: &FxHashSet<T>) -> Option<(T, Vec<T>, Vec<T>)> {
        let mut targets: Vec<T> = Vec::new();
        if self.has_ite(goal) {
            targets.push(goal);
        }
        let mut facts: Vec<T> = Vec::with_capacity(self.pc.len() + self.ub.len());
        facts.extend_from_slice(&self.pc);
        // (Not a store's missing a read-only object (`lazy_plain`): such a condition holds
        // no choice to settle, and the choices are settled under fewer facts.)
        facts.extend((self.ub.iter()).filter(|&&u| !self.lazy_plain.has(u) && !model.contains(&u)));
        let mut plain: Vec<T> = Vec::with_capacity(facts.len());
        for f in facts {
            if self.has_ite(f) {
                targets.push(f);
            } else {
                plain.push(f);
            }
        }
        if targets.is_empty() || plain.is_empty() {
            return None;
        }
        // (What more facts imply, fewer implied: a condition settled under facts that
        // the plain facts now begin with stays settled; the others are looked at again.)
        if plain != self.settled_for {
            if plain.starts_with(&self.settled_for) {
                // (Copied out rather than thinned in place: a table thinned again and again
                // fills with the marks of removed entries, and then rehashes at every few
                // insertions.)
                self.settled = std::mem::take(&mut self.settled)
                    .into_iter()
                    .filter(|(_, v)| v.is_some())
                    .collect();
            } else {
                self.settled.clear();
            }
            self.settled_for = plain.clone();
        }
        let mut conds: Vec<T> = Vec::new();
        for &t in &targets {
            conds.extend(self.ite_conds(t));
        }
        conds.sort_unstable();
        conds.dedup();
        let mut map: FxHashMap<T, T> = FxHashMap::default();
        for c in conds {
            let v = match self.settled.get(&c) {
                Some(&v) => v,
                None => {
                    let nc = self.tm.not(c);
                    let v = if self.prover.ranges_imply(&self.tm, &plain, c) {
                        Some(true)
                    } else if self.prover.ranges_imply(&self.tm, &plain, nc) {
                        Some(false)
                    } else {
                        None
                    };
                    self.settled.insert(c, v);
                    v
                }
            };
            if let Some(b) = v {
                let k = self.tm.boolean(b);
                map.insert(c, k);
            }
        }
        if map.is_empty() {
            return None;
        }
        let mut memo = FxHashMap::default();
        let mut rewrite = |ctx: &mut Ctx, f: T| -> T {
            if model.contains(&f) || ctx.has_choice.get(&f) != Some(&true) {
                f
            } else {
                ctx.tm.subst_deep_with(f, &map, &mut memo)
            }
        };
        let g = rewrite(self, goal);
        let pc: Vec<T> = (0..self.pc.len()).map(|i| rewrite(self, self.pc[i])).collect();
        let ub: Vec<T> = (0..self.ub.len())
            .map(|i| {
                let (u, r) = (self.ub[i], rewrite(self, self.ub[i]));
                // (Rewritten, a condition asked without until needed stays so: see `lazy`.)
                if r != u && self.lazy_bits.has(u) {
                    self.mark_lazy(r, None);
                }
                r
            })
            .collect();
        Some((g, pc, ub))
    }

    fn check_settled(&mut self, goal: T, model: &FxHashSet<T>) -> Result<(), Option<Box<Env>>> {
        let goal = self.decide(goal);
        if self.tm.is_true(goal) {
            return Ok(());
        }
        // The goal as the path condition makes it (see `under_path_facts`): often true as
        // it stands, and otherwise the question the solver is asked, since a table read at
        // `base` is, where the path says `base == 10`, the read the other side made at 10.
        let goal = self.under_path_facts(goal);
        if self.tm.is_true(goal) {
            return Ok(());
        }
        let (equal, long) = self.equal_form(goal, model);
        if self.tm.is_true(equal) {
            return Ok(());
        }
        // The goal with those equalities put in is the question asked where an equality of a
        // longer sum was used and it is the smaller term: an object's address the source
        // names, put as the binary's frame gives it, makes the two sides' reads through it
        // one read.  (Not for the other equalities: the solver is better asked about the
        // terms it met while the path was explored, as in `under_path_facts`.)  Sound: the
        // two have the same value wherever the path condition and the conditions for defined
        // behaviour outside the compilers' model hold (`equal_form`), and every question
        // below assumes all of those, so a proof of one is a proof of the other and a
        // counterexample to one is a counterexample to the other.  Only `check_plain`, which
        // drops the conditions for defined behaviour, is asked about the goal as it was.
        let plain = goal;
        let goal = if long && self.nodes(equal) < self.nodes(goal) {
            equal
        } else {
            goal
        };
        // (A sample's input, where it takes the path, satisfies the assumptions and not the
        // goal, is a counterexample without the solver.)
        if self.sample_model.is_some() && self.model_value(goal) == Some(false) {
            let (env, _) = self.sample_model.as_ref().expect("checked by model_value");
            let mut memo = FxHashMap::default();
            if self.ub.iter().all(|&u| self.tm.eval_in(u, env, &mut memo) == 1) {
                return Err(Some(env.clone()));
            }
        }
        // (Not first without the assumptions: most questions are answered "no", and a
        // counterexample that ignores them answers nothing.  Only the compilers' model is
        // kept apart, because its use is reported.)
        if self.ub.is_empty() {
            return match self.prover.prove(&mut self.tm, &self.pc, goal) {
                Verdict::Proved => Ok(()),
                Verdict::Refuted(env) => Err(Some(env)),
                Verdict::Unknown => Err(None),
            };
        }
        let mut all = self.pc_and_room();
        let has_model = self.ub.iter().any(|u| model.contains(u));
        if !has_model {
            all.extend_from_slice(&self.ub);
            return match self.prove_lazily(None, &all, goal, None) {
                Verdict::Proved => Ok(()),
                Verdict::Refuted(env) => Err(Some(env)),
                Verdict::Unknown => self.check_plain(plain),
            };
        }
        // First what the standard itself guarantees, then the compiler's model as well.
        all.extend(self.ub.iter().filter(|u| !model.contains(u)));
        // Where ranges of linear terms show the goal with the model's conditions but not
        // without them (typically: two accesses of different types do not overlap), the
        // standard's conditions alone are only given a short try before the model is used.
        // (Same answers as below, except that the model may be relied on where the
        // standard's conditions would have needed a long search to suffice.)
        let mut every = self.pc_and_room();
        every.extend_from_slice(&self.ub);
        if !self.prover.ranges_imply(&self.tm, &all, goal) && self.prover.ranges_imply(&self.tm, &every, goal) {
            let strict = self.prove_lazily(None, &all, goal, Some(MODEL_SHORT_TRY));
            if matches!(strict, Verdict::Proved) {
                return Ok(());
            }
            if self.model_consistent() {
                self.model_used = true;
                return Ok(());
            }
            return match strict {
                Verdict::Refuted(env) => Err(Some(env)),
                _ => self.check_plain(plain),
            };
        }
        let strict = match self.prove_lazily(None, &all, goal, None) {
            Verdict::Proved => return Ok(()),
            Verdict::Refuted(env) => Err(Some(env)),
            Verdict::Unknown => match self.check_plain(plain) {
                Ok(()) => return Ok(()),
                e => e,
            },
        };
        if !self.model_consistent() {
            return strict;
        }
        let mut all = self.pc_and_room();
        all.extend_from_slice(&self.ub);
        match self.prove_lazily(None, &all, goal, None) {
            Verdict::Proved => {
                self.model_used = true;
                Ok(())
            }
            Verdict::Refuted(env) => Err(Some(env)),
            Verdict::Unknown => Err(None),
        }
    }

    /// The goal with what the path condition says outright put in: a one-bit term the path
    /// asserts or denies is that constant, and a term it equates with a constant is that
    /// constant.  The result is equivalent to the goal on this path (anything that satisfies
    /// the path condition gives both the same value), and may be far easier: a compiler that
    /// tests a sign with a shift and masks with the result leaves `x & ~sext(y[31])` where
    /// the source, on the path where `y >= 0`, has `x`; no solver should have to compare two
    /// dividers to see that.
    ///
    /// (With whole values put in, the solver meets terms it has not seen while the path was
    /// explored, and takes longer over them: they are used where they settle the goal or
    /// fold a read of memory, see below.)
    fn under_path_facts(&mut self, goal: T) -> T {
        if self.pc.is_empty() {
            return goal;
        }
        let mut facts: FxHashMap<T, T> = FxHashMap::with_capacity_and_hasher(self.pc.len(), Default::default());
        let mut wide: FxHashMap<T, T> = FxHashMap::default();
        for i in 0..self.pc.len() {
            let h = self.pc[i];
            if self.tm.width(h) != 1 || self.tm.as_const(h).is_some() {
                continue;
            }
            let (t, v) = match *self.tm.node(h) {
                crate::term::Node::Not(t) => (t, 0),
                _ => (h, 1),
            };
            if let crate::term::Node::Eq(a, b) = *self.tm.node(h) {
                if self.tm.as_const(b).is_some() && self.tm.as_const(a).is_none() {
                    wide.insert(a, b);
                } else if self.tm.as_const(a).is_some() && self.tm.as_const(b).is_none() {
                    wide.insert(b, a);
                }
            }
            let k = self.tm.konst(1, v);
            facts.insert(t, k);
        }
        if facts.is_empty() {
            return goal;
        }
        let mut memo = std::mem::take(&mut self.memo_buf);
        memo.clear();
        let bits = self.tm.subst_with(goal, &facts, &mut memo);
        if wide.is_empty() || self.tm.is_true(bits) {
            self.memo_buf = memo;
            return bits;
        }
        // Whole values are put in where that settles the goal, or folds a read of memory
        // (the table read at `base`).  Elsewhere the solver is better asked about the terms
        // it met while the path was explored: the same question about fresh ones cost
        // twice the work on functions with long paths.
        facts.extend(wide);
        memo.clear();
        let all = self.tm.subst_with(goal, &facts, &mut memo);
        self.memo_buf = memo;
        if self.tm.is_true(all) || self.loads(all) < self.loads(bits) {
            all
        } else {
            bits
        }
    }

    /// The goal with what the assumed conditions say outright put in (often `true`).
    /// That is: a one-bit term they assert or deny (also as a part of a conjunction, or of a
    /// denied disjunction) is that constant, a term they equate with a constant is that
    /// constant, and a term they equate with another one is replaced by it.  (The library's
    /// `memcpy` returns its destination: the source has `p` where the binary has what the call
    /// returned, and the conditions say `ret:memcpy - p == 0`; no solver should have to
    /// compare two copies of a large term that differ in that symbol alone.  Nor should it
    /// have to see that a choice the conditions settle is settled.)
    ///
    /// Sound: the conditions used are the path condition and the conditions for defined
    /// behaviour outside the compilers' model, all of which every proof of the goal assumes
    /// (only `check_plain` drops some, and it is not reached from here).  Each replacement is
    /// of a term by one equal to it wherever those conditions hold (loads included: a load
    /// at an equal address reads the same bytes), so the result has the value of the goal
    /// there.  An equality `x - y == c` replaces the newer of the two terms (`x`, say: the
    /// higher index) by `y + c` when that is a symbol or a load (a larger term is better
    /// left to be simplified through its parts); a term is newer than everything it is made
    /// of, so `y` does not contain `x`.  Likewise an equality of a longer sum `x + rest == c`
    /// replaces a symbol or load `x` taken once (or negated) that no other term of the sum
    /// contains by `c - rest` (`rest - c`): an object's address in the source, `&buf`, where
    /// the conditions say `SP0 - &buf - 8*n == 0x30`, is the binary's `SP0 - 8*n - 0x30`.  The
    /// replacements are applied at most a few times.
    /// (With whether an equality of a longer sum was used.)
    ///
    /// (What the conditions give is read from them once for a list of conditions, and kept
    /// as the replacements in the order they were found, `EqMemo`: a path asks many
    /// questions under the same conditions.  Put back in that order, each only where no
    /// earlier one has its term, they make the same table; the replacement of a longer sum's
    /// term is made again, where the goal has the term, as it was made the first time.)
    fn equal_form(&mut self, goal: T, model: &FxHashSet<T>) -> (T, bool) {
        let mut map = std::mem::take(&mut self.eq_buf);
        map.clear();
        let mut long = false;
        // (A store's missing a read-only object (`lazy_plain`) is no equality.)
        let used = |ctx: &Ctx, u: T| !ctx.lazy_plain.has(u) && !model.contains(&u);
        let known = {
            let m = &self.eq_memo;
            m.valid
                && m.pc == self.pc
                && m.ub
                    .iter()
                    .copied()
                    .eq(self.ub.iter().copied().filter(|&u| used(self, u)))
        };
        if known {
            let entries = std::mem::take(&mut self.eq_memo.entries);
            for e in &entries {
                match e {
                    EqEntry::Put(from, to) => {
                        map.entry(*from).or_insert(*to);
                    }
                    EqEntry::Long { x, w, ts, k } => {
                        if !self.mentions(goal, *x) {
                            continue;
                        }
                        long = true;
                        let to = self.tm.mk_sum(*w, ts.clone(), *k);
                        map.entry(*x).or_insert(to);
                    }
                }
            }
            self.eq_memo.entries = entries;
            return self.equal_form_put(goal, map, long);
        }
        let mut entries: Vec<EqEntry> = Vec::new();
        let mut stack: Vec<(T, bool)> = Vec::with_capacity(self.pc.len() + self.ub.len());
        stack.extend(self.pc.iter().map(|&h| (h, true)));
        let ub: Vec<T> = self.ub.iter().copied().filter(|&u| used(self, u)).collect();
        stack.extend(ub.iter().map(|&h| (h, true)));
        let mut steps = 0;
        while let Some((h, val)) = stack.pop() {
            steps += 1;
            if steps > 100_000 || self.tm.width(h) != 1 || self.tm.as_const(h).is_some() {
                continue;
            }
            match *self.tm.node(h) {
                Node::Not(x) => {
                    stack.push((x, !val));
                    continue;
                }
                Node::And(a, b) if val => {
                    stack.extend([(a, true), (b, true)]);
                    continue;
                }
                Node::Or(a, b) if !val => {
                    stack.extend([(a, false), (b, false)]);
                    continue;
                }
                _ => {}
            }
            let k = self.tm.konst(1, val as u64);
            map.entry(h).or_insert(k);
            entries.push(EqEntry::Put(h, k));
            if !val {
                continue;
            }
            let Node::Eq(a, b) = *self.tm.node(h) else { continue };
            if let Some(c) = self.tm.as_const(b) {
                map.entry(a).or_insert(b);
                entries.push(EqEntry::Put(a, b));
                // x - y + k == c
                let Node::Sum(ts, k) = self.tm.node(a) else { continue };
                let m = crate::term::mask(self.tm.width(a));
                if ts.len() > 2 {
                    // x + Σ ci*ti + k == c, with x a symbol or a load taken once or negated
                    // that none of the other terms contains: x == (c - k) - Σ ci*ti (times -1
                    // for -x), a replacement that does not contain x.  (The newest such x.)
                    let (ts, k) = (ts.to_vec(), *k);
                    let Some(&(x, cx)) = ts.iter().rev().find(|&&(x, cx)| {
                        (cx == 1 || cx == m)
                            && self.is_leaf(x)
                            && ts.iter().all(|&(t, _)| t == x || !self.mentions(t, x))
                    }) else {
                        continue;
                    };
                    let w = self.tm.width(a);
                    let rest: Vec<(T, u64)> = ts.iter().copied().filter(|&(t, _)| t != x).collect();
                    let neg: Vec<(T, u64)> = rest.iter().map(|&(t, ct)| (t, ct.wrapping_neg() & m)).collect();
                    let d = c.wrapping_sub(k) & m;
                    // x == d - rest; -x == d - rest gives x == rest - d.
                    let (ts, k) = if cx == 1 {
                        (neg, d)
                    } else {
                        (rest, d.wrapping_neg() & m)
                    };
                    entries.push(EqEntry::Long {
                        x,
                        w,
                        ts: ts.clone(),
                        k,
                    });
                    // (Only for a goal that has x: the replacement is a new term.)
                    if !self.mentions(goal, x) {
                        continue;
                    }
                    long = true;
                    let to = self.tm.mk_sum(w, ts, k);
                    map.entry(x).or_insert(to);
                    continue;
                }
                if ts.len() != 2 {
                    continue;
                }
                let ((p, cp), (q, cq)) = (ts[0], ts[1]);
                let (x, y) = if cp == 1 && cq == m {
                    (p, q)
                } else if cq == 1 && cp == m {
                    (q, p)
                } else {
                    continue;
                };
                let d = c.wrapping_sub(*k) & m;
                // x == y + d: replace the newer by the older, if it is a symbol or a load.
                let (from, to) = if x > y {
                    (x, self.tm.add_const(y, d))
                } else {
                    (y, self.tm.add_const(x, d.wrapping_neg() & m))
                };
                if self.is_leaf(from) {
                    map.entry(from).or_insert(to);
                    entries.push(EqEntry::Put(from, to));
                }
            } else if self.tm.as_const(a).is_some() {
                map.entry(b).or_insert(a);
                entries.push(EqEntry::Put(b, a));
            } else {
                let (from, to) = if a > b { (a, b) } else { (b, a) };
                if self.is_leaf(from) {
                    map.entry(from).or_insert(to);
                    entries.push(EqEntry::Put(from, to));
                }
            }
        }
        self.eq_memo = EqMemo {
            valid: true,
            pc: self.pc.clone(),
            ub,
            entries,
        };
        self.equal_form_put(goal, map, long)
    }

    /// The rest of `equal_form`: the goal with the replacements of `map` put in.
    fn equal_form_put(&mut self, goal: T, map: FxHashMap<T, T>, long: bool) -> (T, bool) {
        if map.is_empty() {
            self.eq_buf = map;
            return (goal, false);
        }
        let mut g = goal;
        let mut memo = std::mem::take(&mut self.memo_buf);
        for _ in 0..4 {
            memo.clear();
            let n = self.tm.subst_deep_with(g, &map, &mut memo);
            if n == g {
                break;
            }
            g = n;
            if self.tm.is_true(g) {
                break;
            }
        }
        self.memo_buf = memo;
        self.eq_buf = map;
        (g, long && g != goal)
    }

    /// A symbol or a read of memory: a term replaced as a whole (see `equal_form`)
    /// rather than one whose parts may be.
    fn is_leaf(&self, t: T) -> bool {
        matches!(self.tm.node(t), Node::Sym(_) | Node::Load(..))
    }

    /// Does the goal become true once what the assumed conditions say outright is put in
    /// (`equal_form`)?
    #[cfg(test)]
    fn under_equalities(&mut self, goal: T) -> bool {
        let model = self.model_copy();
        let (g, _) = self.equal_form(goal, &model);
        self.model_buf = model;
        self.tm.is_true(g)
    }

    /// Number of distinct subterms of a term (up to a few thousand).
    fn nodes(&mut self, t: T) -> usize {
        let mut seen = std::mem::take(&mut self.walk_buf);
        seen.clear();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if seen.len() > 4096 || !seen.insert(x) {
                continue;
            }
            Prover::push_children(self.tm.node(x), &mut stack);
        }
        let n = seen.len();
        self.walk_buf = seen;
        n
    }

    /// Number of distinct reads of memory in a term (up to a few thousand nodes).
    fn loads(&mut self, t: T) -> usize {
        let mut seen = std::mem::take(&mut self.walk_buf);
        seen.clear();
        let mut stack = vec![t];
        let mut n = 0;
        while let Some(x) = stack.pop() {
            if !seen.insert(x) || seen.len() > 4096 {
                continue;
            }
            let node = self.tm.node(x);
            if matches!(node, crate::term::Node::Load(..)) {
                n += 1;
            }
            Prover::push_children(node, &mut stack);
        }
        self.walk_buf = seen;
        n
    }

    /// The solver gave up with the assumptions: they can be in its way, and what follows from
    /// the path alone follows with them.  (A counterexample found here would ignore them.)
    fn check_plain(&mut self, goal: T) -> Result<(), Option<Box<Env>>> {
        match self.prover.prove(&mut self.tm, &self.pc, goal) {
            Verdict::Proved => Ok(()),
            _ => Err(None),
        }
    }

    /// The model conditions are only used on a path they do not contradict: where the source
    /// certainly accesses one object with two types, compilers see it too, and assuming the
    /// opposite would prove anything.
    fn model_consistent(&mut self) -> bool {
        let sum =
            (self.pc.iter().chain(&self.ub)).fold(0u64, |h, &t| h.wrapping_mul(0x100_0000_01b3).wrapping_add(t as u64));
        let key = (self.pc.len(), self.ub.len(), sum);
        if let Some((a, b, c, ok)) = self.model_sat
            && (a, b, c) == key
        {
            return ok;
        }
        let mut all = self.pc_and_room();
        all.extend_from_slice(&self.ub);
        let f = self.tm.fals();
        let ok = matches!(
            self.prove_lazily(Some("model_consistent"), &all, f, None),
            Verdict::Refuted(_)
        );
        self.model_sat = Some((key.0, key.1, key.2, ok));
        ok
    }

    /// Record a condition that holds in the compiler's model of the language (see `model`).
    pub fn assume_model(&mut self, cond: T) -> R<()> {
        self.model_unbacked = true;
        self.assume_model_backed(cond)
    }

    /// `assume_model` for a condition of code known to have been built with GCC's strict
    /// aliasing (see `c::GccFacts::aliasing`), where the model is GCC's own rule.
    pub(crate) fn assume_model_backed(&mut self, cond: T) -> R<()> {
        if self.tm.is_true(cond) || self.tm.is_false(cond) {
            // Certain overlap is not undefined by this rule: it is simply not assumed away.
            return Ok(());
        }
        if !self.ub.contains(&cond) {
            self.ub.push(cond);
            self.model.insert(cond);
        }
        Ok(())
    }

    /// What the path says about a condition, without deciding it.
    #[track_caller]
    pub fn probe(&mut self, cond: T) -> Open {
        if let Some(c) = self.tm.as_const(cond) {
            return Open::Known(c == 1);
        }
        let n = self.tm.not(cond);
        if self.pc.contains(&cond) {
            return Open::Known(true);
        }
        if self.pc.contains(&n) {
            return Open::Known(false);
        }
        if self.dead_garbage && self.mentions_garbage(cond) {
            return Open::Unsure;
        }
        match self.check(cond) {
            Ok(()) => return Open::Known(true),
            Err(None) => return Open::Unsure,
            Err(Some(_)) => {}
        }
        match self.check(n) {
            Ok(()) => Open::Known(false),
            Err(None) => Open::Unsure,
            Err(Some(_)) => Open::Both,
        }
    }

    /// Start executing an arm of a region to be merged, under the condition `g`.
    pub fn arm_begin(&mut self, g: T) -> ArmMark {
        let mark = ArmMark {
            pc: self.pc.len(),
            ub: self.ub.len(),
            arms: self.arms.len(),
        };
        self.pc.push(g);
        self.guards.push(g);
        self.no_fork += 1;
        mark
    }

    /// Leave the arm: the path condition is what it was, and the conditions for defined
    /// behaviour the arm added are handed back (with whether each is a model condition)
    /// to be kept, guarded, if the region is merged.
    pub fn arm_end(&mut self, mark: &ArmMark) -> Vec<(T, bool)> {
        self.pc.truncate(mark.pc);
        self.guards.pop();
        self.no_fork -= 1;
        self.model_sat = None;
        let added = self.ub.split_off(mark.ub);
        added
            .into_iter()
            .map(|u| {
                let model = self.model.contains(&u) && !self.ub.contains(&u);
                if model {
                    self.model.remove(&u);
                }
                (u, model)
            })
            .collect()
    }

    /// Forget what the arms executed since `mark` covered: the region is not merged.
    pub fn arm_discard(&mut self, mark: &ArmMark) {
        self.arms.truncate(mark.arms);
        self.merges.1 += 1;
    }

    /// A region was merged.
    pub fn merge_done(&mut self) {
        self.merges.0 += 1;
    }

    /// The source is defined on the arm taken under `g` only if `conds` hold.
    pub fn arm_commit(&mut self, g: T, conds: Vec<(T, bool)>) {
        let ng = self.tm.not(g);
        for (u, model) in conds {
            let c = self.tm.or(ng, u);
            if self.tm.is_true(c) || self.ub.contains(&c) {
                continue;
            }
            self.ub.push(c);
            // (Guarded, a condition asked without until needed stays so: see `lazy`.)
            if self.lazy_bits.has(u) {
                self.mark_lazy(c, None);
            }
            if model {
                self.model.insert(c);
            }
            if self.apart.contains(&u) {
                self.apart.push(c);
            }
        }
        self.model_sat = None;
    }

    /// The address `t` free of choices made by merged regions: which object an access
    /// touches is read off the address, so the path is split there after all, on the
    /// condition of the region (or the condition is already settled, and the choice goes).
    pub fn settle(&mut self, mut t: T) -> R<T> {
        if self.merge_conds.is_empty() {
            return Ok(t);
        }
        while let Some(c) = self.merged_choice(t) {
            let d = self.branch(c)?;
            let r = self.tm.resolve_in(t, c, d, &mut FxHashMap::default());
            if r == t {
                // (A choice where `resolve` does not look: left as it is.)
                break;
            }
            t = r;
        }
        Ok(t)
    }

    /// `goal` with the choices of merged regions resolved whose condition the path has
    /// decided since (by a later branch on it, or because one side turned out undefined):
    /// the same under what the path assumes, and without the side that is not taken.
    fn decide(&mut self, goal: T) -> T {
        if self.merge_conds.is_empty() {
            return goal;
        }
        // (A store's missing a read-only object (`lazy_plain`) decides no condition.)
        let mut stack: Vec<T> = (self.pc.iter().chain(self.ub.iter()))
            .copied()
            .filter(|&u| !self.lazy_plain.has(u))
            .collect();
        let mut decided = Vec::new();
        let mut steps = 0;
        while let Some(x) = stack.pop() {
            steps += 1;
            if steps > 4096 {
                break;
            }
            if self.merge_conds.contains(&x) {
                decided.push(x);
            } else if let Node::And(a, b) = *self.tm.node(x) {
                stack.extend([a, b]);
            } else if let Node::Not(o) = *self.tm.node(x)
                && let Node::Or(a, b) = *self.tm.node(o)
            {
                let (na, nb) = (self.tm.not(a), self.tm.not(b));
                stack.extend([na, nb]);
            }
        }
        let mut goal = goal;
        for c in decided {
            let (c, v) = match *self.tm.node(c) {
                Node::Not(a) => (a, false),
                _ => (c, true),
            };
            goal = self.tm.resolve_in(goal, c, v, &mut FxHashMap::default());
        }
        goal
    }

    /// The condition of a merged region that a choice inside `t` is made on.
    fn merged_choice(&self, t: T) -> Option<T> {
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) || seen.len() > 4096 {
                continue;
            }
            let n = self.tm.node(x);
            if let Node::Ite(c, ..) = n {
                // The condition itself, or a combination of conditions.
                let mut inner = vec![*c];
                let mut steps = 0;
                while let Some(y) = inner.pop() {
                    if self.merge_conds.contains(&y) {
                        return Some(y);
                    }
                    steps += 1;
                    if steps < 16
                        && let Node::Not(a) | Node::And(a, _) | Node::Or(a, _) = self.tm.node(y)
                    {
                        inner.push(*a);
                        if let Node::And(_, b) | Node::Or(_, b) = self.tm.node(y) {
                            inner.push(*b);
                        }
                    }
                }
            }
            if matches!(n, Node::Load(..)) {
                // (What a load yields does not depend on how its address is written.)
                continue;
            }
            Prover::push_children(n, &mut stack);
        }
        None
    }

    /// Debugging aid (`CVERIF_DEBUG_MERGE=1`): say what became of a region.
    pub fn merge_note(&self, what: impl FnOnce() -> String) {
        thread_local! {
            static ON: bool = std::env::var_os("CVERIF_DEBUG_MERGE").is_some();
        }
        if ON.with(|x| *x) {
            eprintln!("merge[{}]: {}", self.no_fork, what());
        }
    }

    /// The condition under which the code being executed runs: all enclosing arms.
    pub fn guard(&mut self) -> T {
        let mut g = self.tm.tru();
        for i in 0..self.guards.len() {
            g = self.tm.and(g, self.guards[i]);
        }
        g
    }

    /// The arms merged on this path that some input of the path takes, now that the path is
    /// complete: what a later condition for defined behaviour excludes is not covered.
    pub fn feasible_arms(&mut self) -> Vec<Arm> {
        let mut left = std::mem::take(&mut self.arms);
        let mut out = Vec::new();
        if left.is_empty() {
            return out;
        }
        // One input of the path shows many arms at once: all those it takes.
        let never = self.tm.fals();
        let mut witness = match self.check(never) {
            Err(w) => w,
            // No input takes the path at all.
            Ok(()) => return out,
        };
        while !left.is_empty() {
            if let Some(env) = witness.take() {
                let mut memo = FxHashMap::default();
                let (taken, rest): (Vec<Arm>, Vec<Arm>) = left
                    .into_iter()
                    .partition(|a| self.tm.eval_in(a.guard, &env, &mut memo) == 1);
                out.extend(taken);
                left = rest;
            }
            let Some(a) = left.pop() else { break };
            let n = self.tm.not(a.guard);
            match self.check(n) {
                Ok(()) => {}
                // A symbolic table read has no branch of its own. Require
                // a witness before counting an individual entry.
                Err(None) if a.table_entry => {}
                Err(w) => {
                    // (Taken by some input, or the prover cannot say: counted, as a
                    // branch it cannot decide is followed.)
                    witness = w;
                    out.push(a);
                }
            }
        }
        out
    }

    /// The value of `cond` for the input of the sample (`sample_model`), once that input is
    /// known to take the path so far (a model of the path condition is found again when a
    /// condition added since does not hold for it).  None when not sampling, or when no such
    /// input is found.
    fn model_value(&mut self, cond: T) -> Option<bool> {
        let (model, upto) = self.sample_model.as_mut()?;
        if *upto > self.pc.len() {
            *upto = 0;
        }
        let mut memo = FxHashMap::default();
        let holds = self.pc[*upto..]
            .iter()
            .all(|&c| self.tm.eval_in(c, model, &mut memo) == 1);
        if !holds {
            let never = self.tm.fals();
            let pc = self.pc.clone();
            match self.prove_in("model_value", &pc, never) {
                crate::bv::Verdict::Refuted(env) => {
                    let mut memo = FxHashMap::default();
                    // (a model the terms' own evaluation does not agree with is no use)
                    if !pc.iter().all(|&c| self.tm.eval_in(c, &env, &mut memo) == 1) {
                        self.sample_model = None;
                        return None;
                    }
                    self.sample_model = Some((env, pc.len()));
                }
                _ => {
                    self.sample_model = None;
                    return None;
                }
            }
        } else {
            *upto = self.pc.len();
        }
        let (model, _) = self.sample_model.as_ref()?;
        Some(self.tm.eval_in(cond, model, &mut FxHashMap::default()) == 1)
    }

    /// Whether a term multiplies or divides values that are not constants (a question about it
    /// costs the prover a multiplier circuit), or is too large to tell.
    fn arithmetic(&self, t: T) -> bool {
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if seen.len() > 4096 {
                return true;
            }
            let node = self.tm.node(x);
            match node {
                Node::Mul(a, b) | Node::UDiv(a, b) | Node::SDiv(a, b)
                    if self.tm.as_const(*a).is_none() && self.tm.as_const(*b).is_none() =>
                {
                    return true;
                }
                Node::Fp(..) | Node::Fma(..) => return true,
                _ => {}
            }
            crate::bv::Prover::push_children(node, &mut stack);
        }
        false
    }

    /// Decide a branch condition, forking the path if it is not determined.
    #[track_caller]
    pub fn branch(&mut self, cond: T) -> R<bool> {
        if let Some(o) = &mut self.observed {
            o.push(cond);
        }
        if !crate::workprof::enabled() {
            return self.branch_inner(cond);
        }
        let at = std::panic::Location::caller();
        self.prof_enter(|| format!("branch@{}:{}", at.file().trim_start_matches("src/"), at.line()));
        let r = self.branch_inner(cond);
        self.prof_exit();
        r
    }

    fn branch_inner(&mut self, cond: T) -> R<bool> {
        let kind = std::mem::take(&mut self.fork_kind);
        let free = std::mem::take(&mut self.next_uncounted);
        let why = self.fork_why.take();
        let steer = self.steer.take();
        if let Some(c) = self.tm.as_const(cond) {
            return Ok(c == 1);
        }
        self.check_deadline()?;
        // If the path already knows x < end, x + 1 cannot
        // overflow and is at most end. Testing it for inequality
        // makes the exact value available on loop exit in the
        // induction step. On paths from the function entry, keep
        // the comparison for later iterations and join discovery.
        let cond = if self.order_scope != 0
            && let Node::Ult(a, b) = *self.tm.node(cond)
            && self.tm.width(a) == 32
            && matches!(self.tm.node(a), Node::Sum(..))
            && self.pc.iter().any(|&lit| {
                matches!(
                    *self.tm.node(lit),
                    Node::Ult(x, y) if y == b && self.tm.const_diff_by_forms(a, x) == Ok(Some(1))
                )
            }) {
            self.tm.ne(a, b)
        } else {
            cond
        };
        let n = self.tm.not(cond);
        if self.pc.contains(&cond) {
            return Ok(true);
        }
        if self.pc.contains(&n) {
            return Ok(false);
        }
        if self.dead_garbage && self.mentions_garbage(cond) {
            self.dead_hit = true;
            return Err(Stop::Halt);
        }
        if self.no_fork == 0
            && let Some(v) = self.model_value(cond)
        {
            let pick = if self.pos < self.decisions.len() {
                steer
                    .filter(|_| self.pos >= self.steer_from)
                    .unwrap_or(self.decisions[self.pos])
            } else {
                if !free && self.decisions.len().saturating_sub(self.uncounted) >= self.limits.max_depth {
                    return Err(Stop::Truncated(DEPTH_LIMIT.into()));
                }
                match steer.filter(|_| self.pos >= self.steer_from) {
                    Some(s) => s,
                    None if self.follow_model => {
                        self.free.push(self.pos);
                        v
                    }
                    None => true,
                }
            };
            let d = if pick == v {
                pick
            } else {
                // Can the path go the other way?  A counterexample to its not going there is
                // an input that does.
                let other = if pick { n } else { cond };
                let found = if self.follow_model {
                    // (Looking for a path only: an input of the path condition and of those
                    // no-undefined-behaviour assumptions that do not multiply or divide, kept
                    // if the others hold for it too.  Those are as costly to the prover as
                    // their products, and most inputs satisfy them.)
                    let mut cheap = self.pc_and_room();
                    cheap.extend(self.ub.iter().copied().filter(|&u| !self.arithmetic(u)));
                    match self.prove_lazily(Some("follow_model"), &cheap, other, None) {
                        Verdict::Refuted(env) => {
                            let mut memo = HashMap::new();
                            let ok = (self.pc.iter().chain(&self.ub)).all(|&c| self.tm.eval(c, &env, &mut memo) == 1)
                                && self.tm.eval(other, &env, &mut memo) == 0;
                            ok.then_some(env)
                        }
                        _ => None,
                    }
                } else {
                    self.check(other).err().flatten()
                };
                match found {
                    Some(env) => {
                        self.sample_model = Some((env, 0));
                        pick
                    }
                    None => v,
                }
            };
            if self.pos < self.decisions.len() {
                self.decisions[self.pos] = d;
            } else {
                self.decisions.push(d);
            }
            self.pos += 1;
            self.uncounted += usize::from(free);
            self.pc.push(if d { cond } else { n });
            return Ok(d);
        }
        if self.implied(cond) {
            return Ok(true);
        }
        if self.implied(n) {
            return Ok(false);
        }
        if self.no_fork > 0 {
            return Err(Stop::Truncated(NO_FORK.into()));
        }
        let d = if self.pos < self.decisions.len() {
            if let Some(s) = steer.filter(|_| self.pos >= self.steer_from) {
                self.decisions[self.pos] = s;
            }
            self.decisions[self.pos]
        } else {
            if !free && self.decisions.len().saturating_sub(self.uncounted) >= self.limits.max_depth {
                return Err(Stop::Truncated(DEPTH_LIMIT.into()));
            }
            let d = steer.filter(|_| self.pos >= self.steer_from).unwrap_or(true);
            self.decisions.push(d);
            self.forks[kind] += 1;
            if let Some(w) = why {
                *self.fork_whys.entry(w).or_insert(0) += 1;
            }
            d
        };
        self.pos += 1;
        self.uncounted += usize::from(free);
        self.pc.push(if d { cond } else { n });
        Ok(d)
    }

    /// A floating-point value of `bits` width that the C program read from outside (a
    /// parameter, memory it did not compute, the result of an external call, a volatile
    /// read): with the `no-snan` assumption, it is not a signalling NaN.  Values the program
    /// computed itself are left alone.
    pub fn input_float(&mut self, v: T) -> R<()> {
        if !self.no_snan || !matches!(self.tm.width(v), 32 | 64) || !self.is_input(v) {
            return Ok(());
        }
        let s = crate::fp::is_snan(&mut self.tm, v);
        let ok = self.tm.not(s);
        if !self.tm.is_true(ok) {
            self.snan_assumed = true;
        }
        self.assume(ok)
    }

    /// Is `v` made only of inputs (symbols and loads of initial memory)?
    fn is_input(&self, v: T) -> bool {
        match *self.tm.node(v) {
            Node::Sym(_) | Node::Load(..) => true,
            Node::Concat(h, l) => self.is_input(h) && self.is_input(l),
            Node::Extract(x, _) => self.is_input(x),
            _ => false,
        }
    }

    /// Does the term depend on what a call left in a register it may clobber?
    pub fn mentions_garbage(&self, t: T) -> bool {
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) || seen.len() > 2000 {
                continue;
            }
            let n = self.tm.node(x);
            if let Node::Sym(id) = n
                && self.tm.sym_name(*id).starts_with("clob")
            {
                return true;
            }
            Prover::push_children(n, &mut stack);
        }
        false
    }

    /// Record that the C program is only defined when `cond` holds.
    pub fn assume(&mut self, cond: T) -> R<()> {
        if self.tm.is_true(cond) {
            return Ok(());
        }
        if self.tm.is_false(cond) {
            return Err(Stop::Undefined);
        }
        if !self.ub.contains(&cond) {
            self.ub.push(cond);
        } else if self.model.remove(&cond) {
            // What was so far only the compilers' reading is now also what the standard says.
            self.model_sat = None;
        }
        Ok(())
    }

    /// Hold back the conditions of `ub` from position `from` on that the source recorded
    /// after an event or a volatile access the binary has not yet made (see `ub_held`):
    /// `events` and `vols` are the lengths of `ub` when the source made each of its events
    /// and volatile accesses, in order; the binary has made the first `k` events and `v`
    /// volatile accesses.  A condition at position `i` was recorded after every event or
    /// access whose length is at most `i`.  Err(Undefined) where a condition that is
    /// certainly false (the source's path ends in undefined behaviour) is not held: no
    /// input the source defines takes the path from here.
    pub(crate) fn ub_hold(&mut self, from: usize, events: &[usize], vols: &[usize], k: usize, v: usize) -> R<()> {
        let tru = self.tm.tru();
        let mut dead = false;
        for i in from..self.ub.len() {
            let u = self.ub[i];
            if u == tru {
                continue;
            }
            let ev = events.iter().filter(|&&n| n <= i).count();
            let vol = vols.iter().filter(|&&n| n <= i).count();
            if ev > k || vol > v {
                self.ub[i] = tru;
                self.ub_held.push((i, u, ev as u32, vol as u32));
                self.ub_delayed = true;
            } else if self.tm.is_false(u) {
                dead = true;
            }
        }
        self.model_sat = None;
        if dead { Err(Stop::Undefined) } else { Ok(()) }
    }

    /// The binary has made the source's first `k` events and `v` volatile accesses: the
    /// conditions held back until then hold for it from now on (see `ub_held`).  True where
    /// one of them is certainly false: the source's path ends in undefined behaviour here,
    /// and no input it defines takes the binary's path further.
    pub(crate) fn ub_release(&mut self, k: usize, v: usize) -> bool {
        if self.ub_held.is_empty() {
            return false;
        }
        let tru = self.tm.tru();
        let mut dead = false;
        let mut i = 0;
        while i < self.ub_held.len() {
            let (at, u, ev, vol) = self.ub_held[i];
            if ev as usize <= k && vol as usize <= v {
                self.ub_held.swap_remove(i);
                if self.ub.get(at) == Some(&tru) {
                    self.ub[at] = u;
                    dead |= self.tm.is_false(u);
                }
                self.model_sat = None;
            } else {
                i += 1;
            }
        }
        dead
    }

    /// Put every condition held back (see `ub_held`) in its place again: the path is over,
    /// and what follows looks at the source's conditions as a whole.
    pub(crate) fn ub_restore(&mut self) {
        self.ub_release(usize::MAX, usize::MAX);
    }

    /// If the path condition pins `t` to a single value, return it.
    #[track_caller]
    pub fn unique_value(&mut self, t: T) -> Option<u64> {
        if let Some(v) = self.tm.as_const(t) {
            return Some(v);
        }
        let f = self.tm.fals();
        let Err(Some(env)) = self.check(f) else { return None };
        let v = self.tm.eval_in(t, &env, &mut FxHashMap::default());
        let k = self.tm.konst(self.tm.width(t), v);
        let e = self.tm.eq(t, k);
        if self.implied(e) { Some(v) } else { None }
    }

    // ----- memory -------------------------------------------------------------

    /// The private object an address belongs to, if any.
    pub fn region(&self, addr: T) -> Option<T> {
        if self.private_bases.contains(&addr) {
            return Some(addr);
        }
        // (The terms of `linear(addr)`, without building them: a term that is not a sum is
        // its only term, just looked up.)
        match self.tm.node(addr) {
            Node::Sum(ts, _) => ts.iter().map(|x| x.0).find(|t| self.private_bases.contains(t)),
            _ => None,
        }
    }

    #[track_caller]
    pub fn mem_write(&mut self, mem: &mut Mem, addr: T, size: u8, val: T) {
        self.mem_write_typed(mem, addr, size, val, false)
    }

    /// [`Ctx::mem_write`] for a store through an lvalue of a floating-point type (`float`).
    pub fn mem_write_typed(&mut self, mem: &mut Mem, addr: T, size: u8, val: T, float: bool) {
        // (In every build: a store whose value is narrower than its size is only found out
        // by a later load, far from here.)
        assert!(
            (1..=8).contains(&size) && self.tm.width(val) == size * 8,
            "ill-formed store: a {}-bit value stored in {size} bytes",
            self.tm.width(val)
        );
        let region = self.region(addr);
        match region {
            Some(r) => {
                if mem.exposed.iter().any(|e| e.base == r) {
                    self.exposed_accesses += 1;
                }
                *mem.private_stores.entry(r).or_default() += 1;
            }
            None => mem.stores += 1,
        }
        if region.is_none() {
            // A store through a pointer of unknown target may land in an exposed private object.
            for i in 0..mem.exposed.len() {
                let e = mem.exposed[i].clone();
                if !self.may_point_into(addr, &e) {
                    continue;
                }
                self.exposed_accesses += 1;
                if let Some(r) = self.region(e.base) {
                    *mem.private_stores.entry(r).or_default() += 1;
                    mem.private.entry(r).or_default().push(Write {
                        addr,
                        size,
                        val,
                        guard: Some((e.base, if e.dyn_size.is_some() { DYN_GUARD } else { e.size })),
                        havoc: None,
                        float,
                    });
                }
            }
        }
        let log = match region {
            Some(r) => mem.private.entry(r).or_default(),
            None => &mut mem.world,
        };
        // Drop older writes that this one fully covers.
        self.log_scans += log.len() as u64;
        let tm = &mut self.tm;
        // (`const_diff(e.addr, addr)` for every entry: decided on the linear forms where they
        // settle it, without a term; otherwise the difference is built, with `-addr` built
        // once, when first needed.)
        let mut neg_addr = None;
        let mut const_diff = |tm: &mut crate::term::Terms, a: T| match tm.const_diff_by_forms(a, addr) {
            Ok(r) => r,
            Err(true) => {
                let nb = *neg_addr.get_or_insert_with(|| tm.neg(addr));
                let d = tm.add(a, nb);
                tm.as_const(d)
            }
            Err(false) => tm.const_diff(a, addr),
        };
        log.retain(|e| {
            e.havoc.is_some()
                || match const_diff(tm, e.addr) {
                    Some(d) => {
                        let d = d as u32 as i32 as i64;
                        !(d >= 0 && d + e.size as i64 <= size as i64)
                    }
                    None => true,
                }
        });
        log.push(Write {
            addr,
            size,
            val,
            guard: None,
            havoc: None,
            float,
        });
    }

    /// `mem_write` of each of `writes` (address, size, value) in turn, in time linear in the
    /// length of the log and of `writes` rather than in their product, where every address
    /// is a constant of world memory and the writes lie apart, in increasing order (a fill
    /// or copy of a block at a fixed address, start-up code's whole sections, #97).
    /// Otherwise it is those calls.
    ///
    /// The same log results: such a write drops exactly the older entries at a constant
    /// address that it covers (`mem_write`'s `const_diff` of a constant and a term that is
    /// not one is unknown, and a havocked range is kept), no write of the batch covers or
    /// drops another (they share no byte), and none lands in an exposed private object
    /// (checked, as `mem_write` does, for each; where one may, the calls are made).  So the
    /// older entries that remain are those no write of the batch covers, in their order,
    /// followed by the batch in its order.
    pub fn mem_write_consts(&mut self, mem: &mut Mem, writes: &[(T, u8, T)]) {
        let mut at = Vec::with_capacity(writes.len());
        let mut end = 0u64;
        let mut ok = true;
        for &(a, size, val) in writes {
            let c = self
                .tm
                .as_const(a)
                .filter(|_| self.tm.width(a) == 32 && self.region(a).is_none());
            match c {
                Some(c)
                    if c >= end
                        && c + size as u64 <= 1 << 32
                        && (1..=8).contains(&size)
                        && self.tm.width(val) == size * 8
                        && !mem.exposed.iter().any(|e| self.may_point_into(a, e)) =>
                {
                    at.push(c);
                    end = c + size as u64;
                }
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok || writes.len() < 2 {
            for &(a, size, val) in writes {
                self.mem_write(mem, a, size, val);
            }
            return;
        }
        // Is the old entry of `size` bytes at the constant `c` covered by a write of the batch?
        let covered = |c: u64, size: u8| {
            let i = at.partition_point(|&x| x <= c);
            i > 0 && c + size as u64 <= at[i - 1] + writes[i - 1].1 as u64
        };
        self.log_scans += mem.world.len() as u64;
        let tm = &self.tm;
        mem.world.retain(|e| {
            e.havoc.is_some()
                || match tm.as_const(e.addr) {
                    Some(c) => !covered(c, e.size),
                    None => true,
                }
        });
        mem.stores += writes.len() as u64;
        mem.world.extend(writes.iter().map(|&(addr, size, val)| Write {
            addr,
            size,
            val,
            guard: None,
            havoc: None,
            float: false,
        }));
    }

    /// The value that is `a` where `cond` holds and `b` elsewhere.  None when either may be
    /// the address of a private object: which object an address belongs to is read off its
    /// term, and a choice between two addresses would hide it.
    pub fn join_value(&mut self, cond: T, a: T, b: T) -> Option<T> {
        if a == b {
            return Some(a);
        }
        if self.private_address(a) || self.private_address(b) {
            return None;
        }
        self.merge_conds.insert(cond);
        let n = self.tm.not(cond);
        self.merge_conds.insert(n);
        // Inside each side the condition is decided: earlier choices on it go, so that
        // the two executors arrive at the same term for the same value.
        if self.join_memo.0 != cond {
            self.join_memo = (cond, FxHashMap::default(), FxHashMap::default());
        }
        // (Where the condition tests a term equal to a constant, the term is that constant on
        // its side: so the same value comes out of a choice whichever register held it.  Not
        // inside products and quotients, which the prover finds harder to compare with the
        // other program's where one has a constant operand and the other not.)
        let a = match *self.tm.node(cond) {
            Node::Eq(l, k) if self.tm.as_const(k).is_some() && self.tm.as_const(l).is_none() => {
                let mut seen = FxHashSet::default();
                let mut stack = vec![a];
                while let Some(x) = stack.pop() {
                    if !seen.insert(x) || self.join_memo.1.contains_key(&x) {
                        continue;
                    }
                    match self.tm.node(x) {
                        Node::Mul(..) | Node::UDiv(..) | Node::SDiv(..) => {
                            self.join_memo.1.insert(x, x);
                        }
                        n => stack.extend(Prover::children_of(n)),
                    }
                }
                let tru = self.tm.tru();
                let map: FxHashMap<T, T> = [(cond, tru), (l, k)].into_iter().collect();
                self.tm.subst_with(a, &map, &mut self.join_memo.1)
            }
            _ => self.tm.resolve_in(a, cond, true, &mut self.join_memo.1),
        };
        let b = self.tm.resolve_in(b, cond, false, &mut self.join_memo.2);
        Some(self.tm.ite(cond, a, b))
    }

    /// May the value be (derived from) the address of a private object?  What was loaded
    /// from never-written private memory is not.
    fn private_address(&self, t: T) -> bool {
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if self.private_bases.contains(&x) {
                return true;
            }
            let n = self.tm.node(x);
            if matches!(n, Node::Load(m, ..) if *m == UNINIT_EPOCH) {
                continue;
            }
            Prover::push_children(n, &mut stack);
        }
        false
    }

    /// The memory after a conditional region whose arms, both starting from `base`, left
    /// `a` (where `cond` holds) and `b` (where it does not): every place either arm stored
    /// to holds the one or the other arm's final value.  None when the arms did more than a
    /// few plain stores.  `read` reads a memory as its side does.
    ///
    /// `source`: the memories are the C program's.  A local that only one arm has given a
    /// value then has that value after the region where the source reads it: on the other
    /// side it is indeterminate, and whatever the binary does with it there is as good as
    /// this choice.  Where the local is handed to a callee, only the way that gave it a value
    /// is compared (see `indet_join`).
    pub fn join_mem(
        &mut self,
        cond: T,
        base: &Mem,
        a: &Mem,
        b: &Mem,
        source: bool,
        read: &mut dyn FnMut(&mut Ctx, &Mem, T, u8) -> T,
    ) -> Option<Mem> {
        if a.epoch != base.epoch
            || b.epoch != base.epoch
            || a.exposed.len() != base.exposed.len()
            || b.exposed.len() != base.exposed.len()
        {
            return None;
        }
        static EMPTY: Vec<Write> = Vec::new();
        let mut places: Vec<(T, u8)> = Vec::new();
        Self::stored(&base.world, &a.world, &mut places)?;
        Self::stored(&base.world, &b.world, &mut places)?;
        let mut keys: Vec<T> = a.private.keys().chain(b.private.keys()).copied().collect();
        keys.sort_unstable();
        keys.dedup();
        for k in keys {
            let old = base.private.get(&k).unwrap_or(&EMPTY);
            Self::stored(old, a.private.get(&k).unwrap_or(&EMPTY), &mut places)?;
            Self::stored(old, b.private.get(&k).unwrap_or(&EMPTY), &mut places)?;
        }
        if places.len() > MAX_JOIN_STORES {
            return None;
        }
        let mut out = base.clone();
        for (addr, size) in places {
            let va = read(self, a, addr, size);
            let vb = read(self, b, addr, size);
            let fresh = |tm: &Terms, v: T| matches!(tm.node(v), Node::Load(m, at) if *m == UNINIT_EPOCH && *at == addr);
            let v = if source && fresh(&self.tm, vb) {
                self.indet_join(cond, va, addr, size)
            } else if source && fresh(&self.tm, va) {
                let n = self.tm.not(cond);
                self.indet_join(n, vb, addr, size)
            } else {
                self.join_value(cond, va, vb)?
            };
            self.mem_write(&mut out, addr, size, v);
        }
        Some(out)
    }

    /// The contents a merged region of the source leaves at `addr` (`size` bytes) when the way
    /// where `cond` holds stored `v` there and the other left the place never written: the
    /// choice `cond ? v : X`, X a fresh symbol that stands for the indeterminate contents.
    ///
    /// The two ways explored apart have `v` and the place's indeterminate contents (C11
    /// 6.2.4p6, 6.7.9p10), which the source may read as any value, and which are not compared
    /// where a callee is handed the object (`CExec::escapes`: no conforming callee can depend
    /// on them).  The merged state says the same:
    /// - where the source reads the place (`indet_read`), X is `v`: on the way that stored
    ///   `v` that is what it holds, on the other it is one value the indeterminate contents
    ///   may have, the one exploring the ways merged has always chosen;
    /// - where a callee is handed the object, its bytes are compared with X replaced by what
    ///   the binary holds at X's place (`verify::match_memory`): on the way that stored `v`
    ///   the comparison is the one made apart; on the other, what the binary holds there
    ///   equals itself, which is the comparison made apart (none) or one more demanding
    ///   where X went into another value.  (The binary's value is one the indeterminate
    ///   contents may have, as `v` is.)
    /// - anywhere else (a raw read of the memory, as at a loop's cut) X is a symbol about
    ///   which nothing is known, which asks the binary to agree whatever X is: more than the
    ///   source requires, never less.
    fn indet_join(&mut self, cond: T, v: T, addr: T, size: u8) -> T {
        let x = self.tm.sym("?indet", 8 * size);
        // (`v` may hold symbols of earlier regions: what is read is free of them.)
        let read = self.indet_read(v);
        self.indet.insert(x, read);
        self.indet_at.insert(x, (addr, size));
        self.merge_conds.insert(cond);
        let n = self.tm.not(cond);
        self.merge_conds.insert(n);
        self.tm.ite(cond, v, x)
    }

    /// `t`, read by the source from its memory, with each symbol `indet_join` made for
    /// indeterminate contents replaced by the value the source reads in their place.
    pub fn indet_read(&mut self, t: T) -> T {
        if self.indet.is_empty() {
            return t;
        }
        self.tm.subst_with(t, &self.indet, &mut self.indet_memo)
    }

    /// The symbols `indet_join` made for indeterminate contents that `t` mentions, with their
    /// places (address, size).
    pub fn indet_in(&self, t: T) -> Vec<(T, T, u8)> {
        let mut out = Vec::new();
        if self.indet.is_empty() {
            return out;
        }
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if let Some(&(addr, size)) = self.indet_at.get(&x) {
                out.push((x, addr, size));
                continue;
            }
            crate::bv::Prover::push_children(self.tm.node(x), &mut stack);
        }
        out
    }

    /// The places whose contents may differ between a write log and the log `old` it was
    /// derived from: what was stored since, and what such a store replaced.
    fn stored(old: &[Write], new: &[Write], places: &mut Vec<(T, u8)>) -> Option<()> {
        let same = |x: &Write, y: &Write| {
            x.addr == y.addr && x.size == y.size && x.val == y.val && x.guard == y.guard && x.havoc == y.havoc
        };
        let mut kept = vec![false; old.len()];
        let mut j = 0;
        let mut fresh = Vec::new();
        for w in new {
            match (j..old.len()).find(|&k| same(&old[k], w)) {
                Some(k) if fresh.is_empty() => {
                    kept[k] = true;
                    j = k + 1;
                }
                _ => fresh.push(w),
            }
        }
        let gone = old.iter().zip(&kept).filter(|x| !*x.1).map(|x| x.0);
        for w in gone.chain(fresh) {
            if w.havoc.is_some() || w.guard.is_some() {
                return None;
            }
            if !places.contains(&(w.addr, w.size)) {
                places.push((w.addr, w.size));
            }
        }
        Some(())
    }

    /// An initial load on either side of the comparison. Input validity
    /// only describes the entry snapshot, never the results of writes.
    pub(crate) fn input_load(&mut self, epoch: u32, addr: T, size: u8) -> T {
        let value = self.tm.load(epoch, addr, size);
        if epoch == 0 && !self.cstr_inputs.is_empty() {
            crate::rust::cstr::assume_read(self, addr, size, value);
        }
        value
    }

    /// Read `size` bytes at `addr`.  `init` supplies the value of never-written memory.
    #[track_caller]
    pub fn mem_read(&mut self, mem: &Mem, addr: T, size: u8, init: &mut dyn FnMut(&mut Ctx, T, u8) -> T) -> T {
        self.mem_read_with(mem, addr, size, init, ReadLimit::None)
            .expect("an ordinary read cannot be interrupted")
    }

    /// A source load can stop the current path. Never return part of a
    /// read when the clock runs out while walking the stores (#267).
    #[track_caller]
    pub(crate) fn try_mem_read(
        &mut self,
        mem: &Mem,
        addr: T,
        size: u8,
        init: &mut dyn FnMut(&mut Ctx, T, u8) -> T,
    ) -> R<T> {
        self.mem_read_with(mem, addr, size, init, ReadLimit::Time)
    }

    #[track_caller]
    fn mem_read_with(
        &mut self,
        mem: &Mem,
        addr: T,
        size: u8,
        init: &mut dyn FnMut(&mut Ctx, T, u8) -> T,
        limit: ReadLimit,
    ) -> R<T> {
        let prof = crate::workprof::enabled();
        if prof {
            let at = std::panic::Location::caller();
            self.prof_enter(|| format!("read@{}:{}", at.file().trim_start_matches("src/"), at.line()));
        }
        let t0 = self.tm.len();
        let result = self.mem_read_inner(mem, addr, size, init, limit);
        if prof {
            self.prof_exit();
        }
        let v = result?;
        if prof {
            let made = self.tm.len() - t0;
            if made > 200 {
                eprintln!(
                    "workprof: read of {size} at {} made {made} terms",
                    self.tm.show(addr).chars().take(200).collect::<String>()
                );
                if std::env::var_os("CVERIF_WORKPROF_DAG").is_some() {
                    eprint!("{}", crate::workprof::dag(&self.tm, v));
                }
            }
        }
        // (What a load yields has the width of the load, whoever supplied it: a stored value,
        // unknown contents, or `init`.)
        assert!(
            self.tm.width(v) == size.wrapping_mul(8),
            "ill-formed load: {size} bytes read as a {}-bit value",
            self.tm.width(v)
        );
        Ok(v)
    }

    fn mem_read_inner(
        &mut self,
        mem: &Mem,
        addr: T,
        size: u8,
        init: &mut dyn FnMut(&mut Ctx, T, u8) -> T,
        limit: ReadLimit,
    ) -> R<T> {
        static EMPTY: Vec<Write> = Vec::new();
        let Some(r) = self.region(addr) else {
            let mut v = match mem.fill {
                // (What the log does not settle is memory of the snapshot, filled where the
                // call wrote.)
                Some(f) if f.0 == mem.epoch => {
                    let mut init = |ctx: &mut Ctx, a: T, s: u8| {
                        let raw = init(ctx, a, s);
                        ctx.filled(f, a, s, raw)
                    };
                    self.read_log_inner(limit, &mem.world, mem.world.len(), addr, size, &mut init)
                }
                _ => self.read_log_inner(limit, &mem.world, mem.world.len(), addr, size, init),
            }?;
            // A load through a pointer of unknown target may read an exposed private object.
            for e in &mem.exposed {
                if !self.may_point_into(addr, e) {
                    continue;
                }
                self.exposed_accesses += 1;
                let Some(r) = self.region(e.base) else { continue };
                for i in 0..self.stack_facts.len() {
                    let f = self.stack_facts[i];
                    if !self.pc.contains(&f) {
                        self.pc.push(f);
                    }
                }
                if e.dyn_size.is_none()
                    && self.layout((addr, size as u32), (e.base, e.size)) == crate::ranges::Overlap::Apart
                {
                    continue;
                }
                // Probe the guard of the read itself, relative to the
                // source object's address when we have it. Proving the
                // same condition relative to a stack slot can be costly
                // even when we already proved it on the source side.
                let alias = e.alias.filter(|_| e.dyn_size.is_none());
                let inside = self.inside_at(addr, e, alias.unwrap_or(e.base));
                // Settled by the path (or by what the language guarantees about it): the
                // access does not touch this object.
                let outside = self.tm.not(inside);
                if self.implied(outside) {
                    continue;
                }
                // Only what was stored in the object itself matters: the region may hold
                // much else (the whole stack frame, on the machine side).  A read that may
                // begin in the last bytes of the object reaches past its end, so what lies
                // just after it counts too (a register the machine saved there), unless the
                // read is aligned to its size, as the object and its size are: it then lies
                // wholly inside the object (its offset is a multiple of the size and less
                // than the object's), and a store wholly outside cannot overlap it.
                let all = mem.private.get(&r).unwrap_or(&EMPTY);
                let at: Vec<Option<i64>> = (all.iter())
                    .map(|w| self.tm.const_diff(w.addr, e.base).map(|d| d as u32 as i32 as i64))
                    .collect();
                let within = |i: usize, past: i64| match at[i] {
                    Some(d) => d < e.size as i64 + past && d + all[i].size as i64 > 0,
                    None => true,
                };
                let past = if size > 1
                    && size.is_power_of_two()
                    && e.dyn_size.is_none()
                    && e.size.is_multiple_of(size as u32)
                    && (0..all.len()).any(|i| within(i, size as i64 - 1) && !within(i, 0))
                    && self.aligned_to(e.base, size)
                    && self.aligned_to(addr, size)
                {
                    0
                } else {
                    size as i64 - 1
                };
                let log: Vec<Write> = (0..all.len())
                    .filter(|&i| within(i, past))
                    .map(|i| all[i].clone())
                    .collect();
                let log = match alias {
                    // Every entry placed at a constant offset from the object moves to the
                    // same offset from the alias, which is the same address.
                    Some(alias) => (log.into_iter())
                        .map(|mut w| {
                            if let Some(d) = self.tm.const_diff(w.addr, e.base) {
                                w.addr = self.tm.add_const(alias, d);
                            }
                            if let Some((g, n)) = w.guard
                                && g == e.base
                            {
                                w.guard = Some((alias, n));
                            }
                            w
                        })
                        .collect(),
                    _ => log,
                };
                let inner = self.read_log_inner(limit, &log, log.len(), addr, size, init)?;
                v = self.tm.ite(inside, inner, v);
            }
            return Ok(v);
        };
        if mem.exposed.iter().any(|e| e.base == r) {
            self.exposed_accesses += 1;
        }
        let log = mem.private.get(&r).unwrap_or(&EMPTY);
        self.read_log_inner(limit, log, log.len(), addr, size, init)
    }

    /// What `size` bytes at `addr` of the snapshot of world memory after a call of the
    /// library's `memset` (`Mem::fill`) hold, where `raw` is what any snapshot holds there
    /// (an unknown, or the constant contents of read-only memory): the fill byte where the
    /// byte is in the range the call wrote, `raw` elsewhere (#97).
    ///
    /// Sound because `memset(d, c, n)` stores `(unsigned char)c` in each of the `n` bytes
    /// from `d` and nothing else (C11 7.24.6.1), and calls no function of the program; the
    /// test of each byte against the range is exact for every value of `d` and `n`.  The
    /// snapshot is the memory right after the call on both sides: the source's call is the
    /// library's (`CExec::pending_world`), and the binary's is matched with it as that call,
    /// its arguments compared with the source's.  Bytes outside the range read the
    /// snapshot's unknown contents, which both sides share, as before.
    pub fn filled(&mut self, (_, dst, n, byte): (u32, T, T, T), addr: T, size: u8, raw: T) -> T {
        let b = self.tm.trunc(byte, 8);
        let mut after = b;
        for _ in 1..size {
            after = self.tm.concat(b, after);
        }
        crate::c::exec::outside_value(self, addr, size, raw, after, dst, n)
    }

    /// The constant the path condition pins a store address to, if a split did (see
    /// `alias_split`): only an equality the path condition holds as it stands is used, so a
    /// pin of another path, or one a merged arm or a restart dropped, is not.
    fn pinned(&self, addr: T) -> Option<T> {
        if self.pins.is_empty() {
            return None;
        }
        let cands = self.pins.get(&addr)?;
        cands.iter().find(|(f, _)| self.pc.contains(f)).map(|&(_, c)| c)
    }

    /// Before the program reads `size` bytes at a fixed address of world memory: split the
    /// path on where each store of the write log through a pointer of unknown target lands
    /// relative to the bytes read, so that the read resolves on each path without a choice.
    ///
    /// Without this, such a store is a choice in every byte read later (the byte the store
    /// wrote if the pointer happened to hold that address, else the older contents): an
    /// allocator that stores through a pointer it loaded from its own state at fixed
    /// addresses (MicroPython's `gc_alloc`) has every later read of that state, and every
    /// pointer read from it, carry that choice, nested once per store, and questions about
    /// them grow without bound.  C allows the pointer to point there, so the choice is real:
    /// here it is made once per store and read, as a branch of the path, and recorded.
    ///
    /// For a store of `m` bytes at `p` and the read of `n` bytes at the constant `A`, the
    /// path splits on whether `[p, p + m)` meets `[A, A + n)`, that is `p - (A - m + 1) <u
    /// n + m - 1`.  Where it does not, the path condition says so in the form the range
    /// reasoning reads (`ranges`), and the read (and every later read of those bytes) passes
    /// the store by (`layout` answers "apart").  Where it does, the path splits again on each
    /// of the `n + m - 1` values `p` can take (`p == A - m + 1 + j`), and the store is read on
    /// each as the store at that constant (`pinned`).
    ///
    /// Sound: a split is a branch of the path (`Ctx::branch`) on a condition over the
    /// path's own values, so every input that takes the path takes one of the paths it
    /// splits into, and each of them is explored like any other branch; what a path then
    /// assumes is its branch condition, or (pushed explicitly) a condition the path
    /// condition already implies.  A pinned store is read at the constant equal to its
    /// address on that path: the same bytes.  Nothing here changes what a read yields on
    /// any input, only how it is written.  Where a split is not possible (inside an arm of
    /// a merged region, or at the limit of branches per path) the read keeps the
    /// choice, as before.
    pub fn alias_split(&mut self, log: &[Write], addr: T, size: u8) -> R<()> {
        if !self.split_aliases || self.no_fork > 0 || size == 0 {
            return Ok(());
        }
        let Some(a) = self.tm.as_const(addr) else { return Ok(()) };
        if self.tm.width(addr) != 32 {
            return Ok(());
        }
        for i in (0..log.len()).rev() {
            let e = &log[i];
            if e.havoc.is_some() || e.guard.is_some() {
                break;
            }
            let ea = self.pinned(e.addr).unwrap_or(e.addr);
            let covers = |d: u64| {
                let d = d as u32 as i32 as i64;
                d >= 0 && d + size as i64 <= e.size as i64
            };
            if let Some(d) = self.tm.const_diff(addr, ea) {
                if covers(d) {
                    break;
                }
                continue;
            }
            if self.layout((addr, size as u32), (ea, e.size as u32)) == crate::ranges::Overlap::Apart {
                continue;
            }
            if !self.reads_at(e.addr, a, size) {
                // (Not a store through a pointer read from these bytes: the choice stays.)
                continue;
            }
            let n = size as u64 + e.size as u64 - 1;
            let lo = a.wrapping_sub(e.size as u64 - 1) & 0xffff_ffff;
            let off = self.tm.add_const(e.addr, lo.wrapping_neg());
            let span = self.tm.konst(32, n);
            let meets = self.tm.ult(off, span);
            match self.side_branch(meets)? {
                Some(true) => {}
                Some(false) => continue,
                None => return Ok(()),
            }
            let mut pin = None;
            for j in 0..n {
                let c = self.tm.konst(32, lo.wrapping_add(j) & 0xffff_ffff);
                let at = self.tm.eq(e.addr, c);
                if self.tm.is_false(at) {
                    continue;
                }
                if j + 1 == n {
                    // The last value: the path says `p` is one of the `n` and none of the
                    // others, so it is this one.
                    if !self.pc.contains(&at) {
                        self.pc.push(at);
                    }
                    pin = Some((at, c));
                    break;
                }
                match self.side_branch(at)? {
                    Some(true) => {
                        pin = Some((at, c));
                        break;
                    }
                    Some(false) => {}
                    None => return Ok(()),
                }
            }
            let Some((at, c)) = pin else {
                // (Every value refuted: the path condition contradicts itself; the read
                // keeps the choice, and the path is as infeasible as it was.)
                continue;
            };
            let list = self.pins.entry(e.addr).or_default();
            if !list.contains(&(at, c)) {
                list.push((at, c));
            }
            let d = self.tm.const_diff(addr, c).expect("both constants");
            if covers(d) {
                break;
            }
        }
        Ok(())
    }

    /// Does `t` depend on a load of some of the `n` bytes at the constant address `a` (within
    /// its first few hundred nodes)?
    fn reads_at(&self, t: T, a: u64, n: u8) -> bool {
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) || seen.len() > 512 {
                continue;
            }
            let node = self.tm.node(x);
            if let Node::Load(_, at) = *node
                && let Some(b) = self.tm.as_const(at)
            {
                let len = self.tm.width(x) as u64 / 8;
                let d = b.wrapping_sub(a) & 0xffff_ffff;
                let back = a.wrapping_sub(b) & 0xffff_ffff;
                if d < n as u64 || back < len {
                    return true;
                }
            }
            stack.extend(Prover::children_of(node));
        }
        false
    }

    /// A branch of the path made for the memory model (`alias_split`): what the program's
    /// next branch is steered by, and counted as, is left for that branch.  The outcome is
    /// in the path condition afterwards, also where the path already implied it (so that
    /// `pinned` and the range reasoning see it).  None where the branch would be a new
    /// decision past the limit of branches per path: the read then keeps the choice.
    ///
    /// (That happens only where a decision would be made at position `max_depth` of the
    /// path, which no run of the same decisions with a limit at least as long as the path
    /// reaches either: a replay of a path takes the same splits.)
    fn side_branch(&mut self, cond: T) -> R<Option<bool>> {
        let kept = (
            std::mem::take(&mut self.fork_kind),
            self.fork_why.take(),
            self.steer.take(),
        );
        let r = self.branch(cond);
        (self.fork_kind, self.fork_why, self.steer) = kept;
        let d = match r {
            Ok(d) => d,
            Err(Stop::Truncated(why)) if why == DEPTH_LIMIT => return Ok(None),
            Err(e) => return Err(e),
        };
        let fact = if d { cond } else { self.tm.not(cond) };
        if !self.tm.is_true(fact) && !self.pc.contains(&fact) {
            self.pc.push(fact);
        }
        Ok(Some(d))
    }

    /// What memory of private object `r` that nothing was stored to holds at `addr` (`size`
    /// bytes), if `r` stands for a string literal (`literals`): what the stores of its bytes
    /// in chunks of eight, at the bottom of the object's write log, would give a read that
    /// reaches the bottom of the log, the never-written bytes past them unknown as before.
    /// The literal's bytes are its contents for the whole run (C11 6.4.5p6; modifying them is
    /// undefined, 6.4.5p7), so they are there on every path, read or not, and are only put
    /// into terms where a read reaches them: a read at a known offset within the bytes is
    /// that constant, which is what the stores gave it; any other is read through those
    /// stores as before.
    pub(crate) fn literal_initial(&mut self, r: T, addr: T, size: u8) -> Option<T> {
        let bytes = self.literals.get(&r)?;
        let bits = |c: &[u8]| c.iter().rev().fold(0u64, |v, &b| v << 8 | b as u64);
        if let Some(d) = self.tm.const_diff(addr, r) {
            let d = d as u32 as i32 as i64;
            if d >= 0 && d + size as i64 <= bytes.len() as i64 {
                let v = bits(&bytes[d as usize..d as usize + size as usize]);
                return Some(self.tm.konst(size * 8, v));
            }
        }
        let chunks: Vec<(u64, u8, u64)> = (bytes.chunks(8).enumerate())
            .map(|(i, c)| (8 * i as u64, c.len() as u8, bits(c)))
            .collect();
        let log: Vec<Write> = (chunks.into_iter())
            .map(|(off, n, v)| Write {
                addr: self.tm.add_const(r, off),
                size: n,
                val: self.tm.konst(8 * n, v),
                guard: None,
                havoc: None,
                float: false,
            })
            .collect();
        let mut uninit = |ctx: &mut Ctx, a: T, s: u8| ctx.tm.load(UNINIT_EPOCH, a, s);
        Some(self.read_log(&log, log.len(), addr, size, &mut uninit))
    }

    /// Where in `log` a read of `size` bytes at a constant address `addr` starts to matter
    /// (see `LogIndex`): Some(n) where the read of the whole log is the read of its first
    /// `n` entries, None where that is not known.
    pub(crate) fn log_start(&self, idx: &LogIndex, addr: T, size: u8) -> Option<usize> {
        // (Not one that may meet an entry across the end of the address space.)
        let a = (self.tm.as_const(addr))
            .filter(|&a| self.tm.width(addr) == 32 && a >= 8 && a + 8 + size as u64 <= 1 << 32)?;
        // The newest entry at a constant address that shares a byte with the read.
        let mut newest: Option<usize> = None;
        for b in a - 7..a + size as u64 {
            for s in 1..=8u8 {
                if let Some(&i) = idx.at.get(&(b, s))
                    && b + s as u64 > a
                    && newest.is_none_or(|j| i > j)
                {
                    newest = Some(i);
                }
            }
        }
        match (newest, idx.unplaced) {
            (_, Some(u)) if newest.is_none_or(|j| u > j) => None,
            (Some(j), _) => Some(j + 1),
            (None, _) => Some(0),
        }
    }

    /// Read from an explicit write log (newest entry last), as `read_world` does, with an
    /// index of it (`LogIndex::new(log)`) that settles a read at a constant address without
    /// looking at each newer entry at another constant address (#97).
    pub(crate) fn read_world_indexed(
        &mut self,
        log: &[Write],
        idx: &LogIndex,
        addr: T,
        size: u8,
        init: &mut dyn FnMut(&mut Ctx, T, u8) -> T,
    ) -> R<T> {
        let n = self.log_start(idx, addr, size).unwrap_or(log.len());
        self.read_log_inner(ReadLimit::Budget, log, n, addr, size, init)
    }

    /// `alias_split` of `log`, with an index of it (`LogIndex::new(log)`): nothing to do,
    /// without looking at each entry, where every entry is a plain store at a constant
    /// address (`alias_split` passes by or stops at each of those), or where the newest
    /// entry that shares a byte with the read covers it and no newer one is at an address
    /// that is not a constant (`alias_split` passes by the newer ones and stops there).
    pub(crate) fn alias_split_indexed(&mut self, log: &[Write], idx: &LogIndex, addr: T, size: u8) -> R<()> {
        if idx.unplaced.is_none() {
            return Ok(());
        }
        if let Some(n) = self.log_start(idx, addr, size)
            && let Some(e) = n.checked_sub(1).map(|j| &log[j])
            && let Some(d) = self.tm.const_diff(addr, e.addr)
        {
            let d = d as u32 as i32 as i64;
            if d >= 0 && d + size as i64 <= e.size as i64 {
                return Ok(());
            }
        }
        self.alias_split(log, addr, size)
    }

    /// Read from an explicit write log (newest entry last).
    pub fn read_world(&mut self, log: &[Write], addr: T, size: u8, init: &mut dyn FnMut(&mut Ctx, T, u8) -> T) -> T {
        self.read_log(log, log.len(), addr, size, init)
    }

    fn read_log(
        &mut self,
        log: &[Write],
        n: usize,
        addr: T,
        size: u8,
        init: &mut dyn FnMut(&mut Ctx, T, u8) -> T,
    ) -> T {
        self.read_log_inner(ReadLimit::None, log, n, addr, size, init)
            .expect("an ordinary read cannot be interrupted")
    }

    /// Comparing memory can read through the whole log for a single
    /// byte, asking the prover about each possibly overlapping store.
    /// Stop those reads within the log. Never supply a partial value.
    /// Snapshots and other infallible reads still require a complete value.
    fn read_log_inner(
        &mut self,
        limit: ReadLimit,
        log: &[Write],
        n: usize,
        addr: T,
        size: u8,
        init: &mut dyn FnMut(&mut Ctx, T, u8) -> T,
    ) -> R<T> {
        // (One level for each store the read may or may not be of: see `stack`.)
        crate::stack::check("reading memory back through the stores that the read may be of, one behind the other");
        let mut slow_at = None;
        // (The entry at `slow_at` is a store whose relation to the read is unknown, rather
        // than one that partly overlaps it at a known offset, or a havocked range.)
        let mut unplaced = false;
        for i in (0..n).rev() {
            if i % 8 == 0 {
                match limit {
                    ReadLimit::None => {}
                    ReadLimit::Time => self.check_time()?,
                    ReadLimit::Budget => self.check_deadline()?,
                }
            }
            self.log_scans += 1;
            let e = &log[i];
            if let Some(h) = e.havoc {
                let base = e.addr;
                if let Some(d) = self.tm.const_diff(addr, base)
                    && (d as u32 as i32 as i64) + size as i64 <= 0
                {
                    continue;
                }
                let (inside, apart) = self.havoc_relation(addr, size, base, &h);
                if self.implied(apart) {
                    continue;
                }
                let off = self.tm.sub(addr, base);
                let ca = self.tm.add(h.canon, off);
                if self.implied(inside) {
                    return Ok(self.tm.load(h.mem, ca, size));
                }
                if size > 1 {
                    // Straddles the boundary, or cannot be placed: byte by byte.
                    slow_at = Some(i);
                    break;
                }
                let fresh = self.tm.load(h.mem, ca, 1);
                let rest = self.read_log_inner(limit, log, i, addr, 1, init)?;
                return Ok(self.tm.ite(inside, fresh, rest));
            }
            // A store that can only have landed in another object.
            if let Some((gbase, gsize)) = e.guard
                && let Some(d) = self.tm.const_diff(addr, gbase)
            {
                let d = d as u32 as i32 as i64;
                if d >= gsize as i64 || d + size as i64 <= 0 {
                    continue;
                }
            }
            // A store whose address the path pins to a constant (see `alias_split`) is read
            // as the store at that constant: the same bytes wherever the path condition holds.
            let pinned_e;
            let e = match self.pinned(e.addr) {
                Some(c) => {
                    pinned_e = Write { addr: c, ..e.clone() };
                    &pinned_e
                }
                None => e,
            };
            match self.tm.const_diff(addr, e.addr) {
                Some(d) => {
                    let d = d as u32 as i32 as i64;
                    if d >= e.size as i64 || d + size as i64 <= 0 {
                        continue;
                    }
                    if d >= 0 && d + size as i64 <= e.size as i64 {
                        return Ok(self.tm.extract(e.val, d as u8 * 8, size * 8));
                    }
                    // Part of the read, at a known offset: those bytes from the store, the
                    // others from the older entries, read once for the whole access.
                    let (ev, esize) = (e.val, e.size as i64);
                    let rest = self.read_log_inner(limit, log, i, addr, size, init)?;
                    // (Taken a run of bytes at a time, from the store or from the older
                    // entries: the pieces are words where the accesses are, which is what
                    // the normal forms of terms built in words meet.)
                    let mut acc: Option<T> = None;
                    let mut k = 0u8;
                    while k < size {
                        let inside = |k: u8| (0..esize).contains(&(d + k as i64));
                        let mut n = 1;
                        while k + n < size && inside(k + n) == inside(k) {
                            n += 1;
                        }
                        let b = if inside(k) {
                            self.tm.extract(ev, 8 * (d + k as i64) as u8, 8 * n)
                        } else {
                            self.tm.extract(rest, 8 * k, 8 * n)
                        };
                        acc = Some(match acc {
                            None => b,
                            Some(lo) => self.tm.concat(b, lo),
                        });
                        k += n;
                    }
                    return Ok(acc.expect("a partial overlap is more than one byte"));
                }
                None => {
                    match self.layout((addr, size as u32), (e.addr, e.size as u32)) {
                        crate::ranges::Overlap::Same if e.size == size => return Ok(e.val),
                        crate::ranges::Overlap::Apart => continue,
                        _ => {}
                    }
                    // (Asked briefly, as whether the two are apart is below: a "no" only costs
                    // the choice made below, which is right whether or not they coincide.  A
                    // read of the stack protector's guard after a loop's stores through a
                    // pointer asked it of every store, each time a search of tens of millions
                    // of propagations for the input that puts the store on the guard.)
                    if e.size == size {
                        let same = self.tm.eq(addr, e.addr);
                        if self.implied_briefly(same) {
                            return Ok(e.val);
                        }
                    }
                    // Clearing a packed word can become consecutive STRBs (#291).
                    // A later path fact can exclude one of these bytes from a read
                    // without excluding the whole word. Keep the same byte choices as
                    // the word store. Proving individual bytes apart can leave
                    // very different address expressions for the prover to compare.
                    // Require a repeated constant. A copy loop can write even the
                    // same symbolic byte twice (e.g. escaping a character). Its
                    // next input byte can depend on ruling out those writes.
                    let follows = |a: &Write, b: &Write| {
                        a.havoc.is_none()
                            && b.havoc.is_none()
                            && a.size == 1
                            && b.size == 1
                            && a.val == b.val
                            && self.tm.as_const(a.val).is_some()
                            && self.tm.const_diff_by_forms(a.addr, b.addr) == Ok(Some(1))
                    };
                    let consecutive =
                        i > 0 && follows(e, &log[i - 1]) || log.get(i + 1).is_some_and(|next| follows(next, e));
                    if !consecutive {
                        // (Not asked again of a pair of accesses the path condition has twice
                        // been found to let overlap: the same reads meet the same stores on path
                        // after path, and the answer was the same at most of them.  Skipping the
                        // question only keeps the choice below, which is right whether or not the
                        // two overlap: what the read yields is the same either way.)
                        let dis = self.disjoint(addr, size, e);
                        if self.dis_refuted.get(&dis).copied().unwrap_or(0) < DIS_ASKS {
                            if self.implied_briefly(dis) {
                                continue;
                            }
                            *self.dis_refuted.entry(dis).or_default() += 1;
                        }
                    }
                    // Accesses of the same power-of-two size whose addresses differ by a
                    // multiple of it (both aligned, typically) either coincide or are disjoint:
                    // a difference d with d = 0 (mod size) and d != 0 is at least size both
                    // ways round modulo 2^w.  One test on the whole value then replaces one per byte.
                    if e.size == size && size > 1 && size.is_power_of_two() {
                        let (ea, ev) = (e.addr, e.val);
                        let d = self.tm.sub(addr, ea);
                        let low = self.tm.extract(d, 0, size.trailing_zeros() as u8);
                        let zero = self.tm.konst(self.tm.width(low), 0);
                        let aligned = self.tm.eq(low, zero);
                        if (self.aligned(addr, size) && self.aligned(ea, size)) || self.implied(aligned) {
                            let same = self.tm.eq(addr, ea);
                            let rest = self.read_log_inner(limit, log, i, addr, size, init)?;
                            return Ok(self.tm.ite(same, ev, rest));
                        }
                    }
                    slow_at = Some(i);
                    unplaced = true;
                    break;
                }
            }
        }
        let Some(i) = slow_at else {
            return Ok(init(self, addr, size));
        };
        if size > 1 && unplaced {
            // A store whose place relative to the read is unknown: each byte read is the
            // store's byte where the store covers it, else what the older entries hold
            // there, and those are read once for the whole access (not once per byte, which
            // would ask about each older entry once per byte again).
            let e = &log[i];
            let pinned_e;
            let e = match self.pinned(e.addr) {
                Some(c) => {
                    pinned_e = Write { addr: c, ..e.clone() };
                    &pinned_e
                }
                None => e,
            };
            let rest = self.read_log_inner(limit, log, i, addr, size, init)?;
            let mut acc: Option<T> = None;
            for k in 0..size {
                let a = self.tm.add_const(addr, k as u64);
                let old = self.tm.extract(rest, 8 * k, 8);
                let b = self.entry_byte(e, a, old);
                acc = Some(match acc {
                    None => b,
                    Some(lo) => self.tm.concat(b, lo),
                });
            }
            return Ok(acc.expect("size > 1"));
        }
        if size > 1 {
            // Assemble from single bytes.
            let mut acc: Option<T> = None;
            for k in 0..size {
                let a = self.tm.add_const(addr, k as u64);
                let b = self.read_log_inner(limit, log, i + 1, a, 1, init)?;
                acc = Some(match acc {
                    None => b,
                    Some(lo) => self.tm.concat(b, lo),
                });
            }
            return Ok(acc.unwrap());
        }
        // One byte against an entry whose relation is unknown.
        let e = &log[i];
        let pinned_e;
        let e = match self.pinned(e.addr) {
            Some(c) => {
                pinned_e = Write { addr: c, ..e.clone() };
                &pinned_e
            }
            None => e,
        };

        let w = self.tm.width(addr);
        let d = self.tm.sub(addr, e.addr);
        let sz = self.tm.konst(w, e.size as u64);
        let inside = self.tm.ult(d, sz);
        if self.track_overlaps
            && self.overlaps.len() < 256
            && !self.tm.is_true(inside)
            && !self.tm.is_false(inside)
            && !self.overlaps.contains(&inside)
        {
            self.overlaps.push(inside);
        }
        if (2..=8).contains(&e.size) {
            // Byte j of the entry when the offset d is j, for each j < size: tests of the
            // offset against constants, the form the byte-wise reads of the source take,
            // rather than a shift by a variable amount.
            let (ev, esize) = (e.val, e.size as u64);
            let byte = |tm: &mut crate::term::Terms, j: u64| tm.extract(ev, 8 * j as u8, 8);
            let (mut acc, top) = if self.implied(inside) {
                (byte(&mut self.tm, esize - 1), esize - 1)
            } else {
                (self.read_log_inner(limit, log, i, addr, 1, init)?, esize)
            };
            for j in (0..top).rev() {
                let k = self.tm.konst(w, j);
                let at = self.tm.eq(d, k);
                let b = byte(&mut self.tm, j);
                acc = self.tm.ite(at, b, acc);
            }
            return Ok(acc);
        }
        let sel = if e.size == 1 {
            e.val
        } else {
            // The byte at offset `d` of the stored value, which is only used where `d` is
            // below the size of the store: there `d` is its own low bits, and a choice among
            // the bytes is a much smaller formula than a shift by a 32-bit amount.
            let bits = (e.size as u32).next_power_of_two().trailing_zeros() as u8;
            let low = self.tm.extract(d, 0, bits);
            let mut sel = self.tm.extract(e.val, 0, 8);
            for k in 1..e.size {
                let kk = self.tm.konst(bits, k as u64);
                let is = self.tm.eq(low, kk);
                let byte = self.tm.extract(e.val, k * 8, 8);
                sel = self.tm.ite(is, byte, sel);
            }
            sel
        };
        if self.implied(inside) {
            return Ok(sel);
        }
        let rest = self.read_log_inner(limit, log, i, addr, 1, init)?;
        Ok(self.tm.ite(inside, sel, rest))
    }

    /// The byte at `a` after the store `e` (a plain store whose place relative to `a` is not
    /// known), where `old` is the byte there before it: byte `j` of the stored value if `a`
    /// is `j` bytes past the store's address, for some `j` below its size, else `old`.
    fn entry_byte(&mut self, e: &Write, a: T, old: T) -> T {
        if self.layout((a, 1), (e.addr, e.size as u32)) == crate::ranges::Overlap::Apart {
            return old;
        }
        let w = self.tm.width(a);
        let d = self.tm.sub(a, e.addr);
        if self.track_overlaps && self.overlaps.len() < 256 {
            let sz = self.tm.konst(w, e.size as u64);
            let inside = self.tm.ult(d, sz);
            if !self.tm.is_true(inside) && !self.tm.is_false(inside) && !self.overlaps.contains(&inside) {
                self.overlaps.push(inside);
            }
        }
        let mut acc = old;
        for j in (0..e.size).rev() {
            let k = self.tm.konst(w, j as u64);
            let at = self.tm.eq(d, k);
            let b = self.tm.extract(e.val, 8 * j, 8);
            acc = self.tm.ite(at, b, acc);
        }
        acc
    }

    /// How an access of `na` bytes at `a` relates to one of `nb` bytes at `b`, as far as ranges
    /// of linear terms under what the path and the standard's conditions say show it (see
    /// `ranges::overlap`): no term is built and the solver is not asked.
    /// A copy of the path condition with room for the conditions for defined behaviour (that
    /// most questions add to it).
    fn pc_and_room(&self) -> Vec<T> {
        let mut v = Vec::with_capacity(self.pc.len() + self.ub.len());
        v.extend_from_slice(&self.pc);
        v
    }

    fn layout(&mut self, (a, na): (T, u32), (b, nb): (T, u32)) -> crate::ranges::Overlap {
        let mut facts = self.pc_and_room();
        if self.model.is_empty() {
            facts.extend_from_slice(&self.ub);
        } else {
            let model = self.model_copy();
            facts.extend(self.ub.iter().filter(|u| !model.contains(u)));
            self.model_buf = model;
        }
        self.prover.ranges_overlap(&self.tm, &facts, (a, na), (b, nb))
    }

    /// Is the address known to be a multiple of `size` (a power of two) on this path?
    fn aligned(&mut self, addr: T, size: u8) -> bool {
        if !size.is_power_of_two() {
            return false;
        }
        let bits = size.trailing_zeros() as u8;
        let low = self.tm.extract(addr, 0, bits);
        let zero = self.tm.konst(bits, 0);
        let ok = self.tm.eq(low, zero);
        self.tm.is_true(ok) || self.pc.contains(&ok) || self.ub.contains(&ok) || self.implied(ok)
    }

    fn disjoint(&mut self, addr: T, size: u8, e: &Write) -> T {
        let w = self.tm.width(addr);
        let d1 = self.tm.sub(addr, e.addr);
        let d2 = self.tm.sub(e.addr, addr);
        let s1 = self.tm.konst(w, e.size as u64);
        let s2 = self.tm.konst(w, size as u64);
        let a = self.tm.ule(s1, d1);
        let b = self.tm.ule(s2, d2);
        self.tm.and(a, b)
    }

    /// Split a pointer into a private object's base and the offset from it.  None if `t` is not
    /// exactly one private base plus a term free of private addresses.
    pub fn private_split(&mut self, t: T) -> Option<(T, T)> {
        let base = if self.private_bases.contains(&t) {
            t
        } else {
            let (ts, _) = self.tm.linear(t);
            let mut it = ts.iter().filter(|x| self.private_bases.contains(&x.0));
            match (it.next(), it.next()) {
                (Some(&(b, 1)), None) => b,
                _ => return None,
            }
        };
        let off = self.tm.sub(t, base);
        if self.mentions_private(off) {
            None
        } else {
            Some((base, off))
        }
    }

    /// Does `t` depend on the contents of never-written private memory (an indeterminate value)?
    pub fn mentions_uninit(&self, t: T) -> bool {
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if let crate::term::Node::Load(m, _) = self.tm.node(x)
                && *m >= UNINIT_EPOCH
            {
                return true;
            }
            crate::bv::Prover::push_children(self.tm.node(x), &mut stack);
        }
        false
    }

    /// Does the value `t` has under `env` depend on the contents of never-written private
    /// memory?  As [`Ctx::mentions_uninit`], following only the arm `env` selects of each
    /// conditional: a read at a variable offset of an object written whole is a chain of
    /// conditionals that ends in such a read, which no offset within the object reaches.
    pub(crate) fn uninit_reached(&self, t: T, env: &crate::term::Env) -> bool {
        let mut seen = FxHashSet::default();
        let mut memo = Default::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            match *self.tm.node(x) {
                crate::term::Node::Load(m, _) if m >= UNINIT_EPOCH => return true,
                crate::term::Node::Ite(c, a, b) => {
                    stack.push(c);
                    stack.push(if self.tm.eval(c, env, &mut memo) != 0 { a } else { b });
                }
                ref n => crate::bv::Prover::push_children(n, &mut stack),
            }
        }
        false
    }

    /// Does `t` depend on a value the C standard leaves unspecified?
    pub fn mentions_unspecified(&self, t: T) -> bool {
        if self.unspecified.is_empty() {
            return false;
        }
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if self.unspecified.contains(&x) {
                return true;
            }
            crate::bv::Prover::push_children(self.tm.node(x), &mut stack);
        }
        false
    }

    /// The comparison of `layout_open` that `t` depends on, if it does on one: what that
    /// comparison's result is left to.
    pub(crate) fn layout_dependent(&self, t: T) -> Option<&str> {
        if self.layout_open.is_empty() {
            return None;
        }
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if let Some(o) = self.layout_open.iter().find(|o| o.0 == x || o.1 == x) {
                return Some(&o.2);
            }
            crate::bv::Prover::push_children(self.tm.node(x), &mut stack);
        }
        None
    }

    /// Is `x` a subterm of `t`?
    pub fn mentions(&self, t: T, x: T) -> bool {
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(y) = stack.pop() {
            if y == x {
                return true;
            }
            if !seen.insert(y) {
                continue;
            }
            crate::bv::Prover::push_children(self.tm.node(y), &mut stack);
        }
        false
    }

    /// Is `t` computed only from the function's inputs: no value read from memory, returned by
    /// a call or otherwise created while the path ran?
    pub fn pristine(&self, t: T) -> bool {
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(y) = stack.pop() {
            if !seen.insert(y) {
                continue;
            }
            if matches!(self.tm.node(y), crate::term::Node::Load(..)) || self.births.contains_key(&y) {
                return false;
            }
            crate::bv::Prover::push_children(self.tm.node(y), &mut stack);
        }
        true
    }

    /// Does `t` mention the address of a private object whose place in the binary is unknown?
    pub fn mentions_unbound_private(&self, t: T) -> bool {
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if self.private_bases.contains(&x) && !self.bound.contains(&x) {
                return true;
            }
            crate::bv::Prover::push_children(self.tm.node(x), &mut stack);
        }
        false
    }

    /// Is `t` computed from the address of a private object whose place in the binary is
    /// unknown, other than as the place a read of never-written memory reads (whose value is
    /// the object's indeterminate contents, not its address)?
    pub fn unbound_address_used(&self, t: T) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if self.private_bases.contains(&x) && !self.bound.contains(&x) {
                return true;
            }
            let n = self.tm.node(x);
            if matches!(n, crate::term::Node::Load(m, _) if *m >= UNINIT_EPOCH) {
                continue;
            }
            crate::bv::Prover::push_children(n, &mut stack);
        }
        false
    }

    /// The private objects whose address `t` is computed from: the address itself, an offset
    /// from it, or any function of its bits (a byte of it, as code that serialises a pointer
    /// stores).  What is loaded from memory is its contents, not computed from the address it
    /// was loaded from, and is not looked into.
    pub fn address_bases(&self, t: T) -> Vec<T> {
        let mut out = Vec::new();
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if self.private_bases.contains(&x) {
                out.push(x);
                continue;
            }
            let n = self.tm.node(x);
            if matches!(n, Node::Load(..)) {
                continue;
            }
            Prover::push_children(n, &mut stack);
        }
        out
    }

    /// Arguments of a read-only call may have different terms but be equal on
    /// this path (#305). Use only an explicit equality, without a solver query.
    /// Keep term identity for private addresses: the checks for intervening
    /// stores use the objects reachable from the current argument.
    pub(crate) fn same_pure_arg(&mut self, a: T, b: T) -> bool {
        if a == b {
            return true;
        }
        if self.tm.width(a) != 32 || self.tm.width(b) != 32 {
            return false;
        }
        let eq = self.tm.eq(a, b);
        (self.tm.is_true(eq) || self.pc.contains(&eq)) && !self.mentions_private(a) && !self.mentions_private(b)
    }

    /// Does `t` mention the address of a private object?
    pub fn mentions_private(&self, t: T) -> bool {
        let mut seen = FxHashSet::default();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if self.private_bases.contains(&x) {
                return true;
            }
            crate::bv::Prover::push_children(self.tm.node(x), &mut stack);
        }
        false
    }
}

/// 64-bit product in the shape 32-bit code computes it: from the halves of the operands.  Both
/// executors build products through this function so that they arrive at the same term.
pub fn mul64(tm: &mut Terms, a: T, b: T) -> T {
    use crate::term::Node;
    let widened = |tm: &Terms, t: T| matches!(tm.node(t), Node::ZExt(_) | Node::SExt(_) | Node::Const(_));
    if tm.width(a) != 64 || (widened(tm, a) && widened(tm, b)) {
        return tm.mul(a, b);
    }
    let (al, ah) = (tm.extract(a, 0, 32), tm.extract(a, 32, 32));
    let (bl, bh) = (tm.extract(b, 0, 32), tm.extract(b, 32, 32));
    let (za, zb) = (tm.zext(al, 64), tm.zext(bl, 64));
    let full = tm.mul(za, zb);
    let lo = tm.extract(full, 0, 32);
    let carry = tm.extract(full, 32, 32);
    let x1 = tm.mul(ah, bl);
    let x2 = tm.mul(al, bh);
    let hi = tm.add(x1, x2);
    let hi = tm.add(hi, carry);
    tm.concat(hi, lo)
}

/// Where the AAPCS places an argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ArgLoc {
    Reg(u8),
    /// 64-bit value in registers n (low) and n + 1 (high).
    RegPair(u8),
    /// Offset from the stack pointer at the call.
    Stack(u32),
    Stack64(u32),
}

/// Assign AAPCS32 locations to integer arguments of the given bit widths (<= 32 or 64).
pub fn arg_locs(widths: &[u8]) -> Vec<ArgLoc> {
    let mut ncrn = 0u8;
    let mut nsaa = 0u32;
    widths
        .iter()
        .map(|&w| {
            if w <= 32 {
                if ncrn < 4 {
                    ncrn += 1;
                    ArgLoc::Reg(ncrn - 1)
                } else {
                    nsaa += 4;
                    ArgLoc::Stack(nsaa - 4)
                }
            } else {
                ncrn = ncrn.next_multiple_of(2);
                if ncrn <= 2 {
                    ncrn += 2;
                    ArgLoc::RegPair(ncrn - 2)
                } else {
                    ncrn = 4;
                    nsaa = nsaa.next_multiple_of(8) + 8;
                    ArgLoc::Stack64(nsaa - 8)
                }
            }
        })
        .collect()
}

/// A local object of the C program whose address has been handed to an external function.
/// From then on every external call may read and modify it.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Escaped {
    /// The object's private base address on the C side.
    pub base: T,
    pub size: u32,
    /// The alignment the object's type requires: the callee may rely on it.
    pub align: u32,
    /// For an object whose size is not a constant (a variable-length array, an `alloca` block):
    /// its size in bytes, the source's writes to it up to the call (`pre` is unused) and the
    /// memory that stands for its contents after the call (`post` is unused).
    pub dynamic: Option<Box<DynEscaped>>,
    pub name: String,
    /// Contents at the call: (offset, size in bytes, value).  The value is None where the C
    /// program left the bytes indeterminate (never written, padding): the binary may hold anything there.
    pub pre: Vec<(u32, u8, Option<T>)>,
    /// Contents after the call: fresh symbols shared by both sides.  Empty if the call does not return.
    pub post: Vec<(u32, u8, T)>,
    /// The object's type, where it has one (not an `alloca` block).
    pub ty: Option<u32>,
}

impl Escaped {
    /// An entry of `post` that is the value the bytes had at the call (a call of `memcpy`,
    /// `memmove` or `memset` that does not write them, see `CExec::copy_range`): the binary,
    /// whose contents there were found equal to it, keeps its own.
    pub(crate) fn kept(&self, post: &(u32, u8, T)) -> bool {
        self.pre.contains(&(post.0, post.1, Some(post.2)))
    }
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct DynEscaped {
    pub size: T,
    pub log: Vec<Write>,
    /// None if the call does not return.
    pub havoc: Option<u32>,
}

/// Where one 32-bit word of an argument is passed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WordLoc {
    Reg(u8),
    /// Offset from the stack pointer at the call.
    Stack(u32),
}

/// AAPCS32 locations of the words of each argument, given (size in bytes, needs 8-byte
/// alignment) per argument.  Covers integers and composites passed by value, which may be
/// split between registers and the stack.  `first_reg` is 1 when r0 holds the address of the
/// result (functions returning a composite larger than four bytes).
pub fn arg_words(args: &[(u32, bool)], first_reg: u8) -> Vec<Vec<WordLoc>> {
    let mut ncrn = first_reg as u32;
    let mut nsaa = 0u32;
    args.iter()
        .map(|&(size, align8)| {
            let words = size.div_ceil(4).max(1);
            if align8 {
                ncrn = ncrn.next_multiple_of(2);
            }
            let mut locs = Vec::with_capacity(words as usize);
            if ncrn < 4 && (ncrn + words <= 4 || nsaa == 0) {
                for _ in 0..words {
                    if ncrn < 4 {
                        locs.push(WordLoc::Reg(ncrn as u8));
                        ncrn += 1;
                    } else {
                        locs.push(WordLoc::Stack(nsaa));
                        nsaa += 4;
                    }
                }
            } else {
                ncrn = 4;
                if align8 {
                    nsaa = nsaa.next_multiple_of(8);
                }
                for _ in 0..words {
                    locs.push(WordLoc::Stack(nsaa));
                    nsaa += 4;
                }
            }
            locs
        })
        .collect()
}

/// An externally observable call made by the C side, to be matched by the binary.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Event {
    pub name: String,
    /// Source function and location for retrying an inlined call.
    pub(crate) origin: Option<(u32, crate::c::lex::Loc)>,
    /// Argument values and whether each is signed (for extension to register width).
    pub args: Vec<(T, bool)>,
    /// Arguments of which only some bits carry a value (words of a structure with padding):
    /// (argument index, mask of the value bits).
    pub arg_masks: Vec<(usize, u64)>,
    /// Direct callback arguments whose addresses are still ambiguous,
    /// as (index in `args`, source function).
    pub(crate) callbacks: Vec<(usize, u32)>,
    /// World memory at the time of the call.
    pub writes: Vec<Write>,
    /// In an allocator trial, all these stores are to a block that has
    /// not escaped. A later malloc preserves each side's own bytes in
    /// `kept`. The free of that block ends their lifetime (#296).
    pub(crate) private_heap: bool,
    pub epoch: u32,
    /// Symbol standing for the returned value, and its signedness.
    pub ret: Option<(T, bool)>,
    /// The second half of a 128-bit vector result (r2 and r3); `ret` is then
    /// the first half (r0 and r1).
    pub(crate) ret_high: Option<T>,
    pub noreturn: bool,
    /// Local objects reachable by the callee, in discovery order.
    pub escaped: Vec<Escaped>,
    /// The source's exposed objects once the call has been made.
    pub exposed: Vec<Exposed>,
    /// The event is an inline assembly instruction rather than a call (the name starts with
    /// `asm:`); the flag tells whether the statement clobbers memory.  Without that, world
    /// memory is neither compared nor considered changed at the event: the compiler may move
    /// ordinary stores across the statement.
    pub asm: Option<bool>,
    /// The callee may return a second time (`setjmp`): see `verify::RtLog`.
    pub returns_twice: bool,
    /// How the hard-float procedure call standard passes the arguments (see [`crate::hardfp`]).
    pub fp: FpSig,
    /// The call leaves memory of the world as it was: world memory is not replaced at the
    /// call and the snapshot id stays.  A call of a library function that writes only a
    /// range it is given, in a local (`memcpy`, `memmove`, `memset`, `strncpy`, the string
    /// copies), or that writes nothing (`c::exec::PURE_WRITES_NOTHING`, an output function
    /// given nothing to write); and a call of a function of the program whose source
    /// writes no memory (`c::results::writes_nothing`) or stores only in locals of the
    /// caller (`CExec::written_locals`).  `library` tells the two apart: only of the
    /// library's function is it known which bytes of the local it writes, all of them and
    /// without reading them (`verify::overwritten`); a function of the program may store
    /// anywhere in the local it is given, and read it.
    pub keeps_world: bool,
    /// The source body returns the known result from the arguments alone on this path.
    pub(crate) can_elide: bool,
    /// World memory that a call which otherwise may change any of it leaves as it was
    /// (a copy or fill, or `free` on an allocator trial, cannot reach a `static` whose
    /// address is never taken): (address, size) of each piece, which both sides hold after
    /// the call as they did before it. Also the private heap cells held
    /// across malloc during an allocator trial (see `private_heap`).
    pub kept: Vec<(T, u8)>,
    /// World memory the source stored to or loaded before a call of `memcpy`, `memmove`,
    /// `memset`, `strncpy` or a string copy, concatenation or formatting call into memory of
    /// the world (see `CExec::world_outside`): (address, size) of each piece, every byte of
    /// which each side holds after the call as it did before it unless the byte is in the
    /// range the call writes in (`range`), where it reads memory after the call.
    pub outside: Vec<(T, u8)>,
    /// The range of world memory such a call writes in: (start, length), the bytes
    /// [start, start + length), taken modulo 2^32 (see `CExec::string_into_world`).
    pub range: Option<(T, T)>,
    /// A copy into a non-trailing array member (base, size). Only a
    /// bound on possible secret stores, never a claim of initialization.
    pub(crate) copy_member: Option<(T, u32)>,
    /// A call of the library's `memset` into memory of the world: (destination, length,
    /// byte), what the world memory after the call holds in the range it writes (see
    /// `Mem::fill`).
    pub fill: Option<(T, T, T)>,
    /// The source gave the call a meaning of the C library (its value, what it writes, that
    /// it does not return): the binary's call rests on the code it reaches doing that.
    pub library: bool,
    /// A Rust copy or fill checked through a linked memory helper.
    pub(crate) rust_memory: bool,
    /// The call is one of the compiler's built-in function (`c::ast::Func::builtin`, the
    /// source's `__builtin_NAME`): the function the compiler documents, not the function the
    /// program may define under the plain name.  Where the binary's call reaches a
    /// definition of the program's, the result rests on that definition being the library's
    /// function (see `verify::own_definition`).
    pub(crate) builtin: bool,
    /// The value returned is a pointer into the bytes an argument points to: (the argument,
    /// the offset `o`), `ret` being that argument plus `o` (see `CExec::searched_at`).  The
    /// binary's value is the argument it passed plus `o`.
    pub(crate) ret_at: Option<(usize, T)>,
    /// How many conditions `Ctx::ub` held when the source made the call: those it holds
    /// before the call, and only those, are the source's conditions of definedness up to it
    /// (see `Ctx::ub_held`).
    pub(crate) ub_len: usize,
    /// The functions of the C library that are not the compiler's built-ins in the
    /// code that made the call (`c::ast::output_builtin` bits, of the units of every
    /// function the call was made or inlined from), and whether the options of one of those
    /// units are not known (see `verify::output_call`).
    pub(crate) builtins_off: (crate::c::ast::BuiltinMask, bool),
    /// For a call of one of those functions: the arguments that point, at a constant
    /// address, to a string of constants of the program that is no string literal (a
    /// `const` array), with the string as it is when the call is made, without its
    /// terminator.
    pub(crate) strings: Vec<(usize, Vec<u8>)>,
    /// For a call of the library's `strcat`: the length of the string at its destination
    /// when the call is made, where the path shows it (`CExec::string_end`).  The binary may
    /// call `strcpy` to that end (see `verify::appended_at`).
    pub(crate) appends_at: Option<u64>,
    /// For a call of the library's `strcat` that appends a string literal to a string the
    /// path's own bytes do not give the length of (`CExec::literal_append`): a symbol for
    /// that length, the value `strlen` of the destination has when the call is made, and the
    /// characters of the literal, without its terminator.  The event stands for the reading
    /// of the destination alone; the characters are stored by the source after it.
    pub(crate) appends: Option<(T, Vec<u8>)>,
    /// The registers the unit of the function under verification keeps for GNU file-scope
    /// register variables, each with the value it had when that function was entered:
    /// (register, value).  The code a call reaches may read such a variable, which is the
    /// register as the caller leaves it, and the function's own source assigns none (the
    /// front end reads no assignment of one): the binary makes the same call only with each
    /// of these registers as its own code found it (see `CExec::call_registers`).
    pub(crate) regs: Vec<(u8, T)>,
}

impl Event {
    /// One core register per argument, starting at r0.
    pub(crate) fn plain_register_args(&self, ctx: &Ctx) -> bool {
        self.args.len() <= 4
            && self.args.iter().all(|a| ctx.tm.width(a.0) <= 32)
            && !self.fp.variadic
            && !self.fp.unmodelled
            && self.fp.groups.len() == self.args.len()
            && self.fp.groups.iter().all(|g| *g == (1, None))
    }

    /// For path-equal arguments, require a direct call with no additional
    /// register inputs and a result that the binary can reuse in r0.
    pub(crate) fn plain_pure_call(&self, ctx: &Ctx) -> bool {
        !self.library
            && !self.builtin
            && self.regs.is_empty()
            && self.fp.ret.is_none()
            && self.ret.is_some_and(|(r, _)| ctx.tm.width(r) <= 32)
            && self.plain_register_args(ctx)
    }
}

/// What the hard-float calling convention needs to know about a call beyond the argument words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FpSig {
    /// Per C argument: the number of entries of `Event::args` it occupies and, for a
    /// floating-point value or homogeneous floating-point aggregate, (element bits, count);
    /// for a vector in a D or Q register, `hardfp::vector_class`.
    pub groups: Vec<(usize, Option<(u8, u8)>)>,
    /// The callee takes variable arguments: the base convention applies to everything.
    pub variadic: bool,
    /// The result is a floating-point value or homogeneous aggregate: (element bits, count).
    pub ret: Option<(u8, u8)>,
    /// An argument or the result is a union containing floating point (not modelled).
    pub unmodelled: bool,
    /// Why, where it is not that union: a vector whose convention is not known.
    pub(crate) unmodelled_why: Option<&'static str>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Conditions asked of the solver only once a counterexample breaks one (`Ctx::lazy`):
    /// what follows with them is proved, a counterexample satisfies them all, and a path they
    /// contradict has no input, though the path condition alone has some.
    #[test]
    fn conditions_held_back() {
        let mut ctx = Ctx::new(Limits::default());
        let p = ctx.tm.sym("p", 32);
        let q = ctx.tm.sym("q", 32);
        // The path: q == 3 * p (no goal below mentions p).
        let three = ctx.tm.konst(32, 3);
        let p3 = ctx.tm.mul(p, three);
        let rel = ctx.tm.eq(q, p3);
        ctx.pc.push(rel);
        // A store at p misses six pieces of 16 bytes at 0x1000, 0x1100, ...
        let pieces: Vec<u64> = (0..6).map(|i| 0x1000 + 0x100 * i).collect();
        for &lo in &pieces {
            let c = lo.wrapping_neg() & 0xffff_ffff;
            let off = ctx.tm.add_const(p, c);
            let n = ctx.tm.konst(32, 16);
            let inside = ctx.tm.ult(off, n);
            let ok = ctx.tm.not(inside);
            ctx.mark_lazy(ok, Some((p, c, 16)));
            ctx.ub.push(ok);
        }
        let all_hold = |ctx: &Ctx, env: &Env| {
            let mut memo = HashMap::new();
            (ctx.pc.iter().chain(&ctx.ub)).all(|&f| ctx.tm.eval(f, env, &mut memo) == 1)
        };
        // q is not 3 * an address inside the fourth piece: true only with its condition.
        for k in [0u64, 7, 15] {
            let bad = ctx.tm.konst(32, (3 * (0x1300 + k)) & 0xffff_ffff);
            let g = ctx.tm.ne(q, bad);
            assert!(ctx.check(g).is_ok(), "offset {k}");
        }
        // Just past it, nothing says so: the counterexample satisfies every condition.
        let past = ctx.tm.konst(32, 3 * 0x1310);
        let g = ctx.tm.ne(q, past);
        match ctx.check(g) {
            Err(Some(env)) => {
                assert!(all_hold(&ctx, &env));
                assert_eq!(ctx.tm.eval(g, &env, &mut HashMap::new()), 0);
            }
            r => panic!("not refuted: {:?}", r.map_err(|e| e.is_some())),
        }
        // A model of the path is a model of every condition.
        let f = ctx.tm.fals();
        match ctx.check(f) {
            Err(Some(env)) => assert!(all_hold(&ctx, &env)),
            r => panic!("no model: {:?}", r.map_err(|e| e.is_some())),
        }
        assert!(ctx.model_consistent());
        // A path that lands the store in the fifth piece has no input.
        let at = ctx.tm.konst(32, (3 * 0x1404) & 0xffff_ffff);
        let pin = ctx.tm.eq(q, at);
        ctx.pc.push(pin);
        assert!(ctx.check(f).is_ok());
        assert!(!ctx.model_consistent());
    }

    /// Exiting on a unit increment pins the index to the bound
    /// only when the path already knows the index was below it.
    #[test]
    fn unit_increment_exit() {
        for (guarded, step, scope) in [(true, 1, 1), (false, 1, 1), (true, 2, 1), (true, 1, 0)] {
            let mut ctx = Ctx::new(Limits::default());
            ctx.order_scope = scope;
            let x = ctx.tm.sym("x", 32);
            let end = ctx.tm.sym("end", 32);
            if guarded {
                let guard = ctx.tm.ult(x, end);
                ctx.pc.push(guard);
            }
            let next = ctx.tm.add_const(x, step);
            let cond = ctx.tm.ult(next, end);
            ctx.decisions.push(false);
            assert!(matches!(ctx.branch(cond), Ok(false)));
            let equal = ctx.tm.eq(next, end);
            if scope == 0 {
                let exit = ctx.tm.not(cond);
                assert!(ctx.pc.contains(&exit));
            } else if guarded && step == 1 {
                assert!(ctx.under_equalities(equal));
            } else {
                assert!(matches!(ctx.check(equal), Err(Some(_))));
            }
        }
    }

    /// What the conditions say outright is put into the goal (`Ctx::under_equalities`), and
    /// only what they say: the same goals with the relation one off are not proved.
    #[test]
    fn equalities_of_the_conditions() {
        let mut ctx = Ctx::new(Limits::default());
        let x = ctx.tm.sym("x", 32);
        let y = ctx.tm.sym("y", 32);
        let z = ctx.tm.sym("z", 32);
        let five = ctx.tm.konst(32, 5);
        // The path says x - y == 3; a condition for defined behaviour says z <u 10 and more.
        let d = ctx.tm.sub(x, y);
        let three = ctx.tm.konst(32, 3);
        let rel = ctx.tm.eq(d, three);
        ctx.pc.push(rel);
        let ten = ctx.tm.konst(32, 10);
        let small = ctx.tm.ult(z, ten);
        let nz = ctx.tm.ne(z, five);
        let both = ctx.tm.and(small, nz);
        ctx.ub.push(both);
        let reads = |ctx: &mut Ctx, k: u64| {
            let a = ctx.tm.mul(x, five);
            let yk = ctx.tm.add_const(y, k);
            let b = ctx.tm.mul(yk, five);
            let la = ctx.tm.load(0, a, 4);
            let lb = ctx.tm.load(0, b, 4);
            ctx.tm.eq(la, lb)
        };
        let g = reads(&mut ctx, 3);
        assert!(ctx.under_equalities(g));
        assert!(ctx.check(g).is_ok());
        let g = reads(&mut ctx, 2);
        assert!(!ctx.under_equalities(g));
        assert!(matches!(ctx.check(g), Err(Some(_))));
        // A choice the conditions settle.
        let (a, b) = (ctx.tm.sym("a", 32), ctx.tm.sym("b", 32));
        let pick = ctx.tm.ite(small, a, b);
        let g = ctx.tm.eq(pick, a);
        assert!(ctx.under_equalities(g));
        assert!(ctx.check(g).is_ok());
        let g = ctx.tm.eq(pick, b);
        assert!(!ctx.under_equalities(g));
        assert!(matches!(ctx.check(g), Err(Some(_))));
        // Not the conditions of the compilers' model.
        let w = ctx.tm.sym("w", 32);
        let zero = ctx.tm.konst(32, 0);
        let wz = ctx.tm.eq(w, zero);
        ctx.assume_model(wz).unwrap();
        let pick = ctx.tm.ite(wz, a, b);
        let g = ctx.tm.eq(pick, a);
        assert!(!ctx.under_equalities(g));
    }

    /// An equality of a sum of several terms puts in, for a symbol or read in it once that no
    /// other term of the sum contains, the rest of the sum (an object's address as the
    /// binary's frame gives it): a read there is the read at that address, and not the one
    /// a byte off.  A symbol that another term of the sum reads through is not replaced.
    #[test]
    fn equalities_of_longer_sums() {
        let mut ctx = Ctx::new(Limits::default());
        let sp = ctx.tm.sym("sp", 32);
        let n = ctx.tm.sym("n", 32);
        let a = ctx.tm.sym("a", 32);
        // sp - a - 8*n == 0x30
        let m = crate::term::mask(32);
        let eight = ctx.tm.konst(32, 8);
        let n8 = ctx.tm.mul(n, eight);
        let s = ctx.tm.mk_sum(32, vec![(sp, 1), (a, m), (n8, m)], 0);
        let k = ctx.tm.konst(32, 0x30);
        let rel = ctx.tm.eq(s, k);
        ctx.pc.push(rel);
        let reads = |ctx: &mut Ctx, off: u64| {
            let pa = ctx.tm.add_const(a, 8);
            let fr = ctx.tm.sub(sp, n8);
            let pb = ctx.tm.add_const(fr, (0x28u64.wrapping_neg() + off) & m);
            let la = ctx.tm.load(0, pa, 4);
            let lb = ctx.tm.load(0, pb, 4);
            ctx.tm.eq(la, lb)
        };
        let g = reads(&mut ctx, 0);
        assert!(ctx.under_equalities(g));
        assert!(ctx.check(g).is_ok());
        let g = reads(&mut ctx, 1);
        assert!(!ctx.under_equalities(g));
        assert!(matches!(ctx.check(g), Err(Some(_))));
        // b + mem[b] - c == 0: b is in another term, c is replaced by b + mem[b].
        let mut ctx = Ctx::new(Limits::default());
        let b = ctx.tm.sym("b", 32);
        let c = ctx.tm.sym("c", 32);
        let lbb = ctx.tm.load(0, b, 4);
        let s = ctx.tm.mk_sum(32, vec![(b, 1), (lbb, 1), (c, m)], 0);
        let zero = ctx.tm.konst(32, 0);
        let rel = ctx.tm.eq(s, zero);
        ctx.pc.push(rel);
        let bl = ctx.tm.add(b, lbb);
        let g = ctx.tm.eq(c, bl);
        assert!(ctx.under_equalities(g));
        let one = ctx.tm.add_const(bl, 1);
        let g = ctx.tm.eq(c, one);
        assert!(!ctx.under_equalities(g));
        assert!(matches!(ctx.check(g), Err(Some(_))));
    }

    #[test]
    fn a_source_load_can_expire_while_finding_the_rest_of_a_partial_store() {
        for private in [false, true] {
            let mut ctx = Ctx::new(Limits::default());
            let mut mem = Mem::default();
            let base = if private {
                ctx.private_base("local")
            } else {
                ctx.tm.konst(32, 0x2000_0000)
            };
            let word = ctx.tm.konst(32, 0x1234_5678);
            let next = ctx.tm.add_const(base, 1);
            let byte = ctx.tm.konst(8, 0xab);
            ctx.mem_write(&mut mem, base, 4, word);
            ctx.mem_write(&mut mem, next, 1, byte);
            let mut init = |_: &mut Ctx, _, _| panic!("the stores supply every byte");

            // The outer read finds the byte. The recursive read for the
            // other three bytes reaches the clock check at entry zero.
            ctx.deadline = Some(std::time::Instant::now());
            let before = ctx.log_scans;
            let (read, struck) = crate::timing::clocked(|| ctx.try_mem_read(&mem, base, 4, &mut init));
            assert!(struck && matches!(read, Err(Stop::Truncated(why)) if why == "time limit"));
            assert_eq!(ctx.log_scans - before, 1);

            // A snapshot still gets all the bytes. Without a deadline the
            // instruction's work limit is checked at its usual boundary.
            let snapshot = ctx.mem_read(&mem, base, 4, &mut init);
            assert_eq!(ctx.tm.as_const(snapshot), Some(0x1234_ab78));
            ctx.deadline = None;
            ctx.work_limit = 0;
            assert_eq!(ctx.try_mem_read(&mem, base, 4, &mut init).unwrap(), snapshot);
            assert!(matches!(ctx.check_deadline(), Err(Stop::Truncated(why)) if why == "work limit"));
        }
    }

    /// A source-side fact excludes a pointer from the exposed stack slot.
    /// Reuse the same guard in certified mode. Without the fact, both the
    /// value in the slot and the ordinary world read must remain possible.
    #[test]
    fn exposed_read_uses_alias_guard() {
        let mut ctx = Ctx::new(Limits::default());
        ctx.prover = crate::bv::Prover::configured(false, true);
        let sp = ctx.private_base("SP0");
        let base = ctx.tm.add_const(sp, 0xffff_fff0);
        let alias = ctx.private_base("&local");
        let mut mem = Mem::default();
        let byte = ctx.tm.konst(8, 42);
        ctx.mem_write(&mut mem, base, 1, byte);
        mem.exposed.push(Exposed {
            base,
            size: 1,
            dyn_size: None,
            since: 1,
            since_event: 1,
            alias: Some(alias),
            old: Vec::new(),
        });
        ctx.pc.push(ctx.tm.eq(base, alias));
        let a = ctx.tm.sym("a", 32);
        let p = ctx.tm.load(1, a, 4);
        let mut init = |ctx: &mut Ctx, _: T, _: u8| ctx.tm.konst(8, 7);
        let world = init(&mut ctx, p, 1);
        let offset = ctx.tm.sub(p, alias);
        let size = ctx.tm.konst(32, 1);
        let inside = ctx.tm.ult(offset, size);
        ctx.pc.push(ctx.tm.not(inside));
        let calls = ctx.prover.counters().1;
        assert_eq!(ctx.mem_read(&mem, p, 1, &mut init), world);
        assert_eq!(ctx.prover.counters().1, calls);
        ctx.pc.pop();
        let got = ctx.mem_read(&mem, p, 1, &mut init);
        let expected = ctx.tm.ite(inside, byte, world);
        let same = ctx.tm.eq(got, expected);
        assert!(ctx.implied(same));
        for possible in [byte, world] {
            let other = ctx.tm.ne(got, possible);
            assert!(matches!(ctx.check(other), Err(Some(_))));
        }
    }

    /// A read after stores through pointers of unknown target yields what a plain byte array
    /// holds after the same stores: of a fixed address, with the path split on where the
    /// stores land (`Ctx::alias_split`; the paths cover every input once), and without the
    /// split, of a fixed address or through a pointer (the choices `read_log` makes).
    /// Pointers are drawn near the address read, so that every way of landing is taken.
    #[test]
    fn reads_what_memory_holds() {
        let mut seed = 0x1234_5678_9abc_def1u64;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) % n
        };
        const BASE: u64 = 0x2000_0080;
        for case in 0..1200 {
            let mut ctx = Ctx::new(Limits::default());
            // Split; not split; through a pointer.
            let mode = case % 3;
            ctx.split_aliases = mode == 0;
            // The pointers are read from the bytes at BASE and BASE + 4, some of which the
            // program reads again (the case `alias_split` splits on).
            let ps: Vec<T> = (0..2u64)
                .map(|i| {
                    let a = ctx.tm.konst(32, BASE + 4 * i);
                    ctx.tm.load(0, a, 4)
                })
                .collect();
            // Stores: (pointer index or none for a fixed address, offset, size, value symbol).
            let mut ops: Vec<(Option<usize>, u64, u8, T)> = Vec::new();
            for k in 0..1 + next(4) {
                let size = [1u8, 2, 4][next(3) as usize];
                let val = ctx.tm.sym(&format!("v{case}_{k}"), size * 8);
                if next(3) == 0 {
                    ops.push((None, BASE + next(10), size, val));
                } else {
                    ops.push((Some(next(2) as usize), next(3), size, val));
                }
            }
            let rsize = [1u8, 2, 4][next(3) as usize];
            let (rp, roff) = (next(2) as usize, next(3));
            let raddr = BASE + next(10);
            let at = if mode == 2 {
                ctx.tm.add_const(ps[rp], roff)
            } else {
                ctx.tm.konst(32, raddr)
            };
            // Every path of the split, with what the read yields there.
            let mut leaves: Vec<(Vec<T>, T)> = Vec::new();
            ctx.decisions.clear();
            loop {
                ctx.restart(&[]);
                let mut mem = Mem::default();
                for &(p, off, size, val) in &ops {
                    let a = match p {
                        Some(i) => ctx.tm.add_const(ps[i], off),
                        None => ctx.tm.konst(32, off),
                    };
                    ctx.mem_write(&mut mem, a, size, val);
                }
                ctx.alias_split(&mem.world, at, rsize).expect("no limit is reached");
                let v = ctx.mem_read(&mem, at, rsize, &mut |ctx: &mut Ctx, a: T, s: u8| ctx.tm.load(0, a, s));
                leaves.push((ctx.pc.clone(), v));
                if !ctx.next_path() {
                    break;
                }
            }
            // (At most 8 ways for each of the two pointers to land: the stores through one
            // pointer are placed together once one of them is.)
            assert!(leaves.len() <= 81, "case {case}: {} paths", leaves.len());
            for trial in 0..30 {
                let mut env = Env {
                    seed: 0x9e37 + trial,
                    ..Default::default()
                };
                for i in 0..ps.len() as u64 {
                    let v = if next(4) == 0 {
                        next(1 << 32)
                    } else {
                        BASE - 4 + next(16)
                    };
                    for k in 0..4 {
                        env.mem.insert((0, BASE + 4 * i + k), (v >> (8 * k)) as u8);
                    }
                }
                for &(_, _, _, val) in &ops {
                    let Node::Sym(id) = *ctx.tm.node(val) else {
                        unreachable!()
                    };
                    env.syms.insert(id, next(1 << 32));
                }
                let mut memo = HashMap::new();
                let raddr = if mode == 2 {
                    ctx.tm.eval(at, &env, &mut memo)
                } else {
                    raddr
                };
                // The reference: initial memory, then the stores in order, byte by byte.
                let mut bytes: Vec<u64> = (0..rsize as u64)
                    .map(|k| {
                        let a = ctx.tm.konst(32, raddr.wrapping_add(k) & 0xffff_ffff);
                        let l = ctx.tm.load(0, a, 1);
                        ctx.tm.eval(l, &env, &mut memo)
                    })
                    .collect();
                for &(p, off, size, val) in &ops {
                    let a = match p {
                        Some(i) => ctx.tm.eval(ps[i], &env, &mut memo).wrapping_add(off) & 0xffff_ffff,
                        None => off,
                    };
                    let v = ctx.tm.eval(val, &env, &mut memo);
                    for j in 0..size as u64 {
                        let b = a.wrapping_add(j) & 0xffff_ffff;
                        let k = b.wrapping_sub(raddr) & 0xffff_ffff;
                        if k < rsize as u64 {
                            bytes[k as usize] = v >> (8 * j) & 0xff;
                        }
                    }
                }
                let want = bytes.iter().enumerate().fold(0u64, |acc, (k, b)| acc | b << (8 * k));
                let taken: Vec<&(Vec<T>, T)> = leaves
                    .iter()
                    .filter(|(pc, _)| pc.iter().all(|&c| ctx.tm.eval(c, &env, &mut memo) == 1))
                    .collect();
                assert_eq!(taken.len(), 1, "case {case}: the input takes {} paths", taken.len());
                let got = ctx.tm.eval(taken[0].1, &env, &mut memo);
                assert_eq!(got, want, "case {case}: read {rsize}@{raddr:#x} after {ops:?}");
            }
        }
    }

    /// Read across a run of byte stores between two wider writes. The write
    /// and read addresses can alias in any alignment, including across zero.
    #[test]
    fn consecutive_byte_stores() {
        check_consecutive_byte_stores(false);
        check_consecutive_byte_stores(true);
    }

    fn check_consecutive_byte_stores(conditional: bool) {
        let mut ctx = Ctx::new(Limits::default());
        let mut mem = Mem::default();
        let p = ctx.tm.sym("p", 32);
        let q = ctx.tm.sym("q", 32);
        let r = ctx.tm.sym("r", 32);
        let cond = ctx.tm.sym("write", 1);
        let word = ctx.tm.konst(32, 0x33332211);
        ctx.mem_write(&mut mem, p, 4, word);
        for i in 1..=4 {
            let at = ctx.tm.add_const(p, i);
            let mut byte = ctx.tm.konst(8, 0xa0 + i);
            if i == 2 || i == 3 {
                // Equal bytes, with a different byte on each side. Exercise
                // both the packed constant and the symbolic copy cases.
                let old = ctx.tm.extract(word, 8 * i as u8, 8);
                let new = ctx.tm.konst(8, 0xaa);
                byte = if conditional { ctx.tm.ite(cond, new, old) } else { new };
            }
            ctx.mem_write(&mut mem, at, 1, byte);
        }
        let half = ctx.tm.konst(16, 0xffee);
        ctx.mem_write(&mut mem, q, 2, half);
        for size in [1, 2, 4] {
            let read = ctx.mem_read(&mem, r, size, &mut |ctx, _, s| ctx.tm.konst(s * 8, 0));
            for base in [0x1000_u32, 0xffff_fffe] {
                for enabled in [false, true] {
                    for last in [1, 3, 5] {
                        let byte = if !conditional || enabled { 0xaa } else { 0x33 };
                        let mut bytes = [0x11u8, 0xa1, byte, byte, 0xa4, 0, 0];
                        bytes[last..last + 2].copy_from_slice(&[0xee, 0xff]);
                        for off in -3..=7 {
                            let mut env = Env::default();
                            for (term, value) in [
                                (p, base),
                                (q, base.wrapping_add(last as u32)),
                                (r, base.wrapping_add_signed(off)),
                                (cond, enabled as u32),
                            ] {
                                let Node::Sym(id) = *ctx.tm.node(term) else {
                                    unreachable!()
                                };
                                env.syms.insert(id, value as u64);
                            }
                            let want = (0..size).fold(0u64, |v, i| {
                                let b = bytes.get((off + i as i32) as usize).copied().unwrap_or(0);
                                v | (b as u64) << (8 * i)
                            });
                            assert_eq!(ctx.tm.eval(read, &env, &mut HashMap::new()), want);
                        }
                    }
                }
            }
        }
    }

    /// A path from a start of `scope` through evaluations of the expressions `sites`, each
    /// where the other order could be told apart, with no branch on the way: the orders.
    fn order_path(ctx: &mut Ctx, scope: u64, sites: &[usize]) -> Vec<bool> {
        ctx.restart(&[]);
        ctx.order_scope = scope;
        let mut out = Vec::new();
        for &site in sites {
            let (other, i) = ctx.order_point(ORDER_ASSIGN, site);
            ctx.order_noted(ORDER_ASSIGN, i);
            out.push(other);
        }
        out
    }

    /// Once an expression is turned round, a difference on a path through it and another
    /// one is put down to the last evaluation of the other (not turned round yet), not to a
    /// later evaluation of the first, which would turn that one back.
    #[test]
    fn a_new_expression_is_turned_round_first() {
        let mut ctx = Ctx::new(Limits::default());
        let (a, b) = (100, 200);
        assert_eq!(order_path(&mut ctx, 0, &[a]), [false]);
        assert!(ctx.turn_order().is_some());
        assert_eq!(order_path(&mut ctx, 0, &[a, b, a]), [true, false, true]);
        assert_eq!(
            ctx.turn_order().and_then(|t| t.pref).map(|p| (p.site, p.n)),
            Some((b, 1))
        );
        assert_eq!(order_path(&mut ctx, 0, &[a, b, a]), [true, true, true]);
    }

    /// What is turned round between `orders` and `set_orders` is dropped, but for the turns
    /// given back.
    #[test]
    fn orders_put_back() {
        let mut ctx = Ctx::new(Limits::default());
        let (a, b) = (100, 200);
        let saved = ctx.orders();
        // A step (another start) turns `a` round, then a path from the entry turns `b`.
        order_path(&mut ctx, 7, &[a]);
        assert!(ctx.turn_order().is_some());
        order_path(&mut ctx, 0, &[b]);
        let kept = ctx.turn_order().expect("b turned round");
        // (Every evaluation of an expression from elsewhere than where it was turned round.)
        assert_eq!(order_path(&mut ctx, 0, &[b, a]), [true, true]);
        ctx.set_orders(saved, vec![kept]);
        assert_eq!(order_path(&mut ctx, 0, &[b, a]), [true, false]);
        assert_eq!(ctx.order_flips.len(), 1);
        assert_eq!(ctx.order_prefs.len(), 1);
    }
}
