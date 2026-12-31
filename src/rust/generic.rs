//! Instantiate source-level free functions at their call sites. The
//! generic body stays in its declaring module. A specialization gets its
//! own type/constant bindings and is queued once, before body lowering.
//! No instantiation or parameter value is inferred from the object file.

use super::*;

#[derive(Default)]
pub(super) struct Templates<'a> {
    by_path: HashMap<String, Template<'a>>,
    signatures: HashMap<u32, Signature<'a>>,
}

// Rust usize/u32 and isize/i32 have equal layouts on this target.
// Retain the source types to distinguish them during specialization.
struct Signature<'a> {
    free_path: Option<String>,
    params: Vec<Cursor<'a>>,
    result: Option<Cursor<'a>>,
    // `&self` (false) or `&mut self` (true), which has no type written.
    receiver: Option<bool>,
}

pub(super) struct Template<'a> {
    original: Cursor<'a>,
    pub signature: Cursor<'a>,
    pub body: Cursor<'a>,
    pub module: String,
    pub loc: Loc,
    abi: Abi,
    private_name: Option<&'a str>,
    params: Vec<Param<'a>>,
}

#[derive(Clone, Copy)]
pub(super) struct Param<'a> {
    pub declaration: Cursor<'a>,
    pub name: &'a str,
    pub constant: Option<&'a str>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Argument {
    pub text: String,
    pub ty: TypeId,
    pub value: Option<u64>,
}

/// A compiled Cargo dependency supplies expanded source, never a
/// guessed signature from a call site or a name in the binary.
pub(super) type Saved = HashMap<String, Definition>;

pub(super) struct Definition {
    source: lex::Saved,
    split: usize,
    loc: Loc,
    module: String,
    abi: Abi,
    pub array_traits: bool,
    pub imports_alone: bool,
}

impl Definition {
    pub fn tokens(&self) -> Vec<Token<'_>> {
        self.source.tokens()
    }

    pub fn read<'a>(&self, tokens: &'a [Token<'a>]) -> Result<Template<'a>> {
        let (sig, body) = tokens.split_at(self.split);
        Template::parse(
            &self.module,
            Cursor::new(sig, self.loc.file),
            Cursor::new(body, self.loc.file),
            self.loc,
            self.abi,
        )
    }
}

pub(super) struct Instance {
    pub library: Option<Arc<modules::Library>>,
    pub path: String,
    pub id: u32,
    pub args: Vec<Argument>,
}

#[derive(PartialEq, Eq, Hash)]
struct InstanceKey {
    // lib.rs and main.rs can give a shared module file different
    // imports and constants, even when their crate names agree.
    root_file: u16,
    path: String,
    // Different callers can define different types with the same path.
    // Conversely, usize and u32 have the same IR type on Thumb. Keep
    // both identity and spelling along with each constant's value.
    args: Vec<Argument>,
}

#[derive(Default)]
pub(crate) struct Instances {
    pub(super) constructors: std::collections::BTreeMap<String, (Loc, Vec<Local>)>,
    known: HashMap<InstanceKey, u32>,
    pub(super) pending: Vec<Instance>,
    // Source caller -> (specialized function, defining crate root).
    calls: HashMap<u32, Vec<(u32, u16)>>,
}

impl Instances {
    /// A shared generic body is lowered only once. Follow its calls from
    /// each crate that actually requested it, including nested instances
    /// requested earlier by a different crate.
    pub(super) fn instantiators(&self, prog: &mut Program, root: u16, krate: &str, mut callers: Vec<u32>) {
        let krate: Arc<str> = prog.rust_instances.get(krate).map_or(krate, String::as_str).into();
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = callers.pop() {
            let Some(calls) = self.calls.get(&id) else { continue };
            if !seen.insert(id) || prog.funcs[id as usize].unsupported.is_some() {
                continue;
            }
            for &(callee, defining) in calls {
                if defining != root {
                    let name = prog.funcs[callee as usize].name.clone();
                    prog.rust_instantiators.entry(name).or_default().insert(krate.clone());
                }
                callers.push(callee);
            }
        }
    }
}

pub(super) struct Calls<'p, 'a> {
    pub templates: &'p Templates<'a>,
    pub library: Option<&'p Arc<modules::Library>>,
    pub instances: &'p mut Instances,
    pub names: &'p Names,
    pub krate: &'p str,
    pub root_file: u16,
    pub caller: u32,
    // Local IDs are stable across shadowing. Remember which declared
    // parameter a simple copy or borrow came from, even if several
    // parameters have the same concrete type.
    pub receivers: HashMap<u32, String>,
    pub slices: HashMap<u32, Spelling<'a>>,
}

/// A literal, range borrow or standard AsRef conversion produces a view with
/// no written result signature. Its element spelling still matters
/// because usize and u32 can have the same IR type.
#[derive(Clone)]
pub(super) enum Spelling<'a> {
    Written(Cursor<'a>),
    View { mutable: bool, element: String },
}

pub(super) fn parameters<'a>(head: &mut Cursor<'a>) -> Result<Vec<Param<'a>>> {
    let declaration = *head;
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
            params.push(Param {
                declaration,
                name,
                constant,
            });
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

impl<'a> Template<'a> {
    pub fn parse(module: &str, mut head: Cursor<'a>, body: Cursor<'a>, loc: Loc, abi: Abi) -> Result<Self> {
        let original = head;
        let params = parameters(&mut head)?;
        if let Some(i) = head.t.iter().position(|t| t.text == "where") {
            head.t = &head.t[..i];
        }
        Ok(Self {
            original,
            signature: head,
            body,
            module: module.to_owned(),
            loc,
            abi,
            private_name: None,
            params,
        })
    }
}

