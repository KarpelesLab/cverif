//! Cargo's build stream records artifacts, not the --extern arguments.
//! Use resolved dependency edges from metadata when available. Without
//! metadata, admit simple path dependencies with an exact manifest match.

use super::{Json, Target};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

pub(super) struct Artifact {
    pub package: String,
    pub manifest: Option<PathBuf>,
    pub target: Target,
    pub library: bool,
    pub uses_library: bool,
}

impl Artifact {
    fn name(&self) -> &str {
        self.target.options.crate_name.as_deref().unwrap()
    }
}

type Edges = BTreeMap<String, String>;

fn insert(edges: &mut Edges, name: &str, package: &str) -> Result<(), String> {
    let name = name.replace('-', "_");
    if matches!(name.as_str(), "self" | "Self" | "super" | "crate" | "_")
        || !name.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_')
        || !name.bytes().all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
    {
        return Err(format!("invalid Cargo dependency name '{name}'"));
    }
    if let Some(old) = edges.insert(name.clone(), package.to_owned())
        && old != package
    {
        return Err(format!("ambiguous Cargo dependency '{name}' from {old} and {package}"));
    }
    Ok(())
}

fn metadata(text: &str) -> Result<BTreeMap<String, Edges>, String> {
    let json = crate::json::parse(text)?;
    let mut graph = BTreeMap::new();
    for node in json.field("resolve")?.array("nodes")? {
        let id = node.string("id")?;
        let mut edges = Edges::new();
        for dep in node.array("deps")? {
            // A normal dependency is recorded with a null kind. A build
            // or dev dependency is not visible to the firmware library.
            let mut normal = false;
            for kind in dep.array("dep_kinds")? {
                if matches!(kind.field("kind")?, Json::Null) {
                    normal = true;
                }
            }
            if normal {
                insert(&mut edges, dep.string("name")?, dep.string("pkg")?)?;
            }
        }
        if graph.insert(id.to_owned(), edges).is_some() {
            return Err(format!("duplicate Cargo metadata node '{id}'"));
        }
    }
    Ok(graph)
}

fn literal(value: &str) -> Option<&str> {
    let quote = value.chars().next()?;
    if !matches!(quote, '"' | '\'') {
        return None;
    }
    let inner = value.strip_prefix(quote)?.strip_suffix(quote)?;
    (!inner.contains([quote, '\\'])).then_some(inner)
}

/// This is intentionally a narrow manifest reader. Restrict the fallback
/// to one-line [dependencies] entries with literal paths. Unsupported
/// forms need the resolved graph, never a guess from the library's name.
fn local(artifact: &Artifact, manifests: &BTreeMap<PathBuf, &Artifact>) -> Result<Edges, String> {
    let mut edges = Edges::new();
    let Some(manifest) = artifact.manifest.as_ref() else {
        return Ok(edges);
    };
    let Ok(text) = std::fs::read_to_string(manifest) else {
        return Ok(edges);
    };
    if text.contains("\"\"\"") || text.contains("'''") {
        return Ok(edges);
    }
    let mut dependencies = false;
    for line in text.lines() {
        let line = line.split('#').next().unwrap().trim();
        if line.starts_with('[') {
            dependencies = line == "[dependencies]";
            continue;
        }
        if !dependencies || line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let Some(fields) = value.trim().strip_prefix('{').and_then(|v| v.strip_suffix('}')) else {
            continue;
        };
        let key = key.trim();
        let key = literal(key).unwrap_or(key);
        let mut path = None;
        let mut package = None;
        let mut fields = fields.trim();
        let mut simple = true;
        while simple && !fields.is_empty() {
            let Some((field, rest)) = fields.split_once('=') else {
                simple = false;
                break;
            };
            let rest = rest.trim_start();
            if field.trim() == "features" {
                let Some((list, tail)) = rest.strip_prefix('[').and_then(|v| v.split_once(']')) else {
                    simple = false;
                    break;
                };
                simple = list
                    .split(',')
                    .map(str::trim)
                    .all(|s| s.is_empty() || literal(s).is_some());
                let tail = tail.trim_start();
                simple &= tail.is_empty() || tail.starts_with(',');
                fields = tail.trim_start_matches(',').trim_start();
                continue;
            }
            let (value, tail) = rest.split_once(',').unwrap_or((rest, ""));
            fields = tail.trim_start();
            let value = value.trim_end();
            match field.trim() {
                "path" => path = literal(value),
                "package" => {
                    package = literal(value);
                    simple &= package.is_some();
                }
                "version" => simple &= literal(value).is_some(),
                "default-features" => simple &= matches!(value, "true" | "false"),
                _ => simple = false,
            }
        }
        let Some(path) = path.filter(|_| simple) else { continue };
        let Some(expected) = manifest
            .parent()
            .and_then(|p| p.join(path).join("Cargo.toml").canonicalize().ok())
        else {
            continue;
        };
        if let Some(lib) = manifests.get(&expected) {
            insert(
                &mut edges,
                if package.is_some() { key } else { lib.name() },
                &lib.package,
            )?;
        }
    }
    Ok(edges)
}

