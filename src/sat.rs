//! CDCL SAT solver.
//!
//! A compact, incremental, MiniSat-style conflict-driven clause-learning
//! solver with no external dependencies:
//!
//! * two-watched-literal propagation with blocker literals; a true
//!   blocker skips the clause without touching the arena;
//! * first-UIP conflict analysis with recursive (but iteratively implemented)
//!   learnt-clause minimisation;
//! * VSIDS variable activities on a binary heap, phase saving;
//! * Luby restarts;
//! * LBD/activity based learnt-clause database reduction, removal of
//!   clauses satisfied at level 0, and compaction of the clause arena;
//! * assumptions handled as the first decisions, so a call that fails
//!   because of its assumptions leaves the solver fully usable;
//! * optional proof logging (`enable_proof`): every clause added and every
//!   clause derived, with LRAT-style hints, for the independent checker in
//!   [`crate::certify`].
//!
//! Clauses live in one flat `Vec<u32>` arena. Layout of a clause at offset
//! `c`: `[len, flags, id, lit0, lit1, ..., (activity as f32 bits, learnt only)]`,
//! where `id` is the clause's identifier in the proof (0 without proof logging).

use crate::certify::{Step, Trace};

/// Literal: variable index v (0-based) with sign; encoded as 2*v + (negated as u32).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct Lit(pub u32);

impl Lit {
    /// Build the literal for `var`, negated if `negated` is set.
    #[inline]
    pub fn new(var: u32, negated: bool) -> Lit {
        Lit(var << 1 | negated as u32)
    }

    /// Variable index of this literal.
    #[inline]
    pub fn var(self) -> u32 {
        self.0 >> 1
    }

    /// True if this is the negative literal of its variable.
    #[inline]
    pub fn is_neg(self) -> bool {
        self.0 & 1 != 0
    }
}

impl std::ops::Not for Lit {
    type Output = Lit;
    #[inline]
    fn not(self) -> Lit {
        Lit(self.0 ^ 1)
    }
}

/// Outcome of a [`Solver::solve`] call.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SatResult {
    /// Satisfiable; a model is available through [`Solver::model_value`].
    Sat,
    /// Unsatisfiable (under the given assumptions).
    Unsat,
    /// The conflict budget was exhausted before an answer was found.
    Unknown,
}

/// "No clause" marker for reasons / conflicts.
const NO_REF: u32 = u32::MAX;
/// Flag set in a watcher's clause reference when the clause is binary.
const BIN: u32 = 1 << 31;
/// Number of header words before the literals of a clause.
const HDR: usize = 3;
/// Offset of the proof identifier in a clause's header.
const ID: usize = 2;
const F_LEARNT: u32 = 1;
const F_DELETED: u32 = 2;
const LBD_SHIFT: u32 = 3;
/// During a compaction, in the place of the flags of a clause that was moved (its copy has
/// them): a watcher was found for its first literal (and, the next bit, for its second),
/// and the clause is binary (see `Solver::collect_garbage`).
const MOVED_SEEN: u32 = 1;
const MOVED_BIN: u32 = 4;

/// Variable assignment values. A literal's value is `assigns[var] ^ sign`,
/// which is `V_TRUE`, `V_FALSE`, or something `>= V_UNDEF`.  An unassigned variable's byte
/// is `V_UNDEF` with its saved phase in bit 0 (set: it was last assigned false), so that
/// unassigning a variable writes the one byte that assigning it wrote.
const V_TRUE: u8 = 0;
const V_FALSE: u8 = 1;
const V_UNDEF: u8 = 2;

const VAR_DECAY: f64 = 0.95;
const CLA_DECAY: f32 = 0.999;
const RESTART_UNIT: u64 = 100;
const REDUCE_FIRST: u64 = 2000;
const REDUCE_INC: u64 = 300;

#[derive(Clone, Copy)]
struct Watcher {
    /// Arena offset of the clause, with `BIN` set for binary clauses.
    cref: u32,
    /// Some other literal of the clause (the other one, for binary clauses);
    /// if it is true the clause need not be visited.
    blocker: Lit,
}

impl Watcher {
    /// A binary watcher supplies both the implication and the conflict
    /// directly. Check the pair against its live clause before using it
    /// (#254). Either literal can be the one that just became false.
    #[inline]
    fn valid_binary(self, arena: &[u32], watched: Lit) -> bool {
        let c = (self.cref & !BIN) as usize;
        let Some(&[2, flags, _, a, b]) = arena.get(c..c + HDR + 2) else {
            return false;
        };
        flags & F_DELETED == 0 && ((watched.0 == a && self.blocker.0 == b) || (watched.0 == b && self.blocker.0 == a))
    }

    /// Fetch a nonbinary clause and put the watch being processed second.  None if the
    /// watcher is not of a clause that watches `watched`: looked at in release builds too,
    /// with proof logging on or off, and propagation stops there with what
    /// `Solver::invalid_watch` reports (never goes on past such a watcher).
    #[inline]
    fn literals(self, arena: &mut [u32], watched: Lit) -> Option<&mut [u32]> {
        let c = self.cref as usize;
        let start = c + HDR;
        let len = *arena.get(c)? as usize;
        // A sweep leaves the words of deleted clauses in the arena
        // until compaction. Never move a watch or propagate from them.
        if len < 3 || len > arena.len().saturating_sub(start) || arena[c + 1] & F_DELETED != 0 {
            return None;
        }
        if arena[start] == watched.0 {
            arena.swap(start, start + 1);
        } else if arena[start + 1] != watched.0 {
            return None;
        }
        Some(&mut arena[start..start + len])
    }

    /// Whether the watcher, in the list of `watched`, is of a clause that is there, is not
    /// deleted and has that literal among its first two.
    fn watches(self, arena: &[u32], watched: Lit) -> bool {
        let c = (self.cref & !BIN) as usize;
        let len = arena.get(c).map_or(0, |&len| len as usize);
        len >= 2
            && (len == 2) == (self.cref & BIN != 0)
            && len <= arena.len().saturating_sub(c + HDR)
            && arena[c + 1] & F_DELETED == 0
            && arena[c + HDR..c + HDR + 2].contains(&watched.0)
            && self.blocker != watched
            && arena[c + HDR..c + HDR + len].contains(&self.blocker.0)
    }

    /// During compaction the old length is a forwarding address. A
    /// blocker is usually the other watch. If that watch has moved,
    /// fetch the length from the copy and check the rest of the clause.
    fn valid_moved_blocker(self, words: &[u32], new: &[u32], watched: usize) -> bool {
        if self.blocker.0 == words[HDR + watched] {
            return false;
        }
        if self.blocker.0 == words[HDR + (1 - watched)] {
            return true;
        }
        let len = new[words[0] as usize] as usize;
        words[HDR + 2..HDR + len].contains(&self.blocker.0)
    }
}

/// Watchers a watch list holds without a heap allocation of its own.
const INLINE_WATCHERS: usize = 3;

/// The watchers of one literal, in the order they were added.  Most literals are watched by a
/// few clauses only: those lists live inside the list itself, so that the millions of them a
/// large circuit has cost no allocation each (to build, and to free with the solver).
///
/// (Three watchers inline make a list 32 bytes, aligned to 32: the list of a literal, which
/// propagation reads first of all, never straddles two cache lines.)
#[derive(Clone)]
#[repr(align(32))]
enum WatchList {
    Inline(u8, [Watcher; INLINE_WATCHERS]),
    Heap(Vec<Watcher>),
}

impl Default for WatchList {
    fn default() -> WatchList {
        WatchList::Inline(
            0,
            [Watcher {
                cref: 0,
                blocker: Lit(0),
            }; INLINE_WATCHERS],
        )
    }
}

impl std::ops::Deref for WatchList {
    type Target = [Watcher];
    #[inline]
    fn deref(&self) -> &[Watcher] {
        match self {
            WatchList::Inline(n, a) => &a[..*n as usize],
            WatchList::Heap(v) => v,
        }
    }
}

impl std::ops::DerefMut for WatchList {
    #[inline]
    fn deref_mut(&mut self) -> &mut [Watcher] {
        match self {
            WatchList::Inline(n, a) => &mut a[..*n as usize],
            WatchList::Heap(v) => v,
        }
    }
}

impl WatchList {
    /// Add `w` at the end.  A list that outgrows its inline room moves to the heap.
    #[inline(always)]
    fn push(&mut self, w: Watcher) {
        match self {
            WatchList::Inline(n, a) if (*n as usize) < INLINE_WATCHERS => {
                a[*n as usize] = w;
                *n += 1;
            }
            WatchList::Heap(v) => v.push(w),
            WatchList::Inline(..) => self.spill(w),
        }
    }

    /// `push` to a full inline list.
    #[inline(never)]
    fn spill(&mut self, w: Watcher) {
        if let WatchList::Inline(_, a) = self {
            let mut v = Vec::with_capacity(2 * INLINE_WATCHERS);
            v.extend_from_slice(a);
            v.push(w);
            *self = WatchList::Heap(v);
        }
    }

    /// Read the list's first bytes, to have them in the cache when the list is walked.
    #[inline(always)]
    fn warm(&self) -> usize {
        matches!(self, WatchList::Inline(..)) as usize
    }

    /// Keep the first `len` watchers.
    #[inline]
    fn truncate(&mut self, len: usize) {
        match self {
            WatchList::Inline(n, _) => *n = (*n).min(len as u8),
            WatchList::Heap(v) => v.truncate(len),
        }
    }

    /// Keep the watchers `keep` accepts, in their order.
    fn retain(&mut self, mut keep: impl FnMut(&Watcher) -> bool) {
        let mut j = 0;
        for i in 0..self.len() {
            let w = self[i];
            if keep(&w) {
                self[j] = w;
                j += 1;
            }
        }
        self.truncate(j);
    }
}

#[inline]
fn lit_val(assigns: &[u8], l: Lit) -> u8 {
    assigns[(l.0 >> 1) as usize] ^ (l.0 & 1) as u8
}

/// Bits of `Solver::allow`.
const PINNED: u8 = 1;
const FOCUS: u8 = 2;

/// Decision level and reason of an assigned variable.
#[derive(Clone, Copy)]
struct VarData {
    level: u32,
    /// The clause that implied it (`NO_REF` for a decision or a fact of level 0).
    reason: u32,
}

/// A variable's activity, and its positions in the solver's two heaps: side by side, as
/// bumping a variable and putting it back into the heaps read and write them all.
#[derive(Clone, Copy)]
struct VarAct {
    act: f64,
    /// Position in `Solver::heap`, `ABSENT` if not in it.
    pos: u32,
    /// Position in `Solver::focus`; outside it, `ABSENT` for a variable of the current
    /// `solve_focused` and `NOT_FOCUS` for every other one.
    fpos: u32,
}

const ABSENT: u32 = u32::MAX;
const NOT_FOCUS: u32 = u32::MAX - 1;

/// Where a heap keeps the position of each variable in it (a position at least the heap's
/// length: not in it).
trait Positions {
    fn get(&self, v: usize) -> u32;
    fn set(&mut self, v: usize, p: u32);
}

/// The positions in `Solver::heap`.
struct Main<'a>(&'a mut [VarAct]);

impl Positions for Main<'_> {
    #[inline(always)]
    fn get(&self, v: usize) -> u32 {
        self.0[v].pos
    }
    #[inline(always)]
    fn set(&mut self, v: usize, p: u32) {
        self.0[v].pos = p;
    }
}

/// The positions in `Solver::focus`.
struct Focus<'a>(&'a mut [VarAct]);

impl Positions for Focus<'_> {
    #[inline(always)]
    fn get(&self, v: usize) -> u32 {
        self.0[v].fpos
    }
    #[inline(always)]
    fn set(&mut self, v: usize, p: u32) {
        self.0[v].fpos = p;
    }
}

/// Max-heap of variables ordered by activity.  Each entry holds the variable's activity as
/// well (kept equal to the activity in `Solver::vars`), so that restoring the order reads the
/// entries themselves rather than the activities of variables all over memory.  The
/// positions of the variables in it are kept elsewhere (`Positions`), and every operation
/// is handed them.
#[derive(Default)]
struct VarHeap {
    heap: Vec<(f64, u32)>,
}

impl VarHeap {
    fn up(&mut self, pos: &mut impl Positions, mut i: usize) {
        let e = self.heap[i];
        while i > 0 {
            let parent = (i - 1) / 2;
            let p = self.heap[parent];
            if p.0 >= e.0 {
                break;
            }
            self.heap[i] = p;
            pos.set(p.1 as usize, i as u32);
            i = parent;
        }
        self.heap[i] = e;
        pos.set(e.1 as usize, i as u32);
    }

    fn down(&mut self, pos: &mut impl Positions, mut i: usize) {
        let e = self.heap[i];
        let n = self.heap.len();
        loop {
            let left = 2 * i + 1;
            // The greater child, the left one of two equal ones.  (Chosen by arithmetic
            // rather than a branch: which one it is is a coin toss a branch would mispredict.)
            let child = match self.heap.get(left..left + 2) {
                Some(&[l, r]) => left + (r.0 > l.0) as usize,
                _ if left < n => left,
                _ => break,
            };
            let c = self.heap[child];
            if c.0 <= e.0 {
                break;
            }
            self.heap[i] = c;
            pos.set(c.1 as usize, i as u32);
            i = child;
        }
        self.heap[i] = e;
        pos.set(e.1 as usize, i as u32);
    }

    /// Add `v`, whose activity is `act` and which is not in the heap.
    fn push(&mut self, pos: &mut impl Positions, v: u32, act: f64) {
        self.heap.push((act, v));
        self.up(pos, self.heap.len() - 1);
    }

    /// Restore heap order after the activity of `v` increased to `act`.
    fn increased(&mut self, pos: &mut impl Positions, v: u32, act: f64) {
        let p = pos.get(v as usize) as usize;
        if p < self.heap.len() {
            self.heap[p].0 = act;
            self.up(pos, p);
        }
    }

    /// Every activity was multiplied by `f`.
    fn rescale(&mut self, f: f64) {
        for e in &mut self.heap {
            e.0 *= f;
        }
    }

    /// Remove every variable (as popping them all would, without restoring the order at
    /// every step).
    fn clear(&mut self, pos: &mut impl Positions) {
        for &(_, v) in &self.heap {
            pos.set(v as usize, ABSENT);
        }
        self.heap.clear();
    }

    fn pop(&mut self, pos: &mut impl Positions) -> Option<u32> {
        let top = self.heap.first()?.1;
        let last = self.heap.pop().unwrap();
        pos.set(top as usize, ABSENT);
        if !self.heap.is_empty() {
            // (`down` sets the position of `last`.)
            self.heap[0] = last;
            self.down(pos, 0);
        }
        Some(top)
    }
}

/// Incremental CDCL SAT solver.
pub struct Solver {
    /// Self-checking mode: every clause ever added, kept so that answers can be checked
    /// independently of the search state (see `enable_checking`).
    log: Option<Vec<Vec<Lit>>>,
    /// Proof logging (see `enable_proof`): the steps not yet taken by `take_proof`.
    proof: Option<Trace>,
    /// Last proof identifier handed out (identifiers start at 1).
    next_id: u32,
    /// For a variable assigned at level 0 with proof logging on: the identifier of a unit
    /// clause asserting its value.
    unit_id: Vec<u32>,
    /// Identifier of the empty clause once one has been derived (0: none).
    empty_id: u32,
    /// Identifier of the clause justifying the last `Unsat` answer (0: none).
    final_id: u32,
    /// The assumptions the last `Unsat` answer rests on (see `core`).
    core: Vec<Lit>,
    /// Stop with `Unknown` once the total number of propagations reaches this value
    /// (a deterministic effort bound across calls).
    pub prop_limit: u64,
    /// Stop with `Unknown` after this instant (safety net; checked every few hundred conflicts).
    pub deadline: Option<std::time::Instant>,
    /// False once the clause set is known to be unsatisfiable.
    ok: bool,
    arena: Vec<u32>,
    /// Number of arena words occupied by deleted clauses.
    wasted: usize,
    clauses: Vec<u32>,
    learnts: Vec<u32>,
    /// `watches[l]` lists the clauses to visit when literal `l` becomes true
    /// (i.e. the clauses watching `!l`).
    watches: Vec<WatchList>,
    /// Value of each variable, and the saved phase of an unassigned one (see `V_UNDEF`).
    assigns: Vec<u8>,
    /// Decision level and reason of each assigned variable, side by side: assigning a
    /// variable writes both, and conflict analysis reads both.
    vardata: Vec<VarData>,
    /// Activity of each variable, and its positions in `heap` and `focus`.
    vars: Vec<VarAct>,
    /// The variables in order of activity.
    heap: VarHeap,
    var_inc: f64,
    cla_inc: f32,
    trail: Vec<Lit>,
    trail_lim: Vec<usize>,
    qhead: usize,
    // Scratch space for conflict analysis.
    seen: Vec<u8>,
    learnt_buf: Vec<Lit>,
    stack: Vec<(u32, Lit)>,
    toclear: Vec<Lit>,
    /// The watch lists (by literal) of the clauses deleted since the last sweep.
    swept: Vec<u32>,
    lbd_stamp: Vec<u32>,
    lbd_counter: u32,
    model: Vec<bool>,
    /// Variables the last `Sat` model left unassigned (see `solve_focused`).
    model_open: Vec<bool>,
    /// Per variable: bit 0, it is always open to propagation in a focused solve (`pin`); bit
    /// 1, it is a variable of the current `solve_focused` (open to propagation; decided on).
    allow: Vec<u8>,
    /// During `solve_focused`: its variables, in their own order of activity.  Empty otherwise.
    focus: VarHeap,
    focused: bool,
    // Statistics.
    conflicts: u64,
    decisions: u64,
    propagations: u64,
    // Database maintenance schedule.
    next_reduce: u64,
    reduce_first: u64,
    reduce_inc: u64,
    reductions: u64,
    simp_trail: usize,
    simp_next_props: u64,
    /// Compact the arena after every clause deletion (testing aid).
    always_gc: bool,
    /// A call that changes the search state is in progress: `solve`, or the propagation
    /// of a unit clause being added.  A call that unwound (a panic in it) leaves this
    /// set, and the solver is then not used again (see `usable`).
    in_call: bool,
    /// Compactions of the arena so far, and the count of conflicts at the last one, where
    /// the watches were last found whole (see `collect_garbage`).
    compactions: u64,
    compacted_at: u64,
    /// Debugging aid (`CVERIF_SAT_CHECK`): the whole state is checked (`state_error`)
    /// before and after every `solve`.
    check: bool,
    /// Debugging aid (`CVERIF_SAT_RECORD`): every call made to the solver, so that a broken
    /// state can be replayed (see `Record`).
    record: Option<Box<Record>>,
    /// Check the state (`state_error`) at every conflict and decision (testing aid).
    #[cfg(test)]
    paranoid: bool,
    /// In a replay, the count of conflicts at which the recorded run's clock stopped the solve
    /// (`Record::CLOCK`).
    #[cfg(test)]
    clock_at: Option<u64>,
    /// Minimise learnt clauses with `lit_redundant_classic` (tests compare the two).
    #[cfg(test)]
    classic_minimise: bool,
    /// Unwind from the search at the conflict of this count (tests).
    #[cfg(test)]
    unwind_at: Option<u64>,
}

/// Debugging aid: with `CVERIF_SAT_RECORD` set to a directory, every solver records the calls
/// made to it. Conflict analysis saves them before reporting a broken state. The solver
/// also saves them on drop if a call unwound or a panic unwinds past the solver.
#[derive(Default)]
struct Record {
    /// Cleared on the first save so unwinding does not write the same record twice.
    dir: Option<std::path::PathBuf>,
    /// The calls: a tag, then its numbers (`op`).
    ops: Vec<u32>,
    /// The last recorded list of variables for a focused solve, in `ops`.
    /// Refinements can repeat it even across calls to add clauses.
    focus: Option<std::ops::Range<usize>>,
}

impl Record {
    const NEW_VAR: u32 = 0;
    const ADD: u32 = 1;
    const PIN: u32 = 2;
    const SOLVE: u32 = 3;
    const FOCUSED: u32 = 4;
    const CHECKING: u32 = 5;
    const PROOF: u32 = 6;
    /// The wall-clock deadline stopped the solve just recorded, at this count of conflicts
    /// (the one input that is not a call: with it, a replay stops where the run stopped).
    const CLOCK: u32 = 7;
    /// The number of variables created with the opposite phase by the independent checker.
    const CHECK_VARS: u32 = 8;
    /// Release proof steps at the same point in replay as in the recorded search.
    const TAKE_PROOF: u32 = 9;
    /// Like FOCUSED, with the exact variable list of the previous focused call.
    const SAME_FOCUS: u32 = 10;

    fn start() -> Option<Box<Record>> {
        static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
        let dir = DIR
            .get_or_init(|| std::env::var_os("CVERIF_SAT_RECORD").map(Into::into))
            .as_ref()?;
        Some(Box::new(Record {
            dir: Some(dir.clone()),
            ..Default::default()
        }))
    }

    /// Append a call: `tag`, the 64-bit `nums`, then the count of `items` and the items.
    fn op(&mut self, tag: u32, nums: &[u64], items: impl IntoIterator<Item = u32>) {
        self.ops.push(tag);
        for &n in nums {
            self.ops.push(n as u32);
            self.ops.push((n >> 32) as u32);
        }
        let at = self.ops.len();
        self.ops.push(0);
        self.ops.extend(items);
        self.ops[at] = (self.ops.len() - at - 1) as u32;
    }

    /// Write the record to a new file of the directory; its path.
    fn save(&mut self) -> Option<std::path::PathBuf> {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        self.save_with_counter(&N)
    }

    fn save_with_counter(&mut self, counter: &std::sync::atomic::AtomicU32) -> Option<std::path::PathBuf> {
        use std::io::Write;
        let dir = self.dir.take()?;
        match self.write_record(&dir, counter) {
            Ok(path) => Some(path),
            Err(error) => {
                // This may run during unwinding. A bad destination or a
                // closed stderr must not replace the original solver error.
                let _ = writeln!(
                    std::io::stderr(),
                    "sat: cannot save SAT record in {}: {error}",
                    dir.display()
                );
                None
            }
        }
    }

    fn write_record(
        &self,
        dir: &std::path::Path,
        counter: &std::sync::atomic::AtomicU32,
    ) -> std::io::Result<std::path::PathBuf> {
        use std::io::Write;
        std::fs::create_dir_all(dir)?;
        // Another run with this PID may already have saved a failure here.
        let (path, file) = loop {
            let n = counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = dir.join(format!("sat-{}-{n}.rec", std::process::id()));
            match std::fs::File::create_new(&path) {
                Ok(file) => break (path, file),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        };
        // A record can be large. Avoid allocating a second copy during unwinding.
        let mut file = std::io::BufWriter::new(file);
        let result = self
            .ops
            .iter()
            .try_for_each(|word| file.write_all(&word.to_le_bytes()))
            .and_then(|()| file.flush());
        if let Err(error) = result {
            // Do not leave a partial sequence of calls for replay.
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(error);
        }
        Ok(path)
    }

    /// Make the recorded calls (the words of a file `save` wrote) on a new solver, and return
    /// it with the answers it gave.
    #[cfg(test)]
    fn replay(ops: &[u32], paranoid: bool) -> (Solver, Vec<SatResult>) {
        Self::replay_words(ops.iter().copied(), paranoid)
    }

    /// Replay a record one call at a time. A file can be much larger than
    /// the solver itself, especially on runs with many focused solves.
    #[cfg(test)]
    fn replay_words(words: impl Iterator<Item = u32>, paranoid: bool) -> (Solver, Vec<SatResult>) {
        fn word(words: &mut impl Iterator<Item = u32>) -> u32 {
            words.next().expect("truncated SAT record")
        }
        fn num(words: &mut impl Iterator<Item = u32>) -> u64 {
            u64::from(word(words)) | u64::from(word(words)) << 32
        }
        fn items<T>(words: &mut impl Iterator<Item = u32>, buf: &mut Vec<T>, f: impl Fn(u32) -> T) {
            buf.clear();
            for _ in 0..word(words) {
                buf.push(f(word(words)));
            }
        }
        let mut s = Solver::new();
        s.record = None;
        s.paranoid = paranoid;
        let mut out = Vec::new();
        let mut focus = None;
        let mut lits = Vec::new();
        let mut words = words.peekable();
        while let Some(tag) = words.next() {
            match tag {
                Self::NEW_VAR => {
                    s.new_var();
                }
                Self::ADD => {
                    items(&mut words, &mut lits, Lit);
                    s.add_clause(&lits);
                }
                Self::PIN => {
                    assert_eq!(word(&mut words), 1);
                    s.pin(word(&mut words));
                }
                Self::SOLVE | Self::FOCUSED | Self::SAME_FOCUS => {
                    let max = num(&mut words);
                    s.prop_limit = num(&mut words);
                    items(&mut words, &mut lits, Lit);
                    if tag == Self::FOCUSED {
                        items(&mut words, focus.get_or_insert_with(Vec::new), |v| v);
                    }
                    // (Where the clock stopped this solve, its record follows.)
                    s.clock_at = None;
                    if words.next_if_eq(&Self::CLOCK).is_some() {
                        s.clock_at = Some(num(&mut words));
                        assert_eq!(word(&mut words), 0);
                    }
                    out.push(if tag == Self::SOLVE {
                        s.solve(&lits, max)
                    } else {
                        s.solve_focused(&lits, max, focus.as_deref().expect("missing recorded focus"))
                    });
                }
                Self::CHECKING => s.enable_checking(),
                Self::CHECK_VARS => {
                    assert_eq!(word(&mut words), 1);
                    s.add_check_vars(word(&mut words));
                }
                Self::PROOF => s.enable_proof(),
                Self::TAKE_PROOF => {
                    s.take_proof();
                }
                _ => panic!("bad record"),
            }
        }
        (s, out)
    }
}

impl Drop for Solver {
    fn drop(&mut self) {
        let Some(record) = &mut self.record else {
            return;
        };
        // A caller can catch a panic and drop us later, when the thread
        // is no longer unwinding but the interrupted call is still marked.
        static ALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if self.in_call
            || std::thread::panicking()
            || *ALL.get_or_init(|| std::env::var_os("CVERIF_SAT_RECORD_ALL").is_some())
        {
            record.save();
        }
    }
}

/// Debugging aid: with `CVERIF_SAT_CHECK` set, every solver checks its whole state before
/// and after each solve, and reports the first solve around which it is broken (with
/// `CVERIF_SAT_RECORD`, the calls that led there are saved).  Each check walks every
/// clause and every watch list.
fn check_always() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CVERIF_SAT_CHECK").is_some())
}

