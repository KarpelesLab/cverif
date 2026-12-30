//! Bit-vector prover: bit-blasts [`crate::term`] terms into the CDCL solver and
//! decides validity of boolean terms under assumptions.

use crate::fp::FpOp;
use crate::fxhash::FxHashMap;
use crate::sat::{Lit, SatResult, Solver};
use crate::term::{Env, Node, T, Terms, mask};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub enum Verdict {
    /// The goal holds for every input satisfying the assumptions.
    Proved,
    /// A concrete input satisfying the assumptions and violating the goal.
    Refuted(Box<Env>),
    /// The solver ran out of budget.
    Unknown,
}

/// One floating-point application: an uninterpreted function of its operands.
struct FpApp {
    op: FpOp,
    a: Vec<Lit>,
    b: Vec<Lit>,
    /// Third operand of a fused multiply-add (empty otherwise).
    c: Vec<Lit>,
    val: Vec<Lit>,
}

/// Rounds of refinement of floating-point applications per query.
const FP_ROUNDS: usize = 48;
/// Candidate inputs evaluated per round in search of a real counterexample.
const FP_TRIES: usize = 96;

/// Eagerly compare the first few bytes in each snapshot. Building the
/// address comparison for every later pair can dominate a loop's memory.
const EAGER_BYTES: usize = 64;

struct LoadByte {
    addr: T,
    addr_bits: Vec<Lit>,
    val: Vec<Lit>,
}

/// A set of term ids for one walk over a cone at a time: a stamp per term instead of a hash
/// set (the walks of `try_candidates` and `focus_vars` visit up to hundreds of thousands of
/// terms per query).  `start` empties it in constant time.
#[derive(Default)]
struct Marks {
    stamp: Vec<u32>,
    epoch: u32,
}

impl Marks {
    /// An empty set, for term ids below `n`.
    fn start(&mut self, n: usize) {
        if self.stamp.len() < n {
            self.stamp.resize(n, 0);
        }
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            self.stamp.fill(0);
            self.epoch = 1;
        }
    }

    /// Add `t`; false if it was there already.
    #[inline]
    fn insert(&mut self, t: T) -> bool {
        let s = &mut self.stamp[t as usize];
        if *s == self.epoch {
            return false;
        }
        *s = self.epoch;
        true
    }
}

/// Where the bytes of read-only memory are (`Prover::rom`), for looking up one byte without
/// walking every entry: an image made of an object file has a section per function and per
/// constant, and candidates read memory a byte at a time.
#[derive(Default)]
struct RomIndex {
    /// (address, length) of each entry of the list the index was made for.
    sig: Vec<(u32, usize)>,
    /// Disjoint address ranges [start, end), in order, each with the position in the list of
    /// the first entry that holds all of it (where entries overlap, the first one is read).
    spans: Vec<(u64, u64, u32)>,
}

impl RomIndex {
    /// Recheck the public, mutable list before using its local index.
    /// The shared index is immutable.
    fn select<'a>(
        &'a mut self,
        local: &'a [(u32, Vec<u8>)],
        shared: Option<&'a SharedRom>,
    ) -> (&'a [(u32, Vec<u8>)], &'a RomIndex) {
        if let Some(r) = shared {
            (&r.regions, &r.index)
        } else {
            self.refresh(local);
            (local, self)
        }
    }

    /// Make the index describe `rom` (unless it already does).
    fn refresh(&mut self, rom: &[(u32, Vec<u8>)]) {
        if self.sig.len() == rom.len() && self.sig.iter().zip(rom).all(|(s, r)| s.0 == r.0 && s.1 == r.1.len()) {
            return;
        }
        self.sig.clear();
        self.sig.extend(rom.iter().map(|r| (r.0, r.1.len())));
        self.spans.clear();
        // A sweep over the ends of the entries: between two consecutive ends, the entries
        // that hold an address are the same for every address, and the first of them is read.
        let mut ends: Vec<(u64, bool, u32)> = Vec::with_capacity(2 * rom.len());
        for (i, (base, d)) in rom.iter().enumerate() {
            if !d.is_empty() {
                ends.push((*base as u64, true, i as u32));
                ends.push((*base as u64 + d.len() as u64, false, i as u32));
            }
        }
        ends.sort_unstable();
        let mut open: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
        for k in 0..ends.len() {
            let (at, starts, i) = ends[k];
            if starts {
                open.insert(i);
            } else {
                open.remove(&i);
            }
            let next = ends.get(k + 1).map_or(at, |e| e.0);
            if let Some(&first) = open.first()
                && next > at
            {
                match self.spans.last_mut() {
                    Some(last) if last.1 == at && last.2 == first => last.1 = next,
                    _ => self.spans.push((at, next, first)),
                }
            }
        }
    }

    /// The byte at `addr` of the first entry of `rom` that holds it: what walking the list
    /// finds.  `rom` must be the list of the last `refresh`.
    fn byte(&self, rom: &[(u32, Vec<u8>)], addr: u64) -> Option<u8> {
        let i = self.spans.partition_point(|s| s.0 <= addr);
        let &(_, end, at) = self.spans.get(i.checked_sub(1)?)?;
        if addr >= end {
            return None;
        }
        let (base, d) = &rom[at as usize];
        Some(d[(addr - *base as u64) as usize])
    }
}

/// A placement's immutable bytes and their lookup index. Every function
/// and every retry sees the same segments in the same order. The public
/// Prover::rom list remains available for independently constructed solvers.
pub(crate) struct SharedRom {
    regions: Vec<(u32, Vec<u8>)>,
    index: RomIndex,
}

impl SharedRom {
    pub(crate) fn new(regions: Vec<(u32, Vec<u8>)>) -> Self {
        let mut index = RomIndex::default();
        index.refresh(&regions);
        Self { regions, index }
    }
}

/// Solvers with fewer variables decide every query on all of them (see `focus_vars`).
const FOCUS_MIN_VARS: usize = 2_000;

fn no_focus() -> bool {
    static P: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *P.get_or_init(|| std::env::var_os("CVERIF_NO_FOCUS").is_some())
}

/// Is the environment variable set?  Read once (a lookup takes the environment's lock and
/// walks it, and some of these are asked at every query).
fn env_flag(cell: &std::sync::OnceLock<bool>, name: &str) -> bool {
    *cell.get_or_init(|| std::env::var_os(name).is_some())
}

static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static TRACE_ASSUME: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static NO_CANDIDATES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

fn no_ranges() -> bool {
    static P: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *P.get_or_init(|| std::env::var_os("CVERIF_NO_RANGES").is_some())
}

/// Upper bound on the size of the circuit one prover may hold (variables; twice as many
/// clauses).  The consistency constraints between memory loads grow with the square of their
/// number, and nothing else stops a pathological path from blasting gigabytes of them: the
/// work limit only counts terms and propagations.
const CIRCUIT_CAP: usize = 3_000_000;

/// How many times `Prover::prove` renews a solver that filled up, at most, over the life of
/// a prover (see `Prover::prove`).
const MAX_REFILLS: u32 = 32;

/// Questions a solver answers before it may be renewed when full (see `Prover::prove`).
const REFILL_MIN_QUESTIONS: u64 = 64;

/// Cores kept per goal (see `Prover::proved`).
const MAX_CORES: usize = 16;

/// The circuit of a sum (see `Prover::sum_base`): its bits, and the variables made for it.
type SumCircuit = (Vec<Lit>, Box<[u32]>);
/// The variables of a term's circuit, and the terms translated with it (see `Prover::circ`).
type Circuit = (Box<[u32]>, Box<[T]>);

pub struct Prover {
    /// The circuit outgrew `CIRCUIT_CAP`: what was built after that point is unconstrained, so
    /// every answer of this solver from now on is `Unknown` (the next question is asked of a
    /// fresh one, see `prove`).
    overflow: bool,
    /// A question is being decided (`prove` called from within `prove`): the solver is not
    /// renewed under it.
    asking: bool,
    /// Times a full solver was renewed by `prove` (carried over by `renew`; see `MAX_REFILLS`).
    refills: u32,
    /// `queries` when it was last so renewed.
    refilled_at: u64,
    sat: Solver,
    tt: Lit,
    bits: FxHashMap<T, Vec<Lit>>,
    and_cache: FxHashMap<(Lit, Lit), Lit>,
    xor_cache: FxHashMap<(Lit, Lit), Lit>,
    /// Literals true only if the two bits differ (see `eq_implies`), by pair of bits.
    ne_cache: FxHashMap<(Lit, Lit), Lit>,
    /// Circuits of sums without their constant, by term list in canonical sign (see `sum_base`).
    sum_cache: FxHashMap<Box<[(T, u64)]>, SumCircuit>,
    /// The circuit of each term translated (see `focus_vars`): the solver variables its
    /// translation made or reused, and the terms it translated on the way (the addresses of
    /// the bytes of a load).  Its own clauses are on these variables and the bits of its
    /// operands.  Variables made outside any translation (lemmas) are pinned in the solver.
    circ: FxHashMap<T, Circuit>,
    /// The circuits being recorded, innermost last.
    rec: Vec<(Vec<u32>, Vec<T>)>,
    /// Empty buffers for the next record (see `blast`).
    rec_spare: (Vec<u32>, Vec<T>),
    syms: Vec<(u32, Vec<Lit>)>,
    /// By memory snapshot; ordered, so that refinements are added in the same order on every run.
    loads: BTreeMap<u32, Vec<LoadByte>>,
    load_index: FxHashMap<(u32, T), usize>,
    /// Some load pairs need checking against a model (see `refine_loads`).
    deferred_loads: bool,
    fps: Vec<FpApp>,
    rng: u64,
    cache: FxHashMap<(Vec<T>, T), Verdict>,
    /// Goals the solver proved, each with the assumptions its proofs used (sorted; the
    /// solver's core, see `Solver::core`), at most `MAX_CORES` per goal.  A later question
    /// about the same goal whose assumptions include one of these sets is proved without
    /// the solver.
    ///
    /// Sound: the solver's clauses are the definitions of the circuits of terms (and lemmas
    /// true of every input: contents of read-only memory, floating-point refinements),
    /// satisfiable by every assignment of the inputs; an `Unsat` answer under the core and
    /// the negated goal says that no input satisfies the core without satisfying the goal.
    /// More assumptions only take inputs away.  (Terms are hash-consed and never change, so
    /// the same `T` is the same function of the inputs in both questions.) When certifying,
    /// keep a core only if the independent checker accepts the proof under those reduced
    /// assumptions and the negated goal (see `proof_core`).
    ///
    /// The questions a path asks about the same pair of accesses come back with more path
    /// facts each time (the source's read, then the binary's), and paths that share a
    /// prefix ask the same question with facts the proof does not use: MicroPython's
    /// `qstr_from_strn` asked the same disjointness questions about its pool's stores
    /// several times on most of its 78 paths.
    proved: FxHashMap<T, Vec<Vec<T>>>,
    /// The assumptions the last proof by the solver needed (sorted), where it said.
    last_core: Option<Vec<T>>,
    /// Assumptions as read by the range reasoning tried before the solver (see `ranges`).
    ranges: crate::ranges::Cache,
    /// Queries the range reasoning decided.
    pub range_hits: u64,
    /// Read-only memory of the image: (address, bytes).  Loads from these addresses are
    /// constrained to the actual contents by counterexample-guided refinement.
    pub rom: Vec<(u32, Vec<u8>)>,
    pub(crate) shared_rom: Option<std::sync::Arc<SharedRom>>,
    /// Conflict budget per query.
    pub budget: u64,
    /// Whether `budget` bounds the conflicts of all the solver calls of one question
    /// together, the rounds that refine a model on read-only memory or floating point
    /// included, rather than those of each call (see `Ctx::implied_briefly`).
    pub(crate) whole_budget: bool,
    pub queries: u64,
    pub sat_calls: u64,
    /// Candidate counterexamples: earlier models and a few fixed assignments.  A query that
    /// one of them refutes needs no solver call.
    cands: Vec<Candidate>,
    /// Queries answered by a candidate.
    pub cand_hits: u64,
    /// Questions proved from an earlier proof's core (see `proved`).
    pub core_hits: u64,
    probe_round: u32,
    probe_tries: u64,
    probe_hits: u64,
    /// A question with pinned inputs is being asked (see `pinned_hard_inputs`).
    pinning: bool,
    /// A question with the values its facts fix put in is being asked (see `fixed_by_facts`).
    fixing: bool,
    /// The remainder bits and the divisor-is-not-zero literal of each quotient translated
    /// (see `udiv_rem`, `quotient_times_divisor`).
    rems: FxHashMap<T, (Vec<Lit>, Lit)>,
    /// Skip the candidate shortcut (`CVERIF_NO_CANDIDATES`; for measurements).
    no_candidates: bool,
    checked: bool,
    /// Certification (see `Prover::certified`): the independent checker fed with the
    /// solver's proof, which every UNSAT answer must satisfy.
    checker: Option<Box<crate::certify::Checker>>,
    /// Certification statistics and the first failure.
    pub cert: CertStats,
    /// Limit on all propagations, those of provers used in this one's place included (see
    /// `absorb`).
    prop_limit: u64,
    /// Always 0: queries are no longer decided in scratch solvers (see `decide`).
    pub scratch_queries: u64,
    /// The effort of provers used for a while in this one's place (see `absorb`).
    extra_conflicts: u64,
    extra_props: u64,
    /// The terms visited by the walk in progress (see `Marks`).
    marks: Marks,
    /// Where the bytes of `rom` are (see `RomIndex`).
    rom_index: RomIndex,
    /// By solver variable: the input it is a bit of, as `index << 2 | kind` (kind `OWN_SYM`,
    /// an entry of `syms`; `OWN_LOAD`, of `load_refs`; `OWN_FP`, the result of an entry of
    /// `fps`), 0 for any other variable.  A focused solve's model is read, and refined, on
    /// the inputs of its own variables only (see `Cone`).
    owner: Vec<u32>,
    /// Each byte of `loads`: (snapshot, position in its list).
    load_refs: Vec<(u32, u32)>,
}

const OWN_SYM: u32 = 1;
const OWN_LOAD: u32 = 2;
const OWN_FP: u32 = 3;

/// The inputs of a focused solve (see `Prover::cone`), in the order a walk over all of them
/// meets them: positions in `syms`, (snapshot, position) in `loads`, positions in `fps`.
struct Cone {
    syms: Vec<u32>,
    loads: Vec<(u32, u32)>,
    fps: Vec<u32>,
}

/// What certification of UNSAT answers has done so far (see `Prover::certified`).
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct CertStats {
    /// UNSAT answers checked and accepted.
    pub checked: u64,
    /// Proof steps checked.
    pub steps: u64,
    /// Time spent checking.
    pub time: std::time::Duration,
    /// The first rejected UNSAT answer: why the checker refused it.
    pub failure: Option<String>,
}

impl CertStats {
    /// One line for the report.
    pub fn summary(&self) -> String {
        let mut s = format!(
            "certified:       {} UNSAT answers checked ({} proof steps) in {} ms",
            self.checked,
            self.steps,
            self.time.as_millis()
        );
        if let Some(why) = &self.failure {
            s.push_str(&format!("; FAILED: {why}"));
        }
        s
    }

    pub fn add(&mut self, o: &CertStats) {
        self.checked += o.checked;
        self.steps += o.steps;
        self.time += o.time;
        if self.failure.is_none() {
            self.failure = o.failure.clone();
        }
    }
}

/// An assignment to try against new queries, with the values it gives to terms seen so far.
struct Candidate {
    env: Env,
    memo: FxHashMap<T, u64>,
    /// Fixed assignments invent values for symbols on demand; models default to zero.
    seed: Option<u32>,
}

/// Number of fixed candidate assignments.
const SEEDS: u32 = 8;
/// Models kept as candidates.
const MAX_MODELS: usize = 12;
/// Terms evaluated (about) in changing one symbol of a candidate at a time (see
/// `try_candidates`).
const NEAR_EFFORT: usize = 1_000_000;

/// Values tried for a symbol of `w` bits in changing a candidate (see `try_candidates`):
/// 0, 1, 2, 3, -1, then, from small to large, values spread over every binade and each
/// with its low bit set too, positive and negative (as signed numbers): a fact or question
/// about a product is mostly about its size (`x * x * x` fits in a word and `x * x * x * x`
/// does not), true of a band of values that a quarter of a binade's resolution meets.
fn sample_values(w: u8) -> &'static [u64] {
    static ALL: std::sync::OnceLock<Vec<Vec<u64>>> = std::sync::OnceLock::new();
    let all = ALL.get_or_init(|| {
        (0..=64u8)
            .map(|w| {
                let m = mask(w);
                let mut out: Vec<u64> = Vec::new();
                let mut seen = std::collections::BTreeSet::new();
                let mut push = |v: u64| {
                    if seen.insert(v & m) {
                        out.push(v & m);
                    }
                };
                for v in [0, 1, 2, 3, m] {
                    push(v);
                }
                for k in 2..w as u32 {
                    for j in 0..4u64 {
                        let b = (1u64 << k) | (j << (k - 2));
                        for v in [b, b | 1, b.wrapping_neg(), b.wrapping_neg() | 1] {
                            push(v);
                        }
                    }
                }
                out
            })
            .collect()
    });
    &all[w.min(64) as usize]
}
/// Conflicts allowed to a question with the inputs of the path's products pinned (see
/// `pinned_hard_inputs`).
const PIN_CONFLICTS: u64 = 100;
/// Conflicts allowed to a question with the values its facts fix put in (see
/// `fixed_by_facts`).
const FIX_CONFLICTS: u64 = 200;
/// Candidates whose values are tried as pins (see `pinned_hard_inputs`).
const PIN_CANDIDATES: usize = 3;

/// The value fixed assignment `seed` gives to symbol `id` of width `w`.
fn seed_value(seed: u32, id: u32, w: u8) -> u64 {
    let mut x = (seed as u64) << 32 | id as u64;
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    let v = match seed % 8 {
        0 if seed == 0 => 0,
        0 => x & 0x3,
        1 => x & 0xf,
        2 => x & 0xff,
        3 => x,
        4 => (x & 0x7).wrapping_neg(),
        5 => 1u64 << (x % w.max(1) as u64),
        6 => x & 0xffff,
        _ => x.rotate_left(17),
    };
    v & crate::term::mask(w)
}

impl Default for Prover {
    fn default() -> Self {
        Self::new()
    }
}

impl Prover {
    /// A new prover.  With `CVERIF_CHECK_SAT` set in the environment its solver
    /// double-checks every answer (see `Solver::enable_checking`); with `CVERIF_CERTIFY`
    /// its UNSAT answers are certified (see `configured`).
    pub fn new() -> Prover {
        Self::build(
            std::env::var_os("CVERIF_CHECK_SAT").is_some(),
            crate::verify::certify_by_default(),
        )
    }

    /// A prover whose solver double-checks every answer.
    pub fn new_checked() -> Prover {
        Self::build(true, false)
    }

    /// A prover configured by the verifier's options: `checked` as for `new_checked`, and
    /// with `certify` every UNSAT answer of the solver is certified: the solver logs a
    /// clausal proof and the independent checker of [`crate::certify`] must accept it.  An
    /// answer it rejects becomes `Unknown`, and `cert.failure` says why.
    pub fn configured(checked: bool, certify: bool) -> Prover {
        Self::build(checked || std::env::var_os("CVERIF_CHECK_SAT").is_some(), certify)
    }

    fn build(checked: bool, certify: bool) -> Prover {
        Self::build_on(Solver::new(), checked, certify)
    }

    fn build_on(mut sat: Solver, checked: bool, certify: bool) -> Prover {
        if checked {
            sat.enable_checking();
        }
        if certify {
            sat.enable_proof();
        }
        let v = sat.new_var();
        let tt = Lit::new(v, false);
        sat.add_clause(&[tt]);
        sat.pin(v);
        Prover {
            overflow: false,
            asking: false,
            refills: 0,
            refilled_at: 0,
            sat,
            tt,
            bits: FxHashMap::default(),
            and_cache: FxHashMap::default(),
            xor_cache: FxHashMap::default(),
            ne_cache: FxHashMap::default(),
            sum_cache: FxHashMap::default(),
            circ: FxHashMap::default(),
            rec: Vec::new(),
            rec_spare: Default::default(),
            syms: Vec::new(),
            loads: BTreeMap::new(),
            load_index: FxHashMap::default(),
            deferred_loads: false,
            fps: Vec::new(),
            rng: 0x9e37_79b9_7f4a_7c15,
            cache: FxHashMap::default(),
            proved: FxHashMap::default(),
            last_core: None,
            ranges: Default::default(),
            range_hits: 0,
            rom: Vec::new(),
            shared_rom: None,
            budget: 100_000,
            whole_budget: false,
            queries: 0,
            cands: (0..SEEDS)
                .map(|k| Candidate {
                    env: Env::default(),
                    memo: FxHashMap::default(),
                    seed: Some(k),
                })
                .collect(),
            cand_hits: 0,
            core_hits: 0,
            probe_round: 0,
            probe_tries: 0,
            probe_hits: 0,
            pinning: false,
            fixing: false,
            rems: FxHashMap::default(),
            no_candidates: env_flag(&NO_CANDIDATES, "CVERIF_NO_CANDIDATES"),
            checked,
            checker: certify.then(Default::default),
            cert: CertStats::default(),
            prop_limit: u64::MAX,
            scratch_queries: 0,
            extra_conflicts: 0,
            extra_props: 0,
            sat_calls: 0,
            marks: Marks::default(),
            rom_index: RomIndex::default(),
            owner: Vec::new(),
            load_refs: Vec::new(),
        }
    }

