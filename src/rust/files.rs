//! Freeze each crate's module sources before lowering bodies. C units may
//! need several readings, each of which must see the same Rust files.

use super::{Cursor, Options, Result, Token, cfg, lex, macros, modules};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) struct Source {
    pub path: PathBuf,
    pub module: String,
    pub text: String,
}

impl Source {
    pub(crate) fn root(path: &Path, text: &str) -> Self {
        Self {
            path: path.into(),
            module: String::new(),
            text: text.into(),
        }
    }

    fn expand<'s>(
        &'s self,
        options: &Options,
        scope: macros::Scope<'s>,
        files: &macros::Sources<'s>,
    ) -> Result<macros::Expansion<'s>> {
        let tokens = cfg::select(lex::lex(&self.text)?, options)?;
        macros::expand(tokens, options, &self.module, scope, files)
    }
}

fn texts<'s>(sources: &'s [Source], libraries: Option<&'s super::Libraries>) -> macros::Sources<'s> {
    macros::Sources::new(
        sources.iter().map(|s| (s.module.as_str(), s.text.as_str())).collect(),
        libraries,
    )
}

/// The loader orders parents before children. Keep inherited definitions
/// as tokens borrowing the original file, without synthesizing Rust text.
pub(super) fn tokens<'s>(
    sources: &'s [Source],
    opts: &Options,
    libraries: &'s super::Libraries,
) -> Result<(Vec<Vec<Token<'s>>>, macros::Exports, macros::Calls)> {
    let mut files = texts(sources, Some(libraries));
    let raw = sources
        .iter()
        .map(|source| cfg::select(lex::lex(&source.text)?, opts))
        .collect::<Result<Vec<_>>>()?;
    files.index(sources, &raw, opts)?;
    let mut calls = macros::Calls::default();
    let mut exports = macros::Exports::new();
    let mut scopes = HashMap::new();
    let mut tokens = Vec::with_capacity(sources.len());
    for (source, selected) in sources.iter().zip(raw) {
        let inherited = scopes.remove(&source.module).unwrap_or_default();
        let expansion = macros::expand(selected, opts, &source.module, inherited, &files)?;
        calls.extend(expansion.calls);
        if let Some(module) = expansion.missing {
            return Err(format!("external macro module '{module}' needs a source file"));
        }
        for (name, body) in expansion.exports {
            if exports.insert(name.clone(), body).is_some() {
                return Err(format!("duplicate exported Rust macro '{name}'"));
            }
        }
        tokens.push(expansion.tokens);
        scopes.extend(expansion.children);
    }
    Ok((tokens, exports, calls))
}

pub(crate) type Inputs = HashMap<PathBuf, Result<Arc<Vec<Source>>>>;

/// A directory supplies both crate roots and modules. Descendants of
/// another supplied crate are read through that crate only. In particular
/// `math.rs` is not also read as an unrelated crate named `math`.
pub(crate) fn prepare(paths: &[PathBuf], opts: &crate::c::Options) -> (Vec<PathBuf>, Inputs) {
    let mut inputs = Inputs::new();
    let mut nested = HashSet::new();
    for path in paths.iter().filter(|p| p.extension().is_some_and(|e| e == "rs")) {
        let mut loader = Loader {
            opts: opts.rust_options(path),
            loaded: 0,
            active: HashSet::new(),
        };
        let root = path.parent().unwrap_or(Path::new(""));
        let result = loader.read(path, "", root, 0, Vec::new()).map(|sources| {
            for source in sources.iter().skip(1) {
                if let Ok(file) = source.path.canonicalize() {
                    nested.insert(file);
                }
            }
            Arc::new(sources)
        });
        inputs.insert(path.clone(), result);
    }
    let mut paths = paths.to_vec();
    let ranks: HashMap<_, _> = opts
        .rust_targets
        .iter()
        .enumerate()
        .map(|(i, t)| (&t.path, i))
        .collect();
    if !nested.is_empty() {
        paths.retain(|path| {
            ranks.contains_key(path)
                || !inputs.contains_key(path)
                || !path.canonicalize().is_ok_and(|file| nested.contains(&file))
        });
    }
    if !ranks.is_empty() {
        // A library must be declared before a caller can use its paths.
        // Sort only Cargo inputs, preserving all other translation units.
        let mut cargo = paths
            .iter()
            .filter(|path| ranks.contains_key(*path))
            .cloned()
            .collect::<Vec<_>>();
        cargo.sort_by_key(|path| ranks[path]);
        for (slot, path) in paths.iter_mut().filter(|p| ranks.contains_key(&**p)).zip(cargo) {
            *slot = path;
        }
    }
    (paths, inputs)
}

