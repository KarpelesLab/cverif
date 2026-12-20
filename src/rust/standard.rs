//! Explicit sources for supported standard-library definitions. Resolve
//! their defining modules independently of the application's item names.
use super::*;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Sources {
    pub drop_path: PathBuf,
    pub drop_text: Arc<str>,
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

// Follow only unconditional module declarations. In particular neither a
// macro body nor a path attribute can redirect the lookup to a different file.
fn module(path: &Path, name: &str, public: bool) -> Result<()> {
    let text = read(path)?;
    let tokens = lex::lex(&text)?;
    let mut c = cfg::cursor(&tokens);
    let invalid = || format!("{}: expected one plain mod {name} declaration", path.display());
    let mut found = false;
    while !c.t.is_empty() {
        let mut attributed = false;
        while c.eat("#") {
            attributed |= !c.eat("!");
            c.group("[")?;
        }
        if c.t.is_empty() {
            break;
        }
        let (mut head, body) = c.item()?;
        let visible = head.eat("pub");
        if head.eat("mod") && head.eat(name) {
            if found || attributed || visible != public || !head.t.is_empty() || body.is_some() {
                return Err(invalid());
            }
            found = true;
        }
    }
    found.then_some(()).ok_or_else(invalid)
}

impl Options {
    /// Read supported standard-library definitions from the matching
    /// rust-src library directory. Currently reads core::ops::drop::Drop.
    pub fn set_rust_src(&mut self, library: &Path) -> Result<()> {
        if self.rust_src.is_some() {
            return Err("duplicate Rust standard-library source".into());
        }
        let root = library.join("core/src");
        module(&root.join("lib.rs"), "ops", true)?;
        module(&root.join("ops/mod.rs"), "drop", false)?;
        let drop_path = root.join("ops/drop.rs");
        let drop_text = read(&drop_path)?;
        let tokens = lex::lex(&drop_text)?;
        definition(cfg::cursor(&tokens)).map_err(|e| format!("{}: {e}", drop_path.display()))?;
        self.rust_src = Some(Sources {
            drop_path,
            drop_text: drop_text.into(),
        });
        Ok(())
    }
}

fn stability(c: &mut Cursor<'_>) -> Result<()> {
    while c.eat("#") {
        let mut attr = c.group("[")?;
        if !matches!(
            attr.next()?,
            "stable" | "unstable" | "rustc_const_unstable" | "rustc_default_body_unstable"
        ) {
            return Err("unsupported attribute on Rust Drop definition".into());
        }
        attr.group("(")?;
        attr.done()?;
    }
    Ok(())
}

fn expect(c: &mut Cursor<'_>, words: &[&str]) -> Result<()> {
    for word in words {
        c.expect(word)?;
    }
    Ok(())
}

/// The application's impl overrides drop. Only bind the separately
/// emitted default pin_drop if its *source* has the empty body and exact
/// pinned receiver supported here. Reject new attributes and other items.
fn definition(mut src: Cursor<'_>) -> Result<(Loc, Cursor<'_>)> {
    expect(
        &mut src,
        &[
            "use", "crate", "::", "pin", "::", "Pin", ";", "#", "[", "lang", "=", "\"drop\"", "]",
        ],
    )?;
    stability(&mut src)?;
    src.expect("pub")?;
    src.eat("const");
    expect(&mut src, &["trait", "Drop"])?;
    let mut members = src.group("{")?;
    src.done()?;
    stability(&mut members)?;
    expect(&mut members, &["fn", "drop", "(", "&", "mut", "self", ")"])?;
    if !members.eat(";") {
        members.group("{")?;
    }
    stability(&mut members)?;
    let loc = members.loc();
    expect(
        &mut members,
        &[
            "fn", "pin_drop", "(", "self", ":", "Pin", "<", "&", "mut", "Self", ">", ")",
        ],
    )?;
    let body = members.group("{")?;
    members.done()?;
    body.done()?;
    Ok((loc, body))
}

pub(super) fn install<'a>(
    prog: &mut Program,
    krate: &mut Crate<'a>,
    path: &Path,
    tokens: &'a [Token<'a>],
) -> Result<()> {
    if krate.names.destructors.is_empty() {
        return Ok(());
    }
    // drops::owners already resolved unqualified and qualified Drop
    // impls in the application's scope. The default's own names belong
    // to the separate core crate, even under extern crate core as std.
    if krate.name == "core" {
        return Err("ambiguous Rust core crate for Drop::pin_drop".into());
    }
    let path = path.display().to_string();
    let index = prog.files.iter().position(|p| p == &path).unwrap_or_else(|| {
        prog.files.push(path);
        prog.files.len() - 1
    });
    let file = u16::try_from(index)
        .ok()
        .filter(|&id| id < u16::MAX)
        .ok_or("too many source files")?;
    let (loc, body) = definition(Cursor::new(tokens, file))?;
    let mut owners = krate
        .names
        .destructors
        .iter()
        .filter_map(|(&owner, path)| path.as_ref().map(|_| owner))
        .collect::<Vec<_>>();
    owners.sort_unstable();
    for owner in owners {
        let name = "pin_drop";
        let item = krate.names.item_path(Some(owner), Some(drops::TRAIT), "", name);
        let mut f = declaration(format!("{}::{item}", krate.name).into(), loc);
        // Pin<&mut Self> is transparent over its thin reference. The body
        // cannot inspect or move the pinned object.
        let receiver = memory::reference(prog, owner);
        f.unsupported = krate.names.types.require_borrow(prog, owner).err();
        f.locals.push(Local {
            name: "self".into(),
            ty: receiver,
        });
        f.nparams = 1;
        Arc::make_mut(&mut f.ty).params.push(receiver);
        f.body = Some(Body::default());
        let id = prog.funcs.len() as u32;
        let ty = f.ty.clone();
        prog.funcs.push(f);
        register_function(prog, id, Abi::Native, true, true, Signature::default());
        let assumptions = prog.rust.get_mut(&id).unwrap();
        assumptions.core_paths = true;
        assumptions.pin_drop = true;
        krate.items.push(Item {
            bindings: vec![],
            trait_default: true,
            owner: Some(owner),
            interface: Some(drops::TRAIT.into()),
            module: String::new(),
            name,
            id,
            ty,
            body: Some(body),
        });
    }
    Ok(())
}
