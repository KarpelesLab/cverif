//! Bit-vector prover: bit-blasts [`crate::term`] terms into the CDCL solver and
//! decides validity of boolean terms under assumptions.

use crate::fp::FpOp;
use crate::sat::{Lit, SatResult, Solver};
use crate::term::{Env, Node, T, Terms, mask};
use std::collections::HashMap;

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
    val: Vec<Lit>,
}

/// Rounds of refinement of floating-point applications per query.
const FP_ROUNDS: usize = 48;
/// Candidate inputs evaluated per round in search of a real counterexample.
const FP_TRIES: usize = 96;

struct LoadByte {
    addr: T,
    addr_bits: Vec<Lit>,
    val: Vec<Lit>,
}

/// Upper bound on the size of the circuit one prover may hold (variables; twice as many
/// clauses).  The consistency constraints between memory loads grow with the square of their
/// number, and nothing else stops a pathological path from blasting gigabytes of them: the
/// work limit only counts terms and propagations.
const CIRCUIT_CAP: usize = 3_000_000;

pub struct Prover {
    /// The circuit outgrew `CIRCUIT_CAP`: what was built after that point is unconstrained, so
    /// every answer from now on is `Unknown`.
    overflow: bool,
    sat: Solver,
    tt: Lit,
    bits: HashMap<T, Vec<Lit>>,
    and_cache: HashMap<(Lit, Lit), Lit>,
    xor_cache: HashMap<(Lit, Lit), Lit>,
    /// Circuits of sums without their constant, by term list in canonical sign (see `sum_base`).
    sum_cache: HashMap<Box<[(T, u64)]>, Vec<Lit>>,
    syms: Vec<(u32, Vec<Lit>)>,
    loads: HashMap<u32, Vec<LoadByte>>,
    load_index: HashMap<(u32, T), usize>,
    fps: Vec<FpApp>,
    rng: u64,
    cache: HashMap<(Vec<T>, T), Verdict>,
    /// Read-only memory of the image: (address, bytes).  Loads from these addresses are
    /// constrained to the actual contents by counterexample-guided refinement.
    pub rom: Vec<(u32, Vec<u8>)>,
    /// Conflict budget per query.
    pub budget: u64,
    pub queries: u64,
    pub sat_calls: u64,
    /// Candidate counterexamples: earlier models and a few fixed assignments.  A query that
    /// one of them refutes needs no solver call.
    cands: Vec<Candidate>,
    /// Queries answered by a candidate.
    pub cand_hits: u64,
    probe_round: u32,
    probe_tries: u64,
    probe_hits: u64,
    /// A throw-away prover for one query (never delegates further).
    scratch: bool,
    /// Skip the candidate shortcut (`CVERIF_NO_CANDIDATES`; for measurements).
    no_candidates: bool,
    checked: bool,
    /// Limit on all propagations, scratch solvers included.
    prop_limit: u64,
    /// Queries decided in a scratch solver, and the effort spent there.
    pub scratch_queries: u64,
    extra_conflicts: u64,
    extra_props: u64,
}

/// An assignment to try against new queries, with the values it gives to terms seen so far.
struct Candidate {
    env: Env,
    memo: HashMap<T, u64>,
    /// Fixed assignments invent values for symbols on demand; models default to zero.
    seed: Option<u32>,
}

