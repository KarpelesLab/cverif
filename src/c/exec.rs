//! Symbolic executor for the typed C program: evaluates one path of a function
//! into terms over the shared symbolic inputs, recording external calls, world
//! memory writes, coverage and the conditions under which behaviour is defined.

use super::ast::*;
use crate::image::{Image, SymKind};
use crate::sym::{Ctx, Escaped, Event, Mem, R, Stop, UNINIT_EPOCH};
use crate::term::{T, mask};
use std::collections::{HashMap, HashSet};

pub mod asm;

/// Placement of the program's objects in the binary's address space.
#[derive(Clone)]
pub struct CEnv<'a> {
    pub prog: &'a Program,
    pub global_addr: Vec<Option<u32>>,
    pub func_addr: Vec<Option<u32>>,
    pub str_addr: Vec<Option<u32>>,
    /// Read-only data as the *source* defines it: (address, bytes).
    pub rom: Vec<(u32, Vec<u8>)>,
    /// The address ranges `rom` covers, merged: [start, end).
    pub rom_ranges: Vec<(u32, u32)>,
    /// Where a store through a pointer cannot land: the read-only segments of the image
    /// that hold constants (no object of the program that may be modified lives in one),
    /// and the constants elsewhere.
    pub no_store: Vec<(u32, u32)>,
    /// The read-only segments of the image: [start, end).
    ro_segments: Vec<(u32, u32)>,
    pub addr_to_func: HashMap<u32, u32>,
    /// Functions without a body, by the (odd) address the binary uses for them.
    pub ext_funcs: HashMap<u32, u32>,
    /// Functions defined in the source and present in the binary, by address: the possible
    /// targets of a call through a pointer that is not pinned to one value.
    pub targets: Vec<(u32, u32)>,
    /// Source functions that several symbols of the image could be: (function, candidate addresses).
    pub ambiguous: Vec<(u32, Vec<u32>)>,
    /// Initialised pointers to string literals that do not point to the literal's bytes.
    pub data_notes: Vec<String>,
    /// Objects with internal linkage that the program never writes and whose address it never
    /// takes: (address, initial bytes).  Nothing can change them, so both sides may rely on
    /// their initial contents although they are not `const`.
    pub frozen: Vec<(u32, Vec<u8>)>,
    /// Functions whose calls may be compared as events (filled in by the verifier; empty
    /// means none).
    pub callable: Vec<bool>,
    /// Functions whose code in this binary callers may not rely on: an object file defines
    /// them weakly, and the linker may put another definition in their place.  A call to one
    /// is always compared as a call.
    pub replaceable: Vec<bool>,
    /// A hosted program: the compiler may rely on what the C library promises.
    pub hosted: bool,
    /// Memory keeps the type it is first accessed with (see `verify::Options`).
    pub typed_memory: bool,
    /// How the compiler had the text of `asm` statements assembled.
    pub asm_target: crate::thumb::asm::Target,
    /// The core the binary runs on (the text of `asm` statements runs on it too).
    pub profile: crate::thumb::arch::Profile,
    /// Modifiable objects with internal linkage that a relocatable object does not contain at
    /// all: the compiler removed every access (a static only ever written, or one whose value it
    /// worked out).  The binary cannot reach them, so the source keeps them in private memory
    /// with arbitrary contents at entry, and its stores to them are not compared.  Should the
    /// source's results depend on those contents, the difference is reported as unsupported
    /// (the object could not be located), never as a mismatch.
    pub ghosts: HashSet<u32>,
    /// Objects with internal linkage whose address the program never takes, by global id:
    /// (address, size).  No valid pointer to them can exist, so an access through a pointer of
    /// unknown origin does not touch them (compilers rely on it).
    pub sealed: HashMap<u32, (u32, u32)>,
    /// Local pointers that hold addresses of sealed objects, by (function, local): an access
    /// through one of them may reach those objects (see `escapes`).
    pub holders: HashMap<(u32, u32), Vec<u32>>,
    /// Invariants of statics written by name only (see `static_ranges`): (address, size,
    /// signed, least value, greatest value).  They hold at the entry of every function.
    pub ranges: Vec<(u32, u8, bool, i128, i128)>,
    /// Source functions that a relocatable object does not contain at all (inlined everywhere
    /// and removed), by id: an address of their own in `GHOST_FUNCS`, so that a constant table
    /// pointing to them has contents and a call through it runs their source.
    pub ghost_funcs: HashMap<u32, u32>,
}

/// Addresses given to source functions the binary does not contain.
pub const GHOST_FUNCS: std::ops::Range<u32> = 0xf7e0_0000..FROZEN_BASE;

/// Addresses cverif gives to functions and objects the binary does not contain (see
/// `GHOST_FUNCS` and `FROZEN_BASE`).  Such an address reaching a comparison means the binary
/// would need the function or object: unsupported, never a mismatch.
pub const NO_BINARY_ADDRESS: std::ops::Range<u32> = GHOST_FUNCS.start..0xf800_0000;

/// Which symbol of the image each source function and object is.
pub struct Binding {
    pub funcs: Vec<Option<u32>>,
    pub globals: Vec<Option<u32>>,
    /// Source functions (with a body) that several symbols could be, with the candidates.
    pub ambiguous: Vec<(u32, Vec<u32>)>,
}

/// `app` for `src/app.c`, `build/app.c.o`, `libfw.a(app.o)`.
fn file_stem(path: &str) -> &str {
    let path = match (path.rfind('('), path.ends_with(')')) {
        (Some(i), true) => &path[i + 1..path.len() - 1],
        _ => path,
    };
    let mut name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    while let Some(i) = name.rfind('.') {
        if i == 0 || !matches!(&name[i + 1..], "o" | "obj" | "c" | "lo" | "i") {
            break;
        }
        name = &name[..i];
    }
    name
}

/// Remove the suffixes link-time optimisation adds when it makes a local symbol unique
/// (`.lto_priv.0`, `.llvm.123`, and for functions a bare `.1`).
fn strip_unique(name: &str, bare_number: bool) -> &str {
    let mut name = name;
    loop {
        let Some(i) = name.rfind('.') else { return name };
        let (head, tail) = (&name[..i], &name[i + 1..]);
        if i == 0 || tail.is_empty() || !tail.bytes().all(|c| c.is_ascii_digit()) {
            return name;
        }
        if let Some(h) = head.strip_suffix(".lto_priv").or_else(|| head.strip_suffix(".llvm")) {
            name = h;
        } else if bare_number {
            name = head;
        } else {
            return name;
        }
    }
}

/// Decide which symbol each source function and object corresponds to.
///
/// A name with external linkage is the global symbol of that name.  A name with internal
/// linkage may exist once per translation unit: the image's record of which file a local
/// symbol comes from (ELF `FILE` symbols, link-map contributions) selects the right one.
/// Function-local statics are `name.N` (GCC, numbered in declaration order within the file)
/// or `function.name` (clang).  What cannot be decided is left unbound: it is then reported as
/// absent or unverified rather than checked against the wrong code.
pub fn bind_symbols(prog: &Program, image: &Image) -> Binding {
    let unit_stems: Vec<&str> = prog.units.iter().map(|u| file_stem(u)).collect();
    // The unit a symbol's file denotes, if it is one of the program's (and only one).
    let unit_of = |s: &crate::image::Symbol| -> Option<usize> {
        let stem = file_stem(s.file.as_deref()?);
        let mut it = unit_stems.iter().enumerate().filter(|(_, u)| **u == stem);
        match (it.next(), it.next()) {
            (Some((i, _)), None) => Some(i),
            _ => None,
        }
    };
    // Choose among local symbols for an internal-linkage definition of unit `unit`;
    // `rivals` says whether other units define the same static name.
    let pick_static = |cands: &[&crate::image::Symbol], unit: usize, rivals: bool| -> Result<Option<u32>, Vec<u32>> {
        let mut addrs: Vec<u32> = Vec::new();
        let mut unknown: Vec<u32> = Vec::new();
        for s in cands {
            match unit_of(s) {
                Some(u) if u == unit => addrs.push(s.addr),
                Some(_) => {}
                None => unknown.push(s.addr),
            }
        }
        addrs.sort_unstable();
        addrs.dedup();
        unknown.sort_unstable();
        unknown.dedup();
        match (addrs.len(), unknown.len()) {
            (1, _) => Ok(Some(addrs[0])),
            (0, 0) => Ok(None),
            (0, 1) if !rivals => Ok(Some(unknown[0])),
            (0, _) => Err(unknown),
            _ => Err(addrs),
        }
    };
    let mut out = Binding {
        funcs: Vec::new(),
        globals: Vec::new(),
        ambiguous: Vec::new(),
    };
    for (i, f) in prog.funcs.iter().enumerate() {
        if f.body.is_none() {
            out.funcs.push(None);
            continue;
        }
        let cands: Vec<&crate::image::Symbol> = image
            .symbols
            .iter()
            .filter(|s| s.kind == SymKind::Func && (s.name == *f.name || strip_unique(&s.name, true) == &*f.name))
            .collect();
        let exact_global: Vec<&&crate::image::Symbol> =
            cands.iter().filter(|s| s.global && s.name == *f.name).collect();
        let a = if !f.is_static && exact_global.len() == 1 {
            Some(exact_global[0].addr)
        } else if !f.is_static && !cands.is_empty() && cands.iter().all(|s| s.addr == cands[0].addr) {
            Some(cands[0].addr)
        } else if cands.is_empty() {
            None
        } else {
            let unit = prog.func_unit.get(i).copied().unwrap_or(0) as usize;
            let rivals = prog
                .funcs
                .iter()
                .enumerate()
                .any(|(j, g)| j != i && g.body.is_some() && g.name == f.name);
            let locals: Vec<&crate::image::Symbol> = if f.is_static && cands.iter().any(|s| !s.global) {
                cands.iter().copied().filter(|s| !s.global).collect()
            } else {
                cands.clone()
            };
            match pick_static(&locals, unit, rivals) {
                Ok(a) => a,
                Err(c) => {
                    out.ambiguous.push((i as u32, c));
                    None
                }
            }
        };
        out.funcs.push(a);
    }
    // The function a local static is declared in: the last one starting before it in its file.
    let enclosing = |g: &Global| -> Option<&Func> {
        prog.funcs
            .iter()
            .filter(|f| f.body.is_some() && f.loc.file == g.loc.file && f.loc.line <= g.loc.line)
            .max_by_key(|f| f.loc.line)
    };
    let digits = |r: &str| !r.is_empty() && r.bytes().all(|c| c.is_ascii_digit());
    for (i, g) in prog.globals.iter().enumerate() {
        let unit = prog.global_unit.get(i).copied().unwrap_or(0) as usize;
        let objects = || image.symbols.iter().filter(|s| s.kind != SymKind::Func);
        let a = if g.is_local_static {
            // clang: `function.name`, `function.name.N` for a second one of that name.
            let clang: Vec<&crate::image::Symbol> = enclosing(g)
                .map(|f| {
                    let prefix = format!("{}.{}", f.name, g.name);
                    objects()
                        .filter(|s| {
                            let n = strip_unique(&s.name, false);
                            n == prefix
                                || n.strip_prefix(&prefix)
                                    .and_then(|r| r.strip_prefix('.'))
                                    .is_some_and(digits)
                        })
                        .filter(|s| unit_of(s).is_none_or(|u| u == unit))
                        .collect()
                })
                .unwrap_or_default();
            // GCC: `name.N`.
            let prefix = format!("{}.", g.name);
            let mut gcc: Vec<(u32, &crate::image::Symbol)> = objects()
                .filter_map(|s| {
                    let r = strip_unique(&s.name, false).strip_prefix(&prefix)?;
                    digits(r).then(|| (r.parse().unwrap_or(u32::MAX), s))
                })
                .filter(|(_, s)| unit_of(s).is_none_or(|u| u == unit))
                .collect();
            gcc.sort_by_key(|c| c.0);
            // The local statics of that name this may be, in declaration order: within the
            // function for clang, within the translation unit for GCC.
            let same_name = |same_fn: bool| -> Vec<usize> {
                let me = enclosing(g).map(|f| &*f.name as *const str);
                (0..prog.globals.len())
                    .filter(|&j| {
                        let h = &prog.globals[j];
                        h.is_local_static
                            && h.name == g.name
                            && prog.global_unit.get(j).copied().unwrap_or(0) as usize == unit
                            && (!same_fn || enclosing(h).map(|f| &*f.name as *const str) == me)
                    })
                    .collect()
            };
            if !clang.is_empty() {
                let peers = same_name(true);
                let mut c = clang;
                c.sort_by_key(|s| (s.name.len(), s.name.clone()));
                (c.len() == peers.len())
                    .then(|| peers.iter().position(|&j| j == i).map(|k| c[k].addr))
                    .flatten()
            } else if gcc.len() == 1 && same_name(false).len() == 1 {
                Some(gcc[0].1.addr)
            } else {
                let peers = same_name(false);
                // Positional matching is only safe when the file is known to be this unit's.
                let sure = gcc.iter().all(|(_, s)| unit_of(s) == Some(unit)) || prog.units.len() == 1;
                (sure && !gcc.is_empty() && gcc.len() == peers.len())
                    .then(|| peers.iter().position(|&j| j == i).map(|k| gcc[k].1.addr))
                    .flatten()
            }
        } else {
            let cands: Vec<&crate::image::Symbol> = objects()
                .filter(|s| s.name == *g.name || strip_unique(&s.name, false) == &*g.name)
                .collect();
            let exact_global: Vec<&&crate::image::Symbol> =
                cands.iter().filter(|s| s.global && s.name == *g.name).collect();
            if !g.is_static && !exact_global.is_empty() {
                Some(exact_global[0].addr)
            } else if !g.is_static && !cands.is_empty() && cands.iter().all(|s| s.addr == cands[0].addr) {
                Some(cands[0].addr)
            } else if cands.is_empty() || !g.is_static {
                None
            } else {
                let rivals = prog
                    .globals
                    .iter()
                    .enumerate()
                    .any(|(j, h)| j != i && h.is_static && !h.is_local_static && h.name == g.name);
                let locals: Vec<&crate::image::Symbol> = if cands.iter().any(|s| !s.global) {
                    cands.iter().copied().filter(|s| !s.global).collect()
                } else {
                    cands.clone()
                };
                match pick_static(&locals, unit, rivals) {
                    Ok(a) => a,
                    Err(c) => {
                        // Tell them apart by their initial contents, if those are plain bytes.
                        let want = g.init.as_ref().filter(|i| i.relocs.is_empty()).map(|i| {
                            let mut b = i.bytes.clone();
                            b.resize(prog.size_of(g.ty).unwrap_or(0) as usize, 0);
                            b
                        });
                        let same: Vec<u32> = match &want {
                            Some(w) if !w.is_empty() => c
                                .iter()
                                .copied()
                                .filter(|&a| image.read(a, w.len() as u32) == Some(&w[..]))
                                .collect(),
                            _ => Vec::new(),
                        };
                        // Unique here, and no other unit's object of that name looks the same.
                        let twin = prog.globals.iter().enumerate().any(|(j, h)| {
                            j != i
                                && h.is_static
                                && !h.is_local_static
                                && h.name == g.name
                                && h.init.as_ref().map(|i| &i.bytes) == g.init.as_ref().map(|i| &i.bytes)
                        });
                        (same.len() == 1 && !twin).then(|| same[0])
                    }
                }
            }
        };
        out.globals.push(a);
    }
    out
}

/// Globals that some expression of the program may modify or take the address of: every use
/// other than reading the object, one of its members or one of its elements.
fn touched_globals(prog: &Program) -> HashSet<u32> {
    globals_used(prog, true)
}

/// The globals whose value the program can read: those with external linkage, those a function
/// that can run names (or the template of an `asm` in it), and those whose address the
/// initialiser of a global the program reads from holds.  A function can run if it has external
/// linkage, if the binary has it (`present`), or if a function that can run or such an
/// initialiser refers to it; a static function the compiler removed and nothing refers to never
/// runs.  A static pointer that the program only reads to access memory through it (`*p`,
/// `p[i]`, `p->m`, never `&p` nor `&*p`) is read from, but its value goes nowhere: it is not
/// in the result, while the objects its initialiser points to are.
fn readable_globals(prog: &Program, present: &[bool]) -> HashSet<u32> {
    /// `e`, under an `&` when `addr`: the globals read (`full`), the static globals only
    /// dereferenced (`deref`), the functions referred to.
    fn walk(p: &Program, e: &Expr, addr: bool, full: &mut Vec<u32>, deref: &mut Vec<u32>, fs: &mut Vec<u32>) {
        match &e.kind {
            EK::Global(g) => full.push(*g),
            EK::Func(f) => fs.push(*f),
            EK::Asm(a) => {
                let words: HashSet<&str> = a
                    .template
                    .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$' || c == '.'))
                    .flat_map(|w| [w, w.split('.').next().unwrap_or(w)])
                    .collect();
                full.extend((0..p.globals.len() as u32).filter(|&g| words.contains(&*p.globals[g as usize].name)));
                fs.extend((0..p.funcs.len() as u32).filter(|&f| words.contains(&*p.funcs[f as usize].name)));
            }
            EK::Deref(ptr) if !addr => {
                let mut q: &Expr = ptr;
                loop {
                    match &q.kind {
                        EK::Cast(x) => q = x,
                        EK::PtrAdd(x, i, _) => {
                            walk(p, i, addr, full, deref, fs);
                            q = x;
                        }
                        _ => break,
                    }
                }
                if let EK::Load(l) = &q.kind
                    && let EK::Global(g) = l.kind
                    && p.globals[g as usize].is_static
                {
                    deref.push(g);
                    return;
                }
                walk(p, ptr, addr, full, deref, fs);
                return;
            }
            EK::Addr(x) => {
                walk(p, x, true, full, deref, fs);
                return;
            }
            _ => {}
        }
        for x in subexprs(e) {
            walk(p, x, addr, full, deref, fs);
        }
    }
    enum Item {
        Func(u32),
        Global(u32),
    }
    let mut work: Vec<Item> = Vec::new();
    let mut funcs: HashSet<u32> = HashSet::new();
    // Globals read from (their initialiser's targets are read from too), and of these, those
    // whose value is read.
    let mut used: HashSet<u32> = HashSet::new();
    let mut globals: HashSet<u32> = HashSet::new();
    for (i, f) in prog.funcs.iter().enumerate() {
        if !f.is_static || present.get(i).copied().unwrap_or(true) {
            funcs.insert(i as u32);
            work.push(Item::Func(i as u32));
        }
    }
    for (i, g) in prog.globals.iter().enumerate() {
        if !g.is_static {
            used.insert(i as u32);
            globals.insert(i as u32);
            work.push(Item::Global(i as u32));
        }
    }
    while let Some(item) = work.pop() {
        let (mut full, mut deref, mut fs) = (Vec::new(), Vec::new(), Vec::new());
        match item {
            Item::Func(f) => {
                let Some(body) = &prog.funcs[f as usize].body else {
                    continue;
                };
                let mut w = |e: &Expr| walk(prog, e, false, &mut full, &mut deref, &mut fs);
                for b in &body.blocks {
                    for op in &b.ops {
                        match &op.kind {
                            OpKind::Eval(e) => w(e),
                            OpKind::Init { items, .. } => items.iter().for_each(|(_, x)| w(x)),
                        }
                    }
                    if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &b.term {
                        w(e);
                    }
                }
            }
            Item::Global(g) => {
                for (_, sym, _) in prog.globals[g as usize].init.iter().flat_map(|i| &i.relocs) {
                    match sym {
                        SymRef::Global(i) => full.push(*i),
                        SymRef::Func(i) => fs.push(*i),
                        SymRef::Str(_) => {}
                    }
                }
            }
        }
        for g in full {
            globals.insert(g);
            if used.insert(g) {
                work.push(Item::Global(g));
            }
        }
        for g in deref {
            if used.insert(g) {
                work.push(Item::Global(g));
            }
        }
        for f in fs {
            if funcs.insert(f) {
                work.push(Item::Func(f));
            }
        }
    }
    globals
}

