//! Unsigned long division by a normalized divisor, using base 2^16
//! quotient digits. A direct solver query for r < d can be expensive
//! when r contains the products of several corrected digit estimates.
//!
//! Build the quotient and remainder of the mathematical algorithm in
//! the executor's term language. Every choice must be justified by the
//! path condition and all four returned words must be identical terms.
//! This check runs before the executor restores each opaque quotient
//! to its actual unsigned division. An opaque term is usable only for
//! its exact dividend and divisor, which may themselves involve earlier
//! quotients. No code address, register allocation or symbol is assumed.

use crate::term::{T, Terms};

struct Path<'a> {
    tm: &'a mut Terms,
    conditions: &'a [T],
    divisions: &'a [(T, T, T)],
}

impl Path<'_> {
    fn holds(&mut self, test: T) -> Option<bool> {
        if self.tm.is_true(test) || self.conditions.contains(&test) {
            return Some(true);
        }
        if self.tm.is_false(test) || self.conditions.contains(&self.tm.not(test)) {
            return Some(false);
        }
        None
    }

    /// With B = 2^16, divide x B + y by D = h B + l where x < D,
    /// y < B and B/2 <= h < B. Let a = floor(x/h) <= B+1. Then
    ///
    ///   x B + y - a D = ((x mod h) B + y) - a l = t - m.
    ///
    /// Both t < h B <= D and m <= (B+1)(B-1) < 2^32 fit a word.
    /// As 2D >= 2^32, adding D at most twice suffices to bring the
    /// remainder into [0,D). A carry on the first addition means
    /// t+D > m. The final subtraction is exact modulo 2^32 and the
    /// corrected quotient is a digit because x B + y < D B.
    fn digit(&mut self, x: T, y: T, d: T) -> Option<(T, T)> {
        let h = self.tm.lshr_c(d, 16);
        let l = self.tm.trunc(d, 16);
        let l = self.tm.zext(l, 32);
        let mut a = self
            .divisions
            .iter()
            .find(|&&(_, n, b)| n == x && b == h)
            .map(|&(q, _, _)| q)
            .unwrap_or_else(|| self.tm.udiv(x, h));
        let p = self.tm.mul(a, h);
        let rem = self.tm.sub(x, p);
        let hi = self.tm.shl_c(rem, 16);
        let mut t = self.tm.or(hi, y);
        let m = self.tm.mul(a, l);
        let under = self.tm.ult(t, m);
        if self.holds(under)? {
            let u = self.tm.zext(t, 33);
            let v = self.tm.zext(d, 33);
            let sum = self.tm.add(u, v);
            let carry = self.tm.extract(sum, 32, 1);
            t = self.tm.trunc(sum, 32);
            a = self.tm.add_const(a, u32::MAX as u64);
            let under = self.tm.ult(t, m);
            if !self.holds(carry)? && self.holds(under)? {
                t = self.tm.add(t, d);
                a = self.tm.add_const(a, u32::MAX as u64);
            }
        }
        Some((a, self.tm.sub(t, m)))
    }

    /// Divide two words by one normalized word d. The high input
    /// word is below d, hence the two quotient digits fit one word.
    fn word(&mut self, hi: T, lo: T, d: T) -> Option<(T, T)> {
        let top = self.tm.lshr_c(lo, 16);
        let low = self.tm.trunc(lo, 16);
        let low = self.tm.zext(low, 32);
        let (q1, r) = self.digit(hi, top, d)?;
        let (q0, r) = self.digit(r, low, d)?;
        let qhi = self.tm.shl_c(q1, 16);
        Some((self.tm.or(qhi, q0), r))
    }

    /// Shift by s and bring in the top s bits of the lower word.
    fn shift(&mut self, hi: T, lo: T, s: T, back: T) -> T {
        let upper = self.tm.shl(hi, s);
        let lower = self.tm.lshr(lo, back);
        self.tm.or(upper, lower)
    }

    /// Compute x-y, propagating the carry from subtracting the low words.
    fn subtract(&mut self, x: (T, T), y: (T, T)) -> (T, T) {
        let lo = self.tm.sub(x.0, y.0);
        let borrow = self.tm.ult(x.0, y.0);
        let carry = self.tm.not(borrow);
        let inv = self.tm.not(y.1);
        let lhs = self.tm.zext(x.1, 33);
        let rhs = self.tm.zext(inv, 33);
        let carry = self.tm.zext(carry, 33);
        let sum = self.tm.add(lhs, rhs);
        let sum = self.tm.add(sum, carry);
        (lo, self.tm.trunc(sum, 32))
    }

    fn result(&mut self, regs: &[T; 16]) -> Option<[T; 4]> {
        let [n0, n1, d0, d1, ..] = *regs;
        let zero = self.tm.konst(32, 0);
        let small = self.tm.eq(d1, zero);
        let small = self.holds(small)?;
        let high = if small { d0 } else { d1 };
        let bits = self.tm.clz(high);
        let full = self.tm.eq(bits, zero);
        let s = self.tm.trunc(bits, 8);
        let s = self.tm.zext(s, 32);
        let width = self.tm.konst(32, 32);
        let back = self.tm.sub(width, bits);
        let back = self.tm.trunc(back, 8);
        let back = self.tm.zext(back, 32);
        let low = self.tm.shl(n0, s);
        let mid = self.shift(n1, n0, s, back);
        let top = self.tm.lshr(n1, back);
        if small {
            // d0 is nonzero by the contract. Scale both operands by
            // 2^s so that the divisor's leading bit is one. Divide the
            // three normalized numerator words from the top down.
            let short = self.tm.ult(n1, d0);
            let short = self.holds(short)?;
            // d1 = 0 here. Code can compare the shift to that word
            // or to an immediate zero.
            let alt = self.tm.eq(bits, d1);
            let unshifted = self.holds(full).or_else(|| self.holds(alt))?;
            let (q1, x, y, d) = if unshifted {
                if short {
                    (zero, n1, n0, d0)
                } else {
                    (self.tm.konst(32, 1), self.tm.sub(n1, d0), n0, d0)
                }
            } else {
                let d = self.tm.shl(d0, s);
                if short {
                    // n1 < d0 guarantees top = 0 and mid < d.
                    (zero, mid, low, d)
                } else {
                    // top < 2^s <= 2^31 <= d.
                    let (q1, r) = self.word(top, mid, d)?;
                    (q1, r, low, d)
                }
            };
            let (q0, r) = self.word(x, y, d)?;
            return Some([q0, q1, self.tm.lshr(r, s), zero]);
        }
        // For a two-word divisor with s = 0 the quotient is at most
        // one. Leave this simple comparison to the general proof.
        if self.holds(full)? {
            return None;
        }
        // In base W = 2^32, D = d * W + l is the normalized divisor.
        // First divide the top two numerator words by d, giving q and
        // r. The residual is then r*W + low - q*l, already below D.
        // One correction suffices. Indeed top < 2^s and d >= W/2,
        // so q < 2^(s+1). As l is a multiple of 2^s, q*l is below
        // 2^(s+1) * (W - 2^s) <= W^2/2 <= D. Subtractions modulo
        // W^2 suffice because the final residual lies in [0,D).
        let d = self.shift(d1, d0, s, back);
        let l = self.tm.shl(d0, s);
        let (mut q, r) = self.word(top, mid, d)?;
        let a = self.tm.zext(q, 64);
        let b = self.tm.zext(l, 64);
        let product = self.tm.mul(a, b);
        let mut p = (self.tm.trunc(product, 32), self.tm.extract(product, 32, 32));
        let less = self.tm.ult(r, p.1);
        let equal = self.tm.eq(r, p.1);
        let low_less = self.tm.ult(low, p.0);
        if self.holds(less)? || self.holds(equal)? && self.holds(low_less)? {
            p = self.subtract(p, (l, d));
            q = self.tm.add_const(q, u32::MAX as u64);
        }
        let (r0, r1) = self.subtract((low, r), p);
        let lo = self.shift(r1, r0, back, s);
        let hi = self.tm.lshr(r1, s);
        Some([q, zero, lo, hi])
    }
}

