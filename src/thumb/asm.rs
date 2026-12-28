//! A small front end for assembly sources in GNU `as` syntax (Thumb), and the comparison of
//! such a source with machine code.
//!
//! A routine written in assembly has no C semantics to compare with; what its source says is
//! which instructions it is made of.  The front end turns each statement into the decoder's
//! instruction form ([`Op`]), and [`compare`] walks the binary and the source side by side:
//! every instruction of the binary must *be* the source's (the same operation on the same
//! operands, whatever its encoding), every branch must go to the place the source's label
//! is at, every literal the source loads with `ldr rX, =value` must be the value, and data
//! directives must be the bytes in the image.  What an assembler is free to choose does not
//! count: 16- or 32-bit encodings, where literal pools go, the padding of `.align`.
//!
//! No assembler runs: nothing is encoded, the binary is only decoded.  An instruction or
//! directive the front end does not know makes the routine unsupported, never equal.
//!
//! Supported: labels (also numeric local ones, `1:` / `1b` / `1f`); `.`, the location counter
//! (the place of the instruction or datum it is written in: `b .`, `.word . - start`, the
//! difference of two labels of the routine being a constant); `.equ` / `.set` / `=`, also of a
//! name used before them when the text gives it one constant value (see `forward_values`);
//! `.word` / `.long` / `.4byte` / `.short` / `.hword` / `.2byte` / `.byte` / `.space` / `.skip` /
//! `.ascii` / `.asciz` / `.string`; `.align` / `.balign` / `.p2align`; `.pool` / `.ltorg`;
//! `.syntax`, `.thumb`, `.thumb_func`, `.thumb_set`, `.global`, `.type`, `.size`, `.section`,
//! `.text` and the other directives that emit nothing.  Numbers as GNU `as` reads them
//! (`assembler::integer`: `0x`, `0b`, octal with a leading 0, a C suffix that changes nothing),
//! in expressions with its operators and their ranks, on 64 bits.  Macros, expanded as GNU `as` does before
//! the statements are read: `.macro name params` / `.endm` (parameters `p`, `p:req`,
//! `p:vararg`, `p=default`; arguments by position or `p=value`; `\p`, `\()` and `\@` in the
//! body), arguments in parentheses, invocations nested up to 100 deep, `.exitm`, `.purgem`;
//! `.rept n` (a number written out) and `.irp p, values` up to `.endr`.  Not `.irpc`,
//! `.altmacro`, `.if`, nor arguments with quotes or square brackets.  Instructions: the
//! data-processing group with immediate,
//! register and shifted-register operands (`mov mvn add adc sub sbc rsb neg and orr orn eor bic
//! cmp cmn tst teq lsl lsr asr ror`, with `s` and condition suffixes), `movw movt` (also of
//! `#:lower16:value` / `#:upper16:value`), `mul mla mls
//! udiv sdiv`, `ldr ldrb ldrh ldrsb ldrsh str strb strh` with every addressing mode, PC-relative
//! labels and `=value`, `ldrd strd`, `push pop ldm ldmdb stm stmdb` under each of their names
//! (a statement GNU `as` has no instruction for is refused; of one register it is the `ldr` or
//! `str` GNU `as` makes of it), `b bl bx blx cbz cbnz tbb tbh`
//! and conditional branches,
//! `it` blocks, `adr`, signed and unsigned extends (including rotation, add and paired bytes),
//! `rev rev16 revsh clz rbit`, `nop bkpt svc udf wfi
//! wfe sev yield dsb dmb isb cpsid cpsie mrs msr`.

use super::decode::*;
use crate::image::{Image, SymKind};
use std::collections::HashMap;

/// A value an operand or a data directive names.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Val {
    Imm(u32),
    /// Symbol plus addend.
    Sym(String, i32),
    /// The difference of two labels of the routine, plus addend (`. - start`): a constant
    /// once the routine is laid out.
    Diff(String, String, i32),
    /// A jump-table entry in halfwords, `(target - table)/2`.
    HalfDiff(String, String),
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Item {
    Label(String),
    /// An instruction.  Where it has a target or literal address (a branch, `adr`, a
    /// PC-relative load) that field is 0 and the value says where it points.
    Insn(Op, Option<Val>),
    /// `ldr rt, =value`
    LoadLit(Reg, Val),
    /// Data of 1, 2 or 4 bytes.
    Data(u8, Val),
    /// Alignment to a multiple of so many bytes.
    Align(u32),
    /// Alignment with an explicit zero fill.
    AlignZero(u32),
    /// `.pool` / `.ltorg`: literals may be placed here.
    Pool,
    /// `.section` and the like: what follows need not be adjacent to what precedes.
    Section,
    /// `movw rd, #:lower16:value` or `movt rd, #:upper16:value` of a value known only once
    /// the routine is placed: the instruction with immediate 0, the value, and whether its
    /// upper half is meant (`movt`).
    Half {
        op: Op,
        val: Val,
        upper: bool,
    },
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Line {
    pub item: Item,
    /// Line number within the text, from 1.
    pub line: u32,
    pub text: String,
}

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Source {
    pub lines: Vec<Line>,
    /// The text selects the unified syntax itself.
    pub unified: bool,
    /// Names declared `.global` / `.thumb_func` / `.type f, %function`.
    pub funcs: Vec<String>,
    /// Names declared `.global` / `.globl`.
    pub globals: Vec<String>,
    /// Names declared `.weak`: the symbol is weak whatever else is said of it (`.global`
    /// before or after it changes nothing for GNU `as`), and the linker keeps a definition
    /// of another object that is not weak in its place.
    pub weak: Vec<String>,
}

fn reg(s: &str) -> Option<Reg> {
    let s = s.trim();
    Some(match s {
        "sp" => 13,
        "lr" => 14,
        "pc" => 15,
        "ip" => 12,
        "fp" => 11,
        "sl" => 10,
        "sb" => 9,
        _ => {
            let n = s.strip_prefix('r')?.parse::<u8>().ok()?;
            if n > 15 || s.len() > 3 || (s.len() == 3 && s.as_bytes()[1] == b'0') {
                return None;
            }
            n
        }
    })
}

fn cond(s: &str) -> Option<Cond> {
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

/// Mnemonics, longest first where one is a prefix of another.  The flag says whether an `s`
/// suffix is allowed.
const BASES: &[(&str, bool)] = &[
    ("uxtab16", false),
    ("sxtab16", false),
    ("uxtb16", false),
    ("sxtb16", false),
    ("uxtab", false),
    ("uxtah", false),
    ("sxtab", false),
    ("sxtah", false),
    ("cpsid", false),
    ("cpsie", false),
    ("umull", false),
    ("ubfx", false),
    ("sbfx", false),
    ("umlal", false),
    ("umaal", false),
    ("smull", false),
    ("smlal", false),
    ("ldrsb", false),
    ("ldrsh", false),
    ("ldmia", false),
    ("stmea", false),
    ("ldmfd", false),
    ("ldmdb", false),
    ("ldmea", false),
    ("stmia", false),
    ("stmdb", false),
    ("stmfd", false),
    ("rev16", false),
    ("revsh", false),
    ("yield", false),
    ("ldrb", false),
    ("ldrh", false),
    ("ldrd", false),
    ("strb", false),
    ("strh", false),
    ("strd", false),
    ("push", false),
    ("movw", false),
    ("movt", false),
    ("cbnz", false),
    ("bkpt", false),
    ("uxtb", false),
    ("uxth", false),
    ("sxtb", false),
    ("sxth", false),
    ("udiv", false),
    ("sdiv", false),
    ("rbit", false),
    ("bfi", false),
    ("bfc", false),
    ("mov", true),
    ("mvn", true),
    ("add", true),
    ("adc", true),
    ("sub", true),
    ("sbc", true),
    ("rsb", true),
    ("neg", true),
    ("and", true),
    ("orr", true),
    ("orn", true),
    ("eor", true),
    ("bic", true),
    ("lsl", true),
    ("lsr", true),
    ("asr", true),
    ("ror", true),
    ("mul", true),
    ("mla", false),
    ("mls", false),
    ("cmp", false),
    ("cmn", false),
    ("tst", false),
    ("teq", false),
    ("ldr", false),
    ("ldm", false),
    ("str", false),
    ("stm", false),
    ("pop", false),
    ("blx", false),
    ("cbz", false),
    ("tbb", false),
    ("tbh", false),
    ("adr", false),
    ("nop", false),
    ("svc", false),
    ("udf", false),
    ("wfi", false),
    ("wfe", false),
    ("sev", false),
    ("dsb", false),
    ("dmb", false),
    ("isb", false),
    ("mrs", false),
    ("msr", false),
    ("rev", false),
    ("clz", false),
    ("bx", false),
    ("bl", false),
    ("b", false),
];

/// Split a mnemonic into its base, the `s` suffix and the condition.
fn mnemonic(m: &str) -> Option<(&'static str, bool, Cond)> {
    let m = m.strip_suffix(".n").or_else(|| m.strip_suffix(".w")).unwrap_or(m);
    for &(base, may_s) in BASES {
        let Some(rest) = m.strip_prefix(base) else { continue };
        if rest.is_empty() {
            return Some((base, false, Cond::Al));
        }
        if rest == "s" && may_s {
            return Some((base, true, Cond::Al));
        }
        if let Some(c) = cond(rest) {
            return Some((base, false, c));
        }
        if may_s && rest.len() == 3 {
            // unified: `s` then the condition; the older syntax has them the other way round
            if let Some(c) = rest.strip_prefix('s').and_then(cond) {
                return Some((base, true, c));
            }
            if let Some(c) = rest.strip_suffix('s').and_then(cond) {
                return Some((base, true, c));
            }
        }
    }
    None
}

fn sysm(name: &str) -> Option<u8> {
    Some(match name.split('_').next().unwrap_or(name) {
        "apsr" => 0,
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
        "basepri" if name == "basepri_max" => 18,
        "basepri" => 17,
        "faultmask" => 19,
        "control" => 20,
        _ => return None,
    })
}

struct Parser {
    /// The names given a value so far, each with the 64 bits GNU as computes with (`.equ n, -4`
    /// then `n / 2` is -2, and `n >> 40` has the sign's bits: 32 bits would not say so).
    equs: HashMap<String, u64>,
    /// The names used before the statement that gives them their value: see `forward_values`.
    forward: HashMap<String, u64>,
    /// The names the text gives a value (`.set`, `.equ`, `=`) that a use before that value is
    /// known cannot be resolved for (see `forward_values`): such a use is an error, never the
    /// value a symbol of that name has in the binary.
    unresolved: std::collections::HashSet<String>,
    /// How many times each numeric local label has been defined so far.
    locals: HashMap<String, u32>,
    /// The label `.` (the location counter) stands for in the statement being read: one
    /// made up for the place the statement's item starts at, put there if it is used.
    here: Option<String>,
    here_used: std::cell::Cell<bool>,
    heres: u32,
}

/// The prefix of the labels made up for `.`: no name of the source can start so.
const HERE: &str = ".\u{1}";

impl Parser {
    /// A number, or a name given a value: the 64 bits GNU as has for it, of which a use takes
    /// the low ones (an immediate, a datum of its size).
    fn number(&self, s: &str) -> Option<u64> {
        let s = s.trim();
        let (neg, s) = match s.strip_prefix('-') {
            Some(r) => (true, r.trim()),
            None => (false, s.strip_prefix('+').unwrap_or(s).trim()),
        };
        let v = if s.len() == 3 && s.starts_with('\'') && s.ends_with('\'') {
            // A character constant.  (`'\'` is the escape of a quote for GNU as, 0x27: an
            // escape is not read.)
            match s.as_bytes()[1] {
                b'\\' => return None,
                c => c as u64,
            }
        } else if s.starts_with(|c: char| c.is_ascii_digit()) {
            // An integer as GNU as reads it (`0x12`, `0b101`, octal `010`, a C suffix: see
            // `assembler::integer`).  One of more than 32 bits is not read: GNU as keeps 64
            // and each use takes what it holds, a datum with a warning.
            u32::try_from(super::assembler::integer(s)?).ok()? as u64
        } else {
            // (a name not given a value yet: the value its one definition further on gives it)
            *self.equs.get(s).or_else(|| self.forward.get(s))?
        };
        Some(if neg { v.wrapping_neg() } else { v })
    }

    /// A new label for `.`, for the item about to be read.
    fn fresh_here(&mut self) -> String {
        self.heres += 1;
        let name = format!("{HERE}{}", self.heres);
        self.here = Some(name.clone());
        self.here_used.set(false);
        name
    }

    /// The name a symbol reference stands for (numeric local labels resolved, `.` the
    /// location counter).
    fn symbol(&self, s: &str) -> Option<String> {
        let s = s.trim();
        if s == "." {
            self.here_used.set(true);
            return self.here.clone();
        }
        if let Some((n, backward)) = super::assembler::local_label_ref(s) {
            let k = self.locals.get(n).copied().unwrap_or(0);
            return match backward {
                true if k > 0 => Some(format!("{n}\u{1}{k}")),
                true => None,
                false => Some(format!("{n}\u{1}{}", k + 1)),
            };
        }
        let ok = !s.is_empty()
            && !s.starts_with(|c: char| c.is_ascii_digit())
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$'));
        ok.then(|| s.to_string())
    }

    /// `number`, `symbol`, `symbol + number`, `symbol - number`, sums of numbers, one
    /// symbol less another (`. - start`), and any other absolute expression (`abs_expr`).
    fn value(&self, s: &str) -> Result<Val, String> {
        self.value_terms(s).or_else(|e| {
            let t = s.trim();
            self.abs_expr(t.strip_prefix('#').unwrap_or(t)).map(Val::Imm).ok_or(e)
        })
    }

    /// The value a statement gives a name (`.equ`, `.set`, `=`): a constant, with the 64 bits
    /// GNU as keeps for it (see `equs`).
    fn constant(&self, s: &str) -> Result<u64, String> {
        match self.terms(s) {
            Ok((None, None, k)) => Ok(k),
            Ok(_) => Err(format!("`{s}` is not a constant")),
            Err(e) => {
                let t = s.trim();
                self.abs_expr64(t.strip_prefix('#').unwrap_or(t)).ok_or(e)
            }
        }
    }

    fn data_value(&self, s: &str) -> Result<Val, String> {
        if let Some((a, b)) = table_entry_labels(s)
            && self.symbol(a).is_some()
            && self.symbol(b).is_some()
            && let (Val::Sym(a, 0), Val::Sym(b, 0)) = (self.value_terms(a)?, self.value_terms(b)?)
        {
            return Ok(Val::HalfDiff(a, b));
        }
        self.value(s)
    }

    fn value_terms(&self, s: &str) -> Result<Val, String> {
        Ok(match self.terms(s)? {
            (Some(name), None, k) => Val::Sym(name, k as i32),
            (Some(name), Some(other), k) => Val::Diff(name, other, k as i32),
            (None, _, k) => Val::Imm(k as u32),
        })
    }

    /// A sum of terms: the symbol added, the symbol taken off, and the constant (64 bits).
    fn terms(&self, s: &str) -> Result<(Option<String>, Option<String>, u64), String> {
        let s = s.trim();
        let s = s.strip_prefix('#').unwrap_or(s).trim();
        let s = s.strip_prefix('(').and_then(|x| x.strip_suffix(')')).unwrap_or(s);
        let mut terms: Vec<(bool, &str)> = Vec::new();
        let (mut start, mut neg) = (0, false);
        for (i, c) in s.char_indices() {
            if (c == '+' || c == '-') && i > start && !s[start..i].trim().is_empty() {
                terms.push((neg, s[start..i].trim()));
                neg = c == '-';
                start = i + 1;
            } else if (c == '+' || c == '-') && s[start..i].trim().is_empty() {
                neg ^= c == '-';
                start = i + 1;
            }
        }
        terms.push((neg, s[start..].trim()));
        let (mut sym, mut less, mut k) = (None, None, 0u64);
        for (neg, t) in terms {
            if self.number(t).is_none()
                && let Some(name) = self.symbol(t)
                && self.unresolved.contains(&name)
            {
                return Err(format!("`{name}` is used before its value is known"));
            }
            if let Some(v) = self.number(t) {
                k = if neg { k.wrapping_sub(v) } else { k.wrapping_add(v) };
            } else if let (Some(name), false, true) = (self.symbol(t), neg, sym.is_none()) {
                sym = Some(name);
            } else if let (Some(name), true, true) = (self.symbol(t), neg, less.is_none()) {
                less = Some(name);
            } else {
                return Err(format!("expression `{s}`"));
            }
        }
        match (sym, less) {
            (None, Some(_)) => Err(format!("expression `{s}`")),
            (sym, less) => Ok((sym, less, k)),
        }
    }

    /// An absolute expression as GNU as evaluates it (`#~7`, `#(1 << 4) | 3`): numbers,
    /// `.equ` names, unary `-` `+` `~`, parentheses and the binary operators by GNU as's
    /// precedence (as manual, "Infix Operators"): `* / % << >>` bind tightest, then
    /// `| & ^ !` (`a ! b` is `a | ~b`), then `+ -`.  Arithmetic is on 64 bits (`>>` logical),
    /// the result taken modulo 2^32 as an instruction's immediate is.  None for anything
    /// else (a symbol, a comparison, a division by zero).
    fn abs_expr(&self, s: &str) -> Option<u32> {
        self.abs_expr64(s).map(|v| v as u32)
    }

    /// [`Parser::abs_expr`] before it is taken modulo 2^32.
    fn abs_expr64(&self, s: &str) -> Option<u64> {
        let mut toks: Vec<&str> = Vec::new();
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            if c.is_ascii_whitespace() {
                i += 1;
            } else if c == b'\'' {
                // A character constant: 'c' (or 'c, as GNU as also takes it).
                let end = if b.get(i + 2) == Some(&b'\'') { i + 3 } else { i + 2 };
                toks.push(s.get(i..end.min(b.len()))?);
                i = end;
            } else if c.is_ascii_alphanumeric() || c == b'_' || c == b'.' || c == b'$' {
                let st = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'.' | b'$')) {
                    i += 1;
                }
                toks.push(&s[st..i]);
            } else if (c == b'<' || c == b'>') && b.get(i + 1) == Some(&c) {
                toks.push(&s[i..i + 2]);
                i += 2;
            } else if b"+-~*/%|&^!()".contains(&c) {
                toks.push(&s[i..i + 1]);
                i += 1;
            } else {
                return None;
            }
        }
        let mut pos = 0;
        let v = self.expr_level(&toks, &mut pos, 0)?;
        (pos == toks.len()).then_some(v)
    }

    fn expr_level(&self, toks: &[&str], pos: &mut usize, level: u8) -> Option<u64> {
        const LEVELS: [&[&str]; 3] = [&["+", "-"], &["|", "&", "^", "!"], &["*", "/", "%", "<<", ">>"]];
        if level as usize == LEVELS.len() {
            return self.expr_unary(toks, pos);
        }
        let mut v = self.expr_level(toks, pos, level + 1)?;
        while let Some(&op) = toks.get(*pos).filter(|t| LEVELS[level as usize].contains(t)) {
            *pos += 1;
            let r = self.expr_level(toks, pos, level + 1)?;
            v = match op {
                "+" => v.wrapping_add(r),
                "-" => v.wrapping_sub(r),
                "|" => v | r,
                "&" => v & r,
                "^" => v ^ r,
                "!" => v | !r,
                "*" => v.wrapping_mul(r),
                "/" => (v as i64).checked_div(r as i64)? as u64,
                "%" => (v as i64).checked_rem(r as i64)? as u64,
                "<<" => v.checked_shl(u32::try_from(r).ok()?).unwrap_or(0),
                _ => v.checked_shr(u32::try_from(r).ok()?).unwrap_or(0),
            };
        }
        Some(v)
    }

    fn expr_unary(&self, toks: &[&str], pos: &mut usize) -> Option<u64> {
        let t = *toks.get(*pos)?;
        *pos += 1;
        Some(match t {
            "-" => self.expr_unary(toks, pos)?.wrapping_neg(),
            "+" => self.expr_unary(toks, pos)?,
            "~" => !self.expr_unary(toks, pos)?,
            "(" => {
                let v = self.expr_level(toks, pos, 0)?;
                if toks.get(*pos) != Some(&")") {
                    return None;
                }
                *pos += 1;
                v
            }
            // (a number, or a name `.equ` gave a value, with its 64 bits)
            _ => self.number(t)?,
        })
    }

    fn imm(&self, s: &str) -> Result<u32, String> {
        match self.value(s)? {
            Val::Imm(v) => Ok(v),
            _ => Err(format!("`{s}` is not a constant")),
        }
    }
}

