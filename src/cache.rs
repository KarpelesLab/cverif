//! A cache of verification results on disk (`--cache DIR`).
//!
//! A result is reused only under a key that covers everything the proof can depend on.  A
//! wrong hit would be a false proof, so the key errs on the side of including too much:
//!
//! * the tool itself (its version and the bytes of the executable) and the options that
//!   bear on a result;
//! * the source: the function, and transitively every function and object it names, with
//!   the initial values of the objects and the string literals; every type of the program;
//!   and, if anything in that closure calls through a pointer, the whole program (any
//!   function may then be the one called);
//! * the binding: the address of every function and object in that closure, and what the
//!   source environment derives from the whole program (which objects nothing modifies,
//!   where nothing can be stored);
//! * the image: its symbol table, and every byte of it except the code of the functions
//!   this one cannot reach.  Reach is decided from the machine code: direct calls and jumps,
//!   decoding at every halfword so that no instruction is missed; a function that makes a
//!   call or jump through a register, or forms the address of code, can reach everything.
//!
//! Results that depend on the clock (a time limit that struck, wherever it did: see
//! `verify::clock_labelled`, which makes every such result say `time limit`) are not stored.

use crate::c::ast::{Program, SymRef};
use crate::c::exec::CEnv;
use crate::image::{Image, SymKind};
use crate::thumb::decode::{Addr, DpOp, Op, Operand, decode};
use crate::verify::{FuncReport, Options, Status};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::hash::Hasher;
use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::Mutex;

/// Bump when the stored format or the meaning of a key changes.
const FORMAT: u32 = 962;

/// A 128-bit digest: two differently seeded 64-bit hashes over the same input.
#[derive(Clone)]
pub(crate) struct Digest(
    std::collections::hash_map::DefaultHasher,
    std::collections::hash_map::DefaultHasher,
);

impl Digest {
    pub(crate) fn new() -> Digest {
        let mut d = Digest(Default::default(), Default::default());
        d.1.write(b"cverif second lane");
        d
    }

    pub(crate) fn bytes(&mut self, b: &[u8]) {
        self.0.write_u64(b.len() as u64);
        self.0.write(b);
        self.1.write_u64(b.len() as u64);
        self.1.write(b);
    }

    fn debug(&mut self, v: &dyn std::fmt::Debug) {
        let mut text = String::new();
        let _ = write!(text, "{v:?}");
        self.bytes(text.as_bytes());
    }

    pub(crate) fn hex(&self) -> String {
        format!("{:016x}{:016x}", self.0.finish(), self.1.finish())
    }

    /// The digest as bytes.
    fn sum(&self) -> [u8; 16] {
        let mut out = [0; 16];
        out[..8].copy_from_slice(&self.0.finish().to_le_bytes());
        out[8..].copy_from_slice(&self.1.finish().to_le_bytes());
        out
    }
}

impl std::fmt::Write for Digest {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.bytes(s.as_bytes());
        Ok(())
    }
}

/// What is stored for a function.
#[non_exhaustive]
pub struct Entry {
    pub report: FuncReport,
    pub cov: BTreeSet<u32>,
    pub bytes: BTreeSet<u32>,
}

pub struct Cache<'a> {
    dir: PathBuf,
    prog: &'a Program,
    image: &'a Image,
    env: &'a CEnv<'a>,
    /// Everything that is the same for all functions.
    base: Digest,
    /// Only the selected entry's own overrides affect its search.
    function_limits: std::sync::Arc<BTreeMap<String, crate::verify::FunctionLimits>>,
    /// The whole program, for functions that call through pointers.
    whole: String,
    /// Function symbols: start -> end.
    funcs: BTreeMap<u32, u32>,
    /// For each function symbol: the functions its code refers to directly, or None if it can
    /// reach anything.
    reach: BTreeMap<u32, Option<BTreeSet<u32>>>,
    /// What each function of the source refers to directly.
    refs: Vec<crate::discover::matcher::SrcSig>,
    /// What a key says about each function, object and string literal of the source: its
    /// definition and where the environment places it, as a digest (computed once here,
    /// since every key that reaches one says the same about it).
    func_line: Vec<[u8; 16]>,
    global_line: Vec<[u8; 16]>,
    string_line: Vec<[u8; 16]>,
    /// Functions and objects of the source by name (one name may have several entries).
    funcs_named: std::collections::HashMap<&'a str, Vec<u32>>,
    globals_named: std::collections::HashMap<&'a str, Vec<u32>>,
}

/// What a key says of a function or an object of the source that is an undefined weak
/// symbol the link leaves undefined in this image (`Image::weak_null`, one of the cases of
/// `Image::weak_cases`): its address is null there, which the source reads off
/// `CEnv::null_funcs` and `CEnv::null_globals`.
///
/// Said of the function or object, not of the image as a whole, so that the key of a
/// function that has nothing to do with the symbols a case leaves undefined is the key it
/// has in the other cases, and its result is verified once for all of them.  Why that is
/// exact: what a case changes is (1) the source's address of those symbols, which a proof
/// uses only of a function or object its source closure holds (the functions it may run,
/// the objects they name, and what the initial contents of those name), each of which
/// says so here, and all of them for a function that calls through a pointer (`whole`);
/// (2) the bytes at the places of the absolute relocations against them, which are bytes
/// of the image like any other, in the key wherever the proof may read them (the code of
/// the functions its code reaches, and everything that is not the code of a function);
/// (3) for an object, its place: the link has none for it, the symbol table and the
/// addresses after it differ, and every key with them (`base`).  A branch to such a
/// symbol is left as the file has it in every case.
fn null_line(null: bool) -> &'static str {
    if null { " left undefined;" } else { "" }
}

fn digest_of(v: &dyn std::fmt::Debug) -> String {
    let mut d = Digest::new();
    let _ = write!(d, "{v:?}");
    d.hex()
}

