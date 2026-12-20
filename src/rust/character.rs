//! Rust character values are Unicode scalars. Bytes and u32s stay
//! unrestricted, including the input to char::from_u32.
use super::expr::expr;
use super::*;
use crate::term::{T, Terms};

impl Options {
    /// Declare the build's encoding of a unit alternative beside a char.
    /// This is a fact about the entire Rust build, including dependencies.
    pub fn set_char_empty(&mut self, word: &str) -> Result<()> {
        if self.char_empty.is_some() {
            return Err("duplicate --rust-char-empty".into());
        }
        self.char_empty = Some(match word {
            "0x110000" => 0x110000,
            "0xffffffff" => u32::MAX,
            _ => return Err("expected --rust-char-empty 0x110000 or 0xffffffff".into()),
        });
        Ok(())
    }
}

pub(super) fn unicode_escape(digits: &str) -> Result<char> {
    if digits.starts_with('_') {
        return Err("leading underscore in Unicode escape".into());
    }
    let digits = digits.replace('_', "");
    if digits.len() > 6 {
        return Err("too many digits in Unicode escape".into());
    }
    let n = u32::from_str_radix(&digits, 16).map_err(|_| "bad Unicode escape")?;
    char::from_u32(n).ok_or_else(|| "invalid Unicode scalar".into())
}

pub(super) fn literal(loc: Loc, spelling: &str) -> Result<Expr> {
    let raw = spelling
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
        .ok_or("invalid char literal")?;
    let ch = if let Some(digits) = raw.strip_prefix("\\u{").and_then(|s| s.strip_suffix('}')) {
        unicode_escape(digits)?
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
            name @ ("from_u32" | "from_digit") => {
                let mut args = c.group("(")?;
                let value = self.parse_expr(&mut args, 1, depth + 1)?;
                let mut values = vec![self.resolve(value, UINT)?];
                if name == "from_digit" {
                    args.expect(",")?;
                    let radix = self.parse_expr(&mut args, 1, depth + 1)?;
                    values.push(self.resolve(radix, UINT)?);
                }
                args.eat(",");
                args.done()?;
                self.char_conversion(name, RUST_CHAR, values)
            }
            _ => Err("unsupported Rust char associated item".into()),
        }
    }

    fn char_conversion(&mut self, name: &str, ty: TypeId, args: Vec<Expr>) -> Result<Expr> {
        let (saves, reads): (Vec<_>, Vec<_>) = args.into_iter().map(|x| self.save("<conversion>", x)).unzip();
        let mut value = self.builtin(format!("__builtin_rust.char.{name}.value"), ty, reads.clone());
        let present = self.builtin(format!("__builtin_rust.char.{name}.present"), BOOL, reads);
        // The payload is evaluated first. Save both arguments there,
        // in order, before computing either field of the Option.
        for save in saves.into_iter().rev() {
            value = expr(save.loc, ty, EK::Comma(Box::new(save), Box::new(value)));
        }
        self.wrap_option(value, present)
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
        if receiver.ty != owner || ascii {
            self.check_memory_method(name)?;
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
        if let Some(conversion) = string::ascii_conversion(name) {
            args.done()?;
            let EK::Load(place) = receiver.kind else {
                return Err("expected a place for in-place ASCII conversion".into());
            };
            return Ok(self.ascii_update(*place, conversion));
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
            "to_digit" | "is_digit" => {
                let radix = self.parse_expr(&mut args, 1, depth + 1)?;
                values.push(self.resolve(radix, UINT)?);
                args.eat(",");
                args.done()?;
                return if name == "to_digit" {
                    self.char_conversion(name, UINT, values)
                } else {
                    Ok(self.builtin("__builtin_rust.char.to_digit.present".into(), BOOL, values))
                };
            }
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

    /// Read and write the same place, even when finding its address has
    /// side effects. Only ASCII letters change, for both u8 and char.
    pub(super) fn ascii_update(&mut self, place: Expr, method: &str) -> Expr {
        let (loc, ty) = (place.loc, place.ty);
        let prev = expr(loc, ty, EK::Prev);
        let value = self.builtin(format!("__builtin_rust.char.{method}"), ty, vec![prev]);
        let update = expr(loc, ty, EK::AssignOp(Box::new(place), Box::new(value), false));
        expr::cast(update, VOID)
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

pub(crate) fn ascii_case(tm: &mut Terms, x: T, upper: bool) -> T {
    let convert = if upper {
        within(tm, x, 0x61, 0x7a)
    } else {
        within(tm, x, 0x41, 0x5a)
    };
    let bit = tm.konst(tm.width(x), 0x20);
    let changed = tm.xor(x, bit);
    tm.ite(convert, changed, x)
}

/// Rust accepts 0 and 1 for char::from_digit, but to_digit (including
/// is_digit) panics unless the radix lies between 2 and 36, inclusive.
pub(crate) fn radix_valid(tm: &mut Terms, name: &str, args: &[(T, bool)]) -> Option<T> {
    let minimum = match name.split_once('.')?.0 {
        "from_digit" => 0,
        "to_digit" => 2,
        _ => return None,
    };
    Some(within(tm, args.get(1)?.0, minimum, 36))
}

fn conversion(tm: &mut Terms, name: &str, args: &[(T, bool)]) -> Option<(T, T)> {
    let x = args.first()?.0;
    let (value, present) = match name {
        "from_u32" => (x, valid(tm, x)),
        "from_digit" => {
            let radix = args.get(1)?.0;
            let decimal = within(tm, x, 0, 9);
            let number = tm.add_const(x, '0' as u64);
            let letter = tm.add_const(x, 'a' as u64 - 10);
            (tm.ite(decimal, number, letter), tm.ult(x, radix))
        }
        "to_digit" => {
            let radix = args.get(1)?.0;
            let decimal = within(tm, x, 0x30, 0x39);
            let folded = ascii_case(tm, x, false);
            let alpha = within(tm, folded, 0x61, 0x7a);
            let zero = tm.konst(32, '0' as u64);
            let base = tm.konst(32, 'a' as u64 - 10);
            let number = tm.sub(x, zero);
            let letter = tm.sub(folded, base);
            let value = tm.ite(decimal, number, letter);
            let in_range = tm.ult(value, radix);
            let digit = tm.or(decimal, alpha);
            (value, tm.and(digit, in_range))
        }
        _ => return None,
    };
    // A None's private payload may still be loaded by unpack().
    // Never impose char's validity on an invalid input code point.
    let nul = tm.konst(32, 0);
    Some((tm.ite(present, value, nul), present))
}

pub(super) fn eval(tm: &mut Terms, name: &str, args: &[(T, bool)]) -> Option<T> {
    let x = args.first()?.0;
    if let Some((conversion_name, field)) = name.split_once('.') {
        let (value, present) = conversion(tm, conversion_name, args)?;
        return match field {
            "value" => Some(value),
            "present" => Some(tm.zext(present, 8)),
            _ => None,
        };
    }
    let test = match name {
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
