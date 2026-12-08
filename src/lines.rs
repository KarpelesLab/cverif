//! Line tables of DWARF debug information (`.debug_line`, versions 2 to 5): the source line of
//! an instruction, for reports.  Nothing that is proved depends on them.

/// Rows of the line tables of an image, sorted by address.
#[derive(Clone, Debug, Default)]
pub struct Lines {
    /// (address, file index, line); a file index of `u32::MAX` ends a sequence.
    rows: Vec<(u32, u32, u32)>,
    files: Vec<String>,
}

const END: u32 = u32::MAX;

struct Reader<'a> {
    d: &'a [u8],
    p: usize,
}

impl Reader<'_> {
    fn u8(&mut self) -> Option<u8> {
        let v = *self.d.get(self.p)?;
        self.p += 1;
        Some(v)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from(self.u8()?) | u16::from(self.u8()?) << 8)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from(self.u16()?) | u32::from(self.u16()?) << 16)
    }
    fn uleb(&mut self) -> Option<u64> {
        let (mut v, mut shift) = (0u64, 0u32);
        loop {
            let b = self.u8()?;
            if shift < 64 {
                v |= u64::from(b & 0x7f) << shift;
            }
            shift += 7;
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
    }
    fn sleb(&mut self) -> Option<i64> {
        let (mut v, mut shift) = (0i64, 0u32);
        loop {
            let b = self.u8()?;
            if shift < 64 {
                v |= i64::from(b & 0x7f) << shift;
            }
            shift += 7;
            if b & 0x80 == 0 {
                if shift < 64 && b & 0x40 != 0 {
                    v |= -1i64 << shift;
                }
                return Some(v);
            }
        }
    }
    fn cstr(&mut self) -> Option<String> {
        let rest = self.d.get(self.p..)?;
        let n = rest.iter().position(|&c| c == 0)?;
        self.p += n + 1;
        Some(String::from_utf8_lossy(&rest[..n]).into_owned())
    }
    fn skip(&mut self, n: usize) -> Option<()> {
        (self.p + n <= self.d.len()).then(|| self.p += n)
    }
}

fn cstr_at(d: &[u8], off: usize) -> Option<String> {
    let rest = d.get(off..)?;
    let n = rest.iter().position(|&c| c == 0)?;
    Some(String::from_utf8_lossy(&rest[..n]).into_owned())
}

/// The strings of `.debug_str` and `.debug_line_str`, for the forms that refer to them.
#[non_exhaustive]
pub struct Strings<'a> {
    pub str: &'a [u8],
    pub line_str: &'a [u8],
}

/// Read an attribute of a directory or file entry (DWARF 5): its string, or its number.
fn form(r: &mut Reader, form: u64, s: &Strings) -> Option<(Option<String>, u64)> {
    Some(match form {
        0x08 => (Some(r.cstr()?), 0),
        0x1f => (cstr_at(s.line_str, r.u32()? as usize), 0),
        0x0e => (cstr_at(s.str, r.u32()? as usize), 0),
        0x0b => (None, u64::from(r.u8()?)),
        0x05 => (None, u64::from(r.u16()?)),
        0x06 => (None, u64::from(r.u32()?)),
        0x07 => {
            let lo = u64::from(r.u32()?);
            (None, lo | u64::from(r.u32()?) << 32)
        }
        0x0f => (None, r.uleb()?),
        0x1e => {
            r.skip(16)?;
            (None, 0)
        }
        0x09 => {
            let n = r.uleb()? as usize;
            r.skip(n)?;
            (None, 0)
        }
        _ => return None,
    })
}

fn join(dir: &str, name: &str) -> String {
    if name.starts_with('/') || dir.is_empty() {
        name.to_string()
    } else {
        format!("{}/{name}", dir.trim_end_matches('/'))
    }
}

impl Lines {
    /// Parse a `.debug_line` section whose relocations have been applied.
    pub fn parse(d: &[u8], strings: &Strings) -> Lines {
        let mut out = Lines::default();
        let mut p = 0usize;
        while p + 4 <= d.len() {
            let mut r = Reader { d, p };
            let Some(len) = r.u32() else { break };
            if len == 0xffff_ffff || len == 0 {
                break; // 64-bit DWARF: not produced for 32-bit ARM
            }
            let end = (r.p + len as usize).min(d.len());
            if out.unit(&mut Reader { d: &d[..end], p: r.p }, strings).is_none() {
                // A unit that cannot be read is skipped.
            }
            p = end;
        }
        out.rows.sort_by_key(|r| r.0);
        out
    }

