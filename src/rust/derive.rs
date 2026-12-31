//! Built-in derives on local records and fieldless enums. Expand only
//! the standard definitions with known semantics for every field. A
//! manual implementation on a nested type can run arbitrary code, even
//! when the field is Copy.

use super::{block_expr::sequence, expr::expr, *};

pub(super) const PARTIAL_EQ: &str = "core::cmp::PartialEq";
pub(super) const EQ: &str = "core::cmp::Eq";
pub(super) const PARTIAL_ORD: &str = "core::cmp::PartialOrd";
pub(super) const ORD: &str = "core::cmp::Ord";
pub(super) const CLONE: &str = "core::clone::Clone";
pub(super) const DEFAULT: &str = "core::default::Default";
pub(super) const DEFAULT_METHOD: &str = "core::default::Default::default";
pub(super) const COPY: &str = "core::marker::Copy";

/// rustc's expanded Default impl and its field initializers name the
/// standard trait absolutely. Recognize that complete path only where
/// the library name cannot stand for another crate or a local binding.
pub(super) fn absolute_default(path: &str, names: &Names) -> Option<&'static str> {
    let (root, item) = path.split_once("::")?;
    if !matches!(root, "core" | "std") || names.core_shadowed || names.standard_item(path) != Some(item) {
        return None;
    }
    match item {
        "default::Default" => Some(DEFAULT),
        "default::Default::default" => Some(DEFAULT_METHOD),
        _ => None,
    }
}

pub(super) fn standard(path: &str) -> bool {
    matches!(path, PARTIAL_EQ | EQ | CLONE | COPY | DEFAULT)
}

fn canonical(item: &str) -> Option<&'static str> {
    Some(match item {
        "cmp::PartialEq" => PARTIAL_EQ,
        "cmp::Eq" => EQ,
        "cmp::PartialOrd" => PARTIAL_ORD,
        "cmp::Ord" => ORD,
        "clone::Clone" => CLONE,
        "marker::Copy" => COPY,
        "default::Default" => DEFAULT,
        _ => return None,
    })
}

// Keep fieldless enum operators separate from generated record methods.
// A type alias preserves the nominal TypeId. Unrelated enums with the
// same representation and handwritten implementations do not qualify.
#[derive(Clone, Copy)]
pub(super) struct EnumDerives {
    clone: bool,
    partial_eq: bool,
    partial_ord: bool,
    ord: bool,
}

impl Names {
    pub(super) fn enum_clone(&self, ty: TypeId) -> bool {
        ty == self.types.ordering || self.enum_derives.get(&ty).is_some_and(|traits| traits.clone)
    }

    pub(super) fn enum_comparison(&self, ty: TypeId, op: &str) -> bool {
        self.enum_derives.get(&ty).is_some_and(|traits| match op {
            "==" | "!=" => traits.partial_eq,
            "<" | "<=" | ">" | ">=" | "partial_cmp" => traits.partial_ord,
            // The scalar cmp expansion uses both ordering operators.
            "cmp" => traits.ord && traits.partial_ord,
            _ => false,
        })
    }

    pub(super) fn derive_trait(&self, module: &str, first: &str, path: &str) -> Option<&'static str> {
        if self.core_shadowed {
            return None;
        }
        if let Some(item) = self.standard_item(path) {
            return canonical(item);
        }
        if path != modules::join(module, first) || self.prelude_shadows.contains(path) || self.is_imported(path) {
            return None;
        }
        Some(match first {
            "PartialEq" => PARTIAL_EQ,
            "Eq" => EQ,
            "PartialOrd" => PARTIAL_ORD,
            "Ord" => ORD,
            "Clone" => CLONE,
            "Copy" => COPY,
            "Default" => DEFAULT,
            _ => return None,
        })
    }

    pub(super) fn derive_path(&self, module: &str, spelling: &str, path: String) -> String {
        if let Some((interface, name @ ("eq" | "ne" | "clone" | "clone_from" | "default"))) = path.rsplit_once("::")
            && let Some(first) = spelling.split("::").next()
            && let Some(standard) = self.derive_trait(module, first, interface)
        {
            return modules::join(standard, name);
        }
        path
    }

    fn derives(&self, owner: TypeId, interface: &str) -> bool {
        !self.core_shadowed
            && self
                .interfaces
                .get(&owner)
                .is_some_and(|items| items.iter().any(|s| s == interface))
    }

    pub(super) fn derived_method(&self, owner: TypeId, name: &str) -> bool {
        match name {
            "eq" | "ne" => self.derives(owner, PARTIAL_EQ),
            "clone" | "clone_from" => self.derives(owner, CLONE),
            _ => false,
        }
    }
}