impl<'a> Templates<'a> {
    pub fn register(&mut self, name: &'a str, mut def: Template<'a>, private: bool) -> Result<()> {
        let path = modules::join(&def.module, name);
        def.private_name = (private && def.abi == Abi::Native).then_some(name);
        if self.by_path.insert(path, def).is_some() {
            return Err(format!("ambiguous generic Rust function '{name}'"));
        }
        Ok(())
    }

    // Bodies of generic functions need not have been instantiated. The
    // lowered call graph alone cannot exclude an escape or a second caller
    // in one of them. Require just the declaration and one reference in
    // the entire expanded crate. A use alias is not a direct reference.
    pub fn check_private_references(&mut self, files: &[Vec<Token<'_>>]) {
        let mut counts: HashMap<&str, usize> = self
            .by_path
            .values()
            .filter_map(|def| Some((def.private_name?, 0)))
            .collect();
        if counts.is_empty() {
            return;
        }
        for file in files {
            for (i, token) in file.iter().enumerate() {
                let name = token.text.trim_start_matches("r#");
                let Some(count) = counts.get_mut(name) else { continue };
                let next = file.get(i + 1).map(|t| t.text);
                if (i > 0 && file[i - 1].text == "fn")
                    || next == Some("(")
                    || next == Some("::") && file.get(i + 2).is_some_and(|t| t.text == "<")
                {
                    *count += 1;
                } else {
                    counts.remove(name);
                }
            }
        }
        for def in self.by_path.values_mut() {
            def.private_name = def.private_name.filter(|name| counts.get(name) == Some(&2));
        }
    }

    pub fn contains(&self, path: &str) -> bool {
        self.by_path.contains_key(path)
    }

    fn parameter(&self, id: u32, slot: u32) -> Option<Cursor<'a>> {
        self.signatures.get(&id)?.params.get(slot as usize).copied()
    }

    /// How a parameter of a function is written to be a reference: `&mut`
    /// (true) or `&` (false). `None` where its type does not start with
    /// the `&`, as with an alias or a type parameter, whatever it is.
    pub(super) fn declared_borrow(&self, id: u32, slot: u32) -> Option<bool> {
        let signature = self.signatures.get(&id)?;
        let mut ty = *signature.params.get(slot as usize)?;
        if ty.t.is_empty() {
            return signature.receiver.filter(|_| slot == 0);
        }
        (ty.peek() == "&").then(|| borrow(&mut ty).ok()).flatten()
    }

    pub fn record_signature(&mut self, id: u32, mut head: Cursor<'a>, free_path: Option<String>) {
        let Ok(mut args) = head.group("(") else { return };
        let result = head.eat("->").then_some(head);
        let mut params = Vec::new();
        let mut receiver = None;
        while !args.t.is_empty() {
            let Ok(mut param) = bounds::take_type(&mut args) else {
                return;
            };
            if params.is_empty() && param.peek() == "&" && !param.t.iter().any(|t| t.text == ":") {
                let mut written = param;
                receiver = borrow(&mut written).ok().filter(|_| written.t.len() == 1);
            }
            // A receiver without a colon still occupies a local slot.
            param.t = param.t.splitn(2, |t| t.text == ":").nth(1).unwrap_or_default();
            params.push(param);
            if !args.eat(",") && !args.t.is_empty() {
                return;
            }
        }
        self.signatures.insert(
            id,
            Signature {
                free_path,
                params,
                result,
                receiver,
            },
        );
    }

    pub fn save(&self, scope: impl Fn(&str) -> (bool, bool)) -> Saved {
        self.by_path
            .iter()
            .map(|(path, t)| {
                let (array_traits, imports_alone) = scope(&t.module);
                (
                    path.clone(),
                    Definition {
                        source: lex::Saved::new(t.original.t.iter().chain(t.body.t)),
                        split: t.original.t.len(),
                        loc: t.loc,
                        module: t.module.clone(),
                        abi: t.abi,
                        array_traits,
                        imports_alone,
                    },
                )
            })
            .collect()
    }

    pub fn local(&mut self, instance: &Instance, root: &Names) -> Result<(String, Cursor<'a>, Names)> {
        let def = &self.by_path[&instance.path];
        let names = def.bind(root, &instance.args)?;
        let result = (def.module.clone(), def.body, names);
        self.record_signature(instance.id, def.signature, None);
        Ok(result)
    }
}

pub(super) enum Target {
    Local,
    Library(Arc<modules::Library>, String),
}

enum ScalarMethod {
    Comparison(&'static str),
    Ordering,
    OptionOrdering,
}

fn scalar_method(name: &str) -> Option<ScalarMethod> {
    Some(match name {
        "min" | "max" | "clamp" => ScalarMethod::Comparison(derive::ORD),
        "is_lt" | "is_le" | "is_eq" | "is_ne" | "is_gt" | "is_ge" | "reverse" | "then" | "then_with" => {
            ScalarMethod::Ordering
        }
        "is_some" | "is_none" | "unwrap_or" => ScalarMethod::OptionOrdering,
        _ => ScalarMethod::Comparison(cmp::comparison_trait(name)?),
    })
}

impl Template<'_> {
    pub fn bind_const(&self, root: &Names, args: &[Argument]) -> Result<Names> {
        if self.params.iter().any(|p| root.block.constants.contains_key(p.name)) {
            return Err("ambiguous generic parameter in a Rust block".into());
        }
        let names = self.bind(root, args)?;
        for (param, arg) in self.params.iter().zip(args) {
            if param.constant.is_none() {
                bounds::interfaces(self.original, &names, &self.module, param.name, arg.ty)?;
            }
        }
        Ok(names)
    }

