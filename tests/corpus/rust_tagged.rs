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
