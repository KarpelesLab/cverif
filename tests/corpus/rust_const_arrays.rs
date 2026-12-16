#![no_std]

type Words = [u16; 4];
const BASE: Words = [2, 3, 5, 7];
const TABLE: Words = build(BASE);
const LAST: u16 = TABLE[TABLE.len() - 1];

const fn build(mut words: Words) -> Words {
    let mut i = 1usize;
    while i < words.len() {
        words[i] += words[i - 1];
        i += 1;
    }
    words
}

#[unsafe(no_mangle)]
pub static PREFIX: Words = TABLE;

#[unsafe(no_mangle)]
pub extern "C" fn checksum(x: u32) -> u32 {
    x ^ (LAST as u32 + BASE[3] as u32)
}

#[unsafe(no_mangle)]
pub extern "C" fn copied(x: u16) -> u16 {
    let mut words = TABLE;
    words[1] = x;
    words[1].wrapping_add(TABLE[1])
}

#[unsafe(no_mangle)]
pub extern "C" fn letters() -> u32 {
    const N: usize = BYTES.len();
    const BYTES: [u8; 4] = *b"RUST";
    const AT: u8 = BYTES[N - 2];
    AT as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn repeated() -> u32 {
    const A: [u8; TABLE.len()] = [TABLE[2] as u8; BASE.len()];
    let next: [u8; 2] = const { [A[0], A[1] + 1] };
    next[1] as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn sequence() -> u32 {
    const S: [u32; 3] = {
        let mut n = 0u32;
        let mut first = [{
            n += 1;
            n
        }; 3];
        let second = first;
        first[{
            n += 1;
            1
        }] += {
            n *= 5;
            n
        };
        [first[1], second[1], n]
    };
    S[0] * 100 + S[1] * 10 + S[2]
}

#[unsafe(no_mangle)]
pub extern "C" fn at(i: usize) -> u16 {
    TABLE[i & 3]
}