/// GCC writes the halfword distance as a parenthesized label difference.
/// A bare `a-b/2` has a different meaning. Each reader resolves the two
/// names in its own label scope and checks the entry after layout.
pub(super) fn table_entry_labels(s: &str) -> Option<(&str, &str)> {
    let (diff, divisor) = s.rsplit_once('/')?;
    if divisor.trim() != "2" {
        return None;
    }
    let (target, base) = diff.trim().strip_prefix('(')?.strip_suffix(')')?.split_once('-')?;
    Some((target.trim(), base.trim()))
}

/// Split at top-level commas (not inside brackets or braces).
fn operands(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0i32, 0);
    for (i, c) in s.char_indices() {
        match c {
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    if !s[start..].trim().is_empty() {
        out.push(s[start..].trim());
    }
    out
}

fn shift_kind(s: &str) -> Option<Shift> {
    Some(match s {
        "lsl" | "asl" => Shift::Lsl,
        "lsr" => Shift::Lsr,
        "asr" => Shift::Asr,
        "ror" => Shift::Ror,
        _ => return None,
    })
}

fn bad<T>(what: &str) -> Result<T, String> {
    Err(what.to_string())
}

impl Parser {
    /// `#imm` | `rm` | `rm, <shift> #n` | `rm, rrx`
    fn operand2(&self, a: &[&str]) -> Result<Operand, String> {
        match a {
            [x] => match reg(x) {
                Some(rm) => Ok(Operand::Reg {
                    rm,
                    shift: Shift::Lsl,
                    amount: 0,
                }),
                None => Ok(Operand::Imm {
                    value: self.imm(x)?,
                    carry: None,
                }),
            },
            [x, sh] => {
                let rm = reg(x).ok_or("register expected")?;
                if *sh == "rrx" {
                    return Ok(Operand::Reg {
                        rm,
                        shift: Shift::Rrx,
                        amount: 1,
                    });
                }
                let (kind, n) = sh.split_once(char::is_whitespace).ok_or("shift expected")?;
                let shift = shift_kind(kind).ok_or("shift expected")?;
                let amount = self.imm(n)?;
                if amount > 32 || reg(n).is_some() {
                    return bad("shift amount");
                }
                Ok(Operand::Reg {
                    rm,
                    shift,
                    amount: amount as u8,
                })
            }
            _ => bad("operand"),
        }
    }

    /// A register list: names and ranges `ra-rb` with `ra` below `rb`, as GNU as reads them
    /// (`{r1-r1}`, `{r3-r1}` and an empty item are errors there).
    fn reglist(&self, s: &str) -> Result<u16, String> {
        let inner = s
            .trim()
            .strip_prefix('{')
            .and_then(|x| x.strip_suffix('}'))
            .ok_or("register list expected")?;
        let mut regs = 0u16;
        for part in inner.split(',') {
            let part = part.trim();
            let (a, b) = match part.split_once('-') {
                Some((a, b)) => (reg(a), reg(b)),
                None => (reg(part), reg(part)),
            };
            let (Some(a), Some(b)) = (a, b) else {
                return bad("register list");
            };
            if a > b || (a == b && part.contains('-')) {
                return bad("register list");
            }
            for r in a..=b {
                regs |= 1 << r;
            }
        }
        Ok(regs)
    }

    /// The addressing mode of a load or store: the operands after the register.
    fn address(&self, a: &[&str]) -> Result<(Addr, Option<Val>), String> {
        let first = a.first().ok_or("address expected")?;
        if !first.starts_with('[') {
            if a.len() != 1 {
                return bad("address");
            }
            return Ok((Addr::Lit(0), Some(self.value(first)?)));
        }
        let close = first.find(']').ok_or("`]` expected")?;
        let inner = operands(&first[1..close]);
        let after = first[close + 1..].trim();
        let rn = reg(inner.first().ok_or("base register expected")?).ok_or("base register expected")?;
        let pre = match after {
            "" => false,
            "!" => true,
            _ => return bad("address"),
        };
        let offset = match &inner[1..] {
            [] => Offset::Imm(0),
            [x] => match reg(x) {
                Some(rm) => Offset::Reg { rm, shift: 0 },
                None => Offset::Imm(self.imm(x)? as i32),
            },
            [x, sh] => {
                let rm = reg(x).ok_or("index register expected")?;
                let n = sh.strip_prefix("lsl").ok_or("lsl expected")?;
                let n = self.imm(n)?;
                if n > 3 {
                    return bad("index shift");
                }
                Offset::Reg { rm, shift: n as u8 }
            }
            _ => return bad("address"),
        };
        match &a[1..] {
            [] => Ok((
                Addr::Base {
                    rn,
                    offset,
                    index: true,
                    wback: pre,
                },
                None,
            )),
            [post] if inner.len() == 1 && !pre => Ok((
                Addr::Base {
                    rn,
                    offset: Offset::Imm(self.imm(post)? as i32),
                    index: false,
                    wback: true,
                },
                None,
            )),
            _ => bad("address"),
        }
    }

    fn dual(&self, a: &[&str], load: bool) -> Result<Item, String> {
        let rt = reg(a.first().ok_or("register expected")?).ok_or("register expected")?;
        // GNU as supplies the consecutive register when Rt2 is omitted.
        let (rt2, address) = match a.get(1).and_then(|s| reg(s)) {
            Some(rt2) => (rt2, &a[2..]),
            None => (rt + 1, &a[1..]),
        };
        if matches!(rt, 13 | 15) || matches!(rt2, 13 | 15) || (load && rt == rt2) {
            return bad("invalid dual transfer registers");
        }
        let (addr, sym) = self.address(address)?;
        match addr {
            Addr::Lit(_) if load => {}
            Addr::Base {
                rn,
                offset: Offset::Imm(n),
                wback,
                ..
            } if n % 4 == 0
                && (-1020..=1020).contains(&n)
                && (rn != 15 || (load && !wback))
                && !(wback && (rn == rt || rn == rt2)) => {}
            _ => return bad("invalid dual transfer address"),
        }
        let op = if load {
            Op::LoadDual { rt, rt2, addr }
        } else {
            Op::StoreDual { rt, rt2, addr }
        };
        Ok(Item::Insn(op, sym))
    }

    fn table_branch(&self, rest: &str, half: bool) -> Result<Item, String> {
        let inner = rest
            .trim()
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .ok_or("table address expected")?;
        let args = operands(inner);
        let (base, index) = match args.as_slice() {
            [base, index] => (base, index),
            [base, index, shift] if half && shift.strip_prefix("lsl").is_some_and(|n| self.imm(n) == Ok(1)) => {
                (base, index)
            }
            _ => return bad("invalid table branch address"),
        };
        let rn = reg(base).filter(|r| *r != 13).ok_or("table base register expected")?;
        let rm = reg(index)
            .filter(|r| !matches!(r, 13 | 15))
            .ok_or("table index register expected")?;
        Ok(Item::Insn(Op::TableBranch { rn, rm, half }, None))
    }

    /// [`Parser::insn`] for operands written in capitals (`MOVS R0, #1`, `LDR R0, =Start`):
    /// read in lower case, as the names of registers are, but for what the case of a letter
    /// says.  A symbol keeps the name the statement writes (`Start` is not `start`); a name
    /// that only lower case makes one with a value is not read (`.equ mask, 1` does not
    /// define `MASK`); a character and a reference to a local label are left as they are
    /// written (`assembler::lower`).
    fn insn_in_capitals(&self, m: &str, rest: &str) -> Option<Item> {
        let mut low = super::assembler::lower(rest);
        let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$');
        let words = || rest.split(|c| !word(c)).filter(|w| !w.is_empty());
        let valued = |w: &str| self.equs.contains_key(w) || self.forward.contains_key(w);
        for w in words() {
            if valued(w) {
                // A name with a value, as it is written.  (Lower case changes no length.)
                let at = w.as_ptr() as usize - rest.as_ptr() as usize;
                low.replace_range(at..at + w.len(), w);
            } else if valued(&w.to_ascii_lowercase()) {
                return None;
            }
        }
        let mut item = self.insn(m, &low).ok()?;
        let val = match &mut item {
            Item::Insn(_, v) => v.as_mut(),
            Item::LoadLit(_, v) | Item::Data(_, v) | Item::Half { val: v, .. } => Some(v),
            _ => None,
        };
        let names: Vec<&mut String> = match val {
            Some(Val::Sym(a, _)) => vec![a],
            Some(Val::Diff(a, b, _)) | Some(Val::HalfDiff(a, b)) => vec![a, b],
            _ => Vec::new(),
        };
        for name in names {
            // (a name with `\u{1}` is the front end's own, of a local label or of `.`)
            if name.contains('\u{1}') {
                continue;
            }
            // The name as the statement writes it: one spelling, or the reading is none.
            let mut written = words().filter(|w| w.to_ascii_lowercase() == *name);
            let first = written.next()?;
            if written.any(|w| w != first) {
                return None;
            }
            *name = first.to_string();
        }
        Some(item)
    }

    fn insn(&self, m: &str, rest: &str) -> Result<Item, String> {
        // IT blocks: `it`, `ite`, `itt`, `itete`, ...
        if m.starts_with("it") && m.len() <= 5 && m[2..].chars().all(|c| c == 't' || c == 'e') {
            let c = cond(rest.trim()).ok_or("condition expected")?;
            let c0 = c as u8 & 1;
            let mut mask = 0u8;
            let n = m.len() - 2;
            for (i, x) in m[2..].chars().enumerate() {
                let bit = if x == 't' { c0 } else { c0 ^ 1 };
                mask |= bit << (3 - i);
            }
            mask |= 1 << (3 - n);
            return Ok(Item::Insn(Op::It { cond: c, mask }, None));
        }
        let (base, s, c) = mnemonic(m).ok_or("unknown instruction")?;
        let a = operands(rest);
        let r = |i: usize| -> Result<Reg, String> {
            a.get(i)
                .and_then(|x| reg(x))
                .ok_or_else(|| "register expected".to_string())
        };
        let plain = |op: Op| Ok(Item::Insn(op, None));
        let dp = |op: DpOp| -> Result<Item, String> {
            // three operands, or two with the destination as first source
            let three = a.len() >= 3
                && reg(a[1]).is_some()
                && shift_kind(a[2].split_whitespace().next().unwrap_or("")).is_none()
                && a[2] != "rrx";
            let (rd, rn, src) = if three {
                (r(0)?, r(1)?, self.operand2(&a[2..])?)
            } else {
                (r(0)?, r(0)?, self.operand2(&a[1..])?)
            };
            if rn == 15 || matches!(src, Operand::Reg { rm: 15, .. }) && rd != 15 && op != DpOp::Add {
                return bad("pc as an operand");
            }
            Ok(Item::Insn(
                Op::Dp {
                    op,
                    s,
                    rd: Some(rd),
                    rn: Some(rn),
                    src,
                },
                None,
            ))
        };
        let shift = |shift: Shift| -> Result<Item, String> {
            let (rd, rm, amt) = match a.len() {
                3 => (r(0)?, r(1)?, a[2]),
                2 => (r(0)?, r(0)?, a[1]),
                _ => return bad("operands"),
            };
            if let Some(rs) = reg(amt) {
                return plain(Op::ShiftReg {
                    shift,
                    s,
                    rd,
                    rn: rm,
                    rm: rs,
                });
            }
            let amount = self.imm(amt)?;
            if amount > 32 {
                return bad("shift amount");
            }
            plain(Op::Dp {
                op: DpOp::Mov,
                s,
                rd: Some(rd),
                rn: None,
                src: Operand::Reg {
                    rm,
                    shift,
                    amount: amount as u8,
                },
            })
        };
        let test = |op: DpOp| -> Result<Item, String> {
            plain(Op::Dp {
                op,
                s: true,
                rd: None,
                rn: Some(r(0)?),
                src: self.operand2(&a[1.min(a.len())..])?,
            })
        };
        let mem = |size: u8, signed: bool, load: bool| -> Result<Item, String> {
            let rt = r(0)?;
            if load && size == 4 && a.len() == 2 && a[1].starts_with('=') {
                return Ok(Item::LoadLit(rt, self.value(&a[1][1..])?));
            }
            let (addr, sym) = self.address(&a[1.min(a.len())..])?;
            if !load && sym.is_some() {
                return bad("store to a label");
            }
            Ok(Item::Insn(
                if load {
                    Op::Load { rt, size, signed, addr }
                } else {
                    Op::Store { rt, size, addr }
                },
                sym,
            ))
        };
        // A load or store of several registers: `ldm`, `ldmdb`, `stm`, `stmdb`, `push` or
        // `pop` (`kind`).  A statement GNU as has no instruction for is not read: SP in the
        // list, PC stored, PC and LR both loaded, a base that is both loaded and written back,
        // PC as the base (`assembler::multi_as`, in the unified syntax of ARMv7-M, where
        // every form of the family exists).  The operation is what is compared, whatever its
        // encoding: of one register, GNU as makes a `ldr` or `str` (see `canon`).
        let multi = |kind: &str| -> Result<Item, String> {
            let (rn, wback, regs) = match (kind, a.as_slice()) {
                ("push" | "pop", _) => (13, true, self.reglist(rest)?),
                (_, [base, list]) => {
                    let (base, wback) = match base.strip_suffix('!') {
                        Some(b) => (b.trim_end(), true),
                        None => (*base, false),
                    };
                    (reg(base).ok_or("register expected")?, wback, self.reglist(list)?)
                }
                _ => return bad("operands"),
            };
            let wide = match m.rsplit_once('.') {
                Some((_, "w")) => Some(true),
                Some((_, "n")) => Some(false),
                _ => None,
            };
            super::assembler::multi_as(kind, rn as u32, wback, regs as u32, wide, super::assembler::Target::V7M)?;
            let before = matches!(kind, "ldmdb" | "stmdb" | "push");
            plain(if matches!(kind, "ldm" | "ldmdb" | "pop") {
                Op::LoadMulti {
                    rn,
                    regs,
                    wback,
                    before,
                }
            } else {
                Op::StoreMulti {
                    rn,
                    regs,
                    wback,
                    before,
                }
            })
        };
        let two = |f: fn(Reg, Reg) -> Op| -> Result<Item, String> { plain(f(r(0)?, r(1)?)) };
        let small = |max: u32| -> Result<u8, String> {
            let v = self.imm(a.first().ok_or("operand expected")?)?;
            if v > max {
                bad("operand out of range")
            } else {
                Ok(v as u8)
            }
        };
        let none = |op: Op| -> Result<Item, String> { if a.is_empty() { plain(op) } else { bad("operands") } };
        let barrier = |mk: fn(u8) -> SysOp| -> Result<Item, String> {
            let option = match a[..] {
                [] => 15,
                [x] => match crate::thumb::assembler::barrier_option(x) {
                    Some(o) => o,
                    None => self.imm(x).map_err(|_| "barrier option".to_string())?,
                },
                _ => return bad("barrier option"),
            };
            match u8::try_from(option) {
                Ok(o) if o < 16 => plain(Op::Sys(mk(o))),
                _ => bad("barrier option"),
            }
        };
        match base {
            "mov" | "mvn" => {
                if a.len() < 2 {
                    return bad("operands");
                }
                plain(Op::Dp {
                    op: if base == "mov" { DpOp::Mov } else { DpOp::Mvn },
                    s,
                    rd: Some(r(0)?),
                    rn: None,
                    src: self.operand2(&a[1..])?,
                })
            }
            "movw" | "movt" => {
                let x = a.get(1).ok_or("operands")?;
                let t = x.trim().strip_prefix('#').unwrap_or(x).trim_start();
                // `movw rd, #:lower16:value` / `movt rd, #:upper16:value`: the low or high 16
                // bits of the value (relocations R_ARM_THM_MOVW_ABS_NC / R_ARM_THM_MOVT_ABS for
                // a symbol).  GNU as takes no other pairing.
                let upper = base == "movt";
                let half = (t.get(..9))
                    .filter(|p| p.eq_ignore_ascii_case(if upper { ":upper16:" } else { ":lower16:" }))
                    .map(|_| (upper, &t[9..]));
                let (v, half) = match half {
                    Some((upper, rest)) => match self.value(rest)? {
                        Val::Imm(v) => (if upper { v >> 16 } else { v & 0xffff }, None),
                        val => (0, Some((val, upper))),
                    },
                    None => (self.imm(x)?, None),
                };
                if v > 0xffff {
                    return bad("operand out of range");
                }
                let rd = r(0)?;
                let op = if base == "movw" {
                    Op::Dp {
                        op: DpOp::Mov,
                        s: false,
                        rd: Some(rd),
                        rn: None,
                        src: Operand::Imm { value: v, carry: None },
                    }
                } else {
                    Op::Movt { rd, imm: v as u16 }
                };
                Ok(match half {
                    Some((val, upper)) => Item::Half { op, val, upper },
                    None => Item::Insn(op, None),
                })
            }
            "add" => dp(DpOp::Add),
            "adc" => dp(DpOp::Adc),
            "sub" => dp(DpOp::Sub),
            "sbc" => dp(DpOp::Sbc),
            "rsb" => dp(DpOp::Rsb),
            "and" => dp(DpOp::And),
            "orr" => dp(DpOp::Orr),
            "orn" => dp(DpOp::Orn),
            "eor" => dp(DpOp::Eor),
            "bic" => dp(DpOp::Bic),
            "neg" => plain(Op::Dp {
                op: DpOp::Rsb,
                s,
                rd: Some(r(0)?),
                rn: Some(if a.len() == 1 { r(0)? } else { r(1)? }),
                src: Operand::Imm { value: 0, carry: None },
            }),
            "cmp" => test(DpOp::Sub),
            "cmn" => test(DpOp::Add),
            "tst" => test(DpOp::And),
            "teq" => test(DpOp::Eor),
            "lsl" => shift(Shift::Lsl),
            "lsr" => shift(Shift::Lsr),
            "asr" => shift(Shift::Asr),
            "ror" => shift(Shift::Ror),
            "mul" => {
                let (rd, rn, rm) = if a.len() == 2 {
                    (r(0)?, r(0)?, r(1)?)
                } else {
                    (r(0)?, r(1)?, r(2)?)
                };
                plain(Op::Mul { s, rd, rn, rm })
            }
            "mla" => plain(Op::Mla {
                rd: r(0)?,
                rn: r(1)?,
                rm: r(2)?,
                ra: r(3)?,
            }),
            "mls" => plain(Op::Mls {
                rd: r(0)?,
                rn: r(1)?,
                rm: r(2)?,
                ra: r(3)?,
            }),
            "umull" | "umlal" | "smull" | "smlal" | "umaal" if a.len() != 4 => bad("operands"),
            "ubfx" | "sbfx" | "bfi" if a.len() != 4 => bad("operands"),
            "bfc" if a.len() != 3 => bad("operands"),
            "ubfx" | "sbfx" | "bfi" | "bfc" => {
                let n = a.len();
                let (lsb, width) = (self.imm(a[n - 2])?, self.imm(a[n - 1])?);
                if lsb > 31 || width == 0 || lsb + width > 32 {
                    return bad("bit field");
                }
                let (rd, lsb, width) = (r(0)?, lsb as u8, width as u8);
                plain(match base {
                    "bfc" => Op::Bfc { rd, lsb, width },
                    "bfi" => Op::Bfi {
                        rd,
                        rn: r(1)?,
                        lsb,
                        width,
                    },
                    _ => Op::Bfx {
                        signed: base == "sbfx",
                        rd,
                        rn: r(1)?,
                        lsb,
                        width,
                    },
                })
            }
            "umaal" => plain(Op::Umaal {
                rdlo: r(0)?,
                rdhi: r(1)?,
                rn: r(2)?,
                rm: r(3)?,
            }),
            "umull" | "umlal" | "smull" | "smlal" => plain(Op::MulLong {
                signed: base.starts_with('s'),
                accumulate: base.ends_with("al"),
                rdlo: r(0)?,
                rdhi: r(1)?,
                rn: r(2)?,
                rm: r(3)?,
            }),
            "udiv" | "sdiv" => {
                let (rd, rn, rm) = if a.len() == 2 {
                    (r(0)?, r(0)?, r(1)?)
                } else {
                    (r(0)?, r(1)?, r(2)?)
                };
                plain(Op::Div {
                    signed: base == "sdiv",
                    rd,
                    rn,
                    rm,
                })
            }
            "ldr" => mem(4, false, true),
            "ldrb" => mem(1, false, true),
            "ldrh" => mem(2, false, true),
            "ldrsb" => mem(1, true, true),
            "ldrsh" => mem(2, true, true),
            "str" => mem(4, false, false),
            "strb" => mem(1, false, false),
            "strh" => mem(2, false, false),
            "ldrd" | "strd" => self.dual(&a, base == "ldrd"),
            "tbb" | "tbh" => self.table_branch(rest, base == "tbh"),
            "push" | "pop" => multi(base),
            "ldm" | "ldmia" | "ldmfd" => multi("ldm"),
            "ldmdb" | "ldmea" => multi("ldmdb"),
            "stm" | "stmia" | "stmea" => multi("stm"),
            "stmdb" | "stmfd" => multi("stmdb"),
            "b" => Ok(Item::Insn(
                Op::B { cond: c, target: 0 },
                Some(self.value(a.first().ok_or("target expected")?)?),
            )),
            "bl" => Ok(Item::Insn(
                Op::Bl { target: 0 },
                Some(self.value(a.first().ok_or("target expected")?)?),
            )),
            "bx" => plain(Op::Bx { rm: r(0)? }),
            "blx" => plain(Op::Blx { rm: r(0)? }),
            "cbz" | "cbnz" => Ok(Item::Insn(
                Op::Cbz {
                    nonzero: base == "cbnz",
                    rn: r(0)?,
                    target: 0,
                },
                Some(self.value(a.get(1).ok_or("target expected")?)?),
            )),
            "adr" => Ok(Item::Insn(
                Op::Adr { rd: r(0)?, target: 0 },
                Some(self.value(a.get(1).ok_or("label expected")?)?),
            )),
            "uxtb" | "uxth" | "sxtb" | "sxth" | "uxtab" | "uxtah" | "sxtab" | "sxtah" | "uxtb16" | "sxtb16"
            | "uxtab16" | "sxtab16" => {
                let signed = base.starts_with('s');
                let rd = r(0)?;
                let (rn, rm, used) = if base.contains("xta") {
                    (Some(r(1)?), r(2)?, 3)
                } else if a.len() == 1 && !base.ends_with("16") {
                    (None, rd, 1)
                } else {
                    (None, r(1)?, 2)
                };
                if rd == 15 || rm == 15 || rn == Some(15) || rest.trim_end().ends_with(',') {
                    return bad("extend operands");
                }
                let rotation = match &a[used..] {
                    [] => 0,
                    [rot] => {
                        // GNU as also accepts the compact spelling `ror#8`.
                        let n = rot
                            .strip_prefix("ror")
                            .filter(|n| n.starts_with('#') || n.starts_with(char::is_whitespace))
                            .ok_or("expected ror")?;
                        match self.imm(n.trim_start())? {
                            bits @ (0 | 8 | 16 | 24) => bits as u8,
                            _ => return bad("extend rotation"),
                        }
                    }
                    _ => return bad("extend operands"),
                };
                if base.ends_with("16") {
                    plain(Op::Extend16 {
                        signed,
                        rd,
                        rn,
                        rm,
                        rotation,
                    })
                } else {
                    let size = if base.ends_with('b') { 1 } else { 2 };
                    plain(Op::Extend {
                        signed,
                        size,
                        rd,
                        rn,
                        rm,
                        rotation,
                    })
                }
            }
            "rev" => two(|rd, rm| Op::Rev { rd, rm }),
            "rev16" => two(|rd, rm| Op::Rev16 { rd, rm }),
            "revsh" => two(|rd, rm| Op::Revsh { rd, rm }),
            "clz" => two(|rd, rm| Op::Clz { rd, rm }),
            "rbit" => two(|rd, rm| Op::Rbit { rd, rm }),
            "nop" => none(Op::Nop),
            "bkpt" => Ok(Item::Insn(Op::Bkpt(small(255)?), None)),
            "svc" => Ok(Item::Insn(Op::Svc(small(255)?), None)),
            "udf" => plain(Op::Udf),
            "wfi" => none(Op::Sys(SysOp::Wfi)),
            "wfe" => none(Op::Sys(SysOp::Wfe)),
            "sev" => none(Op::Sys(SysOp::Sev)),
            "yield" => none(Op::Sys(SysOp::Yield)),
            "dsb" => barrier(SysOp::Dsb),
            "dmb" => barrier(SysOp::Dmb),
            "isb" => barrier(SysOp::Isb),
            "cpsid" | "cpsie" => {
                let (i, f) = match a[..] {
                    ["i"] => (true, false),
                    ["f"] => (false, true),
                    ["if"] | ["fi"] => (true, true),
                    _ => return bad("interrupt flags"),
                };
                plain(Op::Sys(SysOp::Cps {
                    enable: base == "cpsie",
                    i,
                    f,
                }))
            }
            "mrs" => plain(Op::Sys(SysOp::Mrs {
                rd: r(0)?,
                sysm: a.get(1).and_then(|x| sysm(x)).ok_or("special register expected")?,
            })),
            "msr" => plain(Op::Sys(SysOp::Msr {
                rn: r(1)?,
                sysm: a.first().and_then(|x| sysm(x)).ok_or("special register expected")?,
            })),
            _ => bad("unknown instruction"),
        }
    }
}

/// What the C preprocessor acts on after a `#` that starts a line.  (`line` and a number are
/// line markers, which change no code; any other word it passes on in assembly, to GNU `as`,
/// which takes the line as a comment.)
const CPP_DIRECTIVES: &[&str] = &[
    "define",
    "undef",
    "include",
    "include_next",
    "import",
    "embed",
    "if",
    "ifdef",
    "ifndef",
    "elif",
    "elifdef",
    "elifndef",
    "else",
    "endif",
    "error",
    "warning",
    "pragma",
    "ident",
    "sccs",
    "assert",
    "unassert",
];

/// Remove comments: `/* ... */`, `//` and `@` to the end of the line, and `#` to the end of
/// the line where a statement may start.  (Not inside strings, and not `\@`, which in a macro
/// stands for the number of the invocation.)
///
/// `#` is GNU `as`'s line comment character on ARM: it starts a comment only where a statement
/// starts, that is at the start of a line, after a `;` or after a label, blanks and `/* */`
/// comments aside (checked with GNU as 2.47: `movs r0, #1 ; # c`, `x: # c`, `x : # c`,
/// `/* a */ x: /* b */ # c` are read so; `nop # c` and `foo# c` are errors).  The comment
/// runs to the end of the line whatever it holds: a `/*` in it opens nothing, a `;` separates
/// nothing, a `\` at its end joins nothing.  `# 5 "file"` is such a comment too, which only
/// renumbers GNU `as`'s messages.
///
/// A file that is preprocessed (`.S`) is read by the C preprocessor first, for which a `#`
/// that is the first thing of a line starts a directive.  It runs the directives it knows and
/// passes any other line on as it is, so that GNU `as` takes it as a comment.  With `plain`
/// the text is known not to be preprocessed, and every such `#` is a comment.  Without it
/// the text may or may not be: a `#` comment is dropped where both readings drop it, and a
/// line that only one of them takes as a comment is an error (directives are not interpreted
/// here).
fn strip_comments(text: &str, plain: bool) -> Result<String, String> {
    let b = text.as_bytes();
    // GNU `as` does not clean up a file that starts with `#NO_APP` (no comments, exact
    // blanks), up to an `#APP` line.
    if text.starts_with("#NO_APP") {
        return Err("line 1: `#NO_APP`: text that GNU as reads without cleaning it up is not supported".into());
    }
    let mut out = String::with_capacity(text.len());
    let (mut i, mut quote) = (0, false);
    // Where a statement may start: nothing but blanks, comments and labels since the start of
    // the line or a `;`.  `word`: 1 in a name that may be a label, 2 after blanks that end it.
    // `bol`: nothing but blanks and comments since the start of the line.
    let (mut start, mut word, mut bol, mut line) = (true, 0u8, true, 1u32);
    while i < b.len() {
        let c = b[i];
        if quote {
            out.push(c as char);
            if c == b'\\' && i + 1 < b.len() {
                out.push(b[i + 1] as char);
                i += 1;
            } else if c == b'"' {
                quote = false;
            }
            if b[i] == b'\n' {
                line += 1;
            }
        } else if c == b'"' {
            quote = true;
            (start, bol) = (false, false);
            out.push('"');
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                if b[i] == b'\n' {
                    out.push('\n');
                    line += 1;
                }
                i += 1;
            }
            i += 1;
            out.push(' ');
            word = word.min(1) * 2;
        } else if (c == b'@' && !out.ends_with('\\')) || (c == b'/' && b.get(i + 1) == Some(&b'/')) {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        } else if c == b'#' && start && word == 0 {
            let end = text[i..].find('\n').map_or(b.len(), |n| i + n);
            let rest = &text[i + 1..end];
            if !plain {
                let fail = |why: &str| Err(format!("line {line}: `{}`: {why}", text[i..end].trim()));
                let name = rest.trim_start();
                let name = &name[..name
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .unwrap_or(name.len())];
                if bol && CPP_DIRECTIVES.contains(&name) {
                    return fail(
                        "preprocessor directives are not interpreted (and a `#` line is a comment only where \
                         the build is known not to preprocess the file: see docs/assembly.md)",
                    );
                }
                if rest.contains("/*") || rest.trim_end().ends_with('\\') {
                    return fail("a `#` line the preprocessor and GNU as do not end at the same place");
                }
            }
            i = end;
            continue;
        } else {
            match c {
                b'\n' => {
                    (start, word, bol) = (true, 0, true);
                    line += 1;
                }
                b' ' | b'\t' | b'\r' | 0x0c => word = word.min(1) * 2,
                // (Not the `;` of the character `';'`.)
                b';' if !out.ends_with('\'') => (start, word, bol) = (true, 0, false),
                b':' if start && word != 0 => (word, bol) = (0, false),
                _ if start && word < 2 && (c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'$')) => {
                    (word, bol) = (1, false)
                }
                _ => (start, bol) = (false, false),
            }
            out.push(c as char);
        }
        i += 1;
    }
    Ok(out)
}