/// Number of fixed candidate assignments.
const SEEDS: u32 = 8;
/// Models kept as candidates.
const MAX_MODELS: usize = 12;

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
    /// double-checks every answer (see `Solver::enable_checking`).
    pub fn new() -> Prover {
        Self::build(std::env::var_os("CVERIF_CHECK_SAT").is_some())
    }

    /// A prover whose solver double-checks every answer.
    pub fn new_checked() -> Prover {
        Self::build(true)
    }

    fn build(checked: bool) -> Prover {
        let mut sat = Solver::new();
        if checked {
            sat.enable_checking();
        }
        let v = sat.new_var();
        let tt = Lit::new(v, false);
        sat.add_clause(&[tt]);
        Prover {
            overflow: false,
            sat,
            tt,
            bits: HashMap::new(),
            and_cache: HashMap::new(),
            xor_cache: HashMap::new(),
            sum_cache: HashMap::new(),
            syms: Vec::new(),
            loads: HashMap::new(),
            load_index: HashMap::new(),
            fps: Vec::new(),
            rng: 0x9e37_79b9_7f4a_7c15,
            cache: HashMap::new(),
            rom: Vec::new(),
            budget: 100_000,
            queries: 0,
            cands: (0..SEEDS)
                .map(|k| Candidate {
                    env: Env::default(),
                    memo: HashMap::new(),
                    seed: Some(k),
                })
                .collect(),
            cand_hits: 0,
            probe_round: 0,
            probe_tries: 0,
            probe_hits: 0,
            scratch: false,
            no_candidates: std::env::var_os("CVERIF_NO_CANDIDATES").is_some(),
            checked,
            prop_limit: u64::MAX,
            scratch_queries: 0,
            extra_conflicts: 0,
            extra_props: 0,
            sat_calls: 0,
        }
    }

    // ----- gates ----------------------------------------------------------

    fn fresh(&mut self) -> Lit {
        Lit::new(self.sat.new_var(), false)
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
            Some(&o) => o,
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
        let w = a.len();
        let ff = !self.tt;
        let q: Vec<Lit> = (0..w).map(|_| self.fresh()).collect();
        let r: Vec<Lit> = (0..w).map(|_| self.fresh()).collect();
        let nz = self.any(b);
        // In 2w bits: q * b + r == a, and r < b, when b != 0.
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
        q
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
        if let Some(b) = self.sum_cache.get(&key) {
            return (b.clone(), neg);
        }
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
        self.sum_cache.insert(key, acc.clone());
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
        if let Node::Eq(a, b) | Node::Ult(a, b) | Node::Slt(a, b) = *tm.node(t)
            && tm.as_const(b).is_some()
            && let Node::Sum(ts, _) = tm.node(a)
        {
            return ts.iter().map(|x| x.0).collect();
        }
        Self::children_of(tm.node(t))
    }

    // ----- term translation -------------------------------------------------

    pub fn children_of(n: &Node) -> Vec<T> {
        match n {
            Node::Const(_) | Node::Sym(_) => vec![],
            Node::Sum(ts, _) => ts.iter().map(|x| x.0).collect(),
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
            | Node::Concat(a, b) => vec![*a, *b],
            Node::Fp(op, a, b) => {
                if op.is_binary() {
                    vec![*a, *b]
                } else {
                    vec![*a]
                }
            }
            Node::Ite(c, a, b) => vec![*c, *a, *b],
            Node::Not(a) | Node::Extract(a, _) | Node::ZExt(a) | Node::SExt(a) | Node::Load(_, a) | Node::Clz(a) => {
                vec![*a]
            }
        }
    }

    pub fn blast(&mut self, tm: &mut Terms, root: T) -> Vec<Lit> {
        let mut stack = vec![root];
        while let Some(&t) = stack.last() {
            if self.bits.contains_key(&t) {
                stack.pop();
                continue;
            }
            let missing: Vec<T> = Self::deps(tm, t)
                .into_iter()
                .filter(|k| !self.bits.contains_key(k))
                .collect();
            if !missing.is_empty() {
                stack.extend(missing);
                continue;
            }
            if self.sat.num_vars() as usize > CIRCUIT_CAP || self.sat.num_clauses() > 2 * CIRCUIT_CAP {
                self.overflow = true;
            }
            let b = if self.overflow {
                (0..tm.width(t)).map(|_| self.fresh()).collect()
            } else {
                self.blast_node(tm, t)
            };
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
        self.bits[&root].clone()
    }

    fn load_byte(&mut self, tm: &mut Terms, mem: u32, addr: T) -> Vec<Lit> {
        if let Some(&i) = self.load_index.get(&(mem, addr)) {
            return self.loads[&mem][i].val.clone();
        }
        let addr_bits = self.blast(tm, addr);
        let val: Vec<Lit> = (0..8).map(|_| self.fresh()).collect();
        // Functional consistency with every earlier byte of this snapshot that may alias.
        let n = self.loads.get(&mem).map_or(0, |v| v.len());
        for i in 0..n {
            if self.sat.num_clauses() > 2 * CIRCUIT_CAP {
                self.overflow = true;
                break;
            }
            let (oaddr, obits, oval) = {
                let o = &self.loads[&mem][i];
                (o.addr, o.addr_bits.clone(), o.val.clone())
            };
            // Addresses are numbers: terms of different widths are compared zero-extended.
            let (mut x, mut y) = (addr_bits.clone(), obits);
            if x.len() == y.len() {
                if tm.const_diff(addr, oaddr).is_some_and(|d| d != 0) {
                    continue;
                }
            } else {
                let n = x.len().max(y.len());
                x.resize(n, !self.tt);
                y.resize(n, !self.tt);
            }
            let same = self.eq(&x, &y);
            for k in 0..8 {
                let d = self.xor(val[k], oval[k]);
                self.sat.add_clause(&[!same, !d]);
            }
        }
        let list = self.loads.entry(mem).or_default();
        list.push(LoadByte {
            addr,
            addr_bits,
            val: val.clone(),
        });
        self.load_index.insert((mem, addr), list.len() - 1);
        val
    }

    /// A floating-point application: fresh result bits, equal to those of every earlier
    /// application of the same operation to equal operands.
    fn fp_app(&mut self, op: FpOp, a: Vec<Lit>, b: Vec<Lit>, w: usize) -> Vec<Lit> {
        let val: Vec<Lit> = (0..w).map(|_| self.fresh()).collect();
        for i in 0..self.fps.len() {
            let o = &self.fps[i];
            if o.op != op || o.val.len() != w || o.a.len() != a.len() {
                continue;
            }
            let (oa, ob, oval) = (o.a.clone(), o.b.clone(), o.val.clone());
            let ea = self.eq(&a, &oa);
            let eb = self.eq(&b, &ob);
            let mut same = self.and(ea, eb);
            if op.is_commutative() {
                let ea = self.eq(&a, &ob);
                let eb = self.eq(&b, &oa);
                let swapped = self.and(ea, eb);
                same = self.or(same, swapped);
            }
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
        self.fps.push(FpApp {
            op,
            a,
            b,
            val: val.clone(),
        });
        val
    }

    /// Pin every floating-point application whose value in the current model is not what the
    /// operation really gives for the model's operands.  Returns the number of lemmas added.
    fn refine_fp(&mut self) -> usize {
        let val = |sat: &Solver, bits: &[Lit]| -> u64 {
            bits.iter().enumerate().fold(0u64, |v, (i, l)| {
                v | ((sat.model_value(l.var()) != l.is_neg()) as u64) << i
            })
        };
        let mut lemmas = Vec::new();
        for (i, f) in self.fps.iter().enumerate() {
            let (a, b) = (val(&self.sat, &f.a), val(&self.sat, &f.b));
            let want = crate::fp::apply(f.op, f.val.len() as u8, f.a.len() as u8, a, b);
            if val(&self.sat, &f.val) != want {
                lemmas.push((i, a, b, want));
            }
        }
        for &(i, a, b, want) in &lemmas {
            let (abits, bbits, vbits) = {
                let f = &self.fps[i];
                (f.a.clone(), f.b.clone(), f.val.clone())
            };
            let ka: Vec<Lit> = (0..abits.len()).map(|i| self.konst(a >> i & 1 == 1)).collect();
            let kb: Vec<Lit> = (0..bbits.len()).map(|i| self.konst(b >> i & 1 == 1)).collect();
            let ea = self.eq(&abits, &ka);
            let eb = self.eq(&bbits, &kb);
            let same = self.and(ea, eb);
            for (i, &l) in vbits.iter().enumerate() {
                let lit = if want >> i & 1 == 1 { l } else { !l };
                self.sat.add_clause(&[!same, lit]);
            }
        }
        lemmas.len()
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
                let (a, b) = (get(self, a), get(self, b));
                let p = self.mul(&a, &b);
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
                self.udiv(&a, &b)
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
                let (a, b) = (get(self, a), get(self, b));
                self.fp_app(op, a, b, w)
            }
            Node::Clz(a) => {
                let a = get(self, a);
                // count = number of leading zero bits; scan from the top.
                let mut count = vec![ff; w];
                let mut seen = ff;
                for i in (0..a.len()).rev() {
                    // Still in the leading-zero run after this bit iff no one seen and this bit is 0.
                    seen = self.or(seen, a[i]);
                    let inc = !seen;
                    // count += inc
                    let mut carry = inc;
                    for c in count.iter_mut() {
                        let s = self.xor(*c, carry);
                        carry = self.and(*c, carry);
                        *c = s;
                    }
                }
                count
            }
        }
    }

    // ----- queries ------------------------------------------------------------

    fn model(&self, tm: &Terms) -> Env {
        let val = |bits: &[Lit]| -> u64 {
            let mut v = 0u64;
            for (i, l) in bits.iter().enumerate() {
                if self.sat.model_value(l.var()) != l.is_neg() {
                    v |= 1 << i;
                }
            }
            v
        };
        let mut env = Env::default();
        for (id, bits) in &self.syms {
            env.syms.insert(*id, val(bits));
        }
        for (mem, list) in &self.loads {
            for b in list {
                env.mem.insert((*mem, val(&b.addr_bits)), val(&b.val) as u8);
            }
        }
        let _ = tm;
        env
    }

    fn rom_byte(&self, addr: u64) -> Option<u8> {
        let addr = u32::try_from(addr).ok()?;
        self.rom
            .iter()
            .find_map(|(base, d)| d.get(addr.checked_sub(*base)? as usize).copied())
    }

    /// Add `address == a  =>  byte == rom[a]` for every initial-memory byte that the current
    /// model places in read-only memory with the wrong value.  Returns the number of lemmas added.
    fn refine_rom(&mut self) -> usize {
        if self.rom.is_empty() {
            return 0;
        }
        let val = |sat: &Solver, bits: &[Lit]| -> u64 {
            bits.iter().enumerate().fold(0u64, |v, (i, l)| {
                v | ((sat.model_value(l.var()) != l.is_neg()) as u64) << i
            })
        };
        let mut lemmas: Vec<(Vec<Lit>, u64, Vec<Lit>, u8)> = Vec::new();
        for (mem, list) in &self.loads {
            if *mem >= crate::sym::UNINIT_EPOCH {
                continue;
            }
            for b in list {
                let a = val(&self.sat, &b.addr_bits);
                if let Some(actual) = self.rom_byte(a)
                    && val(&self.sat, &b.val) as u8 != actual
                {
                    lemmas.push((b.addr_bits.clone(), a, b.val.clone(), actual));
                }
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
        let val = |sat: &Solver, bits: &[Lit]| -> u64 {
            bits.iter().enumerate().fold(0u64, |v, (i, l)| {
                v | ((sat.model_value(l.var()) != l.is_neg()) as u64) << i
            })
        };
        let base = self.model(tm);
        // Loads must keep their addresses, so that the memory of the model still describes them.
        let addrs: Vec<(T, u64)> = self
            .loads
            .values()
            .flatten()
            .map(|b| (b.addr, val(&self.sat, &b.addr_bits)))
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
            let mut memo = HashMap::new();
            if addrs.iter().any(|&(t, v)| tm.eval(t, &env, &mut memo) != v) {
                continue;
            }
            if assumptions.iter().all(|&a| tm.eval(a, &env, &mut memo) == 1) && tm.eval(goal, &env, &mut memo) == 0 {
                return Some(env);
            }
        }
        None
    }

    /// Is `goal` true for every input satisfying all `assumptions`?
    pub fn prove(&mut self, tm: &mut Terms, assumptions: &[T], goal: T) -> Verdict {
        if self.overflow {
            return Verdict::Unknown;
        }
        let v = self.prove_within_cap(tm, assumptions, goal);
        if self.overflow { Verdict::Unknown } else { v }
    }

    fn prove_within_cap(&mut self, tm: &mut Terms, assumptions: &[T], goal: T) -> Verdict {
        self.queries += 1;
        if tm.is_true(goal) || assumptions.contains(&goal) {
            return Verdict::Proved;
        }
        let mut key: Vec<T> = assumptions.iter().copied().filter(|&a| !tm.is_true(a)).collect();
        key.sort_unstable();
        key.dedup();
        if key.iter().any(|&a| tm.is_false(a)) {
            return Verdict::Proved;
        }
        if let Some(v) = self.cache.get(&(key.clone(), goal)) {
            return v.clone();
        }
        let mut cone = 0usize;
        if !self.scratch
            && !self.no_candidates
            && let Some(env) = self.try_candidates(tm, &key, goal, &mut cone)
        {
            self.cand_hits += 1;
            let v = Verdict::Refuted(Box::new(env));
            self.cache.insert((key, goal), v.clone());
            return v;
        }
        // The solver holds the circuits of every term blasted so far, and a query pays for
        // propagating through all of them.  When this query's cone is a small part of that,
        // decide it in a scratch solver holding the cone alone.
        let vars = self.sat.num_vars() as usize;
        if !self.scratch && vars > 20_000 && cone.saturating_mul(3) < vars {
            let mut sub = Prover::build(self.checked);
            sub.scratch = true;
            sub.rom = std::mem::take(&mut self.rom);
            sub.budget = self.budget;
            let spent = self.counters().3;
            sub.sat.prop_limit = self.prop_limit.saturating_sub(spent);
            sub.sat.deadline = self.sat.deadline;
            let v = sub.prove(tm, &key, goal);
            self.rom = std::mem::take(&mut sub.rom);
            let (c, _, p) = sub.sat.stats();
            self.extra_conflicts += c;
            self.extra_props += p;
            self.sat_calls += sub.sat_calls;
            self.scratch_queries += 1;
            if let Verdict::Refuted(env) = &v {
                self.remember((**env).clone());
            }
            self.cache.insert((key, goal), v.clone());
            return v;
        }
        let mut lits = Vec::with_capacity(key.len() + 1);
        for &a in &key {
            lits.push(self.blast(tm, a)[0]);
        }
        let g = self.blast(tm, goal)[0];
        lits.push(!g);
        let trace = std::env::var_os("CVERIF_TRACE").is_some();
        if std::env::var_os("CVERIF_TRACE_ASSUME").is_some() {
            for &a in &key {
                let t = tm.show(a);
                eprintln!("   assume[{}] {}", t.len(), t.chars().take(160).collect::<String>());
            }
        }
        let t0 = std::time::Instant::now();
        let c0 = self.sat.stats();
        if !self.scratch {
            // The main solver's share of the budget is what the scratch solvers left.
            self.sat.prop_limit = self.prop_limit.saturating_sub(self.extra_props);
        }
        let mut rounds = 0;
        let mut fp_rounds = 0;
        let v = loop {
            self.sat_calls += 1;
            match self.sat.solve(&lits, self.budget) {
                SatResult::Unsat => break Verdict::Proved,
                SatResult::Unknown => break Verdict::Unknown,
                SatResult::Sat => {
                    // A counterexample that misrepresents read-only memory is spurious:
                    // pin the offending bytes to their real contents and try again.
                    let rom = self.refine_rom();
                    let fp = self.refine_fp();
                    if rom + fp == 0 {
                        let env = self.model(tm);
                        self.remember(env.clone());
                        break Verdict::Refuted(Box::new(env));
                    }
                    if fp > 0
                        && let Some(env) = self.fp_search(tm, &key, goal)
                    {
                        break Verdict::Refuted(Box::new(env));
                    }
                    rounds += 1;
                    fp_rounds += (fp > 0) as usize;
                    if rounds > 4096 || fp_rounds > FP_ROUNDS {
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
        self.cache.insert((key, goal), v.clone());
        v
    }

    /// Keep a model as a candidate for later queries.
    /// Probing pays when queries are refutable.  Once it has mostly failed (the queries are
    /// valid and only the solver can show that), do it for one query in eight.
    fn probe_now(&self) -> bool {
        self.probe_tries < 16 || self.probe_hits * 8 >= self.probe_tries || self.queries.is_multiple_of(8)
    }

    fn remember(&mut self, env: Env) {
        self.remember_with(env, HashMap::new());
    }

    fn remember_with(&mut self, env: Env, memo: HashMap<T, u64>) {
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
    fn try_candidates(&mut self, tm: &Terms, assumptions: &[T], goal: T, cone: &mut usize) -> Option<Env> {
        // Symbols and loads in the cone of the query.
        let mut seen: std::collections::HashSet<T> = std::collections::HashSet::new();
        let mut stack: Vec<T> = assumptions.to_vec();
        stack.push(goal);
        let mut syms: Vec<(u32, u8)> = Vec::new();
        let mut loads: Vec<(T, u32, T)> = Vec::new();
        let mut size = 0usize;
        let mut hard = 0usize;
        while let Some(t) = stack.pop() {
            if !seen.insert(t) {
                continue;
            }
            let w = tm.width(t) as usize;
            match tm.node(t) {
                Node::Sym(id) => syms.push((*id, tm.width(t))),
                Node::Load(m, a) => loads.push((t, *m, *a)),
                _ => {}
            }
            // Rough number of solver variables this term's circuit takes.
            if matches!(tm.node(t), Node::Mul(..) | Node::UDiv(..) | Node::SDiv(..)) {
                hard += 1;
            }
            size += match tm.node(t) {
                Node::Mul(..) | Node::UDiv(..) | Node::SDiv(..) => 2 * w * w,
                Node::Shl(..) | Node::LShr(..) | Node::AShr(..) => 6 * w,
                Node::Sum(ts, _) => 2 * w * ts.len(),
                Node::Load(..) => 16 * w,
                _ => w,
            };
            stack.extend(Self::children_of(tm.node(t)));
            if seen.len() > 200_000 {
                *cone = usize::MAX;
                return None;
            }
        }
        *cone = size;
        let rom = std::mem::take(&mut self.rom);
        let rom_byte = |addr: u64| -> Option<u8> {
            let addr = u32::try_from(addr).ok()?;
            rom.iter()
                .find_map(|(base, d)| d.get(addr.checked_sub(*base)? as usize).copied())
        };
        let mut found = None;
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
                        let base = tm.eval(a, &c.env, &mut c.memo);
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
                if tm.eval(a, &c.env, &mut c.memo) & 1 == 0 {
                    continue 'cands;
                }
            }
            if tm.eval(goal, &c.env, &mut c.memo) & 1 == 0 {
                found = Some((ci, c.env.clone()));
                break;
            }
        }
        // Nothing known fits: probe a few more pseudo-random assignments, sized by the cone.
        if found.is_none() && !syms.is_empty() && hard > 0 && self.probe_now() {
            // Multiplications and divisions are where the solver struggles to find models and
            // where evaluating is cheapest by comparison; elsewhere the solver is as quick.
            let probes = (200_000 / seen.len().max(1)).min(256) as u32;
            self.probe_tries += 1;
            self.probe_round = self.probe_round.wrapping_add(1);
            'probes: for k in 0..probes {
                let seed = SEEDS + self.probe_round.wrapping_mul(64).wrapping_add(k);
                let mut env = Env::default();
                for &(id, w) in &syms {
                    env.syms.insert(id, seed_value(seed, id, w));
                }
                let mut memo = HashMap::new();
                if !rom.is_empty() && !loads.is_empty() {
                    let mut stable = false;
                    for _ in 0..4 {
                        let mut changed = false;
                        for &(t, m, a) in &loads {
                            if m >= crate::sym::UNINIT_EPOCH {
                                continue;
                            }
                            let base = tm.eval(a, &env, &mut memo);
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
                    if tm.eval(a, &env, &mut memo) & 1 == 0 {
                        continue 'probes;
                    }
                }
                if tm.eval(goal, &env, &mut memo) & 1 == 0 {
                    self.rom = rom;
                    // Keep it: later queries on this path are likely to accept it too.  The
                    // symbols it does not mention read as zero from now on, consistently.
                    self.probe_hits += 1;
                    self.remember_with(env.clone(), memo);
                    return Some(env);
                }
            }
        }
        self.rom = rom;
        let (ci, env) = found?;
        // Most recently useful first.
        let c = self.cands.remove(ci);
        self.cands.insert(0, c);
        Some(env)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn valid(tm: &mut Terms, p: &mut Prover, g: T) -> bool {
        matches!(p.prove(tm, &[], g), Verdict::Proved)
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
            Verdict::Refuted(env) => assert_eq!(tm.eval(g, &env, &mut HashMap::new()), 0),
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
                    let mut memo = HashMap::new();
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
}
