use cverif::{
    image::Image,
    rust::parse_text,
    verify::{Status, verify},
};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_operators_use_the_selected_body_and_preserve_operand_order() {
    let changed = include_str!("corpus/rust_operators.rs")
        .replace("^ 17", "^ 16")
        .replace("^ 5", "^ 7")
        .replace("self.0 | rhs.0", "self.0 ^ rhs.0")
        .replace("left.0 = y", "left.0 = y ^ 1")
        .replace("^ 23", "^ 22")
        .replace("wrapping_add(7)", "wrapping_add(8)")
        .replace("wrapping_sub(13)", "wrapping_sub(14)")
        .replace("^ 67", "^ 66");
    let p = parse_text("rust_operators.rs", &changed).unwrap();
    // Five implementations are deliberately out of line. Older rustc
    // versions default to legacy symbol mangling even in edition 2024.
    rust_source::check_fixture_with_flags(
        "rust_operators",
        12,
        &Default::default(),
        &["-C", "symbol-mangling-version=v0"],
        |image| {
            let r = verify(&p, image, &Default::default());
            assert_eq!(r.funcs.len(), 12, "{:?}", r.absent);
            for f in r.funcs {
                assert!(matches!(f.status, Status::Mismatch(_)), "{} {:?}", f.name, f.status);
            }
        },
    );
}

fn status(src: &str) -> Status {
    let p = parse_text("ops.rs", src).unwrap();
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &image, &Default::default()).funcs.remove(0).status
}

const BASIC: &str = "
    #[repr(transparent)] struct W(u32);
    impl core::ops::Add for W {
        type Output = u32;
        fn add(self, rhs: Self) -> Self::Output { self.0 ^ rhs.0 }
    }
    #[no_mangle] fn f(x: u32) -> u32 { W(x) + W(0) }";

#[test]
fn operators_select_imported_standard_traits_and_concrete_input_types() {
    for (prefix, path) in [
        ("", "core::ops::Add"),
        ("", "std::ops::Add"),
        ("use core::ops::Add;", "Add"),
        ("use std::ops::Add as Plus;", "Plus<Self>"),
        ("use core::ops as operations;", "operations::Add<W>"),
    ] {
        let s = format!("{prefix} {}", BASIC.replace("core::ops::Add", path));
        assert_eq!(status(&s), Status::Proved, "{s}");
    }
    let src = format!("use core::ops::Add as Plus; {BASIC}");
    for expression in [
        "W(x).add(W(0))",
        "Plus::add(W(x), W(0))",
        "<W as Plus>::add(W(x), W(0))",
        "<W as Plus<W>>::add(W(x), W(0))",
    ] {
        assert_eq!(
            status(&src.replace("W(x) + W(0)", expression)),
            Status::Proved,
            "{expression}"
        );
    }
    for body in [
        "use core::ops::Add; W(x).add(W(0))",
        "use std::ops::Add as Op; Op::add(W(x), W(0))",
    ] {
        assert_eq!(status(&BASIC.replace("W(x) + W(0)", body)), Status::Proved, "{body}");
    }
    let src = format!("{} #[repr(transparent)] struct Other(u32);", BASIC)
        .replace("Add for", "Add<Other> for")
        .replace("rhs: Self", "rhs: Other");
    assert!(matches!(status(&src), Status::Unsupported(_)));
    assert_eq!(status(&src.replace("W(0)", "Other(0)")), Status::Proved);
}

#[test]
fn qualified_output_types_do_not_declare_aliases_for_standard_crates() {
    for root in ["core", "std"] {
        let src = BASIC.replace("core::ops::Add", &format!("{root}::ops::Add")).replace(
            "fn f(x: u32) -> u32",
            &format!("fn f(x: u32) -> <W as {root}::ops::Add>::Output"),
        );
        assert_eq!(status(&src), Status::Proved, "{src}");
        for alias in ["extern crate other as", "use other as"] {
            let shadowed = format!("{alias} {root}; {src}");
            assert!(matches!(status(&shadowed), Status::Unsupported(_)), "{shadowed}");
        }
    }
}

#[test]
fn infix_operators_ignore_unrelated_methods_and_traits() {
    let inherent = "impl W { fn add(self, rhs: Self) -> u32 { self.0 ^ rhs.0 ^ 1 } }";
    let local = "trait Add { type Output; fn add(self, rhs: Self) -> Self::Output; }
        impl Add for W { type Output = u32; fn add(self, rhs: Self) -> u32 { self.0 ^ rhs.0 ^ 2 } }";
    let src = format!("{local} {inherent} {BASIC}");
    assert_eq!(status(&src), Status::Proved);
    for expression in ["W(x).add(W(0))", "Add::add(W(x), W(0))", "W::add(W(x), W(0))"] {
        let result = status(&src.replace("W(x) + W(0)", expression));
        assert!(matches!(result, Status::Mismatch(_)), "{expression} {result:?}");
    }
}

