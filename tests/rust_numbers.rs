//! Rust arithmetic against real rustc output, including inputs a C built-in
//! would treat as undefined.
use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::{path::Path, process::Command};

fn check(image: &Image, src: &str) -> Report {
    let prog = cverif::rust::parse_text("numbers.rs", src).unwrap();
    verify(&prog, image, &Options::default())
}

fn checked(image: &Image, src: &str) -> Report {
    let mut opts = cverif::c::Options::default();
    opts.rust.overflow_checks = true;
    let prog = cverif::c::parse_text("numbers.rs", src, &opts).unwrap();
    verify(&prog, image, &Options::default())
}

fn output_dir(tag: &str, target: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rust-numbers-{tag}-{target}"))
}

fn target_rlib(target: &str, prefix: &str) -> std::path::PathBuf {
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    std::fs::read_dir(String::from_utf8_lossy(&libdir.stdout).trim())
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name().unwrap().to_string_lossy().starts_with(prefix) && p.extension().is_some_and(|e| e == "rlib")
        })
        .unwrap()
}

fn compile(tag: &str, src: &str, target: &str, checked: bool) -> Option<Image> {
    let out = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&out.stdout).trim()).is_dir() {
        eprintln!("skipping Rust numeric object test: install the {target} target");
        return None;
    }
    let dir = output_dir(tag, target);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("numbers.rs");
    let obj = dir.join("numbers.o");
    std::fs::write(&path, src).unwrap();
    let mut compiler = Command::new("rustc");
    if target.ends_with("-eabihf") {
        compiler.args(["-C", "target-cpu=cortex-m7"]);
    }
    let out = compiler
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            target,
            "-O",
            "-C",
            if checked {
                "overflow-checks=on"
            } else {
                "overflow-checks=off"
            },
        ])
        .arg(&path)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some(Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap())
}

fn proved(r: Report, src: &str) {
    let failures: Vec<_> = r
        .funcs
        .iter()
        .filter(|f| f.status != Status::Proved)
        .map(|f| (&f.name, &f.status))
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(
        r.funcs.len(),
        src.matches("pub extern").count() + src.matches("pub fn").count(),
        "{:?}",
        r.absent
    );
}

// Each inline function occupies one line. Restrict the change to that
// function even when several ABI variants have the same source body.
fn changed_function_mismatches(image: &Image, src: &str, name: &str, old: &str, replacement: &str) {
    let marker = format!(" fn {name}(");
    let (before, rest) = src.split_once(&marker).unwrap();
    let (line, after) = rest.split_once('\n').unwrap();
    assert!(line.contains(old), "{name}: {old} missing");
    let changed = format!("{before}{marker}{}\n{after}", line.replacen(old, replacement, 1));
    let p = cverif::rust::parse_text("numbers.rs", &changed).unwrap();
    let mut opts = Options::default();
    opts.only.push(name.into());
    let r = verify(&p, image, &opts);
    let f = r.funcs.iter().find(|f| f.name == name).unwrap();
    assert!(matches!(f.status, Status::Mismatch(_)), "{name}: {f:?}");
}

#[test]
fn rustc_integer_methods() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn lead(x:u32) -> u32 { x.leading_zeros() }
        #[unsafe(no_mangle)] pub extern "C" fn trail(x:u32) -> u32 { x.trailing_zeros() }
        #[unsafe(no_mangle)] pub extern "C" fn lead_ones(x:i16) -> u32 { x.leading_ones() }
        #[unsafe(no_mangle)] pub extern "C" fn trail_ones(x:i8) -> u32 { x.trailing_ones() }
        #[unsafe(no_mangle)] pub extern "C" fn zeroes(x:i16) -> u32 { x.count_zeros() }
        #[unsafe(no_mangle)] pub extern "C" fn reverse(x:u32) -> u32 { x.reverse_bits() }
        #[unsafe(no_mangle)] pub extern "C" fn narrow(x:i8) -> i8 { x.reverse_bits() }
        #[unsafe(no_mangle)] pub extern "C" fn distance(x:i32,y:i32) -> u32 { x.abs_diff(y) }
        #[unsafe(no_mangle)] pub extern "C" fn mag(x:i32) -> u32 { x.unsigned_abs() }
        #[unsafe(no_mangle)] pub extern "C" fn pos(x:i64) -> bool { x.is_positive() }
        #[unsafe(no_mangle)] pub extern "C" fn sign(x:i32) -> i32 { x.signum() }
        #[unsafe(no_mangle)] pub extern "C" fn single(x:u32) -> bool { x.is_power_of_two() }
        #[unsafe(no_mangle)] pub extern "C" fn plus(x:u32,y:u32) -> u32 { x.saturating_add(y) }
        #[unsafe(no_mangle)] pub extern "C" fn minus(x:i32,y:i32) -> i32 { x.saturating_sub(y) }
        #[unsafe(no_mangle)] pub extern "C" fn mul(x:i8,y:i8) -> i8 { x.saturating_mul(y) }
        #[unsafe(no_mangle)] pub extern "C" fn sat_abs(x:i32) -> i32 { x.saturating_abs() }
        #[unsafe(no_mangle)] pub extern "C" fn sat_neg(x:i32) -> i32 { x.saturating_neg() }
    "#;
    let Some(image) = compile("integer", src, "thumbv7em-none-eabi", false) else {
        return;
    };
    proved(check(&image, src), src);
    for (name, method, other) in [
        (
            "trail",
            "x.trailing_zeros()",
            "if x == 0 { 0 } else { x.trailing_zeros() }",
        ),
        ("plus", "saturating_add", "wrapping_add"),
        ("sat_neg", "saturating_neg", "wrapping_neg"),
    ] {
        let p = cverif::rust::parse_text("numbers.rs", &src.replace(method, other)).unwrap();
        let mut opts = Options::default();
        opts.only.push(name.into());
        let r = verify(&p, &image, &opts);
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn zero_and_full_width_counts_are_defined() {
    let zero = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for t in ["u8", "i16", "u32", "i64"] {
        for method in ["leading_zeros", "trailing_zeros", "leading_ones", "trailing_ones"] {
            let src = format!(
                "#[no_mangle] pub extern \"C\" fn f(x:{t}) -> u32 {{ if x.{method}() == {t}::BITS {{ 1 }} else {{ 0 }} }}"
            );
            let r = check(&zero, &src);
            assert!(
                matches!(r.funcs[0].status, Status::Mismatch(_)),
                "{src}: {:?}",
                r.funcs[0]
            );
        }
    }
}

#[test]
fn rustc_floating_point() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn multiply(a:f32, b:f32) -> f32 { a*b }
        #[unsafe(no_mangle)] pub extern "C" fn divide(a:f32, b:f32) -> f32 { a/b }
        #[unsafe(no_mangle)] pub extern "C" fn mul_then_add(a:f32, b:f32,c:f32) -> f32 { a*b+c }
        #[unsafe(no_mangle)] pub extern "C" fn scale(a:f32) -> f32 { -a * 1.5 - 3.25 }
        #[unsafe(no_mangle)] pub extern "C" fn add_f64(a:f64,b:f64) -> f64 { a + b }
        #[unsafe(no_mangle)] pub extern "C" fn order(a:f64,b:f64) -> bool { a > b }
        #[unsafe(no_mangle)] pub extern "C" fn lt(a:f32,b:f32) -> bool { a < b }
        #[unsafe(no_mangle)] pub extern "C" fn ne(a:f32,b:f32) -> bool { a != b }
        #[unsafe(no_mangle)] pub extern "C" fn negative(a:f32) -> f32 { -a }
        #[unsafe(no_mangle)] pub extern "C" fn abs(a:f32) -> f32 { a.abs() }
        #[unsafe(no_mangle)] pub extern "C" fn copy(a:f32,b:f32) -> f32 { a.copysign(b) }
        #[unsafe(no_mangle)] pub extern "C" fn recip(a:f32) -> f32 { a.recip() }
        #[unsafe(no_mangle)] pub extern "C" fn finite(a:f32) -> bool { a.is_finite() }
        #[unsafe(no_mangle)] pub extern "C" fn inf(a:f32) -> bool { a.is_infinite() }
        #[unsafe(no_mangle)] pub extern "C" fn nan(a:f32) -> bool { a.is_nan() }
        #[unsafe(no_mangle)] pub extern "C" fn sign(a:f32) -> bool { a.is_sign_negative() }
        #[unsafe(no_mangle)] pub extern "C" fn normal(a:f32) -> bool { a.is_normal() }
        #[unsafe(no_mangle)] pub extern "C" fn subnormal(a:f32) -> bool { a.is_subnormal() }
        #[unsafe(no_mangle)] pub extern "C" fn pack(a:f32) -> u32 { a.to_bits() }
        #[unsafe(no_mangle)] pub extern "C" fn unpack(a:u32) -> f32 { f32::from_bits(a) }
        #[unsafe(no_mangle)] pub extern "C" fn toint(a:f32) -> i32 { a as i32 }
        #[unsafe(no_mangle)] pub extern "C" fn touint(a:f32) -> u32 { a as u32 }
        #[unsafe(no_mangle)] pub extern "C" fn toi8(a:f32) -> i8 { a as i8 }
        #[unsafe(no_mangle)] pub extern "C" fn tou16(a:f32) -> u16 { a as u16 }
        #[unsafe(no_mangle)] pub extern "C" fn fromint(a:i32) -> f32 { a as f32 }
        #[unsafe(no_mangle)] pub extern "C" fn cast(a:f32) -> f64 { a as f64 }
        #[unsafe(no_mangle)] pub extern "C" fn dcast(a:f64) -> f32 { a as f32 }
        #[unsafe(no_mangle)] pub extern "C" fn fraction() -> f32 { -(1.25 + 2.5) / 1.5 }
        #[unsafe(no_mangle)] pub extern "C" fn bits() -> u64 { 1.75e-3f64.to_bits() }
    "#;
    let Some(image) = compile("float", src, "thumbv7em-none-eabihf", false) else {
        return;
    };
    proved(check(&image, src), src);
    for (name, original, wrong) in [
        ("lt", "a < b", "a <= b"),
        ("nan", "a.is_nan()", "a.is_infinite()"),
        ("tou16", "a as u16", "(a as u32) as u16"),
        ("pack", "a.to_bits()", "a.abs().to_bits()"),
    ] {
        let p = cverif::rust::parse_text("numbers.rs", &src.replace(original, wrong)).unwrap();
        let mut opts = Options::default();
        opts.only.push(name.into());
        let r = verify(&p, &image, &opts);
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

// Keep rustc 1.95 -O Cortex-M7 output so newer compilers test it too.
// VMINNM and VMAXNM quiet a signalling NaN. Rust min/max choose the
// numeric operand. Using 1.0 rules out zero ties and pairs of NaNs.
// For a signalling NaN cast, VMAXNM quiets it and VMINNM then chooses
// 65535.0. Rust specifies zero for a NaN cast to an integer.
#[test]
fn rust_vfp_min_max_and_cast_detect_signalling_nan_differences() {
    let code = [
        0xb580, 0x466f, // cast prologue
        0xed9f, 0x1a06, 0xfe80, 0x0a01, // vmaxnm.f32 with 0.0
        0xed9f, 0x1a05, 0xfe80, 0x0a41, // vminnm.f32 with 65535.0
        0xeebc, 0x0ac0, 0xee10, 0x0a10, // vcvt.u32.f32 s0, s0 and vmov r0, s0
        0xbd80, 0xbf00, 0x0000, 0x0000, 0xff00, 0x477f, // return, padding and literals
        0xb580, 0x466f, 0xeeb7, 0x1a00, 0xfe80, 0x0a41, 0xbd80, // min via vminnm.f32 s0, s0, s2
        0xb580, 0x466f, 0xeeb7, 0x1b00, 0xfe80, 0x0b01, 0xbd80, // max via vmaxnm.f64 d0, d0, d1
    ];
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    let mut image = Image::from_raw(&bytes, 0x1000, "1000 28 T cast\n1028 e T min\n1036 e T max\n").unwrap();
    image.profile = image.profile.declared(Some("cortex-m7"), Some("fpv5-d16")).unwrap();
    image.hard_float = true;
    let src = r#"
        #[no_mangle] pub fn cast(x:f32)->u16 {x as u16}
        #[no_mangle] pub fn min(x:f32)->f32 {x.min(1.0)}
        #[no_mangle] pub fn max(x:f64)->f64 {x.max(1.0)}
    "#;
    let prog = cverif::rust::parse_text("snan.rs", src).unwrap();
    let mut opts = Options::default();
    let report = verify(&prog, &image, &opts);
    assert_eq!(report.funcs.len(), 3);
    for f in report.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
    // All other inputs, including quiet NaNs, must agree.
    opts.no_snan = true;
    let report = verify(&prog, &image, &opts);
    for f in &report.funcs {
        assert!(f.no_snan, "{f:?}");
    }
    proved(report, src);
}

#[test]
fn float_casts_are_defined_for_nan_and_out_of_range_inputs() {
    let zero = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for test in [
        "(f32::from_bits(0x7fc00000) as i32) == 0",
        "(f64::from_bits(0xfff0000000000001) as u64) == 0",
        "(f32::INFINITY as u8) == u8::MAX",
        "(f64::NEG_INFINITY as i16) == i16::MIN",
        "(f32::MIN as u32) == 0",
        "(f64::MAX as i64) == i64::MAX",
        "(-1.95f32 as i8) == -1",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f() -> u32 {{ if {test} {{ 1 }} else {{ 0 }} }}"#);
        let r = check(&zero, &src);
        assert!(
            matches!(r.funcs[0].status, Status::Mismatch(_)),
            "{test}: {:?}",
            r.funcs[0]
        );
    }
}

#[test]
fn bit_moves_preserve_nan_payloads() {
    let identity = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let src = r#"#[no_mangle] pub extern "C" fn f(x:u32) -> f32 {
        f32::from_bits(if x == 0x7fc00000 { 0x7fc00001 } else { x })
    }"#;
    let r = check(&identity, src);
    assert!(matches!(r.funcs[0].status, Status::Mismatch(_)), "{:?}", r.funcs[0]);
}

#[test]
fn rustc_checked_arithmetic() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn plus(x:u32) -> u32 { if x < u32::MAX { x + 1 } else { x } }
        #[unsafe(no_mangle)] pub extern "C" fn subtract(x:i32) -> i32 { if x > i32::MIN { x - 1 } else { x } }
        #[unsafe(no_mangle)] pub extern "C" fn mul(x:i8, y:i8) -> i32 { (x as i32) * (y as i32) }
        #[unsafe(no_mangle)] pub extern "C" fn negative(x:i32) -> i32 { if x != i32::MIN { -x } else { x } }
        #[unsafe(no_mangle)] pub extern "C" fn magnitude(x:i32) -> i32 { if x != i32::MIN { x.abs() } else { x } }
        #[unsafe(no_mangle)] pub extern "C" fn min() -> i8 { -(128i8) }
        #[unsafe(no_mangle)] pub extern "C" fn shift(x:u32,y:u64) -> u32 { if y < 32 { x << y } else { 0 } }
        #[unsafe(no_mangle)] pub extern "C" fn right(x:i32,y:i32) -> i32 { if y >= 0 && y < 32 { x >> y } else { 0 } }
        #[unsafe(no_mangle)] pub extern "C" fn wrap(x:i32,y:u32) -> i32 { x.wrapping_add(1).wrapping_shl(y) }
        #[unsafe(no_mangle)] pub extern "C" fn divide(x:u32,y:u32) -> u32 { if y == 0 { 0 } else { x / y } }
        #[unsafe(no_mangle)] pub extern "C" fn rem(x:i32,y:i32) -> i32 { if y == 0 || (x == i32::MIN && y == -1) { 0 } else { x % y } }
        #[unsafe(no_mangle)] pub extern "C" fn wide(x:i16, y:i16) -> i64 { (x as i64) * (y as i64) }
        #[unsafe(no_mangle)] pub extern "C" fn literal() -> i32 { 23 * -11 }
    "#;
    let Some(image) = compile("checked", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    let r = checked(&image, src);
    assert!(
        r.funcs
            .iter()
            .all(|f| f.assumes.iter().all(|a| !a.contains("overflow-checks=off")))
    );
    proved(r, src);
    let wrong = checked(&image, &src.replace("x < u32::MAX", "x < 17"));
    let plus = wrong.funcs.iter().find(|f| f.name == "plus").unwrap();
    assert!(matches!(plus.status, Status::Mismatch(_)), "{plus:?}");
}

#[test]
fn panic_paths_are_never_discarded() {
    let identity = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for (ty, body) in [
        ("i8", "x + 1"),
        ("u16", "x - 1"),
        ("u64", "x * 2"),
        ("i64", "x * -1"),
        ("i32", "-x"),
        ("i32", "x.abs()"),
        ("i32", "-i32::MIN"),
        ("i32", "if y == 0x1_0000_0000 { x << y } else { x }"),
        ("u32", "x >> -1"),
        ("u32", "let mut z = x; z += 1; z"),
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(x:{ty}, y:u64) -> {ty} {{ {body} }}"#);
        let r = checked(&identity, &src);
        assert!(
            matches!(&r.funcs[0].status, Status::Unsupported(why) if why.contains("overflow") || why.contains("shift")),
            "{body}: {:?}",
            r.funcs[0]
        );
    }
    for body in ["x / y", "x % y", "x / -1", "x % -1", "if y != 0 { x / y } else { x }"] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(x:i32,y:i32) -> i32 {{ {body} }}"#);
        for r in [check(&identity, &src), checked(&identity, &src)] {
            assert!(
                matches!(&r.funcs[0].status, Status::Unsupported(why) if why.contains("division")),
                "{body}: {:?}",
                r.funcs[0]
            );
        }
    }
}

#[test]
fn rustc_integer_powers() {
    let src = r#"#![no_std]
        use core::num::{NonZeroU8,NonZeroI8};
        #[unsafe(no_mangle)] pub fn square(x:u8)->u16{u16::pow(x as u16,2)}
        #[unsafe(no_mangle)] pub fn cube(x:&i32)->i32{x.wrapping_pow(3)}
        #[unsafe(no_mangle)] pub fn wide(x:u64)->u64{<u64>::wrapping_pow(x,2)}
        #[unsafe(no_mangle)] pub fn wrapped(x:u8)->u8{x.overflowing_pow(17).0}
        #[unsafe(no_mangle)] pub fn highest(x:u8)->u8{x.wrapping_pow(u32::MAX)}
        #[unsafe(no_mangle)] pub fn dynamic(x:u8,n:u32)->u8{x.wrapping_pow(n & 7)}
        #[unsafe(no_mangle)] pub fn strict(x:u8)->u8{(x & 1).strict_pow(u32::MAX)}
        #[unsafe(no_mangle)] pub fn flag(x:i8)->bool{x.overflowing_pow(3).1}
        #[unsafe(no_mangle)] pub fn high(x:i8)->i8{x.saturating_pow(2)}
        #[unsafe(no_mangle)] pub fn signed(x:i8)->i8{x.saturating_pow(3)}
        #[unsafe(no_mangle)] pub fn cap(x:u8)->u8{x.saturating_pow(3)}
        #[unsafe(no_mangle)] pub fn once(mut x:u8)->u8{let a=x.overflowing_pow({x=x.wrapping_add(1);3});a.0 ^ x ^ (a.1 as u8)}
        #[unsafe(no_mangle)] pub fn zero(x:&mut u32)->u32{x.wrapping_pow({*x=13;0})}
        #[unsafe(no_mangle)] pub fn full()->u64{const N:u64=3u64.wrapping_pow(u32::MAX);N}
        #[unsafe(no_mangle)] pub fn large()->u8{const V:u8=3u8.overflowing_pow(257).0;V}
        #[unsafe(no_mangle)] pub fn limited(x:NonZeroI8)->NonZeroI8{x.saturating_pow(3)}
        #[unsafe(no_mangle)] pub fn present(x:NonZeroU8)->Option<NonZeroU8>{NonZeroU8::checked_pow(x,2)}
        #[unsafe(no_mangle)] pub fn long(x:NonZeroU8)->Option<NonZeroU8>{x.checked_pow(256)}
    "#;
    for checks in [false, true] {
        let Some(image) = compile("powers", src, "thumbv7em-none-eabi", checks) else {
            return;
        };
        let r = if checks {
            checked(&image, src)
        } else {
            check(&image, src)
        };
        for f in &r.funcs {
            let off = f.assumes.iter().any(|a| a.contains("overflow-checks=off"));
            assert_eq!(off, !checks && f.name == "square", "{f:?}");
        }
        proved(r, src);
        for (name, old, new) in [
            ("square", "u16,2", "u16,1"),
            ("cube", "wrapping_pow(3)", "wrapping_pow(2)"),
            ("wrapped", "17", "9"),
            ("dynamic", "n & 7", "n & 3"),
            ("highest", "u32::MAX", "u32::MAX-1"),
            ("flag", "pow(3)", "pow(2)"),
            ("high", "saturating_pow", "wrapping_pow"),
            ("signed", "pow(3)", "pow(2)"),
            ("cap", "pow(3)", "pow(2)"),
            ("once", "wrapping_add(1)", "wrapping_add(2)"),
            ("zero", "13", "14"),
            ("full", "u32::MAX", "u32::MAX-1"),
            ("large", "257", "258"),
            ("limited", "pow(3)", "pow(2)"),
            ("long", "256", "0"),
        ] {
            changed_function_mismatches(&image, src, name, old, new);
        }
    }
}

#[test]
fn ordinary_power_uses_the_build_profile() {
    let src = "#![no_std] #[unsafe(no_mangle)] pub fn f(x:u8)->u8{x.pow(3)}";
    let Some(image) = compile("pow-plain", src, "thumbv7em-none-eabi", false) else {
        return;
    };
    proved(check(&image, src), src);
    let f = checked(&image, src).funcs.remove(0);
    assert!(
        matches!(&f.status, Status::Unsupported(why)
        if why.contains("pow may overflow with overflow checks enabled")),
        "{f:?}"
    );
    let mut parse_opts = cverif::c::Options::default();
    parse_opts.rust.overflow_checks = true;
    let p = cverif::c::parse_text("numbers.rs", src, &parse_opts).unwrap();
    let mut opts = Options::default();
    opts.rust_panic_abort = true;
    let Some(abort) = compile("pow-abort", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(verify(&p, &abort, &opts), src);
    let f = verify(&p, &image, &opts).funcs.remove(0);
    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
}

#[test]
fn reference_power_does_not_override_a_trait_method() {
    let src = "#[no_mangle] fn f(x:&u32)->u32{x.wrapping_pow(1)}";
    let load = Image::from_raw(&[0, 0x68, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    assert_eq!(check(&load, src).funcs[0].status, Status::Proved);
    let other = "trait T { fn wrapping_pow(self,n:u32)->u32; } impl T for &u32 { fn wrapping_pow(self,n:u32)->u32{0} }";
    let f = check(&load, &format!("{other} {src}")).funcs.remove(0);
    assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
}

#[test]
fn rustc_strict_integer_methods() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn plus(x:u32)->u32{if x<u32::MAX {x.strict_add(1)} else {0}}
        #[unsafe(no_mangle)] pub fn minus(x:i32)->i32{if x>i32::MIN {i32::strict_sub(x,1)} else {1}}
        #[unsafe(no_mangle)] pub fn product(x:i16,y:i16)->i64{(x as i64).strict_mul(y as i64)}
        #[unsafe(no_mangle)] pub fn quotient(x:u32,y:u32)->u32{x.strict_div(y | 1)}
        #[unsafe(no_mangle)] pub fn rem(x:i32)->i32{x.strict_rem(8)}
        #[unsafe(no_mangle)] pub fn floor(x:i32)->i32{x.strict_div_euclid(8)}
        #[unsafe(no_mangle)] pub fn residue(x:i32)->i32{x.strict_rem_euclid(8)}
        #[unsafe(no_mangle)] pub fn neg(x:i8)->i16{(x as i16).strict_neg()}
        #[unsafe(no_mangle)] pub fn mag(x:i32)->i32{if x==i32::MIN {0} else {x.strict_abs()}}
        #[unsafe(no_mangle)] pub fn left(x:u8,n:u32)->u8{x.strict_shl(n & 7)}
        #[unsafe(no_mangle)] pub fn right(x:i32,n:u32)->i32{x.strict_shr(n & 31)}
        #[unsafe(no_mangle)] pub fn mixed(x:i16,y:u16)->i32{(x as i32).strict_add_unsigned(y as u32)}
        #[unsafe(no_mangle)] pub fn smaller(x:i8,y:u8)->i16{(x as i16).strict_sub_unsigned(y as u16)}
        #[unsafe(no_mangle)] pub fn offset(x:i8)->usize{128usize.strict_add_signed(x as isize)}
        #[unsafe(no_mangle)] pub fn below(x:i8)->u16{128u16.strict_sub_signed(x as i16)}
        #[unsafe(no_mangle)] pub fn attempt(x:u32,y:i32)->u32{x.checked_add_signed(y).unwrap_or(71)}
        #[unsafe(no_mangle)] pub fn failed(x:i16,y:u16)->bool{x.overflowing_sub_unsigned(y).1}
        #[unsafe(no_mangle)] pub fn cube(x:i8)->i32{(x as i32).strict_pow(3)}
        #[unsafe(no_mangle)] pub fn square(x:u8)->u16{(x as u16).strict_pow(2)}
        #[unsafe(no_mangle)] pub fn parity(x:u32)->i32{(!0i32).strict_pow(x & 7 | 64)}
        #[unsafe(no_mangle)] pub fn high(x:u8)->u8{x.checked_pow(3).unwrap_or(89)}
        #[unsafe(no_mangle)] pub fn zero(x:u32)->u32{x.strict_pow(0)}
        #[unsafe(no_mangle)] pub fn limit()->i8{const MIN:i8=(-2i8).strict_pow(7); MIN}
        #[unsafe(no_mangle)] pub fn wide(x:u64)->u64{(x as u128).strict_add(1).strict_shr(1) as u64}
        #[unsafe(no_mangle)] pub fn signed(x:i64)->i64{(x as i128).strict_abs().strict_div(2) as i64}
        #[unsafe(no_mangle)] pub fn once(mut x:u8)->u32{(x as u32).strict_sub({x=0; x as u32})}
    "#;
    for checks in [false, true] {
        let Some(image) = compile("strict", src, "thumbv7em-none-eabi", checks) else {
            return;
        };
        let r = if checks {
            checked(&image, src)
        } else {
            check(&image, src)
        };
        assert!(
            r.funcs
                .iter()
                .all(|f| f.assumes.iter().all(|a| !a.contains("overflow-checks=off")))
        );
        proved(r, src);
        for (name, old, new) in [
            ("plus", "strict_add(1)", "strict_add(0)"),
            ("minus", "strict_sub(x,1)", "strict_sub(x,0)"),
            ("rem", "strict_rem(8)", "strict_rem_euclid(8)"),
            ("right", "31", "15"),
            ("mixed", "strict_add_unsigned", "strict_sub_unsigned"),
            ("offset", "strict_add_signed", "strict_sub_signed"),
            ("attempt", "unwrap_or(71)", "unwrap_or(70)"),
            ("failed", "overflowing_sub_unsigned", "overflowing_add_unsigned"),
            ("cube", "strict_pow(3)", "strict_pow(2)"),
            ("parity", "x & 7 | 64", "x & 6 | 64"),
            ("high", "unwrap_or(89)", "unwrap_or(90)"),
            ("limit", "strict_pow(7)", "strict_pow(6)"),
            ("wide", "strict_shr(1)", "strict_shr(2)"),
        ] {
            changed_function_mismatches(&image, src, name, old, new);
        }
    }
}

#[test]
fn strict_methods_always_check_overflow() {
    let identity = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for body in [
        "x.strict_add(1)",
        "x.strict_sub(1)",
        "(x as i64).strict_mul(i64::MAX)",
        "x.strict_div(0)",
        "x.strict_rem_euclid(0)",
        "(x as i32).strict_div_euclid(-1)",
        "(x as i32).strict_rem(-1)",
        "x.strict_add_signed(-1)",
        "x.strict_sub_signed(i32::MIN)",
        "i32::MAX.strict_add_unsigned(x)",
        "i32::MIN.strict_sub_unsigned(x)",
        "x.strict_pow(2)",
        "(-2i8).strict_pow(x)",
        "2u64.strict_pow(u32::MAX)",
        "x.strict_neg()",
        "(x as i32).strict_abs()",
        "x.strict_shl(x)",
        "(x as u8).strict_shr(8)",
        "u128::MAX.strict_add(x as u128)",
        "i128::MIN.strict_abs()",
        "i128::MIN.strict_div(-1)",
        "(x as i128).strict_shl(x)",
    ] {
        let src = format!("#[no_mangle] fn f(x:u32)->u32{{let _={body}; x}}");
        for r in [check(&identity, &src), checked(&identity, &src)] {
            assert!(
                matches!(&r.funcs[0].status, Status::Unsupported(why)
                    if why.contains("panic") || why.contains("strict_") && why.contains("may overflow")
                        && !why.contains("overflow checks enabled")),
                "{body}: {:?}",
                r.funcs[0]
            );
        }
    }
}

#[test]
fn rustc_strict_integer_abort_paths() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn plus(x:u32,y:u32)->u32{x.strict_add(y)}
        #[unsafe(no_mangle)] pub fn minus(x:i32,y:i32)->i32{x.strict_sub(y)}
        #[unsafe(no_mangle)] pub fn times(x:i8,y:i8)->i8{x.strict_mul(y)}
        #[unsafe(no_mangle)] pub fn add_s(x:u32,y:i32)->u32{x.strict_add_signed(y)}
        #[unsafe(no_mangle)] pub fn sub_s(x:u32,y:i32)->u32{x.strict_sub_signed(y)}
        #[unsafe(no_mangle)] pub fn add_u(x:i32,y:u32)->i32{x.strict_add_unsigned(y)}
        #[unsafe(no_mangle)] pub fn sub_u(x:i32,y:u32)->i32{x.strict_sub_unsigned(y)}
        #[unsafe(no_mangle)] pub fn power(x:u8)->u8{x.strict_pow(3)}
        #[unsafe(no_mangle)] pub fn quotient(x:i32)->i32{x.strict_div(-1)}
        #[unsafe(no_mangle)] pub fn rem(x:i32)->i32{x.strict_rem(-1)}
        #[unsafe(no_mangle)] pub fn neg(x:i32)->i32{x.strict_neg()}
        #[unsafe(no_mangle)] pub fn mag(x:i64)->i64{x.strict_abs()}
        #[unsafe(no_mangle)] pub fn left(x:u32,n:u32)->u32{x.strict_shl(n)}
        #[unsafe(no_mangle)] pub fn right(x:i32,n:u32)->i32{x.strict_shr(n)}
    "#;
    let Some(image) = compile("strict-abort", src, "thumbv7em-none-eabi", false) else {
        return;
    };
    let mut opts = Options::default();
    opts.rust_panic_abort = true;
    let p = cverif::rust::parse_text("numbers.rs", src).unwrap();
    let r = verify(&p, &image, &opts);
    assert!(
        r.funcs
            .iter()
            .all(|f| f.assumes.iter().any(|a| a.contains("panic=abort"))),
        "{:?}",
        r.funcs
    );
    proved(r, src);
    let changed = src
        .replace("x.strict_add(y)", "x.wrapping_add(y)")
        .replace("x.strict_shl(n)", "x.wrapping_shl(n)");
    let Some(other) = compile("strict-wrapped", &changed, "thumbv7em-none-eabi", false) else {
        return;
    };
    opts.only = vec!["plus".into(), "left".into()];
    let r = verify(&p, &other, &opts);
    assert_eq!(r.funcs.len(), 2);
    for f in r.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn rustc_checked_and_overflowing_methods() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn checked(x:u32,y:u32) -> u32 { x.checked_add(y).unwrap_or(3) }
        #[unsafe(no_mangle)] pub extern "C" fn minus(x:i32,y:i32) -> bool { x.checked_sub(y).is_none() }
        #[unsafe(no_mangle)] pub extern "C" fn signed(x:i8,y:i8) -> i8 { x.checked_mul(y).unwrap_or_default() }
        #[unsafe(no_mangle)] pub extern "C" fn left(x:u32,y:u32) -> u32 { x.checked_shl(y).unwrap_or(1) }
        #[unsafe(no_mangle)] pub extern "C" fn right(x:i32,y:u32) -> i32 { x.checked_shr(y).unwrap_or(-1) }
        #[unsafe(no_mangle)] pub extern "C" fn div(x:u32,y:u32) -> u32 { x.checked_div(y).unwrap_or(79) }
        #[unsafe(no_mangle)] pub extern "C" fn rem(x:i32,y:i32) -> i32 { x.checked_rem(y).unwrap_or(19) }
        #[unsafe(no_mangle)] pub extern "C" fn unsigned(x:u32) -> bool { x.checked_neg().is_some() }
        #[unsafe(no_mangle)] pub extern "C" fn absolute(x:i32) -> i32 { x.checked_abs().unwrap_or(27) }
        #[unsafe(no_mangle)] pub extern "C" fn overflow(x:i32,y:i32) -> bool { x.overflowing_add(y).1 }
        #[unsafe(no_mangle)] pub extern "C" fn narrow(x:u8,y:u8) -> u8 { x.overflowing_mul(y).0 }
        #[unsafe(no_mangle)] pub extern "C" fn shift(x:i32,y:u32) -> i32 { let (v, bad) = x.overflowing_shr(y); if bad { 6 } else { v } }
        #[unsafe(no_mangle)] pub extern "C" fn tuple(x:i32) -> i32 { let p = x.overflowing_neg(); if p.1 { -1 } else { p.0 } }
        #[unsafe(no_mangle)] pub extern "C" fn option(x:u32,y:u32) -> u32 { let v = x.checked_add(y); if v.is_some() { v.unwrap() } else { 33 } }
        #[unsafe(no_mangle)] pub extern "C" fn wrap(x:i32) -> i32 { x.wrapping_div(-1) }
        #[unsafe(no_mangle)] pub extern "C" fn report(x:i32) -> bool { x.overflowing_div(-1).1 }
        #[unsafe(no_mangle)] pub extern "C" fn reportrem(x:i32) -> i32 { x.overflowing_rem(-1).0 }
        #[unsafe(no_mangle)] pub extern "C" fn abs_overflow(x:i32) -> bool { x.overflowing_abs().1 }
        fn bump(x: &mut u32) -> u32 { *x = (*x).wrapping_add(1); *x }
        #[unsafe(no_mangle)] pub extern "C" fn once(mut x:u32) -> u32 { let (a,b) = bump(&mut x).overflowing_add(1); if b { 0 } else { a ^ x } }
        #[unsafe(no_mangle)] pub extern "C" fn checked_once(mut x:u32) -> u32 { let v = 1u32.checked_sub(bump(&mut x)); v.unwrap_or(x) }
        #[unsafe(no_mangle)] pub extern "C" fn eager(mut x:u32) -> u32 { let y = 5u32.checked_add(0).unwrap_or(bump(&mut x)); x ^ y }
    "#;
    let Some(image) = compile("pairs", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
    let wrong = checked(&image, &src.replace(".unwrap_or(3)", ".unwrap_or(0)"));
    let case = wrong.funcs.iter().find(|f| f.name == "checked").unwrap();
    assert!(matches!(case.status, Status::Mismatch(_)), "{case:?}");
}

#[test]
fn methods_preserve_panic_paths_and_none() {
    let identity = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for body in [
        "x.checked_add(y).unwrap()",
        "x.checked_div(y).unwrap()",
        "x.overflowing_div(y).0",
        "x.overflowing_rem(y).1 as u32",
        "x.wrapping_div(y)",
        "x.wrapping_rem(y)",
        // unwrap_or eagerly evaluates the fallback even for Some.
        "x.checked_add(0).unwrap_or(1 / y)",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(x:u32,y:u32) -> u32 {{ {body} }}"#);
        let r = check(&identity, &src);
        assert!(
            matches!(&r.funcs[0].status, Status::Unsupported(why) if why.contains("panic")),
            "{body}: {:?}",
            r.funcs[0]
        );
    }
    let zero = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for method in [
        "x.checked_div(0)",
        "x.checked_rem(0)",
        "x.checked_shl(32)",
        "x.checked_neg()",
        "x.checked_abs()",
        "x.checked_div(-1)",
        "x.checked_rem(-1)",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(x:i32) -> bool {{ {method}.is_none() }}"#);
        let r = check(&zero, &src);
        assert!(
            matches!(&r.funcs[0].status, Status::Mismatch(_)),
            "{method}: {:?}",
            r.funcs[0]
        );
    }
}

#[test]
fn rustc_option_patterns() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn yes(x:u32,y:u32) -> u32 { if let Some(n) = x.checked_add(y) { n } else { x } }
        #[unsafe(no_mangle)] pub extern "C" fn no(x:i32) -> i32 { if let None = x.checked_neg() { 87 } else { -x } }
        #[unsafe(no_mangle)] pub extern "C" fn shadow(x:u32,y:u32) -> u32 { let z = if let Some(x) = x.checked_sub(y) { x } else { y }; x ^ z }
        #[unsafe(no_mangle)] pub extern "C" fn guard(x:u32) -> u32 { if let Some(_) = x.checked_add(1) { return x + 1; } x }
        #[unsafe(no_mangle)] pub extern "C" fn sweep(x:u32) -> u32 { let mut y = x & 3; while let Some(z) = y.checked_sub(1) { y = z; } y }
        #[unsafe(no_mangle)] pub extern "C" fn matched(x:u32,y:u32) -> u32 { match x.checked_add(y) { Some(v) => v, None => y } }
        #[unsafe(no_mangle)] pub extern "C" fn reverse(x:i32,y:i32) -> i32 { match x.checked_div(y) { None => 13, Some(v) => v, } }
        #[unsafe(no_mangle)] pub extern "C" fn ignored(x:i32) -> bool { match x.checked_abs() { Some(_) => true, _ => false } }
        #[unsafe(no_mangle)] pub extern "C" fn guarded(x:u32) -> u32 {
            match x.checked_sub(1) {
                Some(n) if n != 0 && 100 / n > 2 => n,
                Some(_) => x,
                None => 12,
            }
        }
        #[unsafe(no_mangle)] pub extern "C" fn nested(x:u32) -> u32 {
            let y:u32 = match x.checked_add(1) { None => 18, _ => 32 };
            x ^ y
        }
    "#;
    let Some(image) = compile("patterns", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
}

