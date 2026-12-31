//! Match complete Rust paths. All module names, the category of a v0
//! function, and each generic argument belong to the symbol's identity.

mod iterator;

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

/// Decode Rust v0 paths for free functions and inherent methods. A
/// backreference is an offset into the encoding without the _R prefix.
/// Only accept previously completed paths or types, never a partial name.
/// Keep the two categories separate so a type cannot name a module.
struct V0<'s> {
    rest: &'s str,
    size: usize,
    paths: HashMap<usize, String>,
    types: HashMap<usize, String>,
    root: Option<String>,
}

impl<'s> V0<'s> {
    fn new(rest: &'s str) -> Self {
        Self {
            rest,
            size: rest.len(),
            paths: HashMap::new(),
            types: HashMap::new(),
            root: None,
        }
    }

    fn eat(&mut self, prefix: &str) -> bool {
        if let Some(tail) = self.rest.strip_prefix(prefix) {
            self.rest = tail;
            true
        } else {
            false
        }
    }

    fn number(&mut self) -> Option<usize> {
        let (digits, tail) = self.rest.split_once('_')?;
        self.rest = tail;
        if digits.is_empty() {
            return Some(0);
        }
        let mut value = 0usize;
        for b in digits.bytes() {
            let n = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'z' => b - b'a' + 10,
                b'A'..=b'Z' => b - b'A' + 36,
                _ => return None,
            };
            value = value.checked_mul(62)?.checked_add(n as usize)?;
        }
        value.checked_add(1)
    }

    fn ident(&mut self) -> Option<&'s str> {
        let (name, tail) = ident(self.rest, true)?;
        self.rest = tail;
        Some(name)
    }

    fn namespace(&mut self) -> Option<String> {
        let mut offsets = Vec::new();
        while self.eat("Nt") {
            if offsets.len() >= 128 {
                return None;
            }
            offsets.push(self.size - self.rest.len() - 2);
        }
        let start = self.size - self.rest.len();
        let mut path = if self.eat("C") && self.root.is_none() {
            if self.eat("s") {
                self.number()?;
            }
            let name = self.ident()?.to_owned();
            self.root = Some(name.clone());
            self.paths.insert(start, name.clone());
            name
        } else if self.eat("B") {
            let offset = self.number()?;
            self.paths.get(&offset)?.clone()
        } else {
            return None;
        };
        for offset in offsets.into_iter().rev() {
            path.push_str("::");
            path.push_str(self.ident()?);
            self.paths.insert(offset, path.clone());
        }
        Some(path)
    }

    fn argument(&mut self, compound: bool) -> Option<String> {
        let constant = self.eat("K");
        if constant || !compound {
            return self.scalar(constant);
        }
        let start = self.size - self.rest.len();
        if self.eat("B") {
            let offset = self.number()?;
            return self.types.get(&offset).cloned();
        }
        let ty = self.argument_type()?;
        self.types.insert(start, ty.clone());
        Some(ty)
    }

    fn argument_type(&mut self) -> Option<String> {
        if self.rest.starts_with("INtNtC") || self.rest.starts_with("INtNtNtC") {
            // The external crate has its own root. A backreference into
            // the function's local namespace cannot stand for core.
            let mut external = Self::new(self.rest.strip_prefix('I')?);
            let path = external.namespace()?;
            self.rest = external.rest;
            let mut payload = || {
                if self.eat("u") {
                    Some("()".to_owned())
                } else {
                    self.scalar(false)
                }
            };
            let args = match path.as_str() {
                "core::option::Option" | "core::task::poll::Poll" => payload()?,
                "core::result::Result" => format!("{},{}", payload()?, payload()?),
                _ => return None,
            };
            return self.eat("E").then(|| format!("::{path}<{args}>"));
        }
        if self.eat("T") {
            let mut fields = vec![self.scalar(false)?, self.scalar(false)?];
            while !self.eat("E") {
                fields.push(self.scalar(false)?);
            }
            return Some(format!("({})", fields.join(",")));
        }
        let prefix = if self.eat("R") {
            "&"
        } else if self.eat("Q") {
            "&mut "
        } else if self.eat("P") {
            "*const "
        } else if self.eat("O") {
            "*mut "
        } else {
            ""
        };
        let ty = if prefix.starts_with('&') && self.eat("e") {
            "str".to_owned()
        } else if prefix.starts_with('&') && self.eat("S") {
            format!("[{}]", self.scalar(false)?)
        } else if self.eat("A") {
            let elem = self.scalar(false)?;
            // Array lengths are usize constants without the argument tag K.
            let len = self.scalar(true)?;
            format!("[{elem};{}]", len.strip_suffix("usize")?)
        } else {
            self.named_type()?
        };
        Some(format!("{prefix}{ty}"))
    }

    fn named_type(&mut self) -> Option<String> {
        if self.rest.starts_with(['N', 'B', 'I']) {
            // A local record argument is relative to the function's
            // crate. Its own generic arguments must remain primitive.
            let generic = self.eat("I");
            let full = self.namespace()?;
            let mut path = full.strip_prefix(self.root.as_deref()?)?.strip_prefix("::")?.to_owned();
            if generic {
                path.push_str(&self.arguments(false)?);
            }
            return Some(path);
        }
        self.scalar(false)
    }

    fn scalar(&mut self, constant: bool) -> Option<String> {
        let (ty, tail) = self.rest.split_at_checked(1)?;
        self.rest = tail;
        let ty = match ty {
            "a" => "i8",
            "b" => "bool",
            "c" => "char",
            "d" if !constant => "f64",
            "f" if !constant => "f32",
            "h" => "u8",
            "i" => "isize",
            "j" => "usize",
            "l" => "i32",
            "m" => "u32",
            "n" if !constant => "i128",
            "o" if !constant => "u128",
            "s" => "i16",
            "t" => "u16",
            "x" => "i64",
            "y" => "u64",
            _ => return None,
        };
        if !constant {
            return Some(ty.into());
        }
        let negative = ty.starts_with('i') && self.eat("n");
        let (digits, tail) = self.rest.split_once('_')?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let n = u64::from_str_radix(digits, 16).ok()?;
        self.rest = tail;
        Some(match (ty, n) {
            ("bool", 0) => "false".into(),
            ("bool", 1) => "true".into(),
            ("bool", _) => return None,
            (_, 0) if negative => return None,
            _ if negative => format!("-{n}{ty}"),
            _ => format!("{n}{ty}"),
        })
    }

    fn arguments(&mut self, compound: bool) -> Option<String> {
        let mut args = self.argument(compound)?;
        while !self.eat("E") {
            // Bound expansion when a long type is repeated by backreference.
            if args.len() > 65536 {
                return None;
            }
            args.push(',');
            args.push_str(&self.argument(compound)?);
        }
        Some(format!("<{args}>"))
    }

    fn interface(&mut self, implementation: Option<bool>) -> Option<String> {
        if implementation == Some(true) && (self.rest.starts_with("INtNtC") || self.rest.starts_with("INtNtNtC")) {
            let mut external = Self::new(self.rest.strip_prefix('I')?);
            let path = external.namespace()?;
            let expected = if path == super::conversion::FROM {
                "from"
            } else {
                super::operators::standard(&path).filter(|op| op.has_rhs())?.method
            };
            self.rest = external.rest;
            let input = self.named_type()?;
            if !self.eat("E") || ident(self.rest, true)?.0 != expected {
                return None;
            }
            return Some(format!("{path}<{input}>"));
        }
        // A standard trait impl names core as a second crate. Parse its path in
        // isolation so a backreference to the owner cannot supply it,
        // and leave the original root for the instantiating crate.
        if let Some(concrete) = implementation
            && (self.rest.starts_with("NtNtNtC") || self.rest.starts_with("NtNtC"))
        {
            let mut external = Self::new(self.rest);
            let path = external.namespace()?;
            let expected = match path.as_str() {
                super::drops::TRAIT if concrete => "drop",
                super::drops::TRAIT => "pin_drop",
                super::future::custom::TRAIT if concrete => "poll",
                super::derive::PARTIAL_EQ if concrete => "eq",
                super::derive::PARTIAL_EQ => "ne",
                super::derive::DEFAULT if concrete => "default",
                super::derive::CLONE if concrete => "clone",
                super::derive::CLONE => "clone_from",
                _ if concrete => super::operators::standard(&path)?.method,
                _ => return None,
            };
            if ident(external.rest, true)?.0 != expected {
                return None;
            }
            self.rest = external.rest;
            return Some(path);
        }
        let generic = self.eat("I");
        let mut interface = self.namespace()?;
        if generic {
            interface.push_str(&self.arguments(false)?);
        }
        let root = self.root.as_deref()?;
        let local = interface.strip_prefix(root)?.strip_prefix("::")?;
        // A local module named core cannot name an external standard trait.
        (!matches!(local, super::drops::TRAIT | super::future::custom::TRAIT)
            && !super::derive::standard(local)
            && super::methods::base(local) != super::conversion::FROM
            && super::operators::standard(super::methods::base(local)).is_none())
        .then(|| local.to_owned())
    }

    // A size-optimized build may share one copy of Ready<T>::poll
    // between several async bodies. Both the owner and the trait refer
    // back to core, followed by an optional instantiating crate.
    fn ready_poll(mut self) -> Option<()> {
        if !self.eat("NvX") {
            return None;
        }
        if self.eat("s") {
            self.number()?;
        }
        if self.namespace()? != "core::future::ready"
            || !self.eat("I")
            || self.namespace()? != "core::future::ready::Ready"
        {
            return None;
        }
        if !self.eat("u") {
            self.argument_type()?;
        }
        if !self.eat("E") || self.namespace()? != super::future::custom::TRAIT || self.ident()? != "poll" {
            return None;
        }
        self.end_of_helper()
    }

    // A string pattern can remain a call to the Pattern trait method,
    // or to the inherent method on str. Byte slices can delegate their
    // comparison to SlicePartialEq<u8> for u8.
    fn strip_helper(mut self) -> Option<()> {
        let pattern = self.eat("NvX");
        if !pattern && !self.eat("INvM") {
            return None;
        }
        if self.eat("s") {
            self.number()?;
        }
        if pattern {
            match self.namespace()?.as_str() {
                "core::str::pattern"
                    if (self.eat("Re") || self.eat("c"))
                        && self.namespace()? == "core::str::pattern::Pattern"
                        && matches!(self.ident()?, "strip_prefix_of" | "strip_suffix_of") => {}
                "core::slice::cmp"
                    if self.eat("hI")
                        && self.namespace()? == "core::slice::cmp::SlicePartialEq"
                        && self.eat("hE")
                        && self.ident()? == "equal_same_length" => {}
                _ => return None,
            }
            return self.end_of_core_helper();
        }
        let string = match self.namespace()?.as_str() {
            "core::str" if self.eat("e") => true,
            "core::slice" if self.eat("Sh") => false,
            _ => return None,
        };
        if !matches!(self.ident()?, "strip_prefix" | "strip_suffix") {
            return None;
        }
        if string {
            if !(self.eat("Re") || self.eat("c")) {
                return None;
            }
        } else if self.eat("Ah") {
            self.scalar(true)?.strip_suffix("usize")?;
        } else if !self.eat("Sh") {
            return None;
        }
        if !self.eat("E") {
            return None;
        }
        self.end_of_core_helper()
    }

    // The concrete iterator carried by the byte deque helpers.
    fn copied_bytes(&mut self) -> Option<()> {
        (self.eat("I")
            && self.namespace()? == "core::iter::adapters::copied::Copied"
            && self.eat("I")
            && self.namespace()? == "core::slice::iter::Iter"
            && self.eat("hEE"))
        .then_some(())
    }

    fn copied_size_hint(mut self) -> Option<()> {
        if !self.eat("NvX") {
            return None;
        }
        if self.eat("s") {
            self.number()?;
        }
        if self.namespace()? != "core::iter::adapters::copied" {
            return None;
        }
        self.copied_bytes()?;
        if self.namespace()? != "core::iter::traits::iterator::Iterator" || self.ident()? != "size_hint" {
            return None;
        }
        self.end_of_core_helper()
    }

    // Size optimization can leave the allocation library's method
    // out of line, particularly when it copies a fixed-size array.
    fn deque_helper(mut self) -> Option<()> {
        let generic = self.eat("I");
        let implementation = self.eat("NvX");
        if !implementation && !self.eat("NvM") {
            return None;
        }
        if self.eat("s") {
            self.number()?;
        }
        let specialized = implementation && !generic;
        let module = if specialized {
            "alloc::collections::vec_deque::spec_extend"
        } else {
            "alloc::collections::vec_deque"
        };
        if self.namespace()? != module
            || !self.eat("I")
            || self.namespace()? != "alloc::collections::vec_deque::VecDeque"
        {
            return None;
        }
        let array = self.eat("A");
        let byte = self.scalar(false)? == "u8" && !array;
        if array {
            self.scalar(true)?.strip_suffix("usize")?;
        }
        if !self.eat("E") {
            return None;
        }
        if !generic && !implementation {
            let name = self.ident()?;
            if !(deque_method(name) || byte && name == "reserve") {
                return None;
            }
            return self.end_of_helper();
        }

        // SpecExtend takes the iterator as a trait argument. Extend and
        // the two write_iter helpers take it as a method argument.
        if !byte {
            return None;
        }
        if specialized
            && (!self.eat("I")
                || self.namespace()? != "alloc::collections::vec_deque::spec_extend::SpecExtend"
                || !self.eat("h"))
        {
            return None;
        }
        // Start a separate namespace for core, preserving offsets into
        // the complete symbol for backreferences within the iterator.
        let mut core = Self::new(self.rest);
        core.size = self.size;
        if generic {
            if implementation {
                if !core.eat("I")
                    || core.namespace()? != "core::iter::traits::collect::Extend"
                    || !core.eat("hE")
                    || core.ident()? != "extend"
                {
                    return None;
                }
            } else if !matches!(core.ident()?, "write_iter" | "write_iter_wrapping") {
                return None;
            }
        }
        core.copied_bytes()?;
        if !core.eat("E") || specialized && core.ident()? != "spec_extend" {
            return None;
        }
        core.end_of_helper()
    }

    // An outlined copy_within can itself call core::slice::index::range.
    // Both take a single range argument over usize, referring back to core.
    fn slice_helper(mut self) -> Option<()> {
        let generic = self.eat("I");
        if !self.eat("Nv") {
            return None;
        }
        if generic && self.eat("Nv") {
            // swap_with_slice can call a nested helper specialized to
            // chunks the size of a pointer (four bytes on Thumb).
            if self.namespace()? != "core::ptr"
                || self.ident()? != "swap_nonoverlapping_bytes"
                || self.ident()? != "swap_nonoverlapping_chunks"
                || !self.eat("Kj4_E")
            {
                return None;
            }
            return self.end_of_core_helper();
        }
        if self.eat("M") {
            if self.eat("s") {
                self.number()?;
            }
            match self.namespace()?.as_str() {
                "core::slice" if self.eat("S") => {}
                "core::slice::ascii" if !generic && self.eat("Sh") && super::string::ascii_method(self.ident()?) => {
                    return self.end_of_core_helper();
                }
                "core::str" if !generic && self.eat("e") && super::string::ascii_method(self.ident()?) => {
                    return self.end_of_core_helper();
                }
                _ => return None,
            }
            self.scalar(false)?;
            match (generic, self.ident()?) {
                (
                    false,
                    "swap_with_slice" | "copy_from_slice" | "clone_from_slice" | "starts_with" | "ends_with"
                    | "split_at" | "binary_search" | "rotate_left" | "rotate_right",
                ) => {
                    return self.end_of_core_helper();
                }
                (true, "copy_within") => {}
                _ => return None,
            }
        } else {
            match (self.namespace()?.as_str(), generic, self.ident()?) {
                ("core::slice", true, "copy_from_slice_impl")
                | ("core::slice::rotate", true, "ptr_rotate" | "ptr_rotate_dispatch" | "ptr_rotate_memmove") => {
                    self.scalar(false)?;
                    if !self.eat("E") {
                        return None;
                    }
                    return self.end_of_core_helper();
                }
                ("core::slice::index", false, "into_slice_range" | "try_into_slice_range") => {
                    return self.end_of_core_helper();
                }
                ("core::slice::index", true, "range") => {}
                _ => return None,
            }
        }
        if self.eat("I") {
            let range = self.namespace()?;
            if !matches!(
                range.strip_prefix("core::ops::range::")?,
                "Range" | "RangeFrom" | "RangeTo" | "RangeInclusive" | "RangeToInclusive"
            ) || !self.eat("jE")
            {
                return None;
            }
        } else if self.namespace()? != "core::ops::range::RangeFull" {
            return None;
        }
        if !self.eat("E") {
            return None;
        }
        self.end_of_core_helper()
    }

    // A build of core can leave these scalar operations out of line.
    // Require the complete inherent impl, owner, argument and method.
    fn nonzero_helper(mut self) -> Option<()> {
        if !self.eat("NvM") {
            return None;
        }
        if self.eat("s") {
            self.number()?;
        }
        if self.namespace()? != "core::num::nonzero"
            || !self.eat("I")
            || self.namespace()? != "core::num::nonzero::NonZero"
            || !matches!(
                self.scalar(false)?.as_str(),
                "u8" | "i8" | "u16" | "i16" | "u32" | "i32" | "u64" | "i64" | "isize" | "usize"
            )
            || !self.eat("E")
            || !matches!(self.ident()?, "new" | "get")
        {
            return None;
        }
        self.end_of_core_helper()
    }

    // The owner and the Try residual can both refer back to the
    // variant type. Decode those backreferences in the original path.
    fn variant_helper(mut self) -> Option<()> {
        let inherent = self.eat("NvM");
        if !inherent && !self.eat("NvX") {
            return None;
        }
        if self.eat("s") {
            self.number()?;
        }
        let (owner, result) = match self.namespace()?.as_str() {
            "core::option" => ("core::option::Option", false),
            "core::result" => ("core::result::Result", true),
            _ => return None,
        };
        if !self.eat("I") || self.namespace()? != owner {
            return None;
        }
        for _ in 0..=usize::from(result) {
            if !self.eat("u") {
                self.argument(true)?;
            }
        }
        if !self.eat("E") {
            return None;
        }
        if inherent {
            match self.ident()? {
                "unwrap_or" | "unwrap_or_default" | "copied" | "cloned" => (),
                "is_none" | "is_some" if !result => (),
                "is_err" | "is_ok" | "ok" | "err" if result => (),
                _ => return None,
            }
        } else if self.eat("I") {
            if self.namespace()? != "core::ops::try_trait::FromResidual"
                || !self.eat("I")
                || self.namespace()? != owner
                || self.namespace()? != "core::convert::Infallible"
            {
                return None;
            }
            if result && !self.eat("u") {
                self.argument(true)?;
            }
            if !self.eat("EE") || self.ident()? != "from_residual" {
                return None;
            }
        } else if self.namespace()? != "core::ops::try_trait::Try" || self.ident()? != "branch" {
            return None;
        }
        self.end_of_core_helper()
    }

    // Ordering predicates can appear as standalone functions, or as
    // the argument of is_some_and and the owner of FnOnce::call_once.
    // Decode nested paths in place so their backreferences retain the
    // offsets of the enclosing symbol.
    fn ordering_method(&mut self, predicate: bool) -> Option<()> {
        if !self.eat("NvM") {
            return None;
        }
        if self.eat("s") {
            self.number()?;
        }
        if self.namespace()? != "core::cmp" || self.namespace()? != "core::cmp::Ordering" {
            return None;
        }
        match self.ident()? {
            "is_lt" | "is_le" | "is_gt" | "is_ge" | "is_eq" | "is_ne" => Some(()),
            "as_raw" | "reverse" if !predicate => Some(()),
            _ => None,
        }
    }

    // In a size-optimized build, <Ordering as PartialOrd>::lt may
    // call partial_cmp, then Option::is_some_and(Ordering::is_lt).
    fn ordering_helper(mut self) -> Option<()> {
        if self.eat("INvM") {
            if self.eat("s") {
                self.number()?;
            }
            if self.namespace()? != "core::option"
                || !self.eat("I")
                || self.namespace()? != "core::option::Option"
                || self.namespace()? != "core::cmp::Ordering"
                || !self.eat("E")
                || self.ident()? != "is_some_and"
            {
                return None;
            }
            self.ordering_method(true)?;
            if !self.eat("E") {
                return None;
            }
        } else if self.eat("NvY") {
            if self.rest.starts_with("NvM") {
                self.ordering_method(true)?;
                if !self.eat("I")
                    || self.namespace()? != "core::ops::function::FnOnce"
                    || !self.eat("T")
                    || self.namespace()? != "core::cmp::Ordering"
                    || !self.eat("EE")
                    || self.ident()? != "call_once"
                {
                    return None;
                }
            } else if self.namespace()? != "core::cmp::Ordering"
                || self.namespace()? != "core::cmp::PartialOrd"
                || !matches!(self.ident()?, "lt" | "le" | "gt" | "ge")
            {
                return None;
            }
        } else if self.eat("NvX") {
            if self.eat("s") {
                self.number()?;
            }
            match self.namespace()?.as_str() {
                "core::cmp" if self.namespace()? == "core::cmp::Ordering" => (),
                "core::cmp::impls" if self.scalar(false)? == "i8" => (),
                _ => return None,
            }
            match (self.namespace()?.as_str(), self.ident()?) {
                ("core::cmp::PartialOrd", "partial_cmp") | ("core::cmp::Ord", "cmp") => (),
                _ => return None,
            }
        } else {
            self.ordering_method(false)?;
        }
        self.end_of_core_helper()
    }

    // At -Oz the modular inverse can be a separate nested function.
    // Both enclosing value namespaces are part of its identity.
    fn align_offset_helper(mut self) -> Option<()> {
        (self.eat("NvNv")
            && self.namespace()? == "core::ptr"
            && self.ident()? == "align_offset"
            && self.ident()? == "mod_inv"
            && self.rest.is_empty())
        .then_some(())
    }

    fn end_of_core_helper(mut self) -> Option<()> {
        if self.rest.starts_with('B') {
            return (self.namespace()? == "core" && self.rest.is_empty()).then_some(());
        }
        self.end_of_helper()
    }

    fn end_of_helper(mut self) -> Option<()> {
        if self.eat("C") {
            if self.eat("s") {
                self.number()?;
            }
            self.ident()?;
        }
        self.rest.is_empty().then_some(())
    }

    // Default for scalar tuples, arrays, pointers and options can
    // remain out of line at low optimization levels.
    fn default_helper(mut self) -> Option<()> {
        if !self.eat("NvX") {
            return None;
        }
        if self.eat("s") {
            self.number()?;
        }
        // A block-local struct is nested under a value (Nv), not a
        // module (Nt). Follow only an owner in that exact function.
        let function = self.size - self.rest.len();
        if self.eat("Nv") {
            self.namespace()?;
            self.ident()?;
            if !self.eat("NtB") || self.number()? != function {
                return None;
            }
            self.ident()?;
            if self.interface(Some(true))? != super::derive::DEFAULT || self.ident()? != "default" {
                return None;
            }
            if !self.rest.is_empty() && self.namespace()? != self.root.as_deref()? {
                return None;
            }
            return self.rest.is_empty().then_some(());
        }
        match self.namespace()?.as_str() {
            "core::array" if self.rest.starts_with('A') => self.argument_type()?,
            "core::tuple" if self.rest.starts_with('T') => self.argument_type()?,
            "core::ptr::const_ptr" if self.eat("P") => self.scalar(false)?,
            "core::ptr::mut_ptr" if self.eat("O") => self.scalar(false)?,
            "core::option" if self.eat("I") && self.namespace()? == "core::option::Option" => {
                let payload = self.scalar(false)?;
                if !self.eat("E") {
                    return None;
                }
                payload
            }
            _ => return None,
        };
        if self.namespace()? != super::derive::DEFAULT || self.ident()? != "default" {
            return None;
        }
        self.end_of_helper()
    }

    // rustc can emit a separate blanket PartialEq implementation for
    // references. The impl and trait belong to core, while the pointee
    // and optional instantiating crate share a second namespace.
    fn reference_eq(mut self) -> Option<()> {
        if !self.eat("NvX") {
            return None;
        }
        if self.eat("s") {
            self.number()?;
        }
        if self.namespace()? != "core::cmp::impls" || !self.eat("R") {
            return None;
        }
        let mut owner = Self::new(self.rest);
        owner.size = self.size;
        let generic = owner.eat("I");
        if !owner.namespace()?.contains("::") {
            return None;
        }
        if generic {
            owner.arguments(false)?;
        }
        self.rest = owner.rest;
        if self.namespace()? != super::derive::PARTIAL_EQ || !matches!(self.ident()?, "eq" | "ne") {
            return None;
        }
        owner.rest = self.rest;
        if !owner.rest.is_empty() && owner.namespace()? != owner.root.as_deref()? {
            return None;
        }
        owner.rest.is_empty().then_some(())
    }

    fn function(mut self, instantiates: impl FnOnce(&str, &str) -> bool) -> Option<(String, Option<bool>)> {
        let generic = self.eat("I");
        if !self.eat("Nv") {
            return None;
        }
        let implementation = self.eat("X");
        let default = !implementation && self.eat("Y");
        let method = implementation || default || self.eat("M");
        if method && !default {
            if self.eat("s") {
                self.number()?;
            }
            // The impl's lexical module can differ from the type's module.
            self.namespace()?;
        }
        let generic_owner = method && self.eat("I");
        let mut name = self.namespace()?;
        if generic_owner {
            name.push_str(&self.arguments(false)?);
        }
        if method && !name.contains("::") {
            return None;
        }
        if implementation || default {
            // X denotes the concrete impl, Y a default method from the trait.
            let interface = self.interface((!generic).then_some(implementation))?;
            let root = self.root.as_deref()?;
            let owner = name.strip_prefix(root)?.strip_prefix("::")?;
            name = format!("{root}::<{owner} as {interface}>");
        }
        name.push_str("::");
        name.push_str(self.ident()?);
        if generic {
            name.push_str("::");
            name.push_str(&self.arguments(true)?);
        }
        // An out-of-line generic free function can be instantiated in
        // another crate. Accept only a complete crate root recorded for
        // this exact specialization by the Cargo source. Otherwise
        // require a backreference to the defining root.
        if generic && !method && self.eat("C") {
            if self.eat("s") {
                self.number()?;
            }
            if !instantiates(&name, self.ident()?) {
                return None;
            }
        } else if !self.rest.is_empty() && self.namespace()? != self.root.as_deref()? {
            return None;
        }
        self.rest.is_empty().then_some((name, Some(method)))
    }
}

