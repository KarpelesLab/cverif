//! Word-level range reasoning over linear terms: a cheap argument the prover tries before
//! bit-blasting a question.
//!
//! Most of what the path condition says about addresses has one shape: a linear term (a
//! `Sum` of atoms with constant coefficients, modulo 2^w) lies inside or outside a range of
//! constants, `(p - base - k) <u n` or its negation, or equals a constant, `(p - q) == k`.
//! Whether an access through `p` can touch an object at `base` is then a question about
//! ranges of one linear term, which a CDCL solver answers only by long case analysis over
//! adder circuits (millions of propagations on paths whose assumptions also hold large
//! memory terms), but which interval arithmetic answers at once.
//!
//! [`implies`] decides `assumptions => goal` in that fragment and answers only "proved" or
//! "don't know":
//!
//! * every assumption is read as a conjunction of *constraints* `L in S`, where `L` is a
//!   linear term and `S` a set of residues modulo 2^w given as a union of intervals; the
//!   parts of an assumption it cannot read (a disjunction of constraints on different
//!   terms, anything not linear) are dropped.  Dropping an assumption only weakens the
//!   premise, so what follows from the rest follows from all of them;
//! * the constraints that pin a linear term to one value are equations, used to eliminate
//!   one atom each (an atom with an odd coefficient, which is invertible modulo 2^w):
//!   substituting what an equation says is an equivalence under the assumptions;
//! * after substitution, constraints on the same linear term (up to sign and an added
//!   constant: `L + k in S` is `L in S - k`, `-L in S` is `L in -S`) are intersected.  The
//!   goal holds if the set left for each of its constraints' terms lies inside the goal's
//!   set, and also, vacuously, if some term is left with no value at all (the assumptions
//!   contradict each other: the solver would answer "proved" as well);
//! * atoms that are zero extensions of narrower terms add their range.
//!
//! Every step is exact arithmetic modulo 2^w on the terms' own semantics (see the exhaustive
//! comparison with evaluation in the tests), so "proved" here is the solver's "proved"
//! without the solver.  Nothing is built: no term, no clause.

use crate::fxhash::FxHashMap;
use crate::term::{Node, T, Terms, mask};
use std::sync::Arc;

/// A linear term: `sum(c * t) + k` modulo 2^w, atoms sorted, coefficients non-zero.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Lin {
    w: u8,
    ts: Vec<(T, u64)>,
    k: u64,
}

/// A union of disjoint, sorted, non-empty intervals `[a, b)` of `0..2^w` (no wrap-around).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Set {
    w: u8,
    iv: Ivs,
}

/// The intervals of a `Set`, in order.  Most sets have one or two: those are kept in place,
/// and only a longer list is allocated (sets are made and dropped at every question).
#[derive(Clone)]
struct Ivs {
    n: u8,
    inline: [(u128, u128); 2],
    /// All the intervals, once there are more than `inline` holds (empty before).
    heap: Vec<(u128, u128)>,
}

impl Ivs {
    fn new() -> Ivs {
        Ivs {
            n: 0,
            inline: [(0, 0); 2],
            heap: Vec::new(),
        }
    }

    fn of(ivs: &[(u128, u128)]) -> Ivs {
        let mut out = Ivs::new();
        if ivs.len() <= out.inline.len() {
            out.inline[..ivs.len()].copy_from_slice(ivs);
            out.n = ivs.len() as u8;
        } else {
            out.heap = ivs.to_vec();
        }
        out
    }

    fn push(&mut self, x: (u128, u128)) {
        if self.heap.is_empty() && (self.n as usize) < self.inline.len() {
            self.inline[self.n as usize] = x;
            self.n += 1;
        } else {
            if self.heap.is_empty() {
                // (Room for a few more at once: a list that outgrows the inline room is
                // mostly built interval by interval.)
                self.heap.reserve(4 * self.inline.len());
                self.heap.extend_from_slice(&self.inline);
            }
            self.heap.push(x);
        }
    }
}

impl std::ops::Deref for Ivs {
    type Target = [(u128, u128)];
    fn deref(&self) -> &[(u128, u128)] {
        if self.heap.is_empty() {
            &self.inline[..self.n as usize]
        } else {
            &self.heap
        }
    }
}

impl std::ops::DerefMut for Ivs {
    fn deref_mut(&mut self) -> &mut [(u128, u128)] {
        if self.heap.is_empty() {
            &mut self.inline[..self.n as usize]
        } else {
            &mut self.heap
        }
    }
}

