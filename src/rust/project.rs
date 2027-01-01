//! Cargo's line-delimited JSON build messages give us each crate root,
//! enabled features, build-script cfgs and the profile actually used.
//! Reading an existing build record never runs a build script.
mod graph;
mod procedural;
use super::Options;
use crate::json::Json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One compiled crate. The path identifies its root source file.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Target {
    pub path: PathBuf,
    pub options: Options,
}

impl Target {
    /// External crate names visible to this target and their source roots.
    pub fn dependencies(&self) -> impl Iterator<Item = (&str, &std::path::Path)> {
        self.options
            .dependencies
            .iter()
            .map(|(name, path)| (name.as_str(), path.as_path()))
    }

    /// The name the items of this crate go by in the results where the
    /// build links several packages under its crate name (two versions
    /// of one library): the crate name, then the version or a number.
    pub fn instance(&self) -> Option<&str> {
        self.options.instance.as_deref()
    }
}

impl Options {
    /// A derive may be re-exported or imported under a bare name. The
    /// expansion we need is always the crate *using* it. Only suggest
    /// this where use_expanded can accept a file for the crate.
    pub(super) fn expansion_hint(&self) -> String {
        if self.cargo
            && self.edition.is_some()
            && self.expanded_from.is_none()
            && let Some(name) = self.instance.as_ref().or(self.crate_name.as_ref())
        {
            return format!(". Supply the matching expansion of '{name}' with --rust-expanded (see docs/rust.md)");
        }
        String::new()
    }
}

/// Check a saved `rustc -Zunpretty=expanded` file as the source of one
/// selected crate. Apply after graph resolution and before collecting paths.
/// Select by crate name, instance name or the original Cargo root's .rs path.
/// This assumes the printed expansion preserves the build's name resolution.
pub fn use_expanded(targets: &mut [Target], name: &str, file: &Path) -> Result<(), String> {
    // A package can have a library and a binary with the same crate name.
    // Neither has an instance suffix. A path unambiguously selects the
    // original root even after another expansion has changed an edge.
    let source = Path::new(name);
    let by_path = source.extension().is_some_and(|ext| ext == "rs");
    let canonical = by_path.then(|| source.canonicalize().ok()).flatten();
    let mut matches = targets.iter().enumerate().filter(|(_, t)| {
        if by_path {
            let root = t.options.expanded_from.as_ref().unwrap_or(&t.path);
            root == source
                || canonical
                    .as_ref()
                    .is_some_and(|p| root.canonicalize().is_ok_and(|r| r == *p))
        } else {
            t.instance() == Some(name) || t.options.crate_name.as_deref() == Some(name)
        }
    });
    let Some((index, target)) = matches.next() else {
        return Err(format!("no selected Cargo crate '{name}'"));
    };
    if matches.next().is_some() {
        return Err(format!(
            "ambiguous Cargo crate '{name}', specify an instance name or original .rs path"
        ));
    }
    if target.options.expanded_from.is_some() {
        return Err(format!("duplicate expansion for Cargo crate '{name}'"));
    }
    if !matches!(target.options.edition, Some(2015 | 2018 | 2021 | 2024)) {
        return Err(format!("expected Cargo edition 2015, 2018, 2021 or 2024 for '{name}'"));
    }
    let path = file.canonicalize().map_err(|e| format!("{}: {e}", file.display()))?;
    if !path.is_file() || !path.extension().is_some_and(|ext| ext == "rs") {
        return Err(format!("expected a .rs file for '{name}'"));
    }
    for t in targets.iter() {
        for root in std::iter::once(&t.path).chain(&t.options.expanded_from) {
            if root == &path || root.canonicalize().is_ok_and(|p| p == path) {
                return Err(format!("{} already names a Cargo source", path.display()));
            }
        }
    }
    // Edges are keyed by source path, including Cargo aliases. Preserve
    // the resolved graph and its dependency order.
    let original = std::mem::replace(&mut targets[index].path, path.clone());
    for t in targets.iter_mut() {
        for dep in t.options.dependencies.values_mut() {
            if *dep == original {
                dep.clone_from(&path);
            }
        }
    }
    targets[index].options.expanded_from = Some(original);
    Ok(())
}

