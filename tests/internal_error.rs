//! A defect of the verifier (a panic while working on one function) is reported for that
//! function and does not stop the run or pass for a result.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::path::Path;
use std::process::Command;

#[test]
fn panic_in_one_function_is_an_inconclusive_result() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/arith.c");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("internal_error");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!("arith-{}.o", std::process::id()));
    let built = toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m0plus", "-mthumb", "-Os", "-ffreestanding", "-c"])
            .arg(&src)
            .arg("-o")
            .arg(&obj),
        "arm-none-eabi-gcc",
    )
    .is_some();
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

/// The same when two binaries are compared with each other: the one pair of functions is
/// undecided, the others are compared, and there is no raw panic report.
#[test]
fn panic_in_one_comparison_is_an_inconclusive_result() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/arith.c");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("internal_error");
    std::fs::create_dir_all(&dir).unwrap();
    let mut objs = Vec::new();
    for (cpu, level) in [("cortex-m0plus", "-Os"), ("cortex-m3", "-O1")] {
        let obj = dir.join(format!("arith-cmp-{}{level}.o", std::process::id()));
        let built = toolchain::run_or_skip(
            Command::new("arm-none-eabi-gcc")
                .args([&format!("-mcpu={cpu}"), "-mthumb", level, "-ffreestanding", "-c"])
                .arg(&src)
                .arg("-o")
                .arg(&obj),
            "arm-none-eabi-gcc",
        )
        .is_some();
        if !built {
            eprintln!("skipping: no arm-none-eabi-gcc");
            return;
        }
        objs.push(obj);
    }
    let run = |victim: Option<&str>| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_cverif"));
        c.arg("--compare")
            .args(&objs)
            .args(["--work-limit", "30000", "-j", "2"]);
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
    let equivalent = |out: &str| out.lines().filter(|l| l.starts_with("EQUIVALENT")).count();
    let victim = clean
        .lines()
        .find(|l| l.starts_with("EQUIVALENT"))
        .and_then(|l| l.split_whitespace().nth(1))
        .expect("a pair proved equivalent")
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
    assert_eq!(
        equivalent(&out),
        equivalent(&clean) - 1,
        "the other pairs are compared as usual"
    );
    assert!(!err.contains("panicked at"), "no raw panic report: {err}");
    assert!(
        !out.contains("verdict:         EQUIVALENT"),
        "an internal error is not a result:\n{out}"
    );
    for o in objs {
        let _ = std::fs::remove_file(o);
    }
}

/// Two functions as bytes, with their symbols and their source: `movs r0, #7; bx lr` and
/// `adds r0, #3; bx lr`.  (Written here, not compiled: the tests that use them run where
/// there is no ARM compiler too.)
const TWO: [u8; 8] = [0x07, 0x20, 0x70, 0x47, 0x03, 0x30, 0x70, 0x47];
const TWO_SYMBOLS: &str = "00001000 00000004 T seven\n00001004 00000004 T add3\n";
const TWO_SOURCE: &str = "unsigned seven(void) { return 7; }\nunsigned add3(unsigned x) { return x + 3; }\n";

/// Run the executable on the raw image `code` at 0x1000 with `symbols` and `source`, in a
/// directory of its own, with `env` set; its text report and its JSON report, the latter
/// without white space.
fn run_raw(tag: &str, code: &[u8], symbols: &str, source: &str, env: &[(&str, &str)]) -> (String, String) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("internal_error")
        .join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("image.bin"), code).unwrap();
    std::fs::write(dir.join("image.nm"), symbols).unwrap();
    std::fs::write(dir.join("source.c"), source).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_cverif"));
    c.current_dir(&dir)
        .args(["--base", "1000", "--cpu", "cortex-m3", "--symbols", "image.nm"])
        .args(["-j", "1", "--json", "report.json", "image.bin", "source.c"]);
    for name in ["CVERIF_DEBUG", "CVERIF_TEST_PANIC", "CVERIF_TEST_GIVE_UP"] {
        c.env_remove(name);
    }
    c.envs(env.iter().copied());
    let o = c.output().expect("run cverif");
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.code().is_some(), "cverif was killed: {err}");
    assert!(!err.contains("panicked at"), "no raw panic report: {err}");
    let json = std::fs::read_to_string(dir.join("report.json"))
        .unwrap_or_else(|e| panic!("no JSON report ({e}):\n{out}\n{err}"));
    let _ = std::fs::remove_dir_all(&dir);
    (out, json.split_whitespace().collect())
}

