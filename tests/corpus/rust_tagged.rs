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

#[unsafe(no_mangle)]
pub fn result(x:u32)->Result<u32,i32> {
    if x < 100 { Ok(x ^ 5) } else {Err(-2)}
}

#[unsafe(no_mangle)]
pub fn result_argument(n: Result<u32,u32>)->u32 {
    n.unwrap_or(7)
}

#[unsafe(no_mangle)]
pub fn result_match(n:Result<u32,i32>)->u32 {
    match n {
        Ok(x) if x < 100 => x,
        Ok(_) => 100,
        Err(code) => code as u32,
    }
}

#[unsafe(no_mangle)]
pub fn result_question(n:Result<u32,i32>, mask:u32)->Result<u32,i32> {
    let value = n?;
    Ok(value ^ mask)
}

#[unsafe(no_mangle)]
pub fn error_branch(n:Result<i32,u32>)->u32 {
    if let Err(code) = n {
        code.wrapping_add(1)
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub fn local_result(x:u32)->u32 {
    let result: Result<u32,u32> = if x != 0 { Ok(x) } else { Err(1) };
    result.err().unwrap_or(42)
}

#[unsafe(no_mangle)]
pub fn nested_question(a: u32, b: u32) -> Option<u32> {
    Some(a.checked_sub(b)?.checked_add(5)? ^ b)
}

#[unsafe(no_mangle)]
pub fn conditional_question(a: Result<u32, i32>, choose: u32) -> Result<u32, i32> {
    Ok(if choose > 2 { a? ^ choose } else { 7 })
}

#[unsafe(no_mangle)]
pub fn lazy_question(a: Option<u32>, b: u32) -> Option<u32> {
    Some((b == 0 || a? > b) as u32)
}

#[unsafe(no_mangle)]
pub fn field_question(mut x: u32, y: u32) -> Option<u32> {
    let (before, after) = (x, { x ^= 1; x.checked_add(y) }?);
    Some(before ^ after)
}

#[unsafe(no_mangle)]
pub fn present_or_shadow(x: u32, y: u32) -> u32 {
    let Some(x) = x.checked_sub(y) else { return x; };
    x.rotate_left(1)
}

#[unsafe(no_mangle)]
pub fn recover_code(x: Result<i32, u32>) -> u32 {
    let Err(code) = x else { return 5 };
    code.wrapping_add(1)
}

#[unsafe(no_mangle)]
pub fn choose_ok(x: Result<u32, i32>) -> u32 {
    let Ok(mut y) = x else { return 0 };
    y ^= 7;
    y
}

#[unsafe(no_mangle)]
pub fn check_value(x:u32) -> Result<(),u32> {
    if x > 15 { Err(x) } else { Ok(()) }
}

#[unsafe(no_mangle)]
pub fn nonzero(x:u32) -> Result<u32,()> {
    if x == 0 { Err(()) } else { Ok(x) }
}

#[unsafe(no_mangle)]
pub fn invert_status(a:Result<(),i32>) -> Result<i32,()> {
    match a { Ok(()) => Err(()), Err(code) => Ok(code) }
}

#[unsafe(no_mangle)]
pub fn code_or_zero(a:Result<u32,()>) -> u32 {
    match a { Err(()) => 0, Ok(code) => code }
}

#[unsafe(no_mangle)]
pub fn after_check(a:Result<(),i32>, y:u32) -> Result<u32,i32> {
    a?;
    Ok(y ^ 8)
}

#[unsafe(no_mangle)]
pub fn accumulate(a:Result<u32,()>, y:&mut u32) -> Result<(),u32> {
    let Ok(v) = a else { return Err(42) };
    Ok({ *y = v; })
}

#[unsafe(no_mangle)]
pub fn clear_error(a:Result<u32,i32>) -> Result<u32,()> {
    a.map_err(|_| ())
}

#[unsafe(no_mangle)]
pub fn apply_check(a:Result<(),i32>, y:u32) -> u32 {
    a.map_or_else(|code| code.unsigned_abs(), |_| y.wrapping_add(1))
}

#[unsafe(no_mangle)]
pub fn check_present(a:Option<()>) -> Result<(),()> {
    match a { Some(()) => Ok(()), None => Err(()) }
}

#[unsafe(no_mangle)]
pub fn condition_flag(a:u32) -> Option<()> {
    (a > 3).then_some(())
}

#[unsafe(no_mangle)]
pub fn perform(a:Result<(),()>, dst:&mut u32) -> Result<(),()> {
    a?;
    Ok({ *dst = 17; })
}

#[unsafe(no_mangle)]
pub fn unit_transform(a:Option<u32>, dst:&mut u32) -> Option<()> {
    a.map(|v| { *dst = v; })
}

#[unsafe(no_mangle)]
pub fn unit_to_word(a:Option<()>, x:u32) -> Option<u32> {
    let () = a?;
    Some(x ^ 5)
}

#[unsafe(no_mangle)]
pub fn status_flag(a:Result<(),i32>) -> Option<()> {
    a.ok()
}

#[unsafe(no_mangle)]
pub fn failure_flag(a:Result<u32,()>) -> Option<()> {
    a.err()
}

pub struct TooShort;
pub struct Ready;

#[unsafe(no_mangle)]
pub unsafe fn put_byte(ptr: *mut u8, len: usize, value: u8) -> Result<usize, TooShort> {
    if len == 0 {
        return Err(TooShort);
    }
    unsafe { ptr.write(value); }
    Ok(1)
}

#[unsafe(no_mangle)]
pub fn with_error(x: Result<u32, TooShort>) -> Result<u32, TooShort> {
    Ok(x? ^ 7)
}

#[unsafe(no_mangle)]
pub fn flip_tag(x: Option<Ready>) -> Result<Ready, TooShort> {
    x.ok_or(TooShort)
}

#[unsafe(no_mangle)]
pub fn take_error(x: Result<u32, TooShort>) -> Option<TooShort> {
    x.err()
}

#[unsafe(no_mangle)]
pub fn with_success(x: Result<Ready, u32>) -> Result<Ready, u32> {
    match x { Ok(v) => Ok(v), Err(n) => Err(n ^ 15) }
}

#[unsafe(no_mangle)]
pub fn tagged_effect(x: Option<u32>, dst: &mut u32) -> Result<u32, TooShort> {
    x.ok_or({ *dst = 15; TooShort })
}

#[unsafe(no_mangle)]
pub fn read_byte(x: Option<u8>) -> u32 {
    x.unwrap_or(9) as u32
}

#[unsafe(no_mangle)]
pub fn read_i8(x: Result<i8, ()>) -> i32 {
    x.unwrap_or(9) as i32
}

#[unsafe(no_mangle)]
pub fn read_short(x: Result<u16, i16>) -> u32 {
    match x {
        Ok(v) => v as u32,
        Err(v) => v as u32,
    }
}

#[unsafe(no_mangle)]
pub fn some_byte(x: u32) -> Option<u8> {
    if x > 6 { Some(x as u8) } else { None }
}

#[unsafe(no_mangle)]
pub fn some_short(x: u32) -> Option<i16> {
    if x > 6 { Some(x as i16) } else { None }
}

#[unsafe(no_mangle)]
pub fn res_byte(x: u32) -> Result<u8, ()> {
    if x > 6 { Ok(x as u8) } else { Err(()) }
}

#[unsafe(no_mangle)]
pub fn res_short(x: u32) -> Result<u16, i16> {
    if x > 6 { Ok(x as u16) } else { Err(1) }
}

#[unsafe(no_mangle)]
pub fn split_narrow(a: u32, b: u32, c: u32, v: Option<u16>, d: u32) -> u32 {
    a ^ b ^ c ^ v.unwrap_or(6) as u32 ^ d
}

#[unsafe(no_mangle)]
pub fn narrow_error(x: Result<u8, i8>) -> Result<u8, i8> {
    Ok(x? ^ 42)
}
