//! Freeze each crate's module sources before lowering bodies. C units may
//! need several readings, each of which must see the same Rust files.

use super::{Cursor, Options, Result, Token, cfg, lex, macros, modules};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

#[derive(Clone)]
pub(crate) struct Source {
    pub path: PathBuf,
    pub module: String,
    text: Arc<str>,
    dir: PathBuf,
    depth: usize,
    // The files this one names with `include!`, read with it.
    includes: Arc<macros::Included>,
}

impl Source {
    /// A text without a file of its own, which can include none.
    pub(crate) fn root(path: &Path, text: &str) -> Self {
        Self {
            path: path.into(),
            module: String::new(),
            text: text.into(),
            dir: path.parent().unwrap_or(Path::new("")).into(),
            depth: 0,
            includes: Arc::default(),
        }
    }

    fn read(path: &Path, module: &str, dir: &Path, depth: usize, opts: &Options) -> Result<Self> {
        let text: Arc<str> = std::fs::read_to_string(path)
            .map_err(|e| format!("{}: {e}", path.display()))?
            .into();
        let mut includes = macros::Included::new();
        macros::freeze(&text, path.parent().unwrap_or(Path::new("")), opts, &mut includes);
        Ok(Self {
            path: path.into(),
            module: module.to_owned(),
            text,
            dir: dir.into(),
            depth,
            includes: Arc::new(includes),
        })
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }

    /// The directory of the file, where its relative `include!` paths start.
    pub(super) fn directory(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new(""))
    }

    pub(super) fn includes(&self) -> &macros::Included {
        &self.includes
    }

    fn included_files(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.includes.keys().filter_map(|path| path.canonicalize().ok())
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

fn texts<'s>(
    sources: impl Iterator<Item = &'s Source>,
    libraries: Option<&'s super::Libraries>,
) -> macros::Sources<'s> {
    macros::Sources::new(sources, libraries)
}

/// The loader orders parents before children. Keep inherited definitions
/// as tokens borrowing the original file, without synthesizing Rust text.
pub(super) fn tokens<'s>(
    sources: &'s [Source],
    opts: &Options,
    libraries: &'s super::Libraries,
) -> Result<(Vec<Vec<Token<'s>>>, macros::Exports, macros::Calls)> {
    expand(sources, opts, libraries, false)
}

