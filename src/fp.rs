//! IEEE-754 binary32 / binary64 floating point.
//!
//! Floating-point values are ordinary bit-vector terms holding the IEEE bit pattern.  This
//! module provides
//!
//! * a software implementation of the arithmetic (round to nearest, ties to even — the only
//!   mode C code without `<fenv.h>` runs in), used to fold constants, to evaluate
//!   counterexamples and to refine the prover's models;
//! * the term constructors both symbolic executors use, so that the C operator and the runtime
//!   routine a soft-float binary calls for it build the same term.
//!
//! # Model
//!
//! Comparisons, negation, `fabs` and the test against zero are built from plain bit-vector
//! operations and are therefore exact for every input, NaNs included.
//!
//! Addition, multiplication, division and conversions are [`Node::Fp`] applications. The
//! prover expands conversions from 32- and 64-bit integers and from binary32 to binary64
//! into exact bit-vector operations.
//! Other applications are functions it knows nothing about except that equal arguments give
//! equal results, plus the true value at every concrete point a candidate counterexample
//! visits (see `Prover::refine_fp`).  A proof therefore never depends on the arithmetic
//! being right; a reported counterexample is always checked against the real arithmetic.
//!
//! The constructors apply only identities of IEEE arithmetic that hold for every non-NaN
//! input, bit for bit: `a - b = a + (-b)`, commutativity, `x * 1 = x`, `x * 2 = x + x`,
//! `x + (-0) = x`, division by a power of two as multiplication by its exact reciprocal,
//! `(-a) * b = -(a * b)` (likewise for division), and the removal of a widening to double
//! around a single operation whose result is narrowed again (double rounding is innocuous
//! there).  No reassociation, no distribution, no contraction into fused operations.
//!
//! # NaN
//!
//! The C standard does not say which NaN an operation produces, and hardware, runtime
//! libraries and compilers disagree.  When the result of an arithmetic operation is a NaN, its
//! sign and payload are therefore whatever the identities above make them: two computations
//! that differ only by those identities are considered equal even though a particular library
//! might give NaNs with different signs or payloads.  Whether a value *is* a NaN, and every
//! comparison involving one, is modelled exactly.

use crate::term::{Node, T, Terms, mask};

/// The operations kept as function applications in terms.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[non_exhaustive]
pub enum FpOp {
    Add,
    Mul,
    Div,
    /// Signed / unsigned integer to floating point.
    SToF,
    UToF,
    /// Floating point to signed / unsigned integer, truncating.
    FToS,
    FToU,
    /// binary32 to binary64.
    Ext,
    /// binary64 to binary32.
    Trunc,
    /// Square root (correctly rounded).
    Sqrt,
    /// Round to an integral value: to nearest with ties to even, to nearest with ties away
    /// from zero, toward zero, toward +infinity, toward -infinity.
    RintEven,
    RintAway,
    RintZero,
    RintPlus,
    RintMinus,
    /// IEEE 754-2008 maxNum / minNum (a quiet NaN loses against a number; +0 > -0).  Terms
    /// use the exact formula of [`max_min`]; the operations remain for the arithmetic.
    MaxNum,
    MinNum,
    /// Fused multiply-add `a * b + c`, rounded once.  Only in [`Node::Fma`], never in
    /// [`Node::Fp`].
    Fma,
}

impl FpOp {
    pub fn is_binary(self) -> bool {
        matches!(
            self,
            FpOp::Add | FpOp::Mul | FpOp::Div | FpOp::MaxNum | FpOp::MinNum | FpOp::Fma
        )
    }

    /// Are the first two operands interchangeable?
    pub fn is_commutative(self) -> bool {
        matches!(self, FpOp::Add | FpOp::Mul | FpOp::MaxNum | FpOp::MinNum | FpOp::Fma)
    }

    pub fn name(self) -> &'static str {
        match self {
            FpOp::Add => "fadd",
            FpOp::Mul => "fmul",
            FpOp::Div => "fdiv",
            FpOp::SToF => "stof",
            FpOp::UToF => "utof",
            FpOp::FToS => "ftos",
            FpOp::FToU => "ftou",
            FpOp::Ext => "fext",
            FpOp::Trunc => "ftrunc",
            FpOp::Sqrt => "fsqrt",
            FpOp::RintEven => "frint",
            FpOp::RintAway => "fround",
            FpOp::RintZero => "ftruncint",
            FpOp::RintPlus => "fceil",
            FpOp::RintMinus => "ffloor",
            FpOp::MaxNum => "fmax",
            FpOp::MinNum => "fmin",
            FpOp::Fma => "ffma",
        }
    }
}

// ----- software arithmetic ----------------------------------------------------------------------

/// An IEEE binary interchange format.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Fmt {
    ebits: u32,
    mbits: u32,
}

pub const F32: Fmt = Fmt { ebits: 8, mbits: 23 };
pub const F64: Fmt = Fmt { ebits: 11, mbits: 52 };

enum Class {
    Zero,
    Inf,
    Nan,
    /// value = sig * 2^exp, sig != 0
    Fin(u64, i32),
}

impl Fmt {
    pub fn of(width: u8) -> Fmt {
        if width == 32 { F32 } else { F64 }
    }

    pub fn width(self) -> u8 {
        (1 + self.ebits + self.mbits) as u8
    }

    fn bias(self) -> i32 {
        (1 << (self.ebits - 1)) - 1
    }

    fn emax(self) -> u64 {
        (1 << self.ebits) - 1
    }

    pub fn sign_bit(self) -> u64 {
        1 << (self.ebits + self.mbits)
    }

    /// Bit pattern of +infinity; also the mask of the exponent field.
    pub fn inf(self) -> u64 {
        self.emax() << self.mbits
    }

    fn quiet(self) -> u64 {
        1 << (self.mbits - 1)
    }

    /// The default NaN.
    pub fn nan(self) -> u64 {
        self.inf() | self.quiet()
    }

    pub fn one(self) -> u64 {
        (self.bias() as u64) << self.mbits
    }

    /// Bit pattern of `2^k` (for exponents in the normal range).
    pub fn pow2(self, k: u32) -> u64 {
        self.one() + ((k as u64) << self.mbits)
    }

    pub fn is_nan(self, x: u64) -> bool {
        x & !self.sign_bit() > self.inf()
    }

    fn unpack(self, x: u64) -> (bool, Class) {
        let sign = x & self.sign_bit() != 0;
        let e = (x >> self.mbits) & self.emax();
        let m = x & ((1 << self.mbits) - 1);
        let c = if e == self.emax() {
            if m == 0 { Class::Inf } else { Class::Nan }
        } else if e == 0 {
            if m == 0 {
                Class::Zero
            } else {
                Class::Fin(m, 1 - self.bias() - self.mbits as i32)
            }
        } else {
            Class::Fin(m | 1 << self.mbits, e as i32 - self.bias() - self.mbits as i32)
        };
        (sign, c)
    }

    fn signed(self, sign: bool, bits: u64) -> u64 {
        if sign { bits | self.sign_bit() } else { bits }
    }

    /// The value `mag * 2^exp` (`mag != 0`) rounded to nearest, ties to even.
    fn round_pack(self, sign: bool, mag: u128, exp: i32) -> u64 {
        debug_assert!(mag != 0);
        let mbits = self.mbits as i32;
        let p = 127 - mag.leading_zeros() as i32;
        let e = p + exp; // 2^e <= value < 2^(e+1)
        let emin = 1 - self.bias();
        // Weight of the last place of the result.
        let lsb = if e < emin { emin - mbits } else { e - mbits };
        let shift = lsb - exp;
        let sig: u128 = if shift <= 0 {
            mag << (-shift) as u32
        } else if shift > 128 {
            0
        } else if shift == 128 {
            (mag > 1 << 127) as u128
        } else {
            let q = mag >> shift;
            let rem = mag & ((1u128 << shift) - 1);
            let half = 1u128 << (shift - 1);
            if rem > half || (rem == half && q & 1 == 1) {
                q + 1
            } else {
                q
            }
        };
        if e < emin {
            // Subnormal (or zero, or rounded up to the smallest normal number).
            return self.signed(sign, sig as u64);
        }
        if e + self.bias() >= self.emax() as i32 {
            return self.signed(sign, self.inf());
        }
        // `sig` is in [2^mbits, 2^(mbits+1)]; the top value carries into the exponent.
        let bits = (((e + self.bias()) as u64) << self.mbits) + (sig as u64 - (1 << self.mbits));
        self.signed(sign, bits)
    }

    fn nan_of(self, a: u64, b: u64) -> u64 {
        if self.is_nan(a) {
            a | self.quiet()
        } else {
            b | self.quiet()
        }
    }

    pub fn add(self, a: u64, b: u64) -> u64 {
        if self.is_nan(a) || self.is_nan(b) {
            return self.nan_of(a, b);
        }
        let ((sa, ca), (sb, cb)) = (self.unpack(a), self.unpack(b));
        match (ca, cb) {
            (Class::Inf, Class::Inf) => {
                if sa == sb {
                    a
                } else {
                    self.nan()
                }
            }
            (Class::Inf, _) => a,
            (_, Class::Inf) => b,
            (Class::Zero, Class::Zero) => self.signed(sa && sb, 0),
            (Class::Zero, _) => b,
            (_, Class::Zero) => a,
            (Class::Fin(ma, ea), Class::Fin(mb, eb)) => {
                // Order by exponent, then align; bits shifted out are jammed into the last place,
                // which is far below the rounding position.
                let ((s1, m1, e1), (s2, m2, e2)) = if ea >= eb {
                    ((sa, ma, ea), (sb, mb, eb))
                } else {
                    ((sb, mb, eb), (sa, ma, ea))
                };
                let d = (e1 - e2) as u32;
                let (x, y, e) = if d <= 70 {
                    ((m1 as u128) << d, m2 as u128, e2)
                } else {
                    let s = d - 70;
                    let (y, lost) = if s >= 64 {
                        (0, true)
                    } else {
                        (m2 >> s, m2 & ((1 << s) - 1) != 0)
                    };
                    ((m1 as u128) << 70, y as u128 | lost as u128, e1 - 70)
                };
                if s1 == s2 {
                    self.round_pack(s1, x + y, e)
                } else if x == y {
                    0
                } else if x > y {
                    self.round_pack(s1, x - y, e)
                } else {
                    self.round_pack(s2, y - x, e)
                }
            }
            (Class::Nan, _) | (_, Class::Nan) => unreachable!(),
        }
    }

    pub fn mul(self, a: u64, b: u64) -> u64 {
        if self.is_nan(a) || self.is_nan(b) {
            return self.nan_of(a, b);
        }
        let ((sa, ca), (sb, cb)) = (self.unpack(a), self.unpack(b));
        let sign = sa != sb;
        match (ca, cb) {
            (Class::Inf, Class::Zero) | (Class::Zero, Class::Inf) => self.nan(),
            (Class::Inf, _) | (_, Class::Inf) => self.signed(sign, self.inf()),
            (Class::Zero, _) | (_, Class::Zero) => self.signed(sign, 0),
            (Class::Fin(ma, ea), Class::Fin(mb, eb)) => self.round_pack(sign, ma as u128 * mb as u128, ea + eb),
            (Class::Nan, _) | (_, Class::Nan) => unreachable!(),
        }
    }

    pub fn div(self, a: u64, b: u64) -> u64 {
        if self.is_nan(a) || self.is_nan(b) {
            return self.nan_of(a, b);
        }
        let ((sa, ca), (sb, cb)) = (self.unpack(a), self.unpack(b));
        let sign = sa != sb;
        match (ca, cb) {
            (Class::Inf, Class::Inf) | (Class::Zero, Class::Zero) => self.nan(),
            (Class::Inf, _) | (_, Class::Zero) => self.signed(sign, self.inf()),
            (_, Class::Inf) | (Class::Zero, _) => self.signed(sign, 0),
            (Class::Fin(ma, ea), Class::Fin(mb, eb)) => {
                let lz = ma.leading_zeros();
                let n = ((ma << lz) as u128) << 64;
                let q = (n / mb as u128) | u128::from(!n.is_multiple_of(mb as u128));
                self.round_pack(sign, q, ea - lz as i32 - 64 - eb)
            }
            (Class::Nan, _) | (_, Class::Nan) => unreachable!(),
        }
    }

    /// The integer `(-1)^sign * mag` converted to this format.
    pub fn from_int(self, sign: bool, mag: u64) -> u64 {
        if mag == 0 {
            0
        } else {
            self.round_pack(sign, mag as u128, 0)
        }
    }

    /// The value truncated toward zero; None for NaN, infinities and magnitudes of 2^100 or more.
    pub fn to_int(self, x: u64) -> Option<i128> {
        let (sign, c) = self.unpack(x);
        let mag: i128 = match c {
            Class::Nan | Class::Inf => return None,
            Class::Zero => 0,
            Class::Fin(m, e) if e >= 0 => {
                if e > 100 - 53 {
                    return None;
                }
                (m as i128) << e
            }
            Class::Fin(m, e) => {
                if -e >= 64 {
                    0
                } else {
                    (m >> -e) as i128
                }
            }
        };
        Some(if sign { -mag } else { mag })
    }

    /// Convert a value of format `from` to this format.
    pub fn convert(self, from: Fmt, x: u64) -> u64 {
        let (sign, c) = from.unpack(x);
        match c {
            Class::Zero => self.signed(sign, 0),
            Class::Inf => self.signed(sign, self.inf()),
            Class::Nan => {
                let payload = x & ((1 << from.mbits) - 1);
                let p = if self.mbits >= from.mbits {
                    payload << (self.mbits - from.mbits)
                } else {
                    payload >> (from.mbits - self.mbits)
                };
                self.signed(sign, self.inf() | p | self.quiet())
            }
            Class::Fin(m, e) => self.round_pack(sign, m as u128, e),
        }
    }