/// Where the addresses of globals go.  Returns the globals whose address escapes (may reach a
/// pointer of unknown origin: stored in memory, passed to a function, returned, in an
/// initialiser...), and the local pointers that hold the address of others: a local assigned
/// `&g` (or `&g.m`, `&g[i]`) and used only to access memory through it or to be assigned again
/// keeps the address to itself.  Holders are keyed by (function, local).
#[allow(clippy::type_complexity)]
fn escapes(prog: &Program, present: &[bool]) -> (HashSet<u32>, HashMap<(u32, u32), Vec<u32>>) {
    /// The global whose address `e` is (through casts and pointer arithmetic), if any.
    fn addr_global(e: &Expr) -> Option<u32> {
        let mut q = e;
        while let EK::Cast(x) | EK::PtrAdd(x, ..) = &q.kind {
            q = x;
        }
        match &q.kind {
            EK::Addr(inner) => lv_base(inner),
            _ => None,
        }
    }
    fn lv_base(e: &Expr) -> Option<u32> {
        match &e.kind {
            EK::Global(g) => Some(*g),
            EK::Member(b, _) | EK::BitField(b, ..) => lv_base(b),
            EK::Deref(p) => addr_global(p),
            _ => None,
        }
    }
    struct W<'a> {
        f: u32,
        out: &'a mut HashSet<u32>,
        cand: &'a mut HashMap<(u32, u32), Vec<u32>>,
        dirty: &'a mut HashSet<(u32, u32)>,
    }
    impl W<'_> {
        /// `e` is an lvalue accessed by name.
        fn lv(&mut self, e: &Expr) {
            match &e.kind {
                EK::Global(_) => {}
                EK::Local(l) => {
                    // Its value is read as a value, or its address taken.
                    self.dirty.insert((self.f, *l));
                }
                EK::Member(b, _) | EK::BitField(b, ..) => self.lv(b),
                EK::Deref(ptr) => {
                    let mut q: &Expr = ptr;
                    loop {
                        match &q.kind {
                            EK::PtrAdd(inner, idx, _) => {
                                self.rv(idx);
                                q = inner;
                            }
                            EK::Cast(inner) => q = inner,
                            _ => break,
                        }
                    }
                    match &q.kind {
                        EK::Addr(inner) => self.lv(inner),
                        // An access through a local pointer.
                        EK::Load(l) if matches!(l.kind, EK::Local(_)) => {}
                        _ => self.rv(q),
                    }
                }
                _ => self.rv(e),
            }
        }
        /// `e` is the address of a global going into a local: only its indices are values.
        fn held(&mut self, e: &Expr) {
            match &e.kind {
                EK::Cast(x) => self.held(x),
                EK::PtrAdd(x, idx, _) => {
                    self.rv(idx);
                    self.held(x);
                }
                EK::Addr(inner) => self.lv(inner),
                _ => self.rv(e),
            }
        }
        fn hold(&mut self, l: u32, x: &Expr) {
            match addr_global(x) {
                Some(g) => {
                    self.cand.entry((self.f, l)).or_default().push(g);
                    self.held(x);
                }
                None => self.rv(x),
            }
        }
        fn rv(&mut self, e: &Expr) {
            match &e.kind {
                EK::Global(g) => {
                    self.out.insert(*g);
                }
                // Whatever an `asm` statement gets (an lvalue, a value, a memory operand) is
                // out of sight: its objects and pointers escape.
                EK::Asm(a) => a.outputs.iter().chain(&a.inputs).for_each(|o| self.rv(&o.expr)),
                EK::Load(l) => self.lv(l),
                EK::Local(l) => {
                    self.dirty.insert((self.f, *l));
                }
                EK::Const(_) | EK::FConst(_) | EK::Str(_) | EK::Func(_) | EK::Prev | EK::VlaLive(_) => {}
                EK::Alloca(n, ..) => self.rv(n),
                EK::Assign(a, b) => match a.kind {
                    EK::Local(l) => self.hold(l, b),
                    _ => {
                        self.lv(a);
                        self.rv(b);
                    }
                },
                EK::AssignOp(a, b, _) => {
                    if !matches!(a.kind, EK::Local(_)) {
                        self.lv(a);
                    }
                    self.rv(b);
                }
                EK::Deref(a)
                | EK::Member(a, _)
                | EK::BitField(a, ..)
                | EK::Bits(a, ..)
                | EK::Addr(a)
                | EK::Cast(a)
                | EK::Neg(a)
                | EK::BitNot(a)
                | EK::VaStart(a)
                | EK::VaArg(a)
                | EK::LogNot(a) => self.rv(a),
                EK::Bin(_, a, b)
                | EK::PtrAdd(a, b, _)
                | EK::PtrDiff(a, b, _)
                | EK::LogAnd(a, b)
                | EK::LogOr(a, b)
                | EK::Comma(a, b) => {
                    self.rv(a);
                    self.rv(b);
                }
                EK::Cond(a, b, c) => {
                    self.rv(a);
                    self.rv(b);
                    self.rv(c);
                }
                EK::Compound { items, .. } => items.iter().for_each(|(_, x)| self.rv(x)),
                EK::Call(f, args) => {
                    self.rv(f);
                    args.iter().for_each(|x| self.rv(x));
                }
            }
        }
    }
    let mut out = HashSet::new();
    let mut cand: HashMap<(u32, u32), Vec<u32>> = HashMap::new();
    let mut dirty = HashSet::new();
    // An address in the initialiser of an object that can be read escapes; the addresses in an
    // object nothing reads go nowhere.
    for g in readable_globals(prog, present) {
        for (_, sym, _) in prog.globals[g as usize].init.iter().flat_map(|i| &i.relocs) {
            if let SymRef::Global(i) = sym {
                out.insert(*i);
            }
        }
    }
    for (fid, f) in prog.funcs.iter().enumerate() {
        let Some(body) = &f.body else { continue };
        let mut w = W {
            f: fid as u32,
            out: &mut out,
            cand: &mut cand,
            dirty: &mut dirty,
        };
        for b in &body.blocks {
            for op in &b.ops {
                match &op.kind {
                    OpKind::Eval(e) => w.rv(e),
                    OpKind::Init { var, items, .. } => match &items[..] {
                        [(0, x)] => w.hold(*var, x),
                        _ => items.iter().for_each(|(_, x)| w.rv(x)),
                    },
                }
            }
            match &b.term {
                Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => w.rv(e),
                _ => {}
            }
        }
    }
    let mut holders = HashMap::new();
    for (k, gs) in cand {
        if dirty.contains(&k) {
            out.extend(gs);
        } else {
            holders.insert(k, gs);
        }
    }
    (out, holders)
}

/// Globals that the program writes by name only, always with the same integer constant: global
/// -> that constant.  (A global also written otherwise is absent.)
fn single_constant_stores(prog: &Program) -> HashMap<u32, u64> {
    fn walk(e: &Expr, seen: &mut HashMap<u32, Option<u64>>) {
        let mut note = |g: u32, v: Option<u64>| {
            let e = seen.entry(g).or_insert(v);
            if *e != v {
                *e = None;
            }
        };
        match &e.kind {
            EK::Assign(a, b) => {
                if let EK::Global(g) = a.kind {
                    let mut r: &Expr = b;
                    while let EK::Cast(x) = &r.kind {
                        r = x;
                    }
                    note(
                        g,
                        if let EK::Const(c) = r.kind {
                            Some(c & 0xff)
                        } else {
                            None
                        },
                    );
                }
            }
            EK::AssignOp(a, ..) => {
                if let EK::Global(g) = a.kind {
                    note(g, None);
                }
            }
            _ => {}
        }
        for x in subexprs(e) {
            walk(x, seen);
        }
    }
    let mut seen: HashMap<u32, Option<u64>> = HashMap::new();
    for f in &prog.funcs {
        let Some(body) = &f.body else { continue };
        for b in &body.blocks {
            for op in &b.ops {
                match &op.kind {
                    OpKind::Eval(e) => walk(e, &mut seen),
                    OpKind::Init { items, .. } => items.iter().for_each(|(_, x)| walk(x, &mut seen)),
                }
            }
            if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &b.term {
                walk(e, &mut seen);
            }
        }
    }
    seen.into_iter().filter_map(|(g, v)| Some((g, v?))).collect()
}

/// The direct operands of an expression.
fn subexprs(e: &Expr) -> Vec<&Expr> {
    match &e.kind {
        EK::Const(_)
        | EK::FConst(_)
        | EK::Str(_)
        | EK::Local(_)
        | EK::Global(_)
        | EK::Func(_)
        | EK::Prev
        | EK::VlaLive(_) => vec![],
        EK::Alloca(a, ..) => vec![a],
        EK::Deref(a)
        | EK::Member(a, _)
        | EK::BitField(a, ..)
        | EK::Bits(a, ..)
        | EK::Addr(a)
        | EK::Load(a)
        | EK::Cast(a)
        | EK::Neg(a)
        | EK::BitNot(a)
        | EK::VaStart(a)
        | EK::VaArg(a)
        | EK::LogNot(a) => vec![a],
        EK::Bin(_, a, b)
        | EK::PtrAdd(a, b, _)
        | EK::PtrDiff(a, b, _)
        | EK::LogAnd(a, b)
        | EK::LogOr(a, b)
        | EK::Comma(a, b)
        | EK::Assign(a, b)
        | EK::AssignOp(a, b, _) => vec![a, b],
        EK::Cond(a, b, c) => vec![a, b, c],
        EK::Compound { items, .. } => items.iter().map(|(_, x)| x).collect(),
        EK::Call(f, args) => std::iter::once(&**f).chain(args.iter()).collect(),
        EK::Asm(a) => a.outputs.iter().chain(&a.inputs).map(|o| &o.expr).collect(),
    }
}

/// Least and greatest value of integer type `t`.
fn type_range(p: &Program, t: TypeId) -> Option<(i128, i128)> {
    let bits = match p.ty(p.unqual(t)) {
        Type::Int { size, .. } => *size as u32 * 8,
        Type::Bool => return Some((0, 1)),
        _ => return None,
    };
    Some(if p.is_signed(t) {
        (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
    } else {
        (0, (1i128 << bits) - 1)
    })
}

/// The values an expression of integer type can take, as far as its form says.
fn expr_range(p: &Program, e: &Expr) -> Option<(i128, i128)> {
    let full = type_range(p, e.ty)?;
    let fits = |r: (i128, i128)| r.0 >= full.0 && r.1 <= full.1;
    let r = match &e.kind {
        EK::Const(c) => {
            let bits = p.bits(e.ty) as u32;
            let v = if bits >= 64 {
                *c as i64 as i128
            } else {
                (*c & ((1u64 << bits) - 1)) as i128
            };
            let v = if p.is_signed(e.ty) && bits < 128 && v >= 1i128 << (bits - 1) {
                v - (1i128 << bits)
            } else {
                v
            };
            (v, v)
        }
        EK::Cast(x) => expr_range(p, x).filter(|&r| fits(r)).unwrap_or(full),
        EK::Bin(BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le, ..) | EK::LogAnd(..) | EK::LogOr(..) | EK::LogNot(_) => {
            (0, 1)
        }
        EK::Cond(_, a, b) => match (expr_range(p, a), expr_range(p, b)) {
            (Some(x), Some(y)) => (x.0.min(y.0), x.1.max(y.1)),
            _ => full,
        },
        _ => full,
    };
    Some(if fits(r) { r } else { full })
}

/// Is `v`, the new value of a read-modify-write, the old value shifted right (`x >>= n`)?  The
/// result lies between 0 and the old value, so a range that holds the old value and 0 also
/// holds the new one (and converting it back to the object's type keeps it).  The old value may
/// be converted before the shift, but only to a type that holds every value of its own.
fn shifted_right(p: &Program, v: &Expr) -> bool {
    let v = match &v.kind {
        EK::Cast(x) => x,
        _ => v,
    };
    let EK::Bin(BinOp::Shr, x, _) = &v.kind else {
        return false;
    };
    let mut x: &Expr = x;
    while let EK::Cast(inner) = &x.kind {
        match (type_range(p, inner.ty), type_range(p, x.ty)) {
            (Some(a), Some(b)) if b.0 <= a.0 && a.1 <= b.1 => x = inner,
            _ => return false,
        }
    }
    matches!(x.kind, EK::Prev)
}

/// Statics that only stores by name write (their address does not escape and no local pointer
/// holds it), with the range of values those stores and the initial value span: at the entry
/// of every function the object holds a value in that range.  Compilers rely on it (clang
/// tracks the values stored to an internal global, then for instance computes a signed
/// remainder of a static that is never negative as an unsigned one).
fn static_ranges(
    prog: &Program,
    escaping: &HashSet<u32>,
    holders: &HashMap<(u32, u32), Vec<u32>>,
) -> HashMap<u32, (i128, i128)> {
    fn walk(p: &Program, e: &Expr, seen: &mut HashMap<u32, Option<(i128, i128)>>) {
        let mut note = |g: u32, r: Option<(i128, i128)>| {
            let e = seen.entry(g).or_insert(r);
            *e = match (*e, r) {
                (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
                _ => None,
            };
        };
        match &e.kind {
            EK::Assign(a, b) => {
                if let EK::Global(g) = a.kind {
                    note(g, expr_range(p, b));
                }
            }
            EK::AssignOp(a, b, _) => {
                if let EK::Global(g) = a.kind {
                    note(g, shifted_right(p, b).then_some((0, 0)));
                }
            }
            _ => {}
        }
        for x in subexprs(e) {
            walk(p, x, seen);
        }
    }
    let held: HashSet<u32> = holders.values().flatten().copied().collect();
    let mut seen: HashMap<u32, Option<(i128, i128)>> = HashMap::new();
    for f in &prog.funcs {
        let Some(body) = &f.body else { continue };
        for b in &body.blocks {
            for op in &b.ops {
                match &op.kind {
                    OpKind::Eval(e) => walk(prog, e, &mut seen),
                    OpKind::Init { items, .. } => items.iter().for_each(|(_, x)| walk(prog, x, &mut seen)),
                }
            }
            if let Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) = &b.term {
                walk(prog, e, &mut seen);
            }
        }
    }
    let mut out = HashMap::new();
    for (i, g) in prog.globals.iter().enumerate() {
        let gi = i as u32;
        if !g.is_static || !g.defined || g.is_volatile || escaping.contains(&gi) || held.contains(&gi) {
            continue;
        }
        let Some(full) = type_range(prog, g.ty) else { continue };
        let Some(size) = prog.size_of(g.ty).filter(|&s| (1..=8).contains(&s)) else {
            continue;
        };
        // The initial value, little-endian, sign-extended for a signed type.
        let mut bytes = g.init.as_ref().map(|i| i.bytes.clone()).unwrap_or_default();
        if g.init.as_ref().is_some_and(|i| !i.relocs.is_empty()) {
            continue;
        }
        bytes.resize(size as usize, 0);
        let raw = bytes.iter().rev().fold(0u128, |v, &b| v << 8 | b as u128) as i128;
        let bits = size * 8;
        let init = if prog.is_signed(g.ty) && raw >= 1i128 << (bits - 1) {
            raw - (1i128 << bits)
        } else {
            raw
        };
        let r = match seen.get(&gi) {
            None => (init, init),
            Some(None) => continue,
            Some(Some(r)) => (r.0.min(init), r.1.max(init)),
        };
        if r != full {
            out.insert(gi, r);
        }
    }
    out
}

/// A local pointer that may hold addresses of sealed objects: (function, local).
type Holder = Option<(u32, u32)>;

/// The local pointer an access path dereferences, if its pointer is one: `l->m`, `l[i]`.
fn root_local(ptr: &Expr) -> Option<u32> {
    let mut q = ptr;
    while let EK::Cast(x) | EK::PtrAdd(x, ..) = &q.kind {
        q = x;
    }
    match &q.kind {
        EK::Load(l) => match l.kind {
            EK::Local(i) => Some(i),
            _ => None,
        },
        _ => None,
    }
}

/// Uses of globals other than access by name: reads only, or also writes when `writes`.
fn globals_used(prog: &Program, writes: bool) -> HashSet<u32> {
    fn lv(e: &Expr, out: &mut HashSet<u32>, w: bool) {
        // `e` is an lvalue accessed by name: only read, or (unless `w`) also written.
        match &e.kind {
            EK::Global(_) => {}
            EK::Member(b, _) | EK::BitField(b, ..) => lv(b, out, w),
            EK::Deref(ptr) => {
                // Element of an array: `*(&array + index)`.
                let mut q: &Expr = ptr;
                loop {
                    match &q.kind {
                        EK::PtrAdd(inner, idx, _) => {
                            rv(idx, out, w);
                            q = inner;
                        }
                        EK::Cast(inner) => q = inner,
                        _ => break,
                    }
                }
                match &q.kind {
                    EK::Addr(inner) => lv(inner, out, w),
                    _ => rv(q, out, w),
                }
            }
            _ => rv(e, out, w),
        }
    }
    fn rv(e: &Expr, out: &mut HashSet<u32>, w: bool) {
        match &e.kind {
            EK::Global(g) => {
                out.insert(*g);
            }
            EK::Load(l) => lv(l, out, w),
            EK::Const(_) | EK::FConst(_) | EK::Str(_) | EK::Local(_) | EK::Func(_) | EK::Prev | EK::VlaLive(_) => {}
            EK::Deref(a)
            | EK::Member(a, _)
            | EK::BitField(a, ..)
            | EK::Bits(a, ..)
            | EK::Addr(a)
            | EK::Cast(a)
            | EK::Neg(a)
            | EK::BitNot(a)
            | EK::VaStart(a)
            | EK::VaArg(a)
            | EK::Alloca(a, ..)
            | EK::LogNot(a) => rv(a, out, w),
            EK::Bin(_, a, b)
            | EK::PtrAdd(a, b, _)
            | EK::PtrDiff(a, b, _)
            | EK::LogAnd(a, b)
            | EK::LogOr(a, b)
            | EK::Comma(a, b) => {
                rv(a, out, w);
                rv(b, out, w);
            }
            EK::Assign(a, b) | EK::AssignOp(a, b, _) => {
                if w {
                    rv(a, out, w);
                } else {
                    lv(a, out, w);
                }
                rv(b, out, w);
            }
            EK::Cond(a, b, c) => {
                rv(a, out, w);
                rv(b, out, w);
                rv(c, out, w);
            }
            EK::Compound { items, .. } => items.iter().for_each(|(_, x)| rv(x, out, w)),
            EK::Call(f, args) => {
                rv(f, out, w);
                args.iter().for_each(|x| rv(x, out, w));
            }
            EK::Asm(a) => a.outputs.iter().chain(&a.inputs).for_each(|o| rv(&o.expr, out, w)),
        }
    }
    let mut out = HashSet::new();
    for g in &prog.globals {
        if let Some(init) = &g.init {
            for (_, sym, _) in &init.relocs {
                if let SymRef::Global(i) = sym {
                    out.insert(*i);
                }
            }
        }
    }
    for f in &prog.funcs {
        let Some(body) = &f.body else { continue };
        for b in &body.blocks {
            for op in &b.ops {
                match &op.kind {
                    OpKind::Eval(e) => rv(e, &mut out, writes),
                    OpKind::Init { items, .. } => items.iter().for_each(|(_, x)| rv(x, &mut out, writes)),
                }
            }
            match &b.term {
                Term::Br(e, ..) | Term::Switch(e, ..) | Term::Ret(Some(e)) => rv(e, &mut out, writes),
                _ => {}
            }
        }
    }
    out
}

/// An access of `n` bytes at `a` through a pointer of unknown origin, and an object of `size`
/// bytes at `base` that the source accesses by name: an access lies within one object, so the
/// source has defined behaviour only if the access lies inside the object or entirely outside
/// it, and only outside if the object is sealed (no pointer to it can exist).
fn inside_or_apart(ctx: &mut Ctx, a: T, n: u32, base: T, size: u32, sealed: bool) {
    if n <= 1 && !sealed {
        return;
    }
    let d1 = ctx.tm.sub(a, base);
    let s1 = ctx.tm.konst(32, size as u64);
    let in1 = ctx.tm.ult(d1, s1);
    let d2 = ctx.tm.sub(base, a);
    let s2 = ctx.tm.konst(32, n as u64);
    let in2 = ctx.tm.ult(d2, s2);
    let any = ctx.tm.or(in1, in2);
    let mut ok = ctx.tm.not(any);
    if !sealed && size >= n {
        let room = ctx.tm.konst(32, (size - n) as u64);
        let inside = ctx.tm.ule(d1, room);
        ok = ctx.tm.or(ok, inside);
    }
    if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
        ctx.ub.push(ok);
    }
}

/// Addresses given to frozen objects the binary has no symbol for (the compiler folded every use).
const FROZEN_BASE: u32 = 0xf7f0_0000;

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

