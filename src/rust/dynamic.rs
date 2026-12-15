//! Dynamic dispatch through a borrowed local trait. The object carries
//! the data address and a vtable address. Compare an indirect call loaded
//! from the assumed slot, without guessing a concrete implementation.

use super::{block_expr::sequence, expr::expr, *};
use std::collections::{BTreeMap, BTreeSet, HashSet};

const OBJECT: &str = "<Rust trait object reference>";
const HEADER_WORDS: u32 = 3;
// Reordering type parameters across several parents can produce an
// exponential number of distinct instantiations in an acyclic hierarchy.
const MAX_TRAIT_INSTANCES: usize = 256;

#[derive(Clone)]
struct Slot {
    interface: String,
    index: u32,
    signature: Arc<FuncType>,
}

type Slots = HashMap<String, Vec<Slot>>;
// Preserve Rust identity even when usize and u32 have the same ABI.
// Only the positional arguments have a significant order.
#[derive(Clone, Default, Eq, Ord, PartialEq, PartialOrd)]
struct Bindings {
    args: Vec<String>,
    associated: BTreeMap<String, String>,
}

#[derive(Clone, Default)]
pub(super) struct Objects {
    types: HashMap<String, BTreeMap<Bindings, TypeId>>,
    methods: HashMap<TypeId, Slots>,
    ambiguous: HashSet<String>,
}

impl Objects {
    pub(super) fn contains_trait(&self, path: &str) -> bool {
        self.types.contains_key(methods::base(path))
    }

    // An unresolved owner can be `dyn Trait` or an alias for it. An
    // inherent method on &mut self can win over a vtable method on &self.
    pub(super) fn unresolved_inherent(&mut self, name: &str) {
        self.ambiguous.insert(name.into());
    }
}

pub(super) fn is_object(p: &Program, ty: TypeId) -> bool {
    matches!(p.types.get(ty as usize), Some(Type::Record(id)) if p.records[*id as usize].name.as_deref() == Some(OBJECT))
}

#[derive(Default)]
struct MethodTypes<'a> {
    params: HashMap<&'a str, TypeId>,
    associated: HashMap<&'a str, TypeId>,
}

fn word(c: &mut Cursor<'_>, names: &Names, module: &str, types: &MethodTypes<'_>) -> Result<TypeId> {
    if c.eat("Self") {
        c.expect("::")?;
        let item = c.ident()?;
        return types
            .associated
            .get(item)
            .copied()
            .ok_or_else(|| format!("unknown Rust trait object type 'Self::{item}'"));
    }
    if let Some(&ty) = types.params.get(c.peek()) {
        c.next()?;
        return Ok(ty);
    }
    if !types.params.is_empty() && c.peek() == "<" {
        // A projection such as <T as Trait>::Word cannot use a module
        // item named T in place of the trait's generic parameter.
        return Err("unsupported projection in a generic Rust trait object".into());
    }
    match c.scalar_type(names, module)? {
        ty @ (INT | UINT) => Ok(ty),
        _ => Err("unsupported Rust trait object method signature".into()),
    }
}

enum Entry {
    Borrowed(String, Arc<FuncType>),
    ByValue,
}

// A method with a Self: Sized requirement contributes no vtable entry,
// even when the receiver is &self or the method has generic arguments.
fn sized_only(mut c: Cursor<'_>, names: &Names, module: &str) -> Result<bool> {
    let Some(i) = c.t.iter().position(|t| t.text == "where") else {
        return Ok(false);
    };
    c.t = &c.t[i + 1..];
    c.expect("Self")?;
    c.expect(":")?;
    let bare = c.peek() == "Sized";
    let path = methods::qualified(&mut c, names, module)?;
    c.eat(",");
    c.done()?;
    if names.standard_item(&path) == Some("marker::Sized")
        || (bare
            && path == modules::join(module, "Sized")
            && !names.prelude_shadows.contains(&path)
            && !names.is_imported(&path))
    {
        return Ok(true);
    }
    Err("unknown Rust trait object method bound".into())
}

