//! Which instructions the core a binary runs on has.
//!
//! The decoder knows one instruction set, ARMv7-M / ARMv8-M Mainline with the DSP extension
//! and a floating-point unit.  A smaller core does not have all of it: ARMv6-M has no Thumb-2
//! (only BL, MRS, MSR and the barriers are 32-bit there, and CBZ, CBNZ and IT are missing),
//! ARMv8-M Baseline adds only a few instructions to that, the DSP extension is optional on
//! ARMv8-M Mainline and absent from ARMv7-M, and the floating-point unit is optional
//! everywhere it exists at all.  On the real core an instruction it lacks raises a UsageFault
//! (UNDEFINSTR, or NOCP for the floating-point unit) or, on ARMv6-M, a HardFault: the executor
//! treats it as a trap, like a UDF.
//!
//! The [`Profile`] comes from the ELF build attributes (`Tag_CPU_arch`, `Tag_CPU_arch_profile`,
//! `Tag_DSP_extension`, `Tag_FP_arch`, `Tag_ABI_HardFP_use`) or from the command line (`--cpu`,
//! `--fpu`).  Without either, the core is unknown: the instructions every Cortex-M core has
//! (ARMv6-M) execute, and any other makes the function `UNSUPPORTED`, since whether it traps
//! is not known.

use std::fmt;

/// An M-profile architecture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Arch {
    /// ARMv6-M: Cortex-M0, M0+, M1.
    V6M,
    /// ARMv8-M Baseline: Cortex-M23.
    V8MBase,
    /// ARMv7-M: Cortex-M3.
    V7M,
    /// ARMv7E-M (ARMv7-M with the DSP extension): Cortex-M4, M7.
    V7EM,
    /// ARMv8-M Mainline: Cortex-M33, M35P (the DSP extension is optional).
    V8MMain,
}

impl Arch {
    /// Has the Thumb-2 instruction set (ARMv7-M and ARMv8-M Mainline).
    pub fn mainline(self) -> bool {
        matches!(self, Arch::V7M | Arch::V7EM | Arch::V8MMain)
    }

    pub fn name(self) -> &'static str {
        match self {
            Arch::V6M => "ARMv6-M",
            Arch::V8MBase => "ARMv8-M Baseline",
            Arch::V7M => "ARMv7-M",
            Arch::V7EM => "ARMv7E-M",
            Arch::V8MMain => "ARMv8-M Mainline",
        }
    }
}

/// The floating-point unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fpu {
    /// Not known (no build attributes, no `--fpu`).
    Unknown,
    /// No unit, or one that is not enabled: every floating-point instruction faults (NOCP).
    Absent,
    /// A unit with single precision, double precision if `double`, and the ARMv8 additions
    /// (VSEL, VMAXNM, VRINT, directed conversions) if `v8` (FPv5).
    Present { double: bool, v8: bool },
}

/// A Cortex-M core, where it is known exactly: the architecture alone does not say whether an
/// ARMv7E-M core is a Cortex-M4 or an M7 (they time instructions differently), and GCC records
/// only the architecture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Core {
    M0,
    M0Plus,
    M1,
    M3,
    M4,
    M7,
    M23,
    M33,
    M35P,
}

impl Core {
    /// A `-mcpu` / `Tag_CPU_name` name: `cortex-m4`, `Cortex-M0+`, ...
    pub fn from_name(s: &str) -> Option<Core> {
        let s = s.to_ascii_lowercase();
        Some(match s.split('+').next().unwrap_or("") {
            "cortex-m0" if !s.contains('+') => Core::M0,
            "cortex-m0" | "cortex-m0plus" => Core::M0Plus,
            "cortex-m1" => Core::M1,
            "cortex-m3" => Core::M3,
            "cortex-m4" => Core::M4,
            "cortex-m7" => Core::M7,
            "cortex-m23" => Core::M23,
            "cortex-m33" => Core::M33,
            "cortex-m35p" => Core::M35P,
            _ => return None,
        })
    }

