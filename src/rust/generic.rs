//! Instantiate source-level free functions at their call sites. The
//! generic body stays in its declaring module. A specialization gets its
//! own type/constant bindings and is queued once, before body lowering.
//! No instantiation or parameter value is inferred from the object file.

use super::*;

#[derive(Default)]
pub(super) struct Templates<'a> {
    by_path: HashMap<String, Template<'a>>,
    // Rust usize/u32 and isize/i32 have equal layouts on this target.
    // Keep a direct parameter's declared spelling for symbol matching.
    spellings: HashMap<u32, Vec<String>>,
}

struct Template<'a> {
    original: Cursor<'a>,
    signature: Cursor<'a>,
    body: Cursor<'a>,
    module: String,
    loc: Loc,
    abi: Abi,
    params: Vec<Param<'a>>,
}

#[derive(Clone, Copy)]
pub(super) struct Param<'a> {
    pub name: &'a str,
    pub constant: Option<&'a str>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Argument {
    pub text: String,
    pub ty: TypeId,
    pub value: Option<u64>,
}

struct Instance {
    path: String,
    id: u32,
    args: Vec<Argument>,
}

#[derive(Default)]
pub(super) struct Instances {
    known: HashMap<String, u32>,
    pending: Vec<Instance>,
}

pub(super) struct Calls<'p, 'a> {
    pub templates: &'p Templates<'a>,
    pub instances: &'p mut Instances,
    pub names: &'p Names,
    pub krate: &'p str,
    pub caller: u32,
}

pub(super) fn parameters<'a>(head: &mut Cursor<'a>) -> Result<Vec<Param<'a>>> {
    head.expect("<")?;
    let mut params = Vec::new();
    while !head.eat(">") {
        if head.peek().starts_with('\'') {
            head.next()?;
        } else {
            let constant = head.eat("const");
            let name = head.ident()?;
            if primitive_name(name) || params.iter().any(|p: &Param| p.name == name) {
                return Err("ambiguous generic Rust parameter".into());
            }
            let constant = if constant {
                head.expect(":")?;
                let ty = head.ident()?;
                primitive(ty).ok_or("unsupported const parameter type")?;
                Some(ty)
            } else {
                None
            };
            params.push(Param { name, constant });
        }
        // Skip the bounds, respecting commas inside associated-type
        // equalities and the joint closing token in Add<Output=T>>.
        let mut nested = 0usize;
        loop {
            match head.peek() {
                "," if nested == 0 => {
                    head.next()?;
                    break;
                }
                ">" if nested == 0 => {
                    head.next()?;
                    return Ok(params);
                }
                ">>" if nested == 1 => {
                    head.next()?;
                    return Ok(params);
                }
                ">" => nested -= 1,
                ">>" => nested = nested.checked_sub(2).ok_or("unbalanced Rust generic bounds")?,
                "<" => nested += 1,
                "(" | "[" => {
                    head.group(head.peek())?;
                    continue;
                }
                "=" if nested == 0 => return Err("generic parameter default".into()),
                _ => {}
            }
            head.next()?;
        }
    }
    Ok(params)
}

/// Lifetimes have no runtime argument or separate linker identity. A
/// function generic over lifetimes alone can be checked as an ordinary
/// function even when this crate contains no direct call to it.
pub(super) fn erase_lifetimes(head: &mut Cursor<'_>) {
    let mut scan = *head;
    if scan.peek() != "<"
        || !scan.t.get(1).is_some_and(|t| t.text.starts_with('\''))
        || !parameters(&mut scan).is_ok_and(|params| params.is_empty())
    {
        return;
    }
    if let Some(i) = scan.t.iter().position(|t| t.text == "where") {
        if !scan.t[i + 1..]
            .iter()
            .all(|t| t.text.starts_with('\'') || matches!(t.text, ":" | "," | "+"))
        {
            return;
        }
        scan.t = &scan.t[..i];
    }
    *head = scan;
}

