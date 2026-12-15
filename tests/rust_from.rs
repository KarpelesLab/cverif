use cverif::{
    image::Image,
    rust::parse_text,
    verify::{Status, verify},
};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_numeric_conversions_and_residuals() {
    let mut changed = include_str!("corpus/rust_from.rs").to_owned();
    let edits = [
        ("Ok(x?.into())", "Ok((x? ^ 1).into())"),
        ("i32::from(x?) ^ 13", "i32::from(x?) ^ 12"),
        ("u16::from(y) ^ 77", "u16::from(y) ^ 76"),
        ("i64::from(x)", "i64::from(x as u16)"),
        ("Widen::from(x)", "Widen::from(x ^ 4)"),
        ("Convert<i32>>::into(x)", "Convert<i32>>::into(x ^ 1)"),
        ("Widen<i8>>::from(x)", "Widen<i8>>::from(x ^ 2)"),
        ("u32::from(y)", "u32::from(!y)"),
        ("char::from(x)", "char::from(x ^ 3)"),
        ("    x.into()", "    u32::from(x) ^ 4"),
        ("x.map(u32::from)", "x.map(|n| u32::from(n ^ 2))"),
        ("x.map_err(i32::from)", "x.map_err(|n| i32::from(n ^ 2))"),
        ("i128::from(x)", "i128::from(x as u64)"),
        ("x ^= 23", "x ^= 24"),
    ];
    for (from, to) in edits {
        assert_eq!(changed.matches(from).count(), 1, "{from}");
        changed = changed.replace(from, to);
    }
    let p = parse_text("rust_from.rs", &changed).unwrap();
    rust_source::check_fixture_with("rust_from", edits.len(), |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), edits.len());
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{} {:?}", f.name, f.status);
        }
    });
}

fn status(src: &str, code: &[u8]) -> Status {
    let p = parse_text("convert.rs", src).unwrap();
    let i = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn converting_a_residual_preserves_the_tag_and_converts_only_the_error() {
    // uxtb r1,r1 ; bx lr
    let zero = &[0xc9, 0xb2, 0x70, 0x47];
    // sxtb r1,r1 ; bx lr
    let sign = &[0x49, 0xb2, 0x70, 0x47];
    let src = "#[no_mangle] fn f(x:Result<(),u8>)->Result<(),i32>{x?; Ok(())}";
    for body in [
        "x?; Ok(())",
        "let inner=|| -> Result<(),i32> { x?; Ok(()) }; inner()",
        "let inner=|| { x?; Ok(()) }; inner()",
        "match x {Ok(())=>Ok(()),Err(e)=>Err(e.into())}",
    ] {
        let src = src.replace("x?; Ok(())", body);
        let signed = src.replace("(),u8", "(),i8");
        for (source, correct, wrong) in [(&src, zero, sign), (&signed, sign, zero)] {
            assert_eq!(status(source, correct), Status::Proved, "{source}");
            assert!(matches!(status(source, wrong), Status::Mismatch(_)), "{source}");
        }
    }
    for body in ["Err(1u8)", "Err(From::from(1u64))", "Err(1u32.into())"] {
        assert!(
            matches!(status(&src.replace("x?; Ok(())", body), zero), Status::Unsupported(_)),
            "{body}"
        );
    }
}

#[test]
fn conversions_resolve_types_and_trait_names() {
    let src = "type Word=u32; #[no_mangle] fn f(x:u8)->Word { CONVERT }";
    let bytes = &[0xc0, 0xb2, 0x70, 0x47];
    for body in [
        "Word::from(x)",
        "Into::<Word>::into(x)",
        "From::<u8>::from(x)",
        "Into::into(x)",
        "<u8 as core::convert::Into<Word>>::into(x)",
        "std::convert::From::from(x)",
        "use core::convert::From as Cast; Cast::from(x)",
        "let y:Word=if x==0 { x.into() } else { From::from(x) }; y",
        "let y:Option<u8>=Some(x); y.map(Word::from).unwrap_or(1)",
    ] {
        assert_eq!(status(&src.replace("CONVERT", body), bytes), Status::Proved, "{body}");
    }
    for (prefix, body) in [
        ("use custom::From;", "From::from(x)"),
        ("trait Into<T>{fn into(self)->T;}", "x.into()"),
        ("trait From<T>{fn from(x:T)->Self;}", "From::from(x)"),
        ("mod core {}", "core::convert::From::from(x)"),
        ("", "<u32 as other::From<u8>>::from(x)"),
        ("", "<u32 as From<u16>>::from(x)"),
        ("", "Into::<u16>::into(x)"),
        ("", "u32::from(x as i8)"),
        ("", "let _a=x.into(); u32::from(x)"),
        ("", "u32::from(x,x)"),
        ("", "u32::from(1)"),
        ("", "let r:&u8=(&x).into(); u32::from(*r)"),
    ] {
        let source = format!("{prefix} {}", src.replace("CONVERT", body));
        let result = status(&source, bytes);
        assert!(matches!(result, Status::Unsupported(_)), "{body} {result:?}");
    }
}
