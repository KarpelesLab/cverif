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

#[test]
fn rustc_custom_conversions_and_named_errors() {
    let changed = include_str!("corpus/rust_custom_from.rs")
        .replace("^ 32", "^ 33")
        .replace("^ 99", "^ 98")
        .replace("^ 73", "^ 74")
        .replace("x? ^ 3", "x? ^ 2")
        .replace("^ 14", "^ 15");
    let p = parse_text("rust_custom_from.rs", &changed).unwrap();
    rust_source::check_fixture_with("rust_custom_from", 7, |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), 7, "{:?}", r.absent);
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{} {:?}", f.name, f.status);
        }
    });
}

#[test]
fn conversion_selection_is_nominal_and_preserves_effects() {
    let src = "struct Old; struct New; impl From<Old> for New {fn from(_:Old)->Self { New }}
        #[no_mangle] fn f(x:Result<u32,Old>)->Result<u32,New>{ Ok(x?) }";
    let ret = &[0x70, 0x47];
    assert_eq!(status(src, ret), Status::Proved);
    for invalid in [
        src.replace("impl From<Old>", "struct Other; impl From<Other>"),
        src.replace("{ New }", "{ panic!() }"),
        src.replace(
            "{ New }",
            "{ unsafe { core::ptr::write_volatile(0 as *mut u32, 1) }; New }",
        ),
        src.replace("impl From<Old>", "trait From<T> { fn from(_:T)->Self; } impl From<Old>"),
        src.replace("Ok(x?)", "match x {Ok(v)=>Ok(v), Err(e)=>Err(e)}"),
    ] {
        let result = status(&invalid, ret);
        assert!(matches!(result, Status::Unsupported(_)), "{invalid} {result:?}");
    }
    let src = "struct New; impl From<u32> for New {fn from(_:u32)->Self {Self}}
        #[no_mangle] fn f(mut x:u32)->u32{let _y:New={x^=7; x}.into(); x^7}";
    assert_eq!(status(src, ret), Status::Proved);
    assert!(matches!(status(&src.replace("x^=7", "x^=6"), ret), Status::Mismatch(_)));
}

#[test]
fn conflicting_conversions_are_not_selected_by_representation() {
    let src = "#[repr(transparent)] struct V(u32);
        impl From<u32> for V {fn from(x:u32)->Self{Self(x)}}
        impl From<usize> for V {fn from(x:usize)->Self{Self(x as u32 ^ 1)}}
        #[no_mangle] fn f(x:u32)->V{x.into()}";
    let ret = &[0x70, 0x47];
    assert!(matches!(status(src, ret), Status::Unsupported(_)));
    let inherent = "#[repr(transparent)] struct V(u32);
        impl From<u32> for V {fn from(x:u32)->Self{Self(x ^ 1)}}
        impl V {fn from(x:u32)->Self {Self(x)}}
        #[no_mangle] fn f(x:u32)->V{V::from(x)}";
    assert_eq!(status(inherent, ret), Status::Proved);
    for body in ["<V as From<u32>>::from(x)", "From::from(x)", "x.into()"] {
        let output = status(&inherent.replace("V::from(x)", body), ret);
        assert!(matches!(output, Status::Mismatch(_)), "{body} {output:?}");
    }
}