#[test]
fn integer_option_patterns_check_named_constants() {
    // A constant is a refutable pattern, not a new binding.
    let src = r#"const ZERO: u32 = 0;
        #[no_mangle] pub extern "C" fn f(x:u32) -> u32 {
            if let Some(ZERO) = x.checked_add(0) { x } else { 21 }
        }"#;
    let identity = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let r = check(&identity, src);
    assert!(matches!(r.funcs[0].status, Status::Mismatch(_)), "{:?}", r.funcs[0]);
    assert_eq!(
        check(&identity, &src.replace("{ x } else { 21 }", "{ 0 } else { x }")).funcs[0].status,
        Status::Proved
    );
    let unknown = src.replace("const ZERO: u32 = 0;", "use unknown::ZERO;");
    let r = check(&identity, &unknown);
    assert!(matches!(r.funcs[0].status, Status::Unsupported(_)), "{:?}", r.funcs[0]);
}

#[test]
fn rustc_option_constructors() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn maybe(x:u32) -> u32 { let v:Option<u32> = if x != 0 { Some(81) } else { None }; v.unwrap_or(x) }
        #[unsafe(no_mangle)] pub extern "C" fn choose(x:i32) -> i32 { let opt = if x < 0 { None } else { Some(x) }; opt.unwrap_or(99) }
        #[unsafe(no_mangle)] pub extern "C" fn assign(x:u32) -> u32 { let mut opt:Option<u32> = None; if x < 20 { opt = Some(x + 7); } opt.unwrap_or(44) }
        #[unsafe(no_mangle)] pub extern "C" fn either(x:u32) -> bool { let opt:Option<u32> = x.checked_sub(1); opt.is_some() }
        #[unsafe(no_mangle)] pub extern "C" fn widen(x:u32) -> u64 { let v:Option<u64> = Some(1000); if x == 0 { v.unwrap() } else { 0 } }
        #[unsafe(no_mangle)] pub extern "C" fn reference(x:&u32) -> u32 {
            let v:Option<&u32> = Some(x);
            *v.unwrap()
        }
        #[unsafe(no_mangle)] pub extern "C" fn bit(x:bool) -> bool { let v:Option<bool> = Some(x); v.unwrap_or_default() }
        #[unsafe(no_mangle)] pub extern "C" fn fp(x:bool) -> u32 {
            let v:Option<f32> = if x { Some(1.25) } else { None };
            v.unwrap_or_default().to_bits()
        }
    "#;
    let Some(image) = compile("constructors", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
}

#[test]
fn option_prelude_names_may_be_shadowed() {
    let identity = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for item in [
        "struct Option<T>(T);",
        "use crate::other::Option;",
        "use crate::other::constructor as Some;",
        "type r#Some<T> = T;",
        "macro_rules! shadow { () => { struct Some<T>(T); } } shadow!();",
    ] {
        let src = format!(
            r#"{item} #[no_mangle] pub extern "C" fn f(x:u32) -> u32 {{
            let v:Option<u32> = Some(x); v.unwrap()
        }}"#
        );
        let Ok(prog) = cverif::rust::parse_text("numbers.rs", &src) else {
            // Raw identifiers can also be rejected at the item boundary.
            assert!(item.contains("r#Some"), "{item}");
            continue;
        };
        let r = verify(&prog, &identity, &Options::default());
        assert!(
            matches!(r.funcs[0].status, Status::Unsupported(_)),
            "{item}: {:?}",
            r.funcs[0]
        );
    }
    // A declaration with a parsed body keeps the meaning of that body.
    let src = r#"fn Some(x:u32) -> u32 { x.wrapping_add(1) }
        #[no_mangle] pub extern "C" fn f(x:u32) -> u32 { Some(x) }"#;
    let r = check(&identity, src);
    assert!(matches!(r.funcs[0].status, Status::Mismatch(_)), "{:?}", r.funcs[0]);
}

#[test]
fn rustc_infers_local_number_types() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn neutral(x:u32) -> u32 { let z = 0; x + z }
        #[unsafe(no_mangle)] pub extern "C" fn untyped() -> u64 { let n = 1; n << 47 }
        #[unsafe(no_mangle)] pub extern "C" fn signed() -> i8 { let n = -128; n }
        #[unsafe(no_mangle)] pub extern "C" fn chain(x:u16) -> u16 { let one = 1; let two = one + one; x ^ two }
        #[unsafe(no_mangle)] pub extern "C" fn typed(x:u8) -> i32 { let n = 13; let y:i32 = n; y * (x as i32) }
        #[unsafe(no_mangle)] pub extern "C" fn shifts() -> u64 { let mut n = 3; n <<= 35; n }
        #[unsafe(no_mangle)] pub extern "C" fn late() -> u8 { let mut n = 3; n += 4; n }
        #[unsafe(no_mangle)] pub extern "C" fn update(x:u16) -> u16 { let mut n = 0; n += x; n }
        #[unsafe(no_mangle)] pub extern "C" fn branch(x:u32, y:bool) -> u32 { let mut n = 0; if y { n = x; } n }
        #[unsafe(no_mangle)] pub extern "C" fn mutate(x:u32) -> u32 { let mut n = 0; for i in 0u32..3 { n ^= i; } n ^ x }
        #[unsafe(no_mangle)] pub extern "C" fn decimal(x:f32) -> f32 { let a = 1.5; let b = 2.25; x * a + b }
        #[unsafe(no_mangle)] pub extern "C" fn mixed(x:u16) -> u32 { let mut n = 1; n += 1; n + (x as u32) }
        #[unsafe(no_mangle)] pub extern "C" fn masked(x:u8) -> u8 { let mask = 255; x & mask }
    "#;
    let Some(image) = compile("local_types", src, "thumbv7em-none-eabihf", true) else {
        return;
    };
    proved(checked(&image, src), src);
}

#[test]
fn inferred_locals_use_their_final_width() {
    let zero = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let src = r#"#[no_mangle] pub extern "C" fn f() -> u8 { let mut n = 255; n += 1; n }"#;
    assert_eq!(check(&zero, src).funcs[0].status, Status::Proved);
    assert!(matches!(&checked(&zero,src).funcs[0].status, Status::Unsupported(why) if why.contains("overflow")));
    let wide = src.replace("u8", "u32");
    assert!(matches!(&checked(&zero, &wide).funcs[0].status, Status::Mismatch(_)));

    for body in [
        "let z = 1; let a:u16 = z; z + x",
        "let z = 1.25; z + x",
        "let z = 1; let _ = &z; x",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(x:u32) -> u32 {{ {body} }}"#);
        let r = check(&zero, &src);
        assert!(
            matches!(r.funcs[0].status, Status::Unsupported(_)),
            "{body}: {:?}",
            r.funcs[0]
        );
    }
}

#[test]
fn rustc_unsuffixed_ranges_and_conditions() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn count() -> u32 { let mut n = 0; for i in 0..4 { n += i; } n }
        #[unsafe(no_mangle)] pub extern "C" fn indices(a:&[u8;4]) -> u32 { let mut n = 0; for i in 0..4 { n += a[i] as u32; } n }
        #[unsafe(no_mangle)] pub extern "C" fn testing(a:&[u8;4]) -> u32 { let mut n = 0; let mut i = 0; while i < 4 { n += a[i] as u32; i += 1; } n }
        #[unsafe(no_mangle)] pub extern "C" fn reversed(a:&[u8;4]) -> u32 { let mut n = 0; let mut i = 4; while i > 0 { i -= 1; n += a[i] as u32; } n }
        #[unsafe(no_mangle)] pub extern "C" fn index(a:&[u8;4]) -> u32 { let mut n = 0; let upper = 4; for i in 0..upper { n += a[i] as u32; } n ^ 3 }
        #[unsafe(no_mangle)] pub extern "C" fn negative() -> i32 { let mut y = 0; for i in -2..4 { y += i; } y }
        #[unsafe(no_mangle)] pub extern "C" fn branch(x:bool) -> u8 { let mut a = 3; if x && a != 0 { a = 5; } a }
        #[unsafe(no_mangle)] pub extern "C" fn safe(x:u8) -> u8 { let mut n = 0; if x != 0 { n = 8; } if n > 2 { n + x / n } else { x } }
    "#;
    let Some(image) = compile("unsuffixed", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
}

#[test]
fn inferred_comparison_uses_the_later_constraint() {
    let zero = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let src = r#"#[no_mangle] pub extern "C" fn f() -> u8 {
        let n = 255;
        if n + 1 == 0 { return 0; }
        n
    }"#;
    assert_eq!(check(&zero, src).funcs[0].status, Status::Proved);
    let r = checked(&zero, src);
    assert!(
        matches!(&r.funcs[0].status, Status::Unsupported(why) if why.contains("overflow")),
        "{:?}",
        r.funcs[0]
    );
    let r = checked(&zero, &src.replace("u8", "u16"));
    assert!(matches!(r.funcs[0].status, Status::Mismatch(_)), "{:?}", r.funcs[0]);
}

#[test]
fn rustc_inclusive_ranges() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn max(x:u8) -> u8 {
            let mut y = x;
            for i in 253u8..=u8::MAX {
                y ^= i;
                if i == u8::MAX { continue; }
                y ^= 32;
            }
            y
        }
        #[unsafe(no_mangle)] pub extern "C" fn signed(x:i32) -> i32 {
            let mut y = x;
            for i in (i32::MAX-1)..=i32::MAX { y ^= i; }
            y
        }
        #[unsafe(no_mangle)] pub extern "C" fn once(x:u64) -> u64 {
            let mut y = x;
            for i in u64::MAX..=u64::MAX { y ^= i; continue; }
            y
        }
        #[unsafe(no_mangle)] pub extern "C" fn empty(x:u32) -> u32 {
            let mut y = x;
            for i in 5..=2 { y ^= i; }
            y
        }
        #[unsafe(no_mangle)] pub extern "C" fn indices(a:&[u8;4]) -> u32 {
            let mut n = 0;
            for i in 0..=3 { n += a[i] as u32; }
            n
        }
        #[unsafe(no_mangle)] pub extern "C" fn dynamic(x:u32) -> u32 {
            let mut v = 0;
            for i in 1..=(x & 3) { v ^= i; }
            v
        }
        #[unsafe(no_mangle)] pub extern "C" fn endpoint(x:u32) -> u32 {
            let mut n = 4;
            let mut v = x;
            for i in 2..=n { v ^= i; n = 0; }
            v ^ n
        }
    "#;
    let Some(image) = compile("inclusive", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
    let r = checked(&image, &src.replace("u64::MAX..=u64::MAX", "u64::MAX..u64::MAX"));
    let once = r.funcs.iter().find(|f| f.name == "once").unwrap();
    assert!(matches!(once.status, Status::Mismatch(_)), "{once:?}");
}

#[test]
fn rustc_unicode_scalar_values() {
    let src = r#"#![no_std]
        const CRAB: char = '\u{1_f980_}';
        #[unsafe(no_mangle)] pub extern "C" fn byte(c:u8) -> char { c as char }
        #[unsafe(no_mangle)] pub extern "C" fn narrow(c:char) -> i8 { c as i8 }
        #[unsafe(no_mangle)] pub extern "C" fn wide(c:char) -> u64 { c as u64 }
        #[unsafe(no_mangle)] pub extern "C" fn classify(c:char) -> u32 {
            match c { '\n' | '\r' | '\t' => 1, '\0' => 2, 'a'..='\x7a' => 3, '\'' | '\\' | '\"' => 4, _ => 0 }
        }
        #[unsafe(no_mangle)] pub extern "C" fn crab() -> bool { CRAB == '🦀' }
        #[unsafe(no_mangle)] pub extern "C" fn max() -> char { char::MAX }
        #[unsafe(no_mangle)] pub extern "C" fn decode(n:u32) -> char { char::from_u32(n).unwrap_or(char::REPLACEMENT_CHARACTER) }
        #[unsafe(no_mangle)] pub extern "C" fn scalar(n:u32) -> bool { char::from_u32(n).is_some() }
        #[unsafe(no_mangle)] pub extern "C" fn crosses_gap() -> u32 {
            let mut sum = 0u32;
            for c in '\u{d7fe}'..='\u{e001}' { sum = sum.wrapping_add(c as u32); }
            sum
        }
        #[unsafe(no_mangle)] pub extern "C" fn at_max() -> u32 {
            let mut sum = 0u32;
            for c in '\u{10fffe}'..=char::MAX { sum = sum.wrapping_add(c as u32); }
            sum
        }
    "#;
    let Some(image) = compile("unicode", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
    let r = checked(&image, &src.replace("char::REPLACEMENT_CHARACTER", "'?'"));
    let f = r.funcs.iter().find(|f| f.name == "decode").unwrap();
    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
}

#[test]
fn char_restrictions_do_not_apply_to_u32_or_c_unsigned() {
    let zero = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for n in [0, 0xd7ff, 0xd800, 0xdfff, 0xe000, 0x10ffff, 0x110000, u32::MAX] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(x:char) -> u32 {{ (x as u32 == {n}u32) as u32 }}"#);
        let f = check(&zero, &src).funcs.remove(0);
        if char::from_u32(n).is_none() {
            assert_eq!(f.status, Status::Proved);
        } else {
            assert!(matches!(f.status, Status::Mismatch(_)), "{n:#x}: {f:?}");
        }
        assert!(f.assumes.iter().any(|a| a.contains("Unicode scalar")));
        let all = src.replace("x:char", "x:u32");
        let plain = format!("unsigned f(unsigned x) {{ return x == {n}u; }}");
        let c = cverif::c::parse_text("unsigned.c", &plain, &Default::default()).unwrap();
        for r in [check(&zero, &all), verify(&c, &zero, &Default::default())] {
            assert!(
                matches!(r.funcs[0].status, Status::Mismatch(_)),
                "{n:#x}: {:?}",
                r.funcs[0]
            );
            assert!(!r.funcs[0].assumes.iter().any(|a| a.contains("Unicode scalar")));
        }
    }
    let src = r#"#[no_mangle] pub extern "C" fn f(x:u32) -> u32 {
        let c: Option<char> = char::from_u32(x);
        if let Some(ch) = c { 0 } else { 1 }
    }"#;
    assert!(matches!(check(&zero, src).funcs[0].status, Status::Mismatch(_)));
}

#[test]
fn invalid_characters_and_conversions_are_rejected() {
    let zero = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for value in [
        r"'\u{d800}'",
        r"'\u{110000}'",
        r"'\u{0000000}'",
        r"'\u{_1}'",
        r"'\x80'",
        "'A'u32",
        "x as char",
        "'a' + 'b'",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(x:u32) -> char {{ {value} }}"#);
        assert!(
            matches!(check(&zero, &src).funcs[0].status, Status::Unsupported(_)),
            "{src}"
        );
    }
}

#[test]
fn rustc_ascii_and_utf_lengths() {
    let mut src = String::from(
        r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn utf8(c:char)->usize { c.len_utf8() }
        #[unsafe(no_mangle)] pub extern "C" fn utf16(c:char)->usize { c.len_utf16() }
        #[unsafe(no_mangle)] pub extern "C" fn control(c:char)->bool { c.is_control() }
        #[unsafe(no_mangle)] pub extern "C" fn borrowed(c:&char)->bool { c.eq_ignore_ascii_case(&'Q') }
        #[unsafe(no_mangle)] pub extern "C" fn compare(c:&u8,d:&u8)->bool { c.eq_ignore_ascii_case(d) }
    "#,
    );
    for ty in ["char", "u8"] {
        for name in [
            "is_ascii",
            "is_ascii_lowercase",
            "is_ascii_uppercase",
            "is_ascii_alphabetic",
            "is_ascii_alphanumeric",
            "is_ascii_digit",
            "is_ascii_hexdigit",
            "is_ascii_control",
            "is_ascii_whitespace",
            "is_ascii_graphic",
            "is_ascii_punctuation",
            "to_ascii_lowercase",
            "to_ascii_uppercase",
        ] {
            let ret = if name.starts_with("is_") { "bool" } else { ty };
            src.push_str(&format!(
                r#"#[unsafe(no_mangle)] pub extern "C" fn {ty}_{name}(x:{ty})->{ret} {{ x.{name}() }}"#
            ));
        }
        src.push_str(&format!(
            r#"#[unsafe(no_mangle)] pub extern "C" fn {ty}_eq(x:{ty},y:{ty})->bool {{x.eq_ignore_ascii_case(&y)}}"#
        ));
    }
    let Some(image) = compile("ascii", &src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, &src), &src);
    let r = checked(&image, &src.replace("x.is_ascii_lowercase()", "x.is_ascii_uppercase()"));
    for f in r.funcs.iter().filter(|f| f.name.ends_with("is_ascii_lowercase")) {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn a_trait_can_win_over_an_ascii_method_taking_a_reference() {
    let src = r#"trait Other { fn is_ascii(self) -> bool; }
        impl Other for char { fn is_ascii(self) -> bool { false } }
        #[no_mangle] pub extern "C" fn f(x:char) -> bool { x.is_ascii() }"#;
    let zero = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let f = check(&zero, src).funcs.remove(0);
    assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
}

#[test]
fn rustc_unicode_whitespace_table() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn whitespace(c:char)->bool { c.is_whitespace() }
    "#;
    let target = "thumbv7em-none-eabi";
    let Some(image) = compile("whitespace", src, target, true) else {
        return;
    };
    if image
        .externals
        .values()
        .any(|n| n.contains("white_space14WHITESPACE_MAP"))
    {
        let f = checked(&image, src).funcs.remove(0);
        assert!(
            matches!(&f.status, Status::Unsupported(why) if why.contains("Unicode whitespace table")),
            "{f:?}"
        );
    }
    if Command::new("arm-none-eabi-ld").arg("--version").output().is_err() {
        return;
    }
    let core = target_rlib(target, "libcore-");
    let dir = output_dir("whitespace", target);
    let image = dir.join("whitespace.elf");
    let result = Command::new("arm-none-eabi-ld")
        .args(["--gc-sections", "--entry=whitespace", "-Ttext=0x08000000"])
        .arg(dir.join("numbers.o"))
        .arg(core)
        .arg("-o")
        .arg(&image)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let image = Image::from_elf(&std::fs::read(image).unwrap()).unwrap();
    proved(checked(&image, src), src);
}

#[test]
fn rustc_digit_conversions() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn hex(x:char)->u32 { x.to_digit(16).unwrap_or(37) }
        #[unsafe(no_mangle)] pub extern "C" fn digit(x:char)->bool { x.is_digit(36) }
        #[unsafe(no_mangle)] pub extern "C" fn print(x:u32)->char { char::from_digit(x,16).unwrap_or('?') }
        #[unsafe(no_mangle)] pub extern "C" fn guarded(x:char,r:u32)->u32 {
            if r>=2 && r<=36 { x.to_digit(r).unwrap_or(99) } else { 100 }
        }
        #[unsafe(no_mangle)] pub extern "C" fn low(x:u32,r:u32)->char {
            if r<=36 { char::from_digit(x,r).unwrap_or('$') } else { '!' }
        }
    "#;
    let Some(image) = compile("digits", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
    let r = checked(&image, &src.replace("to_digit(16)", "to_digit(15)"));
    let f = r.funcs.iter().find(|f| f.name == "hex").unwrap();
    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
}

#[test]
fn invalid_radix_panics_are_not_excluded() {
    let zero = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for body in [
        "x.is_digit(r)",
        "x.to_digit(37).is_some()",
        "x.is_digit(1)",
        "if r <= 36 { x.to_digit(r).is_none() } else { false }",
        "char::from_digit(x as u32, r).is_some()",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(x:char,r:u32)->bool {{ {body} }}"#);
        let f = checked(&zero, &src).funcs.remove(0);
        assert!(
            matches!(&f.status, Status::Unsupported(why) if why.contains("radix")),
            "{body}: {f:?}"
        );
    }
}

#[test]
fn rustc_local_wide_integers() {
    let src = r#"#![no_std]
        type Pair = u128;
        #[unsafe(no_mangle)] pub extern "C" fn mask(x:u64) -> u64 {
            let y: Pair = 0x1111_2222_3333_4444_aaaa_bbbb_cccc_dddd;
            ((x as u128) & y) as u64
        }
        #[unsafe(no_mangle)] pub extern "C" fn less(x:i64, y:u64) -> bool { (x as i128) < y as i128 }
        #[unsafe(no_mangle)] pub extern "C" fn unsigned(x:i32,y:u64) -> bool { (x as u128) <= y as u128 }
        #[unsafe(no_mangle)] pub extern "C" fn masked(x:i32) -> bool {
            (x as i128 as u128 | 0xffff_ffffu128) == u128::MAX
        }
        #[unsafe(no_mangle)] pub extern "C" fn sign(x:i32) -> bool {
            (x as u128 & 0x8000_0000_0000_0000_0000_0000_0000_0000u128) != 0
        }
        #[unsafe(no_mangle)] pub extern "C" fn test(x:u64,y:u64) -> u32 {
            let v = !((x as i128) ^ y as i128); v as u32
        }
        #[unsafe(no_mangle)] pub extern "C" fn range(x:i32) -> bool {
            let a = x as i128; a > i128::MIN && a <= i128::MAX
        }
        #[unsafe(no_mangle)] pub extern "C" fn order(x:i32) -> u32 {
            let mut n = x as u128; let a = n ^ {n=11; n}; a as u32
        }
        #[unsafe(no_mangle)] pub extern "C" fn compound(x:i32) -> u32 {
            let mut n = x as u128; n ^= 11; n as u32
        }
    "#;
    let Some(image) = compile("wide", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
    for (name, old, replacement) in [
        ("sign", "0x8000_0000", "0x0000_0000"),
        ("mask", "cccc_dddd", "cccc_dddc"),
        ("less", "(x as i128) <", "(x as i128) <="),
    ] {
        let r = checked(&image, &src.replace(old, replacement));
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn wide_layouts_and_conversions_fail_closed() {
    for decl in [
        "fn f(x:u128)->u64{x as u64}",
        "fn f(x:u64)->i128{x as i128}",
        "fn f(x:*const u128)->u64{unsafe{x.read_volatile() as u64}}",
        "fn f(x:*mut i128){unsafe{core::ptr::write_volatile(x,0i128)}}",
        "fn f(x:*const u128)->u64{unsafe{core::ptr::read_unaligned::<i128>(x) as u64}}",
        "fn f(x:f32)->u64{x as i128 as u64}",
        "fn f(x:i32)->f32{x as i128 as f32}",
    ] {
        let src = format!("#[no_mangle] pub extern \"C\" {decl}");
        let p = cverif::rust::parse_text("wide.rs", &src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{decl}");
    }
}

#[test]
fn rustc_wide_arithmetic_and_shifts() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn add(x:u64,y:u64)->u64{(((x as u128) + y as u128)>>64) as u64}
        #[unsafe(no_mangle)] pub extern "C" fn sub(x:i64,y:u64)->u64{(((x as i128) - y as i128)>>63) as u64}
        #[unsafe(no_mangle)] pub extern "C" fn cross(x:u64,y:u64)->u64{
            let mut n = (x as u128)<<64 | y as u128; n >>= 19; n as u64
        }
        #[unsafe(no_mangle)] pub extern "C" fn sign(x:i64)->i64{(-((x as i128)<<62)>>61) as i64}
        #[unsafe(no_mangle)] pub extern "C" fn left(x:u32,y:u32)->u32{((x as u128).wrapping_shl(y)>>64) as u32}
        #[unsafe(no_mangle)] pub extern "C" fn right(x:i32,y:u32)->i32{((x as i128)<<64).wrapping_shr(y) as i32}
        #[unsafe(no_mangle)] pub extern "C" fn neg(x:i32)->i32{(x as i128).wrapping_neg() as i32}
        #[unsafe(no_mangle)] pub extern "C" fn min()->i64{
            let v:i128 = -170141183460469231731687303715884105728; (v>>64) as i64
        }
        #[unsafe(no_mangle)] pub extern "C" fn addwrap(x:i64)->u64{
            (i128::MAX.wrapping_add(x as i128)>>64) as u64
        }
        #[unsafe(no_mangle)] pub extern "C" fn subwrap(x:u64)->u64{
            (0u128.wrapping_sub(x as u128)>>64) as u64
        }
        #[unsafe(no_mangle)] pub extern "C" fn prod(x:u64,y:u64)->u64{
            (((x as u128)*(y as u128))>>64) as u64
        }
        #[unsafe(no_mangle)] pub extern "C" fn prod_i(x:i32,y:i32)->i64{
            (((x as i128)*(y as i128))>>34) as i64
        }
        #[unsafe(no_mangle)] pub extern "C" fn wrap(x:u32)->u32{
            ((x as u128).wrapping_mul(0x10000000000000003)>>64) as u32
        }
    "#;
    let Some(image) = compile("wide-arithmetic", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
    let different = checked(&image, &src.replace("n >>= 19", "n >>= 20"));
    let f = different.funcs.iter().find(|f| f.name == "cross").unwrap();
    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
}

#[test]
fn wide_arithmetic_keeps_panic_inputs() {
    let identity = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for body in [
        "u128::MAX + x as u128",
        "i128::MIN - x as i128",
        "i128::MAX * x as i128",
        "-i128::MIN",
        "(x as i128) >> y",
        "(x as i128) << (y as u128 | (1u128 << 76))",
        "(x as u128) >> -1",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(x:u32, y:u64) -> u32 {{ let _ = {body}; x }}"#);
        let r = checked(&identity, &src);
        assert!(
            matches!(&r.funcs[0].status,Status::Unsupported(why) if why.contains("overflow")),
            "{body}: {:?}",
            r.funcs[0]
        );
        proved(check(&identity, &src), &src);
    }
}

#[test]
fn rustc_wide_integer_methods_and_options() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn checked(x:u32)->u32{u128::MAX.checked_add(x as u128).unwrap_or(7) as u32}
        #[unsafe(no_mangle)] pub extern "C" fn try_neg(x:u64)->u64{
            let a:Option<u128> = (x as u128).checked_neg(); match a {Some(v)=>v as u64, None=>19}
        }
        #[unsafe(no_mangle)] pub extern "C" fn overflow(x:i64)->bool{let (_, f)=i128::MIN.overflowing_sub(x as i128);f}
        #[unsafe(no_mangle)] pub extern "C" fn power(x:u32)->u32{(1u128.checked_shl(x).unwrap_or_default()>>64) as u32}
        #[unsafe(no_mangle)] pub extern "C" fn limit(x:u32)->u64{(u128::MAX-5).saturating_add(x as u128) as u64}
        #[unsafe(no_mangle)] pub extern "C" fn sat(x:i32)->i64{(i128::MAX.saturating_mul(x as i128)>>64) as i64}
        #[unsafe(no_mangle)] pub extern "C" fn absolute(x:i64)->u64{(x as i128).unsigned_abs() as u64}
        #[unsafe(no_mangle)] pub extern "C" fn abs(x:i64)->i64{((x as i128)<<64).saturating_abs() as i64}
        #[unsafe(no_mangle)] pub extern "C" fn shifted(x:i64)->bool{((x as i128)<<64).checked_abs().is_some()}
        #[unsafe(no_mangle)] pub extern "C" fn if_negative(x:i32)->bool{(x as i128).is_negative()}
        #[unsafe(no_mangle)] pub extern "C" fn checked_neg(x:i64)->u64{
            let a=((x as i128)<<64).checked_neg(); if a.is_some() {(a.unwrap()>>64) as u64} else {4}
        }
        #[unsafe(no_mangle)] pub extern "C" fn path(x:u32)->u64{let n:Option<u128> = if x==0 {None} else {Some((x as u128)<<64)}; (n.unwrap_or_default()>>64) as u64}
    "#;
    let Some(image) = compile("wide-methods", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
    for (name, old, replacement) in [
        ("limit", "saturating_add", "wrapping_add"),
        ("checked", "unwrap_or(7)", "unwrap_or(6)"),
        ("overflow", "overflowing_sub", "overflowing_add"),
    ] {
        let p = cverif::rust::parse_text("wide.rs", &src.replace(old, replacement)).unwrap();
        let mut opts = Options::default();
        opts.only.push(name.into());
        let r = verify(&p, &image, &opts);
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn rustc_wide_midpoints_and_absolute_differences() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn unsigned_midpoint(x:u128,y:u128)->u128{x.midpoint(y)}
        #[unsafe(no_mangle)] pub fn signed_midpoint(x:i128,y:i128)->i128{i128::midpoint(x,y)}
        #[unsafe(no_mangle)] pub fn unsigned_difference(x:u128,y:u128)->u128{u128::abs_diff(x,y)}
        #[unsafe(no_mangle)] pub fn signed_difference(x:i128,y:i128)->u128{x.abs_diff(y)}
        #[unsafe(no_mangle)] pub fn rounded(x:i128)->i128{x.midpoint(-1)}
        #[unsafe(no_mangle)] pub fn last(x:i128)->u128{x.abs_diff(i128::MAX)}
        #[unsafe(no_mangle)] pub fn saved(x:u128)->u128{let mut n=x; n.midpoint({n=7; n})}
    "#;
    for overflow in [false, true] {
        let Some(image) = compile("wide_midpoints", src, "thumbv7em-none-eabi", overflow) else {
            return;
        };
        let verify = if overflow { checked } else { check };
        proved(verify(&image, src), src);
        let changed = src
            .replace("x.midpoint(y)", "x.midpoint(x)")
            .replace("i128::midpoint(x,y)", "i128::midpoint(x,x)")
            .replace("u128::abs_diff(x,y)", "u128::abs_diff(y,y)")
            .replace("x.abs_diff(y)", "x.abs_diff(x)")
            .replace("midpoint(-1)", "midpoint(1)")
            .replace("abs_diff(i128::MAX)", "abs_diff(i128::MIN)")
            .replace("n=7", "n=8");
        let result = verify(&image, &changed);
        assert_eq!(result.funcs.len(), 7);
        for f in result.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    }
}

#[test]
fn wide_midpoints_and_absolute_differences_require_matching_operands() {
    for signature in [
        "(x:u128)->u128{x.midpoint()}",
        "(x:i128)->u128{x.abs_diff(1,2)}",
        "(x:i128,y:u128)->i128{x.midpoint(y)}",
        "(x:u128,y:i128)->u128{x.abs_diff(y)}",
        "(x:i128)->i128{x.abs_diff(1)}",
        "(x:u128)->i128{x.midpoint(1)}",
        "(x:i128)->i128{x.wrapping_midpoint(2)}",
        "(x:i128)->u128{x.checked_abs_diff(1)}",
    ] {
        let src = format!("#[no_mangle] pub fn f{signature}");
        let p = cverif::rust::parse_text("numbers.rs", &src).unwrap();
        assert!(
            p.funcs.iter().any(|f| &*f.name == "f" && f.unsupported.is_some()),
            "{signature}"
        );
    }
}

#[test]
fn rustc_wide_bit_methods() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn rot(x:u64,y:u64,n:u32)->u64{(((x as u128)<<64)|y as u128).rotate_left(n) as u64}
        #[unsafe(no_mangle)] pub extern "C" fn ror(x:i32,n:u32)->u32{((x as i128).rotate_right(n)>>64) as u32}
        #[unsafe(no_mangle)] pub extern "C" fn swap(x:u64)->u64{(((x as i128)<<64).swap_bytes()) as u64}
        #[unsafe(no_mangle)] pub extern "C" fn rev(x:u64)->u64{((x as u128).reverse_bits()>>64) as u64}
        #[unsafe(no_mangle)] pub extern "C" fn be(x:u32)->u32{((x as u128).to_le().to_be()>>96) as u32}
        #[unsafe(no_mangle)] pub extern "C" fn lead(x:u64)->u32{(x as u128).leading_zeros()}
        #[unsafe(no_mangle)] pub extern "C" fn trail(x:u64,y:u64)->u32{(((x as u128)<<64)|y as u128).trailing_zeros()}
        #[unsafe(no_mangle)] pub extern "C" fn ones(x:i32)->u32{(x as i128).leading_ones()}
        #[unsafe(no_mangle)] pub extern "C" fn tail(x:i32)->u32{(x as i128).trailing_ones()}
        #[unsafe(no_mangle)] pub extern "C" fn count(x:u32)->u32{(x as u128).count_ones()}
        #[unsafe(no_mangle)] pub extern "C" fn zeros(x:i16)->u32{(x as i128).count_zeros()}
        #[unsafe(no_mangle)] pub extern "C" fn power(x:u32)->bool{((x as u128)<<64).is_power_of_two()}
    "#;
    let Some(image) = compile("wide-bits", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
}

#[test]
fn rustc_wide_division_and_remainder() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub extern "C" fn window(x:u64,y:u64)->u64{((((x as u128)<<64)|y as u128)/(1u128<<37)) as u64}
        #[unsafe(no_mangle)] pub extern "C" fn mask(x:u64)->u64{((x as u128)%(1u128<<42)) as u64}
        #[unsafe(no_mangle)] pub extern "C" fn signed(x:i64)->i64{(((x as i128)<<43)/(1i128<<52)) as i64}
        #[unsafe(no_mangle)] pub extern "C" fn modulus(x:i32)->i32{((x as i128) % -8) as i32}
        #[unsafe(no_mangle)] pub extern "C" fn div_u32(x:u32,y:u32)->u32{if y>0 {((x as u128)/(y as u128)) as u32} else {7}}
        #[unsafe(no_mangle)] pub extern "C" fn rem_u32(x:u32,y:u32)->u32{(x as u128).checked_rem(y as u128).unwrap_or(19) as u32}
        #[unsafe(no_mangle)] pub extern "C" fn wrapping(x:i64)->i64{(((x as i128)<<64).wrapping_div(-1)>>64) as i64}
        #[unsafe(no_mangle)] pub extern "C" fn sat(x:i64)->i64{(((x as i128)<<64).saturating_div(-1)>>64) as i64}
        #[unsafe(no_mangle)] pub extern "C" fn flag(x:i64)->bool{((x as i128)<<64).overflowing_rem(-1).1}
        #[unsafe(no_mangle)] pub extern "C" fn huge(x:u64,y:u64)->u32{
            let v=((x as u128)<<64)|y as u128;
            (v/0x8000_0000_0000_0000_0000_0000_0000_0005u128) as u32
        }
        #[unsafe(no_mangle)] pub extern "C" fn huge_rem(x:u64,y:u64)->u64{
            let v=((x as u128)<<64)|y as u128;
            (v%0x8000_0000_0000_0000_0000_0000_0000_0005u128) as u64
        }
        #[unsafe(no_mangle)] pub extern "C" fn third(x:u32)->u32{((x as u128)/3) as u32}
    "#;
    let Some(image) = compile("wide-div", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
    let p = cverif::rust::parse_text("wide.rs", &src.replace("0000_0005u128", "0000_0006u128")).unwrap();
    let mut opts = Options::default();
    opts.only.push("huge".into());
    let r = verify(&p, &image, &opts);
    let f = r.funcs.iter().find(|f| f.name == "huge").unwrap();
    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
}

