//! Both raw Thumb fixtures (no compiler needed) and actual rustc objects.
//! In particular, test differences only visible on overflow or a large shift.
use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::{path::Path, process::Command};

fn raw(src: &str, code: &[u8]) -> Report {
    let p = cverif::rust::parse_text("input.rs", src).unwrap();
    let i = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    let r = verify(&p, &i, &Options::default());
    assert_eq!(r.funcs.len(), 1, "{:?}", r.absent);
    r
}

#[test]
fn signed_overflow_is_a_real_input() {
    let src = "#[no_mangle] pub extern \"C\" fn f(x: i32) -> bool {\n x.wrapping_add(1) > x\n}";
    // movs r0, #1 ; bx lr. Wrong only at i32::MAX.
    let r = raw(src, &[1, 0x20, 0x70, 0x47]);
    assert!(
        matches!(&r.funcs[0].status, Status::Mismatch(why) if why.contains("7fffffff")),
        "{:?}",
        r.funcs
    );
    let r = raw(&src.replace("x.wrapping_add(1)", "(x + 1)"), &[1, 0x20, 0x70, 0x47]);
    assert!(
        matches!(&r.funcs[0].status, Status::Mismatch(why) if why.contains("7fffffff")),
        "{:?}",
        r.funcs
    );
}

#[test]
fn shifts_are_masked_in_the_source() {
    // lsls r0, r1 ; bx lr. ARM gives zero for counts 32..255.
    let r = raw(
        "#[unsafe(no_mangle)] pub fn f(x:u32, y:u32)->u32 {x << y}",
        &[0x88, 0x40, 0x70, 0x47],
    );
    assert!(matches!(r.funcs[0].status, Status::Mismatch(_)), "{:?}", r.funcs);
}

#[test]
fn line_numbers_and_build_assumptions() {
    let code = &[1, 0x30, 0x70, 0x47]; // adds r0, #1 ; bx lr
    let src =
        "#![no_std]\n#[unsafe(export_name = \"f\")]\npub extern \"C\" fn g(x: i32) -> i32 {\n x.wrapping_add(1)\n}";
    let r = raw(src, code);
    assert_eq!(r.funcs[0].status, Status::Proved);
    assert!(r.funcs[0].assumes.is_empty());
    assert!(
        r.src_points
            .iter()
            .any(|p| p.proved && p.file == "input.rs" && p.line == 4)
    );
    let r = raw(&src.replace("x.wrapping_add(1)", "x + 1"), code);
    assert_eq!(r.funcs[0].status, Status::Proved);
    assert!(r.funcs[0].assumes.iter().any(|a| a.contains("overflow-checks=off")));
    let r = raw("#[no_mangle] pub fn f(x:u32)->u32{x.wrapping_add(1)}", code);
    assert_eq!(r.funcs[0].status, Status::Proved);
    assert!(r.funcs[0].assumes.iter().any(|a| a.contains("AAPCS")));
}

#[test]
fn an_unsupported_inlined_callee_reports_its_reason() {
    let src = "fn helper() -> u32 { absent() }\n#[no_mangle] pub fn f() -> u32 { helper() }";
    let reason = |src: &str| {
        let status = raw(src, &[0x70, 0x47]).funcs.remove(0).status;
        let Status::Unsupported(why) = status else {
            panic!("{status:?}")
        };
        why
    };
    let why = reason(src);
    assert!(why.contains("unsupported Rust callee 'helper'"), "{why}");
    assert!(why.contains("absent") && why.contains("input.rs:1"), "{why}");
    let mut many = "fn g0() -> u32 { absent() }\n".to_owned();
    for i in 1..64 {
        many.push_str(&format!("fn g{i}() -> u32 {{ g{}() }}\n", i - 1));
    }
    many.push_str("#[no_mangle] pub fn f() -> u32 { g63() }");
    let why = reason(&many);
    assert!(why.len() < 640 && why.contains("..."), "{why}");
}