impl PartialEq for Ivs {
    fn eq(&self, o: &Ivs) -> bool {
        **self == **o
    }
}

impl Eq for Ivs {}

impl std::fmt::Debug for Ivs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl Set {
    fn full(w: u8) -> Set {
        Set {
            w,
            iv: Ivs::of(&[(0, 1u128 << w)]),
        }
    }

    fn empty(w: u8) -> Set {
        Set { w, iv: Ivs::new() }
    }

    /// The cyclic interval of `len` values from `lo` (len <= 2^w).
    fn range(w: u8, lo: u64, len: u128) -> Set {
        let m = 1u128 << w;
        if len == 0 {
            return Set::empty(w);
        }
        if len >= m {
            return Set::full(w);
        }
        let lo = (lo & mask(w)) as u128;
        let hi = lo + len;
        if hi <= m {
            Set {
                w,
                iv: Ivs::of(&[(lo, hi)]),
            }
        } else {
            Set {
                w,
                iv: Ivs::of(&[(0, hi - m), (lo, m)]),
            }
        }
    }

    fn complement(&self) -> Set {
        let m = 1u128 << self.w;
        let mut out = Ivs::new();
        let mut at = 0u128;
        for &(a, b) in self.iv.iter() {
            if a > at {
                out.push((at, a));
            }
            at = b;
        }
        if at < m {
            out.push((at, m));
        }
        Set { w: self.w, iv: out }
    }

    fn intersect(&self, o: &Set) -> Set {
        let mut out = Ivs::new();
        let (mut i, mut j) = (0, 0);
        while i < self.iv.len() && j < o.iv.len() {
            let (a, b) = self.iv[i];
            let (c, d) = o.iv[j];
            let lo = a.max(c);
            let hi = b.min(d);
            if lo < hi {
                out.push((lo, hi));
            }
            if b < d {
                i += 1;
            } else {
                j += 1;
            }
        }
        Set { w: self.w, iv: out }
    }

    /// (The complement of the intersection of the complements, built at once: the
    /// intervals of both in order, those that overlap or touch made one.)
    fn union(&self, o: &Set) -> Set {
        let mut out = Ivs::new();
        let (mut i, mut j) = (0, 0);
        while i < self.iv.len() || j < o.iv.len() {
            let next = if j == o.iv.len() || (i < self.iv.len() && self.iv[i].0 <= o.iv[j].0) {
                i += 1;
                self.iv[i - 1]
            } else {
                j += 1;
                o.iv[j - 1]
            };
            match out.last_mut() {
                Some(last) if last.1 >= next.0 => last.1 = last.1.max(next.1),
                _ => out.push(next),
            }
        }
        Set { w: self.w, iv: out }
    }

    fn is_empty(&self) -> bool {
        self.iv.is_empty()
    }

    /// (Whether the intersection with the complement of `o` is empty, without building
    /// either: every interval is covered by those of `o`, end to end.)
    fn subset(&self, o: &Set) -> bool {
        let mut j = 0;
        for &(a, b) in self.iv.iter() {
            let mut at = a;
            while at < b {
                while j < o.iv.len() && o.iv[j].1 <= at {
                    j += 1;
                }
                if j == o.iv.len() || o.iv[j].0 > at {
                    return false;
                }
                at = o.iv[j].1;
            }
        }
        true
    }

    /// `{ x + d }` for x in the set.
    fn shift(&self, d: u64) -> Set {
        let m = 1u128 << self.w;
        let d = (d & mask(self.w)) as u128;
        let mut out = Set::empty(self.w);
        for &(a, b) in self.iv.iter() {
            let piece = Set::range(self.w, ((a + d) % m) as u64, b - a);
            out = out.union(&piece);
        }
        out
    }

    /// `{ -x }` for x in the set.
    fn negate(&self) -> Set {
        let m = 1u128 << self.w;
        let mut out = Set::empty(self.w);
        for &(a, b) in self.iv.iter() {
            // -[a, b) = [-(b-1), -(b-1) + (b-a))
            let lo = (m - (b - 1)) % m;
            out = out.union(&Set::range(self.w, lo as u64, b - a));
        }
        out
    }

    /// The single value of the set, if it has exactly one.
    fn single(&self) -> Option<u64> {
        match &*self.iv {
            [(a, b)] if b - a == 1 => Some(*a as u64),
            _ => None,
        }
    }
}

/// `lin in set`.
#[derive(Clone, Debug)]
struct Con {
    lin: Lin,
    set: Set,
    /// `canon(&lin, &set)`, made with the constraint (see `con`).
    canon: (Lin, Set),
}