pub(super) fn resolve(
    artifacts: BTreeMap<PathBuf, Artifact>,
    text: Option<&str>,
    only: Option<&str>,
) -> Result<Vec<Target>, String> {
    let graph = text.map(metadata).transpose()?;
    let mut libraries = BTreeMap::new();
    let mut manifests = BTreeMap::new();
    let mut names = BTreeSet::new();
    let mut ambiguous = BTreeSet::new();
    for item in artifacts.values().filter(|a| a.library) {
        if libraries.insert(item.package.as_str(), item).is_some() {
            return Err(format!("ambiguous Cargo libraries for {}", item.package));
        }
        if !names.insert(item.name()) {
            ambiguous.insert(item.name());
        }
        if graph.is_none()
            && let Some(path) = item.manifest.as_ref().and_then(|p| p.canonicalize().ok())
            && manifests.insert(path, item).is_some()
        {
            return Err(format!("ambiguous Cargo manifest for {}", item.package));
        }
    }
    // A compatibility crate can re-export a newer version with the
    // same library name (e.g. nb 0.1 forwards to nb 1). Only one package
    // may contribute code for that name. Verify each forwarding crate's
    // actual declarations after cfg selection and macro expansion.
    let mut forwarding = BTreeSet::new();
    let mut providers = BTreeSet::new();
    let mut conflicts = BTreeSet::new();
    for item in libraries.values().filter(|a| ambiguous.contains(a.name())) {
        if graph
            .as_ref()
            .and_then(|g| g.get(&item.package))
            .and_then(|deps| deps.get(item.name()))
            .and_then(|dep| libraries.get(dep.as_str()))
            .is_some_and(|dep| dep.name() == item.name() && dep.package != item.package)
        {
            forwarding.insert(&item.package);
        } else if !providers.insert(item.name()) {
            conflicts.insert(item.name());
        }
    }
    let mut pending: Vec<_> = artifacts
        .values()
        .filter(|a| only.is_none_or(|name| a.name() == name))
        .collect();
    if pending.is_empty() {
        return Err("no matching Rust targets in Cargo messages".into());
    }
    let mut selected = BTreeMap::new();
    while let Some(item) = pending.pop() {
        if selected.contains_key(&item.target.path) {
            continue;
        }
        if item.library
            && (conflicts.contains(item.name()) || only == Some(item.name()) && ambiguous.contains(item.name()))
        {
            return Err(format!(
                "ambiguous Cargo library '{}' from multiple packages",
                item.name()
            ));
        }
        let mut edges = if let Some(graph) = &graph {
            graph
                .get(&item.package)
                .ok_or_else(|| format!("Cargo metadata has no node for {}", item.package))?
                .clone()
        } else {
            local(item, &manifests)?
        };
        if item.uses_library
            && let Some(lib) = libraries.get(item.package.as_str())
        {
            insert(&mut edges, lib.name(), &item.package)?;
        }
        let mut target = item.target.clone();
        target.options.reexport_only = forwarding.contains(&item.package);
        for (name, package) in edges {
            if let Some(&lib) = libraries.get(package.as_str()) {
                target.options.dependencies.insert(name, lib.target.path.clone());
                pending.push(lib);
            }
        }
        selected.insert(target.path.clone(), target);
    }
    // Keep dependency order independent of both the source argument order
    // and the interleaving of Cargo's parallel compilation messages.
    let mut result = Vec::new();
    let mut ready = BTreeSet::new();
    while !selected.is_empty() {
        let count = selected.len();
        selected.retain(|path, target| {
            if target.options.dependencies.values().all(|p| ready.contains(p)) {
                ready.insert(path.clone());
                result.push(target.clone());
                false
            } else {
                true
            }
        });
        if selected.len() == count {
            return Err("cyclic Cargo library dependencies".into());
        }
    }
    Ok(result)
}