    pub fn arch(self) -> Arch {
        match self {
            Core::M0 | Core::M0Plus | Core::M1 => Arch::V6M,
            Core::M3 => Arch::V7M,
            Core::M4 | Core::M7 => Arch::V7EM,
            Core::M23 => Arch::V8MBase,
            Core::M33 | Core::M35P => Arch::V8MMain,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Core::M0 => "Cortex-M0",
            Core::M0Plus => "Cortex-M0+",
            Core::M1 => "Cortex-M1",
            Core::M3 => "Cortex-M3",
            Core::M4 => "Cortex-M4",
            Core::M7 => "Cortex-M7",
            Core::M23 => "Cortex-M23",
            Core::M33 => "Cortex-M33",
            Core::M35P => "Cortex-M35P",
        }
    }
}

/// The instructions a core has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Profile {
    /// `None`: not known.
    pub arch: Option<Arch>,
    /// The core itself, when the build attributes (clang records it) or `--cpu` name it.
    pub core: Option<Core>,
    /// The DSP extension.
    pub dsp: bool,
    pub fpu: Fpu,
    /// On a Mainline core, the build attributes (`Tag_CPU_unaligned_access` 1)
    /// or a raw image's `--unalign-trp-clear` declaration allow unaligned
    /// LDR, LDRH, STR or STRH accesses (CCR.UNALIGN_TRP clear).
    /// Otherwise such an access may fault (see `thumb::exec::Machine::align_fault`).
    pub unaligned: bool,
    /// Where the description comes from, for messages: "build attributes", "--cpu", ...
    pub source: &'static str,
}

impl Default for Profile {
    fn default() -> Profile {
        Profile::UNKNOWN
    }
}

/// What an instruction needs from the core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Need {
    /// Every M-profile core (ARMv6-M).
    V6M,
    /// ARMv8-M Baseline or Mainline, or ARMv7-M (CBZ, MOVW, B.W, SDIV, the exclusives, ...).
    V8MBase,
    /// Thumb-2: ARMv7-M or ARMv8-M Mainline.
    Main,
    /// The DSP extension.
    Dsp,
    /// The floating-point unit (coprocessors 10 and 11).
    Fp,
    /// ARMv8-M, Baseline or Mainline (not ARMv7-M): load-acquire / store-release, the stack
    /// limit registers. Last, so that the variants before it
    /// keep the discriminants they had before it was added.
    V8M,
}

impl Need {
    fn what(self) -> &'static str {
        match self {
            Need::V6M => "any M-profile core",
            Need::V8MBase => "ARMv7-M or ARMv8-M",
            Need::V8M => "ARMv8-M",
            Need::Main => "ARMv7-M or ARMv8-M Mainline (Thumb-2)",
            Need::Dsp => "the DSP extension",
            Need::Fp => "a floating-point unit",
        }
    }
}

impl Profile {
    /// Nothing is known about the core.
    pub const UNKNOWN: Profile = Profile {
        arch: None,
        core: None,
        dsp: false,
        fpu: Fpu::Unknown,
        unaligned: false,
        source: "no build attributes: give --cpu",
    };

    /// Every instruction the decoder knows: ARMv8-M Mainline with the DSP extension and a
    /// double-precision FPv5 unit, which makes unaligned accesses.  For tests and tools that
    /// run code on no particular core; a verification runs on the image's profile.
    pub const ANY: Profile = Profile {
        arch: Some(Arch::V8MMain),
        core: None,
        dsp: true,
        fpu: Fpu::Present { double: true, v8: true },
        unaligned: true,
        source: "any core",
    };