/// The constraint `lin in set`, with its canonical form: made once for an assumption that
/// is read once and used in many lists of assumptions.
fn con(lin: Lin, set: Set) -> Con {
    let canon = canon(&lin, &set);
    Con { lin, set, canon }
}

/// What an assumption says, as far as it is read: a conjunction of constraints.
type Conj = Vec<Con>;

/// Most atoms a linear term may have to be considered (larger ones are left to the solver).
const MAX_ATOMS: usize = 12;

fn lin_of(tm: &Terms, t: T) -> Option<Lin> {
    let w = tm.width(t);
    if !(2..=64).contains(&w) {
        return None;
    }
    let (ts, k) = tm.linear(t);
    if ts.len() > MAX_ATOMS {
        return None;
    }
    Some(Lin { w, ts, k: k & mask(w) })
}

/// `a - b` as a linear term.
fn lin_sub(tm: &Terms, a: T, b: T) -> Option<Lin> {
    // (`lin_of` of each, read where the forms are stored: one list is built, not three.)
    let (wa, wb) = (tm.width(a), tm.width(b));
    if !(2..=64).contains(&wa) || !(2..=64).contains(&wb) {
        return None;
    }
    let (one_a, one_b) = ([(a, 1u64)], [(b, 1u64)]);
    fn form<'a>(tm: &'a Terms, t: T, one: &'a [(T, u64)]) -> (&'a [(T, u64)], u64) {
        match tm.node(t) {
            Node::Const(v) => (&[], *v),
            Node::Sum(ts, k) => (ts, *k),
            _ => (one, 0),
        }
    }
    let (ta, ka) = form(tm, a, &one_a);
    let (tb, kb) = form(tm, b, &one_b);
    if ta.len() > MAX_ATOMS || tb.len() > MAX_ATOMS {
        return None;
    }
    let mut ts = Vec::with_capacity(ta.len() + tb.len());
    ts.extend_from_slice(ta);
    ts.extend(tb.iter().map(|&(t, c)| (t, c.wrapping_neg())));
    Some(normal(wa, ts, (ka & mask(wa)).wrapping_sub(kb & mask(wb))))
}

/// Sort, merge and drop zero coefficients.
fn normal(w: u8, mut ts: Vec<(T, u64)>, k: u64) -> Lin {
    let m = mask(w);
    ts.sort_unstable_by_key(|x| x.0);
    // (Merged in place: `j` terms kept so far.)
    let mut j = 0;
    for i in 0..ts.len() {
        let (t, c) = ts[i];
        if j > 0 && ts[j - 1].0 == t {
            ts[j - 1].1 = ts[j - 1].1.wrapping_add(c) & m;
        } else {
            ts[j] = (t, c & m);
            j += 1;
        }
    }
    ts.truncate(j);
    ts.retain(|x| x.1 != 0);
    Lin { w, ts, k: k & m }
}

/// The constraints a boolean term (taken positively, or negated with `neg`) is read as, or
/// None when it cannot be read as one conjunction.  `strict` (for a goal): the reading is
/// equivalent to the term; otherwise (for an assumption) it may be weaker: a conjunct that
/// cannot be read is dropped.
fn read(tm: &Terms, t: T, neg: bool, depth: u32, strict: bool) -> Option<Conj> {
    if depth > 8 || tm.width(t) != 1 {
        return None;
    }
    match *tm.node(t) {
        Node::Not(x) => read(tm, x, !neg, depth + 1, strict),
        Node::And(a, b) if !neg => {
            let mut out = read_part(tm, a, false, depth, strict)?;
            out.extend(read_part(tm, b, false, depth, strict)?);
            Some(out)
        }
        Node::Or(a, b) if neg => {
            let mut out = read_part(tm, a, true, depth, strict)?;
            out.extend(read_part(tm, b, true, depth, strict)?);
            Some(out)
        }
        // A disjunction: kept when both sides are one constraint on the same term.
        Node::Or(a, b) | Node::And(a, b) => {
            let x = read(tm, a, neg, depth + 1, true)?;
            let y = read(tm, b, neg, depth + 1, true)?;
            match (x.as_slice(), y.as_slice()) {
                ([p], [q]) => {
                    let (lp, sp) = &p.canon;
                    let (lq, sq) = &q.canon;
                    (lp == lq).then(|| vec![con(lp.clone(), sp.union(sq))])
                }
                _ => None,
            }
        }
        _ => {
            let c = atom(tm, t)?;
            Some(vec![if neg { con(c.lin, c.set.complement()) } else { c }])
        }
    }
}