impl<'a> Cache<'a> {
    pub fn open(
        dir: &std::path::Path,
        prog: &'a Program,
        image: &'a Image,
        env: &'a CEnv<'a>,
        opts: &Options,
    ) -> std::io::Result<Cache<'a>> {
        std::fs::create_dir_all(dir)?;
        let mut base = tool(opts)?;
        // The core the code runs on and its calling convention.
        base.debug(&(image.profile, image.hard_float));
        source_as_a_whole(&mut base, prog);
        // The image as a whole: symbols and what the loader found out about it.
        let mut syms: Vec<String> = image.symbols.iter().map(|s| format!("{s:?}")).collect();
        syms.sort();
        base.debug(&syms);
        let mut ext: Vec<(u32, &String)> = image.externals.iter().map(|(a, n)| (*a, n)).collect();
        ext.sort();
        base.debug(&(
            ext,
            &image.data_ranges,
            image.short_enums,
            image.static_base,
            image.rwpi,
            image.hard_float,
            image.soft_bounds,
            &image.set_aside,
            // (Which reads of memory that may change a result counts: `Image::counts_when_read`.)
            &image.unknown,
            &image.unknown_code,
        ));
        // (Which undefined weak symbols of an object the link leaves at address zero in
        // this image is not said here, but of each function and object a key reaches:
        // `null_line`.  The image's bytes say the rest, where a relocation against such a
        // symbol was applied for the address zero.)
        // (Of an object file: what the link places on its own, which says of two of its
        // addresses whether they may become one, `CExec::by_layout`.)
        base.debug(&env.link);
        // (And the branches it binds to a weak function symbol: such a call is the call
        // of that symbol, whatever the code it reaches is called, `Image::weak_call`.)
        base.debug(&image.weak_calls());
        for s in &image.segments {
            base.debug(&(s.addr, s.data.len(), s.exec, s.writable, s.load_addr));
        }
        // What the source environment derives from the whole program.
        base.debug(&(
            &env.no_store,
            &env.rom_ranges,
            (env.hosted, env.hosted_known),
            env.aliasing,
            &env.library,
            &env.library_proved,
            &env.library_differs,
            // Who calls what, and with which constants: a function fitted to its callers is
            // verified for those only (conservative: any change here discards everything).
            &env.callers,
            &env.borrowed,
            &env.alias_of,
            {
                let mut c: Vec<_> = env.canon.iter().collect();
                c.sort();
                c
            },
            &env.ambiguous,
        ));
        // Callees whose source never returns zero (see `results::nonzero_results`).
        base.debug(&env.nonzero_result);
        // The values callees' sources may return (see `results::result_ranges`).
        base.debug(&env.result_range);
        // Linker stubs: a call to one is a call to its target.
        base.debug(&{
            let mut v: Vec<_> = env.veneers.iter().collect();
            v.sort();
            v
        });
        // Names that stand for several addresses: which code a call may reach.
        base.debug(&env.shared_callbacks);
        base.debug(&(
            {
                let mut c: Vec<_> = env.copies.iter().collect();
                c.sort();
                c
            },
            {
                let mut c: Vec<_> = env.one_name.iter().collect();
                c.sort();
                c
            },
        ));
        base.debug(&(&env.replaceable, &image.meta.weak_funcs));
        // What the environment derives from every function of the program, whichever a
        // proof's closure holds: what the stores to a static written by name only leave in it
        // (`ranges`, assumed at every entry: a store elsewhere that leaves more there made a
        // stale PROVED a hit), the objects whose address never escapes and the locals that
        // hold such addresses, the objects and functions a relocatable object lacks, which
        // functions write nothing, and how the code of each is shared.  (Conservative: a
        // change to any of these discards every result.)
        base.debug(&(
            &env.ranges,
            &env.borrowed_statics,
            {
                let mut v: Vec<_> = env.sealed.iter().collect();
                v.sort();
                v
            },
            {
                let mut v: Vec<_> = env.holders.iter().collect();
                v.sort();
                v
            },
            {
                let mut v: Vec<_> = env.ghosts.iter().collect();
                v.sort();
                v
            },
            {
                let mut v: Vec<_> = env.unobservable.iter().collect();
                v.sort();
                v
            },
            {
                let mut v: Vec<_> = env.ghost_funcs.iter().collect();
                v.sort();
                v
            },
        ));
        base.debug(&(
            &env.writes_nothing,
            &env.register_use,
            &env.same_code,
            &env.split_unsure,
            &env.foreign,
            {
                let mut v: Vec<_> = env.clones.iter().collect();
                v.sort();
                v
            },
            &env.several,
            &env.lib_code,
            &env.lib_unresolved,
            env.follow_code,
            env.unlinked_as_library,
            env.unlinked_builtins,
        ));
        // Where the callees' sources may store (see `writes::written_params`), and what
        // "writes nothing" was read through (`results::writes_nothing_through`).
        base.debug(&env.written_params);
        base.debug(&env.writes_through);
        // How "only borrowed" was read where the calls of a callee may be the C library's
        // (`verify::borrowed_facts`).
        base.debug(&(&env.borrowed_guessed, &env.borrowed_through, &env.borrowed_bodies));

        let mut whole = Digest::new();
        whole.debug(&(&prog.funcs, &prog.globals, &prog.strings));
        whole.debug(&(&env.func_addr, &env.global_addr, &env.targets, &env.callable));
        whole.debug(&(&env.null_funcs, &env.null_globals));
        let mut frozen: Vec<u32> = env.frozen.iter().map(|f| f.0).collect();
        frozen.sort();
        whole.debug(&frozen);

