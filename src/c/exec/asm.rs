//! Source-side meaning of inline assembly.
//!
//! An `asm` statement is given its meaning by the machine code it stands for: the template,
//! with each operand replaced by a register cverif chooses, is assembled and executed by the
//! Thumb executor on a machine whose operand registers hold the C values; the outputs are read
//! back from it.  Registers that are not operands start with unknown values, so a template that
//! relies on what the compiler happens to leave in a register has no definite meaning and shows
//! up as a difference.  The compiler's own register choice does not matter: the binary is
//! compared on what it computes, not on which registers it uses.
//!
//! System instructions (`Op::Sys`, `svc`, `bkpt`; the executor stops at each with
//! `Exit::Asm`) become the events the binary's system instructions are matched with: ordered
//! like accesses to volatile objects, or, when the statement clobbers `memory`, like calls to
//! external functions (world memory must agree at the instruction and is unknown after it).
//! An `svc` also hands its handler the registers the statement sets, and may change those it
//! declares as outputs or clobbers (see [`svc_name`]).
//!
//! What cannot be given a meaning this way is refused: an instruction that reads or writes sp,
//! lr or pc (except a branch inside the text or `mov Rd, pc`), a reference to a symbol,
//! an access to a peripheral register, exclusive accesses, operands wider than a register.

use super::*;
use crate::thumb::assembler::{self as tasm, Kind, Opnd, Stmt, Syntax, Target};
use crate::thumb::decode::{Addr, Insn, Op, Reg, SysOp, decode};
use crate::thumb::exec::{Callee, Exit, Machine};
use crate::thumb::vfp::VReg;

/// Registers an `svc` can pass to its handler and receive back (r0-r3, r12).
pub const SVC_REGS: [Reg; 5] = [0, 1, 2, 3, 12];

/// The event name of an `svc` with the registers it hands to its handler and those it may
/// change: `svc 3 (in r0 r1; out r0)`, or just `svc 3` when it passes and receives nothing.
pub fn svc_name(text: &str, ins: &[Reg], outs: &[Reg]) -> String {
    if ins.is_empty() && outs.is_empty() {
        return text.to_string();
    }
    let l = |v: &[Reg]| v.iter().map(|r| format!(" r{r}")).collect::<String>();
    format!("{text} (in{}; out{})", l(ins), l(outs))
}

/// The instruction an event name designates (without the register lists of an `svc`), and
/// the registers: (handed to the handler, handed back).
pub fn svc_regs(name: &str) -> (&str, Vec<Reg>, Vec<Reg>) {
    let Some(i) = name.find(" (") else {
        return (name, Vec::new(), Vec::new());
    };
    let (mut ins, mut outs) = (Vec::new(), Vec::new());
    for part in name[i + 2..].trim_end_matches(')').split(';') {
        let mut words = part.split_whitespace();
        let which = words.next().unwrap_or("");
        for r in words.filter_map(tasm::reg_of) {
            match which {
                "in" => ins.push(r),
                "out" => outs.push(r),
                _ => {}
            }
        }
    }
    (&name[..i], ins, outs)
}

/// `nop`, and the pre-UAL `nop` (`mov r8, r8`) that divided syntax assembles it to.
fn is_nop(op: &Op) -> bool {
    use crate::thumb::decode::{DpOp, Operand, Shift};
    matches!(
        op,
        Op::Nop
            | Op::Dp {
                op: DpOp::Mov,
                s: false,
                rd: Some(8),
                rn: None,
                src: Operand::Reg {
                    rm: 8,
                    shift: Shift::Lsl,
                    amount: 0
                }
            }
    )
}

/// Where the text of an `asm` statement is placed for execution.
const ASM_BASE: u32 = 0xfff0_0000;

/// How the compiler that built `image` had inline assembly assembled: GCC writes it in divided
/// syntax for Thumb-1 targets, clang always in unified syntax.
pub(super) fn asm_target(image: &Image) -> Target {
    use crate::thumb::arch::Arch;
    let thumb1 = matches!(image.profile.arch, Some(Arch::V6M | Arch::V8MBase));
    let clang = image
        .comment
        .as_deref()
        .is_some_and(|c| c.contains("clang") && !c.contains("GCC"));
    Target {
        syntax: if thumb1 && !clang {
            Syntax::Divided
        } else {
            Syntax::Unified
        },
        thumb2: !thumb1,
    }
}

/// How an operand is passed to the template.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Reg,
    Mem,
    Imm,
    /// Same register as output operand n.
    Tied(usize),
    /// A register of the floating-point unit (`t`, `w`, `x`): s0-s31 for a 32-bit value,
    /// d0-d15 for a `double`; `low`: only s0-s15 / d0-d7 (`x`).
    VReg {
        low: bool,
    },
}