pub(super) struct Definition {
    owner: TypeId,
    module: String,
    loc: Loc,
    interface: &'static str,
    tokens: Vec<Token<'static>>,
}

// The equality body uses the field comparison below. The Clone signatures
// receive explicit IR bodies, since the destination's padding is unspecified.
// Eq and Copy are marker traits.
const EQUALITY: &str = "fn eq(&self,other:&Self)->bool { self == other }
    fn ne(&self,other:&Self)->bool { self != other }";
const CLONING: &str = "fn clone(&self)->Self {}
    fn clone_from(&mut self,source:&Self) {}";

#[derive(Clone, Copy)]
pub(super) enum GeneratedBody {
    Default,
    Clone,
    CloneFrom,
}

/// Preflight the whole record, bounding the number of projected fields
/// even for deeply nested generic records and arrays.
fn supported(
    prog: &Program,
    candidates: &HashMap<TypeId, Vec<&str>>,
    ty: TypeId,
    name: &str,
    budget: &mut usize,
    depth: usize,
) -> bool {
    if depth > 32 || *budget == 0 {
        return false;
    }
    *budget -= 1;
    if expr::integer(ty) || matches!(ty, BOOL | RUST_CHAR | FLOAT | DOUBLE) || nonzero::base(ty).is_some() {
        return true;
    }
    if prog.rust_enums.contains_key(&ty) {
        return candidates.get(&ty).is_some_and(|traits| traits.contains(&name));
    }
    if prog.is_ptr(ty) {
        return !memory::is_ref(prog, ty) || name == "Clone";
    }
    if let Some((elem, count)) = memory::fixed(prog, ty) {
        return count > 0 && (0..count).all(|_| supported(prog, candidates, elem, name, budget, depth + 1));
    }
    let Type::Record(id) = *prog.ty(ty) else { return false };
    candidates.get(&ty).is_some_and(|derives| derives.contains(&name))
        && prog.records[id as usize]
            .fields
            .iter()
            .all(|field| supported(prog, candidates, field.ty, name, budget, depth + 1))
}

pub(super) fn builtin(name: &str) -> bool {
    matches!(
        name,
        "Copy" | "Clone" | "Debug" | "PartialEq" | "Eq" | "Default" | "Hash" | "PartialOrd" | "Ord"
    )
}

pub(super) fn traits<'a>(names: &Names, d: &'a Decl<'_>) -> Result<Vec<&'a str>> {
    let mut traits = Vec::new();
    for spelling in &d.export.derives {
        let name = spelling.rsplit("::").next().unwrap();
        traits.push(name);
        // An imported procedural macro may have a familiar name.
        // Neither that macro nor its generated impls are known here.
        if spelling.contains("::")
            || names.is_imported(&modules::join(&d.module, name))
            || names.imported_macro(&d.module, name)?
        {
            // Absolute standard paths bypass module aliases. The same
            // shadow checks on the library root still apply below.
            let path = match spelling.strip_prefix("::") {
                Some(path) => path.to_owned(),
                None => names.resolve(&d.module, spelling)?,
            };
            // A bare derive is looked up in the macro namespace. An
            // imported trait or type alias (e.g. Hash) can also name a
            // macro, but only the latter changes this lookup.
            if !spelling.contains("::") && !names.imported_macro(&d.module, name)? {
                let ordinary = names.local_traits_and_aliases.contains(&path)
                    || names.dependency_item(&path).is_ok_and(|entry| {
                        entry.is_some_and(|(lib, item)| {
                            lib.names.local_traits_and_aliases.contains(&item) && !lib.macros.contains_key(&item)
                        })
                    });
                if ordinary {
                    continue;
                }
            }
            if !names.standard_item(&path).is_some_and(|item| {
                item.rsplit("::").next() == Some(name)
                    && (canonical(item).is_some() || matches!(item, "hash::Hash" | "fmt::Debug"))
            }) {
                let module = modules::join("crate", &d.module);
                return Err(format!(
                    "unresolved Rust derive import '{spelling}' on line {} in {module}",
                    d.loc.line
                ));
            }
        }
    }
    Ok(traits)
}