const LEGACY_CLOSURE: &str = "28_$u7b$$u7b$closure$u7d$$u7d$";

fn legacy_hash(suffix: &str) -> bool {
    suffix
        .strip_prefix("17h")
        .and_then(|s| s.strip_suffix('E'))
        .is_some_and(|h| h.len() == 16 && h.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn plain(path: &str) -> bool {
    path.split("::")
        .all(|part| !part.is_empty() && part.bytes().all(|c| c == b'_' || c.is_ascii_alphanumeric()))
}

pub(super) fn legacy_free(krate: &str, path: &str) -> Option<String> {
    use std::fmt::Write;
    if !plain(krate) || !plain(path) {
        return None;
    }
    let mut prefix = format!("_ZN{}{krate}", krate.len());
    for part in path.split("::") {
        write!(prefix, "{}{part}", part.len()).unwrap();
    }
    Some(prefix)
}

/// A nested item in a function, constant or static can have exactly the
/// legacy spelling of a module item or method. Check every parent, but
/// leave the value itself eligible. Rust v0 identifies each namespace.
fn ambiguous_legacy(prog: &Program, symbol: &str) -> bool {
    if prog.rust_legacy_ambiguous.is_empty() {
        return false;
    }
    let Some(mut tail) = symbol.strip_prefix("_ZN") else {
        return false;
    };
    while let Some((_, rest)) = ident(tail, false) {
        if legacy_hash(rest) {
            break;
        }
        if prog
            .rust_legacy_ambiguous
            .contains(&symbol[..symbol.len() - rest.len()])
        {
            return true;
        }
        tail = rest;
    }
    // An escaped impl component can hold entire paths (including
    // generic arguments). Rust uses the same app..Scope..A for an A
    // inside fn Scope and an A in mod Scope. Check each parent of
    // each path against the same length-prefixed names as above.
    if tail.contains("..") {
        use std::fmt::Write;
        for part in tail.split('$') {
            let Some((krate, path)) = part.split_once("..") else {
                continue;
            };
            let Some((parents, _)) = path.rsplit_once("..") else {
                continue;
            };
            let mut prefix = format!("_ZN{}{krate}", krate.len());
            for parent in parents.split("..") {
                write!(prefix, "{}{parent}", parent.len()).unwrap();
                if prog.rust_legacy_ambiguous.contains(&prefix) {
                    return true;
                }
            }
        }
    }
    false
}

/// A concrete impl keeps the Rust arguments even in legacy symbols.
/// Local records carry their full crate path. A usize is printed with
/// an underscore before the suffix, distinct from a type parameter.
fn legacy_concrete(krate: &str, path: &str) -> Option<String> {
    let Some((base, args)) = path.split_once('<') else {
        return plain(path).then(|| path.to_owned());
    };
    if !plain(base) {
        return None;
    }
    let mut params = Vec::new();
    for arg in args.strip_suffix('>')?.split(',') {
        if super::primitive_name(arg) {
            params.push(arg.to_owned());
        } else if let Some(n) = arg.strip_suffix("usize")
            && !n.is_empty()
            && n.bytes().all(|b| b.is_ascii_digit())
        {
            params.push(format!("{n}_usize"));
        } else if plain(arg) && arg.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            params.push(format!("{krate}..{}", arg.replace("::", "..")));
        } else {
            return None;
        }
    }
    Some(format!("{base}$LT${}$GT$", params.join("$C$")))
}

/// For a generic impl, the symbol carries the original parameter
/// names. Matching it also requires the complete set of callers.
fn legacy_generic<'a>(owner: &'a str, bindings: &super::impls::Bindings<'_>) -> Option<(&'a str, String)> {
    let (owner, params) = if bindings.is_empty() {
        (owner, String::new())
    } else {
        // Only direct parameters of the owner, in the order of its
        // declaration. The legacy spelling uses _ for a const parameter.
        let (base, concrete) = owner.split_once('<')?;
        let mut arguments = Vec::new();
        let mut names = Vec::new();
        for (i, (param, arg)) in bindings.iter().enumerate() {
            if param.positions != [i] || !plain(param.param.name) {
                return None;
            }
            arguments.push(arg.text.as_str());
            names.push(if param.param.constant.is_some() {
                "_"
            } else {
                param.param.name
            });
        }
        if concrete.strip_suffix('>')? != arguments.join(",") {
            return None;
        }
        (base, format!("$LT${}$GT$", names.join("$C$")))
    };
    Some((owner, params))
}

