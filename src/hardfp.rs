//! The floating-point variant of the procedure call standard (AAPCS-VFP, `-mfloat-abi=hard`).
//!
//! Floating-point values and homogeneous floating-point aggregates (structures and arrays of
//! one to four members of the same floating-point type) travel in s0-s15 / d0-d7; everything
//! else follows the base standard, sharing the stack with the floating-point arguments that
//! did not fit.  A single-precision argument back-fills a register left free by the alignment
//! of a double; once one floating-point argument has gone to the stack, so do all the following
//! ones.  Variadic functions use the base standard throughout, for every argument and for the
//! result.  s16-s31 are preserved across calls, s0-s15 are not.
//!
//! A containerized vector is a co-processor register candidate too: 64 bits in a D register,
//! 128 bits in a Q register (two consecutive D registers from an even one), as if loaded from
//! memory.  GCC applies this to every `vector_size` type of those sizes, on targets without
//! Advanced SIMD as well.  clang does not there: it passes and returns such a vector in core
//! registers, as under the base standard.  Which one applies is known only where the image
//! names its compiler ([`crate::c::ast::Program::vector_calls`]).

use crate::c::ast::{Program, Type, TypeId};

/// Where one 32-bit word of an argument travels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Word {
    /// Core register r0-r3.
    Reg(u8),
    /// Offset from the stack pointer at the call.
    Stack(u32),
    /// Single-precision register (a double occupies two, low word first).
    S(u8),
}

/// How the convention classifies an argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Class {
    /// Core registers and stack: `words` 32-bit words, with 8-byte alignment or not.
    Core { words: u32, align8: bool },
    /// A co-processor register candidate: `count` (1-4) elements of `elem` bits (32 or 64).
    Vfp { elem: u8, count: u8 },
}

pub(crate) const UNMODELLED: &str =
    "union with floating-point members or vector under the hard-float calling convention";

/// Why a vector alone cannot be placed: the two compilers differ.
pub(crate) const VECTOR_UNKNOWN: &str =
    "GCC and clang pass vectors differently under the hard-float convention and the compiler is not known";

/// The class of a 64-bit (`bytes` 8) or 128-bit containerized vector passed in a D or Q
/// register: the count 0 tells it from a floating-point value, whose NaNs compare alike.
pub(crate) fn vector_class(bytes: u32) -> (u8, u8) {
    (if bytes == 8 { 64 } else { 128 }, 0)
}

/// The register class of what [`candidate`] returned.
pub(crate) fn vfp_class((elem, count): (u8, u8)) -> Class {
    Class::Vfp {
        elem,
        count: count.max(1),
    }
}

/// The co-processor register candidate an argument or result of type `t` is under the
/// hard-float convention, as the compiler that built the program applies it: (element bits,
/// count) of a floating-point value or homogeneous floating-point aggregate, [`vector_class`]
/// of a vector that GCC built.  None for what travels as under the base standard, a vector
/// that clang built included.  Err for what is not modelled ([`unmodelled`] says why).
pub(crate) fn candidate(prog: &Program, t: TypeId) -> Result<Option<(u8, u8)>, UnionFp> {
    use crate::c::ast::VectorCalls;
    if !prog.is_vector(t) {
        return hfa(prog, t);
    }
    match prog.vector_calls {
        VectorCalls::Gcc => Ok(Some(vector_class(prog.size_of(t).unwrap_or(16)))),
        VectorCalls::Clang => Ok(None),
        VectorCalls::Unknown => Err(UnionFp),
    }
}

/// Why [`candidate`] refused the type `t`.
pub(crate) fn unmodelled(prog: &Program, t: TypeId) -> &'static str {
    if prog.is_vector(t) { VECTOR_UNKNOWN } else { UNMODELLED }
}

/// An unmodelled VFP argument or result, including unions with floating-point members.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnionFp;

