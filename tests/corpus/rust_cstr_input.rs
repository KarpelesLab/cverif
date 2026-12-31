#![no_std]
use core::ffi::CStr;

#[unsafe(no_mangle)]
pub fn count(s: &CStr) -> usize {
    s.count_bytes()
}
#[unsafe(no_mangle)]
pub fn complete(s: &CStr) -> &[u8] {
    s.to_bytes_with_nul()
}
#[unsafe(no_mangle)]
pub fn first(s: &CStr) -> u8 {
    s.to_bytes_with_nul()[0]
}
#[unsafe(no_mangle)]
pub fn terminated(s: &CStr) -> bool {
    s.to_bytes_with_nul()[s.count_bytes()] == 0
}
#[unsafe(no_mangle)]
pub fn empty(s: &CStr) -> bool {
    s.is_empty()
}
#[unsafe(no_mangle)]
pub fn option(s: Option<&CStr>) -> usize {
    match s {
        Some(v) => v.count_bytes(),
        None => 99,
    }
}
#[unsafe(no_mangle)]
pub fn passthrough(s: Option<&CStr>) -> Option<&CStr> {
    s
}
#[unsafe(no_mangle)]
pub fn stacked(a: usize, b: usize, c: usize, s: &CStr, d: usize) -> usize {
    s.count_bytes() ^ a ^ b ^ c ^ d
}
#[unsafe(no_mangle)]
pub fn static_ptr(text: Option<&'static CStr>) -> *const core::ffi::c_char {
    text.map_or(core::ptr::null(), CStr::as_ptr)
}