pub(crate) fn check_expanded_inputs(targets: &[Target], paths: &[PathBuf]) -> Result<(), String> {
    for target in targets {
        let Some(original) = &target.options.expanded_from else {
            continue;
        };
        let original = original.canonicalize().unwrap_or_else(|_| original.clone());
        let mut seen = false;
        for file in paths.iter().filter(|p| p.extension().is_some_and(|ext| ext == "rs")) {
            if file == &target.path && !seen {
                seen = true;
                continue;
            }
            let path = file.canonicalize().unwrap_or_else(|_| file.clone());
            if path == original || path == target.path {
                return Err(format!("{} also given separately with --rust-expanded", file.display()));
            }
        }
        if !seen {
            return Err(format!("missing expanded source {}", target.path.display()));
        }
    }
    Ok(())
}

impl Json {
    fn field(&self, key: &str) -> Result<&Self, String> {
        self.optional(key)?.ok_or_else(|| format!("missing '{key}'"))
    }

    fn optional(&self, key: &str) -> Result<Option<&Self>, String> {
        let Self::Obj(members) = self else {
            return Err("expected a Cargo JSON object".into());
        };
        let mut matches = members.iter().filter(|(k, _)| k == key);
        let value = matches.next().map(|p| &p.1);
        if matches.next().is_some() {
            return Err(format!("ambiguous '{key}'"));
        }
        Ok(value)
    }

    fn string(&self, key: &str) -> Result<&str, String> {
        match self.field(key)? {
            Self::Str(s) => Ok(s),
            _ => Err(format!("expected a string in '{key}'")),
        }
    }

    fn flag(&self, key: &str) -> Result<bool, String> {
        match self.field(key)? {
            Self::Bool(b) => Ok(*b),
            _ => Err(format!("expected a boolean in '{key}'")),
        }
    }

    fn array(&self, key: &str) -> Result<&[Self], String> {
        let Self::Arr(a) = self.field(key)? else {
            return Err(format!("expected an array in '{key}'"));
        };
        Ok(a)
    }

    fn strings(&self, key: &str) -> Result<Vec<String>, String> {
        self.array(key)?
            .iter()
            .map(|x| match x {
                Self::Str(s) => Ok(s.clone()),
                _ => Err(format!("expected strings in '{key}'")),
            })
            .collect()
    }
}

/// Parse output captured with `cargo build --message-format=json`.
/// An optional crate filter selects that crate and its libraries. The
/// whole stream must be from one build. Multiple incompatible readings of
/// the same source path are rejected.
pub fn parse(text: &str, base: &Options, only: Option<&str>) -> Result<Vec<Target>, String> {
    parse_with_metadata(text, None, base, only)
}

