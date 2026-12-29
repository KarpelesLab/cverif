//! Resolve Rust operator traits directly, independently of the methods
//! in scope for dot syntax. Unary and binary operators consume their inputs.
//! Compound assignments borrow the destination and return unit.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Unary,
    Binary,
    Assignment,
}

pub(super) struct Operator {
    kind: Kind,
    pub token: &'static str,
    pub method: &'static str,
    pub public: &'static str,
    pub interface: &'static str,
}

// Public re-exports and rustc's defining paths are different. Keep both
// spellings explicit, so a local trait named Add cannot supply '+'.
macro_rules! operator {
    ($kind:ident, $token:literal, $method:literal, $module:literal, $name:literal) => {
        Operator {
            kind: Kind::$kind,
            token: $token,
            method: $method,
            public: concat!("ops::", $name),
            interface: concat!("core::ops::", $module, "::", $name),
        }
    };
}

const OPERATORS: &[Operator] = &[
    operator!(Unary, "-", "neg", "arith", "Neg"),
    operator!(Unary, "!", "not", "bit", "Not"),
    operator!(Binary, "+", "add", "arith", "Add"),
    operator!(Binary, "-", "sub", "arith", "Sub"),
    operator!(Binary, "*", "mul", "arith", "Mul"),
    operator!(Binary, "/", "div", "arith", "Div"),
    operator!(Binary, "%", "rem", "arith", "Rem"),
    operator!(Binary, "&", "bitand", "bit", "BitAnd"),
    operator!(Binary, "|", "bitor", "bit", "BitOr"),
    operator!(Binary, "^", "bitxor", "bit", "BitXor"),
    operator!(Binary, "<<", "shl", "bit", "Shl"),
    operator!(Binary, ">>", "shr", "bit", "Shr"),
    operator!(Assignment, "+=", "add_assign", "arith", "AddAssign"),
    operator!(Assignment, "-=", "sub_assign", "arith", "SubAssign"),
    operator!(Assignment, "*=", "mul_assign", "arith", "MulAssign"),
    operator!(Assignment, "/=", "div_assign", "arith", "DivAssign"),
    operator!(Assignment, "%=", "rem_assign", "arith", "RemAssign"),
    operator!(Assignment, "&=", "bitand_assign", "bit", "BitAndAssign"),
    operator!(Assignment, "|=", "bitor_assign", "bit", "BitOrAssign"),
    operator!(Assignment, "^=", "bitxor_assign", "bit", "BitXorAssign"),
    operator!(Assignment, "<<=", "shl_assign", "bit", "ShlAssign"),
    operator!(Assignment, ">>=", "shr_assign", "bit", "ShrAssign"),
];

pub(super) fn import(names: &Names, path: &str) -> Option<&'static Operator> {
    let item = names.standard_item(path)?;
    OPERATORS.iter().find(|op| op.public == item)
}

pub(super) fn standard(path: &str) -> Option<&'static Operator> {
    OPERATORS.iter().find(|op| op.interface == path)
}

pub(super) fn unary(token: &str) -> Option<&'static Operator> {
    OPERATORS.iter().find(|op| op.kind == Kind::Unary && op.token == token)
}

pub(super) fn binary(token: &str) -> Option<&'static Operator> {
    OPERATORS.iter().find(|op| op.kind == Kind::Binary && op.token == token)
}

pub(super) fn assignment(token: &str) -> Option<&'static Operator> {
    OPERATORS
        .iter()
        .find(|op| op.kind == Kind::Assignment && op.token == token)
}

// Called only for impls still unreadable after all aliases and records
// have been resolved. An unknown RHS can hide an additional candidate.
pub(super) fn unresolved(d: &Decl<'_>, names: &Names) -> Option<(Option<TypeId>, &'static str)> {
    let mut head = d.head;
    head.eat("unsafe");
    if !head.eat("impl") || !head.t.iter().any(|t| t.text == "for") {
        return None;
    }
    if head.peek() == "<" {
        generic::parameters(&mut head).ok()?;
    }
    let op = import(names, &methods::qualified(&mut head, names, &d.module).ok()?)?;
    let index = head.t.iter().position(|t| t.text == "for")?;
    head.t = &head.t[index + 1..];
    if head.peek() == "&" {
        return None; // A reference impl cannot compete for a by-value receiver.
    }
    Some((head.scalar_type(names, &d.module).ok(), op.method))
}

impl Names {
    pub(super) fn unresolved_operator(&self, owner: TypeId, name: &str) -> bool {
        self.unresolved_operators
            .iter()
            .any(|(ty, method)| ty.is_none_or(|t| t == owner) && *method == name)
    }
}

// The defining path omits the default type argument. Apply the same
// normalization to a source projection such as <Word as Add<Word>>.
pub(super) fn normalize(interface: String, owner: TypeId, names: &Names) -> String {
    if let Some((path, arg)) = interface.split_once('<')
        && standard(path).is_some_and(Operator::has_rhs)
        && let Some(name) = names.types.paths.get(&owner)
        && arg.strip_suffix('>') == Some(name)
    {
        return path.into();
    }
    interface
}