/// Rust's legacy mangler sometimes puts the entire impl in one escaped
/// identifier. Its spelling depends on where the impl was written. Build
/// the exact path from source rather than discarding the lexical module.
pub(super) fn legacy_method(
    krate: &str,
    module: &str,
    owner: &str,
    interface: Option<&str>,
    method: &str,
    default: bool,
    bindings: &super::impls::Bindings<'_>,
) -> Option<String> {
    use std::fmt::Write;

    if !plain(krate)
        || !plain(method)
        || !module.is_empty() && !plain(module)
        || interface.is_some_and(|t| t.starts_with("core::") || t.starts_with("std::"))
    {
        return None;
    }
    // An inherent method without arguments in its owner's module
    // already has an ordinary path, handled by decode_with.
    let parent = |path: &str| path.rsplit_once("::").map_or("", |(m, _)| m) == module;
    if interface.is_none() && !owner.contains('<') && parent(owner) {
        return None;
    }
    let owner = if bindings.is_empty() {
        legacy_concrete(krate, owner)?
    } else {
        // The substituted trait path alone cannot tell a fixed argument
        // from one that comes from a parameter of the owner.
        if default || interface.is_some_and(|t| t.contains('<')) {
            return None;
        }
        let (base, params) = legacy_generic(owner, bindings)?;
        if !plain(base) {
            return None;
        }
        format!("{base}{params}")
    };
    let owner = owner.as_str();
    let interface = match interface {
        Some(path) => Some(legacy_concrete(krate, path)?),
        None => None,
    };
    let interface = interface.as_deref();
    let escaped = |path: &str| format!("{krate}..{}", path.replace("::", ".."));
    let mut prefix = String::from("_ZN");
    let mut component = |part: &str| write!(prefix, "{}{}", part.len(), part).unwrap();
    if default {
        component(krate);
        for part in interface?.split("::") {
            component(part);
        }
    } else if let Some(t) = interface
        && (parent(owner) || parent(t))
    {
        component(&format!("_$LT${}$u20$as$u20${}$GT$", escaped(owner), escaped(t)));
    } else {
        component(krate);
        for part in module.split("::").filter(|s| !s.is_empty()) {
            component(part);
        }
        if interface.is_none() && parent(owner) {
            component(owner.rsplit("::").next()?);
        } else {
            let trait_part = interface
                .map(|t| format!("{}$u20$for$u20$", escaped(t)))
                .unwrap_or_default();
            component(&format!("_$LT$impl$u20${trait_part}{}$GT$", escaped(owner)));
        }
    }
    component(method);
    Some(prefix)
}

/// A Future implementation names the standard trait in core, even
/// when the source imported it under another name.
pub(super) fn legacy_poll(
    krate: &str,
    module: &str,
    owner: &str,
    bindings: &super::impls::Bindings<'_>,
) -> Option<String> {
    let (owner, params) = legacy_generic(owner, bindings)?;
    if !plain(krate) || !plain(owner) || !module.is_empty() && !plain(module) {
        return None;
    }
    let path = format!("{krate}..{}{params}", owner.replace("::", ".."));
    let (scope, item) = if owner.rsplit_once("::").map_or("", |(m, _)| m) == module {
        (
            String::new(),
            format!("_$LT${path}$u20$as$u20$core..future..future..Future$GT$"),
        )
    } else {
        let mut scope = format!("{}{krate}", krate.len());
        for part in module.split("::").filter(|s| !s.is_empty()) {
            scope.push_str(&format!("{}{part}", part.len()));
        }
        (
            scope,
            format!("_$LT$impl$u20$core..future..future..Future$u20$for$u20${path}$GT$"),
        )
    };
    Some(format!("_ZN{scope}{}{item}4poll", item.len()))
}

fn decode(s: &str) -> Option<(String, Option<bool>)> {
    decode_with(s, |_, _| false)
}

/// Require an explicit instantiating crate, even if a symbol without
/// that suffix would normally be a candidate for this generic body.
pub(crate) fn instantiated_by(prog: &Program, symbol: &str, name: &str, krate: &str) -> bool {
    let mut observed = false;
    let decoded = decode_with(symbol, |_, caller| {
        observed = caller == krate;
        observed
    });
    observed && decoded.is_some_and(|(path, method)| method == Some(false) && path == symbol_path(prog, name))
}

fn decode_with(s: &str, instantiates: impl FnOnce(&str, &str) -> bool) -> Option<(String, Option<bool>)> {
    if let Some(rest) = s.strip_prefix("_R") {
        return V0::new(rest).function(instantiates);
    }
    // Legacy: _ZN <crate> [<module> ...] <function> 17h <16 hex digits> E.
    let (krate, mut s) = ident(s.strip_prefix("_ZN")?, false)?;
    let mut name = krate.to_owned();
    loop {
        let (segment, tail) = ident(s, false)?;
        name.push_str("::");
        name.push_str(segment);
        if legacy_hash(tail) {
            return Some((name, None));
        }
        s = tail;
    }
}

// Legacy mangling erases the concrete types. Check the exact escaped
// inherent slice owner and hash, but never infer a signature from them.
fn legacy_slice_helper(symbol: &str) -> bool {
    if let Some(suffix) =
        symbol.strip_prefix("_ZN63_$LT$A$u20$as$u20$core..slice..cmp..SlicePartialEq$LT$B$GT$$GT$17equal_same_length")
    {
        return legacy_hash(suffix);
    }
    if let Some(rest) = symbol.strip_prefix("_ZN4core3str21_$LT$impl$u20$str$GT$") {
        return ident(rest, false).is_some_and(|(name, suffix)| {
            (matches!(name, "strip_prefix" | "strip_suffix") || super::string::ascii_method(name))
                && legacy_hash(suffix)
        });
    }
    if let Some(rest) = symbol.strip_prefix("_ZN4core5slice5ascii30_$LT$impl$u20$$u5b$u8$u5d$$GT$") {
        return ident(rest, false)
            .is_some_and(|(name, suffix)| super::string::ascii_method(name) && legacy_hash(suffix));
    }
    if let Some(suffix) = symbol.strip_prefix("_ZN4core3ptr25swap_nonoverlapping_bytes26swap_nonoverlapping_chunks") {
        return legacy_hash(suffix);
    }
    if let Some(suffix) = symbol.strip_prefix("_ZN4core5slice20copy_from_slice_impl") {
        return legacy_hash(suffix);
    }
    if let Some(rest) = symbol.strip_prefix("_ZN4core5slice6rotate") {
        return ident(rest, false).is_some_and(|(name, suffix)| {
            matches!(name, "ptr_rotate" | "ptr_rotate_dispatch" | "ptr_rotate_memmove") && legacy_hash(suffix)
        });
    }
    if let Some(rest) = symbol.strip_prefix("_ZN4core5slice5index") {
        return ident(rest, false).is_some_and(|(name, suffix)| {
            matches!(name, "range" | "into_slice_range" | "try_into_slice_range") && legacy_hash(suffix)
        });
    }
    let Some(rest) = symbol.strip_prefix("_ZN4core5slice29_$LT$impl$u20$$u5b$T$u5d$$GT$") else {
        return false;
    };
    let Some((name, suffix)) = ident(rest, false) else {
        return false;
    };
    if name == "partition_point" {
        return legacy_hash(suffix.strip_prefix(LEGACY_CLOSURE).unwrap_or(suffix));
    }
    matches!(
        name,
        "copy_within"
            | "rotate_left"
            | "rotate_right"
            | "fill_with"
            | "swap_with_slice"
            | "copy_from_slice"
            | "clone_from_slice"
            | "strip_prefix"
            | "strip_suffix"
            | "starts_with"
            | "ends_with"
            | "split_at"
            | "binary_search"
    ) && legacy_hash(suffix)
}

fn deque_method(name: &str) -> bool {
    matches!(
        name,
        "len"
            | "is_empty"
            | "clear"
            | "truncate"
            | "capacity"
            | "front"
            | "front_mut"
            | "back"
            | "back_mut"
            | "get"
            | "get_mut"
            | "pop_front"
            | "pop_back"
            | "push_front"
            | "push_back"
            | "push_front_mut"
            | "push_back_mut"
    )
}

fn deque_helper(symbol: &str) -> bool {
    // The legacy trait paths omit the concrete iterator and item type.
    // Check the full escaped impl and method before following the code.
    if let Some(hash) = symbol.strip_prefix(concat!(
        "_ZN117_$LT$alloc..collections..vec_deque..VecDeque$LT$T$C$A$GT$$u20$as$u20$",
        "core..iter..traits..collect..Extend$LT$T$GT$$GT$6extend"
    )) {
        return legacy_hash(hash);
    }
    if let Some(hash) = symbol.strip_prefix(concat!(
        "_ZN140_$LT$alloc..collections..vec_deque..VecDeque$LT$T$C$A$GT$$u20$as$u20$",
        "alloc..collections..vec_deque..spec_extend..SpecExtend$LT$T$C$I$GT$$GT$11spec_extend"
    )) {
        return legacy_hash(hash);
    }
    if !symbol.contains("5alloc11collections9vec_deque") {
        return false;
    }
    if let Some(rest) = symbol.strip_prefix("_ZN5alloc11collections9vec_deque21VecDeque$LT$T$C$A$GT$") {
        return ident(rest, false).is_some_and(|(name, suffix)| {
            (deque_method(name) || matches!(name, "reserve" | "write_iter" | "write_iter_wrapping"))
                && legacy_hash(suffix)
        });
    }
    symbol
        .strip_prefix("_R")
        .is_some_and(|s| V0::new(s).deque_helper().is_some())
}

/// The target of a local Arm memcpy wrapper. Only follow this code
/// directly when the source has no copy event to match at the wrapper.
pub(crate) fn compiler_memcpy(symbol: &str) -> bool {
    symbol.contains("17compiler_builtins3mem6memcpy")
        && decode(symbol).is_some_and(|(name, method)| method != Some(true) && name == "compiler_builtins::mem::memcpy")
}

/// Operations modeled by the source frontend can remain out of line
/// in the binary. They require the actual code at the target address.
pub(crate) fn runtime_helper(symbol: &str) -> bool {
    matches!(
        symbol,
        "__aeabi_uread4" | "__aeabi_uread8" | "__aeabi_uwrite4" | "__aeabi_uwrite8"
    ) || legacy_slice_helper(symbol)
        || (symbol.contains("4core3str8converts")
            && decode(symbol).is_some_and(|(name, method)| {
                method != Some(true)
                    && matches!(name.as_str(), "core::str::converts::from_utf8" | "core::str::converts::from_utf8_mut")
            }))
        || (symbol.contains("4core5slice6memchr")
            && decode(symbol).is_some_and(|(name, method)| {
                method != Some(true)
                    && matches!(name.as_str(), "core::slice::memchr::memchr_naive" | "core::slice::memchr::memchr_aligned")
            }))
        || (symbol.contains("4core3ffi5c_str")
            && decode(symbol).is_some_and(|(name, method)| {
                method != Some(false)
                    && matches!(
                        name.as_str(),
                        "core::ffi::c_str::CStr::from_bytes_until_nul"
                            | "core::ffi::c_str::CStr::from_bytes_with_nul"
                            | "core::ffi::c_str::CStr::to_str"
                    )
            }))
        // rustc can retain this call after optimizing away a local allocation.
        // The linked shim's instructions determine its effects.
        || (symbol.ends_with("7___rustc35___rust_no_alloc_shim_is_unstable_v2")
            && decode(symbol).is_some_and(|(name, method)| {
                method == Some(false) && name == "__rustc::__rust_no_alloc_shim_is_unstable_v2"
            }))
        || deque_helper(symbol)
        || iterator::legacy(symbol)
        // A local Arm memmove wrapper can tail-call this implementation.
        // Execute its bytes for short copies with concrete lengths.
        || (symbol.contains("17compiler_builtins")
            && decode(symbol).is_some_and(|(name, method)| {
                method != Some(true) && name == "compiler_builtins::mem::memmove"
            }))
        || symbol.strip_prefix("_R").is_some_and(|s| {
            V0::new(s).slice_helper().is_some()
                || V0::new(s).strip_helper().is_some()
                || V0::new(s).nonzero_helper().is_some()
                || V0::new(s).variant_helper().is_some()
                || V0::new(s).align_offset_helper().is_some()
                || V0::new(s).ordering_helper().is_some()
                || s.contains("9size_hint") && V0::new(s).copied_size_hint().is_some()
                || iterator::v0::matches(s)
        })
}

/// A closure, async block or runtime helper can be emitted as a separate piece of
/// machine code. This classification only permits executing its bytes.
/// It never binds the symbol to a source function or assumes its ABI.
pub(crate) fn follow_code(symbol: &str) -> bool {
    runtime_helper(symbol)
        || closure(symbol)
        || symbol
            .strip_prefix(
                "_ZN84_$LT$core..future..ready..Ready$LT$T$GT$$u20$as$u20$core..future..future..Future$GT$4poll",
            )
            .is_some_and(legacy_hash)
        || symbol.strip_prefix("_R").is_some_and(|s| {
            V0::new(s).ready_poll().is_some()
                || V0::new(s).reference_eq().is_some()
                || V0::new(s).default_helper().is_some()
        })
}

