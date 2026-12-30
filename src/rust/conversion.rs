//! Standard conversions, including fallible integer and fixed-size array conversions.

use super::block_expr::sequence;
use super::expr::{cast, expr};
use super::*;

impl<'a> Parser<'_, 'a> {
    /// Both the receiver type and, optionally, the standard conversion
    /// trait can be written explicitly. Keep other traits out of this path.
    pub(super) fn qualified_array_conversion(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        c.expect("<")?;
        let owner = c.ty(self.prog, &self.names, self.module)?;
        let (method, target, input) = if c.eat("as") {
            let spelling = c.peek();
            let prelude = matches!(spelling, "TryFrom" | "TryInto")
                && c.t.get(1).is_some_and(|t| t.text == "<")
                && !self.names.is_imported(&modules::join(self.module, spelling));
            let path = methods::qualified(c, &self.names, self.module)?;
            if !prelude && !self.names.standard_trait(&path) {
                return Err("expected a standard Rust conversion trait".into());
            }
            self.core_paths |= !prelude;
            c.expect("<")?;
            let arg = c.ty(self.prog, &self.names, self.module)?;
            c.eat(",");
            if !c.eat(">>") {
                c.expect(">")?;
                c.expect(">")?;
            }
            match path.rsplit("::").next() {
                Some("TryFrom") => ("try_from", owner, Some(arg)),
                Some("TryInto") => ("try_into", arg, Some(owner)),
                _ => return Err("expected TryInto or TryFrom".into()),
            }
        } else {
            c.expect(">")?;
            ("try_from", owner, None)
        };
        c.expect("::")?;
        c.expect(method)?;
        self.try_conversion_call(c, method, target, input, depth)
    }

    pub(super) fn try_conversion_call(
        &mut self,
        c: &mut Cursor<'a>,
        method: &str,
        target: TypeId,
        input: Option<TypeId>,
        depth: usize,
    ) -> Result<Expr> {
        self.check_memory_method(method)?;
        let mut args = c.group("(")?;
        let source = self.value_at(&mut args, input, depth + 1)?;
        args.eat(",");
        args.done()?;
        let result = self.try_conversion_result(source, c, target, depth + 1)?;
        // An owned temporary can itself be indexed or borrowed.
        if memory::fixed(self.prog, result.ty).is_some() {
            return Ok(self.aggregate(result.loc, result.ty, vec![(0, result)]));
        }
        Ok(result)
    }

    pub(super) fn integer_type(&self, ty: TypeId) -> bool {
        expr::integer(ty) || self.names.types.is_wide(ty)
    }

    fn integer_cast(&mut self, value: Expr, to: TypeId) -> Result<Expr> {
        if value.ty == to {
            Ok(value)
        } else if self.names.types.is_wide(value.ty) || self.names.types.is_wide(to) {
            self.wide_cast(value, to)
        } else {
            Ok(cast(value, to))
        }
    }

    /// Check the range before casting. Each bound that can exclude a
    /// source value is itself representable in the source type. This
    /// also covers usize/isize using the target's pointer width.
    fn checked_integer(&mut self, input: Expr, target: TypeId) -> Result<(Expr, Expr)> {
        let range = |ty| {
            if self.names.types.is_wide(ty) {
                (128, ty == self.names.types.wide[1])
            } else {
                (self.prog.bits(ty), self.prog.is_signed(ty))
            }
        };
        let (from_bits, from_signed) = range(input.ty);
        let (to_bits, to_signed) = range(target);
        let mut valid = expr(input.loc, BOOL, EK::Const(1));
        if from_signed && (!to_signed || from_bits > to_bits) {
            let min = self.integer_item(input.loc, target, "MIN")?;
            let min = self.integer_cast(min, input.ty)?;
            valid = self.binary(">=", input.clone(), min)?;
        }
        if from_bits - u8::from(from_signed) > to_bits - u8::from(to_signed) {
            let max = self.integer_item(input.loc, target, "MAX")?;
            let max = self.integer_cast(max, input.ty)?;
            let upper = self.binary("<=", input.clone(), max)?;
            valid = self.binary("&&", valid, upper)?;
        }
        Ok((valid, self.integer_cast(input, target)?))
    }

    pub(super) fn inferred_try_into(
        &mut self,
        source: Expr,
        c: &mut Cursor<'a>,
        target: TypeId,
        depth: usize,
    ) -> Result<Expr> {
        self.check_memory_method("try_into")?;
        c.group("(")?.done()?;
        let result = self.try_conversion_result(source, c, target, depth)?;
        if expr::precedence(c.peek()) != 0 {
            return Err("unknown target of Rust conversion".into());
        }
        Ok(result)
    }

    /// Keep the Result private to this chain. A successful integer,
    /// array or reference need not fit the scalar Result representation.
    fn try_conversion_result(
        &mut self,
        source: Expr,
        c: &mut Cursor<'a>,
        target: TypeId,
        depth: usize,
    ) -> Result<Expr> {
        c.expect(".")?;
        let method = c.next()?;
        self.check_memory_method(method)?;
        let mut args = c.group("(")?;
        if self.integer_type(target) {
            let source = if source.ty == expr::INFER && !infer::reads_local(&source) {
                self.resolve(source, INT)?
            } else {
                source
            };
            if !self.integer_type(source.ty) {
                return Err("expected a Rust integer conversion source".into());
            }
            self.core_paths = true;
            // Snapshot the operand before evaluating even a successful
            // expect's message. An unused result still has to fit.
            let (save, input) = self.save("<conversion source>", source);
            let (valid, value) = self.checked_integer(input, target)?;
            let message = match method {
                "unwrap" => None,
                "expect" => {
                    let msg = self.parse_expr(&mut args, 1, depth + 1)?;
                    args.eat(",");
                    Some(msg)
                }
                _ => return Err("unsupported Rust integer conversion method".into()),
            };
            args.done()?;
            return Ok(sequence(save, self.require_variant(value, valid, message)?));
        }

        let propagate = method == "ok" && c.eat("?");
        let borrowed = memory::is_ref(self.prog, target);
        let array = if borrowed {
            self.prog.pointee(target).unwrap()
        } else {
            target
        };
        let (elem, n) = memory::fixed(self.prog, array).ok_or("expected fixed Rust array target")?;
        if !(self.prog.is_arith(elem) || wide::is_wide(self.prog, elem)) || !borrowed && n > memory::MAX_ELEMENTS {
            return Err("unsupported Rust array conversion".into());
        }

        let loc = source.loc;
        let (save, input) = self.save("<conversion source>", source);
        let (valid, value) = if input.ty == target {
            // The blanket identity conversion is infallible.
            (expr(loc, BOOL, EK::Const(1)), input)
        } else if memory::slice_elem(self.prog, input.ty) == Some(elem) && !memory::is_str(self.prog, input.ty) {
            let (data, len) = self.array_parts(input)?;
            let valid = self.binary("==", len, expr(loc, UINT, EK::Const(n.into())))?;
            self.prog.strict_aliasing_off = true;
            let pointer = cast(data, memory::reference(self.prog, array));
            let value = if borrowed {
                pointer
            } else {
                let place = expr(loc, array, EK::Deref(Box::new(pointer)));
                expr(loc, array, EK::Load(Box::new(place)))
            };
            (valid, value)
        } else {
            return Err("expected a slice with matching elements".into());
        };

        if matches!(method, "is_ok" | "is_err") {
            args.done()?;
            let test = if method == "is_err" {
                Self::boolean(loc, EK::LogNot(Box::new(valid)))
            } else {
                valid
            };
            return Ok(sequence(save, test));
        }

        // Only an exact length permits a copy. Snapshot the successful
        // result before any eager fallback or message can change the input.
        let (snapshot, converted) = self.save("<converted array>", value);
        let stmt = |kind| Stmt { loc, kind };
        let mut setup = vec![
            stmt(SK::Expr(save)),
            stmt(SK::If(valid.clone(), Box::new(stmt(SK::Expr(snapshot))), None)),
        ];
        let result = match method {
            "unwrap" => self.require_variant(converted, valid, None)?,
            "expect" => {
                let msg = self.parse_expr(&mut args, 1, depth + 1)?;
                args.eat(",");
                self.require_variant(converted, valid, Some(msg))?
            }
            "unwrap_or" => {
                let fallback = self.value_at(&mut args, Some(target), depth + 1)?;
                args.eat(",");
                let (save, read) = self.save("<conversion fallback>", fallback);
                setup.push(stmt(SK::Expr(save)));
                self.branch(loc, valid, converted, read)?
            }
            "ok" if propagate => {
                let success = self.wrap_option(expr(loc, VOID, EK::Const(0)), valid)?;
                sequence(self.propagate(success)?, converted)
            }
            _ => return Err("unsupported Rust array conversion method".into()),
        };
        args.done()?;
        Ok(self.control_value(setup, result))
    }
}

