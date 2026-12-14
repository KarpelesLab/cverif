//! Rust-specific floating methods. Comparisons use IEEE ordering, including
//! unordered NaNs and equal signed zeros. Bit-preserving methods keep the
//! exact input encoding even for signaling NaNs.

use crate::fp;
use crate::term::{T, Terms};

pub(super) fn clamp(tm: &mut Terms, args: &[(T, bool)]) -> Option<(T, T)> {
    let [(x, _), (lo, _), (hi, _)] = *args else { return None };
    let valid = fp::le(tm, lo, hi);
    let below = fp::lt(tm, x, lo);
    let above = fp::lt(tm, hi, x);
    let upper = tm.ite(above, hi, x);
    Some((tm.ite(below, lo, upper), valid))
}

fn adjacent(tm: &mut Terms, x: T, up: bool) -> T {
    let w = tm.width(x);
    let fmt = fp::Fmt::of(w);
    let sign = if up { 0 } else { fmt.sign_bit() };
    let end = tm.konst(w, fmt.inf() | sign);
    let (infinite, nan) = (tm.eq(x, end), fp::is_nan(tm, x));
    let unchanged = tm.or(infinite, nan);
    // Both signs of zero have the same successor and predecessor.
    // For negative encodings the direction of the increment reverses.
    let zero = tm.konst(w, 0);
    let mag = fp::fabs(tm, x);
    let is_zero = tm.eq(mag, zero);
    let tiny = tm.konst(w, sign | 1);
    let negative = tm.extract(x, w - 1, 1);
    let (plus, minus) = (tm.add_const(x, 1), tm.add_const(x, u64::MAX));
    let next = if up {
        tm.ite(negative, minus, plus)
    } else {
        tm.ite(negative, plus, minus)
    };
    let next = tm.ite(is_zero, tiny, next);
    tm.ite(unchanged, x, next)
}

pub(super) fn eval(tm: &mut Terms, method: &str, args: &[(T, bool)]) -> Option<T> {
    let x = args.first()?.0;
    let w = tm.width(x);
    let fmt = fp::Fmt::of(w);
    Some(match method {
        "next_up" | "next_down" => adjacent(tm, x, method == "next_up"),
        "total_cmp" => {
            // Compare transformed encodings as signed integers. Negative
            // encodings run in reverse order, including the NaN payload.
            let key = |tm: &mut Terms, v: T| {
                let sign = tm.ashr_c(v, u32::from(w - 1));
                let flip = tm.lshr_c(sign, 1);
                tm.xor(v, flip)
            };
            let (a, b) = (key(tm, x), key(tm, args.get(1)?.0));
            let (less, equal) = (tm.slt(a, b), tm.eq(a, b));
            let (lt, eq, gt) = (tm.konst(8, 255), tm.konst(8, 0), tm.konst(8, 1));
            let ge = tm.ite(equal, eq, gt);
            tm.ite(less, lt, ge)
        }
        "signum" => {
            let nan = fp::is_nan(tm, x);
            let default = tm.konst(w, fmt.nan());
            let one = tm.konst(w, fmt.one());
            let unit = fp::copysign(tm, one, x);
            tm.ite(nan, default, unit)
        }
        "max" | "min" => {
            // Unlike VMINNM/VMAXNM, a single signaling NaN loses to
            // the numeric operand. Ties select the right operand.
            let y = args.get(1)?.0;
            let (nx, ny) = (fp::is_nan(tm, x), fp::is_nan(tm, y));
            let better = if method == "max" {
                fp::lt(tm, y, x)
            } else {
                fp::lt(tm, x, y)
            };
            let take_x = tm.or(ny, better);
            let choice = tm.ite(take_x, x, y);
            tm.ite(nx, y, choice)
        }
        _ => return None,
    })
}