#[test]
fn wide_division_panics_are_checked_in_both_profiles() {
    let identity = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for body in [
        "i128::MIN / -1",
        "i128::MIN % -1",
        "7u128 / (x as u128)",
        "7u128 % (x as u128)",
        "(-1i128).wrapping_div(x as i128)",
        "5u128.overflowing_rem(x as u128)",
        "i128::MIN.saturating_div(x as i128)",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(x:u32) -> u32 {{ let _ = {body}; x }}"#);
        for r in [checked(&identity, &src), check(&identity, &src)] {
            assert!(
                matches!(&r.funcs[0].status, Status::Unsupported(why) if why.contains("division")),
                "{body}: {:?}",
                r.funcs[0]
            );
        }
    }
}

#[test]
fn rustc_native_float_abi() {
    let common = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn singles(a:f32,b:f32)->f32{a.copysign(b)}
        #[unsafe(no_mangle)] pub fn doubles(a:f64,b:f64)->f64{a.copysign(b)}
        #[unsafe(no_mangle)] pub fn bits(a:f64)->u64{a.to_bits()}
        #[unsafe(no_mangle)] pub fn unbits(a:u64)->f64{f64::from_bits(a)}
        #[unsafe(no_mangle)] pub fn cond(a:u32,b:f32,c:f64,d:f32,e:f64)->f64{
            if a==b.to_bits() && d.is_sign_negative() {c} else {e}
        }
        #[unsafe(no_mangle)] pub fn odd(a:u32,b:f64,c:f32,d:u64,e:u32)->u32{a ^ (b.to_bits()>>32) as u32 ^ c.to_bits() ^ d as u32 ^ e}
        #[unsafe(no_mangle)] pub fn back(a:f32,b:f64,c:f32,d:u32)->f32{if b.is_sign_negative() || d==1 {a} else {c}}
        #[unsafe(no_mangle)] pub fn double_stack(a:f64,b:f64,c:f64,d:f64,e:f64,f:f64,g:f64,h:f64,i:f64,j:f32,k:u32)->f64{
            if j.to_bits() == k {i} else {h}
        }
        #[unsafe(no_mangle)] pub fn fp_sign(a:f64)->bool{a.is_sign_positive()}
        #[unsafe(no_mangle)] pub fn fp_class(a:f64)->bool{a.is_subnormal()}
        #[unsafe(no_mangle)] pub fn fp_normal(a:f64)->bool{a.is_normal()}
        #[unsafe(no_mangle)] pub fn fp_inf(a:f64)->bool{a.is_infinite()}
        #[unsafe(no_mangle)] pub fn fp_finite(a:f64)->bool{a.is_finite()}
        #[unsafe(no_mangle)] pub fn fp_abs(a:f64)->f64{a.abs()}
        #[unsafe(no_mangle)] pub fn fp_neg(a:f64)->f64{-a}
        #[unsafe(no_mangle)] pub fn fp_select(x:u8,a:f64,y:u32,b:f64)->f64{ if (x as u32)>y {a} else {b}}
    "#;
    let hard_only = r#"
        #[unsafe(no_mangle)] pub fn fp_add(a:f64,b:f64)->f64{a+b}
        #[unsafe(no_mangle)] pub fn fp_scale(a:f32,b:f32)->f32{a*b}
        #[unsafe(no_mangle)] pub fn fp_mixed(a:f32,b:u32,c:f64,d:f32)->f64{c+(a*d) as f64 + b as f64}
        #[unsafe(no_mangle)] pub fn fp_cast(a:f64)->i32{a as i32}
        #[unsafe(no_mangle)] pub fn fp_cmp(a:f64,b:f64)->bool{a<b}
    "#;
    for (target, pcs) in [
        ("thumbv7em-none-eabi", "base AAPCS"),
        ("thumbv7em-none-eabihf", "AAPCS-VFP"),
    ] {
        let hard = target.ends_with("hf");
        let src = if hard {
            format!("{common}{hard_only}")
        } else {
            common.to_owned()
        };
        let Some(image) = compile("native-fp", &src, target, true) else {
            continue;
        };
        assert_eq!(image.hard_float, hard);
        let r = checked(&image, &src);
        let expected = format!("Rust native f32 and f64 arguments and results use {pcs}");
        for f in &r.funcs {
            assert!(f.assumes.contains(&expected), "{f:?}");
        }
        proved(r, &src);
        for (name, old, replacement) in [
            ("singles", "a.copysign(b)", "b.copysign(a)"),
            ("cond", "{c} else {e}", "{e} else {c}"),
            ("back", "{a} else {c}", "{c} else {a}"),
            ("double_stack", "{i} else {h}", "{h} else {i}"),
            ("odd", "d as u32 ^ e", "d as u32 ^ a"),
        ] {
            let p = cverif::rust::parse_text("native.rs", &src.replace(old, replacement)).unwrap();
            let mut opts = Options::default();
            opts.only.push(name.into());
            let r = verify(&p, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{target}: {f:?}");
        }
    }
}

fn link_conversions(target: &str, src: &str, names: &[&str]) -> Option<Image> {
    let lib = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&lib.stdout).trim()).is_dir() {
        return None;
    }
    let dir = output_dir(names[0], target);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("conversions.rs");
    let elf = dir.join("conversions.elf");
    std::fs::write(&path, src).unwrap();
    let out = Command::new("rustc")
        .args(["--edition=2024", "--target", target, "-O", "-Cpanic=abort"])
        .arg(format!("-Clink-arg=--entry={}", names[0]))
        .args(names[1..].iter().map(|name| format!("-Clink-arg=-u{name}")))
        .arg(path)
        .arg("-o")
        .arg(&elf)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some(Image::from_elf(&std::fs::read(elf).unwrap()).unwrap())
}

#[test]
fn rustc_linked_integer_to_float() {
    let src = r#"#![no_std]
        #![no_main]
        #[panic_handler] fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }
        #[unsafe(no_mangle)] pub fn signed_single(x: i32) -> f32 { x as f32 }
        #[unsafe(no_mangle)] pub fn unsigned_single(x: u32) -> f32 { x as f32 }
        #[unsafe(no_mangle)] pub fn signed_double(x: i32) -> f64 { x as f64 }
        #[unsafe(no_mangle)] pub fn unsigned_double(x: u32) -> f64 { x as f64 }
    "#;
    let names = ["signed_single", "unsigned_single", "signed_double", "unsigned_double"];
    for target in ["thumbv6m-none-eabi", "thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = link_conversions(target, src, &names) else {
            continue;
        };
        let r = check(&image, src);
        for (caller, helper) in names
            .into_iter()
            .zip(["__aeabi_i2f", "__aeabi_ui2f", "__aeabi_i2d", "__aeabi_ui2d"])
        {
            let f = r.funcs.iter().find(|f| f.name == caller).unwrap();
            assert_eq!(f.status, Status::Proved, "{target}: {f:?}");
            if image.hard_float && caller.ends_with("single") {
                continue;
            }
            let h = r.funcs.iter().find(|f| f.name == helper).unwrap();
            assert!(h.library.is_some() && h.status == Status::Proved, "{target}: {h:?}");
            assert!(f.modulo.iter().any(|(n, s)| n == helper && s == "PROVED"), "{f:?}");
        }
        if target != "thumbv7em-none-eabi" {
            continue;
        }
        changed_function_mismatches(&image, src, "signed_single", "x as f32", "x as u32 as f32");
        // Remove the final rounding add on rustc 1.100 with two nops.
        reject_broken_rounding(
            image,
            src,
            "unsigned_single",
            "__aeabi_ui2f",
            [0x00, 0xeb, 0xd2, 0x70],
            [0x00, 0xbf, 0x00, 0xbf],
        );
    }
}

// Alter the linked helper without changing either the caller or symbol.
// For a different compiler instruction sequence, return the raw argument.
fn reject_broken_rounding(mut image: Image, src: &str, caller: &str, helper: &str, add: [u8; 4], patch: [u8; 4]) {
    let h = image.func(helper).unwrap();
    let (start, size) = (h.addr, h.size as usize);
    let seg = image
        .segments
        .iter_mut()
        .find(|s| s.addr <= start && ((start - s.addr) as usize) < s.data.len())
        .unwrap();
    let offset = (start - seg.addr) as usize;
    let code = &mut seg.data[offset..offset + size];
    if let Some(i) = code.windows(4).step_by(2).position(|b| b == add) {
        code[2 * i..2 * i + 4].copy_from_slice(&patch);
    } else {
        code[..2].copy_from_slice(&0x4770u16.to_le_bytes()); // bx lr
    }
    let p = cverif::rust::parse_text("numbers.rs", src).unwrap();
    let mut opts = Options::default();
    opts.only.push(caller.into());
    let bad = verify(&p, &image, &opts);
    let h = bad.funcs.iter().find(|f| f.name == helper).unwrap();
    assert!(matches!(h.status, Status::Mismatch(_)), "{h:?}");
    let f = bad.funcs.iter().find(|f| f.name == caller).unwrap();
    assert!(matches!(f.status, Status::Inconclusive(_)), "{f:?}");
}

#[test]
fn rustc_linked_wide_integer_to_float() {
    let src = r#"#![no_std]
        #![no_main]
        #[panic_handler] fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }
        #[unsafe(no_mangle)] pub fn wide_signed_single(x: i64) -> f32 { x as f32 }
        #[unsafe(no_mangle)] pub fn wide_unsigned_single(x: u64) -> f32 { x as f32 }
        #[unsafe(no_mangle)] pub fn wide_signed_double(x: i64) -> f64 { x as f64 }
        #[unsafe(no_mangle)] pub fn wide_unsigned_double(x: u64) -> f64 { x as f64 }
    "#;
    let names = [
        "wide_signed_single",
        "wide_unsigned_single",
        "wide_signed_double",
        "wide_unsigned_double",
    ];
    for target in ["thumbv6m-none-eabi", "thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = link_conversions(target, src, &names) else {
            continue;
        };
        let r = check(&image, src);
        for (caller, helper) in names
            .into_iter()
            .zip(["__aeabi_l2f", "__aeabi_ul2f", "__aeabi_l2d", "__aeabi_ul2d"])
        {
            let h = r.funcs.iter().find(|f| f.name == helper).unwrap();
            assert!(h.library.is_some() && h.status == Status::Proved, "{target}: {h:?}");
            let f = r.funcs.iter().find(|f| f.name == caller).unwrap();
            assert_eq!(f.status, Status::Proved, "{target}: {f:?}");
            assert!(f.modulo.iter().any(|(n, s)| n == helper && s == "PROVED"), "{f:?}");
        }
        if target != "thumbv7em-none-eabi" {
            continue;
        }
        changed_function_mismatches(&image, src, "wide_signed_double", "x as f64", "x as u64 as f64");
        // Replace the final rounding add with mov r0, r4 and a nop.
        reject_broken_rounding(
            image,
            src,
            "wide_unsigned_single",
            "__aeabi_ul2f",
            [0x04, 0xeb, 0xd3, 0x70],
            [0x20, 0x46, 0x00, 0xbf],
        );
    }
}

#[test]
fn rustc_widening_checks_every_argument_and_cached_proof() {
    let src = r#"#![no_std]
        #![no_main]
        #[panic_handler] fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }
        #[unsafe(no_mangle)] pub fn finite(x:u32) -> f64 { f32::from_bits(x & 0xff7fffff) as f64 }
        #[unsafe(no_mangle)] pub fn quiet(x:u32) -> f64 { f32::from_bits(x | 0x7fc00000) as f64 }
        #[unsafe(no_mangle)] pub fn signaling(x:u32) -> f64 { f32::from_bits((x & 0x803fffff) | 0x7f800001) as f64 }
        #[unsafe(no_mangle)] pub fn unrestricted(x:f32) -> f64 { x as f64 }
        #[unsafe(no_mangle)] pub fn mixed(x:u32,b:bool) -> f64 {
            if b { f32::from_bits(x & 0xff7fffff) as f64 } else { f32::from_bits(x) as f64 }
        }
    "#;
    let target = "thumbv7em-none-eabi";
    let names = ["finite", "quiet", "signaling", "unrestricted", "mixed"];
    let Some(mut image) = link_conversions(target, src, &names) else {
        return;
    };
    let p = cverif::rust::parse_text("numbers.rs", src).unwrap();
    let mut opts = Options::default();
    let cache = output_dir(names[0], target).join("cache");
    let _ = std::fs::remove_dir_all(&cache);
    opts.cache = Some(cache);
    let helper = "__aeabi_f2d";
    for cached in [false, true] {
        let r = verify(&p, &image, &opts);
        let h = r.funcs.iter().find(|f| f.name == helper).unwrap();
        assert_eq!(h.status, Status::Proved, "{h:?}");
        assert!(h.given.as_ref().is_some_and(|s| s.contains("signalling NaNs")), "{h:?}");
        for name in names {
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert_eq!(f.cached, cached, "{f:?}");
            if matches!(name, "finite" | "quiet") {
                assert_eq!(f.status, Status::Proved, "{f:?}");
            } else {
                assert!(
                    matches!(&f.status, Status::Inconclusive(why) if why.contains("signalling NaN")),
                    "{f:?}"
                );
            }
        }
    }
    // An external input assumption does not apply to a NaN created inside.
    opts.no_snan = true;
    let r = verify(&p, &image, &opts);
    let f = r.funcs.iter().find(|f| f.name == "unrestricted").unwrap();
    assert!(f.no_snan && f.status == Status::Proved, "{f:?}");
    let f = r.funcs.iter().find(|f| f.name == "signaling").unwrap();
    assert!(matches!(f.status, Status::Inconclusive(_)), "{f:?}");

    // A broken helper still fails on ordinary inputs, even with the old
    // caller results in the cache. Leave the name and the call intact.
    let start = image.func(helper).unwrap().addr;
    let seg = image
        .segments
        .iter_mut()
        .find(|s| s.addr <= start && ((start - s.addr) as usize) < s.data.len())
        .unwrap();
    let offset = (start - seg.addr) as usize;
    seg.data[offset..offset + 2].copy_from_slice(&0x4770u16.to_le_bytes()); // bx lr
    opts.no_snan = false;
    let r = verify(&p, &image, &opts);
    let h = r.funcs.iter().find(|f| f.name == helper).unwrap();
    assert!(matches!(h.status, Status::Mismatch(_)), "{h:?}");
    let f = r.funcs.iter().find(|f| f.name == "finite").unwrap();
    assert!(matches!(f.status, Status::Inconclusive(_)), "{f:?}");
}

#[test]
fn rustc_linked_float_comparisons() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn single(a:f32,b:f32)->bool{a<b}
        #[unsafe(no_mangle)] pub fn double(a:f64,b:f64)->bool{a<b}
        #[unsafe(no_mangle)] pub fn unordered(a:f64)->bool{a.is_nan()}
        #[unsafe(no_mangle)] pub fn clamp(a:f32)->f32{a.clamp(-1.0,1.0)}
        #[unsafe(no_mangle)] pub fn adjacent(a:f64)->f64{a.next_down()}
        #[unsafe(no_mangle)] pub fn sign(a:f32)->f32{a.signum()}
    "#;
    let target = "thumbv7em-none-eabi";
    let Some(obj) = compile("soft-compare", src, target, false) else {
        return;
    };
    if obj.externals.values().any(|n| n == "__aeabi_dcmplt") {
        let r = check(&obj, src);
        let f = r.funcs.iter().find(|f| f.name == "double").unwrap();
        assert!(
            matches!(&f.status,Status::Unsupported(reason) if reason.contains("__aeabi_dcmplt")),
            "{f:?}"
        );
    }
    if Command::new("arm-none-eabi-ld").arg("--version").output().is_err() {
        return;
    }
    let dir = output_dir("soft-compare", target);
    let path = dir.join("soft.elf");
    let output = Command::new("arm-none-eabi-ld")
        .args([
            "--gc-sections",
            "--entry=single",
            "-udouble",
            "-uunordered",
            "-uclamp",
            "-uadjacent",
            "-usign",
            "-Ttext=0x08000000",
        ])
        .arg(dir.join("numbers.o"))
        .arg(target_rlib(target, "libcompiler_builtins-"))
        .arg("-o")
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let image = Image::from_elf(&std::fs::read(path).unwrap()).unwrap();
    let r = check(&image, src);
    for name in ["single", "double", "unordered", "clamp", "adjacent", "sign"] {
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        assert_eq!(f.status, Status::Proved, "{f:?}");
    }
    let wrong = check(&image, &src.replace("a<b", "a<=b"));
    for name in ["single", "double"] {
        let f = wrong.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn rustc_float_methods() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn minimum(a:f32,b:f32)->f32{a.min(b)}
        #[unsafe(no_mangle)] pub fn maximum(a:f64,b:f64)->f64{a.max(b)}
        #[unsafe(no_mangle)] pub fn clamped(a:f32)->f32{a.clamp(-1.0,1.0)}
        #[unsafe(no_mangle)] pub fn sign(a:f32)->f32{a.signum()}
        #[unsafe(no_mangle)] pub fn radians(a:f32)->f32{a.to_radians()}
        #[unsafe(no_mangle)] pub fn degrees(a:f64)->f64{a.to_degrees()}
        #[unsafe(no_mangle)] pub fn up(a:f32)->f32{a.next_up()}
        #[unsafe(no_mangle)] pub fn down(a:f64)->f64{a.next_down()}
        #[unsafe(no_mangle)] pub fn ordered(a:f64,b:f64)->bool{a.total_cmp(&b).is_lt()}
        #[unsafe(no_mangle)] pub fn order_int(a:f32,b:f32)->i8{a.total_cmp(&b) as i8}
        #[unsafe(no_mangle)] pub fn order_alias(a:f64,b:f64)->bool{let ord=a.total_cmp(&b); ord.is_ge()}
        #[unsafe(no_mangle)] pub fn order_ref(a:f32,b:&f32)->bool{a.total_cmp(b).is_eq()}
        #[unsafe(no_mangle)] pub fn dynamic(x:f64,min:f64,max:f64)->f64{if min<=max {x.clamp(min,max)} else {x}}
        #[unsafe(no_mangle)] pub fn negzero_f32(a:f32)->u32{a.next_down().to_bits()}
        #[unsafe(no_mangle)] pub fn up64(a:f64)->f64{a.next_up()}
        #[unsafe(no_mangle)] pub fn degrees32(a:f32)->f32{a.to_degrees()}
        #[unsafe(no_mangle)] pub fn radians64(a:f64)->f64{a.to_radians()}
        #[unsafe(no_mangle)] pub fn sign64(a:f64)->f64{a.signum()}
        #[unsafe(no_mangle)] pub fn side_effect(mut x:f32)->f32 { x.clamp({x = -1.0; x}, -x) }
        #[unsafe(no_mangle)] pub fn radix()->u32{f32::RADIX + f64::DIGITS + f32::MANTISSA_DIGITS}
        #[unsafe(no_mangle)] pub fn exponents()->i32{f32::MIN_EXP + f64::MAX_EXP + f32::MAX_10_EXP + f64::MIN_10_EXP}
    "#;
    if let Some(image) = compile("float-methods", src, "thumbv7em-none-eabihf", true) {
        let report = checked(&image, src);
        for (name, choice) in [("minimum", "tied zeros"), ("sign", "quiet NaN")] {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(f.assumes.iter().any(|a| a.contains(choice)), "{f:?}");
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("minimum", "a.min(b)", "a.max(b)"),
            ("ordered", "a.total_cmp(&b).is_lt()", "a < b"),
            ("up", "a.next_up()", "a.next_down()"),
            ("dynamic", "x.clamp(min,max)", "x"),
        ] {
            let p = cverif::rust::parse_text("float.rs", &src.replace(old, replacement)).unwrap();
            let mut opts = Options::default();
            opts.only.push(name.into());
            let r = verify(&p, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    }
    if let Some(image) = compile("float-methods", src, "thumbv7em-none-eabi", true) {
        let report = checked(&image, src);
        for name in ["ordered", "order_int", "order_alias", "order_ref"] {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert_eq!(f.status, Status::Proved, "{f:?}");
        }
        if image.externals.values().any(|n| n == "fminimum_numf") {
            let f = report.funcs.iter().find(|f| f.name == "minimum").unwrap();
            assert!(
                matches!(&f.status,Status::Unsupported(why) if why.contains("fminimum_numf")),
                "{f:?}"
            );
        }
    }
}

#[test]
fn invalid_clamp_bounds_are_never_discarded() {
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for bounds in ["1.0,-1.0", "f32::from_bits(0x7fc00000),1.0", "lo,hi"] {
        let src = format!("#[no_mangle] pub fn f(x:f32,lo:f32,hi:f32)->f32{{let _=x.clamp({bounds}); x}}");
        let f = check(&image, &src).funcs.remove(0);
        assert!(
            matches!(&f.status,Status::Unsupported(why) if why.contains("clamp")),
            "{f:?}"
        );
    }
}

#[test]
fn rustc_numeric_bytes() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn read_le(a:&[u8;4])->u32{u32::from_le_bytes(*a)}
        #[unsafe(no_mangle)] pub fn read_be(a:&[u8;8])->i64{i64::from_be_bytes(*a)}
        #[unsafe(no_mangle)] pub fn read_ne(a:&[u8;2])->i16{i16::from_ne_bytes(*a)}
        #[unsafe(no_mangle)] pub fn write_le(a:&mut [u8;4],v:i32){*a=v.to_le_bytes()}
        #[unsafe(no_mangle)] pub fn write_be(a:&mut [u8;8],v:f64){*a=v.to_be_bytes()}
        #[unsafe(no_mangle)] pub fn write_ne(a:&mut [u8;2],v:u16){*a=u16::to_ne_bytes(v)}
        #[unsafe(no_mangle)] pub fn literal(a:u8)->u32{u32::from_be_bytes([1,2,3,a])}
        #[unsafe(no_mangle)] pub fn lit()->u32{u32::from_le_bytes([0x34,0x56,0x78,0x9a])}
        #[unsafe(no_mangle)] pub fn repeated()->u32{u32::from_be_bytes([0x7e;4])}
        #[unsafe(no_mangle)] pub fn narrow(a:i8)->u8{a.to_le_bytes()[0]}
        #[unsafe(no_mangle)] pub fn index(a:isize,i:usize)->u8{a.to_be_bytes()[i&3]}
        #[unsafe(no_mangle)] pub fn rotate(a:u32)->i32{let v=a.to_le_bytes(); i32::from_be_bytes([v[2],v[3],v[0],v[1]])}
        #[unsafe(no_mangle)] pub fn edit(a:u64,b:u8)->i64{let mut v=a.to_be_bytes(); v[1]=b; i64::from_le_bytes(v)}
        #[unsafe(no_mangle)] pub fn float(a:f32)->u32{u32::from_le_bytes(a.to_be_bytes())}
        #[unsafe(no_mangle)] pub fn double(a:u64)->f64{f64::from_ne_bytes(a.to_be_bytes())}
        #[unsafe(no_mangle)] pub fn f32load(a:&[u8;4])->f32{f32::from_be_bytes(*a)}
        #[unsafe(no_mangle)] pub fn high(a:u64,b:u64)->u8{let v=(a as u128) << 64 | b as u128; v.to_be_bytes()[6]}
        #[unsafe(no_mangle)] pub fn wide_read(a:&[u8;16])->i64{(i128::from_be_bytes(*a)>>64) as i64}
        #[unsafe(no_mangle)] pub fn wide_flip(a:u64,b:u64)->u64{let v=(a as i128) << 64 | b as i128; u128::from_ne_bytes(v.to_be_bytes()) as u64}
        #[unsafe(no_mangle)] pub fn twice(mut a:u32)->u32{let v={a=a.wrapping_add(1);a}.to_be_bytes(); u32::from_le_bytes(v)^a}
        #[unsafe(no_mangle)] pub fn borrow(a:u16)->u8 {let v=&a.to_be_bytes(); v[1]}
        #[unsafe(no_mangle)] pub fn order(a:u32)->u32 {u32::from_be(a)}
        #[unsafe(no_mangle)] pub fn order_signed(a:i16)->i16 {i16::from_le(a)}
        #[unsafe(no_mangle)] pub fn string()->u32 {u32::from_be_bytes(*b"ABCD")}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("numeric-bytes", src, target, true) else {
            continue;
        };
        proved(checked(&image, src), src);
        for (name, old, replacement) in [
            ("read_le", "u32::from_le_bytes(*a)", "u32::from_be_bytes(*a)"),
            ("read_be", "i64::from_be_bytes(*a)", "i64::from_ne_bytes(*a)"),
            ("write_be", "*a=v.to_be_bytes()", "*a=v.to_le_bytes()"),
            ("rotate", "v[2],v[3]", "v[3],v[2]"),
            ("edit", "v[1]=b", "v[4]=b"),
            ("double", "f64::from_ne_bytes", "f64::from_be_bytes"),
            ("high", "v.to_be_bytes()[6]", "v.to_be_bytes()[10]"),
            ("wide_read", "i128::from_be_bytes", "i128::from_le_bytes"),
        ] {
            let p = cverif::rust::parse_text("bytes.rs", &src.replace(old, replacement)).unwrap();
            let mut opts = Options::default();
            opts.only.push(name.into());
            let r = verify(&p, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{target}: {f:?}");
        }
    }
}

#[test]
fn rustc_numeric_transmutes_preserve_every_bit() {
    let source = r#"#![no_std]
        use core::mem::{transmute as bits,transmute_copy};
        type Pair = [u16;2];
        #[unsafe(no_mangle)] pub fn integer(x:f32)->u32 { unsafe { bits(x) } }
        #[unsafe(no_mangle)] pub fn float(x:u64)->f64 { unsafe { bits::<_,f64>(x) } }
        #[unsafe(no_mangle)] pub fn byte(x:u32)->u8 {
            let b:[u8;4] = unsafe { bits::<u32,_>(x) };
            b[2]
        }
        #[unsafe(no_mangle)] pub fn half(x:[u8;4])->u16 {
            let p:Pair = unsafe { core::mem::transmute(x) };
            p[0]
        }
        #[unsafe(no_mangle)] pub fn packed(a:u16,b:u16)->u32 { unsafe { bits::<Pair,u32>([a,b]) } }
        #[unsafe(no_mangle)] pub fn copied(x:&[u8;4])->u32 { unsafe { transmute_copy(x) } }
        #[unsafe(no_mangle)] pub fn high(x:[u8;16])->u64 {
            let word:u128 = unsafe { bits(x) };
            (word >> 64) as u64
        }
        #[unsafe(no_mangle)] pub fn roundtrip(x:u32)->u32 {
            let v:f32 = unsafe { transmute_copy::<u32,_>(&x) };
            v.to_bits()
        }
        #[unsafe(no_mangle)] pub fn once(mut x:u32)->u32 {
            let v:f32 = unsafe { x=x.wrapping_add(2); bits(x) };
            v.to_bits().rotate_left(3)
        }
    "#;
    let Some(image) = compile("transmute", source, "thumbv7em-none-eabi", false) else {
        return;
    };
    proved(check(&image, source), source);
    let wrong = source
        .replace("b[2]", "b[3]")
        .replace("p[0]", "p[1]")
        .replace("[a,b]", "[b,a]")
        .replace("word >> 64", "word >> 32")
        .replace("v.to_bits()", "v.abs().to_bits()");
    let report = check(&image, &wrong);
    for name in ["byte", "half", "packed", "high", "roundtrip", "once"] {
        let f = report.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn numeric_transmutes_reject_invalid_layouts_and_unresolved_paths() {
    for body in [
        "core::mem::transmute::<u8,bool>(x as u8) as u32",
        "core::mem::transmute::<u32,char>(x) as u32",
        "core::mem::transmute::<u32,*const u32>(x) as u32",
        "core::mem::transmute::<u32,[bool;4]>(x)[0] as u32",
        "core::mem::transmute::<u32,u64>(x) as u32",
        "core::mem::transmute_copy::<u32,u8>(&x) as u32",
        "core::mem::transmute_copy::<u32,u64>(&x) as u32",
        "core::mem::transmute_copy(x)",
        "core::mem::transmute(&x)",
        "external::core::mem::transmute(x)",
    ] {
        let src = format!("#[no_mangle] fn f(x:u32)->u32 {{ unsafe {{ {body} }} }}");
        let p = cverif::rust::parse_text("bits.rs", &src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{body}");
    }
    let src = "mod core {} #[no_mangle] fn f(x:u32)->f32 { unsafe {core::mem::transmute(x)} }";
    let p = cverif::rust::parse_text("bits.rs", src).unwrap();
    assert!(p.funcs[0].unsupported.is_some());
}

#[test]
fn numeric_byte_arrays_require_the_exact_type() {
    for invalid in [
        "u32::from_le_bytes([1, 2, 3])",
        "u32::from_ne_bytes([0i8; 4])",
        "u32::from_be_bytes(&[0u8; 4])",
        "u32::from_le_bytes([0; 4], [1; 4])",
        "u32::from_be_bytes(a.to_be_bytes(0))",
        "u32::from_be_bytes(true.to_be_bytes())",
        "u32::from_be_bytes(f64::to_be_bytes(0.0))",
    ] {
        let src = format!("#[no_mangle] pub fn f(a:u32)->u32{{{invalid}}}");
        let p = cverif::rust::parse_text("bytes.rs", &src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{invalid}");
    }
}

#[test]
fn rustc_inferred_local_arrays() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn array()->u32{let a=[1,2,3,4];u32::from_be_bytes(a)}
        #[unsafe(no_mangle)] pub fn repeated()->u64{let a=[123;8];u64::from_le_bytes(a)}
        #[unsafe(no_mangle)] pub fn aliases()->i16{let x=0xef;let a=[x,x-1];let b=a;i16::from_le_bytes(b)}
        #[unsafe(no_mangle)] pub fn cond(b:bool)->u32{let a=if b{[1,2,3,4]}else{[5;4]};u32::from_ne_bytes(a)}
        #[unsafe(no_mangle)] pub fn local()->i16{i16::from_ne_bytes({let x=[3,2];x})}
        #[unsafe(no_mangle)] pub fn effect(mut n:u32)->u32{let x=[{n=n.wrapping_add(1);4};4];u32::from_be_bytes(x)^n}
        #[unsafe(no_mangle)] pub fn typed()->u16{let x=[11,12,13,14];let y:[u16;4]=x; y[2]}
        #[unsafe(no_mangle)] pub fn float()->f32{let x=[1.0,2.5];let y:[f32;2]=x; y[0]}
        #[unsafe(no_mangle)] pub fn reused()->u32{let a=[1,2,3,4];let x=u32::from_be_bytes(a); u32::from_le_bytes(a)^x}
        #[unsafe(no_mangle)] pub fn modify(b:u8)->u32{let mut a=[1,2,3,4];let x=u32::from_be_bytes(a); a[3]=b; u32::from_le_bytes(a)^x}
        #[unsafe(no_mangle)] pub fn pre_modify(b:u8)->u32{let mut a=[0;4];a[3]=b;u32::from_be_bytes(a)}
        #[unsafe(no_mangle)] pub fn whole(b:u8)->u32{let mut a=[0;4];if b==42 {a=[1,2,3,4];}u32::from_be_bytes(a)}
        #[unsafe(no_mangle)] pub fn dyn_modify(b:u8,i:usize)->u32{let mut a=[0;4];a[i&3]=b;u32::from_le_bytes(a)}
        #[unsafe(no_mangle)] pub fn index_order(mut b:u8)->u32{let mut a=[0;4];a[{b=b.wrapping_add(1);b as usize&3}]=b;u32::from_ne_bytes(a)}
        #[unsafe(no_mangle)] pub fn index_block(n:u8)->u32{u32::from_be_bytes({let mut a=[1;4];a[1]=n;a})}
        #[unsafe(no_mangle)] pub fn literal_modify()->u32{let mut a=[1;4];a[1]=23;u32::from_le_bytes(a)}
        #[unsafe(no_mangle)] pub fn length()->usize{let a=[1,2,3];a.len()}
        #[unsafe(no_mangle)] pub fn empty()->bool{let a=[1.0;0];a.is_empty()}
        #[unsafe(no_mangle)] pub fn len_store(b:u8)->u32{let mut a=[0;4];a[a.len()-1]=b;u32::from_le_bytes(a)}
        #[unsafe(no_mangle)] pub fn len_alias()->u32{let a=[2;4];let b=a;u32::from_le_bytes(a) ^ b.len() as u32}
        #[unsafe(no_mangle)] pub fn len_cond(b:bool)->u32{let a=if b{[4,3]}else{[1;2]};let n=a.len();u16::from_ne_bytes(a) as u32 + n as u32}
        #[unsafe(no_mangle)] pub fn len_effect(mut x:u32)->u32{let n=[{x=x.wrapping_add(7);0};0].len();x^n as u32}
    "#;
    if let Some(image) = compile("inferred-array", src, "thumbv7em-none-eabi", true) {
        proved(checked(&image, src), src);
        let wrong = src
            .replace("n=n.wrapping_add(1)", "n=n.wrapping_add(4)")
            .replace("a[3]=b", "a[2]=b")
            .replace("usize&3}]=b", "usize&3}]=b.wrapping_add(1)")
            .replace("a[i&3]=b", "a[i]=b")
            .replace("a.len()-1", "a.len()-2")
            .replace("x.wrapping_add(7)", "x.wrapping_add(6)");
        let report = checked(&image, &wrong);
        for name in ["effect", "pre_modify", "index_order", "len_store", "len_effect"] {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
        let f = report.funcs.iter().find(|f| f.name == "dyn_modify").unwrap();
        assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
    }
    for invalid in [
        "let a=[1,2,3];u32::from_le_bytes(a)",
        "let a=[1;5];u32::from_le_bytes(a)",
        "let a=[0;4];let b:[u16;4]=a;u32::from_be_bytes(a)",
        "let a=[1.0;4];u32::from_ne_bytes(a)",
        "let a=if b{[1,2,3,4]}else{[1,2]};u32::from_ne_bytes(a)",
        "let x=1;let a=[x;4];let y:u16=x;u32::from_ne_bytes(a)",
        "let mut a=[1;4];a[3]=4u16;u32::from_ne_bytes(a)",
        "let mut a=[0;4];a[4]=1;u32::from_ne_bytes(a)",
        "let a=[1;3];let len=a.len();u32::from_be_bytes(a)+len as u32",
        "let a=if b{[1;4]}else{[2;3]};a.len() as u32",
    ] {
        let src = format!("#[no_mangle] pub fn f(b:bool)->u32{{{invalid}}}");
        let p = cverif::rust::parse_text("bytes.rs", &src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{invalid}");
    }
}

#[test]
fn rustc_inferred_slice_destinations() {
    let source = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn big(buf:&[u8])->u32 {
            if buf.len()<2 { return 0; }
            let mut out=[0;4];
            let start=out.len()-2;
            out[start..].copy_from_slice(&buf[..2]);
            u32::from_be_bytes(out)
        }
        #[unsafe(no_mangle)] pub fn little(buf:&[u8;2])->u32 {
            let mut out=[0;4];
            out[..2].copy_from_slice(buf);
            u32::from_le_bytes(out)
        }
        #[unsafe(no_mangle)] pub fn direct(buf:&[u16;2])->u32 {
            let mut out=[0;2];
            out.clone_from_slice(buf);
            out[1] as u32
        }
        #[unsafe(no_mangle)] pub fn swap(buf:&mut [u16;2])->u32 {
            let mut out=[2,3];
            out.swap_with_slice(buf);
            out[0] as u32
        }
        #[unsafe(no_mangle)] pub fn order(buf:&[u8;3])->u32 {
            let mut out=[0;2];
            let mut i=0;
            out[{i=1;0}..].copy_from_slice(&buf[i..]);
            u16::from_ne_bytes(out) as u32
        }
    "#;
    let Some(image) = compile("inferred-slice", source, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, source), source);
    let wrong = source
        .replace("out[start..]", "out[..2]")
        .replace("out=[2,3]", "out=[2,4]")
        .replace("out[1]", "out[0]");
    let report = checked(&image, &wrong);
    for name in ["big", "direct", "swap"] {
        let f = report.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
    let wrong = source.replace("buf.len()<2", "buf.len()<1").replace("i=1;0", "i=0;0");
    let report = checked(&image, &wrong);
    for name in ["big", "order"] {
        let f = report.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
    }
    let shadowed = source.replace("#![no_std]", "trait T { fn copy_from_slice(&self, b:&[u8]); }");
    let report = checked(&image, &shadowed);
    for name in ["big", "little", "order"] {
        let f = report.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
    }
}

