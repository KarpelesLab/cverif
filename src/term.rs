//! Hash-consed bit-vector terms shared by the C and machine-code symbolic executors.
//!
//! Every value computed by either side is a term over the same symbolic inputs
//! (argument registers, initial memory, results of external calls).  The smart
//! constructors normalise aggressively so that the two sides usually end up with
//! the *same* term id for the same value; whatever the normaliser cannot settle
//! is handed to the SAT-based prover in [`crate::bv`].
//!
//! All rewrites performed here must be sound for every input: the normaliser is
//! part of the trusted core.

use crate::fxhash::FxHashMap;
use std::collections::{BTreeMap, HashMap};

/// Term id.
pub type T = u32;

/// Height above which `Terms::extract` keeps a field of a bitwise term or a sum as a field.
const EXTRACT_PUSH_HEIGHT: u16 = 32;

/// Longest chain of exclusive ors that `Terms::xor` puts in order.
const XOR_CHAIN: usize = 32;

/// What a walk over a term is doing where it recurses as deep as the term is (see
/// `stack::check`): a value computed by a hundred thousand instructions, each from the
/// last, is a term that deep.
const WALKING: &str = "going through a value that the code computes, each operation inside the next";

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
#[non_exhaustive]
pub enum Node {
    Const(u64),
    Sym(u32),
    /// `sum(coeff * term) + k`, modulo 2^w.  Terms sorted by id, coefficients non-zero.
    Sum(Box<[(T, u64)]>, u64),
    Mul(T, T),
    /// Division with the ARM convention: x / 0 = 0, INT_MIN / -1 = INT_MIN.
    UDiv(T, T),
    SDiv(T, T),
    /// Remainders are defined as `a - (a / b) * b` with the divisions above.
    And(T, T),
    Or(T, T),
    Xor(T, T),
    Not(T),
    /// Shifts by a same-width amount; amounts >= width give 0 (or the sign fill for AShr).
    Shl(T, T),
    LShr(T, T),
    AShr(T, T),
    Eq(T, T),
    Ult(T, T),
    Slt(T, T),
    Ite(T, T, T),
    /// Bits `[lo, lo + w)` of the operand.
    Extract(T, u8),
    ZExt(T),
    SExt(T),
    /// (high, low)
    Concat(T, T),
    /// Little-endian load of `w / 8` bytes at `addr` from memory snapshot `mem`.
    Load(u32, T),
    /// Count leading zeros.
    Clz(T),
    /// A floating-point operation on IEEE bit patterns (see [`crate::fp`]); unary operations
    /// repeat their operand.  Built only through the constructors in `fp`.
    Fp(crate::fp::FpOp, T, T),
    /// Fused multiply-add `a * b + c` of IEEE bit patterns, rounded once (see [`crate::fp::fma`]).
    Fma(T, T, T),
}

pub struct Terms {
    nodes: Vec<(Node, u8)>,
    /// Height of each term's DAG (leaves 0), saturating.
    heights: Vec<u16>,
    /// The hash-consing table: open addressing over `nodes`, so that a node is stored once.
    map: Interner,
    syms: Vec<String>,
    /// Terms known to be a remainder: `t == x mod d` (signed if the flag is set), for a
    /// constant `d` that is not a power of two.  Used to turn tests of the remainder into
    /// the multiply-and-compare form compilers emit.
    rem_facts: FxHashMap<T, (T, u64, bool)>,
    /// For a remainder with a nonzero constant term, map its linear part back
    /// to the whole remainder. Only the whole value has the bound used by ubound.
    rem_offsets: FxHashMap<T, T>,
    in_rem_test: bool,
    /// Extracts already pushed into their operand (`(term, lo, width)` to the result): a
    /// term shared many times over (the state of a hash after many rounds, both branches of
    /// an if-then-else) is walked once per field, not once per path to it in the DAG.
    extracts: FxHashMap<(T, u8, u8), T>,
    /// Results of logical right shifts by a constant: `t == x >> n` (the first `(x, n)` that
    /// gave `t`).  The normal form of `x >> n` need not show x (the multiples of `2^n` in a sum
    /// come out of the extract), and a rotation written with shifts is recognised by it.
    shifted: FxHashMap<T, (T, u8)>,
    /// Inputs known to be multiples of `2^n` (the entry stack pointer under the AAPCS).
    aligned_syms: FxHashMap<u32, u8>,
    /// The buffer of the last sum built, for the next one (see `sum_buf`).
    sum_spare: Vec<(T, u64)>,
    /// The stack and operand buffer of the last substitution, for the next one (see `subst_in`).
    subst_spare: (Vec<(T, bool)>, Vec<T>),
    /// The one-bit constants 0 and 1 once made (`NO_TERM` before): asked for at every turn.
    bools: [T; 2],
    /// What the terms take in memory, in units of a node: one per node, and one per operand
    /// of a sum beyond its node (a sum keeps its operands in a list of its own).
    weight: usize,
    /// The most `weight` may reach (see `set_weight_cap`).
    weight_cap: usize,
}

/// The payload of the panic with which `Terms` refuses to grow past its cap (see
/// `Terms::set_weight_cap`): the verification of the function stops there, and says so.
#[derive(Debug)]
pub(crate) struct MemoryLimit {
    /// The cap that was reached, in units of a node.
    pub(crate) cap: usize,
}

/// The length from which a chain of tests of one term against constants is no longer kept
/// in order of the constants as cases are added (see `Terms::ite`).
const SORTED_CHAIN: usize = 64;

/// No term (see `Terms::bools`).
const NO_TERM: T = T::MAX;

/// A linear form `sum(coeff * term) + k` as stored in a term (see `Terms::lin_view`): the
/// terms of a sum, or a single term with coefficient 1, coefficients negated if `neg`.
struct LinView<'a> {
    ts: &'a [(T, u64)],
    single: Option<T>,
    neg: bool,
    k: u64,
}

impl LinView<'_> {
    #[inline]
    fn len(&self) -> usize {
        if self.single.is_some() { 1 } else { self.ts.len() }
    }

    /// The `i`-th (term, coefficient), in increasing order of terms.
    #[inline]
    fn term(&self, i: usize) -> (T, u64) {
        let (t, c) = match self.single {
            Some(t) => (t, 1),
            None => self.ts[i],
        };
        (t, if self.neg { c.wrapping_neg() } else { c })
    }
}

/// Open-addressing hash set of term ids, each slot with the hash of its term: the terms
/// themselves stay in `Terms::nodes` only (a map from node to id would hold every node twice).
#[derive(Default)]
struct Interner {
    /// (hash, id + 1); id 0 marks an empty slot.  Linear probing, at most half full.
    slots: Vec<(u32, u32)>,
    len: usize,
}

impl Interner {
    /// The id whose term `same` recognises, or the empty slot where it belongs.
    #[inline]
    fn find(&self, h: u64, same: impl Fn(T) -> bool) -> Result<T, usize> {
        if self.slots.is_empty() {
            return Err(usize::MAX);
        }
        let m = self.slots.len() - 1;
        let mut i = h as usize & m;
        loop {
            let (sh, id) = self.slots[i];
            if id == 0 {
                return Err(i);
            }
            if sh == h as u32 && same(id - 1) {
                return Ok(id - 1);
            }
            i = (i + 1) & m;
        }
    }

    /// Record `t` (hash `h`) in `slot`, as returned by a failed `find`.
    fn insert(&mut self, slot: usize, h: u64, t: T) {
        if slot == usize::MAX || (self.len + 1) * 2 > self.slots.len() {
            // Grow, then the slot is wherever the probe ends in the larger table.
            let old = std::mem::take(&mut self.slots);
            let n = (old.len() * 2).max(1024);
            self.slots = vec![(0, 0); n];
            for (sh, id) in old.into_iter().filter(|e| e.1 != 0) {
                self.place(sh, id);
            }
            self.place(h as u32, t + 1);
        } else {
            self.slots[slot] = (h as u32, t + 1);
        }
        self.len += 1;
    }

    fn place(&mut self, sh: u32, id: u32) {
        let m = self.slots.len() - 1;
        let mut i = sh as usize & m;
        while self.slots[i].1 != 0 {
            i = (i + 1) & m;
        }
        self.slots[i] = (sh, id);
    }
}

pub fn mask(w: u8) -> u64 {
    if w >= 64 { u64::MAX } else { (1u64 << w) - 1 }
}

pub fn sext64(v: u64, w: u8) -> i64 {
    if w >= 64 {
        v as i64
    } else {
        ((v << (64 - w)) as i64) >> (64 - w)
    }
}

impl Default for Terms {
    fn default() -> Self {
        Self::new()
    }
}

impl Terms {
    pub fn new() -> Terms {
        Terms {
            nodes: Vec::new(),
            heights: Vec::new(),
            map: Interner::default(),
            syms: Vec::new(),
            rem_facts: FxHashMap::default(),
            rem_offsets: FxHashMap::default(),
            in_rem_test: false,
            extracts: FxHashMap::default(),
            shifted: FxHashMap::default(),
            aligned_syms: FxHashMap::default(),
            sum_spare: Vec::new(),
            subst_spare: (Vec::new(), Vec::new()),
            bools: [NO_TERM; 2],
            weight: 0,
            weight_cap: usize::MAX,
        }
    }

    /// Stop the construction of terms once they would take more than `cap` units of a node
    /// (one per node, one per further operand of a sum): the next term that would pass it
    /// raises a panic whose payload is a `MemoryLimit`, which the verifier turns into a
    /// BOUNDED result of the function (see `verify::guarded`).
    ///
    /// The limit on the number of terms (`Ctx::max_terms`) is looked at between steps of the
    /// exploration; this one holds at every term, so a single step that builds without end
    /// (a read through a long memory log) cannot take the machine's memory.  It counts what
    /// is built, not the memory the process has, so where it stops is the same on every
    /// machine and in every run: a result never depends on the load or size of the machine.
    pub(crate) fn set_weight_cap(&mut self, cap: usize) {
        self.weight_cap = cap;
    }

    /// What the terms take so far, in units of a node (see `set_weight_cap`).
    #[cfg(test)]
    pub(crate) fn weight(&self) -> usize {
        self.weight
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The terms a node is built from (memory snapshots aside).
    fn operands(n: &Node) -> impl Iterator<Item = T> + '_ {
        let (fixed, many): ([Option<T>; 3], &[(T, u64)]) = match *n {
            Node::Const(_) | Node::Sym(_) => ([None, None, None], &[]),
            Node::Sum(ref ts, _) => ([None, None, None], ts),
            Node::Not(a) | Node::Extract(a, _) | Node::ZExt(a) | Node::SExt(a) | Node::Load(_, a) | Node::Clz(a) => {
                ([Some(a), None, None], &[])
            }
            Node::Ite(a, b, c) | Node::Fma(a, b, c) => ([Some(a), Some(b), Some(c)], &[]),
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
            | Node::Concat(a, b)
            | Node::Fp(_, a, b) => ([Some(a), Some(b), None], &[]),
        };
        fixed.into_iter().flatten().chain(many.iter().map(|&(t, _)| t))
    }

    /// Height of the DAG of `t` (see `heights`).
    pub fn height(&self, t: T) -> u16 {
        self.heights[t as usize]
    }

    pub fn node(&self, t: T) -> &Node {
        &self.nodes[t as usize].0
    }

    pub fn width(&self, t: T) -> u8 {
        self.nodes[t as usize].1
    }

    pub fn sym_name(&self, id: u32) -> &str {
        &self.syms[id as usize]
    }

    pub fn num_syms(&self) -> u32 {
        self.syms.len() as u32
    }

    /// Both operands of `op` have `w` bits.  Checked in every build: the bit-level encoding
    /// of a term whose operands disagree is shorter than its width says, which shows up far
    /// from its cause (and a failure here is reported for the one function, see
    /// `verify::guarded`).
    #[inline]
    #[track_caller]
    fn same_width(&self, op: &str, w: u8, b: T) {
        let wb = self.width(b);
        assert!(w == wb, "ill-formed term: {op} of a {w}-bit and a {wb}-bit value");
    }

    /// The hash a node is interned under.  (A sum's is computed from its parts, so that
    /// `intern_sum` can look one up before it makes the node.)
    fn node_hash(n: &Node, w: u8) -> u64 {
        match n {
            Node::Sum(ts, k) => Self::sum_hash(ts, *k, w),
            _ => crate::fxhash::hash(&(n, w)),
        }
    }

    fn sum_hash(ts: &[(T, u64)], k: u64, w: u8) -> u64 {
        crate::fxhash::hash(&(u8::MAX, ts, k, w))
    }

    /// `intern(Node::Sum(ts, k), w)`, without making the node when it exists.
    #[track_caller]
    fn intern_sum(&mut self, ts: &[(T, u64)], k: u64, w: u8) -> T {
        let h = Self::sum_hash(ts, k, w);
        let found = self.map.find(h, |t| {
            let e = &self.nodes[t as usize];
            e.1 == w && matches!(&e.0, Node::Sum(ts2, k2) if *k2 == k && **ts2 == *ts)
        });
        match found {
            Ok(t) => t,
            Err(_) => self.intern(Node::Sum(ts.into(), k), w),
        }
    }

    #[track_caller]
    fn intern(&mut self, n: Node, w: u8) -> T {
        assert!((1..=64).contains(&w), "ill-formed term: a value of {w} bits");
        let h = Self::node_hash(&n, w);
        match self.map.find(h, |t| {
            let e = &self.nodes[t as usize];
            e.1 == w && e.0 == n
        }) {
            Ok(t) => t,
            Err(slot) => {
                let weight = self.weight + 1 + if let Node::Sum(ts, _) = &n { ts.len() } else { 0 };
                if weight > self.weight_cap {
                    // (Before anything is added: the table stays whole.)
                    std::panic::panic_any(MemoryLimit { cap: self.weight_cap });
                }
                if crate::mem::pressed() {
                    // (Likewise: the process is out of memory, see `mem`.)
                    crate::mem::answer();
                }
                self.weight = weight;
                let t = self.nodes.len() as T;
                if crate::workprof::enabled() {
                    crate::workprof::new_term(&n);
                }
                let mut height = 0u16;
                for c in Self::operands(&n) {
                    height = height.max(self.heights[c as usize].saturating_add(1));
                }
                self.heights.push(height);
                self.nodes.push((n, w));
                self.map.insert(slot, h, t);
                t
            }
        }
    }

    // ----- leaves -------------------------------------------------------

    pub fn konst(&mut self, w: u8, v: u64) -> T {
        if w == 1 {
            // (The term `intern` gives, kept: it is the same every time.)
            let b = (v & 1) as usize;
            if self.bools[b] == NO_TERM {
                self.bools[b] = self.intern(Node::Const(v & 1), 1);
            }
            return self.bools[b];
        }
        self.intern(Node::Const(v & mask(w)), w)
    }

    pub fn tru(&mut self) -> T {
        self.konst(1, 1)
    }

    pub fn fals(&mut self) -> T {
        self.konst(1, 0)
    }

    pub fn boolean(&mut self, b: bool) -> T {
        self.konst(1, b as u64)
    }

    /// A fresh symbolic input.
    pub fn sym(&mut self, name: &str, w: u8) -> T {
        let id = self.syms.len() as u32;
        self.syms.push(name.to_string());
        self.intern(Node::Sym(id), w)
    }

    /// Declare that the input `t` (a symbol) is a multiple of `2^bits` on every path.  Only
    /// for what every path assumes anyway (the precondition), since terms are rewritten with it.
    pub fn set_aligned(&mut self, t: T, bits: u8) {
        if let Node::Sym(id) = *self.node(t) {
            self.aligned_syms.insert(id, bits);
        }
    }

    pub fn as_const(&self, t: T) -> Option<u64> {
        match self.node(t) {
            Node::Const(v) => Some(*v),
            _ => None,
        }
    }

    pub fn is_true(&self, t: T) -> bool {
        self.width(t) == 1 && self.as_const(t) == Some(1)
    }

    pub fn is_false(&self, t: T) -> bool {
        self.width(t) == 1 && self.as_const(t) == Some(0)
    }

    // ----- linear arithmetic --------------------------------------------

    /// Decompose into `sum(coeff * term) + k`.
    pub fn linear(&self, t: T) -> (Vec<(T, u64)>, u64) {
        match self.node(t) {
            Node::Const(v) => (Vec::new(), *v),
            Node::Sum(ts, k) => (ts.to_vec(), *k),
            _ => (vec![(t, 1)], 0),
        }
    }

    /// The constant of [`Terms::linear`].
    pub fn offset(&self, t: T) -> u64 {
        match self.node(t) {
            Node::Const(v) | Node::Sum(_, v) => *v,
            _ => 0,
        }
    }

    /// [`Terms::linear`], the terms appended to `out`; returns the constant.
    fn linear_into(&self, t: T, out: &mut Vec<(T, u64)>) -> u64 {
        match self.node(t) {
            Node::Const(v) => *v,
            Node::Sum(ts, k) => {
                out.extend_from_slice(ts);
                *k
            }
            _ => {
                out.push((t, 1));
                0
            }
        }
    }

    #[track_caller]
    pub fn mk_sum(&mut self, w: u8, mut terms: Vec<(T, u64)>, k: u64) -> T {
        let r = self.mk_sum_in(w, &mut terms, k);
        // (Its buffer is kept for the next sum: see `sum_buf`.)
        if terms.capacity() > self.sum_spare.capacity() {
            self.sum_spare = terms;
        }
        r
    }

    /// An empty buffer for the terms of a sum, as `mk_sum` left one (most terms built are
    /// sums: this saves an allocation each).
    fn sum_buf(&mut self) -> Vec<(T, u64)> {
        let mut v = std::mem::take(&mut self.sum_spare);
        v.clear();
        v
    }

    /// `mk_sum`, leaving `terms` to the caller (its contents are not specified).
    #[track_caller]
    fn mk_sum_in(&mut self, w: u8, terms: &mut Vec<(T, u64)>, mut k: u64) -> T {
        let m = mask(w);
        for &(t, _) in terms.iter() {
            self.same_width("sum", w, t);
        }
        // Flatten operands that are themselves sums or constants.
        if terms.iter().any(|&(t, _)| {
            matches!(self.node(t), Node::Sum(..) | Node::Const(_)) || (w > 1 && matches!(self.node(t), Node::Not(_)))
        }) {
            let mut flat = Vec::with_capacity(terms.len() + 4);
            for &(t, c) in terms.iter() {
                match self.node(t) {
                    // In a sum, `~x` is `-x - 1` (two's complement, any width; no side
                    // condition): `a + ~b` and `a - b - 1` are one term.
                    Node::Not(x) if w > 1 => {
                        let (ts, k2) = self.linear(*x);
                        let nc = c.wrapping_neg();
                        flat.extend(ts.iter().map(|&(y, cy)| (y, cy.wrapping_mul(nc))));
                        k = k.wrapping_add(k2.wrapping_add(1).wrapping_mul(nc));
                    }
                    Node::Sum(ts, k2) => {
                        flat.extend(ts.iter().map(|&(x, cx)| (x, cx.wrapping_mul(c))));
                        k = k.wrapping_add(k2.wrapping_mul(c));
                    }
                    Node::Const(v) => k = k.wrapping_add(v.wrapping_mul(c)),
                    _ => flat.push((t, c)),
                }
            }
            *terms = flat;
        }
        terms.sort_unstable_by_key(|x| x.0);
        // Like terms combined, in place.
        let out = terms;
        let mut j = 0;
        for i in 0..out.len() {
            let (t, c) = out[i];
            if j > 0 && out[j - 1].0 == t {
                out[j - 1].1 = out[j - 1].1.wrapping_add(c) & m;
            } else {
                out[j] = (t, c & m);
                j += 1;
            }
        }
        out.truncate(j);
        out.retain(|x| x.1 != 0);
        let k = k & m;
        if out.is_empty() {
            return self.konst(w, k);
        }
        if out.len() == 1 && out[0].1 == 1 && k == 0 {
            return out[0].0;
        }
        if w == 64
            && let Some(r) = self.split_words(out, k)
        {
            return r;
        }
        if let Some(r) = self.carry_chain(w, out, k) {
            return r;
        }
        if let Some(r) = self.sum_zext_rules(w, out, k) {
            return r;
        }
        if out.len() >= 2 {
            // hi(c * ext(x)) + j*x  ==  hi((c + j * 2^lo) * ext(x))
            for i in 0..out.len() {
                if out[i].1 != 1 {
                    continue;
                }
                let Node::Extract(sum, lo) = *self.node(out[i].0) else {
                    continue;
                };
                let Node::Sum(ts, 0) = self.node(sum).clone() else {
                    continue;
                };
                if ts.len() != 1 || lo >= 64 {
                    continue;
                }
                let (e, c) = ts[0];
                let x = match *self.node(e) {
                    Node::ZExt(x) | Node::SExt(x) => x,
                    _ => continue,
                };
                // The other operand: x itself, or x extended the same way to the width of the sum.
                let wx = self.width(x);
                if wx > w {
                    continue;
                }
                let signed = matches!(self.node(e), Node::SExt(_));
                let xw = self.resize(x, w, signed);
                let Some(j) = out.iter().position(|t| t.0 == xw) else {
                    continue;
                };
                if j == i {
                    continue;
                }
                let ws = self.width(sum);
                if lo as u32 + w as u32 > ws as u32 {
                    continue;
                }
                // Always sound modulo 2^ws: adding j * 2^lo * ext(x) to the product adds j*x to its bits from lo up.
                let c2 = c.wrapping_add(out[j].1.wrapping_mul(1u64 << lo));
                let s2 = self.mk_sum(ws, vec![(e, c2)], 0);
                let r = self.extract(s2, lo, w);
                let mut rest: Vec<(T, u64)> = out
                    .iter()
                    .enumerate()
                    .filter(|(n, _)| *n != i && *n != j)
                    .map(|(_, t)| *t)
                    .collect();
                let (rt, rk) = self.linear(r);
                rest.extend(rt);
                return self.mk_sum(w, rest, k.wrapping_add(rk));
            }
        }
        if out.len() >= 2 {
            // 2^j * P[o+j..] + zext(P[o..o+j])  ==  P[o..]
            //
            // and, for a lower piece that does not start at bit 0 (a value put together a
            // byte at a time, `b0 | b1 << 8 | b2 << 16 | b3 << 24`), with 0 < q < j:
            //
            // 2^j * P[o+j-q..] + 2^q * zext(P[o..o+j-q])  ==  2^q * zext(P[o..o+w-q])
            //
            // Exact: the two pieces occupy the disjoint bit ranges [q, j) and [j, w) of the
            // result, so no carry passes between them, and together they are the bits of P from
            // o on, placed from bit q up.  (The high part counts only for its w - j low bits,
            // whether it is a full-width extract or one of w - j bits zero-extended.)
            for i in 0..out.len() {
                let c = out[i].1;
                if c < 2 || !c.is_power_of_two() {
                    continue;
                }
                let j = c.trailing_zeros() as u8;
                // The high part at full width, or zero-extended from the w - j bits that count.
                let (p, off) = match *self.node(out[i].0) {
                    Node::Extract(p, off) => (p, off),
                    Node::ZExt(e) if self.width(e) == w - j => match *self.node(e) {
                        Node::Extract(p, off) => (p, off),
                        _ => continue,
                    },
                    _ => continue,
                };
                if off >= j && (off - j) as u32 + w as u32 <= self.width(p) as u32 {
                    let lowpart = self.extract(p, off - j, j);
                    let lowpart = self.zext(lowpart, w);
                    if let Some(n) = out.iter().position(|t| t.0 == lowpart && t.1 == 1) {
                        let merged = self.extract(p, off - j, w);
                        let mut rest: Vec<(T, u64)> = out
                            .iter()
                            .enumerate()
                            .filter(|(m, _)| *m != i && *m != n)
                            .map(|(_, t)| *t)
                            .collect();
                        rest.push((merged, 1));
                        return self.mk_sum(w, rest, k);
                    }
                }
                // A lower piece placed from bit q > 0.
                for n in 0..out.len() {
                    let (u, cu) = out[n];
                    if n == i || cu < 2 || !cu.is_power_of_two() || cu >= c {
                        continue;
                    }
                    let q = cu.trailing_zeros() as u8;
                    let Node::ZExt(e) = *self.node(u) else { continue };
                    if self.width(e) != j - q || off < j - q {
                        continue;
                    }
                    let lo = off - (j - q);
                    if lo as u32 + (w - q) as u32 > self.width(p) as u32 || self.extract(p, lo, j - q) != e {
                        continue;
                    }
                    let merged = self.extract(p, lo, w - q);
                    let merged = self.zext(merged, w);
                    let mut rest: Vec<(T, u64)> = out
                        .iter()
                        .enumerate()
                        .filter(|(m, _)| *m != i && *m != n)
                        .map(|(_, t)| *t)
                        .collect();
                    rest.push((merged, cu));
                    return self.mk_sum(w, rest, k);
                }
            }
        }
        // 2^j * t + zext(u), u of j bits  ==  t[w-j-1:0] :: u
        if out.len() == 2 && k == 0 {
            for (a, b) in [(0, 1), (1, 0)] {
                let (c, u) = (out[a].1, out[b]);
                if u.1 != 1 || !c.is_power_of_two() {
                    continue;
                }
                let Node::ZExt(l) = *self.node(u.0) else { continue };
                if self.width(l) as u32 != c.trailing_zeros() {
                    continue;
                }
                let h = self.extract(out[a].0, 0, w - self.width(l));
                return self.concat(h, l);
            }
        }
        // More generally, with every other coefficient and the constant multiples of 2^j:
        //   sum(2^j * c_i * t_i) + 2^j * k' + zext(u)  ==  (sum(c_i * t_i[..w-j]) + k') :: u
        // Exact: the other terms have j zero bits at the bottom, so nothing carries out of u,
        // and above it they add modulo 2^(w-j).  (The high word of a double word rotated in
        // halves, `x.lo << n | x.hi >> (32 - n)` summed, meets the source's concatenation.)
        if w <= 64 && out.len() > 2 {
            let zs: Vec<usize> = (0..out.len())
                .filter(|&i| out[i].1 == 1 && matches!(self.node(out[i].0), Node::ZExt(_)))
                .collect();
            for &i in &zs {
                let Node::ZExt(l) = *self.node(out[i].0) else { continue };
                let j = self.width(l);
                // (Not where other parts are extended too: a value put together piece by
                // piece is left to the rules above, which merge the pieces.)
                if j >= w
                    || k & mask(j) != 0
                    || (out.iter().enumerate())
                        .any(|(n, &(t, c))| n != i && (c & mask(j) != 0 || matches!(self.node(t), Node::ZExt(_))))
                {
                    continue;
                }
                let hw = w - j;
                let hts: Vec<(T, u64)> = (out.iter().enumerate())
                    .filter(|&(n, _)| n != i)
                    .map(|(_, &(t, c))| (t, c >> j))
                    .collect();
                let hts: Vec<(T, u64)> = hts.into_iter().map(|(t, c)| (self.extract(t, 0, hw), c)).collect();
                let h = self.mk_sum(hw, hts, k >> j);
                return self.concat(h, l);
            }
        }
        let t = self.intern_sum(out, k, w);
        if out.len() == 2
            && k == 0
            && let Some(r) = self.magic_extract(t, 0, w)
        {
            return r;
        }
        t
    }

