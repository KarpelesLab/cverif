//! Random C programs without undefined behaviour, for differential testing of cverif against
//! real compilers (in the spirit of Csmith and YARPGen).
//!
//! A program is a set of functions over integer globals, structures, unions, bit-fields,
//! arrays, pointers, memory-mapped registers and external functions, written the way
//! firmware is written.  Undefined behaviour is excluded by construction, for every value of
//! every input (parameters, globals, results of external calls, peripheral registers):
//!
//! * signed `+ - *` whose result could overflow go through a `safe_*` wrapper (the operation
//!   is skipped when it would overflow, as Csmith does) or are done in the unsigned type of the
//!   same width and converted back (implementation-defined, modulo with GCC and clang);
//! * division and remainder are guarded against zero and `MIN / -1`, or divide by a constant
//!   other than 0 and -1;
//! * shift counts are masked to the width of the promoted left operand, and left shifts are done
//!   on unsigned operands (or on small non-negative ones);
//! * array indices are masked or reduced modulo the length; pointers point into objects of their
//!   own type that are at least as long as the pointer is used for;
//! * every object is initialised before it is read; every function returns a value;
//! * calls, volatile accesses and other side effects appear only at statement level, so no
//!   full expression depends on an unspecified order of evaluation;
//! * loops are bounded by construction.
//!
//! Generation is deterministic in the seed and uses only this file's PRNG.

use std::fmt::Write as _;

/// SplitMix64.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        let mut r = Rng(seed ^ 0x6a09_e667_f3bc_c908);
        r.next();
        r
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// Uniform in `0..n` (0 when `n` is 0).
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }
    /// Uniform in `lo..=hi`.
    pub fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }
    pub fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len() as u64) as usize]
    }
}

/// Which constructs to generate.  Everything is on by default; a feature can be switched off
/// to find out which construct a failure depends on (`CVERIF_RANDPROG_NO=div,i64`).
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub disabled: Vec<String>,
}

/// The features `Config::disabled` may name.
pub const FEATURES: &[&str] = &[
    "i64", "mul", "div", "shift", "ternary", "loops", "switch", "goto", "mmio", "volatile", "struct", "union",
    "bitfield", "ptr", "calls", "extcalls", "statics", "bytes", "enum", "fnptr",
];

impl Config {
    pub fn from_list(list: &str) -> Config {
        let disabled: Vec<String> = list
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        for d in &disabled {
            assert!(
                FEATURES.contains(&d.as_str()),
                "unknown feature `{d}`; known: {FEATURES:?}"
            );
        }
        Config { disabled }
    }
    fn on(&self, f: &str) -> bool {
        !self.disabled.iter().any(|d| d == f)
    }
}

/// An integer type as far as arithmetic is concerned: width (the declared width of a
/// bit-field), signedness, and whether it is `_Bool`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Ty {
    pub bits: u8,
    pub signed: bool,
    pub boolean: bool,
}

const fn ty(bits: u8, signed: bool) -> Ty {
    Ty {
        bits,
        signed,
        boolean: false,
    }
}
const BOOL: Ty = Ty {
    bits: 1,
    signed: false,
    boolean: true,
};
const S8: Ty = ty(8, true);
const U8: Ty = ty(8, false);
const S16: Ty = ty(16, true);
const U16: Ty = ty(16, false);
const S32: Ty = ty(32, true);
const U32: Ty = ty(32, false);
const S64: Ty = ty(64, true);
const U64: Ty = ty(64, false);
const INT: Ty = S32;

/// Integer promotion.  Everything narrower than `int` (including bit-fields narrower than 32
/// bits, signed or not) becomes `int`.
fn promote(t: Ty) -> Ty {
    if t.bits < 32 { INT } else { ty(t.bits, t.signed) }
}

/// The usual arithmetic conversions.
fn arith(a: Ty, b: Ty) -> Ty {
    let (a, b) = (promote(a), promote(b));
    if a.signed == b.signed {
        ty(a.bits.max(b.bits), a.signed)
    } else {
        let (u, s) = if a.signed { (b, a) } else { (a, b) };
        if u.bits >= s.bits { u } else { s }
    }
}

fn unsigned(t: Ty) -> Ty {
    ty(t.bits, false)
}

/// The canonical spelling of an 8/16/32/64-bit type or `_Bool`.
fn canon(t: Ty) -> &'static str {
    match (t.boolean, t.bits, t.signed) {
        (true, ..) => "_Bool",
        (_, 8, true) => "int8_t",
        (_, 8, false) => "uint8_t",
        (_, 16, true) => "int16_t",
        (_, 16, false) => "uint16_t",
        (_, 32, true) => "int32_t",
        (_, 32, false) => "uint32_t",
        (_, 64, true) => "int64_t",
        (_, 64, false) => "uint64_t",
        _ => panic!("no spelling for {t:?}"),
    }
}

/// Spellings of scalar types, weighted towards 32 bits.  Plain `char` is unsigned on ARM.
const SPELLINGS: &[(&str, Ty)] = &[
    ("_Bool", BOOL),
    ("char", U8),
    ("signed char", S8),
    ("unsigned char", U8),
    ("int8_t", S8),
    ("uint8_t", U8),
    ("uint8_t", U8),
    ("short", S16),
    ("unsigned short", U16),
    ("int16_t", S16),
    ("uint16_t", U16),
    ("int", S32),
    ("int", S32),
    ("unsigned", U32),
    ("long", S32),
    ("unsigned long", U32),
    ("int32_t", S32),
    ("int32_t", S32),
    ("uint32_t", U32),
    ("uint32_t", U32),
    ("uint32_t", U32),
    ("long long", S64),
    ("unsigned long long", U64),
    ("int64_t", S64),
    ("uint64_t", U64),
];

fn min_text(t: Ty) -> &'static str {
    match t.bits {
        32 => "(-2147483647 - 1)",
        _ => "(-9223372036854775807LL - 1)",
    }
}

fn max_text(t: Ty) -> &'static str {
    match t.bits {
        32 => "2147483647",
        _ => "9223372036854775807LL",
    }
}

#[derive(Clone, Debug)]
enum FieldKind {
    Scalar,
    BitField(u8),
    Array(u32),
    Record(usize),
}

#[derive(Clone, Debug)]
struct Field {
    name: String,
    spell: String,
    ty: Ty,
    kind: FieldKind,
}

#[derive(Clone, Debug)]
struct Rec {
    /// `struct s0` or `union u0`.
    spell: String,
    union: bool,
    fields: Vec<Field>,
}

#[derive(Clone, Debug)]
enum Shape {
    Scalar,
    /// Array dimensions.
    Array(Vec<u32>),
    Record(usize),
    /// Pointer to `n` elements of the variable's scalar type (`n` a power of two).
    Ptr(u32),
    /// Pointer to a structure or union.
    RecPtr(usize),
}

#[derive(Clone, Debug)]
struct Var {
    name: String,
    /// The element type's spelling (scalar, array element or pointee).
    spell: String,
    ty: Ty,
    shape: Shape,
    /// Read-only: a `const` object, or a pointer to `const`.
    konst: bool,
}

#[derive(Clone, Debug)]
enum ParamKind {
    Scalar,
    Ptr { n: u32, konst: bool },
    RecPtr { rec: usize, konst: bool },
}

#[derive(Clone, Debug)]
struct Param {
    name: String,
    spell: String,
    ty: Ty,
    kind: ParamKind,
}

#[derive(Clone, Debug)]
struct Func {
    name: String,
    ret: Option<(String, Ty)>,
    params: Vec<Param>,
    /// Generated (as opposed to external).
    defined: bool,
    want_static: bool,
    noinline: bool,
    called: bool,
    body: String,
}

