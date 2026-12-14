#![no_std]

#[unsafe(no_mangle)]
pub fn between(a: &[u8], start: usize, end: usize) -> Option<&[u8]> {
    a.get(start..end)
}

#[unsafe(no_mangle)]
pub fn through(a: &[u16], first: usize, last: usize) -> Option<&[u16]> {
    a.get(first..=last)
}

#[unsafe(no_mangle)]
pub fn remainder(a: &[u32], i: usize) -> &[u32] {
    a.get(i..).unwrap_or(a)
}

#[unsafe(no_mangle)]
pub fn update(a: &mut [u32], n: usize) -> Option<&mut [u32]> {
    let sub = a.get_mut(..n)?;
    if !sub.is_empty() {
        sub[0] = 12;
    }
    Some(sub)
}

#[unsafe(no_mangle)]
pub fn read_header(buf: &[u8]) -> Option<u32> {
    let data = buf.get(..4)?;
    Some(u32::from_be_bytes(data.try_into().ok()?))
}

#[unsafe(no_mangle)]
pub fn fallible(a: &[u8], index: usize) -> Result<&[u8], ()> {
    a.get(..=index).ok_or(())
}

#[unsafe(no_mangle)]
pub fn fixed(a: &[u8; 4], n: usize) -> usize {
    let Some(part) = a.get(n..) else { return 99 };
    part.len()
}

#[unsafe(no_mangle)]
pub fn count_wide(a: &[u128], stop: usize) -> usize {
    match a.get(..stop) {
        Some(words) => words.len(),
        None => 7,
    }
}
