use cverif::image::Image;
use cverif::verify::{Status, verify};

#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_macro_fragment_calls() {
    rust_source::check_fixture_with("rust_macro_fragments", 9, |image| {
        let original = include_str!("corpus/rust_macro_fragments.rs");
        let changed = original
            .replace("rotate_left(3)", "rotate_left(4)")
            .replace("wrapping_sub", "wrapping_add")
            .replace("v ^ y", "v.wrapping_add(y)")
            .replace("x.wrapping_add(z)", "x.wrapping_sub(z)")
            .replace("wrapping_add(9)", "wrapping_add(8)")
            .replace("kind!(A + B)", "kind!(A B)")
            .replace("kind!(Vec<u8>=5u32)", "kind!(Vec<u8>=6u32)")
            .replace("path!(Vec<u8>> 1u32)", "path!(Vec<u8>> 2u32)")
            .replace("distinct!(Vec<u8>>=4u32)", "distinct!(Vec<u8>>=5u32)");
        let p = cverif::rust::parse_text("changed.rs", &changed).unwrap();
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 9);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{}: {:?}", f.name, f.status);
        }
    });
}

#[test]
fn grouped_closure_operands_are_whole_and_lexically_scoped() {
    let check = |body: &str| {
        let src = format!("#[no_mangle] pub fn f(mut x:u32)->u32 {{ {body} }}");
        let p = cverif::rust::parse_text("grouped.rs", &src).unwrap();
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(check("let f = ((move || x)); x = 9; (f)()"), Status::Proved);
    assert_eq!(check("let f = || 3; let f = || x; ((f))()"), Status::Proved);
    assert!(matches!(
        check("let f = || x; let f = || 3; ((f))()"),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        check("let _t = (|| x, { x = 3; }); x"),
        Status::Unsupported(_)
    ));
}

#[test]
fn competing_macro_arms_take_one_closure_or_generic_call() {
    let src = include_str!("corpus/rust_macro_competing.rs");
    let mut changed = src.to_owned();
    for (from, to) in [
        ("a ^ b, x, y", "a | b, x, y"),
        ("rotate_left(3)", "rotate_left(4)"),
        ("wrapping_add(7)", "wrapping_add(8)"),
        ("(x, 0), 17", "(x, 0), 18"),
        ("NonZero<u32>", "NonZero<u16>"),
        ("arity!(|a, b| a + b)", "arity!(|a, b| a + b, x)"),
        ("x as u8 as u32", "x as u16 as u32"),
        ("rotate_right(1)", "rotate_right(2)"),
        ("wrapping_add(11)", "wrapping_add(12)"),
        ("arity!(p as *const Pair<A, B>)", "arity!(p as *const Pair<A, B>, x)"),
    ] {
        assert_eq!(changed.matches(from).count(), 1);
        changed = changed.replace(from, to);
    }
    let p = cverif::rust::parse_text("changed.rs", &changed).unwrap();
    rust_source::check_fixture_with("rust_macro_competing", 10, |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 10);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{}: {:?}", f.name, f.status);
        }
    });
}
