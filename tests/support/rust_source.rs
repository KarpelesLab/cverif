use cverif::image::Image;
use cverif::verify::{Status, verify};
use std::{path::Path, process::Command};

#[allow(dead_code, reason = "some suites always use the variant with extra checks")]
pub fn check_fixture(fixture: &str, expected: usize) {
    check_fixture_with(fixture, expected, |_| {});
}

pub fn check_fixture_with(fixture: &str, expected: usize, extra: impl Fn(&Image)) {
    check_fixture_configured(fixture, expected, &Default::default(), extra);
}

pub fn check_fixture_configured(fixture: &str, expected: usize, options: &cverif::c::Options, extra: impl Fn(&Image)) {
    check_fixture_with_flags(fixture, expected, options, &[], extra);
}

pub fn check_fixture_with_flags(
    fixture: &str,
    expected: usize,
    options: &cverif::c::Options,
    flags: &[&str],
    extra: impl Fn(&Image),
) {
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        return;
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/corpus/{fixture}.rs"));
    // Concurrent invocations of this suite can share CARGO_TARGET_TMPDIR.
    // rustc also writes intermediate object files beside its output.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{fixture}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!("{fixture}.o"));
    let p = cverif::c::parse_files(std::slice::from_ref(&src), options).unwrap();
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
            .args(flags)
            .arg(&src)
            .arg("-o")
            .arg(&obj)
            .output()
            .unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
        let i = Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap();
        let r = verify(&p, &i, &Default::default());
        assert_eq!(r.funcs.len(), expected, "{:?}", r.absent);
        let bad: Vec<_> = r
            .funcs
            .iter()
            .filter(|f| f.status != Status::Proved)
            .map(|f| (&f.name, &f.status))
            .collect();
        assert!(bad.is_empty(), "{level}: {bad:?}");
        extra(&i);
    }
    std::fs::remove_file(obj).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
