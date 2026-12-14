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

pub(super) fn eval(tm: &mut Terms, name: &str, x: T) -> Option<T> {
    let ok = valid(tm, x);
    Some(match name {
        "valid" => tm.zext(ok, 8),
        "scalar" => {
            // A None's private payload may still be loaded by unpack().
            // Never impose char's validity on an invalid input code point.
            let nul = tm.konst(32, 0);
            tm.ite(ok, x, nul)
        }
        _ => return None,
    })
}