    /// A 64-bit sum of more than one term (or of a scaled or offset one) is kept with each
    /// summand split into its two 32-bit words, `t == 2^32 * zext(t[32..]) + zext(t[..32])`
    /// (exact: the two words occupy disjoint bits), the zero- and sign-extended ones and those
    /// whose high word is a plain extract aside.
    /// That is the form of a double-word addition done by a 32-bit machine in halves
    /// (`adds` / `adc`, see `carry_chain`), whatever the summands are (pairs of registers,
    /// 8-byte loads, products, bitwise functions of either): both sides then meet in it.
    fn split_words(&mut self, out: &[(T, u64)], k: u64) -> Option<T> {
        let mut changed = false;
        let mut ts = Vec::with_capacity(2 * out.len());
        for &(t, c) in out {
            if !matches!(self.node(t), Node::ZExt(_) | Node::SExt(_) | Node::Const(_)) {
                let hi = self.extract(t, 32, 32);
                // (A value whose high word is no simpler than the value itself, a product or
                // a symbol, stays whole: the words of such a value are put back together
                // where both occur, see `mk_sum`.)
                if *self.node(hi) == Node::Extract(t, 32) {
                    ts.push((t, c));
                    continue;
                }
                let lo = self.extract(t, 0, 32);
                let (zh, zl) = (self.zext(hi, 64), self.zext(lo, 64));
                let word = |s: &Self, z: T| z != t && matches!(s.node(z), Node::ZExt(_) | Node::Const(_));
                if word(self, zh) && word(self, zl) {
                    ts.push((zh, c.wrapping_shl(32)));
                    ts.push((zl, c));
                    changed = true;
                    continue;
                }
            }
            ts.push((t, c));
        }
        changed.then(|| self.mk_sum(64, ts, k))
    }

    /// The carries of a chain of additions done in halves, in the high half: with `S_k` the
    /// (w+1)-bit sums `sum(c_ki * zext(v_ki)) + k_k` of w-bit values that cannot wrap and
    /// `C_k = S_k[w]` their carries (and, for the carries of the chain already put
    /// together, terms `C_k = Q_k[w..2w]` of 2w-bit sums Q_k, which stand for `Q_k` and
    /// `- zext(Q_k[..w])` below, as `2^w * Q_k[w..] == Q_k - zext(Q_k[..w])` for any Q_k),
    ///
    ///   R + sum(C_k)  ==  R + P[w..2w]   (mod 2^w)
    ///
    /// where P is the 2w-bit sum `sum_k (sum(c_ki * zext(v_ki)) + k_k - zext(S_k[..w]))`
    /// plus `zext(L)`, provided that sum reduces to `P - zext(L)` for a single w-bit L with
    /// `P[..w] == L` (the low half the chain leaves: each low half but the last is an
    /// operand of the next addition, and cancels).
    ///
    /// Proof: no S_k wraps, so `zext(S_k) == 2^w * C_k + zext(S_k[..w])` exactly, hence
    /// `2^w * sum(C_k) == P - zext(L) (mod 2^2w)`; and `P[..w] == L` gives
    /// `P - zext(L) == 2^w * P[w..]`.  So `2^w * sum(C_k) == 2^w * P[w..] (mod 2^2w)`, that
    /// is `sum(C_k) == P[w..] (mod 2^w)`.
    ///
    /// The high half of a double-word sum is then `P[w..]` plus the high words, as the
    /// source's 64-bit sum gives it (see `split_words`), whichever way the compiler chained
    /// the additions.
    fn carry_chain(&mut self, w: u8, out: &[(T, u64)], k: u64) -> Option<T> {
        if !(2..=32).contains(&w) {
            return None;
        }
        let ww = 2 * w;
        let mut carries = Vec::new();
        let mut d: Vec<(T, u64)> = Vec::new();
        let mut dk = 0u64;
        let mut bits = 0;
        for (i, &(t, c)) in out.iter().enumerate() {
            // The high half of a 2w-bit sum (the carries of additions already put together):
            // 2^w * P[w..] == P - zext(P[..w]) (mod 2^2w) for every P.
            if let Node::Extract(p, w2) = *self.node(t)
                && w2 == w
                && self.width(p) == ww
                && matches!(self.node(p), Node::Sum(..))
                && c == 1
            {
                carries.push(i);
                d.push((p, 1));
                let low = self.extract(p, 0, w);
                d.push((self.zext(low, ww), mask(ww)));
                continue;
            }
            let Node::ZExt(b) = *self.node(t) else { continue };
            if self.width(b) != 1 {
                continue;
            }
            let Node::Extract(s, pos) = *self.node(b) else { continue };
            if pos != w || self.width(s) != w + 1 {
                continue;
            }
            let Node::Sum(sts, sk) = self.node(s).clone() else {
                continue;
            };
            if c != 1 {
                return None;
            }
            let mut terms = Vec::with_capacity(sts.len() + 1);
            let mut inner = Vec::with_capacity(sts.len());
            for &(u, cu) in sts.iter() {
                let Node::ZExt(v) = *self.node(u) else {
                    break;
                };
                inner.push((v, cu));
                terms.push((self.zext(v, ww), cu));
            }
            if inner.len() != sts.len() || self.sum_bound(&inner, sk) > mask(w + 1) as u128 {
                continue;
            }
            carries.push(i);
            bits += 1;
            d.extend(terms);
            dk = dk.wrapping_add(sk);
            let low = self.extract(s, 0, w);
            d.push((self.zext(low, ww), mask(ww)));
        }
        // (Only with a carry bit to take out: a high half alone is already in this form.)
        if bits == 0 {
            return None;
        }
        let dsum = self.mk_sum(ww, d, dk);
        let (dts, dkk) = self.linear(dsum);
        let mut last = None;
        for (j, &(t, c)) in dts.iter().enumerate() {
            if c == mask(ww)
                && let Node::ZExt(l) = *self.node(t)
                && self.width(l) == w
            {
                if last.is_some() {
                    return None;
                }
                last = Some((j, l));
            }
        }
        let (j, l) = last?;
        let pts: Vec<(T, u64)> = dts
            .iter()
            .enumerate()
            .filter(|&(n, _)| n != j)
            .map(|(_, &x)| x)
            .collect();
        let p = self.mk_sum(ww, pts, dkk);
        if self.extract(p, 0, w) != l {
            return None;
        }
        let hi = self.extract(p, w, w);
        let mut rest: Vec<(T, u64)> = out
            .iter()
            .enumerate()
            .filter(|(n, _)| !carries.contains(n))
            .map(|(_, &x)| x)
            .collect();
        rest.push((hi, 1));
        Some(self.mk_sum(w, rest, k))
    }

    /// An upper bound on `sum(c_i * v_i) + k` taken over the integers (unsigned operands).
    /// Two operands of coefficient 1 with no bit in common (see `zext`) add to at most the
    /// largest value of their width.
    fn sum_bound(&mut self, ts: &[(T, u64)], k: u64) -> u128 {
        let mut total = k as u128;
        let mut paired = vec![false; ts.len()];
        for i in 0..ts.len() {
            if paired[i] {
                continue;
            }
            let (x, cx) = ts[i];
            let mut b = cx as u128 * self.ubound(x, 0) as u128;
            if cx == 1 {
                for j in i + 1..ts.len() {
                    let (y, cy) = ts[j];
                    if paired[j] || cy != 1 || self.width(y) != self.width(x) {
                        continue;
                    }
                    let m = mask(self.width(x));
                    if (self.known_zero(x, 0) | self.known_zero(y, 0)) & m == m || self.masked_by_complements(x, y) {
                        paired[j] = true;
                        b = m as u128;
                        break;
                    }
                }
            }
            total = total.saturating_add(b);
        }
        total
    }

    /// Two rules that keep double-word arithmetic done in halves linear.  `n` is the width
    /// of the extended operand, `w` that of the sum.
    ///
    /// Borrow:  zext(a - b) == zext(a) - zext(b) + 2^n * [a <u b], so
    ///     c * zext(a - b) - c * 2^n * zext(a <u b)  ==  c * zext(a) - c * zext(b)
    ///
    /// High coefficients:  zext(sum(ci * ti)) == sum(ci * zext(ti))  (mod 2^n), so for a
    /// coefficient h that is a multiple of 2^(w - n)
    ///     h * zext(sum(ci * ti) + k)  ==  h * (sum(ci * zext(ti)) + k)  (mod 2^w)
    /// The coefficient is split as c = l + h with l its low w - n bits, which leaves the
    /// multiplications by a reciprocal (l < 2^n, h == 0) alone.
    fn sum_zext_rules(&mut self, w: u8, out: &[(T, u64)], k: u64) -> Option<T> {
        let m = mask(w);
        for (i, &(t, c2)) in out.iter().enumerate() {
            let Node::ZExt(b) = *self.node(t) else { continue };
            let (cmp, neg) = match *self.node(b) {
                Node::Not(u) => (u, true),
                _ => (b, false),
            };
            let Node::Ult(x, y) = *self.node(cmp) else { continue };
            let n = self.width(x);
            if n >= w {
                continue;
            }
            // c2 * [!(x <u y)] == c2 - c2 * [x <u y]
            let (cu, k) = if neg {
                (c2.wrapping_neg() & m, k.wrapping_add(c2))
            } else {
                (c2, k)
            };
            let d = self.sub(x, y);
            let zd = self.zext(d, w);
            let Some(j) = out
                .iter()
                .position(|o| o.0 == zd && (o.1 << n).wrapping_neg() & m == cu)
            else {
                continue;
            };
            let c1 = out[j].1;
            let mut ts: Vec<(T, u64)> = out
                .iter()
                .enumerate()
                .filter(|(q, _)| *q != i && *q != j)
                .map(|(_, o)| *o)
                .collect();
            ts.push((self.zext(x, w), c1));
            ts.push((self.zext(y, w), c1.wrapping_neg()));
            return Some(self.mk_sum(w, ts, k));
        }
        // c * zext(x[..m]) == c * x when c is a multiple of 2^(w - m) and x has w bits (the
        // bits of x above m are multiplied out modulo 2^w); likewise for a sum of such
        // truncations, since sum(c_i * x_i[..m]) == sum(c_i * x_i) (mod 2^m).
        for (i, &(t, c)) in out.iter().enumerate() {
            let Node::ZExt(e) = *self.node(t) else { continue };
            let m = self.width(e);
            if c.trailing_zeros() < (w - m) as u32 {
                continue;
            }
            let whole = |s: &Self, u: T| match *s.node(u) {
                Node::Extract(x, 0) if s.width(x) == w => Some(x),
                _ => None,
            };
            let inner: Option<(Vec<(T, u64)>, u64)> = match self.node(e).clone() {
                Node::Sum(ets, ek) => ets
                    .iter()
                    .map(|&(u, cu)| whole(self, u).map(|x| (x, cu)))
                    .collect::<Option<Vec<_>>>()
                    .map(|v| (v, ek)),
                _ => whole(self, e).map(|x| (vec![(x, 1)], 0)),
            };
            let Some((xs, ek)) = inner else { continue };
            let mut ts: Vec<(T, u64)> = out
                .iter()
                .enumerate()
                .filter(|(q, _)| *q != i)
                .map(|(_, o)| *o)
                .collect();
            ts.extend(xs.into_iter().map(|(x, cx)| (x, cx.wrapping_mul(c))));
            return Some(self.mk_sum(w, ts, k.wrapping_add(ek.wrapping_mul(c))));
        }
        // c * (h :: l) == c * zext(l) when c is a multiple of 2^width(h).
        for (i, &(t, c)) in out.iter().enumerate() {
            let Node::Concat(h, l) = *self.node(t) else { continue };
            if c.trailing_zeros() < self.width(h) as u32 {
                continue;
            }
            let mut ts: Vec<(T, u64)> = out
                .iter()
                .enumerate()
                .filter(|(q, _)| *q != i)
                .map(|(_, o)| *o)
                .collect();
            ts.push((self.zext(l, w), c));
            return Some(self.mk_sum(w, ts, k));
        }
        for (i, &(t, c)) in out.iter().enumerate() {
            let Node::ZExt(b) = *self.node(t) else { continue };
            let Node::Sum(ts, kb) = self.node(b).clone() else {
                continue;
            };
            let n = self.width(b);
            let low = w - n; // 1..=63
            let l = c & mask(low);
            let h = c.wrapping_sub(l) & m;
            // Small coefficients of either sign stay as they are (a subtraction is not a
            // multiplication by a wide constant).
            if h == 0 || (c.wrapping_neg() & m) <= mask(low) {
                continue;
            }
            let mut ts2: Vec<(T, u64)> = out
                .iter()
                .enumerate()
                .filter(|(q, _)| *q != i)
                .map(|(_, o)| *o)
                .collect();
            if l != 0 {
                ts2.push((t, l));
            }
            for (u, cu) in ts {
                let zu = self.zext(u, w);
                ts2.push(self.rounded_summand(w, zu, h.wrapping_mul(cu)));
            }
            return Some(self.mk_sum(w, ts2, k.wrapping_add(h.wrapping_mul(kb))));
        }
        None
    }

    #[track_caller]
    pub fn add(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        self.same_width("add", w, b);
        // (`linear` of both operands into one vector: what `mk_sum` is given is the same.)
        let n = |t: T| match self.node(t) {
            Node::Const(_) => 0,
            Node::Sum(ts, _) => ts.len(),
            _ => 1,
        };
        let len = n(a) + n(b);
        let mut ta = self.sum_buf();
        ta.reserve(len);
        let ka = self.linear_into(a, &mut ta);
        let kb = self.linear_into(b, &mut ta);
        self.mk_sum(w, ta, ka.wrapping_add(kb))
    }

    /// The summand `c * t` of a `w`-bit sum, with `t` = `(y >> k) as w bits` and `c` a
    /// multiple of `2^k`, as `(c / 2^k) * r`: `2^k * ((y >> k) as w bits)` is `y & ~(2^k - 1)`
    /// modulo `2^w`, which is `r` when `round_down` finds it (`y` with low bits known zero, or
    /// a multiple plus a constant).  This is `scale`'s rule for a summand: an extraction of a
    /// sum is split into parts, so `((sp - n) >> 3) << 3`, with the entry stack pointer and
    /// `n` multiples of 8, reaches here as `8 * ((sp >> 3) as 32 bits) - n`, and is `sp - n`.
    fn rounded_summand(&mut self, w: u8, t: T, c: u64) -> (T, u64) {
        if let Node::ZExt(e) = *self.node(t)
            && let Node::Extract(y, k) = *self.node(e)
            && k > 0
            && c.trailing_zeros() >= k as u32
            && self.width(y) == w
            && k as u32 + self.width(e) as u32 == w as u32
            && let Some(r) = self.round_down(y, mask(k))
        {
            return (r, c >> k);
        }
        (t, c)
    }

    pub fn scale(&mut self, a: T, c: u64) -> T {
        let w = self.width(a);
        // `(x >> k) << k` is `x & ~(2^k - 1)`: rounded down as `and` rounds it down (a
        // multiple plus a constant), so that the two ways a machine clears low bits meet.
        if c.is_power_of_two()
            && c > 1
            && let Node::ZExt(e) = *self.node(a)
            && let Node::Extract(x, k) = *self.node(e)
            && 1u64 << k == c
            && self.width(x) == w
            && k as u32 + self.width(e) as u32 == w as u32
            && let Some(r) = self.round_down(x, mask(k))
        {
            return r;
        }
        let mut ta = self.sum_buf();
        let ka = self.linear_into(a, &mut ta);
        for e in ta.iter_mut() {
            *e = self.rounded_summand(w, e.0, e.1.wrapping_mul(c));
        }
        self.mk_sum(w, ta, ka.wrapping_mul(c))
    }

    #[track_caller]
    pub fn neg(&mut self, a: T) -> T {
        self.scale(a, u64::MAX)
    }

    #[track_caller]
    pub fn sub(&mut self, a: T, b: T) -> T {
        let nb = self.neg(b);
        self.add(a, nb)
    }

    #[track_caller]
    pub fn add_const(&mut self, a: T, c: u64) -> T {
        let w = self.width(a);
        let k = self.konst(w, c);
        self.add(a, k)
    }

    /// If `a - b` is a constant, return it (masked to the width).
    ///
    /// Mostly decided on the linear forms of the operands, without building `a - b`: the
    /// difference of the forms is the polynomial `a - b`, a constant if its terms cancel.
    /// Where they do not, `mk_sum` only turns such a sum into something else (a constant
    /// among others) by its rules on extensions, extractions and concatenations: with no
    /// such term left, the difference is not a constant; otherwise it is built and looked at.
    pub fn const_diff(&mut self, a: T, b: T) -> Option<u64> {
        match self.const_diff_by_forms(a, b) {
            Ok(r) => r,
            Err(true) => {
                let d = self.sub(a, b);
                self.as_const(d)
            }
            Err(false) => self.const_diff_copied(a, b),
        }
    }

    /// `const_diff` where the linear forms decide it, without building a term: Err(true)
    /// where the difference `a - b` is to be built and looked at, Err(false) where a form is
    /// not sorted by term (`const_diff_copied`).
    pub fn const_diff_by_forms(&self, a: T, b: T) -> Result<Option<u64>, bool> {
        if a == b {
            return Ok(Some(0));
        }
        // The same steps on the forms as they are stored, without copying them (this is asked
        // millions of times, mostly of memory addresses): both are lists sorted by term, so the
        // difference is a merge of the two, each term's coefficients summed.  (A form not
        // sorted, which `mk_sum` never makes, takes the steps below.)
        let w = self.width(a);
        let m = mask(w);
        if let (Some(va), Some(vb)) = (self.lin_view(a, w), self.lin_view(b, w)) {
            let (mut i, mut j) = (0, 0);
            let (na, nb) = (va.len(), vb.len());
            let mut nonzero = false;
            let mut rules = false;
            while i < na || j < nb {
                let ta = if i < na { va.term(i).0 } else { T::MAX };
                let tb = if j < nb { vb.term(j).0 } else { T::MAX };
                let t = if i < na && (j >= nb || ta <= tb) { ta } else { tb };
                let mut c = 0u64;
                while i < na && va.term(i).0 == t {
                    c = c.wrapping_add(va.term(i).1);
                    i += 1;
                }
                while j < nb && vb.term(j).0 == t {
                    c = c.wrapping_sub(vb.term(j).1);
                    j += 1;
                }
                if c & m != 0 {
                    nonzero = true;
                    if matches!(
                        self.node(t),
                        Node::ZExt(_) | Node::SExt(_) | Node::Extract(..) | Node::Concat(..) | Node::Not(_)
                    ) {
                        rules = true;
                        break;
                    }
                }
            }
            if !nonzero {
                return Ok(Some(va.k.wrapping_sub(vb.k) & m));
            }
            if !rules {
                return Ok(None);
            }
            return Err(true);
        }
        Err(false)
    }

    /// `const_diff` on copies of the linear forms (for forms not sorted by term).
    fn const_diff_copied(&mut self, a: T, b: T) -> Option<u64> {
        let w = self.width(a);
        let m = mask(w);
        let flat = |tm: &Terms, t: T| -> (Vec<(T, u64)>, u64) {
            match *tm.node(t) {
                // In a sum, `~x` is `-x - 1` (see `mk_sum`).
                Node::Not(x) if w > 1 => {
                    let (ts, k) = tm.linear(x);
                    (
                        ts.into_iter().map(|(y, c)| (y, c.wrapping_neg())).collect(),
                        k.wrapping_add(1).wrapping_neg(),
                    )
                }
                _ => tm.linear(t),
            }
        };
        let (mut ts, ka) = flat(self, a);
        let (tb, kb) = flat(self, b);
        ts.extend(tb.into_iter().map(|(t, c)| (t, c.wrapping_neg())));
        ts.sort_unstable_by_key(|x| x.0);
        let mut out: Vec<(T, u64)> = Vec::with_capacity(ts.len());
        for (t, c) in ts {
            match out.last_mut() {
                Some(last) if last.0 == t => last.1 = last.1.wrapping_add(c) & m,
                _ => out.push((t, c & m)),
            }
        }
        out.retain(|x| x.1 != 0);
        if out.is_empty() {
            return Some(ka.wrapping_sub(kb) & m);
        }
        let rules = out.iter().any(|&(t, _)| {
            matches!(
                self.node(t),
                Node::ZExt(_) | Node::SExt(_) | Node::Extract(..) | Node::Concat(..) | Node::Not(_)
            )
        });
        if !rules {
            return None;
        }
        let d = self.sub(a, b);
        self.as_const(d)
    }