/// The floating-point elements a type is made of, if it is made of nothing else.  Err if the
/// type needs a VFP classification we do not model (unions and vectors).
fn elems(prog: &Program, t: TypeId, out: &mut Vec<u8>) -> Result<bool, UnionFp> {
    match prog.ty(t) {
        Type::Float { size } => {
            out.push(size * 8);
            Ok(true)
        }
        Type::Array(e, Some(n)) if *n <= 4 => {
            for _ in 0..*n {
                if !elems(prog, *e, out)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        Type::Record(r) => {
            let rec = &prog.records[*r as usize];
            if rec.vector {
                // AAPCS-VFP also uses vector registers for a homogeneous
                // aggregate of vectors. Do not descend into its integer lanes.
                return Err(UnionFp);
            }
            if rec.is_union {
                let mut probe = Vec::new();
                for f in &rec.fields {
                    if elems(prog, f.ty, &mut probe).is_err() || !probe.is_empty() {
                        return Err(UnionFp);
                    }
                }
                return Ok(false);
            }
            for f in &rec.fields {
                if !elems(prog, f.ty, out)? {
                    return Ok(false);
                }
            }
            Ok(!rec.fields.is_empty())
        }
        _ => Ok(false),
    }
}

/// The homogeneous floating-point aggregate (or plain floating-point type) `t` is: (element
/// bits, count).  None for other types; Err for a vector or a union holding floating point.
pub fn hfa(prog: &Program, t: TypeId) -> Result<Option<(u8, u8)>, UnionFp> {
    let mut out = Vec::new();
    if !elems(prog, t, &mut out)? || out.is_empty() || out.len() > 4 {
        return Ok(None);
    }
    let elem = out[0];
    if out.iter().any(|&e| e != elem) || prog.size_of(t) != Some(out.len() as u32 * elem as u32 / 8) {
        return Ok(None);
    }
    Ok(Some((elem, out.len() as u8)))
}

/// Locations of the words of each argument, in memory order, under the floating-point
/// convention.  `first_reg` is 1 when r0 holds the address of the result.
pub fn arg_words(args: &[Class], first_reg: u8) -> Vec<Vec<Word>> {
    let mut ncrn = first_reg as u32;
    let mut nsaa = 0u32;
    // Unallocated single-precision argument registers s0-s15.
    let mut free: u16 = 0xffff;
    let stack = |nsaa: &mut u32, words: u32, align8: bool| -> Vec<Word> {
        if align8 {
            *nsaa = nsaa.next_multiple_of(8);
        }
        let out = (0..words).map(|i| Word::Stack(*nsaa + 4 * i)).collect();
        *nsaa += 4 * words;
        out
    };
    args.iter()
        .map(|&c| match c {
            Class::Vfp { elem, count } => {
                let per = elem as u32 / 32;
                let n = per * count as u32;
                let run = ((1u32 << n) - 1) as u16;
                let step = per as usize;
                let found = (0..=16 - n as usize).step_by(step).find(|&i| free >> i & run == run);
                match found {
                    Some(i) => {
                        free &= !(run << i);
                        (0..n).map(|k| Word::S((i as u32 + k) as u8)).collect()
                    }
                    None => {
                        free = 0;
                        stack(&mut nsaa, n, elem >= 64)
                    }
                }
            }
            Class::Core { words, align8 } => {
                if align8 {
                    ncrn = ncrn.next_multiple_of(2);
                }
                if ncrn < 4 && (ncrn + words <= 4 || nsaa == 0) {
                    (0..words)
                        .map(|_| {
                            if ncrn < 4 {
                                ncrn += 1;
                                Word::Reg(ncrn as u8 - 1)
                            } else {
                                let w = Word::Stack(nsaa);
                                nsaa += 4;
                                w
                            }
                        })
                        .collect()
                } else {
                    ncrn = 4;
                    stack(&mut nsaa, words, align8)
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(i: u8) -> Word {
        Word::S(i)
    }

    #[test]
    fn back_filling() {
        let f = Class::Vfp { elem: 32, count: 1 };
        let d = Class::Vfp { elem: 64, count: 1 };
        let i = Class::Core {
            words: 1,
            align8: false,
        };
        // f(float, double, float, int): s0, d1, s1, r0
        assert_eq!(
            arg_words(&[f, d, f, i], 0),
            vec![vec![s(0)], vec![s(2), s(3)], vec![s(1)], vec![Word::Reg(0)]]
        );
        // Nine doubles: d0-d7, then the stack; a float after that goes to the stack too.
        let mut args = vec![d; 9];
        args.push(f);
        let w = arg_words(&args, 0);
        assert_eq!(w[7], vec![s(14), s(15)]);
        assert_eq!(w[8], vec![Word::Stack(0), Word::Stack(4)]);
        assert_eq!(w[9], vec![Word::Stack(8)]);
        // A homogeneous aggregate takes consecutive registers or none.
        let v3 = Class::Vfp { elem: 32, count: 3 };
        let w = arg_words(&[f, d, v3, v3, v3, f], 0);
        assert_eq!(w[2], vec![s(4), s(5), s(6)]);
        assert_eq!(w[3], vec![s(7), s(8), s(9)]);
        assert_eq!(w[4], vec![s(10), s(11), s(12)]);
        assert_eq!(w[5], vec![s(1)]);
        // A 128-bit vector takes a Q register (four words from a multiple of four), a
        // 64-bit one a D register; a float back-fills.  Without registers left they go to
        // the stack, 8-byte aligned.
        let (q, dv) = (vfp_class(vector_class(16)), vfp_class(vector_class(8)));
        let w = arg_words(&[f, q, f, dv, i, q], 0);
        assert_eq!(w[1], vec![s(4), s(5), s(6), s(7)]);
        assert_eq!(w[2], vec![s(1)]);
        assert_eq!(w[3], vec![s(2), s(3)]);
        assert_eq!(w[4], vec![Word::Reg(0)]);
        assert_eq!(w[5], vec![s(8), s(9), s(10), s(11)]);
        let w = arg_words(&[q, q, q, f, q, q, dv], 0);
        assert_eq!(
            w[4],
            vec![Word::Stack(0), Word::Stack(4), Word::Stack(8), Word::Stack(12)]
        );
        assert_eq!(w[5][0], Word::Stack(16));
        assert_eq!(w[6], vec![Word::Stack(32), Word::Stack(36)]);
        let w = arg_words(&[v3, v3, v3, v3, v3, v3, f], 0);
        assert_eq!(w[5], vec![Word::Stack(0), Word::Stack(4), Word::Stack(8)]);
        assert_eq!(w[6], vec![Word::Stack(12)], "no back-filling once the stack is used");
    }
}