fn class(c: &str) -> Result<Class, String> {
    let body: String = c.chars().filter(|ch| !"=+&%*#?!".contains(*ch)).collect();
    if !body.is_empty() && body.chars().all(|ch| ch.is_ascii_digit()) {
        return Ok(Class::Tied(body.parse().map_err(|_| format!("bad constraint `{c}`"))?));
    }
    // GCC's ARM constraints for the registers of the floating-point unit: `t` (s0-s31), `w`
    // (those, d0-d15 for a double) and `x` (s0-s15, d0-d7).  With another alternative beside
    // them the compiler chooses where the operand lives, which is not modelled.
    if !body.is_empty() && body.chars().all(|ch| "twx".contains(ch)) {
        return Ok(Class::VReg {
            low: body.chars().all(|ch| ch == 'x'),
        });
    }
    if body.contains(['w', 't', 'x', 'y']) || body.starts_with('@') {
        return Err(format!(
            "asm constraint `{c}` (floating-point or flag operand) is not modelled"
        ));
    }
    if body.contains(['r', 'l', 'h', 'g', 'X']) {
        return Ok(Class::Reg);
    }
    if body.contains(['m', 'Q', 'o', 'V']) {
        return Ok(Class::Mem);
    }
    if body.contains(['i', 'n', 'I', 'J', 'K', 'L', 'M', 'N', 'O', 'P', 's']) {
        return Ok(Class::Imm);
    }
    Err(format!("asm constraint `{c}` is not modelled"))
}

/// One operand, as the template sees it.
struct Operand {
    class: Class,
    reg: Option<Reg>,
    /// Immediate value.
    imm: i64,
    /// Only high registers (`h`) / only low registers (`l`).
    high: bool,
    low: bool,
    /// For an operand in a register of the floating-point unit: the register.
    vreg: Option<FReg>,
}

/// The register of the floating-point unit an operand is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FReg {
    /// `s<n>`: a 32-bit value.
    S(u8),
    /// `d<n>`: a `double`.
    D(u8),
    /// A placeholder where the operand's type is not looked at (`check_meaning`): `s<n>`,
    /// or `d<n>` where the template asks for a double-precision register (`%P`).
    Any(u8),
}

impl FReg {
    fn vreg(self) -> VReg {
        match self {
            FReg::S(n) | FReg::Any(n) => VReg::S(n),
            FReg::D(n) => VReg::D(n),
        }
    }

    /// The single-precision registers it occupies: a bit each.
    fn mask(self) -> u32 {
        match self {
            FReg::S(n) | FReg::Any(n) => 1 << n,
            FReg::D(n) => 3 << (2 * n),
        }
    }
}

/// The single-precision registers a clobber names (`s3`, `d8`, `q1`): a bit each.
fn fp_clobber(name: &str) -> Option<u32> {
    if let Some(r) = tasm::vreg_of(name) {
        return Some(match r {
            VReg::S(n) => 1 << n,
            VReg::D(n) => 3 << (2 * n),
        });
    }
    let n: u32 = name.strip_prefix('q')?.parse().ok()?;
    (n < 8).then(|| 15 << (4 * n))
}

/// [`check_insn`] for C inline assembly. A PC read is an event. Floating-point operations
/// on registers are ordinary instructions, including copying comparison flags from FPSCR.
///
/// `lr_clobbered`: the statement names LR among its clobbers.  The compiler then keeps
/// nothing in LR across the statement (it saves the return address before, as the binary
/// shows or does not), and nothing of the source reads what the statement leaves there: an
/// instruction that writes LR is an ordinary one (`ldmia r0, {r4, lr}`, `mov lr, r1`).  One
/// that reads LR, or that reads or writes SP or PC as well (`bl`, `ldmia r0, {r4, pc}`, a
/// transfer at SP), has no meaning for the source whatever is declared.
fn check_inline(i: &Insn, base: u32, end: u32, lr_clobbered: bool) -> Result<Kind, String> {
    use crate::thumb::vfp::VfpOp;
    if i.mov_from_pc().is_some() {
        return Ok(Kind::System);
    }
    let op = &i.op;
    let Op::Vfp(v) = op else {
        let kind = check_insn(op, base, end)?;
        let only_writes_lr =
            tasm::regs_of(op).is_some_and(|(reads, writes)| reads & 0xe000 == 0 && writes & 0xe000 == 0x4000);
        return Ok(if kind == Kind::Control && lr_clobbered && only_writes_lr {
            Kind::Ordinary
        } else {
            kind
        });
    };
    let core = |rs: &[Reg]| {
        if rs.iter().all(|&r| r < 13) {
            Ok(Kind::Ordinary)
        } else {
            Ok(Kind::Control)
        }
    };
    match *v {
        VfpOp::MovImm { .. }
        | VfpOp::Arith { .. }
        | VfpOp::Unary { .. }
        | VfpOp::Cmp { .. }
        | VfpOp::IntToF { .. }
        | VfpOp::FToInt { .. }
        | VfpOp::FToF { .. }
        | VfpOp::Fixed { .. }
        | VfpOp::Rint { .. }
        | VfpOp::Sel { .. }
        | VfpOp::Mrs { rt: 15 } => Ok(Kind::Ordinary),
        VfpOp::ToS { rt, .. } | VfpOp::FromS { rt, .. } | VfpOp::ToScalar { rt, .. } | VfpOp::FromScalar { rt, .. } => {
            core(&[rt])
        }
        VfpOp::ToS2 { rt, rt2, .. }
        | VfpOp::FromS2 { rt, rt2, .. }
        | VfpOp::ToD { rt, rt2, .. }
        | VfpOp::FromD { rt, rt2, .. } => core(&[rt, rt2]),
        _ => Err("instruction is not modelled".into()),
    }
}

