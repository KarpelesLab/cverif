#![no_std]

#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Byte(pub u8);

#[derive(Clone, Copy)]
#[repr(C)]
pub struct Pair {
    pub first: u8,
    pub last: u32,
}

#[repr(transparent)]
pub struct Generic<T>(pub T);

#[repr(C)]
pub struct Named<T> {
    pub value: T,
    pub mark: u8,
}

#[inline(always)]
fn increment(v: Byte) -> Byte {
    Byte(v.0.wrapping_add(2))
}

#[inline(always)]
fn bump(p: &mut u32) -> Pair {
    let x = *p;
    *p = x.wrapping_add(1);
    Pair {
        first: x as u8,
        last: x ^ 5,
    }
}

#[inline(always)]
fn tuple(v: u32) -> (u32, u16) {
    (v.wrapping_add(1), v as u16)
}

#[inline(always)]
fn replace(x: &mut u8) {
    *x = 7
}

#[unsafe(no_mangle)]
pub fn caller(x: u8) -> u8 {
    increment(Byte(x)).0
}

#[unsafe(no_mangle)]
pub fn once(p: &mut u32) -> u32 {
    bump(p).last
}

#[unsafe(no_mangle)]
pub fn order(p: &mut u32) -> u32 {
    (bump(p).first as u32) ^ bump(p).last
}

#[unsafe(no_mangle)]
pub fn project(v: u32) -> u16 {
    tuple(v).1
}

#[unsafe(no_mangle)]
pub fn side(v: u32, p: &mut u32) -> u32 {
    ({
        *p = v;
        tuple(v)
    })
    .0
}

#[unsafe(no_mangle)]
pub fn choose(a: Pair, b: Pair, t: bool) -> u8 {
    (if t { a } else { b }).first
}

#[unsafe(no_mangle)]
pub fn pick(a: Byte, b: Byte, t: bool) -> u8 {
    (if t { a } else { b }).0
}

#[unsafe(no_mangle)]
pub fn separate(a: Byte, b: Byte, t: bool) -> u8 {
    replace(&mut (if t { a } else { b }).0);
    a.0 ^ b.0
}

#[unsafe(no_mangle)]
pub fn single(x: Generic<u64>) -> Generic<u64> {
    Generic(x.0.wrapping_sub(5))
}

#[unsafe(no_mangle)]
pub fn named(x: u32) -> Named<u32> {
    Named { value: x, mark: 7 }
}

#[unsafe(no_mangle)]
pub fn branch(x: u32, t: bool) -> Named<u32> {
    if t {
        Named { value: x, mark: 1 }
    } else {
        Named { value: 3, mark: 9 }
    }
}
