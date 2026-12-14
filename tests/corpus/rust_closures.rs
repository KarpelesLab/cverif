#![no_std]

#[unsafe(no_mangle)]
pub fn captured(x:u32, y:u32) -> u32 {
    let compute = |a| a ^ y;
    let y = x.rotate_right(3);
    compute(x).wrapping_add(y)
}

#[unsafe(no_mangle)]
pub fn snapshot(mut x:u32, y:u32) -> u32 {
    let f = move || x;
    x ^= y;
    f().wrapping_add(x)
}

#[unsafe(no_mangle)]
pub fn pair_args(x:u32, y:u32) -> u32 {
    let f = |a:u32, b:u32| -> u32 { a.rotate_left(6) ^ b };
    f(x,y).wrapping_sub(f(y,x))
}

#[unsafe(no_mangle)]
pub fn transform(x:u32, mask:u32) -> u32 {
    x.checked_add(1).map(|v| v ^ mask).unwrap_or(8)
}

#[unsafe(no_mangle)]
pub fn fallback(x:u32, y:u32) -> u32 {
    x.checked_sub(y).unwrap_or_else(|| y.wrapping_sub(x))
}

#[unsafe(no_mangle)]
pub fn chain(x:u32, y:u32) -> u32 {
    x.checked_add(y).and_then(|n| n.checked_mul(2)).unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn predicate(x:u32) -> bool {
    x.checked_mul(3).is_some_and(|v| v > 7)
}
