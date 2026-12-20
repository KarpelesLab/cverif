//! Outlined iterator methods can carry several nested adapter types and
//! closure arguments. Parse the v0 subset they use into a table of completed
//! nodes. A backreference reuses an index, never an expanded path or type.
//! This only chooses which calls to follow. No symbol supplies a contract.

use super::super::V0;
use std::collections::HashMap;

type Id = usize;

enum Node<'s> {
    Root(&'s str),
    Module(Id, &'s str),
    Function(Id, &'s str),
    Closure(Id),
    Impl {
        module: Option<Id>,
        owner: Id,
        interface: Option<Id>,
    },
    Instance(Id, Vec<Id>),
    Slice(Id),
    Scalar,
    Reference,
}

#[derive(Default)]
struct Graph<'s> {
    offsets: HashMap<usize, Id>,
    nodes: Vec<Node<'s>>,
}

impl<'s> Graph<'s> {
    fn read(&mut self, v: &mut V0<'s>, depth: usize) -> Option<Id> {
        if depth > 64 || self.nodes.len() >= 512 {
            return None;
        }
        let start = v.size - v.rest.len();
        if v.eat("B") {
            return self.offsets.get(&v.number()?).copied();
        }
        let mut child = |v: &mut V0<'s>| self.read(v, depth + 1);
        let node = if v.eat("C") {
            if v.eat("s") {
                v.number()?;
            }
            Node::Root(v.ident()?)
        } else if v.eat("Nt") {
            Node::Module(child(v)?, v.ident()?)
        } else if v.eat("Nv") {
            Node::Function(child(v)?, v.ident()?)
        } else if v.eat("NC") {
            let parent = child(v)?;
            if v.eat("s") {
                v.number()?;
            }
            if !v.eat("0") {
                return None;
            }
            Node::Closure(parent)
        } else if v.eat("I") {
            let base = child(v)?;
            let mut args = vec![child(v)?];
            while !v.eat("E") {
                if args.len() >= 32 {
                    return None;
                }
                args.push(child(v)?);
            }
            Node::Instance(base, args)
        } else if v.rest.starts_with(['X', 'Y', 'M']) {
            let kind = v.rest.as_bytes()[0];
            v.rest = &v.rest[1..];
            let module = if kind == b'Y' {
                None
            } else {
                if v.eat("s") {
                    v.number()?;
                }
                Some(child(v)?)
            };
            let owner = child(v)?;
            let interface = if kind == b'M' { None } else { Some(child(v)?) };
            Node::Impl {
                module,
                owner,
                interface,
            }
        } else if v.eat("S") {
            Node::Slice(child(v)?)
        } else if v.eat("R") || v.eat("Q") {
            child(v)?;
            Node::Reference
        } else {
            if !v.eat("u") {
                v.scalar(false)?;
            }
            Node::Scalar
        };
        let id = self.nodes.len();
        self.nodes.push(node);
        self.offsets.insert(start, id);
        Some(id)
    }

    fn path(&self, mut id: Id, path: &str) -> bool {
        for component in path.rsplit("::") {
            if component == "core" {
                return matches!(self.nodes[id], Node::Root("core"));
            }
            match self.nodes[id] {
                Node::Module(parent, name) if name == component => id = parent,
                _ => return false,
            }
        }
        false
    }

    fn instance(&self, id: Id) -> (Id, &[Id]) {
        match &self.nodes[id] {
            Node::Instance(base, args) => (*base, args),
            _ => (id, &[]),
        }
    }

    /// Check each link in the receiver chain, including the defining
    /// module of the outer impl when the symbol names one.
    fn iterator(&self, mut owner: Id, mut module: Option<Id>) -> bool {
        loop {
            let (base, args) = self.instance(owner);
            let Node::Module(parent, name) = self.nodes[base] else {
                return false;
            };
            if module.take().is_some_and(|m| m != parent) {
                return false;
            }
            match (name, args) {
                ("Iter" | "IterMut", [elem]) => {
                    return self.path(parent, "core::slice::iter") && matches!(self.nodes[*elem], Node::Scalar);
                }
                ("Range" | "RangeInclusive", [elem]) => {
                    return self.path(parent, "core::ops::range") && matches!(self.nodes[*elem], Node::Scalar);
                }
                ("Rev", [inner]) if self.path(parent, "core::iter::adapters::rev") => owner = *inner,
                ("Copied", [inner]) if self.path(parent, "core::iter::adapters::copied") => owner = *inner,
                ("Map" | "Filter", [inner, key]) if matches!(self.nodes[*key], Node::Closure(_)) => {
                    let path = if name == "Map" {
                        "core::iter::adapters::map"
                    } else {
                        "core::iter::adapters::filter"
                    };
                    if !self.path(parent, path) {
                        return false;
                    }
                    owner = *inner;
                }
                _ => return false,
            }
        }
    }

    fn helper(&self, id: Id) -> bool {
        let (function, args) = self.instance(id);
        let Node::Function(implementation, name) = self.nodes[function] else {
            return false;
        };
        let Node::Impl {
            module,
            owner,
            interface,
        } = self.nodes[implementation]
        else {
            return false;
        };
        let Some(interface) = interface else {
            return module.is_some_and(|m| self.path(m, "core::slice"))
                && matches!(self.nodes[owner], Node::Slice(elem) if matches!(self.nodes[elem], Node::Scalar))
                && matches!((name, args), ("is_sorted_by", [call]) if matches!(self.nodes[*call], Node::Closure(_)));
        };
        if !self.path(interface, "core::iter::traits::iterator::Iterator") || !self.iterator(owner, module) {
            return false;
        }
        match (name, args) {
            ("is_sorted_by", [compare]) => {
                let Node::Closure(parent) = self.nodes[*compare] else {
                    return false;
                };
                if module.is_some() {
                    return matches!(self.nodes[parent], Node::Function(..));
                }
                // The default is_sorted passes its own comparator to
                // is_sorted_by for this same receiver and trait.
                let Node::Function(base, "is_sorted") = self.nodes[parent] else {
                    return false;
                };
                matches!(self.nodes[base], Node::Impl { module: None, owner: this, interface: Some(tr) } if this == owner && tr == interface)
            }
            ("next", []) => module.is_some(),
            ("fold", [_, call]) | ("try_fold", [_, call, _]) => {
                module.is_some() && matches!(self.nodes[*call], Node::Closure(_) | Node::Function(..))
            }
            _ => false,
        }
    }
}

pub(in crate::rust::symbols) fn matches(symbol: &str) -> bool {
    fn parse(s: &str) -> Option<bool> {
        let mut v = V0::new(s);
        let mut graph = Graph::default();
        let id = graph.read(&mut v, 0)?;
        if !v.rest.is_empty() {
            let caller = graph.read(&mut v, 0)?;
            if !matches!(graph.nodes[caller], Node::Root(_)) {
                return None;
            }
        }
        Some(v.rest.is_empty() && graph.helper(id))
    }
    (symbol.starts_with("INv") || symbol.starts_with("NvX"))
        && (symbol.contains("8Iterator") || symbol.contains("12is_sorted_by"))
        && parse(symbol) == Some(true)
}

#[cfg(test)]
mod tests {
    use crate::rust::symbols::runtime_helper;

    #[test]
    fn adapter_helpers_check_the_entire_receiver_chain() {
        let name = concat!(
            "_RNvXs_NtNtNtCs77lLW6x7EPN_4core4iter8adapters6copiedINtB4_6Copied",
            "INtNtB6_6filter6FilterINtNtNtBa_5slice4iter4ItermENCNvCsbnO54ADmzyg_",
            "23rust_iterator_selection15reduce_filtered0EENtNtNtB8_6traits8iterator8Iterator4nextB1T_"
        );
        assert!(runtime_helper(name));
        for bad in [
            name.replace("4core", "4user"),
            name.replace("6copied", "6custom"),
            name.replace("6Copied", "6Custom"),
            name.replace("6filter", "6custom"),
            name.replace("4Iter", "4Walk"),
            name.replace("4next", "4last"),
            name.replace("8iterator", "8consumer"),
            name.replace("B4_", "B6_"),
            name.replace("B4_", "B_"),
            name.replace("B1T_", "B4_"),
            name.replace("Iterm", &format!("Iter{}m", "R".repeat(1024))),
            format!("{name}.llvm"),
        ] {
            assert!(!runtime_helper(&bad), "{bad}");
        }
    }
}
