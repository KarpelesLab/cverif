//! Constant-time verification of the machine code of marked functions.
//!
//! A function marked `cverif_constant_time` (or named with `--constant-time`) must execute in
//! a time that does not depend on its secrets: the parameters and objects marked
//! `cverif_secret`.  Its machine code is executed symbolically anyway, for the equivalence
//! proof; on every path the hooks here prove, for the *binary*, that
//!
//! 1. every branch condition (conditional branches, compare-and-branch, the conditions of
//!    instructions in IT blocks, table branches, computed jumps and calls) is independent of
//!    the secrets, except that an instruction of an IT block whose condition does depend on
//!    them is accepted when it is single-cycle data processing on the core (it is then
//!    executed as a select, not as a fork of the path);
//! 2. every load and store address is independent of the secrets;
//! 3. no instruction whose latency depends on its operands gets an operand that depends on the
//!    secrets (`SDIV`/`UDIV`, and the long multiplies of the Cortex-M3);
//! 4. a call passes secrets only to a function that is itself constant time with respect to
//!    the parameters receiving them, or to `memcpy`/`memmove`/`memset` (contents only), and
//!    leaves no secret in memory the callee can read unless the callee is constant time with
//!    all of memory secret.  A callee whose code is in the image is checked for exactly that,
//!    with the secrets the call gives it (see [`Checker::call_body_public`]; the driver checks it,
//!    `verify::ct_hooks::ct_auto`).
//!
//! "Independent" is proved exactly, by self-composition: a second copy of every secret input
//! is made (secret symbols renamed, secret memory read from a memory of its own) and the term
//! is proved equal to its copy under the path condition.  Since every earlier branch of the
//! binary was proved independent, both copies follow the same path.  The path condition also
//! holds the source's branch decisions, which may depend on secrets: they constrain the first
//! copy only, which is what the binary's path, shared by both, allows.
//!
//! What is secret: the value of a secret parameter that is not a pointer; for a secret
//! pointer, every byte loaded through an address computed from it (the pointer value itself
//! is public); the contents of a secret object; what is computed from these, including what
//! the function stores and loads back (the terms carry it); after a call that was given
//! secrets, its results, and all of memory unless the callee is checked not to store secrets
//! outside its frame (see [`Checker::clean_results`]).  Everything else is public: in particular a public
//! pointer is assumed not to point into secret memory.

use crate::c::ast::Program;
use crate::image::{Image, SymKind};
use crate::sym::{Ctx, UNINIT_EPOCH};
use crate::term::{Env, Node, T};
use crate::thumb::arch::{Arch, Core, Profile};
use crate::thumb::decode::Op;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

/// What the command line marks, for code whose source cannot carry the attributes.  The core
/// whose timing applies is the image's ([`crate::thumb::arch::Profile`]: build attributes, or
/// `--cpu` / `--fpu`).
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Options {
    /// `--constant-time FUNC[:p,*q,...]`: the function and its secret parameters, by name or
    /// position: `p` its value, `*q` the memory it points to.
    pub funcs: Vec<(String, Vec<String>)>,
    /// `--secret OBJECT`: an object whose contents are secret.
    pub secrets: Vec<String>,
    /// `--public NAME`: memory that never holds a value that depends on the secrets (an
    /// assumption the results name): an object, `TYPE.MEMBER`, a structure or union `TYPE`
    /// as a whole, or `FUNC:*PARAM`, the memory a pointer parameter points to.
    pub public: Vec<String>,
    /// `--no-ct-callees`: a function with code in the image that is given secrets is not
    /// checked as constant time for them; the call is then a violation unless the callee is
    /// marked (the behaviour before such callees were checked).
    pub no_callees: bool,
}

/// The timing model that applies to a core.  Taken from the cycle tables of the Technical
/// Reference Manuals where they exist (see "Timing model" in `docs/constant-time.md` for the
/// documents and what in them was checked); where nothing documents an instruction as taking a
/// fixed time, it is taken to depend on its operands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Timing {
    /// ARMv6-M: Cortex-M0, M0+, M1.
    V6m,
    M3,
    M4,
    M7,
    /// ARMv7E-M without the core recorded: a Cortex-M4 or an M7 (both rules apply).
    V7em,
    /// ARMv8-M Baseline: Cortex-M23.
    M23,
    /// ARMv8-M Mainline: Cortex-M33, M35P.
    M33,
    Unknown,
}

/// What kind of floating-point instruction: division and square root, or other arithmetic
/// (including conversions and comparisons).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FpKind {
    DivSqrt,
    Arith,
}

impl Timing {
    pub fn of(p: &Profile) -> Timing {
        match (p.core, p.arch) {
            (Some(Core::M4), _) => Timing::M4,
            (Some(Core::M7), _) => Timing::M7,
            (_, Some(Arch::V6M)) => Timing::V6m,
            (_, Some(Arch::V7M)) => Timing::M3,
            (_, Some(Arch::V7EM)) => Timing::V7em,
            (_, Some(Arch::V8MBase)) => Timing::M23,
            (_, Some(Arch::V8MMain)) => Timing::M33,
            (_, None) => Timing::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Timing::V6m => "Cortex-M0/M0+/M1",
            Timing::M3 => "Cortex-M3",
            Timing::M4 => "Cortex-M4",
            Timing::M7 => "Cortex-M7",
            Timing::V7em => "Cortex-M4 or M7 (the binary records only ARMv7E-M; --cpu says which)",
            Timing::M23 => "Cortex-M23",
            Timing::M33 => "Cortex-M33",
            Timing::Unknown => "unknown core",
        }
    }

    /// Why SDIV/UDIV take a time that depends on their operands on this core.
    fn div_latency(self) -> Option<&'static str> {
        Some(match self {
            // ARMv6-M has no divide instruction (the core traps it).
            Timing::V6m => return None,
            Timing::M3 => "2 to 12 cycles: the divide finishes early when dividend and divisor are close in size",
            Timing::M4 => "2 to 12 cycles, depending on the values of the operands",
            Timing::M23 => "17 or 34 cycles (a build option), not documented as independent of the operands",
            Timing::M7 | Timing::V7em | Timing::M33 | Timing::Unknown => {
                "a number of cycles that nothing documents as fixed"
            }
        })
    }

    /// Why UMULL/SMULL/UMLAL/SMLAL take a time that depends on their operands.
    fn mul_long_latency(self) -> Option<&'static str> {
        Some(match self {
            Timing::M3 => "3 to 7 cycles: operands below 64K in magnitude finish early",
            // One cycle (Cortex-M4 TRM, table 3-1); ARMv6-M and ARMv8-M Baseline lack them.
            Timing::M4 | Timing::V6m | Timing::M23 => return None,
            Timing::M7 | Timing::V7em | Timing::M33 | Timing::Unknown => {
                "a number of cycles that nothing documents as fixed"
            }
        })
    }

    /// Why a floating-point instruction of this kind takes a time that depends on its operands.
    /// On the Cortex-M4 every FPv4-SP instruction has a fixed cycle count, VDIV and VSQRT 14,
    /// and subnormal operands are processed in hardware (TRM, table 7-1 and 7.2.4).
    pub fn fp_latency(self, kind: FpKind) -> Option<&'static str> {
        match self {
            Timing::M4 => None,
            _ => Some(match kind {
                FpKind::DivSqrt => "a number of cycles that nothing documents as fixed (division and square root)",
                FpKind::Arith => {
                    "a number of cycles that nothing documents as fixed (subnormal operands may take longer)"
                }
            }),
        }
    }

    /// May an instruction of an IT block whose condition depends on secrets be this one: an
    /// instruction that takes one cycle executed (and one skipped), and has no effect but on
    /// registers and flags?  A load takes two cycles, a branch refills the pipeline.
    pub fn single_cycle(self, op: &Op) -> bool {
        if matches!(self, Timing::V6m | Timing::M23) {
            return false; // no IT blocks
        }
        match *op {
            Op::Dp { rd, .. } => rd != Some(15),
            Op::ShiftReg { rd, .. }
            | Op::Movt { rd, .. }
            | Op::Adr { rd, .. }
            | Op::Extend { rd, .. }
            | Op::Bfi { rd, .. }
            | Op::Bfc { rd, .. }
            | Op::Bfx { rd, .. }
            | Op::Clz { rd, .. }
            | Op::Rbit { rd, .. }
            | Op::Rev { rd, .. }
            | Op::Rev16 { rd, .. }
            | Op::Revsh { rd, .. }
            | Op::Sat { rd, .. } => rd != 15,
            Op::Nop => true,
            // MUL: one cycle on the M3 and the M4 (their tables); MLA/MLS take two on the M3.
            Op::Mul { rd, .. } => rd != 15 && matches!(self, Timing::M3 | Timing::M4),
            // Every multiply takes one cycle on the M4 (tables 3-1 and 3-2).
            Op::Mla { rd, .. } | Op::Mls { rd, .. } | Op::MulHalves { rd, .. } => rd != 15 && self == Timing::M4,
            Op::MulLong { rdlo, rdhi, .. } | Op::Umaal { rdlo, rdhi, .. } => {
                rdlo != 15 && rdhi != 15 && self == Timing::M4
            }
            _ => false,
        }
    }
}

/// The marks of one parameter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Mark {
    /// The value is secret.
    pub value: bool,
    /// The memory it points to is secret.
    pub pointee: bool,
    /// Where the caller may leave secrets in memory ([`Need::memory`], [`Need::places`],
    /// or this pointer's own mark), the 4-byte words that hold public values (bit `j`: bytes
    /// `4j` to `4j + 3`), as the caller's memory shows them at the call (see
    /// [`Checker::public_words`]).
    pub public_words: u64,
    // The next 64 words, tracked internally for large contexts (#74).
    pub(crate) public_high: u64,
}

impl Mark {
    fn public_mask(self) -> StoreMask {
        (self.public_high as StoreMask) << PUBLIC_WORDS | self.public_words as StoreMask
    }

    fn covers(self, o: Mark) -> bool {
        (self.value || !o.value) && (self.pointee || !o.pointee)
    }
}

/// The secrets a call gives a function with code in the image: per parameter, whether its
/// value and whether the memory it points to are secret, and whether the callee may find
/// secrets anywhere in memory (the caller stored some where the callee can read them, or an
/// earlier call that was given secrets may have).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Need {
    pub marks: Vec<Mark>,
    pub memory: bool,
    /// Without [`Need::memory`]: the 4-byte words of memory, by address (a multiple of 4),
    /// that may hold secrets the callers left there at fixed places (see
    /// [`Checker::secret_words_in_memory`]); the callee is checked with those words secret in
    /// each snapshot of memory, except for words the callers showed public behind a
    /// parameter ([`Mark::public_words`]) or the callee overwrote with public values.
    /// At most [`PLACE_WORDS`] of them; beyond, [`Need::memory`].
    pub places: BTreeSet<u32>,
    /// The registers that may hold secrets at the call while carrying none of the callee's
    /// parameters (a value the caller keeps, what an earlier call given secrets left), as a
    /// mask (see [`reg_bit`]): the callee is checked with them secret at its entry (see
    /// [`Spec::checker_with`]).
    pub regs: u64,
    /// What every call this need stands for shows of the arguments it passes (see
    /// [`Facts`]); `None` where some call shows nothing (the default, and what a need from
    /// anything but [`Checker::call_body_facts`] carries).  The callee is checked with them
    /// assumed at its entry.
    pub facts: Option<Facts>,
}

/// What a call shows of its arguments and of internal pointer objects read at the
/// entry to its callee. `spans[i] = (lo, n)` says that none of the `n` addresses
/// `a + lo`, `a + lo + 1`, ..., `a + lo + n - 1` is 0, computed modulo 2^32 from the value `a`
/// of argument `i` (`n` below 2^32): the run of addresses neither is nor wraps around through
/// address 0 (see [`Checker::call_body_facts`] for where a call shows one).  A sub-run of such
/// a run is one too, so what several calls show together is, per argument, the run all of
/// theirs contain (see [`Facts::meet`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Facts {
    pub spans: BTreeMap<usize, (i64, u64)>,
    /// Addresses of pointer words the caller shows hold public values
    /// at the call. This says nothing about what they point to (#74).
    pub(crate) public_slots: BTreeSet<u32>,
    /// Each caller passes either a fresh private output that the function
    /// only borrows, or a null pointer. No other argument reaches it.
    /// The size is the minimum over all non-null calls.
    pub(crate) private_outputs: BTreeMap<usize, u32>,
}

impl Facts {
    /// What both `self` and `o` show: per argument, the run of addresses both runs contain.
    pub fn meet(&self, o: &Facts) -> Facts {
        let mut spans = BTreeMap::new();
        for (&i, &(lo, n)) in &self.spans {
            let Some(&(lo2, n2)) = o.spans.get(&i) else { continue };
            let a = lo.max(lo2);
            let b = (lo + n as i64).min(lo2 + n2 as i64);
            if b > a {
                spans.insert(i, (a, (b - a) as u64));
            }
        }
        let public_slots = self.public_slots.intersection(&o.public_slots).copied().collect();
        let private_outputs = self
            .private_outputs
            .iter()
            .filter_map(|(&i, &n)| o.private_outputs.get(&i).map(|&m| (i, n.min(m))))
            .collect();
        Facts {
            spans,
            public_slots,
            private_outputs,
        }
    }

    /// Does `o` show all the facts that `self` does?
    pub fn within(&self, o: &Facts) -> bool {
        self.private_outputs
            .iter()
            .all(|(i, n)| o.private_outputs.get(i).is_some_and(|m| m >= n))
            && self.public_slots.is_subset(&o.public_slots)
            && self.spans.iter().all(|(i, &(lo, n))| {
                o.spans
                    .get(i)
                    .is_some_and(|&(lo2, n2)| lo2 <= lo && lo + n as i64 <= lo2 + n2 as i64)
            })
    }

    /// No fact at all.
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty() && self.public_slots.is_empty() && self.private_outputs.is_empty()
    }
}

/// Add `need` to what `slot` holds for one function: the first need recorded for it is taken
/// as it is, its facts included (from the default, [`Need::union`] would keep none).
pub(crate) fn add_need(slot: Option<&mut Need>, need: &Need) -> Option<Need> {
    match slot {
        Some(n) => {
            n.union(need);
            None
        }
        None => Some(need.clone()),
    }
}

impl Need {
    /// The words public behind parameter `i` (see [`Mark::public_words`]): all of them where
    /// memory is not secret.
    fn public_words(&self, i: usize) -> StoreMask {
        let mark = self.marks.get(i).copied().unwrap_or_default();
        if self.memory || !self.places.is_empty() || mark.pointee {
            mark.public_mask()
        } else {
            StoreMask::MAX
        }
    }

    /// Add what `o` gives.  (With memory secret, a word stays public only where both say
    /// so; secret only at places, at the places of either, or all of memory past
    /// [`PLACE_WORDS`] of them.)
    pub fn union(&mut self, o: &Need) {
        if self.marks.len() < o.marks.len() {
            self.marks.resize(o.marks.len(), Mark::default());
        }
        let mut places: BTreeSet<u32> = self.places.union(&o.places).copied().collect();
        let memory = self.memory || o.memory || places.len() > PLACE_WORDS as usize;
        if memory {
            places.clear();
        }
        let words = memory || !places.is_empty();
        for i in 0..self.marks.len() {
            let n = o.marks.get(i).copied().unwrap_or_default();
            let public = if words || self.marks[i].pointee || n.pointee {
                self.public_words(i) & o.public_words(i)
            } else {
                0
            };
            let m = &mut self.marks[i];
            m.value |= n.value;
            m.pointee |= n.pointee;
            m.public_words = public as u64;
            m.public_high = (public >> PUBLIC_WORDS) as u64;
        }
        self.memory = memory;
        self.places = places;
        self.regs |= o.regs;
        // (Facts that hold at every call: both must show them.)
        self.facts = match (&self.facts, &o.facts) {
            (Some(a), Some(b)) => Some(a.meet(b)),
            _ => None,
        };
    }

    /// Is everything `o` gives secret here as well?
    pub fn covers(&self, o: &Need) -> bool {
        (self.memory || !o.memory)
            && (o.marks.iter().enumerate()).all(|(i, &n)| self.marks.get(i).copied().unwrap_or_default().covers(n))
            && (0..self.marks.len().max(o.marks.len())).all(|i| self.public_words(i) & !o.public_words(i) == 0)
            && (self.memory || o.places.is_subset(&self.places))
            && o.regs & !self.regs == 0
            // (Checked assuming no more than what the calls of `o` show.)
            && match (&self.facts, &o.facts) {
                (None, _) => true,
                (Some(a), Some(b)) => a.within(b),
                (Some(a), None) => a.is_empty(),
            }
    }

    /// Nothing secret.
    pub fn is_empty(&self) -> bool {
        !self.memory && self.places.is_empty() && self.regs == 0 && self.marks.iter().all(|m| !m.value && !m.pointee)
    }
}

/// The bit of a register in [`Need::regs`]: core register `rN` (`N` below 13), `sN` of the
/// floating-point unit, a condition flag (`n`, `z`, `c`, `v`: `flag`) or one of the FPSCR's
/// (`fpflag`).
pub fn reg_bit(what: RegName) -> u64 {
    1 << match what {
        RegName::Core(n) => n as u32,
        RegName::S(n) => 16 + n as u32,
        RegName::Flag(n) => 48 + n as u32,
        RegName::FpFlag(n) => 52 + n as u32,
    }
}

/// A register a call passes a callee (see [`reg_bit`]): `Core(n)` is `rn` (n below 13),
/// `S(n)` is `sn` (n below 32), `Flag(i)` and `FpFlag(i)` the condition flags N, Z, C, V
/// (i below 4) of the core and of the FPSCR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegName {
    Core(u8),
    S(u8),
    Flag(u8),
    FpFlag(u8),
}

/// Most words of memory at fixed addresses a call shows to be all that may hold secrets in
/// memory (see [`Need::places`]); a call with more checks its callee with all of memory secret.
pub const PLACE_WORDS: u32 = 256;

/// Most words behind a pointer argument a call shows to be public to a callee checked with all
/// of memory secret (see [`Mark::public_words`]).
pub const PUBLIC_WORDS: u32 = 64;

/// The offsets from the address a pointer parameter holds that [`Checker::dirty_extents`]
/// tracks, word by word: below this many bytes.
pub const EXTENT_BYTES: u32 = 4 * PUBLIC_WORDS;

// A nested buffer and the count after it can both lie beyond byte 256
// (#74). Track the same range for public words, possible secret stores,
// and guaranteed writes. Keep the 64-bit public interfaces conservative.
pub(crate) type StoreMask = u128;
const STORE_BYTES: u32 = 4 * StoreMask::BITS;

/// Most writes a path keeps for [`Checker::written_words`] (see [`Checker::wrote`]).
const MAX_WRITTEN: usize = 4096;

/// Words written through pointer parameters on every returning path.
/// A nested initializer may skip its writes for a null argument. The
/// wrapper can pass that condition on to its callers, even if it is
/// checked independently and assumes nothing about its parameters.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub(crate) struct Writes {
    pub direct: BTreeMap<usize, (StoreMask, bool)>,
    /// (Parameter, byte offset that must give a non-null address) to
    /// a mask of words, relative to the parameter itself.
    pub guarded: BTreeMap<(usize, u32), StoreMask>,
    /// A checked wipe writes through argument i for the byte count in j.
    pub sized: BTreeSet<(usize, usize)>,
}

impl Writes {
    pub fn is_empty(&self) -> bool {
        self.direct.is_empty() && self.guarded.is_empty() && self.sized.is_empty()
    }

    pub fn intersect(&mut self, other: &Self) {
        self.direct.retain(|i, (m, z)| {
            let (wm, wz) = other.direct.get(i).copied().unwrap_or_default();
            *m &= wm;
            *z |= wz;
            *m != 0
        });
        intersect_guards(&mut self.guarded, &other.guarded);
        self.sized.retain(|pair| other.sized.contains(pair));
    }
}

fn intersect_guards(words: &mut BTreeMap<(usize, u32), StoreMask>, other: &BTreeMap<(usize, u32), StoreMask>) {
    words.retain(|k, mask| {
        *mask &= other.get(k).copied().unwrap_or(0);
        *mask != 0
    });
}

/// What the rounds of checks add to the marks of a program (`verify::ct_hooks::ct_auto`),
/// function by function, and which of it a check has looked at.
///
/// A check of a function is that function verified under a [`Spec`].  Of the spec, only
/// this part changes from one round of checks to the next, and a check looks at little of
/// it: what its own function is checked for, and what the checks so far say of the
/// functions it calls.  The driver starts a check before the round it is of where it
/// expects what the round will give it, and takes the result only where the round, once it
/// comes, gives the check the same in everything the check looked at ([`Spec::agrees`]):
/// the check is then the one the round would have made, step for step, since each of its
/// steps is a function of the program, the image, the options and what it has read so far.
///
/// So that this holds by construction, the maps are private to this module: a spec that is
/// shared is read through the functions below only, each of which records what it was asked
/// (by map and by name) where the spec is watched ([`Given::watched`]).  A map as a whole
/// is reached only through `&mut` ([`Given::edit`]), to build the spec of a round; done to
/// a watched spec, that is recorded as having read everything.
mod given {
    use super::{Facts, Mark, StoreMask, Writes};
    use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    use std::sync::{Arc, Mutex};

    /// The maps, by function name.
    #[derive(Clone, Debug, Default, PartialEq)]
    pub(crate) struct Maps {
        /// Constant-time functions by name, with the marks of their parameters.
        pub(crate) funcs: HashMap<String, Vec<Mark>>,
        /// Functions checked with every byte of memory secret (see [`super::Need`]).
        pub(crate) memory: HashSet<String>,
        /// Functions checked with the words of memory at these addresses secret (see
        /// [`super::Need::places`]), and not in `memory`.
        pub(crate) places: HashMap<String, BTreeSet<u32>>,
        /// Functions checked with some registers that carry none of their parameters secret
        /// at the entry, with their mask (see [`super::Need::regs`]).
        pub(crate) regs: HashMap<String, u64>,
        /// Functions with code in the image that may leave secrets in memory (see
        /// [`super::Checker::dirty`]); the others are taken not to until their check says
        /// otherwise.
        pub(crate) dirty: HashSet<String>,
        /// The words in static objects that a function may leave secret
        /// (see [`super::Checker::fixed_stores`]).
        pub(crate) fixed_stores: HashMap<String, BTreeSet<u32>>,
        /// Pointer parameters behind which a function may store secrets
        /// (by position, see [`super::Checker::dirty_params`]).
        pub(crate) dirty_params: HashMap<String, BTreeSet<usize>>,
        /// The subset for which every possible secret store requires a
        /// nonnull argument (see `Checker::nonnull_stores`).
        pub(crate) nonnull_stores: HashMap<String, BTreeSet<usize>>,
        /// Where behind those parameters they may store them (see
        /// [`super::Checker::dirty_extents`]): by position, a mask of the 4-byte words from
        /// the address the parameter holds on, `None` where no bound is known.  A parameter
        /// of `dirty_params` missing here has none.
        pub(crate) dirty_extents: HashMap<String, BTreeMap<usize, Option<StoreMask>>>,
        /// Functions with code in the image whose check found words behind pointer
        /// parameters that every path that returns writes (see
        /// [`super::Checker::written_words`]): by position, a mask of the 4-byte words from
        /// the address the parameter holds on, and whether that is only for an argument that
        /// is not null.  A function missing here is taken to write none.
        pub(crate) written: HashMap<String, Writes>,
        /// Functions checked for their callers' secrets assuming what every call of theirs
        /// shows of its arguments (see [`super::Need::facts`]); a function missing here
        /// assumes nothing.
        pub(crate) facts: HashMap<String, Facts>,
        /// Functions with code in the image whose return value may depend on the secrets
        /// they are given (see [`super::Checker::returned`]); the others are taken to return
        /// a public value until their check says otherwise (see
        /// [`super::Spec::returns_public`]).
        pub(crate) secret_ret: HashSet<String>,
        /// Getters that returned the same entry word on every returning path.
        pub(crate) slot_returns: HashMap<String, u32>,
        /// Functions with code in the image that are not checked on their own: a check
        /// follows their code from the function that calls them, on both sides, where it
        /// would compare the call as a call (see [`super::Spec::follows`]).
        pub(crate) followed: HashSet<String>,
    }

    /// One of the maps.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Map {
        Funcs,
        Memory,
        Places,
        Regs,
        Dirty,
        FixedStores,
        DirtyParams,
        NonnullStores,
        DirtyExtents,
        Written,
        Facts,
        SecretRet,
        SlotReturns,
        Followed,
    }

    const MAPS: [Map; 14] = [
        Map::Funcs,
        Map::Memory,
        Map::Places,
        Map::Regs,
        Map::Dirty,
        Map::FixedStores,
        Map::DirtyParams,
        Map::NonnullStores,
        Map::DirtyExtents,
        Map::Written,
        Map::Facts,
        Map::SecretRet,
        Map::SlotReturns,
        Map::Followed,
    ];

    impl Maps {
        /// Whether `map` holds the same for `name` here and in `o`.
        fn same(&self, o: &Maps, map: Map, name: &str) -> bool {
            match map {
                Map::Funcs => self.funcs.get(name) == o.funcs.get(name),
                Map::Memory => self.memory.contains(name) == o.memory.contains(name),
                Map::Places => self.places.get(name) == o.places.get(name),
                Map::Regs => self.regs.get(name) == o.regs.get(name),
                Map::Dirty => self.dirty.contains(name) == o.dirty.contains(name),
                Map::FixedStores => self.fixed_stores.get(name) == o.fixed_stores.get(name),
                Map::DirtyParams => self.dirty_params.get(name) == o.dirty_params.get(name),
                Map::NonnullStores => self.nonnull_stores.get(name) == o.nonnull_stores.get(name),
                Map::DirtyExtents => self.dirty_extents.get(name) == o.dirty_extents.get(name),
                Map::Written => self.written.get(name) == o.written.get(name),
                Map::Facts => self.facts.get(name) == o.facts.get(name),
                Map::SecretRet => self.secret_ret.contains(name) == o.secret_ret.contains(name),
                Map::SlotReturns => self.slot_returns.get(name) == o.slot_returns.get(name),
                Map::Followed => self.followed.contains(name) == o.followed.contains(name),
            }
        }
    }

    /// What was read of a watched spec so far (see [`Given`]).
    #[derive(Debug, Default)]
    pub(crate) struct Reads {
        /// The names each map was asked about, the maps in the order of `MAPS`.
        seen: Mutex<[HashSet<String>; 14]>,
        /// The maps were reached as a whole: anything may have been read.
        all: AtomicBool,
    }

    impl Reads {
        /// How many (map, name) pairs were read.
        #[cfg(test)]
        pub(crate) fn len(&self) -> usize {
            let seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            seen.iter().map(HashSet::len).sum()
        }
    }

    /// The maps of a spec, and who watches what is read of them.
    #[derive(Clone, Debug, Default)]
    pub(crate) struct Given {
        /// (Shared by the copies of a spec until one is built on: a check has its own
        /// watched copy of the spec of its round, which costs it no copy of the maps.)
        maps: Arc<Maps>,
        /// (A copy is watched as the spec it was made from is: what a check derives from
        /// its spec is read by that check.)
        reads: Option<Arc<Reads>>,
    }

    impl Given {
        pub(crate) fn new(maps: Maps) -> Given {
            Given {
                maps: Arc::new(maps),
                reads: None,
            }
        }

        /// The maps, to build another spec from this one.
        pub(crate) fn edit(&mut self) -> &mut Maps {
            if let Some(r) = &self.reads {
                r.all.store(true, Relaxed);
            }
            Arc::make_mut(&mut self.maps)
        }

        /// The maps, to add to what they hold of the functions `names` as
        /// [`super::Spec::with_callees`] does: what that reads of them, and writes from it,
        /// is what a check that builds its spec so has read, and no more.
        pub(crate) fn edit_callees<'a>(&mut self, names: impl Iterator<Item = &'a String>) -> &mut Maps {
            for name in names {
                for map in [Map::Funcs, Map::Memory, Map::Places, Map::Regs, Map::Facts] {
                    self.saw(map, name);
                }
            }
            Arc::make_mut(&mut self.maps)
        }

        /// Whether these maps and those of `o` hold the same of every function of `names`.
        pub(crate) fn same_of<'a>(&self, o: &Given, mut names: impl Iterator<Item = &'a str>) -> bool {
            Arc::ptr_eq(&self.maps, &o.maps) || names.all(|n| MAPS.iter().all(|&map| self.maps.same(&o.maps, map, n)))
        }

        /// The same maps, with what is read of them from now on recorded in the value
        /// returned.
        pub(crate) fn watched(&self) -> (Given, Arc<Reads>) {
            let reads = Arc::new(Reads::default());
            let given = Given {
                maps: self.maps.clone(),
                reads: Some(reads.clone()),
            };
            (given, reads)
        }

        /// Whether these maps and those of `o` hold the same in everything `reads` records.
        pub(crate) fn agrees(&self, o: &Given, reads: &Reads) -> bool {
            if Arc::ptr_eq(&self.maps, &o.maps) {
                return true;
            }
            if reads.all.load(Relaxed) {
                return self.maps == o.maps;
            }
            let seen = reads.seen.lock().unwrap_or_else(|e| e.into_inner());
            (MAPS.iter().zip(seen.iter())).all(|(&map, names)| names.iter().all(|n| self.maps.same(&o.maps, map, n)))
        }

        fn saw(&self, map: Map, name: &str) {
            if let Some(r) = &self.reads {
                let mut seen = r.seen.lock().unwrap_or_else(|e| e.into_inner());
                let names = &mut seen[MAPS.iter().position(|&m| m == map).expect("a map of MAPS")];
                if !names.contains(name) {
                    names.insert(name.to_string());
                }
            }
        }

        pub(crate) fn marks(&self, name: &str) -> Option<&Vec<Mark>> {
            self.saw(Map::Funcs, name);
            self.maps.funcs.get(name)
        }

        pub(crate) fn memory(&self, name: &str) -> bool {
            self.saw(Map::Memory, name);
            self.maps.memory.contains(name)
        }

        pub(crate) fn places(&self, name: &str) -> Option<&BTreeSet<u32>> {
            self.saw(Map::Places, name);
            self.maps.places.get(name)
        }

        pub(crate) fn regs(&self, name: &str) -> Option<u64> {
            self.saw(Map::Regs, name);
            self.maps.regs.get(name).copied()
        }

        pub(crate) fn dirty(&self, name: &str) -> bool {
            self.saw(Map::Dirty, name);
            self.maps.dirty.contains(name)
        }

        pub(crate) fn fixed_stores(&self, name: &str) -> Option<&BTreeSet<u32>> {
            self.saw(Map::FixedStores, name);
            self.maps.fixed_stores.get(name)
        }

        pub(crate) fn dirty_params(&self, name: &str) -> Option<&BTreeSet<usize>> {
            self.saw(Map::DirtyParams, name);
            self.maps.dirty_params.get(name)
        }

        pub(crate) fn nonnull_stores(&self, name: &str) -> Option<&BTreeSet<usize>> {
            self.saw(Map::NonnullStores, name);
            self.maps.nonnull_stores.get(name)
        }

        pub(crate) fn dirty_extents(&self, name: &str) -> Option<&BTreeMap<usize, Option<StoreMask>>> {
            self.saw(Map::DirtyExtents, name);
            self.maps.dirty_extents.get(name)
        }

        pub(crate) fn written(&self, name: &str) -> Option<&Writes> {
            self.saw(Map::Written, name);
            self.maps.written.get(name)
        }

        pub(crate) fn facts(&self, name: &str) -> Option<&Facts> {
            self.saw(Map::Facts, name);
            self.maps.facts.get(name)
        }

        pub(crate) fn secret_ret(&self, name: &str) -> bool {
            self.saw(Map::SecretRet, name);
            self.maps.secret_ret.contains(name)
        }

        pub(crate) fn slot_return(&self, name: &str) -> Option<u32> {
            self.saw(Map::SlotReturns, name);
            self.maps.slot_returns.get(name).copied()
        }

        pub(crate) fn followed(&self, name: &str) -> bool {
            self.saw(Map::Followed, name);
            self.maps.followed.contains(name)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{Given, Maps};
        use std::collections::{BTreeSet, HashSet};

        fn maps(dirty: &[&str], secret_ret: &[&str]) -> Maps {
            Maps {
                dirty: dirty.iter().map(|n| n.to_string()).collect(),
                secret_ret: secret_ret.iter().map(|n| n.to_string()).collect(),
                ..Default::default()
            }
        }

        /// A watched spec records what is asked of it, by map and by name, also where the
        /// answer is that the map holds nothing; two specs agree for a check when they
        /// answer everything it asked alike, whatever else they hold.
        #[test]
        fn what_a_check_reads_is_recorded_and_decides_whether_two_rounds_agree() {
            let round = Given::new(maps(&["f"], &["g"]));
            let (seen, reads) = round.watched();
            assert_eq!(reads.len(), 0);
            // (Not watched: the spec of the round records nothing.)
            assert!(round.dirty("f"));
            assert_eq!(reads.len(), 0);
            assert!(seen.dirty("f") && !seen.dirty("h") && !seen.secret_ret("f"));
            assert!(seen.dirty("f"), "asked twice, recorded once");
            assert_eq!(reads.len(), 3);
            // The same in what was read: `g` returns a secret in one and not in the other,
            // `k` is dirty in one only, and the check asked neither.
            assert!(seen.agrees(&Given::new(maps(&["f", "k"], &[])), &reads));
            // What it read differs: `f` is not dirty, `h` is, `f` returns a secret.
            assert!(!seen.agrees(&Given::new(maps(&[], &["g"])), &reads));
            assert!(!seen.agrees(&Given::new(maps(&["f", "h"], &["g"])), &reads));
            assert!(!seen.agrees(&Given::new(maps(&["f"], &["f", "g"])), &reads));
            // The map matters, not only the name: `h` returning a secret was not asked.
            assert!(seen.agrees(&Given::new(maps(&["f"], &["h"])), &reads));
            // A map that holds nothing for a name is an answer like another.
            let mut words = maps(&["f"], &["g"]);
            words.fixed_stores.insert("f".into(), BTreeSet::from([8]));
            assert!(seen.agrees(&Given::new(words.clone()), &reads));
            assert_eq!(seen.fixed_stores("f"), None);
            assert!(!seen.agrees(&Given::new(words), &reads));
            // (A copy of a watched spec is watched as it is.)
            let copy = seen.clone();
            assert!(copy.secret_ret("g"));
            assert_eq!(reads.len(), 5);
            assert!(!seen.agrees(&Given::new(maps(&["f"], &[])), &reads));
        }

        /// Whether a function is followed is read like the rest (issue #270): a check that
        /// asked it of one function is the check of a round that follows another, and not
        /// of one that follows that function.
        #[test]
        fn whether_a_function_is_followed_is_read_by_name() {
            let round = Given::new(maps(&[], &[]));
            let (seen, reads) = round.watched();
            assert!(!seen.followed("f"));
            assert_eq!(reads.len(), 1);
            let mut other = maps(&[], &[]);
            other.followed.insert("g".into());
            assert!(seen.agrees(&Given::new(other.clone()), &reads));
            assert!(seen.same_of(&Given::new(other.clone()), ["f"].into_iter()));
            assert!(!seen.same_of(&Given::new(other.clone()), ["g"].into_iter()));
            other.followed.insert("f".into());
            assert!(!seen.agrees(&Given::new(other), &reads));
        }

        /// A spec built on a watched one has read all of it: nothing but the same maps
        /// agrees then.  What `with_callees` adds for the functions it names is read of
        /// those functions only.
        #[test]
        fn a_spec_built_on_a_watched_one_has_read_what_it_was_built_from() {
            let round = Given::new(maps(&["f"], &["g"]));
            let (mut seen, reads) = round.watched();
            let names = ["f".to_string()];
            seen.edit_callees(names.iter()).memory.insert("f".into());
            assert_eq!(reads.len(), 5);
            assert!(round.agrees(&Given::new(maps(&["k"], &[])), &reads));
            let mut marked = maps(&["f"], &["g"]);
            marked.regs.insert("f".into(), 1);
            assert!(!round.agrees(&Given::new(marked), &reads));
            let (mut seen, reads) = round.watched();
            seen.edit().dirty.insert("k".into());
            assert!(round.agrees(&round.clone(), &reads));
            assert!(round.agrees(&Given::new(maps(&["f"], &["g"])), &reads));
            assert!(!round.agrees(&Given::new(maps(&["f"], &["g", "z"])), &reads));
            // (Every function of some names, in every map.)
            let other = Given::new(maps(&["f"], &["g", "z"]));
            assert!(round.same_of(&other, ["f", "g"].into_iter()));
            assert!(!round.same_of(&other, ["f", "z"].into_iter()));
            let all: HashSet<&str> = HashSet::from(["f"]);
            assert!(round.same_of(&other, all.into_iter()));
        }
    }
}