    /// Is `x` (in this format) exactly representable in `to`, and not a NaN?
    fn fits(self, to: Fmt, x: u64) -> Option<u64> {
        if self.is_nan(x) {
            return None;
        }
        let y = to.convert(self, x);
        (self.convert(to, y) == x).then_some(y)
    }

    /// `a * b + c` with a single rounding.
    pub fn fma(self, a: u64, b: u64, c: u64) -> u64 {
        if self.is_nan(a) || self.is_nan(b) {
            return self.nan_of(a, b);
        }
        if self.is_nan(c) {
            return c | self.quiet();
        }
        let ((sa, ca), (sb, cb), (sc, cc)) = (self.unpack(a), self.unpack(b), self.unpack(c));
        let sp = sa != sb;
        match (ca, cb) {
            (Class::Inf, Class::Zero) | (Class::Zero, Class::Inf) => self.nan(),
            (Class::Inf, _) | (_, Class::Inf) => match cc {
                Class::Inf if sc != sp => self.nan(),
                _ => self.signed(sp, self.inf()),
            },
            (Class::Zero, _) | (_, Class::Zero) => self.add(self.signed(sp, 0), c),
            (Class::Fin(ma, ea), Class::Fin(mb, eb)) => {
                let (mp, ep) = (ma as u128 * mb as u128, ea + eb);
                match cc {
                    Class::Inf => c,
                    Class::Zero => self.round_pack(sp, mp, ep),
                    Class::Fin(mc, ec) => {
                        // Put both leading bits at position 120; the one with the smaller exponent
                        // is shifted right with its lost bits jammed into the last place (far
                        // below the rounding position, and exact when the shift is short).
                        let norm = |m: u128, e: i32| {
                            let s = 120 - (127 - m.leading_zeros() as i32);
                            (m << s, e - s)
                        };
                        let (mut x, mut y) = (norm(mp, ep), norm(mc as u128, ec));
                        let (mut s1, mut s2) = (sp, sc);
                        if (y.1, y.0) > (x.1, x.0) {
                            std::mem::swap(&mut x, &mut y);
                            std::mem::swap(&mut s1, &mut s2);
                        }
                        let d = (x.1 - y.1) as u32;
                        let ym = if d == 0 {
                            y.0
                        } else if d > 121 {
                            1
                        } else {
                            (y.0 >> d) | u128::from(y.0 & ((1u128 << d) - 1) != 0)
                        };
                        if s1 == s2 {
                            self.round_pack(s1, x.0 + ym, x.1)
                        } else if x.0 == ym {
                            0
                        } else {
                            self.round_pack(s1, x.0 - ym, x.1)
                        }
                    }
                    Class::Nan => unreachable!(),
                }
            }
            (Class::Nan, _) | (_, Class::Nan) => unreachable!(),
        }
    }

    pub fn sqrt(self, x: u64) -> u64 {
        if self.is_nan(x) {
            return x | self.quiet();
        }
        let (sign, c) = self.unpack(x);
        match c {
            Class::Zero => x,
            _ if sign => self.nan(),
            Class::Inf => x,
            Class::Fin(m, e) => {
                let (mut m, mut e) = (m as u128, e);
                if e & 1 != 0 {
                    m <<= 1;
                    e -= 1;
                }
                // sqrt(m * 2^(2k)) = sqrt(m) * 2^k, computed to about 60 bits plus a sticky bit.
                let k = (120 - (128 - m.leading_zeros() as i32)) / 2;
                let big = m << (2 * k);
                let r = isqrt(big);
                let sticky = u128::from(r * r != big);
                self.round_pack(false, (r << 1) | sticky, e / 2 - k - 1)
            }
            Class::Nan => unreachable!(),
        }
    }

    /// Round to an integral value in the given mode.
    pub fn round_int(self, op: FpOp, x: u64) -> u64 {
        if self.is_nan(x) {
            return x | self.quiet();
        }
        let (sign, c) = self.unpack(x);
        let Class::Fin(m, e) = c else { return x };
        if e >= 0 {
            return x;
        }
        let sh = (-e) as u32;
        let (q, rem, half) = if sh >= 120 {
            (0u128, 1u128, u128::MAX)
        } else {
            let m = m as u128;
            (m >> sh, m & ((1u128 << sh) - 1), 1u128 << (sh - 1))
        };
        let up = match op {
            FpOp::RintEven => rem > half || (rem == half && q & 1 == 1),
            FpOp::RintAway => rem >= half,
            FpOp::RintZero => false,
            FpOp::RintPlus => !sign && rem != 0,
            _ => sign && rem != 0,
        };
        let q = q + u128::from(up);
        if q == 0 {
            self.signed(sign, 0)
        } else {
            self.round_pack(sign, q, 0)
        }
    }

    /// maxNum (`max`) or minNum of two values, as VMAXNM / VMINNM compute it.
    pub fn max_min(self, max: bool, a: u64, b: u64) -> u64 {
        let quiet_nan = |x: u64| self.is_nan(x) && x & self.quiet() != 0;
        match (self.is_nan(a), self.is_nan(b)) {
            (true, false) if quiet_nan(a) => return b,
            (false, true) if quiet_nan(b) => return a,
            (false, false) => {}
            _ => {
                // Signalling NaNs first, then the first quiet one.
                let n = if self.is_nan(a) && !quiet_nan(a) {
                    a
                } else if self.is_nan(b) && !quiet_nan(b) {
                    b
                } else if self.is_nan(a) {
                    a
                } else {
                    b
                };
                return n | self.quiet();
            }
        }
        match compare(self, a, b) {
            Some(std::cmp::Ordering::Equal) => {
                // Equal values differ at most in the sign of a zero.
                let neg = if max {
                    a & b & self.sign_bit() != 0
                } else {
                    (a | b) & self.sign_bit() != 0
                };
                self.signed(neg, a & !self.sign_bit())
            }
            Some(std::cmp::Ordering::Greater) => {
                if max {
                    a
                } else {
                    b
                }
            }
            _ => {
                if max {
                    b
                } else {
                    a
                }
            }
        }
    }
}

/// Integer square root (floor).
fn isqrt(n: u128) -> u128 {
    if n == 0 {
        return 0;
    }
    let mut x = 1u128 << ((128 - n.leading_zeros()).div_ceil(2));
    loop {
        let y = (x + n / x) / 2;
        if y >= x {
            break;
        }
        x = y;
    }
    while x * x > n {
        x -= 1;
    }
    while (x + 1) * (x + 1) <= n {
        x += 1;
    }
    x
}

/// Numeric comparison; None if either operand is a NaN.
pub fn compare(f: Fmt, a: u64, b: u64) -> Option<std::cmp::Ordering> {
    if f.is_nan(a) || f.is_nan(b) {
        return None;
    }
    let key = |x: u64| {
        let m = (x & !f.sign_bit()) as i64;
        if x & f.sign_bit() != 0 { -m } else { m }
    };
    Some(key(a).cmp(&key(b)))
}

/// What the ARM run-time conversions return: saturating, zero for NaN.
fn saturating_int(f: Fmt, x: u64, signed: bool, w: u8) -> u64 {
    if f.is_nan(x) {
        return 0;
    }
    let (lo, hi): (i128, i128) = if signed {
        (-(1i128 << (w - 1)), (1i128 << (w - 1)) - 1)
    } else {
        (0, (1i128 << w) - 1)
    };
    let v = match f.to_int(x) {
        Some(v) => v.clamp(lo, hi),
        None if x & f.sign_bit() != 0 => lo,
        None => hi,
    };
    v as u64 & mask(w)
}

/// The value of an operation on concrete operands.  `w` is the width of the result and `wa`
/// the width of the operands.  Total: conversions to an integer saturate.
pub fn apply(op: FpOp, w: u8, wa: u8, a: u64, b: u64) -> u64 {
    let f = Fmt::of(w);
    match op {
        FpOp::Add => f.add(a, b),
        FpOp::Mul => f.mul(a, b),
        FpOp::Div => f.div(a, b),
        FpOp::SToF => {
            let v = crate::term::sext64(a, wa);
            f.from_int(v < 0, v.unsigned_abs())
        }
        FpOp::UToF => f.from_int(false, a),
        FpOp::FToS => saturating_int(Fmt::of(wa), a, true, w),
        FpOp::FToU => saturating_int(Fmt::of(wa), a, false, w),
        FpOp::Ext | FpOp::Trunc => f.convert(Fmt::of(wa), a),
        FpOp::Sqrt => f.sqrt(a),
        FpOp::RintEven | FpOp::RintAway | FpOp::RintZero | FpOp::RintPlus | FpOp::RintMinus => f.round_int(op, a),
        FpOp::MaxNum => f.max_min(true, a, b),
        FpOp::MinNum => f.max_min(false, a, b),
        // A fused multiply-add needs its third operand: see `apply3`.
        FpOp::Fma => f.fma(a, b, 0),
    }
}

/// The value of a fused multiply-add `a * b + c` of width `w`.
pub fn apply3(w: u8, a: u64, b: u64, c: u64) -> u64 {
    Fmt::of(w).fma(a, b, c)
}

/// Is the truncated value of `x` representable in a `w`-bit integer?  (Otherwise the
/// conversion is undefined in C.)
pub fn int_in_range(f: Fmt, x: u64, signed: bool, w: u8) -> bool {
    match f.to_int(x) {
        None => false,
        Some(v) if signed => v >= -(1i128 << (w - 1)) && v < 1i128 << (w - 1),
        Some(v) => v >= 0 && v < 1i128 << w,
    }
}

// ----- terms ------------------------------------------------------------------------------------

fn fmt_of(tm: &Terms, x: T) -> Fmt {
    Fmt::of(tm.width(x))
}

/// `-x`: flip the sign bit (adding the sign bit is the same thing and normalises better).
pub fn fneg(tm: &mut Terms, x: T) -> T {
    let f = fmt_of(tm, x);
    tm.add_const(x, f.sign_bit())
}

pub fn fabs(tm: &mut Terms, x: T) -> T {
    let w = tm.width(x);
    let lo = tm.extract(x, 0, w - 1);
    tm.zext(lo, w)
}

/// `copysign(x, y)`: the bits of `x` but its sign bit, and `y`'s sign bit (C11 F.10.8.1,
/// IEEE 754 5.5.1: exact, quiet, for every operand including NaNs and zeros).
pub fn copysign(tm: &mut Terms, x: T, y: T) -> T {
    let w = tm.width(x);
    let m = tm.extract(x, 0, w - 1);
    let s = tm.extract(y, w - 1, 1);
    tm.concat(s, m)
}

/// `x != 0` as C tests it: true for everything but the two zeros (true for NaN).
pub fn nonzero(tm: &mut Terms, x: T) -> T {
    let w = tm.width(x);
    let lo = tm.extract(x, 0, w - 1);
    tm.nonzero(lo)
}

/// Is `x` a signalling NaN (a NaN whose quiet bit is clear)?
pub fn is_snan(tm: &mut Terms, x: T) -> T {
    let f = fmt_of(tm, x);
    let n = is_nan(tm, x);
    let q = tm.extract(x, (f.mbits - 1) as u8, 1);
    let nq = tm.not(q);
    tm.and(n, nq)
}

pub fn is_nan(tm: &mut Terms, x: T) -> T {
    let f = fmt_of(tm, x);
    let m = fabs(tm, x);
    let inf = tm.konst(f.width(), f.inf());
    tm.ult(inf, m)
}

/// If `x` is visibly the negation of something, that something.
fn negated(tm: &mut Terms, x: T) -> Option<T> {
    let f = fmt_of(tm, x);
    match tm.node(x).clone() {
        Node::Const(v) if v & f.sign_bit() != 0 && !f.is_nan(v) => Some(tm.konst(f.width(), v ^ f.sign_bit())),
        Node::Sum(ts, k) if ts.len() == 1 && ts[0].1 == 1 && k == f.sign_bit() => Some(ts[0].0),
        // A double negated through its high word.
        Node::Concat(h, l) if tm.width(h) == 32 => match tm.node(h).clone() {
            Node::Sum(ts, k) if ts.len() == 1 && ts[0].1 == 1 && k == 1 << 31 => Some(tm.concat(ts[0].0, l)),
            _ => None,
        },
        _ => None,
    }
}

fn split_sign(tm: &mut Terms, x: T) -> (T, bool) {
    match negated(tm, x) {
        Some(y) => (y, true),
        None => (x, false),
    }
}

/// `x` without its sign where it is visibly a negation, and whether it was one.
pub(crate) fn unsigned(tm: &mut Terms, x: T) -> (T, bool) {
    split_sign(tm, x)
}

/// What `r`, the value of an operation, is the rounded product of, where it is one: the
/// value without its sign and two operands whose rounded product that is exactly.  A
/// multiplication is one, a division by a power of two (`fdiv` multiplies by the
/// reciprocal) and the sum `x + x`, the product by two (what `fmul` makes of it).  None
/// for anything else (a constant, a single operand: a product by one).
pub(crate) fn as_product(tm: &mut Terms, r: T) -> Option<(T, (T, T))> {
    let (r, _) = split_sign(tm, r);
    match *tm.node(r) {
        Node::Fp(FpOp::Mul, x, y) => Some((r, (x, y))),
        Node::Fp(FpOp::Add, x, y) if x == y => {
            let f = fmt_of(tm, r);
            let two = tm.konst(f.width(), f.one() + (1 << f.mbits));
            Some((r, (x, two)))
        }
        _ => None,
    }
}

