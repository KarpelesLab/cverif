#![no_std]

#[unsafe(no_mangle)]
pub fn prefix(a: &[u8], n: usize) -> Option<&[u8]> {
    if n <= a.len() { Some(&a[..n]) } else { None }
}

#[unsafe(no_mangle)]
pub fn suffix(a: &[u16], n: usize) -> Result<&[u16], ()> {
    if n <= a.len() { Ok(&a[n..]) } else { Err(()) }
}

#[unsafe(no_mangle)]
pub fn inverse(a: &[u8], flag: bool) -> Result<(), &[u8]> {
    if flag { Err(a) } else { Ok(()) }
}

#[unsafe(no_mangle)]
pub fn text(s: &str, i: usize) -> Option<&str> {
    s.get(i..)
}

#[unsafe(no_mangle)]
pub fn change(a: &mut [u32]) -> Option<&mut [u32]> {
    if a.is_empty() {
        return None;
    }
    a[0] ^= 17;
    Some(&mut a[1..])
}

#[unsafe(no_mangle)]
pub fn count(a: Option<&[u8]>) -> usize {
    match a { Some(v) => v.len(), None => 7 }
}

#[unsafe(no_mangle)]
pub fn count_result(a: Result<&[u32], ()>) -> usize {
    match a { Ok(v) => v.len(), Err(_) => 11 }
}

#[unsafe(no_mangle)]
pub fn propagate(a: Option<&[u16]>) -> Option<u32> {
    Some(a?.len() as u32 ^ 5)
}

#[unsafe(no_mangle)]
pub fn stack(x: u32, y: u32, z: u32, a: Option<&[u8]>, k: u32) -> u32 {
    let n = match a { Some(items) => items.len(), None => 13 };
    (n as u32) ^ x ^ y ^ z ^ k
}

#[unsafe(no_mangle)]
pub fn fallback<'a>(a: Option<&'a [u8]>, other: &'a [u8]) -> &'a [u8] {
    a.unwrap_or(other)
}

#[unsafe(no_mangle)]
pub fn recover<'a>(a: Result<&'a str, ()>, backup: &'a str) -> &'a str {
    a.unwrap_or(backup)
}

#[unsafe(no_mangle)]
pub fn table_lookup(key: Option<&[u8]>, table: &[u32; 4]) -> u32 {
    if let Some(bytes) = key {
        if !bytes.is_empty() {
            return table[(bytes[0] & 3) as usize];
        }
    }
    0
}

#[unsafe(no_mangle)]
pub fn pass_optional(view: Option<&[u32]>) -> Option<&[u32]> {
    view
}
