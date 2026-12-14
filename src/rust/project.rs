//! Cargo's line-delimited JSON build messages give us each crate root,
//! enabled features, build-script cfgs and the profile actually used.
//! Reading an existing build record never runs a build script.
use super::Options;
use crate::json::Json;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// One compiled crate. The path identifies its root source file.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Target {
    pub path: PathBuf,
    pub options: Options,
}

impl Json {
    fn field(&self, key: &str) -> Result<&Self, String> {
        let Self::Obj(members) = self else {
            return Err("expected a Cargo JSON object".into());
        };
        let mut matches = members.iter().filter(|(k, _)| k == key);
        let value = &matches.next().ok_or_else(|| format!("missing '{key}'"))?.1;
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

    fn strings(&self, key: &str) -> Result<Vec<String>, String> {
        let Self::Arr(a) = self.field(key)? else {
            return Err(format!("expected an array in '{key}'"));
        };
        a.iter()
            .map(|x| match x {
                Self::Str(s) => Ok(s.clone()),
                _ => Err(format!("expected strings in '{key}'")),
            })
            .collect()
    }
}

/// Parse output captured with `cargo build --message-format=json`.
/// An optional crate filter selects a target by its rustc crate name. The
/// whole stream must be from one build. Multiple incompatible readings of
/// the same source path are rejected.
pub fn parse(text: &str, base: &Options, only: Option<&str>) -> Result<Vec<Target>, String> {
    let mut scripts = BTreeMap::new();
    let mut targets = Vec::new();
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
            }
            "compiler-artifact" => {
                let target = msg.field("target")?;
                let kinds = target.strings("kind")?;
                if kinds
                    .iter()
                    .any(|k| matches!(k.as_str(), "custom-build" | "proc-macro"))
                {
                    continue;
                }
                let name = target.string("name")?.replace('-', "_");
                if only.is_some_and(|k| name != k) {
                    continue;
                }
                let path = PathBuf::from(target.string("src_path")?);
                if !path.is_absolute() || !path.extension().is_some_and(|s| s == "rs") {
                    return Err(format!("expected an absolute Rust crate root for {name}"));
                }
                let mut options = base.clone();
                options.crate_name = Some(name);
                options.cargo = true;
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
                targets.push((msg.string("package_id")?.to_string(), Target { path, options }));
            }
            _ => {}
        }
    }
    let mut out = BTreeMap::new();
    for (package, mut target) in targets {
        if let Some(flags) = scripts.get(&package) {
            for flag in flags {
                target.options.add_cfg(flag)?;
            }
        }
        if let Some(other) = out.insert(target.path.clone(), target.clone())
            && other.options != target.options
        {
            return Err(format!("different Cargo configurations for {}", target.path.display()));
        }
    }
    if out.is_empty() {
        return Err("no matching Rust targets in Cargo messages".into());
    }
    Ok(out.into_values().collect())
}