pub(crate) use given::Reads;

/// What a program marks, located in the image.
#[derive(Clone, Debug)]
pub struct Spec {
    pub timing: Timing,
    /// The marks of the functions and what the rounds of checks add to them, by function:
    /// see [`given`].
    given: given::Given,
    /// Functions with code in the image that a call giving them secrets has checked as constant
    /// time (see [`Spec::with_callees`]), by name, with their number of parameters; `None` with
    /// `--no-ct-callees`.
    bodies: Option<Arc<HashMap<String, usize>>>,
    /// The immutable declarations and image ranges are shared by every
    /// watched check and every round. A single large image can have
    /// megabytes of pointer slots in its public declarations (#267).
    program: Arc<ProgramInfo>,
    /// Functions of the image declared `_Noreturn` / `noreturn`, by address
    /// (Thumb bit clear), with their names.
    noreturn: Arc<HashMap<u32, String>>,
}

#[derive(Debug)]
struct ProgramInfo {
    /// Secret objects: (start, end, name).
    objects: Vec<(u32, u32, String)>,
    /// Other objects of the program and the image: (start, end).
    public: Vec<(u32, u32)>,
    /// Loaded parts of the image.
    image: Vec<(u32, u32)>,
    /// Loaded parts of the image that are not writable (flash).
    rom: Vec<(u32, u32)>,
    /// Secret objects whose contents the analysis cannot treat as unknown.
    readonly: Vec<String>,
    /// What is declared public.
    declared: Public,
    /// The functions marked constant time whose marks are not read (see [`Spec::refused`]):
    /// by function, with the reason.
    refused: (BTreeMap<u32, String>, BTreeSet<String>),
}

/// The function code built with a stack protector calls when the canary it saved in its
/// frame no longer matches the guard: it takes no arguments and does not return (GCC and
/// clang declare it so themselves, whatever the source says, and put no code after the call).
/// A run that makes such a call (one the compiler added, not one the source makes, which
/// follows the source's declaration) ends there and has no time to compare, like one that
/// ends in a fatal error handler the source declares not to return (see
/// [`Checker::fatal_condition`]): the branch into it is accepted as such a branch is, and
/// nothing is given to it.  A run makes the call only where the canary was overwritten (by a
/// store outside its object, which the source does not make) or the guard changed while the
/// function ran (see `verify::Protector`).
pub const STACK_CHK_FAIL: &str = "__stack_chk_fail";

/// Is `name` a parameter reference `p` / `*p` / `2` / `*2` of a function with these
/// parameter names?  Returns (position, pointee).
fn param_ref(names: &[String], r: &str) -> Option<(usize, bool)> {
    let (deref, p) = match r.strip_prefix('*') {
        Some(p) => (true, p.trim()),
        None => (false, r.trim()),
    };
    let i = names
        .iter()
        .position(|n| n == p)
        .or_else(|| p.parse::<usize>().ok().filter(|&i| i < names.len()))?;
    Some((i, deref))
}

fn param_names(f: &crate::c::ast::Func) -> Vec<String> {
    (0..f.ty.params.len())
        .map(|i| f.locals.get(i).map(|l| l.name.to_string()).unwrap_or_default())
        .collect()
}

/// The marks the source carries, by the function and the object that carry them
/// (`Program::ct_marks`, which the parser fills as it resolves each declaration): never by a
/// name.  Two units may each have a static function, or a static object, of one name, of
/// which only one is marked; read by name, the mark of one was the other's too.
///
/// A `Program` that other code than the parser filled may carry marks in its sets of names
/// alone (`Program::constant_time` and the like, which are public): a name there that the
/// marks of no function or object of that name account for is taken as the command line's
/// is, of every function or object of the name.
struct Declared {
    /// Per function: marked constant time.
    ct: Vec<bool>,
    /// Per function: the parameters marked secret, and those marked public.
    secret: Vec<BTreeSet<usize>>,
    public: Vec<BTreeSet<usize>>,
    /// Per object: secret, public, and what it points to public.
    secret_obj: Vec<bool>,
    public_obj: Vec<bool>,
    pointee_obj: Vec<bool>,
}

impl Declared {
    fn of(prog: &Program) -> Declared {
        let m = &prog.ct_marks;
        let named = |ids: &mut dyn Iterator<Item = u32>| -> HashSet<&str> {
            ids.filter_map(|i| prog.funcs.get(i as usize).map(|f| &*f.name))
                .collect()
        };
        let ct_names = named(&mut m.constant_time.iter().copied());
        let params = |of: &HashMap<u32, BTreeSet<usize>>, names: &HashMap<Arc<str>, BTreeSet<usize>>| {
            let mut known: HashMap<&str, BTreeSet<usize>> = HashMap::new();
            for (&i, set) in of {
                if let Some(f) = prog.funcs.get(i as usize) {
                    known.entry(&*f.name).or_default().extend(set.iter().copied());
                }
            }
            (prog.funcs.iter().enumerate())
                .map(|(i, f)| {
                    let mut set = of.get(&(i as u32)).cloned().unwrap_or_default();
                    if let Some(all) = names.get(&f.name).filter(|_| !f.builtin) {
                        set.extend(
                            all.iter()
                                .filter(|p| !known.get(&*f.name).is_some_and(|k| k.contains(p))),
                        );
                    }
                    set
                })
                .collect::<Vec<_>>()
        };
        let objects = |of: &HashSet<u32>, names: &HashSet<Arc<str>>| {
            let known: HashSet<&str> = (of.iter())
                .filter_map(|&i| prog.globals.get(i as usize).map(|g| &*g.name))
                .collect();
            (prog.globals.iter().enumerate())
                .map(|(i, g)| of.contains(&(i as u32)) || (names.contains(&g.name) && !known.contains(&*g.name)))
                .collect::<Vec<_>>()
        };
        Declared {
            ct: (prog.funcs.iter().enumerate())
                .map(|(i, f)| {
                    m.constant_time.contains(&(i as u32))
                        || (!f.builtin && prog.constant_time.contains(&f.name) && !ct_names.contains(&*f.name))
                })
                .collect(),
            secret: params(&m.secret_params, &prog.secret_params),
            public: params(&m.public_params, &prog.public_params),
            secret_obj: objects(&m.secret_globals, &prog.secret_globals),
            public_obj: objects(&m.public_globals, &prog.public_globals),
            pointee_obj: objects(&m.public_pointee_globals, &prog.public_pointee_globals),
        }
    }
}

/// Where a function or an object of the sources is declared, for a message that has to tell
/// two of one name apart: `file:line`.
fn declared_at(prog: &Program, loc: crate::c::lex::Loc) -> String {
    let file = prog.files.get(loc.file as usize).map_or("?", |s| s.as_str());
    format!("{}:{}", file.rsplit(['/', '\\']).next().unwrap_or(file), loc.line)
}

/// The functions of the sources named `name`: every one of them is what a name on the
/// command line (or in a symbol table) names.  Two units may each have a static function
/// of the name; a name tells no unit, so none of them is picked over the other.
fn functions_named<'a>(prog: &'a Program, name: &'a str) -> impl Iterator<Item = usize> + 'a {
    (prog.funcs.iter().enumerate())
        .filter(move |(_, f)| *f.name == *name && !f.builtin)
        .map(|f| f.0)
}

/// The marks of each function, from its own declarations and from the command line, which
/// names every function of a name: `None` for a function that is not marked constant time.
fn own_marks(prog: &Program, opts: &Options, declared: &Declared) -> Vec<Option<Vec<Mark>>> {
    (prog.funcs.iter().enumerate())
        .map(|(fid, f)| {
            if f.builtin {
                return None;
            }
            let cli: Vec<&(String, Vec<String>)> = opts.funcs.iter().filter(|c| *c.0 == *f.name).collect();
            if !declared.ct[fid] && cli.is_empty() {
                return None;
            }
            let n = f.ty.params.len();
            let mut marks = vec![Mark::default(); n];
            for &i in declared.secret[fid].iter().filter(|&&i| i < n) {
                if prog.is_ptr(f.ty.params[i]) {
                    marks[i].pointee = true;
                } else {
                    marks[i].value = true;
                }
            }
            let names = param_names(f);
            for (_, params) in cli {
                for p in params {
                    if let Some((i, deref)) = param_ref(&names, p) {
                        if deref {
                            marks[i].pointee = true;
                        } else {
                            marks[i].value = true;
                        }
                    }
                }
            }
            Some(marks)
        })
        .collect()
}

/// Check that what the command line names exists in the program.
///
/// A name names every function, or every object, of the sources so called (two units may
/// each have a static one): what is said of the name has to be sayable of each, so a
/// parameter one of them does not have is an error that names that one.
pub fn validate(prog: &Program, opts: &Options) -> Result<(), String> {
    let declared = Declared::of(prog);
    for (name, params) in &opts.funcs {
        let all: Vec<usize> = functions_named(prog, name).collect();
        if all.is_empty() {
            return Err(format!("--constant-time: no function {name} in the sources"));
        }
        for &fid in &all {
            let f = &prog.funcs[fid];
            // (Which one, where the name is of several.)
            let which = if all.len() > 1 {
                format!(
                    " (the function declared at {}, one of {} of that name)",
                    declared_at(prog, f.loc),
                    all.len()
                )
            } else {
                String::new()
            };
            let names = param_names(f);
            for p in params {
                let Some((i, deref)) = param_ref(&names, p) else {
                    return Err(format!("--constant-time {name}: no parameter {p}{which}"));
                };
                let ty = f.ty.params[i];
                if deref
                    && !prog.is_ptr(ty)
                    && crate::rust::slice_max_len(prog, ty).is_none()
                    && crate::rust::tagged::borrow_variant(prog, ty).is_none()
                    && crate::rust::tagged::raw_variant(prog, ty).is_none()
                {
                    return Err(format!("--constant-time {name}: parameter {p} is not a pointer{which}"));
                }
            }
        }
    }
    for g in &opts.secrets {
        if !prog.globals.iter().any(|x| *x.name == **g) {
            return Err(format!("--secret: no object {g} in the sources"));
        }
    }
    let secret_obj = |g: usize| declared.secret_obj[g] || opts.secrets.iter().any(|s| **s == *prog.globals[g].name);
    for p in &opts.public {
        match resolve_public(prog, p)? {
            PublicName::Object(objects) => {
                if objects.into_iter().any(secret_obj) {
                    return Err(format!("--public {p}: the object is also declared secret"));
                }
            }
            PublicName::Param(params) => {
                for (fid, i) in params {
                    let f = &prog.funcs[fid];
                    let marked = declared.secret[fid].contains(&i)
                        || (opts.funcs.iter().filter(|c| *c.0 == *f.name)).any(|c| {
                            (c.1.iter()).any(|q| param_ref(&param_names(f), q).is_some_and(|r| r == (i, true)))
                        });
                    if marked {
                        return Err(format!("--public {p}: the memory it points to is also declared secret"));
                    }
                }
            }
            PublicName::Member(..)
            | PublicName::Type(..)
            | PublicName::PointeeMember(..)
            | PublicName::PointeeObject(..) => {}
        }
    }
    // (In the order of the program: the one named is the same from run to run.)
    for (i, g) in prog.globals.iter().enumerate() {
        if declared.public_obj[i] && declared.secret_obj[i] {
            return Err(format!("object {} is declared both secret and public", g.name));
        }
    }
    for (fid, f) in prog.funcs.iter().enumerate() {
        if let Some(i) = declared.secret[fid].intersection(&declared.public[fid]).next() {
            return Err(format!(
                "parameter {} of {} is declared both secret and public",
                i + 1,
                f.name
            ));
        }
    }
    Ok(())
}

// ----- memory declared public ---------------------------------------------------------------

/// What a name given to `--public` names.
enum PublicName {
    /// The global objects of the name (indices): every one, see `functions_named`.
    Object(Vec<usize>),
    /// A member of the records named so (record ids, member name).
    Member(Vec<u32>, String),
    /// The records named so, as a whole.
    Type(Vec<u32>),
    /// A pointer parameter of the functions of a name: (function index, position) of each.
    Param(Vec<(usize, usize)>),
    /// What a pointer member of the records named so points to (record ids, member name).
    PointeeMember(Vec<u32>, String),
    /// What the pointer objects of the name (or each element of an array of them) point to
    /// (indices).
    PointeeObject(Vec<usize>),
}

/// The records a type name names: a structure or union tag, or a type name (`typedef`), in
/// any unit.
fn records_named(prog: &Program, name: &str) -> Vec<u32> {
    let mut out: BTreeSet<u32> = (prog.records.iter().enumerate())
        .filter(|(_, r)| r.name.as_deref() == Some(name))
        .map(|(i, _)| i as u32)
        .collect();
    for &t in prog.typedefs.get(name).into_iter().flatten() {
        if let crate::c::ast::Type::Record(r) = *prog.ty(t) {
            out.insert(r);
        }
    }
    out.into_iter().collect()
}

/// What `--public NAME` names: `FUNC:*PARAM` (the memory a pointer parameter points to, by name
/// or position), `TYPE.MEMBER`, an object, or a structure or union type as a whole.
fn resolve_public(prog: &Program, name: &str) -> Result<PublicName, String> {
    let bad = |why: String| Err(format!("--public {name}: {why}"));
    if let Some((func, param)) = name.split_once(':') {
        // (Every function of the name: the first one of two is not the one that was meant
        // any more than the second.  What is said of the parameter is said of each, so each
        // has to have it.)
        let all: Vec<usize> = functions_named(prog, func).collect();
        if all.is_empty() {
            return bad(format!("no function {func} in the sources"));
        }
        let mut params = Vec::new();
        for &fid in &all {
            let f = &prog.funcs[fid];
            let which = if all.len() > 1 {
                format!(
                    " (the function declared at {}, one of {} of that name)",
                    declared_at(prog, f.loc),
                    all.len()
                )
            } else {
                String::new()
            };
            match param_ref(&param_names(f), param) {
                Some((i, true)) if prog.is_ptr(f.ty.params[i]) => params.push((fid, i)),
                Some((_, true)) => return bad(format!("parameter {param} is not a pointer{which}")),
                Some((_, false)) => {
                    return bad(format!(
                        "a parameter's value is public unless marked secret; `*{param}` names the memory it points to"
                    ));
                }
                None => return bad(format!("{func} has no parameter {param}{which}")),
            }
        }
        return Ok(PublicName::Param(params));
    }
    if let Some(target) = name.strip_prefix('*') {
        // What a pointer member, or a pointer object, points to.
        let pointer = |t: u32| match *prog.ty(t) {
            crate::c::ast::Type::Array(e, _) => prog.is_ptr(e),
            _ => prog.is_ptr(t),
        };
        if let Some((ty, member)) = target.split_once('.') {
            let recs = records_named(prog, ty);
            if recs.is_empty() {
                return bad(format!("no structure or union {ty} in the sources"));
            }
            let fields =
                || (recs.iter()).flat_map(|&r| prog.records[r as usize].fields.iter().filter(|f| *f.name == *member));
            if fields().next().is_none() {
                return bad(format!("{ty} has no member {member}"));
            }
            if !fields().any(|f| prog.is_ptr(f.ty)) {
                return bad(format!("member {member} of {ty} is not a pointer"));
            }
            return Ok(PublicName::PointeeMember(recs, member.to_string()));
        }
        // (Every object of the name, as for the functions of one.)
        let all: Vec<usize> = (prog.globals.iter().enumerate())
            .filter(|(_, g)| *g.name == *target)
            .map(|g| g.0)
            .collect();
        if all.is_empty() {
            return bad(format!("no object {target} in the sources"));
        }
        if let Some(&g) = all.iter().find(|&&g| !pointer(prog.globals[g].ty)) {
            return bad(if all.len() > 1 {
                let at = declared_at(prog, prog.globals[g].loc);
                format!(
                    "object {target} is not a pointer (the one declared at {at}, one of {} of that name)",
                    all.len()
                )
            } else {
                format!("object {target} is not a pointer")
            });
        }
        return Ok(PublicName::PointeeObject(all));
    }
    if let Some((ty, member)) = name.split_once('.') {
        let recs = records_named(prog, ty);
        if recs.is_empty() {
            return bad(format!("no structure or union {ty} in the sources"));
        }
        if !(recs.iter()).any(|&r| prog.records[r as usize].fields.iter().any(|f| *f.name == *member)) {
            return bad(format!("{ty} has no member {member}"));
        }
        return Ok(PublicName::Member(recs, member.to_string()));
    }
    let all: Vec<usize> = (prog.globals.iter().enumerate())
        .filter(|(_, g)| *g.name == *name)
        .map(|g| g.0)
        .collect();
    if !all.is_empty() {
        return Ok(PublicName::Object(all));
    }
    let recs = records_named(prog, name);
    if recs.is_empty() {
        return bad("no object, structure, union or type of that name in the sources".into());
    }
    Ok(PublicName::Type(recs))
}

/// Byte ranges of public members of a record: (start, end, label).
type Ranges = Vec<(u32, u32, String)>;

/// What is declared public (`--public`, `PUBLIC` in `cverif.h`): memory that never holds a
/// value that depends on the secrets.  See [`Checker::public_at`].
#[derive(Clone, Debug, Default)]
struct Public {
    /// Objects: (start, end, name).
    objects: Vec<(u32, u32, String)>,
    /// Per record with public members: its size and the byte ranges of those members, nested
    /// ones included (start, end, label).
    members: HashMap<u32, (u32, Ranges)>,
    /// Records public as a whole, with their names.
    whole: HashMap<u32, String>,
    /// Pointer parameters whose memory is public: function -> positions.  By name, of every
    /// function of the name together: what a call of the name has to show of its arguments
    /// (`Spec::public_params`), whichever of them it reaches.
    params: HashMap<String, BTreeSet<usize>>,
    /// The same by function (index): what the check of that function assumes of its own
    /// parameters.  Never by name: the declaration of one function is no assumption about
    /// another one of its name.
    own: HashMap<u32, BTreeSet<usize>>,
    /// Pointer parameters to a record public as a whole: function -> positions.
    typed: HashMap<String, BTreeSet<usize>>,
    /// Types of objects (a record, an array of records) with public parts: their record.
    types: HashMap<u32, u32>,
    /// Per record with pointer members: (offset, what the pointer there points to), nested
    /// records and arrays included (see [`Public::slots`]).
    slots: HashMap<u32, (u32, Slots)>,
    /// Global objects that hold pointers: (start, end, what the pointers in them point to).
    object_slots: Vec<(u32, u32, Slots)>,
    /// Global objects of a type of `types`: (start, end, record).
    typed_objects: Vec<(u32, u32, u32)>,
    /// Some pointer member or object is declared to point to public memory.
    pointees: bool,
}

/// What a pointer points to, as far as declarations tell: the label of the declaration that
/// the memory it points to is public, and the record it points to (by its type).
type Pointee = (Option<String>, Option<u32>);

/// Pointers within an object, by offset: what each points to.
type Slots = Vec<(u32, Pointee)>;

/// At most this many byte ranges of public members per record (an array of structures with
/// public members counts each element): past it, the record is taken to have none.
const MAX_PUBLIC_RANGES: usize = 4096;

impl Public {
    fn new(prog: &Program, global_addr: &[Option<u32>], opts: &Options) -> Public {
        let mut p = Public::default();
        let declared = Declared::of(prog);
        let mut objects: BTreeSet<usize> = (0..prog.globals.len()).filter(|&i| declared.public_obj[i]).collect();
        // (Labelled as the command line names them.)
        let mut cli_members: HashMap<(u32, String), String> = HashMap::new();
        let mut cli_pointees: HashMap<(u32, String), String> = HashMap::new();
        let mut pointee_objects: HashMap<usize, String> = (prog.globals.iter().enumerate())
            .filter(|(i, _)| declared.pointee_obj[*i])
            .map(|(i, g)| (i, format!("*{}", g.name)))
            .collect();
        for (fid, set) in declared.public.iter().enumerate().filter(|s| !s.1.is_empty()) {
            let name = prog.funcs[fid].name.to_string();
            p.params.entry(name).or_default().extend(set.iter().copied());
            p.own.entry(fid as u32).or_default().extend(set.iter().copied());
        }
        for n in &opts.public {
            match resolve_public(prog, n) {
                Ok(PublicName::Object(all)) => {
                    objects.extend(all);
                }
                Ok(PublicName::Member(recs, m)) => {
                    cli_members.extend(recs.into_iter().map(|r| ((r, m.clone()), n.clone())));
                }
                Ok(PublicName::Type(recs)) => {
                    for r in recs {
                        p.whole.insert(r, n.clone());
                    }
                }
                Ok(PublicName::Param(params)) => {
                    for (fid, i) in params {
                        p.params.entry(prog.funcs[fid].name.to_string()).or_default().insert(i);
                        p.own.entry(fid as u32).or_default().insert(i);
                    }
                }
                Ok(PublicName::PointeeMember(recs, m)) => {
                    cli_pointees.extend(recs.into_iter().map(|r| ((r, m.clone()), n.clone())));
                }
                Ok(PublicName::PointeeObject(all)) => {
                    pointee_objects.extend(all.into_iter().map(|g| (g, n.clone())));
                }
                Err(_) => {}
            }
        }
        for g in objects {
            let (Some(addr), Some(size)) = (global_addr.get(g).copied().flatten(), prog.size_of(prog.globals[g].ty))
            else {
                continue;
            };
            p.objects
                .push((addr, addr.wrapping_add(size), prog.globals[g].name.to_string()));
        }
        // Names of the records, for the labels: their tags, else a type name naming them.
        // (The least of the type names of a record that has several, not the first in the
        // order of a hashed map, which changes from run to run.)
        let mut names: HashMap<u32, String> = HashMap::new();
        for (n, ts) in &prog.typedefs {
            for &t in ts {
                if let crate::c::ast::Type::Record(r) = *prog.ty(t) {
                    let e = names.entry(r).or_insert_with(|| n.to_string());
                    if **n < **e {
                        *e = n.to_string();
                    }
                }
            }
        }
        let label = |r: u32| {
            (prog.records[r as usize].name.as_deref().map(str::to_string))
                .or_else(|| names.get(&r).cloned())
                .unwrap_or_else(|| "(anonymous)".into())
        };
        for f in &prog.funcs {
            for (i, &t) in f.ty.params.iter().enumerate() {
                if let Some(&crate::c::ast::Type::Record(r)) = prog.pointee(t).map(|t| prog.ty(t))
                    && p.whole.contains_key(&r)
                {
                    p.typed.entry(f.name.to_string()).or_default().insert(i);
                }
            }
        }
        let mut memo: HashMap<u32, Ranges> = HashMap::new();
        for r in 0..prog.records.len() as u32 {
            let ranges = p.ranges(prog, r, &cli_members, &label, &mut memo, 0);
            if !ranges.is_empty() {
                p.members.insert(r, (prog.records[r as usize].size, ranges));
            }
        }
        for (t, ty) in prog.types.iter().enumerate() {
            let elem = match *ty {
                crate::c::ast::Type::Array(e, _) => prog.ty(e),
                _ => ty,
            };
            if let crate::c::ast::Type::Record(r) = *elem
                && (p.members.contains_key(&r) || p.whole.contains_key(&r))
            {
                p.types.insert(t as u32, r);
            }
        }
        // Pointers in records and objects, for what is reached through pointers loaded from
        // memory (see `Checker::pointee_of`).
        let mut memo: HashMap<u32, Slots> = HashMap::new();
        for r in 0..prog.records.len() as u32 {
            let slots = Public::record_slots(prog, r, &cli_pointees, &label, &mut memo, 0);
            if !slots.is_empty() {
                p.slots.insert(r, (prog.records[r as usize].size, slots));
            }
        }
        for (i, g) in prog.globals.iter().enumerate() {
            let (Some(addr), Some(size)) = (global_addr.get(i).copied().flatten(), prog.size_of(g.ty)) else {
                continue;
            };
            let mut slots = Public::type_slots(prog, g.ty, &cli_pointees, &label, &mut memo, 0);
            if let Some(l) = pointee_objects.get(&i) {
                // (Each pointer the object is, or is an array of.)
                let top = match *prog.ty(g.ty) {
                    crate::c::ast::Type::Array(e, _) => e,
                    _ => g.ty,
                };
                if prog.is_ptr(top) {
                    for s in &mut slots {
                        s.1.0 = Some(l.clone());
                    }
                }
            }
            if !slots.is_empty() {
                p.object_slots.push((addr, addr.wrapping_add(size), slots));
            }
            let elem = match *prog.ty(g.ty) {
                crate::c::ast::Type::Array(e, _) => e,
                _ => g.ty,
            };
            if let Some(&r) = p.types.get(&g.ty).or_else(|| p.types.get(&elem)) {
                p.typed_objects.push((addr, addr.wrapping_add(size), r));
            }
        }
        let labelled = |s: &Slots| s.iter().any(|x| x.1.0.is_some());
        p.pointees = p.slots.values().any(|s| labelled(&s.1)) || p.object_slots.iter().any(|o| labelled(&o.2));
        p
    }