/// Is an instruction of an asm text one cverif can execute for the source?  `base..end` is the
/// text: branches must stay inside it.
pub fn check_insn(op: &Op, base: u32, end: u32) -> Result<Kind, String> {
    if let Op::Sys(SysOp::Msr { sysm: 8 | 20, .. }) = op {
        // MSP and CONTROL can change the active stack even on privileged
        // MSP entry. The executor checks the precondition for PSP itself.
        return Err("switching stacks is not modelled".into());
    }
    if matches!(op, Op::Sys(_) | Op::Svc(_) | Op::Bkpt(_)) || is_nop(op) {
        return Ok(Kind::System);
    }
    if let Op::Unsupported(_) = op {
        return Err("instruction is not modelled".into());
    }
    let inside = |t: u32| t >= base && t <= end;
    match *op {
        Op::B { target, .. } | Op::Cbz { target, .. } => {
            return if inside(target) {
                Ok(Kind::Ordinary)
            } else {
                Err("branch out of the asm text".into())
            };
        }
        Op::It { .. } => return Ok(Kind::Ordinary),
        // Where a table branch goes is only known when it runs: the executor refuses a target
        // outside the text then (see `Machine::asm_range`).
        Op::TableBranch { rn, rm, .. } if rn < 13 && rm < 13 => return Ok(Kind::Ordinary),
        Op::Udf => return Ok(Kind::System),
        Op::Load {
            addr: Addr::Lit(a), rt, ..
        } if rt < 13 && a >= base => return Ok(Kind::Ordinary),
        Op::LoadDual {
            addr: Addr::Lit(a),
            rt,
            rt2,
        } if rt < 13 && rt2 < 13 && a >= base => return Ok(Kind::Ordinary),
        Op::Adr { rd, .. } if rd < 13 => return Ok(Kind::Ordinary),
        _ => {}
    }
    let Some((reads, writes)) = tasm::regs_of(op) else {
        return Err("instruction is not modelled".into());
    };
    if (reads | writes) & 0xe000 != 0 {
        return Ok(Kind::Control);
    }
    Ok(Kind::Ordinary)
}

