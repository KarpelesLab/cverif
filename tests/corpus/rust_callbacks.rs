#![no_std]

pub type Transform = fn(u32) -> u32;

#[unsafe(no_mangle)]
pub fn apply(f: Transform, value:u32) -> u32 {
    f(value)
}

#[unsafe(no_mangle)]
pub fn combine(x:u32, y:u32, f:fn(a:u32, b:u32)->u32) -> u32 {
    f(y, x).rotate_left(1)
}

#[unsafe(no_mangle)]
pub fn pick(a:Transform,b:Transform,x:u32) -> u32 {
    let f = if x > 0 { a } else { b };
    f(x)
}

#[unsafe(no_mangle)]
pub fn twice(x:u32, f:Transform) -> u32 { f(f(x)) }

#[unsafe(no_mangle)]
pub fn sink(x:i32, out:extern "C" fn(i32)) { out(x ^ 7) }

#[unsafe(no_mangle)]
pub unsafe fn foreign(f:unsafe extern "C" fn(u32) -> u32, x:u32) -> u32 {
    unsafe { f(x ^ 0x23) }
}

#[inline(always)]
fn change(x:u32)->u32 { x.rotate_left(1) }

#[unsafe(no_mangle)]
pub fn local(x:u32) -> u32 {
    let f: Transform = change;
    f(x)
}

#[unsafe(no_mangle)]
pub fn snapshot(mut old:Transform, new:Transform, value:u32)->u32 {
    let x = old({ old = new; value });
    old(x)
}
