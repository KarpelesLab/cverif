#![no_std]

#[unsafe(no_mangle)]
pub fn octets(src: &[i8], dst: &mut [u8]) {
    if src.len() == dst.len() {
        let bytes = unsafe { core::slice::from_raw_parts(src.as_ptr() as *const u8, src.len()) };
        dst.copy_from_slice(bytes);
    }
}

#[unsafe(no_mangle)]
pub fn words(dst: &mut [u32], src: &[u32]) {
    if src.len() == dst.len() {
        dst.clone_from_slice(src);
    }
}

#[unsafe(no_mangle)]
pub fn trunc(dst: &mut [u16], src: &[u16]) {
    if src.len() >= dst.len() && !dst.is_empty() {
        dst.copy_from_slice(&src[..dst.len()]);
    }
}

#[unsafe(no_mangle)]
pub fn slide(dst: &mut [u8]) {
    if dst.len() >= 2 {
        dst.copy_within(1.., 0);
    }
}

#[unsafe(no_mangle)]
pub fn by_pointer(dst: &mut [u64], src: &[u64]) {
    if src.len() >= dst.len() {
        unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), dst.len()) };
    }
}

#[unsafe(no_mangle)]
pub fn mark(dst: &mut [u8], src: &[u8]) {
    if !dst.is_empty() && dst.len() == src.len() {
        dst.copy_from_slice(src);
        dst[0] = 0x5a;
    }
}
