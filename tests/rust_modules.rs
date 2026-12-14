//! Crate paths refer to the source module even for exported functions.
use cverif::c::exec::bind_symbols;
use cverif::image::Image;
use cverif::verify::{Status, verify};

#[test]
fn native_symbols_require_every_module_segment() {
    let src = r#"
        mod a { pub fn add(x:u32) -> u32 { x.wrapping_add(1) } }
        mod b { pub fn add(x:u32) -> u32 { x.wrapping_add(2) } }
        pub fn add(x:u32) -> u32 { x.wrapping_add(3) }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let bind = |names: &str| {
        let i = Image::from_raw(&[1, 0x30, 0x70, 0x47, 2, 0x30, 0x70, 0x47], 0x1000, names).unwrap();
        bind_symbols(&p, &i).funcs
    };
    for symbols in [
        "1000 T _RNvNtCs5_3app1a3add\n1004 T _RNvNtCs5_3app1b3add\n",
        "1000 T _ZN3app1a3add17h0123456789abcdefE\n1004 T _ZN3app1b3add17hf123456789abcdefE\n",
    ] {
        assert_eq!(bind(symbols), [Some(0x1000), Some(0x1004), None]);
    }
    assert_eq!(
        bind("1000 T _RNvNtCs1_3app1a3add\n1004 T _RNvNtCs2_3app1a3add\n"),
        [None; 3]
    );
    assert_eq!(
        bind("1000 T _RNvNvC3app1a3add\n1004 T _RNvC3app3add\n"),
        [None, None, Some(0x1004)]
    );
}

