use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_function_pointer_calls() {
    rust_source::check_fixture("rust_callbacks", 8);
}

fn status(src: &str) -> Status {
    let p = cverif::rust::parse_text("callback.rs", src).unwrap();
    // mov r3,r0 ; mov r0,r2 ; bx r3
    let image = Image::from_raw(&[0x03, 0x46, 0x10, 0x46, 0x18, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &image, &Default::default()).funcs.remove(0).status
}

#[test]
fn target_and_arguments_must_match() {
    let src = "type Hook=fn(u32)->u32; #[no_mangle] pub fn f(a:Hook,b:Hook,v:u32)->u32{a(v)}";
    assert_eq!(status(src), Status::Proved);
    assert!(matches!(status(&src.replace("a(v)", "b(v)")), Status::Mismatch(_)));
    assert!(matches!(status(&src.replace("a(v)", "a(v ^ 2)")), Status::Mismatch(_)));
    assert!(matches!(status(&src.replace("u32", "u8")), Status::Unsupported(_)));
}