fn node(tm: &mut Terms, op: FpOp, a: T, b: T, w: u8) -> T {
    if let (Some(x), Some(y)) = (tm.as_const(a), tm.as_const(b)) {
        // Conversions to an integer are only folded where C defines them.
        let wa = tm.width(a);
        let defined = match op {
            FpOp::FToS => int_in_range(Fmt::of(wa), x, true, w),
            FpOp::FToU => int_in_range(Fmt::of(wa), x, false, w),
            _ => true,
        };
        if defined {
            return tm.konst(w, apply(op, w, wa, x, y));
        }
    }
    let (a, b) = if op.is_commutative() && b < a { (b, a) } else { (a, b) };
    tm.fp_node(op, a, b, w)
}

pub fn fadd(tm: &mut Terms, a: T, b: T) -> T {
    let f = fmt_of(tm, a);
    let w = f.width();
    debug_assert_eq!(w, tm.width(b));
    let neg_zero = f.sign_bit();
    match (tm.as_const(a), tm.as_const(b)) {
        (Some(_), Some(_)) => {}
        (_, Some(c)) if c == neg_zero => return a,
        (Some(c), _) if c == neg_zero => return b,
        _ => {}
    }
    // (-x) + (-x) = -(x + x), signed zeros included.
    if a == b
        && tm.as_const(a).is_none()
        && let Some(x) = negated(tm, a)
    {
        let r = node(tm, FpOp::Add, x, x, w);
        return fneg(tm, r);
    }
    node(tm, FpOp::Add, a, b, w)
}

pub fn fsub(tm: &mut Terms, a: T, b: T) -> T {
    let nb = fneg(tm, b);
    fadd(tm, a, nb)
}

pub fn fmul(tm: &mut Terms, a: T, b: T) -> T {
    let f = fmt_of(tm, a);
    let w = f.width();
    debug_assert_eq!(w, tm.width(b));
    if tm.as_const(a).is_some() && tm.as_const(b).is_some() {
        return node(tm, FpOp::Mul, a, b, w);
    }
    let ((a, sa), (b, sb)) = (split_sign(tm, a), split_sign(tm, b));
    let two = f.one() + (1 << f.mbits);
    let r = match (tm.as_const(a), tm.as_const(b)) {
        (_, Some(c)) if c == f.one() => a,
        (Some(c), _) if c == f.one() => b,
        (_, Some(c)) if c == two => fadd(tm, a, a),
        (Some(c), _) if c == two => fadd(tm, b, b),
        _ => node(tm, FpOp::Mul, a, b, w),
    };
    if sa != sb { fneg(tm, r) } else { r }
}

pub fn fdiv(tm: &mut Terms, a: T, b: T) -> T {
    let f = fmt_of(tm, a);
    let w = f.width();
    debug_assert_eq!(w, tm.width(b));
    if tm.as_const(a).is_some() && tm.as_const(b).is_some() {
        return node(tm, FpOp::Div, a, b, w);
    }
    let ((a, sa), (b, sb)) = (split_sign(tm, a), split_sign(tm, b));
    let r = match tm.as_const(b) {
        // Division by a power of two whose reciprocal is an exact normal number.
        Some(c)
            if c & ((1 << f.mbits) - 1) == 0 && c != 0 && c < f.inf() && {
                let r = f.div(f.one(), c);
                r >> f.mbits != 0 && r < f.inf() && f.mul(r, c) == f.one()
            } =>
        {
            let r = tm.konst(w, f.div(f.one(), c));
            fmul(tm, a, r)
        }
        _ => node(tm, FpOp::Div, a, b, w),
    };
    if sa != sb { fneg(tm, r) } else { r }
}

/// Integer `x` to a float of width `w`.
pub fn from_int(tm: &mut Terms, x: T, signed: bool, w: u8) -> T {
    let wx = tm.width(x);
    // Widened operands convert like the original.
    match *tm.node(x) {
        Node::ZExt(y) if tm.width(y) >= 32 => return from_int(tm, y, false, w),
        Node::SExt(y) if signed && tm.width(y) >= 32 => return from_int(tm, y, true, w),
        _ => {}
    }
    // A non-negative value converts the same way either way: use the unsigned conversion.
    let signed = signed && tm.ubound(x, 0) >= 1u64 << (wx - 1);
    let op = if signed { FpOp::SToF } else { FpOp::UToF };
    node(tm, op, x, x, w)
}

/// Expand a conversion when the solver needs its bits. Keep the original
/// floating-point node until then so exact widenings remain recognizable.
pub(crate) fn conversion_bits(tm: &mut Terms, op: FpOp, x: T, w: u8) -> Option<T> {
    match (op, tm.width(x), w) {
        (FpOp::SToF | FpOp::UToF, 32 | 64, 32 | 64) => Some(word_to_float(tm, x, op == FpOp::SToF, Fmt::of(w))),
        (FpOp::Ext, 32, 64) => Some(widen_bits(tm, x)),
        _ => None,
    }
}

// Every nonzero magnitude is normal in both formats. Normalize so the
// implicit one lands in the high bit, giving exponent high - leading zeros.
fn word_to_float(tm: &mut Terms, x: T, signed: bool, f: Fmt) -> T {
    let w = f.width();
    let width = tm.width(x);
    let high = width - 1;
    let sign = if signed { tm.extract(x, high, 1) } else { tm.fals() };
    // Modular negation also gives the right magnitude for the signed minimum.
    let mask = tm.sext(sign, width);
    let flipped = tm.xor(x, mask);
    let magnitude = tm.sub(flipped, mask);
    let zeros = tm.clz(magnitude);
    let normalized = tm.shl(magnitude, zeros);
    let top = tm.konst(width, f.bias() as u64 + u64::from(high));
    let exp = tm.sub(top, zeros);
    let exp = tm.resize(exp, w, false);
    let exponent = tm.shl_c(exp, f.mbits);
    let kept = high.min(f.mbits as u8);
    let discarded = high - kept;
    let fraction = tm.extract(normalized, discarded, kept);
    let fraction = tm.zext(fraction, w);
    let significand = tm.shl_c(fraction, f.mbits - u32::from(kept));
    let mut bits = tm.or(exponent, significand);
    if discarded != 0 {
        // Round up above halfway, or exactly halfway with an odd low
        // retained bit. Add to the packed value so a carry raises the exponent.
        let guard = tm.extract(normalized, discarded - 1, 1);
        let tail = tm.extract(normalized, 0, discarded - 1);
        let sticky = tm.nonzero(tail);
        let odd = tm.extract(normalized, discarded, 1);
        let round = tm.or(odd, sticky);
        let up = tm.and(guard, round);
        let inc = tm.zext(up, w);
        bits = tm.add(bits, inc);
    }
    let sign = tm.zext(sign, w);
    let sign = tm.shl_c(sign, u32::from(w - 1));
    let bits = tm.or(sign, bits);
    let nz = tm.nonzero(x);
    let zero = tm.konst(w, 0);
    tm.ite(nz, bits, zero)
}

// Exact binary32 -> binary64, including signed zeros, infinities and
// quieting signalling NaNs while keeping the sign and payload (Fmt::convert).
fn widen_bits(tm: &mut Terms, x: T) -> T {
    let sign = tm.extract(x, 31, 1);
    let exp = tm.extract(x, 23, 8);
    let frac = tm.extract(x, 0, 23);
    let payload = tm.zext(frac, 64);
    let payload = tm.shl_c(payload, 52 - 23);
    let top = tm.konst(8, 255);
    let special = tm.eq(exp, top);
    let exp64 = tm.zext(exp, 64);
    let biased = tm.add_const(exp64, (F64.bias() - F32.bias()) as u64);
    let exponent = tm.shl_c(biased, 52);
    let inf = tm.konst(64, F64.inf());
    let high = tm.ite(special, inf, exponent);
    let normal = tm.or(high, payload);
    let snan = is_snan(tm, x);
    let quiet = tm.zext(snan, 64);
    let quiet = tm.shl_c(quiet, 51);
    let normal = tm.or(normal, quiet);

    // A nonzero subnormal is frac * 2^-149. Its high bit is
    // 31 - clz(frac), so it becomes a normal double without rounding.
    let mag = tm.zext(frac, 32);
    let zeros = tm.clz(mag);
    let top = tm.konst(32, F64.bias() as u64 + 31 - 149);
    let biased = tm.sub(top, zeros);
    let biased = tm.zext(biased, 64);
    let exponent = tm.shl_c(biased, 52);
    let normalized = tm.shl(mag, zeros);
    let lower = tm.extract(normalized, 0, 31);
    let lower = tm.zext(lower, 64);
    let lower = tm.shl_c(lower, 52 - 31);
    let subnormal = tm.or(exponent, lower);
    let nonzero = tm.nonzero(frac);
    let zero = tm.konst(64, 0);
    let small = tm.ite(nonzero, subnormal, zero);
    let has_exp = tm.nonzero(exp);
    let magnitude = tm.ite(has_exp, normal, small);
    let magnitude = tm.extract(magnitude, 0, 63);
    tm.concat(sign, magnitude)
}

/// Float `x` to an integer of width `w`, truncating.
pub fn to_int(tm: &mut Terms, x: T, signed: bool, w: u8) -> T {
    // Widening is exact.
    if let Node::Fp(FpOp::Ext, y, _) = *tm.node(x) {
        return to_int(tm, y, signed, w);
    }
    let op = if signed { FpOp::FToS } else { FpOp::FToU };
    node(tm, op, x, x, w)
}

/// The condition under which C defines the conversion of `x` to a `w`-bit integer type:
/// the truncated value is representable.
pub fn to_int_defined(tm: &mut Terms, x: T, signed: bool, w: u8) -> T {
    let f = fmt_of(tm, x);
    let fw = f.width();
    // Smallest power of two that is too large, as a float (always exact).
    let too_big = f.pow2(if signed { w as u32 - 1 } else { w as u32 });
    let hi = tm.konst(fw, too_big);
    let below = lt(tm, x, hi);
    let above = if signed {
        // x > -(2^(w-1) + 1) when that bound is exact in the format, else x >= -2^(w-1).
        let mag = (1u64 << (w - 1)) + 1;
        let exact = f.from_int(true, mag);
        if f.to_int(exact) == Some(-(mag as i128)) {
            let lo = tm.konst(fw, exact);
            lt(tm, lo, x)
        } else {
            let lo = tm.konst(fw, f.from_int(true, mag - 1));
            le(tm, lo, x)
        }
    } else {
        let lo = tm.konst(fw, f.signed(true, f.one()));
        lt(tm, lo, x)
    };
    tm.and(below, above)
}

/// binary32 to binary64.
pub fn ext(tm: &mut Terms, x: T) -> T {
    node(tm, FpOp::Ext, x, x, 64)
}

/// The binary32 value a binary64 term is the exact widening of, if that is visible.
fn narrowed(tm: &mut Terms, x: T) -> Option<T> {
    match tm.node(x).clone() {
        Node::Fp(FpOp::Ext, y, _) => Some(y),
        Node::Const(v) => F64.fits(F32, v).map(|c| tm.konst(32, c)),
        _ => {
            let y = negated(tm, x)?;
            let n = narrowed(tm, y)?;
            Some(fneg(tm, n))
        }
    }
}

/// binary64 to binary32.
pub fn trunc(tm: &mut Terms, x: T) -> T {
    if tm.as_const(x).is_none() {
        if let Some(y) = narrowed(tm, x) {
            return y;
        }
        match *tm.node(x) {
            // One operation on widened operands, narrowed again: rounding twice gives the same
            // result as the single-precision operation (53 >= 2 * 24 + 2).
            Node::Fp(op @ (FpOp::Add | FpOp::Mul | FpOp::Div), a, b) => {
                if let (Some(a), Some(b)) = (narrowed(tm, a), narrowed(tm, b)) {
                    return match op {
                        FpOp::Add => fadd(tm, a, b),
                        FpOp::Mul => fmul(tm, a, b),
                        _ => fdiv(tm, a, b),
                    };
                }
            }
            // A 32-bit integer is exact in double.
            Node::Fp(op @ (FpOp::SToF | FpOp::UToF), i, _) if tm.width(i) <= 32 => {
                return from_int(tm, i, op == FpOp::SToF, 32);
            }
            _ => {}
        }
        // The negation of one of the above.
        if let Some(y) = negated(tm, x)
            && matches!(tm.node(y), Node::Fp(..))
        {
            let t = trunc(tm, y);
            if !matches!(tm.node(t), Node::Fp(FpOp::Trunc, ..)) {
                return fneg(tm, t);
            }
        }
    }
    node(tm, FpOp::Trunc, x, x, 32)
}

/// Square root.
pub fn sqrt(tm: &mut Terms, x: T) -> T {
    let w = tm.width(x);
    node(tm, FpOp::Sqrt, x, x, w)
}

/// Is `op` one of the roundings to an integral value?
pub fn is_rint(op: FpOp) -> bool {
    matches!(
        op,
        FpOp::RintEven | FpOp::RintAway | FpOp::RintZero | FpOp::RintPlus | FpOp::RintMinus
    )
}

/// Round `x` to an integral value (`op` is one of the `Rint` operations).
pub fn rint(tm: &mut Terms, x: T, op: FpOp) -> T {
    debug_assert!(is_rint(op));
    // A converted integer, or a value rounded already, is integral.
    if let Node::Fp(o, ..) = *tm.node(x)
        && (matches!(o, FpOp::SToF | FpOp::UToF) || is_rint(o))
    {
        return x;
    }
    let w = tm.width(x);
    node(tm, op, x, x, w)
}

