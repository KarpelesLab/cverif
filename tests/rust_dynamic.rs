use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_dynamic_dispatch() {
    rust_source::check_fixture("rust_dynamic", 6);
}

fn check(src: &str) -> cverif::verify::Report {
    let p = cverif::rust::parse_text("dynamic.rs", src).unwrap();
    // ldr r3,[r1,#12] ; mov r1,r2 ; bx r3
    let i = Image::from_raw(&[0xcb, 0x68, 0x11, 0x46, 0x18, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default())
}

#[test]
fn vtable_slot_and_input_are_observable() {
    let src = "trait T {fn a(&self,x:u32)->u32; fn b(&self,x:u32)->u32;}
        #[no_mangle] pub fn f(t:&dyn T,x:u32)->u32 { t.a(x) }";
    let r = check(src);
    assert_eq!(r.funcs[0].status, Status::Proved);
    assert!(r.funcs[0].assumes.iter().any(|s| s.contains("vtable")));
    for wrong in ["t.b(x)", "t.a(x ^ 1)"] {
        assert!(matches!(
            check(&src.replace("t.a(x)", wrong)).funcs[0].status,
            Status::Mismatch(_)
        ));
    }
    for other in [
        src.replace("trait T {", "trait T: Base {"),
        src.replace("fn b", "fn extra<X>(&self,x:X); fn b"),
        src.replace("fn b", "type Item; fn b"),
    ] {
        assert!(matches!(check(&other).funcs[0].status, Status::Unsupported(_)));
    }
}

#[test]
fn rustc_dynamic_supertraits() {
    rust_source::check_fixture_with("rust_dyn_parents", 6, |image| {
        let src = include_str!("corpus/rust_dyn_parents.rs");
        for (function, old, new) in [
            ("shared", "op.base(x)", "op.other(x)"),
            ("first_branch", "First + branches::Right", "branches::Right + First"),
            ("second_branch", "op.right(x)", "op.right(x ^ 1)"),
            ("after_parents", " + branches::Inherited", ""),
            ("nested", "Extra + Joint", "Joint + Extra"),
            ("nested", "consume(self)", "consume(self) where Self: Sized"),
            (
                "after_parents",
                "hidden(&self) where Self: core::marker::Sized",
                "hidden(&self)",
            ),
            ("nested_parent", "op.last(x)", "op.base(x)"),
        ] {
            let p = cverif::rust::parse_text("parents.rs", &src.replace(old, new)).unwrap();
            let mut opts = cverif::verify::Options::default();
            opts.only.push(function.into());
            let r = verify(&p, image, &opts).funcs.remove(0);
            assert!(
                matches!(r.status, Status::Mismatch(_)),
                "{function} {new} {:?}",
                r.status
            );
        }
    });
}

#[test]
fn dynamic_lookup_requires_complete_unambiguous_parents() {
    let src = "trait Parent { fn a(&self,x:u32)->u32; }
        trait Child: Parent {}
        #[no_mangle] pub fn f(t:&dyn Child,x:u32)->u32 { t.a(x) }";
    assert_eq!(check(src).funcs[0].status, Status::Proved);
    for other in [
        src.replace("trait Parent {", "trait Parent: Child {"),
        src.replace("trait Parent {", "trait Parent: Missing {"),
        src.replace("trait Parent {", "trait Parent { type Item;"),
        src.replace("fn a", "#[cfg(feature=\"a\")] fn extra(&self); fn a"),
        src.replace("fn a", "#[track_caller] fn a"),
        src.replace(
            "trait Child: Parent",
            "trait B { fn a(&self,x:u32)->u32; } trait Child: Parent + B",
        ),
        src.replace("trait Parent", "trait Parent<T>")
            .replace("Child: Parent", "Child: Parent<u32>"),
    ] {
        assert!(
            matches!(check(&other).funcs[0].status, Status::Unsupported(_)),
            "{other}"
        );
    }
}

#[test]
fn sized_only_methods_do_not_shift_other_slots() {
    let src = "trait Parent {
            fn hidden(&self,x:u32)->u32 where Self:Sized;
            fn a(&self,x:u32)->u32;
        }
        trait Child: Parent {}
        #[no_mangle] pub fn f(t:&dyn Child,x:u32)->u32 { t.a(x) }";
    assert_eq!(check(src).funcs[0].status, Status::Proved);
    for visible in ["fn hidden(&self,x:u32)->u32", "fn hidden(self,x:u32)->u32"] {
        let changed = src.replace("fn hidden(&self,x:u32)->u32 where Self:Sized", visible);
        assert!(matches!(check(&changed).funcs[0].status, Status::Mismatch(_)));
    }
    for hidden in [
        src.replace("t.a(x)", "t.hidden(x)"),
        src.replace("t.a(x)", "t.hidden(x)")
            .replace("&self,x:u32)->u32 where Self:Sized", "self,x:u32)->u32"),
        format!("trait Sized {{}} {src}"),
        src.replace("where Self:Sized", "where Self:Unknown"),
    ] {
        assert!(
            matches!(check(&hidden).funcs[0].status, Status::Unsupported(_)),
            "{hidden}"
        );
    }
}

#[test]
fn dynamic_aliases_require_known_candidates() {
    let src = "mod traits {
            pub trait Parent { fn a(&self,x:u32)->u32; }
            pub trait Child: Parent {}
        }
        use traits::Child as Local;
        #[no_mangle] pub fn f(t:&dyn Local,x:u32)->u32 { t.a(x) }";
    assert_eq!(check(src).funcs[0].status, Status::Proved);
    for more in [
        "use other::Unknown;",
        "use other::Unknown as _;",
        "trait Other { fn a(&self, x:u32)->u32; }",
        "trait Other { fn r#a(&self, x:u32)->u32; }",
    ] {
        assert!(
            matches!(check(&format!("{more} {src}")).funcs[0].status, Status::Unsupported(_)),
            "{more}"
        );
    }
}