        let mut funcs: BTreeMap<u32, u32> = BTreeMap::new();
        for s in image.symbols.iter().filter(|s| s.kind == SymKind::Func && s.size > 0) {
            let e = funcs.entry(s.addr).or_insert(s.addr + s.size);
            *e = (*e).max(s.addr + s.size);
        }
        let mut c = Cache {
            dir: dir.to_path_buf(),
            prog,
            image,
            env,
            base,
            function_limits: opts.function_limits.clone(),
            whole: whole.hex(),
            funcs,
            reach: BTreeMap::new(),
            refs: (0..prog.funcs.len() as u32)
                .map(|f| crate::discover::matcher::refs(prog, f))
                .collect(),
            func_line: Vec::new(),
            global_line: Vec::new(),
            string_line: Vec::new(),
            funcs_named: Default::default(),
            globals_named: Default::default(),
        };
        let line = |text: String| {
            let mut d = Digest::new();
            d.bytes(text.as_bytes());
            d.sum()
        };
        c.func_line = (prog.funcs.iter().enumerate())
            .map(|(f, func)| {
                line(format!(
                    "F{f} {} unit {:?} defined in {:?} at {:?} callable {:?};{}",
                    digest_of(func),
                    prog.func_unit.get(f),
                    prog.func_def_unit.get(f),
                    env.func_addr[f],
                    env.callable.get(f),
                    null_line(env.null_funcs.contains(&(f as u32)))
                ))
            })
            .collect();
        let frozen = |a: u32| env.frozen.iter().any(|f| f.0 == a);
        c.global_line = (prog.globals.iter().enumerate())
            .map(|(g, global)| {
                let at = env.global_addr[g];
                let split = env.split.get(&(g as u32)).map(|parts| format!("split {parts:?};"));
                line(format!(
                    "{}G{g} {} unit {:?} at {at:?} frozen {:?};{}",
                    split.unwrap_or_default(),
                    digest_of(global),
                    prog.global_unit.get(g),
                    at.map(frozen),
                    null_line(env.null_globals.contains(&(g as u32)))
                ))
            })
            .collect();
        c.string_line = (prog.strings.iter().enumerate())
            .map(|(s, text)| line(format!("S{s} {text:?} at {:?};", env.str_addr[s])))
            .collect();
        for (i, f) in prog.funcs.iter().enumerate() {
            c.funcs_named.entry(&*f.name).or_default().push(i as u32);
        }
        for (i, g) in prog.globals.iter().enumerate() {
            c.globals_named.entry(&*g.name).or_default().push(i as u32);
        }
        let starts: Vec<(u32, u32)> = c.funcs.iter().map(|(a, e)| (*a, *e)).collect();
        for (a, e) in starts {
            let r = c.scan(a, e);
            c.reach.insert(a, r);
        }
        Ok(c)
    }

    /// The function containing `addr`, by its start.
    fn func_of(&self, addr: u32) -> Option<u32> {
        let (a, e) = self.funcs.range(..=addr).next_back()?;
        (addr < *e).then_some(*a)
    }

    /// The functions the code at `start..end` refers to directly; None if it can reach any.
    fn scan(&self, start: u32, end: u32) -> Option<BTreeSet<u32>> {
        let mut out = BTreeSet::new();
        let exec = |a: u32| self.image.segment_at(a).is_some_and(|s| s.exec || !s.writable);
        let mut low: [Option<(u32, u16)>; 16] = [None; 16];
        let mut a = start & !1;
        while a < end {
            // (Any even address may be where an instruction starts: after a literal pool the
            // decoding of what precedes says nothing.)
            let bytes = self.image.read(a, 4).or_else(|| self.image.read(a, 2))?;
            // A word that is the address of code: a pointer to a function, a jump table.
            if a.is_multiple_of(4) && bytes.len() == 4 {
                let w = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) & !1;
                if exec(w) && self.func_of(w).is_some_and(|f| f != start) {
                    return None;
                }
            }
            for in_it in [false, true] {
                let Some(insn) = decode(bytes, a, in_it) else { continue };
                let target = match insn.op {
                    Op::Bl { target } | Op::B { target, .. } | Op::Cbz { target, .. } => Some(target & !1),
                    // Through a register or from memory: anywhere.  (`bx lr` is a return, and
                    // so is loading pc from the stack.)
                    Op::Blx { .. } => return None,
                    Op::Bx { rm } if rm != 14 => return None,
                    Op::Load { rt: 15, addr, .. } if !matches!(addr, Addr::Base { rn: 13, .. }) => return None,
                    Op::LoadMulti { rn, regs, .. } if regs & 0x8000 != 0 && rn != 13 => return None,
                    Op::Dp { rd: Some(15), .. } => return None,
                    // The address of code formed in two halves.
                    Op::Movt { rd, imm } => {
                        if let Some((at, lo)) = low[rd as usize]
                            && a.wrapping_sub(at) <= 8
                        {
                            let v = ((imm as u32) << 16 | lo as u32) & !1;
                            if exec(v) && self.func_of(v) != Some(start) {
                                return None;
                            }
                        }
                        None
                    }
                    Op::Dp {
                        op: DpOp::Mov,
                        rd: Some(rd),
                        src: Operand::Imm { value, .. },
                        ..
                    } => {
                        low[rd as usize & 15] = Some((a, value as u16));
                        None
                    }
                    _ => None,
                };
                if let Some(t) = target
                    && !(t >= start && t < end)
                {
                    match self.func_of(t) {
                        Some(f) => {
                            out.insert(f);
                        }
                        // Code that belongs to no function symbol.
                        None if exec(t) => return None,
                        None => {}
                    }
                }
            }
            a += 2;
        }
        Some(out)
    }

    /// The function symbols whose code a proof about the function at `entry` may execute or
    /// read; None for all of them.
    fn code_closure(&self, entry: u32) -> Option<BTreeSet<u32>> {
        let mut seen = BTreeSet::new();
        let mut work = vec![self.func_of(entry)?];
        while let Some(f) = work.pop() {
            if !seen.insert(f) {
                continue;
            }
            work.extend(self.reach.get(&f)?.as_ref()?.iter().copied());
        }
        Some(seen)
    }

    /// The key of source function `fid`, placed where the environment places it.
    pub fn key(&self, fid: u32) -> Option<String> {
        let entry = self.env.func_addr[fid as usize]?;
        let mut d = self.base.clone();
        let p = self.prog;
        if let Some(own) = self.function_limits.get(&*p.funcs[fid as usize].name) {
            d.debug(own);
        }
        // --- source closure ---
        // (Sets as bitmaps: the closure of a function of a large program is most of it.)
        let mut funcs = Bits::new(p.funcs.len());
        let mut globals = Bits::new(p.globals.len());
        let mut strings = Bits::new(p.strings.len());
        let mut indirect = false;
        let mut work: Vec<SymRef> = vec![SymRef::Func(fid)];
        while let Some(r) = work.pop() {
            match r {
                SymRef::Func(f) => {
                    if !funcs.insert(f) {
                        continue;
                    }
                    let refs = &self.refs[f as usize];
                    indirect |= refs.indirect;
                    work.extend(refs.callees.iter().map(|c| SymRef::Func(*c)));
                    work.extend(refs.globals.iter().map(|g| SymRef::Global(*g)));
                    for &s in &refs.strings {
                        strings.insert(s);
                    }
                    // Other definitions of the same name (a declaration in one unit, the
                    // body in another).
                    for i in &self.funcs_named[&*p.funcs[f as usize].name] {
                        if !funcs.contains(*i) {
                            work.push(SymRef::Func(*i));
                        }
                    }
                }
                SymRef::Global(g) => {
                    if !globals.insert(g) {
                        continue;
                    }
                    for (_, t, _) in p.globals[g as usize].init.iter().flat_map(|i| &i.relocs) {
                        match t {
                            SymRef::Str(s) => {
                                strings.insert(*s);
                            }
                            // (A function whose address is stored can be called through it.)
                            other => work.push(other.clone()),
                        }
                    }
                    for i in &self.globals_named[&*p.globals[g as usize].name] {
                        if !globals.contains(*i) {
                            work.push(SymRef::Global(*i));
                        }
                    }
                }
                SymRef::Str(s) => {
                    strings.insert(s);
                }
                // (The function's code is not read through it: it is not modelled.)
                SymRef::Label(..) => {}
            }
        }
        let _ = write!(d, "function {fid} at {entry:#x};");
        // Each member of the closure, in order, by the digest of what the key says about it
        // (see `func_line`): its number, definition and placement.
        for (kind, set, lines) in [
            ("functions", &funcs, &self.func_line),
            ("objects", &globals, &self.global_line),
            ("strings", &strings, &self.string_line),
        ] {
            let _ = write!(d, "{kind} {};", set.len());
            for i in set.iter() {
                d.bytes(&lines[i as usize]);
            }
        }
        if indirect {
            let _ = write!(d, "whole program {};", self.whole);
        }
        // --- image ---
        let keep = self.code_closure(entry);
        for seg in &self.image.segments {
            match &keep {
                None => d.bytes(&seg.data),
                Some(keep) => {
                    // Everything but the code of the functions that cannot be reached.
                    let mut data = seg.data.clone();
                    for (a, e) in self.funcs.iter().filter(|(a, _)| !keep.contains(a)) {
                        let lo = a.saturating_sub(seg.addr) as usize;
                        let hi = (e.saturating_sub(seg.addr) as usize).min(data.len());
                        if *a >= seg.addr && lo < hi {
                            data[lo..hi].fill(0);
                        }
                    }
                    d.bytes(&data);
                }
            }
        }
        Some(d.hex())
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.result"))
    }

    /// How long each function took, by name, in the last run that recorded it
    /// (`record_costs`): an estimate for scheduling, never part of a result.
    pub(crate) fn costs(&self) -> std::collections::HashMap<String, u64> {
        let text = std::fs::read_to_string(self.dir.join("costs")).unwrap_or_default();
        let mut lines = text.lines();
        if lines.next() != Some("cverif-costs 1") {
            return Default::default();
        }
        lines
            .filter_map(|l| {
                let (name, ms) = l.rsplit_once('\t')?;
                Some((unesc(name), ms.parse().ok()?))
            })
            .collect()
    }

    /// Record how long the functions took (in milliseconds; a result reused from the cache
    /// carries the time it took when it was made), keeping what is recorded of the others.
    pub(crate) fn record_costs<'n>(&self, took: impl Iterator<Item = (&'n str, u64)>) {
        let mut costs = self.costs();
        for (name, ms) in took {
            costs.insert(name.to_string(), ms);
        }
        let mut costs: Vec<_> = costs.into_iter().collect();
        costs.sort();
        let mut o = String::from("cverif-costs 1\n");
        for (name, ms) in costs {
            let _ = writeln!(o, "{}\t{ms}", esc(&name));
        }
        let tmp = self.dir.join(format!("costs.{}.tmp", std::process::id()));
        if std::fs::write(&tmp, o).is_ok() {
            let _ = std::fs::rename(&tmp, self.dir.join("costs"));
        }
    }

    pub fn get(&self, key: &str) -> Option<Entry> {
        let text = std::fs::read_to_string(self.path(key)).ok()?;
        parse(&text)
    }

    /// Store a result, unless it depends on the clock or carries an explanation that is not
    /// stored (a hit has to give the same report).
    pub fn put(&self, key: &str, e: &Entry) {
        if crate::timing::of_the_run(e.report.status.detail()) {
            return;
        }
        let text = render(e);
        // (Written under another name first: another run may be reading.)
        let tmp = self.dir.join(format!("{key}.{}.tmp", std::process::id()));
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, self.path(key));
        }
    }
}