#[test]
fn unsupported_constructs_are_local_and_never_proved() {
    let code = &[0x70, 0x47];
    for body in [
        "x / y",
        "x % y",
        "x / 0",
        "match x { i if i < y => i }",
        "match x { _1 => 1, _ => x }",
        "match x { 1 => x }",
        "x.checked_add(y).unwrap()",
    ] {
        let src = format!("#[no_mangle] pub extern \"C\" fn f(x:u32,y:u32)->u32 {{ {body} }}");
        let r = raw(&src, code);
        assert!(
            matches!(r.funcs[0].status, Status::Unsupported(_)),
            "{body}: {:?}",
            r.funcs
        );
    }
    for src in [
        "#[cfg(test)] #[no_mangle] pub extern \"C\" fn f(x:u32)->u32{x}",
        "#[no_mangle] pub extern \"C\" fn f(x:u128)->u128{x}",
        "#[no_mangle] pub extern \"C\" fn f(x:&[u32])->u32{x[0]}",
    ] {
        assert!(
            matches!(raw(src, code).funcs[0].status, Status::Unsupported(_)),
            "{src}"
        );
    }
    // A macro that is not read could add an item to the crate, an impl
    // for one of its types: the crate is not read without it.
    let unread = "#[no_mangle] pub extern \"C\" fn f(x:u32,y:u32)->u32 { some_macro!(x) }";
    let refused = cverif::rust::parse_text("input.rs", unread).err().unwrap();
    assert!(refused.contains("'some_macro!' on line 1 may add items"), "{refused}");
    let src = r##"
        #![no_std]
        const EXAMPLE: &str = r#" } #[no_mangle] fn fake() { "#;
        /* } /* { */ } */
        macro_rules! unknown { (never) => { 0 } }
        #[no_mangle] pub extern "C" fn bad(x:u32) -> u32 { unknown!("}") }
        #[unsafe(no_mangle)] pub extern "C" fn f(x:u32) -> u32 { x }
    "##;
    let p = cverif::c::parse_text("demo.rs", src, &Default::default()).unwrap();
    assert_eq!(p.funcs.len(), 2);
    assert!(p.funcs[0].unsupported.is_some());
    assert_eq!(raw(src, code).funcs[0].status, Status::Proved);
    assert!(cverif::rust::parse_text("bad.rs", "#[no_mangle] fn f() {").is_err());
}

#[test]
fn mixed_units_resolve_the_same_symbol_in_either_order() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-mixed");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.c"), "extern int f(int); int caller(int x) {return f(x);}").unwrap();
    std::fs::write(
        dir.join("b.rs"),
        "#[unsafe(no_mangle)] pub extern \"C\" fn f(x:i32)->i32 {x.wrapping_add(1)}",
    )
    .unwrap();
    let mut files = cverif::c::collect_sources(&dir).unwrap();
    assert_eq!(files.len(), 2);
    let i = Image::from_raw(
        &[1, 0x30, 0x70, 0x47, 1, 0x30, 0x70, 0x47],
        0x1000,
        "00001000 T f\n00001004 T caller\n",
    )
    .unwrap();
    for _ in 0..2 {
        let p = cverif::c::parse_files(&files, &Default::default()).unwrap();
        assert_eq!(p.funcs.len(), 2);
        let r = verify(&p, &i, &Options::default());
        assert_eq!(r.funcs.len(), 2);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{}", f.name);
        }
        files.reverse();
    }
}