    pub fn bind(&self, root: &Names, args: &[Argument]) -> Result<Names> {
        let bindings = self.params.iter().zip(args).map(|(param, arg)| (param.name, arg));
        let mut names = bind(root, &self.module, bindings)?;
        names.current_impl = None;
        // Primitive scalars have no inherent len or is_empty to select
        // instead of a trait method. Slice and array receivers still pass
        // the ordinary checks for competing traits in array_method.
        // In `fn read<U, R: Source<U>>(x: &R) -> U`, U can be
        // primitive even though the call is on R. For a name declared
        // by a local trait, method_path checks the receiver's bounds
        // and check_builtin_method rejects any primitive fallback.
        let has_record = args.iter().any(|arg| root.types.is_struct(arg.ty));
        let mut methods = self.body.t.windows(3).filter_map(|t| {
            ((t[0].text == "." || t[0].text == "::" && cmp::comparison_trait(t[1].text).is_some())
                && t[2].text == "("
                && !matches!(t[1].text, "len" | "is_empty")
                && !(has_record && root.builtin_shadows.contains(t[1].text)))
            .then_some(t[1].text)
        });
        let has_calls = methods.clone().next().is_some();
        let scalar_calls = has_calls && methods.all(|name| scalar_method(name).is_some());
        for (param, arg) in self.params.iter().zip(args) {
            if param.constant.is_some() {
                continue;
            }
            let array = bounds::slice_element(&arg.text).is_some();
            if root.types.is_struct(arg.ty) || scalar_calls || array && has_calls {
                let traits = bounds::interfaces(self.original, &names, &self.module, param.name, arg.ty)?;
                if array && !traits.iter().any(|path| path == methods::AS_REF) {
                    return Err("missing Rust AsRef slice bound".into());
                }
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
        names.generic_bindings.push(path.clone());
        if let Some(n) = arg.value {
            names.const_names.insert(path.clone());
            names
                .constants
                .insert(path, constant::Item::new_scalar(arg.ty, n, false));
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

fn leaf(names: &Names, ty: TypeId, spelling: &str) -> Result<Argument> {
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

/// The direct result of an expression. Runtime instantiations need the
/// annotation itself to distinguish, for example, usize from u32. A tail
/// expression receives the function result only if it ends the block.
#[derive(Clone, Copy)]
pub(super) struct Expected<'a> {
    pub ty: TypeId,
    spelling: Option<Cursor<'a>>,
    origin: Origin<'a>,
}

#[derive(Clone, Copy)]
enum Origin<'a> {
    Local,
    Tail,
    Parameter(&'a str),
}

impl<'a> Expected<'a> {
    pub fn plain(ty: TypeId) -> Self {
        Self::binding(ty, None)
    }

    pub fn binding(ty: TypeId, spelling: Option<Cursor<'a>>) -> Self {
        Self {
            ty,
            spelling,
            origin: Origin::Local,
        }
    }
}

/// The type ID describes the layout, and a directly passed parameter
/// also retains the spelling from the caller's signature.
struct Actual<'a> {
    ty: TypeId,
    spelling: Option<Cursor<'a>>,
    slice: Option<(bool, String)>,
}

impl<'a> Actual<'a> {
    fn written(ty: TypeId, spelling: Option<Cursor<'a>>) -> Self {
        Self {
            ty,
            spelling,
            slice: None,
        }
    }

    fn inferred(ty: TypeId, spelling: Option<Spelling<'a>>) -> Self {
        match spelling {
            Some(Spelling::View { mutable, element }) => Self {
                ty,
                spelling: None,
                slice: Some((mutable, element)),
            },
            Some(Spelling::Written(tokens)) => Self::written(ty, Some(tokens)),
            None => Self::written(ty, None),
        }
    }
}

fn borrow(c: &mut Cursor<'_>) -> Result<bool> {
    c.expect("&")?;
    if c.peek().starts_with('\'') {
        c.next()?;
    }
    Ok(c.eat("mut"))
}

fn pointer(c: &mut Cursor<'_>) -> Result<bool> {
    c.expect("*")?;
    if c.eat("mut") {
        Ok(true)
    } else {
        c.expect("const")?;
        Ok(false)
    }
}

fn array_parts<'a>(mut c: Cursor<'a>) -> Option<(Cursor<'a>, Cursor<'a>)> {
    let array = c.group("[").ok()?;
    let sep = array.t.iter().position(|t| t.text == ";")?;
    Some((
        Cursor::new(&array.t[..sep], c.file),
        Cursor::new(&array.t[sep + 1..], c.file),
    ))
}

fn next_field<'a>(list: &mut Option<Cursor<'a>>) -> Option<Cursor<'a>> {
    let c = list.as_mut()?;
    let ty = bounds::take_type(c).ok()?;
    c.eat(",");
    Some(ty)
}

fn poll_arguments<'a>(mut c: Cursor<'a>, names: &Names, module: &str) -> Option<Cursor<'a>> {
    let path = methods::qualified(&mut c, names, module).ok()?;
    (names.standard_item(&path) == Some("task::Poll") && c.eat("<")).then_some(c)
}

