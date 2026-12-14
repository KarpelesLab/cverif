//! Recognize only non-generic crate-root functions. Consuming the whole path
//! prevents an unrelated method, closure, instantiation or nested module with
//! the same last identifier from standing in for the source.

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

fn path(s: &str) -> Option<(&str, &str)> {
    if let Some(s) = s.strip_prefix("_RNvC") {
        // v0: value in a crate. The base-62 disambiguator belongs to
        // the crate, never to the length-prefixed identifier after it.
        let s = if let Some(s) = s.strip_prefix('s') {
            let (id, rest) = s.split_once('_')?;
            if !id.bytes().all(|c| c.is_ascii_alphanumeric()) {
                return None;
            }
            rest
        } else {
            s
        };
        let (krate, s) = ident(s, true)?;
        let (name, tail) = ident(s, true)?;
        return tail.is_empty().then_some((krate, name));
    }
    // Legacy: _ZN <crate> <function> 17h <16 hex digits> E.
    let (krate, s) = ident(s.strip_prefix("_ZN")?, false)?;
    let (name, s) = ident(s, false)?;
    let hash = s.strip_prefix("17h")?.strip_suffix('E')?;
    (hash.len() == 16 && hash.bytes().all(|c| c.is_ascii_hexdigit())).then_some((krate, name))
}

/// More than one code address for a path (e.g. two crate versions) is
/// ambiguous. Leave it unbound instead of choosing by order or by behaviour.
pub(crate) fn roots(prog: &Program, image: &Image) -> HashMap<String, Option<u32>> {
    let mut map = HashMap::new();
    let mut names = HashSet::new();
    for (&id, a) in &prog.rust {
        let name = &*prog.funcs[id as usize].name;
        if a.mangled && !names.insert(name) {
            // Two source files claim the same crate-root function.
            map.insert(name.to_string(), None);
        }
    }
    if names.is_empty() {
        return map;
    }
    for s in &image.symbols {
        if s.kind == SymKind::Func
            && let Some((krate, name)) = path(&s.name)
        {
            let name = format!("{krate}::{name}");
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
            Some(("cv_native", "mult_2"))
        );
        assert_eq!(path("_RNvC3app4__add"), Some(("app", "_add")));
        assert_eq!(path("_ZN3app3add17h0123456789abcdefE"), Some(("app", "add")));
        for s in [
            "_RNvNtC3app3mod3add",
            "_RNvC3app3addextra",
            "_RNvC3app3add.llvm.34",
            "_ZN3app3mod3add17h0123456789abcdefE",
            "_ZN3app3add17h123E",
            "_RNvC3app9999999999999999999999add",
        ] {
            assert_eq!(path(s), None, "{s}");
        }
    }
}