/// Feed the executable as one length-prefixed field, as in Digest::bytes.
/// Fill each block even on short reads so the hash is independent of I/O.
fn executable_digest(mut file: impl Read, len: u64) -> io::Result<Digest> {
    if len == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "empty executable"));
    }
    let mut base = Digest::new();
    base.bytes(format!("cverif {} format {FORMAT}", env!("CARGO_PKG_VERSION")).as_bytes());
    base.0.write_u64(len);
    base.1.write_u64(len);
    let mut block = vec![0; 64 * 1024];
    let mut left = len;
    while left != 0 {
        let n = left.min(block.len() as u64) as usize;
        file.read_exact(&mut block[..n])?;
        base.0.write(&block[..n]);
        base.1.write(&block[..n]);
        left -= n as u64;
    }
    block.clear();
    if file.take(1).read_to_end(&mut block)? != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "executable grew while hashing",
        ));
    }
    Ok(base)
}

/// Share the executable prefix across all cache opens in this process.
/// Serialize the first read and let a later open retry after an I/O error.
fn executable() -> io::Result<Digest> {
    static PREFIX: Mutex<Option<Digest>> = Mutex::new(None);
    let mut prefix = PREFIX.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(d) = prefix.as_ref() {
        return Ok(d.clone());
    }
    // Cargo may have replaced the executable since launch. On Linux
    // opening this link still reads the running file after unlink.
    #[cfg(target_os = "linux")]
    let file = std::fs::File::open("/proc/self/exe")?;
    #[cfg(not(target_os = "linux"))]
    let file = std::fs::File::open(std::env::current_exe()?)?;
    let len = file.metadata()?.len();
    let d = executable_digest(file, len)?;
    *prefix = Some(d.clone());
    Ok(d)
}