fn method(
    c: &mut Cursor<'_>,
    names: &Names,
    module: &str,
    receiver: TypeId,
    types: &MethodTypes<'_>,
) -> Result<Option<Entry>> {
    c.eat("unsafe");
    c.expect("fn")?;
    let method = c.ident()?.to_owned();
    if sized_only(*c, names, module)? {
        return Ok(None);
    }
    let mut args = c.group("(")?;
    let borrowed = args.eat("&");
    args.eat("mut");
    args.expect("self")?;
    let mut params = vec![receiver];
    while args.eat(",") && !args.t.is_empty() {
        args.ident()?;
        args.expect(":")?;
        params.push(word(&mut args, names, module, types)?);
    }
    args.done()?;
    let ret = if c.eat("->") {
        word(c, names, module, types)?
    } else {
        VOID
    };
    c.done()?;
    // By-value self occupies a slot but cannot be moved out of &dyn Trait.
    if !borrowed {
        return Ok(Some(Entry::ByValue));
    }
    let sig = FuncType {
        ret,
        params,
        proto: true,
        variadic: false,
        nonsecure: false,
    };
    Ok(Some(Entry::Borrowed(method, Arc::new(sig))))
}

struct Interface<'a> {
    module: String,
    params: Vec<generic::Param<'a>>,
    parents: Vec<(String, Vec<String>)>,
    associated: Vec<&'a str>,
    methods: Vec<Cursor<'a>>,
}

fn interface<'a>(mut head: Cursor<'a>, mut body: Cursor<'a>, names: &Names, module: &str) -> Result<Interface<'a>> {
    let params = if head.peek() == "<" {
        let params = generic::parameters(&mut head)?;
        if params.is_empty() || params.iter().any(|p| p.constant.is_some()) {
            return Err("expected type parameters on a Rust trait object".into());
        }
        params
    } else {
        Vec::new()
    };
    let mut parents = Vec::new();
    if head.eat(":") {
        loop {
            let path = methods::qualified(&mut head, names, module)?;
            let args = if head.peek() == "<" {
                impls::arguments(&mut head, false)?
            } else {
                Vec::new()
            };
            parents.push((path, args));
            if !head.eat("+") || head.t.is_empty() {
                break;
            }
        }
    }
    head.done()?;
    let mut methods = Vec::new();
    let mut associated = Vec::new();
    while !body.t.is_empty() {
        body.skip_lints()?;
        let (mut header, block) = body.item()?;
        if header.eat("type") && block.is_none() {
            associated.push(header.ident()?);
            header.done()?;
        } else {
            methods.push(header);
        }
    }
    Ok(Interface {
        module: module.into(),
        params,
        parents,
        associated,
        methods,
    })
}

struct Visit<'a> {
    nonempty: bool,
    associated: HashMap<&'a str, TypeId>,
}

#[derive(Default)]
struct Layout<'a> {
    visited: HashMap<String, Visit<'a>>,
    associated: HashSet<&'a str>,
    slots: Slots,
    words: u32,
}

impl<'a> Layout<'a> {
    // rustc emits parents before children and visits each instance once. A
    // trait entered before any methods have been emitted shares the vtable
    // prefix. Other nonempty traits get an extra pointer for upcasting.
    fn append(
        &mut self,
        traits: &'a BTreeMap<String, Interface<'a>>,
        path: &'a str,
        names: &Names,
        receiver: TypeId,
        args: &[String],
        associated: &BTreeMap<String, String>,
    ) -> Option<&Visit<'a>> {
        // A diamond shares slots only for the same instantiation. Use
        // the same canonical name as an explicit Trait::<T> call.
        let interface = if args.is_empty() {
            path.to_owned()
        } else {
            format!("{path}<{}>", args.join(","))
        };
        if self.visited.contains_key(&interface) {
            return self.visited.get(&interface);
        }
        let item = traits.get(path)?;
        if item.params.len() != args.len() {
            return None;
        }
        let mut types = MethodTypes::default();
        for (p, arg) in item.params.iter().zip(args) {
            let ty = primitive(arg)?;
            bounds::interfaces(p.declaration, names, &item.module, p.name, ty).ok()?;
            types.params.insert(p.name, ty);
        }
        let secondary = self.words != 0;
        let mut nonempty = false;
        for (parent, raw) in &item.parents {
            // Fixed arguments use the declaring module, while a bare
            // parameter takes precedence over a same-named local alias.
            let parent_args = raw
                .iter()
                .map(|arg| {
                    if let Some(i) = item.params.iter().position(|p| p.name == arg) {
                        Some(args[i].clone())
                    } else {
                        word_argument(names, &item.module, arg)
                    }
                })
                .collect::<Option<Vec<_>>>()?;
            // An inherited method counts even if a sibling already
            // contributed its slot. A truly empty trait needs no pointer.
            let inherited = self.append(traits, parent, names, receiver, &parent_args, associated)?;
            nonempty |= inherited.nonempty;
            types.associated.extend(inherited.associated.iter());
        }
        if self.visited.len() >= MAX_TRAIT_INSTANCES {
            return None;
        }
        // Only an item's own declarations and its ancestors are visible
        // to its methods. A diamond visits the shared declaration once.
        // Two distinct declarations with the same name are ambiguous.
        for &name in &item.associated {
            if !self.associated.insert(name) {
                return None;
            }
            types.associated.insert(name, primitive(associated.get(name)?)?);
        }
        for mut header in item.methods.iter().copied() {
            let Some(entry) = method(&mut header, names, &item.module, receiver, &types).ok()? else {
                continue;
            };
            nonempty = true;
            if let Entry::Borrowed(name, signature) = entry {
                self.slots.entry(name).or_default().push(Slot {
                    interface: interface.clone(),
                    index: HEADER_WORDS + self.words,
                    signature,
                });
            }
            self.words += 1;
        }
        if secondary && nonempty {
            self.words += 1;
        }
        Some(self.visited.entry(interface).or_insert(Visit {
            nonempty,
            associated: types.associated,
        }))
    }
}

