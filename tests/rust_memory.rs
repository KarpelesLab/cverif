//! Rust references and array access with source bounds obligations.
use cverif::image::Image;
use cverif::verify::{Options, Status, verify};
use std::{path::Path, process::Command};

fn raw(src: &str, code: &[u8]) -> Status {
    let p = cverif::rust::parse_text("input.rs", src).unwrap();
    let i = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    let r = verify(&p, &i, &Options::default());
    assert_eq!(r.funcs.len(), 1, "{:?}", r.absent);
    r.funcs[0].status.clone()
}

#[test]
fn safe_index_is_a_proof_obligation() {
    // ldr r0, [r0, #4]; bx lr
    let code = &[0x40, 0x68, 0x70, 0x47];
    let src = "#[no_mangle] pub fn f(a:&[u32; 2], i:usize) -> u32 { a[1] }";
    assert_eq!(raw(src, code), Status::Proved);
    assert!(matches!(raw(&src.replace("a[1]", "a[0]"), code), Status::Mismatch(_)));
    for index in ["2", "i", "i % 3"] {
        let status = raw(&src.replace("a[1]", &format!("a[{index}]")), code);
        assert!(matches!(status, Status::Unsupported(_)), "{index}: {status:?}");
    }
}

#[test]
fn aliasing_through_borrowed_locals() {
    let code = &[0x01, 0x30, 0x70, 0x47]; // adds r0, #1; bx lr
    let src = "#[no_mangle] fn f(mut x:u32)->u32 { let p=&mut x; *p=(*p).wrapping_add(1); x }";
    assert_eq!(raw(src, code), Status::Proved);
    assert!(matches!(raw(src, &[0x70, 0x47]), Status::Mismatch(_)));
    let p = cverif::rust::parse_text(
        "test.rs",
        r#"
        fn set(p: &mut u32) -> u32 { *p = 4; 5 }
        fn test(mut x: u32) -> u32 { set(&mut x) + x }
    "#,
    )
    .unwrap();
    assert!(
        p.funcs[1]
            .unsupported
            .as_deref()
            .is_some_and(|s| s.contains("dependent effects"))
    );
}

#[test]
fn thumb_references_and_arrays() {
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        eprintln!("skipping rustc objects: install the {target} target");
        return;
    }
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/rust_memory.rs");
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust_memory.o");
    let p = cverif::rust::parse_text("rust_memory.rs", &std::fs::read_to_string(&source).unwrap()).unwrap();
    for level in ["2", "s"] {
        let output = Command::new("rustc")
            .args([
                "--edition=2024",
                "--crate-type=lib",
                "--target",
                target,
                "--emit=obj",
                "-C",
                &format!("opt-level={level}"),
            ])
            .arg(&source)
            .arg("-o")
            .arg(&path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let image = Image::from_elf(&std::fs::read(&path).unwrap()).unwrap();
        let r = verify(&p, &image, &Options::default());
        let names = ["increment", "local", "weighted", "select", "guarded", "set", "update"];
        for name in names {
            let f = r
                .funcs
                .iter()
                .find(|f| f.name == name)
                .unwrap_or_else(|| panic!("{name}: {:?}", r.absent));
            assert_eq!(f.status, Status::Proved, "{name} at {level}");
        }
    }
}
