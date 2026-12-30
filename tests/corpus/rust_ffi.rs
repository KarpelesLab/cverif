#![no_std]

use core::ffi::{c_float, c_long, c_longlong, c_ulong, c_ulonglong};
use core::ffi::{c_int as Int, c_schar, c_short, c_uchar, c_uint, c_ushort};

#[repr(C)]
pub struct Bytes {
    pub(crate) ptr: *const c_uchar,
    pub(crate) len: usize,
}

#[unsafe(no_mangle)]
pub extern "C" fn make_bytes(ptr: *const c_uchar, len: usize) -> Bytes {
    Bytes { ptr, len }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn read_byte(bytes: Bytes) -> c_uint {
    if bytes.len == 0 {
        0
    } else {
        unsafe { *bytes.ptr as c_uint }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn promote(x: c_schar, y: c_short, z: c_ushort) -> Int {
    (x as Int) + (y as Int) - (z as Int)
}

type Wide = c_ulonglong;

#[unsafe(no_mangle)]
pub extern "C" fn pack(x: c_long, y: c_ulong) -> Wide {
    ((x as c_longlong as Wide) << 32) | (y as Wide)
}

#[unsafe(no_mangle)]
pub extern "C" fn sign(x: c_float, y: core::ffi::c_double) -> c_uint {
    (x.to_bits() ^ (y.to_bits() >> 32) as c_uint) >> 31
}
