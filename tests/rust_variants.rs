use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_local_enums() {
    rust_source::check_fixture("rust_variants", 8);
}

fn check(function: &str) -> Status {
    let src = format!("enum V {{ Pair(u32,u32), Empty }} #[no_mangle] pub fn f{function}");
    let p = cverif::rust::parse_text("variants.rs", &src).unwrap();
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &image, &Default::default()).funcs.remove(0).status
}

#[test]
fn selector_and_active_fields_matter() {
    let src = "(x:u32)->u32 { let v = if x==0 { V::Empty } else { V::Pair(x, 8) };
        match v { V::Empty => 0, V::Pair(a,b) => a } }";
    assert_eq!(check(src), Status::Proved);
    assert!(matches!(check(&src.replace("=> a", "=> b")), Status::Mismatch(_)));
    assert!(matches!(check(&src.replace("x==0", "x==1")), Status::Mismatch(_)));
    assert!(matches!(
        check(&src.replace("V::Empty => 0,", "")),
        Status::Unsupported(_)
    ));
}

#[test]
fn private_layout_cannot_cross_an_abi() {
    assert!(matches!(check("(v:V)->u32 { 42 }"), Status::Unsupported(_)));
    assert!(matches!(check("(v:&V)->u32 { 42 }"), Status::Unsupported(_)));
    assert!(matches!(
        check("(v:u32)->u32 { core::mem::size_of::<V>() as u32 }"),
        Status::Unsupported(_)
    ));
}

#[test]
fn enum_globs_respect_explicit_imports_and_variant_identity() {
    let src = r#"
        mod first { #[repr(u8)] pub enum State { Done = 7 } }
        mod second { #[repr(u8)] pub enum State { Done = 4, Empty = 12 } }
        use crate::first::State::*;
        use crate::second::State::Done;
        #[no_mangle] pub fn f(x:u32)->u32 { x + Done as u32 }
    "#;
    let image = Image::from_raw(&[4, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |s: &str| {
        let p = cverif::rust::parse_text("variants.rs", s).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(check(src), Status::Proved);
    assert!(matches!(
        check(&src.replace("Done = 4", "Done = 5")),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        check(&src.replace("use crate::second::State::Done;", "")),
        Status::Mismatch(_)
    ));
}

#[test]
fn enum_globs_reject_private_ambiguous_and_unknown_variants() {
    for src in [
        "mod m { enum Kind { A } } use m::Kind::*;",
        "enum A { Value } enum B { Value } use A::*; use B::*;",
        "enum A { #[cfg(maybe)] Value, Known } use A::*;",
        "enum A { u32 } use A::*;",
    ] {
        assert!(cverif::rust::parse_text("variants.rs", src).is_err(), "{src}");
    }
}

#[test]
fn cfg_variants_change_following_discriminants() {
    let src = r#"
        #[repr(u8)]
        enum Kind {
            Initial = 2,
            #[cfg_attr(all(), cfg(feature = "fast"))]
            Optional = (1 << 2),
            #[doc = "Selected after cfg"]
            Next,
        }
        use Kind::*;
        #[no_mangle] pub fn f(x:u32)->u32 { x + Next as u32 }
    "#;
    let image = Image::from_raw(&[5, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |s: &str, opts: &cverif::c::Options| {
        let p = cverif::c::parse_text("variants.rs", s, opts).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    let mut opts = cverif::c::Options::default();
    assert!(cverif::c::parse_text("variants.rs", src, &opts).is_err());
    let qualified = src.replace("use Kind::*;", "").replace("+ Next", "+ Kind::Next");
    assert!(matches!(check(&qualified, &opts), Status::Unsupported(_)));
    opts.rust.complete = true;
    assert!(matches!(check(src, &opts), Status::Mismatch(_)));
    opts.rust.add_cfg("feature=\"fast\"").unwrap();
    assert_eq!(check(src, &opts), Status::Proved);
}
