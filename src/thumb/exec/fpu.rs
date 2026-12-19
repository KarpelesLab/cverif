//! Symbolic execution of the floating-point instructions (see [`crate::thumb::vfp`]).
//!
//! Every operation is built with the constructors of [`crate::fp`], the same ones the C side
//! and the software floating-point routines use, so that a hard-float binary and its source
//! meet on the same terms.
//!
//! The floating-point status and control register is assumed to hold what C programs run
//! with: round to nearest, no flush-to-zero, no default-NaN mode.  An instruction that reads or
//! writes FPSCR other than to copy the comparison flags (`VMRS APSR_nzcv, FPSCR`) is
//! unsupported, since it may change the rounding of everything that follows or observe the
//! cumulative exception flags, neither of which is modelled.

use super::{Exit, Flags, Flow, Machine};
use crate::fp::{self, FpOp};
use crate::image::Image;
use crate::sym::{Ctx, R, Stop};
use crate::term::T;
use crate::thumb::arch::Fpu;
use crate::thumb::decode::Cond;
use crate::thumb::vfp::{Arith, Round, Unary, VReg, VfpOp};

/// The FPSCR condition flags: those of a comparison, or unknown values.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FpFlags {
    /// Flags of `VCMP a, b`.
    Cmp(T, T),
    Nzcv(T, T, T, T),
}

fn rint_op(r: Round) -> FpOp {
    match r {
        // The FPSCR rounding mode is round to nearest, ties to even.
        Round::Fpscr | Round::Exact | Round::Even => FpOp::RintEven,
        Round::Zero => FpOp::RintZero,
        Round::Away => FpOp::RintAway,
        Round::Plus => FpOp::RintPlus,
        Round::Minus => FpOp::RintMinus,
    }
}

impl Machine {
    /// The value of a floating-point register (a double is `s<2n+1>:s<2n>`).
    pub fn vreg(&self, ctx: &mut Ctx, r: VReg) -> T {
        match r {
            VReg::S(n) => self.fregs[n as usize],
            VReg::D(n) => ctx
                .tm
                .concat(self.fregs[2 * n as usize + 1], self.fregs[2 * n as usize]),
        }
    }

    pub fn set_vreg(&mut self, ctx: &mut Ctx, r: VReg, v: T) {
        match r {
            VReg::S(n) => self.fregs[n as usize] = v,
            VReg::D(n) => {
                let (lo, hi) = (ctx.tm.extract(v, 0, 32), ctx.tm.extract(v, 32, 32));
                self.fregs[2 * n as usize] = lo;
                self.fregs[2 * n as usize + 1] = hi;
            }
        }
    }

    /// A condition on the flags of a floating-point comparison `a ? b`, as the IEEE predicate
    /// C writes for it (so that both sides build the same term).
    pub(super) fn fcmp_cond(ctx: &mut Ctx, a: T, b: T, cond: Cond) -> T {
        let tm = &mut ctx.tm;
        let not = |tm: &mut crate::term::Terms, t: T| tm.not(t);
        match cond {
            Cond::Eq => fp::eq(tm, a, b),
            Cond::Ne => {
                let t = fp::eq(tm, a, b);
                not(tm, t)
            }
            // N: less than.  C: not less than (greater, equal or unordered).
            Cond::Mi | Cond::Cc => fp::lt(tm, a, b),
            Cond::Pl | Cond::Cs => {
                let t = fp::lt(tm, a, b);
                not(tm, t)
            }
            Cond::Vs => fp::unordered(tm, a, b),
            Cond::Vc => {
                let t = fp::unordered(tm, a, b);
                not(tm, t)
            }
            // C and not Z: greater than or unordered.
            Cond::Hi => {
                let t = fp::le(tm, a, b);
                not(tm, t)
            }
            Cond::Ls => fp::le(tm, a, b),
            // N == V: greater than or equal.
            Cond::Ge => fp::le(tm, b, a),
            Cond::Lt => {
                let t = fp::le(tm, b, a);
                not(tm, t)
            }
            // Z clear and N == V: greater than.
            Cond::Gt => fp::lt(tm, b, a),
            Cond::Le => {
                let t = fp::lt(tm, b, a);
                not(tm, t)
            }
            Cond::Al => tm.tru(),
        }
    }