    fn unit(&mut self, r: &mut Reader, s: &Strings) -> Option<()> {
        let version = r.u16()?;
        if !(2..=5).contains(&version) {
            return None;
        }
        if version >= 5 {
            let _addr_size = r.u8()?;
            let _seg = r.u8()?;
        }
        let header_len = r.u32()? as usize;
        let prog = r.p + header_len;
        let min_inst = u32::from(r.u8()?);
        if version >= 4 {
            let _max_ops = r.u8()?;
        }
        let _default_is_stmt = r.u8()?;
        let line_base = r.u8()? as i8 as i64;
        let line_range = u32::from(r.u8()?);
        let opcode_base = r.u8()?;
        let lengths: Vec<u8> = (1..opcode_base).map(|_| r.u8()).collect::<Option<_>>()?;
        let mut files: Vec<usize> = Vec::new();
        if version >= 5 {
            let entries = |r: &mut Reader| -> Option<Vec<(String, u64)>> {
                let n = r.u8()?;
                let fmt: Vec<(u64, u64)> = (0..n).map(|_| Some((r.uleb()?, r.uleb()?))).collect::<Option<_>>()?;
                let count = r.uleb()?;
                let mut v = Vec::new();
                for _ in 0..count {
                    let (mut name, mut dir) = (String::new(), 0);
                    for &(kind, f) in &fmt {
                        let (text, num) = form(r, f, s)?;
                        match kind {
                            1 => name = text.unwrap_or_default(),
                            2 => dir = num,
                            _ => {}
                        }
                    }
                    v.push((name, dir));
                }
                Some(v)
            };
            let dirs = entries(r)?;
            let names = entries(r)?;
            // Directory 0 is the compilation directory; the others may be relative to it.
            let comp = dirs.first().map_or("", |d| d.0.as_str());
            for (name, dir) in names {
                let d = match dirs.get(dir as usize) {
                    Some(d) if dir > 0 => join(comp, &d.0),
                    Some(d) => d.0.clone(),
                    None => String::new(),
                };
                files.push(self.file(join(&d, &name)));
            }
        } else {
            let mut dirs = vec![String::new()];
            loop {
                let d = r.cstr()?;
                if d.is_empty() {
                    break;
                }
                dirs.push(d);
            }
            // File numbers start at 1.
            files.push(usize::MAX);
            loop {
                let name = r.cstr()?;
                if name.is_empty() {
                    break;
                }
                let dir = r.uleb()? as usize;
                r.uleb()?;
                r.uleb()?;
                let d = dirs.get(dir).map_or("", |d| d.as_str());
                files.push(self.file(join(d, &name)));
            }
        }
        r.p = prog;
        let file_of = |f: u64| files.get(f as usize).copied().filter(|&f| f != usize::MAX);
        let (mut addr, mut file, mut line) = (0u32, 1u64, 1i64);
        let emit = |rows: &mut Vec<(u32, u32, u32)>, addr: u32, file: u64, line: i64| {
            if let Some(f) = file_of(file) {
                rows.push((addr, f as u32, line.max(0) as u32));
            }
        };
        while r.p < r.d.len() {
            let op = r.u8()?;
            if op >= opcode_base {
                let adj = u32::from(op - opcode_base);
                addr = addr.wrapping_add(adj / line_range.max(1) * min_inst);
                line += line_base + i64::from(adj % line_range.max(1));
                emit(&mut self.rows, addr, file, line);
                continue;
            }
            match op {
                0 => {
                    let n = r.uleb()? as usize;
                    let start = r.p;
                    match r.u8()? {
                        1 => {
                            self.rows.push((addr, END, 0));
                            (addr, file, line) = (0, 1, 1);
                        }
                        2 => addr = r.u32()?,
                        _ => {}
                    }
                    r.p = start + n;
                }
                1 => emit(&mut self.rows, addr, file, line),
                2 => addr = addr.wrapping_add(r.uleb()? as u32 * min_inst),
                3 => line += r.sleb()?,
                4 => file = r.uleb()?,
                8 => addr = addr.wrapping_add((255 - u32::from(opcode_base)) / line_range.max(1) * min_inst),
                9 => addr = addr.wrapping_add(u32::from(r.u16()?)),
                _ => {
                    for _ in 0..*lengths.get(op as usize - 1)? {
                        r.uleb()?;
                    }
                }
            }
        }
        Some(())
    }