/// A conjunct of a conjunction: what can be read of it (unless `strict`, an unreadable
/// conjunct is dropped, which weakens the whole).
fn read_part(tm: &Terms, t: T, neg: bool, depth: u32, strict: bool) -> Option<Conj> {
    match read(tm, t, neg, depth + 1, strict) {
        None if !strict => Some(Vec::new()),
        r => r,
    }
}

/// A comparison as one constraint.
fn atom(tm: &Terms, t: T) -> Option<Con> {
    match *tm.node(t) {
        Node::Eq(a, b) if tm.width(a) >= 2 => {
            let lin = lin_sub(tm, a, b)?;
            let w = lin.w;
            Some(con(lin, Set::range(w, 0, 1)))
        }
        Node::Ult(a, b) => {
            let w = tm.width(a);
            if !(2..=64).contains(&w) {
                return None;
            }
            if let Some(n) = tm.as_const(b) {
                Some(con(lin_of(tm, a)?, Set::range(w, 0, n as u128)))
            } else if let Some(n) = tm.as_const(a) {
                // n < b: b in [n + 1, 2^w)
                Some(con(
                    lin_of(tm, b)?,
                    Set::range(w, n.wrapping_add(1), (1u128 << w) - n as u128 - 1),
                ))
            } else {
                None
            }
        }
        Node::Slt(a, b) => {
            let w = tm.width(a);
            if !(2..=64).contains(&w) {
                return None;
            }
            // x <s y  <=>  x + 2^(w-1) <u y + 2^(w-1)
            let h = 1u64 << (w - 1);
            if let Some(n) = tm.as_const(b) {
                let lin = lin_of(tm, a)?;
                let bound = (n.wrapping_add(h) & mask(w)) as u128;
                // lin + h in [0, bound)  <=>  lin in [-h, -h + bound)
                Some(con(lin, Set::range(w, h.wrapping_neg(), bound)))
            } else if let Some(n) = tm.as_const(a) {
                let lin = lin_of(tm, b)?;
                let lo = (n.wrapping_add(h) & mask(w)) as u128 + 1;
                // lin + h in [lo, 2^w)  <=>  lin in [lo - h, ...)
                Some(con(lin, Set::range(w, (lo as u64).wrapping_sub(h), (1u128 << w) - lo)))
            } else {
                None
            }
        }
        // The sign bit of a linear term.
        Node::Extract(x, lo) if tm.width(t) == 1 && lo + 1 == tm.width(x) && lo >= 1 => {
            let w = tm.width(x);
            let lin = lin_of(tm, x)?;
            Some(con(lin, Set::range(w, 1u64 << (w - 1), 1u128 << (w - 1))))
        }
        _ => None,
    }
}

/// The linear term with a canonical sign and without its constant, and the set the
/// constraint leaves for it.
fn canon(lin: &Lin, set: &Set) -> (Lin, Set) {
    let w = lin.w;
    let flip = lin.ts.first().is_some_and(|x| x.1 >> (w - 1) & 1 == 1);
    let base = Lin {
        w,
        ts: if flip {
            lin.ts.iter().map(|&(t, c)| (t, c.wrapping_neg() & mask(w))).collect()
        } else {
            lin.ts.clone()
        },
        k: 0,
    };
    // lin = s*base + k in S  <=>  s*base in S - k  <=>  base in s*(S - k)
    let shifted = set.shift(lin.k.wrapping_neg());
    (base, if flip { shifted.negate() } else { shifted })
}

/// Inverse of an odd number modulo 2^64 (Newton's iteration).
fn inverse(c: u64) -> u64 {
    let mut x = c;
    for _ in 0..6 {
        x = x.wrapping_mul(2u64.wrapping_sub(c.wrapping_mul(x)));
    }
    x
}

/// Eliminations: atom -> the linear term it equals (over atoms that are not eliminated).
type Subst = FxHashMap<T, Lin>;

fn substitute(s: &Subst, lin: &Lin) -> Lin {
    substituted(s, lin).into_owned()
}

/// `substitute`, borrowing `lin` where nothing in it is eliminated (most terms).
fn substituted<'a>(s: &Subst, lin: &'a Lin) -> std::borrow::Cow<'a, Lin> {
    if s.is_empty() || !lin.ts.iter().any(|x| s.contains_key(&x.0)) {
        return std::borrow::Cow::Borrowed(lin);
    }
    std::borrow::Cow::Owned(replace(lin, |t| s.get(&t)))
}