impl Actual<'_> {
    /// Generic arguments must agree with the linker on every element.
    /// A pointer's layout alone cannot supply its mutability.
    fn argument(self, prog: &Program, names: &Names, module: &str) -> Result<Argument> {
        let Self { ty, spelling, slice } = self;
        if let Some((mutable, name)) = slice {
            let elem = primitive(&name).ok_or("unknown Rust slice element")?;
            if ty == elem {
                // The parameter was &[T] and inference stripped the slice.
                return inferred_type(ty, &name);
            }
            let prefix = if mutable { "&mut " } else { "&" };
            let text = if memory::is_str(prog, ty) && elem == UCHAR {
                format!("{prefix}str")
            } else if memory::slice_elem(prog, ty) == Some(elem) {
                format!("{prefix}[{name}]")
            } else if memory::is_ref(prog, ty)
                && let Some((inner, n)) = prog.pointee(ty).and_then(|t| memory::fixed(prog, t))
                && inner == elem
            {
                format!("{prefix}[{name};{n}]")
            } else if let Some((inner, n)) = memory::fixed(prog, ty)
                && inner == elem
            {
                // The parameter was &T and inference stripped the reference.
                format!("[{name};{n}]")
            } else {
                return Err("inconsistent Rust slice element".into());
            };
            return Ok(Argument { text, ty, value: None });
        }
        if let Some(c) = spelling
            && c.t.len() == 1
        {
            let path = modules::join(module, c.peek());
            if names.primitive_params.contains(&path) && names.types.named.get(&path) == Some(&ty) {
                return Ok(Argument {
                    text: names.primitive_names[&path].clone(),
                    ty,
                    value: None,
                });
            }
        }
        let scalar = |ty, spelling: Option<Cursor<'_>>| {
            let name = spelling.and_then(|c| associated::primitive_target(names, module, c));
            leaf(names, ty, name.as_deref().unwrap_or("")).map(|a| a.text)
        };
        let sized = |ty, spelling: Option<Cursor<'_>>| -> Result<String> {
            if let Some((elem, count)) = memory::fixed(prog, ty) {
                let element = spelling.and_then(array_parts).map(|(elem, _)| elem);
                return Ok(format!("[{};{count}]", scalar(elem, element)?));
            }
            scalar(ty, spelling)
        };
        let text = if tagged::pair(prog, ty)
            || tagged::tag_only(prog, ty)
            || tagged::native_tagged(prog, ty)
            || tagged::bool_niche(prog, ty)
            || tagged::char_empty(prog, ty).is_some()
        {
            let mut payloads = spelling.and_then(|mut c| {
                if prog.rust_polls.contains_key(&ty) {
                    poll_arguments(c, names, module)
                } else {
                    (matches!(c.next().ok()?, "Option" | "Result") && c.eat("<")).then_some(c)
                }
            });
            let mut payload = |inner| {
                let spelling = next_field(&mut payloads);
                if inner == VOID {
                    Ok("()".to_owned())
                } else {
                    scalar(inner, spelling)
                }
            };
            // A leading :: distinguishes the external crate from a local
            // module named core, even in the presence of an identical path.
            if let Some(inner) = option::payload(prog, ty) {
                format!("::core::option::Option<{}>", payload(inner)?)
            } else if let Some(&inner) = prog.rust_polls.get(&ty) {
                format!("::core::task::poll::Poll<{}>", payload(inner)?)
            } else if let Some(&(ok, err)) = prog.rust_results.get(&ty) {
                format!("::core::result::Result<{},{}>", payload(ok)?, payload(err)?)
            } else {
                return Err("unsupported generic Rust variant".into());
            }
        } else if types::is_tuple(prog, ty) {
            if tagged::scalar_pair(prog, ty).is_none() && !tagged::copy_record(prog, ty) {
                return Err("unsupported generic Rust tuple".into());
            }
            let Type::Record(id) = *prog.ty(ty) else { unreachable!() };
            let mut elements = spelling.and_then(|mut c| c.group("(").ok());
            let mut fields = Vec::new();
            for field in &prog.records[id as usize].fields {
                fields.push(scalar(field.ty, next_field(&mut elements))?);
            }
            format!("({})", fields.join(","))
        } else if let Some(elem) = memory::slice_elem(prog, ty) {
            let mut c = spelling.ok_or("unknown Rust slice mutability")?;
            let prefix = if borrow(&mut c)? { "&mut " } else { "&" };
            if memory::is_str(prog, ty) {
                c.expect("str")?;
                format!("{prefix}str")
            } else {
                format!("{prefix}[{}]", scalar(elem, Some(c.group("[")?))?)
            }
        } else if let Some(inner) = prog.pointee(ty) {
            let mut c = spelling.ok_or("unknown Rust pointer mutability")?;
            let prefix = if memory::is_ref(prog, ty) {
                if borrow(&mut c)? { "&mut " } else { "&" }
            } else if pointer(&mut c)? {
                "*mut "
            } else {
                "*const "
            };
            format!("{prefix}{}", sized(inner, Some(c))?)
        } else {
            sized(ty, spelling)?
        };
        Ok(Argument { text, ty, value: None })
    }
}

struct Inference<'p, 'a> {
    prog: &'p Program,
    caller: &'p Names,
    module: &'p str,
    root: &'p Names,
    def: &'p Template<'a>,
    args: &'p mut [Option<Argument>],
}

