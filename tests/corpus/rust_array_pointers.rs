#![no_std]

#[unsafe(no_mangle)]
pub fn big(n: u32) -> u8 {
    let bytes = unsafe { *(&n.to_be() as *const u32 as *const [u8; 4]) };
    bytes[1]
}

#[unsafe(no_mangle)]
pub fn little(n: u64) -> u8 {
    let bytes = unsafe { (&n.to_le() as *const u64).cast::<[u8; 8]>().read() };
    bytes[6]
}

#[unsafe(no_mangle)]
pub fn bytes(n: &u32) -> u32 {
    let ptr = core::ptr::from_ref(n).cast::<[u8; 4]>();
    u32::from_be_bytes(unsafe { core::ptr::read(ptr) })
}

#[unsafe(no_mangle)]
pub fn write(out: &mut u32, value: u32) {
    let ptr = (out as *mut u32).cast::<[u8; 4]>();
    unsafe { core::ptr::write(ptr, value.to_be_bytes()) };
}

#[unsafe(no_mangle)]
pub unsafe fn words(p: *const [u16; 2]) -> u16 {
    unsafe { (*p.add(1))[1] }
}

#[unsafe(no_mangle)]
pub fn address(value: [u8; 4]) -> u32 {
    let p = &raw const value;
    u32::from_be_bytes(unsafe { *p })
}

#[unsafe(no_mangle)]
pub fn isolated(value: u32) -> u32 {
    let ptr = &mut value.to_le();
    *ptr = ptr.wrapping_add(1);
    value
}

#[unsafe(no_mangle)]
pub fn alias(mut value: u32) -> u32 {
    let ptr = &mut (value);
    *ptr = ptr.wrapping_add(2);
    value
}

#[unsafe(no_mangle)]
pub fn once(mut x: u32) -> u32 {
    let p = &{
        x = x.wrapping_add(3);
        x.wrapping_mul(7)
    };
    x ^ *p
}

#[unsafe(no_mangle)]
pub fn high(words: &[i128]) -> u32 {
    let data = unsafe { core::slice::from_raw_parts(words.as_ptr() as *const u128, words.len()) };
    if data.is_empty() { 0 } else { (data[0] >> 64) as u32 }
}

#[unsafe(no_mangle)]
pub fn clear(words: &mut [i128]) {
    let data = unsafe { core::slice::from_raw_parts_mut(words.as_mut_ptr() as *mut u128, words.len()) };
    if !data.is_empty() {
        data[0] = 0;
    }
}