fn closure(symbol: &str) -> bool {
    // Legacy closure paths erase generic arguments and closure numbers.
    // Require a crate and function before one or more closure components.
    fn legacy(symbol: &str) -> Option<()> {
        let (mut path, suffix) = symbol.strip_prefix("_ZN")?.split_once(LEGACY_CLOSURE)?;
        let mut components = 0;
        while !path.is_empty() {
            if path.starts_with('0') {
                return None;
            }
            (_, path) = ident(path, false)?;
            components += 1;
        }
        (components >= 2 && legacy_hash(suffix.trim_start_matches(LEGACY_CLOSURE))).then_some(())
    }

    fn path(symbol: &str) -> Option<()> {
        let mut v = V0::new(symbol.strip_prefix("_R")?);
        let mut depth = 0;
        while v.eat("NC") {
            depth += 1;
        }
        let generic = v.eat("I");
        if depth == 0 || !v.eat("Nv") {
            return None;
        }
        v.namespace()?;
        v.ident()?;
        if generic {
            v.arguments(true)?;
        }
        for _ in 0..depth {
            if v.eat("s") {
                v.number()?;
            }
            if !v.eat("0") {
                return None;
            }
        }
        if !v.rest.is_empty() && v.namespace()? != v.root.as_deref()? {
            return None;
        }
        v.rest.is_empty().then_some(())
    }
    path(symbol).is_some() || legacy(symbol).is_some()
}

/// The panic handler symbol used by rustc, including the older unmangled spelling.
pub(crate) fn panic_handler(symbol: &str) -> bool {
    symbol == "rust_begin_unwind"
        || matches!(decode(symbol), Some((ref name, Some(false))) if name == "__rustc::rust_begin_unwind")
}

/// Panic entry points from core. Accept only complete paths to
/// known free functions, never an arbitrary function with the same basename.
pub(crate) fn panic_import(symbol: &str) -> bool {
    // A cold function nested inside the implementation is a second
    // value namespace in v0. Keep it distinct from a module of the
    // same name when resolving ordinary functions.
    if let Some(outer) = symbol
        .strip_prefix("_RNvNv")
        .and_then(|s| s.strip_suffix("17len_mismatch_fail"))
    {
        return matches!(decode(&format!("_RNv{outer}")), Some((ref name,Some(false))) if name=="core::slice::copy_from_slice_impl");
    }
    let Some((path, None | Some(false))) = decode(symbol) else {
        return false;
    };
    // Rust 1.95 exports the strict arithmetic panic routines directly in
    // core::num. Recent releases put the same module under core::num::imp.
    if let Some(op) = path
        .strip_prefix("core::num::overflow_panic::")
        .or_else(|| path.strip_prefix("core::num::imp::overflow_panic::"))
    {
        return matches!(
            op,
            "add" | "sub" | "mul" | "div" | "rem" | "neg" | "shl" | "shr" | "pow"
        );
    }
    match path.as_str() {
        "core::panicking::panic"
        | "core::panicking::assert_failed_inner"
        | "core::panicking::panic_fmt"
        | "core::panicking::panic_bounds_check"
        | "core::panicking::panic_nounwind"
        | "core::slice::copy_from_slice_impl::len_mismatch_fail"
        | "core::slice::index::slice_index_fail"
        | "core::slice::index::slice_end_index_len_fail"
        | "core::slice::index::slice_start_index_len_fail"
        | "core::slice::index::slice_index_order_fail"
        | "core::option::unwrap_failed"
        | "core::result::unwrap_failed" => true,
        _ if path.starts_with("core::panicking::assert_failed::<") => true,
        _ => matches!(
            path.strip_prefix("core::panicking::panic_const::panic_const_"),
            Some(
                "add_overflow"
                    | "sub_overflow"
                    | "mul_overflow"
                    | "div_overflow"
                    | "rem_overflow"
                    | "neg_overflow"
                    | "shl_overflow"
                    | "shr_overflow"
                    | "div_by_zero"
                    | "rem_by_zero"
            )
        ),
    }
}

/// Where the image has the Rust functions and statics of the source.
#[derive(Default)]
pub(crate) struct Bound {
    /// By source name: the one address its path has in the image, if it
    /// has exactly one and no other source item claims the path.
    pub addr: HashMap<String, Option<u32>>,
    /// By source name: the addresses its path has in the image where
    /// several crates of one name (two versions of a library) each
    /// define the path. The path does not say which is which.
    pub candidates: HashMap<String, Vec<u32>>,
}

pub(crate) fn roots(prog: &Program, image: &Image) -> Bound {
    let functions = prog
        .rust
        .iter()
        .filter(|(_, a)| a.mangled)
        .map(|(&id, a)| (&*prog.funcs[id as usize].name, a.method));
    bind(prog, image, functions, true)
}

/// Legacy mangling does not say which concrete arguments a symbol has.
/// Require a bijection between the specializations of the entire item
/// and its symbols, witnessed by disjoint sets of named source callers
/// and direct branch relocations. No trial of the code chooses a type.
fn bind_legacy_instances(prog: &Program, image: &Image, bound: &mut Bound, literal: &HashSet<&str>) {
    use std::collections::BTreeSet;
    let mut groups: HashMap<&str, Vec<_>> = HashMap::new();
    for (&id, (prefix, callers)) in &prog.rust_legacy_instances {
        groups.entry(prefix).or_default().push((id, callers));
    }
    let mut symbols: HashMap<&str, Vec<_>> = HashMap::new();
    let mut exports: HashMap<&str, Option<u32>> = HashMap::new();
    let weak: HashSet<_> = image.meta.weak_funcs.iter().map(String::as_str).collect();
    for s in image.symbols.iter().filter(|s| s.kind == SymKind::Func) {
        if let Some((prefix, hash)) = s.name.split_at_checked(s.name.len().saturating_sub(20))
            && legacy_hash(hash)
            && groups.contains_key(prefix)
            && !literal.contains(s.name.as_str())
            && !ambiguous_legacy(prog, &s.name)
        {
            symbols.entry(prefix).or_default().push(s);
        }
        if s.global {
            exports.entry(&s.name).and_modify(|v| *v = None).or_insert(Some(s.addr));
        }
    }
    let caller = |id: u32| {
        let f = &prog.funcs[id as usize];
        if prog.rust.get(&id)?.mangled || f.unsupported.is_some() || weak.contains(&*f.name) {
            return None;
        }
        *exports.get(&*f.name)?
    };
    'group: for (prefix, targets) in symbols {
        let items = &groups[prefix];
        if targets.len() != items.len() {
            continue;
        }
        let mut sources = HashMap::new();
        let mut seen = HashSet::new();
        for &(id, callers) in items {
            let name = &*prog.funcs[id as usize].name;
            let Some(addrs) = callers.iter().copied().map(caller).collect::<Option<BTreeSet<_>>>() else {
                continue 'group;
            };
            if bound.addr.contains_key(name)
                || callers.is_empty()
                || addrs.len() != callers.len()
                || !addrs.iter().all(|&a| seen.insert(a))
            {
                continue 'group;
            }
            sources.insert(addrs, name);
        }
        let mut matches = Vec::new();
        for s in targets {
            if weak.contains(s.name.as_str()) || bound.addr.values().any(|&a| a == Some(s.addr)) {
                continue 'group;
            }
            let Some(name) = image.relocated_callers(s.addr).and_then(|a| sources.remove(&a)) else {
                continue 'group;
            };
            matches.push((name.to_owned(), Some(s.addr)));
        }
        bound.addr.extend(matches);
    }
}

pub(crate) fn objects(prog: &Program, image: &Image) -> HashMap<String, Option<u32>> {
    let statics = prog
        .rust_statics
        .iter()
        .map(|&id| (&*prog.globals[id as usize].name, false));
    bind(prog, image, statics, false).addr
}

/// The path a symbol spells for a source name. A crate that shares its
/// name with another goes by a name of its own in the source
/// (`Program::rust_instances`) and by the shared name in the symbols.
/// Only the root of a path is a crate: the start of the name, or of a
/// path inside it (an interface, a generic argument).
fn symbol_path<'a>(prog: &Program, name: &'a str) -> std::borrow::Cow<'a, str> {
    if prog.rust_instances.is_empty() {
        return name.into();
    }
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let bytes = name.as_bytes();
    let mut out = String::with_capacity(name.len());
    let mut i = 0;
    while i < bytes.len() {
        if !word(bytes[i]) {
            let next = name[i..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&name[i..i + next]);
            i += next;
            continue;
        }
        let end = i + bytes[i..].iter().take_while(|&&b| word(b)).count();
        let root = !name[..i].ends_with("::") && name[end..].starts_with("::");
        match prog.rust_instances.get(&name[i..end]) {
            Some(shared) if root => out.push_str(shared),
            _ => out.push_str(&name[i..end]),
        }
        i = end;
    }
    out.into()
}

