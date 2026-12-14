//! UTF-8 string and byte string literals and borrowed str views.
use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_string_literals_and_views() {
    rust_source::check_fixture("rust_strings", 16);
}

fn zero(src: &str) -> Status {
    let prog = cverif::rust::parse_text("string.rs", src).unwrap();
    let image = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&prog, &image, &Default::default()).funcs.remove(0).status
}

#[test]
fn invalid_literals_and_unchecked_string_access_fail_closed() {
    for body in [
        r#""\u{dfff}".len()"#,
        r#""\u{_10}".len()"#,
        r#""\x80".len()"#,
        r#""\x+1".len()"#,
        r#"b"\u{a0}".len()"#,
        r#"b"ü".len()"#,
        r#"br"猫".len()"#,
        r#""bad\z".len()"#,
        r#""foo"suffix.len()"#,
        r#"s.as_bytes()[0] as usize"#,
        r#"(&s[..2]).len()"#,
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str)->usize {{ {body} }}"#);
        let result = zero(&src);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}

#[test]
fn rust_literals_have_no_terminator_and_str_checks_all_bytes() {
    for body in [
        r#""".len()"#,
        r#"b"".len()"#,
        r#""Ω".len() - 2"#,
        r#"br"abc".len() - 3"#,
        "\"a\r\nb\".len() - 3",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f()->usize {{ {body} }}"#);
        assert_eq!(zero(&src), Status::Proved, "{body}");
    }
    for body in [
        r#""a\0b".as_bytes()[2] as u32"#,
        r#"b"\xff"[0] as u32"#,
        "if s.len() == 1 && s.as_bytes()[0] == 255 { 1 } else { 0 }",
    ] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str)->u32 {{ {body} }}"#);
        let result = zero(&src);
        assert!(matches!(result, Status::Mismatch(_)), "{body}: {result:?}");
    }
}

#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

#[test]
fn rustc_byte_comparisons() {
    use std::{path::Path, process::Command};
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        return;
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/rust_comparisons.rs");
    let obj = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust_comparisons.o");
    let result = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            target,
            "-O",
        ])
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let program = std::fs::read_to_string(src).unwrap();
    let run = |src: &str, image: &Image| {
        let prog = cverif::rust::parse_text("rust_comparisons.rs", src).unwrap();
        verify(&prog, image, &Default::default())
    };
    let mut image = Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap();
    if image.externals.values().any(|name| name == "memcmp") {
        let r = run(&program, &image);
        assert!(
            r.funcs
                .iter()
                .any(|f| matches!(&f.status,Status::Unsupported(why) if why.contains("memcmp")))
        );
        assert!(!r.funcs.iter().any(|f| matches!(&f.status, Status::Mismatch(_))));
        if let Some(why) = toolchain::arm_link_missing() {
            eprintln!("skipping linked memcmp test: {why}");
            return;
        }
        image = Image::from_elf(&minilib::read(&obj)).unwrap();
    }
    let r = run(&program, &image);
    let mut bytes = 0;
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{f:?}");
        if f.name != "memcmp" {
            bytes += 1;
        }
    }
    assert_eq!(bytes, 16);
    let wrong = program
        .replace("GET", "GOT")
        .replace(".rs", ".ts")
        .replace("猫", "犬")
        .replace("aZ", "az");
    let r = run(&wrong, &image);
    for name in ["prefix", "suffix", "ne"] {
        let f = r.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
    let fold = r.funcs.iter().find(|f| f.name == "fold").unwrap();
    assert_eq!(fold.status, Status::Proved);
}

#[test]
fn unbounded_comparisons_must_not_assume_short_inputs() {
    for body in ["s == t", "s.starts_with(t)", "t.ends_with(s)", "s.is_ascii()"] {
        let src = format!(r#"#[no_mangle] pub extern "C" fn f(s:&str,t:&str)->bool {{ {body} }}"#);
        let result = zero(&src);
        assert!(matches!(result, Status::Unsupported(_)), "{body}: {result:?}");
    }
}
