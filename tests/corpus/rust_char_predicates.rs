#![no_std]
#![no_main]

#[unsafe(no_mangle)]
pub fn contains(s: &str, c: char) -> bool {
    s.len() <= 4 && s.chars().any(|x| x == c)
}

#[unsafe(no_mangle)]
pub fn clean(s: &str) -> bool {
    s.len() <= 3 && s.chars().all(|c| !c.is_control())
}

#[unsafe(no_mangle)]
pub fn visits(s: &str) -> usize {
    let mut n = 0;
    if s.len() <= 3 {
        s.chars().any(|c| {
            n += 1;
            c == 'é'
        });
    }
    n
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