impl Inference<'_, '_> {
    // In `fn read<U, R: Input<Word = U>>(x: &R) -> U`, x determines
    // R first. Its selected Input implementation determines U. Do not
    // guess a trait argument from the set of available implementations.
    fn associated_types(&mut self) -> Result<()> {
        let def = self.def;
        if self.args.iter().all(Option::is_some) || !def.original.t.iter().any(|token| token.text == "=") {
            return Ok(());
        }
        let known = def
            .params
            .iter()
            .zip(self.args.iter())
            .filter_map(|(p, arg)| arg.as_ref().map(|arg| (p.name, arg)));
        let names = bind(self.root, &def.module, known)?;
        for (i, param) in def.params.iter().enumerate() {
            let Some(owner) = self.args[i]
                .as_ref()
                .map(|arg| arg.ty)
                .filter(|&ty| names.types.is_struct(ty))
            else {
                continue;
            };
            bounds::visit_interfaces(
                def.original,
                &names,
                &def.module,
                param.name,
                owner,
                |path, item, target| {
                    // Only a direct equality to a type parameter can supply
                    // a missing argument. Template::bind rechecks every
                    // equality after all substitutions, including fixed types.
                    let [name] = target.t else { return Ok(()) };
                    if !names.associated.complete_traits.contains(methods::base(path))
                        || !def.params.iter().any(|p| p.constant.is_none() && p.name == name.text)
                    {
                        return Ok(());
                    }
                    let Some(spelling) = names.primitive_names.get(item) else {
                        return Ok(());
                    };
                    let ty = primitive(spelling).ok_or("unknown Rust associated primitive")?;
                    self.bind(name.text, inferred_type(ty, spelling)?)
                },
            )?;
        }
        Ok(())
    }

    fn bind(&mut self, param: &str, arg: Argument) -> Result<()> {
        let Some(i) = self.def.params.iter().position(|p| p.name == param) else {
            return Ok(());
        };
        let constant = self.def.params[i].constant;
        // Fixed array lengths and local record const parameters are usize.
        if constant != arg.value.map(|_| "usize") {
            return Err("wrong kind of Rust generic argument".into());
        }
        if let Some(old) = &self.args[i] {
            if old.ty != arg.ty || old.value != arg.value {
                return Err("conflicting Rust generic arguments".into());
            }
            // A typed expression may have lost its source spelling. A
            // second argument can still determine the exact word name.
            if old.text == arg.text || matches!(arg.text.as_str(), "u32|usize" | "i32|isize") {
                return Ok(());
            }
            if !matches!(old.text.as_str(), "u32|usize" | "i32|isize") {
                return Err("conflicting Rust generic types".into());
            }
        }
        self.args[i] = Some(arg);
        Ok(())
    }

    /// Walk the parameter syntax against the actual type. The concrete
    /// signature and every operand are checked again after substitution.
    fn infer(&mut self, mut formal: Cursor<'_>, mut actual: Actual<'_>) -> Result<()> {
        if (actual.ty as usize) >= self.prog.types.len() {
            // An untyped literal never determines a type on its own.
            return Ok(());
        }
        if !formal
            .t
            .iter()
            .any(|t| self.def.params.iter().any(|p| p.name == t.text))
        {
            return Ok(());
        }
        if formal.peek() == "&" {
            borrow(&mut formal)?;
            actual.spelling = actual.spelling.and_then(|mut c| borrow(&mut c).ok().map(|_| c));
            if formal.peek() == "["
                && !memory::is_str(self.prog, actual.ty)
                && let Some(elem) = memory::slice_elem(self.prog, actual.ty)
            {
                // A slice never supplies a const length.
                let inner = formal.group("[")?;
                if inner.t.iter().any(|t| t.text == ";") {
                    return Err("cannot infer generic array length from a slice".into());
                }
                actual.ty = elem;
                actual.spelling = actual.spelling.and_then(|mut c| c.group("[").ok());
                return self.infer(inner, actual);
            }
            if !memory::is_ref(self.prog, actual.ty) {
                return Err("expected borrowed generic argument".into());
            }
            actual.ty = self.prog.pointee(actual.ty).unwrap();
        } else if formal.peek() == "*" {
            pointer(&mut formal)?;
            if memory::is_ref(self.prog, actual.ty) {
                return Err("expected a Rust raw pointer".into());
            }
            actual.ty = self.prog.pointee(actual.ty).ok_or("expected a Rust raw pointer")?;
            actual.spelling = actual.spelling.and_then(|mut c| pointer(&mut c).ok().map(|_| c));
        }
        if formal.peek() == "[" {
            let (elem, n) = memory::fixed(self.prog, actual.ty).ok_or("expected a fixed Rust array")?;
            let (element, length) = array_parts(formal).ok_or("expected a fixed Rust array")?;
            if length.t.len() == 1 {
                self.bind(length.peek(), constant_arg("usize", u64::from(n))?)?;
            }
            formal = element;
            actual.ty = elem;
            actual.spelling = actual.spelling.and_then(array_parts).map(|(element, _)| element);
        }
        if formal.peek() == "(" && types::is_tuple(self.prog, actual.ty) {
            let Type::Record(id) = *self.prog.ty(actual.ty) else {
                unreachable!()
            };
            let fields = &self.prog.records[id as usize].fields;
            let spelled = actual.spelling.and_then(|mut c| c.group("(").ok());
            return self.fields(formal.group("(")?, spelled, fields.iter().map(|f| f.ty));
        }
        if let Some(&inner) = self.prog.rust_polls.get(&actual.ty)
            && let Some(args) = poll_arguments(formal, self.root, &self.def.module)
        {
            let spelled = actual
                .spelling
                .and_then(|c| poll_arguments(c, self.caller, self.module));
            return self.fields(args, spelled, [inner].into_iter());
        }
        if matches!(formal.peek(), "Option" | "Result") && formal.t.get(1).is_some_and(|t| t.text == "<") {
            let name = formal.next()?;
            formal.expect("<")?;
            let spelled = actual
                .spelling
                .and_then(|mut c| (c.eat(name) && c.eat("<")).then_some(c));
            if name == "Option" {
                let inner = option::payload(self.prog, actual.ty).ok_or("expected a Rust Option")?;
                return self.fields(formal, spelled, [inner].into_iter());
            }
            let &(ok, err) = self.prog.rust_results.get(&actual.ty).ok_or("expected a Rust Result")?;
            return self.fields(formal, spelled, [ok, err].into_iter());
        }
        if formal.t.len() == 1
            && self
                .def
                .params
                .iter()
                .any(|p| p.constant.is_none() && p.name == formal.peek())
        {
            let arg = actual.argument(self.prog, self.caller, self.module)?;
            self.bind(formal.peek(), arg)?;
        } else if self.root.types.is_struct(actual.ty) && formal.t.iter().any(|t| t.text == "<") {
            let base = methods::qualified(&mut formal, self.root, &self.def.module)?;
            let params = impls::arguments(&mut formal, false)?;
            let (args, _) = self
                .root
                .types
                .instances
                .get(&base)
                .and_then(|instances| instances.iter().find(|(_, ty)| *ty == actual.ty))
                .ok_or("wrong generic Rust record")?;
            if params.len() != args.len() {
                return Err("wrong number of Rust record arguments".into());
            }
            for (param, arg) in params.iter().zip(args) {
                self.bind(param, arg.clone())?;
            }
        }
        Ok(())
    }

