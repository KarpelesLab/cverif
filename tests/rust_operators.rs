use cverif::{
    image::Image,
    rust::parse_text,
    verify::{Status, verify},
};
#[path = "support/rust_source.rs"]
mod rust_source;

fn check_operators(name: &str, count: usize, changed: &str) {
    let p = parse_text(&format!("{name}.rs"), changed).unwrap();
    // Some implementations are deliberately out of line. Older rustc
    // versions default to legacy symbol mangling even in edition 2024.
    rust_source::check_fixture_with_flags(
        name,
        count,
        &Default::default(),
        &["-C", "symbol-mangling-version=v0"],
        |image| {
            let r = verify(&p, image, &Default::default());
            assert_eq!(r.funcs.len(), count, "{:?}", r.absent);
            for f in r.funcs {
                assert!(matches!(f.status, Status::Mismatch(_)), "{} {:?}", f.name, f.status);
            }
        },
    );
}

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
    check_operators("rust_operators", 12, &changed);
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

#[test]
fn rustc_compound_assignments_capture_the_place_before_the_rhs() {
    let changed = include_str!("corpus/rust_op_assign.rs")
        .replace("^ 17", "^ 16")
        .replace("rotate_right(5)", "rotate_right(6)")
        .replace("^ 11", "^ 10");
    check_operators("rust_op_assign", 8, &changed);
}

#[test]
fn compound_assignments_use_only_the_mutable_unit_returning_trait() {
    let src = "#[repr(transparent)] struct W(u32);
        use core::ops::AddAssign as Update;
        impl Update<u32> for W { fn add_assign(&mut self, rhs:u32) { self.0 ^= rhs; } }
        #[no_mangle] fn f(x:u32) -> u32 { let mut a=W(x); a += 0; a.0 }";
    for body in [
        "a += 0",
        "a.add_assign(0)",
        "Update::add_assign(&mut a, 0)",
        "<W as Update<u32>>::add_assign(&mut a, 0)",
        "let _:() = { a += 0 }",
    ] {
        let result = status(&src.replace("a += 0", body));
        assert_eq!(result, Status::Proved, "{body}");
    }
    assert_eq!(status(&src.replace("core::ops", "std::ops")), Status::Proved);
    let competing = format!(
        "{src}
        impl W {{fn add_assign(&mut self, rhs:u32) {{self.0 ^= rhs ^ 1;}}}}
        impl core::ops::Add<u32> for W {{type Output=Self; fn add(self,rhs:u32)->Self {{Self(self.0 ^ rhs ^ 2)}}}}"
    );
    assert_eq!(status(&competing), Status::Proved);
    for body in ["W::add_assign(&mut a, 0)", "a = a + 0"] {
        let result = status(&competing.replace("a += 0", body));
        assert!(matches!(result, Status::Mismatch(_)), "{body} {result:?}");
    }
    for source in [
        src.replace("core::ops::AddAssign", "other::core::ops::AddAssign"),
        src.replace("core::ops::AddAssign", "core::ops::Add"),
        src.replace("core::ops::AddAssign", "core::ops::SubAssign"),
        src.replace("fn add_assign", "fn add"),
        src.replace("&mut self", "&self"),
        src.replace("&mut self", "mut self"),
        src.replace("rhs:u32", "rhs:u8"),
        src.replace("for W", "for &mut W"),
        src.replace("impl Update", "impl<T> Update"),
        src.replace("fn add_assign", "type Output=u32; fn add_assign"),
        src.replace(") { self.0 ^= rhs; }", ") -> u32 { self.0 ^ rhs }"),
        src.replace("fn add_assign", "#[cfg(feature=\"unknown\")] fn add_assign"),
        src.replace("a += 0", "a += W(0)"),
        src.replace("a += 0", "a -= 0"),
        src.replace("a += 0", "Update::add_assign(a, 0)"),
        format!("{src} impl Update<usize> for W {{ fn add_assign(&mut self, rhs:usize) {{ self.0 = rhs as u32; }} }}"),
    ] {
        let result = status(&source);
        assert!(matches!(result, Status::Unsupported(_)), "{source} {result:?}");
    }
}

