//! Machine-code mutation testing of the verifier.
//!
//! A mutant is a compiled object with a few bytes of one function changed.  The verifier is
//! run on (mutant, original source).  A mutant *survives* when the function is still reported
//! proved and the changed bytes are still counted as covered by proofs; survivors are then
//! examined with the independent interpreter of `armsim`, running the original and the mutated
//! function side by side on concrete inputs: if those runs differ observably the verifier
//! vouched for code that does not behave like the source.

#![allow(
    dead_code,
    clippy::needless_range_loop,
    clippy::manual_range_contains,
    clippy::manual_is_multiple_of,
    clippy::too_many_arguments,
    clippy::type_complexity
)]

use super::armsim::{self, Bus, Cpu};
use cverif::c::ast::{Program, Type};
use cverif::image::{Image, SymKind};
use cverif::verify::{ByteState, Options, Status, verify};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

// ----- ELF section table (to patch file bytes behind an image address) --------------------------

fn u16le(b: &[u8], o: usize) -> usize {
    u16::from_le_bytes([b[o], b[o + 1]]) as usize
}

fn u32le(b: &[u8], o: usize) -> usize {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as usize
}

/// (name, file offset, size) of every section that has file contents.
pub fn sections(elf: &[u8]) -> Vec<(String, usize, usize)> {
    let (shoff, shentsize, shnum, shstrndx) = (u32le(elf, 32), u16le(elf, 46), u16le(elf, 48), u16le(elf, 50));
    let hdr = |i: usize| shoff + i * shentsize;
    let strtab = u32le(elf, hdr(shstrndx) + 16);
    (0..shnum)
        .filter(|&i| u32le(elf, hdr(i) + 4) == 1)
        .map(|i| {
            let name_off = strtab + u32le(elf, hdr(i));
            let end = elf[name_off..].iter().position(|&c| c == 0).unwrap();
            let name = String::from_utf8_lossy(&elf[name_off..name_off + end]).into_owned();
            (name, u32le(elf, hdr(i) + 16), u32le(elf, hdr(i) + 20))
        })
        .collect()
}

/// File offset of the byte the image shows at `addr`.
pub fn file_offset(image: &Image, secs: &[(String, usize, usize)], addr: u32) -> Option<usize> {
    let seg = image.segment_at(addr)?;
    let mut it = secs.iter().filter(|s| s.0 == seg.name && s.2 == seg.data.len());
    let s = it.next()?;
    if it.next().is_some() {
        return None;
    }
    Some(s.1 + (addr - seg.addr) as usize)
}

// ----- mutants ----------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Site {
    pub func: String,
    pub addr: u32,
    pub off: usize,
    /// 2 or 4 bytes.
    pub len: u8,
    /// A literal-pool or table entry rather than an instruction.
    pub data: bool,
}

#[derive(Clone, Debug)]
pub struct Mutant {
    pub func: String,
    pub what: String,
    /// Image addresses of the changed bytes.
    pub addrs: Vec<u32>,
    /// (file offset, new byte)
    pub patch: Vec<(usize, u8)>,
}

/// Instructions and in-code data of the named functions.
pub fn sites(image: &Image, elf: &[u8], funcs: &[String]) -> Vec<Site> {
    let secs = sections(elf);
    let mut out = Vec::new();
    for s in image
        .symbols
        .iter()
        .filter(|s| s.kind == SymKind::Func && s.size > 0 && funcs.contains(&s.name))
    {
        let end = s.addr + s.size;
        let mut a = s.addr;
        while a + 2 <= end {
            let Some(off) = file_offset(image, &secs, a) else { break };
            let data = image.is_data_in_code(a);
            let hw1 = u16le(elf, off);
            let len = if !data && hw1 >> 11 >= 0b11101 && a + 4 <= end {
                4
            } else {
                2
            };
            out.push(Site {
                func: s.name.clone(),
                addr: a,
                off,
                len,
                data,
            });
            a += len as u32;
        }
    }
    out
}

/// Every single-bit flip, replacement by NOP and exchange with the next instruction.
pub fn mutants(elf: &[u8], sites: &[Site]) -> Vec<Mutant> {
    let mut out = Vec::new();
    for (i, s) in sites.iter().enumerate() {
        let addrs: Vec<u32> = (0..s.len as u32).map(|k| s.addr + k).collect();
        for bit in 0..s.len as usize * 8 {
            let o = s.off + bit / 8;
            out.push(Mutant {
                func: s.func.clone(),
                what: format!(
                    "{:#x}: flip bit {bit} of {}",
                    s.addr,
                    if s.data { "data" } else { "instruction" }
                ),
                addrs: vec![s.addr + (bit / 8) as u32],
                patch: vec![(o, elf[o] ^ 1 << (bit % 8))],
            });
        }
        if s.data {
            continue;
        }
        let nop: &[u8] = if s.len == 2 {
            &[0x00, 0xbf]
        } else {
            &[0xaf, 0xf3, 0x00, 0x80]
        };
        if elf[s.off..s.off + s.len as usize] != *nop {
            out.push(Mutant {
                func: s.func.clone(),
                what: format!("{:#x}: replace by nop", s.addr),
                addrs: addrs.clone(),
                patch: nop.iter().enumerate().map(|(k, &b)| (s.off + k, b)).collect(),
            });
        }
        if let Some(n) = sites.get(i + 1)
            && !n.data
            && n.func == s.func
            && n.addr == s.addr + s.len as u32
        {
            let (a, b) = (&elf[s.off..s.off + s.len as usize], &elf[n.off..n.off + n.len as usize]);
            if a != b {
                let swapped: Vec<u8> = b.iter().chain(a.iter()).copied().collect();
                out.push(Mutant {
                    func: s.func.clone(),
                    what: format!("{:#x}: exchange with the next instruction", s.addr),
                    addrs: (0..(s.len + n.len) as u32).map(|k| s.addr + k).collect(),
                    patch: swapped.iter().enumerate().map(|(k, &b)| (s.off + k, b)).collect(),
                });
            }
        }
    }
    out
}