    /// The pointers within an object of type `ty`, by offset (see [`Public::record_slots`]).
    fn type_slots(
        prog: &Program,
        ty: u32,
        cli: &HashMap<(u32, String), String>,
        label: &dyn Fn(u32) -> String,
        memo: &mut HashMap<u32, Slots>,
        depth: u32,
    ) -> Slots {
        use crate::c::ast::Type;
        match *prog.ty(ty) {
            Type::Ptr(t) => {
                let rec = match *prog.ty(t) {
                    Type::Record(r) => Some(r),
                    _ => None,
                };
                vec![(0, (None, rec))]
            }
            Type::Record(r) => Public::record_slots(prog, r, cli, label, memo, depth),
            Type::Array(e, Some(n)) => {
                let Some(esize) = prog.size_of(e).filter(|&s| s > 0) else {
                    return Vec::new();
                };
                let sub = Public::type_slots(prog, e, cli, label, memo, depth + 1);
                if sub.is_empty() || sub.len().saturating_mul(n as usize) > MAX_PUBLIC_RANGES {
                    return Vec::new();
                }
                (0..n)
                    .flat_map(|k| sub.iter().map(move |(o, x)| (k * esize + o, x.clone())))
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// The pointers within record `r`, by offset, with what each points to: the record its
    /// type names, and whether it is declared to point to public memory (`T *PUBLIC m`, or
    /// `--public *TYPE.MEMBER` in `cli`).  Nested records and arrays included; not within a
    /// union (its bytes are every member's), nor past `MAX_PUBLIC_RANGES`.
    fn record_slots(
        prog: &Program,
        r: u32,
        cli: &HashMap<(u32, String), String>,
        label: &dyn Fn(u32) -> String,
        memo: &mut HashMap<u32, Slots>,
        depth: u32,
    ) -> Slots {
        if let Some(v) = memo.get(&r) {
            return v.clone();
        }
        let rec = &prog.records[r as usize];
        let mut out: Slots = Vec::new();
        if !rec.is_union && rec.complete && depth < 16 {
            for f in rec.fields.iter().filter(|f| f.bits.is_none()) {
                let mut sub = Public::type_slots(prog, f.ty, cli, label, memo, depth + 1);
                if prog.is_ptr(f.ty) {
                    let l = (cli.get(&(r, f.name.to_string())).cloned())
                        .or_else(|| f.pointee_public.then(|| format!("*{}.{}", label(r), f.name)));
                    if let Some(l) = l {
                        for s in &mut sub {
                            s.1.0 = Some(l.clone());
                        }
                    }
                }
                if sub.len() + out.len() > MAX_PUBLIC_RANGES {
                    continue;
                }
                out.extend(sub.into_iter().map(|(o, x)| (f.offset + o, x)));
            }
        }
        memo.insert(r, out.clone());
        out
    }

    /// What the pointer at offset `off` of record `r` (or of one of an array of them) points to.
    fn slot(&self, r: u32, off: u32) -> Option<&Pointee> {
        let (size, slots) = self.slots.get(&r)?;
        let off = off % (*size).max(1);
        slots.iter().find(|s| s.0 == off).map(|s| &s.1)
    }

    /// The byte ranges of record `r` declared public: members marked so (in the source or by
    /// `cli`), records public as a whole, and the same within members that are records or
    /// arrays of them.  Not bit-fields (a byte may hold others), nor the members of a union
    /// (its bytes are every member's) unless the union is public as a whole.
    fn ranges(
        &self,
        prog: &Program,
        r: u32,
        cli: &HashMap<(u32, String), String>,
        label: &dyn Fn(u32) -> String,
        memo: &mut HashMap<u32, Ranges>,
        depth: u32,
    ) -> Ranges {
        use crate::c::ast::Type;
        if let Some(v) = memo.get(&r) {
            return v.clone();
        }
        let rec = &prog.records[r as usize];
        let mut out = Vec::new();
        if let Some(n) = self.whole.get(&r) {
            out.push((0, rec.size, n.clone()));
        } else if !rec.is_union && rec.complete && depth < 16 {
            for f in rec.fields.iter().filter(|f| f.bits.is_none()) {
                let Some(fsize) = prog.size_of(f.ty) else { continue };
                if let Some(l) = cli.get(&(r, f.name.to_string())) {
                    out.push((f.offset, f.offset + fsize, l.clone()));
                    continue;
                }
                if f.public {
                    out.push((f.offset, f.offset + fsize, format!("{}.{}", label(r), f.name)));
                    continue;
                }
                let (elem, count) = match *prog.ty(f.ty) {
                    Type::Array(e, Some(n)) => (e, n),
                    _ => (f.ty, 1),
                };
                let Type::Record(inner) = *prog.ty(elem) else { continue };
                let Some(esize) = prog.size_of(elem).filter(|&s| s > 0) else {
                    continue;
                };
                let sub = self.ranges(prog, inner, cli, label, memo, depth + 1);
                if sub.is_empty() || sub.len().saturating_mul(count as usize) + out.len() > MAX_PUBLIC_RANGES {
                    continue;
                }
                for k in 0..count {
                    let at = f.offset + k * esize;
                    out.extend(sub.iter().map(|(s, e, l)| (at + s, at + e, l.clone())));
                }
            }
        }
        memo.insert(r, out.clone());
        out
    }

    /// The public range of record `r` that holds the `size` bytes at `off` (an offset into
    /// one of an array of such records).
    fn member(&self, r: u32, off: u32, size: u32) -> Option<&str> {
        if let Some(n) = self.whole.get(&r) {
            return Some(n);
        }
        let (rsize, ranges) = self.members.get(&r)?;
        let off = off % (*rsize).max(1);
        let end = off.checked_add(size)?;
        (ranges.iter())
            .find(|(s, e, _)| *s <= off && end <= *e)
            .map(|(_, _, l)| l.as_str())
    }
}

impl Spec {
    /// None when nothing is marked constant time.
    pub fn new(prog: &Program, image: &Image, global_addr: &[Option<u32>], opts: &Options) -> Option<Spec> {
        // The marks are a function's, and the checks read them by the function's name: of a
        // name that several functions have (two units may each have a static one, or one a
        // static one and another the external one), they are read where every function of
        // the name carries the same, so that what is read under the name is true of
        // whichever of them is meant.  Where they differ nothing is read under the name: a
        // call of it is a call of a function that is not marked, and the marked ones are
        // not checked, which their results say (`Spec::refused`).  Read by name alone, a
        // secret given to the external function was accepted for the marks of a static one
        // of another unit.
        let declared_marks = Declared::of(prog);
        let own = own_marks(prog, opts, &declared_marks);
        let mut named: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (fid, f) in prog.funcs.iter().enumerate().filter(|f| !f.1.builtin) {
            named.entry(&*f.name).or_default().push(fid);
        }
        let mut funcs: HashMap<String, Vec<Mark>> = HashMap::new();
        let mut refused: BTreeMap<u32, String> = BTreeMap::new();
        let mut mixed: BTreeSet<String> = BTreeSet::new();
        for (name, fids) in named {
            if fids.iter().all(|&g| own[g] == own[fids[0]]) {
                if let Some(marks) = &own[fids[0]] {
                    funcs.insert(name.to_string(), marks.clone());
                }
                continue;
            }
            // (Each declared at a place of its own; the copies of one declaration of a
            // header, once.)
            let mut at: Vec<String> = fids.iter().map(|&g| declared_at(prog, prog.funcs[g].loc)).collect();
            at.dedup();
            let why = format!(
                "the sources have {} functions named {name} whose constant-time marks are not the same (declared at \
                 {}), and the marks of a function are read by its name: none of them is checked, and a call of the \
                 name is a call of a function that is not marked",
                fids.len(),
                at.join(", ")
            );
            mixed.insert(name.to_string());
            for &g in fids.iter().filter(|&&g| own[g].is_some()) {
                refused.insert(g as u32, why.clone());
            }
        }
        if funcs.is_empty() && refused.is_empty() {
            return None;
        }
        let mut objects = Vec::new();
        let mut public = Vec::new();
        let mut readonly = Vec::new();
        for (i, g) in prog.globals.iter().enumerate() {
            let (Some(addr), Some(size)) = (global_addr.get(i).copied().flatten(), prog.size_of(g.ty)) else {
                continue;
            };
            let range = (addr, addr.wrapping_add(size.max(1)));
            // (The object declared secret, not every object of its name; the command line
            // names every object of a name, which makes more of them secret, never fewer.)
            if declared_marks.secret_obj[i] || opts.secrets.iter().any(|s| **s == *g.name) {
                if image.segment_at(addr).is_some_and(|s| !s.writable) {
                    readonly.push(g.name.to_string());
                }
                objects.push((range.0, range.1, g.name.to_string()));
            } else {
                public.push(range);
            }
        }
        for s in image.symbols.iter().filter(|s| s.kind == SymKind::Object && s.size > 0) {
            let r = (s.addr, s.addr.wrapping_add(s.size));
            if !objects.iter().any(|o| o.0 == r.0) {
                public.push(r);
            }
        }
        let image_ranges = image
            .segments
            .iter()
            .map(|s| (s.addr, s.addr.wrapping_add(s.data.len() as u32)))
            .collect();
        let rom = (image.segments.iter())
            .filter(|s| !s.writable)
            .map(|s| (s.addr, s.addr.wrapping_add(s.data.len() as u32)))
            .collect();
        // Which code of the image is a function that does not return is a fact of the
        // functions, which only the one who knows where each function's code is can tell:
        // `Spec::set_noreturn`, which `verify` calls.  Until then, the code under a name is
        // taken not to return only where no function of that name in the source returns
        // (whichever of them the code is, it is one declared so): two units may each have a
        // static function of one name, of which one returns.
        // Index the few names that can qualify. A returning namesake,
        // including a declaration, rules one out in either source order.
        let mut never: HashSet<&str> = prog
            .funcs
            .iter()
            .enumerate()
            .filter(|(i, _)| prog.is_noreturn(*i as u32))
            .map(|(_, f)| &*f.name)
            .collect();
        for (i, f) in prog.funcs.iter().enumerate() {
            if !prog.is_noreturn(i as u32) {
                never.remove(&*f.name);
            }
        }
        let mut noreturn: HashMap<u32, String> = HashMap::new();
        for s in image.symbols.iter().filter(|s| s.kind == SymKind::Func) {
            if never.contains(s.name.as_str()) {
                noreturn.entry(s.addr & !1).or_insert_with(|| s.name.clone());
            }
        }
        // The stack protector's failure handler (see `STACK_CHK_FAIL`), defined in the image
        // or, in a relocatable object, external; unless the source defines one that returns
        // (a branch into a call the source makes itself is then not one into a failure).
        let returns = (prog.funcs.iter().enumerate())
            .any(|(i, f)| *f.name == *STACK_CHK_FAIL && f.body.is_some() && !prog.is_noreturn(i as u32));
        let chk = (image.symbols.iter())
            .filter(|s| s.kind == SymKind::Func && s.name == STACK_CHK_FAIL)
            .map(|s| s.addr)
            .chain((image.externals.iter()).filter(|e| e.1 == STACK_CHK_FAIL).map(|e| *e.0))
            .filter(|_| !returns);
        for a in chk {
            noreturn.insert(a & !1, STACK_CHK_FAIL.to_string());
        }
        Some(Spec {
            timing: Timing::of(&image.profile),
            given: given::Given::new(given::Maps {
                funcs,
                ..Default::default()
            }),
            bodies: None,
            program: Arc::new(ProgramInfo {
                objects,
                public,
                image: image_ranges,
                rom,
                readonly,
                declared: Public::new(prog, global_addr, opts),
                refused: (refused, mixed),
            }),
            noreturn: Arc::new(noreturn),
        })
    }

    /// The functions marked constant time whose marks are not read, by function (index of
    /// `Program::funcs`), each with what a result says of it: one of several functions of
    /// a name that do not carry the same marks (see [`Spec::new`]).  None of them is
    /// checked; each has a result that says so (`verify::ct_hooks::ct_unclaimed`).
    pub(crate) fn refused(&self) -> &BTreeMap<u32, String> {
        &self.program.refused.0
    }

    /// The pointer parameters (by position) of function `fid` whose memory its own
    /// declarations (or the command line, of its name) declare public: what its check
    /// assumes, so what every call that reaches its code has to show.
    pub(crate) fn own_public_params(&self, fid: u32) -> Vec<usize> {
        (self.program.declared.own.get(&fid)).map_or_else(Vec::new, |s| s.iter().copied().collect())
    }

    /// The pointer parameters (by position) of `name` whose memory is declared public, as a
    /// parameter's or as a record's as a whole.
    pub fn public_params(&self, name: &str) -> Vec<usize> {
        let d = &self.program.declared;
        let all: BTreeSet<usize> = (d.params.get(name).into_iter().chain(d.typed.get(name)))
            .flatten()
            .copied()
            .collect();
        all.into_iter().collect()
    }

    pub fn is_ct(&self, name: &str) -> bool {
        self.given.marks(name).is_some()
    }

    /// The marks of a function marked constant time, as a [`Need`] it is checked for.
    pub fn marked(&self, name: &str) -> Option<Need> {
        let marks = self.given.marks(name)?.clone();
        Some(Need {
            marks,
            memory: self.given.memory(name),
            places: self.given.places(name).cloned().unwrap_or_default(),
            regs: self.given.regs(name).unwrap_or(0),
            facts: self.given.facts(name).cloned(),
        })
    }

    /// This spec, with what is read from now on of what the rounds of checks add to the
    /// marks recorded in the value returned: for one check (see [`given`]).
    pub(crate) fn watched(&self) -> (Spec, Arc<Reads>) {
        let (given, reads) = self.given.watched();
        let spec = Spec { given, ..self.clone() };
        (spec, reads)
    }

    /// Whether a check that read `reads` of this spec was given the same by `o`: the
    /// obligations of the two rounds differ at most in what the check did not look at (the
    /// rest of a spec is the program's, and the same in every round).
    pub(crate) fn agrees(&self, o: &Spec, reads: &Reads) -> bool {
        self.given.agrees(&o.given, reads)
    }

    /// Whether this spec and `o` give the same of every function of `names`: what a check
    /// that looks at those functions alone is given.
    pub(crate) fn same_of<'a>(&self, o: &Spec, names: impl Iterator<Item = &'a str>) -> bool {
        self.given.same_of(&o.given, names)
    }

    /// What a round of checks gives beside the callees' needs and the sets the builders
    /// below add (see `verify::ct_hooks::Inputs`).
    pub(crate) fn set_round(
        &mut self,
        slots: &HashMap<String, u32>,
        written: &HashMap<String, Writes>,
        nonnull: &HashMap<String, BTreeSet<usize>>,
        fixed: &HashMap<String, BTreeSet<u32>>,
    ) {
        let maps = self.given.edit();
        maps.slot_returns.clone_from(slots);
        maps.written.clone_from(written);
        maps.nonnull_stores.clone_from(nonnull);
        maps.fixed_stores.clone_from(fixed);
    }

    /// The functions that the checks of a round do not make on their own (see
    /// [`Spec::follows`] and `verify::ct_hooks::Inputs::followed`).
    pub(crate) fn set_followed(&mut self, names: &BTreeSet<String>) {
        let maps = self.given.edit();
        maps.followed = names.iter().cloned().collect();
    }

    /// Whether a check follows the code of `name` from the function that calls it, on the
    /// source's side and on the binary's, where it would compare the call as a call.
    ///
    /// So is a function that cannot be checked on its own: one that only the calls of its
    /// translation unit enter, whose code the compiler fitted to those calls (a parameter
    /// left out or moved, a value its callers never pass taken as never passed), so that
    /// compared with the source under the source's signature it differs, and is the source
    /// function only as its callers call it (`verify::private_conventions`).  What such a
    /// function is given by a call is then in no known register: the secrets of a caller
    /// reach its instructions as the caller's own code passes them, and the caller's check
    /// is what checks them, on the paths of the caller, like the instructions of a
    /// function the binary has inline.
    pub(crate) fn follows(&self, name: &str) -> bool {
        self.given.followed(name)
    }

    /// The entry word a getter returned on every returning path, if the checks found one.
    pub(crate) fn slot_return(&self, name: &str) -> Option<u32> {
        self.given.slot_return(name)
    }

    /// The pointer parameters of `name` behind which it stores secrets only where the
    /// argument is not null (see `Checker::nonnull_stores`).
    pub(crate) fn nonnull_stores(&self, name: &str) -> Option<&BTreeSet<usize>> {
        self.given.nonnull_stores(name)
    }

    /// The words in static objects that `name` may leave secret (see
    /// [`Checker::fixed_stores`]).
    pub(crate) fn fixed_stores(&self, name: &str) -> Option<&BTreeSet<u32>> {
        self.given.fixed_stores(name)
    }

    /// The words `name` writes behind its pointer parameters on every path that returns.
    pub(crate) fn written(&self, name: &str) -> Option<&Writes> {
        self.given.written(name)
    }

    /// The code of the image that does not return to its caller, by address (Thumb bit
    /// clear), with the name the claim then names (see [`Checker::fatal_condition`]): the
    /// code of the functions the source declares `_Noreturn` / `noreturn`, and the stack
    /// protector's handler ([`STACK_CHK_FAIL`]).
    ///
    /// By address, of the function whose code is there: never of every function of a name.
    /// Two units may each have a static function of one name, one of which returns; a
    /// branch on a secret into a call of the one that returns is a leak like any other
    /// (see `verify::ct_hooks::ct_noreturn`, which makes the map).  It replaces what
    /// [`Spec::new`] could tell without knowing where each function's code is: the names
    /// under which no function of the source returns.
    pub(crate) fn set_noreturn(&mut self, at: HashMap<u32, String>) {
        self.noreturn = Arc::new(at);
    }

    /// The functions whose code is in the image, by name with their number of parameters:
    /// those a call that gives them secrets checks as constant time for what it gives them.
    ///
    /// Not a name whose functions do not carry the same marks ([`Spec::refused`]): nothing
    /// is read under such a name, the code of its functions included.
    pub fn set_bodies(&mut self, mut bodies: HashMap<String, usize>) {
        bodies.retain(|n, _| !self.program.refused.1.contains(n));
        self.bodies = Some(Arc::new(bodies));
    }

    /// The number of parameters of `name` if it is a function a call giving it secrets checks
    /// as constant time (see [`Checker::call_body_public`]).
    pub fn body(&self, name: &str) -> Option<usize> {
        self.bodies.as_ref()?.get(name).copied()
    }

    /// May a call to `name` that was given secrets leave secrets in memory?  Always for a
    /// function whose code is not checked here.
    pub fn is_dirty(&self, name: &str) -> bool {
        self.body(name).is_none() || self.given.dirty(name)
    }

    /// The same, with the functions of `dirty` taken to leave secrets in memory.
    pub fn with_dirty(&self, dirty: &HashSet<String>) -> Spec {
        let mut s = self.clone();
        s.given.edit().dirty.extend(dirty.iter().cloned());
        s
    }

    /// Is the value a call to `name` returns independent of the secrets the call gives it, as
    /// far as the checks so far say?  Only for a function whose code is checked here (see
    /// [`Checker::returned`]); taken so until its check says otherwise, which the driver
    /// settles (`verify::ct_hooks::ct_auto`).
    pub fn returns_public(&self, name: &str) -> bool {
        self.body(name).is_some() && !self.given.secret_ret(name)
    }

    /// The same, with the functions of `names` taken to return a value that may depend on the
    /// secrets they are given.
    pub fn with_secret_ret(&self, names: &HashSet<String>) -> Spec {
        let mut s = self.clone();
        s.given.edit().secret_ret.extend(names.iter().cloned());
        s
    }

    /// The pointer parameters (by position) behind which a call to `name`, given secrets, may
    /// store values that depend on them, where that is all it may leave in memory (see
    /// [`Checker::dirty_params`]).
    pub fn dirty_params(&self, name: &str) -> Vec<usize> {
        (self.given.dirty_params(name)).map_or_else(Vec::new, |s| s.iter().copied().collect())
    }

    /// Where behind its pointer parameter `i` (of [`Spec::dirty_params`]) a call to `name`,
    /// given secrets, may store values that depend on them: a mask of the words from the
    /// address the parameter holds on (see [`Checker::dirty_extents`]), `None` where no bound
    /// is known.
    pub fn dirty_extent(&self, name: &str, i: usize) -> Option<u64> {
        self.store_mask(name, i).and_then(|m| u64::try_from(m).ok())
    }

    pub(crate) fn store_mask(&self, name: &str, i: usize) -> Option<StoreMask> {
        (self.given.dirty_extents(name)).and_then(|e| e.get(&i).copied().flatten())
    }

    /// The same, with the functions of `extents` taken to store secrets behind those of their
    /// pointer parameters at most in those words (see [`Spec::dirty_extent`]; the words
    /// only grow, and `None` is every offset).
    pub fn with_dirty_extents(&self, extents: &HashMap<String, BTreeMap<usize, Option<u64>>>) -> Spec {
        self.with_store_masks(extents)
    }

    pub(crate) fn with_store_masks<M: Copy + Into<StoreMask>>(
        &self,
        extents: &HashMap<String, BTreeMap<usize, Option<M>>>,
    ) -> Spec {
        let mut s = self.clone();
        let maps = s.given.edit();
        for (n, e) in extents {
            let have = maps.dirty_extents.entry(n.clone()).or_default();
            for (&i, &w) in e {
                join_mask(have, i, w.map(Into::into));
            }
        }
        s
    }

    /// The words behind its pointer parameter `i` that a call to `name` writes on every path
    /// that returns (see [`Checker::written_words`]), as a mask (0 where none is known), and
    /// whether that is only where the argument is not null.
    pub fn written_words(&self, name: &str, i: usize) -> (u64, bool) {
        (self.given.written(name))
            .and_then(|w| w.direct.get(&i))
            .map(|&(mask, nonnull)| (mask as u64, nonnull))
            .unwrap_or((0, false))
    }

    /// The same, with the functions of `written` taken to write those words behind their
    /// pointer parameters on every path that returns (see [`Spec::written_words`]), and no
    /// other function any.  (Unlike the extents, these may shrink from one check to the
    /// next: every result that took one is checked again when it changes, see
    /// `verify::ct_hooks::ct_auto`.)
    pub fn with_written(&self, written: &HashMap<String, BTreeMap<usize, (u64, bool)>>) -> Spec {
        let mut s = self.clone();
        s.given.edit().written = written
            .iter()
            .map(|(n, w)| {
                (
                    n.clone(),
                    Writes {
                        direct: w.iter().map(|(&i, &(m, z))| (i, (m.into(), z))).collect(),
                        ..Writes::default()
                    },
                )
            })
            .collect();
        s
    }

    /// The same, with the functions of `params` taken to store secrets behind those of their
    /// pointer parameters.
    pub fn with_dirty_params(&self, params: &HashMap<String, BTreeSet<usize>>) -> Spec {
        let mut s = self.clone();
        let maps = s.given.edit();
        for (n, p) in params {
            maps.dirty_params
                .entry(n.clone())
                .or_default()
                .extend(p.iter().copied());
        }
        s
    }

    /// Does the code at `start` only lead to a call to a function declared not to return?
    /// Straight-line code (anything that does not transfer control, unconditional branches
    /// followed) up to a `BL` to such a function: its name.  A conditional branch, an IT
    /// block, any other call, a return or a computed jump answers no.
    pub fn leads_to_noreturn(&self, image: &Image, start: u32) -> Option<String> {
        if self.noreturn.is_empty() {
            return None;
        }
        let mut a = start & !1;
        for _ in 0..64 {
            let insn = image
                .read(a, 4)
                .or_else(|| image.read(a, 2))
                .and_then(|b| crate::thumb::decode::decode(b, a, false))?;
            let pc = |r: Option<u8>| r == Some(15);
            match insn.op {
                Op::Bl { target } => return self.noreturn.get(&(target & !1)).cloned(),
                Op::B {
                    cond: crate::thumb::decode::Cond::Al,
                    target,
                } => {
                    a = target;
                    continue;
                }
                Op::Dp { rd, .. } if !pc(rd) => {}
                Op::ShiftReg { rd, .. } | Op::Movt { rd, .. } | Op::Adr { rd, .. } | Op::Mul { rd, .. } if rd != 15 => {
                }
                Op::Load { rt, .. } if rt != 15 => {}
                Op::Store { .. } | Op::StoreDual { .. } | Op::StoreMulti { .. } => {}
                Op::LoadDual { rt, rt2, .. } if rt != 15 && rt2 != 15 => {}
                _ => return None,
            }
            a = a.wrapping_add(insn.len as u32);
        }
        None
    }

    /// The same, with the functions of `need` marked constant time for (at least) the secrets
    /// listed there, in addition to their own marks.
    pub fn with_callees(&self, need: &HashMap<String, Need>) -> Spec {
        let mut spec = self.clone();
        let s = spec.given.edit_callees(need.keys());
        for (name, n) in need {
            // (A function marked here already is checked for what its marks say, for any
            // caller: assuming nothing of its arguments, unless an earlier call of this gave
            // it facts.)
            let known = s.funcs.contains_key(name);
            let marks = s.funcs.entry(name.clone()).or_default();
            let mut have = Need {
                marks: std::mem::take(marks),
                memory: s.memory.contains(name),
                places: s.places.remove(name).unwrap_or_default(),
                regs: s.regs.get(name).copied().unwrap_or(0),
                facts: if known {
                    s.facts.get(name).cloned()
                } else {
                    n.facts.clone()
                },
            };
            have.union(n);
            match have.facts {
                Some(f) if !f.is_empty() => {
                    s.facts.insert(name.clone(), f);
                }
                _ => {
                    s.facts.remove(name);
                }
            }
            *marks = have.marks;
            if have.memory {
                s.memory.insert(name.clone());
            } else if !have.places.is_empty() {
                s.places.insert(name.clone(), have.places);
            }
            if have.regs != 0 {
                s.regs.insert(name.clone(), have.regs);
            }
        }
        spec
    }

    /// The checker for one attempt at proving function `fid`, given the symbolic arguments the
    /// verifier made for it (`args[i]` as the source sees parameter `i`, `words[i]` the
    /// registers or stack words that carry it) and the preconditions of the function.
    pub fn checker(
        self: &Arc<Self>,
        ctx: &mut Ctx,
        prog: &Program,
        fid: u32,
        args: &[T],
        words: &[Vec<T>],
        pre: &[T],
    ) -> Option<Checker> {
        self.checker_with(ctx, prog, fid, args, words, pre, &[])
    }

    /// [`Spec::checker`], with `others` the values every other register holds at the entry
    /// (the core registers but the stack pointer and the return address, the floating-point
    /// registers, the flags), with their names and bits (see [`reg_bit`]).  Where the
    /// function is checked for callers that may leave secrets in registers that carry none of
    /// its parameters ([`Need::regs`]), those of `others` in that mask that are no
    /// parameter's (not among `args` or `words`) are secret.
    ///
    /// Soundness.  A call passes the callee every register, whatever its prototype says; the
    /// callee's code may read any of them (a compiled C function only saves and restores
    /// those that carry no parameter, but nothing is assumed of the code).  A call that is
    /// given secrets in such a register says so (see [`Checker::call_body_places`]); the
    /// callee is then checked with every one of them secret, which covers whichever it is.
    #[allow(clippy::too_many_arguments)]
    pub fn checker_with(
        self: &Arc<Self>,
        ctx: &mut Ctx,
        prog: &Program,
        fid: u32,
        args: &[T],
        words: &[Vec<T>],
        pre: &[T],
        others: &[(T, String, u64)],
    ) -> Option<Checker> {
        let f = &prog.funcs[fid as usize];
        let marks = self.given.marks(&f.name)?;
        let mut c = Checker {
            spec: self.clone(),
            secret: HashSet::new(),
            bases: HashSet::new(),
            epochs: HashSet::new(),
            from: None,
            pre_raw: pre.to_vec(),
            pre: Vec::new(),
            mention: HashMap::new(),
            base_mention: HashMap::new(),
            shadow: HashMap::new(),
            shadow_mem: HashMap::new(),
            names: HashMap::new(),
            provisional: false,
            entry: (HashSet::new(), HashSet::new(), None),
            violation: None,
            branch_failures_only: true,
            after_indirect: false,
            later: BTreeMap::new(),
            violations: Vec::new(),
            continued: Vec::new(),
            continued_hyp: Vec::new(),
            past_unknown: 0,
            past_prover: None,
            past_models: Vec::new(),
            hyp_inputs: HashMap::new(),
            unchecked: BTreeSet::new(),
            cut: None,
            unknown: None,
            prov_fail: None,
            callees: BTreeSet::new(),
            needs: BTreeMap::new(),
            dirty: false,
            fixed_stores: BTreeSet::new(),
            dirty_params: BTreeSet::new(),
            nonnull_stores: BTreeSet::new(),
            pointer_inputs: BTreeMap::new(),
            private_outputs: (self.given.facts(&f.name))
                .map(|f| f.private_outputs.clone())
                .unwrap_or_default(),
            dirty_extents: BTreeMap::new(),
            store_masks: BTreeMap::new(),
            written: Vec::new(),
            written_words: BTreeMap::new(),
            written_masks: BTreeMap::new(),
            path_guards: BTreeMap::new(),
            guarded_words: None,
            count_params: HashMap::new(),
            path_sized: BTreeSet::new(),
            sized_writes: None,
            assumed_written: BTreeSet::new(),
            wants_written: BTreeSet::new(),
            fresh: Vec::new(),
            world_events: Vec::new(),
            base_params: HashMap::new(),
            last_pointees: Vec::new(),
            fatal: BTreeSet::new(),
            failing: false,
            assumed_clean: BTreeSet::new(),
            unsupported: None,
            steps: false,
            predicated: false,
            declassified: Vec::new(),
            released: Vec::new(),
            ptr_params: HashMap::new(),
            param_pub: Vec::new(),
            assumed_public: BTreeSet::new(),
            ret_secret: false,
            return_word: None,
            used_words: BTreeMap::new(),
            assumed_public_return: BTreeSet::new(),
            entry_public: HashMap::new(),
            entry_slots: (self.given.facts(&f.name))
                .map(|f| f.public_slots.clone())
                .unwrap_or_default(),
            footprint: Vec::new(),
            entry_world: false,
            entry_places: Vec::new(),
            facts: Vec::new(),
            spans: HashMap::new(),
        };
        if !self.program.readonly.is_empty() {
            c.unsupported = Some(format!(
                "secret object {} is in read-only memory: the analysis reads its contents as constants",
                self.program.readonly.join(", ")
            ));
        }
        let names = param_names(f);
        for (i, &a) in args.iter().enumerate().take(names.len()) {
            let mark = marks.get(i).copied().unwrap_or_default();
            let name = if names[i].is_empty() {
                format!("argument {}", i + 1)
            } else {
                names[i].clone()
            };
            // The symbols of the value as the source sees it, and of the words that carry it
            // (named by their position when there are several).
            let ty = f.ty.params.get(i).copied().unwrap_or(0);
            let slice = crate::rust::slice_max_len(prog, ty).is_some()
                || crate::rust::tagged::slice_variant(prog, ty).is_some();
            let thin = crate::rust::tagged::thin_variant(prog, ty);
            let raw = crate::rust::tagged::raw_variant(prog, ty);
            let mut leaves: Vec<T> = Vec::new();
            let w = words.get(i).map_or(&[][..], |w| &w[..]);
            if prog.is_integer(ty) && w == [a] && ctx.tm.width(a) == 32 && matches!(ctx.tm.node(a), Node::Sym(_)) {
                c.count_params.insert(a, i);
            }
            if (slice || raw.is_some()) && (mark.pointee || mark.value) && w.len() != 2 {
                c.unsupported = Some(format!("expected both words of Rust parameter {name}"));
            }
            for (j, &x) in w.iter().enumerate() {
                let label = match w.len() {
                    1 => name.clone(),
                    2 if raw.is_some() => format!("{name}.{}", ["tag", "data"][j]),
                    2 if slice => format!("{name}.{}", ["data", "len"][j]),
                    2 => format!("{name}.{}", ["lo", "hi"][j]),
                    _ => format!("{name}.word{j}"),
                };
                for l in sym_leaves(ctx, x) {
                    c.names.entry(l).or_insert_with(|| label.clone());
                    leaves.push(l);
                }
            }
            // A native Rust aggregate's private address is supplied by the
            // caller. The value consists only of the words above, including
            // when a large argument arrives indirectly through that address.
            if !slice
                && thin.is_none()
                && !crate::rust::native_copy(prog, fid, ty)
                && !prog.rust_transparent.contains_key(&ty)
                && crate::rust::tagged::native_scalar_pair(prog, fid, ty).is_none()
            {
                for l in sym_leaves(ctx, a) {
                    c.names.entry(l).or_insert_with(|| name.clone());
                    leaves.push(l);
                }
            }
            leaves.sort_unstable();
            leaves.dedup();
            if mark.value {
                c.secret.extend(leaves.iter().copied());
            }
            // The caller may have written public fields in a secret
            // context or beside secrets at fixed addresses (#74).
            if mark.public_mask() != 0 {
                for &l in &leaves {
                    c.entry_public.insert(l, mark.public_mask());
                }
            }
            // The value mark covers both words. For an explicit tag
            // followed by a pointer, only word 1 addresses memory.
            if raw.is_some()
                && let Some(&data) = w.get(1)
            {
                leaves = sym_leaves(ctx, data);
            }
            // The value of a slice includes the count, but only its
            // first word points to the elements marked by *parameter.
            if mark.pointee {
                if slice && let Some(&data) = w.first() {
                    leaves = sym_leaves(ctx, data);
                }
                c.bases.extend(leaves.iter().copied());
                for &l in &leaves {
                    c.base_params.insert(l, i);
                }
            }
            // What is declared public behind a pointer parameter (see `Checker::public_at`).
            let pointer_ty = thin.map_or(raw.unwrap_or(ty), |(inner, _)| inner);
            if prog.is_ptr(pointer_ty) {
                let word = match *w {
                    [_, data] if raw.is_some() => Some(data),
                    [data] if thin.is_some() || data == a => Some(data),
                    _ => None,
                };
                if let Some(word) = word
                    && ctx.tm.width(word) == 32
                    && matches!(ctx.tm.node(word), Node::Sym(_))
                {
                    c.pointer_inputs.insert(i, word);
                }
                for &l in &leaves {
                    c.ptr_params.insert(l, i);
                }
            }
            let rec = match prog.pointee(pointer_ty).map(|t| prog.ty(t)) {
                Some(&crate::c::ast::Type::Record(r)) => Some(r),
                _ => None,
            };
            // (What this function's own declarations say: never those of another function
            // of its name, which are no assumption about this one's callers.)
            let all = (self.program.declared.own.get(&fid)).is_some_and(|s| s.contains(&i));
            if mark.pointee && (all || rec.is_some_and(|r| self.program.declared.whole.contains_key(&r))) {
                c.unsupported = Some(format!(
                    "the memory {name} points to is checked as secret, and declared public"
                ));
            }
            c.param_pub.push((all.then(|| format!("{}:*{name}", f.name)), rec));
            // What every call shows of the argument: no address of the run is 0 (see
            // [`Facts`]), `(p + lo - 1) mod 2^32 < 2^32 - n`, of the value as the source sees
            // it and of the word that carries it.
            if let Some(&(lo, n)) = self.given.facts(&f.name).and_then(|x| x.spans.get(&i))
                && n > 0
                && n < 1 << 32
            {
                let carried: Vec<T> = (w.len() == 1).then(|| w[0]).into_iter().chain([a]).collect();
                for t in carried {
                    if ctx.tm.width(t) != 32 {
                        continue;
                    }
                    let first = ctx.tm.add_const(t, (lo - 1) as u64);
                    let room = ctx.tm.konst(32, (1u64 << 32) - n);
                    let fact = ctx.tm.ult(first, room);
                    if !c.facts.contains(&fact) {
                        c.facts.push(fact);
                        c.pre_raw.push(fact);
                    }
                    if let [l] = sym_leaves(ctx, t)[..]
                        && l == t
                    {
                        c.spans.insert(l, (i, lo, n));
                    }
                }
            }
        }
        // Checked for callers that may leave secrets in the registers that carry no parameter.
        if let Some(mask) = self.given.regs(&f.name) {
            let mut params: HashSet<T> = HashSet::new();
            for &a in args.iter().chain(words.iter().flatten()) {
                params.extend(sym_leaves(ctx, a));
            }
            for (r, label, bit) in others {
                if mask & bit == 0 {
                    continue;
                }
                for l in sym_leaves(ctx, *r) {
                    if !params.contains(&l) {
                        c.names.entry(l).or_insert_with(|| format!("{label} at the entry"));
                        c.secret.insert(l);
                    }
                }
            }
        }
        // Checked for a caller that may have left secrets anywhere in memory: every byte the
        // function reads from memory it was not given (world memory from the entry on) is secret.
        if self.given.memory(&f.name) {
            c.entry_world = true;
        } else if let Some(words) = self.given.places(&f.name) {
            // Checked for callers that left secrets in memory only at these words: they are
            // secret in every snapshot (see `Checker::meets_entry_places`), as runs of bytes.
            c.entry_places = fixed_runs(words);
        }
        c.entry = (c.secret.clone(), c.epochs.clone(), c.from);
        c.refresh(ctx);
        Some(c)
    }
}

/// Add the words `w` (`None`: every offset) to what `extents` holds for parameter `i`.
pub fn join_extent(extents: &mut BTreeMap<usize, Option<u64>>, i: usize, w: Option<u64>) {
    join_mask(extents, i, w);
}

pub(crate) fn join_mask<M: Copy + Default + std::ops::BitOr<Output = M>>(
    extents: &mut BTreeMap<usize, Option<M>>,
    i: usize,
    w: Option<M>,
) {
    let e = extents.entry(i).or_insert(Some(M::default()));
    *e = match (*e, w) {
        (Some(a), Some(b)) => Some(a | b),
        _ => None,
    };
}

/// Join possible secret stores across paths, copies and checks of a
/// helper. One store that can occur with a null argument permanently
/// removes the guard for that parameter, even if the mask is unchanged.
pub(crate) fn join_store_param(params: &mut BTreeSet<usize>, guarded: &mut BTreeSet<usize>, i: usize, nonnull: bool) {
    let first = params.insert(i);
    if !nonnull {
        guarded.remove(&i);
    } else if first {
        guarded.insert(i);
    }
}

/// Add all aligned words meeting [lo, hi). Reject wrapping ranges and
/// sets too large to track, as in [`Need::union`].
fn add_fixed_words(lo: u64, hi: u64, words: &mut BTreeSet<u32>) -> Option<()> {
    if hi > 1 << 32 || lo >= hi {
        return (lo == hi).then_some(());
    }
    let (first, last) = (lo / 4, (hi - 1) / 4);
    if last - first >= PLACE_WORDS as u64 {
        return None;
    }
    words.extend((first..=last).map(|j| (4 * j) as u32));
    (words.len() <= PLACE_WORDS as usize).then_some(())
}

/// Consecutive runs of aligned words as half-open byte ranges.
pub(crate) fn fixed_runs(words: &BTreeSet<u32>) -> Vec<(u64, u64)> {
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for &w in words {
        let (lo, hi) = (w as u64, w as u64 + 4);
        match runs.last_mut() {
            Some(r) if r.1 == lo => r.1 = hi,
            _ => runs.push((lo, hi)),
        }
    }
    runs
}

/// The words of a mask (bit `j`: bytes `4j` to `4j + 3`) that the bytes `lo` to `hi - 1`
/// meet, if they all lie below [`STORE_BYTES`].
fn word_mask(lo: u64, hi: u64) -> Option<StoreMask> {
    if hi > STORE_BYTES as u64 || lo > hi {
        return None;
    }
    if lo == hi {
        return Some(0);
    }
    Some((lo / 4..=(hi - 1) / 4).fold(0 as StoreMask, |m, j| m | (1 << j)))
}

/// The runs of words a mask holds (see [`Checker::dirty_extents`]), as (first byte, byte
/// count).
pub fn word_runs_of(mask: u64) -> Vec<(u32, u32)> {
    store_runs(mask.into())
}

pub(crate) fn store_runs(mask: StoreMask) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut j = 0;
    while j < StoreMask::BITS {
        if mask & (1 << j) == 0 {
            j += 1;
            continue;
        }
        let start = j;
        while j < StoreMask::BITS && mask & (1 << j) != 0 {
            j += 1;
        }
        out.push((4 * start, 4 * (j - start)));
    }
    out
}

/// The least `c` at most `max` such that the unsigned value of `t` is at most `c` on this
/// path, if the path condition shows one (`implied_briefly`: a bound it proves).
fn bound(ctx: &mut Ctx, t: T, max: u64) -> Option<u64> {
    if let Some(k) = ctx.tm.as_const(t) {
        return (k <= max).then_some(k);
    }
    let w = ctx.tm.width(t);
    let mut hi = ctx.tm.ubound(t, 0).min(max);
    let c = ctx.tm.konst(w, hi);
    let g = ctx.tm.ule(t, c);
    if !ctx.tm.is_true(g) && !ctx.implied_briefly(g) {
        return None;
    }
    let mut lo = 0u64;
    // (The least such `c` in [lo, hi]: `hi` is one.)
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let c = ctx.tm.konst(w, mid);
        let g = ctx.tm.ule(t, c);
        if ctx.tm.is_true(g) || ctx.implied_briefly(g) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    Some(hi)
}

/// The bytes from `addr` on (`size` of them, a term) as offsets from `base`, enclosed in
/// [lo, hi) with both below `limit`, if the terms and the path condition show it: `addr` is
/// `base` plus a constant `k` plus terms with positive factors whose sum `d` the path
/// condition bounds (see [`bound`]), and the offsets are then `k` to `k + d + size - 1`.
fn enclose(ctx: &mut Ctx, addr: T, base: T, size: T, limit: u64) -> Option<(u64, u64)> {
    if ctx.tm.width(addr) != 32 || ctx.tm.width(base) != 32 {
        return None;
    }
    let (ta, ka) = ctx.tm.linear(addr);
    let (tb, kb) = ctx.tm.linear(base);
    let mut rest: BTreeMap<T, i64> = BTreeMap::new();
    // (Factors modulo 2^32, as signed numbers.)
    for (t, c) in ta {
        *rest.entry(t).or_default() += c as u32 as i32 as i64;
    }
    for (t, c) in tb {
        *rest.entry(t).or_default() -= c as u32 as i32 as i64;
    }
    rest.retain(|_, c| *c != 0);
    if rest.values().any(|&c| c < 0) {
        return None;
    }
    let k = (ka as u32).wrapping_sub(kb as u32) as u64;
    if k >= limit {
        return None;
    }
    let mut d = ctx.tm.konst(32, 0);
    for (&t, &c) in &rest {
        if ctx.tm.width(t) != 32 {
            return None;
        }
        let f = ctx.tm.konst(32, c as u32 as u64);
        let x = ctx.tm.mul(t, f);
        d = ctx.tm.add(d, x);
    }
    let bd = bound(ctx, d, limit)?;
    let bs = bound(ctx, size, limit)?;
    let mut hi = k + bd + bs;
    // (Tighter where the sum has a bound of its own, as when the size is what is left of a
    // buffer past the offset: `d + size`, both at most `limit`, does not wrap around, and
    // the last byte is at `k + d + size - 1`.)
    if bd > 0 && bs > 0 && ctx.tm.width(size) == 32 {
        let sum = ctx.tm.add(d, size);
        if let Some(b) = bound(ctx, sum, bd + bs) {
            hi = hi.min(k + b);
        }
    }
    if hi > limit {
        return None;
    }
    // A pre-incrementing loop may express buffer[i] as base + k
    // + stride * (i + 1), where k names the preceding word (#74).
    // Preserve that word only when this path proves the displacement
    // reaches the next word, including after machine-width wrapping.
    let next = 4 - k % 4;
    let lo = if bd >= next {
        let n = ctx.tm.konst(32, next);
        let after = ctx.tm.ule(n, d);
        if ctx.implied_briefly(after) { k + next } else { k }
    } else {
        k
    };
    Some((lo.min(hi), hi))
}

/// Does the term `t` read memory?
fn has_load(ctx: &Ctx, t: T) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![t];
    while let Some(x) = stack.pop() {
        if !seen.insert(x) {
            continue;
        }
        match ctx.tm.node(x) {
            Node::Load(..) => return true,
            n => stack.extend(crate::bv::Prover::children_of(n)),
        }
    }
    false
}