    /// The core described by the `aeabi` build attributes (raw `.ARM.attributes`).
    pub fn from_attributes(raw: &[u8]) -> Profile {
        let attr = |tag| crate::image::aeabi_attribute(raw, tag);
        // Tag_CPU_arch_profile: 'M'.  A file that records another profile (or none, for
        // ARMv7) is not code for a Cortex-M core.
        let m_profile = attr(7) == Some(u32::from(b'M'));
        let arch = match attr(6) {
            Some(11 | 12) => Some(Arch::V6M),
            Some(10) if m_profile => Some(Arch::V7M),
            Some(13) => Some(Arch::V7EM),
            Some(16) => Some(Arch::V8MBase),
            Some(17) => Some(Arch::V8MMain),
            // ARMv8.1-M (Cortex-M55, M85) adds instructions the decoder does not know.
            _ => None,
        };
        let Some(arch) = arch else {
            return Profile {
                source: "the build attributes record no Cortex-M architecture: give --cpu",
                ..Profile::UNKNOWN
            };
        };
        let dsp = arch == Arch::V7EM || arch == Arch::V8MMain && attr(46) == Some(1);
        // Tag_FP_arch: 0 or absent = none; 1-6 VFPv1-VFPv4; 7, 8 ARMv8 (FPv5).
        // Tag_ABI_HardFP_use 1: single precision only.
        let fpu = match attr(10) {
            Some(fp @ 1..) if arch.mainline() => Fpu::Present {
                double: attr(27) != Some(1),
                v8: fp >= 7,
            },
            _ => Fpu::Absent,
        };
        // Tag_CPU_name: clang records the core, GCC only the architecture ("7E-M").
        let core = crate::detect::build_attributes(raw)
            .into_iter()
            .find(|a| a.0 == "Tag_CPU_name")
            .and_then(|a| Core::from_name(&a.1))
            .filter(|c| c.arch() == arch);
        // Tag_CPU_unaligned_access: 1 = v6-style unaligned accesses.
        let unaligned = arch.mainline() && attr(34) == Some(1);
        Profile {
            arch: Some(arch),
            core,
            dsp,
            fpu,
            unaligned,
            source: "build attributes",
        }
    }

    /// The core a `--cpu` value names: a GCC `-mcpu` name (`cortex-m4`, `cortex-m33+nodsp`)
    /// or a `-march` name (`armv7e-m`, `armv8-m.main+dsp`).  A core whose floating-point unit
    /// is optional has an `Unknown` one, unless `+nofp` says it has none; see
    /// [`Profile::with_fpu`].
    pub fn from_cpu(name: &str) -> Result<Profile, String> {
        let lower = name.to_ascii_lowercase();
        let (base, exts) = match lower.split_once('+') {
            Some((b, e)) => (b, e.split('+').collect::<Vec<_>>()),
            None => (lower.as_str(), Vec::new()),
        };
        let (arch, mut dsp) = match base {
            "cortex-m0" | "cortex-m0plus" | "cortex-m1" | "armv6-m" | "armv6s-m" | "armv6m" => (Arch::V6M, false),
            "cortex-m23" | "armv8-m.base" | "armv8m.base" => (Arch::V8MBase, false),
            "cortex-m3" | "armv7-m" | "armv7m" => (Arch::V7M, false),
            "cortex-m4" | "cortex-m7" | "armv7e-m" | "armv7em" => (Arch::V7EM, true),
            "cortex-m33" | "cortex-m35p" => (Arch::V8MMain, true),
            "armv8-m.main" | "armv8m.main" => (Arch::V8MMain, false),
            _ => {
                return Err(format!(
                    "unknown --cpu {name}: expected cortex-m0, cortex-m0plus, cortex-m1, cortex-m3, cortex-m4, \
                     cortex-m7, cortex-m23, cortex-m33, cortex-m35p (+nodsp), or armv6-m, armv7-m, armv7e-m, \
                     armv8-m.base, armv8-m.main (+dsp)"
                ));
            }
        };
        // Cortex-M3 and the Baseline cores have no floating-point unit; on the others it is
        // optional.
        let mut fpu = if arch.mainline() && arch != Arch::V7M {
            Fpu::Unknown
        } else {
            Fpu::Absent
        };
        for e in exts {
            match e {
                "nodsp" if arch == Arch::V8MMain => dsp = false,
                "dsp" if arch == Arch::V8MMain => dsp = true,
                "nofp" => fpu = Fpu::Absent,
                _ => return Err(format!("--cpu {name}: unknown or inapplicable extension +{e}")),
            }
        }
        Ok(Profile {
            arch: Some(arch),
            core: Core::from_name(&lower),
            dsp,
            fpu,
            unaligned: false,
            source: "--cpu",
        })
    }