/// Relocations of the mutated functions retargeted to other symbols the same section refers to
/// (a call to another function, the address of another object).
pub fn reloc_mutants(image: &Image, elf: &[u8], sites: &[Site]) -> Vec<Mutant> {
    let (shoff, shentsize, shnum) = (u32le(elf, 32), u16le(elf, 46), u16le(elf, 48));
    let hdr = |i: usize| shoff + i * shentsize;
    let names = sections(elf);
    let mut out = Vec::new();
    for i in (0..shnum).filter(|&i| u32le(elf, hdr(i) + 4) == 9) {
        let target = u32le(elf, hdr(i) + 28);
        if target >= shnum {
            continue;
        }
        let (toff, tsize) = (u32le(elf, hdr(target) + 16), u32le(elf, hdr(target) + 20));
        let Some(name) = names.iter().find(|n| n.1 == toff && n.2 == tsize).map(|n| &n.0) else {
            continue;
        };
        let mut segs = image
            .segments
            .iter()
            .filter(|g| &g.name == name && g.data.len() == tsize);
        let (Some(seg), None) = (segs.next(), segs.next()) else {
            continue;
        };
        let (off, n) = (u32le(elf, hdr(i) + 16), u32le(elf, hdr(i) + 20) / 8);
        let entries: Vec<(usize, u32, usize)> = (0..n)
            .map(|k| {
                (
                    off + 8 * k,
                    seg.addr + u32le(elf, off + 8 * k) as u32,
                    u32le(elf, off + 8 * k + 4) >> 8,
                )
            })
            .collect();
        let mut symbols: Vec<usize> = entries.iter().map(|e| e.2).collect();
        symbols.sort_unstable();
        symbols.dedup();
        for &(at, addr, sym) in &entries {
            let Some(site) = sites.iter().find(|t| t.addr <= addr && addr < t.addr + t.len as u32) else {
                continue;
            };
            let start = symbols.iter().position(|&x| x == sym).unwrap_or(0);
            for k in 1..=symbols.len().saturating_sub(1).min(3) {
                let other = symbols[(start + k) % symbols.len()];
                out.push(Mutant {
                    func: site.func.clone(),
                    what: format!("{addr:#x}: relocation retargeted from symbol {sym} to symbol {other}"),
                    addrs: (0..site.len as u32).map(|b| site.addr + b).collect(),
                    patch: (0..3).map(|b| (at + 5 + b, (other >> (8 * b)) as u8)).collect(),
                });
            }
        }
    }
    out
}

pub fn apply(elf: &[u8], m: &Mutant) -> Vec<u8> {
    let mut v = elf.to_vec();
    for &(o, b) in &m.patch {
        v[o] = b;
    }
    v
}

// ----- the verifier's verdict -------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Reported as different from the source.
    Killed,
    /// Not reported as different, but not vouched for either (the reason).
    NotVouched(String),
    /// Still proved, with the changed bytes counted as covered.  `bounded`: only up to the
    /// exploration bound, which the report says.
    Survived { bounded: bool },
    /// The verifier crashed.
    Panicked(String),
}

pub fn options(func: &str) -> Options {
    {
        let mut built = Options::default();
        built.only = vec![func.to_string()];
        built.time_limit = Duration::from_secs(20);
        built.work_limit = 30_000;
        built.max_terms = 2_000_000;
        built.jobs = 1;
        built.check_solver = std::env::var_os("CVERIF_CHECK_SAT").is_some();
        built
    }
}

fn covered(r: &cverif::verify::Report, addr: u32) -> bool {
    r.bin_ranges
        .iter()
        .any(|b| b.state == ByteState::Proved && b.start <= addr && addr < b.end)
}

pub fn judge(prog: &Program, elf: &[u8], m: &Mutant) -> Verdict {
    let image = match Image::from_elf(elf) {
        Ok(i) => i,
        Err(e) => return Verdict::NotVouched(format!("rejected by the loader: {e}")),
    };
    let r = verify(prog, &image, &options(&m.func));
    if r.has_mismatch() {
        return Verdict::Killed;
    }
    let Some(f) = r.funcs.iter().find(|f| f.name == m.func) else {
        return Verdict::NotVouched("function not verified".into());
    };
    match &f.status {
        Status::Proved | Status::Bounded(_) => {
            if m.addrs.iter().all(|&a| covered(&r, a)) {
                Verdict::Survived {
                    bounded: f.status != Status::Proved,
                }
            } else {
                Verdict::NotVouched("changed bytes no longer covered".into())
            }
        }
        s => Verdict::NotVouched(s.label().to_lowercase()),
    }
}

// ----- independent concrete comparison ----------------------------------------------------------

/// Calling-convention footprint of a function: words passed in registers and on the stack,
/// words of the result in r0/r1.
#[derive(Clone, Debug)]
pub struct Sig {
    pub reg_words: u32,
    pub stack_words: u32,
    pub ret_words: u32,
    /// Argument words narrower than a register, which the caller extends: (word, bits, signed).
    pub narrow: Vec<(u32, u32, bool)>,
    /// Declared as never returning.
    pub noreturn: bool,
    /// Pointer parameters: (word, size of the object pointed to).
    pub pointers: Vec<(u32, u32)>,
    /// Floating-point parameters: (word, is double).
    pub floats: Vec<(u32, bool)>,
    /// The result is an integer narrower than a word (conversions to it can overflow).
    pub ret_narrow: bool,
    /// A result narrower than a word, which the callee extends: (bits, signed).
    pub ret_fit: Option<(u32, bool)>,
    /// Bits of r0 that carry the result (a small structure may have padding).
    pub ret_mask: u32,
}

