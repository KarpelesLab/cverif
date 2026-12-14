use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_guard_drop_order() {
    rust_source::check_fixture("rust_drops", 9);
}

fn status(body: &str) -> Status {
    let src = format!(
        "#[repr(C)] struct Guard {{p:*mut u32,value:u32}}
        impl Drop for Guard {{fn drop(&mut self) {{unsafe {{ *self.p = self.value; }} }} }}
        #[no_mangle] pub fn f(x:&mut u32){{let p=x as *mut u32; {body}}}"
    );
    let p = cverif::rust::parse_text("guard.rs", &src).unwrap();
    // movs r1,#7 ; str r1,[r0] ; bx lr
    let i = Image::from_raw(&[7, 0x21, 1, 0x60, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn construction_order_controls_last_store() {
    let pair = "let a=Guard{p,value:7}; let b=Guard{p,value:8};";
    assert_eq!(status(pair), Status::Proved);
    assert!(matches!(
        status(&pair.replace("value:7", "value:9")),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        status("let b=Guard{p,value:8}; let a=Guard{p,value:7};"),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        status("let a=Guard{p,value:7}; let b=a;"),
        Status::Unsupported(_)
    ));
    assert!(matches!(
        status("let mut a=Guard{p,value:7}; a=Guard{p,value:8};"),
        Status::Unsupported(_)
    ));
}

#[test]
fn generic_destructors_are_never_lost() {
    let src = r#"
        struct Unused<'a, T>(&'a mut T);
        impl<T> Drop for Unused<'_, T> { fn drop(&mut self) {} }
        #[repr(C)] struct Guard<T:Copy> { p:*mut T, value:T }
        impl<T:Copy> Drop for Guard<T> { fn drop(&mut self) { unsafe { *self.p = self.value; } } }
        #[no_mangle] pub fn f(p:*mut u32) { let _g:Guard<u32> = Guard {p,value:7}; }
    "#;
    let check = |src: &str, code: &[u8]| {
        let p = cverif::rust::parse_text("generic.rs", src).unwrap();
        let i = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &i, &Default::default()).funcs.remove(0).status
    };
    let code = &[7, 0x21, 1, 0x60, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    assert!(matches!(check(src, &[0x70, 0x47]), Status::Mismatch(_)));
    assert!(matches!(
        check(&src.replace("value:7", "value:8"), code),
        Status::Mismatch(_)
    ));
    let alias = src.replace(
        "impl<T:Copy> Drop for Guard<T>",
        "type Alias<T> = Guard<T>; impl<T:Copy> Drop for Alias<T>",
    );
    assert!(cverif::rust::parse_text("alias.rs", &alias).is_err());
}

#[test]
fn rustc_out_of_line_drop_symbols_and_calls() {
    use std::{path::Path, process::Command};
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        return;
    }
    let src = r#"#![no_std]
        #[repr(C)]
        pub struct Added { p: *mut u32, count: u32 }
        impl Drop for Added {
            #[inline(never)]
            fn drop(&mut self) { unsafe { *self.p = self.count ^ 9; } }
        }
        #[unsafe(no_mangle)]
        pub fn dropper(x:&mut u32, count:u32) { let _g = Added { p:x as *mut u32, count }; }

        #[repr(C)]
        pub struct Guard<T: Copy> { p:*mut T, value:T }
        impl<T: Copy> Drop for Guard<T> {
            #[inline(never)]
            fn drop(&mut self) { unsafe { *self.p = self.value; } }
        }
        #[unsafe(no_mangle)]
        pub fn store(p:&mut u32, value:u32) { let _g = Guard::<u32> { p:p as *mut u32, value }; }
    "#;
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("out_of_line.rs");
    let obj = path.with_extension("o");
    std::fs::write(&path, src).unwrap();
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
                "-C",
                "symbol-mangling-version=v0",
            ])
            .arg(&path)
            .arg("-o")
            .arg(&obj)
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let image = Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap();
        let check = |s: &str| {
            let prog = cverif::rust::parse_text("out_of_line.rs", s).unwrap();
            verify(&prog, &image, &Default::default())
        };
        let r = check(src);
        assert_eq!(r.funcs.len(), 4, "{:?}", r.absent);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{level} {f:?}");
            if f.name.ends_with("::drop") {
                assert!(f.assumes.iter().any(|a| a.contains("Rust core paths")), "{f:?}");
            }
        }
        let changed = check(&src.replace("count ^ 9", "count ^ 8"));
        let drop = changed
            .funcs
            .iter()
            .find(|f| f.name == "out_of_line::<Added as core::ops::drop::Drop>::drop")
            .unwrap();
        assert!(matches!(drop.status, Status::Mismatch(_)), "{drop:?}");
    }
}

#[test]
fn drop_symbols_require_the_complete_external_core_trait_path() {
    let src = "#[repr(C)] struct Guard(u32); impl Drop for Guard { fn drop(&mut self){} }";
    let prog = cverif::rust::parse_text("app.rs", src).unwrap();
    let check = |name: &str| {
        let symbols = format!("00001000 T {name}\n");
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, &symbols).unwrap();
        verify(&prog, &image, &Default::default()).funcs
    };
    let name = "_RNvXC3appNtB2_5GuardNtNtNtC4core3ops4drop4Drop4dropB2_";
    let found = check(name);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].status, Status::Proved);
    for wrong in [
        name.replace("C4core", "C4user"),
        name.replace("C4core", "NtB2_4core"),
        name.replace("3ops", "3bad"),
        name.replace("4Drop", "4Read"),
        name.replace("4dropB2_", "4readB2_"),
        name.replace("4dropB2_", "4dropC4user"),
        format!("{name}x"),
    ] {
        assert!(check(&wrong).is_empty(), "{wrong}");
    }
}