/// maxNum (`max`) or minNum.
///
/// An exact bit-level formula, the same function as [`Fmt::max_min`]: a quiet NaN loses
/// against a number, a signalling NaN gives a NaN, numbers compare with +0 > -0.
pub fn max_min(tm: &mut Terms, max: bool, a: T, b: T) -> T {
    let f = fmt_of(tm, a);
    let w = f.width();
    debug_assert_eq!(w, tm.width(b));
    if let (Some(x), Some(y)) = (tm.as_const(a), tm.as_const(b)) {
        return tm.konst(w, f.max_min(max, x, y));
    }
    let q = tm.konst(w, f.quiet());
    let (na, nb) = (is_nan(tm, a), is_nan(tm, b));
    let (sa, sb) = (is_snan(tm, a), is_snan(tm, b));
    // Both numbers: the larger (smaller); equal values differ at most in the sign of a zero,
    // and `a & b` / `a | b` picks +0 / -0 there.
    let lt_ab = lt(tm, a, b);
    let equal = if max { tm.and(a, b) } else { tm.or(a, b) };
    let (bigger, smaller) = (tm.ite(lt_ab, b, a), tm.ite(lt_ab, a, b));
    let pick = if max { bigger } else { smaller };
    let ordered_eq = {
        let e = eq(tm, a, b);
        tm.ite(e, equal, pick)
    };
    // NaNs: signalling ones first, then the first quiet one, quieted.
    let (aq, bq) = (tm.or(a, q), tm.or(b, q));
    let nan_pick = {
        let t = tm.ite(na, aq, bq);
        let t = tm.ite(sb, bq, t);
        tm.ite(sa, aq, t)
    };
    // A quiet NaN against a number loses.
    let only_a = {
        let nnb = tm.not(nb);
        let nsa = tm.not(sa);
        let t = tm.and(na, nnb);
        tm.and(t, nsa)
    };
    let only_b = {
        let nna = tm.not(na);
        let nsb = tm.not(sb);
        let t = tm.and(nb, nna);
        tm.and(t, nsb)
    };
    let any_nan = tm.or(na, nb);
    let r = tm.ite(any_nan, nan_pick, ordered_eq);
    let r = tm.ite(only_b, a, r);
    tm.ite(only_a, b, r)
}

/// Fused multiply-add: `a * b + c` rounded once.
pub fn fma(tm: &mut Terms, a: T, b: T, c: T) -> T {
    let f = fmt_of(tm, a);
    let w = f.width();
    debug_assert!(tm.width(b) == w && tm.width(c) == w);
    if let (Some(x), Some(y), Some(z)) = (tm.as_const(a), tm.as_const(b), tm.as_const(c)) {
        return tm.konst(w, f.fma(x, y, z));
    }
    // Adding -0 changes nothing, so the product is rounded once: a multiplication.
    if tm.as_const(c) == Some(f.sign_bit()) {
        return fmul(tm, a, b);
    }
    let ((a, sa), (b, sb)) = (split_sign(tm, a), split_sign(tm, b));
    // A product by one is exact: a single rounding of the sum.
    for (x, y) in [(a, b), (b, a)] {
        if tm.as_const(y) == Some(f.one()) {
            let x = if sa != sb { fneg(tm, x) } else { x };
            return fadd(tm, x, c);
        }
    }
    let (a, b) = if b < a { (b, a) } else { (a, b) };
    let a = if sa != sb { fneg(tm, a) } else { a };
    tm.fma_node(a, b, c, w)
}

/// The value of a C `<math.h>` function that is an IEEE operation (`sqrt`, `fma`, `fmin`,
/// `fmax`, `trunc`, `floor`, `ceil`, `round`, `rint`, `nearbyint`, `fabs`, `copysign`, their `f` variants
/// and `__builtin_` forms) applied to `args`, or None if `name` is none of them or the
/// arguments do not have the function's type.
///
/// These are modelled as the correctly rounded operations of IEEE 754 in the default rounding
/// mode; the setting of `errno` (with `-fmath-errno`, for `sqrt` of a negative number) is not.
pub fn math_call(tm: &mut Terms, name: &str, args: &[T]) -> Option<T> {
    let (base, arity, w) = math_signature(name)?;
    if args.len() != arity || args.iter().any(|&a| tm.width(a) != w) {
        return None;
    }
    let a = args[0];
    Some(match base {
        "fma" => fma(tm, a, args[1], args[2]),
        "fmin" => max_min(tm, false, a, args[1]),
        "fmax" => max_min(tm, true, a, args[1]),
        "sqrt" => sqrt(tm, a),
        "trunc" => rint(tm, a, FpOp::RintZero),
        "floor" => rint(tm, a, FpOp::RintMinus),
        "ceil" => rint(tm, a, FpOp::RintPlus),
        "round" => rint(tm, a, FpOp::RintAway),
        "rint" | "nearbyint" => rint(tm, a, FpOp::RintEven),
        "copysign" => copysign(tm, a, args[1]),
        _ => fabs(tm, a),
    })
}

/// The `<math.h>` functions [`math_call`] models: (stem, number of arguments, width of the
/// arguments and of the result) for `name`.
pub fn math_signature(name: &str) -> Option<(&'static str, usize, u8)> {
    const STEMS: &[(&str, usize)] = &[
        ("fma", 3),
        ("fmin", 2),
        ("fmax", 2),
        ("sqrt", 1),
        ("trunc", 1),
        ("floor", 1),
        ("ceil", 1),
        ("round", 1),
        ("rint", 1),
        ("nearbyint", 1),
        ("fabs", 1),
        ("copysign", 2),
    ];
    let name = name.strip_prefix("__builtin_").unwrap_or(name);
    STEMS.iter().find_map(|&(stem, n)| {
        if name == stem {
            Some((stem, n, 64))
        } else if name.strip_suffix('f') == Some(stem) {
            Some((stem, n, 32))
        } else if C11_OPEN.contains(&stem) && name.strip_suffix('l') == Some(stem) {
            // (`long double` has the format of `double` here: AAPCS32, as `c::target` gives
            // `__SIZEOF_LONG_DOUBLE__` and the front end reads the type.)
            Some((stem, n, 64))
        } else {
            None
        }
    })
}

// ----- what C11 fixes of `fabs`, `fmax` and `fmin` ------------------------------------------------

/// The `<math.h>` functions whose result the C standard leaves partly open, by stem: a
/// call of the library's function of one of these names is given the meaning of
/// [`c11_math_call`], which says no more than the standard does.
const C11_OPEN: &[&str] = &["fabs", "fmax", "fmin"];

/// [`math_signature`] of `name` where it is one of `fabs`, `fmax`, `fmin`, their `f` and `l`
/// forms and `__builtin_` forms: the functions [`c11_math_call`] gives a meaning.
pub fn c11_signature(name: &str) -> Option<(&'static str, usize, u8)> {
    math_signature(name).filter(|s| C11_OPEN.contains(&s.0))
}

/// `x` where it is a quiet NaN, the default NaN otherwise: a quiet NaN, whichever `x` says.
fn some_quiet_nan(tm: &mut Terms, x: T) -> T {
    let f = fmt_of(tm, x);
    let (n, s) = (is_nan(tm, x), is_snan(tm, x));
    let ns = tm.not(s);
    let quiet = tm.and(n, ns);
    let d = tm.konst(f.width(), f.nan());
    tm.ite(quiet, x, d)
}

/// What C11 says the library's `fabs(x)` returns, `open` deciding what it leaves open.
///
/// * `x` not a NaN: `x` with its sign bit cleared (7.12.7.2p2-3: the absolute value;
///   F.10.4.2: `fabs(+-0)` is `+0`, `fabs(+-inf)` is `+inf`, and the value is exact).
/// * `x` a quiet NaN: a NaN (F.10p11: a function with a NaN argument returns a NaN), quiet
///   (F.2.1: the annex's NaN is a quiet one).  Which one, its sign included, nothing fixes
///   (clearing the sign of a NaN is IEEE 754-2008's `abs`, which C11's annex F, written
///   for IEC 60559:1989, does not name): `open` where that is a quiet NaN, the default NaN
///   otherwise.
/// * `x` a signalling NaN: `open`, any value (F.2.1: the behaviour of signalling NaNs is
///   not defined).
///
/// So for every `open` the value is one the standard allows, and every value it allows is
/// the value for some `open`: `c11_fabs(x, r) == r` exactly where `r` is allowed.
pub fn c11_fabs(tm: &mut Terms, x: T, open: T) -> T {
    debug_assert_eq!(tm.width(x), tm.width(open));
    let (s, n) = (is_snan(tm, x), is_nan(tm, x));
    let a = fabs(tm, x);
    let nan = some_quiet_nan(tm, open);
    let r = tm.ite(n, nan, a);
    tm.ite(s, open, r)
}

/// What C11 says the library's `fmax(a, b)` (`max`) or `fmin(a, b)` returns, `open`
/// deciding what it leaves open.
///
/// * One argument a quiet NaN, the other a number: the number (7.12.12.2 and its footnote:
///   a NaN argument is missing data; F.10.9.2p1: "if just one argument is a NaN, the fmax
///   functions return the other argument"; F.10.9.3 for `fmin`).
/// * Both quiet NaNs: a NaN (F.10.9.2p1), quiet (F.2.1); which one is not fixed.
/// * Two numbers that differ: the larger (the smaller), exactly (7.12.12.2p2-3,
///   7.12.12.3p2-3; F.10.9.2p2: the value is exact).
/// * Two numbers that compare equal: that number, which either argument is.  They have
///   the same bits unless they are the two zeros, and of those the standard asks for
///   neither (F.10.9.2, footnote: an `fmax` sensitive to the sign of zero would be ideal,
///   and is not required): `a` or `b`, the one `open` equals if it equals one.
/// * A signalling NaN among the arguments: `open`, any value (F.2.1).
///
/// The same function of `{a, b}` whichever comes first (the standard's is: nothing it
/// fixes depends on the order), and `c11_max_min(a, b, r) == r` exactly where `r` is a
/// value the standard allows.
pub fn c11_max_min(tm: &mut Terms, max: bool, a: T, b: T, open: T) -> T {
    debug_assert!(tm.width(a) == tm.width(b) && tm.width(a) == tm.width(open));
    let (lo, hi) = if b < a { (b, a) } else { (a, b) };
    let (na, nb) = (is_nan(tm, a), is_nan(tm, b));
    let (sa, sb) = (is_snan(tm, a), is_snan(tm, b));
    let (lt_ab, lt_ba) = (lt(tm, a, b), lt(tm, b, a));
    let either = {
        let e = tm.eq(open, lo);
        tm.ite(e, lo, hi)
    };
    let r = tm.ite(lt_ba, if max { a } else { b }, either);
    let r = tm.ite(lt_ab, if max { b } else { a }, r);
    let r = tm.ite(nb, a, r);
    let r = tm.ite(na, b, r);
    let both = tm.and(na, nb);
    let nan = some_quiet_nan(tm, open);
    let r = tm.ite(both, nan, r);
    let signalling = tm.or(sa, sb);
    tm.ite(signalling, open, r)
}

/// Where the standard leaves the result of the call open ([`c11_fabs`], [`c11_max_min`]):
/// a NaN argument of `fabs`; for `fmax` and `fmin` a signalling NaN, two NaNs, or the two
/// zeros.  (Two equal numbers of the same bits are no choice: either argument is the value.)
pub fn c11_open_at(tm: &mut Terms, name: &str, args: &[T]) -> Option<T> {
    let (stem, n, w) = c11_signature(name)?;
    if args.len() != n || args.iter().any(|&a| tm.width(a) != w) {
        return None;
    }
    if stem == "fabs" {
        return Some(is_nan(tm, args[0]));
    }
    let (a, b) = (args[0], args[1]);
    let (na, nb) = (is_nan(tm, a), is_nan(tm, b));
    let (sa, sb) = (is_snan(tm, a), is_snan(tm, b));
    let both = tm.and(na, nb);
    let signalling = tm.or(sa, sb);
    let zeros = {
        let (e, same) = (eq(tm, a, b), tm.eq(a, b));
        let differ = tm.not(same);
        tm.and(e, differ)
    };
    let t = tm.or(both, signalling);
    Some(tm.or(t, zeros))
}

/// The value C11 gives a call of the library's `fabs`, `fmax` or `fmin` (any form of
/// [`c11_signature`]) with `args`, `open` deciding what the standard leaves open; None for
/// another name or arguments of another type.
pub fn c11_math_call(tm: &mut Terms, name: &str, args: &[T], open: T) -> Option<T> {
    let (stem, n, w) = c11_signature(name)?;
    if args.len() != n || tm.width(open) != w || args.iter().any(|&a| tm.width(a) != w) {
        return None;
    }
    Some(match stem {
        "fabs" => c11_fabs(tm, args[0], open),
        "fmax" => c11_max_min(tm, true, args[0], args[1], open),
        _ => c11_max_min(tm, false, args[0], args[1], open),
    })
}

/// The name of the unknown that stands for what the standard leaves open of a call of
/// `name` with `args` ([`c11_math_call`]): one name for the call and for the call with its
/// arguments exchanged, of which the standard says the same.
pub fn c11_open_name(name: &str, args: &[T]) -> Option<String> {
    let (stem, _, w) = c11_signature(name)?;
    let mut sorted: Vec<T> = args.to_vec();
    sorted.sort();
    let key: Vec<String> = sorted.iter().map(|t| t.to_string()).collect();
    Some(format!("c11.{stem}{w}.{}", key.join(".")))
}

/// Convert between the two formats (or not at all).
pub fn convert(tm: &mut Terms, x: T, w: u8) -> T {
    match (tm.width(x), w) {
        (32, 64) => ext(tm, x),
        (64, 32) => trunc(tm, x),
        _ => x,
    }
}