    /// Record that the variables of `bits` are bits of input `index` of `kind` (see `owner`).
    fn own(&mut self, bits: &[Lit], kind: u32, index: usize) {
        let tag = u32::try_from(index)
            .ok()
            .and_then(|i| i.checked_mul(4))
            .expect("input index fits")
            | kind;
        for l in bits {
            let v = l.var() as usize;
            if self.owner.len() <= v {
                self.owner.resize(v + 1, 0);
            }
            self.owner[v] = tag;
        }
    }

    /// The inputs (symbols, load bytes, floating-point results) with a bit among `vars`.
    ///
    /// A focused solve assigns only `vars`, the pinned variables and what is fixed at level 0
    /// (`Solver::solve_focused`), and its model is checked by evaluating the query (`genuine`),
    /// which reads only the inputs of the query's terms: their bits are variables of the
    /// circuits of those terms, so among `vars`.  Reading the model, and refining it (read-only
    /// memory, floating point), on these inputs alone costs what the query's cone costs, where
    /// a walk over every input of the solver cost what everything blasted in the function so
    /// far costs, for each query (issue #70).
    fn cone(&self, vars: &[u32]) -> Cone {
        let (mut syms, mut loads, mut fps) = (Vec::new(), Vec::new(), Vec::new());
        for &v in vars {
            let tag = self.owner.get(v as usize).copied().unwrap_or(0);
            let i = tag >> 2;
            match tag & 3 {
                OWN_SYM => syms.push(i),
                OWN_LOAD => loads.push(self.load_refs[i as usize]),
                OWN_FP => fps.push(i),
                _ => {}
            }
        }
        for l in [&mut syms, &mut fps] {
            l.sort_unstable();
            l.dedup();
        }
        loads.sort_unstable();
        loads.dedup();
        Cone { syms, loads, fps }
    }

    // ----- gates ----------------------------------------------------------

    fn fresh(&mut self) -> Lit {
        let v = self.sat.new_var();
        self.touch(v);
        Lit::new(v, false)
    }

    /// The circuit being translated uses variable `v` (see `circ`).
    fn touch(&mut self, v: u32) {
        match self.rec.last_mut() {
            Some(r) => r.0.push(v),
            None => self.sat.pin(v),
        }
    }

    fn konst(&self, b: bool) -> Lit {
        if b { self.tt } else { !self.tt }
    }

    fn and(&mut self, a: Lit, b: Lit) -> Lit {
        let (tt, ff) = (self.tt, !self.tt);
        if a == ff || b == ff || a == !b {
            return ff;
        }
        if a == tt || a == b {
            return b;
        }
        if b == tt {
            return a;
        }
        let key = if a < b { (a, b) } else { (b, a) };
        if let Some(&o) = self.and_cache.get(&key) {
            self.touch(o.var());
            return o;
        }
        let o = self.fresh();
        self.sat.add_clause(&[!o, a]);
        self.sat.add_clause(&[!o, b]);
        self.sat.add_clause(&[o, !a, !b]);
        self.and_cache.insert(key, o);
        o
    }

    fn or(&mut self, a: Lit, b: Lit) -> Lit {
        !self.and(!a, !b)
    }

    fn xor(&mut self, a: Lit, b: Lit) -> Lit {
        let (tt, ff) = (self.tt, !self.tt);
        if a == ff {
            return b;
        }
        if b == ff {
            return a;
        }
        if a == tt {
            return !b;
        }
        if b == tt {
            return !a;
        }
        if a == b {
            return ff;
        }
        if a == !b {
            return tt;
        }
        let neg = a.is_neg() ^ b.is_neg();
        let (pa, pb) = (Lit::new(a.var(), false), Lit::new(b.var(), false));
        let key = if pa < pb { (pa, pb) } else { (pb, pa) };
        let o = match self.xor_cache.get(&key) {
            Some(&o) => {
                self.touch(o.var());
                o
            }
            None => {
                let o = self.fresh();
                self.sat.add_clause(&[!o, pa, pb]);
                self.sat.add_clause(&[!o, !pa, !pb]);
                self.sat.add_clause(&[o, !pa, pb]);
                self.sat.add_clause(&[o, pa, !pb]);
                self.xor_cache.insert(key, o);
                o
            }
        };
        if neg { !o } else { o }
    }

    fn mux(&mut self, c: Lit, a: Lit, b: Lit) -> Lit {
        let (tt, ff) = (self.tt, !self.tt);
        if c == tt || a == b {
            return a;
        }
        if c == ff {
            return b;
        }
        if a == tt && b == ff {
            return c;
        }
        if a == ff && b == tt {
            return !c;
        }
        if a == tt {
            return self.or(c, b);
        }
        if a == ff {
            return self.and(!c, b);
        }
        if b == tt {
            return self.or(!c, a);
        }
        if b == ff {
            return self.and(c, a);
        }
        let o = self.fresh();
        self.sat.add_clause(&[!c, !a, o]);
        self.sat.add_clause(&[!c, a, !o]);
        self.sat.add_clause(&[c, !b, o]);
        self.sat.add_clause(&[c, b, !o]);
        self.sat.add_clause(&[!a, !b, o]);
        self.sat.add_clause(&[a, b, !o]);
        o
    }

    fn adder(&mut self, x: &[Lit], y: &[Lit], mut carry: Lit) -> (Vec<Lit>, Lit) {
        let mut out = Vec::with_capacity(x.len());
        for (&a, &b) in x.iter().zip(y) {
            let axb = self.xor(a, b);
            out.push(self.xor(axb, carry));
            let t1 = self.and(a, b);
            let t2 = self.and(axb, carry);
            carry = self.or(t1, t2);
        }
        (out, carry)
    }

    fn add(&mut self, x: &[Lit], y: &[Lit]) -> Vec<Lit> {
        let ff = !self.tt;
        self.adder(x, y, ff).0
    }

    fn sub(&mut self, x: &[Lit], y: &[Lit]) -> Vec<Lit> {
        let ny: Vec<Lit> = y.iter().map(|&l| !l).collect();
        let tt = self.tt;
        self.adder(x, &ny, tt).0
    }

    fn negate(&mut self, x: &[Lit]) -> Vec<Lit> {
        let zero = vec![!self.tt; x.len()];
        self.sub(&zero, x)
    }

    /// x <u y
    fn ult(&mut self, x: &[Lit], y: &[Lit]) -> Lit {
        let ny: Vec<Lit> = y.iter().map(|&l| !l).collect();
        let tt = self.tt;
        // x - y borrows iff no carry out of x + ~y + 1.
        !self.adder(x, &ny, tt).1
    }

    /// A literal that `x == y` forces true (and that is free otherwise), or None if they can
    /// never be equal (see `load_byte`).  Each `d` below is true only if its two bits differ
    /// (an exclusive or already built is that and more); the clause `s | d0 | d1 | ...` then
    /// forces `s` when no bit differs.
    fn eq_implies(&mut self, x: &[Lit], y: &[Lit]) -> Option<Lit> {
        let (tt, ff) = (self.tt, !self.tt);
        let mut diffs: Vec<Lit> = Vec::with_capacity(x.len() + 1);
        for (&a, &b) in x.iter().zip(y) {
            if a == b {
                continue;
            }
            if a == !b {
                return None;
            }
            // d: true only if a != b.
            let d = if a == tt {
                !b
            } else if a == ff {
                b
            } else if b == tt {
                !a
            } else if b == ff {
                a
            } else {
                let key = if a < b { (a, b) } else { (b, a) };
                let (pa, pb) = (Lit::new(a.var(), false), Lit::new(b.var(), false));
                let pkey = if pa < pb { (pa, pb) } else { (pb, pa) };
                if let Some(&o) = self.xor_cache.get(&pkey) {
                    self.touch(o.var());
                    if a.is_neg() ^ b.is_neg() { !o } else { o }
                } else if let Some(&o) = self.ne_cache.get(&key) {
                    self.touch(o.var());
                    o
                } else {
                    let o = self.fresh();
                    self.sat.add_clause(&[!o, a, b]);
                    self.sat.add_clause(&[!o, !a, !b]);
                    self.ne_cache.insert(key, o);
                    o
                }
            };
            diffs.push(d);
        }
        if diffs.is_empty() {
            return Some(tt);
        }
        let s = self.fresh();
        diffs.push(s);
        self.sat.add_clause(&diffs);
        Some(s)
    }

    fn eq(&mut self, x: &[Lit], y: &[Lit]) -> Lit {
        let mut acc = self.tt;
        for (&a, &b) in x.iter().zip(y) {
            let d = self.xor(a, b);
            acc = self.and(acc, !d);
        }
        acc
    }

    fn mux_vec(&mut self, c: Lit, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        a.iter().zip(b).map(|(&x, &y)| self.mux(c, x, y)).collect()
    }

    fn mul(&mut self, x: &[Lit], y: &[Lit]) -> Vec<Lit> {
        let w = x.len();
        let ff = !self.tt;
        // Fix the roles of the operands by their significant bits only, so that the low
        // half of a widening multiply shares its gates with the narrow product of the
        // same operands, whichever way round the two terms happen to be.
        let sig = |v: &[Lit]| {
            let n = v.iter().rposition(|&l| l != ff).map_or(0, |p| p + 1);
            v[..n].to_vec()
        };
        let (x, y) = if sig(y) > sig(x) { (y, x) } else { (x, y) };
        let mut acc = vec![ff; w];
        for i in 0..w {
            if y[i] == ff {
                continue;
            }
            let mut row = vec![ff; w];
            for j in i..w {
                row[j] = self.and(x[j - i], y[i]);
            }
            acc = self.add(&acc, &row);
        }
        acc
    }

    fn mul_const(&mut self, x: &[Lit], c: u64) -> Vec<Lit> {
        let w = x.len();
        let ff = !self.tt;
        let m = mask(w as u8);
        let c = c & m;
        let nc = c.wrapping_neg() & m;
        let (c, negate) = if nc.count_ones() < c.count_ones() {
            (nc, true)
        } else {
            (c, false)
        };
        let mut acc = vec![ff; w];
        for i in 0..w {
            if c >> i & 1 == 1 {
                let mut row = vec![ff; w];
                row[i..w].copy_from_slice(&x[..w - i]);
                acc = self.add(&acc, &row);
            }
        }
        if negate { self.negate(&acc) } else { acc }
    }

    fn any(&mut self, x: &[Lit]) -> Lit {
        let mut acc = !self.tt;
        for &l in x {
            acc = self.or(acc, l);
        }
        acc
    }

    /// Leading zero count on a power-of-two block, using just enough
    /// bits for the inclusive range 0..=len. The top bit says all zero.
    /// A tree shares the two word counts with 64-bit normalization and
    /// avoids a carry chain for every bit of the input.
    fn clz_block(&mut self, x: &[Lit]) -> Vec<Lit> {
        debug_assert!(x.len().is_power_of_two());
        if x.len() == 1 {
            return vec![!x[0]];
        }
        let (lo, hi) = x.split_at(x.len() / 2);
        let mut upper = self.clz_block(hi);
        let mut lower = self.clz_block(lo);
        let hi_zero = upper.pop().unwrap();
        let lo_zero = lower.pop().unwrap();
        // If the upper half is zero, the count is half the width plus
        // the lower count. This carries exactly when both halves are zero.
        let mut count = self.mux_vec(hi_zero, &lower, &upper);
        count.push(self.and(hi_zero, !lo_zero));
        count.push(self.and(hi_zero, lo_zero));
        count
    }

    /// Shift by a variable amount.  `kind`: 0 = shl, 1 = lshr, 2 = ashr.
    fn shift(&mut self, x: &[Lit], amt: &[Lit], kind: u8) -> Vec<Lit> {
        let w = x.len();
        let fill = if kind == 2 { x[w - 1] } else { !self.tt };
        let stages = usize::BITS as usize - (w - 1).leading_zeros() as usize;
        let mut cur = x.to_vec();
        for (s, &a) in amt.iter().enumerate().take(stages) {
            let d = 1usize << s;
            let mut next = Vec::with_capacity(w);
            for i in 0..w {
                let shifted = if kind == 0 {
                    if i >= d { cur[i - d] } else { fill }
                } else if i + d < w {
                    cur[i + d]
                } else {
                    fill
                };
                next.push(self.mux(a, shifted, cur[i]));
            }
            cur = next;
        }
        // Amounts >= w (for non power-of-two widths this also needs the in-range check).
        let mut over = self.any(&amt[stages.min(amt.len())..]);
        if !w.is_power_of_two() {
            let wbits: Vec<Lit> = (0..amt.len())
                .map(|i| self.konst(i < 64 && (w as u64) >> i & 1 == 1))
                .collect();
            let lt = self.ult(amt, &wbits);
            over = self.or(over, !lt);
        }
        let fillv = vec![fill; w];
        self.mux_vec(over, &fillv, &cur)
    }

    /// Unsigned division with q = 0 when the divisor is zero.
    fn udiv(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        self.udiv_rem(a, b).0
    }

    /// Unsigned division: the quotient (0 when the divisor is zero), the remainder (when it
    /// is not) and the literal "the divisor is not zero".  By a variable divisor, the
    /// restoring division circuit: every output is a function of the inputs that
    /// propagation computes once they are known (a model of facts about quotients is
    /// evaluated, not searched for), unlike `q * b + r == a, r < b` with q and r free, where
    /// `q * b` is a full multiplier.  By a constant, that equation (see below).
    ///
    /// Exact: with `b != 0`, step i (from the top bit down) holds `rem = floor(a / 2^(i+1))
    /// mod b`, less than b; `s = 2 rem + a_i` (w + 1 bits, no overflow) is
    /// `floor(a / 2^i) mod b` plus, if `s >= b`, one b (`s < 2b`), so quotient bit i is
    /// `s >= b` and the next `rem` is `s - b` or `s`, again less than b (w bits).  After step 0,
    /// `rem = a mod b` and the bits are `floor(a / b)`.  With b = 0 every step subtracts
    /// nothing; the quotient is then forced to 0 and the remainder is not used.
    fn udiv_rem(&mut self, a: &[Lit], b: &[Lit]) -> (Vec<Lit>, Vec<Lit>, Lit) {
        let w = a.len();
        let ff = !self.tt;
        let nz = self.any(b);
        if b.iter().all(|&l| l == ff || l == self.tt) {
            // A constant divisor: `q * b + r == a, r < b` is a few rows of additions, and
            // the quotient and remainder free variables the equation determines.
            let q: Vec<Lit> = (0..w).map(|_| self.fresh()).collect();
            let r: Vec<Lit> = (0..w).map(|_| self.fresh()).collect();
            let ext = |v: &[Lit]| {
                let mut e = v.to_vec();
                e.resize(2 * w, ff);
                e
            };
            let (q2, b2, r2, a2) = (ext(&q), ext(b), ext(&r), ext(a));
            let prod = self.mul(&q2, &b2);
            let sum = self.add(&prod, &r2);
            for i in 0..2 * w {
                let d = self.xor(sum[i], a2[i]);
                self.sat.add_clause(&[!nz, !d]);
            }
            let lt = self.ult(&r, b);
            self.sat.add_clause(&[!nz, lt]);
            for &l in &q {
                self.sat.add_clause(&[nz, !l]);
            }
            return (q, r, nz);
        }
        let mut q = vec![ff; w];
        let mut rem = vec![ff; w];
        let mut bx = b.to_vec();
        bx.push(ff);
        for i in (0..w).rev() {
            let mut s = Vec::with_capacity(w + 1);
            s.push(a[i]);
            s.extend_from_slice(&rem);
            let nb: Vec<Lit> = bx.iter().map(|&l| !l).collect();
            let tt = self.tt;
            let (d, carry) = self.adder(&s, &nb, tt);
            // s - b borrows iff no carry out of s + ~b + 1.
            let ge = carry;
            q[i] = ge;
            rem = (0..w).map(|j| self.mux(ge, d[j], s[j])).collect();
        }
        let q = q.into_iter().map(|l| self.and(nz, l)).collect();
        // What the circuit implies but propagation does not see: the remainder is below the
        // divisor (true of the circuit's outputs, so a redundant clause).
        let lt = self.ult(&rem, b);
        self.sat.add_clause(&[!nz, lt]);
        (q, rem, nz)
    }

    fn sdiv(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
        let w = a.len();
        let (sa, sb) = (a[w - 1], b[w - 1]);
        let na = self.negate(a);
        let nb = self.negate(b);
        let ua = self.mux_vec(sa, &na, a);
        let ub = self.mux_vec(sb, &nb, b);
        let q = self.udiv(&ua, &ub);
        let nq = self.negate(&q);
        let neg = self.xor(sa, sb);
        self.mux_vec(neg, &nq, &q)
    }

    // ----- sums ----------------------------------------------------------------
    //
    // Addresses are sums, and what is asked about them is mostly where one lies relative to
    // another: `(p - q + 8) <u 4`, `(q - p - 4) <u 8`, `(p - q) == 16`.  Each of these sums is a
    // different term, and an adder chain of its own tells the solver nothing about how they
    // relate short of a search.  They are all `±B + k` for one `B = p - q`, so `B` is built
    // once, and a comparison of `±B + k` with a constant is stated as what it is: `B` lies in
    // an interval (modulo 2^w) with constant ends.

    /// The circuit of `sum(c * t)` in canonical sign: the bits, and whether they are those
    /// of the negated sum.  The terms must have been translated.
    fn sum_base(&mut self, ts: &[(T, u64)], w: usize) -> (Vec<Lit>, bool) {
        let m = mask(w as u8);
        // The sign in which the first coefficient is the cheaper multiplier (-x rather than
        // 0xffffffff * x, but 0x80000001 * x rather than -0x7fffffff * x).
        let neg = ts.first().is_some_and(|&(_, c)| {
            let (c, n) = (c & m, c.wrapping_neg() & m);
            (n.count_ones(), n) < (c.count_ones(), c)
        });
        let key: Box<[(T, u64)]> = if neg {
            ts.iter().map(|&(t, c)| (t, c.wrapping_neg() & m)).collect()
        } else {
            ts.iter().map(|&(t, c)| (t, c & m)).collect()
        };
        if let Some((b, vars)) = self.sum_cache.get(&key) {
            let (b, vars) = (b.clone(), vars.clone());
            for v in vars {
                self.touch(v);
            }
            return (b, neg);
        }
        let start = self.rec.last().map_or(0, |r| r.0.len());
        let mut acc = vec![!self.tt; w];
        for &(x, c) in key.iter() {
            let xb = self.bits[&x].clone();
            if c == m {
                acc = self.sub(&acc, &xb);
            } else {
                let p = self.mul_const(&xb, c);
                acc = self.add(&acc, &p);
            }
        }
        let vars = self.rec.last().map_or(Box::default(), |r| r.0[start..].into());
        self.sum_cache.insert(key, (acc.clone(), vars));
        (acc, neg)
    }

    /// `x <u c` for a constant `c`.
    fn ult_const(&mut self, x: &[Lit], c: u64) -> Lit {
        let mut acc = !self.tt;
        for (i, &b) in x.iter().enumerate() {
            acc = if c >> i & 1 == 1 {
                self.or(!b, acc)
            } else {
                self.and(!b, acc)
            };
        }
        acc
    }

    /// Is the value of the sum `t` among the `len` values from `first` on (modulo 2^w)?
    /// `0 < len < 2^w`.
    fn sum_within(&mut self, tm: &Terms, t: T, first: u64, len: u64) -> Lit {
        let Node::Sum(ts, k) = tm.node(t) else {
            unreachable!("a sum")
        };
        let (ts, k) = (ts.clone(), *k);
        let w = tm.width(t) as usize;
        let m = mask(w as u8);
        let (b, neg) = self.sum_base(&ts, w);
        // t = B + k, or t = -B + k.
        let lo = if neg {
            k.wrapping_sub(first).wrapping_sub(len).wrapping_add(1) & m
        } else {
            first.wrapping_sub(k) & m
        };
        let hi = lo.wrapping_add(len) & m;
        if lo == 0 {
            self.ult_const(&b, hi)
        } else if hi == 0 {
            !self.ult_const(&b, lo)
        } else {
            let below = self.ult_const(&b, lo);
            let under = self.ult_const(&b, hi);
            if lo < hi {
                self.and(!below, under)
            } else {
                self.or(!below, under)
            }
        }
    }

    /// A comparison of a sum with a constant on its right (where the constructors put it),
    /// as the interval the sum's base lies in.
    fn sum_atom(&mut self, tm: &Terms, t: T) -> Option<Lit> {
        let w = match tm.node(t) {
            Node::Eq(a, _) | Node::Ult(a, _) | Node::Slt(a, _) => tm.width(*a),
            _ => return None,
        };
        let top = 1u64 << (w - 1);
        let sum = |x: T| matches!(tm.node(x), Node::Sum(..));
        let ff = !self.tt;
        Some(match *tm.node(t) {
            Node::Eq(a, b) => {
                let c = tm.as_const(b).filter(|_| sum(a))?;
                let Node::Sum(ts, k) = tm.node(a) else {
                    unreachable!("a sum")
                };
                let (ts, k) = (ts.clone(), *k);
                let (base, neg) = self.sum_base(&ts, w as usize);
                // B + k == c, or -B + k == c (which the constructors do not leave: they give
                // the sum of an equality a positive leading coefficient).
                let v = if neg { k.wrapping_sub(c) } else { c.wrapping_sub(k) };
                let vb: Vec<Lit> = (0..w).map(|i| self.konst(v >> i & 1 == 1)).collect();
                self.eq(&base, &vb)
            }
            Node::Ult(a, b) => match tm.as_const(b).filter(|_| sum(a))? {
                0 => ff,
                c => self.sum_within(tm, a, 0, c),
            },
            // Signed order is unsigned order with the sign bit flipped.
            Node::Slt(a, b) => match tm.as_const(b).filter(|_| sum(a))? ^ top {
                0 => ff,
                c => self.sum_within(tm, a, top, c),
            },
            _ => return None,
        })
    }