    fn fields(
        &mut self,
        mut formal: Cursor<'_>,
        mut spelled: Option<Cursor<'_>>,
        fields: impl Iterator<Item = TypeId>,
    ) -> Result<()> {
        for ty in fields {
            let field = bounds::take_type(&mut formal)?;
            let spelling = next_field(&mut spelled);
            self.infer(field, Actual::written(ty, spelling))?;
            formal.eat(",");
        }
        Ok(())
    }
}

impl<'a> Calls<'_, 'a> {
    pub fn spelling(&self, prog: &Program, value: &Expr) -> Option<Spelling<'a>> {
        // The expression, not just its layout, identifies a shared
        // literal reference. Do not guess the mutability of other views.
        if string::literal_data(prog, value).is_some() {
            return Some(Spelling::View {
                mutable: false,
                element: "u8".into(),
            });
        }
        if let EK::Load(lv) = &value.kind {
            return match lv.kind {
                EK::Local(id) => self
                    .templates
                    .parameter(self.caller, id)
                    .map(Spelling::Written)
                    .or_else(|| self.slices.get(&id).cloned()),
                EK::Compound { var, .. } => self.slices.get(&var).cloned(),
                _ => None,
            };
        }
        // A method returning a slice supplies its mutability even after
        // `let bytes = buf.as_ref()`. Never look up an alias from the
        // result signature in the caller's module.
        let EK::Call(callee, _) = &value.kind else { return None };
        let EK::Addr(place) = &callee.kind else { return None };
        let EK::Func(id) = place.kind else { return None };
        let result = self.templates.signatures.get(&id)?.result?;
        let mut check = result;
        borrow(&mut check).ok()?;
        let mut element = check.group("[").ok()?;
        primitive(element.ident().ok()?)?;
        element.done().ok()?;
        check.done().ok()?;
        Some(Spelling::Written(result))
    }

    pub fn instance_name(&self, path: &str, args: &[Argument]) -> String {
        Self::symbol(self.krate, path, args)
    }

    fn symbol(krate: &str, path: &str, args: &[Argument]) -> String {
        let display = args.iter().map(|a| a.text.as_str()).collect::<Vec<_>>().join(",");
        format!("{krate}::{path}::<{display}>")
    }

    fn specialize(
        &mut self,
        prog: &mut Program,
        library: Option<&Arc<modules::Library>>,
        path: &str,
        def: &Template<'_>,
        args: Vec<Argument>,
    ) -> Result<u32> {
        let (krate, root) = library.map_or((self.krate, self.names), |lib| (lib.krate.as_str(), &lib.names));
        let key = InstanceKey {
            root_file: library.map_or(self.root_file, |lib| lib.root_file),
            path: path.to_owned(),
            args,
        };
        if let Some(&id) = self.instances.known.get(&key) {
            return Ok(id);
        }
        if self.instances.known.len() >= 4096 {
            return Err("Rust generic instantiation limit".into());
        }
        let args = &key.args;
        if def.abi == Abi::C
            && args.iter().any(|a| {
                types::is_tuple(prog, a.ty)
                    || option::payload(prog, a.ty).is_some()
                    || prog.rust_polls.contains_key(&a.ty)
                    || prog.rust_results.contains_key(&a.ty)
            })
        {
            return Err("passing a Rust tuple or variant through the C ABI".into());
        }
        let name = Self::symbol(krate, path, args);
        let names = def.bind(root, args)?;
        let mut head = def.signature;
        let mut f = declaration(Arc::from(name.as_str()), def.loc);
        let signature = signature(prog, &mut f, &mut head, def.abi == Abi::C, &names, &def.module)?;
        head.done()?;
        f.body = Some(Body::default());
        let id = prog.funcs.len() as u32;
        prog.funcs.push(f);
        register_function(prog, id, def.abi, true, false, signature);
        if library.is_none()
            && let Some(prefix) = symbols::legacy_free(krate, path)
        {
            prog.rust_legacy_instances.insert(id, (prefix, Default::default()));
        }
        self.instances.pending.push(Instance {
            library: library.cloned(),
            path: path.to_owned(),
            id,
            args: args.clone(),
        });
        self.instances.known.insert(key, id);
        Ok(id)
    }
}

