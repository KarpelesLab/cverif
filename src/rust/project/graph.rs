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

/// The resolved edges of each package, and the version the metadata
/// records for a package (a label only, never an identity).
type Metadata = (BTreeMap<String, Edges>, BTreeMap<String, String>);

fn metadata(text: &str) -> Result<Metadata, String> {
    let json = crate::json::parse(text)?;
    let mut versions = BTreeMap::new();
    if let Some(Json::Arr(packages)) = json.optional("packages")? {
        for package in packages {
            if let (Ok(id), Ok(version)) = (package.string("id"), package.string("version")) {
                versions.insert(id.to_owned(), version.to_owned());
            }
        }
    }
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
    Ok((graph, versions))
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
    proc_macros: &BTreeMap<String, Option<PathBuf>>,
) -> Result<Vec<Target>, String> {
    let (graph, versions) = text.map(metadata).transpose()?.unzip();
    let versions = versions.unwrap_or_default();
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
    // same library name (e.g. nb 0.1 forwards to nb 1). Verify each
    // forwarding crate's actual declarations after cfg selection and
    // macro expansion. Every other package of a shared name contributes
    // code of its own and is one instance of that name.
    let mut forwarding = BTreeSet::new();
    for item in libraries.values().filter(|a| ambiguous.contains(a.name())) {
        if graph
            .as_ref()
            .and_then(|g| g.get(&item.package))
            .and_then(|deps| deps.get(item.name()))
            .and_then(|dep| libraries.get(dep.as_str()))
            .is_some_and(|dep| dep.name() == item.name() && dep.package != item.package)
        {
            forwarding.insert(&item.package);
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
    let mut instances = BTreeMap::new();
    // Inspect a selected host crate only once across all its consumers.
    let mut derives = BTreeMap::new();
    while let Some(item) = pending.pop() {
        if selected.contains_key(&item.target.path) {
            continue;
        }
        // The filter names a crate, and a name several packages share
        // does not say which of them is meant.
        if item.library && only == Some(item.name()) && ambiguous.contains(item.name()) {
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
        if item.library && !target.options.reexport_only && ambiguous.contains(item.name()) {
            instances
                .entry(item.name())
                .or_insert_with(BTreeMap::new)
                .insert(item.package.as_str(), target.path.clone());
        }
        for (name, package) in edges {
            if let Some(&lib) = libraries.get(package.as_str()) {
                target.options.dependencies.insert(name, lib.target.path.clone());
                pending.push(lib);
            } else {
                // No library of this package was read (a procedural macro
                // crate). Its name still stands for it in the source.
                if let Some(root) = proc_macros.get(&package) {
                    let exports = derives.entry(package).or_insert_with(|| {
                        root.as_deref()
                            .and_then(super::procedural::exports)
                            .map(std::sync::Arc::new)
                    });
                    target
                        .options
                        .proc_macro_dependencies
                        .insert(name.clone(), exports.clone());
                }
                target.options.opaque_dependencies.insert(name);
            }
        }
        selected.insert(target.path.clone(), target);
    }
    // Each edge above names a package, so a crate that reaches two
    // packages of one library name reaches each through its own alias and
    // crate root. The paths of their items would still read alike: give
    // every selected instance a name of its own. Which of the image's
    // symbols belong to which instance is not decided here (see
    // `rust::symbols::bind`).
    let taken: BTreeSet<String> = artifacts.values().map(|a| a.name().to_owned()).collect();
    let mut labels = BTreeSet::new();
    for (name, packages) in instances {
        if packages.len() < 2 {
            continue;
        }
        // The version tells the instances apart where the metadata has
        // one for each and no two are alike; their order by package
        // identifier does otherwise.
        let known = packages
            .keys()
            .map(|id| versions.get(*id))
            .collect::<Option<BTreeSet<_>>>();
        let by_version = known.is_some_and(|v| v.len() == packages.len());
        for (n, (package, path)) in packages.into_iter().enumerate() {
            let label = if by_version {
                let version: String = versions[package]
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect();
                format!("{name}_v{version}")
            } else {
                format!("{name}_p{}", n + 1)
            };
            if taken.contains(&label) || !labels.insert(label.clone()) {
                return Err(format!(
                    "ambiguous Cargo library '{name}' from multiple packages: the name '{label}' for one of them is taken"
                ));
            }
            selected.get_mut(&path).unwrap().options.instance = Some(label);
        }
    }
    dependency_order(selected)
}

/// Visit targets in path order, starting another pass for dependents
/// whose paths have already gone by. This preserves the order of scanning
/// all remaining paths on each pass without repeatedly visiting blocked
/// crates in a long chain. Each alias adds an edge in both directions.
fn dependency_order(selected: BTreeMap<PathBuf, Target>) -> Result<Vec<Target>, String> {
    let indices: BTreeMap<_, _> = selected.keys().enumerate().map(|(i, path)| (path, i)).collect();
    let mut users = vec![Vec::new(); selected.len()];
    let mut pending = Vec::with_capacity(selected.len());
    let mut ready = BTreeSet::new();
    for (i, target) in selected.values().enumerate() {
        let deps = &target.options.dependencies;
        pending.push(deps.len());
        if deps.is_empty() {
            ready.insert((0, i));
        }
        for dep in deps.values() {
            let Some(&library) = indices.get(dep) else {
                return Err(format!("missing Cargo library dependency '{}'", dep.display()));
            };
            users[library].push(i);
        }
    }
    let mut targets = selected.into_values().map(Some).collect::<Vec<_>>();
    let mut result = Vec::with_capacity(targets.len());
    while let Some((pass, library)) = ready.pop_first() {
        result.push(targets[library].take().unwrap());
        for &user in &users[library] {
            pending[user] -= 1;
            if pending[user] == 0 {
                ready.insert((pass + usize::from(user < library), user));
            }
        }
    }
    if result.len() != targets.len() {
        return Err("cyclic Cargo library dependencies".into());
    }
    Ok(result)
}