/// `lin` with each atom `t` for which `def(t)` gives a linear term replaced by it, normalised.
fn replace<'a>(lin: &Lin, def: impl Fn(T) -> Option<&'a Lin>) -> Lin {
    let n = lin.ts.iter().map(|&(t, _)| def(t).map_or(1, |e| e.ts.len())).sum();
    let mut ts = Vec::with_capacity(n);
    let mut k = lin.k;
    for &(t, c) in &lin.ts {
        match def(t) {
            Some(e) => {
                ts.extend(e.ts.iter().map(|&(u, d)| (u, d.wrapping_mul(c))));
                k = k.wrapping_add(e.k.wrapping_mul(c));
            }
            None => ts.push((t, c)),
        }
    }
    normal(lin.w, ts, k)
}

/// What a list of assumptions says: the eliminations its equations allow, and the set
/// left for each linear term (after elimination), or that they contradict each other.
struct State {
    subst: Subst,
    by: FxHashMap<Lin, Set>,
    contradiction: bool,
}

/// Lists of assumptions kept read (a path asks many questions under the same assumptions).
const STATES: usize = 16;

/// Read assumptions, cached per term, and the states of the last few assumption lists.
#[derive(Default)]
pub struct Cache {
    read: FxHashMap<T, Option<Arc<Conj>>>,
    states: Vec<(Vec<T>, Arc<State>)>,
}

impl Cache {
    fn get(&mut self, tm: &Terms, t: T) -> Option<Arc<Conj>> {
        self.read
            .entry(t)
            .or_insert_with(|| read(tm, t, false, 0, false).filter(|c| !c.is_empty()).map(Arc::new))
            .clone()
    }

    fn state(&mut self, tm: &Terms, assumptions: &[T]) -> Arc<State> {
        if let Some(i) = self.states.iter().position(|s| s.0 == assumptions) {
            let s = self.states.remove(i);
            let st = s.1.clone();
            self.states.insert(0, s);
            return st;
        }
        let facts: Vec<Arc<Conj>> = assumptions.iter().filter_map(|&a| self.get(tm, a)).collect();
        let st = Arc::new(build(&facts));
        self.states.insert(0, (assumptions.to_vec(), st.clone()));
        self.states.truncate(STATES);
        st
    }
}

fn build(facts: &[Arc<Conj>]) -> State {
    // Equations first: each eliminates one atom.
    let mut subst: Subst = FxHashMap::default();
    let mut rest: Vec<&Con> = Vec::new();
    for c in facts.iter().flat_map(|f| f.iter()) {
        match c.set.single() {
            Some(v) => {
                // lin == v  <=>  sum - (v - k) == 0
                let e = substitute(
                    &subst,
                    &Lin {
                        w: c.lin.w,
                        ts: c.lin.ts.clone(),
                        k: c.lin.k.wrapping_sub(v) & mask(c.lin.w),
                    },
                );
                let Some(&(p, cp)) = e.ts.iter().rev().find(|x| x.1 & 1 == 1) else {
                    // (No atom to solve for: kept as a constraint.)
                    rest.push(c);
                    continue;
                };
                // cp*p + others + k == 0  =>  p == -inv(cp) * (others + k)
                let f = inverse(cp).wrapping_neg();
                let others: Vec<(T, u64)> = (e.ts.iter())
                    .filter(|x| x.0 != p)
                    .map(|&(t, c)| (t, c.wrapping_mul(f)))
                    .collect();
                let def = normal(e.w, others, e.k.wrapping_mul(f));
                // Earlier definitions mention `p` no more.  (Those without `p` are left as
                // they are: substituting into them would give them back unchanged.)
                for v in subst.values_mut() {
                    if v.ts.iter().any(|x| x.0 == p) {
                        *v = replace(v, |t| (t == p).then_some(&def));
                    }
                }
                subst.insert(p, def);
            }
            None => rest.push(c),
        }
    }
    // Constraints by term.  (An equation leaves nothing behind but the substitution: its own
    // atom is gone.  Equations that contradict each other leave a constant outside its set.)
    let mut by: FxHashMap<Lin, Set> = FxHashMap::default();
    let equations = facts.iter().flat_map(|f| f.iter()).filter(|c| c.set.single().is_some());
    for c in rest.into_iter().chain(equations) {
        let lin = substituted(&subst, &c.lin);
        if lin.ts.is_empty() {
            // A constant: in the set, or the assumptions are contradictory.
            if Set::range(lin.w, lin.k, 1).intersect(&c.set).is_empty() {
                return State {
                    subst,
                    by,
                    contradiction: true,
                };
            }
            continue;
        }
        // (The form made with the constraint where nothing in it is eliminated; the key
        // copied only when it is new.)
        let made;
        let (base, s) = match &lin {
            std::borrow::Cow::Borrowed(_) => (&c.canon.0, &c.canon.1),
            std::borrow::Cow::Owned(l) => {
                made = canon(l, &c.set);
                (&made.0, &made.1)
            }
        };
        let empty = match by.get_mut(base) {
            Some(e) => {
                *e = e.intersect(s);
                e.is_empty()
            }
            None => {
                let e = Set::full(lin.w).intersect(s);
                let empty = e.is_empty();
                by.insert(base.clone(), e);
                empty
            }
        };
        if empty {
            return State {
                subst,
                by,
                contradiction: true,
            };
        }
    }
    State {
        subst,
        by,
        contradiction: false,
    }
}