impl Parser<'_, '_> {
    // A concrete type may implement more traits than its parameter
    // declares. Require the bound on the actual receiver, even when
    // two parameters specialize to the same primitive.
    pub(super) fn check_generic_comparison(&self, value: &Expr, name: &str) -> Result<()> {
        if matches!(name, "len" | "is_empty")
            || !self.names.associated.bounds.iter().any(|(p, bounds)| {
                self.names.primitive_params.contains(&modules::join(self.module, p))
                    && !bounds.iter().any(|bound| bound == methods::AS_REF)
            })
        {
            return Ok(());
        }
        let allowed = match scalar_method(name) {
            Some(ScalarMethod::Comparison(required)) => self.generic_receiver(value).is_some_and(|param| {
                self.names.associated.bounds[param]
                    .iter()
                    .any(|bound| bound == required)
            }),
            Some(ScalarMethod::Ordering) => value.ty == self.names.types.ordering,
            Some(ScalarMethod::OptionOrdering) => {
                option::payload(self.prog, value.ty) == Some(self.names.types.ordering)
            }
            None => false,
        };
        if !allowed {
            return Err(format!("unresolved Rust scalar method '{name}'"));
        }
        Ok(())
    }

    pub(super) fn generic_receiver(&self, value: &Expr) -> Option<&str> {
        let calls = self.generics.as_ref()?;
        let (EK::Load(place) | EK::Addr(place)) = &value.kind else {
            return None;
        };
        let param = match &place.kind {
            EK::Local(id) => {
                if let Some(param) = calls.receivers.get(id) {
                    param.as_str()
                } else {
                    let mut ty = calls.templates.parameter(calls.caller, *id)?;
                    if ty.peek() == "&" {
                        borrow(&mut ty).ok()?;
                    }
                    if ty.t.len() != 1 {
                        return None;
                    }
                    ty.peek()
                }
            }
            EK::Deref(source) if memory::is_ref(self.prog, source.ty) => return self.generic_receiver(source),
            EK::Member(base, offset) if Some(base.ty) == self.names.current_impl => {
                // An offset alone cannot identify a parameter on another
                // receiver of the same specialized record type.
                let local = match &base.kind {
                    EK::Deref(x) => match &x.kind {
                        EK::Load(lv) => &lv.kind,
                        _ => return None,
                    },
                    other => other,
                };
                if !matches!(local, EK::Local(0))
                    || !self.locals.first().is_some_and(|l| macros::spelling(&l.name) == "self")
                {
                    return None;
                }
                self.names.associated.receiver_fields.get(offset)?.as_str()
            }
            _ => return None,
        };
        self.names.associated.bounds.contains_key(param).then_some(param)
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn borrowed_element(&self, source: &Expr) -> Option<String> {
        let calls = self.generics.as_ref()?;
        if !self.is_array(source.ty) {
            return None;
        }
        let actual = Actual::inferred(source.ty, calls.spelling(self.prog, source));
        let argument = actual.argument(self.prog, &self.names, self.module).ok()?;
        bounds::slice_element(&argument.text).map(str::to_owned)
    }

    pub(super) fn remember_slice(&mut self, view: &Expr, mutable: bool, element: String) {
        if let EK::Load(place) = &view.kind
            && let EK::Compound { var, .. } = place.kind
            && let Some(calls) = &mut self.generics
        {
            calls.slices.insert(var, Spelling::View { mutable, element });
        }
    }

    pub(super) fn result_type(&self, ty: TypeId, tail: bool) -> Expected<'a> {
        let spelling = self
            .generics
            .as_ref()
            .filter(|_| self.control.closure.is_none())
            .and_then(|calls| calls.templates.signatures.get(&calls.caller)?.result);
        let origin = if tail { Origin::Tail } else { Origin::Local };
        Expected { ty, spelling, origin }
    }