#[test]
fn rustc_non_null_reference_conversions() {
    let changed = include_str!("corpus/rust_non_null.rs")
        .replacen(
            "NonNull::from(x).as_ptr()",
            "NonNull::from(x).as_ptr().wrapping_add(1)",
            1,
        )
        .replace("v ^ 42", "v ^ 43")
        .replace("addr().get()", "addr().get() ^ 8")
        .replace("wrapping_add(2)", "wrapping_add(3)")
        .replace("into(x).as_ptr()", "into(x).as_ptr().wrapping_sub(1)")
        .replace("into(&x[3])", "into(&x[0])")
        .replace("(*x).wrapping_add(1)", "(*x).wrapping_add(2)")
        .replace("rotate_right(7)", "rotate_right(8)");
    let p = parse_text("rust_non_null.rs", &changed).unwrap();
    rust_source::check_fixture_with("rust_non_null", 8, |image| {
        let report = verify(&p, image, &Default::default());
        assert_eq!(report.funcs.len(), 8);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn non_null_requires_core_and_matching_pointee() {
    let src = "use std::ptr::NonNull as P; #[no_mangle] fn f(x:&u32)->*mut u32 { BODY }";
    let ret = &[0x70, 0x47];
    for valid in [
        "P::from(x).as_ptr()",
        "P::<u32>::from(x).as_ptr()",
        "Into::<P<u32>>::into(x).as_ptr()",
        "Into::<P<u32>,>::into(x).as_ptr()",
        "let saved=P::from(x); saved.as_ptr()",
        "let saved:P<u32> = x.into(); saved.as_ptr()",
        "unsafe { P::from(x).as_ref() as *const u32 as *mut u32 }",
    ] {
        assert_eq!(status(&src.replace("BODY", valid), ret), Status::Proved, "{valid}");
    }
    for invalid in [
        "P::from(x as *const u32).as_ptr()",
        "P::new(x).unwrap().as_ptr()",
        "P::<u16>::new(x as *const u32 as *mut u32).unwrap().cast::<u32>().as_ptr()",
        "let saved:P<u32> = 0; saved.as_ptr()",
        "let saved:P<[u32]> = x.into(); saved.as_ptr()",
        "let saved:P<u16> = x.into(); saved.cast::<u32>().as_ptr()",
        "P::<u16>::from(x).cast::<u32>().as_ptr()",
        "Into::<P<i32>>::into(x).cast::<u32>().as_ptr()",
        "P::new(x as *const u32 as *mut u32).unwrap().as_ptr()",
        "P::from(x).as_ptr(x)",
        "P::from(&12u32).as_ptr()",
        "Into::<*mut u32>::into(x)",
    ] {
        let result = status(&src.replace("BODY", invalid), ret);
        assert!(matches!(result, Status::Unsupported(_)), "{invalid}: {result:?}");
    }
    for prefix in [
        "mod std {}",
        "trait Other { fn from(x:&u32)->Self; }",
        "use other::Trait;",
    ] {
        let source = format!("{prefix} {}", src.replace("BODY", "P::from(x).as_ptr()"));
        let result = status(&source, ret);
        assert!(matches!(result, Status::Unsupported(_)), "{prefix}: {result:?}");
    }
}

/// NonNull admits even a dangling or misaligned address. Only the bare
/// input and unsafe constructor exclude zero. Both optional entry points
/// must reject code that changes a null input into address one.
#[test]
fn non_null_word_validity_and_zero_niche() {
    let check = |signature: &str, code: &[u8]| {
        status(
            &format!("use core::ptr::NonNull as P; #[no_mangle] fn f{signature}"),
            code,
        )
    };
    let change_null = &[0, 0x28, 0, 0xd1, 1, 0x20, 0x70, 0x47]; // cmp r0,#0; bne ret; movs r0,#1; bx lr
    for source in [
        "(p:P<u32>)->P<u32> { p }",
        "(p:*mut u32)->P<u32> { unsafe { P::new_unchecked(p) } }",
        "(p:P<u32>)->Option<P<u32>> { Some(p) }",
    ] {
        assert_eq!(check(source, change_null), Status::Proved, "{source}");
    }
    for source in [
        "(p:Option<P<u32>>)->Option<P<u32>> { p }",
        "(p:*mut u32)->Option<P<u32>> { P::new(p) }",
    ] {
        assert!(matches!(check(source, change_null), Status::Mismatch(_)), "{source}");
    }
    let zero = &[0, 0x20, 0x70, 0x47];
    for source in ["(p:P<u32>)->P<u32> { p }", "(p:P<u32>)->usize { p.addr().get() & 3 }"] {
        assert!(matches!(check(source, zero), Status::Mismatch(_)), "{source}");
    }
    assert_eq!(check("(p:P<u32>)->bool { p.as_ptr().is_null() }", zero), Status::Proved);
}

#[test]
fn rustc_non_null_words() {
    let edits = [
        ("p.addr().get()", "p.addr().get() ^ 4"),
        ("x.into()", "unsafe { NonNull::from(x).add(1) }"),
        ("saved.cast::<u8>()", "unsafe { saved.cast::<u8>().add(3) }"),
        ("NonNull::new(p)", "NonNull::new(p.wrapping_add(1))"),
        ("input.unwrap_or(fallback)", "fallback"),
        ("input.map(|p| p.cast::<u8>())", "None"),
        ("new_unchecked(p)", "new_unchecked(p.wrapping_add(1))"),
        ("p.add(2)", "p.add(1)"),
        ("None => core::ptr::null_mut::<u32>()", "None => 4usize as *mut u32"),
        ("wrapping_add(7)", "wrapping_add(8)"),
        ("p.as_ref().b", "p.as_ref().a"),
        ("with_addr(q.addr())", "with_addr(p.addr())"),
        ("n.max(q.addr())", "n.min(q.addr())"),
        ("unsafe { p.add(1) }", "unsafe { p.add(2) }"),
        ("next(p).add(3)", "next(p).add(4)"),
        ("p.is_none()", "p.is_some()"),
        ("x.min(y)", "x.max(y)"),
        ("x.offset_from(y)", "x.byte_offset_from(y)"),
    ];
    check_non_null_mutations(
        "rust_non_null_words",
        include_str!("corpus/rust_non_null_words.rs"),
        &edits,
    );
}

#[test]
fn rustc_non_null_addresses() {
    let edits = [
        ("dangling_word() -> NonNull<u32>", "dangling_word() -> NonNull<u16>"),
        ("[u16; 8]", "[u32; 8]"),
        ("align(16)", "align(8)"),
        ("NonNull::without_provenance(n)\n}", "NonNull::dangling()\n}"),
        ("NonNull::with_exposed_provenance(n)", "NonNull::dangling()"),
        ("p.addr().get() ^ 1", "p.addr().get() ^ 2"),
        ("if c { p }", "if !c { p }"),
        ("local() -> NonNull<()>", "local() -> NonNull<u64>"),
        ("p.cast()", "NonNull::dangling()"),
        ("q.read()", "q.read() ^ 1"),
        ("Some(NonNull::dangling())", "None"),
    ];
    check_non_null_mutations(
        "rust_non_null_addresses",
        include_str!("corpus/rust_non_null_addresses.rs"),
        &edits,
    );
}

#[test]
fn non_null_address_inference_requires_a_matching_target() {
    let src = "use core::ptr::NonNull as P; #[no_mangle] fn f(n:usize)->P<u32> { BODY }";
    for body in [
        "P::without_provenance(n)",
        "P::with_exposed_provenance(0)",
        "P::<u8>::dangling()",
        "P::dangling(n)",
        "let _ = P::dangling(); P::dangling()",
        "let p: usize = P::dangling(); P::dangling()",
        "let p = P::dangling(); p.cast::<u32>()",
        "let p: P<u32> = P::dangling(); p.cast::<u8>()",
    ] {
        let got = status(&src.replace("BODY", body), &[4, 0x20, 0x70, 0x47]);
        assert!(matches!(got, Status::Unsupported(_)), "{body}: {got:?}");
    }
}

#[test]
fn rustc_non_null_slices() {
    let edits = [
        (
            "NonNull::slice_from_raw_parts(data, n)",
            "NonNull::slice_from_raw_parts(data, n ^ 1)",
        ),
        ("view.len()\n}", "view.len() ^ 3\n}"),
        ("    view.is_empty()\n", "    !view.is_empty()\n"),
        ("view.len() == usize::MAX", "false"),
        ("view.addr().get() & 1", "0"),
        ("view.cast::<u8>()", "NonNull::dangling()"),
        ("view.cast()", "NonNull::dangling()"),
        (
            "NonNull::from(view)",
            "NonNull::slice_from_raw_parts(NonNull::dangling(), view.len())",
        ),
        (
            "view.into()",
            "NonNull::slice_from_raw_parts(NonNull::dangling(), view.len())",
        ),
        (
            "NonNull::slice_from_raw_parts(NonNull::dangling(), n)",
            "NonNull::slice_from_raw_parts(NonNull::dangling(), 0)",
        ),
        (
            "Slice::slice_from_raw_parts(NonNull::dangling(), n)",
            "Slice::slice_from_raw_parts(NonNull::dangling(), n ^ 1)",
        ),
        ("view.with_addr(addr)", "view"),
        ("original.min(addr)", "original.max(addr)"),
        ("view.as_ref()[0]", "view.as_ref()[0] ^ 1"),
        ("view.as_mut()[0] = 8", "view.as_mut()[0] = 9"),
        ("p.len() ^ p.expose_provenance().get()", "p.len()"),
        ("wrapping_mul(2)", "wrapping_mul(3)"),
        ("view.as_ptr() as *mut u16", "core::ptr::null_mut::<u16>()"),
        ("raw.len()", "raw.len() ^ 4"),
        ("view.as_ptr().cast::<u8>()", "core::ptr::null_mut::<u8>()"),
        ("view.byte_add(8)", "view.byte_add(4)"),
    ];
    check_non_null_mutations(
        "rust_non_null_slices",
        include_str!("corpus/rust_non_null_slices.rs"),
        &edits,
    );
}

#[test]
fn non_null_slices_are_distinct_from_references_and_thin_pointers() {
    let src = "use core::ptr::NonNull as P; #[no_mangle] fn f(p:P<u16>, n:usize)->P<[u16]> { BODY }";
    let ret = &[0x70, 0x47];
    for body in [
        "P::slice_from_raw_parts(p,n)",
        "P::<[u16]>::slice_from_raw_parts(p,n)",
        "let s = P::slice_from_raw_parts(p,n); s",
    ] {
        assert_eq!(status(&src.replace("BODY", body), ret), Status::Proved, "{body}");
    }
    for body in [
        "p",
        "P::dangling()",
        "P::slice_from_raw_parts(p,n as u16)",
        "P::slice_from_raw_parts(p.as_ptr(),n)",
        "P::<u16>::slice_from_raw_parts(p,n)",
        "P::<[u8]>::slice_from_raw_parts(p,n)",
        "P::slice_from_raw_parts(p.cast::<u8>(),n)",
        "unsafe { core::slice::from_raw_parts(p.as_ptr(),n) }",
    ] {
        let got = status(&src.replace("BODY", body), ret);
        assert!(matches!(got, Status::Unsupported(_)), "{body}: {got:?}");
    }
    let src = src.replace("BODY", "P::slice_from_raw_parts(p,n)");
    assert!(matches!(
        status(&src.replace("fn f", "extern \"C\" fn f"), ret),
        Status::Unsupported(_)
    ));
    let src = "use core::ptr::NonNull as P; #[no_mangle] fn f(p:P<[u32]>)->P<[u32]> { p }";
    let change_null = &[0, 0x28, 0, 0xd1, 1, 0x20, 0x70, 0x47];
    assert_eq!(status(src, change_null), Status::Proved);
    // Even a length of zero leaves the pointer observable.
    let change_empty = &[0, 0x29, 0, 0xd1, 1, 0x20, 0x70, 0x47];
    assert!(matches!(status(src, change_empty), Status::Mismatch(_)));
    for wrong in [
        [0, 0x20, 0x70, 0x47], // movs r0, #0
        [0, 0x21, 0x70, 0x47], // movs r1, #0
        [1, 0x31, 0x70, 0x47], // adds r1, #1
    ] {
        assert!(matches!(status(src, &wrong), Status::Mismatch(_)));
    }
}

#[test]
fn rustc_non_null_optional_slices() {
    let edits = [
        ("if yes", "if !yes"),
        (
            "    None\n}",
            "    Some(NonNull::slice_from_raw_parts(NonNull::dangling(), 0))\n}",
        ),
        ("    view\n}", "    None\n}"),
        ("view.is_some()", "view.is_none()"),
        ("None => 19", "None => 20"),
        ("view.unwrap_or(fallback)", "fallback"),
        ("data, 1)).len()", "data, 1)).len() ^ 1"),
        ("view.is_some_and(|p| p.len() == usize::MAX)", "false"),
        // Change only the length of Some, keeping the pointer unchanged.
        ("p.cast::<u8>(), p.len()", "p.cast::<u8>(), p.len() ^ 1"),
        ("Some(view?.cast::<u32>())", "None"),
        // Keep the tag and length and change only the data address.
        ("view.map(|p| p.with_addr(ptr.addr()))", "view"),
        ("if keep", "if !keep"),
        ("p.addr().get() ^ p.len()", "p.addr().get()"),
        ("view.map_or(a as usize", "view.map_or(42usize"),
        ("if n == 0", "if n == 1"),
        ("map_or(123", "map_or(124"),
    ];
    check_non_null_mutations(
        "rust_non_null_optional",
        include_str!("corpus/rust_non_null_optional.rs"),
        &edits,
    );
}

#[test]
fn only_an_absent_non_null_slice_has_an_unobservable_length() {
    let source =
        "use core::ptr::NonNull as P; type View = Option<P<[u32]>>; #[no_mangle] fn f(view:View)->View { view }";
    // cmp r0,#0 / bne ret / movs r1,#17 / bx lr
    let absent = [0, 0x28, 0, 0xd1, 17, 0x21, 0x70, 0x47];
    assert_eq!(status(source, &absent), Status::Proved);
    let some = [0, 0x28, 0, 0xd0, 17, 0x21, 0x70, 0x47];
    let change_null = [0, 0x28, 0, 0xd1, 4, 0x20, 0x70, 0x47];
    let change_empty = [0, 0x29, 0, 0xd1, 0, 0x20, 0x70, 0x47];
    for wrong in [some, change_null, change_empty] {
        assert!(matches!(status(source, &wrong), Status::Mismatch(_)));
    }
    let none = source.replace("{ view }", "{ None }");
    assert_eq!(status(&none, &[0, 0x20, 0x70, 0x47]), Status::Proved);
    // A missing input must ignore r1 as well. Returning r1 for a missing
    // value can disagree with the fallback even though Some is correct.
    let read = source.replace("->View { view }", "->usize { view.map_or(0, |s| s.len()) }");
    assert!(matches!(status(&read, &[0x08, 0x46, 0x70, 0x47]), Status::Mismatch(_)));
    for rejected in [
        source.replace("fn f", "extern \"C\" fn f"),
        source.replace("->View { view }", "->P<[u32]> { view.unwrap_or_default() }"),
        source.replace("->View { view }", "->Option<P<[u8]>> { view }"),
    ] {
        assert!(
            matches!(status(&rejected, &[0x70, 0x47]), Status::Unsupported(_)),
            "{rejected}"
        );
    }
}

fn check_non_null_mutations(name: &str, source: &str, edits: &[(&str, &str)]) {
    let mut changed = source.replace("\r\n", "\n");
    for &(from, to) in edits {
        assert_eq!(changed.matches(from).count(), 1, "{from}");
        changed = changed.replace(from, to);
    }
    let p = parse_text(&format!("{name}.rs"), &changed).unwrap();
    rust_source::check_fixture_with(name, edits.len(), |image| {
        let r = verify(&p, image, &Default::default());
        assert_eq!(r.funcs.len(), edits.len());
        for f in r.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{} {:?}", f.name, f.status);
        }
    });
}

#[test]
fn raw_pointer_cast_uses_the_expected_pointee() {
    let source = "#[no_mangle] fn f(p: *const u8) -> *const u32 { BODY }";
    for body in [
        "p.cast()",
        "let q = p.cast(); q",
        "let q: *const u32 = p.cast(); q",
        "if p.is_null() { p.cast() } else { p.cast::<u32>() }",
    ] {
        let src = source.replace("BODY", body);
        assert_eq!(status(&src, &[0x70, 0x47]), Status::Proved, "{body}");
        // adds r0, #4; bx lr
        assert!(
            matches!(status(&src, &[4, 0x30, 0x70, 0x47]), Status::Mismatch(_)),
            "{body}"
        );
    }
    for body in [
        "p.cast(1)",
        "let q = p.cast(); let _x: *const u16 = q; q",
        "let _x: &u32 = p.cast(); p.cast()",
        "let _x: usize = p.cast(); p.cast()",
        "let _x: core::ptr::NonNull<u8> = p.cast(); p.cast()",
        "let _x: *const bool = p.cast(); p.cast()",
        "let _x = p.cast(); p.cast()",
    ] {
        let result = status(&source.replace("BODY", body), &[0x70, 0x47]);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn rustc_non_null_raw_pointer_inference() {
    check_non_null_mutations(
        "rust_non_null_raw",
        include_str!("corpus/rust_non_null_raw.rs"),
        &[
            ("len == 0 &&", "len == 1 &&"),
            ("len != 0", "len == 0"),
            ("aligned() -> *mut u32", "aligned() -> *mut u16"),
            ("without_provenance(address)", "dangling()"),
            ("Option<*mut u64>", "Option<*mut u8>"),
        ],
    );
}

#[test]
fn non_null_as_ptr_requires_a_concrete_raw_pointer_target() {
    let source = "use core::ptr::NonNull as P; #[no_mangle] fn f(p:*const u32) -> *const u32 { BODY }";
    // cmp r0, #0 / bne ret / movs r0, #4 / bx lr
    let aligned = [0, 0x28, 0, 0xd1, 4, 0x20, 0x70, 0x47];
    for body in [
        "if p.is_null() { P::dangling().as_ptr() } else { p }",
        "let q = P::dangling().as_ptr(); if p.is_null() { q } else { p }",
        "let q = P::dangling(); if p.is_null() { q.as_ptr() } else { p }",
    ] {
        let src = source.replace("BODY", body);
        assert_eq!(status(&src, &aligned), Status::Proved, "{body}");
        assert!(matches!(status(&src, &[0x70, 0x47]), Status::Mismatch(_)), "{body}");
    }
    let source = "use core::ptr::NonNull as P; #[no_mangle] fn f(p:*mut u8) -> *mut u8 { BODY }";
    for body in [
        "P::dangling().as_ptr(p)",
        "P::dangling().as_ptr().as_ptr()",
        "let _ = P::dangling().as_ptr(); p",
        "let _x: usize = P::dangling().as_ptr(); p",
        "let _x: &u8 = P::dangling().as_ptr(); p",
        "let _x: P<u8> = P::dangling().as_ptr(); p",
        "let _x = P::dangling().as_ptr() as usize; p",
        "if p.is_null() { P::<u32>::dangling().as_ptr() } else { p }",
        "if p.is_null() { P::dangling() } else { p }",
        "let x = P::dangling().as_ptr(); let _a: *mut u32 = x; x",
        "P::slice_from_raw_parts(P::dangling(), 3).as_ptr()",
    ] {
        let result = status(&source.replace("BODY", body), &[0x70, 0x47]);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}
