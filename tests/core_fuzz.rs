//! Differential fuzzing of the trusted core: the normalising term constructors
//! (`cverif::term`) and the bit-blasting prover (`cverif::bv`).
//!
//! Every test builds expressions twice: once as a plain tree (`E`) with a
//! straightforward reference semantics written here, and once through the smart
//! constructors.  The two must agree on every input; the prover must agree with both.
//!
//! Deterministic (fixed seeds).  `CVERIF_FUZZ_ITERS=<n>` multiplies the iteration counts and
//! `CVERIF_FUZZ_SEED=<n>` selects a different set of cases.

use cverif::bv::{Prover, Verdict};
use cverif::term::{Env, Node, T, Terms};
use std::cell::RefCell;
use std::collections::HashMap;

// ----- PRNG ---------------------------------------------------------------------

struct Rng(u64);

fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(mix(seed) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: u64) -> u64 {
        (self.next() >> 11) % n
    }
    fn pick<X: Copy>(&mut self, xs: &[X]) -> X {
        xs[self.below(xs.len() as u64) as usize]
    }
}

/// `CVERIF_FUZZ_SEED=<n>` explores a different set of cases.
fn seed(test: u64) -> u64 {
    let k = std::env::var("CVERIF_FUZZ_SEED")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    test ^ mix(k).wrapping_mul((k != 0) as u64)
}