impl Default for Solver {
    fn default() -> Solver {
        Solver::new()
    }
}

impl Solver {
    /// Create an empty solver with no variables and no clauses.
    pub fn new() -> Solver {
        Solver {
            ok: true,
            arena: Vec::new(),
            wasted: 0,
            clauses: Vec::new(),
            learnts: Vec::new(),
            watches: Vec::new(),
            assigns: Vec::new(),
            vardata: Vec::new(),
            vars: Vec::new(),
            heap: VarHeap::default(),
            var_inc: 1.0,
            cla_inc: 1.0,
            trail: Vec::new(),
            trail_lim: Vec::new(),
            qhead: 0,
            seen: Vec::new(),
            learnt_buf: Vec::new(),
            stack: Vec::new(),
            toclear: Vec::new(),
            swept: Vec::new(),
            lbd_stamp: Vec::new(),
            lbd_counter: 0,
            model: Vec::new(),
            model_open: Vec::new(),
            allow: Vec::new(),
            focus: VarHeap::default(),
            focused: false,
            conflicts: 0,
            decisions: 0,
            propagations: 0,
            log: None,
            proof: None,
            next_id: 0,
            unit_id: Vec::new(),
            empty_id: 0,
            final_id: 0,
            core: Vec::new(),
            prop_limit: u64::MAX,
            deadline: None,
            next_reduce: REDUCE_FIRST,
            reduce_first: REDUCE_FIRST,
            reduce_inc: REDUCE_INC,
            reductions: 0,
            simp_trail: 0,
            simp_next_props: 0,
            always_gc: false,
            in_call: false,
            compactions: 0,
            compacted_at: 0,
            check: check_always(),
            record: Record::start(),
            #[cfg(test)]
            paranoid: false,
            #[cfg(test)]
            clock_at: None,
            #[cfg(test)]
            classic_minimise: false,
            #[cfg(test)]
            unwind_at: None,
        }
    }

    /// Refuse to go on from the state a call that unwound left behind.
    ///
    /// A panic inside `solve` (a broken state found, a defect) leaves the search where it
    /// was: a decision level above 0 with its assignments on the trail, the watch list
    /// that was being walked with watchers twice or missing, the marks of a focused solve.
    /// Every entry point takes the state between calls for granted (level 0, every
    /// assignment a fact, the watches whole): a clause added after that would lose the
    /// literals that are false under the assignments of the search, and a later `Unsat`
    /// would be about other clauses than those given.  The prover keeps no solver past a
    /// verification that unwound; one that did is told here instead of being answered.
    #[inline]
    fn usable(&self) {
        if self.in_call {
            self.unwound();
        }
    }

    #[cold]
    #[inline(never)]
    fn unwound(&self) -> ! {
        panic!(
            "sat: the solver is used after a call to it unwound: its state is not one to go on from (decision \
             level {}, {} of {} trail literal(s) propagated, focused {}, {} conflict(s))",
            self.decision_level(),
            self.qhead,
            self.trail.len(),
            self.focused,
            self.conflicts
        )
    }

    /// `CVERIF_SAT_CHECK`: the whole state must be one CDCL can reach, `when` a solve.
    #[cold]
    #[inline(never)]
    fn checked(&mut self, when: &str) {
        if let Some(e) = self.state_error(true) {
            self.save_record();
            panic!(
                "sat: the state of the solver is broken {when} a solve ({} conflict(s), {} compaction(s), the last at \
                 conflict {}): {e}",
                self.conflicts, self.compactions, self.compacted_at
            );
        }
    }

    /// Create a fresh variable and return its index.
    pub fn new_var(&mut self) -> u32 {
        self.usable();
        if let Some(r) = &mut self.record {
            r.ops.push(Record::NEW_VAR);
        }
        self.add_var()
    }

    fn add_var(&mut self) -> u32 {
        let v = self.assigns.len() as u32;
        assert!(v < BIN, "too many variables");
        // (Saved phase: negative.)
        self.assigns.push(V_UNDEF | 1);
        self.vardata.push(VarData {
            level: 0,
            reason: NO_REF,
        });
        self.seen.push(0);
        self.unit_id.push(0);
        self.watches.push(WatchList::default());
        self.watches.push(WatchList::default());
        self.vars.push(VarAct {
            act: 0.0,
            pos: ABSENT,
            fpos: NOT_FOCUS,
        });
        self.heap.push(&mut Main(&mut self.vars), v, 0.0);
        self.allow.push(0);
        v
    }

    /// Number of variables created so far.
    pub fn num_vars(&self) -> u32 {
        self.assigns.len() as u32
    }

    /// Number of problem (non-learnt) clauses currently stored. Units and
    /// clauses already satisfied at the top level are not counted.
    pub fn num_clauses(&self) -> usize {
        self.clauses.len()
    }

    /// Cumulative `(conflicts, decisions, propagations)`.
    pub fn stats(&self) -> (u64, u64, u64) {
        (self.conflicts, self.decisions, self.propagations)
    }

    /// After `Sat`: value of a variable in the model (unassigned or unknown
    /// variables report false). Valid until the next `solve()`.
    pub fn model_value(&self, var: u32) -> bool {
        self.model.get(var as usize).copied().unwrap_or(false)
    }

    /// After `Sat`: does the model give the variable a value?  Only a model of
    /// `solve_focused` leaves variables open.
    pub fn model_has(&self, var: u32) -> bool {
        !self.model_open.get(var as usize).copied().unwrap_or(true)
    }

    fn ensure_var(&mut self, var: u32) {
        while self.num_vars() <= var {
            self.add_var();
        }
    }

    #[inline]
    fn val(&self, l: Lit) -> u8 {
        lit_val(&self.assigns, l)
    }

    #[inline]
    fn decision_level(&self) -> u32 {
        self.trail_lim.len() as u32
    }

    /// Add a clause. May be called at any time between `solve()` calls.
    /// Handles the empty clause, units, duplicate literals, tautologies and
    /// literals already assigned at level 0. Returns false if the formula is
    /// now known to be unsatisfiable (and stays so forever).
    pub fn add_clause(&mut self, lits: &[Lit]) -> bool {
        self.usable();
        debug_assert_eq!(self.decision_level(), 0);
        if let Some(r) = &mut self.record {
            r.op(Record::ADD, &[], lits.iter().map(|l| l.0));
        }
        if lits.len() <= 3 && self.log.is_none() && self.proof.is_none() && self.ok {
            return self.add_short(lits);
        }
        if let Some(log) = &mut self.log {
            log.push(lits.to_vec());
        }
        let mut id = 0;
        if self.proof.is_some() {
            id = self.new_id();
            self.log_step(Step::Input { id: id as u64, lits });
        }
        if !self.ok {
            return false;
        }
        let mut c = std::mem::take(&mut self.learnt_buf);
        c.clear();
        // (One literal at a time: a clause is a few literals the caller has just written, and
        // a block copy reads them back wider than they were stored, which stalls.)
        c.reserve(lits.len());
        for &l in lits {
            c.push(l);
        }
        c.sort_unstable();
        c.dedup();
        if let Some(&max) = c.last() {
            self.ensure_var(max.var());
        }
        // Drop false literals; detect satisfied clauses and tautologies
        // (after sorting, `x` and `!x` are adjacent).
        let mut satisfied = false;
        let mut j = 0;
        // Proof: the unit clauses of the literals dropped as false.
        let mut hints = Vec::new();
        for i in 0..c.len() {
            let l = c[i];
            let v = self.val(l);
            if v == V_TRUE || (j > 0 && c[j - 1] == !l) {
                satisfied = true;
                break;
            }
            if v != V_FALSE {
                c[j] = l;
                j += 1;
            } else if self.proof.is_some() {
                hints.push(self.unit_id[l.var() as usize] as u64);
            }
        }
        c.truncate(j);
        if self.proof.is_some() && (satisfied || !hints.is_empty()) {
            if !satisfied {
                // What is kept is the clause without its false literals.
                hints.push(id as u64);
                let short = self.new_id();
                self.log_step(Step::Derive {
                    id: short as u64,
                    lits: &c,
                    hints: &hints,
                });
                self.log_step(Step::Delete { id: id as u64 });
                id = short;
            } else {
                self.log_step(Step::Delete { id: id as u64 });
            }
        }
        if !satisfied {
            match c.len() {
                0 => {
                    self.ok = false;
                    self.empty_id = id;
                }
                1 => {
                    self.in_call = true;
                    self.enqueue(c[0], NO_REF);
                    self.unit_id[c[0].var() as usize] = id;
                    let confl = self.propagate();
                    if confl != NO_REF {
                        self.refute(confl);
                    }
                    self.in_call = false;
                }
                _ => {
                    let cr = self.alloc_clause(&c, false, 0, id);
                    self.clauses.push(cr);
                    self.attach(cr);
                }
            }
        }
        self.learnt_buf = c;
        self.ok
    }

    /// `add_clause` for a clause of at most three literals, with neither proof logging nor
    /// self-checking on and the clauses not known to be unsatisfiable: the same steps, on the
    /// literals in registers rather than in a buffer.
    fn add_short(&mut self, lits: &[Lit]) -> bool {
        let n = lits.len();
        // (Literal by literal, as in `add_clause`: a copy of the slice is a call to `memcpy`,
        // which reads the literals the caller has just written wider than they were written.)
        let mut c = match *lits {
            [a] => [a, a, a],
            [a, b] => [a, b, b],
            [a, b, c] => [a, b, c],
            _ => [Lit(0); 3],
        };
        // Sorted, without duplicates.
        if n >= 2 && c[0] > c[1] {
            c.swap(0, 1);
        }
        if n == 3 && c[1] > c[2] {
            c.swap(1, 2);
            if c[0] > c[1] {
                c.swap(0, 1);
            }
        }
        let mut m = 0;
        for i in 0..n {
            if m == 0 || c[m - 1] != c[i] {
                c[m] = c[i];
                m += 1;
            }
        }
        if m > 0 {
            self.ensure_var(c[m - 1].var());
        }
        // Drop false literals; a true literal, or a literal next to its negation, satisfies
        // the clause.
        let mut j = 0;
        for i in 0..m {
            let l = c[i];
            let v = self.val(l);
            if v == V_TRUE || (j > 0 && c[j - 1] == !l) {
                return true;
            }
            if v != V_FALSE {
                c[j] = l;
                j += 1;
            }
        }
        match j {
            0 => {
                self.ok = false;
                self.empty_id = 0;
            }
            1 => {
                self.in_call = true;
                self.enqueue(c[0], NO_REF);
                self.unit_id[c[0].var() as usize] = 0;
                let confl = self.propagate();
                if confl != NO_REF {
                    self.refute(confl);
                }
                self.in_call = false;
            }
            _ => {
                let cr = self.alloc_clause(&c[..j], false, 0, 0);
                self.clauses.push(cr);
                self.attach(cr);
            }
        }
        self.ok
    }

    fn alloc_clause(&mut self, lits: &[Lit], learnt: bool, lbd: u32, id: u32) -> u32 {
        let cr = self.arena.len();
        assert!(cr + lits.len() + HDR + 1 < BIN as usize, "clause arena overflow");
        self.arena.reserve(HDR + lits.len() + learnt as usize);
        self.arena.push(lits.len() as u32);
        self.arena.push(if learnt { F_LEARNT | lbd << LBD_SHIFT } else { 0 });
        self.arena.push(id);
        // (One literal at a time, as in `add_clause`.)
        for l in lits {
            self.arena.push(l.0);
        }
        if learnt {
            self.arena.push(0f32.to_bits());
        }
        cr as u32
    }

    fn attach(&mut self, cr: u32) {
        let c = cr as usize;
        let l0 = Lit(self.arena[c + HDR]);
        let l1 = Lit(self.arena[c + HDR + 1]);
        let tag = if self.arena[c] == 2 { cr | BIN } else { cr };
        self.watches[(!l0).0 as usize].push(Watcher { cref: tag, blocker: l1 });
        self.watches[(!l1).0 as usize].push(Watcher { cref: tag, blocker: l0 });
    }

    #[inline]
    fn enqueue(&mut self, l: Lit, from: u32) {
        let v = l.var() as usize;
        debug_assert!(self.assigns[v] >= V_UNDEF);
        let dl = self.trail_lim.len() as u32;
        self.assigns[v] = l.is_neg() as u8;
        // Level-0 facts never need their reason, and dropping it lets
        // clauses satisfied at level 0 be deleted freely.
        self.vardata[v] = VarData {
            level: dl,
            reason: if dl == 0 { NO_REF } else { from },
        };
        self.trail.push(l);
        if dl == 0 && from != NO_REF && self.proof.is_some() {
            self.derive_unit(l, from);
        }
    }

    /// In a focused solve, a literal of a variable outside its clauses (see `solve_focused`).
    #[inline]
    fn closed(&self, l: Lit) -> bool {
        self.focused && self.allow[l.var() as usize] == 0
    }

    /// Report a watcher rejected by `Watcher::literals` or `Watcher::valid_binary`.
    /// In the list for `watched`, the first `kept` watchers are back in place and those
    /// from `next` on have yet to be visited. `propagate_logged` passes the list in
    /// `taken` because it moves the list out of the table during propagation.
    ///
    /// Beyond the words at the reference, it says what tells the ways to such a state
    /// apart (issue #254, where only the first two literals were known): whether the
    /// clause there holds the literal at all (a watcher left behind when the clause's
    /// watch moved, or one that is there twice, if it does; the reference to another
    /// clause if not), from which lists the clause is watched (its own two, with this one
    /// over; or not both of them, where the arena and the lists disagree), how many of the
    /// other watchers are wrong as well (none: one watcher went wrong; many, in lists next
    /// to each other or in one: memory that is not what the solver wrote), and whether the
    /// arena was ever compacted.
    #[cold]
    #[inline(never)]
    fn invalid_watch(&mut self, w: Watcher, watched: Lit, kept: usize, next: usize, taken: Option<&[Watcher]>) -> ! {
        // The caller catching the panic can outlive the unwind. Keep the
        // failing call even when Record::drop runs normally afterwards.
        self.save_record();
        let arena = &self.arena[..];
        let at = (!watched).0 as usize;
        let walked = taken.unwrap_or(&self.watches[at][..]);
        let c = (w.cref & !BIN) as usize;
        let words = arena.get(c..).unwrap_or_default();
        let len = words.first().map_or(0, |&l| l as usize);
        let lits = (len >= 2).then(|| words.get(HDR..HDR + len)).flatten();
        let held = match lits {
            Some(lits) => match lits.iter().position(|&l| l == watched.0) {
                Some(k) => format!("the clause has the literal at position {k} of {len}"),
                None => format!("none of the clause's {len} literals is that one"),
            },
            None => "no clause is there".to_string(),
        };
        let deleted = lits.is_some() && words[1] & F_DELETED != 0;
        // The other lists, by the literal they are of, and the rest of this one: the
        // watchers put back, and those not looked at yet.
        let lists = || (self.watches.iter().enumerate()).filter(|&(i, _)| i != at);
        let rest = || walked[..kept].iter().chain(&walked[next..]);
        // Where the clause is watched from.
        let same = |o: &&Watcher| o.cref & !BIN == w.cref & !BIN;
        let mut from: Vec<String> = Vec::new();
        let mut others = 0;
        for (i, list) in lists() {
            let n = list.iter().filter(same).count();
            others += n;
            if n > 0 && from.len() < 8 {
                from.push(format!(
                    "{:?}{}",
                    !Lit(i as u32),
                    if n > 1 { format!(" (x{n})") } else { String::new() }
                ));
            }
        }
        let again = rest().filter(same).count();
        // The other watchers that are not of a clause watching their literal.
        let (mut wrong, mut all, mut wrong_lists) = (0usize, 0usize, 0usize);
        for (i, list) in lists() {
            let n = list.iter().filter(|o| !o.watches(arena, !Lit(i as u32))).count();
            (wrong, all, wrong_lists) = (wrong + n, all + list.len(), wrong_lists + usize::from(n > 0));
        }
        let here = rest().filter(|o| !o.watches(arena, watched)).count();
        panic!(
            "invalid watch of {watched:?} with blocker {:?} at clause {c} in {} words, header and first literals {:?}; \
             {held}{}; the clause is watched {others} time(s) from other lists (of [{}]) and {again} more time(s) from \
             this one; of the other watchers, {here} of {} in this list and {wrong} of {all} in the other lists \
             ({wrong_lists} of them) are wrong as well; {} conflict(s), {} compaction(s), the last at conflict {}",
            w.blocker,
            arena.len(),
            &words[..words.len().min(HDR + 2)],
            if deleted { " and is deleted" } else { "" },
            from.join(", "),
            rest().count(),
            self.conflicts,
            self.compactions,
            self.compacted_at,
        )
    }

    /// Unit propagation. Returns the conflicting clause or `NO_REF`.
    fn propagate(&mut self) -> u32 {
        if self.proof.is_some() {
            return self.propagate_logged();
        }
        // The same steps as `propagate_logged`, with `enqueue` written out (it has nothing to
        // log): the solver's fields are borrowed once instead of at every access.  The list of
        // the literal is walked where it is (not moved out and back: a copy of an inline list
        // at every literal), split off from the other lists, to which watchers move during
        // the walk (no such list is this one: a clause holds no literal twice, nor a literal
        // and its negation).
        let dl = self.trail_lim.len() as u32;
        let Solver {
            assigns,
            vardata,
            trail,
            arena,
            watches,
            qhead,
            propagations,
            focused,
            allow,
            ..
        } = self;
        let focused = *focused;
        // (Slices rather than the vectors: their addresses and lengths stay in registers.)
        let assigns: &mut [u8] = assigns;
        let vardata: &mut [VarData] = vardata;
        let arena: &mut [u32] = arena;
        let allow: &[u8] = allow;
        macro_rules! enqueue {
            ($l:expr, $from:expr) => {{
                let l: Lit = $l;
                let v = l.var() as usize;
                if focused && allow[v] == 0 {
                    // Outside a focused solve's clauses: not propagated (see `solve_focused`).
                    continue;
                }
                debug_assert!(assigns[v] >= V_UNDEF);
                assigns[v] = l.is_neg() as u8;
                vardata[v] = VarData {
                    level: dl,
                    reason: if dl == 0 { NO_REF } else { $from },
                };
                trail.push(l);
            }};
        }
        let mut confl = NO_REF;
        let mut warm = 0usize;
        while *qhead < trail.len() {
            let p = trail[*qhead];
            *qhead += 1;
            *propagations += 1;
            if let Some(&next) = trail.get(*qhead) {
                warm = warm.wrapping_add(watches[next.0 as usize].warm());
            }
            let false_lit = !p;
            let (before, rest) = watches.split_at_mut(p.0 as usize);
            let (list, after) = rest.split_first_mut().expect("a list per literal");
            let ws: &mut [Watcher] = list;
            let n = ws.len();
            let mut i = 0;
            let mut j = 0;
            while i < n {
                let w = ws[i];
                i += 1;
                let bv = lit_val(assigns, w.blocker);
                if bv == V_TRUE {
                    ws[j] = w;
                    j += 1;
                    continue;
                }
                if w.cref & BIN != 0 {
                    if !w.valid_binary(arena, false_lit) {
                        self.invalid_watch(w, false_lit, j, i, None);
                    }
                    ws[j] = w;
                    j += 1;
                    if bv == V_FALSE {
                        confl = w.cref & !BIN;
                        break;
                    }
                    enqueue!(w.blocker, w.cref & !BIN);
                    continue;
                }
                let Some(lits) = w.literals(arena, false_lit) else {
                    self.invalid_watch(w, false_lit, j, i, None)
                };
                let len = lits.len();
                let first = Lit(lits[0]);
                let nw = Watcher {
                    cref: w.cref,
                    blocker: first,
                };
                let fv = lit_val(assigns, first);
                if fv == V_TRUE {
                    ws[j] = nw;
                    j += 1;
                    continue;
                }
                // Look for a new literal to watch.
                let mut found = false;
                for k in 2..len {
                    let lk = Lit(lits[k]);
                    if lit_val(assigns, lk) != V_FALSE {
                        lits.swap(1, k);
                        let q = (!lk).0 as usize;
                        let other = if q < before.len() {
                            &mut before[q]
                        } else {
                            &mut after[q - before.len() - 1]
                        };
                        other.push(nw);
                        found = true;
                        break;
                    }
                }
                if found {
                    continue;
                }
                // Clause is unit or conflicting.
                ws[j] = nw;
                j += 1;
                if fv == V_FALSE {
                    confl = w.cref;
                    break;
                }
                enqueue!(first, w.cref);
            }
            if confl != NO_REF {
                // Keep the watchers that were not visited.
                ws.copy_within(i..n, j);
                j += n - i;
                *qhead = trail.len();
            }
            list.truncate(j);
        }
        std::hint::black_box(warm);
        confl
    }

    /// [`Solver::propagate`] with proof logging on: every level-0 assignment is derived.
    fn propagate_logged(&mut self) -> u32 {
        let mut confl = NO_REF;
        while self.qhead < self.trail.len() {
            let p = self.trail[self.qhead];
            self.qhead += 1;
            self.propagations += 1;
            let false_lit = !p;
            let mut ws = std::mem::take(&mut self.watches[p.0 as usize]);
            let n = ws.len();
            let mut i = 0;
            let mut j = 0;
            while i < n {
                let w = ws[i];
                i += 1;
                let bv = lit_val(&self.assigns, w.blocker);
                if bv == V_TRUE {
                    ws[j] = w;
                    j += 1;
                    continue;
                }
                if w.cref & BIN != 0 {
                    if !w.valid_binary(&self.arena, false_lit) {
                        self.invalid_watch(w, false_lit, j, i, Some(&ws[..]));
                    }
                    ws[j] = w;
                    j += 1;
                    if bv == V_FALSE {
                        confl = w.cref & !BIN;
                        break;
                    }
                    if self.closed(w.blocker) {
                        continue;
                    }
                    self.enqueue(w.blocker, w.cref & !BIN);
                    continue;
                }
                let Some(lits) = w.literals(&mut self.arena, false_lit) else {
                    self.invalid_watch(w, false_lit, j, i, Some(&ws[..]))
                };
                let len = lits.len();
                let first = Lit(lits[0]);
                let nw = Watcher {
                    cref: w.cref,
                    blocker: first,
                };
                let fv = lit_val(&self.assigns, first);
                if fv == V_TRUE {
                    ws[j] = nw;
                    j += 1;
                    continue;
                }
                // Look for a new literal to watch.
                let mut moved = false;
                for k in 2..len {
                    let lk = Lit(lits[k]);
                    if lit_val(&self.assigns, lk) != V_FALSE {
                        lits.swap(1, k);
                        self.watches[(!lk).0 as usize].push(nw);
                        moved = true;
                        break;
                    }
                }
                if moved {
                    continue;
                }
                // Clause is unit or conflicting.
                ws[j] = nw;
                j += 1;
                if fv == V_FALSE {
                    confl = w.cref;
                    break;
                }
                if self.closed(first) {
                    continue;
                }
                self.enqueue(first, w.cref);
            }
            if confl != NO_REF {
                // Keep the watchers that were not visited.
                while i < n {
                    ws[j] = ws[i];
                    j += 1;
                    i += 1;
                }
                self.qhead = self.trail.len();
            }
            ws.truncate(j);
            self.watches[p.0 as usize] = ws;
        }
        confl
    }

    fn cancel_until(&mut self, level: u32) {
        let dl = self.decision_level();
        if dl <= level {
            return;
        }
        let lim = self.trail_lim[level as usize];
        // The cut must separate all retained levels from all removed ones.
        // Assumptions already true can leave intervening levels empty.
        // Check both neighbours before dropping the evidence (#287).
        let level_at = |i: usize| self.vardata[self.trail[i].var() as usize].level;
        if lim > self.trail.len()
            || (lim > 0 && level_at(lim - 1) > level)
            || (lim < self.trail.len() && level_at(lim) <= level)
        {
            self.bad_trail_cut(level, lim);
        }
        // A backjump can cross several levels, including empty ones.
        // An assignment can claim a level within the discarded range
        // and still be in the wrong segment (#287). Check each segment
        // while its assignments and reasons are still available.
        let mut end = self.trail.len();
        for d in (level..dl).rev() {
            let start = self.trail_lim[d as usize];
            if start < lim || start > end {
                self.bad_trail_cut(level, lim);
            }
            for i in (start..end).rev() {
                let l = self.trail[i];
                let v = l.var();
                let data = self.vardata[v as usize];
                if data.level != d + 1 || (i != start && data.reason == NO_REF) {
                    self.bad_trail_cut(level, lim);
                }
                // Unassigned, with the value it had as its saved phase.
                self.assigns[v as usize] = V_UNDEF | l.is_neg() as u8;
                let VarAct { act, pos, fpos } = self.vars[v as usize];
                if pos == ABSENT {
                    self.heap.push(&mut Main(&mut self.vars), v, act);
                }
                // (Only a variable of a focused solve is ever `ABSENT` from `focus`.)
                if fpos == ABSENT {
                    self.focus.push(&mut Focus(&mut self.vars), v, act);
                }
            }
            end = start;
        }
        self.trail.truncate(lim);
        self.trail_lim.truncate(level as usize);
        self.qhead = lim;
    }

