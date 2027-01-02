//! Firmware images that are not ELF files: raw binaries, Intel HEX and Motorola S-record
//! files, described by a symbol table (`nm` output in any of its formats) and/or a GNU ld
//! link map.
//!
//! A line of an `nm` table may carry constant-time marks after the name (see [`Tag`]), so that
//! a table can name the functions and objects of a library that are constant time and secret
//! without any change to its sources.

use crate::image::{Image, Segment, SymKind, Symbol};
use std::collections::BTreeMap;

/// What a file given as the binary looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    Elf,
    IntelHex,
    Srec,
    Raw,
}

pub fn sniff(bytes: &[u8]) -> Format {
    if Image::is_elf(bytes) {
        return Format::Elf;
    }
    let text = |ok: fn(&[u8]) -> bool| {
        let mut lines = bytes
            .split(|&c| c == b'\n')
            .map(|l| l.trim_ascii())
            .filter(|l| !l.is_empty());
        let mut n = 0;
        lines.all(|l| {
            n += 1;
            ok(l)
        }) && n > 0
    };
    if text(|l| l[0] == b':' && l.len() >= 11 && l[1..].iter().all(u8::is_ascii_hexdigit)) {
        Format::IntelHex
    } else if text(|l| l[0] == b'S' && l.len() >= 10 && l[1..].iter().all(u8::is_ascii_hexdigit)) {
        Format::Srec
    } else {
        Format::Raw
    }
}

fn hex_bytes(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok())
        .collect()
}

/// Collects bytes at arbitrary addresses into maximal contiguous regions.
#[derive(Default)]
struct Regions(BTreeMap<u32, u8>);

impl Regions {
    /// A file that gives one address two different values describes no definite image (which
    /// one ends up in memory depends on the programming tool): refuse it.
    fn put(&mut self, addr: u32, data: &[u8]) -> Result<(), String> {
        for (i, &b) in data.iter().enumerate() {
            let a = addr.wrapping_add(i as u32);
            if self.0.insert(a, b).is_some_and(|old| old != b) {
                return Err(format!("address {a:#x} is given two different values"));
            }
        }
        Ok(())
    }

    fn finish(self) -> Vec<(u32, Vec<u8>)> {
        let mut out: Vec<(u32, Vec<u8>)> = Vec::new();
        for (a, b) in self.0 {
            match out.last_mut() {
                Some((start, d)) if start.wrapping_add(d.len() as u32) == a => d.push(b),
                _ => out.push((a, vec![b])),
            }
        }
        out
    }
}

/// Intel HEX: data records with extended segment / linear address records.
pub fn parse_ihex(text: &str) -> Result<Vec<(u32, Vec<u8>)>, String> {
    let mut regions = Regions::default();
    let mut upper = 0u32;
    for (ln, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let bad = |why: &str| format!("Intel HEX line {}: {why}", ln + 1);
        let rec = line
            .strip_prefix(':')
            .and_then(hex_bytes)
            .ok_or_else(|| bad("not a record"))?;
        if rec.len() < 5 || rec.len() != rec[0] as usize + 5 {
            return Err(bad("wrong length"));
        }
        if rec.iter().fold(0u8, |a, b| a.wrapping_add(*b)) != 0 {
            return Err(bad("bad checksum"));
        }
        let off = (rec[1] as u32) << 8 | rec[2] as u32;
        let data = &rec[4..rec.len() - 1];
        match rec[3] {
            0 => regions.put(upper.wrapping_add(off), data).map_err(|e| bad(&e))?,
            1 => break,
            2 if data.len() == 2 => upper = ((data[0] as u32) << 8 | data[1] as u32) << 4,
            4 if data.len() == 2 => upper = ((data[0] as u32) << 8 | data[1] as u32) << 16,
            3 | 5 => {} // start addresses
            _ => return Err(bad("unknown record type")),
        }
    }
    Ok(regions.finish())
}

/// Motorola S-records: S1/S2/S3 data records.
pub fn parse_srec(text: &str) -> Result<Vec<(u32, Vec<u8>)>, String> {
    let mut regions = Regions::default();
    for (ln, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let bad = |why: &str| format!("S-record line {}: {why}", ln + 1);
        let kind = line.as_bytes().get(1).copied().ok_or_else(|| bad("not a record"))?;
        let rec = line.get(2..).and_then(hex_bytes).ok_or_else(|| bad("not a record"))?;
        if !line.starts_with('S') || rec.is_empty() || rec.len() != rec[0] as usize + 1 {
            return Err(bad("wrong length"));
        }
        if rec.iter().fold(0u8, |a, b| a.wrapping_add(*b)) != 0xff {
            return Err(bad("bad checksum"));
        }
        let alen = match kind {
            b'1' => 2,
            b'2' => 3,
            b'3' => 4,
            _ => continue, // header, counts, start addresses
        };
        if rec.len() < alen + 2 {
            return Err(bad("wrong length"));
        }
        let addr = rec[1..1 + alen].iter().fold(0u32, |a, b| a << 8 | *b as u32);
        regions.put(addr, &rec[1 + alen..rec.len() - 1])?;
    }
    Ok(regions.finish())
}

/// The memory regions a non-ELF input file provides; a raw binary is placed at `base`.
pub fn regions_of(bytes: &[u8], base: u32) -> Result<Vec<(u32, Vec<u8>)>, String> {
    match sniff(bytes) {
        Format::IntelHex => parse_ihex(&String::from_utf8_lossy(bytes)),
        Format::Srec => parse_srec(&String::from_utf8_lossy(bytes)),
        _ => Ok(vec![(base, bytes.to_vec())]),
    }
}

/// How the bytes of an input section are used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Class {
    Code,
    Rodata,
    Data,
    Bss,
}

/// One input section placed by the linker (a line of the link map).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Contribution {
    pub addr: u32,
    pub size: u32,
    pub class: Class,
    /// Object file, `archive(member)` for library members; empty for linker fill.
    pub object: String,
    /// Output section it was placed in.
    pub section: String,
    /// Name of the input section.
    pub input: String,
}

/// Everything known about the layout of an image from text files.
#[derive(Default, Debug)]
#[non_exhaustive]
pub struct SymInfo {
    pub symbols: Vec<Symbol>,
    /// From a link map: memory regions (name, origin, length, attributes).
    pub memory: Vec<(String, u32, u32, String)>,
    /// From a link map: output sections (name, address, size, load address).
    pub sections: Vec<(String, u32, u32, Option<u32>)>,
    pub contributions: Vec<Contribution>,
    /// Constant-time marks of the lines of an `nm` table.
    pub tags: Vec<SymTag>,
    /// Absolute Thumb addresses supplied for initializer comparison.
    /// Keep them out of symbols so they cannot imply a code boundary.
    pub(crate) callbacks: Vec<(String, u32)>,
    /// Addresses of the objects an `nm` table places in a writable section (types `d`, `b`,
    /// `c`, `g`, `s`; see [`Image::changing`]).
    pub(crate) writable_objects: Vec<u32>,
}

