#![no_std]

#[unsafe(no_mangle)]
pub fn exchange(mut input: Option<u32>, x: u32) -> u32 {
    let old = input.replace(input.unwrap_or(17) ^ x);
    old.unwrap_or(7).wrapping_add(input.unwrap())
}

#[unsafe(no_mangle)]
pub fn take_twice(mut input: Option<u32>) -> u32 {
    let a = input.take().unwrap_or(23);
    a ^ input.take().unwrap_or(31)
}

#[unsafe(no_mangle)]
pub fn inserted(x: u32) -> u32 {
    let mut slot = None;
    let first = slot.replace(x);
    let old = slot.replace(5);
    first.unwrap_or(3) ^ old.unwrap() ^ slot.unwrap()
}

#[unsafe(no_mangle)]
pub fn borrow(a: &mut [u32; 2]) {
    let (l, r) = a.split_at_mut(1);
    let mut slot = l.first_mut();
    if let Some(head) = slot.replace(&mut r[0]) {
        *head = 41;
    }
    *slot.take().unwrap() = 43;
}

#[unsafe(no_mangle)]
pub fn pair(a: &[u32]) -> usize {
    let mut pair = a.split_at_checked(4);
    match pair.take() {
        Some((_, rest)) => rest.len() ^ pair.is_some() as usize,
        None => 47,
    }
}