/// The lines of the text report that give a function's result: (status, name, bytes, paths).
/// (By their words, not their columns: the numbers are right-aligned.)
fn listed(out: &str) -> Vec<(String, String, u32, u32)> {
    out.lines()
        .filter_map(|l| {
            let (head, rest) = l.split_once(" bytes ")?;
            let mut head: Vec<&str> = head.split_whitespace().collect();
            let size = head.pop()?.parse().ok()?;
            let mut rest = rest.split_whitespace();
            let paths = rest.next()?.parse().ok()?;
            (rest.next() == Some("paths") && head.len() >= 2)
                .then(|| (head[0].to_string(), head[1..].join(" "), size, paths))
        })
        .collect()
}

/// A function whose verification ends in an internal error is still the function it is, in
/// both reports: its address and the size its symbol has, so that the bytes nothing was
/// established about can be told (issue #254: the JSON gave the address and size 0, and
/// the text report `0 bytes`).  It claims nothing: it is INCONCLUSIVE with no path, its
/// bytes are counted and not proved, and the verdict of the run is no match.  The same of
/// a function the image has twice, each copy under its own name and address.
#[test]
fn an_internal_error_keeps_the_extent_of_the_function() {
    // Nothing goes wrong: both functions are proved, every byte of them.
    let (out, json) = run_raw("clean", &TWO, TWO_SYMBOLS, TWO_SOURCE, &[]);
    assert_eq!(
        listed(&out),
        [("PROVED", "seven", 4, 1), ("PROVED", "add3", 4, 1)].map(|(s, n, b, p)| (s.to_string(), n.to_string(), b, p)),
        "{out}"
    );
    assert!(out.contains("(8 of 8 code bytes proved)"), "{out}");
    assert!(json.contains(r#""binary_coverage":{"proved":8,"total":8,"#), "{json}");

    // The verification of `add3` fails on a defect of the verifier.
    let (out, json) = run_raw("panic", &TWO, TWO_SYMBOLS, TWO_SOURCE, &[("CVERIF_TEST_PANIC", "add3")]);
    let lines = listed(&out);
    assert_eq!(lines.len(), 2, "{out}");
    assert_eq!(lines[0], ("PROVED".to_string(), "seven".to_string(), 4, 1), "{out}");
    assert_eq!(
        lines[1],
        ("INCONCLUSIVE".to_string(), "add3".to_string(), 4, 0),
        "the size of the symbol, and no path: {out}"
    );
    assert!(
        out.contains("internal error") && out.contains("CVERIF_TEST_PANIC"),
        "{out}"
    );
    assert!(
        json.contains(r#"{"name":"add3","address":4100,"size":4,"status":"inconclusive","#),
        "{json}"
    );
    assert!(json.contains(r#""paths":0,"undefined_paths":0,"#), "{json}");
    // Its four bytes are counted, and not proved: by the totals and by the ranges.
    assert!(out.contains("(4 of 8 code bytes proved)"), "{out}");
    assert!(json.contains(r#""binary_coverage":{"proved":4,"total":8,"#), "{json}");
    assert!(
        json.contains(r#"{"start":4096,"end":4100,"size":4,"state":"proved""#),
        "{json}"
    );
    assert!(
        json.contains(r#"{"start":4100,"end":4104,"size":4,"state":"unproved""#),
        "{json}"
    );
    // (It has a result: it is not also listed as a function nothing reached.)
    assert!(json.contains(r#""unreached_binary_functions":[]"#), "{json}");
    assert!(!out.contains("verdict:         MATCH"), "not a match:\n{out}");

    // A function the image has twice, with another function between the copies (adds r0,
    // #1; bx lr / movs r1, #3; muls r0, r1; adds r0, #7; bx lr / adds r0, #1; bx lr): the
    // result of the copy is the copy's, by its name, its address and its size.
    let copies = [
        1, 0x30, 0x70, 0x47, 3, 0x21, 0x48, 0x43, 7, 0x30, 0x70, 0x47, 1, 0x30, 0x70, 0x47,
    ];
    let symbols = "00001000 00000004 t step\n00001004 00000008 t other\n0000100c 00000004 t step\n";
    let source = "__attribute__((used)) static unsigned step(unsigned x) { return x + 1; }\n";
    let (out, json) = run_raw("clean-copies", &copies, symbols, source, &[]);
    assert!(out.contains("(8 of 16 code bytes proved)"), "{out}");
    assert!(
        json.contains(r#"{"name":"step@0x100c","address":4108,"size":4,"status":"proved","#),
        "{json}"
    );
    let (out, json) = run_raw(
        "panic-copies",
        &copies,
        symbols,
        source,
        &[("CVERIF_TEST_PANIC", "step")],
    );
    let lines = listed(&out);
    assert_eq!(
        lines,
        [("INCONCLUSIVE", "step", 4, 0), ("INCONCLUSIVE", "step @ 0x100c", 4, 0)].map(|(s, n, b, p)| (
            s.to_string(),
            n.to_string(),
            b,
            p
        )),
        "{out}"
    );
    for entry in [
        r#"{"name":"step","address":4096,"size":4,"status":"inconclusive","#,
        r#"{"name":"step@0x100c","address":4108,"size":4,"status":"inconclusive","#,
    ] {
        assert!(json.contains(entry), "{entry}: {json}");
    }
    assert!(out.contains("(0 of 16 code bytes proved)"), "{out}");
    assert!(json.contains(r#""binary_coverage":{"proved":0,"total":16,"#), "{json}");
    assert!(
        json.contains(r#""unreached_binary_functions":[{"name":"other","size":8}]"#),
        "{json}"
    );
}

/// The same of a function whose verification is given up because the process has no more
/// memory (`BOUNDED`, `out of memory`): the result is built where the internal error's is.
#[test]
fn a_function_given_up_for_memory_keeps_its_extent() {
    // (The function that builds the first term of the run is given up there, once.)
    let (out, json) = run_raw(
        "give-up",
        &TWO,
        TWO_SYMBOLS,
        TWO_SOURCE,
        &[("CVERIF_TEST_GIVE_UP", "1")],
    );
    let lines = listed(&out);
    assert_eq!(lines.len(), 2, "{out}");
    let given_up: Vec<_> = lines.iter().filter(|l| l.0 == "BOUNDED").collect();
    assert_eq!(given_up.len(), 1, "one function is given up: {out}");
    let (_, name, size, paths) = given_up[0];
    assert!(out.contains("out of memory"), "{out}");
    assert_eq!((*size, *paths), (4, 0), "the size of the symbol, and no path: {out}");
    let address = if name == "seven" { 4096 } else { 4100 };
    assert!(
        json.contains(&format!(
            r#"{{"name":"{name}","address":{address},"size":4,"status":"bounded","#
        )),
        "{json}"
    );
    // The other one is proved, and the bytes of the one given up are not.
    assert!(lines.iter().any(|l| l.0 == "PROVED" && l.2 == 4), "{out}");
    assert!(out.contains("(4 of 8 code bytes proved)"), "{out}");
    assert!(json.contains(r#""binary_coverage":{"proved":4,"total":8,"#), "{json}");
    assert!(
        json.contains(&format!(
            r#"{{"start":{address},"end":{},"size":4,"state":"unproved""#,
            address + 4
        )),
        "{json}"
    );
}

/// And of a function whose terms reach their cap (`BOUNDED`, `memory limit`).
#[test]
fn a_function_past_the_cap_on_terms_keeps_its_extent() {
    let image = cverif::image::Image::from_raw(&TWO, 0x1000, TWO_SYMBOLS).unwrap();
    let prog = cverif::c::parse_text("source.c", TWO_SOURCE, &cverif::c::Options::for_image(&image)).unwrap();
    let verify = |max_terms: usize| {
        let opts = {
            let mut built = cverif::verify::Options::default();
            built.jobs = 1;
            built.max_terms = max_terms;
            built
        };
        cverif::verify::verify(&prog, &image, &opts)
    };
    let free = verify(20_000_000);
    assert!(
        free.funcs.iter().all(|f| f.status == cverif::verify::Status::Proved),
        "{:?}",
        free.funcs
    );
    assert_eq!(free.bin, (8, 8));
    // A cap that no function stays under.
    let r = verify(1);
    assert_eq!(r.funcs.len(), 2);
    for f in &r.funcs {
        assert!(
            matches!(&f.status, cverif::verify::Status::Bounded(why) if why.starts_with("memory limit")),
            "{}: {:?}",
            f.name,
            f.status
        );
        let address = if f.name == "seven" { 0x1000 } else { 0x1004 };
        assert_eq!((f.addr, f.size, f.paths), (address, 4, 0), "{}", f.name);
    }
    assert_eq!(r.bin, (0, 8), "the bytes are counted, and none is proved");
    assert!(r.unmatched.is_empty(), "{:?}", r.unmatched);
    let json: String = cverif::report::json(&r, &image, "image.bin")
        .split_whitespace()
        .collect();
    for entry in [
        r#"{"name":"seven","address":4096,"size":4,"status":"bounded","#,
        r#"{"name":"add3","address":4100,"size":4,"status":"bounded","#,
        r#"{"start":4096,"end":4104,"size":8,"state":"unproved""#,
    ] {
        assert!(json.contains(entry), "{entry}: {json}");
    }
}

/// An ill-formed term (operands of different widths) is refused where it is built, in every
/// build, with a message that names the operation: it would otherwise only fail far from its
/// cause, in the bit-level encoding ("range end index 32 out of range for slice of length 8").
#[test]
fn ill_formed_terms_are_refused_where_they_are_built() {
    let mut tm = cverif::term::Terms::new();
    let (a, b) = (tm.sym("a", 32), tm.sym("b", 8));
    for (name, build) in [
        (
            "and",
            (|tm: &mut cverif::term::Terms, a, b| tm.and(a, b)) as fn(&mut cverif::term::Terms, u32, u32) -> u32,
        ),
        ("add", |tm, a, b| tm.add(a, b)),
        ("xor", |tm, a, b| tm.xor(a, b)),
        ("eq", |tm, a, b| tm.eq(a, b)),
        ("ult", |tm, a, b| tm.ult(a, b)),
        ("udiv", |tm, a, b| tm.udiv(a, b)),
    ] {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(&mut tm, a, b)));
        let msg = r.expect_err(name);
        let msg = msg.downcast_ref::<String>().cloned().unwrap_or_default();
        assert!(
            msg.contains("ill-formed term") && msg.contains("32-bit") && msg.contains("8-bit"),
            "{name}: {msg}"
        );
    }
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tm.extract(b, 0, 32)));
    assert!(r.is_err(), "32 bits of an 8-bit value");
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
    let built = toolchain::run_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m0plus", "-mthumb", "-Os", "-ffreestanding", "-c"])
            .arg(&src)
            .arg("-o")
            .arg(&obj),
        "arm-none-eabi-gcc",
    )
    .is_some();
    if built {
        let image = cverif::inputs::load(&minilib::read(&obj), 0, &[], &[], None).unwrap();
        let prog = cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)).unwrap();
        let opts = {
            let mut built = cverif::verify::Options::default();
            built.jobs = 1;
            built.work_limit = 2_000;
            built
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
