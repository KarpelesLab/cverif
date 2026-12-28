//! A small Thumb assembler for the text of inline assembly.
//!
//! cverif gives an `asm` statement its meaning by assembling the template (after operand
//! substitution) and executing the machine code with the same symbolic executor that runs the
//! binary.  The assembler only has to cover what inline assembly in Cortex-M firmware uses:
//! the integer instructions of ARMv6-M and ARMv7-M, the system instructions (`cpsid`, `mrs`,
//! `msr`, barriers, hints, `svc`, `bkpt`), labels (numeric local labels included), `.align`,
//! `.word` and literal pools (`ldr rX, =value`).
//!
//! An instruction usually has several valid encodings (narrow and wide, or `mov.w` against a
//! literal load for `ldr rX, =value`).  [`encode`] returns every encoding the assembler knows,
//! in the order an assembler prefers them; the first one is used to execute the template, and
//! a binary is accepted as "the assembled text" when its bytes are any of them (see
//! [`match_identity`]).  Every encoding is the same operation, which the round-trip tests check
//! against the decoder and against GNU as.
//!
//! Two syntaxes exist.  GCC passes inline assembly for Thumb-1 targets (ARMv6-M, ARMv8-M
//! baseline) to the assembler in the old *divided* syntax, where `add r0, r1, r2` and `mov r0,
//! r1` set the flags; everything else (Thumb-2 targets, clang) uses *unified* syntax, where
//! only the `s` forms do.

use super::decode::{Cond, Op, Reg, decode};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Syntax {
    Unified,
    Divided,
}

/// What the text is assembled for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Target {
    pub syntax: Syntax,
    /// 32-bit Thumb-2 encodings are available (ARMv7-M); without, only the 16-bit set and the
    /// few 32-bit ARMv6-M instructions (`bl`, `mrs`, `msr`, barriers).
    pub thumb2: bool,
}

impl Target {
    pub const V7M: Target = Target {
        syntax: Syntax::Unified,
        thumb2: true,
    };
    /// ARMv6-M: the 16-bit set and the few 32-bit instructions, unified syntax.
    pub const V6M: Target = Target {
        syntax: Syntax::Unified,
        thumb2: false,
    };

    /// The same target read in another syntax.
    pub const fn with_syntax(self, syntax: Syntax) -> Target {
        Target { syntax, ..self }
    }
}

/// A value: a number, or a symbol plus a number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Val {
    pub sym: Option<String>,
    pub add: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShiftKind {
    Lsl,
    Lsr,
    Asr,
    Ror,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MemOff {
    Imm(i64),
    Reg { rm: Reg, sub: bool, lsl: u8 },
}

/// An operand as written.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Opnd {
    Reg(Reg),
    /// `rN!`
    RegWb(Reg),
    Imm(i64),
    /// `{r0-r3, lr}`
    List(u16),
    /// `[rn, off]`, `[rn, off]!` (pre = true) or `[rn]` followed by a post-index offset.
    Mem {
        rn: Reg,
        off: MemOff,
        pre: bool,
        wback: bool,
    },
    Shift(ShiftKind, u8),
    Rrx,
    /// An identifier that is not a register: a label, a symbol, a system register, a barrier
    /// option, interrupt flags.  With an addend when written `name + n`.
    Name(String, i64),
    /// `=value` (literal pool).
    Lit(Val),
    /// A register of the floating-point unit, `s0`-`s31` or `d0`-`d15`: an operand of a
    /// floating-point instruction only (elsewhere the same text is a symbol).
    VReg(super::vfp::VReg),
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Insn {
    /// The statement as written (after operand substitution).
    pub text: String,
    /// Base mnemonic, lower case, without condition, `s` or width suffixes (`ldmia` -> `ldm`).
    pub mnem: String,
    pub s: bool,
    pub cond: Cond,
    /// `.w` (Some(true)) or `.n` (Some(false)).
    pub wide: Option<bool>,
    /// For `it`: the then/else pattern after the first condition (`"te"` for `itte`).
    pub it: String,
    pub ops: Vec<Opnd>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Stmt {
    Label(String),
    Insn(Insn),
    /// Align to this many bytes.
    Align(u32),
    /// Data of the given size per item.
    Data(u8, Vec<Val>),
    /// Data of the given size per item, each an expression over labels of the text whose value
    /// does not depend on where the text is placed (`(l1 - l0) / 2`): GNU `as` only accepts such
    /// an expression when it is absolute, which the difference of two labels of one section is.
    DataExpr(u8, Vec<String>),
    /// Literal pool here.
    Ltorg,
    /// `.syntax unified` / `.syntax divided` from here on.
    Syntax(Syntax),
}

// ---------------------------------------------------------------------------------------
// Parsing

const SFLAG: &[&str] = &[
    "adc", "add", "and", "asr", "bic", "eor", "lsl", "lsr", "mov", "mul", "mvn", "neg", "orn", "orr", "ror", "rrx",
    "rsb", "sbc", "sub",
];

const PLAIN: &[&str] = &[
    "addw", "adr", "b", "bfc", "bfi", "bkpt", "bl", "blx", "bx", "cbnz", "cbz", "clz", "cmn", "cmp", "cpsid", "cpsie",
    "dmb", "dsb", "isb", "ldm", "ldmia", "ldmfd", "ldmdb", "ldmea", "ldr", "ldrb", "ldrd", "ldrh", "ldrsb", "ldrsh",
    "mla", "mls", "movt", "movw", "mrs", "msr", "nop", "pop", "push", "rbit", "rev", "rev16", "revsh", "sbfx", "sdiv",
    "sev", "smlal", "smull", "ssat", "stm", "stmia", "stmea", "stmdb", "stmfd", "str", "strb", "strd", "strh", "subw",
    "svc", "swi", "sxtab", "sxtah", "sxtb", "sxth", "tbb", "tbh", "teq", "tst", "ubfx", "udf", "udiv", "umlal",
    "umaal", "umull", "usat", "uxtab", "uxtah", "uxtb", "uxth", "wfe", "wfi", "yield", "ldrex", "strex", "ldrexb",
    "ldrexh", "strexb", "strexh", "clrex",
];

fn cond_of(s: &str) -> Option<Cond> {
    Some(match s {
        "eq" => Cond::Eq,
        "ne" => Cond::Ne,
        "cs" | "hs" => Cond::Cs,
        "cc" | "lo" => Cond::Cc,
        "mi" => Cond::Mi,
        "pl" => Cond::Pl,
        "vs" => Cond::Vs,
        "vc" => Cond::Vc,
        "hi" => Cond::Hi,
        "ls" => Cond::Ls,
        "ge" => Cond::Ge,
        "lt" => Cond::Lt,
        "gt" => Cond::Gt,
        "le" => Cond::Le,
        "al" => Cond::Al,
        _ => return None,
    })
}

fn cond_bits(c: Cond) -> u32 {
    match c {
        Cond::Eq => 0,
        Cond::Ne => 1,
        Cond::Cs => 2,
        Cond::Cc => 3,
        Cond::Mi => 4,
        Cond::Pl => 5,
        Cond::Vs => 6,
        Cond::Vc => 7,
        Cond::Hi => 8,
        Cond::Ls => 9,
        Cond::Ge => 10,
        Cond::Lt => 11,
        Cond::Gt => 12,
        Cond::Le => 13,
        Cond::Al => 14,
    }
}

/// Split a mnemonic into (base, s, cond, wide).
fn split_mnem(m: &str) -> Option<(String, bool, Cond, Option<bool>)> {
    let (m, wide) = if let Some(b) = m.strip_suffix(".w") {
        (b, Some(true))
    } else if let Some(b) = m.strip_suffix(".n") {
        (b, Some(false))
    } else {
        (m, None)
    };
    let mut bases: Vec<(&str, bool)> = SFLAG
        .iter()
        .map(|b| (*b, true))
        .chain(PLAIN.iter().map(|b| (*b, false)))
        .collect();
    bases.sort_by_key(|b| std::cmp::Reverse(b.0.len()));
    for (base, sable) in bases {
        let Some(rest) = m.strip_prefix(base) else { continue };
        let parsed = match rest.len() {
            0 => Some((false, Cond::Al)),
            1 if rest == "s" && sable => Some((true, Cond::Al)),
            2 => cond_of(rest).map(|c| (false, c)),
            3 if sable && rest.starts_with('s') => cond_of(&rest[1..]).map(|c| (true, c)),
            3 if sable && rest.ends_with('s') => cond_of(&rest[..2]).map(|c| (true, c)),
            _ => None,
        };
        if let Some((s, c)) = parsed {
            let base = match base {
                "ldmia" | "ldmfd" => "ldm",
                "ldmea" => "ldmdb",
                "stmia" | "stmea" => "stm",
                "stmfd" => "stmdb",
                "swi" => "svc",
                b => b,
            };
            return Some((base.to_string(), s, c, wide));
        }
    }
    None
}

/// The instructions of the floating-point unit the assembler knows, without the condition
/// and the `.f32` / `.s32.f32` suffix that names the formats.
const VFP: &[&str] = &[
    "vabs", "vneg", "vsqrt", "vmov", "vadd", "vsub", "vmul", "vdiv", "vnmul", "vmla", "vmls", "vnmla", "vnmls", "vfma",
    "vfms", "vfnma", "vfnms", "vcvt", "vcvtr", "vcvta", "vcvtn", "vcvtp", "vcvtm", "vcmp", "vcmpe", "vmrs", "vrintr",
    "vrintz", "vrintx", "vrinta", "vrintn", "vrintp", "vrintm", "vmaxnm", "vminnm",
];

/// A mnemonic of the floating-point unit: (the base with its format suffix, `vabs.f32`; the
/// condition, written between the two: `vabseq.f32`).
fn vfp_mnem(m: &str) -> Option<(String, Cond)> {
    let (head, suffix) = match m.find('.') {
        Some(k) => (&m[..k], &m[k..]),
        None => (m, ""),
    };
    if !matches!(
        suffix,
        "" | ".f32"
            | ".f64"
            | ".s32.f32"
            | ".u32.f32"
            | ".s32.f64"
            | ".u32.f64"
            | ".f32.s32"
            | ".f32.u32"
            | ".f64.s32"
            | ".f64.u32"
            | ".f64.f32"
            | ".f32.f64"
    ) {
        return None;
    }
    // (The longest base first: `vcvtm` is no `vcvt` with a condition.)
    let mut bases: Vec<&str> = VFP.to_vec();
    bases.sort_by_key(|b| std::cmp::Reverse(b.len()));
    for base in bases {
        let Some(rest) = head.strip_prefix(base) else { continue };
        let cond = match rest {
            "" => Cond::Al,
            c => match cond_of(c) {
                Some(c) => c,
                None => continue,
            },
        };
        return Some((format!("{base}{suffix}"), cond));
    }
    None
}

/// A register of the floating-point unit: `s0`-`s31`, `d0`-`d15`.
pub fn vreg_of(s: &str) -> Option<super::vfp::VReg> {
    use super::vfp::VReg;
    let double = match s.as_bytes().first()? {
        b's' => false,
        b'd' => true,
        _ => return None,
    };
    let digits = &s[1..];
    if digits.is_empty() || digits.len() > 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.len() == 2 && digits.starts_with('0') {
        return None;
    }
    let n: u8 = digits.parse().ok()?;
    match double {
        false if n < 32 => Some(VReg::S(n)),
        true if n < 16 => Some(VReg::D(n)),
        _ => None,
    }
}

pub fn reg_of(s: &str) -> Option<Reg> {
    Some(match s {
        "sp" => 13,
        "lr" => 14,
        "pc" => 15,
        "ip" => 12,
        "fp" => 11,
        "sl" => 10,
        "sb" => 9,
        _ => {
            let n: u8 = s.strip_prefix('r')?.parse().ok()?;
            if n > 15 || s.len() > 3 || s[1..].starts_with('0') && s.len() > 2 {
                return None;
            }
            n
        }
    })
}

/// An integer constant as GNU `as` reads one: the 64-bit value of the whole of `token`, or
/// None if it is not one.  The one reader of numbers for both assembly front ends (this one
/// and `thumb::asm`); every spelling below is checked against GNU as 2.47 in
/// `tests/asm_roundtrip.rs`.
///
/// - `0x` / `0X` and hexadecimal digits; `0b` / `0B` and binary digits; `0` and octal digits
///   (`010` is 8, `08` is no number); anything else is decimal digits.
/// - Then, optionally, a C suffix: `u`, `l`, `ll`, `ul`, `ull`, `lu` or `llu`, each letter in
///   either case, and in no other order or number (`uu`, `lul`, `lll` are not numbers).  A
///   suffix changes nothing: not the value, not the size of the datum a directive makes of
///   it, not the arithmetic of an expression it is part of (64 bits and signed for `/` and
///   `%`, whatever the suffix says).
/// - Nothing may follow.  `1b` and `1f` are references to a local label and `0b` / `0f` to the
///   label `0` (not numbers with a suffix, and not numbers: the caller reads them); `0f1.5`,
///   `1e3` and `0x1p3` are not integers; `0x12_34` is GNU as's spelling of a number of four
///   words, which is not read.
///
/// A value of more than 64 bits is not read: GNU as makes a "bignum" of it, which a datum
/// truncates and an operator takes as 0 (and 22 octal digits wrap around without a word).
pub(super) fn integer(token: &str) -> Option<u64> {
    let (radix, digits) = match token.as_bytes() {
        [b'0', b'x' | b'X', rest @ ..] => (16, rest),
        [b'0', b'b' | b'B', rest @ ..] => (2, rest),
        [b'0', rest @ ..] => (8, rest),
        all => (10, all),
    };
    let digit = |c: u8| (c as char).to_digit(radix);
    let n = digits.iter().take_while(|&&c| digit(c).is_some()).count();
    // (`0` is the octal number of no further digit; every other radix needs one)
    if n == 0 && radix != 8 {
        return None;
    }
    let mut v = 0u64;
    for &c in &digits[..n] {
        v = v.checked_mul(radix as u64)?.checked_add(digit(c)? as u64)?;
    }
    // The suffix, as GNU as's `integer_constant` reads it: `u`, then `l` or `ll`, then `u`
    // if there was none.
    let mut rest = &digits[n..];
    let mut eat = |c: u8| {
        let found = rest.first().is_some_and(|x| x.eq_ignore_ascii_case(&c));
        if found {
            rest = &rest[1..];
        }
        found
    };
    let unsigned = eat(b'u');
    if eat(b'l') {
        eat(b'l');
        if !unsigned {
            eat(b'u');
        }
    }
    rest.is_empty().then_some(v)
}

/// Evaluate a constant expression: integers (see [`integer`]), character constants, unary
/// `- + ~`, parentheses and the binary operators `* / % << >>`, `| & ^ !` and `+ -`, with GNU
/// as's precedence (see `eval_with`).
pub fn eval_const(s: &str) -> Option<i64> {
    eval_with(s, &|_| None)
}

/// An expression as GNU `as` evaluates it, the names in it given values by `name` (a name it
/// has no value for makes the expression unknown).
///
/// GNU as's precedence is not C's (as manual, "Infix Operators"; checked against the
/// assembler in `tests/asm_roundtrip.rs`): `* / % << >>` bind tightest, then `| & ^ !` (`a ! b`
/// is `a | ~b`), then `+ -`, each level from left to right, so `1 + 2 << 3` is 17 and `4 + 2 & 3`
/// is 6.  The arithmetic is on 64 bits: `/` and `%` signed, `>>` logical, a shift by 64 or more
/// 0.  Comparisons, `&&`, `||` and a division by zero are not evaluated (None).
fn eval_with(s: &str, name: &dyn Fn(&str) -> Option<i64>) -> Option<i64> {
    struct P<'a> {
        b: &'a [u8],
        i: usize,
        name: &'a dyn Fn(&str) -> Option<i64>,
    }
    impl P<'_> {
        fn ws(&mut self) {
            while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
        }
        fn eat(&mut self, t: &str) -> bool {
            self.ws();
            if self.b[self.i..].starts_with(t.as_bytes()) {
                self.i += t.len();
                true
            } else {
                false
            }
        }
        fn prim(&mut self) -> Option<i64> {
            self.ws();
            if self.eat("(") {
                let v = self.level(0)?;
                return self.eat(")").then_some(v);
            }
            if self.eat("-") {
                return self.prim().map(|v| v.wrapping_neg());
            }
            if self.eat("+") {
                return self.prim();
            }
            if self.eat("~") {
                return self.prim().map(|v| !v);
            }
            if self.eat("'") {
                // A character constant, `'c'`.  (A backslash starts an escape, `'\''` being
                // 0x27: not read.)
                let c = *self.b.get(self.i)?;
                if c == b'\\' || self.b.get(self.i + 1) != Some(&b'\'') {
                    return None;
                }
                self.i += 2;
                return Some(c as i64);
            }
            let start = self.i;
            if self
                .b
                .get(self.i)
                .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, b'_' | b'.' | b'$'))
            {
                while self.i < self.b.len()
                    && (self.b[self.i].is_ascii_alphanumeric() || b"_.$".contains(&self.b[self.i]))
                {
                    self.i += 1;
                }
                return (self.name)(std::str::from_utf8(&self.b[start..self.i]).ok()?);
            }
            while self.i < self.b.len() && (self.b[self.i].is_ascii_alphanumeric() || self.b[self.i] == b'_') {
                self.i += 1;
            }
            // (the 64 bits GNU as computes with, of which the uses take what they hold)
            integer(std::str::from_utf8(&self.b[start..self.i]).ok()?).map(|v| v as i64)
        }
        /// The operators of one rank and what binds tighter, from left to right.
        fn level(&mut self, rank: usize) -> Option<i64> {
            const RANKS: [&[&str]; 3] = [&["+", "-"], &["|", "&", "^", "!"], &["*", "/", "%", "<<", ">>"]];
            if rank == RANKS.len() {
                return self.prim();
            }
            let mut v = self.level(rank + 1)?;
            while let Some(op) = RANKS[rank].iter().find(|op| self.eat(op)) {
                let r = self.level(rank + 1)?;
                // (a shift by the width or more is 0 for GNU as, which warns)
                let count = u32::try_from(r).ok().filter(|&n| n < 64);
                v = match *op {
                    "+" => v.wrapping_add(r),
                    "-" => v.wrapping_sub(r),
                    "|" => v | r,
                    "&" => v & r,
                    "^" => v ^ r,
                    "!" => v | !r,
                    "*" => v.wrapping_mul(r),
                    "/" => v.checked_div(r)?,
                    "%" => v.checked_rem(r)?,
                    "<<" => count.map_or(0, |n| ((v as u64) << n) as i64),
                    _ => count.map_or(0, |n| ((v as u64) >> n) as i64),
                };
            }
            Some(v)
        }
    }
    let mut p = P {
        b: s.as_bytes(),
        i: 0,
        name,
    };
    let v = p.level(0)?;
    p.ws();
    (p.i == p.b.len()).then_some(v)
}

fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    c.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '.' || c == '$')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '$')
}

/// `name`, `name + n`, `name - n` or a number.
fn parse_val(s: &str) -> Option<Val> {
    let s = s.trim();
    if let Some(v) = eval_const(s) {
        return Some(Val { sym: None, add: v });
    }
    let end = s
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '$'))
        .unwrap_or(s.len());
    let (name, rest) = s.split_at(end);
    if !is_ident(name) {
        return None;
    }
    let rest = rest.trim();
    let add = if rest.is_empty() {
        0
    } else if let Some(r) = rest.strip_prefix('+') {
        eval_const(r)?
    } else {
        eval_const(rest.strip_prefix('-')?)?.wrapping_neg()
    };
    Some(Val {
        sym: Some(name.to_string()),
        add,
    })
}

/// A reference to a numeric local label, `1b` or `2f`: for GNU as, decimal digits without a
/// leading zero (`0b` and `0f` are the label `0`; `01b` is an octal number and something after
/// it) and a lower-case `b` or `f` (`1B` is an error there).  The label's number and whether
/// the reference is backward.
pub(super) fn local_label_ref(s: &str) -> Option<(&str, bool)> {
    let (num, dir) = s.split_at_checked(s.len().checked_sub(1)?)?;
    let plain = !num.is_empty() && num.bytes().all(|c| c.is_ascii_digit()) && (num == "0" || !num.starts_with('0'));
    match dir {
        "b" if plain => Some((num, true)),
        "f" if plain => Some((num, false)),
        _ => None,
    }
}

/// Operands in lower case, as the names of registers, shifts and system registers are read,
/// but for the letters whose case says something to GNU as: the character of a character
/// constant (`'A'` is 65), and the `B` or `F` after a decimal number (`1B` is no reference to
/// the local label `1`, and no number).  Numbers read the same in either case.
pub(super) fn lower(s: &str) -> String {
    let b = s.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || b"_.$".contains(&c);
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\'' {
            // the quote, the character and the closing quote if there is one
            let mut end = i + 1;
            end += s[end..].chars().next().map_or(0, char::len_utf8);
            if b.get(end) == Some(&b'\'') {
                end += 1;
            }
            out.push_str(&s[i..end]);
            i = end;
        } else if word(b[i]) {
            let start = i;
            while i < b.len() && word(b[i]) {
                i += 1;
            }
            let w = &s[start..i];
            let digits = &w[..w.len() - 1];
            if !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit()) && w.ends_with(['B', 'F']) {
                out.push_str(w);
            } else {
                out.push_str(&w.to_ascii_lowercase());
            }
        } else {
            // (no letter of a name: as it is)
            let c = s[i..].chars().next().unwrap_or(' ');
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// The expression with each reference to a numeric local label (`1b`, `2f`) replaced by the
/// label's name (`resolve`), or None for one that names no label.
fn local_refs_in(s: &str, resolve: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let b = s.as_bytes();
    let word = |c: u8| c.is_ascii_alphanumeric() || b"_.$".contains(&c);
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if word(b[i]) {
            let start = i;
            while i < b.len() && word(b[i]) {
                i += 1;
            }
            let w = &s[start..i];
            if local_label_ref(w).is_some() {
                out.push_str(&resolve(w)?);
            } else {
                out.push_str(w);
            }
        } else {
            out.push(b[i] as char);
            i += 1;
        }
    }
    Some(out)
}