    /// The linear form of `t` as `const_diff` reads it (`~x` as `-x - 1` above one bit), seen
    /// where it is stored; None if its terms are not sorted by id.
    fn lin_view(&self, t: T, w: u8) -> Option<LinView<'_>> {
        let (t, neg) = match *self.node(t) {
            Node::Not(x) if w > 1 => (x, true),
            _ => (t, false),
        };
        let (ts, single, k): (&[(T, u64)], Option<T>, u64) = match self.node(t) {
            Node::Const(v) => (&[], None, *v),
            Node::Sum(ts, k) => (ts, None, *k),
            _ => (&[], Some(t), 0),
        };
        if !ts.is_sorted_by_key(|x| x.0) {
            return None;
        }
        let k = if neg { k.wrapping_add(1).wrapping_neg() } else { k };
        Some(LinView { ts, single, neg, k })
    }

    #[track_caller]
    pub fn mul(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        self.same_width("mul", w, b);
        if let Some(c) = self.as_const(a) {
            return self.scale(b, c);
        }
        if let Some(c) = self.as_const(b) {
            return self.scale(a, c);
        }
        // A widening multiply with a signed operand, in terms of the unsigned product
        // (which is what a core without a signed long multiply computes):
        //   sext(x) * ext(y) == zext(x) * ext(y) - 2^n * (x < 0 ? y : 0)      (mod 2^2n)
        if let Some(r) = self.widening_mul(a, b) {
            return r;
        }
        // Distribute over sums so that polynomials have one normal form.
        let (ta, ka) = self.linear(a);
        let (tb, kb) = self.linear(b);
        let is_sum = |ts: &[(T, u64)], k: u64| !(ts.len() == 1 && ts[0].1 == 1 && k == 0);
        if (is_sum(&ta, ka) || is_sum(&tb, kb)) && (ta.len() + 1) * (tb.len() + 1) <= 64 {
            let mut out: Vec<(T, u64)> = Vec::new();
            for &(x, cx) in &ta {
                for &(y, cy) in &tb {
                    let m = self.monomial(x, y);
                    let (mt, mk) = self.linear(m);
                    debug_assert_eq!(mk, 0);
                    out.extend(mt.into_iter().map(|(t, c)| (t, c.wrapping_mul(cx).wrapping_mul(cy))));
                }
                out.push((x, cx.wrapping_mul(kb)));
            }
            for &(y, cy) in &tb {
                out.push((y, cy.wrapping_mul(ka)));
            }
            return self.mk_sum(w, out, ka.wrapping_mul(kb));
        }
        self.monomial(a, b)
    }

    /// `sext(x) * Y` with `Y` an extension, for products wider than 32 bits (`n` = width of
    /// `x`, `w` that of the product, `n < w <= 2n`):
    ///
    ///   sext(x) * Y == zext(x) * Y + 2^n * zext(trunc_n(Y) * sext_n(bit(n-1) of x))  (mod 2^w)
    ///
    /// Proof: sext(x) == zext(x) - 2^n * s (mod 2^w) with s the sign bit of x, so the product
    /// is zext(x) * Y - 2^n * s * Y.  Modulo 2^w, 2^n * V depends only on V mod 2^(w-n), and
    /// w - n <= n, so s * Y may be replaced by s * trunc_n(Y) computed in n bits, where
    /// -s * trunc_n(Y) == trunc_n(Y) * sext_n(s).  The remaining product zext(x) * Y is built by
    /// `mul` again, which applies the rule to a signed `Y` in turn.
    fn widening_mul(&mut self, a: T, b: T) -> Option<T> {
        let w = self.width(a);
        // Only products wider than a word: a 16x16 signed product is one native
        // multiplication, and its plain form keeps its range visible.
        if w <= 32 {
            return None;
        }
        let is_ext = |tm: &Self, t: T| matches!(tm.node(t), Node::SExt(_) | Node::ZExt(_));
        if !is_ext(self, a) || !is_ext(self, b) {
            return None;
        }
        for (p, q) in [(a, b), (b, a)] {
            let Node::SExt(x) = *self.node(p) else { continue };
            let n = self.width(x);
            if w > 2 * n {
                continue;
            }
            let zx = self.zext(x, w);
            let zz = self.mul(zx, q);
            let s = self.extract(x, n - 1, 1);
            let s = self.sext(s, n);
            let qn = self.trunc(q, n);
            let m = self.mul(qn, s);
            let zm = self.zext(m, w);
            return Some(self.mk_sum(w, vec![(zz, 1), (zm, 1u64 << n)], 0));
        }
        None
    }

    /// Append the factors of a product, or return false if the list
    /// would be too long. Repeated squaring can represent billions of
    /// factors with a few dozen shared nodes. Reserve a slot for each
    /// pending operand to bound the recursion depth as well.
    pub(crate) fn factors(&self, t: T, out: &mut Vec<T>) -> bool {
        fn visit(tm: &Terms, t: T, out: &mut Vec<T>, end: usize) -> bool {
            if out.len() >= end {
                return false;
            }
            match *tm.node(t) {
                Node::Mul(x, y) => visit(tm, y, out, end - 1) && visit(tm, x, out, end),
                _ => {
                    out.push(t);
                    true
                }
            }
        }
        visit(self, t, out, 128)
    }

    /// Sort and left-nest short products. Keep longer products shared.
    fn monomial(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        let mut fs = Vec::new();
        if !self.factors(a, &mut fs) || !self.factors(b, &mut fs) {
            return self.intern(Node::Mul(a.min(b), a.max(b)), w);
        }
        fs.sort_unstable();
        let mut acc = fs[0];
        for &f in &fs[1..] {
            acc = self.intern(Node::Mul(acc, f), w);
        }
        acc
    }

    #[track_caller]
    pub fn udiv(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        self.same_width("udiv", w, b);
        if let (Some(x), Some(y)) = (self.as_const(a), self.as_const(b)) {
            return self.konst(w, x.checked_div(y).unwrap_or(0));
        }
        // 0 / b is 0 for every b (x / 0 is 0 here).
        if self.as_const(a) == Some(0) {
            return a;
        }
        if let Some(c) = self.as_const(b) {
            if c == 1 {
                return a;
            }
            if c == 0 {
                return self.konst(w, 0);
            }
            // A quotient divided again: floor(floor(x / d1) / c) == floor(x / (d1 * c)).
            if let Some((x, d1, true)) = self.as_quotient(a, 0) {
                let wx = self.width(x);
                let d = d1 * c as u128;
                if d > mask(wx) as u128 {
                    return self.konst(w, 0);
                }
                let k = self.konst(wx, d as u64);
                let q = self.udiv(x, k);
                return self.resize(q, w, false);
            }
            // Exact division: x - x mod c is a multiple of the odd c, and dividing a multiple
            // by c is multiplying by the inverse of c modulo 2^w.  Used where the remainder has
            // a cheap form of its own (see `urem`), which is how compilers divide double words;
            // the dividend is written in the same 32-bit words.
            if w > 32 && Self::folds(w, c) && self.ubound(a, 0) > mask(32) {
                let r = self.urem(a, b);
                let inv = Self::inverse(c, w);
                let (lo, hi) = (self.extract(a, 0, 32), self.extract(a, 32, w - 32));
                let ts = vec![
                    (r, inv.wrapping_neg()),
                    (self.zext(hi, w), inv << 32),
                    (self.zext(lo, w), inv),
                ];
                return self.mk_sum(w, ts, 0);
            }
            // Narrow: zext(y) / c == zext(y / c).
            if let Node::ZExt(y) = *self.node(a) {
                let n = self.width(y);
                if c > mask(n) {
                    return self.konst(w, 0);
                }
                let k = self.konst(n, c);
                let q = self.udiv(y, k);
                return self.zext(q, w);
            }
            // Narrow to the bits the dividend can actually occupy.
            let ub = self.ubound(a, 0);
            let bl = (64 - ub.leading_zeros()).max(1) as u8;
            // A sum by a power of two 2^k is the shift right by k, a field from bit k
            // zero-extended (`lshr_c`), narrowed or not: the bits above `bl` are zero, so
            // floor(a / 2^k) is a[k..] whatever width the field is taken at.  Taken in the
            // form `lsr` gives (not the narrowed one) so that the machine's shift and the
            // source's `/ 4` of a bounded sum are the same term and no question has to prove
            // them equal.  (Only a choice between two equal forms, made here and not in
            // `extract`, so no rule of `extract` turns one into the other and back.)
            if bl < w && c.is_power_of_two() && matches!(self.node(a), Node::Sum(..)) {
                let k = c.trailing_zeros();
                if bl as u32 <= k {
                    return self.konst(w, 0);
                }
                return self.lshr_c(a, k);
            }
            if bl < w {
                let lowpart = self.extract(a, 0, bl);
                if c > mask(bl) {
                    return self.konst(w, 0);
                }
                let k = self.konst(bl, c);
                let q = self.udiv(lowpart, k);
                return self.zext(q, w);
            }
            // x / (2^k * d) == (x >> k) / d.
            let tz = c.trailing_zeros();
            if tz > 0 {
                let hi = self.extract(a, tz as u8, w - tz as u8);
                let odd = c >> tz;
                if w > 32 && Self::folds(w, odd) && self.ubound(hi, 0) > mask(32) {
                    // Stay at this width for the double-word form above.
                    let hi = self.zext(hi, w);
                    let k = self.konst(w, odd);
                    return self.udiv(hi, k);
                }
                let k = self.konst(w - tz as u8, c >> tz);
                let q = self.udiv(hi, k);
                return self.zext(q, w);
            }
        }
        // Unsigned division of two equally widened operands fits in
        // their original width. Division by zero returns zero at either
        // width. This also matches hardware UDIV on byte and halfword data.
        if let (&Node::ZExt(x), &Node::ZExt(y)) = (self.node(a), self.node(b))
            && self.width(x) == self.width(y)
        {
            let quotient = self.udiv(x, y);
            return self.zext(quotient, w);
        }
        self.intern(Node::UDiv(a, b), w)
    }

    /// `t` as the exact quotient `floor(x / d)` of a term `x` by a constant `d`, through
    /// zero-extensions and the top bits of a value (`y[lo..]` is floor(y / 2^lo) when the bits
    /// above it are zero).  The flag says whether a division node was found, as opposed to a
    /// shift alone.
    pub(crate) fn as_quotient(&self, t: T, depth: u32) -> Option<(T, u128, bool)> {
        if depth > 8 {
            return None;
        }
        match *self.node(t) {
            Node::UDiv(x, dv) => {
                let c = self.as_const(dv).filter(|&c| c != 0)?;
                let (x, d, _) = self.as_quotient(x, depth + 1).unwrap_or((x, 1, false));
                let d = d * c as u128;
                (d <= u64::MAX as u128).then_some((x, d, true))
            }
            Node::ZExt(y) => Some(self.as_quotient(y, depth + 1).unwrap_or((y, 1, false))),
            Node::Extract(y, lo) => {
                let (w, wy) = (self.width(t) as u32, self.width(y) as u32);
                if lo as u32 + w != wy && (self.ubound(y, depth + 1) as u128) >> (lo as u32 + w) != 0 {
                    return None;
                }
                let (x, d, div) = self.as_quotient(y, depth + 1).unwrap_or((y, 1, false));
                let d = d << lo;
                (d <= u64::MAX as u128).then_some((x, d, div))
            }
            _ => None,
        }
    }

    /// Bound a scaled unsigned remainder. Dividing `floor(x/d)` by `k` gives
    /// `floor(x/(d*k))`, so the rule also works when the dividend is itself a quotient.
    fn remainder_bound(&self, w: u8, terms: &[(T, u64)], depth: u32) -> Option<u64> {
        let width = mask(w);
        [(0, 1), (1, 0)].into_iter().find_map(|(i, j)| {
            let ((dividend, scale), (quotient, coefficient)) = (terms[i], terms[j]);
            let (num, factor, _) = self.as_quotient(quotient, depth)?;
            let (x, divisor, _) = self.as_quotient(dividend, depth).unwrap_or((dividend, 1, false));
            if num != x || !factor.is_multiple_of(divisor) {
                return None;
            }
            let k = (factor / divisor) as u64;
            let top = scale as u128 * (k - 1) as u128;
            (scale != 0 && coefficient == scale.wrapping_mul(k).wrapping_neg() & width && top <= width as u128)
                .then_some(top as u64)
        })
    }

    /// Distribution writes a weighted sum (d-a)*x + a*y as d*x - x*a + y*a.
    /// For 0 <= a <= d the weights are nonnegative and sum to d, so the result
    /// lies in [0, d*max(x,y)] for unsigned x and y. The identity holds modulo
    /// 2^w even if an intermediate wraps. Use the bound only when it fits.
    fn weighted_sum_bound(&self, w: u8, ts: &[(T, u64)], depth: u32) -> Option<u64> {
        if w > 64 || ts.len() != 3 {
            return None;
        }
        let &(x, d) = ts.iter().find(|&&(_, c)| c > 1 && c < mask(w))?;
        let &(xa, _) = ts.iter().find(|&&(_, c)| c == mask(w))?;
        let &(ya, _) = ts.iter().find(|&&(_, c)| c == 1)?;
        let other_factor = |product, factor| match *self.node(product) {
            Node::Mul(l, r) if l == factor => Some(r),
            Node::Mul(l, r) if r == factor => Some(l),
            _ => None,
        };
        let a = other_factor(xa, x)?;
        let y = other_factor(ya, a)?;
        if self.ubound(a, depth + 1) > d {
            return None;
        }
        let top = d.checked_mul(self.ubound(x, depth + 1).max(self.ubound(y, depth + 1)))?;
        (top <= mask(w)).then_some(top)
    }

    /// An upper bound on the unsigned value of a term.
    pub fn ubound(&self, t: T, depth: u32) -> u64 {
        let w = self.width(t);
        if depth > 8 {
            return mask(w);
        }
        let b = match *self.node(t) {
            Node::Const(v) => v,
            Node::ZExt(x) => self.ubound(x, depth + 1),
            Node::Extract(x, lo) => self.ubound(x, depth + 1) >> lo,
            Node::UDiv(x, d) => match self.as_const(d) {
                Some(c) if c > 0 => self.ubound(x, depth + 1) / c,
                _ => self.ubound(x, depth + 1),
            },
            Node::And(x, y) => self.ubound(x, depth + 1).min(self.ubound(y, depth + 1)),
            Node::LShr(x, _) => self.ubound(x, depth + 1),
            // Products and sums of non-negative terms that cannot wrap.
            Node::Mul(x, y) => {
                let p = self.ubound(x, depth + 1) as u128 * self.ubound(y, depth + 1) as u128;
                if p <= mask(w) as u128 { p as u64 } else { mask(w) }
            }
            // An unsigned remainder `x mod d` (recorded by `urem` when it built the term) is
            // below d.
            Node::Sum(..) if matches!(self.rem_facts.get(&t), Some(&(_, _, false))) => self.rem_facts[&t].1 - 1,
            // The unsigned remainder `x - d * (x / d)`, possibly computed in a narrower type, or
            // a multiple of it, `s*x - s*d * (x / d)` (an index scaled to the element size).
            // Exact: modulo 2^w the sum is `s * (x mod d)`, with `x mod d <= d - 1`; when
            // `s * (d - 1)` is below 2^w the product does not wrap, so the sum is at most that.
            Node::Sum(ref ts, k) => {
                if k == 0
                    && ts.len() == 2
                    && let Some(hi) = self.remainder_bound(w, ts, depth)
                {
                    return hi;
                }
                if k == 0
                    && let Some(hi) = self.weighted_sum_bound(w, ts, depth)
                {
                    return hi;
                }
                let mut acc = Some(k as u128);
                for &(x, c) in ts.iter() {
                    acc = acc.and_then(|a| {
                        let v = a + c as u128 * self.ubound(x, depth + 1) as u128;
                        (v <= mask(w) as u128).then_some(v)
                    });
                }
                acc.map_or(mask(w), |v| v as u64)
            }
            _ => mask(w),
        };
        b.min(mask(w))
    }

    /// Bounds (inclusive) on the signed value of a term.
    pub fn srange(&self, t: T, depth: u32) -> (i64, i64) {
        let w = self.width(t);
        let full = if w >= 64 {
            (i64::MIN, i64::MAX)
        } else {
            (-(1i64 << (w - 1)), (1i64 << (w - 1)) - 1)
        };
        if depth > 8 {
            return full;
        }
        let fits = |lo: i128, hi: i128| lo >= full.0 as i128 && hi <= full.1 as i128;
        let r: Option<(i128, i128)> = match self.node(t) {
            Node::Const(v) => {
                let v = sext64(*v, w) as i128;
                Some((v, v))
            }
            Node::SExt(x) => {
                let (a, b) = self.srange(*x, depth + 1);
                Some((a as i128, b as i128))
            }
            Node::ZExt(x) => Some((0, self.ubound(*x, depth + 1) as i128)),
            // A product lies between the extreme products of the bounds (kept if it fits).
            Node::Mul(x, y) => {
                let ((a, b), (c, d)) = (self.srange(*x, depth + 1), self.srange(*y, depth + 1));
                let ps = [
                    a as i128 * c as i128,
                    a as i128 * d as i128,
                    b as i128 * c as i128,
                    b as i128 * d as i128,
                ];
                Some((*ps.iter().min().unwrap(), *ps.iter().max().unwrap()))
            }
            Node::SDiv(x, d) => match self.as_const(*d).map(|c| sext64(c, w)) {
                // Truncating division by a positive constant is monotone.
                Some(c) if c >= 1 => {
                    let (a, b) = self.srange(*x, depth + 1);
                    Some(((a / c) as i128, (b / c) as i128))
                }
                _ => None,
            },
            // The low bits of a value that fits in them.
            Node::Extract(x, 0) => {
                let (a, b) = self.srange(*x, depth + 1);
                Some((a as i128, b as i128))
            }
            // The top bits: an arithmetic shift, i.e. a flooring division.
            Node::Extract(x, lo) if *lo as u32 + w as u32 == self.width(*x) as u32 => {
                let (a, b) = self.srange(*x, depth + 1);
                Some(((a >> lo) as i128, (b >> lo) as i128))
            }
            Node::Sum(ts, k) => {
                // If a correlated sum (remainder or weighted sum) stays below
                // the sign bit, its unsigned bound also bounds the signed value.
                if *k == 0
                    && ts.len() == 2
                    && let Some(hi) = self.remainder_bound(w, ts, depth)
                    && hi <= full.1 as u64
                {
                    return (0, hi as i64);
                }
                if *k == 0
                    && let Some(hi) = self.weighted_sum_bound(w, ts, depth)
                    && hi <= full.1 as u64
                {
                    return (0, hi as i64);
                }
                let k = sext64(*k, w) as i128;
                // Each product is below 2^126 in magnitude; a bound that leaves the range of
                // the width is abandoned at once, so the running sums stay far inside i128.
                let mut acc = Some((k, k));
                for &(x, c) in ts.iter() {
                    let Some((lo, hi)) = acc else { break };
                    let c = sext64(c, w) as i128;
                    let (a, b) = self.srange(x, depth + 1);
                    let (p, q) = (c * a as i128, c * b as i128);
                    let (lo, hi) = (lo + p.min(q), hi + p.max(q));
                    let sane = |v: i128| v.unsigned_abs() < 1u128 << 100;
                    acc = (sane(lo) && sane(hi)).then_some((lo, hi));
                }
                acc
            }
            Node::Ite(_, x, y) => {
                let (a, b) = self.srange(*x, depth + 1);
                let (c, d) = self.srange(*y, depth + 1);
                Some((a.min(c) as i128, b.max(d) as i128))
            }
            _ => {
                let ub = self.ubound(t, depth + 1);
                (w < 64 || ub <= i64::MAX as u64).then_some((0, ub as i128))
            }
        };
        match r {
            Some((lo, hi)) if fits(lo, hi) => (lo as i64, hi as i64),
            _ => full,
        }
    }

    /// Does the signed value of `t` fit in `n` bits?
    fn sfits(&self, t: T, n: u8) -> bool {
        let (lo, hi) = self.srange(t, 0);
        n >= 64 || (lo >= -(1i64 << (n - 1)) && hi < (1i64 << (n - 1)))
    }

    #[track_caller]
    pub fn sdiv(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        self.same_width("sdiv", w, b);
        if let (Some(x), Some(y)) = (self.as_const(a), self.as_const(b)) {
            let (x, y) = (sext64(x, w), sext64(y, w));
            let r = if y == 0 { 0 } else { x.wrapping_div(y) };
            return self.konst(w, r as u64);
        }
        // 0 / b is 0 for every b (x / 0 is 0 here).
        if self.as_const(a) == Some(0) {
            return a;
        }
        // Non-negative operands divide the same way signed and unsigned (and x / 0 is 0 in both).
        if self.srange(a, 0).0 >= 0 && self.srange(b, 0).0 >= 0 {
            return self.udiv(a, b);
        }
        if let Some(c) = self.as_const(b) {
            if c == 1 {
                return a;
            }
            if c == 0 {
                return self.konst(w, 0);
            }
            // x / -d == -(x / d), also for INT_MIN (and x / -1 wraps like negation does).
            // Not for d = INT_MIN, whose negation is itself.
            if c >> (w - 1) == 1 && c != 1u64 << (w - 1) {
                let k = self.konst(w, c.wrapping_neg() & mask(w));
                let q = self.sdiv(a, k);
                return self.neg(q);
            }
            // Narrow to the bits the dividend and the (positive) divisor need as signed numbers.
            let (lo, hi) = self.srange(a, 0);
            let need = |v: i64| 65 - (if v < 0 { !v } else { v }).leading_zeros();
            let n = need(lo).max(need(hi)).max(need(c as i64)) as u8;
            if n < w && !matches!(self.node(a), Node::SExt(_)) {
                let low = self.extract(a, 0, n);
                let k = self.konst(n, c);
                let q = self.sdiv(low, k);
                return self.sext(q, w);
            }
            // Narrow: sext(y) / c == sext(y / c) when c fits and is not -1 (no overflow case).
            if let Node::SExt(y) = *self.node(a) {
                let n = self.width(y);
                let cs = sext64(c, w);
                if cs != -1 && cs >= -(1i64 << (n - 1)) && cs < (1i64 << (n - 1)) {
                    let k = self.konst(n, c);
                    let q = self.sdiv(y, k);
                    return self.sext(q, w);
                }
            }
        }
        // A constant divided by a value of either sign, as code without a signed divide
        // computes it (`INT_MIN / x` as `-(0x80000000 / x)` for a positive x): the quotient of
        // the magnitudes, negated where the signs differ,
        //     k / b == (b < 0 ? -(|k| / -b) : |k| / b) * sign(k)
        // with every quotient unsigned.  It holds modulo 2^w for every b: -b is |b| also for
        // b = INT_MIN (2^(w-1) unsigned), |k| is -k also for k = INT_MIN, x / 0 is 0 on both
        // sides, and INT_MIN / -1 is |INT_MIN| / 1 = INT_MIN as the ARM convention has it.
        // Each arm is the division the code makes on the path where it knows the sign.
        if let Some(k) = self.as_const(a) {
            let negative = k >> (w - 1) & 1 == 1;
            let mag = self.konst(w, if negative { k.wrapping_neg() & mask(w) } else { k });
            let zero = self.konst(w, 0);
            let below = self.slt(b, zero);
            let nb = self.neg(b);
            let qn = self.udiv(mag, nb);
            let qp = self.udiv(mag, b);
            let (when_neg, when_pos) = if negative {
                (qn, self.neg(qp))
            } else {
                (self.neg(qn), qp)
            };
            return self.ite(below, when_neg, when_pos);
        }
        // By a power of two 2^k (0 < k < w - 1), as compilers divide: the dividend plus
        // 2^k - 1 where it is negative, shifted right arithmetically by k,
        //     x / 2^k == (x + (x < 0 ? 2^k - 1 : 0)) >>s k
        // For x >= 0 this is floor(x / 2^k), the truncated quotient.  For x < 0 the sum does
        // not wrap (x + 2^k - 1 < 2^k - 1 <= 2^(w-1) - 1, and > x), and floor((x + 2^k - 1) / 2^k)
        // is ceil(x / 2^k), the quotient truncated toward zero, as C and the divide
        // instruction have it.  (x >>s (w-1)) >>u (w-k) is 2^k - 1 where x < 0 and 0 elsewhere.
        // The division circuit relates the two forms only through a long search.
        if let Some(c) = self.as_const(b)
            && c.is_power_of_two()
            && c.trailing_zeros() >= 1
            && c.trailing_zeros() + 1 < w as u32
        {
            let k = c.trailing_zeros();
            let sign = self.ashr_c(a, w as u32 - 1);
            let bias = self.lshr_c(sign, w as u32 - k);
            let s = self.add(a, bias);
            return self.ashr_c(s, k);
        }
        self.intern(Node::SDiv(a, b), w)
    }

    // ----- division by multiplication ---------------------------------------
    //
    // Compilers replace division by a constant d with a multiplication by a
    // "magic" reciprocal M and a shift.  SAT solvers are hopeless at proving
    // that identity, so the normaliser recognises the pattern and rewrites it
    // back to a division, checking the exact arithmetic condition under which
    // the identity is a theorem (Granlund & Montgomery, "Division by Invariant
    // Integers using Multiplication"):
    //
    //   unsigned, 0 <= x < 2^n:   floor(M*x / 2^s) == floor(x / d)
    //       if  2^s <= M*d <= 2^s + 2^(s-n)
    //   signed, -2^(n-1) <= x < 2^(n-1):
    //       floor(M*x / 2^s) == trunc(x / d) - (x < 0 ? 1 : 0)
    //       if  2^s < M*d <= 2^s + 2^(s-n+1)

    fn magic_divisor(m: u128, s: u32, n: u32, signed: bool) -> Option<u64> {
        if m == 0 || s > 100 || n == 0 || n > 64 {
            return None;
        }
        let p = 1u128 << s;
        let d = p.div_ceil(m);
        let e = m.checked_mul(d)?.checked_sub(p)?;
        let slack = if signed {
            (s + 1).checked_sub(n)?
        } else {
            s.checked_sub(n)?
        };
        if e > (1u128 << slack) || (signed && (e == 0 || d < 2)) || d > u64::MAX as u128 {
            return None;
        }
        Some(d as u64)
    }

    /// Bits `[lo, lo + w)` of `M * ext(x)` as a division, if the magic-number theorem applies.
    fn magic_extract(&mut self, a: T, lo: u8, w: u8) -> Option<T> {
        let wa = self.width(a);
        let Node::Sum(ts, 0) = self.node(a).clone() else {
            return None;
        };
        if ts.len() == 1 {
            let (e, c) = ts[0];
            let (x, signed) = match *self.node(e) {
                Node::ZExt(x) => (x, false),
                Node::SExt(x) => (x, true),
                _ => return None,
            };
            let n = self.width(x);
            if wa <= n {
                return None;
            }
            // A negative reciprocal (division by a negative constant): with P = |M| * x,
            //   floor(-P / 2^s) = -floor(P / 2^s) - (x != 0)
            // provided P / 2^s is an integer only for x = 0.
            let neg_c = c.wrapping_neg() & mask(wa);
            if signed && c >> (wa - 1) == 1 && neg_c < 1u64 << (wa - n).min(63) {
                let d = Self::magic_divisor(neg_c as u128, lo as u32, n as u32, true)?;
                // At the very edge of the theorem's range P / 2^s is also an integer for
                // x = INT_MIN; leave that case alone.
                let e = (neg_c as u128 * d as u128).checked_sub(1u128 << lo)?;
                if e >= 1u128 << (lo as u32 + 1 - n as u32) {
                    return None;
                }
                // floor(P / 2^s) = trunc(x / d) - (x < 0), so the result is -trunc(x / d) - (x > 0).
                let q = self.magic_quotient(x, d);
                let zero = self.konst(n, 0);
                let gt = self.slt(zero, x);
                let gt = self.zext(gt, n);
                let r = self.mk_sum(n, vec![(q, u64::MAX), (gt, u64::MAX)], 0);
                return Some(self.resize(r, w, true));
            }
            // The product must not overflow the width of the sum.
            if c >= 1u64 << (wa - n).min(63) {
                return None;
            }
            // An unsigned operand known to be small behaves like a narrower one.
            let bits = if signed {
                n as u32
            } else {
                (64 - self.ubound(x, 0).leading_zeros()).clamp(1, n as u32)
            };
            let d = Self::magic_divisor(c as u128, lo as u32, bits, signed)?;
            return Some(self.magic_result(x, d, signed, w));
        }
        // Two-step form for reciprocals one bit too wide:
        //   t = hi(M' * x);  t + ((x - t) >> 1)  ==  floor((2^n + M') * x / 2^(n+1))
        if ts.len() == 2 && ts[0].1 == 1 && ts[1].1 == 1 {
            for (t, u) in [(ts[0].0, ts[1].0), (ts[1].0, ts[0].0)] {
                let Some((x, m)) = self.high_product(t) else { continue };
                let n = self.width(x);
                if wa != n {
                    continue;
                }
                let Node::ZExt(h) = *self.node(u) else { continue };
                let Node::Extract(diff, 1) = *self.node(h) else {
                    continue;
                };
                if self.width(h) != n - 1 {
                    continue;
                }
                let expect = self.mk_sum(n, vec![(x, 1), (t, u64::MAX)], 0);
                if diff != expect {
                    continue;
                }
                let m33 = (1u128 << n) + m as u128;
                let d = Self::magic_divisor(m33, n as u32 + 1 + lo as u32, n as u32, false)?;
                return Some(self.magic_result(x, d, false, w));
            }
        }
        if lo > 0 && (2..=4).contains(&ts.len()) {
            return self.magic_factored(&ts, lo, w);
        }
        None
    }

    /// A reciprocal multiplied into an operand that the normaliser has expanded (typically a
    /// remainder): bits `[lo, lo + w)` of `S = sum(c_i * e_i)` (mod 2^wa) read as `M * X`.
    ///
    /// For an odd candidate M (one of the coefficients), a_i = c_i * M^-1 (mod 2^wa) gives
    /// S == M * sum(a_i * e_i) (mod 2^wa).  X is one of:
    ///  - every e_i is zext(x_i) and 2n <= wa: the n-bit sum(a_i * x_i), when the normaliser's
    ///    own (sound) zero-extension of it is the term sum(a_i * e_i), so that
    ///    S == M * zext(X) (mod 2^wa) with M < 2^(wa-n): no wrap-around;
    ///  - otherwise the wa-bit sum(a_i * e_i), when M * ubound(X) < 2^wa: S == M * X exactly.
    ///
    /// Either way S is the exact integer product M * X with 0 <= X < 2^bits, and the magic
    /// number theorem (checked by `magic_divisor`) turns its bits from lo up into X / d.
    fn magic_factored(&mut self, ts: &[(T, u64)], lo: u8, w: u8) -> Option<T> {
        let wa = self.width(ts[0].0);
        let xs: Option<Vec<T>> = ts
            .iter()
            .map(|&(e, _)| match *self.node(e) {
                Node::ZExt(x) => Some(x),
                _ => None,
            })
            .collect();
        let n = xs.as_ref().and_then(|xs| xs.iter().map(|&x| self.width(x)).max());
        for &(_, m) in ts {
            if m & 1 == 0 || m == 1 {
                continue;
            }
            let inv = Self::inverse(m, wa);
            let a: Vec<u64> = ts.iter().map(|&(_, c)| c.wrapping_mul(inv) & mask(wa)).collect();
            let wide: Vec<(T, u64)> = ts.iter().zip(&a).map(|(&(e, _), &ai)| (e, ai)).collect();
            let wide = self.mk_sum(wa, wide, 0);
            let mut x = None;
            if let (Some(xs), Some(n)) = (&xs, n)
                && 2 * n <= wa
                && m < 1u64 << (wa - n)
            {
                let narrow: Vec<(T, u64)> = xs.iter().zip(&a).map(|(&x, &ai)| (self.zext(x, n), ai)).collect();
                let nx = self.mk_sum(n, narrow, 0);
                if self.zext(nx, wa) == wide {
                    x = Some(nx);
                }
            }
            if x.is_none() && (m as u128) * (self.ubound(wide, 0) as u128) <= mask(wa) as u128 {
                x = Some(wide);
            }
            let Some(x) = x else { continue };
            let bits = (64 - self.ubound(x, 0).leading_zeros()).clamp(1, self.width(x) as u32);
            if let Some(d) = Self::magic_divisor(m as u128, lo as u32, bits, false) {
                return Some(self.magic_result(x, d, false, w));
            }
        }
        None
    }

    /// `t == extract(M * zext(x), n, n)` with x of width n: returns (x, M).
    fn high_product(&self, t: T) -> Option<(T, u64)> {
        let Node::Extract(s, lo) = *self.node(t) else {
            return None;
        };
        let Node::Sum(ts, 0) = self.node(s) else { return None };
        if ts.len() != 1 {
            return None;
        }
        let Node::ZExt(x) = *self.node(ts[0].0) else {
            return None;
        };
        let n = self.width(x);
        if lo != n || self.width(t) != n || self.width(s) != 2 * n || (n < 64 && ts[0].1 >> n != 0) {
            return None;
        }
        Some((x, ts[0].1))
    }

    fn magic_result(&mut self, x: T, d: u64, signed: bool, w: u8) -> T {
        let n = self.width(x);
        if !signed {
            if d > mask(n) {
                return self.konst(w, 0);
            }
            let k = self.konst(n, d);
            let q = self.udiv(x, k);
            return self.resize(q, w, false);
        }
        // floor(M*x / 2^s) = trunc(x / d) + (x >> (n-1))
        let q = self.magic_quotient(x, d);
        let sign = self.ashr_c(x, n as u32 - 1);
        let r = self.add(q, sign);
        self.resize(r, w, true)
    }

    /// trunc(x / d) for a signed `x` and a positive integer `d` that may exceed the range of `x`.
    fn magic_quotient(&mut self, x: T, d: u64) -> T {
        let n = self.width(x);
        let smin = (mask(n) >> 1) + 1;
        if d > smin {
            self.konst(n, 0)
        } else if d == smin {
            // 2^(n-1) is not a positive n-bit number, but INT_MIN / 2^(n-1) is -1:
            // divide by the bit pattern (which reads as -2^(n-1)) and negate.
            let k = self.konst(n, d);
            let q = self.sdiv(x, k);
            self.neg(q)
        } else {
            let k = self.konst(n, d);
            self.sdiv(x, k)
        }
    }

    #[track_caller]
    pub fn urem(&mut self, a: T, b: T) -> T {
        // A double-width value modulo a divisor of 2^n - 1 (3, 5, 15, 17, 255, 257, 65535, ...):
        // 2^n == 1 (mod d), so the remainder is that of the sum of the two halves.  With the
        // end-around carry that sum fits in n bits:
        //     s = lo + hi + carry(lo + hi)  ==  x  (mod 2^n - 1)
        // This is the form compilers use, and unlike x itself it is symmetric in the halves.
        let w = self.width(a);
        if w > 32
            && let Some(d) = self.as_const(b)
            && let Some(bits) = Self::fold_bits(d)
            && bits < 32
            && self.ubound(a, 0) > mask(32)
            && Self::chunk_sum_fits(w, bits)
        {
            // The same with 2^bits == 1 (mod d) for some bits < 32 (7, 9, 11, 13, 25, ...):
            // x is the sum of its bits-wide chunks times powers of 2^bits, each 1 modulo d, so
            //     x == x[0..b] + x[b..2b] + x[2b..]  (mod d),
            // a sum that fits in 32 bits (b >= 17 and w <= 64).
            let mut chunks = Vec::new();
            let mut at = 0u8;
            while at < w {
                let n = bits.min(w - at);
                let c = self.extract(a, at, n);
                chunks.push((self.zext(c, 32), 1));
                at += n;
            }
            let s = self.mk_sum(32, chunks, 0);
            let dk = self.konst(32, d);
            let r = self.urem(s, dk);
            return self.zext(r, w);
        }
        if w > 32
            && let Some(d) = self.as_const(b)
            && Self::fold_bits(d) == Some(32)
            && self.ubound(a, 0) > mask(32)
        {
            let n = 32u8;
            let (lo, hi) = (self.extract(a, 0, n), self.extract(a, n, w - n));
            let hi = self.zext(hi, n);
            let (zl, zh) = (self.zext(lo, n + 1), self.zext(hi, n + 1));
            let wide = self.add(zl, zh);
            let c = self.extract(wide, n, 1);
            let c = self.zext(c, n);
            let s = self.mk_sum(n, vec![(lo, 1), (hi, 1), (c, 1)], 0);
            let dk = self.konst(n, d);
            let r = self.urem(s, dk);
            return self.zext(r, w);
        }
        let q = self.udiv(a, b);
        let p = self.mul(q, b);
        let r = self.sub(a, p);
        self.note_remainder(r, a, b, false);
        r
    }

    #[track_caller]
    pub fn srem(&mut self, a: T, b: T) -> T {
        let q = self.sdiv(a, b);
        let p = self.mul(q, b);
        let r = self.sub(a, p);
        self.note_remainder(r, a, b, true);
        r
    }

    fn note_remainder(&mut self, r: T, x: T, d: T, signed: bool) {
        let w = self.width(x);
        let Some(mut d) = self.as_const(d) else { return };
        if signed {
            // x rem -d == x rem d; INT_MIN is a power of two.
            d = (sext64(d, w).unsigned_abs()) & mask(w);
        }
        if d < 3 || d.is_power_of_two() || self.as_const(r).is_some() || w < 2 {
            return;
        }
        self.rem_facts.insert(r, (x, d, signed));
        if let Node::Sum(ts, k) = self.node(r)
            && *k != 0
        {
            let linear = self.mk_sum(w, ts.to_vec(), 0);
            self.rem_offsets.insert(linear, r);
        }
    }

    /// Match `lhs == rhs` after equality moved the constant to the right.
    /// For example, if `lhs + 1` is the recorded remainder, compare it to
    /// `rhs + 1` at the original width. The dividend still wraps before division.
    fn remainder_eq(&self, lhs: T, rhs: u64) -> Option<((T, u64, bool), u64)> {
        if let Some(&fact) = self.rem_facts.get(&lhs) {
            return Some((fact, rhs));
        }
        let &rem = self.rem_offsets.get(&lhs)?;
        let r = rhs.wrapping_add(self.offset(rem)) & mask(self.width(rem));
        Some((self.rem_facts[&rem], r))
    }

    /// For an odd divisor d >= 3, the largest b in 17..=32 with 2^b == 1 (mod d): a
    /// double word is congruent modulo d to the sum of its b-bit chunks, which fits in a word
    /// (the form GCC divides double words by).  None if there is no such b.
    fn fold_bits(d: u64) -> Option<u8> {
        if d < 3 || d & 1 == 0 || d > mask(32) {
            return None;
        }
        (17..=32u8).rev().find(|&b| (1u128 << b) % d as u128 == 1)
    }

    /// `urem` has a word-sized form for a `w`-bit value modulo `d` (and `udiv` the exact
    /// division built on it).
    fn folds(w: u8, d: u64) -> bool {
        match Self::fold_bits(d) {
            Some(32) => true,
            Some(bits) => Self::chunk_sum_fits(w, bits),
            None => false,
        }
    }

    /// The sum of the `bits`-wide chunks of a `w`-bit value is below 2^32.
    fn chunk_sum_fits(w: u8, bits: u8) -> bool {
        let (mut at, mut max) = (0u32, 0u128);
        while at < w as u32 {
            let n = (bits as u32).min(w as u32 - at);
            max += (1u128 << n) - 1;
            at += n;
        }
        max <= mask(32) as u128
    }

    /// Multiplicative inverse of an odd number modulo 2^w.
    fn inverse(d: u64, w: u8) -> u64 {
        let mut inv = d; // correct to 3 bits
        for _ in 0..6 {
            inv = inv.wrapping_mul(2u64.wrapping_sub(d.wrapping_mul(inv)));
        }
        inv & mask(w)
    }

    /// `x mod d == r` without the division (Hacker's Delight 10-17; LLVM's urem/srem
    /// seteq folds).  With d = 2^k * d0, d0 odd, P = d0^-1 mod 2^n and ror = rotate right:
    ///
    ///   unsigned:  x mod d == r  <=>  ror((x - r) * P, k) <= floor((2^n - 1 - r) / d)   (r < d)
    ///   signed:    x rem d == 0  <=>  ror(x * P + A, k) <= floor(2A / 2^k),
    ///              A = floor((2^(n-1) - 1) / d0) with its low k bits cleared
    fn rem_test(&mut self, x: T, d: u64, signed: bool, r: u64) -> Option<T> {
        let n = self.width(x);
        let k = d.trailing_zeros() as u8;
        let d0 = d >> k;
        let p = Self::inverse(d0, n);
        let (sum, bound) = if signed {
            if r != 0 {
                return None;
            }
            let a = ((mask(n) >> 1) / d0) & !mask(k);
            (self.mk_sum(n, vec![(x, p)], a), (2 * a) >> k)
        } else {
            if r >= d {
                return Some(self.fals());
            }
            let y = self.add_const(x, r.wrapping_neg());
            (self.scale(y, p), (mask(n) - r) / d)
        };
        let t = if k == 0 {
            sum
        } else {
            let (lo, hi) = (self.extract(sum, 0, k), self.extract(sum, k, n - k));
            self.concat(lo, hi)
        };
        let b = self.konst(n, bound);
        Some(self.ule(t, b))
    }

    // ----- bitwise --------------------------------------------------------

    #[track_caller]
    pub fn not(&mut self, a: T) -> T {
        let w = self.width(a);
        match self.node(a) {
            Node::Const(v) => {
                let v = !*v;
                self.konst(w, v)
            }
            Node::Not(x) => *x,
            // ~x == -x - 1: keep arithmetic in the linear normal form.
            Node::Sum(..) if w > 1 => self.mk_sum(w, vec![(a, u64::MAX)], u64::MAX),
            // A double word word by word (see `by_words`).
            _ if w == 64 && self.word_pair(a) => {
                let (h, l) = (self.extract(a, 32, 32), self.extract(a, 0, 32));
                let (h, l) = (self.not(h), self.not(l));
                self.concat(h, l)
            }
            _ => self.intern(Node::Not(a), w),
        }
    }

    #[track_caller]
    pub fn and(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        self.same_width("and", w, b);
        if w == 64 && (self.word_pair(a) || self.word_pair(b)) {
            return self.by_words(a, b, Self::and);
        }
        let (a, b) = if self.as_const(a).is_some() { (b, a) } else { (a, b) };
        if a == b {
            return a;
        }
        if let Some(c) = self.as_const(b) {
            if let Some(x) = self.as_const(a) {
                return self.konst(w, x & c);
            }
            if c == 0 {
                return b;
            }
            if c == mask(w) {
                return a;
            }
            // A mask that keeps only bits of the extended value itself: the sign copies are
            // all cleared, so the sign extension is the zero extension (`(signed char)b & 2`
            // is `(unsigned char)b & 2`, whichever load the compiler used).
            if let Node::SExt(x) = *self.node(a)
                && c >> self.width(x) == 0
            {
                let z = self.zext(x, w);
                return self.and(z, b);
            }
            // Low mask: express as zero-extension of the low bits.
            if c & c.wrapping_add(1) == 0 {
                let k = c.trailing_ones() as u8;
                let lo = self.extract(a, 0, k);
                return self.zext(lo, w);
            }
            // High mask: clearing the low k bits is (x >> k) << k.
            let inv = !c & mask(w);
            if inv & inv.wrapping_add(1) == 0 {
                if let Some(r) = self.round_down(a, inv) {
                    return r;
                }
                let k = inv.count_ones() as u8;
                let hi = self.extract(a, k, w - k);
                let z = self.zext(hi, w);
                return self.scale(z, 1u64 << k);
            }
            if let Node::And(x, y) = *self.node(a)
                && let Some(c2) = self.as_const(y)
            {
                let k = self.konst(w, c & c2);
                return self.and(x, k);
            }
            return self.intern(Node::And(a, b), w);
        }
        if self.is_complement(a, b) {
            return self.konst(w, 0);
        }
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.intern(Node::And(a, b), w)
    }

    /// `a & !low` for a mask `low` of the low bits, where that is `a` itself or `a` less the
    /// low bits of its constant: rounding down a known multiple plus a constant,
    /// `(x + k) & ~m` is `x + (k & ~m)` when the low bits of `x` are zero.
    fn round_down(&mut self, a: T, low: u64) -> Option<T> {
        if self.known_zero(a, 0) & low == low {
            return Some(a);
        }
        if let Node::Sum(_, k0) = *self.node(a)
            && k0 & low != 0
        {
            let rest = self.add_const(a, (k0 & low).wrapping_neg());
            if self.known_zero(rest, 0) & low == low {
                return Some(rest);
            }
        }
        None
    }

    #[track_caller]
    pub fn or(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        self.same_width("or", w, b);
        if w == 64 && (self.word_pair(a) || self.word_pair(b)) {
            return self.by_words(a, b, Self::or);
        }
        let (a, b) = if self.as_const(a).is_some() { (b, a) } else { (a, b) };
        if a == b {
            return a;
        }
        if let Some(c) = self.as_const(b) {
            if let Some(x) = self.as_const(a) {
                return self.konst(w, x | c);
            }
            if c == 0 {
                return a;
            }
            if c == mask(w) {
                return b;
            }
            // Setting bits known to be clear is adding them.
            if self.known_zero(a, 0) & c == c {
                return self.add(a, b);
            }
            return self.intern(Node::Or(a, b), w);
        }
        if self.is_complement(a, b) {
            return self.konst(w, mask(w));
        }
        if let Some(r) = self.rotation(a, b) {
            return r;
        }
        // No bit can be set in both: the union is the sum, which the linear normal form handles.
        if (self.known_zero(a, 0) | self.known_zero(b, 0)) & mask(w) == mask(w) || self.masked_by_complements(a, b) {
            return self.add(a, b);
        }
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.intern(Node::Or(a, b), w)
    }

    /// A bitwise operation on double words of which one is held as two words, word by word:
    /// `op(a, b) == op(a[32..], b[32..]) :: op(a[..32], b[..32])` (exact: each bit of the
    /// result is the operation on the same bit of the operands).  That is how a 32-bit machine
    /// computes it, and the words of sums and loads have normal forms of their own (see
    /// `extract_of_words`, `split_words`).
    /// A double word held as two words: a concatenation at bit 32 or an 8-byte load.
    fn word_pair(&self, t: T) -> bool {
        match *self.node(t) {
            Node::Concat(_, l) => self.width(l) == 32,
            Node::Load(..) => self.width(t) == 64,
            _ => false,
        }
    }

    fn by_words(&mut self, a: T, b: T, op: fn(&mut Self, T, T) -> T) -> T {
        let (ah, al) = (self.extract(a, 32, 32), self.extract(a, 0, 32));
        let (bh, bl) = (self.extract(b, 32, 32), self.extract(b, 0, 32));
        let h = op(self, ah, bh);
        let l = op(self, al, bl);
        self.concat(h, l)
    }

    /// A rotation written with shifts, `(x >> n) | (x << (w - n))`, as the concatenation a
    /// rotate instruction gives: `x[0..n] :: x[n..w]`.  The left shift of a sum has already been
    /// distributed over its terms, so it is recognised by building `x << (w - n)` again; x is
    /// read off `x >> n`, or off the record of the shift that built it (see `shifted`).
    /// Exact: the two shifted values have no bit in common, and their union puts bits
    /// `[n, w)` of x at the bottom and bits `[0, n)` at the top.
    fn rotation(&mut self, a: T, b: T) -> Option<T> {
        let w = self.width(a);
        for (p, q) in [(a, b), (b, a)] {
            // p == x >> n: read off its form, else off the shift that built it.
            let mut cands: [Option<(T, u8)>; 2] = [None, None];
            if let Node::ZExt(e) = *self.node(p)
                && let Node::Extract(x, n) = *self.node(e)
                && self.width(x) == w
                && n != 0
                && n as u32 + self.width(e) as u32 == w as u32
            {
                cands[0] = Some((x, n));
            }
            cands[1] = self.shifted.get(&p).copied().filter(|&c| Some(c) != cands[0]);
            for (x, n) in cands.into_iter().flatten() {
                if self.width(x) != w || n == 0 || n >= w || self.shl_c(x, (w - n) as u32) != q {
                    continue;
                }
                let lo = self.extract(x, 0, n);
                let hi = self.extract(x, n, w - n);
                return Some(self.concat(lo, hi));
            }
        }
        None
    }

    /// Bits of `t` that are zero for every input.
    pub fn known_zero(&self, t: T, depth: u32) -> u64 {
        let w = self.width(t);
        if depth > 6 {
            return 0;
        }
        let z = match *self.node(t) {
            Node::Const(v) => !v,
            Node::Sym(id) => self.aligned_syms.get(&id).map_or(0, |&b| mask(b)),
            Node::ZExt(x) => self.known_zero(x, depth + 1) | !mask(self.width(x)),
            Node::SExt(x) => self.known_zero(x, depth + 1) & mask(self.width(x) - 1),
            Node::And(x, y) => self.known_zero(x, depth + 1) | self.known_zero(y, depth + 1),
            Node::Or(x, y) | Node::Xor(x, y) => self.known_zero(x, depth + 1) & self.known_zero(y, depth + 1),
            Node::Ite(_, x, y) => self.known_zero(x, depth + 1) & self.known_zero(y, depth + 1),
            Node::Extract(x, lo) => self.known_zero(x, depth + 1) >> lo,
            Node::Concat(h, l) => {
                let wl = self.width(l);
                (self.known_zero(h, depth + 1) << wl) | (self.known_zero(l, depth + 1) & mask(wl))
            }
            Node::Sum(ref ts, k) => {
                // Low bits: every non-constant summand is a multiple of 2^tz, so the low tz
                // bits are those of the constant (no carry reaches them).
                let mut tz = 64;
                for &(x, c) in ts.iter() {
                    let low = (!self.known_zero(x, depth + 1) & mask(w)).trailing_zeros();
                    tz = tz.min(c.trailing_zeros() + low);
                }
                let low = mask(tz.min(64) as u8) & !k;
                // Bit fields: summands `2^j * x` (and the constant) whose possibly non-zero bits
                // are disjoint add without a carry, so the sum is their union and every bit
                // none of them can set is zero (a value put together a byte at a time).
                let mut seen = k & mask(w);
                let mut disjoint = true;
                for &(x, c) in ts.iter() {
                    if !c.is_power_of_two() {
                        disjoint = false;
                        break;
                    }
                    let j = c.trailing_zeros();
                    let nz = ((!self.known_zero(x, depth + 1) & mask(w)) << j) & mask(w);
                    if nz & seen != 0 {
                        disjoint = false;
                        break;
                    }
                    seen |= nz;
                }
                if disjoint { low | (!seen & mask(w)) } else { low }
            }
            _ => 0,
        };
        // High bits: above the largest value the term can take.
        let ub = self.ubound(t, depth + 1);
        (z | !mask((64 - ub.leading_zeros()) as u8)) & mask(w)
    }

    #[track_caller]
    pub fn xor(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        self.same_width("xor", w, b);
        if w == 64 && (self.word_pair(a) || self.word_pair(b)) {
            return self.by_words(a, b, Self::xor);
        }
        // A chain of exclusive ors is rebuilt from its operands in one order (by id, a pair
        // that occurs twice cancelled): xor is associative and commutative, so the value is
        // the same, and the chains two compilations associate differently (the three
        // rotations of a SHA-2 sigma, in halves) meet.
        if matches!(self.node(a), Node::Xor(..)) || matches!(self.node(b), Node::Xor(..)) {
            let mut leaves = Vec::new();
            self.xor_leaves(a, &mut leaves);
            self.xor_leaves(b, &mut leaves);
            if leaves.len() <= XOR_CHAIN {
                leaves.sort_unstable();
                let mut kept: Vec<T> = Vec::with_capacity(leaves.len());
                for t in leaves {
                    if kept.last() == Some(&t) {
                        kept.pop();
                    } else {
                        kept.push(t);
                    }
                }
                let Some((&first, rest)) = kept.split_first() else {
                    return self.konst(w, 0);
                };
                return rest.iter().fold(first, |acc, &t| self.xor_pair(acc, t));
            }
        }
        self.xor_pair(a, b)
    }

    /// The operands of a chain of exclusive ors (`t` itself if it is not one).
    fn xor_leaves(&self, t: T, out: &mut Vec<T>) {
        if out.len() > XOR_CHAIN {
            out.push(t);
            return;
        }
        match *self.node(t) {
            Node::Xor(x, y) => {
                self.xor_leaves(x, out);
                self.xor_leaves(y, out);
            }
            _ => out.push(t),
        }
    }

    /// [`Terms::xor`] of two operands, the chain rule aside.
    #[track_caller]
    fn xor_pair(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        let (a, b) = if self.as_const(a).is_some() { (b, a) } else { (a, b) };
        if a == b {
            return self.konst(w, 0);
        }
        if let Some(c) = self.as_const(b) {
            if let Some(x) = self.as_const(a) {
                return self.konst(w, x ^ c);
            }
            if c == 0 {
                return a;
            }
            if c == mask(w) {
                return self.not(a);
            }
            if c == 1 << (w - 1) {
                // Flipping the top bit is adding it.
                return self.add_const(a, c);
            }
            // A truth value extended and flipped is the negation extended (`r ^ 1` for `!b`).
            if c == 1
                && let Node::ZExt(x) = *self.node(a)
                && self.width(x) == 1
            {
                let n = self.not(x);
                return self.zext(n, w);
            }
            return self.intern(Node::Xor(a, b), w);
        }
        if self.is_complement(a, b) {
            return self.konst(w, mask(w));
        }
        // The two halves of a rotation have no bit in common: exclusive or is union.
        if let Some(r) = self.rotation(a, b) {
            return r;
        }
        if self.masked_by_complements(a, b) {
            return self.add(a, b);
        }
        if let Some(r) = self.xor_of_ands(a, b) {
            return r;
        }
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        self.intern(Node::Xor(a, b), w)
    }

    /// `a = p & q` and `b = r & s` with one of p, q the complement of one of r, s: no bit is
    /// set in both, so `a | b == a ^ b == a + b` (the SHA-2 choice function, written with
    /// either operator).
    /// A complement may be a `Not` node or, for arithmetic, the sum `-x - 1`.
    fn masked_by_complements(&mut self, a: T, b: T) -> bool {
        let (&Node::And(p, q), &Node::And(r, s)) = (self.node(a), self.node(b)) else {
            return false;
        };
        let w = self.width(a);
        for (x, y) in [(p, r), (p, s), (q, r), (q, s)] {
            if self.is_complement(x, y) {
                return true;
            }
            if matches!(self.node(x), Node::Sum(..)) || matches!(self.node(y), Node::Sum(..)) {
                let t = self.add(x, y);
                if self.as_const(t) == Some(mask(w)) {
                    return true;
                }
            }
        }
        false
    }

    /// Two bitwise identities on `a ^ b` with both operands conjunctions (the shapes of the
    /// SHA-2 majority function, which compilers rewrite):
    ///
    /// - factoring: (x & z) ^ (y & z) == (x ^ y) & z  (and distributes over xor, bit by bit);
    /// - majority: (v & w) ^ (u & (v ^ w)) is maj(u, v, w), symmetric in its three arguments
    ///   (where v == w it is v, otherwise it is u), so it is rebuilt with u the operand of
    ///   largest id.
    fn xor_of_ands(&mut self, a: T, b: T) -> Option<T> {
        let (&Node::And(x1, y1), &Node::And(x2, y2)) = (self.node(a), self.node(b)) else {
            return None;
        };
        for (p, q, r, s) in [(x1, y1, x2, y2), (x1, y1, y2, x2), (y1, x1, x2, y2), (y1, x1, y2, x2)] {
            if p == r {
                let x = self.xor(q, s);
                return Some(self.and(x, p));
            }
        }
        for ((v, w), (m1, m2)) in [((x1, y1), (x2, y2)), ((x2, y2), (x1, y1))] {
            for (u, x) in [(m1, m2), (m2, m1)] {
                let Node::Xor(xv, xw) = *self.node(x) else { continue };
                if !((xv == v && xw == w) || (xv == w && xw == v)) {
                    continue;
                }
                let mut s = [u, v, w];
                s.sort_unstable();
                if s[2] == u {
                    return None;
                }
                let vw = self.and(s[0], s[1]);
                let x = self.xor(s[0], s[1]);
                let ux = self.and(s[2], x);
                return Some(self.xor(vw, ux));
            }
        }
        None
    }

    fn is_complement(&self, a: T, b: T) -> bool {
        matches!(self.node(a), Node::Not(x) if *x == b) || matches!(self.node(b), Node::Not(x) if *x == a)
    }

    #[track_caller]
    pub fn implies(&mut self, a: T, b: T) -> T {
        let na = self.not(a);
        self.or(na, b)
    }

    // ----- shifts ---------------------------------------------------------

    #[track_caller]
    pub fn shl(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        if let Some(c) = self.as_const(b) {
            if c >= w as u64 {
                return self.konst(w, 0);
            }
            return self.scale(a, 1u64 << c);
        }
        if self.as_const(a) == Some(0) {
            return a;
        }
        self.intern(Node::Shl(a, b), w)
    }

    #[track_caller]
    pub fn lshr(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        if let Some(c) = self.as_const(b) {
            if c >= w as u64 {
                return self.konst(w, 0);
            }
            return self.lshr_c(a, c as u32);
        }
        if self.as_const(a) == Some(0) {
            return a;
        }
        self.intern(Node::LShr(a, b), w)
    }

    #[track_caller]
    pub fn ashr(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        if let Some(c) = self.as_const(b) {
            let c = c.min(w as u64 - 1) as u8;
            if c == 0 {
                return a;
            }
            let hi = self.extract(a, c, w - c);
            return self.sext(hi, w);
        }
        if self.as_const(a) == Some(0) {
            return a;
        }
        self.intern(Node::AShr(a, b), w)
    }

    // The constant-amount shifts take the amount as a number, not as a term of the operand's
    // width: an amount that does not fit in that width must not wrap around.

    pub fn shl_c(&mut self, a: T, c: u32) -> T {
        let w = self.width(a);
        if c >= w as u32 {
            return self.konst(w, 0);
        }
        self.scale(a, 1u64 << c)
    }

    pub fn lshr_c(&mut self, a: T, c: u32) -> T {
        let w = self.width(a);
        if c >= w as u32 {
            return self.konst(w, 0);
        }
        if c == 0 {
            return a;
        }
        let hi = self.extract(a, c as u8, w - c as u8);
        let r = self.zext(hi, w);
        self.shifted.entry(r).or_insert((a, c as u8));
        r
    }

    pub fn ashr_c(&mut self, a: T, c: u32) -> T {
        let w = self.width(a);
        let c = c.min(w as u32 - 1) as u8;
        if c == 0 {
            return a;
        }
        // A value whose sign bit must be zero shifts right the same way
        // arithmetically and logically (e.g. a sum of narrow indices).
        if w <= 64 && self.ubound(a, 0) <= mask(w - 1) {
            return self.lshr_c(a, c as u32);
        }
        let hi = self.extract(a, c, w - c);
        self.sext(hi, w)
    }

    pub fn clz(&mut self, a: T) -> T {
        let w = self.width(a);
        if let Some(c) = self.as_const(a) {
            let n = if c == 0 {
                w as u64
            } else {
                (c.leading_zeros() - (64 - w as u32)) as u64
            };
            return self.konst(w, n);
        }
        self.intern(Node::Clz(a), w)
    }

    /// Number of trailing zero bits, as `w - 1 - clz(lowest set bit)`; `w`-bit result.
    /// For a zero operand this evaluates to `w - 1 - w` (all ones), callers exclude it.
    pub fn ctz(&mut self, a: T) -> T {
        let w = self.width(a);
        let n = self.neg(a);
        let low = self.and(a, n);
        let c = self.clz(low);
        let k = self.konst(w, w as u64 - 1);
        self.sub(k, c)
    }

    /// Number of set bits, as the sum of the individual bits.
    pub fn popcount(&mut self, a: T) -> T {
        let w = self.width(a);
        let terms = (0..w)
            .map(|i| {
                let b = self.extract(a, i, 1);
                (self.zext(b, w), 1)
            })
            .collect();
        self.mk_sum(w, terms, 0)
    }

    /// Parity of the set bits, as one bit: the halves of the value are folded onto each
    /// other by exclusive or down to one bit, which is also how compilers compute it.
    pub fn parity(&mut self, a: T) -> T {
        let mut x = a;
        let mut half = self.width(a).next_power_of_two() / 2;
        while half >= 1 {
            if half < self.width(x) {
                let hi = self.lshr_c(x, half as u32);
                x = self.xor(x, hi);
            }
            half /= 2;
        }
        self.extract(x, 0, 1)
    }

    /// Byte reversal (the width must be a multiple of 8).
    pub fn bswap(&mut self, a: T) -> T {
        let n = self.width(a) / 8;
        let mut acc = self.extract(a, 0, 8);
        for i in 1..n {
            let b = self.extract(a, i * 8, 8);
            acc = self.concat(acc, b);
        }
        acc
    }

    /// Intern a floating-point application as is; use the constructors in [`crate::fp`].
    pub fn fp_node(&mut self, op: crate::fp::FpOp, a: T, b: T, w: u8) -> T {
        self.intern(Node::Fp(op, a, b), w)
    }

    /// Intern a fused multiply-add as is; use [`crate::fp::fma`].
    pub fn fma_node(&mut self, a: T, b: T, c: T, w: u8) -> T {
        self.intern(Node::Fma(a, b, c), w)
    }

    // ----- width changes ----------------------------------------------------

    #[track_caller]
    pub fn extract(&mut self, a: T, lo: u8, w: u8) -> T {
        let wa = self.width(a);
        // (Checked in release builds too: an ill-formed term would otherwise only fail far
        // from its cause, in the bit-blaster.)
        assert!(
            w >= 1 && lo as u32 + w as u32 <= wa as u32,
            "ill-formed term: bits {lo}..{} taken from a {wa}-bit value",
            lo as u32 + w as u32
        );
        if lo == 0 && w == wa {
            return a;
        }
        if matches!(self.node(a), Node::Const(_) | Node::Sym(_) | Node::Load(..)) {
            return self.extract_node(a, lo, w);
        }
        // (Every result is equal to the bits taken, whatever the store held when it was
        // made: reusing it is exact, and the order of the calls, hence the result, is the
        // same on every run.)
        if let Some(&r) = self.extracts.get(&(a, lo, w)) {
            return r;
        }
        let r = self.extract_node(a, lo, w);
        self.extracts.insert((a, lo, w), r);
        r
    }

    /// Bits `[lo, lo + w)` of a 64-bit sum, through its 32-bit words (other than the low
    /// word's bits from 0 and the fields from bit 32, which the rules of `extract_node`
    /// take): a field of the low word is that of the sum truncated to 32 bits (it depends
    /// only on the summands' low words), a field above bit 32 is that of the high word, and a
    /// field across bit 32 is the concatenation of its two pieces, kept as such so that a
    /// later field of it, or the double word it is part of, splits along the same boundary.
    /// Exact.  This is the form a machine that holds the sum in two registers gives the same
    /// bits in.
    fn extract_of_words(&mut self, a: T, lo: u8, w: u8) -> T {
        if lo as u32 + w as u32 <= 32 {
            let low = self.extract(a, 0, 32);
            // (Where the low word is kept as a field of the sum, see `extract_node`, so is
            // this one.)
            if *self.node(low) == Node::Extract(a, 0) {
                return self.intern(Node::Extract(a, lo), w);
            }
            return self.extract(low, lo, w);
        }
        if lo > 32 {
            let word = self.extract(a, 32, 32);
            // (Where the high word is no simpler than the field, the field is kept.)
            if *self.node(word) == Node::Extract(a, 32) {
                return self.intern(Node::Extract(a, lo), w);
            }
            return self.extract(word, lo - 32, w);
        }
        let hi = self.extract(a, 32, lo + w - 32);
        let low = self.extract(a, lo, 32 - lo);
        if let Some(c) = self.as_const(hi)
            && let Some(l) = self.as_const(low)
        {
            return self.konst(w, (c << (32 - lo)) | l);
        }
        self.intern(Node::Concat(hi, low), w)
    }

    /// [`Terms::extract`] of a term `a` of more than `w` bits, without the memo.
    fn extract_node(&mut self, a: T, lo: u8, w: u8) -> T {
        let wa = self.width(a);
        if let Some(r) = self.magic_extract(a, lo, w) {
            return r;
        }
        // Extracting just above a mask's low zeros leaves a field
        // with zeros above it, even for a very deep operand.
        if lo > 0
            && let Node::And(x, y) = *self.node(a)
            && let Some(c) = self.as_const(y)
        {
            let k = (c >> lo).trailing_ones() as u8;
            if k > 0 && k < w && (c >> lo) == mask(k) {
                let field = self.extract(x, lo, k);
                return self.zext(field, w);
            }
        }
        // A field of a very deep bitwise term, or the low bits of a very deep sum, is kept as
        // the field: pushing it into the operands would build a copy of the whole DAG at that
        // width (once per width: the state of a hash after many rounds, at each rotation's
        // width), which both sides would then build the same way anyway.  (Not a sum whose
        // every operand is an extension of a term no wider than the field: pushing the field
        // in copies nothing, it takes the extensions off, and it must, for a sum the machine
        // makes one bit wider to get its carry (`adds`) to meet the source's sum at its own
        // width.)
        if self.height(a) > EXTRACT_PUSH_HEIGHT
            && match self.node(a) {
                Node::And(..) | Node::Or(..) | Node::Xor(..) | Node::Not(_) => true,
                Node::Sum(ts, _) => {
                    lo == 0
                        && !ts
                            .iter()
                            .all(|&(t, _)| matches!(*self.node(t), Node::ZExt(x) | Node::SExt(x) if self.width(x) <= w))
                }
                _ => false,
            }
        {
            return self.intern(Node::Extract(a, lo), w);
        }
        if wa == 64 && !(lo == 0 && w <= 32) && lo != 32 && matches!(self.node(a), Node::Sum(..)) {
            return self.extract_of_words(a, lo, w);
        }
        // The high word of the complement of a sum, `2^32 - 1 - P` (what is left of `~e`
        // once the high words of e are taken out):  2^32 - 1 - P == ~P + 2^32 (mod 2^64), and
        // adding 2^32 adds one to the high word of ~P, so the high word is
        // ~P[32..] + 1 == -P[32..]  (mod 2^32), for every P.  (The machine complements the
        // high word of P, which is P[32..], the same way.)
        if wa == 64
            && lo == 32
            && w == 32
            && let Node::Sum(ts, 0xffff_ffff) = self.node(a).clone()
            && ts.iter().all(|&(_, c)| c >> 63 == 1)
        {
            let p: Vec<(T, u64)> = ts.iter().map(|&(t, c)| (t, c.wrapping_neg())).collect();
            let p = self.mk_sum(64, p, 0);
            let h = self.extract(p, 32, 32);
            return self.neg(h);
        }
        match self.node(a).clone() {
            Node::Const(v) => self.konst(w, v >> lo),
            Node::Extract(x, lo2) => self.extract(x, lo + lo2, w),
            Node::ZExt(x) => {
                let wx = self.width(x);
                if lo + w <= wx {
                    self.extract(x, lo, w)
                } else if lo >= wx {
                    self.konst(w, 0)
                } else {
                    let p = self.extract(x, lo, wx - lo);
                    self.zext(p, w)
                }
            }
            Node::SExt(x) => {
                let wx = self.width(x);
                if lo + w <= wx {
                    self.extract(x, lo, w)
                } else if lo >= wx {
                    let s = self.extract(x, wx - 1, 1);
                    self.sext(s, w)
                } else {
                    let p = self.extract(x, lo, wx - lo);
                    self.sext(p, w)
                }
            }
            Node::Concat(hi, low) => {
                let wl = self.width(low);
                if lo + w <= wl {
                    self.extract(low, lo, w)
                } else if lo >= wl {
                    self.extract(hi, lo - wl, w)
                } else {
                    let l = self.extract(low, lo, wl - lo);
                    let h = self.extract(hi, 0, w - (wl - lo));
                    self.concat(h, l)
                }
            }
            Node::Load(m, addr) if lo.is_multiple_of(8) && w.is_multiple_of(8) => {
                let a2 = self.add_const(addr, (lo / 8) as u64);
                self.load(m, a2, w / 8)
            }
            // A field of an 8-byte load: through its 32-bit words, which are loads of their
            // own (little-endian: the word at addr + 4 is bits [32, 64)), as a machine with
            // 32-bit registers reads it.
            Node::Load(m, addr) if wa == 64 => {
                let a4 = self.add_const(addr, 4);
                if lo >= 32 {
                    let hw = self.load(m, a4, 4);
                    self.extract(hw, lo - 32, w)
                } else if lo + w <= 32 {
                    let lw = self.load(m, addr, 4);
                    self.extract(lw, lo, w)
                } else {
                    let (hw, lw) = (self.load(m, a4, 4), self.load(m, addr, 4));
                    let h = self.extract(hw, 0, lo + w - 32);
                    let l = self.extract(lw, lo, 32 - lo);
                    self.concat(h, l)
                }
            }
            Node::And(x, y) => {
                let (x, y) = (self.extract(x, lo, w), self.extract(y, lo, w));
                self.and(x, y)
            }
            Node::Or(x, y) => {
                let (x, y) = (self.extract(x, lo, w), self.extract(y, lo, w));
                self.or(x, y)
            }
            Node::Xor(x, y) => {
                let (x, y) = (self.extract(x, lo, w), self.extract(y, lo, w));
                self.xor(x, y)
            }
            Node::Not(x) => {
                let x = self.extract(x, lo, w);
                self.not(x)
            }
            Node::Ite(c, x, y) => {
                let (x, y) = (self.extract(x, lo, w), self.extract(y, lo, w));
                self.ite(c, x, y)
            }
            // clz(x) reaches the width (a power of two) only for x == 0: that bit is the zero test.
            Node::Clz(x) if wa.is_power_of_two() && lo as u32 == wa.trailing_zeros() => {
                let z = self.konst(wa, 0);
                let e = self.eq(x, z);
                self.zext(e, w)
            }
            // A shifted term: (2^j * t mod 2^wa)[lo..lo+w] == t[lo-j..lo-j+w] for j <= lo, since
            // bit i of the product is bit i - j of t for every j <= i < wa.
            Node::Sum(ts, 0) if ts.len() == 1 && ts[0].1.is_power_of_two() && ts[0].1.trailing_zeros() <= lo as u32 => {
                let j = ts[0].1.trailing_zeros() as u8;
                self.extract(ts[0].0, lo - j, w)
            }
            Node::Sum(ts, k) if lo == 0 => {
                let ts = ts.iter().map(|&(t, c)| (self.extract(t, 0, w), c)).collect();
                self.mk_sum(w, ts, k)
            }
            // Terms that are multiples of 2^lo contribute their quotient and nothing else:
            //   (2^lo * A + B)[lo..] == A + B[lo..]
            Node::Sum(ts, k) if ts.iter().any(|&(_, c)| c & mask(lo) == 0) => {
                let low: Vec<(T, u64)> = ts.iter().copied().filter(|&(_, c)| c & mask(lo) != 0).collect();
                let mut out: Vec<(T, u64)> = ts
                    .iter()
                    .filter(|&&(_, c)| c & mask(lo) == 0)
                    .map(|&(t, c)| (self.extract(t, 0, w), c >> lo))
                    .collect();
                let b = self.mk_sum(wa, low, k & mask(lo));
                if self.as_const(b) != Some(0) {
                    out.push((self.extract(b, lo, w), 1));
                }
                self.mk_sum(w, out, k >> lo)
            }
            Node::Mul(x, y) if lo == 0 => {
                let (x, y) = (self.extract(x, 0, w), self.extract(y, 0, w));
                self.mul(x, y)
            }
            // Bits below the top of a product depend only on the operands truncated there.
            Node::Mul(x, y) if lo as u32 + (w as u32) < wa as u32 => {
                let n = lo + w;
                let (x, y) = (self.extract(x, 0, n), self.extract(y, 0, n));
                let p = self.mul(x, y);
                self.extract(p, lo, w)
            }
            _ => self.intern(Node::Extract(a, lo), w),
        }
    }

    #[track_caller]
    pub fn trunc(&mut self, a: T, w: u8) -> T {
        self.extract(a, 0, w)
    }

    #[track_caller]
    pub fn zext(&mut self, a: T, w: u8) -> T {
        let wa = self.width(a);
        assert!(w >= wa, "ill-formed term: a {wa}-bit value extended to {w} bits");
        if w == wa {
            return a;
        }
        match self.node(a).clone() {
            Node::Const(v) => self.konst(w, v),
            Node::ZExt(x) => self.zext(x, w),
            // The truncation dropped only bits known to be zero.
            Node::Extract(x, 0) if self.ubound(x, 0) <= mask(wa) => self.resize(x, w, false),
            // A remainder y - d * (y / d) lies in [0, d) and so is computed without wrapping
            // at any width: extend its operands instead.
            Node::Sum(ts, 0) if ts.len() == 2 => {
                for (i, j) in [(0, 1), (1, 0)] {
                    let ((y, cy), (q, cq)) = (ts[i], ts[j]);
                    let d = cq.wrapping_neg() & mask(wa);
                    if cy != 1 || d < 2 {
                        continue;
                    }
                    let dk = self.konst(wa, d);
                    if self.udiv(y, dk) == q {
                        let (zy, zq) = (self.zext(y, w), self.zext(q, w));
                        return self.mk_sum(w, vec![(zy, 1), (zq, d.wrapping_neg())], 0);
                    }
                }
                // Two summands with no bit in common (the SHA-2 choice function, which the
                // normaliser writes as a sum) add without a carry, so the sum does not wrap:
                // extend them instead.
                let (x, y) = (ts[0], ts[1]);
                if x.1 == 1
                    && y.1 == 1
                    && ((self.known_zero(x.0, 0) | self.known_zero(y.0, 0)) & mask(wa) == mask(wa)
                        || self.masked_by_complements(x.0, y.0))
                {
                    let (zx, zy) = (self.zext(x.0, w), self.zext(y.0, w));
                    return self.mk_sum(w, vec![(zx, 1), (zy, 1)], 0);
                }
                self.intern(Node::ZExt(a), w)
            }
            _ => self.intern(Node::ZExt(a), w),
        }
    }

    #[track_caller]
    pub fn sext(&mut self, a: T, w: u8) -> T {
        let wa = self.width(a);
        assert!(w >= wa, "ill-formed term: a {wa}-bit value extended to {w} bits");
        if w == wa {
            return a;
        }
        match self.node(a).clone() {
            Node::Const(v) => self.konst(w, sext64(v, wa) as u64),
            Node::ZExt(x) => self.zext(x, w),
            Node::SExt(x) => self.sext(x, w),
            // The truncation dropped only copies of the sign bit.
            Node::Extract(x, 0) if self.sfits(x, wa) => self.resize(x, w, true),
            // A sum that cannot overflow as a signed number: extend term by term.
            Node::Sum(ts, k) if w <= 64 && self.sum_sfits(&ts, k, wa) => {
                let ts = ts
                    .iter()
                    .map(|&(t, c)| (self.sext(t, w), sext64(c, wa) as u64))
                    .collect();
                self.mk_sum(w, ts, sext64(k, wa) as u64)
            }
            _ => self.intern(Node::SExt(a), w),
        }
    }

    /// Is `k + sum(c_i * t_i)`, with coefficients and terms read as signed `w`-bit numbers,
    /// always within the signed `w`-bit range?
    fn sum_sfits(&self, ts: &[(T, u64)], k: u64, w: u8) -> bool {
        let k = sext64(k, w) as i128;
        let (mut lo, mut hi) = (k, k);
        for &(x, c) in ts {
            let c = sext64(c, w) as i128;
            let (a, b) = self.srange(x, 0);
            let (p, q) = (c * a as i128, c * b as i128);
            // Saturating: a sum that leaves i128 certainly does not fit.
            lo = lo.saturating_add(p.min(q));
            hi = hi.saturating_add(p.max(q));
        }
        w < 64 && lo >= -(1i128 << (w - 1)) && hi < (1i128 << (w - 1))
    }

    /// Resize: truncate, or extend according to `signed`.
    #[track_caller]
    pub fn resize(&mut self, a: T, w: u8, signed: bool) -> T {
        let wa = self.width(a);
        if w <= wa {
            self.trunc(a, w)
        } else if signed {
            self.sext(a, w)
        } else {
            self.zext(a, w)
        }
    }

    #[track_caller]
    pub fn concat(&mut self, hi: T, lo: T) -> T {
        let (wh, wl) = (self.width(hi), self.width(lo));
        let w = wh + wl;
        if let Some(h) = self.as_const(hi) {
            if let Some(l) = self.as_const(lo) {
                return self.konst(w, (h << wl) | l);
            }
            if h == 0 {
                return self.zext(lo, w);
            }
        }
        // `x[w-1:k] :: 0` is `x & ~(2^k - 1)`: rounded down as in `scale`.
        if self.as_const(lo) == Some(0)
            && let Node::Extract(x, k) = *self.node(hi)
            && k == wl
            && self.width(x) == w
            && let Some(r) = self.round_down(x, mask(k))
        {
            return r;
        }
        match (self.node(hi).clone(), self.node(lo).clone()) {
            (Node::Extract(x, l1), Node::Extract(y, l0)) if x == y && l1 == l0 + wl => {
                return self.extract(x, l0, w);
            }
            (Node::Extract(x, l1), _) if l1 >= wl && w <= 64 && self.extract(x, l1 - wl, wl) == lo => {
                return self.extract(x, l1 - wl, w);
            }
            // A signed argument widened into a pair of registers: ASR by
            // the low word's width minus one fills the high word with
            // copies of its sign bit. Join them as a sign extension.
            (Node::SExt(bit), _)
                if w <= 64
                    && self.width(bit) == 1
                    && matches!(*self.node(bit), Node::Extract(x, off) if x == lo && off == wl - 1) =>
            {
                return self.sext(lo, w);
            }
            // zext(X[l1..l1+n]) :: X[l1-wl..l1]  ==  zext(X[l1-wl..l1+n]): the same bits, in
            // the same places, the zeros above them included.
            (Node::ZExt(e), _) if w <= 64 => {
                if let Node::Extract(x, l1) = *self.node(e) {
                    let n = self.width(e);
                    if l1 >= wl && self.extract(x, l1 - wl, wl) == lo {
                        let m = self.extract(x, l1 - wl, wl + n);
                        return self.zext(m, w);
                    }
                }
            }
            (Node::Load(m1, a1), Node::Load(m0, a0))
                if m1 == m0
                    && w <= 64
                    && self.width(a1) == self.width(a0)
                    && self.const_diff(a1, a0) == Some((wl / 8) as u64) =>
            {
                return self.load(m0, a0, w / 8);
            }
            _ => {}
        }
        // A 64-bit value made of pieces that are not its 32-bit words (a rotation of a
        // double word) is made of its words, as a machine that holds it in two registers
        // builds it: (h :: l) == (h :: l)[32..] :: (h :: l)[..32], each word taken from the
        // pieces it spans.
        if w == 64 && wl != 32 {
            let (hw, lw) = if wl < 32 {
                let top = self.extract(hi, 32 - wl, 32);
                let bottom = self.extract(hi, 0, 32 - wl);
                (top, self.concat(bottom, lo))
            } else {
                let top = self.extract(lo, 32, wl - 32);
                (self.concat(hi, top), self.extract(lo, 0, 32))
            };
            return self.concat(hw, lw);
        }
        // Words that are sums of parts with no bit in common (the SHA-2 choice function in
        // halves): the double word is the sum of the parts' words, as `split_words` keeps a
        // 64-bit sum of the same parts.  Exact: hi :: lo == 2^32 * zext(hi) + zext(lo), and
        // `zext` extends such a sum part by part (see there).  (Only where the low word comes
        // apart: a single low word with high words above it is the concatenation, see
        // `mk_sum`.)
        // Two complemented words (each `-X - 1` of a sum X with no negative term): the
        // complement of the double word, ~(h :: l) == ~h :: ~l, kept as `-(X_h :: X_l) - 1`,
        // as the source's `~` of a 64-bit sum is.
        if w == 64 && wl == 32 {
            let complemented = |s: &Self, t: T| match s.node(t) {
                Node::Sum(ts, 0xffff_ffff) => ts.iter().all(|&(_, c)| c >> 31 == 1),
                _ => false,
            };
            if complemented(self, hi) && complemented(self, lo) {
                let (h, l) = (self.not(hi), self.not(lo));
                let c = self.concat(h, l);
                return self.mk_sum(64, vec![(c, u64::MAX)], u64::MAX);
            }
        }
        if w == 64 && wl == 32 {
            let zl = self.zext(lo, 64);
            if !matches!(self.node(zl), Node::ZExt(_) | Node::Const(_)) {
                let zh = self.zext(hi, 64);
                return self.mk_sum(64, vec![(zh, 1 << 32), (zl, 1)], 0);
            }
        }
        if w <= 64
            && let Some(r) = self.concat_carry(hi, lo)
        {
            return r;
        }
        // A wide value assembled from its low part and a high part with corrections:
        //   (P[o+wl..] + R) :: P[o..o+wl]  ==  P[o..] + 2^wl * R
        if w <= 64
            && let Node::Sum(ts, k) = self.node(hi).clone()
        {
            for (i, &(t, c)) in ts.iter().enumerate() {
                let Node::Extract(p, off) = *self.node(t) else { continue };
                if c != 1 || off < wl || self.extract(p, off - wl, wl) != lo {
                    continue;
                }
                let mut out = vec![(self.extract(p, off - wl, w), 1)];
                for (j, &(u, cu)) in ts.iter().enumerate() {
                    if j != i {
                        out.push((self.zext(u, w), cu << wl));
                    }
                }
                return self.mk_sum(w, out, k << wl);
            }
        }
        self.intern(Node::Concat(hi, lo), w)
    }

    /// A double-word addition done in halves (`adds` / `adc`): with `S` a sum of `wl+1` bits
    /// of zero-extended operands of at most `wl` bits that cannot wrap,
    ///
    ///   (R + zext(S[wl])) :: S[0..wl]  ==  2^wl * zext(R) + sum(c_i * zext(u_i)) + k   (mod 2^w)
    ///   where S = sum(c_i * zext(u_i)) + k
    ///
    /// Proof: S has no wrap-around, so as integers 2^wl * S[wl] + S[0..wl] == S, and
    /// (hi :: lo) == 2^wl * hi + lo with 2^wl * (R mod 2^wh) == 2^wl * R (mod 2^w).
    fn concat_carry(&mut self, hi: T, lo: T) -> Option<T> {
        let (wh, wl) = (self.width(hi), self.width(lo));
        let w = wh + wl;
        let (hts, hk) = self.linear(hi);
        for (i, &(t, c)) in hts.iter().enumerate() {
            if c != 1 {
                continue;
            }
            let bit = match *self.node(t) {
                Node::ZExt(b) => b,
                _ => t,
            };
            let Node::Extract(s, pos) = *self.node(bit) else {
                continue;
            };
            if self.width(bit) != 1 || pos != wl || self.width(s) != wl + 1 {
                continue;
            }
            let Node::Sum(sts, sk) = self.node(s).clone() else {
                continue;
            };
            let mut total = sk as u128;
            let mut out = Vec::with_capacity(sts.len() + hts.len());
            for &(u, cu) in sts.iter() {
                let Node::ZExt(v) = *self.node(u) else { return None };
                total += cu as u128 * self.ubound(v, 0) as u128;
                out.push((self.zext(v, w), cu));
            }
            if total > mask(wl + 1) as u128 || self.extract(s, 0, wl) != lo {
                continue;
            }
            for (j, &(u, cu)) in hts.iter().enumerate() {
                if j != i {
                    out.push((self.zext(u, w), cu << wl));
                }
            }
            let r = self.mk_sum(w, out, sk.wrapping_add(hk << wl));
            // Only when that settles the carries: a sum still holding the carry of another
            // half-word addition (a chain of them) is left as the concatenation, which the
            // prover compares adder for adder.
            let (rts, _) = self.linear(r);
            if rts.iter().any(|&(u, _)| self.is_carry_bit(u)) {
                return None;
            }
            return Some(r);
        }
        None
    }

    /// `t` is (an extension of) the top bit of a sum: the carry out of an addition.
    fn is_carry_bit(&self, t: T) -> bool {
        let b = match *self.node(t) {
            Node::ZExt(b) => b,
            _ => t,
        };
        matches!(*self.node(b), Node::Extract(s, lo) if self.width(b) == 1
            && lo as u32 + 1 == self.width(s) as u32
            && matches!(self.node(s), Node::Sum(..)))
    }

    /// Little-endian load of `size` bytes from memory snapshot `mem`.
    pub fn load(&mut self, mem: u32, addr: T, size: u8) -> T {
        self.intern(Node::Load(mem, addr), size * 8)
    }

    // ----- predicates -------------------------------------------------------

    #[track_caller]
    /// Are `a` and `b` exclusive-ors of the same terms, grouped and ordered differently (a sum
    /// of bytes that the compiler spread over several accumulators)?  Exclusive or is
    /// associative and commutative, `x ^ x == 0`, and a zero extension of an exclusive or is
    /// the exclusive or of the extensions (the high bits are zero on both sides), so two terms
    /// with the same leaves an odd number of times each, extended to the same width, and the
    /// same constant part are equal for every value of the leaves.  The SAT solver can take
    /// exponentially long over such chains (parity), whatever it has learned before.  Only an
    /// answer `true` is drawn from it; anything else is left to the other rules and the solver.
    fn same_xor_sum(&mut self, a: T, b: T) -> bool {
        let is_xor = |tm: &Terms, t: T| match *tm.node(t) {
            Node::Xor(..) => true,
            Node::ZExt(x) => matches!(tm.node(x), Node::Xor(..)),
            _ => false,
        };
        if !is_xor(self, a) || !is_xor(self, b) {
            return false;
        }
        let w = self.width(a);
        let mut sides = [(BTreeMap::new(), 0u64), (BTreeMap::new(), 0u64)];
        for (t, side) in [a, b].into_iter().zip(sides.iter_mut()) {
            // (leaves visited: a shared subterm is walked again each time, so bounded)
            let mut budget = 512usize;
            let mut stack = vec![t];
            while let Some(x) = stack.pop() {
                if budget == 0 {
                    return false;
                }
                budget -= 1;
                match *self.node(x) {
                    Node::Xor(p, q) => stack.extend([p, q]),
                    Node::ZExt(y) if matches!(self.node(y), Node::Xor(..)) => {
                        let Node::Xor(p, q) = *self.node(y) else { unreachable!() };
                        let (p, q) = (self.zext(p, w), self.zext(q, w));
                        stack.extend([p, q]);
                    }
                    Node::Const(c) => side.1 ^= c,
                    _ => {
                        let leaf = self.zext(x, w);
                        // (a leaf that `zext` folded to a constant counts as one)
                        if let Some(c) = self.as_const(leaf) {
                            side.1 ^= c;
                        } else {
                            *side.0.entry(leaf).or_insert(false) ^= true;
                        }
                    }
                }
            }
            side.0.retain(|_, odd| *odd);
        }
        let [(la, ka), (lb, kb)] = sides;
        la == lb && ka & mask(w) == kb & mask(w)
    }

    pub fn eq(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        self.same_width("eq", w, b);
        if a == b {
            return self.tru();
        }
        if w == 1 {
            if let Some(c) = self.as_const(b) {
                return if c == 1 { a } else { self.not(a) };
            }
            if let Some(c) = self.as_const(a) {
                return if c == 1 { b } else { self.not(b) };
            }
            if self.is_complement(a, b) {
                return self.fals();
            }
            let (a, b) = if a <= b { (a, b) } else { (b, a) };
            return self.intern(Node::Eq(a, b), 1);
        }
        if self.same_xor_sum(a, b) {
            return self.tru();
        }
        // Canonical form: (non-constant linear part) == constant.
        let mut ts = self.sum_buf();
        let ka = self.linear_into(a, &mut ts);
        let from = ts.len();
        let kb = self.linear_into(b, &mut ts);
        for t in &mut ts[from..] {
            t.1 = t.1.wrapping_neg();
        }
        let d = self.mk_sum(w, ts, ka.wrapping_sub(kb));
        let mut ts = self.sum_buf();
        let mut k = self.linear_into(d, &mut ts);
        if ts.is_empty() {
            return self.boolean(k == 0);
        }
        if ts[0].1 >> (w - 1) & 1 == 1 {
            for t in ts.iter_mut() {
                t.1 = t.1.wrapping_neg();
            }
            k = k.wrapping_neg();
        }
        let lhs = self.mk_sum(w, ts.clone(), 0);
        let rv = k.wrapping_neg() & mask(w);
        if w == 64
            && !self.in_rem_test
            && let Some(t) = self.eq_quotient(&ts, rv)
        {
            return t;
        }
        if !self.rem_facts.is_empty() && !self.in_rem_test {
            // A test of a remainder (possibly negated by the canonical sign above).
            let mut found = self.remainder_eq(lhs, rv);
            if found.is_none() {
                let neg = self.mk_sum(w, ts.iter().map(|&(t, c)| (t, c.wrapping_neg())).collect(), 0);
                found = self.remainder_eq(neg, rv.wrapping_neg() & mask(w));
            }
            if let Some(((x, d, signed), r)) = found {
                // The test is built from comparisons, which must not be rewritten in turn.
                self.in_rem_test = true;
                let t = self.rem_test(x, d, signed, r);
                self.in_rem_test = false;
                if let Some(t) = t {
                    return t;
                }
            }
        }
        self.eq_const(lhs, rv)
    }

    /// `E == x / d` for a constant `d`, with `E` not itself a division: the quotient is the
    /// only value with `d * E <= x < d * E + d`, so check that instead,
    ///     E <= floor(MAX / d)  &&  d * E <= x  &&  x - d * E < d,
    /// which needs no division circuit and lets `d * E` cancel a multiplication by the inverse
    /// of `d` inside `E`.  `ts`, `rv` are the equation `sum(ts) == rv`.
    fn eq_quotient(&mut self, ts: &[(T, u64)], rv: u64) -> Option<T> {
        let w = 64u8;
        for (i, &(q, c)) in ts.iter().enumerate() {
            if c != 1 && c != u64::MAX {
                continue;
            }
            let (x, d) = match *self.node(q) {
                Node::UDiv(x, dv) => (x, self.as_const(dv)?),
                Node::ZExt(inner) => match *self.node(inner) {
                    Node::UDiv(y, dv) => (self.zext(y, w), self.as_const(dv)?),
                    _ => continue,
                },
                _ => continue,
            };
            if d < 3 || d.is_power_of_two() || ts.len() < 2 {
                continue;
            }
            // c*q + rest == rv  =>  q == (rv - rest) / c
            let sign = if c == 1 { u64::MAX } else { 1 };
            let rest: Vec<(T, u64)> = ts
                .iter()
                .enumerate()
                .filter(|(n, _)| *n != i)
                .map(|(_, &(t, ct))| (t, ct.wrapping_mul(sign)))
                .collect();
            if rest
                .iter()
                .any(|&(t, _)| matches!(self.node(t), Node::UDiv(..) | Node::SDiv(..)))
            {
                continue;
            }
            self.in_rem_test = true;
            let e = self.mk_sum(w, rest, rv.wrapping_mul(sign.wrapping_neg()));
            let limit = self.konst(w, u64::MAX / d);
            let fits = self.ule(e, limit);
            let de = self.scale(e, d);
            let below = self.ule(de, x);
            let diff = self.sub(x, de);
            let dk = self.konst(w, d);
            let close = self.ult(diff, dk);
            let t = self.and(fits, below);
            let t = self.and(t, close);
            self.in_rem_test = false;
            return Some(t);
        }
        None
    }

    fn eq_const(&mut self, lhs: T, rv: u64) -> T {
        let w = self.width(lhs);
        match self.node(lhs).clone() {
            Node::ZExt(x) => {
                let wx = self.width(x);
                if rv > mask(wx) {
                    return self.fals();
                }
                let k = self.konst(wx, rv);
                return self.eq(x, k);
            }
            Node::SExt(x) => {
                let wx = self.width(x);
                if sext64(rv & mask(wx), wx) as u64 & mask(w) != rv {
                    return self.fals();
                }
                let k = self.konst(wx, rv);
                return self.eq(x, k);
            }
            // The largest possible unsigned quotient occurs only for
            // MAX / 1. In particular 1 + (x - 1) / d cannot wrap to
            // zero when x is nonzero, for any d including zero.
            Node::UDiv(x, dv) if rv == mask(w) => {
                let max = self.konst(w, rv);
                let one = self.konst(w, 1);
                let at_max = self.eq(x, max);
                let by_one = self.eq(dv, one);
                return self.and(at_max, by_one);
            }
            // floor(x / d) == 0  <=>  x < d  (unsigned, d a non-zero constant).
            Node::UDiv(x, dv) if rv == 0 && self.as_const(dv).is_some_and(|d| d > 0) => {
                return self.ult(x, dv);
            }
            Node::Ite(c, x, y) => {
                if let (Some(x), Some(y)) = (self.as_const(x), self.as_const(y)) {
                    return match (x == rv, y == rv) {
                        (true, true) => self.tru(),
                        (true, false) => c,
                        (false, true) => self.not(c),
                        (false, false) => self.fals(),
                    };
                }
                // One side is a constant other than the one compared with: the other side
                // was chosen.
                // One side is the constant compared with: that side, or the other where it
                // is equal too.
                if self.as_const(x) == Some(rv) {
                    let k = self.konst(w, rv);
                    let e = self.eq(y, k);
                    return self.or(c, e);
                }
                if self.as_const(y) == Some(rv) {
                    let n = self.not(c);
                    let k = self.konst(w, rv);
                    let e = self.eq(x, k);
                    return self.or(n, e);
                }
                // An OR with a constant also excludes every value
                // missing a bit it forces on. In particular the negative
                // arm of a symbolic memcmp result can never equal zero.
                let excludes = |t| match *self.node(t) {
                    Node::Or(a, b) => [a, b].iter().any(|&v| self.as_const(v).is_some_and(|k| k & !rv != 0)),
                    _ => self.as_const(t).is_some_and(|k| k != rv),
                };
                if excludes(x) {
                    let n = self.not(c);
                    let k = self.konst(w, rv);
                    let e = self.eq(y, k);
                    return self.and(n, e);
                }
                if excludes(y) {
                    let k = self.konst(w, rv);
                    let e = self.eq(x, k);
                    return self.and(c, e);
                }
            }
            _ => {}
        }
        let r = self.konst(w, rv);
        self.intern(Node::Eq(lhs, r), 1)
    }

    #[track_caller]
    pub fn ne(&mut self, a: T, b: T) -> T {
        let e = self.eq(a, b);
        self.not(e)
    }

    #[track_caller]
    pub fn ult(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        self.same_width("ult", w, b);
        if a == b {
            return self.fals();
        }
        match (self.as_const(a), self.as_const(b)) {
            (Some(x), Some(y)) => return self.boolean(x < y),
            (_, Some(0)) => return self.fals(),
            (_, Some(1)) => {
                let z = self.konst(w, 0);
                return self.eq(a, z);
            }
            (Some(x), None) => {
                // c < x  <=>  !(x < c + 1)
                if x == mask(w) {
                    return self.fals();
                }
                let k = self.konst(w, x + 1);
                let r = self.ult(b, k);
                return self.not(r);
            }
            _ => {}
        }
        if let (&Node::ZExt(x), Some(c)) = (self.node(a), self.as_const(b)) {
            let wx = self.width(x);
            if c > mask(wx) {
                return self.tru();
            }
            let k = self.konst(wx, c);
            return self.ult(x, k);
        }
        if let (Node::Sum(ts, 0), Some(c)) = (self.node(a), self.as_const(b))
            && ts.len() == 2
            && self.remainder_bound(w, ts, 0).is_some_and(|hi| hi < c)
        {
            return self.tru();
        }
        // floor(x / d) < c  <=>  x < c * d  (unsigned, d >= 1, c >= 2 here); always true when
        // c * d exceeds every value of x.
        if let (&Node::UDiv(x, dv), Some(c)) = (self.node(a), self.as_const(b))
            && let Some(d) = self.as_const(dv)
            && d >= 1
        {
            let cd = c as u128 * d as u128;
            if cd > mask(w) as u128 {
                return self.tru();
            }
            let k = self.konst(w, cd as u64);
            return self.ult(x, k);
        }
        if let (&Node::ZExt(x), &Node::ZExt(y)) = (self.node(a), self.node(b))
            && self.width(x) == self.width(y)
        {
            return self.ult(x, y);
        }
        self.intern(Node::Ult(a, b), 1)
    }

    #[track_caller]
    pub fn slt(&mut self, a: T, b: T) -> T {
        let w = self.width(a);
        self.same_width("slt", w, b);
        if a == b {
            return self.fals();
        }
        let smax = mask(w) >> 1;
        let smin = smax + 1;
        // Decided by the ranges of the operands.
        if self.as_const(a).is_none() || self.as_const(b).is_none() {
            let ((al, ah), (bl, bh)) = (self.srange(a, 0), self.srange(b, 0));
            if ah < bl {
                return self.tru();
            }
            if al >= bh {
                return self.fals();
            }
        }
        match (self.as_const(a), self.as_const(b)) {
            (Some(x), Some(y)) => return self.boolean(sext64(x, w) < sext64(y, w)),
            (_, Some(y)) if y == smin => return self.fals(),
            // x <s 0 is the sign bit.
            (_, Some(0)) => return self.extract(a, w - 1, 1),
            (Some(x), None) => {
                if x == smax {
                    return self.fals();
                }
                let k = self.konst(w, x.wrapping_add(1));
                let r = self.slt(b, k);
                return self.not(r);
            }
            _ => {}
        }
        if let (&Node::SExt(x), &Node::SExt(y)) = (self.node(a), self.node(b))
            && self.width(x) == self.width(y)
        {
            return self.slt(x, y);
        }
        // One side known non-negative: the signed order is the unsigned one where the other
        // is non-negative too, and decided by its sign where it is not.
        //   a >= 0:  a <s b  ==  !b[w-1] && a <u b
        //   b >= 0:  a <s b  ==   a[w-1] || a <u b
        // (Among non-negative values the two orders agree; a negative value is above every
        // non-negative one as an unsigned number and below it as a signed one.)  A quotient
        // of a constant compared as a signed number by the source and as an unsigned one by
        // the binary then shares its comparison.
        if self.as_const(a).is_none() && self.as_const(b).is_none() {
            if self.srange(a, 0).0 >= 0 {
                let sb = self.extract(b, w - 1, 1);
                let nb = self.not(sb);
                let lt = self.ult(a, b);
                return self.and(nb, lt);
            }
            if self.srange(b, 0).0 >= 0 {
                let sa = self.extract(a, w - 1, 1);
                let lt = self.ult(a, b);
                return self.or(sa, lt);
            }
        }
        self.intern(Node::Slt(a, b), 1)
    }

    #[track_caller]
    pub fn ule(&mut self, a: T, b: T) -> T {
        let r = self.ult(b, a);
        self.not(r)
    }

    #[track_caller]
    pub fn sle(&mut self, a: T, b: T) -> T {
        let r = self.slt(b, a);
        self.not(r)
    }

    /// `t` with every choice on `cond` (an if-then-else whose condition is `cond` or its
    /// negation) replaced by the side taken when `cond` has the given value.
    pub fn resolve(&mut self, t: T, cond: T, value: bool, memo: &mut HashMap<T, T>) -> T {
        self.resolve_in(t, cond, value, memo)
    }

    /// [`Terms::resolve`] with a memo of any hasher.
    pub(crate) fn resolve_in<S: std::hash::BuildHasher>(
        &mut self,
        t: T,
        cond: T,
        value: bool,
        memo: &mut HashMap<T, T, S>,
    ) -> T {
        if t == cond {
            return self.boolean(value);
        }
        if let Some(&r) = memo.get(&t) {
            return r;
        }
        // (One level for each operation of the value that is inside another: see `stack`.)
        crate::stack::check(WALKING);
        let w = self.width(t);
        let node = self.node(t).clone();
        let mut go = |tm: &mut Terms, x: T| tm.resolve_in(x, cond, value, memo);
        let r = match node {
            Node::Const(_) | Node::Sym(_) | Node::Fp(..) | Node::Fma(..) => t,
            Node::Sum(ts, k) => {
                let new: Vec<(T, u64)> = ts.iter().map(|&(x, c)| (go(self, x), c)).collect();
                if new.iter().zip(ts.iter()).all(|(a, b)| a.0 == b.0) {
                    t
                } else {
                    self.mk_sum(w, new, k)
                }
            }
            Node::Ite(c, a, b) => {
                let c2 = go(self, c);
                match self.as_const(c2) {
                    Some(1) => go(self, a),
                    Some(_) => go(self, b),
                    None => {
                        let (a2, b2) = (go(self, a), go(self, b));
                        if (c2, a2, b2) == (c, a, b) {
                            t
                        } else {
                            self.ite(c2, a2, b2)
                        }
                    }
                }
            }
            Node::Not(a) => {
                let a2 = go(self, a);
                if a2 == a { t } else { self.not(a2) }
            }
            Node::Extract(a, lo) => {
                let a2 = go(self, a);
                if a2 == a { t } else { self.extract(a2, lo, w) }
            }
            Node::ZExt(a) => {
                let a2 = go(self, a);
                if a2 == a { t } else { self.zext(a2, w) }
            }
            Node::SExt(a) => {
                let a2 = go(self, a);
                if a2 == a { t } else { self.sext(a2, w) }
            }
            Node::Load(m, a) => {
                let a2 = go(self, a);
                if a2 == a { t } else { self.load(m, a2, w / 8) }
            }
            Node::Clz(a) => {
                let a2 = go(self, a);
                if a2 == a { t } else { self.clz(a2) }
            }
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
            | Node::Concat(a, b) => {
                let (a2, b2) = (go(self, a), go(self, b));
                if (a2, b2) == (a, b) {
                    t
                } else {
                    match node {
                        Node::Mul(..) => self.mul(a2, b2),
                        Node::UDiv(..) => self.udiv(a2, b2),
                        Node::SDiv(..) => self.sdiv(a2, b2),
                        Node::And(..) => self.and(a2, b2),
                        Node::Or(..) => self.or(a2, b2),
                        Node::Xor(..) => self.xor(a2, b2),
                        Node::Shl(..) => self.shl(a2, b2),
                        Node::LShr(..) => self.lshr(a2, b2),
                        Node::AShr(..) => self.ashr(a2, b2),
                        Node::Eq(..) => self.eq(a2, b2),
                        Node::Ult(..) => self.ult(a2, b2),
                        Node::Slt(..) => self.slt(a2, b2),
                        _ => self.concat(a2, b2),
                    }
                }
            }
        };
        memo.insert(t, r);
        r
    }

    #[track_caller]
    pub fn ite(&mut self, c: T, a: T, b: T) -> T {
        let w = self.width(a);
        self.same_width("ite", w, b);
        assert!(
            self.width(c) == 1,
            "ill-formed term: a condition of {} bits",
            self.width(c)
        );
        if let Some(v) = self.as_const(c) {
            return if v == 1 { a } else { b };
        }
        if a == b {
            return a;
        }
        if let Node::Not(nc) = *self.node(c) {
            return self.ite(nc, b, a);
        }
        // A branch that tests the condition again (or, in the then branch, the same term
        // against another constant) knows the outcome.
        let (a0, b0) = (a, b);
        let a = self.ite_under(c, a, true);
        let b = self.ite_under(c, b, false);
        if (a, b) != (a0, b0) {
            return self.ite(c, a, b);
        }
        // A test of a term against a constant whose value is that of the end of a chain of
        // tests of the same term against other constants: where it holds, none of the
        // chain's does, and the chain gives that value too.
        //   ite(c1, a, ite(c2, b, a)) == ite(c2, b, a)
        // (So that a choice comes out the same whatever order its cases were added in.)
        if let Node::Eq(l1, k1) = *self.node(c)
            && self.as_const(k1).is_some()
        {
            let mut t = b;
            for _ in 0..64 {
                match *self.node(t) {
                    Node::Ite(c2, _, r) => match *self.node(c2) {
                        Node::Eq(l2, k2) if l2 == l1 && k2 != k1 && self.as_const(k2).is_some() => t = r,
                        _ => break,
                    },
                    _ => break,
                }
            }
            if t == a && t != b {
                return b;
            }
        }
        // Tests of one term against different constants exclude each other, so a chain of them
        // (a read after stores to several fields, compiled in some order) may be put in order
        // of the constants: c1 && c2 never both hold, hence
        //   ite(c1, a, ite(c2, b, r)) == ite(c2, b, ite(c1, a, r)).
        // Only in a short chain (fewer than `SORTED_CHAIN` tests): below that, the chain is
        // left in the order its cases came in, which is the same choice, only not in the one
        // form.  (A case put in order rebuilds the chain above the place it goes to: cases
        // added one after the other in the opposite order, as a read after a loop of stores
        // to consecutive places makes them, went through the whole chain each, and the
        // terms grew as the square of its length: a read of `storage_init` in Trezor's
        // kernel, after a loop of thousands of stores, built more than 100 million terms
        // and took the machine's memory, issue #121.)
        if let Node::Ite(c2, b2, r2) = *self.node(b)
            && let (&Node::Eq(l1, k1), &Node::Eq(l2, k2)) = (self.node(c), self.node(c2))
            && l1 == l2
            && let (Some(k1), Some(k2)) = (self.as_const(k1), self.as_const(k2))
            && k2 < k1
            && self.chain_len(l1, b) < SORTED_CHAIN
        {
            let inner = self.ite(c, a, r2);
            return self.ite(c2, b2, inner);
        }
        if let (Some(x), Some(y)) = (self.as_const(a), self.as_const(b)) {
            if x == 1 && y == 0 {
                return self.zext(c, w);
            }
            if x == 0 && y == 1 {
                let n = self.not(c);
                return self.zext(n, w);
            }
        }
        // A choice between truth values is a connective.
        if w == 1 {
            match (self.as_const(a), self.as_const(b)) {
                (Some(1), _) => return self.or(c, b),
                (Some(_), _) => {
                    let n = self.not(c);
                    return self.and(n, b);
                }
                (_, Some(0)) => return self.and(c, a),
                (_, Some(_)) => {
                    let n = self.not(c);
                    return self.or(n, a);
                }
                _ => {}
            }
        }
        // A choice on the same condition inside a side is already made.
        if let Node::Ite(c2, x, _) = *self.node(a)
            && c2 == c
        {
            return self.ite(c, x, b);
        }
        if let Node::Ite(c2, _, y) = *self.node(b)
            && c2 == c
        {
            return self.ite(c, a, y);
        }
        self.intern(Node::Ite(c, a, b), w)
    }

    /// How many tests of `l` against constants `t` begins with (if-then-else nodes, each the
    /// else branch of the one before), counted up to `SORTED_CHAIN`.
    fn chain_len(&self, l: T, mut t: T) -> usize {
        let mut n = 0;
        while n < SORTED_CHAIN
            && let Node::Ite(c, _, r) = *self.node(t)
            && let Node::Eq(l2, k) = *self.node(c)
            && l2 == l
            && self.as_const(k).is_some()
        {
            n += 1;
            t = r;
        }
        n
    }

    /// `t` where `c` is known to be `holds`: if-then-else nodes at its top whose condition that
    /// decides are replaced by the branch taken.  Under `c`, `c` is true; under `!c`, `c` is
    /// false; under `L == k1`, `L == k2` is false for any other constant k2.
    fn ite_under(&self, c: T, mut t: T, holds: bool) -> T {
        while let Node::Ite(c2, x, y) = *self.node(t) {
            t = if c2 == c {
                if holds { x } else { y }
            } else if holds
                && let (Node::Eq(l1, k1), Node::Eq(l2, k2)) = (self.node(c), self.node(c2))
                && l1 == l2
                && let (Some(k1), Some(k2)) = (self.as_const(*k1), self.as_const(*k2))
                && k1 != k2
            {
                y
            } else {
                break;
            };
        }
        t
    }

    /// `t != 0` as a boolean.
    #[track_caller]
    pub fn nonzero(&mut self, t: T) -> T {
        let w = self.width(t);
        if w == 1 {
            return t;
        }
        let z = self.konst(w, 0);
        self.ne(t, z)
    }

    // ----- substitution -------------------------------------------------------

    /// `t` with every occurrence of a key of `map` replaced by its value (of the same width),
    /// rebuilt through the constructors so that what the replacement makes trivial folds
    /// away.  The result equals `t` wherever each key equals its value.  (Loads and
    /// floating-point operations are left as they are.)
    pub fn subst(&mut self, t: T, map: &HashMap<T, T>, memo: &mut HashMap<T, T>) -> T {
        self.subst_in(t, map, memo, false)
    }

    /// [`Terms::subst`] with maps of any hasher.
    pub(crate) fn subst_with<S1: std::hash::BuildHasher, S2: std::hash::BuildHasher>(
        &mut self,
        t: T,
        map: &HashMap<T, T, S1>,
        memo: &mut HashMap<T, T, S2>,
    ) -> T {
        self.subst_in(t, map, memo, false)
    }

    /// [`Terms::subst_deep`] with maps of any hasher.
    pub(crate) fn subst_deep_with<S1: std::hash::BuildHasher, S2: std::hash::BuildHasher>(
        &mut self,
        t: T,
        map: &HashMap<T, T, S1>,
        memo: &mut HashMap<T, T, S2>,
    ) -> T {
        self.subst_in(t, map, memo, true)
    }

    /// [`Terms::subst`] into the addresses of loads as well: a load at an address replaced
    /// by an equal one reads the same bytes of the same memory.
    pub fn subst_deep(&mut self, t: T, map: &HashMap<T, T>, memo: &mut HashMap<T, T>) -> T {
        self.subst_in(t, map, memo, true)
    }

    fn subst_in<S1: std::hash::BuildHasher, S2: std::hash::BuildHasher>(
        &mut self,
        t: T,
        map: &HashMap<T, T, S1>,
        memo: &mut HashMap<T, T, S2>,
        loads: bool,
    ) -> T {
        // (Buffers of an earlier walk, empty; a walk started inside this one finds none.)
        let (mut stack, mut kids) = std::mem::take(&mut self.subst_spare);
        stack.push((t, false));
        // (The operands of the node at hand, in a buffer of the whole walk; the node itself
        // is copied only where it is rebuilt.)
        while let Some((x, ready)) = stack.pop() {
            if memo.contains_key(&x) {
                continue;
            }
            if let Some(&v) = map.get(&x) {
                memo.insert(x, v);
                continue;
            }
            let w = self.width(x);
            kids.clear();
            match self.node(x) {
                Node::Load(_, a) if loads => kids.push(*a),
                Node::Const(_) | Node::Sym(_) | Node::Load(..) | Node::Fp(..) | Node::Fma(..) => {}
                Node::Sum(ts, _) => kids.extend(ts.iter().map(|p| p.0)),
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
                | Node::Concat(a, b) => kids.extend([*a, *b]),
                Node::Not(a) | Node::Extract(a, _) | Node::ZExt(a) | Node::SExt(a) | Node::Clz(a) => kids.push(*a),
                Node::Ite(c, a, b) => kids.extend([*c, *a, *b]),
            }
            if !ready && !kids.is_empty() {
                stack.push((x, true));
                stack.extend(kids.iter().filter(|k| !memo.contains_key(k)).map(|&k| (k, false)));
                continue;
            }
            if kids.iter().all(|k| memo[k] == *k) {
                memo.insert(x, x);
                continue;
            }
            let node = self.node(x).clone();
            let m = |k: &T| memo[k];
            let r = match &node {
                Node::Load(mem, a) if loads => self.load(*mem, m(a), w / 8),
                Node::Const(_) | Node::Sym(_) | Node::Load(..) | Node::Fp(..) | Node::Fma(..) => x,
                Node::Sum(ts, k) => {
                    let mut acc = self.konst(w, *k);
                    for (a, c) in ts.iter() {
                        let c = self.konst(w, *c);
                        let p = self.mul(m(a), c);
                        acc = self.add(acc, p);
                    }
                    acc
                }
                Node::Mul(a, b) => self.mul(m(a), m(b)),
                Node::UDiv(a, b) => self.udiv(m(a), m(b)),
                Node::SDiv(a, b) => self.sdiv(m(a), m(b)),
                Node::And(a, b) => self.and(m(a), m(b)),
                Node::Or(a, b) => self.or(m(a), m(b)),
                Node::Xor(a, b) => self.xor(m(a), m(b)),
                Node::Shl(a, b) => self.shl(m(a), m(b)),
                Node::LShr(a, b) => self.lshr(m(a), m(b)),
                Node::AShr(a, b) => self.ashr(m(a), m(b)),
                Node::Eq(a, b) => self.eq(m(a), m(b)),
                Node::Ult(a, b) => self.ult(m(a), m(b)),
                Node::Slt(a, b) => self.slt(m(a), m(b)),
                Node::Concat(a, b) => self.concat(m(a), m(b)),
                Node::Not(a) => self.not(m(a)),
                Node::Extract(a, lo) => self.extract(m(a), *lo, w),
                Node::ZExt(a) => self.zext(m(a), w),
                Node::SExt(a) => self.sext(m(a), w),
                Node::Clz(a) => self.clz(m(a)),
                Node::Ite(c, a, b) => self.ite(m(c), m(a), m(b)),
            };
            debug_assert_eq!(self.width(r), w);
            // (A constructor that gives another width than the node had would be a defect
            // here: keep the original rather than build an ill-formed term.)
            memo.insert(x, if self.width(r) == w { r } else { x });
        }
        kids.clear();
        self.subst_spare = (stack, kids);
        memo[&t]
    }

    // ----- evaluation ---------------------------------------------------------

    /// Evaluate a term under a concrete assignment.
    pub fn eval(&self, t: T, env: &Env, memo: &mut HashMap<T, u64>) -> u64 {
        self.eval_in(t, env, memo)
    }

    /// [`Terms::eval`] with a memo table of any hasher.
    pub(crate) fn eval_in<S: std::hash::BuildHasher>(&self, t: T, env: &Env, memo: &mut HashMap<T, u64, S>) -> u64 {
        if let Some(&v) = memo.get(&t) {
            return v;
        }
        // (One level for each operation of the value that is inside another: see `stack`.)
        crate::stack::check(WALKING);
        let w = self.width(t);
        let m = mask(w);
        let v = match *self.node(t) {
            Node::Const(v) => v,
            Node::Sym(id) => env.syms.get(&id).copied().unwrap_or_else(|| env.filler(id as u64, 0)),
            Node::Sum(ref ts, k) => {
                let mut acc = k;
                for &(x, c) in ts.iter() {
                    acc = acc.wrapping_add(self.eval_operand(x, env, memo).wrapping_mul(c));
                }
                acc
            }
            Node::Mul(a, b) => self
                .eval_operand(a, env, memo)
                .wrapping_mul(self.eval_operand(b, env, memo)),
            Node::UDiv(a, b) => {
                let (a, b) = (self.eval_operand(a, env, memo), self.eval_operand(b, env, memo));
                a.checked_div(b).unwrap_or(0)
            }
            Node::SDiv(a, b) => {
                let (a, b) = (
                    sext64(self.eval_operand(a, env, memo), w),
                    sext64(self.eval_operand(b, env, memo), w),
                );
                if b == 0 { 0 } else { a.wrapping_div(b) as u64 }
            }
            Node::And(a, b) => self.eval_operand(a, env, memo) & self.eval_operand(b, env, memo),
            Node::Or(a, b) => self.eval_operand(a, env, memo) | self.eval_operand(b, env, memo),
            Node::Xor(a, b) => self.eval_operand(a, env, memo) ^ self.eval_operand(b, env, memo),
            Node::Not(a) => !self.eval_operand(a, env, memo),
            Node::Shl(a, b) => {
                let (a, b) = (self.eval_operand(a, env, memo), self.eval_operand(b, env, memo));
                if b >= w as u64 { 0 } else { a << b }
            }
            Node::LShr(a, b) => {
                let (a, b) = (self.eval_operand(a, env, memo), self.eval_operand(b, env, memo));
                if b >= w as u64 { 0 } else { a >> b }
            }
            Node::AShr(a, b) => {
                let (a, b) = (
                    sext64(self.eval_operand(a, env, memo), w),
                    self.eval_operand(b, env, memo),
                );
                (a >> b.min(w as u64 - 1)) as u64
            }
            Node::Eq(a, b) => (self.eval_operand(a, env, memo) == self.eval_operand(b, env, memo)) as u64,
            Node::Ult(a, b) => (self.eval_operand(a, env, memo) < self.eval_operand(b, env, memo)) as u64,
            Node::Slt(a, b) => {
                let wa = self.width(a);
                (sext64(self.eval_operand(a, env, memo), wa) < sext64(self.eval_operand(b, env, memo), wa)) as u64
            }
            Node::Ite(c, a, b) => {
                if self.eval_operand(c, env, memo) == 1 {
                    self.eval_operand(a, env, memo)
                } else {
                    self.eval_operand(b, env, memo)
                }
            }
            Node::Extract(a, lo) => self.eval_operand(a, env, memo) >> lo,
            Node::ZExt(a) => self.eval_operand(a, env, memo),
            Node::SExt(a) => sext64(self.eval_operand(a, env, memo), self.width(a)) as u64,
            Node::Concat(h, l) => (self.eval_operand(h, env, memo) << self.width(l)) | self.eval_operand(l, env, memo),
            Node::Load(mem, a) => {
                let a = self.eval_operand(a, env, memo);
                let mut v = 0u64;
                for i in (0..(w / 8) as u64).rev() {
                    let addr = a.wrapping_add(i) & mask(self.width_of_addr(t));
                    v = (v << 8)
                        | env
                            .mem
                            .get(&(mem, addr))
                            .copied()
                            .unwrap_or_else(|| env.filler(addr, mem as u64 + 1) as u8) as u64;
                }
                v
            }
            Node::Clz(a) => {
                let v = self.eval_operand(a, env, memo);
                if v == 0 {
                    w as u64
                } else {
                    (v.leading_zeros() - (64 - w as u32)) as u64
                }
            }
            Node::Fp(op, a, b) => {
                let wa = self.width(a);
                let (a, b) = (self.eval_operand(a, env, memo), self.eval_operand(b, env, memo));
                crate::fp::apply(op, w, wa, a, b)
            }
            Node::Fma(a, b, c) => {
                let (a, b, c) = (
                    self.eval_operand(a, env, memo),
                    self.eval_operand(b, env, memo),
                    self.eval_operand(c, env, memo),
                );
                crate::fp::apply3(w, a, b, c)
            }
        } & m;
        memo.insert(t, v);
        v
    }

    /// `eval_in` for an operand: a constant is its value, not worth a place in the table.
    /// (The term asked about itself always gets one: callers read it back.)
    #[inline]
    fn eval_operand<S: std::hash::BuildHasher>(&self, t: T, env: &Env, memo: &mut HashMap<T, u64, S>) -> u64 {
        if let Node::Const(v) = *self.node(t) {
            return v & mask(self.width(t));
        }
        self.eval_in(t, env, memo)
    }

    fn width_of_addr(&self, load: T) -> u8 {
        match self.node(load) {
            Node::Load(_, a) => self.width(*a),
            _ => 32,
        }
    }

    // ----- printing -----------------------------------------------------------

    pub fn show(&self, t: T) -> String {
        let mut s = String::new();
        self.fmt_term(t, &mut s, 0);
        s
    }

    fn fmt_term(&self, t: T, s: &mut String, depth: u32) {
        use std::fmt::Write;
        // (Printed as a tree, a term shared many times over is exponentially long: what is
        // printed stops at a length that still reads, instead of exhausting memory.)
        const MAX_SHOWN: usize = 1 << 20;
        if depth > 12 || s.len() > MAX_SHOWN {
            if !s.ends_with("...") {
                s.push_str("...");
            }
            return;
        }
        let w = self.width(t);
        let d = depth + 1;
        let bin = |s: &mut String, op: &str, a: T, b: T| {
            s.push('(');
            self.fmt_term(a, s, d);
            let _ = write!(s, " {op} ");
            self.fmt_term(b, s, d);
            s.push(')');
        };
        match self.node(t).clone() {
            Node::Const(v) => {
                if w == 1 {
                    s.push_str(if v == 1 { "true" } else { "false" });
                } else if v < 10 {
                    let _ = write!(s, "{v}");
                } else {
                    let _ = write!(s, "{v:#x}");
                }
            }
            Node::Sym(id) => s.push_str(self.sym_name(id)),
            Node::Sum(ts, k) => {
                s.push('(');
                for (i, &(x, c)) in ts.iter().enumerate() {
                    let neg = c >> (w - 1) & 1 == 1;
                    let mag = if neg { c.wrapping_neg() & mask(w) } else { c };
                    if i > 0 || neg {
                        s.push_str(if neg { " - " } else { " + " });
                    }
                    if mag != 1 {
                        let _ = write!(s, "{mag}*");
                    }
                    self.fmt_term(x, s, d);
                }
                if k != 0 {
                    if k >> (w - 1) & 1 == 1 {
                        let _ = write!(s, " - {}", k.wrapping_neg() & mask(w));
                    } else {
                        let _ = write!(s, " + {k}");
                    }
                }
                s.push(')');
            }
            Node::Mul(a, b) => bin(s, "*", a, b),
            Node::UDiv(a, b) => bin(s, "/u", a, b),
            Node::SDiv(a, b) => bin(s, "/s", a, b),
            Node::And(a, b) => bin(s, "&", a, b),
            Node::Or(a, b) => bin(s, "|", a, b),
            Node::Xor(a, b) => bin(s, "^", a, b),
            Node::Shl(a, b) => bin(s, "<<", a, b),
            Node::LShr(a, b) => bin(s, ">>u", a, b),
            Node::AShr(a, b) => bin(s, ">>s", a, b),
            Node::Eq(a, b) => bin(s, "==", a, b),
            Node::Ult(a, b) => bin(s, "<u", a, b),
            Node::Slt(a, b) => bin(s, "<s", a, b),
            Node::Not(a) => {
                s.push_str(if w == 1 { "!" } else { "~" });
                self.fmt_term(a, s, d);
            }
            Node::Ite(c, a, b) => {
                s.push('(');
                self.fmt_term(c, s, d);
                s.push_str(" ? ");
                self.fmt_term(a, s, d);
                s.push_str(" : ");
                self.fmt_term(b, s, d);
                s.push(')');
            }
            Node::Extract(a, lo) => {
                self.fmt_term(a, s, d);
                let _ = write!(s, "[{}:{}]", lo + w - 1, lo);
            }
            Node::ZExt(a) => {
                let _ = write!(s, "zext{w}(");
                self.fmt_term(a, s, d);
                s.push(')');
            }
            Node::SExt(a) => {
                let _ = write!(s, "sext{w}(");
                self.fmt_term(a, s, d);
                s.push(')');
            }
            Node::Concat(h, l) => bin(s, "::", h, l),
            Node::Load(m, a) => {
                let _ = write!(s, "mem{m}.{w}[");
                self.fmt_term(a, s, d);
                s.push(']');
            }
            Node::Clz(a) => {
                s.push_str("clz(");
                self.fmt_term(a, s, d);
                s.push(')');
            }
            Node::Fp(op, a, b) => {
                let _ = write!(s, "{}{w}(", op.name());
                self.fmt_term(a, s, d);
                if op.is_binary() {
                    s.push_str(", ");
                    self.fmt_term(b, s, d);
                }
                s.push(')');
            }
            Node::Fma(a, b, c) => {
                let _ = write!(s, "ffma{w}(");
                self.fmt_term(a, s, d);
                s.push_str(", ");
                self.fmt_term(b, s, d);
                s.push_str(", ");
                self.fmt_term(c, s, d);
                s.push(')');
            }
        }
    }
}