/// Include options and solver environment afresh for each cache open.
fn tool(opts: &Options) -> io::Result<Digest> {
    let mut base = executable()?;
    base.debug(&(
        &opts.limits,
        opts.time_limit,
        &opts.mmio,
        (opts.work_limit, opts.library_work_limit),
        opts.max_terms,
        opts.check_solver,
        opts.modular,
        opts.merge,
        opts.merge_only,
        opts.joins,
        opts.aliasing,
        (
            opts.rust_panic_abort,
            opts.rust_panic_immediate_abort,
            opts.privileged_msp,
        ),
    ));
    // (The caller frames declared: a result rests on the one of its function.)
    base.debug(&opts.caller_frames);
    // (The environment variables that change how the solver searches, and so possibly what
    // it settles within a work limit: a result is reused only under the same.)
    base.debug(
        &[
            "CVERIF_CHECK_VACUOUS",
            "CVERIF_NO_FOCUS",
            "CVERIF_NO_RANGES",
            "CVERIF_NO_CANDIDATES",
            "CVERIF_CHECK_SAT",
            "CVERIF_NO_ALIAS_SPLIT",
            "CVERIF_DEBUG_JOIN_ONLY",
        ]
        .map(std::env::var_os),
    );
    Ok(base)
}

/// What every key says about the source as a whole.
fn source_as_a_whole(d: &mut Digest, prog: &Program) {
    // Its types, and what is declared about functions by name.
    d.debug(&(&prog.types, &prog.records, prog.int_enums, prog.may_alias));
    d.debug(&prog.may_alias_key());
    d.debug(&prog.typeless_records);
    // Whether each unit's floating-point expressions may be contracted.
    d.debug(&(&prog.unit_fp_contract, &prog.unit_fp_contract_guessed));
    // Whether each unit's signed overflow wraps, which units' code is held to no type-based
    // aliasing rule (and whether Rust code said so) or may have been built without one, and
    // the stack protector each unit's options ask for.
    d.debug(&(
        &prog.unit_wrapv,
        (prog.strict_aliasing_off, &prog.unit_untyped),
        &prog.unit_aliasing_guessed,
        &prog.unit_ssp,
        &prog.unit_output_off,
    ));
    // The units GCC is known to have built: its rule for an `optimize` pragma or attribute
    // that names the stack protector is then each function's (`verify::protector`).
    d.debug(
        &prog
            .unit_gcc_facts
            .iter()
            .map(|f| f.gcc.map(|g| g.0))
            .collect::<Vec<_>>(),
    );
    // The compiler each unit is read as built by, and whether its results name it as an
    // assumption. Also the options that can explain a rounded reciprocal (#232).
    d.debug(
        &prog
            .unit_gcc_facts
            .iter()
            .map(|f| (f.compiler, f.compiler_by, f.compiler_assumed, f.reciprocal_math))
            .collect::<Vec<_>>(),
    );
    // Explicit wrapping operations and plain Rust arithmetic can have the
    // same IR but require different build assumptions in the report.
    d.debug(&prog.rust);
    // Which crate's symbols the functions of a crate that shares its name are looked for
    // among: the names alone do not say.
    d.debug(&prog.rust_instances);
    if !prog.rust_legacy_ambiguous.is_empty() {
        d.debug(&prog.rust_legacy_ambiguous);
    }
    d.debug(&prog.rust_legacy_methods);
    d.debug(&prog.rust_legacy_instances);
    if !prog.rust_instantiators.is_empty() {
        d.debug(&prog.rust_instantiators);
    }
    if !prog.rust_expansions.is_empty() {
        d.debug(&prog.rust_expansions);
    }
    d.debug(&prog.rust_input_borrows);
    if !prog.rust_layouts.is_empty() {
        d.debug(&prog.rust_layouts);
    }
    d.debug(&prog.rust_enums);
    if !prog.rust_data_enums.is_empty() {
        d.debug(&prog.rust_data_enums);
    }
    d.debug(&prog.rust_transparent);
    d.debug(&prog.rust_statics);
    d.debug(&prog.rust_opaque_storage);
    d.debug(&prog.rust_unverified_statics);
    if !prog.rust_non_null.is_empty() {
        d.debug(&prog.rust_non_null);
    }
    d.debug(&prog.rust_options);
    d.debug(&prog.rust_polls);
    d.debug(&prog.rust_results);
    // In which units GCC's strict aliasing is known to hold.
    d.debug(&prog.unit_gcc_aliasing);
    // Which of them a GCC built that reads a structure with an array of char as typeless.
    d.debug(
        &(0..prog.unit_gcc_aliasing.len())
            .map(|u| prog.unit_typeless(u))
            .collect::<Vec<_>>(),
    );
    // Where each coverage point is: a result carries the points it reached by number.
    d.debug(&(prog.ncov, &prog.cov_info, &prog.files, &prog.fortify_flags));
    // (Which functions are declared `noreturn`, by function: `Program::is_noreturn`.)
    let mut names: Vec<String> = prog.noreturn_fns.iter().map(|x| format!("noreturn {x}")).collect();
    names.extend(prog.returns_twice.iter().map(|x| format!("returns_twice {x}")));
    names.extend(
        prog.no_stack_protector
            .iter()
            .map(|x| format!("no_stack_protector {x}")),
    );
    names.extend(prog.optimize_ssp.iter().map(|x| format!("optimize_ssp {x:?}")));
    names.extend(prog.optimize_untyped.iter().map(|x| format!("optimize_untyped {x:?}")));
    names.extend(prog.restrict_params.iter().map(|x| format!("restrict {x:?}")));
    // Which symbols may be weak: the address of any other is not null (`Program::may_be_weak`).
    names.extend(prog.weak_syms.iter().map(|x| format!("weak {x}")));
    names.sort();
    d.debug(&names);
    d.debug(&(prog.weak_read, prog.weak_any));
}