// Two Rust constructors folded into one Thumb function. The C caller's
// next call has to stay a call even while the constructor is followed (#297).
#[test]
fn folded_rust_struct_return_before_an_opaque_call() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-folded");
    std::fs::create_dir_all(&dir).unwrap();
    let c = dir.join("caller.c");
    let rust = dir.join("views.rs");
    std::fs::write(
        &c,
        "typedef struct { const unsigned char *buf; unsigned len; } Bytes;
         extern Bytes view(const unsigned char *buf, unsigned len);
         extern unsigned consume(Bytes b);
         unsigned caller(const unsigned char *p, unsigned n) { return consume(view(p, n)); }",
    )
    .unwrap();
    let src = r#"
        #[repr(C)] pub struct Bytes { buf: *const u8, len: usize }
        #[repr(C)] pub struct BytesMut { buf: *mut u8, len: usize }
        #[no_mangle] pub extern "C" fn view(buf: *const u8, len: usize) -> Bytes { Bytes { buf, len } }
        #[no_mangle] pub extern "C" fn view_mut(buf: *mut u8, len: usize) -> BytesMut { BytesMut { buf, len } }
        #[no_mangle] pub extern "C" fn consume(b: Bytes) -> u32 { b.len as u32 }
    "#;
    let code = [
        0x07, 0xb5, 0x0a, 0x46, 0x01, 0x46, 0x68, 0x46, // push {r0-r2,lr}; r2=r1; r1=r0; r0=sp
        0x00, 0xf0, 0x06, 0xf8, 0x00, 0x98, 0x01, 0x99, // bl view; reload the result in r0,r1
        0x00, 0xf0, 0x05, 0xf8, 0x03, 0xb0, 0x00, 0xbd, // bl consume; add sp,#12; pop {pc}
        0x01, 0x60, 0x42, 0x60, 0x70, 0x47, // view, view_mut: str r1,[r0]; str r2,[r0,#4]; bx lr
        0x08, 0x46, 0x70, 0x47, // consume: mov r0,r1; bx lr
    ];
    let symbols = "1000 T caller\n1018 T view\n1018 T view_mut\n101e T consume\n";
    let run = |files: &[std::path::PathBuf], src: &str, bytes: &[u8]| {
        std::fs::write(&rust, src).unwrap();
        let mut p = cverif::c::parse_files(files, &Default::default()).unwrap();
        // Keep the later call opaque independently of Rust front-end support.
        let consume = p.funcs.iter_mut().find(|f| &*f.name == "consume").unwrap();
        consume.unsupported = Some("unsupported consumer".into());
        let image = Image::from_raw(bytes, 0x1000, symbols).unwrap();
        let report = verify(&p, &image, &Options::default());
        report.funcs.into_iter().find(|f| f.name == "caller").unwrap()
    };
    let mut files = [c, rust.clone()];
    for _ in 0..2 {
        let f = run(&files, src, &code);
        assert_eq!(f.status, Status::Proved);
        assert!(!f.unconditional);
        assert_eq!(f.modulo, [("consume".into(), "UNSUPPORTED".into())]);
        // A shared address says nothing about agreement with either body.
        let changed = src.replace("Bytes { buf, len }", "Bytes { buf, len: len.wrapping_add(1) }");
        let mut bad = code;
        bad[0x1a] = 0x41; // str r1,[r0,#4]
        for (text, bytes) in [(changed.as_str(), &code), (src, &bad)] {
            let f = run(&files, text, bytes);
            assert!(
                matches!(&f.status, Status::Mismatch(why) if why.contains("argument 2 of call #1 to consume")),
                "{f:?}"
            );
        }
        files.reverse();
    }
}

