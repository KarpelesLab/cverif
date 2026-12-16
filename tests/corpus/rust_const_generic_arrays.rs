#![no_std]

const fn fill<T: Copy, const N: usize>(value: T) -> [T; N] {
    [value; N]
}

const fn advance<const N: usize, const K: u16>(mut words: [u16; N]) -> [u16; N] {
    let mut i = 0;
    while i < words.len() {
        words[i] += K * (i as u16);
        i += 1;
    }
    words
}

const BASE: [u16; 4] = fill(5);
const A: [u16; 4] = advance::<_, 3>(BASE);
const B: [u16; 4] = advance::<4, 2>(A);

#[unsafe(no_mangle)]
pub static MATRIX: [u16; 4] = B;

#[unsafe(no_mangle)]
pub extern "C" fn indexes(i: usize) -> u16 {
    A[i & 3] + B[0]
}

#[unsafe(no_mangle)]
pub extern "C" fn ordered() -> u32 {
    let last = const { advance::<4, 1>(B)[3] };
    last as u32 + BASE[1] as u32
}

const fn tag<const VALUE: char, const USE: bool>() -> u32 {
    if USE { VALUE as u32 } else { 0 }
}

#[unsafe(no_mangle)]
pub extern "C" fn mixed() -> u32 {
    const { tag::<'A', true>() + tag::<'b', false>() }
}
