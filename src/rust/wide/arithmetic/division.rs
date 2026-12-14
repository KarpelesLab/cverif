//! Unsigned restoring division. For signed values divide magnitudes and
//! restore signs, including the dividend's sign on a nonzero remainder.

use super::*;

impl Words {
    fn bits(self, tm: &Terms) -> Option<u128> {
        Some(u128::from(tm.as_const(self.lo)?) | u128::from(tm.as_const(self.hi)?) << 64)
    }

    pub(super) fn with_sign(self, tm: &mut Terms, negative: T) -> Self {
        let zero = Self::constant(tm, 0);
        let (neg, _) = zero.add(tm, self, true, false);
        Self::select(tm, negative, neg, self)
    }

    fn push_bit(self, tm: &mut Terms, bit: T) -> Self {
        let carry = tm.lshr_c(self.lo, 63);
        let bit = tm.zext(bit, 64);
        let (lo, hi) = (tm.shl_c(self.lo, 1), tm.shl_c(self.hi, 1));
        Self {
            lo: tm.or(lo, bit),
            hi: tm.or(hi, carry),
        }
    }

    fn unsigned_divide(self, tm: &mut Terms, rhs: Self, rem: bool) -> Self {
        let zero = Self::constant(tm, 0);
        if let Some(n) = rhs.bits(tm) {
            if n == 0 {
                // The wrapped value is unobservable: checked arithmetic
                // returns None and all other modes require a nonzero divisor.
                return zero;
            }
            if n.is_power_of_two() {
                if rem {
                    let mask = Self::constant(tm, n - 1);
                    return Self {
                        lo: tm.and(self.lo, mask.lo),
                        hi: tm.and(self.hi, mask.hi),
                    };
                }
                let amount = Self::constant(tm, u128::from(n.trailing_zeros()));
                return self.shift(tm, amount, false, false).0;
            }
        }
        if self.hi == zero.hi && rhs.hi == zero.hi {
            let narrow = tm.ubound(self.lo, 0) <= u64::from(u32::MAX) && tm.ubound(rhs.lo, 0) <= u64::from(u32::MAX);
            let width = if narrow { 32 } else { 64 };
            let (x, y) = (tm.trunc(self.lo, width), tm.trunc(rhs.lo, width));
            let n = if rem { tm.urem(x, y) } else { tm.udiv(x, y) };
            return Self {
                lo: tm.zext(n, 64),
                hi: zero.hi,
            };
        }
        // With a known divisor the prefix shorter than its significant
        // width is already a remainder. Skip those leading zero quotient bits.
        let bits = rhs.bits(tm).map_or(128, |n| n.leading_zeros() + 1);
        let mut q = zero;
        let mut r = if bits == 128 {
            zero
        } else {
            let count = Self::constant(tm, u128::from(bits));
            self.shift(tm, count, false, false).0
        };
        for i in (0..bits as u8).rev() {
            // r is bounded by the prefix seen so far. It contains at
            // most 127 bits before fetching the last dividend bit.
            let word = if i >= 64 { self.hi } else { self.lo };
            let bit = tm.extract(word, i % 64, 1);
            r = r.push_bit(tm, bit);
            let (trial, fit) = r.add(tm, rhs, true, false);
            r = Self::select(tm, fit, trial, r);
            if !rem {
                q = q.push_bit(tm, fit);
            }
        }
        if rem { r } else { q }
    }

    pub(super) fn divide(self, tm: &mut Terms, rhs: Self, rem: bool, signed: bool) -> (Self, T) {
        let divisor = tm.or(rhs.lo, rhs.hi);
        let nz = tm.nonzero(divisor);
        if !signed {
            return (self.unsigned_divide(tm, rhs, rem), nz);
        }
        let (xs, ys) = (self.sign(tm), rhs.sign(tm));
        let (x, y) = (self.magnitude(tm), rhs.magnitude(tm));
        let magnitude = x.unsigned_divide(tm, y, rem);
        let sign = if rem { xs } else { tm.xor(xs, ys) };
        let value = magnitude.with_sign(tm, sign);
        let min = Self::constant(tm, i128::MIN as u128);
        let (hi, lo) = (tm.eq(self.hi, min.hi), tm.eq(self.lo, min.lo));
        let left = tm.and(hi, lo);
        let both = tm.and(rhs.hi, rhs.lo);
        let ones = tm.konst(64, u64::MAX);
        let right = tm.eq(both, ones);
        let overflow = tm.and(left, right);
        let fits = tm.not(overflow);
        (value, tm.and(nz, fits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbolic_division_matches_native_values() {
        use crate::term::{Env, Node};
        let mut tm = Terms::new();
        let a = Words {
            lo: tm.sym("lo", 64),
            hi: tm.sym("hi", 64),
        };
        let b = Words {
            lo: tm.sym("dl", 64),
            hi: tm.sym("dh", 64),
        };
        let (q, _) = a.divide(&mut tm, b, false, false);
        let (r, _) = a.divide(&mut tm, b, true, false);
        for (x, y) in [
            (u128::MAX, 1),
            (u128::MAX, 3),
            (u128::MAX, 1 << 64),
            (u128::MAX, (1 << 64) + 1),
            ((1 << 127) + 7, (1 << 127) + 9),
            (0x9fee74a0b329f602_07ec3035a42628cb, 0x0134012542000087_716c015ef35049fe),
        ] {
            let mut env = Env::default();
            for (word, value) in [(a.lo, x), (a.hi, x >> 64), (b.lo, y), (b.hi, y >> 64)] {
                let Node::Sym(id) = *tm.node(word) else { unreachable!() };
                env.syms.insert(id, value as u64);
            }
            let mut memo = Default::default();
            let mut eval = |v: Words| {
                u128::from(tm.eval(v.lo, &env, &mut memo)) | u128::from(tm.eval(v.hi, &env, &mut memo)) << 64
            };
            assert_eq!(eval(q), x / y);
            assert_eq!(eval(r), x % y);
        }
    }

    #[test]
    fn quotient_remainder_and_overflow_match_rust() {
        let cases = [
            0,
            1,
            2,
            3,
            9,
            u64::MAX as u128,
            1 << 64,
            (1 << 64) + 5,
            1 << 95,
            (1 << 94) + 33,
            i128::MAX as u128,
            i128::MIN as u128,
            (1 << 127) + 1,
            0xe6d022be998999f2_27361ccbd52a7831,
            u128::MAX - 1,
            u128::MAX,
        ];
        let mut tm = Terms::new();
        for a in cases {
            for b in cases {
                let x = Words::constant(&mut tm, a);
                let y = Words::constant(&mut tm, b);
                let (i, j) = (a as i128, b as i128);
                for (rem, signed, expected) in [
                    (false, false, a.checked_div(b)),
                    (true, false, a.checked_rem(b)),
                    (false, true, i.checked_div(j).map(|n| n as u128)),
                    (true, true, i.checked_rem(j).map(|n| n as u128)),
                ] {
                    let (value, ok) = x.divide(&mut tm, y, rem, signed);
                    assert_eq!(tm.as_const(ok), Some(u64::from(expected.is_some())));
                    if let Some(n) = expected {
                        assert_eq!(value.bits(&tm), Some(n), "{a} / {b}");
                    } else if b != 0 {
                        // MIN / -1 is the unique wrapped signed overflow.
                        assert_eq!(value.bits(&tm), Some(if rem { 0 } else { i128::MIN as u128 }));
                    }
                }
            }
        }
    }
}