impl SymInfo {
    pub fn merge(&mut self, other: SymInfo) {
        for s in other.symbols {
            match self.symbols.iter_mut().find(|t| {
                t.name == s.name && t.addr == s.addr && (t.kind == SymKind::Func) == (s.kind == SymKind::Func)
            }) {
                Some(t) => {
                    if t.size == 0 {
                        t.size = s.size;
                    }
                    if t.file.is_none() {
                        t.file = s.file;
                    }
                }
                None => self.symbols.push(s),
            }
        }
        self.memory.extend(other.memory);
        self.sections.extend(other.sections);
        self.contributions.extend(other.contributions);
        self.tags.extend(other.tags);
        self.callbacks.extend(other.callbacks);
        self.writable_objects.extend(other.writable_objects);
    }
}

/// A constant-time mark written after the name on a line of an `nm` table:
///
/// ```text
/// 08001234 00000120 T aes_encrypt ct=*key,*state
/// 08001400 T ct_compare ct=*a,*b
/// 08001480 T ct_mix ct=0
/// 08001500 T ct_zeroize ct
/// 20000100 00000010 D round_keys secret
/// 20000200 00000004 D SystemCoreClock public
/// 08101200 00000a60 T apdu_loop caller-frame=0x2d4
/// ```
///
/// `ct` is the command line's `--constant-time NAME`, `ct=p,*q,2` its `--constant-time
/// NAME:p,*q,2` (parameters by name or position, `*` for the memory a pointer points to, no
/// spaces in the list), `secret` its `--secret NAME`, `public` its `--public NAME`,
/// `caller-frame=N` its `--caller-frame NAME:N` (N in decimal or, with `0x`, in hex).  In the POSIX format (`nm -P`) the marks
/// follow the value and size, in the System V format (`nm -f sysv`) they are an eighth
/// `|`-separated field.  They come before the provenance column (`# ...`) of a table that
/// `--emit-symbols` wrote.  Any other word after the name is left alone, as before (`nm -l`
/// appends `file:line`), except a word `key=value` with an unknown lower-case key, which is
/// taken for a misspelt mark and refused.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Tag {
    /// `ct` / `ct=p,*q,...`: the function is constant time; these parameters are secret.
    ConstantTime(Vec<String>),
    /// `secret`: the contents of the object are secret.
    Secret,
    /// `public`: the object never holds a value that depends on the secrets.
    Public,
    /// `caller-frame=N`: the function runs in a frame its caller set up, and the `N` bytes
    /// at and above its entry stack pointer are its own for as long as it runs (see
    /// `verify::Options::caller_frames`).
    CallerFrame(u32),
}

/// A mark with the line that carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SymTag {
    pub name: String,
    /// Address as the line gives it (the Thumb bit cleared for a function).
    pub addr: u32,
    pub tag: Tag,
    /// Line of the table, from 1.
    pub line: usize,
}

impl Tag {
    /// The words of a line that follow the name (and, in the POSIX format, the value and
    /// size), up to the provenance column. The callback mark is separate
    /// because its line supplies a pointer and never creates a symbol.
    fn parse_words(words: &[&str], ln: usize) -> Result<(Vec<Tag>, bool), String> {
        let bad = |why: String| format!("symbol table line {ln}: {why}");
        let mut out = Vec::new();
        let mut callback = false;
        for w in words.iter().take_while(|w| !w.starts_with('#')) {
            if *w == "callback" {
                if callback {
                    return Err(bad("duplicate callback mark".into()));
                }
                callback = true;
            } else if *w == "ct" {
                out.push(Tag::ConstantTime(Vec::new()));
            } else if *w == "secret" {
                out.push(Tag::Secret);
            } else if *w == "public" {
                out.push(Tag::Public);
            } else if let Some(list) = w.strip_prefix("ct=") {
                let params: Vec<String> = list.split(',').map(str::to_string).collect();
                let ok = |p: &str| {
                    let p = p.strip_prefix('*').unwrap_or(p);
                    p.bytes().all(|c| c.is_ascii_digit())
                        || p.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                            && !p.as_bytes()[0].is_ascii_digit()
                };
                if let Some(p) = params.iter().find(|p| p.is_empty() || !ok(p)) {
                    return Err(bad(format!(
                        "`{w}`: `{p}` is not a parameter (a name or a position, `*` for what it points to; no spaces in the list)"
                    )));
                }
                out.push(Tag::ConstantTime(params));
            } else if let Some(n) = w.strip_prefix("caller-frame=") {
                out.push(Tag::CallerFrame(
                    frame_size(n).map_err(|why| bad(format!("`{w}`: {why}")))?,
                ));
            } else if let Some((k, _)) = w.split_once('=')
                && !k.is_empty()
                && k.bytes().all(|c| c.is_ascii_lowercase() || c == b'_' || c == b'-')
            {
                return Err(bad(format!(
                    "unknown mark `{w}` (the marks are ct, ct=PARAMS, secret, public, caller-frame=N and callback)"
                )));
            }
        }
        if callback && !out.is_empty() {
            return Err(bad("callback cannot be combined with another mark".into()));
        }
        Ok((out, callback))
    }

    /// The mark as it is written after a name.
    pub fn text(&self) -> String {
        match self {
            Tag::ConstantTime(p) if p.is_empty() => "ct".into(),
            Tag::ConstantTime(p) => format!("ct={}", p.join(",")),
            Tag::Secret => "secret".into(),
            Tag::Public => "public".into(),
            Tag::CallerFrame(n) => format!("caller-frame={n:#x}"),
        }
    }
}

/// The largest frame `caller-frame=N` / `--caller-frame NAME:N` may declare.  The model
/// keeps the stack a megabyte away from both ends of the address space (`verify`'s
/// `FRAME_SPAN`); a declared frame stays well inside that span.
pub const MAX_CALLER_FRAME: u32 = 1 << 16;

/// The size of a declared caller frame: decimal, or hex with `0x`; from 1 to
/// [`MAX_CALLER_FRAME`] bytes.
pub fn frame_size(text: &str) -> Result<u32, String> {
    let n = match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => text.parse::<u32>().ok(),
    };
    match n {
        Some(n) if (1..=MAX_CALLER_FRAME).contains(&n) => Ok(n),
        Some(_) => Err(format!("a caller frame is from 1 to {MAX_CALLER_FRAME:#x} bytes")),
        None => Err(format!("`{text}` is not a size (decimal, or hex with 0x)")),
    }
}

/// The caller frames the marks declare (`caller-frame=N`), by function name, in the form of
/// [`crate::verify::Options::caller_frames`].
pub fn caller_frames(tags: &[SymTag]) -> Vec<(String, u32)> {
    (tags.iter())
        .filter_map(|t| match t.tag {
            Tag::CallerFrame(n) => Some((t.name.clone(), n)),
            _ => None,
        })
        .collect()
}

