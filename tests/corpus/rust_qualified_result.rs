#![no_std]

#[unsafe(no_mangle)]
pub fn decode(value: i32) -> ::core::result::Result<u32, i32> {
    match value {
        0 => ::core::result::Result::Ok(4),
        1 => ::core::result::Result::Ok(8),
        _ => ::core::result::Result::Err(value),
    }
}

#[unsafe(no_mangle)]
pub fn read(value: core::result::Result<u32, i32>) -> u32 {
    match value {
        core::result::Result::Ok(v) => v,
        ::core::result::Result::Err(code) => code as u32 ^ 42,
    }
}

#[unsafe(no_mangle)]
pub fn choose(value: u32) -> u32 {
    let local: ::core::result::Result<u32, u32> = if value == 0 { Result::Ok(7) } else { Result::Err(value) };
    match local {
        Result::Ok(x) => x,
        Result::Err(e) => e ^ 1,
    }
}

#[unsafe(no_mangle)]
pub fn propagate(value: ::core::result::Result<u32, i32>) -> core::result::Result<u32, i32> {
    core::result::Result::Ok(value? ^ 5)
}

#[unsafe(no_mangle)]
pub fn recover(value: ::core::result::Result<u32, u32>) -> u32 {
    let ::core::result::Result::Err(code) = value else {
        return 3;
    };
    code ^ 6
}

#[unsafe(no_mangle)]
pub fn nested(value: core::result::Result<u32, u32>) -> u32 {
    use core::result::Result::{Err as Fail, Ok as Pass};
    let state: Option<::core::result::Result<u32, u32>> = Option::Some(value);
    match state {
        Option::Some(Pass(v)) => v,
        Option::Some(Fail(e)) => e ^ 15,
        Option::None => 0,
    }
}