/// Where `a - b` can lie, by range reasoning under the `assumptions`, for two accesses: at
/// `a` of `na` bytes and at `b` of `nb` bytes (both at least 1).  Nothing is built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlap {
    /// `a == b` on every input.
    Same,
    /// The two accesses share no byte on any input.
    Apart,
    /// Not shown either way.
    Unknown,
}

pub fn overlap(tm: &Terms, cache: &mut Cache, assumptions: &[T], (a, na): (T, u32), (b, nb): (T, u32)) -> Overlap {
    if assumptions.is_empty() || na == 0 || nb == 0 {
        return Overlap::Unknown;
    }
    let Some(d) = lin_sub(tm, a, b) else {
        return Overlap::Unknown;
    };
    let w = d.w;
    let st = cache.state(tm, assumptions);
    if st.contradiction {
        // (No input takes the path: both answers hold.)
        return Overlap::Apart;
    }
    let lin = substituted(&st.subst, &d);
    let have = if lin.ts.is_empty() {
        Set::range(w, lin.k, 1)
    } else {
        let (base, full) = canon(&lin, &Set::full(w));
        let _ = full;
        // The set for `base`, mapped back to `lin` = s*base + k.
        let set = st.by.get(&base).cloned().unwrap_or_else(|| Set::full(w));
        let flip = lin.ts.first().is_some_and(|x| x.1 >> (w - 1) & 1 == 1);
        let set = if flip { set.negate() } else { set };
        set.shift(lin.k)
    };
    if have.subset(&Set::range(w, 0, 1)) {
        return Overlap::Same;
    }
    // They share a byte when -(na - 1) <= a - b < nb, a cyclic range of na + nb - 1 values.
    let touch = Set::range(w, (na as u64 - 1).wrapping_neg(), na as u128 + nb as u128 - 1);
    if have.intersect(&touch).is_empty() {
        return Overlap::Apart;
    }
    Overlap::Unknown
}

