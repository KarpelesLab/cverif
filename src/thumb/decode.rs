//! Thumb-2 instruction decoder.
//!
//! Decodes the ARMv7-M / ARMv8-M Mainline Thumb-2 instruction set into a small semantic IR
//! ([`Op`]) that the symbolic executor consumes; the floating-point extension is decoded by
//! [`super::vfp`] into [`Op::Vfp`]. Encodings that are
//! valid but not modelled decode to [`Op::Unsupported`] with the correct length.

use std::fmt;

/// Register number, 0..=15; 13 = sp, 14 = lr, 15 = pc.
pub type Reg = u8;

/// Condition code, in encoding order 0..=14.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cond {
    Eq,
    Ne,
    Cs,
    Cc,
    Mi,
    Pl,
    Vs,
    Vc,
    Hi,
    Ls,
    Ge,
    Lt,
    Gt,
    Le,
    Al,
}

impl Cond {
    /// Decode a 4-bit condition field. Both 0b1110 and 0b1111 map to `Al`.
    pub fn from_bits(b: u8) -> Cond {
        match b & 15 {
            0 => Cond::Eq,
            1 => Cond::Ne,
            2 => Cond::Cs,
            3 => Cond::Cc,
            4 => Cond::Mi,
            5 => Cond::Pl,
            6 => Cond::Vs,
            7 => Cond::Vc,
            8 => Cond::Hi,
            9 => Cond::Ls,
            10 => Cond::Ge,
            11 => Cond::Lt,
            12 => Cond::Gt,
            13 => Cond::Le,
            _ => Cond::Al,
        }
    }

    /// The opposite condition (`Al` stays `Al`).
    pub fn invert(self) -> Cond {
        match self {
            Cond::Eq => Cond::Ne,
            Cond::Ne => Cond::Eq,
            Cond::Cs => Cond::Cc,
            Cond::Cc => Cond::Cs,
            Cond::Mi => Cond::Pl,
            Cond::Pl => Cond::Mi,
            Cond::Vs => Cond::Vc,
            Cond::Vc => Cond::Vs,
            Cond::Hi => Cond::Ls,
            Cond::Ls => Cond::Hi,
            Cond::Ge => Cond::Lt,
            Cond::Lt => Cond::Ge,
            Cond::Gt => Cond::Le,
            Cond::Le => Cond::Gt,
            Cond::Al => Cond::Al,
        }
    }