    /// This profile with the unit a `--fpu` value names (GCC `-mfpu` spelling).
    pub fn with_fpu(mut self, name: &str) -> Result<Profile, String> {
        self.fpu = match name.to_ascii_lowercase().as_str() {
            "none" | "softvfp" => Fpu::Absent,
            "fpv4-sp-d16" | "vfpv4-sp-d16" => Fpu::Present {
                double: false,
                v8: false,
            },
            "fpv5-sp-d16" => Fpu::Present {
                double: false,
                v8: true,
            },
            "fpv5-d16" => Fpu::Present { double: true, v8: true },
            _ => {
                return Err(format!(
                    "unknown --fpu {name}: expected none, fpv4-sp-d16, fpv5-sp-d16 or fpv5-d16"
                ));
            }
        };
        if matches!(self.fpu, Fpu::Present { .. }) && self.arch.is_some_and(|a| !a.mainline()) {
            return Err(format!(
                "--fpu {name}: {} has no floating-point unit",
                self.arch.map_or("", Arch::name)
            ));
        }
        self.source = match self.source {
            "build attributes" => "build attributes and --fpu",
            "--cpu" => "--cpu and --fpu",
            other => other,
        };
        Ok(self)
    }

    /// The options of cverif's command line the description comes from (`source`): none
    /// where it is the image's build attributes alone, or nothing.
    pub(crate) fn told(&self) -> &'static [&'static str] {
        match self.source {
            "--cpu" => &["--cpu"],
            "--cpu and --fpu" => &["--cpu", "--fpu"],
            "build attributes and --fpu" => &["--fpu"],
            _ => &[],
        }
    }

    /// This profile (an image's) as `--cpu` and `--fpu` override it.  With `--cpu` alone, the
    /// floating-point unit the image's build attributes record stands.
    pub fn declared(self, cpu: Option<&str>, fpu: Option<&str>) -> Result<Profile, String> {
        let mut p = self;
        if let Some(c) = cpu {
            let mut q = Profile::from_cpu(c)?;
            if q.fpu == Fpu::Unknown && self.arch.is_some() {
                q.fpu = self.fpu;
            }
            // (What the image's attributes record of its accesses stands too, on a core
            // that can make them.)
            q.unaligned = self.unaligned && q.arch.is_some_and(Arch::mainline);
            p = q;
        }
        if let Some(f) = fpu {
            p = p.with_fpu(f)?;
        }
        Ok(p)
    }

    /// Does the core have what an instruction needs?  `None`: not known.
    pub fn allows(&self, need: Need) -> Option<bool> {
        let Some(arch) = self.arch else {
            return (need == Need::V6M).then_some(true);
        };
        Some(match need {
            Need::V6M => true,
            Need::V8MBase => arch != Arch::V6M,
            Need::V8M => matches!(arch, Arch::V8MBase | Arch::V8MMain),
            Need::Main => arch.mainline(),
            Need::Dsp => arch.mainline() && self.dsp,
            Need::Fp => {
                if !arch.mainline() {
                    false
                } else {
                    match self.fpu {
                        Fpu::Unknown => return None,
                        Fpu::Absent => false,
                        Fpu::Present { .. } => true,
                    }
                }
            }
        })
    }

    /// Why an instruction that needs `need` cannot be executed (`allows` is not `Some(true)`).
    pub fn refusal(&self, need: Need) -> String {
        match self.allows(need) {
            Some(false) => format!("needs {}, which the core ({self}) does not have", need.what()),
            _ if self.arch.is_none() => format!(
                "needs {}, and which core the image is for is not known ({})",
                need.what(),
                self.source
            ),
            _ => format!(
                "needs {}, and whether the core has one is not known: give it with --fpu \
                 (none if it has none or leaves it disabled)",
                need.what()
            ),
        }
    }
}

impl fmt::Display for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(arch) = self.arch else {
            return write!(f, "unknown ({})", self.source);
        };
        write!(f, "{}", arch.name())?;
        if arch == Arch::V8MMain {
            write!(f, "{}", if self.dsp { " with DSP" } else { " without DSP" })?;
        }
        match self.fpu {
            Fpu::Unknown if arch.mainline() => write!(f, ", FPU unknown")?,
            Fpu::Unknown | Fpu::Absent => write!(f, ", no FPU")?,
            Fpu::Present { double, v8 } => write!(
                f,
                ", {} FPU",
                match (v8, double) {
                    (false, false) => "FPv4-SP",
                    (false, true) => "VFPv4",
                    (true, false) => "FPv5-SP",
                    (true, true) => "FPv5-DP",
                }
            )?,
        }
        write!(f, ", from {}", self.source)
    }
}

