#![no_std]

#[repr(C)]
pub struct Handle {
    _private: [u8; 0],
}

struct Header {
    len: usize,
}

unsafe fn get_mut<'a>(p: *mut Handle) -> Option<&'a mut Header> {
    if p.is_null() {
        return None;
    }
    Some(unsafe { &mut *(p.cast::<Header>()) })
}

unsafe fn get_ref<'a>(p: *const Handle) -> Option<&'a Header> {
    if p.is_null() {
        return None;
    }
    Some(unsafe { &*p.cast::<Header>() })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn read_len(p: *const Handle) -> usize {
    let Some(h) = (unsafe { get_ref(p) }) else { return 0 };
    h.len
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn clear_len(p: *mut Handle) {
    if let Some(h) = unsafe { get_mut(p) } {
        h.len = 0;
    }
}
