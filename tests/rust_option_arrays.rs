use cverif::c::Options;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

const WIDE: &str = "Option<[u8;64]> size=65 align=1 tag@0 some@1";
const SHORT: &str = "Option<[u8;3]> size=4 align=1 tag@0 some@1";
const SOURCE: &str = include_str!("corpus/rust_option_arrays.rs");

#[test]
fn rustc_optional_arrays() {
    let mut opts = Options::default();
    opts.rust.add_layout(WIDE).unwrap();
    opts.rust.add_layout(SHORT).unwrap();
    rust_source::check_fixture_configured("rust_option_arrays", 7, &opts, |image| {
        // Every changed function must fail, including the last byte of the
        // native return buffer and a copy taken before the input is changed.
        let changed = SOURCE
            .replace("6, 13,", "6, 14,")
            .replace("x.copied()\n}", "None\n}")
            .replace("report[63]", "report[62]")
            .replace("report[5]", "x[5]")
            .replace("return 6", "return 5")
            .replace("2, 3, 4])", "2, 0, 4])");
        let check = |src: &str, opts: &Options| {
            let p = cverif::c::parse_text("rust_option_arrays.rs", src, opts).unwrap();
            let r = verify(&p, image, &Default::default());
            assert_eq!(r.funcs.len(), 7);
            r.funcs
        };
        for f in check(&changed, &opts) {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
            let spec = match f.name.as_str() {
                "literal" | "short_copy" => SHORT,
                "explicit" | "wide_get" | "wide_read" => WIDE,
                _ => continue,
            };
            assert!(f.assumes.contains(&format!("Rust layout {spec}")), "{f:?}");
            assert!(
                !f.assumes.iter().any(|s| s.contains("smallest non-unit payload")),
                "{f:?}"
            );
        }
        for f in check(&SOURCE.replace("if flag", "if !flag"), &opts) {
            if f.name == "explicit" {
                assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
            } else {
                assert_eq!(f.status, Status::Proved, "{f:?}");
            }
        }
        for f in check(SOURCE, &Default::default()) {
            match f.name.as_str() {
                "local" | "snapshot" => assert_eq!(f.status, Status::Proved, "{f:?}"),
                _ => assert!(
                    matches!(f.status, Status::Unsupported(ref why) if why.contains("--rust-layout")),
                    "{f:?}"
                ),
            }
        }
    });
}

#[test]
fn byte_array_layout_requires_an_exact_native_signature() {
    let mut opts = Options::default();
    for invalid in [
        "Option<[u8;64]> size=64 align=1 tag@0 some@1",
        "Option<[u8;64]> size=65 align=4 tag@0 some@1",
        "Option<[u8;64]> size=65 align=1 tag@64 some@0",
        "Option<[u8;64]> size=65 align=1 tag@0 some@1 extra",
        "Option<[u8;0]> size=1 align=1 tag@0 some@1",
        "Option<[u8;999999]> size=1000000 align=1 tag@0 some@1",
        "Option<[i8;64]> size=65 align=1 tag@0 some@1",
    ] {
        assert!(opts.rust.add_layout(invalid).is_err(), "{invalid}");
    }
    opts.rust.add_layout(WIDE).unwrap();
    assert!(opts.rust.add_layout(WIDE).is_err());
    for source in [
        "fn f() -> Option<[u8;63]> {None}",
        "fn f() -> Option<[u16;64]> {None}",
        "fn f(x:Option<&[u8;64]>) -> bool {x.copied().is_some()}",
        "extern \"C\" fn f() -> Option<[u8;64]> {None}",
    ] {
        assert!(cverif::c::parse_text("app.rs", source, &opts).is_err(), "{source}");
    }
}

#[test]
fn byte_array_layout_with_a_skipped_cargo_crate() {
    use std::{fs, path::Path};
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("array-layout-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let app = dir.join("app.rs");
    let extra = dir.join("extra.rs");
    fs::write(
        &app,
        "const N:usize=64; #[no_mangle] fn f(x:Option<&[u8;N]>)->Option<[u8;N]>{x.copied()}",
    )
    .unwrap();
    fs::write(&extra, "unknown!();").unwrap();
    let mut messages = String::new();
    for (name, src) in [("app", &app), ("extra", &extra)] {
        let path = src.display().to_string().replace('\\', "\\\\");
        messages.push_str(&format!(r#"{{"reason":"compiler-artifact","package_id":"{name}","target":{{"kind":["lib"],"name":"{name}","src_path":"{path}"}},"features":[],"profile":{{"test":false,"debug_assertions":false,"overflow_checks":false}}}}
"#));
    }
    let mut opts = Options::default();
    opts.rust.add_layout(WIDE).unwrap();
    let paths = [extra.clone(), app];
    for late in [true, false] {
        let base = if late { Default::default() } else { opts.rust.clone() };
        opts.rust_targets = cverif::rust::project::parse(&messages, &base, None).unwrap();
        let (p, skipped) = cverif::c::parse_files_lenient(&paths, &opts).unwrap();
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].0, extra);
        assert!(p.funcs[0].unsupported.is_none());
    }
    fs::remove_dir_all(dir).unwrap();
}