impl Operator {
    pub(super) fn has_rhs(&self) -> bool {
        self.kind != Kind::Unary
    }

    // For scalar T, accept the standard same-type operation and a
    // matching Output constraint. A shared Thumb representation alone
    // cannot establish Add<usize> for u32.
    pub(super) fn scalar_bound(
        &self,
        c: &mut Cursor<'_>,
        names: &Names,
        module: &str,
        parameter: &str,
        owner: TypeId,
    ) -> Result<()> {
        let integer = expr::integer(owner) || names.types.is_wide(owner);
        let supported = match self.token.trim_end_matches('=') {
            "-" if self.kind == Kind::Unary => {
                expr::float(owner) || matches!(owner, SCHAR | SHORT | INT | LLONG) || owner == names.types.wide[1]
            }
            "!" | "&" | "|" | "^" => integer || owner == BOOL,
            "<<" | ">>" => integer,
            _ => integer || expr::float(owner),
        };
        if !supported {
            return Err(format!("unsupported scalar Rust operator '{}'", self.token));
        }
        if c.peek() != "<" {
            return Ok(());
        }
        let expected = names
            .primitive_name(module, parameter)
            .ok_or("unknown Rust operator parameter")?;
        let inputs = impls::positional(c)?;
        if !inputs.is_empty()
            && (!self.has_rhs() || inputs.len() != 1 || names.primitive_name(module, &inputs[0]) != Some(expected))
        {
            return Err("unsupported scalar Rust operator input".into());
        }
        if self.kind != Kind::Assignment && c.eat("Output") {
            c.expect("=")?;
            let target = bounds::take_type(c)?;
            if associated::primitive_target(names, module, target).as_deref() != Some(expected) {
                return Err("unsupported scalar Rust operator output".into());
            }
            c.eat(",");
        }
        c.expect(">")
    }

