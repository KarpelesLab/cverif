//! Rust character values are Unicode scalars. Bytes and u32s stay
//! unrestricted, including the input to char::from_u32.
use super::expr::expr;
use super::*;
use crate::term::{T, Terms};

pub(super) fn literal(loc: Loc, spelling: &str) -> Result<Expr> {
    let raw = spelling
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .ok_or("invalid char literal")?;
    let ch = if let Some(digits) = raw.strip_prefix("\\u{").and_then(|s| s.strip_suffix('}')) {
        if digits.starts_with('_') {
            return Err("leading underscore in Unicode escape".into());
        }
        let digits = digits.replace('_', "");
        if digits.len() > 6 {
            return Err("too many digits in Unicode escape".into());
        }
        let n = u32::from_str_radix(&digits, 16).map_err(|_| "bad Unicode escape")?;
        char::from_u32(n).ok_or("invalid Unicode scalar")?
    } else if raw.starts_with('\\') {
        // The short escapes are shared with byte literals, except that
        // \xNN in a character literal must denote an ASCII character.
        let n = constant::escape(raw)?;
        if !n.is_ascii() {
            return Err("non-ASCII char escape".into());
        }
        n as char
    } else {
        let mut iter = raw.chars();
        let ch = iter.next().ok_or("empty char literal")?;
        if ch == '\t' || iter.next().is_some() {
            return Err("invalid char literal".into());
        }
        ch
    };
    Ok(expr(loc, RUST_CHAR, EK::Const(ch.into())))
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn char_item(&mut self, loc: Loc, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        match c.next()? {
            "MAX" => Ok(expr(loc, RUST_CHAR, EK::Const(char::MAX.into()))),
            "REPLACEMENT_CHARACTER" => Ok(expr(loc, RUST_CHAR, EK::Const(char::REPLACEMENT_CHARACTER.into()))),
            "MAX_LEN_UTF8" => Ok(expr(loc, UINT, EK::Const(4))),
            "MAX_LEN_UTF16" => Ok(expr(loc, UINT, EK::Const(2))),
            "from_u32" => {
                let mut args = c.group("(")?;
                let value = self.parse_expr(&mut args, 1, depth + 1)?;
                args.eat(",");
                args.done()?;
                let value = self.resolve(value, UINT)?;
                let (save, read) = self.save("<code point>", value);
                let value = self.builtin("__builtin_rust.char.scalar".into(), RUST_CHAR, vec![read.clone()]);
                let present = self.builtin("__builtin_rust.char.valid".into(), BOOL, vec![read]);
                let value = expr(loc, RUST_CHAR, EK::Comma(Box::new(save), Box::new(value)));
                self.wrap_option(value, present)
            }
            _ => Err("unsupported Rust char associated item".into()),
        }
    }

    /// A trait's by-value method can take precedence over an inherent
    /// one taking &self. Do not assume auto-borrowing where that could
    /// change which implementation Rust selects.
    pub(super) fn char_method(
        &mut self,
        mut receiver: Expr,
        owner: TypeId,
        name: &str,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let ascii = name.contains("ascii");
        if self.array_traits && (receiver.ty != owner || ascii) {
            return Err(format!("possible trait method '{name}'"));
        }
        let load = |pointer: Expr| {
            let loc = pointer.loc;
            let place = expr(loc, owner, EK::Deref(Box::new(pointer)));
            expr(loc, owner, EK::Load(Box::new(place)))
        };
        if receiver.ty != owner {
            self.prog.strict_aliasing_off = true;
            receiver = load(receiver);
        }
        let mut values = vec![receiver];
        let ret = match name {
            "len_utf8" | "len_utf16" => UINT,
            "to_ascii_uppercase" | "to_ascii_lowercase" => owner,
            "is_ascii"
            | "is_ascii_lowercase"
            | "is_ascii_uppercase"
            | "is_ascii_alphabetic"
            | "is_ascii_alphanumeric"
            | "is_ascii_digit"
            | "is_ascii_hexdigit"
            | "is_ascii_punctuation"
            | "is_ascii_control"
            | "is_ascii_graphic"
            | "is_ascii_whitespace"
            | "is_control"
            | "is_whitespace" => BOOL,
            "eq_ignore_ascii_case" => {
                let borrow = args.eat("&");
                let other = self.parse_expr(&mut args, 1, depth + 1)?;
                let other = if borrow {
                    self.resolve(other, owner)?
                } else {
                    let reference = memory::reference(self.prog, owner);
                    self.prog.strict_aliasing_off = true;
                    load(self.resolve(other, reference)?)
                };
                values.push(other);
                args.eat(",");
                BOOL
            }
            _ => return Err(format!("unsupported Rust character method '{name}'")),
        };
        args.done()?;
        Ok(self.builtin(format!("__builtin_rust.char.{name}"), ret, values))
    }
}

fn within(tm: &mut Terms, x: T, lo: u64, hi: u64) -> T {
    let start = tm.konst(tm.width(x), lo);
    let length = tm.konst(tm.width(x), hi - lo);
    let offset = tm.sub(x, start);
    tm.ule(offset, length)
}

