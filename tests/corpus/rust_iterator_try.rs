#![no_std]

#[unsafe(no_mangle)]
pub fn try_sum(a: &[u32; 3]) -> u32 {
    a.iter().try_fold(1u32, |n, &x| n.checked_add(x)).unwrap_or(31)
}

#[unsafe(no_mangle)]
pub fn try_back(a: &[u32; 3]) -> u32 {
    a.iter().copied().try_rfold(0u32, |n, x| {
        if x > 11 { None } else { Some(n * 13 + x) }
    }).unwrap_or(37)
}

#[unsafe(no_mangle)]
pub fn try_result(a: &[u32; 3]) -> Result<u32, i32> {
    a.iter().try_fold(3u32, |n, &x| -> Result<u32, i32> {
        if x == 41 { return Err(-17); }
        Ok(n ^ x)
    })
}

#[unsafe(no_mangle)]
pub fn try_error(a: &[u32; 3]) -> u32 {
    a.iter().try_fold(5u32, |n, &x| {
        if x > 43 { Err(x) } else { Ok(n + x) }
    }).unwrap_or_else(|e| e ^ 47)
}

#[unsafe(no_mangle)]
pub fn try_visit(a: &[u32; 3]) -> u32 {
    let mut n = 0u32;
    let stop = a.iter().try_for_each(|&v| {
        n += 1;
        if v == 53 { None } else { Some(()) }
    });
    n + (stop.is_some() as u32)
}

#[unsafe(no_mangle)]
pub fn try_write(a: &mut [u32; 3]) -> Result<(), u32> {
    a.iter_mut().try_for_each(|x| -> Result<(), u32> {
        if *x > 59 { return Err(*x); }
        *x += 7;
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub fn try_unit(a: &[u32; 3]) -> Option<()> {
    a.iter().try_fold((), |(), &x| (x != 61).then_some(()))
}

#[unsafe(no_mangle)]
pub fn try_pair(a: &[u32; 3]) -> u32 {
    a.iter().enumerate().try_fold(1u32, |n, (i, &v)| -> Option<u32> {
        let value = v.checked_add(i as u32)?;
        Some(n ^ value)
    }).unwrap_or(67)
}

#[unsafe(no_mangle)]
pub fn try_filtered(a: &[u32; 3]) -> u32 {
    a.iter().copied().filter(|&x| x != 71)
        .try_fold(73u32, |n, x| n.checked_sub(x)).unwrap_or(79)
}