#[test]
fn rustc_native_array_returns() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn single_a(a:[f32;1])->f32{a[0]}
        #[unsafe(no_mangle)] pub fn single_b(a:f32)->[f32;1]{[a]}
        #[unsafe(no_mangle)] pub fn float_arr(a:f32,b:f32)->[f32;2]{[b,a]}
        #[unsafe(no_mangle)] pub fn doubles(a:f64,b:f64)->[f64;3]{[a,b,a]}
        #[unsafe(no_mangle)] pub fn bytes(a:f64)->[u8;8]{a.to_be_bytes()}
        #[unsafe(no_mangle)] pub fn wide(a:u64,b:u64)->[u8;16]{((a as u128)<<64 | b as u128).to_le_bytes()}
        #[unsafe(no_mangle)] pub fn half(a:u16,b:u16)->[u16;3]{[b,a,b]}
        #[unsafe(no_mangle)] pub fn unaligned(a:u8,b:u8)->[u8;5]{[a,b,a,b,a]}
        #[unsafe(no_mangle)] pub fn mixed(a:u32,b:u32,c:u32,d:u32,e:u32)->[u32;5]{[e,d,c,b,a]}
        #[unsafe(no_mangle)] pub fn alias(a:&mut [u8;8], b:u8)->[u8;8]{let result=*a;a[0]=b;result}
        #[unsafe(no_mangle)] pub fn old(a:&mut [u8;8], b:u8)->[u8;8]{let mut result=*a;result[0]=b;*a=result;result}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("native-array-ret", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        for f in &report.funcs {
            assert!(f.assumes.iter().any(|a| a.contains("Rust native array")), "{f:?}");
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("single_b", "[f32;1]{[a]}", "[f32;1]{[-a]}"),
            ("float_arr", "[b,a]", "[a,b]"),
            ("doubles", "[a,b,a]", "[a,b,b]"),
            ("bytes", "a.to_be_bytes()", "a.to_le_bytes()"),
            ("wide", "b as u128", "a as u128"),
            ("mixed", "[e,d,c,b,a]", "[a,d,c,b,e]"),
            ("alias", "a[0]=b;result", "a[1]=b;result"),
            ("old", "*a=result;result", "result"),
        ] {
            let p = cverif::rust::parse_text("arrays.rs", &src.replace(old, replacement)).unwrap();
            let mut opts = Options::default();
            opts.only.push(name.into());
            let r = verify(&p, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{target}: {f:?}");
        }
    }
}

#[test]
fn native_array_result_alignment_and_extent() {
    // Write four zero bytes, then (result address & mask) to byte 4.
    // Optionally also clear byte 5. Each access is a single byte.
    let result = |ty: &str, len: u32, mask: u8, extra: bool| {
        let mut code = vec![
            0, 0x21, 1, 0x70, 0x41, 0x70, 0x81, 0x70, 0xc1, 0x70, mask, 0x22, 2, 0x42, 0, 0xd1, 0, 0x22, 2, 0x71,
        ];
        if extra {
            code.extend([0x41, 0x71]);
        }
        code.extend([0x70, 0x47]);
        let image = Image::from_raw(&code, 0x1000, "00001000 T f\n").unwrap();
        let src = format!("#[no_mangle] fn f()->[{ty};{len}]{{[0;{len}]}}");
        check(&image, &src).funcs.remove(0).status
    };
    assert_eq!(result("u8", 5, 0, false), Status::Proved);
    assert!(matches!(result("u8", 5, 1, false), Status::Mismatch(_)));
    assert_eq!(result("u16", 3, 1, true), Status::Proved);
    assert!(matches!(result("u16", 3, 2, true), Status::Mismatch(_)));
    assert!(matches!(result("u8",5,0,true), Status::Mismatch(reason) if reason.contains("outside")));
}

#[test]
fn rustc_native_array_arguments() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn five(a:[u8;5])->u8{a[4]}
        #[unsafe(no_mangle)] pub fn half(a:[u16;3])->u16{a[1]}
        #[unsafe(no_mangle)] pub fn double(a:[f64;1])->f64{a[0]}
        #[unsafe(no_mangle)] pub fn float(a:[f32;3])->f32{a[1]}
        #[unsafe(no_mangle)] pub fn eight(a:[u8;8])->u64{u64::from_be_bytes(a)}
        #[unsafe(no_mangle)] pub fn word(a:[u32;2])->u32{a[0]^a[1]}
        #[unsafe(no_mangle)] pub fn add(x:u32,a:[u64;2],z:u64)->u64{a[0]^a[1]^z^(x as u64)}
        #[unsafe(no_mangle)] pub fn floats(x:f32,a:[f32;2],z:f32)->f32{if x.is_sign_negative(){a[1]}else{z}}
        #[unsafe(no_mangle)] pub fn two(a:[u8;8],b:[u8;8])->u64{u64::from_be_bytes(a)^u64::from_ne_bytes(b)}
        #[unsafe(no_mangle)] pub fn index(a:[u8;8],i:usize)->u8{a[i&7]}
        #[unsafe(no_mangle)] pub fn stack(x:u32,y:u32,z:u32,w:u32,a:[u8;8])->u32{x^y^z^w^(a[6] as u32)}
        #[unsafe(no_mangle)] pub fn mixed(x:u32,y:u32,z:u32,a:[u8;8],b:u32)->[u32;3]{[x^y,z^b,a[4] as u32]}
        #[unsafe(no_mangle)] pub fn wide(a:[u8;16])->u64{(u128::from_be_bytes(a)>>64) as u64}
        #[unsafe(no_mangle)] pub fn give(a:[u8;8])->[u8;8]{a}
        #[unsafe(no_mangle)] pub fn alter(mut a:[u8;8],x:u8)->[u8;8]{a[3]=x;a}
        #[unsafe(no_mangle)] pub fn mutate(mut a:[u8;8],x:u8,i:usize)->u8{a[i&7]=x;a[2]}
        #[unsafe(no_mangle)] pub fn owner(mut a:[u8;8],i:usize,out:&mut [u8;8])->[u8;8]{a[i&7]=out[0];*out=a; a}
        #[unsafe(no_mangle)] pub fn aliases(a:[u8;8],out:&mut [u8;8],z:u8)->u8{out[0]=z;a[0]}
        #[unsafe(no_mangle)] pub fn chooses(a:[u8;8], b:[u8;8], i:usize)->u8{if i&1==0{a[0]}else{b[0]}}
        #[unsafe(no_mangle)] pub fn secret_index(a:[u8;8],b:&[u8;4])->u8{b[(a[7]&3) as usize]}
        #[unsafe(no_mangle)] pub fn loop_bytes(a:[u8;8])->u8{let mut n=0u8;for x in a {n^=x;}n}
        #[unsafe(no_mangle)] pub fn raw_alias(a:[u8;8],p:*mut u8,q:*const u8)->u8{unsafe{*p=a[5]; *q}}
        #[unsafe(no_mangle)] pub extern "C" fn c_array(a:[u8;8])->u64{u64::from_ne_bytes(a)}
        #[unsafe(no_mangle)] pub extern "C" fn c_floats(a:[f32;2])->[f32;2]{[a[1],a[0]]}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("native-array-arg", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        for f in &report.funcs {
            let abi = if f.name.starts_with("c_") {
                "AAPCS aggregate"
            } else {
                "argument copies by pointer"
            };
            assert!(f.assumes.iter().any(|a| a.contains(abi)), "{f:?}");
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("five", "[u8;5])->u8{a[4]}", "[u8;5])->u8{a[1]}"),
            ("eight", "u64::from_be_bytes(a)", "u64::from_le_bytes(a)"),
            ("floats", "a[1]}else{z}", "a[0]}else{z}"),
            ("two", "u64::from_ne_bytes(b)", "u64::from_ne_bytes(a)"),
            ("stack", "a[6] as u32", "a[5] as u32"),
            ("mutate", "a[i&7]=x", "a[i&7]=0"),
            ("owner", "*out=a; a", "a"),
            ("aliases", "out[0]=z;a[0]", "out[0]=z;out[0]"),
            // These differ only when p and q alias. Indirect arguments
            // must not change how ordinary pointer arguments are checked.
            ("raw_alias", "*p=a[5]; *q", "let prev=*q; *p=a[5]; prev"),
            ("c_array", "u64::from_ne_bytes(a)", "u64::from_be_bytes(a)"),
        ] {
            let p = cverif::rust::parse_text("arrays.rs", &src.replace(old, replacement)).unwrap();
            let mut opts = Options::default();
            opts.only.push(name.into());
            let r = verify(&p, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{target}: {f:?}");
        }
        let p = cverif::rust::parse_text("arrays.rs", src).unwrap();
        let mut opts = Options::default();
        for name in ["five", "eight", "secret_index"] {
            opts.only.push(name.into());
            opts.ct.funcs.push((name.into(), vec!["a".into()]));
        }
        let report = verify(&p, &image, &opts);
        for name in ["five", "eight"] {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert_eq!(f.constant_time.as_ref().unwrap().claim, "proved", "{f:?}");
        }
        let leak = report.funcs.iter().find(|f| f.name == "secret_index").unwrap();
        assert!(matches!(leak.status, Status::CtViolation(_)), "{leak:?}");
    }
}

#[test]
fn native_array_argument_alignment_and_extent() {
    let run = |ty: &str, len: u32, code: &[u8]| {
        let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
        let src = format!("#[no_mangle] fn f(a:[{ty};{len}])->u32{{0}}");
        check(&image, &src).funcs.remove(0).status
    };
    // Store one byte to the private copy, then return 0.
    let store = |offset: u8| {
        run(
            "u8",
            5,
            &[1, 0x21, 1 | (offset << 6), 0x70 | (offset >> 2), 0, 0x20, 0x70, 0x47],
        )
    };
    assert_eq!(store(4u8), Status::Proved);
    assert!(matches!(store(5), Status::Mismatch(reason) if reason.contains("by-value argument")));
    // Return 0 for aligned arguments and 1 if the given address bit is set.
    let align = |ty, len, bit| run(ty, len, &[bit, 0x21, 1, 0x42, 0, 0xd1, 0, 0x21, 8, 0x46, 0x70, 0x47]);
    assert!(matches!(align("u8", 5, 1), Status::Mismatch(_)));
    assert_eq!(align("u16", 3, 1), Status::Proved);
    assert!(matches!(align("u16", 3, 2), Status::Mismatch(_)));
    assert_eq!(align("u64", 1, 4), Status::Proved);
}

#[test]
fn rustc_native_integer_pairs() {
    let src = r#"#![no_std]
        #[repr(C)] pub struct A(pub u8,pub u8);
        #[repr(C)] pub struct B(pub u16,pub i32);
        #[repr(C)] pub struct C{pub x:u32,pub y:i32}
        #[repr(C)] pub struct D(pub i16,pub i16);
        #[unsafe(no_mangle)] pub fn a_in(v:A)->u32{(v.0 as u32) ^ ((v.1 as u32)<<16)}
        #[unsafe(no_mangle)] pub fn b_in(x:u32,v:B)->u32{x^(v.0 as u32)^(v.1 as u32)}
        #[unsafe(no_mangle)] pub fn c_in(v:C)->u32{v.x.wrapping_add(v.y as u32)}
        #[unsafe(no_mangle)] pub fn d_in(v:D)->u32{(v.0 as u32)^(v.1 as u32)}
        #[unsafe(no_mangle)] pub fn a_ret(x:u8,y:u8)->A{A(y,x)}
        #[unsafe(no_mangle)] pub fn b_ret(x:i32,y:u16)->B{B(y,x)}
        #[unsafe(no_mangle)] pub fn c_ret(x:u32,y:i32)->C{C{x:y as u32,y:x as i32}}
        #[unsafe(no_mangle)] pub fn d_ret(x:i16,y:i16)->D{D(y,x)}
        #[unsafe(no_mangle)] pub fn u8_tup(v:(u8,u8))->(u8,u8){(v.1,v.0)}
        #[unsafe(no_mangle)] pub fn u16_tup(v:(u16,u8))->(u16,u8){(v.0 ^ 6,v.1 ^ 15)}
        #[unsafe(no_mangle)] pub fn i32_tup(v:(i32,u16))->(i32,u16){(v.0^67,v.1^9)}
        #[repr(C)] pub struct E {pub a:u8,pub b:u16}
        #[repr(C)] pub struct F {pub a:u32,pub b:i8}
        #[unsafe(no_mangle)] pub fn e_in(v:E)->u32{(v.a as u32)|((v.b as u32)<<8)}
        #[unsafe(no_mangle)] pub fn f_in(v:F)->u32{v.a^(v.b as u32)}
        #[unsafe(no_mangle)] pub fn mixed(x:u32,y:u32,z:u32,v:(u8,u16),w:u32)->u32{x^y^z^(v.0 as u32)^(v.1 as u32)^w}
        #[unsafe(no_mangle)] pub fn stacked(x:u32,y:u32,z:u32,q:u32,v:E,w:u32)->u32{x^y^z^q^(v.a as u32)^(v.b as u32)^w}
        #[unsafe(no_mangle)] pub fn combine(x:A,y:E)->(u16,u8){(y.b^(x.1 as u16),x.0^y.a)}
        #[unsafe(no_mangle)] pub fn signed(a:(i8,i16))->(i16,i32){(a.0 as i16,a.1 as i32)}
        #[unsafe(no_mangle)] pub fn adjust(mut a:E,d:u16)->E{a.b=a.b.wrapping_add(d);a}
        #[unsafe(no_mangle)] pub fn alias(v:C,p:&mut C)->C{let x=p.x;p.y=v.y;C{x:v.x^x,y:v.y}}
        #[unsafe(no_mangle)] pub fn borrow(v:&E)->E{E{a:v.a^0x9e,b:v.b^0xbeef}}
        #[unsafe(no_mangle)] pub fn e_copy(v:E)->E{E{a:v.a^5,b:v.b^9}}
        #[unsafe(no_mangle)] pub extern "C" fn packed_c_gap(v:E)->E{E{a:v.a^5,b:v.b^9}}
        #[unsafe(no_mangle)] pub extern "C" fn packed_c(v:A)->A{A(v.1,v.0)}
        #[unsafe(no_mangle)] pub extern "C" fn packed_c32(v:C)->C{C{x:v.y as u32,y:v.x as i32}}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("integer-pair", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        for f in &report.funcs {
            let pairs = f.assumes.iter().any(|a| a.contains("integer pairs"));
            assert_eq!(pairs, !f.name.starts_with("packed_c"), "{f:?}");
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("a_in", "(v.1 as u32)<<16", "(v.0 as u32)<<16"),
            ("a_ret", "A(y,x)", "A(x,y)"),
            ("b_ret", "B(y,x)", "B(y,x^1)"),
            ("d_ret", "D(y,x)", "D(y^1,x)"),
            ("i32_tup", "v.1^9", "v.1^8"),
            ("mixed", "(v.1 as u32)^w", "(v.0 as u32)^w"),
            ("stacked", "(v.b as u32)^w", "(v.a as u32)^w"),
            ("combine", "x.0^y.a", "x.1^y.a"),
            ("signed", "a.0 as i16", "a.0 as u8 as i16"),
            ("alias", "p.y=v.y", "p.y=v.y^1"),
            ("e_copy", "a:v.a^5", "a:v.a^7"),
            ("packed_c_gap", "a:v.a^5", "a:v.a^7"),
            ("packed_c_gap", "b:v.b^9", "b:v.b^8"),
            ("packed_c", "A(v.1,v.0)", "A(v.0,v.1)"),
        ] {
            let p = cverif::rust::parse_text("pairs.rs", &src.replace(old, replacement)).unwrap();
            let mut opts = Options::default();
            opts.only.push(name.into());
            let r = verify(&p, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{target}: {f:?}");
        }
    }
}

#[test]
fn rustc_native_integer_aggregates() {
    let src = r#"#![no_std]
        #[repr(C)] pub struct Byte(pub u8);
        #[repr(C)] pub struct Count(pub i32);
        #[repr(C)] pub struct Huge(pub u64);
        #[repr(C)] pub struct Color {pub r:u8,pub g:u8,pub b:u8}
        #[repr(C)] pub struct Mixed {pub a:u8,pub b:u16,pub c:i32}
        #[repr(C)] pub struct Trio(pub i16, pub u16,pub i16);
        #[repr(C)] pub struct Words(pub i32,pub i32,pub i32,pub i32);
        #[repr(C)] pub struct Large {pub a:u64,pub b:i16,pub c:u32}
        #[unsafe(no_mangle)] pub fn byte(x:Byte)->u8{x.0}
        #[unsafe(no_mangle)] pub fn count(x:Count)->Count{Count(x.0.wrapping_add(5))}
        #[unsafe(no_mangle)] pub fn huge(x:Huge)->Huge{Huge(x.0.swap_bytes())}
        #[unsafe(no_mangle)] pub fn color(v:Color)->Color{Color{r:v.g,g:v.b,b:v.r}}
        #[unsafe(no_mangle)] pub fn color_read(x:u32,v:Color,y:u32)->u32{x^(v.b as u32)^y}
        #[unsafe(no_mangle)] pub fn change(v:Mixed)->Mixed{Mixed{b:v.b^1,c:v.c,a:v.a}}
        #[unsafe(no_mangle)] pub fn mixed_read(v:Mixed)->u32{(v.a as u32)^(v.b as u32)^(v.c as u32)}
        #[unsafe(no_mangle)] pub fn trio(t:Trio)->Trio{Trio(t.2,t.1,t.0)}
        #[unsafe(no_mangle)] pub fn words(w:Words)->Words{Words(w.3,w.2,w.1,w.0)}
        #[unsafe(no_mangle)] pub fn large(v:Large)->Large{Large{a:v.a,b:v.b,c:v.c^5}}
        #[unsafe(no_mangle)] pub fn edge(a:u32,b:u32,c:u32,d:Large,e:u32)->u32{a^b^c^d.c^e}
        #[unsafe(no_mangle)] pub fn alias(v:Words,t:&mut Words)->Words{t.1=v.2;v}
        #[unsafe(no_mangle)] pub fn adjust(mut v:Mixed,z:i32)->Mixed{v.c=z;v}
        #[unsafe(no_mangle)] pub fn rgb(t:(u8,u8,u8))->(u8,u8,u8){(t.2,t.0,t.1)}
        #[unsafe(no_mangle)] pub fn half(t:(u16,i16,u16))->i16{(t.2 as i16)^t.1^(t.0 as i16)}
        #[unsafe(no_mangle)] pub fn full(t:(u32,u32,i32))->(i32,u32,u32){(t.2,t.1,t.0)}
        #[unsafe(no_mangle)] pub fn quad(t:(u32,u32,u32,u32))->u32{let (a,b,c,d)=t; a^b^c^d}
        #[unsafe(no_mangle)] pub fn doubles(t:(u64,i64,u64))->u64{t.2^(t.1 as u64)}
        #[unsafe(no_mangle)] pub fn pairs(v:(u8,u8),c:Color,m:Mixed)->(u32,i32){((v.0^c.r)as u32,m.c)}
        #[unsafe(no_mangle)] pub fn nested(v:Mixed)->(u8,u8,u8){(v.a,v.b as u8,v.c as u8)}
        #[unsafe(no_mangle)] pub extern "C" fn regular(w:Words)->i32{w.2^w.3}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("native-record", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        for f in &report.funcs {
            let records = f.assumes.iter().any(|a| a.contains("native numeric aggregates"));
            assert_eq!(records, f.name != "regular", "{f:?}");
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("huge", "x.0.swap_bytes()", "x.0"),
            ("color", "r:v.g,g:v.b,b:v.r", "r:v.g,g:v.r,b:v.b"),
            ("change", "b:v.b^1", "b:v.b^2"),
            ("trio", "Trio(t.2,t.1,t.0)", "Trio(t.2,t.1,t.2)"),
            ("large", "c:v.c^5", "c:v.c^7"),
            ("edge", "d.c^e", "d.c^a"),
            ("alias", "t.1=v.2", "t.2=v.2"),
            ("rgb", "(t.2,t.0,t.1)", "(t.2,t.1,t.0)"),
            ("half", "(t.2 as i16)^t.1", "(t.2 as i16)^1"),
            ("quad", "a^b^c^d}", "a^b^c}"),
            ("doubles", "t.2^(t.1 as u64)", "t.0^(t.1 as u64)"),
            ("pairs", "v.0^c.r", "v.1^c.r"),
        ] {
            let p = cverif::rust::parse_text("records.rs", &src.replace(old, replacement)).unwrap();
            let mut opts = Options::default();
            opts.only.push(name.into());
            let r = verify(&p, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{target}: {f:?}");
        }
    }
}

#[test]
fn native_record_layout_is_not_guessed() {
    for decl in [
        "struct R(u8,u8,u8);",
        "#[repr(packed)] struct R(u8,u8,u8);",
        "#[repr(C)] struct R(u8,u128,f32);",
        "#[repr(C)] struct R(f32,bool,f32);",
        "#[repr(C)] struct Inner(u64,u64); #[repr(C)] struct R(Inner,u64);",
        "#[repr(C)] struct R([u64;2],u64);",
        "#[repr(C)] struct R(bool,char);",
    ] {
        let src = format!("{decl} #[no_mangle] pub fn f(v:R)->R{{v}}");
        let p = cverif::rust::parse_text("records.rs", &src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{decl}");
    }
    for ty in [
        "(u16,u8,u32)",
        "(u8,f32,u8)",
        "(bool,u16,u16)",
        "((u64,u64),u64)",
        "([u64;2],u64)",
    ] {
        let src = format!("#[no_mangle] pub fn f(v:{ty})->{ty}{{v}}");
        let p = cverif::rust::parse_text("records.rs", &src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{ty}");
    }
}

#[test]
fn rustc_native_doubleword_pairs() {
    let src = r#"#![no_std]
        #[repr(C)] pub struct Amount(pub u64,pub i64);
        #[repr(C)] pub struct Position { pub x:i64, pub y:i64 }
        #[unsafe(no_mangle)] pub fn lo(v:(u64,u64))->u64{v.0}
        #[unsafe(no_mangle)] pub fn hi(v:(u64,u64))->u64{v.1}
        #[unsafe(no_mangle)] pub fn bits(v:(u64,i64))->u64{v.0 ^ (v.1 as u64)}
        #[unsafe(no_mangle)] pub fn signed(a:(i64,u64))->i64{a.0.wrapping_add(a.1 as i64)}
        #[unsafe(no_mangle)] pub fn collect(a:u64,b:i64)->(i64,u64){(b,a)}
        #[unsafe(no_mangle)] pub fn copy(a:(u64,u64))->(u64,u64){a}
        #[unsafe(no_mangle)] pub fn rotate(a:(u64,i64))->(i64,u64){(a.1^4,a.0^7)}
        #[unsafe(no_mangle)] pub fn skip(x:u32,a:(u64,u64),b:u32)->u64{a.0^a.1^(x as u64)^(b as u64)}
        #[unsafe(no_mangle)] pub fn split(x:u64,a:(u64,u64))->u64{x^a.0^a.1}
        #[unsafe(no_mangle)] pub fn stack(a:u32,b:u32,c:u32,d:(u64,u64),e:u32)->u64{d.0^d.1^((a^b^c^e) as u64)}
        #[unsafe(no_mangle)] pub fn aligned(a:u32,b:u32,c:u32,d:u32,e:u32,f:(u64,u64))->u64{f.0^f.1^((a^b^c^d^e) as u64)}
        #[unsafe(no_mangle)] pub fn pairs(a:(u64,u64),b:(u64,u64))->(u64,u64){(a.0^b.0,a.1^b.1)}
        #[unsafe(no_mangle)] pub fn calculate(v:Amount)->u64{v.0 ^ v.1 as u64}
        #[unsafe(no_mangle)] pub fn move_by(a:Position,b:i64)->Position{Position{x:a.y,y:a.x.wrapping_add(b)}}
        #[unsafe(no_mangle)] pub fn write(v:Amount,p:&mut Amount)->Amount{p.0=v.0; Amount(v.0^5,v.1)}
        #[unsafe(no_mangle)] pub fn combo(x:f64,w:(u64,u64),v:f32)->u64{x.to_bits() ^ w.0 ^ w.1 ^ (v.to_bits() as u64)}
        #[unsafe(no_mangle)] pub fn mixed(a:(u8,u16),b:(i64,i64))->(i64,i64){(b.0^(a.0 as i64),b.1^(a.1 as i64))}
        #[unsafe(no_mangle)] pub extern "C" fn c_copy(a:Position)->Position{Position{x:a.x^2,y:a.y^3}}
        #[repr(C)] pub struct Mixed(pub i8,pub u64);
        #[unsafe(no_mangle)] pub fn padded(v:Mixed)->Mixed{Mixed(v.0^3,v.1^4)}
        #[unsafe(no_mangle)] pub fn before(v:(u8,u64))->u64{v.1^(v.0 as u64)}
        #[unsafe(no_mangle)] pub fn after(v:(u64,u16))->u64{v.0^(v.1 as u64)}
        #[unsafe(no_mangle)] pub fn flip(v:(u64,i8))->(i8,u64){(v.1,v.0)}
        #[unsafe(no_mangle)] pub fn stack_mix(a:u32,b:u32,c:u32,d:(u16,u64),e:u32)->u64{d.1^((a^b^c^e^(d.0 as u32))as u64)}
        #[unsafe(no_mangle)] pub fn flip_big(v:(u32,u64))->(u64,u32){(v.1,v.0)}
        // Exhaust VFP registers. The first pair field still fits in core
        // registers after q goes to the stack. The second one spills.
        #[unsafe(no_mangle)] pub fn wide_spill(
            _a:f32,_b:f32,_c:f32,_d:f32,_e:f32,_f:f32,_g:f32,_h:f32,
            _i:f32,_j:f32,_k:f32,_l:f32,_m:f32,_n:f32,_o:f32,_p:f32,
            q:f32,x:u32,y:u32,v:(u64,u64)
        )->u64{v.1^v.0^((x^y^q.to_bits())as u64)}
        #[unsafe(no_mangle)] pub fn narrow_spill(
            _a:f32,_b:f32,_c:f32,_d:f32,_e:f32,_f:f32,_g:f32,_h:f32,
            _i:f32,_j:f32,_k:f32,_l:f32,_m:f32,_n:f32,_o:f32,_p:f32,
            q:f32,x:u32,y:u32,z:u32,v:(u8,u16)
        )->u32{(v.1 as u32)^(v.0 as u32)^x^y^z^q.to_bits()}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("doubleword-pair", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        for f in &report.funcs {
            let pairs = f.assumes.iter().any(|a| a.contains("integer pairs"));
            assert_eq!(pairs, f.name != "c_copy", "{f:?}");
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("lo", "u64{v.0}", "u64{v.1}"),
            ("hi", "u64{v.1}", "u64{v.1^0x100000000}"),
            ("collect", "(b,a)", "(b^1,a)"),
            ("copy", "u64){a}", "u64){(a.1,a.0)}"),
            ("rotate", "a.0^7", "a.0^0x100000007"),
            ("stack", "a^b^c^e)", "a^b^c)"),
            ("aligned", "f.0^f.1", "f.0^f.0"),
            ("pairs", "a.1^b.1", "a.1^b.0"),
            ("move_by", "x:a.y", "x:a.x"),
            ("write", "p.0=v.0", "p.0=v.0^1"),
            ("mixed", "a.1 as i64", "a.0 as i64"),
            ("padded", "v.0^3,v.1^4", "v.0^2,v.1^4"),
            ("padded", "v.0^3,v.1^4", "v.0^3,v.1^0x100000004"),
            ("flip", "(v.1,v.0)", "(v.1,v.0^1)"),
            ("flip_big", "(v.1,v.0)", "(v.1,v.0^1)"),
            ("wide_spill", "v.1^v.0", "v.1^v.1"),
            ("narrow_spill", "v.0 as u32)^x", "v.1 as u32)^x"),
            ("c_copy", "y:a.y^3", "y:a.y^7"),
        ] {
            let p = cverif::rust::parse_text("pairs.rs", &src.replace(old, replacement)).unwrap();
            let mut opts = Options::default();
            opts.only.push(name.into());
            let r = verify(&p, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{target}: {f:?}");
        }
    }
}

#[test]
fn native_doubleword_pair_result_alignment_and_extent() {
    // Store zero when r0 is aligned, or the tested bit in every word.
    let run = |mask: u8, extra: bool| {
        let mut code = vec![
            mask, 0x21, 1, 0x42, 0, 0xd1, 0, 0x21, 1, 0x60, 0x41, 0x60, 0x81, 0x60, 0xc1, 0x60,
        ];
        if extra {
            code.extend([1, 0x61]); // str r1, [r0, #16]
        }
        code.extend([0x70, 0x47]);
        let image = Image::from_raw(&code, 0x1000, "00001000 T f\n").unwrap();
        check(&image, "#[no_mangle] fn f()->(u64,u64){(0,0)}")
            .funcs
            .remove(0)
            .status
    };
    assert_eq!(run(4, false), Status::Proved);
    assert!(matches!(run(8, false), Status::Mismatch(_)));
    assert!(matches!(run(4, true), Status::Mismatch(reason) if reason.contains("outside")));
}

#[test]
fn rust_struct_padding_is_unspecified_on_input_and_ignored_on_return() {
    for abi in ["", "extern \"C\""] {
        let run = |body: &str, code: &[u8]| {
            let src = format!("#[repr(C)] struct R(u8,u16); #[no_mangle] {abi} fn f(x:R)->{body}");
            let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
            check(&image, &src).funcs.remove(0).status
        };
        // Byte 1 of r0 is padding under the C ABI and unused upper bits
        // of the first field under the native ABI. uxth would expose it.
        assert_eq!(run("u32{x.0 as u32}", &[0xc0, 0xb2, 0x70, 0x47]), Status::Proved);
        assert!(matches!(
            run("u32{x.0 as u32}", &[0x80, 0xb2, 0x70, 0x47]),
            Status::Mismatch(_)
        ));
        // Return the input with one bit toggled. Only a changed field
        // value can make the two executions disagree.
        let flip = |bit: u8| run("R{x}", &[1, 0x22, 0x12 | (bit << 6), bit >> 2, 0x50, 0x40, 0x70, 0x47]);
        assert_eq!(flip(8u8), Status::Proved);
        assert!(matches!(flip(1), Status::Mismatch(_)));
    }
}

#[test]
fn rustc_transparent_integer_wrappers() {
    let src = r#"#![no_std]
        #[repr(transparent)] pub struct Byte(pub u8);
        #[repr(transparent)] pub struct Signed(pub i8);
        #[repr(transparent)] pub struct Half(pub u16);
        #[repr(transparent)] pub struct Small(pub i16);
        #[repr(transparent)] pub struct Count(pub i32);
        #[repr(transparent)] pub struct Wide(pub u64);
        #[repr(transparent)] pub struct Huge { pub x: i64 }
        #[unsafe(no_mangle)] pub fn b(v:Byte)->Byte{Byte(v.0.wrapping_add(1))}
        #[unsafe(no_mangle)] pub fn s(v:Signed)->Signed{Signed(v.0^5)}
        #[unsafe(no_mangle)] pub fn h(v:Half)->Half{Half(v.0.rotate_right(8))}
        #[unsafe(no_mangle)] pub fn m(v:Small)->Small{Small(v.0.wrapping_neg())}
        #[unsafe(no_mangle)] pub fn w(v:Count)->Count{Count(v.0.wrapping_mul(3))}
        #[unsafe(no_mangle)] pub fn x(v:Wide)->Wide{Wide(v.0.swap_bytes())}
        #[unsafe(no_mangle)] pub fn g(v:Huge)->Huge{Huge{x:v.x.wrapping_add(1)}}
        #[unsafe(no_mangle)] pub fn u(v:Small)->i64{v.0 as i64}
        #[unsafe(no_mangle)] pub fn q(v:Byte)->u32{v.0 as u32}
        #[unsafe(no_mangle)] pub fn wide(a:Byte,v:Wide,b:Small)->Wide{Wide(v.0^(a.0 as u64)^(b.0 as u64))}
        #[unsafe(no_mangle)] pub extern "C" fn c_b(v:Byte)->Byte{Byte(v.0.wrapping_add(1))}
        #[unsafe(no_mangle)] pub extern "C" fn c_s(v:Signed)->Signed{Signed(v.0^5)}
        #[unsafe(no_mangle)] pub extern "C" fn c_h(v:Half)->Half{Half(v.0.rotate_right(8))}
        #[unsafe(no_mangle)] pub extern "C" fn c_m(v:Small)->Small{Small(v.0.wrapping_neg())}
        #[unsafe(no_mangle)] pub extern "C" fn c_w(v:Count)->Count{Count(v.0.wrapping_mul(3))}
        #[unsafe(no_mangle)] pub extern "C" fn c_x(v:Wide)->Wide{Wide(v.0.swap_bytes())}
        #[unsafe(no_mangle)] pub extern "C" fn c_g(v:Huge)->Huge{Huge{x:v.x.wrapping_add(1)}}
        #[unsafe(no_mangle)] pub extern "C" fn c_u(v:Small)->i64{v.0 as i64}
        #[unsafe(no_mangle)] pub extern "C" fn c_q(v:Byte)->u32{v.0 as u32}
        #[unsafe(no_mangle)] pub extern "C" fn c_wide(a:Byte,v:Wide,b:Small)->Wide{Wide(v.0^(a.0 as u64)^(b.0 as u64))}
        #[repr(C)] pub struct Packet(pub u64);
        #[unsafe(no_mangle)] pub fn from_packet(v:Packet,w:Wide)->Wide{Wide(v.0^w.0)}
        #[unsafe(no_mangle)] pub fn to_packet(v:Packet,w:Wide)->Packet{Packet(v.0^w.0)}
        #[unsafe(no_mangle)] pub fn store(v:Wide,a:Byte,p:&mut Byte)->Wide{p.0=a.0; Wide(v.0^(a.0 as u64))}
        #[unsafe(no_mangle)] pub fn floats(x:f32,b:Byte,w:Wide)->Wide{Wide((x.to_bits() as u64)^(b.0 as u64)^w.0)}
        #[unsafe(no_mangle)] pub fn leak(v:Byte,p:&[u8;4])->u8{p[(v.0&3) as usize]}
        #[inline(always)] fn increment(v:Byte)->Byte{Byte(v.0.wrapping_add(2))}
        #[unsafe(no_mangle)] pub fn caller(x:u8)->u8{let y=increment(Byte(x));y.0}
        #[repr(transparent)] pub struct Boxed<T>(pub T);
        #[unsafe(no_mangle)] pub fn box_int(v:Boxed<u64>)->Boxed<u64>{Boxed::<u64>(v.0.wrapping_sub(5))}
        #[unsafe(no_mangle)] pub fn use_bool(v:Byte,flip:bool)->Byte{if flip{Byte(v.0^8)}else{v}}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("transparent", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        for f in &report.funcs {
            assert!(f.assumes.iter().any(|a| a.contains("repr(transparent)")), "{f:?}");
            let indirect = f.assumes.iter().any(|a| a.contains("native numeric aggregates"));
            assert_eq!(
                indirect,
                matches!(f.name.as_str(), "from_packet" | "to_packet"),
                "{f:?}"
            );
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("b", "v.0.wrapping_add(1)", "v.0.wrapping_add(2)"),
            ("s", "v.0^5", "v.0^6"),
            ("w", "v.0.wrapping_mul(3)", "v.0.wrapping_mul(2)"),
            ("x", "v.0.swap_bytes()", "v.0"),
            ("g", "v.x.wrapping_add(1)", "v.x.wrapping_add(0x100000001)"),
            ("u", "v.0 as i64", "v.0 as u16 as i64"),
            ("wide", "b.0 as u64", "b.0 as u16 as u64"),
            ("c_wide", "a.0 as u64", "a.0 as i8 as u64"),
            ("c_m", "v.0.wrapping_neg()", "v.0"),
            ("c_h", "v.0.rotate_right(8)", "v.0.rotate_right(7)"),
            ("c_g", "v.x.wrapping_add(1)", "v.x.wrapping_add(0x100000001)"),
            ("from_packet", "v.0^w.0", "v.0^v.0"),
            ("to_packet", "v.0^w.0", "w.0^w.0"),
            ("store", "p.0=a.0", "p.0=a.0^1"),
            ("caller", "v.0.wrapping_add(2)", "v.0.wrapping_add(3)"),
            ("box_int", "v.0.wrapping_sub(5)", "v.0.wrapping_sub(4)"),
        ] {
            let p = cverif::rust::parse_text("transparent.rs", &src.replace(old, replacement)).unwrap();
            let mut opts = Options::default();
            opts.only.push(name.into());
            let r = verify(&p, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{target}: {f:?}");
        }
        let p = cverif::rust::parse_text("transparent.rs", src).unwrap();
        let mut opts = Options::default();
        for name in ["leak", "c_q", "x"] {
            opts.only.push(name.into());
            opts.ct.funcs.push((name.into(), vec!["v".into()]));
        }
        let report = verify(&p, &image, &opts);
        assert_eq!(report.funcs.len(), 3);
        for f in report.funcs {
            if f.name == "leak" {
                assert!(matches!(f.status, Status::CtViolation(_)), "{f:?}");
            } else {
                assert_eq!(f.constant_time.as_ref().unwrap().claim, "proved", "{f:?}");
            }
        }
    }
}