/// The outcomes of the library contracts (`verify::library_contracts`: whether the
/// program's own `memcpy`, `memmove`, `memset` or `strlen` is the library's), kept in the
/// cache's directory.
///
/// A contract compares the source function with a fixed reference routine (part of the
/// tool), in an environment made from the source alone: its outcome depends on nothing of
/// the image but whether it says that the program is hosted (`verify::library_contract_as`:
/// the arguments the function is compared for).  The key covers that, the tool and the options (as every key does, see `tool`), the
/// whole source (every function, object and string literal with its unit, and what every
/// key says about the source as a whole), and the function and the aliasing rules it is
/// checked under.  Outcomes that depend on the clock are not stored.
pub(crate) struct Contracts {
    dir: PathBuf,
    base: Digest,
}

impl Contracts {
    pub(crate) fn open_for(
        dir: &std::path::Path,
        prog: &Program,
        hosted: bool,
        opts: &Options,
    ) -> std::io::Result<Contracts> {
        std::fs::create_dir_all(dir)?;
        let mut base = tool(opts)?;
        base.bytes(b"library contract");
        base.debug(&("known to be hosted", hosted));
        source_as_a_whole(&mut base, prog);
        base.debug(&(&prog.funcs, &prog.globals, &prog.strings));
        base.debug(&(&prog.func_unit, &prog.func_def_unit, &prog.global_unit));
        Ok(Contracts {
            dir: dir.to_path_buf(),
            base,
        })
    }

    /// Where the outcome of function `fid` checked under `aliasing` is kept: against the
    /// reference routines of its own name, or (`under`) of another name the image gives
    /// its code (`verify::library_under`: which definitions have that name is the image's
    /// to say, and is asked again every time; what a definition is against the routines of
    /// a name is a fact of the source alone, as under its own).
    fn path(&self, fid: u32, under: Option<&str>, aliasing: crate::c::exec::Aliasing) -> PathBuf {
        let mut d = self.base.clone();
        d.debug(&(fid, aliasing));
        if let Some(name) = under {
            d.debug(&("under the name", name));
        }
        self.dir.join(format!("{}.contract", d.hex()))
    }

    /// The outcome stored for function `fid` checked under `aliasing`: whether it is
    /// proved, and how it differs.
    pub(crate) fn get(&self, fid: u32, aliasing: crate::c::exec::Aliasing) -> Option<(bool, Vec<String>)> {
        self.get_under(fid, None, aliasing)
    }

    /// `get`, for the function checked against the routines of the name `under`.
    pub(crate) fn get_under(
        &self,
        fid: u32,
        under: Option<&str>,
        aliasing: crate::c::exec::Aliasing,
    ) -> Option<(bool, Vec<String>)> {
        let text = std::fs::read_to_string(self.path(fid, under, aliasing)).ok()?;
        let mut lines = text.lines();
        if lines.next()? != format!("cverif-contract {FORMAT}") {
            return None;
        }
        let proved = match lines.next()? {
            "proved\t1" => true,
            "proved\t0" => false,
            _ => return None,
        };
        let mut differs = Vec::new();
        for l in lines {
            match l.split_once('\t') {
                Some(("differs", why)) => differs.push(unesc(why)),
                None if l == "end" => return Some((proved, differs)),
                _ => return None,
            }
        }
        // (A file cut short is no outcome.)
        None
    }

    pub(crate) fn put(&self, fid: u32, aliasing: crate::c::exec::Aliasing, outcome: &(bool, Vec<String>)) {
        self.put_under(fid, None, aliasing, outcome)
    }

