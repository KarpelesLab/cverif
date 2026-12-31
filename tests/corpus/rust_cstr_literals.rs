#![no_std]

#[unsafe(no_mangle)]
pub fn mixed_bytes() -> usize {
    let text = c"é\u{2603}\xff";
    text.count_bytes() + text.to_bytes()[5] as usize
}

#[unsafe(no_mangle)]
pub fn terminator() -> usize {
    let text = c"A";
    text.to_bytes_with_nul()[1] as usize + text.to_bytes_with_nul().len()
}

#[unsafe(no_mangle)]
pub fn raw_bytes() -> u8 {
    cr#"a"\n"#.to_bytes()[2]
}

#[unsafe(no_mangle)]
pub fn empty() -> bool {
    c"".is_empty()
}

#[unsafe(no_mangle)]
pub fn first_byte() -> u32 {
    let text = c"\xfe";
    unsafe { *text.as_ptr() as u32 }
}