    #[cold]
    fn bad_trail_cut(&mut self, level: u32, lim: usize) -> ! {
        self.save_record();
        panic!(
            "sat: invalid trail cut at {lim} of {} when backtracking from level {} to {level} \
             ({} conflicts, focused {}): {}",
            self.trail.len(),
            self.decision_level(),
            self.conflicts,
            self.focused,
            self.state_error(false)
                .unwrap_or_else(|| "inconsistent level boundary".into())
        )
    }

    fn bump_var(&mut self, v: usize) {
        let a = &mut self.vars[v].act;
        *a += self.var_inc;
        if *a > 1e100 {
            for va in &mut self.vars {
                va.act *= 1e-100;
            }
            self.heap.rescale(1e-100);
            self.focus.rescale(1e-100);
            self.var_inc *= 1e-100;
        }
        let act = self.vars[v].act;
        self.heap.increased(&mut Main(&mut self.vars), v as u32, act);
        if self.focused {
            self.focus.increased(&mut Focus(&mut self.vars), v as u32, act);
        }
    }

    fn bump_clause(&mut self, c: usize) {
        let slot = c + HDR + self.arena[c] as usize;
        let a = f32::from_bits(self.arena[slot]) + self.cla_inc;
        self.arena[slot] = a.to_bits();
        if a > 1e20 {
            for &cr in &self.learnts {
                let s = cr as usize + HDR + self.arena[cr as usize] as usize;
                self.arena[s] = (f32::from_bits(self.arena[s]) * 1e-20).to_bits();
            }
            self.cla_inc *= 1e-20;
        }
    }

    /// With `CVERIF_SAT_RECORD`: write the record of the calls made (see `Record`).
    #[cold]
    fn save_record(&mut self) {
        if let Some(path) = self.record.as_mut().and_then(|r| r.save()) {
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr(),
                "sat: the calls made to the solver are recorded in {}",
                path.display()
            );
        }
    }

    /// What conflict analysis found broken, for its panic message: the literal it stopped at
    /// and the literals of the level it still had to resolve, where they are on the trail
    /// and at which level, and what `state_error` finds wrong.  (Tells a solver that reached
    /// a state CDCL cannot reach from memory that changed under it: a value with one bit
    /// flipped, a trail entry that is not where its level says.)
    #[cold]
    fn broken_analysis(&self, dl: u32, index: usize) -> String {
        let at = |v: usize| self.trail.iter().position(|l| l.var() as usize == v);
        let mut out = String::new();
        if let Some(&l) = self.trail.get(index) {
            let d = self.vardata[l.var() as usize];
            out += &format!(
                "stopped at {:?} (level {}, reason {}), level {dl} starts at {:?}",
                l,
                d.level,
                d.reason,
                self.trail_lim.get(dl as usize - 1)
            );
        }
        let left: Vec<String> = (0..self.num_vars() as usize)
            .filter(|&v| self.seen[v] != 0 && self.vardata[v].level >= dl)
            .take(4)
            .map(|v| {
                let d = self.vardata[v];
                format!(
                    "variable {v} value {} level {} reason {} at {:?}",
                    self.assigns[v],
                    d.level,
                    d.reason,
                    at(v)
                )
            })
            .collect();
        out += &format!("; left: [{}]", left.join(", "));
        out += &format!(
            "; state: {}",
            self.state_error(false).unwrap_or_else(|| "consistent".into())
        );
        out
    }

    /// First-UIP conflict analysis. Leaves the learnt clause in
    /// `self.learnt_buf` (asserting literal first, a literal of the backjump
    /// level second) and returns `(backjump level, lbd)`.
    fn analyze(&mut self, mut confl: u32) -> (u32, u32) {
        let mut learnt = std::mem::take(&mut self.learnt_buf);
        learnt.clear();
        learnt.push(Lit(0));
        let dl = self.decision_level();
        let start = self.trail_lim[dl as usize - 1];
        let mut path_c = 0u32;
        let mut p: Option<Lit> = None;
        let mut index = self.trail.len();
        loop {
            // (Checked in release builds as well, as is the count of literals of the
            // current level below: either failing means the solver's state is not one CDCL
            // can reach, and the message says which state, where an index out of bounds
            // would say nothing.  Both cost a predictable branch per resolution step.)
            if confl == NO_REF {
                self.save_record();
                panic!(
                    "sat: conflict analysis reached a literal of the current level that has no reason \
                     before the first UIP (level {dl}, {path_c} literal(s) of the level left, trail \
                     position {index} of {}, focused {}; {})",
                    self.trail.len(),
                    self.focused,
                    self.broken_analysis(dl, index)
                );
            }
            let c = confl as usize;
            let len = self.arena[c] as usize;
            if self.arena[c + 1] & F_LEARNT != 0 {
                self.bump_clause(c);
            }
            for k in 0..len {
                let q = Lit(self.arena[c + HDR + k]);
                // The implied literal is not necessarily first (binary
                // clauses are propagated without reordering), so skip it
                // by value.
                if Some(q) == p {
                    continue;
                }
                let v = q.var() as usize;
                if self.seen[v] == 0 && self.vardata[v].level > 0 {
                    self.bump_var(v);
                    self.seen[v] = 1;
                    let level = self.vardata[v].level;
                    if level == dl {
                        path_c += 1;
                    } else if level < dl {
                        learnt.push(q);
                    } else {
                        self.save_record();
                        panic!(
                            "sat: clause {c} uses {q:?} at level {level} above the current level {dl} \
                             ({} conflicts, focused {}); {}",
                            self.conflicts,
                            self.focused,
                            self.broken_analysis(dl, index)
                        );
                    }
                }
            }
            if path_c == 0 {
                self.save_record();
                panic!(
                    "sat: a clause in conflict analysis has no literal of the current level left to \
                     resolve on (level {dl}, clause of {len} literal(s), trail position {index} of {}, \
                     focused {}; {})",
                    self.trail.len(),
                    self.focused,
                    self.broken_analysis(dl, index)
                );
            }
            loop {
                // Only current-level assignments may be resolved here. If
                // their count disagrees with the trail, a lower-level mark
                // must never be accepted as the asserting literal.
                if index <= start {
                    self.save_record();
                    panic!(
                        "sat: conflict analysis exhausted level {dl} with {path_c} literal(s) left; {}",
                        self.broken_analysis(dl, index)
                    );
                }
                index -= 1;
                if self.seen[self.trail[index].var() as usize] != 0 {
                    break;
                }
            }
            let pl = self.trail[index];
            let v = pl.var() as usize;
            // Lower-level literals are marked too, but belong in the
            // learnt clause. Resolving one would omit a premise.
            if self.vardata[v].level != dl {
                self.save_record();
                panic!(
                    "sat: marked literal outside level {dl} in its trail segment; {}",
                    self.broken_analysis(dl, index)
                );
            }
            p = Some(pl);
            confl = self.vardata[v].reason;
            self.seen[v] = 0;
            path_c -= 1;
            if path_c == 0 {
                learnt[0] = !pl;
                break;
            }
        }

        // Minimisation: drop literals implied by the rest of the clause.
        self.toclear.clear();
        self.toclear.extend_from_slice(&learnt[1..]);
        let mut abstract_levels = 0u32;
        for l in &learnt[1..] {
            abstract_levels |= 1 << (self.vardata[l.var() as usize].level & 31);
        }
        let mut j = 1;
        for i in 1..learnt.len() {
            let l = learnt[i];
            #[cfg(test)]
            let redundant = |s: &mut Self| {
                if s.classic_minimise {
                    s.lit_redundant_classic(l, abstract_levels)
                } else {
                    s.lit_redundant(l, abstract_levels)
                }
            };
            #[cfg(not(test))]
            let redundant = |s: &mut Self| s.lit_redundant(l, abstract_levels);
            if self.vardata[l.var() as usize].reason == NO_REF || !redundant(self) {
                learnt[j] = l;
                j += 1;
            }
        }
        learnt.truncate(j);
        for l in &self.toclear {
            self.seen[l.var() as usize] = 0;
        }

        // Backjump level, and LBD (number of distinct decision levels).
        let mut bt = 0;
        if learnt.len() > 1 {
            let mut max_i = 1;
            for i in 2..learnt.len() {
                if self.vardata[learnt[i].var() as usize].level > self.vardata[learnt[max_i].var() as usize].level {
                    max_i = i;
                }
            }
            learnt.swap(1, max_i);
            bt = self.vardata[learnt[1].var() as usize].level;
        }
        if self.lbd_stamp.len() <= dl as usize {
            self.lbd_stamp.resize(dl as usize + 1, 0);
        }
        self.lbd_counter = self.lbd_counter.wrapping_add(1);
        if self.lbd_counter == 0 {
            self.lbd_stamp.fill(0);
            self.lbd_counter = 1;
        }
        let mut lbd = 0;
        for l in &learnt {
            let lv = self.vardata[l.var() as usize].level as usize;
            if self.lbd_stamp[lv] != self.lbd_counter {
                self.lbd_stamp[lv] = self.lbd_counter;
                lbd += 1;
            }
        }
        self.learnt_buf = learnt;
        (bt, lbd)
    }

    /// Is `p` implied by literals already marked `seen`?  Depth first, with an explicit
    /// stack: the path from `p` to the literal at hand, each with the position in its
    /// reason of the next literal to look at.  Marks go to `toclear`: `seen` 1 for a
    /// literal found implied (every literal of its reason is of the clause, implied, or of
    /// level 0), `FAILED` for one found not to be.
    ///
    /// (Whether a literal is implied does not depend on what earlier calls found: the
    /// reasons, levels and the clause's literals do not change during one analysis, and a
    /// literal marked implied stops a walk only where the walk past it would have found no
    /// obstacle either.  So a literal found implied stays so, and one found not to be, on
    /// the path to an obstacle (a decision or a literal of a level the clause does not
    /// have), stays not: later calls stop at it rather than walk its reasons again.  The
    /// answers, and so the learnt clause, are those of a walk that remembers nothing.)
    fn lit_redundant(&mut self, p: Lit, abstract_levels: u32) -> bool {
        const FAILED: u8 = 2;
        self.stack.clear();
        let mut q = p;
        let mut k = 0usize;
        loop {
            let qv = q.var();
            let c = self.vardata[qv as usize].reason as usize;
            let len = self.arena[c] as usize;
            let mut next = None;
            while k < len {
                let l = Lit(self.arena[c + HDR + k]);
                k += 1;
                let v = l.var() as usize;
                if l.var() == qv || self.seen[v] == 1 || self.vardata[v].level == 0 {
                    continue;
                }
                if self.seen[v] == FAILED
                    || self.vardata[v].reason == NO_REF
                    || (1u32 << (self.vardata[v].level & 31)) & abstract_levels == 0
                {
                    // `q`, and every literal on the path to it, depends on an obstacle.
                    for x in self.stack.iter().map(|e| e.1).chain([q]) {
                        let xv = x.var() as usize;
                        if self.seen[xv] == 0 {
                            self.seen[xv] = FAILED;
                            self.toclear.push(x);
                        }
                    }
                    return false;
                }
                next = Some(l);
                break;
            }
            match next {
                Some(l) => {
                    self.stack.push((k as u32, q));
                    q = l;
                    k = 0;
                }
                None => {
                    if self.seen[qv as usize] == 0 {
                        self.seen[qv as usize] = 1;
                        self.toclear.push(q);
                    }
                    match self.stack.pop() {
                        Some((at, up)) => {
                            q = up;
                            k = at as usize;
                        }
                        None => return true,
                    }
                }
            }
        }
    }

    /// The walk `lit_redundant` stands for: breadth of a stack of literals, every mark of a
    /// failed call taken back (tests check the two learn the same clauses).
    #[cfg(test)]
    fn lit_redundant_classic(&mut self, p: Lit, abstract_levels: u32) -> bool {
        let mut stack = vec![p];
        let top = self.toclear.len();
        while let Some(q) = stack.pop() {
            let qv = q.var();
            let c = self.vardata[qv as usize].reason as usize;
            let len = self.arena[c] as usize;
            for k in 0..len {
                let l = Lit(self.arena[c + HDR + k]);
                let v = l.var() as usize;
                if l.var() == qv || self.seen[v] != 0 || self.vardata[v].level == 0 {
                    continue;
                }
                if self.vardata[v].reason != NO_REF && (1u32 << (self.vardata[v].level & 31)) & abstract_levels != 0 {
                    self.seen[v] = 1;
                    stack.push(l);
                    self.toclear.push(l);
                } else {
                    for j in top..self.toclear.len() {
                        self.seen[self.toclear[j].var() as usize] = 0;
                    }
                    self.toclear.truncate(top);
                    return false;
                }
            }
        }
        true
    }

    /// Is the clause the reason of a current assignment?
    fn locked(&self, cr: u32) -> bool {
        let c = cr as usize;
        (0..2).any(|k| {
            let l = Lit(self.arena[c + HDR + k]);
            self.val(l) == V_TRUE && self.vardata[l.var() as usize].reason == cr
        })
    }

    fn mark_deleted(&mut self, cr: u32) {
        let c = cr as usize;
        let flags = self.arena[c + 1];
        self.arena[c + 1] = flags | F_DELETED;
        if self.proof.is_some() {
            self.log_step(Step::Delete {
                id: self.arena[c + ID] as u64,
            });
        }
        self.wasted += HDR + self.arena[c] as usize + (flags & F_LEARNT) as usize;
        // (A clause is watched by its first two literals, in the lists of their negations.)
        for k in 0..2 {
            self.swept.push((!Lit(self.arena[c + HDR + k])).0);
        }
    }

    /// Remove watchers of deleted clauses and compact the arena if worthwhile.  Only the
    /// lists that watchers of clauses deleted since the last sweep are in are walked.
    fn sweep(&mut self) {
        let mut lists = std::mem::take(&mut self.swept);
        lists.sort_unstable();
        lists.dedup();
        let arena = &self.arena;
        for &l in &lists {
            self.watches[l as usize].retain(|w| arena[(w.cref & !BIN) as usize + 1] & F_DELETED == 0);
        }
        lists.clear();
        self.swept = lists;
        #[cfg(test)]
        if self.paranoid {
            let arena = &self.arena;
            assert!(
                (self.watches.iter().flat_map(|ws| ws.iter()))
                    .all(|w| arena[(w.cref & !BIN) as usize + 1] & F_DELETED == 0),
                "a watcher of a deleted clause is left after a sweep"
            );
        }
        if self.always_gc || self.wasted * 4 > self.arena.len() {
            self.collect_garbage();
        }
    }

    /// Compact the arena. Requires that no watcher or reason refers to a
    /// deleted clause, and checks it, with the rest of what the watches must be: every
    /// watcher is of a clause that is kept and is in the list of one of the clause's first
    /// two literals, and every such clause has one for each of the two, no more.
    ///
    /// (In release builds too.  A watcher of a clause that is not kept was given the word
    /// at the clause's old place as its new place, the clause's length: a reference to a
    /// place a few words into the new arena, inside one of its first clauses, which
    /// propagation then read as a clause if the words there passed for one, and whose
    /// words it then moved and gave as the reason of an assignment.  That is the one way
    /// found from watches that are not whole to an answer `Unsat` that the clauses do not
    /// justify (a watcher too many is otherwise stopped at by propagation, a watcher
    /// missing loses a propagation and can only give a model that is none); a watcher
    /// left behind in a list is such a watcher once its clause is deleted.  The check
    /// costs a bit per word of the arena and a few words of each clause, which the walk
    /// reads anyway, at a compaction, which copies every clause.)
    fn collect_garbage(&mut self) {
        let mut new: Vec<u32> = Vec::with_capacity(self.arena.len() - self.wasted);
        // Where the clauses that are kept were: a bit for each word of the old arena.
        let mut kept = vec![0u64; self.arena.len() / 64 + 1];
        for list in [&mut self.clauses, &mut self.learnts] {
            for cr in list.iter_mut() {
                let old = *cr as usize;
                assert!(
                    kept[old / 64] >> (old % 64) & 1 == 0,
                    "sat: at a compaction, clause {old} is listed twice"
                );
                let len = self.arena[old];
                let total = HDR + len as usize + (self.arena[old + 1] & F_LEARNT) as usize;
                let n = new.len() as u32;
                new.extend_from_slice(&self.arena[old..old + total]);
                // Leave a forwarding pointer behind, and room for the marks of the watchers.
                self.arena[old] = n;
                self.arena[old + 1] = if len == 2 { MOVED_BIN } else { 0 };
                kept[old / 64] |= 1 << (old % 64);
                *cr = n;
            }
        }
        let is_kept = |kept: &[u64], c: usize| kept.get(c / 64).is_some_and(|w| w >> (c % 64) & 1 != 0);
        let mut found = 0usize;
        let mut bad: Option<(usize, Watcher)> = None;
        'lists: for (i, ws) in self.watches.iter_mut().enumerate() {
            // (The clauses of list `i` watch the negation of literal `i`.)
            let l = i as u32 ^ 1;
            for w in ws.iter_mut() {
                let c = (w.cref & !BIN) as usize;
                if !is_kept(&kept, c) {
                    bad = Some((i, *w));
                    break 'lists;
                }
                // (The literals of a clause that was moved are still at its old place.)
                let k = usize::from(self.arena[c + HDR] != l);
                let marks = self.arena[c + 1];
                if self.arena[c + HDR + k] != l
                    || marks & (MOVED_SEEN << k) != 0
                    || (marks & MOVED_BIN != 0) != (w.cref & BIN != 0)
                    // A true blocker skips propagation of this clause (#254).
                    || !w.valid_moved_blocker(&self.arena[c..], &new, k)
                {
                    bad = Some((i, *w));
                    break 'lists;
                }
                self.arena[c + 1] = marks | MOVED_SEEN << k;
                found += 1;
                w.cref = self.arena[c] | (w.cref & BIN);
            }
        }
        let clauses = self.clauses.len() + self.learnts.len();
        if bad.is_some() || found != 2 * clauses {
            self.broken_watches(bad, found, clauses, &kept, &new);
        }
        for l in &self.trail {
            let v = l.var() as usize;
            let r = self.vardata[v].reason;
            if r != NO_REF {
                assert!(
                    is_kept(&kept, r as usize),
                    "sat: at a compaction, the reason of {l:?} (clause {r}) is not a clause that is kept"
                );
                self.vardata[v].reason = self.arena[r as usize];
            }
        }
        self.arena = new;
        self.wasted = 0;
        self.compactions += 1;
        self.compacted_at = self.conflicts;
        debug_assert_eq!(self.state_error(false), None);
    }

    /// What a compaction found wrong with the watches (see `collect_garbage`): the watcher
    /// `bad` (of the list of that number), or `found` watchers for `clauses` clauses.
    /// `kept`: where the clauses that are kept were in the arena, which still has their
    /// literals there; their lengths and flags are in their copies, in `new`.
    #[cold]
    #[inline(never)]
    fn broken_watches(
        &mut self,
        bad: Option<(usize, Watcher)>,
        found: usize,
        clauses: usize,
        kept: &[u64],
        new: &[u32],
    ) -> ! {
        self.save_record();
        let so_far = format!(
            "{} conflict(s), {} compaction(s) before this one, the last at conflict {}",
            self.conflicts, self.compactions, self.compacted_at
        );
        let Some((i, w)) = bad else {
            panic!(
                "sat: at a compaction, {found} watcher(s) for {clauses} clause(s): a clause is not watched by both \
                 of its first two literals; {so_far}"
            );
        };
        let is_kept = |c: usize| kept.get(c / 64).is_some_and(|b| b >> (c % 64) & 1 != 0);
        let l = !Lit(i as u32);
        let c = (w.cref & !BIN) as usize;
        let words = self.arena.get(c..).unwrap_or_default();
        let shown = &words[..words.len().min(HDR + 2)];
        let what = if !is_kept(c) {
            // Whether a clause starts there: the clauses follow each other from the start
            // of the arena, those deleted since the last compaction among them.
            let mut at = 0;
            while at < c && at + 1 < self.arena.len() {
                let (len, flags) = if is_kept(at) {
                    let copy = self.arena[at] as usize;
                    (new[copy], new[copy + 1])
                } else {
                    (self.arena[at], self.arena[at + 1])
                };
                at += HDR + len as usize + (flags & F_LEARNT) as usize;
            }
            if at != c || words.len() < 2 {
                format!("refers to no clause (the words there: {shown:?})")
            } else if words[1] & F_DELETED != 0 {
                format!("refers to a clause that is deleted (the words there: {shown:?})")
            } else {
                format!("refers to a clause that is not listed (the words there: {shown:?})")
            }
        } else if words[HDR] != l.0 && words[HDR + 1] != l.0 {
            format!(
                "refers to a clause that does not watch that literal (its first two: {:?})",
                &words[HDR..HDR + 2]
            )
        } else if (words[1] & MOVED_BIN != 0) != (w.cref & BIN != 0) {
            "is marked binary where the clause is not, or the reverse".to_string()
        } else if !w.valid_moved_blocker(words, new, usize::from(words[HDR] != l.0)) {
            let len = new[words[0] as usize];
            if len == 2 {
                format!("has the wrong blocker for the binary clause {:?}", &words[HDR..HDR + 2])
            } else {
                format!("has the wrong blocker for the clause of length {len}")
            }
        } else {
            "is the second watcher of that literal for its clause".to_string()
        };
        panic!(
            "sat: at a compaction, the watcher of {l:?} with blocker {:?} at clause {c} in {} words {what}; {so_far}",
            w.blocker,
            self.arena.len()
        )
    }

    /// Throw away the less useful half of the learnt clauses.
    fn reduce_db(&mut self) {
        let mut cand: Vec<(u32, f32, u32)> = Vec::new();
        for &cr in &self.learnts {
            let c = cr as usize;
            let lbd = self.arena[c + 1] >> LBD_SHIFT;
            if lbd > 2 && self.arena[c] > 2 && !self.locked(cr) {
                let act = f32::from_bits(self.arena[c + HDR + self.arena[c] as usize]);
                cand.push((lbd, act, cr));
            }
        }
        // Worst first: high LBD, then low activity.
        cand.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.total_cmp(&b.1)));
        for &(_, _, cr) in &cand[..cand.len() / 2] {
            self.mark_deleted(cr);
        }
        let arena = &self.arena;
        self.learnts.retain(|&cr| arena[cr as usize + 1] & F_DELETED == 0);
        self.sweep();
    }

    /// At level 0: remove clauses satisfied by top-level facts.
    fn simplify(&mut self) {
        debug_assert_eq!(self.decision_level(), 0);
        if self.trail.len() == self.simp_trail || self.propagations < self.simp_next_props {
            return;
        }
        let mut deleted = false;
        for which in 0..2 {
            let mut list = std::mem::take(if which == 0 {
                &mut self.clauses
            } else {
                &mut self.learnts
            });
            list.retain(|&cr| {
                let c = cr as usize;
                let len = self.arena[c] as usize;
                let sat = self.arena[c + HDR..c + HDR + len]
                    .iter()
                    .any(|&l| lit_val(&self.assigns, Lit(l)) == V_TRUE);
                if sat {
                    self.mark_deleted(cr);
                    deleted = true;
                }
                !sat
            });
            *(if which == 0 {
                &mut self.clauses
            } else {
                &mut self.learnts
            }) = list;
        }
        // (With nothing deleted, no watcher refers to a deleted clause and the arena has no
        // more waste than the last sweep left: the walk over every watch list is skipped.)
        if deleted || self.always_gc {
            self.sweep();
        }
        self.simp_trail = self.trail.len();
        self.simp_next_props = self.propagations + (self.arena.len() / 4) as u64;
    }

    fn pick_branch(&mut self) -> Option<Lit> {
        if self.focused {
            Self::pick_from(&mut self.focus, &mut Focus(&mut self.vars), &self.assigns)
        } else {
            Self::pick_from(&mut self.heap, &mut Main(&mut self.vars), &self.assigns)
        }
    }

    /// The first unassigned variable `heap` pops, with its saved phase.
    fn pick_from(heap: &mut VarHeap, pos: &mut impl Positions, assigns: &[u8]) -> Option<Lit> {
        while let Some(v) = heap.pop(pos) {
            if assigns[v as usize] >= V_UNDEF {
                return Some(Lit::new(v, assigns[v as usize] & 1 != 0));
            }
        }
        None
    }

    /// Search until an answer, a restart (`None`) or budget exhaustion.
    fn search(
        &mut self,
        assumptions: &[Lit],
        restart_after: u64,
        used: &mut u64,
        max_conflicts: u64,
    ) -> Option<SatResult> {
        let mut local_conflicts = 0u64;
        loop {
            crate::mem::look();
            let confl = self.propagate();
            #[cfg(test)]
            if self.paranoid
                && let Some(e) = self.state_error(true)
            {
                panic!("sat state after propagation: {e}");
            }
            if confl != NO_REF {
                self.conflicts += 1;
                local_conflicts += 1;
                *used += 1;
                if self.decision_level() == 0 {
                    self.refute(confl);
                    self.final_id = self.empty_id;
                    return Some(SatResult::Unsat);
                }
                let (bt, lbd) = self.analyze(confl);
                let id = if self.proof.is_some() {
                    self.derive_learnt(confl)
                } else {
                    0
                };
                self.cancel_until(bt);
                let first = self.learnt_buf[0];
                if self.learnt_buf.len() == 1 {
                    self.enqueue(first, NO_REF);
                    self.unit_id[first.var() as usize] = id;
                } else {
                    let buf = std::mem::take(&mut self.learnt_buf);
                    let cr = self.alloc_clause(&buf, true, lbd, id);
                    self.learnt_buf = buf;
                    self.learnts.push(cr);
                    self.attach(cr);
                    self.bump_clause(cr as usize);
                    self.enqueue(first, cr);
                }
                self.var_inc /= VAR_DECAY;
                self.cla_inc /= CLA_DECAY;
                if *used >= max_conflicts || self.out_of_budget(true) {
                    return Some(SatResult::Unknown);
                }
            } else {
                if self.propagations >= self.prop_limit {
                    return Some(SatResult::Unknown);
                }
                if local_conflicts >= restart_after {
                    self.cancel_until(0);
                    return None;
                }
                if self.conflicts >= self.next_reduce {
                    self.reductions += 1;
                    self.next_reduce = self.conflicts + self.reduce_first + self.reduce_inc * self.reductions;
                    self.reduce_db();
                }
                // Assumptions are the first decisions.
                let mut next = None;
                while (self.decision_level() as usize) < assumptions.len() {
                    let a = assumptions[self.decision_level() as usize];
                    match self.val(a) {
                        V_TRUE => self.trail_lim.push(self.trail.len()), // dummy level
                        V_FALSE => {
                            if self.proof.is_some() {
                                self.refute_assumption(a);
                            }
                            self.final_core(a);
                            return Some(SatResult::Unsat);
                        }
                        _ => {
                            next = Some(a);
                            break;
                        }
                    }
                }
                let lit = match next {
                    Some(l) => l,
                    None => {
                        self.decisions += 1;
                        match self.pick_branch() {
                            Some(l) => l,
                            None => {
                                self.model.clear();
                                self.model.extend(self.assigns.iter().map(|&a| a == V_TRUE));
                                self.model_open.clear();
                                self.model_open.extend(self.assigns.iter().map(|&a| a >= V_UNDEF));
                                return Some(SatResult::Sat);
                            }
                        }
                    }
                };
                self.trail_lim.push(self.trail.len());
                self.enqueue(lit, NO_REF);
            }
        }
    }

    /// Turn on proof logging: from now on every clause added and every clause derived is
    /// recorded as a [`Step`] (see [`crate::certify`]), and every `Unsat` answer names the
    /// clause that justifies it (`unsat_clause`).  Call before adding clauses.
    pub fn enable_proof(&mut self) {
        self.usable();
        if let Some(r) = &mut self.record {
            r.ops.push(Record::PROOF);
        }
        assert!(
            self.ok && self.trail.is_empty() && self.arena.is_empty(),
            "enable_proof after clauses were added"
        );
        self.proof.get_or_insert_with(Trace::default);
    }

    /// The proof steps recorded since the previous call.
    pub fn take_proof(&mut self) -> Trace {
        self.usable();
        if self.proof.is_some()
            && let Some(r) = &mut self.record
        {
            r.ops.push(Record::TAKE_PROOF);
        }
        self.proof.as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// After `Unsat` with proof logging on: the identifier of a derived clause made only of
    /// negated assumptions (the empty clause when the clauses alone are unsatisfiable).
    pub fn unsat_clause(&self) -> Option<u64> {
        (self.final_id != 0).then_some(self.final_id as u64)
    }

    /// Debugging aid: check that the search state is one CDCL can reach, and say what is
    /// wrong if it is not.  Every assigned variable is on the trail once, at the level its
    /// position says; every reason is a live clause that holds the literal it implies, all
    /// of whose other literals were false before it; the scratch marks are clear; every live
    /// clause is watched by its first two literals; the heaps hold their variables where
    /// the positions say.  Costs a walk over every clause.
    pub(crate) fn state_error(&self, marks_clear: bool) -> Option<String> {
        let n = self.num_vars() as usize;
        let mut pos = vec![usize::MAX; n];
        for w in self.trail_lim.windows(2) {
            if w[0] > w[1] {
                return Some(format!("decision levels out of order: {:?}", self.trail_lim));
            }
        }
        // (The levels that start at or before a position: they start in order, so one walk
        // counts them for every position.  A solver of the prover has thousands of both.)
        let mut level = 0usize;
        for (i, l) in self.trail.iter().enumerate() {
            let v = l.var() as usize;
            if pos[v] != usize::MAX {
                return Some(format!("variable {v} is on the trail twice ({} and {i})", pos[v]));
            }
            pos[v] = i;
            if self.val(*l) != V_TRUE {
                return Some(format!("trail literal {:?} at {i} is not true", l));
            }
            while self.trail_lim.get(level).is_some_and(|&lim| lim <= i) {
                level += 1;
            }
            if self.vardata[v].level as usize != level {
                return Some(format!(
                    "trail literal {:?} at {i} has level {} where its position says {level}",
                    l, self.vardata[v].level
                ));
            }
            // A failed backjump may have unassigned the suffix already.
            // Check for a missing reason here, before reaching that suffix
            // and mistaking a cleared assignment for the original error.
            if level != 0 && self.trail_lim[level - 1] != i && self.vardata[v].reason == NO_REF {
                return Some(format!(
                    "trail literal {l:?} at {i} has no reason inside level {level} (starts at {})",
                    self.trail_lim[level - 1]
                ));
            }
        }
        if self.trail_lim.last().is_some_and(|&l| l > self.trail.len()) {
            return Some("a decision level starts past the end of the trail".into());
        }
        for v in 0..n {
            if self.assigns[v] < V_UNDEF && pos[v] == usize::MAX {
                return Some(format!("variable {v} is assigned but not on the trail"));
            }
            if marks_clear && self.seen[v] != 0 {
                return Some(format!("variable {v} is still marked seen"));
            }
        }
        for (i, l) in self.trail.iter().enumerate() {
            let v = l.var() as usize;
            let r = self.vardata[v].reason;
            if r == NO_REF {
                continue;
            }
            let c = r as usize;
            if c + 1 >= self.arena.len() || self.arena[c + 1] & F_DELETED != 0 {
                return Some(format!("the reason of {:?} at {i} is not a live clause", l));
            }
            let lits = &self.arena[c + HDR..c + HDR + self.arena[c] as usize];
            if !lits.contains(&l.0) {
                return Some(format!("the reason of {:?} at {i} does not hold it", l));
            }
            for &q in lits {
                let q = Lit(q);
                if q == *l {
                    continue;
                }
                let u = q.var() as usize;
                if self.val(q) != V_FALSE || pos[u] >= i || self.vardata[u].level > self.vardata[v].level {
                    return Some(format!(
                        "the reason of {:?} at {i} (level {}) has {:?} not false before it (value {}, position {}, level {})",
                        l,
                        self.vardata[v].level,
                        q,
                        self.val(q),
                        pos[u],
                        self.vardata[u].level
                    ));
                }
            }
        }
        // Consume exactly one watch per watched literal. Looking up the
        // two expected watches alone would miss stale extras after a sweep.
        let mut missing = vec![0u8; self.arena.len()];
        for &cr in self.clauses.iter().chain(&self.learnts) {
            let c = cr as usize;
            if self.arena[c + 1] & F_DELETED != 0 {
                return Some(format!("deleted clause {cr} is still listed"));
            }
            missing[c] = 3;
        }
        for (i, list) in self.watches.iter().enumerate() {
            let l = !Lit(i as u32);
            for w in list.iter() {
                let c = (w.cref & !BIN) as usize;
                if missing.get(c).is_none_or(|&m| m == 0) {
                    return Some(format!("extra watch of {l:?} at clause {c}"));
                }
                let len = self.arena[c] as usize;
                if len < 2 || len > self.arena.len().saturating_sub(c + HDR) || (len == 2) != (w.cref & BIN != 0) {
                    return Some(format!(
                        "bad length {len} or binary flag for watch of {l:?} at clause {c}"
                    ));
                }
                let lits = &self.arena[c + HDR..c + HDR + len];
                let k = usize::from(lits[0] != l.0);
                if lits[k] != l.0 || missing[c] & (1 << k) == 0 {
                    return Some(format!("unexpected watch of {l:?} at clause {c}"));
                }
                if w.blocker == l || !lits.contains(&w.blocker.0) {
                    return Some(format!("bad blocker {:?} for watch of {l:?} at clause {c}", w.blocker));
                }
                missing[c] &= !(1 << k);
            }
        }
        if let Some(c) = missing.iter().position(|&m| m != 0) {
            return Some(format!(
                "clause {c} is not watched by its literal {}",
                missing[c].trailing_zeros()
            ));
        }
        for (heap, main) in [(&self.heap, true), (&self.focus, false)] {
            for (i, &(act, v)) in heap.heap.iter().enumerate() {
                let va = self.vars[v as usize];
                let p = if main { va.pos } else { va.fpos };
                if p as usize != i || act != va.act {
                    return Some(format!("heap entry {i} (variable {v}) disagrees with its position {p}"));
                }
            }
        }
        for v in 0..n {
            if self.assigns[v] >= V_UNDEF && self.vars[v].pos == ABSENT {
                return Some(format!("unassigned variable {v} is not in the heap"));
            }
        }
        None
    }

    fn new_id(&mut self) -> u32 {
        self.next_id = self.next_id.checked_add(1).expect("too many proof steps");
        self.next_id
    }

    fn log_step(&mut self, step: Step) {
        if let Some(p) = &mut self.proof {
            p.push(step);
        }
    }

    fn derive(&mut self, lits: &[Lit], hints: &[u64]) -> u32 {
        let id = self.new_id();
        self.log_step(Step::Derive {
            id: id as u64,
            lits,
            hints,
        });
        id
    }

    /// Proof hints for a clause all of whose literals are false: the clauses that unit
    /// propagation goes through, from the negation of the derived clause to the falsified
    /// clause `confl`, in an order in which each is unit when it is reached (a post-order
    /// walk of the implication graph).  The walk stops at the variables of `stop` (whose
    /// value the derived clause assumes), uses the unit clause of every variable assigned
    /// at level 0, and collects into `open` the false literals of decisions it reaches.
    fn chain(&mut self, confl: u32, stop: &[Lit], open: &mut Vec<Lit>) -> Vec<u64> {
        let mut hints = Vec::new();
        let mut marked: Vec<u32> = Vec::new();
        for l in stop {
            let v = l.var();
            if self.seen[v as usize] == 0 {
                self.seen[v as usize] = 1;
                marked.push(v);
            }
        }
        let mut stack: Vec<(u32, usize)> = vec![(confl, 0)];
        while let Some(top) = stack.last_mut() {
            let (cr, k) = *top;
            let c = cr as usize;
            if k == self.arena[c] as usize {
                stack.pop();
                hints.push(self.arena[c + ID] as u64);
                continue;
            }
            top.1 += 1;
            let q = Lit(self.arena[c + HDR + k]);
            let v = q.var() as usize;
            if self.seen[v] != 0 {
                continue;
            }
            self.seen[v] = 1;
            marked.push(v as u32);
            debug_assert_eq!(self.val(q), V_FALSE);
            if self.vardata[v].level == 0 {
                hints.push(self.unit_id[v] as u64);
            } else if self.vardata[v].reason == NO_REF {
                open.push(q);
            } else {
                stack.push((self.vardata[v].reason, 0));
            }
        }
        for v in marked {
            self.seen[v as usize] = 0;
        }
        hints
    }

    /// Log the clause just learnt from conflict `confl` (in `learnt_buf`); returns its id.
    fn derive_learnt(&mut self, confl: u32) -> u32 {
        let learnt = std::mem::take(&mut self.learnt_buf);
        let mut open = Vec::new();
        let hints = self.chain(confl, &learnt, &mut open);
        debug_assert!(open.is_empty(), "learnt clause does not cut the conflict");
        let id = self.derive(&learnt, &hints);
        self.learnt_buf = learnt;
        id
    }

    /// Log the unit clause of `l`, just propagated at level 0 by clause `from`.
    fn derive_unit(&mut self, l: Lit, from: u32) {
        let c = from as usize;
        let len = self.arena[c] as usize;
        let mut hints = Vec::with_capacity(len);
        for k in 0..len {
            let q = Lit(self.arena[c + HDR + k]);
            if q != l {
                hints.push(self.unit_id[q.var() as usize] as u64);
            }
        }
        hints.push(self.arena[c + ID] as u64);
        self.unit_id[l.var() as usize] = self.derive(&[l], &hints);
    }

    /// Clause `confl` is false at level 0: the clauses are unsatisfiable.
    fn refute(&mut self, confl: u32) {
        self.ok = false;
        if self.proof.is_some() {
            let mut open = Vec::new();
            let hints = self.chain(confl, &[], &mut open);
            debug_assert!(open.is_empty());
            self.empty_id = self.derive(&[], &hints);
        }
    }

    /// Assumption `a` is false: log the clause made of `!a` and the negations of the
    /// assumptions it follows from.
    /// The assumptions that `!a` follows from, with `a` itself: `self.core` once the
    /// assumption `a` is found false.  The implication graph of `!a` is walked back to the
    /// decisions it rests on (variables of level 0 are consequences of the clauses alone).
    /// While assumptions are still being placed every decision is an assumption, so these
    /// are assumptions, and since each step of the graph is a clause, the clauses imply
    /// `!a` wherever they hold: the conjunction of the core is refuted by the clauses alone.
    fn final_core(&mut self, a: Lit) {
        self.core.clear();
        self.core.push(a);
        let v = a.var() as usize;
        if self.vardata[v].level == 0 {
            return;
        }
        self.seen[v] = 1;
        let start = self.trail_lim.first().copied().unwrap_or(self.trail.len());
        for i in (start..self.trail.len()).rev() {
            let l = self.trail[i];
            let x = l.var() as usize;
            if self.seen[x] == 0 {
                continue;
            }
            self.seen[x] = 0;
            let r = self.vardata[x].reason;
            if r == NO_REF {
                self.core.push(l);
                continue;
            }
            let c = r as usize;
            for k in 0..self.arena[c] as usize {
                let u = Lit(self.arena[c + HDR + k]).var() as usize;
                if u != x && self.vardata[u].level > 0 {
                    self.seen[u] = 1;
                }
            }
        }
    }

    /// After an `Unsat` answer of `solve` (or `solve_focused`): a subset of its assumptions
    /// whose conjunction the clauses alone refute (empty where the clauses are refuted
    /// without any).  Learnt clauses are consequences of the others, so this holds of the
    /// clauses as added.
    pub fn core(&self) -> &[Lit] {
        &self.core
    }

    fn refute_assumption(&mut self, a: Lit) {
        let v = a.var() as usize;
        let (lits, hints) = if self.vardata[v].level == 0 {
            (vec![!a], vec![self.unit_id[v] as u64])
        } else if self.vardata[v].reason == NO_REF {
            // `!a` is itself an assumption.
            (vec![!a, a], Vec::new())
        } else {
            let mut lits = vec![!a];
            let hints = self.chain(self.vardata[v].reason, &[a], &mut lits);
            (lits, hints)
        };
        self.final_id = self.derive(&lits, &hints);
    }

    /// Turn on self-checking: from now on every `Sat` model is checked against all clauses
    /// added after this call, and every `Unsat` answer is confirmed by a second solver that
    /// starts from those clauses with the opposite phase preference and none of the learnt
    /// clauses.  Call before adding clauses.  Roughly doubles the cost; meant for tests.
    pub fn enable_checking(&mut self) {
        self.usable();
        if let Some(r) = &mut self.record {
            r.ops.push(Record::CHECKING);
        }
        self.log.get_or_insert_with(Vec::new);
    }

    /// The independent checker's variables start positive. Its record may be
    /// replayed on its own, so ordinary NEW_VAR calls would repeat a different search.
    fn add_check_vars(&mut self, count: u32) {
        if let Some(r) = &mut self.record {
            r.op(Record::CHECK_VARS, &[], [count]);
        }
        for _ in 0..count {
            let v = self.add_var();
            self.assigns[v as usize] = V_UNDEF;
        }
    }

    fn check_answer(&self, assumptions: &[Lit], r: SatResult) {
        let log = self.log.as_ref().expect("checking is on");
        match r {
            SatResult::Sat => {
                let holds = |l: &Lit| self.model_value(l.var()) != l.is_neg();
                assert!(assumptions.iter().all(holds), "SAT model violates an assumption");
                for c in log {
                    assert!(c.iter().any(holds), "SAT model violates a clause");
                }
            }
            SatResult::Unsat => {
                let mut fresh = Solver::new();
                fresh.add_check_vars(self.num_vars());
                for c in log {
                    fresh.add_clause(c);
                }
                assert!(
                    fresh.solve(assumptions, u64::MAX) == SatResult::Unsat,
                    "UNSAT answer not confirmed by an independent run"
                );
            }
            SatResult::Unknown => {}
        }
    }

    fn out_of_budget(&mut self, at_conflict: bool) -> bool {
        #[cfg(test)]
        if at_conflict && self.unwind_at == Some(self.conflicts) {
            panic!("test: unwinding from the search at conflict {}", self.conflicts);
        }
        if self.propagations >= self.prop_limit {
            return true;
        }
        // (The clock: the `Unknown` this gives is not a function of the question, so it is
        // recorded, for the verdict it may decide to say `time limit`.)
        // (The deadline of a function is read with what the function waited for left out: see
        // `timing::past`.)
        let late = at_conflict && self.conflicts & 0xff == 0 && self.deadline.is_some_and(crate::timing::past);
        #[cfg(test)]
        let late = late || at_conflict && self.clock_at == Some(self.conflicts);
        if late {
            crate::timing::clock_struck();
            let conflicts = self.conflicts;
            if let Some(r) = &mut self.record {
                r.op(Record::CLOCK, &[conflicts], []);
            }
        }
        late
    }

    /// Solve under the given assumptions. `max_conflicts` is the conflict
    /// budget for this call (`u64::MAX` for no limit). Learnt clauses are
    /// kept across calls. After the call the solver is back at decision
    /// level 0. `Unsat` caused only by the assumptions does not make the
    /// solver permanently unsatisfiable.
    pub fn solve(&mut self, assumptions: &[Lit], max_conflicts: u64) -> SatResult {
        self.usable();
        self.in_call = true;
        if !self.focused
            && let Some(r) = &mut self.record
        {
            r.op(
                Record::SOLVE,
                &[max_conflicts, self.prop_limit],
                assumptions.iter().map(|l| l.0),
            );
        }
        if self.check {
            self.checked("before");
        }
        let r = self.solve_at_level_0(assumptions, max_conflicts);
        if self.check {
            self.checked("after");
        }
        self.in_call = false;
        r
    }

    /// `solve`, which watches that the call comes to its end (see `usable`).
    fn solve_at_level_0(&mut self, assumptions: &[Lit], max_conflicts: u64) -> SatResult {
        debug_assert_eq!(self.decision_level(), 0);
        self.final_id = 0;
        self.core.clear();
        if !self.ok {
            self.final_id = self.empty_id;
            return SatResult::Unsat;
        }
        if let Some(max) = assumptions.iter().max() {
            self.ensure_var(max.var());
        }
        let confl = self.propagate();
        if confl != NO_REF {
            self.refute(confl);
            self.final_id = self.empty_id;
            return SatResult::Unsat;
        }
        self.simplify();
        let mut used = 0u64;
        let mut restarts = 0u64;
        loop {
            let limit = luby(restarts).saturating_mul(RESTART_UNIT);
            restarts += 1;
            if let Some(r) = self.search(assumptions, limit, &mut used, max_conflicts) {
                self.cancel_until(0);
                if self.log.is_some() {
                    self.check_answer(assumptions, r);
                }
                return r;
            }
        }
    }
    /// The variable takes part in every focused solve (see `solve_focused`): for the
    /// variables of clauses added for no query in particular.
    pub fn pin(&mut self, var: u32) {
        self.usable();
        if let Some(r) = &mut self.record {
            r.op(Record::PIN, &[], [var]);
        }
        self.ensure_var(var);
        self.allow[var as usize] |= PINNED;
    }

    /// Like `solve`, on the clauses whose variables are all among `vars` and the pinned ones
    /// (see `pin`), with decisions only on `vars`: a clause with another variable is never
    /// used to propagate, and since no other variable is ever assigned, none is ever false.
    /// (Its watches stay where they are, or move to its open literal; one that was unit is
    /// found false at the latest when its last literal is assigned in a later solve.)
    ///
    /// An `Unsat` answer means what it means for `solve`: it is derived from clauses of the
    /// solver and clauses learnt from them.  A `Sat` answer only gives a model of the clauses
    /// used: it assigns `vars` and what propagation forced from them, and leaves the rest
    /// open (`model_has`); the caller must check it (the prover evaluates its query under it)
    /// and solve again with `solve` if it is not one.  With self-checking on, `solve`.
    pub fn solve_focused(&mut self, assumptions: &[Lit], max_conflicts: u64, vars: &[u32]) -> SatResult {
        self.usable();
        if self.log.is_some() {
            return self.solve(assumptions, max_conflicts);
        }
        if let Some(r) = &mut self.record {
            let same = r.focus.as_ref().is_some_and(|range| r.ops[range.clone()] == *vars);
            let tag = if same { Record::SAME_FOCUS } else { Record::FOCUSED };
            r.op(tag, &[max_conflicts, self.prop_limit], assumptions.iter().map(|l| l.0));
            if !same {
                r.ops.push(vars.len() as u32);
                let start = r.ops.len();
                r.ops.extend_from_slice(vars);
                r.focus = Some(start..r.ops.len());
            }
        }
        if let Some(max) = assumptions.iter().max() {
            self.ensure_var(max.var());
        }
        if let Some(&max) = vars.iter().max() {
            self.ensure_var(max);
        }
        for &v in vars {
            if self.allow[v as usize] & FOCUS == 0 {
                self.allow[v as usize] |= FOCUS;
                self.vars[v as usize].fpos = ABSENT;
                if self.assigns[v as usize] >= V_UNDEF {
                    let act = self.vars[v as usize].act;
                    self.focus.push(&mut Focus(&mut self.vars), v, act);
                }
            }
        }
        self.focused = true;
        let r = self.solve(assumptions, max_conflicts);
        self.focused = false;
        self.focus.clear(&mut Focus(&mut self.vars));
        for &v in vars {
            self.allow[v as usize] &= !FOCUS;
            self.vars[v as usize].fpos = NOT_FOCUS;
        }
        r
    }
}