fn expand<'s>(
    sources: &'s [Source],
    opts: &Options,
    libraries: &'s super::Libraries,
    discovering: bool,
) -> Result<(Vec<Vec<Token<'s>>>, macros::Exports, macros::Calls)> {
    let mut files = texts(sources.iter(), Some(libraries));
    files.discovering = discovering;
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
        if !discovering && let Some(module) = expansion.missing {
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

/// Cargo's actual macro definitions become available during assembly, in
/// dependency order. Freeze any files they introduce before allocating
/// source IDs. Alternative C readings must reuse this exact file set.
pub(crate) struct CrateFiles {
    initial: Vec<Source>,
    expanded: Option<OnceLock<Result<Vec<Source>>>>,
}

impl CrateFiles {
    pub(crate) fn new(initial: Vec<Source>, deferred: bool) -> Self {
        Self {
            initial,
            expanded: deferred.then(OnceLock::new),
        }
    }

    pub(crate) fn complete(&self, opts: &Options, libraries: &super::Libraries) -> Result<&[Source]> {
        let Some(expanded) = &self.expanded else {
            return Ok(&self.initial);
        };
        expanded
            .get_or_init(|| discover(self.initial.clone(), opts, libraries))
            .as_ref()
            .map(Vec::as_slice)
            .map_err(Clone::clone)
    }
}

/// Expand from frozen text until every active external module has its
/// own source. A new file can in turn import a macro or use one inherited
/// from its parent. Never silently substitute a file for an earlier one.
fn discover(mut sources: Vec<Source>, opts: &Options, libraries: &super::Libraries) -> Result<Vec<Source>> {
    for _ in 0..=48 {
        let (expanded, _, _) = expand(&sources, opts, libraries, true)?;
        let known = sources
            .iter()
            .map(|file| (file.module.as_str(), file))
            .collect::<HashMap<_, _>>();
        let mut seen = HashSet::new();
        let mut next = Vec::new();
        for (source, tokens) in sources.iter().zip(&expanded) {
            let attrs = source.path.parent().unwrap_or(Path::new(""));
            let mut children = Vec::new();
            scan(
                Cursor::new(tokens, 0),
                &source.module,
                &source.dir,
                attrs,
                source.depth,
                &mut children,
            )
            .map_err(|e| format!("{}: {e}", source.path.display()))?;
            for child in children {
                if !seen.insert(child.module.clone()) {
                    return Err(format!("ambiguous Rust module '{}'", child.module));
                }
                if let Some(previous) = known.get(child.module.as_str()) {
                    if previous.path != child.path || previous.dir != child.dir {
                        return Err(format!(
                            "macro expansion changed the file for Rust module '{}'",
                            child.module
                        ));
                    }
                    continue;
                }
                if sources.len() + next.len() >= u16::MAX as usize {
                    return Err("too many Rust module files".into());
                }
                let canonical = child
                    .path
                    .canonicalize()
                    .map_err(|e| format!("{}: {e}", child.path.display()))?;
                let mut ancestor = child.module.as_str();
                while !ancestor.is_empty() {
                    ancestor = ancestor.rsplit_once("::").map_or("", |(parent, _)| parent);
                    if let Some(file) = known.get(ancestor)
                        && file.path.canonicalize().is_ok_and(|path| path == canonical)
                    {
                        return Err(format!("cyclic Rust module at {}", child.path.display()));
                    }
                }
                next.push(Source::read(&child.path, &child.module, &child.dir, child.depth, opts)?);
            }
        }
        if next.is_empty() {
            if seen.len() + 1 != sources.len() {
                return Err("macro expansion changed the Rust module tree".into());
            }
            return Ok(sources);
        }
        sources.extend(next);
    }
    Err("Rust module discovery limit".into())
}

pub(crate) type Inputs = HashMap<PathBuf, Result<Arc<CrateFiles>>>;

/// A directory supplies both crate roots and modules. Descendants of
/// another supplied crate are read through that crate only. In particular
/// `math.rs` is not also read as an unrelated crate named `math`.
pub(crate) fn prepare(
    paths: &[PathBuf],
    opts: &crate::c::Options,
    read_cargo: impl FnOnce(&[PathBuf], &Inputs),
) -> (Vec<PathBuf>, Inputs) {
    let mut inputs = Inputs::new();
    let mut nested = HashSet::new();
    let rust_options = opts.rust_options();
    for path in paths.iter().filter(|p| p.extension().is_some_and(|e| e == "rs")) {
        let mut loader = Loader {
            opts: rust_options(path),
            loaded: 0,
            deferred: false,
            active: HashSet::new(),
        };
        let root = path.parent().unwrap_or(Path::new(""));
        let result = loader.read(path, "", root, 0, Vec::new()).and_then(|mut sources| {
            // Without Cargo edges we already know every possible import.
            if loader.deferred && loader.opts.dependencies.is_empty() {
                sources = discover(sources, loader.opts, &super::Libraries::default())?;
                loader.deferred = false;
            }
            for source in sources.iter().skip(1) {
                if let Ok(file) = source.path.canonicalize() {
                    nested.insert(file);
                }
            }
            // A file one of them includes is part of this crate as well.
            nested.extend(sources.iter().flat_map(Source::included_files));
            Ok(Arc::new(CrateFiles::new(sources, loader.deferred)))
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
    // A directory supplied alongside Cargo may also list a file that
    // only a dependency macro can reveal as a child. Discover it before
    // trying to preprocess that file as a separate translation unit.
    if inputs.values().flatten().any(|files| files.expanded.is_some())
        && inputs
            .keys()
            .any(|path| !ranks.contains_key(path) && !path.canonicalize().is_ok_and(|file| nested.contains(&file)))
    {
        let roots = opts
            .rust_targets
            .iter()
            .filter(|target| inputs.contains_key(&target.path))
            .map(|target| target.path.clone())
            .collect::<Vec<_>>();
        read_cargo(&roots, &inputs);
        for files in inputs.values().flatten() {
            if let Some(Ok(sources)) = files.expanded.as_ref().and_then(OnceLock::get) {
                let found = &sources[files.initial.len()..];
                nested.extend(found.iter().filter_map(|f| f.path.canonicalize().ok()));
                nested.extend(found.iter().flat_map(Source::included_files));
            }
        }
    }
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
    deferred: bool,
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
        let source = Source::read(path, module, dir, depth, self.opts)?;
        let attrs = path.parent().unwrap_or(Path::new(""));
        // A #[macro_use] file can define the next item, including another
        // external module. Freeze the prefix through that file, then expand
        // with its macros in scope. Each file is read only once.
        let mut prefix = Vec::new();
        let mut loaded = 0;
        loop {
            let mut expansion = source
                .expand(
                    self.opts,
                    scope.clone(),
                    &texts(std::iter::once(&source).chain(&prefix), None),
                )
                .map_err(|e| format!("{}: {e}", path.display()))?;
            self.deferred |= expansion.deferred;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_assembly_reuses_generated_module_sources() {
        let dir = std::env::temp_dir().join(format!("cverif-frozen-modules-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let source = r#"
            mod exports { #[macro_export] macro_rules! mount { () => { mod child; } } }
            crate::mount!();
        "#;
        let files = CrateFiles::new(vec![Source::root(&dir.join("lib.rs"), source)], true);
        let child = dir.join("child.rs");
        let original = "pub fn f() -> u32 { 1 }";
        std::fs::write(&child, original).unwrap();
        let opts = Options::default();
        let libs = super::super::Libraries::new();
        let read = || files.complete(&opts, &libs).unwrap()[1].text.as_ref();
        assert_eq!(read(), original);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(read(), original);
    }
}