impl<'a> CExec<'a> {
    pub(super) fn inline_asm(&mut self, ctx: &mut Ctx, a: &Asm, e: &Expr) -> R<()> {
        let p = self.prog();
        self.asm_runs += 1;
        let run = self.asm_runs;
        let file = p.files.get(e.loc.file as usize).cloned().unwrap_or_default();
        let unsupported = |why: String| -> R<()> { Err(Stop::Unsupported(format!("{why} ({file}:{})", e.loc.line))) };
        // --- operands ---
        let mut ops: Vec<Operand> = Vec::new();
        let mut init: Vec<(usize, T)> = Vec::new();
        // Output lvalues: (operand index, address, bounds).
        let mut outs: Vec<(usize, T, Bounds)> = Vec::new();
        for (k, o) in a.outputs.iter().chain(&a.inputs).enumerate() {
            let is_out = k < a.outputs.len();
            let cl = match class(&o.constraint) {
                Ok(c) => c,
                Err(why) => return unsupported(why),
            };
            let body = o.constraint.as_str();
            let mut op = Operand {
                class: cl,
                reg: o.reg,
                imm: 0,
                high: body.contains('h') && !body.contains(['r', 'l']),
                low: body.contains('l') && !body.contains('r'),
                vreg: None,
            };
            let ty = o.expr.ty;
            // (An operand tied to an output in a floating-point register is in that register.)
            let tied_fp = match cl {
                Class::Tied(n) => {
                    n < a.outputs.len() && matches!(class(&a.outputs[n].constraint), Ok(Class::VReg { .. }))
                }
                _ => false,
            };
            match cl {
                Class::VReg { .. } | Class::Tied(_) if tied_fp || matches!(cl, Class::VReg { .. }) => {
                    // A value of 32 bits (a `float`; GCC also keeps an integer there, the
                    // result of a conversion for instance) is in a single-precision
                    // register, a `double` in a double-precision one.
                    let size = p.size_of(ty).filter(|_| p.is_scalar(ty));
                    let double = match size {
                        Some(4) => false,
                        Some(8) if p.is_float(ty) => true,
                        _ => {
                            return unsupported(
                                "asm operand in a floating-point register that is neither a 32-bit scalar nor a double"
                                    .into(),
                            );
                        }
                    };
                    if o.reg.is_some() {
                        return unsupported("register variable as asm operand in a floating-point register".into());
                    }
                    if let EK::BitField(..) = o.expr.kind {
                        return unsupported("bit-field as asm operand".into());
                    }
                    // (The number is chosen below.)
                    op.vreg = Some(if double { FReg::D(0) } else { FReg::S(0) });
                    if is_out {
                        let (addr, bounds) = self.lvalue(ctx, &o.expr)?;
                        outs.push((k, addr, bounds));
                        if o.constraint.starts_with('+') {
                            let v = self.asm_read(ctx, &o.expr, addr, bounds)?;
                            init.push((k, v));
                        }
                    } else {
                        let v = self.eval(ctx, &o.expr)?;
                        init.push((k, v));
                    }
                }
                Class::VReg { .. } => unreachable!("handled above"),
                Class::Reg | Class::Tied(_) => {
                    if !(p.is_scalar(ty) && p.size_of(ty).is_some_and(|s| s <= 4)) {
                        return unsupported("asm operand that is not a scalar of at most 32 bits".into());
                    }
                    if let EK::BitField(..) = o.expr.kind {
                        return unsupported("bit-field as asm operand".into());
                    }
                    if is_out {
                        let (addr, bounds) = self.lvalue(ctx, &o.expr)?;
                        outs.push((k, addr, bounds));
                        if o.constraint.starts_with('+') {
                            let v = self.asm_read(ctx, &o.expr, addr, bounds)?;
                            init.push((k, ctx.tm.resize(v, 32, p.is_signed(ty))));
                        }
                    } else {
                        let v = self.eval(ctx, &o.expr)?;
                        init.push((k, ctx.tm.resize(v, 32, p.is_signed(ty))));
                    }
                }
                Class::Mem => {
                    let (addr, _) = self.lvalue(ctx, &o.expr)?;
                    if self.observable(ctx, &o.expr, addr) {
                        return unsupported("volatile object as asm memory operand".into());
                    }
                    init.push((k, addr));
                }
                Class::Imm => {
                    let v = self.eval(ctx, &o.expr)?;
                    match ctx.tm.as_const(v) {
                        Some(c) => {
                            let w = ctx.tm.width(v);
                            op.imm = if p.is_signed(ty) {
                                ((c << (64 - w)) as i64) >> (64 - w)
                            } else {
                                c as i64
                            };
                        }
                        None => return unsupported("asm immediate operand is not a constant".into()),
                    }
                }
            }
            ops.push(op);
        }
        // --- registers ---
        let mut clobbered = 0u16;
        // The single-precision registers clobbered or given to an operand: a bit each.
        let mut fp_used = 0u32;
        for c in &a.clobbers {
            match c.as_str() {
                "memory" | "cc" => {}
                r => match tasm::reg_of(r) {
                    Some(n) if n < 13 || n == 14 => clobbered |= 1 << n,
                    Some(_) => return unsupported(format!("asm clobbers `{r}`")),
                    // Floating-point registers: no operand is put in one of them.  (Other
                    // names: nothing of the source lives there.)
                    None => fp_used |= fp_clobber(&r.to_ascii_lowercase()).unwrap_or(0),
                },
            }
        }
        let mut used = clobbered;
        // Registers cverif chose for operands (the compiler may have chosen others).
        let mut chosen = 0u16;
        for op in &ops {
            if let Some(r) = op.reg {
                used |= 1 << r;
            }
        }
        for k in 0..ops.len() {
            if let Class::Tied(n) = ops[k].class {
                if n >= a.outputs.len() || !matches!(ops[n].class, Class::Reg | Class::VReg { .. }) {
                    return unsupported("matching constraint that names no register output".into());
                }
                // (Both are the same kind of register: a `float` tied to a `double` is not
                // something a compiler accepts.)
                if ops[k].vreg.is_some() && ops[k].vreg != ops[n].vreg {
                    return unsupported("matching constraint between operands of different sizes".into());
                }
                continue;
            }
            if ops[k].class == Class::Imm || ops[k].reg.is_some() {
                continue;
            }
            if let Class::VReg { low } = ops[k].class {
                let double = matches!(ops[k].vreg, Some(FReg::D(_)));
                let count = match (double, low) {
                    (false, false) => 32,
                    (false, true) | (true, false) => 16,
                    (true, true) => 8,
                };
                let pick = |n: u8| if double { FReg::D(n) } else { FReg::S(n) };
                let Some(r) = (0..count).map(pick).find(|r| fp_used & r.mask() == 0) else {
                    return unsupported("too many asm operands".into());
                };
                fp_used |= r.mask();
                ops[k].vreg = Some(r);
                continue;
            }
            let pool: Vec<Reg> = if ops[k].high {
                (8..13).collect()
            } else if ops[k].low || ops[k].class == Class::Mem {
                (0..8).collect()
            } else {
                (0..13).collect()
            };
            let Some(r) = pool.into_iter().find(|r| used & (1 << r) == 0) else {
                return unsupported("too many asm operands".into());
            };
            used |= 1 << r;
            chosen |= 1 << r;
            ops[k].reg = Some(r);
        }
        for k in 0..ops.len() {
            if let Class::Tied(n) = ops[k].class {
                ops[k].reg = ops[n].reg;
                ops[k].vreg = ops[n].vreg;
            }
        }
        // --- the text ---
        let text = if a.basic {
            a.template.clone()
        } else {
            match substitute(a, &ops, run) {
                Ok(t) => t,
                Err(why) => return unsupported(why),
            }
        };
        let t = self.env.asm_target;
        let stmts = match tasm::parse(&text) {
            Ok(s) => s,
            Err(why) => return unsupported(format!("inline asm: {why}")),
        };
        if stmts.iter().all(|s| !matches!(s, Stmt::Insn(_))) {
            // No instruction (a compiler barrier): nothing happens.
            return Ok(());
        }
        let code = match tasm::assemble(&stmts, ASM_BASE, t, &|_| None) {
            Ok(c) => c,
            Err(why) => return unsupported(format!("inline asm: {why}")),
        };
        let end = code.end;
        for &(addr, _, _) in &code.insns {
            let o = (addr - ASM_BASE) as usize;
            let lr_clobbered = clobbered & (1 << 14) != 0;
            match decode(&code.bytes[o..], addr, false).map(|i| check_inline(&i, ASM_BASE, end, lr_clobbered)) {
                Some(Ok(Kind::Ordinary | Kind::System)) => {}
                Some(Ok(Kind::Control)) => {
                    return unsupported(format!(
                        "inline asm `{}` uses sp, lr or pc",
                        stmt_text(&stmts, &code, addr)
                    ));
                }
                Some(Err(why)) => {
                    return unsupported(format!("inline asm `{}`: {why}", stmt_text(&stmts, &code, addr)));
                }
                None => return unsupported("inline asm: truncated instruction".into()),
            }
        }
        // --- execution ---
        let mut img = Image::default();
        let mut bytes = code.bytes.clone();
        bytes.extend_from_slice(&[0, 0xbf, 0, 0xbf]);
        img.segments.push(crate::image::Segment {
            name: "asm".into(),
            addr: ASM_BASE,
            data: bytes,
            writable: false,
            exec: true,
            load_addr: None,
        });
        for (addr, data) in &self.env.rom {
            img.segments.push(crate::image::Segment {
                name: "rom".into(),
                addr: *addr,
                data: data.clone(),
                writable: false,
                exec: false,
                load_addr: None,
            });
        }
        let mut regs = [0 as T; 16];
        for (r, slot) in regs.iter_mut().enumerate() {
            *slot = ctx.event_sym(&format!("clob.asm{run}.r{r}~{}", self.events.len()), 32);
        }
        let garbage = regs;
        for &(k, v) in &init {
            if let Some(r) = ops[k].reg {
                regs[r as usize] = v;
            }
        }
        // Tied inputs start in the output's register.
        let mut m = Machine::new(ctx, ASM_BASE, regs);
        // The registers of the floating-point unit that are not operands hold whatever the
        // code before the statement left there, as the core registers do.
        for (r, slot) in m.fregs.iter_mut().enumerate() {
            *slot = ctx.event_sym(&format!("clob.asm{run}.s{r}~{}", self.events.len()), 32);
        }
        for &(k, v) in &init {
            if let Some(r) = ops[k].vreg {
                m.set_vreg(ctx, r.vreg(), v);
            }
        }
        m.asm_text = true;
        // The previous statement must have preserved the entry state.
        // An event between statements (e.g. a call into opaque code)
        // can change privilege or stack selection.
        m.privileged_msp = self.msp_events == Some(self.events.len());
        // Give each PC read an event result. Its value comes from where
        // the binary executes the instruction, never from ASM_BASE.
        m.match_pc = true;
        m.asm_range = (ASM_BASE, end);
        // The text runs on the binary's core: what that core lacks traps there too.
        m.profile = self.env.profile;
        // The flags hold whatever the code before the statement left: unknown.
        m.havoc_flags(ctx, &format!("asm{run}~{}", self.events.len()));
        m.cuts = vec![end];
        m.cut_stop = 1;
        m.mmio = crate::verify::DEFAULT_MMIO.to_vec();
        // (The text itself, placed among them, is not one: its literals and tables are read.)
        m.plain.push((ASM_BASE, img.segments[0].data.len() as u32));
        m.mem = std::mem::take(&mut self.mem);
        let lr0 = regs[14];
        let classify = |_: u32| Callee::Internal;
        let r = loop {
            match m.run(ctx, &img, lr0, &classify) {
                Ok(Exit::Cut(_)) => break Ok(()),
                Ok(Exit::Asm { name, arg, out }) => {
                    self.mem = std::mem::take(&mut m.mem);
                    self.asm_event(ctx, a, &ops, &mut m, (name, arg, out), &garbage, (clobbered, chosen));
                    m.mem = std::mem::take(&mut self.mem);
                }
                Ok(Exit::Trap) => {
                    self.mem = std::mem::take(&mut m.mem);
                    self.event(ctx, "<trap>", Vec::new(), None, true);
                    return Err(Stop::Halt);
                }
                Ok(_) => break unsupported("inline asm leaves its text".into()),
                // The source side cannot differ from itself: what the executor reports as a
                // difference (an access to a peripheral register, say) has no meaning here.
                Err(Stop::Mismatch(why, _)) => break unsupported(format!("inline asm: {why}")),
                Err(e) => break Err(e),
            }
        };
        self.mem = std::mem::take(&mut m.mem);
        r?;
        self.msp_events = m.privileged_msp.then_some(self.events.len());
        // --- outputs ---
        for &(k, addr, bounds) in &outs {
            let o = &a.outputs[k];
            let ty = o.expr.ty;
            if let Some(r) = ops[k].vreg {
                let v = m.vreg(ctx, r.vreg());
                self.asm_write(ctx, &o.expr, addr, bounds, v)?;
                continue;
            }
            let r = ops[k].reg.expect("output register");
            let v = ctx.tm.resize(m.regs[r as usize], p.bits(ty), false);
            self.asm_write(ctx, &o.expr, addr, bounds, v)?;
        }
        Ok(())
    }

