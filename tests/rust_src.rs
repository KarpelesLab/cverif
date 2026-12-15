//! Verify a standard-library default only against its matching source.
use cverif::c::{Options, parse_text};
use cverif::image::Image;
use cverif::verify::{Status, verify};
use std::{fs, path::PathBuf, process::Command};

const GUARD: &str = r#"
    #[repr(C)]
    struct Guard { word: u32 }
    impl Drop for Guard { fn drop(&mut self) { self.word = 7; } }
"#;
const DEFINITION: &str = r#"
    use crate::pin::Pin;
    #[lang = "drop"]
    pub const trait Drop {
        fn drop(&mut self) { unsafe { Drop::pin_drop(Pin::new_unchecked(self)) } }
        #[unstable(feature = "pin_ergonomics", issue = "130494")]
        fn pin_drop(self: Pin<&mut Self>) {}
    }
"#;
const NAME: &str = "_RNvYNtC3app5GuardNtNtNtC4core3ops4drop4Drop8pin_dropB4_";
const RETURN: &[u8] = &[0x80, 0xb5, 0x6f, 0x46, 0x80, 0xbd];

fn library(tag: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("rust-src-{tag}"));
    let root = dir.join("core/src");
    fs::create_dir_all(root.join("ops")).unwrap();
    fs::write(root.join("lib.rs"), "pub mod ops; pub mod pin;").unwrap();
    fs::write(root.join("ops/mod.rs"), "mod drop; pub use self::drop::Drop;").unwrap();
    fs::write(root.join("ops/drop.rs"), DEFINITION).unwrap();
    dir
}

fn image(bytes: &[u8], name: &str) -> Image {
    Image::from_raw(bytes, 0x1000, &format!("00001000 T {name}\n")).unwrap()
}

#[test]
fn default_requires_matching_core_source_and_verified_machine_code() {
    let mut opts = Options::default();
    let check = |src: &str, opts: &Options, code: &[u8], name: &str| {
        let p = parse_text("app.rs", src, opts).unwrap();
        verify(&p, &image(code, name), &Default::default()).funcs
    };
    assert!(check(GUARD, &opts, RETURN, NAME).is_empty());
    let dir = library("valid");
    opts.rust.set_rust_src(&dir).unwrap();
    assert!(opts.rust.set_rust_src(&dir).is_err());
    let checked = check(GUARD, &opts, RETURN, NAME);
    assert_eq!(checked.len(), 1);
    let f = &checked[0];
    assert_eq!(f.name, "app::<Guard as core::ops::drop::Drop>::pin_drop");
    assert_eq!(f.status, Status::Proved, "{f:?}");
    assert!(f.assumes.iter().any(|s| s.contains("Pin<&mut Self>")));
    // str r1,[r0] ; bx lr
    let changed = check(GUARD, &opts, &[1, 0x60, 0x70, 0x47], NAME);
    assert!(matches!(changed[0].status, Status::Mismatch(_)), "{changed:?}");
    let alias = format!("extern crate core as std; {GUARD}");
    let renamed = check(&alias, &opts, RETURN, NAME);
    assert_eq!(renamed[0].status, Status::Proved);
    let no_layout = check(&GUARD.replace("#[repr(C)]", ""), &opts, RETURN, NAME);
    assert!(matches!(no_layout[0].status, Status::Unsupported(_)));
    assert!(check("#[repr(C)] struct Guard {word:u32}", &opts, RETURN, NAME).is_empty());
    for name in [
        NAME.replace("NvYNtC3app", "NvXC3appNtB2_").replace("B4_", "B2_"),
        NAME.replace("4core", "4user"),
        NAME.replace("3ops", "3bad"),
        NAME.replace("5Guard", "5Other"),
        NAME.replace("4Drop", "4Else"),
        NAME.replace("8pin_drop", "4drop"),
        NAME.replace("B4_", "C4user"),
        format!("{NAME}x"),
    ] {
        assert!(check(GUARD, &opts, RETURN, &name).is_empty(), "{name}");
    }
    let override_src = GUARD.replace(
        "self.word = 7; }",
        "self.word = 7; } fn pin_drop(self:Pin<&mut Self>) {}",
    );
    assert!(parse_text("app.rs", &override_src, &opts).is_err());
}