pub(super) fn definitions(prog: &Program, krate: &mut Crate<'_>) -> Result<Vec<Definition>> {
    let names = &mut krate.names;
    if !names.core_shadowed {
        // A handwritten impl can satisfy the same bound as a derive.
        names.associated.supertraits.entry(DEFAULT.into()).or_default();
    }
    let mut owners = Vec::new();
    let mut candidates = HashMap::new();
    for d in &krate.decls {
        if d.export.derives.is_empty() {
            continue;
        }
        let traits = traits(names, d)?;
        let mut head = d.head;
        if d.export.unsupported.is_some() || names.core_shadowed {
            continue;
        }
        if head.eat("enum") {
            let path = modules::join(&d.module, head.ident()?);
            if let Some(&ty) = names.types.named.get(&path)
                && prog.rust_enums.contains_key(&ty)
            {
                if traits.contains(&"Default") != names.types.enum_defaults.contains_key(&ty) {
                    return Err(format!(
                        "expected one #[default] variant on an enum deriving Default: '{path}'"
                    ));
                }
                names.enum_derives.insert(
                    ty,
                    EnumDerives {
                        clone: traits.contains(&"Clone"),
                        partial_eq: traits.contains(&"PartialEq"),
                        partial_ord: traits.contains(&"PartialOrd"),
                        ord: traits.contains(&"Ord"),
                    },
                );
                owners.push((ty, &d.module, d.loc));
                candidates.insert(ty, traits);
            }
            continue;
        }
        if !head.eat("struct") {
            continue;
        }
        let path = modules::join(&d.module, head.ident()?);
        let records = names.types.named.get(&path).copied().into_iter().chain(
            names
                .types
                .instances
                .get(&path)
                .into_iter()
                .flatten()
                .map(|(_, ty)| *ty),
        );
        for owner in records.filter(|&ty| names.types.is_struct(ty)) {
            owners.push((owner, &d.module, d.loc));
            candidates.insert(owner, traits.clone());
        }
    }
    let mut definitions = Vec::new();
    for (owner, module, loc) in owners {
        let derives = &candidates[&owner];
        for (name, interface, source, marker) in [
            ("PartialEq", PARTIAL_EQ, EQUALITY, Some(("Eq", EQ))),
            ("Clone", CLONE, CLONING, Some(("Copy", COPY))),
            ("Default", DEFAULT, "fn default()->Self {}", None),
        ] {
            if !derives.contains(&name)
                || (name == "Clone" && names.destructors.contains_key(&owner))
                // Defaults may call an actual user implementation. Check
                // the field types while building the expression below.
                || name != "Default" && !supported(prog, &candidates, owner, name, &mut 128, 0)
            {
                continue;
            }
            let interfaces = names.interfaces.entry(owner).or_default();
            if interfaces.iter().any(|existing| existing == interface) {
                return Err(format!("duplicate derived Rust implementation of '{interface}'"));
            }
            interfaces.push(interface.into());
            names.associated.supertraits.insert(interface.into(), Vec::new());
            if let Some((marker, child)) = marker
                && derives.contains(&marker)
            {
                interfaces.push(child.into());
                names
                    .associated
                    .supertraits
                    .insert(child.into(), vec![interface.into()]);
            }
            let mut tokens = lex::lex(source)?;
            for token in &mut tokens {
                token.line = loc.line;
            }
            definitions.push(Definition {
                owner,
                module: module.clone(),
                loc,
                interface,
                tokens,
            });
        }
    }
    Ok(definitions)
}

pub(super) fn install<'a>(krate: &mut Crate<'a>, definitions: &'a [Definition]) -> Result<()> {
    for d in definitions {
        let mut src = Cursor::new(&d.tokens, d.loc.file);
        while !src.t.is_empty() {
            let (head, body) = src.item()?;
            let mut signature = head;
            signature.expect("fn")?;
            let name = signature.ident()?;
            let owner = Some(d.owner);
            let interface = Some(d.interface.to_owned());
            let base = krate.names.item_path(owner, None, &d.module, name);
            krate.names.associated.method(base, interface.clone());
            let path = krate.names.item_path(owner, Some(d.interface), &d.module, name);
            if d.interface == DEFAULT {
                krate.names.derived_defaults.insert(path.clone(), d.owner);
            }
            krate.names.method_candidates.insert(path);
            krate.decls.push(Decl {
                bindings: Vec::new(),
                trait_default: matches!(name, "ne" | "clone_from"),
                owner,
                interface,
                module: d.module.clone(),
                head,
                body,
                loc: d.loc,
                export: Export {
                    derived_body: match name {
                        "default" => Some(GeneratedBody::Default),
                        "clone" => Some(GeneratedBody::Clone),
                        "clone_from" => Some(GeneratedBody::CloneFrom),
                        _ => None,
                    },
                    ..Default::default()
                },
            });
        }
    }
    Ok(())
}

