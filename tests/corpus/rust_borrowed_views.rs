#![no_std]

use core::slice::from_mut;
use core::str::from_utf8_unchecked as text;

#[unsafe(no_mangle)]
pub unsafe fn unchecked(bytes: &[u8]) -> &str {
    unsafe { text(bytes) }
}

#[unsafe(no_mangle)]
pub unsafe fn from_array(bytes: &[u8; 4]) -> &str {
    unsafe { core::str::from_utf8_unchecked(bytes) }
}

#[unsafe(no_mangle)]
pub unsafe fn mutable(bytes: &mut [u8]) -> &mut str {
    let s = unsafe { core::str::from_utf8_unchecked_mut(bytes) };
    unsafe { s.as_bytes_mut() }.make_ascii_uppercase();
    s
}

#[unsafe(no_mangle)]
pub fn single(word: &u32) -> &[u32] {
    core::slice::from_ref(word)
}

#[unsafe(no_mangle)]
pub fn change(word: &mut u16) -> u16 {
    let words = from_mut(word);
    words[0] ^= 37;
    *word
}

#[unsafe(no_mangle)]
pub unsafe fn once<'a>(bytes: &'a [u8], count: &mut u32) -> &'a str {
    unsafe {
        text({
            *count += 1;
            bytes
        })
    }
}