impl<'a> CEnv<'a> {
    pub fn new(prog: &'a Program, image: &Image) -> CEnv<'a> {
        let binding = bind_symbols(prog, image);
        let mut func_addr = Vec::new();
        let mut addr_to_func = HashMap::new();
        let mut ext_funcs = HashMap::new();
        for (i, f) in prog.funcs.iter().enumerate() {
            let a = if f.body.is_some() {
                binding.funcs[i]
            } else {
                // Defined elsewhere: a function of a linked image, or an undefined symbol of an object file.
                let a = image.func(&f.name).map(|s| s.addr).or_else(|| {
                    let mut it = image.externals.iter().filter(|(_, n)| **n == *f.name);
                    match (it.next(), it.next()) {
                        (Some((a, _)), None) => Some(*a & !1),
                        _ => None,
                    }
                });
                if let Some(a) = a {
                    ext_funcs.insert(a | 1, i as u32);
                }
                a
            };
            if let Some(a) = a
                && f.body.is_some()
            {
                addr_to_func.insert(a, i as u32);
            }
            func_addr.push(a);
        }
        let mut targets: Vec<(u32, u32)> = addr_to_func.iter().map(|(a, f)| (*a, *f)).collect();
        targets.sort_unstable();
        let mut ghost_funcs = HashMap::new();
        if image.relocatable {
            for (i, f) in prog.funcs.iter().enumerate() {
                let named = |s: &crate::image::Symbol| s.name == *f.name || strip_unique(&s.name, true) == &*f.name;
                if f.body.is_some()
                    && func_addr[i].is_none()
                    && !binding.ambiguous.iter().any(|(j, _)| *j as usize == i)
                    && !image.symbols.iter().any(named)
                {
                    let a = GHOST_FUNCS.start + 16 * ghost_funcs.len() as u32;
                    if GHOST_FUNCS.contains(&a) {
                        ghost_funcs.insert(i as u32, a);
                        addr_to_func.insert(a, i as u32);
                    }
                }
            }
        }
        let global_addr = binding.globals;
        // Where each string literal lives.  A literal an initialised object points to is where
        // the binary's copy of that object points, provided the source's bytes are there.  Any
        // other literal is looked up by content, outside the named objects (an object may hold
        // the same bytes without being the literal); the comparison of pointer values later
        // accepts any read-only copy of the same bytes, so the choice among copies is immaterial.
        let mut str_addr: Vec<Option<u32>> = vec![None; prog.strings.len()];
        let mut data_notes: Vec<String> = Vec::new();
        for (i, g) in prog.globals.iter().enumerate() {
            let (Some(addr), Some(init), true) = (global_addr[i], &g.init, g.defined) else {
                continue;
            };
            for (off, target, add) in &init.relocs {
                let SymRef::Str(sid) = target else { continue };
                let lit = &prog.strings[*sid as usize];
                let Some(ptr) = image.read(addr.wrapping_add(*off), 4) else {
                    continue;
                };
                let at = u32::from_le_bytes([ptr[0], ptr[1], ptr[2], ptr[3]]).wrapping_sub(*add as u32);
                if image.read_const(at, lit.len() as u32) == Some(&lit[..]) {
                    str_addr[*sid as usize] = Some(at);
                } else {
                    data_notes.push(format!(
                        "{}: the pointer at offset {off} does not point to the string literal \"{}\"",
                        g.name,
                        lit.escape_ascii().to_string().trim_end_matches("\\x00")
                    ));
                }
            }
        }
        let in_object = |a: u32| {
            image
                .symbols
                .iter()
                .any(|s| s.kind == SymKind::Object && s.size > 0 && a >= s.addr && a - s.addr < s.size)
        };
        for (i, lit) in prog.strings.iter().enumerate() {
            if str_addr[i].is_some() || lit.is_empty() {
                continue;
            }
            str_addr[i] = image.segments.iter().filter(|seg| !seg.writable).find_map(|seg| {
                let mut from = 0;
                while let Some(o) = find_bytes(&seg.data[from..], lit) {
                    let a = seg.addr + (from + o) as u32;
                    if !in_object(a) {
                        return Some(a);
                    }
                    from += o + 1;
                }
                None
            });
        }
        let mut global_addr = global_addr;
        // An object whose symbol is smaller than the source's object is stored in a
        // representation of the compiler's own (LLVM shrinks a static that only ever holds its
        // initial value and one other constant to a flag): its bytes cannot be compared.
        // For a one-byte object the flag has the object's size; it shows by its initial value
        // (the flag starts clear) or by the stores (one constant, which the flag cannot hold).
        let present: Vec<bool> = func_addr.iter().map(Option::is_some).collect();
        let (escaping, holders) = escapes(prog, &present);
        let flag_stores = single_constant_stores(prog);
        for (i, g) in prog.globals.iter().enumerate() {
            let Some(a) = global_addr[i] else { continue };
            let Some(size) = prog.size_of(g.ty) else { continue };
            let smaller = image
                .symbols
                .iter()
                .any(|s| s.addr == a && s.kind == SymKind::Object && s.size > 0 && s.size < size);
            let init = g.init.as_ref().and_then(|i| i.bytes.first().copied()).unwrap_or(0);
            let byte_flag = g.is_static
                && size == 1
                && !g.is_volatile
                && !escaping.contains(&(i as u32))
                && ((init != 0 && image.read(a, 1) == Some(&[0][..]))
                    || flag_stores.get(&(i as u32)).is_some_and(|&c| c > 1 && c != init as u64));
            if smaller || byte_flag {
                global_addr[i] = None;
            }
        }
        let touched = touched_globals(prog);
        let frozen_ids: Vec<usize> = (0..prog.globals.len())
            .filter(|&i| {
                let g = &prog.globals[i];
                g.is_static && g.defined && !g.is_volatile && !touched.contains(&(i as u32))
            })
            .collect();
        // A frozen object without a symbol gets an address of its own: nothing but its contents matters.
        let mut next = FROZEN_BASE;
        for &i in &frozen_ids {
            if global_addr[i].is_none() && image.object(&prog.globals[i].name).is_none() {
                global_addr[i] = Some(next);
                next += prog.size_of(prog.globals[i].ty).unwrap_or(4).next_multiple_of(16) + 16;
            }
        }
        // So does a constant the binary does not contain although its address is taken (the
        // compiler folded every use, and the pointers to it with them): its contents cannot
        // change, and a pointer to it that reaches a comparison is reported as unsupported.
        let mut frozen_ids = frozen_ids;
        for (i, g) in prog.globals.iter().enumerate() {
            if g.is_const && g.defined && !g.is_volatile && global_addr[i].is_none() && image.object(&g.name).is_none()
            {
                global_addr[i] = Some(next);
                next += prog.size_of(g.ty).unwrap_or(4).next_multiple_of(16) + 16;
                if !frozen_ids.contains(&i) {
                    frozen_ids.push(i);
                }
            }
        }
        // A symbol that may be this object, under its own name or a compiler-made variant of it
        // (`name.N`, `function.name`).
        let may_name = |sym: &str, name: &str| {
            sym == name
                || sym.strip_prefix(name).is_some_and(|r| r.starts_with('.'))
                || sym.strip_suffix(name).is_some_and(|r| r.ends_with('.'))
                || sym.contains(&format!(".{name}."))
        };
        let ghosts: HashSet<u32> = if image.relocatable {
            (0..prog.globals.len())
                .filter(|&i| {
                    let g = &prog.globals[i];
                    g.is_static
                        && g.defined
                        && !g.is_volatile
                        && !g.is_const
                        && global_addr[i].is_none()
                        && prog.size_of(g.ty).is_some_and(|s| s > 0 && s <= 4096)
                        && !image.symbols.iter().any(|s| may_name(&s.name, &g.name))
                })
                .map(|i| i as u32)
                .collect()
        } else {
            HashSet::new()
        };
        let ranges = static_ranges(prog, &escaping, &holders)
            .into_iter()
            .filter_map(|(g, (lo, hi))| {
                let gl = &prog.globals[g as usize];
                Some((
                    global_addr[g as usize]?,
                    prog.size_of(gl.ty)? as u8,
                    prog.is_signed(gl.ty),
                    lo,
                    hi,
                ))
            })
            .collect();
        let sealed: HashMap<u32, (u32, u32)> = (0..prog.globals.len())
            .filter_map(|i| {
                let g = &prog.globals[i];
                let size = prog.size_of(g.ty).filter(|&s| s > 0)?;
                (g.is_static && g.defined && !escaping.contains(&(i as u32)))
                    .then_some((i as u32, (global_addr[i]?, size)))
            })
            .collect();
        let mut env = CEnv {
            prog,
            ghosts,
            sealed,
            holders,
            ranges,
            global_addr,
            func_addr,
            str_addr,
            rom: Vec::new(),
            rom_ranges: Vec::new(),
            no_store: Vec::new(),
            ro_segments: Vec::new(),
            addr_to_func,
            ext_funcs,
            targets,
            frozen: Vec::new(),
            ambiguous: binding.ambiguous,
            ghost_funcs,
            data_notes,
            callable: Vec::new(),
            replaceable: Vec::new(),
            hosted: crate::c::target::Target::for_image(image).hosted != Some(false),
            typed_memory: false,
            asm_target: asm::asm_target(image),
            profile: image.profile,
        };
        // An object cverif placed itself whose contents cannot be built (it points to something
        // without an address) is not located after all: its contents would otherwise be
        // arbitrary memory that nothing flags.
        loop {
            let lost: Vec<usize> = frozen_ids
                .iter()
                .copied()
                .filter(|&i| {
                    env.global_addr[i].is_some_and(|a| NO_BINARY_ADDRESS.contains(&a))
                        && env.init_bytes(i as u32).is_none()
                })
                .collect();
            if lost.is_empty() {
                break;
            }
            for i in lost {
                env.global_addr[i] = None;
            }
        }
        for &i in &frozen_ids {
            if let (Some(addr), Some(bytes)) = (env.global_addr[i], env.init_bytes(i as u32)) {
                env.rom.push((addr, bytes.clone()));
                env.frozen.push((addr, bytes));
            }
        }
        for (i, s) in prog.strings.iter().enumerate() {
            if let Some(a) = env.str_addr[i] {
                env.rom.push((a, s.to_vec()));
            }
        }
        for (i, g) in prog.globals.iter().enumerate() {
            if !g.is_const || !g.defined {
                continue;
            }
            let Some(addr) = env.global_addr[i] else { continue };
            if let Some(bytes) = env.init_bytes(i as u32) {
                env.rom.push((addr, bytes));
            }
        }
        env.ro_segments = (image.segments.iter())
            .filter(|s| !s.writable)
            .map(|s| (s.addr, s.addr + s.data.len() as u32))
            .collect();
        env.merge_rom_ranges();
        env
    }

    fn merge_rom_ranges(&mut self) {
        let mut ranges: Vec<(u32, u32)> = self
            .rom
            .iter()
            .filter(|(_, b)| !b.is_empty())
            .map(|(a, b)| (*a, a + b.len() as u32))
            .collect();
        ranges.sort_unstable();
        self.rom_ranges.clear();
        for (lo, hi) in ranges {
            match self.rom_ranges.last_mut() {
                // Alignment gaps between constants are not objects either: merge across small gaps.
                Some(last) if lo <= last.1 + 8 => last.1 = last.1.max(hi),
                _ => self.rom_ranges.push((lo, hi)),
            }
        }
        self.no_store.clear();
        for i in 0..self.rom_ranges.len() {
            let (lo, hi) = self.rom_ranges[i];
            let seg = self.ro_segments.iter().find(|s| lo >= s.0 && hi <= s.1);
            let r = seg.map_or((lo, hi), |&s| s);
            if !self.no_store.contains(&r) {
                self.no_store.push(r);
            }
        }
    }

    /// Place (or displace, or with `None` remove) source function `fid`, whatever the symbol
    /// table says: discovery decides by proof which code a function is.
    pub fn set_func(&mut self, fid: u32, addr: Option<u32>) {
        if let Some(old) = self.func_addr[fid as usize].take() {
            if self.addr_to_func.get(&old) == Some(&fid) {
                self.addr_to_func.remove(&old);
            }
            self.targets.retain(|t| t.1 != fid);
        }
        self.ambiguous.retain(|a| a.0 != fid);
        if let Some(a) = addr {
            self.bind_func(fid, a);
        }
    }

    /// Place object `gid` at `addr`, whatever the symbol table says.  String literals its
    /// initialiser points to are then where the image's copy of the object points, as for an
    /// object placed by its symbol.
    pub fn set_global(&mut self, image: &Image, gid: u32, addr: u32) {
        let g = &self.prog.globals[gid as usize];
        let old = self.global_addr[gid as usize].replace(addr);
        let mut was_frozen = false;
        if let Some(old) = old {
            was_frozen = self.frozen.iter().any(|r| r.0 == old);
            self.rom.retain(|r| r.0 != old);
            self.frozen.retain(|r| r.0 != old);
        }
        for (off, target, add) in g.init.iter().flat_map(|i| &i.relocs) {
            let SymRef::Str(sid) = target else { continue };
            let lit = &self.prog.strings[*sid as usize];
            let Some(ptr) = image.read(addr.wrapping_add(*off), 4) else {
                continue;
            };
            let at = u32::from_le_bytes([ptr[0], ptr[1], ptr[2], ptr[3]]).wrapping_sub(*add as u32);
            if image.read_const(at, lit.len() as u32) == Some(&lit[..]) && self.str_addr[*sid as usize] != Some(at) {
                self.str_addr[*sid as usize] = Some(at);
                self.rom.push((at, lit.to_vec()));
            }
        }
        if g.defined
            && (g.is_const || was_frozen)
            && let Some(bytes) = self.init_bytes(gid)
        {
            if was_frozen {
                self.frozen.push((addr, bytes.clone()));
            }
            self.rom.push((addr, bytes));
        }
        self.merge_rom_ranges();
    }

    /// Does the image hold the initial value of object `gid` at `at`?  Pointers to string
    /// literals may point to any copy of the literal.
    pub fn matches_at(&self, image: &Image, gid: u32, at: u32) -> bool {
        let g = &self.prog.globals[gid as usize];
        let Some(size) = self.prog.size_of(g.ty) else {
            return false;
        };
        let Some(have) = image.read_const(at, size) else {
            return false;
        };
        let mut want = g.init.as_ref().map(|i| i.bytes.clone()).unwrap_or_default();
        want.resize(size as usize, 0);
        let mut skip = vec![false; size as usize];
        for (off, target, add) in g.init.iter().flat_map(|i| &i.relocs) {
            let o = *off as usize;
            let Some(w) = have.get(o..o + 4) else { return false };
            let w = u32::from_le_bytes([w[0], w[1], w[2], w[3]]).wrapping_sub(*add as u32);
            let ok = match target {
                SymRef::Str(s) => {
                    let lit = &self.prog.strings[*s as usize];
                    image.read_const(w, lit.len() as u32) == Some(&lit[..])
                }
                SymRef::Global(i) => self.global_addr[*i as usize] == Some(w),
                SymRef::Func(i) => self.func_addr[*i as usize].map(|a| a | 1) == Some(w),
            };
            if !ok {
                return false;
            }
            skip[o..o + 4].fill(true);
        }
        (0..size as usize).all(|i| skip[i] || want[i] == have[i])
    }

    /// Is `addr` an address this environment invented for an object the binary does not contain?
    pub fn is_synthetic(&self, addr: u32) -> bool {
        NO_BINARY_ADDRESS.contains(&addr)
    }

    /// Record that source function `fid` is the code at `addr`.
    pub fn bind_func(&mut self, fid: u32, addr: u32) {
        self.func_addr[fid as usize] = Some(addr);
        self.addr_to_func.insert(addr, fid);
        self.targets.push((addr, fid));
        self.targets.sort_unstable();
    }

    /// Initial bytes of a defined global with relocations resolved; None if a referenced address is unknown.
    pub fn init_bytes(&self, g: u32) -> Option<Vec<u8>> {
        let gl = &self.prog.globals[g as usize];
        let size = self.prog.size_of(gl.ty)? as usize;
        let Some(init) = &gl.init else {
            return Some(vec![0; size]);
        };
        // Longer than the type when a flexible array member is initialised.
        let mut bytes = init.bytes.clone();
        if bytes.len() < size {
            bytes.resize(size, 0);
        }
        for (off, sym, add) in &init.relocs {
            let base = match sym {
                SymRef::Global(i) => self.global_addr[*i as usize]?,
                SymRef::Func(i) => self.func_addr[*i as usize].or_else(|| self.ghost_funcs.get(i).copied())? | 1,
                SymRef::Str(i) => self.str_addr[*i as usize]?,
            };
            let v = base.wrapping_add(*add as u32);
            bytes
                .get_mut(*off as usize..*off as usize + 4)?
                .copy_from_slice(&v.to_le_bytes());
        }
        Some(bytes)
    }

    fn rom_read(&self, addr: u32, size: u8) -> Option<u64> {
        for (base, bytes) in &self.rom {
            if addr >= *base && (addr - base) as usize + size as usize <= bytes.len() {
                let o = (addr - base) as usize;
                let mut v = 0u64;
                for i in (0..size as usize).rev() {
                    v = v << 8 | bytes[o + i] as u64;
                }
                return Some(v);
            }
        }
        None
    }

    fn in_rom(&self, addr: u32) -> bool {
        self.rom
            .iter()
            .any(|(b, d)| addr >= *b && ((addr - b) as usize) < d.len())
    }

    /// Value of never-written memory as seen by the C program.
    pub fn initial(&self, ctx: &mut Ctx, addr: T, size: u8, epoch: u32) -> T {
        if ctx.region(addr).is_some() {
            return ctx.tm.load(UNINIT_EPOCH, addr, size);
        }
        let (_, k) = ctx.tm.linear(addr);
        if self.in_rom(k as u32) {
            if let Some(a) = ctx.unique_value(addr)
                && let Some(v) = self.rom_read(a as u32, size)
            {
                return ctx.tm.konst(size * 8, v);
            }
            return ctx.tm.load(0, addr, size);
        }
        ctx.tm.load(epoch, addr, size)
    }
}

/// Result of comparing two constant byte strings with `strcmp`/`memcmp`: zero when equal, otherwise
/// a symbol of which only the sign is known.  The symbol is named after the operands so that the
/// machine side, should it make the same library call, obtains the same value.
pub fn compare_result(ctx: &mut Ctx, a: &[u8], b: &[u8]) -> T {
    let zero = ctx.tm.konst(32, 0);
    if a == b {
        return zero;
    }
    let hex = |s: &[u8]| s.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let v = ctx.named_sym(&format!("cmp:{}:{}", hex(a), hex(b)), 32);
    ctx.unspecified.insert(v);
    let sign = if a < b {
        ctx.tm.slt(v, zero)
    } else {
        ctx.tm.slt(zero, v)
    };
    // A fact about the library function, recorded with the path's side conditions.
    if !ctx.ub.contains(&sign) {
        ctx.ub.push(sign);
    }
    v
}

/// The bytes before the first NUL in `s`, as `strcmp` sees them.
pub fn c_str(s: &[u8]) -> Option<&[u8]> {
    s.iter().position(|&b| b == 0).map(|n| &s[..n])
}

/// Leading zeros of a 64-bit value as a 32-bit count.
fn clz64(ctx: &mut Ctx, v: T) -> T {
    let hi = ctx.tm.extract(v, 32, 32);
    let lo = ctx.tm.extract(v, 0, 32);
    let hz = ctx.tm.nonzero(hi);
    let a = ctx.tm.clz(hi);
    let b = ctx.tm.clz(lo);
    let b = ctx.tm.add_const(b, 32);
    ctx.tm.ite(hz, a, b)
}

/// Trailing zeros (of a non-zero 32- or 64-bit value) as a 32-bit count: the lowest set bit
/// `v & -v` has `width - 1 - ctz` leading zeros.
fn ctz(ctx: &mut Ctx, v: T) -> T {
    let w = ctx.tm.width(v);
    let n = ctx.tm.neg(v);
    let low = ctx.tm.and(v, n);
    let lz = if w == 64 { clz64(ctx, low) } else { ctx.tm.clz(low) };
    let k = ctx.tm.konst(32, w as u64 - 1);
    ctx.tm.sub(k, lz)
}

/// Number of set bits as a 32-bit count.
fn popcount(ctx: &mut Ctx, v: T) -> T {
    let w = ctx.tm.width(v);
    let mut terms = Vec::with_capacity(w as usize);
    for i in 0..w {
        let b = ctx.tm.extract(v, i, 1);
        terms.push((ctx.tm.zext(b, 32), 1u64));
    }
    ctx.tm.mk_sum(32, terms, 0)
}

/// Assigning an object to one that partly overlaps it is undefined (C11 6.5.16.1p3), as is
/// memcpy between overlapping objects: record that the two are identical or disjoint.
/// Whether an object of type `outer` may hold an object of type `inner`: the same type, an
/// array or structure with such a member, or a large enough character array or a union,
/// which are routinely reused as storage for anything.
fn may_contain(p: &Program, outer: TypeId, inner: TypeId) -> bool {
    let outer = p.unqual(outer);
    if outer == inner {
        return true;
    }
    match p.ty(outer) {
        Type::Array(el, _) if matches!(p.ty(p.unqual(*el)), Type::Int { size: 1, .. }) => {
            p.size_of(outer).is_none_or(|n| n >= p.size_of(inner).unwrap_or(0))
        }
        Type::Array(el, _) => may_contain(p, *el, inner),
        Type::Record(r) => {
            let r = &p.records[*r as usize];
            r.is_union || r.fields.iter().any(|f| may_contain(p, f.ty, inner))
        }
        _ => false,
    }
}

/// The least number of characters `printf` produces for a format: the literal characters
/// plus what each conversion cannot go below.  Anything not understood counts as nothing.
fn printf_min_len(fmt: &[u8]) -> u32 {
    let fmt = &fmt[..fmt.iter().position(|&c| c == 0).unwrap_or(fmt.len())];
    let (mut n, mut i) = (0u32, 0);
    while i < fmt.len() {
        if fmt[i] != b'%' {
            n += 1;
            i += 1;
            continue;
        }
        i += 1;
        while i < fmt.len() && b"-+ #0".contains(&fmt[i]) {
            i += 1;
        }
        let mut width = 0u32;
        while i < fmt.len() && fmt[i].is_ascii_digit() {
            width = width.saturating_mul(10).saturating_add((fmt[i] - b'0') as u32);
            i += 1;
        }
        let mut plain = true;
        if i < fmt.len() && fmt[i] == b'*' {
            i += 1;
        }
        if i < fmt.len() && fmt[i] == b'.' {
            plain = false;
            i += 1;
            while i < fmt.len() && (fmt[i].is_ascii_digit() || fmt[i] == b'*') {
                i += 1;
            }
        }
        while i < fmt.len() && b"hljztL".contains(&fmt[i]) {
            i += 1;
        }
        let least = match fmt.get(i) {
            Some(b'%') => 1,
            Some(b'd' | b'i' | b'u' | b'x' | b'X' | b'o' | b'c') if plain => 1,
            _ => 0,
        };
        n += least.max(width.min(4095));
        i += 1;
    }
    n.min(i32::MAX as u32)
}

fn no_partial_overlap(ctx: &mut Ctx, dst: T, src: T, size: u32) {
    if dst == src || size == 0 {
        return;
    }
    let n = ctx.tm.konst(32, size as u64);
    let d1 = ctx.tm.sub(dst, src);
    let d2 = ctx.tm.sub(src, dst);
    let a = ctx.tm.ult(d1, n);
    let b = ctx.tm.ult(d2, n);
    let same = ctx.tm.eq(dst, src);
    let far = ctx.tm.or(a, b);
    let far = ctx.tm.not(far);
    let ok = ctx.tm.or(same, far);
    if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
        ctx.ub.push(ok);
    }
}

/// Largest `alloca` block or variable-length array, in bytes: a program that allocates more
/// than its stack can hold has no defined behaviour, and no stack of a microcontroller holds
/// this much.  (The bound also keeps a frame well inside the megabyte below the entry stack
/// pointer that the machine model takes to be the function's own.)
pub const MAX_DYN: u32 = 0x1_0000;

/// Most objects of dynamic size created on one path.
const MAX_DYN_OBJECTS: u32 = 8;

/// Longest memset/memcpy that is modelled as individual memory writes.
pub const MAX_MEM_INLINE: u64 = 1024;

/// Fill `n` bytes at `dst` with `byte` (an 8-bit term).
pub fn mem_fill(ctx: &mut Ctx, mem: &mut Mem, dst: T, byte: T, n: u32) {
    let b2 = ctx.tm.concat(byte, byte);
    let b4 = ctx.tm.concat(b2, b2);
    let mut off = 0;
    while off < n {
        let (sz, v) = if n - off >= 4 {
            (4, b4)
        } else if n - off >= 2 {
            (2, b2)
        } else {
            (1, byte)
        };
        let a = ctx.tm.add_const(dst, off as u64);
        ctx.mem_write(mem, a, sz, v);
        off += sz as u32;
    }
}

struct Frame {
    func: u32,
    locals: Vec<T>,
    /// Objects allocated with `alloca` or for variable-length arrays; they die with the frame.
    allocas: Vec<T>,
    /// Live variable-length arrays: (declaration, object).
    vlas: Vec<(u32, T)>,
    /// Base of the variable-argument area of a variadic function.
    va: Option<T>,
}

/// Position, in the AAPCS argument word sequence (r0-r3 are words 0-3, the stack follows), of
/// the first variable argument of a function whose named parameters have the given shapes.
pub fn va_start_word(shapes: &[(u32, bool)], first_reg: u8) -> u32 {
    let mut next = first_reg as u32;
    for locs in crate::sym::arg_words(shapes, first_reg) {
        for l in locs {
            next = next.max(match l {
                crate::sym::WordLoc::Reg(n) => n as u32 + 1,
                crate::sym::WordLoc::Stack(off) => 4 + off / 4 + 1,
            });
        }
    }
    next
}

/// One access to world memory through a typed lvalue (or an untyped copy), for the aliasing
/// rules of the language.
#[derive(Clone, Debug)]
struct Access {
    seq: u64,
    addr: T,
    size: u32,
    /// Type of the object the access path starts from (what the dereferenced pointer points
    /// to, or the declared type), and type of the lvalue itself.
    base: TypeId,
    refty: TypeId,
    store: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    /// Character types: may be used to access any object.
    Char,
    Bool,
    /// Size, and whether it is `long` (distinct from `int` of the same size).
    Int(u8, bool),
    Float(u8),
    Ptr,
    Other,
}

fn class(p: &Program, t: TypeId) -> Class {
    match p.ty(p.unqual(t)) {
        Type::Int { size: 1, .. } => Class::Char,
        Type::Bool => Class::Bool,
        Type::Int { size, long, .. } => Class::Int(*size, *long),
        Type::Float { size } => Class::Float(*size),
        Type::Ptr(_) => Class::Ptr,
        _ => Class::Other,
    }
}

fn strip_arrays(p: &Program, mut t: TypeId) -> TypeId {
    while let Type::Array(e, _) = p.ty(p.unqual(t)) {
        t = *e;
    }
    p.unqual(t)
}

fn record_of(p: &Program, t: TypeId) -> Option<u32> {
    match p.ty(strip_arrays(p, t)) {
        Type::Record(r) => Some(*r),
        _ => None,
    }
}