impl<'a> Templates<'a> {
    pub fn register(
        &mut self,
        module: &str,
        name: &str,
        mut head: Cursor<'a>,
        body: Cursor<'a>,
        loc: Loc,
        abi: Abi,
    ) -> Result<()> {
        let original = head;
        let Ok(params) = parameters(&mut head) else {
            return Ok(());
        };
        if let Some(i) = head.t.iter().position(|t| t.text == "where") {
            head.t = &head.t[..i];
        }
        let path = modules::join(module, name);
        let def = Template {
            original,
            signature: head,
            body,
            module: module.to_owned(),
            loc,
            abi,
            params,
        };
        if self.by_path.insert(path, def).is_some() {
            return Err(format!("ambiguous generic Rust function '{name}'"));
        }
        Ok(())
    }

    pub fn contains(&self, path: &str) -> bool {
        self.by_path.contains_key(path)
    }

    pub fn record_parameters(&mut self, id: u32, mut head: Cursor<'a>) {
        let Ok(mut args) = head.group("(") else { return };
        let mut spellings = Vec::new();
        while !args.t.is_empty() {
            // Only a type after the colon carries this information. A
            // parameter name is allowed to coincide with a primitive.
            let mut ty = String::new();
            while !matches!(args.peek(), "," | "" | ":") {
                if args.next().is_err() {
                    return;
                }
            }
            if args.eat(":") {
                if args.eat("&") {
                    if args.peek().starts_with('\'') && args.next().is_err() {
                        return;
                    }
                    args.eat("mut");
                }
                args.eat("[");
                if let Ok(first) = args.ident() {
                    ty.push_str(first);
                    while args.eat("::") {
                        let Ok(segment) = args.ident() else { return };
                        ty.push_str("::");
                        ty.push_str(segment);
                    }
                }
                while !matches!(args.peek(), "," | "") {
                    if args.next().is_err() {
                        return;
                    }
                }
            }
            spellings.push(ty);
            args.eat(",");
        }
        self.spellings.insert(id, spellings);
    }

    pub fn next(
        &mut self,
        instances: &mut Instances,
        root: &Names,
    ) -> Result<Option<(String, u32, Cursor<'a>, Names)>> {
        let Some(instance) = instances.pending.pop() else {
            return Ok(None);
        };
        let def = &self.by_path[&instance.path];
        let names = def.bind(root, &instance.args)?;
        let result = (def.module.clone(), instance.id, def.body, names);
        self.record_parameters(instance.id, def.signature);
        Ok(Some(result))
    }
}

impl Template<'_> {
    fn bind(&self, root: &Names, args: &[Argument]) -> Result<Names> {
        let bindings = self.params.iter().zip(args).map(|(param, arg)| (param.name, arg));
        let mut names = bind(root, &self.module, bindings)?;
        names.current_impl = None;
        // Primitive scalars have no inherent len or is_empty to select
        // instead of a trait method. Slice and array receivers still pass
        // the ordinary checks for competing traits in array_method.
        let has_calls = self
            .body
            .t
            .windows(3)
            .any(|t| t[0].text == "." && t[2].text == "(" && !matches!(t[1].text, "len" | "is_empty"));
        for (param, arg) in self.params.iter().zip(args) {
            if param.constant.is_some() {
                continue;
            }
            if root.types.is_struct(arg.ty) {
                let traits = bounds::interfaces(self.original, &names, &self.module, param.name, arg.ty)?;
                names.associated.bounds.insert(param.name.into(), traits);
            } else if has_calls {
                // A trait on a generic parameter may shadow an inherent
                // primitive operation with the same spelling.
                return Err("method call in primitive Rust specialization".into());
            }
        }
        Ok(names)
    }
}

pub(super) fn bind<'a>(
    root: &Names,
    module: &str,
    bindings: impl Iterator<Item = (&'a str, &'a Argument)>,
) -> Result<Names> {
    let mut names = root.clone();
    for (param, arg) in bindings {
        let path = modules::join(module, param);
        if names.is_imported(&path) || names.const_names.contains(&path) || names.types.named.contains_key(&path) {
            return Err(format!("ambiguous Rust generic binding '{param}'"));
        }
        if let Some(n) = arg.value {
            names.const_names.insert(path.clone());
            names.constants.insert(
                path,
                constant::Value {
                    ty: arg.ty,
                    bits: n,
                    core_paths: false,
                },
            );
        } else {
            if !names.types.is_struct(arg.ty) {
                names.primitive_params.insert(path.clone());
                names.primitive_names.insert(path.clone(), arg.text.clone());
            }
            names.types.named.insert(path, arg.ty);
        }
    }
    Ok(names)
}

