//! Crate paths refer to the source module even for exported functions.
use cverif::c::exec::bind_symbols;
use cverif::image::Image;
use cverif::verify::{Status, verify};

#[path = "support/rust_source.rs"]
mod rust_source;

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
        "mod m { use self::*; }",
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
fn path_invoked_local_macros_discover_their_files_during_directory_loading() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rust-macro-module");
    let source = r#"
        mod exports { #[macro_export] macro_rules! mount { ($name:ident) => { mod $name; } } }
        crate::mount!(math);
    "#;
    let root = write(&dir, "lib.rs", source);
    let child = write(&dir, "math.rs", "#[no_mangle] pub fn f(x:u32)->u32 { x }");
    let p = cverif::c::parse_files(&[child, root.clone()], &Default::default()).unwrap();
    assert_eq!(p.units.len(), 1);
    assert_eq!(p.files.len(), 2);
    assert_eq!(p.funcs.len(), 1);
    // Parsing an in-memory string still never reads neighboring files.
    assert!(cverif::rust::parse_text(root.to_str().unwrap(), source).is_err());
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

#[test]
fn local_globs_follow_visibility_and_explicit_precedence() {
    let source = r#"
        mod a { pub fn step(x:u32)->u32 { x+1 } }
        mod b { pub fn step(x:u32)->u32 { x+2 } }
        mod c {
            use crate::a as first;
            use first::*;
            use crate::b::step;
            #[no_mangle] pub extern "C" fn f(x:u32)->u32 { step(x) }
        }
    "#;
    let image = Image::from_raw(&[2, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |src: &str| {
        let p = cverif::rust::parse_text("app.rs", src).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(check(source), Status::Proved);
    let reordered = source
        .replace("use first::*;", "")
        .replace("use crate::b::step;", "use crate::b::step; use first::*;");
    assert_eq!(check(&reordered), Status::Proved);
    let local = source.replace("use crate::b::step;", "fn step(x:u32)->u32 { x+2 }");
    assert_eq!(check(&local), Status::Proved);
    let hidden = source.replace("use crate::b::step;", "mod nested { use crate::b::*; }");
    assert!(matches!(check(&hidden), Status::Mismatch(_)));
    let sibling = hidden.replace("use first::*;", "");
    assert!(matches!(check(&sibling), Status::Unsupported(_)));
    let private = source
        .replace("pub fn step", "fn step")
        .replace("use crate::b::step;", "");
    assert!(matches!(check(&private), Status::Unsupported(_)));
    let duplicate = source.replace("use first::*;", "use first::*; use crate::a::*;");
    assert_eq!(check(&duplicate), Status::Proved);
}

#[test]
fn local_globs_resolve_types_traits_and_identical_reexports() {
    let src = r#"
        mod storage {
            #[repr(C)] pub struct Value(pub u32);
            pub trait Read { fn get(&self)->u32; }
            impl Read for Value { fn get(&self)->u32 {self.0} }
            pub const N:u32=3;
        }
        mod facade { pub(crate) use crate::storage::*; }
        use crate::{storage::*,facade::*};
        #[no_mangle] pub extern "C" fn f(x:&Value)->u32 { x.get() + N }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let image = Image::from_raw(&[0, 0x68, 3, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    assert_eq!(verify(&p, &image, &Default::default()).funcs[0].status, Status::Proved);
}

#[test]
fn trait_reexports_apply_only_in_the_importing_module() {
    let src = r#"
        mod storage {
            #[repr(C)] pub struct Value(pub u32);
            pub trait Read { fn get(&self)->u32; }
            impl Read for Value { fn get(&self)->u32 { self.0 } }
        }
        mod facade { pub use crate::storage::Read as Renamed; }
        mod users {
            use crate::facade::Renamed as Alias;
            pub fn renamed(x:&crate::storage::Value)->u32 { x.get() }
            pub mod inner {
                use crate::facade::*;
                pub fn via_glob(x:&crate::storage::Value)->u32 { x.get() }
            }
            pub mod sibling {
                use core::mem::size_of;
                pub fn hidden(x:&crate::storage::Value)->u32 { x.get() }
            }
        }
        pub fn root(x:&crate::storage::Value)->u32 { x.get() }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let supported = |name: &str| p.funcs.iter().find(|f| &*f.name == name).unwrap().unsupported.is_none();
    assert!(supported("app::users::renamed"));
    assert!(supported("app::users::inner::via_glob"));
    assert!(!supported("app::users::sibling::hidden"));
    assert!(!supported("app::root"));
}

#[test]
fn unresolved_or_competing_globs_cannot_fall_back_to_a_known_name() {
    for other in [
        "mod b { pub fn step(x:u32)->u32 { x+2 } } use b::*;",
        "mod b { #[cfg(maybe)] pub fn step(x:u32)->u32 { x+2 } } use b::*;",
        "mod b { pub type u32=i32; } use b::*;",
        "use unknown::*;",
        "mod parent { mod private { pub fn choose() {} } } use crate::parent::private::*;",
        "use core::mem::*;",
        "mod b { pub use crate::c::*; } mod c { pub use crate::b::*; } use b::*;",
    ] {
        let src = format!(
            r#"
            mod a {{ pub fn step(x:u32)->u32 {{ x+1 }} }}
            use a::*;
            {other}
            #[no_mangle] pub extern "C" fn f(x:u32)->u32 {{ step(x) }}
        "#
        );
        assert!(cverif::rust::parse_text("app.rs", &src).is_err(), "{src}");
    }
}

#[test]
fn rustc_globs_across_files_observe_local_visibility_and_explicit_imports() {
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        eprintln!("skipping rustc globs: install the {target} target");
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rustc-globs");
    let root_src = r#"#![no_std]
        pub mod a;
        pub mod b;
        mod caller;
        mod prelude {pub(crate) use crate::a::*;}
    "#;
    let root = write(&dir, "lib.rs", root_src);
    let caller_src = r#"
        use crate::{prelude::*,b::{*,choose}};
        #[unsafe(no_mangle)] pub extern "C" fn via_import(x:Word)->Word {
            choose(secret(widen(x))) + STEP + BONUS
        }
        mod child {
            use super::*;
            #[unsafe(no_mangle)] pub extern "C" fn inherited(x:Word)->Word { choose(x) ^ STEP }
        }
    "#;
    write(&dir, "caller.rs", caller_src);
    let a_src = r#"
        pub type Word=u32;
        pub(super) const STEP:Word=3;
        #[inline(always)] pub fn choose(x:Word)->Word {x.wrapping_add(1)}
        #[inline(always)] pub fn widen(x:Word)->Word {x ^ STEP}
        fn secret(x:Word)->Word {x.wrapping_add(2)}
    "#;
    write(&dir, "a.rs", a_src);
    let b_src = r#"
        pub const BONUS:u32=7;
        #[inline(always)] pub fn choose(x:u32)->u32 {x.wrapping_add(5)}
        #[inline(always)] pub fn secret(x:u32)->u32 {x.rotate_left(1)}
    "#;
    let b = write(&dir, "b.rs", b_src);

    let obj = dir.join("lib.o");
    let output = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            target,
            "-C",
            "opt-level=2",
        ])
        .arg(&root)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    for (changed, status) in [(false, "PROVED"), (true, "MISMATCH")] {
        if changed {
            fs::write(&b, b_src.replace("wrapping_add(5)", "wrapping_add(1)")).unwrap();
        }
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .arg(&obj)
            .arg(&root)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            out.status.code(),
            Some(i32::from(changed)),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        for name in ["via_import", "inherited"] {
            assert!(
                stdout
                    .lines()
                    .any(|l| l.starts_with(status) && l.split_whitespace().nth(1) == Some(name)),
                "{name}: {stdout}"
            );
        }
    }
}

#[test]
fn local_globs_apply_restricted_visibility_to_each_member() {
    let src = r#"
        mod outer {
            pub mod details {
                pub(in crate::outer) fn step(x:u32)->u32 {x+3}
                pub(self) const HIDDEN:u32=7;
            }
            mod child {
                use super::details::*;
                #[no_mangle] pub extern "C" fn f(x:u32)->u32 { step(x) }
            }
        }
        use crate::outer::details::*;
        #[no_mangle] pub extern "C" fn g(x:u32)->u32 { step(x) }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let image = Image::from_raw(
        &[3, 0x30, 0x70, 0x47, 3, 0x30, 0x70, 0x47],
        0x1000,
        "00001000 T f\n00001004 T g\n",
    )
    .unwrap();
    let report = verify(&p, &image, &Default::default());
    assert_eq!(
        report.funcs.iter().find(|f| f.name == "f").unwrap().status,
        Status::Proved
    );
    assert!(matches!(
        report.funcs.iter().find(|f| f.name == "g").unwrap().status,
        Status::Unsupported(_)
    ));
    let hidden = cverif::rust::parse_text("app.rs", &src.replace("step(x)", "x+HIDDEN")).unwrap();
    assert!(
        hidden
            .funcs
            .iter()
            .filter(|f| matches!(&*f.name, "f" | "g"))
            .all(|f| f.unsupported.is_some())
    );
}