    /// The terms whose circuits that of `t` is made from.
    fn deps(tm: &Terms, t: T) -> Vec<T> {
        let mut out = Vec::new();
        Self::push_deps(tm, t, &mut out);
        out
    }

    /// Append `deps(tm, t)` to `out`.
    fn push_deps(tm: &Terms, t: T, out: &mut Vec<T>) {
        if let Node::Eq(a, b) | Node::Ult(a, b) | Node::Slt(a, b) = *tm.node(t)
            && tm.as_const(b).is_some()
            && let Node::Sum(ts, _) = tm.node(a)
        {
            out.extend(ts.iter().map(|x| x.0));
            return;
        }
        Self::push_children(tm.node(t), out)
    }

    // ----- term translation -------------------------------------------------

    pub fn children_of(n: &Node) -> Vec<T> {
        let mut out = Vec::new();
        Self::push_children(n, &mut out);
        out
    }

    /// Append the operands of `n` to `out`, in the order of [`Prover::children_of`] (without
    /// allocating a vector of them).
    pub(crate) fn push_children(n: &Node, out: &mut Vec<T>) {
        match n {
            Node::Const(_) | Node::Sym(_) => {}
            Node::Sum(ts, _) => out.extend(ts.iter().map(|x| x.0)),
            Node::Mul(a, b)
            | Node::UDiv(a, b)
            | Node::SDiv(a, b)
            | Node::And(a, b)
            | Node::Or(a, b)
            | Node::Xor(a, b)
            | Node::Shl(a, b)
            | Node::LShr(a, b)
            | Node::AShr(a, b)
            | Node::Eq(a, b)
            | Node::Ult(a, b)
            | Node::Slt(a, b)
            | Node::Concat(a, b) => out.extend([*a, *b]),
            Node::Fp(op, a, b) => {
                out.push(*a);
                if op.is_binary() {
                    out.push(*b);
                }
            }
            Node::Ite(c, a, b) | Node::Fma(c, a, b) => out.extend([*c, *a, *b]),
            Node::Not(a) | Node::Extract(a, _) | Node::ZExt(a) | Node::SExt(a) | Node::Load(_, a) | Node::Clz(a) => {
                out.push(*a)
            }
        }
    }

    pub fn blast(&mut self, tm: &mut Terms, root: T) -> Vec<Lit> {
        self.blast_lit(tm, root);
        self.bits[&root].clone()
    }

    /// `blast(tm, root)[0]`, without copying the bits out.
    fn blast_lit(&mut self, tm: &mut Terms, root: T) -> Lit {
        if !self.bits.contains_key(&root) {
            self.blast_new(tm, root);
        }
        if let Some(r) = self.rec.last_mut() {
            r.1.push(root);
        }
        self.bits[&root][0]
    }

    /// The translation of `blast` for a term not translated yet.
    fn blast_new(&mut self, tm: &mut Terms, root: T) {
        let mut stack = vec![root];
        let mut missing = Vec::new();
        while let Some(&t) = stack.last() {
            crate::mem::look();
            if self.bits.contains_key(&t) {
                stack.pop();
                continue;
            }
            Self::push_deps(tm, t, &mut missing);
            missing.retain(|k| !self.bits.contains_key(k));
            if !missing.is_empty() {
                stack.append(&mut missing);
                continue;
            }
            if self.sat.num_vars() as usize > CIRCUIT_CAP || self.sat.num_clauses() > 2 * CIRCUIT_CAP {
                self.overflow = true;
            }
            // (The record is made in buffers kept from one term to the next, and copied out
            // at its exact size: it grows a variable at a time.)
            let (vars, terms) = std::mem::take(&mut self.rec_spare);
            self.rec.push((vars, terms));
            let b = if self.overflow {
                (0..tm.width(t)).map(|_| self.fresh()).collect()
            } else {
                self.blast_node(tm, t)
            };
            let (mut vars, mut terms) = self.rec.pop().expect("pushed");
            self.circ.insert(t, (vars.as_slice().into(), terms.as_slice().into()));
            vars.clear();
            terms.clear();
            self.rec_spare = (vars, terms);
            assert!(
                b.len() == tm.width(t) as usize,
                "ill-formed term: {} has {} bits but is encoded in {}",
                tm.show(t),
                tm.width(t),
                b.len()
            );
            self.bits.insert(t, b);
            stack.pop();
        }
    }

    fn load_byte(&mut self, tm: &mut Terms, mem: u32, addr: T) -> Vec<Lit> {
        if let Some(&i) = self.load_index.get(&(mem, addr)) {
            let val = self.loads[&mem][i].val.clone();
            for l in &val {
                self.touch(l.var());
            }
            if let Some(r) = self.rec.last_mut() {
                r.1.push(addr);
            }
            return val;
        }
        let addr_bits = self.blast(tm, addr);
        let val: Vec<Lit> = (0..8).map(|_| self.fresh()).collect();
        let byte = LoadByte {
            addr,
            addr_bits,
            val: val.clone(),
        };
        let mut list = self.loads.remove(&mem).unwrap_or_default();
        if list.len() >= EAGER_BYTES {
            // Omitting these implications relaxes the question. An UNSAT
            // answer still proves it. Check SAT answers before using them.
            self.deferred_loads = true;
        } else {
            for other in &list {
                if byte.addr_bits.len() == other.addr_bits.len()
                    && tm.const_diff(addr, other.addr).is_some_and(|d| d != 0)
                {
                    continue;
                }
                self.consistent_bytes(&byte, other);
                if self.overflow {
                    break;
                }
            }
        }
        self.own(&val, OWN_LOAD, self.load_refs.len());
        self.load_refs.push((mem, list.len() as u32));
        list.push(byte);
        self.load_index.insert((mem, addr), list.len() - 1);
        self.loads.insert(mem, list);
        val
    }

    /// Two loads in the same snapshot must agree whenever their
    /// addresses agree. The model that suggested this pair contributes
    /// no assumptions. Emit the implication for every possible address.
    fn consistent_bytes(&mut self, a: &LoadByte, b: &LoadByte) {
        if self.sat.num_vars() as usize > CIRCUIT_CAP || self.sat.num_clauses() > 2 * CIRCUIT_CAP {
            self.overflow = true;
            return;
        }
        // Addresses of different widths compare zero-extended. Equal
        // addresses force `same` true. Where they differ it can be false,
        // letting the bytes take independent values.
        let same = if a.addr_bits.len() == b.addr_bits.len() {
            self.eq_implies(&a.addr_bits, &b.addr_bits)
        } else {
            let n = a.addr_bits.len().max(b.addr_bits.len());
            let (mut x, mut y) = (a.addr_bits.clone(), b.addr_bits.clone());
            x.resize(n, !self.tt);
            y.resize(n, !self.tt);
            self.eq_implies(&x, &y)
        };
        let Some(same) = same else { return };
        for (&x, &y) in a.val.iter().zip(&b.val) {
            self.sat.add_clause(&[!same, !x, y]);
            self.sat.add_clause(&[!same, x, !y]);
        }
    }

    /// Group loads by the actual (snapshot, address) of this model. Each
    /// byte differing from its group's first byte identifies a missing
    /// implication. Gather pairs before adding clauses to the solver.
    fn refine_loads(&mut self, cone: Option<&Cone>) -> usize {
        let mut seen = FxHashMap::default();
        let mut pairs = Vec::new();
        for (mem, b) in self.cone_loads(cone) {
            if self.loads[&mem].len() <= EAGER_BYTES
                || !b.addr_bits.iter().chain(&b.val).all(|l| self.sat.model_has(l.var()))
            {
                continue;
            }
            let key = (mem, self.model_bits(&b.addr_bits));
            let val = self.model_bits(&b.val);
            let (first, byte) = *seen.entry(key).or_insert((b.addr, val));
            if byte != val {
                pairs.push((mem, first, b.addr));
            }
        }
        let loads = std::mem::take(&mut self.loads);
        for &(mem, a, b) in &pairs {
            let list = &loads[&mem];
            self.consistent_bytes(&list[self.load_index[&(mem, a)]], &list[self.load_index[&(mem, b)]]);
            if self.overflow {
                break;
            }
        }
        self.loads = loads;
        pairs.len()
    }

    /// A floating-point application: fresh result bits, equal to those of every earlier
    /// application of the same operation to equal operands.
    fn fp_app(&mut self, op: FpOp, a: Vec<Lit>, b: Vec<Lit>, c: Vec<Lit>, w: usize) -> Vec<Lit> {
        let val: Vec<Lit> = (0..w).map(|_| self.fresh()).collect();
        for i in 0..self.fps.len() {
            let o = &self.fps[i];
            if o.op != op || o.val.len() != w || o.a.len() != a.len() {
                continue;
            }
            let (oa, ob, oc, oval) = (o.a.clone(), o.b.clone(), o.c.clone(), o.val.clone());
            let ec = self.eq(&c, &oc);
            if ec == !self.tt {
                continue;
            }
            let ea = self.eq(&a, &oa);
            let eb = self.eq(&b, &ob);
            let mut same = self.and(ea, eb);
            if op.is_commutative() {
                let ea = self.eq(&a, &ob);
                let eb = self.eq(&b, &oa);
                let swapped = self.and(ea, eb);
                same = self.or(same, swapped);
            }
            same = self.and(same, ec);
            if same == !self.tt {
                continue;
            }
            for k in 0..w {
                let d = self.xor(val[k], oval[k]);
                self.sat.add_clause(&[!same, !d]);
            }
        }
        // The signed and the unsigned conversion of an integer agree when its top bit is clear.
        if matches!(op, FpOp::SToF | FpOp::UToF) {
            let top = a[a.len() - 1];
            for i in 0..self.fps.len() {
                let o = &self.fps[i];
                if o.op == op || !matches!(o.op, FpOp::SToF | FpOp::UToF) || o.val.len() != w || o.a.len() != a.len() {
                    continue;
                }
                let (oa, oval) = (o.a.clone(), o.val.clone());
                let ea = self.eq(&a, &oa);
                let same = self.and(ea, !top);
                for k in 0..w {
                    let d = self.xor(val[k], oval[k]);
                    self.sat.add_clause(&[!same, !d]);
                }
            }
        }
        // The signed and the unsigned conversion to an integer agree wherever both are in
        // range: for -1 < x < 2^(w-1).
        if matches!(op, FpOp::FToS | FpOp::FToU) {
            let f = crate::fp::Fmt::of(a.len() as u8);
            let n = a.len() - 1;
            // An in-range conversion to a byte or halfword by VCVT
            // already produces an extended result. These bounds are
            // exact in binary32 and binary64, including the extra unit
            // on the negative side for a signed truncation toward zero.
            for k in [8, 16] {
                if w <= k {
                    continue;
                }
                let signed = op == FpOp::FToS;
                let limit = 1 << (k - usize::from(signed));
                let pos = self.const_bits(f.from_int(false, limit), n);
                let neg = self.const_bits(f.from_int(false, if signed { limit + 1 } else { 1 }), n);
                let bound = self.mux_vec(a[n], &neg, &pos);
                let fits = self.ult(&a[..n], &bound);
                let top = if signed { val[k - 1] } else { !self.tt };
                for &bit in &val[k..] {
                    let different = self.xor(top, bit);
                    self.sat.add_clause(&[!fits, !different]);
                }
            }
            let bits = |s: &Self, v: u64| -> Vec<Lit> { (0..n).map(|i| s.konst(v >> i & 1 == 1)).collect() };
            let (below_one, below_half) = (bits(self, f.one()), bits(self, f.pow2(w as u32 - 1)));
            let bound = self.mux_vec(a[n], &below_one, &below_half);
            let in_range = self.ult(&a[..n], &bound);
            for i in 0..self.fps.len() {
                let o = &self.fps[i];
                if o.op == op || !matches!(o.op, FpOp::FToS | FpOp::FToU) || o.val.len() != w || o.a.len() != a.len() {
                    continue;
                }
                let (oa, oval) = (o.a.clone(), o.val.clone());
                let ea = self.eq(&a, &oa);
                let same = self.and(ea, in_range);
                for k in 0..w {
                    let d = self.xor(val[k], oval[k]);
                    self.sat.add_clause(&[!same, !d]);
                }
            }
        }
        self.fp_lemmas(op, &a, &b, &c, &val);
        // Signs factor out of products and quotients: operands equal up to sign give results
        // equal up to the product of those signs, or both NaN.
        let w = val.len();
        if matches!(op, FpOp::Mul | FpOp::Div) && matches!(w, 32 | 64) && a.len() == w && b.len() == w {
            let n = w - 1;
            let nan_val = self.is_nan_bits(&val);
            for i in 0..self.fps.len() {
                let o = &self.fps[i];
                if o.op != op || o.val.len() != w || o.a.len() != w {
                    continue;
                }
                let (oa, ob, oval) = (o.a.clone(), o.b.clone(), o.val.clone());
                let mut orders = vec![(oa.clone(), ob.clone())];
                if op == FpOp::Mul {
                    orders.push((ob, oa));
                }
                for (x, y) in orders {
                    let ma = self.eq(&a[..n], &x[..n]);
                    let mb = self.eq(&b[..n], &y[..n]);
                    let mags = self.and(ma, mb);
                    if mags == !self.tt {
                        continue;
                    }
                    let fa = self.xor(a[n], x[n]);
                    let fb = self.xor(b[n], y[n]);
                    let flip = self.xor(fa, fb);
                    let mag_eq = self.eq(&val[..n], &oval[..n]);
                    let s = self.xor(oval[n], flip);
                    let ds = self.xor(val[n], s);
                    let same = self.and(mag_eq, !ds);
                    let nan_o = self.is_nan_bits(&oval);
                    let both = self.and(nan_val, nan_o);
                    self.sat.add_clause(&[!mags, same, both]);
                }
            }
        }
        self.own(&val, OWN_FP, self.fps.len());
        self.fps.push(FpApp {
            op,
            a,
            b,
            c,
            val: val.clone(),
        });
        val
    }

    /// Is this bit-vector (an IEEE binary32 or binary64 pattern) a NaN?
    fn is_nan_bits(&mut self, x: &[Lit]) -> Lit {
        let mbits = if x.len() == 64 { 52 } else { 23 };
        let n = x.len() - 1;
        let mut exp = self.tt;
        for &l in &x[mbits..n] {
            exp = self.and(exp, l);
        }
        let mut mant = !self.tt;
        for &l in &x[..mbits] {
            mant = self.or(mant, l);
        }
        self.and(exp, mant)
    }

    fn const_bits(&self, v: u64, w: usize) -> Vec<Lit> {
        (0..w).map(|i| self.konst(v >> i & 1 == 1)).collect()
    }

    /// Facts every floating-point operation satisfies, for all operands (they hold of
    /// `fp::apply`, the semantics counterexamples are checked against): a NaN operand gives a
    /// NaN, and multiplying by one or minus one, dividing by one, adding minus zero give the
    /// other operand (negated for minus one), or a NaN when it is a NaN.  They let the prover
    /// show that two results differ at most in which NaN they are when one side applied such
    /// an identity and the other could not.
    fn fp_lemmas(&mut self, op: FpOp, a: &[Lit], b: &[Lit], c: &[Lit], val: &[Lit]) {
        let w = val.len();
        if !matches!(w, 32 | 64) {
            return;
        }
        let nan_val = self.is_nan_bits(val);
        // NaN in, NaN out.
        let ins: Vec<&[Lit]> = match op {
            FpOp::Add | FpOp::Mul | FpOp::Div => vec![a, b],
            FpOp::Fma => vec![a, b, c],
            FpOp::Sqrt
            | FpOp::RintEven
            | FpOp::RintAway
            | FpOp::RintZero
            | FpOp::RintPlus
            | FpOp::RintMinus
            | FpOp::Ext
            | FpOp::Trunc => vec![a],
            _ => vec![],
        };
        for x in ins {
            if matches!(x.len(), 32 | 64) {
                let n = self.is_nan_bits(x);
                self.sat.add_clause(&[!n, nan_val]);
            }
        }
        // Identities modulo NaN: (operand that is the constant, the other one, negate).
        let f = crate::fp::Fmt::of(w as u8);
        let (one, sign) = (f.one(), f.sign_bit());
        let cases: Vec<(&[Lit], &[Lit], u64, bool)> = match op {
            FpOp::Mul => vec![
                (b, a, one, false),
                (a, b, one, false),
                (b, a, one | sign, true),
                (a, b, one | sign, true),
            ],
            FpOp::Div => vec![(b, a, one, false)],
            FpOp::Add => vec![(b, a, sign, false), (a, b, sign, false)],
            _ => vec![],
        };
        for (k, x, v, neg) in cases {
            if k.len() != w || x.len() != w {
                continue;
            }
            let kv = self.const_bits(v, w);
            let is_k = self.eq(k, &kv);
            let mut want = x.to_vec();
            if neg {
                want[w - 1] = !want[w - 1];
            }
            let same = self.eq(val, &want);
            let nan_x = self.is_nan_bits(x);
            let both = self.and(nan_x, nan_val);
            // is_k -> same | both
            self.sat.add_clause(&[!is_k, same, both]);
        }
    }

    /// Pin every floating-point application whose value in the current model is not what the
    /// operation really gives for the model's operands.  Returns the number of lemmas added.
    /// With `cone`, on its applications alone (see `cone`).
    fn refine_fp(&mut self, cone: Option<&Cone>) -> usize {
        let mut lemmas = Vec::new();
        for i in self.cone_fps(cone) {
            let f = &self.fps[i];
            if !f
                .a
                .iter()
                .chain(&f.b)
                .chain(&f.c)
                .chain(&f.val)
                .all(|l| self.sat.model_has(l.var()))
            {
                continue;
            }
            let (a, b, c) = (self.model_bits(&f.a), self.model_bits(&f.b), self.model_bits(&f.c));
            let want = if f.op == FpOp::Fma {
                crate::fp::apply3(f.val.len() as u8, a, b, c)
            } else {
                crate::fp::apply(f.op, f.val.len() as u8, f.a.len() as u8, a, b)
            };
            if self.model_bits(&f.val) != want {
                lemmas.push((i, a, b, c, want));
            }
        }
        for &(i, a, b, c, want) in &lemmas {
            let (abits, bbits, cbits, vbits) = {
                let f = &self.fps[i];
                (f.a.clone(), f.b.clone(), f.c.clone(), f.val.clone())
            };
            let ka: Vec<Lit> = (0..abits.len()).map(|i| self.konst(a >> i & 1 == 1)).collect();
            let kb: Vec<Lit> = (0..bbits.len()).map(|i| self.konst(b >> i & 1 == 1)).collect();
            let kc: Vec<Lit> = (0..cbits.len()).map(|i| self.konst(c >> i & 1 == 1)).collect();
            let ea = self.eq(&abits, &ka);
            let eb = self.eq(&bbits, &kb);
            let ec = self.eq(&cbits, &kc);
            let same = self.and(ea, eb);
            let same = self.and(same, ec);
            for (i, &l) in vbits.iter().enumerate() {
                let lit = if want >> i & 1 == 1 { l } else { !l };
                self.sat.add_clause(&[!same, lit]);
            }
        }
        lemmas.len()
    }

    /// `(a / b) * b` (unsigned; how a remainder is written, `a - (a / b) * b`) from the circuit
    /// of the quotient: `a - r`, with r the remainder that circuit computed, and 0 when b is
    /// zero; also its low bits, `trunc(a / b) * trunc(b)` (a remainder computed in a byte).
    /// A multiplier of its own would leave the solver to prove it equal to `a - r`.
    ///
    /// Exact: for b != 0, `floor(a / b) * b + (a mod b) == a` with no overflow, so the product
    /// is `a - (a mod b)`; for b == 0 the quotient is 0, and so is the product.  The low k
    /// bits of a product depend only on the low k bits of its operands.
    fn quotient_times_divisor(&mut self, tm: &Terms, x: T, y: T) -> Option<Vec<Lit>> {
        let k = tm.width(x) as usize;
        let low = |t: T| match *tm.node(t) {
            Node::Extract(inner, 0) => inner,
            _ => t,
        };
        let (x, y) = (low(x), low(y));
        let q = match (tm.node(x), tm.node(y)) {
            (&Node::UDiv(_, d), _) if d == y => x,
            (_, &Node::UDiv(_, d)) if d == x => y,
            _ => return None,
        };
        let Node::UDiv(a, _) = *tm.node(q) else { return None };
        let (r, nz) = self.rems.get(&q)?.clone();
        let a = self.bits.get(&a)?.clone();
        let diff = self.sub(&a[..k], &r[..k]);
        let zero = vec![!self.tt; k];
        Some(self.mux_vec(nz, &diff, &zero))
    }