    /// Assembly suffix (`""` for `Al`).
    fn suffix(self) -> &'static str {
        match self {
            Cond::Eq => "eq",
            Cond::Ne => "ne",
            Cond::Cs => "cs",
            Cond::Cc => "cc",
            Cond::Mi => "mi",
            Cond::Pl => "pl",
            Cond::Vs => "vs",
            Cond::Vc => "vc",
            Cond::Hi => "hi",
            Cond::Ls => "ls",
            Cond::Ge => "ge",
            Cond::Lt => "lt",
            Cond::Gt => "gt",
            Cond::Le => "le",
            Cond::Al => "",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shift {
    Lsl,
    Lsr,
    Asr,
    Ror,
    Rrx,
}

impl Shift {
    fn name(self) -> &'static str {
        match self {
            Shift::Lsl => "lsl",
            Shift::Lsr => "lsr",
            Shift::Asr => "asr",
            Shift::Ror => "ror",
            Shift::Rrx => "rrx",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Operand {
    /// Immediate. `carry` is Some(c) when a flag-setting *logical* op must set C to c
    /// (Thumb modified-immediate with rotation: C = bit 31 of the value); None = C unchanged.
    Imm { value: u32, carry: Option<bool> },
    /// Register with immediate shift. No shift = Lsl by 0. `amount` is the real amount
    /// (1..=32 for Lsr/Asr: the encoded 0 is decoded to 32; Rrx has amount 1).
    Reg { rm: Reg, shift: Shift, amount: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DpOp {
    And,
    Eor,
    Orr,
    Orn,
    Bic,
    Add,
    Adc,
    Sub,
    Sbc,
    Rsb,
    Mov,
    Mvn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Offset {
    Imm(i32),
    /// `shift` is the LSL amount, 0..=3.
    Reg {
        rm: Reg,
        shift: u8,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Addr {
    /// PC-relative literal; `0` is the absolute address already computed: Align(pc+4, 4) +/- imm.
    Lit(u32),
    /// index=true: access at rn+offset (offset or pre-indexed). index=false: access at rn (post-indexed).
    /// wback=true: rn = rn + offset afterwards.
    Base {
        rn: Reg,
        offset: Offset,
        index: bool,
        wback: bool,
    },
}

/// System instructions of the M profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SysOp {
    /// CPSIE (`enable`) / CPSID on PRIMASK (`i`) and FAULTMASK (`f`).
    Cps {
        enable: bool,
        i: bool,
        f: bool,
    },
    Wfi,
    Wfe,
    Sev,
    Yield,
    /// Barriers, with their option field.  The M profile defines only `sy` (15) and executes
    /// the reserved options as `sy` (ARMv7-M and ARMv8-M ARM, DMB/DSB/ISB), so the option
    /// does not change the event; compilers emit `dmb ish` for a full fence.
    #[non_exhaustive]
    Dsb(u8),
    #[non_exhaustive]
    Dmb(u8),
    #[non_exhaustive]
    Isb(u8),
    /// rd = special register `sysm`.
    Mrs {
        rd: Reg,
        sysm: u8,
    },
    /// Special register `sysm` = rn.
    Msr {
        rn: Reg,
        sysm: u8,
    },
    /// BLXNS: a call of the address in `rm`, in the non-secure state where its bit 0 is clear
    /// (the security extension of ARMv8-M).
    Blxns {
        rm: Reg,
    },
    /// VLSTM (`load` false) / VLLDM: the secure floating-point state stored to (loaded from)
    /// the frame at `rn`, around a call into the non-secure state.
    Vlsm {
        rn: Reg,
        load: bool,
    },
    /// MSR APSR_nzcvq, rn: the condition flags (and Q) from bits 31 to 27 of `rn`.
    MsrApsr {
        rn: Reg,
    },
}

/// Name of the special register an MRS / MSR selects, for those that are modelled.
pub fn sysm_name(sysm: u8) -> Option<&'static str> {
    Some(match sysm {
        5 => "ipsr",
        8 => "msp",
        9 => "psp",
        10 => "msplim",
        11 => "psplim",
        16 => "primask",
        17 => "basepri",
        18 => "basepri_max",
        19 => "faultmask",
        20 => "control",
        _ => return None,
    })
}

impl SysOp {
    /// The instruction as an assembler writes it, operands excluded for MRS / MSR: the name
    /// under which the instruction is an observable event.
    pub fn event_name(self) -> Option<String> {
        Some(match self {
            SysOp::Cps { enable, i, f } => format!(
                "cps{} {}{}",
                if enable { "ie" } else { "id" },
                if i { "i" } else { "" },
                if f { "f" } else { "" }
            ),
            SysOp::Wfi => "wfi".into(),
            SysOp::Wfe => "wfe".into(),
            SysOp::Sev => "sev".into(),
            SysOp::Yield => "yield".into(),
            SysOp::Dsb(_) => "dsb".into(),
            SysOp::Dmb(_) => "dmb".into(),
            SysOp::Isb(_) => "isb".into(),
            SysOp::Mrs { sysm, .. } => format!("mrs {}", sysm_name(sysm)?),
            SysOp::Msr { sysm, .. } => format!("msr {}", sysm_name(sysm)?),
            // (Not events: a call, the floating-point state saved around it, the flags.)
            SysOp::Blxns { .. } | SysOp::Vlsm { .. } | SysOp::MsrApsr { .. } => return None,
        })
    }
}

/// The lanes of a parallel addition or subtraction (see [`Op::Parallel`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParOp {
    /// Four bytes added.
    Add8,
    /// Two halfwords added.
    Add16,
    /// The low halfword of `rn` less the high of `rm`; the high of `rn` plus the low of `rm`.
    Asx,
    /// The low halfword of `rn` plus the high of `rm`; the high of `rn` less the low of `rm`.
    Sax,
    /// Two halfwords subtracted.
    Sub16,
    /// Four bytes subtracted.
    Sub8,
}

impl ParOp {
    fn name(self) -> &'static str {
        match self {
            ParOp::Add8 => "add8",
            ParOp::Add16 => "add16",
            ParOp::Asx => "asx",
            ParOp::Sax => "sax",
            ParOp::Sub16 => "sub16",
            ParOp::Sub8 => "sub8",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Op {
    /// Generic data processing. rd=None for compare forms (CMP=Sub, CMN=Add, TST=And, TEQ=Eor, always s=true).
    /// rn=None for Mov/Mvn. Includes ADD/SUB with sp or 12-bit plain immediates (ADDW/SUBW), MOVW (Mov, Imm, s=false),
    /// NEG/RSBS #0, immediate shifts and RRX (encoded as Mov with a shifted Reg operand; for flag-setting shifts
    /// the executor derives carry from the shift), 16-bit and 32-bit forms alike.
    Dp {
        op: DpOp,
        s: bool,
        rd: Option<Reg>,
        rn: Option<Reg>,
        src: Operand,
    },
    /// Register-controlled shift. `rd = rn <shift> (rm & 0xff)`, where `shift` is Lsl, Lsr, Asr or Ror.
    ShiftReg {
        shift: Shift,
        s: bool,
        rd: Reg,
        rn: Reg,
        rm: Reg,
    },
    Movt {
        rd: Reg,
        imm: u16,
    },
    /// rd = absolute address (Align(pc+4,4) +/- imm, already computed). 16-bit ADR and 32-bit ADR/ADDW pc forms.
    Adr {
        rd: Reg,
        target: u32,
    },
    Mul {
        s: bool,
        rd: Reg,
        rn: Reg,
        rm: Reg,
    },
    /// rd = ra + rn*rm
    Mla {
        rd: Reg,
        rn: Reg,
        rm: Reg,
        ra: Reg,
    },
    /// SMULxy / SMLAxy: rd = [ra +] signed 16-bit half of rn * signed 16-bit half of rm (top halves if the flag is set).
    MulHalves {
        rd: Reg,
        rn: Reg,
        rm: Reg,
        /// SMLAxy: accumulator added to the product.
        ra: Option<Reg>,
        n_top: bool,
        m_top: bool,
    },
    /// SMMUL / SMMLA / SMMLS: the high word of `(ra << 32) +/- rn*rm` (signed, 64-bit), rounded
    /// when `round` (adds 0x8000_0000 first).
    MulHigh {
        rd: Reg,
        rn: Reg,
        rm: Reg,
        ra: Option<Reg>,
        sub: bool,
        round: bool,
    },
    /// rd = ra - rn*rm
    Mls {
        rd: Reg,
        rn: Reg,
        rm: Reg,
        ra: Reg,
    },
    /// Unsigned product plus two separately zero-extended words.
    Umaal {
        rdlo: Reg,
        rdhi: Reg,
        rn: Reg,
        rm: Reg,
    },
    /// 64-bit multiplies. accumulate=true for UMLAL/SMLAL.
    MulLong {
        signed: bool,
        accumulate: bool,
        rdlo: Reg,
        rdhi: Reg,
        rn: Reg,
        rm: Reg,
    },
    Div {
        signed: bool,
        rd: Reg,
        rn: Reg,
        rm: Reg,
    },
    /// size in bytes: 1, 2 or 4. signed = sign-extend the loaded value (LDRSB/LDRSH).
    Load {
        rt: Reg,
        size: u8,
        signed: bool,
        addr: Addr,
    },
    Store {
        rt: Reg,
        size: u8,
        addr: Addr,
    },
    /// LDRD/STRD. addr is never Offset::Reg. LDRD literal uses Addr::Lit.
    /// LDREX, LDREXB, LDREXH: a load that also marks the address for a later store-exclusive
    /// (the word form has an offset `imm` in bytes).
    LoadExcl {
        rt: Reg,
        rn: Reg,
        imm: u16,
        size: u8,
    },
    /// STREX, STREXB, STREXH: the store, if the mark of the last load-exclusive is still set;
    /// rd = 0 if it stored, 1 if not.
    StoreExcl {
        rd: Reg,
        rt: Reg,
        rn: Reg,
        imm: u16,
        size: u8,
    },
    /// CLREX: clear the mark.
    ClearExcl,
    /// LDA, LDAB, LDAH (ARMv8-M): a load with acquire semantics (no later access is made
    /// before it); `excl`: LDAEX, LDAEXB, LDAEXH, which also mark the address as
    /// [`Op::LoadExcl`] does.
    #[non_exhaustive]
    LoadAcq {
        rt: Reg,
        rn: Reg,
        size: u8,
        excl: bool,
    },
    /// STL, STLB, STLH (ARMv8-M): a store with release semantics (every earlier access is
    /// made before it); with `status`, STLEX, STLEXB, STLEXH: the store is made as by
    /// [`Op::StoreExcl`], which writes 0 or 1 to that register.
    #[non_exhaustive]
    StoreRel {
        status: Option<Reg>,
        rt: Reg,
        rn: Reg,
        size: u8,
    },
    LoadDual {
        rt: Reg,
        rt2: Reg,
        addr: Addr,
    },
    StoreDual {
        rt: Reg,
        rt2: Reg,
        addr: Addr,
    },
    /// LDM/STM/PUSH/POP. regs = bitmask (bit i = register i). before=false: increment-after (LDMIA/STMIA/POP);
    /// before=true: decrement-before (LDMDB/STMDB/PUSH). Single-register 32-bit PUSH/POP (encoded as
    /// `STR rt,[sp,#-4]!` and `LDR rt,[sp],#4`) are decoded as Store/Load.
    LoadMulti {
        rn: Reg,
        regs: u16,
        wback: bool,
        before: bool,
    },
    StoreMulti {
        rn: Reg,
        regs: u16,
        wback: bool,
        before: bool,
    },
    /// Branch targets are absolute addresses with bit 0 clear. cond = Al for unconditional.
    B {
        cond: Cond,
        target: u32,
    },
    Bl {
        target: u32,
    },
    Bx {
        rm: Reg,
    },
    Blx {
        rm: Reg,
    },
    Cbz {
        nonzero: bool,
        rn: Reg,
        target: u32,
    },
    /// TBB/TBH [rn, rm(, lsl #1)]
    TableBranch {
        rn: Reg,
        rm: Reg,
        half: bool,
    },
    /// IT block header: firstcond and the raw 4-bit mask field.
    It {
        cond: Cond,
        mask: u8,
    },
    Bfi {
        rd: Reg,
        rn: Reg,
        lsb: u8,
        width: u8,
    },
    Bfc {
        rd: Reg,
        lsb: u8,
        width: u8,
    },
    /// UBFX/SBFX
    Bfx {
        signed: bool,
        rd: Reg,
        rn: Reg,
        lsb: u8,
        width: u8,
    },
    /// SXTB/SXTH/UXTB/UXTH (rn=None) and SXTAB/SXTAH/UXTAB/UXTAH (rn=Some). size in bytes (1 or 2).
    /// rotation in bits (0, 8, 16, 24). rd = [rn +] extend(ror(rm, rotation))
    Extend {
        signed: bool,
        size: u8,
        rd: Reg,
        rn: Option<Reg>,
        rm: Reg,
        rotation: u8,
    },
    /// PKHBT (`top` false): bottom half of `rn`, top half of `rm << amount`; PKHTB: top half of
    /// `rn`, bottom half of `rm >> amount` (arithmetic, 0 meaning 32).  DSP extension.
    Pack {
        top: bool,
        rd: Reg,
        rn: Reg,
        rm: Reg,
        amount: u8,
    },
    /// SXTB16 / UXTB16 / SXTAB16 / UXTAB16 (DSP): bytes 0 and 2 of the rotated `rm`, extended
    /// to halfwords, added halfword by halfword to `rn` if present.
    Extend16 {
        signed: bool,
        rd: Reg,
        rn: Option<Reg>,
        rm: Reg,
        rotation: u8,
    },
    Clz {
        rd: Reg,
        rm: Reg,
    },
    Rbit {
        rd: Reg,
        rm: Reg,
    },
    Rev {
        rd: Reg,
        rm: Reg,
    },
    Rev16 {
        rd: Reg,
        rm: Reg,
    },
    Revsh {
        rd: Reg,
        rm: Reg,
    },
    /// SSAT/USAT: rd = saturate(shifted rn) to `bits` bits (sat_imm+1 for SSAT, sat_imm for USAT); shift is Lsl or Asr.
    Sat {
        signed: bool,
        rd: Reg,
        rn: Reg,
        bits: u8,
        shift: Shift,
        amount: u8,
    },
    Nop,
    Bkpt(u8),
    Svc(u8),
    Udf,
    /// A system instruction whose only effect is on processor state outside the registers and
    /// memory a C program sees.
    Sys(SysOp),
    /// A floating-point instruction (see [`super::vfp`]).
    Vfp(super::vfp::VfpOp),
    /// Recognised as a valid length but not modelled (coprocessor, ldrex, etc). Holds raw encoding
    /// (16-bit: the halfword; 32-bit: first halfword in the high 16 bits).
    Unsupported(u32),
    /// The parallel additions and subtractions of the DSP extension that set the GE flags
    /// (SADD8 ... USUB8, ARMv7-M A7.7): `rn` and `rm` taken as bytes or halfwords (`op`),
    /// signed or not, each lane's result in `rd` and whether it is non-negative (signed),
    /// carries out (an unsigned addition) or does not borrow (an unsigned subtraction) in the
    /// lane's GE flags.
    Parallel {
        op: ParOp,
        signed: bool,
        rd: Reg,
        rn: Reg,
        rm: Reg,
    },
    /// QADD8 through UQSUB16. Each byte or halfword is independently
    /// saturated to the lane's signed or unsigned range. GE is preserved.
    ParallelSat {
        op: ParOp,
        signed: bool,
        rd: Reg,
        rn: Reg,
        rm: Reg,
    },
    /// DSP signed saturating addition/subtraction of rm and rn. The
    /// doubling forms saturate 2*rn before combining it with rm.
    QAddSub {
        rd: Reg,
        rm: Reg,
        rn: Reg,
        sub: bool,
        double: bool,
    },
    /// SEL (DSP): each byte of `rd` is that of `rn` where its GE flag is set, of `rm` where not.
    Sel {
        rd: Reg,
        rn: Reg,
        rm: Reg,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Insn {
    /// Length in bytes: 2 or 4.
    pub len: u8,
    pub op: Op,
}

impl Insn {
    /// The narrow Thumb `mov Rd, pc` into an ordinary register. The wide
    /// shifted-register encoding does not permit PC as its source.
    pub(crate) fn mov_from_pc(&self) -> Option<Reg> {
        match self.op {
            Op::Dp {
                op: DpOp::Mov,
                s: false,
                rd: Some(rd @ 0..=12),
                rn: None,
                src,
            } if self.len == 2 && src == reg_op(15) => Some(rd),
            _ => None,
        }
    }
}

/// Decode one instruction. `bytes` starts at the instruction (little-endian halfwords) and may be longer than needed.
/// `pc` is the instruction's address (bit 0 clear). `in_it` says whether the instruction is inside an IT block:
/// the 16-bit data-processing encodings set flags (s=true) only OUTSIDE an IT block (CMP/CMN/TST always set flags;
/// 16-bit `ADD rd, rm` high-register form, `MOV rd, rm` high-register form, ADD/SUB sp never set flags).
/// Returns None if fewer bytes are available than the instruction needs.
pub fn decode(bytes: &[u8], pc: u32, in_it: bool) -> Option<Insn> {
    let hw1 = u32::from(u16::from_le_bytes([*bytes.first()?, *bytes.get(1)?]));
    if hw1 >> 11 >= 0b11101 {
        let hw2 = u32::from(u16::from_le_bytes([*bytes.get(2)?, *bytes.get(3)?]));
        let op = decode32(hw1, hw2, pc, in_it).unwrap_or(Op::Unsupported((hw1 << 16) | hw2));
        Some(Insn { len: 4, op })
    } else {
        let op = decode16(hw1, pc, in_it).unwrap_or(Op::Unsupported(hw1));
        Some(Insn { len: 2, op })
    }
}

// ---------------------------------------------------------------------------------------------
// helpers

fn sext(v: u32, bits: u32) -> i32 {
    let sh = 32 - bits;
    ((v << sh) as i32) >> sh
}

fn align4(pc: u32) -> u32 {
    pc.wrapping_add(4) & !3
}

fn imm_op(value: u32) -> Operand {
    Operand::Imm { value, carry: None }
}

fn reg_op(rm: Reg) -> Operand {
    Operand::Reg {
        rm,
        shift: Shift::Lsl,
        amount: 0,
    }
}

fn base_imm(rn: Reg, imm: i32) -> Addr {
    Addr::Base {
        rn,
        offset: Offset::Imm(imm),
        index: true,
        wback: false,
    }
}

fn branch_target(pc: u32, off: i32) -> u32 {
    pc.wrapping_add(4).wrapping_add(off as u32) & !1
}

/// DecodeImmShift: (type, imm5) -> (shift, amount).
fn decode_imm_shift(ty: u32, imm5: u32) -> (Shift, u8) {
    match ty & 3 {
        0 => (Shift::Lsl, imm5 as u8),
        1 => (Shift::Lsr, if imm5 == 0 { 32 } else { imm5 as u8 }),
        2 => (Shift::Asr, if imm5 == 0 { 32 } else { imm5 as u8 }),
        _ => {
            if imm5 == 0 {
                (Shift::Rrx, 1)
            } else {
                (Shift::Ror, imm5 as u8)
            }
        }
    }
}

/// ThumbExpandImm_C: returns the value and Some(carry) when the rotated form is used.
fn thumb_expand_imm(imm12: u32) -> (u32, Option<bool>) {
    let imm8 = imm12 & 0xff;
    if imm12 & 0xc00 == 0 {
        let v = match (imm12 >> 8) & 3 {
            0 => imm8,
            1 => (imm8 << 16) | imm8,
            2 => (imm8 << 24) | (imm8 << 8),
            _ => (imm8 << 24) | (imm8 << 16) | (imm8 << 8) | imm8,
        };
        (v, None)
    } else {
        let unrotated = 0x80 | (imm12 & 0x7f);
        let v = unrotated.rotate_right(imm12 >> 7);
        (v, Some(v >> 31 != 0))
    }
}

// ---------------------------------------------------------------------------------------------
// 16-bit encodings

fn decode16(hw: u32, pc: u32, in_it: bool) -> Option<Op> {
    let s = !in_it;
    let r = |lo: u32| ((hw >> lo) & 7) as Reg;
    let imm8 = hw & 0xff;
    let imm5 = (hw >> 6) & 31;
    Some(match hw >> 11 {
        0b00000..=0b00010 => {
            let (shift, amount) = decode_imm_shift(hw >> 11, imm5);
            Op::Dp {
                op: DpOp::Mov,
                s,
                rd: Some(r(0)),
                rn: None,
                src: Operand::Reg {
                    rm: r(3),
                    shift,
                    amount,
                },
            }
        }
        0b00011 => {
            let op = if hw & 0x200 != 0 { DpOp::Sub } else { DpOp::Add };
            let src = if hw & 0x400 != 0 {
                imm_op((hw >> 6) & 7)
            } else {
                reg_op(r(6))
            };
            Op::Dp {
                op,
                s,
                rd: Some(r(0)),
                rn: Some(r(3)),
                src,
            }
        }
        0b00100 => Op::Dp {
            op: DpOp::Mov,
            s,
            rd: Some(r(8)),
            rn: None,
            src: imm_op(imm8),
        },
        0b00101 => Op::Dp {
            op: DpOp::Sub,
            s: true,
            rd: None,
            rn: Some(r(8)),
            src: imm_op(imm8),
        },
        0b00110 | 0b00111 => Op::Dp {
            op: if hw & 0x800 != 0 { DpOp::Sub } else { DpOp::Add },
            s,
            rd: Some(r(8)),
            rn: Some(r(8)),
            src: imm_op(imm8),
        },
        0b01000 => {
            if hw & 0x400 == 0 {
                decode16_dp(hw, s)
            } else {
                return decode16_special(hw);
            }
        }
        0b01001 => Op::Load {
            rt: r(8),
            size: 4,
            signed: false,
            addr: Addr::Lit(align4(pc).wrapping_add(imm8 << 2)),
        },
        0b01010 | 0b01011 => {
            let addr = Addr::Base {
                rn: r(3),
                offset: Offset::Reg { rm: r(6), shift: 0 },
                index: true,
                wback: false,
            };
            let rt = r(0);
            match (hw >> 9) & 7 {
                0 => Op::Store { rt, size: 4, addr },
                1 => Op::Store { rt, size: 2, addr },
                2 => Op::Store { rt, size: 1, addr },
                3 => Op::Load {
                    rt,
                    size: 1,
                    signed: true,
                    addr,
                },
                4 => Op::Load {
                    rt,
                    size: 4,
                    signed: false,
                    addr,
                },
                5 => Op::Load {
                    rt,
                    size: 2,
                    signed: false,
                    addr,
                },
                6 => Op::Load {
                    rt,
                    size: 1,
                    signed: false,
                    addr,
                },
                _ => Op::Load {
                    rt,
                    size: 2,
                    signed: true,
                    addr,
                },
            }
        }
        0b01100..=0b10001 => {
            let size: u8 = match hw >> 12 {
                0b0110 => 4,
                0b0111 => 1,
                _ => 2,
            };
            let addr = base_imm(r(3), (imm5 * u32::from(size)) as i32);
            let rt = r(0);
            if hw & 0x800 != 0 {
                Op::Load {
                    rt,
                    size,
                    signed: false,
                    addr,
                }
            } else {
                Op::Store { rt, size, addr }
            }
        }
        0b10010 => Op::Store {
            rt: r(8),
            size: 4,
            addr: base_imm(13, (imm8 << 2) as i32),
        },
        0b10011 => Op::Load {
            rt: r(8),
            size: 4,
            signed: false,
            addr: base_imm(13, (imm8 << 2) as i32),
        },
        0b10100 => Op::Adr {
            rd: r(8),
            target: align4(pc).wrapping_add(imm8 << 2),
        },
        0b10101 => Op::Dp {
            op: DpOp::Add,
            s: false,
            rd: Some(r(8)),
            rn: Some(13),
            src: imm_op(imm8 << 2),
        },
        0b10110 | 0b10111 => return decode16_misc(hw, pc),
        0b11000 => {
            if imm8 == 0 {
                return None;
            }
            Op::StoreMulti {
                rn: r(8),
                regs: imm8 as u16,
                wback: true,
                before: false,
            }
        }
        0b11001 => {
            if imm8 == 0 {
                return None;
            }
            let rn = r(8);
            Op::LoadMulti {
                rn,
                regs: imm8 as u16,
                wback: imm8 & (1 << rn) == 0,
                before: false,
            }
        }
        0b11010 | 0b11011 => match (hw >> 8) & 15 {
            14 => Op::Udf,
            15 => Op::Svc(imm8 as u8),
            c => Op::B {
                cond: Cond::from_bits(c as u8),
                target: branch_target(pc, sext(imm8 << 1, 9)),
            },
        },
        0b11100 => Op::B {
            cond: Cond::Al,
            target: branch_target(pc, sext((hw & 0x7ff) << 1, 12)),
        },
        _ => return None,
    })
}

/// 010000 xxxx: register data processing.
fn decode16_dp(hw: u32, s: bool) -> Op {
    let rm = ((hw >> 3) & 7) as Reg;
    let rdn = (hw & 7) as Reg;
    let dp = |op: DpOp| Op::Dp {
        op,
        s,
        rd: Some(rdn),
        rn: Some(rdn),
        src: reg_op(rm),
    };
    let cmp = |op: DpOp| Op::Dp {
        op,
        s: true,
        rd: None,
        rn: Some(rdn),
        src: reg_op(rm),
    };
    let shift = |shift: Shift| Op::ShiftReg {
        shift,
        s,
        rd: rdn,
        rn: rdn,
        rm,
    };
    match (hw >> 6) & 15 {
        0 => dp(DpOp::And),
        1 => dp(DpOp::Eor),
        2 => shift(Shift::Lsl),
        3 => shift(Shift::Lsr),
        4 => shift(Shift::Asr),
        5 => dp(DpOp::Adc),
        6 => dp(DpOp::Sbc),
        7 => shift(Shift::Ror),
        8 => cmp(DpOp::And),
        9 => Op::Dp {
            op: DpOp::Rsb,
            s,
            rd: Some(rdn),
            rn: Some(rm),
            src: imm_op(0),
        },
        10 => cmp(DpOp::Sub),
        11 => cmp(DpOp::Add),
        12 => dp(DpOp::Orr),
        13 => Op::Mul {
            s,
            rd: rdn,
            rn: rm,
            rm: rdn,
        },
        14 => dp(DpOp::Bic),
        _ => Op::Dp {
            op: DpOp::Mvn,
            s,
            rd: Some(rdn),
            rn: None,
            src: reg_op(rm),
        },
    }
}

/// 010001 xx: high-register ADD/CMP/MOV and BX/BLX.
fn decode16_special(hw: u32) -> Option<Op> {
    let rm = ((hw >> 3) & 15) as Reg;
    let rdn = (((hw >> 4) & 8) | (hw & 7)) as Reg;
    Some(match (hw >> 8) & 3 {
        0 => Op::Dp {
            op: DpOp::Add,
            s: false,
            rd: Some(rdn),
            rn: Some(rdn),
            src: reg_op(rm),
        },
        1 => Op::Dp {
            op: DpOp::Sub,
            s: true,
            rd: None,
            rn: Some(rdn),
            src: reg_op(rm),
        },
        2 => Op::Dp {
            op: DpOp::Mov,
            s: false,
            rd: Some(rdn),
            rn: None,
            src: reg_op(rm),
        },
        _ => {
            if hw & 7 != 0 && hw & 0x87 != 0x84 {
                return None; // should-be-zero bits (but BLXNS)
            }
            if hw & 7 == 4 && hw & 0x80 != 0 {
                return Some(Op::Sys(SysOp::Blxns { rm }));
            }
            if hw & 0x80 != 0 { Op::Blx { rm } } else { Op::Bx { rm } }
        }
    })
}

/// 1011 xxxx: miscellaneous 16-bit instructions.
fn decode16_misc(hw: u32, pc: u32) -> Option<Op> {
    let imm8 = hw & 0xff;
    let rm = ((hw >> 3) & 7) as Reg;
    let rd = (hw & 7) as Reg;
    // CBZ / CBNZ: 1011 o0i1 iiii irrr
    if hw & 0x0500 == 0x0100 {
        let off = ((hw >> 3) & 0x40) | ((hw >> 2) & 0x3e);
        return Some(Op::Cbz {
            nonzero: hw & 0x800 != 0,
            rn: rd,
            target: branch_target(pc, off as i32),
        });
    }
    Some(match (hw >> 8) & 15 {
        0b0000 => Op::Dp {
            op: if hw & 0x80 != 0 { DpOp::Sub } else { DpOp::Add },
            s: false,
            rd: Some(13),
            rn: Some(13),
            src: imm_op((hw & 0x7f) << 2),
        },
        0b0010 => {
            let sel = (hw >> 6) & 3;
            Op::Extend {
                signed: sel & 2 == 0,
                size: if sel & 1 == 0 { 2 } else { 1 },
                rd,
                rn: None,
                rm,
                rotation: 0,
            }
        }
        0b0100 | 0b0101 => {
            let regs = (imm8 | ((hw & 0x100) << 6)) as u16;
            if regs == 0 {
                return None;
            }
            Op::StoreMulti {
                rn: 13,
                regs,
                wback: true,
                before: true,
            }
        }
        0b1010 => match (hw >> 6) & 3 {
            0 => Op::Rev { rd, rm },
            1 => Op::Rev16 { rd, rm },
            3 => Op::Revsh { rd, rm },
            _ => return None,
        },
        0b1100 | 0b1101 => {
            let regs = (imm8 | ((hw & 0x100) << 7)) as u16;
            if regs == 0 {
                return None;
            }
            Op::LoadMulti {
                rn: 13,
                regs,
                wback: true,
                before: false,
            }
        }
        0b1110 => Op::Bkpt(imm8 as u8),
        0b1111 => {
            let mask = (hw & 15) as u8;
            let first = ((hw >> 4) & 15) as u8;
            if mask != 0 {
                if first == 15 {
                    return None;
                }
                Op::It {
                    cond: Cond::from_bits(first),
                    mask,
                }
            } else {
                match first {
                    0 => Op::Nop,
                    1 => Op::Sys(SysOp::Yield),
                    2 => Op::Sys(SysOp::Wfe),
                    3 => Op::Sys(SysOp::Wfi),
                    4 => Op::Sys(SysOp::Sev),
                    // unallocated hints
                    _ => return None,
                }
            }
        }
        // CPS: 1011 0110 011 im 0 A I F (the A bit does not exist in the M profile).
        0b0110 if hw & 0xffec == 0xb660 && hw & 3 != 0 => Op::Sys(SysOp::Cps {
            enable: hw & 0x10 == 0,
            i: hw & 2 != 0,
            f: hw & 1 != 0,
        }),
        // unallocated encodings
        _ => return None,
    })
}

// ---------------------------------------------------------------------------------------------
// 32-bit encodings

fn decode32(hw1: u32, hw2: u32, pc: u32, in_it: bool) -> Option<Op> {
    // VLSTM / VLLDM (ARMv8-M security extension): 1110 1100 001L Rn | 0000 1010 0000 0000.
    if hw1 & 0xffe0 == 0xec20 && hw2 == 0x0a00 && hw1 & 15 != 15 {
        return Some(Op::Sys(SysOp::Vlsm {
            rn: (hw1 & 15) as Reg,
            load: hw1 & 0x10 != 0,
        }));
    }
    match (hw1 >> 11) & 3 {
        0b01 => {
            if hw1 & 0x0400 != 0 {
                super::vfp::decode(hw1, hw2, pc, in_it).map(Op::Vfp) // coprocessor / FP
            } else if hw1 & 0x0200 != 0 {
                decode32_dp_shifted_reg(hw1, hw2)
            } else if hw1 & 0x0040 != 0 {
                decode32_dual(hw1, hw2, pc)
            } else {
                decode32_multi(hw1, hw2)
            }
        }
        0b10 => {
            if hw2 & 0x8000 != 0 {
                decode32_branch(hw1, hw2, pc)
            } else if hw1 & 0x0200 == 0 {
                decode32_dp_mod_imm(hw1, hw2)
            } else {
                decode32_dp_plain_imm(hw1, hw2, pc)
            }
        }
        0b11 => {
            if hw1 & 0x0400 != 0 {
                super::vfp::decode(hw1, hw2, pc, in_it).map(Op::Vfp) // coprocessor / FP
            } else if hw1 & 0x0200 == 0 {
                decode32_load_store(hw1, hw2, pc)
            } else if hw1 & 0x0100 == 0 {
                decode32_dp_reg(hw1, hw2)
            } else {
                decode32_mul(hw1, hw2)
            }
        }
        _ => None,
    }
}

/// Build the Dp op for the shared 32-bit data-processing opcode table
/// (modified immediate and shifted register forms).
fn dp32(op: u32, s: bool, rd: Reg, rn: Reg, mut src: Operand) -> Option<Op> {
    let (dop, has_cmp) = match op {
        0 => (DpOp::And, true),
        1 => (DpOp::Bic, false),
        2 => (DpOp::Orr, false),
        3 => (DpOp::Orn, false),
        4 => (DpOp::Eor, true),
        8 => (DpOp::Add, true),
        10 => (DpOp::Adc, false),
        11 => (DpOp::Sbc, false),
        13 => (DpOp::Sub, true),
        14 => (DpOp::Rsb, false),
        _ => return None,
    };
    if matches!(dop, DpOp::Add | DpOp::Adc | DpOp::Sub | DpOp::Sbc | DpOp::Rsb)
        && let Operand::Imm { carry, .. } = &mut src
    {
        *carry = None;
    }
    if rd == 15 && has_cmp {
        if !s {
            return None;
        }
        return Some(Op::Dp {
            op: dop,
            s: true,
            rd: None,
            rn: Some(rn),
            src,
        });
    }
    if rn == 15 && matches!(dop, DpOp::Orr | DpOp::Orn) {
        return Some(Op::Dp {
            op: if dop == DpOp::Orr { DpOp::Mov } else { DpOp::Mvn },
            s,
            rd: Some(rd),
            rn: None,
            src,
        });
    }
    Some(Op::Dp {
        op: dop,
        s,
        rd: Some(rd),
        rn: Some(rn),
        src,
    })
}

/// 1110 101x: data processing (shifted register).
fn decode32_dp_shifted_reg(hw1: u32, hw2: u32) -> Option<Op> {
    if hw2 & 0x8000 != 0 {
        return None;
    }
    let op = (hw1 >> 5) & 15;
    let s = hw1 & 0x10 != 0;
    let rn = (hw1 & 15) as Reg;
    let rd = ((hw2 >> 8) & 15) as Reg;
    let rm = (hw2 & 15) as Reg;
    let imm5 = ((hw2 >> 10) & 0x1c) | ((hw2 >> 6) & 3);
    if op == 6 && !s && hw2 & 0x10 == 0 {
        return Some(Op::Pack {
            top: hw2 & 0x20 != 0,
            rd,
            rn,
            rm,
            amount: imm5 as u8,
        });
    }
    let (shift, amount) = decode_imm_shift(hw2 >> 4, imm5);
    dp32(op, s, rd, rn, Operand::Reg { rm, shift, amount })
}

/// 1111 0x0x, hw2 bit 15 clear: data processing (modified immediate).
fn decode32_dp_mod_imm(hw1: u32, hw2: u32) -> Option<Op> {
    let op = (hw1 >> 5) & 15;
    let s = hw1 & 0x10 != 0;
    let rn = (hw1 & 15) as Reg;
    let rd = ((hw2 >> 8) & 15) as Reg;
    let imm12 = ((hw1 & 0x400) << 1) | ((hw2 >> 4) & 0x700) | (hw2 & 0xff);
    let (value, carry) = thumb_expand_imm(imm12);
    dp32(op, s, rd, rn, Operand::Imm { value, carry })
}

/// 1111 0x1x, hw2 bit 15 clear: data processing (plain binary immediate).
fn decode32_dp_plain_imm(hw1: u32, hw2: u32, pc: u32) -> Option<Op> {
    let rn = (hw1 & 15) as Reg;
    let rd = ((hw2 >> 8) & 15) as Reg;
    let imm12 = ((hw1 & 0x400) << 1) | ((hw2 >> 4) & 0x700) | (hw2 & 0xff);
    let lsb = (((hw2 >> 10) & 0x1c) | ((hw2 >> 6) & 3)) as u8;
    let low5 = (hw2 & 31) as u8;
    Some(match (hw1 >> 4) & 31 {
        op @ (0b00000 | 0b01010) => {
            let sub = op != 0;
            if rn == 15 {
                let base = align4(pc);
                Op::Adr {
                    rd,
                    target: if sub {
                        base.wrapping_sub(imm12)
                    } else {
                        base.wrapping_add(imm12)
                    },
                }
            } else {
                Op::Dp {
                    op: if sub { DpOp::Sub } else { DpOp::Add },
                    s: false,
                    rd: Some(rd),
                    rn: Some(rn),
                    src: imm_op(imm12),
                }
            }
        }
        0b00100 => Op::Dp {
            op: DpOp::Mov,
            s: false,
            rd: Some(rd),
            rn: None,
            src: imm_op((rn as u32) << 12 | imm12),
        },
        0b01100 => Op::Movt {
            rd,
            imm: ((rn as u32) << 12 | imm12) as u16,
        },
        _ if hw1 & 0x400 != 0 || hw2 & 0x20 != 0 => return None, // should-be-zero bits
        op @ (0b10000 | 0b10010 | 0b11000 | 0b11010) => {
            let asr = op & 2 != 0;
            if asr && lsb == 0 {
                return None; // SSAT16 / USAT16
            }
            let signed = op & 8 == 0;
            Op::Sat {
                signed,
                rd,
                rn,
                bits: if signed { low5 + 1 } else { low5 },
                shift: if asr { Shift::Asr } else { Shift::Lsl },
                amount: lsb,
            }
        }
        op @ (0b10100 | 0b11100) => Op::Bfx {
            signed: op & 8 == 0,
            rd,
            rn,
            lsb,
            width: low5 + 1,
        },
        0b10110 => {
            if low5 < lsb {
                return None;
            }
            let width = low5 - lsb + 1;
            if rn == 15 {
                Op::Bfc { rd, lsb, width }
            } else {
                Op::Bfi { rd, rn, lsb, width }
            }
        }
        _ => return None,
    })
}

/// 1111 0xxx, hw2 bit 15 set: branches and miscellaneous control.
fn decode32_branch(hw1: u32, hw2: u32, pc: u32) -> Option<Op> {
    let s = (hw1 >> 10) & 1;
    let j1 = (hw2 >> 13) & 1;
    let j2 = (hw2 >> 11) & 1;
    let imm11 = hw2 & 0x7ff;
    let wide = || {
        let i1 = (j1 ^ s) ^ 1;
        let i2 = (j2 ^ s) ^ 1;
        let imm = (s << 24) | (i1 << 23) | (i2 << 22) | ((hw1 & 0x3ff) << 12) | (imm11 << 1);
        branch_target(pc, sext(imm, 25))
    };
    match (hw2 & 0x4000 != 0, hw2 & 0x1000 != 0) {
        (false, false) => {
            let cond = (hw1 >> 6) & 15;
            if cond < 14 {
                let imm = (s << 20) | (j2 << 19) | (j1 << 18) | ((hw1 & 0x3f) << 12) | (imm11 << 1);
                Some(Op::B {
                    cond: Cond::from_bits(cond as u8),
                    target: branch_target(pc, sext(imm, 21)),
                })
            } else if hw1 == 0xf3af && hw2 & 0xff00 == 0x8000 {
                match hw2 & 0xff {
                    0 => Some(Op::Nop),
                    1 => Some(Op::Sys(SysOp::Yield)),
                    2 => Some(Op::Sys(SysOp::Wfe)),
                    3 => Some(Op::Sys(SysOp::Wfi)),
                    4 => Some(Op::Sys(SysOp::Sev)),
                    _ => None,
                }
            } else if hw1 & 0xfff0 == 0xf7f0 && hw2 & 0xf000 == 0xa000 {
                Some(Op::Udf)
            } else if hw1 == 0xf3bf && hw2 == 0x8f2f {
                Some(Op::ClearExcl)
            } else if hw1 == 0xf3bf && hw2 & 0xff00 == 0x8f00 {
                // Barriers (any option, see `SysOp::Dsb`).
                let option = (hw2 & 15) as u8;
                match (hw2 >> 4) & 15 {
                    4 => Some(Op::Sys(SysOp::Dsb(option))),
                    5 => Some(Op::Sys(SysOp::Dmb(option))),
                    6 => Some(Op::Sys(SysOp::Isb(option))),
                    _ => None,
                }
            } else if hw1 == 0xf3ef && hw2 & 0xf000 == 0x8000 {
                let rd = ((hw2 >> 8) & 15) as Reg;
                // (special registers this model has no name for are not decoded)
                (rd != 13 && rd != 15 && sysm_name((hw2 & 0xff) as u8).is_some()).then_some(Op::Sys(SysOp::Mrs {
                    rd,
                    sysm: (hw2 & 0xff) as u8,
                }))
            } else if hw1 & 0xfff0 == 0xf380 && hw2 == 0x8800 {
                // MSR APSR_nzcvq (mask `10`, SYSm 0).
                let rn = (hw1 & 15) as Reg;
                (rn != 13 && rn != 15).then_some(Op::Sys(SysOp::MsrApsr { rn }))
            } else if hw1 & 0xfff0 == 0xf380 && hw2 & 0xf300 == 0x8000 {
                // MSR: the mask field (bits 11:10) selects APSR bits and is `10` for the others.
                let rn = (hw1 & 15) as Reg;
                (rn != 13 && rn != 15 && hw2 & 0x0c00 == 0x0800 && sysm_name((hw2 & 0xff) as u8).is_some()).then_some(
                    Op::Sys(SysOp::Msr {
                        rn,
                        sysm: (hw2 & 0xff) as u8,
                    }),
                )
            } else {
                None // other hints
            }
        }
        (false, true) => Some(Op::B {
            cond: Cond::Al,
            target: wide(),
        }),
        (true, true) => Some(Op::Bl { target: wide() }),
        (true, false) => None, // BLX <label> (to ARM state)
    }
}

/// 1110 100x x0xx: load/store multiple.
fn decode32_multi(hw1: u32, hw2: u32) -> Option<Op> {
    let rn = (hw1 & 15) as Reg;
    let wback = hw1 & 0x20 != 0;
    let load = hw1 & 0x10 != 0;
    let before = match (hw1 >> 7) & 3 {
        1 => false,
        2 => true,
        _ => return None, // SRS / RFE
    };
    if rn == 15 {
        return None;
    }
    let regs = hw2 as u16;
    // Should-be-zero bits: sp can never be in the list, pc cannot be stored.
    if regs == 0 || regs & 0x2000 != 0 || (!load && regs & 0x8000 != 0) {
        return None;
    }
    // UNPREDICTABLE, and so with no meaning to give the binary: a list of one register
    // (the 32-bit `ldm` / `stm` need two; an assembler makes `ldr` / `str` of one), a load
    // of both LR and PC, and the base written back when it is in the list.
    if regs.count_ones() < 2 || (load && regs >> 14 == 3) || (wback && regs >> rn & 1 != 0) {
        return None;
    }
    if load {
        Some(Op::LoadMulti {
            rn,
            regs,
            wback,
            before,
        })
    } else {
        Some(Op::StoreMulti {
            rn,
            regs,
            wback,
            before,
        })
    }
}

/// 1110 100x x1xx: load/store dual, exclusive, table branch.
fn decode32_dual(hw1: u32, hw2: u32, pc: u32) -> Option<Op> {
    let p = hw1 & 0x100 != 0;
    let u = hw1 & 0x80 != 0;
    let w = hw1 & 0x20 != 0;
    let load = hw1 & 0x10 != 0;
    let rn = (hw1 & 15) as Reg;
    if !p && !w {
        // Exclusive access and table branches.
        if u && load && hw2 & 0xffe0 == 0xf000 {
            return Some(Op::TableBranch {
                rn,
                rm: (hw2 & 15) as Reg,
                half: hw2 & 0x10 != 0,
            });
        }
        let rt = ((hw2 >> 12) & 15) as Reg;
        // ARMv8-M load-acquire / store-release (DDI0553 C2.4): op (bits 7:4) 8-10 LDA/STL
        // B/H/word, 12-14 the exclusive forms; bits 11:8 are all ones, and so are bits 3:0
        // but in STLEX*, where they name the status register.
        if u && matches!((hw2 >> 4) & 15, 8..=10 | 12..=14) {
            let op = (hw2 >> 4) & 15;
            let size = [1, 2, 4][(op & 3) as usize];
            let excl = op >= 12;
            let rd = (hw2 & 15) as Reg;
            if hw2 & 0x0f00 != 0x0f00 || rn == 15 || rt == 13 || rt == 15 {
                return None;
            }
            if load {
                return (rd == 15).then_some(Op::LoadAcq { rt, rn, size, excl });
            }
            if !excl {
                return (rd == 15).then_some(Op::StoreRel {
                    status: None,
                    rt,
                    rn,
                    size,
                });
            }
            if rd == 13 || rd == 15 || rd == rn || rd == rt {
                return None;
            }
            return Some(Op::StoreRel {
                status: Some(rd),
                rt,
                rn,
                size,
            });
        }
        // LDREX / STREX (a word, with an offset of words), LDREXB/H / STREXB/H.
        let (size, imm, rd) = if !u {
            (4, ((hw2 & 0xff) << 2) as u16, ((hw2 >> 8) & 15) as Reg)
        } else {
            let size = match (hw2 >> 4) & 15 {
                4 => 1,
                5 => 2,
                _ => return None,
            };
            if hw2 & 0x0f00 != 0x0f00 {
                return None;
            }
            (size, 0, (hw2 & 15) as Reg)
        };
        if rn == 15 || rt == 13 || rt == 15 {
            return None;
        }
        if load {
            // (the unused register field is all ones)
            if (!u && rd != 15) || (u && hw2 & 15 != 15) {
                return None;
            }
            return Some(Op::LoadExcl { rt, rn, imm, size });
        }
        if rd == 13 || rd == 15 || rd == rn || rd == rt {
            return None;
        }
        return Some(Op::StoreExcl { rd, rt, rn, imm, size });
    }
    let rt = ((hw2 >> 12) & 15) as Reg;
    let rt2 = ((hw2 >> 8) & 15) as Reg;
    let imm = ((hw2 & 0xff) << 2) as i32;
    let imm = if u { imm } else { -imm };
    let addr = if rn == 15 {
        if !load || w {
            return None;
        }
        Addr::Lit(align4(pc).wrapping_add(imm as u32))
    } else {
        Addr::Base {
            rn,
            offset: Offset::Imm(imm),
            index: p,
            wback: w,
        }
    };
    Some(if load {
        Op::LoadDual { rt, rt2, addr }
    } else {
        Op::StoreDual { rt, rt2, addr }
    })
}

/// 1111 100x: single load/store (byte, halfword, word) and memory hints.
fn decode32_load_store(hw1: u32, hw2: u32, pc: u32) -> Option<Op> {
    let signed = hw1 & 0x100 != 0;
    let u = hw1 & 0x80 != 0;
    let load = hw1 & 0x10 != 0;
    let rn = (hw1 & 15) as Reg;
    let rt = ((hw2 >> 12) & 15) as Reg;
    let size: u8 = match (hw1 >> 5) & 3 {
        0 => 1,
        1 => 2,
        2 => 4,
        _ => return None,
    };
    if signed && (!load || size == 4) {
        return None;
    }
    let imm12 = (hw2 & 0xfff) as i32;
    let addr = if rn == 15 {
        if !load {
            return None;
        }
        let off = if u { imm12 } else { -imm12 };
        Addr::Lit(align4(pc).wrapping_add(off as u32))
    } else if u {
        base_imm(rn, imm12)
    } else if hw2 & 0x800 != 0 {
        let p = hw2 & 0x400 != 0;
        let up = hw2 & 0x200 != 0;
        let w = hw2 & 0x100 != 0;
        if !p && !w {
            return None;
        }
        if p && up && !w {
            return None; // LDRT / STRT family (unprivileged)
        }
        let imm = (hw2 & 0xff) as i32;
        Addr::Base {
            rn,
            offset: Offset::Imm(if up { imm } else { -imm }),
            index: p,
            wback: w,
        }
    } else if hw2 & 0x7c0 == 0 {
        Addr::Base {
            rn,
            offset: Offset::Reg {
                rm: (hw2 & 15) as Reg,
                shift: ((hw2 >> 4) & 3) as u8,
            },
            index: true,
            wback: false,
        }
    } else {
        return None;
    };
    if load && rt == 15 && size != 4 {
        // PLD / PLI and unallocated memory hints: no architectural effect.
        return Some(Op::Nop);
    }
    Some(if load {
        Op::Load { rt, size, signed, addr }
    } else {
        Op::Store { rt, size, addr }
    })
}

/// 1111 1010: data processing (register): register shifts, extends, bit/byte reversal, CLZ.
fn decode32_dp_reg(hw1: u32, hw2: u32) -> Option<Op> {
    if hw2 & 0xf000 != 0xf000 {
        return None;
    }
    let rn = (hw1 & 15) as Reg;
    let rd = ((hw2 >> 8) & 15) as Reg;
    let rm = (hw2 & 15) as Reg;
    if hw1 & 0x80 == 0 {
        if hw2 & 0xf0 == 0 {
            let shift = match (hw1 >> 5) & 3 {
                0 => Shift::Lsl,
                1 => Shift::Lsr,
                2 => Shift::Asr,
                _ => Shift::Ror,
            };
            return Some(Op::ShiftReg {
                shift,
                s: hw1 & 0x10 != 0,
                rd,
                rn,
                rm,
            });
        }
        if hw2 & 0xc0 == 0x80 {
            let (signed, size) = match (hw1 >> 4) & 7 {
                0 => (true, 2),
                1 => (false, 2),
                4 => (true, 1),
                5 => (false, 1),
                op @ (2 | 3) => {
                    return Some(Op::Extend16 {
                        signed: op == 2,
                        rd,
                        rn: if rn == 15 { None } else { Some(rn) },
                        rm,
                        rotation: (((hw2 >> 4) & 3) * 8) as u8,
                    });
                }
                _ => return None,
            };
            return Some(Op::Extend {
                signed,
                size,
                rd,
                rn: if rn == 15 { None } else { Some(rn) },
                rm,
                rotation: (((hw2 >> 4) & 3) * 8) as u8,
            });
        }
        return None;
    }
    // QADD/QDADD/QSUB/QDSUB have distinct Rm and Rn, in that order.
    if hw2 & 0xc0 == 0x80 && (hw1 >> 4) & 7 == 0 {
        return Some(Op::QAddSub {
            rd,
            rm,
            rn,
            sub: hw2 & 0x20 != 0,
            double: hw2 & 0x10 != 0,
        });
    }
    // SEL (miscellaneous operations, op1 10 op2 00), whatever its registers.
    if hw2 & 0xf0 == 0x80 && (hw1 >> 4) & 7 == 2 {
        return Some(Op::Sel { rd, rn, rm });
    }
    if hw2 & 0xc0 == 0x80 && rn == rm {
        let op2 = (hw2 >> 4) & 3;
        return match ((hw1 >> 4) & 7, op2) {
            (1, 0) => Some(Op::Rev { rd, rm }),
            (1, 1) => Some(Op::Rev16 { rd, rm }),
            (1, 2) => Some(Op::Rbit { rd, rm }),
            (1, 3) => Some(Op::Revsh { rd, rm }),
            (3, 0) => Some(Op::Clz { rd, rm }),
            _ => None,
        };
    }
    // Parallel addition and subtraction (DSP, ARMv7-M A5.3.16, A5.3.17).
    // op2 = 00 updates GE. op2 = 01 saturates each lane instead.
    if hw2 & 0xa0 == 0 {
        let op = match (hw1 >> 4) & 7 {
            0b000 => ParOp::Add8,
            0b001 => ParOp::Add16,
            0b010 => ParOp::Asx,
            0b110 => ParOp::Sax,
            0b101 => ParOp::Sub16,
            0b100 => ParOp::Sub8,
            _ => return None,
        };
        let signed = hw2 & 0x40 == 0;
        return Some(if hw2 & 0x10 == 0 {
            Op::Parallel { op, signed, rd, rn, rm }
        } else {
            Op::ParallelSat { op, signed, rd, rn, rm }
        });
    }
    None // halving parallel add/sub (DSP)
}

/// 1111 1011: multiplies and divides.
fn decode32_mul(hw1: u32, hw2: u32) -> Option<Op> {
    let rn = (hw1 & 15) as Reg;
    let ra = ((hw2 >> 12) & 15) as Reg;
    let rd = ((hw2 >> 8) & 15) as Reg;
    let rm = (hw2 & 15) as Reg;
    let op1 = (hw1 >> 4) & 7;
    let op2 = (hw2 >> 4) & 15;
    if hw1 & 0x80 == 0 {
        return match (op1, op2) {
            (0, 0) if ra == 15 => Some(Op::Mul { s: false, rd, rn, rm }),
            (0, 0) => Some(Op::Mla { rd, rn, rm, ra }),
            (0, 1) => Some(Op::Mls { rd, rn, rm, ra }),
            (1, 0..=3) => Some(Op::MulHalves {
                rd,
                rn,
                rm,
                ra: (ra != 15).then_some(ra),
                n_top: op2 & 2 != 0,
                m_top: op2 & 1 != 0,
            }),
            // SMMUL, SMMLA (op1 5), SMMLS (op1 6), with R in bit 4 of op2.  The encodings with
            // the PC as destination, or as SMMLS accumulator, are PACG / AUTG / BXAUT in ARMv8.1-M.
            (5 | 6, 0 | 1) if rd != 15 && !(op1 == 6 && ra == 15) => Some(Op::MulHigh {
                rd,
                rn,
                rm,
                ra: (op1 == 6 || ra != 15).then_some(ra),
                sub: op1 == 6,
                round: op2 == 1,
            }),
            _ => None, // other DSP multiplies
        };
    }
    let long = |signed: bool, accumulate: bool| {
        Some(Op::MulLong {
            signed,
            accumulate,
            rdlo: ra,
            rdhi: rd,
            rn,
            rm,
        })
    };
    match (op1, op2) {
        (0, 0) => long(true, false),
        (2, 0) => long(false, false),
        (4, 0) => long(true, true),
        (6, 0) => long(false, true),
        (6, 6) if ra != rd && [ra, rd, rn, rm].iter().all(|&r| !matches!(r, 13 | 15)) => Some(Op::Umaal {
            rdlo: ra,
            rdhi: rd,
            rn,
            rm,
        }),
        (1, 15) if ra == 15 => Some(Op::Div {
            signed: true,
            rd,
            rn,
            rm,
        }),
        (3, 15) if ra == 15 => Some(Op::Div {
            signed: false,
            rd,
            rn,
            rm,
        }),
        _ => None, // SMLALxy, ...
    }
}

// ---------------------------------------------------------------------------------------------
// Display

struct R(Reg);

impl fmt::Display for R {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            13 => f.write_str("sp"),
            14 => f.write_str("lr"),
            15 => f.write_str("pc"),
            n => write!(f, "r{n}"),
        }
    }
}

struct RegList(u16);

impl fmt::Display for RegList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("{")?;
        let mut first = true;
        for i in 0..16u8 {
            if self.0 & (1 << i) != 0 {
                if !first {
                    f.write_str(", ")?;
                }
                first = false;
                write!(f, "{}", R(i))?;
            }
        }
        f.write_str("}")
    }
}

impl fmt::Display for Operand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Operand::Imm { value, .. } => write!(f, "#{value}"),
            Operand::Reg {
                rm,
                shift: Shift::Lsl,
                amount: 0,
            } => write!(f, "{}", R(rm)),
            Operand::Reg {
                rm, shift: Shift::Rrx, ..
            } => write!(f, "{}, rrx", R(rm)),
            Operand::Reg { rm, shift, amount } => {
                write!(f, "{}, {} #{}", R(rm), shift.name(), amount)
            }
        }
    }
}

impl fmt::Display for Addr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Addr::Lit(a) => write!(f, "[{a:#x}]"),
            Addr::Base {
                rn,
                offset,
                index,
                wback,
            } => {
                let rn = R(rn);
                match (offset, index, wback) {
                    (Offset::Imm(0), true, false) => write!(f, "[{rn}]"),
                    (Offset::Imm(i), true, false) => write!(f, "[{rn}, #{i}]"),
                    (Offset::Imm(i), true, true) => write!(f, "[{rn}, #{i}]!"),
                    (Offset::Imm(i), false, _) => write!(f, "[{rn}], #{i}"),
                    (Offset::Reg { rm, shift: 0 }, true, false) => write!(f, "[{rn}, {}]", R(rm)),
                    (Offset::Reg { rm, shift }, true, false) => {
                        write!(f, "[{rn}, {}, lsl #{shift}]", R(rm))
                    }
                    (Offset::Reg { rm, shift }, true, true) => {
                        write!(f, "[{rn}, {}, lsl #{shift}]!", R(rm))
                    }
                    (Offset::Reg { rm, shift }, false, _) => {
                        write!(f, "[{rn}], {}, lsl #{shift}", R(rm))
                    }
                }
            }
        }
    }
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sfx = |s: bool| if s { "s" } else { "" };
        match *self {
            Op::Dp { op, s, rd, rn, src } => {
                let Some(rd) = rd else {
                    let name = match op {
                        DpOp::Sub => "cmp",
                        DpOp::Add => "cmn",
                        DpOp::And => "tst",
                        DpOp::Eor => "teq",
                        _ => "cmp?",
                    };
                    return write!(f, "{name} {}, {src}", R(rn.unwrap_or(0)));
                };
                let name = match op {
                    DpOp::And => "and",
                    DpOp::Eor => "eor",
                    DpOp::Orr => "orr",
                    DpOp::Orn => "orn",
                    DpOp::Bic => "bic",
                    DpOp::Add => "add",
                    DpOp::Adc => "adc",
                    DpOp::Sub => "sub",
                    DpOp::Sbc => "sbc",
                    DpOp::Rsb => "rsb",
                    DpOp::Mov => "mov",
                    DpOp::Mvn => "mvn",
                };
                match (op, rn, src) {
                    (
                        DpOp::Mov,
                        _,
                        Operand::Reg {
                            rm, shift: Shift::Rrx, ..
                        },
                    ) => write!(f, "rrx{} {}, {}", sfx(s), R(rd), R(rm)),
                    (DpOp::Mov, _, Operand::Reg { rm, shift, amount }) if !(shift == Shift::Lsl && amount == 0) => {
                        write!(f, "{}{} {}, {}, #{}", shift.name(), sfx(s), R(rd), R(rm), amount)
                    }
                    (_, Some(rn), _) => write!(f, "{name}{} {}, {}, {src}", sfx(s), R(rd), R(rn)),
                    (_, None, _) => write!(f, "{name}{} {}, {src}", sfx(s), R(rd)),
                }
            }
            Op::ShiftReg { shift, s, rd, rn, rm } => {
                write!(f, "{}{} {}, {}, {}", shift.name(), sfx(s), R(rd), R(rn), R(rm))
            }
            Op::Movt { rd, imm } => write!(f, "movt {}, #{imm}", R(rd)),
            Op::Adr { rd, target } => write!(f, "adr {}, {target:#x}", R(rd)),
            Op::Mul { s, rd, rn, rm } => {
                write!(f, "mul{} {}, {}, {}", sfx(s), R(rd), R(rn), R(rm))
            }
            Op::Mla { rd, rn, rm, ra } => {
                write!(f, "mla {}, {}, {}, {}", R(rd), R(rn), R(rm), R(ra))
            }
            Op::Mls { rd, rn, rm, ra } => {
                write!(f, "mls {}, {}, {}, {}", R(rd), R(rn), R(rm), R(ra))
            }
            Op::MulHalves {
                rd,
                rn,
                rm,
                ra,
                n_top,
                m_top,
            } => {
                let (x, y) = (if n_top { "t" } else { "b" }, if m_top { "t" } else { "b" });
                match ra {
                    None => write!(f, "smul{x}{y} {}, {}, {}", R(rd), R(rn), R(rm)),
                    Some(ra) => write!(f, "smla{x}{y} {}, {}, {}, {}", R(rd), R(rn), R(rm), R(ra)),
                }
            }
            Op::MulHigh {
                rd,
                rn,
                rm,
                ra,
                sub,
                round,
            } => {
                let r = if round { "r" } else { "" };
                match ra {
                    None => write!(f, "smmul{r} {}, {}, {}", R(rd), R(rn), R(rm)),
                    Some(ra) => write!(
                        f,
                        "smml{}{r} {}, {}, {}, {}",
                        if sub { "s" } else { "a" },
                        R(rd),
                        R(rn),
                        R(rm),
                        R(ra)
                    ),
                }
            }
            Op::Umaal { rdlo, rdhi, rn, rm } => write!(f, "umaal {}, {}, {}, {}", R(rdlo), R(rdhi), R(rn), R(rm)),
            Op::MulLong {
                signed,
                accumulate,
                rdlo,
                rdhi,
                rn,
                rm,
            } => write!(
                f,
                "{}{} {}, {}, {}, {}",
                if signed { "s" } else { "u" },
                if accumulate { "mlal" } else { "mull" },
                R(rdlo),
                R(rdhi),
                R(rn),
                R(rm)
            ),
            Op::Div { signed, rd, rn, rm } => write!(
                f,
                "{}div {}, {}, {}",
                if signed { "s" } else { "u" },
                R(rd),
                R(rn),
                R(rm)
            ),
            Op::Load { rt, size, signed, addr } => {
                let name = match (size, signed) {
                    (1, false) => "ldrb",
                    (1, true) => "ldrsb",
                    (2, false) => "ldrh",
                    (2, true) => "ldrsh",
                    _ => "ldr",
                };
                write!(f, "{name} {}, {addr}", R(rt))
            }
            Op::Store { rt, size, addr } => {
                let name = match size {
                    1 => "strb",
                    2 => "strh",
                    _ => "str",
                };
                write!(f, "{name} {}, {addr}", R(rt))
            }
            Op::LoadDual { rt, rt2, addr } => write!(f, "ldrd {}, {}, {addr}", R(rt), R(rt2)),
            Op::LoadExcl { rt, rn, imm, size } => {
                let sfx = ["", "b", "h", "", ""][size as usize];
                match imm {
                    0 => write!(f, "ldrex{sfx} {}, [{}]", R(rt), R(rn)),
                    _ => write!(f, "ldrex{sfx} {}, [{}, #{imm}]", R(rt), R(rn)),
                }
            }
            Op::StoreExcl { rd, rt, rn, imm, size } => {
                let sfx = ["", "b", "h", "", ""][size as usize];
                match imm {
                    0 => write!(f, "strex{sfx} {}, {}, [{}]", R(rd), R(rt), R(rn)),
                    _ => write!(f, "strex{sfx} {}, {}, [{}, #{imm}]", R(rd), R(rt), R(rn)),
                }
            }
            Op::ClearExcl => write!(f, "clrex"),
            Op::LoadAcq { rt, rn, size, excl } => {
                let sfx = ["", "b", "h", "", ""][size as usize];
                let ex = if excl { "ex" } else { "" };
                write!(f, "lda{ex}{sfx} {}, [{}]", R(rt), R(rn))
            }
            Op::StoreRel { status, rt, rn, size } => {
                let sfx = ["", "b", "h", "", ""][size as usize];
                match status {
                    None => write!(f, "stl{sfx} {}, [{}]", R(rt), R(rn)),
                    Some(rd) => write!(f, "stlex{sfx} {}, {}, [{}]", R(rd), R(rt), R(rn)),
                }
            }
            Op::StoreDual { rt, rt2, addr } => write!(f, "strd {}, {}, {addr}", R(rt), R(rt2)),
            Op::LoadMulti {
                rn,
                regs,
                wback,
                before,
            } => {
                if rn == 13 && wback && !before {
                    write!(f, "pop {}", RegList(regs))
                } else {
                    write!(
                        f,
                        "{} {}{}, {}",
                        if before { "ldmdb" } else { "ldmia" },
                        R(rn),
                        if wback { "!" } else { "" },
                        RegList(regs)
                    )
                }
            }
            Op::StoreMulti {
                rn,
                regs,
                wback,
                before,
            } => {
                if rn == 13 && wback && before {
                    write!(f, "push {}", RegList(regs))
                } else {
                    write!(
                        f,
                        "{} {}{}, {}",
                        if before { "stmdb" } else { "stmia" },
                        R(rn),
                        if wback { "!" } else { "" },
                        RegList(regs)
                    )
                }
            }
            Op::B { cond, target } => write!(f, "b{} {target:#x}", cond.suffix()),
            Op::Bl { target } => write!(f, "bl {target:#x}"),
            Op::Bx { rm } => write!(f, "bx {}", R(rm)),
            Op::Blx { rm } => write!(f, "blx {}", R(rm)),
            Op::Cbz { nonzero, rn, target } => {
                write!(f, "{} {}, {target:#x}", if nonzero { "cbnz" } else { "cbz" }, R(rn))
            }
            Op::TableBranch { rn, rm, half } => {
                if half {
                    write!(f, "tbh [{}, {}, lsl #1]", R(rn), R(rm))
                } else {
                    write!(f, "tbb [{}, {}]", R(rn), R(rm))
                }
            }
            Op::It { cond, mask } => {
                f.write_str("it")?;
                let c0 = cond as u8 & 1;
                let len = 3 - (mask & 15).trailing_zeros().min(3);
                for i in 0..len {
                    let bit = (mask >> (3 - i)) & 1;
                    f.write_str(if bit == c0 { "t" } else { "e" })?;
                }
                write!(f, " {}", if cond == Cond::Al { "al" } else { cond.suffix() })
            }
            Op::Bfi { rd, rn, lsb, width } => {
                write!(f, "bfi {}, {}, #{lsb}, #{width}", R(rd), R(rn))
            }
            Op::Bfc { rd, lsb, width } => write!(f, "bfc {}, #{lsb}, #{width}", R(rd)),
            Op::Bfx {
                signed,
                rd,
                rn,
                lsb,
                width,
            } => write!(
                f,
                "{}bfx {}, {}, #{lsb}, #{width}",
                if signed { "s" } else { "u" },
                R(rd),
                R(rn)
            ),
            Op::Extend {
                signed,
                size,
                rd,
                rn,
                rm,
                rotation,
            } => {
                write!(
                    f,
                    "{}xt{}{} {}, ",
                    if signed { "s" } else { "u" },
                    if rn.is_some() { "a" } else { "" },
                    if size == 1 { "b" } else { "h" },
                    R(rd)
                )?;
                if let Some(rn) = rn {
                    write!(f, "{}, ", R(rn))?;
                }
                write!(f, "{}", R(rm))?;
                if rotation != 0 {
                    write!(f, ", ror #{rotation}")?;
                }
                Ok(())
            }
            Op::Pack {
                top,
                rd,
                rn,
                rm,
                amount,
            } => {
                write!(
                    f,
                    "pkh{} {}, {}, {}",
                    if top { "tb" } else { "bt" },
                    R(rd),
                    R(rn),
                    R(rm)
                )?;
                match (top, amount) {
                    (false, 0) => Ok(()),
                    (false, n) => write!(f, ", lsl #{n}"),
                    (true, 0) => write!(f, ", asr #32"),
                    (true, n) => write!(f, ", asr #{n}"),
                }
            }
            Op::Extend16 {
                signed,
                rd,
                rn,
                rm,
                rotation,
            } => {
                write!(
                    f,
                    "{}xt{}b16 {}, ",
                    if signed { "s" } else { "u" },
                    if rn.is_some() { "a" } else { "" },
                    R(rd)
                )?;
                if let Some(rn) = rn {
                    write!(f, "{}, ", R(rn))?;
                }
                write!(f, "{}", R(rm))?;
                if rotation != 0 {
                    write!(f, ", ror #{rotation}")?;
                }
                Ok(())
            }
            Op::Clz { rd, rm } => write!(f, "clz {}, {}", R(rd), R(rm)),
            Op::Rbit { rd, rm } => write!(f, "rbit {}, {}", R(rd), R(rm)),
            Op::Rev { rd, rm } => write!(f, "rev {}, {}", R(rd), R(rm)),
            Op::Rev16 { rd, rm } => write!(f, "rev16 {}, {}", R(rd), R(rm)),
            Op::Parallel { op, signed, rd, rn, rm } => write!(
                f,
                "{}{} {}, {}, {}",
                if signed { "s" } else { "u" },
                op.name(),
                R(rd),
                R(rn),
                R(rm)
            ),
            Op::ParallelSat { op, signed, rd, rn, rm } => write!(
                f,
                "{}{} {}, {}, {}",
                if signed { "q" } else { "uq" },
                op.name(),
                R(rd),
                R(rn),
                R(rm)
            ),
            Op::QAddSub {
                rd,
                rm,
                rn,
                sub,
                double,
            } => write!(
                f,
                "q{}{} {}, {}, {}",
                if double { "d" } else { "" },
                if sub { "sub" } else { "add" },
                R(rd),
                R(rm),
                R(rn)
            ),
            Op::Sel { rd, rn, rm } => write!(f, "sel {}, {}, {}", R(rd), R(rn), R(rm)),
            Op::Revsh { rd, rm } => write!(f, "revsh {}, {}", R(rd), R(rm)),
            Op::Sat {
                signed,
                rd,
                rn,
                bits,
                shift,
                amount,
            } => {
                write!(f, "{}sat {}, #{bits}, {}", if signed { "s" } else { "u" }, R(rd), R(rn))?;
                if amount != 0 {
                    write!(f, ", {} #{amount}", shift.name())?;
                }
                Ok(())
            }
            Op::Nop => f.write_str("nop"),
            Op::Bkpt(n) => write!(f, "bkpt {n:#06x}"),
            Op::Svc(n) => write!(f, "svc {n}"),
            Op::Udf => f.write_str("udf"),
            Op::Sys(op) => match op {
                SysOp::Mrs { rd, sysm } => match sysm_name(sysm) {
                    Some(n) => write!(f, "mrs {}, {}", R(rd), n.to_uppercase()),
                    None => write!(f, "mrs {}, sysm{sysm}", R(rd)),
                },
                SysOp::Msr { rn, sysm } => match sysm_name(sysm) {
                    Some(n) => write!(f, "msr {}, {}", n.to_uppercase(), R(rn)),
                    None => write!(f, "msr sysm{sysm}, {}", R(rn)),
                },
                SysOp::Blxns { rm } => write!(f, "blxns {}", R(rm)),
                SysOp::Vlsm { rn, load } => write!(f, "{} {}", if load { "vlldm" } else { "vlstm" }, R(rn)),
                SysOp::MsrApsr { rn } => write!(f, "msr APSR_nzcvq, {}", R(rn)),
                SysOp::Dsb(o) | SysOp::Dmb(o) | SysOp::Isb(o) => {
                    let name = op.event_name().unwrap_or_default();
                    // As objdump spells the option.
                    let opt = match o {
                        15 => "sy",
                        14 => "st",
                        13 => "ld",
                        11 => "ish",
                        10 => "ishst",
                        9 => "ishld",
                        7 => "nsh",
                        6 => "nshst",
                        5 => "nshld",
                        3 => "osh",
                        2 => "oshst",
                        1 => "oshld",
                        _ => return write!(f, "{name} #{o}"),
                    };
                    if matches!(op, SysOp::Isb(_)) && o != 15 {
                        return write!(f, "{name} #{o}");
                    }
                    write!(f, "{name} {opt}")
                }
                other => f.write_str(&other.event_name().unwrap_or_default()),
            },
            Op::Vfp(v) => v.fmt(f),
            Op::Unsupported(raw) => write!(f, ".unsupported {raw:#x}"),
        }
    }
}