/// Symbols in a term.
fn sym_leaves(ctx: &Ctx, t: T) -> Vec<T> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![t];
    while let Some(x) = stack.pop() {
        if !seen.insert(x) {
            continue;
        }
        match ctx.tm.node(x) {
            Node::Sym(_) => out.push(x),
            Node::Load(..) => {}
            n => stack.extend(crate::bv::Prover::children_of(n)),
        }
    }
    out
}

/// Where a store outside the frame lands, as far as its address shows (see
/// [`Checker::dest_kind`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Dest {
    /// A local object of the function (its frame).
    Frame,
    /// Secret memory: a secret object (`None`) or the memory of a pointer parameter marked
    /// secret (its position).
    Secret(Option<usize>),
    /// The memory of a pointer parameter not marked secret (its position).
    Param(usize),
    /// Anywhere else.
    Other,
}

/// A failed obligation with the two runs that show it.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Violation {
    pub reason: String,
    /// The instruction.
    pub addr: u32,
    /// Two secret inputs (with the same public inputs) for which the two runs differ.
    pub witness: String,
    /// Coverage point of the source branch with the same condition, if there is one.
    pub cov: Option<u32>,
}

impl Violation {
    /// The violation as the report says it: the reason, where (the address, with the function
    /// of `image` and the offset in it, and `source`, its source line), and the witness.
    pub fn text(&self, image: &Image, source: Option<&(String, u32)>) -> String {
        let at = match (image.symbols.iter())
            .find(|s| s.kind == SymKind::Func && self.addr >= s.addr && self.addr - s.addr < s.size.max(1))
        {
            Some(s) => format!("{:#x} <{}+{:#x}>", self.addr, s.name, self.addr - s.addr),
            None => format!("{:#x}", self.addr),
        };
        let src = match source {
            Some((f, l)) => format!(" (source {f}:{l})"),
            None => String::new(),
        };
        format!("{} at {at}{src}: {}", self.reason, self.witness)
    }
}

/// How a value is shown in a witness.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub enum Show {
    Cond,
    Value,
}

/// Policy for an argument of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Arg {
    /// Must be public and must not point into secret memory.
    Public,
    /// A public size, never dereferenced by the memory routine.
    Length,
    /// May depend on secrets (a secret parameter of a constant-time callee, the fill byte of memset).
    Value,
    /// Must be public, may point into secret memory.
    Pointee,
}

pub struct Checker {
    spec: Arc<Spec>,
    /// Symbols of the first copy that stand for secrets.
    secret: HashSet<T>,
    /// Symbols the memory behind which is secret.
    bases: HashSet<T>,
    /// World-memory snapshots of which every byte is secret, and the first snapshot from which
    /// all are (after a call that was given secrets).
    epochs: HashSet<u32>,
    from: Option<u32>,
    pre_raw: Vec<T>,
    /// The preconditions as they hold for the second copy.
    pre: Vec<T>,
    mention: HashMap<T, bool>,
    base_mention: HashMap<T, bool>,
    shadow: HashMap<T, T>,
    shadow_mem: HashMap<u32, u32>,
    /// Display names of input symbols.
    names: HashMap<T, String>,
    /// Obligations of a loop step started from an arbitrary state: a failure is not a violation.
    provisional: bool,
    /// The secrets of a path from the entry, kept while loop steps add their own.
    entry: (HashSet<T>, HashSet<u32>, Option<u32>),
    /// The first violation found (the verdict's).
    pub violation: Option<Violation>,
    /// The only timing obligations that failed are branch conditions.
    /// Such failures leave memory unchanged on each path.
    pub(crate) branch_failures_only: bool,
    /// This path went through an unchecked indirect call that could
    /// read secrets. All its effects remain secret. Further calls are
    /// checked separately, never used to establish a proof (#74).
    pub(crate) after_indirect: bool,
    pub(crate) later: BTreeMap<String, Need>,
    /// Every distinct violation found, the first included, in the order found: at most
    /// [`MAX_VIOLATIONS`], one per instruction and reason (see `Checker::fail`).
    pub violations: Vec<Violation>,
    /// The values whose obligations failed, with the path condition where they did: the checks
    /// that follow take them as revealed there (see [`Checker::continue_past`]); and whether
    /// the value is the condition of a branch the path takes (see [`Checker::independent`]).
    continued: Vec<(T, Vec<T>, bool)>,
    /// The hypotheses they give for the second copy, each with its place in `continued`.
    continued_hyp: Vec<(T, usize)>,
    /// Obligations past a violation the solver left open (see [`PAST_UNKNOWN`]).
    past_unknown: u32,
    /// The solver of the obligations past a violation (see [`Checker::check_past`]).
    past_prover: Option<Box<crate::bv::Prover>>,
    /// The last counterexamples found (two runs that differ), most recent first, from which
    /// the obligations past a violation are first tried without the solver (see
    /// [`Checker::pair_witness`]).
    past_models: Vec<Env>,
    /// The secret inputs of the second copy each hypothesis of `continued_hyp` reads (see
    /// [`Checker::pair_witness`]).
    hyp_inputs: HashMap<T, Vec<T>>,
    /// The instructions past the first violation whose obligations were not settled: the
    /// solver gave up on them, or the checks had stopped (see [`Checker::stopped`]).  The
    /// list of violations is then cut short, which the report says.
    pub(crate) unchecked: BTreeSet<u32>,
    /// Why the checks past the first violation stopped or left some open (the first reason).
    pub(crate) cut: Option<&'static str>,
    /// An obligation the prover gave up on.
    pub unknown: Option<String>,
    /// A failure in a loop step (the claim is then bounded).
    pub prov_fail: Option<String>,
    /// Constant-time functions given secrets: the result rests on them.
    pub callees: BTreeSet<String>,
    /// Functions with code in the image given secrets, with what they were given on any path:
    /// they are to be checked as constant time for (at least) that.
    pub needs: BTreeMap<String, Need>,
    /// The function may leave secrets in memory outside the places recorded
    /// in `fixed_stores` and `dirty_params` (see [`Checker::stored`]).
    pub dirty: bool,
    /// The aligned words of static objects the function or its callees may
    /// have written secrets to, over every path. As for [`Need::places`],
    /// after [`PLACE_WORDS`] of them the function is `dirty`.
    pub fixed_stores: BTreeSet<u32>,
    /// Pointer parameters behind which the function may store secrets
    /// (see [`Checker::secret_store_to`]).
    pub dirty_params: BTreeSet<usize>,
    /// Only parameters for which the path of *every* possible secret
    /// store shows the original argument was nonnull. Independent of
    /// whether a nonnull argument guarantees a write (`written_words`).
    pub(crate) nonnull_stores: BTreeSet<usize>,
    /// Unmodified pointer parameters carried in a single ABI word.
    pointer_inputs: BTreeMap<usize, T>,
    /// Sizes of borrowed temporaries. See [`Facts::private_outputs`].
    private_outputs: BTreeMap<usize, u32>,
    /// For each parameter of `dirty_params`, where behind it the function stores values that
    /// depend on the secrets: a mask of the 4-byte words from the address the parameter
    /// holds on (bit `j`: bytes `4j` to `4j + 3`, offsets below [`EXTENT_BYTES`]), or `None`
    /// where some such store is at an offset not known to lie there (see
    /// [`Checker::secret_store_sized`]). A store outside this public mask makes the
    /// extent unknown here, even if it still fits the wider internal mask.
    pub dirty_extents: BTreeMap<usize, Option<u64>>,
    /// The same extents up to `STORE_BYTES`, for tracking which bytes a call
    /// may have made secret in its caller (see `verify::ct_hooks::ct_event`).
    pub(crate) store_masks: BTreeMap<usize, Option<StoreMask>>,
    /// The bytes this path has written so far, for certain: (address, count).  Kept for
    /// [`Checker::written_words`], from the start of the path or segment (see
    /// [`Checker::wrote`]).
    written: Vec<(T, u32)>,
    /// Behind each pointer parameter (by position), the 4-byte words from the address it holds
    /// on (bit `j`: bytes `4j` to `4j + 3`, offsets below [`EXTENT_BYTES`]) that every path
    /// that returns has written (see [`Checker::return_written`]; `None` before the first
    /// return that constrains them), and whether a path on which the parameter is null was
    /// left out (the words then hold for an argument that is not null only).  A caller uses
    /// it to know which bytes of a local object a call gave a value to (see
    /// `verify::ct_hooks::local_secret_bytes`).
    pub written_words: BTreeMap<usize, (Option<u64>, bool)>,
    pub(crate) written_masks: BTreeMap<usize, (Option<StoreMask>, bool)>,
    // The conditional writes on this path and their intersection over
    // all returning paths. None until the first return.
    path_guards: BTreeMap<(usize, u32), StoreMask>,
    pub(crate) guarded_words: Option<BTreeMap<(usize, u32), StoreMask>>,
    // An exact, single-word scalar parameter can carry a wipe length.
    count_params: HashMap<T, usize>,
    path_sized: BTreeSet<(usize, usize)>,
    pub(crate) sized_writes: Option<BTreeSet<(usize, usize)>>,
    /// Callees whose [`Checker::written_words`] the result took (see [`Spec::written_words`]):
    /// it rests on their checks saying so.
    pub assumed_written: BTreeSet<String>,
    /// Callees given a local object of which some bytes were secret at the call only for
    /// holding a secret or an indeterminate value there, outside the words the callee may
    /// make secret (see `verify::ct_hooks::local_secret_bytes`), or callees that write words
    /// of memory where it may hold secrets (see [`Checker::fresh_from`]): the words the callee
    /// writes would make (or made) those public, and a check made before they were known is
    /// made again with them (see `verify::ct_hooks::ct_auto`).
    pub wants_written: BTreeSet<String>,
    /// Places of memory a callee gave values that depend on no secret, on this path: (snapshot,
    /// address, size, the number of places of `footprint` recorded before), from the snapshot
    /// after the call on (see [`Checker::fresh_from`]).
    fresh: Vec<(u32, T, u32, usize)>,
    /// The snapshots from which all of memory became secret on this path (each lowering of
    /// `from`, or not): a place of `fresh` holds only where none is between its snapshot and
    /// the one a load reads.
    world_events: Vec<u32>,
    /// The parameter (position) each symbol of `bases` stands for.
    base_params: HashMap<T, usize>,
    /// What the last [`Checker::call_body_public`] marked as pointing to secret memory, by argument.
    last_pointees: Vec<bool>,
    /// Functions declared not to return that the code calls after a branch on a condition
    /// that may depend on the secrets (see [`Checker::fatal_condition`]): the claim is for
    /// the runs that do not end in them.
    pub fatal: BTreeSet<String>,
    /// This path ends in a function declared not to return: no obligation on what follows.
    failing: bool,
    /// Functions given secrets that were taken not to leave secrets in memory: the result
    /// rests on their checks saying so.
    pub assumed_clean: BTreeSet<String>,
    pub unsupported: Option<String>,
    /// Loop steps were checked (a proof by induction).
    pub steps: bool,
    /// An instruction of an IT block was executed as a select (which the equivalence proof of
    /// some code cannot follow).
    pub predicated: bool,
    /// What the source declassifies on this path: (value, the source's path condition where it
    /// does), as the first copy computes them (see [`Checker::declassify`]).
    declassified: Vec<(T, Vec<T>)>,
    /// The hypotheses they give for the second copy.
    released: Vec<T>,
    /// The parameter (position) each symbol of a pointer parameter stands for.
    ptr_params: HashMap<T, usize>,
    /// Per parameter: the label of its declaration as one whose memory is public, if it is
    /// one, and the record it points to, if it points to one.
    param_pub: Vec<(Option<String>, Option<u32>)>,
    /// The declarations of public memory a load relied on (see `Checker::public_at`): the
    /// claim rests on them.
    pub assumed_public: BTreeSet<String>,
    /// On some path the function returns a value that may depend on the secrets (see
    /// [`Checker::returned`]).
    pub ret_secret: bool,
    // No return seen, the same word on every return, or no common word.
    pub(crate) return_word: Option<Option<u32>>,
    pub(crate) used_words: BTreeMap<String, u32>,
    /// Callees given secrets whose return value was taken as public: the result rests on
    /// their checks saying so (see [`Spec::returns_public`]).
    pub assumed_public_return: BTreeSet<String>,
    /// The words of memory at entry that all callers show to be public,
    /// by the symbol of the pointer parameter they follow (see
    /// [`Checker::public_words`]).
    entry_public: HashMap<T, StoreMask>,
    /// Internal pointers shown public at entry by all callers.
    entry_slots: BTreeSet<u32>,
    /// Places of memory that hold secrets in every snapshot from the first one on: (snapshot,
    /// address, size).  Secret values this function stored before a call, which the call
    /// leaves where they are (see [`Checker::keep_secret_stores`]).
    footprint: Vec<(u32, T, u32)>,
    /// Checked for a caller that may have left secrets anywhere in memory ([`Need::memory`]):
    /// every byte of memory is secret, in every snapshot, but the words of `entry_public` and
    /// what the function itself stores or a call leaves public (see
    /// [`Checker::load_secret_undeclared`]).
    entry_world: bool,
    /// Checked for callers that left secrets in memory only at fixed places ([`Need::places`]):
    /// those bytes, as ranges [start, end) of addresses, secret in every snapshot (see
    /// [`Checker::meets_entry_places`]).
    entry_places: Vec<(u64, u64)>,
    /// What every call of the function shows of its arguments ([`Need::facts`]), as conditions
    /// on the values its parameters hold at the entry (in this copy; their second copies are
    /// among `pre_raw`).  Assumed in the questions this check asks (see
    /// [`Checker::implied_here`]), never in the path condition: the equivalence proof does not
    /// rest on them.
    facts: Vec<T>,
    /// The symbols of the pointer parameters with a run of addresses of [`Need::facts`]: the
    /// parameter's position and the run (see [`Checker::span_of`]).
    spans: HashMap<T, (usize, i64, u64)>,
}

const SHADOW_MEM: u32 = 0xc000_0000;

/// A byte of memory: (snapshot, address).
type Byte = (u32, u64);

/// The secret inputs of the second copy: its memories (each with the memory of the first
/// copy it is the second copy of) and its symbols.
type Second = (HashMap<u32, u32>, HashSet<T>);

/// Most violations recorded for one function (distinct by instruction and reason); the checks
/// stop once there are this many.
pub const MAX_VIOLATIONS: usize = 1024;

/// The solver's conflicts allowed for an obligation checked after a violation was found (see
/// [`Checker::continue_past`]): the further violations cost a bounded amount of work.
const PAST_CONFLICTS: u64 = 1_000;

/// The work (thousands of propagations) the solver of the obligations past a violation may
/// spend in all, for one function (see [`Checker::check_past`]); past it every one is open.
const PAST_WORK: u64 = 3_000;

/// Most terms in a question past a violation tried without the solver (see
/// [`Checker::pair_witness`]); a larger one goes to the solver directly.
const PAIR_CONE: usize = 200_000;

/// Most counterexamples of the path's solver tried as the first run of the pairs for one
/// question past a violation (see [`Checker::pair_witness`]).
const PAIR_BASES: usize = 4;

/// Most pairs of runs tried for one question past a violation (see [`Checker::pair_witness`]).
const PAIR_TRIES: u32 = 64;

/// Obligations past a violation the solver may leave open (within [`PAST_CONFLICTS`]) before
/// the checks stop: the work spent on further violations is bounded.
const PAST_UNKNOWN: u32 = 4;

/// What is secret at the arrivals at a loop's cut point, joined over all of them (see
/// [`Checker::arrived`]): the state a loop step from there starts in (see
/// [`Checker::begin_step_from`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Secrets {
    secret: BTreeSet<T>,
    epochs: BTreeSet<u32>,
    from: Option<u32>,
    footprint: BTreeSet<(u32, T, u32)>,
    after_indirect: bool,
    nonbranch_failure: bool,
}

impl Secrets {
    /// Is everything `o` takes as secret secret here as well?
    pub fn covers(&self, o: &Secrets) -> bool {
        (self.after_indirect || !o.after_indirect)
            && (self.nonbranch_failure || !o.nonbranch_failure)
            && o.secret.is_subset(&self.secret)
            && o.epochs.is_subset(&self.epochs)
            && o.from.is_none_or(|f| self.from.is_some_and(|g| g <= f))
            && o.footprint.is_subset(&self.footprint)
    }
}

impl Checker {
    pub fn timing(&self) -> Timing {
        self.spec.timing
    }

    pub fn spec(&self) -> &Arc<Spec> {
        &self.spec
    }

    /// Nothing more to learn on this path.
    fn done(&self) -> bool {
        if self.failing {
            return true;
        }
        if self.provisional {
            self.prov_fail.is_some() || self.violation.is_some()
        } else {
            self.violations.len() >= MAX_VIOLATIONS || self.past_unknown >= PAST_UNKNOWN
        }
    }

    /// [`Checker::done`], for an obligation of the instruction at `at`: when the checks past
    /// the first violation have stopped, the instruction is one not checked (the list of
    /// violations is cut short there, see [`Checker::unchecked`]).
    fn stopped(&mut self, at: u32) -> bool {
        if !self.done() {
            return false;
        }
        if !self.failing && !self.provisional && self.violation.is_some() {
            self.cut.get_or_insert(if self.violations.len() >= MAX_VIOLATIONS {
                "the list holds its most violations"
            } else {
                "the solver's budget for checks past the first violation ran out"
            });
            self.unchecked.insert(at);
        }
        true
    }

    /// An obligation past the first violation (of the instruction at `at`) the solver did not
    /// settle: one not checked.
    fn past_open(&mut self, at: u32) {
        self.past_unknown += 1;
        self.cut
            .get_or_insert("the solver's budget for checks past the first violation ran out");
        self.unchecked.insert(at);
    }

    /// A violation was found (not in a loop step): the obligations checked now are past it
    /// (see [`Checker::continue_past`]).
    fn past(&self) -> bool {
        !self.provisional && self.violation.is_some()
    }

    /// The secret sets changed: forget what was derived from them.
    fn refresh(&mut self, ctx: &mut Ctx) {
        self.hyp_inputs.clear();
        self.mention.clear();
        self.base_mention.clear();
        self.shadow.clear();
        let raw = self.pre_raw.clone();
        self.pre.clear();
        for p in raw {
            if self.mentions(ctx, p) {
                let s = self.shadow_of(ctx, p);
                self.pre.push(s);
            }
        }
        self.release(ctx);
        self.rebuild_continued(ctx);
    }

    /// The source declassifies values on this path (`DECLASSIFY(e)` of `cverif.h`): `items`
    /// holds each value with the source's path condition at the point where it is released.
    /// Replaces what an earlier path declassified.
    ///
    /// Soundness.  `DECLASSIFY(e)` states that the value of `e` there may be revealed: the
    /// claim becomes that two runs with the same public inputs and the same released values
    /// take the same time.  The obligations are checked for the pairs of runs that satisfy,
    /// for each release on the path, `A' -> e = e'`, where `e` is the released value of the
    /// first copy, `A` the source's path condition when it was released, and `'` the second
    /// copy.  When `A'` holds the second copy follows the source's path to the same release
    /// (every branch the source took before it is in `A`, since a call, which a release is,
    /// is never inside an arm the source executes as a select), so `e'` is what it releases
    /// there and the hypothesis is the claim's own.  When `A'` does not hold, nothing is
    /// assumed about the pair: more pairs are checked than the claim requires, never fewer.
    /// Extra conjuncts of `A` (preconditions, a loop step's starting state) only make `A'`
    /// hold for fewer pairs, which again constrains fewer pairs.  The release is not tied to a
    /// moment: machine code that depends on the value before the source releases it is
    /// accepted, as the run reveals it anyway.
    pub fn declassify(&mut self, ctx: &mut Ctx, items: &[(T, Vec<T>)]) {
        if items.is_empty() && self.declassified.is_empty() {
            return;
        }
        self.declassified = items.to_vec();
        self.release(ctx);
    }

    /// The hypotheses of the values declassified on this path, for the current secrets.
    fn release(&mut self, ctx: &mut Ctx) {
        self.released.clear();
        for (e, at) in self.declassified.clone() {
            if !self.mentions(ctx, e) {
                continue;
            }
            let e2 = self.shadow_of(ctx, e);
            let same = ctx.tm.eq(e, e2);
            let mut reached = ctx.tm.tru();
            for &c in &at {
                let c2 = self.shadow_of(ctx, c);
                reached = ctx.tm.and(reached, c2);
            }
            let nreached = ctx.tm.not(reached);
            let h = ctx.tm.or(nreached, same);
            self.released.push(h);
        }
    }

    // ----- what is secret -----------------------------------------------------------------

    fn mentions_base(&mut self, ctx: &Ctx, t: T) -> bool {
        if self.bases.is_empty() {
            return false;
        }
        if let Some(&b) = self.base_mention.get(&t) {
            return b;
        }
        let mut stack = vec![(t, false)];
        while let Some((x, expanded)) = stack.pop() {
            if self.base_mention.contains_key(&x) {
                continue;
            }
            let node = ctx.tm.node(x);
            if let Node::Sym(_) | Node::Const(_) = node {
                self.base_mention.insert(x, self.bases.contains(&x));
                continue;
            }
            let kids = crate::bv::Prover::children_of(node);
            if expanded {
                let b = kids.iter().any(|k| self.base_mention.get(k) == Some(&true));
                self.base_mention.insert(x, b);
            } else {
                stack.push((x, true));
                stack.extend(
                    kids.into_iter()
                        .filter(|k| !self.base_mention.contains_key(k))
                        .map(|k| (k, false)),
                );
            }
        }
        self.base_mention[&t]
    }

    fn in_ranges(r: &[(u32, u32)], a: u32) -> bool {
        r.iter().any(|&(lo, hi)| a >= lo && a < hi)
    }

    /// Does the load of `size` bytes at `a` from snapshot `m` read secret memory?
    fn load_secret(&mut self, ctx: &Ctx, m: u32, a: T, size: u32) -> bool {
        self.load_secret_apart(ctx, m, a, size, &HashSet::new())
    }

    /// [`Checker::load_secret`], the places of `footprint` numbered in `apart` known not to
    /// meet the load (on this path, at this point: see [`Checker::public_words`]).
    fn load_secret_apart(&mut self, ctx: &Ctx, m: u32, a: T, size: u32, apart: &HashSet<usize>) -> bool {
        if m >= UNINIT_EPOCH {
            return false;
        }
        if let Some(label) = self.public_at(ctx, a, size) {
            if self.load_secret_undeclared(ctx, m, a, size, apart) {
                self.assumed_public.insert(label);
            }
            return false;
        }
        self.load_secret_undeclared(ctx, m, a, size, apart)
    }

    /// Is the memory of `size` bytes at `a` declared public: the name of the declaration.
    /// An object declared public, at a fixed address within it; a member declared public of
    /// an object of a structure type (or an array of them), at a fixed address within it;
    /// the memory of a pointer parameter declared public, at an address computed from it
    /// (and from no other pointer parameter); a member declared public (or within a record
    /// declared public as a whole) of the structure a pointer parameter points to, at a fixed
    /// offset from it.  The same through a pointer loaded from memory in place of the
    /// parameter, where the declarations tell what it points to (see
    /// [`Checker::pointee_of`]), the rest of the address holding no load and no pointer
    /// parameter.
    ///
    /// Soundness.  The declaration states that the memory never holds a value that depends on
    /// the secrets, in any run (an assumption the results name, as `assumed_public`; the
    /// claim becomes one about the programs of which it is true).  A value loaded there is
    /// then the same in two runs that load it from the same address, which is what the
    /// second copy assumes of a load that is not secret (the address is still its own term,
    /// checked like any other).  Which memory a load reads is told by its address: an access
    /// through a pointer stays within the object it points to, the source having defined
    /// behaviour, and a pointer to a structure points to one (or into an array of them), so
    /// a fixed offset from it is the member at that offset (in its element).  A pointer
    /// loaded from a member (or an object) of pointer type is a value of that type, whatever
    /// value it is: it points to what the declarations say every value of that member points
    /// to (memory declared public, or a structure of its type), whichever object that is;
    /// pointer arithmetic cannot leave that object, and the other terms of the address, which
    /// hold no load and no pointer parameter, are an offset within it.  The function itself
    /// storing a value that depends on the secrets there is a violation (see
    /// [`Checker::store_declared_public`]), and so is a call that gives secret memory for a
    /// parameter declared public, or one that stores secrets through a parameter given such
    /// memory.
    fn public_at(&self, ctx: &Ctx, a: T, size: u32) -> Option<String> {
        if !self.declares_public() {
            return None;
        }
        let p = &self.spec.program.declared;
        let (terms, k) = ctx.tm.linear(a);
        let k = k as u32;
        if terms.is_empty() {
            let end = k.checked_add(size)?;
            if let Some(o) = (p.objects.iter()).find(|o| o.0 <= k && end <= o.1) {
                return (!self.spec.program.objects.iter().any(|s| k < s.1 && end > s.0)).then(|| o.2.clone());
            }
            // A member of an object of a structure type.
            let o = (p.typed_objects.iter()).find(|o| o.0 <= k && end <= o.1)?;
            return p.member(o.2, k - o.0, size).map(str::to_string);
        }
        // One pointer parameter, added once; the other terms of the address mention none.
        let mut ptr = None;
        for &(t, c) in &terms {
            if let Some(&i) = self.ptr_params.get(&t) {
                if c != 1 || ptr.is_some() {
                    return None;
                }
                ptr = Some(i);
            }
        }
        let exact = terms.len() == 1;
        let (all, rec) = match ptr {
            Some(i) => {
                if !exact
                    && (terms.iter())
                        .filter(|(t, _)| !self.ptr_params.contains_key(t))
                        .any(|&(t, _)| sym_leaves(ctx, t).iter().any(|l| self.ptr_params.contains_key(l)))
                {
                    return None;
                }
                self.param_pub.get(i)?.clone()
            }
            None => {
                // A pointer loaded from memory, added once; the other terms hold no load and
                // mention no pointer parameter.
                let (base, pointee) = (terms.iter())
                    .filter(|&&(_, c)| c == 1)
                    .find_map(|&(t, _)| Some((t, self.pointee_of(ctx, t, 0)?)))?;
                if (terms.iter()).any(|&(t, _)| {
                    t != base
                        && (has_load(ctx, t) || sym_leaves(ctx, t).iter().any(|l| self.ptr_params.contains_key(l)))
                }) {
                    return None;
                }
                pointee
            }
        };
        if let Some(l) = all {
            return Some(l);
        }
        let r = rec?;
        if let Some(n) = p.whole.get(&r) {
            return Some(n.clone());
        }
        // A member: at a fixed offset, forward from the pointer.
        if !exact || k >= 1 << 31 {
            return None;
        }
        p.member(r, k, size).map(str::to_string)
    }