#[test]
fn transparent_integers_inherit_the_fields_extension_rules() {
    // bx lr leaves all of r0 untouched. A native caller can supply
    // arbitrary upper bits, and a C caller expects an extended result.
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let run = |ty: &str, abi: &str, body: &str| {
        let src = format!("#[repr(transparent)] struct T({ty}); #[no_mangle] {abi} fn f{body}");
        check(&image, &src).funcs.remove(0).status
    };
    for ty in ["u8", "i8", "u16", "i16"] {
        let input = "(v:T)->u32{v.0 as u32}";
        let output = format!("(v:u32)->T{{T(v as {ty})}}");
        assert!(matches!(run(ty, "", input), Status::Mismatch(_)));
        assert_eq!(run(ty, "extern \"C\"", input), Status::Proved);
        assert_eq!(run(ty, "", &output), Status::Proved);
        assert!(matches!(run(ty, "extern \"C\"", &output), Status::Mismatch(_)));
    }
    for abi in ["", "extern \"C\""] {
        assert_eq!(run("u64", abi, "(x:u64)->T{T(x)}"), Status::Proved);
        assert!(matches!(
            run("u64", abi, "(x:u64)->T{T(x^0x100000000)}"),
            Status::Mismatch(_)
        ));
        for outside in ["char", "[u8;4]", "*const u8"] {
            assert!(matches!(run(outside, abi, "(x:T)->T{x}"), Status::Unsupported(_)));
        }
        let nested = format!(
            "#[repr(transparent)] struct Inner(u32); #[repr(transparent)] struct Outer(Inner); #[no_mangle] {abi} fn f(x:Outer)->Outer{{x}}"
        );
        assert_eq!(check(&image, &nested).funcs[0].status, Status::Proved);
        for rejected in [
            nested.replace("repr(transparent)] struct Inner", "repr(C)] struct Inner"),
            nested.replace("u32", "char"),
            nested.replace("u32", "*const u32"),
            nested.replace("u32", "[u8;4]"),
        ] {
            assert!(
                matches!(check(&image, &rejected).funcs[0].status, Status::Unsupported(_)),
                "{rejected}"
            );
        }
    }
}

#[test]
fn rustc_nested_transparent_wrappers() {
    let src = r#"#![no_std]
        #[repr(transparent)] pub struct Digit(pub i8);
        #[repr(transparent)] pub struct Wrap<T>(pub T);
        #[repr(transparent)] pub struct Short(pub Wrap<Digit>);
        #[repr(transparent)] pub struct Wide(pub u64);
        #[repr(transparent)] pub struct Number {pub word:Wide}
        #[repr(transparent)] pub struct Flag(pub bool);
        #[repr(transparent)] pub struct Bit(pub Flag);
        #[repr(transparent)] pub struct F(pub f32);
        #[repr(transparent)] pub struct Single(pub F);
        #[repr(transparent)] pub struct D(pub f64);
        #[repr(transparent)] pub struct Double(pub D);
        #[unsafe(no_mangle)] pub fn widen(x:Short)->i32{x.0.0.0 as i32}
        #[unsafe(no_mangle)] pub extern "C" fn narrow(x:i32)->Short{Short(Wrap::<Digit>(Digit(x as i8)))}
        #[unsafe(no_mangle)] pub fn combine(a:u32,x:Number,b:u32)->Number{Number{word:Wide(x.word.0^((a^b) as u64))}}
        #[unsafe(no_mangle)] pub extern "C" fn swap(x:Number)->Number{Number{word:Wide(x.word.0.swap_bytes())}}
        #[unsafe(no_mangle)] pub fn test(x:Bit)->u32{x.0.0 as u32}
        #[unsafe(no_mangle)] pub extern "C" fn invert(x:Bit)->Bit{Bit(Flag(!x.0.0))}
        #[unsafe(no_mangle)] pub fn negate(x:Single)->Single{Single(F(-x.0.0))}
        #[unsafe(no_mangle)] pub extern "C" fn save(x:Double,p:&mut Double)->Double{let y=p.0.0;p.0.0=x.0.0;Double(D(y))}
        #[unsafe(no_mangle)] pub fn lookup(x:Number,t:&[u32;4])->u32{t[((x.word.0>>32)&3) as usize]}
        #[unsafe(no_mangle)] pub fn choose(x:Double,y:Single,b:Bit)->Double{if b.0.0{x}else{Double(D(f64::from_bits(y.0.0.to_bits() as u64)))}}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("nested-transparent", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        for f in &report.funcs {
            let assumes = |s: &str| f.assumes.iter().any(|a| a.contains(s));
            assert!(assumes("repr(transparent)"), "{f:?}");
            assert!(!assumes("native numeric aggregates"), "{f:?}");
            assert_eq!(assumes("only the low bits"), f.name == "widen", "{f:?}");
            assert_eq!(
                assumes("64-bit integers use AAPCS"),
                matches!(f.name.as_str(), "combine" | "lookup"),
                "{f:?}"
            );
            assert_eq!(
                assumes("native f32"),
                matches!(f.name.as_str(), "negate" | "choose"),
                "{f:?}"
            );
        }
        proved(report, src);
        for (name, old, changed) in [
            ("widen", "as i32", "as u8 as i32"),
            ("narrow", "x as i8", "(x^1) as i8"),
            ("combine", "a^b", "a|b"),
            ("swap", "x.word.0.swap_bytes()", "x.word.0.swap_bytes()^0x100000000"),
            ("test", "x.0.0", "(!x.0.0)"),
            ("invert", "!x.0.0", "x.0.0"),
            ("negate", "-x.0.0", "x.0.0"),
            ("save", "p.0.0=x.0.0;", ""),
            ("lookup", ">>32", ">>31"),
            ("choose", "if b.0.0", "if !b.0.0"),
        ] {
            changed_function_mismatches(&image, src, name, old, changed);
        }

        // A secret wrapper covers both words, including a table lookup
        // selected only by the upper bits of a nested field.
        let p = cverif::rust::parse_text("numbers.rs", src).unwrap();
        let mut opts = Options::default();
        for name in ["lookup", "swap"] {
            opts.only.push(name.into());
            opts.ct.funcs.push((name.into(), vec!["x".into()]));
        }
        let report = verify(&p, &image, &opts);
        assert_eq!(report.funcs.len(), 2);
        for f in report.funcs {
            if f.name == "lookup" {
                assert!(matches!(f.status, Status::CtViolation(_)), "{f:?}");
            } else {
                assert_eq!(f.constant_time.as_ref().unwrap().claim, "proved", "{f:?}");
            }
        }
    }
}

#[test]
fn rustc_transparent_bool_and_float_wrappers() {
    let src = r#"#![no_std]
        #[repr(transparent)] pub struct Flag(pub bool);
        #[repr(transparent)] pub struct F(pub f32);
        #[repr(transparent)] pub struct D {pub d:f64}
        #[unsafe(no_mangle)] pub fn flip(x:Flag)->Flag{Flag(!x.0)}
        #[unsafe(no_mangle)] pub fn active(a:Flag,b:Flag)->bool{a.0&&b.0}
        #[unsafe(no_mangle)] pub fn bit(x:Flag)->u32{x.0 as u32}
        #[unsafe(no_mangle)] pub fn is_set(x:u32)->Flag{Flag(x!=0)}
        #[unsafe(no_mangle)] pub fn float(v:F)->u32{v.0.to_bits()}
        #[unsafe(no_mangle)] pub fn double(v:D)->u64{v.d.to_bits()}
        #[unsafe(no_mangle)] pub fn as_f(x:u32)->F{F(f32::from_bits(x))}
        #[unsafe(no_mangle)] pub fn as_d(x:u64)->D{D{d:f64::from_bits(x)}}
        #[unsafe(no_mangle)] pub fn neg_f(a:F)->F{F(-a.0)}
        #[unsafe(no_mangle)] pub fn neg_d(a:D)->D{D{d:-a.d}}
        #[unsafe(no_mangle)] pub fn mixed(a:F,b:D,c:Flag)->D{D{d:if c.0{f64::from_bits(a.0.to_bits() as u64)}else{b.d}}}
        #[unsafe(no_mangle)] pub fn select(a:u32,b:F,c:D,d:f32)->u64{(a as u64)^((b.0.to_bits()^d.to_bits()) as u64)^c.d.to_bits()}
        #[unsafe(no_mangle)] pub fn save(a:F,p:&mut F)->F{let prev=p.0;p.0=a.0;F(prev)}
        #[unsafe(no_mangle)] pub fn load(a:D,b:&mut D)->D{let prev=b.d;b.d=a.d;D{d:prev}}
        #[unsafe(no_mangle)] pub extern "C" fn c_flip(x:Flag)->Flag{Flag(!x.0)}
        #[unsafe(no_mangle)] pub extern "C" fn c_active(a:Flag,b:Flag)->bool{a.0&&b.0}
        #[unsafe(no_mangle)] pub extern "C" fn c_bit(x:Flag)->u32{x.0 as u32}
        #[unsafe(no_mangle)] pub extern "C" fn c_is_set(x:u32)->Flag{Flag(x!=0)}
        #[unsafe(no_mangle)] pub extern "C" fn c_float(v:F)->u32{v.0.to_bits()}
        #[unsafe(no_mangle)] pub extern "C" fn c_double(v:D)->u64{v.d.to_bits()}
        #[unsafe(no_mangle)] pub extern "C" fn c_as_f(x:u32)->F{F(f32::from_bits(x))}
        #[unsafe(no_mangle)] pub extern "C" fn c_as_d(x:u64)->D{D{d:f64::from_bits(x)}}
        #[unsafe(no_mangle)] pub extern "C" fn c_neg_f(a:F)->F{F(-a.0)}
        #[unsafe(no_mangle)] pub extern "C" fn c_neg_d(a:D)->D{D{d:-a.d}}
        #[unsafe(no_mangle)] pub extern "C" fn c_mixed(a:F,b:D,c:Flag)->D{D{d:if c.0{f64::from_bits(a.0.to_bits() as u64)}else{b.d}}}
        #[unsafe(no_mangle)] pub extern "C" fn c_select(a:u32,b:F,c:D,d:f32)->u64{(a as u64)^((b.0.to_bits()^d.to_bits()) as u64)^c.d.to_bits()}
        #[unsafe(no_mangle)] pub extern "C" fn c_save(a:F,p:&mut F)->F{let prev=p.0;p.0=a.0;F(prev)}
        #[unsafe(no_mangle)] pub extern "C" fn c_load(a:D,b:&mut D)->D{let prev=b.d;b.d=a.d;D{d:prev}}
        #[unsafe(no_mangle)] pub fn leak(v:F,p:&[u8;4])->u8{p[(v.0.to_bits()&3) as usize]}
        #[unsafe(no_mangle)] pub fn stack(a:u32,b:u32,c:u32,d:u32,x:Flag)->u32{a^b^c^d^(x.0 as u32)}
        #[unsafe(no_mangle)] pub fn spill(_a:D,_b:D,_c:D,_d:D,_e:D,_f:D,_g:D,_h:D,i:F,j:D)->u64{j.d.to_bits()^(i.0.to_bits() as u64)}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("scalar-wrappers", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        let pcs = if image.hard_float { "AAPCS-VFP" } else { "base AAPCS" };
        for f in &report.funcs {
            assert!(f.assumes.iter().any(|a| a.contains("repr(transparent)")), "{f:?}");
            let fp = f.assumes.iter().any(|a| a.contains("native f32") && a.contains(pcs));
            let flag = matches!(f.name.as_str(), "flip" | "active" | "bit" | "is_set" | "stack");
            assert_eq!(fp, !flag && !f.name.starts_with("c_"), "{f:?}");
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("flip", "Flag(!x.0)", "Flag(x.0)"),
            ("c_active", "a.0&&b.0", "a.0||b.0"),
            ("is_set", "Flag(x!=0)", "Flag(x==0)"),
            ("stack", "x.0 as u32", "(!x.0) as u32"),
            ("float", "v.0.to_bits()", "v.0.to_bits()^1"),
            ("c_double", "v.d.to_bits()", "v.d.to_bits()^0x100000000"),
            ("c_as_f", "F(f32::from_bits(x))", "F(f32::from_bits(x^1))"),
            ("as_d", "d:f64::from_bits(x)", "d:f64::from_bits(x^0x100000000)"),
            ("neg_f", "F(-a.0)", "F(a.0)"),
            ("c_neg_d", "d:-a.d", "d:a.d"),
            ("mixed", "if c.0", "if !c.0"),
            ("save", "p.0=a.0;", ""),
            ("c_load", "b.d=a.d;", ""),
            ("spill", "j.d.to_bits()", "j.d.to_bits()^0x100000000"),
        ] {
            let p = cverif::rust::parse_text("wrappers.rs", &src.replace(old, replacement)).unwrap();
            let mut opts = Options::default();
            opts.only.push(name.into());
            let r = verify(&p, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{target}: {f:?}");
        }
        let p = cverif::rust::parse_text("wrappers.rs", src).unwrap();
        let mut opts = Options::default();
        for name in ["leak", "float", "double"] {
            opts.only.push(name.into());
            opts.ct.funcs.push((name.into(), vec!["v".into()]));
        }
        let report = verify(&p, &image, &opts);
        assert_eq!(report.funcs.len(), 3);
        for f in report.funcs {
            if f.name == "leak" {
                assert!(matches!(f.status, Status::CtViolation(_)), "{f:?}");
            } else {
                assert_eq!(f.constant_time.as_ref().unwrap().claim, "proved", "{f:?}");
            }
        }
    }
}

#[test]
fn transparent_bool_requires_a_full_zero_or_one() {
    for abi in ["", "extern \"C\""] {
        let run = |body: &str, code: &[u8]| {
            let src = format!("#[repr(transparent)] struct Flag(bool); #[no_mangle] {abi} fn f{body}");
            let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
            check(&image, &src).funcs.remove(0).status
        };
        // The caller has already extended the argument, so bx lr suffices.
        assert_eq!(run("(v:Flag)->u32{v.0 as u32}", &[0x70, 0x47]), Status::Proved);
        let returns = |n| run("()->Flag{Flag(false)}", &[n, 0x20, 0x70, 0x47]);
        assert_eq!(returns(0), Status::Proved);
        assert!(matches!(returns(2), Status::Mismatch(_)));
        // Bit 8 must also be zero even though the field occupies one byte.
        assert!(matches!(
            run("()->Flag{Flag(false)}", &[1, 0x20, 0, 2, 0x70, 0x47]),
            Status::Mismatch(_)
        ));
    }
}

#[test]
fn rustc_numeric_methods_through_references() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn change(x:&mut u16) { *x = x.to_be(); }
        #[unsafe(no_mangle)] pub fn word(x:&u32)->u32 { x.to_le() }
        #[unsafe(no_mangle)] pub fn wide(x:&u64)->u64 { x.swap_bytes() }
        #[unsafe(no_mangle)] pub fn byte(x:&u8)->u8 { x.wrapping_add(3) }
        #[unsafe(no_mangle)] pub fn bits(x:&f32)->u32 { x.to_bits() }
        #[unsafe(no_mangle)] pub fn bits64(x:&mut f64)->u64 { x.to_bits() }
    "#;
    let Some(image) = compile("numeric-refs", src, "thumbv7em-none-eabi", false) else {
        return;
    };
    proved(check(&image, src), src);
    let other = src
        .replace("x.to_be()", "x.to_le()")
        .replace("x.to_bits()", "x.abs().to_bits()");
    let report = check(&image, &other);
    for name in ["change", "bits", "bits64"] {
        let function = report.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(function.status, Status::Mismatch(_)), "{function:?}");
    }
}

#[test]
fn a_trait_on_the_reference_can_override_the_number() {
    let src = "#[no_mangle] fn f(x:&u32)->u32 { x.to_le() }";
    let load = Image::from_raw(&[0, 0x68, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    assert_eq!(check(&load, src).funcs[0].status, Status::Proved);
    for prefix in [
        "trait T { fn to_le(self)->u32; } impl T for &u32 { fn to_le(self)->u32 { 0 } }",
        "trait T { fn r#to_le(&self)->u32; }",
        "use external::Extension;",
        "use external::Extension as _;",
    ] {
        let report = check(&load, &format!("{prefix} {src}"));
        assert!(matches!(report.funcs[0].status, Status::Unsupported(_)), "{prefix}");
    }
}

#[test]
fn rustc_native_float_pairs() {
    let src = r#"#![no_std]
        #[repr(C)] pub struct Pair(pub f32,pub f32);
        #[repr(C)] pub struct Vec2(pub f64,pub f64);
        #[unsafe(no_mangle)] pub fn ff(v:(f32,f32))->(f32,f32){(v.1,v.0)}
        #[unsafe(no_mangle)] pub fn dd(v:(f64,f64))->(f64,f64){(v.1,v.0)}
        #[unsafe(no_mangle)] pub fn fi(v:(f32,i32))->(i32,f32){(v.1,v.0)}
        #[unsafe(no_mangle)] pub fn ifi(v:(i8,f32))->(f32,i8){(v.1,v.0)}
        #[unsafe(no_mangle)] pub fn fu(v:(f32,u16))->(u16,f32){(v.1,v.0)}
        #[unsafe(no_mangle)] pub fn fd(v:(f32,f64))->(f64,f32){(v.1,v.0)}
        #[unsafe(no_mangle)] pub fn df(v:(f64,f32))->(f32,f64){(v.1,v.0)}
        #[unsafe(no_mangle)] pub fn di(v:(i64,f64))->(f64,i64){(v.1,v.0)}
        #[unsafe(no_mangle)] pub fn sd(v:Vec2)->Vec2{Vec2(v.1,-v.0)}
        #[unsafe(no_mangle)] pub fn sf(v:Pair)->Pair{Pair(-v.1,v.0)}
        #[repr(C)] pub struct Mix {pub value:f32,pub tag:u8}
        #[repr(C)] pub struct Other {pub tag:i16,pub value:f64}
        #[unsafe(no_mangle)] pub fn blank(a:f32,b:f32)->(f32,f32){(a,b)}
        #[unsafe(no_mangle)] pub fn marked(a:Mix)->Mix{Mix{value:-a.value,tag:a.tag^3}}
        #[unsafe(no_mangle)] pub fn other(a:Other)->Other{Other{value:-a.value,tag:a.tag^5}}
        #[unsafe(no_mangle)] pub fn stack(a:u32,b:u32,c:u32,d:u32,x:(f32,u16),y:(f64,u8))->u32{a^b^c^d^x.0.to_bits()^(x.1 as u32)^(y.1 as u32)^(y.0.to_bits() as u32)}
        #[unsafe(no_mangle)] pub fn gap(a:f32,b:(f64,f32))->(f32,f32){(b.1,a)}
        #[unsafe(no_mangle)] pub fn stacked(_a:f64,_b:f64,_c:f64,_d:f64,_e:f64,_f:f64,_g:f64,a:f32,b:(f32,f32))->u32{a.to_bits()^b.0.to_bits()^b.1.to_bits()}
        #[unsafe(no_mangle)] pub fn mark(a:u8,b:f32)->(u8,f32){(a,b)}
        #[unsafe(no_mangle)] pub fn reverse(a:u32,b:f32)->(f32,u32){(b,a)}
        #[unsafe(no_mangle)] pub fn read(v:(f32,f32))->u32{v.0.to_bits()^v.1.to_bits()}
        #[unsafe(no_mangle)] pub fn old(p:&mut Pair,v:Pair)->Pair{let r=Pair(p.0,p.1);*p=v;r}
        #[unsafe(no_mangle)] pub fn comb(v:(i16,i32),w:(f64,u8))->(i16,f32){(v.0^(w.1 as i16),f32::from_bits((w.0.to_bits() as u32)^(v.1 as u32)))}
        #[unsafe(no_mangle)] pub fn leak(v:(f32,u8),p:&[u8;4])->u8{p[(v.0.to_bits()&3) as usize]}
        #[unsafe(no_mangle)] pub fn signed(a:(f32,i16))->i32{a.1 as i32}
        #[unsafe(no_mangle)] pub extern "C" fn c_vec(v:Vec2)->Vec2{Vec2(v.1,v.0)}
        #[unsafe(no_mangle)] pub extern "C" fn c_pair(v:Pair)->Pair{Pair(v.1,v.0)}
        #[unsafe(no_mangle)] pub extern "C" fn c_mix(v:Mix)->Mix{Mix{value:-v.value,tag:v.tag^3}}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("float-pairs", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        let registers = if image.hard_float {
            "separate core and VFP registers"
        } else {
            "r0 and r1"
        };
        for f in &report.funcs {
            let fp_pair = f
                .assumes
                .iter()
                .any(|a| a.contains("pairs with floats") && a.contains(registers));
            assert_eq!(fp_pair, !f.name.starts_with("c_"), "{f:?}");
            let int_pair = f.assumes.iter().any(|a| a.contains("integer pairs"));
            assert_eq!(int_pair, f.name == "comb", "{f:?}");
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("ff", "(v.1,v.0)", "(v.1,-v.0)"),
            ("dd", "(v.1,v.0)", "(v.0,v.1)"),
            ("fi", "(v.1,v.0)", "(v.1^1,v.0)"),
            ("ifi", "(v.1,v.0)", "(v.1,v.0^1)"),
            ("fu", "(v.1,v.0)", "(v.1,-v.0)"),
            ("df", "(v.1,v.0)", "(-v.1,v.0)"),
            ("di", "(v.1,v.0)", "(v.1,v.0^0x100000000)"),
            ("sd", "Vec2(v.1,-v.0)", "Vec2(v.1,v.0)"),
            ("sf", "Pair(-v.1,v.0)", "Pair(v.1,v.0)"),
            ("marked", "tag:a.tag^3", "tag:a.tag^2"),
            ("other", "value:-a.value", "value:a.value"),
            ("stack", "y.1 as u32", "x.1 as u32"),
            ("gap", "b.1,a", "a,b.1"),
            ("stacked", "b.1.to_bits()", "b.0.to_bits()"),
            ("old", "*p=v;r", "r"),
            ("comb", "v.0^(w.1 as i16)", "v.0"),
            ("c_vec", "Vec2(v.1,v.0)", "Vec2(v.0,v.1)"),
            ("c_pair", "Pair(v.1,v.0)", "Pair(v.0,v.1)"),
            ("c_mix", "tag:v.tag^3", "tag:v.tag^7"),
        ] {
            changed_function_mismatches(&image, src, name, old, replacement);
        }
        let p = cverif::rust::parse_text("pairs.rs", src).unwrap();
        let mut opts = Options::default();
        for name in ["read", "leak"] {
            opts.only.push(name.into());
            opts.ct.funcs.push((name.into(), vec!["v".into()]));
        }
        let report = verify(&p, &image, &opts);
        assert_eq!(report.funcs.len(), 2);
        for f in report.funcs {
            if f.name == "leak" {
                assert!(matches!(f.status, Status::CtViolation(_)), "{f:?}");
            } else {
                assert_eq!(f.constant_time.as_ref().unwrap().claim, "proved", "{f:?}");
            }
        }
    }
}

#[test]
fn mixed_float_pairs_keep_register_banks_separate() {
    // bx lr returns the inputs unchanged. Under AAPCS-VFP swapping a
    // float and an integer leaves each result in its original register.
    let mut image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let src = "#[no_mangle] fn f(x:(f32,u32))->(u32,f32){(x.1,x.0)}";
    assert!(matches!(check(&image, src).funcs[0].status, Status::Mismatch(_)));
    image.hard_float = true;
    assert_eq!(check(&image, src).funcs[0].status, Status::Proved);
    for wrong in ["(x.1,-x.0)", "(x.1^1,x.0)"] {
        assert!(matches!(
            check(&image, &src.replace("(x.1,x.0)", wrong)).funcs[0].status,
            Status::Mismatch(_)
        ));
    }
}

#[test]
fn rustc_native_int128_by_value() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn widen(x:i32)->i128{x as i128}
        #[unsafe(no_mangle)] pub fn low(x:u128)->u64{x as u64}
        #[unsafe(no_mangle)] pub fn high(x:u128)->u64{(x>>64) as u64}
        #[unsafe(no_mangle)] pub fn next(x:u128)->u128{x.wrapping_add(1)}
        #[unsafe(no_mangle)] pub fn odd(x:u32,y:u128)->u64{x as u64 ^ (y>>64) as u64 ^ y as u64}
        #[unsafe(no_mangle)] pub fn mix(x:u128,y:u128)->u128{x^y}
        #[unsafe(no_mangle)] pub fn array(x:u128)->[u8;16]{x.to_le_bytes()}
        #[unsafe(no_mangle)] pub fn scalar(b:[u8;16])->u128{u128::from_le_bytes(b)}
        #[unsafe(no_mangle)] pub fn rotated(x:i128)->i128{x.rotate_right(32)}
        #[unsafe(no_mangle)] pub fn negative(x:i128)->bool{x<0}
        #[unsafe(no_mangle)] pub fn last(a:u32,b:u32,c:u32,d:u128,e:u32)->u32{
            a ^ b ^ c ^ (d>>96) as u32 ^ e
        }
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("int128-abi", src, target, false) else {
            continue;
        };
        let r = check(&image, src);
        assert_eq!(r.funcs.len(), 11);
        for f in &r.funcs {
            assert!(f.assumes.iter().any(|s| s.contains("128-bit")), "{f:?}");
        }
        proved(r, src);
        let changed = src
            .replace("x as i128", "x as u32 as i128")
            .replace("x>>64", "x>>63")
            .replace("wrapping_add(1)", "wrapping_add(2)")
            .replace("x^y", "x^y^1")
            .replace("le_bytes", "be_bytes")
            .replace("d>>96", "d>>95")
            .replace("x<0", "x<=0");
        let r = check(&image, &changed);
        for name in ["widen", "high", "next", "mix", "array", "scalar", "last", "negative"] {
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{target}: {f:?}");
        }
    }
}

#[test]
fn rustc_int128_addresses_and_layout() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn load(p:&u128)->u128{*p}
        #[unsafe(no_mangle)] pub fn store(p:&mut i128, n:i128){*p=n;}
        #[unsafe(no_mangle)] pub fn update(p:&mut u128){*p ^= 1u128 << 112;}
        #[unsafe(no_mangle)] pub fn once(p:*mut u128)->u32 {
            let mut k = 0u32;
            unsafe { *p.add({k+=1; 0}) ^= { k+=1; k as u128 }; }
            k
        }
        #[unsafe(no_mangle)] pub fn raw(p:*const i128)->i64{unsafe{(*p >> 64) as i64}}
        #[unsafe(no_mangle)] pub fn local(x:u64)->u64{let v = x as u128; let p = &v; *p as u64}
        #[unsafe(no_mangle)] pub fn at(p:*const u128)->u128{unsafe{p.add(2).read()}}
        #[unsafe(no_mangle)] pub fn init(p:*mut u8, x:u128){unsafe{p.cast::<u128>().write(x);}}
        #[unsafe(no_mangle)] pub fn size()->usize{core::mem::size_of::<u128>()}
        #[unsafe(no_mangle)] pub fn alignment()->usize{core::mem::align_of::<i128>()}
        #[unsafe(no_mangle)] pub extern "C" fn low(x:&u128)->u64{*x as u64}
    "#;
    let Some(image) = compile("int128-memory", src, "thumbv7em-none-eabi", false) else {
        return;
    };
    proved(check(&image, src), src);
    let changed = src
        .replace("*p=n;", "*p=n^1;")
        .replace("<< 112", "<< 113")
        .replace("p.add(2)", "p.add(1)")
        .replace(".write(x)", ".write(x ^ 1)")
        .replace("size_of::<u128>", "size_of::<u64>")
        .replace("align_of::<i128>", "align_of::<u32>");
    let r = check(&image, &changed);
    for name in ["store", "update", "at", "init", "size", "alignment"] {
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn rustc_int128_unaligned_accesses() {
    let src = r#"#![no_std]
        use core::ptr;
        #[unsafe(no_mangle)] pub fn read_u(p:*const u8)->u128 { unsafe { p.cast::<u128>().read_unaligned() } }
        #[unsafe(no_mangle)] pub fn read_i(p:*const i128)->i64 { unsafe { (ptr::read_unaligned::<i128>(p) >> 64) as i64 } }
        #[unsafe(no_mangle)] pub fn write_i(p:*mut i128, x:i128) { unsafe { p.write_unaligned(x); } }
        #[unsafe(no_mangle)] pub fn write_u(p:*mut u8, x:u128) { unsafe { ptr::write_unaligned(p.cast::<u128>(), x); } }
        #[unsafe(no_mangle)] pub fn shifted(p:*mut u8) { unsafe { p.add(1).cast::<u128>().write_unaligned(p.cast::<u128>().read_unaligned()) } }
        #[unsafe(no_mangle)] pub fn once(p:*mut u8)->u32 { let mut n=0u32; unsafe { p.add({n+=1;0}).cast::<u128>().write_unaligned({n+=1;n as u128}); } n }
    "#;
    let Some(image) = compile("int128-unaligned", src, "thumbv7em-none-eabi", false) else {
        return;
    };
    proved(check(&image, src), src);
    for (name, old, replacement) in [
        // The first two changes differ only for odd addresses. Assuming
        // natural alignment on either limb would hide the mismatch.
        (
            "read_u",
            "read_unaligned()",
            "read_unaligned() ^ (p.addr() as u128 & 1)",
        ),
        (
            "write_i",
            "write_unaligned(x)",
            "write_unaligned(x ^ ((p.addr() as i128 & 1) << 120))",
        ),
        ("read_i", ">> 64", ">> 63"),
        ("write_u", ", x);", ", x ^ 1);"),
        ("shifted", "p.add(1)", "p.add(0)"),
        ("once", "{n+=1;0}", "{n+=2;0}"),
    ] {
        changed_function_mismatches(&image, src, name, old, replacement);
    }
}

#[test]
fn rustc_overlapping_integer_and_record_views() {
    let src = r#"#![no_std]
        use core::ptr;
        #[repr(C)] pub struct Pair(u32, u32);
        #[unsafe(no_mangle)] pub fn copy_u(p:*mut u128, q:*const u128) {
            unsafe { p.write(q.read()); }
        }
        #[unsafe(no_mangle)] pub fn assign(p:*mut i128, q:*const i128) {
            unsafe { *p = *q; }
        }
        #[unsafe(no_mangle)] pub fn combine(p:&u128, q:&u128) -> u128 {
            *p ^ *q
        }
        #[unsafe(no_mangle)] pub fn words(p:*mut [u32;2], q:*const [u32;2]) {
            unsafe { ptr::write(p, ptr::read(q)); }
        }
        #[unsafe(no_mangle)] pub fn shared(p:&Pair, q:&Pair) -> u32 {
            p.0 ^ q.1
        }
        #[unsafe(no_mangle)] pub fn bytes(p:*mut u8, q:*const u8) {
            unsafe { p.cast::<u128>().write_unaligned(q.cast::<u128>().read_unaligned()); }
        }
    "#;
    let target = "thumbv7em-none-eabi";
    let Some(image) = compile("record-overlap", src, target, false) else {
        return;
    };
    proved(check(&image, src), src);

    // Change only the binary. Each difference requires a partial
    // overlap. On Thumb a 16-byte integer has 8-byte alignment, so
    // addresses eight bytes apart are valid even for ordinary reads.
    let changed = src
        .replace(
            "q.read()",
            "q.read() ^ ((p.addr().wrapping_sub(q.addr()) == 8) as u128)",
        )
        .replace(
            "*p = *q;",
            "*p = *q ^ ((p.addr().wrapping_sub(q.addr()) == 8) as i128);",
        )
        .replace(
            "*p ^ *q",
            "*p ^ *q ^ ((ptr::from_ref(p).addr().wrapping_sub(ptr::from_ref(q).addr()) == 8) as u128)",
        )
        .replace(
            "ptr::write(p, ptr::read(q));",
            "let mut x = ptr::read(q); x[0] ^= (p.addr().wrapping_sub(q.addr()) == 4) as u32; ptr::write(p, x);",
        )
        .replace(
            "p.0 ^ q.1",
            "p.0 ^ q.1 ^ ((ptr::from_ref(p).addr().wrapping_sub(ptr::from_ref(q).addr()) == 4) as u32)",
        )
        .replace(
            "read_unaligned()",
            "read_unaligned() ^ ((p.addr().wrapping_sub(q.addr()) == 1) as u128)",
        );
    let bad = compile("record-overlap-mutant", &changed, target, false).unwrap();
    let r = check(&bad, src);
    assert_eq!(r.funcs.len(), 6);
    for f in &r.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn rustc_int128_arrays_and_slices() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn safe(a:&[u128])->u128 {
            if a.len() >= 2 { a[1] } else { 17u128 }
        }
        #[unsafe(no_mangle)] pub fn flip(a:&mut [u128;2]) { a.reverse(); }
        #[unsafe(no_mangle)] pub fn fill(a:&mut [i128;2], x:i128) { a.fill(x); }
        #[unsafe(no_mangle)] pub fn copy(a:&mut [i128;3]) { a.copy_within(0..1,1); }
        #[unsafe(no_mangle)] pub fn from_be(x:&u128)->u128 { x.to_be() }
        #[unsafe(no_mangle)] pub fn by_value(x:[u128;2])->u128 { x[0]^x[1] }
        #[unsafe(no_mangle)] pub fn repeat(x:u128)->[u128;2] { [x;2] }
        #[unsafe(no_mangle)] pub fn reset(x:&mut [u128]) {
            if x.len() > 2 { x[2] ^= 1u128 << 126; }
        }
    "#;
    let Some(image) = compile("int128-slice", src, "thumbv7em-none-eabi", false) else {
        return;
    };
    proved(check(&image, src), src);
    let changed = src
        .replace("a[1]", "a[0]")
        .replace("a.reverse()", "a.swap(1,1)")
        .replace("a.fill(x)", "a.fill(x^1)")
        .replace("0..1,1", "0..1,0")
        .replace("x.to_be()", "x.to_le()")
        .replace("x[0]^x[1]", "x[0]|x[1]")
        .replace("[x;2]", "[x^1;2]")
        .replace("<< 126", "<< 125");
    let r = check(&image, &changed);
    for f in &r.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
    let unsafe_index = check(&image, &src.replace("a.len() >= 2", "a.len() >= 1"));
    let f = unsafe_index.funcs.iter().find(|f| f.name == "safe").unwrap();
    assert!(matches!(f.status, Status::Unsupported(_)), "{f:?}");
}

