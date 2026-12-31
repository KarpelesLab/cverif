#![no_std]

use core::ffi::{CStr, c_char};

#[unsafe(no_mangle)]
pub fn span(active: bool) -> *const c_char {
    let text = if active { Some(c"Ready") } else { None };
    text.map_or(core::ptr::null(), CStr::as_ptr)
}

#[unsafe(no_mangle)]
pub fn counted(show: bool, calls: &mut u32) -> *const c_char {
    let text = if show { Some(c"") } else { None };
    text.map_or(
        {
            *calls = calls.wrapping_add(1);
            core::ptr::null()
        },
        core::ffi::CStr::as_ptr,
    )
}

#[unsafe(no_mangle)]
pub fn mapped(active: bool) -> *const c_char {
    use core::ffi::CStr as Text;
    let value = if active { Some(c"Mapped") } else { None };
    value.map(Text::as_ptr).unwrap_or(core::ptr::null())
}

#[unsafe(no_mangle)]
pub fn label(active: bool) -> *const c_char {
    CStr::as_ptr(if active { c"On" } else { c"Off" })
}

#[unsafe(no_mangle)]
pub fn optional_counter(active: bool, p: *mut u32) -> *mut u32 {
    let absent = core::ptr::null_mut();
    if active { p } else { absent }
}
