use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_tagged_word_pairs() {
    rust_source::check_fixture("rust_tagged", 12);
}

fn status(src: &str, bytes: &[u8]) -> Status {
    let p = cverif::rust::parse_text("tagged.rs", src).unwrap();
    let i = Image::from_raw(bytes, 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn payload_is_checked_exactly_when_present() {
    let src = "#[no_mangle] pub fn f(x:u32)->Option<u32>{Some(x)}";
    // movs r0,#1 ; bx lr leaves r1 unrelated to x.
    let broken = &[1, 0x20, 0x70, 0x47];
    let none = &[0, 0x20, 0x70, 0x47];
    assert!(matches!(status(src, broken), Status::Mismatch(_)));
    assert!(matches!(status(src, none), Status::Mismatch(_)));
    let absent = src.replace("Some(x)", "None");
    assert_eq!(status(&absent, none), Status::Proved);
    assert!(matches!(status(&absent, broken), Status::Mismatch(_)));
    assert!(matches!(
        status(&absent.replace("u32", "u8"), none),
        Status::Unsupported(_)
    ));
}

#[test]
fn check_both_result_variants() {
    let src = "#[no_mangle] pub fn f(x:Result<u32,u32>)->Result<u32,u32>{ let v=x?; Ok(v) }";
    let code = &[0x70, 0x47];
    assert_eq!(status(src, code), Status::Proved);
    assert!(matches!(
        status(&src.replace("Ok(v)", "Ok(v^1)"), code),
        Status::Mismatch(_)
    ));
    // Forgetting the error code in the returned Err is a real change.
    assert!(matches!(
        status(
            &src.replace("let v=x?; Ok(v)", "match x { Ok(v)=> Ok(v), Err(_)=>Err(1) }"),
            code
        ),
        Status::Mismatch(_)
    ));
    let shadow = format!("struct Result<T,E>(T,E); {src}");
    assert!(matches!(status(&shadow, code), Status::Unsupported(_)));
}
