#![no_std]
use core::cmp::Ordering;

#[inline(always)]
fn go<T: Ord>(x: T, y: T) -> Ordering {
    x.cmp(&y)
}

#[inline(always)]
fn part<T: PartialOrd>(x: T, y: T) -> bool {
    x.partial_cmp(&y).is_some()
}

mod comparison {
    use core::cmp::Ord as Total;

    #[inline(always)]
    pub fn first<'a, T: Copy>(x: &'a T, y: &T) -> bool
    where
        T: Total + 'a,
    {
        let p = x;
        p.cmp(y).is_lt()
    }
}

#[inline(always)]
fn later<T: core::cmp::Ord>(x: T, y: T) -> bool {
    let z = &x;
    z.partial_cmp(&y).unwrap_or(Ordering::Equal).is_gt()
}

#[inline(always)]
fn choose<T: Copy + Ord>(x: T, y: T) -> T {
    let z = x;
    z.min(y)
}

#[inline(always)]
fn limit<T: Ord>(x: T, lo: T, hi: T) -> T {
    x.clamp(lo, hi)
}

#[inline(always)]
fn either<T: PartialOrd<T>, U: Ord>(a: T, b: T, c: U, d: U) -> bool {
    a.partial_cmp(&b).unwrap_or(Ordering::Less).then(c.cmp(&d)).is_ge()
}

#[inline(always)]
fn via_trait<T: Ord>(x: T, y: T) -> Ordering {
    <T as Ord>::cmp(&x, &y)
}

#[inline(always)]
fn via_type<T: PartialEq>(x: T, y: T) -> bool {
    T::eq(&x, &y)
}

#[inline(always)]
fn via_parent<T: Ord>(x: T, y: T) -> bool {
    <T as core::cmp::PartialOrd>::ge(&x, &y)
}

#[inline(always)]
fn predicate<T: PartialOrd>(x: &T, y: &T) -> bool {
    x.le(y) && x.ne(y)
}

#[unsafe(no_mangle)]
pub fn generic(x: u32, y: u32) -> Ordering {
    go(x, y)
}

#[unsafe(no_mangle)]
pub fn has(x: i32, y: i32) -> bool {
    part(x, y)
}

#[unsafe(no_mangle)]
pub fn borrowed(x: &i16, y: &i16) -> bool {
    comparison::first(x, y)
}

#[unsafe(no_mangle)]
pub fn inherited(x: char, y: char) -> bool {
    later(x, y)
}

#[unsafe(no_mangle)]
pub fn smaller(x: i32, y: i32) -> i32 {
    choose(x, y)
}

#[unsafe(no_mangle)]
pub fn bounded(x: i16) -> i16 {
    limit(x, -90i16, 4i16)
}

#[unsafe(no_mangle)]
pub fn tiebreak(a: u32, b: u32, c: u32, d: u32) -> bool {
    either(a, b, c, d)
}

#[unsafe(no_mangle)]
pub fn qualified(x: u32, y: u32) -> Ordering {
    via_trait(x, y)
}

#[unsafe(no_mangle)]
pub fn same(x: i16, y: i16) -> bool {
    via_type(x, y)
}

#[unsafe(no_mangle)]
pub fn at_least(x: i16, y: i16) -> bool {
    via_parent(x, y)
}

#[unsafe(no_mangle)]
pub fn before(x: &u32, y: &u32) -> bool {
    predicate(x, y)
}