#[test]
fn rustc_nonzero_words_and_optional_words() {
    let src = r#"#![no_std]
        use core::num::{NonZeroU32,NonZeroI32 as Nz};
        type U = NonZeroU32;
        #[unsafe(no_mangle)] pub fn new_u(x:u32)->Option<NonZeroU32>{NonZeroU32::new(x)}
        #[unsafe(no_mangle)] pub fn new_i(x:i32)->Option<Nz>{Nz::new(x)}
        #[unsafe(no_mangle)] pub fn get_u(x:NonZeroU32)->u32{x.get()}
        #[unsafe(no_mangle)] pub fn get_i(x:Nz)->i32{x.get()}
        #[unsafe(no_mangle)] pub fn some(x:U)->Option<U>{Some(x)}
        #[unsafe(no_mangle)] pub fn none()->Option<U>{None}
        #[unsafe(no_mangle)] pub fn sure(x:NonZeroU32)->bool{x.get()!=0}
        #[unsafe(no_mangle)] pub fn test_u(x:Option<U>)->bool{x.is_some()}
        #[unsafe(no_mangle)] pub fn test_i(x:Option<Nz>)->bool{x.is_none()}
        #[unsafe(no_mangle)] pub fn mandatory(x:Option<Nz>,y:Nz)->Nz{x.unwrap_or(y)}
        #[unsafe(no_mangle)] pub fn mapped(x:Option<U>)->u32{x.map_or(7,|v|v.get())}
        #[unsafe(no_mangle)] pub fn pick(x:i32)->i32{match Nz::new(x){Some(v)=>v.get(),None=>-7}}
        #[unsafe(no_mangle)] pub fn via_if(x:u32)->u32{if let Some(v)=U::new(x){v.get()}else{13}}
        #[unsafe(no_mangle)] pub fn guarded(x:u32)->U{U::new(x|1).unwrap()}
        #[unsafe(no_mangle)] pub fn try_it(x:u32)->Option<U>{let v=U::new(x)?;U::new(v.get()^3)}
        #[unsafe(no_mangle)] pub fn stable(x:U)->U{U::new(x.get()).unwrap()}
        #[unsafe(no_mangle)] pub fn absolute(x:core::num::NonZeroI32)->i32{core::num::NonZeroI32::get(x)}
        #[unsafe(no_mangle)] pub fn choose(x:Option<U>,b:bool)->Option<U>{if b{x}else{None}}
        #[unsafe(no_mangle)] pub fn falls(x:u32)->U{U::new(x).unwrap_or(U::MIN)}
        #[unsafe(no_mangle)] pub fn maximum()->Nz{Nz::MAX}
        #[unsafe(no_mangle)] pub fn minimum()->Nz{Nz::MIN}
        #[unsafe(no_mangle)] pub fn compare(x:Nz,y:Nz)->bool{x<y}
        #[unsafe(no_mangle)] pub fn stack(a:u32,b:u32,c:u32,d:u32,x:Option<U>,y:U)->u32{a^b^c^d^x.unwrap_or(y).get()}
        #[unsafe(no_mangle)] pub fn borrowed(x:&U)->u32{x.get()}
        #[unsafe(no_mangle)] pub fn borrowed_valid(x:&U)->bool{x.get()!=0}
        #[unsafe(no_mangle)] pub fn alias(x:U)->u32{U::get(x)}
        #[unsafe(no_mangle)] pub fn annotated(x:u32)->u32{let y:Option<U> =U::new(x);y.map_or(2,|v|v.get())}
        #[unsafe(no_mangle)] pub fn eager(p:&mut u32)->Option<U>{U::new({let a=*p;*p=a.wrapping_add(1);a})}
        #[unsafe(no_mangle)] pub extern "C" fn c_new_u(x:u32)->Option<U>{U::new(x)}
        #[unsafe(no_mangle)] pub extern "C" fn c_get_i(x:Nz)->i32{x.get()}
        #[unsafe(no_mangle)] pub fn lt_u(x:Option<U>,y:Option<U>)->bool{x<y}
        #[unsafe(no_mangle)] pub fn lt_i(x:Option<Nz>,y:Option<Nz>)->bool{x<y}
        #[unsafe(no_mangle)] pub fn eq_i(x:Option<Nz>,y:Option<Nz>)->bool{x==y}
        #[unsafe(no_mangle)] pub fn le_i(x:Option<Nz>,y:Option<Nz>)->bool{x<=y}
        #[unsafe(no_mangle)] pub fn gt_i(x:Option<Nz>,y:Option<Nz>)->bool{x>y}
        #[unsafe(no_mangle)] pub fn sign(x:Nz)->i64{x.get() as i64}
        #[unsafe(no_mangle)] pub fn chain(x:Option<U>)->Option<U>{x.and_then(|v|U::new(v.get()^1))}
        #[unsafe(no_mangle)] pub fn map(x:Option<Nz>)->Option<Nz>{x.map(|v|v)}
        #[unsafe(no_mangle)] pub fn valid(x:u32)->bool{NonZeroU32::new(x).is_some()}
        #[unsafe(no_mangle)] pub fn store(x:&mut U,y:U)->U{let previous=*x;*x=y;previous}
        #[unsafe(no_mangle)] pub fn event(x:U,p:&mut u32)->U{Some(x).unwrap_or({*p=6;U::MIN})}
        #[unsafe(no_mangle)] pub fn stack_nonzero(a:u32,b:u32,c:u32,d:u32,e:U)->bool{a^b^c^d!=0||e.get()!=0}
        #[unsafe(no_mangle)] pub fn raw_none(x:u32)->Option<U>{U::new(x^x)}
        #[unsafe(no_mangle)] pub fn copy(x:&U,b:bool)->Option<U>{(if b{Some(x)}else{None}).copied()}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("nonzero", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        for f in &report.funcs {
            let required = f.assumes.iter().any(|a| a.contains("one nonzero integer"));
            let optional = f.assumes.iter().any(|a| a.contains("zero for None"));
            match f.name.as_str() {
                "get_u" | "sure" | "c_get_i" | "stack_nonzero" | "borrowed_valid" => {
                    assert!(required && !optional, "{f:?}")
                }
                "new_u" | "test_i" | "none" | "c_new_u" | "lt_i" => assert!(optional && !required, "{f:?}"),
                "mandatory" | "some" | "stack" => assert!(required && optional, "{f:?}"),
                _ => {}
            }
            assert!(
                !f.assumes.iter().any(|a| a.contains("Option and Result word pairs")),
                "{f:?}"
            );
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("new_u", "new(x)", "new(x^1)"),
            ("get_u", "x.get()", "x.get()^0x80000000"),
            ("none", "None", "Some(U::MIN)"),
            ("test_u", "is_some", "is_none"),
            ("test_i", "is_none", "is_some"),
            ("mandatory", "unwrap_or(y)", "unwrap_or(Nz::MIN)"),
            ("mapped", "map_or(7", "map_or(8"),
            ("pick", "None=>-7", "None=>-8"),
            ("guarded", "x|1", "x|3"),
            ("try_it", "^3", "^4"),
            ("maximum", "Nz::MAX", "Nz::MIN"),
            ("minimum", "Nz::MIN", "Nz::MAX"),
            ("compare", "x<y", "x<=y"),
            ("stack", "x.unwrap_or(y).get()", "y.get()"),
            ("eager", "*p=a.wrapping_add(1);", ""),
            ("c_new_u", "U::new(x)", "U::new(x^1)"),
            ("c_get_i", "x.get()", "x.get()^1"),
            ("lt_i", "x<y", "x<=y"),
            ("sign", "x.get() as i64", "x.get() as u32 as i64"),
            ("store", "*x=y;", ""),
            ("event", "*p=6;", ""),
            ("copy", "if b", "if !b"),
        ] {
            changed_function_mismatches(&image, src, name, old, replacement);
        }
    }
}

#[test]
fn nonzero_checks_bare_words_and_preserves_zero_for_none() {
    let id = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let zero = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let one = Image::from_raw(&[1, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for (nz, raw) in [("NonZeroU32", "u32"), ("NonZeroI32", "i32")] {
        for abi in ["", "extern \"C\""] {
            let run = |image, body: &str| {
                let src = format!("use core::num::{nz} as N; #[no_mangle] {abi} fn f{body}");
                check(image, &src).funcs.remove(0).status
            };
            assert_eq!(run(&one, "(x:N)->bool{x.get()!=0}"), Status::Proved);
            assert_eq!(run(&id, "(x:Option<N>)->Option<N>{x}"), Status::Proved);
            assert_eq!(run(&zero, "()->Option<N>{None}"), Status::Proved);
            assert!(matches!(
                run(&one, "(x:Option<N>)->bool{x.is_some()}"),
                Status::Mismatch(_)
            ));
            assert!(matches!(
                run(&one, &format!("(x:{raw})->bool{{x!=0}}")),
                Status::Mismatch(_)
            ));
            let invalid = run(&zero, "(x:N)->N{x}");
            assert!(
                matches!(&invalid, Status::Mismatch(reason) if reason.contains("NonZero result validity")),
                "{invalid:?}"
            );
            let fallible = run(&id, &format!("(x:{raw})->N{{N::new(x).unwrap()}}"));
            assert_ne!(fallible, Status::Proved);
        }
    }
}

#[test]
fn nonzero_requires_known_types_and_unambiguous_methods() {
    let id = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for decl in [
        "fn f(x:Option<Option<N>>)->Option<Option<N>>{x}",
        "fn f(x:core::num::NonZeroU128)->core::num::NonZeroU128{x}",
        "fn f(x:vendor::num::NonZeroU32)->vendor::num::NonZeroU32{x}",
        "extern \"C\" fn f(x:Option<u32>)->Option<u32>{x}",
        "fn f(x:u32)->N{unsafe{N::new_unchecked(x)}}",
    ] {
        let src = format!("use core::num::NonZeroU32 as N; #[no_mangle] {decl}");
        let status = check(&id, &src).funcs.remove(0).status;
        assert!(matches!(status, Status::Unsupported(_)), "{decl}: {status:?}");
    }
    let wrapper = "use core::num::NonZeroU32 as N; #[repr(transparent)] struct Wrapper(N);
                   #[no_mangle] fn f(x:Wrapper)->Wrapper{x}";
    assert!(matches!(check(&id, wrapper).funcs[0].status, Status::Unsupported(_)));
    let shadow = r#"mod core {pub mod num {
        #[repr(transparent)] pub struct NonZeroU32(pub u32);
        impl NonZeroU32 { pub fn get(self)->u32 {self.0^1} }
    }}
    #[no_mangle] fn f(x:core::num::NonZeroU32)->u32{x.get()}"#;
    assert_ne!(check(&id, shadow).funcs[0].status, Status::Proved);
    let load = Image::from_raw(&[0, 0x68, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let src = "use core::num::NonZeroU32 as N; #[no_mangle] fn f(x:&N)->u32{x.get()}";
    assert_eq!(check(&load, src).funcs[0].status, Status::Proved);
    for prefix in [
        "trait T { fn get(self)->u32; } impl T for &N {fn get(self)->u32{17}}",
        "use unknown::Trait;",
        "use unknown::Trait as _;",
    ] {
        let status = check(&load, &format!("{prefix} {src}")).funcs.remove(0).status;
        assert!(matches!(status, Status::Unsupported(_)), "{prefix}: {status:?}");
    }
}

#[test]
fn rustc_qualified_primitive_operations() {
    let src = r#"#![no_std]
        type Word = u32;
        mod u32 { pub fn rotate_left(x:u32, _:u32)->u32 { x^15 } }
        #[unsafe(no_mangle)] pub fn rot(x:u32) -> u32 { <u32>::rotate_left(x, 7) }
        #[unsafe(no_mangle)] pub fn through_alias(x:u32) -> u32 { <Word>::rotate_right(x, 9) }
        #[unsafe(no_mangle)] pub fn mul(x:u16) -> u16 { u16::wrapping_mul(5, x) }
        #[unsafe(no_mangle)] pub fn ext(x:u8) -> u16 { <u16>::from_be_bytes([x, 42]) }
        #[unsafe(no_mangle)] pub fn wide(x:u128) -> u128 { u128::wrapping_add(x, 5) }
        #[unsafe(no_mangle)] pub fn convert(x:f32) -> u32 { <f32>::to_bits(x) }
        #[unsafe(no_mangle)] pub fn shifted(x:u64) -> u64 { <u64>::checked_shl(x, 1).unwrap_or(0) }
        #[unsafe(no_mangle)] pub fn order(mut x:u32) -> u32 {
            <u32>::wrapping_sub({ x ^= 1; x }, { x ^= 2; x })
        }
    "#;
    let Some(image) = compile("primitive-ufcs", src, "thumbv7em-none-eabi", false) else {
        return;
    };
    let report = check(&image, src);
    assert_eq!(report.funcs.len(), 8);
    for f in &report.funcs {
        assert_eq!(f.status, Status::Proved, "{f:?}");
    }
    let changed = src
        .replace("rotate_left(x, 7)", "rotate_left(x, 8)")
        .replace("from_be_bytes", "from_le_bytes")
        .replace("rotate_right(x, 9)", "rotate_right(x, 8)")
        .replace("x ^= 2", "x ^= 3");
    let r = check(&image, &changed);
    for name in ["rot", "through_alias", "ext", "order"] {
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn generic_associated_values_do_not_select_a_primitive_item() {
    let src = r#"
        trait Bound { const MAX:u32; }
        impl Bound for u32 { const MAX:u32 = 5; }
        fn inner<T:Bound>(_:T)->u32 { <T>::MAX }
        #[no_mangle] fn f(x:u32)->u32 { inner(x) }
    "#;
    let image = Image::from_raw(&[0x4f, 0xf0, 0xff, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let report = check(&image, src);
    assert!(matches!(report.funcs[0].status, Status::Unsupported(_)));
}

#[test]
fn rustc_nonzero_function_callbacks() {
    let src = r#"#![no_std]
        use core::num::{NonZeroI32 as N, NonZeroU32};
        type U = NonZeroU32;
        #[unsafe(no_mangle)] pub fn map(x:Option<U>)->Option<u32>{x.map(U::get)}
        #[unsafe(no_mangle)] pub fn map_signed(x:Option<N>)->Option<i32>{x.map(N::get)}
        #[unsafe(no_mangle)] pub fn map_or(x:Option<U>)->u32{x.map_or(7,NonZeroU32::get)}
        #[unsafe(no_mangle)] pub fn map_or_else(x:Option<N>)->i32{x.map_or_else(||-7,N::get)}
        #[unsafe(no_mangle)] pub fn qualified(x:Option<N>)->i32{x.map_or(5,core::num::NonZeroI32::get)}
        #[unsafe(no_mangle)] pub fn then(x:Option<u32>)->Option<U>{x.and_then(U::new)}
        #[unsafe(no_mangle)] pub fn then_signed(x:Option<i32>)->Option<N>{x.and_then(core::num::NonZeroI32::new)}
        #[unsafe(no_mangle)] pub fn nested(x:Option<u32>)->u32{x.and_then(U::new).map_or(13,U::get)}
        #[unsafe(no_mangle)] pub fn select(x:i32)->i32{Some(x).and_then(N::new).map_or(4,N::get)}
        #[unsafe(no_mangle)] pub fn eager(x:Option<N>,p:&mut i32)->i32{x.map_or({*p=23;11},N::get)}
        #[unsafe(no_mangle)] pub fn lazy(x:Option<N>,p:&mut i32)->i32{x.map_or_else(||{*p=31;12},N::get)}
        #[unsafe(no_mangle)] pub fn sum(x:&[u32;3])->u32{x.iter().copied().filter_map(U::new).map(U::get).sum()}
        #[unsafe(no_mangle)] pub fn first(x:&[u32;3])->u32{x.iter().copied().filter_map(U::new).next().map_or(13,U::get)}
        #[unsafe(no_mangle)] pub fn count(x:&[i32;3])->usize{x.iter().copied().filter_map(N::new).count()}
        #[unsafe(no_mangle)] pub fn nonzero_count(x:&[i32;3])->usize{x.iter().copied().map_while(N::new).count()}
    "#;
    let changed = src
        .replace("x.map(U::get)", "x.map(|v|v.get()^1)")
        .replace("x.and_then(U::new)", "x.and_then(|v|U::new(v^1))")
        .replace("map_or_else(||-7,N::get)", "map_or_else(||-8,N::get)")
        .replace("*p=23;", "")
        .replace("*p=31;", "")
        .replace("filter_map(N::new)", "map_while(N::new)")
        .replace(".next().map_or(13", ".next().map_or(12");
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("nonzero-callbacks", src, target, false) else {
            continue;
        };
        proved(check(&image, src), src);
        let report = check(&image, &changed);
        for name in [
            "map",
            "then",
            "map_or_else",
            "nested",
            "eager",
            "lazy",
            "count",
            "first",
        ] {
            let f = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{target}: {f:?}");
        }
    }
}

#[test]
fn nonzero_callbacks_require_a_known_owner_and_matching_argument() {
    let id = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let src = "use core::num::NonZeroU32 as U; #[no_mangle] fn f(x:Option<U>)->u32{x.map_or(0,U::get)}";
    assert_eq!(check(&id, src).funcs[0].status, Status::Proved);
    for changed in [
        src.replace("U::get", "vendor::num::NonZeroU32::get"),
        src.replace("U::get", "core::num::NonZeroI32::get"),
        src.replace("U::get", "U::new"),
        src.replace("U::get", "U::MAX"),
        src.replace("x.map_or(0,U::get)", "x.unwrap_or_else(U::get).get()"),
        format!(
            "mod user {{pub fn get(x:super::U)->u32{{x.get()^1}}}} {}",
            src.replace("U::get", "user::get")
        ),
    ] {
        let status = check(&id, &changed).funcs.remove(0).status;
        assert!(matches!(status, Status::Unsupported(_)), "{changed}: {status:?}");
    }
}

#[test]
fn rustc_native_float_aggregates() {
    let src = r#"#![no_std]
        #[repr(C)] pub struct Single(pub f32);
        #[repr(C)] pub struct Double(pub f64);
        #[repr(C)] pub struct Vec3(pub f32,pub f32,pub f32);
        #[repr(C)] pub struct Dots(pub f64,pub f64,pub f64);
        #[repr(C)] pub struct Stats{ pub count:u8,pub x:f64,pub y:f32 }
        #[unsafe(no_mangle)] pub fn single(v:Single)->Single{Single(-v.0)}
        #[unsafe(no_mangle)] pub fn double(v:Double)->Double{Double(-v.0)}
        #[unsafe(no_mangle)] pub fn coords(v:Vec3)->Vec3{Vec3(v.2,-v.1,v.0)}
        #[unsafe(no_mangle)] pub fn doubles(v:Dots)->Dots{Dots(v.1,v.2,-v.0)}
        #[unsafe(no_mangle)] pub fn stats(v:Stats)->Stats{Stats{count:v.count^3,x:v.x,y:-v.y}}
        #[unsafe(no_mangle)] pub fn tuple_f(v:(f32,f32,f32))->(f32,f32,f32){(v.1,v.2,v.0)}
        #[unsafe(no_mangle)] pub fn tuple_d(v:(f64,f64,f64))->(f64,f64,f64){(v.2,v.0,v.1)}
        #[unsafe(no_mangle)] pub fn tuple_m(v:(u32,i32,f32))->(i32,f32,u32){(v.1,v.2,v.0)}
        #[unsafe(no_mangle)] pub fn tuple_m2(v:(i64,f64,u64))->(u64,i64,f64){(v.2,v.0,v.1)}
        #[repr(C)] pub struct Tiny(pub u8,pub u32,pub f32);
        #[repr(C)] pub struct Quad(pub f32,pub f32,pub f32,pub f32);
        #[repr(C)] pub struct Vec5(pub f32,pub f32,pub f32,pub f32,pub f32);
        #[repr(transparent)] pub struct Transparent(pub f32);
        #[unsafe(no_mangle)] pub fn tiny(v:Tiny)->Tiny{Tiny(v.0^3,v.1^9,-v.2)}
        #[unsafe(no_mangle)] pub fn quad(v:Quad)->Quad{Quad(v.3,v.2,v.1,-v.0)}
        #[unsafe(no_mangle)] pub fn five(v:Vec5)->Vec5{Vec5(v.4,v.0,v.1,v.2,-v.3)}
        #[unsafe(no_mangle)] pub fn single_f(v:Single,f:f32)->(f32,u32){(f,v.0.to_bits())}
        #[unsafe(no_mangle)] pub fn as_transparent(v:Single)->Transparent{Transparent(v.0)}
        #[unsafe(no_mangle)] pub fn from_transparent(v:Transparent)->Single{Single(v.0)}
        #[unsafe(no_mangle)] pub fn pair(v:Vec3,p:(f32,f32))->Vec3{Vec3(p.0,v.1,p.1)}
        #[unsafe(no_mangle)] pub fn mutate(mut v:Stats,y:f32)->Stats{v.y=y;v}
        #[unsafe(no_mangle)] pub fn alias(v:Vec3,t:&mut Vec3)->Vec3{t.1=v.2;v}
        #[unsafe(no_mangle)] pub fn spill(a:u32,b:u32,c:u32,d:u32,x:Double,y:Vec3)->u32{a^b^c^d^(x.0.to_bits() as u32)^y.2.to_bits()}
        #[unsafe(no_mangle)] pub fn aligned(a:Vec3,b:u128,c:Double)->u32{a.0.to_bits()^((b>>96)as u32)^((c.0.to_bits()>>32)as u32)}
        #[unsafe(no_mangle)] pub fn wide(a:u32,b:Vec3,c:u128)->u128{c^(a as u128)^((b.2.to_bits() as u128)<<96)}
        #[unsafe(no_mangle)] pub fn narrow(a:Vec3,b:i128)->Vec3{Vec3(a.2,f32::from_bits((b>>96) as u32),a.1)}
        #[unsafe(no_mangle)] pub fn leak(v:Vec3,p:&[u8;4])->u8{p[(v.0.to_bits()&3)as usize]}
        #[unsafe(no_mangle)] pub extern "C" fn c_single(v:Single)->Single{Single(-v.0)}
        #[unsafe(no_mangle)] pub extern "C" fn c_double(v:Double)->Double{Double(-v.0)}
        #[unsafe(no_mangle)] pub extern "C" fn c_coords(v:Vec3)->Vec3{Vec3(v.2,-v.1,v.0)}
        #[unsafe(no_mangle)] pub extern "C" fn c_doubles(v:Dots)->Dots{Dots(v.1,v.2,-v.0)}
        #[unsafe(no_mangle)] pub extern "C" fn c_stats(v:Stats)->Stats{Stats{count:v.count^3,x:v.x,y:-v.y}}
        #[unsafe(no_mangle)] pub extern "C" fn c_quad(v:Quad)->Quad{Quad(v.3,v.2,v.1,-v.0)}
        #[unsafe(no_mangle)] pub extern "C" fn c_five(v:Vec5)->Vec5{Vec5(v.4,v.0,v.1,v.2,-v.3)}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("float-aggregates", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        for f in &report.funcs {
            let native = f.assumes.iter().any(|a| a.contains("native numeric aggregates"));
            assert_eq!(native, !f.name.starts_with("c_"), "{f:?}");
            let wide = f.assumes.iter().any(|a| a.contains("native 128-bit integers"));
            assert_eq!(wide, matches!(f.name.as_str(), "aligned" | "narrow" | "wide"), "{f:?}");
            let paired = f.assumes.iter().any(|a| a.contains("pairs with floats"));
            assert_eq!(paired, matches!(f.name.as_str(), "pair" | "single_f"), "{f:?}");
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("single", "Single(-v.0)", "Single(v.0)"),
            ("double", "Double(-v.0)", "Double(v.0)"),
            ("coords", "v.2,-v.1,v.0", "v.0,-v.1,v.2"),
            ("doubles", "v.1,v.2,-v.0", "v.2,v.1,-v.0"),
            ("stats", "count:v.count^3", "count:v.count^4"),
            ("tiny", "Tiny(v.0^3", "Tiny(v.0^5"),
            ("tuple_f", "(v.1,v.2,v.0)", "(v.2,v.1,v.0)"),
            ("tuple_m", "(v.1,v.2,v.0)", "(v.1,-v.2,v.0)"),
            ("tuple_m2", "(v.2,v.0,v.1)", "(v.2^0x100000000,v.0,v.1)"),
            ("as_transparent", "Transparent(v.0)", "Transparent(-v.0)"),
            ("from_transparent", "Single(v.0)", "Single(-v.0)"),
            ("pair", "p.0,v.1,p.1", "p.1,v.1,p.0"),
            ("alias", "t.1=v.2;", ""),
            ("mutate", "v.y=y", "v.y=-y"),
            ("spill", "y.2.to_bits()", "y.0.to_bits()"),
            ("aligned", "b>>96", "b>>64"),
            ("wide", "<<96", "<<64"),
            ("narrow", "b>>96", "b>>64"),
            ("c_single", "Single(-v.0)", "Single(v.0)"),
            ("c_double", "Double(-v.0)", "Double(v.0)"),
            ("c_coords", "v.2,-v.1,v.0", "v.0,-v.1,v.2"),
            ("c_doubles", "v.1,v.2,-v.0", "v.2,v.1,-v.0"),
            ("c_stats", "count:v.count^3", "count:v.count^4"),
            ("c_quad", "v.1,-v.0", "v.1,v.0"),
            ("c_five", "v.2,-v.3", "v.2,v.3"),
        ] {
            changed_function_mismatches(&image, src, name, old, replacement);
        }

        let p = cverif::rust::parse_text("records.rs", src).unwrap();
        let mut opts = Options::default();
        for name in ["leak", "single", "coords"] {
            opts.only.push(name.into());
            opts.ct.funcs.push((name.into(), vec!["v".into()]));
        }
        let report = verify(&p, &image, &opts);
        assert_eq!(report.funcs.len(), 3);
        for f in report.funcs {
            if f.name == "leak" {
                assert!(matches!(f.status, Status::CtViolation(_)), "{f:?}");
            } else {
                assert_eq!(f.constant_time.as_ref().unwrap().claim, "proved", "{f:?}");
            }
        }
    }
}

#[test]
fn native_float_aggregates_use_core_words_even_under_hard_float() {
    // With bx lr the single word argument in r0 becomes the return value.
    // Only the C ABI passes the homogeneous struct in s0 under AAPCS-VFP.
    let mut image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let decl = "#[repr(C)] struct Scalar(f32); #[no_mangle]";
    for body in [
        "fn f(x:Scalar)->u32{x.0.to_bits()}",
        "fn f(x:u32)->Scalar{Scalar(f32::from_bits(x))}",
    ] {
        for hard in [false, true] {
            image.hard_float = hard;
            assert_eq!(check(&image, &format!("{decl} {body}")).funcs[0].status, Status::Proved);
            let status = check(&image, &format!("{decl} extern \"C\" {body}"))
                .funcs
                .remove(0)
                .status;
            if hard {
                assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
            } else {
                assert_eq!(status, Status::Proved);
            }
        }
    }
}

#[test]
fn rustc_unsigned_carry_chains() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn carry(a:u8,b:u8,c:bool)->u16 {
            let (v,k) = a.carrying_add(b,c);
            v as u16 | (k as u16) << 8
        }
        #[unsafe(no_mangle)] pub fn borrow(a:u16,b:u16,c:bool)->u32 {
            let (v,k) = a.borrowing_sub(b,c);
            v as u32 | (k as u32) << 16
        }
        #[unsafe(no_mangle)] pub fn chain(a:u32,b:u32,c:u32,d:u32)->(u32,u32) {
            let (lo,k)=a.carrying_add(b,false);
            let (hi,_) = c.carrying_add(d,k);
            (lo,hi)
        }
        #[unsafe(no_mangle)] pub fn mac(a:u32,b:u32,c:u32,d:u32)->(u32,u32) {
            a.carrying_mul_add(b,c,d)
        }
        #[unsafe(no_mangle)] pub fn narrow(a:u16,b:u16,c:u16)->(u16,u16) {
            u16::carrying_mul(a,b,c)
        }
        #[unsafe(no_mangle)] pub fn wide(a:u64,b:u64,c:bool)->bool {
            a.borrowing_sub(b,c).1
        }
        #[unsafe(no_mangle)] pub fn order(mut x:u32)->(u32,u32) {
            x.carrying_mul({ x ^= 5; x },{ x ^= 3; x })
        }
    "#;
    let Some(image) = compile("carrying", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
    let changed = src
        .replace("b,c)", "b,!c)")
        .replace("u16::carrying_mul(a,b,!c)", "u16::carrying_mul(a,b,c ^ 3)")
        .replace("d,k)", "d,!k)")
        .replace("mul_add(b,c,d)", "mul_add(b,c,d ^ 1)")
        .replace("x ^= 3", "x ^= 4");
    let r = checked(&image, &changed);
    assert_eq!(r.funcs.len(), 7);
    for f in &r.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn rustc_native_boolean_pairs() {
    let src = r#"#![no_std]
        #[repr(C)] pub struct Word(pub u32,pub bool);
        #[repr(C)] pub struct Reverse(pub bool,pub u32);
        #[repr(C)] pub struct Byte(pub u8,pub bool);
        #[repr(C)] pub struct Signed(pub bool,pub i8);
        #[repr(C)] pub struct Wide(pub i64,pub bool);
        #[unsafe(no_mangle)] pub fn u(x:u32,y:bool)->(u32,bool){(x,y)}
        #[unsafe(no_mangle)] pub fn r(x:u32,y:bool)->(bool,u32){(y,x)}
        #[unsafe(no_mangle)] pub fn narrow(x:u8,y:bool)->(bool,u8){(y,x)}
        #[unsafe(no_mangle)] pub fn sign(x:i16,y:bool)->(i16,bool){(x,y)}
        #[unsafe(no_mangle)] pub fn wide(x:u64,y:bool)->(u64,bool){(x,y)}
        #[unsafe(no_mangle)] pub fn wide_r(x:u64,y:bool)->(bool,u64){(y,x)}
        #[unsafe(no_mangle)] pub fn move_u(v:(u32,bool))->(bool,u32){(!v.1,v.0)}
        #[unsafe(no_mangle)] pub fn move_r(v:(bool,u32))->(u32,bool){(v.1,!v.0)}
        #[unsafe(no_mangle)] pub fn move_n(v:(bool,i8))->(i8,bool){(v.1,!v.0)}
        #[unsafe(no_mangle)] pub fn move_w(v:(bool,i64))->(i64,bool){(v.1,!v.0)}
        #[unsafe(no_mangle)] pub fn read_i(v:(i16,bool))->u32{(v.0 as u32)^(v.1 as u32)}
        #[unsafe(no_mangle)] pub fn read_u(v:(bool,u16))->u32{(v.0 as u32)^(v.1 as u32)}
        #[unsafe(no_mangle)] pub fn read_w(v:(bool,u64))->u64{(v.0 as u64)^v.1}
        #[unsafe(no_mangle)] pub fn read_s(v:(i64,bool))->u64{(v.1 as u64)^v.0 as u64}
        #[unsafe(no_mangle)] pub fn pair(x:u32,y:bool)->Word{Word(x,y)}
        #[unsafe(no_mangle)] pub fn pair_r(x:u32,y:bool)->Reverse{Reverse(y,x)}
        #[unsafe(no_mangle)] pub fn pair_n(x:i8,y:bool)->Signed{Signed(y,x)}
        #[unsafe(no_mangle)] pub fn pair_w(x:i64,y:bool)->Wide{Wide(x,y)}
        #[unsafe(no_mangle)] pub fn mov(v:Word)->Reverse{Reverse(!v.1,v.0)}
        #[unsafe(no_mangle)] pub fn mov_n(v:Byte)->Signed{Signed(!v.1,v.0 as i8)}
        #[unsafe(no_mangle)] pub fn mov_w(v:Wide)->Wide{Wide(v.0,!v.1)}
        #[unsafe(no_mangle)] pub fn overflow(x:u32,y:u32)->(u32,bool){x.overflowing_add(y)}
        #[unsafe(no_mangle)] pub fn overflow_n(x:i8,y:i8)->(i8,bool){x.overflowing_sub(y)}
        #[unsafe(no_mangle)] pub fn overflow_w(x:u64,y:u64)->(u64,bool){x.overflowing_add(y)}
        #[unsafe(no_mangle)] pub fn bools(x:bool,y:bool)->(bool,bool){(x,y)}
        #[unsafe(no_mangle)] pub fn ff(x:bool,y:f32)->(bool,f32){(x,y)}
        #[unsafe(no_mangle)] pub fn read_word(v:Word)->u32{v.0 ^ (v.1 as u32)}
        #[unsafe(no_mangle)] pub extern "C" fn c_pair(x:u32,y:bool)->Word{Word(x,y)}
        #[unsafe(no_mangle)] pub extern "C" fn c_move(v:Word)->Reverse{Reverse(!v.1,v.0)}
        #[unsafe(no_mangle)] pub fn raw_low(x:u32,y:u32)->(u32,bool){(x,y&1!=0)}
        #[unsafe(no_mangle)] pub fn raw_low_r(x:u32,y:u32)->(bool,u32){(x&1!=0,y)}
        #[unsafe(no_mangle)] pub fn raw_mask(x:u32,y:u32)->(u32,bool){(x,y&2!=0)}
        #[unsafe(no_mangle)] pub fn raw_c(x:u32,y:u32)->Word{Word(x,y&1!=0)}
        #[unsafe(no_mangle)] pub fn cast(x:u32,y:u8)->(u32,bool){(x,y&1!=0)}
        #[unsafe(no_mangle)] pub fn pick(x:bool,y:u32,z:bool)->(u32,bool){(y,x||z)}
        #[unsafe(no_mangle)] pub fn both(p:(bool,bool))->(bool,bool){(p.1,!p.0)}
        #[unsafe(no_mangle)] pub fn f_rev(p:(f32,bool))->(bool,f32){(!p.1,-p.0)}
        #[unsafe(no_mangle)] pub fn d_rev(p:(bool,f64))->(f64,bool){(-p.1,!p.0)}
        #[unsafe(no_mangle)] pub fn f_wide(p:(f64,bool))->(bool,f64){(!p.1,-p.0)}
        #[unsafe(no_mangle)] pub fn peek(a:u32,b:u32,c:u32,p:(u8,bool))->u32{a^b^c^(p.0 as u32)^(p.1 as u32)}
        #[unsafe(no_mangle)] pub fn edge(a:u32,b:u32,c:u32,d:u32,p:(bool,u64))->u32{a^b^c^d^(p.0 as u32)^((p.1>>32)as u32)}
        #[unsafe(no_mangle)] pub fn save(p:(u16,bool),r:&mut u16)->bool{*r=p.0;p.1}
        #[unsafe(no_mangle)] pub fn leak(p:(u8,bool),r:&[u8;4])->u8{r[p.1 as usize]}
        #[unsafe(no_mangle)] pub fn mask(p:(u8,bool))->u8{p.0^(p.1 as u8)}
        #[unsafe(no_mangle)] pub fn plus(x:i32,y:i32)->(i32,bool){x.overflowing_add(y)}
        #[unsafe(no_mangle)] pub fn mul(x:u16,y:u16)->(u16,bool){x.overflowing_mul(y)}
        #[unsafe(no_mangle)] pub fn shl(x:u32,y:u32)->(u32,bool){x.overflowing_shl(y)}
        #[unsafe(no_mangle)] pub fn neg(x:i32)->(i32,bool){x.overflowing_neg()}
        #[unsafe(no_mangle)] pub fn carry(a:u32,b:u32,c:bool)->(u32,bool){a.carrying_add(b,c)}
        #[unsafe(no_mangle)] pub fn borrow(a:u32,b:u32,c:bool)->(u32,bool){a.borrowing_sub(b,c)}
        #[unsafe(no_mangle)] pub fn borrow8(a:u8,b:u8,c:bool)->(u8,bool){a.borrowing_sub(b,c)}
        #[unsafe(no_mangle)] pub fn carry64(a:u64,b:u64,c:bool)->(u64,bool){a.carrying_add(b,c)}
        #[unsafe(no_mangle)] pub fn chain(a:u32,b:u32,p:(u32,bool))->(u32,bool){a.carrying_add(b^p.0,p.1)}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("bool-pairs", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        for f in &report.funcs {
            let pair = f
                .assumes
                .iter()
                .any(|a| a.contains("pairs with bool") && a.contains("bit 0"));
            assert_eq!(pair, !f.name.starts_with("c_"), "{f:?}");
            let fp = f.assumes.iter().any(|a| a.contains("pairs with floats"));
            assert_eq!(
                fp,
                matches!(f.name.as_str(), "ff" | "f_rev" | "d_rev" | "f_wide"),
                "{f:?}"
            );
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("u", "(x,y)", "(x,!y)"),
            ("r", "(y,x)", "(!y,x)"),
            ("narrow", "(y,x)", "(y,x^1)"),
            ("wide", "(x,y)", "(x^0x100000000,y)"),
            ("wide_r", "(y,x)", "(!y,x)"),
            ("move_u", "!v.1", "v.1"),
            ("move_n", "!v.0", "v.0"),
            ("move_w", "!v.0", "v.0"),
            ("read_s", "v.1 as u64", "(!v.1) as u64"),
            ("mov_n", "!v.1", "v.1"),
            ("mov_w", "!v.1", "v.1"),
            ("overflow", "x.overflowing_add(y)", "(x.wrapping_add(y),false)"),
            ("overflow_n", "x.overflowing_sub(y)", "(x.wrapping_sub(y),false)"),
            ("overflow_w", "x.overflowing_add(y)", "(x.wrapping_add(y),true)"),
            ("raw_low", "y&1", "y&2"),
            ("raw_low_r", "x&1", "x&2"),
            ("both", "!p.0", "p.0"),
            ("f_rev", "!p.1", "p.1"),
            ("d_rev", "-p.1", "p.1"),
            ("f_wide", "!p.1", "p.1"),
            ("peek", "p.1 as u32", "(!p.1) as u32"),
            ("edge", "p.0 as u32", "(!p.0) as u32"),
            ("save", "*r=p.0;", ""),
            ("c_pair", "Word(x,y)", "Word(x,!y)"),
            ("c_move", "!v.1", "v.1"),
            ("carry", "b,c", "b,false"),
            ("borrow", "b,c", "b,true"),
            ("borrow8", "b,c", "b,!c"),
            ("carry64", "b,c", "b,!c"),
            ("chain", "b^p.0,p.1", "b^p.0,!p.1"),
        ] {
            changed_function_mismatches(&image, src, name, old, replacement);
        }

        let p = cverif::rust::parse_text("pairs.rs", src).unwrap();
        let mut opts = Options::default();
        for name in ["mask", "both", "leak"] {
            opts.only.push(name.into());
            opts.ct.funcs.push((name.into(), vec!["p".into()]));
        }
        let report = verify(&p, &image, &opts);
        assert_eq!(report.funcs.len(), 3);
        for f in report.funcs {
            if f.name == "leak" {
                assert!(matches!(f.status, Status::CtViolation(_)), "{f:?}");
            } else {
                assert_eq!(f.constant_time.as_ref().unwrap().claim, "proved", "{f:?}");
            }
        }
    }
}