/// Do the `assumptions` imply `goal` by range reasoning on linear terms?  False means only
/// "not shown this way".
pub fn implies(tm: &Terms, cache: &mut Cache, assumptions: &[T], goal: T) -> bool {
    let Some(goal_cons) = read(tm, goal, false, 0, true) else {
        return false;
    };
    if goal_cons.is_empty() || assumptions.is_empty() {
        return false;
    }
    let st = cache.state(tm, assumptions);
    if st.contradiction {
        return true;
    }
    goal_cons.iter().all(|g| {
        let lin = substituted(&st.subst, &g.lin);
        if lin.ts.is_empty() {
            return Set::range(lin.w, lin.k, 1).subset(&g.set);
        }
        let made;
        let (base, need) = match &lin {
            std::borrow::Cow::Borrowed(_) => (&g.canon.0, &g.canon.1),
            std::borrow::Cow::Owned(l) => {
                made = canon(l, &g.set);
                (&made.0, &made.1)
            }
        };
        let mut have = st.by.get(base).cloned().unwrap_or_else(|| Set::full(lin.w));
        // A zero-extended atom by itself has the range of its operand.
        if let [(x, 1)] = base.ts.as_slice()
            && let Node::ZExt(y) = *tm.node(*x)
        {
            have = have.intersect(&Set::range(lin.w, 0, 1u128 << tm.width(y)));
        }
        have.subset(need)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::Env;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let mut z = self.0;
            z = (z ^ (z >> 33)).wrapping_mul(0xff51afd7ed558ccd);
            z ^ (z >> 29)
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// A random linear term over the atoms.
    fn lin_term(tm: &mut Terms, r: &mut Rng, atoms: &[T], w: u8) -> T {
        let mut t = tm.konst(w, r.below(1 << w));
        for &a in atoms {
            let c = match r.below(5) {
                0 => 0,
                1 => 1,
                2 => mask(w),
                3 => 2,
                _ => r.below(1 << w),
            };
            let k = tm.konst(w, c);
            let m = tm.mul(a, k);
            t = tm.add(t, m);
        }
        t
    }

    fn comparison(tm: &mut Terms, r: &mut Rng, atoms: &[T], w: u8) -> T {
        // Linear terms over few atoms, so that they often coincide up to sign and constant.
        let n = 1 + r.below(atoms.len() as u64) as usize;
        let l = lin_term(tm, r, &atoms[..n], w);
        let k = tm.konst(w, r.below(1 << w));
        let c = match r.below(7) {
            0 => tm.eq(l, k),
            1 => tm.ult(l, k),
            2 => tm.ult(k, l),
            3 => tm.slt(l, k),
            4 => tm.slt(k, l),
            5 => {
                let l2 = lin_term(tm, r, &atoms[..n], w);
                tm.eq(l, l2)
            }
            _ => tm.extract(l, w - 1, 1),
        };
        if r.below(2) == 0 { tm.not(c) } else { c }
    }

    fn formula(tm: &mut Terms, r: &mut Rng, atoms: &[T], w: u8) -> T {
        let a = comparison(tm, r, atoms, w);
        match r.below(4) {
            0 => {
                let b = comparison(tm, r, atoms, w);
                tm.and(a, b)
            }
            1 => {
                let b = comparison(tm, r, atoms, w);
                tm.or(a, b)
            }
            _ => a,
        }
    }

    /// Every "proved" is checked against all assignments of the atoms (width 4, three atoms).
    /// Union and inclusion as merges of the intervals: the same sets and answers as by way
    /// of complements and intersections.
    #[test]
    fn union_and_subset_as_by_complements() {
        let mut r = Rng(7);
        let w = 4u8;
        let set = |r: &mut Rng| {
            let mut s = Set::empty(w);
            for _ in 0..r.below(4) {
                let piece = Set::range(w, r.below(16), r.below(17) as u128);
                s = s.complement().intersect(&piece.complement()).complement();
            }
            s
        };
        for _ in 0..20_000 {
            let (a, b) = (set(&mut r), set(&mut r));
            assert_eq!(
                a.union(&b),
                a.complement().intersect(&b.complement()).complement(),
                "{a:?} {b:?}"
            );
            assert_eq!(a.subset(&b), a.intersect(&b.complement()).is_empty(), "{a:?} {b:?}");
        }
    }

    #[test]
    fn exhaustive_against_evaluation() {
        let w = 4u8;
        let mut r = Rng(7);
        let mut proved = 0;
        for round in 0..3000 {
            let mut tm = Terms::new();
            let atoms: Vec<T> = (0..3).map(|i| tm.sym(&format!("x{i}"), w)).collect();
            let n = 1 + r.below(5) as usize;
            let facts: Vec<T> = (0..n).map(|_| formula(&mut tm, &mut r, &atoms, w)).collect();
            let goal = formula(&mut tm, &mut r, &atoms, w);
            let mut cache = Cache::default();
            if !implies(&tm, &mut cache, &facts, goal) {
                continue;
            }
            proved += 1;
            for v in 0..(1u64 << (3 * w)) {
                let mut env = Env::default();
                for (i, &a) in atoms.iter().enumerate() {
                    let crate::term::Node::Sym(id) = *tm.node(a) else {
                        unreachable!()
                    };
                    env.syms.insert(id, (v >> (w as u64 * i as u64)) & mask(w));
                }
                let mut memo = std::collections::HashMap::new();
                let holds = facts.iter().all(|&f| tm.eval(f, &env, &mut memo) == 1);
                if holds {
                    assert_eq!(
                        tm.eval(goal, &env, &mut memo),
                        1,
                        "round {round}: {} does not follow from {:?} at {v:#x}",
                        tm.show(goal),
                        facts.iter().map(|&f| tm.show(f)).collect::<Vec<_>>()
                    );
                }
            }
        }
        assert!(proved > 200, "only {proved} implications shown");
    }

    /// Every `Same` and `Apart` is checked against all assignments of the atoms.
    #[test]
    fn overlap_against_evaluation() {
        let w = 4u8;
        let m = 1u64 << w;
        let mut r = Rng(11);
        let mut shown = 0;
        for round in 0..3000 {
            let mut tm = Terms::new();
            let atoms: Vec<T> = (0..3).map(|i| tm.sym(&format!("x{i}"), w)).collect();
            let n = 1 + r.below(5) as usize;
            let facts: Vec<T> = (0..n).map(|_| formula(&mut tm, &mut r, &atoms, w)).collect();
            let k = 1 + r.below(2) as usize;
            let a = lin_term(&mut tm, &mut r, &atoms[..k], w);
            let b = lin_term(&mut tm, &mut r, &atoms[..k], w);
            let (na, nb) = (1 + r.below(3) as u32, 1 + r.below(3) as u32);
            let mut cache = Cache::default();
            let o = overlap(&tm, &mut cache, &facts, (a, na), (b, nb));
            if o == Overlap::Unknown {
                continue;
            }
            shown += 1;
            for v in 0..(1u64 << (3 * w)) {
                let mut env = Env::default();
                for (i, &x) in atoms.iter().enumerate() {
                    let crate::term::Node::Sym(id) = *tm.node(x) else {
                        unreachable!()
                    };
                    env.syms.insert(id, (v >> (w as u64 * i as u64)) & mask(w));
                }
                let mut memo = std::collections::HashMap::new();
                if !facts.iter().all(|&f| tm.eval(f, &env, &mut memo) == 1) {
                    continue;
                }
                let (va, vb) = (tm.eval(a, &env, &mut memo), tm.eval(b, &env, &mut memo));
                let d = va.wrapping_sub(vb) & mask(w);
                match o {
                    Overlap::Same => assert_eq!(d, 0, "round {round}: not the same at {v:#x}"),
                    _ => {
                        // bytes [va, va+na) and [vb, vb+nb) modulo 2^w share none
                        let touch = (0..na as u64).any(|i| (0..nb as u64).any(|j| (va + i) % m == (vb + j) % m));
                        assert!(!touch, "round {round}: accesses meet at {v:#x}");
                    }
                }
            }
        }
        assert!(shown > 100, "only {shown} relations shown");
    }

    #[test]
    fn disjoint_from_an_object() {
        // ctx = sp - 96, parser = sp - 80, p outside [ctx-ish, ..]: the access p + 91 - sp
        // lies outside a 16-byte window.
        let mut tm = Terms::new();
        let sp = tm.sym("sp", 32);
        let ctx = tm.sym("ctx", 32);
        let parser = tm.sym("parser", 32);
        let x = tm.sym("x", 32);
        let y = tm.sym("y", 32);
        let eight = tm.konst(32, 8);
        let x8 = tm.mul(x, eight);
        let p = tm.add(x8, y);
        let d1 = tm.sub(sp, ctx);
        let k96 = tm.konst(32, 0x60);
        let f1 = tm.eq(d1, k96);
        let d2 = tm.sub(sp, parser);
        let k80 = tm.konst(32, 0x50);
        let f2 = tm.eq(d2, k80);
        // !((p - parser - 8) <u 0x28 | (parser - p + 8) <u 8)
        let a = tm.sub(p, parser);
        let a = tm.add_const(a, 8u64.wrapping_neg());
        let k28 = tm.konst(32, 0x28);
        let a = tm.ult(a, k28);
        let b = tm.sub(parser, p);
        let b = tm.add_const(b, 8);
        let k8 = tm.konst(32, 8);
        let b = tm.ult(b, k8);
        let o = tm.or(a, b);
        let f3 = tm.not(o);
        // !((p - ctx - 4) <u 0x10) & !((ctx - p + 4) <u 4)
        let a = tm.sub(p, ctx);
        let a = tm.add_const(a, 4u64.wrapping_neg());
        let k16 = tm.konst(32, 0x10);
        let a = tm.ult(a, k16);
        let a = tm.not(a);
        let b = tm.sub(ctx, p);
        let b = tm.add_const(b, 4);
        let k4 = tm.konst(32, 4);
        let b = tm.ult(b, k4);
        let b = tm.not(b);
        let f4 = tm.and(a, b);
        // goal: !((p - sp + 91) <u 0x10)
        let g = tm.sub(p, sp);
        let g = tm.add_const(g, 91);
        let g = tm.ult(g, k16);
        let goal = tm.not(g);
        let mut cache = Cache::default();
        assert!(implies(&tm, &mut cache, &[f1, f2, f3, f4], goal));
        // Without the facts about the objects it does not follow.
        assert!(!implies(&tm, &mut cache, &[f1, f2, f4], goal));
    }
}