/// Does record `a` contain an object of record type `b` (or is it `b`)?
fn record_contains_record(p: &Program, a: u32, b: u32, depth: u32) -> bool {
    p.records_may_match(a, b)
        || depth < 16
            && p.records[a as usize]
                .fields
                .iter()
                .any(|f| record_of(p, f.ty).is_some_and(|r| record_contains_record(p, r, b, depth + 1)))
}

/// Does record `r` contain a scalar of class `c` (or a character, which stands for anything)?
fn record_contains_class(p: &Program, r: u32, c: Class, depth: u32) -> bool {
    p.records[r as usize].fields.iter().any(|f| match record_of(p, f.ty) {
        Some(inner) => depth < 16 && record_contains_class(p, inner, c, depth + 1),
        None => {
            let fc = class(p, strip_arrays(p, f.ty));
            fc == c || fc == Class::Char || fc == Class::Other
        }
    })
}

/// May two lvalues designate overlapping memory as far as their types are concerned
/// (C11 6.5p7, read the way GCC and clang implement it)?
fn types_may_alias(p: &Program, x: &Access, y: &Access) -> bool {
    let (rx, ry) = (class(p, x.refty), class(p, y.refty));
    // Members of two structure types neither of which is part of the other: GCC tells them
    // apart by the structure types alone, whatever the type of the members (a `uint8_t`
    // member included).
    if let (Some(a), Some(b)) = (record_of(p, x.base), record_of(p, y.base))
        && !record_contains_record(p, a, b, 0)
        && !record_contains_record(p, b, a, 0)
    {
        return false;
    }
    if rx == Class::Other || ry == Class::Other {
        return true;
    }
    // A member accessed through a structure (`p->c`) implies an object of that structure type,
    // also when the member is a character: an access of another scalar type overlaps it only if
    // the structure has a member of that type (GCC's alias sets and clang's TBAA agree).
    match (record_of(p, x.base), record_of(p, y.base)) {
        (Some(a), None) if rx == Class::Char && ry != Class::Char => return member_of_class(p, a, ry, 0),
        (None, Some(b)) if ry == Class::Char && rx != Class::Char => return member_of_class(p, b, rx, 0),
        _ => {}
    }
    if rx == Class::Char || ry == Class::Char {
        return true;
    }
    match (record_of(p, x.base), record_of(p, y.base)) {
        // Members of two structure types: only if one type is part of the other.
        (Some(a), Some(b)) => record_contains_record(p, a, b, 0) || record_contains_record(p, b, a, 0),
        (Some(a), None) => rx == ry && record_contains_class(p, a, ry, 0),
        (None, Some(b)) => rx == ry && record_contains_class(p, b, rx, 0),
        (None, None) => rx == ry,
    }
}

/// Does record `r` have an addressable member (at any depth) of class `c`?  Unlike
/// `record_contains_class`, a character member does not stand for every class, and bit-fields,
/// which no pointer can point to, do not count.
fn member_of_class(p: &Program, r: u32, c: Class, depth: u32) -> bool {
    p.records[r as usize]
        .fields
        .iter()
        .filter(|f| f.bits.is_none())
        .any(|f| match record_of(p, f.ty) {
            Some(inner) => depth >= 16 || member_of_class(p, inner, c, depth + 1),
            None => {
                let fc = class(p, strip_arrays(p, f.ty));
                fc == c || fc == Class::Other
            }
        })
}

/// May an object declared with type `obj` be accessed, in whole or in part, through an lvalue
/// of type `lv` (C11 6.5p7, the effective type of a declared object being its declared type)?
/// Character lvalues may access anything; a structure or union may be accessed through the
/// type of one of its members (a character member does not make every type allowed: the bytes
/// of the other members keep their own types).
fn may_hold(p: &Program, obj: TypeId, lv: TypeId) -> bool {
    let c = class(p, strip_arrays(p, lv));
    if matches!(c, Class::Char | Class::Other) {
        return true;
    }
    match record_of(p, obj) {
        Some(r) => member_of_class(p, r, c, 0),
        None => {
            let oc = class(p, strip_arrays(p, obj));
            oc == c || oc == Class::Other
        }
    }
}

/// The type an access path starts from: for `p->a.b[i]` the type `p` points to, for a
/// declared object its declared type.
fn access_base(e: &Expr) -> TypeId {
    match &e.kind {
        EK::Member(b, _) | EK::BitField(b, ..) => access_base(b),
        EK::Deref(ptr) => {
            let mut q: &Expr = ptr;
            while let EK::PtrAdd(inner, ..) = &q.kind {
                q = inner;
            }
            match &q.kind {
                EK::Addr(inner) => access_base(inner),
                _ => e.ty,
            }
        }
        _ => e.ty,
    }
}

/// Accesses remembered per path for the aliasing rules.
const MAX_ACCESSES: usize = 96;

/// Bounds of the object an lvalue belongs to: (base address, size in bytes).
type Bounds = Option<(T, u32)>;

pub struct CExec<'a> {
    pub env: &'a CEnv<'a>,
    pub mem: Mem,
    pub events: Vec<Event>,
    /// Coverage points reached on this path.
    pub cov: Vec<u32>,
    frames: Vec<Frame>,
    prev: Vec<T>,
    activations: u32,
    strs_ready: HashSet<u32>,
    /// Live variable-argument areas: base -> (position of the first word, number of words).
    va_areas: HashMap<T, (u32, u32)>,
    /// Constants without storage in the binary whose private copy has been initialised.
    consts_ready: HashSet<u32>,
    /// Private objects holding string literals that were not located in the image: base -> string index.
    pub str_bases: HashMap<T, u32>,
    /// Live local objects: base -> (size, name).
    objs: HashMap<T, (u32, String)>,
    /// Declared types of the local variables among them.
    obj_types: HashMap<T, TypeId>,
    /// Alignment of the objects that have one other than a word's: the binary must give an
    /// object whose address a callee receives a place aligned for its type.
    obj_aligns: HashMap<T, u32>,
    /// Those among them whose size is not a constant: base -> size in bytes.
    dyn_objs: HashMap<T, T>,
    /// Number of objects of dynamic size created on this path.
    dyn_count: u32,
    /// Live local objects whose address has been passed to an external function.
    escaped: Vec<T>,
    /// Targets of calls through pointers to unknown code: (index into `events`, pointer value).
    pub indirect: Vec<(usize, T)>,
    /// Functions (by index) whose calls are observable events although the source defines
    /// them: the binary calls their code, which is verified on its own (and, in a proof by
    /// induction over recursion, the function itself).
    pub opaque: std::sync::Arc<Vec<bool>>,
    /// A call through a pointer that is not pinned to one function is an event (with the
    /// pointer as its target) instead of a case split over every function of the program.
    pub modular: bool,
    /// Accesses to volatile objects, in order.
    pub volatile: Vec<VolAccess>,
    temps: u32,
    /// Structure objects accessed through pointers on this path: (address, type).
    claims: Vec<(T, TypeId)>,
    /// Global variables accessed by name on this path.
    touched: Vec<u32>,
    /// Objects accessed by name on this path: (address, size, sealed: see `CEnv::sealed`,
    /// declared type, global id).
    named: Vec<(T, u32, bool, TypeId, u32)>,
    /// Accesses through pointers of unknown origin on this path: (address, size).
    /// With the sealed objects the pointer may hold (`CEnv::holders`), if any.
    unknown_derefs: Vec<(T, u32, TypeId, Holder)>,
    /// Pointers that the lvalue being evaluated dereferences; the access itself makes a null
    /// pointer among them undefined.
    deref_roots: Vec<T>,
    /// Earlier accesses to world memory on this path.
    accesses: Vec<Access>,
    /// Value-bit masks of the arguments collected for the call being made.
    pending_masks: Vec<(usize, u64)>,
    /// Hard-float signature of the call whose arguments `event_args` evaluated last.
    pending_fp: crate::sym::FpSig,
    plain: Vec<(T, u32)>,
    access_seq: u64,
    /// Live `restrict` pointers: (the pointer's value, number of the first access made while it is live).
    restricts: Vec<(T, u64)>,
    /// Blocks of the outermost function at which a proof segment may end (loop cut points).
    pub cut_blocks: Vec<usize>,
    /// Number of arrivals at cut blocks after which execution stops.
    pub cut_stop: usize,
    /// State at each arrival at a cut block.
    pub cut_snaps: Vec<CutSnap>,
    /// The conditional branch that led directly into the current block: (block, taken).
    pub last_br: Option<(usize, bool)>,
    /// `asm` statements executed on this path.
    asm_runs: u32,
    /// Live `restrict` pointers when the outermost activation started.
    seg_restricts: usize,
    /// A function whose calls give the value the binary's code for it computes on the
    /// arguments (the induction hypothesis of a proof over the depth of recursion, when the
    /// binary computes the function without recursion): (function, the binary's value).
    pub machine_model: Option<(u32, MachineModel<'a>)>,
}

/// The value the binary's code for a function returns, on the given argument registers.
pub type MachineModel<'a> = std::rc::Rc<dyn Fn(&mut Ctx, &[T]) -> R<T> + 'a>;

/// The C-side state when control reached a cut block.
#[derive(Clone, Debug)]
pub struct CutSnap {
    pub block: usize,
    pub mem: Mem,
    pub last_br: Option<(usize, bool)>,
}

/// How the execution of a function body ended.
pub enum BodyEnd {
    Ret(Option<T>),
    /// Stopped on arrival at a cut block; the frame is still live.
    Cut(usize),
}

/// One access to a volatile object: an observable effect the binary must reproduce.
#[derive(Clone, Debug)]
pub struct VolAccess {
    pub write: bool,
    pub addr: T,
    /// Size in bytes.
    pub size: u8,
    /// Value written, or the symbol standing for the value read.
    pub val: T,
    /// Number of external-call events that precede the access.
    pub event: usize,
    /// An access to a floating-point object: the value written is compared modulo NaN.
    pub float: bool,
}

/// Functions that may return a second time, besides those declared `returns_twice`: the
/// standard ones (which compilers recognise by name) and MicroPython's `nlr_push`, an
/// assembly routine with the same contract.
pub const RETURNS_TWICE: &[&str] = &["setjmp", "_setjmp", "__sigsetjmp", "sigsetjmp", "vfork", "nlr_push"];

/// Event name of a call through a pointer to unknown code.
pub const INDIRECT: &str = "<indirect call>";

const NORETURN: &[&str] = &[
    "abort",
    "exit",
    "_exit",
    "_Exit",
    "__assert_fail",
    "__assert_func",
    "__builtin_abort",
];