#[test]
fn rustc_thumb_objects_and_cli() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rustc-objects");
    std::fs::create_dir_all(&dir).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/thumb.rs");
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        eprintln!("skipping rustc objects: install the {target} target");
        return;
    }
    let obj = dir.join("thumb.o");
    for level in ["2", "s"] {
        let output = Command::new("rustc")
            .args([
                "--edition=2024",
                "--crate-type=lib",
                "--emit=obj",
                "--target",
                target,
                "-C",
                &format!("opt-level={level}"),
                "-C",
                "overflow-checks=off",
            ])
            .arg(&source)
            .arg("-o")
            .arg(&obj)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let result = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .arg(&obj)
            .arg(&source)
            .args([
                "--constant-time",
                "mix:x",
                "--constant-time",
                "thumb::fold_word:x",
                "--json",
            ])
            .arg(dir.join("report.json"))
            .arg("--lcov")
            .arg(dir.join("report.lcov"))
            .output()
            .unwrap();
        let stdout = String::from_utf8(result.stdout).unwrap();
        assert!(
            result.status.success(),
            "{stdout}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(stdout.contains("-C overflow-checks=off"), "{stdout}");
        let checked = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .arg(&obj)
            .arg(&source)
            .args(["--only", "mix", "--rust-overflow-checks"])
            .output()
            .unwrap();
        let text = String::from_utf8(checked.stdout).unwrap();
        assert!(
            checked.status.success() && text.contains("-C overflow-checks=on") && !text.contains("overflow-checks=off"),
            "{text}"
        );
        for name in [
            "mix",
            "choose",
            "narrow",
            "blend",
            "store",
            "twice",
            "call_twice",
            "sign",
            "reverse",
            "abs_delta",
            "pair",
            "run_bit",
            "thumb::fold_word",
            "fold_and_add",
        ] {
            assert!(
                stdout
                    .lines()
                    .any(|l| l.starts_with("PROVED") && l.split_whitespace().nth(1) == Some(name)),
                "{name}: {stdout}"
            );
        }
        assert!(stdout.matches("[constant time]").count() >= 2, "{stdout}");
        assert!(!stdout.contains("strict-aliasing"), "{stdout}");
        let json = std::fs::read_to_string(dir.join("report.json")).unwrap();
        assert!(json.contains("\"source_read_as\": \"Rust") && json.contains("mix"));
        let lcov = std::fs::read_to_string(dir.join("report.lcov")).unwrap();
        assert!(lcov.lines().any(|l| l.starts_with("SF:") && l.ends_with("thumb.rs")));
        assert!(lcov.contains("FNDA:1,thumb::fold_word"));
    }
    let changed = dir.join("changed.rs");
    std::fs::write(
        &changed,
        std::fs::read_to_string(&source)
            .unwrap()
            .replace("rotate_left(7)", "rotate_left(8)"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&obj)
        .arg(&changed)
        .args(["--only", "mix"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(output.status.code(), Some(1), "{stdout}");
    assert!(stdout.contains("MISMATCH") && stdout.contains("mix"), "{stdout}");
    std::fs::write(&changed, "mod inner {}").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&obj)
        .arg(&changed)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no Rust function definitions"));
}

#[test]
fn no_assumption_that_a_shadowed_name_is_primitive() {
    for prefix in [
        "type u32 = i32;",
        "type r#u32 = i32;",
        "use types::*;",
        "macro_rules! alias { () => { type u32 = i32; } } alias!();",
        "#[make_alias] struct S;",
        "macro_rules! union { () => { type u32 = i32; } } union!();",
        "#[inline::make_alias] struct S;",
    ] {
        let src = format!("{prefix} #[no_mangle] pub extern \"C\" fn f(x:u32)->u32 {{x >> 1}}");
        assert!(cverif::rust::parse_text("shadow.rs", &src).is_err(), "{src}");
    }
}

#[test]
fn native_functions_require_an_unambiguous_path() {
    let src = r#"#![no_std]
        #![crate_name = "app"]
        #[panic_handler] fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }
        pub fn add(x: u32) -> u32 { x.wrapping_add(1) }
    "#;
    let p = cverif::rust::parse_text("lib.rs", src).unwrap();
    let check = |names: &str| {
        let i = Image::from_raw(&[1, 0x30, 0x70, 0x47, 2, 0x30, 0x70, 0x47], 0x1000, names).unwrap();
        cverif::c::exec::bind_symbols(&p, &i).funcs
    };
    assert_eq!(check("00001000 T _ZN3app3add17h0123456789abcdefE\n"), [Some(0x1000)]);
    assert_eq!(check("00001000 T _RNvCs4_3app3add\n"), [Some(0x1000)]);
    assert_eq!(check("00001000 T add\n00001004 T _RNvC5other3add\n"), [None]);
    assert_eq!(
        check("00001000 T _RNvCs4_3app3add\n00001004 T _RNvCs6_3app3add\n"),
        [None]
    );
}

#[test]
fn range_end_is_evaluated_once() {
    let src = r#"#[no_mangle] pub extern "C" fn f(mut x:u32)->u32 {
        let mut end = 4u32;
        for i in 0..end {
            end = 0;
            if i == 2 { continue; }
            x = x.wrapping_add(i);
        }
        x
    }"#;
    // 0 + 1 + 3. Reading end again would produce the identity instead.
    assert_eq!(raw(src, &[4, 0x30, 0x70, 0x47]).funcs[0].status, Status::Proved);
    assert!(matches!(raw(src, &[0x70, 0x47]).funcs[0].status, Status::Mismatch(_)));
}

#[test]
fn rust_imports_link_to_c_in_either_order() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-imports");
    std::fs::create_dir_all(&dir).unwrap();
    let mut files = [dir.join("api.c"), dir.join("client.rs")];
    std::fs::write(&files[0], "unsigned increment(unsigned x) {return x+1;}").unwrap();
    let src = r#"
        unsafe extern "C" {
            pub fn increment(x: u32) -> u32;
            #[link_name = "increment"] fn bump(x: u32) -> u32;
        }
        #[unsafe(no_mangle)]
        pub extern "C" fn client(x:u32) -> u32 {
            let once = unsafe { increment(x) };
            unsafe { bump(once) }
        }
    "#;
    std::fs::write(&files[1], src).unwrap();
    let image = Image::from_raw(
        &[1, 0x30, 0x70, 0x47, 2, 0x30, 0x70, 0x47],
        0x1000,
        "00001000 T increment\n00001004 T client\n",
    )
    .unwrap();
    for _ in 0..2 {
        let p = cverif::c::parse_files(&files, &Default::default()).unwrap();
        assert_eq!(p.funcs.len(), 2);
        let r = verify(&p, &image, &Options::default());
        assert_eq!(r.funcs.len(), 2);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{}", f.name);
        }
        files.reverse();
    }
    for ignored in ["#[cfg(test)] unsafe extern \"C\"", "unsafe extern \"Rust\""] {
        let changed = src.replace("unsafe extern \"C\"", ignored);
        let p = cverif::rust::parse_text("client.rs", &changed).unwrap();
        assert_eq!(p.funcs.len(), 1);
        assert!(p.funcs[0].unsupported.is_some());
    }
}

