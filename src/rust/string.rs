//! Borrowed UTF-8 strings and byte string literals. For bytewise operations,
//! prove the result on every input byte sequence. This includes invalid
//! UTF-8. Character boundary checks can rely on specific properties of
//! valid strings, which are recorded in the report.

use super::expr::expr;
use super::*;

const UTF8_ERROR: &str = "<Rust Utf8Error>";

pub(super) fn utf8_error(prog: &Program, ty: TypeId) -> bool {
    matches!(prog.types.get(ty as usize), Some(Type::Record(id)) if prog.records[*id as usize].name.as_deref() == Some(UTF8_ERROR))
}

pub(super) fn utf8_result(prog: &Program, ty: TypeId) -> bool {
    prog.rust_results
        .get(&ty)
        .is_some_and(|&(ok, err)| memory::is_str(prog, ok) && utf8_error(prog, err))
}

pub(super) fn is_literal(token: &str) -> bool {
    if lex::doc(token).is_some() {
        return true;
    }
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
    Ok((decode(token, bytes, bytes)?, bytes))
}

// A C string permits both Unicode characters and non-ASCII byte
// escapes. An ordinary string or byte string permits just one of them.
pub(super) fn c_literal(token: &str) -> Result<Vec<u8>> {
    let mut data = decode(token.strip_prefix('c').ok_or("expected C string")?, false, true)?;
    if data.contains(&0) {
        return Err("interior NUL in Rust C string".into());
    }
    data.push(0);
    Ok(data)
}

fn decode(token: &str, bytes: bool, byte_escapes: bool) -> Result<Vec<u8>> {
    let (raw, inner) = if let Some(doc) = lex::doc(token) {
        (true, doc)
    } else if let Some(raw) = token.strip_prefix('r') {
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
        return Ok(inner.into_bytes());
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
            if !byte_escapes && !value.is_ascii() {
                return Err("non-ASCII string escape".into());
            }
            out.push(value);
            rest = &rest[start + n..];
        }
    }
    out.extend_from_slice(rest.as_bytes());
    Ok(out)
}

/// Validate the declared reference before recording the literal. An array
/// reference retains its exact extent, even when it is only used as a slice.
pub(super) fn borrowed_literal(prog: &Program, ty: TypeId, token: &str) -> Result<Arc<[u8]>> {
    let (data, bytes) = literal(token)?;
    let len = u32::try_from(data.len()).map_err(|_| "string is too long")?;
    let slice = memory::slice_elem(prog, ty) == Some(UCHAR);
    let fixed = memory::is_ref(prog, ty) && prog.pointee(ty).and_then(|t| memory::fixed(prog, t)) == Some((UCHAR, len));
    if !(slice || fixed) || memory::is_str(prog, ty) == bytes {
        return Err("incompatible Rust string type".into());
    }
    Ok(data.into())
}

fn immediate_view(value: &Expr) -> Option<(&Expr, &Expr)> {
    let EK::Load(place) = &value.kind else { return None };
    let EK::Compound { zero: false, items, .. } = &place.kind else {
        return None;
    };
    let [(0, data), (4, count)] = items.as_slice() else {
        return None;
    };
    Some((data, count))
}

/// Recognize just the immediate address or view created by string_data
/// and slice coercion. Neither field may hide an unevaluated expression.
pub(super) fn literal_data<'p>(prog: &'p Program, value: &Expr) -> Option<&'p Arc<[u8]>> {
    let (ptr, len) = if memory::slice_elem(prog, value.ty) == Some(UCHAR) {
        let (data, count) = immediate_view(value)?;
        let EK::Cast(ptr) = &data.kind else { return None };
        let EK::Const(len) = count.kind else { return None };
        (ptr.as_ref(), Some(len))
    } else {
        (value, None)
    };
    let EK::Addr(target) = &ptr.kind else { return None };
    let EK::Str(id) = target.kind else { return None };
    let bytes = prog.strings.get(id as usize)?;
    let n = u32::try_from(bytes.len()).ok()?;
    (memory::is_ref(prog, ptr.ty)
        && prog.pointee(ptr.ty) == Some(target.ty)
        && memory::fixed(prog, target.ty) == Some((UCHAR, n))
        && len.is_none_or(|len| len == u64::from(n)))
    .then_some(bytes)
}

pub(super) fn byte_view(prog: &Program, ty: TypeId) -> bool {
    memory::slice_elem(prog, ty) == Some(UCHAR)
        || memory::is_ref(prog, ty)
            && prog
                .pointee(ty)
                .and_then(|elem| memory::fixed(prog, elem))
                .is_some_and(|(elem, _)| elem == UCHAR)
}

pub(super) fn ascii_conversion(name: &str) -> Option<&'static str> {
    match name {
        "make_ascii_uppercase" => Some("to_ascii_uppercase"),
        "make_ascii_lowercase" => Some("to_ascii_lowercase"),
        _ => None,
    }
}

