//! Built-in derives on local records. Expand only the standard definitions,
//! with known semantics for every field. A manual implementation on a
//! nested type can run arbitrary code, even when the field is Copy.

use super::{block_expr::sequence, expr::expr, *};

pub(super) const PARTIAL_EQ: &str = "core::cmp::PartialEq";
pub(super) const CLONE: &str = "core::clone::Clone";
const EQ: &str = "core::cmp::Eq";
const COPY: &str = "core::marker::Copy";

pub(super) fn standard(path: &str) -> bool {
    matches!(path, PARTIAL_EQ | EQ | CLONE | COPY)
}

fn canonical(item: &str) -> Option<&'static str> {
    Some(match item {
        "cmp::PartialEq" => PARTIAL_EQ,
        "cmp::Eq" => EQ,
        "clone::Clone" => CLONE,
        "marker::Copy" => COPY,
        _ => return None,
    })
}

impl Names {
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
            "Clone" => CLONE,
            "Copy" => COPY,
            _ => return None,
        })
    }

    pub(super) fn derive_path(&self, module: &str, spelling: &str, path: String) -> String {
        if let Some((interface, name @ ("eq" | "ne" | "clone" | "clone_from"))) = path.rsplit_once("::")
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
pub(super) enum CloneBody {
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

pub(super) fn definitions(prog: &Program, krate: &mut Crate<'_>) -> Result<Vec<Definition>> {
    let names = &mut krate.names;
    let mut records = Vec::new();
    let mut candidates = HashMap::new();
    for d in &krate.decls {
        if d.export.derives.is_empty() {
            continue;
        }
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
                let path = names.resolve(&d.module, spelling)?;
                if !names.standard_item(&path).is_some_and(|item| {
                    item.rsplit("::").next() == Some(name)
                        && (canonical(item).is_some()
                            || matches!(
                                item,
                                "hash::Hash" | "fmt::Debug" | "default::Default" | "cmp::Ord" | "cmp::PartialOrd"
                            ))
                }) {
                    return Err(format!("unresolved Rust derive import '{spelling}'"));
                }
            }
        }
        let mut head = d.head;
        if !head.eat("struct") || d.export.unsupported.is_some() || names.core_shadowed {
            continue;
        }
        let path = modules::join(&d.module, head.ident()?);
        let owners = names.types.named.get(&path).copied().into_iter().chain(
            names
                .types
                .instances
                .get(&path)
                .into_iter()
                .flatten()
                .map(|(_, ty)| *ty),
        );
        for owner in owners.filter(|&ty| names.types.is_struct(ty)) {
            records.push((owner, &d.module, d.loc));
            candidates.insert(owner, traits.clone());
        }
    }
    let mut definitions = Vec::new();
    for (owner, module, loc) in records {
        let derives = &candidates[&owner];
        for (name, interface, source, marker, child) in [
            ("PartialEq", PARTIAL_EQ, EQUALITY, "Eq", EQ),
            ("Clone", CLONE, CLONING, "Copy", COPY),
        ] {
            if !derives.contains(&name)
                || (name == "Clone" && names.destructors.contains_key(&owner))
                || !supported(prog, &candidates, owner, name, &mut 128, 0)
            {
                continue;
            }
            let interfaces = names.interfaces.entry(owner).or_default();
            interfaces.push(interface.into());
            names.associated.supertraits.insert(interface.into(), Vec::new());
            if derives.contains(&marker) {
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
            krate
                .names
                .method_candidates
                .insert(krate.names.item_path(owner, Some(d.interface), &d.module, name));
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
                    derived_clone: match name {
                        "clone" => Some(CloneBody::Clone),
                        "clone_from" => Some(CloneBody::CloneFrom),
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
        self.names.derives(owner, PARTIAL_EQ)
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
        } else if self.names.types.is_struct(ty) {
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
        let (save, read) = self.save("<clone source>", value);
        Ok(sequence(save, self.clone_fields(read)?))
    }

    pub(super) fn derived_clone_body(&mut self, kind: CloneBody, loc: Loc) -> Result<Stmt> {
        let reference = self.locals[0].ty;
        let owner = self.prog.pointee(reference).ok_or("expected Rust clone receiver")?;
        let argument = |id| expr(loc, reference, EK::Load(Box::new(expr(loc, reference, EK::Local(id)))));
        let index = match kind {
            CloneBody::Clone => 0,
            CloneBody::CloneFrom => 1,
        };
        let source = self.load_pointee(loc, owner, argument(index));
        let value = self.clone_fields(source)?;
        let kind = match kind {
            CloneBody::Clone => SK::Return(Some(value)),
            CloneBody::CloneFrom => {
                let place = expr(loc, owner, EK::Deref(Box::new(argument(0))));
                SK::Expr(expr(loc, owner, EK::Assign(Box::new(place), Box::new(value))))
            }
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
