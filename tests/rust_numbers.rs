//! Rust arithmetic against real rustc output, including inputs a C built-in
//! would treat as undefined.
use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::{path::Path, process::Command};

fn check(image: &Image, src: &str) -> Report {
    let prog = cverif::rust::parse_text("numbers.rs", src).unwrap();
    verify(&prog, image, &Options::default())
}

fn compile(tag: &str, src: &str, target: &str) -> Option<Image> {
    let out = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&out.stdout).trim()).is_dir() {
        eprintln!("skipping Rust numeric object test: install the {target} target");
        return None;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rust-numbers-{tag}-{target}"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("numbers.rs");
    let obj = dir.join("numbers.o");
    std::fs::write(&path, src).unwrap();
    let out = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            target,
            "-O",
            "-C",
            "overflow-checks=off",
        ])
        .arg(&path)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some(Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap())
}

fn proved(image: &Image, src: &str) {
    let r = check(image, src);
    let failures: Vec<_> = r
        .funcs
        .iter()
        .filter(|f| f.status != Status::Proved)
        .map(|f| (&f.name, &f.status))
        .collect();
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(r.funcs.len(), src.matches("pub extern").count(), "{:?}", r.absent);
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
    let Some(image) = compile("integer", src, "thumbv7em-none-eabi") else {
        return;
    };
    proved(&image, src);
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
