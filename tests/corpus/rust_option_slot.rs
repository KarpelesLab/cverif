#![no_std]

#[unsafe(no_mangle)]
pub fn conditional(mut slot: Option<u32>, limit: u32) -> u32 {
    let old = slot.take_if(|n| {
        *n ^= 3;
        *n < limit
    });
    old.unwrap_or(11).wrapping_add(slot.unwrap_or(17))
}

#[unsafe(no_mangle)]
pub fn counted(mut slot: Option<u32>, calls: &mut u32) -> u32 {
    let old = slot.take_if(|n| {
        *calls = calls.wrapping_add(1);
        *n ^= 7;
        false
    });
    old.unwrap_or(23) ^ slot.unwrap_or(29)
}

#[unsafe(no_mangle)]
pub fn replace(mut slot: Option<u32>, value: u32) -> u32 {
    let p = slot.insert(value);
    *p ^= 31;
    slot.unwrap()
}

#[unsafe(no_mangle)]
pub fn eager(mut slot: Option<u32>, mut x: u32) -> u32 {
    let p = slot.get_or_insert({
        x ^= 37;
        x
    });
    *p = p.wrapping_add(41);
    slot.unwrap() ^ x
}

#[unsafe(no_mangle)]
pub fn lazy(mut slot: Option<u32>, mut x: u32) -> u32 {
    let p = slot.get_or_insert_with(|| {
        x ^= 43;
        x
    });
    *p = p.wrapping_add(47);
    slot.unwrap() ^ x
}

#[unsafe(no_mangle)]
pub fn defaulted(mut slot: Option<u64>) -> u64 {
    *slot.get_or_insert_default() ^= 53;
    slot.unwrap()
}

#[unsafe(no_mangle)]
pub fn borrowed(mut slot: Option<u32>) -> u32 {
    if let Some(n) = slot.as_mut() {
        *n ^= 59;
    }
    slot.as_ref().copied().unwrap_or(61)
}

#[unsafe(no_mangle)]
pub fn niche(mut slot: Option<bool>) -> Option<bool> {
    let _ = slot.take_if(|v| {
        *v = !*v;
        false
    });
    slot
}