/// Two doubles that are both visible widenings compare like the originals.
fn narrow_pair(tm: &mut Terms, a: T, b: T) -> (T, T) {
    if tm.width(a) == 64
        && (matches!(tm.node(a), Node::Fp(FpOp::Ext, ..)) || matches!(tm.node(b), Node::Fp(FpOp::Ext, ..)))
        && let (Some(x), Some(y)) = (narrowed(tm, a), narrowed(tm, b))
    {
        return (x, y);
    }
    (a, b)
}

/// A key that orders non-NaN values like the numbers they stand for (both zeros map to 0).
fn key(tm: &mut Terms, x: T) -> T {
    let w = tm.width(x);
    let m = fabs(tm, x);
    let s = tm.extract(x, w - 1, 1);
    let n = tm.neg(m);
    tm.ite(s, n, m)
}

fn ordered(tm: &mut Terms, a: T, b: T) -> T {
    let (na, nb) = (is_nan(tm, a), is_nan(tm, b));
    let n = tm.or(na, nb);
    tm.not(n)
}

/// `a < b` (false if either is a NaN).
pub fn lt(tm: &mut Terms, a: T, b: T) -> T {
    let (a, b) = narrow_pair(tm, a, b);
    let o = ordered(tm, a, b);
    let (ka, kb) = (key(tm, a), key(tm, b));
    let c = tm.slt(ka, kb);
    tm.and(o, c)
}

/// `a <= b` (false if either is a NaN).
pub fn le(tm: &mut Terms, a: T, b: T) -> T {
    let (a, b) = narrow_pair(tm, a, b);
    let o = ordered(tm, a, b);
    let (ka, kb) = (key(tm, a), key(tm, b));
    let c = tm.slt(kb, ka);
    let c = tm.not(c);
    tm.and(o, c)
}

/// `a == b` (false if either is a NaN; the two zeros are equal).
pub fn eq(tm: &mut Terms, a: T, b: T) -> T {
    let (a, b) = narrow_pair(tm, a, b);
    let o = ordered(tm, a, b);
    let (ka, kb) = (key(tm, a), key(tm, b));
    let c = tm.eq(ka, kb);
    tm.and(o, c)
}

/// Equality of two values of a floating-point type as a C program observes them through that
/// type: the same bits, or both NaN (which NaN an operation returns is left open, see the
/// module documentation).  Exact bit-level formula.
pub fn same_value(tm: &mut Terms, a: T, b: T) -> T {
    if a == b {
        return tm.tru();
    }
    let e = tm.eq(a, b);
    let (na, nb) = (is_nan(tm, a), is_nan(tm, b));
    let both = tm.and(na, nb);
    tm.or(e, both)
}

pub fn unordered(tm: &mut Terms, a: T, b: T) -> T {
    let (a, b) = narrow_pair(tm, a, b);
    let o = ordered(tm, a, b);
    tm.not(o)
}

/// Do these ELF build attributes (`.ARM.attributes`) declare the hard-float calling convention
/// (Tag_ABI_VFP_args other than "base AAPCS")?
pub fn vfp_args(attrs: &[u8]) -> bool {
    // One parser for build attributes: the one that names every tag for the build report.
    crate::detect::build_attributes(attrs)
        .iter()
        .any(|a| a.0 == "Tag_ABI_VFP_args" && a.1 != "soft")
}

// ----- run-time library ---------------------------------------------------------------------------

/// What a soft-float run-time routine leaves behind.
#[non_exhaustive]
pub enum Outcome {
    /// A value in r0 (32 bits) or r1:r0 (64 bits).
    Value(T),
    /// The Z and C flags; every core register but ip and lr is preserved.
    Flags { z: T, c: T },
}

/// The effect of the AEABI / libgcc / compiler-rt floating-point routine `name` called with the
/// given values of r0..r3, or None if `name` is not one.
pub fn runtime_call(tm: &mut Terms, name: &str, r: [T; 4]) -> Option<Outcome> {
    // Operand layout: single precision in r0, r1; double precision in r1:r0, r3:r2.
    let (double, base) = if let Some(n) = name.strip_prefix("__aeabi_") {
        let n = n.strip_prefix('c').filter(|m| m.starts_with(['f', 'd'])).unwrap_or(n);
        (n.starts_with('d'), name)
    } else {
        (name.contains("df"), name)
    };
    let d0 = tm.concat(r[1], r[0]);
    let d1 = tm.concat(r[3], r[2]);
    let (a, b) = if double { (d0, d1) } else { (r[0], r[1]) };
    let b32 = |tm: &mut Terms, c: T| tm.zext(c, 32);
    // libgcc's three-way comparisons: -1, 0, 1, and `nan` when unordered.
    let three_way = |tm: &mut Terms, nan: u64| {
        let (l, e) = (lt(tm, a, b), eq(tm, a, b));
        let g = lt(tm, b, a);
        let (m1, z, p1, n) = (
            tm.konst(32, 0xffff_ffff),
            tm.konst(32, 0),
            tm.konst(32, 1),
            tm.konst(32, nan),
        );
        let x = tm.ite(g, p1, n);
        let x = tm.ite(e, z, x);
        tm.ite(l, m1, x)
    };
    let int_to = |tm: &mut Terms, x: T, signed: bool, w: u8| from_int(tm, x, signed, w);
    let v = match base {
        "__aeabi_fadd" | "__aeabi_dadd" | "__addsf3" | "__adddf3" => fadd(tm, a, b),
        "__aeabi_fsub" | "__aeabi_dsub" | "__subsf3" | "__subdf3" => fsub(tm, a, b),
        "__aeabi_frsub" | "__aeabi_drsub" => fsub(tm, b, a),
        "__aeabi_fmul" | "__aeabi_dmul" | "__mulsf3" | "__muldf3" => fmul(tm, a, b),
        "__aeabi_fdiv" | "__aeabi_ddiv" | "__divsf3" | "__divdf3" => fdiv(tm, a, b),
        "__negsf2" | "__negdf2" | "__aeabi_fneg" | "__aeabi_dneg" => fneg(tm, a),
        "fabsf" => fabs(tm, r[0]),
        "fabs" | "fabsl" => fabs(tm, d0),
        "__aeabi_fcmpeq" | "__aeabi_dcmpeq" => {
            let c = eq(tm, a, b);
            b32(tm, c)
        }
        "__aeabi_fcmplt" | "__aeabi_dcmplt" => {
            let c = lt(tm, a, b);
            b32(tm, c)
        }
        "__aeabi_fcmple" | "__aeabi_dcmple" => {
            let c = le(tm, a, b);
            b32(tm, c)
        }
        "__aeabi_fcmpge" | "__aeabi_dcmpge" => {
            let c = le(tm, b, a);
            b32(tm, c)
        }
        "__aeabi_fcmpgt" | "__aeabi_dcmpgt" => {
            let c = lt(tm, b, a);
            b32(tm, c)
        }
        "__aeabi_fcmpun" | "__aeabi_dcmpun" | "__unordsf2" | "__unorddf2" => {
            let c = unordered(tm, a, b);
            b32(tm, c)
        }
        // Z: equal.  C: clear exactly when the first operand is less.
        "__aeabi_cfcmpeq" | "__aeabi_cfcmple" | "__aeabi_cdcmpeq" | "__aeabi_cdcmple" => {
            let l = lt(tm, a, b);
            return Some(Outcome::Flags {
                z: eq(tm, a, b),
                c: tm.not(l),
            });
        }
        "__aeabi_cfrcmple" | "__aeabi_cdrcmple" => {
            let l = lt(tm, b, a);
            return Some(Outcome::Flags {
                z: eq(tm, a, b),
                c: tm.not(l),
            });
        }
        "__eqsf2" | "__nesf2" | "__ltsf2" | "__lesf2" | "__cmpsf2" | "__eqdf2" | "__nedf2" | "__ltdf2" | "__ledf2"
        | "__cmpdf2" => three_way(tm, 1),
        "__gesf2" | "__gtsf2" | "__gedf2" | "__gtdf2" => three_way(tm, 0xffff_ffff),
        "__aeabi_i2f" | "__floatsisf" => int_to(tm, r[0], true, 32),
        "__aeabi_ui2f" | "__floatunsisf" => int_to(tm, r[0], false, 32),
        "__aeabi_l2f" | "__floatdisf" => int_to(tm, d0, true, 32),
        "__aeabi_ul2f" | "__floatundisf" => int_to(tm, d0, false, 32),
        "__aeabi_i2d" | "__floatsidf" => int_to(tm, r[0], true, 64),
        "__aeabi_ui2d" | "__floatunsidf" => int_to(tm, r[0], false, 64),
        "__aeabi_l2d" | "__floatdidf" => int_to(tm, d0, true, 64),
        "__aeabi_ul2d" | "__floatundidf" => int_to(tm, d0, false, 64),
        "__aeabi_f2iz" | "__fixsfsi" => to_int(tm, r[0], true, 32),
        "__aeabi_f2uiz" | "__fixunssfsi" => to_int(tm, r[0], false, 32),
        "__aeabi_f2lz" | "__fixsfdi" => to_int(tm, r[0], true, 64),
        "__aeabi_f2ulz" | "__fixunssfdi" => to_int(tm, r[0], false, 64),
        "__aeabi_d2iz" | "__fixdfsi" => to_int(tm, d0, true, 32),
        "__aeabi_d2uiz" | "__fixunsdfsi" => to_int(tm, d0, false, 32),
        "__aeabi_d2lz" | "__fixdfdi" => to_int(tm, d0, true, 64),
        "__aeabi_d2ulz" | "__fixunsdfdi" => to_int(tm, d0, false, 64),
        "__aeabi_f2d" | "__extendsfdf2" => ext(tm, r[0]),
        "__aeabi_d2f" | "__truncdfsf2" => trunc(tm, d0),
        _ => return None,
    };
    Some(Outcome::Value(v))
}