fn word_argument(names: &Names, module: &str, raw: &str) -> Option<String> {
    let spelling = names.primitive_name(module, raw)?;
    matches!(primitive(spelling), Some(INT | UINT)).then(|| spelling.to_owned())
}

fn object(c: &mut Tokens<'_, '_>, names: &Names, module: &str) -> Result<(String, Bindings)> {
    let path = methods::qualified(c, names, module)?;
    let mut bindings = Bindings::default();
    if c.peek() == "<" {
        for arg in impls::positional(c)? {
            bindings
                .args
                .push(word_argument(names, module, &arg).ok_or("expected a Rust trait object word argument")?);
        }
        while !c.eat(">") {
            let item = c.ident()?;
            c.expect("=")?;
            let before = c.t;
            let ty = c.scalar_type(names, module)?;
            let target = Cursor::new(&before[..before.len() - c.t.len()], c.file);
            let spelling = associated::primitive_target(names, module, target)
                .filter(|name| matches!(ty, INT | UINT) && primitive(name) == Some(ty))
                .ok_or("expected a word-sized integer in a Rust trait object")?;
            if bindings.associated.insert(item.to_owned(), spelling).is_some() {
                return Err(format!("duplicate Rust trait object type '{item}'"));
            }
            if !c.eat(",") {
                c.expect(">")?;
                break;
            }
        }
    }
    Ok((path, bindings))
}

// Install only combinations written in the source. Reparse at the use
// site so an unsupported binding cannot select a different specialization.
fn requests(krate: &Crate<'_>) -> BTreeMap<String, BTreeSet<Bindings>> {
    let mut requested = BTreeMap::<String, BTreeSet<Bindings>>::new();
    for d in &krate.decls {
        for src in [Some(d.head), d.body].into_iter().flatten() {
            for (i, token) in src.t.iter().enumerate() {
                if token.text == "dyn" {
                    let mut c = Cursor::new(&src.t[i + 1..], src.file);
                    if let Ok((path, bindings)) = object(&mut c, &krate.names, &d.module) {
                        requested.entry(path).or_default().insert(bindings);
                    }
                }
            }
        }
    }
    requested
}

pub(super) fn collect(prog: &mut Program, krate: &mut Crate<'_>) -> Result<()> {
    let mut seen = HashSet::new();
    let mut traits = BTreeMap::new();
    let receiver = prog.ptr_to(UCHAR);
    let table = prog.ptr_to(UINT);
    for d in &krate.decls {
        let mut head = d.head;
        head.eat("unsafe");
        if !head.eat("trait") {
            continue;
        }
        let Some(body) = d.body else { continue };
        for tokens in body.t.windows(2) {
            if tokens[0].text == "fn" {
                let name = tokens[1].text.strip_prefix("r#").unwrap_or(tokens[1].text);
                if !seen.insert(name) {
                    krate.names.objects.ambiguous.insert(name.to_owned());
                }
            }
        }
        let Ok(name) = head.ident() else { continue };
        let path = modules::join(&d.module, name);
        // complete_traits already excluded cycles, excessive depth,
        // conditionally selected members and unknown supertraits.
        if krate.names.associated.complete_traits.contains(&path)
            && let Ok(item) = interface(head, body, &krate.names, &d.module)
        {
            traits.insert(path, item);
        }
    }
    let mut requested = if traits
        .values()
        .any(|item| !item.params.is_empty() || !item.associated.is_empty())
    {
        requests(krate)
    } else {
        BTreeMap::new()
    };
    for path in traits.keys() {
        let instances = requested.entry(path.clone()).or_default();
        instances.insert(Bindings::default());
        for bindings in instances.iter() {
            let mut layout = Layout::default();
            if layout
                .append(
                    &traits,
                    path,
                    &krate.names,
                    receiver,
                    &bindings.args,
                    &bindings.associated,
                )
                .is_none()
                || layout.associated.len() != bindings.associated.len()
                || layout.slots.is_empty()
            {
                continue;
            }
            let ty = types::layout(
                prog,
                OBJECT.into(),
                vec![("data".into(), receiver), ("vtable".into(), table)],
            )?;
            let objects = &mut krate.names.objects;
            // A local ancestor imported by name is a known candidate
            // even if only the child appears as an object type.
            for ancestor in layout.visited.keys() {
                objects.types.entry(methods::base(ancestor).into()).or_default();
            }
            objects
                .types
                .entry(path.clone())
                .or_default()
                .insert(bindings.clone(), ty);
            objects.methods.insert(ty, layout.slots);
        }
    }
    Ok(())
}

