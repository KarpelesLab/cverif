use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_narrow_native_values() {
    rust_source::check_fixture("rust_narrow", 9);
}

fn check(src: &str, code: &[u8]) -> cverif::verify::Report {
    let p = cverif::rust::parse_text("narrow.rs", src).unwrap();
    let i = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default())
}

#[test]
fn unconstrained_input_bits_and_ignored_output_bits() {
    let identity = &[0x70, 0x47];
    let unsigned = "#[no_mangle] pub fn f(x:u8)->u32{x as u32}";
    let signed = "#[no_mangle] pub fn f(x:i8)->i32{x as i32}";
    for src in [unsigned, signed] {
        // A native caller is free to leave arbitrary bits above the byte.
        assert!(
            matches!(check(src, identity).funcs[0].status, Status::Mismatch(_)),
            "{src}"
        );
        let c = src.replace("pub fn", "pub extern \"C\" fn");
        assert_eq!(check(&c, identity).funcs[0].status, Status::Proved);
    }
    let trunc = "#[no_mangle] pub fn f(x:u32)->u8{x as u8}";
    let report = check(trunc, identity);
    assert_eq!(report.funcs[0].status, Status::Proved);
    assert!(report.funcs[0].assumes.iter().any(|s| s.contains("low bits")));
    let c = trunc.replace("pub fn", "pub extern \"C\" fn");
    assert!(matches!(check(&c, identity).funcs[0].status, Status::Mismatch(_)));
    assert!(matches!(
        check(&trunc.replace("x as u8", "(x as u8) ^ 1"), identity).funcs[0].status,
        Status::Mismatch(_)
    ));
    assert_eq!(
        check("#[no_mangle] pub fn f(x:u8)->u8{x}", identity).funcs[0].status,
        Status::Proved
    );
}

#[test]
fn bool_return_requires_zero_or_one() {
    let src = "#[no_mangle] pub fn f(x:u32)->bool{x & 1 != 0}";
    assert!(matches!(check(src, &[0x70, 0x47]).funcs[0].status, Status::Mismatch(_)));
    let good = "#[no_mangle] pub fn f(x:bool)->bool{x}";
    assert_eq!(check(good, &[0x70, 0x47]).funcs[0].status, Status::Proved);
}