pub(super) fn ascii_method(name: &str) -> bool {
    matches!(name, "trim_ascii" | "trim_ascii_start" | "trim_ascii_end") || ascii_conversion(name).is_some()
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn string_literal(&mut self, loc: Loc, token: &str) -> Result<Expr> {
        let (data, bytes) = literal(token)?;
        self.string_data(loc, data, bytes)
    }

    pub(super) fn string_data(&mut self, loc: Loc, data: impl Into<Arc<[u8]>>, bytes: bool) -> Result<Expr> {
        let data = data.into();
        let n = u32::try_from(data.len()).map_err(|_| "string is too long")?;
        let array = memory::array_type(self.prog, UCHAR, n)?;
        let id = self.prog.strings.len() as u32;
        self.prog.strings.push(data);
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

    /// The local Result keeps the input view and a validation status.
    /// The low word counts validated bytes. An error sets bit 34 and
    /// stores its length in bits 32..33 (zero for an incomplete scalar).
    /// This private encoding preserves every possible slice offset and
    /// makes no assumption about rustc's layout.
    pub(super) fn checked_utf8(&mut self, loc: Loc, data: Expr, len: Expr) -> Result<Expr> {
        let ok = memory::str_type(self.prog);
        let (ty, err) =
            if let Some((&ty, &(_, err))) = self.prog.rust_results.iter().find(|(t, _)| utf8_result(self.prog, **t)) {
                (ty, err)
            } else {
                let err = types::layout(self.prog, UTF8_ERROR.into(), vec![("<status>".into(), ULLONG)])?;
                let ty = types::layout(
                    self.prog,
                    "<Rust Result>".into(),
                    vec![("<view>".into(), ok), ("<error>".into(), err)],
                )?;
                self.prog.rust_results.insert(ty, (ok, err));
                (ty, err)
            };
        let fixed = matches!(len.kind, EK::Const(n) if n <= crate::c::exec::MAX_MEM_INLINE);
        let (save_data, data) = self.save("<bytes>", data);
        let (save_len, len) = self.save("<length>", len);
        let check = if fixed {
            self.builtin(
                "__builtin_rust.bytes.from_utf8".into(),
                ULLONG,
                vec![data.clone(), len.clone()],
            )
        } else {
            // Validate until the first error or the end. Use ordinary
            // source control flow, so pending iterations count against
            // the same exploration limits as an explicit scan.
            let (init, state) = self.save("<utf8 state>", expr(loc, ULLONG, EK::Const(0)));
            let more = self.binary("<", state.clone(), expr::cast(len.clone(), ULLONG))?;
            let next = self.builtin(
                "__builtin_rust.bytes.utf8_advance".into(),
                ULLONG,
                vec![data.clone(), len.clone(), expr::cast(state.clone(), UINT)],
            );
            let EK::Load(place) = &state.kind else { unreachable!() };
            let update = expr(loc, ULLONG, EK::Assign(place.clone(), Box::new(next)));
            let stmt = |kind| Stmt { loc, kind };
            let scan = stmt(SK::While(more, Box::new(stmt(SK::Expr(update)))));
            self.control_value(vec![stmt(SK::Expr(init)), scan], state)
        };
        let error = self.aggregate(loc, err, vec![(0, check)]);
        let view = self.aggregate(loc, ok, vec![(0, data), (4, len)]);
        let result = self.aggregate(loc, ty, vec![(0, view), (8, error)]);
        Ok(block_expr::sequence(save_data, block_expr::sequence(save_len, result)))
    }

    pub(super) fn utf8_error_method(&mut self, x: Expr, name: &str) -> Result<Expr> {
        self.check_memory_method(name)?;
        let loc = x.loc;
        let (save, error) = self.save("<utf8 error>", x);
        let EK::Load(place) = &error.kind else { unreachable!() };
        let code = variant::member(place, ULLONG, 0);
        let word = |n| expr(loc, UINT, EK::Const(n));
        let value = match name {
            "valid_up_to" => expr::cast(code, UINT),
            "error_len" => {
                let high = self.binary(">>", code, word(32))?;
                let len = self.binary("&", expr::cast(high, UINT), word(3))?;
                let present = self.binary("!=", len.clone(), word(0))?;
                self.wrap_option(len, present)?
            }
            _ => return Err(format!("unsupported Rust Utf8Error method '{name}'")),
        };
        Ok(block_expr::sequence(save, value))
    }

    pub(super) fn str_method(&mut self, x: Expr, name: &str, mut args: Cursor<'a>, depth: usize) -> Result<Expr> {
        match name {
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
            "as_bytes" | "as_bytes_mut" => {
                self.check_memory_method(name)?;
                args.done()?;
                // Keep the immediate literal visible to constant evaluation.
                // A str and a byte slice carry the same data and byte count.
                if name == "as_bytes"
                    && self.generics.is_none()
                    && let Some((data, len)) = immediate_view(&x)
                {
                    return Ok(self.slice_value(data.clone(), len.clone()));
                }
                self.as_slice_value(x)
            }
            name if ascii_method(name) => self.array_method(x, name, args, depth),
            "get"
            | "as_ref"
            | "len"
            | "is_empty"
            | "as_ptr"
            | "is_ascii"
            | "split_at"
            | "split_at_checked"
            | "starts_with"
            | "ends_with"
            | "strip_prefix"
            | "strip_suffix"
            | "eq_ignore_ascii_case" => self.array_method(x, name, args, depth),
            _ => Err(format!("unsupported Rust str method '{name}'")),
        }
    }

    /// Scan the same subview from the front, the back, or both, using
    /// Rust's byte predicate. Stripping ASCII preserves UTF-8 boundaries.
    pub(super) fn trim_ascii(&mut self, x: Expr, name: &str) -> Result<Expr> {
        let loc = x.loc;
        let ty = if memory::is_str(self.prog, x.ty) {
            x.ty
        } else {
            memory::slice_type(self.prog, UCHAR)
        };
        let (data, len) = self.array_parts(x)?;
        self.prog.strict_aliasing_off = true;
        let stmt = |kind| Stmt { loc, kind };
        let assign = |target: &Expr, value: Expr| {
            let EK::Load(place) = &target.kind else { unreachable!() };
            stmt(SK::Expr(expr(
                loc,
                target.ty,
                EK::Assign(place.clone(), Box::new(value)),
            )))
        };
        let (save_data, data) = self.save("<trim data>", data);
        let (save_len, len) = self.save("<trim length>", len);
        let mut setup = vec![stmt(SK::Expr(save_data)), stmt(SK::Expr(save_len))];
        // trim_ascii starts at the front. On an all-whitespace input
        // the empty result therefore points one byte past the last byte.
        for front in [true, false] {
            if front && name == "trim_ascii_end" || !front && name == "trim_ascii_start" {
                continue;
            }
            let nonempty = self.binary("!=", len.clone(), expr(loc, UINT, EK::Const(0)))?;
            let one = expr(loc, UINT, EK::Const(1));
            let shorter = expr(
                loc,
                UINT,
                EK::Bin(BinOp::Sub, Box::new(len.clone()), Box::new(one.clone())),
            );
            let addr = if front {
                data.clone()
            } else {
                self.offset(loc, data.clone(), shorter.clone(), 1)
            };
            let place = expr(loc, UCHAR, EK::Deref(Box::new(addr)));
            let byte = expr(loc, UCHAR, EK::Load(Box::new(place)));
            let space = self.builtin("__builtin_rust.char.is_ascii_whitespace".into(), BOOL, vec![byte]);
            // Keep the length guard and the byte test as distinct branches.
            // The body entry matches a rotated scan just before its load.
            let stop = Self::boolean(loc, EK::LogNot(Box::new(space)));
            let exit = stmt(SK::If(stop, Box::new(stmt(SK::Break)), None));
            let mut body = vec![exit, assign(&len, shorter)];
            if front {
                body.push(assign(&data, self.offset(loc, data.clone(), one, 1)));
            }
            setup.push(stmt(SK::While(nonempty, Box::new(stmt(SK::Block(body))))));
        }
        let view = self.aggregate(loc, ty, vec![(0, data), (4, len)]);
        Ok(self.control_value(setup, view))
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
        if memory::is_str(self.prog, x.ty)
            && matches!(name, "starts_with" | "ends_with" | "strip_prefix" | "strip_suffix")
            && pattern.ty == RUST_CHAR
        {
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
        let string = memory::is_str(self.prog, left.ty);
        let (a, len) = self.array_parts(left)?;
        let (b, n) = self.array_parts(right)?;
        self.prog.strict_aliasing_off = true;
        if matches!(name, "strip_prefix" | "strip_suffix") {
            // Read both views once in source order. Only the successful
            // comparison constructs a subview, so its length cannot wrap.
            // Matching an entire UTF-8 string at either end also guarantees
            // the new endpoint is a character boundary.
            let loc = a.loc;
            let (save_data, a) = self.save("<slice data>", a);
            let (save_len, len) = self.save("<slice length>", len);
            let (save_pattern, b) = self.save("<pattern data>", b);
            let (save_count, n) = self.save("<pattern length>", n);
            let prefix = name == "strip_prefix";
            let test = if prefix { "starts_with" } else { "ends_with" };
            let valid = self.builtin(
                format!("__builtin_rust.bytes.{test}"),
                BOOL,
                vec![a.clone(), len.clone(), b, n.clone()],
            );
            let data = if prefix { self.offset(loc, a, n.clone(), 1) } else { a };
            let count = expr(loc, UINT, EK::Bin(BinOp::Sub, Box::new(len), Box::new(n)));
            let view = if string {
                let ty = memory::str_type(self.prog);
                self.aggregate(loc, ty, vec![(0, data), (4, count)])
            } else {
                self.slice_value(data, count)
            };
            let value = self.optional_view(view, valid)?;
            return Ok([save_data, save_len, save_pattern, save_count]
                .into_iter()
                .rev()
                .fold(value, |last, first| block_expr::sequence(first, last)));
        }
        Ok(self.builtin(format!("__builtin_rust.bytes.{name}"), BOOL, vec![a, len, b, n]))
    }
}
