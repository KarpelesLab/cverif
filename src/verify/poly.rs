//! Exact integer values of bit-vector terms, as polynomials over atoms (for `div64`).
//!
//! A term of the executor is a value modulo `2^w`.  `Conv::poly` gives, for a term `t` of
//! width w, a polynomial `P` over *atoms* with rational coefficients such that, on every input
//! that satisfies the path condition `pc`, the unsigned value of `t` (an integer in
//! `[0, 2^w)`) **equals** `P` evaluated at the values of the atoms.  An identity of such
//! polynomials (`P1 - P2 == 0` as polynomials) is then an identity of the integers, which no
//! product of unknowns needs a multiplier circuit to show: a product `q * d` is the same
//! monomial wherever it is formed.  What the polynomials do not settle is asked of the solver
//! (`Conv::zero`), with every product formed as a term.
//!
//! # Atoms
//!
//! * `Term(t)`: the value of the term t (an input, a quotient `udiv`, a count of leading zeros,
//!   a value read from memory, or any term the rules below do not take apart: an atom is only
//!   a name for a value, so treating any term as one is sound; it only knows less).
//! * `Pow2(t)`: `2^v` for the value v of the term t, where `v` is proved below the width of
//!   the shift it comes from.  Its exponent may be negative in a monomial (`2^-v`): the
//!   polynomials are Laurent polynomials in these atoms, `2^v * 2^-v == 1` being true of the
//!   integers (2^v is not zero).
//! * `Low(x, m)`: `x mod 2^m`, the low m bits of the term x, for m a constant or the value of a
//!   term (proved at most the width of x).
//!
//! # The rules (each is a theorem about the integers; a side condition is proved by the
//! solver under `pc`, and where it is neither proved nor refuted the caller is asked to split
//! the path condition on it: `Fail::Split`)
//!
//! * A constant is itself; `zext(x)` is x; `concat(h, l)` is `h * 2^wl + l`; `~x` is
//!   `2^w - 1 - x`; `sext(x)` is x where its sign bit is 0, `x + 2^w - 2^wx` where it is 1.
//! * `sum(c_i * t_i) + k` (mod 2^w): with `c_i = 2^j o_i`, `o_i` taken in the signed range of
//!   `w - j` bits, `c_i t_i == 2^j o_i (t_i mod 2^(w-j))` modulo 2^w; the integer
//!   `S = sum(2^j o_i (t_i mod 2^(w-j))) + k` is then congruent to the value, so the value is
//!   `S - m 2^w` for the one m with `m 2^w <= S < (m + 1) 2^w`, which is found from the bounds
//!   of the parts or proved.
//! * A product (a chain of factors, `Mul`) is the product of its factors where that product
//!   is below 2^w (then it does not wrap): from bounds of the factors (`ubound`, a bound proved
//!   by the solver, or for a quotient `udiv(a, b)` the lemma below), or because it is
//!   `udiv(a, b) * b`, which is at most a.
//! * `x mod 2^m` (`and` with a mask of low bits, `extract`, the bits a shift keeps) is x where
//!   `x < 2^m` is proved, else the atom `Low(x, m)`; `extract(x, lo, n)` is
//!   `((x mod 2^(lo+n)) - (x mod 2^lo)) / 2^lo`; `and` with any constant is the sum of its runs
//!   of ones, each such a difference.
//! * `x << s` (s below w, proved; 0 where s >= w is proved) is `(x mod 2^(w-s)) * 2^s`;
//!   `x >> s` is `(x - (x mod 2^s)) * 2^-s`; an arithmetic shift is the logical one where the
//!   sign bit is 0 and `~(~x >> s)` where it is 1.  `2^s` for an amount `s` whose polynomial is
//!   linear in atoms, `s = k + sum(c_i a_i)`, is `2^k prod(Pow2(a_i)^c_i)` (`2^(a + b) ==
//!   2^a 2^b`), else the atom `Pow2(s)`.
//! * `x | y` and `x ^ y` are `x + y` where `x & y == 0` is proved; a comparison or any 1-bit
//!   term is 0 or 1 as the path condition decides; `ite(c, a, b)` is a or b as it decides c.
//!
//! **The quotient lemma.**  For `q = floor(a / b)` (the ARM `udiv`, 0 for b = 0) and a constant
//! K: if `a < (K + 1) b` then `q <= K`.  (If b = 0 the premise is false.  Else `q b <= a <
//! (K + 1) b`, so `q < K + 1`.)  The premise is linear and proved by the solver.

use crate::bv::Verdict;
use crate::sym::Ctx;
use crate::term::{Node, T, mask};
use std::collections::{BTreeMap, HashMap};

/// A dyadic rational `n / 2^e` (n odd, or e == 0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Dy {
    n: i128,
    e: u32,
}

impl Dy {
    fn int(n: i128) -> Dy {
        Dy { n, e: 0 }
    }

    fn norm(mut self) -> Dy {
        if self.n == 0 {
            return Dy { n: 0, e: 0 };
        }
        while self.e > 0 && self.n & 1 == 0 {
            self.n >>= 1;
            self.e -= 1;
        }
        self
    }

    fn add(self, o: Dy) -> Option<Dy> {
        let e = self.e.max(o.e);
        let a = self.n.checked_mul(1i128.checked_shl(e - self.e)?)?;
        let b = o.n.checked_mul(1i128.checked_shl(e - o.e)?)?;
        Some(
            Dy {
                n: a.checked_add(b)?,
                e,
            }
            .norm(),
        )
    }

