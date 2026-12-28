//! Constructs that used to stop the reading of a whole crate (issue #264).
//! Each is read with the meaning rustc gives it: a function of the crate is
//! proved against the compiled object, and a source that says something else
//! in the same shape is a mismatch or stays refused.

use cverif::image::Image;
use cverif::verify::{Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET: &str = "thumbv7em-none-eabi";

/// The tests that compile need the cross target, as the neighbouring Rust
/// suites do. They skip themselves where it is not installed.
fn target_ready() -> bool {
    Command::new("rustc")
        .args(["--target", TARGET, "--print", "target-libdir"])
        .output()
        .is_ok_and(|out| Path::new(String::from_utf8_lossy(&out.stdout).trim()).is_dir())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/rust_skipped")
        .join(name)
}

/// A directory of this test alone. Concurrent runs of the suite can share
/// CARGO_TARGET_TMPDIR, and rustc writes intermediate files beside its output.
fn scratch(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rust_skipped-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn compile(src: &Path, dir: &Path, level: &str, flags: &[&str]) -> Image {
    let obj = dir.join("crate.o");
    let result = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            TARGET,
            "-C",
        ])
        .arg(format!("opt-level={level}"))
        .args(flags)
        .arg(src)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap()
}

fn status<'a>(report: &'a Report, name: &str) -> &'a Status {
    let found: Vec<_> = report.funcs.iter().filter(|f| f.name == name).collect();
    assert_eq!(found.len(), 1, "{name}: {:?} {:?}", report.absent, report.unmatched);
    &found[0].status
}

/// Verify the object of a corpus crate against the crate, then against the
/// text with `old` replaced by `new`: the same crate saying something else.
fn proved_and_changed(test: &str, file: &str, function: &str, old: &str, new: &str) {
    if !target_ready() {
        return;
    }
    let src = corpus(file);
    let dir = scratch(test);
    let text = std::fs::read_to_string(&src).unwrap();
    assert_eq!(text.matches(old).count(), 1, "{old}");
    let changed = cverif::rust::parse_text(file, &text.replace(old, new)).unwrap();
    let program = cverif::c::parse_files(std::slice::from_ref(&src), &Default::default()).unwrap();
    for level in ["2", "s"] {
        let image = compile(&src, &dir, level, &[]);
        let report = verify(&program, &image, &Default::default());
        assert_eq!(status(&report, function), &Status::Proved, "opt-level={level}");
        let report = verify(&changed, &image, &Default::default());
        assert!(
            matches!(status(&report, function), Status::Mismatch(_)),
            "opt-level={level}: {:?}",
            status(&report, function)
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn global_allocator_registers_a_static_and_the_crate_is_read() {
    proved_and_changed("ga", "ga.rs", "checksum", "rotate_left(5)", "rotate_left(6)");
    let text = std::fs::read_to_string(corpus("ga.rs")).unwrap();
    assert!(cverif::rust::parse_text("ga.rs", &text).is_ok());
    // Only a static can be the allocator. On another item the attribute is
    // not the standard one, and neither is it under an import of that name.
    for (old, new) in [
        ("static GLOBAL: Bump = Bump;", "fn global() {}"),
        ("static GLOBAL: Bump = Bump;", "const GLOBAL: Bump = Bump;"),
        ("#[global_allocator]", "#[global_allocator] #[global_allocator]"),
        ("#[global_allocator]", "#[global_allocator(Bump)]"),
        ("#[global_allocator]", "#[global_allocator = \"Bump\"]"),
        ("struct Bump;", "struct Bump; use attrs::global_allocator;"),
        ("struct Bump;", "struct Bump; use attrs::register as global_allocator;"),
        (
            "struct Bump;",
            "struct Bump; mod inner { use attrs::{other, global_allocator}; }",
        ),
    ] {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        let changed = text.replace(old, new);
        assert!(cverif::rust::parse_text("ga.rs", &changed).is_err(), "{new}");
    }
}