    /// Clobber the caller-saved floating-point state (s0-s15 and the FPSCR flags) at a call.
    pub(super) fn clobber_fp(&mut self, ctx: &mut Ctx, k: usize) {
        if self.fp_absent {
            return;
        }
        for (i, r) in self.fregs.iter_mut().take(16).enumerate() {
            *r = ctx.event_sym(&format!("clob{k}.s{i}"), 32);
        }
        let mut f = |what: &str| ctx.event_sym(&format!("clob{k}.fpflag.{what}"), 1);
        self.fpflags = FpFlags::Nzcv(f("n"), f("z"), f("c"), f("v"));
    }

    /// For the constant-time checker: the kind of a floating-point instruction that computes
    /// on values, and its operands.  Moves, loads, stores, absolute value and negation (which
    /// only move bits) and selects are none.
    fn fp_operands(&self, ctx: &mut Ctx, op: &VfpOp) -> Option<(crate::ct::FpKind, Vec<T>)> {
        use crate::ct::FpKind;
        Some(match *op {
            VfpOp::Arith { op: a, vd, vn, vm } => {
                let mut v = vec![self.vreg(ctx, vn), self.vreg(ctx, vm)];
                if a.accumulates() {
                    v.push(self.vreg(ctx, vd));
                }
                let kind = if a == Arith::Div {
                    FpKind::DivSqrt
                } else {
                    FpKind::Arith
                };
                (kind, v)
            }
            VfpOp::Unary {
                op: Unary::Sqrt, vm, ..
            } => (FpKind::DivSqrt, vec![self.vreg(ctx, vm)]),
            VfpOp::Cmp { vd, vm, .. } => {
                let mut v = vec![self.vreg(ctx, vd)];
                if let Some(vm) = vm {
                    v.push(self.vreg(ctx, vm));
                }
                (FpKind::Arith, v)
            }
            VfpOp::IntToF { sm, .. } => (FpKind::Arith, vec![self.fregs[sm as usize]]),
            VfpOp::FToInt { vm, .. } | VfpOp::FToF { vm, .. } | VfpOp::Rint { vm, .. } => {
                (FpKind::Arith, vec![self.vreg(ctx, vm)])
            }
            VfpOp::Fixed { vd, .. } => (FpKind::Arith, vec![self.vreg(ctx, vd)]),
            _ => return None,
        })
    }

    fn fp_unsupported(&self, what: &str) -> Stop {
        Stop::Unsupported(format!("{what} (instruction at {:#x})", self.pc))
    }

