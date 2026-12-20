#![no_std]

#[unsafe(no_mangle)]
pub fn reverse32(words: &mut [u32]) {
    for word in words {
        *word = word.to_be();
    }
}

#[unsafe(no_mangle)]
pub fn reverse64(words: &mut [u64]) {
    for word in words {
        *word = word.to_be();
    }
}

#[unsafe(no_mangle)]
pub fn reverse16(words: &mut [u16]) {
    for word in words {
        *word = word.to_be();
    }
}

#[unsafe(no_mangle)]
pub fn reverse128(words: &mut [u128]) {
    for word in words {
        *word = word.to_be();
    }
}