#[test]
fn unresolved_and_malformed_implementations_stay_unsupported() {
    for s in [
        BASIC.replace("core::ops::Add", "Add"),
        BASIC.replace("core::ops::Add", "other::core::ops::Add"),
        BASIC.replace("core::ops::Add", "core::ops::arith::Add"),
        BASIC.replace("core::ops::Add", "other::ops::Add"),
        BASIC.replace("W(x) + W(0)", "core::ops::arith::Add::add(W(x),W(0))"),
        BASIC.replace("W(x) + W(0)", "<W as core::ops::arith::Add>::add(W(x),W(0))"),
        format!("mod core {{}} {BASIC}"),
        format!(
            "trait Add {{type Output; fn add(self,rhs:Self)->Self::Output;}} {}",
            BASIC.replace("core::ops::Add", "Add")
        ),
        BASIC.replace("impl core", "#[cfg(feature=\"pending\")] impl core"),
        BASIC.replace("fn add", "#[cfg(feature=\"pending\")] fn add"),
        BASIC.replace("type Output = u32;", ""),
        BASIC.replace("Self::Output", "u16"),
        BASIC
            .replace("type Output = u32", "type Output = u16")
            .replace("Self::Output", "u32")
            .replace("W(x) + W(0)", "<W as core::ops::Add>::add(W(x), W(0))"),
        BASIC.replace("fn add", "fn sub"),
        BASIC.replace("self,", "&self,"),
        BASIC.replace("rhs: Self", "rhs: u32"),
        BASIC.replace(" for W", "<u32> for W"),
        BASIC.replace(" for W", "<Unknown> for W"),
        BASIC.replace("impl core", "impl<T> core"),
        BASIC.replace("W(x) + W(0)", "let mut w=W(x); w += W(0); w.0"),
        format!("{BASIC} impl core::ops::Add<Unknown> for W {{ type Output=u32; fn add(self,_:Unknown)->u32{{ 0 }} }}"),
        format!("use core::ops::Add; {BASIC} impl Add<Unknown> for W {{ type Output=u32; fn add(self,_:Unknown)->u32{{ 0 }} }}")
            .replace("W(x) + W(0)", "W::add(W(x), W(0))"),
    ] {
        let result = status(&s);
        assert!(matches!(result, Status::Unsupported(_)), "{s} {result:?}");
    }
}

#[test]
fn overlapping_operand_types_are_not_selected_by_declaration_order() {
    let src = "
        #[repr(transparent)] struct W(u32);
        impl core::ops::Add<u32> for W { type Output=u32; fn add(self,rhs:u32)->u32 { self.0 ^ rhs } }
        impl core::ops::Add<usize> for W { type Output=u32; fn add(self,rhs:usize)->u32 { self.0 ^ rhs as u32 ^ 1 } }
        #[no_mangle] fn f(x:u32)->u32 { W(x) + 0u32 }";
    for source in [
        src.to_owned(),
        src.replace("0u32", "0"),
        src.replace("usize", "u8").replace("0u32", "0"),
    ] {
        assert!(matches!(status(&source), Status::Unsupported(_)), "{source}");
    }
    assert_eq!(status(&src.replace("usize", "u8")), Status::Proved);
}

#[test]
fn unary_dispatch_requires_a_complete_by_value_trait_method() {
    let src = "#[repr(transparent)] struct W(u32);
        use core::ops::Neg as Flip;
        impl Flip for W { type Output = u32; fn neg(self) -> Self::Output { self.0 } }
        impl W { fn neg(self) -> u32 { self.0 ^ 1 } }
        #[no_mangle] fn f(x:u32) -> u32 { -W(x) }";
    for body in ["-W(x)", "Flip::neg(W(x),)", "<W as Flip>::neg(W(x))"] {
        assert_eq!(status(&src.replace("-W(x)", body)), Status::Proved, "{body}");
    }
    assert!(matches!(
        status(&src.replace("-W(x)", "W(x).neg()")),
        Status::Mismatch(_)
    ));
    let not = src
        .replace("core::ops::Neg", "std::ops::Not")
        .replace("neg(", "not(")
        .replace("-W(x)", "!W(x)");
    assert_eq!(status(&not), Status::Proved);
    for s in [
        src.replace("core::ops::Neg", "local::ops::Neg"),
        src.replace("impl Flip for", "impl Flip<W> for"),
        src.replace("impl Flip for W", "impl Flip for &W"),
        src.replace("fn neg(self) -> Self", "fn neg(&self) -> Self"),
        src.replace("fn neg(self) -> Self", "fn neg(self, x:u32) -> Self"),
        src.replace("type Output = u32;", ""),
        src.replace("type Output = u32;", "type Output = u16;")
            .replace("Self::Output", "u32"),
        src.replace("impl Flip", "#[cfg(feature=\"unknown\")] impl Flip"),
        src.replace("-W(x)", "Flip::neg(W(x), W(x))"),
        src.replace("-W(x)", "<W as Flip<W>>::neg(W(x))"),
        not.replace("std::ops::Not", "core::ops::Neg"),
        not.replace("std::ops::Not", "other::std::ops::Not"),
    ] {
        let result = status(&s);
        assert!(matches!(result, Status::Unsupported(_)), "{s} {result:?}");
    }
}