    pub(super) fn implementations<'d, 'a>(
        &self,
        d: &Decl<'a>,
        names: &Names,
        mut head: Cursor<'a>,
        params: Option<&[generic::Param<'a>]>,
    ) -> Option<Vec<methods::Implementation<'d, 'a>>> {
        let input = if self.has_rhs() && head.eat("<") {
            let (arg, joint) = bounds::type_tokens(&mut head, true).ok()?;
            if !joint {
                head.eat(",");
                head.expect(">").ok()?;
            }
            Some((arg, joint))
        } else {
            None
        };
        head.expect("for").ok()?;
        if let Some(i) = head.t.iter().position(|t| t.text == "where") {
            let clause = Cursor::new(&head.t[i..], head.file);
            impls::parameter_bounds(clause, |name| {
                params.is_some_and(|ps| ps.iter().any(|p| p.constant.is_none() && p.name == name))
            })
            .ok()?;
        }
        let owners = impls::matching_owners(head, names, &d.module, params, true).ok()?;
        let incomplete = d.head.peek() != "impl" || d.export.unsupported.is_some() || self.members(d).is_err();
        let mut items = Vec::new();
        for (owner, bindings) in owners {
            if !names.types.is_struct(owner) {
                return None;
            }
            let scoped;
            let names = if bindings.is_empty() {
                names
            } else {
                scoped = generic::bind(names, &d.module, bindings.iter().map(|(p, a)| (p.param.name, a))).ok()?;
                &scoped
            };
            // The source may name Head<u16> without ever needing the
            // corresponding Tail<u16>. Keep that overload unresolved
            // only for this owner. Other Head<T> calls can still resolve.
            let interface = match input {
                Some((arg, joint)) => self.interface_for(names, &d.module, owner, arg, joint),
                None => Some(self.interface.to_owned()),
            };
            // Record bounds are checked by impls::bind once associated
            // types are available. Primitive operations additionally
            // require a known scalar implementation of each bound.
            let unresolved = incomplete
                || interface.is_none()
                || bindings.iter().any(|(p, a)| {
                    a.value.is_none()
                        && !names.types.is_struct(a.ty)
                        && bounds::interfaces(p.param.declaration, names, &d.module, p.param.name, a.ty).is_err()
                });
            items.push(methods::Implementation {
                owner,
                bindings,
                interface: Some(interface.unwrap_or_else(|| format!("{}<?>", self.interface))),
                declaration: None,
                trait_bindings: Vec::new(),
                unresolved,
            });
        }
        Some(items)
    }

    fn interface_for(
        &self,
        names: &Names,
        module: &str,
        owner: TypeId,
        arg: Cursor<'_>,
        joint: bool,
    ) -> Option<String> {
        if arg.t.len() == 1 && arg.peek() == "Self" {
            return Some(self.interface.into());
        }
        // In Add<Word<T>> the last angle also closes the outer trait.
        let mut split;
        let mut arg = if joint {
            split = arg.t.to_vec();
            split.last_mut()?.text = ">";
            Cursor::new(&split, arg.file)
        } else {
            arg
        };
        let spelling = arg;
        let rhs = arg.scalar_type(names, module).ok()?;
        arg.done().ok()?;
        if rhs == owner {
            return Some(self.interface.into());
        }
        let name = if names.types.is_struct(rhs) {
            names.types.require_layout(rhs).ok()?;
            names.types.paths.get(&rhs)?.clone()
        } else {
            associated::primitive_target(names, module, spelling)?
        };
        Some(format!("{}<{name}>", self.interface))
    }

    // Check the declaration once, before either infix or qualified calls
    // can reach the body. The signature parser has resolved Self::Output.
    pub(super) fn signature(
        &self,
        prog: &Program,
        names: &Names,
        owner: TypeId,
        path: &str,
        ft: &FuncType,
    ) -> Result<()> {
        let receiver = if self.kind == Kind::Assignment {
            if ft.ret != VOID {
                return Err("Rust compound assignment must return unit".into());
            }
            *prog
                .rust_refs
                .get(&owner)
                .ok_or("expected a mutable Rust operator receiver")?
        } else {
            let output = names.item_path(Some(owner), Some(path), "", "Output");
            if names.types.named.get(&output) != Some(&ft.ret) {
                return Err("unsupported Rust operator result".into());
            }
            owner
        };
        if !self.has_rhs() {
            return if ft.params == [receiver] && path == self.interface {
                Ok(())
            } else {
                Err("unsupported unary Rust operator signature".into())
            };
        }
        let rhs = if path == self.interface {
            owner
        } else {
            let arg = path
                .split_once('<')
                .and_then(|(_, arg)| arg.strip_suffix('>'))
                .ok_or("unknown Rust operator argument")?;
            primitive(arg)
                .or_else(|| names.types.named.get(arg).copied())
                .ok_or("unknown Rust operator type")?
        };
        if ft.params != [receiver, rhs] {
            return Err("unsupported Rust operator signature".into());
        }
        Ok(())
    }

    fn members(&self, d: &Decl<'_>) -> Result<()> {
        let mut body = d.body.ok_or("missing Rust operator body")?;
        let (mut output, mut method) = (false, false);
        while !body.t.is_empty() {
            let attrs = body.attributes(&d.module, &mut String::new())?;
            let (mut head, block) = body.item()?;
            if attrs.unsupported.is_some() || attrs.symbol.is_some() || attrs.naked || attrs.track_caller {
                return Err("unresolved Rust operator attribute".into());
            }
            if !output && block.is_none() && head.eat("type") {
                head.expect("Output")?;
                head.expect("=")?;
                output = true;
            } else if !method && block.is_some() && head.eat("fn") {
                head.expect(self.method)?;
                head.expect("(")?;
                if self.kind == Kind::Assignment {
                    head.expect("&")?;
                    head.expect("mut")?;
                } else {
                    head.eat("mut");
                }
                head.expect("self")?;
                if self.has_rhs() {
                    head.expect(",")?;
                } else {
                    head.eat(",");
                    head.expect(")")?;
                }
                method = true;
            } else {
                return Err("unknown Rust operator member".into());
            }
        }
        let requires_output = self.kind != Kind::Assignment;
        if output != requires_output || !method {
            return Err("incomplete Rust operator implementation".into());
        }
        Ok(())
    }
}

impl Parser<'_, '_> {
    pub(super) fn operator_call(&mut self, op: &Operator, left: Expr, right: Option<Expr>) -> Result<Expr> {
        let owner = if op.kind == Kind::Assignment {
            if !memory::is_ref(self.prog, left.ty) {
                return Err("expected Rust compound assignment reference".into());
            }
            self.prog.pointee(left.ty).unwrap()
        } else {
            left.ty
        };
        if self.names.core_shadowed || self.names.unresolved_operator(owner, op.method) {
            return Err(format!("unresolved Rust operator '{}'", op.token));
        }
        let mut chosen = None;
        for path in self.names.interfaces.get(&owner).into_iter().flatten() {
            if methods::base(path) != op.interface {
                continue;
            }
            self.names.bound_interfaces(owner, path)?;
            let method = self.names.item_path(Some(owner), Some(path), self.module, op.method);
            let (id, ft) = self.functions.get(&method).ok_or("missing Rust operator method")?;
            let f = &self.prog.funcs[*id as usize];
            if f.unsupported.is_some() || f.opaque {
                return Err("unsupported Rust operator implementation".into());
            }
            if let Some(right) = &right {
                let rhs = *ft.params.get(1).ok_or("missing Rust operator operand")?;
                if right.ty != rhs
                    && !(right.ty == expr::INFER && expr::integer(rhs))
                    && !(right.ty == expr::INFER_FLOAT && expr::float(rhs))
                {
                    continue;
                }
            }
            // Several primitive types share a TypeId on Thumb. Neither
            // item order nor the expected output can break such a tie.
            if chosen.replace((*id, ft.clone())).is_some() {
                return Err(format!("ambiguous Rust operator '{}'", op.token));
            }
        }
        let (id, ft) = chosen.ok_or_else(|| format!("missing Rust operator '{}'", op.token))?;
        self.core_paths = true;
        let loc = left.loc;
        let mut args = vec![left];
        if let Some(right) = right {
            args.push(self.resolve(right, ft.params[1])?);
        }
        Ok(self.call(loc, id, ft, args))
    }
}