fn member(base: &Expr, ty: TypeId, offset: u32) -> Result<Expr> {
    let EK::Load(place) = &base.kind else {
        return Err("expected a Rust record place".into());
    };
    let field = expr(base.loc, ty, EK::Member(place.clone(), offset));
    Ok(expr(base.loc, ty, EK::Load(Box::new(field))))
}

impl Parser<'_, '_> {
    pub(super) fn derived_equality(&self, ty: TypeId) -> bool {
        let owner = if memory::is_ref(self.prog, ty) {
            self.prog.pointee(ty).unwrap()
        } else {
            ty
        };
        !self.prog.rust_enums.contains_key(&owner) && self.names.derives(owner, PARTIAL_EQ)
    }

    // The operands can include calls or compound initializers. Evaluate
    // each exactly once before the first comparison. Keep references as
    // pointers until both arguments have been evaluated.
    pub(super) fn compare_record(&mut self, op: &str, a: Expr, b: Expr) -> Result<Expr> {
        self.core_paths = true;
        let (left, mut a) = self.save("<equality lhs>", a);
        let (right, mut b) = self.save("<equality rhs>", b);
        if memory::is_ref(self.prog, a.ty) {
            let ty = self.prog.pointee(a.ty).unwrap();
            a = self.load_pointee(a.loc, ty, a);
            b = self.load_pointee(b.loc, ty, b);
        }
        let mut equal = self.eq_fields(a, b)?;
        if op == "!=" {
            equal = Self::boolean(equal.loc, EK::LogNot(Box::new(equal)));
        }
        Ok(sequence(left, sequence(right, equal)))
    }

    fn derived_fields(&self, ty: TypeId) -> Result<Vec<(TypeId, u32)>> {
        Ok(if let Some((ty, count)) = memory::fixed(self.prog, ty) {
            let stride = self.prog.size_of(ty).ok_or("unsized Rust array element")?;
            (0..count).map(|i| (ty, i * stride)).collect::<Vec<_>>()
        } else if self.names.types.is_struct(ty) || types::is_tuple(self.prog, ty) {
            let Type::Record(id) = *self.prog.ty(ty) else {
                unreachable!()
            };
            self.prog.records[id as usize]
                .fields
                .iter()
                .map(|f| (f.ty, f.offset))
                .collect()
        } else {
            Vec::new()
        })
    }

    // Copy just the fields into a fresh value, including the fields of
    // nested records. Rust permits a clone to leave any padding unwritten.
    fn clone_fields(&mut self, value: Expr) -> Result<Expr> {
        let fields = self.derived_fields(value.ty)?;
        if fields.is_empty() {
            return Ok(value);
        }
        let mut items = Vec::with_capacity(fields.len());
        for (ty, offset) in fields {
            items.push((offset, self.clone_fields(member(&value, ty, offset)?)?));
        }
        Ok(self.aggregate(value.loc, value.ty, items))
    }

    pub(super) fn clone_record(&mut self, value: Expr) -> Result<Expr> {
        let (save, mut read) = self.save("<clone source>", value);
        if memory::is_ref(self.prog, read.ty) {
            read = self.load_pointee(read.loc, self.prog.pointee(read.ty).unwrap(), read);
        }
        Ok(sequence(save, self.clone_fields(read)?))
    }

    /// Each nested field invokes its own Default. Build a fresh aggregate
    /// in declaration order so padding remains unspecified and a custom
    /// field initializer can run exactly once, even on an empty input.
    pub(super) fn default_value(&mut self, loc: Loc, ty: TypeId) -> Result<Expr> {
        self.core_paths = true;
        self.default_field(loc, ty, &mut 128, 0)
    }

