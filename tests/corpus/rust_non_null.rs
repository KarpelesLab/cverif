#![no_std]

use core::ptr::NonNull;

#[unsafe(no_mangle)]
pub fn borrowed(x: &u32) -> *mut u32 {
    NonNull::from(x).as_ptr()
}

#[unsafe(no_mangle)]
pub fn mutable(x: &mut u32, v: u32) {
    unsafe { NonNull::from(x).as_ptr().write(v ^ 42) }
}

#[unsafe(no_mangle)]
pub fn explicit(x: &u64) -> usize {
    NonNull::<u64>::from_ref(x).addr().get()
}

#[unsafe(no_mangle)]
pub fn shifted(x: &[u16; 4]) -> *mut u16 {
    core::ptr::NonNull::from(x).cast::<u16>().as_ptr().wrapping_add(2)
}

#[unsafe(no_mangle)]
pub fn raw_into(x: &mut u16) -> *mut u16 {
    Into::<NonNull<u16>>::into(x).as_ptr()
}

#[unsafe(no_mangle)]
pub fn raw_ref(x: &[u8; 4]) -> u8 {
    unsafe { *core::convert::Into::<core::ptr::NonNull<u8>>::into(&x[3]).as_ptr() }
}

#[unsafe(no_mangle)]
pub fn effects(x: &mut u32, v: u32) -> u32 {
    let p = NonNull::from_mut({
        *x = (*x).wrapping_add(1);
        x
    })
    .as_ptr();
    unsafe { p.replace(v) }
}

#[unsafe(no_mangle)]
pub fn local(x: u32) -> u32 {
    let mut a = x;
    let p = NonNull::from(&mut a).as_ptr();
    unsafe {
        *p = (*p ^ 3).rotate_right(7);
    }
    a
}