fn argument(names: &Names, ty: TypeId, spelling: &str) -> Result<Argument> {
    // These two primitives use distinct record types installed per
    // program, unlike the fixed IDs handled by inferred_type.
    if names.types.is_wide(ty) {
        return Ok(Argument {
            text: if names.types.wide_type("i128") == Some(ty) {
                "i128"
            } else {
                "u128"
            }
            .into(),
            ty,
            value: None,
        });
    }
    if names.types.is_struct(ty)
        && let Some(path) = names.types.paths.get(&ty)
    {
        return Ok(Argument {
            text: path.clone(),
            ty,
            value: None,
        });
    }
    inferred_type(ty, spelling)
}

pub(super) fn inferred_type(ty: TypeId, spelling: &str) -> Result<Argument> {
    let text = if primitive(spelling) == Some(ty) {
        spelling
    } else {
        match ty {
            BOOL => "bool",
            RUST_CHAR => "char",
            UCHAR => "u8",
            SCHAR => "i8",
            USHORT => "u16",
            SHORT => "i16",
            // An unknown spelling is deliberately distinct from every
            // linker symbol even though the IR can evaluate this instance.
            UINT => "u32|usize",
            INT => "i32|isize",
            ULLONG => "u64",
            LLONG => "i64",
            FLOAT => "f32",
            DOUBLE => "f64",
            _ => return Err("non-primitive Rust generic type".into()),
        }
    };
    Ok(Argument {
        text: text.into(),
        ty,
        value: None,
    })
}

pub(super) fn constant_arg(ty: &str, n: u64) -> Result<Argument> {
    let text = match (ty, n) {
        ("bool", 0) => "false".into(),
        ("bool", 1) => "true".into(),
        ("bool", _) => return Err("invalid bool const argument".into()),
        _ if ty.starts_with('i') => format!("{}{ty}", n as i64),
        _ => format!("{n}{ty}"),
    };
    Ok(Argument {
        text,
        ty: primitive(ty).ok_or("unsupported const parameter type")?,
        value: Some(n),
    })
}

impl Template<'_> {
    /// Unify direct scalar, borrowed record, slice and array arguments. The typed
    /// signature is checked again after substitution. In particular, an
    /// untyped literal never determines a type on its own.
    fn infer(
        &self,
        prog: &Program,
        names: &Names,
        values: &[(Expr, String)],
        args: &mut [Option<Argument>],
    ) -> Result<()> {
        let mut sig = self.signature;
        let mut params = sig.group("(")?;
        for (value, spelling) in values {
            params.eat("mut");
            params.ident()?;
            params.expect(":")?;
            let mut ty = value.ty;
            let mut slice = None;
            if params.eat("&") {
                if params.peek().starts_with('\'') {
                    params.next()?;
                }
                params.eat("mut");
                if params.peek() == "[" && !memory::is_str(prog, ty) {
                    slice = memory::slice_elem(prog, ty);
                }
                if memory::is_ref(prog, ty) {
                    ty = prog.pointee(ty).ok_or("expected borrowed generic argument")?;
                } else if slice.is_none() {
                    return Err("expected borrowed generic argument".into());
                }
            }
            let name = if params.peek() == "[" {
                let mut arr = params.group("[")?;
                let name = arr.ident()?;
                if let Some(elem) = slice {
                    // A fat pointer supplies the element type only. Its
                    // length is a runtime value, never a const argument.
                    ty = elem;
                } else {
                    let (elem, n) = memory::fixed(prog, ty).ok_or("cannot infer generic array length")?;
                    ty = elem;
                    if arr.eat(";") {
                        let len = arr.next()?;
                        if let Some(i) = self
                            .params
                            .iter()
                            .position(|p| p.name == len && p.constant == Some("usize"))
                        {
                            args[i].get_or_insert(constant_arg("usize", u64::from(n))?);
                        }
                    }
                }
                arr.done()?;
                name
            } else {
                params.ident()?
            };
            if let Some(i) = self.params.iter().position(|p| p.name == name && p.constant.is_none())
                && args[i].is_none()
                && (ty as usize) < prog.types.len()
            {
                args[i] = Some(argument(names, ty, spelling)?);
            }
            if !params.eat(",") {
                params.done()?;
            }
        }
        params.done()
    }
}

