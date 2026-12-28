#[no_mangle]
pub unsafe extern "C" fn rd(p: *const u32) -> u32 {
    *p
}
