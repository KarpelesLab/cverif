//! Symbolic executor for the typed C program: evaluates one path of a function
//! into terms over the shared symbolic inputs, recording external calls, world
//! memory writes, coverage and the conditions under which behaviour is defined.

use super::ast::*;
use crate::image::{Image, SymKind};
use crate::sym::{Ctx, Escaped, Event, Mem, R, Stop, UNINIT_EPOCH};
use crate::term::{T, mask};
use std::collections::{HashMap, HashSet};

/// Placement of the program's objects in the binary's address space.
pub struct CEnv<'a> {
    pub prog: &'a Program,
    pub global_addr: Vec<Option<u32>>,
    pub func_addr: Vec<Option<u32>>,
    pub str_addr: Vec<Option<u32>>,
    /// Read-only data as the *source* defines it: (address, bytes).
    pub rom: Vec<(u32, Vec<u8>)>,
    pub addr_to_func: HashMap<u32, u32>,
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|w| w == needle)
}

impl<'a> CEnv<'a> {
    pub fn new(prog: &'a Program, image: &Image) -> CEnv<'a> {
        let str_addr: Vec<Option<u32>> = prog
            .strings
            .iter()
            .map(|s| {
                image
                    .segments
                    .iter()
                    .filter(|seg| !seg.writable)
                    .find_map(|seg| find_bytes(&seg.data, s).map(|o| seg.addr + o as u32))
            })
            .collect();
        let mut func_addr = Vec::new();
        let mut addr_to_func = HashMap::new();
        for (i, f) in prog.funcs.iter().enumerate() {
            let a = if f.body.is_some() {
                image.func(&f.name).map(|s| s.addr)
            } else {
                None
            };
            if let Some(a) = a {
                addr_to_func.insert(a, i as u32);
            }
            func_addr.push(a);
        }
        let global_addr: Vec<Option<u32>> = prog
            .globals
            .iter()
            .map(|g| {
                if g.is_local_static {
                    // GCC names function-local statics `name.N`.
                    let prefix = format!("{}.", g.name);
                    let mut it = image.symbols.iter().filter(|s| {
                        s.kind != SymKind::Func
                            && s.name
                                .strip_prefix(&prefix)
                                .is_some_and(|r| !r.is_empty() && r.bytes().all(|c| c.is_ascii_digit()))
                    });
                    match (it.next(), it.next()) {
                        (Some(s), None) => Some(s.addr),
                        _ => None,
                    }
                } else {
                    image.object(&g.name).map(|s| s.addr)
                }
            })
            .collect();
        let mut env = CEnv {
            prog,
            global_addr,
            func_addr,
            str_addr,
            rom: Vec::new(),
            addr_to_func,
        };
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
        env
    }

    /// Initial bytes of a defined global with relocations resolved; None if a referenced address is unknown.
    pub fn init_bytes(&self, g: u32) -> Option<Vec<u8>> {
        let gl = &self.prog.globals[g as usize];
        let size = self.prog.size_of(gl.ty)? as usize;
        let Some(init) = &gl.init else {
            return Some(vec![0; size]);
        };
        let mut bytes = init.bytes.clone();
        bytes.resize(size, 0);
        for (off, sym, add) in &init.relocs {
            let base = match sym {
                SymRef::Global(i) => self.global_addr[*i as usize]?,
                SymRef::Func(i) => self.func_addr[*i as usize]? | 1,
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
}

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
    /// Private objects holding string literals that were not located in the image: base -> string index.
    pub str_bases: HashMap<T, u32>,
    /// Live local objects: base -> (size, name).
    objs: HashMap<T, (u32, String)>,
    /// Live local objects whose address has been passed to an external function.
    escaped: Vec<T>,
}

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
            str_bases: HashMap::new(),
            objs: HashMap::new(),
            escaped: Vec::new(),
        }
    }

    fn prog(&self) -> &'a Program {
        self.env.prog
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

    fn load(&mut self, ctx: &mut Ctx, addr: T, ty: TypeId, bounds: Bounds) -> R<T> {
        let size = self.prog().size_of(ty).unwrap_or(4);
        self.check_bounds(ctx, addr, size, bounds)?;
        let v = self.read(ctx, addr, size as u8);
        if ty == BOOL {
            let two = ctx.tm.konst(8, 2);
            let ok = ctx.tm.ult(v, two);
            ctx.assume(ok)?;
        }
        Ok(v)
    }

