#![no_std]

#[unsafe(no_mangle)]
pub fn success(x:Result<u32,i32>) -> Result<i32,i32> {
    x.map(|n| (n ^ 7) as i32)
}

#[unsafe(no_mangle)]
pub fn failure(x:Result<u32,i32>) -> Result<u32,u32> {
    x.map_err(|n| n.unsigned_abs())
}

#[unsafe(no_mangle)]
pub fn recover(x:Result<u32,i32>) -> u32 {
    x.unwrap_or_else(|code| code.unsigned_abs().wrapping_add(1))
}

#[unsafe(no_mangle)]
pub fn next(x:Result<u32,i32>) -> Result<i32,i32> {
    x.and_then(|v| if v == 1 { Err(-5) } else { Ok(v as i32 ^ 9) })
}

#[unsafe(no_mangle)]
pub fn handle(x:Result<u32,i32>) -> Result<u32,u32> {
    x.or_else(|e| if e < 0 { Err(e.unsigned_abs()) } else { Ok(3) })
}

#[unsafe(no_mangle)]
pub fn ok_above(x:Result<u32,i32>, y:u32) -> bool {
    x.is_ok_and(|n| n > y)
}

#[unsafe(no_mangle)]
pub fn failed_below(x:Result<u32,i32>, y:i32) -> bool {
    x.is_err_and(|e| e < y)
}

#[unsafe(no_mangle)]
pub fn default_value(x:Option<u32>, y:u32) -> u32 {
    x.map_or(y.rotate_right(2), |n| n ^ y)
}

#[unsafe(no_mangle)]
pub fn result_default(x:Result<u32,i32>) -> u32 {
    x.map_or(3, |n| n.rotate_left(2))
}

#[unsafe(no_mangle)]
pub fn lazy_result(x:Result<u32,i32>) -> u32 {
    x.map_or_else(|e| e as u32 ^ 7, |n| n.rotate_left(3))
}

#[unsafe(no_mangle)]
pub fn lazy_option(x:Option<u32>, mut y:u32) -> u32 {
    let v = x.map_or_else(|| { y ^= 7; y }, |n| n.rotate_right(3));
    v.wrapping_add(y)
}

#[unsafe(no_mangle)]
pub fn eager_capture(x:Option<u32>, mut y:u32) -> u32 {
    x.map_or({y ^= 7; y}, move |v| v ^ y)
}

#[unsafe(no_mangle)]
pub fn present(x: Option<u32>, mut y: u32) -> u32 {
    if x.is_some() {
        let value = x.expect({ y ^= 9; "present" });
        value.wrapping_add(y)
    } else {
        y
    }
}

#[unsafe(no_mangle)]
pub fn expect_ok(x: Result<u32,i32>) -> u32 {
    if x.is_err() { 33 } else { x.expect("success") }
}

#[unsafe(no_mangle)]
pub fn expect_error(x: Result<u32,i32>) -> i32 {
    if x.is_err() { x.expect_err("failure") } else { 11 }
}

#[unsafe(no_mangle)]
pub fn default_result(x: Result<u32,i32>) -> u32 {
    x.unwrap_or_default()
}

#[unsafe(no_mangle)]
pub fn conditional(x:u32) -> Option<u32> {
    (x > 15).then_some(42)
}

#[unsafe(no_mangle)]
pub fn conditional_lazy(x:u32, y:u32) -> Option<u32> {
    (x != 0).then(|| y / x)
}

#[unsafe(no_mangle)]
pub fn conditional_eager(x:u32, mut y:u32) -> u32 {
    let v = (x != 0).then_some({ y ^= 3; x.wrapping_add(7) });
    v.unwrap_or(y)
}

#[unsafe(no_mangle)]
pub fn option_recovery(x:Option<u32>, y:u32) -> Option<u32> {
    x.or_else(|| (y > 0).then(|| y.wrapping_sub(1)))
}

#[unsafe(no_mangle)]
pub fn error_if_absent(x: Option<u32>) -> Result<u32, i32> {
    x.ok_or(-1)
}

#[unsafe(no_mangle)]
pub fn lazy_error(x: Option<u32>, error: &mut u32) -> Result<u32, u32> {
    x.ok_or_else(|| { *error = 7; 7u32 })
}

#[unsafe(no_mangle)]
pub fn eager_error(x: Option<u32>, error: &mut u32) -> Result<u32, u32> {
    x.ok_or({ *error = 7; 7u32 })
}

#[unsafe(no_mangle)]
pub fn apply(x:Option<u32>, y:Option<u32>) -> Result<u32,()> {
    Ok(x.ok_or(())? ^ y.ok_or(())?)
}

#[unsafe(no_mangle)]
pub fn eager_unit(x:Option<u32>, y:&mut u32) {
    x.map_or({*y = 1;}, |v| { *y = v; })
}