fn split_top(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in s.chars() {
        match c {
            '[' | '{' | '(' => depth += 1,
            ']' | '}' | ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.trim().is_empty() || !out.is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

fn parse_shift(s: &str) -> Option<Opnd> {
    let s = s.trim();
    if s == "rrx" {
        return Some(Opnd::Rrx);
    }
    let (k, rest) = s.split_at(s.len().min(3));
    let kind = match k {
        "lsl" | "asl" => ShiftKind::Lsl,
        "lsr" => ShiftKind::Lsr,
        "asr" => ShiftKind::Asr,
        "ror" => ShiftKind::Ror,
        _ => return None,
    };
    let rest = rest.trim();
    if rest.is_empty() || !rest.starts_with([' ', '#']) && !rest.starts_with(|c: char| c.is_ascii_digit()) {
        // (a shift by a register is not an operand form in Thumb)
        if rest.is_empty() {
            return None;
        }
    }
    let n = eval_const(rest.trim_start_matches('#'))?;
    (0..=32).contains(&n).then_some(Opnd::Shift(kind, n as u8))
}

/// The registers between the braces of a list, as GNU as reads them: names and ranges
/// `ra-rb` with `ra` below `rb`, at least one (an empty list, an empty item or `r1-r1` is an
/// error there; a register named twice or out of order only a warning).
fn parse_list(s: &str) -> Result<u16, String> {
    let mut m = 0u16;
    for item in s.split(',') {
        let item = item.trim();
        if let Some((a, b)) = item.split_once('-') {
            let (a, b) = (
                reg_of(a.trim()).ok_or(format!("bad register `{a}`"))?,
                reg_of(b.trim()).ok_or(format!("bad register `{b}`"))?,
            );
            if a >= b {
                return Err(format!("bad register range `{item}`"));
            }
            for r in a..=b {
                m |= 1 << r;
            }
        } else {
            m |= 1 << reg_of(item).ok_or(format!("bad register `{item}`"))?;
        }
    }
    Ok(m)
}

fn parse_operand(s: &str) -> Result<Opnd, String> {
    let s = s.trim();
    let low = lower(s);
    if let Some(inner) = low.strip_prefix('{') {
        let inner = inner.strip_suffix('}').ok_or("unterminated register list")?;
        return parse_list(inner).map(Opnd::List);
    }
    if let Some(rest) = low.strip_prefix('[') {
        let (inner, after) = rest.split_once(']').ok_or("unterminated memory operand")?;
        let wback = after.trim() == "!";
        if !after.trim().is_empty() && !wback {
            return Err(format!("bad memory operand `{s}`"));
        }
        let parts = split_top(inner);
        let rn = reg_of(parts[0].trim()).ok_or(format!("bad base register in `{s}`"))?;
        let off = match parts.len() {
            1 => MemOff::Imm(0),
            2 | 3 => {
                let p = parts[1].trim();
                if let Some(i) = p.strip_prefix('#') {
                    if parts.len() == 3 {
                        return Err(format!("bad memory operand `{s}`"));
                    }
                    MemOff::Imm(eval_const(i).ok_or(format!("bad offset in `{s}`"))?)
                } else {
                    let (sub, r) = match p.strip_prefix('-') {
                        Some(r) => (true, r),
                        None => (false, p.strip_prefix('+').unwrap_or(p)),
                    };
                    let rm = match reg_of(r.trim()) {
                        Some(rm) => rm,
                        None => {
                            if parts.len() == 3 {
                                return Err(format!("bad memory operand `{s}`"));
                            }
                            // (an offset written without `#`: a constant, never a name, whose
                            // value only the assembler of the whole file knows)
                            return Ok(Opnd::Mem {
                                rn,
                                off: MemOff::Imm(eval_const(p).ok_or(format!("bad offset in `{s}`"))?),
                                pre: true,
                                wback,
                            });
                        }
                    };
                    let lsl = if parts.len() == 3 {
                        match parse_shift(&parts[2]) {
                            Some(Opnd::Shift(ShiftKind::Lsl, n)) if n <= 3 => n,
                            _ => return Err(format!("bad index shift in `{s}`")),
                        }
                    } else {
                        0
                    };
                    MemOff::Reg { rm, sub, lsl }
                }
            }
            _ => return Err(format!("bad memory operand `{s}`")),
        };
        return Ok(Opnd::Mem {
            rn,
            off,
            pre: true,
            wback,
        });
    }
    if let Some(v) = low.strip_prefix('#').or_else(|| low.strip_prefix('$')) {
        return eval_const(v).map(Opnd::Imm).ok_or(format!("bad immediate `{s}`"));
    }
    if let Some(v) = s.strip_prefix('=') {
        // GCC's default immediate operand substitution in `ldr rN, =%0`.
        let v = v.strip_prefix('#').unwrap_or(v);
        return parse_val(v).map(Opnd::Lit).ok_or(format!("bad literal `{s}`"));
    }
    if let Some(r) = low.strip_suffix('!')
        && let Some(r) = reg_of(r.trim())
    {
        return Ok(Opnd::RegWb(r));
    }
    if let Some(r) = reg_of(&low) {
        return Ok(Opnd::Reg(r));
    }
    if local_label_ref(&low).is_some() {
        return Ok(Opnd::Name(low, 0));
    }
    if let Some(sh) = parse_shift(&low) {
        return Ok(sh);
    }
    if let Some(v) = eval_const(&low) {
        return Ok(Opnd::Imm(v));
    }
    if let Some(v) = parse_val(s)
        && let Some(sym) = v.sym
    {
        return Ok(Opnd::Name(sym, v.add));
    }
    Err(format!("cannot parse operand `{s}`"))
}

/// Remove comments and split the text into statements (one per line or `;`).
fn statements(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split(['\n', ';']) {
        let mut l = String::new();
        let mut chars = line.chars().peekable();
        let mut in_str = false;
        while let Some(c) = chars.next() {
            if c == '"' {
                in_str = !in_str;
            }
            if !in_str && c == '@' {
                break;
            }
            if !in_str && c == '/' && chars.peek() == Some(&'/') {
                break;
            }
            l.push(c);
        }
        let l = l.trim();
        if !l.is_empty() && !l.starts_with('#') {
            out.push(l.to_string());
        }
    }
    out
}

fn strip_block_comments(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find("*/") {
            Some(j) => rest = &rest[i + 2 + j + 2..],
            None => {
                rest = "";
            }
        }
        out.push(' ');
    }
    out.push_str(rest);
    out
}

/// Parse assembly text into statements.  Numeric local labels (`1:`, `1b`, `1f`) are renamed to
/// unique names.
pub fn parse(text: &str) -> Result<Vec<Stmt>, String> {
    let text = strip_block_comments(text);
    let mut out = Vec::new();
    // Numeric label -> number of definitions so far.
    let mut defs: HashMap<String, u32> = HashMap::new();
    let local_ref = |name: &str, defs: &HashMap<String, u32>| -> Option<String> {
        let (num, backward) = local_label_ref(name)?;
        let n = defs.get(num).copied().unwrap_or(0);
        if backward {
            (n > 0).then(|| format!(".L{num}${n}"))
        } else {
            Some(format!(".L{num}${}", n + 1))
        }
    };
    for st in statements(&text) {
        let mut st = st.as_str();
        // Labels (possibly several, and an instruction after them).
        while let Some(colon) = st.find(':') {
            let name = st[..colon].trim();
            let numeric = !name.is_empty() && name.chars().all(|c| c.is_ascii_digit());
            if !(numeric || is_ident(name)) {
                break;
            }
            if numeric {
                let n = defs.entry(name.to_string()).or_insert(0);
                *n += 1;
                out.push(Stmt::Label(format!(".L{name}${n}")));
            } else {
                out.push(Stmt::Label(name.to_string()));
            }
            st = st[colon + 1..].trim();
        }
        if st.is_empty() {
            continue;
        }
        let (head, rest) = match st.find(|c: char| c.is_whitespace()) {
            Some(i) => (&st[..i], st[i..].trim()),
            None => (st, ""),
        };
        let head_l = head.to_ascii_lowercase();
        if let Some(dir) = head_l.strip_prefix('.') {
            match dir {
                "align" | "p2align" => {
                    let n = eval_const(rest.split(',').next().unwrap_or("")).ok_or(format!("bad `{st}`"))?;
                    if !(0..=12).contains(&n) {
                        return Err(format!("bad alignment in `{st}`"));
                    }
                    out.push(Stmt::Align(1 << n));
                }
                "balign" => {
                    let n = eval_const(rest.split(',').next().unwrap_or("")).ok_or(format!("bad `{st}`"))?;
                    if n <= 0 || (n & (n - 1)) != 0 {
                        return Err(format!("bad alignment in `{st}`"));
                    }
                    out.push(Stmt::Align(n as u32));
                }
                "word" | "long" | "int" | "4byte" | "short" | "hword" | "2byte" | "byte" => {
                    let size = match dir {
                        "word" | "long" | "int" | "4byte" => 4,
                        "short" | "hword" | "2byte" => 2,
                        _ => 1,
                    };
                    let mut vals = Vec::new();
                    let items = split_top(rest);
                    for v in &items {
                        let Some(mut val) = parse_val(v) else {
                            // An expression over labels (evaluated when the text is laid out).
                            vals.clear();
                            break;
                        };
                        if let Some(s) = &val.sym
                            && let Some(l) = local_ref(s, &defs)
                        {
                            val.sym = Some(l);
                        }
                        vals.push(val);
                    }
                    if vals.len() == items.len() {
                        out.push(Stmt::Data(size, vals));
                    } else {
                        let items = (items.iter())
                            .map(|x| local_refs_in(x, &|n: &str| local_ref(n, &defs)))
                            .collect::<Option<Vec<String>>>()
                            .ok_or(format!("bad value in `{st}`"))?;
                        out.push(Stmt::DataExpr(size, items));
                    }
                }
                "ltorg" | "pool" => out.push(Stmt::Ltorg),
                "syntax" => match rest.trim() {
                    "unified" => out.push(Stmt::Syntax(Syntax::Unified)),
                    "divided" => out.push(Stmt::Syntax(Syntax::Divided)),
                    _ => return Err(format!("unknown `{st}`")),
                },
                // Directives without an effect on the code of a function.
                "thumb" | "code" | "thumb_func" | "global" | "globl" | "type" | "cfi_startproc" | "cfi_endproc"
                | "fnstart" | "fnend" | "cantunwind" | "weak" | "size" | "arm_func" | "force_thumb" | "cpu"
                | "arch" | "fpu" | "eabi_attribute" | "file" | "loc" | "ident" | "hidden" => {
                    if dir == "code" && rest.trim() != "16" {
                        return Err(format!("`{st}`: only Thumb code is supported"));
                    }
                }
                _ => return Err(format!("directive `{st}` is not supported")),
            }
            continue;
        }
        let (mnem, s, cond, wide, it) = if let Some(pat) = head_l.strip_prefix("it")
            && pat.len() <= 3
            && pat.chars().all(|c| c == 't' || c == 'e')
        {
            ("it".to_string(), false, Cond::Al, None, pat.to_string())
        } else {
            let (m, s, c, w) = split_mnem(&head_l)
                .or_else(|| vfp_mnem(&head_l).map(|(m, c)| (m, false, c, None)))
                .ok_or(format!("unknown instruction `{head}`"))?;
            (m, s, c, w, String::new())
        };
        let vfp = vfp_mnem(&head_l).is_some();
        let mut ops = Vec::new();
        for o in split_top(rest) {
            // (The registers of the floating-point unit are names only its instructions
            // know, as is the zero a comparison is made with.)
            let text = o.trim().to_ascii_lowercase();
            let mut op = match vreg_of(&text).filter(|_| vfp) {
                Some(r) => Opnd::VReg(r),
                None if vfp && text == "#0.0" => Opnd::Imm(0),
                None => parse_operand(&o)?,
            };
            if let Opnd::Name(n, a) = &op
                && let Some(l) = local_ref(n, &defs)
            {
                op = Opnd::Name(l, *a);
            }
            if let Opnd::Lit(v) = &mut op
                && let Some(sy) = &v.sym
                && let Some(l) = local_ref(sy, &defs)
            {
                v.sym = Some(l);
            }
            ops.push(op);
        }
        // `[rn], #imm` and `[rn], rm`: post-indexed.
        if ops.len() >= 2
            && let Opnd::Mem {
                off: MemOff::Imm(0),
                pre: true,
                wback: false,
                ..
            } = ops[ops.len() - 2]
            && matches!(ops[ops.len() - 1], Opnd::Imm(_))
            && !mnem.starts_with("pld")
        {
            let Some(Opnd::Imm(k)) = ops.pop() else { unreachable!() };
            if let Some(Opnd::Mem { off, pre, wback, .. }) = ops.last_mut() {
                *off = MemOff::Imm(k);
                *pre = false;
                *wback = true;
            }
        }
        out.push(Stmt::Insn(Insn {
            text: st.to_string(),
            mnem,
            s,
            cond,
            wide,
            it,
            ops,
        }));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// Encoding

type Enc = Vec<u16>;

/// Thumb-2 modified immediate: the 12-bit `i:imm3:imm8` field for `v`, if it has one.
pub fn modimm(v: u32) -> Option<u32> {
    if v <= 0xff {
        return Some(v);
    }
    let b = v & 0xff;
    if v == (b << 16) | b {
        return Some(0x100 | b);
    }
    let b1 = (v >> 8) & 0xff;
    if v == (b1 << 24) | (b1 << 8) {
        return Some(0x200 | b1);
    }
    if v == b * 0x0101_0101 {
        return Some(0x300 | b);
    }
    for rot in 8..32u32 {
        let x = v.rotate_left(rot);
        if x & !0xff == 0 && x & 0x80 != 0 {
            return Some((rot << 7) | (x & 0x7f));
        }
    }
    None
}

fn imm12_split(f: u32) -> (u32, u32) {
    // (hw1 bits: i at 10), (hw2 bits: imm3 at 12, imm8)
    (((f >> 11) & 1) << 10, (((f >> 8) & 7) << 12) | (f & 0xff))
}

fn dp_code(m: &str) -> Option<u32> {
    Some(match m {
        "and" => 0,
        "bic" => 1,
        "orr" => 2,
        "orn" => 3,
        "eor" => 4,
        "add" => 8,
        "adc" => 10,
        "sbc" => 11,
        "sub" => 13,
        "rsb" => 14,
        _ => return None,
    })
}

fn shift_bits(k: ShiftKind) -> u32 {
    match k {
        ShiftKind::Lsl => 0,
        ShiftKind::Lsr => 1,
        ShiftKind::Asr => 2,
        ShiftKind::Ror => 3,
    }
}

/// Encoded shift (type, imm5) of a shift operand, or None if not representable.
fn enc_shift(sh: Option<&Opnd>) -> Option<(u32, u32)> {
    match sh {
        None => Some((0, 0)),
        Some(Opnd::Rrx) => Some((3, 0)),
        Some(Opnd::Shift(k, n)) => {
            let n = *n as u32;
            match k {
                ShiftKind::Lsl if n < 32 => Some((0, n)),
                ShiftKind::Lsr | ShiftKind::Asr if (1..=32).contains(&n) => Some((shift_bits(*k), n & 31)),
                ShiftKind::Ror if (1..32).contains(&n) => Some((3, n)),
                ShiftKind::Ror | ShiftKind::Lsr | ShiftKind::Asr if n == 0 => Some((0, 0)),
                _ => None,
            }
        }
        _ => None,
    }
}

fn dp_shifted(op: u32, s: bool, rn: u32, rd: u32, rm: u32, sh: (u32, u32)) -> Enc {
    let (ty, imm5) = sh;
    vec![
        (0xea00 | (op << 5) | ((s as u32) << 4) | rn) as u16,
        (((imm5 >> 2) << 12) | (rd << 8) | ((imm5 & 3) << 6) | (ty << 4) | rm) as u16,
    ]
}

fn dp_imm(op: u32, s: bool, rn: u32, rd: u32, f: u32) -> Enc {
    let (a, b) = imm12_split(f);
    vec![
        (0xf000 | a | (op << 5) | ((s as u32) << 4) | rn) as u16,
        (b | (rd << 8)) as u16,
    ]
}

fn plain_imm(base: u32, rn: u32, rd: u32, imm: u32) -> Enc {
    vec![
        (base | (((imm >> 11) & 1) << 10) | rn) as u16,
        ((((imm >> 8) & 7) << 12) | (rd << 8) | (imm & 0xff)) as u16,
    ]
}

struct Ctx<'a> {
    i: &'a Insn,
    pc: u32,
    in_it: bool,
    t: Target,
    res: &'a dyn Fn(&str) -> Option<u32>,
    /// Address the literal pool entry of this instruction will have.
    lit: Option<u32>,
}

fn err<T>(i: &Insn, why: &str) -> Result<T, String> {
    Err(format!("`{}`: {why}", i.text))
}

fn lo(r: Reg) -> bool {
    r < 8
}

impl Ctx<'_> {
    fn ops(&self) -> &[Opnd] {
        &self.i.ops
    }

    fn reg(&self, k: usize) -> Result<u32, String> {
        match self.ops().get(k) {
            Some(Opnd::Reg(r)) => Ok(*r as u32),
            _ => err(self.i, &format!("operand {} must be a register", k + 1)),
        }
    }

    fn imm(&self, k: usize) -> Result<i64, String> {
        match self.ops().get(k) {
            Some(Opnd::Imm(v)) => Ok(*v),
            _ => err(self.i, &format!("operand {} must be an immediate", k + 1)),
        }
    }

    fn target(&self, k: usize) -> Result<u32, String> {
        match self.ops().get(k) {
            Some(Opnd::Name(n, a)) => match (self.res)(n) {
                Some(v) => Ok(v.wrapping_add(*a as u32)),
                None => err(self.i, &format!("unknown symbol `{n}`")),
            },
            Some(Opnd::Imm(v)) => Ok(*v as u32),
            _ => err(self.i, "a label is expected"),
        }
    }

    /// Is a 16-bit encoding that sets the flags outside an IT block acceptable?
    fn narrow_flags(&self) -> bool {
        self.i.s != self.in_it
    }

    fn filter(&self, mut c: Vec<Enc>) -> Result<Vec<Enc>, String> {
        match self.i.wide {
            Some(true) => c.retain(|e| e.len() == 2),
            Some(false) => c.retain(|e| e.len() == 1),
            None => {}
        }
        if !self.t.thumb2 {
            c.retain(|e| e.len() == 1 || thumb1_wide(e));
        }
        if c.is_empty() {
            return err(self.i, "no encoding for this target");
        }
        Ok(c)
    }
}

/// 32-bit encodings that exist in ARMv6-M.
fn thumb1_wide(e: &Enc) -> bool {
    let (a, b) = (e[0] as u32, e[1] as u32);
    // BL
    (a & 0xf800 == 0xf000 && b & 0xd000 == 0xd000)
        // MSR / MRS
        || (a & 0xfff0 == 0xf380 && b & 0xff00 == 0x8800)
        || (a == 0xf3ef && b & 0xf000 == 0x8000)
        // DSB / DMB / ISB
        || (a == 0xf3bf && b & 0xff00 == 0x8f00)
        // UDF.W
        || (a & 0xfff0 == 0xf7f0 && b & 0xf000 == 0xa000)
}

/// Encodings of one instruction at `pc`, preferred first.  `in_it` says whether it is inside an
/// IT block (where 16-bit data-processing encodings do not set flags).  `res` gives the address
/// of labels and symbols; `lit` the address of this instruction's literal-pool entry (for
/// `ldr rX, =value`).
pub fn encode(
    i: &Insn,
    pc: u32,
    in_it: bool,
    t: Target,
    res: &dyn Fn(&str) -> Option<u32>,
    lit: Option<u32>,
) -> Result<Vec<Enc>, String> {
    if t.syntax == Syntax::Divided && i.wide.is_some() {
        // (GNU as: "bad instruction", for every mnemonic)
        return err(i, "a width suffix is of the unified syntax");
    }
    let i = &divided_fixup(i, t);
    let c = Ctx {
        i,
        pc,
        in_it,
        t,
        res,
        lit,
    };
    let v = encode_inner(&c)?;
    c.filter(v)
}

/// In divided syntax the 16-bit data-processing instructions on low registers are written
/// without `s` but set the flags.
fn divided_fixup(i: &Insn, t: Target) -> Insn {
    let mut i = i.clone();
    if t.syntax != Syntax::Divided {
        return i;
    }
    let all_low = i.ops.iter().all(|o| match o {
        Opnd::Reg(r) => lo(*r),
        Opnd::RegWb(_) | Opnd::List(_) | Opnd::Mem { .. } | Opnd::Name(..) | Opnd::Lit(_) => false,
        _ => true,
    });
    let flag_ops = [
        "adc", "add", "and", "asr", "bic", "eor", "lsl", "lsr", "mov", "mul", "mvn", "neg", "orr", "ror", "sbc", "sub",
    ];
    if all_low && flag_ops.contains(&i.mnem.as_str()) {
        i.s = true;
        if i.mnem == "mov" && matches!(i.ops.get(1), Some(Opnd::Reg(_))) && i.ops.len() == 2 {
            // `mov rd, rm` on low registers is `adds rd, rm, #0`.
            i.mnem = "add".into();
            i.ops.push(Opnd::Imm(0));
        }
    }
    // (`ldm` / `stm`, which write the base back in this syntax whatever is written: see
    // `multi_as`.)
    if i.mnem == "nop" {
        // The pre-UAL `nop` is `mov r8, r8`.
        i.mnem = "mov".into();
        i.ops = vec![Opnd::Reg(8), Opnd::Reg(8)];
    }
    i
}

fn encode_inner(c: &Ctx) -> Result<Vec<Enc>, String> {
    let i = c.i;
    let ops = c.ops();
    let m = i.mnem.as_str();
    let s = i.s;
    let n1 = |h: u32| vec![h as u16];
    let w = |a: u32, b: u32| vec![a as u16, b as u16];
    let mut v: Vec<Enc> = Vec::new();
    match m {
        "nop" | "yield" | "wfe" | "wfi" | "sev" => {
            let k = ["nop", "yield", "wfe", "wfi", "sev"]
                .iter()
                .position(|x| *x == m)
                .unwrap() as u32;
            if m == "nop" && !c.t.thumb2 {
                // GNU as writes the pre-UAL `mov r8, r8` for Thumb-1 targets.
                v.push(n1(0x46c0));
            }
            v.push(n1(0xbf00 | (k << 4)));
            v.push(w(0xf3af, 0x8000 | k));
        }
        "cpsid" | "cpsie" => {
            let Some(Opnd::Name(f, 0)) = ops.first() else {
                return err(i, "interrupt flags expected");
            };
            let f = f.to_ascii_lowercase();
            let mut bits = 0;
            for ch in f.chars() {
                bits |= match ch {
                    'i' => 2,
                    'f' => 1,
                    _ => return err(i, "only the i and f flags exist"),
                };
            }
            v.push(n1(0xb660 | (((m == "cpsid") as u32) << 4) | bits));
        }
        "dsb" | "dmb" | "isb" => {
            let opt = match ops.first() {
                None => 15,
                Some(Opnd::Imm(k)) if (0..16).contains(k) => *k as u32,
                Some(Opnd::Name(n, 0)) => match barrier_option(n) {
                    Some(k) => k,
                    None => return err(i, "unknown barrier option"),
                },
                _ => return err(i, "bad barrier option"),
            };
            let base = match m {
                "dsb" => 0x8f40,
                "dmb" => 0x8f50,
                _ => 0x8f60,
            };
            v.push(w(0xf3bf, base | opt));
        }
        "mrs" => {
            let rd = c.reg(0)?;
            let Some(Opnd::Name(n, 0)) = ops.get(1) else {
                return err(i, "system register expected");
            };
            let sysm = sysreg(n).ok_or_else(|| format!("`{}`: unknown system register", i.text))?;
            v.push(w(0xf3ef, 0x8000 | (rd << 8) | sysm));
        }
        "msr" => {
            let Some(Opnd::Name(n, 0)) = ops.first() else {
                return err(i, "system register expected");
            };
            let rn = c.reg(1)?;
            let sysm = sysreg(n).ok_or_else(|| format!("`{}`: unknown system register", i.text))?;
            v.push(w(0xf380 | rn, 0x8800 | sysm));
        }
        "svc" | "bkpt" | "udf" => {
            let k = match ops.first() {
                None if m != "svc" => 0,
                _ => c.imm(0)?,
            };
            match m {
                "svc" if (0..256).contains(&k) => v.push(n1(0xdf00 | k as u32)),
                "bkpt" if (0..256).contains(&k) => v.push(n1(0xbe00 | k as u32)),
                "udf" if (0..256).contains(&k) => {
                    v.push(n1(0xde00 | k as u32));
                    v.push(w(0xf7f0 | ((k as u32 >> 12) & 15), 0xa000 | (k as u32 & 0xfff)));
                }
                "udf" if (0..65536).contains(&k) => {
                    v.push(w(0xf7f0 | ((k as u32 >> 12) & 15), 0xa000 | (k as u32 & 0xfff)))
                }
                _ => return err(i, "immediate out of range"),
            }
        }
        "it" => {
            let Some(Opnd::Name(cn, 0)) = ops.first() else {
                return err(i, "condition expected");
            };
            let cond = cond_of(&cn.to_ascii_lowercase()).ok_or_else(|| format!("`{}`: bad condition", i.text))?;
            let fc = cond_bits(cond);
            if cond == Cond::Al && i.it.contains('e') {
                return err(i, "`al` has no else");
            }
            let mut mask = 0u32;
            let n = i.it.len() as u32;
            for (k, ch) in i.it.chars().enumerate() {
                let bit = if ch == 't' { fc & 1 } else { (fc & 1) ^ 1 };
                mask |= bit << (3 - k);
            }
            mask |= 1 << (3 - n);
            v.push(n1(0xbf00 | (fc << 4) | mask));
        }
        "b" => {
            let tgt = c.target(0)?;
            let off = tgt.wrapping_sub(c.pc.wrapping_add(4)) as i32;
            if off & 1 != 0 {
                return err(i, "misaligned branch target");
            }
            let cond = if c.in_it { Cond::Al } else { i.cond };
            if cond == Cond::Al {
                if (-2048..=2046).contains(&off) {
                    v.push(n1(0xe000 | ((off as u32 >> 1) & 0x7ff)));
                }
                if (-(1 << 24)..(1 << 24)).contains(&off) {
                    v.push(bw(off, true));
                }
            } else {
                if (-256..=254).contains(&off) {
                    v.push(n1(0xd000 | (cond_bits(cond) << 8) | ((off as u32 >> 1) & 0xff)));
                }
                if (-(1 << 20)..(1 << 20)).contains(&off) {
                    let o = off as u32;
                    let s = (o >> 20) & 1;
                    let j2 = (o >> 19) & 1;
                    let j1 = (o >> 18) & 1;
                    v.push(w(
                        0xf000 | (s << 10) | (cond_bits(cond) << 6) | ((o >> 12) & 0x3f),
                        0x8000 | (j1 << 13) | (j2 << 11) | ((o >> 1) & 0x7ff),
                    ));
                }
            }
            if v.is_empty() {
                return err(i, "branch target out of range");
            }
        }
        "bl" => {
            let tgt = c.target(0)?;
            let off = tgt.wrapping_sub(c.pc.wrapping_add(4)) as i32;
            if !(-(1 << 24)..(1 << 24)).contains(&off) || off & 1 != 0 {
                return err(i, "branch target out of range");
            }
            v.push(bw(off, false));
        }
        "bx" | "blx" => {
            let rm = c.reg(0)?;
            v.push(n1(if m == "bx" { 0x4700 } else { 0x4780 } | (rm << 3)));
        }
        "cbz" | "cbnz" => {
            let rn = c.reg(0)?;
            let tgt = c.target(1)?;
            let off = tgt.wrapping_sub(c.pc.wrapping_add(4)) as i32;
            if !lo(rn as u8) || !(0..=126).contains(&off) || off & 1 != 0 {
                return err(i, "operands out of range");
            }
            let o = off as u32;
            v.push(n1(if m == "cbz" { 0xb100 } else { 0xb900 }
                | (((o >> 6) & 1) << 9)
                | (((o >> 1) & 31) << 3)
                | rn));
        }
        "tbb" | "tbh" => {
            let Some(Opnd::Mem {
                rn,
                off: MemOff::Reg { rm, sub: false, lsl },
                pre: true,
                wback: false,
            }) = ops.first()
            else {
                return err(i, "bad operand");
            };
            if (m == "tbh") != (*lsl == 1) || *lsl > 1 {
                return err(i, "bad index shift");
            }
            v.push(w(
                0xe8d0 | *rn as u32,
                0xf000 | (((m == "tbh") as u32) << 4) | *rm as u32,
            ));
        }
        "mov" | "mvn" => encode_mov(c, &mut v)?,
        "movw" | "movt" => {
            let rd = c.reg(0)?;
            let k = c.imm(1)?;
            if !(0..65536).contains(&k) {
                return err(i, "immediate out of range");
            }
            let k = k as u32;
            let base = if m == "movw" { 0xf240 } else { 0xf2c0 };
            v.push(w(
                base | (((k >> 11) & 1) << 10) | (k >> 12),
                (((k >> 8) & 7) << 12) | (rd << 8) | (k & 0xff),
            ));
        }
        "lsl" | "lsr" | "asr" | "ror" | "rrx" => encode_shift(c, &mut v)?,
        "neg" => {
            let rd = c.reg(0)?;
            let rm = c.reg(1)?;
            if lo(rd as u8) && lo(rm as u8) && c.narrow_flags() {
                v.push(n1(0x4240 | (rm << 3) | rd));
            }
            v.push(dp_imm(14, s, rm, rd, 0));
        }
        "add" | "sub" | "adc" | "sbc" | "rsb" | "and" | "orr" | "eor" | "bic" | "orn" => encode_dp(c, &mut v)?,
        "addw" | "subw" => {
            let rd = c.reg(0)?;
            let (rn, k) = if ops.len() == 3 {
                (c.reg(1)?, c.imm(2)?)
            } else {
                (rd, c.imm(1)?)
            };
            if !(0..4096).contains(&k) {
                return err(i, "immediate out of range");
            }
            v.push(plain_imm(if m == "addw" { 0xf200 } else { 0xf2a0 }, rn, rd, k as u32));
        }
        "cmp" | "cmn" | "tst" | "teq" => {
            let rn = c.reg(0)?;
            let code = match m {
                "cmp" => 13,
                "cmn" => 8,
                "tst" => 0,
                _ => 4,
            };
            match ops.get(1) {
                Some(Opnd::Imm(k)) => {
                    let k = *k as u32;
                    if m == "cmp" && lo(rn as u8) && k < 256 {
                        v.push(n1(0x2800 | (rn << 8) | k));
                    }
                    if let Some(f) = modimm(k) {
                        v.push(dp_imm(code, true, rn, 15, f));
                    } else if let Some(f) = modimm(k.wrapping_neg()).filter(|_| m == "cmp" || m == "cmn") {
                        // cmp rn, #-k is cmn rn, #k
                        v.push(dp_imm(if m == "cmp" { 8 } else { 13 }, true, rn, 15, f));
                    }
                }
                Some(Opnd::Reg(rm)) => {
                    let rm = *rm as u32;
                    let sh = enc_shift(ops.get(2)).ok_or_else(|| format!("`{}`: bad shift", i.text))?;
                    if ops.len() == 2 {
                        if lo(rn as u8) && lo(rm as u8) {
                            let k = match m {
                                "cmp" => 10,
                                "cmn" => 11,
                                "tst" => 8,
                                _ => 99,
                            };
                            if k != 99 {
                                v.push(n1(0x4000 | (k << 6) | (rm << 3) | rn));
                            }
                        } else if m == "cmp" {
                            v.push(n1(0x4500 | ((rn >> 3) << 7) | (rm << 3) | (rn & 7)));
                        }
                    }
                    v.push(dp_shifted(code, true, rn, 15, rm, sh));
                }
                _ => return err(i, "bad operands"),
            }
        }
        "mul" => {
            let rd = c.reg(0)?;
            let (rn, rm) = if ops.len() == 3 {
                (c.reg(1)?, c.reg(2)?)
            } else {
                (rd, c.reg(1)?)
            };
            if lo(rd as u8) && lo(rn as u8) && lo(rm as u8) && c.narrow_flags() {
                if rd == rm {
                    v.push(n1(0x4340 | (rn << 3) | rd));
                } else if rd == rn {
                    v.push(n1(0x4340 | (rm << 3) | rd));
                }
            }
            if !s {
                // (multiplication commutes: GNU as writes `mul rd, rm` as `mul rd, rm, rd`)
                if ops.len() == 2 {
                    v.push(w(0xfb00 | rm, 0xf000 | (rd << 8) | rn));
                }
                v.push(w(0xfb00 | rn, 0xf000 | (rd << 8) | rm));
                if ops.len() == 3 && rn != rm {
                    v.push(w(0xfb00 | rm, 0xf000 | (rd << 8) | rn));
                }
            }
        }
        "mla" | "mls" => {
            let (rd, rn, rm, ra) = (c.reg(0)?, c.reg(1)?, c.reg(2)?, c.reg(3)?);
            v.push(w(
                0xfb00 | rn,
                (ra << 12) | (rd << 8) | (((m == "mls") as u32) << 4) | rm,
            ));
        }
        "smull" | "umull" | "smlal" | "umlal" | "umaal" => {
            let (lo_, hi, rn, rm) = (c.reg(0)?, c.reg(1)?, c.reg(2)?, c.reg(3)?);
            let base = match m {
                "smull" => 0xfb80,
                "umull" => 0xfba0,
                "smlal" => 0xfbc0,
                _ => 0xfbe0,
            };
            let op2 = if m == "umaal" { 0x60 } else { 0 };
            v.push(w(base | rn, (lo_ << 12) | (hi << 8) | op2 | rm));
        }
        "sdiv" | "udiv" => {
            let rd = c.reg(0)?;
            let (rn, rm) = if ops.len() == 3 {
                (c.reg(1)?, c.reg(2)?)
            } else {
                (rd, c.reg(1)?)
            };
            v.push(w(
                if m == "sdiv" { 0xfb90 } else { 0xfbb0 } | rn,
                0xf0f0 | (rd << 8) | rm,
            ));
        }
        "clz" | "rbit" | "rev" | "rev16" | "revsh" => {
            let (rd, rm) = (c.reg(0)?, c.reg(1)?);
            let narrow = match m {
                "rev" => Some(0xba00),
                "rev16" => Some(0xba40),
                "revsh" => Some(0xbac0),
                _ => None,
            };
            if let Some(n) = narrow
                && lo(rd as u8)
                && lo(rm as u8)
            {
                v.push(n1(n | (rm << 3) | rd));
            }
            let (a, b) = match m {
                "clz" => (0xfab0, 0xf080),
                "rbit" => (0xfa90, 0xf0a0),
                "rev" => (0xfa90, 0xf080),
                "rev16" => (0xfa90, 0xf090),
                _ => (0xfa90, 0xf0b0),
            };
            v.push(w(a | rm, b | (rd << 8) | rm));
        }
        "sxtb" | "sxth" | "uxtb" | "uxth" | "sxtab" | "sxtah" | "uxtab" | "uxtah" => {
            let acc = m.len() == 5;
            let rd = c.reg(0)?;
            let (rn, rm, k) = if acc {
                (c.reg(1)?, c.reg(2)?, 3)
            } else {
                (15, c.reg(1)?, 2)
            };
            let rot = match ops.get(k) {
                None => 0,
                Some(Opnd::Shift(ShiftKind::Ror, r)) if matches!(r, 0 | 8 | 16 | 24) => *r as u32,
                _ => return err(i, "bad rotation"),
            };
            if !acc && rot == 0 && lo(rd as u8) && lo(rm as u8) {
                let n = match m {
                    "sxth" => 0xb200,
                    "sxtb" => 0xb240,
                    "uxth" => 0xb280,
                    _ => 0xb2c0,
                };
                v.push(n1(n | (rm << 3) | rd));
            }
            let base = match &m[..4] {
                "sxth" | "sxta" if m.ends_with('h') => 0xfa00,
                "uxth" | "uxta" if m.ends_with('h') => 0xfa10,
                "sxtb" | "sxta" => 0xfa40,
                _ => 0xfa50,
            };
            v.push(w(base | rn, 0xf080 | (rd << 8) | ((rot / 8) << 4) | rm));
        }
        "ubfx" | "sbfx" => {
            let (rd, rn, lsb, wd) = (c.reg(0)?, c.reg(1)?, c.imm(2)?, c.imm(3)?);
            if !(0..32).contains(&lsb) || wd < 1 || lsb + wd > 32 {
                return err(i, "bad bit field");
            }
            let (lsb, wd) = (lsb as u32, wd as u32);
            v.push(w(
                if m == "ubfx" { 0xf3c0 } else { 0xf340 } | rn,
                ((lsb >> 2) << 12) | (rd << 8) | ((lsb & 3) << 6) | (wd - 1),
            ));
        }
        "bfi" | "bfc" => {
            let rd = c.reg(0)?;
            let (rn, k) = if m == "bfi" { (c.reg(1)?, 2) } else { (15, 1) };
            let (lsb, wd) = (c.imm(k)?, c.imm(k + 1)?);
            if !(0..32).contains(&lsb) || wd < 1 || lsb + wd > 32 {
                return err(i, "bad bit field");
            }
            let (lsb, msb) = (lsb as u32, (lsb + wd - 1) as u32);
            v.push(w(0xf360 | rn, ((lsb >> 2) << 12) | (rd << 8) | ((lsb & 3) << 6) | msb));
        }
        "ssat" | "usat" => {
            let rd = c.reg(0)?;
            let sat = c.imm(1)?;
            let rn = c.reg(2)?;
            let (sh, amt) = match ops.get(3) {
                None => (0, 0),
                Some(Opnd::Shift(ShiftKind::Lsl, n)) if *n < 32 => (0, *n as u32),
                Some(Opnd::Shift(ShiftKind::Asr, n)) if (1..32).contains(n) => (1, *n as u32),
                _ => return err(i, "bad shift"),
            };
            let field = if m == "ssat" {
                if !(1..=32).contains(&sat) {
                    return err(i, "saturation out of range");
                }
                sat as u32 - 1
            } else {
                if !(0..=31).contains(&sat) {
                    return err(i, "saturation out of range");
                }
                sat as u32
            };
            v.push(w(
                if m == "ssat" { 0xf300 } else { 0xf380 } | (sh << 5) | rn,
                ((amt >> 2) << 12) | (rd << 8) | ((amt & 3) << 6) | field,
            ));
        }
        "ldr" | "ldrb" | "ldrh" | "ldrsb" | "ldrsh" | "str" | "strb" | "strh" => encode_ldst(c, &mut v)?,
        "ldrd" | "strd" => {
            let (rt, rt2) = (c.reg(0)?, c.reg(1)?);
            if ops.len() != 3 || matches!(rt, 13 | 15) || matches!(rt2, 13 | 15) || (m == "ldrd" && rt == rt2) {
                return err(i, "invalid dual transfer operands");
            }
            let l = (m == "ldrd") as u32;
            match ops.get(2) {
                Some(Opnd::Mem {
                    rn,
                    off: MemOff::Imm(k),
                    pre,
                    wback,
                }) => {
                    if (*rn == 15 && (l == 0 || *wback)) || (*wback && (u32::from(*rn) == rt || u32::from(*rn) == rt2))
                    {
                        return err(i, "invalid dual transfer address");
                    }
                    let k = *k;
                    if k % 4 != 0 || !(-1020..=1020).contains(&k) {
                        return err(i, "offset out of range");
                    }
                    let u = (k >= 0) as u32;
                    let p = *pre as u32;
                    let wb = *wback as u32;
                    v.push(w(
                        0xe840 | (p << 8) | (u << 7) | (wb << 5) | (l << 4) | *rn as u32,
                        (rt << 12) | (rt2 << 8) | (k.unsigned_abs() as u32 / 4),
                    ));
                }
                Some(Opnd::Name(..)) if l == 1 => {
                    let tgt = c.target(2)?;
                    let base = c.pc.wrapping_add(4) & !3;
                    let off = tgt.wrapping_sub(base) as i32;
                    if off % 4 != 0 || !(-1020..=1020).contains(&off) {
                        return err(i, "literal out of range");
                    }
                    v.push(w(
                        0xe85f | (1 << 8) | (((off >= 0) as u32) << 7),
                        (rt << 12) | (rt2 << 8) | (off.unsigned_abs() / 4),
                    ));
                }
                _ => return err(i, "bad address"),
            }
        }
        "ldm" | "ldmdb" | "stm" | "stmdb" | "push" | "pop" => encode_multi(c, &mut v)?,
        "adr" => {
            let rd = c.reg(0)?;
            let tgt = c.target(1)?;
            let base = c.pc.wrapping_add(4) & !3;
            let off = tgt.wrapping_sub(base) as i32;
            if lo(rd as u8) && (0..=1020).contains(&off) && off % 4 == 0 {
                v.push(n1(0xa000 | (rd << 8) | (off as u32 / 4)));
            }
            if (0..4096).contains(&off) {
                v.push(plain_imm(0xf200, 15, rd, off as u32));
            } else if (-4095..0).contains(&off) {
                v.push(plain_imm(0xf2a0, 15, rd, off.unsigned_abs()));
            }
        }
        "ldrex" | "strex" | "ldrexb" | "ldrexh" | "strexb" | "strexh" | "clrex" => {
            return err(i, "exclusive access instructions are not modelled");
        }
        _ if vfp_mnem(m).is_some() => v.push(encode_vfp(c)?),
        _ => return err(i, "unknown instruction"),
    }
    Ok(v)
}

/// The encoding of an instruction of the floating-point unit (see `VFP`): the forms on
/// registers, which are those an `asm` statement of C with register operands is made of.
/// (In Thumb state they have no condition of their own: an IT block gives it.)
fn encode_vfp(c: &Ctx) -> Result<Enc, String> {
    use super::vfp::VReg;
    let i = c.i;
    let ops = c.ops();
    let (base, suffix) = match i.mnem.find('.') {
        Some(k) => (&i.mnem[..k], &i.mnem[k + 1..]),
        None => (i.mnem.as_str(), ""),
    };
    let vreg = |k: usize| match ops.get(k) {
        Some(Opnd::VReg(r)) => Ok(*r),
        _ => err(i, &format!("operand {} must be a floating-point register", k + 1)),
    };
    // A register in the fields (4 bits at `at`, 1 bit at `bit`) of an encoding.
    let field = |r: VReg, at: u32, bit: u32| match r {
        VReg::S(n) => ((n as u32 >> 1) << at) | ((n as u32 & 1) << bit),
        VReg::D(n) => ((n as u32 & 15) << at) | ((n as u32 >> 4) << bit),
    };
    let (d, n, m) = (
        |r: VReg| field(r, 12, 22),
        |r: VReg| field(r, 16, 7),
        |r: VReg| field(r, 0, 5),
    );
    // The registers have the format the suffix names.
    let sized = |r: VReg, fmt: &str| match (r, fmt) {
        (VReg::S(_), "f32" | "s32" | "u32") | (VReg::D(_), "f64") => Ok(r),
        _ => err(i, &format!("`{r}` is not a register of format {fmt}")),
    };
    let sz = |fmt: &str| ((fmt == "f64") as u32) << 8;
    let count = |k: usize| {
        if ops.len() == k {
            Ok(())
        } else {
            err(i, &format!("{k} operands are expected"))
        }
    };
    let arith = |op: u32| -> Result<u32, String> {
        count(3)?;
        if !matches!(suffix, "f32" | "f64") {
            return err(i, "a format (.f32 or .f64) is expected");
        }
        let (vd, vn, vm) = (
            sized(vreg(0)?, suffix)?,
            sized(vreg(1)?, suffix)?,
            sized(vreg(2)?, suffix)?,
        );
        Ok(op | sz(suffix) | d(vd) | n(vn) | m(vm))
    };
    let unary = |op: u32| -> Result<u32, String> {
        count(2)?;
        if !matches!(suffix, "f32" | "f64") {
            return err(i, "a format (.f32 or .f64) is expected");
        }
        let (vd, vm) = (sized(vreg(0)?, suffix)?, sized(vreg(1)?, suffix)?);
        Ok(op | sz(suffix) | d(vd) | m(vm))
    };
    // Conversions: the format of the result, then the operand's.
    let formats = || match suffix.split_once('.') {
        Some(f) => Ok(f),
        None => err(i, "two formats (.s32.f32 and the like) are expected"),
    };
    let to_int = |op: u32| -> Result<u32, String> {
        count(2)?;
        let (to, from) = formats()?;
        if !matches!(to, "s32" | "u32") || !matches!(from, "f32" | "f64") {
            return err(i, "a conversion to a 32-bit integer is expected");
        }
        let (vd, vm) = (sized(vreg(0)?, to)?, sized(vreg(1)?, from)?);
        Ok(op | sz(from) | d(vd) | m(vm))
    };
    let word = match base {
        "vmla" => arith(0xee00_0a00)?,
        "vmls" => arith(0xee00_0a40)?,
        "vnmls" => arith(0xee10_0a00)?,
        "vnmla" => arith(0xee10_0a40)?,
        "vmul" => arith(0xee20_0a00)?,
        "vnmul" => arith(0xee20_0a40)?,
        "vadd" => arith(0xee30_0a00)?,
        "vsub" => arith(0xee30_0a40)?,
        "vdiv" => arith(0xee80_0a00)?,
        "vfnms" => arith(0xee90_0a00)?,
        "vfnma" => arith(0xee90_0a40)?,
        "vfma" => arith(0xeea0_0a00)?,
        "vfms" => arith(0xeea0_0a40)?,
        "vmaxnm" => arith(0xfe80_0a00)?,
        "vminnm" => arith(0xfe80_0a40)?,
        "vabs" => unary(0xeeb0_0ac0)?,
        "vneg" => unary(0xeeb1_0a40)?,
        "vsqrt" => unary(0xeeb1_0ac0)?,
        "vrintr" => unary(0xeeb6_0a40)?,
        "vrintz" => unary(0xeeb6_0ac0)?,
        "vrintx" => unary(0xeeb7_0a40)?,
        "vrinta" => unary(0xfeb8_0a40)?,
        "vrintn" => unary(0xfeb9_0a40)?,
        "vrintp" => unary(0xfeba_0a40)?,
        "vrintm" => unary(0xfebb_0a40)?,
        "vmov" if !suffix.is_empty() => unary(0xeeb0_0a40)?,
        // Between a core register and a single-precision one.
        "vmov" => {
            count(2)?;
            match (ops.first(), ops.get(1)) {
                (Some(Opnd::Reg(rt)), Some(Opnd::VReg(s @ VReg::S(_)))) if *rt < 13 => {
                    0xee10_0a10 | n(*s) | (*rt as u32) << 12
                }
                (Some(Opnd::VReg(s @ VReg::S(_))), Some(Opnd::Reg(rt))) if *rt < 13 => {
                    0xee00_0a10 | n(*s) | (*rt as u32) << 12
                }
                _ => return err(i, "this form of vmov is not modelled"),
            }
        }
        "vcmp" | "vcmpe" => {
            count(2)?;
            if !matches!(suffix, "f32" | "f64") {
                return err(i, "a format (.f32 or .f64) is expected");
            }
            let e = ((base == "vcmpe") as u32) << 7;
            let vd = sized(vreg(0)?, suffix)?;
            match ops.get(1) {
                Some(Opnd::Imm(0)) => 0xeeb5_0a40 | e | sz(suffix) | d(vd),
                _ => 0xeeb4_0a40 | e | sz(suffix) | d(vd) | m(sized(vreg(1)?, suffix)?),
            }
        }
        "vmrs" => match ops {
            [Opnd::Name(a, 0), Opnd::Name(b, 0)]
                if a.eq_ignore_ascii_case("apsr_nzcv") && b.eq_ignore_ascii_case("fpscr") =>
            {
                0xeef1_fa10
            }
            _ => return err(i, "only `vmrs APSR_nzcv, fpscr` is modelled"),
        },
        // To an integer: rounding toward zero, or in the mode of the FPSCR (`vcvtr`).
        "vcvt" | "vcvtr" if matches!(formats()?.0, "s32" | "u32") => {
            let signed = ((formats()?.0 == "s32") as u32) << 16;
            let zero = ((base == "vcvt") as u32) << 7;
            to_int(0xeebc_0a40 | signed | zero)?
        }
        "vcvta" | "vcvtn" | "vcvtp" | "vcvtm" => {
            let mode = match base {
                "vcvta" => 0,
                "vcvtn" => 1,
                "vcvtp" => 2,
                _ => 3,
            };
            let signed = ((formats()?.0 == "s32") as u32) << 7;
            to_int(0xfebc_0a40 | mode << 16 | signed)?
        }
        "vcvt" => {
            count(2)?;
            let (to, from) = formats()?;
            let (vd, vm) = (sized(vreg(0)?, to)?, sized(vreg(1)?, from)?);
            match (to, from) {
                ("f32" | "f64", "s32" | "u32") => 0xeeb8_0a40 | ((from == "s32") as u32) << 7 | sz(to) | d(vd) | m(vm),
                ("f64", "f32") | ("f32", "f64") => 0xeeb7_0ac0 | sz(from) | d(vd) | m(vm),
                _ => return err(i, "this conversion is not modelled"),
            }
        }
        _ => return err(i, "this floating-point instruction is not modelled"),
    };
    Ok(vec![(word >> 16) as u16, word as u16])
}

fn bw(off: i32, b: bool) -> Enc {
    let o = off as u32;
    let s = (o >> 24) & 1;
    let i1 = (o >> 23) & 1;
    let i2 = (o >> 22) & 1;
    let j1 = (i1 ^ 1) ^ s;
    let j2 = (i2 ^ 1) ^ s;
    vec![
        (0xf000 | (s << 10) | ((o >> 12) & 0x3ff)) as u16,
        ((if b { 0x9000 } else { 0xd000 }) | (j1 << 13) | (j2 << 11) | ((o >> 1) & 0x7ff)) as u16,
    ]
}

pub fn barrier_option(n: &str) -> Option<u32> {
    Some(match n.to_ascii_lowercase().as_str() {
        "sy" => 15,
        "st" => 14,
        "ld" => 13,
        "ish" => 11,
        "ishst" => 10,
        "ishld" => 9,
        "nsh" => 7,
        "nshst" => 6,
        "nshld" => 5,
        "osh" => 3,
        "oshst" => 2,
        "oshld" => 1,
        _ => return None,
    })
}

/// SYSm value of an M-profile special register.
pub fn sysreg(n: &str) -> Option<u32> {
    let n = n.to_ascii_lowercase();
    let (base, ns) = match n.strip_suffix("_ns") {
        Some(b) => (b, 0x80),
        None => (n.as_str(), 0),
    };
    let v = match base {
        "apsr" | "apsr_nzcvq" | "apsr_nzcvqg" | "apsr_g" => 0,
        "iapsr" => 1,
        "eapsr" => 2,
        "xpsr" | "psr" => 3,
        "ipsr" => 5,
        "epsr" => 6,
        "iepsr" => 7,
        "msp" => 8,
        "psp" => 9,
        "msplim" => 10,
        "psplim" => 11,
        "primask" => 16,
        "basepri" => 17,
        "basepri_max" => 18,
        "faultmask" => 19,
        "control" => 20,
        "sp" if ns != 0 => return Some(0x98),
        _ => return None,
    };
    Some(v | ns)
}

/// Name of a special register for its SYSm value.
pub fn sysreg_name(sysm: u32) -> Option<String> {
    let base = match sysm & 0x7f {
        0 => "apsr",
        1 => "iapsr",
        2 => "eapsr",
        3 => "xpsr",
        5 => "ipsr",
        6 => "epsr",
        7 => "iepsr",
        8 => "msp",
        9 => "psp",
        10 => "msplim",
        11 => "psplim",
        16 => "primask",
        17 => "basepri",
        18 => "basepri_max",
        19 => "faultmask",
        20 => "control",
        0x18 if sysm & 0x80 != 0 => return Some("sp_ns".into()),
        _ => return None,
    };
    Some(if sysm & 0x80 != 0 {
        format!("{base}_ns")
    } else {
        base.to_string()
    })
}

fn encode_mov(c: &Ctx, v: &mut Vec<Enc>) -> Result<(), String> {
    let i = c.i;
    let ops = c.ops();
    let s = i.s;
    let rd = c.reg(0)?;
    let mvn = i.mnem == "mvn";
    match ops.get(1) {
        Some(Opnd::Imm(k)) => {
            let k = *k as u32;
            if !mvn && lo(rd as u8) && k < 256 && c.narrow_flags() {
                v.push(vec![(0x2000 | (rd << 8) | k) as u16]);
            }
            let code = if mvn { 3 } else { 2 };
            if let Some(f) = modimm(k) {
                v.push(dp_imm(code, s, 15, rd, f));
            }
            if !s {
                if let Some(f) = modimm(!k) {
                    // mov rd, #~k is mvn rd, #k (and the other way round)
                    v.push(dp_imm(if mvn { 2 } else { 3 }, false, 15, rd, f));
                }
                let kk = if mvn { !k } else { k };
                if kk < 65536 {
                    v.push(plain_imm(0xf240 | (kk >> 12), 0, rd, kk & 0xfff));
                }
            } else if let Some(f) = modimm(!k) {
                v.push(dp_imm(if mvn { 2 } else { 3 }, true, 15, rd, f));
            }
        }
        Some(Opnd::Reg(rm)) => {
            let rm = *rm as u32;
            let sh = ops.get(2);
            if mvn {
                let shb = enc_shift(sh).ok_or_else(|| format!("`{}`: bad shift", i.text))?;
                if sh.is_none() && lo(rd as u8) && lo(rm as u8) && c.narrow_flags() {
                    v.push(vec![(0x43c0 | (rm << 3) | rd) as u16]);
                }
                v.push(dp_shifted(3, s, 15, rd, rm, shb));
                return Ok(());
            }
            if let Some(Opnd::Reg(rs)) = sh {
                // `mov rd, rm, lsl rs` is not Thumb; refuse.
                let _ = rs;
                return err(i, "register-controlled shift operand");
            }
            match sh {
                None => {
                    if !s {
                        v.push(vec![(0x4600 | ((rd >> 3) << 7) | (rm << 3) | (rd & 7)) as u16]);
                    } else if lo(rd as u8) && lo(rm as u8) && !c.in_it {
                        v.push(vec![((rm << 3) | rd) as u16]);
                    }
                    v.push(dp_shifted(2, s, 15, rd, rm, (0, 0)));
                }
                Some(o) => {
                    let shb = enc_shift(Some(o)).ok_or_else(|| format!("`{}`: bad shift", i.text))?;
                    if let Opnd::Shift(k, n) = o
                        && lo(rd as u8)
                        && lo(rm as u8)
                        && c.narrow_flags()
                        && *k != ShiftKind::Ror
                        && *n > 0
                    {
                        let op = match k {
                            ShiftKind::Lsl => 0,
                            ShiftKind::Lsr => 0x800,
                            _ => 0x1000,
                        };
                        v.push(vec![(op | (((*n as u32) & 31) << 6) | (rm << 3) | rd) as u16]);
                    }
                    v.push(dp_shifted(2, s, 15, rd, rm, shb));
                }
            }
        }
        _ => return err(i, "bad operands"),
    }
    Ok(())
}

fn encode_shift(c: &Ctx, v: &mut Vec<Enc>) -> Result<(), String> {
    let i = c.i;
    let ops = c.ops();
    let s = i.s;
    let m = i.mnem.as_str();
    let rd = c.reg(0)?;
    if m == "rrx" {
        let rm = c.reg(1)?;
        v.push(dp_shifted(2, s, 15, rd, rm, (3, 0)));
        return Ok(());
    }
    let kind = match m {
        "lsl" => ShiftKind::Lsl,
        "lsr" => ShiftKind::Lsr,
        "asr" => ShiftKind::Asr,
        _ => ShiftKind::Ror,
    };
    // Forms: op rd, rm, #n | op rd, rn, rm | op rdn, rm | op rdn, #n
    let (rn, last) = match (ops.get(1), ops.get(2)) {
        (Some(Opnd::Reg(r)), Some(x)) => (*r as u32, x.clone()),
        (Some(x), None) => (rd, x.clone()),
        _ => return err(i, "bad operands"),
    };
    match last {
        Opnd::Imm(n) => {
            if !(0..=32).contains(&n) {
                return err(i, "shift out of range");
            }
            let n = n as u32;
            if n == 0 && kind != ShiftKind::Lsl {
                return err(i, "shift out of range");
            }
            if kind == ShiftKind::Lsl && n == 32 || kind == ShiftKind::Ror && n == 32 {
                return err(i, "shift out of range");
            }
            if kind != ShiftKind::Ror && lo(rd as u8) && lo(rn as u8) && c.narrow_flags() {
                let op = match kind {
                    ShiftKind::Lsl => 0,
                    ShiftKind::Lsr => 0x800,
                    _ => 0x1000,
                };
                v.push(vec![(op | ((n & 31) << 6) | (rn << 3) | rd) as u16]);
            }
            v.push(dp_shifted(2, s, 15, rd, rn, (shift_bits(kind), n & 31)));
        }
        Opnd::Reg(rm) => {
            let rm = rm as u32;
            if rd == rn && lo(rd as u8) && lo(rm as u8) && c.narrow_flags() {
                let op = match kind {
                    ShiftKind::Lsl => 2,
                    ShiftKind::Lsr => 3,
                    ShiftKind::Asr => 4,
                    ShiftKind::Ror => 7,
                };
                v.push(vec![(0x4000 | (op << 6) | (rm << 3) | rd) as u16]);
            }
            v.push(vec![
                (0xfa00 | (shift_bits(kind) << 5) | ((s as u32) << 4) | rn) as u16,
                (0xf000 | (rd << 8) | rm) as u16,
            ]);
        }
        _ => return err(i, "bad operands"),
    }
    Ok(())
}

fn encode_dp(c: &Ctx, v: &mut Vec<Enc>) -> Result<(), String> {
    let i = c.i;
    let ops = c.ops();
    let s = i.s;
    let m = i.mnem.as_str();
    let code = dp_code(m).unwrap();
    let rd = c.reg(0)?;
    // Two-operand forms: op rdn, x [, shift]
    let (rn, k) = match ops.get(1) {
        Some(Opnd::Reg(r)) if ops.len() >= 3 && !matches!(ops.get(2), Some(Opnd::Shift(..) | Opnd::Rrx)) => {
            (*r as u32, 2)
        }
        _ => (rd, 1),
    };
    let three = k == 2;
    match ops.get(k) {
        Some(Opnd::Imm(imm)) => {
            let imm = *imm;
            let u = imm as u32;
            // 16-bit forms
            if (m == "add" || m == "sub") && lo(rd as u8) && lo(rn as u8) && c.narrow_flags() {
                if (0..8).contains(&imm) && (three || imm < 8) && (rd != rn || three) {
                    v.push(vec![
                        (if m == "add" { 0x1c00 } else { 0x1e00 } | (u << 6) | (rn << 3) | rd) as u16,
                    ]);
                }
                if rd == rn && (0..256).contains(&imm) {
                    v.push(vec![(if m == "add" { 0x3000 } else { 0x3800 } | (rd << 8) | u) as u16]);
                }
                if rd == rn && (0..8).contains(&imm) && !three {
                    v.push(vec![
                        (if m == "add" { 0x1c00 } else { 0x1e00 } | (u << 6) | (rn << 3) | rd) as u16,
                    ]);
                }
            }
            if (m == "add" || m == "sub") && imm < 0 && lo(rd as u8) && lo(rn as u8) && c.narrow_flags() {
                // add rd, rn, #-k is sub rd, rn, #k (and the other way round)
                let k = imm.unsigned_abs() as u32;
                let (b3, b8) = if m == "add" { (0x1e00, 0x3800) } else { (0x1c00, 0x3000) };
                if k < 8 && (three || rd != rn) {
                    v.push(vec![(b3 | (k << 6) | (rn << 3) | rd) as u16]);
                }
                if rd == rn && k < 256 {
                    v.push(vec![(b8 | (rd << 8) | k) as u16]);
                }
            }
            if m == "rsb" && imm == 0 && lo(rd as u8) && lo(rn as u8) && c.narrow_flags() {
                v.push(vec![(0x4240 | (rn << 3) | rd) as u16]);
            }
            if (m == "add" || m == "sub") && rn == 13 && !s {
                if m == "add" && rd == 13 && (0..=508).contains(&imm) && imm % 4 == 0 {
                    v.push(vec![(0xb000 | (u / 4)) as u16]);
                }
                if m == "sub" && rd == 13 && (0..=508).contains(&imm) && imm % 4 == 0 {
                    v.push(vec![(0xb080 | (u / 4)) as u16]);
                }
                if m == "add" && lo(rd as u8) && (0..=1020).contains(&imm) && imm % 4 == 0 {
                    v.push(vec![(0xa800 | (rd << 8) | (u / 4)) as u16]);
                }
            }
            if let Some(f) = modimm(u) {
                v.push(dp_imm(code, s, rn, rd, f));
            }
            // add rd, rn, #-k is sub rd, rn, #k
            let alt = match m {
                "add" => Some(13),
                "sub" => Some(8),
                "and" => Some(1),
                "bic" => Some(0),
                "orr" => Some(3),
                "orn" => Some(2),
                "adc" => Some(11),
                "sbc" => Some(10),
                _ => None,
            };
            if let Some(alt) = alt {
                let ak = match m {
                    "add" | "sub" => u.wrapping_neg(),
                    _ => !u,
                };
                if let Some(f) = modimm(ak) {
                    v.push(dp_imm(alt, s, rn, rd, f));
                }
            }
            if (m == "add" || m == "sub") && !s && (0..4096).contains(&imm) {
                v.push(plain_imm(if m == "add" { 0xf200 } else { 0xf2a0 }, rn, rd, u));
            }
            if (m == "add" || m == "sub") && !s && (-4095..0).contains(&imm) {
                v.push(plain_imm(
                    if m == "add" { 0xf2a0 } else { 0xf200 },
                    rn,
                    rd,
                    imm.unsigned_abs() as u32,
                ));
            }
            if v.is_empty() {
                return err(i, "immediate cannot be encoded");
            }
        }
        Some(Opnd::Reg(rm)) => {
            let rm = *rm as u32;
            let sh = ops.get(k + 1);
            let shb = enc_shift(sh).ok_or_else(|| format!("`{}`: bad shift", i.text))?;
            if sh.is_none() {
                if (m == "add" || m == "sub") && lo(rd as u8) && lo(rn as u8) && lo(rm as u8) && c.narrow_flags() {
                    v.push(vec![
                        (if m == "add" { 0x1800 } else { 0x1a00 } | (rm << 6) | (rn << 3) | rd) as u16,
                    ]);
                }
                if m == "add" && !s && (rd == rn || rd == rm) {
                    let other = if rd == rn { rm } else { rn };
                    if !(lo(rd as u8) && lo(other as u8)) || c.t.thumb2 || true {
                        v.push(vec![(0x4400 | ((rd >> 3) << 7) | (other << 3) | (rd & 7)) as u16]);
                    }
                }
                let narrow_op = match m {
                    "and" => Some(0),
                    "eor" => Some(1),
                    "adc" => Some(5),
                    "sbc" => Some(6),
                    "orr" => Some(12),
                    "bic" => Some(14),
                    _ => None,
                };
                if let Some(op) = narrow_op
                    && lo(rd as u8)
                    && lo(rm as u8)
                    && lo(rn as u8)
                    && c.narrow_flags()
                {
                    if rd == rn {
                        v.push(vec![(0x4000 | (op << 6) | (rm << 3) | rd) as u16]);
                    } else if rd == rm && matches!(m, "and" | "eor" | "orr" | "adc") {
                        v.push(vec![(0x4000 | (op << 6) | (rn << 3) | rd) as u16]);
                    }
                }
            }
            v.push(dp_shifted(code, s, rn, rd, rm, shb));
            if m == "add" && !s && rd == rn && rd == 13 && sh.is_none() {
                // add sp, rm
                v.insert(0, vec![(0x4485 | (rm << 3)) as u16]);
            }
        }
        _ => return err(i, "bad operands"),
    }
    Ok(())
}

fn ldst_codes(m: &str) -> (Option<u32>, Option<u32>, Option<u32>, u32, u32, u32) {
    // (16-bit imm base, imm scale shift, 16-bit reg base, 32-bit imm12 hw1, 32-bit imm8/reg hw1, size)
    match m {
        "str" => (Some(0x6000), Some(2), Some(0x5000), 0xf8c0, 0xf840, 4),
        "strb" => (Some(0x7000), Some(0), Some(0x5400), 0xf880, 0xf800, 1),
        "strh" => (Some(0x8000), Some(1), Some(0x5200), 0xf8a0, 0xf820, 2),
        "ldr" => (Some(0x6800), Some(2), Some(0x5800), 0xf8d0, 0xf850, 4),
        "ldrb" => (Some(0x7800), Some(0), Some(0x5c00), 0xf890, 0xf810, 1),
        "ldrh" => (Some(0x8800), Some(1), Some(0x5a00), 0xf8b0, 0xf830, 2),
        "ldrsb" => (None, None, Some(0x5600), 0xf990, 0xf910, 1),
        _ => (None, None, Some(0x5e00), 0xf9b0, 0xf930, 2),
    }
}

fn encode_ldst(c: &Ctx, v: &mut Vec<Enc>) -> Result<(), String> {
    let i = c.i;
    let ops = c.ops();
    let m = i.mnem.as_str();
    let rt = c.reg(0)?;
    let load = m.starts_with("ldr");
    let (n16, scale, r16, w12, w8, size) = ldst_codes(m);
    match ops.get(1) {
        Some(Opnd::Lit(val)) if m == "ldr" => {
            // Prefer a move when the value fits one (as GNU as does on Thumb-2: `mov`,
            // `mvn`, or `movw` of 16 bits).
            if val.sym.is_none() && c.t.thumb2 {
                let k = val.add as u32;
                // (No move into PC: `mov` / `mvn` of an immediate to PC is UNPREDICTABLE,
                // and GNU as loads PC from the pool whatever the value.)
                if let Some(f) = modimm(k).filter(|_| rt != 15) {
                    v.push(dp_imm(2, false, 15, rt, f));
                } else if let Some(f) = modimm(!k).filter(|_| rt != 15) {
                    v.push(dp_imm(3, false, 15, rt, f));
                } else if k <= 0xffff && rt != 13 && rt != 15 {
                    // (not into SP or PC, which GNU as loads from the pool whatever the value)
                    v.push(vec![
                        (0xf240 | (((k >> 11) & 1) << 10) | (k >> 12)) as u16,
                        ((((k >> 8) & 7) << 12) | (rt << 8) | (k & 0xff)) as u16,
                    ]);
                }
            }
            let Some(tgt) = c.lit else {
                return err(i, "no literal pool");
            };
            lit_load(c, rt, tgt, v)?;
        }
        Some(Opnd::Name(..)) if load => {
            let tgt = c.target(1)?;
            lit_load_any(c, m, rt, tgt, v)?;
        }
        Some(Opnd::Mem { rn, off, pre, wback }) => {
            let rn = *rn as u32;
            match off {
                MemOff::Imm(k) => {
                    let k = *k;
                    if *pre && !*wback {
                        if let (Some(n16), Some(sc)) = (n16, scale)
                            && lo(rt as u8)
                            && lo(rn as u8)
                            && k >= 0
                            && k % (1 << sc) == 0
                            && k >> sc < 32
                        {
                            v.push(vec![(n16 | (((k >> sc) as u32) << 6) | (rn << 3) | rt) as u16]);
                        }
                        if rn == 13 && size == 4 && lo(rt as u8) && (0..=1020).contains(&k) && k % 4 == 0 {
                            v.push(vec![
                                (if load { 0x9800 } else { 0x9000 } | (rt << 8) | (k as u32 / 4)) as u16,
                            ]);
                        }
                        if rn == 15 && load {
                            let base = c.pc.wrapping_add(4) & !3;
                            return lit_load_any(c, m, rt, base.wrapping_add(k as u32), v);
                        }
                        if (0..4096).contains(&k) {
                            v.push(vec![(w12 | rn) as u16, ((rt << 12) | k as u32) as u16]);
                        }
                        if (-255..0).contains(&k) {
                            v.push(vec![
                                (w8 | rn) as u16,
                                ((rt << 12) | 0xc00 | k.unsigned_abs() as u32) as u16,
                            ]);
                        }
                    } else {
                        if !(-255..=255).contains(&k) {
                            return err(i, "offset out of range");
                        }
                        let p = *pre as u32;
                        let u = (k >= 0) as u32;
                        let wb = *wback as u32;
                        if rn == 13 && k == -4 && p == 1 && wb == 1 && !load && size == 4 {
                            // push {rt}: gas prefers it only for... keep both
                        }
                        v.push(vec![
                            (w8 | rn) as u16,
                            ((rt << 12) | 0x800 | (p << 10) | (u << 9) | (wb << 8) | k.unsigned_abs() as u32) as u16,
                        ]);
                    }
                }
                MemOff::Reg { rm, sub, lsl } => {
                    if *sub || !*pre || *wback {
                        return err(i, "register offset form not available in Thumb");
                    }
                    let rm = *rm as u32;
                    if *lsl == 0
                        && let Some(r16) = r16
                        && lo(rt as u8)
                        && lo(rn as u8)
                        && lo(rm as u8)
                    {
                        v.push(vec![(r16 | (rm << 6) | (rn << 3) | rt) as u16]);
                    }
                    v.push(vec![(w8 | rn) as u16, ((rt << 12) | ((*lsl as u32) << 4) | rm) as u16]);
                }
            }
        }
        _ => return err(i, "bad address"),
    }
    if v.is_empty() {
        return err(i, "offset cannot be encoded");
    }
    Ok(())
}

fn lit_load_any(c: &Ctx, m: &str, rt: u32, tgt: u32, v: &mut Vec<Enc>) -> Result<(), String> {
    if m == "ldr" {
        return lit_load(c, rt, tgt, v);
    }
    let (_, _, _, w12, _, _) = ldst_codes(m);
    let base = c.pc.wrapping_add(4) & !3;
    let off = tgt.wrapping_sub(base) as i32;
    if !(-4095..=4095).contains(&off) {
        return err(c.i, "literal out of range");
    }
    let hw1 = (w12 & !0x80) | 15 | if off >= 0 { 0x80 } else { 0 };
    v.push(vec![hw1 as u16, ((rt << 12) | off.unsigned_abs()) as u16]);
    Ok(())
}

fn lit_load(c: &Ctx, rt: u32, tgt: u32, v: &mut Vec<Enc>) -> Result<(), String> {
    let base = c.pc.wrapping_add(4) & !3;
    let off = tgt.wrapping_sub(base) as i32;
    if lo(rt as u8) && (0..=1020).contains(&off) && off % 4 == 0 {
        v.push(vec![(0x4800 | (rt << 8) | (off as u32 / 4)) as u16]);
    }
    if (-4095..=4095).contains(&off) {
        v.push(vec![
            (0xf85f | if off >= 0 { 0x80 } else { 0 }) as u16,
            ((rt << 12) | off.unsigned_abs()) as u16,
        ]);
    }
    if v.is_empty() {
        return err(c.i, "literal out of range");
    }
    Ok(())
}

/// The instructions that load or store several registers: `ldm` (`ldmia`, `ldmfd`), `ldmdb`
/// (`ldmea`), `stm` (`stmia`, `stmea`), `stmdb` (`stmfd`), `push` and `pop`.
///
/// The first encoding is the one GNU as makes of the statement, and what GNU as refuses is
/// refused (see [`multi_as`]).  Where the statement names no width, the encodings GNU as
/// makes of it with `.n` and with `.w` follow: the same operation, in the other width.
fn encode_multi(c: &Ctx, v: &mut Vec<Enc>) -> Result<(), String> {
    let i = c.i;
    let ops = c.ops();
    let m = i.mnem.as_str();
    let (rn, wback, list) = match m {
        "push" | "pop" => match ops {
            [Opnd::List(l)] => (13u32, true, *l as u32),
            _ => return err(i, "register list expected"),
        },
        _ => {
            let (rn, wb) = match ops.first() {
                Some(Opnd::Reg(r)) => (*r as u32, false),
                Some(Opnd::RegWb(r)) => (*r as u32, true),
                _ => return err(i, "base register expected"),
            };
            match ops {
                [_, Opnd::List(l)] => (rn, wb, *l as u32),
                _ => return err(i, "register list expected"),
            }
        }
    };
    v.push(multi_as(m, rn, wback, list, i.wide, c.t).or_else(|why| err(i, why))?);
    if i.wide.is_none() && c.t.syntax == Syntax::Unified {
        for wide in [false, true] {
            if let Ok(e) = multi_as(m, rn, wback, list, Some(wide), c.t)
                && !v.contains(&e)
            {
                v.push(e);
            }
        }
    }
    Ok(())
}

/// What GNU as makes of a load or store of the registers `list` at the base `rn`, written
/// with `!` (`wback`) or without and with the width suffix `wide`: one encoding, or an error
/// where GNU as has one.  Every case is from GNU as 2.47 (`do_t_ldmstm`, `do_t_push_pop` and
/// `encode_thumb2_multi` of its `tc-arm.c`) and compared with it in `tests/asm_roundtrip.rs`.
///
/// In the unified syntax:
/// - `push`, `pop`, and `stmdb sp!` / `ldmia sp!`, which are the same: the 16-bit `push` /
///   `pop` when the list has r0-r7 and LR (`push`) or PC (`pop`) only;
/// - `ldmia` / `stmia` of one register without `!`: the 16-bit `ldr` / `str rt, [rn]` for low
///   registers, and `ldr` / `str rt, [sp]`;
/// - `ldmia` / `stmia` of low registers at a low base: the 16-bit instruction, which for a
///   store always writes the base back and for a load writes it back when it is not loaded,
///   so only when the statement says the same;
/// - anything else is 32 bits wide (ARMv7-M): the list may not have SP, nor the base when
///   it is written back; a load may have PC or LR but not both, a store no PC; and of one
///   register it is not `ldm` / `stm`, which need two, but the `ldr` / `str` that does the
///   same (`ldr rt, [rn], #4` for `ldmia rn!, {rt}`, `str rt, [rn, #-4]!` for `stmdb`).
///
/// In the older syntax only the 16-bit `ldmia` / `stmia` / `push` / `pop` exist, and `ldmia`
/// / `stmia` write the base back as the instruction does, whatever the statement says (GNU
/// as warns).
///
/// Stricter than GNU as in two places, both where the statement has no meaning to compare:
/// a 16-bit `stmia` whose base is in the list and is not its lowest register stores an
/// UNKNOWN value (GNU as warns), and `ldmia sp, {rt}` / `stmia sp, {rt}` of a high register
/// comes out of GNU as 2.47 as another instruction altogether (`stmia sp, {r8}` as `ldr r0,
/// [sp]`).
pub(super) fn multi_as(
    m: &str,
    rn: u32,
    wback: bool,
    list: u32,
    wide: Option<bool>,
    t: Target,
) -> Result<Enc, &'static str> {
    let load = matches!(m, "ldm" | "ldmdb" | "pop");
    let before = matches!(m, "ldmdb" | "stmdb" | "push");
    let low = list & !0xff == 0;
    let single = list.count_ones() == 1;
    let rt = list.trailing_zeros();
    let in_list = list >> rn & 1 != 0;
    let h = |x: u32| -> Result<Enc, &'static str> { Ok(vec![x as u16]) };
    // (a 16-bit `stm` stores the base's old value only when it is the first stored)
    let unknown = !load && in_list && list & ((1 << rn) - 1) != 0;
    // The higher register a 16-bit `push` / `pop` can have.
    let extra: u32 = if load { 1 << 15 } else { 1 << 14 };
    if list == 0 || list > 0xffff || rn > 15 {
        return Err("bad register list");
    }
    if matches!(m, "ldmdb" | "stmdb") && !t.thumb2 {
        // (ARMv6-M has `push` for `stmdb sp!`, but not the name)
        return Err("no encoding for this target");
    }
    if t.syntax == Syntax::Divided {
        return match m {
            "push" | "pop" if list & !(0xff | extra) == 0 => {
                h(if load { 0xbc00 } else { 0xb400 } | ((list & extra != 0) as u32) << 8 | list & 0xff)
            }
            "push" | "pop" => Err("push and pop take r0-r7 and lr (push) or pc (pop) only here"),
            "ldm" | "stm" if rn < 8 && low && unknown => Err("the value stored for the base register is unknown"),
            "ldm" | "stm" if rn < 8 && low => h(if load { 0xc800 } else { 0xc000 } | rn << 8 | list),
            "ldm" | "stm" => Err("the base and the registers must be r0-r7 here"),
            _ => Err("not an instruction of the older syntax"),
        };
    }
    if rn == 15 {
        return Err("pc cannot be the base register");
    }
    let narrow = wide != Some(true);
    if m == "push" || m == "pop" || (rn == 13 && wback && matches!(m, "stmdb" | "ldm")) {
        if narrow && list & !(0xff | extra) == 0 {
            return h(if load { 0xbc00 } else { 0xb400 } | ((list & extra != 0) as u32) << 8 | list & 0xff);
        }
        return multi_wide(load, !load, 13, true, list, wide, t);
    }
    if rn == 13 {
        if !wback && !before && single {
            // (GNU as takes this form whatever the width asked for, and shifts any register's
            // number into the encoding)
            if rt > 7 {
                return Err("GNU as assembles this to another instruction: write `ldr` or `str`");
            }
            if !narrow {
                return Err("no encoding of the width asked for");
            }
            return h(if load { 0x9800 } else { 0x9000 } | rt << 8);
        }
    } else if narrow && !before && rn < 8 && low {
        if !wback && single {
            return h(if load { 0x6800 } else { 0x6000 } | rn << 3 | rt);
        }
        // (the 16-bit instruction writes the base back, but for a load of the base)
        let as_written = if load { wback != in_list } else { wback };
        if as_written {
            if unknown {
                return Err("the value stored for the base register is unknown");
            }
            return h(if load { 0xc800 } else { 0xc000 } | rn << 8 | list);
        }
    }
    multi_wide(load, before, rn, wback, list, wide, t)
}

/// The 32-bit encoding of a load or store of several registers (LDM / STM encoding T2, LDMDB
/// / STMDB encoding T1; of one register LDR / STR encodings T3 and T4), with the conditions
/// under which the instruction is not UNPREDICTABLE.
fn multi_wide(
    load: bool,
    before: bool,
    rn: u32,
    wback: bool,
    list: u32,
    wide: Option<bool>,
    t: Target,
) -> Result<Enc, &'static str> {
    if wide == Some(false) {
        return Err("no encoding of the width asked for");
    }
    if !t.thumb2 {
        return Err("no encoding for this target");
    }
    if list & (1 << 13) != 0 {
        return Err("sp is not allowed in the register list");
    }
    if wback && list >> rn & 1 != 0 {
        return Err("the base register is in the list of a transfer that writes it back");
    }
    if load && list >> 14 == 3 {
        return Err("lr and pc cannot both be in the register list");
    }
    if !load && list >> 15 != 0 {
        return Err("pc is not allowed in the register list");
    }
    if list.count_ones() == 1 {
        // One register: `ldr` / `str rt, [rn]`, `[rn, #-4]`, `[rn], #4` or `[rn, #-4]!`.
        let (hw1, mode) = match (before, wback) {
            (false, false) => (0xf8c0, 0x000),
            (true, false) => (0xf840, 0xc04),
            (false, true) => (0xf840, 0xb04),
            (true, true) => (0xf840, 0xd04),
        };
        let rt = list.trailing_zeros();
        return Ok(vec![(hw1 | (load as u32) << 4 | rn) as u16, (rt << 12 | mode) as u16]);
    }
    let hw1 = match (load, before) {
        (false, false) => 0xe880,
        (true, false) => 0xe890,
        (false, true) => 0xe900,
        (true, true) => 0xe910,
    };
    Ok(vec![(hw1 | (wback as u32) << 5 | rn) as u16, list as u16])
}