    fn store(&mut self, ctx: &mut Ctx, addr: T, ty: TypeId, bounds: Bounds, v: T) -> R<()> {
        let size = self.prog().size_of(ty).unwrap_or(4);
        self.check_bounds(ctx, addr, size, bounds)?;
        ctx.mem_write(&mut self.mem, addr, size as u8, v);
        Ok(())
    }

    fn copy(&mut self, ctx: &mut Ctx, dst: T, src: T, size: u32) {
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
            None => ctx.named_sym(&format!("&{}#g{g}", self.prog().globals[g as usize].name), 32),
        }
    }

    fn func_addr(&mut self, ctx: &mut Ctx, f: u32) -> T {
        match self.env.func_addr[f as usize] {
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
                if p.globals[*g as usize].is_volatile {
                    return self.unsupported("volatile object", e);
                }
                let base = self.global_addr(ctx, *g);
                Ok((base, p.size_of(p.globals[*g as usize].ty).map(|s| (base, s))))
            }
            EK::Str(s) => {
                let base = self.str_addr(ctx, *s);
                Ok((base, Some((base, p.strings[*s as usize].len() as u32))))
            }
            EK::Func(f) => Ok((self.func_addr(ctx, *f), None)),
            EK::Deref(ptr) => self.pointer(ctx, ptr),
            EK::Member(b, off) => {
                let (a, bounds) = self.lvalue(ctx, b)?;
                Ok((ctx.tm.add_const(a, *off as u64), bounds))
            }
            _ => self.unsupported("expression is not an lvalue", e),
        }
    }

    /// Evaluate a pointer-valued expression, tracking the object it points into when that is syntactically evident.
    fn pointer(&mut self, ctx: &mut Ctx, e: &Expr) -> R<(T, Bounds)> {
        match &e.kind {
            EK::Addr(lv) => self.lvalue(ctx, lv),
            EK::PtrAdd(ptr, idx, es) => {
                let (pv, bounds) = self.pointer(ctx, ptr)?;
                let iv = self.eval(ctx, idx)?;
                let iv = ctx.tm.resize(iv, 32, true);
                let scaled = ctx.tm.scale(iv, *es as u64);
                Ok((ctx.tm.add(pv, scaled), bounds))
            }
            EK::Cast(x) if self.prog().is_ptr(x.ty) && self.prog().is_ptr(e.ty) => {
                // A cast to another pointer type keeps the object but not the element type; keep the bounds.
                self.pointer(ctx, x)
            }
            _ => Ok((self.eval(ctx, e)?, None)),
        }
    }

    // ----- expressions ------------------------------------------------------

    fn bool_to_int(&mut self, ctx: &mut Ctx, b: T) -> T {
        ctx.tm.zext(b, 32)
    }

    pub fn eval(&mut self, ctx: &mut Ctx, e: &Expr) -> R<T> {
        let p = self.prog();
        let w = p.bits(e.ty);
        match &e.kind {
            EK::Const(v) => Ok(ctx.tm.konst(w, *v)),
            EK::FConst(_) => self.unsupported("floating point", e),
            EK::Str(_) | EK::Local(_) | EK::Global(_) | EK::Func(_) | EK::Deref(_) | EK::Member(..) => {
                self.unsupported("unexpected lvalue", e)
            }
            EK::Addr(lv) => Ok(self.lvalue(ctx, lv)?.0),
            EK::Load(lv) => {
                let (addr, bounds) = self.lvalue(ctx, lv)?;
                match p.ty(e.ty) {
                    Type::Record(_) => Ok(addr),
                    Type::Float { .. } => self.unsupported("floating point", e),
                    _ => self.load(ctx, addr, e.ty, bounds),
                }
            }
            EK::Cast(x) => {
                let v = self.eval(ctx, x)?;
                if e.ty == VOID {
                    return Ok(v);
                }
                if p.is_float(e.ty) || p.is_float(x.ty) {
                    return self.unsupported("floating point", e);
                }
                if !p.is_scalar(e.ty) || !p.is_scalar(x.ty) {
                    return self.unsupported("cast of a non-scalar value", e);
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
                    return self.unsupported("floating point", e);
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
                if p.is_float(x.ty) {
                    return self.unsupported("floating point", e);
                }
                let v = self.eval(ctx, x)?;
                let nz = ctx.tm.nonzero(v);
                let z = ctx.tm.not(nz);
                Ok(self.bool_to_int(ctx, z))
            }
            EK::Bin(op, a, b) => {
                if p.is_float(a.ty) || p.is_float(b.ty) {
                    return self.unsupported("floating point", e);
                }
                let va = self.eval(ctx, a)?;
                let vb = self.eval(ctx, b)?;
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
                Ok(ctx.tm.scale(q, inv as u64))
            }
            EK::LogAnd(a, b) | EK::LogOr(a, b) => {
                let is_and = matches!(e.kind, EK::LogAnd(..));
                if p.is_float(a.ty) || p.is_float(b.ty) {
                    return self.unsupported("floating point", e);
                }
                let va = self.eval(ctx, a)?;
                let nz = ctx.tm.nonzero(va);
                if ctx.branch(nz)? != is_and {
                    return Ok(ctx.tm.konst(32, !is_and as u64));
                }
                let vb = self.eval(ctx, b)?;
                let nz = ctx.tm.nonzero(vb);
                Ok(self.bool_to_int(ctx, nz))
            }
            EK::Cond(c, a, b) => {
                if p.is_float(c.ty) {
                    return self.unsupported("floating point", e);
                }
                let vc = self.eval(ctx, c)?;
                let nz = ctx.tm.nonzero(vc);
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
                let (addr, bounds) = self.lvalue(ctx, lv)?;
                if let Type::Record(_) = p.ty(lv.ty) {
                    let size = p.size_of(lv.ty).unwrap_or(0);
                    self.copy(ctx, addr, v, size);
                    return Ok(addr);
                }
                self.store(ctx, addr, lv.ty, bounds, v)?;
                Ok(v)
            }
            EK::AssignOp(lv, newv, post) => {
                let (addr, bounds) = self.lvalue(ctx, lv)?;
                let old = self.load(ctx, addr, lv.ty, bounds)?;
                self.prev.push(old);
                let nv = self.eval(ctx, newv);
                self.prev.pop();
                let nv = nv?;
                self.store(ctx, addr, lv.ty, bounds, nv)?;
                Ok(if *post { old } else { nv })
            }
            EK::Prev => Ok(*self.prev.last().expect("EK::Prev outside AssignOp")),
            EK::Call(callee, args) => self.call(ctx, e, callee, args),
        }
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
                let target = ctx
                    .unique_value(v)
                    .and_then(|a| self.env.addr_to_func.get(&(a as u32 & !1)).copied());
                match target {
                    Some(id) => id,
                    None => return self.unsupported("call through a pointer that is not a known function", e),
                }
            }
        };
        let mut vals = Vec::with_capacity(args.len());
        for a in args {
            if !p.is_scalar(a.ty) || p.is_float(a.ty) {
                return self.unsupported("non-integer argument", a);
            }
            vals.push((self.eval(ctx, a)?, p.is_signed(a.ty)));
        }
        let f = &p.funcs[fid as usize];
        let ret_ty = f.ty.ret;
        let void = ctx.tm.konst(32, 0);
        if f.body.is_some() {
            let args: Vec<T> = vals.iter().map(|v| v.0).collect();
            let r = self.run_function(ctx, fid, &args)?;
            return Ok(r.unwrap_or(void));
        }
        // Built-ins with known semantics.
        match &*f.name {
            "__builtin_unreachable" => return Err(Stop::Undefined),
            "__builtin_trap" => {
                self.event(ctx, "<trap>", Vec::new(), None, true);
                return Err(Stop::Halt);
            }
            "__builtin_bswap16" | "__builtin_bswap32" | "__builtin_bswap64" if vals.len() == 1 => {
                let v = vals[0].0;
                let n = ctx.tm.width(v) / 8;
                let mut acc = ctx.tm.extract(v, (n - 1) * 8, 8);
                for i in (0..n - 1).rev() {
                    let b = ctx.tm.extract(v, i * 8, 8);
                    acc = ctx.tm.concat(acc, b);
                }
                return Ok(acc);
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
            "__builtin_clz" if vals.len() == 1 => {
                let v = vals[0].0;
                let nz = ctx.tm.nonzero(v);
                ctx.assume(nz)?;
                return Ok(ctx.tm.clz(v));
            }
            "__builtin_abs" | "abs" if vals.len() == 1 => {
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
        if !p.is_scalar(ret_ty) && ret_ty != VOID || p.is_float(ret_ty) {
            return self.unsupported("call returning a non-integer value", e);
        }
        let noreturn = NORETURN.contains(&&*f.name) || p.noreturn.contains(&f.name);
        let ret = if ret_ty == VOID || noreturn {
            None
        } else {
            Some((p.bits(ret_ty), p.is_signed(ret_ty)))
        };
        let r = self.event(ctx, &f.name, vals, ret, noreturn);
        if noreturn {
            return Err(Stop::Halt);
        }
        Ok(r.unwrap_or(void))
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
        let ret = ret.map(|(w, signed)| (ctx.named_sym(&format!("ret{k}:{name}"), w), signed));
        let escaped = self.escapes(ctx, &args, k, noreturn);
        self.events.push(Event {
            name: name.to_string(),
            args,
            writes: std::mem::take(&mut self.mem.world),
            epoch: self.mem.epoch,
            ret,
            noreturn,
            escaped,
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
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.escaped.len() {
            let base = self.escaped[i];
            i += 1;
            let (size, name) = self.objs[&base].clone();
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
                name,
                pre,
                post: Vec::new(),
            });
        }
        if !noreturn {
            for e in &mut out {
                let mut off = 0;
                while off < e.size {
                    let n: u8 = if e.size - off >= 4 { 4 } else { 1 };
                    let v = ctx.named_sym(&format!("esc{k}:{}+{off}", e.name), n * 8);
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
        let p = self.prog();
        let f = &p.funcs[fid as usize];
        let Some(body) = &f.body else {
            return Err(Stop::Unsupported(format!("function {} has no body", f.name)));
        };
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
            locals.push(base);
        }
        for (i, &v) in args.iter().enumerate().take(f.nparams) {
            let ty = f.locals[i].ty;
            if !p.is_scalar(ty) || p.is_float(ty) {
                return Err(Stop::Unsupported(format!(
                    "parameter {} of {} is not an integer or pointer",
                    i + 1,
                    f.name
                )));
            }
            let v = ctx.tm.resize(v, p.bits(ty), p.is_signed(ty));
            ctx.mem_write(&mut self.mem, locals[i], p.size_of(ty).unwrap_or(4) as u8, v);
        }
        self.frames.push(Frame { func: fid, locals });
        let r = self.run_body(ctx, body, f.ty.ret);
        let frame = self.frames.pop().unwrap();
        // Locals die with the activation.
        for l in frame.locals {
            self.mem.private.remove(&l);
            self.objs.remove(&l);
            self.escaped.retain(|&e| e != l);
        }
        let _ = frame.func;
        r
    }

    fn run_body(&mut self, ctx: &mut Ctx, body: &Body, ret_ty: TypeId) -> R<Option<T>> {
        let p = self.prog();
        let mut b = 0usize;
        loop {
            ctx.step()?;
            let blk = &body.blocks[b];
            for op in &blk.ops {
                self.cov.push(op.cov);
                match &op.kind {
                    OpKind::Eval(e) => {
                        self.eval(ctx, e)?;
                    }
                    OpKind::Init { var, zero, items } => {
                        let base = self.frames.last().unwrap().locals[*var as usize];
                        let lty = p.funcs[self.frames.last().unwrap().func as usize].locals[*var as usize].ty;
                        if *zero {
                            self.zero(ctx, base, p.size_of(lty).unwrap_or(0));
                        }
                        for (off, e) in items {
                            let v = self.eval(ctx, e)?;
                            let a = ctx.tm.add_const(base, *off as u64);
                            match p.ty(e.ty) {
                                Type::Record(_) => self.copy(ctx, a, v, p.size_of(e.ty).unwrap_or(0)),
                                _ => ctx.mem_write(&mut self.mem, a, p.size_of(e.ty).unwrap_or(4) as u8, v),
                            }
                        }
                    }
                }
            }
            if blk.term_cov != super::lower::NO_COV {
                self.cov.push(blk.term_cov);
            }
            match &blk.term {
                Term::Jump(t) => b = *t,
                Term::Br(c, t, f) => {
                    if p.is_float(c.ty) {
                        return self.unsupported("floating point", c);
                    }
                    let v = self.eval(ctx, c)?;
                    let nz = ctx.tm.nonzero(v);
                    b = if ctx.branch(nz)? { *t } else { *f };
                }
                Term::Switch(e, cases, default) => {
                    let v = self.eval(ctx, e)?;
                    let w = ctx.tm.width(v);
                    let mut target = *default;
                    for (val, blk) in cases {
                        let k = ctx.tm.konst(w, *val);
                        let c = ctx.tm.eq(v, k);
                        if ctx.branch(c)? {
                            target = *blk;
                            break;
                        }
                    }
                    b = target;
                }
                Term::Ret(None) => return Ok(None),
                Term::Ret(Some(e)) => {
                    if !p.is_scalar(ret_ty) || p.is_float(ret_ty) {
                        return self.unsupported("returning a non-integer value", e);
                    }
                    return Ok(Some(self.eval(ctx, e)?));
                }
                Term::Unreachable => return Err(Stop::Undefined),
            }
        }
    }
}