impl fmt::Display for Insn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.op.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decode from halfwords (as printed by objdump).
    fn d(hws: &[u16], pc: u32, in_it: bool) -> Insn {
        let bytes: Vec<u8> = hws.iter().flat_map(|h| h.to_le_bytes()).collect();
        decode(&bytes, pc, in_it).expect("enough bytes")
    }

    fn text(hws: &[u16], pc: u32) -> String {
        d(hws, pc, false).to_string()
    }

    #[test]
    fn cond_roundtrip() {
        for b in 0..14u8 {
            let c = Cond::from_bits(b);
            assert_eq!(c as u8, b);
            assert_eq!(c.invert() as u8, b ^ 1);
            assert_eq!(c.invert().invert(), c);
        }
        assert_eq!(Cond::from_bits(14), Cond::Al);
        assert_eq!(Cond::from_bits(15), Cond::Al);
        assert_eq!(Cond::Al.invert(), Cond::Al);
    }

    #[test]
    fn short_input() {
        assert_eq!(decode(&[], 0, false), None);
        assert_eq!(decode(&[0x00], 0, false), None);
        assert_eq!(decode(&[0x4f, 0xf0], 0, false), None);
        assert_eq!(decode(&[0x4f, 0xf0, 0xab], 0, false), None);
        assert_eq!(decode(&[0x70, 0x47], 0, false).unwrap().len, 2);
        assert_eq!(decode(&[0x70, 0x47, 0xff], 0, false).unwrap().op, Op::Bx { rm: 14 });
    }

    #[test]
    fn modified_immediates() {
        assert_eq!(thumb_expand_imm(0x0ab), (0xab, None));
        assert_eq!(thumb_expand_imm(0x1ab), (0x00ab_00ab, None));
        assert_eq!(thumb_expand_imm(0x2ab), (0xab00_ab00, None));
        assert_eq!(thumb_expand_imm(0x3ab), (0xabab_abab, None));
        assert_eq!(thumb_expand_imm(0x47f), (0xff00_0000, Some(true)));
        assert_eq!(thumb_expand_imm(0x4ff), (0x7f80_0000, Some(false)));
        assert_eq!(thumb_expand_imm(0xfff), (0x0000_01fe, Some(false)));
        // mov.w r6, #0x7f800000
        assert_eq!(
            d(&[0xf04f, 0x46ff], 0, false).op,
            Op::Dp {
                op: DpOp::Mov,
                s: false,
                rd: Some(6),
                rn: None,
                src: Operand::Imm {
                    value: 0x7f80_0000,
                    carry: Some(false)
                }
            }
        );
        // ands.w r0, r1, #0xf0000000
        assert_eq!(
            d(&[0xf011, 0x4070], 0, false).op,
            Op::Dp {
                op: DpOp::And,
                s: true,
                rd: Some(0),
                rn: Some(1),
                src: Operand::Imm {
                    value: 0xf000_0000,
                    carry: Some(true)
                }
            }
        );
        // sub.w r0, r1, #0x4000: arithmetic never carries a carry-out hint
        assert_eq!(
            d(&[0xf5a1, 0x4080], 0, false).op,
            Op::Dp {
                op: DpOp::Sub,
                s: false,
                rd: Some(0),
                rn: Some(1),
                src: Operand::Imm {
                    value: 0x4000,
                    carry: None
                }
            }
        );
        // cmn.w r1, #0x7f0
        assert_eq!(
            d(&[0xf511, 0x6ffe], 0, false).op,
            Op::Dp {
                op: DpOp::Add,
                s: true,
                rd: None,
                rn: Some(1),
                src: Operand::Imm {
                    value: 0x7f0,
                    carry: None
                }
            }
        );
    }

    #[test]
    fn flags_depend_on_it_state() {
        // adds r0, r1, r2 / add r0, r1, r2 inside IT
        let dp = |s| Op::Dp {
            op: DpOp::Add,
            s,
            rd: Some(0),
            rn: Some(1),
            src: reg_op(2),
        };
        assert_eq!(d(&[0x1888], 0, false).op, dp(true));
        assert_eq!(d(&[0x1888], 0, true).op, dp(false));
        // lsrs r0, r1, #1
        let sh = |s| Op::Dp {
            op: DpOp::Mov,
            s,
            rd: Some(0),
            rn: None,
            src: Operand::Reg {
                rm: 1,
                shift: Shift::Lsr,
                amount: 1,
            },
        };
        assert_eq!(d(&[0x0848], 0, false).op, sh(true));
        assert_eq!(d(&[0x0848], 0, true).op, sh(false));
        // movs r1, r2 is LSL #0
        assert_eq!(
            d(&[0x0011], 0, false).op,
            Op::Dp {
                op: DpOp::Mov,
                s: true,
                rd: Some(1),
                rn: None,
                src: reg_op(2)
            }
        );
        // add r0, pc / add sp, #508 / cmp never depend on IT
        for in_it in [false, true] {
            assert_eq!(
                d(&[0x4478], 0, in_it).op,
                Op::Dp {
                    op: DpOp::Add,
                    s: false,
                    rd: Some(0),
                    rn: Some(0),
                    src: reg_op(15)
                }
            );
            assert_eq!(
                d(&[0xb07f], 0, in_it).op,
                Op::Dp {
                    op: DpOp::Add,
                    s: false,
                    rd: Some(13),
                    rn: Some(13),
                    src: imm_op(508)
                }
            );
            assert_eq!(
                d(&[0x2805], 0, in_it).op,
                Op::Dp {
                    op: DpOp::Sub,
                    s: true,
                    rd: None,
                    rn: Some(0),
                    src: imm_op(5)
                }
            );
        }
        // negs r0, r1
        assert_eq!(
            d(&[0x4248], 0, false).op,
            Op::Dp {
                op: DpOp::Rsb,
                s: true,
                rd: Some(0),
                rn: Some(1),
                src: imm_op(0)
            }
        );
    }

    #[test]
    fn wide_data_processing() {
        assert_eq!(text(&[0xf601, 0x70ff], 0), "add r0, r1, #4095");
        assert_eq!(text(&[0xf6a1, 0x0001], 0), "sub r0, r1, #2049");
        assert_eq!(d(&[0xf6ca, 0x30cd], 0, false).op, Op::Movt { rd: 0, imm: 0xabcd });
        assert_eq!(text(&[0xeb18, 0x0f02], 0), "cmn r8, r2");
        // mov.w r0, r1, asr #32
        assert_eq!(
            d(&[0xea4f, 0x0021], 0, false).op,
            Op::Dp {
                op: DpOp::Mov,
                s: false,
                rd: Some(0),
                rn: None,
                src: Operand::Reg {
                    rm: 1,
                    shift: Shift::Asr,
                    amount: 32
                }
            }
        );
        assert_eq!(
            d(&[0xfa41, 0xf002], 0, false).op,
            Op::ShiftReg {
                shift: Shift::Asr,
                s: false,
                rd: 0,
                rn: 1,
                rm: 2
            }
        );
        assert_eq!(text(&[0xfb01, 0x3012], 0), "mls r0, r1, r2, r3");
        assert_eq!(text(&[0xfbe2, 0x0103], 0), "umlal r0, r1, r2, r3");
        assert_eq!(text(&[0xfbe2, 0x0163], 0), "umaal r0, r1, r2, r3");
        for h in [0x0063, 0x0f63, 0x016d] {
            assert!(decode32_mul(0xfbe2, h).is_none());
        }
        assert_eq!(text(&[0xfb91, 0xf0f2], 0), "sdiv r0, r1, r2");
        assert_eq!(text(&[0xfb13, 0xf301], 0), "smulbb r3, r3, r1");
        assert_eq!(text(&[0xfb12, 0xf031], 0), "smultt r0, r2, r1");
        assert_eq!(text(&[0xfb13, 0x2301], 0), "smlabb r3, r3, r1, r2");
        assert_eq!(text(&[0xf3c1, 0x0000], 0), "ubfx r0, r1, #0, #1");
        assert_eq!(text(&[0xf36f, 0x001f], 0), "bfc r0, #0, #32");
        assert_eq!(text(&[0xf301, 0x0000], 0), "ssat r0, #1, r1");
        assert_eq!(text(&[0xfa80, 0xf051], 0), "uqadd8 r0, r0, r1");
        assert_eq!(text(&[0xfa90, 0xf051], 0), "uqadd16 r0, r0, r1");
        assert_eq!(text(&[0xfaa1, 0xf012], 0), "qasx r0, r1, r2");
        assert_eq!(text(&[0xfad1, 0xf012], 0), "qsub16 r0, r1, r2");
        assert_eq!(text(&[0xfa82, 0xf081], 0), "qadd r0, r1, r2");
        assert_eq!(text(&[0xfa82, 0xf091], 0), "qdadd r0, r1, r2");
        assert_eq!(text(&[0xfa82, 0xf0a1], 0), "qsub r0, r1, r2");
        assert_eq!(text(&[0xfa82, 0xf0b1], 0), "qdsub r0, r1, r2");
        assert_eq!(text(&[0xfa51, 0xf0a2], 0), "uxtab r0, r1, r2, ror #16");
    }

    #[test]
    fn memory() {
        assert_eq!(text(&[0x6808], 0), "ldr r0, [r1]");
        assert_eq!(text(&[0x5888], 0), "ldr r0, [r1, r2]");
        assert_eq!(text(&[0xf8c1, 0x0fff], 0), "str r0, [r1, #4095]");
        assert_eq!(
            d(&[0xf84d, 0xed04], 0, false).op,
            Op::Store {
                rt: 14,
                size: 4,
                addr: Addr::Base {
                    rn: 13,
                    offset: Offset::Imm(-4),
                    index: true,
                    wback: true
                }
            }
        );
        assert_eq!(
            d(&[0xf9b1, 0x0006], 0, false).op,
            Op::Load {
                rt: 0,
                size: 2,
                signed: true,
                addr: base_imm(1, 6)
            }
        );
        assert_eq!(text(&[0xe952, 0x01ff], 0), "ldrd r0, r1, [r2, #-1020]");
        assert_eq!(text(&[0xe942, 0x0101], 0), "strd r0, r1, [r2, #-4]");
        // ldrd r0, r1, [pc, #24] at 0x3e0 -> 0x3fc
        assert_eq!(
            d(&[0xe9df, 0x0106], 0x3e0, false).op,
            Op::LoadDual {
                rt: 0,
                rt2: 1,
                addr: Addr::Lit(0x3fc)
            }
        );
        // adr r1, 0x404 at 0x3f8; ldr r3, [pc, #16] at 0x8002 -> 0x8014 (Align(pc+4, 4))
        assert_eq!(d(&[0xa102], 0x3f8, false).op, Op::Adr { rd: 1, target: 0x404 });
        assert_eq!(
            d(&[0x4b04], 0x8002, false).op,
            Op::Load {
                rt: 3,
                size: 4,
                signed: false,
                addr: Addr::Lit(0x8014)
            }
        );
        assert_eq!(text(&[0xb401], 0), "push {r0}");
        assert_eq!(
            d(&[0xb5f0], 0, false).op,
            Op::StoreMulti {
                rn: 13,
                regs: 0x40f0,
                wback: true,
                before: true
            }
        );
        assert_eq!(
            d(&[0xbdf0], 0, false).op,
            Op::LoadMulti {
                rn: 13,
                regs: 0x80f0,
                wback: true,
                before: false
            }
        );
        assert_eq!(text(&[0xc80e], 0), "ldmia r0!, {r1, r2, r3}");
        // ldmia r0, {r0, r1}: no writeback when rn is in the list
        assert_eq!(text(&[0xc803], 0), "ldmia r0, {r0, r1}");
    }

    /// The 32-bit loads and stores of several registers: those the architecture defines are
    /// read, and an UNPREDICTABLE one is no instruction (the binary has no meaning there).
    #[test]
    fn wide_multiple_register_transfers() {
        let op = |hw1: u16, hw2: u16| d(&[hw1, hw2], 0, false).op;
        assert_eq!(
            op(0xe890, 0x4010),
            Op::LoadMulti {
                rn: 0,
                regs: 0x4010,
                wback: false,
                before: false
            }
        );
        assert_eq!(
            op(0xe8bd, 0x8010),
            Op::LoadMulti {
                rn: 13,
                regs: 0x8010,
                wback: true,
                before: false
            }
        );
        assert_eq!(
            op(0xe92d, 0x4010),
            Op::StoreMulti {
                rn: 13,
                regs: 0x4010,
                wback: true,
                before: true
            }
        );
        // (the base loaded without being written back is defined)
        assert!(matches!(op(0xe890, 0x0011), Op::LoadMulti { .. }));
        for (hw1, hw2, what) in [
            (0xe890, 0x0010, "ldmia.w r0, {r4}"),
            (0xe880, 0x0010, "stmia.w r0, {r4}"),
            (0xe910, 0x0010, "ldmdb r0, {r4}"),
            (0xe92d, 0x0010, "stmdb sp!, {r4}"),
            (0xe8bd, 0x0010, "ldmia.w sp!, {r4}"),
            (0xe890, 0xc010, "ldmia.w r0, {r4, lr, pc}"),
            (0xe8bd, 0xc000, "ldmia.w sp!, {lr, pc}"),
            (0xe8b0, 0x0011, "ldmia.w r0!, {r0, r4}"),
            (0xe8a0, 0x0011, "stmia.w r0!, {r0, r4}"),
            (0xe890, 0x2010, "ldmia.w r0, {r4, sp}"),
            (0xe880, 0x8010, "stmia.w r0, {r4, pc}"),
            (0xe89f, 0x0030, "ldmia.w pc, {r4, r5}"),
        ] {
            let word = u32::from(hw1) << 16 | u32::from(hw2);
            assert_eq!(op(hw1, hw2), Op::Unsupported(word), "{what}");
        }
    }

    #[test]
    fn branches() {
        assert_eq!(
            d(&[0xf7ff, 0xbffc], 0x460, false).op,
            Op::B {
                cond: Cond::Al,
                target: 0x45c
            }
        );
        assert_eq!(
            d(&[0xd0fa], 0x464, false).op,
            Op::B {
                cond: Cond::Eq,
                target: 0x45c
            }
        );
        assert_eq!(
            d(&[0xf47f, 0xaff9], 0x466, false).op,
            Op::B {
                cond: Cond::Ne,
                target: 0x45c
            }
        );
        assert_eq!(d(&[0xf7ff, 0xfff7], 0x46a, false).op, Op::Bl { target: 0x45c });
        assert_eq!(d(&[0xf7fe, 0xfd9d], 0x191e, false).op, Op::Bl { target: 0x45c });
        assert_eq!(
            d(&[0xb130], 0x4a0, false).op,
            Op::Cbz {
                nonzero: false,
                rn: 0,
                target: 0x4b0
            }
        );
        assert_eq!(
            d(&[0xe8d0, 0xf011], 0, false).op,
            Op::TableBranch {
                rn: 0,
                rm: 1,
                half: true
            }
        );
        assert_eq!(
            d(&[0xbf35], 0, false).op,
            Op::It {
                cond: Cond::Cc,
                mask: 5
            }
        );
        assert_eq!(text(&[0xbf35], 0), "itete cc");
        assert_eq!(d(&[0x4770], 0, false).op, Op::Bx { rm: 14 });
        assert_eq!(d(&[0x4798], 0, false).op, Op::Blx { rm: 3 });
        // blx <label> switches to ARM state: not modelled
        assert_eq!(
            d(&[0xf000, 0xe800], 0, false),
            Insn {
                len: 4,
                op: Op::Unsupported(0xf000_e800)
            }
        );
    }

    /// ARMv8-M load-acquire / store-release and the stack limit registers, as GNU as encodes
    /// them (`-mcpu=cortex-m33`).
    #[test]
    fn acquire_release() {
        let cases: [([u16; 2], &str); 16] = [
            ([0xe8d1, 0x0faf], "lda r0, [r1]"),
            ([0xe8d3, 0x2f8f], "ldab r2, [r3]"),
            ([0xe8d5, 0x4f9f], "ldah r4, [r5]"),
            ([0xe8d7, 0x6fef], "ldaex r6, [r7]"),
            ([0xe8d6, 0x3fcf], "ldaexb r3, [r6]"),
            ([0xe8d9, 0x8fdf], "ldaexh r8, [r9]"),
            ([0xe8c1, 0x0faf], "stl r0, [r1]"),
            ([0xe8c3, 0x2f8f], "stlb r2, [r3]"),
            ([0xe8c5, 0x4f9f], "stlh r4, [r5]"),
            ([0xe8c3, 0x2fe1], "stlex r1, r2, [r3]"),
            ([0xe8c6, 0x5fc4], "stlexb r4, r5, [r6]"),
            ([0xe8c2, 0x1fdc], "stlexh r12, r1, [r2]"),
            ([0xf383, 0x880a], "msr MSPLIM, r3"),
            ([0xf380, 0x880b], "msr PSPLIM, r0"),
            ([0xf3ef, 0x810a], "mrs r1, MSPLIM"),
            ([0xf3ef, 0x820b], "mrs r2, PSPLIM"),
        ];
        for (hw, want) in cases {
            assert_eq!(text(&hw, 0), want, "{hw:04x?}");
        }
        assert_eq!(
            d(&[0xe8d6, 0x3fcf], 0, false).op,
            Op::LoadAcq {
                rt: 3,
                rn: 6,
                size: 1,
                excl: true
            }
        );
        assert_eq!(
            d(&[0xe8c3, 0x2fe1], 0, false).op,
            Op::StoreRel {
                status: Some(1),
                rt: 2,
                rn: 3,
                size: 4
            }
        );
        // Unallocated forms: the fixed fields not all ones, a status register that is the
        // base or the value, the PC as base.
        for hw in [
            [0xe8d1, 0x0eaf],
            [0xe8d1, 0x0fae],
            [0xe8c1, 0x0fa0],
            [0xe8c3, 0x2fe3],
            [0xe8c3, 0x2fe2],
            [0xe8df, 0x0faf],
        ] {
            assert!(matches!(d(&hw, 0, false).op, Op::Unsupported(_)), "{hw:04x?}");
        }
    }

    #[test]
    fn misc() {
        assert_eq!(d(&[0xbf00], 0, false).op, Op::Nop);
        assert_eq!(d(&[0xf3af, 0x8000], 0, false).op, Op::Nop);
        assert_eq!(d(&[0xbeab], 0, false).op, Op::Bkpt(0xab));
        assert_eq!(d(&[0xdf01], 0, false).op, Op::Svc(1));
        assert_eq!(d(&[0xde00], 0, false).op, Op::Udf);
        assert_eq!(d(&[0xf7f0, 0xa000], 0, false).op, Op::Udf);
        assert_eq!(
            d(&[0xb672], 0, false).op,
            Op::Sys(SysOp::Cps {
                enable: false,
                i: true,
                f: false
            })
        );
        assert_eq!(
            d(&[0xb661], 0, false).op,
            Op::Sys(SysOp::Cps {
                enable: true,
                i: false,
                f: true
            })
        );
        assert_eq!(d(&[0xb670], 0, false).op, Op::Unsupported(0xb670)); // cpsid with no flag
        assert_eq!(d(&[0xbf30], 0, false).op, Op::Sys(SysOp::Wfi));
        assert_eq!(d(&[0xbf20], 0, false).op, Op::Sys(SysOp::Wfe));
        assert_eq!(d(&[0xbf40], 0, false).op, Op::Sys(SysOp::Sev));
        assert_eq!(d(&[0xf3bf, 0x8f4f], 0, false).op, Op::Sys(SysOp::Dsb(15)));
        assert_eq!(d(&[0xf3bf, 0x8f5b], 0, false).op, Op::Sys(SysOp::Dmb(11))); // dmb ish
        assert_eq!(d(&[0xf3bf, 0x8f6f], 0, false).op, Op::Sys(SysOp::Isb(15)));
        assert_eq!(d(&[0xf3bf, 0x8f2f], 0, false).op, Op::ClearExcl); // clrex
        // ldrex r0, [r3]; ldrex r1, [r2, #8]; strex r2, r1, [r3]; ldrexb r1, [r3];
        // strexb r0, r2, [r3]; ldrexh r4, [r5]; strexh ip, r1, [r2]
        let ex = |hw: [u16; 2]| d(&hw, 0, false).op;
        assert_eq!(
            ex([0xe853, 0x0f00]),
            Op::LoadExcl {
                rt: 0,
                rn: 3,
                imm: 0,
                size: 4
            }
        );
        assert_eq!(
            ex([0xe852, 0x1f02]),
            Op::LoadExcl {
                rt: 1,
                rn: 2,
                imm: 8,
                size: 4
            }
        );
        assert_eq!(
            ex([0xe843, 0x1200]),
            Op::StoreExcl {
                rd: 2,
                rt: 1,
                rn: 3,
                imm: 0,
                size: 4
            }
        );
        assert_eq!(
            ex([0xe8d3, 0x1f4f]),
            Op::LoadExcl {
                rt: 1,
                rn: 3,
                imm: 0,
                size: 1
            }
        );
        assert_eq!(
            ex([0xe8c3, 0x2f40]),
            Op::StoreExcl {
                rd: 0,
                rt: 2,
                rn: 3,
                imm: 0,
                size: 1
            }
        );
        assert_eq!(
            ex([0xe8d5, 0x4f5f]),
            Op::LoadExcl {
                rt: 4,
                rn: 5,
                imm: 0,
                size: 2
            }
        );
        assert_eq!(
            ex([0xe8c2, 0x1f5c]),
            Op::StoreExcl {
                rd: 12,
                rt: 1,
                rn: 2,
                imm: 0,
                size: 2
            }
        );
        // (tbb [r0, r1] is still a table branch)
        assert!(matches!(ex([0xe8d0, 0xf001]), Op::TableBranch { .. }));
        assert_eq!(
            d(&[0xf3ef, 0x8010], 0, false).op,
            Op::Sys(SysOp::Mrs { rd: 0, sysm: 16 })
        );
        assert_eq!(
            d(&[0xf383, 0x8810], 0, false).op,
            Op::Sys(SysOp::Msr { rn: 3, sysm: 16 })
        );
        assert_eq!(
            d(&[0xf383, 0x8811], 0, false).op,
            Op::Sys(SysOp::Msr { rn: 3, sysm: 17 })
        );
        assert_eq!(d(&[0xee07, 0x0a90], 0, false).len, 4); // vmov
    }

    /// Every 16-bit encoding and a large sample of 32-bit ones decode (and print) without panicking,
    /// with the length determined by the first halfword only.
    #[test]
    fn never_panics() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for hw1 in 0..=0xffffu32 {
            let wide = hw1 >> 11 >= 0b11101;
            let rounds = if wide { 64 } else { 1 };
            for _ in 0..rounds {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let hw2 = (seed >> 24) as u16;
                let pc = (seed as u32) & !1;
                for in_it in [false, true] {
                    let insn = d(&[hw1 as u16, hw2], pc, in_it);
                    assert_eq!(insn.len, if wide { 4 } else { 2 });
                    assert!(!insn.to_string().is_empty());
                    match insn.op {
                        Op::B { target, .. } | Op::Bl { target } | Op::Cbz { target, .. } => {
                            assert_eq!(target & 1, 0)
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}