    pub(super) fn parameter_type<'s>(&self, id: u32, path: &'s str, slot: usize, ty: TypeId) -> Expected<'s>
    where
        'a: 's,
    {
        // Two Rust declarations can share a linker symbol and function ID.
        // Only use the signature of this exact local free function.
        let spelling = self
            .generics
            .as_ref()
            .and_then(|calls| calls.templates.signatures.get(&id))
            .filter(|sig| sig.free_path.as_deref() == Some(path))
            .and_then(|sig| sig.params.get(slot).copied());
        let module = path.rsplit_once("::").map_or("", |(module, _)| module);
        Expected {
            ty,
            spelling,
            origin: Origin::Parameter(module),
        }
    }

    // Ordinary calls and future construction infer the same Rust arguments.
    // Keep the evaluated operands so a future can save them exactly once.
    pub(super) fn generic_arguments(
        &mut self,
        def: &Template<'_>,
        c: &mut Cursor<'a>,
        depth: usize,
        expected: Option<Expected<'_>>,
        defining: Option<&Names>,
    ) -> Result<(Vec<Argument>, Vec<Expr>)> {
        let mut args = vec![None; def.params.len()];
        if c.eat("<") {
            let mut i = 0;
            while !c.eat(">") {
                let param = def.params.get(i).ok_or("too many Rust generic arguments")?;
                let mut joint = false;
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
                        let nested;
                        let names = if value.peek() == "{" {
                            nested = constant::nested(&self.names)?;
                            &nested
                        } else {
                            &self.names
                        };
                        let n = constant::evaluate(self.prog, names, self.module, id, &mut value)?;
                        value.done()?;
                        self.core_paths |= n.core_paths;
                        constant_arg(ty, n.bits)?
                    } else {
                        let (tokens, closed) = bounds::type_tokens(c, true)?;
                        joint = closed;
                        let mut split;
                        let mut target = if joint {
                            split = tokens.t.to_vec();
                            split.last_mut().unwrap().text = ">";
                            Cursor::new(&split, tokens.file)
                        } else {
                            tokens
                        };
                        let spelling = Some(target);
                        let ty = tagged::signature_type(&mut target, self.prog, &self.names, self.module, false)?;
                        target.done()?;
                        Actual::written(ty, spelling).argument(self.prog, &self.names, self.module)?
                    });
                }
                if joint {
                    break;
                }
                i += 1;
                if !c.eat(",") {
                    c.expect(">")?;
                    break;
                }
            }
        }
        let mut src = c.group("(")?;
        let mut values = Vec::new();
        while !src.t.is_empty() {
            values.push(self.parse_expr(&mut src, 1, depth + 1)?);
            if !src.eat(",") {
                src.done()?;
            }
        }
        if args.iter().any(Option::is_none) {
            let calls = self.generics.as_ref();
            let mut inference = Inference {
                prog: self.prog,
                caller: &self.names,
                module: self.module,
                root: defining.unwrap_or_else(|| calls.map_or(&self.names, |calls| calls.names)),
                def,
                args: &mut args,
            };
            let mut signature = def.signature;
            let mut params = signature.group("(")?;
            for value in &values {
                params.eat("mut");
                params.ident()?;
                params.expect(":")?;
                let actual = Actual::inferred(value.ty, calls.and_then(|calls| calls.spelling(self.prog, value)));
                inference.infer(bounds::take_type(&mut params)?, actual)?;
                params.eat(",");
            }
            params.done()?;
            // Only the complete expression is constrained by its annotation.
            // A cast, operator, subscript or method may change the result type.
            if let Some(Expected { ty, spelling, origin }) = expected
                && (!matches!(origin, Origin::Tail) || c.t.is_empty())
                && expr::precedence(c.peek()) == 0
                && signature.eat("->")
                && inference.prog.types.get(ty as usize).is_some()
                && (signature.t.len() == 1 && inference.prog.is_arith(ty)
                    || signature.peek() == "[" && memory::fixed(inference.prog, ty).is_some())
            {
                // A free function's parameter belongs to its defining module.
                // Neither a caller's local imports nor generic bindings apply.
                if let Origin::Parameter(module) = origin {
                    inference.caller = calls.map_or(&self.names, |calls| calls.names);
                    inference.module = module;
                }
                inference.infer(signature, Actual::written(ty, spelling))?;
            }
            inference.associated_types()?;
        }
        let args = args
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or("unresolved Rust generic arguments")?;
        Ok((args, values))
    }

    pub(super) fn generic_target(&self, path: &str) -> Result<Option<Target>> {
        let Some(calls) = &self.generics else { return Ok(None) };
        if calls.templates.contains(path) {
            return Ok(Some(Target::Local));
        }
        let (lib, item) = if let Some(found) = self.names.dependency_library(path)? {
            found
        } else if let Some(lib) = calls.library {
            (lib, path.to_owned())
        } else {
            return Ok(None);
        };
        Ok(lib
            .templates
            .contains_key(&item)
            .then(|| Target::Library(lib.clone(), item)))
    }

    pub(super) fn generic_call(
        &mut self,
        loc: Loc,
        path: &str,
        target: Target,
        c: &mut Cursor<'a>,
        depth: usize,
        expected: Option<Expected<'_>>,
    ) -> Result<Expr> {
        let calls = self.generics.as_ref().ok_or("generic call in a const expression")?;
        let (tokens, saved);
        let (library, path, def) = match &target {
            Target::Local => (None, path, &calls.templates.by_path[path]),
            Target::Library(lib, item) => {
                let source = &lib.templates[item];
                tokens = source.tokens();
                saved = source.read(&tokens)?;
                (Some(lib), item.as_str(), &saved)
            }
        };
        let private = def.private_name.is_some()
            && calls
                .templates
                .signatures
                .get(&calls.caller)
                .is_some_and(|s| s.free_path.is_some())
            && self.control.closure.is_none();
        let expected = expected.filter(|e| e.spelling.is_some());
        let (args, values) = self.generic_arguments(def, c, depth, expected, library.map(|lib| &lib.names))?;
        let id = self
            .generics
            .as_mut()
            .unwrap()
            .specialize(self.prog, library, path, def, args)?;
        let ft = self.prog.funcs[id as usize].ty.clone();
        if ft.params.len() != values.len() {
            return Err("generic argument count mismatch".into());
        }
        let mut resolved = Vec::new();
        for (value, ty) in values.into_iter().zip(&ft.params) {
            resolved.push(self.resolve(value, *ty)?);
        }
        let calls = self.generics.as_mut().unwrap();
        let root = library.map_or(calls.root_file, |lib| lib.root_file);
        calls.instances.calls.entry(calls.caller).or_default().push((id, root));
        if let Some((_, callers)) = self.prog.rust_legacy_instances.get_mut(&id) {
            callers.insert(calls.caller);
        }
        // A single lexical reference in another template could be
        // instantiated by several callers. Only accept ordinary free
        // functions passing at least one constant directly.
        if private && resolved.iter().any(|v| matches!(v.kind, EK::Const(_))) {
            self.prog.rust.get_mut(&id).unwrap().private_generic = true;
        }
        Ok(self.call(loc, id, ft, resolved))
    }
}