// ---------------------------------------------------------------------------------------
// Assembly

/// The result of assembling a text.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Assembled {
    pub base: u32,
    pub bytes: Vec<u8>,
    /// Instructions: (address, length, index of the statement).
    pub insns: Vec<(u32, u8, usize)>,
    pub labels: HashMap<String, u32>,
    /// Address just past the last instruction or data item of the text (the literal pool
    /// follows).
    pub end: u32,
}

/// IT-block state while walking statements: number of instructions left in the block.
fn it_len(i: &Insn) -> u32 {
    if i.mnem == "it" { i.it.len() as u32 + 1 } else { 0 }
}

/// An instruction that writes the PC (a branch, `pop {pc}`, `ldmia r0, {r4, pc}`) inside an
/// IT block must be the block's last, `it_left` being the instructions left in the block with
/// this one: anywhere else it is UNPREDICTABLE, and GNU as refuses it ("branch must be last
/// instruction in IT block"; all but the 16-bit `pop`, which it lets through).
fn last_in_it(i: &Insn, op: Option<&Op>, it_left: u32) -> Result<(), String> {
    if it_left > 1 && op.and_then(regs_of).is_some_and(|(_, writes)| writes & 0x8000 != 0) {
        return err(i, "an instruction that writes pc must be the last of its IT block");
    }
    Ok(())
}