impl Sig {
    fn unknown(ret_words: u32) -> Sig {
        Sig {
            reg_words: 4,
            stack_words: 0,
            ret_words,
            narrow: Vec::new(),
            noreturn: false,
            pointers: Vec::new(),
            floats: Vec::new(),
            ret_narrow: false,
            ret_fit: None,
            ret_mask: !0,
        }
    }
}

pub fn signatures(prog: &Program) -> HashMap<String, Sig> {
    let mut out = HashMap::new();
    for f in &prog.funcs {
        let mut ncrn = 0u32;
        let mut narrow = Vec::new();
        let (mut pointers, mut floats) = (Vec::new(), Vec::new());
        for &p in &f.ty.params {
            let size = prog.size_of(p).unwrap_or(4);
            let wide = matches!(prog.ty(p), Type::Int { size: 8, .. } | Type::Float { size: 8 });
            if wide || prog.align_of(p) == 8 {
                ncrn += ncrn & 1;
            }
            match prog.ty(p) {
                Type::Bool => narrow.push((ncrn, 1, false)),
                Type::Int { size, signed, .. } if *size < 4 => narrow.push((ncrn, *size as u32 * 8, *signed)),
                Type::Ptr(to) => pointers.push((ncrn, prog.size_of(*to).unwrap_or(1).clamp(1, 256))),
                Type::Float { size } => floats.push((ncrn, *size == 8)),
                _ => {}
            }
            ncrn += size.div_ceil(4).max(1);
        }
        let ret_words = match prog.ty(f.ty.ret) {
            Type::Void => 0,
            Type::Record(_) if prog.size_of(f.ty.ret).unwrap_or(0) > 4 => 0,
            t => {
                if matches!(t, Type::Int { size: 8, .. } | Type::Float { size: 8 }) {
                    2
                } else {
                    1
                }
            }
        };
        let sig = if f.ty.variadic || !f.ty.proto {
            Sig {
                narrow,
                ..Sig::unknown(ret_words)
            }
        } else {
            Sig {
                reg_words: ncrn.min(4),
                stack_words: ncrn.saturating_sub(4).min(8),
                ret_words,
                narrow,
                ..Sig::unknown(0)
            }
        };
        let ret_mask = match prog.ty(f.ty.ret) {
            Type::Record(r) => prog.records[*r as usize].fields.iter().fold(0u32, |m, fld| {
                let n = prog.size_of(fld.ty).unwrap_or(4).min(4) as u64;
                m | ((((1u64 << (8 * n)) - 1) << (8 * fld.offset.min(4))) as u32)
            }),
            _ => !0,
        };
        let sig = Sig {
            noreturn: prog.noreturn.contains(&f.name),
            pointers,
            floats,
            ret_narrow: matches!(prog.ty(f.ty.ret), Type::Bool | Type::Int { size: 1 | 2, .. }),
            ret_mask,
            ret_fit: match prog.ty(f.ty.ret) {
                Type::Bool => Some((1, false)),
                Type::Int { size, signed, .. } if *size < 4 => Some((*size as u32 * 8, *signed)),
                _ => None,
            },
            ..sig
        };
        out.insert(f.name.to_string(), sig);
    }
    out
}

const STACK_TOP: u32 = 0x7000_0000;
const STACK_SIZE: u32 = 0x1_0000;
const RET: u32 = 0xfff0_0001;

fn mix(a: u64, b: u64) -> u64 {
    let mut x = a ^ b.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x ^= x >> 29;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 32;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ x >> 29
}

/// Memory as the function may find it: read-only image contents, arbitrary values elsewhere,
/// and arbitrary new values everywhere outside the frame after each call to unknown code.
struct World {
    seed: u64,
    epoch: u64,
    rom: Vec<(u32, Vec<u8>)>,
    written: HashMap<u32, u8>,
}

fn in_frame(a: u32) -> bool {
    a.wrapping_sub(STACK_TOP - STACK_SIZE) < STACK_SIZE + 64
}

impl Bus for World {
    fn read8(&mut self, addr: u32) -> u8 {
        if let Some(&v) = self.written.get(&addr) {
            return v;
        }
        self.initial(addr)
    }

    fn write8(&mut self, addr: u32, val: u8) {
        self.written.insert(addr, val);
    }
}

impl World {
    /// What the byte holds before the function writes it.
    fn initial(&self, addr: u32) -> u8 {
        for (base, data) in &self.rom {
            if addr >= *base && ((addr - *base) as usize) < data.len() {
                return data[(addr - *base) as usize];
            }
        }
        let epoch = if in_frame(addr) { 0 } else { self.epoch };
        (mix(self.seed ^ epoch << 40, addr as u64) >> 24) as u8
    }

    /// Writes outside the frame, in address order.
    fn visible(&self) -> Vec<(u32, u8)> {
        let mut v: Vec<(u32, u8)> = self
            .written
            .iter()
            .filter(|w| !in_frame(*w.0) && self.initial(*w.0) != *w.1)
            .map(|(&a, &b)| (a, b))
            .collect();
        v.sort_unstable();
        v
    }

