//! Compare the panic boundary on real Thumb objects, including different
//! exceptional inputs and effects seen only before aborting.
use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::{path::Path, process::Command};

const SRC: &str = include_str!("corpus/rust_panic.rs");
const TARGET: &str = "thumbv7em-none-eabi";

fn compile(tag: &str, src: &str) -> Option<(Image, std::path::PathBuf)> {
    compile_as(tag, src, false)
}

fn compile_as(tag: &str, src: &str, linked: bool) -> Option<(Image, std::path::PathBuf)> {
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
    let obj = path.with_extension(if linked { "elf" } else { "o" });
    let mut rustc = Command::new("rustc");
    if linked {
        rustc.args([
            "--crate-type=bin",
            "-C",
            "link-arg=--entry=before",
            "-C",
            "link-arg=-Ttext=0x08000000",
        ]);
    } else {
        rustc.args(["--crate-type=lib", "--emit=obj"]);
    }
    let out = rustc
        .args([
            "--edition=2024",
            "--target",
            TARGET,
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
    // An unresolved core import cannot establish an immediate trap.
    opts.rust_panic_immediate_abort = true;
    let r = check(&image, SRC, &opts);
    assert!(matches!(r.funcs[0].status, Status::Unsupported(_)), "{:?}", r.funcs);
    opts.rust_panic_immediate_abort = false;
    // The same name in another crate cannot be a core contract.
    for name in image.externals.values_mut() {
        *name = name.replace("4core", "4user");
    }
    let r = check(&image, SRC, &opts);
    assert!(matches!(r.funcs[0].status, Status::Unsupported(_)), "{:?}", r.funcs);
}

#[test]
fn immediate_abort_requires_the_build_flag_and_exact_trap() {
    let source = r#"#[no_mangle] fn checked(x:u32, out:&mut u32) {
        if x == 0 { *out = 7; panic!("bad"); }
    }"#;
    // cmp r0,#0; bne return; movs r0,#7; str r0,[r1]; udf #254; bx lr
    let code = [0, 0x28, 2, 0xd1, 7, 0x20, 8, 0x60, 0xfe, 0xde, 0x70, 0x47];
    let symbols = "00001000 T checked\n";
    let status = |bytes: &[u8], opts: &Options| {
        let image = Image::from_raw(bytes, 0x1000, symbols).unwrap();
        let mut r = check(&image, source, opts);
        assert_eq!(r.funcs.len(), 1, "{r:?}");
        r.funcs.remove(0).status
    };
    let mut opts = Options::default();
    opts.rust_panic_abort = true;
    assert!(matches!(status(&code, &opts), Status::Mismatch(_)));
    opts.rust_panic_immediate_abort = true;
    for merge in [false, true] {
        opts.merge = merge;
        opts.merge_only = merge;
        assert_eq!(status(&code, &opts), Status::Proved);
        // A different condition, prior write, UDF operand or return instead of a trap.
        for (offset, value) in [(0, 0x2801u16), (4, 0x2008), (8, 0xde00), (8, 0x4770)] {
            let mut changed = code;
            changed[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
            assert!(matches!(status(&changed, &opts), Status::Mismatch(_)), "{changed:?}");
        }
    }
    opts.rust_panic_abort = false;
    assert!(matches!(status(&code, &opts), Status::Unsupported(_)));

    // rustc --print cfg emits both predicates for panic=immediate-abort.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-panic-immediate");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("probe.bin"), code).unwrap();
    std::fs::write(dir.join("probe.rs"), source).unwrap();
    std::fs::write(dir.join("probe.sym"), symbols).unwrap();
    std::fs::write(dir.join("probe.cfg"), "panic=\"abort\"\npanic=\"immediate-abort\"\n").unwrap();
    let cli = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_cverif"))
            .current_dir(&dir)
            .args(["probe.bin", "probe.rs", "--base", "1000", "--symbols", "probe.sym"])
            .args(["--rust-cfg", "probe.cfg", "--rust-panic-abort"])
            .args(flags)
            .output()
            .unwrap()
    };
    let out = cli(&[]);
    let report = String::from_utf8(out.stdout).unwrap();
    assert!(
        out.status.success() && report.contains("PROVED") && report.contains("UDF #254"),
        "{report}"
    );
    assert_eq!(cli(&["--cfg", "panic=\"unwind\""]).status.code(), Some(2));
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

#[test]
fn uninhabited_results_require_the_abort_and_prior_effects() {
    let src = r#"#![no_std]
        pub enum Empty {}
        pub type Alias = Empty;

        impl Empty {
            #[unsafe(no_mangle)]
            pub fn fail() -> Self { panic!("empty") }
        }

        #[unsafe(no_mangle)]
        pub fn stop(out: &mut u32) -> ! {
            *out = 23;
            panic!("stopped");
        }

        #[unsafe(no_mangle)]
        pub fn choose(n: u32) -> Alias {
            if n == 0 { panic!("zero") } else { panic!("nonzero") }
        }
    "#;
    let Some((image, _)) = compile("uninhabited", src) else {
        return;
    };
    let mut opts = Options::default();
    for enabled in [false, true] {
        opts.rust_panic_abort = enabled;
        let r = check(&image, src, &opts);
        assert_eq!(r.funcs.len(), 3, "{r:?}");
        for f in r.funcs {
            if enabled {
                assert_eq!(f.status, Status::Proved, "{f:?}");
                assert!(f.assumes.iter().any(|s| s.contains("panic=abort")), "{f:?}");
            } else {
                assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
            }
        }
    }

    let changed = src
        .replace(r#"-> Self { panic!("empty") }"#, "{}")
        .replace("*out = 23", "*out = 24")
        .replace("-> Alias", "")
        .replace(r#"panic!("nonzero")"#, "return");
    let (mutant, _) = compile("uninhabited-mutant", &changed).unwrap();
    let r = check(&mutant, src, &opts);
    assert_eq!(r.funcs.len(), 3, "{r:?}");
    for f in r.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }

    // A signature alone cannot establish that a body diverges.
    opts.only = vec!["choose".into()];
    for body in ["()", "return", "return; panic!()"] {
        let changed = src.replace(r#"panic!("nonzero")"#, body);
        let r = check(&image, &changed, &opts);
        assert!(matches!(r.funcs[0].status, Status::Unsupported(_)), "{r:?}");
    }
}

#[test]
fn diverging_calls_execute_on_the_selected_branch() {
    let src = r#"#![no_std]
        #[inline(always)]
        fn fail<const N: u32>(out: &mut u32) -> ! {
            *out = N;
            panic!("bad")
        }

        #[inline(always)]
        fn report(out: &mut u32) -> ! {
            fail::<17>(out)
        }

        #[unsafe(no_mangle)]
        pub fn checked(n: u32, out: &mut u32) -> u32 {
            if n == 9 { report(out) } else { n ^ 7 }
        }
    "#;
    let Some((image, _)) = compile("diverging", src) else {
        return;
    };
    let mut opts = Options::default();
    opts.only = vec!["checked".into()];
    opts.rust_panic_abort = true;
    let status = |source: &str| {
        let mut r = check(&image, source, &opts);
        assert_eq!(r.funcs.len(), 1, "{r:?}");
        r.funcs.remove(0).status
    };
    assert_eq!(status(src), Status::Proved);
    for changed in [
        src.replace("n == 9", "n == 10"),
        src.replace("fail::<17>", "fail::<18>"),
        src.replace("n ^ 7", "n ^ 3"),
    ] {
        assert!(matches!(status(&changed), Status::Mismatch(_)), "{changed}");
    }
}

#[test]
fn linked_panic_must_reach_a_terminal_spin() {
    let src = format!(
        "#![no_main]\n{SRC}\n#[panic_handler] fn fatal(_: &core::panic::PanicInfo) -> ! {{ loop {{ core::hint::spin_loop() }} }}"
    );
    let Some((image, _)) = compile_as("linked", &src, true) else {
        return;
    };
    let mut opts = Options::default();
    opts.only = vec!["before".into()];
    let status = |image: &Image, source: &str, opts: &Options| {
        let mut report = check(image, source, opts);
        assert_eq!(report.funcs.len(), 1, "{report:?}");
        report.funcs.remove(0).status
    };
    assert!(matches!(status(&image, SRC, &opts), Status::Unsupported(_)));
    opts.rust_panic_abort = true;
    assert_eq!(status(&image, SRC, &opts), Status::Proved);
    opts.rust_panic_immediate_abort = true;
    assert_ne!(status(&image, SRC, &opts), Status::Proved);
    opts.rust_panic_immediate_abort = false;
    for changed in [
        SRC.replace("y != 42", "y != 41"),
        SRC.replace("*x = 7;", "*x = if y == 42 {8} else {7};"),
    ] {
        assert!(matches!(status(&image, &changed, &opts), Status::Mismatch(_)));
    }

    let handler = image
        .symbols
        .iter()
        .position(|s| s.name.ends_with("rust_begin_unwind"))
        .unwrap();
    let entry = image.symbols[handler].addr;
    let bytes = image.read(entry, image.symbols[handler].size).unwrap();
    let hint = bytes.windows(2).position(|v| v == [0x10, 0xbf]).unwrap() as u32;
    let replace = |offset: u32, insn: u16| {
        let mut changed = image.clone();
        let seg = changed
            .segments
            .iter_mut()
            .find(|s| entry >= s.addr && (entry - s.addr) < s.data.len() as u32)
            .unwrap();
        let i = (entry - seg.addr + offset) as usize;
        seg.data[i..i + 2].copy_from_slice(&insn.to_le_bytes());
        status(&changed, SRC, &opts)
    };
    assert_eq!(replace(0, 0xe7fe), Status::Proved); // b .
    for result in [
        replace(0, 0x4770),        // bx lr
        replace(hint + 2, 0x6008), // str r0, [r1] after the first hint
        replace(0, 0x6008),        // write through r1 before the loop
    ] {
        assert!(!matches!(result, Status::Proved | Status::Bounded(_)), "{result:?}");
    }
    let mut foreign = image.clone();
    foreign.symbols[handler].name = "user_rust_begin_unwind".into();
    assert!(matches!(status(&foreign, SRC, &opts), Status::Unsupported(_)));
}

#[test]
fn linked_panic_executes_outlined_code_before_the_spin() {
    // A stable stand-in for the instruction sequences LLVM factors out
    // of core::panicking::assert_failed on some compiler versions.
    let src = format!(
        r#"#![no_main]
        {SRC}
        #[inline(never)]
        #[unsafe(no_mangle)]
        pub fn OUTLINED_FUNCTION_0() {{ unsafe {{ core::arch::asm!("nop") }} }}
        #[panic_handler]
        fn fatal(_: &core::panic::PanicInfo) -> ! {{
            OUTLINED_FUNCTION_0();
            loop {{ core::hint::spin_loop() }}
        }}
    "#
    );
    let Some((mut image, _)) = compile_as("outlined", &src, true) else {
        return;
    };
    let mut opts = Options::default();
    opts.only = vec!["before".into()];
    opts.rust_panic_abort = true;
    let r = check(&image, SRC, &opts);
    assert_eq!(r.funcs[0].status, Status::Proved, "{r:?}");

    // A loop in the helper itself cannot stand in for the terminal loop.
    let entry = image.func("OUTLINED_FUNCTION_0").unwrap().addr;
    let seg = image
        .segments
        .iter_mut()
        .find(|s| entry >= s.addr && (entry - s.addr) < s.data.len() as u32)
        .unwrap();
    let i = (entry - seg.addr) as usize;
    seg.data[i..i + 2].copy_from_slice(&0xe7feu16.to_le_bytes());
    let r = check(&image, SRC, &opts);
    assert!(matches!(r.funcs[0].status, Status::Unsupported(_)), "{r:?}");
}