impl Calls<'_, '_> {
    pub(super) fn receiver(&self, value: &Expr) -> Option<&str> {
        let EK::Load(lv) = &value.kind else { return None };
        let EK::Local(id) = lv.kind else { return None };
        self.templates
            .spellings
            .get(&self.caller)?
            .get(id as usize)
            .map(String::as_str)
    }

    fn specialize(&mut self, prog: &mut Program, path: &str, args: Vec<Argument>) -> Result<u32> {
        let display = args.iter().map(|a| a.text.as_str()).collect::<Vec<_>>().join(",");
        let name = format!("{}::{path}::<{display}>", self.krate);
        if let Some(&id) = self.instances.known.get(&name) {
            return Ok(id);
        }
        if self.instances.known.len() >= 4096 {
            return Err("Rust generic instantiation limit".into());
        }
        let def = &self.templates.by_path[path];
        let names = def.bind(self.names, &args)?;
        let mut head = def.signature;
        let mut f = declaration(Arc::from(name.as_str()), def.loc);
        let borrows = signature(prog, &mut f, &mut head, def.abi == Abi::C, &names, &def.module)?;
        head.done()?;
        f.body = Some(Body::default());
        let id = prog.funcs.len() as u32;
        prog.funcs.push(f);
        register_function(prog, id, def.abi, true, false, borrows);
        self.instances.known.insert(name, id);
        self.instances.pending.push(Instance {
            path: path.to_owned(),
            id,
            args,
        });
        Ok(id)
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn generic_call(&mut self, loc: Loc, path: &str, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        let calls = self.generics.as_ref().ok_or("generic call in a const expression")?;
        let def = &calls.templates.by_path[path];
        let mut args = vec![None; def.params.len()];
        if c.eat("<") {
            let mut i = 0;
            while !c.eat(">") {
                let param = def.params.get(i).ok_or("too many Rust generic arguments")?;
                if !c.eat("_") {
                    args[i] = Some(if let Some(ty) = param.constant {
                        let before = c.t;
                        if c.peek() == "{" {
                            c.group("{")?;
                        } else {
                            c.eat("-");
                            c.next()?;
                        }
                        let mut value = Cursor::new(&before[..before.len() - c.t.len()], c.file);
                        let id = primitive(ty).ok_or("unsupported const parameter type")?;
                        let n = constant::evaluate(self.prog, &self.names, self.module, id, &mut value)?;
                        value.done()?;
                        self.core_paths |= n.core_paths;
                        constant_arg(ty, n.bits)?
                    } else {
                        let before = c.t;
                        let ty = c.scalar_type(&self.names, self.module)?;
                        let target = Cursor::new(&before[..before.len() - c.t.len()], c.file);
                        let spelling = associated::primitive_target(&self.names, self.module, target);
                        argument(&self.names, ty, spelling.as_deref().unwrap_or(""))?
                    });
                }
                i += 1;
                if !c.eat(",") {
                    c.expect(">")?;
                    break;
                }
            }
        }
        let decl = calls.templates.spellings.get(&calls.caller);
        let mut src = c.group("(")?;
        let mut values = Vec::new();
        while !src.t.is_empty() {
            let value = self.parse_expr(&mut src, 1, depth + 1)?;
            let spelling = if let EK::Load(lv) = &value.kind
                && let EK::Local(id) = lv.kind
            {
                decl.and_then(|names| names.get(id as usize))
                    .map(String::as_str)
                    .unwrap_or("")
            } else {
                ""
            };
            let spelling = self.names.primitive_name(self.module, spelling).unwrap_or("");
            values.push((value, spelling.to_owned()));
            if !src.eat(",") {
                src.done()?;
            }
        }
        if args.iter().any(Option::is_none) {
            def.infer(self.prog, &self.names, &values, &mut args)?;
        }
        let args = args
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or("unresolved Rust generic arguments")?;
        let id = self.generics.as_mut().unwrap().specialize(self.prog, path, args)?;
        let ft = self.prog.funcs[id as usize].ty.clone();
        if ft.params.len() != values.len() {
            return Err("generic argument count mismatch".into());
        }
        let mut resolved = Vec::new();
        for ((value, _), ty) in values.into_iter().zip(&ft.params) {
            resolved.push(self.resolve(value, *ty)?);
        }
        Ok(self.call(loc, id, ft, resolved))
    }
}
