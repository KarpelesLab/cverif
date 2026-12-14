use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_native_integer_abi() {
    rust_source::check_fixture("rust_pairs", 9);
}

fn check(src: &str) -> cverif::verify::Report {
    let p = cverif::rust::parse_text("pairs.rs", src).unwrap();
    let i = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default())
}

#[test]
fn both_words_matter() {
    let src = "#[no_mangle] pub fn f(x:(u32,u32))->(u32,u32) { (x.0,x.1) }";
    let report = check(src);
    assert_eq!(report.funcs[0].status, Status::Proved);
    assert!(report.funcs[0].assumes.iter().any(|s| s.contains("field order")));
    for wrong in ["(x.1,x.0)", "(x.0 ^ 2,x.1)", "(x.0,x.1 ^ 1)"] {
        assert!(matches!(
            check(&src.replace("(x.0,x.1)", wrong)).funcs[0].status,
            Status::Mismatch(_)
        ));
    }
    for ty in ["u8", "i8", "u16", "i16", "bool"] {
        let src = src.replace("u32", ty);
        assert_eq!(check(&src).funcs[0].status, Status::Proved);
        assert!(matches!(
            check(&src.replace("(x.0,x.1)", "(x.1,x.0)")).funcs[0].status,
            Status::Mismatch(_)
        ));
    }
    for outside in [src.replace("u32", "char"), src.replace("pub fn", "pub extern \"C\" fn")] {
        assert!(matches!(check(&outside).funcs[0].status, Status::Unsupported(_)));
    }
}

#[test]
fn doubleword_is_not_two_independent_scalars() {
    let src = "#[no_mangle] pub fn f(x:u64)->u64{x}";
    let report = check(src);
    assert_eq!(report.funcs[0].status, Status::Proved);
    assert!(report.funcs[0].assumes.iter().any(|s| s.contains("doubleword")));
    assert!(matches!(
        check(&src.replace("{x}", "{x ^ 0x100000000}")).funcs[0].status,
        Status::Mismatch(_)
    ));
}