    /// What the pointer `t` points to, as far as the declarations tell (see [`Pointee`]): a
    /// pointer parameter, or a pointer loaded from a member of pointer type of a structure
    /// another such pointer points to (at a fixed offset from it), or from a global object at
    /// a fixed address.  A chain of such loads (`a->b->c`) is followed to a small depth.
    fn pointee_of(&self, ctx: &Ctx, t: T, depth: u32) -> Option<Pointee> {
        if let Some(&i) = self.ptr_params.get(&t) {
            return self.param_pub.get(i).cloned();
        }
        let Node::Load(_, pa) = *ctx.tm.node(t) else {
            return None;
        };
        if depth >= 8 || ctx.tm.width(t) != 32 {
            return None;
        }
        let p = &self.spec.program.declared;
        let (terms, k) = ctx.tm.linear(pa);
        let k = k as u32;
        if terms.is_empty() {
            let o = (p.object_slots.iter()).find(|o| o.0 <= k && k < o.1)?;
            return o.2.iter().find(|s| s.0 == k - o.0).map(|s| s.1.clone());
        }
        if terms.len() != 1 || terms[0].1 != 1 || k >= 1 << 31 {
            return None;
        }
        let (_, rec) = self.pointee_of(ctx, terms[0].0, depth + 1)?;
        p.slot(rec?, k).cloned()
    }

    /// Are the `size` bytes at offset `off` of a local object of type `ty` (a record, an array
    /// of records) declared public (see `Checker::public_at`)?  Then they do not depend on
    /// the secrets, whatever a call did to them; the declaration is recorded as relied on.
    pub fn public_in_object(&mut self, ty: Option<u32>, off: u32, size: u32) -> bool {
        let Some(&r) = ty.and_then(|t| self.spec.program.declared.types.get(&t)) else {
            return false;
        };
        match self.spec.program.declared.member(r, off, size) {
            Some(l) => {
                self.assumed_public.insert(l.to_string());
                true
            }
            None => false,
        }
    }

    /// The contents `pre` (offset, size, value) of a local object of type `ty` that a call at
    /// `at` may read: a value that depends on the secrets in a part declared public is a
    /// violation (see [`Checker::store_declared_public`]).
    pub fn object_declared_public(&mut self, ctx: &mut Ctx, ty: Option<u32>, pre: &[(u32, u8, Option<T>)], at: u32) {
        let Some(&r) = ty.and_then(|t| self.spec.program.declared.types.get(&t)) else {
            return;
        };
        for &(off, size, v) in pre {
            let Some(v) = v else { continue };
            if !self.mentions(ctx, v) || self.stopped(at) {
                continue;
            }
            if let Some(label) = self
                .spec
                .program
                .declared
                .member(r, off, size as u32)
                .map(str::to_string)
            {
                self.require(ctx, v, at, Show::Value, &|| {
                    format!("the value in {label}, declared public, depends on secrets")
                });
            }
        }
    }

    /// Is anything declared public (see `Checker::public_at`)?
    pub fn declares_public(&self) -> bool {
        let p = &self.spec.program.declared;
        !(p.objects.is_empty() && p.members.is_empty() && p.whole.is_empty() && p.params.is_empty() && !p.pointees)
    }

    /// The function stores `val` (`size` bytes) at `addr`, at the instruction at `at`: into
    /// memory declared public (see `Checker::public_at`), a value that depends on the
    /// secrets is a violation.
    pub fn store_declared_public(&mut self, ctx: &mut Ctx, addr: T, size: u32, val: T, at: u32) {
        if !self.mentions(ctx, val) {
            return;
        }
        if self.done() {
            if self.public_at(ctx, addr, size).is_some() {
                self.stopped(at);
            }
            return;
        }
        if let Some(label) = self.public_at(ctx, addr, size) {
            self.require(ctx, val, at, Show::Value, &|| {
                format!("the value stored into {label}, declared public, depends on secrets")
            });
        }
    }

    /// A memory routine called at `at` stores bytes that may depend on the secrets from
    /// `dest` on, or a function called there stores values that depend on them through its
    /// pointer parameter given `dest` (see [`Checker::dirty_params`]): into memory declared
    /// public, a violation.
    pub fn copy_into_declared_public(&mut self, ctx: &mut Ctx, dest: T, at: u32, callee: &str) {
        if self.done() {
            if self.public_at(ctx, dest, 1).is_some() {
                self.stopped(at);
            }
            return;
        }
        if let Some(label) = self.public_at(ctx, dest, 1) {
            let reason = format!("{callee} stores bytes that depend on secrets into {label}, declared public");
            self.fail(reason, at, "any input".into(), None, false);
        }
    }

    /// A call at `at` passes `v` for a parameter of `callee` whose memory `callee` declares
    /// public (argument `n`): a pointer into secret memory there is a violation.
    pub fn arg_declared_public(&mut self, ctx: &mut Ctx, v: T, n: usize, at: u32, callee: &str) {
        if self.points_secret(ctx, v) && !self.stopped(at) {
            let reason = format!(
                "argument {n} of the call to {callee} points to secret memory, and {callee} declares the memory it points to public"
            );
            self.fail(reason, at, "any input".into(), None, false);
        }
    }

    /// [`Checker::load_secret`] without what is declared public.
    fn load_secret_undeclared(&mut self, ctx: &Ctx, m: u32, a: T, size: u32, apart: &HashSet<usize>) -> bool {
        // Bytes at a fixed address in a part of the image that is not writable are the image's,
        // whatever was stored since: no secret, unless they belong to a secret object (which
        // makes the function unsupported anyway, see `Spec::readonly`).
        if let Some(k) = ctx.tm.as_const(a) {
            let (k, end) = (k as u32, (k as u32).wrapping_add(size));
            if end > k
                && self.spec.program.rom.iter().any(|&(lo, hi)| k >= lo && end <= hi)
                && !self.spec.program.objects.iter().any(|o| k < o.1 && end > o.0)
            {
                return false;
            }
        }
        // (Bytes a callee gave a value to, public, since the snapshot of `fresh`: see
        // `Checker::fresh_from`.  Memory secret as a whole before that, and the secret
        // places recorded before it, no longer hold there.)
        let fresh = self.fresh_at(ctx, m, a, size);
        if fresh.is_none() && (self.epochs.contains(&m) || self.from.is_some_and(|f| m >= f)) {
            return true;
        }
        // A load that might read a secret the callers left in memory may still
        // be a word they showed public behind this parameter. A later store to
        // that word is checked separately against `footprint` below.
        if fresh.is_none()
            && (self.entry_world || self.meets_entry_places(ctx, a, size))
            && !self.entry_public_at(ctx, m, a, size)
        {
            return true;
        }
        if (self.footprint.iter().enumerate()).any(|(i, &(from, w, n))| {
            m >= from
                && fresh.is_none_or(|(_, k)| i >= k)
                && !apart.contains(&i)
                && !Self::apart(ctx, (a, size), (w, n))
        }) {
            return true;
        }
        // A caller or an initializer can overwrite individual words
        // behind a marked pointer (#74). Trust the word in that snapshot
        // only. Stores in the snapshot are in the load term, but later
        // snapshots can hide stores through the marked pointer that
        // keep_secret_stores need not record in the footprint.
        if self.mentions_base(ctx, a) {
            // A store to a secret global is also absent from a helper's
            // summary and could overlap the word behind this pointer.
            let initialized = self.spec.program.objects.is_empty() && fresh.is_some_and(|(e, _)| e == m);
            if !initialized && !(m == 0 && self.entry_public_at(ctx, m, a, size)) {
                return true;
            }
        }
        if self.spec.program.objects.is_empty() {
            return false;
        }
        let (terms, k) = ctx.tm.linear(a);
        let k = k as u32;
        let secret: Vec<(u32, u32)> = self.spec.program.objects.iter().map(|o| (o.0, o.1)).collect();
        if terms.is_empty() {
            let end = k.wrapping_add(size);
            return secret.iter().any(|&(lo, hi)| k < hi && end > lo);
        }
        if Self::in_ranges(&secret, k) {
            return true;
        }
        if Self::in_ranges(&self.spec.program.public, k) {
            return false;
        }
        // An index into something of the image that is not a known object: it may be the secret
        // one.  Anything else is an offset from a pointer, which is not one into secret memory.
        Self::in_ranges(&self.spec.program.image, k)
    }

    /// Does `t` (syntactically) depend on a secret?
    pub fn mentions(&mut self, ctx: &Ctx, t: T) -> bool {
        if let Some(&b) = self.mention.get(&t) {
            return b;
        }
        let mut stack = vec![(t, false)];
        while let Some((x, expanded)) = stack.pop() {
            if self.mention.contains_key(&x) {
                continue;
            }
            let node = ctx.tm.node(x);
            match node {
                Node::Sym(_) => {
                    self.mention.insert(x, self.secret.contains(&x));
                    continue;
                }
                Node::Const(_) => {
                    self.mention.insert(x, false);
                    continue;
                }
                _ => {}
            }
            let kids = crate::bv::Prover::children_of(node);
            if expanded {
                let mut b = kids.iter().any(|k| self.mention.get(k) == Some(&true));
                if !b && let Node::Load(m, a) = *node {
                    let size = ctx.tm.width(x) as u32 / 8;
                    b = self.load_secret(ctx, m, a, size);
                }
                self.mention.insert(x, b);
            } else {
                stack.push((x, true));
                stack.extend(
                    kids.into_iter()
                        .filter(|k| !self.mention.contains_key(k))
                        .map(|k| (k, false)),
                );
            }
        }
        self.mention[&t]
    }

    /// Does the value `t` point into secret memory (as far as the term shows)?
    pub fn points_secret(&mut self, ctx: &Ctx, t: T) -> bool {
        if self.mentions_base(ctx, t) {
            return true;
        }
        let k = ctx.tm.linear(t).1 as u32;
        self.spec.program.objects.iter().any(|o| k >= o.0 && k < o.1)
    }

    fn shadow_mem_of(&mut self, m: u32) -> u32 {
        let n = self.shadow_mem.len() as u32;
        *self.shadow_mem.entry(m).or_insert(SHADOW_MEM + n)
    }

    /// The second copy of `t`: secret symbols renamed, secret memory read from a memory of its own.
    fn shadow_of(&mut self, ctx: &mut Ctx, t: T) -> T {
        if !self.mentions(ctx, t) {
            return t;
        }
        let mut stack = vec![(t, false)];
        while let Some((x, expanded)) = stack.pop() {
            if self.shadow.contains_key(&x) {
                continue;
            }
            if !self.mentions(ctx, x) {
                self.shadow.insert(x, x);
                continue;
            }
            let node = ctx.tm.node(x).clone();
            let kids = crate::bv::Prover::children_of(&node);
            if !expanded {
                stack.push((x, true));
                stack.extend(
                    kids.into_iter()
                        .filter(|k| !self.shadow.contains_key(k))
                        .map(|k| (k, false)),
                );
                continue;
            }
            let w = ctx.tm.width(x);
            let y = match node {
                Node::Const(_) => x,
                Node::Sym(id) => {
                    let name = format!("{}\u{2032}", ctx.tm.sym_name(id));
                    ctx.named_sym(&name, w)
                }
                Node::Load(m, a) => {
                    let a2 = self.shadow[&a];
                    let secret = self.load_secret(ctx, m, a, w as u32 / 8);
                    let m2 = if secret { self.shadow_mem_of(m) } else { m };
                    ctx.tm.load(m2, a2, w / 8)
                }
                other => {
                    let sh = &self.shadow;
                    let s = |k: T| sh[&k];
                    let tm = &mut ctx.tm;
                    match other {
                        Node::Sum(ts, k) => {
                            let ts: Vec<(T, u64)> = ts.iter().map(|&(t, c)| (s(t), c)).collect();
                            tm.mk_sum(w, ts, k)
                        }
                        Node::Mul(a, b) => tm.mul(s(a), s(b)),
                        Node::UDiv(a, b) => tm.udiv(s(a), s(b)),
                        Node::SDiv(a, b) => tm.sdiv(s(a), s(b)),
                        Node::And(a, b) => tm.and(s(a), s(b)),
                        Node::Or(a, b) => tm.or(s(a), s(b)),
                        Node::Xor(a, b) => tm.xor(s(a), s(b)),
                        Node::Not(a) => tm.not(s(a)),
                        Node::Shl(a, b) => tm.shl(s(a), s(b)),
                        Node::LShr(a, b) => tm.lshr(s(a), s(b)),
                        Node::AShr(a, b) => tm.ashr(s(a), s(b)),
                        Node::Eq(a, b) => tm.eq(s(a), s(b)),
                        Node::Ult(a, b) => tm.ult(s(a), s(b)),
                        Node::Slt(a, b) => tm.slt(s(a), s(b)),
                        Node::Ite(c, a, b) => tm.ite(s(c), s(a), s(b)),
                        Node::Extract(a, lo) => tm.extract(s(a), lo, w),
                        Node::ZExt(a) => tm.zext(s(a), w),
                        Node::SExt(a) => tm.sext(s(a), w),
                        Node::Concat(h, l) => tm.concat(s(h), s(l)),
                        Node::Clz(a) => tm.clz(s(a)),
                        Node::Fp(op, a, b) => tm.fp_node(op, s(a), s(b), w),
                        Node::Fma(a, b, c) => tm.fma_node(s(a), s(b), s(c), w),
                        Node::Const(_) | Node::Sym(_) | Node::Load(..) => unreachable!(),
                    }
                }
            };
            self.shadow.insert(x, y);
        }
        self.shadow[&t]
    }

    /// Is `t` the same for every two secret inputs (with the same public inputs) on this path?
    /// On failure, the counterexample and the second copy of `t`.
    fn indep(&mut self, ctx: &mut Ctx, t: T) -> Result<(), Option<(Box<Env>, T)>> {
        self.indep_past(ctx, t, false)
    }

    /// [`Checker::indep`], with `past` the obligations that failed before taken as revealed
    /// where they failed (see [`Checker::continue_past`]).
    fn indep_past(&mut self, ctx: &mut Ctx, t: T, past: bool) -> Result<(), Option<(Box<Env>, T)>> {
        if !self.mentions(ctx, t) {
            return Ok(());
        }
        let s = self.shadow_of(ctx, t);
        if s == t {
            return Ok(());
        }
        let goal = ctx.tm.eq(t, s);
        let n = ctx.pc.len();
        ctx.pc.extend(self.pre.iter().copied());
        ctx.pc.extend(self.facts.iter().copied());
        ctx.pc.extend(self.released.iter().copied());
        if past {
            let here: HashSet<T> = ctx.pc[..n].iter().copied().collect();
            self.push_continued(ctx, &here, false);
        }
        let r = if past && self.past() {
            match self.pair_witness(ctx, s, goal) {
                Some(env) => Err(Some(env)),
                None => self.check_past(ctx, goal),
            }
        } else {
            ctx.check(goal)
        };
        ctx.pc.truncate(n);
        if let Err(Some(env)) = &r {
            self.past_models.insert(0, (**env).clone());
            self.past_models.truncate(PAIR_BASES);
        }
        r.map_err(|e| e.map(|env| (env, s)))
    }

    /// Push the hypotheses of `continued_hyp` (only those of branch conditions with
    /// `branches_only`) onto the path condition, but those of a value revealed on another
    /// path, one whose path condition has a condition this one (`here`) negates: such a
    /// hypothesis holds wherever this path condition does, since its premise is false there,
    /// so the question has the same answers without it; but the solver would build the
    /// circuits of its values.
    fn push_continued(&self, ctx: &mut Ctx, here: &HashSet<T>, branches_only: bool) {
        for &(h, i) in &self.continued_hyp {
            let (_, at, branch) = &self.continued[i];
            if branches_only && !branch {
                continue;
            }
            let elsewhere = at.iter().any(|&c| {
                let not_c = ctx.tm.not(c);
                here.contains(&not_c)
            });
            if !elsewhere {
                ctx.pc.push(h);
            }
        }
    }