#[test]
fn cached_proofs_retain_their_rust_assumptions() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-assumptions");
    let _ = std::fs::remove_dir_all(&dir);
    let mut opts = Options::default();
    opts.cache = Some(dir);
    let image = Image::from_raw(&[1, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    // These functions have identical machine code and lower to the same addition.
    // Changing either build assumption must invalidate the old proof.
    for (abi, body, expected) in [
        ("extern \"C\"", "x.wrapping_add(1)", vec![]),
        ("extern \"C\"", "x + 1", vec!["Rust -C overflow-checks=off"]),
        (
            "",
            "x + 1",
            vec![
                "Rust -C overflow-checks=off",
                "Rust word arguments and results use AAPCS",
            ],
        ),
    ] {
        let src = format!("#[no_mangle] pub {abi} fn f(x: i32) -> i32 {{ {body} }}");
        let p = cverif::rust::parse_text("input.rs", &src).unwrap();
        for cached in [false, true] {
            let r = verify(&p, &image, &opts);
            let f = &r.funcs[0];
            assert_eq!(f.status, Status::Proved);
            assert_eq!(f.cached, cached, "{src}");
            assert_eq!(f.assumes, expected, "{src}");
        }
    }
}

#[test]
fn match_binding_and_guard() {
    let code = &[0x70, 0x47];
    let src = "#[no_mangle] pub fn f(x:u32,y:u32)->u32 {match x { i if i < y => i, _ => x }}";
    assert_eq!(raw(src, code).funcs[0].status, Status::Proved);
    assert!(matches!(
        raw(&src.replace("=> i", "=> y"), code).funcs[0].status,
        Status::Mismatch(_)
    ));
    let missing = "const UNREAD:u32=unknown(); #[no_mangle] pub fn f(x:u32)->u32 { match x { UNREAD if x>0=>x,_=>x } }";
    assert!(matches!(raw(missing, code).funcs[0].status, Status::Unsupported(_)));
}

#[test]
fn block_constants_follow_lexical_scope_and_keep_their_type() {
    let code = &[5, 0x30, 0x70, 0x47];
    for body in [
        "let y = x + N; const N:u32 = 5; y",
        "const N:u32 = A + 2; const A:u32 = 3; x + N",
        "const N:u32 = 2; let y = { const N:u32 = 3; N }; x + y + N",
        "const N:u32 = 3; let f = || N; { const N:u32 = 2; x + f() + N }",
        "const N:u32 = 4; x + N + crate::N",
        "const N:usize = core::mem::size_of::<u32>(); let a:[u8;N]=[1;N]; x + a[3] as u32 + N as u32",
        "const N:u32 = 3; match x { N => 8, _ => x + 5 }",
        "const N:i8 = -5; x - (N as u32)",
    ] {
        let src = format!("const N:u32=1; #[no_mangle] fn f(x:u32)->u32 {{ {body} }}");
        let r = raw(&src, code);
        assert_eq!(r.funcs[0].status, Status::Proved, "{body}");
        assert!(matches!(
            raw(&src, &[6, 0x30, 0x70, 0x47]).funcs[0].status,
            Status::Mismatch(_)
        ));
    }
    for body in [
        "const N:u32 = N; x + N",
        "const N:u32 = M; const M:u32 = N; x + N",
        "const N:u32 = unknown(); x + N",
    ] {
        let src = format!("const N:u32=5; #[no_mangle] fn f(x:u32)->u32 {{ {body} }}");
        assert!(matches!(raw(&src, code).funcs[0].status, Status::Unsupported(_)));
    }
}

#[test]
fn folded_constants_keep_standard_library_assumptions() {
    let declarations = r#"
        use core::mem::size_of;
        const N: usize = size_of::<u32>();
        const FOUR: usize = N;
        struct Packet;
        impl Packet { const WIDTH: usize = FOUR; }
        #[repr(u8)] enum Code { Width = (N-1) as u8, End }
        const PLAIN: usize = 4;
    "#;
    for value in ["N", "FOUR", "Packet::WIDTH", "Code::End as usize", "PLAIN"] {
        let source = format!("{declarations} #[no_mangle] fn f()->usize {{ {value} }}");
        let report = raw(&source, &[4, 0x20, 0x70, 0x47]);
        let f = &report.funcs[0];
        assert_eq!(f.status, Status::Proved, "{value}");
        assert_eq!(
            f.assumes.iter().any(|s| s.contains("standard core library")),
            value != "PLAIN",
            "{value}"
        );
    }
}

#[test]
fn anonymous_block_constants_check_each_assertion() {
    let src = r#"
        use core::mem::align_of;
        const N:usize = 8;
        #[no_mangle] fn f(x:u32)->u32 {
            const _: () = assert!(align_of::<u32>() <= align_of::<f32>());
            const _: () = { assert!(N == 4); assert!(N < crate::N); };
            const _: usize = N;
            const N:usize = 4;
            x.wrapping_add(N as u32)
        }
    "#;
    let code = &[4, 0x30, 0x70, 0x47];
    let report = raw(src, code);
    assert_eq!(report.funcs[0].status, Status::Proved);
    assert!(report.funcs[0].assumes.iter().any(|a| a.contains("Rust core paths")));
    assert!(matches!(
        raw(src, &[5, 0x30, 0x70, 0x47]).funcs[0].status,
        Status::Mismatch(_)
    ));
    for invalid in [
        src.replace("<= align_of", "> align_of"),
        src.replace("N == 4", "N == 8"),
        src.replace("N < crate::N", "N > crate::N"),
    ] {
        let r = raw(&invalid, code);
        assert!(
            matches!(&r.funcs[0].status, Status::Unsupported(why) if why.contains("constant assertion failed")),
            "{invalid}: {:?}",
            r.funcs
        );
    }
    for invalid in [
        src.replace("N == 4", "x == 4"),
        src.replace("N == 4", "UNKNOWN"),
        src.replace("const _: usize = N;", "const _: () = panic!();"),
        src.replace("const _: usize = N;", "const _: usize = 1 / 0;"),
        format!("mod core {{}} {src}"),
    ] {
        assert!(
            matches!(raw(&invalid, code).funcs[0].status, Status::Unsupported(_)),
            "{invalid}"
        );
    }
    // The macro of another crate is not read, and it could add an item.
    let imported = format!("use external::assert; {src}");
    let refused = cverif::rust::parse_text("input.rs", &imported).err().unwrap();
    assert!(refused.contains("'assert!' on line 5 may add items"), "{refused}");
}