// The surrounding call, assignment, return type or tagged constructor
// supplies the target. The marker must disappear before lowering.
pub(super) fn defer(value: Expr) -> Expr {
    expr(value.loc, expr::INFER_INTO, EK::Cast(Box::new(value)))
}

impl Names {
    pub(super) fn conversion_trait(&self, module: &str, spelling: &str, path: &str) -> Option<&'static str> {
        let prelude = path == modules::join(module, spelling)
            && !self.prelude_shadows.contains(path)
            && !self.is_imported(path)
            && !self.types.named.contains_key(path);
        match self.standard_item(path) {
            Some("convert::From") => Some("from"),
            Some("convert::Into") => Some("into"),
            Some("convert::TryFrom") => Some("try_from"),
            Some("convert::TryInto") => Some("try_into"),
            _ if prelude && spelling == "From" => Some("from"),
            _ if prelude && spelling == "Into" => Some("into"),
            _ if prelude && spelling == "TryFrom" => Some("try_from"),
            _ if prelude && spelling == "TryInto" => Some("try_into"),
            _ => None,
        }
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn conversion_owner(&self, spelling: &str) -> Option<TypeId> {
        if self.names.is_module(self.module, spelling)
            || self
                .names
                .primitive_params
                .contains(&modules::join(self.module, spelling))
        {
            return None;
        }
        self.names
            .primitive_name(self.module, spelling)
            .and_then(primitive)
            .or_else(|| self.names.types.wide_type(spelling))
            .or_else(|| {
                let path = self.names.resolve(self.module, spelling).ok()?;
                let &owner = self.names.types.named.get(&path)?;
                let base = self.names.types.paths.get(&owner)?;
                (!self.names.method_candidates.contains(&modules::join(base, "from"))
                    && self.names.from_impls.keys().any(|&(_, t)| t == owner))
                .then_some(owner)
            })
    }

