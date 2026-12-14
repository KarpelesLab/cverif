#![no_std]

#[unsafe(no_mangle)]
pub fn zero_extend(x:u8) -> u32 { x as u32 }

#[unsafe(no_mangle)]
pub fn sign_extend(x:i16) -> i32 { x as i32 }

#[unsafe(no_mangle)]
pub fn native_flag(x:bool) -> u32 { x as u32 }

#[unsafe(no_mangle)]
pub fn add_bytes(x:u8, y:u8) -> u8 { x.wrapping_add(y) }

#[unsafe(no_mangle)]
pub fn low_byte(x:u32) -> u8 { x as u8 }

#[unsafe(no_mangle)]
pub fn compare_bytes(x:u8, y:u8) -> bool { x < y }

#[unsafe(no_mangle)]
pub fn count(x: u16, y:u16) -> u16 { x ^ y.rotate_right(2) }

#[unsafe(no_mangle)]
pub fn stack_byte(x:u32, y:u32, z:u32, a:u32, b:i8) -> i32 {
    (x ^ y ^ z ^ a) as i32 ^ b as i32
}

#[unsafe(no_mangle)]
pub fn sign_high(x:i8, y:u16) -> i8 { x.wrapping_add((y >> 8) as i8) }
