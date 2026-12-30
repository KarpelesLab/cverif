#![no_std]

#[repr(C)]
pub struct Handle {
    _private: [u8; 0],
}

#[repr(C)]
pub struct Aligned([u32; 0]);

#[unsafe(no_mangle)]
pub extern "C" fn present(queue: *const Handle) -> bool {
    !queue.is_null()
}

#[unsafe(no_mangle)]
pub extern "C" fn into_handle(p: *mut u8) -> *mut Handle {
    p.cast::<Handle>()
}

#[unsafe(no_mangle)]
pub extern "C" fn same(a: *const Handle, b: *const Aligned) -> bool {
    core::ptr::eq(a, b.cast::<Handle>())
}

#[unsafe(no_mangle)]
pub extern "C" fn empty() -> *mut Handle {
    core::ptr::null_mut::<Handle>()
}

#[unsafe(no_mangle)]
pub extern "C" fn address(n: usize) -> *const Aligned {
    core::ptr::without_provenance::<Aligned>(n)
}

#[unsafe(no_mangle)]
pub extern "C" fn layout() -> usize {
    core::mem::size_of::<Handle>() + core::mem::align_of::<Aligned>()
}

#[unsafe(no_mangle)]
pub extern "C" fn next(p: *const Aligned, mut n: usize) -> usize {
    let q = unsafe {
        p.wrapping_byte_add(n).add({
            n = n.wrapping_add(1);
            n
        })
    };
    q.addr() ^ n
}

#[unsafe(no_mangle)]
pub extern "C" fn align(p: *const Aligned) -> usize {
    p.align_offset(16)
}

#[unsafe(no_mangle)]
pub extern "C" fn skip(p: *const Handle, n: usize) -> *const Handle {
    p.wrapping_add(n).wrapping_byte_add(3)
}