    /// A full memory barrier (`__sync_synchronize`, `__atomic_thread_fence`): the `dmb ish`
    /// compilers emit for it, as an event ordered with memory.
    pub(super) fn fence(&mut self, ctx: &mut Ctx) {
        self.sys_event(ctx, "asm:dmb".into(), Vec::new(), false, true);
    }

    fn asm_read(&mut self, ctx: &mut Ctx, lv: &Expr, addr: T, bounds: Bounds) -> R<T> {
        if self.observable(ctx, lv, addr) {
            return self.volatile_read(ctx, lv, addr);
        }
        self.note_lvalue(ctx, lv, addr, false)?;
        self.load(ctx, addr, lv.ty, bounds)
    }

    fn asm_write(&mut self, ctx: &mut Ctx, lv: &Expr, addr: T, bounds: Bounds, v: T) -> R<()> {
        if self.observable(ctx, lv, addr) {
            return self.volatile_write(ctx, lv, addr, v);
        }
        self.note_lvalue(ctx, lv, addr, true)?;
        self.store(ctx, addr, lv.ty, bounds, v)
    }

    /// A system instruction of an asm statement: record the event and give the machine what
    /// the system hands back.
    #[allow(clippy::too_many_arguments)]
    fn asm_event(
        &mut self,
        ctx: &mut Ctx,
        a: &Asm,
        ops: &[Operand],
        m: &mut Machine,
        (text, arg, out): (String, Option<T>, Option<Reg>),
        garbage: &[T; 16],
        (clobbered, chosen): (u16, u16),
    ) {
        let memory = a.clobbers.iter().any(|c| c == "memory");
        if text.starts_with("svc ") {
            // The handler is given the registers the statement sets for it (local register
            // variables, registers its text writes; not the registers cverif chose for
            // operands, which the compiler may have chosen differently), and may change those
            // the statement declares as outputs in register variables or as clobbers.
            let ins: Vec<Reg> = SVC_REGS
                .iter()
                .copied()
                .filter(|&r| m.regs[r as usize] != garbage[r as usize] && chosen & (1 << r) == 0)
                .collect();
            let fixed_out = |r: Reg| {
                ops[..a.outputs.len()]
                    .iter()
                    .zip(&a.outputs)
                    .any(|(op, o)| o.reg == Some(r) && op.reg == Some(r))
            };
            let outs: Vec<Reg> = SVC_REGS
                .iter()
                .copied()
                .filter(|&r| clobbered & (1 << r) != 0 || fixed_out(r))
                .collect();
            let args = ins.iter().map(|&r| (m.regs[r as usize], false)).collect();
            let k = self.events.len();
            self.sys_event(
                ctx,
                format!("asm:{}", svc_name(&text, &ins, &outs)),
                args,
                false,
                memory,
            );
            for (j, r) in outs.into_iter().enumerate() {
                m.regs[r as usize] = ctx.event_sym(&format!("clob.asm{k}.out{j}"), 32);
            }
            return;
        }
        let args = arg.map(|v| (v, false)).into_iter().collect();
        let r = self.sys_event(ctx, format!("asm:{text}"), args, out.is_some(), memory);
        if let (Some(rd), Some(v)) = (out, r) {
            m.regs[rd as usize] = ctx.tm.resize(v, 32, false);
        }
    }
}

