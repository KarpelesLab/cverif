use cverif::verify::{Status, verify};

#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_repeated_and_forwarded_item_fragments() {
    rust_source::check_fixture_with("rust_macro_items", 7, |image| {
        let original = include_str!("corpus/rust_macro_items.rs");
        let changed = original
            .replace("STEP: Word = 5", "STEP: Word = 8")
            .replace("rotate_right(7)", "rotate_right(8)")
            .replace("x ^ 9", "x ^ 8")
            .replace("wrapping_mul(3)", "wrapping_mul(5)")
            .replace("rotate_left(11)", "rotate_left(12)")
            .replacen("5u32", "1u32", 1)
            .replace("make!(); => 2u32", "make! {}; => 2u32");
        let p = cverif::rust::parse_text("changed.rs", &changed).unwrap();
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 7);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{}: {:?}", f.name, f.status);
        }
    });
}

#[test]
fn uncertain_items_cannot_select_a_fallback_arm() {
    for item in [
        "fn broken()",
        "const N: u32 = { 1 }",
        "make!()",
        "fn f() -> ty!{} { 2 }",
        "#![allow(dead_code)] struct T;",
    ] {
        let src = format!(
            r#"
            macro_rules! choose {{
                ($i:item) => {{ const X: u32 = 1; }};
                ($($other:tt)*) => {{ const X: u32 = 2; }};
            }}
            choose! {{ {item} }}
            #[no_mangle] pub fn f() -> u32 {{ X }}
        "#
        );
        assert!(cverif::rust::parse_text("uncertain.rs", &src).is_err(), "{item}");
    }
}

#[test]
fn an_item_cannot_be_split_by_a_repetition_or_reparsed_as_a_definition() {
    let src = r#"
        macro_rules! attempt {
            ($($x:ident)fn+ () {}) => { 9u32 };
            ($first:ident $i:item) => { 3u32 };
        }
        macro_rules! pass {
            ($i:item) => { attempt!(prefix $i) };
        }
        #[no_mangle] pub fn f() -> u32 { pass!(fn x() {}) }
    "#;
    let p = cverif::rust::parse_text("separator.rs", src).unwrap();
    for (value, expected) in [(3, true), (9, false)] {
        let image = cverif::image::Image::from_raw(&[value, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        let status = verify(&p, &image, &Default::default()).funcs.remove(0).status;
        if expected {
            assert_eq!(status, Status::Proved);
        } else {
            assert!(matches!(status, Status::Mismatch(_)));
        }
    }

    let definition = r#"
        macro_rules! outer {
            ($i:item) => { macro_rules! inner { () => { $i }; } };
        }
        outer! { fn helper() {} }
        inner!();
    "#;
    let error = cverif::rust::parse_text("definition.rs", definition).err().unwrap();
    assert!(error.contains("opaque Rust macro fragment in macro 'inner'"), "{error}");
}