/// The Luby sequence 1, 1, 2, 1, 1, 2, 4, 1, 1, 2, 1, 1, 2, 4, 8, ...
fn luby(mut x: u64) -> u64 {
    let mut size = 1u64;
    let mut seq = 0u32;
    while size < x + 1 {
        seq += 1;
        size = 2 * size + 1;
    }
    while size - 1 != x {
        size = (size - 1) >> 1;
        seq -= 1;
        x %= size;
    }
    1u64 << seq
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const NO_LIMIT: u64 = u64::MAX;

    fn pos(v: u32) -> Lit {
        Lit::new(v, false)
    }
    fn neg(v: u32) -> Lit {
        Lit::new(v, true)
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: u64) -> u64 {
            (self.next() >> 11) % n
        }
        fn lit(&mut self, nvars: u32) -> Lit {
            Lit::new(self.below(nvars as u64) as u32, self.below(2) == 1)
        }
    }

    fn lit_true_in(l: Lit, m: u32) -> bool {
        (m >> l.var() & 1 == 1) != l.is_neg()
    }

    /// Exhaustive search: is there an assignment satisfying everything?
    fn brute_force(nvars: u32, clauses: &[Vec<Lit>], assumptions: &[Lit]) -> bool {
        (0..1u32 << nvars).any(|m| {
            assumptions.iter().all(|&a| lit_true_in(a, m))
                && clauses.iter().all(|c| c.iter().any(|&l| lit_true_in(l, m)))
        })
    }

    fn model_ok(s: &Solver, clauses: &[Vec<Lit>], assumptions: &[Lit]) -> bool {
        let t = |l: Lit| s.model_value(l.var()) != l.is_neg();
        assumptions.iter().all(|&a| t(a)) && clauses.iter().all(|c| c.iter().any(|&l| t(l)))
    }

    #[test]
    fn lit_encoding() {
        let l = Lit::new(5, false);
        assert_eq!(l.0, 10);
        assert_eq!(l.var(), 5);
        assert!(!l.is_neg());
        assert_eq!((!l).0, 11);
        assert!((!l).is_neg());
        assert_eq!(!!l, l);
        assert_eq!(Lit::new(5, true), !l);
    }

    #[test]
    fn luby_sequence() {
        let got: Vec<u64> = (0..15).map(luby).collect();
        assert_eq!(got, [1, 1, 2, 1, 1, 2, 4, 1, 1, 2, 1, 1, 2, 4, 8]);
    }

    #[test]
    fn trivial_cases() {
        let mut s = Solver::new();
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Sat);
        let a = s.new_var();
        let b = s.new_var();
        assert_eq!(s.num_vars(), 2);
        assert!(s.add_clause(&[pos(a), pos(b)]));
        assert!(s.add_clause(&[neg(a), pos(b)]));
        assert_eq!(s.num_clauses(), 2);
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Sat);
        assert!(s.model_value(b));
        assert!(s.add_clause(&[pos(a), neg(b)]));
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Sat);
        assert!(s.model_value(a) && s.model_value(b));
        s.add_clause(&[neg(a), neg(b)]);
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Unsat);
        // Permanently unsat from now on.
        assert!(!s.add_clause(&[pos(a)]));
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Unsat);
        assert_eq!(s.solve(&[pos(a)], NO_LIMIT), SatResult::Unsat);
    }

    #[test]
    fn empty_clause() {
        let mut s = Solver::default();
        s.new_var();
        assert!(!s.add_clause(&[]));
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Unsat);
        assert!(!s.add_clause(&[pos(0)]));
    }

    #[test]
    fn unit_conflicts() {
        let mut s = Solver::new();
        let a = s.new_var();
        assert!(s.add_clause(&[pos(a)]));
        assert!(s.add_clause(&[pos(a)]));
        assert!(!s.add_clause(&[neg(a)]));
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Unsat);

        // Conflict found through propagation of units.
        let mut s = Solver::new();
        let (a, b, c) = (s.new_var(), s.new_var(), s.new_var());
        assert!(s.add_clause(&[neg(a), pos(b)]));
        assert!(s.add_clause(&[neg(b), pos(c)]));
        assert!(s.add_clause(&[neg(c), neg(a)]));
        assert!(!s.add_clause(&[pos(a)]));
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Unsat);
    }

    #[test]
    fn clause_normalisation() {
        let mut s = Solver::new();
        let (a, b, c) = (s.new_var(), s.new_var(), s.new_var());
        // Tautology: ignored.
        assert!(s.add_clause(&[pos(a), neg(a)]));
        assert!(s.add_clause(&[pos(b), pos(a), neg(b)]));
        assert_eq!(s.num_clauses(), 0);
        // Duplicates collapse to a unit.
        assert!(s.add_clause(&[pos(a), pos(a), pos(a)]));
        assert_eq!(s.num_clauses(), 0);
        // Satisfied at level 0: dropped.
        assert!(s.add_clause(&[pos(a), pos(b)]));
        assert_eq!(s.num_clauses(), 0);
        // False literal removed: becomes the unit b.
        assert!(s.add_clause(&[neg(a), pos(b), neg(a)]));
        assert_eq!(s.num_clauses(), 0);
        // All literals false but one duplicated pair -> unit c.
        assert!(s.add_clause(&[neg(a), neg(b), pos(c), pos(c)]));
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Sat);
        assert!(s.model_value(a) && s.model_value(b) && s.model_value(c));
        // All literals false -> unsat.
        assert!(!s.add_clause(&[neg(a), neg(b), neg(c)]));
    }

    #[test]
    fn add_clause_creates_variables() {
        let mut s = Solver::new();
        assert!(s.add_clause(&[pos(3), neg(7)]));
        assert_eq!(s.num_vars(), 8);
        assert_eq!(s.solve(&[pos(7), pos(11)], NO_LIMIT), SatResult::Sat);
        assert_eq!(s.num_vars(), 12);
        assert!(s.model_value(3) && s.model_value(7) && s.model_value(11));
        assert!(!s.model_value(1000));
    }

    #[test]
    fn assumptions_basic() {
        let mut s = Solver::new();
        let (a, b, c) = (s.new_var(), s.new_var(), s.new_var());
        s.add_clause(&[neg(a), pos(b)]);
        s.add_clause(&[neg(b), pos(c)]);
        assert_eq!(s.solve(&[pos(a)], NO_LIMIT), SatResult::Sat);
        assert!(s.model_value(a) && s.model_value(b) && s.model_value(c));
        assert_eq!(s.solve(&[pos(a), neg(c)], NO_LIMIT), SatResult::Unsat);
        // Still satisfiable without, and under other assumptions.
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Sat);
        assert_eq!(s.solve(&[neg(c)], NO_LIMIT), SatResult::Sat);
        assert!(!s.model_value(a) && !s.model_value(b) && !s.model_value(c));
        // Contradictory assumptions.
        assert_eq!(s.solve(&[pos(a), neg(a)], NO_LIMIT), SatResult::Unsat);
        assert_eq!(s.solve(&[neg(b), pos(c), pos(b)], NO_LIMIT), SatResult::Unsat);
        // Duplicate assumptions are fine.
        assert_eq!(s.solve(&[pos(a), pos(a), pos(c), pos(a)], NO_LIMIT), SatResult::Sat);
        assert!(s.model_value(a) && s.model_value(b) && s.model_value(c));
        // Assumption falsified at level 0.
        assert!(s.add_clause(&[neg(a)]));
        assert_eq!(s.solve(&[pos(a)], NO_LIMIT), SatResult::Unsat);
        assert_eq!(s.solve(&[pos(b), pos(a)], NO_LIMIT), SatResult::Unsat);
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Sat);
        assert!(!s.model_value(a));
        assert_eq!(s.solve(&[pos(b)], NO_LIMIT), SatResult::Sat);
        assert!(!s.model_value(a) && s.model_value(b) && s.model_value(c));
        // Clauses can still be added and are honoured.
        assert!(s.add_clause(&[neg(c)]));
        assert_eq!(s.solve(&[pos(b)], NO_LIMIT), SatResult::Unsat);
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Sat);
        assert!(!s.model_value(b) && !s.model_value(c));
    }

    #[test]
    fn model_survives_until_next_solve() {
        let mut s = Solver::new();
        let (a, b) = (s.new_var(), s.new_var());
        s.add_clause(&[pos(a), pos(b)]);
        assert_eq!(s.solve(&[neg(a)], NO_LIMIT), SatResult::Sat);
        assert!(!s.model_value(a) && s.model_value(b));
        // Adding clauses / failing solves do not disturb the saved model.
        s.add_clause(&[pos(a), neg(b)]);
        assert!(!s.model_value(a) && s.model_value(b));
        assert_eq!(s.solve(&[neg(a)], NO_LIMIT), SatResult::Unsat);
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Sat);
        assert!(s.model_value(a));
    }

    /// Pigeonhole: `pigeons` pigeons into `holes` holes.
    fn pigeonhole(s: &mut Solver, pigeons: u32, holes: u32) -> Vec<Vec<Lit>> {
        let base = s.num_vars();
        for _ in 0..pigeons * holes {
            s.new_var();
        }
        let v = |p: u32, h: u32| base + p * holes + h;
        let mut clauses = Vec::new();
        for p in 0..pigeons {
            clauses.push((0..holes).map(|h| pos(v(p, h))).collect());
        }
        for h in 0..holes {
            for p in 0..pigeons {
                for q in p + 1..pigeons {
                    clauses.push(vec![neg(v(p, h)), neg(v(q, h))]);
                }
            }
        }
        for c in &clauses {
            s.add_clause(c);
        }
        clauses
    }

    #[test]
    fn pigeonhole_small() {
        for n in 1..=6 {
            let mut s = Solver::new();
            pigeonhole(&mut s, n + 1, n);
            assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Unsat, "php({},{})", n + 1, n);
            let mut s = Solver::new();
            let cl = pigeonhole(&mut s, n, n);
            assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Sat, "php({n},{n})");
            assert!(model_ok(&s, &cl, &[]));
        }
    }

    #[test]
    fn pigeonhole_under_assumption() {
        // The PHP clauses are guarded by a selector, so the solver itself
        // stays satisfiable and learnt clauses must respect the guard.
        let mut s = Solver::new();
        let sel = s.new_var();
        let mut tmp = Solver::new();
        let cl = pigeonhole(&mut tmp, 7, 6);
        for c in &cl {
            let mut c: Vec<Lit> = c.iter().map(|l| Lit(l.0 + 2)).collect();
            c.push(neg(sel));
            s.add_clause(&c);
        }
        assert_eq!(s.solve(&[pos(sel)], NO_LIMIT), SatResult::Unsat);
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Sat);
        assert_eq!(s.solve(&[pos(sel)], NO_LIMIT), SatResult::Unsat);
        assert_eq!(s.solve(&[neg(sel)], NO_LIMIT), SatResult::Sat);
    }

    #[test]
    fn budget_unknown_then_answer() {
        let mut s = Solver::new();
        pigeonhole(&mut s, 8, 7);
        assert_eq!(s.solve(&[], 1), SatResult::Unknown);
        assert_eq!(s.stats().0, 1);
        assert_eq!(s.solve(&[], 20), SatResult::Unknown);
        assert_eq!(s.stats().0, 21);
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Unsat);
        let (conflicts, decisions, propagations) = s.stats();
        assert!(conflicts > 21 && decisions > 0 && propagations > 0);

        // Same for a satisfiable instance: budget, then a correct model.
        let mut rng = Rng(0x1234_5678_9abc_def1);
        let n = 120;
        let mut found_unknown = false;
        for _ in 0..20 {
            let mut s = Solver::new();
            let clauses: Vec<Vec<Lit>> = (0..n * 4).map(|_| (0..3).map(|_| rng.lit(n)).collect()).collect();
            for c in &clauses {
                s.add_clause(c);
            }
            let first = s.solve(&[], 3);
            found_unknown |= first == SatResult::Unknown;
            let second = s.solve(&[], NO_LIMIT);
            if first != SatResult::Unknown {
                assert_eq!(first, second);
            }
            if second == SatResult::Sat {
                assert!(model_ok(&s, &clauses, &[]));
            }
        }
        assert!(found_unknown);
    }

    fn random_clause(rng: &mut Rng, nvars: u32, mixed: bool) -> Vec<Lit> {
        let width = if mixed { 1 + rng.below(5) } else { 3 };
        (0..width).map(|_| rng.lit(nvars)).collect()
    }

    fn check(s: &mut Solver, nvars: u32, clauses: &[Vec<Lit>], assumptions: &[Lit], what: &str) {
        let expect = brute_force(nvars, clauses, assumptions);
        let got = s.solve(assumptions, NO_LIMIT);
        if expect {
            assert_eq!(got, SatResult::Sat, "{what}");
            assert!(model_ok(s, clauses, assumptions), "bad model: {what}");
        } else {
            assert_eq!(got, SatResult::Unsat, "{what}");
            core_ok(s, nvars, clauses, assumptions, what);
        }
        assert_eq!(s.decision_level(), 0);
    }

    /// The core of an `Unsat` answer is made of the assumptions, and the clauses refute it.
    fn core_ok(s: &Solver, nvars: u32, clauses: &[Vec<Lit>], assumptions: &[Lit], what: &str) {
        let core = s.core().to_vec();
        assert!(
            core.iter().all(|l| assumptions.contains(l)),
            "core {core:?} not among the assumptions: {what}"
        );
        assert!(!brute_force(nvars, clauses, &core), "core {core:?} satisfiable: {what}");
    }

    #[test]
    fn random_differential() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut sat = 0;
        let mut unsat = 0;
        for iter in 0..3000 {
            let nvars = 3 + rng.below(12) as u32; // 3..=14
            let mixed = iter % 3 == 0;
            // Around the phase transition (4.26 for 3-SAT); mixed widths
            // contain units and binaries, so use fewer clauses.
            let ratio = if mixed { 20 + rng.below(20) } else { 36 + rng.below(14) };
            let nclauses = (nvars as u64 * ratio / 10) as usize;
            let clauses: Vec<Vec<Lit>> = (0..nclauses).map(|_| random_clause(&mut rng, nvars, mixed)).collect();
            let mut s = Solver::new();
            if iter % 2 == 0 {
                // Stress clause deletion and arena compaction.
                s.reduce_first = 3;
                s.reduce_inc = 1;
                s.next_reduce = 3;
                s.always_gc = true;
            }
            for _ in 0..nvars {
                s.new_var();
            }
            let mut ok = true;
            for c in &clauses {
                ok = s.add_clause(c);
            }
            if !ok {
                assert!(!brute_force(nvars, &clauses, &[]), "iter {iter}");
            }
            if brute_force(nvars, &clauses, &[]) {
                sat += 1;
            } else {
                unsat += 1;
            }
            check(&mut s, nvars, &clauses, &[], &format!("iter {iter} plain"));
            // Several assumption sets on the same solver.
            for round in 0..4 {
                let na = 1 + rng.below(4);
                let assumptions: Vec<Lit> = (0..na).map(|_| rng.lit(nvars)).collect();
                check(
                    &mut s,
                    nvars,
                    &clauses,
                    &assumptions,
                    &format!("iter {iter} round {round}"),
                );
            }
            check(&mut s, nvars, &clauses, &[], &format!("iter {iter} plain again"));
        }
        // Make sure the generator really straddles the phase transition.
        assert!(sat > 500 && unsat > 500, "sat {sat} unsat {unsat}");
    }

    /// Clause minimisation that remembers what earlier walks found (`lit_redundant`) learns
    /// the clauses a walk that remembers nothing learns (`lit_redundant_classic`): two
    /// solvers given the same calls, one with each, answer alike, with the same counts of
    /// conflicts, decisions and propagations and the same clauses, call after call.
    #[test]
    fn minimisation_learns_the_classic_clauses() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let mut conflicts = 0;
        for iter in 0..40 {
            let nvars = 60 + rng.below(140) as u32;
            let mixed = iter % 2 == 0;
            let ratio = if mixed { 25 + rng.below(15) } else { 40 + rng.below(6) };
            let nclauses = (nvars as u64 * ratio / 10) as usize;
            let clauses: Vec<Vec<Lit>> = (0..nclauses).map(|_| random_clause(&mut rng, nvars, mixed)).collect();
            let (mut a, mut b) = (Solver::new(), Solver::new());
            b.classic_minimise = true;
            for s in [&mut a, &mut b] {
                for _ in 0..nvars {
                    s.new_var();
                }
                for c in &clauses {
                    s.add_clause(c);
                }
            }
            for round in 0..8 {
                let na = rng.below(6);
                let assumptions: Vec<Lit> = (0..na).map(|_| rng.lit(nvars)).collect();
                let (ra, rb) = if round % 3 == 2 {
                    let vars: Vec<u32> = (0..nvars).filter(|_| rng.below(3) != 0).collect();
                    (
                        a.solve_focused(&assumptions, 5000, &vars),
                        b.solve_focused(&assumptions, 5000, &vars),
                    )
                } else {
                    (a.solve(&assumptions, 5000), b.solve(&assumptions, 5000))
                };
                assert_eq!(ra, rb, "iter {iter} round {round}");
                assert_eq!(a.stats(), b.stats(), "iter {iter} round {round}");
                assert!(a.arena == b.arena, "iter {iter} round {round}");
            }
            conflicts += a.stats().0;
        }
        assert!(conflicts > 10_000, "{conflicts} conflicts");
    }

    /// Focused solves (`solve_focused`) interleaved with ordinary ones on one solver: an
    /// `Unsat` answer of a focused solve holds for the clauses (brute force), its `Sat` model
    /// satisfies every clause it assigns entirely and assigns every clause of
    /// focused variables, and the ordinary solves after it stay right (the clauses a focused
    /// solve left unit are found false at the latest when their last literal is assigned).
    #[test]
    fn random_focused() {
        let mut rng = Rng(0x0f0c_05ed_1234_5678);
        for iter in 0..600 {
            let nvars = 6 + rng.below(9) as u32; // 6..=14
            let mut s = Solver::new();
            for _ in 0..nvars {
                s.new_var();
            }
            if iter % 3 == 1 {
                s.reduce_first = 2;
                s.reduce_inc = 1;
                s.next_reduce = 2;
            }
            let mut clauses: Vec<Vec<Lit>> = Vec::new();
            for step in 0..10 {
                let batch = 1 + rng.below(nvars as u64) as usize;
                for _ in 0..batch {
                    let c = random_clause(&mut rng, nvars, iter % 2 == 0);
                    s.add_clause(&c);
                    clauses.push(c);
                }
                if rng.below(5) == 0 {
                    s.pin(rng.below(nvars as u64) as u32);
                }
                let what = format!("iter {iter} step {step}");
                let vars: Vec<u32> = (0..nvars).filter(|_| rng.below(3) != 0).collect();
                let assumptions: Vec<Lit> = (0..rng.below(3))
                    .filter_map(|_| {
                        let l = rng.lit(nvars);
                        vars.contains(&l.var()).then_some(l)
                    })
                    .collect();
                match s.solve_focused(&assumptions, NO_LIMIT, &vars) {
                    SatResult::Unsat => {
                        assert!(!brute_force(nvars, &clauses, &assumptions), "{what}");
                        core_ok(&s, nvars, &clauses, &assumptions, &what);
                    }
                    SatResult::Sat => {
                        let t = |l: Lit| s.model_value(l.var()) != l.is_neg();
                        assert!(assumptions.iter().all(|&a| t(a)), "{what}");
                        for c in &clauses {
                            let open = c.iter().any(|l| !s.model_has(l.var()));
                            let inside = c.iter().all(|l| vars.contains(&l.var()));
                            if !open || inside {
                                assert!(!open && c.iter().any(|&l| t(l)), "{what}: clause {c:?}");
                            }
                        }
                    }
                    SatResult::Unknown => panic!("no budget"),
                }
                let assumptions: Vec<Lit> = (0..rng.below(4)).map(|_| rng.lit(nvars)).collect();
                check(&mut s, nvars, &clauses, &assumptions, &what);
            }
        }
    }

    /// Proof logging takes the general path of `add_clause` and `propagate_logged`; without
    /// it, a clause of up to three literals takes `add_short`, and propagation `propagate`.
    /// Neither changes a step of the search: the same answers, after the same conflicts,
    /// decisions and propagations, in plain and focused solves, with and without database
    /// reductions.
    #[test]
    fn proof_logging_takes_the_same_steps() {
        let mut rng = Rng(0x5eed_0f5a_3e57_e9a1);
        for iter in 0..300 {
            let nvars = 6 + rng.below(20) as u32;
            let mut plain = Solver::new();
            let mut logged = Solver::new();
            logged.enable_proof();
            if iter % 3 == 1 {
                for s in [&mut plain, &mut logged] {
                    s.reduce_first = 2;
                    s.reduce_inc = 1;
                    s.next_reduce = 2;
                }
            }
            for step in 0..8 {
                let what = format!("iter {iter} step {step}");
                let batch = 1 + rng.below(3 * nvars as u64) as usize;
                for _ in 0..batch {
                    let c = random_clause(&mut rng, nvars, step % 3 != 2);
                    assert_eq!(plain.add_clause(&c), logged.add_clause(&c), "{what}: {c:?}");
                }
                if rng.below(4) == 0 {
                    let v = rng.below(nvars as u64) as u32;
                    plain.pin(v);
                    logged.pin(v);
                }
                let assumptions: Vec<Lit> = (0..rng.below(4)).map(|_| rng.lit(nvars)).collect();
                let (a, b) = if rng.below(2) == 0 {
                    (plain.solve(&assumptions, 50), logged.solve(&assumptions, 50))
                } else {
                    let vars: Vec<u32> = (0..nvars).filter(|_| rng.below(3) != 0).collect();
                    (
                        plain.solve_focused(&assumptions, 50, &vars),
                        logged.solve_focused(&assumptions, 50, &vars),
                    )
                };
                assert_eq!(a, b, "{what}");
                assert_eq!(plain.stats(), logged.stats(), "{what}");
                if a == SatResult::Sat {
                    for v in 0..plain.num_vars() {
                        assert_eq!(plain.model_has(v), logged.model_has(v), "{what}");
                        assert_eq!(plain.model_value(v), logged.model_value(v), "{what}");
                    }
                }
            }
        }
    }

    #[test]
    fn random_incremental() {
        let mut rng = Rng(0xdead_beef_cafe_f00d);
        for iter in 0..400 {
            let nvars = 6 + rng.below(9) as u32; // 6..=14
            let mut s = Solver::new();
            if iter % 2 == 1 {
                s.reduce_first = 2;
                s.reduce_inc = 1;
                s.next_reduce = 2;
                s.always_gc = true;
            }
            let mut clauses: Vec<Vec<Lit>> = Vec::new();
            let mut dead = false;
            for step in 0..12 {
                let batch = 1 + rng.below(nvars as u64) as usize;
                for _ in 0..batch {
                    let c = random_clause(&mut rng, nvars, iter % 4 >= 2);
                    let r = s.add_clause(&c);
                    clauses.push(c);
                    if !r {
                        dead = true;
                    }
                    if dead {
                        assert!(!r, "unsat must be permanent");
                    }
                }
                let what = format!("iter {iter} step {step}");
                if dead {
                    assert!(!brute_force(nvars, &clauses, &[]), "{what}");
                }
                let assumptions: Vec<Lit> = (0..rng.below(4)).map(|_| rng.lit(nvars)).collect();
                check(&mut s, nvars, &clauses, &assumptions, &what);
                check(&mut s, nvars, &clauses, &[], &what);
                if rng.below(4) == 0 {
                    // A budgeted call must never give a wrong answer.
                    match s.solve(&assumptions, 1) {
                        SatResult::Sat => assert!(model_ok(&s, &clauses, &assumptions)),
                        SatResult::Unsat => assert!(!brute_force(nvars, &clauses, &assumptions)),
                        SatResult::Unknown => {}
                    }
                }
            }
        }
    }

    #[test]
    fn random_larger_models_and_db_reduction() {
        // Too big for brute force: check models, and consistency between a
        // solver with aggressive clause deletion and a default one.
        let mut rng = Rng(0x0123_4567_89ab_cdef);
        let n = 130u32;
        let mut reductions = 0;
        for iter in 0..12 {
            let clauses: Vec<Vec<Lit>> = (0..n * 43 / 10).map(|_| (0..3).map(|_| rng.lit(n)).collect()).collect();
            let mut a = Solver::new();
            let mut b = Solver::new();
            b.reduce_first = 50;
            b.reduce_inc = 5;
            b.next_reduce = 50;
            b.always_gc = iter % 2 == 0;
            for c in &clauses {
                a.add_clause(c);
                b.add_clause(c);
            }
            for round in 0..3 {
                let assumptions: Vec<Lit> = (0..round * 2).map(|_| rng.lit(n)).collect();
                let ra = a.solve(&assumptions, NO_LIMIT);
                let rb = b.solve(&assumptions, NO_LIMIT);
                assert_eq!(ra, rb, "iter {iter} round {round}");
                assert_ne!(ra, SatResult::Unknown);
                if ra == SatResult::Sat {
                    assert!(model_ok(&a, &clauses, &assumptions));
                    assert!(model_ok(&b, &clauses, &assumptions));
                }
            }
            reductions += b.reductions;
        }
        assert!(reductions > 0, "clause database reduction was never exercised");
    }

    // ---- circuit-style tests -------------------------------------------

    /// Tiny Tseitin circuit builder on top of the solver.
    struct Circuit {
        s: Solver,
        /// Every clause added, for model checking.
        clauses: Vec<Vec<Lit>>,
        /// Check the whole state of the solver after every clause (a walk over all of them).
        each: bool,
    }

    impl Circuit {
        fn new() -> Circuit {
            Circuit {
                s: Solver::new(),
                clauses: Vec::new(),
                each: false,
            }
        }
        fn clause(&mut self, c: &[Lit]) {
            self.s.add_clause(c);
            self.clauses.push(c.to_vec());
            if self.each
                && let Some(e) = self.s.state_error(true)
            {
                panic!("after the clause {c:?}: {e}");
            }
        }
        fn fresh(&mut self) -> Lit {
            pos(self.s.new_var())
        }
        fn word(&mut self, n: usize) -> Vec<Lit> {
            (0..n).map(|_| self.fresh()).collect()
        }
        fn and(&mut self, a: Lit, b: Lit) -> Lit {
            let o = self.fresh();
            self.clause(&[!o, a]);
            self.clause(&[!o, b]);
            self.clause(&[o, !a, !b]);
            o
        }
        fn or(&mut self, a: Lit, b: Lit) -> Lit {
            !self.and(!a, !b)
        }
        fn xor(&mut self, a: Lit, b: Lit) -> Lit {
            let o = self.fresh();
            self.clause(&[!o, a, b]);
            self.clause(&[!o, !a, !b]);
            self.clause(&[o, !a, b]);
            self.clause(&[o, a, !b]);
            o
        }
        fn mux(&mut self, sel: Lit, t: Lit, e: Lit) -> Lit {
            let o = self.fresh();
            self.clause(&[!sel, !t, o]);
            self.clause(&[!sel, t, !o]);
            self.clause(&[sel, !e, o]);
            self.clause(&[sel, e, !o]);
            o
        }
        fn constant(&mut self, value: bool) -> Lit {
            let o = self.fresh();
            self.clause(&[if value { o } else { !o }]);
            o
        }
        fn full_adder(&mut self, a: Lit, b: Lit, c: Lit) -> (Lit, Lit) {
            let x = self.xor(a, b);
            let sum = self.xor(x, c);
            let g = self.and(a, b);
            let p = self.and(x, c);
            let carry = self.or(g, p);
            (sum, carry)
        }
        /// Ripple-carry adder; returns the sum bits and the carry out.
        fn ripple(&mut self, a: &[Lit], b: &[Lit], mut carry: Lit) -> (Vec<Lit>, Lit) {
            let mut sum = Vec::new();
            for i in 0..a.len() {
                let (s, c) = self.full_adder(a[i], b[i], carry);
                sum.push(s);
                carry = c;
            }
            (sum, carry)
        }
        /// Carry-select adder with the given block size.
        fn carry_select(&mut self, a: &[Lit], b: &[Lit], block: usize) -> (Vec<Lit>, Lit) {
            let zero = self.constant(false);
            let one = self.constant(true);
            let mut carry = zero;
            let mut sum = Vec::new();
            for (ca, cb) in a.chunks(block).zip(b.chunks(block)) {
                let (s0, c0) = self.ripple(ca, cb, zero);
                let (s1, c1) = self.ripple(ca, cb, one);
                for i in 0..ca.len() {
                    let bit = self.mux(carry, s1[i], s0[i]);
                    sum.push(bit);
                }
                carry = self.mux(carry, c1, c0);
            }
            (sum, carry)
        }
        /// Adder built from majority-style carries (a different gate
        /// structure from `full_adder`).
        fn adder_maj(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
            let mut carry = self.constant(false);
            let mut sum = Vec::new();
            for i in 0..a.len() {
                let x = self.xor(b[i], carry);
                sum.push(self.xor(a[i], x));
                let ab = self.and(a[i], b[i]);
                let ac = self.and(a[i], carry);
                let bc = self.and(b[i], carry);
                let t = self.or(ab, ac);
                carry = self.or(t, bc);
            }
            sum
        }
        /// Shift-and-add multiplier, result truncated to the operand width.
        fn mul(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
            let n = a.len();
            let zero = self.constant(false);
            let mut acc = vec![zero; n];
            for i in 0..n {
                let mut row = vec![zero; n];
                for j in 0..n - i {
                    row[i + j] = self.and(a[j], b[i]);
                }
                acc = self.ripple(&acc, &row, zero).0;
            }
            acc
        }
        /// Full-width (2n-bit) product.
        fn mul_wide(&mut self, a: &[Lit], b: &[Lit]) -> Vec<Lit> {
            let zero = self.constant(false);
            let mut wa = a.to_vec();
            let mut wb = b.to_vec();
            wa.resize(2 * a.len(), zero);
            wb.resize(2 * b.len(), zero);
            self.mul(&wa, &wb)
        }
        /// Literal that is true iff the two words differ.
        fn differ(&mut self, a: &[Lit], b: &[Lit]) -> Lit {
            let mut any = self.constant(false);
            for i in 0..a.len() {
                let x = self.xor(a[i], b[i]);
                any = self.or(any, x);
            }
            any
        }
        fn value(&self, w: &[Lit]) -> u64 {
            w.iter().enumerate().fold(0, |acc, (i, l)| {
                acc | ((self.s.model_value(l.var()) != l.is_neg()) as u64) << i
            })
        }
        fn fix(&mut self, w: &[Lit], value: u64) -> Vec<Lit> {
            w.iter()
                .enumerate()
                .map(|(i, &l)| if value >> i & 1 == 1 { l } else { !l })
                .collect()
        }
    }

    #[test]
    fn adder_equivalence_32bit() {
        let mut c = Circuit::new();
        let a = c.word(32);
        let b = c.word(32);
        let zero = c.constant(false);
        let (r1, c1) = c.ripple(&a, &b, zero);
        let (r2, c2) = c.carry_select(&a, &b, 4);
        let r3 = c.adder_maj(&b, &a); // also commuted
        let (r4, _) = c.ripple(&b, &a, zero);
        let mut w1 = r1.clone();
        w1.push(c1);
        let mut w2 = r2.clone();
        w2.push(c2);
        let d12 = c.differ(&w1, &w2);
        let d13 = c.differ(&r1, &r3);
        let d14 = c.differ(&r1, &r4);
        let d23 = c.differ(&r2, &r3);
        // One long-lived solver, several miters under assumptions.
        assert_eq!(c.s.solve(&[d12], NO_LIMIT), SatResult::Unsat);
        assert_eq!(c.s.solve(&[d13], NO_LIMIT), SatResult::Unsat);
        assert_eq!(c.s.solve(&[d14], NO_LIMIT), SatResult::Unsat);
        assert_eq!(c.s.solve(&[d23], NO_LIMIT), SatResult::Unsat);
        assert_eq!(c.s.solve(&[!d12, !d13], NO_LIMIT), SatResult::Sat);
        assert!(model_ok(&c.s, &c.clauses, &[!d12, !d13]));
        let (va, vb) = (c.value(&a), c.value(&b));
        assert_eq!(c.value(&w1), va + vb);
        assert_eq!(c.value(&w2), va + vb);
        assert_eq!(c.value(&r3), (va + vb) & 0xffff_ffff);

        // Something satisfiable with a model check: solve a + b == k for b.
        let mut asm = c.fix(&a, 0xdead_beef);
        asm.extend(c.fix(&r2, 0x1234_5678));
        assert_eq!(c.s.solve(&asm, NO_LIMIT), SatResult::Sat);
        assert_eq!(c.value(&a), 0xdead_beef);
        assert_eq!(c.value(&b), 0x1234_5678u64.wrapping_sub(0xdead_beef) & 0xffff_ffff);
        assert_eq!(c.value(&r1), 0x1234_5678);
        assert_eq!(c.value(&r3), 0x1234_5678);

        // A deliberately wrong "equivalence": a + b vs a + b + 1 differ.
        let one = c.constant(true);
        let (r5, _) = c.ripple(&a, &b, one);
        let d15 = c.differ(&r1, &r5);
        assert_eq!(c.s.solve(&[!d15], NO_LIMIT), SatResult::Unsat);
        assert_eq!(c.s.solve(&[d15], NO_LIMIT), SatResult::Sat);
        assert_eq!(c.value(&r5), (c.value(&r1) + 1) & 0xffff_ffff);
        // The earlier miters are still unsat afterwards.
        assert_eq!(c.s.solve(&[d12], NO_LIMIT), SatResult::Unsat);
    }

    #[test]
    fn adder_associativity_16bit() {
        let mut c = Circuit::new();
        let n = 16;
        let (x, y, z) = (c.word(n), c.word(n), c.word(n));
        let zero = c.constant(false);
        let xy = c.ripple(&x, &y, zero).0;
        let l = c.ripple(&xy, &z, zero).0;
        let yz = c.ripple(&y, &z, zero).0;
        let r = c.ripple(&x, &yz, zero).0;
        let d = c.differ(&l, &r);
        let t = Instant::now();
        assert_eq!(c.s.solve(&[d], NO_LIMIT), SatResult::Unsat);
        eprintln!("assoc16: {:?}, stats {:?}", t.elapsed(), c.s.stats());
        assert_eq!(c.s.solve(&[!d], NO_LIMIT), SatResult::Sat);
        let mask = (1u64 << n) - 1;
        assert_eq!(c.value(&l), (c.value(&x) + c.value(&y) + c.value(&z)) & mask);
        assert_eq!(c.value(&r), c.value(&l));
    }

    #[test]
    fn multiplier_small() {
        // 5x5 commutativity miter: unsat.
        let mut c = Circuit::new();
        let (a, b) = (c.word(5), c.word(5));
        let ab = c.mul(&a, &b);
        let ba = c.mul(&b, &a);
        let d = c.differ(&ab, &ba);
        assert_eq!(c.s.solve(&[d], NO_LIMIT), SatResult::Unsat);

        // Factoring: find a * b == 143 * 157 with a, b > 1 (8-bit factors).
        let mut c = Circuit::new();
        let (a, b) = (c.word(8), c.word(8));
        let p = c.mul_wide(&a, &b);
        let mut asm = c.fix(&p, 143 * 157);
        // Exclude the trivial factor 1 by requiring some bit above bit 0.
        let a_hi: Vec<Lit> = a[1..].to_vec();
        let b_hi: Vec<Lit> = b[1..].to_vec();
        c.clause(&a_hi);
        c.clause(&b_hi);
        assert_eq!(c.s.solve(&asm, NO_LIMIT), SatResult::Sat);
        assert!(model_ok(&c.s, &c.clauses, &asm));
        let (va, vb) = (c.value(&a), c.value(&b));
        assert_eq!(va * vb, 143 * 157);
        assert!(va > 1 && vb > 1);
        // 251 * 241 is a product of two primes; 60491 + 2 = 60493 is prime
        // and so has no factorisation into two 8-bit numbers > 1.
        asm = c.fix(&p, 60493);
        assert_eq!(c.s.solve(&asm, NO_LIMIT), SatResult::Unsat);
        asm = c.fix(&p, 251 * 241);
        assert_eq!(c.s.solve(&asm, NO_LIMIT), SatResult::Sat);
        let (va, vb) = (c.value(&a), c.value(&b));
        assert!((va, vb) == (251, 241) || (va, vb) == (241, 251));
    }

    #[test]
    fn many_incremental_calls_stay_bounded() {
        // Thousands of small queries on one solver: the learnt database and
        // the arena must not grow without bound.
        let mut c = Circuit::new();
        let n = 12;
        let (a, b) = (c.word(n), c.word(n));
        let zero = c.constant(false);
        let sum = c.ripple(&a, &b, zero).0;
        let prod = c.mul(&a, &b);
        let mut rng = Rng(0xfeed_face_0bad_c0de);
        let mask = (1u64 << n) - 1;
        for i in 0..1500 {
            let (va, vb) = (rng.next() & mask, rng.next() & mask);
            let mut asm = c.fix(&a, va);
            if i % 2 == 0 {
                asm.extend(c.fix(&sum, (va + vb) & mask));
                assert_eq!(c.s.solve(&asm, NO_LIMIT), SatResult::Sat);
                assert_eq!(c.value(&b), vb);
                assert_eq!(c.value(&prod), (va * vb) & mask);
            } else {
                asm.extend(c.fix(&b, vb));
                let wrong = c.fix(&sum, (va + vb + 1 + rng.below(mask)) & mask);
                asm.extend(wrong);
                assert_eq!(c.s.solve(&asm, NO_LIMIT), SatResult::Unsat);
            }
        }
        let problem_words: usize = c.clauses.iter().map(|cl| cl.len() + HDR).sum();
        assert!(c.s.arena.len() < 4 * problem_words, "arena grew to {}", c.s.arena.len());
    }

    /// Feeds a proof-logging solver's trace to the independent checker.
    struct Certified {
        s: Solver,
        checker: crate::certify::Checker,
        checked: usize,
    }

    impl Certified {
        fn new() -> Certified {
            let mut s = Solver::new();
            s.enable_proof();
            Certified {
                s,
                checker: crate::certify::Checker::new(),
                checked: 0,
            }
        }

        fn solve(&mut self, assumptions: &[Lit], budget: u64) -> SatResult {
            let r = self.s.solve(assumptions, budget);
            if r == SatResult::Unsat {
                for step in self.s.take_proof().steps() {
                    if let Err(e) = self.checker.step(step) {
                        panic!("proof step rejected: {e}: {step:?}");
                    }
                }
                let id = self.s.unsat_clause().expect("an UNSAT answer names its clause");
                if let Err(e) = self.checker.check_unsat(assumptions, id) {
                    panic!("UNSAT answer not certified: {e}");
                }
                self.checked += 1;
            }
            r
        }
    }

    #[test]
    fn proofs_random_incremental() {
        let mut rng = Rng(0x5eed_0f90_01ca_fe11);
        let mut certified = 0;
        for iter in 0..1500 {
            let nvars = 4 + rng.below(11) as u32;
            let mut c = Certified::new();
            if iter % 2 == 1 {
                c.s.reduce_first = 2;
                c.s.reduce_inc = 1;
                c.s.next_reduce = 2;
                c.s.always_gc = true;
            }
            let mut clauses: Vec<Vec<Lit>> = Vec::new();
            for step in 0..10 {
                for _ in 0..1 + rng.below(nvars as u64 + 2) {
                    let cl = random_clause(&mut rng, nvars, iter % 3 != 0);
                    c.s.add_clause(&cl);
                    clauses.push(cl);
                }
                for round in 0..3 {
                    let assumptions: Vec<Lit> = (0..rng.below(5)).map(|_| rng.lit(nvars)).collect();
                    let expect = brute_force(nvars, &clauses, &assumptions);
                    let budget = if round == 2 { 1 + rng.below(3) } else { NO_LIMIT };
                    match c.solve(&assumptions, budget) {
                        SatResult::Sat => assert!(expect && model_ok(&c.s, &clauses, &assumptions)),
                        SatResult::Unsat => assert!(!expect, "iter {iter} step {step}"),
                        SatResult::Unknown => assert!(budget != NO_LIMIT),
                    }
                }
            }
            certified += c.checked;
        }
        assert!(certified > 3000, "only {certified} UNSAT answers");
    }

    #[test]
    fn proofs_pigeonhole_and_circuits() {
        let mut c = Certified::new();
        pigeonhole(&mut c.s, 7, 6);
        assert_eq!(c.solve(&[], NO_LIMIT), SatResult::Unsat);
        // Permanently unsatisfiable: later answers rest on the same empty clause.
        assert_eq!(c.solve(&[pos(0)], NO_LIMIT), SatResult::Unsat);
        assert_eq!(c.checked, 2);

        // Adder commutativity and a multiplier, many incremental queries.
        let mut k = Circuit::new();
        k.s.enable_proof();
        let mut checker = crate::certify::Checker::new();
        let n = 10;
        let (a, b) = (k.word(n), k.word(n));
        let zero = k.constant(false);
        let ab = k.ripple(&a, &b, zero).0;
        let ba = k.ripple(&b, &a, zero).0;
        let d = k.differ(&ab, &ba);
        let p = k.mul(&a, &b);
        let mut rng = Rng(77);
        let mut unsat = 0;
        for i in 0..200 {
            let mut asm = vec![d];
            if i % 3 == 0 {
                asm = k.fix(&a, rng.next() & 0x3ff);
                asm.extend(k.fix(&p, rng.next() & 0x3ff));
            }
            if k.s.solve(&asm, NO_LIMIT) == SatResult::Unsat {
                checker.check(&k.s.take_proof()).unwrap();
                checker.check_unsat(&asm, k.s.unsat_clause().unwrap()).unwrap();
                unsat += 1;
            } else {
                assert!(i % 3 == 0);
            }
        }
        assert!(unsat > 133);
    }

    /// A query the wall clock stopped is recorded as such (`timing::clocked`), for the
    /// verdict it may decide to say `time limit`; one the deterministic budget stopped is not.
    #[test]
    fn a_deadline_that_stops_the_solver_is_recorded() {
        let mut s = Solver::new();
        pigeonhole(&mut s, 9, 8);
        s.deadline = Some(Instant::now());
        // (The deadline is looked at when the count of conflicts is a multiple of 256.)
        s.conflicts = (s.conflicts | 0xff) - 1;
        let (r, struck) = crate::timing::clocked(|| s.solve(&[], NO_LIMIT));
        assert_eq!(r, SatResult::Unknown);
        assert!(struck, "the deadline stopped the solver");

        let mut s = Solver::new();
        pigeonhole(&mut s, 9, 8);
        s.prop_limit = 1000;
        let (r, struck) = crate::timing::clocked(|| s.solve(&[], NO_LIMIT));
        assert_eq!(r, SatResult::Unknown);
        assert!(!struck, "the propagation limit is not the clock");
    }

    /// Performance probes; run with
    /// `cargo test --release sat -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn perf_probe() {
        let t = Instant::now();
        let mut s = Solver::new();
        pigeonhole(&mut s, 9, 8);
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Unsat);
        eprintln!("php(9,8): {:?}, stats {:?}", t.elapsed(), s.stats());

        let t = Instant::now();
        let mut s = Solver::new();
        pigeonhole(&mut s, 10, 9);
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Unsat);
        eprintln!("php(10,9): {:?}, stats {:?}", t.elapsed(), s.stats());

        for n in [6, 7, 8] {
            let t = Instant::now();
            let mut c = Circuit::new();
            let (a, b) = (c.word(n), c.word(n));
            let ab = c.mul_wide(&a, &b);
            let ba = c.mul_wide(&b, &a);
            let d = c.differ(&ab, &ba);
            assert_eq!(c.s.solve(&[d], NO_LIMIT), SatResult::Unsat);
            eprintln!(
                "mul {n}x{n} commutativity ({} vars, {} clauses): {:?}, stats {:?}",
                c.s.num_vars(),
                c.s.num_clauses(),
                t.elapsed(),
                c.s.stats()
            );
        }

        let t = Instant::now();
        let mut c = Circuit::new();
        let (x, y, z) = (c.word(32), c.word(32), c.word(32));
        let zero = c.constant(false);
        let xy = c.ripple(&x, &y, zero).0;
        let l = c.ripple(&xy, &z, zero).0;
        let yz = c.ripple(&y, &z, zero).0;
        let r = c.ripple(&x, &yz, zero).0;
        let d = c.differ(&l, &r);
        assert_eq!(c.s.solve(&[d], NO_LIMIT), SatResult::Unsat);
        eprintln!("assoc32: {:?}, stats {:?}", t.elapsed(), c.s.stats());

        let t = Instant::now();
        let mut c = Circuit::new();
        let (a, b) = (c.word(32), c.word(32));
        let p = c.mul(&a, &b);
        let mut asm = c.fix(&a, 0x9e37_79b9);
        asm.extend(c.fix(&b, 0x85eb_ca6b));
        assert_eq!(c.s.solve(&asm, NO_LIMIT), SatResult::Sat);
        assert_eq!(c.value(&p), (0x9e37_79b9u64 * 0x85eb_ca6b) & 0xffff_ffff);
        eprintln!(
            "mul32 evaluation ({} clauses): {:?}, stats {:?}",
            c.s.num_clauses(),
            t.elapsed(),
            c.s.stats()
        );
    }

    /// Is there an assignment satisfying everything?  (Exhaustively up to 16 variables,
    /// otherwise by a fresh solver.)
    fn oracle(nvars: u32, clauses: &[Vec<Lit>], assumptions: &[Lit]) -> bool {
        if nvars <= 16 {
            return brute_force(nvars, clauses, assumptions);
        }
        let mut f = Solver::new();
        for c in clauses {
            f.add_clause(c);
        }
        f.solve(assumptions, NO_LIMIT) == SatResult::Sat
    }

    /// The ways the prover drives a solver, interleaved at random on one solver: clauses
    /// added between calls, pinned variables, focused and ordinary solves under assumptions (on variables
    /// inside or outside the focus), stopped by a conflict budget, by the propagation limit,
    /// or by a deadline already past (as on a loaded machine, at the conflict where it is
    /// checked), with aggressive clause-database reduction and compaction.  No call may
    /// panic (in particular conflict analysis, see #56), an `Unsat` answer must be right,
    /// an ordinary `Sat` answer must come with a model, and an unbounded solve afterwards
    /// must still answer correctly.
    #[test]
    fn random_interleavings_of_budgets_focus_and_reuse() {
        for (seed, iters, big) in [
            (0x1234_5678_9abc_def1u64, 1500, false),
            (0x5eed_0056_0056_0056, 300, true),
        ] {
            let mut rng = Rng(seed);
            for iter in 0..iters {
                let nvars = if big {
                    20 + rng.below(60) as u32
                } else {
                    4 + rng.below(11) as u32
                };
                let mut s = Solver::new();
                if rng.below(3) == 0 {
                    s.reduce_first = 1 + rng.below(3);
                    s.reduce_inc = rng.below(2);
                    s.next_reduce = s.reduce_first;
                    s.always_gc = rng.below(2) == 0;
                }
                let mut clauses: Vec<Vec<Lit>> = Vec::new();
                let mixed = rng.below(2) == 0;
                for step in 0..30 {
                    let what = format!("seed {seed:#x} iter {iter} step {step}");
                    let op = rng.below(8);
                    match op {
                        0..=2 => {
                            for _ in 0..1 + rng.below(nvars as u64) {
                                let c = random_clause(&mut rng, nvars, mixed);
                                s.add_clause(&c);
                                clauses.push(c);
                            }
                            continue;
                        }
                        3 => {
                            s.pin(rng.below(nvars as u64) as u32);
                            continue;
                        }
                        _ => {}
                    }
                    let vars: Vec<u32> = (0..nvars).filter(|_| rng.below(3) != 0).collect();
                    let assumptions: Vec<Lit> = (0..rng.below(4)).map(|_| rng.lit(nvars)).collect();
                    let budget = if rng.below(2) == 0 { 1 + rng.below(20) } else { NO_LIMIT };
                    if rng.below(3) == 0 {
                        s.prop_limit = s.propagations + rng.below(40);
                    }
                    if rng.below(4) == 0 {
                        // The deadline is looked at when the count of conflicts is a multiple
                        // of 256: one of the next few.
                        s.deadline = Some(Instant::now());
                        s.conflicts = (s.conflicts | 0xff) - rng.below(3);
                    }
                    let focused = op < 6;
                    let r = if focused {
                        s.solve_focused(&assumptions, budget, &vars)
                    } else {
                        s.solve(&assumptions, budget)
                    };
                    s.prop_limit = u64::MAX;
                    s.deadline = None;
                    assert_eq!(s.decision_level(), 0, "{what}");
                    match r {
                        SatResult::Unsat => assert!(!oracle(nvars, &clauses, &assumptions), "{what}"),
                        SatResult::Sat if !focused => assert!(model_ok(&s, &clauses, &assumptions), "{what}"),
                        _ => {}
                    }
                }
                let what = format!("seed {seed:#x} iter {iter} at the end");
                let expect = oracle(nvars, &clauses, &[]);
                match s.solve(&[], NO_LIMIT) {
                    SatResult::Sat => assert!(expect && model_ok(&s, &clauses, &[]), "{what}"),
                    r => assert!(r == SatResult::Unsat && !expect, "{what}"),
                }
            }
        }
    }

    /// `random_interleavings_of_budgets_focus_and_reuse` on circuits (gates over inputs, as
    /// the prover blasts them) with many assumptions, so that the search goes tens of levels
    /// deep, the state checked at every step (`paranoid`).  `CVERIF_SAT_FUZZ=<iterations>`
    /// runs it longer, from seed `CVERIF_SAT_FUZZ_SEED`.
    #[test]
    fn random_circuits_with_many_assumptions() {
        let iters: u64 = std::env::var("CVERIF_SAT_FUZZ")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(40);
        let seed0: u64 = std::env::var("CVERIF_SAT_FUZZ_SEED")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(7);
        for iter in 0..iters {
            let seed = (seed0 << 32) ^ iter ^ 0x9e37_79b9_7f4a_7c15;
            let mut rng = Rng(seed | 1);
            let mut s = Solver::new();
            s.paranoid = true;
            if rng.below(2) == 0 {
                s.reduce_first = 1 + rng.below(20);
                s.reduce_inc = rng.below(5);
                s.next_reduce = s.reduce_first;
                s.always_gc = rng.below(2) == 0;
            }
            let mut clauses: Vec<Vec<Lit>> = Vec::new();
            let add = |s: &mut Solver, clauses: &mut Vec<Vec<Lit>>, c: Vec<Lit>| {
                s.add_clause(&c);
                clauses.push(c);
            };
            let mut nvars = 0u32;
            let mut gates: Vec<u32> = Vec::new();
            let steps: u64 = std::env::var("CVERIF_SAT_FUZZ_STEPS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(40);
            for step in 0..steps {
                let what = format!("seed {seed:#x} step {step}");
                let op = rng.below(10);
                if op < 3 || gates.len() < 8 {
                    // New inputs and gates over what exists.
                    for _ in 0..1 + rng.below(4) {
                        let v = s.new_var();
                        nvars = nvars.max(v + 1);
                        gates.push(v);
                    }
                    for _ in 0..5 + rng.below(40) {
                        let g = s.new_var();
                        nvars = nvars.max(g + 1);
                        let a = Lit::new(gates[rng.below(gates.len() as u64) as usize], rng.below(2) == 0);
                        let b = Lit::new(gates[rng.below(gates.len() as u64) as usize], rng.below(2) == 0);
                        let gl = Lit::new(g, false);
                        if a.var() == b.var() {
                            continue;
                        }
                        if rng.below(3) == 0 {
                            // g = a xor b
                            add(&mut s, &mut clauses, vec![!gl, a, b]);
                            add(&mut s, &mut clauses, vec![!gl, !a, !b]);
                            add(&mut s, &mut clauses, vec![gl, !a, b]);
                            add(&mut s, &mut clauses, vec![gl, a, !b]);
                        } else {
                            // g = a and b
                            add(&mut s, &mut clauses, vec![!gl, a]);
                            add(&mut s, &mut clauses, vec![!gl, b]);
                            add(&mut s, &mut clauses, vec![gl, !a, !b]);
                        }
                        gates.push(g);
                    }
                    if rng.below(4) == 0 {
                        let c: Vec<Lit> = (0..1 + rng.below(4))
                            .map(|_| Lit::new(gates[rng.below(gates.len() as u64) as usize], rng.below(2) == 0))
                            .collect();
                        add(&mut s, &mut clauses, c);
                    }
                    continue;
                }
                if op == 3 {
                    s.pin(gates[rng.below(gates.len() as u64) as usize]);
                    continue;
                }
                let pick = |rng: &mut Rng| Lit::new(gates[rng.below(gates.len() as u64) as usize], rng.below(2) == 0);
                let nass = rng.below(80);
                let assumptions: Vec<Lit> = (0..nass).map(|_| pick(&mut rng)).collect();
                let focused = op < 7;
                let vars: Vec<u32> = if focused {
                    let keep = 1 + rng.below(4);
                    (0..nvars).filter(|_| rng.below(keep + 1) != 0).collect()
                } else {
                    Vec::new()
                };
                let budget = if rng.below(2) == 0 {
                    1 + rng.below(200)
                } else {
                    NO_LIMIT
                };
                if rng.below(3) == 0 {
                    s.prop_limit = s.propagations + rng.below(4000);
                }
                let r = if focused {
                    s.solve_focused(&assumptions, budget, &vars)
                } else {
                    s.solve(&assumptions, budget)
                };
                s.prop_limit = u64::MAX;
                assert_eq!(s.decision_level(), 0, "{what}");
                if let Some(e) = s.state_error(true) {
                    panic!("{what}: {e}");
                }
                match r {
                    SatResult::Unsat => assert!(!oracle(nvars, &clauses, &assumptions), "{what}: wrong UNSAT"),
                    SatResult::Sat if !focused => assert!(model_ok(&s, &clauses, &assumptions), "{what}"),
                    _ => {}
                }
            }
        }
    }

    /// Interrupt a focused solve after a watch moved and a conflict left part of the
    /// same list unvisited (#254). Repeat one assumption to reach level 506 (#287)
    /// with only nine variables, so every answer after reuse can be checked exhaustively.
    #[test]
    fn interrupted_focused_solves_preserve_watches_and_trail_levels() {
        let [a, b, gate, c, d, e, f, root, other] = [0, 1, 2, 3, 4, 5, 6, 7, 8].map(pos);
        let clauses = [
            vec![root, b],
            vec![root, !b],
            vec![a, c, d], // moves the watch of a
            vec![a, b, !gate],
            vec![a, !b, !gate], // conflicts before the next watch
            vec![a, e, f],
            vec![!root, other],
            vec![!root, gate, !c], // added while root awaits propagation
        ];
        let (later, initial) = clauses.split_last().unwrap();
        let focus = [a.var(), b.var(), gate.var()];
        for logged in [false, true] {
            let mut s = Solver::new();
            if logged {
                s.enable_proof();
            }
            s.paranoid = true;
            s.always_gc = true;
            for clause in initial {
                assert!(s.add_clause(clause));
            }
            // Learn (a or !gate), backjump over the empty levels to gate, then
            // hit the conflict budget. The call must undo both assignments.
            let mut assumptions = vec![gate; 505];
            assumptions.push(!a);
            assert_eq!(s.solve_focused(&assumptions, 1, &focus), SatResult::Unknown);
            assert_eq!(s.state_error(true), None);
            assert!(s.trail.is_empty());
            assert_eq!(s.learnts.len(), 1);

            // The clock stops the next solve just after it learns a unit at level 0.
            s.clock_at = Some(s.conflicts + 1);
            let (answer, late) = crate::timing::clocked(|| s.solve_focused(&[!root], NO_LIMIT, &[root.var(), b.var()]));
            assert!(late);
            assert_eq!(answer, SatResult::Unknown);
            assert_eq!(s.trail, [root]);
            assert_eq!(s.qhead, 0);
            assert_eq!(s.state_error(true), None);
            assert!(s.add_clause(later));

            // Propagate `root` with `other` outside the focus, compact away the first
            // two clauses, and stop again. Both moved and untouched watches survive.
            s.prop_limit = s.propagations + 1;
            assert_eq!(s.solve_focused(&[], NO_LIMIT, &focus), SatResult::Unknown);
            assert!(s.compactions > 0);
            assert_eq!(s.qhead, 1);
            assert!(s.val(other) >= V_UNDEF);
            assert_eq!(s.state_error(true), None);

            s.prop_limit = NO_LIMIT;
            for assumptions in [
                &[!a, !c, !d][..],
                &[!a, !e, !f],
                &[gate, !a],
                &[!other],
                &[!gate, c],
                &[!a, !c, !e],
                &[],
            ] {
                check(&mut s, 9, &clauses, assumptions, "after interruption");
                assert_eq!(s.state_error(true), None);
            }
        }
    }

    /// A state conflict analysis cannot work from (here a reason lost, as memory that
    /// changed under the solver would lose it) is reported with what is wrong in it, and the
    /// state checker names the same defect.
    #[test]
    fn broken_state_is_described() {
        let (a, b, c, d) = (0, 1, 2, 3);
        let mut s = Solver::new();
        s.add_clause(&[neg(a), pos(b)]);
        s.add_clause(&[neg(a), pos(c)]);
        s.add_clause(&[neg(b), neg(c), pos(d)]);
        s.add_clause(&[neg(b), neg(c), neg(d)]);
        s.trail_lim.push(s.trail.len());
        s.enqueue(pos(a), NO_REF);
        let confl = s.propagate();
        assert_ne!(confl, NO_REF);
        assert_eq!(s.state_error(true), None);
        s.vardata[b as usize].reason = NO_REF;
        let diagnostic = "trail literal Lit(2) at 1 has no reason inside level 1";
        assert!(s.state_error(true).is_some_and(|e| e.contains(diagnostic)));
        let what = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.analyze(confl)))
            .expect_err("analysis notices the lost reason");
        let what = what.downcast_ref::<String>().expect("a message");
        assert!(what.contains("no reason before the first UIP"), "{what}");
        assert!(what.contains("left: [variable 0 value 0 level 1"), "{what}");
        assert!(what.contains(diagnostic), "{what}");
    }

    #[test]
    fn trail_levels_guard_learning_and_backtracking() {
        let fail = |f: &mut dyn FnMut()| {
            let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
                .expect_err("a bad level must stop the search");
            *e.downcast::<String>().expect("a message")
        };
        for logged in [false, true] {
            // One propagated literal is enough for a spurious first UIP if
            // a level above the current one is counted as current (#287).
            let conflict = || {
                let mut s = Solver::new();
                if logged {
                    s.enable_proof();
                }
                s.add_clause(&[neg(0), neg(1), pos(2)]);
                s.add_clause(&[neg(0), neg(1), neg(2)]);
                for i in 0..2 {
                    s.trail_lim.push(s.trail.len());
                    s.enqueue(pos(i), NO_REF);
                }
                let cr = s.propagate();
                assert_ne!(cr, NO_REF);
                assert_eq!(s.state_error(true), None);
                (s, cr)
            };
            let (mut s, cr) = conflict();
            s.vardata[2].level = 3;
            let msg = fail(&mut || {
                s.analyze(cr);
            });
            assert!(msg.contains("level 3 above the current level 2"), "{msg}");
            assert!(msg.contains("at 2 has level 3 where its position says 2"), "{msg}");

            // In the reverse direction, variable 2 is counted as a
            // premise but would be selected as the asserting literal.
            let (mut s, cr) = conflict();
            s.vardata[2].level = 1;
            let msg = fail(&mut || {
                s.analyze(cr);
            });
            assert!(msg.contains("marked literal outside level 2"), "{msg}");
            assert!(msg.contains("at 2 has level 1 where its position says 2"), "{msg}");

            // The level starts too late. Do not find the next marked
            // variable on the other side of that boundary.
            let (mut s, cr) = conflict();
            s.trail_lim[1] = 2;
            let msg = fail(&mut || {
                s.analyze(cr);
            });
            assert!(msg.contains("exhausted level 2"), "{msg}");

            // a implies q, and q conflicts with b. If q looks like a root
            // fact, analysis can learn !b, even though b is possible with
            // a and q false. Neither neighbour of the cut at zero is q.
            let [a, q, b, c] = [0, 1, 2, 3].map(pos);
            let clauses = [vec![!a, q], vec![!q, !b, c], vec![!q, !b, !c]];
            assert!(brute_force(4, &clauses, &[b]));
            let mut s = Solver::new();
            if logged {
                s.enable_proof();
            }
            for clause in &clauses {
                s.add_clause(clause);
            }
            s.trail_lim.push(0);
            s.enqueue(a, NO_REF);
            assert_eq!(s.propagate(), NO_REF);
            s.trail_lim.push(s.trail.len());
            s.enqueue(b, NO_REF);
            let cr = s.propagate();
            assert_ne!(cr, NO_REF);
            assert_eq!(s.trail, [a, q, b, c]);
            assert_eq!(s.state_error(true), None);
            s.vardata[q.var() as usize].level = 0;
            let msg = fail(&mut || {
                let (bt, _) = s.analyze(cr);
                s.cancel_until(bt);
            });
            assert!(msg.contains("at 1 has level 0 where its position says 1"), "{msg}");

            // Both levels will be discarded. A plausible but misplaced
            // level must still be diagnosed before the trail disappears.
            let (mut s, _) = conflict();
            s.vardata[2].level = 1;
            let msg = fail(&mut || s.cancel_until(0));
            assert!(msg.contains("at 2 has level 1 where its position says 2"), "{msg}");
            let (mut s, _) = conflict();
            s.vardata[2].reason = NO_REF;
            let msg = fail(&mut || s.cancel_until(0));
            assert!(msg.contains("at 2 has no reason inside level 2"), "{msg}");

            // A reason can also be missing below the last assignment.
            // The higher level will already be unassigned when the
            // backjump finds it. Report the missing reason itself.
            let mut s = Solver::new();
            if logged {
                s.enable_proof();
            }
            s.add_clause(&[neg(0), pos(1)]);
            s.add_clause(&[neg(2), pos(3)]);
            for choice in [pos(0), pos(2)] {
                s.trail_lim.push(s.trail.len());
                s.enqueue(choice, NO_REF);
                assert_eq!(s.propagate(), NO_REF);
            }
            assert_eq!(s.trail, [pos(0), pos(1), pos(2), pos(3)]);
            assert_eq!(s.state_error(true), None);
            s.vardata[1].reason = NO_REF;
            let msg = fail(&mut || s.cancel_until(0));
            assert!(msg.contains("at 1 has no reason inside level 1"), "{msg}");

            for cut in [0, 2, 4] {
                let (mut s, _) = conflict();
                s.trail_lim[1] = cut;
                let msg = fail(&mut || s.cancel_until(1));
                assert!(msg.contains("invalid trail cut"), "{msg}");
                assert_eq!(s.trail.len(), 3);
            }
            let (mut s, _) = conflict();
            s.cancel_until(1);
            // An already-satisfied assumption introduces an empty level.
            s.trail_lim.push(1);
            s.trail_lim.push(1);
            s.enqueue(neg(1), NO_REF);
            s.cancel_until(2);
            s.cancel_until(1);
            s.cancel_until(0);
            assert_eq!(s.state_error(true), None);
        }
    }

    #[test]
    fn a_stray_binary_watch_cannot_refute_a_satisfiable_problem() {
        // (a or b), !b, !c has a model with a true. A copy of a's
        // watcher in c's list acts as (c or b). Depending on the order,
        // that either propagates b or reports an immediate conflict.
        let [a, b, c] = [0, 1, 2].map(pos);
        assert!(brute_force(3, &[vec![a, b]], &[!b, !c]));
        for logged in [false, true] {
            for conflict in [false, true] {
                let mut s = Solver::new();
                if logged {
                    s.enable_proof();
                }
                s.add_clause(&[a, b]);
                s.ensure_var(c.var());
                let stray = s.watches[(!a).0 as usize][0];
                s.watches[(!c).0 as usize].push(stray);
                // Queue both units before propagation to exercise the
                // conflict path without first propagating !b.
                s.enqueue(!c, NO_REF);
                if conflict {
                    s.enqueue(!b, NO_REF);
                }
                let what = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.propagate()))
                    .expect_err("a binary watcher in the wrong list must stop propagation");
                let what = what.downcast_ref::<String>().unwrap();
                assert!(
                    what.contains("invalid watch of Lit(4) with blocker Lit(2) at clause 0 "),
                    "{what}"
                );
                assert!(what.contains("none of the clause's 2 literals is that one"), "{what}");
                assert_eq!(s.trail.len(), if conflict { 2 } else { 1 });
            }
        }
    }

    #[test]
    fn a_stale_watch_must_not_reactivate_a_deleted_clause() {
        for logged in [false, true] {
            let mut s = Solver::new();
            if logged {
                s.enable_proof();
            }
            // Leave enough live clauses for a sweep without compaction.
            for v in [0, 3, 6, 9, 12] {
                s.add_clause(&[pos(v), pos(v + 1), pos(v + 2)]);
            }
            let index = neg(0).0 as usize;
            let stale = s.watches[index][0];
            let deleted = s.clauses.remove(0);
            s.mark_deleted(deleted);
            s.sweep();
            assert!(s.watches[index].is_empty());
            assert_eq!(s.compactions, 0);
            // Inject a stale watcher. The old literals still look like
            // valid watches until the next compaction.
            s.watches[index].push(stale);
            s.enqueue(neg(0), NO_REF);
            let what = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.propagate()))
                .expect_err("a deleted clause must not propagate");
            let what = what.downcast_ref::<String>().unwrap();
            assert!(
                what.contains("invalid watch") && what.contains("and is deleted"),
                "{what}"
            );
        }
    }

    #[test]
    fn stale_watch_is_described_even_if_both_expected_watches_remain() {
        for logged in [false, true] {
            let mut s = Solver::new();
            if logged {
                s.enable_proof();
            }
            s.add_clause(&[pos(0), pos(1), pos(2)]);
            assert_eq!(s.state_error(true), None);
            // A watch into the middle of the clause, where an arbitrary
            // word would be read as a length. The two real watches remain.
            let extra = Watcher {
                cref: 4,
                blocker: pos(1),
            };
            s.watches[neg(2).0 as usize].push(extra);
            assert!(s.state_error(true).unwrap().contains("extra watch"));
            s.enqueue(neg(2), NO_REF);
            let what = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.propagate()))
                .expect_err("bad watch must stop propagation");
            let what = what.downcast_ref::<String>().unwrap();
            assert!(
                what.contains("invalid watch") && what.contains("clause 4 in 6 words"),
                "{what}"
            );
        }
    }

    /// The state the two reports of issue #254 show: a watcher of a clause left in the list
    /// of a literal that the clause has stopped watching (its watch moved on to another
    /// literal, as propagation moves it).  Propagation stops at it, and says what tells
    /// that state from a reference to something that is no clause: the clause holds the
    /// literal, past its first two, and its own two watchers are where they belong.
    #[test]
    fn a_watcher_left_behind_is_described() {
        for logged in [false, true] {
            let mut s = Solver::new();
            if logged {
                s.enable_proof();
            }
            s.add_clause(&[pos(0), pos(1), pos(2)]);
            let id = s.arena[ID];
            let left = s.watches[neg(0).0 as usize][0];
            assert_eq!((left.cref, left.blocker), (0, pos(1)));
            // The first literal is made false: the clause watches its third one instead.
            s.trail_lim.push(s.trail.len());
            s.enqueue(neg(0), NO_REF);
            assert_eq!(s.propagate(), NO_REF);
            s.cancel_until(0);
            assert_eq!(s.arena[HDR..HDR + 3], [pos(1).0, pos(2).0, pos(0).0]);
            assert_eq!(s.state_error(true), None);
            // The watcher that was taken out of the list is there again.
            s.watches[neg(0).0 as usize].push(left);
            let e = s.state_error(true).expect("the state is broken");
            assert!(e.contains("unexpected watch of Lit(0) at clause 0"), "{e}");
            s.trail_lim.push(s.trail.len());
            s.enqueue(neg(0), NO_REF);
            let what = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.propagate()))
                .expect_err("the watcher stops propagation");
            let what = what.downcast_ref::<String>().expect("a message");
            let start = format!(
                "invalid watch of Lit(0) with blocker Lit(2) at clause 0 in 6 words, header and first literals [3, 0, {id}, 2, 4];"
            );
            for part in [
                start.as_str(),
                "the clause has the literal at position 2 of 3;",
                "watched 2 time(s) from other lists (of [Lit(2), Lit(4)]) and 0 more time(s) from this one;",
                "of the other watchers, 0 of 0 in this list and 0 of 2 in the other lists (0 of them) are wrong as well;",
                "0 conflict(s), 0 compaction(s)",
            ] {
                assert!(what.contains(part), "{part}: {what}");
            }
        }
    }

    /// A compaction of the arena goes through with watches that are whole, and refuses any
    /// that are not, in a release build too, whatever is wrong with them.  The first case
    /// is the one that matters for the answers: the watcher left behind of
    /// `a_watcher_left_behind_is_described`, whose clause is then deleted.  The sweep takes
    /// the watchers of a deleted clause out of the lists of its first two literals, so that
    /// one stays; the compaction gave it the clause's length as its new place, the middle
    /// of whatever clause came first in the new arena, and propagation could take the words
    /// there for a clause.
    #[test]
    fn a_compaction_refuses_watches_that_are_not_whole() {
        let compact = |spoil: &dyn Fn(&mut Solver)| -> String {
            let mut s = Solver::new();
            s.add_clause(&[pos(0), pos(1), pos(2)]);
            s.add_clause(&[pos(3), pos(4), pos(5)]);
            s.add_clause(&[pos(6), pos(7)]);
            s.add_clause(&[neg(3), neg(4), pos(6), pos(7)]);
            assert_eq!(s.clauses, [0, 6, 12, 17]);
            assert_eq!(s.state_error(true), None);
            spoil(&mut s);
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.collect_garbage())) {
                Ok(()) => {
                    assert_eq!(s.state_error(true), None);
                    assert_eq!((s.compactions, s.wasted), (1, 0));
                    assert_eq!(s.solve(&[neg(0), neg(1), neg(6)], NO_LIMIT), SatResult::Sat);
                    assert!(s.model_value(2) && s.model_value(7));
                    assert_eq!(s.solve(&[neg(6), neg(7)], NO_LIMIT), SatResult::Unsat);
                    String::new()
                }
                Err(e) => e.downcast_ref::<String>().expect("a message").clone(),
            }
        };
        let list = |l: Lit| (!l).0 as usize;
        // Whole, with and without a clause deleted before it.
        assert_eq!(compact(&|_| ()), "");
        let delete = |s: &mut Solver, cr: u32| {
            s.clauses.retain(|&c| c != cr);
            s.mark_deleted(cr);
            let lists = std::mem::take(&mut s.swept);
            for l in lists {
                let arena = &s.arena;
                s.watches[l as usize].retain(|w| arena[(w.cref & !BIN) as usize + 1] & F_DELETED == 0);
            }
        };
        assert_eq!(compact(&|s| delete(s, 6)), "");
        // The watcher left behind (see above), its clause kept and its clause deleted.
        let leave_behind = |s: &mut Solver| {
            let left = s.watches[list(pos(0))][0];
            s.trail_lim.push(s.trail.len());
            s.enqueue(neg(0), NO_REF);
            assert_eq!(s.propagate(), NO_REF);
            s.cancel_until(0);
            s.watches[list(pos(0))].push(left);
        };
        let what = compact(&leave_behind);
        assert!(
            what.contains("the watcher of Lit(0) with blocker Lit(2) at clause 0 in 24 words refers to a clause that does not watch that literal (its first two: [2, 4])"),
            "{what}"
        );
        let what = compact(&|s| {
            leave_behind(s);
            delete(s, 0);
        });
        assert!(
            what.contains(
                "the watcher of Lit(0) with blocker Lit(2) at clause 0 in 24 words refers to a clause that is deleted"
            ),
            "{what}"
        );
        assert!(what.contains("0 compaction(s) before this one"), "{what}");
        // The watchers of a clause that is not deleted and not listed either.
        let what = compact(&|s| s.clauses.retain(|&c| c != 6));
        assert!(
            what.contains("at clause 6 in 24 words refers to a clause that is not listed"),
            "{what}"
        );
        // A watcher twice, a watcher missing, one of the wrong kind, one of no clause.
        let what = compact(&|s| {
            let twice = s.watches[list(pos(4))][0];
            s.watches[list(pos(4))].push(twice);
        });
        assert!(
            what.contains("is the second watcher of that literal for its clause"),
            "{what}"
        );
        let what = compact(&|s| s.watches[list(pos(7))].truncate(0));
        assert!(what.contains("7 watcher(s) for 4 clause(s)"), "{what}");
        let what = compact(&|s| s.watches[list(pos(6))][0].cref &= !BIN);
        assert!(
            what.contains("is marked binary where the clause is not, or the reverse"),
            "{what}"
        );
        for (lit, blocker) in [(pos(6), pos(6)), (pos(7), neg(6)), (pos(7), pos(0))] {
            let what = compact(&|s| s.watches[list(lit)][0].blocker = blocker);
            assert!(what.contains("wrong blocker for the binary clause [12, 14]"), "{what}");
        }
        // When the other watch moves, its old literal is still a valid
        // blocker. A literal outside the clause could skip propagation.
        assert_eq!(compact(&|s| s.watches[list(pos(0))][0].blocker = pos(2)), "");
        for blocker in [pos(0), neg(2), pos(3)] {
            let what = compact(&|s| s.watches[list(pos(0))][0].blocker = blocker);
            assert!(what.contains("wrong blocker for the clause of length 3"), "{what}");
        }
        let what = compact(&|s| s.watches[list(pos(3))][0].cref = 8);
        assert!(
            what.contains("at clause 8 in 24 words refers to no clause (the words there: [0, 6, 8, 10, 12])"),
            "{what}"
        );
        let what = compact(&|s| s.watches[list(pos(3))][0].cref = 4000);
        assert!(
            what.contains("at clause 4000 in 24 words refers to no clause (the words there: [])"),
            "{what}"
        );
    }

    /// A solver that a call unwound from refuses every further call (the prover keeps none
    /// past a verification that unwound; this is what makes sure of it).  What the refusal
    /// is for: the search state is left as it was, here with the first assumption still
    /// assigned, and a clause added then loses the literals that are false under it, so
    /// that the clauses are found unsatisfiable when they are not.
    #[test]
    fn a_solver_that_unwound_is_not_used_again() {
        let (a, d, b, c) = (0, 1, 2, 3);
        let unwound = || {
            let mut s = Solver::new();
            s.add_clause(&[neg(a), neg(d), pos(b)]);
            s.add_clause(&[neg(d), neg(b), pos(c)]);
            s.add_clause(&[neg(d), neg(b), neg(c)]);
            // (The first conflict, under the two assumptions: `!d || !a` is learnt, and the
            // search is back at the first assumption.)
            s.unwind_at = Some(1);
            let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.solve(&[pos(a), pos(d)], NO_LIMIT)))
                .expect_err("the solve unwinds");
            assert!(
                e.downcast_ref::<String>()
                    .is_some_and(|m| m.contains("unwinding from the search"))
            );
            s.unwind_at = None;
            assert_eq!((s.decision_level(), s.val(pos(a)), s.val(pos(d))), (1, V_TRUE, V_FALSE));
            s
        };
        let refused = |call: &dyn Fn(&mut Solver)| {
            let mut s = unwound();
            s.record = Some(Box::default());
            let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| call(&mut s)))
                .expect_err("the solver is not used again");
            let e = e.downcast_ref::<String>().expect("a message");
            assert!(
                e.contains("the solver is used after a call to it unwound") && e.contains("decision level 1"),
                "{e}"
            );
            // Refuse before recording another call or preparing a focus.
            assert!(s.record.as_ref().unwrap().ops.is_empty());
            assert_eq!(s.num_vars(), 4);
            assert!(!s.focused && s.focus.heap.is_empty());
        };
        refused(&|s| {
            s.add_clause(&[neg(a)]);
        });
        refused(&|s| {
            s.add_clause(&[pos(b), pos(c), pos(4), pos(5)]);
        });
        refused(&|s| {
            s.solve(&[], NO_LIMIT);
        });
        refused(&|s| {
            s.solve_focused(&[pos(d)], NO_LIMIT, &[a, d, b, c, 4]);
        });
        refused(&|s| {
            s.new_var();
        });
        refused(&|s| s.pin(4));
        refused(&Solver::enable_checking);
        refused(&Solver::enable_proof);
        refused(&|s| {
            s.take_proof();
        });
        // What going on gave: `a` is false in a model of the clauses, and with `!a` added
        // (dropped: `a` is assigned, by the assumption of the solve that unwound) there is
        // none any more.  (A build with debug assertions stops at the decision level.)
        let mut s = unwound();
        s.in_call = false;
        let went_on = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let added = s.add_clause(&[neg(a)]);
            (added, s.solve(&[], NO_LIMIT))
        }));
        if cfg!(debug_assertions) {
            assert!(went_on.is_err());
        } else {
            assert_eq!(went_on.ok(), Some((false, SatResult::Unsat)));
        }
        // And a solver whose calls all came to their end goes on, also after a solve that a
        // budget stopped.
        let mut s = Solver::new();
        pigeonhole(&mut s, 7, 6);
        assert_eq!(s.solve(&[], 3), SatResult::Unknown);
        assert!(!s.in_call);
        s.add_clause(&[neg(a)]);
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Unsat);
        assert!(!s.add_clause(&[pos(a)]) && !s.in_call);
    }

    /// The debugging aid `CVERIF_SAT_CHECK` (here set on the solver): a state that is
    /// broken is reported at the next solve, before any work on it.
    #[test]
    fn a_checked_solver_reports_a_broken_state_at_the_next_solve() {
        let mut s = Solver::new();
        s.check = true;
        s.record = Some(Box::default());
        s.add_clause(&[pos(0), pos(1), pos(2)]);
        s.add_clause(&[neg(0), pos(1), neg(2)]);
        assert_eq!(s.solve(&[neg(1)], NO_LIMIT), SatResult::Sat);
        let i = s.watches.iter().position(|ws| !ws.is_empty()).expect("a watcher");
        let twice = s.watches[i][0];
        s.watches[i].push(twice);
        let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            s.solve(&[neg(0), neg(1), neg(2)], NO_LIMIT)
        }))
        .expect_err("the state is checked");
        let e = e.downcast_ref::<String>().expect("a message");
        assert!(
            e.contains("the state of the solver is broken before a solve") && e.contains("unexpected watch of"),
            "{e}"
        );
        // The record includes the call that triggered the check. The
        // duplicate watcher was injected outside the recorded calls.
        let (_, answers) = Record::replay(&s.record.as_ref().unwrap().ops, true);
        assert_eq!(answers, [SatResult::Sat, SatResult::Unsat]);
    }

    /// How a word of `Words` is computed from the words before it.
    #[derive(Clone, Copy)]
    enum Node {
        Input,
        /// The sum, by three circuits.
        Add(usize, usize),
        AddMaj(usize, usize),
        AddSelect(usize, usize),
        Mul(usize, usize),
        Xor(usize, usize),
    }

    /// Words over one solver, blasted one after the other as the prover blasts the terms of
    /// a function, and what each of them must be for given inputs.
    struct Words {
        c: Circuit,
        width: usize,
        nodes: Vec<Node>,
        lits: Vec<Vec<Lit>>,
        /// The count of the solver's variables when each word was made: those of the word
        /// and of every word before it.
        made: Vec<u32>,
        /// Pairs of words that are equal whatever the inputs are.
        twins: Vec<(usize, usize)>,
        /// By word: the bits of an input that a unit clause has given a value for good,
        /// and those values.
        known: Vec<(u64, u64)>,
    }

    impl Words {
        fn mask(&self) -> u64 {
            (1u64 << self.width) - 1
        }

        fn push(&mut self, node: Node) -> usize {
            let (x, y) = match node {
                Node::Input => (Vec::new(), Vec::new()),
                Node::Add(a, b) | Node::AddMaj(a, b) | Node::AddSelect(a, b) | Node::Mul(a, b) | Node::Xor(a, b) => {
                    (self.lits[a].clone(), self.lits[b].clone())
                }
            };
            let lits = match node {
                Node::Input => self.c.word(self.width),
                Node::Add(..) => {
                    let zero = self.c.constant(false);
                    self.c.ripple(&x, &y, zero).0
                }
                Node::AddMaj(..) => self.c.adder_maj(&x, &y),
                Node::AddSelect(..) => self.c.carry_select(&x, &y, 3).0,
                Node::Mul(..) => self.c.mul(&x, &y),
                Node::Xor(..) => (0..self.width).map(|i| self.c.xor(x[i], y[i])).collect(),
            };
            self.nodes.push(node);
            self.lits.push(lits);
            self.made.push(self.c.s.num_vars());
            self.known.push((0, 0));
            self.nodes.len() - 1
        }

        /// A bit of an input gets its value for good, by a unit clause, as a fact the
        /// prover adds does: what the bit feeds is settled without a search from then on,
        /// and the clauses that are satisfied for good are deleted before the next solve
        /// (in numbers that have the arena compacted).
        fn settle(&mut self, rng: &mut Rng) {
            let i = rng.below(self.nodes.len() as u64) as usize;
            let bit = rng.below(self.width as u64) as usize;
            if !matches!(self.nodes[i], Node::Input) || self.known[i].0 >> bit & 1 == 1 {
                return;
            }
            let value = rng.below(2);
            self.known[i].0 |= 1 << bit;
            self.known[i].1 |= value << bit;
            let l = self.lits[i][bit];
            self.c.clause(&[if value == 1 { l } else { !l }]);
        }

        /// A new word over two of those there are, at times with a twin made another way.
        fn grow(&mut self, rng: &mut Rng) {
            let n = self.nodes.len() as u64;
            let (a, b) = (rng.below(n) as usize, rng.below(n) as usize);
            match rng.below(8) {
                0 => {
                    self.push(Node::Input);
                }
                1 => {
                    self.push(Node::Xor(a, b));
                }
                2..=4 => {
                    let p = self.push(Node::Add(a, b));
                    if rng.below(2) == 0 {
                        let other = if rng.below(2) == 0 {
                            Node::AddMaj(b, a)
                        } else {
                            Node::AddSelect(b, a)
                        };
                        let q = self.push(other);
                        self.twins.push((p, q));
                    }
                }
                _ => {
                    let p = self.push(Node::Mul(a, b));
                    if rng.below(2) == 0 {
                        let q = self.push(Node::Mul(b, a));
                        self.twins.push((p, q));
                    }
                }
            }
        }

        /// What the words up to `upto` are where the inputs among them are `inputs` (by the
        /// index of the word; the entries of the other words are not read).
        fn values(&self, upto: usize, inputs: &[u64]) -> Vec<u64> {
            let mask = self.mask();
            let mut v: Vec<u64> = Vec::with_capacity(upto + 1);
            for i in 0..=upto {
                let x = match self.nodes[i] {
                    Node::Input => inputs[i] & mask,
                    Node::Add(a, b) | Node::AddMaj(a, b) | Node::AddSelect(a, b) => v[a].wrapping_add(v[b]) & mask,
                    Node::Mul(a, b) => v[a].wrapping_mul(v[b]) & mask,
                    Node::Xor(a, b) => v[a] ^ v[b],
                };
                v.push(x);
            }
            v
        }

        /// One query and what follows it, as the prover makes them: under assumptions (the
        /// bits of inputs that are fixed, the bits asked of a word), on all the clauses or
        /// on those of the words up to the one asked about (`solve_focused`), with or
        /// without a budget of conflicts, a limit on propagations, a deadline; after a model,
        /// a clause that excludes it and the same query again.  Every answer is compared
        /// with what the words compute: by all the values of the bits left open where they
        /// are few, by construction else.
        fn query(&mut self, rng: &mut Rng, what: &str) {
            let last = self.nodes.len() - 1;
            let (width, mask) = (self.width, self.mask());
            let base: Vec<u64> = (self.known.iter())
                .map(|&(known, value)| rng.next() & mask & !known | value)
                .collect();
            let fixed = |w: &Words, i: usize, bit: usize| {
                let l = w.lits[i][bit];
                if base[i] >> bit & 1 == 1 { l } else { !l }
            };
            let mut asm: Vec<Lit> = Vec::new();
            // The last word the query is about, and the variables made for it alone.
            let mut top = rng.below(last as u64 + 1) as usize;
            let mut own = 0..0;
            // Whether there is a model.
            let truth: bool;
            // The bits of inputs left open, and their values (bit `k` of each: the bit
            // `free[k]`) under which the assumptions hold.
            let mut free: Vec<(usize, usize)> = Vec::new();
            let mut models: Vec<u64> = Vec::new();
            let mut budget = NO_LIMIT;
            let kind = rng.below(20);
            if kind < 8 && !self.twins.is_empty() {
                // Two words that are equal differ: there is no model, and finding that out
                // takes conflicts (more than the budget, for the wider ones).
                let (p, q) = self.twins[rng.below(self.twins.len() as u64) as usize];
                top = p.max(q);
                let before = self.c.s.num_vars();
                let (lp, lq) = (self.lits[p].clone(), self.lits[q].clone());
                asm.push(self.c.differ(&lp, &lq));
                own = before..self.c.s.num_vars();
                let open = [0, 2, 10][rng.below(3) as usize];
                for i in (0..=top).filter(|&i| matches!(self.nodes[i], Node::Input)) {
                    for bit in 0..width {
                        if open == 0 || rng.below(open) == 0 {
                            continue;
                        }
                        asm.push(fixed(self, i, bit));
                    }
                }
                truth = false;
                budget = 20 + rng.below(if width >= 24 { 1200 } else { 4000 });
            } else if kind < 14 {
                // Some bits of a word are given, and all but a few bits of the inputs.
                let mut all: Vec<(usize, usize)> = (0..=top)
                    .filter(|&i| matches!(self.nodes[i], Node::Input))
                    .flat_map(|i| (0..width).map(move |bit| (i, bit)))
                    .filter(|&(i, bit)| self.known[i].0 >> bit & 1 == 0)
                    .collect();
                for _ in 0..(1 + rng.below(12)).min(all.len() as u64) {
                    free.push(all.swap_remove(rng.below(all.len() as u64) as usize));
                }
                asm.extend(all.iter().map(|&(i, bit)| fixed(self, i, bit)));
                let with = |combo: u64| {
                    let mut inputs = base.clone();
                    for (k, &(i, bit)) in free.iter().enumerate() {
                        inputs[i] = inputs[i] & !(1 << bit) | (combo >> k & 1) << bit;
                    }
                    inputs
                };
                let asked = (rng.next() & mask) | 1 << rng.below(width as u64);
                let target = if rng.below(2) == 0 {
                    self.values(top, &with(rng.next()))[top]
                } else {
                    rng.next() & mask
                };
                models = (0..1u64 << free.len())
                    .filter(|&combo| (self.values(top, &with(combo))[top] ^ target) & asked == 0)
                    .collect();
                truth = !models.is_empty();
                for bit in (0..width).filter(|&bit| asked >> bit & 1 == 1) {
                    let l = self.lits[top][bit];
                    asm.push(if target >> bit & 1 == 1 { l } else { !l });
                }
                if rng.below(2) == 0 {
                    budget = 1 + rng.below(300);
                }
            } else {
                // The inputs are all given, and one bit of a word, right or wrong.
                for i in (0..=last).filter(|&i| matches!(self.nodes[i], Node::Input)) {
                    asm.extend((0..width).map(|bit| fixed(self, i, bit)));
                }
                let (bit, wrong) = (rng.below(width as u64) as usize, rng.below(2) == 0);
                let l = self.lits[top][bit];
                asm.push(if (self.values(top, &base)[top] >> bit & 1 == 1) != wrong {
                    l
                } else {
                    !l
                });
                truth = !wrong;
            }
            // On all the clauses (0, 1), on those of the words up to `top` (2), or on those
            // of some of their variables (3), where only an `Unsat` says something.
            let mode = rng.below(4);
            let mut vars: Vec<u32> = Vec::new();
            if mode >= 2 {
                vars.extend(0..self.made[top]);
                vars.extend(own);
                if mode == 3 {
                    vars.retain(|_| rng.below(8) != 0);
                }
            }
            if rng.below(6) == 0 {
                self.c.s.prop_limit = self.c.s.propagations + rng.below(50_000);
            }
            if rng.below(10) == 0 {
                // (Looked at when the count of conflicts is a multiple of 256: soon.)
                self.c.s.deadline = Some(Instant::now());
                self.c.s.conflicts = (self.c.s.conflicts | 0xff) - rng.below(3);
            }
            let mut excluded: Vec<u64> = Vec::new();
            for round in 0..4 {
                let what = format!("{what} round {round} (mode {mode}, kind {kind})");
                let r = if mode >= 2 {
                    self.c.s.solve_focused(&asm, budget, &vars)
                } else {
                    self.c.s.solve(&asm, budget)
                };
                assert_eq!(self.c.s.decision_level(), 0, "{what}");
                let expect = if free.is_empty() {
                    truth
                } else {
                    models.len() > excluded.len()
                };
                match r {
                    SatResult::Unsat => {
                        assert!(!expect, "{what}: a wrong UNSAT");
                        break;
                    }
                    SatResult::Sat if mode != 3 => {
                        assert!(expect, "{what}: a wrong SAT");
                        // The model is one of the words: each is what its inputs make it.
                        let upto = if mode == 2 { top } else { last };
                        let model: Vec<u64> = (0..=upto).map(|i| self.c.value(&self.lits[i])).collect();
                        assert_eq!(model, self.values(upto, &model), "{what}");
                        assert!(
                            asm.iter().all(|l| self.c.s.model_value(l.var()) != l.is_neg()),
                            "{what}: an assumption does not hold in the model"
                        );
                        if mode < 2 {
                            assert!(model_ok(&self.c.s, &self.c.clauses, &asm), "{what}");
                        }
                        if free.is_empty() {
                            break;
                        }
                        // Another model, if there is one: this one is excluded by a clause
                        // that an assumption of this query alone turns on.
                        let combo = (free.iter().enumerate()).fold(0u64, |acc, (k, &(i, bit))| {
                            let l = self.lits[i][bit];
                            acc | u64::from(self.c.s.model_value(l.var()) != l.is_neg()) << k
                        });
                        assert!(models.contains(&combo) && !excluded.contains(&combo), "{what}");
                        excluded.push(combo);
                        let on = self.c.fresh();
                        let mut block = vec![!on];
                        for (k, &(i, bit)) in free.iter().enumerate() {
                            let l = self.lits[i][bit];
                            block.push(if combo >> k & 1 == 1 { !l } else { l });
                        }
                        self.c.clause(&block);
                        asm.push(on);
                        if mode == 2 {
                            vars.push(on.var());
                        }
                    }
                    _ => break,
                }
            }
            self.c.s.prop_limit = u64::MAX;
            self.c.s.deadline = None;
        }
    }

    /// One solver driven as the prover drives one, at the sizes the prover's reach (issue
    /// #254: tens of thousands of variables, an arena of millions of words, thousands of
    /// learnt clauses, the default schedule of reductions), with the whole state checked
    /// before and after every solve and after every word added (`each`: after every
    /// clause, and after every propagation of the search).  `schedule`: 0 the default
    /// reductions of the learnt clauses, 1 frequent ones, 2 one every few conflicts with a
    /// compaction each time, 3 frequent ones with proof logging on (the other propagation
    /// loop).  Returns the conflicts, reductions and compactions it made and the words of
    /// its arena.
    fn stress(seed: u64, width: usize, words: usize, queries: usize, schedule: u64, each: bool) -> [u64; 4] {
        let mut rng = Rng(seed | 1);
        let mut w = Words {
            c: Circuit::new(),
            width,
            nodes: Vec::new(),
            lits: Vec::new(),
            made: Vec::new(),
            twins: Vec::new(),
            known: Vec::new(),
        };
        w.c.each = each;
        let s = &mut w.c.s;
        (s.check, s.paranoid) = (true, each);
        if schedule > 0 {
            s.reduce_first = if schedule == 2 {
                1 + rng.below(20)
            } else {
                20 + rng.below(400)
            };
            s.reduce_inc = rng.below(if schedule == 2 { 5 } else { 40 });
            s.next_reduce = s.reduce_first;
            s.always_gc = schedule == 2;
        }
        if schedule == 3 {
            s.enable_proof();
        }
        for _ in 0..3 {
            w.push(Node::Input);
        }
        for q in 0..queries {
            let what = format!("seed {seed:#x} width {width} query {q}");
            if w.nodes.len() < words && (w.nodes.len() < 6 || rng.below(3) != 0) {
                w.grow(&mut rng);
                if let Some(e) = w.c.s.state_error(true) {
                    panic!("{what}: after a word was added: {e}");
                }
            }
            if rng.below(8) == 0 {
                w.c.s.pin(rng.below(w.c.s.num_vars() as u64) as u32);
            }
            if rng.below(6) == 0 {
                w.settle(&mut rng);
                if let Some(e) = w.c.s.state_error(true) {
                    panic!("{what}: after a bit was settled: {e}");
                }
            }
            w.query(&mut rng, &what);
            // (The steps of the proof so far are not kept.)
            drop(w.c.s.take_proof());
        }
        if let Some(e) = w.c.s.state_error(true) {
            panic!("seed {seed:#x} width {width}: at the end: {e}");
        }
        let s = &w.c.s;
        [s.conflicts, s.reductions, s.compactions, s.arena.len() as u64]
    }

    /// `stress` at several sizes: a small one with every step checked, then larger ones up
    /// to the size of the solvers of issue #254.  `CVERIF_SAT_STRESS=<rounds>` runs it that
    /// many times over, each round with other seeds (from `CVERIF_SAT_STRESS_SEED`), and
    /// says what each run exercised; one round is what the tests make.
    #[test]
    fn large_circuits_solved_in_pieces_keep_their_watches() {
        let env = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
        let rounds = env("CVERIF_SAT_STRESS");
        let seed0 = env("CVERIF_SAT_STRESS_SEED").unwrap_or(254);
        // (width, words, queries, schedule, every step checked)
        let mut sizes = vec![
            (5, 14, 60, 2, true),
            (8, 30, 150, 1, false),
            (8, 30, 100, 3, false),
            (12, 40, 100, 0, false),
            (16, 50, 80, 0, false),
        ];
        if !cfg!(debug_assertions) {
            sizes.push((24, 60, 60, 1, false));
            sizes.push((32, 70, 60, 0, false));
        }
        for round in 0..rounds.unwrap_or(1) {
            for (k, &(width, words, queries, schedule, each)) in sizes.iter().enumerate() {
                let seed = (seed0 << 32 | round << 8 | k as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                let t = Instant::now();
                let [conflicts, reductions, compactions, arena] = stress(seed, width, words, queries, schedule, each);
                if rounds.is_some() {
                    eprintln!(
                        "stress seed {seed:#x} width {width}: {conflicts} conflicts, {reductions} reductions, \
                         {compactions} compactions, {arena} words, {:?}",
                        t.elapsed()
                    );
                }
            }
        }
    }

    /// A record of the calls made to a solver, replayed, makes the same calls: the same
    /// answers, with the same effort.
    #[test]
    fn records_replay() {
        for seed in 1..40u64 {
            let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
            let mut s = Solver::new();
            s.record = Some(Box::default());
            let nvars = 6 + rng.below(30) as u32;
            let mut answers = Vec::new();
            for _ in 0..30 {
                match rng.below(6) {
                    0 | 1 => {
                        let c = random_clause(&mut rng, nvars, true);
                        s.add_clause(&c);
                    }
                    2 => s.pin(rng.below(nvars as u64) as u32),
                    3 => {
                        s.new_var();
                    }
                    op => {
                        let a: Vec<Lit> = (0..rng.below(4)).map(|_| rng.lit(nvars)).collect();
                        s.prop_limit = if rng.below(2) == 0 {
                            s.propagations + rng.below(30)
                        } else {
                            u64::MAX
                        };
                        answers.push(if op == 4 {
                            s.solve(&a, 1 + rng.below(10))
                        } else {
                            let vars: Vec<u32> = (0..nvars).filter(|_| rng.below(2) == 0).collect();
                            s.solve_focused(&a, 1 + rng.below(10), &vars)
                        });
                    }
                }
            }
            let ops = std::mem::take(&mut s.record.as_mut().expect("recorded").ops);
            let (r, replayed) = Record::replay(&ops, false);
            assert_eq!(answers, replayed, "seed {seed}");
            assert_eq!(s.stats(), r.stats(), "seed {seed}");
        }
    }

    #[test]
    fn focused_records_only_share_identical_lists() {
        let mut s = Solver::new();
        s.record = Some(Box::default());
        let mut answers = Vec::new();
        let mut vars: Vec<_> = (0..128).collect();
        for i in 0..6 {
            if i == 2 {
                vars.reverse();
            } else if i == 4 {
                vars.clear();
            }
            // Include unrelated calls between focused solves. A different
            // order of the same variables can change the decisions.
            s.add_clause(&[pos(i), neg(i + 1)]);
            answers.push(s.solve(&[neg(i)], NO_LIMIT));
            let start = s.record.as_ref().unwrap().ops.len();
            answers.push(s.solve_focused(&[pos(i)], NO_LIMIT, &vars));
            let call = &s.record.as_ref().unwrap().ops[start..];
            if i % 2 == 0 {
                assert_eq!(call[0], Record::FOCUSED);
                assert_eq!(&call[8..], &vars);
            } else {
                assert_eq!(call[0], Record::SAME_FOCUS);
                assert_eq!(call.len(), 7);
            }
        }
        let (replayed, actual) = Record::replay(&s.record.as_ref().unwrap().ops, true);
        assert_eq!(actual, answers);
        assert_eq!(replayed.stats(), s.stats());
        assert_eq!(replayed.model, s.model);
        assert_eq!(replayed.model_open, s.model_open);
    }

    #[test]
    fn proof_drains_replay_across_focused_stops() {
        let mut s = Solver::new();
        s.record = Some(Box::default());
        s.enable_proof();
        s.add_clause(&[neg(0), pos(1)]);
        s.add_clause(&[neg(0), neg(1)]);
        // Stop just after learning a unit and consume that part of the proof.
        s.clock_at = Some(1);
        assert_eq!(s.solve_focused(&[pos(0)], NO_LIMIT, &[0, 1]), SatResult::Unknown);
        assert!(!s.take_proof().is_empty());
        s.add_clause(&[neg(2), pos(3)]);
        s.add_clause(&[neg(2), neg(3)]);
        assert_eq!(s.solve_focused(&[pos(2)], 1, &[2, 3]), SatResult::Unknown);
        assert_eq!(s.solve(&[pos(2)], NO_LIMIT), SatResult::Unsat);

        let (mut replayed, answers) = Record::replay(&s.record.as_ref().unwrap().ops, true);
        assert_eq!(answers, [SatResult::Unknown, SatResult::Unknown, SatResult::Unsat]);
        assert_eq!(s.stats(), replayed.stats());
        assert_eq!(s.trail, replayed.trail);
        let remaining = s.take_proof();
        let replay = replayed.take_proof();
        assert_eq!(remaining.len(), replay.len());
        assert!(remaining.steps().eq(replay.steps()));
    }

    #[test]
    fn independent_checker_replays_its_initial_phase() {
        let mut s = Solver::new();
        s.record = Some(Box::default());
        s.add_check_vars(4);
        assert_eq!(s.assigns, [V_UNDEF; 4]);
        // Choosing a first gives an immediate conflict. Choosing !a first
        // requires another decision before the first conflict.
        let (a, b, c, d) = (pos(0), pos(1), pos(2), pos(3));
        s.add_clause(&[!a, b]);
        s.add_clause(&[!a, !b]);
        for x in [c, !c] {
            for y in [d, !d] {
                s.add_clause(&[a, x, y]);
            }
        }
        assert_eq!(s.solve(&[], NO_LIMIT), SatResult::Unsat);
        let (replayed, answers) = Record::replay(&s.record.as_ref().unwrap().ops, true);
        assert_eq!(answers, [SatResult::Unsat]);
        assert_eq!(s.stats(), replayed.stats());
        assert_eq!(s.trail, replayed.trail);
    }

    /// A panic outside conflict analysis still leaves a replayable sequence of calls.
    #[test]
    fn invalid_watch_saves_a_record_even_if_the_solver_outlives_the_panic() {
        let root = std::env::temp_dir().join(format!("cverif-sat-watch-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let dir = root.join("new").join("records");
        let mut s = Solver::new();
        // Exercise propagation even under CVERIF_SAT_CHECK. The optional
        // preflight check would catch the injected watch before the call.
        s.check = false;
        s.record = Some(Box::new(Record {
            dir: Some(dir.clone()),
            ..Default::default()
        }));
        s.add_clause(&[pos(0), pos(1), pos(2)]);
        let stray = s.watches[neg(0).0 as usize][0];
        s.watches[neg(2).0 as usize].push(stray);
        let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.solve(&[neg(2)], NO_LIMIT)))
            .expect_err("extra watcher");
        assert!(e.downcast_ref::<String>().unwrap().contains("invalid watch"));
        assert!(s.record.as_ref().unwrap().dir.is_none());
        let mut files = std::fs::read_dir(&dir).unwrap();
        // Only the calls replay. The injected damage does not.
        assert_eq!(replay_file(files.next().unwrap().unwrap().path()), [SatResult::Sat]);
        drop(s);
        assert!(files.next().is_none());
        drop(files);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn record_write_failure_preserves_the_original_error() {
        // A regular file cannot hold a directory, even as an administrator.
        // Run the caught panic in its own process to set CVERIF_SAT_RECORD
        // before the first solver and capture its stderr.
        let exe = std::env::current_exe().unwrap();
        let dir = exe.join("sat-records");
        let output = std::process::Command::new(&exe)
            .args(["--exact", "sat::tests::broken_state_is_described", "--nocapture"])
            .env("CVERIF_SAT_RECORD", &dir)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{err}");
        assert!(err.contains("no reason before the first UIP"), "{err}");
        assert!(err.contains("cannot save SAT record"), "{err}");
        assert!(err.contains(&*dir.to_string_lossy()), "{err}");
    }

    #[test]
    fn record_survives_process_id_reuse() {
        let dir = std::env::temp_dir().join(format!("cverif-sat-pid-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let save = |assumption: Lit| {
            let mut record = Record {
                dir: Some(dir.clone()),
                ..Default::default()
            };
            record.op(Record::ADD, &[], [pos(0).0]);
            record.op(Record::SOLVE, &[NO_LIMIT, NO_LIMIT], [assumption.0]);
            // Each run with this PID starts numbering files from zero.
            record.save_with_counter(&std::sync::atomic::AtomicU32::new(0)).unwrap()
        };
        let first = save(neg(0));
        let second = save(pos(0));
        let answers = (replay_file(first), replay_file(second));
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(answers, (vec![SatResult::Unsat], vec![SatResult::Sat]));
    }

    #[test]
    fn record_saved_after_catching_a_focused_search_panic() {
        let dir = std::env::temp_dir().join(format!("cverif-sat-caught-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut s = Solver::new();
        s.record = Some(Box::new(Record {
            dir: Some(dir.clone()),
            ..Default::default()
        }));
        s.add_clause(&[neg(0), pos(1)]);
        s.add_clause(&[neg(0), neg(1)]);
        s.prop_limit = 0;
        assert_eq!(s.solve_focused(&[], NO_LIMIT, &[0]), SatResult::Unknown);
        s.prop_limit = NO_LIMIT;
        s.unwind_at = Some(1);
        let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            s.solve_focused(&[pos(0)], NO_LIMIT, &[0, 1])
        }));
        assert!(error.is_err() && s.in_call);
        // The caller catches the interruption and drops the solver normally.
        drop(s);
        let answers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|f| replay_file(f.unwrap().path()))
            .collect();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(answers, [vec![SatResult::Unknown, SatResult::Unsat]]);
    }

    #[test]
    fn record_saved_during_unwind() {
        let dir = std::env::temp_dir().join(format!("cverif-sat-unwind-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let error = std::panic::catch_unwind(|| {
            let mut s = Solver::new();
            s.record = Some(Box::new(Record {
                dir: Some(dir.clone()),
                ..Default::default()
            }));
            s.add_clause(&[pos(0)]);
            s.solve(&[neg(0)], NO_LIMIT);
            panic!("outside analysis");
        });
        assert!(error.is_err());
        let mut files = std::fs::read_dir(&dir).unwrap();
        let answers = replay_file(files.next().unwrap().unwrap().path());
        assert!(files.next().is_none());
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(answers, [SatResult::Unsat]);
    }

    /// A solve the wall clock stopped replays as it ran: the record says at which count of
    /// conflicts, and the replay stops there, so the calls after it meet the same state.
    #[test]
    fn a_clock_stop_replays() {
        let mut s = Solver::new();
        s.record = Some(Box::default());
        pigeonhole(&mut s, 7, 6);
        s.deadline = Some(Instant::now());
        // (The deadline is looked at when the count of conflicts is a multiple of 256.)
        let first = s.solve(&[], NO_LIMIT);
        assert_eq!(first, SatResult::Unknown);
        s.deadline = None;
        let mut answers = vec![first];
        answers.push(s.solve(&[Lit::new(0, false)], 300));
        answers.push(s.solve(&[], NO_LIMIT));
        assert_eq!(answers[2], SatResult::Unsat);
        let ops = std::mem::take(&mut s.record.as_mut().expect("recorded").ops);
        assert!(ops.contains(&Record::CLOCK));
        let (r, replayed) = Record::replay(&ops, true);
        assert_eq!(answers, replayed);
        assert_eq!(s.stats(), r.stats());
    }

    /// Replay the record `CVERIF_SAT_REPLAY` names (written by a solver run with
    /// `CVERIF_SAT_RECORD`). By default check the whole state at every step.
    #[test]
    fn replay_a_record() {
        let Some(path) = std::env::var_os("CVERIF_SAT_REPLAY") else {
            return;
        };
        let paranoid = std::env::var_os("CVERIF_SAT_REPLAY_FAST").is_none();
        let (solver, answers) = replay_reader(std::fs::File::open(path).expect("open the record"), paranoid);
        let (conflicts, decisions, propagations) = solver.stats();
        eprintln!(
            "replayed {} solves: {conflicts} conflicts, {decisions} decisions, {propagations} propagations",
            answers.len()
        );
        if answers.len() <= 100 {
            eprintln!("{answers:?}");
        }
    }

    fn replay_file(path: impl AsRef<std::path::Path>) -> Vec<SatResult> {
        replay_reader(std::fs::File::open(path).expect("open the record"), true).1
    }

    fn replay_reader(reader: impl std::io::Read, paranoid: bool) -> (Solver, Vec<SatResult>) {
        use std::io::{BufRead, BufReader, Read};
        let mut reader = BufReader::new(reader);
        let words = std::iter::from_fn(|| {
            if reader.fill_buf().expect("read the record").is_empty() {
                return None;
            }
            let mut buf = [0; 4];
            reader.read_exact(&mut buf).expect("truncated SAT record word");
            Some(u32::from_le_bytes(buf))
        });
        Record::replay_words(words, paranoid)
    }

    #[test]
    #[should_panic(expected = "truncated SAT record word")]
    fn replay_rejects_a_partial_final_word() {
        replay_reader(&[0u8; 7][..], true);
    }
}