    /// Past the first violation, a counterexample to `goal` (`t == s`, `s` the second copy of
    /// `t`) without the solver, if one of a few pairs of runs is one: the first run that of a
    /// counterexample found before (the last one of the checker, or a recent model of the
    /// path's solver) under which the path condition holds, the second the same run with one
    /// bit of one secret input of `t` changed (of a symbol, or of a byte of secret memory it
    /// reads), every other secret input of the second run the first's.  Most obligations
    /// past a violation fail (a value computed from one that depends on the secrets does
    /// too), and for each the solver would be asked a question that grows with the path: the
    /// second runs made so differ from the first only where one input reaches, which is
    /// what keeps the values revealed so far (see [`Checker::continue_past`]) the same in
    /// both.  (Not with `CVERIF_NO_CANDIDATES`, for measurements.)
    ///
    /// Soundness.  The pair is a counterexample only if [`crate::bv::Prover::refutes`]
    /// accepts it: every assumption of the question (the path condition with the hypotheses
    /// of the checker, and the conditions for defined behaviour) holds under it and the goal
    /// does not, evaluated exactly, with every byte read from read-only memory the image's.
    /// An assignment is a pair of runs with the same public inputs by construction (the
    /// symbols and memory of the public inputs are shared by the two copies).  So what it
    /// reports is a difference the solver would have reported too; and it only bears on the
    /// list of violations past the first (the verdict is settled by the first, which the
    /// solver found): when no pair is found, the solver is asked as before.
    fn pair_witness(&mut self, ctx: &mut Ctx, s: T, goal: T) -> Option<Box<Env>> {
        if ctx.prover.no_candidates() {
            return None;
        }
        let mut bases: Vec<Env> = self.past_models.clone();
        bases.extend(ctx.prover.models().take(PAIR_BASES).cloned());
        if bases.is_empty() {
            return None;
        }
        let facts: Vec<T> = ctx.pc.iter().chain(ctx.ub.iter()).copied().collect();
        let shadow_mems: HashMap<u32, u32> = self.shadow_mem.iter().map(|(&m, &m2)| (m2, m)).collect();
        // The loads of the question (in the order of their terms, which is one where a load
        // in the address of another comes first) and its symbols.
        let mut loads: Vec<(T, u32, T)> = Vec::new();
        let mut syms: HashSet<T> = HashSet::new();
        let mut seen: HashSet<T> = HashSet::new();
        let mut stack: Vec<T> = facts.clone();
        stack.push(goal);
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            if seen.len() > PAIR_CONE {
                return None;
            }
            match *ctx.tm.node(x) {
                Node::Sym(_) => {
                    syms.insert(x);
                }
                Node::Load(m, a) => {
                    loads.push((x, m, a));
                    stack.push(a);
                }
                ref n => crate::bv::Prover::push_children(n, &mut stack),
            }
        }
        loads.sort_unstable();
        // The secret symbols of the second copy, with their first copy.
        let mut pairs: Vec<(T, T)> = (self.shadow.iter())
            .filter(|&(&x, &y)| x != y && syms.contains(&y) && matches!(ctx.tm.node(x), Node::Sym(_)))
            .map(|(&x, &y)| (x, y))
            .collect();
        pairs.sort_unstable();
        // The secret inputs of the second copy of `t`: first those the fewest values revealed
        // so far read (changing one of these is the likeliest to keep them all the same in
        // the two runs), then the newest.
        let second = (shadow_mems.clone(), pairs.iter().map(|p| p.1).collect::<HashSet<T>>());
        let mut leaves = Self::second_inputs(&ctx.tm, s, &second);
        let hyps: HashSet<T> = self.continued_hyp.iter().map(|h| h.0).collect();
        let mut reads: HashMap<T, usize> = HashMap::new();
        for &f in ctx.pc.iter().filter(|f| hyps.contains(f)) {
            let ins = (self.hyp_inputs.entry(f)).or_insert_with(|| Self::second_inputs(&ctx.tm, f, &second));
            for &x in ins.iter() {
                *reads.entry(x).or_default() += 1;
            }
        }
        leaves.sort_unstable_by_key(|x| (reads.get(x).copied().unwrap_or(0), std::cmp::Reverse(*x)));
        let prover = &ctx.prover;
        let tm = &ctx.tm;
        let fill = |env: &mut Env| {
            // The secret bytes the second copy reads are the first's (where not set already),
            // and every byte read from read-only memory is the image's.
            let mut memo = HashMap::new();
            for &(x, m, a) in &loads {
                let addr = tm.eval(a, env, &mut memo);
                let amask = crate::term::mask(tm.width(a));
                for i in 0..(tm.width(x) / 8) as u64 {
                    let b = addr.wrapping_add(i) & amask;
                    if let Some(&m1) = shadow_mems.get(&m) {
                        if !env.mem.contains_key(&(m, b)) {
                            let v = match prover.rom_value(b) {
                                Some(v) if m1 < UNINIT_EPOCH => v,
                                _ => env.byte(m1, b),
                            };
                            env.mem.insert((m, b), v);
                        }
                    } else if m < UNINIT_EPOCH
                        && let Some(v) = prover.rom_value(b)
                    {
                        env.mem.insert((m, b), v);
                    }
                }
            }
        };
        // The two runs the same: the second copy's secret symbols set to the first's (its
        // secret bytes are, by `fill`).
        let copy = |first: &mut Env| {
            let mut memo = HashMap::new();
            for &(x, y) in &pairs {
                let v = tm.eval(x, first, &mut memo);
                first.syms.insert(Self::sym_id(tm, y), v);
            }
            let mut same = first.clone();
            fill(&mut same);
            same
        };
        let mut tries = PAIR_TRIES;
        for mut first in bases {
            // The first run, with the second copy's secret inputs left to be the first's.
            first.mem.retain(|&(m, _), _| !shadow_mems.contains_key(&m));
            let mut same = copy(&mut first);
            // (A run that does not take the path is no use; one that a test of a value
            // against a constant keeps off it is moved to where the test holds, see `onto`.)
            let mut memo = HashMap::new();
            let failed: Vec<T> = (facts.iter().copied())
                .filter(|&f| tm.eval(f, &same, &mut memo) & 1 == 0)
                .collect();
            if !failed.is_empty() {
                if !failed.iter().all(|&f| Self::onto(tm, f, &second, &mut first, &memo)) {
                    continue;
                }
                same = copy(&mut first);
                memo.clear();
                if !facts.iter().all(|&f| tm.eval(f, &same, &mut memo) & 1 == 1) {
                    continue;
                }
            }
            // Each change: (snapshot and address of a byte, or the symbol) and the bit
            // flipped; the lowest bit of each byte of each input first, then the others.
            let mut changes: Vec<(T, Option<Byte>, u64)> = Vec::new();
            for bits in [&[0u64][..], &[7, 1, 2, 3, 4, 5, 6][..]] {
                for &x in &leaves {
                    let w = tm.width(x) as u64;
                    let place = match *tm.node(x) {
                        Node::Load(m, a) => {
                            let addr = tm.eval(a, &same, &mut memo);
                            Some((m, addr, crate::term::mask(tm.width(a))))
                        }
                        _ => None,
                    };
                    for &bit in bits {
                        for byte in 0..(w / 8).max(1) {
                            match place {
                                Some((m, addr, amask)) => {
                                    changes.push((x, Some((m, addr.wrapping_add(byte) & amask)), 1 << bit))
                                }
                                None if 8 * byte + bit < w => changes.push((x, None, 1 << (8 * byte + bit))),
                                None => {}
                            }
                        }
                    }
                }
            }
            for (x, place, flip) in changes {
                let w = tm.width(x) as u32;
                if tries == 0 {
                    return None;
                }
                tries -= 1;
                let mut env = first.clone();
                match place {
                    Some((m, b)) => {
                        let v = same.byte(m, b) ^ flip as u8;
                        env.mem.insert((m, b), v);
                    }
                    None => {
                        let id = Self::sym_id(tm, x);
                        let v = same.syms.get(&id).copied().unwrap_or(0) ^ flip;
                        env.syms.insert(id, v & crate::term::mask(w as u8));
                    }
                }
                fill(&mut env);
                if prover.refutes(tm, &facts, goal, &env) {
                    return Some(Box::new(env));
                }
            }
        }
        None
    }

    /// Change `env` (a first run) so that the test `f` of a value of the first copy against a
    /// constant (`x == c`, or `!(x == c)`), which fails under it, holds: `x` a symbol, or a
    /// load from memory other than the second copy's, at the address `memo` has for it.
    /// False if `f` is not such a test.  (Only a way to make a candidate: whether it is a
    /// counterexample is decided by evaluation, see [`Checker::pair_witness`].)
    fn onto(tm: &crate::term::Terms, f: T, second: &Second, env: &mut Env, memo: &HashMap<T, u64>) -> bool {
        let (shadow_mems, shadow_syms) = second;
        let (e, pos) = match *tm.node(f) {
            Node::Not(e) => (e, false),
            _ => (f, true),
        };
        let Node::Eq(x, k) = *tm.node(e) else {
            return false;
        };
        let Some(c) = tm.as_const(k) else {
            return false;
        };
        let w = tm.width(x);
        let v = if pos { c } else { c ^ 1 } & crate::term::mask(w);
        match *tm.node(x) {
            Node::Sym(id) if !shadow_syms.contains(&x) => {
                env.syms.insert(id, v);
            }
            Node::Load(m, a) if !shadow_mems.contains_key(&m) => {
                let Some(addr) = tm.as_const(a).or_else(|| memo.get(&a).copied()) else {
                    return false;
                };
                let amask = crate::term::mask(tm.width(a));
                for i in 0..(w / 8) as u64 {
                    env.mem.insert((m, addr.wrapping_add(i) & amask), (v >> (8 * i)) as u8);
                }
            }
            _ => return false,
        }
        true
    }

    /// The secret inputs of the second copy that `t` reads: the symbols of `second.1`, and
    /// the loads from the memories of `second.0`.
    fn second_inputs(tm: &crate::term::Terms, t: T, second: &Second) -> Vec<T> {
        let mut out = Vec::new();
        let mut seen: HashSet<T> = HashSet::new();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            match *tm.node(x) {
                Node::Sym(_) => {
                    if second.1.contains(&x) {
                        out.push(x);
                    }
                }
                Node::Load(m, a) => {
                    if second.0.contains_key(&m) {
                        out.push(x);
                    }
                    stack.push(a);
                }
                ref n => crate::bv::Prover::push_children(n, &mut stack),
            }
        }
        out
    }

    /// The number of symbol `x`.
    fn sym_id(tm: &crate::term::Terms, x: T) -> u32 {
        match *tm.node(x) {
            Node::Sym(id) => id,
            _ => unreachable!("a symbol"),
        }
    }

    /// Past the first violation the verdict is settled: a further obligation is asked of a
    /// solver of its own (`past_prover`, kept from one to the next), not the function's, which
    /// would then hold the circuits of the second copies and make every later question of the
    /// equivalence proof pay for them; and with a short budget ([`PAST_CONFLICTS`]).  One it
    /// does not settle is not reported, as nothing past the first violation was checked
    /// before.  Its effort counts as the function's, and is at most [`PAST_WORK`] in all.
    fn check_past(&mut self, ctx: &mut Ctx, goal: T) -> Result<(), Option<Box<Env>>> {
        let mut own = match self.past_prover.take() {
            Some(p) => *p,
            None => {
                let mut p = crate::bv::Prover::configured(false, false);
                p.set_limits(PAST_WORK * 1000, None);
                p
            }
        };
        own.take_rom(&mut ctx.prover);
        own.budget = PAST_CONFLICTS;
        let since = own.counters();
        let main = std::mem::replace(&mut ctx.prover, own);
        let r = ctx.check(goal);
        let mut own = std::mem::replace(&mut ctx.prover, main);
        ctx.prover.take_rom(&mut own);
        ctx.prover.absorb_since(&own, since);
        if !own.overflowed() {
            self.past_prover = Some(Box::new(own));
        }
        r
    }

    /// The function returns `v` (the bits of its return value, as the binary holds them where
    /// the caller reads them) on this path: is it independent of the secrets?  If not (or the
    /// prover gives up), `ret_secret`.
    ///
    /// Soundness.  A caller that gives the function secrets takes the value the call returns
    /// as public only if the function's check found it independent on every path that
    /// returns (`Spec::returns_public`, settled by `verify::ct_hooks::ct_auto`: a caller
    /// that relied on it is checked again when it turns out otherwise), for (a superset of)
    /// the secrets the call gives it.  Independence is proved as for any obligation: two
    /// runs with the same public inputs (to the callee: what the caller treats as public,
    /// since the callee's secrets include all the call gives it) that reach this return
    /// along the same path return the same value; every branch being independent, two such
    /// runs of the callee follow the same path.  The hypotheses of the values the callee
    /// declassifies are left out: two runs of the caller need not release the same values
    /// in the callee (its releases are its own).  Paths that end in a function declared not
    /// to return have no return value.  The equivalence proof shows that the bits checked
    /// are the source's return value as the caller reads it.  The caller's claim rests on
    /// the callee's (it is among the callees given secrets), so a callee whose claim is
    /// bounded, or a violation, weakens the caller's in turn, as for any call given secrets.
    pub fn returned(&mut self, ctx: &mut Ctx, v: Option<T>) {
        // Even when the word is secret for one caller, another caller
        // may know its value is public (#74). Require an exact load by
        // the machine from the same entry address at every return.
        if !self.failing {
            let word = v.and_then(|v| match *ctx.tm.node(v) {
                Node::Load(0, a) if ctx.tm.width(v) == 32 => ctx.tm.as_const(a).map(|x| x as u32),
                _ => None,
            });
            self.return_word = Some(self.return_word.map_or(word, |old| old.filter(|&a| Some(a) == word)));
        }
        if self.ret_secret || self.failing || self.violation.is_some() {
            return;
        }
        let Some(v) = v else {
            self.ret_secret = true;
            return;
        };
        let released = std::mem::take(&mut self.released);
        let ok = self.indep(ctx, v).is_ok();
        self.released = released;
        if !ok {
            self.ret_secret = true;
        }
    }

    /// A call to `callee`, given secrets, returns a value taken as public (see
    /// [`Checker::returned`]): the result rests on its check saying so.
    pub fn public_return(&mut self, callee: &str) {
        self.assumed_public_return.insert(callee.to_string());
    }

    /// Quietly: is `t` independent of the secrets, for two runs on this path?  (False when the
    /// prover gives up.)
    ///
    /// Past a violation, two runs need not be on the same path any more: a branch on a
    /// condition that depends on the secrets was found before.  The question asked first is
    /// whether `t` is the same in two runs that take the binary's earlier branches as the
    /// first copy does, the second unconstrained, which then fails for a value the path
    /// condition fixes: after `cmp r5, #0; bne` (taken on a secret) `r5` is 0 on the arm
    /// that falls through, but only the first copy is known to be there.  When it fails,
    /// it is asked again with the second copy on the same path too: each branch condition
    /// `c` found to depend on the secrets is taken as the same in both copies where the path
    /// reached it, `A -> c = c'` (`Checker::continue_past`, with `branch`).  So `r5` is 0
    /// in both copies, the same value.
    ///
    /// Soundness.  What this decides (what a callee is given as secret, whether a store
    /// leaves secrets in memory, ...) is about two runs that arrive here together, on the same
    /// path: the time of the code that follows is compared for those.  Two runs that went
    /// apart at an earlier branch are already a difference, the violation recorded there
    /// (the function's verdict is CT-VIOLATION, whatever follows), and its callers that give
    /// it secrets are violations in turn.  For two runs on the same path every branch
    /// condition of the path is the same in both, which is all the hypotheses say: `c`, the
    /// term of the branch's condition as the first copy computes it, equals its second copy
    /// `c'` where the path condition `A` of the branch holds (on another path nothing is
    /// assumed).  The hypotheses of other values revealed past a violation (an address, an
    /// operand) are not taken: two runs on the same path may differ in those.  So a callee
    /// given a value that is public on this path only is checked for runs of this function
    /// that both reach the call, which is when the time spent in it matters to the claim:
    /// what it is given is what the claim for those runs needs.  A value the path does not
    /// fix (`r5` where only `r5 != 0` is known) still differs in two such runs, and is secret.
    /// A loop step from an arbitrary state, or a check before any violation, asks the first
    /// question only.  The second question goes to the solver of the obligations past a
    /// violation, with its budget (`Checker::check_past`): when it gives up, `t` is secret.
    pub fn independent(&mut self, ctx: &mut Ctx, t: T) -> bool {
        match self.indep(ctx, t) {
            Ok(()) => true,
            Err(Some(_)) if self.past() && self.continued.iter().any(|c| c.2) => self.same_path_independent(ctx, t),
            Err(_) => false,
        }
    }

    /// [`Checker::independent`]'s second question: is `t` the same in two runs on this path,
    /// every earlier branch condition that depends on the secrets the same in both?
    fn same_path_independent(&mut self, ctx: &mut Ctx, t: T) -> bool {
        let s = self.shadow_of(ctx, t);
        let goal = ctx.tm.eq(t, s);
        let n = ctx.pc.len();
        let here: HashSet<T> = ctx.pc.iter().copied().collect();
        ctx.pc.extend(self.pre.iter().copied());
        ctx.pc.extend(self.facts.iter().copied());
        ctx.pc.extend(self.released.iter().copied());
        self.push_continued(ctx, &here, true);
        // (A pair of runs that differ, found without the solver, settles it first: see
        // `pair_witness`, whose pairs are checked against every assumption of the question.)
        let r = match self.pair_witness(ctx, s, goal) {
            Some(_) => false,
            None => self.check_past(ctx, goal).is_ok(),
        };
        ctx.pc.truncate(n);
        r
    }

    /// Prove that `t`, used by the instruction at `at` in the way `what` says, is independent
    /// of the secrets; record a violation otherwise.
    pub fn require(&mut self, ctx: &mut Ctx, t: T, at: u32, show: Show, what: &dyn Fn() -> String) {
        self.require_as(ctx, t, at, show, false, what);
    }

    /// [`Checker::require`] for `c`, the condition of the conditional branch at `at`: the path
    /// goes on along one of its arms (see [`Checker::independent`] for what that gives past a
    /// violation).
    pub(crate) fn require_branch(&mut self, ctx: &mut Ctx, c: T, at: u32, what: &dyn Fn() -> String) {
        self.require_as(ctx, c, at, Show::Cond, true, what);
    }

    fn require_as(&mut self, ctx: &mut Ctx, t: T, at: u32, show: Show, branch: bool, what: &dyn Fn() -> String) {
        if self.done() {
            if self.mentions(ctx, t) {
                self.stopped(at);
            }
            return;
        }
        if self.past() && !self.is_new(at, &what()) {
            self.branch_failures_only &= branch;
            return;
        }
        match self.indep_past(ctx, t, true) {
            Ok(()) => {}
            Err(Some((env, s))) => {
                let reason = what();
                if self.provisional || self.is_new(at, &reason) {
                    let witness = self.witness(ctx, &env, t, s, show);
                    let cov = match show {
                        Show::Cond => source_branch(ctx, t),
                        Show::Value => None,
                    };
                    self.fail(reason, at, witness, cov, branch);
                }
                self.continue_past(ctx, t, s, branch);
            }
            Err(None) => {
                if self.provisional {
                    self.prov_fail
                        .get_or_insert_with(|| format!("{} at {at:#x}: prover gave up", what()));
                } else if self.violation.is_none() {
                    self.unknown
                        .get_or_insert_with(|| format!("{} at {at:#x}: prover gave up", what()));
                } else {
                    self.past_open(at);
                }
            }
        }
    }

    /// Is no violation recorded yet for the instruction at `at` with this reason?
    fn is_new(&self, at: u32, reason: &str) -> bool {
        !(self.violations.iter()).any(|v| v.addr == at && v.reason == reason)
    }

    /// Record a violation: the first one is the verdict's; later ones are added to
    /// `violations` when no violation of the same instruction with the same reason is there
    /// already (a branch in a loop is reported once), up to [`MAX_VIOLATIONS`].
    fn fail(&mut self, reason: String, at: u32, witness: String, cov: Option<u32>, branch: bool) {
        self.branch_failures_only &= branch;
        if self.provisional {
            self.prov_fail.get_or_insert_with(|| format!("{reason} at {at:#x}"));
        } else if self.violations.len() < MAX_VIOLATIONS && self.is_new(at, &reason) {
            let v = Violation {
                reason,
                addr: at,
                witness,
                cov,
            };
            if self.violation.is_none() {
                self.violation = Some(v.clone());
            }
            self.violations.push(v);
        }
    }

    /// The obligation that `t` (its second copy `s`) be independent of the secrets failed
    /// here: the checks that follow take its value as revealed at this point, so that a later
    /// violation is one of its own and not a consequence of this one (two runs that branch
    /// apart here differ in everything after).
    ///
    /// Soundness.  This only bears on what is reported once a violation was found: the
    /// verdict of the function is then CT-VIOLATION whatever follows, and nothing else of the
    /// checker uses the hypotheses (the checks of `independent` that decide what callees are
    /// given, whether the return value is public, and where secrets are stored, do not take
    /// them).  A further violation is reported for the pairs of runs that agree on every value
    /// revealed so: `A -> t = t'`, with `A` the path condition here, of the first copy (on
    /// another path, which `A` excludes, nothing is assumed).  It is a real difference
    /// between two such runs, as the claim with those values declassified would see it.
    /// The path itself goes on as the equivalence proof explores it (both arms of a branch,
    /// the access with the address as it is).
    ///
    /// `branch`: `t` is the condition of a branch whose arms the path goes on along (each arm
    /// a path of its own, with the condition or its negation in its path condition).
    fn continue_past(&mut self, ctx: &mut Ctx, t: T, s: T, branch: bool) {
        if self.provisional || self.continued.len() >= MAX_VIOLATIONS {
            return;
        }
        let at = ctx.pc.clone();
        let h = Self::revealed(ctx, t, s, &at);
        self.continued_hyp.push((h, self.continued.len()));
        self.continued.push((t, at, branch));
    }

    /// `A -> t = s`, `A` the conjunction of `at`.
    fn revealed(ctx: &mut Ctx, t: T, s: T, at: &[T]) -> T {
        let mut reached = ctx.tm.tru();
        for &c in at {
            reached = ctx.tm.and(reached, c);
        }
        let same = ctx.tm.eq(t, s);
        ctx.tm.implies(reached, same)
    }

    /// The hypotheses of [`Checker::continue_past`], for the current secrets.
    fn rebuild_continued(&mut self, ctx: &mut Ctx) {
        self.continued_hyp.clear();
        for (i, (t, at, _)) in self.continued.clone().into_iter().enumerate() {
            if !self.mentions(ctx, t) {
                continue;
            }
            let s = self.shadow_of(ctx, t);
            let h = Self::revealed(ctx, t, s, &at);
            self.continued_hyp.push((h, i));
        }
    }

    /// The condition of the instruction at `at` in an IT block.  Ok(true): it depends on the
    /// secrets and the instruction is to be executed as a select; Ok(false): branch as usual.
    pub fn it_condition(&mut self, ctx: &mut Ctx, c: T, at: u32, op: &Op, text: &dyn Fn() -> String) -> bool {
        if self.done() {
            if !self.spec.timing.single_cycle(op) && self.mentions(ctx, c) {
                self.stopped(at);
            }
            return false;
        }
        let core = self.spec.timing.label();
        let reason = || {
            format!(
                "`{}` in an IT block is conditional on secrets and does not take the same time executed or not on the {core}",
                text()
            )
        };
        if self.past() && !self.spec.timing.single_cycle(op) && !self.is_new(at, &reason()) {
            return false;
        }
        match self.indep_past(ctx, c, true) {
            Ok(()) => false,
            Err(Some((env, s))) => {
                if self.spec.timing.single_cycle(op) {
                    if self.past() {
                        // (Past a violation the instruction is branched on, as it was when
                        // nothing past the first violation was checked, which the equivalence
                        // proof follows best; the condition is taken as revealed, so that
                        // both copies follow the arm the path takes.)
                        self.continue_past(ctx, c, s, true);
                        return false;
                    }
                    self.predicated = true;
                    return true;
                }
                let reason = reason();
                if self.provisional || self.is_new(at, &reason) {
                    let witness = self.witness(ctx, &env, c, s, Show::Cond);
                    let cov = source_branch(ctx, c);
                    self.fail(reason, at, witness, cov, false);
                }
                self.continue_past(ctx, c, s, true);
                false
            }
            Err(None) => {
                let msg = format!("condition of `{}` at {at:#x}: prover gave up", text());
                if self.provisional {
                    self.prov_fail.get_or_insert(msg);
                } else if self.violation.is_none() {
                    self.unknown.get_or_insert(msg);
                } else {
                    self.past_open(at);
                }
                false
            }
        }
    }

    /// Operands of an instruction whose latency may depend on them.
    pub fn variable_latency(&mut self, ctx: &mut Ctx, op: &Op, operands: &[T], at: u32, text: &dyn Fn() -> String) {
        let why = match op {
            Op::Div { .. } => self.spec.timing.div_latency(),
            Op::MulLong { .. } | Op::Umaal { .. } => self.spec.timing.mul_long_latency(),
            _ => None,
        };
        let Some(why) = why else { return };
        let core = self.spec.timing.label();
        for &t in operands {
            self.require(ctx, t, at, Show::Value, &|| {
                format!(
                    "`{}` gets an operand that depends on secrets; on the {core} it takes {why}",
                    text()
                )
            });
        }
    }

    /// Operands of a floating-point instruction that computes on values.
    pub fn fp_latency(&mut self, ctx: &mut Ctx, kind: FpKind, operands: &[T], at: u32, text: &dyn Fn() -> String) {
        let Some(why) = self.spec.timing.fp_latency(kind) else {
            return;
        };
        let core = self.spec.timing.label();
        for &t in operands {
            self.require(ctx, t, at, Show::Value, &|| {
                format!(
                    "`{}` gets an operand that depends on secrets; on the {core} it takes {why}",
                    text()
                )
            });
        }
    }

    // ----- calls ---------------------------------------------------------------------------

    /// The arguments of a call to `callee` at `at`, with the policy for each.  Returns whether
    /// secrets were passed (allowed by the policy): the callee's results are then secret.
    pub fn call(&mut self, ctx: &mut Ctx, at: u32, callee: &str, args: &[(T, Arg)]) -> bool {
        let mut passed = false;
        for (i, &(v, policy)) in args.iter().enumerate() {
            let n = i + 1;
            match policy {
                Arg::Public | Arg::Length => {
                    self.require(ctx, v, at, Show::Value, &|| {
                        if crate::library::divides(callee) {
                            format!(
                                "argument {n} of the call to {callee} depends on secrets, and a division routine is taken to take a time that depends on its operands"
                            )
                        } else {
                            format!("argument {n} of the call to {callee} depends on secrets")
                        }
                    });
                    // A size computed from a public field of a secret
                    // context mentions its base. The memory contract
                    // only reads through the pointer arguments (#74).
                    if policy == Arg::Public && self.points_secret(ctx, v) && !self.stopped(at) {
                        let reason = match crate::library::reads_until(callee, i) {
                            Some(why) => format!(
                                "argument {n} of the call to {callee} points to secret memory, and {callee} {why}: its time depends on the bytes there"
                            ),
                            None => format!(
                                "argument {n} of the call to {callee} points to secret memory, and {callee} is not known to be constant time"
                            ),
                        };
                        self.fail(reason, at, "any input".into(), None, false);
                    }
                }
                Arg::Pointee => {
                    self.require(ctx, v, at, Show::Value, &|| {
                        format!("argument {n} (a pointer) of the call to {callee} depends on secrets")
                    });
                    passed |= self.points_secret(ctx, v);
                }
                Arg::Value => passed |= !self.independent(ctx, v),
            }
        }
        passed
    }

    /// A call to `callee` as [`Checker::call_body_public`] with no word behind any argument
    /// known to hold a public value: with `memory`, the callee is checked with every byte of
    /// memory secret (the strictest check, and what this did before `public` was added).
    #[deprecated(
        since = "0.1.9",
        note = "use `call_body_public`, which takes the public words behind each argument"
    )]
    pub fn call_body(
        &mut self,
        ctx: &mut Ctx,
        at: u32,
        callee: &str,
        args: &[T],
        nparams: usize,
        memory: bool,
    ) -> bool {
        self.call_body_public(ctx, at, callee, args, nparams, memory, &[])
    }

    /// A call to `callee`, a function whose code is in the image and has `nparams` parameters:
    /// what the call gives it is recorded (see [`Need`]) instead of being required to be
    /// public, and the result rests on `callee` being constant time for that.  `memory`: the
    /// callee may find secrets in memory (see [`Checker::secret_in_memory`]).  Returns whether
    /// it was given secrets: its results are then secret.
    ///
    /// Soundness.  The time of the call is that of the callee's code run on what the call
    /// gives it: its arguments and the memory it reads.  The callee is checked, on its own
    /// code, to take a time that depends on nothing but what it is given as public: the
    /// arguments not marked here, the memory not behind a pointer marked here, when `memory`
    /// does not hold, and not in a secret object.  Each argument marked public here is
    /// proved independent of the secrets on this path (a value the prover cannot decide is
    /// marked secret), and a pointer argument that may point into secret memory (the term
    /// shows it) has its memory marked; any secret this function stored where the callee may
    /// read it, or an earlier call given secrets, marks all of memory.  So two runs of this
    /// function that are on the same path here give the callee inputs it treats as equal, and
    /// spend the same time in it, provided it is proved constant time for (a superset of)
    /// these marks, which is what the result rests on.  A call that gives nothing secret
    /// gives two runs the same inputs: the same time without any check, unless the program has
    /// secret objects, which the callee may read wherever it is called from: it is then
    /// checked (with no parameter secret) and its results are secret.  Arguments past the
    /// callee's parameters (variable arguments) must be public.
    ///
    /// With `memory` or behind a pointer into secret memory, `public[i]` holds the
    /// words behind argument `i` proved public at the call (see [`Checker::public_words`]).
    #[allow(clippy::too_many_arguments)]
    pub fn call_body_public(
        &mut self,
        ctx: &mut Ctx,
        at: u32,
        callee: &str,
        args: &[T],
        nparams: usize,
        memory: bool,
        public: &[u64],
    ) -> bool {
        self.call_body_places(ctx, at, callee, args, nparams, memory, public, &BTreeSet::new(), 0)
    }

    /// [`Checker::call_body_public`], where (without `memory`) the callee may find secrets in
    /// memory at the 4-byte words `places` (by address, see
    /// [`Checker::secret_words_in_memory`]) and nowhere else but secret memory: it is checked
    /// with those words secret ([`Need::places`]).  `public[i]` then holds the words behind
    /// argument `i` that hold public values, as with `memory` (see [`Need::union`]).
    /// More than [`PLACE_WORDS`] places: as `memory`.
    /// `regs`: the registers that carry none of the callee's parameters and may hold a secret
    /// at the call (see [`Checker::secret_registers`]); the callee is checked with them secret
    /// ([`Need::regs`]).
    #[allow(clippy::too_many_arguments)]
    pub fn call_body_places(
        &mut self,
        ctx: &mut Ctx,
        at: u32,
        callee: &str,
        args: &[T],
        nparams: usize,
        memory: bool,
        public: &[u64],
        places: &BTreeSet<u32>,
        regs: u64,
    ) -> bool {
        self.call_body_facts(ctx, at, callee, args, nparams, memory, public, places, regs, None)
    }

    /// [`Checker::call_body_places`], where the call shows `facts` of its arguments (see
    /// [`Facts`]): the callee is checked assuming at its entry what every such call shows
    /// ([`Need::facts`]).  The caller establishes each fact on this path, before the call (see
    /// `verify::ct_hooks::call_facts`): its result rests on the callee's check, made assuming
    /// no more than that, as it rests on it for the secrets.
    #[allow(clippy::too_many_arguments)]
    pub fn call_body_facts(
        &mut self,
        ctx: &mut Ctx,
        at: u32,
        callee: &str,
        args: &[T],
        nparams: usize,
        memory: bool,
        public: &[u64],
        places: &BTreeSet<u32>,
        regs: u64,
        facts: Option<Facts>,
    ) -> bool {
        self.call_body_masks(ctx, at, callee, args, nparams, memory, public, places, regs, facts, &[])
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn call_body_masks<M: Copy + Into<StoreMask>>(
        &mut self,
        ctx: &mut Ctx,
        at: u32,
        callee: &str,
        args: &[T],
        nparams: usize,
        memory: bool,
        public: &[M],
        places: &BTreeSet<u32>,
        regs: u64,
        facts: Option<Facts>,
        borrowed: &[bool],
    ) -> bool {
        let memory = memory || places.len() > PLACE_WORDS as usize;
        let places = if memory { BTreeSet::new() } else { places.clone() };
        let words = memory || !places.is_empty();
        let mut need = Need {
            marks: vec![Mark::default(); nparams],
            memory,
            places,
            regs,
            facts,
        };
        // (Secret memory given for a parameter whose memory is declared public is a violation
        // of this call, `arg_declared_public`: the callee is not checked for it.)
        let declared = self.spec.public_params(callee);
        for (i, &v) in args.iter().enumerate() {
            if i >= nparams {
                let n = i + 1;
                self.require(ctx, v, at, Show::Value, &|| {
                    format!("argument {n} (a variable argument) of the call to {callee} depends on secrets")
                });
                continue;
            }
            let pointee =
                !declared.contains(&i) && (self.points_secret(ctx, v) || borrowed.get(i).copied().unwrap_or(false));
            let mask = if words || pointee {
                public.get(i).copied().map(Into::into).unwrap_or(0)
            } else {
                0
            };
            need.marks[i] = Mark {
                value: !self.independent(ctx, v),
                pointee,
                public_words: mask as u64,
                public_high: (mask >> PUBLIC_WORDS) as u64,
            };
        }
        // The callee must treat a borrowed local as secret. On return,
        // the caller still checks every store into that local, including
        // writes to fields which were public at the call (#74).
        self.last_pointees = need
            .marks
            .iter()
            .enumerate()
            .map(|(i, m)| m.pointee && !borrowed.get(i).copied().unwrap_or(false))
            .collect();
        // (With secret objects, the callee may read them whatever it is given.)
        if need.is_empty() && self.spec.program.objects.is_empty() {
            return false;
        }
        self.record_need(callee, &need);
        true
    }

    /// A call to `callee`, a function whose code is in the image with `nparams` parameters,
    /// made where a register that carries none of its parameters may hold a secret (see
    /// [`Checker::secret_registers`]), and that is not the source's call (whose
    /// arguments [`Checker::call_body_places`] records): the callee is checked with those
    /// registers secret ([`Need::regs`]), and the result rests on it.
    pub fn call_regs(&mut self, callee: &str, nparams: usize, regs: u64) {
        let need = Need {
            marks: vec![Mark::default(); nparams],
            regs,
            ..Default::default()
        };
        self.record_need(callee, &need);
    }

    fn record_need(&mut self, callee: &str, need: &Need) {
        let needs = if self.after_indirect {
            debug_assert!(self.violation.is_some());
            &mut self.later
        } else {
            self.callees.insert(callee.to_string());
            &mut self.needs
        };
        if let Some(n) = add_need(needs.get_mut(callee), need) {
            needs.insert(callee.to_string(), n);
        }
    }

    /// The words from `v` on (`n` bytes, at most [`PUBLIC_WORDS`] words) that hold public
    /// values at a call that gives `v` to a callee checked with secrets in memory
    /// ([`Need::memory`], [`Need::places`] or [`Mark::pointee`]), as a mask (see [`Mark::public_words`]). The word
    /// at `a` as this function's memory holds it at the call is `read(ctx, a)`.
    ///
    /// Soundness.  A word counts as public when the term this function would load there
    /// mentions no secret: the same rule as for its own loads (what it stored there, its
    /// secret memory, secret objects, snapshots of memory that are secret, aliases the
    /// memory model cannot rule out, which make the load a choice among what may be there).
    /// Two runs on the same path then hold the same bytes there at the call.  The callee reads
    /// the memory at its entry as those bytes at its pointer parameter plus the same offset
    /// (see `Checker::entry_public_at`): the same bytes, equal in both runs. Other bytes
    /// keep their classification.  `v` itself must be public: a pointer
    /// whose value depends on the secrets would put the words elsewhere in the two runs.
    pub fn public_words(&mut self, ctx: &mut Ctx, v: T, n: u32, read: &mut dyn FnMut(&mut Ctx, T) -> T) -> u64 {
        self.public_mask(ctx, v, n.min(EXTENT_BYTES), read) as u64
    }

    pub(crate) fn public_mask(
        &mut self,
        ctx: &mut Ctx,
        v: T,
        n: u32,
        read: &mut dyn FnMut(&mut Ctx, T) -> T,
    ) -> StoreMask {
        if n == 0 || self.mentions(ctx, v) {
            return 0;
        }
        let words = n.div_ceil(4).min(StoreMask::BITS);
        // The places of `footprint` the path condition here keeps apart from all the words
        // (beyond those the addresses alone tell apart, see `Checker::apart`): asked once
        // for each run of places with the same symbolic address.
        let span = 4 * words;
        // (By symbolic part: lowest and highest offset, the address at the lowest, members.)
        type Run = (u64, u64, T, Vec<usize>);
        // (Ordered: each group asks the solver and builds terms, in the order of the map.)
        let mut groups: BTreeMap<Vec<(T, u64)>, Run> = BTreeMap::new();
        for (i, &(_, w, n)) in self.footprint.iter().enumerate() {
            if Self::apart(ctx, (v, span), (w, n)) {
                continue;
            }
            let (mut terms, k) = ctx.tm.linear(w);
            terms.sort_unstable();
            let k = k as u32 as u64;
            let g = groups.entry(terms).or_insert((k, k + n as u64, w, Vec::new()));
            if k < g.0 {
                (g.0, g.2) = (k, w);
            }
            g.1 = g.1.max(k + n as u64);
            g.3.push(i);
        }
        let mut apart: HashSet<usize> = HashSet::new();
        for (_, (lo, hi, base, members)) in groups {
            if hi - lo > 1 << 20 {
                continue;
            }
            // (`disjoint` of the memory model: each range starts at least its size past
            // the other, modulo 2^32.)
            let d1 = ctx.tm.sub(v, base);
            let d2 = ctx.tm.sub(base, v);
            let s1 = ctx.tm.konst(32, hi - lo);
            let s2 = ctx.tm.konst(32, span as u64);
            let x = ctx.tm.ule(s1, d1);
            let y = ctx.tm.ule(s2, d2);
            let dis = ctx.tm.and(x, y);
            if ctx.implied_briefly(dis) {
                apart.extend(members);
            }
        }
        let mut mask: StoreMask = 0;
        for j in 0..words {
            let a = ctx.tm.add_const(v, 4 * j as u64);
            let w = read(ctx, a);
            let public = !self.mentions(ctx, w)
                || (!apart.is_empty()
                    && matches!(*ctx.tm.node(w), Node::Load(m, at) if at == a && m < UNINIT_EPOCH
                        && !self.load_secret_apart(ctx, m, a, 4, &apart)));
            if public {
                mask |= 1 << j;
            }
        }
        mask
    }

    /// Is the load of `size` bytes at `a` from snapshot `m` one of the words its callers show
    /// to be public at the entry (see [`Checker::public_words`]): at an address that is a
    /// pointer parameter plus a constant, every byte in a public word?  (Anything else a
    /// function checked with all of memory secret reads is secret.)
    ///
    /// A marked pointer uses these facts only for the entry snapshot. Other pointers
    /// can also use them in later snapshots. Soundness: a snapshot is the memory
    /// after an event that may change it (a call, the start of a loop step); every such event
    /// that may leave a secret where memory held none makes the snapshot secret as a whole
    /// (`from`, `epochs`) or records the places it may have left them at (`footprint`, which
    /// [`Checker::load_secret_undeclared`] checks besides this).  A call that is not given
    /// secrets is made only where memory holds none (see [`Checker::secret_in_memory`], true
    /// throughout such a function), so every call is one of those.  The function's own
    /// stores are in the memory the load reads (a store of a secret there makes the load a
    /// term that mentions it), and before a call they become places of `footprint` (see
    /// [`Checker::keep_secret_stores`]).  So a word the callers show to be public at the
    /// entry, not at such a place, holds in every later snapshot what it held at the entry
    /// or what a call stored there, a value that depends on no secret: the same in two runs.
    fn entry_public_at(&self, ctx: &Ctx, m: u32, a: T, size: u32) -> bool {
        if self.epochs.contains(&m) || self.from.is_some_and(|f| m >= f) {
            return false;
        }
        // Only a direct load of the pointer in the entry snapshot. Any
        // later snapshot may hide an intervening write, and even here
        // the load term still contains stores in the same snapshot.
        if m == 0
            && size == 4
            && !self.entry_slots.is_empty()
            && let Some(k) = ctx.tm.as_const(a)
            && self.entry_slots.contains(&(k as u32))
        {
            return true;
        }
        if self.entry_public.is_empty() {
            return false;
        }
        let (terms, k) = ctx.tm.linear(a);
        let [(p, 1)] = terms[..] else { return false };
        let Some(&mask) = self.entry_public.get(&p) else {
            return false;
        };
        let k = k as u32 as i32 as i64;
        k >= 0 && (k..k + size as i64).all(|b| b / 4 < StoreMask::BITS as i64 && mask & (1 << (b / 4)) != 0)
    }

    /// May a callee find secrets in memory: every byte of memory is secret after a call that
    /// may have left secrets there (or in a snapshot a loop step stores secrets to), or a
    /// value that depends on the secrets was stored (`writes`: address and value) anywhere but
    /// in secret memory (where a pointer marked secret shows it).  `contents`: other values the
    /// callee can read (the contents of the local objects whose addresses it can know).
    pub fn secret_in_memory(&mut self, ctx: &mut Ctx, writes: &[(T, T)], contents: &[T]) -> bool {
        // (Including a snapshot made secret by a loop step that stores secrets, and the places
        // this function's callers left secrets at.)
        if self.world_secret() || !self.epochs.is_empty() || !self.footprint.is_empty() || !self.entry_places.is_empty()
        {
            return true;
        }
        writes
            .iter()
            .any(|&(a, v)| self.mentions(ctx, v) && !self.points_secret(ctx, a))
            || contents.iter().any(|&v| self.mentions(ctx, v))
    }

    /// Size guaranteed by all callers when forwarding an unchanged
    /// output pointer. A pointer derived from it may have less room.
    pub(crate) fn private_output_size(&self, base: T) -> Option<u32> {
        let i = self.ptr_params.get(&base)?;
        if self.pointer_inputs.get(i) != Some(&base) {
            return None;
        }
        self.private_outputs.get(i).copied()
    }

    /// The only secrets left by previous calls are in private outputs
    /// that this call cannot reach (#74). The caller of this method
    /// rules out intervening stores and escaped locals. Every byte must
    /// fall inside a temporary, and no argument of the nested call may
    /// depend on its address. Do not discard the footprint or change
    /// the pointee marks. A later call can still receive that pointer,
    /// and our own caller must still account for our stores.
    pub(crate) fn only_private_stores(&self, ctx: &Ctx, args: &[T], source: &[(T, bool)]) -> bool {
        if self.private_outputs.is_empty()
            || self.footprint.is_empty()
            || self.world_secret()
            || !self.epochs.is_empty()
            || !self.entry_places.is_empty()
        {
            return false;
        }
        self.footprint.iter().all(|&(_, addr, size)| {
            if ctx.tm.width(addr) != 32 {
                return false;
            }
            let (terms, offset) = ctx.tm.linear(addr);
            let [(base, 1)] = terms[..] else { return false };
            self.private_output_size(base)
                .is_some_and(|n| offset + size as u64 <= n as u64)
                && !args.iter().any(|&a| ctx.mentions(a, base))
                && !source.iter().any(|&(a, _)| ctx.mentions(a, base))
        })
    }

    /// The registers among `regs` (value and bit, see [`reg_bit`]: those that carry none of a
    /// callee's parameters) that may hold a secret at the call, as a mask: those whose value
    /// mentions one.  (Syntactically: a value that only looks secret makes the callee checked
    /// with more secret, never with less.)
    pub fn secret_registers(&mut self, ctx: &Ctx, regs: &[(T, u64)]) -> u64 {
        regs.iter()
            .filter(|&&(r, _)| self.mentions(ctx, r))
            .fold(0, |m, &(_, b)| m | b)
    }

    /// Where a callee may find secrets in memory (the same `writes` and `contents` as for
    /// [`Checker::secret_in_memory`]): `Some(words)` when they can only be in these 4-byte
    /// words of memory at fixed addresses (by address; empty where memory holds none),
    /// `None` when they may be anywhere (the callee is then checked with all of memory secret,
    /// [`Need::memory`]).  The words cover the places of `footprint`, the bytes of `writes`
    /// of a value that depends on the secrets outside secret memory, and the places this
    /// function's own callers left secrets at (`entry_places`); each must be at a fixed
    /// address, or at one the path condition encloses in a range from a fixed address (see
    /// `enclose`), itself independent of the secrets.  At most [`PLACE_WORDS`] words.
    ///
    /// Soundness.  The bytes of memory that may differ between two runs of this function on
    /// the same path, at the call, are the ones [`Checker::secret_in_memory`] looks at: those of
    /// secret memory (told by their address, in the callee as here: a secret object, or
    /// memory behind a pointer argument the call marks), those of a snapshot secret as a whole
    /// (`from`, `entry_world`, `epochs`: then `None`), those of the local objects whose
    /// addresses the callee may know (`contents`: `None` if any mentions a secret, their
    /// addresses being the frame's, which the callee does not see as fixed), the places of
    /// `footprint` (secret values stored before an earlier call, kept for every later
    /// snapshot), the places of `entry_places` (secret in every snapshot) and the bytes the
    /// function stored since the last snapshot (`writes`; a store of a value that depends on
    /// no secret leaves the same byte in both runs, at the same address: its address is
    /// checked independent of the secrets).  A place whose address is not a constant (or a
    /// constant plus terms the path condition bounds, with every byte the store may reach
    /// covered) gives `None`; so does a place whose address mentions a secret, which the two
    /// runs may put at different bytes.  So every byte outside the words returned holds the
    /// same value in both runs, or is secret memory, and the callee checked with these words
    /// secret (and secret memory secret) is given inputs it treats as equal in both runs.
    pub fn secret_words_in_memory(
        &mut self,
        ctx: &mut Ctx,
        writes: &[(T, T)],
        contents: &[T],
    ) -> Option<BTreeSet<u32>> {
        if self.world_secret() || !self.epochs.is_empty() || contents.iter().any(|&v| self.mentions(ctx, v)) {
            return None;
        }
        let mut words: BTreeSet<u32> = BTreeSet::new();
        for &(lo, hi) in &self.entry_places {
            add_fixed_words(lo, hi, &mut words)?;
        }
        let mut places: Vec<(T, u32)> = (self.footprint.iter()).map(|&(_, a, n)| (a, n)).collect();
        for &(a, v) in writes {
            if self.mentions(ctx, v) && !self.points_secret(ctx, a) {
                places.push((a, ctx.tm.width(v) as u32 / 8));
            }
        }
        for (a, n) in places {
            if ctx.tm.width(a) != 32 || self.mentions(ctx, a) {
                return None;
            }
            if let Some(k) = ctx.tm.as_const(a) {
                add_fixed_words(k, k + n as u64, &mut words)?;
                continue;
            }
            // (A constant plus terms the path condition bounds.)
            let (_, k) = ctx.tm.linear(a);
            let k = k as u32 as u64;
            let base = ctx.tm.konst(32, k);
            let size = ctx.tm.konst(32, n as u64);
            let (lo, hi) = enclose(ctx, a, base, size, 4 * PLACE_WORDS as u64)?;
            add_fixed_words(k + lo, k + hi, &mut words)?;
        }
        Some(words)
    }

    /// May the load of `size` bytes at `a` meet the places this function's callers left
    /// secrets at (`entry_places`, see [`Need::places`])?  Unless the address is a constant,
    /// or a constant plus terms with factors whose bounds (see [`crate::term::Terms::ubound`])
    /// keep the sum below 2^32, and its range then meets none of them, it may.
    ///
    /// Soundness.  The range is [`k`, `k + sum of factor * bound`]: every value the address
    /// takes, the sum not wrapping around (each term at most its bound, each factor counted as
    /// the unsigned number it is).  A load whose bytes lie outside every place reads memory
    /// the callers left as public as a function checked with no memory secret takes it to be.
    fn meets_entry_places(&self, ctx: &Ctx, a: T, size: u32) -> bool {
        if self.entry_places.is_empty() {
            return false;
        }
        if ctx.tm.width(a) != 32 {
            return true;
        }
        let (terms, k) = ctx.tm.linear(a);
        let k = k as u32 as u128;
        let mut hi = k;
        for &(t, c) in &terms {
            hi += (c as u32 as u128) * ctx.tm.ubound(t, 0) as u128;
            if hi > u32::MAX as u128 {
                return true;
            }
        }
        let (lo, end) = (k as u64, hi as u64 + size as u64);
        self.entry_places.iter().any(|&(plo, phi)| lo < phi && plo < end)
    }

    /// The call to `callee` at `at`, which reads memory that may hold secrets (see
    /// [`Checker::secret_in_memory`]), cannot be relied on: `callee` is not checked for that.
    pub fn memory_to(&mut self, at: u32, callee: &str) {
        if self.stopped(at) {
            return;
        }
        let reason = format!(
            "the call to {callee} may read secrets from memory (stored there by this function, or by a call it gave secrets to), and {callee} is not checked as constant time for that"
        );
        self.fail(reason, at, "any input".into(), None, false);
    }

    /// The path writes the `n` bytes from `addr` on, for certain: a store of the function's
    /// own, a memory routine's fill or copy of a known length, or the words a callee writes
    /// on every path that returns (see [`Checker::wrote_callee`]).  Not inside an arm of a
    /// region whose arms are merged (`Ctx::guards`), where the store is made under the arm's
    /// condition only.  (At most `MAX_WRITTEN` of them are kept: past that, a write is
    /// forgotten, which only makes fewer words written.)
    pub fn wrote(&mut self, ctx: &Ctx, addr: T, n: u32) {
        if n == 0 || !ctx.guards.is_empty() || self.written.len() >= MAX_WRITTEN || ctx.tm.width(addr) != 32 {
            return;
        }
        self.written.push((addr, n));
    }

    /// A verified wipe contract writes exactly n bytes. Keep a symbolic
    /// length only when both machine operands are unmodified parameters.
    /// A conditional or shortened wipe gives no such guarantee (#74).
    pub(crate) fn wrote_wipe(&mut self, ctx: &Ctx, dst: T, n: T) {
        if let Some(bytes) = ctx.tm.as_const(n) {
            self.wrote(ctx, dst, bytes as u32);
        } else if ctx.guards.is_empty()
            && let Some(&i) = self.ptr_params.get(&dst)
            && let Some(&j) = self.count_params.get(&n)
        {
            self.path_sized.insert((i, j));
        }
    }

    /// Use only complete words that the actual length at this call
    /// covers. Secret stores by the wrapper still take precedence.
    pub(crate) fn call_writes(&mut self, ctx: &mut Ctx, callee: &str, i: usize, args: &[T], record: bool) -> StoreMask {
        let mut mask = self.writes_at(ctx, callee, i, args[i], record);
        if let Some(writes) = self.spec.written(callee) {
            for &(_, j) in writes.sized.range((i, 0)..=(i, usize::MAX)) {
                if let Some(&n) = args.get(j)
                    && ctx.tm.width(n) == 32
                    && let Some(bytes) = ctx.tm.as_const(n)
                {
                    let full = bytes.min(STORE_BYTES as u64) & !3;
                    mask |= word_mask(0, full).unwrap_or(0);
                }
            }
        }
        mask
    }

    /// A call to `callee` (whose code is checked here) with arguments `args` returned: the
    /// words it writes behind its pointer parameters on every path that returns (see
    /// [`Spec::written_words`]) are written, from the addresses the arguments hold.  The
    /// result rests on the callee's check saying so: the callee is one it rests on already
    /// (a call given secrets), and `assumed_written` names it, so that the result is checked
    /// again whenever what the callee's check finds changes.
    pub fn wrote_callee(&mut self, ctx: &mut Ctx, callee: &str, args: &[T]) {
        for (i, &v) in args.iter().enumerate() {
            let w = self.call_writes(ctx, callee, i, args, true);
            for (off, n) in store_runs(w) {
                let a = ctx.tm.add_const(v, off as u64);
                self.wrote(ctx, a, n);
            }
        }
        // (Named whether or not it writes any: a result that took none is checked again
        // when the callee's check finds some, which only makes it more precise.)
        self.assumed_written.insert(callee.to_string());
    }

    /// The words a call to `callee` writes behind argument `i`, which holds `v` (see
    /// [`Spec::written_words`]), as a mask: none where they hold only for an argument that is
    /// not null and the path condition (with what the function's callers show, see
    /// [`Checker::implied_here`]) does not show `v` is not.
    pub fn written_at(&mut self, ctx: &mut Ctx, callee: &str, i: usize, v: T) -> u64 {
        self.writes_at(ctx, callee, i, v, false) as u64
    }

    pub(crate) fn writes_at(&mut self, ctx: &mut Ctx, callee: &str, i: usize, v: T, record: bool) -> StoreMask {
        if ctx.tm.width(v) != 32 {
            return 0;
        }
        let spec = self.spec.clone();
        let Some(writes) = spec.written(callee) else {
            return 0;
        };
        let (mask, nonnull) = writes.direct.get(&i).copied().unwrap_or_default();
        let mut known = if nonnull { 0 } else { mask };
        let direct = (nonnull && mask != 0).then_some((0, mask));
        let nested = writes
            .guarded
            .range((i, 0)..=(i, u32::MAX))
            .map(|(&(_, off), &w)| (off, w));
        for (off, w) in direct.into_iter().chain(nested) {
            let addr = ctx.tm.add_const(v, off as u64);
            let zero = ctx.tm.konst(32, 0);
            let ne = ctx.tm.ne(addr, zero);
            if self.implied_here(ctx, ne) {
                known |= w;
            } else if record && ctx.guards.is_empty() && self.path_guards.len() < MAX_WRITTEN {
                // Here the write is not known unconditionally. If v is a
                // parameter p plus k bytes, preserve the implication
                // p + k + off != 0 => these words are written (#74).
                // Never use it for this call or under a merged guard.
                let (terms, k) = ctx.tm.linear(v);
                let [(l, 1)] = terms[..] else { continue };
                let Some(&p) = self.ptr_params.get(&l) else { continue };
                let k = k as u32;
                if k < STORE_BYTES && k.is_multiple_of(4) && (w << (k / 4)) != 0 {
                    *self.path_guards.entry((p, k.wrapping_add(off))).or_default() |= w << (k / 4);
                }
            }
        }
        known
    }

    /// Does the path condition imply `goal` (a condition on this copy), with what every call
    /// of the function shows of its arguments (see [`Need::facts`]) assumed?  (Briefly, see
    /// `Ctx::implied_briefly`: a "no" only costs precision.)
    ///
    /// Soundness.  This check is made for the calls whose facts are assumed, and its result
    /// is used for those calls only (see [`Checker::call_body_facts`]): every run it speaks
    /// of starts with the parameters holding values that satisfy them.
    pub fn implied_here(&mut self, ctx: &mut Ctx, goal: T) -> bool {
        if ctx.tm.is_true(goal) {
            return true;
        }
        let n = ctx.pc.len();
        ctx.pc.extend(self.facts.iter().copied());
        let r = ctx.implied_briefly(goal);
        ctx.pc.truncate(n);
        r
    }

    /// The run of addresses around `v` none of which is 0 that what every call of the function
    /// shows gives (see [`Facts`]): `v` is a pointer parameter's value at the entry plus a
    /// constant `k`, and the parameter's run is `(lo, n)` from it, so the run from `v` is
    /// `(lo - k, n)`.  (The value of a parameter does not change: the symbol is its value at
    /// the entry.)
    pub fn span_of(&self, ctx: &Ctx, v: T) -> Option<(i64, u64)> {
        if self.spans.is_empty() || ctx.tm.width(v) != 32 {
            return None;
        }
        let (terms, k) = ctx.tm.linear(v);
        let [(l, 1)] = terms[..] else { return None };
        let &(_, lo, n) = self.spans.get(&l)?;
        Some((lo - (k as u32 as i32 as i64), n))
    }

    /// The path returns: behind each pointer parameter, keep in [`Checker::written_words`]
    /// only the words this path has written as well.
    ///
    /// Soundness.  Every byte in `Checker::written` was written on this path, from its start
    /// (a path from the entry, see [`Checker::begin_entry`]; a segment that starts elsewhere
    /// starts with none, see [`Checker::begin_path`]): by a store of the function's own made
    /// unconditionally on the path (not under the guard of a merged region), by a memory
    /// routine that writes every byte of its length (`mem_write`), or by a callee that writes
    /// those bytes on every path that returns, as its check found.  A byte at the address of
    /// a pointer parameter (its symbol at the entry) plus a constant is that byte of its
    /// memory, whatever the parameter's value.  Each word kept was written on every path
    /// that returns and was explored, but those whose path condition shows the parameter is
    /// null, which a call with an argument that is not null does not take (it is then
    /// recorded that the words hold for such a call only); where some path was not explored,
    /// the claim is not proved, and the words are not given to callers (see
    /// `verify::ct_hooks::ct_auto`).
    pub fn return_written(&mut self, ctx: &mut Ctx) {
        match &mut self.sized_writes {
            Some(previous) => previous.retain(|pair| self.path_sized.contains(pair)),
            None => self.sized_writes = Some(self.path_sized.clone()),
        }
        match &mut self.guarded_words {
            Some(previous) => intersect_guards(previous, &self.path_guards),
            None => self.guarded_words = Some(self.path_guards.clone()),
        }
        let mut bytes: BTreeMap<usize, [bool; STORE_BYTES as usize]> = BTreeMap::new();
        for &(a, n) in &self.written {
            let (terms, k) = ctx.tm.linear(a);
            let [(l, 1)] = terms[..] else { continue };
            let Some(&i) = self.ptr_params.get(&l) else { continue };
            let k = k as u32 as i32 as i64;
            let b = bytes.entry(i).or_insert([false; STORE_BYTES as usize]);
            for o in k.max(0)..(k + n as i64).min(STORE_BYTES as i64) {
                b[o as usize] = true;
            }
        }
        // (Ordered: each parameter asks the solver, in the order of its symbols.)
        let mut params: BTreeMap<usize, Vec<T>> = BTreeMap::new();
        for (&l, &i) in &self.ptr_params {
            params.entry(i).or_default().push(l);
        }
        for (i, mut leaves) in params {
            leaves.sort_unstable();
            let zero = ctx.tm.konst(32, 0);
            let null = leaves.iter().any(|&l| {
                if ctx.tm.width(l) != 32 {
                    return false;
                }
                let eq = ctx.tm.eq(l, zero);
                ctx.tm.is_true(eq) || ctx.implied_briefly(eq)
            });
            let e = self.written_masks.entry(i).or_insert((None, false));
            if null {
                e.1 = true;
            } else {
                let here = bytes.get(&i).map_or(0, |b| {
                    (0..StoreMask::BITS as usize)
                        .filter(|&j| b[4 * j..4 * j + 4].iter().all(|&x| x))
                        .fold(0 as StoreMask, |m, j| m | (1 << j))
                });
                e.0 = Some(e.0.map_or(here, |w| w & here));
            }
            self.written_words.insert(i, (e.0.map(|m| m as u64), e.1));
        }
    }

    /// A call that leaves secrets in memory only at known places gave the bytes `places`
    /// (address, size) values that depend on no secret: from snapshot `epoch` on, they are
    /// public (see `Checker::fresh_at`), but where a place of `footprint` recorded from now
    /// on meets them.  To be called after the places of the secrets stored before the call
    /// are recorded (see [`Checker::keep_secret_stores`]), and before those of the call's
    /// own extents (see [`Checker::secret_places_from`]).
    ///
    /// Soundness.  The callee writes those bytes on every path that returns (see
    /// [`Checker::written_words`]; each place is of words behind an argument the callee
    /// writes, the argument not null where that matters), outside the words of its extent
    /// behind that argument: values that depend on nothing but what it treats as public,
    /// which this function treats as public too (see [`Checker::clean_results`]).  What
    /// memory held there before the call, a secret this function stored or memory secret as
    /// a whole, is overwritten.  A byte the callee may also have written through another
    /// argument that points to the same memory is in a place of that argument's extent,
    /// recorded after this, which the load counts as secret (as any place recorded later: a
    /// later call that may leave secrets there); a call after which every byte may be secret
    /// is a world event, after which the place no longer counts.  So in a snapshot from
    /// `epoch` on, until such an event, each byte of a place holds what the callee wrote,
    /// public, or what was written there since: by a store of this function (which the
    /// memory term holds, not a load of the snapshot), or by a later call, public or at a
    /// place recorded later.
    pub fn fresh_from(&mut self, ctx: &mut Ctx, epoch: u32, callee: &str, places: &[(T, u32)]) {
        if places.is_empty() {
            return;
        }
        // (Where memory may hold secrets, the words may be ones it makes public: a check made
        // before they were known is made again with them, see `Checker::wants_written`.)
        if self.world_secret()
            || !self.footprint.is_empty()
            || !self.entry_places.is_empty()
            || places.iter().any(|&(a, _)| self.mentions_base(ctx, a))
        {
            self.wants_written.insert(callee.to_string());
        }
        let k = self.footprint.len();
        for &(a, n) in places {
            if self.fresh.len() < MAX_WRITTEN && ctx.tm.width(a) == 32 {
                self.fresh.push((epoch, a, n, k));
            }
        }
        self.refresh(ctx);
    }

    /// Whether the `size` bytes at `a`, read from snapshot `m`, lie within a place of `fresh`
    /// that still holds (no world event since, see [`Checker::world_events`], and no snapshot
    /// secret as a whole between): the same symbolic part, constant offsets within the place.
    /// The latest such place: its snapshot, and the number of places of `footprint` recorded
    /// before it.
    fn fresh_at(&self, ctx: &Ctx, m: u32, a: T, size: u32) -> Option<(u32, usize)> {
        if self.fresh.is_empty() || ctx.tm.width(a) != 32 {
            return None;
        }
        let (mut ta, ka) = ctx.tm.linear(a);
        ta.sort_unstable();
        let mut best: Option<(u32, usize)> = None;
        for &(e, p, n, k) in &self.fresh {
            if m < e
                || self.world_events.iter().any(|&w| w >= e && w <= m)
                || self.epochs.iter().any(|&x| x >= e && x <= m)
            {
                continue;
            }
            let (mut tp, kp) = ctx.tm.linear(p);
            tp.sort_unstable();
            if tp != ta {
                continue;
            }
            // (The offset of `a` into the place, modulo 2^32.)
            let d = (ka as u32).wrapping_sub(kp as u32) as u64;
            if d + size as u64 <= n as u64 && best.is_none_or(|b| k > b.1 || (k == b.1 && e > b.0)) {
                best = Some((e, k));
            }
        }
        best
    }

    /// The function stores `val` at `addr`.  A value that depends on the secrets stored
    /// anywhere but in a private object (its own frame and locals, dead once it returns)
    /// makes the function one that may leave secrets in memory for its callers.
    pub fn stored(&mut self, ctx: &mut Ctx, addr: T, val: T) {
        if !self.dirty && ctx.region(addr).is_none() && self.mentions(ctx, val) {
            let n = ctx.tm.width(val) as u64 / 8;
            let size = ctx.tm.konst(32, n);
            self.secret_store_sized(ctx, addr, size);
        }
    }

    /// [`Checker::stored`] of `n` bytes, each of value `val`.
    pub fn stored_bytes(&mut self, ctx: &mut Ctx, addr: T, val: T, n: u32) {
        if !self.dirty && ctx.region(addr).is_none() && self.mentions(ctx, val) {
            let size = ctx.tm.konst(32, n as u64);
            self.secret_store_sized(ctx, addr, size);
        }
    }

    /// A value that depends on the secrets is stored at `addr`, outside the function's frame.
    /// Into a secret object: nothing more is secret than was (every caller treats the object
    /// as secret).  Through a pointer parameter (the address is computed from it and from
    /// nothing else secret or pointing to secret memory): that parameter joins
    /// `dirty_params`. At a known place in a static object (with a size,
    /// see [`Checker::secret_store_sized`]) the words join `fixed_stores`.
    /// Anywhere else the function is `dirty`.
    ///
    /// Soundness.  A caller takes the call to leave the memory it treats as public as it
    /// found it only if, for every parameter in the callee's `dirty_params`, it passes memory
    /// it marked secret for this call, a local object of its own, or memory behind a pointer
    /// parameter of its own (see `verify::ct_hooks::ct_event`).  The bytes the callee changed
    /// are within the object the argument points into (an access through the parameter stays
    /// within the object it points to, the source having defined behaviour).  Memory the
    /// caller marked secret is told by its address, and so already secret; the contents of
    /// a local object passed to a call are taken as secret after it (the call's results);
    /// memory behind a parameter of the caller is the caller's own store through that
    /// parameter (the same rule applies to it), and the caller takes all of memory as secret
    /// after the call, as after a store of its own through a pointer it does not know to
    /// point to secret memory (an alias of that memory may be read through another pointer).
    /// A store in a static object is at the same place in the caller as
    /// here, outside its local objects. The caller adds those words to
    /// its own stores and to its footprint after the call, so any load
    /// that may alias those words reads secret memory. An unknown place
    /// still makes all memory secret.
    pub fn secret_store_to(&mut self, ctx: &mut Ctx, addr: T) {
        self.secret_store_extent(ctx, addr, None);
    }

    /// [`Checker::secret_store_to`] of the `size` bytes from `addr` on: where they land
    /// behind a pointer parameter, they join [`Checker::dirty_extents`].
    ///
    /// Soundness.  The extent says where, from the address the parameter holds, the
    /// function may store a value that depends on the secrets: every such store (of its own,
    /// of a memory routine, of a callee given its memory, see `verify::ct_hooks::ct_event`)
    /// comes here with its address and size, and the offsets of its bytes are enclosed in
    /// the words recorded (see `enclose`: the address the parameter plus a constant plus
    /// terms the path condition bounds, on this path) or the extent is unbounded.  A path
    /// not explored (a bounded result) may store elsewhere: the claim of the function is then
    /// not proved, and so neither is that of a caller that rests on it.
    pub fn secret_store_sized(&mut self, ctx: &mut Ctx, addr: T, size: T) {
        self.secret_store_extent(ctx, addr, Some(size));
    }

    fn secret_store_extent(&mut self, ctx: &mut Ctx, addr: T, size: Option<T>) {
        if self.dirty {
            return;
        }
        match self.dest_kind(ctx, addr) {
            Dest::Frame | Dest::Secret(None) => {}
            Dest::Secret(Some(p)) | Dest::Param(p) => {
                // An optional output may be absent (#74). Use only a
                // test of the entry argument on this path. Testing the
                // store address (e.g. p + 4) would not suffice. A single
                // unguarded store cancels the fact for this parameter.
                let guarded = self.pointer_inputs.get(&p).is_some_and(|&arg| {
                    let zero = ctx.tm.konst(32, 0);
                    let ne = ctx.tm.ne(arg, zero);
                    ctx.pc.contains(&ne)
                });
                join_store_param(&mut self.dirty_params, &mut self.nonnull_stores, p, guarded);
                let w = size.and_then(|n| self.param_extent(ctx, p, addr, n));
                join_mask(&mut self.store_masks, p, w);
                join_extent(&mut self.dirty_extents, p, w.and_then(|m| u64::try_from(m).ok()));
            }
            Dest::Other => {
                self.dirty = size.and_then(|n| self.fixed_store(ctx, addr, n)).is_none();
            }
        }
    }

    /// Record a store contained in a known static object, for example
    /// the temporary pad written alongside a caller's HMAC context (#74).
    /// Bound an indexed store just as for [`Checker::secret_words_in_memory`].
    fn fixed_store(&mut self, ctx: &mut Ctx, addr: T, size: T) -> Option<()> {
        if ctx.tm.width(addr) != 32 || self.mentions(ctx, addr) {
            return None;
        }
        let k = ctx.tm.linear(addr).1 as u32 as u64;
        let base = ctx.tm.konst(32, k);
        let (lo, hi) = enclose(ctx, addr, base, size, 4 * PLACE_WORDS as u64)?;
        if !self
            .spec
            .program
            .public
            .iter()
            .any(|&(a, b)| a as u64 <= k + lo && k + hi <= b as u64)
        {
            return None;
        }
        add_fixed_words(k + lo, k + hi, &mut self.fixed_stores)
    }

    /// The words behind pointer parameter `p` that the `size` bytes from `addr` (an address
    /// built of the parameter, see [`Checker::dest_kind`]) meet, as a mask (see
    /// [`Checker::dirty_extents`]), if the offsets are bounded.
    fn param_extent(&mut self, ctx: &mut Ctx, p: usize, addr: T, size: T) -> Option<StoreMask> {
        let leaves = sym_leaves(ctx, addr);
        let base = leaves
            .into_iter()
            .find(|l| self.ptr_params.get(l) == Some(&p) || self.base_params.get(l) == Some(&p))?;
        let (lo, hi) = enclose(ctx, addr, base, size, STORE_BYTES as u64)?;
        word_mask(lo, hi)
    }

    /// Where a store at `addr` lands (see [`Dest`]).
    pub fn dest_kind(&mut self, ctx: &mut Ctx, addr: T) -> Dest {
        if ctx.region(addr).is_some() {
            return Dest::Frame;
        }
        if let Some(p) = self.secret_target(ctx, addr) {
            return Dest::Secret(p);
        }
        // The memory of a pointer parameter not marked secret: the address built of it and
        // of public values that point to no secret memory.
        let leaves = sym_leaves(ctx, addr);
        let params: BTreeSet<usize> = leaves.iter().filter_map(|l| self.ptr_params.get(l)).copied().collect();
        if params.len() != 1 || leaves.iter().any(|l| self.secret.contains(l) || self.bases.contains(l)) {
            return Dest::Other;
        }
        params.into_iter().next().map_or(Dest::Other, Dest::Param)
    }

    /// Where a store at `addr` (outside the frame) lands, if in secret memory: `Some(None)`, a
    /// fixed offset into a secret object; `Some(Some(i))`, the memory of pointer parameter
    /// `i`, marked secret, the address built of it and of public values only.  `None`:
    /// anywhere else, as far as the term shows.
    fn secret_target(&mut self, ctx: &mut Ctx, addr: T) -> Option<Option<usize>> {
        let leaves = sym_leaves(ctx, addr);
        let based: Vec<T> = leaves.iter().copied().filter(|l| self.bases.contains(l)).collect();
        if based.is_empty() {
            // A fixed offset into a secret object (and nothing else that is a pointer).
            let (terms, k) = ctx.tm.linear(addr);
            let k = k as u32;
            return (terms.is_empty() && self.spec.program.objects.iter().any(|o| k >= o.0 && k < o.1)).then_some(None);
        }
        let params: BTreeSet<usize> = based.iter().filter_map(|l| self.base_params.get(l).copied()).collect();
        // (Exactly one parameter's memory, the address otherwise built of public values.)
        let others_secret = leaves
            .iter()
            .any(|l| !self.bases.contains(l) && self.secret.contains(l));
        if params.len() != 1
            || based.len() != based.iter().filter(|l| self.base_params.contains_key(l)).count()
            || others_secret
        {
            return None;
        }
        params.into_iter().next().map(Some)
    }

    /// What the last call given secrets marked, per argument, as pointing to secret memory.
    pub fn last_pointees(&self) -> &[bool] {
        &self.last_pointees
    }

    /// The code branches on `c` to an arm that only leads to a call to `name`, a function
    /// declared not to return (a fatal error handler: `ensure` → `__fatal_error`).  Returns
    /// whether the branch is accepted without its condition being proved independent of the
    /// secrets; where it may depend on them, `name` is recorded and the claim becomes one
    /// about the runs that do not end in such a function.
    ///
    /// Soundness.  A run that takes that arm calls `name` and never returns: it has no time
    /// to compare.  The claim, two runs with the same public inputs take the same time,
    /// is made for the runs that return; for two such runs the branch goes the same way
    /// (the other way ends in `name`), so both follow the same path through it.  What the
    /// failure reveals is that it happened, which the run shows anyway by not returning; the
    /// report names the functions so that the weaker claim is visible (`fatal`).
    pub fn fatal_condition(&mut self, ctx: &mut Ctx, c: T, name: &str) -> bool {
        if self.done() {
            return true;
        }
        if !self.independent(ctx, c) {
            self.fatal.insert(name.to_string());
        }
        true
    }

    /// The path follows an arm that only leads to a function declared not to return, or calls
    /// one: nothing after this point bears on the time of a run that returns.
    pub fn set_failing(&mut self) {
        self.failing = true;
    }

    /// See [`Checker::set_failing`].
    pub fn failing(&self) -> bool {
        self.failing
    }

    /// The path returns to the function's caller.  One that was taken to end in a function
    /// that does not return ([`Checker::set_failing`]) was not checked from there on, and
    /// the condition of the branch that led it there was not either: a run that returns
    /// took it, so the claim, which is one about the runs that return, is not
    /// established.  (No path does where the function it was taken to end in is the one
    /// the source declares not to return, which `Spec::set_noreturn` is given by function;
    /// this refuses the claim where that went wrong, whatever the reason.)
    pub(crate) fn returned_failing(&mut self) {
        if self.failing {
            self.unsupported.get_or_insert_with(|| {
                "a path taken to end in a function that does not return comes back to the caller: what it does \
                 from there was not checked"
                    .into()
            });
        }
    }

    /// A path or a segment of one starts.
    pub fn begin_path(&mut self) {
        self.failing = false;
        // (A segment that starts from a state of the middle of a path, a loop step or a
        // join, knows of no byte written before it: see `Checker::wrote`.)
        self.written.clear();
        self.path_guards.clear();
        self.path_sized.clear();
        self.fresh.clear();
        self.world_events.clear();
    }

    /// A library routine that computes a value and stores nothing (`abs`, see
    /// `verify::ct_hooks::ct_value_routine`) was given secrets: what it leaves in the
    /// registers it may change (`results`) is secret; memory is as it was.  Sound where the
    /// routine's code is verified against its text, which stores nothing (a store would be a
    /// difference, see `verify::library_routines`), and checked as constant time for every
    /// parameter secret: the result rests on both (`callees`).
    pub fn value_results(&mut self, ctx: &mut Ctx, results: &[T]) {
        for &r in results {
            self.secret.extend(sym_leaves(ctx, r));
        }
        self.refresh(ctx);
    }

    /// A call to a function whose code is checked here (see [`Checker::call_body_public`]) was
    /// given secrets, and the function is taken not to leave secrets in memory: what it
    /// returns (`results`) is secret, memory is not (unless it was already).
    ///
    /// Soundness.  The callee is checked, for (a superset of) the secrets this call gives it,
    /// to store no value that depends on them outside its own frame, nor to call a function
    /// given secrets that may (the result rests on that: `assumed_clean`).  Its stores are
    /// then of values that depend only on what it treats as public, which this function
    /// treats as public too (the callee's secrets include all this call gives it), at
    /// addresses independent of the secrets (proved in the callee): the two runs leave the
    /// same bytes at the same places, and memory that was public before the call is public
    /// after it.  Secret memory (behind a secret pointer, a secret object) stays secret: it
    /// is told by its address.  Memory that was secret everywhere before the call (`from`)
    /// stays so.
    pub fn clean_results(&mut self, ctx: &mut Ctx, callee: &str, results: &[T], havoc: &[u32]) {
        self.assumed_clean.insert(callee.to_string());
        for &r in results {
            self.secret.extend(sym_leaves(ctx, r));
        }
        self.epochs.extend(havoc.iter().copied());
        self.refresh(ctx);
    }

    /// A memory routine stored values that depend on the secrets from `dest` on (and on
    /// nothing else): what it returns or leaves in registers (`results`) is secret, and so
    /// are the local objects it may have written (`havoc`, and their contents among the
    /// results).  Memory stays as secret as it was where `dest` points into secret memory or
    /// to a local object; where it points into the memory of a pointer parameter, the
    /// function stored there itself (see [`Checker::secret_store_to`]) and all of memory is
    /// secret from snapshot `epoch` on; anywhere else, the function is `dirty` as well.
    ///
    /// Soundness.  The routine (`mem_write`) writes nothing but the bytes from `dest` on, as
    /// many as its length says, and the source having defined behaviour they lie within the
    /// object `dest` points into: a secret object (a fixed offset into it) or the memory of a
    /// pointer parameter marked secret, every access to which is secret (told by its
    /// address, as for the function's own stores; a public pointer is taken not to point
    /// into secret memory); a local object, whose contents after the call are secret; or the
    /// memory of a parameter, as a store of the function's own there.  Memory that was
    /// public before the call is unchanged elsewhere; what the routine read and may hold in
    /// registers is taken as secret.
    pub fn copied_to(&mut self, ctx: &mut Ctx, dest: T, results: &[T], havoc: &[u32], epoch: u32) {
        self.copied_to_len(ctx, dest, None, results, havoc, epoch);
    }

    /// [`Checker::copied_to`], where the routine writes `len` bytes (if known) from `dest` on.
    /// Into the memory of a pointer parameter, or anywhere else outside the frame, with a
    /// length the path condition bounds: those bytes (as many as the bound) are secret from
    /// snapshot `epoch` on, and nothing else is (a place of `footprint`); anywhere else the
    /// function is `dirty` as before, and in the memory of a pointer parameter it stored
    /// them there itself (see [`Checker::secret_store_sized`]).  Returns whether it took
    /// that way: the caller must then keep what memory held secret before the call (see
    /// [`Checker::keep_secret_stores`]), or take all of it as secret.
    ///
    /// Soundness.  The routine writes only within the `len` bytes from `dest` on.
    /// The library contract (`verify::library_routines`) or a separate proof of the
    /// leaf's stores (`verify::leaf_writes`) establishes this. The bound on `len`
    /// on this path thus covers every byte it wrote, wherever `dest` points
    /// (a load not shown apart from it is secret, see [`Checker::keep_secret_stores`]).
    pub fn copied_to_len(
        &mut self,
        ctx: &mut Ctx,
        dest: T,
        len: Option<T>,
        results: &[T],
        havoc: &[u32],
        epoch: u32,
    ) -> bool {
        let kind = self.dest_kind(ctx, dest);
        let n = match kind {
            Dest::Param(_) | Dest::Other => len.and_then(|l| bound(ctx, l, 1 << 16)),
            _ => None,
        };
        if let (Some(n), Some(l)) = (n, len) {
            self.secret_store_sized(ctx, dest, l);
            for &r in results {
                self.secret.extend(sym_leaves(ctx, r));
            }
            self.epochs.extend(havoc.iter().copied());
            if n > 0 {
                self.push_place(ctx, epoch, dest, l, n as u32);
            }
            self.refresh(ctx);
            return true;
        }
        if kind == Dest::Other {
            self.secret_results(ctx, results, epoch, havoc);
            return false;
        }
        self.secret_store_to(ctx, dest);
        for &r in results {
            self.secret.extend(sym_leaves(ctx, r));
        }
        self.epochs.extend(havoc.iter().copied());
        if let Dest::Param(_) = kind {
            self.from = Some(self.from.map_or(epoch, |f| f.min(epoch)));
            self.world_events.push(epoch);
        }
        self.refresh(ctx);
        false
    }

    /// A call that leaves secrets in memory only where they were (a callee checked not to store
    /// any) is made at snapshot `epoch - 1`, after this function stored values that depend
    /// on the secrets at the places `stores` (address and value; world memory, outside
    /// secret memory).  Returns whether those places now hold secrets from snapshot `epoch`
    /// on, the rest of memory as public as it was; otherwise (every byte of memory secret
    /// before the call, or a store to a place no address tells: `havoc`) the caller makes
    /// all of memory secret from `epoch` on, as before.
    ///
    /// Soundness.  The memory after the call is a new snapshot, the stores before it
    /// forgotten: the call may have changed any byte the callee can reach.  It changed none
    /// into a value that depends on the secrets (the callee is checked to store no such
    /// value outside its frame, but through pointer parameters handled by the caller as its
    /// own stores), so a byte of the new snapshot holds a secret only where the old one did:
    /// at one of these places, at a place of `footprint` (kept from earlier calls, for every
    /// later snapshot), in secret memory (told by the address, as ever), or where the old
    /// snapshot was secret as a whole (`epochs`, `from`: then this does not apply).  A load
    /// is public only where its address is apart from every place (see `Checker::apart`);
    /// any load it cannot tell apart is secret.  Memory snapshots only grow along a path.
    pub fn keep_secret_stores(&mut self, ctx: &mut Ctx, stores: &[(T, T)], havoc: bool, now: u32, epoch: u32) -> bool {
        if havoc || self.from.is_some() || self.epochs.contains(&now) {
            return false;
        }
        let mut grew = false;
        for &(a, v) in stores {
            if self.mentions(ctx, v) && !self.points_secret(ctx, a) {
                let n = ctx.tm.width(v) as u32 / 8;
                let size = ctx.tm.konst(32, n as u64);
                self.push_place(ctx, epoch, a, size, n);
                grew = true;
            }
        }
        if grew {
            self.refresh(ctx);
        }
        true
    }

    /// Are the `na` bytes at `a` apart from the `nb` bytes at `b` whatever the values of the
    /// symbols: the same symbolic part, and constant offsets whose ranges do not meet (the
    /// address space wraps around, as the core's does).
    fn apart(ctx: &Ctx, (a, na): (T, u32), (b, nb): (T, u32)) -> bool {
        let (mut ta, ka) = ctx.tm.linear(a);
        let (mut tb, kb) = ctx.tm.linear(b);
        ta.sort_unstable();
        tb.sort_unstable();
        if ta != tb || ctx.tm.width(a) != 32 || ctx.tm.width(b) != 32 {
            return false;
        }
        // (The offset of `a` from `b`, modulo 2^32.)
        let d = (ka as u32).wrapping_sub(kb as u32) as u64;
        let (na, nb) = (na as u64, nb as u64);
        d >= nb && d + na <= 1 << 32
    }

    /// After a call taken not to leave secrets in memory but behind its pointer parameters,
    /// within the words its extents say (see [`Checker::dirty_extents`]): the bytes `places`
    /// (address, size) may hold secrets from snapshot `epoch` on.
    ///
    /// Soundness.  The callee stores values that depend on the secrets this call gives it
    /// (a subset of those it is checked for) only behind those parameters, at offsets within
    /// the words of their extents, which these places cover, from the addresses this call
    /// passes.  Every other byte holds what it held, or a value that depends on no secret
    /// (see [`Checker::clean_results`]); a load not shown apart from every place is secret
    /// (see [`Checker::keep_secret_stores`]).
    pub fn secret_places_from(&mut self, ctx: &mut Ctx, epoch: u32, places: &[(T, u32)]) {
        if places.is_empty() {
            return;
        }
        for &(a, n) in places {
            let size = ctx.tm.konst(32, n as u64);
            self.push_place(ctx, epoch, a, size, n);
        }
        self.refresh(ctx);
    }

    /// The `size` bytes (at most `n`) from `a` on hold secrets from snapshot `epoch` on: a
    /// place of `footprint`.  Where `a` is a term of the function's parameters at the entry
    /// (see [`Checker::invariant`]) plus other terms the path condition bounds, the place is the
    /// range from that term that covers every offset (see [`enclose`]): a load at a constant
    /// offset from the same term is then told apart from it by the addresses alone (see
    /// [`Checker::apart`]).  It covers every byte the raw place does, on this path.
    fn push_place(&mut self, ctx: &mut Ctx, epoch: u32, a: T, size: T, n: u32) {
        let (terms, _) = ctx.tm.linear(a);
        if terms.len() > 1 {
            for &(t, c) in &terms {
                if c == 1
                    && self.invariant(ctx, t)
                    && let Some((lo, hi)) = enclose(ctx, a, t, size, STORE_BYTES as u64)
                {
                    let b = ctx.tm.add_const(t, lo);
                    self.footprint.push((epoch, b, (hi - lo) as u32));
                    return;
                }
            }
        }
        self.footprint.push((epoch, a, n));
    }

    /// Every byte of memory is secret from snapshot `epoch` on.
    pub fn world_secret_from(&mut self, ctx: &mut Ctx, epoch: u32) {
        self.from = Some(self.from.map_or(epoch, |f| f.min(epoch)));
        self.world_events.push(epoch);
        self.refresh(ctx);
    }

    /// A call was given secrets: what it returns (`results`, symbols of the first copy) and all of
    /// memory from snapshot `epoch` on are secret.
    pub fn secret_results(&mut self, ctx: &mut Ctx, results: &[T], epoch: u32, havoc: &[u32]) {
        // (Secrets the callee may have left in memory stay there for this function's callers.)
        self.dirty = true;
        for &r in results {
            self.secret.extend(sym_leaves(ctx, r));
        }
        self.epochs.extend(havoc.iter().copied());
        self.from = Some(self.from.map_or(epoch, |f| f.min(epoch)));
        self.world_events.push(epoch);
        self.refresh(ctx);
    }

    // ----- paths and loop steps -----------------------------------------------------------------

    /// A path from the function entry starts.
    pub fn begin_entry(&mut self, ctx: &mut Ctx) {
        self.provisional = false;
        self.after_indirect = false;
        self.branch_failures_only = true;
        self.failing = false;
        self.written.clear();
        self.path_guards.clear();
        self.path_sized.clear();
        self.fresh.clear();
        self.world_events.clear();
        if self.secret != self.entry.0
            || self.epochs != self.entry.1
            || self.from != self.entry.2
            || !self.footprint.is_empty()
        {
            self.secret = self.entry.0.clone();
            self.epochs = self.entry.1.clone();
            self.from = self.entry.2;
            self.footprint.clear();
            self.refresh(ctx);
        }
    }

    /// The path arrives at a loop's cut point: add what is secret here to `seen`, the join of
    /// the arrivals there (see [`Checker::begin_step_from`]).
    pub fn arrived(&self, seen: &mut Secrets) {
        seen.after_indirect |= self.after_indirect;
        seen.nonbranch_failure |= !self.branch_failures_only;
        seen.secret.extend(self.secret.iter().copied());
        seen.epochs.extend(self.epochs.iter().copied());
        if let Some(f) = self.from {
            seen.from = Some(seen.from.map_or(f, |g| g.min(f)));
        }
        seen.footprint.extend(self.footprint.iter().copied());
    }

    /// A loop step as [`Checker::begin_step_from`] with nothing taken as secret at the
    /// arrivals beyond the entry's.  This is what a step started from before the arrivals
    /// were joined, and it is not enough for a secret that reaches the loop from code before
    /// it (a call's result or memory a call made secret): callers must use
    /// [`Checker::begin_step_from`] with the join of the arrivals ([`Checker::arrived`]).
    #[deprecated(
        since = "0.1.9",
        note = "use `begin_step_from` with the join of what the arrivals at the cut point took as secret; without it a secret from before the loop is missed"
    )]
    pub fn begin_step(&mut self, ctx: &mut Ctx, fresh: &[T], world: Option<u32>) {
        self.begin_step_from(ctx, fresh, world, &Secrets::default())
    }

    /// A loop step starts from an arbitrary state of the loop relation, in which the symbols
    /// `fresh` and the world-memory snapshot `world` (if any) are secret, and so is
    /// everything `start` takes as secret: the join of what was secret at the arrivals at the
    /// cut point (see [`Checker::arrived`]).
    ///
    /// Soundness.  The start state is made of terms of the arrivals (the candidates of the
    /// relation: values of earlier code, such as what a call returned before the loop, or a
    /// load from the memory the arrival holds, when the loop keeps world memory as it was)
    /// and of the unknowns `fresh` and `world`.  A term of an arrival depends on the secrets
    /// where the checker of that arrival says so: the symbols it took as secret (a secret
    /// parameter, the results of a call given secrets), the snapshots of memory it took as
    /// secret (after a call that may have left secrets anywhere) and the places of memory it
    /// stored secrets to before a call (`footprint`).  The entry's are not enough: a value
    /// loaded before the loop from memory a call made secret, carried through the loop in a
    /// register, or still in memory the step reads, is secret in the step too.  `start`
    /// holds what every arrival seen took as secret; the driver checks, at the end of a round
    /// of steps, that no arrival of the round took more than the steps started with (an
    /// arrival of a step that does is a refutation, and the round is made again from the
    /// larger join), so that in the round that proves the loop, every state the relation
    /// admits at every arrival is covered by what the steps took as secret.  Taking more as
    /// secret than an arrival did only adds obligations.
    pub fn begin_step_from(&mut self, ctx: &mut Ctx, fresh: &[T], world: Option<u32>, start: &Secrets) {
        self.provisional = true;
        self.after_indirect = start.after_indirect && self.violation.is_some();
        self.branch_failures_only = !start.nonbranch_failure;
        self.failing = false;
        self.steps = true;
        self.written.clear();
        self.path_guards.clear();
        self.path_sized.clear();
        self.fresh.clear();
        self.world_events.clear();
        let mut secret = self.entry.0.clone();
        secret.extend(start.secret.iter().copied());
        secret.extend(fresh.iter().copied());
        let mut epochs = self.entry.1.clone();
        epochs.extend(start.epochs.iter().copied());
        epochs.extend(world);
        let from = match (self.entry.2, start.from) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        // (The places of `footprint` of the arrivals stay secret: the step may read the
        // memory of an arrival, which holds secrets there.)
        let footprint: Vec<(u32, T, u32)> = start.footprint.iter().copied().collect();
        if secret != self.secret || epochs != self.epochs || from != self.from || footprint != self.footprint {
            self.secret = secret;
            self.epochs = epochs;
            self.from = from;
            self.footprint = footprint;
            self.refresh(ctx);
        }
    }

    /// A new round of loop steps: forget the failures of the last one.
    pub fn begin_round(&mut self) {
        self.prov_fail = None;
    }

    /// The proof by induction is over (whether it succeeded or not).
    pub fn end_steps(&mut self, ctx: &mut Ctx) {
        self.begin_entry(ctx);
    }

    /// Is a world-memory store of `val` at `addr` one of a public value to public memory?
    pub fn public_store(&mut self, ctx: &mut Ctx, addr: T, val: T) -> bool {
        self.points_secret(ctx, addr) || self.independent(ctx, val)
    }

    /// The path arrives at a loop's cut point with world memory at snapshot(s) `now` and the
    /// stores `stores` (address and value) on top, and the loop does not keep world memory as
    /// it was: must a step take the memory it starts from (a new snapshot) as secret as a
    /// whole?  When not, the places where this memory may hold secrets are added to `seen`
    /// (see [`Checker::arrived`]), as places of every snapshot, and a step takes them as
    /// secret (see [`Checker::begin_step_from`]).
    ///
    /// Soundness.  The memory here holds secrets only at the places of `footprint` and those
    /// of the stores of secrets, unless a snapshot it rests on is secret as a whole (`from`,
    /// `epochs`: then the step takes it so) or, in a function checked with all of memory
    /// secret, outside the words its callers show to be public (which a step takes as secret
    /// in every snapshot, see `Checker::entry_public_at`).  A place joins `seen` only with
    /// an address that means the same in every state of the loop: a term of the function's
    /// parameters as they were at the entry, of memory at the entry and of constants, or one
    /// such term plus offsets the path condition here bounds, the place then widened to
    /// cover every offset (see `enclose`).  Any other place makes the step take all of
    /// memory as secret.  A load in a step not shown apart from every place is secret.
    pub fn arrival_world(&mut self, ctx: &mut Ctx, stores: &[(T, T)], now: &[u32], seen: &mut Secrets) -> bool {
        if self.from.is_some() || now.iter().any(|m| self.epochs.contains(m)) {
            return true;
        }
        let mut places = Vec::new();
        for (_, a, n) in self.footprint.clone() {
            let Some(p) = self.invariant_place(ctx, a, n) else {
                return true;
            };
            places.push(p);
        }
        for &(a, v) in stores {
            if !self.public_store(ctx, a, v) {
                let n = ctx.tm.width(v) as u32 / 8;
                let Some(p) = self.invariant_place(ctx, a, n) else {
                    return true;
                };
                places.push(p);
            }
        }
        seen.footprint.extend(places.into_iter().map(|(a, n)| (0, a, n)));
        false
    }

    /// Is `t` a term of the function's parameters as they were at the entry, of memory at the
    /// entry and of constants only (the same value in every state of a loop)?
    fn invariant(&self, ctx: &Ctx, t: T) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            match ctx.tm.node(x) {
                Node::Sym(_) => {
                    if !self.names.contains_key(&x) {
                        return false;
                    }
                }
                Node::Load(m, a) => {
                    if *m != 0 {
                        return false;
                    }
                    stack.push(*a);
                }
                n => stack.extend(crate::bv::Prover::children_of(n)),
            }
        }
        true
    }

    /// The `n` bytes at `a` as a place whose address is invariant (see
    /// [`Checker::invariant`]) and that covers them on this path: `a` itself, or a term of
    /// it as base with the offsets the path condition bounds (see [`enclose`]).
    fn invariant_place(&mut self, ctx: &mut Ctx, a: T, n: u32) -> Option<(T, u32)> {
        let size = ctx.tm.konst(32, n as u64);
        let (terms, k) = ctx.tm.linear(a);
        // (Preferably one term plus a constant range: a load at a constant offset from the
        // same term is then told apart from it by the addresses alone.)
        if terms.len() > 1 {
            for &(t, c) in &terms {
                if c == 1
                    && self.invariant(ctx, t)
                    && let Some((lo, hi)) = enclose(ctx, a, t, size, STORE_BYTES as u64)
                {
                    return Some((ctx.tm.add_const(t, lo), (hi - lo) as u32));
                }
            }
        }
        if self.invariant(ctx, a) {
            return Some((a, n));
        }
        let b = ctx.tm.konst(32, k as u32 as u64);
        let (lo, hi) = enclose(ctx, a, b, size, 1 << 16)?;
        Some((ctx.tm.add_const(b, lo), (hi - lo) as u32))
    }

    /// Do places of memory hold secrets this function stored before a call (see
    /// [`Checker::keep_secret_stores`])?  A loop step that starts from an arbitrary state
    /// takes all of its memory as secret then, as after such a call.
    pub fn secret_places(&self) -> bool {
        !self.footprint.is_empty()
    }

    /// Checked with all of memory secret but the words its callers show to be public (see
    /// `Checker::entry_public_at`).
    pub fn entry_world(&self) -> bool {
        self.entry_world
    }

    /// Every byte of memory may hold a secret: after a call that was given secrets and may
    /// have left them anywhere, or in a function checked with all of memory secret.
    pub fn world_secret(&self) -> bool {
        self.from.is_some() || self.entry_world
    }

    // ----- explanations -----------------------------------------------------------------------

    fn label_of_load(&mut self, ctx: &Ctx, l: T, env: &Env) -> String {
        let Node::Load(_, a) = *ctx.tm.node(l) else {
            return ctx.tm.show(l);
        };
        let size = ctx.tm.width(l) / 8;
        let (terms, k) = ctx.tm.linear(a);
        if terms.len() == 1
            && terms[0].1 == 1
            && let Some(name) = self.names.get(&terms[0].0)
            && self.bases.contains(&terms[0].0)
        {
            let k = k as u32 as i32;
            return if size == 1 {
                format!("{name}[{k}]")
            } else {
                format!("*(u{} *)({name} + {k})", size * 8)
            };
        }
        let addr = ctx.tm.eval(a, env, &mut HashMap::new());
        if let Some(o) = self
            .spec
            .program
            .objects
            .iter()
            .find(|o| addr as u32 >= o.0 && (addr as u32) < o.1)
        {
            let off = addr as u32 - o.0;
            return if size == 1 {
                format!("{}[{off}]", o.2)
            } else {
                format!("*(u{} *)({} + {off})", size * 8, o.2)
            };
        }
        format!("*(u{} *){addr:#x}", size * 8)
    }

    /// Two runs that differ: the secret inputs of each and the public inputs they share.
    fn witness(&mut self, ctx: &mut Ctx, env: &Env, t: T, s: T, show: Show) -> String {
        let mut memo = HashMap::new();
        let (v1, v2) = (ctx.tm.eval(t, env, &mut memo), ctx.tm.eval(s, env, &mut memo));
        let fmt = |v: u64| match show {
            Show::Cond => (if v & 1 == 1 { "true" } else { "false" }).to_string(),
            Show::Value => format!("{v:#x}"),
        };
        // Secret leaves of the first copy, and public inputs, in the cone of `t`.
        let mut secret_syms = Vec::new();
        let mut secret_loads = Vec::new();
        let mut public = Vec::new();
        let mut seen = HashSet::new();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            if !seen.insert(x) || seen.len() > 20000 {
                continue;
            }
            match *ctx.tm.node(x) {
                Node::Sym(_) => {
                    if self.secret.contains(&x) {
                        secret_syms.push(x);
                    } else if self.names.contains_key(&x) {
                        public.push(x);
                    }
                }
                Node::Load(m, a) => {
                    let size = ctx.tm.width(x) as u32 / 8;
                    if self.load_secret(ctx, m, a, size) {
                        secret_loads.push(x);
                    }
                    stack.push(a);
                }
                ref n => stack.extend(crate::bv::Prover::children_of(n)),
            }
        }
        secret_syms.sort_unstable();
        secret_loads.sort_unstable();
        public.sort_unstable();
        let mut items: Vec<(String, u64, u64)> = Vec::new();
        for x in secret_syms {
            let y = self.shadow_of(ctx, x);
            let name = self.names.get(&x).cloned().unwrap_or_else(|| ctx.tm.show(x));
            let (a, b) = (ctx.tm.eval(x, env, &mut memo), ctx.tm.eval(y, env, &mut memo));
            items.push((name, a, b));
        }
        for x in secret_loads {
            let y = self.shadow_of(ctx, x);
            let name = self.label_of_load(ctx, x, env);
            let (a, b) = (ctx.tm.eval(x, env, &mut memo), ctx.tm.eval(y, env, &mut memo));
            if !items.iter().any(|i| i.0 == name) {
                items.push((name, a, b));
            }
        }
        // Inputs that differ first.
        items.sort_by_key(|i| i.1 == i.2);
        items.truncate(6);
        let first: Vec<String> = items.iter().map(|i| format!("{} = {:#x}", i.0, i.1)).collect();
        let second: Vec<String> = items.iter().map(|i| format!("{} = {:#x}", i.0, i.2)).collect();
        let mut out = format!(
            "{} with secret {}; {} with secret {}",
            fmt(v1),
            if first.is_empty() {
                "(as given)".into()
            } else {
                first.join(", ")
            },
            fmt(v2),
            if second.is_empty() {
                "(as given)".into()
            } else {
                second.join(", ")
            },
        );
        let mut pubs: Vec<String> = Vec::new();
        for x in public.into_iter().take(6) {
            let name = self.names.get(&x).cloned().unwrap_or_default();
            let v = ctx.tm.eval(x, env, &mut memo);
            let item = format!("{name} = {v:#x}");
            if !pubs.contains(&item) {
                pubs.push(item);
            }
        }
        if !pubs.is_empty() {
            let _ = write!(out, " (public: {})", pubs.join(", "));
        }
        out
    }
}

