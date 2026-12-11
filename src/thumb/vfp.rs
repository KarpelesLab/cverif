//! Floating-point extension (FPv4-SP, FPv5-SP and FPv5-DP: the VFP instructions of
//! ARMv7E-M and ARMv8-M Mainline) decoder.
//!
//! The decoder accepts the encodings of the M-profile floating-point extension: 32 single
//! precision registers `s0-s31` overlaid by 16 double precision registers `d0-d15` (a double
//! register numbered 16 or above does not exist on any M-profile core and is rejected).  Whether
//! the core at hand implements double precision or the ARMv8 additions (`VSEL`, `VMAXNM`,
//! `VRINT*`, the directed conversions) is a property of the image, checked by the executor.
//!
//! Encodings the architecture makes UNPREDICTABLE (a core register 13 or 15 where the
//! instruction forbids it, an empty or overlong register list, a non-zero should-be-zero field,
//! an ARMv8 unconditional instruction inside an IT block) and half-precision conversions decode
//! to `None`, which the caller turns into `Op::Unsupported`.

use super::decode::{Addr, Cond, Offset, Reg};
use std::fmt;

/// A floating-point register: `S(0..32)` or `D(0..16)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum VReg {
    S(u8),
    D(u8),
}

impl VReg {
    pub fn is_double(self) -> bool {
        matches!(self, VReg::D(_))
    }

    /// Width in bits.
    pub fn width(self) -> u8 {
        if self.is_double() { 64 } else { 32 }
    }

    /// Index of the first single-precision register this register overlays.
    pub fn first_single(self) -> u8 {
        match self {
            VReg::S(n) => n,
            VReg::D(n) => 2 * n,
        }
    }

    /// The register `k` positions after this one (same precision).
    pub fn offset(self, k: u8) -> VReg {
        match self {
            VReg::S(n) => VReg::S(n + k),
            VReg::D(n) => VReg::D(n + k),
        }
    }
}

impl fmt::Display for VReg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VReg::S(n) => write!(f, "s{n}"),
            VReg::D(n) => write!(f, "d{n}"),
        }
    }
}

/// Three-register arithmetic.  The accumulating forms read their destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Arith {
    Add,
    Sub,
    Mul,
    Div,
    /// `-(n * m)`
    Nmul,
    /// `d + n * m`, rounded twice (non-fused).
    Mla,
    /// `d - n * m`, rounded twice.
    Mls,
    /// `-d - n * m`, rounded twice.
    Nmla,
    /// `-d + n * m`, rounded twice.
    Nmls,
    /// `d + n * m`, fused (rounded once).
    Fma,
    /// `d + (-n) * m`, fused.
    Fms,
    /// `-d + (-n) * m`, fused.
    Fnma,
    /// `-d + n * m`, fused.
    Fnms,
    /// IEEE 754-2008 maxNum / minNum (ARMv8).
    MaxNm,
    MinNm,
}