/// Use a matching `cargo metadata --format-version=1` record for the
/// resolved package graph, including renames and workspace dependencies.
pub fn parse_with_metadata(
    text: &str,
    metadata: Option<&str>,
    base: &Options,
    only: Option<&str>,
) -> Result<Vec<Target>, String> {
    if base.has_future_layout() {
        return Err("async constructor layouts require a standalone Rust crate".into());
    }
    let mut scripts = BTreeMap::new();
    let mut out_dirs = BTreeMap::<String, Option<String>>::new();
    let mut targets = Vec::new();
    let mut proc_macros = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let msg = crate::json::parse(line).map_err(|e| format!("Cargo message {}: {e}", n + 1))?;
        match msg.string("reason")? {
            "build-finished" if !msg.flag("success")? => return Err("unsuccessful Cargo build".into()),
            "build-script-executed" => {
                let package = msg.string("package_id")?.to_string();
                let cfg = msg.strings("cfgs")?;
                if let Some(previous) = scripts.insert(package.clone(), cfg.clone())
                    && previous != cfg
                {
                    return Err(format!("ambiguous build-script flags for {package}"));
                }
                // A package built for the host and for the target runs its
                // script twice. Which run a crate was compiled after is not
                // recorded, so two directories leave OUT_DIR unknown. So
                // does a script that sets the variable itself.
                let mut dir = match msg.optional("out_dir")? {
                    Some(Json::Str(dir)) => Some(dir.clone()),
                    _ => None,
                };
                let sets_it = |pair: &Json| match pair {
                    Json::Arr(pair) => matches!(pair.first(), Some(Json::Str(key)) if key == "OUT_DIR"),
                    _ => true,
                };
                match msg.optional("env")? {
                    None => {}
                    Some(Json::Arr(pairs)) if !pairs.iter().any(sets_it) => {}
                    Some(_) => dir = None,
                }
                out_dirs
                    .entry(package)
                    .and_modify(|known| {
                        if *known != dir {
                            *known = None;
                        }
                    })
                    .or_insert(dir);
            }
            "compiler-artifact" => {
                let target = msg.field("target")?;
                let kinds = target.strings("kind")?;
                if kinds.iter().any(|k| k == "proc-macro") {
                    let root = target.string("src_path").ok().map(PathBuf::from);
                    let roots = proc_macros
                        .entry(msg.string("package_id")?.to_string())
                        .or_insert(root.clone());
                    if *roots != root {
                        *roots = None;
                    }
                }
                if kinds
                    .iter()
                    .any(|k| matches!(k.as_str(), "custom-build" | "proc-macro"))
                {
                    continue;
                }
                let name = target.string("name")?.replace('-', "_");
                let path = PathBuf::from(target.string("src_path")?);
                if !path.is_absolute() || !path.extension().is_some_and(|s| s == "rs") {
                    return Err(format!("expected an absolute Rust crate root for {name}"));
                }
                let mut options = base.clone();
                options.crate_name = Some(name);
                options.cargo = true;
                options.resolved_graph = metadata.is_some();
                // Each crate of a build has its own edition. One that
                // the messages do not give, or give by a year that is
                // not known here, is not known.
                options.edition = match target.optional("edition")? {
                    Some(Json::Str(year)) => super::cfg::edition(year),
                    _ => None,
                };
                for feature in msg.strings("features")? {
                    options.add_cfg(&format!("feature={feature:?}"))?;
                }
                let profile = msg.field("profile")?;
                for key in ["debug_assertions", "test"] {
                    if profile.flag(key)? {
                        options.add_cfg(key)?;
                    }
                }
                options.overflow_checks = profile.flag("overflow_checks")?;
                let library =
                    !profile.flag("test")? && kinds.iter().any(|k| matches!(k.as_str(), "lib" | "rlib" | "dylib"));
                let uses_library = kinds
                    .iter()
                    .any(|k| matches!(k.as_str(), "bin" | "example" | "test" | "bench"));
                let manifest = match msg.optional("manifest_path")? {
                    None => None,
                    Some(Json::Str(s)) if std::path::Path::new(s).is_absolute() => Some(PathBuf::from(s)),
                    _ => return Err("expected an absolute Cargo manifest_path".into()),
                };
                targets.push(graph::Artifact {
                    package: msg.string("package_id")?.to_string(),
                    manifest,
                    library,
                    uses_library,
                    target: Target { path, options },
                });
            }
            _ => {}
        }
    }
    let mut out = BTreeMap::new();
    for mut artifact in targets {
        if let Some(flags) = scripts.get(&artifact.package) {
            for flag in flags {
                artifact.target.options.add_cfg(flag)?;
            }
        }
        artifact.target.options.out_dir = out_dirs.get(&artifact.package).cloned().flatten();
        let path = artifact.target.path.clone();
        if let Some(other) = out.insert(path.clone(), artifact) {
            let current = &out[&path];
            if other.target.options != current.target.options
                || other.package != current.package
                || other.manifest != current.manifest
                || other.library != current.library
                || other.uses_library != current.uses_library
            {
                return Err(format!("different Cargo configurations for {}", path.display()));
            }
        }
    }
    graph::resolve(out, metadata, only, &proc_macros)
}