/// The coverage point of a branch of the source on this path whose condition is `c` or its
/// negation: where the source makes the same decision.
fn source_branch(ctx: &mut Ctx, c: T) -> Option<u32> {
    let n = ctx.tm.not(c);
    (0..ctx.pc.len())
        .filter(|&i| ctx.pc[i] == c || ctx.pc[i] == n)
        .find_map(crate::explain::report::src_cov_at)
}

// ----- helpers and the policies of calls ----------------------------------------------------------

/// Words of arguments a run-time helper of the compiler reads (r0 first).
pub fn helper_words(name: &str) -> usize {
    match name {
        "__aeabi_uidiv" | "__udivsi3" | "__aeabi_idiv" | "__divsi3" | "__umodsi3" | "__modsi3" | "__aeabi_uidivmod"
        | "__aeabi_idivmod" => 2,
        "__aeabi_uldivmod" | "__aeabi_ldivmod" | "__udivdi3" | "__divdi3" | "__umoddi3" | "__moddi3"
        | "__aeabi_lmul" | "__muldi3" | "__aeabi_lcmp" | "__aeabi_ulcmp" => 4,
        "__aeabi_llsl" | "__aeabi_llsr" | "__aeabi_lasr" | "__ashldi3" | "__lshrdi3" | "__ashrdi3" => 3,
        "__clzsi2" | "__ctzsi2" | "__popcountsi2" | "__bswapsi2" | "__paritysi2" | "__ffssi2" => 1,
        "__clzdi2" | "__ctzdi2" | "__popcountdi2" => 2,
        "fabsf" => 1,
        "fabs" | "fabsl" => 2,
        // (Two doubles; `fmaxf` and `fminf` are two words, like any other of two floats.)
        "fmax" | "fmaxl" | "fmin" | "fminl" => 4,
        _ => {
            // Soft float.  Conversions: the source type decides.
            if let Some(conv) = name.strip_prefix("__aeabi_")
                && let Some((from, _)) = conv.split_once('2')
            {
                return if matches!(from, "d" | "l" | "ul") { 2 } else { 1 };
            }
            let unary = ["fix", "float", "trunc", "extend", "neg"];
            let double = name.contains("df") || name.starts_with("__aeabi_d") || name.starts_with("__aeabi_cd");
            if unary.iter().any(|u| name.contains(u)) {
                // __fixdfsi, __floatdisf, __truncdfsf2, __extendsfdf2, __negdf2, ...
                let src_double = name.contains("dfsi")
                    || name.contains("dfdi")
                    || name.contains("truncdf")
                    || name.contains("negdf")
                    || name.contains("float") && name.contains("di");
                return if src_double { 2 } else { 1 };
            }
            if double { 4 } else { 2 }
        }
    }
}