    /// For a 64-bit product of two extensions of values of at most 32 bits, the bits of the
    /// 32-bit product of the same values (extended to 32 bits the same way), which are its
    /// low half: the circuit of that term, built (or found) as the 32-bit product is
    /// wherever it occurs.  The wide product's own low half is a different circuit when the
    /// term normaliser wrote the narrow product otherwise (`trunc(zext(u) * zext(u))` is
    /// `u * u` as a canonical chain of factors, `((x * x) * x) * x` for `u = x * x`), and the
    /// solver could only relate the two by proving the multipliers equal, a long search.
    ///
    /// Exact: with `E` zero or sign extension, `E_64(a) mod 2^32 == E_32(a)` for `a` of at most
    /// 32 bits, and the low 32 bits of a product modulo 2^64 depend only on the low 32 bits of
    /// its operands, so `(E_64(a) * F_64(b)) mod 2^32 == E_32(a) * F_32(b) mod 2^32`.  Both
    /// circuits compute their function of the inputs exactly, so the wide product's bits,
    /// made of the narrow one's below and its own above, are its value for every input.
    fn narrow_product(&mut self, tm: &mut Terms, a: T, b: T, w: usize) -> Option<Vec<Lit>> {
        if w != 64 {
            return None;
        }
        let narrow = |tm: &mut Terms, t: T| match *tm.node(t) {
            Node::ZExt(x) if tm.width(x) <= 32 => Some(tm.zext(x, 32)),
            Node::SExt(x) if tm.width(x) <= 32 => Some(tm.sext(x, 32)),
            _ => None,
        };
        let na = narrow(tm, a)?;
        let nb = narrow(tm, b)?;
        let n = tm.mul(na, nb);
        Some(self.blast(tm, n))
    }

    fn blast_node(&mut self, tm: &mut Terms, t: T) -> Vec<Lit> {
        let w = tm.width(t) as usize;
        let ff = !self.tt;
        let node = tm.node(t).clone();
        let get = |s: &Self, x: T| s.bits[&x].clone();
        match node {
            Node::Const(v) => (0..w).map(|i| self.konst(v >> i & 1 == 1)).collect(),
            Node::Sym(id) => {
                let b: Vec<Lit> = (0..w).map(|_| self.fresh()).collect();
                self.own(&b, OWN_SYM, self.syms.len());
                self.syms.push((id, b.clone()));
                b
            }
            Node::Sum(ts, k) => {
                let kb: Vec<Lit> = (0..w).map(|i| self.konst(k >> i & 1 == 1)).collect();
                let (b, neg) = self.sum_base(&ts, w);
                if neg {
                    // -B + k = ~B + k + 1
                    let nb: Vec<Lit> = b.iter().map(|&l| !l).collect();
                    let tt = self.tt;
                    self.adder(&nb, &kb, tt).0
                } else {
                    self.add(&b, &kb)
                }
            }
            Node::Mul(a, b) => {
                if let Some(p) = self.quotient_times_divisor(tm, a, b) {
                    return p;
                }
                let low = self.narrow_product(tm, a, b, w);
                let (a, b) = (get(self, a), get(self, b));
                let mut p = self.mul(&a, &b);
                if let Some(low) = low {
                    p[..low.len()].copy_from_slice(&low);
                }
                // The range of a product of bounded operands is a theorem the multiplier
                // circuit yields only after a long search: state it.
                let w = p.len() as u8;
                let (lo, hi) = tm.srange(t, 0);
                if w < 64 && w > 1 && (lo > -(1i64 << (w - 1)) || hi < (1i64 << (w - 1)) - 1) {
                    // Signed order is unsigned order with the sign bit flipped.
                    let flip = |v: &[Lit]| {
                        let mut v = v.to_vec();
                        let top = v.len() - 1;
                        v[top] = !v[top];
                        v
                    };
                    let konst = |s: &Self, v: i64| -> Vec<Lit> { (0..w).map(|i| s.konst((v >> i) & 1 == 1)).collect() };
                    let (pf, lf, hf) = (flip(&p), flip(&konst(self, lo)), flip(&konst(self, hi)));
                    let below = self.ult(&pf, &lf);
                    let above = self.ult(&hf, &pf);
                    self.sat.add_clause(&[!below]);
                    self.sat.add_clause(&[!above]);
                }
                p
            }
            Node::UDiv(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                let (q, r, nz) = self.udiv_rem(&a, &b);
                self.rems.insert(t, (r, nz));
                q
            }
            Node::SDiv(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                self.sdiv(&a, &b)
            }
            Node::And(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                a.iter().zip(&b).map(|(&x, &y)| self.and(x, y)).collect()
            }
            Node::Or(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                a.iter().zip(&b).map(|(&x, &y)| self.or(x, y)).collect()
            }
            Node::Xor(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                a.iter().zip(&b).map(|(&x, &y)| self.xor(x, y)).collect()
            }
            Node::Not(a) => get(self, a).iter().map(|&l| !l).collect(),
            Node::Shl(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                self.shift(&a, &b, 0)
            }
            Node::LShr(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                self.shift(&a, &b, 1)
            }
            Node::AShr(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                self.shift(&a, &b, 2)
            }
            Node::Eq(..) | Node::Ult(..) | Node::Slt(..) if w == 1 && Self::deps(tm, t) != Self::children_of(&node) => {
                vec![self.sum_atom(tm, t).expect("a sum against a constant")]
            }
            Node::Eq(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                vec![self.eq(&a, &b)]
            }
            Node::Ult(a, b) => {
                let (a, b) = (get(self, a), get(self, b));
                vec![self.ult(&a, &b)]
            }
            Node::Slt(a, b) => {
                let (mut a, mut b) = (get(self, a), get(self, b));
                let n = a.len();
                a[n - 1] = !a[n - 1];
                b[n - 1] = !b[n - 1];
                vec![self.ult(&a, &b)]
            }
            Node::Ite(c, a, b) => {
                let (c, a, b) = (get(self, c)[0], get(self, a), get(self, b));
                self.mux_vec(c, &a, &b)
            }
            Node::Extract(a, lo) => {
                let bits = get(self, a);
                // (The encoding kept for the operand is of another term: one solver was
                // used with two term tables, or the operand's own encoding was cut short.)
                assert!(
                    lo as usize + w <= bits.len(),
                    "ill-formed term: bits {lo}..{} of {}, which has {} bits and is encoded in {}",
                    lo as usize + w,
                    tm.show(a),
                    tm.width(a),
                    bits.len()
                );
                bits[lo as usize..lo as usize + w].to_vec()
            }
            Node::ZExt(a) => {
                let mut b = get(self, a);
                b.resize(w, ff);
                b
            }
            Node::SExt(a) => {
                let mut b = get(self, a);
                let s = *b.last().unwrap();
                b.resize(w, s);
                b
            }
            Node::Concat(h, l) => {
                let mut b = get(self, l);
                b.extend(get(self, h));
                b
            }
            Node::Load(mem, addr) => {
                let mut out = Vec::with_capacity(w);
                for i in 0..(w / 8) as u64 {
                    let a = tm.add_const(addr, i);
                    out.extend(self.load_byte(tm, mem, a));
                }
                out
            }
            Node::Fp(op, a, b) => {
                if let Some(exact) = crate::fp::conversion_bits(tm, op, a, w as u8) {
                    return self.blast(tm, exact);
                }
                let (a, b) = (get(self, a), get(self, b));
                self.fp_app(op, a, b, Vec::new(), w)
            }
            Node::Fma(a, b, c) => {
                let (a, b, c) = (get(self, a), get(self, b), get(self, c));
                self.fp_app(FpOp::Fma, a, b, c, w)
            }
            Node::Clz(a) => {
                // Pad at the low end with ones so even an all-zero input
                // has exactly the original width in leading zeros.
                let mut padded = vec![self.tt; w.next_power_of_two() - w];
                padded.extend(get(self, a));
                let mut count = self.clz_block(&padded);
                count.resize(w, ff);
                count
            }
        }
    }

    // ----- queries ------------------------------------------------------------

    fn model_bits(&self, bits: &[Lit]) -> u64 {
        bits.iter().enumerate().fold(0u64, |v, (i, l)| {
            v | ((self.sat.model_value(l.var()) != l.is_neg()) as u64) << i
        })
    }

    fn model(&self, tm: &Terms) -> Env {
        self.model_on(tm, None)
    }

    /// `model`, on the inputs of `cone` alone when given (see `cone`).
    fn model_on(&self, tm: &Terms, cone: Option<&Cone>) -> Env {
        // (A model of a focused solve leaves the variables of other queries open: their
        // symbols and bytes are left out.)
        let has = |bits: &[Lit]| bits.iter().all(|l| self.sat.model_has(l.var()));
        let mut env = Env::default();
        for (id, bits) in self.cone_syms(cone) {
            if has(bits) {
                env.syms.insert(*id, self.model_bits(bits));
            }
        }
        for (mem, b) in self.cone_loads(cone) {
            if has(&b.addr_bits) && has(&b.val) {
                env.mem
                    .insert((mem, self.model_bits(&b.addr_bits)), self.model_bits(&b.val) as u8);
            }
        }
        let _ = tm;
        env
    }