pub(super) fn matches(
    tm: &mut Terms,
    regs: &[T; 16],
    divisions: &[(T, T, T)],
    conditions: &[T],
    returned: &[T; 16],
) -> bool {
    let mut path = Path {
        tm,
        conditions,
        divisions,
    };
    let Some(words) = path.result(regs) else { return false };
    if words == returned[..4] {
        return true;
    }
    // A path with a zero high word and no normalization can restore
    // the remainder by shifting it by either of those known zeros.
    let zero = path.tm.konst(32, 0);
    let small = path.tm.eq(regs[3], zero);
    let bits = path.tm.clz(regs[2]);
    let full = path.tm.eq(bits, zero);
    if path.holds(small) != Some(true) || path.holds(full) != Some(true) {
        return false;
    }
    let map = [(regs[3], zero), (bits, zero)].into();
    let mut memo = std::collections::HashMap::new();
    words
        .into_iter()
        .zip(returned)
        .all(|(expect, &got)| path.tm.subst(expect, &map, &mut memo) == path.tm.subst(got, &map, &mut memo))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(tm: &mut Terms, x: u64, y: u64) -> [T; 16] {
        let mut regs = [tm.konst(32, 0); 16];
        regs[..4].copy_from_slice(&[x, x >> 32, y, y >> 32].map(|v| tm.konst(32, v)));
        regs
    }

    fn check(n: u64, d: u64) {
        let mut tm = Terms::new();
        let input = words(&mut tm, n, d);
        let output = words(&mut tm, n / d, n % d);
        assert!(matches(&mut tm, &input, &[], &[], &output), "{n:#x} / {d:#x}");
    }

    #[test]
    fn normalized_division_at_each_shift() {
        // Either one or two nonzero words, including a quotient
        // estimate that is one too large when n = d - 1.
        for bit in 0..63 {
            let base = 1u64 << bit;
            for d in [base, base | (base - 1), base | (0x1c7b_85d4_2991_fca7 & (base - 1))] {
                for n in [0, d - 1, d, d + 1, 0xdaa7_f4c0_2bc1_8acd, u64::MAX] {
                    check(n, d);
                }
            }
        }
        // Correct the first estimate once, twice, and once with a
        // carry out of the 32-bit addition, respectively.
        for n in [0x1234_1a02_323b_0000, 0x666c_3c87_1812_0000, 0x5060_7fff_2ef9_0000] {
            check(n, 0x8000_ffff);
        }
    }

    #[test]
    fn every_return_word_and_branch_is_required() {
        let mut tm = Terms::new();
        let n = 0x666c_3c87_1812_0000;
        let d = 0x8000_ffff;
        let mut input = words(&mut tm, n, d);
        let output = words(&mut tm, n / d, n % d);
        for i in 0..4 {
            let mut wrong = output;
            wrong[i] = tm.add_const(wrong[i], 1);
            assert!(!matches(&mut tm, &input, &[], &[], &wrong));
        }
        input[3] = tm.sym("high", 32);
        let zero = tm.konst(32, 0);
        let small = tm.eq(input[3], zero);
        assert!(!matches(&mut tm, &input, &[], &[], &output));
        assert!(matches(&mut tm, &input, &[], &[small], &output));
    }
}
