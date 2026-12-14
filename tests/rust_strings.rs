//! UTF-8 string and byte string literals and borrowed str views.
use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_string_literals_and_views() {
    rust_source::check_fixture("rust_strings", 16);
}

fn zero(src: &str) -> Status {
    let prog = cverif::rust::parse_text("string.rs", src).unwrap();
    let image = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&prog, &image, &Default::default()).funcs.remove(0).status
}

#[test]
fn invalid_literals_and_unchecked_string_access_fail_closed() {
    for body in [
        r#""\u{dfff}".len()"#,
        r#""\u{_10}".len()"#,
        r#""\x80".len()"#,
        r#""\x+1".len()"#,
        r#"b"\u{a0}".len()"#,
        r#"b"ü".len()"#,
        r#"br"猫".len()"#,
        r#""bad\z".len()"#,
        r#""foo"suffix.len()"#,
        r#"s.as_bytes()[0] as usize"#,
        r#"(&s[..2]).len()"#,
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str)->usize {{ {body} }}"#);
        let result = zero(&src);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn rust_literals_have_no_terminator_and_str_checks_all_bytes() {
    for body in [
        r#""".len()"#,
        r#"b"".len()"#,
        r#""Ω".len() - 2"#,
        r#"br"abc".len() - 3"#,
        "\"a\r\nb\".len() - 3",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f()->usize {{ {body} }}"#);
        assert_eq!(zero(&src), Status::Proved, "{body}");
    }
    for body in [
        r#""a\0b".as_bytes()[2] as u32"#,
        r#"b"\xff"[0] as u32"#,
        "if s.len() == 1 && s.as_bytes()[0] == 255 { 1 } else { 0 }",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str)->u32 {{ {body} }}"#);
        let result = zero(&src);
        assert!(matches!(result, Status::Mismatch(_)), "{body}: {result:?}");
    }
}
