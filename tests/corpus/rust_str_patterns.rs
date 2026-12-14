#![no_std]
#[unsafe(no_mangle)]
pub extern "C" fn commands(x: &str) -> u32 {
    match x {
        "go" | "GO" => 1,
        "" => 2,
        "🚀" => 3,
        _ => 4,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn classify(x: &str, k: u32) -> usize {
    match x {
        "ab" if k > 2 => 1,
        s @ "az" if k != 0 => s.len(),
        rest => rest.len(),
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn literal(x: &str) -> u32 {
    match x {
        r#"a""# => 1,
        "\0" => 2,
        _ => 3,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn bytematch(x: &[u8]) -> u32 {
    match x {
        b"A" => 2,
        b"NO" | b"ON" => 5,
        _ => 6,
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn parts(x: &str, i: usize) -> usize {
    if x.is_char_boundary(i) {
        let (a, b) = x.split_at(i);
        b.len().wrapping_sub(a.len())
    } else {
        99
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn split(x: &str, i: usize) -> u8 {
    if x.is_char_boundary(i) {
        x.split_at(i).1.as_bytes().first().copied().unwrap_or(0)
    } else {
        99
    }
}