impl<'a> CExec<'a> {
    pub fn new(env: &'a CEnv<'a>) -> CExec<'a> {
        CExec {
            env,
            mem: Mem::default(),
            events: Vec::new(),
            cov: Vec::new(),
            frames: Vec::new(),
            prev: Vec::new(),
            activations: 0,
            strs_ready: HashSet::new(),
            va_areas: HashMap::new(),
            consts_ready: HashSet::new(),
            str_bases: HashMap::new(),
            objs: HashMap::new(),
            obj_types: HashMap::new(),
            obj_aligns: HashMap::new(),
            dyn_objs: HashMap::new(),
            dyn_count: 0,
            escaped: Vec::new(),
            indirect: Vec::new(),
            opaque: Default::default(),
            modular: false,
            volatile: Vec::new(),
            temps: 0,
            claims: Vec::new(),
            touched: Vec::new(),
            named: Vec::new(),
            unknown_derefs: Vec::new(),
            deref_roots: Vec::new(),
            accesses: Vec::new(),
            pending_masks: Vec::new(),
            pending_fp: Default::default(),
            plain: Vec::new(),
            access_seq: 0,
            restricts: Vec::new(),
            cut_blocks: Vec::new(),
            cut_stop: usize::MAX,
            cut_snaps: Vec::new(),
            last_br: None,
            asm_runs: 0,
            seg_restricts: 0,
            machine_model: None,
        }
    }

    fn prog(&self) -> &'a Program {
        self.env.prog
    }

    /// A structure of type `ty` at `a` (implied by a member access through a pointer) does not
    /// overlap a declared object that cannot contain one: a variable's effective type is its
    /// declared type (C11 6.5p6), and compilers rely on it.
    /// May the local pointer `holder` point into global `g`?
    fn holds(&self, holder: Holder, g: u32) -> bool {
        holder.is_some_and(|k| self.env.holders.get(&k).is_some_and(|gs| gs.contains(&g)))
    }

    fn not_inside_global(&mut self, ctx: &mut Ctx, a: T, ty: TypeId, g: u32, base: T) {
        let p = self.prog();
        let gty = p.globals[g as usize].ty;
        let (Some(size), Some(gsize)) = (p.size_of(ty), p.size_of(gty)) else {
            return;
        };
        if gsize == 0 || size == 0 || (gsize >= size && may_contain(p, gty, p.unqual(ty))) {
            return;
        }
        let d1 = ctx.tm.sub(a, base);
        let n1 = ctx.tm.konst(32, gsize as u64);
        let in1 = ctx.tm.ult(d1, n1);
        let d2 = ctx.tm.sub(base, a);
        let n2 = ctx.tm.konst(32, size as u64);
        let in2 = ctx.tm.ult(d2, n2);
        let any = ctx.tm.or(in1, in2);
        let ok = ctx.tm.not(any);
        if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
            ctx.ub.push(ok);
        }
    }

    fn unsupported<V>(&self, what: &str, e: &Expr) -> R<V> {
        let file = self.prog().files.get(e.loc.file as usize).cloned().unwrap_or_default();
        Err(Stop::Unsupported(format!("{what} ({file}:{})", e.loc.line)))
    }

    // ----- memory ---------------------------------------------------------

    fn read(&mut self, ctx: &mut Ctx, addr: T, size: u8) -> T {
        let env = self.env;
        let epoch = self.mem.epoch;
        let mut init = move |ctx: &mut Ctx, a: T, s: u8| env.initial(ctx, a, s, epoch);
        ctx.mem_read(&self.mem, addr, size, &mut init)
    }

    fn check_bounds(&mut self, ctx: &mut Ctx, addr: T, size: u32, bounds: Bounds) -> R<()> {
        let Some((base, osize)) = bounds else { return Ok(()) };
        if size > osize {
            return Err(Stop::Undefined);
        }
        let off = ctx.tm.sub(addr, base);
        let lim = ctx.tm.konst(32, (osize - size) as u64 + 1);
        let ok = ctx.tm.ult(off, lim);
        ctx.assume(ok)
    }

    /// An access through a pointer of unknown target either lies wholly inside an exposed local
    /// or does not touch it: a pointer into the object cannot be used to reach beyond it.
    ///
    /// A variable's effective type is its declared type (C11 6.5p6): an lvalue of a type the
    /// variable cannot hold (a pointer read where an `int` lives) does not access it at all.
    fn whole_object_access(&mut self, ctx: &mut Ctx, addr: T, size: u32, ty: TypeId) -> R<()> {
        if self.mem.exposed.is_empty() || ctx.region(addr).is_some() {
            return Ok(());
        }
        for e in self.mem.exposed.clone() {
            if !ctx.may_point_into(addr, &e) {
                continue;
            }
            if let Some(&decl) = self.obj_types.get(&e.base)
                && !may_hold(self.prog(), decl, ty)
            {
                self.assume_disjoint(ctx, addr, size, e.base, e.size)?;
                continue;
            }
            if e.dyn_size.is_none() && size > e.size {
                continue;
            }
            let off = ctx.tm.sub(addr, e.base);
            let (within, osize) = match e.dyn_size {
                Some(total) => {
                    let n = ctx.tm.konst(32, size as u64);
                    let fits = ctx.tm.ule(n, total);
                    let room = ctx.tm.sub(total, n);
                    let low = ctx.tm.ule(off, room);
                    (ctx.tm.and(fits, low), total)
                }
                None => {
                    let lim = ctx.tm.konst(32, (e.size - size) as u64 + 1);
                    (ctx.tm.ult(off, lim), ctx.tm.konst(32, e.size as u64))
                }
            };
            let after = ctx.tm.ule(osize, off);
            let back = ctx.tm.sub(e.base, addr);
            let n = ctx.tm.konst(32, size as u64);
            let before = ctx.tm.ule(n, back);
            let apart = ctx.tm.and(after, before);
            let ok = ctx.tm.or(within, apart);
            ctx.assume(ok)?;
        }
        Ok(())
    }

    fn assume_disjoint(&mut self, ctx: &mut Ctx, a: T, an: u32, b: T, bn: u32) -> R<()> {
        let d1 = ctx.tm.sub(a, b);
        let d2 = ctx.tm.sub(b, a);
        let (kb, ka) = (ctx.tm.konst(32, bn as u64), ctx.tm.konst(32, an as u64));
        let c1 = ctx.tm.ule(kb, d1);
        let c2 = ctx.tm.ule(ka, d2);
        let ok = ctx.tm.and(c1, c2);
        ctx.assume(ok)
    }

    /// Record an access to world memory and add what the language guarantees about it:
    ///
    /// * a load does not read memory last stored through an lvalue of an incompatible type
    ///   (C11 6.5p7), so it does not overlap an earlier such store unless something compatible
    ///   was stored there since;
    /// * an object modified while a `restrict` pointer is live is accessed either only through
    ///   that pointer or never through it (C11 6.7.3.1).
    ///
    /// Like other conditions for defined behaviour these are only used where the plain path
    /// condition does not settle a question.
    fn note_access(&mut self, ctx: &mut Ctx, addr: T, size: u32, base: TypeId, refty: TypeId, store: bool) -> R<()> {
        if ctx.region(addr).is_some() || size == 0 {
            return Ok(());
        }
        if ctx.tm.as_const(addr).is_some() && !self.plain.contains(&(addr, size)) {
            self.plain.push((addr, size));
        }
        let p = self.prog();
        self.access_seq += 1;
        let x = Access {
            seq: self.access_seq,
            addr,
            size,
            base,
            refty,
            store,
        };
        let earlier = std::mem::take(&mut self.accesses);
        let mut result = Ok(());
        'outer: for (i, y) in earlier.iter().enumerate() {
            if y.addr == x.addr || ctx.tm.const_diff(x.addr, y.addr).is_some() {
                continue;
            }
            // Type-based rule: this load against an earlier store.
            if !x.store && y.store && !types_may_alias(p, &x, y) {
                let superseded = earlier[i + 1..]
                    .iter()
                    .any(|z| z.store && z.addr == x.addr && z.size >= x.size && types_may_alias(p, &x, z));
                if !superseded {
                    result = self.assume_disjoint(ctx, x.addr, x.size, y.addr, y.size);
                    if result.is_err() {
                        break 'outer;
                    }
                    continue;
                }
            }
            // On request: no two accesses of incompatible types touch the same memory.
            if self.env.typed_memory && (x.store || y.store) && !types_may_alias(p, &x, y) {
                result = self.assume_disjoint(ctx, x.addr, x.size, y.addr, y.size);
                if result.is_err() {
                    break 'outer;
                }
                continue;
            }
            // The same rule the other way round: this store against an earlier load.  The
            // stored-to object was already accessed with this store's type before that
            // load, with no store in between that could have given it another type; had the
            // load read it with its incompatible type, that would have been undefined.
            if x.store
                && !y.store
                && !types_may_alias(p, &x, y)
                && earlier[..i]
                    .iter()
                    .rev()
                    .take_while(|z| !z.store)
                    .any(|z| z.addr == x.addr && z.size == x.size && z.refty == x.refty && z.base == x.base)
            {
                result = self.assume_disjoint(ctx, x.addr, x.size, y.addr, y.size);
                if result.is_err() {
                    break 'outer;
                }
                continue;
            }
            // restrict: one access through the pointer, one not, at least one of them a store.
            if x.store || y.store {
                for k in 0..self.restricts.len() {
                    let (ptr, since) = self.restricts[k];
                    if y.seq < since {
                        continue;
                    }
                    let (bx, by) = (ctx.mentions(x.addr, ptr), ctx.mentions(y.addr, ptr));
                    if bx == by {
                        continue;
                    }
                    // The other pointer must provably not be derived from the restrict pointer:
                    // it is computed from the function's other inputs alone.
                    let other = if bx { y.addr } else { x.addr };
                    if !ctx.pristine(other) {
                        continue;
                    }
                    result = self.assume_disjoint(ctx, x.addr, x.size, y.addr, y.size);
                    if result.is_err() {
                        break 'outer;
                    }
                    break;
                }
            }
        }
        self.accesses = earlier;
        result?;
        if !self.accesses.iter().any(|y| {
            y.addr == x.addr && y.size == x.size && y.store == x.store && y.refty == x.refty && y.base == x.base
        }) || x.store
        {
            if self.accesses.len() >= MAX_ACCESSES {
                self.accesses.remove(0);
            }
            self.accesses.push(x);
        }
        Ok(())
    }

    /// Constant addresses (address, size) accessed through ordinary (non-volatile) lvalues on this path.
    pub fn plain_accesses(&self, ctx: &Ctx) -> Vec<(u32, u32)> {
        self.plain
            .iter()
            .filter_map(|&(a, n)| Some((ctx.tm.as_const(a)? as u32, n)))
            .collect()
    }

    /// A bit-field access: the bytes holding the field, as a member of its structure.  No
    /// pointer can point to a bit-field, so it is recorded as a character member (another
    /// scalar access overlaps it only if the structure has an addressable member of that type).
    fn note_bits(&mut self, ctx: &mut Ctx, lv: &Expr, addr: T, bit: u8, width: u8, store: bool) -> R<()> {
        let size = (bit as u32 + width as u32).div_ceil(8);
        self.note_access(ctx, addr, size, access_base(lv), UCHAR, store)
    }

    fn note_lvalue(&mut self, ctx: &mut Ctx, lv: &Expr, addr: T, store: bool) -> R<()> {
        let size = self.prog().size_of(lv.ty).unwrap_or(0);
        self.note_access(ctx, addr, size, access_base(lv), lv.ty, store)
    }

    /// The access being made dereferences the pointers collected while its lvalue was
    /// evaluated: none of them is null.
    fn deref_nonnull(&mut self, ctx: &mut Ctx) -> R<()> {
        while let Some(pv) = self.deref_roots.pop() {
            let zero = ctx.tm.konst(32, 0);
            let ok = ctx.tm.ne(pv, zero);
            ctx.assume(ok)?;
        }
        Ok(())
    }

    fn load(&mut self, ctx: &mut Ctx, addr: T, ty: TypeId, bounds: Bounds) -> R<T> {
        let size = self.prog().size_of(ty).unwrap_or(4);
        self.deref_nonnull(ctx)?;
        self.check_bounds(ctx, addr, size, bounds)?;
        self.dyn_bounds(ctx, addr, size)?;
        self.whole_object_access(ctx, addr, size, ty)?;
        let v = self.read(ctx, addr, size as u8);
        if self.prog().unqual(ty) == BOOL {
            let two = ctx.tm.konst(8, 2);
            let ok = ctx.tm.ult(v, two);
            ctx.assume(ok)?;
        }
        if self.prog().is_float(ty) {
            ctx.input_float(v)?;
        }
        Ok(v)
    }

    fn store(&mut self, ctx: &mut Ctx, addr: T, ty: TypeId, bounds: Bounds, v: T) -> R<()> {
        let size = self.prog().size_of(ty).unwrap_or(4);
        self.deref_nonnull(ctx)?;
        self.check_bounds(ctx, addr, size, bounds)?;
        self.dyn_bounds(ctx, addr, size)?;
        self.not_const_object(ctx, addr, size);
        self.whole_object_access(ctx, addr, size, ty)?;
        let float = self.prog().is_float(ty);
        ctx.mem_write_typed(&mut self.mem, addr, size as u8, v, float);
        Ok(())
    }

    /// Modifying an object defined `const`, or a string literal, is undefined (C11 6.7.3p6,
    /// 6.4.5p7): record that a store through a pointer does not land in one.  Compilers rely
    /// on it when they keep or reorder loads from constant tables across stores.
    fn not_const_object(&mut self, ctx: &mut Ctx, addr: T, size: u32) {
        if ctx.region(addr).is_some() || size == 0 {
            return;
        }
        let env = self.env;
        if let Some(a) = ctx.tm.as_const(addr) {
            // A constant address is either fine or wrong on every path; nothing to assume.
            let _ = a;
            return;
        }
        for &(lo, hi) in &env.no_store {
            // The store [addr, addr + size) misses [lo, hi)  <=>  addr - (lo - size + 1) >= hi - lo + size - 1
            let span = (hi - lo) as u64 + size as u64 - 1;
            let off = ctx
                .tm
                .add_const(addr, (lo as u64).wrapping_neg().wrapping_add(size as u64 - 1));
            let k = ctx.tm.konst(32, span);
            let inside = ctx.tm.ult(off, k);
            let ok = ctx.tm.not(inside);
            if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                ctx.ub.push(ok);
            }
        }
    }

    /// Read memory as the C program sees it at this point.
    pub fn read_bytes(&mut self, ctx: &mut Ctx, addr: T, size: u8) -> T {
        self.read(ctx, addr, size)
    }

    /// A new object of `n` bytes with automatic storage (`alloca`, a variable-length array).
    ///
    /// Its contents are indeterminate and it is private until its address is handed out, like
    /// any other local.  With a size the path pins to one value it *is* like any other local.
    /// Otherwise the size stays a term; the program is only defined if the block fits the
    /// stack, which is taken to mean at most [`MAX_DYN`] bytes.
    fn alloca(&mut self, ctx: &mut Ctx, n: T) -> R<T> {
        let n = ctx.tm.resize(n, 32, false);
        self.temps += 1;
        let fname = &self.prog().funcs[self.frames.last().unwrap().func as usize].name;
        let name = format!("&{fname}.<alloca>#{}@{}~{}", self.temps, self.activations, ctx.seg);
        let base = ctx.private_base(&name);
        match ctx.unique_value(n) {
            Some(c) if c <= MAX_DYN as u64 => {
                self.objs.insert(base, (c as u32, name));
            }
            Some(_) => return Err(Stop::Undefined),
            None => {
                self.dyn_count += 1;
                if self.dyn_count > MAX_DYN_OBJECTS {
                    return Err(Stop::Truncated("limit on dynamic stack allocations per path".into()));
                }
                let max = ctx.tm.konst(32, MAX_DYN as u64);
                let fits = ctx.tm.ule(n, max);
                ctx.assume(fits)?;
                self.objs.insert(base, (0, name));
                self.dyn_objs.insert(base, n);
            }
        }
        self.frames.last_mut().unwrap().allocas.push(base);
        Ok(base)
    }

    /// End the life of the variable-length arrays of the current activation whose declaration
    /// satisfies `dead`.
    fn kill_vlas(&mut self, dead: impl Fn(u32) -> bool) {
        let frame = self.frames.last_mut().unwrap();
        let mut gone = Vec::new();
        frame.vlas.retain(|&(d, base)| {
            if dead(d) {
                gone.push(base);
            }
            !dead(d)
        });
        frame.allocas.retain(|b| !gone.contains(b));
        for l in gone {
            self.dyn_objs.remove(&l);
            self.mem.private.remove(&l);
            self.objs.remove(&l);
            self.escaped.retain(|&e| e != l);
            self.mem.exposed.retain(|e| e.base != l);
        }
    }

    /// An access to an object of dynamic size lies inside it.
    fn dyn_bounds(&mut self, ctx: &mut Ctx, addr: T, size: u32) -> R<()> {
        if self.dyn_objs.is_empty() {
            return Ok(());
        }
        let Some((base, off)) = ctx.private_split(addr) else {
            return Ok(());
        };
        let Some(&total) = self.dyn_objs.get(&base) else {
            return Ok(());
        };
        let n = ctx.tm.konst(32, size as u64);
        let fits = ctx.tm.ule(n, total);
        let room = ctx.tm.sub(total, n);
        let low = ctx.tm.ule(off, room);
        let ok = ctx.tm.and(fits, low);
        ctx.assume(ok)
    }

    /// A fresh private object for a temporary (structure results, compound literals).
    fn temp(&mut self, ctx: &mut Ctx, what: &str) -> T {
        self.temps += 1;
        ctx.private_base(&format!("&tmp.{what}#{}~{}", self.temps, ctx.seg))
    }

    /// Is an access through `lv` at `addr` an access to a volatile object that the outside
    /// world can observe?  (A volatile local is ordinary private memory.)
    fn observable(&self, ctx: &Ctx, lv: &Expr, addr: T) -> bool {
        self.prog().is_volatile(lv.ty) && ctx.region(addr).is_none()
    }

    fn volatile_size(&self, lv: &Expr) -> R<u8> {
        match self.prog().size_of(lv.ty) {
            Some(n @ (1 | 2 | 4)) if self.prog().is_scalar(lv.ty) && !matches!(lv.kind, EK::BitField(..)) => {
                Ok(n as u8)
            }
            _ => self.unsupported("volatile access that is not a single 1, 2 or 4-byte integer", lv),
        }
    }

    fn volatile_read(&mut self, ctx: &mut Ctx, lv: &Expr, addr: T) -> R<T> {
        let size = self.volatile_size(lv)?;
        let val = ctx.event_sym(&format!("vol{}.{size}", self.volatile.len()), size * 8);
        self.volatile.push(VolAccess {
            write: false,
            addr,
            size,
            val,
            event: self.events.len(),
            float: false,
        });
        if self.prog().unqual(lv.ty) == BOOL {
            let two = ctx.tm.konst(8, 2);
            let ok = ctx.tm.ult(val, two);
            ctx.assume(ok)?;
        }
        if self.prog().is_float(lv.ty) {
            ctx.input_float(val)?;
        }
        Ok(val)
    }

    fn volatile_write(&mut self, ctx: &mut Ctx, lv: &Expr, addr: T, val: T) -> R<()> {
        let size = self.volatile_size(lv)?;
        let _ = ctx;
        self.volatile.push(VolAccess {
            write: true,
            addr,
            size,
            val,
            event: self.events.len(),
            float: self.prog().is_float(lv.ty),
        });
        Ok(())
    }

    /// The container of a volatile bit-field `lv` of the structure at `base` (AAPCS,
    /// "Volatile bit-fields - preserving number and width of container accesses"): the
    /// naturally aligned unit of the field's declared type that holds it.  Returns its address,
    /// size in bytes and the position of the field in it, or `None` when the structure is a
    /// local object (ordinary memory, not observable).
    ///
    /// The ABI constrains the accesses only when the container overlaps no non-bit-field member
    /// and no zero-length bit-field; there (and for containers that are not naturally aligned:
    /// packed structures, fields straddling two units) it leaves the access widths to the
    /// compiler, which cannot be modelled: such an access is unsupported.
    fn vbf_container(&self, ctx: &mut Ctx, lv: &Expr, rec: &Expr, base: T) -> R<Option<(T, u8, u8)>> {
        let p = self.prog();
        let EK::BitField(_, off, bit, w) = lv.kind else {
            unreachable!("vbf_container of a non-bit-field")
        };
        if ctx.region(base).is_some() {
            return Ok(None);
        }
        let size = match p.size_of(lv.ty) {
            Some(n @ (1 | 2 | 4)) => n,
            _ => return self.unsupported("volatile bit-field with a container wider than a word", lv),
        };
        let Type::Record(r) = *p.ty(p.unqual(rec.ty)) else {
            return self.unsupported("volatile bit-field outside a structure", lv);
        };
        let r = &p.records[r as usize];
        let unit = 8 * size as u64;
        let pos = off as u64 * 8 + bit as u64;
        let cbit = pos - pos % unit;
        let cstart = (cbit / 8) as u32;
        if pos % unit + w as u64 > unit {
            return self.unsupported("volatile bit-field straddling two containers of its type", lv);
        }
        if cstart + size > r.size {
            return self.unsupported("volatile bit-field whose container extends past its structure", lv);
        }
        let overlaps =
            r.fields.iter().any(|f| {
                f.bits.is_none() && f.offset < cstart + size && cstart < f.offset + p.size_of(f.ty).unwrap_or(0)
            }) || r.zero_width.iter().any(|&z| z > cbit && z < cbit + unit);
        if overlaps {
            return self.unsupported(
                "volatile bit-field whose container overlaps a non-bit-field member or a zero-length bit-field (the ABI leaves the access width open)",
                lv,
            );
        }
        let addr = ctx.tm.add_const(base, cstart as u64);
        if r.align < size && ctx.tm.as_const(addr).is_none_or(|a| !a.is_multiple_of(size as u64)) {
            return self.unsupported("volatile bit-field in a packed structure: container not aligned", lv);
        }
        Ok(Some((addr, size as u8, (pos - cbit) as u8)))
    }

    /// One access to the container of a volatile bit-field; returns the value read or written.
    fn vbf_access(&mut self, ctx: &mut Ctx, addr: T, size: u8, write: Option<T>) -> T {
        let val = match write {
            Some(v) => v,
            None => ctx.event_sym(&format!("vol{}.{size}", self.volatile.len()), size * 8),
        };
        self.volatile.push(VolAccess {
            write: write.is_some(),
            addr,
            size,
            val,
            event: self.events.len(),
            float: false,
        });
        val
    }

    /// Read a volatile bit-field: one read of its container.
    fn vbf_read(&mut self, ctx: &mut Ctx, c: (T, u8, u8), w: u8, ty: TypeId) -> T {
        let p = self.prog();
        let (addr, size, shift) = c;
        let unit = self.vbf_access(ctx, addr, size, None);
        let f = ctx.tm.extract(unit, shift, w);
        ctx.tm.resize(f, p.bits(ty), p.is_signed(ty))
    }

    /// Write a volatile bit-field: one read of its container, then one write of the whole
    /// container, even when the field fills it.  Returns the value the field then holds.
    fn vbf_write(&mut self, ctx: &mut Ctx, c: (T, u8, u8), w: u8, ty: TypeId, v: T) -> T {
        let p = self.prog();
        let (addr, size, shift) = c;
        let unit = self.vbf_access(ctx, addr, size, None);
        let f = ctx.tm.resize(v, w, false);
        let mut acc = f;
        if shift > 0 {
            let lo = ctx.tm.extract(unit, 0, shift);
            acc = ctx.tm.concat(acc, lo);
        }
        let top = shift + w;
        if top < size * 8 {
            let hi = ctx.tm.extract(unit, top, size * 8 - top);
            acc = ctx.tm.concat(hi, acc);
        }
        self.vbf_access(ctx, addr, size, Some(acc));
        ctx.tm.resize(f, p.bits(ty), p.is_signed(ty))
    }

    /// Read a bit-field: `w` bits starting at bit `bit` of the byte at `addr`, converted to type `ty`.
    fn bf_read(&mut self, ctx: &mut Ctx, addr: T, bounds: Bounds, bit: u8, w: u8, ty: TypeId) -> R<T> {
        let p = self.prog();
        let n = (bit as u32 + w as u32).div_ceil(8);
        if n > 8 || w == 0 {
            return Err(Stop::Unsupported("bit-field wider than 57 bits".into()));
        }
        self.check_bounds(ctx, addr, n, bounds)?;
        let unit = self.read(ctx, addr, n as u8);
        let f = ctx.tm.extract(unit, bit, w);
        Ok(ctx.tm.resize(f, p.bits(ty), p.is_signed(ty)))
    }

    /// Store `v` into a bit-field, leaving the other bits of the bytes it shares untouched.
    /// Returns the value the field then holds, converted to type `ty`.
    #[allow(clippy::too_many_arguments)]
    fn bf_write(&mut self, ctx: &mut Ctx, addr: T, bounds: Bounds, bit: u8, w: u8, ty: TypeId, v: T) -> R<T> {
        let p = self.prog();
        let n = (bit as u32 + w as u32).div_ceil(8);
        if n > 8 || w == 0 {
            return Err(Stop::Unsupported("bit-field wider than 57 bits".into()));
        }
        self.check_bounds(ctx, addr, n, bounds)?;
        let unit = self.read(ctx, addr, n as u8);
        let f = ctx.tm.resize(v, w, false);
        let mut acc = f;
        if bit > 0 {
            let lo = ctx.tm.extract(unit, 0, bit);
            acc = ctx.tm.concat(acc, lo);
        }
        let top = bit + w;
        if (top as u32) < n * 8 {
            let hi = ctx.tm.extract(unit, top, (n * 8) as u8 - top);
            acc = ctx.tm.concat(hi, acc);
        }
        ctx.mem_write(&mut self.mem, addr, n as u8, acc);
        Ok(ctx.tm.resize(f, p.bits(ty), p.is_signed(ty)))
    }

    /// Initialise the object at `base`: optionally zero it, then store each item.
    fn init_object(&mut self, ctx: &mut Ctx, base: T, ty: TypeId, zero: bool, items: &[(u32, Expr)]) -> R<()> {
        let p = self.prog();
        // Evaluate first: an initialiser may read the object it replaces (a compound literal in a loop).
        let mut vals = Vec::with_capacity(items.len());
        for (_, e) in items {
            vals.push(match &e.kind {
                EK::Bits(x, ..) => self.eval(ctx, x)?,
                _ => self.eval(ctx, e)?,
            });
        }
        // Structure values are designated by address: copy them out before the object is overwritten.
        let mut copies = Vec::new();
        for ((_, e), v) in items.iter().zip(&mut vals) {
            if let Type::Record(_) = p.ty(e.ty) {
                let size = p.size_of(e.ty).unwrap_or(0);
                let t = self.temp(ctx, "init");
                self.copy(ctx, t, *v, size);
                copies.push(t);
                *v = t;
            }
        }
        if zero {
            self.zero(ctx, base, p.size_of(ty).unwrap_or(0));
        }
        for ((off, e), v) in items.iter().zip(vals) {
            let a = ctx.tm.add_const(base, *off as u64);
            match (&e.kind, p.ty(e.ty)) {
                (EK::Bits(_, bit, w), _) => {
                    self.bf_write(ctx, a, None, *bit, *w, e.ty, v)?;
                }
                (_, Type::Record(_)) => self.copy(ctx, a, v, p.size_of(e.ty).unwrap_or(0)),
                _ => ctx.mem_write(&mut self.mem, a, p.size_of(e.ty).unwrap_or(4) as u8, v),
            }
        }
        for t in copies {
            self.mem.private.remove(&t);
        }
        Ok(())
    }

    fn copy(&mut self, ctx: &mut Ctx, dst: T, src: T, size: u32) {
        // An untyped copy gives the destination a new effective type: remember it as a
        // character-typed store, which is compatible with every later load.
        let _ = self.note_access(ctx, dst, size, UCHAR, UCHAR, true);
        let mut off = 0;
        let mut chunks = Vec::new();
        while off < size {
            let n = if size - off >= 4 {
                4
            } else if size - off >= 2 {
                2
            } else {
                1
            };
            let a = ctx.tm.add_const(src, off as u64);
            chunks.push((off, n, self.read(ctx, a, n as u8)));
            off += n;
        }
        for (off, n, v) in chunks {
            let a = ctx.tm.add_const(dst, off as u64);
            ctx.mem_write(&mut self.mem, a, n as u8, v);
        }
    }

    fn zero(&mut self, ctx: &mut Ctx, dst: T, size: u32) {
        let mut off = 0;
        while off < size {
            let n = if size - off >= 4 {
                4
            } else if size - off >= 2 {
                2
            } else {
                1
            };
            let a = ctx.tm.add_const(dst, off as u64);
            let z = ctx.tm.konst(n as u8 * 8, 0);
            ctx.mem_write(&mut self.mem, a, n as u8, z);
            off += n;
        }
    }

    // ----- addresses --------------------------------------------------------

    fn global_addr(&mut self, ctx: &mut Ctx, g: u32) -> T {
        match self.env.global_addr[g as usize] {
            Some(a) => ctx.tm.konst(32, a as u64),
            None => {
                let gl = &self.prog().globals[g as usize];
                // A constant the compiler folded into the code has no storage in the binary:
                // give the source its own copy with the contents the source defines.
                if gl.is_const
                    && gl.defined
                    && !gl.is_volatile
                    && let Some(bytes) = self.env.init_bytes(g)
                {
                    let base = ctx.private_base(&format!("&{}#g{g}", gl.name));
                    if self.consts_ready.insert(g) {
                        let mut off = 0usize;
                        while off < bytes.len() {
                            let n = (bytes.len() - off).min(4);
                            let v = bytes[off..off + n].iter().rev().fold(0u64, |v, &b| v << 8 | b as u64);
                            let a = ctx.tm.add_const(base, off as u64);
                            let v = ctx.tm.konst(n as u8 * 8, v);
                            ctx.mem_write(&mut self.mem, a, n as u8, v);
                            off += n;
                        }
                    }
                    return base;
                }
                if self.env.ghosts.contains(&g) {
                    // Initial contents: inputs of their own, named after the object so that a
                    // difference depending on them is recognised as such.
                    let base = ctx.private_base(&format!("&{}#g{g}", gl.name));
                    if self.consts_ready.insert(g) {
                        let size = self.prog().size_of(gl.ty).unwrap_or(0);
                        let mut off = 0u32;
                        while off < size {
                            let n: u8 = match size - off {
                                4.. => 4,
                                2 | 3 => 2,
                                _ => 1,
                            };
                            let v = ctx.named_sym(&format!("&{}#g{g}@{off}", gl.name), n * 8);
                            let a = ctx.tm.add_const(base, off as u64);
                            ctx.mem_write(&mut self.mem, a, n, v);
                            off += n as u32;
                        }
                    }
                    return base;
                }
                ctx.named_sym(&format!("&{}#g{g}", gl.name), 32)
            }
        }
    }

    fn func_addr(&mut self, ctx: &mut Ctx, f: u32) -> T {
        match self.env.func_addr[f as usize].or_else(|| self.env.ghost_funcs.get(&f).copied()) {
            Some(a) => ctx.tm.konst(32, (a | 1) as u64),
            None => ctx.named_sym(&format!("&{}#f{f}", self.prog().funcs[f as usize].name), 32),
        }
    }

    fn str_addr(&mut self, ctx: &mut Ctx, s: u32) -> T {
        if let Some(a) = self.env.str_addr[s as usize] {
            return ctx.tm.konst(32, a as u64);
        }
        // Not found in the image: a private object holding the literal's bytes.
        let base = ctx.private_base(&format!("&str#{s}"));
        self.str_bases.insert(base, s);
        if self.strs_ready.insert(s) {
            for (i, &b) in self.prog().strings[s as usize].iter().enumerate() {
                let a = ctx.tm.add_const(base, i as u64);
                let v = ctx.tm.konst(8, b as u64);
                ctx.mem_write(&mut self.mem, a, 1, v);
            }
        }
        base
    }

    fn lvalue(&mut self, ctx: &mut Ctx, e: &Expr) -> R<(T, Bounds)> {
        let p = self.prog();
        match &e.kind {
            EK::Local(i) => {
                let base = self.frames.last().unwrap().locals[*i as usize];
                Ok((base, p.size_of(e.ty).map(|s| (base, s))))
            }
            EK::Global(g) => {
                let base = self.global_addr(ctx, *g);
                if !self.touched.contains(g) && self.touched.len() < 32 && ctx.region(base).is_none() {
                    self.touched.push(*g);
                    for i in 0..self.claims.len() {
                        let (a, ty) = self.claims[i];
                        self.not_inside_global(ctx, a, ty, *g, base);
                    }
                }
                let gty = p.globals[*g as usize].ty;
                if let Some(size) = p.size_of(gty).filter(|&s| s > 0)
                    && ctx.region(base).is_none()
                    && !self.named.iter().any(|x| x.0 == base)
                    && self.named.len() < 64
                {
                    let sealed = self.env.sealed.contains_key(g);
                    self.named.push((base, size, sealed, gty, *g));
                    for i in 0..self.unknown_derefs.len() {
                        let (a, n, lty, holder) = self.unknown_derefs[i];
                        let sealed = sealed && !self.holds(holder, *g);
                        inside_or_apart(ctx, a, n, base, size, sealed || !may_hold(p, gty, lty));
                    }
                }
                Ok((base, p.size_of(p.globals[*g as usize].ty).map(|s| (base, s))))
            }
            EK::Str(s) => {
                let base = self.str_addr(ctx, *s);
                Ok((base, Some((base, p.strings[*s as usize].len() as u32))))
            }
            EK::Func(f) => Ok((self.func_addr(ctx, *f), None)),
            EK::Deref(ptr) => {
                let (a, bounds) = self.pointer(ctx, ptr)?;
                // A pointer of unknown origin does not point into an object whose address the
                // program never takes, nor partly into an object.
                let holder = root_local(ptr).map(|l| (self.frames.last().map_or(0, |f| f.func), l));
                if bounds.is_none()
                    && let Some(n) = p.size_of(e.ty).filter(|&s| s > 0)
                    && !self.unknown_derefs.contains(&(a, n, e.ty, holder))
                    && self.unknown_derefs.len() < 64
                {
                    self.unknown_derefs.push((a, n, e.ty, holder));
                    for i in 0..self.named.len() {
                        let (base, size, sealed, gty, g) = self.named[i];
                        let sealed = sealed && !self.holds(holder, g);
                        inside_or_apart(ctx, a, n, base, size, sealed || !may_hold(p, gty, e.ty));
                    }
                }
                // Accessing an object through a pointer that is not suitably aligned for its
                // type is undefined (C11 6.3.2.3p7); compilers rely on it.
                let align = p.align_of(e.ty);
                if align > 1 && align.is_power_of_two() {
                    let low = ctx.tm.extract(a, 0, align.trailing_zeros() as u8);
                    let zero = ctx.tm.konst(align.trailing_zeros() as u8, 0);
                    let ok = ctx.tm.eq(low, zero);
                    if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                        ctx.ub.push(ok);
                    }
                }
                // Two objects of the same structure type are the same object or do not overlap:
                // a member access through `p->m` implies such an object at `p`.
                if let Type::Record(_) = p.ty(e.ty)
                    && let Some(size) = p.size_of(e.ty).filter(|&s| s > 0)
                    && !self.claims.contains(&(a, e.ty))
                {
                    for &(other, ty) in &self.claims {
                        if ty == e.ty {
                            no_partial_overlap(ctx, a, other, size);
                        } else if self.env.typed_memory
                            && let Some(osize) = p.size_of(ty)
                            && !may_contain(p, ty, p.unqual(e.ty))
                            && !may_contain(p, e.ty, p.unqual(ty))
                        {
                            // Structures of unrelated types are distinct objects.  Not so
                            // in general: storage may be reused for another type, and a
                            // load followed by a store of the other type is then defined
                            // (the compiler may not exchange the two), hence on request only.
                            let d1 = ctx.tm.sub(a, other);
                            let n1 = ctx.tm.konst(32, osize as u64);
                            let in1 = ctx.tm.ult(d1, n1);
                            let d2 = ctx.tm.sub(other, a);
                            let n2 = ctx.tm.konst(32, size as u64);
                            let in2 = ctx.tm.ult(d2, n2);
                            let any = ctx.tm.or(in1, in2);
                            let ok = ctx.tm.not(any);
                            if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                                ctx.ub.push(ok);
                            }
                        }
                    }
                    if self.claims.len() < 64 {
                        self.claims.push((a, e.ty));
                        for i in 0..self.touched.len() {
                            let g = self.touched[i];
                            let base = self.global_addr(ctx, g);
                            self.not_inside_global(ctx, a, e.ty, g, base);
                        }
                    }
                }
                // A constant address is a device register or the like, except zero: that
                // is a null pointer however it came about.
                if ctx.tm.as_const(a).is_none_or(|a| a == 0) && ctx.region(a).is_none() {
                    self.deref_roots.push(a);
                }
                Ok((a, bounds))
            }
            EK::Member(b, off) => {
                let (a, bounds) = self.lvalue(ctx, b)?;
                Ok((ctx.tm.add_const(a, *off as u64), bounds))
            }
            EK::Compound { var, zero, items } => {
                let base = self.frames.last().unwrap().locals[*var as usize];
                self.init_object(ctx, base, e.ty, *zero, items)?;
                Ok((base, p.size_of(e.ty).map(|s| (base, s))))
            }
            // A structure rvalue is designated by the address of the temporary that holds it.
            _ if matches!(p.ty(e.ty), Type::Record(_)) && !matches!(e.kind, EK::BitField(..)) => {
                let base = self.eval(ctx, e)?;
                Ok((base, p.size_of(e.ty).map(|s| (base, s))))
            }
            _ => self.unsupported("expression is not an lvalue", e),
        }
    }

    /// Evaluate a pointer-valued expression, tracking the object it points into when that is syntactically evident.
    fn pointer(&mut self, ctx: &mut Ctx, e: &Expr) -> R<(T, Bounds)> {
        match &e.kind {
            EK::Addr(lv) => {
                // Taking an address does not access the object.
                let n = self.deref_roots.len();
                let r = self.lvalue(ctx, lv);
                self.deref_roots.truncate(n);
                r
            }
            EK::PtrAdd(ptr, idx, es) => {
                let (pv, bounds) = self.pointer(ctx, ptr)?;
                let iv = self.eval(ctx, idx)?;
                let iv = ctx.tm.resize(iv, 32, true);
                let scaled = ctx.tm.scale(iv, *es as u64);
                let sum = ctx.tm.add(pv, scaled);
                // An object does not wrap around the end of the address space and pointer
                // arithmetic stays within one: adding a count that cannot be negative
                // does not give a lower address.
                let p = self.prog();
                let mut count = &**idx;
                while let EK::Cast(x) = &count.kind
                    && p.size_of(x.ty) == Some(4)
                    && p.size_of(count.ty) == Some(4)
                {
                    count = x;
                }
                let counted = matches!(
                    p.ty(p.unqual(count.ty)),
                    Type::Int {
                        signed: false,
                        size: 4,
                        ..
                    }
                );
                if counted && ctx.region(pv).is_none() && ctx.tm.as_const(iv).is_none() {
                    let ok = ctx.tm.ule(pv, sum);
                    if ctx.tm.as_const(ok).is_none() && !ctx.ub.contains(&ok) {
                        ctx.ub.push(ok);
                    }
                }
                Ok((sum, bounds))
            }
            EK::Cast(x) if self.prog().is_ptr(x.ty) && self.prog().is_ptr(e.ty) => {
                // A cast to another pointer type keeps the object but not the element type; keep the bounds.
                self.pointer(ctx, x)
            }
            _ => Ok((self.eval(ctx, e)?, None)),
        }
    }

    // ----- expressions ------------------------------------------------------

    /// A pointer into a local object and a pointer that cannot have been derived from that
    /// object's address (it existed before the address was known to anyone) are not equal.
    fn distinct_objects(&mut self, ctx: &mut Ctx, a: T, b: T) -> R<()> {
        let Some((base, _)) = ctx.private_split(a) else {
            return Ok(());
        };
        if !self.objs.contains_key(&base) || ctx.mentions_private(b) {
            return Ok(());
        }
        if let Some(e) = self.mem.exposed.iter().find(|e| e.base == base)
            && ctx.may_point_into(b, e)
        {
            return Ok(());
        }
        let ne = ctx.tm.ne(a, b);
        ctx.assume(ne)
    }

    fn bool_to_int(&mut self, ctx: &mut Ctx, b: T) -> T {
        ctx.tm.zext(b, 32)
    }

    pub fn eval(&mut self, ctx: &mut Ctx, e: &Expr) -> R<T> {
        let p = self.prog();
        let w = p.bits(e.ty);
        match &e.kind {
            EK::Const(v) => Ok(ctx.tm.konst(w, *v)),
            EK::FConst(f) => Ok(ctx.tm.konst(
                w,
                if w == 32 {
                    (*f as f32).to_bits() as u64
                } else {
                    f.to_bits()
                },
            )),
            EK::Str(_)
            | EK::Local(_)
            | EK::Global(_)
            | EK::Func(_)
            | EK::Deref(_)
            | EK::Member(..)
            | EK::BitField(..)
            | EK::Compound { .. }
            | EK::Bits(..) => self.unsupported("unexpected lvalue", e),
            EK::Addr(lv) => {
                let n = self.deref_roots.len();
                let r = self.lvalue(ctx, lv);
                self.deref_roots.truncate(n);
                Ok(r?.0)
            }
            EK::Load(lv) => {
                if let EK::BitField(b, off, bit, bw) = &lv.kind {
                    let (addr, bounds) = self.lvalue(ctx, b)?;
                    if p.is_volatile(lv.ty)
                        && let Some(c) = self.vbf_container(ctx, lv, b, addr)?
                    {
                        return Ok(self.vbf_read(ctx, c, *bw, e.ty));
                    }
                    let addr = ctx.tm.add_const(addr, *off as u64);
                    self.note_bits(ctx, lv, addr, *bit, *bw, false)?;
                    return self.bf_read(ctx, addr, bounds, *bit, *bw, e.ty);
                }
                let (addr, bounds) = self.lvalue(ctx, lv)?;
                if self.observable(ctx, lv, addr) {
                    return self.volatile_read(ctx, lv, addr);
                }
                match p.ty(e.ty) {
                    Type::Record(_) => Ok(addr),
                    _ => {
                        self.note_lvalue(ctx, lv, addr, false)?;
                        self.load(ctx, addr, e.ty, bounds)
                    }
                }
            }
            EK::Cast(x) => {
                let v = self.eval(ctx, x)?;
                if e.ty == VOID {
                    return Ok(v);
                }
                if !p.is_scalar(e.ty) || !p.is_scalar(x.ty) {
                    return self.unsupported("cast of a non-scalar value", e);
                }
                if p.is_float(e.ty) || p.is_float(x.ty) {
                    return self.float_cast(ctx, e, x, v);
                }
                if e.ty == BOOL {
                    let nz = ctx.tm.nonzero(v);
                    return Ok(ctx.tm.zext(nz, 8));
                }
                Ok(ctx.tm.resize(v, w, p.is_signed(x.ty)))
            }
            EK::Neg(x) => {
                let v = self.eval(ctx, x)?;
                if p.is_float(e.ty) {
                    return Ok(crate::fp::fneg(&mut ctx.tm, v));
                }
                if p.is_signed(e.ty) {
                    let min = ctx.tm.konst(w, 1u64 << (w - 1));
                    let ok = ctx.tm.ne(v, min);
                    ctx.assume(ok)?;
                }
                Ok(ctx.tm.neg(v))
            }
            EK::BitNot(x) => {
                let v = self.eval(ctx, x)?;
                Ok(ctx.tm.not(v))
            }
            EK::LogNot(x) => {
                let v = self.eval(ctx, x)?;
                let nz = self.truth(ctx, v, x.ty);
                let z = ctx.tm.not(nz);
                Ok(self.bool_to_int(ctx, z))
            }
            EK::Bin(op, a, b) => {
                let va = self.eval(ctx, a)?;
                let vb = self.eval(ctx, b)?;
                if p.is_float(a.ty) || p.is_float(b.ty) {
                    if a.ty != b.ty && p.bits(a.ty) != p.bits(b.ty) {
                        return self.unsupported("floating-point operands of different types", e);
                    }
                    return self.float_binop(ctx, e, *op, va, vb);
                }
                if matches!(op, BinOp::Eq | BinOp::Ne) && p.is_ptr(a.ty) {
                    self.distinct_objects(ctx, va, vb)?;
                    self.distinct_objects(ctx, vb, va)?;
                }
                self.binop(ctx, *op, va, vb, p.is_signed(a.ty))
            }
            EK::PtrAdd(..) => Ok(self.pointer(ctx, e)?.0),
            EK::PtrDiff(a, b, es) => {
                let va = self.eval(ctx, a)?;
                let vb = self.eval(ctx, b)?;
                let d = ctx.tm.sub(va, vb);
                // Pointers into the same array differ by a multiple of the element size, so the
                // division is exact: shift out the power of two, multiply by the inverse of the odd part.
                let tz = es.trailing_zeros();
                let odd = es >> tz;
                if tz > 0 {
                    let low = ctx.tm.extract(d, 0, tz as u8);
                    let z = ctx.tm.konst(tz as u8, 0);
                    let ok = ctx.tm.eq(low, z);
                    ctx.assume(ok)?;
                }
                let q = ctx.tm.ashr_c(d, tz);
                if odd == 1 {
                    return Ok(q);
                }
                let mut inv = 1u32;
                for _ in 0..5 {
                    inv = inv.wrapping_mul(2u32.wrapping_sub(odd.wrapping_mul(inv)));
                }
                let r = ctx.tm.scale(q, inv as u64);
                // r * odd == q modulo 2^32; the signed difference is a multiple of the element
                // size exactly when that product does not wrap, i.e. when r is a small quotient.
                let hi = ctx.tm.konst(32, (i32::MAX / odd as i32) as u32 as u64);
                let lo = ctx.tm.konst(32, (i32::MIN / odd as i32) as u32 as u64);
                let a = ctx.tm.sle(r, hi);
                let b = ctx.tm.sle(lo, r);
                let ok = ctx.tm.and(a, b);
                ctx.assume(ok)?;
                // Equivalently, the truncating division is exact.  Stated as well because a
                // compiler may divide instead of multiplying by the inverse.
                let k = ctx.tm.konst(32, odd as u64);
                let dv = ctx.tm.sdiv(q, k);
                let same = ctx.tm.eq(dv, r);
                ctx.assume(same)?;
                if tz > 0 {
                    // ... or divide the whole difference by the element size.
                    let k = ctx.tm.konst(32, *es as u64);
                    let dv = ctx.tm.sdiv(d, k);
                    let same = ctx.tm.eq(dv, r);
                    ctx.assume(same)?;
                }
                Ok(r)
            }
            EK::LogAnd(a, b) | EK::LogOr(a, b) => {
                let is_and = matches!(e.kind, EK::LogAnd(..));
                let va = self.eval(ctx, a)?;
                let nz = self.truth(ctx, va, a.ty);
                if ctx.branch(nz)? != is_and {
                    return Ok(ctx.tm.konst(32, !is_and as u64));
                }
                let vb = self.eval(ctx, b)?;
                let nz = self.truth(ctx, vb, b.ty);
                Ok(self.bool_to_int(ctx, nz))
            }
            EK::Cond(c, a, b) => {
                let vc = self.eval(ctx, c)?;
                let nz = self.truth(ctx, vc, c.ty);
                if ctx.branch(nz)? {
                    self.eval(ctx, a)
                } else {
                    self.eval(ctx, b)
                }
            }
            EK::Comma(a, b) => {
                self.eval(ctx, a)?;
                self.eval(ctx, b)
            }
            EK::Assign(lv, rv) => {
                let v = self.eval(ctx, rv)?;
                if let EK::BitField(b, off, bit, bw) = &lv.kind {
                    let (addr, bounds) = self.lvalue(ctx, b)?;
                    if p.is_volatile(lv.ty)
                        && let Some(c) = self.vbf_container(ctx, lv, b, addr)?
                    {
                        return Ok(self.vbf_write(ctx, c, *bw, e.ty, v));
                    }
                    let addr = ctx.tm.add_const(addr, *off as u64);
                    self.note_bits(ctx, lv, addr, *bit, *bw, true)?;
                    return self.bf_write(ctx, addr, bounds, *bit, *bw, e.ty, v);
                }
                let (addr, bounds) = self.lvalue(ctx, lv)?;
                if self.observable(ctx, lv, addr) {
                    self.volatile_write(ctx, lv, addr, v)?;
                    return Ok(v);
                }
                if let Type::Record(_) = p.ty(lv.ty) {
                    let size = p.size_of(lv.ty).unwrap_or(0);
                    no_partial_overlap(ctx, addr, v, size);
                    self.deref_nonnull(ctx)?;
                    self.copy(ctx, addr, v, size);
                    return Ok(addr);
                }
                self.note_lvalue(ctx, lv, addr, true)?;
                self.store(ctx, addr, lv.ty, bounds, v)?;
                Ok(v)
            }
            EK::AssignOp(lv, newv, post) => {
                if let EK::BitField(b, off, bit, bw) = &lv.kind {
                    let (addr, bounds) = self.lvalue(ctx, b)?;
                    if p.is_volatile(lv.ty)
                        && let Some(c) = self.vbf_container(ctx, lv, b, addr)?
                    {
                        // A read for the value, then the read and write of the store: an
                        // increment is two reads and a write (AAPCS).
                        let old = self.vbf_read(ctx, c, *bw, e.ty);
                        self.prev.push(old);
                        let nv = self.eval(ctx, newv);
                        self.prev.pop();
                        let nv = self.vbf_write(ctx, c, *bw, e.ty, nv?);
                        return Ok(if *post { old } else { nv });
                    }
                    let addr = ctx.tm.add_const(addr, *off as u64);
                    self.note_bits(ctx, lv, addr, *bit, *bw, true)?;
                    let old = self.bf_read(ctx, addr, bounds, *bit, *bw, e.ty)?;
                    self.prev.push(old);
                    let nv = self.eval(ctx, newv);
                    self.prev.pop();
                    let nv = self.bf_write(ctx, addr, bounds, *bit, *bw, e.ty, nv?)?;
                    return Ok(if *post { old } else { nv });
                }
                let (addr, bounds) = self.lvalue(ctx, lv)?;
                let vol = self.observable(ctx, lv, addr);
                let old = if vol {
                    self.volatile_read(ctx, lv, addr)?
                } else {
                    self.note_lvalue(ctx, lv, addr, false)?;
                    self.load(ctx, addr, lv.ty, bounds)?
                };
                self.prev.push(old);
                let nv = self.eval(ctx, newv);
                self.prev.pop();
                let nv = nv?;
                if vol {
                    self.volatile_write(ctx, lv, addr, nv)?;
                } else {
                    self.note_lvalue(ctx, lv, addr, true)?;
                    self.store(ctx, addr, lv.ty, bounds, nv)?;
                }
                Ok(if *post { old } else { nv })
            }
            EK::Prev => Ok(*self.prev.last().expect("EK::Prev outside AssignOp")),
            EK::Call(callee, args) => self.call(ctx, e, callee, args),
            EK::Asm(a) => {
                self.inline_asm(ctx, a, e)?;
                Ok(ctx.tm.konst(32, 0))
            }
            EK::VaStart(ap) => {
                let (a, _) = self.lvalue(ctx, ap)?;
                let Some(base) = self.frames.last().and_then(|f| f.va) else {
                    return self.unsupported("va_start outside a variadic function", e);
                };
                ctx.mem_write(&mut self.mem, a, 4, base);
                Ok(ctx.tm.konst(32, 0))
            }
            EK::VaArg(ap) => {
                // AAPCS ("Additional Types", "Parameter Passing"): the va_list points into
                // the argument word sequence; an argument whose type needs 8-byte alignment
                // starts at an even word, and every argument takes a whole number of words.
                let (a, _) = self.lvalue(ctx, ap)?;
                let cur = self.read(ctx, a, 4);
                let record = matches!(p.ty(e.ty), Type::Record(_));
                let size = p.size_of(e.ty).unwrap_or(4);
                if size == 0 {
                    return self.unsupported("va_arg of an empty structure", e);
                }
                let wide = p.align_of(e.ty) == 8;
                let slot = size.div_ceil(4) * 4;
                let area = ctx.region(cur).and_then(|b| self.va_areas.get(&b).map(|&v| (b, v)));
                let at = if let Some((base, (start, words))) = area {
                    let (ts, c) = ctx.tm.linear(cur);
                    if ts.len() != 1 {
                        return self.unsupported("va_list position is not a constant", e);
                    }
                    let mut off = c as u32;
                    if wide && !(start + off / 4).is_multiple_of(2) {
                        off += 4;
                    }
                    if off + slot > 4 * words {
                        return Err(Stop::Truncated("variable arguments beyond the modelled area".into()));
                    }
                    ctx.tm.add_const(base, off as u64)
                } else if wide {
                    // A va_list from the caller: the save area and the stacked arguments are
                    // contiguous and 8-byte aligned, so the AAPCS rounds the pointer itself.
                    let up = ctx.tm.add_const(cur, 7);
                    let mask = ctx.tm.konst(32, 0xffff_fff8);
                    ctx.tm.and(up, mask)
                } else {
                    cur
                };
                let next = ctx.tm.add_const(at, slot as u64);
                // The argument and the va_list object are distinct objects: the compiler may
                // update the va_list before it reads the argument.
                let d1 = ctx.tm.sub(at, a);
                let d2 = ctx.tm.sub(a, at);
                let n4 = ctx.tm.konst(32, 4);
                let nsize = ctx.tm.konst(32, size as u64);
                let after = ctx.tm.ule(n4, d1);
                let before = ctx.tm.ule(nsize, d2);
                let apart = ctx.tm.and(after, before);
                if ctx.tm.as_const(apart).is_none() && !ctx.ub.contains(&apart) {
                    ctx.ub.push(apart);
                }
                if record {
                    // A structure is copied out of the argument words.
                    let t = self.temp(ctx, "va_arg");
                    self.copy(ctx, t, at, size);
                    ctx.mem_write(&mut self.mem, a, 4, next);
                    return Ok(t);
                }
                let raw = self.read(ctx, at, size as u8);
                ctx.mem_write(&mut self.mem, a, 4, next);
                Ok(ctx.tm.trunc(raw, p.bits(e.ty)))
            }
            EK::Alloca(count, es, decl) => {
                let n = self.eval(ctx, count)?;
                let n = ctx.tm.resize(n, 32, false);
                if let Some(d) = decl {
                    // An array has at least one element, and its size is representable.
                    let zero = ctx.tm.konst(32, 0);
                    let some = ctx.tm.ne(n, zero);
                    ctx.assume(some)?;
                    let max = ctx.tm.konst(32, (MAX_DYN / (*es).max(1)) as u64);
                    let fits = ctx.tm.ule(n, max);
                    ctx.assume(fits)?;
                    // Reaching the declaration again ends the life of the previous object.
                    self.kill_vlas(|x| x == *d);
                }
                let bytes = ctx.tm.scale(n, *es as u64);
                let base = self.alloca(ctx, bytes)?;
                // `alloca` memory suits any type; an array's elements are aligned for their
                // size at most.
                let align = match decl {
                    Some(_) => 1u32 << (*es).max(1).trailing_zeros().min(3),
                    None => 8,
                };
                self.obj_aligns.insert(base, align);
                if let Some(d) = decl {
                    self.frames.last_mut().unwrap().vlas.push((*d, base));
                }
                Ok(base)
            }
            EK::VlaLive(live) => {
                self.kill_vlas(|x| !live.contains(&x));
                Ok(ctx.tm.konst(32, 0))
            }
        }
    }

    /// A system instruction (`asm:cpsid i`, `asm:mrs primask`, ...): an event the binary must
    /// perform at the same point, with the same value handed to the system (`args`), ordered
    /// like an access to a volatile object, or with `memory` (the statement clobbers memory)
    /// like a call to an external function.  With `output`, the value the system hands back,
    /// the same unknown on both sides.
    pub(super) fn sys_event(
        &mut self,
        ctx: &mut Ctx,
        name: String,
        args: Vec<(T, bool)>,
        output: bool,
        memory: bool,
    ) -> Option<T> {
        self.pending_masks.clear();
        self.pending_fp = Default::default();
        let ret = output.then_some((32, false));
        let r = if memory {
            // Like a call to an unknown function, as far as memory is concerned.
            self.event(ctx, &name, args, ret, false)
        } else {
            let k = self.events.len();
            let ret = ret.map(|(w, signed)| (ctx.event_sym(&format!("ret{k}:{name}"), w), signed));
            self.events.push(Event {
                name,
                args,
                arg_masks: Vec::new(),
                writes: Vec::new(),
                epoch: self.mem.epoch,
                ret,
                noreturn: false,
                escaped: Vec::new(),
                exposed: self.mem.exposed.clone(),
                asm: Some(false),
                returns_twice: false,
                fp: Default::default(),
            });
            ret.map(|r| r.0)
        };
        if let Some(ev) = self.events.last_mut() {
            ev.asm = Some(memory);
        }
        r
    }

    /// The condition `v != 0` for a scalar of type `ty`.
    fn truth(&mut self, ctx: &mut Ctx, v: T, ty: TypeId) -> T {
        if self.prog().is_float(ty) {
            crate::fp::nonzero(&mut ctx.tm, v)
        } else {
            // The address of a live object, or of a place in it, is not null.
            if let Some((base, off)) = ctx.private_split(v)
                && let Some(&(size, _)) = self.objs.get(&base)
                && let Some(d) = ctx.tm.as_const(off)
                && d <= if self.dyn_objs.contains_key(&base) {
                    MAX_DYN
                } else {
                    size
                } as u64
            {
                return ctx.tm.tru();
            }
            ctx.tm.nonzero(v)
        }
    }

    /// A conversion to or from a floating-point type; `v` is the value of `x`.
    fn float_cast(&mut self, ctx: &mut Ctx, e: &Expr, x: &Expr, v: T) -> R<T> {
        use crate::fp;
        let p = self.prog();
        let w = p.bits(e.ty);
        match (p.is_float(x.ty), p.is_float(e.ty)) {
            (true, true) => Ok(fp::convert(&mut ctx.tm, v, w)),
            (false, true) => {
                if !(p.is_integer(x.ty) || x.ty == BOOL) {
                    return self.unsupported("conversion of a pointer to floating point", e);
                }
                // The integer promotions first; long long converts directly.
                let signed = p.is_signed(x.ty);
                let wide = ctx.tm.resize(v, p.bits(x.ty).max(32), signed);
                Ok(fp::from_int(&mut ctx.tm, wide, signed, w))
            }
            (true, false) => {
                if e.ty == BOOL {
                    let nz = fp::nonzero(&mut ctx.tm, v);
                    return Ok(ctx.tm.zext(nz, 8));
                }
                if !p.is_integer(e.ty) {
                    return self.unsupported("conversion of a floating-point value to a pointer", e);
                }
                // Undefined unless the truncated value fits the destination type.  Types narrower
                // than int are converted through int, which then holds the value.
                let signed = p.is_signed(e.ty);
                let iw = w.max(32);
                let conv_signed = signed || w < 32;
                let ok = fp::to_int_defined(&mut ctx.tm, v, signed, w);
                ctx.assume(ok)?;
                let r = fp::to_int(&mut ctx.tm, v, conv_signed, iw);
                let t = ctx.tm.trunc(r, w);
                if w < iw {
                    // The value fits the narrow type, so the int holds exactly that value.
                    let back = ctx.tm.resize(t, iw, signed);
                    let fits = ctx.tm.eq(back, r);
                    ctx.assume(fits)?;
                }
                Ok(t)
            }
            (false, false) => unreachable!(),
        }
    }

    fn float_binop(&mut self, ctx: &mut Ctx, e: &Expr, op: BinOp, a: T, b: T) -> R<T> {
        use crate::fp;
        let tm = &mut ctx.tm;
        let c = match op {
            BinOp::Add => return Ok(fp::fadd(tm, a, b)),
            BinOp::Sub => return Ok(fp::fsub(tm, a, b)),
            BinOp::Mul => return Ok(fp::fmul(tm, a, b)),
            BinOp::Div => return Ok(fp::fdiv(tm, a, b)),
            BinOp::Eq => fp::eq(tm, a, b),
            BinOp::Ne => {
                let c = fp::eq(tm, a, b);
                tm.not(c)
            }
            BinOp::Lt => fp::lt(tm, a, b),
            BinOp::Le => fp::le(tm, a, b),
            _ => return self.unsupported("operator on floating-point operands", e),
        };
        Ok(self.bool_to_int(ctx, c))
    }

    fn binop(&mut self, ctx: &mut Ctx, op: BinOp, a: T, b: T, signed: bool) -> R<T> {
        let tm = &mut ctx.tm;
        let w = tm.width(a);
        Ok(match op {
            BinOp::Add | BinOp::Sub => {
                let r = if op == BinOp::Add { tm.add(a, b) } else { tm.sub(a, b) };
                if signed {
                    // Signed overflow is undefined.
                    let x = if op == BinOp::Add { tm.xor(a, r) } else { tm.xor(a, b) };
                    let y = if op == BinOp::Add { tm.xor(b, r) } else { tm.xor(a, r) };
                    let both = tm.and(x, y);
                    let ovf = tm.extract(both, w - 1, 1);
                    let ok = tm.not(ovf);
                    ctx.assume(ok)?;
                }
                r
            }
            BinOp::Mul => {
                let r = crate::sym::mul64(tm, a, b);
                if signed && w <= 32 {
                    let (wa, wb) = (tm.sext(a, 2 * w), tm.sext(b, 2 * w));
                    let wide = tm.mul(wa, wb);
                    let back = tm.sext(r, 2 * w);
                    let ok = tm.eq(wide, back);
                    ctx.assume(ok)?;
                }
                r
            }
            BinOp::Div | BinOp::Rem => {
                let z = tm.konst(w, 0);
                let nz = tm.ne(b, z);
                ctx.assume(nz)?;
                let tm = &mut ctx.tm;
                if signed {
                    let min = tm.konst(w, 1u64 << (w - 1));
                    let m1 = tm.konst(w, mask(w));
                    let (e1, e2) = (tm.eq(a, min), tm.eq(b, m1));
                    let bad = tm.and(e1, e2);
                    let ok = tm.not(bad);
                    ctx.assume(ok)?;
                }
                let tm = &mut ctx.tm;
                match (op, signed) {
                    (BinOp::Div, true) => tm.sdiv(a, b),
                    (BinOp::Div, false) => tm.udiv(a, b),
                    (_, true) => tm.srem(a, b),
                    (_, false) => tm.urem(a, b),
                }
            }
            BinOp::And => tm.and(a, b),
            BinOp::Or => tm.or(a, b),
            BinOp::Xor => tm.xor(a, b),
            BinOp::Shl | BinOp::Shr => {
                let wb = tm.width(b);
                let lim = tm.konst(wb, w as u64);
                let ok = tm.ult(b, lim);
                ctx.assume(ok)?;
                let tm = &mut ctx.tm;
                let amt = tm.resize(b, w, false);
                match (op, signed) {
                    (BinOp::Shl, _) => tm.shl(a, amt),
                    (_, true) => tm.ashr(a, amt),
                    (_, false) => tm.lshr(a, amt),
                }
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le => {
                // Two addresses within one local object compare as their offsets do: the
                // object does not wrap around the end of the address space.
                let (a, b) = match (op, w) {
                    (BinOp::Lt | BinOp::Le, 32) if !signed => match (ctx.private_split(a), ctx.private_split(b)) {
                        (Some((ba, oa)), Some((bb, ob))) if ba == bb && self.objs.contains_key(&ba) => {
                            let bias = ctx.tm.konst(32, 0x4000_0000);
                            (ctx.tm.add(oa, bias), ctx.tm.add(ob, bias))
                        }
                        _ => (a, b),
                    },
                    _ => (a, b),
                };
                let tm = &mut ctx.tm;
                let c = match (op, signed) {
                    (BinOp::Eq, _) => tm.eq(a, b),
                    (BinOp::Ne, _) => tm.ne(a, b),
                    (BinOp::Lt, true) => tm.slt(a, b),
                    (BinOp::Lt, false) => tm.ult(a, b),
                    (_, true) => tm.sle(a, b),
                    (_, false) => tm.ule(a, b),
                };
                tm.zext(c, 32)
            }
        })
    }

    // ----- calls ----------------------------------------------------------------

    fn call(&mut self, ctx: &mut Ctx, e: &Expr, callee: &Expr, args: &[Expr]) -> R<T> {
        let p = self.prog();
        let fid = match &callee.kind {
            EK::Addr(f) if matches!(f.kind, EK::Func(_)) => {
                let EK::Func(id) = f.kind else { unreachable!() };
                id
            }
            _ => {
                let v = self.eval(ctx, callee)?;
                let ft = match p.pointee(callee.ty).map(|t| p.ty(t)) {
                    Some(Type::Func(ft)) => Some(&**ft),
                    _ => None,
                };
                if self.modular && ctx.unique_value(v).is_none() {
                    // The binary may test the pointer against a function it has a copy of
                    // inline (speculative devirtualisation): the source makes the same
                    // distinction for the callees it follows.
                    let env = self.env;
                    let mut known = None;
                    for (id, _) in env
                        .callable
                        .iter()
                        .enumerate()
                        .filter(|&(id, &c)| c && !self.opaque[id])
                    {
                        let Some(addr) = env.func_addr[id] else { continue };
                        if ft.is_none_or(|ft| !p.funcs_may_be_compatible(ft, &p.funcs[id].ty, 0)) {
                            continue;
                        }
                        let k = ctx.tm.konst(32, (addr | 1) as u64);
                        let same = ctx.tm.eq(v, k);
                        if ctx.branch(same)? {
                            known = Some(id as u32);
                            break;
                        }
                    }
                    match known {
                        Some(id) => id,
                        None => return self.indirect_call(ctx, e, callee, v, args),
                    }
                } else {
                    match self.resolve_callee(ctx, v, ft)? {
                        Some(id) => id,
                        None => return self.indirect_call(ctx, e, callee, v, args),
                    }
                }
            }
        };
        let f = &p.funcs[fid as usize];
        let ret_ty = f.ty.ret;
        let void = ctx.tm.konst(32, 0);
        if let Some((g, model)) = self.machine_model.clone()
            && g == fid
        {
            let mut regs = Vec::with_capacity(args.len());
            for (a, &pt) in args.iter().zip(f.ty.params.iter()) {
                if !p.is_scalar(pt) || p.bits(pt) > 32 || p.is_float(pt) {
                    return self.unsupported("argument of a function computed by the binary", a);
                }
                let v = self.eval(ctx, a)?;
                let v = ctx.tm.resize(v, p.bits(pt), p.is_signed(a.ty));
                regs.push(ctx.tm.resize(v, 32, p.is_signed(pt)));
            }
            if args.len() != f.ty.params.len()
                || regs.len() > 4
                || !p.is_scalar(ret_ty)
                || p.is_float(ret_ty)
                || p.bits(ret_ty) > 32
            {
                return self.unsupported("call of a function computed by the binary", e);
            }
            let r0 = model(ctx, &regs)?;
            return Ok(ctx.tm.trunc(r0, p.bits(ret_ty)));
        }
        let opaque = f.body.is_some() && (f.opaque || self.opaque.get(fid as usize).copied().unwrap_or(false));
        if f.body.is_some() && !opaque {
            // Structure arguments are designated by address; `run_function` copies them.
            let mut vals = Vec::with_capacity(args.len());
            for (i, a) in args.iter().enumerate() {
                if !(p.is_scalar(a.ty) || matches!(p.ty(a.ty), Type::Record(_))) {
                    return self.unsupported("non-integer argument", a);
                }
                let v = self.eval(ctx, a)?;
                if i >= f.nparams && f.variadic_def && matches!(p.ty(a.ty), Type::Record(_)) {
                    // A variable structure argument is passed as its words (AAPCS rules
                    // C.3-C.5): a 64-bit first piece if it needs 8-byte alignment, then words.
                    let size = p.size_of(a.ty).unwrap_or(0);
                    let mut off = 0;
                    while off < size {
                        let n = if off == 0 && p.align_of(a.ty) == 8 { 8 } else { 4 };
                        let at = ctx.tm.add_const(v, off as u64);
                        let have = n.min(size - off);
                        let w = self.read(ctx, at, have as u8);
                        // A full first piece of 8 bytes stays 64-bit (aligned to an even
                        // word); a short last piece stays short (its padding is not passed).
                        vals.push(if have == 8 || have < 4 { w } else { ctx.tm.zext(w, 32) });
                        off += n;
                    }
                    continue;
                }
                vals.push(v);
            }
            let r = self.run_function(ctx, fid, &vals)?;
            return Ok(r.unwrap_or(void));
        }
        let vals = self.event_args(ctx, args)?;
        // Built-ins with known semantics (a function the source defines is what its body says).
        match if opaque { "" } else { &*f.name } {
            "__builtin_unreachable" => return Err(Stop::Undefined),
            // Memory barriers: the `dmb ish` compilers emit for them, ordered with memory.
            "__sync_synchronize" => {
                self.fence(ctx);
                return Ok(void);
            }
            "__atomic_thread_fence" if vals.len() == 1 => {
                if ctx.tm.as_const(vals[0].0) != Some(0) {
                    self.fence(ctx);
                }
                return Ok(void);
            }
            "__atomic_signal_fence" => return Ok(void),
            "__builtin_trap" => {
                self.event(ctx, "<trap>", Vec::new(), None, true);
                return Err(Stop::Halt);
            }
            "__builtin_bswap16" | "__builtin_bswap32" | "__builtin_bswap64" if vals.len() == 1 => {
                return Ok(ctx.tm.bswap(vals[0].0));
            }
            "__builtin_ctz" | "__builtin_ctzl" | "__builtin_ctzll" if vals.len() == 1 => {
                // Undefined for zero.
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                ctx.assume(nz)?;
                let c = ctx.tm.ctz(v);
                return Ok(ctx.tm.trunc(c, 32));
            }
            "__builtin_clzl" | "__builtin_clzll" if vals.len() == 1 => {
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                ctx.assume(nz)?;
                let c = ctx.tm.clz(v);
                return Ok(ctx.tm.trunc(c, 32));
            }
            "__builtin_popcount" | "__builtin_popcountl" | "__builtin_popcountll" if vals.len() == 1 => {
                let c = ctx.tm.popcount(vals[0].0);
                return Ok(ctx.tm.trunc(c, 32));
            }
            "__builtin_parity" if vals.len() == 1 => {
                let c = ctx.tm.popcount(vals[0].0);
                let b = ctx.tm.extract(c, 0, 1);
                return Ok(ctx.tm.zext(b, 32));
            }
            "__builtin_ffs" if vals.len() == 1 => {
                // One plus the index of the lowest set bit; zero for zero.
                let v = vals[0].0;
                let c = ctx.tm.ctz(v);
                let c1 = ctx.tm.add_const(c, 1);
                let z = ctx.tm.konst(32, 0);
                let nz = ctx.tm.nonzero(v);
                return Ok(ctx.tm.ite(nz, c1, z));
            }
            "memset" | "memcpy" | "memmove" if vals.len() == 3 => {
                // With a known length these are plain memory effects (the compiler may expand them inline).
                if let Some(n) = ctx.unique_value(vals[2].0)
                    && n <= MAX_MEM_INLINE
                {
                    let dst = vals[0].0;
                    if &*f.name == "memset" {
                        let byte = ctx.tm.trunc(vals[1].0, 8);
                        mem_fill(ctx, &mut self.mem, dst, byte, n as u32);
                    } else {
                        if &*f.name == "memcpy" {
                            no_partial_overlap(ctx, dst, vals[1].0, n as u32);
                        }
                        self.copy(ctx, dst, vals[1].0, n as u32);
                    }
                    return Ok(dst);
                }
            }
            // Library string functions on string literals have a value known at compile time.
            "strlen" if vals.len() == 1 => {
                if let Some(s) = self.literal(ctx, vals[0].0)
                    && let Some(s) = c_str(s)
                {
                    return Ok(ctx.tm.konst(32, s.len() as u64));
                }
            }
            "strcmp" if vals.len() == 2 => {
                if let (Some(a), Some(b)) = (self.literal(ctx, vals[0].0), self.literal(ctx, vals[1].0))
                    && let (Some(a), Some(b)) = (c_str(a), c_str(b))
                {
                    return Ok(compare_result(ctx, a, b));
                }
            }
            "memcmp" if vals.len() == 3 => {
                if let Some(n) = ctx.tm.as_const(vals[2].0)
                    && let (Some(a), Some(b)) = (self.literal(ctx, vals[0].0), self.literal(ctx, vals[1].0))
                    && let (Some(a), Some(b)) = (a.get(..n as usize), b.get(..n as usize))
                {
                    return Ok(compare_result(ctx, a, b));
                }
            }
            "__builtin_clz" | "__builtin_clzl" if vals.len() == 1 => {
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                ctx.assume(nz)?;
                return Ok(ctx.tm.clz(v));
            }
            "__builtin_clzll" if vals.len() == 1 => {
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                ctx.assume(nz)?;
                return Ok(clz64(ctx, v));
            }
            "__builtin_ctz" | "__builtin_ctzl" | "__builtin_ctzll" if vals.len() == 1 => {
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                ctx.assume(nz)?;
                return Ok(ctz(ctx, v));
            }
            "__builtin_ffs" | "__builtin_ffsl" if vals.len() == 1 => {
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                let t = ctz(ctx, v);
                let t1 = ctx.tm.add_const(t, 1);
                let zero = ctx.tm.konst(32, 0);
                return Ok(ctx.tm.ite(nz, t1, zero));
            }
            "__builtin_popcount" | "__builtin_popcountl" | "__builtin_popcountll" if vals.len() == 1 => {
                return Ok(popcount(ctx, vals[0].0));
            }
            "__builtin_parity" | "__builtin_parityl" if vals.len() == 1 => {
                let v = vals[0].0;
                let mut acc = ctx.tm.extract(v, 0, 1);
                for i in 1..ctx.tm.width(v) {
                    let b = ctx.tm.extract(v, i, 1);
                    acc = ctx.tm.xor(acc, b);
                }
                return Ok(ctx.tm.zext(acc, 32));
            }
            "__builtin_fabsf" | "__builtin_fabs" | "__builtin_fabsl" | "fabsf" | "fabs" | "fabsl"
                if vals.len() == 1 && p.is_float(ret_ty) && ctx.tm.width(vals[0].0) == p.bits(ret_ty) =>
            {
                return Ok(crate::fp::fabs(&mut ctx.tm, vals[0].0));
            }
            // `<math.h>` functions that are IEEE operations (`sqrt`, `fma`, `fmin`, `trunc`, ...).
            name if p.is_float(ret_ty) && crate::fp::math_signature(name).is_some() => {
                let args: Vec<T> = vals.iter().map(|v| v.0).collect();
                if let Some(v) = crate::fp::math_call(&mut ctx.tm, name, &args) {
                    return Ok(v);
                }
            }
            "__builtin_abs" | "__builtin_labs" | "abs" | "labs" if vals.len() == 1 => {
                let v = vals[0].0;
                let min = ctx.tm.konst(32, 1 << 31);
                let ok = ctx.tm.ne(v, min);
                ctx.assume(ok)?;
                let z = ctx.tm.konst(32, 0);
                let neg = ctx.tm.slt(v, z);
                let n = ctx.tm.neg(v);
                return Ok(ctx.tm.ite(neg, n, v));
            }
            _ => {}
        }
        let noreturn = NORETURN.contains(&&*f.name) || p.noreturn.contains(&f.name);
        self.fp_sig(&f.ty);
        if let Type::Record(_) = p.ty(ret_ty)
            && let Some(size) = p.size_of(ret_ty).filter(|&s| s > 4)
            && !noreturn
        {
            // A larger structure comes back through memory: the caller passes the address of a
            // temporary as a hidden first argument and the callee fills it in.  The temporary is
            // reachable by the callee for the duration of this call only.
            let t = self.temp(ctx, "ret");
            self.objs.insert(t, (size, format!("&tmp.ret#{}", self.temps)));
            let mut vals = vals;
            vals.insert(0, (t, false));
            self.pending_masks.iter_mut().for_each(|m| m.0 += 1);
            self.pending_fp.groups.insert(0, (1, None));
            self.event(ctx, &f.name, vals, None, false);
            self.escaped.retain(|&b| b != t);
            self.objs.remove(&t);
            return Ok(t);
        }
        let ret = self.event_ret(e, ret_ty)?.filter(|_| !noreturn);
        // What the C library promises about the result, which a compiler of a hosted
        // program relies on whoever provides the function: the formatted length.
        let at_least = match (&*f.name, self.env.hosted) {
            ("sprintf", true) => vals.get(1),
            ("snprintf", true) => vals.get(2),
            _ => None,
        }
        .and_then(|fmt| self.literal(ctx, fmt.0))
        .map(printf_min_len);
        // These return their first argument.
        let returns_dest = (self.env.hosted && !opaque)
            .then(|| match (&*f.name, vals.len()) {
                ("memcpy" | "memmove" | "memset" | "strncpy" | "strncat", 3) | ("strcpy" | "strcat", 2) => {
                    Some(vals[0].0)
                }
                _ => None,
            })
            .flatten();
        let twice = RETURNS_TWICE.contains(&&*f.name) || p.returns_twice.contains(&f.name);
        if twice && self.frames.len() > 1 {
            // The frame that would be re-entered is the binary's, and which function of the
            // binary that is depends on what the compiler inlined.
            return Err(Stop::Unsupported(format!(
                "call to {}, which may return twice, from a function inlined into the one under verification",
                f.name
            )));
        }
        let r = self.event(ctx, &f.name, vals, ret, noreturn);
        if noreturn {
            return Err(Stop::Halt);
        }
        if let (Some(dest), Some(r)) = (returns_dest, r)
            && ctx.tm.width(r) == 32
        {
            let same = ctx.tm.eq(r, dest);
            ctx.assume(same)?;
        }
        if let (Some(n), Some(r)) = (at_least, r)
            && ctx.tm.width(r) == 32
        {
            let lo = ctx.tm.konst(32, n as u64);
            let ok = ctx.tm.sle(lo, r);
            ctx.assume(ok)?;
        }
        if twice && let Some(ev) = self.events.last_mut() {
            ev.returns_twice = true;
        }
        self.event_result(ctx, ret_ty, r)
    }

    /// Argument values of a call to unknown code, as the sequence of integers the AAPCS passes.
    fn event_args(&mut self, ctx: &mut Ctx, args: &[Expr]) -> R<Vec<(T, bool)>> {
        let p = self.prog();
        let mut vals = Vec::with_capacity(args.len());
        self.pending_masks.clear();
        // An argument may itself contain a call, which has a signature of its own: collect
        // this call's locally and hand it over once every argument has been evaluated.
        let mut fp = crate::sym::FpSig::default();
        for a in args {
            let before = vals.len();
            let class = match crate::hardfp::hfa(p, a.ty) {
                Ok(class) => class,
                Err(crate::hardfp::UnionFp) => {
                    fp.unmodelled = true;
                    None
                }
            };
            self.event_arg(ctx, a, &mut vals)?;
            fp.groups.push((vals.len() - before, class));
        }
        self.pending_fp = fp;
        Ok(vals)
    }

    /// One argument of a call to unknown code, as the integers the AAPCS passes.
    fn event_arg(&mut self, ctx: &mut Ctx, a: &Expr, vals: &mut Vec<(T, bool)>) -> R<()> {
        let p = self.prog();
        {
            if let Type::Record(_) = p.ty(a.ty) {
                let addr = self.eval(ctx, a)?;
                // A structure is passed as its words; one that needs 8-byte alignment starts like a 64-bit integer.
                let size = p.size_of(a.ty).unwrap_or(0);
                if size == 0 {
                    return self.unsupported("empty structure passed by value to an external function", a);
                }
                // Padding (inside the structure and up to the next word) holds unspecified
                // bits: only the value bits of each word are compared with what the binary passes.
                let vm = p.value_mask(a.ty);
                let mut off = 0;
                while off < size {
                    let n = if off == 0 && p.align_of(a.ty) == 8 { 8 } else { 4 };
                    let have = n.min(size - off);
                    let w = ctx.tm.add_const(addr, off as u64);
                    let v = self.read(ctx, w, have as u8);
                    let v = ctx.tm.zext(v, (n * 8) as u8);
                    let m = (0..n).fold(0u64, |m, i| {
                        m | (vm.get((off + i) as usize).copied().unwrap_or(0) as u64) << (8 * i)
                    });
                    if m != mask((n * 8) as u8) {
                        self.pending_masks.push((vals.len(), m));
                    }
                    vals.push((v, false));
                    off += n;
                }
                return Ok(());
            }
            if !p.is_scalar(a.ty) {
                return self.unsupported("non-integer argument", a);
            }
            vals.push((self.eval(ctx, a)?, p.is_signed(a.ty)));
        }
        Ok(())
    }

    /// How a call to unknown code returns a value of type `ret_ty`: (bits, signed) of the register value.
    fn event_ret(&self, e: &Expr, ret_ty: TypeId) -> R<Option<(u8, bool)>> {
        let p = self.prog();
        if ret_ty == VOID {
            return Ok(None);
        }
        if let Type::Record(_) = p.ty(ret_ty) {
            // Up to four bytes come back in r0; anything larger through a hidden pointer argument.
            return match p.size_of(ret_ty) {
                Some(1..=4) => Ok(Some((32, false))),
                _ => self.unsupported("external function returning a structure larger than 4 bytes", e),
            };
        }
        if !p.is_scalar(ret_ty) {
            return self.unsupported("call returning a non-integer value", e);
        }
        Ok(Some((p.bits(ret_ty), p.is_signed(ret_ty))))
    }

    /// The value of a call expression given the register value the callee returned.
    fn event_result(&mut self, ctx: &mut Ctx, ret_ty: TypeId, r: Option<T>) -> R<T> {
        let p = self.prog();
        let Some(r) = r else { return Ok(ctx.tm.konst(32, 0)) };
        if let Type::Record(_) = p.ty(ret_ty) {
            let size = p.size_of(ret_ty).unwrap_or(4) as u8;
            let t = self.temp(ctx, "call");
            let v = ctx.tm.trunc(r, size * 8);
            ctx.mem_write(&mut self.mem, t, size, v);
            return Ok(t);
        }
        if p.is_float(ret_ty) {
            ctx.input_float(r)?;
        }
        Ok(r)
    }

    /// Which function does the pointer value `v` designate?  A value the path condition pins is
    /// looked up directly; otherwise every function of the program that the binary contains is
    /// tried in address order, as far as its type allows calling it through this pointer.  None
    /// when the pointer is none of them: the callee is unknown code.
    fn resolve_callee(&mut self, ctx: &mut Ctx, v: T, ft: Option<&FuncType>) -> R<Option<u32>> {
        if let Some(a) = ctx.unique_value(v) {
            let a = a as u32;
            return Ok(match self.env.addr_to_func.get(&(a & !1)) {
                Some(&id) => Some(id),
                None => self.env.ext_funcs.get(&(a | 1)).copied(),
            });
        }
        for &(addr, id) in &self.env.targets {
            let k = ctx.tm.konst(32, (addr | 1) as u64);
            let c = ctx.tm.eq(v, k);
            if ft.is_some_and(|ft| {
                !self
                    .prog()
                    .funcs_may_be_compatible(ft, &self.prog().funcs[id as usize].ty, 0)
            }) {
                // Calling a function through a pointer to an incompatible type is undefined.
                let ne = ctx.tm.not(c);
                ctx.assume(ne)?;
            } else if ctx.branch(c)? {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// A call through a pointer to unknown code: an observable event whose target (compared
    /// with the address the binary branches to) is the pointer value itself.
    fn indirect_call(&mut self, ctx: &mut Ctx, e: &Expr, callee: &Expr, target: T, args: &[Expr]) -> R<T> {
        let p = self.prog();
        let ft = match p.pointee(callee.ty).map(|t| p.ty(t)) {
            Some(Type::Func(ft)) => ft.clone(),
            _ => return self.unsupported("call through a non-function pointer", e),
        };
        let vals = self.event_args(ctx, args)?;
        let ret = self.event_ret(e, ft.ret)?;
        self.fp_sig(&ft);
        self.indirect.push((self.events.len(), target));
        let r = self.event(ctx, INDIRECT, vals, ret, false);
        self.event_result(ctx, ft.ret, r)
    }

    /// Complete the hard-float signature of the pending call from the callee's type.
    fn fp_sig(&mut self, ft: &FuncType) {
        self.pending_fp.variadic = ft.variadic;
        match crate::hardfp::hfa(self.prog(), ft.ret) {
            Ok(r) => self.pending_fp.ret = r,
            Err(crate::hardfp::UnionFp) => self.pending_fp.unmodelled = true,
        }
    }

    fn event(
        &mut self,
        ctx: &mut Ctx,
        name: &str,
        args: Vec<(T, bool)>,
        ret: Option<(u8, bool)>,
        noreturn: bool,
    ) -> Option<T> {
        let k = self.events.len();
        let ret = ret.map(|(w, signed)| (ctx.event_sym(&format!("ret{k}:{name}"), w), signed));
        let escaped = self.escapes(ctx, &args, k, noreturn);
        self.events.push(Event {
            name: name.to_string(),
            args,
            arg_masks: std::mem::take(&mut self.pending_masks),
            writes: std::mem::take(&mut self.mem.world),
            epoch: self.mem.epoch,
            ret,
            noreturn,
            escaped,
            exposed: self.mem.exposed.clone(),
            asm: None,
            returns_twice: false,
            fp: std::mem::take(&mut self.pending_fp),
        });
        // The callee may have changed any world memory.
        self.mem.epoch += 1;
        ret.map(|r| r.0)
    }

    /// The rest of the string literal `ptr` points into, if it is a constant pointer into one.
    fn literal(&self, ctx: &mut Ctx, ptr: T) -> Option<&'a [u8]> {
        let p = self.prog();
        if let Some(a) = ctx.tm.as_const(ptr) {
            return p.strings.iter().zip(&self.env.str_addr).find_map(|(s, sa)| {
                let o = (a as u32).checked_sub((*sa)?)? as usize;
                s.get(o..).filter(|r| !r.is_empty())
            });
        }
        let (base, off) = ctx.private_split(ptr)?;
        let sid = *self.str_bases.get(&base)?;
        let o = ctx.tm.as_const(off)? as usize;
        p.strings[sid as usize].get(o..)
    }

    /// If `v` points into a live local object, that object is from now on reachable from outside.
    fn note_escape(&mut self, ctx: &mut Ctx, v: T) {
        if ctx.tm.width(v) == 32
            && let Some((base, _)) = ctx.private_split(v)
            && self.objs.contains_key(&base)
            && !self.escaped.contains(&base)
        {
            self.escaped.push(base);
        }
    }

    /// Local objects the callee of call number `k` can reach: those whose address is passed now or was
    /// passed to an earlier call, and those pointed to from inside such objects.  Their contents are
    /// recorded for comparison with the binary's stack and then replaced by fresh symbols, since the
    /// callee may have written to them.
    ///
    /// Bytes the C program never wrote hold indeterminate values; no conforming callee can depend on
    /// them, so the binary is free to hold anything there and they are not compared.
    fn escapes(&mut self, ctx: &mut Ctx, args: &[(T, bool)], k: usize, noreturn: bool) -> Vec<Escaped> {
        for &(v, _) in args {
            self.note_escape(ctx, v);
        }
        // A pointer to a local stored in memory the callee can read hands the local over as well.
        let stored: Vec<T> = self.mem.world.iter().filter(|w| w.size == 4).map(|w| w.val).collect();
        for v in stored {
            self.note_escape(ctx, v);
        }
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.escaped.len() {
            let base = self.escaped[i];
            i += 1;
            let (size, name) = self.objs[&base].clone();
            if let Some(&total) = self.dyn_objs.get(&base) {
                // Every byte the program wrote is in the object's log; a pointer stored there
                // hands over what it points to.
                let log = ctx
                    .region(base)
                    .and_then(|r| self.mem.private.get(&r))
                    .cloned()
                    .unwrap_or_default();
                for w in &log {
                    if w.havoc.is_none() && w.size == 4 {
                        self.note_escape(ctx, w.val);
                    }
                }
                out.push(Escaped {
                    base,
                    align: self.obj_aligns.get(&base).copied().unwrap_or(4),
                    size: 0,
                    dynamic: Some(Box::new(crate::sym::DynEscaped {
                        size: total,
                        log,
                        havoc: None,
                    })),
                    name,
                    pre: Vec::new(),
                    post: Vec::new(),
                });
                continue;
            }
            let mut pre = Vec::new();
            let mut off = 0;
            while off < size {
                let n: u8 = if size - off >= 4 { 4 } else { 1 };
                let a = ctx.tm.add_const(base, off as u64);
                let v = self.read(ctx, a, n);
                if !ctx.mentions_uninit(v) {
                    pre.push((off, n, Some(v)));
                    self.note_escape(ctx, v);
                } else {
                    for j in 0..n as u32 {
                        let a = ctx.tm.add_const(base, (off + j) as u64);
                        let b = self.read(ctx, a, 1);
                        let b = if ctx.mentions_uninit(b) { None } else { Some(b) };
                        pre.push((off + j, 1, b));
                    }
                }
                off += n as u32;
            }
            out.push(Escaped {
                base,
                size,
                align: self.obj_aligns.get(&base).copied().unwrap_or(4),
                dynamic: None,
                name,
                pre,
                post: Vec::new(),
            });
        }
        // From the callee's return on, pointers of unknown origin may point into these objects.
        for e in &out {
            if !self.mem.exposed.iter().any(|x| x.base == e.base) {
                self.mem.exposed.push(crate::sym::Exposed {
                    base: e.base,
                    size: e.size,
                    dyn_size: e.dynamic.as_ref().map(|d| d.size),
                    since: self.mem.epoch + 1,
                });
            }
        }
        if !noreturn {
            for (j, e) in out.iter_mut().enumerate() {
                if let Some(d) = &mut e.dynamic {
                    // The callee may have written all of it: unknown contents from here on.
                    let id = crate::sym::HAVOC_BASE
                        + ((ctx.seg & 0xff) << 20)
                        + ((k as u32 & 0x3fff) << 6)
                        + (j as u32 & 63);
                    d.havoc = Some(id);
                    ctx.mem_havoc(&mut self.mem, e.base, d.size, id, e.base);
                    continue;
                }
                let mut off = 0;
                while off < e.size {
                    let n: u8 = if e.size - off >= 4 { 4 } else { 1 };
                    let v = ctx.event_sym(&format!("esc{k}:{}+{off}", e.name), n * 8);
                    let a = ctx.tm.add_const(e.base, off as u64);
                    ctx.mem_write(&mut self.mem, a, n, v);
                    e.post.push((off, n, v));
                    off += n as u32;
                }
            }
        }
        out
    }

    /// Execute function `fid` with the given argument values.  Returns its value (None for void
    /// functions and for a missing `return` value).
    pub fn run_function(&mut self, ctx: &mut Ctx, fid: u32, args: &[T]) -> R<Option<T>> {
        match self.run_segment(ctx, fid, Some(args), 0, &[])? {
            BodyEnd::Ret(v) => Ok(v),
            BodyEnd::Cut(_) => unreachable!("a segment from the entry of a callee ends at its return"),
        }
    }

    /// Run a function as one proof segment: from its entry (with `args`) or, for the outermost
    /// function, from block `start` with the memory already in `self.mem`, until it returns or
    /// reaches a cut block for the `cut_stop`-th time.  `assume` lists branch conditions known
    /// to hold at `start` (expression, truth value); they join the path condition.
    pub fn run_segment(
        &mut self,
        ctx: &mut Ctx,
        fid: u32,
        args: Option<&[T]>,
        start: usize,
        assume: &[(&Expr, bool)],
    ) -> R<BodyEnd> {
        let p = self.prog();
        let f = &p.funcs[fid as usize];
        let Some(body) = &f.body else {
            return Err(Stop::Unsupported(format!("function {} has no body", f.name)));
        };
        if let Some(why) = &f.unsupported {
            return Err(Stop::Unsupported(if self.frames.is_empty() {
                why.clone()
            } else {
                format!("calls {}: {why}", f.name)
            }));
        }
        if self.frames.len() >= ctx.limits.max_call_depth {
            return Err(Stop::Truncated("call depth limit".into()));
        }
        self.activations += 1;
        let act = self.activations;
        let mut locals = Vec::with_capacity(f.locals.len());
        for (i, l) in f.locals.iter().enumerate() {
            let name = format!("&{}.{}#{i}@{act}", f.name, l.name);
            let base = ctx.private_base(&name);
            self.objs.insert(base, (p.size_of(l.ty).unwrap_or(0), name));
            self.obj_types.insert(base, l.ty);
            self.obj_aligns.insert(base, p.align_of(l.ty).clamp(1, 8));
            locals.push(base);
        }
        for (i, &v) in args.unwrap_or(&[]).iter().enumerate().take(f.nparams) {
            let ty = f.locals[i].ty;
            if let Type::Record(_) = p.ty(ty) {
                // Passed by value: `v` is the address of the caller's object.
                self.copy(ctx, locals[i], v, p.size_of(ty).unwrap_or(0));
                continue;
            }
            if !p.is_scalar(ty) {
                return Err(Stop::Unsupported(format!(
                    "parameter {} of {} is not an integer or pointer",
                    i + 1,
                    f.name
                )));
            }
            let v = ctx.tm.resize(v, p.bits(ty), p.is_signed(ty));
            ctx.mem_write(&mut self.mem, locals[i], p.size_of(ty).unwrap_or(4) as u8, v);
        }
        let mut va = None;
        if f.variadic_def && args.is_none() {
            return Err(Stop::Unsupported(
                "loop proof: the function takes variable arguments".into(),
            ));
        }
        if let (true, Some(args)) = (f.variadic_def, args) {
            // Variable arguments follow the named ones in the AAPCS argument sequence: the
            // rest of r0-r3, then the stack.  The source sees them as one array of words
            // (what the binary builds by pushing the remaining registers below the stack
            // arguments).  `start` is the position of its first word in that sequence.
            let shapes: Vec<(u32, bool)> = f.locals[..f.nparams]
                .iter()
                .map(|l| (p.size_of(l.ty).unwrap_or(4), p.align_of(l.ty) == 8))
                .collect();
            let first = (matches!(p.ty(f.ty.ret), Type::Record(_)) && p.size_of(f.ty.ret).unwrap_or(0) > 4) as u8;
            let start = va_start_word(&shapes, first);
            // Padding words (before an 8-byte aligned argument) and the bytes after a
            // structure that does not fill its last word hold whatever the caller left there:
            // they are not written, so nothing is claimed about them.
            let mut words: Vec<Option<T>> = Vec::new();
            for &v in args.iter().skip(f.nparams) {
                let w = ctx.tm.width(v);
                if self.frames.is_empty() || w == 32 {
                    words.push(Some(ctx.tm.resize(v, 32, false)));
                } else if w < 32 {
                    // The last piece of a structure argument.
                    words.push(Some(v));
                } else {
                    if !(start as usize + words.len()).is_multiple_of(2) {
                        words.push(None);
                    }
                    words.push(Some(ctx.tm.extract(v, 0, 32)));
                    words.push(Some(ctx.tm.extract(v, 32, 32)));
                }
            }
            let name = format!("&{}.<va>@{act}", f.name);
            let base = ctx.private_base(&name);
            self.objs.insert(base, (4 * words.len() as u32, name));
            for (i, w) in words.iter().enumerate() {
                if let Some(w) = *w {
                    let a = ctx.tm.add_const(base, 4 * i as u64);
                    let n = ctx.tm.width(w) / 8;
                    ctx.mem_write(&mut self.mem, a, n, w);
                }
            }
            self.va_areas.insert(base, (start, words.len() as u32));
            va = Some(base);
        }
        // A segment that starts inside a loop starts from pointers of unknown derivation, which
        // cannot be told from those based on a `restrict` parameter: only a segment from the
        // entry relies on `restrict`.
        let live_restricts = self.restricts.len();
        for (i, &v) in args.unwrap_or(&[]).iter().enumerate().take(f.nparams) {
            // Only a pointer whose value is an input symbol can be recognised in addresses derived from it.
            if p.restrict_params.contains(&(fid, i as u32)) && matches!(ctx.tm.node(v), crate::term::Node::Sym(..)) {
                self.restricts.push((v, self.access_seq + 1));
            }
        }
        self.frames.push(Frame {
            func: fid,
            locals,
            va,
            allocas: Vec::new(),
            vlas: Vec::new(),
        });
        for &(e, want) in assume {
            let v = self.eval(ctx, e)?;
            let nz = ctx.tm.nonzero(v);
            let c = if want { nz } else { ctx.tm.not(nz) };
            if ctx.tm.is_false(c) {
                return Err(Stop::Undefined);
            }
            if !ctx.tm.is_true(c) && !ctx.pc.contains(&c) {
                ctx.pc.push(c);
            }
        }
        if self.frames.len() == 1 {
            self.seg_restricts = live_restricts;
        }
        let r = self.run_body(ctx, body, f.ty.ret, start, args.is_none());
        self.end_frame(r, live_restricts)
    }

    /// Continue a segment that stopped at cut block `block` (see `run_segment`), until it
    /// returns or arrives at a cut block for the `cut_stop`-th time (counting all arrivals so
    /// far).  The arrival it stopped at is not counted again.
    pub fn resume(&mut self, ctx: &mut Ctx, block: usize) -> R<BodyEnd> {
        let p = self.prog();
        let fid = self.frames.last().expect("a live frame").func;
        let f = &p.funcs[fid as usize];
        let body = f.body.as_ref().expect("a function with a body");
        let r = self.run_body(ctx, body, f.ty.ret, block, true);
        self.end_frame(r, self.seg_restricts)
    }

    fn end_frame(&mut self, r: R<BodyEnd>, live_restricts: usize) -> R<BodyEnd> {
        if let Ok(BodyEnd::Cut(_)) = r {
            // Stopped at a cut point: the frame stays live for the state to be examined.
            return r;
        }
        let va = self.frames.last().and_then(|f| f.va);
        self.restricts.truncate(live_restricts);
        if let Some(base) = va {
            self.mem.private.remove(&base);
            self.objs.remove(&base);
            self.va_areas.remove(&base);
            self.escaped.retain(|&e| e != base);
            self.mem.exposed.retain(|e| e.base != base);
        }
        let frame = self.frames.pop().unwrap();
        // Locals die with the activation.
        for l in frame.locals.into_iter().chain(frame.allocas) {
            self.dyn_objs.remove(&l);
            self.mem.private.remove(&l);
            self.objs.remove(&l);
            self.escaped.retain(|&e| e != l);
            self.mem.exposed.retain(|e| e.base != l);
        }
        let _ = frame.func;
        r
    }

    /// Are there local objects whose address an external function has seen?
    pub fn has_escaped(&self) -> bool {
        !self.escaped.is_empty() || !self.mem.exposed.is_empty()
    }

    fn run_body(&mut self, ctx: &mut Ctx, body: &Body, ret_ty: TypeId, start: usize, mut skip_cut: bool) -> R<BodyEnd> {
        let p = self.prog();
        let mut b = start;
        loop {
            ctx.step()?;
            if self.frames.len() == 1 && !self.cut_blocks.is_empty() {
                if !skip_cut && self.cut_blocks.contains(&b) {
                    if !self.dyn_objs.is_empty() {
                        return Err(Stop::Unsupported(
                            "loop proof: an object of dynamic size (variable-length array, alloca) is live".into(),
                        ));
                    }
                    self.cut_snaps.push(CutSnap {
                        block: b,
                        mem: self.mem.clone(),
                        last_br: self.last_br,
                    });
                    if self.cut_snaps.len() >= self.cut_stop {
                        return Ok(BodyEnd::Cut(b));
                    }
                }
                self.last_br = None;
            }
            skip_cut = false;
            let blk = &body.blocks[b];
            for op in &blk.ops {
                self.cov.push(op.cov);
                crate::explain::report::at_src(ctx.pc.len(), op.cov);
                match &op.kind {
                    OpKind::Eval(e) => {
                        self.eval(ctx, e)?;
                    }
                    OpKind::Init { var, zero, items } => {
                        let base = self.frames.last().unwrap().locals[*var as usize];
                        let lty = p.funcs[self.frames.last().unwrap().func as usize].locals[*var as usize].ty;
                        self.init_object(ctx, base, lty, *zero, items)?;
                    }
                }
            }
            if blk.term_cov != super::lower::NO_COV {
                self.cov.push(blk.term_cov);
                crate::explain::report::at_src(ctx.pc.len(), blk.term_cov);
            }
            match &blk.term {
                Term::Jump(t) => b = *t,
                Term::Br(c, t, f) => {
                    let v = self.eval(ctx, c)?;
                    let nz = self.truth(ctx, v, c.ty);
                    let taken = ctx.branch(nz)?;
                    if self.frames.len() == 1 {
                        self.last_br = Some((b, taken));
                    }
                    b = if taken { *t } else { *f };
                }
                Term::Switch(e, cases, default) => {
                    let v = self.eval(ctx, e)?;
                    let w = ctx.tm.width(v);
                    let mut target = *default;
                    for (lo, hi, blk) in cases {
                        let k = ctx.tm.konst(w, *lo);
                        let c = if lo == hi {
                            ctx.tm.eq(v, k)
                        } else {
                            // lo <= v <= hi in the type of the controlling expression.
                            let d = ctx.tm.sub(v, k);
                            let span = ctx.tm.konst(w, hi.wrapping_sub(*lo));
                            ctx.tm.ule(d, span)
                        };
                        if ctx.branch(c)? {
                            target = *blk;
                            break;
                        }
                    }
                    b = target;
                }
                Term::Ret(None) => return Ok(BodyEnd::Ret(None)),
                Term::Ret(Some(e)) if matches!(p.ty(ret_ty), Type::Record(_)) => {
                    // The result outlives the locals: copy it to a temporary.
                    let v = self.eval(ctx, e)?;
                    let t = self.temp(ctx, "ret");
                    self.copy(ctx, t, v, p.size_of(ret_ty).unwrap_or(0));
                    return Ok(BodyEnd::Ret(Some(t)));
                }
                Term::Ret(Some(e)) => {
                    if !p.is_scalar(ret_ty) {
                        return self.unsupported("returning a non-integer value", e);
                    }
                    return Ok(BodyEnd::Ret(Some(self.eval(ctx, e)?)));
                }
                Term::Unreachable => return Err(Stop::Undefined),
            }
        }
    }
}