/// Assemble `stmts` at `base`.  `sym` resolves names that are not labels of the text.
pub fn assemble(stmts: &[Stmt], base: u32, t: Target, sym: &dyn Fn(&str) -> Option<u32>) -> Result<Assembled, String> {
    // Iterate the layout until the sizes are stable.
    let mut sizes: Vec<u32> = stmts.iter().map(|_| 2).collect();
    for round in 0..12 {
        // Lay out with the sizes of the previous round.
        let mut pc = base;
        let mut new_labels = HashMap::new();
        let mut positions = Vec::with_capacity(stmts.len());
        for (k, st) in stmts.iter().enumerate() {
            positions.push(pc);
            match st {
                Stmt::Label(l) => {
                    if new_labels.insert(l.clone(), pc).is_some() {
                        return Err(format!("label `{l}` defined twice"));
                    }
                }
                Stmt::Align(a) => pc = pc.next_multiple_of(*a),
                Stmt::Data(sz, vals) => pc += *sz as u32 * vals.len() as u32,
                Stmt::DataExpr(sz, vals) => pc += *sz as u32 * vals.len() as u32,
                Stmt::Ltorg | Stmt::Syntax(_) => {}
                Stmt::Insn(_) => pc += sizes[k],
            }
        }
        let code_end = pc;
        let pool = code_end.next_multiple_of(4);
        let resolve = |n: &str| -> Option<u32> {
            if let Some(&a) = new_labels.get(n) {
                return Some(a);
            }
            if round == 0 && n.starts_with(".L") {
                return Some(base);
            }
            sym(n)
        };
        let mut new_sizes = sizes.clone();
        let mut bytes = Vec::new();
        let mut insns = Vec::new();
        let mut pool_words: Vec<Option<u32>> = Vec::new();
        let mut it_left = 0u32;
        let mut lit_k = 0usize;
        let mut t = t;
        for (k, st) in stmts.iter().enumerate() {
            let pc = positions[k];
            if let Stmt::Syntax(sy) = st {
                t.syntax = *sy;
            }
            while base + (bytes.len() as u32) < pc {
                // alignment padding: nop
                if (pc - base - bytes.len() as u32) >= 2 && (base + bytes.len() as u32).is_multiple_of(2) {
                    if t.thumb2 && pc - base - bytes.len() as u32 >= 4 {
                        bytes.extend_from_slice(&[0xaf, 0xf3, 0x00, 0x80]);
                    } else {
                        bytes.extend_from_slice(&nop_bytes(t));
                    }
                } else {
                    bytes.push(0);
                }
            }
            match st {
                Stmt::Insn(i) => {
                    let in_it = it_left > 0;
                    let lit = if i.ops.iter().any(|o| matches!(o, Opnd::Lit(_))) {
                        lit_k += 1;
                        Some(pool + 4 * (lit_k as u32 - 1))
                    } else {
                        None
                    };
                    let c = encode(i, pc, in_it, t, &resolve, lit)?;
                    let e = &c[0];
                    new_sizes[k] = 2 * e.len() as u32;
                    insns.push((pc, 2 * e.len() as u8, k));
                    for h in e {
                        bytes.extend_from_slice(&h.to_le_bytes());
                    }
                    let op = decode(&enc_bytes(e), pc, in_it).map(|d| d.op);
                    last_in_it(i, op.as_ref(), it_left)?;
                    let uses_pool = matches!(
                        op,
                        Some(Op::Load {
                            addr: super::decode::Addr::Lit(_),
                            ..
                        })
                    );
                    if let Some(Opnd::Lit(v)) = i.ops.iter().find(|o| matches!(o, Opnd::Lit(_))) {
                        if uses_pool {
                            let val = match &v.sym {
                                None => v.add as u32,
                                Some(s) => resolve(s)
                                    .ok_or_else(|| format!("`{}`: unknown symbol `{s}`", i.text))?
                                    .wrapping_add(v.add as u32),
                            };
                            pool_words.push(Some(val));
                        } else {
                            pool_words.push(None);
                        }
                    }
                    if in_it {
                        it_left -= 1;
                    }
                    if i.mnem == "it" {
                        it_left = it_len(i);
                    }
                }
                Stmt::Data(sz, vals) => {
                    for v in vals {
                        let val = match &v.sym {
                            None => v.add as u32,
                            Some(s) => resolve(s)
                                .ok_or_else(|| format!("unknown symbol `{s}`"))?
                                .wrapping_add(v.add as u32),
                        };
                        bytes.extend_from_slice(&val.to_le_bytes()[..*sz as usize]);
                    }
                }
                Stmt::DataExpr(sz, vals) => {
                    // Only labels of the text have values, and the value must be the same
                    // wherever the text is placed (laid out once more 64 KiB further on): an
                    // expression GNU `as` accepts is absolute, so this is no restriction on the
                    // texts that assemble, only a refusal of those that would not.
                    for v in vals {
                        let at = |shift: i64| eval_with(v, &|n: &str| new_labels.get(n).map(|&a| a as i64 + shift));
                        let val = match (at(0), at(0x1_0000)) {
                            (Some(a), Some(b)) if a == b => a as u32,
                            (Some(_), Some(_)) => {
                                return Err(format!("`{v}`: the value depends on where the text is placed"));
                            }
                            _ => return Err(format!("bad value `{v}`")),
                        };
                        bytes.extend_from_slice(&val.to_le_bytes()[..*sz as usize]);
                    }
                }
                _ => {}
            }
        }
        if new_sizes == sizes && round > 0 {
            let end = base + bytes.len() as u32;
            if pool_words.iter().any(Option::is_some) {
                while (base + bytes.len() as u32) < pool {
                    bytes.push(0);
                }
                for wd in pool_words {
                    bytes.extend_from_slice(&wd.unwrap_or(0).to_le_bytes());
                }
            }
            return Ok(Assembled {
                base,
                bytes,
                insns,
                labels: new_labels,
                end,
            });
        }
        sizes = new_sizes;
    }
    Err("assembly does not converge".into())
}