    // Leave qualified calls to unrelated local traits to ordinary dispatch.
    pub(super) fn qualified_conversion(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Option<Expr>> {
        let mut scan = *c;
        scan.expect("<")?;
        let Ok(owner) = scan.scalar_type(&self.names, self.module) else {
            return Ok(None);
        };
        if !scan.eat("as") {
            return Ok(None);
        }
        let first = scan.peek();
        let path = methods::qualified(&mut scan, &self.names, self.module)?;
        let Some(method) = self.names.conversion_trait(self.module, first, &path) else {
            return Ok(None);
        };
        scan.expect("<")?;
        let param = scan.scalar_type(&self.names, self.module)?;
        scan.eat(",");
        if !scan.eat(">>") {
            scan.expect(">")?;
            scan.expect(">")?;
        }
        scan.expect("::")?;
        scan.expect(method)?;
        *c = scan;
        let (input, output) = if matches!(method, "from" | "try_from") {
            (param, owner)
        } else {
            (owner, param)
        };
        self.trait_conversion_call(c, method, Some(input), Some(output), None, depth)
            .map(Some)
    }

    /// An inferred destination belongs to the entire expression. A
    /// further operator or method could have a different result type.
    pub(super) fn trait_conversion_call(
        &mut self,
        c: &mut Cursor<'a>,
        method: &str,
        input: Option<TypeId>,
        output: Option<TypeId>,
        want: Option<TypeId>,
        depth: usize,
    ) -> Result<Expr> {
        if matches!(method, "from" | "into") {
            return self.convert_call(c, input, output, depth);
        }
        let target = output.or(want).ok_or("unknown target of Rust conversion")?;
        let result = self.try_conversion_call(c, method, target, input, depth)?;
        if output.is_none() && expr::precedence(c.peek()) != 0 {
            return Err("unknown target of Rust conversion".into());
        }
        Ok(result)
    }

    pub(super) fn convert_call(
        &mut self,
        c: &mut Cursor<'a>,
        input: Option<TypeId>,
        output: Option<TypeId>,
        depth: usize,
    ) -> Result<Expr> {
        let mut args = c.group("(")?;
        let source = self.value_at(&mut args, input, depth + 1)?;
        args.eat(",");
        args.done()?;
        match output {
            Some(ty) => self.convert_value(source, ty),
            None => Ok(defer(source)),
        }
    }

    pub(super) fn convert_value(&mut self, value: Expr, target: TypeId) -> Result<Expr> {
        let source = value.ty;
        self.core_paths = true;
        if source == target {
            // Shared and mutable references can share a representation.
            // A local referent can give them a nontrivial conversion.
            if self.prog.pointee(source).is_some() {
                return Err("unsupported Rust pointer conversion".into());
            }
            return Ok(value);
        }
        if let Some(implementation) = self.names.from_impls.get(&(source, target)) {
            return match implementation {
                None => Err("ambiguous or unsupported Rust From implementation".into()),
                Some(Implementation::Unit) => {
                    let output = expr(value.loc, target, EK::Const(0));
                    Ok(sequence(value, output))
                }
                Some(Implementation::Function(path)) => {
                    let (id, ft) = self
                        .functions
                        .get(path)
                        .cloned()
                        .ok_or("unknown Rust From implementation")?;
                    let f = &self.prog.funcs[id as usize];
                    if ft.params != [source] || ft.ret != target || f.unsupported.is_some() || f.opaque {
                        return Err("unsupported Rust From implementation".into());
                    }
                    Ok(self.call(value.loc, id, ft, vec![value]))
                }
            };
        }
        if non_null::slice_pointer(self.prog, target).is_some() {
            return self.non_null_reference(value, Some(target));
        }
        if let Some(&elem) = self.prog.rust_non_null.get(&target) {
            return self.non_null_reference(value, Some(elem));
        }
        // Only the lossless conversions supplied by core use the numeric
        // cast IR. In particular, signed to unsigned is never implicit.
        let wide = self.names.types.is_wide(target);
        let signed = target == self.names.types.wide[1] || !wide && self.prog.is_signed(target);
        let bits = if wide { 128 } else { self.prog.bits(target) };
        let valid = if expr::integer(target) || wide {
            source == BOOL
                || source == RUST_CHAR && !signed && bits >= 32
                || expr::integer(source) && self.prog.bits(source) < bits && (signed || !self.prog.is_signed(source))
        } else {
            matches!(
                (source, target),
                (UCHAR, RUST_CHAR)
                    | (BOOL | SCHAR | UCHAR | SHORT | USHORT, FLOAT | DOUBLE)
                    | (INT | UINT | FLOAT, DOUBLE)
            )
        };
        if !valid {
            return Err("unsupported Rust From conversion".into());
        }
        if wide {
            self.wide_cast(value, target)
        } else {
            Ok(cast(value, target))
        }
    }
}

pub(super) const FROM: &str = "core::convert::From";

#[derive(Clone)]
pub(super) enum Implementation {
    // A conversion to a unit struct can discard its input. Only accept
    // the exact empty constructor body. No other effects may disappear.
    Unit,
    Function(String),
}

fn header(d: &Decl<'_>, names: &Names) -> Option<(TypeId, TypeId, String)> {
    let mut head = d.head;
    head.expect("impl").ok()?;
    let first = head.peek();
    let path = methods::qualified(&mut head, names, &d.module).ok()?;
    if names.conversion_trait(&d.module, first, &path)? != "from" {
        return None;
    }
    head.expect("<").ok()?;
    let spelling = head;
    let source = head.scalar_type(names, &d.module).ok()?;
    let spelling = Cursor::new(&spelling.t[..spelling.t.len() - head.t.len()], spelling.file);
    head.eat(",");
    head.expect(">").ok()?;
    head.expect("for").ok()?;
    let target = head.scalar_type(names, &d.module).ok()?;
    head.done().ok()?;
    names.types.paths.get(&target)?;
    let input =
        associated::primitive_target(names, &d.module, spelling).or_else(|| names.types.paths.get(&source).cloned())?;
    Some((source, target, format!("{FROM}<{input}>")))
}

fn unit_constructor(d: &Decl<'_>, names: &Names, source: TypeId, target: TypeId) -> Result<()> {
    let mut h = d.head;
    h.expect("fn")?;
    h.expect("from")?;
    let mut params = h.group("(")?;
    params.binding_name()?;
    params.expect(":")?;
    if params.scalar_type(names, &d.module)? != source {
        return Err("wrong Rust From argument".into());
    }
    params.eat(",");
    params.done()?;
    h.expect("->")?;
    if !h.eat("Self") && h.scalar_type(names, &d.module)? != target {
        return Err("wrong Rust From output".into());
    }
    h.done()?;
    let mut body = d.body.ok_or("missing Rust From body")?;
    if !body.eat("Self") && methods::qualified(&mut body, names, &d.module)? != names.types.paths[&target] {
        return Err("expected Rust unit constructor".into());
    }
    body.done()
}

pub(super) fn collect<'a>(prog: &Program, krate: &mut Crate<'a>) -> Result<()> {
    let names = &mut krate.names;
    let mut functions = vec![];
    for d in &krate.decls {
        let Some((source, target, interface)) = header(d, names) else {
            continue;
        };
        // usize/u32 and isize/i32 share IR types. If two implementations
        // differ only in that spelling, never choose one by item order.
        if names.from_impls.insert((source, target), None).is_some()
            || d.export.unsupported.is_some()
            || methods::declared_members(d).is_err()
            || drops::needs_drop(prog, names, source)
            || drops::needs_drop(prog, names, target)
        {
            continue;
        }
        let mut items = methods::members(d, target, Some(&interface), &mut krate.name)?;
        if items.len() != 1 || items[0].0 != "from" {
            continue;
        }
        let (_, method) = items.pop().unwrap();
        if method.export.unsupported.is_some() || method.body.is_none() {
            continue;
        }
        let implementation = if tagged::unit(prog, target) {
            if unit_constructor(&method, names, source, target).is_err() {
                continue;
            }
            Implementation::Unit
        } else {
            let path = names.item_path(Some(target), Some(&interface), &d.module, "from");
            functions.push(method);
            Implementation::Function(path)
        };
        names.from_impls.insert((source, target), Some(implementation));
    }
    krate.decls.extend(functions);
    Ok(())
}