/// The statement of the text at `addr`.
fn stmt_text(stmts: &[Stmt], code: &tasm::Assembled, addr: u32) -> String {
    code.insns
        .iter()
        .find(|i| i.0 == addr)
        .and_then(|i| match &stmts[i.2] {
            Stmt::Insn(x) => Some(x.text.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Replace the operand references of an extended asm template.
fn substitute(a: &Asm, ops: &[Operand], run: u32) -> Result<String, String> {
    let all: Vec<&AsmOperand> = a.outputs.iter().chain(&a.inputs).collect();
    let mut out = String::new();
    let b = a.template.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        if c != '%' {
            // (multi-byte characters only occur in comments)
            let ch = a.template[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        i += 1;
        let Some(&n) = b.get(i) else {
            return Err("asm template ends with `%`".into());
        };
        match n {
            b'%' => {
                out.push('%');
                i += 1;
                continue;
            }
            b'=' => {
                out.push_str(&run.to_string());
                i += 1;
                continue;
            }
            b'|' => {
                i += 1;
                continue;
            }
            _ => {}
        }
        let mut modifier = None;
        if n.is_ascii_alphabetic() {
            modifier = Some(n as char);
            i += 1;
        }
        let k = if b.get(i) == Some(&b'[') {
            let close = a.template[i..].find(']').ok_or("unterminated `%[`")? + i;
            let name = &a.template[i + 1..close];
            i = close + 1;
            all.iter()
                .position(|o| o.name.as_deref() == Some(name))
                .ok_or(format!("asm template names no operand `{name}`"))?
        } else {
            let start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if start == i {
                return Err(format!("unknown asm template escape `%{}`", modifier.unwrap_or(' ')));
            }
            a.template[start..i].parse::<usize>().map_err(|e| e.to_string())?
        };
        let op = ops
            .get(k)
            .ok_or(format!("asm template refers to operand {k}, which does not exist"))?;
        let text = match (op.class, modifier) {
            // A register of the floating-point unit.  A `double` is named with `%P`:
            // without it GCC writes the single-precision register that is its low half and
            // clang the double-precision one, and nothing here says which compiler it was.
            _ if op.vreg.is_some() => match (op.vreg, modifier) {
                (Some(FReg::S(n) | FReg::Any(n)), None) => format!("s{n}"),
                (Some(FReg::D(n) | FReg::Any(n)), Some('P')) => format!("d{n}"),
                (Some(FReg::D(_)), None) => {
                    return Err(
                        "a double asm operand in a floating-point register written without `%P` is not modelled (GCC and clang name different registers)"
                            .into(),
                    );
                }
                (_, Some(m)) => return Err(format!("asm operand modifier `%{m}` is not modelled")),
                (None, None) => unreachable!(),
            },
            (Class::VReg { .. }, _) => return Err("asm operand without a register".into()),
            (Class::Imm, None) => format!("#{}", op.imm),
            (Class::Imm, Some('c')) => format!("{}", op.imm),
            (Class::Imm, Some('n')) => format!("{}", op.imm.wrapping_neg()),
            (Class::Imm, Some('B')) => format!("{}", !op.imm),
            (Class::Reg | Class::Tied(_), None) => format!("r{}", op.reg.unwrap()),
            (Class::Reg | Class::Tied(_) | Class::Mem, Some('a')) => format!("[r{}]", op.reg.unwrap()),
            (Class::Mem, None) => format!("[r{}]", op.reg.unwrap()),
            (_, Some(m)) => return Err(format!("asm operand modifier `%{m}` is not modelled")),
        };
        out.push_str(&text);
    }
    Ok(out)
}

/// The text of an asm statement of a naked function: operands may only be constants.
pub fn naked_text(a: &Asm) -> Result<String, String> {
    naked_text_with(a, const_operand)
}

/// In a linked image an address is also a constant. Resolve only word-sized
/// expressions that need no loads or other C execution. In particular a
/// missing symbol must never be replaced by a synthetic source address.
pub(crate) fn linked_naked_text(a: &Asm, env: &CEnv, image: &Image) -> Result<String, String> {
    fn address(e: &Expr, env: &CEnv, image: &Image) -> Option<u32> {
        match &e.kind {
            EK::Global(id) => {
                let g = &env.prog.globals[*id as usize];
                let addr = env.global_addr[*id as usize]?;
                if g.is_static || NO_BINARY_ADDRESS.contains(&addr) {
                    return None;
                }
                let mut syms = image.symbols.iter().filter(|s| s.global && s.name == *g.name);
                let sym = syms.next()?;
                (sym.kind != SymKind::Func && sym.addr == addr && syms.all(|s| s.addr == addr)).then_some(addr)
            }
            EK::Member(base, off) => address(base, env, image)?.checked_add(*off),
            EK::Deref(ptr) => word(ptr, env, image),
            _ => None,
        }
    }
    fn word(e: &Expr, env: &CEnv, image: &Image) -> Option<u32> {
        let ty = env.prog.ty(e.ty);
        if !matches!(ty, Type::Ptr(_) | Type::Int { size: 4, .. }) {
            return None;
        }
        match &e.kind {
            EK::Const(v) => Some(*v as u32),
            EK::Addr(lv) => address(lv, env, image),
            EK::Cast(x) => word(x, env, image),
            EK::Bin(BinOp::Add, x, y) if matches!(ty, Type::Int { signed: false, .. }) => {
                Some(word(x, env, image)?.wrapping_add(word(y, env, image)?))
            }
            _ => None,
        }
    }
    naked_text_with(a, |e| const_operand(e).or_else(|| word(e, env, image).map(i64::from)))
}

fn naked_text_with(a: &Asm, value: impl Fn(&Expr) -> Option<i64>) -> Result<String, String> {
    if a.basic {
        return Ok(a.template.clone());
    }
    if !a.outputs.is_empty() {
        return Err("asm with outputs in a naked function".into());
    }
    let mut ops = Vec::new();
    for o in &a.inputs {
        let (Class::Imm, Some(imm)) = (class(&o.constraint)?, value(&o.expr)) else {
            return Err("operand of an asm statement in a naked function that is not a constant".into());
        };
        ops.push(Operand {
            class: Class::Imm,
            reg: None,
            imm,
            high: false,
            low: false,
            vreg: None,
        });
    }
    substitute(a, &ops, 0)
}

/// Can the statement be given a meaning at all?  Its text is assembled with placeholder
/// operands (each in its own low register, immediates as written or 1) in either syntax and
/// for either instruction set, and every instruction must be one the source side can execute
/// (see [`check_insn`]).  The front end uses this to tell a function written in assembly
/// from one that merely contains assembly; the execution of the statement decides for real.
pub fn check_meaning(a: &Asm) -> Result<(), String> {
    let mut ops = Vec::new();
    let mut next = 0u8;
    for o in a.outputs.iter().chain(&a.inputs) {
        let cl = class(&o.constraint)?;
        let reg = match cl {
            Class::Imm | Class::VReg { .. } => None,
            _ => Some(o.reg.unwrap_or_else(|| {
                next += 1;
                (next - 1) % 8
            })),
        };
        let vreg = matches!(cl, Class::VReg { .. }).then(|| {
            next += 1;
            FReg::Any((next - 1) % 8)
        });
        ops.push(Operand {
            class: cl,
            reg,
            imm: const_operand(&o.expr).unwrap_or(1),
            high: false,
            low: false,
            vreg,
        });
    }
    for k in 0..ops.len() {
        if let Class::Tied(n) = ops[k].class {
            ops[k].reg = ops.get(n).and_then(|o| o.reg);
            ops[k].vreg = ops.get(n).and_then(|o| o.vreg);
        }
    }
    let text = if a.basic {
        a.template.clone()
    } else {
        substitute(a, &ops, 0)?
    };
    let lr_clobbered = a.clobbers.iter().any(|c| tasm::reg_of(c) == Some(14));
    let stmts = tasm::parse(&text)?;
    // Why not, said of the text as it is: what an instruction of it does that has no
    // meaning here, found in the first reading of the text that assembles (issue #246:
    // `mov.w r0, sp` reads the stack pointer, which is why it is not modelled; that it has
    // no encoding without Thumb-2, the last reading tried, is not).  Only a text no
    // reading assembles is refused for that, with the last reading's reason.
    let mut meaning: Option<String> = None;
    let mut unassembled = String::new();
    for syntax in [Syntax::Unified, Syntax::Divided] {
        for thumb2 in [true, false] {
            let t = Target { syntax, thumb2 };
            let code = match tasm::assemble(&stmts, ASM_BASE, t, &|_| None) {
                Ok(c) => c,
                Err(e) => {
                    unassembled = e;
                    continue;
                }
            };
            let mut why = None;
            for &(addr, _, _) in &code.insns {
                let o = (addr - ASM_BASE) as usize;
                let checked = match decode(&code.bytes[o..], addr, false) {
                    Some(i) => check_inline(&i, ASM_BASE, code.end, lr_clobbered),
                    None => Err("truncated instruction".into()),
                };
                match checked {
                    Ok(Kind::Ordinary | Kind::System) => {}
                    Ok(Kind::Control) => {
                        why = Some(format!("`{}` uses sp, lr or pc", stmt_text(&stmts, &code, addr)));
                        break;
                    }
                    Err(e) => {
                        why = Some(format!("`{}`: {e}", stmt_text(&stmts, &code, addr)));
                        break;
                    }
                }
            }
            match why {
                None => return Ok(()),
                Some(w) => meaning = meaning.or(Some(w)),
            }
        }
    }
    Err(meaning.unwrap_or(unassembled))
}

/// The value of a constant operand expression.
fn const_operand(e: &Expr) -> Option<i64> {
    match &e.kind {
        EK::Const(c) => Some(*c as i64),
        EK::Cast(x) => match x.kind {
            EK::Const(c) => Some(c as i64),
            _ => None,
        },
        _ => None,
    }
}

/// Statements of an asm text whose instructions are all ordinary (data processing, loads,
/// stores, branches inside the text) and could therefore be written in C.  Returns the
/// instructions' mnemonics, or None if the text has system instructions, touches sp/lr/pc,
/// depends on implicit register inputs, or cannot be assembled.
pub fn ordinary_mnemonics(a: &Asm, t: Target) -> Option<Vec<String>> {
    // Never let an arbitrary placeholder for a C input supply the value of
    // a register named in the text. Reserve local register variables too.
    let mut used = 0u16;
    for r in a
        .template
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter_map(tasm::reg_of)
        .chain(a.outputs.iter().chain(&a.inputs).filter_map(|o| o.reg))
    {
        used |= 1 << r;
    }
    let mut defined = 0u16;
    let mut ops: Vec<Operand> = Vec::new();
    for (k, o) in a.outputs.iter().chain(&a.inputs).enumerate() {
        let cl = class(&o.constraint).ok()?;
        let reg = match cl {
            Class::Imm => None,
            Class::VReg { .. } => return None,
            Class::Tied(n) => Some(ops.get(n)?.reg?),
            Class::Reg | Class::Mem => {
                let r = o.reg.or_else(|| (0..13).find(|r| used & (1 << r) == 0))?;
                used |= 1 << r;
                Some(r)
            }
        };
        // Memory operands supply their address even for a write-only output.
        if let Some(r) = reg
            && (k >= a.outputs.len() || o.constraint.starts_with('+') || cl == Class::Mem)
        {
            defined |= 1 << r;
        }
        ops.push(Operand {
            class: cl,
            reg,
            imm: const_operand(&o.expr).unwrap_or(1),
            high: false,
            low: false,
            vreg: None,
        });
    }
    let text = if a.basic {
        a.template.clone()
    } else {
        substitute(a, &ops, 0).ok()?
    };
    let stmts = tasm::parse(&text).ok()?;
    let mut names = Vec::new();
    for s in &stmts {
        if let Stmt::Insn(i) = s {
            if i.ops.iter().any(|o| matches!(o, Opnd::Lit(_))) {
                return None;
            }
            names.push(i.mnem.clone());
        }
    }
    if names.is_empty() {
        return None;
    }
    let code = tasm::assemble(&stmts, ASM_BASE, t, &|_| None).ok()?;
    let mut straight_line = true;
    for &(addr, _, _) in &code.insns {
        let o = (addr - ASM_BASE) as usize;
        let op = decode(&code.bytes[o..], addr, false)?.op;
        if check_insn(&op, ASM_BASE, code.end).ok()? != Kind::Ordinary {
            return None;
        }
        let (reads, writes) = tasm::regs_of(&op)?;
        if reads & !defined != 0 {
            return None;
        }
        // A scratch register written before use needs no C input. After a
        // branch or an IT instruction the write might have been skipped.
        straight_line &= !matches!(
            op,
            Op::It { .. } | Op::B { .. } | Op::Cbz { .. } | Op::TableBranch { .. }
        );
        if straight_line {
            defined |= writes;
        }
    }
    Some(names)
}