/// Check the marks of the symbol tables against the image and keep them in it.  A mark names
/// a function (`ct`) or an object (`secret`) of the image: a name the image does not have, or
/// has as the other kind, is an error, and so is a linked image that has the name at another
/// address than the line gives (the table is then of another build).  The addresses of a
/// relocatable object are those cverif gave its sections, not the table's: there only the name
/// and kind count.
pub fn attach_tags(image: &mut Image, tags: &[SymTag]) -> Result<(), String> {
    for t in tags {
        let kind = match t.tag {
            Tag::ConstantTime(_) | Tag::CallerFrame(_) => SymKind::Func,
            Tag::Secret | Tag::Public => SymKind::Object,
        };
        let what = if kind == SymKind::Func { "function" } else { "object" };
        let bad = |why: String| format!("symbol table line {}: `{} {}`: {why}", t.line, t.name, t.tag.text());
        let named: Vec<&Symbol> = (image.symbols.iter())
            .filter(|s| s.name == t.name && s.kind == kind)
            .collect();
        if named.is_empty() {
            return Err(bad(format!("the image has no {what} {}", t.name)));
        }
        if !image.relocatable && !named.iter().any(|s| s.addr == t.addr) {
            return Err(bad(format!(
                "the image has {} at {:#x}, the line says {:#x}",
                t.name, named[0].addr, t.addr
            )));
        }
        image.tags.push(t.clone());
    }
    Ok(())
}

/// What the marks of an image say, in the form of the command line's `--constant-time` and
/// `--secret` (and with the same meaning: marks of one function add up, whether they come from
/// the source, the command line or several lines of tables).
pub fn tag_options(tags: &[SymTag]) -> crate::ct::Options {
    let mut o = crate::ct::Options::default();
    for t in tags {
        match &t.tag {
            Tag::ConstantTime(p) => o.funcs.push((t.name.clone(), p.clone())),
            Tag::Secret => {
                if !o.secrets.contains(&t.name) {
                    o.secrets.push(t.name.clone())
                }
            }
            Tag::Public => {
                if !o.public.contains(&t.name) {
                    o.public.push(t.name.clone())
                }
            }
            // (Not a constant-time mark: see `caller_frames`.)
            Tag::CallerFrame(_) => {}
        }
    }
    o
}

fn hex(s: &str) -> Option<u32> {
    hex64(s).map(|v| v as u32)
}

fn hex64(s: &str) -> Option<u64> {
    let s = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    if s.is_empty() || s.len() > 16 {
        return None;
    }
    u64::from_str_radix(s, 16).ok()
}

fn nm_kind(c: char) -> Option<SymKind> {
    Some(match c.to_ascii_lowercase() {
        't' | 'w' | 'i' => SymKind::Func,
        'd' | 'b' | 'r' | 'c' | 'g' | 's' | 'v' => SymKind::Object,
        'u' => return None,
        _ => SymKind::Other,
    })
}

/// A symbol table as text: `nm` output (BSD, POSIX `-P` or System V `-f sysv` format, with or
/// without sizes, with or without `-A`/`-l` decorations) or a GNU ld link map.
pub fn parse_symbols(text: &str) -> Result<SymInfo, String> {
    if text.contains("Linker script and memory map") || text.contains("Memory Configuration") {
        return Ok(parse_map(text));
    }
    let mut info = SymInfo::default();
    let mut sysv_prefix = String::new();
    for (ln, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(file) = line.strip_prefix("Symbols from ").filter(|s| s.ends_with(':')) {
            // GNU nm heads archive members as lib.a[unit.o]: but
            // prefixes the actual rows with lib.a:unit.o:.
            sysv_prefix = match file.strip_suffix("]:").and_then(|s| s.rsplit_once('[')) {
                Some((archive, member)) => format!("{archive}:{member}:"),
                None => file.to_string(),
            };
            continue;
        }
        let bad = || format!("symbol table line {}: expected 'address [size] type name'", ln + 1);
        let (name, class, addr, size);
        let marks: Vec<&str>;
        if line.contains('|') {
            // System V: Name |Value |Class |Type |Size |Line |Section
            let f: Vec<&str> = line.split('|').map(str::trim).collect();
            if f.len() < 5 || f[0] == "Name" {
                continue;
            }
            marks = f
                .get(7..)
                .unwrap_or(&[])
                .iter()
                .flat_map(|x| x.split_whitespace())
                .collect();
            let Some(a) = hex64(f[1]) else {
                if Tag::parse_words(&marks, ln + 1)?.1 {
                    return Err(format!("symbol table line {}: callback needs an address", ln + 1));
                }
                continue;
            };
            // System V nm -A prefixes the name with the file in the
            // heading. Colons within the exported name belong to it.
            name = f[0].strip_prefix(&sysv_prefix).unwrap_or(f[0]);
            (class, addr) = (f[2].chars().next().unwrap_or('?'), a);
            size = (!f[4].is_empty()).then(|| hex(f[4]).unwrap_or(0));
        } else {
            // `nm -A` puts the file before the address in BSD format and before the
            // name in POSIX format, followed by a space. Do not strip
            // part of a Rust path such as sample::add (even a hex suffix).
            let first_end = line.find(char::is_whitespace).unwrap_or(line.len());
            let token = &line[..first_end];
            let line = match token.rsplit_once(':') {
                Some((file, first)) if first.is_empty() || (!file.ends_with(':') && hex64(first).is_some()) => {
                    line[first_end - first.len()..].trim_start()
                }
                _ => line,
            };
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 2
                || line.ends_with(':')
                || line.starts_with("Symbols from")
                || (f[0] == "Name" && f[1] == "Value")
            {
                continue; // headings of multi-file listings
            }
            let one = |s: &str| s.len() == 1 && s.chars().all(|c| c.is_ascii_alphabetic() || c == '?' || c == '-');
            // POSIX prints unpadded values. A short hex-looking name such as `a` can
            // otherwise look like the address of a BSD entry.
            let posix_addr = f.get(2).and_then(|s| hex64(s)).filter(|_| one(f[1]));
            if let Some(a) = hex64(f[0])
                && f.len() >= 3
                && (one(f[1]) || (hex(f[1]).is_some() && f.len() >= 4 && one(f[2])))
                && (posix_addr.is_none() || f[0].len() >= 8)
            {
                // BSD: address [size] type name
                // An unpadded hex size can itself be a class letter:
                // "08001000 c R counts". Require both a class and a name
                // after it. A tag, provenance or nm -l location can also
                // follow an unsized one-letter symbol.
                let sized = !one(f[1])
                    || (hex(f[1]).is_some()
                        && one(f[2])
                        && f.get(3).is_some_and(|w| {
                            !w.starts_with('#')
                                && !w.contains([':', '='])
                                && !matches!(*w, "ct" | "secret" | "public" | "callback")
                        }));
                addr = a;
                size = sized.then(|| hex(f[1]).unwrap());
                class = f[1 + sized as usize].chars().next().unwrap();
                name = f[2 + sized as usize];
                marks = f[3 + sized as usize..].to_vec();
            } else if let Some(a) = posix_addr {
                // POSIX: name type value [size]
                // A hex suffix mistaken for a BSD address is part of
                // the name here. A POSIX file prefix ends in a colon.
                name = if token.ends_with(':') { f[0] } else { token };
                (class, addr) = (f[1].chars().next().unwrap(), a);
                size = f.get(3).and_then(|v| hex(v));
                marks = f[3 + size.is_some() as usize..].to_vec();
            } else if one(f[0]) || one(f[1]) {
                // An undefined symbol: "U name" (BSD) or "name U" (POSIX).
                let (tags, callback) = Tag::parse_words(&f[2..], ln + 1)?;
                if callback || !tags.is_empty() {
                    return Err(format!("symbol table line {}: a mark on an undefined symbol", ln + 1));
                }
                continue;
            } else {
                return Err(bad());
            }
        }
        let (tags, callback) = Tag::parse_words(&marks, ln + 1)?;
        if name.is_empty() || name.starts_with('$') {
            if callback || !tags.is_empty() {
                return Err(format!("symbol table line {}: a mark on a mapping symbol", ln + 1));
            }
            continue;
        }
        if callback {
            if class != 'A' || size.is_some() || addr > u64::from(u32::MAX) || addr & 1 == 0 {
                return Err(format!(
                    "symbol table line {}: callback needs an unsized A symbol with an odd 32-bit Thumb pointer",
                    ln + 1
                ));
            }
            info.callbacks.push((name.to_string(), addr as u32));
            continue;
        }
        let size = size.unwrap_or(0);
        let kind = match nm_kind(class) {
            Some(_) if class.eq_ignore_ascii_case(&'a') => SymKind::Other,
            Some(k) => k,
            None if tags.is_empty() => continue,
            None => return Err(format!("symbol table line {}: a mark on an undefined symbol", ln + 1)),
        };
        let addr = addr as u32 & !((kind == SymKind::Func) as u32);
        for tag in tags {
            let fits = match tag {
                Tag::ConstantTime(_) | Tag::CallerFrame(_) => kind == SymKind::Func,
                Tag::Secret | Tag::Public => kind == SymKind::Object,
            };
            if !fits {
                return Err(format!(
                    "symbol table line {}: `{}` marks a {}, and {name} (type {class}) is not one",
                    ln + 1,
                    tag.text(),
                    if matches!(tag, Tag::Secret | Tag::Public) {
                        "data object"
                    } else {
                        "function"
                    },
                ));
            }
            info.tags.push(SymTag {
                name: name.to_string(),
                addr,
                tag,
                line: ln + 1,
            });
        }
        if kind == SymKind::Object && matches!(class.to_ascii_lowercase(), 'd' | 'b' | 'c' | 'g' | 's') {
            info.writable_objects.push(addr);
        }
        info.symbols.push(Symbol {
            name: name.to_string(),
            addr,
            size,
            kind,
            global: class.is_ascii_uppercase(),
            file: None,
        });
    }
    Ok(info)
}