#[test]
fn boolean_pair_arguments_are_zero_extended() {
    // Pass the full register (or stack word) straight through as u32.
    let run = |args: &str, field: u8, code: &[u8]| {
        let src = format!("#[no_mangle] fn f({args})->u32{{p.{field} as u32}}");
        let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
        check(&image, &src).funcs.remove(0).status
    };
    let r0 = &[0x70, 0x47];
    let r1 = &[0x08, 0x46, 0x70, 0x47];
    let r2 = &[0x10, 0x46, 0x70, 0x47];
    let stack = &[0, 0x98, 0x70, 0x47];
    assert_eq!(run("p:(bool,u8)", 0, r0), Status::Proved);
    assert_eq!(run("p:(u16,bool)", 1, r1), Status::Proved);
    assert_eq!(run("p:(i64,bool)", 1, r2), Status::Proved);
    assert_eq!(run("a:u32,b:u32,c:u32,p:(u16,bool)", 1, stack), Status::Proved);
    // The other field, a narrow integer, still has arbitrary high bits.
    assert!(matches!(run("p:(u8,bool)", 0, r0), Status::Mismatch(_)));
    assert!(matches!(run("p:(bool,u16)", 1, r1), Status::Mismatch(_)));
    assert!(matches!(
        run("a:u32,b:u32,c:u32,p:(bool,u8)", 1, stack),
        Status::Mismatch(_)
    ));
}

#[test]
fn boolean_pair_results_use_one_bit_in_a_register_and_one_byte_in_memory() {
    let run = |body: &str, code: &[u8]| {
        let src = format!("#[no_mangle] fn f{body}");
        let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
        check(&image, &src).funcs.remove(0).status
    };
    // movs r0/r1, #n. Rust callers mask with AND #1 after a pair
    // return. Changing bits 1..7 is invisible, changing bit 0 is not.
    for (body, reg) in [
        ("(x:u32)->(u32,bool){(x,false)}", 0x21),
        ("(_x:u32,y:u32)->(bool,u32){(false,y)}", 0x20),
    ] {
        assert_eq!(run(body, &[0xfe, reg, 0x70, 0x47]), Status::Proved);
        assert!(matches!(run(body, &[0xff, reg, 0x70, 0x47]), Status::Mismatch(_)));
    }
    // Direct bool results still have to be fully extended.
    assert!(matches!(
        run("()->bool{false}", &[2, 0x20, 0x70, 0x47]),
        Status::Mismatch(_)
    ));
    // Zero both words of the integer, then strb the flag at its offset.
    // The caller reads everything in that byte with LDRB.
    for (body, lo, hi, flag) in [
        ("()->(u64,bool){(0u64,false)}", 0x01, 0x41, 0x72),
        ("()->(bool,u64){(false,0u64)}", 0x81, 0xc1, 0x70),
    ] {
        let store = |n| run(body, &[0, 0x21, lo, 0x60, hi, 0x60, n, 0x21, 1, flag, 0x70, 0x47]);
        assert_eq!(store(0), Status::Proved);
        assert!(matches!(store(1), Status::Mismatch(_)));
        assert!(matches!(store(2), Status::Mismatch(_)));
    }
}

#[test]
fn rustc_rounded_division_and_midpoints() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn euclid(x:i32)->i32{x.div_euclid(-8)}
        #[unsafe(no_mangle)] pub fn rem(x:i16)->i16{x.rem_euclid(16)}
        #[unsafe(no_mangle)] pub fn exact(x:i32,y:i32)->i32{x.checked_div_euclid(y).unwrap_or(33)}
        #[unsafe(no_mangle)] pub fn residue(x:i32,y:i32)->i32{x.checked_rem_euclid(y).unwrap_or(12)}
        #[unsafe(no_mangle)] pub fn wrapped(x:i32,y:i32)->i32{x.wrapping_div_euclid(y|1)}
        #[unsafe(no_mangle)] pub fn flag(x:i32,y:i32)->(i32,bool){x.overflowing_rem_euclid(y|1)}
        #[unsafe(no_mangle)] pub fn ceil(x:u32)->u32{x.div_ceil(16)}
        #[unsafe(no_mangle)] pub fn sat(x:i32)->i32{x.saturating_div(-1)}
        #[unsafe(no_mangle)] pub fn avg(x:i8,y:i8)->i8{x.midpoint(y)}
        #[unsafe(no_mangle)] pub fn word(x:u32,y:u32)->u32{x.midpoint(y)}
        #[unsafe(no_mangle)] pub fn long(x:i64,y:i64)->i64{x.midpoint(y)}
    "#;
    let Some(image) = compile("round_div", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
    let changed = src
        .replace("x.div_euclid(-8)", "x / -8")
        .replace("x.rem_euclid(16)", "x % 16")
        .replace("_euclid", "")
        .replace("div_ceil(16)", "div_ceil(8)")
        .replace("saturating_div", "wrapping_div")
        .replace("midpoint(y)", "midpoint(y ^ 2)");
    let r = checked(&image, &changed);
    assert_eq!(r.funcs.len(), 11);
    for f in r.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn rounded_division_keeps_exceptional_inputs() {
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for (ty, body) in [
        ("u32", "x.div_ceil(y)"),
        ("i32", "x.saturating_div(y)"),
        ("i32", "x.wrapping_div_euclid(y)"),
        ("i32", "x.overflowing_rem_euclid(y).0"),
        ("i32", "x.div_euclid(-1)"),
        ("i32", "x.rem_euclid(-1)"),
    ] {
        let src = format!("#[no_mangle] fn f(x:{ty},y:{ty})->{ty}{{{body}}}");
        for r in [check(&image, &src), checked(&image, &src)] {
            assert!(
                matches!(&r.funcs[0].status,Status::Unsupported(s) if s.contains("division")),
                "{body}: {:?}",
                r.funcs
            );
        }
    }
}

#[test]
fn rustc_scalar_ord_methods() {
    let src = r#"#![no_std]
        use core::cmp::{self,min as smaller};
        #[unsafe(no_mangle)] pub fn signed(a:i8,b:i8)->i8{a.min(b)}
        #[unsafe(no_mangle)] pub fn pair(a:u64,b:u64)->u64{u64::max(a,b)}
        #[unsafe(no_mangle)] pub fn wide(a:i128,b:i128)->i128{cmp::max(a,b)}
        #[unsafe(no_mangle)] pub fn bools(a:bool,b:bool)->bool{a.min(b)}
        #[unsafe(no_mangle)] pub fn letter(a:char,b:char)->char{a.max(b)}
        #[unsafe(no_mangle)] pub fn ceiling(a:usize)->usize{smaller(42,a)}
        #[unsafe(no_mangle)] pub fn explicit(a:u32)->u32{cmp::min::<u32>(9,a)}
        #[unsafe(no_mangle)] pub fn trim(a:i16)->i16{a.clamp(-120,800)}
        #[unsafe(no_mangle)] pub fn bounded(a:u32,b:u32,c:u32)->u32{
            if b>c {0} else {core::cmp::Ord::clamp(a,b,c)}
        }
        #[unsafe(no_mangle)] pub fn order(mut x:u32)->u32{
            let n=x.clamp({x ^= 1; x & 7},{x ^= 2; x|15});
            n ^ x
        }
    "#;
    let Some(image) = compile("ord", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
    let changed = src
        .replace("a.max(b)", "a")
        .replace(".min(b)", ".max(b)")
        .replace("::max(a,b)", "::min(a,b)")
        .replace("(42,a)", "(41,a)")
        .replace("(9,a)", "(8,a)")
        .replace("-120", "-121")
        .replace("clamp(a,b,c)", "clamp(a,b,b)")
        .replace("x ^= 2", "x ^= 4");
    let r = checked(&image, &changed);
    assert_eq!(r.funcs.len(), 10);
    for f in r.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn rustc_ordering_and_comparison_chains() {
    let src = include_str!("corpus/rust_ordering.rs");
    for target in ["thumbv7em-none-eabi", "thumbv6m-none-eabi"] {
        let Some(image) = compile("ordering", src, target, false) else {
            continue;
        };
        let report = check(&image, src);
        let f = report.funcs.iter().find(|f| f.name == "compare_order").unwrap();
        assert!(f.assumes.iter().any(|a| a.contains("valid discriminants")), "{f:?}");
        proved(report, src);
        for (name, old, replacement) in [
            ("signed_order", "x.cmp(&y)", "y.cmp(&x)"),
            ("unsigned_order", "x.cmp(&y).reverse()", "x.cmp(&y)"),
            ("classify", "x.cmp(&9)", "x.cmp(&10)"),
            ("borrowed", "a.cmp(b).is_le()", "a.cmp(b).is_lt()"),
            ("qualified", "== Ordering::Greater", "== Ordering::Equal"),
            ("compare_order", "a < b", "a <= b"),
            ("to_byte", "Ordering::Less => 1", "Ordering::Less => 3"),
            ("tie_break", "c.cmp(&d)", "d.cmp(&c)"),
            ("eager", "a.then({", "a.then_with(|| {"),
            ("lazy", "a.then_with(|| {", "a.then({"),
            ("partial", "unwrap_or(Equal).is_ne()", "unwrap_or(Equal).is_eq()"),
            ("borrowed_order", "x.reverse().is_ge()", "x.is_ge()"),
            ("primitive_cmp", "u16::cmp(&a, &b)", "u16::cmp(&b, &a)"),
            ("prelude_cmp", "Ord::cmp(&a, &b).is_gt()", "Ord::cmp(&a, &b).is_lt()"),
            ("signed_niche", "a.cmp(&b) as i8", "b.cmp(&a) as i8"),
        ] {
            let changed = src.replacen(old, replacement, 1);
            let p = cverif::rust::parse_text("ordering.rs", &changed).unwrap();
            let mut opts = Options::default();
            opts.only.push(name.into());
            let r = verify(&p, &image, &opts);
            let f = r.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(matches!(f.status, Status::Mismatch(_)), "{target} {f:?}");
        }
    }
}

#[test]
fn rustc_comparison_methods_and_borrowed_scalars() {
    let src = r#"#![no_std]
        use core::cmp::{Ordering, PartialOrd as Compare};
        use Ordering::*;
        #[unsafe(no_mangle)] pub fn static_call(x:u32,y:u32)->bool { <u32 as Ord>::cmp(&x,&y).is_eq() }
        #[unsafe(no_mangle)] pub fn method(x:u32,y:u32)->bool { x.gt(&y) }
        #[unsafe(no_mangle)] pub fn first(x:u32,y:u32)->bool { PartialEq::eq(&x,&y) }
        #[unsafe(no_mangle)] pub fn explicit(x:i32,y:i32)->bool { core::cmp::PartialOrd::gt(&x,&y) }
        #[unsafe(no_mangle)] pub fn reverse(x:Ordering)->Ordering { Ordering::reverse(x) }
        #[unsafe(no_mangle)] pub fn predicate(x:Ordering)->bool { Ordering::is_le(x) }
        #[unsafe(no_mangle)] pub fn local(x:Ordering)->bool { x.clone().is_ge() }
        #[unsafe(no_mangle)] pub fn chain(x:Ordering,y:Ordering)->Ordering { Ordering::then(x,y) }
        #[unsafe(no_mangle)] pub fn same(x:&u32,y:&u32)->bool { x==y }
        #[unsafe(no_mangle)] pub fn by_ref(x:&i16,y:&i16)->bool { x<y }
        #[unsafe(no_mangle)] pub fn alias(x:&u16,y:&u16)->bool { <u16 as Compare>::ge(x,y) }
        #[unsafe(no_mangle)] pub fn promoted(x:u32)->bool { u32::lt(&5,&x) }
        #[unsafe(no_mangle)] pub fn stack(a:u32,b:u32,c:u32,d:u32,x:i32,y:i32)->bool { x.le(&y) && a.ne(&b) && c.eq(&d) }
        #[unsafe(no_mangle)] pub fn variants(x:Ordering)->u8 { match Ordering::clone(&x) { Less=>2, Equal=>1, Greater=>7 } }
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv6m-none-eabi"] {
        let Some(image) = compile("cmp-methods", src, target, false) else {
            continue;
        };
        proved(check(&image, src), src);
        for (name, old, replacement) in [
            ("static_call", "is_eq", "is_ne"),
            ("method", "gt", "ge"),
            ("first", "::eq", "::ne"),
            ("explicit", "::gt", "::lt"),
            ("reverse", "Ordering::reverse(x)", "x"),
            ("predicate", "is_le", "is_lt"),
            ("local", "is_ge", "is_gt"),
            ("chain", "then(x,y)", "then(y,x)"),
            ("same", "x==y", "x!=y"),
            ("by_ref", "x<y", "x<=y"),
            ("alias", "::ge", "::gt"),
            ("promoted", "&5", "&6"),
            ("stack", "x.le", "x.lt"),
            ("variants", "Less=>2", "Less=>3"),
        ] {
            changed_function_mismatches(&image, src, name, old, replacement);
        }
    }
}

#[test]
fn ordering_globs_respect_explicit_names() {
    let image = Image::from_raw(&[0x01, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for root in ["std", "core"] {
        let source = format!(
            "mod inner {{ use {root}::cmp::Ordering::*; use {root}::cmp::Ordering::Greater as Less; #[no_mangle] pub fn f()->i8 {{ Less as i8 }} }}"
        );
        assert_eq!(check(&image, &source).funcs[0].status, Status::Proved);
        let changed = source.replace("Greater as Less", "Equal as Less");
        assert!(matches!(check(&image, &changed).funcs[0].status, Status::Mismatch(_)));
        let hidden =
            format!("mod {root} {{}} use {root}::cmp::Ordering::*; #[no_mangle] fn f()->i8 {{ Greater as i8 }}");
        assert!(cverif::rust::parse_text("shadow.rs", &hidden).is_err());
    }
}

#[test]
fn rustc_partial_and_total_float_ordering() {
    let src = r#"#![no_std]
        use core::cmp::Ordering;
        #[unsafe(no_mangle)] pub fn nan(a:f32,b:f32)->bool{a.partial_cmp(&b).is_none()}
        #[unsafe(no_mangle)] pub fn nan64(a:f64,b:f64)->i8{a.partial_cmp(&b).unwrap_or(Ordering::Greater) as i8}
        #[unsafe(no_mangle)] pub fn zeros(a:f32,b:f32)->bool{core::cmp::PartialOrd::partial_cmp(&a,&b).unwrap_or(Ordering::Less).is_eq()}
        #[unsafe(no_mangle)] pub fn flipped(a:f32,b:f32)->Ordering{a.total_cmp(&b).reverse()}
        #[unsafe(no_mangle)] pub fn classify(a:f32,b:f32)->u32{match a.partial_cmp(&b){Some(Ordering::Less)=>1, Some(Ordering::Greater)=>2, Some(Ordering::Equal)=>3, None=>4}}
        #[unsafe(no_mangle)] pub fn unordered(a:f32,b:f32)->bool{a.ne(&b)}
        #[unsafe(no_mangle)] pub fn le_ref(a:&f64,b:&f64)->bool{f64::le(a,b)}
    "#;
    let Some(image) = compile("float-ordering", src, "thumbv7em-none-eabihf", true) else {
        return;
    };
    proved(checked(&image, src), src);
    changed_function_mismatches(&image, src, "nan", "is_none", "is_some");
    changed_function_mismatches(&image, src, "nan64", "Greater", "Less");
    changed_function_mismatches(
        &image,
        src,
        "zeros",
        "core::cmp::PartialOrd::partial_cmp(&a,&b).unwrap_or(Ordering::Less)",
        "a.total_cmp(&b)",
    );
    changed_function_mismatches(&image, src, "flipped", ".reverse()", "");
    changed_function_mismatches(&image, src, "classify", "None=>4", "None=>3");
    changed_function_mismatches(&image, src, "unordered", "a.ne(&b)", "a.lt(&b) || a.gt(&b)");
    changed_function_mismatches(&image, src, "le_ref", "::le", "::lt");
}

#[test]
fn comparisons_require_known_types_traits_and_layouts() {
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for src in [
        "trait Ext { fn cmp(self, y:&u32)->bool; } #[no_mangle] fn f(x:u32)->bool{x.cmp(&0)}",
        "use unknown::Ext; #[no_mangle] fn f(x:u32)->bool{x.cmp(&0).is_eq()}",
        "struct Ord; #[no_mangle] fn f(x:u32)->bool{Ord::cmp(&x,&x).is_lt()}",
        "struct PartialOrd; #[no_mangle] fn f(x:u32)->bool{PartialOrd::gt(&x,&x)}",
        "trait Ext { fn gt(self, y:&u32)->bool; } #[no_mangle] fn f(x:u32)->bool{x.gt(&0)}",
        "use unknown::Cmp as PartialEq; #[no_mangle] fn f(x:u32)->bool{PartialEq::eq(&x,&x)}",
        "struct Ord; #[no_mangle] fn f(x:u32)->bool{<u32 as Ord>::cmp(&x,&x).is_eq()}",
        "#[no_mangle] fn f(x:u32)->bool{<u32 as PartialOrd>::gt(x,&x)}",
        "#[no_mangle] fn f(x:u32)->bool{u32::ne(&x,x)}",
        "#[no_mangle] fn f(x:u32,y:i32)->bool{PartialEq::eq(&x,&y)}",
        "#[no_mangle] fn f(x:u32)->bool{<i32 as PartialEq>::eq(&x,&x)}",
        "mod core {} #[no_mangle] fn f()->i8{core::cmp::Ordering::Less as i8}",
        "#[repr(i8)] enum Ordering{Less=-1,Equal,Greater} #[no_mangle] fn f(x:Ordering)->bool{x.is_le()}",
        "#[no_mangle] fn f(x:Option<core::cmp::Ordering>)->bool{x.is_none()}",
        "#[no_mangle] fn f(x:i32,y:i32)->bool{u32::cmp(&x,&y).is_eq()}",
        "#[no_mangle] fn f(x:f32)->bool{x.cmp(&x).is_eq()}",
    ] {
        let r = check(&image, src);
        assert!(
            matches!(r.funcs[0].status, Status::Unsupported(_)),
            "{src} {:?}",
            r.funcs
        );
    }
}

#[test]
fn scalar_ord_rejects_unknown_traits_and_reversed_bounds() {
    let i = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for src in [
        "#[no_mangle] fn f(x:u32,y:u32)->u32{x.clamp(y,2)}",
        "use somewhere::Ext; #[no_mangle] fn f(x:u32)->u32{x.max(0)}",
        "trait Ext {fn min(self,y:u32)->u32;} #[no_mangle] fn f(x:u32)->u32{x.min(u32::MAX)}",
    ] {
        let r = check(&i, src);
        assert!(
            matches!(r.funcs[0].status, Status::Unsupported(_)),
            "{src} {:?}",
            r.funcs
        );
    }
    let own = "mod cmp {pub fn min(a:u32,b:u32)->u32{b}} #[no_mangle] fn f(x:u32)->u32{cmp::min(x,u32::MAX)}";
    assert!(matches!(check(&i, own).funcs[0].status, Status::Mismatch(_)));
}

#[test]
fn rustc_generic_nonzero_layouts() {
    let src = r#"#![no_std]
        use core::num::{NonZero, NonZeroU32, NonZeroI32};
        use core::mem::{size_of, align_of, size_of_val, align_of_val};
        type A = u32;
        type B = i32;
        type NZ = NonZero<A>;
        type I = NonZero<i32>;
        type Optional = Option<NZ>;
        type OptionalI = Option<NonZero<B>>;
        type Optional2 = core::option::Option<NonZeroU32>;
        #[unsafe(no_mangle)] pub fn direct(x:NonZero<u32>)->u32{x.get()}
        #[unsafe(no_mangle)] pub fn signed(x:core::num::NonZero<i32>)->i32{x.get()}
        #[unsafe(no_mangle)] pub fn id(x:NonZero<U>)->NZ{x}
        type U=u32;
        #[unsafe(no_mangle)] pub fn new_u(x:u32)->Option<NonZero<u32>>{NonZeroU32::new(x)}
        #[unsafe(no_mangle)] pub fn new_i(x:i32)->Option<NonZero<i32>>{NonZeroI32::new(x)}
        #[unsafe(no_mangle)] pub fn map_u(x:Option<NonZero<u32>>)->u32{x.map_or(7,NZ::get)}
        #[unsafe(no_mangle)] pub fn map_i(x:OptionalI)->i32{x.map_or(-4,I::get)}
        #[unsafe(no_mangle)] pub fn map_o(x:Optional)->Optional2{x}
        #[unsafe(no_mangle)] pub fn map_c(x:core::option::Option<NonZero<u32>>)->Optional{x}
        #[unsafe(no_mangle)] pub fn read(x:&Option<NonZero<i32>>)->OptionalI{*x}
        #[unsafe(no_mangle)] pub fn store(x:&mut Optional,y:Optional)->Optional{let old=*x;*x=y;old}
        #[unsafe(no_mangle)] pub fn valid(x:&NonZero<u32>)->bool{x.get()!=0}
        #[unsafe(no_mangle)] pub fn alias(x:u32)->Optional{NZ::new(x)}
        #[unsafe(no_mangle)] pub fn anno(x:u32)->u32{let y: Option<NonZero<u32>> = NZ::new(x); y.map_or(2,NZ::get)}
        #[unsafe(no_mangle)] pub fn anno2(x:i32)->i32{let y: OptionalI = I::new(x); y.map_or(-9,I::get)}
        #[unsafe(no_mangle)] pub fn bits()->usize{size_of::<NonZero<u32>>()}
        #[unsafe(no_mangle)] pub fn bits_i()->usize{align_of::<NonZero<i32>>()}
        #[unsafe(no_mangle)] pub fn bits_u()->usize{size_of::<Option<NonZero<u32>>>()}
        #[unsafe(no_mangle)] pub fn bits_s()->usize{align_of::<Option<NonZeroI32>>()}
        #[unsafe(no_mangle)] pub fn bits_o()->usize{size_of::<Optional>()}
        #[unsafe(no_mangle)] pub fn len(x:&Optional)->usize{size_of_val(x)}
        #[unsafe(no_mangle)] pub fn align(x:&NZ)->usize{align_of_val(x)}
        #[unsafe(no_mangle)] pub extern "C" fn c_n(x:Option<NonZero<i32>>)->OptionalI{x}
        #[unsafe(no_mangle)] pub fn left(x:&[NonZero<u32>;2])->u32{x[0].get()}
        #[unsafe(no_mangle)] pub fn spaced(x:Option<NonZero<i32> >)->i32{x.map_or(1,I::get)}
        #[unsafe(no_mangle)] pub fn trailing()->usize{size_of::<Option<NonZero<i32,>,>,>()}
        #[unsafe(no_mangle)] pub fn shift(x:NonZero<u32>)->u32{x.get()>>3}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("generic-nonzero", src, target, true) else {
            continue;
        };
        proved(checked(&image, src), src);
        let std = src.replace("core::", "std::");
        for source in [&std, &std.replace("#![no_std]", "#![no_std] extern crate core as std;")] {
            proved(checked(&image, source), source);
        }
        for (name, old, replacement) in [
            ("direct", "x.get()", "x.get()^3"),
            ("new_i", "new(x)", "new(x^1)"),
            ("map_u", "map_or(7", "map_or(8"),
            ("map_i", "map_or(-4", "map_or(-7"),
            ("store", "*x=y;", ""),
            ("read", "{*x}", "{None}"),
            ("bits", "NonZero<u32>", "u16"),
            ("bits_u", "Option<NonZero<u32>>", "u8"),
            ("bits_s", "Option<NonZeroI32>", "u64"),
            ("bits_o", "Optional", "u8"),
            ("c_n", "{x}", "{None}"),
            ("left", "x[0]", "x[1]"),
            ("shift", ">>3", ">>2"),
        ] {
            changed_function_mismatches(&image, src, name, old, replacement);
        }
    }
}

#[test]
fn generic_nonzero_requires_the_exact_standard_type_and_known_layout() {
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let run = |pre: &str, ty: &str| {
        let src = format!("{pre} type T = {ty}; #[no_mangle] fn f(x:T)->T{{x}}");
        check(&image, &src).funcs.remove(0).status
    };
    let pre = "use core::num::NonZero as N;";
    assert_eq!(run(pre, "Option<N<i32>>"), Status::Proved);
    assert_eq!(run(pre, "N<u32>"), Status::Proved);
    for ty in [
        "Option<u32>",
        "Option<Option<N<i32>>>",
        "N<u128>",
        "N<bool>",
        "N<f64>",
        "vendor::num::NonZero<u32>",
        "vendor::option::Option<N<i32>>",
    ] {
        assert!(matches!(run(pre, ty), Status::Unsupported(_)), "{ty}");
    }
    for other in [
        "use core::num::NonZero as N; struct Option<T>(T);",
        "use vendor::num::NonZero as N;",
        "mod core {pub mod num {pub struct NonZero<T>(T);}} use core::num::NonZero as N;",
    ] {
        assert!(
            matches!(run(other, "Option<N<u32>>"), Status::Unsupported(_)),
            "{other}"
        );
    }
}

#[test]
fn rustc_generic_nonzero_calls() {
    let src = r#"#![no_std]
        use core::num::NonZero as N;
        type Raw = u32;
        type I = N<i32>;
        type U = N<u32>;
        #[unsafe(no_mangle)] pub fn infer_u(x:u32)->Option<U>{N::new(x)}
        #[unsafe(no_mangle)] pub fn infer_i(x:i32)->Option<I>{N::new(x)}
        #[unsafe(no_mangle)] pub fn infer_get(x:U)->u32{N::get(x)}
        #[unsafe(no_mangle)] pub fn infer_q(x:i32)->Option<I>{core::num::NonZero::new(x)}
        #[unsafe(no_mangle)] pub fn named(x:u32)->Option<U>{N::<u32>::new(x)}
        #[unsafe(no_mangle)] pub fn named_i(x:i32)->Option<I>{N::<i32>::new(x)}
        #[unsafe(no_mangle)] pub fn explicit(x:U)->u32{N::<u32>::get(x)}
        #[unsafe(no_mangle)] pub fn alias(x:u32)->Option<U>{N::<Raw>::new(x)}
        #[unsafe(no_mangle)] pub fn constant()->I{N::<i32>::MIN}
        #[unsafe(no_mangle)] pub fn maximum()->U{<N<u32>>::MAX}
        #[unsafe(no_mangle)] pub fn angle(x:i32)->Option<I>{<N<i32>>::new(x)}
        #[unsafe(no_mangle)] pub fn angle_alias(x:U)->u32{<U>::get(x)}
        #[unsafe(no_mangle)] pub fn angle_q(x:i32)->Option<I>{<core::num::NonZero<i32>>::new(x)}
        #[unsafe(no_mangle)] pub fn limit(x:u32)->U{N::new(x).unwrap_or(N::<u32>::MIN)}
        #[unsafe(no_mangle)] pub fn callback(x:Option<U>)->u32{x.map_or(7,N::get)}
        #[unsafe(no_mangle)] pub fn then(x:Option<i32>)->Option<I>{x.and_then(N::new)}
        #[unsafe(no_mangle)] pub fn both(x:Option<u32>)->u32{x.and_then(N::<Raw>::new).map_or(9,N::<Raw>::get)}
        #[unsafe(no_mangle)] pub fn nested(x:Option<i32>)->i32{x.and_then(<I>::new).map_or(3,<N<i32>>::get)}
        #[unsafe(no_mangle)] pub fn count(x:&[u32;3])->usize{x.iter().copied().filter_map(N::new).count()}
        #[unsafe(no_mangle)] pub fn eager(p:&mut i32)->Option<I>{N::new({let x=*p;*p=0;x})}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("generic-nonzero-items", src, target, true) else {
            continue;
        };
        proved(checked(&image, src), src);
        let std = src.replace("core::", "std::");
        for source in [&std, &std.replace("#![no_std]", "#![no_std] extern crate core as std;")] {
            proved(checked(&image, source), source);
        }
        for (name, old, replacement) in [
            ("infer_u", "new(x)", "new(x^3)"),
            ("infer_i", "new(x)", "new(x^1)"),
            ("infer_get", "get(x)", "get(x)^1"),
            ("named", "new(x)", "new(x|1)"),
            ("named_i", "new(x)", "new(x^2)"),
            ("constant", "::MIN", "::MAX"),
            ("maximum", "::MAX", "::MIN"),
            ("angle_q", "new(x)", "new(x^3)"),
            ("limit", "::MIN", "::MAX"),
            ("callback", "map_or(7", "map_or(0"),
            ("then", "and_then(N::new)", "and_then(|v|N::new(v|1))"),
            ("both", "map_or(9", "map_or(2"),
            ("nested", "map_or(3", "map_or(4"),
            ("count", "filter_map", "map_while"),
            ("eager", "*p=0;", ""),
        ] {
            changed_function_mismatches(&image, src, name, old, replacement);
        }
    }
}