    fn mul(self, o: Dy) -> Option<Dy> {
        Some(
            Dy {
                n: self.n.checked_mul(o.n)?,
                e: self.e.checked_add(o.e)?,
            }
            .norm(),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Atom {
    Term(T),
    Pow2(T),
    /// Index into `Conv::lows`.
    Low(u32),
}

type Mono = Vec<(Atom, i32)>;

/// A Laurent polynomial over atoms with dyadic coefficients (see the module's documentation).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) struct Poly {
    terms: BTreeMap<Mono, Dy>,
}

impl Poly {
    pub(crate) fn konst(v: i128) -> Poly {
        let mut p = Poly::default();
        if v != 0 {
            p.terms.insert(Vec::new(), Dy::int(v));
        }
        p
    }

    pub(crate) fn atom(a: Atom) -> Poly {
        let mut p = Poly::default();
        p.terms.insert(vec![(a, 1)], Dy::int(1));
        p
    }

    pub(crate) fn is_zero(&self) -> bool {
        self.terms.is_empty()
    }

    /// The constant, if the polynomial is one.
    pub(crate) fn as_const(&self) -> Option<i128> {
        match self.terms.len() {
            0 => Some(0),
            1 => {
                let (m, c) = self.terms.iter().next()?;
                (m.is_empty() && c.e == 0).then_some(c.n)
            }
            _ => None,
        }
    }

    fn add_mono(&mut self, m: Mono, c: Dy) -> Option<()> {
        if c.n == 0 {
            return Some(());
        }
        match self.terms.get_mut(&m) {
            Some(x) => {
                let s = x.add(c)?;
                if s.n == 0 {
                    self.terms.remove(&m);
                } else {
                    *x = s;
                }
            }
            None => {
                self.terms.insert(m, c);
            }
        }
        Some(())
    }

    pub(crate) fn add(&self, o: &Poly) -> Option<Poly> {
        let mut p = self.clone();
        for (m, &c) in &o.terms {
            p.add_mono(m.clone(), c)?;
        }
        Some(p)
    }

    pub(crate) fn sub(&self, o: &Poly) -> Option<Poly> {
        self.add(&o.scale(Dy::int(-1))?)
    }

    fn scale(&self, c: Dy) -> Option<Poly> {
        let mut p = Poly::default();
        if c.n == 0 {
            return Some(p);
        }
        for (m, &x) in &self.terms {
            p.terms.insert(m.clone(), x.mul(c)?);
        }
        Some(p)
    }

    pub(crate) fn scale_int(&self, c: i128) -> Option<Poly> {
        self.scale(Dy::int(c))
    }

    /// `self * 2^k` (k may be negative).
    fn shift(&self, k: i32) -> Option<Poly> {
        let c = if k >= 0 {
            Dy::int(1i128.checked_shl(k as u32).filter(|_| k < 126)?)
        } else {
            Dy { n: 1, e: (-k) as u32 }
        };
        self.scale(c)
    }

    pub(crate) fn mul(&self, o: &Poly) -> Option<Poly> {
        let mut p = Poly::default();
        if self.terms.len() * o.terms.len() > 4096 {
            return None;
        }
        for (m1, &c1) in &self.terms {
            for (m2, &c2) in &o.terms {
                let mut m: BTreeMap<Atom, i32> = m1.iter().copied().collect();
                for &(a, e) in m2 {
                    let x = m.entry(a).or_insert(0);
                    *x = x.checked_add(e)?;
                }
                let m: Mono = m.into_iter().filter(|&(_, e)| e != 0).collect();
                p.add_mono(m, c1.mul(c2)?)?;
            }
        }
        Some(p)
    }

    /// `self` with every Pow2 atom's exponent negated where it is: the inverse of a product of
    /// powers of two (a monomial of Pow2 atoms with a coefficient a power of two).
    pub(crate) fn inverse_pow2(&self) -> Option<Poly> {
        if self.terms.len() != 1 {
            return None;
        }
        let (m, c) = self.terms.iter().next()?;
        if c.n.count_ones() != 1 || c.n < 0 || m.iter().any(|(a, _)| !matches!(a, Atom::Pow2(_))) {
            return None;
        }
        let k = c.n.trailing_zeros() as i32 - c.e as i32;
        let mut p = Poly::default();
        p.terms.insert(m.iter().map(|&(a, e)| (a, -e)).collect(), Dy::int(1));
        p.shift(-k)
    }

    pub(crate) fn atoms(&self) -> impl Iterator<Item = Atom> + '_ {
        self.terms.keys().flat_map(|m| m.iter().map(|&(a, _)| a))
    }
}

/// Why `Conv::poly` gave no polynomial.
#[derive(Debug)]
pub(crate) enum Fail {
    /// The value depends on a condition the path condition does not decide: ask again under
    /// the path condition and the condition, and under it and its negation.
    Split(T),
    No(String),
}

pub(crate) type R<X> = Result<X, Fail>;

fn no<X>(why: impl Into<String>) -> R<X> {
    Err(Fail::No(why.into()))
}

/// Facts of the quotients `q = udiv(a, b)` among the terms of `goal`: `b == 0` or
/// `a - q b < b` (32 bits; the ARM `udiv` gives the floor of the quotient, 0 for b = 0).  True
/// of every input, so sound to assume; they let the solver see the remainder's bound where
/// the product is formed in another order than the divider's own (`r0 + r2 q` for a divisor
/// `-r2`).
pub(crate) fn quotient_facts(ctx: &mut Ctx, goal: T) -> Vec<T> {
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![goal];
    let mut found = Vec::new();
    while let Some(x) = stack.pop() {
        if !seen.insert(x) || seen.len() > 20_000 {
            continue;
        }
        let node = ctx.tm.node(x).clone();
        if let Node::UDiv(a, b) = node
            && ctx.tm.width(x) <= 32
        {
            found.push((x, a, b));
        }
        stack.extend(crate::bv::Prover::children_of(&node));
    }
    let mut out = Vec::new();
    for (q, a, b) in found {
        let w = ctx.tm.width(q);
        let z = ctx.tm.konst(w, 0);
        let bz = ctx.tm.eq(b, z);
        let p = ctx.tm.mul(q, b);
        let r = ctx.tm.sub(a, p);
        let lt = ctx.tm.ult(r, b);
        out.push(ctx.tm.or(bz, lt));
    }
    out
}

/// The inputs (`Sym` nodes) in the term `t`.
fn syms_of(ctx: &Ctx, t: T) -> std::collections::HashSet<T> {
    let mut seen = std::collections::HashSet::new();
    let mut out = std::collections::HashSet::new();
    let mut stack = vec![t];
    while let Some(x) = stack.pop() {
        if !seen.insert(x) {
            continue;
        }
        let node = ctx.tm.node(x);
        if matches!(node, Node::Sym(_)) {
            out.insert(x);
        }
        stack.extend(crate::bv::Prover::children_of(node));
    }
    out
}

/// The bit length of `v` (0 for 0).
fn bits(v: u128) -> u32 {
    128 - v.leading_zeros()
}

/// Polynomials of terms under one path condition (see the module's documentation).
pub(crate) struct Conv<'a> {
    pub(crate) ctx: &'a mut Ctx,
    pub(crate) pc: Vec<T>,
    memo: HashMap<T, Poly>,
    /// Inputs the path condition says are equal to a term of other inputs (see `new`): their
    /// polynomial is that term's.
    alias: HashMap<T, T>,
    /// `Low` atoms: (x, m, the term of `x mod 2^m`).
    lows: Vec<(T, Poly, T)>,
    asked: HashMap<T, bool>,
    pub(crate) queries: u32,
}

