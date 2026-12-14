#![no_std]

#[unsafe(no_mangle)]
pub fn sum_opt(a:u32,b:u32)->Option<u32> {
    a.checked_add(b)
}

#[unsafe(no_mangle)]
pub fn opt_arg(a:Option<u32>)->u32 {
    a.unwrap_or(4)
}

#[unsafe(no_mangle)]
pub fn signed_arg(a:Option<i32>)->i32 {
    match a {
        None => -1,
        Some(v) => v ^ 42,
    }
}

#[unsafe(no_mangle)]
pub fn chain_checked(a:u32,b:u32)->Option<u32> {
    let n = a.checked_sub(b)?;
    let x: u32 = n.checked_add(3)?;
    Some(x ^ b)
}

#[unsafe(no_mangle)]
pub fn forward(a:Option<u32>,b:u32)->Option<u32> {
    let n = a?;
    if n == 0 { return None; }
    Some(b / n)
}

#[unsafe(no_mangle)]
pub fn call_small(x:u32)->u32 {
    small(x).unwrap_or(10)
}

#[inline(always)]
fn small(x:u32)->Option<u32> {
    if x < 10 {Some(x)} else {None}
}