#[test]
fn generic_nonzero_methods_respect_explicit_owners() {
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let run = |method: &str| {
        let src = format!("use core::num::NonZero as N; #[no_mangle] fn f(x:u32)->Option<N<u32>>{{{method}(x)}}");
        check(&image, &src).funcs.remove(0).status
    };
    for method in ["N::new", "N::<u32>::new", "<N<u32>>::new"] {
        assert_eq!(run(method), Status::Proved);
    }
    for method in [
        "N::<i32>::new",
        "N::<u8>::new",
        "<N<i32>>::new",
        "user::NonZero::<u32>::new",
        "N::<u32>::get",
    ] {
        assert!(matches!(run(method), Status::Unsupported(_)), "{method}");
    }
    let local = r#"struct NonZero;
        impl NonZero {fn new(x:u32)->u32{x^1}}
        #[no_mangle] fn f(x:u32)->u32{NonZero::new(x)}"#;
    assert_ne!(check(&image, local).funcs[0].status, Status::Proved);
}

#[test]
fn rustc_nonzero_arrays_and_slices() {
    let src = r#"#![no_std]
        use core::num::NonZeroU32 as N;
        type O=Option<N>;
        #[unsafe(no_mangle)] pub fn direct(x:&Option<N>)->bool{x.is_some()}
        #[unsafe(no_mangle)] pub fn map(x:&Option<N>)->u32{x.map_or(0,N::get)}
        #[unsafe(no_mangle)] pub fn deref(x:&Option<N>)->bool{(*x).is_some()}
        #[unsafe(no_mangle)] pub fn opt_alias(x:&[O;2])->bool{x[1].is_some()}
        #[unsafe(no_mangle)] pub fn opt(x:&[Option<N>;2])->bool{x[1].is_some()}
        #[unsafe(no_mangle)] pub fn opt_slice(x:&[Option<N>])->bool{!x.is_empty()&&x[0].is_some()}
        #[unsafe(no_mangle)] pub fn bare(x:&[N;2])->bool{x[1].get()!=0}
        #[unsafe(no_mangle)] pub fn bare_value(x:[N;2])->bool{x[1].get()!=0}
        #[unsafe(no_mangle)] pub fn bare_word(x:[N;1])->bool{x[0].get()!=0}
        #[unsafe(no_mangle)] pub fn bare_slice(x:&[N])->bool{x.is_empty()||x[0].get()!=0}
        #[unsafe(no_mangle)] pub fn opt_value(x:[O;2])->bool{x[1].is_some()}
        #[unsafe(no_mangle)] pub fn opt_value_w(x:[O;1])->bool{x[0].is_some()}
        #[unsafe(no_mangle)] pub fn fill(x:O)->[O;2]{[x;2]}
        #[unsafe(no_mangle)] pub fn direct_fill(x:O)->[Option<N>;2]{[x;2]}
        #[unsafe(no_mangle)] pub fn size()->usize{core::mem::size_of::<[Option<N>;3]>()}
        #[unsafe(no_mangle)] pub fn opt_lookup(x:&[Option<N>])->u32{match x.first(){Some(v)=>v.map_or(0,N::get),None=>7}}
        #[unsafe(no_mangle)] pub fn set(p:&mut [O;2],x:N){p[0]=Some(x);p[1]=None;}
        #[unsafe(no_mangle)] pub fn changes(p:&mut [Option<N>;2])->O{let old=p[0];p[0]=p[1];old}
        #[unsafe(no_mangle)] pub fn get_array(v:[Option<core::num::NonZero<u32>>;2])->u32{v[0].map_or(0,N::get)^v[1].map_or(0,N::get)}
        #[unsafe(no_mangle)] pub fn all_bare(x:[N;2])->bool{x[0].get()!=0&&x[1].get()!=0}
        #[unsafe(no_mangle)] pub extern "C" fn c_words(x:[N;2])->bool{x[0].get()!=0&&x[1].get()!=0}
        #[unsafe(no_mangle)] pub extern "C" fn c_opt(x:[O;2])->bool{x[0].is_some()&&x[1].is_some()}
        #[unsafe(no_mangle)] pub fn signed(x:[core::num::NonZeroI32;3])->bool{x[2].get()!=0}
        #[unsafe(no_mangle)] pub fn leak(x:[Option<N>;2],p:&[u8;4])->u8{p[x[1].is_some()as usize]}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("nonzero-arrays", src, target, true) else {
            continue;
        };
        let report = checked(&image, src);
        for f in &report.funcs {
            let bare = f.assumes.iter().any(|a| a.contains("one nonzero integer"));
            let optional = f.assumes.iter().any(|a| a.contains("zero for None"));
            match f.name.as_str() {
                "size" => {}
                "set" => assert!(bare && optional, "{f:?}"),
                "bare" | "bare_slice" | "bare_value" | "bare_word" | "all_bare" | "c_words" | "signed" => {
                    assert!(bare && !optional, "{f:?}")
                }
                _ => assert!(optional && !bare, "{f:?}"),
            }
        }
        proved(report, src);
        for (name, old, replacement) in [
            ("direct", "is_some", "is_none"),
            ("map", "map_or(0", "map_or(1"),
            ("opt", "x[1]", "x[0]"),
            ("bare_value", "!=0", "==0"),
            ("bare_word", "!=0", "==0"),
            ("opt_value", "is_some()", "is_none()"),
            ("opt_value_w", "is_some()", "is_none()"),
            ("opt_slice", "is_some()", "is_none()"),
            ("direct_fill", "[x;2]", "[None;2]"),
            ("size", ";3]", ";4]"),
            ("opt_lookup", "None=>7", "None=>8"),
            ("changes", "p[0]=p[1];", ""),
            ("set", "p[1]=None;", ""),
            ("c_opt", "&&", "||"),
        ] {
            changed_function_mismatches(&image, src, name, old, replacement);
        }
        let p = cverif::rust::parse_text("narr.rs", src).unwrap();
        let mut opts = Options::default();
        opts.only.push("leak".into());
        opts.ct.funcs.push(("leak".into(), vec!["x".into()]));
        let f = verify(&p, &image, &opts).funcs.remove(0);
        assert!(matches!(f.status, Status::CtViolation(_)), "{f:?}");
    }
}

#[test]
fn nonzero_array_inputs_only_exclude_zero_for_bare_elements() {
    let one = Image::from_raw(&[1, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for abi in ["", "extern \"C\""] {
        for n in [1, 2, 5] {
            let run = |ty: &str, condition: &str| {
                let src = format!(
                    "use core::num::NonZeroU32 as N; #[no_mangle] {abi} fn f(x:[{ty};{n}])->bool{{x[{}]{condition}}}",
                    n - 1
                );
                check(&one, &src).funcs.remove(0).status
            };
            assert_eq!(run("N", ".get()!=0"), Status::Proved);
            assert!(matches!(run("Option<N>", ".is_some()"), Status::Mismatch(_)));
            assert!(matches!(run("u32", "!=0"), Status::Mismatch(_)));
        }
    }
}

#[test]
fn rustc_nonzero_ord() {
    let src = r#"#![no_std]
        use core::num::{NonZeroU32 as U,NonZeroI32 as I,NonZero};
        use core::cmp::{min,max};
        #[unsafe(no_mangle)] pub fn minimum(a:U,b:U)->U{a.min(b)}
        #[unsafe(no_mangle)] pub fn maximum(a:I,b:I)->I{a.max(b)}
        #[unsafe(no_mangle)] pub fn minimum_i(a:I,b:I)->I{min(a,b)}
        #[unsafe(no_mangle)] pub fn maximum_u(a:U,b:U)->U{max(a,b)}
        #[unsafe(no_mangle)] pub fn explicit(a:I,b:I)->I{min::<NonZero<i32>>(a,b)}
        #[unsafe(no_mangle)] pub fn lower(a:Option<U>,b:Option<U>)->Option<U>{a.min(b)}
        #[unsafe(no_mangle)] pub fn higher(a:Option<U>,b:Option<U>)->Option<U>{max(a,b)}
        #[unsafe(no_mangle)] pub fn lower_i(a:Option<I>,b:Option<I>)->Option<I>{a.min(b)}
        #[unsafe(no_mangle)] pub fn higher_i(a:Option<I>,b:Option<I>)->Option<I>{a.max(b)}
        #[unsafe(no_mangle)] pub fn qualified(a:Option<I>,b:Option<I>)->Option<I>{max::<Option<NonZero<i32>>>(a,b)}
        #[unsafe(no_mangle)] pub fn qualified_alias(a:Option<I>,b:Option<I>)->Option<I>{core::cmp::Ord::min(a,b)}
        #[unsafe(no_mangle)] pub fn clamped(x:U)->U{x.clamp(U::MIN,U::new(20).unwrap())}
        #[unsafe(no_mangle)] pub fn range(x:I)->I{x.clamp(I::new(-7).unwrap(),I::new(13).unwrap())}
        #[unsafe(no_mangle)] pub fn clamped_opt(x:Option<I>)->Option<I>{x.clamp(None,Some(I::new(-5).unwrap()))}
        #[unsafe(no_mangle)] pub fn bounded(x:Option<U>,y:U)->Option<U>{x.clamp(None,Some(y))}
        #[unsafe(no_mangle)] pub fn tied(x:Option<I>,p:&mut u32)->Option<I>{x.min({*p=7;None})}
        #[unsafe(no_mangle)] pub fn generated(a:i32,b:i32)->Option<I>{NonZero::new(a).max(NonZero::new(b))}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("nonzero-ord", src, target, true) else {
            continue;
        };
        proved(checked(&image, src), src);
        for (name, old, replacement) in [
            ("minimum", ".min", ".max"),
            ("maximum", ".max", ".min"),
            ("minimum_i", "min(a,b)", "max(a,b)"),
            ("maximum_u", "max(a,b)", "min(a,b)"),
            ("explicit", "min::", "max::"),
            ("lower", ".min", ".max"),
            ("higher", "max(a,b)", "min(a,b)"),
            ("lower_i", ".min", ".max"),
            ("higher_i", ".max", ".min"),
            ("qualified", "max::", "min::"),
            ("qualified_alias", "Ord::min", "Ord::max"),
            ("clamped", "new(20)", "new(21)"),
            ("range", "new(-7)", "new(-9)"),
            ("clamped_opt", "new(-5)", "new(-8)"),
            ("bounded", "Some(y)", "Some(U::MAX)"),
            ("tied", "*p=7", "*p=9"),
            ("generated", ".max", ".min"),
        ] {
            changed_function_mismatches(&image, src, name, old, replacement);
        }
    }
}

#[test]
fn nonzero_ord_checks_bounds_and_trait_resolution() {
    let id = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let run = |body| {
        let src = format!("use core::num::NonZeroI32 as I; {body}");
        check(&id, &src).funcs.remove(0).status
    };
    assert_eq!(
        run("#[no_mangle] fn f(x:Option<I>)->Option<I>{x.max(None)}"),
        Status::Proved
    );
    for body in [
        "#[no_mangle] fn f(x:I)->I{x.clamp(I::MAX,I::MIN)}",
        "#[no_mangle] fn f(x:Option<I>)->Option<I>{x.clamp(Some(I::MIN),None)}",
        "use another::Ord; #[no_mangle] fn f(x:Option<I>)->Option<I>{x.max(None)}",
        "trait Other {fn min(self,rhs:I)->I;} #[no_mangle] fn f(x:I)->I{x.min(I::MAX)}",
    ] {
        assert!(matches!(run(body), Status::Unsupported(_)), "{body}");
    }
}

#[test]
fn rustc_nonzero_abi_widths() {
    use std::fmt::Write;

    let mut src = String::from("#![no_std]\nuse core::num::NonZero;\n");
    for (raw, ty) in [
        ("u8", "NonZeroU8"),
        ("i8", "NonZeroI8"),
        ("u16", "NonZeroU16"),
        ("i16", "NonZeroI16"),
        ("u32", "NonZeroU32"),
        ("i32", "NonZeroI32"),
        ("u64", "NonZeroU64"),
        ("i64", "NonZeroI64"),
        ("usize", "NonZeroUsize"),
        ("isize", "NonZeroIsize"),
    ] {
        writeln!(src, "use core::num::{ty};").unwrap();
        for (prefix, abi) in [("native", ""), ("c", "extern \"C\" ")] {
            let export = format!("#[unsafe(no_mangle)] pub {abi}fn {prefix}");
            writeln!(src, "{export}_id_{raw}(x:{ty})->NonZero<{raw}>{{x}}").unwrap();
            writeln!(src, "{export}_new_{raw}(x:{raw})->Option<{ty}>{{NonZero::new(x)}}").unwrap();
            writeln!(
                src,
                "{export}_map_{raw}(x:Option<{ty}>)->{raw}{{x.map_or(7,{ty}::get)}}"
            )
            .unwrap();
            writeln!(src, "{export}_cast_{raw}(x:{ty})->u64{{x.get() as u64}}").unwrap();
            writeln!(src, "{export}_min_{raw}()->{ty}{{{ty}::MIN}}").unwrap();
            writeln!(src, "{export}_max_{raw}()->{ty}{{NonZero::<{raw}>::MAX}}").unwrap();
        }
    }
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("nonzero-widths", &src, target, true) else {
            continue;
        };
        proved(checked(&image, &src), &src);
        for (name, old, replacement) in [
            ("native_new_i8", "new(x)", "new(x^1)"),
            ("c_map_u8", "map_or(7", "map_or(9"),
            ("native_cast_i16", "as u64", "as u16 as u64"),
            ("c_cast_i8", "as u64", "as u8 as u64"),
            ("native_min_i8", "MIN", "MAX"),
            ("c_max_u16", "MAX", "MIN"),
            ("native_max_i16", "MAX", "MIN"),
            ("c_new_u64", "new(x)", "new(x^0x100000000)"),
            ("native_min_i64", "MIN", "MAX"),
            ("c_max_i64", "MAX", "MIN"),
            ("native_new_usize", "new(x)", "new(x^1)"),
            ("c_map_isize", "map_or(7", "map_or(-7"),
        ] {
            changed_function_mismatches(&image, &src, name, old, replacement);
        }
    }
}

#[test]
fn rustc_nonzero_order_and_storage_across_widths() {
    let src = r#"#![no_std]
        use core::num::{NonZero as N, NonZeroU8 as U, NonZeroU16 as V, NonZeroU64 as L, NonZeroI8 as A, NonZeroI16 as B, NonZeroI64 as C};
        #[unsafe(no_mangle)] pub fn small(a:Option<A>,b:Option<A>)->bool{a<b}
        #[unsafe(no_mangle)] pub fn small_le(a:Option<B>,b:Option<B>)->bool{a<=b}
        #[unsafe(no_mangle)] pub fn small_min(a:Option<A>,b:Option<A>)->Option<A>{a.min(b)}
        #[unsafe(no_mangle)] pub fn small_max(a:Option<B>,b:Option<B>)->Option<B>{a.max(b)}
        #[unsafe(no_mangle)] pub fn wide_gt(a:Option<C>,b:Option<C>)->bool{a>b}
        #[unsafe(no_mangle)] pub fn wide_ge(a:Option<C>,b:Option<C>)->bool{a>=b}
        #[unsafe(no_mangle)] pub fn wide_le(a:Option<C>,b:Option<C>)->bool{a<=b}
        #[unsafe(no_mangle)] pub fn wide_lt(a:Option<C>,b:Option<C>)->bool{a<b}
        #[unsafe(no_mangle)] pub fn wide_min(a:Option<C>,b:Option<C>)->Option<C>{a.min(b)}
        #[unsafe(no_mangle)] pub fn wide_max(a:Option<C>,b:Option<C>)->Option<C>{a.max(b)}
        #[unsafe(no_mangle)] pub fn below_min(x:Option<C>)->bool{x<Some(C::MIN)}
        #[unsafe(no_mangle)] pub fn clipped(x:Option<C>)->Option<C>{x.clamp(None,Some(C::new(-4).unwrap()))}
        #[unsafe(no_mangle)] pub fn first(x:[U;3])->bool{x[0].get()!=0&&x[1].get()!=0&&x[2].get()!=0}
        #[unsafe(no_mangle)] pub fn second(x:[V;3])->bool{x[1].get()!=0&&x[2].get()!=0}
        #[unsafe(no_mangle)] pub fn big(x:[C;2])->bool{x[0].get()!=0&&x[1].get()!=0}
        #[unsafe(no_mangle)] pub fn lower(x:[L;1])->u32{x[0].get() as u32}
        #[unsafe(no_mangle)] pub fn upper(x:[L;1])->u32{(x[0].get()>>32) as u32}
        #[unsafe(no_mangle)] pub fn big_ref(x:&[C;2])->bool{x[1].get()!=0}
        #[unsafe(no_mangle)] pub fn big_value(x:[Option<C>;2])->bool{x[1].is_some()}
        #[unsafe(no_mangle)] pub fn middle(x:[Option<V>;3])->u16{x[1].map_or(0,V::get)}
        #[unsafe(no_mangle)] pub fn packed(x:[Option<U>;3])->u8{x[2].map_or(0,U::get)}
        #[unsafe(no_mangle)] pub fn ordered(x:Option<A>,p:&mut u8)->bool{({*p=4;x})>{*p=7;None}}
        #[unsafe(no_mangle)] pub fn size()->usize{core::mem::size_of::<[Option<N<i16>>;3]>()}
        #[unsafe(no_mangle)] pub fn size_large()->usize{core::mem::size_of::<Option<N<i64>>>()}
        #[unsafe(no_mangle)] pub fn stack(a:u32,b:u32,c:u32,d:Option<L>,e:L)->u64{(a^b^c)as u64^d.unwrap_or(e).get()}
        #[unsafe(no_mangle)] pub extern "C" fn stack_c(a:u32,b:u32,c:u32,d:Option<L>,e:L)->u64{(a^b^c)as u64^d.unwrap_or(e).get()}
        #[unsafe(no_mangle)] pub fn generic(x:i64)->i64{N::new(x).map_or(-1,N::get)}
        #[unsafe(no_mangle)] pub fn qualified(x:u16)->u16{N::<u16>::new(x).map_or(1,<N<u16>>::get)}
        #[unsafe(no_mangle)] pub fn stack_narrow(a:u32,b:u32,c:u32,d:u32,e:Option<B>)->u32{a^b^c^d^e.map_or(-1,B::get) as u32}
        #[unsafe(no_mangle)] pub extern "C" fn stack_narrow_c(a:u32,b:u32,c:u32,d:u32,e:Option<B>)->u32{a^b^c^d^e.map_or(-1,B::get) as u32}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("nonzero-storage", src, target, true) else {
            continue;
        };
        proved(checked(&image, src), src);
        for (name, old, replacement) in [
            ("small", "a<b", "a>b"),
            ("small_le", "a<=b", "a<b"),
            ("wide_gt", "a>b", "a>=b"),
            ("wide_ge", "a>=b", "a>b"),
            ("wide_min", ".min", ".max"),
            ("below_min", "<Some", "<=Some"),
            ("clipped", "-4", "-5"),
            ("ordered", "*p=7", "*p=9"),
            ("first", "x[1].get()!=0", "x[1].get()==0"),
            ("lower", "x[0].get()", "(x[0].get()>>32)"),
            ("big_value", "is_some", "is_none"),
            ("middle", "x[1]", "x[0]"),
            ("packed", "x[2]", "x[1]"),
            ("size", "i16", "i8"),
            ("size_large", "i64", "i32"),
            ("stack", "d.unwrap_or(e)", "e"),
            ("stack_narrow_c", "map_or(-1", "map_or(1"),
        ] {
            changed_function_mismatches(&image, src, name, old, replacement);
        }
    }
}

#[test]
fn nonzero_checks_use_the_declared_width() {
    let image = |bytes: &[u8]| Image::from_raw(bytes, 0x1000, "00001000 T f\n").unwrap();
    let run = |code: &Image, ty: &str, abi: &str, body: &str| {
        let src = format!("use core::num::{ty} as N; #[no_mangle] {abi} fn f{body}");
        check(code, &src).funcs.remove(0).status
    };
    let identity = image(&[0x70, 0x47]);
    for (ty, shift) in [("NonZeroU8", 2), ("NonZeroI8", 2), ("NonZeroU16", 4), ("NonZeroI16", 4)] {
        // Set the first bit above the width of the result, then return zero or one in its low bits.
        let zero = image(&[1, 0x20, 0, shift, 0x70, 0x47]);
        let one = image(&[1, 0x20, 0, shift, 1, 0x30, 0x70, 0x47]);
        for abi in ["", "extern \"C\""] {
            let invalid = run(&zero, ty, abi, "(x:N)->N{x}");
            assert!(
                matches!(&invalid, Status::Mismatch(reason) if reason.contains("NonZero result validity")),
                "{ty}: {invalid:?}"
            );
            let result = run(&one, ty, abi, "()->N{N::new(1).unwrap()}");
            let arg = run(&identity, ty, abi, "(x:N)->u32{x.get() as u32}");
            if abi.is_empty() {
                assert_eq!(result, Status::Proved, "{ty}");
                assert!(matches!(arg, Status::Mismatch(_)), "{ty}: {arg:?}");
            } else {
                assert!(matches!(result, Status::Mismatch(_)), "{ty}: {result:?}");
                assert_eq!(arg, Status::Proved, "{ty}");
            }
        }
    }
    let one = image(&[1, 0x20, 0x70, 0x47]);
    let high = image(&[0, 0x20, 1, 0x21, 0x70, 0x47]);
    let zero = image(&[0, 0x20, 0, 0x21, 0x70, 0x47]);
    for ty in ["NonZeroI64", "NonZeroU64"] {
        for abi in ["", "extern \"C\""] {
            let body = "()->N{N::new(0x100000000).unwrap()}";
            assert_eq!(run(&high, ty, abi, body), Status::Proved);
            let invalid = run(&zero, ty, abi, body);
            assert!(
                matches!(&invalid, Status::Mismatch(reason) if reason.contains("NonZero result validity")),
                "{ty}: {invalid:?}"
            );
            for condition in ["x[0].get() as u32!=0", "(x[0].get()>>32)!=0"] {
                let body = format!("(x:[N;1])->bool{{{condition}}}");
                let status = run(&one, ty, abi, &body);
                assert!(matches!(status, Status::Mismatch(_)), "{ty}: {status:?}");
            }
        }
    }
}

#[test]
fn nonzero_std_reexports_require_unshadowed_paths() {
    let id = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for src in [
        "#[no_mangle] fn f(x:std::num::NonZeroU16)->u16{x.get()}",
        "#[no_mangle] fn f(x:std::num::NonZero<i64>)->i64{x.get()}",
        "#[no_mangle] fn f(x:u32)->Option<core::num::NonZeroU32>{std::num::NonZero::new(x)}",
        "#[no_mangle] fn f(x:u32)->std::option::Option<core::num::NonZeroU32>{core::num::NonZero::new(x)}",
    ] {
        let report = check(&id, src);
        assert_eq!(report.funcs[0].status, Status::Proved, "{src}");
        assert!(report.funcs[0].assumes.iter().any(|a| a.contains("std re-exports")));
        for wrong in [
            format!("mod std {{}} {src}"),
            format!("extern crate other as std; {src}"),
            format!("use other as std; {src}"),
            src.replace("std::", "external::std::"),
        ] {
            let status = check(&id, &wrong).funcs.remove(0).status;
            assert!(matches!(status, Status::Unsupported(_)), "{wrong}: {status:?}");
        }
    }
}

#[test]
fn rustc_integer_rounding_and_logs() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn multi(x:u32,y:u32)->bool{x.is_multiple_of(y)}
        #[unsafe(no_mangle)] pub fn zero(x:u8)->bool{x.is_multiple_of(0)}
        #[unsafe(no_mangle)] pub fn power(x:u16)->u16{x.checked_next_power_of_two().unwrap_or(5)}
        #[unsafe(no_mangle)] pub fn block(x:u32)->u32{x.checked_next_multiple_of(16).unwrap_or(19)}
        #[unsafe(no_mangle)] pub fn segment(x:u8,y:u8)->u8{x.checked_next_multiple_of(y).unwrap_or(23)}
        #[unsafe(no_mangle)] pub fn binary(x:i64)->u32{x.checked_ilog2().unwrap_or(81)}
        #[unsafe(no_mangle)] pub fn log(x:u16)->u32{(x|1).ilog2()}
        #[unsafe(no_mangle)] pub fn decimal(x:i8)->u32{x.checked_ilog10().unwrap_or(31)}
        #[unsafe(no_mangle)] pub fn digits(x:u16)->u32{(x|1).ilog10()}
    "#;
    let Some(image) = compile("round_log", src, "thumbv7em-none-eabi", true) else {
        return;
    };
    proved(checked(&image, src), src);
    let changed = src
        .replace("x.is_multiple_of", "(x ^ 1).is_multiple_of")
        .replace("unwrap_or(5)", "unwrap_or(6)")
        .replace("multiple_of(16)", "multiple_of(32)")
        .replace("unwrap_or(23)", "unwrap_or(24)")
        .replace("unwrap_or(81)", "unwrap_or(82)")
        .replace("x|1", "x|11")
        .replace("unwrap_or(31)", "unwrap_or(32)");
    let r = checked(&image, &changed);
    assert_eq!(r.funcs.len(), 9);
    for f in r.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
}

#[test]
fn rustc_integer_rounding_preserves_panics_and_wrapping() {
    let src = r#"#![no_std]
        #[unsafe(no_mangle)] pub fn power(x:u32)->u32{x.next_power_of_two()}
        #[unsafe(no_mangle)] pub fn multiple(x:u32)->u32{x.next_multiple_of(32)}
    "#;
    let Some(image) = compile("round_wrap", src, "thumbv7em-none-eabi", false) else {
        return;
    };
    proved(check(&image, src), src);
    for f in checked(&image, src).funcs {
        assert!(
            matches!(&f.status,Status::Unsupported(s) if s.contains("overflow")),
            "{f:?}"
        );
    }
    for (ty, body) in [
        ("i16", "x.ilog2()"),
        ("u32", "x.ilog10()"),
        ("u32", "x.next_multiple_of(y)"),
    ] {
        let src = format!("#[no_mangle] fn power(x:{ty},y:{ty})->u32{{{body}}}");
        for r in [check(&image, &src), checked(&image, &src)] {
            assert!(
                matches!(&r.funcs[0].status,Status::Unsupported(s) if s.contains("panic")||s.contains("zero")),
                "{body}: {:?}",
                r.funcs
            );
        }
    }
}

#[test]
fn rustc_nonzero_integer_methods() {
    let src = r#"#![no_std]
        use core::num::{NonZero as N,NonZeroU8 as U,NonZeroI8 as I,NonZeroU16 as V,NonZeroI16 as J,NonZeroU32 as W,NonZeroI32 as K,NonZeroU64 as L,NonZeroI64 as M};
        #[unsafe(no_mangle)] pub fn bits()->u32{N::<u8>::BITS+M::BITS}
        #[unsafe(no_mangle)] pub fn lead(x:I)->u32{x.leading_zeros()}
        #[unsafe(no_mangle)] pub fn trail(x:V)->u32{x.trailing_zeros()}
        #[unsafe(no_mangle)] pub fn high(x:K)->u32{x.highest_one()}
        #[unsafe(no_mangle)] pub fn low(x:L)->u32{x.lowest_one()}
        #[unsafe(no_mangle)] pub fn top(x:W)->W{x.isolate_highest_one()}
        #[unsafe(no_mangle)] pub fn bottom(x:J)->J{x.isolate_lowest_one()}
        #[unsafe(no_mangle)] pub fn count(x:K)->W{x.count_ones()}
        #[unsafe(no_mangle)] pub fn width(x:L)->W{x.bit_width()}
        #[unsafe(no_mangle)] pub fn power(x:U)->bool{x.is_power_of_two()}
        #[unsafe(no_mangle)] pub fn power_l(x:L)->bool{x.is_power_of_two()}
        #[unsafe(no_mangle)] pub fn double(x:W)->Option<W>{x.checked_add(x.get())}
        #[unsafe(no_mangle)] pub fn plus(x:U,y:u8)->Option<U>{x.checked_add(y)}
        #[unsafe(no_mangle)] pub fn plus_l(x:L,y:u64)->Option<L>{x.checked_add(y)}
        #[unsafe(no_mangle)] pub fn up(x:V,y:u16)->V{x.saturating_add(y)}
        #[unsafe(no_mangle)] pub fn up_l(x:L,y:u64)->L{x.saturating_add(y)}
        #[unsafe(no_mangle)] pub fn mult_u(x:U,y:U)->Option<U>{x.checked_mul(y)}
        #[unsafe(no_mangle)] pub fn mult_i(x:I,y:I)->Option<I>{x.checked_mul(y)}
        #[unsafe(no_mangle)] pub fn mult_w(x:W,y:W)->Option<W>{x.checked_mul(y)}
        #[unsafe(no_mangle)] pub fn sat_u(x:U,y:U)->U{x.saturating_mul(y)}
        #[unsafe(no_mangle)] pub fn sat_i(x:I,y:I)->I{x.saturating_mul(y)}
        #[unsafe(no_mangle)] pub fn sat_w(x:W,y:W)->W{x.saturating_mul(y)}
        #[unsafe(no_mangle)] pub fn mid(x:W,y:W)->W{x.midpoint(y)}
        #[unsafe(no_mangle)] pub fn mid_l(x:L,y:L)->L{x.midpoint(y)}
        #[unsafe(no_mangle)] pub fn ceil(x:V,y:V)->V{x.div_ceil(y)}
        #[unsafe(no_mangle)] pub fn ceil_w(x:W,y:W)->W{x.div_ceil(y)}
        #[unsafe(no_mangle)] pub fn signed(x:L)->M{x.cast_signed()}
        #[unsafe(no_mangle)] pub fn unsigned(x:J)->V{x.cast_unsigned()}
        #[unsafe(no_mangle)] pub fn negative(x:M)->bool{x.is_negative()}
        #[unsafe(no_mangle)] pub fn positive(x:I)->bool{x.is_positive()}
        #[unsafe(no_mangle)] pub fn abs(x:M)->M{x.abs()}
        #[unsafe(no_mangle)] pub fn magnitude(x:M)->L{x.unsigned_abs()}
        #[unsafe(no_mangle)] pub fn capped(x:K)->K{x.saturating_abs()}
        #[unsafe(no_mangle)] pub fn wrap(x:J)->J{x.wrapping_abs()}
        #[unsafe(no_mangle)] pub fn invert(x:I)->I{x.wrapping_neg()}
        #[unsafe(no_mangle)] pub fn sat_n(x:M)->M{x.saturating_neg()}
        #[unsafe(no_mangle)] pub fn checked_a(x:J)->Option<J>{x.checked_abs()}
        #[unsafe(no_mangle)] pub fn checked_n(x:K)->Option<K>{x.checked_neg()}
        #[unsafe(no_mangle)] pub fn overflow_a(x:I)->bool{x.overflowing_abs().1}
        #[unsafe(no_mangle)] pub fn overflow_n(x:M)->M{x.overflowing_neg().0}
        #[unsafe(no_mangle)] pub fn qualifier(x:J)->Option<J>{<N<i16>>::checked_neg(x)}
        #[unsafe(no_mangle)] pub fn binary(x:V,y:V)->Option<V>{V::checked_mul(x,y)}
        #[unsafe(no_mangle)] pub fn callback(x:Option<K>)->Option<K>{x.and_then(K::checked_neg)}
        #[unsafe(no_mangle)] pub fn callback2(x:Option<L>)->u32{x.map_or(0,L::trailing_zeros)}
        #[unsafe(no_mangle)] pub fn from_ref(x:&U)->U{x.saturating_add(3)}
        #[unsafe(no_mangle)] pub fn ordered(x:&mut U)->Option<U>{U::checked_mul(*x,{*x=U::MIN;*x})}
    "#;
    for target in ["thumbv7em-none-eabi", "thumbv7em-none-eabihf"] {
        let Some(image) = compile("nonzero-methods", src, target, false) else {
            continue;
        };
        proved(check(&image, src), src);
        for (name, old, replacement) in [
            ("bits", "u8", "u16"),
            ("lead", "leading_zeros", "trailing_zeros"),
            ("low", "lowest_one", "highest_one"),
            ("top", "isolate_highest_one", "isolate_lowest_one"),
            ("count", "x.count_ones()", "W::MIN"),
            ("width", "bit_width", "count_ones"),
            ("power", "x.is_power_of_two()", "x==U::MIN"),
            ("plus", "checked_add(y)", "checked_add(1)"),
            ("plus_l", "checked_add(y)", "checked_add(y^0x100000000)"),
            ("up", "saturating_add(y)", "saturating_add(1)"),
            ("mult_i", "checked_mul(y)", "checked_mul(x)"),
            ("sat_u", "saturating_mul(y)", "saturating_mul(x)"),
            ("mid", "midpoint(y)", "midpoint(x)"),
            ("ceil", "div_ceil(y)", "div_ceil(x)"),
            ("negative", "is_negative", "is_positive"),
            ("magnitude", "unsigned_abs", "cast_unsigned"),
            ("capped", "saturating_abs", "wrapping_abs"),
            ("wrap", "wrapping_abs", "wrapping_neg"),
            ("invert", "wrapping_neg", "saturating_neg"),
            ("checked_a", "checked_abs", "checked_neg"),
            ("checked_n", "checked_neg", "checked_abs"),
            ("overflow_a", ".1", ".0.is_positive()"),
            ("overflow_n", "overflowing_neg", "overflowing_abs"),
            ("binary", "checked_mul(x,y)", "checked_mul(y,y)"),
            ("callback", "checked_neg", "checked_abs"),
            ("callback2", "map_or(0", "map_or(1"),
            ("from_ref", "saturating_add(3)", "saturating_add(4)"),
            ("ordered", "*x=U::MIN", "*x=U::MAX"),
        ] {
            changed_function_mismatches(&image, src, name, old, replacement);
        }
    }
}

#[test]
fn nonzero_method_arity_and_member_types_are_checked() {
    let id = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for decl in [
        "fn f(x:I)->I{x.saturating_add(1)}",
        "fn f(x:U)->Option<U>{x.checked_mul(1)}",
        "fn f(x:U)->Option<U>{x.checked_add(x)}",
        "fn f(x:U)->Option<U>{x.checked_neg()}",
        "fn f(x:U)->Option<U>{U::checked_mul(x)}",
        "fn f(x:I)->Option<I>{U::checked_mul(x,x)}",
        "fn f(x:U)->U{x.cast_unsigned()}",
        "fn f(x:U)->U{x.wrapping_neg()}",
        "fn f(x:U)->u32{x.count_ones()}",
        "fn f(x:Option<U>)->Option<U>{x.and_then(U::checked_mul)}",
        "fn f(x:Option<U>)->Option<I>{x.and_then(I::checked_neg)}",
        "fn f(x:Option<U>)->u32{x.map_or(0,U::BITS)}",
        "fn f(x:U)->bool{x.is_power_of_two(0)}",
        "fn f(x:I)->u32{x.bit_width().get()}",
        "fn f(x:&U)->U{x.wrapping_abs()}",
    ] {
        let src = format!("use core::num::{{NonZeroU32 as U,NonZeroI32 as I}}; #[no_mangle] {decl}");
        let status = check(&id, &src).funcs.remove(0).status;
        assert!(matches!(status, Status::Unsupported(_)), "{decl}: {status:?}");
    }
}
