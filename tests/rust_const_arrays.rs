//! Compare source array constants with independent instructions and data.
#[path = "support/rust_source.rs"]
mod rust_source;

use cverif::image::Image;
use cverif::verify::{Status, verify};

fn result(src: &str, value: u8) -> Status {
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let image = Image::from_raw(&[value, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let r = verify(&p, &image, &Default::default());
    r.funcs.into_iter().find(|f| f.name == "f").unwrap().status
}

#[test]
fn rustc_builds_the_same_table() {
    rust_source::check_fixture_with("rust_const_arrays", 6, |image| {
        let source = include_str!("corpus/rust_const_arrays.rs");
        for (src, changed) in [
            (source.to_string(), false),
            (source.replace("2, 3, 5, 7", "2, 4, 5, 7"), true),
        ] {
            let p = cverif::rust::parse_text("rust_const_arrays.rs", &src).unwrap();
            let r = verify(&p, image, &Default::default());
            assert!(r.data_unverified.is_empty(), "{:?}", r.data_unverified);
            if changed {
                assert!(
                    r.data_issues.iter().any(|s| s.starts_with("PREFIX")),
                    "{:?}",
                    r.data_issues
                );
                for name in ["checksum", "copied", "repeated", "at"] {
                    let f = r.funcs.iter().find(|f| f.name == name).unwrap();
                    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
                }
            } else {
                assert_eq!(r.data_checked, 1);
                assert!(r.data_issues.is_empty());
            }
        }
    });
}

#[test]
fn const_array_uses_have_independent_storage() {
    for (items, expr, n) in [
        ("const A:[i8;2]=[-2,3];", "A[0] as i32 + 9", 7),
        (
            "const A:[bool;3]=[true,false,true];",
            "if A[0] && !A[1] { 7 } else { 3 }",
            7,
        ),
        (
            "const A:[f32;2]=[1.5,-0.0];",
            "(A[0] * 6.0) as i32 + A[1].is_sign_negative() as i32",
            10,
        ),
        ("const A:[u8;0]=[];", "if A.is_empty() { 7 } else { 3 }", 7),
        (r#"const A:&[u8;0]=b"";"#, "if A.is_empty() { 7 } else { 3 }", 7),
        (r#"const A:&[u8]=b"abc";"#, "A[A.len()-1] as i32", 99),
        (
            r#"const A:&[u8;3]=b"abc";"#,
            "{let mut i=0; A[{i+=1;i}] as i32 + i as i32}",
            99,
        ),
        ("", "[7,8].len() as i32", 2),
        ("", "{let mut n=0i32;let a=[{n+=1;n};0];if a.is_empty(){n}else{7}}", 1),
        (
            "const A:[i32;3]=[4;3];",
            "{let mut a=A;let b=a;a[1]=9;b[1]+a[1]+A[1]}",
            17,
        ),
        ("const A:[i32;2]=[2,4];", "{let mut b=A;b[{b[0]=7;0}]}", 7),
        ("const A:[i32;2]=[8,4];", "{let mut b=A;b[{b[0]=7;0}]+=b[0];b[0]}", 15),
        ("const A:[i32;2]=[8,4];", "{let mut b=A;b=[3,5];b[0]+A[0]}", 11),
        ("const A:[u8;3]=*b\"A\\x02Z\";", "A[1] as i32", 2),
        (
            "type Words<const N:usize> = [i32;N]; const A:Words<2> = [2,3];",
            "A[1]",
            3,
        ),
        ("const A:[usize;2]=[5,2];", "{let b:[i32;A[0]]=[4;A[0]];b[A[1]]}", 4),
    ] {
        let src = format!("{items} const V:i32={expr}; #[no_mangle] fn f()->i32 {{ V }}");
        assert_eq!(result(&src, n), Status::Proved, "{src}");
        assert!(matches!(result(&src, n ^ 1), Status::Mismatch(_)), "{src}");
    }
}

#[test]
fn forward_references_respect_scope_and_core_assumptions() {
    let src = r#"
        const A:[usize;2]=[1,7];
        struct Header;
        impl Header {
            const SIZE: usize = Self::WORDS[1];
            const WORDS: [usize;2] = [2, core::mem::size_of::<u32>()];
        }
        #[no_mangle] fn f()->usize {
            const COUNT:usize = A[1];
            const A:[usize;2] = [4, Header::SIZE];
            let mut b=A;
            b[1]=5;
            COUNT + crate::A[1] + b[1] + <Header>::WORDS[0]
        }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let image = Image::from_raw(&[18, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let r = verify(&p, &image, &Default::default());
    assert_eq!(r.funcs[0].status, Status::Proved);
    assert!(r.funcs[0].assumes.iter().any(|s| s.contains("standard core library")));
    assert!(matches!(
        result(&src.replace("size_of::<u32>", "size_of::<u16>"), 18),
        Status::Mismatch(_)
    ));
}

#[test]
fn invalid_array_initializers_and_accesses_fail_closed() {
    for items in [
        "const A:[u8;2]=[7];const V:u8=A[0];",
        "const A:[u8;2]=[7;3];const V:u8=A[0];",
        "const A:[u8;2]=[7,1/0];const V:u8=A[0];",
        "const A:[u8;0]=[1/0;0];const V:u8=A.len() as u8;",
        "const A:[u8;2]=[7,missing()];const V:u8=A[0];",
        "const A:[u8;2]=B;const B:[u8;2]=A;const V:u8=A[0];",
        "const A:[u8;2]=[7;2];const V:u8=A[2];",
        r#"const A:&[u8;1]=b"7";const V:u8=A[1];"#,
        r#"const A:&[u8]=b"7";const V:u8=A[{let i = 1usize;i}];"#,
        r#"const A:&[u8]=b"7";const V:u8=A[1/0];"#,
        r#"const A:&str="7";const V:u8=A[0];"#,
        r#"const A:&[u8;1]=b"7";const V:u8={A[0]=7;A[0]};"#,
        "const A:[u8;2]=[7;2];const V:u8={let i=2usize; A[i]};",
        "const V:u8={let mut a=[7u8;2];a[2]=8;a[0]};",
        "const V:u8={let mut a=[7u8;2];a[2]+=8;a[0]};",
        "const V:u8={let mut a=[255u8;2];a[1]+=1;a[1]};",
        "const A:[u8;16385]=[7;16385];const V:u8=A[0];",
        "const A:[u8;2]=[7;2];const V:u8={const A:[u8;2]=A;A[0]};",
        "const A:[u8;2]=[7;2];trait T {fn len(self)->usize;} const V:u8=A.len() as u8;",
        "use unknown::T;const A:[u8;2]=[7;2];const V:u8=A.len() as u8;",
        "const V:u8=[1u8,1/0].len() as u8;",
    ] {
        let src = format!("{items} #[no_mangle] fn f()->u32 {{ V as u32 }}");
        let status = result(&src, 7);
        assert!(matches!(status, Status::Unsupported(_)), "{items}: {status:?}");
    }
}

#[test]
fn table_lookups_do_not_recompute_constant_elements() {
    let src = r#"
        const TABLE:[u8;1024]=[3;1024];
        const VALUE:u32={
            let mut sum=0u32;
            let mut i=0usize;
            while i<TABLE.len() {
                sum += TABLE[i] as u32;
                i+=1;
            }
            sum/1024
        };
        #[no_mangle] fn f()->u32 { VALUE }
    "#;
    assert_eq!(result(src, 3), Status::Proved);
    assert!(matches!(
        result(&src.replace("3;1024", "4;1024"), 3),
        Status::Mismatch(_)
    ));
}

#[test]
fn runtime_lookups_require_bounds_and_cannot_assume_a_promotion_address() {
    let src = "const A:[u8;2]=[7;2]; #[no_mangle] fn f(i:usize)->u32 { A[i & 1] as u32 }";
    assert_eq!(result(src, 7), Status::Proved);
    assert!(matches!(result(&src.replace("i & 1", "i"), 7), Status::Unsupported(_)));
    let pointer = src.replace("A[i & 1] as u32", "(A.as_ptr()==A.as_ptr()) as u32");
    assert!(matches!(result(&pointer, 1), Status::Unsupported(_)));
}

#[test]
fn runtime_index_evaluates_once_and_borrowing_keeps_the_place() {
    let src = r#"
        const A:[u8;3]=[2,7,9];
        #[no_mangle] fn f()->u32 {
            let mut i=0usize;
            let v=A[{i+=1;i}];
            let borrowed=&A[2];
            v as u32 + i as u32 + *borrowed as u32
        }
    "#;
    assert_eq!(result(src, 17), Status::Proved);
    assert!(matches!(result(&src.replace("i+=1", "i+=2"), 17), Status::Mismatch(_)));
}

#[test]
fn unsupported_array_static_does_not_supply_zeroed_storage() {
    let src = r#"
        const A:[u16;2]=[1,missing()];
        #[no_mangle] static WORDS:[u16;2]=A;
        #[no_mangle] fn f()->u32 { WORDS[0] as u32 }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let image = Image::from_raw(
        &[1, 0x20, 0x70, 0x47, 1, 0, 0, 0],
        0x1000,
        "00001000 T f
00001004 D WORDS
",
    )
    .unwrap();
    let r = verify(&p, &image, &Default::default());
    assert_eq!(r.data_checked, 0);
    assert!(r.data_unverified.iter().any(|s| s.contains("WORDS")));
    assert!(matches!(r.funcs[0].status, Status::Unsupported(_)));
}

#[test]
fn generic_table_builders_infer_element_types_and_lengths() {
    rust_source::check_fixture_with("rust_const_generic_arrays", 3, |image| {
        let src = include_str!("corpus/rust_const_generic_arrays.rs");
        for (input, expected) in [
            (src.to_owned(), false),
            (src.replace("fill(5)", "fill(6)").replace("'A'", "'Z'"), true),
        ] {
            let p = cverif::rust::parse_text("tables.rs", &input).unwrap();
            let r = verify(&p, image, &Default::default());
            assert!(r.data_unverified.is_empty(), "{:?}", r.data_unverified);
            assert_eq!(r.data_checked, 1);
            assert_eq!(r.data_issues.iter().any(|s| s.starts_with("MATRIX")), expected);
            for name in ["indexes", "ordered", "mixed"] {
                let f = r.funcs.iter().find(|f| f.name == name).unwrap();
                if expected {
                    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
                } else {
                    assert_eq!(f.status, Status::Proved);
                }
            }
        }
    });
}

#[test]
fn a_mismatched_table_or_bad_index_cannot_supply_an_element() {
    for (init, index) in [
        ("fill::<u16,4>(1)", "1"),
        ("fill::<u8,3>(1)", "1"),
        ("fill(1u16)", "1"),
        ("fill(1)", "4"),
        ("fill(255 + 1)", "1"),
    ] {
        let source = format!(
            r#"
          const fn fill<T:Copy, const N:usize>(v:T)->[T;N] {{ [v;N] }}
          const TABLE:[u8;4]={init};
          const V:u8=TABLE[{index}];
          #[no_mangle] fn f()->u32 {{ V as u32 }}
        "#
        );
        assert!(matches!(result(&source, 1), Status::Unsupported(_)), "{source}");
    }
}

#[test]
fn length_queries_require_complete_traits_without_a_competing_method() {
    let body = r#"
        const A:[u8;4]=[1,2,3,4];
        const V:usize=if A.is_empty() { 0 } else { A.len() };
        #[no_mangle] fn f()->usize { V }
    "#;
    for items in [
        "trait Unrelated { fn other(self); }",
        "trait A: Copy {} trait B: A { fn read(&self)->u8; }",
        "trait A<T> { fn read(&self)->T; }",
    ] {
        let src = format!("{items} {body}");
        assert_eq!(result(&src, 4), Status::Proved, "{items}");
        assert!(matches!(result(&src, 5), Status::Mismatch(_)));
    }
    for items in [
        "trait A { fn r#len(self)->usize; }",
        "trait A { fn is_empty(self)->bool; }",
        "trait A: Unknown { fn other(self); }",
        "trait A { #[cfg(unknown)] fn other(self); }",
        "fn unrelated(){ trait A { fn len(self)->usize; } }",
        "use unknown::T as _;",
    ] {
        let src = format!("{items} {body}");
        assert!(matches!(result(&src, 4), Status::Unsupported(_)), "{items}");
    }
    // A macro in a trait is not read, and neither is the crate.
    let src = format!("trait A {{ missing!(); }} {body}");
    let refused = cverif::rust::parse_text("app.rs", &src).err().unwrap();
    assert!(refused.contains("'missing!' on line 1 may add items"), "{refused}");
}

#[test]
fn cli_checks_data_only_crates_and_rejects_empty_comparisons() {
    use std::{fs, path::Path, process::Command};
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-array-data-only");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("table.bin"), [3, 0, 5, 0, 8, 0]).unwrap();
    fs::write(dir.join("symbols.txt"), "00001000 00000006 D TABLE\n").unwrap();
    let check = |src: &str| {
        fs::write(dir.join("table.rs"), src).unwrap();
        Command::new(env!("CARGO_BIN_EXE_cverif"))
            .current_dir(&dir)
            .args([
                "table.bin",
                "--base",
                "1000",
                "--symbols",
                "symbols.txt",
                "--json",
                "report.json",
                "table.rs",
            ])
            .output()
            .unwrap()
    };
    let src = "const A:[u16;3]=[3,5,8]; #[no_mangle] pub static TABLE:[u16;3]=A;";
    let matched = check(src);
    assert!(matched.status.success(), "{matched:?}");
    let report = fs::read_to_string(dir.join("report.json")).unwrap();
    assert!(report.contains("\"compared\": 1"), "{report}");
    let mismatch = check(&src.replace("3,5,8", "3,5,9"));
    assert_eq!(mismatch.status.code(), Some(1), "{mismatch:?}");
    assert!(String::from_utf8_lossy(&mismatch.stdout).contains("TABLE: initial value differs at offset 4"));
    for other in [
        src.replace("TABLE", "MISSING"),
        src.replace("3,5,8", "3,5,unknown()"),
        "const A:u32=7;".to_owned(),
        "mod unused {}".to_owned(),
    ] {
        let out = check(&other);
        assert_eq!(out.status.code(), Some(2), "{other}: {out:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("no Rust function definitions"));
    }
}

#[test]
fn rustc_reads_borrowed_literal_constants() {
    rust_source::check_fixture_with("rust_const_strings", 4, |image| {
        let changed = include_str!("corpus/rust_const_strings.rs")
            .replace("9abcdef", "9abcdeF")
            .replace(r"\xFF", r"\x00")
            .replace("μs", "βs");
        let p = cverif::rust::parse_text("rust_const_strings.rs", &changed).unwrap();
        let report = verify(&p, image, &Default::default());
        for name in ["digit", "escaped", "label", "folded"] {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn borrowed_literals_keep_their_type_and_bounds() {
    for declaration in [
        r#"const A:&[u8;2]=b"a";"#,
        r#"const A:&[i8;1]=b"a";"#,
        r#"const A:&[u8;1]="a";"#,
        r#"const A:&[u8]="a";"#,
        r#"const A:&str=b"a";"#,
        r#"const A:&[u8;1]=b"\xzz";"#,
        r#"const A:&[u8;1]=b"a".unknown();"#,
    ] {
        let src = format!("{declaration} #[no_mangle] fn f()->usize {{ A.len() }}");
        assert!(matches!(result(&src, 1), Status::Unsupported(_)), "{src}");
    }
    let src = r#"mod data { pub const A:&[u8;2]=br"aa"; }
                 use data::A;
                 #[no_mangle] fn f(i:usize)->u32 { A[i & 1] as u32 }"#;
    assert_eq!(result(src, b'a'), Status::Proved);
    assert!(matches!(
        result(&src.replace("i & 1", "i"), b'a'),
        Status::Unsupported(_)
    ));
    let ptrs = src.replace("A[i & 1] as u32", "(A.as_ptr() == A.as_ptr()) as u32");
    for bit in [0, 1] {
        assert!(matches!(result(&ptrs, bit), Status::Unsupported(_)));
    }
}

#[test]
fn borrowed_constants_preserve_bytes_through_aliases_and_static_relocations() {
    rust_source::check_fixture_with("rust_const_views", 2, |image| {
        let src = include_str!("corpus/rust_const_views.rs");
        for (source, changed) in [
            (src.to_string(), false),
            (src.replace("λOK", "μOK").replace(r"\x55", r"\x54"), true),
        ] {
            let p = cverif::rust::parse_text("rust_const_views.rs", &source).unwrap();
            let r = verify(&p, image, &Default::default());
            assert!(r.data_unverified.is_empty(), "{:?}", r.data_unverified);
            assert_eq!(r.data_checked, if changed { 0 } else { 3 });
            for name in ["MESSAGE", "NAME", "SIGNATURE"] {
                assert_eq!(
                    r.data_issues.iter().any(|s| s.starts_with(name)),
                    changed,
                    "{:?}",
                    r.data_issues
                );
            }
            for f in r.funcs {
                if changed {
                    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
                } else {
                    assert_eq!(f.status, Status::Proved, "{f:?}");
                }
            }
        }
    });
}

#[test]
fn borrowed_constants_reject_unresolved_or_incompatible_aliases() {
    for item in [
        r#"const S:&str="x";const A:&[u8]=S;"#,
        r#"const S:&[u8]=b"x";const A:&str=S;"#,
        r#"const S:&[u8;1]=b"x";const A:&[u8;2]=S;"#,
        r#"const A:&[u8]=B;const B:&[u8]=A;"#,
        r#"const A:&[u8]="x".as_bytes_mut();"#,
        r#"const A:&[u8]="x".as_bytes(0);"#,
        r#"trait T {fn as_bytes(self)->&'static [u8];} const A:&[u8]="x".as_bytes();"#,
        r#"use unknown::T; const A:&[u8]="x".as_bytes();"#,
    ] {
        let src = format!("{item} #[no_mangle] fn f()->usize {{ A.len() }}");
        let status = result(&src, 1);
        assert!(matches!(status, Status::Unsupported(_)), "{item}: {status:?}");
    }
    let literal = r#"const A:&[u8]="λ".as_bytes(); #[no_mangle] fn f()->u8 { A[1] }"#;
    assert_eq!(result(literal, 0xbb), Status::Proved);
    assert!(matches!(result(literal, 0xbc), Status::Mismatch(_)));
}

#[test]
fn bytes_mapped_at_zero_cannot_supply_a_rust_literal_reference() {
    let src = r#"const LABEL:&str="ABCD";
                 const TABLE:&[u8]=LABEL.as_bytes();
                 #[no_mangle] static MESSAGE:&[u8]=TABLE;
                 #[no_mangle] fn f()->u32 { MESSAGE.as_ptr().is_null() as u32 }"#;
    let p = cverif::rust::parse_text("address.rs", src).unwrap();
    let symbols = "00000004 00000008 D MESSAGE\n0000000c 00000004 T f\n";
    for pointer in [0u8, 16] {
        for result in [0, 1] {
            let mut bytes = b"ABCD".to_vec();
            bytes.extend([pointer, 0, 0, 0, 4, 0, 0, 0, result, 0x20, 0x70, 0x47]);
            if pointer != 0 {
                bytes.extend(b"ABCD");
            }
            let image = Image::from_raw(&bytes, 0, symbols).unwrap();
            let report = verify(&p, &image, &Default::default());
            let f = &report.funcs[0];
            if pointer == 0 {
                assert!(report.data_issues.iter().any(|s| s.starts_with("MESSAGE")));
                assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
            } else {
                assert!(report.data_issues.is_empty(), "{report:?}");
                assert_eq!(report.data_checked, 1);
                if result == 0 {
                    assert_eq!(f.status, Status::Proved);
                } else {
                    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
                }
            }
        }
    }

    // With no static relocation the search by content must also skip zero.
    let src = r#"#[no_mangle] fn f()->u32 { b"ABCD".as_ptr().is_null() as u32 }"#;
    let p = cverif::rust::parse_text("address.rs", src).unwrap();
    let image = Image::from_raw(b"ABCD\x01\x20\x70\x47", 0, "00000004 00000004 T f\n").unwrap();
    let report = verify(&p, &image, &Default::default());
    assert!(matches!(report.funcs[0].status, Status::Mismatch(_)), "{report:?}");
}