    fn file(&mut self, name: String) -> usize {
        match self.files.iter().position(|f| *f == name) {
            Some(i) => i,
            None => {
                self.files.push(name);
                self.files.len() - 1
            }
        }
    }

    /// The source line of the instruction at `addr`.
    pub fn at(&self, addr: u32) -> Option<(&str, u32)> {
        let i = self.rows.partition_point(|r| r.0 <= addr);
        // The last row at or before the address; among rows at the same address, a line beats
        // the end of a sequence (which may be the end of the function before).
        let mut j = i.checked_sub(1)?;
        let at = self.rows[j].0;
        while self.rows[j].1 == END && j > 0 && self.rows[j - 1].0 == at {
            j -= 1;
        }
        let (_, f, line) = self.rows[j];
        if f == END || line == 0 {
            return None;
        }
        Some((self.files.get(f as usize)?.as_str(), line))
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The same table for code placed elsewhere: each address `a` at `f(a)`.
    pub(crate) fn moved(&self, f: impl Fn(u32) -> u32) -> Lines {
        let mut rows: Vec<(u32, u32, u32)> = self.rows.iter().map(|&(a, fi, l)| (f(a), fi, l)).collect();
        rows.sort_by_key(|r| r.0);
        Lines {
            rows,
            files: self.files.clone(),
        }
    }
}

/// What the compile-unit entry of `.debug_info` says about one translation unit: the source
/// file as the compiler was given it, its directory, and the compiler and its options
/// (`DW_AT_producer`: GCC records `-std=`, `-O`, `-ffreestanding` there per unit).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct CompUnit {
    pub name: String,
    pub comp_dir: String,
    pub producer: String,
    /// `DW_AT_language` (`DW_LANG_C99` is 0x0c...), where recorded.
    pub language: Option<u16>,
    /// The unit's file-scope type names (`DW_TAG_typedef`) that name an integer type, each
    /// with what it names (through other type names and qualifiers): the base type's name
    /// as the compiler wrote it (`long int`, `unsigned int`), its size in bytes and its
    /// `DW_AT_encoding` (5 signed, 7 unsigned, 6 and 8 the character ones, 2 boolean).
    pub typedefs: Vec<(String, String, u8, u8)>,
}

/// The sections a compile-unit entry refers to, relocations applied.
#[non_exhaustive]
pub struct UnitSections<'a> {
    pub info: &'a [u8],
    pub abbrev: &'a [u8],
    pub str: &'a [u8],
    pub line_str: &'a [u8],
    pub str_offsets: &'a [u8],
}

impl<'a> UnitSections<'a> {
    pub fn new(info: &'a [u8], abbrev: &'a [u8], str: &'a [u8], line_str: &'a [u8], str_offsets: &'a [u8]) -> Self {
        UnitSections {
            info,
            abbrev,
            str,
            line_str,
            str_offsets,
        }
    }
}

/// The compile units of `.debug_info` (DWARF 2 to 5): the attributes of each unit's first
/// entry that name it and its producer.  A unit that cannot be read is left out; nothing
/// that is proved depends on these (they decide how a source file is preprocessed, as the
/// compiler of that unit was told to).
pub fn compile_units(s: &UnitSections) -> Vec<CompUnit> {
    let mut out = Vec::new();
    let mut p = 0usize;
    while p + 4 <= s.info.len() {
        let mut r = Reader { d: s.info, p };
        let Some(len) = r.u32() else { break };
        if len == 0xffff_ffff || len == 0 {
            break;
        }
        let end = (r.p + len as usize).min(s.info.len());
        if let Some(u) = compile_unit(
            &mut Reader {
                d: &s.info[..end],
                p: r.p,
            },
            s,
        ) {
            out.push(u);
        }
        p = end;
    }
    out
}