    /// The symbols of `cone`, or all of them.
    fn cone_syms<'a>(&'a self, cone: Option<&'a Cone>) -> Box<dyn Iterator<Item = &'a (u32, Vec<Lit>)> + 'a> {
        match cone {
            Some(c) => Box::new(c.syms.iter().map(|&i| &self.syms[i as usize])),
            None => Box::new(self.syms.iter()),
        }
    }

    /// The load bytes of `cone`, or all of them, with their snapshots, in the order of `loads`.
    fn cone_loads<'a>(&'a self, cone: Option<&'a Cone>) -> Box<dyn Iterator<Item = (u32, &'a LoadByte)> + 'a> {
        match cone {
            Some(c) => Box::new(c.loads.iter().map(|&(m, i)| (m, &self.loads[&m][i as usize]))),
            None => Box::new(self.loads.iter().flat_map(|(m, l)| l.iter().map(|b| (*m, b)))),
        }
    }

    /// The floating-point applications of `cone`, or all of them, with their positions.
    fn cone_fps(&self, cone: Option<&Cone>) -> Vec<usize> {
        match cone {
            Some(c) => c.fps.iter().map(|&i| i as usize).collect(),
            None => (0..self.fps.len()).collect(),
        }
    }

    /// Are candidate counterexamples left out (`CVERIF_NO_CANDIDATES`; for measurements)?
    pub(crate) fn no_candidates(&self) -> bool {
        self.no_candidates
    }

    /// The models kept as candidates (counterexamples to earlier questions), most recently
    /// useful first.
    pub(crate) fn models(&self) -> impl Iterator<Item = &Env> {
        (self.cands.iter()).filter(|c| c.seed.is_none()).map(|c| &c.env)
    }

    /// The byte the image holds at `addr` in read-only memory, if it is there.
    pub(crate) fn rom_value(&self, addr: u64) -> Option<u8> {
        self.rom_byte(addr)
    }

    /// Is `env`, an assignment made outside the prover, a counterexample to `assumptions =>
    /// goal`, as every candidate is checked (see `genuine`): every assumption holds and the
    /// goal does not, evaluated exactly, and every byte a load reads from read-only memory is
    /// what the image holds there.
    pub(crate) fn refutes(&self, tm: &Terms, assumptions: &[T], goal: T, env: &Env) -> bool {
        self.genuine(tm, assumptions, goal, env)
    }

    /// Transfer the ROM when a temporary solver takes over or is renewed.
    pub(crate) fn take_rom(&mut self, other: &mut Prover) {
        self.rom = std::mem::take(&mut other.rom);
        self.shared_rom = other.shared_rom.take();
    }

    fn rom_empty(&self) -> bool {
        self.shared_rom
            .as_ref()
            .map_or(self.rom.is_empty(), |r| r.regions.is_empty())
    }

    fn rom_byte(&self, addr: u64) -> Option<u8> {
        if let Some(r) = &self.shared_rom {
            return r.index.byte(&r.regions, addr);
        }
        let addr = u32::try_from(addr).ok()?;
        self.rom
            .iter()
            .find_map(|(base, d)| d.get(addr.checked_sub(*base)? as usize).copied())
    }

    /// Add `address == a  =>  byte == rom[a]` for every initial-memory byte that the current
    /// model places in read-only memory with the wrong value.  Returns the number of lemmas added.
    ///
    /// With `cone`, on its load bytes alone (see `cone`).
    fn refine_rom(&mut self, cone: Option<&Cone>) -> usize {
        if self.rom_empty() {
            return 0;
        }
        let mut lemmas: Vec<(Vec<Lit>, u64, Vec<Lit>, u8)> = Vec::new();
        for (mem, b) in self.cone_loads(cone) {
            if mem >= crate::sym::UNINIT_EPOCH {
                continue;
            }
            if !b.addr_bits.iter().chain(&b.val).all(|l| self.sat.model_has(l.var())) {
                continue;
            }
            let a = self.model_bits(&b.addr_bits);
            if let Some(actual) = self.rom_byte(a)
                && self.model_bits(&b.val) as u8 != actual
            {
                lemmas.push((b.addr_bits.clone(), a, b.val.clone(), actual));
            }
        }
        for (addr_bits, a, vbits, actual) in &lemmas {
            let konst: Vec<Lit> = (0..addr_bits.len()).map(|i| self.konst(a >> i & 1 == 1)).collect();
            let same = self.eq(addr_bits, &konst);
            for (i, &l) in vbits.iter().enumerate() {
                let want = if actual >> i & 1 == 1 { l } else { !l };
                self.sat.add_clause(&[!same, want]);
            }
        }
        lemmas.len()
    }

    /// The solver's model got a floating-point operation wrong.  Before asking it for another
    /// one, look for a real counterexample near the model: change a few inputs to values that
    /// exercise the arithmetic and evaluate the query with the real operations.  A hit is a
    /// genuine counterexample (the evaluation is exact); a miss proves nothing.
    fn fp_search(&mut self, tm: &Terms, assumptions: &[T], goal: T) -> Option<Env> {
        let base = self.model(tm);
        // Loads must keep their addresses, so that the memory of the model still describes them.
        let addrs: Vec<(T, u64)> = self
            .loads
            .values()
            .flatten()
            .filter(|b| b.addr_bits.iter().all(|l| self.sat.model_has(l.var())))
            .map(|b| (b.addr, self.model_bits(&b.addr_bits)))
            .collect();
        let mut syms: Vec<(u32, u8)> = self.syms.iter().map(|(id, bits)| (*id, bits.len() as u8)).collect();
        syms.sort_unstable();
        syms.dedup();
        let mut bytes: Vec<(u32, u64)> = base
            .mem
            .keys()
            .copied()
            .filter(|&(mem, a)| mem >= crate::sym::UNINIT_EPOCH || self.rom_byte(a).is_none())
            .collect();
        bytes.sort_unstable();
        if syms.is_empty() && bytes.is_empty() {
            return None;
        }
        let mut next = || {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            self.rng
        };
        // Bit patterns that are interesting as (halves of) floating-point numbers.
        let pattern = |next: &mut dyn FnMut() -> u64| -> u64 {
            let r = next();
            match r % 8 {
                0 => (((r >> 8) % 64) as f32).to_bits() as u64,
                1 => (((r >> 8) % 4096) as f32 / 8.0 - 256.0).to_bits() as u64,
                2 => [
                    0,
                    0x8000_0000,
                    0x3f80_0000,
                    0x7f80_0000,
                    0x7fc0_0000,
                    0x3ff0_0000,
                    0xbf80_0000,
                    1,
                ][(r >> 8) as usize % 8],
                3 => (((r >> 8) % 4096) as f64 / 8.0 - 256.0).to_bits() >> 32,
                _ => r >> 16,
            }
        };
        let mut memo = FxHashMap::default();
        for _ in 0..FP_TRIES {
            let mut env = base.clone();
            let r = next();
            if !syms.is_empty() {
                for _ in 0..1 + r % 3 {
                    let (id, w) = syms[next() as usize % syms.len()];
                    let v = pattern(&mut next) | pattern(&mut next) << 32;
                    env.syms.insert(id, v & mask(w));
                }
            }
            if r >> 8 & 1 == 1 && !bytes.is_empty() {
                // A run of consecutive bytes (one value in memory).
                let (mem, a) = bytes[next() as usize % bytes.len()];
                let v = pattern(&mut next) | pattern(&mut next) << 32;
                for i in 0..8u64 {
                    if let Some(b) = env.mem.get_mut(&(mem, a.wrapping_add(i)))
                        && bytes.binary_search(&(mem, a.wrapping_add(i))).is_ok()
                    {
                        *b = (v >> (8 * i)) as u8;
                    }
                }
            }
            memo.clear();
            if addrs.iter().any(|&(t, v)| tm.eval_in(t, &env, &mut memo) != v) {
                continue;
            }
            if assumptions.iter().all(|&a| tm.eval_in(a, &env, &mut memo) == 1)
                && tm.eval_in(goal, &env, &mut memo) == 0
            {
                return Some(env);
            }
        }
        None
    }

    /// Is `goal` true for every input satisfying all `assumptions`?
    ///
    /// One solver serves every question of a function, and its circuits only grow.  Where
    /// they outgrow `CIRCUIT_CAP` (before or during this question), the question is asked
    /// again of a fresh solver (`renew`) holding its own circuits alone; only if those alone
    /// fill one is the answer `Unknown`.  Without that, a solver once full answered nothing
    /// more for the rest of the function, and whether it filled up before a given question
    /// depended on everything asked before it: `compute_pubkey` of issue #127 was refused
    /// after 15 paths, its solver full of the circuits of questions already answered.
    /// (Sound: `renew` keeps only answers already given, each about terms, which are the same
    /// functions of the inputs whatever the solver; a fresh solver's answers are those of any
    /// solver.  Never under a question being decided, whose literals are the old solver's.)
    ///
    /// Filling a solver costs seconds that the work limit does not see (it counts terms and
    /// propagations, not circuits), so a full solver is renewed this way only if it answered
    /// at least `REFILL_MIN_QUESTIONS` questions since it was built or last renewed so (one
    /// filled by a question or two, the next is as large: clang's `mp_obj_str_format_helper`
    /// asked such questions by the dozen, each filling a fresh solver), at most `MAX_REFILLS`
    /// times over the prover's life; and a question that filled its solver is asked again
    /// only if the solver was at least half full before it (one that brought more than half
    /// the cap by itself would mostly fill a fresh one again).  A full solver not renewed
    /// stays full: every later question is `Unknown`, as before.  All of it counted in
    /// questions, the same on every run.
    pub fn prove(&mut self, tm: &mut Terms, assumptions: &[T], goal: T) -> Verdict {
        if self.asking {
            return self.prove_unless_full(tm, assumptions, goal);
        }
        let renewed = self.overflow && self.may_refill();
        if renewed {
            self.refill();
        }
        let half_full = 2 * self.sat.num_vars() as usize >= CIRCUIT_CAP || self.sat.num_clauses() >= CIRCUIT_CAP;
        self.asking = true;
        let mut v = self.prove_unless_full(tm, assumptions, goal);
        self.asking = false;
        if self.overflow && !renewed && half_full && self.may_refill() {
            self.refill();
            self.asking = true;
            v = self.prove_unless_full(tm, assumptions, goal);
            self.asking = false;
        }
        v
    }

    /// May a full solver be renewed by `prove`?
    fn may_refill(&self) -> bool {
        self.refills < MAX_REFILLS && self.queries - self.refilled_at >= REFILL_MIN_QUESTIONS
    }

    /// `renew` a full solver (see `prove`), counted.
    fn refill(&mut self) {
        self.renew();
        self.refills += 1;
        self.refilled_at = self.queries;
    }

    /// `prove` in this solver: `Unknown` if its circuits are or become too large.
    fn prove_unless_full(&mut self, tm: &mut Terms, assumptions: &[T], goal: T) -> Verdict {
        if self.overflow {
            return Verdict::Unknown;
        }
        let v = self.prove_within_cap(tm, assumptions, goal);
        if self.overflow { Verdict::Unknown } else { v }
    }

    /// Remember the answer to a question, unless the circuits outgrew the cap while it was
    /// decided: bits built past that point are unconstrained, so a model may be spurious, and
    /// the answers kept outlive this solver (see `renew`).
    fn settle(&mut self, key: Vec<T>, goal: T, v: Verdict) {
        if !self.overflow {
            self.cache.insert((key, goal), v);
        }
    }

    fn prove_within_cap(&mut self, tm: &mut Terms, assumptions: &[T], goal: T) -> Verdict {
        self.queries += 1;
        if tm.is_true(goal) || assumptions.contains(&goal) {
            return Verdict::Proved;
        }
        let mut key: Vec<T> = Vec::with_capacity(assumptions.len());
        key.extend(assumptions.iter().copied().filter(|&a| !tm.is_true(a)));
        key.sort_unstable();
        key.dedup();
        if key.iter().any(|&a| tm.is_false(a)) {
            return Verdict::Proved;
        }
        // (The key is looked up as it is and taken back, not copied.)
        let asked = (key, goal);
        if let Some(v) = self.cache.get(&asked) {
            return v.clone();
        }
        let (key, goal) = asked;
        // A goal proved before from some of these assumptions (see `proved`).
        if self
            .proved
            .get(&goal)
            .is_some_and(|l| l.iter().any(|c| sorted_subset(c, &key)))
        {
            self.core_hits += 1;
            self.settle(key, goal, Verdict::Proved);
            return Verdict::Proved;
        }
        self.last_core = None;
        let v = self.decide(tm, key, goal);
        if matches!(v, Verdict::Proved)
            && let Some(core) = self.last_core.take()
        {
            let l = self.proved.entry(goal).or_default();
            if l.len() < MAX_CORES && !l.iter().any(|c| sorted_subset(c, &core)) {
                l.retain(|c| !sorted_subset(&core, c));
                l.push(core);
            }
        }
        v
    }

    /// `prove_within_cap` for a question not answered before: `key` sorted, deduplicated,
    /// without true terms.
    fn decide(&mut self, tm: &mut Terms, key: Vec<T>, goal: T) -> Verdict {
        // Range reasoning on linear terms proves most questions about where a pointer can
        // point without a circuit (see `ranges`).  (Not when certifying: its answers come
        // with no proof for the checker.)
        if self.ranges_imply(tm, &key, goal) {
            self.range_hits += 1;
            self.settle(key, goal, Verdict::Proved);
            return Verdict::Proved;
        }
        if let Some((k2, g2)) = self.fixed_by_facts(tm, &key, goal) {
            // (With a few conflicts at most: what the values put in make easy is easy, and a
            // question they leave hard is the original one's to decide.)
            self.fixing = true;
            let v = self.prove_capped(tm, &k2, g2, FIX_CONFLICTS);
            self.fixing = false;
            if matches!(v, Verdict::Proved) {
                self.settle(key, goal, Verdict::Proved);
                return Verdict::Proved;
            }
        }
        if !self.no_candidates
            && let Some(env) = self.try_candidates(tm, &key, goal)
        {
            self.cand_hits += 1;
            let v = Verdict::Refuted(Box::new(env));
            self.settle(key, goal, v.clone());
            return v;
        }
        if let Some(v) = self.pinned_hard_inputs(tm, &key, goal) {
            self.settle(key, goal, v.clone());
            return v;
        }
        // (Every query is decided in this solver, on the circuits of its own terms (see
        // `focus_vars` below), not in a solver of its own holding them alone: the clauses
        // learnt about circuits shared with earlier queries are kept and serve again.  A
        // throw-away solver per query, used where a query's cone was a small part of the
        // solver, had to find again by conflicts what this one had learnt, six times as many
        // on the satisfiable ones; MicroPython's qstr_from_strn took a third more work.)
        let mut lits = Vec::with_capacity(key.len() + 1);
        for &a in &key {
            lits.push(self.blast_lit(tm, a));
        }
        let g = self.blast_lit(tm, goal);
        lits.push(!g);
        let trace = env_flag(&TRACE, "CVERIF_TRACE");
        if env_flag(&TRACE_ASSUME, "CVERIF_TRACE_ASSUME") {
            for &a in &key {
                let t = tm.show(a);
                eprintln!("   assume[{}] {}", t.len(), t.chars().take(160).collect::<String>());
            }
        }
        let t0 = std::time::Instant::now();
        let c0 = self.sat.stats();
        // (The share of the budget left by provers used in this one's place.)
        self.sat.prop_limit = self.prop_limit.saturating_sub(self.extra_props);
        let mut rounds = 0;
        let mut fp_rounds = 0;
        // Solve on the circuits of the query's own terms (see `focus_vars`) when they are a
        // small part of the solver: the inputs are shared with the circuits blasted for
        // earlier queries, and propagating into all of those made a satisfiable query cost
        // as many propagations as the solver has variables.  A proof found that way is a
        // proof (`Solver::solve_focused`); a model is partial, and a counterexample only
        // once evaluation confirms it (see `genuine`), otherwise the query is decided again
        // on every clause.
        let mut focus = if no_focus() {
            None
        } else {
            self.focus_vars(tm, &key, goal)
        };
        let mut cone: Option<Cone> = None;
        let v = loop {
            self.sat_calls += 1;
            let r = match &focus {
                Some(vars) => self.sat.solve_focused(&lits, self.budget, vars),
                None => self.sat.solve(&lits, self.budget),
            };
            match r {
                SatResult::Unsat => {
                    if self.checker.is_some() && !self.certify(&lits) {
                        break Verdict::Unknown;
                    }
                    self.last_core = self.proof_core(&key, &lits);
                    break Verdict::Proved;
                }
                SatResult::Unknown => break Verdict::Unknown,
                SatResult::Sat => {
                    // (A focused model is read and refined on the inputs of the query's
                    // circuits alone, see `cone`; made once, at the first model.)
                    if cone.is_none()
                        && let Some(vars) = &focus
                    {
                        cone = Some(self.cone(vars));
                    }
                    let on = if focus.is_some() { cone.as_ref() } else { None };
                    if self.deferred_loads {
                        // An Env has only one value per (snapshot, address).
                        // Evaluate it first: conflicts in earlier, unrelated
                        // queries need no clauses if this already refutes us.
                        let env = self.model_on(tm, on);
                        if self.genuine(tm, &key, goal, &env) {
                            self.remember(env.clone());
                            break Verdict::Refuted(Box::new(env));
                        }
                    }
                    // A counterexample that misrepresents read-only memory is spurious:
                    // pin the offending bytes to their real contents and try again.
                    let rom = self.refine_rom(on);
                    let fp = self.refine_fp(on);
                    let loads = if self.deferred_loads { self.refine_loads(on) } else { 0 };
                    if self.overflow {
                        break Verdict::Unknown;
                    }
                    if rom + fp + loads == 0 {
                        if self.deferred_loads {
                            // The exact evaluation failed. Retry a partial
                            // assignment in full. Never report a spurious one.
                            if focus.take().is_some() {
                                continue;
                            }
                            break Verdict::Unknown;
                        }
                        let env = self.model_on(tm, on);
                        if focus.is_some() && !self.genuine(tm, &key, goal, &env) {
                            if trace {
                                eprintln!("focus: model not genuine");
                            }
                            focus = None;
                            continue;
                        }
                        self.remember(env.clone());
                        break Verdict::Refuted(Box::new(env));
                    }
                    if fp > 0
                        && let Some(env) = self.fp_search(tm, &key, goal)
                        && (focus.is_none() && !self.deferred_loads || self.genuine(tm, &key, goal, &env))
                    {
                        break Verdict::Refuted(Box::new(env));
                    }
                    rounds += 1;
                    fp_rounds += (fp > 0) as usize;
                    if rounds > 4096 || fp_rounds > FP_ROUNDS {
                        break Verdict::Unknown;
                    }
                    // (A question whose "no" costs nothing gives up once its rounds together
                    // have had the conflicts it is allowed: refining a model on read-only
                    // memory a byte at a time cost one such question tens of millions of
                    // propagations.  Giving up is answering nothing.)
                    if self.whole_budget && self.sat.stats().0 - c0.0 >= self.budget {
                        break Verdict::Unknown;
                    }
                }
            }
        };
        if trace {
            let c1 = self.sat.stats();
            eprintln!(
                "sat {:>7} us  {}  conflicts {:>6}  props {:>9}  vars {} clauses {}  assumptions {}  goal {}",
                t0.elapsed().as_micros(),
                match &v {
                    Verdict::Proved => "proved ",
                    Verdict::Refuted(_) => "refuted",
                    Verdict::Unknown => "unknown",
                },
                c1.0 - c0.0,
                c1.2 - c0.2,
                self.sat.num_vars(),
                self.sat.num_clauses(),
                key.len(),
                {
                    let g = tm.show(goal);
                    g.chars().take(100).collect::<String>()
                }
            );
        }
        self.settle(key, goal, v.clone());
        v
    }

    /// The query with what its facts fix put in: an input `x` a fact says is `x == k` replaced
    /// by `k` everywhere else (in the addresses of loads too), and then a load from memory as
    /// it was at the start whose address has become a constant inside read-only memory
    /// replaced by the bytes the image holds there.  None when no such load is left.  A path that
    /// tested `base == 10` reads `log_base2_floor[base - 1]` at a symbolic address and
    /// divides by it, where the binary divides by the constant 3: put in, both are one term.
    ///
    /// Sound: the facts `x == k` are kept, and wherever they hold every term is equal to the
    /// one with `k` for `x` (`Terms::subst_deep`); the bytes of read-only memory are those of
    /// the image in every model the prover accepts (`refine_rom`, `genuine`), the same
    /// condition on the snapshot.  So the new query holds exactly where the old one does.
    /// Only its proof is used (a model of it leaves the replaced loads out).
    fn fixed_by_facts(&mut self, tm: &mut Terms, key: &[T], goal: T) -> Option<(Vec<T>, T)> {
        if self.fixing || self.pinning || self.rom_empty() {
            return None;
        }
        let mut map: FxHashMap<T, T> = FxHashMap::default();
        for &a in key {
            if let Node::Eq(x, k) = *tm.node(a)
                && matches!(tm.node(x), Node::Sym(_))
                && tm.as_const(k).is_some()
            {
                map.insert(x, k);
            }
        }
        if map.is_empty() {
            return None;
        }
        if self.checker.is_some() {
            return self.checked_divisor(tm, key, goal, &map);
        }
        // (Only where the goal mentions one of them: otherwise the facts the question is
        // about are what it was, and the answer the solver's.)
        self.marks.start(tm.len());
        let mut stack = vec![goal];
        let mut mentions = false;
        while let Some(t) = stack.pop() {
            if !self.marks.insert(t) {
                continue;
            }
            if map.contains_key(&t) {
                mentions = true;
                break;
            }
            Self::push_children(tm.node(t), &mut stack);
        }
        if !mentions {
            return None;
        }
        let mut memo: FxHashMap<T, T> = FxHashMap::default();
        let mut k2: Vec<T> = Vec::with_capacity(key.len());
        for &a in key {
            if matches!(*tm.node(a), Node::Eq(x, _) if map.contains_key(&x)) {
                k2.push(a);
            } else {
                k2.push(tm.subst_deep_with(a, &map, &mut memo));
            }
        }
        let mut g2 = tm.subst_deep_with(goal, &map, &mut memo);
        // The loads of read-only memory at constant addresses.
        {
            let (rom, index) = self.rom_index.select(&self.rom, self.shared_rom.as_deref());
            let mut bytes: FxHashMap<T, T> = FxHashMap::default();
            let mut seen: crate::fxhash::FxHashSet<T> = Default::default();
            let mut stack: Vec<T> = k2.clone();
            stack.push(g2);
            while let Some(t) = stack.pop() {
                if !seen.insert(t) {
                    continue;
                }
                if let Node::Load(m, a) = *tm.node(t) {
                    if m < crate::sym::UNINIT_EPOCH
                        && let Some(base) = tm.as_const(a)
                    {
                        let n = tm.width(t) as u64 / 8;
                        let mut v = 0u64;
                        let mut all = true;
                        for i in 0..n {
                            let addr = base.wrapping_add(i) & mask(tm.width(a));
                            match index.byte(rom, addr) {
                                Some(b) => v |= (b as u64) << (8 * i),
                                None => {
                                    all = false;
                                    break;
                                }
                            }
                        }
                        if all {
                            let k = tm.konst(tm.width(t), v);
                            bytes.insert(t, k);
                        }
                    }
                    continue;
                }
                Self::push_children(tm.node(t), &mut stack);
            }
            if !bytes.is_empty() {
                let mut memo: FxHashMap<T, T> = FxHashMap::default();
                for a in &mut k2 {
                    *a = tm.subst_with(*a, &bytes, &mut memo);
                }
                g2 = tm.subst_with(g2, &bytes, &mut memo);
                return Some((k2, g2));
            }
        }
        // (Values alone put in: unit propagation does as much in the solver.)
        None
    }

    /// When certifying, avoid substituting image bytes on the strength of
    /// the address calculation alone. For a divisor read from a table,
    /// prove the original symbolic load equal to the proposed value under
    /// just the input equalities. This small query uses the usual ROM
    /// refinement and proof checker. Only then normalise the arithmetic
    /// with that equality, keeping all the original path conditions.
    fn checked_divisor(&mut self, tm: &mut Terms, key: &[T], goal: T, map: &FxHashMap<T, T>) -> Option<(Vec<T>, T)> {
        self.marks.start(tm.len());
        let mut stack = vec![goal];
        while let Some(t) = stack.pop() {
            if !self.marks.insert(t) {
                continue;
            }
            Self::push_children(tm.node(t), &mut stack);
            let (Node::UDiv(_, d) | Node::SDiv(_, d)) = *tm.node(t) else {
                continue;
            };
            let load = match *tm.node(d) {
                Node::ZExt(x) | Node::SExt(x) => x,
                _ => d,
            };
            let Node::Load(m, a) = *tm.node(load) else {
                continue;
            };
            if m >= crate::sym::UNINIT_EPOCH || tm.width(load) != 8 {
                continue;
            }
            let at = tm.subst_deep_with(a, map, &mut FxHashMap::default());
            let byte = self.rom_byte(tm.as_const(at)?)?;
            let value = tm.konst(8, byte as u64);
            let same = tm.eq(load, value);
            let facts: Vec<T> = key
                .iter()
                .copied()
                .filter(|&k| matches!(*tm.node(k), Node::Eq(x, v) if map.get(&x) == Some(&v)))
                .collect();
            self.fixing = true;
            let v = self.prove_capped(tm, &facts, same, FIX_CONFLICTS);
            self.fixing = false;
            if matches!(v, Verdict::Proved) {
                let mut fixed = FxHashMap::default();
                fixed.insert(load, value);
                let g = tm.subst_with(goal, &fixed, &mut FxHashMap::default());
                return Some((key.to_vec(), g));
            }
            break;
        }
        None
    }

    /// A counterexample made of a candidate's values for some inputs of the products and
    /// quotients of the query and the solver's for the rest: the question asked with those
    /// inputs pinned (`x == value` among the assumptions), with a few conflicts at most.  The
    /// path facts are often hard (`x * x` fits in a word, checked twice in different forms)
    /// while the question is about another input; the solver, asked everything at once, must
    /// find a model of the hard facts again for every question, a long search where a
    /// candidate already is one.  With the inputs pinned, propagation evaluates those
    /// circuits.  Pinned are the inputs of the products the goal does not mention, or, when
    /// it mentions all, all of them but one (a product by a constant is a sum of shifts),
    /// then all of them.  The values are a candidate's under which the facts about pinned
    /// inputs alone hold (the one under which most facts hold first), or one made from a
    /// candidate by changing one input (see `sample_values`).
    ///
    /// Sound: the pinned question has the query's assumptions and more, so its
    /// counterexample (checked as every model is) is one to the query.  Its proof says
    /// nothing about the query and is not used: None, and the query is decided as before.
    fn pinned_hard_inputs(&mut self, tm: &mut Terms, key: &[T], goal: T) -> Option<Verdict> {
        if self.pinning || self.no_candidates || key.is_empty() {
            return None;
        }
        let is_hard = |n: &Node| matches!(n, Node::Mul(..) | Node::UDiv(..) | Node::SDiv(..));
        // The goal's inputs.
        self.marks.start(tm.len());
        let mut goal_syms: Vec<u32> = Vec::new();
        let mut stack: Vec<T> = vec![goal];
        let mut seen = 0usize;
        while let Some(t) = stack.pop() {
            if !self.marks.insert(t) {
                continue;
            }
            seen += 1;
            if seen > 200_000 {
                return None;
            }
            if let Node::Sym(id) = *tm.node(t) {
                goal_syms.push(id);
            }
            Self::push_children(tm.node(t), &mut stack);
        }
        // The products and quotients of the query.
        self.marks.start(tm.len());
        let mut hard: Vec<T> = Vec::new();
        let mut stack: Vec<T> = key.to_vec();
        stack.push(goal);
        while let Some(t) = stack.pop() {
            if !self.marks.insert(t) {
                continue;
            }
            seen += 1;
            if seen > 600_000 {
                return None;
            }
            if is_hard(tm.node(t)) {
                hard.push(t);
            }
            Self::push_children(tm.node(t), &mut stack);
        }
        if hard.is_empty() {
            return None;
        }
        // The inputs under the products.
        self.marks.start(tm.len());
        let mut inputs: Vec<(T, u32)> = Vec::new();
        let mut stack = hard;
        while let Some(t) = stack.pop() {
            if !self.marks.insert(t) {
                continue;
            }
            if let Node::Sym(id) = *tm.node(t) {
                inputs.push((t, id));
            }
            Self::push_children(tm.node(t), &mut stack);
        }
        inputs.sort_unstable();
        let (free, others): (Vec<_>, Vec<_>) = inputs.iter().partition(|p| goal_syms.contains(&p.1));
        let mut tries: Vec<Vec<(T, u32)>> = Vec::new();
        if !others.is_empty() {
            tries.push(others);
        } else {
            if inputs.len() >= 2 {
                for f in &free {
                    tries.push(inputs.iter().copied().filter(|p| p != f).collect());
                }
            }
            // Last, every one of them (the question may be about one of them and another
            // input: `x == y` with facts about `x * x`).
            tries.push(inputs.clone());
        }
        if tries.is_empty() {
            return None;
        }
        // The facts about pinned inputs alone (with a product or not: `x` odd, `x * x` fits),
        // which the values pinned must satisfy.
        let pinned: Vec<u32> = tries.iter().flatten().map(|p| p.1).collect();
        let mut closed: Vec<T> = Vec::new();
        let mut visited: crate::fxhash::FxHashSet<T> = Default::default();
        for &a in key {
            visited.clear();
            let mut stack = vec![a];
            let mut ok = true;
            while let Some(t) = stack.pop() {
                if !visited.insert(t) {
                    continue;
                }
                seen += 1;
                if seen > 800_000 {
                    return None;
                }
                match *tm.node(t) {
                    Node::Sym(id) if !pinned.contains(&id) => {
                        ok = false;
                        break;
                    }
                    Node::Load(..) => {
                        ok = false;
                        break;
                    }
                    _ => Self::push_children(tm.node(t), &mut stack),
                }
            }
            if ok {
                closed.push(a);
            }
        }
        // Candidates under which the facts with products hold, those under which most of the
        // others hold too first (a few: a pinned question the candidate's values contradict
        // is answered at once).
        let mut order: Vec<(usize, usize, usize)> = Vec::new();
        for ci in 0..self.cands.len() {
            let c = &mut self.cands[ci];
            let ok = closed.iter().all(|&a| tm.eval_in(a, &c.env, &mut c.memo) & 1 == 1);
            let held = key
                .iter()
                .filter(|&&a| tm.eval_in(a, &c.env, &mut c.memo) & 1 == 1)
                .count();
            order.push((usize::from(!ok), usize::MAX - held, ci));
        }
        order.sort_unstable();
        let mut sources: Vec<Env> = order
            .iter()
            .filter(|o| o.0 == 0)
            .take(PIN_CANDIDATES)
            .map(|o| self.cands[o.2].env.clone())
            .collect();
        // None: one made from the best candidates, with one input of a product changed to
        // where the facts with products hold and every other fact that held still does (see
        // `sample_values`).
        if sources.is_empty() {
            let mut effort = NEAR_EFFORT;
            'make: for o in order.iter().take(2) {
                let held: Vec<T> = {
                    let c = &mut self.cands[o.2];
                    key.iter()
                        .copied()
                        .filter(|&a| tm.eval_in(a, &c.env, &mut c.memo) & 1 == 1)
                        .collect()
                };
                for &(t, id) in &inputs {
                    for &v in sample_values(tm.width(t)) {
                        let mut env = self.cands[o.2].env.clone();
                        env.syms.insert(id, v);
                        let mut memo = FxHashMap::default();
                        let mut ok = true;
                        for &a in closed.iter().chain(&held) {
                            effort = effort.saturating_sub(16);
                            if tm.eval_in(a, &env, &mut memo) & 1 == 0 {
                                ok = false;
                                break;
                            }
                        }
                        if ok {
                            sources.push(env);
                            break 'make;
                        }
                        if effort == 0 {
                            break 'make;
                        }
                    }
                }
            }
        }
        for src in &sources {
            for pins in &tries {
                let mut asked: Vec<T> = key.to_vec();
                for &(t, id) in pins {
                    let v = src.syms.get(&id).copied().unwrap_or(0);
                    let k = tm.konst(tm.width(t), v);
                    asked.push(tm.eq(t, k));
                }
                self.pinning = true;
                let v = self.prove_capped(tm, &asked, goal, PIN_CONFLICTS);
                self.pinning = false;
                if let Verdict::Refuted(env) = v {
                    return Some(Verdict::Refuted(env));
                }
            }
        }
        None
    }

    /// The solver variables of the query's cone: those of the circuit of every term it is
    /// made of (see `circ`).  None when they are most of the solver's (deciding on every
    /// variable then costs about the same), or the solver is small.
    fn focus_vars(&mut self, tm: &Terms, key: &[T], goal: T) -> Option<Vec<u32>> {
        let total = self.sat.num_vars() as usize;
        if total < FOCUS_MIN_VARS {
            return None;
        }
        self.marks.start(tm.len());
        let mut stack: Vec<T> = key.to_vec();
        stack.push(goal);
        let mut vars = Vec::new();
        while let Some(t) = stack.pop() {
            if !self.marks.insert(t) {
                continue;
            }
            if let Some((vs, ts)) = self.circ.get(&t) {
                vars.extend_from_slice(vs);
                stack.extend_from_slice(ts);
            }
            Self::push_children(tm.node(t), &mut stack);
        }
        if vars.len() * 4 > total * 3 {
            return None;
        }
        Some(vars)
    }

    /// Is `env` (a model of a focused solve, see `focus_vars`) a counterexample to the query:
    /// do the assumptions hold under it and the goal not, with every byte its loads read from
    /// read-only memory what the image holds there?  Evaluation is exact, and memory is a
    /// function of (snapshot, address) in an `Env` by construction (as in `try_candidates`).
    fn genuine(&self, tm: &Terms, key: &[T], goal: T, env: &Env) -> bool {
        let mut memo = FxHashMap::default();
        if !key.iter().all(|&a| tm.eval_in(a, env, &mut memo) & 1 == 1) || tm.eval_in(goal, env, &mut memo) & 1 != 0 {
            return false;
        }
        if self.rom_empty() {
            return true;
        }
        let mut seen: crate::fxhash::FxHashSet<T> = Default::default();
        let mut stack: Vec<T> = key.to_vec();
        stack.push(goal);
        while let Some(t) = stack.pop() {
            if !seen.insert(t) {
                continue;
            }
            if let Node::Load(m, a) = *tm.node(t)
                && m < crate::sym::UNINIT_EPOCH
            {
                let base = tm.eval_in(a, env, &mut memo);
                let amask = mask(tm.width(a));
                for i in 0..(tm.width(t) / 8) as u64 {
                    let addr = base.wrapping_add(i) & amask;
                    if let Some(actual) = self.rom_byte(addr)
                        && env.mem.get(&(m, addr)) != Some(&actual)
                    {
                        return false;
                    }
                }
            }
            Self::push_children(tm.node(t), &mut stack);
        }
        true
    }

    /// The assumptions used for this proof. Each `key[i]` stands for `lits[i]`,
    /// and the last literal is the negated goal. The solver suggests a subset.
    /// A certificate for the whole query need not justify that subset, so
    /// check the same final clause again before sharing the proof.
    fn proof_core(&self, key: &[T], lits: &[Lit]) -> Option<Vec<T>> {
        let core = self.sat.core();
        let mut used = Vec::new();
        let mut reduced = Vec::new();
        for (&term, &lit) in key.iter().zip(lits) {
            if core.contains(&lit) {
                used.push(term);
                if self.checker.is_some() {
                    reduced.push(lit);
                }
            }
        }
        if let Some(checker) = &self.checker {
            reduced.push(lits[key.len()]);
            checker.check_unsat(&reduced, self.sat.unsat_clause()?).ok()?;
        }
        Some(used)
    }

    /// Check the solver's proof that the clauses added so far and `assumptions` are
    /// unsatisfiable.  False (and `cert.failure` set) if the checker rejects it.
    fn certify(&mut self, assumptions: &[Lit]) -> bool {
        let t0 = std::time::Instant::now();
        let checker = self.checker.as_mut().expect("certifying");
        let trace = self.sat.take_proof();
        self.cert.steps += trace.len() as u64;
        let mut result = checker.check(&trace);
        if result.is_ok() {
            result = match self.sat.unsat_clause() {
                Some(id) => checker.check_unsat(assumptions, id),
                None => Err("the solver named no clause for its UNSAT answer".into()),
            };
        }
        self.cert.time += t0.elapsed();
        match result {
            Ok(()) => {
                self.cert.checked += 1;
                true
            }
            Err(e) => {
                if self.cert.failure.is_none() {
                    eprintln!("cverif: CERTIFICATION FAILED: proof of an UNSAT answer rejected: {e}");
                }
                // The checker may now lack clauses the solver relies on: certify nothing more.
                self.checker = Some(Box::new(crate::certify::Checker::new()));
                self.cert.failure.get_or_insert(e);
                false
            }
        }
    }

    /// Keep a model as a candidate for later queries.
    /// Probing pays when queries are refutable.  Once it has mostly failed (the queries are
    /// valid and only the solver can show that), do it for one query in eight.
    fn probe_now(&self) -> bool {
        self.probe_tries < 16 || self.probe_hits * 8 >= self.probe_tries || self.queries.is_multiple_of(8)
    }

    fn remember(&mut self, env: Env) {
        self.remember_with(env, FxHashMap::default());
    }

    fn remember_with(&mut self, env: Env, memo: FxHashMap<T, u64>) {
        let models = self.cands.iter().filter(|c| c.seed.is_none()).count();
        if models >= MAX_MODELS {
            // Drop the least recently useful model (they are kept most-recent-first).
            let last = self.cands.iter().rposition(|c| c.seed.is_none()).expect("a model");
            self.cands.remove(last);
        }
        self.cands.insert(0, Candidate { env, memo, seed: None });
    }

    /// Look for a candidate assignment under which every assumption holds and `goal` does
    /// not.  Such an assignment is a genuine counterexample: terms are evaluated with their
    /// exact semantics, memory is a function of (snapshot, address) by construction, and
    /// bytes read from read-only memory are forced to the image's contents.
    fn try_candidates(&mut self, tm: &Terms, assumptions: &[T], goal: T) -> Option<Env> {
        // Symbols and loads in the cone of the query.
        self.marks.start(tm.len());
        let mut seen = 0usize;
        let mut stack: Vec<T> = assumptions.to_vec();
        stack.push(goal);
        let mut syms: Vec<(u32, u8)> = Vec::new();
        let mut loads: Vec<(T, u32, T)> = Vec::new();
        let mut hard = 0usize;
        while let Some(t) = stack.pop() {
            if !self.marks.insert(t) {
                continue;
            }
            seen += 1;
            match tm.node(t) {
                Node::Sym(id) => syms.push((*id, tm.width(t))),
                Node::Load(m, a) => loads.push((t, *m, *a)),
                _ => {}
            }
            if matches!(tm.node(t), Node::Mul(..) | Node::UDiv(..) | Node::SDiv(..)) {
                hard += 1;
            }
            Self::push_children(tm.node(t), &mut stack);
            if seen > 200_000 {
                return None;
            }
        }
        let probe_now = self.probe_now();
        let (rom, index) = self.rom_index.select(&self.rom, self.shared_rom.as_deref());
        let rom_byte = |addr: u64| -> Option<u8> { index.byte(rom, addr) };
        // (One table for the evaluations of each assignment tried below, emptied for each.)
        let mut memo: FxHashMap<T, u64> = FxHashMap::default();
        let mut found = None;
        // Candidates under which every assumption holds and only the goal does too.
        let mut near: Vec<usize> = Vec::new();
        'cands: for (ci, c) in self.cands.iter_mut().enumerate() {
            if let Some(seed) = c.seed {
                for &(id, w) in &syms {
                    c.env.syms.entry(id).or_insert_with(|| seed_value(seed, id, w));
                }
            }
            // Make the bytes these loads read agree with read-only memory.  Changing a byte
            // can move the address of another load, so repeat until nothing changes.
            if !rom.is_empty() && !loads.is_empty() {
                let mut stable = false;
                for _ in 0..4 {
                    let mut changed = false;
                    for &(t, m, a) in &loads {
                        if m >= crate::sym::UNINIT_EPOCH {
                            continue;
                        }
                        let base = tm.eval_in(a, &c.env, &mut c.memo);
                        let amask = crate::term::mask(tm.width(a));
                        for i in 0..(tm.width(t) / 8) as u64 {
                            let addr = base.wrapping_add(i) & amask;
                            if let Some(actual) = rom_byte(addr)
                                && c.env.mem.get(&(m, addr)).copied().unwrap_or(0) != actual
                            {
                                c.env.mem.insert((m, addr), actual);
                                changed = true;
                            }
                        }
                    }
                    if !changed {
                        stable = true;
                        break;
                    }
                    c.memo.clear();
                }
                if !stable {
                    c.memo.clear();
                    continue 'cands;
                }
            }
            for &a in assumptions {
                if tm.eval_in(a, &c.env, &mut c.memo) & 1 == 0 {
                    continue 'cands;
                }
            }
            if tm.eval_in(goal, &c.env, &mut c.memo) & 1 == 0 {
                found = Some((ci, c.env.clone()));
                break;
            }
            near.push(ci);
        }
        // A goal that two values differ (`!(x - y == c)`, as when an object of the source is
        // about to be identified with a place in the binary's frame, see `can_bind`): a model
        // whose symbol `x` is moved to where the equality holds may still satisfy every
        // assumption.  Such an assignment is checked as every candidate is (the read-only
        // bytes forced, every assumption and the goal evaluated exactly), so whether it is
        // a counterexample does not depend on how it was made.
        if found.is_none()
            && let Some((lhs, wants, targets)) = Self::rebind_targets(tm, goal)
        {
            let w = tm.width(lhs);
            let m = crate::term::mask(w);
            for ci in 0..self.cands.len() {
                for (&(x, id, cx), &c) in targets.iter().flat_map(|t| wants.iter().map(move |c| (t, c))) {
                    let base = &mut self.cands[ci];
                    let now = tm.eval_in(x, &base.env, &mut base.memo);
                    let lv = tm.eval_in(lhs, &base.env, &mut base.memo);
                    // lhs = cx*x + rest, and cx is its own inverse (1 or -1).
                    let rest = lv.wrapping_sub(cx.wrapping_mul(now)) & m;
                    let want = cx.wrapping_mul(c.wrapping_sub(rest)) & m;
                    if want == now {
                        continue;
                    }
                    let mut env = base.env.clone();
                    env.syms.insert(id, want);
                    memo.clear();
                    if !rom.is_empty() && !Self::fix_rom(tm, &loads, &mut env, &mut memo, &rom_byte) {
                        continue;
                    }
                    if assumptions.iter().all(|&a| tm.eval_in(a, &env, &mut memo) & 1 == 1)
                        && tm.eval_in(goal, &env, &mut memo) & 1 == 0
                    {
                        self.remember_with(env.clone(), std::mem::take(&mut memo));
                        return Some(env);
                    }
                }
            }
        }
        // A product or quotient is where the solver struggles to find a model, and where a
        // question is mostly about how large a value is (whether a multiplication overflows):
        // a candidate that satisfies the path but not the question may do so with one of
        // its symbols of another size (see `sample_values`).  Each such assignment is checked
        // as every candidate is (the read-only bytes forced, every assumption and the goal
        // evaluated exactly), so whether it is a counterexample does not depend on how it was
        // made.
        if found.is_none() && hard > 0 && !self.cands.is_empty() {
            // (Candidates under which every assumption holds; failing those, the ones under
            // which most do.)
            if near.is_empty() {
                let mut held: Vec<(usize, usize)> = (0..self.cands.len())
                    .map(|ci| {
                        let c = &mut self.cands[ci];
                        let n = assumptions
                            .iter()
                            .filter(|&&a| tm.eval_in(a, &c.env, &mut c.memo) & 1 == 1)
                            .count();
                        (usize::MAX - n, ci)
                    })
                    .collect();
                held.sort_unstable();
                near = held.into_iter().map(|h| h.1).collect();
            }
            let mut tries = (NEAR_EFFORT / seen.max(1)).min(4096);
            'near: for &ci in near.iter().take(2) {
                for &(id, w) in &syms {
                    let now = self.cands[ci].env.syms.get(&id).copied().unwrap_or(0);
                    for &v in sample_values(w) {
                        if v == now {
                            continue;
                        }
                        if tries == 0 {
                            break 'near;
                        }
                        tries -= 1;
                        let mut env = self.cands[ci].env.clone();
                        env.syms.insert(id, v);
                        memo.clear();
                        if !rom.is_empty() && !Self::fix_rom(tm, &loads, &mut env, &mut memo, &rom_byte) {
                            continue;
                        }
                        // (The goal first: it is what the candidate failed.)
                        if tm.eval_in(goal, &env, &mut memo) & 1 == 0
                            && assumptions.iter().all(|&a| tm.eval_in(a, &env, &mut memo) & 1 == 1)
                        {
                            self.remember_with(env.clone(), std::mem::take(&mut memo));
                            return Some(env);
                        }
                    }
                }
            }
        }
        // Nothing known fits: probe a few more pseudo-random assignments, sized by the cone.
        if found.is_none() && !syms.is_empty() && hard > 0 && probe_now {
            // Multiplications and divisions are where the solver struggles to find models and
            // where evaluating is cheapest by comparison; elsewhere the solver is as quick.
            let probes = (200_000 / seen.max(1)).min(256) as u32;
            self.probe_tries += 1;
            self.probe_round = self.probe_round.wrapping_add(1);
            'probes: for k in 0..probes {
                let seed = SEEDS + self.probe_round.wrapping_mul(64).wrapping_add(k);
                let mut env = Env::default();
                for &(id, w) in &syms {
                    env.syms.insert(id, seed_value(seed, id, w));
                }
                memo.clear();
                if !loads.is_empty() {
                    let mut stable = false;
                    for _ in 0..4 {
                        let mut changed = false;
                        for &(t, m, a) in &loads {
                            let base = tm.eval_in(a, &env, &mut memo);
                            let amask = crate::term::mask(tm.width(a));
                            // Memory other than read-only data gets pseudo-random values, like
                            // the symbols (a structure passed by pointer is as much an input as
                            // a register): the value of the whole load, so that a field is
                            // small, negative or a power of two as a symbol would be.
                            let key = (m as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ base;
                            let value = seed_value(seed, (key ^ (key >> 32)) as u32, tm.width(t));
                            for i in 0..(tm.width(t) / 8) as u64 {
                                let addr = base.wrapping_add(i) & amask;
                                let rom_val = if m >= crate::sym::UNINIT_EPOCH {
                                    None
                                } else {
                                    rom_byte(addr)
                                };
                                if let Some(actual) = rom_val {
                                    if env.mem.get(&(m, addr)).copied().unwrap_or(0) != actual {
                                        env.mem.insert((m, addr), actual);
                                        changed = true;
                                    }
                                } else if let std::collections::hash_map::Entry::Vacant(slot) = env.mem.entry((m, addr))
                                {
                                    slot.insert((value >> (8 * i)) as u8);
                                    changed = true;
                                }
                            }
                        }
                        if !changed {
                            stable = true;
                            break;
                        }
                        memo.clear();
                    }
                    if !stable {
                        continue 'probes;
                    }
                }
                for &a in assumptions {
                    if tm.eval_in(a, &env, &mut memo) & 1 == 0 {
                        continue 'probes;
                    }
                }
                if tm.eval_in(goal, &env, &mut memo) & 1 == 0 {
                    // Keep it: later queries on this path are likely to accept it too.  The
                    // symbols it does not mention read as zero from now on, consistently.
                    self.probe_hits += 1;
                    self.remember_with(env.clone(), std::mem::take(&mut memo));
                    return Some(env);
                }
            }
        }
        let (ci, env) = found?;
        // Most recently useful first.
        let c = self.cands.remove(ci);
        self.cands.insert(0, c);
        Some(env)
    }

    /// For a goal on a linear term and a constant (`lhs == c`, `lhs <u c`, `c <u lhs`, or the
    /// negation of one): `lhs`, values of it for which the goal is false, and the symbols `x`
    /// of `lhs` taken once or negated (`lhs = cx*x + rest`, `cx` 1 or -1), newest first, at
    /// most two: the ones a candidate may be moved along to make the goal false (see
    /// `try_candidates`).
    #[allow(clippy::type_complexity)]
    fn rebind_targets(tm: &Terms, goal: T) -> Option<(T, Vec<u64>, Vec<(T, u32, u64)>)> {
        let (atom, pos) = match *tm.node(goal) {
            Node::Not(e) => (e, false),
            _ => (goal, true),
        };
        let (lhs, wants) = match *tm.node(atom) {
            Node::Eq(l, r) => {
                let c = tm.as_const(r)?;
                let m = crate::term::mask(tm.width(l));
                // Equal is false one off; unequal is false at c.
                (l, if pos { vec![c.wrapping_add(1) & m] } else { vec![c] })
            }
            Node::Ult(l, r) if tm.as_const(r).is_some() => {
                let c = tm.as_const(r)?;
                // l < c is false at c; l >= c is false below c.
                if !pos && c == 0 {
                    return None;
                }
                (l, if pos { vec![c] } else { vec![c - 1, 0] })
            }
            Node::Ult(l, r) if tm.as_const(l).is_some() => {
                let c = tm.as_const(l)?;
                let m = crate::term::mask(tm.width(r));
                // c < r is false at c; r <= c is false above c.
                if !pos && c >= m {
                    return None;
                }
                (r, if pos { vec![c] } else { vec![c + 1, m] })
            }
            _ => return None,
        };
        let w = tm.width(lhs);
        if w > 64 {
            return None;
        }
        let m = crate::term::mask(w);
        let mut out: Vec<(T, u32, u64)> = match tm.node(lhs) {
            Node::Sym(id) => vec![(lhs, *id, 1)],
            Node::Sum(ts, _) => ts
                .iter()
                .filter(|&&(_, k)| k == 1 || k == m)
                .filter_map(|&(t, k)| match tm.node(t) {
                    Node::Sym(id) => Some((t, *id, k)),
                    _ => None,
                })
                .collect(),
            _ => return None,
        };
        out.sort_by_key(|p| std::cmp::Reverse(p.0));
        out.truncate(2);
        (!out.is_empty()).then_some((lhs, wants, out))
    }

    /// Make the bytes the loads read agree with read-only memory under `env` (changing a byte
    /// can move the address of another load, so a few rounds): false if it does not settle.
    fn fix_rom(
        tm: &Terms,
        loads: &[(T, u32, T)],
        env: &mut Env,
        memo: &mut FxHashMap<T, u64>,
        rom_byte: &dyn Fn(u64) -> Option<u8>,
    ) -> bool {
        for _ in 0..4 {
            let mut changed = false;
            for &(t, m, a) in loads {
                if m >= crate::sym::UNINIT_EPOCH {
                    continue;
                }
                let base = tm.eval_in(a, env, memo);
                let amask = crate::term::mask(tm.width(a));
                for i in 0..(tm.width(t) / 8) as u64 {
                    let addr = base.wrapping_add(i) & amask;
                    if let Some(actual) = rom_byte(addr)
                        && env.mem.get(&(m, addr)).copied().unwrap_or(0) != actual
                    {
                        env.mem.insert((m, addr), actual);
                        changed = true;
                    }
                }
            }
            if !changed {
                return true;
            }
            memo.clear();
        }
        false
    }

    /// Does range reasoning alone (see `ranges`) show that the assumptions imply the goal?
    /// Never when certifying: such answers come with no proof for the checker.
    pub fn ranges_imply(&mut self, tm: &Terms, assumptions: &[T], goal: T) -> bool {
        self.checker.is_none() && !no_ranges() && crate::ranges::implies(tm, &mut self.ranges, assumptions, goal)
    }

    /// How two accesses relate by range reasoning alone (see `ranges::overlap`); never known
    /// when certifying (the reasoning comes with no proof for the checker).
    pub fn ranges_overlap(
        &mut self,
        tm: &Terms,
        assumptions: &[T],
        a: (T, u32),
        b: (T, u32),
    ) -> crate::ranges::Overlap {
        if self.checker.is_some() || no_ranges() || tm.width(a.0) != tm.width(b.0) {
            return crate::ranges::Overlap::Unknown;
        }
        crate::ranges::overlap(tm, &mut self.ranges, assumptions, a, b)
    }

    /// [`Prover::prove`] with at most `conflicts` conflicts for the solver; an answer it gives
    /// up on is not remembered (the question may be asked again with the full budget).
    pub fn prove_capped(&mut self, tm: &mut Terms, assumptions: &[T], goal: T, conflicts: u64) -> Verdict {
        let capped = conflicts.min(self.budget);
        let full = std::mem::replace(&mut self.budget, capped);
        let v = self.prove(tm, assumptions, goal);
        self.budget = full;
        if matches!(v, Verdict::Unknown) {
            let mut key: Vec<T> = assumptions.iter().copied().filter(|&a| !tm.is_true(a)).collect();
            key.sort_unstable();
            key.dedup();
            self.cache.remove(&(key, goal));
        }
        v
    }

    /// Can all `conds` hold at once?  None if the solver gave up.
    pub fn satisfiable(&mut self, tm: &mut Terms, conds: &[T]) -> Option<bool> {
        let f = tm.fals();
        match self.prove(tm, conds, f) {
            Verdict::Proved => Some(false),
            Verdict::Refuted(_) => Some(true),
            Verdict::Unknown => None,
        }
    }

    /// Forget the queries the solver gave up on, so that they are tried again (after the
    /// budget was raised).
    pub fn forget_unknown(&mut self) {
        self.cache.retain(|_, v| !matches!(v, Verdict::Unknown));
    }

    /// Bound the solver's total effort: `prop_limit` propagations over all queries, and a
    /// wall-clock safety net.  Queries that run into either come back `Unknown`.
    pub fn set_limits(&mut self, prop_limit: u64, deadline: Option<std::time::Instant>) {
        self.prop_limit = prop_limit;
        self.sat.prop_limit = prop_limit;
        self.sat.deadline = deadline;
    }

    /// Start again with a solver that holds no circuit yet, configured as this one (checked,
    /// certified), its effort so far and the certification record carried over.  Every
    /// question asked of a solver pays for propagating through the circuits of all the terms
    /// asked about before; after a stage of work whose questions are done with, the next
    /// stage's are as cheap as if it came first (and those it asks again are answered from
    /// what was kept).  The answers are those of any solver.
    pub fn renew(&mut self) {
        let mut fresh = Prover::build(self.checked, self.checker.is_some());
        fresh.take_rom(self);
        fresh.budget = self.budget;
        fresh.no_candidates = self.no_candidates;
        fresh.cert = std::mem::take(&mut self.cert);
        // The answers given so far are kept: each is about terms (which keep their numbers)
        // and holds whatever the solver; those given up on are asked again.
        fresh.cache = std::mem::take(&mut self.cache);
        fresh.cache.retain(|_, v| !matches!(v, Verdict::Unknown));
        fresh.absorb(self);
        fresh.set_limits(self.prop_limit, self.sat.deadline);
        fresh.refills = self.refills;
        fresh.refilled_at = self.refilled_at;
        *self = fresh;
    }

    /// Count the effort another prover spent (one used for a while in this one's place) as
    /// this one's: the work measured by `counters` goes on from where it was plus that.
    pub fn absorb(&mut self, other: &Prover) {
        let (q, s, c, p) = other.counters();
        self.queries += q;
        self.sat_calls += s;
        self.extra_conflicts += c;
        self.extra_props += p;
    }

    /// `absorb` for the effort `other` spent since its counters read `since` (a prover used
    /// in this one's place more than once).
    pub(crate) fn absorb_since(&mut self, other: &Prover, since: (u64, u64, u64, u64)) {
        let (q, s, c, p) = other.counters();
        self.queries += q - since.0;
        self.sat_calls += s - since.1;
        self.extra_conflicts += c - since.2;
        self.extra_props += p - since.3;
    }

    /// As if the circuits had just outgrown `CIRCUIT_CAP` (for tests: filling a solver
    /// takes gigabytes).
    #[cfg(test)]
    fn fill_up(&mut self) {
        self.overflow = true;
    }

    /// Has the solver grown past its cap on circuits (every question since is unknown)?
    pub(crate) fn overflowed(&self) -> bool {
        self.overflow
    }

    /// (queries, SAT calls, conflicts, propagations) so far.
    pub fn counters(&self) -> (u64, u64, u64, u64) {
        let (c, _, p) = self.sat.stats();
        (
            self.queries,
            self.sat_calls,
            c + self.extra_conflicts,
            p + self.extra_props,
        )
    }

    pub fn stats(&self) -> String {
        let (c, d, p) = self.sat.stats();
        format!(
            "{} queries, {} SAT calls, {} vars, {} clauses, {} conflicts, {} decisions, {} propagations",
            self.queries,
            self.sat_calls,
            self.sat.num_vars(),
            self.sat.num_clauses(),
            c,
            d,
            p
        )
    }
}

