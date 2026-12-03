//! A defect of the verifier (a panic while working on one function) is reported for that
//! function and does not stop the run or pass for a result.

use std::path::Path;
use std::process::Command;

#[test]
fn panic_in_one_function_is_an_inconclusive_result() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/arith.c");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("internal_error");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!("arith-{}.o", std::process::id()));
    let built = Command::new("arm-none-eabi-gcc")
        .args(["-mcpu=cortex-m0plus", "-mthumb", "-Os", "-ffreestanding", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .output()
        .is_ok_and(|o| o.status.success());
    if !built {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    }
    let run = |victim: Option<&str>| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cverif"));
        c.arg(&obj).arg(&src).args(["--work-limit", "30000", "-j", "2"]);
        c.env_remove("CVERIF_DEBUG");
        match victim {
            Some(v) => c.env("CVERIF_TEST_PANIC", v),
            None => c.env_remove("CVERIF_TEST_PANIC"),
        };
        let o = c.output().expect("run cverif");
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    let (_, clean, _) = run(None);
    let proved = |out: &str| out.lines().filter(|l| l.starts_with("PROVED")).count();
    let victim = clean
        .lines()
        .find(|l| l.starts_with("PROVED"))
        .and_then(|l| l.split_whitespace().nth(1))
        .expect("a proved function")
        .to_string();
    let (code, out, err) = run(Some(&victim));
    assert!(code.is_some(), "cverif was killed: {err}");
    let line = out
        .lines()
        .find(|l| l.split_whitespace().nth(1) == Some(victim.as_str()))
        .unwrap_or_else(|| panic!("{victim} missing from the report:\n{out}"));
    assert!(line.starts_with("INCONCLUSIVE"), "{line}");
    assert!(
        line.contains("internal error") && line.contains("CVERIF_TEST_PANIC"),
        "{line}"
    );
    assert!(line.contains("src/verify.rs:"), "where it happened: {line}");
    assert_eq!(
        proved(&out),
        proved(&clean) - 1,
        "the other functions are verified as usual"
    );
    assert!(!err.contains("panicked at"), "no raw panic report: {err}");
    assert!(
        !out.contains("verdict:         MATCH"),
        "an internal error is not a match:\n{out}"
    );
}

/// Run by `other_panics_are_reported_as_usual` in a process of its own: verifies something
/// (which installs the verifier's panic hook) and then fails an assertion.
#[test]
#[ignore]
fn helper_verify_then_fail() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/arith.c");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("internal_error");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!("arith-hook-{}.o", std::process::id()));
    let built = Command::new("arm-none-eabi-gcc")
        .args(["-mcpu=cortex-m0plus", "-mthumb", "-Os", "-ffreestanding", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .output()
        .is_ok_and(|o| o.status.success());
    if built {
        let image = cverif::inputs::load(&std::fs::read(&obj).unwrap(), 0, &[], &[], None).unwrap();
        let prog = cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)).unwrap();
        let opts = cverif::verify::Options {
            jobs: 1,
            work_limit: 2_000,
            ..Default::default()
        };
        let r = cverif::verify::verify(&prog, &image, &opts);
        assert!(!r.funcs.is_empty());
    }
    panic!("MARKER a message of the test's own (verified: {built})");
}

/// Verifying something must not change how the panics of the program that uses the library
/// are reported: a failing assertion in a test still prints its message.
#[test]
fn other_panics_are_reported_as_usual() {
    let o = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "helper_verify_then_fail", "--test-threads=1"])
        .env_remove("CVERIF_DEBUG")
        .output()
        .expect("run the helper test");
    let out = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(!o.status.success(), "the helper fails on purpose:\n{out}");
    assert!(
        out.contains("MARKER a message of the test's own"),
        "the message was swallowed:\n{out}"
    );
    if out.contains("verified: false") {
        eprintln!("skipping: no arm-none-eabi-gcc (the hook was not installed)");
    }
}
