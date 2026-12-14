//! Compare the panic boundary on real Thumb objects, including different
//! exceptional inputs and effects seen only before aborting.
use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::{path::Path, process::Command};

const SRC: &str = include_str!("corpus/rust_panic.rs");
const TARGET: &str = "thumbv7em-none-eabi";

fn compile(tag: &str, src: &str) -> Option<(Image, std::path::PathBuf)> {
    let lib = Command::new("rustc")
        .args(["--target", TARGET, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&lib.stdout).trim()).is_dir() {
        eprintln!("skipping Rust panic test: install {TARGET}");
        return None;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rust-panic-{tag}"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("probe.rs");
    std::fs::write(&path, src).unwrap();
    let obj = dir.join("probe.o");
    let out = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--target",
            TARGET,
            "--emit=obj",
            "-O",
            "-C",
            "panic=abort",
            "-C",
            "overflow-checks=yes",
        ])
        .arg(&path)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some((Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap(), obj))
}

fn check(image: &Image, src: &str, opts: &Options) -> Report {
    let mut copts = cverif::c::Options::default();
    copts.rust.overflow_checks = true;
    let p = cverif::c::parse_text("probe.rs", src, &copts).unwrap();
    verify(&p, image, opts)
}

#[test]
fn panic_paths_match_external_core_imports_only_when_requested() {
    let Some((mut image, obj)) = compile("positive", SRC) else {
        return;
    };
    let mut opts = Options::default();
    let default = check(&image, SRC, &opts);
    assert_eq!(default.funcs.len(), 13);
    for f in default.funcs.iter().filter(|f| f.name != "safe") {
        assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
    }
    opts.rust_panic_abort = true;
    for merge in [false, true] {
        opts.merge = merge;
        opts.merge_only = merge;
        let r = check(&image, SRC, &opts);
        assert_eq!(r.funcs.len(), 13);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{f:?}");
            assert_eq!(
                f.assumes.iter().any(|s| s.contains("panic=abort")),
                f.name != "safe",
                "{f:?}"
            );
        }
    }
    let cli = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_cverif"))
            .arg(&obj)
            .arg(obj.with_extension("rs"))
            .args(["--only", "read", "--rust-overflow-checks", "--rust-panic-abort"])
            .args(flags)
            .output()
            .unwrap()
    };
    let out = cli(&[]);
    assert!(out.status.success());
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(report.contains("PROVED") && report.contains("panic=abort"), "{report}");
    assert_eq!(cli(&["--cfg", "panic=\"unwind\""]).status.code(), Some(2));
    opts.only = vec!["read".into()];
    opts.ct.funcs.push(("read".into(), vec!["i".into()]));
    let r = check(&image, SRC, &opts);
    assert!(!matches!(r.funcs[0].status, Status::Proved), "{r:?}");
    opts.ct.funcs.clear();
    // The same name in another crate cannot be a core contract.
    for name in image.externals.values_mut() {
        *name = name.replace("4core", "4user");
    }
    let r = check(&image, SRC, &opts);
    assert!(matches!(r.funcs[0].status, Status::Unsupported(_)), "{:?}", r.funcs);
}

#[test]
fn changed_panic_conditions_and_prior_writes_are_visible() {
    let altered = SRC
        .replace("x != 0", "x > 1")
        .replace("x == 3", "x == 4")
        .replace("x.checked_add(1).unwrap()", "x.wrapping_add(1)")
        .replace("x + y", "x.wrapping_add(y)")
        .replace("x << y", "x.wrapping_shl(y)")
        .replace("*x = 7;", "*x = if y == 42 {8} else {7};")
        .replace("a[i]", "if i < a.len() {a[i]} else {0}");
    let Some((image, _)) = compile("changed", &altered) else {
        return;
    };
    let mut opts = Options::default();
    opts.rust_panic_abort = true;
    opts.only = ["read", "guard", "explicit", "unwrap", "add", "shift", "before"]
        .map(String::from)
        .into();
    let r = check(&image, SRC, &opts);
    assert_eq!(r.funcs.len(), opts.only.len());
    for f in r.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn formatted_messages_cannot_discard_side_effects() {
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let mut opts = Options::default();
    opts.rust_panic_abort = true;
    for body in [r#"panic!("bad {}", {*p=5; *p})"#, r#"assert!(x==0,"{}",{*p=9; *p}); x"#] {
        let src = format!("#[no_mangle] fn f(x:u32,p:&mut u32)->u32{{{body}}}");
        let r = check(&image, &src, &opts);
        assert!(
            matches!(&r.funcs[0].status,Status::Unsupported(s) if s.contains("message arguments")),
            "{:?}",
            r.funcs
        );
    }
}

#[test]
fn track_caller_preserves_abort_conditions_and_prior_writes() {
    let src = r#"#![no_std]
        #[track_caller]
        #[unsafe(no_mangle)]
        pub fn raise() { panic!("bad") }

        #[track_caller]
        #[unsafe(no_mangle)]
        pub fn checked(a: u32, b: u32, c: u32, out: &mut u32) -> u32 {
            *out = 7;
            assert!(a != (b ^ c));
            a | b
        }

        #[track_caller]
        #[inline(always)]
        fn guard<const N: u32>(x:u32) -> u32 {
            assert!(x != N);
            x
        }

        #[unsafe(no_mangle)]
        pub fn caller(x:u32) -> u32 { guard::<5>(x) ^ 1 }

        pub enum Type {}
        pub trait Checked {
            #[track_caller]
            fn filter(x: u32) -> u32;
        }
        impl Checked for Type {
            #[unsafe(no_mangle)]
            fn filter(x: u32) -> u32 { assert!(x > 4); x }
        }
    "#;
    let Some((image, _)) = compile("tracked", src) else {
        return;
    };
    let mut opts = Options::default();
    opts.only = ["raise", "checked", "caller", "filter"].map(String::from).into();
    let baseline = check(&image, src, &opts);
    assert_eq!(baseline.funcs.len(), 4, "{:?}", baseline.absent);
    for f in baseline.funcs {
        assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
    }
    opts.rust_panic_abort = true;
    let r = check(&image, src, &opts);
    assert_eq!(r.funcs.len(), 4);
    for f in r.funcs {
        assert_eq!(f.status, Status::Proved, "{f:?}");
        assert!(f.assumes.iter().any(|s| s.contains("track_caller")), "{f:?}");
        assert!(f.assumes.iter().any(|s| s.contains("panic=abort")), "{f:?}");
    }
    let altered = src
        .replace(r#"panic!("bad")"#, "return")
        .replace("*out = 7;", "*out = if a == (b ^ c) { 8 } else { 7 };")
        .replace("guard::<5>", "guard::<6>")
        .replace("x > 4", "x > 5");
    let Some((mutant, _)) = compile("tracked-mutant", &altered) else {
        return;
    };
    let r = check(&mutant, src, &opts);
    assert_eq!(r.funcs.len(), 4);
    for f in r.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}