// ----- macros ----------------------------------------------------------------------------------
//
// GNU `as` expands macros as text: the body of `.macro` is kept, and an invocation is replaced
// by the body with each `\param` replaced by its argument; the result is read again, so it may
// invoke macros or define them.  `.rept` and `.irp` are the same kind of repetition.  The pass
// below does that on the text, before the statements are read, and follows `gas/macro.c` where
// it can; what it cannot be sure to read as GNU `as` would is an error.
//
// GNU `as` scrubs its input before macros see it: within the operands a blank is kept only
// between two characters of names, elsewhere it goes (`m 4 -1` passes `4-1`).  So in arguments
// and parameter lists a blank is accepted next to a comma (where it means nothing), or between
// two name characters (where it separates arguments, as a comma does); any other blank is an
// error rather than a guess about the scrubber.  Quotes and square brackets in arguments are
// errors too (GNU `as` strips the quotes of a quoted argument, and keeps a blank after `[`).
//
// Parentheses are taken in arguments (and in `.irp` values) as `get_any_string` takes them:
// within parentheses a blank does not end the argument, a comma always does (its bracket
// nesting is not that of expressions: `m (1, 2)` passes `(1` and `2)`, as GNU `as` does), and
// a `)` closes only an open `(`.  A blank next to a parenthesis is dropped by the scrubber,
// whatever is on its other side (checked with GNU as 2.47 against every pair of a blank's
// neighbours among names, digits, brackets and the operators: `(8) + (16*16)` is passed as
// `(8)+(16*16)`, `0 (1)` as `0(1)`), so such a blank is accepted and dropped.  The argument is
// text: where the body uses it (`add r3, #\field`) it is read as any other operand.