    pub(super) fn exec_vfp(&mut self, ctx: &mut Ctx, image: &Image, op: VfpOp) -> R<Flow> {
        // What the unit lacks is UNDEFINED (UsageFault): a trap.
        if let Fpu::Present { double, v8 } = self.profile.fpu {
            let lacks = if op.uses_double() && !double {
                Some("double precision")
            } else if op.is_v8() && !v8 {
                Some("the ARMv8 additions (FPv5)")
            } else {
                None
            };
            if let Some(what) = lacks {
                self.trap_why = Some(format!(
                    "instruction `{op}` at {:#x} needs {what}, which the core ({}) does not have",
                    self.pc, self.profile
                ));
                return Ok(Flow::Exit(Exit::Trap));
            }
        }
        if ctx.observed.is_some()
            && let Some((_, ops)) = self.fp_operands(ctx, &op)
        {
            Self::observe(ctx, &ops);
        }
        if let Some(ct) = self.ct.clone() {
            let ops = self.fp_operands(ctx, &op);
            if let Some((kind, ops)) = ops {
                ct.borrow_mut().fp_latency(ctx, kind, &ops, self.pc, &|| op.to_string());
            }
        }
        match op {
            // Floating-point loads and stores are word accesses that fault at a misaligned
            // address whatever CCR.UNALIGN_TRP says (ARMv7-M A3.2.1), like LDM / STM.
            VfpOp::Ldr { vd, addr } => {
                let (a, _) = self.address(ctx, addr)?;
                if self.align_fault(ctx, a, 4, true)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                let lo = self.rd_mem(ctx, image, a, 4)?;
                let v = if vd.is_double() {
                    let a2 = ctx.tm.add_const(a, 4);
                    let hi = self.rd_mem(ctx, image, a2, 4)?;
                    ctx.tm.concat(hi, lo)
                } else {
                    lo
                };
                self.set_vreg(ctx, vd, v);
            }
            VfpOp::Str { vd, addr } => {
                let (a, _) = self.address(ctx, addr)?;
                if self.align_fault(ctx, a, 4, true)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                let s = vd.first_single() as usize;
                let lo = self.fregs[s];
                self.wr_mem(ctx, a, 4, lo);
                if vd.is_double() {
                    let a2 = ctx.tm.add_const(a, 4);
                    let hi = self.fregs[s + 1];
                    self.wr_mem(ctx, a2, 4, hi);
                }
            }
            VfpOp::LoadMulti {
                rn,
                first,
                count,
                wback,
                before,
            }
            | VfpOp::StoreMulti {
                rn,
                first,
                count,
                wback,
                before,
            } => {
                let load = matches!(op, VfpOp::LoadMulti { .. });
                let words = count as u64 * if first.is_double() { 2 } else { 1 };
                let base = self.reg(ctx, rn);
                let start = if before {
                    ctx.tm.add_const(base, (4 * words).wrapping_neg())
                } else {
                    base
                };
                if self.align_fault(ctx, start, 4, true)? {
                    return Ok(Flow::Exit(Exit::Trap));
                }
                let s0 = first.first_single() as usize;
                // A `vpush` stores and moves the stack pointer at once (see `check_above_sp`).
                self.sp_store = !load && rn == 13 && wback;
                for k in 0..words as usize {
                    let a = ctx.tm.add_const(start, 4 * k as u64);
                    if load {
                        self.fregs[s0 + k] = self.rd_mem(ctx, image, a, 4)?;
                    } else {
                        let v = self.fregs[s0 + k];
                        self.wr_mem(ctx, a, 4, v);
                    }
                }
                self.sp_store = false;
                if wback {
                    self.regs[rn as usize] = if before {
                        start
                    } else {
                        ctx.tm.add_const(base, 4 * words)
                    };
                }
            }
            VfpOp::MovImm { vd, bits } => {
                let v = ctx.tm.konst(vd.width(), bits);
                self.set_vreg(ctx, vd, v);
            }
            VfpOp::Arith { op, vd, vn, vm } => {
                let (n, m) = (self.vreg(ctx, vn), self.vreg(ctx, vm));
                let d = if op.accumulates() { self.vreg(ctx, vd) } else { n };
                let tm = &mut ctx.tm;
                let v = match op {
                    Arith::Add => fp::fadd(tm, n, m),
                    Arith::Sub => fp::fsub(tm, n, m),
                    Arith::Mul => fp::fmul(tm, n, m),
                    Arith::Div => fp::fdiv(tm, n, m),
                    Arith::Nmul => {
                        let p = fp::fmul(tm, n, m);
                        fp::fneg(tm, p)
                    }
                    // Non-fused: the product is rounded, then the sum.
                    Arith::Mla => {
                        let p = fp::fmul(tm, n, m);
                        fp::fadd(tm, d, p)
                    }
                    Arith::Mls => {
                        let p = fp::fmul(tm, n, m);
                        let p = fp::fneg(tm, p);
                        fp::fadd(tm, d, p)
                    }
                    Arith::Nmla => {
                        let p = fp::fmul(tm, n, m);
                        let p = fp::fneg(tm, p);
                        let d = fp::fneg(tm, d);
                        fp::fadd(tm, d, p)
                    }
                    Arith::Nmls => {
                        let p = fp::fmul(tm, n, m);
                        let d = fp::fneg(tm, d);
                        fp::fadd(tm, d, p)
                    }
                    // Fused: one rounding.
                    Arith::Fma => fp::fma(tm, n, m, d),
                    Arith::Fms => {
                        let n = fp::fneg(tm, n);
                        fp::fma(tm, n, m, d)
                    }
                    Arith::Fnma => {
                        let n = fp::fneg(tm, n);
                        let d = fp::fneg(tm, d);
                        fp::fma(tm, n, m, d)
                    }
                    Arith::Fnms => {
                        let d = fp::fneg(tm, d);
                        fp::fma(tm, n, m, d)
                    }
                    Arith::MaxNm => fp::max_min(tm, true, n, m),
                    Arith::MinNm => fp::max_min(tm, false, n, m),
                };
                // (What the compiler made of a sum of the source it may fuse a product with,
                // where the build allows contraction: see `Ctx::contract_point`.)
                if !matches!(op, Arith::Mul | Arith::Nmul | Arith::Div | Arith::MaxNm | Arith::MinNm) {
                    ctx.machine_sums.insert(v);
                }
                self.set_vreg(ctx, vd, v);
            }
            VfpOp::Unary { op, vd, vm } => {
                let m = self.vreg(ctx, vm);
                let tm = &mut ctx.tm;
                let v = match op {
                    Unary::Mov => m,
                    Unary::Abs => fp::fabs(tm, m),
                    Unary::Neg => fp::fneg(tm, m),
                    Unary::Sqrt => fp::sqrt(tm, m),
                };
                self.set_vreg(ctx, vd, v);
            }
            VfpOp::Cmp { vd, vm, .. } => {
                // VCMPE differs only in the exceptions it signals, which are not modelled.
                let a = self.vreg(ctx, vd);
                let b = match vm {
                    Some(vm) => self.vreg(ctx, vm),
                    None => ctx.tm.konst(vd.width(), 0),
                };
                self.fpflags = FpFlags::Cmp(a, b);
            }
            VfpOp::IntToF { signed, vd, sm } => {
                let x = self.fregs[sm as usize];
                let v = fp::from_int(&mut ctx.tm, x, signed, vd.width());
                self.set_vreg(ctx, vd, v);
            }
            VfpOp::FToInt { signed, round, sd, vm } => {
                let x = self.vreg(ctx, vm);
                // Rounding to an integral value first and truncating it afterwards is the same
                // conversion: NaN gives zero and out-of-range values saturate either way.
                let x = match round {
                    Round::Zero => x,
                    r => fp::rint(&mut ctx.tm, x, rint_op(r)),
                };
                self.fregs[sd as usize] = fp::to_int(&mut ctx.tm, x, signed, 32);
            }
            VfpOp::FToF { vd, vm } => {
                let x = self.vreg(ctx, vm);
                let v = fp::convert(&mut ctx.tm, x, vd.width());
                self.set_vreg(ctx, vd, v);
            }
            VfpOp::Fixed {
                to_fixed,
                signed,
                bits16,
                fbits,
                vd,
            } => {
                let w = vd.width();
                let f = crate::fp::Fmt::of(w);
                let size = if bits16 { 16 } else { 32 };
                let x = self.vreg(ctx, vd);
                let tm = &mut ctx.tm;
                let v = if to_fixed {
                    // x * 2^fbits is exact (or overflows into the saturated range).
                    let scaled = if fbits == 0 {
                        x
                    } else {
                        let k = tm.konst(w, f.pow2(fbits as u32));
                        fp::fmul(tm, x, k)
                    };
                    let i = fp::to_int(tm, scaled, signed, size);
                    tm.resize(i, w, signed)
                } else {
                    // The integer is converted (rounded once) and scaled exactly.
                    let i = tm.extract(x, 0, size);
                    let i = tm.resize(i, 32, signed);
                    let v = fp::from_int(tm, i, signed, w);
                    if fbits == 0 {
                        v
                    } else {
                        let k = tm.konst(w, f.div(f.one(), f.pow2(fbits as u32)));
                        fp::fmul(tm, v, k)
                    }
                };
                self.set_vreg(ctx, vd, v);
            }
            VfpOp::Rint { round, vd, vm } => {
                let x = self.vreg(ctx, vm);
                let v = fp::rint(&mut ctx.tm, x, rint_op(round));
                self.set_vreg(ctx, vd, v);
            }
            VfpOp::Sel { cond, vd, vn, vm } => {
                let c = self.cond_term(ctx, cond);
                let (n, m) = (self.vreg(ctx, vn), self.vreg(ctx, vm));
                let v = ctx.tm.ite(c, n, m);
                self.set_vreg(ctx, vd, v);
            }
            VfpOp::ToS { sn, rt } => self.fregs[sn as usize] = self.reg(ctx, rt),
            VfpOp::FromS { rt, sn } => self.regs[rt as usize] = self.fregs[sn as usize],
            VfpOp::ToS2 { sm, rt, rt2 } => {
                self.fregs[sm as usize] = self.reg(ctx, rt);
                self.fregs[sm as usize + 1] = self.reg(ctx, rt2);
            }
            VfpOp::FromS2 { rt, rt2, sm } => {
                self.regs[rt as usize] = self.fregs[sm as usize];
                self.regs[rt2 as usize] = self.fregs[sm as usize + 1];
            }
            VfpOp::ToD { dm, rt, rt2 } => {
                self.fregs[2 * dm as usize] = self.reg(ctx, rt);
                self.fregs[2 * dm as usize + 1] = self.reg(ctx, rt2);
            }
            VfpOp::FromD { rt, rt2, dm } => {
                self.regs[rt as usize] = self.fregs[2 * dm as usize];
                self.regs[rt2 as usize] = self.fregs[2 * dm as usize + 1];
            }
            VfpOp::ToScalar { dd, x, rt } => self.fregs[(2 * dd + x) as usize] = self.reg(ctx, rt),
            VfpOp::FromScalar { rt, dn, x } => self.regs[rt as usize] = self.fregs[(2 * dn + x) as usize],
            VfpOp::Mrs { rt: 15 } => {
                self.flags = match self.fpflags {
                    FpFlags::Cmp(a, b) => Flags::Fcmp(a, b),
                    FpFlags::Nzcv(n, z, c, v) => Flags::Nzcv(n, z, c, v),
                };
            }
            VfpOp::Mrs { .. } => {
                return Err(
                    self.fp_unsupported("reads FPSCR (rounding mode and cumulative exception flags are not modelled)")
                );
            }
            VfpOp::Msr { .. } => {
                return Err(self.fp_unsupported(
                    "writes FPSCR (only the default rounding mode, without flush-to-zero, is modelled)",
                ));
            }
        }
        Ok(Flow::Next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sym::Limits;
    use crate::term::{Env, Node};

    /// Each condition after `VCMP; VMRS APSR_nzcv, FPSCR` means what the NZCV flags the
    /// architecture defines for the comparison make it mean (unordered 0011, equal 0110,
    /// less 1000, greater 0010).
    #[test]
    fn comparison_conditions_follow_the_flags() {
        let mut ctx = Ctx::new(Limits::default());
        let (a, b) = (ctx.tm.sym("a", 32), ctx.tm.sym("b", 32));
        let id = |ctx: &Ctx, t: T| match *ctx.tm.node(t) {
            Node::Sym(id) => id,
            _ => unreachable!(),
        };
        let (ia, ib) = (id(&ctx, a), id(&ctx, b));
        let conds = [
            Cond::Eq,
            Cond::Ne,
            Cond::Cs,
            Cond::Cc,
            Cond::Mi,
            Cond::Pl,
            Cond::Vs,
            Cond::Vc,
            Cond::Hi,
            Cond::Ls,
            Cond::Ge,
            Cond::Lt,
            Cond::Gt,
            Cond::Le,
        ];
        let terms: Vec<T> = conds.iter().map(|&c| Machine::fcmp_cond(&mut ctx, a, b, c)).collect();
        let vals = [
            0.0f32,
            -0.0,
            1.0,
            -1.5,
            1e-45,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
        ];
        for x in vals {
            for y in vals {
                let (n, z, c, v) = if x.is_nan() || y.is_nan() {
                    (false, false, true, true)
                } else if x == y {
                    (false, true, true, false)
                } else if x < y {
                    (true, false, false, false)
                } else {
                    (false, false, true, false)
                };
                let mut env = Env::default();
                env.syms.insert(ia, x.to_bits() as u64);
                env.syms.insert(ib, y.to_bits() as u64);
                for (&cond, &t) in conds.iter().zip(&terms) {
                    let want = match cond {
                        Cond::Eq => z,
                        Cond::Ne => !z,
                        Cond::Cs => c,
                        Cond::Cc => !c,
                        Cond::Mi => n,
                        Cond::Pl => !n,
                        Cond::Vs => v,
                        Cond::Vc => !v,
                        Cond::Hi => c && !z,
                        Cond::Ls => !c || z,
                        Cond::Ge => n == v,
                        Cond::Lt => n != v,
                        Cond::Gt => !z && n == v,
                        Cond::Le => z || n != v,
                        Cond::Al => true,
                    };
                    let got = ctx.tm.eval(t, &env, &mut Default::default()) != 0;
                    assert_eq!(got, want, "{x} {y} {cond:?}");
                }
            }
        }
    }
}