/// The library functions that are accepted with secret contents: their time depends on the
/// addresses and the length only.
///
/// The wiping functions are `memset` under another name: newlib's `explicit_bzero` calls
/// `bzero`, which calls `memset` (they exist so that the compiler cannot drop the call, which
/// changes nothing in what the call does or how long it takes), `explicit_memset` (NetBSD) and
/// C11's `memset_s` fill as `memset` does, after checking their public sizes.  Like `memset`,
/// they are trusted by name.
pub fn mem_policy(name: &str) -> Option<Vec<Arg>> {
    use Arg::*;
    Some(match name {
        "memcpy" | "memmove" => vec![Pointee, Pointee, Length],
        "memset" | "explicit_memset" => vec![Pointee, Value, Length],
        "bzero" | "explicit_bzero" => vec![Pointee, Length],
        // memset_s(dest, destsz, c, n)
        "memset_s" => vec![Pointee, Length, Value, Length],
        "__aeabi_memcpy" | "__aeabi_memcpy4" | "__aeabi_memcpy8" | "__aeabi_memmove" | "__aeabi_memmove4"
        | "__aeabi_memmove8" => vec![Pointee, Pointee, Length],
        // __aeabi_memset(dest, n, c)
        "__aeabi_memset" | "__aeabi_memset4" | "__aeabi_memset8" => vec![Pointee, Length, Value],
        "__aeabi_memclr" | "__aeabi_memclr4" | "__aeabi_memclr8" => vec![Pointee, Length],
        _ => return None,
    })
}

/// What a memory routine of [`mem_policy`] stores, and where.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemWrite {
    /// The bytes at the source argument (by position).
    Copy(usize),
    /// The fill byte argument (by position); `None`: zeros.
    Fill(Option<usize>),
}

/// The destination argument (by position) of a memory routine of [`mem_policy`] and what it
/// stores there: nothing else, the routine writing no memory but the bytes from the
/// destination on, as many as its length says (within the destination's object, the source
/// having defined behaviour).
pub fn mem_write(name: &str) -> Option<(usize, MemWrite)> {
    use MemWrite::*;
    Some(match name {
        "memcpy" | "memmove" | "__aeabi_memcpy" | "__aeabi_memcpy4" | "__aeabi_memcpy8" | "__aeabi_memmove"
        | "__aeabi_memmove4" | "__aeabi_memmove8" => (0, Copy(1)),
        "memset" | "explicit_memset" => (0, Fill(Some(1))),
        "memset_s" => (0, Fill(Some(2))),
        "__aeabi_memset" | "__aeabi_memset4" | "__aeabi_memset8" => (0, Fill(Some(2))),
        "bzero" | "explicit_bzero" | "__aeabi_memclr" | "__aeabi_memclr4" | "__aeabi_memclr8" => (0, Fill(None)),
        _ => return None,
    })
}

/// The policy for the arguments of a call to `name` (a function of the source or external).
pub fn call_policy(spec: &Spec, name: &str, n: usize) -> (Vec<Arg>, bool) {
    if let Some(p) = mem_policy(name) {
        let mut p = p;
        p.resize(n, Arg::Public);
        return (p, false);
    }
    if let Some(marks) = spec.given.marks(name) {
        let p = (0..n)
            .map(|i| match marks.get(i) {
                Some(m) if m.value => Arg::Value,
                Some(m) if m.pointee => Arg::Pointee,
                _ => Arg::Public,
            })
            .collect();
        return (p, true);
    }
    (vec![Arg::Public; n], false)
}

/// The outcome of the constant-time check of one function, as reported.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Outcome {
    /// `proved`, `bounded`, `violation`, `inconclusive` or `unsupported`.
    pub claim: &'static str,
    /// In words, for the report line.
    pub note: String,
    pub violation: Option<Violation>,
    /// The source location of the violation, when known.
    pub source: Option<(String, u32)>,
    /// Every distinct violation of the function's own code (the first is `violation`), at
    /// most [`MAX_VIOLATIONS`], each with its source location when known.  Found past the
    /// first by taking the values of the earlier ones as revealed (see
    /// [`Checker::violations`]).
    pub violations: Vec<(Violation, Option<(String, u32)>)>,
    /// The callees given secrets that are not constant time, with the reason each is not.
    pub callee_violations: Vec<(String, String)>,
    /// Constant-time functions this one gives secrets to: the claim rests on them.
    pub rests_on: Vec<(String, String)>,
    /// Functions with code in the image this one gives secrets to, with what it gives them
    /// (they are checked as constant time for it).
    pub needs: Vec<(String, Need)>,
    pub(crate) later: BTreeMap<String, Need>,
    /// Timing diagnostics for calls made after an unchecked indirect
    /// call may have left secrets anywhere. Never a proof.
    pub after_indirect: Vec<String>,
    /// The callers that gave this function secrets, for which it was checked as constant time
    /// (in addition to its own marks, if any).
    pub checked_for: Vec<String>,
    /// The function may leave secrets in memory (see [`Checker::dirty`]).
    pub dirty: bool,
    /// The words in static objects where it may store secrets (see [`Checker::fixed_stores`]).
    pub fixed_stores: BTreeSet<u32>,
    /// Pointer parameters behind which it may store secrets (see [`Checker::dirty_params`]).
    pub dirty_params: Vec<usize>,
    pub(crate) nonnull_stores: BTreeSet<usize>,
    /// Where behind each of them (see [`Checker::dirty_extents`]).
    pub dirty_extents: Vec<(usize, Option<u64>)>,
    pub(crate) store_masks: BTreeMap<usize, Option<StoreMask>>,
    /// The words behind pointer parameters that every path that returns writes (see
    /// [`Checker::written_words`]), by position, and whether only for an argument that is
    /// not null.
    pub written: Vec<(usize, u64, bool)>,
    pub(crate) writes: Writes,
    /// Callees whose written words the result took (see [`Checker::assumed_written`]).
    pub assumed_written: Vec<String>,
    /// Callees whose written words would make bytes of a local object public (see
    /// [`Checker::wants_written`]).
    pub wants_written: Vec<String>,
    /// Functions declared not to return whose call may depend on the secrets (see
    /// [`Checker::fatal_condition`]): the claim is for the runs that do not end in them.
    pub fatal: Vec<String>,
    /// Callees taken not to leave secrets in memory (see [`Checker::assumed_clean`]).
    pub assumed_clean: Vec<String>,
    /// The value the function returns is independent of the secrets it is given, on every
    /// path checked (see [`Checker::returned`]).
    pub public_return: bool,
    pub(crate) return_word: Option<u32>,
    pub(crate) used_words: BTreeMap<String, u32>,
    /// Callees whose return value was taken as public (see
    /// [`Checker::assumed_public_return`]).
    pub assumed_public_return: Vec<String>,
    /// Declarations of public memory the claim rests on (see [`Checker::assumed_public`]),
    /// its callees' included.
    pub assumed_public: Vec<String>,
    /// Instructions were executed as selects and the equivalence proof did not succeed: its
    /// verdict is to be taken from a run without them.
    pub perturbed: bool,
    /// The list `violations` is cut short: some checks past the first violation were not
    /// made, or not settled (see `Checker::unchecked`).  Why, with how many instructions.
    pub cut_short: Option<String>,
    /// Set when the checks of callers and callees did not settle (`--timeout`): the callees
    /// this function is known to give secrets to, from the check of its own marks alone.
    /// A violation of any other callee is not confirmed as one of this function (see
    /// `verify::ct_hooks::ct_callees`).
    pub(crate) confirmed: Option<BTreeSet<String>>,
    /// Set under `--timeout` where a run with the time would check this function again, or
    /// further: its check was not made, or not to its end, or it took something of such a
    /// check, or the function is one that such a check may call.  What it gives the
    /// functions it calls is then not all known (see `verify::ct_hooks::ct_left_open`).
    pub(crate) open: bool,
    /// Where the check of this function did not run (`inconclusive`, "constant time not
    /// checked"), or a run with the time would make it again or further (its result, or its
    /// line of further violations, then says so): the functions with code in the image that
    /// it calls and that no check of it gave secrets to.  They are not checked for the
    /// secrets it may give them, whatever their own results say (see
    /// `verify::ct_hooks::ct_callees_not_reached`).  All of them, where the text of the
    /// result has the first few.
    pub not_reached: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::{Mark, Need, store_runs, word_mask};

    #[test]
    fn a_noreturn_name_requires_every_namesake_to_be_declared_so() {
        use super::{Image, Options, Spec};
        let image = Image::from_raw(&[0; 8], 0x1000, "1000 T end\n1002 T absent\n1004 T stop\n").unwrap();
        let mut marks = Options::default();
        marks.funcs.push(("helper".into(), vec![]));
        for (first, second) in [
            ("_Noreturn void end(void);", "void other(void);"),
            ("void other(void);", "_Noreturn void end(void);"),
        ] {
            let source = format!("void helper(void) {{}} {first} {second} _Noreturn void stop(void);");
            let mut prog = crate::c::parse_text("a.c", &source, &Default::default()).unwrap();
            let spec = Spec::new(&prog, &image, &[], &marks).unwrap();
            assert!(spec.noreturn.contains_key(&0x1000));
            assert!(!spec.noreturn.contains_key(&0x1002));
            assert!(spec.noreturn.contains_key(&0x1004));
            // Model a second unit with a different declaration of this name.
            prog.funcs.iter_mut().find(|f| &*f.name == "other").unwrap().name = "end".into();
            let mixed = Spec::new(&prog, &image, &[], &marks).unwrap();
            assert!(!mixed.noreturn.contains_key(&0x1000));
            assert!(mixed.noreturn.contains_key(&0x1004));
        }
    }

    #[test]
    fn watched_checks_share_the_program_but_have_independent_reads() {
        use super::{Arc, Image, Options, Spec};
        let prog = crate::c::parse_text("a.c", "void helper(unsigned *p) {}", &Default::default()).unwrap();
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "1000 T helper\n").unwrap();
        let mut marks = Options::default();
        marks.funcs.push(("helper".into(), vec!["0".into()]));
        let mut spec = Spec::new(&prog, &image, &[], &marks).unwrap();
        spec.set_bodies([("helper".into(), 1)].into());
        let (first, reads) = spec.watched();
        let (second, other) = spec.watched();
        assert!(Arc::ptr_eq(&first.program, &second.program));
        assert!(Arc::ptr_eq(
            first.bodies.as_ref().unwrap(),
            second.bodies.as_ref().unwrap()
        ));
        assert!(Arc::ptr_eq(&first.noreturn, &second.noreturn));
        assert!(!first.is_dirty("helper"));
        let changed = spec.with_dirty(&["helper".into()].into());
        assert!(!first.agrees(&changed, &reads));
        assert!(second.agrees(&changed, &other));
        spec.set_bodies(Default::default());
        assert_eq!(first.body("helper"), Some(1));
        assert_eq!(spec.body("helper"), None);
    }

    /// GCC can keep a pointer one word before a buffer and increment
    /// before the first access. Check a loop step with a nonzero index,
    /// then allow a zero index and a nonzero one whose stride wraps.
    #[test]
    fn first_possible_word_of_an_indexed_store() {
        use crate::sym::{Ctx, Limits};
        let mut ctx = Ctx::new(Limits::default());
        let base = ctx.tm.sym("context", 32);
        let index = ctx.tm.sym("index", 32);
        let delta = ctx.tm.shl_c(index, 2);
        let start = ctx.tm.add_const(base, 36);
        let addr = ctx.tm.add(start, delta);
        let four = ctx.tm.konst(32, 4);
        let zero = ctx.tm.konst(32, 0);
        let max = ctx.tm.konst(32, 16);
        let nonzero = ctx.tm.ne(index, zero);
        let small = ctx.tm.ule(index, max);
        ctx.pc.extend([small, nonzero]);
        assert_eq!(super::enclose(&mut ctx, addr, base, four, 512), Some((40, 104)));
        ctx.pc.pop();
        assert_eq!(super::enclose(&mut ctx, addr, base, four, 512), Some((36, 104)));
        let wrap = ctx.tm.konst(32, 1 << 30);
        let wraps = ctx.tm.eq(index, wrap);
        ctx.pc.clear();
        ctx.pc.push(wraps);
        assert_eq!(super::enclose(&mut ctx, addr, base, four, 512), Some((36, 40)));
    }

    #[test]
    fn stores_across_the_public_mask_boundary() {
        // Include both words for an unaligned store across byte 256.
        let both = word_mask(255, 257).unwrap();
        let last = word_mask(511, 512).unwrap();
        assert_eq!(store_runs(both | last), [(252, 8), (508, 4)]);
        assert_eq!(word_mask(512, 512), Some(0));
        assert_eq!(word_mask(511, 513), None);
        assert!(u64::try_from(both).is_err());
    }

    #[test]
    fn private_output_sizes_require_all_callers() {
        let mut a = Need {
            memory: true,
            facts: Some(super::Facts {
                private_outputs: [(1, 32), (2, 84)].into(),
                ..super::Facts::default()
            }),
            ..Need::default()
        };
        let mut b = a.clone();
        b.facts.as_mut().unwrap().private_outputs = [(1, u32::MAX), (2, 60)].into();
        assert!(!a.covers(&b));
        assert!(!b.covers(&a));
        a.union(&b);
        assert_eq!(a.facts.as_ref().unwrap().private_outputs, [(1, 32), (2, 60)].into());
        assert!(a.covers(&b));
        b.facts.as_mut().unwrap().private_outputs.remove(&2);
        assert!(!a.covers(&b));
        a.union(&b);
        assert_eq!(a.facts.unwrap().private_outputs, [(1, 32)].into());
    }

    #[test]
    fn static_slots_require_all_callers() {
        let mut a = Need {
            memory: true,
            facts: Some(super::Facts {
                public_slots: [0x1000, 0x2000].into(),
                ..super::Facts::default()
            }),
            ..Need::default()
        };
        let mut b = a.clone();
        b.facts.as_mut().unwrap().public_slots.remove(&0x2000);
        assert!(!a.covers(&b));
        assert!(b.covers(&a));
        a.union(&b);
        assert_eq!(a, b);
        b.facts = None;
        assert!(!a.covers(&b));
        a.union(&b);
        assert_eq!(a, b);
    }

    #[test]
    fn fixed_places_require_public_words_at_every_call() {
        let mut first = Need {
            marks: vec![Mark {
                public_words: 0b11,
                ..Mark::default()
            }],
            places: [0x1000].into(),
            ..Need::default()
        };
        let mut second = first.clone();
        second.marks[0].public_words = 0b10;
        assert!(!first.covers(&second));
        assert!(second.covers(&first));
        first.union(&second);
        assert_eq!(first.marks[0].public_words, 0b10);
        assert!(first.covers(&second));
    }
}