/// How deep invocations may nest (GNU `as`'s default limit is 100 as well).
const MACRO_DEPTH: usize = 100;
/// How many lines the expansion may make in all.
const MACRO_LINES: usize = 200_000;

#[derive(Clone)]
struct Formal {
    name: String,
    req: bool,
    vararg: bool,
    def: String,
}

#[derive(Clone)]
struct Macro {
    formals: Vec<Formal>,
    body: Vec<String>,
}

fn name_begin(c: u8) -> bool {
    c.is_ascii_alphabetic() || matches!(c, b'_' | b'.' | b'$')
}

fn name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'$')
}

/// Labels at the start of a statement (as `parse` reads them), and what follows them.
fn split_labels(s: &str) -> (&str, &str) {
    let mut rest = s.trim();
    while let Some(colon) = rest.find(':') {
        let name = rest[..colon].trim();
        if name.is_empty() || !name.bytes().all(name_char) {
            break;
        }
        rest = rest[colon + 1..].trim();
    }
    let labels = s.trim();
    (labels[..labels.len() - rest.len()].trim(), rest)
}

/// The first word of a statement after its labels (in lower case), and what follows it.
fn first_word(stmt: &str) -> (bool, String, &str) {
    let (labels, s) = split_labels(stmt);
    let (word, rest) = match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], s[i..].trim()),
        None => (s, ""),
    };
    (!labels.is_empty(), word.to_ascii_lowercase(), rest)
}

