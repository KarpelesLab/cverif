use cverif::image::Image;
use cverif::verify::{Status, verify};
use std::{path::Path, process::Command};

#[test]
fn layout_must_be_known_at_external_boundaries() {
    let src = "#[no_mangle] pub fn f(s: &Pair) -> u32 {s.b} struct Pair {a:u32,b:u32}";
    let code = Image::from_raw(&[0x40, 0x68, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let run = |s: &str| {
        let p = cverif::rust::parse_text("structs.rs", s).unwrap();
        verify(&p, &code, &Default::default()).funcs[0].status.clone()
    };
    assert!(matches!(run(src), Status::Unsupported(_)));
    let known = src.replace("struct Pair", "#[repr(C)] struct Pair");
    assert_eq!(run(&known), Status::Proved);
    assert!(matches!(run(&known.replace("s.b", "s.a")), Status::Mismatch(_)));
    assert!(matches!(
        run(&known.replace("repr(C)", "repr(packed)")),
        Status::Unsupported(_)
    ));
}

#[test]
fn rustc_record_layout_and_values() {
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        return;
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/rust_structs.rs");
    let obj = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust_structs.o");
    let p = cverif::c::parse_files(std::slice::from_ref(&src), &Default::default()).unwrap();
    for level in ["opt-level=2", "opt-level=s"] {
        let result = Command::new("rustc")
            .args([
                "--edition=2024",
                "--crate-type=lib",
                "--emit=obj",
                "--target",
                target,
                "-C",
                level,
            ])
            .arg(&src)
            .arg("-o")
            .arg(&obj)
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let i = Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap();
        let r = verify(&p, &i, &Default::default());
        assert_eq!(r.funcs.len(), 23, "{:?}", r.absent);
        let bad: Vec<_> = r
            .funcs
            .iter()
            .filter(|f| f.status != Status::Proved)
            .map(|f| (&f.name, &f.status))
            .collect();
        assert!(bad.is_empty(), "{level}: {bad:?}");
    }
}

#[test]
fn only_declared_discriminants_are_valid() {
    let src = r#"#[repr(u8)] pub enum Bit { Off, On }
        #[no_mangle] pub extern "C" fn f(b: Bit) -> u32 {
            match b { Bit::Off => 0, Bit::On => 1 }
        }"#;
    let code = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let run = |s: &str| {
        let p = cverif::rust::parse_text("enum.rs", s).unwrap();
        verify(&p, &code, &Default::default()).funcs.remove(0)
    };
    let f = run(src);
    assert_eq!(f.status, Status::Proved);
    assert!(f.assumes.iter().any(|a| a.contains("valid discriminants")));
    assert!(matches!(
        run(&src.replace("Off, On", "Off, On = 2")).status,
        Status::Mismatch(_)
    ));
    assert!(matches!(
        run(&src.replace("#[repr(u8)]", "")).status,
        Status::Unsupported(_)
    ));
}

#[test]
fn trait_competition_and_drop_are_not_ignored() {
    let src = "#[repr(C)] struct S {x:u32}
        impl S { fn get(&mut self) -> u32 {self.x} }
        #[no_mangle] pub fn f(x:&mut S) -> u32 {x.get()}";
    let p = cverif::rust::parse_text("s.rs", src).unwrap();
    let code = Image::from_raw(&[0, 0x68, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    assert_eq!(verify(&p, &code, &Default::default()).funcs[0].status, Status::Proved);
    let ambiguous =
        format!("{src} trait Read {{ fn get(&self) -> u32; }} impl Read for S {{ fn get(&self)->u32 {{ 7 }} }}");
    let p = cverif::rust::parse_text("s.rs", &ambiguous).unwrap();
    assert!(matches!(
        verify(&p, &code, &Default::default()).funcs[0].status,
        Status::Unsupported(_)
    ));
    let drop = format!("{src} impl Drop for S {{ fn drop(&mut self) {{self.x = 0;}} }}");
    assert!(cverif::rust::parse_text("s.rs", &drop).is_err());
}

#[test]
fn static_dispatch_checks_the_chosen_body() {
    let src = "#[repr(C)] struct S { x:u32 }
        trait Value {fn get(&self)->u32;}
        impl Value for S {fn get(&self)->u32 {self.x}}
        #[no_mangle] pub fn f(x:&S) -> u32 {x.get()}";
    let code = Image::from_raw(&[0, 0x68, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let run = |s: &str| {
        let p = cverif::rust::parse_text("traits.rs", s).unwrap();
        verify(&p, &code, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(run(src), Status::Proved);
    assert!(matches!(run(&src.replace("self.x", "self.x ^ 1")), Status::Mismatch(_)));
    let ambiguous =
        format!("{src} trait Other {{fn get(&self)->u32;}} impl Other for S {{fn get(&self)->u32 {{ 4 }} }}");
    assert!(matches!(run(&ambiguous), Status::Unsupported(_)));
    assert_eq!(
        run(&ambiguous.replace("x.get()", "<S as Value>::get(x)")),
        Status::Proved
    );
}