fn nop_bytes(t: Target) -> [u8; 2] {
    if t.thumb2 && t.syntax == Syntax::Unified {
        0xbf00u16.to_le_bytes()
    } else {
        0x46c0u16.to_le_bytes()
    }
}

// ---------------------------------------------------------------------------------------
// Identity with a binary

/// How a reference to a symbol was found in the binary.
#[non_exhaustive]
pub struct Identity {
    /// Byte ranges of the binary accounted for: (address, length).
    pub covered: Vec<(u32, u32)>,
}

/// Is the binary at `start..end` the assembled text?  `read` gives bytes of the image;
/// `sym_is(name, addend, value)` says whether `value` is the address of a symbol (a
/// branch target, a word of data).
pub fn match_identity(
    stmts: &[Stmt],
    t: Target,
    start: u32,
    end: u32,
    read: &dyn Fn(u32, u32) -> Option<Vec<u8>>,
    sym_is: &dyn Fn(&str, i64, u32) -> bool,
) -> Result<Identity, String> {
    let mut pc = start;
    let mut hyp: HashMap<String, u32> = HashMap::new();
    let mut actual: HashMap<String, u32> = HashMap::new();
    let mut table_entries = Vec::new();
    let mut covered = Vec::new();
    let mut it_left = 0u32;
    let mut t = t;
    // Literal addresses read since the last pool.
    let mut pending: Vec<u32> = Vec::new();
    // The last instruction of the text continues with what follows it.
    let mut falls_through = true;
    for st in stmts {
        match st {
            Stmt::Label(l) => {
                if actual.insert(l.clone(), pc).is_some() {
                    return Err(format!("duplicate assembly label `{l}`"));
                }
            }
            Stmt::Syntax(sy) => t.syntax = *sy,
            Stmt::Ltorg => {
                // The literal pool: the words the literal loads since the last pool read.
                if !pending.is_empty() {
                    let start = pc.next_multiple_of(4);
                    let last = *pending.iter().max().unwrap();
                    if pending
                        .iter()
                        .any(|&a| a < start || a > start + 4 * pending.len() as u32)
                    {
                        return Err(format!("{pc:#x}: literal pool is not where the asm text puts it"));
                    }
                    pc = last + 4;
                    pending.clear();
                }
            }
            Stmt::Align(a) => pc = skip_padding(pc, pc.next_multiple_of(*a), read, "alignment padding expected")?,
            Stmt::DataExpr(sz, vals) => {
                // A forward target's address depends on the encodings chosen
                // by the assembler. Use the positions seen in this comparison.
                for v in vals {
                    table_entries.push((pc, *sz, v));
                    pc += u32::from(*sz);
                }
            }
            Stmt::Data(sz, vals) => {
                for v in vals {
                    let b = read(pc, *sz as u32).ok_or("text runs past the image")?;
                    let mut x = 0u32;
                    for (k, byte) in b.iter().enumerate() {
                        x |= (*byte as u32) << (8 * k);
                    }
                    let ok = match &v.sym {
                        None => x == (v.add as u32) & mask(*sz),
                        Some(s) if s.starts_with(".L") || actual.contains_key(s) || label_in(stmts, s) => {
                            *sz == 4 && {
                                let prev = hyp.insert(s.clone(), x.wrapping_sub(v.add as u32));
                                prev.is_none_or(|p| p == x.wrapping_sub(v.add as u32))
                            }
                        }
                        Some(s) => *sz == 4 && sym_is(s, v.add, x),
                    };
                    if !ok {
                        return Err(format!("{pc:#x}: data word differs from the asm text"));
                    }
                    covered.push((pc, *sz as u32));
                    pc += *sz as u32;
                }
            }
            Stmt::Insn(i) => {
                let in_it = it_left > 0;
                let b = read(pc, 4).or_else(|| read(pc, 2)).ok_or("text runs past the image")?;
                let insn = decode(&b, pc, in_it).ok_or("truncated instruction")?;
                last_in_it(i, Some(&insn.op), it_left)?;
                let bin = &b[..insn.len as usize];
                // The target the binary's instruction designates (for labels and symbols).
                let tgt = match insn.op {
                    Op::B { target, .. } | Op::Bl { target } | Op::Cbz { target, .. } => Some(target),
                    Op::Adr { target, .. } => Some(target),
                    Op::Load {
                        addr: super::decode::Addr::Lit(a),
                        ..
                    } => Some(a),
                    Op::LoadDual {
                        addr: super::decode::Addr::Lit(a),
                        ..
                    } => Some(a),
                    _ => None,
                };
                let names: Vec<(String, i64)> = i
                    .ops
                    .iter()
                    .filter_map(|o| match o {
                        Opnd::Name(n, a) if is_label_ref(i) => Some((n.clone(), *a)),
                        _ => None,
                    })
                    .collect();
                let mut ok = false;
                if let Some(Opnd::Lit(val)) = i.ops.iter().find(|o| matches!(o, Opnd::Lit(_))) {
                    // A literal load: the binary may load the value from anywhere read-only, or
                    // move it.
                    let try_mov = encode(i, pc, in_it, t, &|_| None, Some(pc)).unwrap_or_default();
                    if try_mov.iter().any(|e| enc_bytes(e) == bin) && !matches!(insn.op, Op::Load { .. }) {
                        ok = true;
                    } else if let (
                        Op::Load {
                            size: 4,
                            addr: super::decode::Addr::Lit(a),
                            ..
                        },
                        Some(_),
                    ) = (insn.op, tgt)
                    {
                        let c = encode(i, pc, in_it, t, &|_| None, Some(a))?;
                        if c.iter().any(|e| enc_bytes(e) == bin)
                            && let Some(w) = read(a, 4)
                        {
                            let x = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
                            ok = match &val.sym {
                                None => x == val.add as u32,
                                Some(s) => sym_is(s, val.add, x),
                            };
                            if ok {
                                covered.push((a, 4));
                                pending.push(a);
                            }
                        }
                    }
                } else if let (Some((n, add)), Some(tg)) = (names.first(), tgt) {
                    let local = label_in(stmts, n);
                    let guess = tg.wrapping_sub(*add as u32);
                    if local || sym_is(n, *add, tg) || sym_is(n, *add, tg | 1) {
                        let name = n.clone();
                        let c = encode(i, pc, in_it, t, &|x| if x == name { Some(guess) } else { None }, None)?;
                        if c.iter().any(|e| enc_bytes(e) == bin) {
                            ok = true;
                            if local {
                                let prev = hyp.insert(n.clone(), guess);
                                if prev.is_some_and(|p| p != guess) {
                                    ok = false;
                                }
                            }
                            if matches!(insn.op, Op::Load { .. } | Op::LoadDual { .. }) && !local {
                                covered.push((tg, if matches!(insn.op, Op::LoadDual { .. }) { 8 } else { 4 }));
                            }
                        }
                    }
                } else if names.is_empty() {
                    let c = encode(i, pc, in_it, t, &|_| None, None)?;
                    ok = c.iter().any(|e| enc_bytes(e) == bin);
                }
                if !ok {
                    return Err(format!(
                        "{pc:#x}: the binary's instruction is not `{}`",
                        i.text.split_whitespace().collect::<Vec<_>>().join(" ")
                    ));
                }
                covered.push((pc, insn.len as u32));
                pc += insn.len as u32;
                falls_through = in_it
                    || !matches!(
                        insn.op,
                        Op::Bx { .. } | Op::B { cond: Cond::Al, .. } | Op::Load { rt: 15, .. } | Op::Udf
                    ) && !matches!(insn.op, Op::LoadMulti { regs, .. } if regs & 0x8000 != 0);
                if in_it {
                    it_left -= 1;
                }
                if i.mnem == "it" {
                    it_left = it_len(i);
                }
            }
        }
    }
    for (addr, size, v) in table_entries {
        let value = if let Some((target, base)) = super::asm::table_entry_labels(v)
            && let (Some(&x), Some(&y)) = (actual.get(target), actual.get(base))
        {
            (i64::from(x) - i64::from(y)) / 2
        } else {
            // DataExpr holds the entire directive, including any constants
            // in a list that contains at least one label difference.
            eval_const(v).ok_or_else(|| format!("{addr:#x}: unresolved assembly data expression `{v}`"))?
        };
        let bytes = read(addr, u32::from(size)).ok_or("table runs past the image")?;
        if bytes != value.to_le_bytes()[..size as usize] {
            return Err(format!("{addr:#x}: table entry differs from the asm text"));
        }
        covered.push((addr, u32::from(size)));
    }
    // (In the order of the labels: the one named must not depend on a hasher's seed.)
    let mut hyp: Vec<(&String, &u32)> = hyp.iter().collect();
    hyp.sort_unstable();
    for (l, a) in hyp {
        if actual.get(l) != Some(a) {
            return Err(format!("label `{l}` is not where the binary's references put it"));
        }
    }
    // What follows the text up to the end of the function must be padding, unless the text
    // ends in an unconditional jump: what a compiler puts after that (GCC at -O0 returns the
    // value of a non-void naked function there) is never executed, and stays unverified.
    if pc < end && falls_through {
        skip_padding(pc, end, read, "the binary has code the asm text does not have")?;
    }
    Ok(Identity { covered })
}