#[test]
fn calls_follow_module_paths_and_renames() {
    let src = r#"
        use crate::math::{self as m, inner::{apply as call, sum}};
        #[no_mangle] pub extern "C" fn f(x: u32) -> u32 {
            let a = call(x);
            let b = sum(a);
            m::add(b)
        }
        pub fn add(x:u32)->u32 { x.wrapping_add(1) }
        mod math {
            #[export_name = "math_add"] pub extern "C" fn add(x:u32)->u32 { x.wrapping_add(2) }
            pub mod inner {
                use super::add as outer;
                use crate as root;
                pub use super::super::add as sum;
                pub fn apply(x:u32)->u32 {
                    let y = self::outer(x);
                    root::add(y)
                }
            }
        }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let check = |n| {
        let image = Image::from_raw(&[n, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(check(6), Status::Proved);
    assert!(matches!(check(5), Status::Mismatch(_)));
}

#[test]
fn unsupported_names_never_fall_back_to_a_similar_function() {
    for (prefix, path) in [
        ("", "add"),
        ("", "crate::missing::add"),
        ("", "super::super::add"),
        ("use self::alias as add; use self::add as alias;", "add"),
        ("use missing::add;", "add"),
    ] {
        let src = format!(
            r#"
            pub fn add(x:u32) -> u32 {{ x }}
            mod m {{
                {prefix}
                #[no_mangle] pub extern "C" fn f(x:u32) -> u32 {{ {path}(x) }}
            }}
        "#
        );
        let p = cverif::rust::parse_text("demo.rs", &src).unwrap();
        assert!(p.funcs[1].unsupported.is_some(), "{src}");
    }
    for src in [
        "mod m {} mod m {}",
        "mod m { use other::f as u32; }",
        "mod m { use super::*; }",
        "mod m { use a::f; use b::f; }",
    ] {
        assert!(cverif::rust::parse_text("demo.rs", src).is_err(), "{src}");
    }
}

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn write(dir: &Path, name: &str, src: &str) -> PathBuf {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, src).unwrap();
    path
}

#[test]
fn module_paths_and_file_numbers_are_shared_in_either_input_order() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-files");
    let root = write(
        &dir,
        "lib.rs",
        r#"
        mod math;
        mod inner { pub mod nested; }
        #[path = "common/path.rs"] mod imported;
        #[no_mangle] pub extern "C" fn f(x:u32) -> u32 {
            let y = math::ops::add(x);
            let z = inner::nested::add(y);
            imported::add(z)
        }
    "#,
    );
    write(&dir, "math.rs", "pub mod ops;");
    write(
        &dir,
        "math/ops/mod.rs",
        "pub fn add(x: u32) -> u32 {\n x.wrapping_add(1)\n}",
    );
    write(&dir, "inner/nested.rs", "pub fn add(x:u32)->u32{x.wrapping_add(2)}");
    write(&dir, "common/path.rs", "mod internal; pub use self::internal::add;");
    write(&dir, "common/internal.rs", "pub fn add(x:u32)->u32{x.wrapping_add(3)}");
    let mut opts = cverif::c::Options::default();
    opts.rust.crate_name = Some("demo".into());
    let all = cverif::c::collect_sources(&dir).unwrap();
    let image = Image::from_raw(&[6, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for files in [vec![root], all.clone(), all.into_iter().rev().collect()] {
        let p = cverif::c::parse_files(&files, &opts).unwrap();
        assert_eq!(p.units.len(), 1, "{:?}", p.units);
        assert_eq!(p.files.len(), 6);
        assert_eq!(p.funcs.len(), 4);
        assert!(p.funcs.iter().any(|f| &*f.name == "demo::math::ops::add"));
        let r = verify(&p, &image, &Default::default());
        assert_eq!(r.funcs[0].status, Status::Proved);
        assert!(
            r.src_points
                .iter()
                .any(|p| p.line == 2 && Path::new(&p.file).ends_with("math/ops/mod.rs"))
        );
    }
}

#[test]
fn missing_ambiguous_and_recursive_files_are_errors() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-files-errors");
    let root = write(&dir, "lib.rs", "mod missing;");
    let error = |root: &PathBuf| {
        cverif::c::parse_files(std::slice::from_ref(root), &Default::default())
            .err()
            .unwrap()
    };
    assert!(error(&root).contains("missing Rust module"));
    fs::write(&root, "mod a;").unwrap();
    write(&dir, "a.rs", "fn f(){}");
    write(&dir, "a/mod.rs", "fn f(){}");
    assert!(error(&root).contains("ambiguous Rust module"));
    let cycle = write(&dir, "cycle.rs", r#"#[path="cycle.rs"] mod m;"#);
    assert!(error(&cycle).contains("cyclic Rust module"));
    // In-memory parsing has no ambient filesystem access, even when
    // the supplied name identifies a source file that exists.
    assert!(cverif::rust::parse_text(root.to_str().unwrap(), "mod a;").is_err());
}

#[test]
fn rustc_multifile_crate_and_changed_child() {
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        eprintln!("skipping rustc modules: install the {target} target");
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rustc-modules");
    let root = write(
        &dir,
        "lib.rs",
        r#"#![no_std]
        #![crate_name = "math_demo"]
        pub mod math;
        pub mod other;
        use crate::math::{self as m, inner::{apply as call, sum}};
        #[unsafe(no_mangle)] pub extern "C" fn run(x: u32) -> u32 {
            let a = call(x);
            let b = sum(a);
            let c = m::add(b);
            other::add(c)
        }
        #[inline(never)]
        pub fn add(x:u32)->u32 { x.wrapping_add(1) }
    "#,
    );
    write(
        &dir,
        "math.rs",
        r#"
        #[inline(never)]
        pub fn add(x:u32)->u32 { x.wrapping_add(2) }
        pub mod inner;
    "#,
    );
    write(
        &dir,
        "other/mod.rs",
        "#[inline(never)] pub fn add(x:u32)->u32{x.wrapping_add(4)}",
    );
    let child_src = r#"
        use super::add as outer;
        use crate as root;
        pub use super::super::add as sum;
        #[inline(never)]
        pub fn apply(x:u32)->u32 {
            let y = self::outer(x);
            root::add(y).rotate_left(7)
        }
    "#;
    let child = write(&dir, "math/inner.rs", child_src);
    let obj = dir.join("lib.o");
    let output = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            target,
            "-C",
            "opt-level=s",
        ])
        .arg(&root)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let verify = |src: &Path| {
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .arg(&obj)
            .arg(src)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_ne!(
            out.status.code(),
            Some(2),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), stdout)
    };
    for arg in [&root, &dir] {
        let (status, stdout) = verify(arg);
        assert_eq!(status, Some(0), "{stdout}");
        for name in [
            "run",
            "math_demo::add",
            "math_demo::math::add",
            "math_demo::other::add",
            "math_demo::math::inner::apply",
        ] {
            assert!(
                stdout
                    .lines()
                    .any(|l| l.starts_with("PROVED") && l.split_whitespace().nth(1) == Some(name)),
                "{name}: {stdout}"
            );
        }
    }
    fs::write(&child, child_src.replace("rotate_left(7)", "rotate_left(8)")).unwrap();
    let (status, stdout) = verify(&root);
    assert_eq!(status, Some(1), "{stdout}");
    assert!(
        stdout
            .lines()
            .any(|l| l.starts_with("MISMATCH") && l.contains("math_demo::math::inner::apply")),
        "{stdout}"
    );
}

#[test]
fn file_selection_uses_the_same_configuration_as_the_crate() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-module-cfg");
    let root = write(
        &dir,
        "lib.rs",
        r#"
        #![no_std]
        #[cfg(not(feature="fast"))] mod slow;
        #[cfg_attr(feature="fast", path="fast.rs")] mod active;
    "#,
    );
    write(&dir, "fast.rs", r#"#[cfg(feature="fast")] pub fn f(x:u32)->u32{x}"#);
    let mut opts = cverif::c::Options::default();
    opts.rust.crate_name = Some("configured".into());
    opts.rust.add_cfg("feature=\"fast\"").unwrap();
    let p = cverif::c::parse_files(&[root], &opts).unwrap();
    assert_eq!(&*p.funcs[0].name, "configured::active::f");
}
