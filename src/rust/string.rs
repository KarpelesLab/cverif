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

pub(super) fn byte_view(prog: &Program, ty: TypeId) -> bool {
    memory::slice_elem(prog, ty) == Some(UCHAR)
        || memory::is_ref(prog, ty)
            && prog
                .pointee(ty)
                .and_then(|elem| memory::fixed(prog, elem))
                .is_some_and(|(elem, _)| elem == UCHAR)
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn string_literal(&mut self, loc: Loc, token: &str) -> Result<Expr> {
        let (data, bytes) = literal(token)?;
        self.string_data(loc, data, bytes)
    }

    pub(super) fn string_data(&mut self, loc: Loc, data: Vec<u8>, bytes: bool) -> Result<Expr> {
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

    pub(super) fn str_method(&mut self, x: Expr, name: &str, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        match name {
            "get" => {
                self.check_memory_method(name)?;
                self.str_get(x, args, depth)
            }
            "is_char_boundary" => {
                self.check_memory_method(name)?;
                let index = self.parse_expr(&mut args, 1, depth + 1)?;
                args.eat(",");
                args.done()?;
                let index = self.resolve(index, UINT)?;
                let (data, len) = self.array_parts(x)?;
                self.prog.strict_aliasing_off = true;
                Ok(self.builtin(
                    "__builtin_rust.bytes.is_char_boundary".into(),
                    BOOL,
                    vec![data, len, index],
                ))
            }
            "as_bytes" => {
                self.check_memory_method(name)?;
                args.done()?;
                self.as_slice_value(x)
            }
            "len"
            | "is_empty"
            | "as_ptr"
            | "is_ascii"
            | "split_at"
            | "starts_with"
            | "ends_with"
            | "eq_ignore_ascii_case" => self.array_method(x, name, args, depth),
            _ => Err(format!("unsupported Rust str method '{name}'")),
        }
    }

    /// Unlike indexing, get returns None for a reversed or out-of-bounds
    /// range or a cut through a code point. The endpoints are evaluated
    /// once in order, even when an earlier endpoint is already invalid.
    fn str_get(&mut self, x: Expr, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        let (loc, ty) = (x.loc, x.ty);
        let (base, len) = self.array_parts(x)?;
        let (data_init, data) = self.save("<str data>", base);
        let (len_init, len) = self.save("<str length>", len);
        let start = if matches!(args.peek(), ".." | "..=") {
            expr(loc, UINT, EK::Const(0))
        } else {
            let i = self.parse_expr(&mut args, 1, depth + 1)?;
            self.resolve(i, UINT)?
        };
        let inclusive = args.eat("..=");
        if !inclusive {
            args.expect("..")?;
        }
        let end = if !inclusive && matches!(args.peek(), "" | ",") {
            len.clone()
        } else {
            let i = self.parse_expr(&mut args, 1, depth + 1)?;
            self.resolve(i, UINT)?
        };
        args.eat(",");
        args.done()?;
        let (lo_init, lo) = self.save("<str start>", start);
        let (hi_init, hi) = self.save("<str end>", end);
        let fits = self.binary(if inclusive { "<" } else { "<=" }, hi.clone(), len.clone())?;
        // The inclusive end is incremented only once we know it is
        // below the string length. In particular MAX always gives None.
        let hi = if inclusive {
            let one = expr(loc, UINT, EK::Const(1));
            expr(loc, UINT, EK::Bin(BinOp::Add, Box::new(hi), Box::new(one)))
        } else {
            hi
        };
        let ordered = self.binary("<=", lo.clone(), hi.clone())?;
        let mut valid = self.binary("&&", fits, ordered)?;
        for endpoint in [lo.clone(), hi.clone()] {
            let boundary = self.builtin(
                "__builtin_rust.bytes.is_char_boundary".into(),
                BOOL,
                vec![data.clone(), len.clone(), endpoint],
            );
            valid = self.binary("&&", valid, boundary)?;
        }
        self.prog.strict_aliasing_off = true;
        // Use the same checked view as ordinary slicing on the Some
        // branch, including the first-byte invariant for a zero end.
        let address = self.builtin(
            "__builtin_rust.bytes.str_slice".into(),
            data.ty,
            vec![data, len, lo.clone(), hi.clone()],
        );
        let count = expr(loc, UINT, EK::Bin(BinOp::Sub, Box::new(hi), Box::new(lo)));
        let view = self.aggregate(loc, ty, vec![(0, address), (4, count)]);
        let some = self.make_option(loc, ty, Some(view))?;
        let none = self.make_option(loc, ty, None)?;
        let value = expr(loc, some.ty, EK::Cond(Box::new(valid), Box::new(some), Box::new(none)));
        Ok([data_init, len_init, lo_init, hi_init]
            .into_iter()
            .rev()
            .fold(value, |last, first| block_expr::sequence(first, last)))
    }

    pub(super) fn bytes_method(&mut self, x: Expr, name: &str, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        if name == "is_ascii" {
            args.done()?;
            let (data, len) = self.array_parts(x)?;
            self.prog.strict_aliasing_off = true;
            return Ok(self.builtin("__builtin_rust.bytes.is_ascii".into(), BOOL, vec![data, len]));
        }
        let mut pattern = self.parse_expr(&mut args, 1, depth + 1)?;
        args.eat(",");
        args.done()?;
        // A char pattern matches the corresponding UTF-8 bytes at a
        // boundary. Construct them only for source constants.
        if memory::is_str(self.prog, x.ty) && matches!(name, "starts_with" | "ends_with") && pattern.ty == RUST_CHAR {
            let n = constant::fold(self.prog, &pattern).ok_or("expected constant character pattern")?;
            let c = char::from_u32(n as u32).ok_or("invalid character pattern")?;
            pattern = self.string_data(pattern.loc, c.to_string().into_bytes(), false)?;
        }
        self.bytes_test(x, pattern, name)
    }

    pub(super) fn bytes_test(&mut self, left: Expr, right: Expr, name: &str) -> Result<Expr> {
        if !byte_view(self.prog, left.ty)
            || !byte_view(self.prog, right.ty)
            || memory::is_str(self.prog, left.ty) != memory::is_str(self.prog, right.ty)
        {
            return Err("expected two strings or two borrowed byte sequences".into());
        }
        let (a, len) = self.array_parts(left)?;
        let (b, n) = self.array_parts(right)?;
        self.prog.strict_aliasing_off = true;
        Ok(self.builtin(format!("__builtin_rust.bytes.{name}"), BOOL, vec![a, len, b, n]))
    }
}