fn class_of(input: &str) -> Class {
    let is = |p: &str| input == p || input.starts_with(&format!("{p}."));
    if is(".text")
        || is(".init")
        || is(".fini")
        || input.starts_with(".glue")
        || input.ends_with("_veneer")
        || is(".iplt")
    {
        Class::Code
    } else if is(".bss") || input == "COMMON" || is(".noinit") || is(".sbss") {
        Class::Bss
    } else if is(".data") || is(".sdata") || is(".ramfunc") || is(".fastcode") {
        Class::Data
    } else {
        Class::Rodata
    }
}

/// The name a compiler gives the section of one function or object (`-ffunction-sections`,
/// `-fdata-sections`): `.text.name`, `.rodata.name`, `.data.name`, `.bss.name`.
fn section_symbol(input: &str) -> Option<&str> {
    for p in [".text.", ".rodata.", ".data.rel.ro.", ".data.", ".bss."] {
        if let Some(rest) = input.strip_prefix(p) {
            let rest = ["unlikely.", "startup.", "exit.", "hot.", "cold."]
                .iter()
                .find_map(|q| rest.strip_prefix(q))
                .unwrap_or(rest);
            // String and constant pools are not objects of the program.
            let pool = rest.starts_with("str") || rest.starts_with("cst") || rest.contains(".str");
            return (!rest.is_empty() && !pool).then_some(rest);
        }
    }
    None
}