/// The text of macro arguments (or of a parameter list) as GNU `as` sees it after scrubbing:
/// blanks next to a comma (or to one of `soft`) dropped, a blank between name characters made
/// one space.  `parens`: parentheses are taken (a blank next to one dropped), see above.
/// Anything else is refused.
fn scrubbed(s: &str, soft: &[u8], parens: bool) -> Result<Vec<u8>, String> {
    let b = s.trim().as_bytes();
    let refused: &[u8] = if parens { b"\"'[]" } else { b"\"'()[]" };
    if let Some(c) = b.iter().find(|c| refused.contains(c)) {
        return Err(format!("`{}` in macro arguments is not supported", *c as char));
    }
    let soft: &[u8] = &[soft, if parens { &b"()"[..] } else { &[] }].concat();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b' ' || b[i] == b'\t' {
            let mut j = i;
            while j < b.len() && (b[j] == b' ' || b[j] == b'\t') {
                j += 1;
            }
            let (prev, next) = (out.last().copied().unwrap_or(b','), b.get(j).copied().unwrap_or(b','));
            if prev == b',' || next == b',' || soft.contains(&prev) || soft.contains(&next) {
            } else if name_char(prev) && name_char(next) {
                out.push(b' ');
            } else {
                return Err(format!(
                    "a blank between `{}` and `{}` in macro arguments is not supported",
                    prev as char, next as char
                ));
            }
            i = j;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Ok(out)
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn skip_white(t: &[u8], mut i: usize) -> usize {
    while i < t.len() && (t[i] == b' ' || t[i] == b'\t') {
        i += 1;
    }
    i
}

/// `sb_skip_comma`: blanks, at most one comma, blanks.
fn skip_comma(t: &[u8], i: usize) -> usize {
    let i = skip_white(t, i);
    if i < t.len() && t[i] == b',' {
        skip_white(t, i + 1)
    } else {
        i
    }
}

/// `get_token`: a name, or nothing.
fn token(t: &[u8], mut i: usize) -> (String, usize) {
    let start = i;
    if i < t.len() && name_begin(t[i]) {
        i += 1;
        while i < t.len() && name_char(t[i]) {
            i += 1;
        }
    }
    (text(&t[start..i]), i)
}

/// `get_any_string` (no quotes nor square brackets): up to a comma, or up to a blank outside
/// parentheses.  (`get_any_string` keeps a stack of the open brackets, popped by the matching
/// closing one only; with `(` the only opening bracket, that is a count of the open `(`, which
/// a `)` with none open leaves at zero.)
fn any_string(t: &[u8], i: usize) -> (String, usize) {
    let start = skip_white(t, i);
    let (mut i, mut open) = (start, 0usize);
    while i < t.len() && t[i] != b',' && (open > 0 || !matches!(t[i], b' ' | b'\t')) {
        match t[i] {
            b'(' => open += 1,
            b')' => open = open.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    (text(&t[start..i]), i)
}

/// `.macro name [params]`: the name (lower case) and the parameters (`do_formals`).
fn macro_header(rest: &str) -> Result<(String, Vec<Formal>), String> {
    let t = scrubbed(rest, b",=:", false)?;
    let (name, mut i) = token(&t, skip_white(&t, 0));
    if name.is_empty() {
        return Err("macro name expected".into());
    }
    if name.starts_with('.') {
        return Err("a macro named like a directive is not supported".into());
    }
    let mut formals: Vec<Formal> = Vec::new();
    let cidx = skip_white(&t, i);
    i = skip_comma(&t, cidx);
    if i == cidx || i < t.len() {
        while i < t.len() {
            let (pname, j) = token(&t, i);
            if pname.is_empty() {
                break;
            }
            let mut f = Formal {
                name: pname,
                req: false,
                vararg: false,
                def: String::new(),
            };
            i = skip_white(&t, j);
            if i < t.len() && t[i] == b':' {
                let (qual, j) = token(&t, skip_white(&t, i + 1));
                match qual.as_str() {
                    "req" => f.req = true,
                    "vararg" => f.vararg = true,
                    _ => return Err(format!("parameter qualifier `{qual}`")),
                }
                i = skip_white(&t, j);
            }
            if i < t.len() && t[i] == b'=' {
                let (def, j) = any_string(&t, i + 1);
                i = skip_white(&t, j);
                // (GNU `as` warns that the default of a required parameter is pointless, and
                // drops it.)
                if !f.req {
                    f.def = def;
                }
            }
            if formals.iter().any(|g| g.name == f.name) {
                return Err(format!("parameter `{}` given twice", f.name));
            }
            let vararg = f.vararg;
            formals.push(f);
            if vararg {
                break;
            }
            let cidx = i;
            i = skip_comma(&t, i);
            if i != cidx && i >= t.len() {
                i = cidx;
                break;
            }
        }
    } else {
        i = cidx;
    }
    if i < t.len() {
        return Err("bad parameter list".into());
    }
    Ok((name.to_ascii_lowercase(), formals))
}

/// The arguments of an invocation, bound to the parameters (`macro_expand`): what each
/// parameter stands for.
fn bind(formals: &[Formal], args: &str) -> Result<Vec<String>, String> {
    let t = scrubbed(args, b",", true)?;
    let mut actual = vec![String::new(); formals.len()];
    let mut given = vec![false; formals.len()];
    let (mut i, mut pos, mut keyword) = (skip_white(&t, 0), 0, false);
    while i < t.len() {
        let mut scan = i;
        while scan < t.len() && !b" \t,\";()<>=".contains(&t[scan]) {
            scan += 1;
        }
        if scan < t.len() && t[scan] == b'=' {
            keyword = true;
            let (name, j) = token(&t, i);
            if j >= t.len() || t[j] != b'=' {
                return Err("confusion in formal parameters".into());
            }
            let k = (formals.iter().position(|f| f.name == name))
                .ok_or_else(|| format!("the macro has no parameter `{name}`"))?;
            if given[k] {
                return Err(format!("parameter `{name}` given twice"));
            }
            let (v, j) = any_string(&t, j + 1);
            (actual[k], given[k], i) = (v, true, j);
        } else {
            if keyword {
                return Err("positional arguments after keyword ones".into());
            }
            let f = formals.get(pos).ok_or("too many arguments")?;
            if f.vararg {
                actual[pos] = text(&t[i..]);
                i = t.len();
            } else {
                (actual[pos], i) = any_string(&t, i);
            }
            given[pos] = true;
            pos += 1;
        }
        i = skip_comma(&t, i);
    }
    for (f, a) in formals.iter().zip(actual.iter_mut()) {
        if a.is_empty() {
            if f.req {
                return Err(format!("missing value for required parameter `{}`", f.name));
            }
            a.clone_from(&f.def);
        }
    }
    Ok(actual)
}

/// The body with the parameters replaced (`macro_expand_body`).  `number` is what `\@` stands
/// for: `None` in `.irp`, where it is refused.
fn substitute(body: &str, formals: &[Formal], actual: &[String], number: Option<u32>) -> Result<String, String> {
    let b = body.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 1;
        match b.get(i) {
            // `\(text)` is the text: `\()` separates a parameter from what follows.
            Some(b'(') => {
                let close = (b[i..].iter().position(|&c| c == b')')).ok_or("missing `)` after `\\(`")?;
                out.extend_from_slice(&b[i + 1..i + close]);
                i += close + 1;
            }
            Some(b'@') => {
                let n = number.ok_or("`\\@` outside a macro is not supported")?;
                out.extend_from_slice(n.to_string().as_bytes());
                i += 1;
            }
            Some(b'&') => {
                out.extend_from_slice(b"\\&");
                i += 1;
            }
            _ => {
                let (name, j) = token(b, i);
                match formals.iter().position(|f| f.name == name) {
                    Some(k) => out.extend_from_slice(actual[k].as_bytes()),
                    None => {
                        out.push(b'\\');
                        out.extend_from_slice(name.as_bytes());
                    }
                }
                i = j;
            }
        }
    }
    Ok(text(&out))
}

/// A `.rept` count: a number written out, as GNU as reads one (`.rept 010` is eight times;
/// an expression is not evaluated here).
fn rept_count(s: &str) -> Option<u32> {
    u32::try_from(super::assembler::integer(s.trim())?).ok()
}

/// The directives that open or close a block of lines.
const BLOCKS: &[&str] = &[".macro", ".endm", ".rept", ".irp", ".irpc", ".endr"];

/// The block directive a line is, if it is one.  Such a directive must be the line's only
/// statement, without a label (where GNU `as` looks for it).
fn block_word(full: &str) -> Result<Option<String>, String> {
    if full.trim_start().starts_with('#') {
        return Ok(None);
    }
    let stmts: Vec<&str> = full.split(';').filter(|s| !s.trim().is_empty()).collect();
    for (k, stmt) in stmts.iter().enumerate() {
        let (labels, word, _) = first_word(stmt);
        if BLOCKS.contains(&word.as_str()) {
            if k > 0 || labels || stmts.len() > 1 {
                return Err(format!("`{word}` must be on a line of its own"));
            }
            return Ok(Some(word));
        }
    }
    Ok(None)
}

#[derive(Default)]
struct Expander {
    macros: HashMap<String, Macro>,
    /// Macro invocations so far (`\@`).
    count: u32,
    out: Vec<(u32, String)>,
}

impl Expander {
    /// Whether a statement is for the expansion: `.exitm`, `.purgem`, or an invocation.  A
    /// macro is named by the first word, whatever its case (GNU `as` folds macro names to
    /// lower case, both where they are defined and where they are invoked); `name = value`
    /// is an assignment, not an invocation.
    fn special(&self, stmt: &str) -> bool {
        let (_, word, rest) = first_word(stmt);
        matches!(word.as_str(), ".exitm" | ".purgem") || (self.macros.contains_key(&word) && !rest.starts_with('='))
    }

    fn emit(&mut self, line: u32, s: String) -> Result<(), String> {
        if self.out.len() >= MACRO_LINES {
            return Err("the macros expand to too many lines".into());
        }
        self.out.push((line, s));
        Ok(())
    }

    /// The lines of a block from `lines[i]` on, up to its end (not included), and where the
    /// end is.  `macro`: up to the matching `.endm`, nested `.macro` counted; otherwise up to
    /// the first `.endr`, with no block inside.
    fn block(lines: &[(u32, String)], mut i: usize, macro_: bool) -> Result<(Vec<String>, usize), String> {
        let (mut body, mut depth) = (Vec::new(), 0);
        while i < lines.len() {
            let (line, full) = &lines[i];
            let word = block_word(full).map_err(|e| format!("line {line}: `{}`: {e}", full.trim()))?;
            match (macro_, word.as_deref()) {
                (true, Some(".macro")) => depth += 1,
                (true, Some(".endm")) if depth == 0 => return Ok((body, i)),
                (true, Some(".endm")) => depth -= 1,
                (false, Some(".endr")) => return Ok((body, i)),
                (false, Some(w)) => {
                    return Err(format!(
                        "line {line}: `{}`: `{w}` inside `.rept` or `.irp` is not supported",
                        full.trim()
                    ));
                }
                _ => {}
            }
            body.push(full.clone());
            i += 1;
        }
        Err(format!("`{}` missing", if macro_ { ".endm" } else { ".endr" }))
    }

    /// Expand `lines`.  `line` (when given) is the line all of them count as (that of the
    /// invocation they come from); `in_macro` says whether `.exitm` may end them.
    fn run(&mut self, lines: &[(u32, String)], depth: usize, in_macro: bool) -> Result<(), String> {
        if depth > MACRO_DEPTH {
            return Err("macros nest too deeply".into());
        }
        let mut i = 0;
        while i < lines.len() {
            let (line, full) = (lines[i].0, &lines[i].1);
            i += 1;
            let fail = |s: &str, why: String| format!("line {line}: `{}`: {why}", s.trim());
            if let Some(word) = block_word(full).map_err(|e| fail(full, e))? {
                let (_, _, rest) = first_word(full);
                match word.as_str() {
                    ".macro" => {
                        let (name, formals) = macro_header(rest).map_err(|e| fail(full, e))?;
                        let (body, end) = Self::block(lines, i, true).map_err(|e| fail(full, e))?;
                        i = end + 1;
                        if self.macros.contains_key(&name) {
                            return Err(fail(full, format!("macro `{name}` is already defined")));
                        }
                        self.macros.insert(name, Macro { formals, body });
                    }
                    ".rept" | ".irp" => {
                        let (body, end) = Self::block(lines, i, false).map_err(|e| fail(full, e))?;
                        i = end + 1;
                        let mut copies = Vec::new();
                        if word == ".rept" {
                            let n = rept_count(rest).ok_or_else(|| fail(full, "count".into()))?;
                            if (n as usize).saturating_mul(body.len()) > MACRO_LINES {
                                return Err(fail(full, "too many lines".into()));
                            }
                            for _ in 0..if body.is_empty() { 0 } else { n } {
                                copies.extend(body.iter().map(|b| (line, b.clone())));
                            }
                        } else {
                            let t = scrubbed(rest, b",", true).map_err(|e| fail(full, e))?;
                            let (name, j) = token(&t, skip_white(&t, 0));
                            if name.is_empty() {
                                return Err(fail(full, "parameter name expected".into()));
                            }
                            let f = [Formal {
                                name,
                                req: false,
                                vararg: false,
                                def: String::new(),
                            }];
                            let mut j = skip_comma(&t, j);
                            let mut values = Vec::new();
                            if j >= t.len() {
                                values.push(String::new());
                            }
                            while j < t.len() {
                                let (v, k) = any_string(&t, j);
                                values.push(v);
                                j = skip_comma(&t, k);
                            }
                            for v in values {
                                for b in &body {
                                    let s = substitute(b, &f, std::slice::from_ref(&v), None);
                                    copies.push((line, s.map_err(|e| fail(full, e))?));
                                }
                            }
                        }
                        self.run(&copies, depth + 1, false)?;
                    }
                    w => {
                        return Err(fail(
                            full,
                            format!("`{w}` without its opening directive is not supported"),
                        ));
                    }
                }
                continue;
            }
            if full.trim_start().starts_with('#') {
                self.emit(line, full.clone())?;
                continue;
            }
            let stmts: Vec<&str> = full.split(';').collect();
            if !stmts.iter().any(|s| self.special(s)) {
                self.emit(line, full.clone())?;
                continue;
            }
            for stmt in stmts {
                if !self.special(stmt) {
                    self.emit(line, stmt.to_string())?;
                    continue;
                }
                let (labels, s) = split_labels(stmt);
                if !labels.is_empty() {
                    self.emit(line, labels.to_string())?;
                }
                let (_, word, rest) = first_word(s);
                match word.as_str() {
                    ".exitm" if !rest.is_empty() => return Err(fail(stmt, "operands".into())),
                    ".exitm" if in_macro => return Ok(()),
                    ".exitm" => return Err(fail(stmt, "`.exitm` outside a macro".into())),
                    ".purgem" => {
                        if self.macros.remove(&rest.to_ascii_lowercase()).is_none() {
                            return Err(fail(stmt, format!("macro `{rest}` is not defined")));
                        }
                    }
                    _ => {
                        let m = self.macros[&word].clone();
                        let actual = bind(&m.formals, rest).map_err(|e| fail(stmt, e))?;
                        let number = self.count;
                        self.count += 1;
                        let mut copies = Vec::with_capacity(m.body.len());
                        for b in &m.body {
                            let s = substitute(b, &m.formals, &actual, Some(number)).map_err(|e| fail(stmt, e))?;
                            copies.push((line, s));
                        }
                        self.run(&copies, depth + 1, true)?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// The text with its macros, `.rept` and `.irp` expanded: statements, each with the line of
/// the text it comes from (for an expansion, that of the invocation).
fn expand(text: &str) -> Result<Vec<(u32, String)>, String> {
    let lines: Vec<(u32, String)> = (text.lines().enumerate())
        .map(|(n, l)| (n as u32 + 1, l.to_string()))
        .collect();
    let mut e = Expander::default();
    e.run(&lines, 0, false)?;
    Ok(e.out)
}

/// A statement (its labels removed) that gives a name a value: `name = value`, `.equ name,
/// value` or `.set name, value`; the name and the text of the value.  The name of `name = value`
/// is a plain symbol name (not `.`, which `. = . + n` moves, nor a local label reference).
fn assignment(s: &str) -> Option<(&str, &str)> {
    let (word, rest) = match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], s[i..].trim()),
        None => (s, ""),
    };
    let lower = word.to_ascii_lowercase();
    if let Some((name, v)) = s.split_once('=')
        && !lower.starts_with('.')
    {
        let name = name.trim();
        let plain = !name.is_empty()
            && name != "."
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.bytes().all(name_char);
        return plain.then_some((name, v));
    }
    if lower == ".equ" || lower == ".set" {
        return rest.split_once(',').map(|(name, v)| (name.trim(), v));
    }
    None
}

/// The values of the names the text uses before it gives them their value.
///
/// GNU `as` reads a file once: a name an instruction or a datum uses before any statement has
/// given it a value is left for later (a fixup on the symbol), and is resolved when the file is
/// read, to the value the symbol has then (`teq r3, svc` then `.set svc, 9` is `teq r3, #9`).
/// A later `.set` of a symbol that already has a value gives the name a new symbol (GNU `as`
/// clones it, `assign_symbol` in `read.c`), so what was used before keeps the first value:
/// a forward use is resolved by the next definition of the name.  A use after a definition
/// is resolved there and then, to the value of the last definition, as before.
///
/// Here a name may be used before its definition only if the text defines it exactly once (so
/// the next definition is the only one, whatever the order of uses), as a constant the
/// statements before that one determine (numbers and names defined earlier: not a label, not
/// `.`, not another name used before its definition), and never as a label or by `.thumb_set`.
/// Its value is then known before the file is read, and a use of it anywhere is that value, as
/// a use of a name defined earlier is.  Whatever else uses a name before its definition (one
/// defined twice, or by an expression of labels) stays an error: it is not left to a symbol of
/// that name in the binary, whose value is the binary's say, not the source's.
///
/// The value is only what the source *says*; what the instruction is in the binary is decided
/// by the comparison, as for any other immediate: whichever encoding GNU `as` chose for a
/// value it did not know when it read the instruction (a literal for `ldr rX, =name` where a
/// `mov` would do for a known value, a 32-bit encoding where a 16-bit one would do), the
/// binary's instruction must still be the source's operation on that value, or the routine
/// is a mismatch.  (`parse` checks, where it reads the definition, that the value is the one
/// found here.)
///
/// Returns the values, and the names the text gives a value to that are not among them.
fn forward_values(stmts: &[(u32, String)]) -> (HashMap<String, u64>, std::collections::HashSet<String>) {
    let mut p = Parser {
        equs: HashMap::new(),
        forward: HashMap::new(),
        unresolved: Default::default(),
        locals: HashMap::new(),
        here: None,
        here_used: std::cell::Cell::new(false),
        heres: 0,
    };
    // (name, how many definitions, the value of the first one if it is a constant, whether
    // an assignment gives it a value)
    let mut defs: HashMap<String, (u32, Option<u64>, bool)> = HashMap::new();
    let mut define = |name: &str, n: u32, v: Option<u64>| {
        let e = defs.entry(name.to_string()).or_insert((0, v, false));
        e.0 += n;
        e.2 |= n == 1;
    };
    for (_, full) in stmts {
        if full.trim_start().starts_with('#') {
            continue;
        }
        for stmt in full.split(';') {
            let (labels, s) = split_labels(stmt);
            for name in labels.split(':').map(str::trim).filter(|n| !n.is_empty()) {
                // (a label is not a constant: no forward use of it is resolved here)
                define(name, 2, None);
            }
            if let Some((name, v)) = assignment(s) {
                let v = p.constant(v).ok();
                if let Some(x) = v {
                    p.equs.insert(name.to_string(), x);
                } else {
                    // (later definitions that use it cannot be evaluated here either)
                    p.equs.remove(name);
                }
                define(name, 1, v);
            } else if let (_, word, rest) = first_word(s)
                && word == ".thumb_set"
                && let Some(name) = operands(rest).first()
            {
                define(name, 2, None);
            }
        }
    }
    let mut values = HashMap::new();
    let mut unresolved = std::collections::HashSet::new();
    for (name, (n, v, assigned)) in defs {
        match v.filter(|_| n == 1) {
            Some(v) => drop(values.insert(name, v)),
            None if assigned => drop(unresolved.insert(name)),
            None => {}
        }
    }
    (values, unresolved)
}

/// Parse assembly text.  An error names the line and the statement.
///
/// The text may or may not go through the C preprocessor before GNU `as` reads it: a `#`
/// comment is taken where both read one (see `strip_comments`).
pub fn parse(text: &str) -> Result<Source, String> {
    parse_text(text, false)
}

/// Parse the text of an assembly file that GNU `as` is given as it is (a `.s` file, which
/// is not preprocessed): every `#` where a statement may start is a comment to the end of
/// its line.
pub fn parse_plain(text: &str) -> Result<Source, String> {
    parse_text(text, true)
}

fn parse_text(text: &str, plain: bool) -> Result<Source, String> {
    let text = strip_comments(text, plain)?;
    let stmts = expand(&text)?;
    let (forward, unresolved) = forward_values(&stmts);
    let mut p = Parser {
        equs: HashMap::new(),
        forward,
        unresolved,
        locals: HashMap::new(),
        here: None,
        here_used: std::cell::Cell::new(false),
        heres: 0,
    };
    let mut out = Source::default();
    for (line, full) in stmts {
        // (A `#` line is the C preprocessor's: a line marker, or a directive that was not run.)
        if full.trim_start().starts_with('#') {
            let rest = full.trim_start()[1..].trim_start();
            if rest.is_empty() || rest.starts_with(|c: char| c.is_ascii_digit()) || rest.starts_with("line") {
                continue;
            }
            return Err(format!(
                "line {line}: `{}`: preprocessor directives are not interpreted",
                full.trim()
            ));
        }
        for stmt in full.split(';') {
            let mut s = stmt.trim();
            // labels
            while let Some(colon) = s.find(':') {
                let name = s[..colon].trim();
                let ok = !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '$'));
                if !ok {
                    break;
                }
                let name = if name.chars().all(|c| c.is_ascii_digit()) {
                    let k = p.locals.entry(name.to_string()).or_insert(0);
                    *k += 1;
                    format!("{name}\u{1}{k}")
                } else {
                    name.to_string()
                };
                out.lines.push(Line {
                    item: Item::Label(name),
                    line,
                    text: stmt.trim().to_string(),
                });
                s = s[colon + 1..].trim();
            }
            if s.is_empty() {
                continue;
            }
            // (`.` outside an instruction or data: not the place of anything read here.)
            p.here = None;
            let fail = |why: String| format!("line {line}: `{s}`: {why}");
            let (word, rest) = match s.find(char::is_whitespace) {
                Some(i) => (&s[..i], s[i..].trim()),
                None => (s, ""),
            };
            let lower = word.to_ascii_lowercase();
            let mut push = |item: Item| {
                out.lines.push(Line {
                    item,
                    line,
                    text: s.to_string(),
                })
            };
            // `name = value`, `.equ name, value`, `.set name, value`
            if let Some((name, v)) = assignment(s) {
                let v = p.constant(v).map_err(fail)?;
                if p.forward.get(name).is_some_and(|&f| f != v) {
                    return Err(fail(format!("`{name}` is used before this value is known")));
                }
                p.equs.insert(name.to_string(), v);
                continue;
            }
            // `. = . + n` moves the location counter on by n bytes, which GNU as fills with
            // zeros (as `.space n`; `.org` and `. = absolute` are a place, not handled here).
            if let Some((name, v)) = s.split_once('=')
                && name.trim() == "."
            {
                let Some(n) = v
                    .trim()
                    .strip_prefix('.')
                    .and_then(|x| x.trim_start().strip_prefix('+'))
                else {
                    push(Item::Section);
                    continue;
                };
                let n = p.imm(n).map_err(fail)?;
                if n > 4096 {
                    return Err(fail("too large".into()));
                }
                for _ in 0..n {
                    push(Item::Data(1, Val::Imm(0)));
                }
                continue;
            }
            if let Some(d) = lower.strip_prefix('.') {
                match d {
                    "syntax" => out.unified |= rest.eq_ignore_ascii_case("unified"),
                    "equ" | "set" => return Err(fail("operands".into())),
                    "word" | "long" | "4byte" | "int" | "short" | "hword" | "2byte" | "byte" => {
                        let size = match d {
                            "byte" => 1,
                            "short" | "hword" | "2byte" => 2,
                            _ => 4,
                        };
                        for x in operands(rest) {
                            // (`.` is the place of each datum: `.word ., .` are two addresses.)
                            let here = p.fresh_here();
                            let v = p.data_value(x).map_err(fail)?;
                            if p.here_used.get() {
                                push(Item::Label(here));
                            }
                            push(Item::Data(size, v));
                        }
                    }
                    "space" | "skip" | "zero" => {
                        let a = operands(rest);
                        let n = a
                            .first()
                            .ok_or_else(|| fail("size expected".into()))
                            .and_then(|x| p.imm(x).map_err(fail))?;
                        let fill = match a.get(1) {
                            Some(x) => p.imm(x).map_err(fail)?,
                            None => 0,
                        };
                        if n > 4096 {
                            return Err(fail("too large".into()));
                        }
                        for _ in 0..n {
                            push(Item::Data(1, Val::Imm(fill & 0xff)));
                        }
                    }
                    "ascii" | "asciz" | "string" => {
                        let lit = rest.strip_prefix('"').and_then(|x| x.strip_suffix('"'));
                        let lit = lit.ok_or_else(|| fail("string expected".into()))?;
                        let mut it = lit.bytes();
                        while let Some(c) = it.next() {
                            let c = if c == b'\\' {
                                match it.next() {
                                    Some(b'n') => b'\n',
                                    Some(b't') => b'\t',
                                    Some(b'r') => b'\r',
                                    Some(b'0') => 0,
                                    Some(b'\\') => b'\\',
                                    Some(b'"') => b'"',
                                    _ => return Err(fail("escape sequence".into())),
                                }
                            } else {
                                c
                            };
                            push(Item::Data(1, Val::Imm(c as u32)));
                        }
                        if d != "ascii" {
                            push(Item::Data(1, Val::Imm(0)));
                        }
                    }
                    "align" | "p2align" | "balign" => {
                        let a = operands(rest);
                        let n = match a.first() {
                            Some(x) => p.imm(x).map_err(fail)?,
                            None => 2,
                        };
                        if a.len() > 1 && p.imm(a[1]).map_err(fail)? != 0 {
                            return Err(fail("fill value".into()));
                        }
                        let bytes = if d == "balign" {
                            n
                        } else {
                            1u32.checked_shl(n).unwrap_or(0)
                        };
                        if bytes == 0 || bytes > 4096 || !bytes.is_power_of_two() {
                            return Err(fail("alignment".into()));
                        }
                        push(if a.len() > 1 {
                            Item::AlignZero(bytes)
                        } else {
                            Item::Align(bytes)
                        });
                    }
                    "pool" | "ltorg" => push(Item::Pool),
                    "section" | "text" | "data" | "bss" | "pushsection" | "popsection" | "previous" | "org" => {
                        push(Item::Section)
                    }
                    "thumb_func" => {}
                    // `.thumb_set name, value` gives a symbol a value (as `.set`) and makes it
                    // a Thumb function: it emits nothing, and a reference to the name is to the
                    // symbol of the image.
                    "thumb_set" => {
                        let a = operands(rest);
                        if a.len() != 2 || p.symbol(a[0]).is_none() {
                            return Err(fail("operands".into()));
                        }
                    }
                    "global" | "globl" => {
                        out.funcs.extend(operands(rest).iter().map(|x| x.to_string()));
                        out.globals.extend(operands(rest).iter().map(|x| x.to_string()));
                    }
                    "weak" => out.weak.extend(operands(rest).iter().map(|x| x.to_string())),
                    "type" => {
                        if let Some((name, kind)) = rest.split_once(',')
                            && (kind.contains("function") || kind.trim() == "STT_FUNC")
                        {
                            out.funcs.push(name.trim().to_string());
                        }
                    }
                    "thumb" | "code" | "cpu" | "arch" | "fpu" | "file" | "ident" | "size" | "local" | "func"
                    | "endfunc" | "fnstart" | "fnend" | "cantunwind" | "end" | "eabi_attribute" | "extern"
                    | "hidden" | "force_thumb" | "loc" => {
                        if d == "code" && rest.trim() != "16" {
                            return Err(fail("ARM (32-bit) code is not supported".into()));
                        }
                    }
                    _ if d.starts_with("cfi_") => {}
                    _ => return Err(fail("unknown directive".into())),
                }
                continue;
            }
            // Symbols keep their case; register names may be written in capitals.  `.` is
            // the place of the instruction (`b .`).
            let here = p.fresh_here();
            let item = p
                .insn(&lower, rest)
                .or_else(|e| p.insn_in_capitals(&lower, rest).ok_or(e))
                .map_err(fail)?;
            if p.here_used.get() {
                push(Item::Label(here));
            }
            push(item);
        }
    }
    Ok(out)
}

// ----- comparison --------------------------------------------------------------------------

#[derive(Debug)]
#[non_exhaustive]
pub enum Fail {
    /// The binary is not what the source says.
    Differs(String),
    /// The symbol table does not establish which definition is meant.
    Ambiguous(String),
    /// The comparison could not be made.
    Unsupported(String),
}

#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Matched {
    /// The address after the last byte accounted for in sequence.
    pub end: u32,
    /// Instructions of the binary matched.
    pub insns: usize,
    /// Every byte of the image that was compared: (start, end).
    pub ranges: Vec<(u32, u32)>,
    /// The last instruction never falls through (an unconditional branch, a return): what
    /// follows in the binary is not reached from the routine.
    pub closed: bool,
    /// The `ldr rX, =value` statements that load a literal word, each with the address of
    /// its word in the binary: (index of the statement in the lines compared, address).
    /// Every one was compared with the source's value when the comparison succeeds.
    pub literals: Vec<(usize, u32)>,
}

/// One form for each instruction, whatever its encoding.
fn canon(op: Op) -> Op {
    match op {
        Op::Dp {
            op: DpOp::Mov,
            s: false,
            rd: Some(8),
            rn: None,
            src:
                Operand::Reg {
                    rm: 8,
                    shift: Shift::Lsl,
                    amount: 0,
                },
        } => Op::Nop,
        Op::Dp { op, s, rd, rn, src } => {
            let src = match src {
                Operand::Imm { value, .. } => Operand::Imm { value, carry: None },
                r => r,
            };
            // commutative, both operands plain registers: in order
            if let (
                DpOp::Add | DpOp::Adc | DpOp::And | DpOp::Orr | DpOp::Eor,
                Some(a),
                Operand::Reg {
                    rm,
                    shift: Shift::Lsl,
                    amount: 0,
                },
            ) = (op, rn, src)
                && rm < a
            {
                return Op::Dp {
                    op,
                    s,
                    rd,
                    rn: Some(rm),
                    src: Operand::Reg {
                        rm: a,
                        shift: Shift::Lsl,
                        amount: 0,
                    },
                };
            }
            Op::Dp { op, s, rd, rn, src }
        }
        Op::Mul { s, rd, rn, rm } => Op::Mul {
            s,
            rd,
            rn: rn.min(rm),
            rm: rn.max(rm),
        },
        // A transfer of one register: `push`, `pop`, `ldm` and `stm` of it are the `ldr` or
        // `str` GNU as assembles them to (`push {r8}` is `str r8, [sp, #-4]!` and `ldmia r0,
        // {r4}` is `ldr r4, [r0]`).
        Op::Store {
            rt,
            size: 4,
            addr:
                Addr::Base {
                    rn,
                    offset: Offset::Imm(k),
                    index,
                    wback,
                },
        } => match one_of_many(rt, rn, k, index, wback) {
            Some(before) => Op::StoreMulti {
                rn,
                regs: 1 << rt,
                wback,
                before,
            },
            None => op,
        },
        Op::Load {
            rt,
            size: 4,
            signed: false,
            addr:
                Addr::Base {
                    rn,
                    offset: Offset::Imm(k),
                    index,
                    wback,
                },
        } => match one_of_many(rt, rn, k, index, wback) {
            Some(before) => Op::LoadMulti {
                rn,
                regs: 1 << rt,
                wback,
                before,
            },
            None => op,
        },
        o => o,
    }
}

/// Whether the load or store of the word `rt` at `[rn, #k]` (`index`), `[rn, #k]!` (`index`
/// and `wback`) or `[rn], #k` (`wback`) is what a load or store of several registers does
/// with a list of that one register: Some(the address is decremented before, as `ldmdb` and
/// `stmdb` do).  Never with PC as the base (there is no such `ldm`), nor when the register is
/// the base and is written back (a `ldm` that would be UNPREDICTABLE).
fn one_of_many(rt: Reg, rn: Reg, k: i32, index: bool, wback: bool) -> Option<bool> {
    if rn == 15 || (wback && rt == rn) {
        return None;
    }
    match (k, index, wback) {
        (0, true, false) | (4, false, true) => Some(false),
        (-4, true, _) => Some(true),
        _ => None,
    }
}

/// Whether `v` is a Thumb-2 modified immediate (ThumbExpandImm: `0x000000XY`, `0x00XY00XY`,
/// `0xXY00XY00`, `0xXYXYXYXY`, or `1bcdefgh` rotated right by 8 to 31).
fn modified_imm(v: u32) -> bool {
    let b = v & 0xff;
    v < 0x100
        || v == (b << 16 | b)
        || v == (v >> 8 & 0xff) * 0x0100_0100
        || v == b * 0x0101_0101
        || (8..32).any(|r| (0x80..0x100).contains(&v.rotate_left(r)))
}

/// The instruction GNU as emits in place of `op` when `op`'s immediate has no encoding:
/// `and`↔`bic`, `orr`↔`orn`, `mov`↔`mvn`, `adc`↔`sbc` with the complement of the immediate,
/// `add`↔`sub` and `cmp`↔`cmn` with its negation (tc-arm.c, `thumb32_negate_data_op` and the
/// Thumb `add`/`sub` fix-ups).
///
/// Why accepting it keeps the comparison exact: a statement of an assembly source means the
/// instruction GNU as makes of it, and as makes this one only when the written immediate fits
/// no encoding of the written instruction (a modified immediate; for `add`/`sub` without `s`
/// also the 12 bits of `addw`/`subw`; for `mov` without `s` the 16 bits of `movw`), so the
/// substitute is never accepted where as would have kept the written instruction.  The two
/// compute the same result in every case (x & v = x & ~~v; x + v = x - (-v); x + v + C =
/// x - ~v - !C; with the same flags apart from the carry of the logical ones, which as takes
/// from the immediate it encodes).  `tst`, `teq`, `eor` and `rsb` have no substitute.
fn as_substitute(op: Op) -> Option<Op> {
    let Op::Dp {
        op: dp,
        s,
        rd,
        rn,
        src: Operand::Imm { value: v, .. },
    } = op
    else {
        return None;
    };
    let fits = modified_imm(v)
        || (!s && matches!(dp, DpOp::Add | DpOp::Sub) && v <= 0xfff)
        || (!s && dp == DpOp::Mov && v <= 0xffff);
    if fits {
        return None;
    }
    let (alt, w) = match dp {
        DpOp::And if rd.is_some() => (DpOp::Bic, !v),
        DpOp::Bic => (DpOp::And, !v),
        DpOp::Orr => (DpOp::Orn, !v),
        DpOp::Orn => (DpOp::Orr, !v),
        DpOp::Mov => (DpOp::Mvn, !v),
        DpOp::Mvn => (DpOp::Mov, !v),
        DpOp::Adc => (DpOp::Sbc, !v),
        DpOp::Sbc => (DpOp::Adc, !v),
        DpOp::Add => (DpOp::Sub, v.wrapping_neg()),
        DpOp::Sub => (DpOp::Add, v.wrapping_neg()),
        _ => return None,
    };
    Some(Op::Dp {
        op: alt,
        s,
        rd,
        rn,
        src: Operand::Imm { value: w, carry: None },
    })
}

/// The instruction without its target or literal address, and that address.
fn untarget(op: Op) -> (Op, Option<u32>) {
    match op {
        Op::B { cond, target } => (Op::B { cond, target: 0 }, Some(target)),
        Op::Bl { target } => (Op::Bl { target: 0 }, Some(target)),
        Op::Cbz { nonzero, rn, target } => (Op::Cbz { nonzero, rn, target: 0 }, Some(target)),
        Op::Adr { rd, target } => (Op::Adr { rd, target: 0 }, Some(target)),
        Op::LoadDual {
            rt,
            rt2,
            addr: Addr::Lit(a),
        } => (
            Op::LoadDual {
                rt,
                rt2,
                addr: Addr::Lit(0),
            },
            Some(a),
        ),
        Op::Load {
            rt,
            size,
            signed,
            addr: Addr::Lit(a),
        } => (
            Op::Load {
                rt,
                size,
                signed,
                addr: Addr::Lit(0),
            },
            Some(a),
        ),
        o => (o, None),
    }
}

/// With the flag-setting bit set, for the instructions that have one.
fn with_s(op: Op) -> Op {
    match op {
        Op::Dp { op, rd, rn, src, .. } => Op::Dp {
            op,
            s: true,
            rd,
            rn,
            src,
        },
        Op::ShiftReg { shift, rd, rn, rm, .. } => Op::ShiftReg {
            shift,
            s: true,
            rd,
            rn,
            rm,
        },
        Op::Mul { rd, rn, rm, .. } => Op::Mul { s: true, rd, rn, rm },
        o => o,
    }
}

/// The values a symbol of the image may stand for (an address; with the Thumb bit for code).
fn symbol_values(image: &Image, name: &str) -> Vec<u32> {
    let mut v: Vec<u32> = (image.symbols.iter())
        .filter(|s| s.name == name)
        .map(|s| s.addr | (s.kind == SymKind::Func) as u32)
        .collect();
    // (Whether an undefined symbol is code is not known: either way.)
    v.extend((image.externals.iter().filter(|e| e.1 == name)).flat_map(|e| [*e.0 & !1, *e.0 | 1]));
    v.sort_unstable();
    v.dedup();
    v
}

/// Compare the code at `start` with the source statements `lines`.
///
/// `lenient_s`: the source is in the older ("divided") syntax, where `mov r0, #1` and the like
/// name the flag-setting 16-bit instructions; a binary instruction that sets the flags where
/// the source has no `s` is then the same instruction.
pub fn compare(image: &Image, lines: &[Line], start: u32, lenient_s: bool) -> Result<Matched, Fail> {
    compare_in_section(image, lines, start, lenient_s, &[], false, |_| Ok(None))
}

/// [`compare`], for a routine of a source file whose section has literals of earlier
/// routines that the assembler has not placed yet.
///
/// GNU `as` keeps one literal pool per section: every `ldr rX, =value` of the section adds
/// its word to it (a value already there is shared), and the pool is placed, aligned to a
/// word, at the next `.ltorg` / `.pool`, or after the section's last statement when the
/// file ends.  The words of routines before this one since the last such place, and not
/// placed yet, are therefore placed at the first `.ltorg` / `.pool` of this routine, or
/// after its last statement when `flush_at_end` (nothing of its section follows it).
/// `pending` is the address of each such word in the binary, as the earlier routines'
/// comparisons found them: each was compared there with its statement's value.  The pool
/// may step over them where it is placed, as over the routine's own literals: they are
/// what the source puts there, word for word (a word is in `pending` only when the
/// comparison of its own statement succeeded).  A word of the binary that is not one of
/// them is still something the source does not have.
pub(crate) fn compare_in_section(
    image: &Image,
    lines: &[Line],
    start: u32,
    lenient_s: bool,
    pending: &[u32],
    flush_at_end: bool,
    binding: impl Fn(&str) -> Result<Option<u32>, Fail>,
) -> Result<Matched, Fail> {
    let mut pending = pending;
    let mut pc = start & !1;
    let mut m = Matched::default();
    let mut labels: HashMap<&str, u32> = HashMap::new();
    // (what the source says, the address in the binary, the statement, a code address?)
    let mut targets: Vec<(&Val, u32, &Line, bool)> = Vec::new();
    // (what the source says, the address in the binary, the statement, its index: the index
    // of a data word is `usize::MAX`)
    let mut literals: Vec<(&Val, u32, &Line, usize)> = Vec::new();
    // Data of 1, 2 or 4 bytes that is a difference of labels, known once all are placed:
    // (the value, its address, its size, the statement).
    let mut diffs: Vec<(&Val, u32, u8, &Line)> = Vec::new();
    // The halves `movw` / `movt` load of a value known once all is placed: (the value, the
    // upper half?, the immediate of the binary's instruction, the statement).
    let mut halves: Vec<(&Val, bool, u32, &Line)> = Vec::new();
    let mut it_left = 0u8;
    let at = |l: &Line| format!("line {}: `{}`", l.line, l.text);
    let read = |a: u32, n: u32| -> Result<&[u8], Fail> {
        image
            .read(a, n)
            .ok_or_else(|| Fail::Differs(format!("the binary ends at {a:#x}, the source goes on")))
    };
    let instruction = |pc: u32, in_it: bool| -> Result<Insn, Fail> {
        let b = read(pc, 4).or_else(|_| read(pc, 2))?;
        let insn = decode(b, pc, in_it).ok_or_else(|| Fail::Differs(format!("truncated instruction at {pc:#x}")))?;
        let first = u16::from_le_bytes([b[0], b[1]]);
        let second = (insn.len == 4).then(|| u16::from_le_bytes([b[2], b[3]]) as u32);
        let need = super::arch::need(first as u32, second);
        if image.profile.allows(need) == Some(false) {
            return Err(Fail::Unsupported(format!(
                "instruction at {pc:#x} {}",
                image.profile.refusal(need)
            )));
        }
        // A 32-bit load or store of several registers that is UNPREDICTABLE is what no
        // statement says: of one register (the statement is a `ldr` or `str`, see `canon`),
        // with the base in the list and written back, with LR and PC both loaded.
        if insn.len == 4
            && let Op::LoadMulti { rn, regs, wback, .. } | Op::StoreMulti { rn, regs, wback, .. } = insn.op
            && (regs.count_ones() < 2
                || (wback && regs >> rn & 1 != 0)
                || (matches!(insn.op, Op::LoadMulti { .. }) && regs >> 14 == 3))
        {
            return Err(Fail::Differs(format!(
                "the binary has the UNPREDICTABLE `{}` at {pc:#x}",
                insn.op
            )));
        }
        Ok(insn)
    };
    // Padding up to a multiple of `n`: zeros or no-operations.
    let pad = |pc: &mut u32, n: u32, zero_only: bool, m: &mut Matched| -> Result<(), Fail> {
        let from = *pc;
        while !(*pc).is_multiple_of(n) {
            if *pc & 1 == 1 {
                if read(*pc, 1)?[0] != 0 {
                    return Err(Fail::Differs(format!("alignment padding at {:#x} is not zero", *pc)));
                }
                *pc += 1;
                continue;
            }
            let b = read(*pc, 2)?;
            let hw = u16::from_le_bytes([b[0], b[1]]);
            // GNU as can mix narrow and wide Thumb NOPs (#229). Never
            // consume a halfword past the alignment boundary or accept
            // another hint (yield, wfi, ...) with the same first half.
            if !zero_only && hw == 0xf3af && n - *pc % n >= 4 && matches!(instruction(*pc, false)?.op, Op::Nop) {
                *pc += 4;
                continue;
            }
            if hw != 0 && (zero_only || !matches!(hw, 0xbf00 | 0x46c0)) {
                return Err(Fail::Differs(format!(
                    "the binary has something other than padding at {:#x}, where the source aligns",
                    *pc
                )));
            }
            *pc += 2;
        }
        if *pc > from {
            m.ranges.push((from, *pc));
        }
        Ok(())
    };
    // Literals placed here (words the loads matched so far refer to).
    // (`others`: words of earlier routines of the section placed here, see above; compared
    // by their own statements, counted as this routine's bytes too)
    let pool =
        |pc: &mut u32, literals: &[(&Val, u32, &Line, usize)], others: &[u32], m: &mut Matched| -> Result<(), Fail> {
            loop {
                let a = (*pc).next_multiple_of(4);
                let own = literals.iter().any(|l| l.1 == a);
                if !own && !others.contains(&a) {
                    return Ok(());
                }
                pad(pc, 4, false, m)?;
                if !own {
                    m.ranges.push((a, a + 4));
                }
                *pc = a + 4;
            }
        };
    for (k, l) in lines.iter().enumerate() {
        match &l.item {
            Item::Label(name) => {
                labels.insert(name, pc);
            }
            Item::Section => {
                return Err(Fail::Unsupported(format!(
                    "{}: a change of section in the middle of a routine",
                    at(l)
                )));
            }
            Item::Align(n) | Item::AlignZero(n) => {
                pool(&mut pc, &literals, &[], &mut m)?;
                pad(&mut pc, *n, matches!(l.item, Item::AlignZero(_)), &mut m)?
            }
            Item::Pool => {
                pool(&mut pc, &literals, pending, &mut m)?;
                // (the earlier routines' words are placed: the next pool is without them)
                pending = &[];
            }
            Item::Data(size, val) => {
                let b = read(pc, *size as u32)?;
                let have = b.iter().rev().fold(0u32, |v, &x| v << 8 | x as u32);
                match val {
                    Val::Imm(v) => {
                        let mask = if *size == 4 { u32::MAX } else { (1 << (8 * *size)) - 1 };
                        if have != v & mask {
                            return Err(Fail::Differs(format!("{}: the binary has {have:#x} at {pc:#x}", at(l))));
                        }
                    }
                    Val::Sym(..) if *size == 4 => literals.push((val, pc, l, usize::MAX)),
                    Val::Diff(..) | Val::HalfDiff(..) => diffs.push((val, pc, *size, l)),
                    Val::Sym(..) => return Err(Fail::Unsupported(format!("{}: a symbol in less than a word", at(l)))),
                }
                m.ranges.push((pc, pc + *size as u32));
                pc += *size as u32;
            }
            Item::LoadLit(rt, val) => {
                let insn = instruction(pc, it_left > 0)?;
                it_left = it_left.saturating_sub(1);
                match (canon(insn.op), val) {
                    (
                        Op::Load {
                            rt: r,
                            size: 4,
                            signed: false,
                            addr: Addr::Lit(a),
                        },
                        _,
                    ) if r == *rt => literals.push((val, a, l, k)),
                    // (the assembler may load a constant without a literal)
                    (
                        Op::Dp {
                            op: DpOp::Mov,
                            s: false,
                            rd: Some(r),
                            rn: None,
                            src: Operand::Imm { value, .. },
                        },
                        Val::Imm(v),
                    ) if r == *rt && value == *v => {}
                    (
                        Op::Dp {
                            op: DpOp::Mvn,
                            s: false,
                            rd: Some(r),
                            rn: None,
                            src: Operand::Imm { value, .. },
                        },
                        Val::Imm(v),
                    ) if r == *rt && !value == *v => {}
                    (have, _) => {
                        return Err(Fail::Differs(format!("{}: the binary has `{have}` at {pc:#x}", at(l))));
                    }
                }
                m.closed = false;
                m.ranges.push((pc, pc + insn.len as u32));
                m.insns += 1;
                pc += insn.len as u32;
            }
            Item::Half { op, val, upper } => {
                let insn = instruction(pc, it_left > 0)?;
                it_left = it_left.saturating_sub(1);
                // The binary's instruction must be the source's but for the immediate, which
                // is compared with the half of the value below.  (`movw` is a `mov` of a
                // 16-bit immediate that sets no flags: any encoding of that is the same.)
                let have = match (canon(insn.op), canon(*op)) {
                    (
                        Op::Dp {
                            op: DpOp::Mov,
                            s: false,
                            rd: Some(r),
                            rn: None,
                            src: Operand::Imm { value, .. },
                        },
                        Op::Dp {
                            op: DpOp::Mov,
                            s: false,
                            rd: Some(w),
                            rn: None,
                            ..
                        },
                    ) if r == w => Some(value),
                    (Op::Movt { rd: r, imm }, Op::Movt { rd: w, .. }) if r == w => Some(imm as u32),
                    _ => None,
                };
                let Some(have) = have else {
                    return Err(Fail::Differs(format!(
                        "{}: the binary has `{}` at {pc:#x}",
                        at(l),
                        insn.op
                    )));
                };
                halves.push((val, *upper, have, l));
                m.closed = false;
                m.ranges.push((pc, pc + insn.len as u32));
                m.insns += 1;
                pc += insn.len as u32;
            }
            Item::Insn(op, sym) => {
                let insn = instruction(pc, it_left > 0)?;
                let (mut have, mut target) = untarget(canon(insn.op));
                let mut want = canon(*op);
                // A PC-relative offset spells the address directly. Compare
                // that address here. A label instead waits for final placement.
                if let Op::Load { addr, .. } | Op::LoadDual { addr, .. } = &mut want
                    && let Addr::Base {
                        rn: 15,
                        offset: Offset::Imm(n),
                        index: true,
                        wback: false,
                    } = *addr
                {
                    *addr = Addr::Lit((pc.wrapping_add(4) & !3).wrapping_add(n as u32));
                    have = canon(insn.op);
                    target = None;
                }
                // (The older syntax: `mov` between low registers is `adds rd, rm, #0`.)
                let low_mov = match want {
                    Op::Dp {
                        op: DpOp::Mov,
                        s: false,
                        rd: Some(rd),
                        rn: None,
                        src:
                            Operand::Reg {
                                rm,
                                shift: Shift::Lsl,
                                amount: 0,
                            },
                    } if rd < 8 && rm < 8 => Some(Op::Dp {
                        op: DpOp::Add,
                        s: true,
                        rd: Some(rd),
                        rn: Some(rm),
                        src: Operand::Imm { value: 0, carry: None },
                    }),
                    _ => None,
                };
                let same = have == want
                    || (target.is_none() && sym.is_none() && as_substitute(want).map(canon) == Some(have))
                    || (lenient_s && insn.len == 2 && it_left == 0 && (have == with_s(want) || Some(have) == low_mov));
                if !same || target.is_some() != sym.is_some() {
                    return Err(Fail::Differs(format!(
                        "{}: the binary has `{}` at {pc:#x}",
                        at(l),
                        insn.op
                    )));
                }
                if let (Some(t), Some(v)) = (target, sym) {
                    if matches!(have, Op::Load { .. } | Op::LoadDual { .. }) {
                        // a load from a label: the label must be at that address
                        targets.push((v, t, l, false));
                    } else {
                        targets.push((v, t, l, true));
                    }
                }
                m.closed = it_left == 0
                    && match insn.op {
                        Op::B { cond: Cond::Al, .. } | Op::Bx { .. } | Op::Udf => true,
                        Op::LoadMulti { regs, .. } => regs & 0x8000 != 0,
                        _ => false,
                    };
                it_left = match insn.op {
                    Op::It { mask, .. } if mask & 0xf != 0 => 4 - (mask & 0xf).trailing_zeros() as u8,
                    _ => it_left.saturating_sub(1),
                };
                m.ranges.push((pc, pc + insn.len as u32));
                m.insns += 1;
                pc += insn.len as u32;
            }
        }
    }
    pool(&mut pc, &literals, if flush_at_end { pending } else { &[] }, &mut m)?;
    m.end = pc;
    // Where things point.
    let resolve = |v: &Val, l: &Line| -> Result<Vec<u32>, Fail> {
        match v {
            Val::Imm(k) => Ok(vec![*k]),
            Val::Diff(a, b, _) | Val::HalfDiff(a, b) => {
                // Two places of this routine: their distance, exactly (GNU as subtracts
                // addresses; neither has a Thumb bit).  Anything else is not compared.
                match (labels.get(a.as_str()), labels.get(b.as_str())) {
                    (Some(&x), Some(&y)) => Ok(vec![if let Val::Diff(_, _, add) = v {
                        x.wrapping_sub(y).wrapping_add(*add as u32)
                    } else {
                        ((i64::from(x) - i64::from(y)) / 2) as u32
                    }]),
                    _ => Err(Fail::Unsupported(format!(
                        "{}: a difference of symbols that are not both labels of the routine",
                        at(l)
                    ))),
                }
            }
            Val::Sym(name, add) => {
                let mut c: Vec<u32> = match labels.get(name.as_str()) {
                    // (`.`: the address of the statement itself, which has no Thumb bit)
                    Some(&a) if name.starts_with(HERE) => vec![a],
                    // (a label of this routine: with or without the Thumb bit, as its type says)
                    Some(&a) => vec![a, a | 1],
                    // Another replicated routine from this source file must
                    // resolve to the corresponding copy, even on a branch.
                    None => binding(name)?.map_or_else(|| symbol_values(image, name), |a| vec![a | 1]),
                };
                if c.is_empty() && image.meta.present && !image.soft_bounds {
                    // The symbol table is the linker's: the binary refers to something else.
                    return Err(Fail::Differs(format!(
                        "{}: the binary neither defines nor refers to `{}`",
                        at(l),
                        name.split('\u{1}').next().unwrap_or(name)
                    )));
                }
                if c.is_empty() {
                    return Err(Fail::Unsupported(format!(
                        "{}: `{}` is not a label of the routine nor a symbol of the binary",
                        at(l),
                        name.split('\u{1}').next().unwrap_or(name)
                    )));
                }
                for x in &mut c {
                    *x = x.wrapping_add(*add as u32);
                }
                Ok(c)
            }
        }
    };
    for (v, t, l, code) in targets {
        let c = resolve(v, l)?;
        if !c.iter().any(|&x| if code { x & !1 == t & !1 } else { x == t }) {
            return Err(Fail::Differs(format!(
                "{}: in the binary it refers to {t:#x}, in the source to {}",
                at(l),
                c.iter()
                    .map(|x| format!("{:#x}", x & !(code as u32)))
                    .collect::<Vec<_>>()
                    .join(" or ")
            )));
        }
    }
    for (v, a, l, k) in literals {
        let b = read(a, 4)?;
        let have = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        let c = resolve(v, l)?;
        if !c.contains(&have) {
            return Err(Fail::Differs(format!(
                "{}: the binary's literal at {a:#x} is {have:#x}, the source's value is {}",
                at(l),
                c.iter().map(|x| format!("{x:#x}")).collect::<Vec<_>>().join(" or ")
            )));
        }
        m.ranges.push((a, a + 4));
        if k != usize::MAX {
            m.literals.push((k, a));
        }
    }
    // A half of a value: the value must be one, but for the Thumb bit (whose half is the same
    // high one, so no `movw` / `movt` pair can mix the halves of two values the name could
    // stand for: a name that may stand for two places is not compared).
    for (v, upper, have, l) in halves {
        let c = resolve(v, l)?;
        if c.iter().any(|&x| x & !1 != c[0] & !1) {
            return Err(Fail::Unsupported(format!(
                "{}: the symbol may stand for several places",
                at(l)
            )));
        }
        if !c.iter().any(|&x| if upper { x >> 16 } else { x & 0xffff } == have) {
            return Err(Fail::Differs(format!(
                "{}: the binary has {have:#x}, the source's half is {:#x}",
                at(l),
                if upper { c[0] >> 16 } else { c[0] & 0xffff }
            )));
        }
    }
    for (v, a, size, l) in diffs {
        let b = read(a, size as u32)?;
        let have = b.iter().rev().fold(0u32, |v, &x| v << 8 | x as u32);
        let mask = if size == 4 { u32::MAX } else { (1 << (8 * size)) - 1 };
        let want = resolve(v, l)?[0] & mask;
        if have != want {
            return Err(Fail::Differs(format!(
                "{}: the binary has {have:#x} at {a:#x}, the source's value is {want:#x}",
                at(l)
            )));
        }
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ops(text: &str) -> Vec<Op> {
        (parse(text).unwrap().lines.into_iter())
            .filter_map(|l| match l.item {
                Item::Insn(op, _) => Some(op),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn mnemonics() {
        assert_eq!(mnemonic("bls"), Some(("b", false, Cond::Ls)));
        assert_eq!(mnemonic("bl"), Some(("bl", false, Cond::Al)));
        assert_eq!(mnemonic("bics"), Some(("bic", true, Cond::Al)));
        assert_eq!(mnemonic("bcs"), Some(("b", false, Cond::Cs)));
        assert_eq!(mnemonic("movseq"), Some(("mov", true, Cond::Eq)));
        assert_eq!(mnemonic("ldrsb"), Some(("ldrsb", false, Cond::Al)));
        assert_eq!(mnemonic("b.n"), Some(("b", false, Cond::Al)));
        assert_eq!(mnemonic("blx"), Some(("blx", false, Cond::Al)));
        assert_eq!(mnemonic("teq"), Some(("teq", false, Cond::Al)));
        assert_eq!(mnemonic("frob"), None);
    }

    #[test]
    fn statements() {
        let o = ops("str r4, [r0, #12] @ c\n mov r1, r8; movs r0, #1\n push {r4-r6, lr}\n ldr r3, [r1], #4");
        assert_eq!(o.len(), 5);
        assert_eq!(
            o[0],
            Op::Store {
                rt: 4,
                size: 4,
                addr: Addr::Base {
                    rn: 0,
                    offset: Offset::Imm(12),
                    index: true,
                    wback: false
                }
            }
        );
        assert_eq!(
            o[3],
            Op::StoreMulti {
                rn: 13,
                regs: 0x4070,
                wback: true,
                before: true
            }
        );
        assert!(parse("frob r0").is_err());
        assert!(parse(".code 32").is_err());
        let s = parse("1: b 1b\n b 1f\n1: .word 0x10, sym+4\n x = 3\n .byte x").unwrap();
        assert!(matches!(&s.lines[1].item, Item::Insn(_, Some(Val::Sym(n, 0))) if n == "1\u{1}1"));
        assert!(matches!(&s.lines[2].item, Item::Insn(_, Some(Val::Sym(n, 0))) if n == "1\u{1}2"));
        assert!(matches!(&s.lines[5].item, Item::Data(4, Val::Sym(n, 4)) if n == "sym"));
        assert!(matches!(&s.lines[6].item, Item::Data(1, Val::Imm(3))));
    }

    /// Immediates written as expressions are evaluated as GNU as does, by its precedence
    /// (`|` binds tighter than `+`).
    #[test]
    fn immediate_expressions() {
        for (text, plain) in [
            ("and r0, r0, #~7", "and r0, r0, #0xfffffff8"),
            ("AND R0, R0, #~7", "and r0, r0, #0xfffffff8"),
            ("movs r1, #(1 << 4) | 3", "movs r1, #19"),
            ("movs r1, #1 + 2 | 4", "movs r1, #7"),
            ("movs r1, #2 * 3 + 1", "movs r1, #7"),
            ("movs r1, #(0x80 >> 3) - 1", "movs r1, #15"),
            ("cmp r1, #-(2 * 3) & 0xff", "cmp r1, #250"),
            ("movs r1, #1 ! ~4", "movs r1, #5"),
            (".equ N, 5\n movs r1, #N * 2 + (N % 3)", "movs r1, #12"),
            ("ldr r0, =~0xff", "ldr r0, =0xffffff00"),
        ] {
            assert_eq!(items(text).last(), items(plain).last(), "{text}");
        }
        for bad in [
            "movs r1, #1 / 0",
            "movs r1, #(1 << 2",
            "movs r1, #1 == 1",
            "movs r1, #sym * 2",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    /// The items of a source, to compare a text with macros with the text written out.
    fn items(text: &str) -> Vec<String> {
        let s = parse(text).unwrap_or_else(|e| panic!("{e}"));
        s.lines.iter().map(|l| format!("{:?}", l.item)).collect()
    }

    /// `#` is a comment where GNU `as` starts a statement, and only there; what the C
    /// preprocessor would act on is a comment only in a text known not to be preprocessed.
    #[test]
    fn hash_comments() {
        let read = |plain: bool, text: &str| {
            let s = if plain { parse_plain(text) } else { parse(text) };
            s.map(|s| s.lines.iter().map(|l| format!("{:?}", l.item)).collect::<Vec<_>>())
        };
        let want = items("x:\n movs r0, #1\n movs r1, #2\n");
        // A comment with and without the preprocessor.
        for text in [
            "# c\nx:\n movs r0, #1\n movs r1, #2\n",
            "  \t# c ; movs r3, #3\nx: # c movs r3, #3\n movs r0, #1 ; # c\n movs r1, #2\n",
            "/* a */ x : /* b */ # c\n movs r0, #1\n# 5 \"f.s\"\n#\n#line 7\n movs r1, #2\n",
            "x:# c\n movs r0, #1;;# c\n movs r1, #2\n#APP\n#NO_APP\n#unknown word\n",
            "x: # if 0\n movs r0, #1 ; # define r1 r7\n movs r1, #2\n",
        ] {
            for plain in [false, true] {
                assert_eq!(read(plain, text).as_ref(), Ok(&want), "{text:?} (plain: {plain})");
            }
        }
        // A comment for GNU `as` alone: the preprocessor would act on it, or end it elsewhere.
        for text in [
            "x:\n#if 0\n movs r0, #1\n#endif\n movs r1, #2\n",
            "  # define r0 r5\nx:\n movs r0, #1\n movs r1, #2\n",
            "/* a */ #include \"x.h\"\nx:\n movs r0, #1\n movs r1, #2\n",
            "# c /* d\nx:\n movs r0, #1\n# */\n movs r1, #2\n",
            "x:\n movs r0, #1\n# c \\\n movs r1, #2\n",
        ] {
            assert_eq!(read(true, text).as_ref(), Ok(&want), "{text:?}");
            assert!(read(false, text).is_err(), "{text:?}");
        }
        // Not a comment: GNU `as` refuses these, and so are they here.
        for text in [
            "x:\n movs r0, #1 # c\n",
            "x:\n nop # c\n",
            "x:\n nop# c\n",
            "x:\n movw r0, #:lower16:x # c\n",
            // (GNU `as` reads a file that starts so without cleaning it up.)
            "#NO_APP\nx:\n movs r0, #1\n",
        ] {
            for plain in [false, true] {
                assert!(read(plain, text).is_err(), "{text:?} (plain: {plain})");
            }
        }
        // A `#` inside a string or a comment is neither.
        for plain in [false, true] {
            assert_eq!(
                read(plain, "/* a\n# if 0 */ x:\n movs r0, #1 @ # c\n movs r1, #2 // # c\n").as_ref(),
                Ok(&want)
            );
            assert_eq!(
                read(plain, ".ascii \"a;# if\" ; # c\n"),
                read(plain, ".ascii \"a;# if\"\n")
            );
        }
    }

    #[test]
    fn macros() {
        // A vector table as Trezor writes it.
        let table = "  .macro add_handler symbol_name:req\n    .word \\symbol_name\n    .weak \\symbol_name\n    \
                     .thumb_set \\symbol_name, default_handler\n  .endm\n\
                     vector_table:\n  .word _stack_section_end // linker\n  add_handler reset_handler\n    \
                     ADD_HANDLER\tNMI_Handler\n";
        let s = parse(table).unwrap();
        assert_eq!(
            items(table),
            items(
                "vector_table:\n .word _stack_section_end\n .word reset_handler\n .weak reset_handler\n \
                 .thumb_set reset_handler, default_handler\n .word NMI_Handler\n"
            )
        );
        // (An expanded statement counts as the line of its invocation.)
        assert_eq!(s.lines.iter().map(|l| l.line).collect::<Vec<_>>(), [6, 7, 8, 9]);

        // Defaults, keywords, varargs, `\()`, `\@`, blanks between arguments.
        let m = ".macro m a, b=7, c:vararg\n .word \\a, \\b, \\@\n .byte 1, \\c\n .endm\n\
                 m 1\n M 2 3 4, 5,6\n m b=9, a=4\n m 5,,\n\
                 .macro w x\n .word \\x\\()0, \\x\\(1)\n .endm\n w 1\n";
        assert_eq!(
            items(m),
            items(
                ".word 1, 7, 0\n .byte 1,\n .word 2, 3, 1\n .byte 1, 4, 5,6\n .word 4, 9, 2\n .byte 1,\n\
                 .word 5, 7, 3\n .byte 1,\n .word 10, 11\n"
            )
        );

        // `.exitm`; an invocation inside a body; a macro defined by a macro; `.purgem`; labels
        // before an invocation.
        let nested = ".macro inner r\n adds \\r, #1\n .exitm\n adds \\r, #2\n .endm\n\
                      .macro outer r, s\n inner \\r\n .macro made\n movs \\s, #3\n .endm\n movs \\s, \\r\n .endm\n\
                      f: outer r0, r1\n lbl: made; nop\n .purgem made\n .purgem inner\n";
        assert_eq!(
            items(nested),
            items("f:\n adds r0, #1\n movs r1, r0\n lbl:\n movs r1, #3\n nop\n")
        );
        assert!(parse(&format!("{nested} inner r0\n")).is_err());

        // `.rept` and `.irp`, inside macros too.
        let rep = ".rept 3\n nop\n .endr\n .irp r, r1, r2 r3\n push {\\r}\n .endr\n\
                   .macro z n\n .rept \\n\n .word \\@\n .endr\n .endm\n z 2\n z 0\n";
        assert_eq!(
            items(rep),
            items("nop\n nop\n nop\n push {r1}\n push {r2}\n push {r3}\n .word 0\n .word 0\n")
        );

        // `name = value` is an assignment even where a macro has that name.
        assert_eq!(items(".macro x\n nop\n .endm\n x = 3\n .byte x\n"), items(".byte 3\n"));
    }

    #[test]
    fn macro_errors() {
        let req = ".macro m a:req, b\n .word \\a\n .endm\n";
        assert!(parse(&format!("{req} m 1\n")).is_ok());
        for bad in [
            // a required argument missing
            format!("{req} m\n"),
            format!("{req} m , 2\n"),
            format!("{req} m b=2\n"),
            // too many arguments; an unknown or repeated keyword; positional after keyword
            format!("{req} m 1, 2, 3\n"),
            format!("{req} m c=1\n"),
            format!("{req} m a=1, a=2\n"),
            format!("{req} m a=1, 2\n"),
            // what the scrubber of GNU `as` would join, quotes and square brackets; a comma
            // in parentheses splits (`(1` and `2)`, which are no values)
            format!("{req} m 4 -1\n"),
            format!("{req} m (1, 2)\n"),
            format!("{req} m \"x\"\n"),
            format!("{req} m [1]\n"),
            // blocks not closed, not opened, not alone on their line
            ".macro m\n nop\n".into(),
            ".endm\n".into(),
            ".endr\n".into(),
            ".rept 2\n nop\n".into(),
            ".macro m; nop\n .endm\n".into(),
            "l: .macro m\n .endm\n".into(),
            ".macro m\n nop; .endm\n".into(),
            // nesting without end, a macro defined twice, a directive's name
            ".macro r\n r\n .endm\n r\n".into(),
            ".macro m\n .endm\n .macro M\n .endm\n".into(),
            ".macro .word\n .endm\n".into(),
            // `.exitm` outside a macro; `.purgem` of nothing; `\\@` outside a macro
            ".exitm\n".into(),
            ".purgem m\n".into(),
            ".irp r, 1\n .word \\@\n .endr\n".into(),
            // what is not supported
            ".irpc c, 123\n .byte \\c\n .endr\n".into(),
            ".rept N\n nop\n .endr\n".into(),
            ".rept 2\n .rept 2\n nop\n .endr\n .endr\n".into(),
            ".macro m x:frob\n .endm\n".into(),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    /// A macro argument in parentheses is one argument as GNU `as` takes it (checked with GNU
    /// as 2.47): blanks next to a parenthesis dropped, a blank inside parentheses kept and not
    /// a separator, a comma a separator wherever it is.
    #[test]
    fn parenthesised_macro_arguments() {
        let f = |names: &[&str]| -> Vec<Formal> {
            (names.iter())
                .map(|n| Formal {
                    name: n.to_string(),
                    req: false,
                    vararg: false,
                    def: String::new(),
                })
                .collect()
        };
        let abc = f(&["a", "b", "c"]);
        for (args, want) in [
            (
                "r3, 0, (((8) + (16*16)) + (4))",
                &["r3", "0", "(((8)+(16*16))+(4))"][..],
            ),
            ("r3, 0, ( 8+1 )", &["r3", "0", "(8+1)"]),
            ("r3, (1 2), 3", &["r3", "(1 2)", "3"]),
            ("(1, 2), 3", &["(1", "2)", "3"]),
            ("r3, 0 (1), 2", &["r3", "0(1)", "2"]),
            ("r3, x (1)", &["r3", "x(1)", ""]),
            ("r3, 0, (4) +5", &["r3", "0", "(4)+5"]),
            ("r3 (a b)c", &["r3(a b)c", "", ""]),
            ("x) y, z", &["x)y", "z", ""]),
        ] {
            assert_eq!(bind(&abc, args).unwrap(), want, "{args}");
        }
        // (a blank after `)` outside parentheses between name characters separates)
        assert_eq!(bind(&f(&["a", "b"]), "(1)a b").unwrap(), ["(1)a", "b"]);
        // (a blank next to an operator, which the scrubber drops too, is still refused)
        assert!(bind(&abc, "r3, 0, (8 + 1)").is_err());
        let text = ".syntax unified\n.macro fld reg, off, field\n ldr \\reg, [sp, #\\off]\n add \\reg, #\\field\n.endm\n fld r3, 0, (((8) + (16*16)) + (4))\n .irp v, ( 1+2 ), (3)\n .word \\v\n .endr\n";
        assert_eq!(
            items(text),
            [
                "Insn(Load { rt: 3, size: 4, signed: false, addr: Base { rn: 13, offset: Imm(0), index: true, wback: false } }, None)",
                "Insn(Dp { op: Add, s: false, rd: Some(3), rn: Some(3), src: Imm { value: 268, carry: None } }, None)",
                "Data(4, Imm(3))",
                "Data(4, Imm(3))",
            ]
        );
    }

    /// A name used before the statement that gives it its value is that value when the text
    /// gives it exactly one, a constant; otherwise the use is an error.
    #[test]
    fn names_used_before_their_value() {
        let text = " teq r3, svc\n ldr r1, =reset + 4\n .word svc * 2\n movw r0, #:lower16:big\n movt r0, #:upper16:big\n .set svc, 9\n big = 0x12345678\n .equ before, 3\n .set after, before + 1\n";
        assert_eq!(
            items(&format!(" .word after\n{text}")),
            [
                "Data(4, Imm(4))",
                "Insn(Dp { op: Eor, s: true, rd: None, rn: Some(3), src: Imm { value: 9, carry: None } }, None)",
                "LoadLit(1, Sym(\"reset\", 4))",
                "Data(4, Imm(18))",
                "Insn(Dp { op: Mov, s: false, rd: Some(0), rn: None, src: Imm { value: 22136, carry: None } }, None)",
                "Insn(Movt { rd: 0, imm: 4660 }, None)",
            ]
        );
        for bad in [
            // defined twice (GNU `as` would take the first definition for the earlier use)
            " teq r3, x\n .set x, 9\n .set x, 8\n",
            " teq r3, x\n .set x, 9\n x = 9\n",
            // by a value that is not a constant, or one that is itself used before its value
            " teq r3, x\n .set x, y\n .set y, 1\n",
            " teq r3, x\n .set x, lab\nlab: nop\n",
            " .word x\nx: nop\n",
            " .word x\n .set x, 1\nx: nop\n",
            " .word x\n .set x, 1\n .thumb_set x, f\n",
        ] {
            let r = parse(bad);
            let named = r.as_ref().is_ok_and(|s| {
                s.lines.iter().any(|l| {
                    matches!(
                        &l.item,
                        Item::Data(_, Val::Imm(_))
                            | Item::Insn(
                                Op::Dp {
                                    src: Operand::Imm { .. },
                                    ..
                                },
                                _
                            )
                    )
                })
            });
            assert!(!named, "{bad}: {r:?}");
        }
        // Nor is such a use left to a symbol of the binary of that name.
        for bad in [
            " ldr r0, =x\n .set x, 1\n .set x, 2\n",
            " .word x + 4\n x = lab\nlab: nop\n",
            " movw r0, #:lower16:x\n .equ x, y\n .equ y, 1\n",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        // A use after a definition is the value of the last definition before it.
        assert_eq!(
            items(" .set x, 1\n .word x\n .set x, 2\n .word x\n"),
            ["Data(4, Imm(1))", "Data(4, Imm(2))"]
        );
        // A half of a symbol is compared once the routine is placed.
        assert_eq!(
            items(" movw r2, #:lower16:table + 8\n movt r2, #:UPPER16:table + 8\n"),
            [
                "Half { op: Dp { op: Mov, s: false, rd: Some(2), rn: None, src: Imm { value: 0, carry: None } }, val: Sym(\"table\", 8), upper: false }",
                "Half { op: Movt { rd: 2, imm: 0 }, val: Sym(\"table\", 8), upper: true }",
            ]
        );
    }

    /// `modified_imm` is exactly the set of values ThumbExpandImm makes.
    #[test]
    fn modified_immediates() {
        let all: std::collections::HashSet<u32> = (0..4096u32)
            .map(|imm12| {
                let b = imm12 & 0xff;
                match imm12 >> 8 {
                    0 => b,
                    1 => b << 16 | b,
                    2 => b << 24 | b << 8,
                    3 => b * 0x0101_0101,
                    _ => (0x80 | (imm12 & 0x7f)).rotate_right(imm12 >> 7),
                }
            })
            .collect();
        let mut x = 0x1234_5678u32;
        for i in 0..200_000u32 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            // (random values, values of the set, and values one bit away from them)
            let v = match i % 3 {
                0 => x,
                1 => *all.iter().nth((x % 4096) as usize).unwrap_or(&0),
                _ => all.iter().nth((x % 4096) as usize).unwrap_or(&0) ^ (1 << (x >> 27)),
            };
            assert_eq!(modified_imm(v), all.contains(&v), "{v:#x}");
        }
    }

    /// Numbers as GNU as reads them (`assembler::integer`): a C suffix changes nothing, a
    /// leading 0 is octal, and what is no number there is none here.
    #[test]
    fn integers() {
        for (text, plain) in [
            (".word 0x12345678UL", ".word 0x12345678"),
            (".word 0x12345678u", ".word 0x12345678"),
            (".word 5ull, 5LU, 5l, 5Ll", ".word 5, 5, 5, 5"),
            (".word 010", ".word 8"),
            (".word 010u", ".word 8"),
            (".word 0b101ul", ".word 5"),
            (".word 0x1b, 0x1f, 0xbu", ".word 27, 31, 11"),
            (".byte 'a'", ".byte 97"),
            (".short 0x1234U", ".short 0x1234"),
            ("ldr r0, =0x12345678u", "ldr r0, =0x12345678"),
            ("ldr r0, =0x12345678ULL", "ldr r0, =0x12345678"),
            ("movs r0, #0x10u", "movs r0, #16"),
            ("movs r0, #020", "movs r0, #16"),
            ("movs r0, #(1ul << 4u) | 3", "movs r0, #19"),
            ("ldr r0, [r1, #4u]", "ldr r0, [r1, #4]"),
            ("svc 5u", "svc 5"),
            (".equ N, 0x10UL\n movs r0, #N", "movs r0, #16"),
            // The value of a name has the 64 bits GNU as computes with.
            (".equ N, -4\n .word N / 2", ".word 0xfffffffe"),
            (".equ N, -1\n .word N >> 40", ".word 0x00ffffff"),
            (".equ N, 1 << 40\n .word N >> 36", ".word 16"),
            (".equ N, 0xfffffffc\n .word N / 2", ".word 0x7ffffffe"),
            (".equ N, -4\n movs r0, #N + 8", "movs r0, #4"),
            (
                ".rept 010\n .byte 1\n .endr",
                ".byte 1\n .byte 1\n .byte 1\n .byte 1\n .byte 1\n .byte 1\n .byte 1\n .byte 1",
            ),
            (".rept 2u\n .byte 1\n .endr", ".byte 1\n .byte 1"),
        ] {
            assert_eq!(items(text), items(plain), "{text}");
        }
        for bad in [
            ".word 5uu",
            ".word 5lul",
            ".word 5lll",
            ".word 5ulu",
            ".word 5z",
            ".word 5i64",
            ".word 5h",
            ".word 5 u",
            ".word 08",
            ".word 019",
            ".word 0x",
            ".word 0b2",
            ".word 1B",
            ".word 1bu",
            ".word 01b",
            ".word 0f1",
            ".word 1e3",
            // an escape: `'\''` is 0x27 for GNU as
            ".byte '\\''",
            // more than 32 bits written out: GNU as truncates it where it is used
            ".word 0x100000000",
            "movs r0, #5uu",
            "ldr r0, =0x12345678uu",
            "ldr r0, =0x12345678lul",
            ".rept 08\n .byte 1\n .endr",
            ".rept 2uu\n .byte 1\n .endr",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    /// A statement in capitals is read in lower case but for what the case of a letter
    /// says: a symbol's name, a name given a value, a character, `1B`.
    #[test]
    fn statements_in_capitals() {
        for (text, plain) in [
            ("MOVS R0, #1", "movs r0, #1"),
            ("MOVS R0, #0X1FU", "movs r0, #31"),
            ("MOVS R0, #'A'", "movs r0, #65"),
            ("movs r0, #'A'", "movs r0, #65"),
            ("MOVS R0, #'a'", "movs r0, #97"),
            ("LDMIA R0, {R4, LR}", "ldmia r0, {r4, lr}"),
            ("LDR R0, =Start", "ldr r0, =Start"),
            ("LDR R0, =Start + 4", "ldr r0, =Start + 4"),
            ("BL Start", "bl Start"),
            ("1:\n SUBS R0, #1\n BNE 1b", "1:\n subs r0, #1\n bne 1b"),
            (".equ MASK, 3\n MOVS R0, #MASK", ".equ MASK, 3\n movs r0, #3"),
        ] {
            assert_eq!(items(text), items(plain), "{text}");
        }
        assert_ne!(items("LDR R0, =Start"), items("ldr r0, =start"));
        for bad in [
            // not the local label, and no number
            "1:\n SUBS R0, #1\n BNE 1B",
            "1:\n subs r0, #1\n bne 1B",
            "B 1F\n1:",
            // a name that has no value in the case it is written in
            ".equ mask, 3\n MOVS R0, #MASK",
            ".equ mask, 3\n .equ MASK, 5\n MOVS R0, #Mask",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    /// The loads and stores of several registers: a statement GNU as has no instruction for
    /// is not read, and of one register the instruction is the `ldr` or `str` GNU as makes.
    #[test]
    fn multi_register_transfers() {
        assert_eq!(
            ops("ldmia r0, {r4, lr}"),
            [Op::LoadMulti {
                rn: 0,
                regs: 0x4010,
                wback: false,
                before: false
            }]
        );
        assert_eq!(
            ops("stmfd sp!, {r4-r6, lr}"),
            [Op::StoreMulti {
                rn: 13,
                regs: 0x4070,
                wback: true,
                before: true
            }]
        );
        for (other, plain) in [
            ("ldm r0, {r4, lr}", "ldmia r0, {r4, lr}"),
            ("ldmfd r0, {r4, lr}", "ldmia r0, {r4, lr}"),
            ("ldmia.w r0, {r4, lr}", "ldmia r0, {r4, lr}"),
            ("ldmea r0!, {r4, pc}", "ldmdb r0!, {r4, pc}"),
            ("stm r0!, {r1, r2}", "stmia r0!, {r1, r2}"),
            ("stmea r0!, {r1, r2}", "stmia r0!, {r1, r2}"),
            ("stmfd r0!, {r1, r2}", "stmdb r0!, {r1, r2}"),
            ("stmdb sp!, {r4, lr}", "push {r4, lr}"),
            ("ldmia sp!, {r4, pc}", "pop {r4, pc}"),
            ("push {r4 - r6, lr}", "push {r4, r5, r6, lr}"),
        ] {
            assert_eq!(ops(other), ops(plain), "{other}");
        }
        for (many, one) in [
            ("ldmia r0, {r4}", "ldr r4, [r0]"),
            ("ldmia r0, {lr}", "ldr lr, [r0]"),
            ("ldmia r0!, {r4}", "ldr r4, [r0], #4"),
            ("ldmdb r0, {r4}", "ldr r4, [r0, #-4]"),
            ("ldmdb r0!, {r4}", "ldr r4, [r0, #-4]!"),
            ("ldmia sp, {r4}", "ldr r4, [sp]"),
            ("stmia r0, {r4}", "str r4, [r0]"),
            ("stmia r0!, {r4}", "str r4, [r0], #4"),
            ("stmdb r0, {r4}", "str r4, [r0, #-4]"),
            ("stmdb r0!, {r4}", "str r4, [r0, #-4]!"),
            ("push {r8}", "str r8, [sp, #-4]!"),
            ("pop {r8}", "ldr r8, [sp], #4"),
        ] {
            assert_eq!(canon(ops(many)[0]), canon(ops(one)[0]), "{many}");
        }
        for (many, other) in [
            ("ldmia r0, {r4}", "ldr r4, [r0], #4"),
            ("ldmia r0, {r4}", "ldr r4, [r0, #4]"),
            ("ldmia r0, {r4}", "ldr r5, [r0]"),
            ("ldmia r0, {r4}", "ldr r4, [r1]"),
            ("ldmia r0, {r4}", "ldrb r4, [r0]"),
            ("ldmia r0, {r4}", "str r4, [r0]"),
            ("ldmia r0!, {r4}", "ldr r4, [r0, #4]!"),
            ("ldmdb r0, {r4}", "ldr r4, [r0, #-4]!"),
            ("ldmia r0, {r4}", "ldmia r0, {r4, r5}"),
            ("ldmia r0, {r4, lr}", "ldmia r0!, {r4, lr}"),
            ("ldmia r0, {r4, lr}", "ldmia r0, {r4, pc}"),
            ("ldmia r0, {r4, lr}", "ldmia r1, {r4, lr}"),
            ("ldmia r0, {r4, lr}", "ldmdb r0, {r4, lr}"),
            ("ldmia r0, {r4, lr}", "stmia r0, {r4, lr}"),
        ] {
            assert_ne!(canon(ops(many)[0]), canon(ops(other)[0]), "{many}");
        }
        for bad in [
            "ldmia r0, {r4, sp}",
            "stmia r0, {r4, sp}",
            "stmia r0, {r4, pc}",
            "ldmia r0, {r4, lr, pc}",
            "pop {r4, lr, pc}",
            "pop {sp}",
            "push {pc}",
            "push {sp}",
            "ldmia pc, {r0, r1}",
            "ldmia r0!, {r0, r1}",
            "ldmia r0!, {r0}",
            "ldmdb r1!, {r1, r2}",
            "stmia r0!, {r0, r8}",
            "stmia r1!, {r0, r1}",
            "stmia sp, {r8}",
            "ldmia.n r0, {r4, lr}",
            "pop.n {r4, lr}",
            "push {}",
            "push {r4,}",
            "push {r4-r4}",
            "push {r5-r4}",
            "push r4",
            "ldmia r0, r1",
            "ldmib r0, {r1, r2}",
            "stmda r0, {r1, r2}",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