/// More than one address for a path (e.g. two crate versions) is
/// ambiguous. Leave it unbound instead of choosing by order or by
/// behaviour, unless the source has that many crates of the name as
/// well: then every address is a candidate for each of them, and the
/// proof of the code against the source decides (`Bound::candidates`).
fn bind<'a>(prog: &Program, image: &Image, source: impl Iterator<Item = (&'a str, bool)>, code: bool) -> Bound {
    let mut bound = Bound::default();
    // By the path of the symbols: the source items of that path.
    let mut paths: HashMap<String, Vec<(&str, bool)>> = HashMap::new();
    for (name, method) in source {
        paths
            .entry(symbol_path(prog, name).into_owned())
            .or_default()
            .push((name, method));
    }
    if paths.is_empty() {
        return bound;
    }
    let instantiates = |path: &str, caller: &str| {
        let Some(&[(name, false)]) = paths.get(path).map(Vec::as_slice) else {
            return false;
        };
        code && prog
            .rust_instantiators
            .get(name)
            .is_some_and(|crates| crates.contains(caller))
    };
    let mut found: HashMap<&str, Vec<(u32, Option<bool>)>> = HashMap::new();
    // The legacy encoding of a trait default omits Self. Require a
    // single source crate and its relocatable object, in addition to
    // the unique impl checked during method collection. Never redirect a
    // symbol already claimed by an ordinary source path.
    let mut legacy = HashMap::new();
    let mut literal = HashSet::new();
    if code {
        // An explicit export_name can itself look like a Rust symbol.
        // The linker name already identifies that definition, even if
        // a method with the same spelling was completely inlined.
        for (&id, info) in &prog.rust {
            if !info.mangled {
                let name = &*prog.funcs[id as usize].name;
                if name.starts_with("_ZN") || name.starts_with("_R") {
                    literal.insert(name);
                }
            }
        }
        for (&id, (prefix, default)) in &prog.rust_legacy_methods {
            if *default && (!image.relocatable || prog.units.len() != 1) {
                continue;
            }
            let name = &*prog.funcs[id as usize].name;
            legacy
                .entry(prefix.as_str())
                .and_modify(|v| *v = None)
                .or_insert(Some(name));
        }
    }
    for s in &image.symbols {
        if (s.kind == SymKind::Func) != code || literal.contains(s.name.as_str()) || ambiguous_legacy(prog, &s.name) {
            continue;
        }
        let mut candidate = decode_with(&s.name, instantiates);
        if !legacy.is_empty()
            && let Some((prefix, hash)) = s.name.split_at_checked(s.name.len().saturating_sub(20))
            && legacy_hash(hash)
            && let Some(&Some(name)) = legacy.get(prefix)
            && !candidate.as_ref().is_some_and(|(path, _)| paths.contains_key(path))
        {
            candidate = Some((name.into(), Some(true)));
        }
        if let Some((path, method)) = candidate
            && let Some((path, _)) = paths.get_key_value(&path)
        {
            let at = found.entry(path).or_default();
            if !at.contains(&(s.addr, method)) {
                at.push((s.addr, method));
            }
        }
    }
    for (path, items) in &paths {
        let addrs = |method: bool| -> Vec<u32> {
            let mut addrs: Vec<u32> = found
                .get(path.as_str())
                .into_iter()
                .flatten()
                .filter(|(_, m)| m.is_none_or(|m| m == method))
                .map(|&(addr, _)| addr)
                .collect();
            addrs.sort_unstable();
            addrs.dedup();
            addrs
        };
        // Each of the items is of another crate that shares its name: the
        // spelling of the source names differs, that of the path does not.
        let mut names: Vec<&str> = items.iter().map(|&(name, _)| name).collect();
        names.sort_unstable();
        names.dedup();
        let instances = items.len() > 1 && names.len() == items.len() && names.iter().all(|n| n != path);
        for &(name, method) in items {
            let addrs = addrs(method);
            if items.len() == 1 {
                if let [addr] = addrs[..] {
                    bound.addr.insert(name.to_string(), Some(addr));
                } else if !addrs.is_empty() {
                    bound.addr.insert(name.to_string(), None);
                }
                continue;
            }
            // Two source files claim the same module path.
            bound.addr.insert(name.to_string(), None);
            if instances && code && !addrs.is_empty() {
                bound.candidates.insert(name.to_string(), addrs);
            }
        }
    }
    if code && image.relocatable && prog.units.len() == 1 && !prog.rust_legacy_instances.is_empty() {
        bind_legacy_instances(prog, image, &mut bound, &literal);
    }
    bound
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_future_requires_the_standard_trait_and_the_concrete_owner() {
        let source = include_str!("../../tests/corpus/rust_custom_future.rs");
        let p = crate::rust::parse_text("rust_custom_future.rs", source).unwrap();
        let symbol = "_ZN80_$LT$rust_custom_future..steps..Once$u20$as$u20$core..future..future..Future$GT$4poll17hb3c883bd2f3a25d2E";
        let bind = |symbol: &str| {
            let image = Image::from_raw(&[0x70, 0x47], 0x1000, &format!("1000 T {symbol}\n")).unwrap();
            roots(&p, &image).addr
        };
        let name = "rust_custom_future::<steps::Once as core::future::future::Future>::poll";
        assert_eq!(bind(symbol)[name], Some(0x1000));
        for wrong in [
            symbol.replace("core", "user"),
            symbol.replace("steps", "other"),
            symbol.replace("Once", "Next"),
            symbol.replace("poll", "call"),
            symbol.replace("80_", "81_"),
        ] {
            assert!(bind(&wrong).is_empty(), "{wrong}");
        }
    }

    #[test]
    fn legacy_nested_items_cannot_claim_another_namespace() {
        // Rust 1.95 gives the nested read this same legacy name for
        // all three values. The intended method can be entirely inlined.
        let legacy = "_ZN3app5Bench4read17heb499b99361c1d38E";
        let bind = |src: &str, symbol: &str| {
            let p = crate::rust::parse_text("app.rs", src).unwrap();
            let mut image = Image::from_raw(&[0x70, 0x47], 0x1000, &format!("1000 T {symbol}\n")).unwrap();
            image.relocatable = true;
            roots(&p, &image).addr
        };
        for (decl, target, v0) in [
            (
                "#[repr(C)] pub struct A(pub u32);
                 pub trait Bench { fn read(x:u32)->u32 {x^7} } impl Bench for A {}",
                "app::<A as Bench>::read",
                "_RNvYNtCsli3NGoEiSOP_3app1ANtB4_5Bench4readB4_",
            ),
            (
                "#[repr(C)] pub struct Bench { pub x:u32 } impl Bench { fn read(x:u32)->u32 {x^7} }",
                "app::Bench::read",
                "_RNvMCsli3NGoEiSOP_3appNtB2_5Bench4read",
            ),
            (
                "mod Bench { pub fn read(x:u32)->u32 {x^7} }",
                "app::Bench::read",
                "_RNvNtCsli3NGoEiSOP_3app5Bench4read",
            ),
        ] {
            assert_eq!(bind(decl, legacy)[target], Some(0x1000));
            for src in [
                format!("{decl} fn Bench(x:u32)->u32 {{ fn read(x:u32)->u32 {{x^55}} read(x) }}"),
                format!("const Bench:fn(u32)->u32 = {{ fn read(x:u32)->u32 {{x^55}} read }}; {decl}"),
                format!("{decl} #[used] static Bench:fn(u32)->u32 = {{ fn read(x:u32)->u32 {{x^55}} read }};"),
            ] {
                assert!(bind(&src, legacy).is_empty(), "{src}");
                assert_eq!(bind(&src, v0)[target], Some(0x1000));
            }
        }
        // A constructor does not introduce another scope. Nor does a
        // namesake module make the value's own path ambiguous.
        let tuple = "#[repr(C)] struct Bench(u32); impl Bench { fn read(x:u32)->u32 {x^7} }";
        assert_eq!(bind(tuple, legacy)["app::Bench::read"], Some(0x1000));
        let src = "mod Bench {} fn Bench() {}";
        assert_eq!(
            bind(src, "_ZN3app5Bench17h5926a19c85f2d084E")["app::Bench"],
            Some(0x1000)
        );
    }

    #[test]
    fn explicit_export_names_take_precedence_over_decoding() {
        for symbol in ["_ZN3app3get17h8a15169957b323ccE", "_RNvC3app3get"] {
            let source = format!(
                r#"fn get(x: u32) -> u32 {{ x ^ 7 }}
                   #[unsafe(export_name = "{symbol}")] pub fn old_get(x: u32) -> u32 {{ x ^ 19 }}"#
            );
            let prog = crate::rust::parse_text("app.rs", &source).unwrap();
            let image = Image::from_raw(&[0x70, 0x47], 0x1000, &format!("1000 T {symbol}\n")).unwrap();
            assert!(roots(&prog, &image).addr.is_empty(), "{symbol}");
            let other = "_ZN3app3get17hfc08da52d51239c3E";
            let pair = Image::from_raw(
                &[0x70, 0x47, 0x70, 0x47],
                0x1000,
                &format!("1000 T {symbol}\n1002 T {other}\n"),
            )
            .unwrap();
            assert_eq!(roots(&prog, &pair).addr["app::get"], Some(0x1002));
        }
    }

    #[test]
    fn legacy_impl_components_keep_namespace_ambiguities() {
        // Rust 1.95 emits only the nested impl if the outer one is
        // inlined. Its legacy path still spells Scope::A<u16>.
        let source = r#"
            pub trait Read { fn get(&self) -> u32; }
            pub mod Scope {
                #[repr(C)] pub struct A<T>(pub T);
                impl super::Read for A<u16> {
                    #[inline(always)] fn get(&self) -> u32 { self.0 as u32 ^ 7 }
                }
            }
            fn Scope(x: u16) -> u32 {
                #[repr(C)] struct A<T>(T);
                impl Read for A<u16> {
                    #[inline(never)] fn get(&self) -> u32 { self.0 as u32 ^ 19 }
                }
                A(x).get()
            }
        "#;
        let legacy = "_ZN54_$LT$app..Scope..A$LT$u16$GT$$u20$as$u20$app..Read$GT$3get17hfc08da52d51239c3E";
        let target = "app::<Scope::A<u16> as Read>::get";
        let bind = |source: &str, symbol: &str| {
            let prog = crate::rust::parse_text("app.rs", source).unwrap();
            let image = Image::from_raw(&[0x70, 0x47], 0x1000, &format!("1000 T {symbol}\n")).unwrap();
            roots(&prog, &image).addr
        };
        assert!(bind(source, legacy).is_empty());
        assert_eq!(
            bind(&source.replace("fn Scope(", "fn Scope2("), legacy)[target],
            Some(0x1000)
        );
        // v0 distinguishes the module from the function.
        let module = "_RNvXNtCsli3NGoEiSOP_3app5ScopeINtB2_1AtENtB4_4Read3get";
        let function = "_RNvXNvCsli3NGoEiSOP_3app5ScopeINtB2_1AtENtB4_4Read3get";
        assert_eq!(bind(source, module)[target], Some(0x1000));
        assert!(bind(source, function).is_empty());
    }

    #[test]
    fn legacy_specializations_use_complete_concrete_rust_types() {
        let bind = |source: &str, symbol: &str| {
            let p = crate::rust::parse_text("app.rs", source).unwrap();
            let image = Image::from_raw(&[0x70, 0x47], 0x1000, &format!("1000 T {symbol}\n")).unwrap();
            roots(&p, &image).addr
        };
        let source = "mod data {
                #[repr(C)] pub struct Pack<T>(pub T);
                #[repr(C)] pub struct Unit(pub u32);
            }
            impl data::Pack<data::Unit> { fn get(&self)->u32 {self.0.0 ^ 7} }";
        let symbol = "_ZN3app56_$LT$impl$u20$app..data..Pack$LT$app..data..Unit$GT$$GT$3get17hf9179a325751445aE";
        assert_eq!(bind(source, symbol)["app::data::Pack<data::Unit>::get"], Some(0x1000));
        for wrong in [
            symbol.replace("data..Unit", "else..Unit"),
            symbol.replace("data..Pack", "else..Pack"),
            symbol.replace("3app56_", "3app3sub56_"),
            symbol.replace("Unit", "Byte"),
        ] {
            assert!(bind(source, &wrong).is_empty());
        }
        let concrete = "#[repr(C)] struct Pack<T>(T); impl Pack<u16> { fn get(&self)->u32 {7} }";
        let get = "_ZN3app15Pack$LT$u16$GT$3get17h8a15169957b323ccE";
        assert_eq!(bind(concrete, get)["app::Pack<u16>::get"], Some(0x1000));
        // The out-of-line method on Pack<u32> can have the exact
        // legacy spelling of the inlined one on Pack<u16>.
        let hidden = format!(
            "{concrete} trait Mark {{}} impl Mark for u32 {{}}
            impl<u16: Mark> Pack<u16> {{ fn get(&self)->u32 {{23}} }}"
        );
        assert!(bind(&hidden, get).is_empty());
    }

    #[test]
    fn legacy_impls_keep_the_lexical_module_type_trait_and_method() {
        let source = r#"
            pub mod packet { #[repr(C)] pub struct Header { pub x: u32 } }
            mod traits { pub trait Read { fn delta(&self) -> u32; fn total(&self) -> u32 { self.delta() } } }
            impl packet::Header { fn trim(x: u32) -> u32 { x & 7 } }
            impl traits::Read for packet::Header { fn delta(&self) -> u32 { self.x } }
        "#;
        let bind = |text: &str, symbol: &str, relocatable| {
            let p = crate::rust::parse_text("rust_structs.rs", text).unwrap();
            let mut image = Image::from_raw(&[0x70, 0x47], 0x1000, &format!("1000 T {symbol}\n")).unwrap();
            image.relocatable = relocatable;
            roots(&p, &image).addr
        };
        let trim = "_ZN12rust_structs46_$LT$impl$u20$rust_structs..packet..Header$GT$4trim17h80c261ec448747a3E";
        let delta = "_ZN12rust_structs85_$LT$impl$u20$rust_structs..traits..Read$u20$for$u20$rust_structs..packet..Header$GT$5delta17h965e7e6ea6a96d2bE";
        let total = "_ZN12rust_structs6traits4Read5total17h89beccc362ccc94dE";
        let inherent = "rust_structs::packet::Header::trim";
        let concrete = "rust_structs::<packet::Header as traits::Read>::delta";
        let default = "rust_structs::<packet::Header as traits::Read>::total";
        assert_eq!(bind(source, trim, false)[inherent], Some(0x1000));
        assert_eq!(bind(source, delta, true)[concrete], Some(0x1000));
        assert_eq!(bind(source, total, true)[default], Some(0x1000));
        assert!(bind(source, total, false).is_empty());
        for wrong in [
            trim.replace("46_", "45_"),
            trim.replace("46_", "3sub46_"),
            trim.replace("Header", "Footer"),
            delta.replace("Read", "Save"),
            delta.replace("delta", "count"),
            delta.replace("17h9", "17hZ"),
            format!("{delta}.extra"),
        ] {
            assert!(bind(source, &wrong, true).is_empty(), "{wrong}");
        }
        let other = format!(
            "{source} #[repr(C)] struct Other(u32); impl traits::Read for Other {{fn delta(&self)->u32 {{0}}}}"
        );
        assert!(bind(&other, total, true).is_empty());
        let hidden = format!("{source} impl traits::Read for u32 {{fn delta(&self)->u32 {{0}}}}");
        assert!(bind(&hidden, total, true).is_empty());
        let local_owner =
            format!("{source} fn f() {{ struct Inner; impl traits::Read for Inner {{fn delta(&self)->u32 {{0}}}} }}");
        assert!(bind(&local_owner, total, true).is_empty());
        let two = format!("{total}\n1002 T {}", total.replace("89be", "98be"));
        assert_eq!(bind(source, &two, true)[default], None);
        let local = "#[repr(C)] struct A(u32); trait Val { fn read(&self)->u32; } impl Val for A { fn read(&self)->u32 { self.0 } }";
        let direct = "_ZN53_$LT$rust_structs..A$u20$as$u20$rust_structs..Val$GT$4read17h3f61adb204870e5bE";
        assert_eq!(
            bind(local, direct, true)["rust_structs::<A as Val>::read"],
            Some(0x1000)
        );
    }

    #[test]
    fn only_the_root_of_a_path_is_a_crate_that_shares_its_name() {
        let mut prog = Program::default();
        assert_eq!(symbol_path(&prog, "dup_v1::f"), "dup_v1::f");
        prog.rust_instances.insert("dup_v1".into(), "dup".into());
        for (name, path) in [
            ("dup_v1::f", "dup::f"),
            ("dup_v1::dup_v1::f", "dup::dup_v1::f"),
            ("app::dup_v1::f", "app::dup_v1::f"),
            ("xdup_v1::f", "xdup_v1::f"),
            ("dup_v1x::f", "dup_v1x::f"),
            ("dup_v1", "dup_v1"),
            ("app::<P as dup_v1::T>::m", "app::<P as dup::T>::m"),
            ("app::f::<dup_v1::P,&dup_v1::Q>", "app::f::<dup::P,&dup::Q>"),
            (
                "dup_v1::<m::P as core::ops::Add>::add",
                "dup::<m::P as core::ops::Add>::add",
            ),
        ] {
            assert_eq!(symbol_path(&prog, name), path);
        }
    }

    /// Two crates of one name: an address is bound where the path has one
    /// claimant, and is a candidate for each where it has two.
    #[test]
    fn crates_that_share_a_name_get_candidates_not_addresses() {
        let symbols = "00001000 T _RNvCsdHQNmtalmaB_3dup1f\n00001010 T _RNvCsj0FJUSRGMTh_3dup1f\n\
                       00001020 T _RNvCsdHQNmtalmaB_3dup4only\n00001030 T _ZN3app1g17h0123456789abcdefE\n\
                       00001040 T _ZN3app1g17hfedcba9876543210E\n";
        let image = Image::from_raw(&[0; 4], 0x1000, symbols).unwrap();
        let mut prog = Program::default();
        prog.rust_instances.insert("dup_p1".into(), "dup".into());
        prog.rust_instances.insert("dup_p2".into(), "dup".into());
        let source = ["dup_p1::f", "dup_p2::f", "dup_p1::only", "dup_p2::gone", "app::g"];
        let bound = bind(&prog, &image, source.iter().map(|&n| (n, false)), true);
        assert_eq!(bound.candidates.len(), 2);
        assert_eq!(bound.candidates["dup_p1::f"], [0x1000, 0x1010]);
        assert_eq!(bound.candidates["dup_p2::f"], [0x1000, 0x1010]);
        assert_eq!(bound.addr["dup_p1::f"], None);
        assert_eq!(bound.addr["dup_p1::only"], Some(0x1020));
        assert!(!bound.addr.contains_key("dup_p2::gone"));
        // One source function and two addresses: nothing says which.
        assert_eq!(bound.addr["app::g"], None);
        // The same name twice in the source is not two crates.
        let twice = bind(
            &prog,
            &image,
            [("dup_p1::f", false), ("dup_p1::f", false)].into_iter(),
            true,
        );
        assert!(twice.candidates.is_empty());
        assert_eq!(twice.addr["dup_p1::f"], None);
        // A crate of the plain name next to one that shares it is not told apart.
        let plain = bind(
            &prog,
            &image,
            [("dup_p1::f", false), ("dup::f", false)].into_iter(),
            true,
        );
        assert!(plain.candidates.is_empty());
        // Statics are not placed by proof.
        let data = bind(&prog, &image, source.iter().map(|&n| (n, false)), false);
        assert!(data.candidates.is_empty() && data.addr.values().all(Option::is_none));
    }

    #[test]
    fn operator_symbols_check_the_exact_trait_rhs_and_method() {
        let add = "_RNvXCsiDl417vhukP_3opsNtB2_6AmountNtNtNtCs77lLW6x7EPN_4core3ops5arith3Add3add";
        let mixed = "_RNvXs_CsiDl417vhukP_3opsNtB4_6AmountINtNtNtCs77lLW6x7EPN_4core3ops5arith3AddmE3add";
        for (symbol, path) in [
            (add, "ops::<Amount as core::ops::arith::Add>::add"),
            (mixed, "ops::<Amount as core::ops::arith::Add<u32>>::add"),
        ] {
            assert_eq!(decode(symbol), Some((path.to_owned(), Some(true))));
            for wrong in [
                symbol.replace("4core", "4user"),
                symbol.replace("arith", "other"),
                symbol.replace("3add", "3sub"),
                symbol.replace("3Add", "3Sub"),
                symbol.replace("5arith", "3bit"),
            ] {
                assert!(decode(&wrong).is_none(), "{wrong}");
            }
        }
        assert!(decode(&mixed.replace("AddmE", "AddmmE")).is_none());
        // Neg and Not have no RHS type parameter.
        let neg = mixed.replace("AddmE3add", "NegmE3neg");
        assert!(decode(&neg).is_none());
        assert!(decode(&neg.replace("5arith3NegmE3neg", "3bit3NotmE3not")).is_none());
    }

    #[test]
    fn conversion_impl_paths_include_the_input_type() {
        let name = "_RNvXCs58RHeqUyZLB_4userNtB2_4WordINtNtCs77lLW6x7EPN_4core7convert4FromhE4from";
        for (encoded, input) in [("h", "u8"), ("m", "u32"), ("j", "usize"), ("NtB2_5Small", "Small")] {
            let symbol = name.replace("Fromh", &format!("From{encoded}"));
            let expected = format!("user::<Word as core::convert::From<{input}>>::from");
            assert_eq!(decode(&symbol), Some((expected, Some(true))));
        }
        for wrong in [
            name.replace("4core", "4user"),
            name.replace("4from", "4into"),
            name.replace("hE4", "hhE4"),
        ] {
            assert!(decode(&wrong).is_none(), "{wrong}");
        }
    }

    #[test]
    fn derived_methods_and_reference_equality_have_distinct_paths() {
        let base = "_RNvXs7_NtNtCs77lLW6x7EPN_4core3cmp5implsRNtCsbm60mcEbll3_7derives3RecNtB7_9PartialEq2eqBF_";
        assert!(follow_code(base));
        assert!(decode(base).is_none());
        for bad in [
            base.replace("4core", "4user"),
            base.replace("RNt", "PNt"),
            base.replace("9PartialEq", "9PartialOr"),
            base.replace("BF_", "B7_"),
            format!("{base}.llvm"),
        ] {
            assert!(!follow_code(&bad), "{bad}");
        }
        let method = "_RNvXs2_Csbm60mcEbll3_7derivesNtB5_3RecNtNtCs77lLW6x7EPN_4core3cmp9PartialEq2eqB5_";
        assert_eq!(decode(method).unwrap().0, "derives::<Rec as core::cmp::PartialEq>::eq");
        assert!(!follow_code(method));
        for bad in [
            method.replace("4core", "4user"),
            method.replace("3cmp", "3foo"),
            method.replace("2eq", "2ne"),
            format!("{method}.llvm"),
        ] {
            assert!(decode(&bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn follow_only_standard_defaults_for_known_owners() {
        let array = "_RNvXs12_NtCs77lLW6x7EPN_4core5arrayAmj3_NtNtB8_7default7Default7default";
        let ptr = "_RNvXs4_NtNtCs77lLW6x7EPN_4core3ptr9const_ptrPhNtNtB9_7default7Default7default";
        let local = "_RNvXNvCskj3JdofixK_8defaults5localNtB2_1LNtNtCs77lLW6x7EPN_4core7default7Default7defaultB4_";
        for name in [array, ptr, local] {
            assert!(follow_code(name));
            assert!(decode(name).is_none());
            for bad in [
                name.replace("4core", "4user"),
                name.replace("7Default", "7Derived"),
                name.replace("7default7Default", "7derived7Default"),
                format!("{name}.llvm"),
            ] {
                assert!(!follow_code(&bad), "{bad}");
            }
        }
        assert!(follow_code(&format!("{array}Cskj3JdofixK_8defaults")));
        assert!(!follow_code(&array.replace("Amj", "Amm")));
        assert!(!follow_code(&ptr.replace("Ph", "Oh")));
        assert!(!follow_code(&local.replace("B2_", "B4_")));
    }

    #[test]
    fn follow_only_the_rustc_allocation_shim() {
        // thumbv7em-none-eabi, rustc 1.96 and 1.101 respectively.
        for name in [
            "_RNvCsGIExRX8pES_7___rustc35___rust_no_alloc_shim_is_unstable_v2",
            "_RNvCs3G7pDRQHpOl_7___rustc35___rust_no_alloc_shim_is_unstable_v2",
        ] {
            assert!(runtime_helper(name));
            for bad in [
                name.replace("__rustc", "__other"),
                name.replace("NvCs", "NvCs!"),
                name.replace("35___rust_no_alloc_shim_is_unstable_v2", "12___rust_alloc"),
                name.replace("35___rust_no_alloc_shim_is_unstable_v2", "14___rust_dealloc"),
                name.replace("_v2", "_v3"),
                name.replace("35_", "34_"),
                format!("{name}.llvm"),
            ] {
                assert!(!runtime_helper(&bad), "{bad}");
            }
        }
        assert!(!runtime_helper("__rust_no_alloc_shim_is_unstable_v2"));
        // A local module named __rustc has the same suffix.
        assert!(!runtime_helper(
            "_RNvNtC3app7___rustc35___rust_no_alloc_shim_is_unstable_v2"
        ));
    }

    #[test]
    fn follow_only_known_deque_methods() {
        let v0 = "_RNvMs4_NtNtCs8PWcLXHa5DW_5alloc11collections9vec_dequeINtB5_8VecDequeAhj40_E9pop_frontCs8EMwWiZzwbl_13queue_wrapper";
        let legacy = "_ZN5alloc11collections9vec_deque21VecDeque$LT$T$C$A$GT$9pop_front17he760f72816c8502cE";
        for name in [v0, legacy] {
            assert!(runtime_helper(name));
            for method in [
                "8truncate",
                "8pop_back",
                "9push_back",
                "10push_front",
                "13push_back_mut",
                "14push_front_mut",
            ] {
                assert!(runtime_helper(&name.replace("9pop_front", method)));
            }
            for bad in [
                name.replace("5alloc", "5other"),
                name.replace("VecDeque", "MyBuffer"),
                name.replace("9pop_front", "4grow"),
                format!("{name}.extra"),
            ] {
                assert!(!runtime_helper(&bad), "{bad}");
            }
        }
        assert!(runtime_helper(&v0.replace("Ahj40_", "m")));
        assert!(!runtime_helper(&v0.replace("Ahj40_", "Ahm40_")));
        assert!(!runtime_helper(&v0.replace("B5_", "B7_")));
    }

    #[test]
    fn follow_only_the_copied_byte_deque_extension() {
        // -C opt-level=s, thumbv7em-none-eabi. Rust 1.95's legacy
        // mangling erases the concrete types, but keeps the exact impl.
        let legacy = [
            "_ZN5alloc11collections9vec_deque21VecDeque$LT$T$C$A$GT$7reserve17hac6c00de64e2a627E",
            "_ZN5alloc11collections9vec_deque21VecDeque$LT$T$C$A$GT$19write_iter_wrapping17h8a2e442b683fab2dE",
            concat!(
                "_ZN117_$LT$alloc..collections..vec_deque..VecDeque$LT$T$C$A$GT$$u20$as$u20$core..iter..traits..",
                "collect..Extend$LT$T$GT$$GT$6extend17h0a52a03442ea08f4E"
            ),
            concat!(
                "_ZN140_$LT$alloc..collections..vec_deque..VecDeque$LT$T$C$A$GT$$u20$as$u20$alloc..collections..",
                "vec_deque..spec_extend..SpecExtend$LT$T$C$I$GT$$GT$11spec_extend17hf475e12cf696e5c0E"
            ),
        ];
        // Rust 1.101. The helper's instantiating crate may change.
        let v0 = [
            "_RNvMs4_NtNtCs8PWcLXHa5DW_5alloc11collections9vec_dequeINtB5_8VecDequehE7reserveCsfZd5WRcm8oH_1e",
            concat!(
                "_RINvMs2_NtNtCs8PWcLXHa5DW_5alloc11collections9vec_dequeINtB6_8VecDequehE19write_iter_wrapping",
                "INtNtNtNtCsa1AXmk2theO_4core4iter8adapters6copied6CopiedINtNtNtB1C_5slice4iter4IterhEEECsfZd5WRcm8oH_1e"
            ),
            concat!(
                "_RINvXsj_NtNtCs8PWcLXHa5DW_5alloc11collections9vec_dequeINtB6_8VecDequehEINtNtNtNtCsa1AXmk2theO_",
                "4core4iter6traits7collect6ExtendhE6extendINtNtNtB1f_8adapters6copied6CopiedINtNtNtB1h_5slice4iter",
                "4IterhEEECsfZd5WRcm8oH_1e"
            ),
            concat!(
                "_RNvXs_NtNtNtCs8PWcLXHa5DW_5alloc11collections9vec_deque11spec_extendINtB6_8VecDequehEINtB4_",
                "10SpecExtendhINtNtNtNtCsa1AXmk2theO_4core4iter8adapters6copied6CopiedINtNtNtB1N_5slice4iter4IterhEEE",
                "11spec_extendCsfZd5WRcm8oH_1e"
            ),
        ];
        let hint = concat!(
            "_RNvXs_NtNtNtCsa1AXmk2theO_4core4iter8adapters6copiedINtB4_6CopiedINtNtNtBa_5slice4iter4IterhEE",
            "NtNtNtB8_6traits8iterator8Iterator9size_hintCsfZd5WRcm8oH_1e"
        );
        // BitBox bytequeue's put_slice calls write_iter directly.
        let write = concat!(
            "_RINvMs1_NtNtCsjxqYSIFMDVj_5alloc11collections9vec_dequeINtB6_8VecDequehE10write_iter",
            "INtNtNtNtCs5vsvttNGqS8_4core4iter8adapters6copied6CopiedINtNtNtB1t_5slice4iter4IterhEEE",
            "CsbrpRRvN2FcU_16bitbox_bytequeue"
        );
        let old_write = legacy[1].replace("19write_iter_wrapping", "10write_iter");
        for name in legacy.into_iter().chain(v0).chain([hint, write, &old_write]) {
            assert!(runtime_helper(name), "{name}");
            assert!(!runtime_helper(&format!("{name}.extra")));
            for (from, to) in [
                ("alloc", "other"),
                ("VecDeque", "MyBuffer"),
                ("core", "user"),
                ("Copied", "Custom"),
                ("Iterh", "Iterm"),
                ("VecDequeh", "VecDequem"),
                ("Extend", "Custom"),
                ("reserve", "customs"),
                ("write_iter", "other_iter"),
                ("size_hint", "size_with"),
                ("17h", "16h"),
            ] {
                if name.contains(from) {
                    let other = name.replace(from, to);
                    assert!(!runtime_helper(&other), "{other}");
                }
            }
        }
        // Extending by &[u8] selects a separate borrowed implementation.
        for other in [
            legacy[2]
                .replace("_ZN117", "_ZN121")
                .replace("Extend$LT$T", "Extend$LT$$RF$T"),
            v0[3].replace(
                "ExtendhINtNtNtNtCsa1AXmk2theO_4core4iter8adapters6copied6CopiedINtNtNtB1N_5slice4iter4IterhEEE",
                "ExtendRhINtNtNtCsa1AXmk2theO_4core5slice4iter4IterhEE",
            ),
            legacy[2].replace("_ZN117", "_ZN118"),
            legacy[3].replace("T$C$I", "T$C$A"),
            v0[1].replace("B1C_", "B1D_"),
            v0[2].replace("B1f_", "B1h_"),
            v0[3].replace("B4_", "B6_"),
            v0[3].replace("Extendh", "Extendm"),
            hint.replace("Iterator", "Iterated"),
            write.replace("B1t_", "B1u_"),
        ] {
            assert!(!runtime_helper(&other), "{other}");
        }
    }

    #[test]
    fn follow_the_mangled_memmove_implementation() {
        for symbol in [
            "_RNvNtCs1TB6rWNpcUQ_17compiler_builtins3mem7memmove",
            "_ZN17compiler_builtins3mem7memmove17h4923697c697fde6fE",
        ] {
            assert!(runtime_helper(symbol));
            assert!(!runtime_helper(&symbol.replace("3mem", "3app")));
            assert!(!runtime_helper(&symbol.replace("17compiler_builtins", "4user")));
            assert!(!runtime_helper(&format!("{symbol}.llvm")));
            let copy = symbol.replace("7memmove", "6memcpy");
            assert!(compiler_memcpy(&copy));
            assert!(!runtime_helper(&copy));
            assert!(!compiler_memcpy(&copy.replace("3mem", "3app")));
            assert!(!compiler_memcpy(&copy.replace("17compiler_builtins", "4user")));
            assert!(!compiler_memcpy(&format!("{copy}.llvm")));
        }
    }

    #[test]
    fn size_optimized_slice_helpers_match_their_enclosing_functions() {
        let chunks =
            "_RINvNvNtCs77lLW6x7EPN_4core3ptr25swap_nonoverlapping_bytes26swap_nonoverlapping_chunksKj4_EC3app";
        let legacy = "_ZN4core3ptr25swap_nonoverlapping_bytes26swap_nonoverlapping_chunks17h9691aa2d3147490cE";
        for name in [chunks, legacy] {
            assert!(runtime_helper(name));
            assert!(!runtime_helper(&name.replace("3ptr", "3mem")));
            assert!(!runtime_helper(&name.replace("_bytes", "_words")));
            assert!(!runtime_helper(&name.replace("_chunks", "_arrays")));
            assert!(!runtime_helper(&format!("{name}.llvm")));
        }
        assert!(!runtime_helper(&chunks.replace("Kj4_", "Km4_")));
        assert!(!runtime_helper(&chunks.replace("Kj4_", "Kj8_")));
        for method in ["16into_slice_range", "20try_into_slice_range"] {
            for name in [
                format!("_RNvNtNtCs77lLW6x7EPN_4core5slice5index{method}"),
                format!("_ZN4core5slice5index{method}17h4923697c697fde6fE"),
            ] {
                assert!(runtime_helper(&name));
                assert!(!runtime_helper(&name.replace("5index", "5other")));
                assert!(!runtime_helper(&name.replace("4core", "4user")));
                assert!(!runtime_helper(&format!("{name}.llvm")));
            }
        }
    }

    #[test]
    fn outlined_prefix_and_suffix_helpers() {
        let string = "_RINvMNtCs77lLW6x7EPN_4core3stre12strip_prefixcEC3app";
        let pattern = "_RNvXst_NtNtCs77lLW6x7EPN_4core3str7patternReNtB5_7Pattern15strip_prefix_of";
        let bytes = "_RINvMNtCs77lLW6x7EPN_4core5sliceSh12strip_prefixAhj2_EC3app";
        let legacy = "_ZN4core3str21_$LT$impl$u20$str$GT$12strip_prefix17h48f9885a9f082700E";
        for name in [string, pattern, bytes, legacy] {
            assert!(runtime_helper(name), "{name}");
            assert!(runtime_helper(&name.replace("prefix", "suffix")));
            assert!(!runtime_helper(&name.replace("4core", "4user")));
            assert!(!runtime_helper(&name.replace("strip_", "other_")));
            assert!(!runtime_helper(&format!("{name}.llvm")));
        }
        assert!(runtime_helper(&bytes.replace("Ahj2_", "Sh")));
        assert!(runtime_helper(&string.replace("prefixc", "prefixRe")));
        assert!(!runtime_helper(&string.replace("prefixc", "prefixm")));
        assert!(!runtime_helper(&bytes.replace("Ahj2_", "Amj2_")));
        assert!(!runtime_helper(&pattern.replace("B5_", "B6_")));
        let equal = "_RNvXs3_NtNtCs77lLW6x7EPN_4core5slice3cmphINtB5_14SlicePartialEqhE17equal_same_lengthC3app";
        assert!(runtime_helper(equal));
        assert!(!runtime_helper(&equal.replace("Eqh", "Eqm")));
        assert!(!runtime_helper(&equal.replace("4core", "4user")));
    }

    #[test]
    fn outlined_utf8_validation_requires_the_complete_core_path() {
        for name in [
            "_RNvNtNtCsa1AXmk2theO_4core3str8converts9from_utf8",
            "_ZN4core3str8converts9from_utf817h48f9885a9f082700E",
            "_RNvNtNtCsa1AXmk2theO_4core3str8converts13from_utf8_mut",
            "_ZN4core3str8converts13from_utf8_mut17h48f9885a9f082700E",
        ] {
            assert!(runtime_helper(name), "{name}");
            assert!(!runtime_helper(&name.replace("4core", "4user")));
            assert!(!runtime_helper(&name.replace("converts", "convertx")));
            assert!(!runtime_helper(&format!("{name}.llvm")));
        }
    }

    #[test]
    fn follow_the_byte_search_helpers_of_cstr() {
        for name in [
            "_RNvNtNtCs5vsvttNGqS8_4core5slice6memchr14memchr_aligned",
            "_ZN4core5slice6memchr14memchr_aligned17h48f9885a9f082700E",
        ] {
            assert!(runtime_helper(name), "{name}");
            assert!(runtime_helper(&name.replace("14memchr_aligned", "12memchr_naive")));
            assert!(!runtime_helper(&name.replace("4core", "4user")));
            assert!(!runtime_helper(&name.replace("5slice", "5other")));
            assert!(!runtime_helper(&name.replace("aligned", "alignof")));
            assert!(!runtime_helper(&format!("{name}.llvm")));
        }
    }

    #[test]
    fn outlined_cstr_validation_requires_the_complete_core_path() {
        for name in [
            "_RNvMs3_NtNtCsa1AXmk2theO_4core3ffi5c_strNtB5_4CStr20from_bytes_until_nul",
            "_ZN4core3ffi5c_str4CStr20from_bytes_until_nul17h48f9885a9f082700E",
        ] {
            assert!(runtime_helper(name), "{name}");
            assert!(runtime_helper(&name.replace("20from_bytes_until_nul", "6to_str")));
            assert!(runtime_helper(
                &name.replace("20from_bytes_until_nul", "19from_bytes_with_nul")
            ));
            assert!(!runtime_helper(&name.replace("4core", "4user")));
            assert!(!runtime_helper(&name.replace("CStr", "Test")));
            assert!(!runtime_helper(&name.replace("until", "after")));
            assert!(!runtime_helper(&format!("{name}.llvm")));
        }
    }

    #[test]
    fn outlined_ascii_helpers_require_str_or_bytes() {
        let bytes = "_RNvMNtNtCs77lLW6x7EPN_4core5slice5asciiSh10trim_ascii";
        let string = "_RNvMNtCs77lLW6x7EPN_4core3stre10trim_ascii";
        let old_bytes = "_ZN4core5slice5ascii30_$LT$impl$u20$$u5b$u8$u5d$$GT$10trim_ascii17hdb91708b328e3a00E";
        let old_string = "_ZN4core3str21_$LT$impl$u20$str$GT$10trim_ascii17hbe6d369d14568977E";
        for name in [bytes, string, old_bytes, old_string] {
            assert!(runtime_helper(name));
            assert!(runtime_helper(&name.replace("10trim_ascii", "16trim_ascii_start")));
            assert!(runtime_helper(&name.replace("10trim_ascii", "14trim_ascii_end")));
            assert!(!runtime_helper(&name.replace("4core", "4user")));
            for method in ["20make_ascii_lowercase", "20make_ascii_uppercase"] {
                let helper = name.replace("10trim_ascii", method);
                assert!(runtime_helper(&helper));
                assert!(!runtime_helper(&helper.replace("4core", "4user")));
                assert!(!runtime_helper(&helper.replace("make_ascii", "make_other")));
            }
            assert!(!runtime_helper(&name.replace("trim_ascii", "trim_other")));
            assert!(!runtime_helper(&format!("{name}.llvm")));
        }
        assert!(!runtime_helper(&bytes.replace("Sh", "Sm")));
        assert!(!runtime_helper(&bytes.replace("5ascii", "5other")));
        assert!(!runtime_helper(&string.replace("stre", "strh")));
        assert!(!runtime_helper(&old_bytes.replace("$u8$", "$i8$")));
    }

    #[test]
    fn outlined_slice_helpers_require_the_complete_core_path() {
        let legacy = "_ZN4core5slice29_$LT$impl$u20$$u5b$T$u5d$$GT$11copy_within17h8dfbc86555405703E";
        let index = "_ZN4core5slice5index5range17h4923697c697fde6fE";
        let copy = "_RINvMNtCsaFjvQsOnSLx_4core5sliceSm11copy_withinINtNtNtB5_3ops5range5RangejEEC3app";
        let range = "_RINvNtNtCsaFjvQsOnSLx_4core5slice5index5rangeINtNtNtB6_3ops5range7RangeTojEEC3app";
        let swap = "_RNvMNtCsaFjvQsOnSLx_4core5sliceSm15swap_with_sliceC3app";
        let copy_impl = "_RINvNtCs77lLW6x7EPN_4core5slice20copy_from_slice_implhEC3app";
        let old_impl = "_ZN4core5slice20copy_from_slice_impl17h07a92d18df226cc2E";
        let rotate = "_RINvNtNtCs77lLW6x7EPN_4core5slice6rotate10ptr_rotatetEC3app";
        let old_rotate = "_ZN4core5slice6rotate10ptr_rotate17h07a92d18df226cc2E";
        // Rust 1.101 chooses the algorithm in a routine of its own, and
        // the one that moves through a buffer has two callers.
        let dispatch = "_RINvNtNtCsa1AXmk2theO_4core5slice6rotate19ptr_rotate_dispatchtECskl7wbiWny7h_14rust_rotations";
        let buffered = "_RINvNtNtCsa1AXmk2theO_4core5slice6rotate18ptr_rotate_memmovehECskl7wbiWny7h_14rust_rotations";
        let old_dispatch = "_ZN4core5slice6rotate19ptr_rotate_dispatch17hc6dd573b3aef1fa4E";
        let old_buffered = "_ZN4core5slice6rotate18ptr_rotate_memmove17h22bb6a79adad8278E";
        for name in [
            legacy,
            index,
            copy,
            range,
            swap,
            copy_impl,
            old_impl,
            rotate,
            old_rotate,
            dispatch,
            buffered,
            old_dispatch,
            old_buffered,
        ] {
            assert!(runtime_helper(name), "{name}");
            assert!(follow_code(name));
            assert!(!runtime_helper(&name.replace("4core", "4user")));
            assert!(!runtime_helper(&name.replace("5slice", "5array")));
            assert!(!runtime_helper(&name[..name.len() - 1]));
            assert!(!runtime_helper(&format!("{name}.llvm")));
        }
        for method in [
            "15copy_from_slice",
            "16clone_from_slice",
            "15swap_with_slice",
            "13binary_search",
            "11rotate_left",
            "12rotate_right",
        ] {
            assert!(runtime_helper(&swap.replace("15swap_with_slice", method)));
            assert!(runtime_helper(&legacy.replace("11copy_within", method)));
        }
        for ty in ["9RangeFrom", "14RangeInclusive", "16RangeToInclusive"] {
            assert!(runtime_helper(&copy.replace("5Range", ty)));
        }
        assert!(runtime_helper(
            &copy.replace("INtNtNtB5_3ops5range5RangejE", "NtNtNtB5_3ops5range9RangeFull")
        ));
        for bad in [
            copy_impl.replace("implhE", "implE"),
            copy_impl.replace("implhE", "implhhE"),
            copy_impl.replace("implhE", "implRhE"),
            rotate.replace("6rotate", "6helper"),
            rotate.replace("rotatetE", "rotateRtE"),
            old_rotate.replace("10ptr_rotate", "11rotate_left"),
            dispatch.replace("6rotate", "6helper"),
            dispatch.replace("dispatchtE", "dispatchRtE"),
            dispatch.replace("dispatchtE", "dispatchE"),
            dispatch.replace("rotate_dispatch", "rotate_displace"),
            dispatch.replace("19ptr_rotate_dispatch", "10ptr_rotate_dispatch"),
            buffered.replace("memmovehE", "memmovehhE"),
            buffered.replace("rotate_memmove", "rotate_memcopy"),
            buffered.replace(
                "Cskl7wbiWny7h_14rust_rotations",
                "NtCskl7wbiWny7h_14rust_rotations5inner",
            ),
            old_dispatch.replace("rotate_dispatch", "rotate_displace"),
            old_dispatch.replace("19ptr_rotate_dispatch", "10ptr_rotate_dispatch"),
            old_buffered.replace("rotate_memmove", "rotate_memcopy"),
            old_buffered.replace("6rotate", "6helper"),
            old_buffered.replace("17h2", "17hx"),
            old_impl.replace("20copy", "19copy"),
            legacy.replace("$T$", "$U$"),
            legacy.replace("17h8", "17hx"),
            legacy.replace("11copy_within", "4copy"),
            index.replace("5index", "5other"),
            copy.replace("Sm", "Rm"),
            copy.replace("5Rangej", "5Rangem"),
            copy.replace("B5_", "B6_"),
            copy.replace("5Range", "5Other"),
            copy.replace("11copy_within", "15swap_with_slice"),
            range.replace("5index", "5other"),
            swap.replace("15swap_with_slice", "11copy_within"),
        ] {
            assert!(!runtime_helper(&bad), "{bad}");
        }
    }

    #[test]
    fn follow_only_core_nonzero_word_operations() {
        let name = "_RNvMse_NtNtCshGx1OQvg5xJ_4core3num7nonzeroINtB5_7NonZeromE3getB9_";
        assert!(follow_code(name));
        assert!(follow_code(&name.replace("mE3get", "tE3new")));
        for other in [
            name.replace("4core", "4user"),
            name.replace("7NonZero", "7Another"),
            name.replace("3get", "3set"),
            name.replace("mE3", "fE3"),
            name.replace("B9_", "B5_"),
            format!("{name}C3app"),
            format!("{name}.llvm"),
        ] {
            assert!(!follow_code(&other), "{other}");
        }
    }

    #[test]
    fn sorted_helpers_require_the_same_owner_and_trait() {
        let name = concat!(
            "_RINvYINtNtNtNtCs77lLW6x7EPN_4core4iter8adapters3map3MapINtNtNtBc_5slice4iter4ItermE",
            "NCNvCsbFmaYd8lJJQ_11rust_sorted10count_keys0ENtNtNtBa_6traits8iterator8Iterator",
            "12is_sorted_byNCNvYB3_B22_9is_sorted0EB1n_"
        );
        let legacy = "_ZN4core4iter6traits8iterator8Iterator12is_sorted_by17hca885e82ff66a107E";
        for symbol in [name, legacy] {
            assert!(runtime_helper(symbol));
            assert!(!runtime_helper(&symbol.replace("4core", "4user")));
            assert!(!runtime_helper(&symbol.replace("8Iterator", "8NotATrait")));
            assert!(!runtime_helper(&symbol.replace("is_sorted_by", "is_sorted_in")));
            assert!(!runtime_helper(&format!("{symbol}.llvm")));
        }
        for wrong in [
            name.replace("B3_", "B4_"),
            name.replace("B22_", "B23_"),
            name.replace("B1n_", "B1o_"),
            name.replace("3Map", "3Zip"),
            name.replace("4Iter", "4Walk"),
            name.replace("9is_sorted", "9unrelated"),
        ] {
            assert!(!runtime_helper(&wrong), "{wrong}");
        }
    }

    #[test]
    fn ordering_helpers_require_complete_owners_traits_and_callbacks() {
        let lt = "_RNvYNtNtCshGx1OQvg5xJ_4core3cmp8OrderingNtB4_10PartialOrd2ltB6_";
        let cmp = "_RNvXs8_NtCshGx1OQvg5xJ_4core3cmpNtB5_8OrderingNtB5_10PartialOrd11partial_cmpB7_";
        let raw = "_RNvXs18_NtNtCshGx1OQvg5xJ_4core3cmp5implsaNtB8_10PartialOrd11partial_cmpBa_";
        let predicate = "_RNvMNtCshGx1OQvg5xJ_4core3cmpNtB2_8Ordering5is_ltB4_";
        let wrapped =
            "_RINvMNtCshGx1OQvg5xJ_4core6optionINtB3_6OptionNtNtB5_3cmp8OrderingE11is_some_andNvMBK_BI_5is_ltEB5_";
        let call =
            "_RNvYNvMNtCshGx1OQvg5xJ_4core3cmpNtB5_8Ordering5is_ltINtNtNtB7_3ops8function6FnOnceTBu_EE9call_onceB7_";
        for name in [
            lt,
            cmp,
            raw,
            predicate,
            &predicate.replace("5is_lt", "6as_raw"),
            wrapped,
            call,
        ] {
            assert!(runtime_helper(name), "{name}");
            assert!(!runtime_helper(&name.replace("4core", "4user")));
            assert!(!runtime_helper(&name.replace("3cmp", "3ops")));
            assert!(!runtime_helper(&format!("{name}.llvm")));
        }
        for name in [
            lt.replace("8Ordering", "8Anything"),
            lt.replace("B6_", "B4_"),
            lt.replace("2lt", "2eq"),
            cmp.replace("10PartialOrd", "3Ord"),
            cmp.replace("B5_", "B7_"),
            raw.replace("5implsa", "5implsh"),
            raw.replace("11partial_cmp", "2lt"),
            predicate.replace("5is_lt", "5is_ok"),
            wrapped.replace("6Option", "6Result"),
            wrapped.replace("11is_some_and", "11is_none_and"),
            wrapped.replace("BK_", "BI_"),
            wrapped.replace("5is_lt", "6as_raw"),
            call.replace("6FnOnce", "5FnMut"),
            call.replace("TBu_E", "TB5_E"),
            call.replace("TBu_E", "TBu_aE"),
            call.replace("9call_once", "4call"),
        ] {
            assert!(!runtime_helper(&name), "{name}");
        }
    }

    #[test]
    fn follow_only_the_nested_alignment_helper() {
        let symbol = "_RNvNvNtCs77lLW6x7EPN_4core3ptr12align_offset7mod_inv";
        assert!(runtime_helper(symbol));
        for other in [
            symbol.replace("4core", "4user"),
            symbol.replace("NvNv", "NvNt"),
            symbol.replace("3ptr", "3num"),
            symbol.replace("12align_offset", "7another"),
            symbol.replace("7mod_inv", "7mod_mul"),
            format!("{symbol}.llvm"),
        ] {
            assert!(!runtime_helper(&other), "{other}");
        }
    }

    #[test]
    fn follow_only_complete_core_variant_methods() {
        let unwrap = "_RNvMNtCshGx1OQvg5xJ_4core6optionINtB2_6OptionmE9unwrap_orB4_";
        let branch = "_RNvXsJ_NtCshGx1OQvg5xJ_4core6optionINtB5_6OptionRtENtNtNtB7_3ops9try_trait3Try6branchB7_";
        let residual = "_RNvXsK_NtCshGx1OQvg5xJ_4core6optionINtB5_6OptiontEINtNtNtB7_3ops9try_trait12FromResidualIBy_NtNtB7_7convert10InfallibleEE13from_residualB7_";
        let result = unwrap.replace("6option", "6result").replace("6Optionm", "6Resultmu");
        for name in [unwrap, branch, residual, &result] {
            assert!(runtime_helper(name), "{name}");
            assert!(!runtime_helper(&name.replace("4core", "4user")));
            assert!(!runtime_helper(&format!("{name}.llvm")));
        }
        for name in [
            unwrap.replace("B2_", "B4_"),
            branch.replace("3Try", "3Map"),
            branch.replace("6branch", "6broken"),
            residual.replace("By_", "B7_"),
            residual.replace("10Infallible", "5Error"),
            result.replace("6Resultmu", "6Resultm"),
        ] {
            assert!(!runtime_helper(&name), "{name}");
        }
    }

    #[test]
    fn follow_only_complete_ready_poll_paths() {
        let legacy = "_ZN84_$LT$core..future..ready..Ready$LT$T$GT$$u20$as$u20$core..future..future..Future$GT$4poll17hf8cdb31fc4b3b6bdE";
        assert!(follow_code(legacy));
        assert!(decode(legacy).is_none());
        for bad in [
            legacy.replace("84_", "83_"),
            legacy.replace("core..future..ready", "user..future..ready"),
            legacy.replace("Ready$LT$T", "Ready$LT$U"),
            legacy.replace("future..Future", "future..Either"),
            legacy.replace("4poll", "4push"),
            legacy.replace("17hf", "17hx"),
            format!("{legacy}.llvm"),
        ] {
            assert!(!follow_code(&bad), "{bad}");
        }

        let base = "_RNvXs_NtNtCs77lLW6x7EPN_4core6future5readyINtB4_5ReadymENtNtB6_6future6Future4poll";
        assert!(follow_code(base));
        assert!(follow_code(&format!("{base}CskxrpofaJB94_8executor")));
        assert!(follow_code(&base.replace("Readym", "Readyu")));
        for bad in [
            base.replace("4core", "4user"),
            base.replace("5Ready", "5Other"),
            base.replace("Readym", "Readymm"),
            base.replace("B4_", "B6_"),
            base.replace("6Future", "6Either"),
            base.replace("4poll", "4push"),
            format!("{base}C4app"),
            format!("{base}C4demo.llvm"),
        ] {
            assert!(!follow_code(&bad), "{bad}");
        }
    }

    #[test]
    fn recognize_only_complete_closure_symbols() {
        let legacy = "_ZN18rust_async_generic4work7combine28_$u7b$$u7b$closure$u7d$$u7d$17hd3631e0dfc6c4860E";
        for bad in [
            legacy.replace("18rust", "17rust"),
            legacy.replace("4work", "04work"),
            legacy.replace("4work7combine", ""),
            legacy.replace("28_", "27_"),
            legacy.replace("closure", "closure2"),
            legacy.replace("17h", "3foo17h"),
            legacy.replace("17hd", "17hx"),
        ] {
            assert!(!follow_code(&bad), "{bad}");
        }
        for name in [
            legacy,
            "_ZN10rust_async10two_pauses28_$u7b$$u7b$closure$u7d$$u7d$17hce984d3f6a3cfff3E",
            "_ZN4demo4poll28_$u7b$$u7b$closure$u7d$$u7d$28_$u7b$$u7b$closure$u7d$$u7d$17h0123456789abcdefE",
            "_RNCNvCs5PBkOBGtXDR_10rust_async10two_pauses0B3_",
            "_RNCINvNtCsiVfo4bpqSfp_18rust_async_generic4work7combinetE0B6_",
            "_RNCNCINvC4demo4pollmKj2_E00B6_",
            "_RNCNvC4demo4polls_0",
            "_RNCNCNvC4demo4poll00",
        ] {
            assert!(closure(name));
            assert!(decode(name).is_none());
            assert!(!closure(&format!("{name}x")));
            assert!(!closure(&name[1..]));
        }
        assert!(!closure("_RNCNvC4demo4poll0B1_"));
        assert!(!closure("_RNCNvC4demo4poll"));
        assert!(!closure("_RNvC4demo4poll"));
        assert!(!closure("_RNCINvC4demo4pollE0"));
        assert!(!closure("_RNCINvC4demo4pollm0"));
    }

    #[test]
    fn only_complete_core_panic_imports() {
        for name in [
            "_RNvNtNtNtCs77lLW6x7EPN_4core3num3imp14overflow_panic3add",
            "_RNvNtNtCsaFjvQsOnSLx_4core3num14overflow_panic3div",
            "_ZN4core9panicking5panic17h0123456789abcdefE",
            "_RNvNtCs77lLW6x7EPN_4core9panicking18panic_bounds_check",
            "_RINvNtCs77lLW6x7EPN_4core9panicking13assert_failedjjEB4_",
            "_RNvNvNtCs77lLW6x7EPN_4core5slice20copy_from_slice_impl17len_mismatch_fail",
        ] {
            assert!(panic_import(name), "{name}");
            assert!(!panic_import(&format!("{name}x")));
            assert!(!panic_import(&name.replace("4core", "4user")));
            assert!(!panic_import(&name[1..]));
        }
        for name in [
            "_RNvNtNtNtCs77lLW6x7EPN_4core3num3imp14overflow_panic4hook",
            "_RNvNtNtCsaFjvQsOnSLx_4core3num14overflow_panic6negate",
            "panic",
            "core::panicking::panic",
            "_RNvNtC4core9panicking10panic_hook",
            "_RNvNtC4core5other5panic",
        ] {
            assert!(!panic_import(name));
        }
    }

    fn path(s: &str) -> Option<String> {
        decode(s).map(|(path, _)| path)
    }

    #[test]
    fn inline_functions_can_name_the_instantiating_crate() {
        let symbol = "_RNvNtCsaE6iXzQerSj_8arrayvec4char11encode_utf8";
        assert_eq!(
            path(&format!("{symbol}B3_")).as_deref(),
            Some("arrayvec::char::encode_utf8")
        );
        for suffix in ["B1_", "B3_B3_", "C8arrayvec", "C5other"] {
            assert_eq!(path(&format!("{symbol}{suffix}")), None);
        }
    }

    #[test]
    fn owner_paths_and_backreferences() {
        for (sym, name) in [
            (
                "_RNvXCs9NbXVWb2pvv_10trait_caseNtB2_7CounterNtB2_4Bump5delta",
                "trait_case::<Counter as Bump>::delta",
            ),
            (
                "_RNvYNtCs9NbXVWb2pvv_10trait_case7CounterNtB4_4Bump5totalB4_",
                "trait_case::<Counter as Bump>::total",
            ),
            (
                "_RNvMNtCsjH2grwhjPbt_7methods6sampleNtB2_6Header4read",
                "methods::sample::Header::read",
            ),
            (
                "_RNvMs0_CsdVvHiGTuO1W_6ownersNtNtB5_5outer6Record4sub2",
                "owners::outer::Record::sub2",
            ),
            (
                "_RNvMNtNtCsdVvHiGTuO1W_6owners5outer6nestedNtB4_6Record3sub",
                "owners::outer::Record::sub",
            ),
            ("_RNvMs_CsdVvHiGTuO1W_6ownersNtB4_4Root4more", "owners::Root::more"),
        ] {
            assert_eq!(decode(sym), Some((name.into(), Some(true))));
        }
        for sym in [
            "_RNvMNtCsjH2grwhjPbt_7methods6sampleNtB3_6Header4read",
            "_RNvMNtCsjH2grwhjPbt_7methods6sampleNtB2_6Header4read.llvm",
            "_RNvXs1_CsdVvHiGTuO1W_6ownersNtB5_4RootNtB5_1A12trait_method.more",
        ] {
            assert_eq!(decode(sym), None);
        }
    }

    #[test]
    fn generic_method_owners_are_part_of_the_path() {
        for (symbol, path) in [
            (
                "_RNvXCs61uZ5YyNc35_6gtraitNtB2_5ValueINtB2_3GetmE3get",
                "gtrait::<Value as Get<u32>>::get",
            ),
            (
                "_RNvYNtCs61uZ5YyNc35_6gtrait5ValueINtB4_3GetmE7forwardB4_",
                "gtrait::<Value as Get<u32>>::forward",
            ),
            (
                "_RNvMNtCsb3cNN2TPojU_8wrappers8countersINtB2_7CounterjE4readB4_",
                "wrappers::counters::Counter<usize>::read",
            ),
            (
                "_RNvMs_NtCsb3cNN2TPojU_8wrappers8countersINtB4_7CountermE8increase",
                "wrappers::counters::Counter<u32>::increase",
            ),
            ("_RNvMC3appINtB2_4PairlmE3getB2_", "app::Pair<i32,u32>::get"),
        ] {
            assert_eq!(decode(symbol), Some((path.into(), Some(true))));
        }
        for bad in [
            "_RNvMC3appINtB2_4PairE3getB2_",
            "_RNvMC3appINtB2_4Pairlm3getB2_",
            "_RNvMC3appINtB2_4PairlmE3getB1_",
        ] {
            assert_eq!(decode(bad), None);
        }
    }

    #[test]
    fn only_the_observed_cargo_instantiator_can_supply_a_generic_symbol() {
        let mut prog = Program::default();
        let callee = "helper::peek::<&[u8]>";
        let other = "helper::peek::<&mut [u8]>";
        prog.rust_instantiators
            .entry(callee.into())
            .or_default()
            .insert("app".into());
        prog.rust_instantiators
            .entry(other.into())
            .or_default()
            .insert("dep".into());
        let bind_symbol = |symbol: &str, code| {
            let kind = if code { "T" } else { "D" };
            let image = Image::from_raw(&[0; 4], 0x1000, &format!("00001000 {kind} {symbol}\n")).unwrap();
            bind(&prog, &image, [(callee, false), (other, false)].into_iter(), code).addr
        };
        let good = "_RINvC6helper4peekRShECs2_3app";
        assert_eq!(bind_symbol(good, true)[callee], Some(0x1000));
        assert!(bind_symbol(good, false).is_empty());
        assert!(decode(good).is_none());
        for bad in [
            good.replace("3app", "3dep"),
            good.replace("RSh", "QSh"),
            good.replace("Cs2_3app", "NtCs2_3app3sub"),
            good.replace("Cs2_3app", "Cs2_3appC3app"),
            good.replace("Cs2_3app", "Cs2_4app"),
        ] {
            assert!(bind_symbol(&bad, true).is_empty(), "{bad}");
        }
    }

    #[test]
    fn generic_paths_include_every_argument() {
        assert_eq!(
            path("_RINvNtCslaHmacVbKlo_5basic3lib5firstmKj4_EB4_").as_deref(),
            Some("basic::lib::first::<u32,4usize>")
        );
        assert_eq!(
            path("_RINvCslaHmacVbKlo_5basic9incrementKm1a_EB2_").as_deref(),
            Some("basic::increment::<26u32>")
        );
        assert_eq!(
            path("_RINvNtCs3SkwwY5uKbQ_15bounded_fixture3ops3bitINtNtB4_4data4CellmEEB4_").as_deref(),
            Some("bounded_fixture::ops::bit::<data::Cell<u32>>")
        );
        for sym in [
            "_RINvC3app3fooNtB3_4WordEB2_",
            "_RINvC3app3fooB2_EB2_",
            "_RINvC3app3fooINtB2_4PairmEB2_",
            "_RINvC3app3fooNtC4else4WordEB2_",
            "_RINvC3app3foomEB1_",
            "_RINvC3app3foomEB2_x",
            "_RINvC3app3fooEB2_",
            "_RINvC3app3fooKm_EB2_",
            "_RINvC3app3foomEC4else",
        ] {
            assert_eq!(decode(sym), None);
        }
    }

    #[test]
    fn compound_arguments_preserve_type_boundaries() {
        for (encoded, ty) in [
            ("TmjE", "(u32,usize)"),
            ("Ahj10_", "[u8;16]"),
            ("RSi", "&[isize]"),
            ("QSh", "&mut [u8]"),
            ("Re", "&str"),
            ("Qe", "&mut str"),
            ("Pj", "*const usize"),
            ("Om", "*mut u32"),
            ("RINtB2_6BuffertKj4_E", "&Buffer<u16,4usize>"),
            ("INtNtC4core6option6OptionjE", "::core::option::Option<usize>"),
            ("INtNtC4core6result6ResultmuE", "::core::result::Result<u32,()>"),
            ("INtNtNtC4core4task4poll4PollmE", "::core::task::poll::Poll<u32>"),
        ] {
            let symbol = format!("_RINvC3app4pass{encoded}EB2_");
            assert_eq!(path(&symbol), Some(format!("app::pass::<{ty}>")), "{symbol}");
        }
        let repeated = "_RINvCsef2MaAJiE1N_7complex9pair_passRAjj4_By_EB2_";
        assert_eq!(
            path(repeated).as_deref(),
            Some("complex::pair_pass::<&[usize;4],&[usize;4]>")
        );
        for offset in ["B2_", "Bx_", "Bz_", "BA_", "BC_"] {
            assert_eq!(path(&repeated.replace("By_", offset)), None);
        }
        for encoded in [
            "TmE",
            "Tjm",
            "AhKm4_",
            "Ahm4_",
            "Ahj_",
            "Oe",
            "Sh",
            "RKh1_",
            "OB2_",
            "INtNtC4else6option6OptionmE",
            "INtNtC4core6option6OptionmjE",
            "INtNtC4core6result6ResultmE",
            "INtNtNtC4core4task4fake4PollmE",
            "INtNtNtC4core4task4poll4PollmmE",
        ] {
            let symbol = format!("_RINvC3app4pass{encoded}EB2_");
            assert_eq!(path(&symbol), None, "{symbol}");
        }
    }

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