impl Arith {
    fn name(self) -> &'static str {
        match self {
            Arith::Add => "vadd",
            Arith::Sub => "vsub",
            Arith::Mul => "vmul",
            Arith::Div => "vdiv",
            Arith::Nmul => "vnmul",
            Arith::Mla => "vmla",
            Arith::Mls => "vmls",
            Arith::Nmla => "vnmla",
            Arith::Nmls => "vnmls",
            Arith::Fma => "vfma",
            Arith::Fms => "vfms",
            Arith::Fnma => "vfnma",
            Arith::Fnms => "vfnms",
            Arith::MaxNm => "vmaxnm",
            Arith::MinNm => "vminnm",
        }
    }

    /// Does the operation read its destination register?
    pub fn accumulates(self) -> bool {
        matches!(
            self,
            Arith::Mla | Arith::Mls | Arith::Nmla | Arith::Nmls | Arith::Fma | Arith::Fms | Arith::Fnma | Arith::Fnms
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unary {
    Mov,
    Abs,
    Neg,
    Sqrt,
}

/// Rounding of `VRINT*` and of the conversions to an integer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Round {
    /// The FPSCR rounding mode (VRINTR, VCVTR).
    Fpscr,
    /// The FPSCR rounding mode, signalling inexact (VRINTX).
    Exact,
    /// Toward zero (VRINTZ, VCVT).
    Zero,
    /// To nearest, ties away from zero (VRINTA, VCVTA).
    Away,
    /// To nearest, ties to even (VRINTN, VCVTN).
    Even,
    /// Toward +infinity (VRINTP, VCVTP).
    Plus,
    /// Toward -infinity (VRINTM, VCVTM).
    Minus,
}

impl Round {
    fn letter(self) -> &'static str {
        match self {
            Round::Fpscr => "r",
            Round::Exact => "x",
            Round::Zero => "z",
            Round::Away => "a",
            Round::Even => "n",
            Round::Plus => "p",
            Round::Minus => "m",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum VfpOp {
    /// VLDR (immediate offset or literal; never writes back).
    Ldr {
        vd: VReg,
        addr: Addr,
    },
    Str {
        vd: VReg,
        addr: Addr,
    },
    /// VLDM / VPOP: `count` consecutive registers from `first`.  before=false: increment after.
    LoadMulti {
        rn: Reg,
        first: VReg,
        count: u8,
        wback: bool,
        before: bool,
    },
    /// VSTM / VPUSH.
    StoreMulti {
        rn: Reg,
        first: VReg,
        count: u8,
        wback: bool,
        before: bool,
    },
    /// VMOV immediate: the IEEE bit pattern of the register's format.
    MovImm {
        vd: VReg,
        bits: u64,
    },
    Arith {
        op: Arith,
        vd: VReg,
        vn: VReg,
        vm: VReg,
    },
    Unary {
        op: Unary,
        vd: VReg,
        vm: VReg,
    },
    /// VCMP / VCMPE (`e`: also signals on quiet NaNs).  `vm` None: compare with +0.0.
    Cmp {
        e: bool,
        vd: VReg,
        vm: Option<VReg>,
    },
    /// VCVT from a 32-bit integer held in `sm` to floating point.
    IntToF {
        signed: bool,
        vd: VReg,
        sm: u8,
    },
    /// VCVT, VCVTR, VCVT{A,N,P,M} from floating point to a 32-bit integer in `sd`.
    FToInt {
        signed: bool,
        round: Round,
        sd: u8,
        vm: VReg,
    },
    /// VCVT between single and double precision.
    FToF {
        vd: VReg,
        vm: VReg,
    },
    /// VCVT between floating point and fixed point, in place: `bits16` selects a 16-bit
    /// integer (in the low half of the register), `fbits` the number of fraction bits.
    Fixed {
        to_fixed: bool,
        signed: bool,
        bits16: bool,
        fbits: u8,
        vd: VReg,
    },
    /// VRINT{R,X,Z,A,N,P,M}.
    Rint {
        round: Round,
        vd: VReg,
        vm: VReg,
    },
    /// `VSEL<cond>` where `cond` is Eq, Vs, Ge or Gt.
    Sel {
        cond: Cond,
        vd: VReg,
        vn: VReg,
        vm: VReg,
    },
    /// VMOV Sn, Rt
    ToS {
        sn: u8,
        rt: Reg,
    },
    /// VMOV Rt, Sn
    FromS {
        rt: Reg,
        sn: u8,
    },
    /// VMOV Sm, Sm+1, Rt, Rt2
    ToS2 {
        sm: u8,
        rt: Reg,
        rt2: Reg,
    },
    /// VMOV Rt, Rt2, Sm, Sm+1
    FromS2 {
        rt: Reg,
        rt2: Reg,
        sm: u8,
    },
    /// VMOV Dm, Rt, Rt2 (Rt is the low word).
    ToD {
        dm: u8,
        rt: Reg,
        rt2: Reg,
    },
    /// VMOV Rt, Rt2, Dm
    FromD {
        rt: Reg,
        rt2: Reg,
        dm: u8,
    },
    /// `VMOV.32 Dd[x], Rt`
    ToScalar {
        dd: u8,
        x: u8,
        rt: Reg,
    },
    /// `VMOV.32 Rt, Dn[x]`
    FromScalar {
        rt: Reg,
        dn: u8,
        x: u8,
    },
    /// VMRS Rt, FPSCR; Rt = 15 is `VMRS APSR_nzcv, FPSCR` (copies the FP flags).
    Mrs {
        rt: Reg,
    },
    /// VMSR FPSCR, Rt
    Msr {
        rt: Reg,
    },
}

impl VfpOp {
    /// Does the instruction need double-precision hardware?
    pub fn uses_double(&self) -> bool {
        let d = |r: &VReg| r.is_double();
        match self {
            VfpOp::MovImm { vd, .. } => d(vd),
            // Moving doubles between memory or core registers needs no double-precision unit.
            VfpOp::Ldr { .. }
            | VfpOp::Str { .. }
            | VfpOp::LoadMulti { .. }
            | VfpOp::StoreMulti { .. }
            | VfpOp::ToS { .. }
            | VfpOp::FromS { .. }
            | VfpOp::ToS2 { .. }
            | VfpOp::FromS2 { .. }
            | VfpOp::ToD { .. }
            | VfpOp::FromD { .. }
            | VfpOp::ToScalar { .. }
            | VfpOp::FromScalar { .. }
            | VfpOp::Mrs { .. }
            | VfpOp::Msr { .. } => false,
            VfpOp::Arith { vd, .. } | VfpOp::Sel { vd, .. } | VfpOp::Rint { vd, .. } => d(vd),
            VfpOp::Unary { vd, .. } | VfpOp::Cmp { vd, .. } | VfpOp::IntToF { vd, .. } => d(vd),
            VfpOp::FToInt { vm, .. } => d(vm),
            VfpOp::FToF { .. } => true,
            VfpOp::Fixed { vd, .. } => d(vd),
        }
    }

    /// Is the instruction one of the ARMv8-M (FPv5) additions?
    pub fn is_v8(&self) -> bool {
        match self {
            VfpOp::Arith { op, .. } => matches!(op, Arith::MaxNm | Arith::MinNm),
            VfpOp::Sel { .. } | VfpOp::Rint { .. } => true,
            VfpOp::FToInt { round, .. } => !matches!(round, Round::Zero | Round::Fpscr),
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// decoding

/// `VFPExpandImm`: the 8-bit immediate of VMOV as a bit pattern of the given width.
pub fn expand_imm(imm8: u32, double: bool) -> u64 {
    let sign = (imm8 >> 7) as u64 & 1;
    let b6 = (imm8 >> 6) as u64 & 1;
    let low6 = imm8 as u64 & 0x3f;
    if double {
        // sign : NOT(b6) : b6 x8 : imm8<5:0> : zeros(48)
        let exp = ((1 - b6) << 10) | (if b6 == 1 { 0xff << 2 } else { 0 }) | (low6 >> 4);
        (sign << 63) | (exp << 52) | ((low6 & 0xf) << 48)
    } else {
        // sign : NOT(b6) : b6 x5 : imm8<5:0> : zeros(19)
        let exp = ((1 - b6) << 7) | (if b6 == 1 { 0x1f << 2 } else { 0 }) | (low6 >> 4);
        (sign << 31) | (exp << 23) | ((low6 & 0xf) << 19)
    }
}

/// Decode a 32-bit coprocessor-space encoding (`hw1` is the first halfword).  None for
/// everything that is not a modelled floating-point instruction.
pub fn decode(hw1: u32, hw2: u32, pc: u32, in_it: bool) -> Option<VfpOp> {
    // Coprocessors 10 and 11 are the floating-point extension.
    if (hw2 >> 9) & 7 != 0b101 {
        return None;
    }
    let sz = (hw2 >> 8) & 1 == 1;
    match hw1 >> 8 {
        0xec | 0xed => load_store(hw1, hw2, sz, pc),
        0xee => {
            if hw2 & 0x10 == 0 {
                data_processing(hw1, hw2, sz)
            } else {
                transfer(hw1, hw2, sz)
            }
        }
        0xfe if hw2 & 0x10 == 0 && !in_it => armv8(hw1, hw2, sz),
        _ => None,
    }
}

/// Register fields.  `D`/`N`/`M` are the extra bits, `Vd`/`Vn`/`Vm` the 4-bit fields.
fn reg(field: u32, extra: u32, double: bool) -> Option<VReg> {
    if double {
        // Only d0-d15 exist in the M-profile extension.
        (extra == 0).then_some(VReg::D(field as u8))
    } else {
        Some(VReg::S((field << 1 | extra) as u8))
    }
}

fn vd(hw1: u32, hw2: u32, double: bool) -> Option<VReg> {
    reg((hw2 >> 12) & 15, (hw1 >> 6) & 1, double)
}

fn vn(hw1: u32, hw2: u32, double: bool) -> Option<VReg> {
    reg(hw1 & 15, (hw2 >> 7) & 1, double)
}

fn vm(hw2: u32, double: bool) -> Option<VReg> {
    reg(hw2 & 15, (hw2 >> 5) & 1, double)
}

fn single(r: Option<VReg>) -> Option<u8> {
    match r? {
        VReg::S(n) => Some(n),
        VReg::D(_) => None,
    }
}

/// Extension register load/store and 64-bit transfers (`hw1` = 0xEC.. / 0xED..).
fn load_store(hw1: u32, hw2: u32, sz: bool, pc: u32) -> Option<VfpOp> {
    let (p, u, w, l) = (hw1 & 0x100 != 0, hw1 & 0x80 != 0, hw1 & 0x20 != 0, hw1 & 0x10 != 0);
    let rn = (hw1 & 15) as Reg;
    let imm8 = hw2 & 0xff;
    if !p && !u && !w {
        if hw1 & 0x40 == 0 {
            return None;
        }
        return transfer64(hw1, hw2, sz);
    }
    if p && !w {
        // VLDR / VSTR
        let vd = vd(hw1, hw2, sz)?;
        let off = (imm8 << 2) as i32;
        let off = if u { off } else { -off };
        let addr = if rn == 15 {
            if !l {
                return None;
            }
            Addr::Lit((pc.wrapping_add(4) & !3).wrapping_add(off as u32))
        } else {
            Addr::Base {
                rn,
                offset: Offset::Imm(off),
                index: true,
                wback: false,
            }
        };
        return Some(if l {
            VfpOp::Ldr { vd, addr }
        } else {
            VfpOp::Str { vd, addr }
        });
    }
    // VLDM / VSTM: increment after (P=0, U=1) or decrement before with writeback (P=1, U=0, W=1).
    if p == u || (p && !w) || rn == 15 {
        return None;
    }
    let first = vd(hw1, hw2, sz)?;
    let count = if sz {
        if imm8 & 1 != 0 {
            return None; // FLDMX / FSTMX
        }
        imm8 / 2
    } else {
        imm8
    };
    let limit = if sz { 16 } else { 32 };
    let start = match first {
        VReg::S(n) | VReg::D(n) => n as u32,
    };
    if count == 0 || start + count > limit {
        return None;
    }
    let (count, wback, before) = (count as u8, w, p);
    Some(if l {
        VfpOp::LoadMulti {
            rn,
            first,
            count,
            wback,
            before,
        }
    } else {
        VfpOp::StoreMulti {
            rn,
            first,
            count,
            wback,
            before,
        }
    })
}

fn bad_core(r: Reg) -> bool {
    r == 13 || r == 15
}

/// VMOV between two core registers and two singles or one double.
fn transfer64(hw1: u32, hw2: u32, sz: bool) -> Option<VfpOp> {
    if hw2 & 0xd0 != 0x10 {
        return None;
    }
    let to_core = hw1 & 0x10 != 0;
    let rt2 = (hw1 & 15) as Reg;
    let rt = ((hw2 >> 12) & 15) as Reg;
    if bad_core(rt) || bad_core(rt2) || (to_core && rt == rt2) {
        return None;
    }
    let m = vm(hw2, sz)?;
    Some(match (m, to_core) {
        (VReg::S(31), _) => return None,
        (VReg::S(sm), false) => VfpOp::ToS2 { sm, rt, rt2 },
        (VReg::S(sm), true) => VfpOp::FromS2 { rt, rt2, sm },
        (VReg::D(dm), false) => VfpOp::ToD { dm, rt, rt2 },
        (VReg::D(dm), true) => VfpOp::FromD { rt, rt2, dm },
    })
}

/// 8-, 16- and 32-bit transfers between core and floating-point registers (`hw1` = 0xEE..,
/// bit 4 of `hw2` set).
fn transfer(hw1: u32, hw2: u32, c: bool) -> Option<VfpOp> {
    let l = hw1 & 0x10 != 0;
    let a = (hw1 >> 5) & 7;
    let rt = ((hw2 >> 12) & 15) as Reg;
    // Bits 6:5 and 3:0 must be zero in every form modelled here.
    if hw2 & 0x6f != 0 {
        return None;
    }
    match (c, a) {
        (false, 0) => {
            if bad_core(rt) {
                return None;
            }
            let sn = single(vn(hw1, hw2, false))?;
            Some(if l {
                VfpOp::FromS { rt, sn }
            } else {
                VfpOp::ToS { sn, rt }
            })
        }
        (false, 7) => {
            // VMRS / VMSR with FPSCR; the other system registers are not accessible on M-profile.
            if hw1 & 15 != 1 || hw2 & 0x80 != 0 {
                return None;
            }
            if l {
                (rt != 13).then_some(VfpOp::Mrs { rt })
            } else {
                (!bad_core(rt)).then_some(VfpOp::Msr { rt })
            }
        }
        // VMOV.32 between a core register and half of a double register.
        (true, 0 | 1) => {
            if bad_core(rt) || hw2 & 0x80 != 0 {
                return None;
            }
            let d = (hw1 & 15) as u8;
            let x = (a & 1) as u8;
            Some(if l {
                VfpOp::FromScalar { rt, dn: d, x }
            } else {
                VfpOp::ToScalar { dd: d, x, rt }
            })
        }
        _ => None,
    }
}

/// Floating-point data processing (`hw1` = 0xEE.., bit 4 of `hw2` clear).
fn data_processing(hw1: u32, hw2: u32, sz: bool) -> Option<VfpOp> {
    let opc1 = (hw1 >> 4) & 0b1011;
    let op6 = hw2 & 0x40 != 0;
    let three = |op: Arith| -> Option<VfpOp> {
        Some(VfpOp::Arith {
            op,
            vd: vd(hw1, hw2, sz)?,
            vn: vn(hw1, hw2, sz)?,
            vm: vm(hw2, sz)?,
        })
    };
    match opc1 {
        0b0000 => three(if op6 { Arith::Mls } else { Arith::Mla }),
        0b0001 => three(if op6 { Arith::Nmla } else { Arith::Nmls }),
        0b0010 => three(if op6 { Arith::Nmul } else { Arith::Mul }),
        0b0011 => three(if op6 { Arith::Sub } else { Arith::Add }),
        0b1000 if !op6 => three(Arith::Div),
        0b1001 => three(if op6 { Arith::Fnma } else { Arith::Fnms }),
        0b1010 => three(if op6 { Arith::Fms } else { Arith::Fma }),
        0b1011 => other(hw1, hw2, sz),
        _ => None,
    }
}

/// The `opc1 = 1x11` group: immediates, one-operand operations, comparisons, conversions.
fn other(hw1: u32, hw2: u32, sz: bool) -> Option<VfpOp> {
    let opc2 = hw1 & 15;
    let op7 = hw2 & 0x80 != 0;
    if hw2 & 0x40 == 0 {
        // VMOV immediate: bits 7, 5 and 4 should be zero.
        if hw2 & 0xb0 != 0 {
            return None;
        }
        let imm8 = (opc2 << 4) | (hw2 & 15);
        return Some(VfpOp::MovImm {
            vd: vd(hw1, hw2, sz)?,
            bits: expand_imm(imm8, sz),
        });
    }
    let unary = |op: Unary| -> Option<VfpOp> {
        Some(VfpOp::Unary {
            op,
            vd: vd(hw1, hw2, sz)?,
            vm: vm(hw2, sz)?,
        })
    };
    match opc2 {
        0b0000 => unary(if op7 { Unary::Abs } else { Unary::Mov }),
        0b0001 => unary(if op7 { Unary::Sqrt } else { Unary::Neg }),
        0b0100 => Some(VfpOp::Cmp {
            e: op7,
            vd: vd(hw1, hw2, sz)?,
            vm: Some(vm(hw2, sz)?),
        }),
        0b0101 => {
            if hw2 & 0x2f != 0 {
                return None;
            }
            Some(VfpOp::Cmp {
                e: op7,
                vd: vd(hw1, hw2, sz)?,
                vm: None,
            })
        }
        0b0110 => Some(VfpOp::Rint {
            round: if op7 { Round::Zero } else { Round::Fpscr },
            vd: vd(hw1, hw2, sz)?,
            vm: vm(hw2, sz)?,
        }),
        0b0111 if !op7 => Some(VfpOp::Rint {
            round: Round::Exact,
            vd: vd(hw1, hw2, sz)?,
            vm: vm(hw2, sz)?,
        }),
        0b0111 => Some(VfpOp::FToF {
            vd: vd(hw1, hw2, !sz)?,
            vm: vm(hw2, sz)?,
        }),
        0b1000 => Some(VfpOp::IntToF {
            signed: op7,
            vd: vd(hw1, hw2, sz)?,
            sm: single(vm(hw2, false))?,
        }),
        0b1010 | 0b1011 | 0b1110 | 0b1111 => {
            // VCVT between floating point and fixed point: `sx` (bit 7) selects 32 bits, the
            // immediate is the size minus the number of fraction bits.
            let size = if op7 { 32 } else { 16 };
            let imm = ((hw2 & 15) << 1) | ((hw2 >> 5) & 1);
            if imm > size {
                return None;
            }
            Some(VfpOp::Fixed {
                to_fixed: opc2 & 0b0100 != 0,
                signed: opc2 & 1 == 0,
                bits16: !op7,
                fbits: (size - imm) as u8,
                vd: vd(hw1, hw2, sz)?,
            })
        }
        0b1100 | 0b1101 => Some(VfpOp::FToInt {
            signed: opc2 & 1 != 0,
            round: if op7 { Round::Zero } else { Round::Fpscr },
            sd: single(vd(hw1, hw2, false))?,
            vm: vm(hw2, sz)?,
        }),
        // Half-precision conversions (VCVTB, VCVTT) are not modelled.
        _ => None,
    }
}

/// The ARMv8 unconditional instructions (`hw1` = 0xFE..).
fn armv8(hw1: u32, hw2: u32, sz: bool) -> Option<VfpOp> {
    let regs3 = || -> Option<(VReg, VReg, VReg)> { Some((vd(hw1, hw2, sz)?, vn(hw1, hw2, sz)?, vm(hw2, sz)?)) };
    if hw1 & 0x80 == 0 {
        // VSEL
        if hw2 & 0x40 != 0 {
            return None;
        }
        let cond = match (hw1 >> 4) & 3 {
            0 => Cond::Eq,
            1 => Cond::Vs,
            2 => Cond::Ge,
            _ => Cond::Gt,
        };
        let (vd, vn, vm) = regs3()?;
        return Some(VfpOp::Sel { cond, vd, vn, vm });
    }
    match (hw1 >> 4) & 0b1011 {
        0b1000 => {
            let (vd, vn, vm) = regs3()?;
            let op = if hw2 & 0x40 != 0 { Arith::MinNm } else { Arith::MaxNm };
            Some(VfpOp::Arith { op, vd, vn, vm })
        }
        0b1011 if hw1 & 15 >= 8 && hw2 & 0x40 != 0 => {
            let round = match hw1 & 3 {
                0 => Round::Away,
                1 => Round::Even,
                2 => Round::Plus,
                _ => Round::Minus,
            };
            if hw1 & 4 == 0 {
                // VRINT{A,N,P,M}: bit 7 should be zero.
                if hw2 & 0x80 != 0 {
                    return None;
                }
                Some(VfpOp::Rint {
                    round,
                    vd: vd(hw1, hw2, sz)?,
                    vm: vm(hw2, sz)?,
                })
            } else {
                Some(VfpOp::FToInt {
                    signed: hw2 & 0x80 != 0,
                    round,
                    sd: single(vd(hw1, hw2, false))?,
                    vm: vm(hw2, sz)?,
                })
            }
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------------------------
// Display (objdump's syntax, with literal addresses resolved)

fn ty(r: VReg) -> &'static str {
    if r.is_double() { "f64" } else { "f32" }
}

fn core(r: Reg) -> String {
    match r {
        13 => "sp".into(),
        14 => "lr".into(),
        15 => "pc".into(),
        n => format!("r{n}"),
    }
}

fn list(first: VReg, count: u8) -> String {
    if count == 1 {
        format!("{{{first}}}")
    } else {
        format!("{{{first}-{}}}", first.offset(count - 1))
    }
}

/// The value of an immediate bit pattern, for display.
fn imm_value(bits: u64, double: bool) -> String {
    if double {
        format!("{:?}", f64::from_bits(bits))
    } else {
        format!("{:?}", f32::from_bits(bits as u32))
    }
}

impl fmt::Display for VfpOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            VfpOp::Ldr { vd, addr } => write!(f, "vldr {vd}, {addr}"),
            VfpOp::Str { vd, addr } => write!(f, "vstr {vd}, {addr}"),
            VfpOp::LoadMulti {
                rn,
                first,
                count,
                wback,
                before,
            } => {
                if rn == 13 && wback && !before {
                    write!(f, "vpop {}", list(first, count))
                } else {
                    let mode = if before { "db" } else { "ia" };
                    let wb = if wback { "!" } else { "" };
                    write!(f, "vldm{mode} {}{wb}, {}", core(rn), list(first, count))
                }
            }
            VfpOp::StoreMulti {
                rn,
                first,
                count,
                wback,
                before,
            } => {
                if rn == 13 && wback && before {
                    write!(f, "vpush {}", list(first, count))
                } else {
                    let mode = if before { "db" } else { "ia" };
                    let wb = if wback { "!" } else { "" };
                    write!(f, "vstm{mode} {}{wb}, {}", core(rn), list(first, count))
                }
            }
            VfpOp::MovImm { vd, bits } => write!(f, "vmov.{} {vd}, #{}", ty(vd), imm_value(bits, vd.is_double())),
            VfpOp::Arith { op, vd, vn, vm } => write!(f, "{}.{} {vd}, {vn}, {vm}", op.name(), ty(vd)),
            VfpOp::Unary { op, vd, vm } => {
                let name = match op {
                    Unary::Mov => "vmov",
                    Unary::Abs => "vabs",
                    Unary::Neg => "vneg",
                    Unary::Sqrt => "vsqrt",
                };
                write!(f, "{name}.{} {vd}, {vm}", ty(vd))
            }
            VfpOp::Cmp { e, vd, vm } => {
                let name = if e { "vcmpe" } else { "vcmp" };
                match vm {
                    Some(vm) => write!(f, "{name}.{} {vd}, {vm}", ty(vd)),
                    None => write!(f, "{name}.{} {vd}, #0.0", ty(vd)),
                }
            }
            VfpOp::IntToF { signed, vd, sm } => {
                write!(f, "vcvt.{}.{}32 {vd}, s{sm}", ty(vd), if signed { "s" } else { "u" })
            }
            VfpOp::FToInt { signed, round, sd, vm } => {
                let r = match round {
                    Round::Zero => "",
                    r => r.letter(),
                };
                write!(f, "vcvt{r}.{}32.{} s{sd}, {vm}", if signed { "s" } else { "u" }, ty(vm))
            }
            VfpOp::FToF { vd, vm } => write!(f, "vcvt.{}.{} {vd}, {vm}", ty(vd), ty(vm)),
            VfpOp::Fixed {
                to_fixed,
                signed,
                bits16,
                fbits,
                vd,
            } => {
                let int = format!("{}{}", if signed { "s" } else { "u" }, if bits16 { 16 } else { 32 });
                let (to, from) = if to_fixed {
                    (int, ty(vd).to_string())
                } else {
                    (ty(vd).to_string(), int)
                };
                write!(f, "vcvt.{to}.{from} {vd}, {vd}, #{fbits}")
            }
            VfpOp::Rint { round, vd, vm } => write!(f, "vrint{}.{} {vd}, {vm}", round.letter(), ty(vd)),
            VfpOp::Sel { cond, vd, vn, vm } => {
                let c = match cond {
                    Cond::Eq => "eq",
                    Cond::Vs => "vs",
                    Cond::Ge => "ge",
                    _ => "gt",
                };
                write!(f, "vsel{c}.{} {vd}, {vn}, {vm}", ty(vd))
            }
            VfpOp::ToS { sn, rt } => write!(f, "vmov s{sn}, {}", core(rt)),
            VfpOp::FromS { rt, sn } => write!(f, "vmov {}, s{sn}", core(rt)),
            VfpOp::ToS2 { sm, rt, rt2 } => write!(f, "vmov s{sm}, s{}, {}, {}", sm + 1, core(rt), core(rt2)),
            VfpOp::FromS2 { rt, rt2, sm } => write!(f, "vmov {}, {}, s{sm}, s{}", core(rt), core(rt2), sm + 1),
            VfpOp::ToD { dm, rt, rt2 } => write!(f, "vmov d{dm}, {}, {}", core(rt), core(rt2)),
            VfpOp::FromD { rt, rt2, dm } => write!(f, "vmov {}, {}, d{dm}", core(rt), core(rt2)),
            VfpOp::ToScalar { dd, x, rt } => write!(f, "vmov.32 d{dd}[{x}], {}", core(rt)),
            VfpOp::FromScalar { rt, dn, x } => write!(f, "vmov.32 {}, d{dn}[{x}]", core(rt)),
            VfpOp::Mrs { rt: 15 } => f.write_str("vmrs APSR_nzcv, fpscr"),
            VfpOp::Mrs { rt } => write!(f, "vmrs {}, fpscr", core(rt)),
            VfpOp::Msr { rt } => write!(f, "vmsr fpscr, {}", core(rt)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(hw1: u32, hw2: u32) -> String {
        decode(hw1, hw2, 0, false).map_or("none".into(), |o| o.to_string())
    }

    #[test]
    fn immediates() {
        assert_eq!(expand_imm(0x70, false), 0x3f80_0000);
        assert_eq!(expand_imm(0xc0, false), 0xbe00_0000);
        assert_eq!(expand_imm(0x3f, true), 0x403f_0000_0000_0000);
        assert_eq!(f64::from_bits(expand_imm(0x3f, true)), 31.0);
        for i in 0..256 {
            let s = f32::from_bits(expand_imm(i, false) as u32);
            let dd = f64::from_bits(expand_imm(i, true));
            assert_eq!(s as f64, dd, "{i}");
        }
    }

    #[test]
    fn samples() {
        assert_eq!(d(0xedd3, 0x7a01), "vldr s15, [r3, #4]");
        assert_eq!(d(0xed9d, 0x7b00), "vldr d7, [sp]");
        assert_eq!(d(0xed2d, 0x8a02), "vpush {s16-s17}");
        assert_eq!(d(0xecbd, 0x8b02), "vpop {d8}");
        assert_eq!(d(0xec51, 0x0b10), "vmov r0, r1, d0");
        assert_eq!(d(0xec53, 0x2a1f), "vmov r2, r3, s30, s31");
        assert_eq!(d(0xeeb7, 0x0a00), "vmov.f32 s0, #1.0");
        assert_eq!(d(0xee90, 0x0ac1), "vfnma.f32 s0, s1, s2");
        assert_eq!(d(0xee10, 0x0ac1), "vnmla.f32 s0, s1, s2");
        assert_eq!(d(0xeef1, 0xfa10), "vmrs APSR_nzcv, fpscr");
        assert_eq!(d(0xeebe, 0x0ac8), "vcvt.s32.f32 s0, s0, #16");
        assert_eq!(d(0xeebb, 0x0a44), "vcvt.f32.u16 s0, s0, #8");
        assert_eq!(d(0xfebf, 0x0b41), "vcvtm.u32.f64 s0, d1");
        assert_eq!(d(0xfe01, 0x0b02), "vseleq.f64 d0, d1, d2");
        assert_eq!(d(0xee31, 0x0b10), "vmov.32 r0, d1[1]");
        // d16 does not exist; half precision is not modelled.
        assert_eq!(d(0xeef0, 0x0b41), "none");
        assert_eq!(d(0xeeb2, 0x0a60), "none");
        // ARMv8 instructions are not allowed in an IT block.
        assert!(decode(0xfe30, 0x0a81, 0, true).is_none());
    }
}
