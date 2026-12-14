#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_inert_attributes_and_literal_link_names() {
    rust_source::check_fixture("rust_attributes", 4);
}

#[test]
fn unsupported_attributes_and_escapes_are_not_ignored() {
    for attr in [
        "other::skip",
        "rustfmt::other",
        "rustfmt::skip::other",
        "expect::other",
        "export_name = \"x\\nwrong\"",
    ] {
        let source = format!("#[{attr}] pub fn f(x:u32)->u32 {{x}}");
        assert!(cverif::rust::parse_text("attr.rs", &source).is_err(), "{attr}");
    }
}

#[test]
fn forwarded_metadata_stays_opaque_and_active_attributes_are_checked() {
    use cverif::image::Image;
    use cverif::verify::{Status, verify};
    let src = r#"
        macro_rules! consume { (inline) => { 42 }; ($meta:meta) => { 17 } }
        macro_rules! forward { ($m:meta) => { consume!($m) } }
        #[no_mangle] pub fn f() -> u32 { forward!(inline) }
    "#;
    let p = cverif::rust::parse_text("metadata.rs", src).unwrap();
    for n in [17, 42] {
        let image = Image::from_raw(&[n, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        let status = verify(&p, &image, &Default::default()).funcs.remove(0).status;
        if n == 17 {
            assert_eq!(status, Status::Proved);
        } else {
            assert!(matches!(status, Status::Mismatch(_)));
        }
    }
    let attr = r#"
        macro_rules! emit { ($m:meta) => { #[$m] #[no_mangle] fn f()->u32 { 42 } } }
        emit!(unknown::attribute);
    "#;
    assert!(cverif::rust::parse_text("metadata.rs", attr).is_err());
}

#[test]
fn calling_attributes_still_identify_native_symbols() {
    use cverif::image::Image;
    use cverif::verify::{Status, verify};
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T _RNvC3app1f\n").unwrap();
    let src = "#[track_caller] pub unsafe fn f(x:u32)->u32 { x }";
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let r = verify(&p, &image, &Default::default());
    assert_eq!(r.funcs.len(), 1);
    assert_eq!(r.funcs[0].status, Status::Proved);
    assert!(r.funcs[0].assumes.iter().any(|s| s.contains("track_caller")));
    let src = r#"#[target_feature(enable="dsp")] pub unsafe fn f(x:u32)->u32 { x }"#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let r = verify(&p, &image, &Default::default());
    assert_eq!(r.funcs.len(), 1);
    assert!(matches!(&r.funcs[0].status, Status::Unsupported(why) if why.contains("attribute")));
}

#[test]
fn track_caller_hidden_input_is_arbitrary_and_function_pointers_need_a_shim() {
    use cverif::image::Image;
    use cverif::verify::{Status, verify};
    for (params, code) in [
        ("x:u32", [0x08, 0x46, 0x70, 0x47]),                      // mov r0,r1
        ("x:u32, a:u32, b:u32, c:u32", [0x00, 0x98, 0x70, 0x47]), // ldr r0,[sp]
    ] {
        let src = format!("#[track_caller] #[no_mangle] pub fn f({params})->u32 {{ x }}");
        let p = cverif::rust::parse_text("app.rs", &src).unwrap();
        let image = Image::from_raw(&code, 0x1000, "00001000 T f\n").unwrap();
        let r = verify(&p, &image, &Default::default());
        assert!(matches!(r.funcs[0].status, Status::Mismatch(_)), "{:?}", r.funcs);
    }
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for src in [
        "#[track_caller] #[no_mangle] fn f(x:u32)->u32{core::panic::Location::caller().line()}",
        "#[track_caller] fn g(x:u32)->u32{x} #[no_mangle] fn f(x:u32)->u32{let p:fn(u32)->u32=g; p(x)}",
    ] {
        let p = cverif::rust::parse_text("app.rs", src).unwrap();
        let r = verify(&p, &image, &Default::default());
        assert!(matches!(r.funcs[0].status, Status::Unsupported(_)), "{:?}", r.funcs);
    }
}

#[test]
fn rustc_block_scoped_constants() {
    rust_source::check_fixture("rust_constants", 6);
}
