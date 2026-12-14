use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_tagged_word_pairs() {
    rust_source::check_fixture("rust_tagged", 19);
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

#[test]
fn try_preserves_errors_and_branch_selection() {
    let code = &[0x70, 0x47];
    let src = "#[no_mangle] pub fn f(x:Result<u32,i32>)->Result<u32,i32>{Ok(x?)}";
    assert_eq!(status(src, code), Status::Proved);
    assert!(matches!(
        status(&src.replace("Ok(x?)", "Ok(x? ^ 1)"), code),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        status(&src.replace("Ok(x?)", "Ok(if false { x? } else { 0 })"), code),
        Status::Mismatch(_)
    ));
    let src = "#[no_mangle] pub fn f(x:Option<u32>)->Option<u32>{let inner=|| Some(x?); inner()}";
    assert_eq!(status(src, code), Status::Proved);
    assert!(matches!(
        status(&src.replace("Some(x?)", "Some(x? ^ 1)"), code),
        Status::Mismatch(_)
    ));
}

#[test]
fn failed_parse_does_not_affect_the_next_function() {
    let src = "fn invalid(x:Option<u32>)->Option<u32>{let v=x?; unread(v)}
               #[no_mangle] pub fn f(x:u32)->u32{ let y=x; y }";
    assert_eq!(status(src, &[0x70, 0x47]), Status::Proved);
}