/// Padding from `pc` to `to`: zeros or `nop` encodings.
fn skip_padding(mut pc: u32, to: u32, read: &dyn Fn(u32, u32) -> Option<Vec<u8>>, what: &str) -> Result<u32, String> {
    while pc < to {
        if pc.is_multiple_of(2) && to - pc >= 4 && read(pc, 4).as_deref() == Some(&[0xaf, 0xf3, 0x00, 0x80][..]) {
            pc += 4;
            continue;
        }
        let n = if pc.is_multiple_of(2) && to - pc >= 2 { 2 } else { 1 };
        let b = read(pc, n).ok_or("function runs past the image")?;
        let ok = if n == 1 {
            b[0] == 0
        } else {
            matches!(u16::from_le_bytes([b[0], b[1]]), 0 | 0xbf00 | 0x46c0)
        };
        if !ok {
            return Err(format!("{pc:#x}: {what}"));
        }
        pc += n;
    }
    Ok(pc)
}

fn mask(sz: u8) -> u32 {
    if sz >= 4 { u32::MAX } else { (1u32 << (8 * sz)) - 1 }
}

fn label_in(stmts: &[Stmt], n: &str) -> bool {
    stmts.iter().any(|s| matches!(s, Stmt::Label(l) if l == n))
}

/// Does the instruction take a label/symbol operand (as opposed to a named option)?
fn is_label_ref(i: &Insn) -> bool {
    matches!(
        i.mnem.as_str(),
        "b" | "bl" | "cbz" | "cbnz" | "adr" | "ldr" | "ldrb" | "ldrh" | "ldrsb" | "ldrsh" | "ldrd"
    )
}

fn enc_bytes(e: &Enc) -> Vec<u8> {
    e.iter().flat_map(|h| h.to_le_bytes()).collect()
}

// ---------------------------------------------------------------------------------------
// Classification

/// What an instruction of an asm template is, for the lint and for deciding what can be
/// executed on the source side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Kind {
    /// Data processing, loads and stores, branches within the text.
    Ordinary,
    /// A system instruction: an event (barrier, interrupt masking, special register, hint, svc).
    System,
    /// Something without a meaning on the source side: writes to sp, pc or lr, reads of them,
    /// branches out of the text, exception return.
    Control,
}

