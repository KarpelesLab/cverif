//! Explicit build facts for Rust records, variants and unresumed
//! futures. The binary being checked never supplies its own layout.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Layout {
    pub(super) size: u32,
    align: u32,
    fields: BTreeMap<String, u32>,
    pub(super) deques: BTreeMap<String, BTreeMap<String, u32>>,
}

pub(super) const TAG: &str = "<variant>";

fn identifier(s: &str) -> bool {
    s != "_"
        && s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn bytes(s: &str) -> Result<u32> {
    s.parse::<u32>()
        .ok()
        .filter(|&n| n <= i32::MAX as u32 && s.bytes().all(|c| c.is_ascii_digit()))
        .ok_or_else(|| format!("invalid Rust layout byte count '{s}'"))
}

impl Options {
    /// Declare a scalar representation for a fieldless enum with one
    /// empty alternative. Supply the exact bit pattern, even for a
    /// signed discriminant. The chosen encoding can vary across builds.
    pub fn add_enum_empty(&mut self, fact: &str) -> Result<()> {
        let (path, bits) = fact.split_once('=').ok_or("expected --rust-enum-empty path=bits")?;
        if !path.contains("::") || !path.split("::").all(identifier) {
            return Err(format!("expected a crate-qualified Rust enum path, found '{path}'"));
        }
        let (digits, base) = bits.strip_prefix("0x").map_or((bits, 10), |hex| (hex, 16));
        let word = u64::from_str_radix(digits, base)
            .ok()
            .filter(|_| !digits.starts_with('+'))
            .ok_or_else(|| format!("invalid Rust enum empty bit pattern '{bits}'"))?;
        if self.enum_empty.contains_key(path) {
            return Err(format!("duplicate Rust enum empty bit pattern for '{path}'"));
        }
        self.enum_empty.insert(path.to_owned(), word);
        Ok(())
    }

    /// Record an Option, Result or borrowed type layout for a standalone
    /// or Cargo build, e.g. `Option<[u8;64]> size=65 align=1 tag@0 some@1`
    /// or `Result<u8,app::Error> ok=0x110002`. Standalone builds can also
    /// provide async constructor layouts. For structs and futures,
    /// supply the full Rust path, size, alignment and each field offset in bytes, e.g.
    /// `app::buf::Guard size=8 align=4 target@0 len@4` or
    /// `app::task::<future> size=8 align=4 x@0 <state>@4`.
    /// Tuple structs use declaration indices, as in
    /// `app::Pair size=8 align=4 0@4 1@0`.
    pub fn add_layout(&mut self, fact: &str) -> Result<()> {
        let mut words = fact.split_ascii_whitespace();
        let path = words.next().ok_or("expected Rust layout path")?;
        if let Some(count) = path.strip_prefix("Option<[u8;").and_then(|s| s.strip_suffix("]>")) {
            let n = bytes(count)?;
            if !(1..=memory::MAX_ELEMENTS).contains(&n)
                || !words.eq([format!("size={}", n + 1).as_str(), "align=1", "tag@0", "some@1"])
            {
                return Err(format!("unsupported Rust byte array option layout '{fact}'"));
            }
            if !self.option_arrays.insert(n) {
                return Err(format!("duplicate Rust layout for '{path}'"));
            }
            return Ok(());
        }
        if let Some((ok, error)) = path
            .strip_prefix("Result<")
            .and_then(|s| s.strip_suffix('>'))
            .and_then(|s| s.split_once(','))
        {
            let payload = match ok {
                "u8" => UCHAR,
                "()" => VOID,
                _ => return Err(format!("unsupported Rust Result layout '{path}'")),
            };
            if !error.contains("::") || !error.split("::").all(identifier) {
                return Err(format!("expected a crate-qualified Rust enum path, found '{error}'"));
            }
            let tag = match (words.next(), words.next()) {
                (Some("ok=0x110002"), None) => 0x110002,
                (Some("ok=0xffffffff"), None) => u32::MAX,
                _ => return Err("expected ok=0x110002 or ok=0xffffffff for a Rust Result layout".into()),
            };
            let tags = self.result_niches.entry(error.into()).or_default();
            if tags.contains_key(&payload) {
                return Err(format!("duplicate Rust layout for '{path}'"));
            }
            tags.insert(payload, tag);
            return Ok(());
        }
        if self.cargo && path.ends_with(future::SUFFIX) {
            return Err("async constructor layouts require a standalone Rust crate".into());
        }
        let item = path.strip_suffix(future::SUFFIX).unwrap_or(path);
        let item = if path.ends_with(future::SUFFIX)
            && let Some((base, args)) = item.split_once("::<")
        {
            // The full key, including the type and const arguments, must
            // match a constructor instantiated while reading the source.
            if !args.strip_suffix('>').is_some_and(|args| {
                args.split(',')
                    .all(|arg| !arg.is_empty() && arg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            }) {
                return Err(format!("invalid Rust constructor arguments in '{path}'"));
            }
            base
        } else {
            item
        };
        if !item.contains("::") || !item.split("::").all(identifier) {
            return Err(format!("expected a crate-qualified Rust struct path, found '{path}'"));
        }
        let size = bytes(
            words
                .next()
                .and_then(|w| w.strip_prefix("size="))
                .ok_or("expected size=N")?,
        )?;
        let align = bytes(
            words
                .next()
                .and_then(|w| w.strip_prefix("align="))
                .ok_or("expected align=N")?,
        )?;
        if size == 0 || !align.is_power_of_two() || align > 1 << 29 || !size.is_multiple_of(align) {
            return Err(format!("invalid Rust layout size or alignment for '{path}'"));
        }
        // Tuple structs use the canonical decimal field names assigned when
        // reading the declaration. Async layouts still name parameters.
        let future = path.ends_with(future::SUFFIX);
        let field_name = |s: &str| identifier(s) || !future && s.parse::<u32>().is_ok_and(|i| i.to_string() == s);
        let mut fields = BTreeMap::new();
        let mut deques = BTreeMap::<String, BTreeMap<String, u32>>::new();
        for word in words {
            let (field, off) = word.split_once('@').ok_or("expected field@offset")?;
            if let Some((outer, inner)) = field.split_once('.')
                && !future
                && field_name(outer)
                && matches!(inner, "buf" | "head" | "len" | "buf.cap" | "buf.ptr")
            {
                if deques
                    .entry(outer.into())
                    .or_default()
                    .insert(inner.into(), bytes(off)?)
                    .is_some()
                {
                    return Err(format!("duplicate field '{field}' in Rust layout for '{path}'"));
                }
                continue;
            }
            let state = future && field == future::STATE;
            let tag = !future && field == TAG;
            if !(field_name(field) || state || tag) || fields.insert(field.to_owned(), bytes(off)?).is_some() {
                return Err(format!(
                    "invalid or duplicate field '{field}' in Rust layout for '{path}'"
                ));
            }
        }
        if let Some(&off) = fields.get(TAG)
            && (fields.len() != 1 || off != 0 || size != align || !matches!(size, 1 | 2 | 4))
        {
            return Err(format!("invalid Rust fieldless enum layout for '{path}'"));
        }
        if fields.is_empty() {
            return Err(format!("missing field offsets in Rust layout for '{path}'"));
        }
        if self.layouts.contains_key(path) {
            return Err(format!("duplicate Rust layout for '{path}'"));
        }
        for (name, offsets) in &deques {
            if !fields.contains_key(name) || !deque::valid(offsets) {
                return Err(format!("invalid VecDeque field offsets for '{path}.{name}'"));
            }
        }
        self.layouts.insert(
            path.to_owned(),
            Layout {
                size,
                align,
                fields,
                deques,
            },
        );
        Ok(())
    }

    /// A native array layout must match a selected signature. A local
    /// Option or an unrelated Cargo crate cannot consume a stale fact.
    pub(crate) fn check_option_arrays(prog: &Program) -> Result<()> {
        if prog.rust_option_arrays.is_empty() {
            return Ok(());
        }
        let mut unused = prog.rust_option_arrays.clone();
        for (&id, abi) in &prog.rust {
            if !abi.native_abi {
                continue;
            }
            let f = &prog.funcs[id as usize];
            for &ty in f.ty.params.iter().chain([&f.ty.ret]) {
                if let Some(n) = option::payload(prog, ty).and_then(|inner| option::byte_array(prog, inner)) {
                    unused.remove(&n);
                }
            }
        }
        if let Some(n) = unused.first() {
            return Err(format!("no native Rust signature uses Option<[u8;{n}]>"));
        }
        Ok(())
    }

    pub(crate) fn has_future_layout(&self) -> bool {
        self.layouts.keys().any(|path| path.ends_with(future::SUFFIX))
    }

    /// A skipped Cargo target cannot silently discard a build fact. Resolve
    /// against the selected targets (including any skipped ones) first,
    /// then require its root in the units still being assembled.
    pub(crate) fn check_cargo_layouts(
        &self,
        targets: &[project::Target],
        mut present: impl FnMut(&std::path::Path) -> bool,
    ) -> Result<()> {
        if self.has_future_layout() {
            return Err("async constructor layouts require a standalone Rust crate".into());
        }
        for full in self.layouts.keys() {
            let (root, _) = full.split_once("::").unwrap();
            let mut matching = targets
                .iter()
                .filter(|t| !t.options.reexport_only && t.instance().or(t.options.crate_name.as_deref()) == Some(root));
            if !matching.next().is_some_and(|t| present(&t.path)) || matching.next().is_some() {
                return Err(format!("Rust layout '{full}' needs one matching Cargo target"));
            }
        }
        Ok(())
    }
}

impl Layout {
    pub(super) fn enum_tag(&self) -> Option<TypeId> {
        self.fields.contains_key(TAG).then(|| match self.size {
            1 => UCHAR,
            2 => USHORT,
            4 => UINT,
            _ => unreachable!(),
        })
    }

    pub(super) fn install(&self, prog: &mut Program, ty: TypeId, path: &str) -> Result<()> {
        let Type::Record(id) = *prog.ty(ty) else {
            return Err("expected a Rust record".into());
        };
        let record = &prog.records[id as usize];
        let mut fields = BTreeSet::new();
        let mut spans = Vec::new();
        for f in &record.fields {
            let name = f.name.as_ref();
            let supported = if self.deques.contains_key(name) {
                deque::is(prog, f.ty)
            } else {
                prog.is_scalar(f.ty)
            };
            if !fields.insert(name) || !supported {
                return Err(format!("duplicate or unsupported field '{name}'"));
            }
            let &start = self.fields.get(name).ok_or_else(|| format!("missing field '{name}'"))?;
            let size = prog.size_of(f.ty).filter(|&n| n > 0).ok_or("unknown field size")?;
            let align = prog.align_of(f.ty);
            if align > self.align || !start.is_multiple_of(align) {
                return Err(format!("misaligned field '{name}'"));
            }
            let end = start
                .checked_add(size)
                .filter(|&end| end <= self.size)
                .ok_or_else(|| format!("field '{name}' exceeds the record size"))?;
            spans.push((start, end));
        }
        if fields.len() != self.fields.len() {
            return Err("unexpected field in layout".into());
        }
        spans.sort_unstable();
        if spans.windows(2).any(|pair| pair[0].1 > pair[1].0) {
            return Err("overlapping fields".into());
        }
        let record = &mut prog.records[id as usize];
        record.align = self.align;
        record.size = self.size;
        let mut fact = format!("Rust layout {path} size={} align={}", self.size, self.align);
        for f in &mut record.fields {
            f.offset = self.fields[f.name.as_ref()];
            write!(fact, " {}@{}", f.name, f.offset).unwrap();
            if let Some(offsets) = self.deques.get(f.name.as_ref()) {
                for (member, offset) in offsets {
                    write!(fact, " {}.{member}@{offset}", f.name).unwrap();
                }
            }
        }
        if !self.deques.is_empty() {
            fact.push_str(" (VecDeque size=16 align=4 buf size=8, clear resets head and len)");
        }
        prog.rust_layouts.insert(ty, fact);
        Ok(())
    }
}

/// Look up the defining path once the crate's aliases and fields are known.
/// A struct layout only permits borrowing the record. An empty discriminant
/// enables native scalar variant arguments and results.
pub(super) fn apply(prog: &mut Program, krate: &Crate<'_>, opts: &Options) -> Result<()> {
    for (full, tags) in &opts.result_niches {
        let (root, path) = full.split_once("::").unwrap();
        let types = &krate.names.types;
        if root != krate.name || !types.named.contains_key(path) {
            continue;
        }
        if prog.rust_result_niches.values().any(|(_, name)| name == full) {
            return Err(format!("ambiguous Rust enum definition '{full}'"));
        }
        let ty = types.named[path];
        let (module, name) = path.rsplit_once("::").unwrap_or(("", path));
        let plain = krate.decls.iter().any(|d| {
            d.module == module
                && d.head.peek() == "enum"
                && d.head.t.get(1).is_some_and(|t| t.text == name)
                && d.export.repr.is_none()
                && d.export.repr_align.is_none()
                && d.export.unsupported.is_none()
        });
        if !plain || types.paths.get(&ty).is_none_or(|s| s != path) || !variant::char_index_error(types, ty) {
            return Err(format!(
                "expected a Rust enum with (char, u32) fields then two unit variants at '{full}'"
            ));
        }
        for (&payload, &tag) in tags {
            prog.rust_result_niches.insert((payload, ty), (tag, full.clone()));
        }
    }
    for (full, &bits) in &opts.enum_empty {
        let types = &krate.names.types;
        let ty = if full == "core::cmp::Ordering" {
            types.ordering
        } else {
            let (root, path) = full.split_once("::").unwrap();
            if root != krate.name || !types.named.contains_key(path) {
                // Another crate in the same build can supply the enum.
                // Check for unused entries once all crates have been read.
                continue;
            }
            if prog.rust_enum_empty.values().any(|(_, name)| name == full) {
                return Err(format!("ambiguous Rust enum definition '{full}'"));
            }
            // An alias cannot supply a second encoding for the same enum.
            let &ty = types
                .named
                .get(path)
                .filter(|&&ty| types.paths.get(&ty).is_some_and(|p| p == path) && prog.rust_enums.contains_key(&ty))
                .ok_or_else(|| format!("expected a fieldless integer-repr enum defined at '{full}'"))?;
            ty
        };
        let mask = u64::MAX >> (64 - prog.bits(ty));
        if bits > mask || prog.rust_enums[&ty].iter().any(|&tag| tag & mask == bits) {
            return Err(format!("invalid or occupied empty bit pattern {bits:#x} for '{full}'"));
        }
        prog.rust_enum_empty.insert(ty, (bits, full.clone()));
    }
    for (full, layout) in &opts.layouts {
        if full.ends_with(future::SUFFIX) {
            // Matched when collecting function signatures below.
            continue;
        }
        let (root, path) = full.split_once("::").unwrap();
        if opts.cargo && (root != krate.name || opts.reexport_only) {
            continue;
        }
        let (module, name) = path.rsplit_once("::").unwrap_or(("", path));
        let mut matching = krate.decls.iter().filter(|d| {
            d.module == module
                && matches!(d.head.peek(), "struct" | "enum" | "type" | "union")
                && d.head.t.get(1).is_some_and(|t| t.text == name)
        });
        let tag = layout.enum_tag();
        let (kind, expected) = if tag.is_some() {
            ("enum", "plain fieldless enum with implicit discriminants")
        } else {
            ("struct", "plain struct")
        };
        let invalid = || format!("Rust layout '{full}' needs one {expected} in this crate");
        let d = matching.next().ok_or_else(invalid)?;
        let mut head = d.head;
        if root != krate.name
            || matching.next().is_some()
            || !head.eat(kind)
            || d.export.repr.is_some()
            || d.export.repr_align.is_some()
            || d.export.unsupported.is_some()
        {
            return Err(invalid());
        }
        head.ident()?;
        generic::erase_lifetimes(&mut head);
        if d.body.is_none() {
            if kind != "struct" || head.peek() != "(" {
                return Err(invalid());
            }
            head.group("(")?;
        }
        let types = &krate.names.types;
        let &ty = types.named.get(path).ok_or_else(invalid)?;
        let supported = if tag.is_some() {
            types.variant_count.contains_key(&ty)
        } else {
            types.is_struct(ty)
        };
        if !head.t.is_empty() || !supported || types.paths.get(&ty).map(String::as_str) != Some(path) {
            return Err(invalid());
        }
        layout
            .install(prog, ty, full)
            .map_err(|e| format!("Rust layout '{full}': {e}"))?;
    }
    Ok(())
}
