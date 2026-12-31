//! Binary images: ELF32 ARM files (relocatable objects and linked executables)
//! and raw binaries accompanied by a symbol table.

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SymKind {
    Func,
    Object,
    Other,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Symbol {
    pub name: String,
    /// Address with the Thumb bit cleared.
    pub addr: u32,
    pub size: u32,
    pub kind: SymKind,
    pub global: bool,
    /// The object or source file the symbol comes from, when the image says (ELF `FILE`
    /// symbols, linker map contributions).
    pub file: Option<String>,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Segment {
    pub name: String,
    pub addr: u32,
    pub data: Vec<u8>,
    pub writable: bool,
    pub exec: bool,
    /// Where the bytes are stored in the load image when that differs from `addr`
    /// (initialised data kept in flash and copied to RAM by startup code).
    pub load_addr: Option<u32>,
}

#[derive(Clone, Default, Debug)]
#[non_exhaustive]
pub struct Image {
    pub segments: Vec<Segment>,
    pub symbols: Vec<Symbol>,
    /// Functions outside the image (calls to them are external calls): fake addresses
    /// assigned to undefined symbols, and the addresses absolute function symbols of a linked
    /// image give to functions of another image (an import library's secure gateways).
    pub externals: HashMap<u32, String>,
    /// Thumb pointers for comparing initializers in a partial image.
    /// Never symbols or call targets, even if the address is in the file.
    pub(crate) callback_addresses: HashMap<String, u32>,
    /// Data-in-code ranges inside executable segments (literal pools), from `$d` mapping symbols.
    pub data_ranges: Vec<(u32, u32)>,
    /// Contents of `.comment` (compiler identification).
    pub comment: Option<String>,
    /// DW_AT_producer string if debug info is present (records the command-line flags).
    pub producer: Option<String>,
    /// `Tag_ABI_enum_size` of the ARM build attributes: true when enumerated types take the
    /// smallest type that fits, false when they are at least `int`.
    pub short_enums: Option<bool>,
    /// Value of the static base register (r9) for code built with read-write position
    /// independence (`-frwpi`): the address its data offsets are relative to.
    pub static_base: Option<u32>,
    /// The image declares (in its build attributes) that data is addressed relative to r9.
    pub rwpi: bool,
    /// A linked image (not a relocatable object, whose static base cverif chooses itself).
    pub needs_static_base: bool,
    /// A relocatable object file: its symbol table names every object it defines, local ones
    /// included.
    pub relocatable: bool,
    /// Start addresses of the contributions of each object file, sorted: the bytes from one
    /// entry up to the next belong to the named file.
    pub owners: Vec<(u32, String)>,
    /// ELF metadata that does not affect verification (build attributes, section names,
    /// relocation statistics); used to identify how the binary was built.
    pub meta: ElfMeta,
    /// Built for the hard-float variant of the procedure call standard: floating-point
    /// arguments and results travel in VFP registers.
    pub hard_float: bool,
    /// Nothing authoritative says where code ends and data begins (a raw, HEX or S-record
    /// image described by a symbol listing only, or by discovery): loaded bytes outside the
    /// code are then data only where something accounts for them.
    pub soft_bounds: bool,
    /// Address ranges taken to be data without proof, with who says so: (start, end, why).
    pub set_aside: Vec<(u32, u32, String)>,
    /// The instructions the core has: from the build attributes, or given by the user
    /// (`--cpu`, `--fpu`); unknown for images without attributes.
    pub profile: crate::thumb::arch::Profile,
    /// Source lines of the instructions, from DWARF debug information (for reports only).
    pub lines: crate::lines::Lines,
    /// The compile units debug information describes: each source file with the options
    /// its compiler recorded (for reading each source as its own unit was built).
    pub units: Vec<crate::lines::CompUnit>,
    /// Relocations of a relocatable object against undefined symbols, as they were before
    /// cverif applied them (see `with_extern_objects`).
    pub undef_relocs: UndefRelocs,
    /// Constant-time marks carried by the symbol table (`ct`, `secret` after a name), each
    /// checked against the image's own symbols (see [`crate::inputs::Tag`]).
    pub tags: Vec<crate::inputs::SymTag>,
    /// Addresses of objects that a symbol table puts in a writable section although the
    /// image's own segment there is read-only (an `nm` listing of a raw image: its types `d`,
    /// `b`, ... against `r`).  Their contents may change, unless the source defines them
    /// `const` (see `verify::unknown_objects`).
    pub(crate) changing: Vec<u32>,
    /// The bytes [`Image::set_unknown`] made writable: bytes of the file that may change, not
    /// memory the image describes as RAM (see `verify::check_data`, [`Image::made_unknown`]).
    /// Those bytes and no other (of a range given to it, what lies in no segment or in one
    /// that is writable as the image came is not among them), as ranges in order that
    /// neither overlap nor touch.
    pub(crate) unknown: Vec<(u32, u32)>,
    /// Where [`Image::set_unknown`] cut a segment in two, in order: on one side the bytes it
    /// made writable, on the other what the segment still holds unchanged (once both sides
    /// are writable the two are one segment again, and the cut is no more).  The two sides
    /// of a cut are pieces of one segment of the image as it came, and this record is what
    /// says so (not their names, which two segments may share): what cuts the image again
    /// at such a place takes the cut out of the record (`discover::rebuild`).
    pub(crate) cuts: Vec<u32>,
    /// The bytes [`Image::set_unknown`] took out of executable segments, as ranges that
    /// neither overlap nor touch: code as the image came, memory that may change since.  A
    /// report still accounts for them (see [`Image::was_code`]).
    pub(crate) unknown_code: Vec<(u32, u32)>,
    /// Of a relocatable object: where cverif placed its sections and the relocations it
    /// applied, to place them elsewhere (see [`Image::relaid`]).
    pub(crate) placement: Option<Box<Placement>>,
    /// Of a relocatable object: the symbols it refers to without defining them that its
    /// symbol table binds weakly (`STB_WEAK`) and that some relocation of a loaded section
    /// depends on (one that applies something, or a branch), in the order of those
    /// relocations.  The link gives such a symbol the address of a definition or, where
    /// nothing defines it, zero (see [`Image::weak_cases`]).
    pub(crate) weak_undefined: Vec<String>,
    /// The other undefined symbols its symbol table binds weakly, in the order of the
    /// table: no byte of the object depends on where the link puts them, or on whether it
    /// defines them (they are named by an `R_ARM_NONE`, which applies nothing, by a section
    /// that is not loaded, or by nothing).  What is verified against the object may still
    /// take such a symbol's address from the table (see [`Image::weak_cases`]).
    pub(crate) weak_unapplied: Vec<String>,
    /// Those of `weak_undefined` that this image has as a link that finds no definition
    /// leaves them, at address zero (see [`Image::weak_cases`]); the others have the slot
    /// of an undefined symbol, as a link that defines them has them somewhere.
    pub(crate) weak_null: Vec<String>,
    /// The unit the image's debug information records as declaring the function (`true`,
    /// its address without the Thumb bit) or the object at an address: see
    /// [`Image::declared_unit`].
    pub(crate) declared: std::collections::BTreeMap<(u32, bool), String>,
}

/// Relocations against undefined symbols (opaque).
#[derive(Clone, Debug, Default)]
pub struct UndefRelocs(Vec<UndefReloc>);

impl UndefRelocs {
    /// The names of the symbols the relocations are against.
    pub(crate) fn names(&self) -> impl Iterator<Item = String> + '_ {
        self.0.iter().map(|r| r.name.clone())
    }
}

/// A relocation against an undefined symbol: where it is and the bytes it was applied to.
#[derive(Clone, Debug)]
struct UndefReloc {
    name: String,
    seg: usize,
    off: usize,
    rty: u32,
    /// Address of the place.
    p: u32,
    orig: [u8; 4],
}

/// The contents of a debug section, with the relocations of a relocatable object applied
/// (empty when there is none).
fn debug_section(bytes: &[u8], secs: &[Section], sym_addr: &[u32], relocatable: bool, name: &str) -> Vec<u8> {
    let find = |n: &str| secs.iter().position(|s| s.name == n && s.ty != SHT_NOBITS);
    let Some(li) = find(name) else {
        return Vec::new();
    };
    let raw = |i: usize| bytes.get(secs[i].offset..secs[i].offset + secs[i].size).unwrap_or(&[]);
    let mut d = raw(li).to_vec();
    if relocatable {
        for s in secs.iter().filter(|s| s.relocations() && s.info as usize == li) {
            for k in 0..s.size / 8 {
                let o = s.offset + k * 8;
                let (off, info) = (u32le(bytes, o) as usize, u32le(bytes, o + 4));
                // R_ARM_ABS32: the symbol's address plus the addend in place.
                if info & 0xff != 2 || off + 4 > d.len() {
                    continue;
                }
                let Some(&sv) = sym_addr.get((info >> 8) as usize) else {
                    continue;
                };
                let v = (sv & !1).wrapping_add(u32le(&d, off));
                d[off..off + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
    }
    d
}

/// The line tables of `.debug_line`, with the relocations of a relocatable object applied.
fn debug_lines(bytes: &[u8], secs: &[Section], sym_addr: &[u32], relocatable: bool) -> crate::lines::Lines {
    let d = debug_section(bytes, secs, sym_addr, relocatable, ".debug_line");
    if d.is_empty() {
        return Default::default();
    }
    let str = debug_section(bytes, secs, sym_addr, relocatable, ".debug_str");
    let line_str = debug_section(bytes, secs, sym_addr, relocatable, ".debug_line_str");
    let strings = crate::lines::Strings {
        str: &str,
        line_str: &line_str,
    };
    crate::lines::Lines::parse(&d, &strings)
}

/// The compile units of `.debug_info`, relocations applied, and where they place the
/// variables and functions of their units (`lines::Placed`).
fn debug_units(
    bytes: &[u8],
    secs: &[Section],
    sym_addr: &[u32],
    relocatable: bool,
) -> (Vec<crate::lines::CompUnit>, Vec<crate::lines::Placed>) {
    let sec = |n: &str| debug_section(bytes, secs, sym_addr, relocatable, n);
    let info = sec(".debug_info");
    if info.is_empty() {
        return Default::default();
    }
    let (abbrev, str, line_str, str_offsets) = (
        sec(".debug_abbrev"),
        sec(".debug_str"),
        sec(".debug_line_str"),
        sec(".debug_str_offsets"),
    );
    crate::lines::units_and_places(&crate::lines::UnitSections::new(
        &info,
        &abbrev,
        &str,
        &line_str,
        &str_offsets,
    ))
}

/// What the debug information records of the unit that declares what is at an address
/// (`lines::Placed`), by address and by whether it is a function's (then without the Thumb
/// bit).
///
/// Only where the record is one: several units recorded at one address say nothing, and
/// neither does address zero, which is where the linker leaves the records of what it
/// discarded.
fn declared_units(placed: &[crate::lines::Placed]) -> std::collections::BTreeMap<(u32, bool), String> {
    let mut units: HashMap<(u32, bool), Option<&str>> = HashMap::new();
    for p in placed {
        let addr = p.addr & !(p.func as u32);
        if addr == 0 {
            continue;
        }
        units
            .entry((addr, p.func))
            .and_modify(|u| {
                if *u != Some(p.unit.as_str()) {
                    *u = None;
                }
            })
            .or_insert(Some(p.unit.as_str()));
    }
    (units.into_iter())
        .filter_map(|(at, unit)| Some((at, unit?.to_string())))
        .collect()
}

/// Static base used when laying out a relocatable object that has SB-relative relocations.
pub const OBJECT_STATIC_BASE: u32 = 0x2000_0000;

fn u16le(b: &[u8], o: usize) -> u32 {
    u16::from_le_bytes([b[o], b[o + 1]]) as u32
}

fn u32le(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn cstr(b: &[u8], o: usize) -> String {
    let end = b[o.min(b.len())..]
        .iter()
        .position(|&c| c == 0)
        .map_or(b.len(), |p| o + p);
    String::from_utf8_lossy(&b[o.min(b.len())..end]).into_owned()
}

/// A linked file is loaded through its program headers, while everything here reads it through
/// its section headers.  The two views must describe the same bytes, or the verifier would
/// examine code that is not what runs: refuse a file in which a section's contents are not the
/// bytes its load segment puts at that address, or in which sections or load segments overlap,
/// and expose executable bytes that a load segment brings in without any section describing
/// them as code that nothing vouches for.
fn load_view(bytes: &[u8], secs: &[Section], img: &mut Image) -> Result<(), String> {
    let (phoff, phentsize, phnum) = (
        u32le(bytes, 28) as usize,
        u16le(bytes, 42) as usize,
        u16le(bytes, 44) as usize,
    );
    if phoff == 0 || phnum == 0 {
        return Ok(());
    }
    if phentsize < 32 || phoff + phnum * phentsize > bytes.len() {
        return Err("ELF program headers extend past the end of the file".into());
    }
    // (file offset, address, bytes in the file, executable)
    let mut loads: Vec<(u64, u64, u64, bool)> = Vec::new();
    for i in 0..phnum {
        let o = phoff + i * phentsize;
        if u32le(bytes, o) != 1 {
            continue;
        }
        let (off, vaddr, filesz) = (
            u32le(bytes, o + 4) as u64,
            u32le(bytes, o + 8) as u64,
            u32le(bytes, o + 16) as u64,
        );
        if filesz == 0 {
            continue;
        }
        if off + filesz > bytes.len() as u64 {
            return Err("ELF load segment extends past the end of the file".into());
        }
        if loads.iter().any(|l| vaddr < l.1 + l.2 && l.1 < vaddr + filesz) {
            return Err("ELF load segments overlap".into());
        }
        loads.push((off, vaddr, filesz, u32le(bytes, o + 24) & 1 != 0));
    }
    if loads.is_empty() {
        return Ok(());
    }
    let mut described: Vec<(u64, u64)> = Vec::new();
    for s in secs {
        if s.flags & SHF_ALLOC == 0 || s.size == 0 || s.flags & 0x400 != 0 {
            continue;
        }
        let (a, e) = (s.addr as u64, s.addr as u64 + s.size as u64);
        if described.iter().any(|d| a < d.1 && d.0 < e) {
            return Err(format!("section {} overlaps another section", s.name));
        }
        described.push((a, e));
        if s.ty == SHT_NOBITS {
            continue;
        }
        let same = loads
            .iter()
            .any(|l| a >= l.1 && e <= l.1 + l.2 && l.0 + (a - l.1) == s.offset as u64);
        if !same {
            return Err(format!(
                "section {} does not hold the bytes the program headers load at {:#x}",
                s.name, s.addr
            ));
        }
    }
    described.sort_unstable();
    for (n, &(off, vaddr, filesz, exec)) in loads.iter().enumerate() {
        if !exec {
            continue;
        }
        let mut at = vaddr;
        let end = vaddr + filesz;
        let mut gaps = Vec::new();
        for &(a, e) in &described {
            if e <= at || a >= end {
                continue;
            }
            if a > at {
                gaps.push((at, a));
            }
            at = at.max(e);
        }
        if at < end {
            gaps.push((at, end));
        }
        for (a, e) in gaps {
            let o = (off + (a - vaddr)) as usize;
            img.segments.push(Segment {
                name: format!("<load segment {n}{UNSECTIONED}"),
                addr: a as u32,
                data: bytes[o..o + (e - a) as usize].to_vec(),
                writable: false,
                exec: true,
                load_addr: None,
            });
        }
    }
    Ok(())
}

struct Section {
    name: String,
    ty: u32,
    flags: u32,
    addr: u32,
    offset: usize,
    size: usize,
    link: u32,
    info: u32,
    align: u32,
    entsize: u32,
}

const SHT_PROGBITS: u32 = 1;
const SHT_SYMTAB: u32 = 2;
const SHT_RELA: u32 = 4;
const SHT_NOBITS: u32 = 8;
const SHT_REL: u32 = 9;
const SHT_INIT_ARRAY: u32 = 14;

impl Section {
    /// The section is memory of the program: allocated, and of a type that holds the
    /// program's bytes.  The flags decide where the type says nothing of the contents: GNU
    /// ld types an output section by its name where it knows the name's start, so that code
    /// and data placed in a section named `.relocate` (or `.relax`) are in one of type
    /// `SHT_REL` (`SHT_RELA`), allocated and loaded like any other.  So an allocated section
    /// of those types, and one of any type that is executable, is memory as well.  (The
    /// relocations an object or a link with `--emit-relocs` records are not allocated: see
    /// `relocations`.)
    fn memory(&self) -> bool {
        self.flags & SHF_ALLOC != 0
            && self.size > 0
            && (self.flags & SHF_EXEC != 0
                || matches!(
                    self.ty,
                    SHT_PROGBITS | SHT_NOBITS | SHT_INIT_ARRAY | 15 | 16 | SHT_REL | SHT_RELA
                ))
    }

    /// The section holds relocations (`Elf32_Rel`) of another section: of that type, and
    /// not allocated.  An allocated one is bytes the program loads (see `memory`), which
    /// must never be read as records about other sections.
    fn relocations(&self) -> bool {
        self.ty == SHT_REL && self.flags & SHF_ALLOC == 0
    }
}
/// End of the name of a segment made from the bytes of an executable load segment that no
/// section describes (ELF headers, padding, or code of a file without section headers).
pub(crate) const UNSECTIONED: &str = ", no section>";

impl Segment {
    /// Bytes a load segment maps but no section of the file describes.
    pub(crate) fn unsectioned(&self) -> bool {
        self.name.starts_with('<') && self.name.ends_with(UNSECTIONED)
    }
}

const SHF_WRITE: u32 = 1;
const SHF_ALLOC: u32 = 2;
const SHF_EXEC: u32 = 4;
const SHF_MERGE: u32 = 0x10;
const SHF_STRINGS: u32 = 0x20;

impl Segment {
    /// A read-only, non-executable segment loaded where it runs; set the other fields after.
    pub fn new(name: impl Into<String>, addr: u32, data: Vec<u8>) -> Segment {
        Segment {
            name: name.into(),
            addr,
            data,
            writable: false,
            exec: false,
            load_addr: None,
        }
    }
}

impl Image {
    pub fn is_elf(bytes: &[u8]) -> bool {
        bytes.starts_with(b"\x7fELF")
    }

    pub fn from_elf(bytes: &[u8]) -> Result<Image, String> {
        if bytes.len() < 52 || !Self::is_elf(bytes) {
            return Err("not an ELF file".into());
        }
        if bytes[4] != 1 || bytes[5] != 1 {
            return Err("only 32-bit little-endian ELF files are supported".into());
        }
        let etype = u16le(bytes, 16);
        if u16le(bytes, 18) != 40 {
            return Err("not an ARM ELF file".into());
        }
        let shoff = u32le(bytes, 32) as usize;
        let shentsize = u16le(bytes, 46) as usize;
        let shnum = u16le(bytes, 48) as usize;
        let shstrndx = u16le(bytes, 50) as usize;
        if shoff == 0 || shnum == 0 || shoff + shnum * shentsize > bytes.len() || shentsize < 40 {
            return Err("ELF file has no usable section headers".into());
        }
        let mut secs: Vec<Section> = (0..shnum)
            .map(|i| {
                let o = shoff + i * shentsize;
                Section {
                    name: String::new(),
                    ty: u32le(bytes, o + 4),
                    flags: u32le(bytes, o + 8),
                    addr: u32le(bytes, o + 12),
                    offset: u32le(bytes, o + 16) as usize,
                    size: u32le(bytes, o + 20) as usize,
                    link: u32le(bytes, o + 24),
                    info: u32le(bytes, o + 28),
                    align: u32le(bytes, o + 32),
                    entsize: u32le(bytes, o + 36),
                }
            })
            .collect();
        let name_offs: Vec<usize> = (0..shnum)
            .map(|i| u32le(bytes, shoff + i * shentsize) as usize)
            .collect();
        if shstrndx < shnum {
            let stroff = secs[shstrndx].offset;
            for (s, no) in secs.iter_mut().zip(&name_offs) {
                s.name = cstr(bytes, stroff + no);
            }
        }
        for s in &secs {
            if s.ty != SHT_NOBITS && s.offset + s.size > bytes.len() {
                return Err(format!("section {} extends past the end of the file", s.name));
            }
        }
        let relocatable = etype == 1;
        if relocatable {
            // Lay the allocated sections out one after another.
            let mut addr = 0x0001_0000u32;
            for s in secs.iter_mut() {
                if s.flags & SHF_ALLOC != 0 {
                    addr = addr.next_multiple_of(s.align.max(1));
                    s.addr = addr;
                    addr += s.size as u32;
                    // Keep sections apart so that an out-of-bounds access cannot silently hit a neighbour.
                    addr += 16;
                }
            }
        }
        // Load addresses come from the program headers.
        let phoff = u32le(bytes, 28) as usize;
        let phentsize = u16le(bytes, 42) as usize;
        let phnum = u16le(bytes, 44) as usize;
        let mut loads: Vec<(u32, u32, u32, u32)> = Vec::new(); // (offset, vaddr, paddr, filesz)
        if !relocatable && phoff != 0 && phentsize >= 32 && phoff + phnum * phentsize <= bytes.len() {
            for i in 0..phnum {
                let o = phoff + i * phentsize;
                if u32le(bytes, o) == 1 {
                    loads.push((
                        u32le(bytes, o + 4),
                        u32le(bytes, o + 8),
                        u32le(bytes, o + 12),
                        u32le(bytes, o + 16),
                    ));
                }
            }
        }
        let load_addr = |s: &Section| -> Option<u32> {
            if s.ty == SHT_NOBITS {
                return None;
            }
            loads
                .iter()
                .find(|l| s.offset as u32 >= l.0 && (s.offset as u32) < l.0 + l.3)
                .map(|l| l.2 + (s.offset as u32 - l.0))
        };
        let mut img = Image::default();
        let mut seg_of_sec: HashMap<usize, usize> = HashMap::new();
        for (i, s) in secs.iter().enumerate() {
            if s.memory() {
                let data = if s.ty == SHT_NOBITS {
                    vec![0; s.size]
                } else {
                    bytes[s.offset..s.offset + s.size].to_vec()
                };
                seg_of_sec.insert(i, img.segments.len());
                img.segments.push(Segment {
                    name: s.name.clone(),
                    addr: s.addr,
                    data,
                    writable: s.flags & SHF_WRITE != 0,
                    exec: s.flags & SHF_EXEC != 0,
                    load_addr: load_addr(s).filter(|&l| l != s.addr),
                });
            }
            let raw = || &bytes[s.offset..s.offset + s.size];
            if s.ty == 0x7000_0003 && s.offset + s.size <= bytes.len() {
                // SHT_ARM_ATTRIBUTES: Tag_ABI_PCS_RW_data = 2 means SB-relative data.
                img.rwpi = aeabi_attribute(raw(), 15) == Some(2);
                img.hard_float |= crate::fp::vfp_args(raw());
                img.profile = crate::thumb::arch::Profile::from_attributes(raw());
                img.short_enums = match aeabi_attribute(raw(), 26) {
                    Some(1) => Some(true),
                    Some(2) => Some(false),
                    _ => img.short_enums,
                };
            }
            if s.name == ".comment" && s.ty == SHT_PROGBITS {
                let text: Vec<String> = raw()
                    .split(|&c| c == 0)
                    .filter(|p| !p.is_empty())
                    .map(|p| String::from_utf8_lossy(p).into_owned())
                    .collect();
                img.comment = Some(text.join("; "));
            }
            if (s.name == ".debug_str" || s.name == ".debug_info" || s.name == ".debug_line_str")
                && img.producer.is_none()
            {
                let d = raw();
                if let Some(p) = d.windows(5).position(|w| w == b"GNU C") {
                    img.producer = Some(cstr(d, p));
                }
            }
        }
        if !relocatable {
            load_view(bytes, &secs, &mut img)?;
        }
        // Symbols.
        struct RawSym {
            name: String,
            value: u32,
            shndx: usize,
            info: u8,
        }
        let mut raw_syms: Vec<RawSym> = Vec::new();
        // (Past every section placed, not only those loaded as segments: an `.ARM.exidx` or an
        // empty `.data` is placed too, and the second placement (`relaid`) moves each piece on
        // its own, which it can only do where no slot lies over a section.)
        let mut ext_next = (img.segments.iter())
            .map(|s| s.addr + s.data.len() as u32)
            .chain(
                (secs.iter())
                    .filter(|s| relocatable && s.flags & SHF_ALLOC != 0)
                    .map(|s| s.addr + s.size as u32),
            )
            .max()
            .unwrap_or(0x10000)
            .next_multiple_of(16)
            + 0x100;
        let mut ext_by_name: HashMap<String, u32> = HashMap::new();
        let mut sym_addr: Vec<u32> = Vec::new();
        if let Some(st) = secs.iter().find(|s| s.ty == SHT_SYMTAB) {
            let stroff = secs.get(st.link as usize).map_or(0, |s| s.offset);
            let mut code_marks: Vec<(u32, bool)> = Vec::new();
            let mut cur_file: Option<String> = None;
            for i in 0..st.size / 16 {
                let o = st.offset + i * 16;
                let name = cstr(bytes, stroff + u32le(bytes, o) as usize);
                let value = u32le(bytes, o + 4);
                let size = u32le(bytes, o + 8);
                let info = bytes[o + 12];
                let shndx = u16le(bytes, o + 14) as usize;
                let ty = info & 0xf;
                if ty == 4 {
                    cur_file = Some(name.clone());
                }
                let local = info >> 4 == 0;
                let base = if relocatable && shndx != 0 && shndx < shnum {
                    secs[shndx].addr
                } else {
                    0
                };
                let mut addr = base.wrapping_add(value);
                if shndx == 0 && i != 0 && ty != 3 {
                    // Undefined symbol: give it a fake address.
                    addr = *ext_by_name.entry(name.clone()).or_insert_with(|| {
                        let a = ext_next;
                        ext_next += 16;
                        a
                    });
                    img.externals.insert(addr, name.clone());
                    if relocatable && info >> 4 == 2 && !img.weak_unapplied.contains(&name) {
                        img.weak_unapplied.push(name.clone());
                    }
                    if ty == 2 || ty == 0 {
                        addr |= 1;
                    }
                } else if shndx == 0xfff1 && !relocatable && ty == 2 && !local && !name.is_empty() {
                    // An absolute function symbol of a linked image: a function of another
                    // image at that address, as an import library declares the entry points
                    // of a separately linked secure image (`--out-implib`, `--just-symbols`).
                    // Code at that address is not this image's: a call there is a call to
                    // the function the symbol names, like a call to an undefined symbol of an
                    // object file.  (One inside the image is left alone: the image's own
                    // symbols name its code.)
                    if !img
                        .segments
                        .iter()
                        .any(|s| (s.addr..s.addr + s.data.len() as u32).contains(&(addr & !1)))
                    {
                        img.externals.entry(addr & !1).or_insert_with(|| name.clone());
                    }
                } else if shndx == 0xfff1 && !relocatable && matches!(ty, 0 | 1) && !name.is_empty() {
                    // An absolute symbol of a linked image: defined by the linker script.
                    // (Without a type, or with an object's where an object file defines the
                    // name too and the script gives it a number or an address taken from a
                    // section: `__stack_chk_guard = 0x2001fff8;` beside `uint32_t
                    // __stack_chk_guard;`, as GNU ld 2.47 writes it.  The same symbol either
                    // way: an address, and no object the image describes there, so no size.)
                    img.symbols.push(Symbol {
                        name: name.clone(),
                        addr,
                        size: 0,
                        kind: SymKind::Other,
                        global: !local,
                        file: None,
                    });
                } else if shndx != 0 && shndx < shnum {
                    if local
                        && secs[shndx].flags & SHF_ALLOC != 0
                        && ty != 3
                        && let Some(f) = &cur_file
                    {
                        img.owners.push((addr & !1, f.clone()));
                    }
                    if name == "$t" || name == "$a" || name.starts_with("$t.") {
                        code_marks.push((addr, true));
                    } else if name == "$d" || name.starts_with("$d.") {
                        if secs[shndx].flags & SHF_EXEC != 0 {
                            code_marks.push((addr, false));
                        }
                    } else if !name.is_empty() && matches!(ty, 0..=2) && secs[shndx].flags & SHF_ALLOC != 0 {
                        let kind = match ty {
                            2 => SymKind::Func,
                            1 => SymKind::Object,
                            _ => SymKind::Other,
                        };
                        img.symbols.push(Symbol {
                            name: name.clone(),
                            addr: addr & !((kind == SymKind::Func) as u32),
                            size,
                            kind,
                            global: info >> 4 != 0,
                            file: if local { cur_file.clone() } else { None },
                        });
                    }
                }
                sym_addr.push(addr);
                raw_syms.push(RawSym {
                    name,
                    value,
                    shndx,
                    info,
                });
            }
            // Turn mapping symbols into data ranges.
            code_marks.sort();
            for (i, &(a, is_code)) in code_marks.iter().enumerate() {
                if is_code {
                    continue;
                }
                let seg_end = img
                    .segments
                    .iter()
                    .find(|s| a >= s.addr && a < s.addr + s.data.len() as u32)
                    .map(|s| s.addr + s.data.len() as u32);
                let Some(seg_end) = seg_end else { continue };
                let end = code_marks[i + 1..]
                    .iter()
                    .find(|m| m.1)
                    .map_or(seg_end, |m| m.0.min(seg_end));
                img.data_ranges.push((a, end));
            }
        }
        let _ = &raw_syms;
        let mut placement = Placement {
            sections: (secs.iter())
                .filter(|s| s.flags & SHF_ALLOC != 0)
                .map(|s| (s.addr, s.size as u32, s.align))
                .collect(),
            merge: (secs.iter())
                .filter(|s| s.flags & SHF_ALLOC != 0 && s.flags & SHF_MERGE != 0 && s.size > 0)
                .map(|s| (s.addr, s.size as u32, s.entsize, s.flags & SHF_STRINGS != 0))
                .collect(),
            ..Default::default()
        };
        if relocatable {
            for s in &secs {
                if !s.relocations() {
                    continue;
                }
                let Some(&seg) = seg_of_sec.get(&(s.info as usize)) else {
                    continue;
                };
                let target = &secs[s.info as usize];
                for i in 0..s.size / 8 {
                    let o = s.offset + i * 8;
                    let off = u32le(bytes, o);
                    let info = u32le(bytes, o + 4);
                    let (symi, rty) = ((info >> 8) as usize, info & 0xff);
                    let Some(&sv) = sym_addr.get(symi) else {
                        return Err("relocation refers to a bad symbol".into());
                    };
                    let rs = &raw_syms[symi];
                    // R_ARM_NONE applies nothing: it has no place, and nothing of the object
                    // depends on its symbol (a reference that only keeps a section in the
                    // link, as an unwinding table's to its personality routine).
                    if rty == 0 {
                        continue;
                    }
                    let is_func = rs.info & 0xf == 2 || (rs.shndx == 0 && rs.info & 0xf == 0);
                    let _ = rs.value;
                    // (An undefined symbol bound `STB_WEAK`, which this relocation makes the
                    // object depend on: see `Image::weak_cases`.  R_ARM_V4BX marks an
                    // instruction, and applies nothing of its symbol either.)
                    let weak = (rs.shndx == 0 && symi != 0 && rs.info >> 4 == 2 && rty != 40).then(|| {
                        let known = img.weak_undefined.iter().position(|n| *n == rs.name);
                        known.unwrap_or_else(|| {
                            img.weak_undefined.push(rs.name.clone());
                            img.weak_undefined.len() - 1
                        })
                    });
                    let p = target.addr + off;
                    let o = off as usize;
                    // (A branch to a function the file defines weakly, `STB_WEAK` and
                    // `STT_FUNC`: see `Image::weak_call`.)
                    if matches!(rty, 10 | 30 | 51 | 102 | 103)
                        && rs.shndx != 0
                        && rs.info >> 4 == 2
                        && rs.info & 0xf == 2
                    {
                        placement.weak_calls.push((p, rs.name.clone()));
                        placement.weak_targets.push(sv & !1);
                    }
                    let data = &img.segments[seg].data;
                    // R_ARM_THM_JUMP11 and R_ARM_THM_JUMP8 patch a 16-bit instruction.
                    let width = if matches!(rty, 102 | 103) { 2 } else { 4 };
                    if o + width > data.len() {
                        return Err("relocation outside its section".into());
                    }
                    let data = &mut img.segments[seg].data;
                    let mut orig = [0u8; 4];
                    orig[..width].copy_from_slice(&data[o..o + width]);
                    if rs.shndx == 0 && symi != 0 {
                        let mut orig = [0u8; 4];
                        orig.copy_from_slice(&data[o..o + 4]);
                        img.undef_relocs.0.push(UndefReloc {
                            name: rs.name.clone(),
                            seg,
                            off: o,
                            rty,
                            p,
                            orig,
                        });
                    }
                    let sb =
                        place_reloc(data, o, rty, sv, is_func, p).map_err(|e| format!("{e} (symbol {})", rs.name))?;
                    if sb {
                        img.static_base = Some(OBJECT_STATIC_BASE);
                    }
                    placement.relocs.push(Reloc {
                        p,
                        rty,
                        sv,
                        is_func,
                        orig,
                        width: width as u8,
                        weak,
                    });
                }
            }
        }
        placement.weak_calls.sort();
        placement.weak_targets.sort_unstable();
        placement.weak_targets.dedup();
        let applied = std::mem::take(&mut img.weak_undefined);
        img.weak_unapplied.retain(|n| !applied.contains(n));
        img.weak_undefined = applied;
        img.needs_static_base = !relocatable;
        img.relocatable = relocatable;
        if relocatable {
            img.placement = Some(Box::new(placement));
        }
        if !relocatable {
            // A linked image keeps its relocations with `--emit-relocs`: SB-relative ones give
            // away the static base (value in place = S + A - SB; A is zero more often than not).
            let mut votes: HashMap<u32, u32> = HashMap::new();
            for s in secs.iter().filter(|s| s.relocations()) {
                for i in 0..s.size / 8 {
                    let o = s.offset + i * 8;
                    let (off, info) = (u32le(bytes, o), u32le(bytes, o + 4));
                    let (symi, rty) = ((info >> 8) as usize, info & 0xff);
                    let Some(&sv) = sym_addr.get(symi) else { continue };
                    let value = match rty {
                        9 => img.read(off, 4).map(|d| u32le(d, 0)),
                        87 | 89 => img.read(off, 8).and_then(|d| {
                            let imm = |o: usize| {
                                let (hw1, hw2) = (u16le(d, o), u16le(d, o + 2));
                                (hw1 & 0xf) << 12 | (hw1 >> 10 & 1) << 11 | (hw2 >> 12 & 7) << 8 | (hw2 & 0xff)
                            };
                            // movw immediately followed by the matching movt
                            (u16le(d, 4) & 0xfbf0 == 0xf2c0).then(|| imm(4) << 16 | imm(0))
                        }),
                        _ => None,
                    };
                    if let Some(v) = value {
                        *votes.entry((sv & !1).wrapping_sub(v)).or_default() += 1;
                    }
                }
            }
            let total: u32 = votes.values().sum();
            if let Some((&sb, &n)) = votes.iter().max_by_key(|(sb, n)| (**n, std::cmp::Reverse(**sb)))
                && n * 2 > total
            {
                img.static_base = Some(sb);
            }
        }
        img.lines = debug_lines(bytes, &secs, &sym_addr, relocatable);
        let (units, placed) = debug_units(bytes, &secs, &sym_addr, relocatable);
        img.units = units;
        img.meta = ElfMeta::parse(bytes);
        img.finish();
        img.declared = declared_units(&placed);
        Ok(img)
    }

    /// A raw binary loaded at `base`, with symbols given in `nm` format:
    /// `address [size] type name` per line (hex address and size).
    pub fn from_raw(bytes: &[u8], base: u32, symtab: &str) -> Result<Image, String> {
        let info = crate::inputs::parse_symbols(symtab)?;
        let mut img = crate::inputs::build_image(vec![(base, bytes.to_vec())], &info)?;
        crate::inputs::attach_tags(&mut img, &info.tags)?;
        Ok(img)
    }

    pub(crate) fn finish(&mut self) {
        fn key(s: &Symbol) -> (u32, bool, &str) {
            (s.addr, s.kind != SymKind::Func, &s.name)
        }
        self.symbols.sort_by(|a, b| key(a).cmp(&key(b)));
        // Infer missing sizes up to the next distinct symbol address or the segment end.
        // Walk backwards so aliases share a limit. Even a symbol whose size is known or
        // never inferred (Other) sets the limit for the previous address.
        let mut next = None;
        for group in self.symbols.chunk_by_mut(|s, t| s.addr == t.addr).rev() {
            let a = group[0].addr;
            let limit = next.replace(a);
            let mut missing = group
                .iter_mut()
                .filter(|s| s.size == 0 && s.kind != SymKind::Other)
                .peekable();
            if missing.peek().is_none() {
                continue;
            }
            if let Some(seg) = self
                .segments
                .iter()
                .find(|s| a >= s.addr && a < s.addr + s.data.len() as u32)
            {
                let end = seg.addr + seg.data.len() as u32;
                let size = end.min(limit.unwrap_or(end)) - a;
                for s in missing {
                    s.size = size;
                }
            }
        }
        self.data_ranges.sort();
        self.owners.sort();
        self.owners.dedup();
        for i in 0..self.symbols.len() {
            if self.symbols[i].file.is_none() && self.symbols[i].kind != SymKind::Other {
                self.symbols[i].file = self.owner(self.symbols[i].addr).map(str::to_string);
            }
        }
    }

    /// The unit the image's debug information records as declaring `s`, a function or an
    /// object, if it records one (`lines::Placed`).
    ///
    /// The symbol table of a link-time optimised image has the local symbols of the `-flto`
    /// units after `FILE` symbols without a name (those of the link's partitions, which are
    /// no source file), and the statics the partitions share as global symbols: it names no
    /// file for either.  The debug information of such an image still says which unit
    /// declares what is at an address, as a named `FILE` symbol says for the symbols that
    /// follow it, and is used as that is: to tell which symbol may be which unit's.
    pub(crate) fn declared_unit(&self, s: &Symbol) -> Option<&str> {
        let key = (s.addr, s.kind == SymKind::Func);
        (s.kind != SymKind::Other)
            .then(|| self.declared.get(&key))
            .flatten()
            .map(String::as_str)
    }

    /// The object file that contributed the byte at `addr`, if the image records it.
    pub fn owner(&self, addr: u32) -> Option<&str> {
        let seg = self.segment_at(addr)?;
        let i = self.owners.partition_point(|o| o.0 <= addr);
        let (start, name) = self.owners.get(i.checked_sub(1)?)?;
        (*start >= seg.addr).then_some(name.as_str())
    }

    /// The address ranges [start, end) whose bytes come from an input file that gives the
    /// image no function and no object: as far as the image says (link-map contributions,
    /// ELF `FILE` symbols), a file holding none of the program's code or data, such as
    /// another program's image linked in as one blob (Trezor's application, whose link takes
    /// the kernel's whole image as one input section of `kernel.o`).  Bytes there are no
    /// object of this program's translation units, whatever they hold.  Empty when the image
    /// records no files.
    pub(crate) fn foreign_ranges(&self) -> Vec<(u32, u32)> {
        if self.owners.is_empty() {
            return Vec::new();
        }
        let holders: std::collections::HashSet<&str> = (self.symbols.iter())
            .filter(|s| matches!(s.kind, SymKind::Func | SymKind::Object))
            .filter_map(|s| self.owner(s.addr))
            .collect();
        let mut out: Vec<(u32, u32)> = Vec::new();
        for (i, (start, file)) in self.owners.iter().enumerate() {
            if holders.contains(file.as_str()) {
                continue;
            }
            let Some(seg) = self.segment_at(*start) else { continue };
            let seg_end = seg.addr.saturating_add(seg.data.len() as u32);
            let end = (self.owners.get(i + 1)).map_or(seg_end, |n| n.0.min(seg_end));
            if end > *start {
                out.push((*start, end));
            }
        }
        out
    }

    /// All symbols with this name that are functions (or not), locals included.
    pub fn named(&self, name: &str, func: bool) -> impl Iterator<Item = &Symbol> {
        self.symbols
            .iter()
            .filter(move |s| (s.kind == SymKind::Func) == func && s.name == name)
    }

    pub fn segment_at(&self, addr: u32) -> Option<&Segment> {
        self.segments
            .iter()
            .find(|s| addr >= s.addr && addr - s.addr < s.data.len() as u32)
    }

    /// Bytes at `addr`, if they lie in a loaded segment.
    pub fn read(&self, addr: u32, n: u32) -> Option<&[u8]> {
        let s = self.segment_at(addr)?;
        let o = (addr - s.addr) as usize;
        s.data.get(o..o + n as usize)
    }

    /// Bytes at `addr` if they lie in a read-only segment (their value can be relied upon).
    pub fn read_const(&self, addr: u32, n: u32) -> Option<&[u8]> {
        let s = self.segment_at(addr)?;
        if s.writable {
            return None;
        }
        let o = (addr - s.addr) as usize;
        s.data.get(o..o + n as usize)
    }

    /// The bytes [addr, addr + n) where they are a constant of the literal pool of the
    /// function whose code `pc` is in, in memory that is writable and executable: a function
    /// the linker script places in RAM (`.data`, `.ramfunc`) reads its constants and the
    /// addresses it uses from the words the compiler put after its instructions.  They are
    /// part of the same code object as the instructions, which are read from the image as
    /// well, and are taken on the same terms, which the result names (`verify::RAM_CODE`).
    ///
    /// Only those: the bytes lie wholly inside the extent the symbol table gives the
    /// function `pc` is in, and wholly inside data a `$d` mapping symbol marks there.  Other
    /// bytes of the section (the program's variables, another function's pool) are memory
    /// of unknown contents like any writable memory.  (The data a `$d` marks runs on to the
    /// next code, across the variables that follow the last function: the function's size
    /// is what bounds its pool.)
    pub(crate) fn own_literal(&self, pc: u32, addr: u32, n: u32) -> Option<&[u8]> {
        let s = self.segment_at(addr).filter(|s| s.writable && s.exec)?;
        let end = addr.checked_add(n)?;
        let own = |f: &Symbol| {
            let lo = f.addr & !1;
            f.kind == SymKind::Func && lo <= pc && pc - lo < f.size && lo <= addr && (end - lo) as u64 <= f.size as u64
        };
        if !self.data_ranges.iter().any(|&(a, b)| a <= addr && end <= b) || !self.symbols.iter().any(own) {
            return None;
        }
        let o = (addr - s.addr) as usize;
        s.data.get(o..o + n as usize)
    }

    pub fn func(&self, name: &str) -> Option<&Symbol> {
        self.symbols.iter().find(|s| s.kind == SymKind::Func && s.name == name)
    }

    /// The function symbol at `addr`.  Code may have several names; of a run-time routine
    /// that serves as both `__aeabi_uidiv` and `__aeabi_uidivmod` (one routine that leaves
    /// the quotient and the remainder), the name that promises more is the one to go by:
    /// a caller may be using either result.
    pub fn func_at(&self, addr: u32) -> Option<&Symbol> {
        let mut at = (self.symbols.iter()).filter(|s| s.kind == SymKind::Func && s.addr == addr);
        Some(Self::preferred_func(at.next()?, at))
    }

    /// Select the name used for calls among the function symbols at one address, in
    /// symbol-table order. Once selected, a divmod name wins over every later alias.
    pub(crate) fn preferred_func<'a>(first: &'a Symbol, mut rest: impl Iterator<Item = &'a Symbol>) -> &'a Symbol {
        if first.name.ends_with("divmod") {
            return first;
        }
        rest.find(|s| s.name.starts_with("__aeabi_") && s.name.ends_with("divmod"))
            .unwrap_or(first)
    }

    /// Built for a processor with the 16-bit Thumb instruction set only (ARMv6-M), by the
    /// build attributes.
    pub fn thumb1_only(&self) -> bool {
        matches!(aeabi_attribute(&self.meta.attributes, 6), Some(11 | 12))
    }

    pub fn object(&self, name: &str) -> Option<&Symbol> {
        self.symbols.iter().find(|s| s.kind != SymKind::Func && s.name == name)
    }

    pub fn is_data_in_code(&self, addr: u32) -> bool {
        self.data_ranges.iter().any(|&(a, b)| addr >= a && addr < b)
    }

    /// For an address in an executable segment and outside data in code: the addresses
    /// around it of which that holds as well, `lo..hi`, inside the segment `segment_at`
    /// finds for it and between the data ranges on either side.  (Every address in it
    /// gets the same answers from `segment_at` and `is_data_in_code`: a segment listed
    /// before that one, or a data range, that does not hold the address lies wholly on one
    /// side of it, and the range stops short of it.)  None for any other address.
    pub(crate) fn code_span(&self, addr: u32) -> Option<(u64, u64)> {
        let i = (self.segments.iter()).position(|s| addr >= s.addr && addr - s.addr < s.data.len() as u32)?;
        let s = &self.segments[i];
        if !s.exec {
            return None;
        }
        let at = addr as u64;
        // (The length as `segment_at` reads it.)
        let end = |s: &Segment| s.addr as u64 + (s.data.len() as u32) as u64;
        let (mut lo, mut hi) = (s.addr as u64, end(s));
        let ranges = self.segments[..i]
            .iter()
            .map(|s| (s.addr as u64, end(s)))
            .chain(self.data_ranges.iter().map(|&(a, b)| (a as u64, b as u64)));
        for (a, b) in ranges {
            if a <= at && at < b {
                return None;
            }
            if b <= at {
                lo = lo.max(b);
            } else if a > at {
                hi = hi.min(a);
            }
        }
        Some((lo, hi))
    }

    /// A relocatable object refers to objects defined elsewhere (`extern int x;`) through
    /// undefined symbols, whose kind the object file does not say: the loader gives each one a
    /// small slot with the Thumb bit set, as for a function.  Given the undefined symbols the
    /// source declares as objects, with their sizes when known, this returns the image with each
    /// of them placed in an address range of its own (no Thumb bit, no overlap with any other
    /// symbol) and named in the symbol table, so that the source's object can be bound to it.
    /// Symbols that any branch refers to are left alone.  None when nothing changes.
    pub fn with_extern_objects(&self, objects: &[(&str, Option<u32>)]) -> Option<Image> {
        // Data relocations: absolute words, PC-relative words, MOVW/MOVT pairs.
        let data_reloc = |rty: u32| matches!(rty, 2 | 3 | 38 | 47 | 48);
        let chosen: Vec<(&str, Option<u32>)> = objects
            .iter()
            .copied()
            .filter(|(name, _)| {
                let mut rs = self.undef_relocs.0.iter().filter(|r| r.name == *name).peekable();
                rs.peek().is_some() && rs.all(|r| data_reloc(r.rty))
            })
            .collect();
        if chosen.is_empty() {
            return None;
        }
        let mut img = self.clone();
        let top = |back: &dyn Fn(u32) -> u32| {
            (img.segments.iter())
                .map(|s| back(s.addr) + s.data.len() as u32)
                .chain(img.externals.keys().map(|&a| back(a) + 16))
                .max()
                .unwrap_or(0x10000)
        };
        let mut next = top(&|a| a).next_multiple_of(0x1000) + 0x1000;
        // In the second placement (see `relaid`), each object is moved from where the first
        // one puts it by an amount of its own (never a multiple of 64 KiB).
        let moved = self.placement.as_ref().and_then(|p| p.second.as_ref());
        let mut first = moved.map(|m| top(&|a| m.back(a)).next_multiple_of(0x1000) + 0x1000);
        for (name, size) in chosen {
            // An object of unknown size (`extern char buf[];`) gets a large range.
            let span = size.map_or(0x1_0000, |s| s.next_multiple_of(16).max(16)) + 0x100;
            if let Some(f) = &mut first {
                next += SECOND_SPREAD;
                while next.wrapping_sub(*f) % 0x1_0000 == 0 {
                    next += 16;
                }
                *f += span;
            }
            let addr = next;
            next += span;
            img.externals.retain(|_, n| n != name);
            for r in self.undef_relocs.0.iter().filter(|r| r.name == name) {
                let data = &mut img.segments[r.seg].data;
                data[r.off..r.off + 4].copy_from_slice(&r.orig);
                apply_reloc(data, r.off, r.rty, addr, 0, r.p).ok()?;
            }
            img.symbols.push(Symbol {
                name: name.to_string(),
                addr,
                size: size.unwrap_or(0),
                kind: SymKind::Object,
                global: true,
                file: None,
            });
        }
        Some(img)
    }

    /// Hand-written assembly often defines a routine with a plain global label (`.global f`
    /// and `f:`, without `.type f, %function`): its symbol has no type (`STT_NOTYPE`), and
    /// the routine would not be a function of the image, so a call to it would be followed
    /// into its code as part of the caller instead of being compared as the call the source
    /// makes.  Given the names the source declares as functions, this returns the image with
    /// each untyped global symbol of one of those names taken as a function entry, when:
    ///
    /// * it lies in executable code (an executable segment, outside the data `$d` marks),
    /// * no function symbol is already at its address (that code has its name), and
    /// * some function of the image calls it with a Thumb `bl` (a call that stays in Thumb
    ///   state: the routine is Thumb code, whatever bit 0 of its untyped symbol says).
    ///
    /// This is the reading the toolchain gives the label: the source calls a function of that
    /// name, the linker resolved the call to the label, and the code runs a call there.
    /// Nothing is assumed of the routine that a typed one would not be assumed: the call is
    /// compared as a call (by name and arguments, like a call to a typed routine of the same
    /// sources), and the routine is verified against its own source where there is one.  A
    /// label that is not a routine (a linker-script marker such as `_etext`, a label inside a
    /// routine) is not a `bl` target the source declares as a function, so it is left alone.
    /// Its extent runs to the next symbol that is not an untyped local label (the labels of
    /// the routine's own loops), or to the end of its segment.  None when nothing changes.
    pub fn with_untyped_entries(&self, names: &[&str]) -> Option<Image> {
        let candidates: Vec<usize> = (0..self.symbols.len())
            .filter(|&i| {
                let s = &self.symbols[i];
                s.kind == SymKind::Other
                    && s.global
                    && names.contains(&s.name.as_str())
                    && self.segment_at(s.addr & !1).is_some_and(|g| g.exec && !g.writable)
                    && !self.is_data_in_code(s.addr & !1)
                    && !self
                        .symbols
                        .iter()
                        .any(|f| f.kind == SymKind::Func && f.addr == s.addr & !1)
            })
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let targets = self.bl_targets();
        let chosen: Vec<usize> = candidates
            .into_iter()
            .filter(|&i| targets.binary_search(&(self.symbols[i].addr & !1)).is_ok())
            .collect();
        if chosen.is_empty() {
            return None;
        }
        let mut img = self.clone();
        for i in chosen {
            let a = self.symbols[i].addr & !1;
            let seg_end = self.segment_at(a).map_or(a, |g| g.addr + g.data.len() as u32);
            let next = (self.symbols.iter())
                .filter(|s| s.addr > a && (s.kind != SymKind::Other || s.global))
                .map(|s| s.addr)
                .min()
                .map_or(seg_end, |n| n.min(seg_end));
            let s = &mut img.symbols[i];
            s.kind = SymKind::Func;
            s.addr = a;
            s.size = next - a;
            if s.file.is_none() {
                s.file = self.owner(a).map(str::to_string);
            }
        }
        img.symbols
            .sort_by_key(|s| (s.addr, s.kind != SymKind::Func, s.name.clone()));
        Some(img)
    }

    /// The targets of the Thumb `bl` instructions of the image's functions (each function's
    /// code read from its entry, one instruction after the other, skipping data in code),
    /// sorted.
    fn bl_targets(&self) -> Vec<u32> {
        let mut out = Vec::new();
        for f in self.symbols.iter().filter(|s| s.kind == SymKind::Func && s.size > 0) {
            let Some(seg) = self.segment_at(f.addr).filter(|g| g.exec) else {
                continue;
            };
            let end = f.addr.saturating_add(f.size).min(seg.addr + seg.data.len() as u32);
            let mut pc = f.addr;
            while pc + 2 <= end {
                if let Some(&(_, b)) = self.data_ranges.iter().find(|&&(a, b)| pc >= a && pc < b) {
                    pc = b.next_multiple_of(2);
                    continue;
                }
                let o = (pc - seg.addr) as usize;
                let hw1 = u16le(&seg.data, o);
                if hw1 >> 11 < 0b11101 {
                    pc += 2;
                    continue;
                }
                if pc + 4 > end {
                    break;
                }
                let hw2 = u16le(&seg.data, o + 2);
                if hw1 & 0xf800 == 0xf000 && hw2 & 0xd000 == 0xd000 {
                    let s = hw1 >> 10 & 1;
                    let (j1, j2) = (hw2 >> 13 & 1, hw2 >> 11 & 1);
                    let (i1, i2) = (!(j1 ^ s) & 1, !(j2 ^ s) & 1);
                    let imm = s << 24 | i1 << 23 | i2 << 22 | (hw1 & 0x3ff) << 12 | (hw2 & 0x7ff) << 1;
                    out.push(pc.wrapping_add(4).wrapping_add(sign_extend(imm, 25) as u32));
                }
                pc += 4;
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Take the bytes [lo, hi) of the image to be memory whose contents are not known when a
    /// function is entered: the part of each read-only segment they cover becomes a writable
    /// data segment of its own, as initialised data of an ELF file is.  The bytes are then the
    /// initial value of the memory only (compared with the source's initialisers like other
    /// data), and no proof relies on them.  Returns whether anything changed.
    ///
    /// This only takes away knowledge: a proof that holds for any contents of the range holds
    /// for the image's.  Code in the range is code no more (it is data that may change).
    ///
    /// What the image becomes depends on the bytes that were made unknown, not on the calls
    /// that named them: ranges that overlap or touch, in any order, give the segments that
    /// one call for all their bytes gives.  (Every reader of the image takes a word or an
    /// object to lie in one segment: a segment for each range would put one that lies across
    /// two of them outside the image, issue #240.)
    pub fn set_unknown(&mut self, lo: u32, hi: u32) -> bool {
        let meets = |s: &Segment| {
            !s.writable && (s.addr as u64) < hi as u64 && (lo as u64) < s.addr as u64 + s.data.len() as u64
        };
        if lo >= hi || !self.segments.iter().any(meets) {
            return false;
        }
        let mut out = Vec::with_capacity(self.segments.len() + 2);
        for s in std::mem::take(&mut self.segments) {
            let end = s.addr as u64 + s.data.len() as u64;
            let (a, b) = ((lo as u64).max(s.addr as u64), (hi as u64).min(end));
            if !meets(&s) {
                out.push(s);
                continue;
            }
            let piece = |from: u64, to: u64, rw: bool| Segment {
                name: s.name.clone(),
                addr: from as u32,
                data: s.data[(from - s.addr as u64) as usize..(to - s.addr as u64) as usize].to_vec(),
                writable: rw || s.writable,
                exec: s.exec && !rw,
                load_addr: s.load_addr.map(|l| l + (from as u32 - s.addr)),
            };
            for (from, to, rw) in [(s.addr as u64, a, false), (a, b, true), (b, end, false)] {
                if from < to {
                    out.push(piece(from, to, rw));
                }
            }
            self.cuts.extend(
                [a, b]
                    .into_iter()
                    .filter(|&c| (s.addr as u64) < c && c < end)
                    .map(|c| c as u32),
            );
            self.unknown.push((a as u32, b as u32));
            if s.exec {
                self.unknown_code.push((a as u32, b as u32));
            }
        }
        out.sort_by_key(|s| s.addr);
        self.cuts.sort_unstable();
        self.cuts.dedup();
        // What an earlier call cut off a segment and this one made unknown as well is one
        // run of unknown bytes of that segment: one piece, as one call for both makes it.
        // (Only across a cut made here: two segments the image came with stay two.  The
        // pieces of one segment have its name and are placed and loaded one after the other.
        // The recorded cut is what decides.  The name is compared on top of it, as one more
        // thing that the pieces of one segment share: it can only keep two segments apart,
        // and two that have one name, as two sections may, are not joined for it.)
        self.segments = Vec::with_capacity(out.len());
        for s in out {
            let cut = self.cuts.binary_search(&s.addr).ok();
            match (self.segments.last_mut(), cut) {
                (Some(p), Some(cut))
                    if p.writable
                        && s.writable
                        && !p.exec
                        && !s.exec
                        && p.name == s.name
                        && p.addr as u64 + p.data.len() as u64 == s.addr as u64
                        && p.load_addr.map(|l| l.wrapping_add(p.data.len() as u32)) == s.load_addr =>
                {
                    p.data.extend_from_slice(&s.data);
                    self.cuts.remove(cut);
                }
                _ => self.segments.push(s),
            }
        }
        for ranges in [&mut self.unknown, &mut self.unknown_code] {
            ranges.sort_unstable();
            let mut union: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
            for (lo, hi) in std::mem::take(ranges) {
                match union.last_mut() {
                    Some(last) if lo <= last.1 => last.1 = last.1.max(hi),
                    _ => union.push((lo, hi)),
                }
            }
            *ranges = union;
        }
        // (Relocations name their segment by its index: find it again from the place.)
        for r in &mut self.undef_relocs.0 {
            if let Some(i) =
                (self.segments.iter()).position(|s| r.p >= s.addr && ((r.p - s.addr) as usize) < s.data.len())
            {
                r.off = (r.p - self.segments[i].addr) as usize;
                r.seg = i;
            }
        }
        true
    }

    /// Whether `seg` is bytes that [`Image::set_unknown`] took out of an executable segment:
    /// what the image describes as code, and someone declared to be memory that may change.
    /// They are not code any more and nothing executes them, but they are no less bytes of
    /// the image's code sections: a report counts or lists them as it does on an image that
    /// does not say what is code, where every loaded byte is looked at.
    pub(crate) fn was_code(&self, seg: &Segment) -> bool {
        let end = seg.addr as u64 + seg.data.len() as u64;
        !seg.exec && (self.unknown_code.iter()).any(|&(lo, hi)| lo <= seg.addr && end <= hi as u64)
    }

    /// Whether `seg` is bytes that [`Image::set_unknown`] made writable: bytes of the file,
    /// which someone declared to be memory that may change.  A writable segment that the
    /// image came with is not: it is memory the image describes as RAM, and where nothing
    /// is loaded into it (`.bss`) its bytes are in no file.
    ///
    /// This is what tells the two apart, and not a segment's name.  A name is whatever the
    /// author of the image chose: a section of an ELF file, or an output section of a link
    /// map, may be called `raw` as the loaders here call what nothing describes.
    pub(crate) fn made_unknown(&self, seg: &Segment) -> bool {
        let end = seg.addr as u64 + seg.data.len() as u64;
        let i = self.unknown.partition_point(|r| r.0 <= seg.addr);
        seg.writable && !seg.exec && i.checked_sub(1).is_some_and(|i| end <= self.unknown[i].1 as u64)
    }

    /// Whether a report counts a read of `seg` by a proved path: `seg` is bytes that
    /// [`Image::set_unknown`] made writable, of those a report looks at.  Such bytes are not
    /// compared with anything (their contents may change), but a proved path that reads them
    /// shows them to be data that the code uses, which is what a report says of them.  A
    /// report looks at every loaded byte where the image does not say what is code, and at
    /// what was code where it does ([`Image::was_code`]).
    pub(crate) fn counts_when_read(&self, seg: &Segment) -> bool {
        self.made_unknown(seg) && (self.soft_bounds || self.was_code(seg))
    }

    /// Where the segment that holds `addr` begins in the image as it came: its own address,
    /// or that of the segment [`Image::set_unknown`] cut it from (the pieces of one segment
    /// follow one another under its name, each from a cut).  A report gives the offset of a
    /// byte in its section from there: what was declared unknown before the byte does not
    /// move it.
    ///
    /// The recorded cut is what says that two segments are pieces of one (here, in
    /// [`Image::runs_on`] and in [`Image::read_across_cuts`]).  The name is compared on top
    /// of it, here and in `runs_on`, as one more thing that such pieces share: it can only
    /// keep two segments apart, and never makes one section of two that have one name
    /// without a cut between them.
    pub(crate) fn section_start(&self, addr: u32) -> Option<u32> {
        let mut seg = self.segment_at(addr)?;
        while self.cuts.binary_search(&seg.addr).is_ok()
            && let Some(before) = seg.addr.checked_sub(1).and_then(|a| self.segment_at(a))
            && before.name == seg.name
        {
            seg = before;
        }
        Some(seg.addr)
    }

    /// Whether the byte at `addr` and the one before it are bytes that a report describes
    /// alike: both of one segment of the image as it came (one section, at offsets that
    /// follow one another) and of one kind, code or not.  What a report says of a range of
    /// addresses (its section and the offset in it, whether the image knows it to be code)
    /// it says of every byte, so a range does not extend over a place where this is not so:
    /// from one segment into the next, or from code into bytes that are code no more.
    pub(crate) fn runs_on(&self, addr: u32) -> bool {
        let Some(seg) = self.segment_at(addr) else {
            return false;
        };
        if seg.addr != addr {
            return true;
        }
        let before = addr.checked_sub(1).and_then(|a| self.segment_at(a));
        before.is_some_and(|b| b.exec == seg.exec && b.name == seg.name) && self.cuts.binary_search(&addr).is_ok()
    }

    /// The bytes [addr, addr + n) where one segment of the image as it came holds them all:
    /// those [`Image::read`] gives, also where [`Image::set_unknown`] has cut that segment
    /// since.  For what the bytes are, whatever the code may do with them (the comparison of
    /// an object's initial value: a linker label declared as a word of its own makes the
    /// first four bytes of a larger table writable, and every byte of the table is still its
    /// initial value).  A read during execution is a read of one piece, with its permissions.
    ///
    /// Two segments are put together where the image records that `set_unknown` cut one
    /// segment there, and where they are what the pieces of one segment are: one after the
    /// other in memory and where they are loaded from (checked, not taken from the record,
    /// which a caller that moves a segment leaves behind).  Nothing else says it.  Not the
    /// name: two segments may have one, as two sections of an ELF file may.  Nor the end of
    /// a range of unknown bytes, which is also where the segment it was taken from ends.  An
    /// object that lies across two segments is in neither, with a range declared up to
    /// their boundary as without one: the answer is that of the image as it came.
    pub(crate) fn read_across_cuts(&self, addr: u32, n: u32) -> Option<std::borrow::Cow<'_, [u8]>> {
        use std::borrow::Cow;
        if let Some(bytes) = self.read(addr, n) {
            return Some(Cow::Borrowed(bytes));
        }
        let mut last = self.segment_at(addr)?;
        let mut piece = &last.data[(addr - last.addr) as usize..];
        let mut bytes = Vec::new();
        while piece.len() < n as usize - bytes.len() {
            let at = addr.checked_add((bytes.len() + piece.len()) as u32)?;
            self.cuts.binary_search(&at).ok()?;
            let next = self.segment_at(at)?;
            if next.addr != at || last.load_addr.map(|l| l.wrapping_add(last.data.len() as u32)) != next.load_addr {
                return None;
            }
            bytes.extend_from_slice(piece);
            (last, piece) = (next, &next.data);
        }
        bytes.extend_from_slice(&piece[..n as usize - bytes.len()]);
        Some(Cow::Owned(bytes))
    }
}

/// Value of an integer-valued tag in the file scope of the "aeabi" build attributes.
pub(crate) fn aeabi_attribute(d: &[u8], want: u32) -> Option<u32> {
    fn uleb(d: &[u8], p: &mut usize) -> Option<u32> {
        let (mut v, mut shift) = (0u32, 0);
        loop {
            let b = *d.get(*p)?;
            *p += 1;
            v |= ((b & 0x7f) as u32).checked_shl(shift).unwrap_or(0);
            shift += 7;
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
    }
    fn ntbs(d: &[u8], p: &mut usize) -> Option<()> {
        *p += d.get(*p..)?.iter().position(|&c| c == 0)? + 1;
        Some(())
    }
    if d.first() != Some(&b'A') {
        return None;
    }
    let mut p = 1;
    while p + 4 <= d.len() {
        let len = u32le(d, p) as usize;
        let end = (p + len).min(d.len());
        let mut q = p + 4;
        let vendor_end = q + d.get(q..end)?.iter().position(|&c| c == 0)?;
        let is_aeabi = &d[q..vendor_end] == b"aeabi";
        q = vendor_end + 1;
        while is_aeabi && q + 5 <= end {
            let tag = d[q];
            let sub_end = (q + u32le(d, q + 1) as usize).min(end);
            let mut r = q + 5;
            while tag == 1 && r < sub_end {
                let t = uleb(d, &mut r)?;
                match t {
                    4 | 5 | 65 | 67 => ntbs(d, &mut r)?,
                    32 => {
                        uleb(d, &mut r)?;
                        ntbs(d, &mut r)?;
                    }
                    t if t > 32 && t % 2 == 1 => ntbs(d, &mut r)?,
                    _ => {
                        let v = uleb(d, &mut r)?;
                        if t == want {
                            return Some(v);
                        }
                    }
                }
            }
            if sub_end <= q {
                break;
            }
            q = sub_end;
        }
        if len == 0 {
            break;
        }
        p = end;
    }
    None
}

fn sign_extend(v: u32, bits: u32) -> i32 {
    ((v << (32 - bits)) as i32) >> (32 - bits)
}

/// Apply relocation `rty` (as the file gives it) at offset `o` of `d`, the place being at
/// address `p`, against a symbol whose address is `sv` (with the Thumb bit for a function).
/// True when it is relative to the static base (which is then [`OBJECT_STATIC_BASE`]).
fn place_reloc(d: &mut [u8], o: usize, rty: u32, sv: u32, is_func: bool, p: u32) -> Result<bool, String> {
    let t = if is_func { sv & 1 } else { 0 };
    let s_addr = sv & !t;
    // SB-relative relocations: the symbol's offset from the static base.
    let (rty, s_addr, t, sb) = match rty {
        9 | 87..=89 => (
            match rty {
                9 => 2,
                88 => 48,
                _ => 47,
            },
            s_addr.wrapping_sub(OBJECT_STATIC_BASE),
            0,
            true,
        ),
        _ => (rty, s_addr, t, false),
    };
    apply_reloc(d, o, rty, s_addr, t, p)?;
    Ok(sb)
}

/// One relocation of a relocatable object as cverif applied it.
#[derive(Clone, Debug)]
pub(crate) struct Reloc {
    /// Address of the place (in the placement the image has).
    p: u32,
    /// Its type, as the file gives it.
    rty: u32,
    /// Address of the symbol (with the Thumb bit of a function).
    sv: u32,
    is_func: bool,
    /// The bytes of the place before it was applied.
    orig: [u8; 4],
    width: u8,
    /// It is against an undefined weak symbol: which of `Image::weak_undefined`.
    weak: Option<usize>,
}

/// How cverif placed the sections of a relocatable object, and the relocations it applied.
#[derive(Clone, Debug, Default)]
pub(crate) struct Placement {
    /// The allocated sections, in the order of the file: (address, size, alignment).
    sections: Vec<(u32, u32, u32)>,
    /// Those of them the link may merge with others (`SHF_MERGE`): (address, size, the size
    /// of an entry, whether the entries are strings, `SHF_STRINGS`).  See
    /// [`Image::link_pieces`].
    merge: Vec<(u32, u32, u32, bool)>,
    relocs: Vec<Reloc>,
    /// The branches the file binds to a function symbol it defines weakly, in the order of
    /// their places: (place, as the first placement has it; the symbol).  See
    /// [`Image::weak_call`].
    weak_calls: Vec<(u32, String)>,
    /// Where those branches go as the first placement has the file, in order: the
    /// addresses of the symbols.  See [`Image::weak_target`].
    weak_targets: Vec<u32>,
    /// This is the second placement ([`Image::relaid`]): where it moved what.
    second: Option<Moved>,
}

/// Where the second placement of a relocatable object puts what the first one put where:
/// each piece (a section, or the slot of an undefined symbol) moves as a whole.
#[derive(Clone, Debug, Default)]
pub(crate) struct Moved {
    /// (first address, last address, first address in the second placement), in address
    /// order.  (The last address is included, and the one after it: a symbol may stand at
    /// the end of its section, with the Thumb bit too.)
    units: Vec<(u32, u32, u32)>,
}

impl Moved {
    /// Where the second placement puts `a` of the first.
    pub(crate) fn there(&self, a: u32) -> u32 {
        let i = self.units.partition_point(|u| u.0 <= a);
        match i.checked_sub(1).map(|i| self.units[i]) {
            Some((s, e, b)) if a <= e + 1 => b + (a - s),
            _ => a,
        }
    }

    /// Where the first placement puts `a` of the second.
    pub(crate) fn back(&self, a: u32) -> u32 {
        (self.units.iter())
            .find(|&&(s, e, b)| a >= b && a - b <= e - s + 1)
            .map_or(a, |&(s, _, b)| s + (a - b))
    }
}

/// What a relocatable object leaves to the link about where its bytes are, as far as it
/// bears on whether two addresses of the object are equal: see [`Image::link_pieces`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LinkPieces {
    /// What the link places, each on its own: the allocated sections, and the objects
    /// defined elsewhere that have a place (`with_extern_objects`), as [start, end).
    pieces: Vec<(u32, u32)>,
    /// The entries of the sections whose entries the link may merge (`SHF_MERGE`), by
    /// address: the bytes of each.
    entries: Vec<(u32, Vec<u8>)>,
}

impl LinkPieces {
    /// May the link give the two addresses `x` and `y`, which differ as cverif placed the
    /// object, the same value?  What decides it, where it may.
    ///
    /// The object fixes the distance between two addresses of one section that the link
    /// does not merge: the section is placed as a whole.  Everything else is the link's:
    ///
    /// * two sections it may put one right after the other, so the address one past the
    ///   end of one may be that of the start of another (no two overlap: an address inside
    ///   one is never an address inside another);
    /// * the entries of a section it may merge (the strings of `.rodata.str1.1`, the
    ///   constants of `.rodata.cst8`) it places one by one: equal entries become one, and a
    ///   string that is the end of another becomes its tail (GNU ld and lld do both).  Two
    ///   addresses in two entries may then be one where the bytes allow it: with the
    ///   entries laid over each other so that the two addresses meet, no byte of the one
    ///   differs from the byte of the other at the same place.  (Any overlap the bytes
    ///   allow counts, also one no linker makes.)
    ///
    /// Not told apart: the end of an entry and the start of the entry after it, which are
    /// one address as placed, and which the link may separate.
    pub(crate) fn may_meet(&self, x: u32, y: u32) -> Option<String> {
        let entry = |a: u32| {
            let i = self.entries.partition_point(|e| e.0 <= a).checked_sub(1)?;
            let (start, bytes) = &self.entries[i];
            (((a - start) as usize) < bytes.len()).then_some((i, a - start, &bytes[..]))
        };
        if let (Some((e, i, one)), Some((f, j, other))) = (entry(x), entry(y))
            && e != f
        {
            // `other` starts `i - j` bytes into `one`.
            let d = i as i64 - j as i64;
            let clash = (0..other.len() as i64)
                .any(|k| usize::try_from(d + k).is_ok_and(|at| one.get(at).is_some_and(|&c| c != other[k as usize])));
            let text = |b: &[u8]| {
                let short = &b[..b.len().min(24)];
                format!("\"{}\"", short.strip_suffix(&[0]).unwrap_or(short).escape_ascii())
            };
            return (!clash).then(|| {
                format!(
                    "whether the link merges the constants {} and {} of the object, which it may (their section \
                     is one whose entries the linker merges)",
                    text(one),
                    text(other)
                )
            });
        }
        // An address that is the end of one piece and inside none: where the placement has
        // the next piece start right there, the address is taken for one of that piece (the
        // object's other placement leaves room after every piece, and tells).
        let inside = |a: u32| self.pieces.iter().any(|&(s, e)| s <= a && a < e);
        let end_of = |a: u32| (self.pieces.iter().position(|p| p.1 == a)).filter(|_| !inside(a));
        let start_of = |a: u32| self.pieces.iter().position(|p| p.0 == a);
        let follows = |a: u32, b: u32| matches!((end_of(a), start_of(b)), (Some(p), Some(q)) if p != q);
        (follows(x, y) || follows(y, x)).then(|| {
            "whether the link places one of two sections or objects right after the other, so that the address one \
             past the end of the first is the address of the second (C11 6.5.9p6)"
                .to_string()
        })
    }
}

/// Extra space the second placement puts after each section, and between the slots of
/// undefined symbols.
const SECOND_SPREAD: u32 = 0x110;
/// Where the second placement starts (far from the first, and from the static base).
const SECOND_BASE: u32 = 0x0102_3450;

impl Image {
    /// The same relocatable object with its sections placed elsewhere: each section, and the
    /// slot of each undefined symbol, moved by an amount of its own, and every relocation
    /// applied anew.  None for a linked image (or one that is the second placement already).
    ///
    /// Why this is needed: a relocatable object does not say where its sections will be, and
    /// cverif chooses.  A value of the object that no relocation computes is the same wherever
    /// the linker puts the sections; one that a relocation computes moves with its symbol.  In
    /// one placement, a constant can be equal to a symbol's address by chance (a literal
    /// `0x10038` with no `R_ARM_ABS32` where the source has `&table`, a `bl` with no
    /// `R_ARM_THM_CALL` whose offset happens to reach a function of another section, a
    /// `movw` with no relocation beside a relocated `movt`, a pointer in `.data` with no
    /// relocation): the code would be proved, and be wrong once linked.
    ///
    /// The rule a correct object follows: a value that is an address of something placed by
    /// the linker comes from a relocation against it (or against its section, with the
    /// offset as the addend), unless it is relative to the program counter and both the
    /// place and the target are in one section (the distance between them is fixed: the
    /// assembler resolves it, and no relocation is needed).  Anything absolute, or relative
    /// to the program counter across sections, needs one.
    ///
    /// The check: the object is verified in both placements, and a result is only as good
    /// as the worse of the two (see `verify::verify_with`).  In the second placement every
    /// section and slot moves by its own amount (all different, each at least 64 KiB and
    /// never a multiple of 64 KiB): a value no relocation computes does not move, so if it
    /// stood for an address in the first placement it does not in the second (not even a
    /// half of it, as `movw` or `movt` would have it); a value relative to the program
    /// counter across sections, or computed from a relocation against another section, moves
    /// by the wrong amount; one that a correct relocation computes moves with its target, as
    /// the source's address does.  A value that relocations give in every placement is
    /// compared in each of them like any other.  (What the second placement cannot tell
    /// apart is code that tests where it was placed and behaves well only in these two
    /// placements: the proof in each holds for that placement, and code that reads the
    /// placement differs from the source in others.)
    pub(crate) fn relaid(&self) -> Option<Result<(Image, Moved), String>> {
        let pl = self.placement.as_ref().filter(|p| p.second.is_none())?;
        Some(
            self.relaid_by(pl)
                .ok_or_else(|| "its sections could not be placed a second time".to_string()),
        )
    }

    fn relaid_by(&self, pl: &Placement) -> Option<(Image, Moved)> {
        let mut moved = Moved::default();
        let mut at = SECOND_BASE;
        for &(a, size, align) in &pl.sections {
            let align = align.max(1);
            at = at.next_multiple_of(align);
            // (Never by a multiple of 64 KiB, so that the low half of each address moves
            // too, unless the section must be aligned to that.)
            while at.wrapping_sub(a) % 0x1_0000 == 0 && align < 0x1_0000 {
                at = (at + 1).next_multiple_of(align);
            }
            moved.units.push((a, a + size, at));
            at += size + 16 + SECOND_SPREAD;
        }
        let mut ext: Vec<u32> = self.externals.keys().copied().collect();
        ext.sort_unstable();
        at = at.next_multiple_of(16) + 0x100;
        for a in ext {
            while at.wrapping_sub(a) % 0x1_0000 == 0 {
                at += 16;
            }
            moved.units.push((a, a + 14, at));
            at += 16 + SECOND_SPREAD;
        }
        moved.units.sort_unstable();
        // (Pieces of the first placement are apart: the sections by 16 bytes, and the slots,
        // 16 bytes each, come after them.)
        if moved.units.windows(2).any(|w| w[0].1 + 1 >= w[1].0) {
            return None;
        }
        let mv = |a: u32| moved.there(a);
        let mut img = self.clone();
        for s in &mut img.segments {
            s.addr = moved.there(s.addr);
            s.load_addr = s.load_addr.map(|a| moved.there(a));
        }
        let seg_at = |img: &Image, p: u32| {
            (img.segments.iter()).position(|s| p >= s.addr && ((p - s.addr) as usize) < s.data.len())
        };
        // The bytes of every place as the file has them, then every relocation again.
        for r in pl.relocs.iter().rev() {
            let i = seg_at(&img, moved.there(r.p))?;
            let s = &mut img.segments[i];
            let o = (moved.there(r.p) - s.addr) as usize;
            s.data
                .get_mut(o..o + r.width as usize)?
                .copy_from_slice(&r.orig[..r.width as usize]);
        }
        for r in &pl.relocs {
            let p = moved.there(r.p);
            let i = seg_at(&img, p)?;
            let s = &mut img.segments[i];
            let o = (p - s.addr) as usize;
            if o + r.width as usize > s.data.len() {
                return None;
            }
            // (The address zero of a weak symbol the link leaves undefined, see
            // `weak_cases`, is no place of the object and does not move: `Moved::there`.)
            place_reloc(&mut s.data, o, r.rty, mv(r.sv), r.is_func, p).ok()?;
        }
        for s in &mut img.symbols {
            s.addr = mv(s.addr);
        }
        img.externals = (self.externals.iter())
            .map(|(&a, n)| (moved.there(a), n.clone()))
            .collect();
        // A range of addresses is not moved as a whole: the sections move one by one, each
        // by an amount of its own, so a range that lies across two of them (`--unknown` and
        // `--data` take any range) is no range of this placement.  Each section's share of
        // it is where that section is, and what it names between two sections, which is no
        // byte of the object, is nowhere.  (Moved with its first byte, such a range named
        // here the space after the first of its sections and none of the bytes of the
        // others: they were unknown as the segments have them, and known to these lists.)
        let shares = |lo: u32, hi: u32| {
            (pl.sections.iter()).filter_map(move |&(s, size, _)| {
                let (a, b) = (lo.max(s), hi.min(s + size));
                (a < b).then(|| (mv(a), mv(a) + (b - a)))
            })
        };
        let all = |ranges: &[(u32, u32)]| -> Vec<(u32, u32)> {
            let mut all: Vec<_> = ranges.iter().flat_map(|&(a, b)| shares(a, b)).collect();
            all.sort_unstable();
            all
        };
        img.data_ranges = all(&self.data_ranges);
        img.unknown = all(&self.unknown);
        img.unknown_code = all(&self.unknown_code);
        img.cuts = self.cuts.iter().map(|&c| moved.there(c)).collect();
        img.cuts.sort_unstable();
        // (In the order they were given in: where two overlap, the first says why.)
        img.set_aside = (self.set_aside.iter())
            .flat_map(|(a, b, w)| shares(*a, *b).map(move |(a, b)| (a, b, w.clone())))
            .collect();
        img.owners = (self.owners.iter())
            .map(|(a, n)| (moved.there(*a), n.clone()))
            .collect();
        img.declared = (self.declared.iter())
            .map(|(&(a, func), n)| ((moved.there(a), func), n.clone()))
            .collect();
        img.changing = self.changing.iter().map(|&a| moved.there(a)).collect();
        for t in &mut img.tags {
            t.addr = mv(t.addr);
        }
        img.lines = self.lines.moved(|a| moved.there(a));
        let mut undef = std::mem::take(&mut img.undef_relocs.0);
        for r in &mut undef {
            r.p = moved.there(r.p);
            r.seg = seg_at(&img, r.p)?;
            r.off = (r.p - img.segments[r.seg].addr) as usize;
        }
        img.undef_relocs.0 = undef;
        if let Some(p) = &mut img.placement {
            // Keep the original relocations for direct-call checks in
            // both placements, just like weak_calls. They are applied
            // only once (relaid refuses a second placement).
            p.second = Some(moved.clone());
        }
        img.finish();
        Some((img, moved))
    }

    /// The function symbol the branch instruction at `at` of a relocatable object is bound
    /// to, where the file defines that symbol weakly: what the relocation of the place
    /// says, in either placement of the sections.
    ///
    /// What it is for: the link may put another definition behind a weak symbol, so such a
    /// branch reaches the code the object has there only in a link that keeps it.  Which
    /// branches those are is the relocation's to say and nothing else's: the address the
    /// branch has as the object is placed is the same for a call of `memcpy`, a weak alias
    /// of `my_copy`, and for a call of `my_copy` itself, which no link redirects.
    pub(crate) fn weak_call(&self, at: u32) -> Option<&str> {
        let pl = self.placement.as_ref()?;
        let at = pl.second.as_ref().map_or(at, |m| m.back(at));
        let i = pl.weak_calls.binary_search_by_key(&at, |c| c.0).ok()?;
        Some(&pl.weak_calls[i].1)
    }

    /// A function occupying its entire section, with no interior symbols or aliases.
    fn function_section(&self, entry: u32) -> Option<u32> {
        let s = self.segment_at(entry)?;
        let f = self.func_at(entry)?;
        let end = entry.checked_add(f.size)?;
        (s.exec
            && !s.writable
            && s.addr == entry
            && s.data.len() == f.size as usize
            && f.size != 0
            && self
                .symbols
                .iter()
                .filter(|sym| (entry..end).contains(&sym.addr))
                .count()
                == 1)
            .then_some(f.size)
    }

    /// The named functions with direct branch relocations to a standalone
    /// function. Only for disambiguating erased Rust symbols. A call can
    /// be skipped or repeated, so this says nothing about coverage.
    pub(crate) fn relocated_callers(&self, addr: u32) -> Option<std::collections::BTreeSet<u32>> {
        use crate::thumb::decode::{Cond, Op, decode};
        let pl = self.placement.as_ref()?;
        let size = self.function_section(addr)?;
        let first = pl.second.as_ref().map_or(addr, |m| m.back(addr));
        let mut callers = std::collections::BTreeSet::new();
        for r in &pl.relocs {
            if r.sv.wrapping_sub(first) >= size {
                continue;
            }
            if r.sv != (first | 1) || !r.is_func || r.weak.is_some() {
                return None;
            }
            let pc = pl.second.as_ref().map_or(r.p, |m| m.there(r.p));
            let caller = self.segment_at(pc)?.addr;
            self.function_section(caller)?;
            if caller == addr || self.is_data_in_code(pc) {
                return None;
            }
            // Check the original addend and the applied instruction.
            match (r.rty, r.orig, decode(self.read_const(pc, 4)?, pc, false)?.op) {
                (10, [0xff, 0xf7, 0xfe, 0xff], Op::Bl { target })
                | (30, [0xff, 0xf7, 0xfe, 0xbf], Op::B { cond: Cond::Al, target })
                    if target == addr => {}
                _ => return None,
            }
            callers.insert(caller);
        }
        (!callers.is_empty()).then_some(callers)
    }

    /// One direct Thumb call per referring function, with each function
    /// occupying its own complete section. A reference to any part of the
    /// target section via data, a section symbol or an alias rules this out.
    /// Sites and keys (caller starts) are in the current placement.
    pub(crate) fn isolated_calls(&self, addr: u32) -> Option<HashMap<u32, u32>> {
        use crate::thumb::{
            decode::{Op, decode},
            exec::plain_op,
        };
        let pl = self.placement.as_ref()?;
        let size = self.function_section(addr)?;
        let first = pl.second.as_ref().map_or(addr, |m| m.back(addr));
        let mut calls = HashMap::new();
        for r in &pl.relocs {
            if r.sv.wrapping_sub(first) >= size {
                continue;
            }
            // R_ARM_THM_CALL with the ordinary -4 addend. Check the
            // applied instruction too, including any overlapping patches.
            if r.sv != (first | 1) || !r.is_func || r.rty != 10 || r.orig != [0xff, 0xf7, 0xfe, 0xff] {
                return None;
            }
            let pc = pl.second.as_ref().map_or(r.p, |m| m.there(r.p));
            let caller = self.segment_at(pc)?.addr;
            self.function_section(caller)?;
            if caller == addr
                || calls.insert(caller, pc).is_some()
                || self.is_data_in_code(pc)
                || !matches!(decode(self.read_const(pc, 4)?, pc, false)?.op, Op::Bl {target} if target == addr)
            {
                return None;
            }
            // A covered instruction can be predicated off. Require a
            // straight-line prefix without IT or earlier control transfers.
            let mut at = caller;
            while at < pc {
                let insn = decode(self.read_const(at, 4)?, at, false)?;
                if self.is_data_in_code(at) || !plain_op(&insn.op) {
                    return None;
                }
                at = at.checked_add(u32::from(insn.len))?;
            }
            if at != pc {
                return None;
            }
        }
        (!calls.is_empty()).then_some(calls)
    }

    /// Is `addr` where some branch of a relocatable object goes that the file binds to a
    /// function symbol it defines weakly ([`Image::weak_call`])?  A call that arrives
    /// there is one of those, or one the link leaves where it is (bound to another symbol
    /// of that code, or to none): the instruction that makes it says which.
    pub(crate) fn weak_target(&self, addr: u32) -> bool {
        let Some(pl) = self.placement.as_ref().filter(|pl| !pl.weak_targets.is_empty()) else {
            return false;
        };
        let addr = pl.second.as_ref().map_or(addr, |m| m.back(addr));
        pl.weak_targets.binary_search(&(addr & !1)).is_ok()
    }

    /// The weak function symbols the branches in [lo, hi) are bound to
    /// ([`Image::weak_call`]), each once, in order.
    pub(crate) fn weak_calls_in(&self, lo: u32, hi: u32) -> Vec<&str> {
        let Some(pl) = self.placement.as_ref() else {
            return Vec::new();
        };
        let here = |p: u32| pl.second.as_ref().map_or(p, |m| m.there(p));
        let mut names: Vec<&str> = (pl.weak_calls.iter())
            .filter(|c| (lo..hi).contains(&here(c.0)))
            .map(|c| c.1.as_str())
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// Every branch [`Image::weak_call`] knows, as the file has them (the places of the
    /// first placement): what a key of the proof cache says of them.
    pub(crate) fn weak_calls(&self) -> &[(u32, String)] {
        self.placement.as_ref().map_or(&[], |pl| &pl.weak_calls)
    }

    /// Of a relocatable object: what the link places on its own, as this image has it (in
    /// either placement of its sections).  None for a linked image, whose addresses are
    /// fixed.  See [`LinkPieces::may_meet`].
    pub(crate) fn link_pieces(&self) -> Option<LinkPieces> {
        let pl = self.placement.as_ref()?;
        let there = |a: u32| pl.second.as_ref().map_or(a, |m| m.there(a));
        let mut pieces: Vec<(u32, u32)> = (pl.sections.iter())
            .filter(|s| s.1 > 0)
            .map(|&(a, size, _)| (there(a), there(a) + size))
            .collect();
        let placed = |a: u32, pieces: &[(u32, u32)]| pieces.iter().any(|p| p.0 <= a && a < p.1);
        for s in &self.symbols {
            if s.kind == SymKind::Object && s.size > 0 && !placed(s.addr, &pieces) {
                pieces.push((s.addr, s.addr.saturating_add(s.size)));
            }
        }
        pieces.sort_unstable();
        pieces.dedup();
        let mut entries: Vec<(u32, Vec<u8>)> = Vec::new();
        for &(a, size, entsize, strings) in &pl.merge {
            let (a, unit) = (there(a), entsize.max(1) as usize);
            let Some(data) = self.read(a, size) else { continue };
            let mut from = 0;
            while from < data.len() {
                // An entry: one record, or the records of a string up to the one that is
                // all zero (what is left without one, as it is).
                let mut to = (from + unit).min(data.len());
                while strings && to < data.len() && data[to - unit..to].iter().any(|&b| b != 0) {
                    to = (to + unit).min(data.len());
                }
                entries.push((a + from as u32, data[from..to].to_vec()));
                from = to;
            }
        }
        entries.sort_unstable();
        Some(LinkPieces { pieces, entries })
    }

    /// The same relocatable object as the other links may have it: one image for each way
    /// of leaving some of its undefined weak symbols undefined.  None for a linked image,
    /// for an object that refers to no such symbol, and for one of these images itself.
    ///
    /// Why this is needed: an object refers to a symbol it binds weakly and does not define
    /// (`extern int x __attribute__((weak));`) through relocations, like any other
    /// undefined symbol, but the link need not find a definition.  Where nothing defines
    /// the symbol its address is zero, and the code tests it (`if (&x)`, `if (hook)
    /// hook();`).  The loader gives every undefined symbol a slot, at an address that is
    /// not zero: that is the object as a link that defines the symbol has it, and what the
    /// code does for the address zero is never run.  The symbol table says which undefined
    /// symbols are weak; which of them the link defines, nothing says.  So the object is
    /// verified for each choice (`verify::verify_with`): as loaded, with all of them
    /// defined, and as each image returned here has it, with some of them at address zero
    /// (`weak_null`).  A result is as good as the worst of them.
    ///
    /// What a link does with a relocation against a symbol it leaves undefined (measured,
    /// GNU ld 2.47 and lld 20; ELF for the Arm Architecture, "weak references"):
    ///
    /// * an absolute one (`R_ARM_ABS32`, `R_ARM_TARGET1`, `R_ARM_THM_MOVW_ABS_NC`,
    ///   `R_ARM_THM_MOVT_ABS`) is applied for the address zero, with no Thumb bit: so here;
    /// * a branch (`R_ARM_THM_CALL`, `R_ARM_THM_JUMP24` and the shorter ones) is the
    ///   linker's choice: GNU ld makes the instruction a `nop.w`, lld a branch to the next
    ///   instruction, which for a `bl` changes `lr`.  It is left as the loader applied it,
    ///   a branch to the symbol's slot, which is a call of that name: no source makes one
    ///   where the function's address is null (`CEnv::null_funcs`: the call is undefined
    ///   there), so machine code that runs the branch where the source's behaviour is
    ///   defined differs from it, whatever the linker made of the instruction;
    /// * any other (relative to the place or to the static base) is not modelled: an
    ///   error, and the object is not proved.
    ///
    /// The cases are two for each symbol, so an object that refers to more than
    /// [`MAX_WEAK_UNDEFINED`] of them is not verified for all: an error too.
    ///
    /// Which symbols: those something depends on.  The object's bytes depend on a symbol
    /// through a relocation that applies its address, and what the object is verified
    /// against through a branch to it (a call no source makes where the function is
    /// undefined): `weak_undefined`.  A symbol the table binds weakly that no such
    /// relocation names (`weak_unapplied`) leaves the object the same bytes in every link,
    /// so it makes cases only where the other side takes its address from the table:
    /// `bound` says of a symbol whether it does (the source's function or object of that
    /// symbol, whose address is the loader's slot or, left undefined, null:
    /// `CEnv::null_funcs`).  Of any other, each case would be the same image verified
    /// against the same source again.
    pub(crate) fn weak_cases(&self, bound: &dyn Fn(&str) -> bool) -> Result<Vec<Image>, String> {
        let Some(pl) = self.placement.as_ref().filter(|p| p.second.is_none()) else {
            return Ok(Vec::new());
        };
        let names: Vec<&String> = (self.weak_undefined.iter())
            .chain(self.weak_unapplied.iter().filter(|n| bound(n)))
            .collect();
        let n = names.len();
        if n == 0 || !self.weak_null.is_empty() {
            return Ok(Vec::new());
        }
        if n > MAX_WEAK_UNDEFINED {
            let some: Vec<&str> = names[..MAX_WEAK_UNDEFINED].iter().map(|n| n.as_str()).collect();
            return Err(format!(
                "it refers to {n} undefined weak symbols (`{}`...), each of which the link may leave at \
                 address zero: verified for at most {MAX_WEAK_UNDEFINED}",
                some.join("`, `")
            ));
        }
        (1..1usize << n)
            .map(|mask| self.weak_left_undefined(pl, mask, &names))
            .collect()
    }

    /// The object as a link that defines none of `names` has it: those of its undefined weak
    /// symbols at address zero (see `weak_cases`), and the object itself where it refers to
    /// none of them.  For two objects compared with each other, which the same link must
    /// leave the same symbols (`bindiff::compare`).
    pub(crate) fn weak_left(&self, names: &[String]) -> Result<Image, String> {
        let mask = (self.weak_undefined.iter().enumerate())
            .filter(|(_, n)| names.contains(n))
            .fold(0usize, |m, (w, _)| m | 1 << w);
        let all: Vec<&String> = self.weak_undefined.iter().collect();
        match self.placement.as_ref().filter(|p| p.second.is_none()) {
            Some(pl) if mask != 0 && self.weak_null.is_empty() => self.weak_left_undefined(pl, mask, &all),
            _ => Ok(self.clone()),
        }
    }

    /// The object with the undefined weak symbols of `mask` (bit `i`: `names[i]`) at
    /// address zero: see `weak_cases`.  `names`: `weak_undefined`, which the relocations
    /// count in, then any others of the symbol table.
    fn weak_left_undefined(&self, pl: &Placement, mask: usize, names: &[&String]) -> Result<Image, String> {
        let left = |r: &Reloc| r.weak.filter(|w| mask >> w & 1 == 1);
        let absolute = |rty: u32| matches!(rty, 2 | 38 | 47 | 48);
        let mut img = self.clone();
        let mut relocs = pl.relocs.clone();
        for k in 0..relocs.len() {
            let r = relocs[k].clone();
            let Some(w) = left(&r) else { continue };
            let name = names[w];
            match r.rty {
                // (The branches, left as they are.)
                10 | 30 | 51 | 102 | 103 => continue,
                rty if absolute(rty) => {}
                other => {
                    return Err(format!(
                        "a relocation of type {other} against the undefined weak symbol `{name}` is not modelled \
                         where the link leaves the symbol undefined"
                    ));
                }
            }
            // The bytes of the place as the file has them, and the relocation again for the
            // address zero.  (No other relocation shares them: each is applied to the bytes
            // of the file.)
            let (from, to) = (r.p as u64, r.p as u64 + r.width as u64);
            let shared =
                |o: &Reloc| (o.p as u64) < to && from < o.p as u64 + o.width as u64 && !matches!(o.rty, 0 | 40);
            if relocs.iter().enumerate().any(|(j, o)| j != k && shared(o)) {
                return Err(format!(
                    "two relocations share the place of one against the undefined weak symbol `{name}`"
                ));
            }
            let lost = || format!("a relocation against the undefined weak symbol `{name}` is outside its section");
            let i = (img.segments.iter())
                .position(|s| r.p >= s.addr && ((r.p - s.addr) as usize) < s.data.len())
                .ok_or_else(lost)?;
            let s = &mut img.segments[i];
            let o = (r.p - s.addr) as usize;
            (s.data.get_mut(o..o + r.width as usize).ok_or_else(lost)?).copy_from_slice(&r.orig[..r.width as usize]);
            place_reloc(&mut s.data, o, r.rty, 0, false, r.p)?;
            (relocs[k].sv, relocs[k].is_func) = (0, false);
        }
        img.weak_null = (names.iter().enumerate())
            .filter(|(w, _)| mask >> w & 1 == 1)
            .map(|(_, n)| (*n).clone())
            .collect();
        // (No place of such a symbol is left for `with_extern_objects` to give an object's
        // address to: the object is nowhere.)
        let null = &img.weak_null;
        img.undef_relocs
            .0
            .retain(|u| !(absolute(u.rty) && null.contains(&u.name)));
        if let Some(p) = &mut img.placement {
            p.relocs = relocs;
        }
        Ok(img)
    }
}

/// The most undefined weak symbols a relocatable object may refer to and still be verified
/// for every way a link may leave them undefined (`Image::weak_cases`: two for each).
pub(crate) const MAX_WEAK_UNDEFINED: usize = 4;

fn apply_reloc(d: &mut [u8], o: usize, rty: u32, s: u32, t: u32, p: u32) -> Result<(), String> {
    let rd16 = |d: &[u8], o: usize| u16::from_le_bytes([d[o], d[o + 1]]) as u32;
    let wr16 = |d: &mut [u8], o: usize, v: u32| d[o..o + 2].copy_from_slice(&(v as u16).to_le_bytes());
    let rd32 = |d: &[u8], o: usize| u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
    match rty {
        0 | 40 => {} // R_ARM_NONE, R_ARM_V4BX
        2 | 38 => {
            // R_ARM_ABS32, R_ARM_TARGET1
            let v = rd32(d, o).wrapping_add(s) | t;
            d[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        3 => {
            // R_ARM_REL32
            let v = (rd32(d, o).wrapping_add(s) | t).wrapping_sub(p);
            d[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        42 => {
            // R_ARM_PREL31
            let a = sign_extend(rd32(d, o) & 0x7fff_ffff, 31) as u32;
            let v = (a.wrapping_add(s) | t).wrapping_sub(p);
            let w = (rd32(d, o) & 0x8000_0000) | (v & 0x7fff_ffff);
            d[o..o + 4].copy_from_slice(&w.to_le_bytes());
        }
        10 | 30 => {
            // R_ARM_THM_CALL, R_ARM_THM_JUMP24
            let (hw1, hw2) = (rd16(d, o), rd16(d, o + 2));
            let sgn = hw1 >> 10 & 1;
            let (j1, j2) = (hw2 >> 13 & 1, hw2 >> 11 & 1);
            let (i1, i2) = (!(j1 ^ sgn) & 1, !(j2 ^ sgn) & 1);
            let imm = sgn << 24 | i1 << 23 | i2 << 22 | (hw1 & 0x3ff) << 12 | (hw2 & 0x7ff) << 1;
            let a = sign_extend(imm, 25) as u32;
            let v = a.wrapping_add(s).wrapping_sub(p);
            let sv = v as i32;
            if !(-(1 << 24)..(1 << 24)).contains(&sv) {
                return Err("branch relocation out of range".into());
            }
            let sgn = v >> 24 & 1;
            let (i1, i2) = (v >> 23 & 1, v >> 22 & 1);
            let (j1, j2) = (!(i1 ^ sgn) & 1, !(i2 ^ sgn) & 1);
            wr16(d, o, (hw1 & 0xf800) | sgn << 10 | (v >> 12 & 0x3ff));
            wr16(d, o + 2, (hw2 & 0xd000) | j1 << 13 | j2 << 11 | (v >> 1 & 0x7ff));
        }
        102 | 103 => {
            // R_ARM_THM_JUMP11, R_ARM_THM_JUMP8: the 16-bit branches.
            let bits = if rty == 102 { 11 } else { 8 };
            let hw = rd16(d, o);
            let mask = (1u32 << bits) - 1;
            let a = sign_extend((hw & mask) << 1, bits + 1) as u32;
            let v = a.wrapping_add(s).wrapping_sub(p);
            if !(-(1 << bits)..(1 << bits)).contains(&(v as i32)) {
                return Err("short branch relocation out of range".into());
            }
            wr16(d, o, (hw & !mask) | (v >> 1 & mask));
        }
        51 => {
            // R_ARM_THM_JUMP19
            let (hw1, hw2) = (rd16(d, o), rd16(d, o + 2));
            let sgn = hw1 >> 10 & 1;
            let (j1, j2) = (hw2 >> 13 & 1, hw2 >> 11 & 1);
            let imm = sgn << 20 | j2 << 19 | j1 << 18 | (hw1 & 0x3f) << 12 | (hw2 & 0x7ff) << 1;
            let a = sign_extend(imm, 21) as u32;
            let v = a.wrapping_add(s).wrapping_sub(p);
            if !(-(1 << 20)..(1 << 20)).contains(&(v as i32)) {
                return Err("conditional branch relocation out of range".into());
            }
            wr16(d, o, (hw1 & 0xfbc0) | (v >> 20 & 1) << 10 | (v >> 12 & 0x3f));
            wr16(
                d,
                o + 2,
                (hw2 & 0xd000) | (v >> 18 & 1) << 13 | (v >> 19 & 1) << 11 | (v >> 1 & 0x7ff),
            );
        }
        47 | 48 => {
            // R_ARM_THM_MOVW_ABS_NC, R_ARM_THM_MOVT_ABS
            let (hw1, hw2) = (rd16(d, o), rd16(d, o + 2));
            let imm = (hw1 & 0xf) << 12 | (hw1 >> 10 & 1) << 11 | (hw2 >> 12 & 7) << 8 | (hw2 & 0xff);
            let a = sign_extend(imm, 16) as u32;
            let x = a.wrapping_add(s) | t;
            let v = if rty == 47 { x & 0xffff } else { x >> 16 };
            wr16(d, o, (hw1 & 0xfbf0) | (v >> 11 & 1) << 10 | (v >> 12 & 0xf));
            wr16(d, o + 2, (hw2 & 0x8f00) | (v >> 8 & 7) << 12 | (v & 0xff));
        }
        other => return Err(format!("unsupported relocation type {other}")),
    }
    Ok(())
}

/// What a relocation refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RelocTarget {
    Code,
    ReadOnlyData,
    WritableData,
    Undefined,
    Other,
}

/// One relocation of a relocatable object, reduced to what build identification needs.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RelocInfo {
    /// ARM ELF relocation type (R_ARM_*).
    pub rtype: u32,
    /// The relocated place is in an executable section.
    pub in_code: bool,
    pub target: RelocTarget,
    /// Name of the symbol referred to (empty for section symbols).
    pub symbol: String,
}

/// ELF metadata collected independently of the loader proper.  Everything here is a
/// *claim* recorded by the toolchain or an incidental property of the file; nothing in
/// the equivalence proof depends on it.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct ElfMeta {
    /// The file is an ELF file (false for raw binaries: all other fields are empty).
    pub present: bool,
    pub relocatable: bool,
    pub e_flags: u32,
    /// Raw contents of `.ARM.attributes`.
    pub attributes: Vec<u8>,
    /// Every section: (name, type, flags, size).
    pub sections: Vec<(String, u32, u32, u32)>,
    pub relocs: Vec<RelocInfo>,
    /// Names of undefined symbols.
    pub undefined: Vec<String>,
    /// Names of the functions a relocatable file defines weakly: the linker may put another
    /// object's definition in their place.
    pub weak_funcs: Vec<String>,
    /// Producer strings found in debug info or `.comment` (`clang version ...`, `GNU C17 ...`).
    pub producers: Vec<String>,
    /// A recorded command line (`.GCC.command.line`, from `-frecord-command-line`).
    pub command_line: Option<String>,
}

impl ElfMeta {
    /// Parse the metadata of a 32-bit little-endian ELF file; never fails (returns what it could read).
    pub fn parse(b: &[u8]) -> ElfMeta {
        let mut m = ElfMeta::default();
        if b.len() < 52 || !b.starts_with(b"\x7fELF") || b[4] != 1 || b[5] != 1 {
            return m;
        }
        m.present = true;
        m.relocatable = u16le(b, 16) == 1;
        m.e_flags = u32le(b, 36);
        let (shoff, shentsize, shnum, shstrndx) = (
            u32le(b, 32) as usize,
            u16le(b, 46) as usize,
            u16le(b, 48) as usize,
            u16le(b, 50) as usize,
        );
        if shoff == 0 || shentsize < 40 || shoff.saturating_add(shnum * shentsize) > b.len() {
            return m;
        }
        // (name offset, type, flags, offset, size, link, info)
        let hdr = |i: usize| {
            let o = shoff + i * shentsize;
            (
                u32le(b, o) as usize,
                u32le(b, o + 4),
                u32le(b, o + 8),
                u32le(b, o + 16) as usize,
                u32le(b, o + 20) as usize,
                u32le(b, o + 24) as usize,
                u32le(b, o + 28) as usize,
            )
        };
        let data = |i: usize| -> &[u8] {
            let h = hdr(i);
            if h.1 == 8 || h.3.saturating_add(h.4) > b.len() {
                &[]
            } else {
                &b[h.3..h.3 + h.4]
            }
        };
        let stroff = if shstrndx < shnum { hdr(shstrndx).3 } else { 0 };
        let names: Vec<String> = (0..shnum).map(|i| cstr(b, stroff + hdr(i).0)).collect();
        for (i, name) in names.iter().enumerate() {
            let h = hdr(i);
            m.sections.push((name.clone(), h.1, h.2, h.4 as u32));
            let d = data(i);
            match names[i].as_str() {
                ".ARM.attributes" => m.attributes = d.to_vec(),
                ".GCC.command.line" => {
                    let parts: Vec<String> = d
                        .split(|&c| c == 0)
                        .filter(|p| !p.is_empty())
                        .map(|p| String::from_utf8_lossy(p).into_owned())
                        .collect();
                    m.command_line = Some(parts.join(" "));
                }
                ".debug_str" | ".debug_info" | ".debug_line_str" | ".comment" => {
                    for pat in [&b"clang version"[..], b"GNU C", b"GNU GIMPLE", b"GCC: "] {
                        let mut from = 0;
                        while let Some(p) = d[from..].windows(pat.len()).position(|w| w == pat) {
                            let at = from + p;
                            // Only at the start of a string (debug_info may embed it after a form byte).
                            if at == 0 || d[at - 1] == 0 || name == ".debug_info" {
                                let s = cstr(d, at);
                                if !m.producers.contains(&s) {
                                    m.producers.push(s);
                                }
                            }
                            from = at + pat.len();
                        }
                    }
                }
                _ => {}
            }
        }
        // Symbols and relocations.
        let Some(symtab) = (0..shnum).find(|&i| hdr(i).1 == 2) else {
            return m;
        };
        let st = data(symtab);
        let sym_str = hdr(hdr(symtab).5.min(shnum - 1)).3;
        // (name, section index, type)
        let syms: Vec<(String, usize, u8)> = (0..st.len() / 16)
            .map(|i| {
                let o = i * 16;
                (
                    cstr(b, sym_str + u32le(st, o) as usize),
                    u16le(st, o + 14) as usize,
                    st[o + 12] & 0xf,
                )
            })
            .collect();
        for (i, (name, shndx, ty)) in syms.iter().enumerate() {
            if i != 0 && *shndx == 0 && *ty != 3 && !name.is_empty() {
                m.undefined.push(name.clone());
            }
            if m.relocatable && *shndx != 0 && *ty == 2 && st[i * 16 + 12] >> 4 == 2 {
                m.weak_funcs.push(name.clone());
            }
        }
        if !m.relocatable {
            return m;
        }
        for i in 0..shnum {
            let h = hdr(i);
            // (Relocations: not an allocated section that only has their type, see
            // `Section::relocations`.)
            if h.1 != 9 || h.2 & SHF_ALLOC != 0 || h.6 >= shnum || hdr(h.6).2 & SHF_ALLOC == 0 {
                continue;
            }
            let in_code = hdr(h.6).2 & SHF_EXEC != 0;
            let d = data(i);
            for r in 0..d.len() / 8 {
                let info = u32le(d, r * 8 + 4);
                let Some((name, shndx, _)) = syms.get((info >> 8) as usize) else {
                    continue;
                };
                let target = if *shndx == 0 {
                    RelocTarget::Undefined
                } else if *shndx >= shnum {
                    RelocTarget::Other
                } else {
                    let f = hdr(*shndx).2;
                    if f & SHF_EXEC != 0 {
                        RelocTarget::Code
                    } else if f & SHF_WRITE != 0 {
                        RelocTarget::WritableData
                    } else if f & SHF_ALLOC != 0 {
                        RelocTarget::ReadOnlyData
                    } else {
                        RelocTarget::Other
                    }
                };
                m.relocs.push(RelocInfo {
                    rtype: info & 0xff,
                    in_code,
                    target,
                    symbol: name.clone(),
                });
            }
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inferred_sizes_stop_at_the_next_distinct_symbol_or_segment_end() {
        let segment = |addr, size| Segment {
            addr,
            name: String::new(),
            data: vec![0; size],
            writable: false,
            exec: true,
            load_addr: None,
        };
        let symbol = |addr, kind, size| Symbol {
            name: String::new(),
            addr,
            kind,
            size,
            global: false,
            file: None,
        };
        let mut image = Image {
            segments: vec![segment(0x1000, 16), segment(0x1020, 16), segment(0x1020, 32)],
            symbols: vec![
                symbol(0x1020, SymKind::Object, 0), // last address, first containing segment
                symbol(0x1000, SymKind::Object, 0),
                symbol(0x1004, SymKind::Func, 7), // explicit size, even beyond the next symbol
                symbol(0x1006, SymKind::Func, 0),
                symbol(0x1008, SymKind::Other, 0), // bounds the previous symbol, keeps zero
                symbol(0x1000, SymKind::Func, 0),
                symbol(0x100c, SymKind::Func, 0),   // next symbol is beyond the segment
                symbol(0x1018, SymKind::Object, 0), // outside every segment
            ],
            ..Default::default()
        };
        image.finish();
        let sizes: Vec<_> = image.symbols.iter().map(|s| s.size).collect();
        assert_eq!(sizes, [4, 4, 7, 2, 0, 4, 0, 16]);
    }

    /// `code_span` answers for every address in its span what `segment_at` and
    /// `is_data_in_code` answer, on images of overlapping segments and data ranges.
    #[test]
    fn code_span_agrees_with_the_checks_it_stands_for() {
        let mut x = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        for _ in 0..300 {
            let mut img = Image::default();
            for i in 0..1 + next(4) {
                img.segments.push(Segment {
                    name: format!("s{i}"),
                    addr: next(200) as u32,
                    data: vec![0; next(120) as usize],
                    writable: false,
                    exec: next(4) != 0,
                    load_addr: None,
                });
            }
            for _ in 0..next(6) {
                let a = next(300) as u32;
                img.data_ranges.push((a, a + next(20) as u32));
            }
            let ok = |a: u32| img.segment_at(a).is_some_and(|s| s.exec) && !img.is_data_in_code(a);
            for a in 0..320u32 {
                match img.code_span(a) {
                    Some((lo, hi)) => {
                        assert!(ok(a) && lo <= a as u64 && (a as u64) < hi, "{a}");
                        assert!((lo..hi).all(|b| ok(b as u32)), "{a}: {lo}..{hi}");
                    }
                    None => assert!(!ok(a), "{a}"),
                }
            }
        }
    }

    /// `read_across_cuts` gives of an image with bytes made unknown what `read` gives of the
    /// image as it came: the bytes where one segment held them all, and nothing where none
    /// did, whatever was made unknown since.  The segments here touch.  Some have the name
    /// of the one before them and are loaded right after it too, as two sections of a file
    /// may be: the bytes of two of them are not read as one run for that, with a range that
    /// ends where they meet as without one.  (Taken for a piece of the segment before it,
    /// by its name and for beginning at an end of a range, the second of two gave an object
    /// that lies across them an initial value to compare, which the image does not hold.)
    #[test]
    fn what_was_cut_is_read_whole_and_nothing_else_is() {
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        };
        // (name, address, size, executable, writable, where it is loaded from)
        type Part = (&'static str, u32, u8, bool, bool, Option<u32>);
        let parts: [Part; 8] = [
            (".rodata", 0x100, 16, false, false, None),
            (".rodata", 0x110, 12, false, false, None),
            (".text", 0x11c, 20, true, false, None),
            (".text", 0x130, 8, true, false, None),
            (".rodata", 0x138, 8, false, false, Some(0x900)),
            (".rodata", 0x140, 8, false, false, Some(0x908)),
            (".data", 0x148, 8, false, true, Some(0x910)),
            (".rodata", 0x160, 8, false, false, None),
        ];
        let mut base = Image::default();
        for (i, &(name, addr, size, exec, writable, load)) in parts.iter().enumerate() {
            let bytes = (0..size).map(|k| (i as u8 + 1).wrapping_mul(37).wrapping_add(k));
            let mut s = Segment::new(name, addr, bytes.collect());
            (s.exec, s.writable, s.load_addr) = (exec, writable, load);
            base.segments.push(s);
        }
        let edges: Vec<u32> = (parts.iter()).flat_map(|p| [p.1, p.1 + p.2 as u32]).collect();
        let mut joined = 0;
        for _ in 0..300 {
            let mut image = base.clone();
            let mut ranges = Vec::new();
            for _ in 0..next(5) {
                // (As often as not at the ends of the segments.)
                let mut place = || match next(2) {
                    0 => edges[next(edges.len() as u64) as usize],
                    _ => 0xf8 + next(0x78) as u32,
                };
                let (a, b) = (place(), place());
                image.set_unknown(a.min(b), a.max(b));
                ranges.push((a.min(b), a.max(b)));
            }
            for a in 0xf8..0x170u32 {
                for n in 1..=36u32 {
                    let got = image.read_across_cuts(a, n);
                    assert_eq!(got.as_deref(), base.read(a, n), "{ranges:x?}: {n} bytes at {a:#x}");
                    joined += matches!(got, Some(std::borrow::Cow::Owned(_))) as u32;
                }
            }
        }
        assert!(joined > 1000, "bytes are read across cuts: {joined}");
        // The pieces of one segment are loaded one after the other: one that says it is
        // loaded from elsewhere is not the rest of the one before it.
        let mut image = base.clone();
        assert!(image.set_unknown(0x138, 0x13c));
        assert_eq!(image.read_across_cuts(0x138, 8).as_deref(), base.read(0x138, 8));
        let rest = image.segments.iter_mut().find(|s| s.addr == 0x13c).unwrap();
        assert_eq!(rest.load_addr, Some(0x904));
        rest.load_addr = None;
        assert_eq!(image.read_across_cuts(0x138, 8), None);
        assert_eq!(image.read_across_cuts(0x13c, 4).as_deref(), base.read(0x13c, 4));
    }

    /// A relocatable ELF object with the sections given, each as (name, flags, contents)
    /// and aligned to 4, and nothing else: no symbol and no relocation.
    fn object(sections: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut names = vec![0u8];
        let mut name = |n: &str| {
            let at = names.len() as u32;
            names.extend_from_slice(n.as_bytes());
            names.push(0);
            at
        };
        // (name, type, flags, offset, size) of each section header after the null one.
        let mut headers: Vec<[u32; 5]> = Vec::new();
        let mut file = vec![0u8; 52];
        for (n, flags, data) in sections {
            file.resize(file.len().next_multiple_of(4), 0);
            headers.push([name(n), SHT_PROGBITS, *flags, file.len() as u32, data.len() as u32]);
            file.extend_from_slice(data);
        }
        let strings = name(".shstrtab");
        headers.push([strings, 3, 0, file.len() as u32, names.len() as u32]);
        file.extend_from_slice(&names);
        file.resize(file.len().next_multiple_of(4), 0);
        let shoff = file.len() as u32;
        file.extend_from_slice(&[0; 40]);
        for h in &headers {
            // (name, type, flags, address, offset, size, link, info, alignment, entry size)
            for v in [h[0], h[1], h[2], 0, h[3], h[4], 0, 0, 4, 0] {
                file.extend_from_slice(&v.to_le_bytes());
            }
        }
        file[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
        file[16..18].copy_from_slice(&1u16.to_le_bytes()); // ET_REL
        file[18..20].copy_from_slice(&40u16.to_le_bytes()); // EM_ARM
        file[20..24].copy_from_slice(&1u32.to_le_bytes());
        file[32..36].copy_from_slice(&shoff.to_le_bytes());
        file[40..42].copy_from_slice(&52u16.to_le_bytes());
        file[46..48].copy_from_slice(&40u16.to_le_bytes());
        file[48..50].copy_from_slice(&(headers.len() as u16 + 1).to_le_bytes());
        file[50..52].copy_from_slice(&(headers.len() as u16).to_le_bytes());
        file
    }

    #[test]
    fn erased_generic_symbols_need_disjoint_complete_sets_of_relocated_callers() {
        const CODE: u32 = SHF_ALLOC | SHF_EXEC;
        let mut image = Image::from_elf(&object(&[
            (".text.wide", CODE, &[0xff, 0xf7, 0xfe, 0xbf]),
            (".text.small", CODE, &[0xff, 0xf7, 0xfe, 0xff, 0x70, 0x47]),
            (".text.one", CODE, &[0x70, 0x47]),
            (".text.two", CODE, &[0x70, 0x47]),
        ]))
        .unwrap();
        for (i, name) in [
            "wide",
            "small",
            "_ZN3app2id17h0123456789abcdefE",
            "_ZN3app2id17hfedcba9876543210E",
        ]
        .into_iter()
        .enumerate()
        {
            let seg = &image.segments[i];
            image.symbols.push(Symbol {
                name: name.into(),
                addr: seg.addr,
                size: seg.data.len() as u32,
                kind: SymKind::Func,
                global: i < 2,
                file: None,
            });
        }
        for (i, j, rty) in [(0, 3, 30), (1, 2, 10)] {
            let sv = image.segments[j].addr | 1;
            let seg = &mut image.segments[i];
            let orig = seg.data[..4].try_into().unwrap();
            place_reloc(&mut seg.data, 0, rty, sv, true, seg.addr).unwrap();
            image.placement.as_mut().unwrap().relocs.push(Reloc {
                p: seg.addr,
                rty,
                sv,
                is_func: true,
                orig,
                width: 4,
                weak: None,
            });
        }
        let source = "fn id<T>(x:T)->T { x }
            #[no_mangle] pub fn wide(x:u32)->u32 { id(x) }
            #[no_mangle] pub fn small(x:u16)->u16 { id(x) }";
        let p = crate::rust::parse_text("app.rs", source).unwrap();
        let bind = |im: &Image| crate::rust::symbols::roots(&p, im).addr;
        let (moved, _) = image.relaid().unwrap().unwrap();
        for im in [&image, &moved] {
            let found = bind(im);
            assert_eq!(
                found["app::id::<u32>"],
                Some(im.func("_ZN3app2id17hfedcba9876543210E").unwrap().addr)
            );
            assert_eq!(
                found["app::id::<u16>"],
                Some(im.func("_ZN3app2id17h0123456789abcdefE").unwrap().addr)
            );
            // A tail branch is not an unconditional call for a retry.
            assert!(im.isolated_calls(found["app::id::<u32>"].unwrap()).is_none());
        }
        let shared = source.replace("u32 { id(x)", "u32 { let _ = id(1u16); id(x)");
        let shared = crate::rust::parse_text("app.rs", &shared).unwrap();
        assert!(crate::rust::symbols::roots(&shared, &image).addr.is_empty());
        let mut indirect = image.clone();
        indirect.placement.as_mut().unwrap().relocs[0].rty = 2;
        assert!(bind(&indirect).is_empty());
        let mut incomplete = image.clone();
        incomplete.placement.as_mut().unwrap().relocs.pop();
        assert!(bind(&incomplete).is_empty());
        image.meta.weak_funcs.push("small".into());
        assert!(bind(&image).is_empty());

        // Even disjoint callers cannot distinguish a generic in a module
        // from an item nested in a value of the same name.
        image.meta.weak_funcs.clear();
        for s in &mut image.symbols {
            s.name = s.name.replace("3app2id", "3app5tools2id");
        }
        let module = "mod tools { pub fn id<T>(x:T)->T { x } }
            #[no_mangle] pub fn wide(x:u32)->u32 { tools::id(x) }
            #[no_mangle] pub fn small(x:u16)->u16 { tools::id(x) }";
        let found = |src| {
            let p = crate::rust::parse_text("app.rs", src).unwrap();
            crate::rust::symbols::roots(&p, &image).addr
        };
        assert_eq!(found(module).len(), 2);
        let ambiguous = format!("{module} fn tools() {{ fn id<T>(x:T)->T {{ x }} }}");
        assert!(found(&ambiguous).is_empty());
    }

    #[test]
    fn only_unconditional_isolated_calls_survive_both_placements() {
        const CODE: u32 = SHF_ALLOC | SHF_EXEC;
        let mut image = Image::from_elf(&object(&[
            (".text.read", CODE, &[0, 0xbf, 0xff, 0xf7, 0xfe, 0xff, 0x70, 0x47]),
            (".text.aux", CODE, &[1, 0x30, 0x70, 0x47]),
            (".rodata", SHF_ALLOC, &[0; 4]),
        ]))
        .unwrap();
        let caller = image.segments[0].addr;
        let helper = image.segments[1].addr;
        for (addr, size, name) in [(caller, 8, "read"), (helper, 4, "aux")] {
            image.symbols.push(Symbol {
                addr,
                size,
                name: name.into(),
                global: addr == caller,
                kind: SymKind::Func,
                file: None,
            });
        }
        let site = Reloc {
            p: caller + 2,
            rty: 10,
            sv: helper | 1,
            is_func: true,
            orig: [0xff, 0xf7, 0xfe, 0xff],
            width: 4,
            weak: None,
        };
        place_reloc(&mut image.segments[0].data, 2, 10, site.sv, true, site.p).unwrap();
        image.placement.as_mut().unwrap().relocs.push(site.clone());
        let check = |im: &Image, pass| {
            assert_eq!(im.isolated_calls(helper).is_some(), pass);
            let (other, moved) = im.relaid().unwrap().unwrap();
            assert_eq!(other.isolated_calls(moved.there(helper)).is_some(), pass);
        };
        check(&image, true);
        let mut escaped = image.clone();
        escaped.placement.as_mut().unwrap().relocs.push(Reloc {
            p: image.segments[2].addr,
            rty: 2,
            orig: [0; 4],
            ..site
        });
        check(&escaped, false);
        let mut alias = image.clone();
        alias.symbols.push(Symbol {
            addr: helper + 1,
            size: 0,
            name: "alias".into(),
            global: true,
            kind: SymKind::Other,
            file: None,
        });
        check(&alias, false);
        // IT EQ instead of NOP. Coverage alone cannot establish execution.
        image.segments[0].data[0] = 8;
        check(&image, false);
    }

    /// What an image says of the byte at `a`, for the comparison of two placements: whether
    /// it is in a segment and what that segment is (writable, executable, code that was
    /// made unknown, bytes that were made unknown), whether the lists of `set_unknown` have
    /// it, whether it is where a segment was cut, and why it is set aside.
    type Said = (Option<(bool, bool, bool, bool)>, bool, bool, bool, Option<String>);

    fn said(image: &Image, a: u32) -> Said {
        let within = |ranges: &[(u32, u32)]| ranges.iter().any(|r| r.0 <= a && a < r.1);
        let aside = image.set_aside.iter().find(|r| r.0 <= a && a < r.1);
        (
            (image.segment_at(a)).map(|s| (s.writable, s.exec, image.was_code(s), image.made_unknown(s))),
            within(&image.unknown),
            within(&image.unknown_code),
            image.cuts.contains(&a),
            aside.map(|r| r.2.clone()),
        )
    }

    /// The second placement of a relocatable object says of each byte what the first says
    /// of it, also for a range that lies across two sections: the segments are moved one
    /// by one, and the lists that `set_unknown` and the declarations keep (the bytes made
    /// unknown, those that were code, the cuts, the ranges set aside with their reasons)
    /// name the same bytes after the move.  A range moved as a whole with its first byte
    /// left its share of the second section behind: those bytes were unknown as segments
    /// and known to the lists.  And one range across two sections gives what a range for
    /// each of them gives.
    #[test]
    fn a_range_across_sections_is_moved_section_by_section() {
        const CODE: u32 = SHF_ALLOC | SHF_EXEC;
        let bytes: Vec<u8> = (0..40u8).map(|i| i.wrapping_mul(7).wrapping_add(3)).collect();
        let file = object(&[
            (".text", CODE, &bytes[..32]),
            (".second", CODE, &bytes[4..28]),
            (".third", CODE, &bytes[8..40]),
            (".data", SHF_ALLOC | SHF_WRITE, &bytes[..8]),
        ]);
        let base = Image::from_elf(&file).expect("a relocatable object");
        assert!(base.relocatable && base.segments.len() == 4, "{:?}", base.segments);
        let at: Vec<u32> = base.segments.iter().map(|s| s.addr).collect();
        let end = |i: usize| at[i] + base.segments[i].data.len() as u32;
        assert!(end(0) < at[1] && end(1) < at[2] && end(2) < at[3], "{at:x?}");
        // (An image with these ranges declared: unknown, and set aside for a reason each.)
        let declared = |ranges: &[(u32, u32, &str)]| -> Image {
            let mut image = base.clone();
            for &(lo, hi, why) in ranges {
                // (Nothing changes where an earlier range has made all of it unknown.)
                image.set_unknown(lo, hi);
                image.set_aside.push((lo, hi, why.to_string()));
            }
            image
        };
        // Every byte of the first placement, and those between its sections.
        let all = at[0] - 8..end(3) + 8;
        // (The ranges of a case, each with its reason: across sections, then one in each.)
        type Ranges<'a> = &'a [(u32, u32, &'a str)];
        let cases: [(Ranges, Ranges); 3] = [
            // From the middle of the first section to the middle of the second.
            (
                &[(at[0] + 20, at[1] + 8, "one")],
                &[(at[0] + 20, end(0), "one"), (at[1], at[1] + 8, "one")],
            ),
            // From between two sections, across the whole of the second, into the third,
            // with a range of another reason inside the first.
            (
                &[(at[0] + 4, at[0] + 12, "two"), (end(0) + 4, at[2] + 6, "one")],
                &[
                    (at[0] + 4, at[0] + 12, "two"),
                    (at[1], end(1), "one"),
                    (at[2], at[2] + 6, "one"),
                ],
            ),
            // Two ranges across the same sections that overlap, each for its reason.
            (
                &[(at[0] + 28, at[1] + 4, "one"), (at[0] + 30, at[1] + 10, "two")],
                &[
                    (at[0] + 28, end(0), "one"),
                    (at[1], at[1] + 4, "one"),
                    (at[0] + 30, end(0), "two"),
                    (at[1], at[1] + 10, "two"),
                ],
            ),
        ];
        for (across, each) in cases {
            let first = declared(across);
            let (second, moved) = first.relaid().expect("an object").expect("placed again");
            assert_eq!(second.segments.len(), first.segments.len());
            for (s, t) in first.segments.iter().zip(&second.segments) {
                assert_eq!(
                    (moved.there(s.addr), s.data.len(), s.writable, s.exec),
                    (t.addr, t.data.len(), t.writable, t.exec),
                    "{across:x?}"
                );
            }
            let mut unknown = 0;
            for a in all.clone() {
                let here = said(&first, a);
                if here.0.is_none() {
                    continue;
                }
                assert_eq!(said(&second, moved.there(a)), here, "{across:x?}: {a:#x}");
                // (The segments and the list agree: a byte is in the list where its segment
                // is one that `set_unknown` made, in each placement.)
                let made = base.segment_at(a).is_some_and(|s| !s.writable) && here.0.is_some_and(|s| s.0);
                assert_eq!(here.1, made, "{across:x?}: {a:#x}");
                assert_eq!(here.0.map(|s| s.3), Some(made), "{across:x?}: {a:#x}");
                unknown += made as u32;
            }
            assert!(unknown > 0, "{across:x?}");
            // Each section is read whole across what was cut out of it, where each placement
            // has it, and no further.  (The bytes of the file: it has no relocation.)
            for s in &base.segments {
                let (n, there) = (s.data.len() as u32, moved.there(s.addr));
                let whole = Some(&s.data[..]);
                assert_eq!(first.read_across_cuts(s.addr, n).as_deref(), whole, "{across:x?}");
                assert_eq!(second.read_across_cuts(there, n).as_deref(), whole, "{across:x?}");
                assert_eq!(second.read_across_cuts(there, n + 1), None, "{across:x?}");
            }
            // Nothing else is named in the second placement: its lists hold as many bytes
            // of its segments as those of the first hold of the first's.
            let held = |image: &Image, ranges: &[(u32, u32)]| -> usize {
                let bytes = ranges.iter().flat_map(|r| r.0..r.1);
                bytes.filter(|&a| image.segment_at(a).is_some()).count()
            };
            let aside = |image: &Image| -> Vec<(u32, u32)> { image.set_aside.iter().map(|r| (r.0, r.1)).collect() };
            assert_eq!(
                held(&second, &second.unknown),
                held(&first, &first.unknown),
                "{across:x?}"
            );
            assert_eq!(
                held(&second, &aside(&second)),
                held(&first, &aside(&first)),
                "{across:x?}"
            );
            assert!(
                second.unknown.windows(2).all(|w| w[0].1 < w[1].0),
                "{:x?}",
                second.unknown
            );
            // One range for each section: the same second placement, byte for byte.
            let (other, there) = declared(each).relaid().expect("an object").expect("placed again");
            assert_eq!(there.units, moved.units);
            for a in all.clone().map(|a| moved.there(a)) {
                assert_eq!(said(&second, a), said(&other, a), "{across:x?}: {a:#x}");
            }
            assert_eq!(second.cuts, other.cuts, "{across:x?}");
            assert_eq!(second.unknown_code, other.unknown_code, "{across:x?}");
        }
    }

    /// What the debug information records of an address is the unit of the function or of
    /// the object there, not of both, and not of a symbol that is neither; two units
    /// recorded at one address, or one at address zero, say nothing.
    #[test]
    fn debug_records_say_the_unit_of_a_function_or_an_object() {
        let sym = |name: &str, addr, kind| Symbol {
            name: name.to_string(),
            addr,
            size: 4,
            kind,
            global: false,
            file: Some(String::new()),
        };
        let placed = |addr, func, unit: &str| crate::lines::Placed {
            addr,
            func,
            unit: unit.to_string(),
        };
        let image = Image {
            declared: declared_units(&[
                placed(0x100, false, "src/b.c"),
                placed(0x104, false, "src/a.c"),
                placed(0x10c, false, "src/a.c"),
                placed(0x10c, false, "src/b.c"),
                placed(0x201, true, "src/a.c"),
                placed(0, false, "src/a.c"),
            ]),
            ..Default::default()
        };
        let unit = |name: &str, addr, kind| image.declared_unit(&sym(name, addr, kind));
        assert_eq!(unit("count.lto_priv.0", 0x100, SymKind::Object), Some("src/b.c"));
        assert_eq!(unit("count.lto_priv.1", 0x104, SymKind::Object), Some("src/a.c"));
        assert_eq!(unit("_end", 0x104, SymKind::Other), None);
        assert_eq!(unit("twice", 0x10c, SymKind::Object), None);
        assert_eq!(unit("helper", 0x200, SymKind::Func), Some("src/a.c"));
        assert_eq!(unit("table", 0x200, SymKind::Object), None);
        assert_eq!(unit("unrecorded", 0x110, SymKind::Object), None);
        assert_eq!(unit("discarded", 0, SymKind::Object), None);
    }

    /// A linked ELF image of one section of code at 0x8000 and the global symbols given,
    /// each as (name, value, size, type, section index: 1 the code's, 0xfff1 none, an
    /// absolute symbol).
    fn linked(symbols: &[(&str, u32, u32, u8, u16)]) -> Vec<u8> {
        let mut strings = vec![0u8];
        let mut table = vec![0u8; 16];
        for (name, value, size, ty, section) in symbols {
            table.extend_from_slice(&(strings.len() as u32).to_le_bytes());
            table.extend_from_slice(&value.to_le_bytes());
            table.extend_from_slice(&size.to_le_bytes());
            table.extend_from_slice(&[0x10 | ty, 0]);
            table.extend_from_slice(&section.to_le_bytes());
            strings.extend_from_slice(name.as_bytes());
            strings.push(0);
        }
        let names = b"\0.text\0.symtab\0.strtab\0.shstrtab\0";
        // bx lr, nop
        let code = [0x70, 0x47, 0x00, 0xbf];
        let mut file = vec![0u8; 52];
        let at = |file: &mut Vec<u8>, data: &[u8]| {
            let o = file.len() as u32;
            file.extend_from_slice(data);
            file.resize(file.len().next_multiple_of(4), 0);
            (o, data.len() as u32)
        };
        let (text, symtab, strtab, shstrtab) = (
            at(&mut file, &code),
            at(&mut file, &table),
            at(&mut file, &strings),
            at(&mut file, names),
        );
        let shoff = file.len() as u32;
        // (name, type, flags, address, offset, size, link, info, alignment, entry size)
        let headers = [
            [0; 10],
            [
                1,
                SHT_PROGBITS,
                SHF_ALLOC | SHF_EXEC,
                0x8000,
                text.0,
                text.1,
                0,
                0,
                2,
                0,
            ],
            [7, SHT_SYMTAB, 0, 0, symtab.0, symtab.1, 3, 1, 4, 16],
            [15, 3, 0, 0, strtab.0, strtab.1, 0, 0, 1, 0],
            [23, 3, 0, 0, shstrtab.0, shstrtab.1, 0, 0, 1, 0],
        ];
        for v in headers.iter().flatten() {
            file.extend_from_slice(&v.to_le_bytes());
        }
        file[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
        file[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
        file[18..20].copy_from_slice(&40u16.to_le_bytes()); // EM_ARM
        file[20..24].copy_from_slice(&1u32.to_le_bytes());
        file[24..28].copy_from_slice(&0x8001u32.to_le_bytes());
        file[32..36].copy_from_slice(&shoff.to_le_bytes());
        file[40..42].copy_from_slice(&52u16.to_le_bytes());
        file[42..44].copy_from_slice(&32u16.to_le_bytes());
        file[46..48].copy_from_slice(&40u16.to_le_bytes());
        file[48..50].copy_from_slice(&5u16.to_le_bytes());
        file[50..52].copy_from_slice(&4u16.to_le_bytes());
        file
    }

    /// A symbol a linker script defines is in no section: an absolute symbol.  GNU ld gives
    /// it no type, or the type of the definition it replaces where an object file defines
    /// the name too (`__stack_chk_guard = 0x2001fff8;` beside `uint32_t __stack_chk_guard;`
    /// gives an absolute symbol typed as an object, of the object's size).  Both are the
    /// same thing, an address with no object the image describes there, and both are kept as
    /// that: the one typed as an object was dropped, and an image whose stack protector's
    /// guard was one was taken to have no guard.  An absolute symbol typed as a function is
    /// a function of another image, and one of another type (a file's name) is none.
    #[test]
    fn an_absolute_symbol_is_kept_whatever_type_the_linker_gave_it() {
        let bytes = linked(&[
            ("code", 0x8001, 4, 2, 1),
            ("untyped", 0x2001_fff8, 0, 0, 0xfff1),
            ("typed", 0x2001_fff0, 4, 1, 0xfff1),
            ("elsewhere", 0x1000_0001, 0, 2, 0xfff1),
            ("unit.c", 0, 0, 4, 0xfff1),
        ]);
        let image = Image::from_elf(&bytes).expect("a linked image");
        assert_eq!(image.func("code").map(|s| (s.addr, s.size)), Some((0x8000, 4)));
        for (name, addr) in [("untyped", 0x2001_fff8), ("typed", 0x2001_fff0)] {
            let s = image.object(name).unwrap_or_else(|| panic!("no {name}"));
            assert_eq!(
                (s.addr, s.size, s.kind, s.global),
                (addr, 0, SymKind::Other, true),
                "{name}"
            );
            assert!(image.segment_at(s.addr).is_none(), "{name} is in no section");
        }
        assert!(image.object("elsewhere").is_none() && image.func("elsewhere").is_none());
        assert_eq!(image.externals.get(&0x1000_0000).map(String::as_str), Some("elsewhere"));
        assert!(image.symbols.iter().all(|s| s.name != "unit.c"));
    }
}