/// What the instruction with first halfword `hw1` (and second halfword `hw2` for a 32-bit
/// one) needs from the core (ARMv7-M ARM DDI0403 A5, ARMv6-M ARM DDI0419 A5.2, ARMv8-M ARM
/// DDI0553 C2).  Unallocated encodings are classed with the space they lie in; the decoder
/// refuses them where the core has that space.
pub fn need(hw1: u32, hw2: Option<u32>) -> Need {
    let Some(hw2) = hw2 else {
        // CBZ / CBNZ: ARMv7-M and ARMv8-M; IT: Thumb-2 only.  Every other 16-bit encoding
        // is ARMv6-M's.
        if hw1 & 0xf500 == 0xb100 {
            return Need::V8MBase;
        }
        if hw1 & 0xff00 == 0xbf00 && hw1 & 0xf != 0 {
            return Need::Main;
        }
        // BXNS / BLXNS: the security extension of ARMv8-M.
        if hw1 & 0xff07 == 0x4704 {
            return Need::V8M;
        }
        return Need::V6M;
    };
    // VLSTM / VLLDM: ARMv8-M Mainline, with or without a floating-point unit (without one
    // they do nothing).
    if hw1 & 0xffe0 == 0xec20 && hw2 == 0x0a00 {
        return Need::Main;
    }
    let op2 = (hw2 >> 4) & 0xf;
    // ARMv8-M only: load-acquire / store-release, and MSR / MRS of MSPLIM and PSPLIM
    // (SYSm 10 and 11, reserved before ARMv8-M).
    if hw1 & 0xffe0 == 0xe8c0 && matches!(op2, 8..=10 | 12..=14)
        || (hw1 & 0xffe0 == 0xf380 || hw1 & 0xffe0 == 0xf3e0) && hw2 & 0xd000 == 0x8000 && matches!(hw2 & 0xff, 10 | 11)
    {
        return Need::V8M;
    }
    // ARMv6-M: BL, MSR, MRS, DSB / DMB / ISB, UDF.W.
    if hw1 & 0xf800 == 0xf000 && hw2 & 0xd000 == 0xd000
        || (hw1 & 0xffe0 == 0xf380 || hw1 & 0xffe0 == 0xf3e0) && hw2 & 0xd000 == 0x8000
        || hw1 & 0xfff0 == 0xf3b0 && hw2 & 0xd000 == 0x8000 && matches!(op2, 4..=6)
        || hw1 & 0xfff0 == 0xf7f0 && hw2 & 0xf000 == 0xa000
    {
        return Need::V6M;
    }
    // ARMv8-M Baseline (and ARMv7-M): B.W, MOVW / MOVT, SDIV / UDIV, CLREX, the exclusive
    // accesses, TT, SG.
    if hw1 & 0xf800 == 0xf000 && hw2 & 0xd000 == 0x9000
        || hw1 & 0xfb70 == 0xf240 && hw2 & 0x8000 == 0
        || hw1 & 0xffd0 == 0xfb90 && op2 == 0xf
        || hw1 & 0xfff0 == 0xf3b0 && hw2 & 0xd000 == 0x8000 && op2 == 2
        || hw1 & 0xffe0 == 0xe840
        || hw1 & 0xffe0 == 0xe8c0 && matches!(op2, 4 | 5)
        || hw1 == 0xe97f && hw2 == 0xe97f
    {
        return Need::V8MBase;
    }
    // Coprocessor space: 10 and 11 are the floating-point unit.
    if hw1 & 0xec00 == 0xec00 {
        return if hw2 & 0x0e00 == 0x0a00 { Need::Fp } else { Need::Main };
    }
    if dsp(hw1, hw2) { Need::Dsp } else { Need::Main }
}