/// A GNU ld link map (`-Map`): memory regions, output sections with their load addresses,
/// the contribution of every object file, and the global symbols.  With `-ffunction-sections`
/// and `-fdata-sections` the input section names also reveal static functions and objects.
pub fn parse_map(text: &str) -> SymInfo {
    let mut info = SymInfo::default();
    let mut lines = text.lines().peekable();
    // Memory configuration.
    for line in lines.by_ref() {
        if line.starts_with("Linker script and memory map") {
            break;
        }
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() >= 3
            && f[1].starts_with("0x")
            && f[2].starts_with("0x")
            && f[0] != "*default*"
            && let (Some(o), Some(l)) = (hex(f[1]), hex(f[2]))
        {
            info.memory
                .push((f[0].to_string(), o, l, f.get(3).unwrap_or(&"").to_string()));
        }
    }
    let mut section = String::new();
    // The contribution the following symbol lines belong to: (index, input section name).
    let mut current: Option<(usize, String)> = None;
    let mut pending: Option<(bool, String)> = None; // a name on a line of its own: (is output section, name)
    for line in lines {
        if line.starts_with("OUTPUT(") || line.starts_with("Cross Reference Table") {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let f: Vec<&str> = line.split_whitespace().collect();
        // Split "name addr size rest" / "addr size rest" / "addr symbol".
        let (name, rest): (Option<&str>, &[&str]) = if f[0].starts_with("0x") {
            (None, &f[..])
        } else {
            (Some(f[0]), &f[1..])
        };
        let addr = rest.first().filter(|a| a.starts_with("0x")).and_then(|a| hex(a));
        let size = rest.get(1).filter(|a| a.starts_with("0x")).and_then(|a| hex(a));
        let (is_out, name) = match (name, pending.take()) {
            (Some(n), _) => (indent == 0, n.to_string()),
            (None, Some(p)) => p,
            (None, None) => (false, String::new()),
        };
        if (name.starts_with('*') && name != "*fill*")
            || name.contains('(')
            || name.starts_with("LOAD")
            || name.starts_with("START")
            || name.starts_with("END")
        {
            continue;
        }
        match (addr, size) {
            (None, _) => {
                if !name.is_empty() && f.len() == 1 {
                    pending = Some((indent == 0, name));
                }
            }
            (Some(a), Some(sz)) if !name.is_empty() => {
                if is_out {
                    let load = rest
                        .windows(3)
                        .find(|w| w[0] == "load" && w[1] == "address")
                        .and_then(|w| hex(w[2]));
                    section = name.clone();
                    info.sections.push((name, a, sz, load));
                    current = None;
                } else {
                    let object = rest[2..].join(" ");
                    let fill = name == "*fill*";
                    if sz > 0 {
                        info.contributions.push(Contribution {
                            addr: a,
                            size: sz,
                            class: if fill {
                                info.contributions.last().map_or(Class::Rodata, |c| c.class)
                            } else {
                                class_of(&name)
                            },
                            object: if fill { String::new() } else { object },
                            section: section.clone(),
                            input: name.clone(),
                        });
                        current = (!fill).then(|| (info.contributions.len() - 1, name));
                    } else {
                        current = None;
                    }
                }
            }
            (Some(a), _) => {
                // "address symbol" or "address symbol = expression".
                let Some(sym) = rest.get(1) else { continue };
                if sym.starts_with('.') && rest.get(2) == Some(&"=") || *sym == "." || sym.contains('(') {
                    continue;
                }
                let assigned = rest.get(2) == Some(&"=") || name == "PROVIDE";
                let (kind, file) = match &current {
                    Some((i, _)) if !assigned => {
                        let c = &info.contributions[*i];
                        (
                            if c.class == Class::Code {
                                SymKind::Func
                            } else {
                                SymKind::Object
                            },
                            Some(c.object.clone()),
                        )
                    }
                    _ => (SymKind::Other, None),
                };
                info.symbols.push(Symbol {
                    name: sym.trim_start_matches("PROVIDE(").to_string(),
                    addr: a & !((kind == SymKind::Func) as u32),
                    size: 0,
                    kind,
                    global: true,
                    file,
                });
            }
        }
    }
    // Sizes of the listed symbols: up to the next symbol of the same contribution, or its end.
    // Contributions without any listed symbol hold static functions and objects; their names
    // come from the section name when there is one section per function or object.
    let mut extra = Vec::new();
    for c in info.contributions.iter().filter(|c| !c.object.is_empty()) {
        let start = c.addr;
        let Some(end) = start.checked_add(c.size) else { continue };
        let mut inside: Vec<usize> = (0..info.symbols.len())
            .filter(|&i| {
                let s = &info.symbols[i];
                s.kind != SymKind::Other && s.addr >= start && s.addr < end && s.file.as_deref() == Some(&c.object)
            })
            .collect();
        inside.sort_by_key(|&i| info.symbols[i].addr);
        for (k, &i) in inside.iter().enumerate() {
            let a = info.symbols[i].addr;
            let next = inside[k + 1..]
                .iter()
                .map(|&j| info.symbols[j].addr)
                .find(|&n| n > a)
                .unwrap_or(end);
            info.symbols[i].size = next - a;
        }
        if inside.is_empty()
            && let Some(name) = section_symbol(&c.input)
        {
            extra.push(Symbol {
                name: name.to_string(),
                addr: c.addr,
                size: c.size,
                kind: if c.class == Class::Code {
                    SymKind::Func
                } else {
                    SymKind::Object
                },
                global: false,
                file: Some(c.object.clone()),
            });
        }
    }
    info.symbols.extend(extra);
    info
}

fn span_in(regions: &[(u32, Vec<u8>)], addr: u32, len: u32) -> Option<&[u8]> {
    regions.iter().find_map(|(base, d)| {
        let o = addr.checked_sub(*base)? as usize;
        d.get(o..o.checked_add(len as usize)?)
    })
}

/// Pairs of linker-script symbols that conventionally delimit initialised data: its load
/// address in flash, and its start and end in RAM.
const DATA_SYMBOLS: &[(&str, &str, &str)] = &[
    ("_sidata", "_sdata", "_edata"),
    ("__data_load_start", "__data_start", "__data_end"),
    ("__data_load__", "__data_start__", "__data_end__"),
    ("__etext", "__data_start__", "__data_end__"),
    ("_etext", "_data", "_edata"),
    ("_etext", "_sdata", "_edata"),
    ("__data_lma", "__data_start", "__data_end"),
    ("_data_loadaddr", "_data", "_edata"),
];
const BSS_SYMBOLS: &[(&str, &str)] = &[
    ("_sbss", "_ebss"),
    ("__bss_start__", "__bss_end__"),
    ("__bss_start", "__bss_end"),
    ("_bss", "_ebss"),
    ("__bss_start", "_end"),
];

/// Build an image from memory contents and the layout information of a symbol table / map.
pub fn build_image(mut regions: Vec<(u32, Vec<u8>)>, info: &SymInfo) -> Result<Image, String> {
    regions.retain(|(_, data)| !data.is_empty());
    regions.sort_by_key(|r| r.0);
    let mut end = 0;
    for (base, data) in &regions {
        if *base < end {
            return Err(format!("memory images overlap at {base:#x}"));
        }
        end = u32::try_from(data.len())
            .ok()
            .and_then(|len| base.checked_add(len))
            .ok_or_else(|| format!("memory image at {base:#x} has no representable 32-bit end address"))?;
    }
    for s in &info.symbols {
        if s.kind != SymKind::Other && s.addr.checked_add(s.size).is_none() {
            return Err(format!("symbol {} has no representable 32-bit end address", s.name));
        }
    }
    let mut img = Image::default();
    // Check all tables together, regardless of --symbols order. No
    // ordinary symbol may also bind the name of an address-only callback.
    for (name, addr) in &info.callbacks {
        if img
            .callback_addresses
            .insert(name.clone(), *addr)
            .is_some_and(|old| old != *addr)
        {
            return Err(format!("conflicting callback addresses for '{name}'"));
        }
    }
    if !img.callback_addresses.is_empty()
        && let Some(s) = info
            .symbols
            .iter()
            .find(|s| img.callback_addresses.contains_key(&s.name))
    {
        return Err(format!(
            "callback '{}' conflicts with a symbol of the same name",
            s.name
        ));
    }
    let sym = |name: &str| info.symbols.iter().find(|s| s.name == name).map(|s| s.addr);
    // Ranges of the input files that are accounted for by a segment.
    let mut used: Vec<(u32, u32)> = Vec::new();
    if !info.contributions.is_empty() {
        // A link map: one segment per run of contributions of the same kind in an output section.
        let load_of = |section: &str, addr: u32| -> Result<Option<u32>, String> {
            let load = info
                .sections
                .iter()
                .find(|s| s.0 == section && addr >= s.1 && addr - s.1 <= s.2)
                .and_then(|s| Some((s.3?, addr - s.1)));
            load.map(|(base, offset)| {
                base.checked_add(offset)
                    .ok_or_else(|| format!("section {section} has no representable 32-bit load address"))
            })
            .transpose()
        };
        let mut cs: Vec<&Contribution> = info.contributions.iter().collect();
        cs.sort_by_key(|c| c.addr);
        let mut run: Option<(String, u32, u32, Class)> = None; // (section, start, end, class)
        let mut runs = Vec::new();
        for c in cs {
            let end = c.addr.checked_add(c.size).ok_or_else(|| {
                format!(
                    "link map contribution {} has no representable 32-bit end address",
                    c.input
                )
            })?;
            match &mut run {
                Some(r) if r.0 == c.section && r.2 == c.addr && r.3 == c.class => r.2 = end,
                _ => {
                    runs.extend(run.take());
                    run = Some((c.section.clone(), c.addr, end, c.class));
                }
            }
            if !c.object.is_empty() {
                img.owners.push((c.addr, c.object.clone()));
            }
        }
        runs.extend(run);
        for (name, start, end, class) in runs {
            let len = end - start;
            // Zero-initialised memory has no image in the files, whatever load address the map
            // prints for it: bytes found there are something else and stay unexplained.
            let load = if class == Class::Bss {
                None
            } else {
                load_of(&name, start)?
            };
            let from = load.unwrap_or(start);
            let writable = matches!(class, Class::Data | Class::Bss);
            let data = match span_in(&regions, from, len).filter(|_| class != Class::Bss) {
                Some(d) => {
                    used.push((from, from + len));
                    d.to_vec()
                }
                None if class == Class::Bss => vec![0; len as usize],
                None => continue, // not part of the files given
            };
            img.segments.push(Segment {
                name,
                addr: start,
                data,
                writable,
                exec: class == Class::Code,
                load_addr: load.filter(|&l| l != start),
            });
        }
    } else {
        // Only symbols: initialised data is located through the linker-script symbols that
        // startup code uses to copy it, the rest is split by the kind of the symbols.
        for &(lma, start, end) in DATA_SYMBOLS {
            if let (Some(l), Some(s), Some(e)) = (sym(lma), sym(start), sym(end))
                && e > s
                && l != s
                && span_in(&regions, s, 1).is_none()
                && let Some(d) = span_in(&regions, l, e - s)
            {
                used.push((l, l + (e - s)));
                img.segments.push(Segment {
                    name: ".data".into(),
                    addr: s,
                    data: d.to_vec(),
                    writable: true,
                    exec: false,
                    load_addr: Some(l),
                });
                break;
            }
        }
        for &(start, end) in BSS_SYMBOLS {
            if let (Some(s), Some(e)) = (sym(start), sym(end))
                && e > s
                && e - s <= 1 << 24
                && span_in(&regions, s, 1).is_none()
                && img
                    .segments
                    .iter()
                    .all(|g| s >= g.addr + g.data.len() as u32 || e <= g.addr)
            {
                img.segments.push(Segment {
                    name: ".bss".into(),
                    addr: s,
                    data: vec![0; (e - s) as usize],
                    writable: true,
                    exec: false,
                    load_addr: None,
                });
                break;
            }
        }
    }
    // What the symbols and the map do not describe: cut the remaining bytes at symbol
    // boundaries.  Bytes of a function are code; bytes of an object are data; bytes before the
    // first symbol, and bytes nothing describes inside a map, count as unexplained code.
    used.sort();
    for (base, data) in &regions {
        let end = base + data.len() as u32;
        let mut cuts: Vec<(u32, Option<bool>, u32)> = info
            .symbols
            .iter()
            .filter(|s| s.kind != SymKind::Other && s.addr >= *base && s.addr < end)
            .map(|s| (s.addr, Some(s.kind == SymKind::Func), s.size))
            .collect();
        cuts.sort();
        let mut pieces: Vec<(u32, u32, bool)> = Vec::new(); // (start, end, exec)
        let push = |pieces: &mut Vec<(u32, u32, bool)>, a: u32, b: u32, exec: bool| {
            if a >= b {
                return;
            }
            match pieces.last_mut() {
                Some(p) if p.1 == a && p.2 == exec => p.1 = b,
                _ => pieces.push((a, b, exec)),
            }
        };
        let mut at = *base;
        for (i, &(a, is_func, size)) in cuts.iter().enumerate() {
            let a = a.max(at);
            // Before the first symbol: nothing says what it is.
            let unexplained = i == 0 || pieces.last().is_some_and(|p| p.2);
            push(&mut pieces, at, a, unexplained);
            let next = cuts.get(i + 1).map_or(end, |c| c.0).max(a);
            let body_end = if size > 0 { a + size.min(next - a) } else { next };
            let exec = is_func == Some(true);
            push(&mut pieces, a, body_end, exec);
            // After a symbol of known size: a short gap is padding or a literal pool of the
            // same kind, a long one is anonymous read-only data (string literals, tables).
            push(&mut pieces, body_end, next, exec && next - body_end <= 16);
            at = next;
        }
        if cuts.is_empty() {
            push(&mut pieces, at, end, true);
        }
        for (a, b, exec) in pieces {
            // Remove what a segment already covers.
            let mut start = a;
            let mut parts = Vec::new();
            for &(u0, u1) in used.iter().filter(|u| u.1 > a && u.0 < b) {
                if u0 > start {
                    parts.push((start, u0));
                }
                start = start.max(u1);
            }
            if start < b {
                parts.push((start, b));
            }
            for (a, b) in parts {
                let d = &data[(a - base) as usize..(b - base) as usize];
                // Erased or zero fill between sections of a flash dump describes nothing.
                if !info.contributions.is_empty() && d.iter().all(|&x| x == 0xff || x == 0) {
                    continue;
                }
                if img
                    .segments
                    .iter()
                    .any(|g| a < g.addr + g.data.len() as u32 && g.addr < b)
                {
                    continue;
                }
                img.segments.push(Segment {
                    name: if info.contributions.is_empty() {
                        "raw".into()
                    } else {
                        "unmapped".into()
                    },
                    addr: a,
                    data: d.to_vec(),
                    writable: false,
                    exec: exec || !info.contributions.is_empty(),
                    load_addr: None,
                });
            }
        }
    }
    img.segments.sort_by_key(|s| s.addr);
    img.symbols = info.symbols.clone();
    img.changing = info.writable_objects.clone();
    img.changing.sort_unstable();
    img.changing.dedup();
    img.soft_bounds = info.contributions.is_empty();
    img.finish();
    Ok(img)
}

/// Load the binary side from the files given on the command line.
///
/// `binary` is an ELF file, an Intel HEX or S-record file, or a raw binary placed at `base`.
/// `extra` are further memory images (`--load file@addr`; the address is ignored for formats
/// that carry their own).  `symtabs` are symbol tables and/or link maps; an ELF file needs
/// none, but a map adds the object file each byte comes from.
pub fn load(
    binary: &[u8],
    base: u32,
    extra: &[(Vec<u8>, u32)],
    symtabs: &[String],
    static_base: Option<u32>,
) -> Result<Image, String> {
    let mut info = SymInfo::default();
    for t in symtabs {
        info.merge(parse_symbols(t)?);
    }
    let mut image = if sniff(binary) == Format::Elf {
        if !info.callbacks.is_empty() {
            return Err("callback addresses cannot be supplied for an ELF file".into());
        }
        if !extra.is_empty() {
            return Err("--load cannot be combined with an ELF file".into());
        }
        let mut image = Image::from_elf(binary)?;
        if !info.contributions.is_empty() {
            image.owners = info
                .contributions
                .iter()
                .filter(|c| !c.object.is_empty())
                .map(|c| (c.addr, c.object.clone()))
                .collect();
            image.owners.sort();
        }
        image
    } else {
        if symtabs.is_empty() {
            return Err("not an ELF file: a raw binary, HEX or S-record image needs --symbols".into());
        }
        let mut regions = regions_of(binary, base)?;
        for (bytes, addr) in extra {
            regions.extend(regions_of(bytes, *addr)?);
        }
        build_image(regions, &info)?
    };
    attach_tags(&mut image, &info.tags)?;
    if static_base.is_some() {
        image.static_base = static_base;
    }
    if image.rwpi && image.static_base.is_none() && !image.segments.is_empty() && image.needs_static_base {
        return Err(
            "this image was built with read-write position independence (-frwpi): its data is addressed \
             relative to r9, whose value is not recorded in the file; give it with --static-base <hex> \
             (or link with --emit-relocs so that it can be inferred)"
                .into(),
        );
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nm_formats() {
        let bsd =
            "08000018 T app_step\n08000068 0000003c T main\n         U ext\n20000000 d counter\n080003cc A _sidata\n";
        let i = parse_symbols(bsd).unwrap();
        assert_eq!(i.symbols.len(), 4);
        assert_eq!(
            (i.symbols[1].name.as_str(), i.symbols[1].addr, i.symbols[1].size),
            ("main", 0x0800_0068, 0x3c)
        );
        assert_eq!(i.symbols[3].kind, SymKind::Other);
        let posix = "app_step T 08000019 00000050\nmain T 08000068 3c\next U\ncounter d 20000000\n";
        let i = parse_symbols(posix).unwrap();
        assert_eq!(i.symbols.len(), 3);
        assert_eq!((i.symbols[0].addr, i.symbols[0].size), (0x0800_0018, 0x50));
        let sysv = "\n\nSymbols from fw.elf:\n\nName                  Value   Class        Type         Size     Line  Section\n\napp_step            |08000019|   T  |              FUNC|00000050|     |.text\next                 |        |   U  |            NOTYPE|        |     |*UND*\ncounter             |20000000|   d  |            OBJECT|00000004|     |.data\n";
        let i = parse_symbols(sysv).unwrap();
        assert_eq!(i.symbols.len(), 2);
        assert_eq!(
            (i.symbols[0].addr, i.symbols[0].size, i.symbols[0].kind),
            (0x0800_0018, 0x50, SymKind::Func)
        );
        assert!(parse_symbols("what is this\n").is_err());
    }

    #[test]
    fn nm_one_letter_symbols_and_file_prefixes() {
        let compact = parse_symbols("08001000 c R counts\n20000000 B x public\n20000004 d y src/a.c:3\n").unwrap();
        assert_eq!(compact.symbols[0].name, "counts");
        assert_eq!(compact.symbols[0].size, 12);
        assert_eq!(compact.symbols[1].name, "x");
        assert_eq!(compact.symbols[2].name, "y");
        assert_eq!(compact.tags[0].name, "x");
        for table in [
            "a B 20000000 4\nx U\nf T 8000000 e\n",
            "fw.elf: a B 20000000 4\nfw.elf: x U\nfw.elf: f T 8000000 e\n",
            "fw.elf:20000000 00000004 B a\nfw.elf:         U x\nfw.elf:08000000 0000000e T f\tsrc/f.c:1\n",
        ] {
            let info = parse_symbols(table).unwrap();
            let symbols: Vec<_> = info
                .symbols
                .iter()
                .map(|s| (s.name.as_str(), s.kind, s.addr, s.size))
                .collect();
            assert_eq!(
                symbols,
                [
                    ("a", SymKind::Object, 0x2000_0000, 4),
                    ("f", SymKind::Func, 0x0800_0000, 14),
                ],
                "{table}"
            );
        }
    }

    #[test]
    fn nm_preserves_colons_in_exported_names() {
        for table in [
            "00010000 4 T sample::add\n00010004 T one:two\n",
            "fw.o:00010000 4 T sample::add\nfw.o:00010004 T one:two\n",
            "sample::add T 10000 4\none:two T 10004 4\n",
            "fw.o: sample::add T 10000 4\nfw.o: one:two T 10004 4\n",
            "Symbols from fw.o:\nfw.o:sample::add |10000| T |FUNC|4||.text\nfw.o:one:two |10004| T |FUNC|4||.text\n",
            "Symbols from lib.a[fw.o]:\nlib.a:fw.o:sample::add |10000| T |FUNC|4||.text\nlib.a:fw.o:one:two |10004| T |FUNC|4||.text\n",
        ] {
            let info = parse_symbols(table).unwrap();
            let names: Vec<_> = info.symbols.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, ["sample::add", "one:two"], "{table}");
        }
        assert_eq!(parse_symbols("one:add T 10000 4").unwrap().symbols[0].name, "one:add");
    }

    #[test]
    fn raw_region_bounds() {
        let high = u32::MAX - 3;
        let info = SymInfo::default();
        let image = build_image(vec![(high, vec![1; 3]), (0, vec![2; 2]), (1, vec![])], &info).unwrap();
        assert_eq!(image.read(high, 3), Some(&[1; 3][..]));
        assert_eq!(image.read(0, 2), Some(&[2; 2][..]));
        assert!(build_image(vec![(high, vec![1; 4])], &info).is_err());
        assert!(build_image(vec![(2, vec![1; 1]), (0, vec![2; 3])], &info).is_err());
    }

    #[test]
    fn hex_and_srec() {
        let ihex = ":020000040800F2\n:0400000001020304F2\n:040004000A0B0C0DCA\n:00000001FF\n";
        assert_eq!(sniff(ihex.as_bytes()), Format::IntelHex);
        assert_eq!(
            parse_ihex(ihex).unwrap(),
            vec![(0x0800_0000, vec![1, 2, 3, 4, 10, 11, 12, 13])]
        );
        assert!(parse_ihex(":0400000001020304F3\n").is_err());
        let srec = "S00600004844521B\nS3090800000001020304E4\nS70508000001F1\n";
        assert_eq!(sniff(srec.as_bytes()), Format::Srec);
        assert_eq!(parse_srec(srec).unwrap(), vec![(0x0800_0000, vec![1, 2, 3, 4])]);
        assert_eq!(sniff(&[0x00, 0x20, 0x00, 0x20, 0x21, 0x01]), Format::Raw);
    }

    fn tags(text: &str) -> Vec<(String, u32, Tag)> {
        let i = parse_symbols(text).unwrap();
        i.tags.into_iter().map(|t| (t.name, t.addr, t.tag)).collect()
    }

    fn ct(p: &[&str]) -> Tag {
        Tag::ConstantTime(p.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn marks_in_every_nm_format() {
        let want = vec![
            ("aes_encrypt".to_string(), 0x0800_1234, ct(&["*key", "*state"])),
            ("ct_zero".to_string(), 0x0800_1300, ct(&[])),
            ("mix".to_string(), 0x0800_1400, ct(&["0", "k"])),
            ("round_keys".to_string(), 0x2000_0100, Tag::Secret),
        ];
        // BSD, without and with sizes, `nm -l` decorations, the provenance column.
        let bsd = "08001235 T aes_encrypt ct=*key,*state\n\
                   08001301 00000010 t ct_zero ct\t/src/a.c:12\n\
                   08001401 00000020 T mix /src/a.c:40 ct=0,k  # given: symbol mix given by the user\n\
                   08001501 T plain /src/a.c:50  # discovered, proved: secret ct=x\n\
                   20000100 00000010 D round_keys secret\n\
                   20000200 B counter\n";
        assert_eq!(tags(bsd), want);
        let i = parse_symbols(bsd).unwrap();
        assert_eq!(i.symbols.len(), 6);
        assert_eq!(
            (i.symbols[0].addr, i.symbols[0].name.as_str()),
            (0x0800_1234, "aes_encrypt")
        );
        assert_eq!(i.tags[0].line, 1);
        // POSIX: name type value [size] marks.
        let posix = "aes_encrypt T 08001235 ct=*key,*state\nct_zero t 08001301 10 ct\n\
                     mix T 08001401 00000020 ct=0,k\nround_keys D 20000100 10 secret\next U\n";
        assert_eq!(tags(posix), want);
        // System V: an eighth field.
        let sysv = "Name                  Value   Class        Type         Size     Line  Section\n\
                    aes_encrypt |08001235|   T  |  FUNC|00000050|     |.text| ct=*key,*state\n\
                    ct_zero     |08001301|   t  |  FUNC|00000010|     |.text|ct\n\
                    mix         |08001401|   T  |  FUNC|00000020|a.c:4|.text|ct=0,k\n\
                    round_keys  |20000100|   D  |OBJECT|00000010|     |.data|secret\n";
        assert_eq!(tags(sysv), want);
        // Without marks nothing changes, and a link map carries none.
        assert!(parse_symbols("08000018 T app_step\n").unwrap().tags.is_empty());
        let map = "Memory Configuration\n\nLinker script and memory map\n\n.text           0x08000000      0x100\n \
                   .text.f        0x08000000       0x10 a.o\n                0x08000000                f\n";
        let m = parse_symbols(map).unwrap();
        assert!(m.tags.is_empty() && m.symbols.iter().any(|s| s.name == "f"));
    }

    #[test]
    fn wrong_marks_are_refused() {
        for (text, why) in [
            ("08001235 T f ct=*key, *state\n", "no spaces"),
            ("08001235 T f ct=\n", "not a parameter"),
            ("08001235 T f ct=a-b\n", "not a parameter"),
            ("08001235 T f cr=*key\n", "unknown mark"),
            ("08001235 T f secret\n", "data object"),
            ("08001235 T f public\n", "data object"),
            ("20000100 D k ct\n", "function"),
            ("080003cc A _sidata secret\n", "data object"),
            ("         U ext ct\n", "undefined"),
            ("ext U ct\n", "undefined"),
        ] {
            let e = parse_symbols(text)
                .err()
                .unwrap_or_else(|| panic!("{text:?} was accepted"));
            assert!(e.contains(why) && e.contains("line 1"), "{text:?}: {e}");
        }
        // Words that are not marks are other decorations, as before.
        assert!(
            parse_symbols("08001235 T f /a=b/c.c:3 CT Secret\n")
                .unwrap()
                .tags
                .is_empty()
        );
    }

    #[test]
    fn marks_name_symbols_of_the_image() {
        let image = |relocatable: bool| {
            let mut img = Image {
                relocatable,
                ..Default::default()
            };
            for (name, addr, kind) in [("f", 0x100, SymKind::Func), ("k", 0x2000_0000, SymKind::Object)] {
                img.symbols.push(Symbol {
                    name: name.into(),
                    addr,
                    size: 4,
                    kind,
                    global: true,
                    file: None,
                });
            }
            img
        };
        let info = |t: &str| parse_symbols(t).unwrap().tags;
        let mut img = image(false);
        attach_tags(
            &mut img,
            &info("00000101 T f ct=*p\n20000000 D k secret\n00000101 T f ct=q\n20000000 D k public\n"),
        )
        .unwrap();
        let o = tag_options(&img.tags);
        assert_eq!(
            o.funcs,
            vec![
                ("f".to_string(), vec!["*p".to_string()]),
                ("f".to_string(), vec!["q".to_string()])
            ]
        );
        assert_eq!(o.secrets, vec!["k".to_string()]);
        assert_eq!(o.public, vec!["k".to_string()]);
        assert_eq!(Tag::Public.text(), "public");
        for (t, why) in [
            ("00000101 T g ct\n", "no function g"),
            ("00000201 T f ct\n", "at 0x100, the line says 0x200"),
            ("20000000 D f secret\n", "no object f"),
            ("20000004 D k secret\n", "at 0x20000000"),
        ] {
            let e = attach_tags(&mut image(false), &info(t)).unwrap_err();
            assert!(e.contains(why) && e.contains("line 1"), "{t:?}: {e}");
        }
        // The addresses of a relocatable object are cverif's own: the name and kind count.
        attach_tags(&mut image(true), &info("00000001 T f ct\n00000000 D k secret\n")).unwrap();
        assert!(attach_tags(&mut image(true), &info("00000001 T g ct\n")).is_err());
        // `caller-frame=N`: a function's, in decimal or hex, written back in hex.
        let mut img = image(false);
        attach_tags(
            &mut img,
            &info("00000101 T f caller-frame=0x2d4\n00000101 T f caller-frame=16 ct\n"),
        )
        .unwrap();
        assert_eq!(
            caller_frames(&img.tags),
            vec![("f".to_string(), 0x2d4), ("f".to_string(), 16)]
        );
        assert_eq!(tag_options(&img.tags).funcs, vec![("f".to_string(), Vec::new())]);
        assert_eq!(Tag::CallerFrame(0x2d4).text(), "caller-frame=0x2d4");
        for (t, why) in [
            ("00000101 T f caller-frame=\n", "not a size"),
            ("00000101 T f caller-frame=0\n", "from 1 to"),
            ("00000101 T f caller-frame=0x10001\n", "from 1 to"),
            ("00000101 T f live-in=r4\n", "unknown mark"),
            ("20000000 D k caller-frame=8\n", "marks a function"),
        ] {
            let e = parse_symbols(t).map(|_| ()).unwrap_err();
            assert!(e.contains(why), "{t:?}: {e}");
        }
    }
}