/// Is every element of `a` in `b` (both sorted)?
fn sorted_subset(a: &[T], b: &[T]) -> bool {
    let mut rest = b.iter();
    a.iter().all(|x| rest.by_ref().any(|y| y == x))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leading_zero_tree_matches_highest_set_bit_for_every_width() {
        for width in 1..=64 {
            let mut tm = Terms::new();
            let x = tm.sym("x", width);
            let mut expected = tm.konst(width, u64::from(width));
            for i in 0..width {
                let bit = tm.extract(x, i, 1);
                let count = tm.konst(width, u64::from(width - i - 1));
                expected = tm.ite(bit, count, expected);
            }
            let actual = tm.clz(x);
            let goal = tm.eq(actual, expected);
            assert!(
                matches!(Prover::new().prove(&mut tm, &[], goal), Verdict::Proved),
                "width {width}"
            );
        }
    }

    #[test]
    fn shared_rom_survives_solver_changes() {
        let mut p = Prover::new();
        let shared = std::sync::Arc::new(SharedRom::new(vec![(0x100, vec![3, 4]), (0x101, vec![9, 8])]));
        p.shared_rom = Some(shared.clone());
        let mut other = Prover::new();
        other.take_rom(&mut p);
        assert!(p.rom_empty());
        other.renew();
        p.take_rom(&mut other);
        assert!(other.rom_empty());
        assert!(p.rom.is_empty());
        assert!(std::sync::Arc::ptr_eq(p.shared_rom.as_ref().unwrap(), &shared));
        assert_eq!(p.rom_value(0x101), Some(4));
        assert_eq!(p.rom_value(0x102), Some(8));
        assert_eq!(p.rom_value(0x103), None);

        let mut tm = Terms::new();
        let a = tm.sym("a", 32);
        let addr = tm.konst(32, 0x101);
        let at = tm.eq(a, addr);
        let l = tm.load(0, a, 1);
        for (byte, expected) in [(4, true), (9, false)] {
            let k = tm.konst(8, byte);
            let goal = tm.eq(l, k);
            match p.prove(&mut tm, &[at], goal) {
                Verdict::Proved => assert!(expected),
                Verdict::Refuted(env) => {
                    assert!(!expected);
                    assert_eq!(env.mem.get(&(0, 0x101)), Some(&4));
                }
                Verdict::Unknown => panic!("expected a definite result"),
            }
        }
    }

    /// The index of read-only memory reads every byte as walking the list does (the first
    /// entry that holds it), with entries apart, adjacent, empty, overlapping, at the top of
    /// the address space, and after the list changed.
    #[test]
    fn rom_index_reads_as_the_list() {
        let walk = |rom: &[(u32, Vec<u8>)], a: u64| {
            let a = u32::try_from(a).ok()?;
            rom.iter()
                .find_map(|(base, d)| d.get(a.checked_sub(*base)? as usize).copied())
        };
        let lists: Vec<Vec<(u32, Vec<u8>)>> = vec![
            vec![],
            vec![
                (0x100, vec![1, 2, 3]),
                (0x103, vec![4]),
                (0x200, vec![]),
                (0x80, vec![5, 6]),
            ],
            vec![(0x100, vec![1, 2, 3, 4]), (0x102, vec![7, 8, 9])],
            vec![(u32::MAX - 1, vec![1, 2]), (0, vec![3])],
            vec![(0x10, vec![9; 8]), (0x10, vec![8; 2])],
        ];
        // And lists of entries placed at random, many overlapping.
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let mut random: Vec<Vec<(u32, Vec<u8>)>> = Vec::new();
        for _ in 0..200 {
            let n = next(12) as usize;
            random.push(
                (0..n)
                    .map(|_| {
                        let len = next(40) as usize;
                        (next(0x200) as u32, (0..len).map(|_| next(256) as u8).collect())
                    })
                    .collect(),
            );
        }
        let mut index = RomIndex::default();
        for rom in lists.iter().chain(lists.iter().rev()).chain(&random) {
            index.refresh(rom);
            for a in (0..0x210u64).chain(u32::MAX as u64 - 3..u32::MAX as u64 + 3) {
                assert_eq!(index.byte(rom, a), walk(rom, a), "{rom:?} at {a:#x}");
            }
        }
    }

    /// In a solver much bigger than a query, the query is decided on its own circuits, and its
    /// model read and refined on its own inputs (`Prover::cone`): a load from read-only memory
    /// is still pinned to the image's byte (the counterexample is genuine, the proof found),
    /// and the inputs of circuits blasted for other queries stay out of the model.
    #[test]
    fn focused_models_read_on_the_query_inputs() {
        for (byte, refuted) in [(7u8, true), (5u8, false)] {
            let mut tm = Terms::new();
            let mut p = Prover::new();
            p.no_candidates = true;
            p.rom = vec![(0x100, vec![byte, 1, 2, 3])];
            let mut others = Vec::new();
            for i in 0..40 {
                let u = tm.sym(&format!("u{i}"), 32);
                let v = tm.sym(&format!("v{i}"), 32);
                let uv = tm.mul(u, v);
                let l = tm.load(0, u, 1);
                p.blast(&mut tm, uv);
                p.blast(&mut tm, l);
                others.extend([u, v]);
            }
            assert!(p.sat.num_vars() as usize >= FOCUS_MIN_VARS);
            let a = tm.sym("a", 32);
            let k = tm.konst(32, 0x100);
            let at = tm.eq(a, k);
            let l = tm.load(0, a, 1);
            let five = tm.konst(8, 5);
            let goal = tm.eq(l, five);
            match p.prove(&mut tm, &[at], goal) {
                Verdict::Refuted(env) => {
                    assert!(refuted);
                    let Node::Sym(id) = *tm.node(a) else { unreachable!() };
                    assert_eq!(env.syms.get(&id), Some(&0x100));
                    assert_eq!(env.mem.get(&(0, 0x100)), Some(&byte));
                    for &o in &others {
                        let Node::Sym(id) = *tm.node(o) else { unreachable!() };
                        assert!(!env.syms.contains_key(&id), "{} in the model", tm.show(o));
                    }
                }
                Verdict::Proved => assert!(!refuted),
                Verdict::Unknown => panic!("unknown"),
            }
        }
    }

    fn valid(tm: &mut Terms, p: &mut Prover, g: T) -> bool {
        matches!(p.prove(tm, &[], g), Verdict::Proved)
    }

    /// The goal `(x ^ y) + 2*(x & y) == x + y` and the prover's verdict on it.
    fn adder_identity(tm: &mut Terms, p: &mut Prover, width: u8) -> Verdict {
        let x = tm.sym("x", width);
        let y = tm.sym("y", width);
        let xo = tm.xor(x, y);
        let an = tm.and(x, y);
        let an2 = tm.scale(an, 2);
        let lhs = tm.add(xo, an2);
        let rhs = tm.add(x, y);
        let g = tm.eq(lhs, rhs);
        p.prove(tm, &[], g)
    }

    /// A proof is reused for a question with the assumptions it used among others, and only
    /// then (`Prover::proved`). A certified proof must cover the smaller set too.
    #[test]
    fn proofs_reused_from_their_cores() {
        for certify in [false, true] {
            check_proof_reuse(Prover::configured(false, certify));
        }
    }

    fn check_proof_reuse(mut p: Prover) {
        let mut tm = Terms::new();
        let (x, y, z) = (tm.sym("x", 32), tm.sym("y", 32), tm.sym("z", 32));
        let one = tm.konst(32, 1);
        let zero = tm.konst(32, 0);
        let xl = tm.and(x, one);
        let a = tm.eq(xl, zero);
        let xy = tm.mul(x, y);
        let xyl = tm.and(xy, one);
        let goal = tm.eq(xyl, zero);
        let three = tm.konst(32, 3);
        let b = tm.eq(z, three);
        let nine = tm.konst(32, 9);
        let c = tm.ult(z, nine);
        assert!(matches!(p.prove(&mut tm, &[a, b], goal), Verdict::Proved));
        let hits = p.core_hits;
        let checks = p.cert.checked;
        assert!(matches!(p.prove(&mut tm, &[c, a], goal), Verdict::Proved));
        assert_eq!(p.core_hits, hits + 1);
        if p.checker.is_some() {
            assert!(checks > 0 && p.cert.failure.is_none());
            assert_eq!(p.cert.checked, checks);
        }
        assert!(matches!(p.prove(&mut tm, &[b, c], goal), Verdict::Refuted(_)));
        let odd = tm.not(a);
        assert!(matches!(p.prove(&mut tm, &[odd, b], goal), Verdict::Refuted(_)));
    }

    /// A model moved along a symbol to where two values meet (see `rebind_targets`) is a
    /// counterexample only where it satisfies every assumption: an object that can sit at the
    /// place is shown to, and one whose alignment or distance from another pointer rules the
    /// place out is still proved apart.
    #[test]
    fn rebound_candidates() {
        let mut tm = Terms::new();
        let mut p = Prover::new();
        let sp = tm.sym("SP0", 32);
        let x = tm.sym("&f.buf", 32);
        let q = tm.sym("q", 32);
        let low = |tm: &mut Terms, t: T, v: u64| {
            let l = tm.extract(t, 0, 2);
            let k = tm.konst(2, v);
            tm.eq(l, k)
        };
        let (xa, spa) = (low(&mut tm, x, 0), low(&mut tm, sp, 0));
        // x is 64 bytes or more away from q.
        let d = tm.sub(x, q);
        let d = tm.add_const(d, 63);
        let k127 = tm.konst(32, 127);
        let near = tm.ult(d, k127);
        let far = tm.not(near);
        let at = tm.add_const(sp, (-8i64) as u64);
        let goal = tm.ne(x, at);
        // A model of the assumptions for the candidates to start from.
        let f = tm.fals();
        assert!(matches!(p.prove(&mut tm, &[xa, spa, far], f), Verdict::Refuted(_)));
        let calls = p.sat_calls;
        match p.prove(&mut tm, &[xa, spa, far], goal) {
            Verdict::Refuted(env) => {
                let mut memo = FxHashMap::default();
                for a in [xa, spa, far] {
                    assert_eq!(tm.eval_in(a, &env, &mut memo), 1);
                }
                assert_eq!(tm.eval_in(goal, &env, &mut memo), 0);
            }
            v => panic!("{v:?}"),
        }
        assert_eq!(p.sat_calls, calls, "found among the candidates");
        // Misaligned for the object, or too close to q: proved apart.
        let spm = low(&mut tm, sp, 2);
        assert!(matches!(p.prove(&mut tm, &[xa, spm], goal), Verdict::Proved));
        let atq = tm.add_const(q, 8);
        let here = tm.eq(sp, atq);
        assert!(matches!(p.prove(&mut tm, &[xa, spa, far, here], goal), Verdict::Proved));
    }

    /// The values `rebind_targets` offers make each form of goal false, and the goals that
    /// hold whatever the symbol is are still proved.
    #[test]
    fn rebind_values_falsify() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 32);
        let y = tm.sym("y", 32);
        let lhs = tm.sub(x, y);
        let mut goals = Vec::new();
        for c in [0u64, 1, 7, 0xffff_ffff] {
            let k = tm.konst(32, c);
            let (e, lt, gt) = (tm.eq(lhs, k), tm.ult(lhs, k), tm.ult(k, lhs));
            for g in [e, lt, gt] {
                goals.push(g);
                goals.push(tm.not(g));
            }
        }
        let mut shapes = 0;
        for g in goals {
            let Some((l, wants, targets)) = Prover::rebind_targets(&tm, g) else {
                continue;
            };
            shapes += 1;
            assert!(!targets.is_empty());
            for v in wants {
                // l is x - y (or its negation): y = 0, x = v (or -v) gives l == v.
                let mut env = Env::default();
                let Node::Sym(xi) = *tm.node(x) else { unreachable!() };
                let mut memo = FxHashMap::default();
                env.syms.insert(xi, v);
                if tm.eval_in(l, &env, &mut memo) != v {
                    env.syms.insert(xi, v.wrapping_neg() & 0xffff_ffff);
                    memo.clear();
                }
                assert_eq!(tm.eval_in(l, &env, &mut memo), v);
                assert_eq!(tm.eval_in(g, &env, &mut memo), 0, "{} at {v:#x}", tm.show(g));
            }
        }
        assert!(shapes >= 12, "{shapes}");
        // Every value of x - y satisfies x - y <= 0xffffffff: nothing to move to, and proved.
        let mut p = Prover::new();
        let all = tm.konst(32, 0xffff_ffff);
        let g = tm.ult(all, lhs);
        let g = tm.not(g);
        let f = tm.fals();
        let _ = p.prove(&mut tm, &[], f);
        assert!(matches!(p.prove(&mut tm, &[], g), Verdict::Proved));
    }

    /// A solver whose circuits outgrew the cap does not give up on every question after:
    /// the next one is decided in a fresh solver, true and false alike, and what was
    /// answered before stays answered (issue #127: whether a function's solver had filled up
    /// before a question decided its verdict).  Within a budget counted in questions: not a
    /// solver that filled up after a few questions only, and not more than `MAX_REFILLS`
    /// times.
    #[test]
    fn full_solver_is_renewed_for_the_next_question() {
        let mut tm = Terms::new();
        let mut p = Prover::configured(false, false);
        let x = tm.sym("x", 16);
        let y = tm.sym("y", 16);
        let xo = tm.xor(x, y);
        let an = tm.and(x, y);
        let an2 = tm.scale(an, 2);
        let lhs = tm.add(xo, an2);
        let rhs = tm.add(x, y);
        let right = tm.eq(lhs, rhs);
        // (Questions answered from what was kept, as a solver answers many before it fills.)
        let busy = |p: &mut Prover, tm: &mut Terms| {
            for _ in 0..REFILL_MIN_QUESTIONS {
                assert!(matches!(p.prove(tm, &[], right), Verdict::Proved));
            }
        };
        busy(&mut p, &mut tm);
        p.fill_up();
        assert!(p.overflowed());
        let one = tm.konst(16, 1);
        let off = tm.add(rhs, one);
        let wrong = tm.eq(lhs, off);
        assert!(matches!(p.prove(&mut tm, &[], wrong), Verdict::Refuted(_)));
        assert!(!p.overflowed());
        busy(&mut p, &mut tm);
        p.fill_up();
        let small = tm.ult(x, one);
        let rhs2 = tm.add(y, x);
        let right2 = tm.eq(lhs, rhs2);
        assert!(matches!(p.prove(&mut tm, &[small], right2), Verdict::Proved));
        // The same through `satisfiable` and `prove_capped`.
        busy(&mut p, &mut tm);
        p.fill_up();
        let ne = tm.not(right);
        assert_eq!(p.satisfiable(&mut tm, &[ne]), Some(false));
        busy(&mut p, &mut tm);
        p.fill_up();
        let wrong2 = tm.eq(rhs2, off);
        assert!(matches!(
            p.prove_capped(&mut tm, &[], wrong2, 1000),
            Verdict::Refuted(_)
        ));
        // Full again after a question or two: questions this large would fill a fresh solver
        // again, so it stays full, and gives up on what it was not asked before (a stage's
        // `renew` does not reset the count).
        p.fill_up();
        p.renew();
        p.fill_up();
        let xo3 = tm.xor(y, x);
        let lhs3 = tm.add(xo3, an2);
        let unseen = tm.eq(lhs3, rhs2);
        assert!(matches!(p.prove(&mut tm, &[], unseen), Verdict::Unknown));
        assert!(p.overflowed());
        assert!(matches!(p.prove(&mut tm, &[], right), Verdict::Unknown));
        // And at most `MAX_REFILLS` times over a prover's life.
        let mut p = Prover::configured(false, false);
        busy(&mut p, &mut tm);
        for _ in 0..MAX_REFILLS {
            p.fill_up();
            assert!(matches!(p.prove(&mut tm, &[], right), Verdict::Proved));
            busy(&mut p, &mut tm);
        }
        p.fill_up();
        assert!(matches!(p.prove(&mut tm, &[], right), Verdict::Unknown));
    }

    /// A renewed solver keeps the answers already given (they are about terms, whatever the
    /// solver), and answers new questions, true or false, as any solver does.
    #[test]
    fn renewed_solver_keeps_answers() {
        let mut tm = Terms::new();
        let mut p = Prover::configured(false, false);
        let x = tm.sym("x", 16);
        let y = tm.sym("y", 16);
        let xo = tm.xor(x, y);
        let an = tm.and(x, y);
        let an2 = tm.scale(an, 2);
        let lhs = tm.add(xo, an2);
        let rhs = tm.add(x, y);
        let right = tm.eq(lhs, rhs);
        let one = tm.konst(16, 1);
        let off = tm.add(rhs, one);
        let wrong = tm.eq(lhs, off);
        assert!(matches!(p.prove(&mut tm, &[], right), Verdict::Proved));
        assert!(matches!(p.prove(&mut tm, &[], wrong), Verdict::Refuted(_)));
        p.renew();
        let spent = p.counters();
        assert!(matches!(p.prove(&mut tm, &[], right), Verdict::Proved));
        assert!(matches!(p.prove(&mut tm, &[], wrong), Verdict::Refuted(_)));
        // (answered from what was kept: no SAT call, no propagation)
        let now = p.counters();
        assert_eq!((now.1, now.3), (spent.1, spent.3));
        // Questions not asked before, decided afresh: the same with an assumption, and a
        // mutant of it.
        let small = tm.ult(x, one);
        let rhs2 = tm.add(y, x);
        let right2 = tm.eq(lhs, rhs2);
        assert!(matches!(p.prove(&mut tm, &[small], right2), Verdict::Proved));
        let xo2 = tm.or(x, y);
        let lhs2 = tm.add(xo2, an2);
        let wrong2 = tm.eq(lhs2, rhs);
        assert!(matches!(p.prove(&mut tm, &[], wrong2), Verdict::Refuted(_)));
        assert!(p.counters().3 > now.3);
    }

    /// Results that differ at most in which NaN they are, because one side applied an
    /// identity (x * 1 = x, signs out of products) on a path where the other could not.
    #[test]
    fn floating_point_identities_modulo_nan() {
        use crate::fp;
        let mut tm = Terms::new();
        let mut p = Prover::configured(false, true);
        let (s0, s1, r0) = (tm.sym("s0", 32), tm.sym("s1", 32), tm.sym("r0", 32));
        let one = tm.konst(32, 1);
        let is1 = tm.eq(r0, one);
        let k = fp::from_int(&mut tm, r0, false, 32);
        let p1 = fp::fmul(&mut tm, s1, k);
        let p2 = fp::fmul(&mut tm, s0, p1);
        let src = fp::fneg(&mut tm, p2);
        let ns0 = fp::fneg(&mut tm, s0);
        let x = tm.ite(is1, ns0, s0);
        let bin = fp::fmul(&mut tm, s1, x);
        let g = fp::same_value(&mut tm, src, bin);
        let v = p.prove(&mut tm, &[is1], g);
        if let Verdict::Refuted(env) = &v {
            let mut memo = Default::default();
            panic!(
                "refuted: src {:#x} bin {:#x} {:?}",
                tm.eval(src, env, &mut memo),
                tm.eval(bin, env, &mut memo),
                env.syms
            );
        }
        assert!(matches!(v, Verdict::Proved), "{v:?}");
        // Bit-exact, the same goal is not provable (a signalling NaN is quieted).
        let e = tm.eq(src, bin);
        assert!(!matches!(p.prove(&mut tm, &[is1], e), Verdict::Proved));
    }

    /// A byte sum by exclusive or, in order on one side and over four accumulators on the
    /// other (gcc -O3 unrolling `c ^= *p++`): equal by the term rules, whatever the solver
    /// could do with parity.  Mutants of the regrouped side must not be taken as equal.
    #[test]
    fn regrouped_exclusive_or_sums() {
        let mut tm = Terms::new();
        let mut p = Prover::configured(false, true);
        let bytes: Vec<T> = (0..36).map(|i| tm.sym(&format!("b{i}"), 8)).collect();
        let k = tm.konst(8, 0x5a);
        let mut src = k;
        for &b in &bytes {
            src = tm.xor(src, b);
        }
        let src = tm.zext(src, 32);
        // Four accumulators, the last byte added after the loop as a zero-extended word.
        let regroup = |tm: &mut Terms, bytes: &[T], extra: Option<T>, last_ext: fn(&mut Terms, T) -> T| {
            let mut acc = [tm.konst(8, 0); 4];
            for (i, &b) in bytes[..35].iter().enumerate() {
                acc[i % 4] = tm.xor(b, acc[i % 4]);
            }
            let k = tm.konst(8, 0x5a);
            let a01 = tm.xor(acc[0], acc[1]);
            let a23 = tm.xor(acc[2], acc[3]);
            let mut all = tm.xor(a23, a01);
            all = tm.xor(all, k);
            if let Some(e) = extra {
                all = tm.xor(all, e);
            }
            let wide = tm.zext(all, 32);
            let last = last_ext(tm, bytes[35]);
            tm.xor(last, wide)
        };
        let zext = |tm: &mut Terms, t: T| tm.zext(t, 32);
        let sext = |tm: &mut Terms, t: T| tm.resize(t, 32, true);
        let bin = regroup(&mut tm, &bytes, None, zext);
        let g = tm.eq(src, bin);
        assert!(tm.is_true(g), "regrouped sum not recognised");
        assert!(valid(&mut tm, &mut p, g));
        // A byte twice (it cancels), a byte replaced, a sign extension: not equal.
        let twice = regroup(&mut tm, &bytes, Some(bytes[3]), zext);
        let other = tm.sym("other", 8);
        let replaced = regroup(&mut tm, &bytes, Some(other), zext);
        let signed = regroup(&mut tm, &bytes, None, sext);
        for (what, m) in [("twice", twice), ("replaced", replaced), ("signed", signed)] {
            let g = tm.eq(src, m);
            assert!(!tm.is_true(g), "{what}: taken as equal");
            assert!(!valid(&mut tm, &mut p, g), "{what}: proved equal");
        }
    }

    #[test]
    fn certified_answers() {
        let mut tm = Terms::new();
        let mut p = Prover::configured(false, true);
        assert!(matches!(adder_identity(&mut tm, &mut p, 32), Verdict::Proved));
        assert!(p.cert.checked > 0 && p.cert.failure.is_none(), "{:?}", p.cert);
        assert!(matches!(adder_identity(&mut tm, &mut p, 24), Verdict::Proved));
        assert!(p.cert.checked > 1 && p.cert.failure.is_none(), "{:?}", p.cert);
    }

    #[test]
    fn certify_division_by_a_table_entry() {
        let mut tm = Terms::new();
        let mut p = Prover::configured(false, true);
        p.rom = vec![(0x100, vec![2, 3, 4])];
        let n = tm.sym("n", 32);
        let index = tm.sym("index", 32);
        let at = tm.add_const(index, 0x100);
        let byte = tm.load(0, at, 1);
        let d = tm.zext(byte, 32);
        let three = tm.konst(32, 3);
        let left = tm.udiv(n, d);
        let right = tm.udiv(n, three);
        let goal = tm.eq(left, right);
        let one = tm.konst(32, 1);
        let fixed = tm.eq(index, one);
        assert!(matches!(p.prove_capped(&mut tm, &[fixed], goal, 200), Verdict::Proved));
        assert!(p.cert.checked > 0 && p.cert.failure.is_none());
        let two = tm.konst(32, 2);
        let other = tm.eq(index, two);
        assert!(matches!(p.prove(&mut tm, &[other], goal), Verdict::Refuted(_)));
        assert!(matches!(p.prove(&mut tm, &[], goal), Verdict::Refuted(_)));
    }

    #[test]
    fn rejected_certificate_is_unknown() {
        let mut tm = Terms::new();
        let mut p = Prover::configured(false, true);
        // A checker that has not seen the clauses so far rejects the next proof: the answer
        // must not be `Proved`, and the failure must be recorded.
        p.sat.take_proof();
        let v = adder_identity(&mut tm, &mut p, 32);
        assert!(matches!(v, Verdict::Unknown), "{v:?}");
        assert!(p.cert.failure.is_some());
        assert_eq!(p.cert.checked, 0);
        // Nothing later is certified either.
        let v = adder_identity(&mut tm, &mut p, 16);
        assert!(matches!(v, Verdict::Unknown), "{v:?}");
    }

    #[test]
    fn arithmetic_identities() {
        let mut tm = Terms::new();
        let mut p = Prover::new();
        let x = tm.sym("x", 32);
        let y = tm.sym("y", 32);
        // (x ^ y) + 2*(x & y) == x + y
        let xo = tm.xor(x, y);
        let an = tm.and(x, y);
        let an2 = tm.scale(an, 2);
        let lhs = tm.add(xo, an2);
        let rhs = tm.add(x, y);
        let g = tm.eq(lhs, rhs);
        assert!(valid(&mut tm, &mut p, g));
        // x - y == x + ~y + 1 is settled by the normaliser or the solver.
        let ny = tm.not(y);
        let s = tm.add(x, ny);
        let s = tm.add_const(s, 1);
        let d = tm.sub(x, y);
        let g = tm.eq(s, d);
        assert!(valid(&mut tm, &mut p, g));
        // x < y is not valid, and the counterexample really is one.
        let g = tm.ult(x, y);
        match p.prove(&mut tm, &[], g) {
            Verdict::Refuted(env) => assert_eq!(tm.eval(g, &env, &mut std::collections::HashMap::new()), 0),
            v => panic!("expected refutation, got {v:?}"),
        }
    }

    #[test]
    fn division_and_shifts() {
        let mut tm = Terms::new();
        let mut p = Prover::new();
        // (x / y) * y <= x when y != 0 (8 bits: multiplier reasoning is hard for SAT)
        let x8 = tm.sym("x8", 8);
        let y8 = tm.sym("y8", 8);
        let q = tm.udiv(x8, y8);
        let qy = tm.mul(q, y8);
        let z = tm.konst(8, 0);
        let nz = tm.ne(y8, z);
        let le = tm.ule(qy, x8);
        let v = p.prove(&mut tm, &[nz], le);
        assert!(matches!(v, Verdict::Proved), "{v:?}");
        let x = tm.sym("x", 16);
        // x / 8 == x >> 3
        let c8 = tm.konst(16, 8);
        let d = tm.udiv(x, c8);
        let s = tm.lshr_c(x, 3);
        let g = tm.eq(d, s);
        assert!(valid(&mut tm, &mut p, g));
        // signed: -32768 / -1 == -32768 under the ARM convention
        let a = tm.konst(16, 0x8000);
        let b = tm.konst(16, 0xffff);
        let d = tm.sdiv(a, b);
        assert_eq!(tm.as_const(d), Some(0x8000));
        // variable shifts: (x << n) >> n == x & (0xffff >> n) for n < 16
        let n = tm.sym("n", 16);
        let c16 = tm.konst(16, 16);
        let inr = tm.ult(n, c16);
        let l = tm.shl(x, n);
        let l = tm.lshr(l, n);
        let ones = tm.konst(16, 0xffff);
        let m = tm.lshr(ones, n);
        let r = tm.and(x, m);
        let g = tm.eq(l, r);
        assert!(matches!(p.prove(&mut tm, &[inr], g), Verdict::Proved));
    }

    /// Loading many unknown addresses must not allocate every pair of
    /// address comparisons before the prover has even received a query.
    #[test]
    fn many_loads_defer_quadratic_address_comparisons() {
        let mut tm = Terms::new();
        let mut p = Prover::new();
        let mut loads = Vec::new();
        for i in 0..512 {
            let a = tm.sym(&format!("address{i}"), 32);
            let byte = tm.load(0, a, 1);
            p.blast(&mut tm, byte);
            loads.push((a, byte));
        }
        assert!(!p.overflow && p.sat.num_vars() < 150_000);
        assert!(p.sat.num_clauses() < 300_000);
        // One of the earliest bytes, two from the deferred region.
        p.no_candidates = true;
        for (a, b) in [(0, 511), (510, 511)] {
            let same = tm.eq(loads[a].0, loads[b].0);
            let equal = tm.eq(loads[a].1, loads[b].1);
            assert!(matches!(p.prove(&mut tm, &[same], equal), Verdict::Proved));
            let Verdict::Refuted(env) = p.prove(&mut tm, &[], equal) else {
                panic!("unrelated bytes")
            };
            assert!(p.genuine(&tm, &[], equal, &env));
        }
    }

    #[test]
    fn deferred_loads_compare_overlaps_and_keep_snapshots_apart() {
        for certify in [false, true] {
            let mut tm = Terms::new();
            let mut p = Prover::configured(true, certify);
            p.no_candidates = true;
            for i in 0..EAGER_BYTES {
                let a = tm.konst(32, i as u64);
                let l = tm.load(0, a, 1);
                p.blast(&mut tm, l);
            }
            let a = tm.sym("base", 32);
            let b = tm.sym("index", 16);
            let narrow = tm.load(0, b, 1);
            let other = tm.load(1, b, 1);
            let word = tm.load(0, a, 4);
            let high = tm.extract(word, 24, 8);
            let a3 = tm.add_const(a, 3);
            let wide = tm.zext(b, 32);
            let same = tm.eq(a3, wide);
            let goal = tm.eq(high, narrow);
            assert!(matches!(p.prove(&mut tm, &[same], goal), Verdict::Proved));
            if certify {
                assert!(p.cert.checked > 0 && p.cert.failure.is_none());
            }
            let changed = tm.eq(high, other);
            let Verdict::Refuted(env) = p.prove(&mut tm, &[same], changed) else {
                panic!("separate snapshots")
            };
            assert!(p.genuine(&tm, &[same], changed, &env));
            // The implication learned for the first question must allow
            // different byte values at different addresses.
            let Verdict::Refuted(env) = p.prove(&mut tm, &[], goal) else {
                panic!("unrelated bytes")
            };
            assert!(p.genuine(&tm, &[], goal, &env));
            p.renew();
            assert!(!p.deferred_loads);
            assert!(matches!(p.prove(&mut tm, &[same], goal), Verdict::Proved));
        }
    }

    #[test]
    fn memory_consistency() {
        let mut tm = Terms::new();
        let mut p = Prover::new();
        let a = tm.sym("a", 32);
        let b = tm.sym("b", 32);
        let la = tm.load(0, a, 4);
        let lb = tm.load(0, b, 4);
        let same = tm.eq(a, b);
        let g = tm.eq(la, lb);
        assert!(matches!(p.prove(&mut tm, &[same], g), Verdict::Proved));
        assert!(matches!(p.prove(&mut tm, &[], g), Verdict::Refuted(_)));
        // Overlapping loads: byte 1 of load32(a) is load8(a + 1).
        let a1 = tm.add_const(a, 1);
        let l1 = tm.load(0, a1, 1);
        let ex = tm.extract(la, 8, 8);
        assert_eq!(l1, ex);
    }

    /// Mutants of the memory constraints (see `load_byte`): bytes read at addresses that
    /// may differ are never proved equal, and bytes read at equal addresses always are,
    /// whatever the form of the addresses (some bits constant, other widths, offsets).
    #[test]
    fn memory_consistency_forms() {
        let mut tm = Terms::new();
        let mut p = Prover::new();
        let a = tm.sym("a", 32);
        let b = tm.sym("b", 32);
        let m = tm.konst(32, !3);
        let (am, bm) = (tm.and(a, m), tm.and(b, m));
        let (la, lb) = (tm.load(0, am, 1), tm.load(0, bm, 1));
        let g = tm.eq(la, lb);
        let same = tm.eq(am, bm);
        assert!(matches!(p.prove(&mut tm, &[same], g), Verdict::Proved));
        assert!(matches!(p.prove(&mut tm, &[], g), Verdict::Refuted(_)));
        let differ = tm.ne(a, b);
        assert!(matches!(p.prove(&mut tm, &[differ], g), Verdict::Refuted(_)));
        // Equal under the assumption, with other loads in between.
        let a3 = tm.add_const(a, 3);
        let b3 = tm.add_const(b, 3);
        let (x, y) = (tm.load(0, a3, 1), tm.load(0, b3, 1));
        let _ = tm.load(0, b, 2);
        let gxy = tm.eq(x, y);
        let ab = tm.eq(a, b);
        assert!(matches!(p.prove(&mut tm, &[ab], gxy), Verdict::Proved));
        assert!(matches!(p.prove(&mut tm, &[differ], gxy), Verdict::Refuted(_)));
        // Addresses of different widths are compared zero-extended.
        let c = tm.sym("c", 16);
        let cz = tm.zext(c, 32);
        let (lc, lcz) = (tm.load(1, c, 1), tm.load(1, cz, 1));
        let gc = tm.eq(lc, lcz);
        assert!(matches!(p.prove(&mut tm, &[], gc), Verdict::Proved));
        let (ld, la1) = (tm.load(1, a, 1), tm.load(1, c, 1));
        let gd = tm.eq(ld, la1);
        assert!(matches!(p.prove(&mut tm, &[], gd), Verdict::Refuted(_)));
        let az = tm.eq(a, cz);
        assert!(matches!(p.prove(&mut tm, &[az], gd), Verdict::Proved));
        // Addresses that differ in a constant bit are never the same.
        let one = tm.konst(32, 1);
        let a1 = tm.or(am, one);
        let (l0, l1) = (tm.load(2, am, 1), tm.load(2, a1, 1));
        let g01 = tm.eq(l0, l1);
        assert!(matches!(p.prove(&mut tm, &[], g01), Verdict::Refuted(_)));
    }

    #[test]
    fn evaluator_agrees_with_solver() {
        // For random small terms, the solver's model must evaluate consistently.
        let mut tm = Terms::new();
        let mut p = Prover::new();
        let x = tm.sym("x", 8);
        let y = tm.sym("y", 8);
        let ops: Vec<T> = {
            let mut v = vec![x, y];
            let s = tm.add(x, y);
            let m = tm.mul(x, y);
            let d = tm.sdiv(x, y);
            let u = tm.udiv(x, y);
            let sh = tm.shl(x, y);
            let sr = tm.ashr(x, y);
            let lr = tm.lshr(x, y);
            let c = tm.clz(x);
            v.extend([s, m, d, u, sh, sr, lr, c]);
            v
        };
        for (i, &a) in ops.iter().enumerate() {
            for &b in &ops[i + 1..] {
                let g = tm.eq(a, b);
                if let Verdict::Refuted(env) = p.prove(&mut tm, &[], g) {
                    let mut memo = std::collections::HashMap::new();
                    assert_ne!(
                        tm.eval(a, &env, &mut memo),
                        tm.eval(b, &env, &mut memo),
                        "{} vs {}",
                        tm.show(a),
                        tm.show(b)
                    );
                }
            }
        }
        // Exhaustively compare evaluator and solver on one op pair via the solver proving
        // a tautology that depends on division semantics: sdiv(x, 1) == x.
        let one = tm.konst(8, 1);
        let d = tm.sdiv(x, one);
        assert_eq!(d, x);
        let neg1 = tm.konst(8, 0xff);
        let d = tm.sdiv(x, neg1);
        let n = tm.neg(x);
        let g = tm.eq(d, n);
        assert!(valid(&mut tm, &mut p, g));
    }

    /// Does the solver show `t == v` where the assumptions pin every symbol?  (The circuits
    /// against the evaluator.)
    fn solved(tm: &mut Terms, p: &mut Prover, pins: &[T], t: T, v: u64) -> bool {
        let k = tm.konst(tm.width(t), v);
        let g = tm.eq(t, k);
        matches!(p.prove(tm, pins, g), Verdict::Proved)
    }

    /// Quotients (the restoring division circuit, see `udiv_rem`), remainders (`a - (a / b) * b`
    /// from that circuit's remainder, see `quotient_times_divisor`) and signed ones, on every
    /// pair of 4-bit operands, divisor zero included, and by every 4-bit constant.
    #[test]
    fn division_circuits_exhaustively() {
        let mut tm = Terms::new();
        let mut p = Prover::new();
        p.no_candidates = true;
        let x = tm.sym("x", 4);
        let y = tm.sym("y", 4);
        let ops = [tm.udiv(x, y), tm.urem(x, y), tm.sdiv(x, y), tm.srem(x, y)];
        for a in 0..16u64 {
            for b in 0..16u64 {
                let (ka, kb) = (tm.konst(4, a), tm.konst(4, b));
                let pins = [tm.eq(x, ka), tm.eq(y, kb)];
                let env = Env {
                    syms: [(0, a), (1, b)].into_iter().collect(),
                    ..Default::default()
                };
                for &op in &ops {
                    let v = tm.eval(op, &env, &mut std::collections::HashMap::new());
                    assert!(solved(&mut tm, &mut p, &pins, op, v), "{} at x={a} y={b}", tm.show(op));
                    assert!(
                        !solved(&mut tm, &mut p, &pins, op, (v + 1) & 15),
                        "{} at x={a} y={b}",
                        tm.show(op)
                    );
                }
            }
        }
        // By a constant divisor (the equation, see `udiv_rem`).
        for b in 0..16u64 {
            let kb = tm.konst(4, b);
            let ops = [tm.udiv(x, kb), tm.urem(x, kb), tm.sdiv(x, kb), tm.srem(x, kb)];
            for a in 0..16u64 {
                let ka = tm.konst(4, a);
                let pins = [tm.eq(x, ka)];
                let env = Env {
                    syms: [(0, a)].into_iter().collect(),
                    ..Default::default()
                };
                for &op in &ops {
                    let v = tm.eval(op, &env, &mut std::collections::HashMap::new());
                    assert!(solved(&mut tm, &mut p, &pins, op, v), "{} at x={a}", tm.show(op));
                    assert!(
                        !solved(&mut tm, &mut p, &pins, op, (v + 1) & 15),
                        "{} at x={a}",
                        tm.show(op)
                    );
                }
            }
        }
    }

    /// A 64-bit product of extended words takes its low half from the 32-bit product of the
    /// same words (see `narrow_product`): its value is still the product, and the low half
    /// of `zext(u) * zext(u)` is the normaliser's `u * u` (a chain of factors when u is a
    /// product itself) without a search.
    #[test]
    fn wide_products_share_the_narrow_one() {
        let mut tm = Terms::new();
        let mut p = Prover::new();
        p.no_candidates = true;
        let x = tm.sym("x", 32);
        let y = tm.sym("y", 32);
        let n = tm.sym("n", 31);
        let forms = {
            let (zx, zy) = (tm.zext(x, 64), tm.zext(y, 64));
            let (sn, zn) = (tm.sext(n, 64), tm.zext(n, 64));
            [tm.mul(zx, zy), tm.mul(sn, sn), tm.mul(zx, sn), tm.mul(zn, sn)]
        };
        let mut rng = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        for _ in 0..12 {
            let (a, b, c) = (next() & 0xffff_ffff, next() & 0xffff_ffff, next() & 0x7fff_ffff);
            let (ka, kb, kc) = (tm.konst(32, a), tm.konst(32, b), tm.konst(31, c));
            let pins = [tm.eq(x, ka), tm.eq(y, kb), tm.eq(n, kc)];
            let env = Env {
                syms: [(0, a), (1, b), (2, c)].into_iter().collect(),
                ..Default::default()
            };
            for &f in &forms {
                let v = tm.eval(f, &env, &mut std::collections::HashMap::new());
                assert!(solved(&mut tm, &mut p, &pins, f, v), "{}", tm.show(f));
                assert!(!solved(&mut tm, &mut p, &pins, f, v ^ 1 << 40), "{}", tm.show(f));
                assert!(!solved(&mut tm, &mut p, &pins, f, v ^ 1 << 3), "{}", tm.show(f));
            }
        }
        // The low half of zext(u) * zext(u) is u * u for u = x * x, in a few conflicts.
        let u = tm.mul(x, x);
        let zu = tm.zext(u, 64);
        let wide = tm.mul(zu, zu);
        let low = tm.extract(wide, 0, 32);
        let sq = tm.mul(u, u);
        let g = tm.eq(low, sq);
        let v = p.prove_capped(&mut tm, &[], g, 50);
        assert!(matches!(v, Verdict::Proved), "{v:?}");
    }

    /// Facts about a product of an input the question does not mention: a candidate's value
    /// for that input, pinned, leaves the solver an easy question (see `pinned_hard_inputs`),
    /// and a candidate changed one input at a time to another size meets a band of values
    /// (see `sample_values`).  Neither turns a valid goal into a counterexample.
    #[test]
    fn models_of_facts_about_products() {
        let mut tm = Terms::new();
        let mut p = Prover::new();
        let r1 = tm.sym("r1", 32);
        let r2 = tm.sym("r2", 32);
        let op = tm.sym("op", 8);
        let x = tm.extract(r1, 1, 31);
        let (x32, x64) = (tm.sext(x, 32), tm.sext(x, 64));
        let sq = tm.mul(x64, x64);
        let lo = tm.mul(x32, x32);
        let lo64 = tm.sext(lo, 64);
        let fits = tm.eq(sq, lo64);
        let cube = tm.mul(lo, x32);
        let cube64 = tm.mul(lo64, x64);
        let cube_lo = tm.sext(cube, 64);
        let cube_fits = tm.eq(cube64, cube_lo);
        let not_cube_fits = tm.not(cube_fits);
        let odd = tm.extract(r1, 0, 1);
        let k15 = tm.konst(8, 0x15);
        let opk = tm.eq(op, k15);
        // x * x fits, x * x * x does not: |x| in 1291..=46340.
        let facts = vec![odd, opk, fits, not_cube_fits];
        // The facts can hold: x * x * x fits is not a consequence.
        assert!(matches!(p.prove(&mut tm, &facts[..3], cube_fits), Verdict::Refuted(_)));
        let r2b = tm.extract(r2, 2, 1);
        let nr2b = tm.not(r2b);
        for goal in [r2b, nr2b] {
            match p.prove(&mut tm, &facts, goal) {
                Verdict::Refuted(env) => {
                    let mut memo = std::collections::HashMap::new();
                    for &f in &facts {
                        assert_eq!(tm.eval(f, &env, &mut memo), 1, "{}", tm.show(f));
                    }
                    assert_eq!(tm.eval(goal, &env, &mut memo), 0);
                }
                v => panic!("expected a counterexample, got {v:?}"),
            }
        }
        // Valid under those facts: x is not 0 (nor any value whose cube fits).
        let zero = tm.konst(31, 0);
        let nz = tm.ne(x, zero);
        assert!(matches!(p.prove(&mut tm, &facts, nz), Verdict::Proved));
    }
}
