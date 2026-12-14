#![no_std]

#[unsafe(no_mangle)]
pub fn fixed_suffix(a: &[u16; 8], begin: usize) -> Option<&[u16]> {
    a.get(begin..)
}

#[unsafe(no_mangle)]
pub fn fixed_change(a: &mut [u8; 4], end: usize) -> Option<&mut [u8]> {
    a.get_mut(..end)
}

#[unsafe(no_mangle)]
pub fn fixed_result(a: &[u32; 4]) -> Result<&[u32], ()> {
    Ok(&a[1..3])
}

#[unsafe(no_mangle)]
pub fn fixed_empty(a: &[u8; 5]) -> Option<&[u8]> {
    Some(&a[5..])
}