pub(crate) fn valid(tm: &mut Terms, x: T) -> T {
    let in_range = within(tm, x, 0, 0x10ffff);
    let surrogate = within(tm, x, 0xd800, 0xdfff);
    let ordinary = tm.not(surrogate);
    tm.and(in_range, ordinary)
}

fn ranges(tm: &mut Terms, x: T, ranges: &[(u64, u64)]) -> T {
    let mut any = tm.fals();
    for &(lo, hi) in ranges {
        let member = within(tm, x, lo, hi);
        any = tm.or(any, member);
    }
    any
}

fn ascii_case(tm: &mut Terms, x: T, upper: bool) -> T {
    let convert = if upper {
        within(tm, x, 0x61, 0x7a)
    } else {
        within(tm, x, 0x41, 0x5a)
    };
    let bit = tm.konst(tm.width(x), 0x20);
    let changed = tm.xor(x, bit);
    tm.ite(convert, changed, x)
}

pub(super) fn eval(tm: &mut Terms, name: &str, args: &[(T, bool)]) -> Option<T> {
    let x = args.first()?.0;
    let test = match name {
        "valid" => valid(tm, x),
        "scalar" => {
            // A None's private payload may still be loaded by unpack().
            // Never impose char's validity on an invalid input code point.
            let ok = valid(tm, x);
            let nul = tm.konst(32, 0);
            return Some(tm.ite(ok, x, nul));
        }
        "to_ascii_lowercase" | "to_ascii_uppercase" => return Some(ascii_case(tm, x, name == "to_ascii_uppercase")),
        "eq_ignore_ascii_case" => {
            let a = ascii_case(tm, x, false);
            let b = ascii_case(tm, args.get(1)?.0, false);
            tm.eq(a, b)
        }
        "len_utf8" | "len_utf16" => {
            let thresholds: &[u64] = if name == "len_utf8" {
                &[0x80, 0x800, 0x10000]
            } else {
                &[0x10000]
            };
            let mut len = tm.konst(32, 1);
            for &min in thresholds {
                let start = tm.konst(32, min);
                let more = tm.ule(start, x);
                let extra = tm.zext(more, 32);
                len = tm.add(len, extra);
            }
            return Some(len);
        }
        "is_ascii" => within(tm, x, 0, 0x7f),
        "is_ascii_lowercase" => within(tm, x, 0x61, 0x7a),
        "is_ascii_uppercase" => within(tm, x, 0x41, 0x5a),
        "is_ascii_alphabetic" => ranges(tm, x, &[(0x41, 0x5a), (0x61, 0x7a)]),
        "is_ascii_alphanumeric" => ranges(tm, x, &[(0x30, 0x39), (0x41, 0x5a), (0x61, 0x7a)]),
        "is_ascii_digit" => within(tm, x, 0x30, 0x39),
        "is_ascii_hexdigit" => ranges(tm, x, &[(0x30, 0x39), (0x41, 0x46), (0x61, 0x66)]),
        "is_ascii_graphic" => within(tm, x, 0x21, 0x7e),
        "is_ascii_punctuation" => ranges(tm, x, &[(0x21, 0x2f), (0x3a, 0x40), (0x5b, 0x60), (0x7b, 0x7e)]),
        "is_ascii_control" => ranges(tm, x, &[(0, 0x1f), (0x7f, 0x7f)]),
        // ASCII whitespace excludes vertical tab, Unicode White_Space includes it.
        "is_ascii_whitespace" => ranges(tm, x, &[(9, 10), (12, 13), (32, 32)]),
        "is_control" => ranges(tm, x, &[(0, 0x1f), (0x7f, 0x9f)]),
        "is_whitespace" => ranges(
            tm,
            x,
            &[
                (9, 13),
                (0x20, 0x20),
                (0x85, 0x85),
                (0xa0, 0xa0),
                (0x1680, 0x1680),
                (0x2000, 0x200a),
                (0x2028, 0x2029),
                (0x202f, 0x202f),
                (0x205f, 0x205f),
                (0x3000, 0x3000),
            ],
        ),
        _ => return None,
    };
    Some(tm.zext(test, 8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_and_encoding_boundaries() {
        let mut tm = Terms::new();
        for n in (0..=256).chain((0x2000..=0x2060).chain([
            0x7ff, 0x800, 0x167f, 0x1680, 0x1681, 0x2fff, 0x3000, 0x3001, 0xd7ff, 0xe000, 0xffff, 0x10000, 0x10ffff,
        ])) {
            let c = char::from_u32(n).unwrap();
            let x = tm.konst(32, n.into());
            for (name, expected) in [
                ("is_ascii_whitespace", u64::from(c.is_ascii_whitespace())),
                ("is_whitespace", u64::from(c.is_whitespace())),
                ("is_control", u64::from(c.is_control())),
                ("len_utf8", c.len_utf8() as u64),
                ("len_utf16", c.len_utf16() as u64),
            ] {
                let result = eval(&mut tm, name, &[(x, false)]).unwrap();
                assert_eq!(tm.as_const(result), Some(expected), "{name} U+{n:04X}");
            }
        }
    }
}
