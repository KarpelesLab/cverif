//! Borrowed UTF-8 strings and byte string literals. For bytewise operations,
//! prove the result on every input byte sequence. This includes invalid
//! UTF-8, so no validity precondition is needed for external &str values.

use super::expr::expr;
use super::*;

pub(super) fn is_literal(token: &str) -> bool {
    let token = token.strip_prefix('b').unwrap_or(token);
    token.starts_with('"')
        || token
            .strip_prefix('r')
            .is_some_and(|raw| raw.trim_start_matches('#').starts_with('"'))
}

/// Decoded bytes with no trailing terminator and whether this is a byte
/// string. Rust source normalises CRLF before interpreting escapes.
pub(super) fn literal(spelling: &str) -> Result<(Vec<u8>, bool)> {
    let bytes = spelling.starts_with('b');
    let token = spelling.strip_prefix('b').unwrap_or(spelling);
    let (raw, inner) = if let Some(raw) = token.strip_prefix('r') {
        let (hashes, body) = raw.split_once('"').ok_or("expected a raw string")?;
        let body = body.strip_suffix(hashes).ok_or("unmatched raw string delimiter")?;
        (true, body.strip_suffix('"').ok_or("invalid raw string")?)
    } else {
        (
            false,
            token
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .ok_or("invalid string literal")?,
        )
    };
    let inner = inner.replace("\r\n", "\n");
    if inner.contains('\r') || bytes && !inner.is_ascii() {
        return Err("invalid character in string literal".into());
    }
    if raw {
        return Ok((inner.into_bytes(), bytes));
    }
    let mut out = Vec::with_capacity(inner.len());
    let mut rest = inner.as_str();
    while let Some((prefix, tail)) = rest.split_once('\\') {
        out.extend_from_slice(prefix.as_bytes());
        if let Some(tail) = tail.strip_prefix('\n') {
            rest = tail.trim_start_matches([' ', '\n', '\t', '\r']);
        } else if !bytes && let Some(tail) = tail.strip_prefix("u{") {
            let (digits, tail) = tail.split_once('}').ok_or("unterminated Unicode escape")?;
            if !digits.bytes().all(|b| b.is_ascii_hexdigit() || b == b'_') {
                return Err("invalid Unicode escape".into());
            }
            let scalar = character::unicode_escape(digits)?;
            out.extend_from_slice(scalar.encode_utf8(&mut [0; 4]).as_bytes());
            rest = tail;
        } else {
            let n = if tail.starts_with('x') { 4 } else { 2 };
            let start = prefix.len();
            let escaped = rest.get(start..start + n).ok_or("invalid string escape")?;
            let value = constant::escape(escaped)?;
            if !bytes && !value.is_ascii() {
                return Err("non-ASCII string escape".into());
            }
            out.push(value);
            rest = &rest[start + n..];
        }
    }
    out.extend_from_slice(rest.as_bytes());
    Ok((out, bytes))
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn string_literal(&mut self, loc: Loc, token: &str) -> Result<Expr> {
        let (data, bytes) = literal(token)?;
        let n = u32::try_from(data.len()).map_err(|_| "string is too long")?;
        let array = memory::array_type(self.prog, UCHAR, n)?;
        let id = self.prog.strings.len() as u32;
        self.prog.strings.push(data.into());
        let place = Box::new(expr(loc, array, EK::Str(id)));
        let reference = memory::reference(self.prog, array);
        let address = expr(loc, reference, EK::Addr(place));
        if bytes {
            return Ok(address);
        }
        let data = expr::cast(address, self.prog.ptr_to(UCHAR));
        let count = expr(loc, UINT, EK::Const(n.into()));
        let ty = memory::str_type(self.prog);
        Ok(self.aggregate(loc, ty, vec![(0, data), (4, count)]))
    }

    pub(super) fn str_method(&mut self, x: Expr, name: &str, args: Cursor<'a>, depth: usize) -> Result<Expr> {
        match name {
            "as_bytes" => {
                args.done()?;
                self.as_slice_value(x)
            }
            "len" | "is_empty" | "as_ptr" => self.array_method(x, name, args, depth),
            _ => Err(format!("unsupported Rust str method '{name}'")),
        }
    }
}
