//! Recognize module paths of non-generic free functions. Consume the whole
//! path, including every module, so a method, closure, instantiation or
//! function in another module cannot stand in for the source.

use crate::c::ast::Program;
use crate::image::{Image, SymKind};
use std::collections::{HashMap, HashSet};

fn ident(s: &str, v0: bool) -> Option<(&str, &str)> {
    let i = s.bytes().take_while(u8::is_ascii_digit).count();
    let len = s[..i].parse::<usize>().ok()?;
    let rest = &s[i..];
    let rest = if v0 {
        rest.strip_prefix('_').unwrap_or(rest)
    } else {
        rest
    };
    let (name, suffix) = rest.split_at_checked(len)?;
    if name.is_empty() || !name.bytes().all(|c| c == b'_' || c.is_ascii_alphanumeric()) {
        return None;
    }
    Some((name, suffix))
}

fn path(s: &str) -> Option<String> {
    if let Some(mut s) = s.strip_prefix("_RNv") {
        // v0 encodes a value inside zero or more type namespaces.
        // Count them before reading the crate and length-prefixed names.
        let mut depth = 0;
        while let Some(rest) = s.strip_prefix("Nt") {
            depth += 1;
            s = rest;
        }
        let s = s.strip_prefix('C')?;
        let s = if let Some(s) = s.strip_prefix('s') {
            let (id, rest) = s.split_once('_')?;
            if !id.bytes().all(|c| c.is_ascii_alphanumeric()) {
                return None;
            }
            rest
        } else {
            s
        };
        let (krate, mut s) = ident(s, true)?;
        let mut name = krate.to_owned();
        for _ in 0..=depth {
            let (segment, tail) = ident(s, true)?;
            name.push_str("::");
            name.push_str(segment);
            s = tail;
        }
        return s.is_empty().then_some(name);
    }
    // Legacy: _ZN <crate> [<module> ...] <function> 17h <16 hex digits> E.
    let (krate, mut s) = ident(s.strip_prefix("_ZN")?, false)?;
    let mut name = krate.to_owned();
    loop {
        let (segment, tail) = ident(s, false)?;
        name.push_str("::");
        name.push_str(segment);
        if let Some(hash) = tail.strip_prefix("17h").and_then(|h| h.strip_suffix('E'))
            && hash.len() == 16
            && hash.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Some(name);
        }
        s = tail;
    }
}

/// More than one code address for a path (e.g. two crate versions) is
/// ambiguous. Leave it unbound instead of choosing by order or by behaviour.
pub(crate) fn roots(prog: &Program, image: &Image) -> HashMap<String, Option<u32>> {
    let mut map = HashMap::new();
    let mut names = HashSet::new();
    for (&id, a) in &prog.rust {
        let name = &*prog.funcs[id as usize].name;
        if a.mangled && !names.insert(name) {
            // Two source files claim the same module path.
            map.insert(name.to_string(), None);
        }
    }
    if names.is_empty() {
        return map;
    }
    for s in &image.symbols {
        if s.kind == SymKind::Func
            && let Some(name) = path(&s.name)
        {
            if !names.contains(name.as_str()) {
                continue;
            }
            let slot = map.entry(name).or_insert(Some(s.addr));
            if *slot != Some(s.addr) {
                *slot = None;
            }
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_function_paths_match() {
        assert_eq!(
            path("_RNvCs7Qppup66qGf_9cv_native6mult_2"),
            Some("cv_native::mult_2".into())
        );
        assert_eq!(path("_RNvC3app4__add"), Some("app::_add".into()));
        assert_eq!(path("_ZN3app3add17h0123456789abcdefE"), Some("app::add".into()));
        for s in ["_RNvNtNtC3app3foo3bar3add", "_ZN3app3foo3bar3add17h0123456789abcdefE"] {
            assert_eq!(path(s).as_deref(), Some("app::foo::bar::add"));
        }
        for s in [
            "_RNvNtC3app3add",
            "_RNvNtC3app3foo3bar3add",
            "_RNvNvC3app3foo3add",
            "_RNvC3app3addextra",
            "_RNvC3app3add.llvm.34",
            "_ZN3app3foo3add",
            "_ZN3app3add17h123E",
            "_RNvC3app9999999999999999999999add",
        ] {
            assert_eq!(path(s), None, "{s}");
        }
    }
}