    fn havoc(&mut self) {
        self.written.retain(|&a, _| in_frame(a));
        self.epoch += 1;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub name: String,
    pub args: Vec<u32>,
    /// Memory outside the frame as the callee finds it (bytes written since the previous call).
    pub world: Vec<(u32, u8)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Returned,
    Trap,
    /// Called a function that does not return.
    NoReturn,
    /// Still running after the step limit.
    Limit,
    /// The source has undefined behaviour here (division by zero in a runtime helper).
    Undefined,
    /// Something the interpreter does not model (the message), or a fault.
    Unknown(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub end: End,
    pub events: Vec<Event>,
    pub ret: Vec<u32>,
    pub world: Vec<(u32, u8)>,
    /// r4-r11 and sp are as at entry.
    pub preserved: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Input {
    pub r: [u32; 4],
    pub seed: u64,
}

pub fn input(seed: u64) -> Input {
    let pick = |k: u64| -> u32 {
        let x = mix(seed, k);
        match x % 17 {
            // floating-point patterns: singles, and high words of doubles
            14 => [
                0x3f80_0000,
                0x4000_0000,
                0xbf80_0000,
                0x4120_0000,
                0x7f80_0000,
                0x7fc0_0000,
                0x8000_0000,
                0x0080_0000,
            ][(x >> 8) as usize % 8],
            15 => [
                0x3ff0_0000,
                0x4000_0000,
                0xbff0_0000,
                0x4024_0000,
                0x7ff0_0000,
                0x7ff8_0000,
                0x4059_0000,
                0x0010_0000,
            ][(x >> 8) as usize % 8],
            16 => 0x3f00_0000 + ((x >> 8) as u32 & 0x03ff_ffff),
            0 => 0,
            1 => 1,
            2 => 2,
            3 => (x >> 8) as u32 % 16,
            4 => (x >> 8) as u32 % 256,
            5 => 0xffff_ffff,
            6 => 0x8000_0000,
            7 => 0x7fff_ffff,
            8 => ((x >> 8) as u32 % 64).wrapping_neg(),
            9 => 0x2000_0000 + ((x >> 8) as u32 % 0x4000) * 4,
            10 => (x >> 8) as u32 & 0xffff,
            _ => (x >> 8) as u32,
        }
    };
    Input {
        r: [pick(1), pick(2), pick(3), pick(4)],
        seed,
    }
}

/// Run `func` of `image` on `inp`.
pub fn simulate(image: &Image, func: &str, sigs: &HashMap<String, Sig>, inp: &Input) -> Run {
    simulate_steps(image, func, sigs, inp, 200_000)
}

/// As `simulate`, giving up after `steps` instructions.
pub fn simulate_steps(image: &Image, func: &str, sigs: &HashMap<String, Sig>, inp: &Input, steps: u32) -> Run {
    let unknown = |s: String| Run {
        end: End::Unknown(s),
        events: vec![],
        ret: vec![],
        world: vec![],
        preserved: true,
    };
    let Some(sym) = image.func(func) else {
        return unknown("no such function".into());
    };
    let mut w = World {
        seed: inp.seed,
        epoch: 0,
        rom: Vec::new(),
        written: HashMap::new(),
    };
    for s in image.segments.iter().filter(|s| !s.writable) {
        w.rom.push((s.addr, s.data.clone()));
    }
    let mut cpu = Cpu::new();
    cpu.r[..4].copy_from_slice(&inp.r);
    for i in 4..13 {
        cpu.r[i] = mix(inp.seed, 100 + i as u64) as u32;
    }
    if let Some(sb) = image.static_base {
        cpu.r[9] = sb;
    }
    let own = sigs.get(func).cloned().unwrap_or(Sig::unknown(1));
    // Pointer arguments designate distinct, aligned objects.
    for &(word, _) in own.pointers.iter().filter(|p| p.0 < 4) {
        cpu.r[word as usize] = 0x2100_0000 + 0x1_0000 * word + (mix(inp.seed, 300 + word as u64) as u32 & 0xff0);
    }
    // A floating-point value converted to a narrow integer must fit it: keep such arguments small.
    if own.ret_narrow {
        for &(word, double) in own.floats.iter().filter(|p| p.0 + p.1 as u32 <= 3) {
            let v = (mix(inp.seed, 400 + word as u64) % 1000) as f64 / 8.0;
            if double {
                cpu.r[word as usize] = v.to_bits() as u32;
                cpu.r[word as usize + 1] = (v.to_bits() >> 32) as u32;
            } else {
                cpu.r[word as usize] = (v as f32).to_bits();
            }
        }
    }
    // The caller passes narrow arguments extended to a full word.
    for &(word, bits, signed) in &own.narrow {
        let fit = |v: u32| {
            if signed {
                (((v << (32 - bits)) as i32) >> (32 - bits)) as u32
            } else {
                v & ((1u64 << bits) - 1) as u32
            }
        };
        if word < 4 {
            cpu.r[word as usize] = fit(cpu.r[word as usize]);
        } else {
            let a = STACK_TOP + 4 * (word - 4);
            let v = fit(w.read(a, 4));
            w.write(a, 4, v);
        }
    }
    cpu.r[13] = STACK_TOP;
    cpu.r[14] = RET;
    let f = mix(inp.seed, 99);
    (cpu.n, cpu.z, cpu.c, cpu.v) = (f & 1 != 0, f & 2 != 0, f & 4 != 0, f & 8 != 0);
    cpu.pc = sym.addr;
    let entry: Vec<u32> = cpu.r[4..12].to_vec();
    let mut events: Vec<Event> = Vec::new();
    let finish = |end: End, cpu: &Cpu, w: &World, events: Vec<Event>| Run {
        end,
        events,
        ret: cpu.r[..own.ret_words as usize]
            .iter()
            .enumerate()
            .map(|(i, &v)| if i == 0 { v & own.ret_mask } else { v })
            .collect(),
        world: w.visible(),
        preserved: cpu.r[4..12] == entry[..] && cpu.r[13] == STACK_TOP,
    };
    for _ in 0..steps {
        if cpu.pc == RET & !1 {
            return finish(End::Returned, &cpu, &w, events);
        }
        let external = image.externals.get(&cpu.pc);
        let in_code = image.segment_at(cpu.pc).is_some_and(|s| s.exec);
        if external.is_some() || !in_code {
            // A call to code that is not part of the image.
            let name = external.cloned().unwrap_or_else(|| format!("<code at {:#x}>", cpu.pc));
            if let Some(r) = helper(&name, &mut cpu, &mut w) {
                match r {
                    Ok(()) => continue,
                    Err(end) => return finish(end, &cpu, &w, events),
                }
            }
            // (a call through a pointer: the prototype is not known here, so the argument
            // registers are not compared)
            let sig = sigs.get(&name).cloned().unwrap_or(Sig {
                reg_words: if external.is_some() { 4 } else { 0 },
                ..Sig::unknown(2)
            });
            let mut args: Vec<u32> = cpu.r[..sig.reg_words as usize].to_vec();
            for k in 0..sig.stack_words {
                args.push(w.read(cpu.r[13].wrapping_add(4 * k), 4));
            }
            let k = events.len() as u64;
            events.push(Event {
                name,
                args,
                world: w.visible(),
            });
            if sig.noreturn {
                // Nothing after this point is observable.
                return Run {
                    end: End::NoReturn,
                    events,
                    ret: vec![],
                    world: vec![],
                    preserved: true,
                };
            }
            w.havoc();
            // The callee may store through the pointers it was given, also into our frame.
            for &(word, size) in sig.pointers.iter().filter(|p| p.0 < 4) {
                let at = cpu.r[word as usize];
                if in_frame(at) && mix(inp.seed, 2000 + 16 * k + word as u64) % 4 != 0 {
                    for b in 0..size {
                        let v = mix(inp.seed ^ (k + 1) << 48, at.wrapping_add(b) as u64) as u8;
                        w.write8(at.wrapping_add(b), v);
                    }
                }
            }
            for (i, r) in [0usize, 1, 2, 3, 12].into_iter().enumerate() {
                cpu.r[r] = mix(inp.seed, 1000 + 16 * k + i as u64) as u32;
            }
            // The callee returns a narrow result extended to a full word.
            if let Some((bits, signed)) = sig.ret_fit {
                cpu.r[0] = if signed {
                    (((cpu.r[0] << (32 - bits)) as i32) >> (32 - bits)) as u32
                } else {
                    cpu.r[0] & ((1u64 << bits) - 1) as u32
                };
            }
            let f = mix(inp.seed, 1000 + 16 * k + 9);
            (cpu.n, cpu.z, cpu.c, cpu.v) = (f & 1 != 0, f & 2 != 0, f & 4 != 0, f & 8 != 0);
            let lr = cpu.r[14];
            if lr & 1 == 0 {
                return finish(
                    End::Unknown("return to an address without the Thumb bit".into()),
                    &cpu,
                    &w,
                    events,
                );
            }
            cpu.pc = lr & !1;
            cpu.r[14] = mix(inp.seed, 1000 + 16 * k + 10) as u32;
            continue;
        }
        if image.is_data_in_code(cpu.pc) {
            return finish(
                End::Unknown(format!("executes data at {:#x}", cpu.pc)),
                &cpu,
                &w,
                events,
            );
        }
        match cpu.step(&mut w) {
            Ok(()) => {}
            Err(armsim::Stop::Udf | armsim::Stop::Unaligned(_)) => return finish(End::Trap, &cpu, &w, events),
            Err(e) => return finish(End::Unknown(format!("{e:?}")), &cpu, &w, events),
        }
    }
    finish(End::Limit, &cpu, &w, events)
}

/// Runtime helpers with defined semantics.  `None`: not a helper.
fn helper(name: &str, cpu: &mut Cpu, w: &mut World) -> Option<Result<(), End>> {
    let (r0, r1, r2, r3) = (cpu.r[0], cpu.r[1], cpu.r[2], cpu.r[3]);
    let a64 = (r1 as u64) << 32 | r0 as u64;
    let b64 = (r3 as u64) << 32 | r2 as u64;
    let set64 = |cpu: &mut Cpu, lo: usize, v: u64| {
        cpu.r[lo] = v as u32;
        cpu.r[lo + 1] = (v >> 32) as u32;
    };
    let mut table = false;
    match name {
        "__aeabi_uidiv" | "__udivsi3" | "__aeabi_uidivmod" => {
            if r1 == 0 {
                return Some(Err(End::Undefined));
            }
            cpu.r[0] = r0 / r1;
            cpu.r[1] = r0 % r1;
        }
        "__aeabi_idiv" | "__divsi3" | "__aeabi_idivmod" => {
            if r1 == 0 || (r0 == 0x8000_0000 && r1 == 0xffff_ffff) {
                return Some(Err(End::Undefined));
            }
            cpu.r[0] = (r0 as i32 / r1 as i32) as u32;
            cpu.r[1] = (r0 as i32 % r1 as i32) as u32;
        }
        "__aeabi_uldivmod" => {
            if b64 == 0 {
                return Some(Err(End::Undefined));
            }
            set64(cpu, 0, a64 / b64);
            set64(cpu, 2, a64 % b64);
        }
        "__aeabi_ldivmod" => {
            if b64 == 0 || (a64 == 1 << 63 && b64 == u64::MAX) {
                return Some(Err(End::Undefined));
            }
            set64(cpu, 0, (a64 as i64 / b64 as i64) as u64);
            set64(cpu, 2, (a64 as i64 % b64 as i64) as u64);
        }
        "__aeabi_lmul" | "__muldi3" => set64(cpu, 0, a64.wrapping_mul(b64)),
        "__aeabi_llsl" | "__ashldi3" | "__aeabi_llsr" | "__lshrdi3" | "__aeabi_lasr" | "__ashrdi3" => {
            if r2 >= 64 {
                return Some(Err(End::Undefined));
            }
            let v = match name {
                "__aeabi_llsl" | "__ashldi3" => a64 << r2,
                "__aeabi_llsr" | "__lshrdi3" => a64 >> r2,
                _ => (a64 as i64 >> r2) as u64,
            };
            set64(cpu, 0, v);
        }
        "memcpy" | "memmove" | "__aeabi_memcpy" | "__aeabi_memcpy4" | "__aeabi_memcpy8" | "__aeabi_memmove"
        | "__aeabi_memmove4" | "__aeabi_memmove8" => {
            if r2 > 0x10000 {
                return Some(Err(End::Unknown("huge copy".into())));
            }
            let bytes: Vec<u8> = (0..r2).map(|i| w.read8(r1.wrapping_add(i))).collect();
            for (i, b) in bytes.into_iter().enumerate() {
                w.write8(r0.wrapping_add(i as u32), b);
            }
        }
        "memset" | "__aeabi_memset" | "__aeabi_memset4" | "__aeabi_memset8" | "__aeabi_memclr" | "__aeabi_memclr4"
        | "__aeabi_memclr8" => {
            let (len, val) = match name {
                "memset" => (r2, r1),
                n if n.starts_with("__aeabi_memclr") => (r1, 0),
                _ => (r1, r2),
            };
            if len > 0x10000 {
                return Some(Err(End::Unknown("huge fill".into())));
            }
            for i in 0..len {
                w.write8(r0.wrapping_add(i), val as u8);
            }
        }
        "__clzsi2" => cpu.r[0] = r0.leading_zeros(),
        "__ctzsi2" => cpu.r[0] = r0.trailing_zeros(),
        "__popcountsi2" => cpu.r[0] = r0.count_ones(),
        "__bswapsi2" => cpu.r[0] = r0.swap_bytes(),
        n if match soft_float(n, cpu, a64, b64) {
            Some(true) => true,
            Some(false) => return Some(Err(End::Undefined)),
            None => false,
        } => {}
        "memcmp" | "strcmp" | "strlen" => {
            // Pure functions of memory; the magnitude of a comparison result is unspecified, the
            // sign is not.
            let mut i = 0u32;
            cpu.r[0] = loop {
                if i > 0x1000 {
                    return Some(Err(End::Unknown("unterminated string".into())));
                }
                let (a, b) = (w.read8(r0.wrapping_add(i)), w.read8(r1.wrapping_add(i)));
                match name {
                    "strlen" if a == 0 => break i,
                    "strlen" => {}
                    "memcmp" if i == r2 => break 0,
                    _ if a != b => break if a < b { 0xffff_ffff } else { 1 },
                    "strcmp" if a == 0 => break 0,
                    _ => {}
                }
                i += 1;
            };
            cpu.r[1] = mix(w.seed, 55) as u32;
        }
        "__gnu_thumb1_case_uqi" | "__gnu_thumb1_case_sqi" | "__gnu_thumb1_case_uhi" | "__gnu_thumb1_case_shi" => {
            let base = cpu.r[14] & !1;
            let off = match name {
                "__gnu_thumb1_case_uqi" => w.read(base.wrapping_add(r0), 1),
                "__gnu_thumb1_case_sqi" => w.read(base.wrapping_add(r0), 1) as u8 as i8 as u32,
                "__gnu_thumb1_case_uhi" => w.read(base.wrapping_add(2 * r0), 2),
                _ => w.read(base.wrapping_add(2 * r0), 2) as u16 as i16 as u32,
            };
            cpu.pc = base.wrapping_add(off.wrapping_mul(2));
            table = true;
        }
        _ => return None,
    }
    if !table {
        // Helpers follow the calling convention: r2, r3, r12, lr and the flags are not preserved
        // (the 64-bit divisions return the remainder in r2:r3).
        let keep23 = matches!(name, "__aeabi_uldivmod" | "__aeabi_ldivmod");
        let lr = cpu.r[14];
        if lr & 1 == 0 {
            return Some(Err(End::Unknown("return to an address without the Thumb bit".into())));
        }
        cpu.pc = lr & !1;
        let s = mix(w.seed, 77 + cpu.pc as u64 + w.epoch);
        if !keep23 {
            cpu.r[2] = s as u32;
            cpu.r[3] = (s >> 32) as u32;
        }
        cpu.r[12] = mix(s, 1) as u32;
        (cpu.n, cpu.z, cpu.c, cpu.v) = (s & 1 != 0, s & 2 != 0, s & 4 != 0, s & 8 != 0);
    }
    Some(Ok(()))
}

/// IEEE arithmetic helpers of the run-time ABI (round to nearest, conversions towards zero and
/// saturating, as the library's are).  The result is in r0 (r0:r1).
fn soft_float(name: &str, cpu: &mut Cpu, a64: u64, b64: u64) -> Option<bool> {
    let op = name.strip_prefix("__aeabi_")?;
    let (r0, r1) = (cpu.r[0], cpu.r[1]);
    let (fa, fb) = (f32::from_bits(r0), f32::from_bits(r1));
    let (da, db) = (f64::from_bits(a64), f64::from_bits(b64));
    let f = |v: f32| if v.is_nan() { 0x7fc0_0000u64 } else { v.to_bits() as u64 };
    let d = |v: f64| {
        if v.is_nan() {
            0x7ff8_0000_0000_0000u64
        } else {
            v.to_bits()
        }
    };
    let b = |v: bool| v as u64;
    let (wide, v): (bool, u64) = match op {
        "fadd" => (false, f(fa + fb)),
        "fsub" => (false, f(fa - fb)),
        "frsub" => (false, f(fb - fa)),
        "fmul" => (false, f(fa * fb)),
        "fdiv" => (false, f(fa / fb)),
        "dadd" => (true, d(da + db)),
        "dsub" => (true, d(da - db)),
        "drsub" => (true, d(db - da)),
        "dmul" => (true, d(da * db)),
        "ddiv" => (true, d(da / db)),
        "i2f" => (false, f(r0 as i32 as f32)),
        "ui2f" => (false, f(r0 as f32)),
        "l2f" => (false, f(a64 as i64 as f32)),
        "ul2f" => (false, f(a64 as f32)),
        "i2d" => (true, d(r0 as i32 as f64)),
        "ui2d" => (true, d(r0 as f64)),
        "l2d" => (true, d(a64 as i64 as f64)),
        "ul2d" => (true, d(a64 as f64)),
        "f2d" => (true, d(fa as f64)),
        "d2f" => (false, f(da as f32)),
        "f2iz" => (false, fa as i32 as u32 as u64),
        "f2uiz" => (false, fa as u32 as u64),
        "d2iz" => (false, da as i32 as u32 as u64),
        "d2uiz" => (false, da as u32 as u64),
        "f2lz" => (true, fa as i64 as u64),
        "f2ulz" => (true, fa as u64),
        "d2lz" => (true, da as i64 as u64),
        "d2ulz" => (true, da as u64),
        "fcmpeq" => (false, b(fa == fb)),
        "fcmplt" => (false, b(fa < fb)),
        "fcmple" => (false, b(fa <= fb)),
        "fcmpge" => (false, b(fa >= fb)),
        "fcmpgt" => (false, b(fa > fb)),
        "fcmpun" => (false, b(fa.is_nan() || fb.is_nan())),
        "dcmpeq" => (false, b(da == db)),
        "dcmplt" => (false, b(da < db)),
        "dcmple" => (false, b(da <= db)),
        "dcmpge" => (false, b(da >= db)),
        "dcmpgt" => (false, b(da > db)),
        "dcmpun" => (false, b(da.is_nan() || db.is_nan())),
        _ => return None,
    };
    // A conversion to an integer type that cannot hold the value is undefined in the source.
    let x = if op.starts_with('f') { fa as f64 } else { da }.trunc();
    let fits = match op {
        "f2iz" | "d2iz" => x >= -2147483648.0 && x <= 2147483647.0,
        "f2uiz" | "d2uiz" => x >= 0.0 && x <= 4294967295.0,
        "f2lz" | "d2lz" => x >= -9223372036854775808.0 && x < 9223372036854775808.0,
        "f2ulz" | "d2ulz" => x >= 0.0 && x < 18446744073709551616.0,
        _ => true,
    };
    if !fits {
        return Some(false);
    }
    cpu.r[0] = v as u32;
    // The second result register is scratch for a one-word result.
    cpu.r[1] = if wide { (v >> 32) as u32 } else { mix(v, 0xf1) as u32 };
    Some(true)
}

/// Compare the original and the mutated function on `samples` inputs.  Returns a description
/// of the first observable difference.
pub fn concrete_diff(
    orig: &Image,
    mutant: &Image,
    func: &str,
    sigs: &HashMap<String, Sig>,
    samples: u64,
    seed: u64,
) -> Option<String> {
    for k in 0..samples {
        let inp = input(mix(seed, k));
        let a = simulate(orig, func, sigs, &inp);
        if !matches!(a.end, End::Returned | End::Trap | End::NoReturn) || !a.preserved {
            continue; // undefined in the source, too long, or beyond the interpreter
        }
        // (a mutant may take a few more instructions per iteration than the original)
        let b = simulate_steps(mutant, func, sigs, &inp, 2_000_000);
        if a == b {
            continue;
        }
        let mut why = Vec::new();
        if a.end != b.end {
            why.push(format!("ends {:?} instead of {:?}", b.end, a.end));
        }
        if a.events != b.events {
            let i = a
                .events
                .iter()
                .zip(&b.events)
                .position(|(x, y)| x != y)
                .unwrap_or(a.events.len().min(b.events.len()));
            why.push(format!(
                "call #{}: {:x?} instead of {:x?}",
                i + 1,
                b.events.get(i),
                a.events.get(i)
            ));
        } else if a.ret != b.ret {
            why.push(format!("returns {:x?} instead of {:x?}", b.ret, a.ret));
        }
        if a.world != b.world && a.events == b.events {
            why.push(format!("memory at return {:x?} instead of {:x?}", b.world, a.world));
        }
        if !b.preserved {
            why.push("callee-saved registers or sp not restored".into());
        }
        return Some(format!(
            "for r0-r3 = {:x?} (seed {:#x}): {}",
            inp.r,
            inp.seed,
            why.join("; ")
        ));
    }
    None
}

// ----- campaign ---------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Survivor {
    pub func: String,
    pub what: String,
    /// The function is reported as proved only up to the exploration bound.
    pub bounded: bool,
    /// Observable difference found by the interpreter, if any.
    pub difference: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub mutants: usize,
    pub killed: usize,
    pub not_vouched: BTreeMap<String, usize>,
    pub survivors: Vec<Survivor>,
    /// How many of the mutants are retargeted relocations.
    pub relocations: usize,
    /// Mutants on which the verifier crashed.
    pub panics: Vec<String>,
}

impl Summary {
    pub fn lost(&self) -> usize {
        self.not_vouched.values().sum()
    }

    /// Survivors of fully proved functions on which the original and the mutant were seen to
    /// behave differently: the verifier vouched for code that does not match the source.
    pub fn suspects(&self) -> Vec<&Survivor> {
        self.survivors
            .iter()
            .filter(|s| s.difference.is_some() && !s.bounded)
            .collect()
    }
}

fn parse(src: &Path, include: &[PathBuf], elf: &[u8]) -> Program {
    // (the ABI variant, such as the size of enumerated types, is the one the binary records)
    let image = Image::from_elf(elf).expect("load ELF");
    let mut opts = {
        let mut built = cverif::c::Options::for_image(&image);
        built.include_dirs = include.to_vec();
        built
    };
    // Macros for sources that need their build's configuration: `CVERIF_MUTATE_DEFINES`
    // holds `NAME` or `NAME=VALUE` items separated by spaces.
    for d in std::env::var("CVERIF_MUTATE_DEFINES")
        .unwrap_or_default()
        .split_whitespace()
    {
        let (name, value) = d.split_once('=').unwrap_or((d, "1"));
        opts.defines.push((name.to_string(), value.to_string()));
    }
    cverif::c::parse_files(&[src.to_path_buf()], &opts).expect("parse C")
}

/// Worker threads a campaign may use: each holds a verifier with its own term store, so the
/// count bounds the memory needed.
pub const MAX_JOBS: usize = 8;

/// Mutate every instruction of every function the verifier proves in `elf`, keeping one mutant
/// in `stride` (deterministically).  `samples` concrete inputs are tried on each survivor.
pub fn campaign(elf: &[u8], src: &Path, include: &[PathBuf], stride: usize, jobs: usize, samples: u64) -> Summary {
    let jobs = jobs.clamp(1, MAX_JOBS);
    let trace = std::env::var_os("CVERIF_MUTATE_TRACE").is_some();
    let elf = elf.to_vec();
    let src = src.to_path_buf();
    let include = include.to_vec();
    let big =
        |f: Box<dyn FnOnce() -> Summary + Send>| std::thread::Builder::new().stack_size(256 << 20).spawn(f).unwrap();
    // Baseline: which functions are proved, and which bytes are covered.
    let (list, base_image_ok) = {
        let (elf, src, include) = (elf.clone(), src.clone(), include.clone());
        let h = std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(move || {
                let prog = parse(&src, &include, &elf);
                let image = Image::from_elf(&elf).expect("load ELF");
                let opts = {
                    let mut built = Options::default();
                    built.time_limit = Duration::from_secs(20);
                    built.work_limit = 30_000;
                    built.max_terms = 2_000_000;
                    built.jobs = 1;
                    built.check_solver = std::env::var_os("CVERIF_CHECK_SAT").is_some();
                    built
                };
                let r = verify(&prog, &image, &opts);
                let funcs: Vec<String> = r
                    .funcs
                    .iter()
                    .filter(|f| matches!(f.status, Status::Proved | Status::Bounded(_)))
                    .map(|f| f.name.clone())
                    .collect();
                let all = sites(&image, &elf, &funcs);
                let kept: Vec<Site> = all
                    .into_iter()
                    .filter(|s| (0..s.len as u32).all(|k| covered(&r, s.addr + k)))
                    .collect();
                (
                    {
                        let mut all = mutants(&elf, &kept);
                        all.extend(reloc_mutants(&image, &elf, &kept));
                        all
                    },
                    !r.has_mismatch(),
                )
            })
            .unwrap();
        h.join().unwrap()
    };
    assert!(base_image_ok, "the unmodified binary must verify");
    let list: Vec<Mutant> = list
        .into_iter()
        .enumerate()
        .filter(|(i, m)| stride <= 1 || mix(0x5eed, *i as u64 ^ m.addrs[0] as u64) % stride as u64 == 0)
        .map(|x| x.1)
        .collect();
    let relocations = list.iter().filter(|m| m.what.contains("relocation")).count();
    let list = std::sync::Arc::new(list);
    let next = std::sync::Arc::new(AtomicUsize::new(0));
    let total = std::sync::Arc::new(Mutex::new(Summary::default()));
    let mut handles = Vec::new();
    for _ in 0..jobs.max(1) {
        let (list, next, total) = (list.clone(), next.clone(), total.clone());
        let (elf, src, include) = (elf.clone(), src.clone(), include.clone());
        handles.push(big(Box::new(move || {
            let prog = parse(&src, &include, &elf);
            let sigs = signatures(&prog);
            let orig = Image::from_elf(&elf).expect("load ELF");
            let mut local = Summary::default();
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(m) = list.get(i) else { break };
                if trace {
                    eprintln!("mutant {i}: {} {}", m.func, m.what);
                }
                let bytes = apply(&elf, m);
                local.mutants += 1;
                let verdict = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| judge(&prog, &bytes, m)))
                    .unwrap_or_else(|e| {
                        let msg = e
                            .downcast_ref::<String>()
                            .cloned()
                            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()));
                        Verdict::Panicked(msg.unwrap_or_default())
                    });
                match verdict {
                    Verdict::Killed => local.killed += 1,
                    Verdict::NotVouched(why) => *local.not_vouched.entry(why).or_default() += 1,
                    Verdict::Panicked(msg) => local.panics.push(format!("{} {}: {msg}", m.func, m.what)),
                    Verdict::Survived { bounded } => {
                        let image = Image::from_elf(&bytes).expect("load mutant");
                        let difference = concrete_diff(&orig, &image, &m.func, &sigs, samples, 0xd1ff);
                        local.survivors.push(Survivor {
                            func: m.func.clone(),
                            what: m.what.clone(),
                            bounded,
                            difference,
                        });
                    }
                }
            }
            let mut t = total.lock().unwrap();
            t.mutants += local.mutants;
            t.killed += local.killed;
            for (k, v) in local.not_vouched {
                *t.not_vouched.entry(k).or_default() += v;
            }
            t.survivors.extend(local.survivors);
            t.panics.extend(local.panics);
            Summary::default()
        })));
    }
    for h in handles {
        h.join().unwrap();
    }
    let mut s = std::mem::take(&mut *total.lock().unwrap());
    s.relocations = relocations;
    s.survivors.sort_by(|a, b| (&a.func, &a.what).cmp(&(&b.func, &b.what)));
    s
}