    /// `put`, for the function checked against the routines of the name `under`.
    pub(crate) fn put_under(
        &self,
        fid: u32,
        under: Option<&str>,
        aliasing: crate::c::exec::Aliasing,
        outcome: &(bool, Vec<String>),
    ) {
        let mut o = format!("cverif-contract {FORMAT}\nproved\t{}\n", outcome.0 as u8);
        for why in &outcome.1 {
            let _ = writeln!(o, "differs\t{}", esc(why));
        }
        o.push_str("end\n");
        let path = self.path(fid, under, aliasing);
        // (Written under another name first: another run may be reading.)
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        if std::fs::write(&tmp, o).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

/// Whether routines of an image are proved to meet library contracts (`verify::qualify`),
/// kept across runs: the proof is of the code at an address of the image against a
/// contract, and depends on nothing of the source.  The key covers the tool and the options
/// (see `tool`), the image as a whole (every byte of every segment, the symbols, what the
/// loader found out about it and the core it is for: the code a routine calls, the literals
/// it loads and the instructions the core has are all in it), the routine's address and the
/// contracts, and the work allowed. Outcomes that the clock cut short are never kept.
pub(crate) struct Qualified {
    dir: PathBuf,
    base: Digest,
}

impl Qualified {
    pub(crate) fn open(dir: &std::path::Path, image: &Image, opts: &Options) -> std::io::Result<Qualified> {
        std::fs::create_dir_all(dir)?;
        let mut base = tool(opts)?;
        base.bytes(b"qualified routines");
        base.debug(&(
            image.profile,
            image.hard_float,
            image.relocatable,
            &image.meta.weak_funcs,
        ));
        let mut syms: Vec<String> = image.symbols.iter().map(|s| format!("{s:?}")).collect();
        syms.sort();
        base.debug(&syms);
        let mut ext: Vec<(u32, &String)> = image.externals.iter().map(|(a, n)| (*a, n)).collect();
        ext.sort();
        base.debug(&(
            ext,
            &image.data_ranges,
            image.short_enums,
            image.static_base,
            image.rwpi,
            image.soft_bounds,
            &image.set_aside,
        ));
        for s in &image.segments {
            base.debug(&(s.addr, s.exec, s.writable, s.load_addr));
            base.bytes(&s.data);
        }
        Ok(Qualified {
            dir: dir.to_path_buf(),
            base,
        })
    }

    fn path(&self, addr: u32, contracts: &dyn std::fmt::Debug, work: u64) -> PathBuf {
        let mut d = self.base.clone();
        d.debug(&(addr, contracts, work));
        self.dir.join(format!("{}.qualified", d.hex()))
    }

    /// The outcome stored for the routine at `addr` against `contracts` within `work`: proved,
    /// or why not.
    pub(crate) fn get(&self, addr: u32, contracts: &dyn std::fmt::Debug, work: u64) -> Option<Result<(), String>> {
        let text = std::fs::read_to_string(self.path(addr, contracts, work)).ok()?;
        let mut lines = text.lines();
        if lines.next()? != format!("cverif-qualified {FORMAT}") {
            return None;
        }
        let r = match lines.next()?.split_once('\t') {
            Some(("proved", "")) => Ok(()),
            Some(("not", why)) => Err(unesc(why)),
            _ => return None,
        };
        // (A file cut short is no outcome.)
        (lines.next()? == "end").then_some(r)
    }

    pub(crate) fn put(&self, addr: u32, contracts: &dyn std::fmt::Debug, work: u64, r: &Result<(), String>) {
        let line = match r {
            Ok(()) => "proved\t".to_string(),
            Err(why) => format!("not\t{}", esc(why)),
        };
        let o = format!("cverif-qualified {FORMAT}\n{line}\nend\n");
        let path = self.path(addr, contracts, work);
        // The plain and timing jobs can reach the same contract on two
        // workers. Give each writer its own file until it is complete.
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = path.with_extension(format!("{}.{id}.tmp", std::process::id()));
        if std::fs::write(&tmp, o).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

/// A set of small numbers.
struct Bits {
    words: Vec<u64>,
    len: usize,
}

impl Bits {
    fn new(n: usize) -> Bits {
        Bits {
            words: vec![0; n.div_ceil(64)],
            len: 0,
        }
    }

    fn contains(&self, i: u32) -> bool {
        self.words[i as usize / 64] >> (i % 64) & 1 != 0
    }

    /// Whether `i` was not in the set yet.
    fn insert(&mut self, i: u32) -> bool {
        let w = &mut self.words[i as usize / 64];
        let new = *w >> (i % 64) & 1 == 0;
        *w |= 1 << (i % 64);
        self.len += new as usize;
        new
    }

    fn len(&self) -> usize {
        self.len
    }

    fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        (self.words.iter().enumerate()).flat_map(|(k, &w)| {
            (0..64)
                .filter(move |b| w >> b & 1 != 0)
                .map(move |b| (k * 64 + b) as u32)
        })
    }
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', "\\t")
}

fn unesc(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(x) => out.push(x),
            None => {}
        }
    }
    out
}

fn render(e: &Entry) -> String {
    let r = &e.report;
    let mut o = String::new();
    let _ = writeln!(o, "cverif-cache {FORMAT}");
    let _ = writeln!(o, "name\t{}", esc(&r.name));
    let _ = writeln!(o, "addr\t{}", r.addr);
    let _ = writeln!(o, "size\t{}", r.size);
    let _ = writeln!(o, "status\t{}\t{}", r.status.label(), esc(r.status.detail()));
    let _ = writeln!(o, "paths\t{}", r.paths);
    let _ = writeln!(o, "undefined\t{}", r.undefined_paths);
    let _ = writeln!(o, "effort\t{}\t{}\t{}\t{}", r.millis, r.sat_calls, r.conflicts, r.work);
    for m in &r.modulo {
        let _ = writeln!(o, "modulo\t{}", esc(&m.0));
    }
    for a in &r.assumes {
        let _ = writeln!(o, "assumes\t{}", esc(a));
    }
    if let Some(a) = &r.modular_attempt {
        let _ = writeln!(
            o,
            "modular\t{}\t{}\t{}\t{}\t{}",
            esc(&a.followed),
            a.paths,
            a.undefined_paths,
            a.source_points,
            a.binary_bytes
        );
        for (name, _) in &a.modulo {
            let _ = writeln!(o, "modular_modulo\t{}", esc(name));
        }
        for assumption in &a.assumes {
            let _ = writeln!(o, "modular_assumes\t{}", esc(assumption));
        }
        if let Some(given) = &a.given {
            let _ = writeln!(o, "modular_given\t{}", esc(given));
        }
    }
    // (What the result asks of the alignment of library calls, see `verify::unproved_library`.)
    if r.given_align != 1 {
        let _ = writeln!(o, "given_align\t{}", r.given_align);
    }
    for (name, a) in &r.call_align {
        let _ = writeln!(o, "call_align\t{}\t{a}", esc(name));
    }
    if r.given_no_snan {
        let _ = writeln!(o, "given_no_snan");
    }
    if r.widen_non_snan {
        let _ = writeln!(o, "widen_non_snan");
    }
    if let Some(g) = &r.given {
        let _ = writeln!(o, "given\t{}", esc(g));
    }
    // (Where the assumption about the program's library functions goes, once the library
    // contracts are settled: see `verify::settle_library`.)
    if let Some((at, used)) = &r.library_pending {
        let used: Vec<String> = used.iter().map(|f| f.to_string()).collect();
        let _ = writeln!(o, "library\t{at}\t{}", used.join(" "));
    }
    for h in &r.hazards {
        let _ = writeln!(o, "hazard\t{}\t{}\t{}", h.pc, h.size, h.write as u8);
    }
    let list = |s: &BTreeSet<u32>| s.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" ");
    let _ = writeln!(o, "cov\t{}", list(&e.cov));
    let _ = writeln!(o, "bytes\t{}", list(&e.bytes));
    let _ = writeln!(o, "end");
    o
}