impl<'a> Conv<'a> {
    pub(crate) fn new(ctx: &'a mut Ctx, pc: Vec<T>) -> Conv<'a> {
        // (A term the path condition says is a constant, `t == c` among its conditions, is
        // that constant.)
        let mut memo = HashMap::new();
        let mut alias: HashMap<T, T> = HashMap::new();
        let mut used = std::collections::HashSet::new();
        for &c in &pc {
            if let Node::Eq(a, b) = *ctx.tm.node(c) {
                let diff = ctx.tm.sub(a, b);
                let (ts, k) = ctx.tm.linear(diff);
                let w = ctx.tm.width(diff);
                // `x - y == 0` for inputs x, y.
                let strip = |t: T| match *ctx.tm.node(t) {
                    Node::ZExt(x) => x,
                    _ => t,
                };
                if k == 0
                    && let [(x, cx), (y, cy)] = ts[..]
                    && cx.wrapping_add(cy) & mask(w) == 0
                    && (cx == 1 || cy == 1)
                    && let (x, y) = (strip(x), strip(y))
                    && matches!(ctx.tm.node(x), Node::Sym(_))
                    && matches!(ctx.tm.node(y), Node::Sym(_))
                {
                    let (keep, other) = if x < y { (x, y) } else { (y, x) };
                    if !memo.contains_key(&keep) {
                        memo.insert(other, Poly::atom(Atom::Term(keep)));
                    }
                    continue;
                }
                // `cy y + sum(c_i x_i) + k == 0` (mod 2^w) with y an input of the width w and
                // `cy = ±1`: y's value is that of the term `-cy (sum(c_i x_i) + k)` (mod 2^w),
                // which is congruent to it and, as y's, in `[0, 2^w)`.  (A divisor `-y` equal
                // to a dividend's high word x: `x + y == 0`; a divisor's word y equal to the
                // high word of a dividend's magnitude.)
                if ts.len() >= 2 && ts.len() <= 4 {
                    let pick = ts.iter().position(|&(y, cy)| {
                        (cy == 1 || cy == mask(w))
                            && ctx.tm.width(y) == w
                            && matches!(ctx.tm.node(y), Node::Sym(_))
                            && !alias.contains_key(&y)
                            && !used.contains(&y)
                            && !memo.contains_key(&y)
                    });
                    if let Some(i) = pick {
                        let (y, cy) = ts[i];
                        let f = cy.wrapping_neg() & mask(w);
                        let rest: Vec<(T, u64)> = (ts.iter().enumerate())
                            .filter(|&(j, _)| j != i)
                            .map(|(_, &(x, c))| (x, c.wrapping_mul(f) & mask(w)))
                            .collect();
                        let v = ctx.tm.mk_sum(w, rest, k.wrapping_mul(f) & mask(w));
                        // (No chains: the term has no aliased input, nor y; an aliased
                        // input is then in no alias's term.)
                        let inputs = syms_of(ctx, v);
                        if !inputs.contains(&y) && inputs.iter().all(|x| !alias.contains_key(x)) {
                            used.extend(inputs);
                            alias.insert(y, v);
                            continue;
                        }
                    }
                }
                match (ctx.tm.as_const(a), ctx.tm.as_const(b)) {
                    (Some(v), None) => drop(memo.insert(b, Poly::konst(v as i128))),
                    (None, Some(v)) => drop(memo.insert(a, Poly::konst(v as i128))),
                    // (Two inputs said equal: one stands for both.)
                    (None, None)
                        if matches!(ctx.tm.node(a), Node::Sym(_)) && matches!(ctx.tm.node(b), Node::Sym(_)) =>
                    {
                        let (keep, other) = if a < b { (a, b) } else { (b, a) };
                        if !memo.contains_key(&keep) {
                            memo.insert(other, Poly::atom(Atom::Term(keep)));
                        }
                    }
                    _ => {}
                }
            }
        }
        Conv {
            ctx,
            pc,
            memo,
            alias,
            lows: Vec::new(),
            asked: HashMap::new(),
            queries: 0,
        }
    }

    /// Is `goal` proved under the path condition?
    pub(crate) fn holds(&mut self, goal: T) -> bool {
        if self.ctx.tm.is_true(goal) {
            return true;
        }
        if self.ctx.tm.is_false(goal) {
            return false;
        }
        if let Some(&v) = self.asked.get(&goal) {
            return v;
        }
        self.queries += 1;
        let mut pc = self.pc.clone();
        pc.extend(quotient_facts(self.ctx, goal));
        let v = matches!(self.ctx.prove_in("div64", &pc, goal), Verdict::Proved);
        if std::env::var_os("CVERIF_DEBUG_DIV64_Q").is_some() {
            eprintln!(
                "div64: {} {}",
                if v { "proved" } else { "not proved" },
                self.ctx.tm.show(goal).chars().take(300).collect::<String>()
            );
        }
        self.asked.insert(goal, v);
        v
    }

    /// The truth of the 1-bit term `c` under the path condition, or a split on it.
    pub(crate) fn decide(&mut self, c: T) -> R<bool> {
        if self.holds(c) {
            return Ok(true);
        }
        let n = self.ctx.tm.not(c);
        if self.holds(n) {
            return Ok(false);
        }
        Err(Fail::Split(c))
    }

    fn ub(&self, t: T) -> u128 {
        match *self.ctx.tm.node(t) {
            Node::Clz(_) => self.ctx.tm.width(t) as u128,
            _ => self.ctx.tm.ubound(t, 0) as u128,
        }
    }

    /// An upper bound of the value of the atom.
    fn atom_ub(&self, a: Atom) -> u128 {
        match a {
            Atom::Term(t) => self.ub(t),
            Atom::Pow2(t) => {
                let b = self.ub(t);
                if b >= 127 { u128::MAX } else { 1u128 << b }
            }
            Atom::Low(i) => {
                let (x, m, _) = &self.lows[i as usize];
                let cap = m.as_const().and_then(|m| u32::try_from(m).ok()).filter(|&m| m < 127);
                let x = self.ub(*x);
                match cap {
                    Some(m) => x.min((1u128 << m) - 1),
                    None => x,
                }
            }
        }
    }

    /// The term of an atom, 64 bits wide.
    fn atom_term(&mut self, a: Atom) -> T {
        let tm = &mut self.ctx.tm;
        match a {
            Atom::Term(t) => tm.zext(t, 64),
            Atom::Pow2(t) => {
                let one = tm.konst(64, 1);
                let s = tm.resize(t, 64, false);
                tm.shl(one, s)
            }
            Atom::Low(i) => {
                let t = self.lows[i as usize].2;
                tm.zext(t, 64)
            }
        }
    }

    /// An upper bound of the bit length of the absolute value of `p` (an integer polynomial
    /// with no negative exponent), from the atoms' bounds.
    fn magnitude_bits(&self, p: &Poly) -> Option<u32> {
        let mut most = 0u32;
        for (m, c) in &p.terms {
            if c.e != 0 {
                return None;
            }
            let mut b = bits(c.n.unsigned_abs());
            for &(a, e) in m {
                if e < 0 {
                    return None;
                }
                b = b.checked_add(bits(self.atom_ub(a)).checked_mul(e as u32)?)?;
            }
            most = most.max(b);
        }
        Some(most + bits(p.terms.len() as u128))
    }

    /// Is the polynomial zero on every input of the path condition?  Literally, or as asked
    /// of the solver: the denominators and negative exponents are multiplied out (by a
    /// non-zero factor), and where the result is below 2^63 in absolute value (from the
    /// atoms' bounds), it is zero exactly where it is zero modulo 2^64, which is asked with
    /// the products formed as terms.
    /// Is the polynomial zero on every input of the path condition?  Literally, or as asked
    /// of the solver (see `int_zero`, `limbs_zero`); and where the solver is not asked about the whole (too large, or not proved),
    /// grouped: with the atoms of `coef` (terms) and the powers of two taken as coefficients,
    /// every monomial is a coefficient monomial times at most one other atom; the polynomial
    /// is zero where, for each coefficient monomial, the linear form of the other atoms it
    /// multiplies is zero (a sufficient condition), each asked of the solver.
    pub(crate) fn zero_with(&mut self, p: &Poly, coef: &[T]) -> R<bool> {
        if p.is_zero() {
            return Ok(true);
        }
        let fixed = self.fix_constants(p)?;
        let p = &fixed;
        if p.is_zero() {
            return Ok(true);
        }
        let e = p.terms.values().map(|c| c.e).max().unwrap_or(0);
        let mut neg: BTreeMap<Atom, i32> = BTreeMap::new();
        for m in p.terms.keys() {
            for &(a, x) in m {
                if x < 0 {
                    let n = neg.entry(a).or_insert(0);
                    *n = (*n).max(-x);
                }
            }
        }
        let mut f = Poly::konst(1)
            .shift(e as i32)
            .ok_or_else(|| Fail::No("overflow".into()))?;
        for (&a, &n) in &neg {
            let mut x = Poly::default();
            x.terms.insert(vec![(a, n)], Dy::int(1));
            f = f.mul(&x).ok_or_else(|| Fail::No("overflow".into()))?;
        }
        let q = p.mul(&f).ok_or_else(|| Fail::No("overflow".into()))?;
        if self.magnitude_bits(&q).is_some_and(|b| b <= 62) && self.int_zero(&q) {
            return Ok(true);
        }
        if self.limbs_zero(&q) {
            return Ok(true);
        }
        if coef.is_empty() {
            return Ok(false);
        }
        // Grouped by coefficient monomial.
        let is_coef = |a: &Atom| match a {
            Atom::Pow2(_) => true,
            Atom::Term(t) => coef.contains(t),
            Atom::Low(_) => false,
        };
        let mut groups: BTreeMap<Mono, Poly> = BTreeMap::new();
        for (m, &c) in &q.terms {
            let (cm, lm): (Mono, Mono) = m.iter().copied().partition(|(a, _)| is_coef(a));
            if lm.len() > 1 || lm.iter().any(|&(_, e)| e != 1) {
                return no("a residual not linear in its unknowns");
            }
            groups
                .entry(cm)
                .or_default()
                .add_mono(lm, c)
                .ok_or_else(|| Fail::No("overflow".into()))?;
        }
        for (cm, g) in &groups {
            if g.is_zero() {
                continue;
            }
            let small = self.magnitude_bits(g).is_some_and(|b| b <= 62);
            if !(small && self.int_zero(g)) && !self.limbs_zero(g) {
                // (A coefficient monomial with an atom that is zero on this path: the group
                // is zero whatever its form.)
                let mut vanishes = false;
                for &(a, _) in cm {
                    if matches!(a, Atom::Pow2(_)) {
                        continue;
                    }
                    let at = self.atom_term(a);
                    let z = self.ctx.tm.konst(64, 0);
                    let g0 = self.ctx.tm.eq(at, z);
                    if self.holds(g0) {
                        vanishes = true;
                        break;
                    }
                }
                if vanishes {
                    continue;
                }
                if std::env::var_os("CVERIF_DEBUG_DIV64").is_some() {
                    eprintln!("div64: group not zero: {g:?}");
                    for a in g.atoms() {
                        let t = self.atom_term(a);
                        eprintln!(
                            "    {a:?} = {}",
                            self.ctx.tm.show(t).chars().take(300).collect::<String>()
                        );
                    }
                }
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// `p` with every atom the path condition fixes (proved equal to its value in a model)
    /// replaced by that constant.
    fn fix_constants(&mut self, p: &Poly) -> R<Poly> {
        let syms: Vec<T> = (p.atoms())
            .filter_map(|a| match a {
                Atom::Term(t) => Some(t),
                _ => None,
            })
            .collect::<std::collections::BTreeSet<T>>()
            .into_iter()
            .collect();
        if syms.is_empty() || syms.len() > 16 {
            return Ok(p.clone());
        }
        let f = self.ctx.tm.fals();
        let pc = self.pc.clone();
        let Verdict::Refuted(env) = self.ctx.prove_in("div64", &pc, f) else {
            return Ok(p.clone());
        };
        let mut out = p.clone();
        for t in syms {
            let v = self.ctx.tm.eval(t, &env, &mut HashMap::new());
            let w = self.ctx.tm.width(t);
            let k = self.ctx.tm.konst(w, v);
            let g = self.ctx.tm.eq(t, k);
            if !self.holds(g) {
                continue;
            }
            let mut next = Poly::default();
            for (m, &c) in &out.terms {
                let e = m.iter().find(|x| x.0 == Atom::Term(t)).map_or(0, |x| x.1);
                let rest: Mono = m.iter().copied().filter(|x| x.0 != Atom::Term(t)).collect();
                let mut c2 = c;
                for _ in 0..e {
                    c2 = c2.mul(Dy::int(v as i128)).ok_or_else(|| Fail::No("overflow".into()))?;
                }
                next.add_mono(rest, c2).ok_or_else(|| Fail::No("overflow".into()))?;
            }
            out = next;
        }
        Ok(out)
    }

    /// Is the integer polynomial (no negative exponent, below 2^62 in absolute value) zero
    /// on every input of the path condition?  Asked modulo 2^64, which it is equal to zero
    /// exactly where it is zero.
    fn int_zero(&mut self, q: &Poly) -> bool {
        let mut sum = self.ctx.tm.konst(64, 0);
        for (m, c) in &q.terms {
            let mut v = self.ctx.tm.konst(64, c.n as u64);
            for &(a, x) in m {
                let at = self.atom_term(a);
                for _ in 0..x {
                    v = self.ctx.tm.mul(v, at);
                }
            }
            sum = self.ctx.tm.add(sum, v);
        }
        let z = self.ctx.tm.konst(64, 0);
        let g = self.ctx.tm.eq(sum, z);
        self.holds(g)
    }

    /// An exact term (64 bits) of the value of a monomial's product of atoms: where the
    /// atoms' bounds keep it below 2^64, or a power of two times one atom that the solver
    /// proves does not lose bits.  None otherwise.
    fn mono_term(&mut self, m: &Mono) -> Option<T> {
        let mut v = self.ctx.tm.konst(64, 1);
        let mut ub: u128 = 1;
        for &(a, x) in m {
            if x < 0 {
                return None;
            }
            let at = self.atom_term(a);
            for _ in 0..x {
                v = self.ctx.tm.mul(v, at);
                ub = ub.saturating_mul(self.atom_ub(a));
            }
        }
        if ub < 1 << 64 {
            return Some(v);
        }
        // (A power of two alone, of an exponent proved below 64.)
        if let [(Atom::Pow2(s), 1)] = m[..] {
            let st = self.ctx.tm.resize(s, 64, false);
            let lim = self.ctx.tm.konst(64, 64);
            let small = self.ctx.tm.ult(st, lim);
            if self.holds(small) {
                return Some(v);
            }
        }
        if let [(Atom::Pow2(s), 1), (x, 1)] | [(x, 1), (Atom::Pow2(s), 1)] = m[..] {
            let xt = self.atom_term(x);
            let st = self.ctx.tm.resize(s, 64, false);
            let up = self.ctx.tm.shl(xt, st);
            let back = self.ctx.tm.lshr(up, st);
            let ok = self.ctx.tm.eq(back, xt);
            let lim = self.ctx.tm.konst(64, 64);
            let small = self.ctx.tm.ult(st, lim);
            let g = self.ctx.tm.and(ok, small);
            if self.holds(g) {
                return Some(up);
            }
        }
        None
    }

    /// Is the integer polynomial zero on every input of the path condition, computed exactly
    /// in limbs of 16 bits (`limbs_below` with b = 0)?
    fn limbs_zero(&mut self, q: &Poly) -> bool {
        self.limbs_below(q, 0)
    }

    /// Is the value of the integer polynomial in `[0, 2^b)` on every input of the path
    /// condition, computed exactly in limbs of 16 bits?  Each monomial `c * V` (V an exact
    /// 64-bit term, see `mono_term`) with c and V split into 16-bit limbs (c's signed) adds
    /// `c_k v_m` at level `k + m`.  With the carries passed up (arithmetic shifts, so a
    /// negative value leaves a negative carry), the value is `sum(l_i 2^(16 i)) + C 2^(16 L)`
    /// with every l_i the low 16 bits of its level, in `[0, 2^16)`, and C the last carry: it
    /// is in `[0, 2^b)` exactly where C is zero and every bit of the l_i at or above b is
    /// zero.  Every level sum is far below 2^63, so the 64-bit terms compute them exactly.
    fn limbs_below(&mut self, q: &Poly, b: u32) -> bool {
        const LEVELS: usize = 12;
        if q.terms.len() > 16 {
            return false;
        }
        let mut levels: Vec<T> = (0..LEVELS).map(|_| self.ctx.tm.konst(64, 0)).collect();
        for (m, c) in &q.terms {
            if c.e != 0 {
                return false;
            }
            // c in limbs of 16 bits, signed.
            let mut cl = Vec::new();
            let mut rest = c.n;
            while rest != 0 {
                let mut d = rest & 0xffff;
                if d >= 0x8000 {
                    d -= 0x1_0000;
                }
                cl.push(d);
                rest = (rest - d) >> 16;
                if cl.len() > 8 {
                    return false;
                }
            }
            let Some(v) = self.mono_term(m) else { return false };
            let limbs: Vec<T> = (0..4)
                .map(|i| {
                    let e = self.ctx.tm.extract(v, 16 * i, 16);
                    self.ctx.tm.zext(e, 64)
                })
                .collect();
            for (k, &d) in cl.iter().enumerate() {
                if d == 0 {
                    continue;
                }
                for (mi, &l) in limbs.iter().enumerate() {
                    if k + mi >= LEVELS {
                        return false;
                    }
                    let part = self.ctx.tm.scale(l, d as u64);
                    levels[k + mi] = self.ctx.tm.add(levels[k + mi], part);
                }
            }
        }
        let mut goal = self.ctx.tm.tru();
        let mut carry = self.ctx.tm.konst(64, 0);
        let sixteen = self.ctx.tm.konst(64, 16);
        for (i, &l) in levels.iter().enumerate() {
            let c = self.ctx.tm.add(l, carry);
            // (The bits of this level at or above b: all 16 above it, none below it.)
            let from = b.saturating_sub(16 * i as u32);
            if from < 16 {
                let high = self.ctx.tm.extract(c, from as u8, 16 - from as u8);
                let z = self.ctx.tm.konst(16 - from as u8, 0);
                let ok = self.ctx.tm.eq(high, z);
                goal = self.ctx.tm.and(goal, ok);
            }
            carry = self.ctx.tm.ashr(c, sixteen);
        }
        let z = self.ctx.tm.konst(64, 0);
        let done = self.ctx.tm.eq(carry, z);
        goal = self.ctx.tm.and(goal, done);
        self.holds(goal)
    }

    /// The polynomial of `t` (see the module's documentation).
    pub(crate) fn poly(&mut self, t: T) -> R<Poly> {
        if let Some(p) = self.memo.get(&t) {
            return Ok(p.clone());
        }
        if let Some(&v) = self.alias.get(&t) {
            let p = self.poly(v)?;
            self.memo.insert(t, p.clone());
            return Ok(p);
        }
        let p = match self.poly_of(t) {
            Err(Fail::No(why)) => match self.widened(t)? {
                Some(p) => p,
                None => {
                    if std::env::var_os("CVERIF_DEBUG_DIV64").is_some() {
                        eprintln!(
                            "div64: ({why}) for {}",
                            self.ctx.tm.show(t).chars().take(200).collect::<String>()
                        );
                    }
                    return Err(Fail::No(why));
                }
            },
            r => r?,
        };
        // (A value with the low bits of a product among its atoms, which relate to nothing
        // else: by congruence instead where that gives one without them.)
        let p = if self.low_of_product(&p) && matches!(self.ctx.tm.node(t), Node::Sum(..)) {
            match self.congruent(t) {
                Ok(Some(q)) if !self.low_of_product(&q) => q,
                Err(Fail::Split(c)) => return Err(Fail::Split(c)),
                _ => p,
            }
        } else {
            p
        };
        self.memo.insert(t, p.clone());
        Ok(p)
    }

    /// Has `p` the low bits of a product as an atom?
    fn low_of_product(&self, p: &Poly) -> bool {
        p.atoms().any(|a| match a {
            Atom::Low(i) => matches!(self.ctx.tm.node(self.lows[i as usize].0), Node::Mul(..)),
            _ => false,
        })
    }

    /// The value of a narrow sum or product computed modulo 2^n with products that may
    /// wrap (a remainder formed in the low bits only, as `x - q d` taken modulo 2^16): `y`,
    /// the same term formed wider (`widen`), is congruent to it modulo 2^n (the low n bits of
    /// sums and products depend only on the low n bits of their operands); where y's exact
    /// value is known and proved below 2^n, it is the value.
    fn widened(&mut self, t: T) -> R<Option<Poly>> {
        let n = self.ctx.tm.width(t);
        if n >= 64 || !matches!(self.ctx.tm.node(t), Node::Sum(..) | Node::Mul(..)) {
            return Ok(None);
        }
        let w = if n < 32 { 32 } else { 64 };
        if let Some(y) = self.widen(t, w, 0)
            && y != t
        {
            let lim = self.ctx.tm.konst(w, 1u64 << n);
            let g = self.ctx.tm.ult(y, lim);
            if self.holds(g) {
                match self.poly(y) {
                    Ok(p) => return Ok(Some(p)),
                    Err(Fail::Split(c)) => return Err(Fail::Split(c)),
                    Err(Fail::No(_)) => {}
                }
            }
        }
        let r = self.congruent(t);
        if !matches!(r, Ok(Some(_))) && std::env::var_os("CVERIF_DEBUG_DIV64").is_some() {
            eprintln!(
                "div64: no exact value ({:?}) for {}",
                r.as_ref().err(),
                self.ctx.tm.show(t).chars().take(300).collect::<String>()
            );
        }
        match r {
            Err(Fail::No(_)) => Ok(None),
            r => r,
        }
    }

    /// The value of the narrow term `t` (width n) by congruence and range (see `widened`):
    /// `pm(t, n)` is congruent to it modulo 2^n; each product `q b` of a quotient
    /// `q = udiv(a, b)` and its divisor is written `a - R` with R the remainder `a - q b`
    /// (an identity), and every coefficient that is an integer is taken modulo 2^n (the
    /// difference is 2^n times a polynomial with integer values: the atoms are integers).
    /// The polynomial P so made is congruent to t's value modulo 2^n; where P is proved to
    /// lie in `[0, 2^n)`, as the value does, it is the value.  (With R put back as `a - q b`.)
    ///
    /// The dividend a in `a - R` is a's exact polynomial, and where that leaves no candidate
    /// in range, `pm_node(a, n)` (congruent to a modulo 2^n, formed as t's own parts are, so that
    /// the parts t and a share cancel), in the monomials `c q v rest` with c an integer and
    /// rest no negative exponent: `c rest (a - a')` is then a multiple of 2^n for a' congruent
    /// to a, so the result stays congruent to t's value.
    fn congruent(&mut self, t: T) -> R<Option<Poly>> {
        match self.congruent_as(t, false)? {
            Some(p) => Ok(Some(p)),
            None => self.congruent_as(t, true),
        }
    }

    fn congruent_as(&mut self, t: T, alt: bool) -> R<Option<Poly>> {
        let n = self.ctx.tm.width(t) as u32;
        let p = self.pm_node(t, n)?;
        // The quotients and their remainders.
        let mut rems: Vec<(T, T, T, T)> = Vec::new();
        for a in p.atoms() {
            if let Atom::Term(q) = a
                && let Node::UDiv(x, b) = *self.ctx.tm.node(q)
                && !rems.iter().any(|r| r.0 == q)
            {
                let prod = self.ctx.tm.mul(q, b);
                let r = self.ctx.tm.sub(x, prod);
                rems.push((q, x, b, r));
            }
        }
        let mut cur = p;
        // (Until no product of a quotient and its divisor is left: the dividend of one may
        // hold another's.)
        for _round in 0..6 {
            let before = cur.clone();
            for &(q, x, b, r) in &rems {
                let wx = self.ctx.tm.width(x) as u32;
                let alt = alt && n <= wx;
                let px = if !alt {
                    self.poly(x)?
                } else if matches!(self.ctx.tm.node(x), Node::Sum(..) | Node::Mul(..)) {
                    self.pm_node(x, n)?
                } else {
                    self.pm(x, n)?
                };
                // The divisor's value `c0 + c1 v` (v an atom, c1 = ±1): then
                // `q v = c1 (q b - c0 q) = c1 ((x - R) - c0 q)`.
                let pb = self.poly(b)?;
                let mut lin = None;
                if pb.terms.len() <= 2 {
                    let c0 = pb.terms.get(&Vec::new()).copied().unwrap_or(Dy::int(0));
                    let rest: Vec<_> = pb.terms.iter().filter(|t| !t.0.is_empty()).collect();
                    if let [(m1, c1)] = rest[..]
                        && let [(v, 1)] = m1[..]
                        && c0.e == 0
                        && c1.e == 0
                        && (c1.n == 1 || c1.n == -1)
                    {
                        lin = Some((v, c0.n, c1.n));
                    }
                }
                let Some((v, c0, c1)) = lin else { continue };
                let xr = Self::ovf(px.sub(&Poly::atom(Atom::Term(r))))?;
                let c0q = Self::ovf(Poly::atom(Atom::Term(q)).scale_int(c0))?;
                let qv = Self::ovf(xr.sub(&c0q).and_then(|e| e.scale_int(c1)))?;
                let mut out = Poly::default();
                for (m, &c) in &cur.terms {
                    let has = |a: Atom| m.iter().find(|x| x.0 == a).map_or(0, |x| x.1);
                    let integral = c.e == 0 && m.iter().all(|&(_, e)| e > 0);
                    if has(Atom::Term(q)) >= 1 && has(v) >= 1 && (!alt || integral) {
                        // c * q * v * rest  ->  c * qv * rest
                        let mut rest: BTreeMap<Atom, i32> = m.iter().copied().collect();
                        for a in [Atom::Term(q), v] {
                            let e = rest.get_mut(&a).expect("present");
                            *e -= 1;
                            if *e == 0 {
                                rest.remove(&a);
                            }
                        }
                        let mut rp = Poly::default();
                        rp.terms.insert(rest.into_iter().collect(), c);
                        out = Self::ovf(out.add(&Self::ovf(rp.mul(&qv))?))?;
                    } else {
                        out.add_mono(m.clone(), c).ok_or_else(|| Fail::No("overflow".into()))?;
                    }
                }
                cur = out;
            }
            if cur == before {
                break;
            }
        }
        // Coefficients modulo 2^n (integers, on monomials with no negative exponent).
        let wm = 1i128 << n;
        let mut red = Poly::default();
        for (m, &c) in &cur.terms {
            let c = if c.e == 0 && m.iter().all(|&(_, e)| e > 0) {
                let mut v = c.n.rem_euclid(wm);
                if v > wm / 2 {
                    v -= wm;
                }
                Dy::int(v)
            } else {
                c
            };
            red.add_mono(m.clone(), c).ok_or_else(|| Fail::No("overflow".into()))?;
        }
        // In range?  (P, else `P + 2^n` or `P - 2^n`, congruent to it: the value is the one
        // of them proved in `[0, 2^n)`.)
        let mut found = None;
        for m in [0i128, 1, -1] {
            let cand = Self::ovf(red.add(&Poly::konst(m << n)))?;
            if self.in_range(&cand, n)? {
                found = Some(cand);
                break;
            }
        }
        let Some(red) = found else {
            if std::env::var_os("CVERIF_DEBUG_DIV64").is_some() {
                eprintln!("div64: congruent candidate not in range: {red:?}");
                for a in red.atoms().collect::<Vec<_>>() {
                    let t = self.atom_term(a);
                    eprintln!(
                        "    {a:?} = {}",
                        self.ctx.tm.show(t).chars().take(300).collect::<String>()
                    );
                }
            }
            return Ok(None);
        };
        // The remainders put back.
        let mut out = red;
        for &(q, x, b, r) in &rems {
            let (px, pq, pb) = (self.poly(x)?, self.poly(q)?, self.poly(b)?);
            let exact = Self::ovf(pq.mul(&pb).and_then(|qb| px.sub(&qb)))?;
            let mut next = Poly::default();
            for (m, &c) in &out.terms {
                let e = m.iter().find(|x| x.0 == Atom::Term(r)).map_or(0, |x| x.1);
                if e == 0 {
                    next.add_mono(m.clone(), c).ok_or_else(|| Fail::No("overflow".into()))?;
                    continue;
                }
                let rest: Mono = m.iter().copied().filter(|x| x.0 != Atom::Term(r)).collect();
                let mut rp = Poly::default();
                rp.terms.insert(rest, c);
                for _ in 0..e {
                    rp = Self::ovf(rp.mul(&exact))?;
                }
                next = Self::ovf(next.add(&rp))?;
            }
            out = next;
        }
        Ok(Some(out))
    }

    /// Is the value of the polynomial in `[0, 2^n)` on every input of the path condition?
    /// Asked of `2^e P`, an integer polynomial, in `[0, 2^(n + e))`, for the largest
    /// denominator 2^e of P's coefficients (a part `x >> k` of a sum is `(x - x mod 2^k)
    /// 2^-k`): as a 64-bit term where its atoms' bounds keep it below 2^62 in absolute value
    /// (a negative value is then at least 2^63 as an unsigned one), else in limbs.
    fn in_range(&mut self, p: &Poly, n: u32) -> R<bool> {
        let e = p.terms.values().map(|c| c.e).max().unwrap_or(0);
        if p.terms.keys().any(|m| m.iter().any(|&(_, x)| x < 0)) || n + e > 120 {
            return Ok(false);
        }
        let scaled = Self::ovf(p.shift(e as i32))?;
        Ok(if self.magnitude_bits(&scaled).is_some_and(|b| b <= 62) && n + e < 63 {
            let mut sum = self.ctx.tm.konst(64, 0);
            for (m, c) in &scaled.terms {
                let mut v = self.ctx.tm.konst(64, c.n as u64);
                for &(a, x) in m {
                    let at = self.atom_term(a);
                    for _ in 0..x {
                        v = self.ctx.tm.mul(v, at);
                    }
                }
                sum = self.ctx.tm.add(sum, v);
            }
            let lim = self.ctx.tm.konst(64, 1u64 << (n + e));
            let g = self.ctx.tm.ult(sum, lim);
            self.holds(g)
        } else {
            self.limbs_below(&scaled, n + e)
        })
    }

    /// A polynomial congruent to the value of `t` modulo 2^k (k at most its width), by the
    /// structure of t's node: sums and products modulo 2^k depend only on their operands
    /// modulo 2^k.
    fn pm_node(&mut self, t: T, k: u32) -> R<Poly> {
        let node = self.ctx.tm.node(t).clone();
        let w = self.ctx.tm.width(t);
        match node {
            Node::Sum(ts, c0) => {
                let mut p = Poly::konst(c0 as i128);
                for &(x, c) in ts.iter() {
                    let c = c & mask(w);
                    if c == 0 {
                        continue;
                    }
                    let j = c.trailing_zeros();
                    if j >= k {
                        continue;
                    }
                    let px = self.pm(x, k - j)?;
                    let c = crate::term::sext64(c, w) as i128;
                    p = Self::ovf(px.scale_int(c).and_then(|v| p.add(&v)))?;
                }
                Ok(p)
            }
            Node::Mul(..) => {
                let mut fs = Vec::new();
                let mut stack = vec![t];
                while let Some(x) = stack.pop() {
                    match *self.ctx.tm.node(x) {
                        Node::Mul(a, b) => stack.extend([a, b]),
                        _ => fs.push(x),
                    }
                }
                let mut p = Poly::konst(1);
                for f in fs {
                    let pf = self.pm(f, k)?;
                    p = Self::ovf(p.mul(&pf))?;
                }
                Ok(p)
            }
            _ => self.poly(t),
        }
    }

    /// `pm_node` for an operand: also through extensions, low parts and concatenations.
    fn pm(&mut self, t: T, k: u32) -> R<Poly> {
        let node = self.ctx.tm.node(t).clone();
        match node {
            Node::ZExt(x) if k <= self.ctx.tm.width(x) as u32 => self.pm(x, k),
            Node::Extract(x, 0) => self.pm(x, k.min(self.ctx.tm.width(x) as u32)),
            Node::Concat(h, l) => {
                let wl = self.ctx.tm.width(l) as u32;
                if k <= wl {
                    self.pm(l, k)
                } else {
                    let ph = self.pm(h, k - wl)?;
                    let pl = self.poly(l)?;
                    Self::ovf(ph.shift(wl as i32).and_then(|p| p.add(&pl)))
                }
            }
            Node::Sum(..) | Node::Mul(..) => match self.poly(t) {
                Ok(p) => Ok(p),
                Err(Fail::No(_)) => self.pm_node(t, k),
                Err(e) => Err(e),
            },
            _ => self.poly(t),
        }
    }

    /// `t` (of width n) formed again at width `w`, congruent to it modulo 2^n: the low parts
    /// of wider terms taken whole, sums and products of the parts so formed.
    fn widen(&mut self, t: T, w: u8, depth: u32) -> Option<T> {
        let n = self.ctx.tm.width(t);
        if depth > 8 {
            return None;
        }
        let node = self.ctx.tm.node(t).clone();
        Some(match node {
            Node::Extract(x, 0) if self.ctx.tm.width(x) <= w => self.ctx.tm.zext(x, w),
            Node::ZExt(x) => {
                let x = self.widen(x, w, depth + 1)?;
                self.ctx.tm.resize(x, w, false)
            }
            Node::Sum(ts, k) => {
                let mut acc = self.ctx.tm.konst(w, crate::term::sext64(k, n) as u64);
                for &(x, c) in ts.iter() {
                    let xw = self.widen(x, w, depth + 1)?;
                    let v = self.ctx.tm.scale(xw, crate::term::sext64(c, n) as u64);
                    acc = self.ctx.tm.add(acc, v);
                }
                acc
            }
            Node::Mul(a, b) => {
                let (aw, bw) = (self.widen(a, w, depth + 1)?, self.widen(b, w, depth + 1)?);
                self.ctx.tm.mul(aw, bw)
            }
            _ => self.ctx.tm.zext(t, w),
        })
    }

    fn ovf<X>(x: Option<X>) -> R<X> {
        x.ok_or_else(|| Fail::No("coefficients too large".into()))
    }

    fn poly_of(&mut self, t: T) -> R<Poly> {
        let w = self.ctx.tm.width(t);
        if w > 64 {
            return no("a term wider than 64 bits");
        }
        let node = self.ctx.tm.node(t).clone();
        if w == 1 && !matches!(node, Node::Const(_) | Node::Sym(_)) {
            return Ok(Poly::konst(self.decide(t)? as i128));
        }
        match node {
            Node::Const(v) => Ok(Poly::konst(v as i128)),
            Node::ZExt(x) => self.poly(x),
            Node::Concat(h, l) => {
                let wl = self.ctx.tm.width(l) as i32;
                let (ph, pl) = (self.poly(h)?, self.poly(l)?);
                Self::ovf(ph.shift(wl).and_then(|x| x.add(&pl)))
            }
            Node::Not(x) => {
                let px = self.poly(x)?;
                Self::ovf(Poly::konst(mask(w) as i128).sub(&px))
            }
            Node::SExt(x) => {
                let wx = self.ctx.tm.width(x);
                let s = self.ctx.tm.extract(x, wx - 1, 1);
                let px = self.poly(x)?;
                if self.decide(s)? {
                    Self::ovf(px.add(&Poly::konst((mask(w) - mask(wx)) as i128)))
                } else {
                    Ok(px)
                }
            }
            Node::Sum(ts, k) => self.sum(w, &ts, k),
            Node::Mul(..) => self.product(t, w),
            Node::Extract(x, lo) => {
                let hi = self.low(x, Poly::konst((lo + w) as i128))?;
                let lp = self.low(x, Poly::konst(lo as i128))?;
                Self::ovf(hi.sub(&lp).and_then(|d| d.shift(-(lo as i32))))
            }
            Node::And(x, y) => {
                let (x, c) = match (self.ctx.tm.as_const(x), self.ctx.tm.as_const(y)) {
                    (_, Some(c)) => (x, c),
                    (Some(c), _) => (y, c),
                    _ => {
                        // `x & ((1 << m) - 1)`: x mod 2^m (all of x where m >= w).
                        for (a, b) in [(x, y), (y, x)] {
                            if let Some(m) = self.low_mask(b) {
                                let wk = self.ctx.tm.konst(w, w as u64);
                                let lt = self.ctx.tm.ult(m, wk);
                                if !self.decide(lt)? {
                                    return self.poly(a);
                                }
                                let pm = self.poly(m)?;
                                return self.low(a, pm);
                            }
                        }
                        return Ok(Poly::atom(Atom::Term(t)));
                    }
                };
                // The runs of ones of the mask.
                let mut p = Poly::default();
                let mut i = 0u32;
                while i < w as u32 {
                    if c >> i & 1 == 0 {
                        i += 1;
                        continue;
                    }
                    let mut j = i;
                    while j < w as u32 && c >> j & 1 == 1 {
                        j += 1;
                    }
                    let hi = self.low(x, Poly::konst(j as i128))?;
                    let lo = self.low(x, Poly::konst(i as i128))?;
                    p = Self::ovf(p.add(&hi).and_then(|p| p.sub(&lo)))?;
                    i = j;
                }
                Ok(p)
            }
            Node::Or(x, y) | Node::Xor(x, y) => {
                if matches!(node, Node::Xor(..)) && self.ctx.tm.as_const(y) == Some(mask(w)) {
                    let px = self.poly(x)?;
                    return Self::ovf(Poly::konst(mask(w) as i128).sub(&px));
                }
                let a = self.ctx.tm.and(x, y);
                let z = self.ctx.tm.konst(w, 0);
                let g = self.ctx.tm.eq(a, z);
                if self.holds(g) {
                    let (px, py) = (self.poly(x)?, self.poly(y)?);
                    Self::ovf(px.add(&py))
                } else {
                    Ok(Poly::atom(Atom::Term(t)))
                }
            }
            Node::Shl(x, s) | Node::LShr(x, s) | Node::AShr(x, s) => {
                let wk = self.ctx.tm.konst(w, w as u64);
                let lt = self.ctx.tm.ult(s, wk);
                if !self.decide(lt)? {
                    if matches!(node, Node::AShr(..)) {
                        let sb = self.ctx.tm.extract(x, w - 1, 1);
                        return Ok(Poly::konst(if self.decide(sb)? { mask(w) as i128 } else { 0 }));
                    }
                    return Ok(Poly::default());
                }
                match node {
                    Node::Shl(..) => {
                        let ps = self.poly(s)?;
                        let keep = Self::ovf(Poly::konst(w as i128).sub(&ps))?;
                        let l = self.low(x, keep)?;
                        let p2 = self.pow2(s)?;
                        Self::ovf(l.mul(&p2))
                    }
                    Node::LShr(..) => self.lshr(x, s),
                    _ => {
                        let sb = self.ctx.tm.extract(x, w - 1, 1);
                        if self.decide(sb)? {
                            let nx = self.ctx.tm.not(x);
                            let p = self.lshr(nx, s)?;
                            Self::ovf(Poly::konst(mask(w) as i128).sub(&p))
                        } else {
                            self.lshr(x, s)
                        }
                    }
                }
            }
            Node::Ite(c, a, b) => {
                if self.decide(c)? {
                    self.poly(a)
                } else {
                    self.poly(b)
                }
            }
            _ => Ok(Poly::atom(Atom::Term(t))),
        }
    }

    /// m, where `t` is `(1 << m) - 1`.
    fn low_mask(&self, t: T) -> Option<T> {
        let w = self.ctx.tm.width(t);
        let Node::Sum(ts, k) = self.ctx.tm.node(t) else {
            return None;
        };
        if *k != mask(w) || ts.len() != 1 || ts[0].1 != 1 {
            return None;
        }
        let Node::Shl(one, m) = *self.ctx.tm.node(ts[0].0) else {
            return None;
        };
        (self.ctx.tm.as_const(one) == Some(1)).then_some(m)
    }

    /// `x >> s` for s below the width (proved).
    fn lshr(&mut self, x: T, s: T) -> R<Poly> {
        let ps = self.poly(s)?;
        let px = self.poly(x)?;
        let l = self.low(x, ps)?;
        let p2 = self.pow2(s)?;
        let inv = Self::ovf(p2.inverse_pow2())?;
        Self::ovf(px.sub(&l).and_then(|d| d.mul(&inv)))
    }

    /// `2^s` (see the module's documentation).
    pub(crate) fn pow2(&mut self, s: T) -> R<Poly> {
        let ps = self.poly(s)?;
        let mut out = Poly::konst(1);
        for (m, c) in &ps.terms {
            if c.e != 0 {
                return Ok(Poly::atom(Atom::Pow2(s)));
            }
            match m.as_slice() {
                // (An exponent with a large constant or coefficient: the power as an atom of
                // its own.)
                [] => match i32::try_from(c.n).ok().filter(|k| k.abs() < 120) {
                    Some(k) => out = Self::ovf(out.shift(k))?,
                    None => return Ok(Poly::atom(Atom::Pow2(s))),
                },
                [(Atom::Term(a), 1)] => {
                    let Some(e) = i32::try_from(c.n).ok().filter(|e| e.abs() < 64) else {
                        return Ok(Poly::atom(Atom::Pow2(s)));
                    };
                    let mut x = Poly::default();
                    x.terms.insert(vec![(Atom::Pow2(*a), e)], Dy::int(1));
                    out = Self::ovf(out.mul(&x))?;
                }
                _ => return Ok(Poly::atom(Atom::Pow2(s))),
            }
        }
        Ok(out)
    }

    /// `x mod 2^m`, m the value of the polynomial (a constant or of a shift amount).
    fn low(&mut self, x: T, m: Poly) -> R<Poly> {
        let wx = self.ctx.tm.width(x) as i128;
        if let Some(c) = m.as_const() {
            if c <= 0 {
                return Ok(Poly::default());
            }
            if c >= wx || (c < 127 && self.ub(x) < 1u128 << c) {
                return self.poly(x);
            }
            // The parts of a concatenation.
            if let Node::Concat(h, l) = *self.ctx.tm.node(x) {
                let wl = self.ctx.tm.width(l) as i128;
                return if c <= wl {
                    self.low(l, Poly::konst(c))
                } else {
                    let ph = self.low(h, Poly::konst(c - wl))?;
                    let pl = self.poly(l)?;
                    Self::ovf(ph.shift(wl as i32).and_then(|p| p.add(&pl)))
                };
            }
            if let Node::ZExt(y) = *self.ctx.tm.node(x) {
                return self.low(y, m);
            }
        }
        if let Some(i) = self.lows.iter().position(|l| l.0 == x && l.1 == m) {
            return Ok(Poly::atom(Atom::Low(i as u32)));
        }
        // The term of `m`, and whether x is below 2^m.
        let w = self.ctx.tm.width(x);
        let mt = match m.as_const() {
            Some(c) => self.ctx.tm.konst(w, c as u64),
            None => self.term_of(&m, w)?,
        };
        let top = self.ctx.tm.lshr(x, mt);
        let z = self.ctx.tm.konst(w, 0);
        let g = self.ctx.tm.eq(top, z);
        if self.holds(g) {
            return self.poly(x);
        }
        let one = self.ctx.tm.konst(w, 1);
        let p = self.ctx.tm.shl(one, mt);
        let mk = self.ctx.tm.add_const(p, mask(w));
        let lt = self.ctx.tm.and(x, mk);
        // (A multiple of 2^m: its low bits are zero.)
        let g = self.ctx.tm.eq(lt, z);
        if self.holds(g) {
            return Ok(Poly::default());
        }
        self.lows.push((x, m, lt));
        Ok(Poly::atom(Atom::Low(self.lows.len() as u32 - 1)))
    }

    /// A term of width `w` with the value of the (linear, integer) polynomial.
    fn term_of(&mut self, p: &Poly, w: u8) -> R<T> {
        let mut acc = self.ctx.tm.konst(w, 0);
        for (m, c) in &p.terms {
            if c.e != 0 {
                return no("a fractional shift amount");
            }
            let v = match m.as_slice() {
                [] => self.ctx.tm.konst(w, c.n as u64),
                [(a, 1)] => {
                    let at = self.atom_term(*a);
                    let at = self.ctx.tm.resize(at, w, false);
                    self.ctx.tm.scale(at, c.n as u64)
                }
                _ => return no("a shift amount that is not linear"),
            };
            acc = self.ctx.tm.add(acc, v);
        }
        Ok(acc)
    }

    /// A sum of terms modulo 2^w (see the module's documentation).
    fn sum(&mut self, w: u8, ts: &[(T, u64)], k: u64) -> R<Poly> {
        let mut p = Poly::konst(k as i128);
        let (mut lo, mut hi) = (k as i128, k as i128);
        let mut parts: Vec<(i128, T, u32)> = Vec::new();
        for &(x, c) in ts {
            let c = c & mask(w);
            if c == 0 {
                continue;
            }
            let j = c.trailing_zeros();
            let n = w as u32 - j;
            let o = (c >> j) as i128;
            let o = if n < 128 && o >= 1i128 << (n - 1) {
                o - (1i128 << n)
            } else {
                o
            };
            let lx = self.low(x, Poly::konst(n as i128))?;
            let sc = Self::ovf(o.checked_mul(1i128 << j))?;
            p = Self::ovf(lx.scale_int(sc).and_then(|l| p.add(&l)))?;
            let ub = self.ub(x).min(mask(n.min(64) as u8) as u128) as i128;
            let ext = Self::ovf(sc.checked_mul(ub))?;
            if ext >= 0 {
                hi = Self::ovf(hi.checked_add(ext))?;
            } else {
                lo = Self::ovf(lo.checked_add(ext))?;
            }
            parts.push((sc, x, n));
        }
        let wm = 1i128 << w;
        let (mlo, mhi) = (lo.div_euclid(wm), hi.div_euclid(wm));
        let m = if mlo == mhi {
            mlo
        } else if w > 56 {
            self.wrap64(&parts, k, mlo, mhi)?
        } else {
            if mhi - mlo > 4 || bits(lo.unsigned_abs().max(hi.unsigned_abs())) > 62 {
                return no("a sum whose wrapping is not known");
            }
            // The sum as a 64-bit term (it fits), compared with each multiple of 2^w.
            let mut s = self.ctx.tm.konst(64, k);
            for &(sc, x, n) in &parts {
                let l = if n >= w as u32 {
                    x
                } else {
                    let e = self.ctx.tm.extract(x, 0, n as u8);
                    self.ctx.tm.zext(e, w)
                };
                let l = self.ctx.tm.zext(l, 64);
                let v = self.ctx.tm.scale(l, sc as u64);
                s = self.ctx.tm.add(s, v);
            }
            let mut found = None;
            let mut open = None;
            for m in mlo..=mhi {
                let shifted = self.ctx.tm.add_const(s, (-(m * wm)) as u64);
                let lim = self.ctx.tm.konst(64, wm as u64);
                let c = self.ctx.tm.ult(shifted, lim);
                if self.holds(c) {
                    found = Some(m);
                    break;
                }
                let nc = self.ctx.tm.not(c);
                if !self.holds(nc) && open.is_none() {
                    open = Some(c);
                }
            }
            match (found, open) {
                (Some(m), _) => m,
                (None, Some(c)) => return Err(Fail::Split(c)),
                (None, None) => return no("a sum with no value"),
            }
        };
        if std::env::var_os("CVERIF_DEBUG_DIV64_SUM").is_some() {
            eprintln!(
                "div64: sum w {w} k {k:#x} parts {:?} lo {lo} hi {hi} m {m}",
                parts
                    .iter()
                    .map(|p| (p.0, self.ctx.tm.show(p.1).chars().take(120).collect::<String>(), p.2))
                    .collect::<Vec<_>>()
            );
        }
        Self::ovf(p.sub(&Poly::konst(m * wm)))
    }

    /// The m of a sum of 64 bits (see `sum`), `floor(S / 2^64)` for
    /// `S = sum(sc * v) + k` (v the low n bits of a term): S computed exactly in limbs of
    /// 16 bits (each `sc` in signed 16-bit limbs, each v in four), the carries of the four
    /// low levels passed up with arithmetic shifts, and the levels above them summed at
    /// their weights modulo 2^64, which is the integer m itself, it being small.
    fn wrap64(&mut self, parts: &[(i128, T, u32)], k: u64, mlo: i128, mhi: i128) -> R<i128> {
        const LEVELS: usize = 14;
        if mhi - mlo > 4 || parts.len() > 32 {
            return no("a sum of 64 bits whose wrapping is not known");
        }
        let mut levels: Vec<T> = (0..LEVELS).map(|_| self.ctx.tm.konst(64, 0)).collect();
        for (i, l) in levels.iter_mut().enumerate().take(4) {
            *l = self.ctx.tm.konst(64, k >> (16 * i) & 0xffff);
        }
        for &(sc, x, n) in parts {
            let mut cl = Vec::new();
            let mut rest = sc;
            while rest != 0 {
                let mut d = rest & 0xffff;
                if d >= 0x8000 {
                    d -= 0x1_0000;
                }
                cl.push(d);
                rest = (rest - d) >> 16;
            }
            let v = if n >= 64 {
                x
            } else {
                let e = self.ctx.tm.extract(x, 0, n as u8);
                self.ctx.tm.zext(e, 64)
            };
            let v = self.ctx.tm.zext(v, 64);
            for (kd, &d) in cl.iter().enumerate() {
                if d == 0 {
                    continue;
                }
                for mi in 0..4 {
                    if kd + mi >= LEVELS {
                        return no("a sum of 64 bits whose wrapping is not known");
                    }
                    let e = self.ctx.tm.extract(v, 16 * mi as u8, 16);
                    let l = self.ctx.tm.zext(e, 64);
                    let part = self.ctx.tm.scale(l, d as u64);
                    levels[kd + mi] = self.ctx.tm.add(levels[kd + mi], part);
                }
            }
        }
        let sixteen = self.ctx.tm.konst(64, 16);
        let mut carry = self.ctx.tm.konst(64, 0);
        for &l in levels.iter().take(4) {
            let c = self.ctx.tm.add(l, carry);
            carry = self.ctx.tm.ashr(c, sixteen);
        }
        let mut top = carry;
        for (i, &l) in levels.iter().enumerate().skip(4) {
            let sh = 16 * (i - 4) as u32;
            if sh >= 64 {
                break;
            }
            let v = self.ctx.tm.scale(l, 1u64 << sh);
            top = self.ctx.tm.add(top, v);
        }
        let mut open = None;
        for m in mlo..=mhi {
            let mk = self.ctx.tm.konst(64, m as u64);
            let c = self.ctx.tm.eq(top, mk);
            if self.holds(c) {
                return Ok(m);
            }
            let nc = self.ctx.tm.not(c);
            if !self.holds(nc) && open.is_none() {
                open = Some(c);
            }
        }
        match open {
            Some(c) => Err(Fail::Split(c)),
            None => no("a sum with no value"),
        }
    }

    /// A product (a chain of factors) modulo 2^w, which must not wrap.
    fn product(&mut self, t: T, w: u8) -> R<Poly> {
        let mut fs = Vec::new();
        let mut stack = vec![t];
        while let Some(x) = stack.pop() {
            match *self.ctx.tm.node(x) {
                Node::Mul(a, b) => stack.extend([a, b]),
                _ => fs.push(x),
            }
        }
        let mut p = Poly::konst(1);
        for &f in &fs {
            let pf = self.poly(f)?;
            p = Self::ovf(p.mul(&pf))?;
        }
        let lim = 1u128 << w;
        // `udiv(a, b) * b` (in any width the factors are extended to) is at most a.
        let unext = |tm: &crate::term::Terms, x: T| match *tm.node(x) {
            Node::ZExt(y) => y,
            _ => x,
        };
        if let [f, g] = fs[..] {
            for (q, b) in [(f, g), (g, f)] {
                if let Node::UDiv(_, d) = *self.ctx.tm.node(unext(&self.ctx.tm, q))
                    && (d == b || unext(&self.ctx.tm, d) == unext(&self.ctx.tm, b))
                {
                    return Ok(p);
                }
            }
        }
        let mut ubs: Vec<u128> = fs.iter().map(|&f| self.ub(f)).collect();
        let fits = |ubs: &[u128]| {
            let mut acc: u128 = 1;
            for &u in ubs {
                match acc.checked_mul(u) {
                    Some(v) if v < lim => acc = v,
                    _ => return false,
                }
            }
            true
        };
        if fits(&ubs) {
            return Ok(p);
        }
        // Tighter bounds: for each factor in turn, the bound the others leave it.
        for i in 0..fs.len() {
            let others: u128 = (0..fs.len())
                .filter(|&j| j != i)
                .try_fold(1u128, |a, j| a.checked_mul(ubs[j].max(1)))
                .unwrap_or(u128::MAX);
            if others == 0 || others >= lim {
                continue;
            }
            let want = (lim - 1) / others;
            if want >= ubs[i] {
                continue;
            }
            if self.at_most(fs[i], want) {
                ubs[i] = want;
                if fits(&ubs) {
                    return Ok(p);
                }
            }
        }
        if std::env::var_os("CVERIF_DEBUG_DIV64").is_some() {
            eprintln!(
                "div64: a product that may wrap: {} (bounds {ubs:?})",
                self.ctx.tm.show(t).chars().take(400).collect::<String>()
            );
        }
        no("a product that may wrap")
    }

    /// Is the value of `f` at most `k` (proved; for a quotient, by the quotient lemma)?
    fn at_most(&mut self, f: T, k: u128) -> bool {
        let wf = self.ctx.tm.width(f);
        if k >= mask(wf) as u128 {
            return true;
        }
        let inner = match *self.ctx.tm.node(f) {
            Node::ZExt(y) => y,
            _ => f,
        };
        if let Node::UDiv(a, b) = *self.ctx.tm.node(inner)
            && self.ctx.tm.width(a) <= 32
            && k < 1 << 31
        {
            let (a, b) = (self.ctx.tm.zext(a, 64), self.ctx.tm.zext(b, 64));
            let bk = self.ctx.tm.scale(b, k as u64 + 1);
            let g = self.ctx.tm.ult(a, bk);
            if self.holds(g) {
                return true;
            }
        }
        let kk = self.ctx.tm.konst(wf, k as u64);
        let g = self.ctx.tm.ule(f, kk);
        self.holds(g)
    }
}