struct Loader<'a> {
    opts: &'a Options,
    loaded: usize,
    active: HashSet<PathBuf>,
}

impl Loader<'_> {
    fn read(
        &mut self,
        path: &Path,
        module: &str,
        dir: &Path,
        depth: usize,
        scope: macros::Scope<'_>,
    ) -> Result<Vec<Source>> {
        let canonical = path.canonicalize().map_err(|e| format!("{}: {e}", path.display()))?;
        if !self.active.insert(canonical.clone()) {
            return Err(format!("cyclic Rust module at {}", path.display()));
        }
        self.loaded += 1;
        if self.loaded > u16::MAX as usize {
            return Err("too many Rust module files".into());
        }
        let source = Source {
            path: path.into(),
            module: module.to_owned(),
            text: std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?,
        };
        let attrs = path.parent().unwrap_or(Path::new(""));
        // A #[macro_use] file can define the next item, including another
        // external module. Freeze the prefix through that file, then expand
        // with its macros in scope. Each file is read only once.
        let mut prefix = Vec::new();
        let mut loaded = 0;
        loop {
            let mut expansion = source
                .expand(self.opts, scope.clone(), &texts(&prefix, None))
                .map_err(|e| format!("{}: {e}", path.display()))?;
            let mut children = Vec::new();
            scan(
                Cursor::new(&expansion.tokens, 0),
                module,
                dir,
                attrs,
                depth,
                &mut children,
            )
            .map_err(|e| format!("{}: {e}", path.display()))?;
            if let Some(needed) = &expansion.missing
                && (children.len() <= loaded || children.last().is_none_or(|child| &child.module != needed))
            {
                return Err(format!("unresolved Rust macro module '{needed}'"));
            }
            let mut next = Vec::new();
            for child in children.into_iter().skip(loaded) {
                let inherited = expansion.children.remove(&child.module).unwrap_or_default();
                next.extend(self.read(&child.path, &child.module, &child.dir, child.depth, inherited)?);
                loaded += 1;
            }
            let complete = expansion.missing.is_none();
            prefix.extend(next);
            if complete {
                break;
            }
        }
        self.active.remove(&canonical);
        prefix.insert(0, source);
        Ok(prefix)
    }
}

struct Child {
    module: String,
    path: PathBuf,
    dir: PathBuf,
    depth: usize,
}

/// A file `m.rs` looks for `mod n;` under `m/`, but resolves a literal
/// `#[path]` relative to the containing file. Inside an inline module
/// both use that module's directory. A file loaded with a path attribute
/// has the same lookup rule as `mod.rs` for its own children.
fn scan(
    mut src: Cursor<'_>,
    module: &str,
    dir: &Path,
    attrs: &Path,
    depth: usize,
    children: &mut Vec<Child>,
) -> Result<()> {
    if depth > 48 {
        return Err("Rust module nesting limit".into());
    }
    while !src.t.is_empty() {
        let export = src.attributes(module, &mut String::new())?;
        if src.t.is_empty() {
            break;
        }
        if src.eat("pub") && src.peek() == "(" {
            src.group("(")?;
        }
        let (mut head, body) = src.item()?;
        if !head.eat("mod") || export.unsupported.is_some() || export.symbol.is_some() {
            continue;
        }
        let name = head.ident()?;
        head.done()?;
        let module = modules::join(module, name);
        let custom = export.path.map(|p| attrs.join(p));
        let default = dir.join(name);
        if let Some(body) = body {
            let dir = custom.unwrap_or(default);
            scan(body, &module, &dir, &dir, depth + 1, children)?;
            continue;
        }
        let (path, dir) = if let Some(path) = custom {
            let dir = path.parent().ok_or("invalid Rust module path")?.to_owned();
            (path, dir)
        } else {
            let file = default.with_extension("rs");
            let index = default.join("mod.rs");
            let path = match (file.is_file(), index.is_file()) {
                (true, false) => file,
                (false, true) => index,
                (true, true) => {
                    return Err(format!(
                        "ambiguous Rust module '{module}', both {} and {} exist",
                        file.display(),
                        index.display()
                    ));
                }
                (false, false) => {
                    return Err(format!(
                        "missing Rust module '{module}', tried {} and {}",
                        file.display(),
                        index.display()
                    ));
                }
            };
            (path, default)
        };
        children.push(Child {
            module,
            path,
            dir,
            depth: depth + 1,
        });
    }
    Ok(())
}
