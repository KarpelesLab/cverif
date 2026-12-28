#[no_mangle]
pub unsafe extern "C" fn rd2(p: *mut u32, q: *mut f32) -> u32 {
    *p = 1;
    *q = 2.0;
    *p
}