/// Parse a C floating constant (without suffix) to the nearest value of `f`.
pub fn parse_literal(f: Fmt, s: &str) -> Option<u64> {
    let lower = s.to_ascii_lowercase();
    if let Some(hex) = lower.strip_prefix("0x") {
        let (mant, exp) = hex.split_once('p')?;
        let exp: i32 = exp.parse().ok()?;
        let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
        if int.is_empty() && frac.is_empty() {
            return None;
        }
        let mut mag: u128 = 0;
        let mut e = exp;
        let mut sticky = false;
        for (i, c) in int.chars().chain(frac.chars()).enumerate() {
            let d = c.to_digit(16)? as u128;
            if mag >> 120 == 0 {
                mag = mag << 4 | d;
                if i >= int.len() {
                    e -= 4;
                }
            } else {
                sticky |= d != 0;
                if i < int.len() {
                    e += 4;
                }
            }
        }
        if mag == 0 {
            return Some(0);
        }
        return Some(f.round_pack(false, mag | sticky as u128, e));
    }
    // The standard library's decimal conversions are correctly rounded.
    if f == F32 {
        lower.parse::<f32>().ok().map(|v| v.to_bits() as u64)
    } else {
        lower.parse::<f64>().ok().map(|v| v.to_bits())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        /// A bit pattern biased towards the interesting corners of the format.
        fn float(&mut self, f: Fmt) -> u64 {
            let r = self.next();
            let w = f.width() as u32;
            let m = mask(w as u8);
            let mant = (1u64 << f.mbits) - 1;
            match r % 16 {
                0 => self.next() & f.sign_bit(),                                        // zeros
                1 => f.inf() | (self.next() & f.sign_bit()),                            // infinities
                2 => f.inf() | (self.next() & m),                                       // mostly NaN
                3 => self.next() & (mant | f.sign_bit()),                               // subnormals
                4 => (self.next() & f.sign_bit()) | (1 + self.next() % 4),              // tiny subnormals
                5 => (self.next() & f.sign_bit()) | (f.inf() - 1 - self.next() % 4),    // near overflow
                6 => (self.next() & f.sign_bit()) | (1 << f.mbits) | (self.next() % 4), // smallest normals
                7 | 8 => {
                    // Small integers and halves.
                    let v = (self.next() % 2048) as f64 / 2.0 - 512.0;
                    if f == F32 {
                        (v as f32).to_bits() as u64
                    } else {
                        v.to_bits()
                    }
                }
                9 | 10 => {
                    // Exponents close to one another, sparse mantissas.
                    let e = (f.bias() as u64 + self.next() % 64 - 32) << f.mbits;
                    let bits = (1u64 << (self.next() % (f.mbits as u64 + 1))) - 1;
                    (self.next() & f.sign_bit()) | e | (bits & mant & self.next())
                }
                _ => self.next() & m,
            }
        }
    }

    fn same(f: Fmt, got: u64, want: u64) -> bool {
        got == want || (f.is_nan(got) && f.is_nan(want))
    }

    /// A natural number of up to 4352 bits: what the exact value of `a * b + c` takes for
    /// binary64 operands, as a multiple of the smallest power of two among them (the
    /// product of two subnormals is a multiple of 2^-2148, and one of the largest numbers
    /// is below 2^2048).
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Wide([u64; Wide::LIMBS]);

    impl Wide {
        const LIMBS: usize = 68;

        /// `v << shift`.
        fn shifted(v: u128, shift: u32) -> Wide {
            let mut w = Wide([0; Wide::LIMBS]);
            let (limb, bit) = ((shift / 64) as usize, shift % 64);
            assert!(limb + 3 <= Wide::LIMBS, "the number fits");
            w.0[limb] = (v << bit) as u64;
            w.0[limb + 1] = ((v << bit) >> 64) as u64;
            // (What the shift within a limb pushed out of the 128 bits.)
            w.0[limb + 2] = if bit == 0 { 0 } else { (v >> (128 - bit)) as u64 };
            w
        }

        fn plus(&self, o: &Wide) -> Wide {
            let (mut w, mut carry) = (Wide([0; Wide::LIMBS]), false);
            for i in 0..Wide::LIMBS {
                let (x, c1) = self.0[i].overflowing_add(o.0[i]);
                let (x, c2) = x.overflowing_add(carry as u64);
                (w.0[i], carry) = (x, c1 || c2);
            }
            assert!(!carry, "the sum fits");
            w
        }

        /// `self - o`, for `o` not above `self`.
        fn minus(&self, o: &Wide) -> Wide {
            let (mut w, mut borrow) = (Wide([0; Wide::LIMBS]), false);
            for i in 0..Wide::LIMBS {
                let (x, b1) = self.0[i].overflowing_sub(o.0[i]);
                let (x, b2) = x.overflowing_sub(borrow as u64);
                (w.0[i], borrow) = (x, b1 || b2);
            }
            assert!(!borrow, "the smaller number is taken from the larger");
            w
        }

        fn above(&self, o: &Wide) -> bool {
            self.0.iter().rev().gt(o.0.iter().rev())
        }

        /// The number of bits: `2^(bits - 1) <= self < 2^bits` (0 for zero).
        fn bits(&self) -> u32 {
            (0..Wide::LIMBS)
                .rev()
                .find(|&i| self.0[i] != 0)
                .map_or(0, |i| i as u32 * 64 + 64 - self.0[i].leading_zeros())
        }

        fn bit(&self, i: u32) -> bool {
            self.0[(i / 64) as usize] >> (i % 64) & 1 == 1
        }

        /// The number without its `drop` lowest bits, which must leave at most 64.
        fn above_bit(&self, drop: u32) -> u64 {
            assert!(self.bits() <= drop + 64);
            let (limb, bit) = ((drop / 64) as usize, drop % 64);
            let next = self.0.get(limb + 1).copied().unwrap_or(0);
            self.0[limb] >> bit | if bit == 0 { 0 } else { next << (64 - bit) }
        }

        /// Whether one of the `count` lowest bits is set.
        fn any_below(&self, count: u32) -> bool {
            let (limb, bit) = ((count / 64) as usize, count % 64);
            self.0[..limb].iter().any(|&l| l != 0) || (bit != 0 && self.0[limb] << (64 - bit) != 0)
        }
    }

    /// `a * b + c` as IEEE 754 defines the fused operation, for finite operands (None for
    /// the others): the exact product and the exact sum, as an integer of as many bits as
    /// they take, rounded once to nearest, ties to even.  Written from the definition and
    /// with nothing of the arithmetic under test (`Fmt::fma`, `unpack`, `round_pack`): it
    /// is what decides between that arithmetic and a host whose library differs from it.
    fn exact_fma(f: Fmt, a: u64, b: u64, c: u64) -> Option<u64> {
        let (ebits, mbits) = (f.ebits, f.mbits as i32);
        let bias = (1i32 << (ebits - 1)) - 1;
        let top = (1u64 << ebits) - 1;
        let sign_bit = 1u64 << (ebits + f.mbits);
        // (sign, m, e): the value is `m * 2^e`.
        let parts = |x: u64| {
            let (e, m) = (x >> f.mbits & top, x & ((1 << f.mbits) - 1));
            let negative = x & sign_bit != 0;
            match e {
                0 => Some((negative, m, 1 - bias - mbits)),
                e if e == top => None,
                e => Some((negative, m | 1 << f.mbits, e as i32 - bias - mbits)),
            }
        };
        let ((sa, ma, ea), (sb, mb, eb), (sc, mc, ec)) = (parts(a)?, parts(b)?, parts(c)?);
        // Product and addend as multiples of 2^low.
        let (sp, low) = (sa != sb, (ea + eb).min(ec));
        let p = Wide::shifted(ma as u128 * mb as u128, (ea + eb - low) as u32);
        let q = Wide::shifted(mc as u128, (ec - low) as u32);
        let (negative, sum) = if sp == sc {
            (sp, p.plus(&q))
        } else if p.above(&q) {
            (sp, p.minus(&q))
        } else {
            // (An exact zero from operands of opposite signs is +0, rounding to nearest.)
            (sc && q.above(&p), q.minus(&p))
        };
        let signed = |bits: u64| if negative { bits | sign_bit } else { bits };
        let n = sum.bits() as i32;
        if n == 0 {
            return Some(signed(0));
        }
        // The leading bit weighs 2^e, and the last place of the result 2^last: that of the
        // subnormal numbers if the value is below the normal ones.
        let (e, emin) = (n - 1 + low, 1 - bias);
        let last = e.max(emin) - mbits;
        let drop = last - low;
        let sig = if drop <= 0 {
            sum.0[0] << -drop
        } else {
            let drop = drop as u32;
            let kept = sum.above_bit(drop);
            let half = sum.bit(drop - 1);
            let below = sum.any_below(drop - 1);
            kept + (half && (below || kept & 1 == 1)) as u64
        };
        if e < emin {
            // (Up to 2^mbits, which is the bit pattern of the smallest normal number.)
            return Some(signed(sig));
        }
        // (Rounded up to the next power of two: one more in the exponent.)
        let (sig, e) = if sig == 2 << mbits { (sig >> 1, e + 1) } else { (sig, e) };
        Some(signed(if e > bias {
            top << mbits
        } else {
            ((e + bias) as u64) << mbits | (sig - (1 << mbits))
        }))
    }

    #[test]
    fn single_precision_matches_the_host() {
        let mut r = Rng(0x9e3779b97f4a7c15);
        for i in 0..1_500_000 {
            let (a, b) = (r.float(F32), r.float(F32));
            let (x, y) = (f32::from_bits(a as u32), f32::from_bits(b as u32));
            let cases = [
                ("add", F32.add(a, b), (x + y).to_bits() as u64),
                ("mul", F32.mul(a, b), (x * y).to_bits() as u64),
                ("div", F32.div(a, b), (x / y).to_bits() as u64),
            ];
            for (name, got, want) in cases {
                assert!(
                    same(F32, got, want),
                    "{i}: {name}({a:#x}, {b:#x}) = {got:#x}, host {want:#x}"
                );
            }
            let want = (x as f64).to_bits();
            assert!(same(F64, F64.convert(F32, a), want), "ext({a:#x})");
            assert_eq!(F32.is_nan(a), x.is_nan());
            // Conversions to integers saturate on the host exactly like the ARM routines.
            assert_eq!(
                apply(FpOp::FToS, 32, 32, a, a),
                (x as i32) as u32 as u64,
                "f2iz({a:#x})"
            );
            assert_eq!(apply(FpOp::FToU, 32, 32, a, a), (x as u32) as u64, "f2uiz({a:#x})");
            assert_eq!(apply(FpOp::FToS, 64, 32, a, a), (x as i64) as u64, "f2lz({a:#x})");
            assert_eq!(apply(FpOp::FToU, 64, 32, a, a), x as u64, "f2ulz({a:#x})");
            assert_eq!(
                int_in_range(F32, a, true, 32),
                x > -2147483904.0 && x < 2147483648.0,
                "{a:#x}"
            );
        }
    }

    #[test]
    fn double_precision_matches_the_host() {
        let mut r = Rng(0xdeadbeefcafef00d);
        for i in 0..1_500_000 {
            let (a, b) = (r.float(F64), r.float(F64));
            let (x, y) = (f64::from_bits(a), f64::from_bits(b));
            let cases = [
                ("add", F64.add(a, b), (x + y).to_bits()),
                ("mul", F64.mul(a, b), (x * y).to_bits()),
                ("div", F64.div(a, b), (x / y).to_bits()),
            ];
            for (name, got, want) in cases {
                assert!(
                    same(F64, got, want),
                    "{i}: {name}({a:#x}, {b:#x}) = {got:#x}, host {want:#x}"
                );
            }
            let want = (x as f32).to_bits() as u64;
            assert!(same(F32, F32.convert(F64, a), want), "trunc({a:#x})");
            assert_eq!(
                apply(FpOp::FToS, 32, 64, a, a),
                (x as i32) as u32 as u64,
                "d2iz({a:#x})"
            );
            assert_eq!(apply(FpOp::FToU, 32, 64, a, a), (x as u32) as u64, "d2uiz({a:#x})");
            assert_eq!(apply(FpOp::FToS, 64, 64, a, a), (x as i64) as u64, "d2lz({a:#x})");
            assert_eq!(apply(FpOp::FToU, 64, 64, a, a), x as u64, "d2ulz({a:#x})");
            assert_eq!(
                int_in_range(F64, a, true, 32),
                x > -2147483649.0 && x < 2147483648.0,
                "{a:#x}"
            );
            assert_eq!(int_in_range(F64, a, false, 32), x > -1.0 && x < 4294967296.0, "{a:#x}");
        }
    }

    #[test]
    fn integer_conversions_match_the_host() {
        let mut r = Rng(0x1234567887654321);
        for _ in 0..1_000_000 {
            let mut v = r.next();
            // Many values with long runs of ones (rounding carries) or few significant bits.
            match r.next() % 4 {
                0 => v >>= r.next() % 64,
                1 => v = (v | (v >> 1)) >> (r.next() % 40),
                2 => v = (1u64 << (r.next() % 64)).wrapping_add(r.next() % 3).wrapping_sub(1),
                _ => {}
            }
            assert_eq!(
                apply(FpOp::SToF, 32, 64, v, v),
                (v as i64 as f32).to_bits() as u64,
                "l2f({v:#x})"
            );
            assert_eq!(
                apply(FpOp::UToF, 32, 64, v, v),
                (v as f32).to_bits() as u64,
                "ul2f({v:#x})"
            );
            assert_eq!(
                apply(FpOp::SToF, 64, 64, v, v),
                (v as i64 as f64).to_bits(),
                "l2d({v:#x})"
            );
            assert_eq!(apply(FpOp::UToF, 64, 64, v, v), (v as f64).to_bits(), "ul2d({v:#x})");
            let w = v & 0xffff_ffff;
            assert_eq!(
                apply(FpOp::SToF, 32, 32, w, w),
                (w as u32 as i32 as f32).to_bits() as u64,
                "i2f({w:#x})"
            );
            assert_eq!(
                apply(FpOp::UToF, 32, 32, w, w),
                (w as u32 as f32).to_bits() as u64,
                "ui2f({w:#x})"
            );
            assert_eq!(
                apply(FpOp::SToF, 64, 32, w, w),
                (w as u32 as i32 as f64).to_bits(),
                "i2d({w:#x})"
            );
        }
    }

    #[test]
    fn literals() {
        assert_eq!(parse_literal(F32, "0.1"), Some(0.1f32.to_bits() as u64));
        assert_eq!(parse_literal(F64, "0.1"), Some(0.1f64.to_bits()));
        assert_eq!(parse_literal(F64, "1e-320"), Some(1e-320f64.to_bits()));
        assert_eq!(parse_literal(F32, "0x1.8p1"), Some(3.0f32.to_bits() as u64));
        assert_eq!(parse_literal(F64, "0x.8p0"), Some(0.5f64.to_bits()));
        assert_eq!(parse_literal(F64, "0X1P-1074"), Some(1));
        assert_eq!(parse_literal(F32, "0x1.fffffffp127"), Some(F32.inf()));
        assert_eq!(parse_literal(F32, "0x1.000001p0"), Some(1.0f32.to_bits() as u64));
        assert_eq!(parse_literal(F32, "0x1.000003p0"), Some(1.0f32.to_bits() as u64 + 2));
    }

    /// The identities the constructors rely on, checked on the software arithmetic.
    #[test]
    fn constructor_identities() {
        let mut r = Rng(0x0f0f0f0f12345678);
        for _ in 0..400_000 {
            for f in [F32, F64] {
                let (a, b) = (r.float(f), r.float(f));
                if f.is_nan(a) || f.is_nan(b) {
                    continue;
                }
                let s = f.sign_bit();
                let two = f.one() + (1 << f.mbits);
                assert_eq!(f.add(a, b), f.add(b, a));
                assert_eq!(f.mul(a, b), f.mul(b, a));
                assert_eq!(f.add(a, s), a, "x + -0");
                assert_eq!(f.mul(a, f.one()), a);
                assert_eq!(f.mul(a, two), f.add(a, a));
                let (p, q) = (f.mul(a ^ s, b), f.mul(a, b));
                assert!(p == q ^ s || f.is_nan(q), "(-a) * b");
                let (p, q) = (f.div(a ^ s, b), f.div(a, b));
                assert!(p == q ^ s || f.is_nan(q), "(-a) / b");
                let (p, q) = (f.div(a, b ^ s), f.div(a, b));
                assert!(p == q ^ s || f.is_nan(q), "a / (-b)");
                // Division by a power of two with an exact reciprocal.
                let c = (r.next() % (f.emax() - 1) + 1) << f.mbits;
                let rc = f.div(f.one(), c);
                if rc >> f.mbits != 0 && rc < f.inf() && f.mul(rc, c) == f.one() {
                    assert_eq!(f.div(a, c), f.mul(a, rc), "{a:#x} / {c:#x}");
                }
            }
            // Double rounding is innocuous for one operation on widened operands.
            let (a, b) = (r.float(F32), r.float(F32));
            if F32.is_nan(a) || F32.is_nan(b) {
                continue;
            }
            let (x, y) = (F64.convert(F32, a), F64.convert(F32, b));
            let narrow = |v: u64| F32.convert(F64, v);
            let ok = |p: u64, q: u64| p == q || (F32.is_nan(p) && F32.is_nan(q));
            assert!(ok(narrow(F64.add(x, y)), F32.add(a, b)));
            assert!(ok(narrow(F64.mul(x, y)), F32.mul(a, b)));
            assert!(ok(narrow(F64.div(x, y)), F32.div(a, b)), "{a:#x} / {b:#x}");
            assert_eq!(narrow(x), a);
            assert_eq!(F64.fits(F32, x), Some(a));
            // Truncation toward zero commutes with widening.
            assert_eq!(apply(FpOp::FToS, 32, 32, a, a), apply(FpOp::FToS, 32, 64, x, x));
            // A 32-bit integer rounds to single precision the same way through double.
            let i = r.next() & 0xffff_ffff;
            assert_eq!(narrow(apply(FpOp::SToF, 64, 32, i, i)), apply(FpOp::SToF, 32, 32, i, i));
            assert_eq!(narrow(apply(FpOp::UToF, 64, 32, i, i)), apply(FpOp::UToF, 32, 32, i, i));
        }
    }

    /// `Fmt::fma` on these operands, checked, and whether the host's `fma` (`host`) is wrong
    /// there.
    ///
    /// For finite operands the result must be the exact one (`exact_fma`), whatever the host
    /// says.  The host's C library is a second witness, not the judge: a result of this
    /// arithmetic can decide a verdict, so where the two differ it is the exact value that
    /// says which is right.  One such difference is known, and only that one is let pass: the
    /// `fma` of musl (as of 1.2.5) returns `x * y + z`, two operations, when `z` is a zero, so
    /// a negative product too small for the format (rounded to -0) and +0 give +0 there,
    /// where the one fused operation gives -0: the exact value is a negative number, and
    /// rounding to nearest keeps its sign (1706 of the 1000000 binary64 samples below; none
    /// with the GNU C library, and none in binary32).
    fn fma_checked(f: Fmt, a: u64, b: u64, c: u64, host: u64) -> bool {
        let got = f.fma(a, b, c);
        let exact = exact_fma(f, a, b, c);
        if let Some(exact) = exact {
            assert_eq!(
                got, exact,
                "fma({a:#x}, {b:#x}, {c:#x}) is not the exact result rounded once (host: {host:#x})"
            );
        }
        if same(f, got, host) {
            return false;
        }
        assert!(
            exact == Some(f.sign_bit()) && host == 0 && c == 0,
            "fma({a:#x}, {b:#x}, {c:#x}) = {got:#x}, host {host:#x}, exact {exact:x?}: a host that is wrong in a \
             way not known here, or (with no exact result: an infinity or a NaN among the operands) one of the two"
        );
        true
    }

    /// The fused multiply-add on operands whose results were computed with exact rational
    /// numbers outside this program (Python's `fractions.Fraction`: the product and the
    /// sum exact, rounded once to nearest, ties to even, at the precision the format has
    /// there), which neither this module nor a C library had a part in: the arithmetic
    /// under test and the exact computation of these tests (`exact_fma`) both give them.
    /// The first are the operands on which musl's `fma` and this arithmetic differ (issue
    /// #241): the arithmetic is right.
    #[test]
    fn fma_rounds_the_exact_result_once() {
        let known = [
            // A negative product below every subnormal number, and +0: -0.
            (
                F64,
                0x000995006382ced2,
                0x8fd36aa72b6f4870,
                0x0000000000000000,
                0x8000000000000000,
            ),
            // The same and -0; and a positive one and -0.
            (
                F64,
                0x000995006382ced2,
                0x8fd36aa72b6f4870,
                0x8000000000000000,
                0x8000000000000000,
            ),
            (
                F64,
                0x000995006382ced2,
                0x0fd36aa72b6f4870,
                0x8000000000000000,
                0x0000000000000000,
            ),
            // Half of the smallest subnormal number (a tie: to even), and just above it.
            (
                F64,
                0x1e60000000000000,
                0x1e50000000000000,
                0x0000000000000000,
                0x0000000000000000,
            ),
            (
                F64,
                0x1e60000000000000,
                0x1e50000000000001,
                0x0000000000000000,
                0x0000000000000001,
            ),
            // One and a half of it, and two and a half: ties, to even.
            (
                F64,
                0x1e60000000000000,
                0x1e50000000000000,
                0x0000000000000001,
                0x0000000000000002,
            ),
            (
                F64,
                0x1e60000000000000,
                0x1e50000000000000,
                0x0000000000000002,
                0x0000000000000002,
            ),
            // Half of the number below twice the smallest normal one: a tie, up to the
            // smallest normal number.
            (
                F64,
                0x001fffffffffffff,
                0x3fe0000000000000,
                0x0000000000000000,
                0x0010000000000000,
            ),
            // (1 + 2^-52)^2 - (1 + 2^-51) = 2^-104, which two operations lose.
            (
                F64,
                0x3ff0000000000001,
                0x3ff0000000000001,
                0xbff0000000000002,
                0x3970000000000000,
            ),
            // Twice the largest number, less the largest (no overflow), and plus 0.
            (
                F64,
                0x7fefffffffffffff,
                0x4000000000000000,
                0xffefffffffffffff,
                0x7fefffffffffffff,
            ),
            (
                F64,
                0x7fefffffffffffff,
                0x4000000000000000,
                0x0000000000000000,
                0x7ff0000000000000,
            ),
            // 3 * 5 - 15 and -3 * 5 + 15: +0.  -0 * 5 + -0: -0; -0 * 5 + +0: +0.
            (
                F64,
                0x4008000000000000,
                0x4014000000000000,
                0xc02e000000000000,
                0x0000000000000000,
            ),
            (
                F64,
                0xc008000000000000,
                0x4014000000000000,
                0x402e000000000000,
                0x0000000000000000,
            ),
            (
                F64,
                0x8000000000000000,
                0x4014000000000000,
                0x8000000000000000,
                0x8000000000000000,
            ),
            (
                F64,
                0x8000000000000000,
                0x4014000000000000,
                0x0000000000000000,
                0x0000000000000000,
            ),
            // 1 - 2^-1200, and 1 - 2^-54 (a tie below a power of two, to even).
            (
                F64,
                0x1a70000000000000,
                0x9a70000000000000,
                0x3ff0000000000000,
                0x3ff0000000000000,
            ),
            (
                F64,
                0x3e10000000000000,
                0xbe70000000000000,
                0x3ff0000000000000,
                0x3ff0000000000000,
            ),
            // 1 + 2^-53 + 2^-105: above a tie by the last bit of the product.
            (
                F64,
                0x3ff0000000000001,
                0x3ca0000000000000,
                0x3ff0000000000000,
                0x3ff0000000000001,
            ),
            // binary32: 2^-240 + 2^-149; a negative product below every subnormal, and +0.
            (F32, 0x03800000, 0x03800000, 0x00000001, 0x00000001),
            (F32, 0x8d800000, 0x0d800000, 0x00000000, 0x80000000),
            // Half of the smallest subnormal number, and one and a half of it.
            (F32, 0x1a000000, 0x1a000000, 0x00000000, 0x00000000),
            (F32, 0x1a000000, 0x1a000000, 0x00000001, 0x00000002),
            // (1 + 2^-23)^2 - (1 + 2^-22) = 2^-46; twice the largest number, less the largest.
            (F32, 0x3f800001, 0x3f800001, 0xbf800002, 0x28800000),
            (F32, 0x7f7fffff, 0x40000000, 0xff7fffff, 0x7f7fffff),
        ];
        for (f, a, b, c, want) in known {
            assert_eq!(f.fma(a, b, c), want, "fma({a:#x}, {b:#x}, {c:#x})");
            assert_eq!(exact_fma(f, a, b, c), Some(want), "exact fma({a:#x}, {b:#x}, {c:#x})");
        }
        // No exact result is given for an infinity or a NaN.
        for special in [F64.inf(), F64.nan(), F64.inf() | F64.sign_bit()] {
            assert_eq!(exact_fma(F64, special, F64.one(), 0), None);
            assert_eq!(exact_fma(F64, F64.one(), special, 0), None);
            assert_eq!(exact_fma(F64, F64.one(), F64.one(), special), None);
        }
    }

    /// Fused multiply-add, square root, rounding to integral values and maxNum / minNum against
    /// the host's implementations (Rust's `mul_add` is a fused multiply-add: the host's
    /// instruction, or the `fma` of its C library).  The fused multiply-add of finite
    /// operands is checked against the exact result first, and that decides where the host
    /// differs: see `fma_checked`.
    #[test]
    fn new_operations_match_the_host() {
        let mut r = Rng(0x2545f4914f6cdd1d);
        let mut host_wrong = 0;
        for _ in 0..1_000_000 {
            let (a, b, c) = (r.float(F32), r.float(F32), r.float(F32));
            let (x, y, z) = (
                f32::from_bits(a as u32),
                f32::from_bits(b as u32),
                f32::from_bits(c as u32),
            );
            host_wrong += fma_checked(F32, a, b, c, x.mul_add(y, z).to_bits() as u64) as u32;
            assert!(same(F32, F32.sqrt(a), x.sqrt().to_bits() as u64), "sqrt {a:#x}");
            let rounds: [(FpOp, f32); 5] = [
                (FpOp::RintEven, x.round_ties_even()),
                (FpOp::RintAway, x.round()),
                (FpOp::RintZero, x.trunc()),
                (FpOp::RintPlus, x.ceil()),
                (FpOp::RintMinus, x.floor()),
            ];
            for (op, v) in rounds {
                assert!(same(F32, F32.round_int(op, a), v.to_bits() as u64), "{op:?} {a:#x}");
            }
            if !x.is_nan() && !y.is_nan() && (x != 0.0 || y != 0.0) {
                assert_eq!(F32.max_min(true, a, b), x.max(y).to_bits() as u64);
                assert_eq!(F32.max_min(false, a, b), x.min(y).to_bits() as u64);
            }
            let (a, b, c) = (r.float(F64), r.float(F64), r.float(F64));
            let (x, y, z) = (f64::from_bits(a), f64::from_bits(b), f64::from_bits(c));
            host_wrong += fma_checked(F64, a, b, c, x.mul_add(y, z).to_bits()) as u32;
            assert!(same(F64, F64.sqrt(a), x.sqrt().to_bits()), "sqrt {a:#x}");
            assert!(same(
                F64,
                F64.round_int(FpOp::RintEven, a),
                x.round_ties_even().to_bits()
            ));
            assert!(same(F64, F64.round_int(FpOp::RintAway, a), x.round().to_bits()));
            assert!(same(F64, F64.round_int(FpOp::RintMinus, a), x.floor().to_bits()));
        }
        // (A host that is wrong as often as right is no witness at all.)
        assert!(host_wrong < 10_000, "the host's fma was wrong {host_wrong} times");
        // maxNum: a quiet NaN loses, a signalling one wins; +0 > -0.
        let (one, qnan, snan) = (F32.one(), F32.nan(), 0x7f80_0001);
        assert_eq!(F32.max_min(true, qnan, one), one);
        assert_eq!(F32.max_min(false, one, qnan), one);
        assert!(F32.is_nan(F32.max_min(true, snan, one)));
        assert_eq!(F32.max_min(true, 0x8000_0000, 0), 0);
        assert_eq!(F32.max_min(false, 0, 0x8000_0000), 0x8000_0000);
    }

    /// The facts `bv::Prover` assumes of every floating-point application hold of `apply`.
    #[test]
    fn prover_lemmas_hold() {
        let mut r = Rng(0x5bd1e995_2545f491);
        for _ in 0..300_000 {
            for f in [F32, F64] {
                let w = f.width();
                let (a, b, c) = (r.float(f), r.float(f), r.float(f));
                let same = |v: u64, x: u64| v == x || (f.is_nan(v) && f.is_nan(x));
                for op in [FpOp::Add, FpOp::Mul, FpOp::Div] {
                    let v = apply(op, w, w, a, b);
                    if f.is_nan(a) || f.is_nan(b) {
                        assert!(f.is_nan(v), "{op:?} {a:#x} {b:#x}");
                    }
                }
                assert!(!(f.is_nan(a) || f.is_nan(b) || f.is_nan(c)) || f.is_nan(f.fma(a, b, c)));
                for op in [
                    FpOp::Sqrt,
                    FpOp::RintEven,
                    FpOp::RintAway,
                    FpOp::RintZero,
                    FpOp::RintPlus,
                    FpOp::RintMinus,
                ] {
                    assert!(!f.is_nan(a) || f.is_nan(apply(op, w, w, a, a)));
                }
                let (one, s) = (f.one(), f.sign_bit());
                assert!(same(apply(FpOp::Mul, w, w, a, one), a));
                assert!(same(apply(FpOp::Mul, w, w, one, a), a));
                assert!(same(apply(FpOp::Mul, w, w, a, one | s), a ^ s));
                assert!(same(apply(FpOp::Mul, w, w, one | s, a), a ^ s));
                assert!(same(apply(FpOp::Div, w, w, a, one), a));
                assert!(same(apply(FpOp::Add, w, w, a, s), a));
                assert!(same(apply(FpOp::Add, w, w, s, a), a));
                // Signs factor out of products and quotients.
                for op in [FpOp::Mul, FpOp::Div] {
                    let v = apply(op, w, w, a, b);
                    for (x, y, flip) in [(a ^ s, b, s), (a, b ^ s, s), (a ^ s, b ^ s, 0)] {
                        assert!(same(apply(op, w, w, x, y), v ^ flip), "{op:?} {a:#x} {b:#x}");
                    }
                }
            }
            let a = r.float(F32);
            assert!(!F32.is_nan(a) || F64.is_nan(apply(FpOp::Ext, 64, 32, a, a)));
            let d = r.float(F64);
            assert!(!F64.is_nan(d) || F32.is_nan(apply(FpOp::Trunc, 32, 64, d, d)));
        }
    }

    #[test]
    fn word_conversion_formulas_match_software_arithmetic() {
        let mut r = Rng(0x3270_ce86_9120_da10);
        for width in [32, 64] {
            let mut tm = Terms::new();
            let x = tm.sym("x", width);
            let Node::Sym(id) = *tm.node(x) else { unreachable!() };
            let mut env = crate::term::Env::default();
            for op in [FpOp::SToF, FpOp::UToF] {
                for f in [F32, F64] {
                    let w = f.width();
                    let bits = conversion_bits(&mut tm, op, x, w).unwrap();
                    let mut check = |n: u64| {
                        let n = n & mask(width);
                        env.syms.insert(id, n);
                        let got = tm.eval(bits, &env, &mut Default::default());
                        assert_eq!(got, apply(op, w, width, n, n), "{op:?} {n:#x}/{width} -> {w}");
                    };
                    for e in 0..width {
                        let base = 1u64 << e;
                        // Even and odd ties, neighbors and significand carries.
                        let half = base >> (f.mbits + 1);
                        for n in [
                            base,
                            base + half,
                            base + 3 * half,
                            base.wrapping_mul(2).wrapping_sub(half),
                        ] {
                            for a in [n.wrapping_sub(1), n, n.wrapping_add(1)] {
                                check(a);
                                check(a.wrapping_neg());
                            }
                        }
                    }
                    for _ in 0..4096 {
                        check(r.next());
                    }
                }
            }
        }
    }

    #[test]
    fn widening_formula_preserves_payload_and_quiets_signalling_nans() {
        let mut tm = Terms::new();
        let x = tm.sym("x", 32);
        let Node::Sym(id) = *tm.node(x) else { unreachable!() };
        let bits = conversion_bits(&mut tm, FpOp::Ext, x, 64).unwrap();
        let mut env = crate::term::Env::default();
        let mut r = Rng(0x3382_a934_17c3_bc41);
        let mut check = |n: u64| {
            env.syms.insert(id, n);
            let got = tm.eval(bits, &env, &mut Default::default());
            assert_eq!(got, F64.convert(F32, n), "widen({n:#x})");
        };
        for sign in [0, F32.sign_bit()] {
            for exp in [0, 1, 127, 254, 255] {
                for frac in [0, 1, 0x3fffff, 0x400000, 0x400001, 0x7fffff] {
                    check(sign | exp << 23 | frac);
                }
            }
            for i in 0..23 {
                check(sign | 1 << i);
            }
        }
        for _ in 0..4096 {
            check(r.float(F32));
        }
    }

    /// The maxNum / minNum formula is `Fmt::max_min`, bit for bit, NaNs included.
    #[test]
    fn max_min_formula() {
        let mut tm = Terms::new();
        let mut r = Rng(0x1234_5678_9abc_def1);
        for f in [F32, F64] {
            let w = f.width();
            let (a, b) = (tm.sym("a", w), tm.sym("b", w));
            let id = |tm: &Terms, t: T| match *tm.node(t) {
                Node::Sym(i) => i,
                _ => unreachable!(),
            };
            let (ia, ib) = (id(&tm, a), id(&tm, b));
            let terms = [max_min(&mut tm, true, a, b), max_min(&mut tm, false, a, b)];
            for _ in 0..200_000 {
                let (x, y) = (r.float(f), r.float(f));
                let mut env = crate::term::Env::default();
                env.syms.insert(ia, x);
                env.syms.insert(ib, y);
                for (max, &t) in [true, false].iter().zip(&terms) {
                    let got = tm.eval(t, &env, &mut Default::default());
                    assert_eq!(got, f.max_min(*max, x, y), "max={max} {x:#x} {y:#x}");
                }
            }
        }
    }

    /// What C11 fixes of `fabs`, `fmax` and `fmin`, stated apart from the formulas:
    /// `c11_fabs` and `c11_max_min` give, whatever the unknown, a value the standard
    /// allows; they give the unknown's value exactly where that is an allowed one (so
    /// every allowed value is given for some unknown, and a routine's result put in place
    /// of the unknown is returned exactly where the routine is right); the two orders of
    /// the arguments give the same; and `c11_open_at` is where more than one value is
    /// allowed.
    #[test]
    fn c11_formulas() {
        let mut tm = Terms::new();
        let mut r = Rng(0x0275_0275_0275_0275);
        for f in [F32, F64] {
            let w = f.width();
            let (a, b, o) = (tm.sym("a", w), tm.sym("b", w), tm.sym("o", w));
            let id = |tm: &Terms, t: T| match *tm.node(t) {
                Node::Sym(i) => i,
                _ => unreachable!(),
            };
            let (ia, ib, io) = (id(&tm, a), id(&tm, b), id(&tm, o));
            let quiet = |x: u64| f.is_nan(x) && x & f.quiet() != 0;
            let signalling = |x: u64| f.is_nan(x) && x & f.quiet() == 0;
            // (The host's order of two numbers.)
            let less = |x: u64, y: u64| {
                if f == F32 {
                    f32::from_bits(x as u32) < f32::from_bits(y as u32)
                } else {
                    f64::from_bits(x) < f64::from_bits(y)
                }
            };
            // 7.12.7.2, F.10.4.2; F.10p11 for a NaN; F.2.1 for a signalling one.
            let abs_allows = |x: u64, v: u64| {
                if signalling(x) {
                    true
                } else if f.is_nan(x) {
                    quiet(v)
                } else {
                    v == x & !f.sign_bit()
                }
            };
            // 7.12.12.2, 7.12.12.3, F.10.9.2, F.10.9.3; F.2.1 for a signalling NaN.
            let allows = |max: bool, x: u64, y: u64, v: u64| {
                if signalling(x) || signalling(y) {
                    true
                } else if f.is_nan(x) && f.is_nan(y) {
                    quiet(v)
                } else if f.is_nan(x) {
                    v == y
                } else if f.is_nan(y) {
                    v == x
                } else if less(x, y) {
                    v == if max { y } else { x }
                } else if less(y, x) {
                    v == if max { x } else { y }
                } else {
                    v == x || v == y
                }
            };
            let fabs_term = c11_fabs(&mut tm, a, o);
            let fabs_open = c11_open_at(&mut tm, if f == F32 { "fabsf" } else { "fabsl" }, &[a]).unwrap();
            let both = [(true, "fmax"), (false, "fmin")].map(|(max, stem)| {
                let name = if f == F32 { format!("{stem}f") } else { stem.to_string() };
                (
                    max,
                    c11_max_min(&mut tm, max, a, b, o),
                    c11_max_min(&mut tm, max, b, a, o),
                    c11_open_at(&mut tm, &name, &[a, b]).unwrap(),
                )
            });
            for _ in 0..100_000 {
                let (x, y) = (r.float(f), r.float(f));
                // (The unknown: often an argument, or one that differs from it in the sign.)
                let v = match r.next() % 8 {
                    0 => x,
                    1 => y,
                    2 => x ^ f.sign_bit(),
                    3 => y ^ f.sign_bit(),
                    4 => x & !f.sign_bit(),
                    _ => r.float(f),
                };
                let mut env = crate::term::Env::default();
                env.syms.insert(ia, x);
                env.syms.insert(ib, y);
                env.syms.insert(io, v);
                let mut eval = |t: T| tm.eval(t, &env, &mut Default::default());
                let got = eval(fabs_term);
                assert!(abs_allows(x, got), "fabs {x:#x}: {got:#x}");
                assert_eq!(got == v, abs_allows(x, v), "fabs {x:#x}: {v:#x}");
                assert_eq!(eval(fabs_open) != 0, f.is_nan(x), "fabs {x:#x}");
                for &(max, t, exchanged, open) in &both {
                    let got = eval(t);
                    assert!(allows(max, x, y, got), "max={max} {x:#x} {y:#x}: {got:#x}");
                    assert_eq!(got == v, allows(max, x, y, v), "max={max} {x:#x} {y:#x}: {v:#x}");
                    assert_eq!(got, eval(exchanged), "max={max} {x:#x} {y:#x} {v:#x}");
                    let zeros = !f.is_nan(x) && !f.is_nan(y) && x != y && !less(x, y) && !less(y, x);
                    let free = signalling(x) || signalling(y) || (f.is_nan(x) && f.is_nan(y)) || zeros;
                    assert_eq!(eval(open) != 0, free, "max={max} {x:#x} {y:#x}");
                }
            }
        }
        // The functions the meaning is for, and the format of each form.
        for (name, sig) in [
            ("fabsf", ("fabs", 1, 32)),
            ("fabs", ("fabs", 1, 64)),
            ("fabsl", ("fabs", 1, 64)),
            ("fmaxf", ("fmax", 2, 32)),
            ("fmax", ("fmax", 2, 64)),
            ("fmaxl", ("fmax", 2, 64)),
            ("fminf", ("fmin", 2, 32)),
            ("fmin", ("fmin", 2, 64)),
            ("fminl", ("fmin", 2, 64)),
        ] {
            assert_eq!(c11_signature(name), Some(sig), "{name}");
        }
        for name in ["sqrtf", "copysign", "fma", "floorl", "abs", "fmaxmag"] {
            assert_eq!(c11_signature(name), None, "{name}");
        }
    }

    #[test]
    fn fma_constructor() {
        let mut tm = Terms::new();
        let (a, b, c) = (tm.sym("a", 32), tm.sym("b", 32), tm.sym("c", 32));
        let na = fneg(&mut tm, a);
        let nb = fneg(&mut tm, b);
        // Operand order and the signs of the factors do not matter; the addend does.
        let x = fma(&mut tm, a, b, c);
        assert_eq!(fma(&mut tm, b, a, c), x);
        assert_eq!(fma(&mut tm, na, nb, c), x);
        assert_eq!(fma(&mut tm, na, b, c), fma(&mut tm, a, nb, c));
        assert_ne!(fma(&mut tm, na, b, c), x);
        // Not the same function as a multiplication followed by an addition.
        let p = fmul(&mut tm, a, b);
        assert_ne!(fadd(&mut tm, p, c), x);
        // a * b + (-0) is the product rounded once.
        let nz = tm.konst(32, F32.sign_bit());
        assert_eq!(fma(&mut tm, a, b, nz), p);
        let one = tm.konst(32, F32.one());
        assert_eq!(fma(&mut tm, a, one, c), fadd(&mut tm, a, c));
    }

    #[test]
    fn runtime_routines() {
        let mut tm = Terms::new();
        let nan = F32.nan();
        let f = |x: f32| x.to_bits() as u64;
        let mut call = |name: &str, a: u64, b: u64| -> (u64, u64) {
            let r = [tm.konst(32, a), tm.konst(32, b), tm.konst(32, 0), tm.konst(32, 0)];
            match runtime_call(&mut tm, name, r).unwrap() {
                Outcome::Value(v) => (tm.as_const(v).unwrap(), 0),
                Outcome::Flags { z, c } => (tm.as_const(z).unwrap(), tm.as_const(c).unwrap()),
            }
        };
        assert_eq!(call("__aeabi_fadd", f(1.5), f(2.25)).0, f(3.75));
        assert_eq!(call("__aeabi_frsub", f(1.5), f(2.25)).0, f(0.75));
        assert_eq!(call("__divsf3", f(1.0), f(4.0)).0, f(0.25));
        assert_eq!(call("__aeabi_fcmplt", f(1.0), f(2.0)).0, 1);
        assert_eq!(call("__aeabi_fcmpge", f(1.0), f(2.0)).0, 0);
        assert_eq!(call("__aeabi_fcmpge", nan, f(2.0)).0, 0);
        assert_eq!(call("__aeabi_fcmpun", nan, f(2.0)).0, 1);
        assert_eq!(call("__aeabi_fcmpeq", f(0.0), f(-0.0)).0, 1);
        // libgcc's three-way results: unordered must make the intended test fail.
        assert_eq!(call("__ltsf2", f(1.0), f(2.0)).0, 0xffff_ffff);
        assert_eq!(call("__lesf2", f(2.0), f(2.0)).0, 0);
        assert_eq!(call("__lesf2", nan, f(2.0)).0, 1);
        assert_eq!(call("__gesf2", f(3.0), f(2.0)).0, 1);
        assert_eq!(call("__gesf2", nan, f(2.0)).0, 0xffff_ffff);
        assert_eq!(call("__unordsf2", f(1.0), nan).0, 1);
        // Flags: Z when equal, C clear exactly when less.
        assert_eq!(call("__aeabi_cfcmple", f(1.0), f(2.0)), (0, 0));
        assert_eq!(call("__aeabi_cfcmple", f(2.0), f(2.0)), (1, 1));
        assert_eq!(call("__aeabi_cfcmple", f(3.0), f(2.0)), (0, 1));
        assert_eq!(call("__aeabi_cfcmpeq", nan, f(2.0)), (0, 1));
        assert_eq!(call("__aeabi_cfrcmple", f(3.0), f(2.0)), (0, 0));
        assert_eq!(call("__aeabi_i2f", 0xffff_fffe, 0).0, f(-2.0));
        assert_eq!(call("__floatunsisf", 0x8000_0000, 0).0, f(2147483648.0));
        assert_eq!(call("__aeabi_f2iz", f(-7.9), 0).0, 0xffff_fff9);
        assert_eq!(call("__fixunssfsi", f(7.9), 0).0, 7);
        assert_eq!(call("__aeabi_f2d", f(0.1), 0).0, (0.1f32 as f64).to_bits());
        // Doubles arrive in register pairs, low word first.
        let d = 2.5f64.to_bits();
        assert_eq!(call("__aeabi_d2f", d & 0xffff_ffff, d >> 32).0, f(2.5));
        assert_eq!(call("__aeabi_d2iz", d & 0xffff_ffff, d >> 32).0, 2);
    }
}