#[test]
fn rustc_generic_operator_bodies_use_the_concrete_type_and_const_bindings() {
    let mut changed = include_str!("corpus/rust_generic_ops.rs").to_owned();
    for (from, to) in [
        ("self.0 + rhs.0", "self.0"),
        ("self.0 - rhs", "rhs - self.0"),
        ("Self(-self.0)", "Self(self.0)"),
        ("!self.0", "self.0"),
        ("self.0 += rhs", "self.0 = rhs"),
        ("^ WIDTH as u32", "^ WIDTH as u32 ^ 1"),
        ("other.0", "self.0"),
        ("^ 31", "^ 30"),
        ("^ 47", "^ 46"),
        ("self.x", "_rhs.x"),
        ("delta.0", "self.0"),
    ] {
        assert_eq!(changed.matches(from).count(), 1, "{from}");
        changed = changed.replace(from, to);
    }
    check_operators("rust_generic_ops", 26, &changed);
}

#[test]
fn generic_operator_bounds_and_projections_require_exact_rust_types() {
    let src = "#[repr(transparent)] struct W<T>(T);
        use core::ops::Add;
        impl<T: Add<Output=T>> Add for W<T> {
            type Output=T;
            fn add(self, rhs:Self)->Self::Output {self.0}
        }
        #[no_mangle] fn f(x:W<u32>, y:W<u32>)-><W<u32> as Add>::Output {x+y}";
    for implementation in [
        "impl<T> Add for W<T>",
        "impl<T: Copy + Add<Output=T>> Add<Self> for W<T>",
        "impl<T: Add<T,Output=T>> Add<W<T>> for W<T>",
        "impl<T> Add for W<T> where T:Add<u32, Output=u32>",
        "impl<T: Add<Output=T>> Add for W<T>",
    ] {
        let source = src.replace("impl<T: Add<Output=T>> Add for W<T>", implementation);
        assert_eq!(status(&source), Status::Proved, "{implementation}");
    }
    for source in [
        src.replace("Add<Output=T>", "Missing"),
        src.replace("Add<Output=T>", "other::ops::Add<Output=T>"),
        src.replace("Add<Output=T>", "Add<Output=usize>"),
        src.replace("Add<Output=T>", "Add<usize, Output=T>"),
        src.replace("Add<Output=T>", "core::ops::Neg<Output=T>"),
        src.replace("Add<Output=T>", "core::ops::AddAssign<Output=T>"),
        src.replace("Add<Output=T>", "Add<Output=T> + Missing"),
        src.replace("for W<T> {", "for W<T> where T:Missing {"),
        src.replace("for W<T> {", "for W<T> where Other:Missing {"),
        src.replace("y:W<u32>", "y:W<usize>"),
        src.replace("Add for W<T>", "Add<W<usize>> for W<T>"),
        src.replace("Add for W<T>", "Add<Missing> for W<T>"),
        src.replace("impl<T:", "#[cfg(flag)] impl<T:"),
    ] {
        let result = status(&source);
        assert!(matches!(result, Status::Unsupported(_)), "{source} {result:?}");
    }
}

#[test]
fn unknown_specializations_cannot_hide_competing_implementations() {
    let src = "#[repr(C)] struct Pair<A,B>(A,B);
        use core::ops::Add;
        impl<T> Add<u32> for Pair<T,u32> {
            type Output=T;
            fn add(self, _:u32)->T {self.0}
        }
        #[no_mangle] fn f(x:Pair<u32,u32>,y:u32)->u32 { x+y }";
    assert_eq!(status(src), Status::Proved);
    for declaration in [
        "impl<T> Add<usize> for Pair<T,Unknown>",
        "impl<T> Add<usize> for Pair<T,T>",
        "impl<T,U> Add<U> for Pair<T,u32>",
        "impl<T> Add<Unknown> for Pair<T,u32>",
    ] {
        let source = format!("{src} {declaration} {{ type Output=u32; fn add(self, _:usize)->u32 {{ 0 }} }}");
        let result = status(&source);
        assert!(matches!(result, Status::Unsupported(_)), "{declaration} {result:?}");
    }
    // Matching a repeated parameter requires identical Rust arguments.
    let other =
        format!("{src} impl<T> Add<usize> for Pair<T,T> {{ type Output=u32; fn add(self, _:usize)->u32 {{ 0 }} }}");
    let distinct = other.replace("Pair<u32,u32>,y:u32)->u32", "Pair<usize,u32>,y:u32)->usize");
    assert_eq!(status(&distinct), Status::Proved);
}