fn compile_unit(r: &mut Reader, s: &UnitSections) -> Option<CompUnit> {
    // (Offsets of `DW_FORM_ref*` are from the start of the unit, its length included.)
    let unit_start = r.p.checked_sub(4)?;
    let version = r.u16()?;
    let (abbrev_off, addr_size) = match version {
        2..=4 => {
            let a = r.u32()? as usize;
            (a, r.u8()?)
        }
        5 => {
            let unit_type = r.u8()?;
            if unit_type != 1 && unit_type != 3 {
                return None; // DW_UT_compile and DW_UT_partial only
            }
            let size = r.u8()?;
            (r.u32()? as usize, size)
        }
        _ => return None,
    };
    // The unit's abbreviations: code -> (tag, has children, (attribute, form, implicit value)).
    type Specs = Vec<(u64, u64, i64)>;
    let mut abbrevs: std::collections::HashMap<u64, (u64, bool, Specs)> = std::collections::HashMap::new();
    let mut a = Reader {
        d: s.abbrev,
        p: abbrev_off,
    };
    loop {
        let c = a.uleb()?;
        if c == 0 {
            break;
        }
        let tag = a.uleb()?;
        let children = a.u8()? != 0;
        let mut specs = Vec::new();
        loop {
            let (at, form) = (a.uleb()?, a.uleb()?);
            if at == 0 && form == 0 {
                break;
            }
            let imp = if form == 0x21 { a.sleb()? } else { 0 };
            specs.push((at, form, imp));
        }
        abbrevs.insert(c, (tag, children, specs));
    }
    enum V {
        Str(String),
        Strx(u64),
        Num(u64),
        /// A reference from the start of the section (`DW_FORM_ref_addr`): not resolved.
        Addr,
    }
    // One entry's attributes, or None where a form is not understood.
    let entry = |r: &mut Reader, specs: &Specs| -> Option<Vec<(u64, V)>> {
        let mut vals: Vec<(u64, V)> = Vec::new();
        for &(at, mut form, imp) in specs {
            if form == 0x16 {
                form = r.uleb()?; // DW_FORM_indirect
            }
            let v = match form {
                0x08 => V::Str(r.cstr()?),
                0x0e => V::Str(cstr_at(s.str, r.u32()? as usize)?),
                0x1f => V::Str(cstr_at(s.line_str, r.u32()? as usize)?),
                0x1a => V::Strx(r.uleb()?),
                0x25 => V::Strx(u64::from(r.u8()?)),
                0x26 => V::Strx(u64::from(r.u16()?)),
                0x27 => {
                    let lo = u64::from(r.u16()?);
                    V::Strx(lo | u64::from(r.u8()?) << 16)
                }
                0x28 => V::Strx(u64::from(r.u32()?)),
                0x01 => {
                    r.skip(addr_size as usize)?;
                    V::Num(0)
                }
                0x0b | 0x11 | 0x0c | 0x29 => V::Num(u64::from(r.u8()?)),
                0x05 | 0x12 | 0x2a => V::Num(u64::from(r.u16()?)),
                0x2b => {
                    r.skip(3)?;
                    V::Num(0)
                }
                0x06 | 0x13 | 0x17 | 0x1c | 0x1d | 0x2c => V::Num(u64::from(r.u32()?)),
                0x10 => {
                    r.skip(if version == 2 { addr_size as usize } else { 4 })?;
                    V::Addr
                }
                0x14 => V::Num(u64::from(r.u32()?) | u64::from(r.u32()?) << 32),
                0x07 | 0x20 | 0x24 => {
                    r.skip(8)?;
                    V::Num(0)
                }
                0x1e => {
                    r.skip(16)?;
                    V::Num(0)
                }
                0x0d => V::Num(r.sleb()? as u64),
                0x0f | 0x15 | 0x1b | 0x22 | 0x23 => V::Num(r.uleb()?),
                0x19 => V::Num(1),
                0x21 => V::Num(imp as u64),
                0x0a => {
                    let n = r.u8()? as usize;
                    r.skip(n)?;
                    V::Num(0)
                }
                0x03 => {
                    let n = r.u16()? as usize;
                    r.skip(n)?;
                    V::Num(0)
                }
                0x04 => {
                    let n = r.u32()? as usize;
                    r.skip(n)?;
                    V::Num(0)
                }
                0x09 | 0x18 => {
                    let n = r.uleb()? as usize;
                    r.skip(n)?;
                    V::Num(0)
                }
                _ => return None,
            };
            vals.push((at, v));
        }
        Some(vals)
    };
    let code = r.uleb()?;
    let (_, unit_children, specs) = abbrevs.get(&code)?;
    let vals = entry(r, specs)?;
    // DW_AT_str_offsets_base: where the unit's string offsets start (after the 8-byte header
    // of the first contribution when the attribute is absent).
    let base = vals
        .iter()
        .find_map(|(at, v)| match v {
            V::Num(n) if *at == 0x72 => Some(*n as usize),
            _ => None,
        })
        .unwrap_or(8);
    let text_of = |vals: &[(u64, V)], at: u64| -> Option<String> {
        vals.iter().find(|(a, _)| *a == at).and_then(|(_, v)| match v {
            V::Str(t) => Some(t.clone()),
            V::Strx(i) => {
                let o = base.checked_add(*i as usize * 4)?;
                let off = Reader { d: s.str_offsets, p: o }.u32()?;
                cstr_at(s.str, off as usize)
            }
            V::Num(_) | V::Addr => None,
        })
    };
    let num_of = |vals: &[(u64, V)], at: u64| {
        vals.iter().find_map(|(a, v)| match v {
            V::Num(n) if *a == at => Some(*n),
            _ => None,
        })
    };
    let mut unit = CompUnit {
        name: text_of(&vals, 0x03)?,
        comp_dir: text_of(&vals, 0x1b).unwrap_or_default(),
        producer: text_of(&vals, 0x25).unwrap_or_default(),
        language: num_of(&vals, 0x13).map(|l| l as u16),
        typedefs: Vec::new(),
    };
    // The entries at file scope (the unit's children): its type names and the types they
    // name, as far as an integer type (`unit.typedefs`).  Anything not understood ends the
    // walk: what was read so far stands (each entry is what the compiler recorded).
    if !*unit_children {
        return Some(unit);
    }
    // (offset in the unit) -> (tag, name, type reference, byte size, encoding)
    type Die = (u64, Option<String>, Option<u64>, Option<u64>, Option<u64>);
    let mut dies: std::collections::HashMap<u64, Die> = std::collections::HashMap::new();
    let mut depth = 1usize;
    while depth > 0 && r.p < r.d.len() {
        let at = (r.p - unit_start) as u64;
        let Some(code) = r.uleb() else { break };
        if code == 0 {
            depth -= 1;
            continue;
        }
        let Some((tag, children, specs)) = abbrevs.get(&code) else {
            break;
        };
        let Some(vals) = entry(r, specs) else { break };
        // Base types, type names and qualifiers, wherever they are (a type a typedef names
        // may be declared at any depth, though compilers put them at file scope).
        if matches!(tag, 0x24 | 0x16 | 0x26 | 0x35) {
            let reference = vals.iter().find_map(|(a, v)| match v {
                V::Num(n) if *a == 0x49 => Some(*n),
                _ => None,
            });
            let named = if depth == 1 || *tag == 0x24 {
                text_of(&vals, 0x03)
            } else {
                None
            };
            dies.insert(at, (*tag, named, reference, num_of(&vals, 0x0b), num_of(&vals, 0x3e)));
        }
        if *children {
            depth += 1;
        }
    }
    // Each file-scope typedef that names, through typedefs and qualifiers, a base type of
    // the integer encodings (signed, unsigned, the character ones, boolean).
    let mut names: Vec<(u64, String)> = (dies.iter())
        .filter(|(_, d)| d.0 == 0x16)
        .filter_map(|(at, d)| Some((*at, d.1.clone()?)))
        .collect();
    names.sort();
    for (at, name) in names {
        let mut cur = at;
        let mut base = None;
        for _ in 0..16 {
            let Some(d) = dies.get(&cur) else { break };
            if d.0 == 0x24 {
                base = Some(d);
                break;
            }
            let Some(next) = d.2 else { break };
            cur = next;
        }
        if let Some((_, Some(bname), _, Some(size), Some(enc))) = base
            && matches!(enc, 0x02 | 0x05 | 0x06 | 0x07 | 0x08)
        {
            unit.typedefs.push((name, bname.clone(), *size as u8, *enc as u8));
        }
    }
    Some(unit)
}
