#![no_std]

#[unsafe(no_mangle)]
pub fn explicit(x: u8, flag: bool) -> Option<[u8; 64]> {
    if flag {
        Some([
            x, 1, 2, 3, 4, 5, 6, 7, x, 1, 2, 3, 4, 5, 6, 7,
            x, 1, 2, 3, 4, 5, 6, 7, x, 1, 2, 3, 4, 5, 6, 7,
            x, 1, 2, 3, 4, 5, 6, 7, x, 1, 2, 3, 4, 5, 6, 7,
            x, 1, 2, 3, 4, 5, 6, 7, x, 1, 2, 3, 4, 5, 6, 13,
        ])
    } else {
        None
    }
}

#[unsafe(no_mangle)]
pub fn short_copy(x: Option<&[u8; 3]>) -> Option<[u8; 3]> {
    x.copied()
}

type Report = [u8; 64];

#[inline(always)]
fn peek(x: Option<&Report>) -> Option<Report> {
    x.copied()
}

#[unsafe(no_mangle)]
pub fn wide_get(x: Option<&Report>) -> u8 {
    let Some(report) = peek(x) else { return 7 };
    report[63]
}

#[unsafe(no_mangle)]
pub fn wide_read(x: Option<[u8; 64]>) -> u8 {
    match x {
        Some(report) => report[63],
        None => 2,
    }
}

#[unsafe(no_mangle)]
pub fn snapshot(x: &mut [u8; 64]) -> u8 {
    let saved = Some(&*x).copied();
    x[5] = 3;
    match saved {
        Some(report) => report[5],
        None => 4,
    }
}

#[unsafe(no_mangle)]
pub fn local(x: Option<&[u8; 64]>) -> u8 {
    let Some(report) = x.copied() else { return 6 };
    report[60]
}

#[unsafe(no_mangle)]
pub fn literal() -> Option<[u8; 3]> {
    Some([2, 3, 4])
}
