//! Dynamic dispatch through a borrowed local trait. The object carries
//! the data address and a vtable address. Compare an indirect call loaded
//! from the assumed slot, without guessing a concrete implementation.

use super::{block_expr::sequence, expr::expr, *};
use std::collections::{BTreeMap, HashSet};

const OBJECT: &str = "<Rust trait object reference>";
const HEADER_WORDS: u32 = 3;

type Slots = HashMap<String, (u32, Arc<FuncType>)>;

#[derive(Clone, Default)]
pub(super) struct Objects {
    types: HashMap<String, TypeId>,
    methods: HashMap<TypeId, Slots>,
    ambiguous: HashSet<String>,
}

pub(super) fn is_object(p: &Program, ty: TypeId) -> bool {
    matches!(p.types.get(ty as usize), Some(Type::Record(id)) if p.records[*id as usize].name.as_deref() == Some(OBJECT))
}

fn word(c: &mut Cursor<'_>, names: &Names, module: &str) -> Result<TypeId> {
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

fn method(c: &mut Cursor<'_>, names: &Names, module: &str, receiver: TypeId) -> Result<Option<Entry>> {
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
        params.push(word(&mut args, names, module)?);
    }
    args.done()?;
    let ret = if c.eat("->") { word(c, names, module)? } else { VOID };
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

struct Interface {
    parents: Vec<String>,
    methods: Vec<Entry>,
}

fn interface(
    mut head: Cursor<'_>,
    mut body: Cursor<'_>,
    names: &Names,
    module: &str,
    receiver: TypeId,
) -> Result<Interface> {
    let mut parents = Vec::new();
    if head.eat(":") {
        loop {
            parents.push(methods::qualified(&mut head, names, module)?);
            if !head.eat("+") || head.t.is_empty() {
                break;
            }
        }
    }
    head.done()?;
    let mut methods = Vec::new();
    while !body.t.is_empty() {
        body.skip_lints()?;
        let (mut header, _) = body.item()?;
        if let Some(entry) = method(&mut header, names, module, receiver)? {
            methods.push(entry);
        }
    }
    Ok(Interface { parents, methods })
}

#[derive(Default)]
struct Layout<'a> {
    visited: HashMap<&'a str, bool>,
    slots: Slots,
    words: u32,
}

impl<'a> Layout<'a> {
    // rustc emits parents before children and visits each trait once. A
    // trait entered before any methods have been emitted shares the vtable
    // prefix. Other nonempty traits get an extra pointer for upcasting.
    fn append(&mut self, traits: &'a BTreeMap<String, Interface>, path: &'a str) -> Option<bool> {
        if let Some(&nonempty) = self.visited.get(path) {
            return Some(nonempty);
        }
        let item = traits.get(path)?;
        let secondary = self.words != 0;
        let mut nonempty = !item.methods.is_empty();
        for parent in &item.parents {
            // An inherited method counts even if a sibling already
            // contributed its slot. A truly empty trait needs no pointer.
            nonempty |= self.append(traits, parent)?;
        }
        for entry in &item.methods {
            if let Entry::Borrowed(name, signature) = entry {
                self.slots
                    .insert(name.clone(), (HEADER_WORDS + self.words, signature.clone()));
            }
            self.words += 1;
        }
        if secondary && nonempty {
            self.words += 1;
        }
        self.visited.insert(path, nonempty);
        Some(nonempty)
    }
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
            && let Ok(item) = interface(head, body, &krate.names, &d.module, receiver)
        {
            traits.insert(path, item);
        }
    }
    for path in traits.keys() {
        let mut layout = Layout::default();
        if layout.append(&traits, path).is_none() || layout.slots.is_empty() {
            continue;
        }
        let ty = types::layout(
            prog,
            OBJECT.into(),
            vec![("data".into(), receiver), ("vtable".into(), table)],
        )?;
        krate.names.objects.types.insert(path.clone(), ty);
        krate.names.objects.methods.insert(ty, layout.slots);
    }
    Ok(())
}

impl Tokens<'_, '_> {
    pub(super) fn dyn_type(&mut self, names: &Names, module: &str) -> Result<TypeId> {
        let path = methods::qualified(self, names, module)?;
        names
            .objects
            .types
            .get(&path)
            .copied()
            .ok_or_else(|| format!("unsupported Rust trait object '{path}'"))
    }
}

impl<'a> Parser<'_, 'a> {
    pub(super) fn dynamic_call(
        &mut self,
        object: Expr,
        name: &str,
        mut args: Cursor<'a>,
        depth: usize,
    ) -> Result<Expr> {
        let loc = object.loc;
        let Some((index, ft)) = self
            .names
            .objects
            .methods
            .get(&object.ty)
            .and_then(|m| m.get(name))
            .cloned()
        else {
            return Err(format!("unknown Rust vtable method '{name}'"));
        };
        // Imports of complete local object traits cannot introduce an
        // unseen candidate. All of their names went through collect above.
        if self.names.objects.ambiguous.contains(name)
            || self
                .names
                .may_import_trait_except(self.module, |path| self.names.objects.types.contains_key(path))
        {
            return Err("ambiguous Rust trait object method resolution".into());
        }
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
