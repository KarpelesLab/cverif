#[no_mangle]
pub unsafe extern "C" fn set(q: *mut f32) {
    *q = 2.0;
}