/// A concrete assignment: symbol values and initial memory bytes.
#[derive(Default, Clone, Debug)]
#[non_exhaustive]
pub struct Env {
    pub syms: HashMap<u32, u64>,
    /// (memory snapshot, address) -> byte
    pub mem: HashMap<(u32, u64), u8>,
    /// What a symbol or a byte of memory not given above is: 0, or with a seed other than
    /// 0, a value that seed scatters (a sample of the inputs, to tell terms apart cheaply).
    pub seed: u64,
}

impl Env {
    /// The byte of memory snapshot `mem` at `addr`, as evaluation reads it.
    pub(crate) fn byte(&self, mem: u32, addr: u64) -> u8 {
        (self.mem.get(&(mem, addr)).copied()).unwrap_or_else(|| self.filler(addr, mem as u64 + 1) as u8)
    }

    fn filler(&self, what: u64, kind: u64) -> u64 {
        if self.seed == 0 {
            return 0;
        }
        let mut x = self.seed ^ what.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ kind.wrapping_mul(0xc2b2_ae3d_27d4_eb4f);
        x ^= x >> 31;
        x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x ^= x >> 29;
        // (Small values too: they are what tests against constants pick out.)
        if x & 3 == 0 { x >> 60 } else { x }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divisibility_of_increment_matches_multiply_add() {
        let mut tm = Terms::new();
        let n = tm.sym("n", 32);
        let next = tm.add_const(n, 1);
        let three = tm.konst(32, 3);
        let rem = tm.urem(next, three);
        let zero = tm.konst(32, 0);
        let product = tm.mk_sum(32, vec![(n, 0xaaaa_aaab)], 0xaaaa_aaab);
        let limit = tm.konst(32, 0x5555_5555);
        let expected = tm.ule(product, limit);
        assert_eq!(tm.eq(rem, zero), expected);
        assert_eq!(tm.eq(zero, rem), expected);

        // GCC -O1 compares the dividend to three times the quotient.
        let q = tm.udiv(next, three);
        let multiple = tm.mul(q, three);
        assert_eq!(tm.eq(next, multiple), expected);
        assert_eq!(tm.eq(multiple, next), expected);
        let shifted = tm.sub(n, multiple);
        assert_eq!(tm.ubound(shifted, 0), u32::MAX as u64);
    }

    #[test]
    fn remainder_tests_wrap_before_division() {
        let mut tm = Terms::new();
        let n = tm.sym("n", 8);
        for offset in [1, 17, 255] {
            let x = tm.add_const(n, offset);
            for d in [3, 6] {
                let divisor = tm.konst(8, d);
                let unsigned = tm.urem(x, divisor);
                let signed = tm.srem(x, divisor);
                for r in [0, 1, d - 1, d, 255] {
                    let rhs = tm.konst(8, r);
                    let u = tm.eq(unsigned, rhs);
                    let s = tm.eq(rhs, signed);
                    for v in 0..=255 {
                        let env = Env {
                            syms: [(0, v)].into_iter().collect(),
                            ..Default::default()
                        };
                        let value = (v + offset) as u8;
                        let mut cache = HashMap::new();
                        assert_eq!(tm.eval(u, &env, &mut cache), u64::from(value % d as u8 == r as u8));
                        assert_eq!(
                            tm.eval(s, &env, &mut cache),
                            u64::from(value as i8 % d as i8 == r as i8)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn arithmetic_shift_of_a_bounded_index() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 16);
        let x = tm.zext(x, 32);
        let one = tm.konst(32, 1);
        let index = tm.add(x, one);
        assert_eq!(tm.ashr_c(index, 1), tm.lshr_c(index, 1));
        let signed = tm.sub(x, one);
        assert_ne!(tm.ashr_c(signed, 1), tm.lshr_c(signed, 1));
    }

    #[test]
    fn weighted_sum_with_unsigned_weights() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 8);
        let y = tm.sym("y", 8);
        let a = tm.sym("a", 8);
        let x = tm.zext(x, 32);
        let y = tm.zext(y, 32);
        let a = tm.zext(a, 32);
        let xa = tm.mul(x, a);
        let ya = tm.mul(a, y);
        let dx = tm.scale(x, 255);
        let diff = tm.sub(dx, xa);
        let sum = tm.add(diff, ya);
        assert_eq!(tm.ubound(sum, 0), 255 * 255);
        assert_eq!(tm.srange(sum, 0), (0, 255 * 255));
        let d = tm.konst(32, 255);
        assert_eq!(tm.sdiv(sum, d), tm.udiv(sum, d));

        // The sum can turn negative when the weight exceeds the scale
        // or the subtracted product uses a different multiplicand.
        let small = tm.scale(x, 254);
        let diff = tm.sub(small, xa);
        let negative = tm.add(diff, ya);
        assert!(tm.srange(negative, 0).0 < 0);
        let xy = tm.mul(x, y);
        let diff = tm.sub(dx, ya);
        let unrelated = tm.add(diff, xy);
        assert!(tm.srange(unrelated, 0).0 < 0);

        // Unsigned 16-bit values can still exceed the signed maximum.
        let short = tm.trunc(sum, 16);
        assert_eq!(tm.ubound(short, 0), 255 * 255);
        assert!(tm.srange(short, 0).0 < 0);
        // The bound itself no longer fits below 16 bits.
        let narrow = tm.trunc(sum, 15);
        assert_eq!(tm.ubound(narrow, 0), mask(15));
    }

    #[test]
    fn unsigned_quotient_width_and_maximum() {
        for w in [2, 8, 16, 32, 64] {
            let mut tm = Terms::new();
            let x = tm.sym("x", w);
            let d = tm.sym("d", w);
            let Node::Sym(xid) = *tm.node(x) else { unreachable!() };
            let Node::Sym(did) = *tm.node(d) else { unreachable!() };
            let q = tm.udiv(x, d);
            let (a, b) = (tm.zext(x, 64), tm.zext(d, 64));
            assert_eq!(tm.udiv(a, b), tm.zext(q, 64));
            let max = tm.konst(w, mask(w));
            let one = tm.konst(w, 1);
            let (at_max, by_one) = (tm.eq(x, max), tm.eq(d, one));
            let is_max = tm.eq(q, max);
            assert_eq!(is_max, tm.and(at_max, by_one));
            for a in [0, 1, mask(w) - 1, mask(w)] {
                for b in [0, 1, 2, mask(w)] {
                    let mut env = Env::default();
                    env.syms.insert(xid, a);
                    env.syms.insert(did, b);
                    let expected = a.checked_div(b).unwrap_or(0);
                    assert_eq!(tm.eval(q, &env, &mut Default::default()), expected);
                    assert_eq!(
                        tm.eval(is_max, &env, &mut Default::default()),
                        u64::from(expected == mask(w))
                    );
                }
            }
        }
    }

    /// A signed 32-bit divisor passed to a 64-bit helper as a pair of
    /// registers must match the divisor the source widened directly.
    #[test]
    fn signed_divisor_from_two_registers() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 32);
        let y = tm.sym("y", 32);
        let high = tm.ashr_c(x, 31);
        let widened = tm.sext(x, 64);
        assert_eq!(tm.concat(high, x), widened);

        let other = tm.ashr_c(y, 31);
        assert_ne!(tm.concat(other, x), widened);
        let shifted = tm.ashr_c(x, 30);
        assert_ne!(tm.concat(shifted, x), widened);
        let next_bit = tm.extract(x, 30, 1);
        let repeated = tm.sext(next_bit, 32);
        assert_ne!(tm.concat(repeated, x), widened);
    }

    /// A mask of a sign-extended value that keeps none of the sign's copies is the same mask
    /// of the zero-extended value, by evaluation on every byte; one that keeps a copy is not
    /// rewritten.
    #[test]
    fn masks_of_sign_extensions() {
        let mut tm = Terms::new();
        let b = tm.sym("b", 8);
        let (s, z) = (tm.sext(b, 32), tm.zext(b, 32));
        for m in [2u64, 0x30, 0x7e, 0xff, 0x80, 0x100, 0x180, 0xffff_ff00] {
            let k = tm.konst(32, m);
            let (sm, zm) = (tm.and(s, k), tm.and(z, k));
            assert_eq!(sm == zm, m >> 8 == 0, "mask {m:#x}");
            for v in 0..256u64 {
                let mut env = Env::default();
                let Node::Sym(id) = *tm.node(b) else { unreachable!() };
                env.syms.insert(id, v);
                let want = (sext64(v, 8) as u64 & mask(32)) & m;
                assert_eq!(
                    tm.eval(sm, &env, &mut Default::default()),
                    want,
                    "mask {m:#x} byte {v:#x}"
                );
            }
        }
    }

    #[test]
    fn masked_field_of_a_deep_term() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 32);
        let Node::Sym(id) = *tm.node(x) else { unreachable!() };
        let mut t = x;
        for i in 0..=EXTRACT_PUSH_HEIGHT {
            let b = tm.konst(32, i as u64 + 1);
            let y = tm.xor(t, b);
            t = tm.add_const(y, 3);
        }
        assert!(tm.height(t) > EXTRACT_PUSH_HEIGHT);
        let field = tm.extract(t, 3, 4);
        let widened = tm.zext(field, 29);
        for m in [0x78, 0x7f, 0x58, 0xf8] {
            let bits = tm.konst(32, m);
            let masked = tm.and(t, bits);
            let got = tm.extract(masked, 3, 29);
            assert_eq!(got == widened, m >> 3 == 15);
            for byte in 0..256 {
                let mut env = Env::default();
                env.syms.insert(id, byte);
                let v = tm.eval(t, &env, &mut Default::default());
                assert_eq!(tm.eval(got, &env, &mut Default::default()), (v & m) >> 3);
            }
        }
    }

    #[test]
    fn conditional_equality_respects_forced_bits() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 8);
        let Node::Sym(id) = *tm.node(x) else { unreachable!() };
        let test = tm.extract(x, 0, 1);
        let bits = tm.konst(8, 0x84);
        let forced = tm.or(x, bits);
        let two = tm.konst(8, 2);
        let alt = tm.add(x, two);
        for (a, b) in [(forced, alt), (alt, forced)] {
            let value = tm.ite(test, a, b);
            for target in [0, 1, 4, 0x80, 0x84, 0xff] {
                let k = tm.konst(8, target);
                let same = tm.eq(value, k);
                for byte in 0..=255 {
                    let mut env = Env::default();
                    env.syms.insert(id, byte);
                    let expected = tm.eval(value, &env, &mut Default::default()) == target;
                    assert_eq!(tm.eval(same, &env, &mut Default::default()), u64::from(expected));
                }
            }
        }
    }

    #[test]
    fn repeated_squaring_keeps_large_products_shared() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 32);
        let Node::Sym(id) = *tm.node(x) else { unreachable!() };
        let mut power = x;
        for _ in 0..31 {
            power = tm.mul(power, power);
            power = tm.mul(power, x);
        }
        assert!(tm.len() < 256);
        assert!(!tm.factors(power, &mut Vec::new()));
        assert_eq!(tm.mul(x, power), tm.mul(power, x));
        for v in [0u32, 1, 2, 3, 11, u32::MAX] {
            let mut env = Env::default();
            env.syms.insert(id, v.into());
            let result = tm.eval(power, &env, &mut Default::default());
            assert_eq!(result, u64::from(v.wrapping_pow(u32::MAX)));
        }
    }

    /// A long chain of tests of one term against constants, built a case at a time in the
    /// order a read after a loop of stores to consecutive places builds it, takes terms in
    /// proportion to its length (issue #121: each case went to the end of the chain, and
    /// the terms grew as the square of the length); and it is still the choice it was built
    /// as, by evaluation.
    #[test]
    fn long_chains_grow_linearly() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 32);
        let Node::Sym(xid) = *tm.node(x) else { unreachable!() };
        let n = 4000u64;
        let before = tm.len();
        let mut t = tm.konst(8, 0xee);
        for k in 0..n {
            let kk = tm.konst(32, k);
            let at = tm.eq(x, kk);
            let v = tm.konst(8, k & 0xff);
            t = tm.ite(at, v, t);
        }
        let made = tm.len() - before;
        assert!(made < 6 * n as usize, "{made} terms for a chain of {n}");
        for probe in [0, 1, 63, 64, 65, 1000, n - 1, n, n + 7] {
            let mut env = Env::default();
            env.syms.insert(xid, probe);
            let want = if probe < n { probe & 0xff } else { 0xee };
            assert_eq!(tm.eval(t, &env, &mut Default::default()), want, "x = {probe}");
        }
        // A short chain is still put in order whatever order its cases came in.
        let build = |tm: &mut Terms, ks: &[u64]| {
            let mut t = tm.konst(8, 0xee);
            for &k in ks {
                let kk = tm.konst(32, k);
                let at = tm.eq(x, kk);
                let v = tm.konst(8, k + 5);
                t = tm.ite(at, v, t);
            }
            t
        };
        let up: Vec<u64> = (0..40).collect();
        let down: Vec<u64> = (0..40).rev().collect();
        assert_eq!(build(&mut tm, &up), build(&mut tm, &down));
    }

    /// Terms stop growing at their cap with a `MemoryLimit` panic, before anything is added;
    /// a term already built is found again without counting.
    #[test]
    fn cap_on_terms() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 32);
        tm.set_weight_cap(tm.weight() + 3);
        let one = tm.konst(32, 1);
        let s = tm.add(x, one);
        let len = tm.len();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for k in 2..100u64 {
                let kk = tm.konst(32, k);
                tm.add(x, kk);
            }
        }));
        let payload = r.expect_err("the cap is reached");
        assert!(payload.downcast_ref::<MemoryLimit>().is_some());
        assert!(tm.weight() <= tm.weight_cap);
        assert_eq!(tm.len(), len, "nothing added past the cap");
        let again = tm.add(x, one);
        assert_eq!(again, s, "found again past the cap");
    }

    /// Chains of tests of one term against constants come out the same whatever order their
    /// links were added in, an entry with the value of the chain's end dropped; by evaluation
    /// each is the choice it was built as.
    #[test]
    fn chains_of_equalities() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 8);
        let d = tm.sym("d", 8);
        let Node::Sym(xid) = *tm.node(x) else { unreachable!() };
        let Node::Sym(did) = *tm.node(d) else { unreachable!() };
        let cases: [(u64, Option<u64>); 4] = [(3, Some(7)), (17, None), (40, Some(9)), (100, None)];
        // (value None: the end's)
        let build = |tm: &mut Terms, order: &[usize]| {
            let mut t = d;
            for &i in order.iter().rev() {
                let (k, v) = cases[i];
                let k = tm.konst(8, k);
                let c = tm.eq(x, k);
                let v = match v {
                    Some(v) => tm.konst(8, v),
                    None => d,
                };
                t = tm.ite(c, v, t);
            }
            t
        };
        let orders: [&[usize]; 4] = [&[0, 1, 2, 3], &[3, 2, 1, 0], &[1, 3, 0, 2], &[2, 0, 3, 1]];
        let ts: Vec<T> = orders.iter().map(|o| build(&mut tm, o)).collect();
        assert!(
            ts.iter().all(|&t| t == ts[0]),
            "{:?}",
            ts.iter().map(|&t| tm.show(t)).collect::<Vec<_>>()
        );
        for xv in 0..256u64 {
            let mut env = Env::default();
            env.syms.insert(xid, xv);
            env.syms.insert(did, 0x55);
            let want = cases.iter().find(|c| c.0 == xv).and_then(|c| c.1).unwrap_or(0x55);
            assert_eq!(tm.eval(ts[0], &env, &mut Default::default()), want, "x = {xv}");
        }
    }

    /// `const_diff` agrees with building the difference, on sums of plain atoms, extensions,
    /// extractions, concatenations and complements.
    #[test]
    fn const_diff_as_built() {
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut found = 0;
        for _ in 0..4000 {
            let mut tm = Terms::new();
            let x = tm.sym("x", 32);
            let y = tm.sym("y", 32);
            let h = tm.sym("h", 16);
            let atoms = {
                let zh = tm.zext(h, 32);
                let lo = tm.extract(x, 0, 16);
                let zl = tm.zext(lo, 32);
                let hi = tm.extract(x, 16, 16);
                let c = tm.concat(hi, h);
                let nx = tm.not(y);
                [x, y, zh, zl, c, nx]
            };
            let mut pick = |tm: &mut Terms| {
                let mut t = tm.konst(32, next() % 64);
                for _ in 0..(next() % 4) {
                    let a = atoms[(next() % atoms.len() as u64) as usize];
                    let k = tm.konst(32, [1, 0xffff_ffff, 2, 0x10000][(next() % 4) as usize]);
                    let m = tm.mul(a, k);
                    t = tm.add(t, m);
                }
                t
            };
            let a = pick(&mut tm);
            let b = pick(&mut tm);
            // (The merge of the forms as stored answers as the walk over copies of them does,
            // and builds the same terms.)
            let copied = tm.const_diff_copied(a, b);
            let made = tm.len();
            let fast = tm.const_diff(a, b);
            assert_eq!(fast, copied, "{} - {}", tm.show(a), tm.show(b));
            assert_eq!(tm.len(), made, "{} - {}", tm.show(a), tm.show(b));
            let d = tm.sub(a, b);
            assert_eq!(fast, tm.as_const(d), "{} - {}", tm.show(a), tm.show(b));
            found += fast.is_some() as u32;
        }
        assert!(found > 100);
    }

    #[test]
    fn shift_of_a_bounded_sum_is_its_quotient() {
        // (32 / y + 1) >> 2 as a field (a machine's `lsr`) and as a division by 4 (the
        // source's `/ 4`) are the same term, with the value of both.
        let mut tm = Terms::new();
        let y = tm.sym("y", 8);
        let y32 = tm.zext(y, 32);
        let k32 = tm.konst(32, 32);
        let q = tm.udiv(k32, y32);
        let s = tm.add_const(q, 1);
        let f = tm.extract(s, 2, 30);
        let shifted = tm.zext(f, 32);
        let four = tm.konst(32, 4);
        let divided = tm.udiv(s, four);
        assert_eq!(shifted, divided, "{} vs {}", tm.show(shifted), tm.show(divided));
        // A quotient wholly above the bits the sum can occupy is zero.
        let big = tm.konst(32, 64);
        let zero = tm.udiv(s, big);
        assert_eq!(tm.as_const(zero), Some(0));
        for v in 0..256u64 {
            let env = Env {
                syms: [(0, v)].into_iter().collect(),
                ..Default::default()
            };
            let want = (32u64.checked_div(v).unwrap_or(0) + 1) >> 2;
            assert_eq!(tm.eval(shifted, &env, &mut HashMap::new()), want, "y = {v}");
        }
    }

    /// A bounded sum divided by every power of two, against its value, for every 8-bit
    /// input: the shift form `udiv` takes is the quotient.
    #[test]
    fn quotient_of_a_bounded_sum_by_powers_of_two() {
        for (m, c) in [(3u64, 1u64), (7, 5), (31, 1), (63, 200), (15, 0xf3), (127, 127)] {
            let mut tm = Terms::new();
            let x = tm.sym("x", 8);
            let mk = tm.konst(8, m);
            let xm = tm.and(x, mk);
            let s = tm.add_const(xm, c);
            for k in 1..8u32 {
                let d = tm.konst(8, 1 << k);
                let q = tm.udiv(s, d);
                for v in 0..256u64 {
                    let env = Env {
                        syms: [(0, v)].into_iter().collect(),
                        ..Default::default()
                    };
                    let want = (((v & m) + c) & 0xff) >> k;
                    assert_eq!(tm.eval(q, &env, &mut HashMap::new()), want, "m {m} c {c} k {k} x {v}");
                }
            }
        }
    }

    #[test]
    fn quotient_remainder_is_bounded_after_normalizing_shifts() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 12);
        // The normalized forms of x / 100 and x / 1000 use different shifts.
        let hundred = tm.konst(12, 100);
        let thousand = tm.konst(12, 1000);
        let a = tm.udiv(x, hundred);
        let b = tm.udiv(x, thousand);
        let ten_b = tm.scale(b, 10);
        let digit = tm.sub(a, ten_b);
        let ten = tm.konst(12, 10);
        let below = tm.ult(digit, ten);
        assert_eq!(tm.as_const(below), Some(1));
        let below = tm.slt(digit, ten);
        assert_eq!(tm.as_const(below), Some(1));
        assert_eq!(tm.srange(digit, 0), (0, 9));

        let scaled = tm.scale(digit, 3);
        assert_eq!(tm.ubound(scaled, 0), 27);
        let nine_b = tm.scale(b, 9);
        let near_miss = tm.sub(a, nine_b);
        let near_below = tm.ult(near_miss, ten);
        assert_eq!(tm.as_const(near_below), None);
        let near_signed_below = tm.slt(near_miss, ten);
        assert_eq!(tm.as_const(near_signed_below), None);
        let sign_crossing = tm.scale(digit, 256);
        let zero = tm.konst(12, 0);
        let negative = tm.slt(sign_crossing, zero);
        assert_eq!(tm.as_const(negative), None);
        for v in 0..4096u64 {
            let env = Env {
                syms: [(0, v)].into_iter().collect(),
                ..Default::default()
            };
            assert_eq!(tm.eval(scaled, &env, &mut HashMap::new()), 3 * (v / 100 % 10));
            assert_eq!(
                tm.eval(near_below, &env, &mut HashMap::new()),
                u64::from(v / 100 - 9 * (v / 1000) < 10)
            );
            assert_eq!(
                tm.eval(negative, &env, &mut HashMap::new()),
                u64::from(v / 100 % 10 >= 8)
            );
        }
    }

    /// Signed division by 2^k is a shift of the dividend plus 2^k - 1 where it is negative:
    /// the C quotient, truncated toward zero, for every 6-bit dividend; and 0 / b is 0.
    #[test]
    fn signed_division_by_powers_of_two() {
        let mut tm = Terms::new();
        let z = tm.sym("z", 6);
        for k in 1..5u32 {
            let d = tm.konst(6, 1 << k);
            let q = tm.sdiv(z, d);
            assert!(!matches!(tm.node(q), Node::SDiv(..)), "{}", tm.show(q));
            let r = tm.srem(z, d);
            for v in 0..64u64 {
                let env = Env {
                    syms: [(0, v)].into_iter().collect(),
                    ..Default::default()
                };
                let sv = sext64(v, 6);
                let want_q = (sv / (1i64 << k)) as u64 & 63;
                let want_r = (sv % (1i64 << k)) as u64 & 63;
                assert_eq!(tm.eval(q, &env, &mut HashMap::new()), want_q, "{v} / 2^{k}");
                assert_eq!(tm.eval(r, &env, &mut HashMap::new()), want_r, "{v} % 2^{k}");
            }
        }
        let y = tm.sym("y", 6);
        let zero = tm.konst(6, 0);
        assert_eq!(tm.udiv(zero, y), zero);
        assert_eq!(tm.sdiv(zero, y), zero);
    }
}