    fn default_field(&mut self, loc: Loc, ty: TypeId, budget: &mut usize, depth: usize) -> Result<Expr> {
        if *budget == 0 || depth > 32 {
            return Err("Rust Default expansion limit".into());
        }
        *budget -= 1;
        if expr::integer(ty) || matches!(ty, BOOL | RUST_CHAR | FLOAT | DOUBLE) {
            return Ok(expr(loc, ty, EK::Const(0)));
        }
        if self.names.types.is_wide(ty) {
            return Ok(self.wide_constant(loc, ty, 0));
        }
        if let Some(inner) = option::payload(self.prog, ty) {
            return self.make_option(loc, inner, None);
        }
        if self.prog.types.get(ty as usize).is_none() || drops::needs_drop(self.prog, &self.names, ty) {
            return Err("unsupported Rust Default type".into());
        }
        if let Some(pointee) = self.prog.pointee(ty)
            && !matches!(self.prog.ty(pointee), Type::Func(_))
            && !memory::is_ref(self.prog, ty)
            && ty != self.names.types.context_ref
        {
            return Ok(expr(loc, ty, EK::Const(0)));
        }
        if let Some((_, count)) = memory::fixed(self.prog, ty) {
            if !(1..=32).contains(&count) {
                return Err("unsupported Rust array Default length".into());
            }
        } else if types::is_tuple(self.prog, ty) {
            if self.derived_fields(ty)?.len() > 12 {
                return Err("unsupported Rust tuple Default length".into());
            }
        } else if self.names.derives(ty, DEFAULT) {
            let path = self.names.item_path(Some(ty), Some(DEFAULT), self.module, "default");
            if let Some(&bits) = self.names.types.enum_defaults.get(&ty)
                && self.names.derived_defaults.contains_key(&path)
            {
                return Ok(expr(loc, ty, EK::Const(bits)));
            }
            if !self.names.derived_defaults.contains_key(&path) {
                // A handwritten impl has a real function body. Its return
                // type and calling convention must both be readable.
                let (id, ft) = self
                    .functions
                    .get(&path)
                    .ok_or("unknown Rust Default implementation")?
                    .clone();
                if !ft.params.is_empty() || ft.ret != ty || self.prog.funcs[id as usize].unsupported.is_some() {
                    return Err("unsupported Rust Default implementation".into());
                }
                return Ok(self.call(loc, id, ft, Vec::new()));
            }
        } else {
            return Err("unresolved Rust Default implementation".into());
        }
        let fields = self.derived_fields(ty)?;
        if fields.is_empty() {
            return Err("unsupported Rust Default record".into());
        }
        let mut items = Vec::with_capacity(fields.len());
        for (field, offset) in fields {
            items.push((offset, self.default_field(loc, field, budget, depth + 1)?));
        }
        Ok(self.aggregate(loc, ty, items))
    }

    pub(super) fn derived_body(&mut self, kind: GeneratedBody, loc: Loc) -> Result<Stmt> {
        let index = match kind {
            GeneratedBody::Default => {
                let value = self.default_value(loc, self.ret)?;
                return Ok(Stmt {
                    kind: SK::Return(Some(value)),
                    loc,
                });
            }
            GeneratedBody::Clone => 0,
            GeneratedBody::CloneFrom => 1,
        };
        let reference = self.locals[0].ty;
        let owner = self.prog.pointee(reference).ok_or("expected Rust clone receiver")?;
        let argument = |id| expr(loc, reference, EK::Load(Box::new(expr(loc, reference, EK::Local(id)))));
        let source = self.load_pointee(loc, owner, argument(index));
        let value = self.clone_fields(source)?;
        let kind = if matches!(kind, GeneratedBody::CloneFrom) {
            let place = expr(loc, owner, EK::Deref(Box::new(argument(0))));
            SK::Expr(expr(loc, owner, EK::Assign(Box::new(place), Box::new(value))))
        } else {
            SK::Return(Some(value))
        };
        Ok(Stmt { kind, loc })
    }

    fn eq_fields(&mut self, a: Expr, b: Expr) -> Result<Expr> {
        // Rust derives use declaration order and short-circuit on the
        // first differing field. Padding is never an operand.
        let fields = self.derived_fields(a.ty)?;
        if fields.is_empty() {
            return self.binary("==", a, b);
        }
        let mut result = None;
        for (ty, offset) in fields {
            let test = self.eq_fields(member(&a, ty, offset)?, member(&b, ty, offset)?)?;
            result = Some(if let Some(first) = result {
                self.binary("&&", first, test)?
            } else {
                test
            });
        }
        result.ok_or_else(|| "empty Rust record".into())
    }
}
