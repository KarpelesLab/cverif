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

#[test]
fn rustc_fieldless_enum_components() {
    let src = include_str!("corpus/rust_enum_fields.rs");
    rust_source::check_fixture_with("rust_enum_fields", 15, |image| {
        for (name, from, to) in [
            ("make_cell", "Low = -5", "Low = -4"),
            ("read_cell", "cell.n ^ 3", "cell.n ^ 4"),
            ("make_cell", "low { Mode::Low", "low { Mode::Off"),
            ("make_cell", "n: n ^ 7", "n: n ^ 8"),
            ("edit_cell", "cell.mode = Mode::High", "cell.mode = Mode::Off"),
            ("shuffle", "pair.1 ^ 13", "pair.1 ^ 12"),
            ("shuffle", "13, pair.0", "13, Mode::Low"),
            ("ranks", "pair.0.reverse()", "pair.0"),
            ("ranks", "pair.1, pair.0.reverse()", "Sparse::Start, pair.0.reverse()"),
            ("stack", "p.1 as u32", "Switch::Off as u32"),
            ("switch_word", "Switch::On } else", "Switch::Off } else"),
            ("small", "s.order = Ordering::Less", "s.order = Ordering::Greater"),
            ("small", "s.n ^= 19", "s.n ^= 18"),
            ("large", "s.n ^= 23", "s.n ^= 22"),
            ("large", "s.code = Sparse::Stop", "s.code = Sparse::Start"),
            ("single", "Sparse::Start => 29", "Sparse::Start => 28"),
            ("triple", "s.1, s.0, s.2.reverse()", "s.0, s.1, s.2.reverse()"),
            ("triple", "s.2.reverse()", "s.2"),
            ("last", "37, s.1, s.2", "37, s.1, Sparse::Stop"),
            ("wide_pair", "41, p.0", "41, Mode::Off"),
            ("wide_tag", "43, p.0", "43, Wide::High"),
            ("float_pair", "(p.1, p.0)", "(p.1, Mode::Off)"),
        ] {
            assert!(src.contains(from), "{from}");
            let altered = cverif::rust::parse_text("fields.rs", &src.replace(from, to)).unwrap();
            let mut opts = cverif::verify::Options::default();
            opts.only.push(name.into());
            let f = verify(&altered, image, &opts).funcs.remove(0);
            assert!(matches!(f.status, Status::Mismatch(_)), "{name} {to}: {:?}", f.status);
        }
    });
}

fn enum_code(src: &str, code: &[u16]) -> cverif::verify::Report {
    let bytes: Vec<_> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let image = Image::from_raw(&bytes, 0x1000, "00001000 T f\n").unwrap();
    let prog = cverif::rust::parse_text("enum_fields.rs", src).unwrap();
    verify(&prog, &image, &Default::default())
}

#[test]
fn untouched_copies_have_only_the_declared_discriminants() {
    // These functions return the entire aggregate without reading any
    // field in the source. The binary changes a different field only
    // when it sees a selected tag. Test a hole and both signed extremes.
    for (decl, name, code, cmp) in [
        ("", "(Mode,u32)", &[0x2800, 0xd100, 0x3101, 0x4770][..], 0),
        // lsrs r1,r0,#8; uxtb r1,r1; cmp r1,#tag; bne; adds r0,#1; bx lr
        (
            "#[repr(C)] struct S(u8,Mode,u8);",
            "S",
            &[0x0a01, 0xb2c9, 0x2900, 0xd100, 0x3001, 0x4770],
            2,
        ),
        // r0 points to the result, r1 to the input copy. Read both words,
        // test the low byte of the second word, and write both words back.
        (
            "#[repr(C)] struct S(u32,Mode,u16);",
            "S",
            &[0x680a, 0x684b, 0xb2d9, 0x2900, 0xd100, 0x3201, 0x6002, 0x6043, 0x4770],
            3,
        ),
    ] {
        let src = format!(
            "#[repr(i8)] enum Mode {{ Low=-5, Off=0, High=9 }} {decl} #[no_mangle] fn f(x:{name})->{name}{{x}}"
        );
        for tag in [4, 251, 9] {
            let mut bytes = code.to_vec();
            bytes[cmp] |= tag;
            let f = enum_code(&src, &bytes).funcs.remove(0);
            assert!(f.assumes.iter().any(|s| s.contains("valid discriminants")), "{f:?}");
            if tag == 4 {
                assert_eq!(f.status, Status::Proved, "{src}");
            } else {
                assert!(
                    matches!(f.status, Status::Mismatch(_)),
                    "{src} tag {tag}: {:?}",
                    f.status
                );
            }
        }
    }
}

#[test]
fn only_binary_u8_enum_fields_use_the_boolean_pair_convention() {
    let run = |repr: &str, body: &str, code: &[u16]| {
        let src = format!("#[repr({repr})] enum Flag {{ No, Yes }} #[no_mangle] fn f{body}");
        enum_code(&src, code).funcs.remove(0).status
    };
    // Only an i1 argument arrives zero-extended to the full word.
    // Only an i1 result ignores bit 1 of the field's register.
    for (body, code) in [
        ("(x:(Flag,u32))->u32{x.0 as u32}", &[0x4770][..]),
        ("(x:u32)->(u32,Flag){(x,Flag::No)}", &[0x2102, 0x4770]),
        ("(a:u32,b:u32,c:u32,x:(u8,Flag))->u32{x.1 as u32}", &[0x9800, 0x4770]),
    ] {
        assert_eq!(run("u8", body, code), Status::Proved);
        for repr in ["i8", "u16"] {
            assert!(matches!(run(repr, body, code), Status::Mismatch(_)), "{repr} {body}");
        }
    }
    // In a private result buffer all eight bits matter even for Flag.
    let body = "()->(u64,Flag){(0u64,Flag::No)}";
    let store = |byte: u16| run("u8", body, &[0x2100, 0x6001, 0x6041, 0x2100 | byte, 0x7201, 0x4770]);
    assert_eq!(store(0), Status::Proved);
    assert!(matches!(store(2), Status::Mismatch(_)));
}

#[test]
fn enum_tuple_layout_requires_known_field_order() {
    let src = "use core::cmp::Ordering; #[repr(i8)] enum Mode { Low=-5, High=9 }
        #[no_mangle] fn f(x:(Mode,Ordering))->(Mode,Ordering){x}";
    let f = check(src).funcs.remove(0);
    assert_eq!(f.status, Status::Proved);
    assert!(f.assumes.iter().any(|s| s.contains("core paths")));
    assert!(f.assumes.iter().any(|s| s.contains("valid discriminants")));
    for fields in ["Mode,Ordering,u8", "u8,Mode,u8", "Mode,Mode,u32"] {
        let s = src.replace("Mode,Ordering", fields);
        assert!(matches!(check(&s).funcs[0].status, Status::Unsupported(_)), "{s}");
    }
}