#[test]
fn reject_missing_conditional_or_changed_definitions() {
    let dir = library("changed");
    let root = dir.join("core/src");
    let read = || Options::default().rust.set_rust_src(&dir);
    for changed in [
        DEFINITION.replace(">) {}", ">) { panic!() }"),
        DEFINITION.replace(">) {}", ">);"),
        DEFINITION.replace("fn pin_drop", "#[cfg(feature=\"fast\")] fn pin_drop"),
        DEFINITION.replace("Pin<&mut Self>", "&mut Self"),
        DEFINITION.replace("pin::Pin", "fake::Pin"),
        DEFINITION.replace("trait Drop", "trait Fake"),
        DEFINITION.replace("lang = \"drop\"", "lang = \"fake\""),
        DEFINITION.replace("fn pin_drop", "fn other"),
        format!("{DEFINITION}{DEFINITION}"),
    ] {
        fs::write(root.join("ops/drop.rs"), &changed).unwrap();
        assert!(read().is_err(), "{changed}");
    }
    fs::write(root.join("ops/drop.rs"), DEFINITION).unwrap();
    for changed in [
        "#[path=\"other.rs\"] mod drop;",
        "mod drop; mod drop;",
        "mod drop {}",
        "mod unrelated { mod drop; }",
        "macro_rules! m {() => {mod drop;}}",
    ] {
        fs::write(root.join("ops/mod.rs"), changed).unwrap();
        assert!(read().is_err(), "{changed}");
    }
    fs::write(root.join("ops/mod.rs"), "mod drop;").unwrap();
    fs::write(root.join("lib.rs"), "#[cfg(unix)] pub mod ops;").unwrap();
    assert!(read().is_err());
}

#[test]
fn cli_uses_the_supplied_core_tree() {
    let dir = library("cli");
    let bin = dir.join("probe.bin");
    let sym = dir.join("probe.sym");
    let src = dir.join("app.rs");
    fs::write(&bin, RETURN).unwrap();
    fs::write(&sym, format!("00001000 T {NAME}\n")).unwrap();
    fs::write(&src, GUARD).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&bin)
        .args(["--base", "1000", "--symbols"])
        .arg(&sym)
        .arg(&src)
        .arg("--rust-src")
        .arg(&dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("PROVED") && text.contains("::pin_drop"), "{text}");
}

#[test]
fn cargo_keeps_local_defaults_separate_from_core() {
    let dir = library("cargo");
    let src = dir.join("app.rs");
    let text = format!(
        r#"{GUARD}
        pub mod ops {{
            pub mod drop {{
                pub trait Read {{
                    fn pin_drop(&self) -> u32 {{ 42 }}
                }}
            }}
        }}
        impl ops::drop::Read for Guard {{}}
    "#
    );
    fs::write(&src, text).unwrap();
    // The local trait's module path has the same depth, but its root
    // refers back to the application rather than naming a second crate.
    let local = "_RNvYNtC3app5GuardNtNtNtB4_3ops4drop4Read8pin_dropB4_";
    let sym = format!("00001000 T {local}\n00001004 T {NAME}\n");
    let image = Image::from_raw(&[42, 0x20, 0x70, 0x47, 0x70, 0x47], 0x1000, &sym).unwrap();
    let path = src.display().to_string().replace('\\', "\\\\");
    let messages = format!(
        r#"{{"reason":"compiler-artifact","package_id":"app","target":{{"kind":["lib"],"name":"app","src_path":"{path}"}},"features":[],"profile":{{"debug_assertions":false,"overflow_checks":false,"test":false}}}}
{{"reason":"build-finished","success":true}}"#
    );
    for late in [false, true] {
        let mut opts = Options::default();
        if !late {
            opts.rust.set_rust_src(&dir).unwrap();
        }
        opts.rust_targets = cverif::rust::project::parse(&messages, &opts.rust, None).unwrap();
        if late {
            opts.rust.set_rust_src(&dir).unwrap();
        }
        let prog = cverif::c::parse_files(std::slice::from_ref(&src), &opts).unwrap();
        let r = verify(&prog, &image, &Default::default());
        assert_eq!(r.funcs.len(), 2, "{r:?}");
        for f in r.funcs {
            assert_eq!(f.status, Status::Proved, "{f:?}");
            assert_eq!(
                f.assumes.iter().any(|s| s.contains("Pin<&mut Self>")),
                f.name.contains(" as core::")
            );
        }
    }
}
