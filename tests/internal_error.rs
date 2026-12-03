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