/// Registers an instruction reads and writes (bit masks), from its decoded form.  None for
/// instructions this does not know.
pub fn regs_of(op: &Op) -> Option<(u16, u16)> {
    use super::decode::{Addr, Offset, Operand};
    let b = |r: Reg| 1u16 << r;
    let addr = |a: &Addr| -> (u16, u16) {
        match a {
            Addr::Lit(_) => (b(15), 0),
            Addr::Base { rn, offset, wback, .. } => {
                let mut r = b(*rn);
                if let Offset::Reg { rm, .. } = offset {
                    r |= b(*rm);
                }
                (r, if *wback { b(*rn) } else { 0 })
            }
        }
    };
    let opnd = |o: &Operand| match o {
        Operand::Imm { .. } => 0,
        Operand::Reg { rm, .. } => b(*rm),
    };
    Some(match *op {
        Op::Dp { rd, rn, src, .. } => (rn.map_or(0, b) | opnd(&src), rd.map_or(0, b)),
        Op::ShiftReg { rd, rn, rm, .. } => (b(rn) | b(rm), b(rd)),
        Op::Movt { rd, .. } => (b(rd), b(rd)),
        Op::Adr { rd, .. } => (b(15), b(rd)),
        Op::Mul { rd, rn, rm, .. } => (b(rn) | b(rm), b(rd)),
        Op::Mla { rd, rn, rm, ra } | Op::Mls { rd, rn, rm, ra } => (b(rn) | b(rm) | b(ra), b(rd)),
        Op::MulHalves { rd, rn, rm, ra, .. } => (b(rn) | b(rm) | ra.map_or(0, b), b(rd)),
        Op::Umaal { rdlo, rdhi, rn, rm } => (b(rn) | b(rm) | b(rdlo) | b(rdhi), b(rdlo) | b(rdhi)),
        Op::MulLong {
            accumulate,
            rdlo,
            rdhi,
            rn,
            rm,
            ..
        } => (
            b(rn) | b(rm) | if accumulate { b(rdlo) | b(rdhi) } else { 0 },
            b(rdlo) | b(rdhi),
        ),
        Op::Div { rd, rn, rm, .. } => (b(rn) | b(rm), b(rd)),
        Op::Load { rt, addr: a, .. } => {
            let (r, w) = addr(&a);
            (r, w | b(rt))
        }
        Op::Store { rt, addr: a, .. } => {
            let (r, w) = addr(&a);
            (r | b(rt), w)
        }
        Op::LoadDual { rt, rt2, addr: a } => {
            let (r, w) = addr(&a);
            (r, w | b(rt) | b(rt2))
        }
        Op::StoreDual { rt, rt2, addr: a } => {
            let (r, w) = addr(&a);
            (r | b(rt) | b(rt2), w)
        }
        Op::LoadMulti { rn, regs, wback, .. } => (b(rn), regs | if wback { b(rn) } else { 0 }),
        Op::StoreMulti { rn, regs, wback, .. } => (b(rn) | regs, if wback { b(rn) } else { 0 }),
        Op::B { .. } => (0, b(15)),
        Op::Bl { .. } => (0, b(15) | b(14)),
        Op::Bx { rm } => (b(rm), b(15)),
        Op::Blx { rm } => (b(rm), b(15) | b(14)),
        Op::Cbz { rn, .. } => (b(rn), b(15)),
        Op::TableBranch { rn, rm, .. } => (b(rn) | b(rm), b(15)),
        Op::It { .. } | Op::Nop | Op::Bkpt(_) | Op::Svc(_) | Op::Udf => (0, 0),
        Op::Bfi { rd, rn, .. } => (b(rd) | b(rn), b(rd)),
        Op::Bfc { rd, .. } => (b(rd), b(rd)),
        Op::Bfx { rd, rn, .. } => (b(rn), b(rd)),
        Op::Extend { rd, rn, rm, .. } => (b(rm) | rn.map_or(0, b), b(rd)),
        Op::Clz { rd, rm } | Op::Rbit { rd, rm } | Op::Rev { rd, rm } | Op::Rev16 { rd, rm } | Op::Revsh { rd, rm } => {
            (b(rm), b(rd))
        }
        Op::QAddSub { rd, rn, rm, .. } | Op::ParallelSat { rd, rn, rm, .. } => (b(rm) | b(rn), b(rd)),
        Op::Sat { rd, rn, .. } => (b(rn), b(rd)),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What GNU as 2.47 reads as an integer, with its value, and what it does not (compared
    /// with the assembler itself in `tests/asm_roundtrip.rs`).
    #[test]
    fn integers_are_read_as_gnu_as_reads_them() {
        for (text, value) in [
            ("0", 0u64),
            ("7", 7),
            ("4294967295", 0xffff_ffff),
            ("18446744073709551615", u64::MAX),
            ("0x12345678", 0x1234_5678),
            ("0X1F", 0x1f),
            ("0xffffffffffffffff", u64::MAX),
            ("0b101", 5),
            ("0B11", 3),
            ("010", 8),
            ("0777", 0o777),
            ("00", 0),
            // A C suffix changes nothing.
            ("0x12345678u", 0x1234_5678),
            ("0x12345678U", 0x1234_5678),
            ("0x12345678UL", 0x1234_5678),
            ("0x12345678ul", 0x1234_5678),
            ("0x12345678uL", 0x1234_5678),
            ("0x12345678ull", 0x1234_5678),
            ("0x12345678ULL", 0x1234_5678),
            ("0x12345678l", 0x1234_5678),
            ("0x12345678L", 0x1234_5678),
            ("0x12345678ll", 0x1234_5678),
            ("0x12345678lL", 0x1234_5678),
            ("0x12345678lu", 0x1234_5678),
            ("0x12345678LLU", 0x1234_5678),
            ("5u", 5),
            ("5UL", 5),
            ("010u", 8),
            ("0b101ul", 5),
            ("0u", 0),
            ("0ll", 0),
            // Hexadecimal digits are digits before they are anything else.
            ("0x1b", 0x1b),
            ("0x1f", 0x1f),
            ("0xbu", 0xb),
        ] {
            assert_eq!(integer(text), Some(value), "{text}");
        }
        for text in [
            "",
            "u",
            "x",
            "0x",
            "0xu",
            "0xg",
            // not a suffix GNU as has
            "5uu",
            "5lll",
            "5lul",
            "5ulu",
            "5ulll",
            "5z",
            "5uz",
            "5i64",
            "5h",
            "5d",
            "5e",
            "0x10h",
            "5_000",
            "5 u",
            // no digit of the radix
            "08",
            "09",
            "019",
            "0b2",
            "0b",
            "0B",
            // references to a local label, and what is neither one nor a number
            "1b",
            "1f",
            "10b",
            "0f",
            "1B",
            "1F",
            "1bu",
            "1ub",
            "1lb",
            "1fu",
            "01b",
            "010f",
            "0b1f",
            // floating point
            "1.5",
            "1e3",
            "0f1",
            "0d10",
            "0e10",
            // more than 64 bits
            "18446744073709551616",
            "0x10000000000000000",
            "02000000000000000000000",
            "-1",
            "+1",
        ] {
            assert_eq!(integer(text), None, "{text}");
        }
    }

    #[test]
    fn local_label_references() {
        for (text, want) in [
            ("1b", Some(("1", true))),
            ("1f", Some(("1", false))),
            ("10b", Some(("10", true))),
            ("0b", Some(("0", true))),
            ("0f", Some(("0", false))),
            ("1B", None),
            ("1F", None),
            ("01b", None),
            ("00f", None),
            ("b", None),
            ("f", None),
            ("1", None),
            ("x1b", None),
            ("1bb", None),
            ("", None),
        ] {
            assert_eq!(local_label_ref(text), want, "{text}");
        }
    }

    /// Lower case for the names of registers, not for what the case of a letter says.
    #[test]
    fn operands_in_capitals() {
        for (text, want) in [
            ("R0, #0X1FU", "r0, #0x1fu"),
            ("R0, LSL #2", "r0, lsl #2"),
            ("#'A'", "#'A'"),
            ("#'A' + 'b", "#'A' + 'b"),
            ("#'A'+R1", "#'A'+r1"),
            ("1B", "1B"),
            ("10F + 4", "10F + 4"),
            ("1b", "1b"),
            ("0X1B", "0x1b"),
            ("0B1F", "0b1f"),
            ("X1B", "x1b"),
            ("'", "'"),
            ("'\u{e9}'X", "'\u{e9}'x"),
            ("\u{c9}X", "\u{c9}x"),
            ("", ""),
        ] {
            assert_eq!(lower(text), want, "{text}");
        }
        assert_eq!(encodings("MOVS R0, #'A'", Target::V7M).unwrap()[0], "2041");
        assert_eq!(encodings("movs r0, #'a'", Target::V7M).unwrap()[0], "2061");
        assert_eq!(encodings("MOVS R0, #0X1FUL", Target::V7M).unwrap()[0], "201f");
        assert_eq!(encodings("LDMIA R0, {R4, LR}", Target::V7M).unwrap()[0], "e890 4010");
        // `1B` is neither a number nor the label before.
        assert!(parse("1:\n subs r0, #1\n bne 1b").is_ok());
        assert!(parse("1:\n subs r0, #1\n bne 1B").is_err());
        assert!(parse("b 1F\n1:").is_err());
        // (a datum that is no constant is read when the text is laid out)
        let laid_out = |text: &str| assemble(&parse(text).unwrap(), 0x8000, Target::V7M, &|_| None).map(|a| a.bytes);
        assert_eq!(laid_out("1:\n .word 1b - 1b + 0X1B"), Ok(vec![0x1b, 0, 0, 0]));
        assert!(laid_out(".word 1B").is_err());
        assert!(laid_out("1:\n .word 1B - 1b").is_err());
        assert!(laid_out(".word 5uu").is_err());
    }

    /// GNU as's operators and their three ranks, which are not C's.
    #[test]
    fn expressions_are_evaluated_as_gnu_as_evaluates_them() {
        for (text, value) in [
            ("1 + 2 << 3", 17i64),
            ("4 + 2 & 3", 6),
            ("16 >> 2 * 2", 8),
            ("1 << 2 + 1", 5),
            ("1 | 2 ^ 3", 0),
            ("6 & 3 | 8", 10),
            ("1 ! ~4", 5),
            ("2 * 3 + 4 * 5", 26),
            ("-8 / 3", -2),
            ("-7 % 3", -1),
            ("-1 >> 40", 0x00ff_ffff),
            ("1 << 63 >> 63", 1),
            ("1 << 64", 0),
            ("1 >> 64", 0),
            ("1 << 100", 0),
            ("0xffffffffffffffffu / 0x100000000u", 0),
            ("(1 + 2) * 3", 9),
            ("~0xff & 0xffff", 0xff00),
            ("- 3 + 5", 2),
            ("0x12345678u + 1UL", 0x1234_5679),
            ("(2ul << 4u) | 010", 40),
            ("'a'", 97),
            ("'a' + 1", 98),
        ] {
            assert_eq!(eval_const(text), Some(value), "{text}");
        }
        for text in [
            "1 / 0", "1 % 0", "1 +", "(1", "1 == 1", "1 < 2", "1 && 1", "1 || 1", "5uu", "08", "0x", "sym", "1b",
            "1 2", // an escape (`'\''` is 0x27, `'\n'` is 10) and a quote left open
            "'\\'", "'\\n'", "'a", "''",
        ] {
            assert_eq!(eval_const(text), None, "{text}");
        }
    }

    fn insn(text: &str) -> Insn {
        match parse(text).unwrap_or_else(|e| panic!("{text}: {e}")).as_slice() {
            [Stmt::Insn(i)] => i.clone(),
            other => panic!("{text}: {other:?}"),
        }
    }

    /// The encodings of one statement, preferred first, as hexadecimal words.
    fn encodings(text: &str, t: Target) -> Result<Vec<String>, String> {
        let i = insn(text);
        let all = encode(&i, 0x8000, false, t, &|_| None, None)?;
        Ok(all
            .iter()
            .map(|e| e.iter().map(|h| format!("{h:04x}")).collect::<Vec<_>>().join(" "))
            .collect())
    }

    const DIVIDED: Target = Target::V6M.with_syntax(Syntax::Divided);

    /// The loads and stores of several registers: each statement with the bytes GNU as 2.47
    /// makes of it (the first encoding) and those it makes with `.n` and `.w` (the others).
    #[test]
    fn multi_register_transfers_are_encoded_as_gnu_as_encodes_them() {
        for (text, t, want) in [
            // The registers of the issue: LR and PC are in the list of a 32-bit load.
            ("ldmia r0, {r4, lr}", Target::V7M, &["e890 4010"][..]),
            ("ldmia.w r0, {r4, lr}", Target::V7M, &["e890 4010"]),
            ("ldm r0, {r4, lr}", Target::V7M, &["e890 4010"]),
            ("ldmfd r0, {r4, lr}", Target::V7M, &["e890 4010"]),
            ("ldmia r0, {r4, pc}", Target::V7M, &["e890 8010"]),
            ("ldmia r0, {r4, r8}", Target::V7M, &["e890 0110"]),
            ("ldmia r0!, {r4, lr}", Target::V7M, &["e8b0 4010"]),
            ("ldmia r0, {lr}", Target::V7M, &["f8d0 e000"]),
            ("ldmia r0, {pc}", Target::V7M, &["f8d0 f000"]),
            ("ldmia r12, {r0-r3}", Target::V7M, &["e89c 000f"]),
            ("ldmia sp, {r1, r2}", Target::V7M, &["e89d 0006"]),
            ("ldmdb r0, {r4, lr}", Target::V7M, &["e910 4010"]),
            ("ldmea r0!, {r1, r2}", Target::V7M, &["e930 0006"]),
            ("stmia r0, {r4, lr}", Target::V7M, &["e880 4010"]),
            ("stmea r0, {r4, lr}", Target::V7M, &["e880 4010"]),
            ("stmia r1, {r0, r1}", Target::V7M, &["e881 0003"]),
            ("stmdb r0!, {r1, r2}", Target::V7M, &["e920 0006"]),
            ("stmfd r0, {r4, lr}", Target::V7M, &["e900 4010"]),
            // The 16-bit instruction where it is the statement, the 32-bit one otherwise.
            ("ldmia r0!, {r1, r2}", Target::V7M, &["c806", "e8b0 0006"]),
            ("ldmia.n r0!, {r1, r2}", Target::V7M, &["c806"]),
            ("ldmia.w r0!, {r1, r2}", Target::V7M, &["e8b0 0006"]),
            ("ldmia r0, {r0, r1}", Target::V7M, &["c803", "e890 0003"]),
            ("ldmia r0, {r1, r2}", Target::V7M, &["e890 0006"]),
            ("stmia r0!, {r1, r2}", Target::V7M, &["c006", "e8a0 0006"]),
            ("stmia r0!, {r0, r1}", Target::V7M, &["c003"]),
            ("stmia r0, {r1, r2}", Target::V7M, &["e880 0006"]),
            // One register: a `ldr` or `str`, never an `ldm` or `stm` of one.
            ("ldmia r0, {r4}", Target::V7M, &["6804", "f8d0 4000"]),
            ("ldmia.n r0, {r4}", Target::V7M, &["6804"]),
            ("ldmia r0, {r8}", Target::V7M, &["f8d0 8000"]),
            ("ldmia r0!, {r4}", Target::V7M, &["c810", "f850 4b04"]),
            ("ldmia r0!, {r8}", Target::V7M, &["f850 8b04"]),
            ("ldmdb r0, {r4}", Target::V7M, &["f850 4c04"]),
            ("ldmdb sp!, {r1}", Target::V7M, &["f85d 1d04"]),
            ("ldmia sp, {r4}", Target::V7M, &["9c00"]),
            ("stmia r0, {r4}", Target::V7M, &["6004", "f8c0 4000"]),
            ("stmia r0!, {r0}", Target::V7M, &["c001"]),
            ("stmia sp!, {r1}", Target::V7M, &["f84d 1b04"]),
            ("stmdb sp, {r1}", Target::V7M, &["f84d 1c04"]),
            // `push`, `pop` and their other spellings.
            ("push {r4, lr}", Target::V7M, &["b510", "e92d 4010"]),
            ("stmdb sp!, {r4, lr}", Target::V7M, &["b510", "e92d 4010"]),
            ("stmfd sp!, {r4, lr}", Target::V7M, &["b510", "e92d 4010"]),
            ("push {r4-r12, lr}", Target::V7M, &["e92d 5ff0"]),
            ("push {r8}", Target::V7M, &["f84d 8d04"]),
            ("push.w {r4}", Target::V7M, &["f84d 4d04"]),
            ("push {lr}", Target::V7M, &["b500", "f84d ed04"]),
            ("pop {r4, pc}", Target::V7M, &["bd10", "e8bd 8010"]),
            ("ldmia sp!, {r4, pc}", Target::V7M, &["bd10", "e8bd 8010"]),
            ("pop {r4, lr}", Target::V7M, &["e8bd 4010"]),
            ("ldmia sp!, {r1, lr}", Target::V7M, &["e8bd 4002"]),
            ("pop {lr}", Target::V7M, &["f85d eb04"]),
            ("pop {pc}", Target::V7M, &["bd00", "f85d fb04"]),
            ("pop.w {pc}", Target::V7M, &["f85d fb04"]),
            // ARMv6-M has the 16-bit instructions only.
            ("ldmia r0!, {r1, r2}", Target::V6M, &["c806"]),
            ("ldmia r0, {r0, r1}", Target::V6M, &["c803"]),
            ("ldmia r0, {r4}", Target::V6M, &["6804"]),
            ("stmia r0!, {r1, r2}", Target::V6M, &["c006"]),
            ("push {r4, lr}", Target::V6M, &["b510"]),
            ("pop {r4, pc}", Target::V6M, &["bd10"]),
            // The older syntax: the 16-bit `ldmia` and `stmia`, with `!` or without.
            ("ldmia r0!, {r1, r2}", DIVIDED, &["c806"]),
            ("ldmia r0, {r1, r2}", DIVIDED, &["c806"]),
            ("ldmia r0, {r1}", DIVIDED, &["c802"]),
            ("ldmfd r0!, {r0, r1}", DIVIDED, &["c803"]),
            ("stmia r0, {r1, r2}", DIVIDED, &["c006"]),
            ("stmea r1!, {r1, r2}", DIVIDED, &["c106"]),
            ("push {r4, lr}", DIVIDED, &["b510"]),
            ("pop {r4, pc}", DIVIDED, &["bd10"]),
        ] {
            let want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
            assert_eq!(encodings(text, t), Ok(want), "{text} ({t:?})");
        }
    }

    /// What GNU as refuses, and the two forms it accepts that say nothing a binary can be
    /// compared with.
    #[test]
    fn multi_register_transfers_gnu_as_refuses_are_refused() {
        for (text, t) in [
            // a load of both LR and PC, a store of PC, SP in a list, PC as the base
            ("ldmia r0, {r4, lr, pc}", Target::V7M),
            ("pop {r4, lr, pc}", Target::V7M),
            ("stmia r0, {r4, pc}", Target::V7M),
            ("push {pc}", Target::V7M),
            ("ldmia r0, {r4, sp}", Target::V7M),
            ("stmia r0, {r4, sp}", Target::V7M),
            ("push {sp}", Target::V7M),
            ("pop {sp}", Target::V7M),
            ("push {r4-lr}", Target::V7M),
            ("ldmia pc, {r0, r1}", Target::V7M),
            ("stmdb pc!, {r0, r1}", Target::V7M),
            // the base written back and in the list
            ("ldmia r0!, {r0}", Target::V7M),
            ("ldmia r0!, {r0, r1}", Target::V7M),
            ("ldmia r0!, {r0, r8}", Target::V7M),
            ("stmia r0!, {r0, r8}", Target::V7M),
            ("ldmdb r1!, {r1, r2}", Target::V7M),
            // no list, no register in it, a range that is none
            ("ldmia r0, {}", Target::V7M),
            ("push {}", Target::V7M),
            ("push {r4,}", Target::V7M),
            ("push {,r4}", Target::V7M),
            ("push {r4-r4}", Target::V7M),
            ("push {r5-r4}", Target::V7M),
            ("push {r16}", Target::V7M),
            // a width the statement has no encoding of
            ("ldmia.n r0, {r1, r2}", Target::V7M),
            ("ldmia.n r0, {r4, lr}", Target::V7M),
            ("ldmdb.n r0, {r4}", Target::V7M),
            ("pop.n {lr}", Target::V7M),
            ("ldmia.w sp, {r4}", Target::V7M),
            // GNU as warns: the value stored for the base is UNKNOWN
            ("stmia r1!, {r0, r1}", Target::V7M),
            ("stmia r1, {r0, r1}", DIVIDED),
            // GNU as 2.47 makes `ldr r0, [sp]` of the first and `ldr r6, [sp]` of the second
            ("stmia sp, {r8}", Target::V7M),
            ("ldmia sp, {lr}", Target::V7M),
            // ARMv6-M: what needs 32 bits
            ("ldmia r0, {r4, lr}", Target::V6M),
            ("ldmia r0, {r1, r2}", Target::V6M),
            ("ldmia r0!, {r0, r1}", Target::V6M),
            ("ldmdb r0!, {r1, r2}", Target::V6M),
            // (`push` it is, but ARMv6-M does not have the name)
            ("stmdb sp!, {r4, lr}", Target::V6M),
            ("stmfd sp!, {r4}", Target::V6M),
            ("stmia r0, {r1, r2}", Target::V6M),
            ("push {r8}", Target::V6M),
            ("pop {r4, lr}", Target::V6M),
            ("ldmia.w r0!, {r1, r2}", Target::V6M),
            // the older syntax: low registers, `ldmia` and `stmia` only, no width
            ("ldmia r0, {r4, lr}", DIVIDED),
            ("ldmia r8!, {r1, r2}", DIVIDED),
            ("ldmia sp!, {r1, r2}", DIVIDED),
            ("ldmdb r0!, {r1, r2}", DIVIDED),
            ("stmdb sp!, {r4, lr}", DIVIDED),
            ("push {r8}", DIVIDED),
            ("pop {r4, lr}", DIVIDED),
            ("ldmia.n r0!, {r1, r2}", DIVIDED),
            ("push.n {r4}", DIVIDED),
            ("nop.n", DIVIDED),
        ] {
            let got = parse(text).and_then(|s| match s.as_slice() {
                [Stmt::Insn(i)] => encode(i, 0x8000, false, t, &|_| None, None),
                other => Err(format!("{other:?}")),
            });
            assert!(got.is_err(), "{text} ({t:?}): {got:04x?}");
        }
    }

    /// Inside an IT block a load of PC is a branch, and a branch is the block's last
    /// instruction or the block is UNPREDICTABLE.
    #[test]
    fn a_load_of_pc_ends_its_it_block() {
        let bytes = |text: &str| {
            let stmts = parse(text).unwrap();
            assemble(&stmts, 0x8000, Target::V7M, &|_| None).map(|a| a.bytes)
        };
        let words = |w: &[u16]| w.iter().flat_map(|h| h.to_le_bytes()).collect::<Vec<u8>>();
        assert_eq!(
            bytes("it eq\n ldmiaeq r0, {r4, lr}"),
            Ok(words(&[0xbf08, 0xe890, 0x4010]))
        );
        assert_eq!(
            bytes("it eq\n ldmiaeq r0, {r4, pc}"),
            Ok(words(&[0xbf08, 0xe890, 0x8010]))
        );
        assert_eq!(
            bytes("itt eq\n ldmiaeq r0, {r4, lr}\n ldmiaeq r1, {r4, pc}"),
            Ok(words(&[0xbf04, 0xe890, 0x4010, 0xe891, 0x8010]))
        );
        assert_eq!(
            bytes("itt eq\n moveq r0, #1\n popeq {r4, pc}"),
            Ok(words(&[0xbf04, 0x2001, 0xbd10]))
        );
        for text in [
            "itt eq\n ldmiaeq r0, {r4, pc}\n moveq r0, #1",
            "itt eq\n ldmiaeq r0, {pc}\n moveq r0, #1",
            "itt eq\n popeq {r4, pc}\n moveq r0, #1",
            "itt eq\n popeq.w {pc}\n moveq r0, #1",
            "itt eq\n bxeq lr\n moveq r0, #1",
            "ite eq\n moveq pc, lr\n movne r0, #1",
        ] {
            assert!(bytes(text).is_err(), "{text}");
        }
    }

    /// `ldr rt, =value`: on Thumb-2 GNU as moves a value a `mov`, a `mvn` or a `movw` holds,
    /// and loads the others, and every value into SP or PC, from the pool.
    #[test]
    fn a_literal_load_is_the_move_gnu_as_makes_of_it() {
        let first = |text: &str, t: Target| -> String {
            let stmts = parse(text).unwrap();
            let [Stmt::Insn(i)] = stmts.as_slice() else {
                panic!("{text}")
            };
            let e = encode(i, 0, false, t, &|_| None, Some(4)).unwrap();
            e[0].iter().map(|h| format!("{h:04x}")).collect::<Vec<_>>().join(" ")
        };
        for (text, want) in [
            ("ldr r0, =5", "f04f 0005"),
            ("ldr r0, =0x100", "f44f 7080"),
            ("ldr r0, =0xffffff00", "f06f 00ff"),
            ("ldr r0, =0x1ff", "f240 10ff"),
            ("ldr r0, =0xffff", "f64f 70ff"),
            ("ldr r0, =0xf7ff", "f24f 70ff"),
            ("ldr r8, =0x1ff", "f240 18ff"),
            ("ldr lr, =0x1ff", "f240 1eff"),
            ("ldr r0, =0x12345", "4800"),
            ("ldr r0, =0xfffffe00", "4800"),
            ("ldr sp, =0x1ff", "f8df d000"),
            ("ldr pc, =0x1ff", "f8df f000"),
            // (no `mov` to PC, which is UNPREDICTABLE: PC is loaded from the pool)
            ("ldr pc, =0x100", "f8df f000"),
            ("ldr pc, =0xffffff00", "f8df f000"),
            ("ldr sp, =0x100", "f44f 7d80"),
        ] {
            assert_eq!(first(text, Target::V7M), want, "{text}");
        }
        // ARMv6-M has none of the moves.
        assert_eq!(first("ldr r0, =0x1ff", Target::V6M), "4800");
        assert_eq!(first("ldr r0, =5", Target::V6M), "4800");
    }

    /// A memory offset written without `#` is a constant, and one that cannot be read is not 0.
    #[test]
    fn a_memory_offset_that_is_no_constant_is_not_zero() {
        assert_eq!(encodings("ldr r0, [r1, 4]", Target::V7M).unwrap()[0], "6848");
        assert_eq!(encodings("ldr r0, [r1, 4u]", Target::V7M).unwrap()[0], "6848");
        assert_eq!(encodings("ldr r0, [r1, #4UL]", Target::V7M).unwrap()[0], "6848");
        assert_eq!(encodings("ldr r0, [r1, 2*2]", Target::V7M).unwrap()[0], "6848");
        for text in ["ldr r0, [r1, OFFSET]", "ldr r0, [r1, 4uu]", "ldr r0, [r1, 08]"] {
            assert!(parse(text).is_err(), "{text}");
        }
    }
}