#[test]
fn rustc_primitive_modules_and_type_names() {
    rust_source::check_fixture("rust_primitive_modules", 3);
}

#[test]
fn rustc_ffi_aliases() {
    rust_source::check_fixture_with("rust_ffi", 5, |image| {
        let src = include_str!("corpus/rust_ffi.rs")
            .replace("Bytes { ptr, len }", "Bytes { ptr, len: len.wrapping_add(1) }")
            .replace("*bytes.ptr as c_uint", "*bytes.ptr as c_schar as c_uint")
            .replace("+ (y as Int)", "- (y as Int)")
            .replace("<< 32", "<< 31")
            .replace(">> 31", ">> 30");
        let p = cverif::rust::parse_text("ffi.rs", &src).unwrap();
        let report = verify(&p, image, &Default::default());
        assert_eq!(report.funcs.len(), 5);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn ffi_aliases_require_standard_paths_and_known_char_sign() {
    let image = Image::from_raw(&[1, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |source: &str, opts: &cverif::c::Options| {
        let p = cverif::c::parse_text("ffi.rs", source, opts).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    let source = "use core::ffi::c_uchar as Byte;
        #[no_mangle] fn f()->usize { std::mem::size_of::<Byte>() }";
    let opts = cverif::c::Options::default();
    assert_eq!(check(source, &opts), Status::Proved);
    assert_eq!(check(&source.replace("core::ffi", "std::ffi"), &opts), Status::Proved);
    let shadowed = format!("mod core {{ pub mod ffi {{ pub type c_uchar = u16; }} }} {source}");
    assert!(matches!(check(&shadowed, &opts), Status::Mismatch(_)));
    for bad in [
        source.replace("core::ffi", "other::ffi"),
        source.replace("c_uchar", "c_void"),
    ] {
        assert!(matches!(check(&bad, &opts), Status::Unsupported(_)), "{bad}");
    }
    // An unsigned c_char zero-extends 255. A signed one sign-extends it.
    let char_src = "#[no_mangle] fn f()->u32 { ((255u8 as core::ffi::c_char) as u32 == 255) as u32 }";
    assert!(matches!(check(char_src, &opts), Status::Unsupported(_)));
    let mut arm = opts;
    for flag in ["target_arch=\"arm\"", "target_os=\"none\"", "target_abi=\"eabi\""] {
        arm.rust.add_cfg(flag).unwrap();
    }
    assert_eq!(check(char_src, &arm), Status::Proved);
    arm.rust.cfg.remove("target_os=\"none\"");
    assert!(matches!(check(char_src, &arm), Status::Unsupported(_)));
}

#[test]
fn rustc_hint_globs_and_local_spin_loops() {
    rust_source::check_fixture_with("rust_hint_imports", 6, |image| {
        let changed = include_str!("corpus/rust_hint_imports.rs")
            .replace("core::sync::atomic::spin_loop_hint();", "();")
            .replace(" spin_loop();", "")
            .replace("wait();", "")
            .replace("41", "42")
            .replace("25", "26");
        let program = cverif::rust::parse_text("hints.rs", &changed).unwrap();
        let report = verify(&program, image, &Default::default());
        assert_eq!(report.funcs.len(), 6);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn hint_globs_require_a_known_root_and_unambiguous_names() {
    for root in ["core", "std"] {
        for src in [
            format!("mod {root} {{}} use {root}::hint::*;"),
            format!("use {root}::hint::*; mod m {{ pub mod {root} {{}} }} use m::*;"),
            format!("use {root}::hint::*; mod m {{ pub fn spin_loop() {{}} }} use m::*;"),
            format!("use {root}::hint::*; mod m {{ pub fn cold_path() {{}} }} use m::*;"),
            format!("use {root}::hint::*; mod m {{ pub enum Locality {{}} }} use m::*;"),
        ] {
            assert!(cverif::rust::parse_text("hints.rs", &src).is_err(), "{src}");
        }
        // A local library root names the local module. Its function has
        // no YIELD event and contributes to the return value instead.
        let src = format!(
            "mod {root} {{ pub mod hint {{ pub fn spin_loop()->u32 {{ 3 }} }} }}
             use {root}::hint::*; #[no_mangle] pub fn f()->u32 {{ spin_loop() }}"
        );
        let image = Image::from_raw(&[3, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        let check = |src: &str| {
            let program = cverif::rust::parse_text("hints.rs", src).unwrap();
            verify(&program, &image, &Default::default()).funcs.remove(0).status
        };
        assert_eq!(check(&src), Status::Proved);
        assert!(matches!(check(&src.replace("{ 3 }", "{ 4 }")), Status::Mismatch(_)));
        let source = |call: &str| format!("use {root}::hint::*; #[no_mangle] pub fn f()->u32 {{ {call}; 3 }}");
        assert!(matches!(check(&source("spin_loop()")), Status::Mismatch(_)));
        for call in ["spin_loop(1)", "assert_unchecked(true)", "missing()"] {
            let status = check(&source(call));
            assert!(matches!(status, Status::Unsupported(_)), "{root}: {call}: {status:?}");
        }
    }
}

#[test]
fn rustc_primitive_module_imports() {
    rust_source::check_fixture_with("rust_primitive_imports", 10, |image| {
        let changed = include_str!("corpus/rust_primitive_imports.rs")
            .replace("usize::MAX ^ x.wrapping_add", "usize::MIN ^ x.wrapping_add")
            .replace("rotate_right(3)", "rotate_right(4)")
            .replace("i16::MIN", "i16::MAX")
            .replace("usize::BITS as usize", "usize::MIN")
            .replace("usize = 17", "usize = 19")
            .replace("x.wrapping_sub(usize::MAX)", "x.wrapping_sub(usize::MIN)")
            .replace("x.wrapping_add(usize::MAX)", "x.wrapping_add(usize::MIN)")
            .replace("MAX ^ (LOW as usize)", "MIN ^ (LOW as usize)")
            .replace("HIGH.wrapping_sub(x)", "LOW.wrapping_sub(x)")
            .replace("Word::MAX", "Word::MIN");
        let p = cverif::rust::parse_text("names.rs", &changed).unwrap();
        let report = verify(&p, image, &Default::default());
        assert_eq!(report.funcs.len(), 10);
        for f in report.funcs {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        }
    });
}

#[test]
fn primitive_imports_must_resolve_to_the_matching_standard_module() {
    for prefix in [
        "use other::usize;",
        "use core::u8 as usize;",
        "use std::str as usize;",
        "use core::bool;",
        "use core::usize; mod core { pub mod usize {} }",
        "use std::usize; use custom as std;",
        "mod m { pub mod usize { pub const MAX:usize = 2; } } use m::*;",
        "mod m { pub mod str {} } use m::*;",
        "mod m { pub type Word=u16; } use m::Word as usize;",
        "use core::usize::*; mod names { pub mod core {} } use names::*;",
        "use core::str::*;",
        "use core::usize::*; use core::u16::*;",
    ] {
        let src = format!("{prefix} #[no_mangle] fn f(x:usize)->usize {{ x ^ usize::MAX }}");
        assert!(cverif::rust::parse_text("names.rs", &src).is_err(), "{prefix}");
    }
    for item in ["use core::u8 as usize;", "use crate::Word as usize;"] {
        let src = format!("type Word=u16; #[no_mangle] fn f(x:usize)->usize {{ {item} x ^ usize::MAX }}");
        let p = cverif::rust::parse_text("names.rs", &src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{item}");
    }
}

#[test]
fn primitive_module_paths_preserve_shadowing() {
    let src = "mod u32 { pub const MAX:u32 = 0; } #[no_mangle] pub fn f(x:u32)->u32 { x ^ u32::MAX }";
    let check = |source: &str| {
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        let p = cverif::rust::parse_text("names.rs", source).unwrap();
        let mut report = verify(&p, &image, &Default::default());
        assert_eq!(report.funcs.len(), 1, "{source} {:?}", report.absent);
        report.funcs.remove(0).status
    };
    assert_eq!(check(src), Status::Proved);
    assert!(matches!(check(&src.replace("= 0", "= 1")), Status::Mismatch(_)));
    for prefix in [
        "use core::str;",
        "use core::{str::{self, Utf8Error}};",
        "extern crate core as std; use std::str;",
    ] {
        let s = format!("{prefix} #[no_mangle] fn f(x:u32)->u32 {{ x ^ \"a\".len() as u32 ^ 1 }}");
        assert_eq!(check(&s), Status::Proved);
    }
    for prefix in [
        "use other::str;",
        "use core::str; mod core { pub mod str {} }",
        "use std::str; use other as std;",
        "extern crate custom as std; use std::str;",
        "use core::str as u32;",
    ] {
        let src = format!("{prefix} #[no_mangle] fn f(x:&str)->usize {{x.len()}}");
        assert!(cverif::rust::parse_text("names.rs", &src).is_err(), "{prefix}");
    }
}

#[test]
fn block_imports_resolve_at_definition_and_do_not_leak() {
    let source = r#"
        mod math {
            pub const MASK: u32 = 7;
            pub fn transform(x:u32)->u32 { x ^ MASK }
            pub fn other(x:u32)->u32 { x ^ 3 }
        }
        fn transform(x:u32)->u32 { x ^ 5 }
        #[no_mangle] pub fn f(x:u32)->u32 {
            const KEY:u32 = OFFSET;
            let from_outer = || transform(x);
            use crate::math::{transform, MASK as OFFSET};
            let n = {
                use crate::math::other as transform;
                from_outer() ^ transform(x)
            };
            n ^ transform(x) ^ self::transform(x) ^ crate::transform(x) ^ 3 ^ KEY ^ 7
        }
    "#;
    let check = |src: &str| {
        let p = cverif::rust::parse_text("app.rs", src).unwrap();
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(check(source), Status::Proved);
    // A block import can shadow a module import. Both qualified
    // references still have to follow the module alias.
    let alias = source.replace(
        "fn transform(x:u32)->u32 { x ^ 5 }",
        "fn outer(x:u32)->u32 { x ^ 5 } use self::outer as transform;",
    );
    for qualified in ["self::transform(x)", "crate::transform(x)"] {
        assert_eq!(check(&alias.replace(qualified, "outer(x)")), Status::Proved);
    }
    for (a, b) in [
        ("other as transform", "transform"),
        ("|| transform(x)", "|| self::transform(x)"),
        ("n ^ transform(x)", "n ^ crate::transform(x)"),
        ("^ self::transform(x)", "^ transform(x)"),
        ("^ crate::transform(x)", "^ transform(x)"),
        ("MASK: u32 = 7", "MASK: u32 = 9"),
    ] {
        let status = check(&source.replace(a, b));
        assert!(matches!(status, Status::Mismatch(_)), "{a} {status:?}");
    }
}

#[test]
fn block_imports_do_not_guess_at_unknown_or_ambiguous_bindings() {
    for item in [
        "use other::task::ready;",
        "use crate::missing;",
        "use core::mem::*;",
        "use core::cmp::min as x;",
        "use core::cmp::{min as test, max as test};",
        "use core::cmp as core;",
        "use core::ptr::Pointee;",
        "use core::cmp::min as _;",
    ] {
        let src = format!("#[no_mangle] pub fn f(x:u32)->u32 {{ {item} x }}");
        let p = cverif::rust::parse_text("app.rs", &src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{item}");
    }
}

#[test]
fn rustc_block_aliases_follow_the_defining_scope() {
    rust_source::check_fixture_with("rust_block_aliases", 14, |image| {
        let source = include_str!("corpus/rust_block_aliases.rs");
        let changed = source
            .replace("type Byte = u8;", "type Byte = u16;")
            .replace("type Word = u8;", "type Word = u16;")
            .replace("type Temp = u8;", "type Temp = u16;")
            .replace("View::default().n", "<View as Default>::default().n")
            .replace("type Other = u32;", "type Other = u16;")
            .replace("type W = u16;", "type W = u8;")
            .replace("type Ty = u16;", "type Ty = u8;")
            .replace("const N: usize = 2;", "const N: usize = 3;")
            .replace("type Item = u32;", "type Item = u16;");
        let p = cverif::rust::parse_text("rust_block_aliases.rs", &changed).unwrap();
        let reports = verify(&p, image, &Default::default()).funcs;
        for name in [
            "forward",
            "nested",
            "blocks",
            "defaults",
            "local",
            "dependencies",
            "import",
            "primitive",
            "associated",
            "via_nested_const",
        ] {
            let status = &reports.iter().find(|f| f.name == name).unwrap().status;
            assert!(matches!(status, Status::Mismatch(_)), "{name} {status:?}");
        }
    });
}

#[test]
fn block_aliases_do_not_fall_back_to_outer_declarations() {
    for body in [
        "type Word = Word; 0",
        "type Word = Other; type Other = Word; 0",
        "type Word = [u8;N]; const N:usize = core::mem::size_of::<Word>(); 0",
        "type Word = Missing; 0",
        "type Word = u8; type Word = u8; 0",
        "type Word = u8; struct Word(u32); 0",
        "use core::mem::size_of as Word; type Word = u32; 0",
        "type Word<T: Copy=u8> = T; 0",
        "type Word = u8 extra; 0",
        "type u8 = u16; 0",
        "#[cfg(maybe)] type Word = u8; 0",
        "#[derive(Default)] type Word = u8; 0",
        "type Alias = Tuple; Alias(0).0",
        "let n={ type Byte=u8; 0u32 }; let x:Byte=0; n",
        "type Word = Missing; let x:Word = Default::default(); x",
    ] {
        let src = format!("type Word=u32; const N:usize=1; struct Tuple(u32); #[no_mangle] fn f()->u32 {{ {body} }}");
        let p = cverif::rust::parse_text("aliases.rs", &src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{body}");
    }
}

#[test]
fn local_aliases_shadow_imports_and_preserve_qualified_paths() {
    let source = r#"
        mod widths { pub type Item = u32; }
        use crate::widths::Item;
        use core::mem::size_of;
        #[no_mangle] fn f()->usize {
            type Item = u16;
            let read = || size_of::<Item>();
            let n = { type Item=u8; read() + size_of::<Item>() };
            n + size_of::<Item>() + size_of::<self::Item>()
        }
    "#;
    let p = cverif::rust::parse_text("aliases.rs", source).unwrap();
    let run = |n| {
        let img = Image::from_raw(&[n, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &img, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(run(9), Status::Proved);
    assert!(matches!(run(8), Status::Mismatch(_)));
}

#[test]
fn rustc_module_and_block_generic_alias_instantiations() {
    rust_source::check_fixture_with("rust_generic_aliases", 25, |image| {
        let source = include_str!("corpus/rust_generic_aliases.rs");
        let compact = source.replace("Tmp<u16> = Default", "Tmp<u16>=Default");
        let p = cverif::rust::parse_text("rust_generic_aliases.rs", &compact).unwrap();
        let reports = verify(&p, image, &Default::default()).funcs;
        assert_eq!(
            reports.iter().find(|f| f.name == "local_record").unwrap().status,
            Status::Proved
        );
        let changed = source
            .replace("Fixed<u16, N>", "Fixed<u32, N>")
            .replace("Pair<B, A>", "Pair<A, B>")
            .replace("const N: usize = 3;", "const N: usize = 4;")
            .replace("type Width = u16;", "type Width = u32;")
            .replace("Again::<usize>", "Again::<u32>")
            .replace("Plain(13)", "Plain(17)")
            .replace("Self { x: 11 }", "Self { x: 12 }")
            .replace("Self { x: 7 }", "Self { x: 9 }")
            .replace("<Wrapped<u32> as Default>::default()", "Wrapped::<u32>::default()")
            .replace("Id<u8>", "Id<u16>")
            .replace("x as u8;", "x as u16;")
            .replace("a[1]", "a[2]");
        let p = cverif::rust::parse_text("rust_generic_aliases.rs", &changed).unwrap();
        let reports = verify(&p, image, &Default::default()).funcs;
        for name in [
            "words",
            "flipped",
            "lexical",
            "qualified",
            "nominal",
            "identity_owner",
            "nested_owner",
            "blank",
            "by_owner",
            "by_trait",
            "simple",
            "nested",
            "read",
        ] {
            let status = &reports.iter().find(|f| f.name == name).unwrap().status;
            assert!(matches!(status, Status::Mismatch(_)), "{name} {status:?}");
        }
    });
}

#[test]
fn generic_aliases_reject_cycles_unsupported_targets_and_wrong_arguments() {
    for body in [
        "type Id<T>=Id<T>; let x:Id<u32>=0; x",
        "type A<T>=B<T>; type B<U>=A<U>; let x:A<u32>=0; x",
        "type A<T>=A<Id<T>>; let x:A<u32>=0; x",
        "type Id<T>=Unknown<T>; let x:Id<u32>=0; x",
        "type Id<T,T>=T; 0",
        "type Id<u32>=u32; 0",
        "type Id<T>=u32; 0",
        "type Id<T>=T; type Id= u8; 0",
        "let x:Id<>=0; x",
        "let x:Id<3>=0; x",
        "let x:Id<u32,u32>=0; x",
        "let x:Id<Missing>=0; x",
        "let x:Id<u32>=0u8; x",
        "type Buf<const N:usize>=[u8;N]; let x:Buf<u32>=Default::default(); x[0] as u32",
        "type Buf<const N:usize>=[u8;N]; let x:Buf<3u8>=Default::default(); x[0] as u32",
        "type Bad<T>=Tuple<T>; Bad::<u32>(0).0",
    ] {
        let src = format!("type Id<T>=T; #[repr(C)] struct Tuple<T>(T); #[no_mangle] fn f()->u32 {{ {body} }}");
        let p = cverif::rust::parse_text("generic_aliases.rs", &src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{body}");
    }
    for src in [
        "type A<T>=B<T>; type B<U>=A<U>; #[no_mangle] fn f(x:A<u32>)->u32{x}",
        "type A<T>=(T,T); #[no_mangle] extern \"C\" fn f(x:A<u32>)->u32{x.0}",
        "type A<T>=Option<T>; #[no_mangle] extern \"C\" fn f(x:A<u32>)->u32{0}",
    ] {
        let p = cverif::rust::parse_text("generic_aliases.rs", src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{src}");
    }
}

#[test]
fn unreadable_inherent_alias_impl_cannot_select_a_derived_method() {
    let source = r#"
        #[repr(C)] #[derive(Default)] struct Wrap<T> { value: T }
        type Alias<T> = Wrap<T>;
        type Id<T> = T;
        impl Alias<Id<u32>> { fn default() -> Self { Self { value: 7 } } }
        #[no_mangle] fn f() -> u32 { Wrap::<u32>::default().value }
        #[no_mangle] fn g() -> u32 { <Wrap<u32> as Default>::default().value }
    "#;
    let p = cverif::rust::parse_text("generic_aliases.rs", source).unwrap();
    let report = |name| {
        let img = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, &format!("00001000 T {name}\n")).unwrap();
        verify(&p, &img, &Default::default()).funcs.remove(0).status
    };
    assert!(matches!(report("f"), Status::Unsupported(_)));
    assert_eq!(report("g"), Status::Proved);
}

#[test]
fn rustc_defaults_bind_earlier_parameters_and_keep_the_alias_scope() {
    rust_source::check_fixture_with("rust_alias_defaults", 17, |image| {
        let source = include_str!("corpus/rust_alias_defaults.rs");
        let compact = source
            .replace("Word<T>> = (T, U)", "Word<T>>=(T, U)")
            .replace("Pair<u8> =", "Pair<u8,> =")
            .replace("y: Word =", "y: Word<> =");
        let p = cverif::rust::parse_text("defaults.rs", &compact).unwrap();
        for f in verify(&p, image, &Default::default()).funcs {
            assert_eq!(f.status, Status::Proved, "{}", f.name);
        }

        let changed = source
            .replace("Word<T = u16>", "Word<T = u8>")
            .replace("U = T>", "U = u32>")
            .replace("M: usize = N", "M: usize = 2")
            .replace("U = Word<T>>", "U = u32>")
            .replace("x[1]", "x[0]")
            .replace("COUNT: usize = 5", "COUNT: usize = 3")
            .replace("LENGTH: usize = 4", "LENGTH: usize = 2")
            .replace("x: 17", "x: 19")
            .replace("type Element = u16;", "type Element = u8;")
            .replace("B = A>", "B = u32>");
        let p = cverif::rust::parse_text("defaults.rs", &changed).unwrap();
        let reports = verify(&p, image, &Default::default()).funcs;
        let status = |name| &reports.iter().find(|f| f.name == name).unwrap().status;
        for name in [
            "default_word",
            "default_pair",
            "earlier_type",
            "bare_size",
            "earlier_const",
            "nested",
            "nested_argument",
            "read",
            "defining_module",
            "defining_block",
            "overridden",
            "default_record",
            "partial_record",
            "scoped_trait",
        ] {
            assert!(matches!(status(name), Status::Mismatch(_)), "{name} {:?}", status(name));
        }
        for name in ["explicit", "fallible", "direct_trait"] {
            assert_eq!(*status(name), Status::Proved, "{name}");
        }
    });
}

#[test]
fn unsupported_generic_alias_defaults_never_use_outer_bindings() {
    for body in [
        "type A<T=u8, U> = (T,U); 0",
        "type A<T=,> = T; 0",
        "type A<T=T> = T; 0",
        "type A<T=U,U=u8> = (T,U); 0",
        "type A<const N:usize=M,const M:usize=2>=[u8;N]; 0",
        "type A<T=A> = T; let y:A = 0; y",
        "type A<T=B> = T; type B<U=A> = U; let y:A = 0; y",
        "type A<T=Missing> = T; let y:A = 0; y",
        "type A<T=3> = T; let y:A = 0; y",
        "type A<const N:usize=3u8> = [u8; N]; size_of::<A>() as u32",
        "type A<const N:usize=3+1> = [u8; N]; size_of::<A>() as u32",
        "type A<const N:usize=u32> = [u8; N]; size_of::<A>() as u32",
        "type A<T,U=T> = (T,U); let y:A = Default::default(); y.0",
        "type A<T=u8> = T; let y:A<u8,u32> = 0; y",
        "type A<T=u8> = T; A::<>::default()",
    ] {
        let src = format!(
            "use core::mem::size_of; type T=u32; type U=u32; const M:usize=3; #[no_mangle] fn f()->u32 {{ {body} }}"
        );
        let p = cverif::rust::parse_text("defaults.rs", &src).unwrap();
        assert!(p.funcs[0].unsupported.is_some(), "{body}");
    }
}

#[test]
fn defaulted_alias_impl_with_unknown_owner_blocks_inherent_fallback() {
    let source = r#"
        #[repr(C)] #[derive(Default)] struct Wrap<T> { value: T }
        type Id<T> = T;
        type Alias<T = Id<u32>> = Wrap<T>;
        impl Alias { fn default() -> Self { Self { value: 7 } } }
        #[no_mangle] fn f() -> u32 { Wrap::<u32>::default().value }
    "#;
    let p = cverif::rust::parse_text("defaults.rs", source).unwrap();
    let img = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    assert!(matches!(
        verify(&p, &img, &Default::default()).funcs[0].status,
        Status::Unsupported(_)
    ));
}

#[test]
fn shared_module_names_keep_their_value_and_type_namespaces() {
    let src = r#"
        mod api {
            pub mod cast {
                pub fn cast(x:u32)->u32 { x.wrapping_add(1) }
                pub fn other(x:u32)->u32 { x.wrapping_add(2) }
            }
            pub use self::cast::cast;
        }
        use crate::api::*;
        use crate::api::cast as both;
        use crate::api::cast::{self as path};
        use crate::api::cast::other;
        #[no_mangle] pub extern "C" fn f(x:u32)->u32 {
            cast(both(path::other(both::other(cast::other(other(x))))))
        }
    "#;
    let image = Image::from_raw(&[10, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |source: &str| {
        let p = cverif::rust::parse_text("app.rs", source).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(check(src), Status::Proved);
    assert!(matches!(
        check(&src.replace("both::other", "both::cast")),
        Status::Mismatch(_)
    ));
    // A grouped self import gives the module only.
    assert!(matches!(
        check(&src.replace("cast(both(", "path(both(")),
        Status::Unsupported(_)
    ));
    for target in ["pub type cast = u32;", "pub struct cast(u32);", "pub mod cast {}", ""] {
        for order in ["use crate::api::cast; mod cast {}", "mod cast {} use crate::api::cast;"] {
            let source = format!("mod api {{ {target} }} {order}");
            assert!(cverif::rust::parse_text("app.rs", &source).is_err(), "{source}");
        }
    }
}