/// Is the 32-bit encoding one of the DSP extension's (ARMv7-M ARM A5.3: the instructions
/// marked ARMv7E-M)?
fn dsp(hw1: u32, hw2: u32) -> bool {
    let op1 = (hw1 >> 4) & 7;
    let op2 = (hw2 >> 4) & 0xf;
    let rn = hw1 & 0xf;
    match hw1 & 0xff80 {
        // Data processing (register), op1 = 0xxx: shifts (op2 = 0000) are ARMv7-M; among the
        // extends, SXTB16 / UXTB16 and every form that adds (Rn != 15) are DSP.
        0xfa00 if hw2 & 0xf000 == 0xf000 && op2 & 8 != 0 => {
            matches!(op1, 2 | 3) || matches!(op1, 0 | 1 | 4 | 5) && rn != 15
        }
        // op1 = 1xxx: parallel add / subtract (op2 = 0xxx) and, among the miscellaneous
        // operations (op1 = 10xx, op2 = 10xx), QADD / QSUB / QDADD / QDSUB and SEL; REV, RBIT,
        // REVSH and CLZ are ARMv7-M.
        0xfa80 if hw2 & 0xf000 == 0xf000 => op2 < 8 || op2 & 0xc == 8 && op1 & 4 == 0 && matches!(op1 & 3, 0 | 2),
        // Multiply: only MUL / MLA / MLS are ARMv7-M.
        0xfb00 => !(op1 == 0 && (hw2 >> 4) & 0xe == 0 && hw2 & 0xc0 == 0),
        // Long multiply: SMLALxy, SMLALD, SMLSLD, UMAAL.
        0xfb80 => op1 == 4 && (8..=13).contains(&op2) || op1 == 5 && (12..=13).contains(&op2) || op1 == 6 && op2 == 6,
        _ => {
            // SSAT16 / USAT16 (SSAT / USAT with sh = 1 and no shift).
            (hw1 & 0xfbf0 == 0xf320 || hw1 & 0xfbf0 == 0xf3a0) && hw2 & 0x8000 == 0 && hw2 & 0x70c0 == 0
                // PKHBT / PKHTB
                || hw1 & 0xffe0 == 0xeac0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes() {
        let n32 = |a: u32, b: u32| need(a, Some(b));
        assert_eq!(need(0x1840, None), Need::V6M); // adds r0, r0, r1
        assert_eq!(need(0xb108, None), Need::V8MBase); // cbz r0, ...
        assert_eq!(need(0xbf08, None), Need::Main); // it eq
        assert_eq!(need(0xbf00, None), Need::V6M); // nop
        assert_eq!(need(0xbf30, None), Need::V6M); // wfi
        assert_eq!(n32(0xf000, 0xf800), Need::V6M); // bl
        assert_eq!(n32(0xf3ef, 0x8008), Need::V6M); // mrs r0, msp
        assert_eq!(n32(0xf380, 0x8808), Need::V6M); // msr msp, r0
        assert_eq!(n32(0xf3bf, 0x8f5f), Need::V6M); // dmb sy
        assert_eq!(n32(0xf3bf, 0x8f2f), Need::V8MBase); // clrex
        assert_eq!(n32(0xf000, 0xb800), Need::V8MBase); // b.w
        assert_eq!(n32(0xf000, 0x8000), Need::Main); // beq.w
        assert_eq!(n32(0xf240, 0x0000), Need::V8MBase); // movw r0, #0
        assert_eq!(n32(0xf2c0, 0x0000), Need::V8MBase); // movt r0, #0
        assert_eq!(n32(0xf04f, 0x0000), Need::Main); // mov.w r0, #0
        assert_eq!(n32(0xfb91, 0xf0f2), Need::V8MBase); // sdiv r0, r1, r2
        assert_eq!(n32(0xfbb1, 0xf0f2), Need::V8MBase); // udiv r0, r1, r2
        assert_eq!(n32(0xe850, 0x0f00), Need::V8MBase); // ldrex
        assert_eq!(n32(0xe8d0, 0xf000), Need::Main); // tbb [r0, r0]
        assert_eq!(n32(0xe8d0, 0x0f4f), Need::V8MBase); // ldrexb
        assert_eq!(n32(0xe8d6, 0x3fcf), Need::V8M); // ldaexb r3, [r6]
        assert_eq!(n32(0xe8c3, 0x2faf), Need::V8M); // stl r2, [r3]
        assert_eq!(n32(0xf383, 0x880a), Need::V8M); // msr msplim, r3
        assert_eq!(n32(0xf3ef, 0x800b), Need::V8M); // mrs r0, psplim
        assert_eq!(n32(0xfb01, 0xf002), Need::Main); // mul r0, r1, r2
        assert_eq!(n32(0xfb01, 0x3002), Need::Main); // mla r0, r1, r2, r3
        assert_eq!(n32(0xfb01, 0x3012), Need::Main); // mls r0, r1, r2, r3
        assert_eq!(n32(0xfb11, 0xf002), Need::Dsp); // smulbb r0, r1, r2
        assert_eq!(n32(0xfb11, 0x3002), Need::Dsp); // smlabb r0, r1, r2, r3
        assert_eq!(n32(0xfb21, 0xf002), Need::Dsp); // smuad r0, r1, r2
        assert_eq!(n32(0xfb51, 0xf002), Need::Dsp); // smmul r0, r1, r2
        assert_eq!(n32(0xfb82, 0x0103), Need::Main); // smull r0, r1, r2, r3
        assert_eq!(n32(0xfbe2, 0x0103), Need::Main); // umlal r0, r1, r2, r3
        assert_eq!(n32(0xfbc2, 0x0183), Need::Dsp); // smlalbb
        assert_eq!(n32(0xfbe2, 0x0163), Need::Dsp); // umaal
        assert_eq!(n32(0xfa0f, 0xf080), Need::Main); // sxth.w r0, r0
        assert_eq!(n32(0xfa01, 0xf082), Need::Dsp); // sxtah r0, r1, r2
        assert_eq!(n32(0xfa5f, 0xf080), Need::Main); // uxtb.w r0, r0
        assert_eq!(n32(0xfa51, 0xf082), Need::Dsp); // uxtab r0, r1, r2
        assert_eq!(n32(0xfa2f, 0xf080), Need::Dsp); // sxtb16 r0, r0
        assert_eq!(n32(0xfa01, 0xf002), Need::Main); // lsl.w r0, r1, r2
        assert_eq!(n32(0xfa91, 0xf002), Need::Dsp); // sadd16 r0, r1, r2
        assert_eq!(n32(0xfa82, 0xf081), Need::Dsp); // qadd r0, r1, r2
        assert_eq!(n32(0xfa91, 0xf0a1), Need::Main); // rev.w r0, r1
        assert_eq!(n32(0xfab1, 0xf081), Need::Main); // clz r0, r1
        assert_eq!(n32(0xfaa1, 0xf082), Need::Dsp); // sel r0, r1, r2
        assert_eq!(n32(0xf301, 0x0007), Need::Main); // ssat r0, #8, r1
        assert_eq!(n32(0xf321, 0x0007), Need::Dsp); // ssat16 r0, #8, r1
        assert_eq!(n32(0xf3a1, 0x0007), Need::Dsp); // usat16 r0, #7, r1
        assert_eq!(n32(0xf321, 0x1047), Need::Main); // ssat r0, #8, r1, asr #5
        assert_eq!(n32(0xeac1, 0x0002), Need::Dsp); // pkhbt r0, r1, r2
        assert_eq!(n32(0xee30, 0x0a20), Need::Fp); // vadd.f32 s0, s0, s1
        assert_eq!(n32(0xed90, 0x0b00), Need::Fp); // vldr d0, [r0]
        assert_eq!(n32(0xee00, 0x0010), Need::Main); // mcr p0, ...
    }

    #[test]
    fn profiles() {
        let m0 = Profile::from_cpu("cortex-m0plus").unwrap();
        assert_eq!(m0.allows(Need::V8MBase), Some(false));
        let m33 = Profile::from_cpu("cortex-m33+nodsp").unwrap();
        assert_eq!(m33.allows(Need::Dsp), Some(false));
        assert_eq!(m33.allows(Need::Main), Some(true));
        assert_eq!(m33.allows(Need::Fp), None);
        assert_eq!(Profile::from_cpu("cortex-m3").unwrap().allows(Need::Fp), Some(false));
        assert_eq!(
            Profile::from_cpu("cortex-m7+nofp").unwrap().allows(Need::Fp),
            Some(false)
        );
        let m4f = Profile::from_cpu("cortex-m4").unwrap().with_fpu("fpv4-sp-d16").unwrap();
        assert_eq!(m4f.allows(Need::Fp), Some(true));
        assert!(Profile::from_cpu("cortex-m0").unwrap().with_fpu("fpv5-d16").is_err());
        assert_eq!(Profile::UNKNOWN.allows(Need::V6M), Some(true));
        assert_eq!(Profile::UNKNOWN.allows(Need::Main), None);
        assert!(Profile::from_cpu("cortex-a9").is_err());
    }
}