impl Func {
    fn signature(&self) -> String {
        let ret = self.ret.as_ref().map_or("void", |r| r.0.as_str());
        let params = if self.params.is_empty() {
            "void".to_string()
        } else {
            self.params
                .iter()
                .map(|p| match &p.kind {
                    ParamKind::Scalar => format!("{} {}", p.spell, p.name),
                    ParamKind::Ptr { konst, .. } | ParamKind::RecPtr { konst, .. } => {
                        format!("{}{} *{}", if *konst { "const " } else { "" }, p.spell, p.name)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        format!("{ret} {}({params})", self.name)
    }
}

/// A memory-mapped register: an lvalue text and its type.
#[derive(Clone, Debug)]
struct Reg {
    text: String,
    ty: Ty,
}

/// Per-function generation state.
struct Fn {
    scopes: Vec<Vec<Var>>,
    /// Loop counters in scope: name, an exclusive upper bound of their value, type.
    loop_vars: Vec<(String, u32, Ty)>,
    loops: u32,
    breakable: u32,
    continuable: u32,
    /// The label every `goto` of the function jumps to, if it has one.
    label: Option<String>,
    gotos: u32,
    budget: i32,
    /// Branches generated so far (caps the number of paths).
    branches: u32,
    ret: Option<(String, Ty)>,
    /// Index of the function: it may call only functions with a smaller index.
    idx: usize,
}

pub struct Gen {
    rng: Rng,
    cfg: Config,
    recs: Vec<Rec>,
    globals: Vec<Var>,
    /// Volatile objects in RAM: only accessed by dedicated statements.
    vol_globals: Vec<(String, Ty)>,
    regs: Vec<Reg>,
    funcs: Vec<Func>,
    /// `safe_*` wrappers used, with their definitions.
    wrappers: Vec<(String, String)>,
    counter: u32,
    max_depth: u32,
    /// Generate constant array indices only.
    const_idx: bool,
    /// Enumeration constants (all of type `int`).
    enums: Vec<String>,
    /// Number of callbacks in the table `cbtab` (0: none).
    callbacks: u32,
    top: String,
    /// The callbacks and their table, emitted before the functions.
    cb_text: String,
}

const IND: &str = "    ";

impl Gen {
    fn fresh(&mut self, prefix: &str) -> String {
        self.counter += 1;
        format!("{prefix}{}", self.counter)
    }

    fn on(&self, f: &str) -> bool {
        self.cfg.on(f)
    }

    fn spelling(&mut self) -> (String, Ty) {
        loop {
            let (s, t) = *self.rng.pick(SPELLINGS);
            if t.bits == 64 && !self.on("i64") {
                continue;
            }
            return (s.to_string(), t);
        }
    }

    /// A non-`_Bool` spelling.
    fn int_spelling(&mut self) -> (String, Ty) {
        loop {
            let (s, t) = self.spelling();
            if !t.boolean {
                return (s, t);
            }
        }
    }

    // ---------------------------------------------------------------- constants

    fn value(&mut self) -> u64 {
        let w = *self.rng.pick(&[8u32, 16, 32, 32, 64]);
        let w = if w == 64 && !self.on("i64") { 32 } else { w };
        let mask = if w == 64 { u64::MAX } else { (1u64 << w) - 1 };
        match self.rng.below(10) {
            0 => 0,
            1 => 1,
            2 => mask,
            3 => mask >> 1,
            4 => (mask >> 1) + 1,
            5 => 1u64 << self.rng.below(w as u64),
            6 => (1u64 << self.rng.below(w as u64)).wrapping_sub(1),
            7 => self.rng.below(256),
            _ => self.rng.next() & mask,
        }
    }

    /// An integer literal: its text and its type (C11 6.4.4.1).
    fn literal(&mut self, x: u64) -> (String, Ty) {
        let hex = self.rng.chance(50);
        let suffix = *self.rng.pick(&["", "", "", "u", "U", "l", "ul", "ll", "LL", "ull"]);
        let uns = suffix.contains(['u', 'U']);
        let long_long = suffix.len() - usize::from(uns) == 2;
        // Candidate types in order; long is 32 bits.
        let cands: Vec<Ty> = match (uns, long_long, hex) {
            (false, false, false) => vec![S32, S64],
            (false, false, true) => vec![S32, U32, S64, U64],
            (true, false, _) => vec![U32, U64],
            (false, true, false) => vec![S64],
            (false, true, true) => vec![S64, U64],
            (true, true, _) => vec![U64],
        };
        let fits = |t: &Ty| {
            let max = if t.signed {
                (1u64 << (t.bits - 1)) - 1
            } else if t.bits == 64 {
                u64::MAX
            } else {
                (1u64 << t.bits) - 1
            };
            x <= max
        };
        match cands.iter().find(|t| fits(t)) {
            Some(t) => {
                let digits = if hex { format!("{x:#x}") } else { format!("{x}") };
                (format!("{digits}{suffix}"), *t)
            }
            // Too large for a signed decimal constant: write it in hexadecimal with `ull`.
            None => (format!("{x:#x}ull"), U64),
        }
    }

    fn rand_literal(&mut self) -> String {
        let x = self.value();
        self.literal(x).0
    }

    fn constant(&mut self) -> (String, Ty) {
        let x = self.value();
        match self.rng.below(10) {
            0 => {
                // A negated literal: unary minus of a signed literal cannot overflow.
                let (s, t) = self.literal(x & 0x7fff_ffff);
                (format!("(-{s})"), promote(t))
            }
            1 => {
                let (s, t) = self.spelling();
                let (l, _) = self.literal(x);
                (format!("(({s}){l})"), t)
            }
            2 => {
                let c = *self.rng.pick(&['a', 'Z', '0', ' ', '~']);
                (format!("'{c}'"), INT)
            }
            3 if !self.enums.is_empty() => (self.rng.pick(&self.enums).clone(), INT),
            _ => self.literal(x),
        }
    }

    // ---------------------------------------------------------------- places

    /// Every variable in scope (locals first).
    fn vars(&self, f: &Fn) -> Vec<Var> {
        let mut v: Vec<Var> = f.scopes.iter().rev().flatten().cloned().collect();
        v.extend(self.globals.iter().cloned());
        v
    }

    /// An index expression in `0..len`.
    fn index(&mut self, f: &Fn, len: u32, d: u32) -> String {
        if len == 1 {
            return "0".into();
        }
        if self.const_idx {
            return format!("{}", self.rng.below(len as u64));
        }
        let lv: Vec<String> = f.loop_vars.iter().filter(|l| l.1 <= len).map(|l| l.0.clone()).collect();
        match self.rng.below(10) {
            0..=2 => format!("{}", self.rng.below(len as u64)),
            3..=4 if !lv.is_empty() => self.rng.pick(&lv).clone(),
            _ => {
                let (e, _) = self.expr(f, d + 2);
                if len.is_power_of_two() {
                    format!("({e}) & {}", len - 1)
                } else {
                    format!("(uint32_t)({e}) % {len}u")
                }
            }
        }
    }

    /// A member access path below a record: text appended to `base` and the scalar type.
    fn member(&mut self, f: &Fn, base: String, rec: usize, d: u32) -> (String, Ty) {
        let fl = self.recs[rec].fields.clone();
        let fd = self.rng.pick(&fl).clone();
        let text = format!("{base}{}", fd.name);
        match fd.kind {
            FieldKind::Scalar => (text, fd.ty),
            FieldKind::BitField(w) => (
                text,
                Ty {
                    bits: w,
                    signed: fd.ty.signed,
                    boolean: fd.ty.boolean,
                },
            ),
            FieldKind::Array(n) => {
                let i = self.index(f, n, d);
                (format!("{text}[{i}]"), fd.ty)
            }
            FieldKind::Record(r) => self.member(f, format!("{text}."), r, d),
        }
    }

    /// The text of a scalar lvalue designated through `v`.
    fn access(&mut self, f: &Fn, v: &Var, d: u32) -> (String, Ty) {
        match &v.shape {
            Shape::Scalar => (v.name.clone(), v.ty),
            Shape::Array(dims) => {
                let mut s = v.name.clone();
                for &n in dims {
                    let i = self.index(f, n, d);
                    write!(s, "[{i}]").unwrap();
                }
                (s, v.ty)
            }
            Shape::Record(r) => self.member(f, format!("{}.", v.name), *r, d),
            Shape::Ptr(n) => {
                if *n == 1 || self.rng.chance(30) {
                    (format!("(*{})", v.name), v.ty)
                } else {
                    let i = self.index(f, *n, d);
                    (format!("{}[{i}]", v.name), v.ty)
                }
            }
            Shape::RecPtr(r) => self.member(f, format!("{}->", v.name), *r, d),
        }
    }

    fn place(&mut self, f: &Fn, write: bool, d: u32) -> Option<(String, Ty)> {
        let vs: Vec<Var> = self.vars(f).into_iter().filter(|v| !write || !v.konst).collect();
        if vs.is_empty() {
            return None;
        }
        // Prefer locals and parameters, which come first.
        let n = vs.len() as u64;
        let i = if self.rng.chance(50) {
            self.rng.below(n.min(6))
        } else {
            self.rng.below(n)
        };
        let v = vs[i as usize].clone();
        Some(self.access(f, &v, d))
    }

    // ---------------------------------------------------------------- expressions

    fn leaf(&mut self, f: &Fn, d: u32) -> (String, Ty) {
        match self.rng.below(100) {
            0..=59 => {
                if let Some(p) = self.place(f, false, d) {
                    return p;
                }
                self.constant()
            }
            60..=69 if !f.loop_vars.is_empty() => {
                let l = self.rng.pick(&f.loop_vars).clone();
                (l.0, l.2)
            }
            _ => self.constant(),
        }
    }

    fn wrapper(&mut self, op: &str, t: Ty) -> String {
        let sfx = if t.signed { "s" } else { "u" };
        let name = format!("safe_{op}_{sfx}{}", t.bits);
        if self.wrappers.iter().any(|(n, _)| *n == name) {
            return name;
        }
        let tn = canon(t);
        let un = canon(unsigned(t));
        let (min, max) = (min_text(t), max_text(t));
        let body = match (op, t.signed) {
            ("add", true) => {
                format!("return ((b > 0 && a > {max} - b) || (b < 0 && a < {min} - b)) ? a : a + b;")
            }
            ("sub", true) => {
                format!("return ((b < 0 && a > {max} + b) || (b > 0 && a < {min} + b)) ? a : a - b;")
            }
            ("mul", true) if t.bits == 32 => "int64_t p = (int64_t)a * b;\n    \
                 return (p > 2147483647 || p < (-2147483647 - 1)) ? a : (int32_t)p;"
                .to_string(),
            ("mul", true) => {
                format!("return ({tn})(({un})a * ({un})b);")
            }
            ("div", true) => format!("return (b == 0 || (a == {min} && b == -1)) ? a : a / b;"),
            ("mod", true) => format!("return (b == 0 || (a == {min} && b == -1)) ? a : a % b;"),
            ("div", false) => "return b == 0 ? a : a / b;".to_string(),
            ("mod", false) => "return b == 0 ? a : a % b;".to_string(),
            _ => unreachable!("wrapper {op} {t:?}"),
        };
        let attr = if self.rng.chance(20) {
            "__attribute__((noinline)) "
        } else {
            ""
        };
        let def = format!("static {attr}{tn} {name}({tn} a, {tn} b) {{\n    {body}\n}}\n");
        self.wrappers.push((name.clone(), def));
        name
    }

    /// Can `a op b` (op one of + - *) overflow `int` after promotion?  Only for operands that
    /// were promoted from narrow types, where the answer is known statically.
    fn narrow_safe(op: char, ta: Ty, tb: Ty) -> bool {
        if ta.bits >= 32 || tb.bits >= 32 {
            return false;
        }
        match op {
            '*' => ta.bits as u32 + tb.bits as u32 <= 30,
            _ => ta.bits.max(tb.bits) <= 30,
        }
    }

    fn arith_op(&mut self, f: &Fn, d: u32, op: char) -> (String, Ty) {
        let (a, ta) = self.expr(f, d + 1);
        let (b, tb) = self.expr(f, d + 1);
        let r = arith(ta, tb);
        if !r.signed || Self::narrow_safe(op, ta, tb) {
            return (format!("({a} {op} {b})"), r);
        }
        if self.rng.chance(50) {
            let (tn, un) = (canon(r), canon(unsigned(r)));
            (format!("(({tn})(({un})({a}) {op} ({un})({b})))"), r)
        } else {
            let w = self.wrapper(
                match op {
                    '+' => "add",
                    '-' => "sub",
                    _ => "mul",
                },
                r,
            );
            (format!("{w}({a}, {b})"), r)
        }
    }

    fn div_op(&mut self, f: &Fn, d: u32) -> (String, Ty) {
        let op = if self.rng.chance(50) { '/' } else { '%' };
        let (a, ta) = self.expr(f, d + 1);
        if self.rng.chance(50) {
            // A constant divisor other than 0 and -1.
            let c = *self
                .rng
                .pick(&[2u64, 3, 5, 7, 10, 16, 100, 255, 256, 1000, 60, 1 << 20, 0x7fff_ffff]);
            let (lit, tc) = self.literal(c);
            let neg = self.rng.chance(20) && tc.signed;
            let lit = if neg { format!("(-{lit})") } else { lit };
            let r = arith(ta, tc);
            return (format!("({a} {op} {lit})"), r);
        }
        let (b, tb) = self.expr(f, d + 1);
        let r = arith(ta, tb);
        let name = if op == '/' { "div" } else { "mod" };
        if self.rng.chance(50) {
            let w = self.wrapper(name, r);
            return (format!("{w}({a}, {b})"), r);
        }
        let tn = canon(r);
        let guard = if r.signed {
            let min = min_text(r);
            format!("(({tn})({b}) == 0 || (({tn})({a}) == {min} && ({tn})({b}) == -1))")
        } else {
            format!("(({tn})({b}) == 0)")
        };
        (format!("({guard} ? ({tn})({a}) : (({tn})({a}) {op} ({tn})({b})))"), r)
    }

    fn shift_op(&mut self, f: &Fn, d: u32) -> (String, Ty) {
        let (a, ta) = self.expr(f, d + 1);
        let pa = promote(ta);
        let w = pa.bits as u64;
        let count = if self.rng.chance(50) {
            format!("{}", self.rng.below(w))
        } else {
            let (b, _) = self.expr(f, d + 2);
            format!("(({b}) & {})", w - 1)
        };
        if self.rng.chance(50) {
            // Right shifts of signed values are implementation-defined (arithmetic), not undefined.
            return (format!("({a} >> {count})"), pa);
        }
        if pa.signed {
            if self.rng.chance(30) {
                // A small non-negative left operand shifted by a small constant count.
                let c = self.rng.below(w - 9);
                let r = arith(pa, INT);
                return (format!("((({a}) & 0xff) << {c})"), r);
            }
            let u = unsigned(pa);
            return (format!("(({})({a}) << {count})", canon(u)), u);
        }
        (format!("({a} << {count})"), pa)
    }

    fn expr(&mut self, f: &Fn, d: u32) -> (String, Ty) {
        if d >= self.max_depth || self.rng.chance(20 + 15 * d as u64) {
            return self.leaf(f, d);
        }
        match self.rng.below(100) {
            0..=9 => self.arith_op(f, d, '+'),
            10..=16 => self.arith_op(f, d, '-'),
            17..=22 if self.on("mul") => self.arith_op(f, d, '*'),
            23..=34 => {
                let op = *self.rng.pick(&['&', '|', '^']);
                let (a, ta) = self.expr(f, d + 1);
                let (b, tb) = self.expr(f, d + 1);
                (format!("({a} {op} {b})"), arith(ta, tb))
            }
            35..=44 if self.on("shift") => self.shift_op(f, d),
            45..=56 => {
                let op = *self.rng.pick(&["<", "<=", ">", ">=", "==", "!="]);
                let (a, _) = self.expr(f, d + 1);
                let (b, _) = self.expr(f, d + 1);
                (format!("({a} {op} {b})"), INT)
            }
            57..=61 => {
                let op = *self.rng.pick(&["&&", "||"]);
                let (a, _) = self.expr(f, d + 1);
                let (b, _) = self.expr(f, d + 1);
                (format!("({a} {op} {b})"), INT)
            }
            62..=67 if self.on("ternary") => {
                let (c, _) = self.expr(f, d + 1);
                let (a, ta) = self.expr(f, d + 1);
                let (b, tb) = self.expr(f, d + 1);
                (format!("({c} ? {a} : {b})"), arith(ta, tb))
            }
            68..=73 if self.on("div") => self.div_op(f, d),
            74..=85 => {
                let (s, t) = self.spelling();
                let (a, _) = self.expr(f, d + 1);
                (format!("(({s}){a})"), t)
            }
            _ => {
                let (a, ta) = self.expr(f, d + 1);
                let pa = promote(ta);
                match self.rng.below(4) {
                    0 => (format!("(~{a})"), pa),
                    1 => (format!("(!{a})"), INT),
                    2 if !pa.signed || ta.bits < 32 => (format!("(-{a})"), pa),
                    2 => {
                        let (tn, un) = (canon(pa), canon(unsigned(pa)));
                        (format!("(({tn})(0 - ({un}){a}))"), pa)
                    }
                    _ => (format!("(+{a})"), pa),
                }
            }
        }
    }

    // ---------------------------------------------------------------- types and globals

    fn make_record(&mut self, union: bool) -> usize {
        let id = self.recs.len();
        let spell = if union {
            format!("union u{id}")
        } else {
            format!("struct s{id}")
        };
        let mut fields = Vec::new();
        if union {
            fields.push(Field {
                name: "w".into(),
                spell: "uint32_t".into(),
                ty: U32,
                kind: FieldKind::Scalar,
            });
            fields.push(Field {
                name: "h".into(),
                spell: "uint16_t".into(),
                ty: U16,
                kind: FieldKind::Array(2),
            });
            fields.push(Field {
                name: "b".into(),
                spell: "uint8_t".into(),
                ty: U8,
                kind: FieldKind::Array(4),
            });
            fields.push(Field {
                name: "i".into(),
                spell: "int32_t".into(),
                ty: S32,
                kind: FieldKind::Scalar,
            });
            if self.rng.chance(50) {
                fields.push(Field {
                    name: "sb".into(),
                    spell: "int8_t".into(),
                    ty: S8,
                    kind: FieldKind::Scalar,
                });
            }
            if self.on("i64") && self.rng.chance(30) {
                fields.push(Field {
                    name: "d".into(),
                    spell: "uint64_t".into(),
                    ty: U64,
                    kind: FieldKind::Scalar,
                });
            }
        } else {
            let n = self.rng.range(2, 6);
            for k in 0..n {
                let name = format!("f{k}");
                let r = self.rng.below(10);
                if r < 3 && self.on("bitfield") {
                    let signed = self.rng.chance(40);
                    let w = self.rng.range(1, 31) as u8;
                    let spell = if signed { "signed int" } else { "unsigned int" };
                    fields.push(Field {
                        name,
                        spell: spell.into(),
                        ty: ty(32, signed),
                        kind: FieldKind::BitField(w),
                    });
                } else if r == 3 {
                    let (spell, t) = self.int_spelling();
                    let n = *self.rng.pick(&[2u32, 3, 4]);
                    fields.push(Field {
                        name,
                        spell,
                        ty: t,
                        kind: FieldKind::Array(n),
                    });
                } else if r == 4 && self.recs.iter().any(|r| !r.union) {
                    let ids: Vec<usize> = (0..id).filter(|&i| !self.recs[i].union).collect();
                    let inner = *self.rng.pick(&ids);
                    let spell = self.recs[inner].spell.clone();
                    fields.push(Field {
                        name,
                        spell,
                        ty: U32,
                        kind: FieldKind::Record(inner),
                    });
                } else {
                    let (spell, t) = self.spelling();
                    fields.push(Field {
                        name,
                        spell,
                        ty: t,
                        kind: FieldKind::Scalar,
                    });
                }
            }
            if fields.is_empty() {
                fields.push(Field {
                    name: "f".into(),
                    spell: "int".into(),
                    ty: S32,
                    kind: FieldKind::Scalar,
                });
            }
        }
        let mut def = format!("{spell} {{\n");
        for fd in &fields {
            match fd.kind {
                FieldKind::Scalar | FieldKind::Record(_) => writeln!(def, "{IND}{} {};", fd.spell, fd.name),
                FieldKind::BitField(w) => writeln!(def, "{IND}{} {} : {w};", fd.spell, fd.name),
                FieldKind::Array(n) => writeln!(def, "{IND}{} {}[{n}];", fd.spell, fd.name),
            }
            .unwrap();
        }
        def.push_str("};\n");
        self.top.push_str(&def);
        self.recs.push(Rec { spell, union, fields });
        id
    }

    /// A constant initialiser for an object of record type.
    fn rec_init(&mut self, rec: usize) -> String {
        let r = self.recs[rec].clone();
        if r.union {
            // Initialise the widest member: in an automatic union the bytes outside the member
            // named by the initialiser would have unspecified values.
            // Every member but `sb` (1 byte) and `d` (8 bytes, the widest when present) has 4.
            let wide: Vec<&Field> = match r.fields.iter().find(|f| f.name == "d") {
                Some(d) => vec![d],
                None => r.fields.iter().filter(|f| f.name != "sb").collect(),
            };
            let fd = wide[self.rng.below(wide.len() as u64) as usize];
            let v = match fd.kind {
                FieldKind::Array(n) => self.array_init(n),
                _ => self.rand_literal(),
            };
            return format!("{{ .{} = {v} }}", fd.name);
        }
        let designated = self.rng.chance(30);
        let mut parts = Vec::new();
        for fd in &r.fields {
            // Positional initialisers cannot skip a member.
            if designated && self.rng.chance(15) {
                continue;
            }
            let v = match fd.kind {
                FieldKind::Scalar | FieldKind::BitField(_) => self.rand_literal(),
                FieldKind::Array(n) => self.array_init(n),
                FieldKind::Record(inner) => self.rec_init(inner),
            };
            if designated {
                parts.push(format!(".{} = {v}", fd.name));
            } else {
                parts.push(v);
            }
        }
        if parts.is_empty() {
            "{0}".into()
        } else {
            format!("{{ {} }}", parts.join(", "))
        }
    }

    fn array_init(&mut self, n: u32) -> String {
        let k = self.rng.range(1, n as u64);
        let vals: Vec<String> = (0..k).map(|_| self.rand_literal()).collect();
        format!("{{ {} }}", vals.join(", "))
    }

    fn make_globals(&mut self) {
        let n = self.rng.range(4, 10);
        for _ in 0..n {
            let name = self.fresh("g");
            let stat = if self.rng.chance(40) { "static " } else { "" };
            let r = self.rng.below(10);
            if r < 2 && self.on("struct") && self.recs.iter().any(|r| !r.union) {
                let ids: Vec<usize> = (0..self.recs.len()).filter(|&i| !self.recs[i].union).collect();
                let rec = *self.rng.pick(&ids);
                let init = if self.rng.chance(70) {
                    format!(" = {}", self.rec_init(rec))
                } else {
                    String::new()
                };
                writeln!(self.top, "{stat}{} {name}{init};", self.recs[rec].spell).unwrap();
                self.globals.push(Var {
                    name,
                    spell: self.recs[rec].spell.clone(),
                    ty: U32,
                    shape: Shape::Record(rec),
                    konst: false,
                });
            } else if r == 2 && self.on("union") && self.recs.iter().any(|r| r.union) {
                let ids: Vec<usize> = (0..self.recs.len()).filter(|&i| self.recs[i].union).collect();
                let rec = *self.rng.pick(&ids);
                let init = self.rec_init(rec);
                writeln!(self.top, "{stat}{} {name} = {init};", self.recs[rec].spell).unwrap();
                self.globals.push(Var {
                    name,
                    spell: self.recs[rec].spell.clone(),
                    ty: U32,
                    shape: Shape::Record(rec),
                    konst: false,
                });
            } else if r < 6 {
                let (spell, t) = self.int_spelling();
                let konst = self.rng.chance(30);
                let n = *self.rng.pick(&[2u32, 4, 4, 8, 8, 16, 3, 5, 10]);
                let mut dims = vec![n];
                if self.rng.chance(15) {
                    dims.push(*self.rng.pick(&[2u32, 4, 3]));
                }
                let init = if dims.len() == 2 {
                    let rows: Vec<String> = (0..dims[0]).map(|_| self.array_init(dims[1])).collect();
                    format!(" = {{ {} }}", rows.join(", "))
                } else if konst || self.rng.chance(70) {
                    format!(" = {}", self.array_init(n))
                } else {
                    String::new()
                };
                let cq = if konst { "const " } else { "" };
                let dtext: String = dims.iter().map(|d| format!("[{d}]")).collect();
                let stat = if konst && self.rng.chance(70) { "static " } else { stat };
                writeln!(self.top, "{stat}{cq}{spell} {name}{dtext}{init};").unwrap();
                self.globals.push(Var {
                    name,
                    spell,
                    ty: t,
                    shape: Shape::Array(dims),
                    konst,
                });
            } else if r == 6 && self.on("volatile") {
                // At most 32 bits: a wider volatile access is not one access on this target, and
                // cverif does not model how it is split (README, "Current limits").
                let (spell, t) = loop {
                    let s = self.int_spelling();
                    if s.1.bits <= 32 {
                        break s;
                    }
                };
                writeln!(self.top, "{stat}volatile {spell} {name};").unwrap();
                self.vol_globals.push((name, t));
            } else if r == 8 && self.rng.chance(40) {
                // A character array initialised from a string literal (plain `char` is unsigned).
                let words = ["ok", "uart", "error", "Hello, world", "fw-1.2.3", "\\t\\x7f\\n"];
                let text = *self.rng.pick(&words);
                let len = text.replace("\\x7f", "#").replace('\\', "").len() as u32 + 1;
                let konst = self.rng.chance(70);
                let cq = if konst { "static const " } else { "" };
                writeln!(self.top, "{cq}char {name}[] = \"{text}\";").unwrap();
                self.globals.push(Var {
                    name,
                    spell: "char".into(),
                    ty: U8,
                    shape: Shape::Array(vec![len]),
                    konst,
                });
            } else if r == 7 && self.rng.chance(50) {
                let (spell, t) = self.spelling();
                writeln!(self.top, "extern {spell} {name};").unwrap();
                self.globals.push(Var {
                    name,
                    spell,
                    ty: t,
                    shape: Shape::Scalar,
                    konst: false,
                });
            } else {
                let (spell, t) = self.spelling();
                let konst = self.rng.chance(15);
                let init = if konst || self.rng.chance(70) {
                    format!(" = {}", self.constant().0)
                } else {
                    String::new()
                };
                let cq = if konst { "const " } else { "" };
                writeln!(self.top, "{stat}{cq}{spell} {name}{init};").unwrap();
                self.globals.push(Var {
                    name,
                    spell,
                    ty: t,
                    shape: Shape::Scalar,
                    konst,
                });
            }
        }
        // Constant pointers into arrays.
        if self.on("ptr") && self.rng.chance(50) {
            let arrs: Vec<Var> = self
                .globals
                .iter()
                .filter(|v| matches!(&v.shape, Shape::Array(d) if d.len() == 1))
                .cloned()
                .collect();
            if !arrs.is_empty() {
                let a = self.rng.pick(&arrs).clone();
                let Shape::Array(d) = &a.shape else { unreachable!() };
                let k = self.rng.below(d[0] as u64) as u32;
                let n = prev_pow2(d[0] - k);
                let name = self.fresh("gp");
                let cq = if a.konst { "const " } else { "" };
                writeln!(self.top, "static {cq}{} *const {name} = &{}[{k}];", a.spell, a.name).unwrap();
                self.globals.push(Var {
                    name,
                    spell: a.spell,
                    ty: a.ty,
                    shape: Shape::Ptr(n),
                    konst: a.konst,
                });
            }
        }
    }

    fn make_regs(&mut self) {
        if !self.on("mmio") {
            return;
        }
        let base = 0x4000_0000u32 + (self.rng.below(0x1000) as u32) * 0x1000;
        writeln!(self.top, "#define MMIO32(a) (*(volatile uint32_t *)(a))").unwrap();
        writeln!(self.top, "#define MMIO16(a) (*(volatile uint16_t *)(a))").unwrap();
        writeln!(self.top, "#define MMIO8(a) (*(volatile uint8_t *)(a))").unwrap();
        for k in 0..self.rng.range(1, 3) {
            let (m, t) = *self
                .rng
                .pick(&[("MMIO32", U32), ("MMIO32", U32), ("MMIO16", U16), ("MMIO8", U8)]);
            let addr = base + 0x100 * k as u32 + (t.bits as u32 / 8) * self.rng.below(8) as u32;
            self.regs.push(Reg {
                text: format!("{m}({addr:#x}u)"),
                ty: t,
            });
        }
        if self.rng.chance(60) {
            self.top.push_str(
                "typedef struct {\n    volatile uint32_t CR;\n    volatile uint32_t SR;\n    volatile uint16_t DR;\n    \
                 volatile uint8_t FLAGS;\n    volatile uint8_t PAD;\n    volatile uint32_t BRR;\n} periph_t;\n",
            );
            let addr = 0x4001_0000u32 + (self.rng.below(0x100) as u32) * 0x400;
            writeln!(self.top, "#define PERIPH ((periph_t *){addr:#x}u)").unwrap();
            for (f, t) in [("CR", U32), ("SR", U32), ("DR", U16), ("FLAGS", U8), ("BRR", U32)] {
                self.regs.push(Reg {
                    text: format!("PERIPH->{f}"),
                    ty: t,
                });
            }
        }
        if self.rng.chance(30) {
            // A system control space register.
            self.regs.push(Reg {
                text: "MMIO32(0xe000e100u)".into(),
                ty: U32,
            });
        }
    }

    fn make_enum(&mut self) {
        let mut items = Vec::new();
        for _ in 0..self.rng.range(1, 4) {
            let name = self.fresh("E");
            if self.rng.chance(50) {
                let v = self.rng.below(2000) as i64 - 1000;
                items.push(format!("{name} = {v}"));
            } else {
                items.push(name.clone());
            }
            self.enums.push(name);
        }
        writeln!(self.top, "enum {{ {} }};", items.join(", ")).unwrap();
    }

    /// Functions called through a table of pointers: `int32_t cbN(int32_t)`.
    fn make_callbacks(&mut self) {
        let n = self.rng.range(2, 3) as u32;
        let mut names = Vec::new();
        for _ in 0..n {
            let name = self.fresh("cb");
            let mut f = Fn {
                scopes: vec![vec![Var {
                    name: "x".into(),
                    spell: "int32_t".into(),
                    ty: S32,
                    shape: Shape::Scalar,
                    konst: false,
                }]],
                loop_vars: Vec::new(),
                loops: 2,
                breakable: 0,
                continuable: 0,
                label: None,
                gotos: 0,
                budget: 1,
                branches: 8,
                ret: Some(("int32_t".into(), S32)),
                idx: 0,
            };
            let mut body = String::new();
            if self.rng.chance(50) {
                self.stmt(&mut f, 1, &mut body);
            }
            let (e, _) = self.expr(&f, 0);
            writeln!(
                self.cb_text,
                "static int32_t {name}(int32_t x) {{\n{body}    return {e};\n}}"
            )
            .unwrap();
            names.push(name);
        }
        writeln!(
            self.cb_text,
            "static int32_t (*const cbtab[{n}])(int32_t) = {{ {} }};\n",
            names.join(", ")
        )
        .unwrap();
        self.callbacks = n;
    }

    fn make_externs(&mut self) {
        if !self.on("extcalls") {
            return;
        }
        for _ in 0..self.rng.range(1, 3) {
            let name = self.fresh("ext_");
            let ret = if self.rng.chance(70) {
                Some(self.int_spelling())
            } else {
                None
            };
            let mut params = Vec::new();
            for k in 0..self.rng.below(4) {
                let (spell, t) = self.spelling();
                params.push(Param {
                    name: format!("a{k}"),
                    spell,
                    ty: t,
                    kind: ParamKind::Scalar,
                });
            }
            self.funcs.push(Func {
                name,
                ret,
                params,
                defined: false,
                want_static: false,
                noinline: false,
                called: false,
                body: String::new(),
            });
        }
        if self.on("ptr") && self.rng.chance(50) {
            // Receives the address of an object: the object escapes.
            let (spell, t) = self.int_spelling();
            let name = self.fresh("ext_ptr");
            self.funcs.push(Func {
                name,
                ret: None,
                params: vec![Param {
                    name: "p".into(),
                    spell,
                    ty: t,
                    kind: ParamKind::Ptr { n: 1, konst: false },
                }],
                defined: false,
                want_static: false,
                noinline: false,
                called: false,
                body: String::new(),
            });
        }
    }

    // ---------------------------------------------------------------- statements

    fn line(out: &mut String, ind: usize, s: &str) {
        for _ in 0..ind {
            out.push_str(IND);
        }
        out.push_str(s);
        out.push('\n');
    }

    fn block(&mut self, f: &mut Fn, ind: usize, n: u32, out: &mut String) {
        f.scopes.push(Vec::new());
        // Locals of a nested block are declared at its start.
        if self.rng.chance(30) {
            let (spell, t) = self.int_spelling();
            let name = self.fresh("v");
            let (e, _) = self.expr(f, 1);
            Self::line(out, ind, &format!("{spell} {name} = {e};"));
            f.scopes.last_mut().unwrap().push(Var {
                name,
                spell,
                ty: t,
                shape: Shape::Scalar,
                konst: false,
            });
        }
        for _ in 0..n {
            if f.budget <= 0 {
                break;
            }
            self.stmt(f, ind, out);
        }
        f.scopes.pop();
    }

    fn cond(&mut self, f: &Fn) -> String {
        let (e, _) = self.expr(f, 1);
        e
    }

    /// A call to one of the functions `pick` accepts, with arguments, or `None`.
    fn call(&mut self, f: &Fn, external: bool) -> Option<(String, Option<Ty>)> {
        let cands: Vec<usize> = (0..self.funcs.len())
            .filter(|&i| {
                let g = &self.funcs[i];
                if external { !g.defined } else { g.defined && i < f.idx }
            })
            .collect();
        if cands.is_empty() {
            return None;
        }
        let i = *self.rng.pick(&cands);
        let g = self.funcs[i].clone();
        let mut args = Vec::new();
        for p in &g.params {
            match &p.kind {
                ParamKind::Scalar => args.push(self.expr(f, 1).0),
                ParamKind::Ptr { n, konst } => args.push(self.pointer_arg(f, &p.spell, *n, *konst)?),
                ParamKind::RecPtr { rec, konst } => {
                    let objs: Vec<Var> = self
                        .vars(f)
                        .into_iter()
                        .filter(|v| {
                            (*konst || !v.konst) && matches!(v.shape, Shape::Record(r) | Shape::RecPtr(r) if r == *rec)
                        })
                        .collect();
                    if objs.is_empty() {
                        return None;
                    }
                    let v = self.rng.pick(&objs).clone();
                    args.push(match v.shape {
                        Shape::RecPtr(_) => v.name,
                        _ => format!("&{}", v.name),
                    });
                }
            }
        }
        self.funcs[i].called = true;
        Some((format!("{}({})", g.name, args.join(", ")), g.ret.map(|r| r.1)))
    }

    /// An argument for a `T *` parameter used for `n` elements.
    fn pointer_arg(&mut self, f: &Fn, spell: &str, n: u32, konst: bool) -> Option<String> {
        let mut cands = Vec::new();
        for v in self.vars(f) {
            if v.spell != spell || (v.konst && !konst) {
                continue;
            }
            match &v.shape {
                Shape::Scalar if n == 1 => cands.push(format!("&{}", v.name)),
                Shape::Array(d) if d.len() == 1 && d[0] >= n => {
                    let k = self.rng.below((d[0] - n + 1) as u64);
                    cands.push(if k == 0 && self.rng.chance(50) {
                        v.name.clone()
                    } else {
                        format!("&{}[{k}]", v.name)
                    });
                }
                Shape::Ptr(m) if *m >= n => cands.push(v.name.clone()),
                _ => {}
            }
        }
        if cands.is_empty() {
            None
        } else {
            Some(self.rng.pick(&cands).clone())
        }
    }

    /// `place = call;` or `call;`.  The place uses constant indices only: an index read from
    /// memory the callee may change would be evaluated before or after the call, unspecified.
    fn assign(&mut self, f: &Fn, ind: usize, out: &mut String, rhs: (String, Option<Ty>)) {
        if rhs.1.is_some() && self.rng.chance(85) {
            self.const_idx = true;
            let p = self.place(f, true, 1);
            self.const_idx = false;
            if let Some((p, _)) = p {
                Self::line(out, ind, &format!("{p} = {};", rhs.0));
                return;
            }
        }
        Self::line(out, ind, &format!("{};", rhs.0));
    }

    fn stmt(&mut self, f: &mut Fn, ind: usize, out: &mut String) {
        f.budget -= 1;
        let deep = ind > 4;
        let branchy = f.branches < 8 && !deep;
        let r = self.rng.below(100);
        match r {
            // assignment
            0..=21 => {
                if let Some((p, _)) = self.place(f, true, 1) {
                    let (e, _) = self.expr(f, 0);
                    Self::line(out, ind, &format!("{p} = {e};"));
                }
            }
            // compound assignment
            22..=29 => {
                let Some((p, tp)) = self.place(f, true, 1) else { return };
                let (e, te) = self.expr(f, 1);
                let pp = promote(tp);
                let k = self.rng.below(6);
                let s = match k {
                    0 => format!("{p} {}= {e};", self.rng.pick(&['&', '|', '^'])),
                    1 | 2 => {
                        let op = *self.rng.pick(&['+', '-', '*']);
                        if (op == '*' && !self.on("mul")) || !(!arith(tp, te).signed || Self::narrow_safe(op, tp, te)) {
                            format!("{p} ^= {e};")
                        } else {
                            format!("{p} {op}= {e};")
                        }
                    }
                    3 if self.on("shift") => {
                        let w = pp.bits - 1;
                        if pp.signed {
                            format!("{p} >>= ({e}) & {w};")
                        } else {
                            format!("{p} {}= ({e}) & {w};", self.rng.pick(&["<<", ">>"]))
                        }
                    }
                    4 if self.on("div") => {
                        let c = *self.rng.pick(&[2, 3, 7, 10, 100]);
                        format!("{p} {}= {c};", self.rng.pick(&['/', '%']))
                    }
                    _ => {
                        // A 31-bit unsigned bit-field promotes to `int` and may hold INT_MAX.
                        if !tp.boolean && (!pp.signed || tp.bits <= 30) {
                            let op = *self.rng.pick(&["++", "--"]);
                            if self.rng.chance(50) {
                                format!("{p}{op};")
                            } else {
                                format!("{op}{p};")
                            }
                        } else {
                            format!("{p} |= {e};")
                        }
                    }
                };
                Self::line(out, ind, &s);
            }
            // if / else
            30..=41 if branchy => {
                f.branches += 1;
                let c = self.cond(f);
                Self::line(out, ind, &format!("if ({c}) {{"));
                let n = self.rng.range(1, 3) as u32;
                self.block(f, ind + 1, n, out);
                if self.rng.chance(40) {
                    Self::line(out, ind, "} else {");
                    let n = self.rng.range(1, 2) as u32;
                    self.block(f, ind + 1, n, out);
                }
                Self::line(out, ind, "}");
            }
            // bounded loops
            42..=49 if self.on("loops") && f.loops < 2 && !deep => self.loop_stmt(f, ind, out),
            // switch
            50..=54 if self.on("switch") && branchy => self.switch_stmt(f, ind, out),
            // calls
            55..=62 if self.on("calls") => {
                if self.callbacks > 0 && self.rng.chance(25) {
                    let i = self.index(f, self.callbacks, 1);
                    let (a, _) = self.expr(f, 1);
                    self.assign(f, ind, out, (format!("cbtab[{i}]({a})"), Some(S32)));
                } else if let Some(c) = self.call(f, false) {
                    self.assign(f, ind, out, c);
                }
            }
            63..=67 if self.on("extcalls") => {
                if let Some(c) = self.call(f, true) {
                    self.assign(f, ind, out, c);
                }
            }
            // peripheral registers
            68..=75 if !self.regs.is_empty() => self.mmio_stmt(f, ind, out),
            76..=78 if !self.vol_globals.is_empty() => {
                let (v, t) = self.rng.pick(&self.vol_globals.clone()).clone();
                if self.rng.chance(50) {
                    if let Some((p, _)) = self.place(f, true, 1) {
                        Self::line(out, ind, &format!("{p} = {v};"));
                    }
                } else {
                    let (e, _) = self.expr(f, 1);
                    let op = if !promote(t).signed && self.rng.chance(30) {
                        "+="
                    } else {
                        "="
                    };
                    Self::line(out, ind, &format!("{v} {op} {e};"));
                }
            }
            // goto to the function's exit label
            79..=81 if f.label.is_some() && branchy => {
                f.branches += 1;
                f.gotos += 1;
                let c = self.cond(f);
                Self::line(out, ind, &format!("if ({c})"));
                Self::line(out, ind + 1, &format!("goto {};", f.label.clone().unwrap()));
            }
            // early return
            82..=84 if branchy => {
                f.branches += 1;
                let c = self.cond(f);
                Self::line(out, ind, &format!("if ({c})"));
                let r = match &f.ret {
                    Some(_) => format!("return {};", self.expr(f, 1).0),
                    None => "return;".into(),
                };
                Self::line(out, ind + 1, &r);
            }
            // break / continue
            85..=87 if f.breakable > 0 && branchy => {
                f.branches += 1;
                let c = self.cond(f);
                let k = if f.continuable > 0 && self.rng.chance(40) {
                    "continue"
                } else {
                    "break"
                };
                Self::line(out, ind, &format!("if ({c})"));
                Self::line(out, ind + 1, &format!("{k};"));
            }
            // a block with a pointer, a byte view or a structure copy
            88..=93 if self.on("ptr") => self.pointer_block(f, ind, out),
            94..=96 if self.on("struct") => {
                let recs: Vec<Var> = self
                    .vars(f)
                    .into_iter()
                    .filter(|v| matches!(v.shape, Shape::Record(_)))
                    .collect();
                if recs.is_empty() {
                    return;
                }
                let a = self.rng.pick(&recs).clone();
                let Shape::Record(ra) = a.shape else { unreachable!() };
                let same: Vec<Var> = recs
                    .iter()
                    .filter(|v| matches!(v.shape, Shape::Record(r) if r == ra))
                    .cloned()
                    .collect();
                let b = self.rng.pick(&same).clone();
                if a.name != b.name && !a.konst {
                    Self::line(out, ind, &format!("{} = {};", a.name, b.name));
                } else {
                    let name = self.fresh("ls");
                    Self::line(out, ind, "{");
                    Self::line(out, ind + 1, &format!("{} {name} = {};", a.spell, b.name));
                    f.scopes.push(vec![Var {
                        name,
                        spell: a.spell.clone(),
                        ty: U32,
                        shape: Shape::Record(ra),
                        konst: false,
                    }]);
                    let n = self.rng.range(1, 3) as u32;
                    for _ in 0..n {
                        self.stmt(f, ind + 1, out);
                    }
                    let l = f.scopes.last().unwrap()[0].name.clone();
                    if !a.konst && self.rng.chance(60) {
                        Self::line(out, ind + 1, &format!("{} = {l};", a.name));
                    }
                    f.scopes.pop();
                    Self::line(out, ind, "}");
                }
            }
            _ => {
                if let Some((p, _)) = self.place(f, true, 1) {
                    let (e, _) = self.expr(f, 1);
                    Self::line(out, ind, &format!("{p} = {e};"));
                }
            }
        }
    }

    fn loop_stmt(&mut self, f: &mut Fn, ind: usize, out: &mut String) {
        f.loops += 1;
        f.branches += 2;
        let iv = self.fresh("i");
        let k = if f.loops > 1 || !f.loop_vars.is_empty() {
            self.rng.range(1, 3)
        } else {
            self.rng.range(1, 6)
        } as u32;
        let n = self.rng.range(1, 3) as u32;
        match self.rng.below(5) {
            0 | 1 => {
                Self::line(out, ind, &format!("for (int {iv} = 0; {iv} < {k}; {iv}++) {{"));
                f.loop_vars.push((iv, k, INT));
                f.breakable += 1;
                f.continuable += 1;
                self.block(f, ind + 1, n, out);
                f.breakable -= 1;
                f.continuable -= 1;
                f.loop_vars.pop();
                Self::line(out, ind, "}");
            }
            2 => {
                // A trip count that depends on the input, but is at most 7.
                let (e, _) = self.expr(f, 1);
                Self::line(
                    out,
                    ind,
                    &format!("for (unsigned {iv} = 0; {iv} < (unsigned)(({e}) & 7); {iv}++) {{"),
                );
                f.loop_vars.push((iv.clone(), 8, U32));
                f.breakable += 1;
                f.continuable += 1;
                self.block(f, ind + 1, n.min(2), out);
                f.breakable -= 1;
                f.continuable -= 1;
                f.loop_vars.pop();
                Self::line(out, ind, "}");
            }
            3 => {
                // Down-counting do/while.
                Self::line(out, ind, "{");
                Self::line(out, ind + 1, &format!("uint32_t {iv} = {k}u;"));
                Self::line(out, ind + 1, "do {");
                f.breakable += 1;
                self.block(f, ind + 2, n, out);
                f.breakable -= 1;
                Self::line(out, ind + 1, &format!("}} while (--{iv} != 0u);"));
                Self::line(out, ind, "}");
            }
            _ => {
                // Shift a value out bit by bit: at most 32 iterations.
                let (e, _) = self.expr(f, 1);
                let (cast, mask) = if self.rng.chance(50) {
                    ("uint8_t", "")
                } else {
                    ("uint32_t", " & 0xfu")
                };
                Self::line(out, ind, "{");
                Self::line(out, ind + 1, &format!("{cast} {iv} = ({cast})({e}){mask};"));
                Self::line(out, ind + 1, &format!("while ({iv} != 0u) {{"));
                // `continue` would skip the shift: none in this loop.
                let cont = std::mem::take(&mut f.continuable);
                f.breakable += 1;
                self.block(f, ind + 2, n.min(2), out);
                f.breakable -= 1;
                f.continuable = cont;
                Self::line(out, ind + 2, &format!("{iv} >>= 1;"));
                Self::line(out, ind + 1, "}");
                Self::line(out, ind, "}");
            }
        }
    }

    fn switch_stmt(&mut self, f: &mut Fn, ind: usize, out: &mut String) {
        f.branches += 2;
        let (e, te) = self.expr(f, 1);
        let pe = promote(te);
        let (e, pe) = if pe.bits == 64 {
            (format!("(uint32_t)({e})"), U32)
        } else {
            (e, pe)
        };
        Self::line(out, ind, &format!("switch ({e}) {{"));
        let n = self.rng.range(1, 5);
        let dense = self.rng.chance(50);
        let mut used: Vec<i64> = Vec::new();
        let base = self.rng.below(20) as i64 - if pe.signed { 5 } else { 0 };
        f.breakable += 1;
        for k in 0..n {
            let v = if dense {
                base + k as i64
            } else {
                self.rng.below(300) as i64 - if pe.signed { 100 } else { 0 }
            };
            if used.contains(&v) {
                continue;
            }
            if self.rng.chance(15) && !used.iter().any(|u| *u > v && *u <= v + 3) {
                // GNU case range.
                used.extend(v..=v + 3);
                Self::line(out, ind, &format!("case {v} ... {}:", v + 3));
            } else {
                used.push(v);
                Self::line(out, ind, &format!("case {v}:"));
            }
            Self::line(out, ind, "{");
            let m = self.rng.range(1, 2) as u32;
            self.block(f, ind + 1, m, out);
            Self::line(out, ind, "}");
            if self.rng.chance(75) {
                Self::line(out, ind + 1, "break;");
            }
        }
        if self.rng.chance(60) {
            Self::line(out, ind, "default:");
            Self::line(out, ind, "{");
            self.block(f, ind + 1, 1, out);
            Self::line(out, ind, "}");
            Self::line(out, ind + 1, "break;");
        }
        f.breakable -= 1;
        Self::line(out, ind, "}");
    }

    fn mmio_stmt(&mut self, f: &mut Fn, ind: usize, out: &mut String) {
        let reg = self.rng.pick(&self.regs.clone()).clone();
        match self.rng.below(7) {
            0 | 1 => {
                let (e, _) = self.expr(f, 1);
                Self::line(out, ind, &format!("{} = {e};", reg.text));
            }
            2 | 3 => {
                if let Some((p, _)) = self.place(f, true, 1) {
                    Self::line(out, ind, &format!("{p} = {};", reg.text));
                }
            }
            4 => {
                let (e, _) = self.expr(f, 1);
                let s = match self.rng.below(3) {
                    0 => format!("{} |= {e};", reg.text),
                    1 => format!("{} &= ~({e});", reg.text),
                    _ => format!("{} ^= {e};", reg.text),
                };
                Self::line(out, ind, &s);
            }
            5 if f.branches < 8 => {
                f.branches += 1;
                let bit = self.rng.below(reg.ty.bits as u64);
                Self::line(out, ind, &format!("if (({} & (1u << {bit})) != 0u) {{", reg.text));
                self.block(f, ind + 1, 1, out);
                Self::line(out, ind, "}");
            }
            _ if f.branches < 6 => {
                // Bounded polling.
                f.branches += 2;
                let bit = self.rng.below(reg.ty.bits as u64);
                let n = self.fresh("n");
                let k = self.rng.range(1, 3);
                Self::line(out, ind, "{");
                Self::line(out, ind + 1, &format!("uint32_t {n} = {k}u;"));
                Self::line(
                    out,
                    ind + 1,
                    &format!("while (({} & (1u << {bit})) == 0u && {n} != 0u)", reg.text),
                );
                Self::line(out, ind + 2, &format!("{n}--;"));
                Self::line(out, ind, "}");
            }
            _ => {
                let (e, _) = self.expr(f, 1);
                Self::line(out, ind, &format!("{} = {e};", reg.text));
            }
        }
    }

    fn pointer_block(&mut self, f: &mut Fn, ind: usize, out: &mut String) {
        let vars = self.vars(f);
        let name = self.fresh("p");
        if self.on("bytes") && self.rng.chance(30) {
            // A byte view of a scalar or of an array (character types may access anything).
            let objs: Vec<Var> = vars
                .iter()
                .filter(|v| !v.konst && matches!(&v.shape, Shape::Scalar | Shape::Array(_)) && !v.ty.boolean)
                .cloned()
                .collect();
            if objs.is_empty() {
                return;
            }
            let v = self.rng.pick(&objs).clone();
            let bytes = match &v.shape {
                Shape::Scalar => v.ty.bits as u32 / 8,
                Shape::Array(d) => d.iter().product::<u32>() * v.ty.bits as u32 / 8,
                _ => unreachable!(),
            };
            let bspell = if self.rng.chance(50) {
                "uint8_t"
            } else {
                "unsigned char"
            };
            let addr = if matches!(v.shape, Shape::Array(_)) {
                v.name.clone()
            } else {
                format!("&{}", v.name)
            };
            Self::line(out, ind, "{");
            Self::line(out, ind + 1, &format!("{bspell} *{name} = ({bspell} *){addr};"));
            f.scopes.push(vec![Var {
                name,
                spell: bspell.into(),
                ty: U8,
                shape: Shape::Ptr(prev_pow2(bytes)),
                konst: false,
            }]);
        } else {
            let mut cands: Vec<(String, Var)> = Vec::new();
            for v in &vars {
                match &v.shape {
                    Shape::Scalar if !v.konst || self.rng.chance(50) => cands.push((
                        format!("&{}", v.name),
                        Var {
                            shape: Shape::Ptr(1),
                            ..v.clone()
                        },
                    )),
                    Shape::Array(d) if d.len() == 1 => {
                        let k = self.rng.below(d[0] as u64) as u32;
                        cands.push((
                            format!("&{}[{k}]", v.name),
                            Var {
                                shape: Shape::Ptr(prev_pow2(d[0] - k)),
                                ..v.clone()
                            },
                        ))
                    }
                    Shape::Record(r) => cands.push((
                        format!("&{}", v.name),
                        Var {
                            shape: Shape::RecPtr(*r),
                            ..v.clone()
                        },
                    )),
                    _ => {}
                }
            }
            if cands.is_empty() {
                return;
            }
            let (init, v) = self.rng.pick(&cands).clone();
            let cq = if v.konst { "const " } else { "" };
            Self::line(out, ind, "{");
            Self::line(out, ind + 1, &format!("{cq}{} *{name} = {init};", v.spell));
            f.scopes.push(vec![Var { name, ..v }]);
        }
        let n = self.rng.range(1, 3) as u32;
        for _ in 0..n {
            self.stmt(f, ind + 1, out);
        }
        // Make sure the pointer is used at least once.
        let v = f.scopes.last().unwrap()[0].clone();
        if !v.konst {
            let (p, _) = self.access(f, &v, 1);
            let (e, _) = self.expr(f, 1);
            Self::line(out, ind + 1, &format!("{p} = {e};"));
        }
        if let Some(ext) = self.funcs.iter().position(|g| {
            !g.defined
                && matches!(&g.params[..], [Param { kind: ParamKind::Ptr { .. }, spell, .. }] if *spell == v.spell)
        }) && matches!(v.shape, Shape::Ptr(_))
            && !v.konst
            && self.rng.chance(40)
        {
            self.funcs[ext].called = true;
            Self::line(out, ind + 1, &format!("{}({});", self.funcs[ext].name, v.name));
        }
        f.scopes.pop();
        Self::line(out, ind, "}");
    }

    // ---------------------------------------------------------------- functions

    fn make_function(&mut self, idx: usize) {
        let name = format!("f{idx}");
        let ret = if self.rng.chance(80) {
            Some(self.spelling())
        } else {
            None
        };
        let mut params = Vec::new();
        for k in 0..self.rng.below(5) {
            let pname = format!("a{k}");
            if self.on("ptr") && self.rng.chance(20) {
                // A pointer parameter: to elements of a global array's type, or to a structure.
                let objs: Vec<Var> = self
                    .globals
                    .iter()
                    .filter(|v| {
                        matches!(&v.shape, Shape::Array(d) if d.len() == 1)
                            || matches!(v.shape, Shape::Scalar | Shape::Record(_))
                    })
                    .cloned()
                    .collect();
                if objs.is_empty() {
                    continue;
                }
                let v = self.rng.pick(&objs).clone();
                let konst = v.konst || self.rng.chance(30);
                match v.shape {
                    Shape::Record(r) => params.push(Param {
                        name: pname,
                        spell: v.spell,
                        ty: U32,
                        kind: ParamKind::RecPtr { rec: r, konst },
                    }),
                    Shape::Array(d) => {
                        let n = prev_pow2(self.rng.range(1, d[0] as u64) as u32);
                        params.push(Param {
                            name: pname,
                            spell: v.spell,
                            ty: v.ty,
                            kind: ParamKind::Ptr { n, konst },
                        })
                    }
                    _ => params.push(Param {
                        name: pname,
                        spell: v.spell,
                        ty: v.ty,
                        kind: ParamKind::Ptr { n: 1, konst },
                    }),
                }
            } else {
                let (spell, t) = self.spelling();
                params.push(Param {
                    name: pname,
                    spell,
                    ty: t,
                    kind: ParamKind::Scalar,
                });
            }
        }
        let mut f = Fn {
            scopes: vec![Vec::new()],
            loop_vars: Vec::new(),
            loops: 0,
            breakable: 0,
            continuable: 0,
            label: if self.on("goto") && self.rng.chance(25) {
                Some(format!("out{idx}"))
            } else {
                None
            },
            gotos: 0,
            budget: self.rng.range(4, 14) as i32,
            branches: 0,
            ret: ret.clone(),
            idx: self.funcs.len(),
        };
        for p in &params {
            let (shape, konst) = match p.kind {
                ParamKind::Scalar => (Shape::Scalar, false),
                ParamKind::Ptr { n, konst } => (Shape::Ptr(n), konst),
                ParamKind::RecPtr { rec, konst } => (Shape::RecPtr(rec), konst),
            };
            f.scopes[0].push(Var {
                name: p.name.clone(),
                spell: p.spell.clone(),
                ty: p.ty,
                shape,
                konst,
            });
        }
        let mut body = String::new();
        // Locals, all declared first, so that a `goto` never skips an initialisation.
        for _ in 0..self.rng.range(1, 4) {
            let lname = self.fresh("l");
            let r = self.rng.below(10);
            if r < 2 {
                let (spell, t) = self.int_spelling();
                let n = *self.rng.pick(&[2u32, 4, 3, 8]);
                let init = self.array_init(n);
                Self::line(&mut body, 1, &format!("{spell} {lname}[{n}] = {init};"));
                f.scopes[0].push(Var {
                    name: lname,
                    spell,
                    ty: t,
                    shape: Shape::Array(vec![n]),
                    konst: false,
                });
            } else if r == 2 && self.on("struct") && !self.recs.is_empty() {
                let rec = self.rng.below(self.recs.len() as u64) as usize;
                if self.recs[rec].union && !self.on("union") {
                    continue;
                }
                let init = self.rec_init(rec);
                let spell = self.recs[rec].spell.clone();
                Self::line(&mut body, 1, &format!("{spell} {lname} = {init};"));
                f.scopes[0].push(Var {
                    name: lname,
                    spell,
                    ty: U32,
                    shape: Shape::Record(rec),
                    konst: false,
                });
            } else if r == 3 && self.on("statics") {
                let (spell, t) = self.spelling();
                let (c, _) = self.constant();
                Self::line(&mut body, 1, &format!("static {spell} {lname} = {c};"));
                f.scopes[0].push(Var {
                    name: lname,
                    spell,
                    ty: t,
                    shape: Shape::Scalar,
                    konst: false,
                });
            } else {
                let (spell, t) = self.spelling();
                let (e, _) = self.expr(&f, 1);
                Self::line(&mut body, 1, &format!("{spell} {lname} = {e};"));
                f.scopes[0].push(Var {
                    name: lname,
                    spell,
                    ty: t,
                    shape: Shape::Scalar,
                    konst: false,
                });
            }
        }
        while f.budget > 0 {
            self.stmt(&mut f, 1, &mut body);
        }
        if let Some(l) = &f.label
            && f.gotos > 0
        {
            body.push_str(&format!("{l}:\n"));
            let s = self.place(&f, true, 1);
            if let Some((p, _)) = s {
                let (e, _) = self.expr(&f, 1);
                Self::line(&mut body, 1, &format!("{p} = {e};"));
            } else {
                Self::line(&mut body, 1, ";");
            }
        }
        if ret.is_some() {
            let (e, _) = self.expr(&f, 0);
            Self::line(&mut body, 1, &format!("return {e};"));
        }
        let want_static = self.rng.chance(40);
        let noinline = want_static && self.rng.chance(30);
        self.funcs.push(Func {
            name,
            ret,
            params,
            defined: true,
            want_static,
            noinline,
            called: false,
            body,
        });
    }
}

fn prev_pow2(n: u32) -> u32 {
    if n == 0 { 1 } else { 1 << (31 - n.leading_zeros()) }
}

/// Generate the program of `seed`.
pub fn generate(seed: u64, cfg: &Config) -> String {
    let mut g = Gen {
        rng: Rng::new(seed),
        cfg: cfg.clone(),
        recs: Vec::new(),
        globals: Vec::new(),
        vol_globals: Vec::new(),
        regs: Vec::new(),
        funcs: Vec::new(),
        wrappers: Vec::new(),
        counter: 0,
        max_depth: 3,
        const_idx: false,
        enums: Vec::new(),
        callbacks: 0,
        top: String::new(),
        cb_text: String::new(),
    };
    g.max_depth = g.rng.range(2, 4) as u32;
    if g.on("struct") {
        for _ in 0..g.rng.range(0, 2) {
            g.make_record(false);
        }
    }
    if g.on("union") && g.rng.chance(50) {
        g.make_record(true);
    }
    if g.on("enum") && g.rng.chance(50) {
        g.make_enum();
    }
    g.make_regs();
    g.make_globals();
    g.make_externs();
    if g.on("fnptr") && g.on("calls") && g.rng.chance(30) {
        g.make_callbacks();
    }
    let n = g.rng.range(2, 6) as usize;
    for i in 0..n {
        g.make_function(i);
    }
    let mut out = format!("/* cverif random program, seed {seed} */\n#include <stdint.h>\n\n");
    out.push_str(&g.top);
    out.push('\n');
    for f in g.funcs.iter().filter(|f| !f.defined) {
        writeln!(out, "extern {};", f.signature()).unwrap();
    }
    out.push('\n');
    for (_, def) in &g.wrappers {
        out.push_str(def);
    }
    out.push_str(&g.cb_text);
    for f in g.funcs.iter().filter(|f| f.defined) {
        let mut head = String::new();
        // A static function nothing calls would not be in the binary.
        if f.want_static && f.called {
            head.push_str("static ");
            if f.noinline {
                head.push_str("__attribute__((noinline)) ");
            }
        }
        writeln!(out, "\n{head}{} {{\n{}}}", f.signature(), f.body).unwrap();
    }
    out
}
