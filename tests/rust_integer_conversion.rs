use cverif::image::Image;
use cverif::verify::{Status, verify};

#[path = "support/rust_source.rs"]
mod rust_source;

fn raw(src: &str) -> Status {
    let p = cverif::rust::parse_text("integer.rs", src).unwrap();
    let i = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn rustc_integer_conversions() {
    let changed = include_str!("corpus/rust_integer_conversion.rs")
        .replace("return 19", "return 20")
        .replace("wrapping_add(9)", "wrapping_add(8)")
        .replace("0x7fff", "0x6fff")
        .replace("17", "18")
        .replace("0x3fff", "0x2fff")
        .replace("0x1fff", "0x0fff")
        .replace("wrapping_add(5)", "wrapping_add(4)");
    let p = cverif::rust::parse_text("changed.rs", &changed).unwrap();
    rust_source::check_fixture_with("rust_integer_conversion", 7, |image| {
        let report = verify(&p, image, &Default::default());
        assert_eq!(report.funcs.len(), 7);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{}: {:?}", f.name, f.status);
        }
    });
}

#[test]
fn conversion_bounds_apply_even_when_the_result_is_unused() {
    for (target, inside, outside) in [
        ("u8", "255u16", "256u16"),
        ("i8", "-128i32", "-129i32"),
        ("i8", "127i32", "128i32"),
        ("i16", "32767u16", "32768u16"),
        ("u16", "65535usize", "65536usize"),
        ("u16", "0i8", "-1i8"),
        ("u32", "0i32", "-1i32"),
        ("usize", "4294967295u64", "4294967296u64"),
        ("isize", "-2147483648i64", "-2147483649i64"),
        ("u64", "0i32", "-1i32"),
        ("i64", "9223372036854775807u64", "9223372036854775808u64"),
        ("i64", "-9223372036854775808i128", "-9223372036854775809i128"),
        ("u64", "18446744073709551615u128", "18446744073709551616u128"),
        ("u128", "0i128", "-1i128"),
        ("i128", "0u128", "u128::MAX"),
    ] {
        let convert = |value| {
            raw(&format!(
                "#[no_mangle] fn f(x:u32)->u32 {{ let _: {target} = {target}::try_from({value}).unwrap(); x }}"
            ))
        };
        assert_eq!(convert(inside), Status::Proved, "{inside} to {target}");
        let status = convert(outside);
        assert!(
            matches!(&status, Status::Unsupported(s) if s.contains("may panic")),
            "{outside} to {target}: {status:?}"
        );
    }
    let guarded = r#"#[no_mangle] fn f(x:u32)->u32 {
        if x <= 65535 { let _: u16 = x.try_into().expect("len"); }
        x
    }"#;
    assert_eq!(raw(guarded), Status::Proved);
    assert!(matches!(raw(&guarded.replace("65535", "65536")), Status::Unsupported(s) if s.contains("may panic")));
}

#[test]
fn conversion_source_precedes_the_eager_message() {
    let source = r#"#[no_mangle] fn f(mut x:u32)->u32 {
        let mut n = 0u32;
        let y = u32::try_from({ n += 1; x }).expect({
            x = 1;
            "message"
        });
        y ^ x ^ n
    }"#;
    assert_eq!(raw(source), Status::Proved);
    assert!(matches!(raw(&source.replace("x = 1", "x = 2")), Status::Mismatch(_)));
}

#[test]
fn conversion_method_resolution_and_operands() {
    let check = |head: &str, call: &str| raw(&format!("{head} #[no_mangle] fn f(x:u32)->u32 {{ {call} }}"));
    let local = r#"
        trait TryFrom<T> { fn try_from(x: T) -> Result<u32, u32>; }
        impl TryFrom<u32> for u32 {
            fn try_from(x: u32) -> Result<u32, u32> { Ok(x ^ 1) }
        }
    "#;
    let status = check(local, "<u32 as TryFrom<u32>>::try_from(x).unwrap()");
    assert!(
        matches!(status, Status::Unsupported(_) | Status::Mismatch(_)),
        "{status:?}"
    );
    for (head, call) in [
        ("", "x.try_into().unwrap()"),
        ("", "u32::try_into(x).unwrap()"),
        ("", "TryFrom::try_from(x).unwrap()"),
        ("", "TryFrom::<u32>::try_from(x).unwrap()"),
        ("", "<u32>::try_from(x).unwrap()"),
        ("type Count = u32;", "Count::try_from(x).unwrap()"),
        ("use core::convert::TryInto as T;", "T::try_into(x).unwrap()"),
        (
            "use std::convert::TryFrom as T;",
            "<u32 as T<u32>>::try_from(x).unwrap()",
        ),
    ] {
        assert_eq!(check(head, call), Status::Proved, "{head} {call}");
    }
    for (head, call) in [
        ("trait T { fn try_from(x:u32)->u32; }", "u32::try_from(x).unwrap()"),
        ("trait T { fn r#try_into(self)->u32; }", "x.try_into().unwrap()"),
        ("trait T { fn unwrap(self)->u32; }", "x.try_into().unwrap()"),
        ("use other::TryInto;", "x.try_into().unwrap()"),
        ("use other::TryFrom as _;", "u32::try_from(x).unwrap()"),
        (
            "mod core {}",
            "<u32 as core::convert::TryFrom<u32>>::try_from(x).unwrap()",
        ),
        ("", "<u32 as other::TryFrom<u32>>::try_from(x).unwrap()"),
        ("", "<u32 as TryFrom<u16>>::try_from(x).unwrap()"),
        ("", "u32::try_from(1.0f32).unwrap()"),
        ("", "u32::try_from(x,x).unwrap()"),
        ("", "u32::try_from(x).expect(1u32)"),
        ("", "x.try_into(1).unwrap()"),
        ("", "x.try_into().unwrap() as u32"),
    ] {
        let status = check(head, call);
        assert!(matches!(status, Status::Unsupported(_)), "{head} {call}: {status:?}");
    }
}