fn parse(text: &str) -> Option<Entry> {
    let mut lines = text.lines();
    if lines.next()? != format!("cverif-cache {FORMAT}") {
        return None;
    }
    let mut r = FuncReport {
        name: String::new(),
        addr: 0,
        size: 0,
        status: Status::Proved,
        paths: 0,
        undefined_paths: 0,
        millis: 0,
        sat_calls: 0,
        conflicts: 0,
        work: 0,
        detail: None,
        modulo: Vec::new(),
        unconditional: false,
        cached: true,
        assumes: Vec::new(),
        given: None,
        hazards: Vec::new(),
        assembly: false,
        library: None,
        library_pending: None,
        given_align: 1,
        call_align: Vec::new(),
        given_no_snan: false,
        widen_non_snan: false,
        source_calls: None,
        modular_attempt: None,
        // The current run attaches the configured budgets after lookup.
        limits: None,
        note: None,
        no_snan: false,
        constant_time: None,
        cert: Default::default(),
    };
    let (mut cov, mut bytes) = (BTreeSet::new(), BTreeSet::new());
    let mut complete = false;
    let set = |v: &str| {
        v.split_whitespace()
            .map(|x| x.parse::<u32>().ok())
            .collect::<Option<BTreeSet<u32>>>()
    };
    for l in lines {
        let mut f = l.split('\t');
        match f.next()? {
            "name" => r.name = unesc(f.next()?),
            "addr" => r.addr = f.next()?.parse().ok()?,
            "size" => r.size = f.next()?.parse().ok()?,
            "status" => {
                let label = f.next()?;
                let detail = unesc(f.next().unwrap_or(""));
                r.status = match label {
                    "PROVED" => Status::Proved,
                    "BOUNDED" => Status::Bounded(detail),
                    "MISMATCH" => Status::Mismatch(detail),
                    "INCONCLUSIVE" => Status::Inconclusive(detail),
                    "UNSUPPORTED" => Status::Unsupported(detail),
                    _ => return None,
                };
            }
            "assumes" => r.assumes.push(unesc(f.next()?)),
            "given" => r.given = Some(unesc(f.next()?)),
            "library" => {
                let at = f.next()?.parse().ok()?;
                let used = (f.next()?.split_whitespace())
                    .map(|x| x.parse::<u32>().ok())
                    .collect::<Option<Vec<u32>>>()?;
                r.library_pending = Some((at, used));
            }
            "paths" => r.paths = f.next()?.parse().ok()?,
            "undefined" => r.undefined_paths = f.next()?.parse().ok()?,
            "hazard" => r.hazards.push(crate::sym::Hazard {
                pc: f.next()?.parse().ok()?,
                size: f.next()?.parse().ok()?,
                write: f.next()? == "1",
            }),
            "effort" => {
                r.millis = f.next()?.parse().ok()?;
                r.sat_calls = f.next()?.parse().ok()?;
                r.conflicts = f.next()?.parse().ok()?;
                r.work = f.next()?.parse().ok()?;
            }
            "modulo" => r.modulo.push((unesc(f.next()?), String::new())),
            "modular" => {
                r.modular_attempt = Some(Box::new(crate::verify::ModularAttempt {
                    followed: unesc(f.next()?),
                    paths: f.next()?.parse().ok()?,
                    undefined_paths: f.next()?.parse().ok()?,
                    source_points: f.next()?.parse().ok()?,
                    binary_bytes: f.next()?.parse().ok()?,
                    modulo: Vec::new(),
                    assumes: Vec::new(),
                    given: None,
                }))
            }
            "modular_modulo" => r
                .modular_attempt
                .as_mut()?
                .modulo
                .push((unesc(f.next()?), String::new())),
            "modular_assumes" => r.modular_attempt.as_mut()?.assumes.push(unesc(f.next()?)),
            "modular_given" => r.modular_attempt.as_mut()?.given = Some(unesc(f.next()?)),
            "given_align" => r.given_align = f.next()?.parse().ok()?,
            "given_no_snan" => r.given_no_snan = true,
            "widen_non_snan" => r.widen_non_snan = true,
            "call_align" => {
                let name = unesc(f.next()?);
                r.call_align.push((name, f.next()?.parse().ok()?));
            }
            "cov" => cov = set(f.next().unwrap_or(""))?,
            "bytes" => bytes = set(f.next().unwrap_or(""))?,
            "end" => complete = true,
            _ => return None,
        }
    }
    // (A file cut short is no result.)
    complete.then_some(Entry { report: r, cov, bytes })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct ShortReads<'a>(&'a [u8]);

    impl Read for ShortReads<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = 13.min(buf.len());
            self.0.read(&mut buf[..n])
        }
    }

    #[test]
    fn executable_is_one_field_even_across_short_reads() {
        let data: Vec<_> = (0..=u8::MAX).cycle().take(131_073).collect();
        for n in [1, 65_535, 65_536, 65_537, data.len()] {
            let bytes = &data[..n];
            let mut expected = Digest::new();
            expected.bytes(format!("cverif {} format {FORMAT}", env!("CARGO_PKG_VERSION")).as_bytes());
            expected.bytes(bytes);
            let mut actual = executable_digest(ShortReads(bytes), n as u64).unwrap();
            expected.bytes(b"options");
            actual.bytes(b"options");
            assert_eq!(actual.sum(), expected.sum());
        }
        assert!(executable_digest(&[][..], 0).is_err());
        assert!(executable_digest(&data[..], data.len() as u64 - 1).is_err());
        assert!(executable_digest(&data[..], data.len() as u64 + 1).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cache_key_survives_executable_replacement() {
        use std::io::Write;
        use std::process::{Command, Stdio};

        const KEY: &str = "CVERIF_TEST_EXECUTABLE_KEY";
        if let Ok(key) = std::env::var(KEY) {
            // Wait for the parent to unlink our executable before opening the cache.
            io::stdin().read_exact(&mut [0]).unwrap();
            assert_eq!(tool(&Options::default()).unwrap().hex(), key);
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let link = exe.with_file_name(format!("cache-test-{}", std::process::id()));
        std::fs::hard_link(&exe, &link).unwrap();
        let mut child = Command::new(&link)
            .args(["--exact", "cache::tests::cache_key_survives_executable_replacement"])
            .env(KEY, tool(&Options::default()).unwrap().hex())
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        std::fs::remove_file(&link).unwrap();
        child.stdin.take().unwrap().write_all(&[1]).unwrap();
        assert!(child.wait().unwrap().success());
    }
}