fn iters(default: u64) -> u64 {
    let k = std::env::var("CVERIF_FUZZ_ITERS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(1);
    default * k.max(1)
}

// ----- reference expressions ------------------------------------------------------

fn mk(w: u8) -> u64 {
    if w >= 64 { u64::MAX } else { (1u64 << w) - 1 }
}

fn sx(v: u64, w: u8) -> i64 {
    let sh = 64 - w as u32;
    ((v << sh) as i64) >> sh
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum U {
    Neg,
    Not,
    Clz,
    Nonzero,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum B {
    Add,
    Sub,
    Mul,
    UDiv,
    SDiv,
    URem,
    SRem,
    And,
    Or,
    Xor,
    Shl,
    LShr,
    AShr,
    Implies,
    Eq,
    Ne,
    Ult,
    Slt,
    Ule,
    Sle,
}

#[derive(Clone, Debug)]
enum E {
    Const(u8, u64),
    /// (width, index)
    Sym(u8, u8),
    Un(U, Box<E>),
    Bin(B, Box<E>, Box<E>),
    Scale(Box<E>, u64),
    AddConst(Box<E>, u64),
    /// Shift by a constant: 0 = shl_c, 1 = lshr_c, 2 = ashr_c.
    ShC(u8, Box<E>, u32),
    Extract(Box<E>, u8, u8),
    /// zext (false) / sext (true) to the given width.
    Ext(bool, Box<E>, u8),
    Resize(Box<E>, u8, bool),
    Concat(Box<E>, Box<E>),
    Load(u32, Box<E>, u8),
    Ite(Box<E>, Box<E>, Box<E>),
    Sum(u8, Vec<(E, u64)>, u64),
}
use E::*;

fn bx(e: E) -> Box<E> {
    Box::new(e)
}
fn bin(op: B, a: E, b: E) -> E {
    Bin(op, bx(a), bx(b))
}

impl E {
    fn width(&self) -> u8 {
        match self {
            Const(w, _) | Sym(w, _) | Sum(w, _, _) => *w,
            Un(U::Nonzero, _) => 1,
            Un(_, a) | Scale(a, _) | AddConst(a, _) | ShC(_, a, _) => a.width(),
            Bin(op, a, _) => match op {
                B::Eq | B::Ne | B::Ult | B::Slt | B::Ule | B::Sle => 1,
                _ => a.width(),
            },
            Extract(_, _, w) | Ext(_, _, w) | Resize(_, w, _) => *w,
            Concat(h, l) => h.width() + l.width(),
            Load(_, _, n) => n * 8,
            Ite(_, a, _) => a.width(),
        }
    }

    fn kids_mut(&mut self) -> Vec<&mut E> {
        match self {
            Const(..) | Sym(..) => vec![],
            Un(_, a)
            | Scale(a, _)
            | AddConst(a, _)
            | ShC(_, a, _)
            | Extract(a, _, _)
            | Ext(_, a, _)
            | Resize(a, _, _)
            | Load(_, a, _) => {
                vec![a]
            }
            Bin(_, a, b) | Concat(a, b) => vec![a, b],
            Ite(c, a, b) => vec![c, a, b],
            Sum(_, ts, _) => ts.iter_mut().map(|t| &mut t.0).collect(),
        }
    }

    fn kids(&self) -> Vec<E> {
        let mut c = self.clone();
        c.kids_mut().into_iter().map(|k| k.clone()).collect()
    }
}

/// A concrete input: symbol values and memory are functions of the seed.
struct REnv {
    seed: u64,
    /// Overrides the value of every symbol with index 0.
    x0: Option<u64>,
    /// Symbol values are reduced modulo this (for exhaustive enumeration); 0 = edge-biased values.
    exhaustive: Option<u64>,
    /// Memory bytes are restricted to these bits (to make coincidences likely).
    byte_mask: u8,
    reads: RefCell<Vec<(u32, u64, u8)>>,
}

impl REnv {
    fn new(seed: u64) -> REnv {
        REnv {
            seed,
            x0: None,
            exhaustive: None,
            byte_mask: 0xff,
            reads: RefCell::new(Vec::new()),
        }
    }
    fn sym(&self, w: u8, i: u8) -> u64 {
        if let (Some(v), 0) = (self.x0, i) {
            return v & mk(w);
        }
        if let Some(bits) = self.exhaustive {
            // Assignment number `bits`: each (width, index) takes its own slice (see `exhaustive_slot`).
            return (bits >> exhaustive_slot(w, i)) & mk(w);
        }
        let mut r = Rng::new(mix(self.seed ^ ((w as u64) << 8 | i as u64).wrapping_mul(0x1234_5677)));
        edge(&mut r, w)
    }
    fn byte(&self, mem: u32, addr: u64) -> u8 {
        let b = mix(self.seed ^ mix((mem as u64) << 40 ^ addr)) as u8 & self.byte_mask;
        self.reads.borrow_mut().push((mem, addr, b));
        b
    }
}

/// Bit position of symbol (w, i) in an exhaustive assignment number; set by the exhaustive tests.
fn exhaustive_slot(w: u8, i: u8) -> u32 {
    if w == 1 { 62 } else { i as u32 * w as u32 }
}

fn clz(v: u64, w: u8) -> u64 {
    if v == 0 {
        w as u64
    } else {
        (v.leading_zeros() - (64 - w as u32)) as u64
    }
}

fn udiv(x: u64, y: u64) -> u64 {
    x.checked_div(y).unwrap_or(0)
}

fn sdiv(x: u64, y: u64, w: u8) -> u64 {
    let (a, b) = (sx(x, w), sx(y, w));
    (if b == 0 { 0 } else { a.wrapping_div(b) }) as u64 & mk(w)
}

fn ev(e: &E, env: &REnv) -> u64 {
    let m = mk(e.width());
    let v = match e {
        Const(_, v) => *v,
        Sym(w, i) => env.sym(*w, *i),
        Un(op, a) => {
            let x = ev(a, env);
            match op {
                U::Neg => x.wrapping_neg(),
                U::Not => !x,
                U::Clz => clz(x, a.width()),
                U::Nonzero => (x != 0) as u64,
            }
        }
        Bin(op, a, b) => {
            let w = a.width();
            let (x, y) = (ev(a, env), ev(b, env));
            let (sa, sb) = (sx(x, w), sx(y, w));
            match op {
                B::Add => x.wrapping_add(y),
                B::Sub => x.wrapping_sub(y),
                B::Mul => x.wrapping_mul(y),
                B::UDiv => udiv(x, y),
                B::SDiv => sdiv(x, y, w),
                B::URem => x.wrapping_sub(udiv(x, y).wrapping_mul(y)),
                B::SRem => x.wrapping_sub(sdiv(x, y, w).wrapping_mul(y)),
                B::And => x & y,
                B::Or => x | y,
                B::Xor => x ^ y,
                B::Shl => {
                    if y >= w as u64 {
                        0
                    } else {
                        x << y
                    }
                }
                B::LShr => {
                    if y >= w as u64 {
                        0
                    } else {
                        x >> y
                    }
                }
                B::AShr => (sa >> y.min(w as u64 - 1)) as u64,
                B::Implies => !x | y,
                B::Eq => (x == y) as u64,
                B::Ne => (x != y) as u64,
                B::Ult => (x < y) as u64,
                B::Ule => (x <= y) as u64,
                B::Slt => (sa < sb) as u64,
                B::Sle => (sa <= sb) as u64,
            }
        }
        Scale(a, c) => ev(a, env).wrapping_mul(*c),
        AddConst(a, c) => ev(a, env).wrapping_add(*c),
        ShC(kind, a, c) => {
            let w = a.width();
            let x = ev(a, env);
            match kind {
                0 if *c >= w as u32 => 0,
                0 => x << c,
                1 if *c >= w as u32 => 0,
                1 => x >> c,
                _ => (sx(x, w) >> (*c).min(w as u32 - 1)) as u64,
            }
        }
        Extract(a, lo, _) => ev(a, env) >> lo,
        Ext(signed, a, _) => {
            let x = ev(a, env);
            if *signed { sx(x, a.width()) as u64 } else { x }
        }
        Resize(a, _, signed) => {
            let x = ev(a, env);
            if *signed { sx(x, a.width()) as u64 } else { x }
        }
        Concat(h, l) => ev(h, env) << l.width() | ev(l, env),
        Load(mem, a, n) => {
            let base = ev(a, env);
            let am = mk(a.width());
            let mut v = 0u64;
            for i in (0..*n as u64).rev() {
                v = v << 8 | env.byte(*mem, base.wrapping_add(i) & am) as u64;
            }
            v
        }
        Ite(c, a, b) => {
            // Evaluate both arms so that every load is recorded.
            let (c, a, b) = (ev(c, env), ev(a, env), ev(b, env));
            if c == 1 { a } else { b }
        }
        Sum(_, ts, k) => ts
            .iter()
            .fold(*k, |acc, (t, c)| acc.wrapping_add(ev(t, env).wrapping_mul(*c))),
    };
    v & m
}

type Syms = HashMap<(u8, u8), T>;

fn build(e: &E, tm: &mut Terms, sy: &mut Syms) -> T {
    match e {
        Const(w, v) => tm.konst(*w, *v),
        Sym(w, i) => *sy.entry((*w, *i)).or_insert_with(|| tm.sym(&format!("s{w}_{i}"), *w)),
        Un(op, a) => {
            let a = build(a, tm, sy);
            match op {
                U::Neg => tm.neg(a),
                U::Not => tm.not(a),
                U::Clz => tm.clz(a),
                U::Nonzero => tm.nonzero(a),
            }
        }
        Bin(op, a, b) => {
            let (a, b) = (build(a, tm, sy), build(b, tm, sy));
            match op {
                B::Add => tm.add(a, b),
                B::Sub => tm.sub(a, b),
                B::Mul => tm.mul(a, b),
                B::UDiv => tm.udiv(a, b),
                B::SDiv => tm.sdiv(a, b),
                B::URem => tm.urem(a, b),
                B::SRem => tm.srem(a, b),
                B::And => tm.and(a, b),
                B::Or => tm.or(a, b),
                B::Xor => tm.xor(a, b),
                B::Shl => tm.shl(a, b),
                B::LShr => tm.lshr(a, b),
                B::AShr => tm.ashr(a, b),
                B::Implies => tm.implies(a, b),
                B::Eq => tm.eq(a, b),
                B::Ne => tm.ne(a, b),
                B::Ult => tm.ult(a, b),
                B::Slt => tm.slt(a, b),
                B::Ule => tm.ule(a, b),
                B::Sle => tm.sle(a, b),
            }
        }
        Scale(a, c) => {
            let a = build(a, tm, sy);
            tm.scale(a, *c)
        }
        AddConst(a, c) => {
            let a = build(a, tm, sy);
            tm.add_const(a, *c)
        }
        ShC(kind, a, c) => {
            let a = build(a, tm, sy);
            match kind {
                0 => tm.shl_c(a, *c),
                1 => tm.lshr_c(a, *c),
                _ => tm.ashr_c(a, *c),
            }
        }
        Extract(a, lo, w) => {
            let a = build(a, tm, sy);
            if *lo == 0 {
                tm.trunc(a, *w)
            } else {
                tm.extract(a, *lo, *w)
            }
        }
        Ext(signed, a, w) => {
            let a = build(a, tm, sy);
            if *signed { tm.sext(a, *w) } else { tm.zext(a, *w) }
        }
        Resize(a, w, signed) => {
            let a = build(a, tm, sy);
            tm.resize(a, *w, *signed)
        }
        Concat(h, l) => {
            let (h, l) = (build(h, tm, sy), build(l, tm, sy));
            tm.concat(h, l)
        }
        Load(mem, a, n) => {
            let a = build(a, tm, sy);
            tm.load(*mem, a, *n)
        }
        Ite(c, a, b) => {
            let (c, a, b) = (build(c, tm, sy), build(a, tm, sy), build(b, tm, sy));
            tm.ite(c, a, b)
        }
        Sum(w, ts, k) => {
            let ts = ts.iter().map(|(t, c)| (build(t, tm, sy), *c)).collect();
            tm.mk_sum(*w, ts, *k)
        }
    }
}

/// The reference value of `e` and the matching environment for `Terms::eval`.
fn reference(e: &[&E], env: &REnv, tm: &Terms, sy: &Syms) -> (Vec<u64>, Env) {
    env.reads.borrow_mut().clear();
    let vals = e.iter().map(|e| ev(e, env)).collect();
    let mut out = Env::default();
    for (&(w, i), &t) in sy {
        if let Node::Sym(id) = *tm.node(t) {
            out.syms.insert(id, env.sym(w, i));
        }
    }
    for &(mem, addr, b) in env.reads.borrow().iter() {
        out.mem.insert((mem, addr), b);
    }
    (vals, out)
}

/// Build `e` and compare against the reference under every environment.
fn mismatch(e: &E, tm: &mut Terms, sy: &mut Syms, envs: &[REnv]) -> Option<String> {
    let t = build(e, tm, sy);
    if tm.width(t) != e.width() {
        return Some(format!("width {} instead of {}", tm.width(t), e.width()));
    }
    for env in envs {
        let (want, tenv) = reference(&[e], env, tm, sy);
        let got = tm.eval(t, &tenv, &mut HashMap::new());
        if got != want[0] {
            return Some(format!(
                "reference {:#x}, term {:#x}\n  term: {}\n  syms: {:?}",
                want[0],
                got,
                tm.show(t),
                sy.keys().map(|&(w, i)| (w, i, env.sym(w, i))).collect::<Vec<_>>()
            ));
        }
    }
    None
}

fn candidates(e: &E) -> Vec<E> {
    let w = e.width();
    let ks = e.kids();
    let mut out: Vec<E> = ks.iter().filter(|k| k.width() == w).cloned().collect();
    if !ks.is_empty() {
        out.extend([Const(w, 0), Const(w, 1), Sym(w, 0)]);
    }
    for (i, k) in ks.iter().enumerate() {
        for c in candidates(k) {
            let mut n = e.clone();
            *n.kids_mut()[i] = c;
            out.push(n);
        }
    }
    out
}

fn shrink(mut e: E, fails: &dyn Fn(&E) -> bool) -> E {
    'outer: loop {
        for c in candidates(&e) {
            if fails(&c) {
                e = c;
                continue 'outer;
            }
        }
        return e;
    }
}

fn assert_sound(e: &E, tm: &mut Terms, sy: &mut Syms, envs: &[REnv], what: &str) {
    if let Some(msg) = mismatch(e, tm, sy, envs) {
        let fresh = |e: &E| mismatch(e, &mut Terms::new(), &mut Syms::new(), envs);
        let small = shrink(e.clone(), &|e| fresh(e).is_some());
        match fresh(&small) {
            Some(m2) => panic!("{what}: normaliser disagrees with reference\n  expr: {small:?}\n  {m2}"),
            None => panic!(
                "{what}: normaliser disagrees with reference (not reproducible in a fresh term store)\n  expr: {e:?}\n  {msg}"
            ),
        }
    }
}

// ----- generators -----------------------------------------------------------------

const MAGIC: &[u64] = &[
    0xCCCC_CCCD,
    0x9249_2493,
    0x2492_4925,
    0xAAAA_AAAB,
    0x51EB_851F,
    0x6666_6667,
    0x8888_8889,
    0x38E3_8E39,
    0xCCCD,
    0xAAAB,
    0xCD,
    0xAB,
    0x1_0000_0000,
    0xCCCC_CCCC_CCCC_CCCD,
];
const DIVS: &[u64] = &[
    3, 5, 7, 9, 10, 11, 12, 13, 25, 100, 641, 1000, 6, 14, 60, 255, 257, 65537,
];

fn edge(r: &mut Rng, w: u8) -> u64 {
    let m = mk(w);
    let smin = 1u64 << (w - 1);
    let bit = |r: &mut Rng| 1u64 << r.below(w as u64);
    let v = match r.below(20) {
        0 => 0,
        1 => 1,
        2 => m,
        3 => m - 1,
        4 => smin,
        5 => smin.wrapping_sub(1),
        6 => smin + 1,
        7 => bit(r),
        8 => bit(r) - 1,
        9 => bit(r) + 1,
        10 => r.below(20),
        11 => r.pick(MAGIC),
        12 | 13 => {
            let d = r.pick(DIVS);
            let kmax = m / d;
            let k = if r.below(2) == 0 {
                kmax.saturating_sub(r.below(4))
            } else {
                r.next() % (kmax + 1)
            };
            k.wrapping_mul(d).wrapping_add(r.below(3)).wrapping_sub(1)
        }
        14 => m.wrapping_sub(r.below(20)),
        15 => r.below(20).wrapping_neg(),
        16 => r.pick(DIVS),
        17 => (w as u64 + r.below(5)).wrapping_sub(2),
        _ => r.next(),
    };
    v & m
}

#[derive(Clone)]
struct Cfg {
    /// Widths the generator picks from when it needs "some other width".
    widths: Vec<u8>,
    /// Widths that have symbols; empty = every width.
    sym_widths: Vec<u8>,
    /// 0 = no loads, 1 = constant addresses only, 2 = anything.
    loads: u8,
    div: bool,
    maxw: u8,
}

fn leaf(r: &mut Rng, w: u8, c: &Cfg) -> E {
    if r.below(3) == 0 {
        return Const(w, edge(r, w));
    }
    if c.sym_widths.is_empty() || c.sym_widths.contains(&w) {
        return Sym(w, r.below(if w == 1 { 1 } else { 2 }) as u8);
    }
    let sw = r.pick(&c.sym_widths);
    Resize(
        bx(Sym(sw, r.below(if sw == 1 { 1 } else { 2 }) as u8)),
        w,
        r.below(2) == 0,
    )
}

fn gen_cmp(r: &mut Rng, d: u32, c: &Cfg) -> E {
    let w = r.pick(&c.widths);
    let op = r.pick(&[B::Eq, B::Ne, B::Ult, B::Slt, B::Ule, B::Sle, B::Eq, B::Ult, B::Slt]);
    let a = generate(r, w, d, c);
    let b = if r.below(3) == 0 {
        Const(w, edge(r, w))
    } else {
        generate(r, w, d, c)
    };
    if r.below(2) == 0 { bin(op, a, b) } else { bin(op, b, a) }
}

fn generate(r: &mut Rng, w: u8, d: u32, c: &Cfg) -> E {
    if d == 0 || r.below(8) == 0 {
        return leaf(r, w, c);
    }
    let d = d - 1;
    if w == 1 && r.below(2) == 0 {
        return gen_cmp(r, d, c);
    }
    for _ in 0..64 {
        let e = match r.below(36) {
            0 | 1 => bin(B::Add, generate(r, w, d, c), generate(r, w, d, c)),
            2 => bin(B::Sub, generate(r, w, d, c), generate(r, w, d, c)),
            3 => bin(B::Mul, generate(r, w, d, c), generate(r, w, d, c)),
            k @ 4..=7 if c.div => {
                let op = [B::UDiv, B::SDiv, B::URem, B::SRem][k as usize - 4];
                let b = if r.below(2) == 0 {
                    Const(w, edge(r, w))
                } else {
                    generate(r, w, d, c)
                };
                bin(op, generate(r, w, d, c), b)
            }
            8 => bin(B::And, generate(r, w, d, c), generate(r, w, d, c)),
            9 => bin(B::Or, generate(r, w, d, c), generate(r, w, d, c)),
            10 => bin(B::Xor, generate(r, w, d, c), generate(r, w, d, c)),
            k @ 11..=13 => {
                let op = [B::Shl, B::LShr, B::AShr][k as usize - 11];
                let b = if r.below(2) == 0 {
                    Const(w, r.below(w as u64 + 3))
                } else {
                    generate(r, w, d, c)
                };
                bin(op, generate(r, w, d, c), b)
            }
            14 => Un(U::Neg, bx(generate(r, w, d, c))),
            15 => Un(U::Not, bx(generate(r, w, d, c))),
            16 => Un(U::Clz, bx(generate(r, w, d, c))),
            17 => Scale(
                bx(generate(r, w, d, c)),
                if r.below(2) == 0 { edge(r, w) } else { edge(r, 64) },
            ),
            18 => AddConst(
                bx(generate(r, w, d, c)),
                if r.below(2) == 0 { edge(r, w) } else { edge(r, 64) },
            ),
            19 => ShC(r.below(3) as u8, bx(generate(r, w, d, c)), r.below(w as u64 + 4) as u32),
            20 | 21 => {
                let ws: Vec<u8> = c.widths.iter().copied().filter(|&x| x > w).collect();
                if ws.is_empty() {
                    continue;
                }
                let wa = r.pick(&ws);
                let lo = if r.below(3) == 0 {
                    0
                } else {
                    r.below((wa - w) as u64 + 1) as u8
                };
                Extract(bx(generate(r, wa, d, c)), lo, w)
            }
            22 | 23 => {
                let ws: Vec<u8> = c.widths.iter().copied().filter(|&x| x < w).collect();
                if ws.is_empty() {
                    continue;
                }
                {
                    let wa = r.pick(&ws);
                    Ext(r.below(2) == 0, bx(generate(r, wa, d, c)), w)
                }
            }
            24 => {
                let wa = r.pick(&c.widths);
                Resize(bx(generate(r, wa, d, c)), w, r.below(2) == 0)
            }
            25 if w >= 2 => {
                let wl = 1 + r.below(w as u64 - 1) as u8;
                Concat(bx(generate(r, w - wl, d, c)), bx(generate(r, wl, d, c)))
            }
            26 | 27 if c.loads > 0 && w.is_multiple_of(8) && w <= 64 => {
                let addr = match (c.loads, r.below(6)) {
                    (1, _) | (_, 0) => Const(32, 0x100 + r.below(12)),
                    (_, 1 | 2) => AddConst(bx(Sym(32, r.below(2) as u8)), r.below(6)),
                    (_, 3) if c.maxw >= 32 => generate(r, 32, d, c),
                    (_, 4) => AddConst(bx(Sym(8, r.below(2) as u8)), r.below(4)),
                    _ => bin(B::Add, Sym(32, 0), Ext(false, bx(Sym(8, 0)), 32)),
                };
                Load(r.below(2) as u32, bx(addr), w / 8)
            }
            28 | 29 => Ite(
                bx(generate(r, 1, d, c)),
                bx(generate(r, w, d, c)),
                bx(generate(r, w, d, c)),
            ),
            30 => {
                let n = 1 + r.below(4);
                let ts = (0..n)
                    .map(|_| {
                        (
                            generate(r, w, d, c),
                            if r.below(3) == 0 {
                                r.below(5).wrapping_sub(2)
                            } else {
                                edge(r, 64)
                            },
                        )
                    })
                    .collect();
                Sum(w, ts, edge(r, 64))
            }
            31 => bin(B::Implies, generate(r, w, d, c), generate(r, w, d, c)),
            32 if w == 1 => {
                let wa = r.pick(&c.widths);
                Un(U::Nonzero, bx(generate(r, wa, d, c)))
            }
            33 if w == 1 => gen_cmp(r, d, c),
            _ => continue,
        };
        debug_assert_eq!(e.width(), w);
        return e;
    }
    leaf(r, w, c)
}

fn envs(seed: u64, n: u64) -> Vec<REnv> {
    (0..n).map(|i| REnv::new(mix(seed).wrapping_add(i))).collect()
}

// ----- 1. constructor soundness ------------------------------------------------------

#[test]
fn constructors_random_trees() {
    let cfg = Cfg {
        widths: vec![1, 3, 8, 16, 29, 32, 33, 64],
        sym_widths: vec![],
        loads: 2,
        div: true,
        maxw: 64,
    };
    let mut r = Rng::new(seed(1));
    let mut tm = Terms::new();
    let mut sy = Syms::new();
    for i in 0..iters(30_000) {
        // A fresh store now and then: term ids influence canonical orderings.
        if i % 500 == 0 {
            tm = Terms::new();
            sy = Syms::new();
        }
        let w = r.pick(&cfg.widths);
        let depth = 1 + r.below(4) as u32;
        let e = generate(&mut r, w, depth, &cfg);
        assert_sound(&e, &mut tm, &mut sy, &envs(i, 12), "random tree");
    }
}

#[test]
fn constructors_small_widths_exhaustive() {
    // Every assignment of two w-bit symbols and one boolean.
    let mut r = Rng::new(seed(2));
    for round in 0..iters(40) {
        let w = r.pick(&[2u8, 3, 4, 5]);
        let cfg = Cfg {
            widths: vec![1, w, w + 1, 2 * w],
            sym_widths: vec![1, w],
            loads: 0,
            div: true,
            maxw: 2 * w,
        };
        let all: Vec<REnv> = (0..1u64 << (2 * w))
            .flat_map(|a| [a, a | 1 << 62])
            .map(|a| REnv {
                exhaustive: Some(a),
                ..REnv::new(0)
            })
            .collect();
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        for _ in 0..(if w >= 5 { 40 } else { 150 }) {
            let tw = r.pick(&cfg.widths);
            let depth = 1 + r.below(4) as u32;
            let e = generate(&mut r, tw, depth, &cfg);
            assert_sound(&e, &mut tm, &mut sy, &all, &format!("exhaustive w={w} round {round}"));
        }
    }
}

/// `Terms::subst`: replacing a term by the constant it equals under an assignment, and a
/// one-bit term by its truth value, changes no value under that assignment.  This is what
/// the prover's use of path facts rests on (`Ctx::check`).  Random trees at machine widths,
/// and every assignment at small widths.
#[test]
fn substitution_of_known_terms() {
    let mut r = Rng::new(seed(7));
    for round in 0..iters(60) {
        let small = round % 2 == 0;
        let w = if small {
            r.pick(&[2u8, 3, 4])
        } else {
            r.pick(&[8u8, 16, 32])
        };
        let cfg = Cfg {
            widths: vec![1, w, w + 1, 2 * w],
            sym_widths: vec![1, w],
            loads: 0,
            div: true,
            maxw: 2 * w,
        };
        let all: Vec<REnv> = if small {
            (0..1u64 << (2 * w))
                .flat_map(|a| [a, a | 1 << 62])
                .map(|a| REnv {
                    exhaustive: Some(a),
                    ..REnv::new(0)
                })
                .collect()
        } else {
            envs(round, 24)
        };
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        for _ in 0..60 {
            let (ew, d0) = (r.pick(&cfg.widths), 2 + r.below(3) as u32);
            let e = generate(&mut r, ew, d0, &cfg);
            // What is "known": two terms of the same symbols, one of them a condition.
            let (d1, d2) = (1 + r.below(2) as u32, 1 + r.below(2) as u32);
            let known = [generate(&mut r, 1, d1, &cfg), generate(&mut r, w, d2, &cfg)];
            let t = build(&e, &mut tm, &mut sy);
            let kt: Vec<T> = known.iter().map(|k| build(k, &mut tm, &mut sy)).collect();
            for env in &all {
                let (vals, tenv) = reference(&[&e, &known[0], &known[1]], env, &tm, &sy);
                let mut map = HashMap::new();
                for (i, &k) in kt.iter().enumerate() {
                    if !matches!(tm.node(k), Node::Const(_)) {
                        let c = tm.konst(tm.width(k), vals[i + 1]);
                        map.insert(k, c);
                    }
                }
                let t2 = tm.subst(t, &map, &mut HashMap::new());
                assert_eq!(tm.width(t2), tm.width(t));
                let got = tm.eval(t2, &tenv, &mut HashMap::new());
                assert_eq!(
                    got,
                    vals[0],
                    "substitution changed a value\n  term: {}\n  after: {}",
                    tm.show(t),
                    tm.show(t2)
                );
            }
        }
    }
}

/// Choices on one condition, as state merging builds them (a value that is one thing where
/// a branch condition holds and another elsewhere, nested and combined), and their
/// resolution once the condition is decided: `Terms::resolve` must agree with the term it
/// was given wherever the condition has the value assumed.
#[test]
fn merged_choices_exhaustive() {
    let mut r = Rng::new(seed(9));
    for round in 0..iters(40) {
        let w = r.pick(&[2u8, 3, 4]);
        let cfg = Cfg {
            widths: vec![1, w, w + 1, 2 * w],
            sym_widths: vec![1, w],
            loads: 0,
            div: false,
            maxw: 2 * w,
        };
        let all: Vec<REnv> = (0..1u64 << (2 * w))
            .flat_map(|a| [a, a | 1 << 62])
            .map(|a| REnv {
                exhaustive: Some(a),
                ..REnv::new(0)
            })
            .collect();
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        for _ in 0..120 {
            let c = if r.below(3) == 0 {
                Sym(1, 0)
            } else {
                gen_cmp(&mut r, 1, &cfg)
            };
            let tw = r.pick(&[w, w, 1]);
            let g = |r: &mut Rng, w: u8| {
                let d = r.below(3) as u32;
                generate(r, w, d, &cfg)
            };
            let k = |r: &mut Rng, w: u8| Const(w, edge(r, w));
            let pick = |a: E, b: E| Ite(bx(c.clone()), bx(a), bx(b));
            let e = match r.below(10) {
                0 => pick(pick(g(&mut r, tw), g(&mut r, tw)), g(&mut r, tw)),
                1 => pick(g(&mut r, tw), pick(g(&mut r, tw), g(&mut r, tw))),
                2 => pick(k(&mut r, 1), g(&mut r, 1)),
                3 => pick(g(&mut r, 1), k(&mut r, 1)),
                4 => bin(B::Eq, pick(k(&mut r, w), g(&mut r, w)), k(&mut r, w)),
                5 => bin(B::Eq, pick(g(&mut r, w), k(&mut r, w)), k(&mut r, w)),
                6 => bin(
                    B::Add,
                    pick(g(&mut r, tw), g(&mut r, tw)),
                    pick(g(&mut r, tw), g(&mut r, tw)),
                ),
                7 => {
                    let both = bin(B::And, c.clone(), gen_cmp(&mut r, 1, &cfg));
                    Ite(bx(both), bx(pick(g(&mut r, tw), g(&mut r, tw))), bx(g(&mut r, tw)))
                }
                8 => Ite(
                    bx(Un(U::Not, bx(c.clone()))),
                    bx(g(&mut r, tw)),
                    bx(pick(g(&mut r, tw), g(&mut r, tw))),
                ),
                _ => bin(
                    B::Ult,
                    pick(g(&mut r, w), g(&mut r, w)),
                    pick(k(&mut r, w), g(&mut r, w)),
                ),
            };
            let what = format!("merged choice w={w} round {round}");
            assert_sound(&e, &mut tm, &mut sy, &all, &what);
            let (t, ct) = (build(&e, &mut tm, &mut sy), build(&c, &mut tm, &mut sy));
            for value in [false, true] {
                let res = tm.resolve(t, ct, value, &mut HashMap::new());
                for env in &all {
                    let (want, tenv) = reference(&[&e, &c], env, &tm, &sy);
                    if (want[1] == 1) != value {
                        continue;
                    }
                    let got = tm.eval(res, &tenv, &mut HashMap::new());
                    assert_eq!(
                        got,
                        want[0],
                        "{what}: resolved for condition {value}\n  expr: {e:?}\n  cond: {c:?}\n  term: {}\n  resolved: {}",
                        tm.show(t),
                        tm.show(res)
                    );
                }
            }
        }
    }
}

/// Loads, their pieces and their reassembly: the rules that split and merge memory reads.
#[test]
fn constructors_memory_shapes() {
    fn piece(r: &mut Rng) -> E {
        let base = match r.below(4) {
            0 => Const(32, 0xffff_fffc + r.below(6)),
            1 => AddConst(bx(Sym(32, 1)), r.below(4)),
            _ => AddConst(bx(Sym(32, 0)), r.below(8)),
        };
        let n = r.pick(&[1u8, 1, 2, 2, 4, 8]);
        let l = Load(r.below(6).min(1) as u32 ^ 1, bx(base), n);
        match r.below(4) {
            0 => {
                // A byte-aligned slice.
                let lo = r.below(n as u64) as u8;
                let len = 1 + r.below((n - lo) as u64) as u8;
                Extract(bx(l), 8 * lo, 8 * len)
            }
            1 => {
                let lo = r.below(n as u64 * 8) as u8;
                let w = 1 + r.below((n * 8 - lo) as u64) as u8;
                Extract(bx(l), lo, w)
            }
            _ => l,
        }
    }
    fn glue(r: &mut Rng, d: u32) -> E {
        if d == 0 {
            return piece(r);
        }
        let (h, l) = (glue(r, d - 1), glue(r, d - 1));
        if h.width() + l.width() > 64 {
            return h;
        }
        let c = Concat(bx(h), bx(l));
        let w = c.width();
        match r.below(5) {
            0 => {
                let lo = r.below(w as u64) as u8;
                let n = 1 + r.below((w - lo) as u64) as u8;
                Extract(bx(c), lo, n)
            }
            1 if w < 64 => Ext(r.below(2) == 0, bx(c), 64),
            _ => c,
        }
    }
    let mut r = Rng::new(seed(10));
    let mut tm = Terms::new();
    let mut sy = Syms::new();
    for i in 0..iters(20_000) {
        if i % 300 == 0 {
            tm = Terms::new();
            sy = Syms::new();
        }
        let d = r.below(4) as u32;
        let a = glue(&mut r, d);
        let e = match r.below(3) {
            0 => {
                let b = glue(&mut r, d);
                let w = a.width().min(b.width());
                bin(
                    r.pick(&[B::Eq, B::Ult, B::Sub, B::Xor]),
                    Extract(bx(a), 0, w),
                    Extract(bx(b), 0, w),
                )
            }
            _ => a,
        };
        assert_sound(&e, &mut tm, &mut sy, &envs(i, 6), "memory shape");
    }
}

/// The smallest (M, s) with floor(M*x / 2^s) == x / d for all n-bit x (M may need n+1 bits).
fn umagic(d: u64, n: u32) -> (u128, u32) {
    for s in n..=2 * n {
        let p = 1u128 << s;
        let m = p.div_ceil(d as u128);
        if m * d as u128 - p <= 1u128 << (s - n) {
            return (m, s);
        }
    }
    unreachable!()
}

fn smagic(d: u64, n: u32) -> (u128, u32) {
    for s in n..=2 * n {
        let p = 1u128 << s;
        let m = p.div_ceil(d as u128);
        if m * d as u128 - p <= 1u128 << (s + 1 - n) && m < 1u128 << n {
            return (m, s);
        }
    }
    unreachable!()
}

/// Inputs on which wrong reciprocals show: multiples of d and their neighbours, extremes.
fn div_inputs(r: &mut Rng, d: u64, n: u8) -> Vec<u64> {
    let m = mk(n);
    if n <= 8 {
        return (0..=m).collect();
    }
    let mut v = vec![
        0,
        1,
        m,
        m - 1,
        m >> 1,
        (m >> 1) + 1,
        (m >> 1) + 2,
        (m >> 1) - 1,
        d,
        d - 1,
        d + 1,
    ];
    let d = d.max(1);
    let kmax = m / d;
    for i in 0..200u64 {
        let k = match i % 4 {
            0 => kmax - r.below(kmax.min(64) + 1).min(kmax),
            1 => (kmax / 2).saturating_sub(32) + r.below(64),
            2 => r.next() % (kmax + 1),
            _ => r.below(64).min(kmax),
        };
        for off in [0u64, 1, d - 1] {
            v.push(k.wrapping_mul(d).wrapping_add(off) & m);
            v.push((k.wrapping_mul(d).wrapping_add(off)).wrapping_neg() & m);
        }
    }
    for _ in 0..40 {
        v.push(r.next() & m);
    }
    v
}

fn contains_div(tm: &Terms, t: T, seen: &mut std::collections::HashSet<T>) -> bool {
    if !seen.insert(t) {
        return false;
    }
    let n = tm.node(t).clone();
    matches!(n, Node::UDiv(..) | Node::SDiv(..))
        || Prover::children_of(&n).into_iter().any(|k| contains_div(tm, k, seen))
}

/// The instruction sequences compilers emit for division by a constant — and near misses.
#[test]
fn division_by_multiplication_shapes() {
    let mut r = Rng::new(seed(3));
    let mut recognised = 0u64;
    let mut exact = 0u64;
    for i in 0..iters(6_000) {
        let n: u8 = r.pick(&[8u8, 8, 16, 16, 32, 32, 32]);
        let nn = n as u32;
        let d = match r.below(4) {
            0 => 2 + r.below(30),
            1 => r.pick(DIVS),
            2 => edge(&mut r, n),
            _ => 3 + 2 * r.below(500),
        } & mk(n);
        let d = if d < 2 { 3 } else { d };
        let x = Sym(n, 0);
        let perturb = r.below(3) == 0;
        let signed = r.below(2) == 0;
        let ds = if signed { d & (mk(n) >> 1) } else { d };
        let ds = if ds < 2 { 3 } else { ds };
        let (mut m, mut s) = if signed { smagic(ds, nn) } else { umagic(ds, nn) };
        if perturb {
            match r.below(6) {
                0 => m += 1,
                1 => m -= 1,
                2 => s += 1,
                3 => s = s.saturating_sub(1).max(nn),
                4 => m ^= 1u128 << r.below(nn as u64),
                _ => m += 2,
            }
        }
        // Width of the product.
        let big: u8 = if n == 32 { 64 } else { r.pick(&[2 * n, 32, 64]) };
        let hi_of = |x: &E, m: u64, signed: bool| -> E {
            let xe = Ext(signed, bx(x.clone()), big);
            let p = if i % 2 == 0 {
                bin(B::Mul, xe, Const(big, m))
            } else {
                Scale(bx(xe), m)
            };
            Extract(bx(p), n, n)
        };
        let q = if !signed {
            if m >> nn == 0 && r.below(4) != 0 {
                // hi(M * x) >> (s - n), or the whole product shifted.
                if r.below(2) == 0 {
                    ShC(1, bx(hi_of(&x, m as u64, false)), s - nn)
                } else {
                    let xe = Ext(false, bx(x.clone()), big);
                    let p = bin(B::Mul, Const(big, m as u64), xe);
                    if s < big as u32 {
                        Extract(bx(ShC(1, bx(p), s)), 0, n)
                    } else {
                        Const(n, 0)
                    }
                }
            } else {
                // t = hi(M' * x); (t + ((x - t) >> 1)) >> (s - n - 1)
                let t = hi_of(&x, m as u64 & mk(n), false);
                let half = ShC(1, bx(bin(B::Sub, x.clone(), t.clone())), 1);
                let sum = if r.below(2) == 0 {
                    bin(B::Add, half, t)
                } else {
                    bin(B::Add, t, half)
                };
                ShC(1, bx(sum), (s - nn).saturating_sub(1))
            }
        } else {
            // Reciprocal as a signed n-bit constant; add x back when it is negative.
            let neg = m >> (nn - 1) & 1 == 1;
            let mc = sx(m as u64, n) as u64 & mk(big);
            let mut q0 = hi_of(&x, mc, true);
            if neg != (perturb && r.below(4) == 0) {
                q0 = bin(B::Add, q0, x.clone());
            }
            let sh = ShC(2, bx(q0), s - nn);
            let sign = ShC(2, bx(x.clone()), nn - 1);
            let q = if perturb && r.below(4) == 0 {
                bin(B::Add, sh, sign)
            } else {
                bin(B::Sub, sh, sign)
            };
            if r.below(4) == 0 { Un(U::Neg, bx(q)) } else { q }
        };
        let e = match r.below(4) {
            0 => bin(B::Sub, x.clone(), Scale(bx(q), ds)),
            1 => bin(B::Sub, x.clone(), bin(B::Mul, q, Const(n, ds))),
            2 if n < 32 => Ext(false, bx(q), 32),
            _ => q,
        };
        let inputs = div_inputs(&mut r, ds, n);
        let es: Vec<REnv> = inputs
            .iter()
            .map(|&v| REnv {
                x0: Some(v),
                ..REnv::new(i)
            })
            .collect();
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        assert_sound(
            &e,
            &mut tm,
            &mut sy,
            &es,
            &format!("division shape n={n} d={ds} M={m:#x} s={s} signed={signed}"),
        );
        let t = build(&e, &mut tm, &mut sy);
        if contains_div(&tm, t, &mut Default::default()) {
            recognised += 1;
            exact += !perturb as u64;
        }
    }
    // The rewrite must actually be exercised by this test.
    assert!(
        exact > iters(6_000) / 4,
        "only {exact} exact shapes were recognised ({recognised} in all)"
    );
}

/// Arbitrary (multiplier, shift) pairs on 8-bit inputs, checked on every input.
#[test]
fn division_by_multiplication_arbitrary_constants() {
    let mut r = Rng::new(seed(4));
    let all: Vec<REnv> = (0..256u64)
        .map(|v| REnv {
            x0: Some(v),
            ..REnv::new(0)
        })
        .collect();
    let mut fired = 0;
    for _ in 0..iters(30_000) {
        let n: u8 = r.pick(&[8u8, 8, 8, 5, 7]);
        let big: u8 = r.pick(&[16u8, 32, 12, 64, 2 * n]);
        let signed = r.below(2) == 0;
        let m = match r.below(4) {
            0 => r.below(1 << 10),
            1 => {
                // A near-reciprocal.
                let s = n as u64 + r.below(n as u64 + 2);
                let d = 1 + r.below(40);
                ((1u64 << s) / d + r.below(3)).wrapping_sub(1)
            }
            2 => edge(&mut r, big),
            _ => r.below(1 << 17),
        } & mk(big);
        let lo = r.below(big as u64) as u8;
        let w = 1 + r.below((big - lo) as u64) as u8;
        let x = Sym(n, 0);
        let prod = bin(B::Mul, Ext(signed, bx(x.clone()), big), Const(big, m));
        let mut e = Extract(bx(prod), lo, w);
        if w == n && r.below(3) == 0 {
            // Fix-up forms.
            let half = ShC(1, bx(bin(B::Sub, x.clone(), e.clone())), 1);
            e = match r.below(3) {
                0 => bin(B::Add, e, half),
                1 => bin(B::Add, e, x.clone()),
                _ => ShC(1, bx(bin(B::Add, half, e)), r.below(4) as u32),
            };
        }
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        assert_sound(
            &e,
            &mut tm,
            &mut sy,
            &all[..1 << n],
            &format!("multiplier {m:#x} lo={lo} n={n} big={big} signed={signed}"),
        );
        let t = build(&e, &mut tm, &mut sy);
        fired += contains_div(&tm, t, &mut Default::default()) as u32;
    }
    assert!(fired > 100, "the reciprocal rewrite fired only {fired} times");
}

// ----- 2. bit-blaster soundness --------------------------------------------------------

fn used_syms(e: &E, out: &mut Vec<(u8, u8)>) {
    if let Sym(w, i) = e
        && !out.contains(&(*w, *i))
    {
        out.push((*w, *i));
    }
    for k in e.kids() {
        used_syms(&k, out);
    }
}

/// With every input pinned, the solver must compute exactly the reference value.
#[test]
fn blaster_pinned_inputs() {
    let mut r = Rng::new(seed(5));
    let mut tm = Terms::new();
    let mut sy = Syms::new();
    let mut p = Prover::new();
    for i in 0..iters(2_500) {
        if i % 40 == 0 {
            tm = Terms::new();
            sy = Syms::new();
            p = Prover::new();
        }
        let wide = r.below(4) == 0;
        let cfg = Cfg {
            widths: if wide {
                vec![1, 8, 16, 32, 33, 64]
            } else {
                vec![1, 3, 5, 8, 13, 16]
            },
            sym_widths: vec![],
            loads: 1,
            div: true,
            maxw: 64,
        };
        let w = r.pick(&cfg.widths);
        let depth = 1 + r.below(if wide { 2 } else { 4 }) as u32;
        let e = generate(&mut r, w, depth, &cfg);
        let env = REnv::new(i);
        let t = build(&e, &mut tm, &mut sy);
        let (want, tenv) = reference(&[&e], &env, &tm, &sy);
        let want = want[0];
        let mut used = Vec::new();
        used_syms(&e, &mut used);
        let mut asm = Vec::new();
        for (sw, si) in used {
            let s = sy[&(sw, si)];
            let k = tm.konst(sw, env.sym(sw, si));
            asm.push(tm.eq(s, k));
        }
        for (&(mem, addr), &b) in &tenv.mem {
            let a = tm.konst(32, addr);
            let l = tm.load(mem, a, 1);
            let k = tm.konst(8, b as u64);
            asm.push(tm.eq(l, k));
        }
        let k = tm.konst(w, want);
        let goal = tm.eq(t, k);
        let v = p.prove(&mut tm, &asm, goal);
        assert!(
            matches!(v, Verdict::Proved),
            "pinned value not proved ({v:?})\n  expr: {e:?}\n  term: {} == {want:#x}",
            tm.show(t)
        );
        let wrong = want ^ (1u64 << r.below(w as u64));
        let k = tm.konst(w, wrong);
        let goal = tm.eq(t, k);
        match p.prove(&mut tm, &asm, goal) {
            Verdict::Refuted(m) => {
                let mut memo = HashMap::new();
                assert_eq!(
                    tm.eval(t, &m, &mut memo),
                    want,
                    "model does not evaluate to the pinned value\n  expr: {e:?}"
                );
                for &a in &asm {
                    assert_eq!(
                        tm.eval(a, &m, &mut memo),
                        1,
                        "model violates an assumption\n  expr: {e:?}"
                    );
                }
            }
            v => panic!("wrong value not refuted ({v:?})\n  expr: {e:?}\n  term: {}", tm.show(t)),
        }
    }
}

/// Validity of `assumptions => goal` on small widths must match exhaustive enumeration.
#[test]
fn blaster_exhaustive_validity() {
    let mut r = Rng::new(seed(6));
    let (mut proved, mut refuted) = (0, 0);
    for round in 0..iters(60) {
        let w = r.pick(&[2u8, 3, 4]);
        let cfg = Cfg {
            widths: vec![1, w, w + 1, 2 * w],
            sym_widths: vec![1, w],
            loads: 0,
            div: true,
            maxw: 2 * w,
        };
        let all: Vec<REnv> = (0..1u64 << (2 * w))
            .flat_map(|a| [a, a | 1 << 62])
            .map(|a| REnv {
                exhaustive: Some(a),
                ..REnv::new(0)
            })
            .collect();
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        let mut p = Prover::new();
        for _ in 0..40 {
            let (x, y) = (generate(&mut r, w, 2, &cfg), generate(&mut r, w, 2, &cfg));
            let goal = match r.below(16) {
                // Identities that hold by construction (most are not settled by the normaliser).
                0 => bin(
                    B::Eq,
                    bin(
                        B::Add,
                        bin(B::Xor, x.clone(), y.clone()),
                        Scale(bx(bin(B::And, x.clone(), y.clone())), 2),
                    ),
                    bin(B::Add, x, y),
                ),
                1 => bin(
                    B::Eq,
                    bin(B::Ult, x.clone(), y.clone()),
                    bin(
                        B::Slt,
                        bin(B::Xor, x, Const(w, 1 << (w - 1))),
                        bin(B::Xor, y, Const(w, 1 << (w - 1))),
                    ),
                ),
                2 => bin(
                    B::Eq,
                    bin(B::Shl, x.clone(), y.clone()),
                    bin(B::Mul, x, bin(B::Shl, Const(w, 1), y)),
                ),
                3 => bin(
                    B::Implies,
                    bin(B::Ult, y.clone(), Const(w, w as u64)),
                    bin(
                        B::Eq,
                        bin(B::LShr, x.clone(), y.clone()),
                        bin(B::UDiv, x, bin(B::Shl, Const(w, 1), y)),
                    ),
                ),
                4 => bin(
                    B::Eq,
                    bin(B::Eq, Un(U::Clz, bx(x.clone())), Const(w, w as u64)),
                    bin(B::Eq, x, Const(w, 0)),
                ),
                5 => {
                    let c = generate(&mut r, 1, 2, &cfg);
                    let m = Ext(true, bx(c.clone()), w);
                    bin(
                        B::Eq,
                        Ite(bx(c), bx(x.clone()), bx(y.clone())),
                        bin(B::Or, bin(B::And, x, m.clone()), bin(B::And, y, Un(U::Not, bx(m)))),
                    )
                }
                6 => {
                    let s = 1u64 << (w - 1);
                    bin(
                        B::Eq,
                        Ext(true, bx(x.clone()), 2 * w),
                        AddConst(
                            bx(bin(B::Xor, Ext(false, bx(x), 2 * w), Const(2 * w, s))),
                            s.wrapping_neg(),
                        ),
                    )
                }
                7 => {
                    // Signed division through unsigned division of magnitudes.
                    let neg = |e: &E| bin(B::Slt, e.clone(), Const(w, 0));
                    let abs = |e: &E| Ite(bx(neg(e)), bx(Un(U::Neg, bx(e.clone()))), bx(e.clone()));
                    let q = bin(B::UDiv, abs(&x), abs(&y));
                    let sq = Ite(bx(bin(B::Xor, neg(&x), neg(&y))), bx(Un(U::Neg, bx(q.clone()))), bx(q));
                    bin(B::Eq, bin(B::SDiv, x, y), sq)
                }
                8 => {
                    // q*y + r == x and r < y for y != 0, without overflow in 2w bits.
                    let z = |e: E| Ext(false, bx(e), 2 * w);
                    let q = bin(B::UDiv, x.clone(), y.clone());
                    let rem = bin(B::URem, x.clone(), y.clone());
                    let exact = bin(
                        B::Eq,
                        bin(B::Add, bin(B::Mul, z(q), z(y.clone())), z(rem.clone())),
                        z(x),
                    );
                    bin(
                        B::Implies,
                        Un(U::Nonzero, bx(y.clone())),
                        bin(B::And, exact, bin(B::Ult, rem, y)),
                    )
                }
                9 => bin(
                    B::Eq,
                    bin(B::AShr, x.clone(), y.clone()),
                    Ite(
                        bx(bin(B::Slt, x.clone(), Const(w, 0))),
                        bx(Un(U::Not, bx(bin(B::LShr, Un(U::Not, bx(x.clone())), y.clone())))),
                        bx(bin(B::LShr, x, y)),
                    ),
                ),
                _ => generate(&mut r, 1, 3, &cfg),
            };
            let asms: Vec<E> = (0..r.below(3)).map(|_| generate(&mut r, 1, 2, &cfg)).collect();
            let valid = all
                .iter()
                .all(|env| asms.iter().any(|a| ev(a, env) == 0) || ev(&goal, env) == 1);
            let g = build(&goal, &mut tm, &mut sy);
            let a: Vec<T> = asms.iter().map(|a| build(a, &mut tm, &mut sy)).collect();
            match p.prove(&mut tm, &a, g) {
                Verdict::Proved => {
                    assert!(
                        valid,
                        "round {round}: proved a goal with a counterexample\n  goal: {goal:?}\n  assumptions: {asms:?}"
                    );
                    proved += 1;
                }
                Verdict::Refuted(m) => {
                    assert!(
                        !valid,
                        "round {round}: refuted a valid goal\n  goal: {goal:?}\n  assumptions: {asms:?}\n  model: {m:?}"
                    );
                    let mut memo = HashMap::new();
                    assert_eq!(
                        tm.eval(g, &m, &mut memo),
                        0,
                        "model does not violate the goal: {goal:?}"
                    );
                    for &x in &a {
                        assert_eq!(tm.eval(x, &m, &mut memo), 1, "model violates an assumption: {asms:?}");
                    }
                    refuted += 1;
                }
                Verdict::Unknown => panic!("solver gave up on a {w}-bit goal: {goal:?}"),
            }
        }
    }
    assert!(
        proved > 200 && refuted > 200,
        "unbalanced test: {proved} proved, {refuted} refuted"
    );
}

/// Wider terms with symbolic memory: refutations must be genuine, proofs must survive sampling.
#[test]
fn blaster_unpinned_models_and_sampling() {
    let mut r = Rng::new(seed(7));
    let mut tm = Terms::new();
    let mut sy = Syms::new();
    let mut p = Prover::new();
    let (mut proved, mut refuted, mut unknown) = (0, 0, 0);
    for i in 0..iters(1_500) {
        if i % 25 == 0 {
            tm = Terms::new();
            sy = Syms::new();
            p = Prover::new();
            p.budget = 2_000;
        }
        let narrow = r.below(2) == 0;
        let cfg = Cfg {
            widths: if narrow {
                vec![1, 3, 8, 16]
            } else {
                vec![1, 8, 16, 32, 33, 64]
            },
            sym_widths: vec![],
            loads: 2,
            div: narrow,
            maxw: if narrow { 16 } else { 64 },
        };
        let depth = 1 + r.below(3) as u32;
        let goal = generate(&mut r, 1, depth, &cfg);
        let asms: Vec<E> = (0..r.below(3)).map(|_| generate(&mut r, 1, 2, &cfg)).collect();
        let g = build(&goal, &mut tm, &mut sy);
        let a: Vec<T> = asms.iter().map(|a| build(a, &mut tm, &mut sy)).collect();
        match p.prove(&mut tm, &a, g) {
            Verdict::Proved => {
                proved += 1;
                for env in envs(i ^ 0xabcd, 300) {
                    env.reads.borrow_mut().clear();
                    let ok = asms.iter().any(|a| ev(a, &env) == 0) || ev(&goal, &env) == 1;
                    assert!(
                        ok,
                        "proved, but sampling found a counterexample\n  goal: {goal:?}\n  assumptions: {asms:?}\n  term: {}",
                        tm.show(g)
                    );
                }
            }
            Verdict::Refuted(m) => {
                refuted += 1;
                let mut memo = HashMap::new();
                assert_eq!(
                    tm.eval(g, &m, &mut memo),
                    0,
                    "model does not violate the goal\n  goal: {goal:?}\n  term: {}\n  model: {m:?}",
                    tm.show(g)
                );
                for &x in &a {
                    assert_eq!(
                        tm.eval(x, &m, &mut memo),
                        1,
                        "model violates an assumption\n  assumptions: {asms:?}\n  goal: {goal:?}"
                    );
                }
            }
            Verdict::Unknown => unknown += 1,
        }
    }
    assert!(
        proved > 20 && refuted > 200,
        "unbalanced test: {proved} proved, {refuted} refuted, {unknown} unknown"
    );
}

/// Aliasing loads in a tiny address space, where sampling covers every aliasing pattern.
#[test]
fn blaster_load_aliasing() {
    let mut r = Rng::new(seed(8));
    let mut tm = Terms::new();
    let mut sy = Syms::new();
    let mut p = Prover::new();
    let (mut proved, mut refuted) = (0, 0);
    for i in 0..iters(1_200) {
        if i % 30 == 0 {
            tm = Terms::new();
            sy = Syms::new();
            p = Prover::new();
        }
        // Addresses are 3 bits wide and wrap; bytes come from two snapshots.
        let addr = |r: &mut Rng| match r.below(4) {
            0 => Const(3, r.below(8)),
            1 => Sym(3, r.below(2) as u8),
            2 => AddConst(bx(Sym(3, r.below(2) as u8)), r.below(8)),
            _ => bin(B::Add, Sym(3, 0), Sym(3, 1)),
        };
        let load = |r: &mut Rng| {
            let n = r.pick(&[1u8, 1, 2, 4]);
            let l = Load(r.below(5).min(1) as u32, bx(addr(r)), n);
            if n == 1 {
                l
            } else {
                Extract(bx(l), 8 * r.below(n as u64) as u8, 8)
            }
        };
        let (l1, l2) = (load(&mut r), load(&mut r));
        let goal = match r.below(3) {
            0 => bin(B::Eq, l1, l2),
            1 => bin(B::Ule, l1, bin(B::Or, l2, load(&mut r))),
            _ => bin(B::Eq, bin(B::Xor, l1, load(&mut r)), l2),
        };
        let asms: Vec<E> = (0..r.below(3))
            .map(|_| match r.below(3) {
                0 => bin(B::Eq, addr(&mut r), addr(&mut r)),
                1 => bin(B::Ne, addr(&mut r), addr(&mut r)),
                _ => bin(B::Eq, load(&mut r), load(&mut r)),
            })
            .collect();
        let g = build(&goal, &mut tm, &mut sy);
        let a: Vec<T> = asms.iter().map(|a| build(a, &mut tm, &mut sy)).collect();
        match p.prove(&mut tm, &a, g) {
            Verdict::Proved => {
                proved += 1;
                // Bytes restricted to two values so that coincidences are common.
                for k in 0..2_000u64 {
                    let env = REnv {
                        exhaustive: Some(mix(i << 20 | k)),
                        byte_mask: if k % 2 == 0 { 1 } else { 0xff },
                        ..REnv::new(mix(k ^ i << 32))
                    };
                    let val = |e: &E| {
                        env.reads.borrow_mut().clear();
                        ev(e, &env)
                    };
                    let ok = asms.iter().any(|a| val(a) == 0) || val(&goal) == 1;
                    assert!(
                        ok,
                        "proved, but a counterexample exists\n  goal: {goal:?}\n  assumptions: {asms:?}"
                    );
                }
            }
            Verdict::Refuted(m) => {
                refuted += 1;
                let mut memo = HashMap::new();
                assert_eq!(
                    tm.eval(g, &m, &mut memo),
                    0,
                    "model does not violate the goal\n  goal: {goal:?}\n  model: {m:?}"
                );
                for &x in &a {
                    assert_eq!(
                        tm.eval(x, &m, &mut memo),
                        1,
                        "model violates an assumption\n  assumptions: {asms:?}\n  goal: {goal:?}\n  model: {m:?}"
                    );
                }
            }
            Verdict::Unknown => panic!("solver gave up: {goal:?}"),
        }
    }
    assert!(
        proved > 50 && refuted > 200,
        "unbalanced test: {proved} proved, {refuted} refuted"
    );
}

// ----- 3. read-only memory -------------------------------------------------------------

#[test]
fn rom_contents_are_respected() {
    let mut r = Rng::new(seed(9));
    const BASE: u32 = 0x0800_1000;
    for round in 0..iters(30) {
        let len = 4 + r.below(20) as usize;
        let rom: Vec<u8> = (0..len)
            .map(|_| {
                if r.below(3) == 0 {
                    r.below(4) as u8
                } else {
                    r.next() as u8
                }
            })
            .collect();
        let mut tm = Terms::new();
        let mut p = Prover::new();
        p.rom = vec![(BASE, rom.clone())];
        let a = tm.sym("a", 32);
        let byte_at = |addr: u64| -> Option<u8> { rom.get(addr.checked_sub(BASE as u64)? as usize).copied() };
        for _ in 0..25 {
            // The address ranges over [lo, hi) inside (or slightly beyond) the ROM.
            let lo = r.below(len as u64);
            let beyond = if r.below(4) == 0 { 2 } else { 0 };
            let hi = lo + 1 + r.below(len as u64 - lo + beyond);
            let klo = tm.konst(32, BASE as u64 + lo);
            let khi = tm.konst(32, BASE as u64 + hi);
            let asm = [tm.ule(klo, a), tm.ult(a, khi)];
            let size = r.pick(&[1u8, 1, 2, 4]);
            let mem = if r.below(8) == 0 {
                cverif::sym::UNINIT_EPOCH
            } else {
                r.below(3) as u32
            };
            let l = tm.load(mem, a, size);
            let w = size * 8;
            let k = if r.below(2) == 0 { r.next() & mk(w) } else { r.below(6) };
            let kt = tm.konst(w, k);
            // The value at address x if all its bytes are in ROM.
            let value = |x: u64| -> Option<u64> {
                (0..size as u64)
                    .rev()
                    .try_fold(0u64, |v, i| Some(v << 8 | byte_at(x + i)? as u64))
            };
            let range = (BASE as u64 + lo)..(BASE as u64 + hi);
            let kind = r.below(4);
            let goal = match kind {
                0 => tm.eq(l, kt),
                1 => tm.ult(l, kt),
                2 => tm.ne(l, kt),
                _ => {
                    let lowbit = tm.extract(l, 0, 1);
                    tm.not(lowbit)
                }
            };
            let holds = |v: u64| match kind {
                0 => v == k,
                1 => v < k,
                2 => v != k,
                _ => v & 1 == 0,
            };
            // Decided by the ROM contents iff every byte read is in ROM (and the snapshot is initialised).
            let constrained = mem < cverif::sym::UNINIT_EPOCH && range.clone().all(|x| value(x).is_some());
            let expect = constrained.then(|| range.clone().all(|x| holds(value(x).unwrap())));
            match p.prove(&mut tm, &asm, goal) {
                Verdict::Proved => assert!(
                    expect != Some(false),
                    "round {round}: proved a property the ROM contents violate ({})",
                    tm.show(goal)
                ),
                Verdict::Refuted(m) => {
                    assert!(
                        expect != Some(true),
                        "round {round}: refuted a property of the ROM contents ({})\n  rom: {rom:?}\n  model: {m:?}",
                        tm.show(goal)
                    );
                    let mut memo = HashMap::new();
                    assert_eq!(tm.eval(goal, &m, &mut memo), 0);
                    assert!(asm.iter().all(|&x| tm.eval(x, &m, &mut memo) == 1));
                    for (&(mm, addr), &b) in &m.mem {
                        if mm < cverif::sym::UNINIT_EPOCH
                            && let Some(actual) = byte_at(addr)
                        {
                            assert_eq!(b, actual, "model misrepresents ROM byte at {addr:#x}");
                        }
                    }
                }
                Verdict::Unknown => panic!("solver gave up on a ROM query"),
            }
            if constrained {
                let v = p.prove(&mut tm, &asm, goal);
                assert_eq!(matches!(v, Verdict::Proved), expect.unwrap(), "cached verdict differs");
            }
        }
    }
}

/// A fact `x == k` put into the question (with a load of read-only memory at an address it
/// makes constant read as the image's bytes): the verdict is the one the contents give, with
/// the index both fixed and free, the snapshot initialised or not, the bytes inside the ROM
/// or past its end, and the byte used as a divisor as table lookups are.
#[test]
fn values_fixed_by_facts() {
    let mut r = Rng::new(seed(10));
    const BASE: u32 = 0x0800_2000;
    for round in 0..iters(40) {
        let len = 2 + r.below(12) as usize;
        let rom: Vec<u8> = (0..len).map(|_| 1 + r.below(6) as u8).collect();
        let mut tm = Terms::new();
        let mut p = Prover::new();
        p.rom = vec![(BASE, rom.clone())];
        let x = tm.sym("x", 32);
        let y = tm.sym("y", 32);
        for _ in 0..12 {
            let k = r.below(len as u64 + 2);
            let fixed = r.below(4) != 0;
            let kk = tm.konst(32, k);
            let asm: Vec<cverif::term::T> = if fixed { vec![tm.eq(x, kk)] } else { vec![] };
            let mem = if r.below(6) == 0 {
                cverif::sym::UNINIT_EPOCH
            } else {
                r.below(2) as u32
            };
            let base = tm.konst(32, BASE as u64);
            let at = tm.add(x, base);
            let l = tm.load(mem, at, 1);
            let byte = rom.get(k as usize).copied();
            let c = byte.map_or(
                r.below(7) + 1,
                |b| if r.below(3) == 0 { b as u64 + 1 } else { b as u64 },
            );
            let ck = tm.konst(32, c);
            let dz = tm.zext(l, 32);
            let lhs = tm.udiv(y, dz);
            let rhs = tm.udiv(y, ck);
            let goal = tm.eq(lhs, rhs);
            // Valid iff the byte is fixed to c: x fixed, its byte in ROM of an initialised
            // snapshot, and equal to c (y / b == y / c for every y only when b == c).
            let expect = fixed && mem < cverif::sym::UNINIT_EPOCH && byte == Some(c as u8);
            match p.prove(&mut tm, &asm, goal) {
                Verdict::Proved => assert!(expect, "round {round}: proved {} (rom {rom:?}, x={k})", tm.show(goal)),
                Verdict::Refuted(m) => {
                    assert!(!expect, "round {round}: refuted {} (rom {rom:?}, x={k})", tm.show(goal));
                    let mut memo = HashMap::new();
                    assert_eq!(tm.eval(goal, &m, &mut memo), 0);
                    assert!(asm.iter().all(|&a| tm.eval(a, &m, &mut memo) == 1));
                }
                Verdict::Unknown => {}
            }
        }
    }
}

// ----- arithmetic normal forms added for compiler idioms ----------------------------------

fn pinned(vals: impl IntoIterator<Item = u64>) -> Vec<REnv> {
    vals.into_iter()
        .map(|v| REnv {
            x0: Some(v),
            ..REnv::new(v)
        })
        .collect()
}

/// `x % d == r` is rewritten to the multiply-and-compare test: check it for every divisor,
/// every remainder and every input at small widths, and on edge inputs at 16 and 32 bits.
#[test]
fn remainder_tests() {
    let mut r = Rng::new(seed(20));
    let mut fired = 0u32;
    let mut check = |n: u8, d: u64, rv: u64, signed: bool, ne: bool, shifted: bool, inputs: &[u64]| {
        let x = if shifted { AddConst(bx(Sym(n, 0)), 3) } else { Sym(n, 0) };
        let rem = bin(if signed { B::SRem } else { B::URem }, x, Const(n, d));
        let e = bin(if ne { B::Ne } else { B::Eq }, rem, Const(n, rv));
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        assert_sound(
            &e,
            &mut tm,
            &mut sy,
            &pinned(inputs.iter().copied()),
            &format!("rem test n={n} d={d} r={rv} signed={signed}"),
        );
        let t = build(&e, &mut tm, &mut sy);
        fired += !contains_div(&tm, t, &mut Default::default()) as u32;
    };
    for n in 3u8..=8 {
        let all: Vec<u64> = (0..=mk(n)).collect();
        for d in 0..=mk(n) {
            for rv in
                (0..=mk(n)).filter(|&rv| n <= 5 || rv < 3 || rv + 2 > d.min(mk(n) - 1) && rv < d + 2 || rv > mk(n) - 2)
            {
                for signed in [false, true] {
                    check(n, d, rv, signed, (d + rv) % 2 == 1, d % 3 == 1, &all);
                }
            }
        }
    }
    for _ in 0..iters(300) {
        let n = r.pick(&[16u8, 32, 32, 64]);
        let d = match r.below(3) {
            0 => r.pick(DIVS),
            1 => 2 + r.below(100),
            _ => r.next() & mk(n),
        } & mk(n);
        let rv = match r.below(4) {
            0 => 0,
            1 => r.below(d.max(1)),
            2 => d.wrapping_sub(1) & mk(n),
            _ => edge(&mut r, n),
        };
        let inputs = div_inputs(&mut r, d.max(1), n);
        check(n, d, rv, r.below(2) == 0, r.below(2) == 0, r.below(4) == 0, &inputs);
    }
    assert!(fired > 500, "the remainder rule fired only {fired} times");
}

// ----- arithmetic normal forms ------------------------------------------------------------

fn sub(a: E, b: E) -> E {
    bin(B::Sub, a, b)
}
fn add(a: E, b: E) -> E {
    bin(B::Add, a, b)
}
fn zx(e: E, w: u8) -> E {
    Ext(false, bx(e), w)
}
fn sxt(e: E, w: u8) -> E {
    Ext(true, bx(e), w)
}

/// Every assignment of the n-bit symbols 0 and 1 (the 2n-bit symbol 0 covers the same bits)
/// and of the boolean.
fn all_pairs(n: u8) -> Vec<REnv> {
    (0..1u64 << (2 * n))
        .flat_map(|a| [a, a | 1 << 62])
        .map(|a| REnv {
            exhaustive: Some(a),
            ..REnv::new(0)
        })
        .collect()
}

fn widest_div(tm: &Terms, t: T, seen: &mut std::collections::HashSet<T>) -> u8 {
    if !seen.insert(t) {
        return 0;
    }
    let n = tm.node(t).clone();
    let here = if matches!(n, Node::UDiv(..) | Node::SDiv(..)) {
        tm.width(t)
    } else {
        0
    };
    Prover::children_of(&n)
        .into_iter()
        .map(|k| widest_div(tm, k, seen))
        .fold(here, u8::max)
}

/// The theorems behind the double-word division rules, checked on their own for every
/// half-width up to 6 bits: with d a divisor of 2^n - 1 and x < 2^2n,
///   s = lo + hi + carry(lo + hi)  satisfies  s mod d == x mod d   and
///   x / d == (x - x mod d) * d^-1  (mod 2^2n).
#[test]
fn double_word_division_theorems() {
    for n in 2u32..=6 {
        let (m, mm) = ((1u64 << n) - 1, (1u64 << (2 * n)) - 1);
        for d in (3..=m).filter(|d| m % d == 0) {
            let inv = (0..=mm).find(|i| (i * d) & mm == 1).expect("odd divisor");
            for x in 0..=mm {
                let (lo, hi) = (x & m, x >> n);
                let s = (lo + hi + ((lo + hi) >> n)) & m;
                assert_eq!(s % d, x % d, "n={n} d={d} x={x}");
                assert_eq!((x - x % d).wrapping_mul(inv) & mm, x / d, "n={n} d={d} x={x}");
            }
        }
    }
}

/// Odd divisors d with 2^b == 1 (mod d) for some b in 17..32 (b in brackets): a double word
/// is congruent to the sum of its b-bit chunks.
const CHUNK: &[u64] = &[
    7,           // 30
    9,           // 30
    11,          // 30
    13,          // 24
    19,          // 18
    25,          // 20
    27,          // 18
    43,          // 28
    73,          // 27
    0x7FFF_FFFF, // 31: the chunks of a wide value overflow a word
];

/// The largest b in 17..32 with 2^b == 1 (mod d).
fn fold_bits(d: u64) -> Option<u32> {
    (17..=32u32).rev().find(|&b| (1u128 << b) % d as u128 == 1)
}

/// Whether the b-bit chunks of a w-bit value sum to less than 2^32.
fn chunks_fit(w: u8, d: u64) -> bool {
    let Some(b) = fold_bits(d) else { return false };
    let (mut at, mut max) = (0u32, 0u128);
    while at < w as u32 {
        let n = b.min(w as u32 - at);
        max += (1u128 << n) - 1;
        at += n;
    }
    max < 1u128 << 32
}

/// Division and remainder of values wider than 32 bits by divisors of 2^32 - 1 or by odd
/// divisors with a chunk width (and their even multiples) take the double-word form;
/// neighbouring divisors must not.
#[test]
fn double_word_division() {
    const FOLD: &[u64] = &[
        3,
        5,
        15,
        17,
        51,
        85,
        255,
        257,
        771,
        1285,
        4369,
        65535,
        65537,
        0xFFFF_FFFF,
    ];
    let mut r = Rng::new(seed(21));
    let (mut fired, mut plain) = (0u32, 0u32);
    for i in 0..iters(400) {
        let w = r.pick(&[33u8, 34, 40, 48, 63, 64, 64, 64]);
        let odd = match r.below(6) {
            0 => r.pick(&[253u64, 259, 65533, 0xFFFF_FFFD, 641, 101, 37]),
            1 => r.pick(CHUNK),
            _ => r.pick(FOLD),
        };
        let d = (odd << r.pick(&[0u32, 0, 0, 1, 2, 5])) & mk(w);
        let x = match r.below(4) {
            0 => Concat(bx(Sym(w - 32, 1)), bx(Sym(32, 0))),
            1 => zx(Sym(w - 1, 0), w),
            2 => AddConst(bx(Sym(w, 0)), r.next() & mk(w)),
            _ => Sym(w, 0),
        };
        let q = bin(B::UDiv, x.clone(), Const(w, d));
        let rem = bin(B::URem, x.clone(), Const(w, d));
        let e = match r.below(5) {
            0 => q,
            1 => rem,
            2 => bin(B::Eq, rem, Const(w, r.below(d.max(1)))),
            3 => sub(x.clone(), Scale(bx(q), d)),
            _ => Extract(bx(q), r.below(w as u64 - 32) as u8, 32),
        };
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        let mut inputs = pinned(div_inputs(&mut r, d.max(1), w));
        inputs.extend(envs(i, 40));
        assert_sound(
            &e,
            &mut tm,
            &mut sy,
            &inputs,
            &format!("double-word division w={w} d={d}"),
        );
        let t = build(&e, &mut tm, &mut sy);
        let wide = widest_div(&tm, t, &mut Default::default()) > 32;
        let folds = FOLD.contains(&odd) || CHUNK.contains(&odd) && chunks_fit(w, odd);
        if folds && matches!(x, Sym(..) | Concat(..)) {
            assert!(!wide, "w={w} d={d}: expected the double-word form, got {}", tm.show(t));
            fired += 1;
        } else if !folds {
            plain += wide as u32;
        }
    }
    assert!(fired > 50 && plain > 20, "fired {fired}, left alone {plain}");
}

/// One instance of each shape a rule of the arithmetic normaliser looks for, with the
/// constants it depends on either right or slightly off.
fn normal_form_shape(r: &mut Rng, n: u8) -> E {
    let w = 2 * n;
    let (a, b) = (Sym(n, 0), Sym(n, 1));
    let p = Sym(w, 0);
    let near = |r: &mut Rng, v: u64, w: u8| match r.below(4) {
        0 => v.wrapping_add(1) & mk(w),
        1 => r.next() & mk(w),
        _ => v & mk(w),
    };
    let small = |r: &mut Rng, w: u8| -> u64 { if r.below(2) == 0 { r.below(4) } else { r.next() & mk(w) } };
    let lin = |r: &mut Rng| match r.below(3) {
        0 => sub(Sym(n, 0), Sym(n, 1)),
        1 => Sum(
            n,
            vec![(Sym(n, 0), r.next() & mk(n)), (Sym(n, 1), r.next() & mk(n))],
            r.next() & mk(n),
        ),
        _ => AddConst(bx(Sym(n, 0)), r.next() & mk(n)),
    };
    match r.below(22) {
        // Borrow: c * zext(a - b) - c * 2^n * [a <u b].
        0 => {
            let c = small(r, w).max(1);
            let lt = bin(B::Ult, a.clone(), b.clone());
            let (flag, k) = if r.below(2) == 0 {
                (lt, 0)
            } else {
                (Un(U::Not, bx(lt)), r.next() & mk(w))
            };
            let cb = near(r, (c << n).wrapping_neg(), w);
            Sum(
                w,
                vec![
                    (zx(sub(a, b), w), c),
                    (zx(flag, w), cb),
                    (zx(Sym(n, 2), w), small(r, w)),
                ],
                k,
            )
        }
        // Coefficients reaching above the extended operand.
        1 => {
            let c = if r.below(2) == 0 {
                r.next() & mk(w)
            } else {
                (r.next() & mk(n)) << n
            };
            Sum(w, vec![(zx(lin(r), w), c), (zx(a, w), small(r, w))], small(r, w))
        }
        // c * (h :: l) with c a multiple of 2^width(h), or not quite.
        2 => {
            let j = 1 + r.below(w as u64 - 1) as u8;
            let odd = r.next() | 1;
            let c = near(r, odd << j, w);
            let cc = Concat(bx(Extract(bx(p), 0, j)), bx(Extract(bx(Sym(w, 1)), 0, w - j)));
            Sum(w, vec![(cc, c), (zx(a, w), small(r, w))], 0)
        }
        // 2^j * t + zext(u).
        3 => {
            let j = 1 + r.below(n as u64 - 1) as u8;
            let c = near(r, 1 << j, n);
            Sum(
                n,
                vec![(a, c), (zx(Extract(bx(b), 0, j), n), 1)],
                if r.below(4) == 0 { 1 } else { 0 },
            )
        }
        // 2^j * P[o+j..] + zext(P[o..o+j]).
        4 => {
            let j = 1 + r.below(n as u64 - 1) as u8;
            let o = r.below(n as u64 - j as u64 + 1) as u8;
            let hi = match r.below(2) {
                0 => Extract(bx(p.clone()), o + j, n),
                _ => zx(Extract(bx(p.clone()), o + j, n - j), n),
            };
            Sum(
                n,
                vec![
                    (hi, near(r, 1 << j, n)),
                    (zx(Extract(bx(p), o, j), n), 1),
                    (a, small(r, n)),
                ],
                0,
            )
        }
        // Zero-extension of a remainder.
        5 => {
            let d = 2 + r.below(mk(n) - 1);
            let q = bin(B::UDiv, a.clone(), Const(n, d));
            zx(sub(a, Scale(bx(q), near(r, d, n))), w)
        }
        // The top bit of a count of leading zeros.
        6 => {
            let x = if r.below(2) == 0 { a } else { lin(r) };
            let lo = r.below(n as u64) as u8;
            Extract(bx(Un(U::Clz, bx(x))), lo, n - lo)
        }
        // Complement of a sum.
        7 => add(Un(U::Not, bx(lin(r))), b),
        // Signed division of non-negative values, and by negative constants.
        8 => match r.below(3) {
            0 => bin(B::SDiv, zx(a, n + 1), zx(b, n + 1)),
            1 => bin(B::SDiv, zx(a, w), Const(w, r.next() & mk(w))),
            _ => bin(B::SDiv, Extract(bx(p), 0, n + 1), zx(b, n + 1)),
        },
        // (Both operands of one width: the terms refuse anything else.)
        9 => {
            if r.below(2) == 0 {
                bin(B::SDiv, a, Const(n, 0))
            } else {
                bin(B::SDiv, sxt(a, w), Const(w, 0))
            }
        }
        // Sign extension of sums that cannot (or can) overflow.
        10 => {
            let k = n + r.below(2) as u8;
            let s = add(
                sxt(a, k),
                if r.below(2) == 0 {
                    sxt(b, k)
                } else {
                    Const(k, r.next() & mk(k))
                },
            );
            sxt(s, w)
        }
        11 => sxt(Extract(bx(sxt(a, w)), 0, n + r.below(2) as u8), w),
        // Widening multiplies in every signedness.
        12 => bin(B::Mul, Ext(r.below(2) == 0, bx(a), w), Ext(r.below(2) == 0, bx(b), w)),
        // Disjoint or overlapping bits.
        13 => {
            let j = 1 + r.below(n as u64 - 1) as u8;
            // (One bit more or fewer than j, but never none: there is no value of width 0.)
            let lw = (j + r.below(2) as u8 - r.below(2) as u8).max(1);
            let lo = zx(Extract(bx(b), 0, lw), n);
            bin(B::Or, ShC(0, bx(a), j as u32), lo)
        }
        // A wide value put back together from its halves, with and without a correction.
        14 => {
            let s = Sum(w, vec![(p, 1), (zx(a.clone(), w), r.next() & mk(w))], r.next() & mk(w));
            let hi = Extract(bx(s.clone()), n, n);
            let hi = if r.below(2) == 0 { hi } else { add(hi, b) };
            let lo = if r.below(4) == 0 { a } else { Extract(bx(s), 0, n) };
            Concat(bx(hi), bx(lo))
        }
        // Extraction above the low bits of a sum.
        15 => {
            let lo = 1 + r.below(n as u64) as u8;
            let odd = r.next() | 1;
            let c = near(r, odd << lo, w);
            let s = Sum(w, vec![(zx(a, w), c), (p, 1)], small(r, w));
            Extract(bx(s), lo, w - lo)
        }
        // High half of a product plus a multiple of the operand.
        16 => {
            let signed = r.below(2) == 0;
            let prod = Scale(bx(Ext(signed, bx(a.clone()), w)), r.next() & mk(w));
            let other = if r.below(2) == 0 {
                a
            } else {
                Ext(signed, bx(Extract(bx(a), 0, n - 1)), n)
            };
            add(Extract(bx(prod), n, n), Scale(bx(other), small(r, n)))
        }
        // Flipping the top bit, or another one.
        17 => bin(B::Xor, lin(r), Const(n, near(r, 1 << (n - 1), n))),
        // Remainder tests through a count of leading zeros.
        18 => {
            let d = 2 + r.below(mk(n) - 1);
            let rem = bin(if r.below(2) == 0 { B::URem } else { B::SRem }, a, Const(n, d));
            Extract(bx(Un(U::Clz, bx(AddConst(bx(rem), small(r, n).wrapping_neg())))), 0, n)
        }
        // Even divisors, and division of a shifted value.
        19 => {
            let d = (1 + r.below(mk(n) >> 1)) << 1;
            bin(B::UDiv, if r.below(2) == 0 { p } else { ShC(1, bx(p), 1) }, Const(w, d))
        }
        // Carries written as comparisons or as the top bit of a wider sum.
        20 => {
            let wide = add(zx(a.clone(), n + 1), zx(b.clone(), n + 1));
            let c = zx(Extract(bx(wide), n, 1), n);
            let s = Sum(n, vec![(a, 1), (b, 1), (c, 1)], 0);
            let d = 2 + r.below(mk(n) - 1);
            sub(s.clone(), Scale(bx(bin(B::UDiv, s, Const(n, d))), d))
        }
        _ => {
            let s = sub(zx(a, w), zx(b, w));
            sxt(Extract(bx(s), 0, n + 1), w)
        }
    }
}

#[test]
fn arithmetic_normal_forms_exhaustive() {
    let mut r = Rng::new(seed(22));
    for n in [3u8, 4, 4, 5] {
        let all = all_pairs(n);
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        for i in 0..iters(if n == 5 { 150 } else { 500 }) {
            if i % 100 == 0 {
                tm = Terms::new();
                sy = Syms::new();
            }
            let e = normal_form_shape(&mut r, n);
            // The third symbol is not enumerated: a few fixed values.
            for third in [0u64, 1, mk(n)] {
                let e = match &e {
                    Sum(w, ts, k) => Sum(
                        *w,
                        ts.iter()
                            .map(|(t, c)| match t {
                                Ext(false, inner, tw) if matches!(**inner, Sym(_, 2)) => (Const(*tw, third), *c),
                                _ => (t.clone(), *c),
                            })
                            .collect(),
                        *k,
                    ),
                    _ => e.clone(),
                };
                assert_sound(&e, &mut tm, &mut sy, &all, &format!("normal form n={n}"));
            }
        }
    }
}

#[test]
fn arithmetic_normal_forms_wide() {
    let mut r = Rng::new(seed(23));
    let mut tm = Terms::new();
    let mut sy = Syms::new();
    for i in 0..iters(6000) {
        if i % 300 == 0 {
            tm = Terms::new();
            sy = Syms::new();
        }
        let n = r.pick(&[8u8, 16, 16, 32, 32, 32]);
        let e = normal_form_shape(&mut r, n);
        assert_sound(&e, &mut tm, &mut sy, &envs(i, 24), &format!("normal form n={n}"));
    }
}

/// The bit-counting and byte-swapping constructors against the machine's own.
#[test]
fn bit_counting_constructors() {
    let mut r = Rng::new(seed(24));
    for w in [8u8, 16, 32, 64] {
        let mut tm = Terms::new();
        let x = tm.sym("x", w);
        let Node::Sym(id) = *tm.node(x) else { unreachable!() };
        let (ctz, pop, swap) = (tm.ctz(x), tm.popcount(x), tm.bswap(x));
        let inputs: Vec<u64> = if w == 8 {
            (0..256).collect()
        } else {
            (0..iters(3000))
                .map(|i| if i < w as u64 { 1 << i } else { edge(&mut r, w) })
                .collect()
        };
        for v in inputs {
            let mut env = Env::default();
            env.syms.insert(id, v);
            let mut cache = HashMap::new();
            if v != 0 {
                assert_eq!(
                    tm.eval(ctz, &env, &mut cache),
                    v.trailing_zeros() as u64,
                    "ctz {v:#x} w={w}"
                );
            }
            assert_eq!(
                tm.eval(pop, &env, &mut cache),
                v.count_ones() as u64,
                "popcount {v:#x} w={w}"
            );
            let want = v.swap_bytes() >> (64 - w as u32);
            assert_eq!(tm.eval(swap, &env, &mut cache), want, "bswap {v:#x} w={w}");
        }
    }
}

/// Regression: the signed range of a 64-bit sum with large coefficients overflowed the
/// interval arithmetic and came out as non-negative, turning a signed division into an
/// unsigned one.
#[test]
fn signed_range_of_wide_sums() {
    let x = Sym(64, 0);
    let inner = add(Concat(bx(Sym(56, 0)), bx(Sym(8, 1))), Un(U::Not, bx(x.clone())));
    let s = Sum(
        64,
        vec![(x.clone(), 65), (x.clone(), u64::MAX), (inner, i64::MAX as u64)],
        0,
    );
    for d in [6098541750444586446u64, 3, 1 << 62, i64::MAX as u64] {
        for op in [B::SRem, B::SDiv] {
            let e = bin(op, s.clone(), Const(64, d));
            let mut inputs = pinned([0x8000_0000_0000_0001, 0, 1, u64::MAX, 1 << 63, i64::MAX as u64]);
            inputs.extend(envs(d, 200));
            assert_sound(&e, &mut Terms::new(), &mut Syms::new(), &inputs, "wide signed sum");
        }
    }
}

/// Products of bounded operands, the shapes whose ranges the normaliser and the bit-blaster
/// rely on: comparisons decided by ranges, division of bounded products by reciprocals,
/// truncated products, narrowed signed division.
fn bounded_product_shape(r: &mut Rng, n: u8) -> E {
    let w = 2 * n;
    let ext = |r: &mut Rng, i: u8, to: u8| {
        let narrow = r.below(3) == 0;
        let s = if narrow {
            Extract(bx(Sym(n, i)), 0, n - 1)
        } else {
            Sym(n, i)
        };
        Ext(r.below(2) == 0, bx(s), to)
    };
    let prod = |r: &mut Rng, to: u8| bin(B::Mul, ext(r, 0, to), ext(r, 1, to));
    let konst = |r: &mut Rng, to: u8| match r.below(3) {
        0 => edge(r, to),
        1 => 1u64 << r.below(to as u64),
        _ => (1u64 << r.below(to as u64)).wrapping_neg() & mk(to),
    };
    match r.below(8) {
        // Signed and unsigned comparisons of a product, or a rounded and shifted one, with a constant.
        0 => {
            let p = prod(r, w);
            let k = Const(w, konst(r, w));
            let op = r.pick(&[B::Slt, B::Sle, B::Ult, B::Ule]);
            if r.below(2) == 0 { bin(op, p, k) } else { bin(op, k, p) }
        }
        1 => {
            let sh = 1 + r.below(n as u64 - 1) as u32;
            let v = ShC(2, bx(AddConst(bx(prod(r, w)), 1 << (sh - 1))), sh);
            bin(r.pick(&[B::Slt, B::Sle]), v, Const(w, konst(r, w)))
        }
        // Saturation of a scaled product, and its truncation.
        2 => {
            let sh = 1 + r.below(n as u64 - 1) as u32;
            let v = ShC(2, bx(prod(r, w)), sh);
            let hi = Const(w, mk(n) >> 1);
            let sat = Ite(bx(bin(B::Slt, hi.clone(), v.clone())), bx(hi), bx(v));
            if r.below(2) == 0 {
                sat
            } else {
                sxt(Extract(bx(sat), 0, n), w)
            }
        }
        // Bits in the middle of a product.
        3 => {
            let lo = r.below(w as u64 - 1) as u8;
            let len = 1 + r.below((w - lo) as u64) as u8;
            let p = if r.below(2) == 0 {
                prod(r, w)
            } else {
                AddConst(bx(prod(r, w)), edge(r, w))
            };
            Extract(bx(p), lo, len)
        }
        // Division of a bounded product (plus a rounding constant) by a constant, both ways.
        4 => {
            let d = 2 + r.below(mk(n) - 1);
            let p = bin(B::Mul, zx(Sym(n, 0), w), zx(Extract(bx(Sym(n, 1)), 0, n / 2), w));
            let p = if r.below(2) == 0 { p } else { AddConst(bx(p), d / 2) };
            bin(r.pick(&[B::UDiv, B::URem, B::SDiv]), p, Const(w, d))
        }
        // Signed division of sums of extended values.
        5 => {
            let s = add(
                sxt(Sym(n, 0), w),
                if r.below(2) == 0 {
                    sxt(Sym(n, 1), w)
                } else {
                    zx(Sym(n, 1), w)
                },
            );
            let d = match r.below(3) {
                0 => 1u64 << r.below(n as u64),
                1 => edge(r, w),
                _ => 1 + r.below(mk(n)),
            };
            bin(r.pick(&[B::SDiv, B::SRem]), s, Const(w, d))
        }
        // Sums of products.
        6 => {
            let s = add(prod(r, w), prod(r, w));
            bin(r.pick(&[B::Slt, B::Ult]), s, Const(w, konst(r, w)))
        }
        _ => {
            let p = bin(B::Mul, prod(r, w), ext(r, 0, w));
            bin(r.pick(&[B::Slt, B::Ult, B::Sle]), Const(w, konst(r, w)), p)
        }
    }
}

#[test]
fn bounded_products() {
    let mut r = Rng::new(seed(26));
    for n in [3u8, 4, 4, 5] {
        let all = all_pairs(n);
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        for i in 0..iters(if n == 5 { 150 } else { 400 }) {
            if i % 100 == 0 {
                tm = Terms::new();
                sy = Syms::new();
            }
            let e = bounded_product_shape(&mut r, n);
            assert_sound(&e, &mut tm, &mut sy, &all, &format!("bounded product n={n}"));
        }
    }
    let mut tm = Terms::new();
    let mut sy = Syms::new();
    for i in 0..iters(4000) {
        if i % 300 == 0 {
            tm = Terms::new();
            sy = Syms::new();
        }
        let n = r.pick(&[8u8, 16, 16, 32]);
        let e = bounded_product_shape(&mut r, n);
        assert_sound(&e, &mut tm, &mut sy, &envs(i, 24), &format!("bounded product n={n}"));
    }
}

/// The range the bit-blaster states for a product must hold for every input: with the
/// operands pinned, the prover has to find exactly the value the reference gives, and for
/// small widths validity must agree with enumeration.
#[test]
fn blaster_bounded_products() {
    let mut r = Rng::new(seed(27));
    for i in 0..iters(600) {
        let n = r.pick(&[3u8, 4, 8, 16]);
        let e = bounded_product_shape(&mut r, n);
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        let mut p = Prover::new();
        let t = build(&e, &mut tm, &mut sy);
        // Pinned inputs: the value is forced, and no other value is possible.
        for j in 0..4 {
            let env = REnv::new(i * 16 + j);
            let (want, _) = reference(&[&e], &env, &tm, &sy);
            let mut used = Vec::new();
            used_syms(&e, &mut used);
            let asm: Vec<T> = used
                .into_iter()
                .map(|(sw, si)| {
                    let k = tm.konst(sw, env.sym(sw, si));
                    tm.eq(sy[&(sw, si)], k)
                })
                .collect();
            let k = tm.konst(e.width(), want[0]);
            let goal = tm.eq(t, k);
            let v = p.prove(&mut tm, &asm, goal);
            assert!(
                matches!(v, Verdict::Proved),
                "pinned product not proved ({v:?})\n  expr: {e:?}"
            );
        }
        // Unpinned at small widths: a boolean is valid exactly when it holds everywhere.
        if n <= 4 && e.width() == 1 {
            let valid = all_pairs(n).iter().all(|env| ev(&e, env) == 1);
            let v = Prover::new().prove(&mut tm, &[], t);
            assert_eq!(matches!(v, Verdict::Proved), valid, "validity of {e:?}: {v:?}");
            assert!(!matches!(v, Verdict::Unknown), "undecided: {e:?}");
        }
    }
}

// ----- rules for compiler idioms of the real-world corpus ----------------------------------
//
// One test per rule (or family of rules), each building the shape the rule looks for with its
// constants right and slightly off, on every input at small widths and on edge-biased inputs
// at the widths compilers use.  Each test also checks that the rule did fire, so that a rule
// that silently stops matching does not leave the test vacuous.

/// Every assignment of three n-bit symbols (indices 0, 1, 2) and the boolean, n <= 6.
fn all_triples(n: u8) -> Vec<REnv> {
    (0..1u64 << (3 * n))
        .flat_map(|a| [a, a | 1 << 62])
        .map(|a| REnv {
            exhaustive: Some(a),
            ..REnv::new(0)
        })
        .collect()
}

fn has(tm: &Terms, t: T, pred: &dyn Fn(&Node, u8) -> bool) -> bool {
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![t];
    while let Some(u) = stack.pop() {
        if seen.insert(u) {
            if pred(tm.node(u), tm.width(u)) {
                return true;
            }
            stack.extend(Prover::children_of(tm.node(u)));
        }
    }
    false
}

/// sext(x) * Y for products wider than a word, n < w <= 2n, Y an extension of any width
/// (`widening_mul`), and bits of such products.
#[test]
fn widening_products_of_any_width() {
    let mut r = Rng::new(seed(40));
    let mut fired = 0u32;
    for i in 0..iters(3000) {
        let w = r.pick(&[33u8, 40, 48, 48, 63, 64, 64, 64]);
        let half = w.div_ceil(2);
        let n = (half + r.below((w - half) as u64) as u8).min(w - 1);
        let m = 1 + r.below(w as u64 - 1) as u8;
        let x = if r.below(4) == 0 {
            sub(Sym(n, 0), Sym(n, 1))
        } else {
            Sym(n, 0)
        };
        let y = if m == n && r.below(3) == 0 {
            Sym(n, 1)
        } else {
            Sym(m, 2)
        };
        let ys = Ext(r.below(2) == 0, bx(y), w);
        let xs = sxt(x, w);
        let p = if r.below(2) == 0 {
            bin(B::Mul, xs, ys)
        } else {
            bin(B::Mul, ys, xs)
        };
        let e = match r.below(3) {
            0 => p,
            1 => {
                let lo = r.below(w as u64 - 1) as u8;
                let len = 1 + r.below((w - lo) as u64) as u8;
                Extract(bx(p), lo, len)
            }
            _ => add(p, Sym(w, 3)),
        };
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        assert_sound(
            &e,
            &mut tm,
            &mut sy,
            &envs(i, 32),
            &format!("widening product w={w} n={n} m={m}"),
        );
        let t = build(&e, &mut tm, &mut sy);
        let signed_product = |nd: &Node, wd: u8| {
            // A sign mask (the extension of one bit) is the correction term's own operand.
            matches!(nd, Node::Mul(a, b) if wd > 32
                && [*a, *b].iter().any(|&o| matches!(*tm.node(o), Node::SExt(v) if tm.width(v) > 1)))
        };
        fired += !has(&tm, t, &signed_product) as u32;
    }
    // Small widths do not reach the rule (w > 32): the identity it rests on is checked here on
    // every input for n < w <= 2n <= 12 and extensions of up to 6 bits.
    for n in 3u8..=6 {
        for w in n + 1..=2 * n {
            for m in 1..=w.min(6) {
                for ysig in [false, true] {
                    for x in 0..1u64 << n {
                        for y in 0..1u64 << m {
                            let yv = if ysig { sx(y, m) as u64 } else { y } & mk(w);
                            let want = (sx(x, n) as u64).wrapping_mul(yv) & mk(w);
                            let sext_s = if x >> (n - 1) & 1 == 1 { mk(n) } else { 0 };
                            let corr = (yv & mk(n)).wrapping_mul(sext_s) & mk(n);
                            let got = x.wrapping_mul(yv).wrapping_add(corr << n) & mk(w);
                            assert_eq!(got, want, "n={n} w={w} m={m} x={x} y={y}");
                        }
                    }
                }
            }
        }
    }
    assert!(
        fired > iters(3000) as u32 / 2,
        "the widening rule fired only {fired} times"
    );
}

/// A double-word addition done in halves, (R + carry(S)) :: S[0..n] (`concat_carry`), with
/// near misses: the carry of another sum, a sum that can wrap, the wrong bit.
fn carry_shape(r: &mut Rng, n: u8, wh: u8) -> E {
    let (a, b) = (Sym(n, 0), Sym(n, 1));
    let k = match r.below(3) {
        0 => 0,
        1 => r.below(4),
        _ => edge(r, n),
    };
    let wide = |r: &mut Rng, a: &E, b: &E, k: u64| -> E {
        let c = if r.below(4) == 0 { 2 } else { 1 };
        let mut ts = vec![(zx(a.clone(), n + 1), 1), (zx(b.clone(), n + 1), c)];
        if r.below(3) == 0 {
            ts.push((zx(Sym(1, 0), n + 1), 1));
        }
        Sum(n + 1, ts, k)
    };
    let s = wide(r, &a, &b, k);
    let other = if r.below(5) == 0 {
        wide(r, &b, &a, k ^ 1)
    } else {
        s.clone()
    };
    let bitpos = if r.below(6) == 0 { n - 1 } else { n };
    let carry = zx(Extract(bx(other), bitpos, 1), wh);
    let hi_rest = match r.below(4) {
        0 => Const(wh, 0),
        1 => Sym(wh, 3),
        2 => add(Sym(wh, 3), Const(wh, r.below(5))),
        _ => sub(zx(Extract(bx(Sym(2 * n, 0)), n, n.min(wh)), wh), Sym(wh, 3)),
    };
    let hi = if r.below(2) == 0 {
        add(hi_rest, carry)
    } else {
        add(carry, hi_rest)
    };
    let lo = Extract(bx(s), 0, n);
    Concat(bx(hi), bx(lo))
}

#[test]
fn add_with_carry_halves() {
    let mut r = Rng::new(seed(41));
    let mut fired = 0u32;
    for n in [2u8, 3, 4] {
        let all = all_triples(n);
        for _ in 0..iters(200) {
            let wh = 1 + r.below(n as u64) as u8;
            let e = carry_shape(&mut r, n, wh);
            let mut tm = Terms::new();
            let mut sy = Syms::new();
            assert_sound(&e, &mut tm, &mut sy, &all, &format!("carry n={n} wh={wh}"));
            let t = build(&e, &mut tm, &mut sy);
            fired += !has(&tm, t, &|nd, _| matches!(nd, Node::Concat(..))) as u32;
        }
    }
    for i in 0..iters(2000) {
        let e = carry_shape(&mut r, 32, 32);
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        assert_sound(&e, &mut tm, &mut sy, &envs(i, 32), "carry n=32");
    }
    assert!(fired > 100, "the carry rule fired only {fired} times");
}

/// A reciprocal multiplied into an operand that the normaliser has expanded
/// (`magic_factored`): M * zext(x mod d1) and, for operands bounded by d1, the same within
/// one word; with M, the shift and the bound right or off.
fn factored_shape(r: &mut Rng, n: u8) -> (E, Option<u64>) {
    let x = Sym(n, 0);
    let d1 = 3 + r.below(mk(n.min(12)) - 3);
    let rem = bin(B::URem, x, Const(n, d1));
    let d2 = 2 + r.below(d1.max(3) - 1);
    let wide = r.below(2) == 0;
    let (bits, w) = if wide {
        (n as u32, 2 * n)
    } else {
        // The operand is below d1, or (one time in four) the bound is taken one bit short.
        let b = 64 - (d1 - 1).leading_zeros();
        (if r.below(4) == 0 { b.saturating_sub(1).max(1) } else { b }, n)
    };
    // The smallest (M, s) for `bits`-bit operands, within the shifts a product of this width allows.
    let Some((mut m, mut s)) = (bits..w as u32).find_map(|s| {
        let p = 1u128 << s;
        let m = p.div_ceil(d2 as u128);
        (m * d2 as u128 - p <= 1u128 << (s - bits)).then_some((m, s))
    }) else {
        return (Const(1, 0), None);
    };
    let exact = r.below(3) != 0;
    if !exact {
        match r.below(4) {
            0 => m += 1,
            1 => m -= 1,
            2 => s += 1,
            _ => s = s.saturating_sub(1).max(1),
        }
    }
    if s >= w as u32 || m == 0 {
        return (Const(1, 0), None);
    }
    let op = if wide { zx(rem, w) } else { rem };
    let p = Scale(bx(op), m as u64);
    let len = 1 + r.below((w as u32 - s) as u64) as u8;
    (Extract(bx(p), s as u8, len), exact.then_some(m as u64))
}

#[test]
fn reciprocals_of_expanded_operands() {
    let mut r = Rng::new(seed(42));
    let mut fired = 0u32;
    for n in [5u8, 6, 8, 12, 12] {
        let all: Vec<REnv> = pinned(0..=mk(n));
        for _ in 0..iters(400) {
            let (e, exact) = factored_shape(&mut r, n);
            let mut tm = Terms::new();
            let mut sy = Syms::new();
            assert_sound(&e, &mut tm, &mut sy, &all, &format!("factored reciprocal n={n}"));
            let t = build(&e, &mut tm, &mut sy);
            // The multiplication by the reciprocal is gone.
            if let Some(m) = exact {
                let mul = |nd: &Node, _| matches!(nd, Node::Sum(ts, _) if ts.iter().any(|&(_, c)| c == m));
                fired += (m > 1 && !has(&tm, t, &mul)) as u32;
            }
        }
    }
    for i in 0..iters(1500) {
        let n = r.pick(&[16u8, 32, 32]);
        let (e, _) = factored_shape(&mut r, n);
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        let mut inputs = pinned(div_inputs(&mut r, 7, n));
        inputs.extend(envs(i, 8));
        assert_sound(&e, &mut tm, &mut sy, &inputs, &format!("factored reciprocal n={n}"));
    }
    // Within one word, operands bounded so that M * bound lands just below or just above 2^n
    // (the rule asks for no wrap-around; the bits it reads would survive one anyway), on
    // every input.
    for n in [8u8, 10, 12] {
        let all: Vec<REnv> = pinned(0..=mk(n));
        for _ in 0..iters(150) {
            let d2 = 3 + r.below(20);
            let s = 4 + r.below(n as u64 - 4) as u32;
            let m = (1u64 << s).div_ceil(d2) | 1;
            let d1 = ((1u64 << n) / m + r.below(5)).saturating_sub(2).clamp(3, mk(n));
            let rem = bin(B::URem, Sym(n, 0), Const(n, d1));
            let len = 1 + r.below((n as u32 - s) as u64) as u8;
            let e = Extract(bx(Scale(bx(rem), m)), s as u8, len);
            let mut tm = Terms::new();
            let mut sy = Syms::new();
            assert_sound(
                &e,
                &mut tm,
                &mut sy,
                &all,
                &format!("bounded reciprocal n={n} d1={d1} M={m} s={s}"),
            );
        }
    }
    assert!(fired > 50, "the factored reciprocal rule fired only {fired} times");
}

/// Shifted terms, rotations written with shifts, the SHA-2 choice and majority functions in
/// their written and compiled forms, `or` with a constant, and if-then-else chains on one
/// term (`extract`, `rotation`, `xor_of_ands`, `masked_by_complements`, `or`, `ite`).
fn bitwise_shape(r: &mut Rng, n: u8) -> E {
    let (a, b, c) = (Sym(n, 0), Sym(n, 1), Sym(n, 2));
    let pick = |r: &mut Rng| -> E {
        match r.below(7) {
            0 => Sym(n, 0),
            1 => Sym(n, 1),
            2 => Sym(n, 2),
            3 => add(Sym(n, 0), Sym(n, 1)),
            4 => Sum(n, vec![(Sym(n, 2), 1), (Sym(n, 1), mk(n))], r.below(3)),
            // A sum with multiples of powers of two, which come out of a right shift's extract
            // (the state of a hash after some rounds): `x >> k` does not show x.
            5 => Sum(
                n,
                vec![
                    (Sym(n, 0), r.pick(&[1, 3, 5, 9])),
                    (Sym(n, 1), r.pick(&[2, 4, 8, 12])),
                    (Sym(n, 2), r.pick(&[4, 6, 8, 16, 32])),
                ],
                r.below(9),
            ),
            _ => Un(U::Not, bx(Sym(n, r.below(3) as u8))),
        }
    };
    let and = |x: E, y: E| bin(B::And, x, y);
    let xor = |x: E, y: E| bin(B::Xor, x, y);
    match r.below(10) {
        0 => {
            let j = r.below(n as u64) as u32;
            let lo = r.below(n as u64) as u8;
            let len = 1 + r.below((n - lo) as u64) as u8;
            Extract(bx(Scale(bx(pick(r)), 1 << j)), lo, len)
        }
        1 => {
            let x = pick(r);
            let k = 1 + r.below(n as u64 - 1) as u32;
            let k2 = if r.below(5) == 0 {
                n as u32 - k + 1
            } else {
                n as u32 - k
            };
            let y = if r.below(6) == 0 { pick(r) } else { x.clone() };
            let op = r.pick(&[B::Or, B::Xor, B::Add]);
            let (p, q) = (ShC(1, bx(x), k), ShC(0, bx(y), k2));
            if r.below(2) == 0 { bin(op, p, q) } else { bin(op, q, p) }
        }
        2 => {
            // maj(x, y, z) as written and as compiled, operands possibly repeated.
            let (x, y, z) = (pick(r), pick(r), pick(r));
            match r.below(4) {
                0 => xor(xor(and(x.clone(), y.clone()), and(x, z.clone())), and(y, z)),
                1 => xor(and(x.clone(), y.clone()), and(z, xor(x, y))),
                2 => xor(and(xor(y.clone(), z.clone()), x), and(y, z)),
                _ => xor(and(x.clone(), y.clone()), and(xor(x, z.clone()), z)),
            }
        }
        3 => {
            // ch(x, y, z), the complement as `not` or as a sum, combined by ^, | or +.
            let x = pick(r);
            let nx = match r.below(3) {
                0 => Un(U::Not, bx(x.clone())),
                1 => sub(Const(n, mk(n)), x.clone()),
                _ => sub(Const(n, 0), x.clone()), // not a complement
            };
            let op = r.pick(&[B::Xor, B::Or, B::Add]);
            bin(op, and(x, pick(r)), and(pick(r), nx))
        }
        4 => xor(and(pick(r), c.clone()), and(pick(r), c.clone())),
        5 | 6 => {
            // A chain of tests of one term against constants, some repeated.
            let l = if r.below(2) == 0 {
                sub(a.clone(), b.clone())
            } else {
                a.clone()
            };
            let mut e = pick(r);
            for _ in 0..1 + r.below(4) {
                let k = r.below(4);
                let cond = if r.below(4) == 0 {
                    bin(B::Ult, l.clone(), Const(n, k))
                } else {
                    bin(B::Eq, l.clone(), Const(n, k))
                };
                e = if r.below(3) == 0 {
                    Ite(bx(cond), bx(e), bx(pick(r)))
                } else {
                    Ite(bx(cond), bx(pick(r)), bx(e))
                };
            }
            e
        }
        7 => {
            // Nested tests of the same term.
            let cond = bin(B::Eq, sub(a.clone(), c.clone()), Const(n, r.below(3)));
            let other = bin(B::Eq, sub(a.clone(), c.clone()), Const(n, r.below(3)));
            let inner = Ite(bx(other), bx(pick(r)), bx(pick(r)));
            if r.below(2) == 0 {
                Ite(bx(cond), bx(inner), bx(pick(r)))
            } else {
                Ite(bx(cond), bx(pick(r)), bx(inner))
            }
        }
        8 => bin(
            B::Or,
            bin(B::URem, a, Const(n, 2 + r.below(5))),
            Const(n, r.next() & mk(n)),
        ),
        _ => bin(
            B::Or,
            bin(B::And, b, Const(n, r.next() & mk(n))),
            Const(n, r.next() & mk(n)),
        ),
    }
}

#[test]
fn bitwise_normal_forms() {
    let mut r = Rng::new(seed(43));
    for n in [3u8, 4] {
        let all = all_triples(n);
        for _ in 0..iters(600) {
            let e = bitwise_shape(&mut r, n);
            let mut tm = Terms::new();
            let mut sy = Syms::new();
            assert_sound(&e, &mut tm, &mut sy, &all, &format!("bitwise n={n}"));
        }
    }
    for i in 0..iters(3000) {
        let n = r.pick(&[8u8, 16, 32, 32]);
        let e = bitwise_shape(&mut r, n);
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        assert_sound(&e, &mut tm, &mut sy, &envs(i, 24), &format!("bitwise n={n}"));
    }
    // The rules fire: majority as written and as compiled meet, choice with ^ and with + meet,
    // a rotation written with shifts meets the rotate instruction's form.
    let mut tm = Terms::new();
    let mut sy = Syms::new();
    let (x, y, z) = (Sym(32, 0), Sym(32, 1), add(Sym(32, 2), Sym(32, 0)));
    let and = |p: E, q: E| bin(B::And, p, q);
    let xor = |p: E, q: E| bin(B::Xor, p, q);
    let maj1 = xor(
        xor(and(x.clone(), y.clone()), and(x.clone(), z.clone())),
        and(y.clone(), z.clone()),
    );
    let maj2 = xor(and(x.clone(), y.clone()), and(z.clone(), xor(x.clone(), y.clone())));
    assert_eq!(
        build(&maj1, &mut tm, &mut sy),
        build(&maj2, &mut tm, &mut sy),
        "majority"
    );
    let nz = sub(Const(32, mk(32)), z.clone());
    let ch1 = xor(and(z.clone(), x.clone()), and(Un(U::Not, bx(z.clone())), y.clone()));
    let ch2 = add(and(z.clone(), x.clone()), and(nz, y.clone()));
    assert_eq!(build(&ch1, &mut tm, &mut sy), build(&ch2, &mut tm, &mut sy), "choice");
    let rot1 = bin(B::Or, ShC(1, bx(z.clone()), 7), ShC(0, bx(z.clone()), 25));
    let rot2 = Concat(bx(Extract(bx(z.clone()), 0, 7)), bx(Extract(bx(z), 7, 25)));
    assert_eq!(
        build(&rot1, &mut tm, &mut sy),
        build(&rot2, &mut tm, &mut sy),
        "rotation"
    );
    // Also of a sum whose right shift takes its multiples of 2^k out of the extract.
    for k in [2u32, 3, 6, 13] {
        let s = Sum(32, vec![(Sym(32, 0), 5), (Sym(32, 1), 8), (Sym(32, 2), 64)], 3);
        let rot1 = bin(B::Or, ShC(1, bx(s.clone()), k), ShC(0, bx(s.clone()), 32 - k));
        let rot2 = Concat(
            bx(Extract(bx(s.clone()), 0, k as u8)),
            bx(Extract(bx(s), k as u8, 32 - k as u8)),
        );
        assert_eq!(
            build(&rot1, &mut tm, &mut sy),
            build(&rot2, &mut tm, &mut sy),
            "rotation of a sum by {k}"
        );
    }
}

/// Quotients divided again, tested against zero and compared with constants (`as_quotient`,
/// `eq_const`, `ult`).
fn quotient_shape(r: &mut Rng, n: u8) -> E {
    let x = if r.below(4) == 0 {
        AddConst(bx(Sym(n, 0)), r.below(9))
    } else {
        Sym(n, 0)
    };
    let d = |r: &mut Rng| match r.below(4) {
        0 => 1 + r.below(4),
        1 => r.pick(DIVS) & mk(n),
        2 => 1u64 << r.below(n as u64),
        _ => edge(r, n),
    };
    let q1 = match r.below(3) {
        0 => bin(B::UDiv, x.clone(), Const(n, d(r))),
        1 => ShC(1, bx(bin(B::UDiv, x.clone(), Const(n, d(r)))), r.below(n as u64) as u32),
        _ => bin(B::UDiv, ShC(1, bx(x.clone()), r.below(n as u64) as u32), Const(n, d(r))),
    };
    let q = if r.below(3) != 0 {
        bin(B::UDiv, q1, Const(n, d(r)))
    } else {
        q1
    };
    let c = match r.below(4) {
        0 => 0,
        1 => 1 + r.below(12),
        2 => mk(n) - r.below(3),
        _ => edge(r, n),
    };
    match r.below(6) {
        0 => bin(B::Eq, q, Const(n, 0)),
        1 => bin(B::Ne, Const(n, 0), q),
        2 => bin(B::Ult, q, Const(n, c)),
        3 => bin(B::Ult, Const(n, c), q),
        4 => bin(B::Ule, q, Const(n, c)),
        _ => q,
    }
}

#[test]
fn nested_quotients_and_their_tests() {
    let mut r = Rng::new(seed(44));
    let mut fired = 0u32;
    for n in [4u8, 6, 8] {
        let all: Vec<REnv> = pinned(0..=mk(n));
        for _ in 0..iters(800) {
            let e = quotient_shape(&mut r, n);
            let mut tm = Terms::new();
            let mut sy = Syms::new();
            assert_sound(&e, &mut tm, &mut sy, &all, &format!("quotients n={n}"));
            let t = build(&e, &mut tm, &mut sy);
            // Tests and double divisions keep at most one division.
            let mut count = 0;
            let mut seen = std::collections::HashSet::new();
            let mut stack = vec![t];
            while let Some(u) = stack.pop() {
                if seen.insert(u) {
                    count += matches!(tm.node(u), Node::UDiv(..)) as u32;
                    stack.extend(Prover::children_of(tm.node(u)));
                }
            }
            fired += (count <= 1) as u32;
        }
    }
    for i in 0..iters(2000) {
        let n = r.pick(&[16u8, 32, 32, 64]);
        let e = quotient_shape(&mut r, n);
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        let mut inputs = pinned(div_inputs(&mut r, 10, n));
        inputs.extend(envs(i, 8));
        assert_sound(&e, &mut tm, &mut sy, &inputs, &format!("quotients n={n}"));
    }
    assert!(
        fired > iters(2400) as u32 / 2,
        "the quotient rules fired only {fired} times"
    );
}

/// The theorem behind the chunked double-word remainder, on every value of 14 bits: with
/// 2^b == 1 (mod d), x is congruent modulo d to the sum of its b-bit chunks.  (The rule
/// itself, for chunks of 17 to 31 bits, is fuzzed by `double_word_division`.)
#[test]
fn chunked_remainder_theorem() {
    for d in (3u64..200).step_by(2) {
        for b in 2u32..=10 {
            if (1u64 << b) % d != 1 {
                continue;
            }
            for x in 0u64..1 << 14 {
                let (mut s, mut v) = (0u64, x);
                while v != 0 {
                    s += v & ((1 << b) - 1);
                    v >>= b;
                }
                assert_eq!(s % d, x % d, "d={d} b={b} x={x}");
            }
        }
    }
}

/// The memory model's reads through a write log whose addresses are related only through the
/// path (`Ctx::mem_read`): aligned accesses of one size, each either the same or disjoint, and
/// single bytes picked from a wider store by testing the offset.  Every read is checked on
/// concrete inputs that satisfy the path against a byte array written in the same order.
#[test]
fn memory_reads_through_unrelated_stores() {
    use cverif::sym::{Ctx, Limits, Mem};
    let mut r = Rng::new(seed(45));
    let mut aligned_reads = 0u32;
    for i in 0..iters(400) {
        let mut ctx = Ctx::new(Limits::default());
        let (p, q) = (ctx.tm.sym("p", 32), ctx.tm.sym("q", 32));
        let aligned = r.below(3) != 0;
        if aligned {
            for b in [p, q] {
                let low = ctx.tm.extract(b, 0, 2);
                let z = ctx.tm.konst(2, 0);
                let c = ctx.tm.eq(low, z);
                ctx.pc.push(c);
            }
        }
        let mut mem = Mem::default();
        // (base is q, offset, size, value symbol)
        let mut writes: Vec<(bool, u64, u8, T)> = Vec::new();
        for k in 0..2 + r.below(6) {
            let size = r.pick(&[1u8, 2, 4, 4]);
            let off = if aligned && size == 4 {
                4 * r.below(4)
            } else {
                r.below(14)
            };
            let on_q = r.below(2) == 0;
            let base = if on_q { q } else { p };
            let addr = ctx.tm.add_const(base, off);
            let v = ctx.tm.sym(&format!("v{k}"), size * 8);
            ctx.mem_write(&mut mem, addr, size, v);
            writes.push((on_q, off, size, v));
        }
        let mut reads = Vec::new();
        for _ in 0..4 {
            let size = r.pick(&[1u8, 2, 4, 4]);
            let off = if aligned && size == 4 {
                4 * r.below(4)
            } else {
                r.below(14)
            };
            let on_q = r.below(2) == 0;
            let base = if on_q { q } else { p };
            let addr = ctx.tm.add_const(base, off);
            let t = ctx.mem_read(&mem, addr, size, &mut |ctx: &mut Ctx, a: T, s: u8| ctx.tm.load(0, a, s));
            aligned_reads += (aligned && size == 4 && matches!(ctx.tm.node(t), Node::Ite(..))) as u32;
            reads.push((on_q, off, size, t));
        }
        // Concrete inputs on the path: q close to p (so that stores overlap) or far from it.
        for j in 0..24u64 {
            let mut env = Env::default();
            let mut rr = Rng::new(mix(i * 64 + j));
            let pv = (rr.next() as u32 as u64) & if aligned { !3 } else { !0 };
            let delta = match rr.below(3) {
                0 => 0x1000,
                _ => rr.below(17).wrapping_sub(8),
            };
            let qv = pv.wrapping_add(delta & if aligned { !3 } else { !0 }) & 0xffff_ffff;
            let ids: Vec<(T, u64)> = vec![(p, pv), (q, qv)];
            let mut bytes: HashMap<u64, u8> = HashMap::new();
            for a in 0..40u64 {
                for base in [pv, qv] {
                    let addr = base.wrapping_add(a) & 0xffff_ffff;
                    let b = mix(i ^ j << 20 ^ addr) as u8;
                    bytes.insert(addr, b);
                    env.mem.insert((0, addr), b);
                }
            }
            for (t, v) in ids {
                if let Node::Sym(id) = *ctx.tm.node(t) {
                    env.syms.insert(id, v);
                }
            }
            for &(on_q, off, size, v) in &writes {
                let val = rr.next() & mk(size * 8);
                if let Node::Sym(id) = *ctx.tm.node(v) {
                    env.syms.insert(id, val);
                }
                let base = if on_q { qv } else { pv };
                for k in 0..size as u64 {
                    bytes.insert(base.wrapping_add(off + k) & 0xffff_ffff, (val >> (8 * k)) as u8);
                }
            }
            for &(on_q, off, size, t) in &reads {
                let base = if on_q { qv } else { pv };
                let mut want = 0u64;
                for k in (0..size as u64).rev() {
                    want = want << 8 | bytes[&(base.wrapping_add(off + k) & 0xffff_ffff)] as u64;
                }
                let got = ctx.tm.eval(t, &env, &mut HashMap::new());
                assert_eq!(
                    got,
                    want,
                    "read of {size} at {}+{off} (aligned: {aligned}, p={pv:#x} q={qv:#x}): {}",
                    if on_q { "q" } else { "p" },
                    ctx.tm.show(t)
                );
            }
        }
    }
    assert!(
        aligned_reads > 50,
        "aligned reads were resolved word by word only {aligned_reads} times"
    );
}

/// Comparisons of a sum with a constant, which the bit-blaster states as an interval the
/// sum's base lies in (`Prover::sum_atom`): every atom, and every implication between two
/// atoms over sums that differ by sign and constant, is decided as exhaustive evaluation
/// says.  The terms are built through the constructors, so whatever shape they leave is
/// what is tested.
#[test]
fn sums_against_constants() {
    let mut r = Rng::new(seed(40));
    let (mut proved, mut refuted) = (0u32, 0u32);
    for _ in 0..iters(150) {
        let w = r.pick(&[1u8, 2, 3, 4, 5]);
        let m = mk(w);
        let mut tm = Terms::new();
        let mut p = Prover::new();
        let (a, b) = (tm.sym("a", w), tm.sym("b", w));
        let ids: Vec<u32> = [a, b]
            .iter()
            .map(|&t| match *tm.node(t) {
                Node::Sym(id) => id,
                _ => unreachable!(),
            })
            .collect();
        // One base, used with both signs and several constants.
        let coef = |r: &mut Rng| match r.below(4) {
            0 => 1,
            1 => m,
            _ => r.below(m + 1),
        };
        let (ca, cb) = (coef(&mut r), coef(&mut r));
        let atom = |r: &mut Rng, tm: &mut Terms| {
            let (sa, sb) = (tm.scale(a, ca), tm.scale(b, cb));
            let mut s = tm.add(sa, sb);
            if r.below(2) == 0 {
                s = tm.neg(s);
            }
            let s = tm.add_const(s, r.below(m + 1));
            let c = tm.konst(
                w,
                if r.below(3) == 0 {
                    edge(r, w) & m
                } else {
                    r.below(m + 1)
                },
            );
            let t = match r.below(5) {
                0 => tm.ult(s, c),
                1 => tm.ult(c, s),
                2 => tm.slt(s, c),
                3 => tm.slt(c, s),
                _ => tm.eq(s, c),
            };
            if r.below(2) == 0 { tm.not(t) } else { t }
        };
        for _ in 0..12 {
            let n = r.below(3) as usize;
            let assume: Vec<T> = (0..n).map(|_| atom(&mut r, &mut tm)).collect();
            let goal = atom(&mut r, &mut tm);
            let mut valid = true;
            for x in 0..=m {
                for y in 0..=m {
                    let mut env = Env::default();
                    env.syms.insert(ids[0], x);
                    env.syms.insert(ids[1], y);
                    let mut memo = HashMap::new();
                    if assume.iter().all(|&t| tm.eval(t, &env, &mut memo) == 1) && tm.eval(goal, &env, &mut memo) == 0 {
                        valid = false;
                    }
                }
            }
            match p.prove(&mut tm, &assume, goal) {
                Verdict::Proved => {
                    assert!(
                        valid,
                        "proved, but false for some input: {} from {:?}",
                        tm.show(goal),
                        assume
                    );
                    proved += 1;
                }
                Verdict::Refuted(env) => {
                    assert!(!valid, "refuted, but valid: {}", tm.show(goal));
                    let mut memo = HashMap::new();
                    assert!(
                        assume.iter().all(|&t| tm.eval(t, &env, &mut memo) == 1),
                        "model breaks an assumption"
                    );
                    assert_eq!(tm.eval(goal, &env, &mut memo), 0, "model satisfies the goal");
                    refuted += 1;
                }
                Verdict::Unknown => panic!("undecided: {}", tm.show(goal)),
            }
        }
    }
    assert!(proved > 50 && refuted > 50, "{proved} proved, {refuted} refuted");
}

/// A constant divided by a value of either sign (`INT_MIN / x`, `INT_MAX / x`): the constructor
/// splits it on the divisor's sign into unsigned quotients of the magnitudes.  Checked
/// exhaustively at 8 bits against the ARM convention (x / 0 == 0, INT_MIN / -1 == INT_MIN),
/// and the forms code without a signed divide computes are proved equal at 32 bits where the
/// path knows the sign.
#[test]
fn constant_divided_by_a_value_of_either_sign() {
    let mut tm = Terms::new();
    let b = tm.sym("b", 8);
    let Node::Sym(id) = *tm.node(b) else { unreachable!() };
    for k in 0..256u64 {
        let kt = tm.konst(8, k);
        let q = tm.sdiv(kt, b);
        for v in 0..256u64 {
            let (x, y) = (k as u8 as i8 as i32, v as u8 as i8 as i32);
            let want = if y == 0 { 0 } else { x.wrapping_div(y) as u8 as u64 };
            let want = if x == -128 && y == -1 { 0x80 } else { want };
            let mut env = Env::default();
            env.syms.insert(id, v);
            assert_eq!(tm.eval(q, &env, &mut HashMap::new()) & 0xff, want, "{x} / {y}");
        }
    }
    let x = tm.sym("x", 32);
    let zero = tm.konst(32, 0);
    let pos = tm.slt(zero, x);
    let neg = tm.slt(x, zero);
    let (min, max, two31) = (
        tm.konst(32, 0x8000_0000),
        tm.konst(32, 0x7fff_ffff),
        tm.konst(32, 0x8000_0000),
    );
    let cases = [
        // INT_MAX / x == INT_MAX /u x for x > 0
        (pos, max, tm.udiv(max, x)),
        // INT_MIN / x == -(0x80000000 /u x) for x > 0
        (pos, min, {
            let q = tm.udiv(two31, x);
            tm.neg(q)
        }),
        // INT_MAX / x == -(INT_MAX /u -x) for x < 0
        (neg, max, {
            let nx = tm.neg(x);
            let q = tm.udiv(max, nx);
            tm.neg(q)
        }),
    ];
    for (known, k, code) in cases {
        let q = tm.sdiv(k, x);
        let same = tm.eq(q, code);
        let mut p = Prover::new();
        assert!(matches!(p.prove(&mut tm, &[known], same), Verdict::Proved));
        // (and not without what the path knows)
        let mut p = Prover::new();
        assert!(!matches!(p.prove(&mut tm, &[], same), Verdict::Proved));
    }
}

// ----- byte-wise reassembly ---------------------------------------------------------

/// A value put together from pieces of another one (`b0 | b1 << 8 | b2 << 16 | b3 << 24`, in any
/// order, with `|` or `+`, from bytes or halves, possibly shifted as a whole or with pieces
/// missing): the normaliser agrees with the reference, and the whole value put together again
/// is the very term it was taken from.
#[test]
fn byte_reassembly() {
    let mut r = Rng::new(seed(41));
    let mut tm = Terms::new();
    let mut sy = Syms::new();
    for i in 0..iters(3_000) {
        if i % 200 == 0 {
            tm = Terms::new();
            sy = Syms::new();
        }
        let src = match r.below(3) {
            0 => Sym(32, 0),
            1 => AddConst(bx(Sym(32, 0)), r.below(64).wrapping_sub(32)),
            _ => Bin(B::Add, bx(Sym(32, 0)), bx(Sym(32, 1))),
        };
        let unit: u8 = if r.below(100) < 70 { 8 } else { 16 };
        let mut pieces: Vec<u8> = (0..32 / unit).map(|k| k * unit).collect();
        let full = r.below(100) < 60;
        if !full {
            let n = r.below(pieces.len() as u64) as usize;
            pieces.remove(n);
        }
        // Shuffle.
        for k in (1..pieces.len()).rev() {
            let j = r.below(k as u64 + 1) as usize;
            pieces.swap(k, j);
        }
        let shift = if full || r.below(100) < 50 { 0 } else { unit as u32 };
        let op = if r.below(100) < 50 { B::Or } else { B::Add };
        let mut e: Option<E> = None;
        for &lo in &pieces {
            let p = Ext(false, bx(Extract(bx(src.clone()), lo, unit)), 32);
            let p = if lo as u32 + shift == 0 {
                p
            } else {
                ShC(0, bx(p), lo as u32 + shift)
            };
            e = Some(match e {
                None => p,
                Some(acc) => bin(op, acc, p),
            });
        }
        let e = e.unwrap();
        assert_sound(&e, &mut tm, &mut sy, &envs(i, 12), "byte reassembly");
        if full && shift == 0 {
            let whole = build(&e, &mut tm, &mut sy);
            let orig = build(&src, &mut tm, &mut sy);
            assert_eq!(whole, orig, "not normalised: {e:?} is {}", tm.show(whole));
        }
    }
}

/// A double word as the source has it (one 64-bit value) and as a 32-bit machine computes it
/// in halves (high word, low word): additions with `adds` / `adc`, bitwise operations word by
/// word, rotations with shifts of both words.
fn double_word(r: &mut Rng, depth: u32) -> (E, E, E) {
    let pair = |hi: E, lo: E| (Concat(bx(hi.clone()), bx(lo.clone())), hi, lo);
    if depth == 0 || r.below(4) == 0 {
        return match r.below(4) {
            0 | 1 => {
                let i = 2 * r.below(3) as u8;
                pair(Sym(32, i + 1), Sym(32, i))
            }
            2 => {
                let a = AddConst(bx(Sym(32, 6)), 8 * r.below(3));
                let src = Load(0, bx(a.clone()), 8);
                let (h, l) = (Load(0, bx(AddConst(bx(a.clone()), 4)), 4), Load(0, bx(a), 4));
                (src, h, l)
            }
            _ => {
                let x = Sym(32, r.below(6) as u8);
                (zx(x.clone(), 64), Const(32, 0), x)
            }
        };
    }
    let (s1, h1, l1) = double_word(r, depth - 1);
    match r.below(7) {
        0..=2 => {
            let (s2, h2, l2) = double_word(r, depth - 1);
            let wide = Sum(33, vec![(zx(l1.clone(), 33), 1), (zx(l2.clone(), 33), 1)], 0);
            let lo = Extract(bx(wide.clone()), 0, 32);
            let carry = zx(Extract(bx(wide), 32, 1), 32);
            let hi = match r.below(3) {
                0 => add(add(h1, h2), carry),
                1 => add(h1, add(carry, h2)),
                _ => add(add(carry, h1), h2),
            };
            let src = if r.below(2) == 0 { add(s1, s2) } else { add(s2, s1) };
            (src, hi, lo)
        }
        3 | 4 => {
            let (s2, h2, l2) = double_word(r, depth - 1);
            let op = r.pick(&[B::Xor, B::And, B::Or, B::Xor]);
            (bin(op, s1, s2), bin(op, h1, h2), bin(op, l1, l2))
        }
        5 => (Un(U::Not, bx(s1)), Un(U::Not, bx(h1)), Un(U::Not, bx(l1))),
        _ => {
            let n = 1 + r.below(63) as u32;
            let src = bin(B::Or, ShC(1, bx(s1.clone()), n), ShC(0, bx(s1), 64 - n));
            let (h, l, m) = if n >= 32 { (l1, h1, n - 32) } else { (h1, l1, n) };
            if m == 0 {
                return (src, h, l);
            }
            let half = |a: &E, b: &E| bin(B::Or, ShC(1, bx(a.clone()), m), ShC(0, bx(b.clone()), 32 - m));
            (src, half(&h, &l), half(&l, &h))
        }
    }
}

/// The rules that keep 64-bit sums in 32-bit words (`split_words`, `carry_chain`, the fields
/// of sums and 8-byte loads by words, the double word made of its words, the complement's
/// high word, zero extension of sums of disjoint parts, chains of exclusive ors): every
/// value equals the reference's, and the source's 64-bit computation and the machine's in
/// halves mostly build the same term.
#[test]
fn double_words_in_halves() {
    let mut r = Rng::new(seed(47));
    let (mut met, mut tried) = (0u32, 0u32);
    for i in 0..iters(1500) {
        let depth = 1 + r.below(3) as u32;
        let (src, hi, lo) = double_word(&mut r, depth);
        let mach = Concat(bx(hi), bx(lo));
        let env = envs(i, 24);
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        assert_sound(&src, &mut tm, &mut sy, &env, "double word, source");
        assert_sound(&mach, &mut tm, &mut sy, &env, "double word, halves");
        let (a, b) = (build(&src, &mut tm, &mut sy), build(&mach, &mut tm, &mut sy));
        tried += 1;
        met += (a == b) as u32;
    }
    assert!(
        met * 4 > tried * 3,
        "the source and the halves met in {met} of {tried} cases"
    );
}

/// Fields of terms deeper than the height at which `extract` stops pushing into the operands
/// (a hash state after many rounds), in words and across them: every value is the
/// reference's, and building them terminates.
#[test]
fn fields_of_deep_terms() {
    let mut r = Rng::new(seed(48));
    for i in 0..iters(40) {
        let w = r.pick(&[32u8, 64]);
        // (A rotation names its operand twice: at most six of them keep the tree small.)
        let mut e = Sym(w, 0);
        let mut rotations = 0;
        for _ in 0..40 + r.below(16) {
            let n = 1 + r.below(w as u64 - 1) as u32;
            let leaf = Sym(w, 1 + r.below(3) as u8);
            e = match r.below(6) {
                0 if rotations < 6 => {
                    rotations += 1;
                    bin(B::Or, ShC(1, bx(e.clone()), n), ShC(0, bx(e), w as u32 - n))
                }
                0..=2 => add(e, leaf),
                3 => bin(B::Xor, e, leaf),
                4 => bin(B::And, e, Un(U::Not, bx(leaf))),
                _ => sub(leaf, e),
            };
        }
        let mut tm = Terms::new();
        let mut sy = Syms::new();
        let env = envs(i, 8);
        for _ in 0..6 {
            let lo = r.below(w as u64) as u8;
            let len = 1 + r.below((w - lo) as u64) as u8;
            assert_sound(
                &Extract(bx(e.clone()), lo, len),
                &mut tm,
                &mut sy,
                &env,
                "field of a deep term",
            );
        }
    }
    // The low word of a deep sum the machine makes one bit wider for its carry (`adds`) is
    // the sum at its own width, the term the source builds, not a field of the wider sum.
    let mut tm = Terms::new();
    let mut x = tm.sym("x", 32);
    for k in 0..48 {
        let y = tm.sym(&format!("y{k}"), 32);
        let r = tm.xor(x, y);
        x = tm.add(x, r);
    }
    let y = tm.sym("y", 32);
    let narrow = tm.add(x, y);
    let (wx, wy) = (tm.zext(x, 33), tm.zext(y, 33));
    let wide = tm.add(wx, wy);
    assert_eq!(tm.extract(wide, 0, 32), narrow, "low word of a widened deep sum");
}