impl Tokens<'_, '_> {
    pub(super) fn dyn_type(&mut self, names: &Names, module: &str) -> Result<TypeId> {
        let (path, bindings) = object(self, names, module)?;
        names
            .objects
            .types
            .get(&path)
            .and_then(|instances| instances.get(&bindings))
            .copied()
            .ok_or_else(|| format!("unsupported Rust trait object '{path}'"))
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn qualified_dynamic_call(&mut self, c: &mut Cursor<'a>, depth: usize) -> Result<Expr> {
        c.expect("<")?;
        c.expect("dyn")?;
        let ty = c.dyn_type(&self.names, self.module)?;
        c.expect("as")?;
        let path = methods::qualified(c, &self.names, self.module)?;
        let interface = methods::application(c, &self.names, self.module, path, true)?;
        c.expect("::")?;
        let name = c.ident()?;
        let mut args = c.group("(")?;
        let object = self.parse_expr(&mut args, 1, depth + 1)?;
        if !args.eat(",") {
            args.done()?;
        }
        // An upcast can replace the vtable pointer. Only use the
        // receiver's original slots when the object type is unchanged.
        if object.ty != ty {
            return Err("unsupported Rust trait object coercion".into());
        }
        self.dynamic_call(object, Some(&interface), name, args, depth)
    }

    pub(super) fn dynamic_call(
        &mut self,
        object: Expr,
        interface: Option<&str>,
        name: &str,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let loc = object.loc;
        // A qualified call selects the declaring trait and its exact
        // arguments. Inferring a missing generic argument could choose
        // a blanket impl instead of the corresponding vtable method.
        let mut candidates = self
            .names
            .objects
            .methods
            .get(&object.ty)
            .and_then(|m| m.get(name))
            .into_iter()
            .flatten()
            .filter(|slot| interface.is_none_or(|path| slot.interface == path));
        let Some(slot) = candidates.next() else {
            return Err(format!("unknown Rust vtable method '{name}'"));
        };
        // Imports of complete local object traits cannot introduce an
        // unseen candidate. All of their names went through collect above.
        if candidates.next().is_some()
            || interface.is_none()
                && (self.names.objects.ambiguous.contains(name)
                    || self
                        .names
                        .may_import_trait_except(self.module, |path| self.names.objects.types.contains_key(path)))
        {
            return Err("ambiguous Rust trait object method resolution".into());
        }
        let (index, ft) = (slot.index, slot.signature.clone());
        let (save, read) = self.save("<receiver>", object);
        let EK::Load(place) = read.kind else { unreachable!() };
        let member = |ty, off| {
            let lv = expr(loc, ty, EK::Member(place.clone(), off));
            expr(loc, ty, EK::Load(Box::new(lv)))
        };
        let mut values = vec![member(ft.params[0], 0)];
        for (i, &ty) in ft.params[1..].iter().enumerate() {
            if i > 0 {
                args.expect(",")?;
            }
            let arg = self.parse_expr(&mut args, 1, depth + 1)?;
            values.push(self.resolve(arg, ty)?);
        }
        args.eat(",");
        args.done()?;
        self.prog.strict_aliasing_off = true;
        let table = member(self.prog.ptr_to(UINT), 4);
        let index = expr(loc, UINT, EK::Const(u64::from(index)));
        let slot = self.offset(loc, table, index, 4);
        let raw = expr(loc, UINT, EK::Deref(Box::new(slot)));
        let target = expr(loc, UINT, EK::Load(Box::new(raw)));
        let ty = self.prog.intern(Type::Func(ft.clone()));
        let ptr = expr::cast(target, self.prog.ptr_to(ty));
        let call = self.ordered_call(loc, ft.ret, ptr, values);
        Ok(sequence(save, call))
    }
}
