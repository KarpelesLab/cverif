#![no_std]
use core::task::Poll;

#[unsafe(no_mangle)]
pub fn maybe(x: f32, ok: bool) -> Option<f32> {
    if ok { Some(x) } else { None }
}

#[unsafe(no_mangle)]
pub fn optional(x: Option<f32>) -> u32 {
    x.map_or(51, |v| v.to_bits())
}

#[unsafe(no_mangle)]
pub fn wide(x: Option<f64>) -> u64 {
    x.unwrap_or_default().to_bits()
}

#[unsafe(no_mangle)]
pub fn wait(x: Poll<f32>) -> Poll<f32> {
    x.map(|v| f32::from_bits(v.to_bits() ^ 9))
}

#[unsafe(no_mangle)]
pub fn poll_bits(x: Poll<f64>) -> u64 {
    match x {
        Poll::Pending => 25,
        Poll::Ready(v) => v.to_bits(),
    }
}

#[unsafe(no_mangle)]
pub fn narrow(x: Result<f32, u16>) -> u32 {
    match x {
        Ok(v) => v.to_bits(),
        Err(e) => u32::from(e) ^ 55,
    }
}

#[unsafe(no_mangle)]
pub fn bits(x: Result<f32, u32>) -> u32 {
    x.map_or_else(|v| v ^ 71, |v| v.to_bits())
}

#[unsafe(no_mangle)]
pub fn create(x: u32, ok: bool) -> Result<f32, u32> {
    if ok { Ok(f32::from_bits(x)) } else { Err(x ^ 22) }
}

#[unsafe(no_mangle)]
pub fn convert(x: Result<f32, f64>) -> Result<u32, f64> {
    Ok(x?.to_bits() ^ 82)
}

#[unsafe(no_mangle)]
pub fn reverse(x: Result<u64, f64>) -> u64 {
    x.unwrap_or_else(|v| v.to_bits())
}

#[unsafe(no_mangle)]
pub fn same(x: Result<f32, f32>) -> Result<f32, f32> {
    match x {
        Ok(v) => Err(v),
        Err(v) => Ok(v),
    }
}

#[unsafe(no_mangle)]
pub fn boolean(x: Result<bool, f32>) -> u32 {
    match x {
        Ok(false) => 1,
        Ok(true) => 2,
        Err(v) => v.to_bits(),
    }
}

#[unsafe(no_mangle)]
pub fn unit(x: Result<f64, ()>) -> Option<f64> {
    x.ok()
}

#[unsafe(no_mangle)]
pub fn unicode(x: Result<f32, char>) -> u32 {
    match x {
        Ok(v) => v.to_bits(),
        Err(c) => u32::from(c) ^ 41,
    }
}
