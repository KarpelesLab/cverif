//! Rust binary operators take both operands by value. Resolve the language
//! trait directly, independently of the methods in scope for dot syntax.
use super::*;

pub(super) struct Operator {
    pub token: &'static str,
    pub method: &'static str,
    public: &'static str,
    pub interface: &'static str,
}

// Public re-exports and rustc's defining paths are different. Keep both
// spellings explicit, so a local trait named Add cannot supply '+'.
macro_rules! binary {
    ($token:literal, $method:literal, $module:literal, $name:literal) => {
        Operator {
            token: $token,
            method: $method,
            public: concat!("ops::", $name),
            interface: concat!("core::ops::", $module, "::", $name),
        }
    };
}

const BINARY: &[Operator] = &[
    binary!("+", "add", "arith", "Add"),
    binary!("-", "sub", "arith", "Sub"),
    binary!("*", "mul", "arith", "Mul"),
    binary!("/", "div", "arith", "Div"),
    binary!("%", "rem", "arith", "Rem"),
    binary!("&", "bitand", "bit", "BitAnd"),
    binary!("|", "bitor", "bit", "BitOr"),
    binary!("^", "bitxor", "bit", "BitXor"),
    binary!("<<", "shl", "bit", "Shl"),
    binary!(">>", "shr", "bit", "Shr"),
];

pub(super) fn import(names: &Names, path: &str) -> Option<&'static Operator> {
    let item = names.standard_item(path)?;
    BINARY.iter().find(|op| op.public == item)
}

pub(super) fn standard(path: &str) -> Option<&'static Operator> {
    BINARY.iter().find(|op| op.interface == path)
}

pub(super) fn binary(token: &str) -> Option<&'static Operator> {
    BINARY.iter().find(|op| op.token == token)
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
        && standard(path).is_some()
        && let Some(name) = names.types.paths.get(&owner)
        && arg.strip_suffix('>') == Some(name)
    {
        return path.into();
    }
    interface
}

impl Operator {
    pub(super) fn implementation<'d, 'a>(
        &self,
        d: &Decl<'a>,
        names: &Names,
        mut head: Cursor<'a>,
    ) -> Option<methods::Implementation<'d, 'a>> {
        let args = if head.peek() == "<" {
            impls::arguments(&mut head, false).ok()?
        } else {
            Vec::new()
        };
        head.expect("for").ok()?;
        let owner = head.scalar_type(names, &d.module).ok()?;
        if !names.types.is_struct(owner) || names.types.paths.get(&owner)?.contains('<') {
            return None;
        }
        let mut interface = self.interface.to_owned();
        match args.as_slice() {
            [] => (),
            [arg] if arg == "Self" => (),
            [arg] => {
                let rhs = impls::concrete(names, &d.module, arg, false)?;
                // rustc omits the default RHS in the mangled name even
                // when the implementation spelled it explicitly.
                if rhs.ty != owner {
                    interface = impls::path(&interface, &[rhs]);
                }
            }
            _ => return None,
        }
        Some(methods::Implementation {
            owner,
            bindings: Vec::new(),
            interface: Some(interface),
            declaration: None,
            trait_bindings: Vec::new(),
            unresolved: d.head.peek() != "impl"
                || head.done().is_err()
                || d.export.unsupported.is_some()
                || self.members(d).is_err(),
        })
    }

    // Check the declaration once, before either infix or qualified calls
    // can reach the body. The signature parser has resolved Self::Output.
    pub(super) fn signature(&self, names: &Names, owner: TypeId, path: &str, ft: &FuncType) -> Result<()> {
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
        let output = names.item_path(Some(owner), Some(path), "", "Output");
        if ft.params != [owner, rhs] || names.types.named.get(&output) != Some(&ft.ret) {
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
                head.eat("mut");
                head.expect("self")?;
                head.expect(",")?;
                method = true;
            } else {
                return Err("unknown Rust operator member".into());
            }
        }
        if !output || !method {
            return Err("incomplete Rust operator implementation".into());
        }
        Ok(())
    }
}

impl Parser<'_, '_> {
    pub(super) fn operator_call(&mut self, op: &Operator, left: Expr, right: Expr) -> Result<Expr> {
        let owner = left.ty;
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
            let rhs = *ft.params.get(1).ok_or("missing Rust operator operand")?;
            if right.ty != rhs
                && !(right.ty == expr::INFER && expr::integer(rhs))
                && !(right.ty == expr::INFER_FLOAT && expr::float(rhs))
            {
                continue;
            }
            // Several primitive types share a TypeId on Thumb. Neither
            // item order nor the expected output can break such a tie.
            if chosen.replace((*id, ft.clone())).is_some() {
                return Err(format!("ambiguous Rust operator '{}'", op.token));
            }
        }
        let (id, ft) = chosen.ok_or_else(|| format!("missing Rust operator '{}'", op.token))?;
        self.core_paths = true;
        let right = self.resolve(right, ft.params[1])?;
        Ok(self.call(left.loc, id, ft, vec![left, right]))
    }
}
