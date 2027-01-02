//! Explicit function selections must all match, even on a cache hit or
//! when another selector covers every byte in the image (#202).
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const COUNTER: &str = "unsigned next_count(unsigned x) { return x + 1u; }";
const ADD: [u8; 4] = [1, 0x30, 0x70, 0x47];

fn fixture(name: &str, code: &[u8], symbols: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("only-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("image.bin"), code).unwrap();
    fs::write(dir.join("symbols"), symbols).unwrap();
    dir
}

fn run(dir: &Path, args: &[&str], names: &[&str], status: i32, missing: &str) -> (String, String) {
    let path = dir.join("report.json");
    let _ = fs::remove_file(&path);
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .current_dir(dir)
        .env_remove("CVERIF_CERTIFY")
        .args([
            "--base",
            "1000",
            "--symbols",
            "symbols",
            "--json",
            "report.json",
            "image.bin",
        ])
        .args(args)
        .args(names.iter().flat_map(|&name| ["--only", name]))
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        out.status.code(),
        Some(status),
        "{args:?}: {stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json = fs::read_to_string(path).unwrap();
    assert!(json.contains(&format!(r#""unmatched_only": [{missing}]"#)), "{json}");
    if status == 2 {
        assert!(
            stdout.contains("INCOMPLETE") && !stdout.contains("no difference found"),
            "{stdout}"
        );
    }
    (stdout, json)
}

#[test]
fn empty_partial_and_cached_selections() {
    let dir = fixture("partial", &ADD, "1000 4 T next_count\n");
    fs::write(dir.join("count.c"), COUNTER).unwrap();
    let check = |names: &[&str], status, missing| run(&dir, &["count.c", "--cache", "cache"], names, status, missing);
    for names in [&[][..], &["next_count", "next_count"]] {
        let (out, json) = check(names, 0, "");
        assert!(out.contains("PROVED") && out.contains("no difference found"), "{out}");
        assert!(json.contains(r#""score": 100.0"#), "{json}");
    }
    let (out, json) = check(&["next_cout"], 2, r#""next_cout""#);
    assert!(out.contains("unmatched --only \"next_cout\""), "{out}");
    assert!(json.contains(r#""verdict": "incomplete selection""#), "{json}");
    let (out, json) = check(
        &["next_cout", "next_count", "next_cout", "a\"b"],
        2,
        r#""next_cout", "a\"b""#,
    );
    assert!(out.contains("PROVED") && out.contains("(cached)"), "{out}");
    assert_eq!(out.matches("unmatched --only").count(), 2, "{out}");
    assert!(
        json.contains(r#""score": 0.0"#) && json.contains(r#""name":"next_count""#),
        "{json}"
    );
    // A diagnostic must not hide a genuine difference.
    fs::write(dir.join("count.c"), COUNTER.replace("1u", "2u")).unwrap();
    let (out, json) = check(&["next_count", "missing"], 1, r#""missing""#);
    assert!(out.contains("MISMATCH") && out.contains("unmatched --only"), "{out}");
    assert!(json.contains(r#""verdict": "mismatch""#), "{json}");
}

/// #315: GCC's Cortex-M3 code for increment and outer, with two
/// unrelated copies of decrement. No cross compiler needed.
#[test]
fn closed_direct_calls_skip_unrelated_symbol_trials() {
    let code = [
        0x3001u16, 0x4770, // adds r0,#1; bx lr
        0xb508, 0xf7ff, 0xfffb, 0x3007, 0xbd08, // push; bl increment; adds r0,#7; pop
        0x3801, 0x4770, 0x3801, 0x4770, // subs r0,#1; bx lr (twice)
    ];
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    let dir = fixture(
        "closed",
        &bytes,
        "1000 4 T increment\n1004 a T outer\n100e 4 T decrement\n1012 4 T decrement\n",
    );
    fs::write(
        dir.join("demo.c"),
        "unsigned increment(unsigned x) {return x+1;}\nunsigned outer(unsigned x) {return increment(x)+7;}\n",
    )
    .unwrap();
    fs::write(dir.join("extra.c"), "unsigned decrement(unsigned x) {return x-1;}\n").unwrap();
    let pair = ["outer", "increment"];
    let (_, clean) = run(&dir, &["demo.c"], &pair, 0, "");
    let coverage = |json: &str| {
        json.split_once(r#""binary_coverage": {"#)
            .unwrap()
            .1
            .split_once("\n  }")
            .unwrap()
            .0
            .to_owned()
    };
    for (log, selection, trials) in [
        ("pair", &pair[..], 0),
        ("leaf", &pair[1..], 0),
        ("caller", &pair[..1], 2),
    ] {
        let (_, json) = run(&dir, &["demo.c", "extra.c", "--progress", log], selection, 0, "");
        let progress = fs::read_to_string(dir.join(log)).unwrap();
        let resolved = progress.lines().filter(|l| l.contains(r#""phase":"resolve""#)).count();
        assert_eq!(resolved, 2 * trials, "{progress}");
        if selection == pair {
            assert_eq!(json.matches(r#""unconditional":true"#).count(), 2, "{json}");
            assert!(json.contains(r#""source_no_code": []"#), "{json}");
            assert_eq!(coverage(&json), coverage(&clean));
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The compiler dropped helper's first argument, so its proof has to
/// cover each caller. One caller has two undecidable candidate addresses.
#[test]
fn private_leaf_keeps_ambiguous_callers() {
    let code = [
        0x3001u16, 0x4770, // adds r0,#1; bx lr
        0xb508, 0xf7ff, 0xfffb, 0xbd08, // push; bl helper; pop
        0xffff, 0xffff, 0xffff, 0xffff, // two unsupported instructions
    ];
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    let dir = fixture(
        "private-leaf",
        &bytes,
        "1000 4 t helper\n1004 8 T caller\n100c 4 T extra\n1010 4 T extra\n",
    );
    let source = |other: &str| {
        fs::write(
            dir.join("app.c"),
            format!(
                "static unsigned helper(unsigned ignore, unsigned x) {{(void)ignore; return x+1;}}
                 unsigned caller(unsigned x) {{return helper(7,x);}}
                 unsigned extra(unsigned x) {{return {other};}}"
            ),
        )
        .unwrap();
    };
    source("helper(8,x)");
    let pair = ["helper", "caller"];
    for selection in [&pair[..1], &pair[..], &[]] {
        let (_, json) = run(&dir, &["app.c"], selection, 0, "");
        let helper = json.lines().find(|l| l.contains(r#""name":"helper""#)).unwrap();
        assert!(helper.contains(r#""status":"inconclusive""#), "{json}");
        assert!(helper.contains("caller, extra"), "{json}");
    }
    // Without the outside call the pair is closed. The helper now
    // proves through caller alone and extra needs no trials.
    source("x");
    let (_, json) = run(&dir, &["app.c", "--progress", "closed.log"], &pair, 0, "");
    assert_eq!(json.matches(r#""unconditional":true"#).count(), 2, "{json}");
    let log = fs::read_to_string(dir.join("closed.log")).unwrap();
    assert!(log.contains(r#""phase":"caller""#), "{log}");
    assert!(!log.contains(r#""phase":"resolve""#), "{log}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn full_coverage_can_leave_a_library_call_unproved() {
    // Both callers branch to strlen, which returns zero.
    let code = [0, 0xe0, 0xff, 0xe7, 0, 0x20, 0x70, 0x47];
    let dir = fixture("contract", &code, "1000 2 T chars\n1002 2 T size\n1004 4 T strlen\n");
    let src = "unsigned strlen(const char *p) {return 0;}
               unsigned chars(const char *p) {return __builtin_strlen(p);}
               unsigned size(const char *p) {return __builtin_strlen(p);}";
    let args = &["contract.c", "-ffreestanding"];
    fs::write(dir.join("contract.c"), src).unwrap();
    let (out, json) = run(&dir, args, &[], 0, "");
    assert!(
        out.contains("INCONCLUSIVE chars") && out.contains("score:           100.0 / 100"),
        "{out}"
    );
    assert!(
        out.contains("verdict:         no difference found (2 functions unproved)"),
        "{out}"
    );
    assert!(
        json.contains(r#""score": 100.0"#) && json.contains(r#""verdict": "no difference found""#),
        "{json}"
    );
    assert!(json.contains(r#""status":"inconclusive""#), "{json}");
    let (out, _) = run(&dir, args, &["chars"], 0, "");
    assert!(
        out.contains("verdict:         no difference found (1 function unproved)"),
        "{out}"
    );
    run(&dir, args, &["chars", "missing"], 2, r#""missing""#);

    // A freestanding call to the program's own function needs no library contract.
    fs::write(dir.join("contract.c"), src.replace("__builtin_strlen", "strlen")).unwrap();
    let (out, _) = run(&dir, args, &[], 0, "");
    assert!(
        out.lines().any(|l| l == "verdict:         no difference found"),
        "{out}"
    );

    // A difference in the definition itself still takes precedence.
    fs::write(dir.join("contract.c"), src.replace("return 0", "return 1")).unwrap();
    let (out, _) = run(&dir, args, &[], 1, "");
    assert!(
        out.contains("verdict:         MISMATCH") && !out.contains("no difference found"),
        "{out}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn named_definitions_and_aliases_must_have_code() {
    let dir = fixture(
        "names",
        &ADD,
        "1000 4 T next_count\n1000 4 T alias\n1000 4 T binary_only\n",
    );
    fs::write(
        dir.join("count.c"),
        format!("{COUNTER}\nextern unsigned alias(unsigned);\nunsigned absent(void) {{return 0;}}"),
    )
    .unwrap();
    let (out, _) = run(
        &dir,
        &["count.c"],
        &["alias", "absent", "binary_only"],
        2,
        r#""absent", "binary_only""#,
    );
    assert!(out.contains("PROVED") && out.contains("next_count"), "{out}");
    run(&dir, &["count.c", "--dump", "unknown"], &["next_count"], 0, "");
    run(
        &dir,
        &["count.c", "--dump", "next_count"],
        &["unknown"],
        2,
        r#""unknown""#,
    );
}

#[test]
fn rust_selects_the_source_path_or_exported_name() {
    let dir = fixture(
        "rust",
        &ADD.repeat(2),
        "1000 4 T _RNvC6widget4plus\n1004 4 T next_count\n",
    );
    fs::write(
        dir.join("widget.rs"),
        r#"
        pub fn plus(x:u32) -> u32 { x.wrapping_add(1) }
        #[unsafe(export_name="next_count")] pub fn exported(x:u32) -> u32 { x.wrapping_add(1) }
    "#,
    )
    .unwrap();
    let (out, _) = run(
        &dir,
        &["widget.rs"],
        &["widget::plus", "next_count", "exported"],
        2,
        r#""exported""#,
    );
    assert_eq!(
        out.lines().filter(|line| line.starts_with("PROVED")).count(),
        2,
        "{out}"
    );
}

#[test]
fn assembly_selects_the_entry_including_its_aliases_and_copies() {
    let dir = fixture(
        "asm",
        &ADD.repeat(2),
        "1000 4 T first\n1000 4 T alias\n1004 4 T first\n1004 4 T alias\n1000 4 T binary_only\n",
    );
    fs::write(
        dir.join("count.s"),
        ".syntax unified\n.thumb\nfirst:\nalias:\n adds r0, #1\n bx lr\n",
    )
    .unwrap();
    let (out, _) = run(&dir, &["count.s"], &["alias"], 0, "");
    assert_eq!(
        out.lines().filter(|line| line.starts_with("PROVED")).count(),
        2,
        "{out}"
    );
    assert!(out.contains("first @ 0x1004"), "{out}");
    run(
        &dir,
        &["count.s"],
        &["alias", "first", "first @ 0x1004", "binary_only"],
        2,
        r#""first @ 0x1004", "binary_only""#,
    );
}

#[test]
fn requested_library_routines_count_in_both_queues() {
    // asrs r1,r0,#31; eors r0,r1; subs r0,r0,r1; bx lr
    let code = [0xc1, 0x17, 0x48, 0x40, 0x40, 0x1a, 0x70, 0x47];
    let dir = fixture("library", &code, "1000 8 T abs\n");
    fs::write(dir.join("library.c"), "extern int abs(int);").unwrap();
    for args in [&["library.c"][..], &["library.c", "--timeout", "10"]] {
        let (out, _) = run(&dir, args, &["abs", "missing"], 2, r#""missing""#);
        assert!(out.contains("PROVED") && out.contains("library: abs"), "{out}");
    }
}

#[test]
fn compare_checks_every_requested_name() {
    let dir = fixture("compare", &ADD.repeat(2), "1000 4 T next_count\n");
    let args = ["--compare", "image.bin"];
    let (out, _) = run(&dir, &args, &["next_count", "missing"], 2, r#""missing""#);
    assert!(out.contains("IDENTICAL") && out.contains("unmatched --only"), "{out}");
    run(&dir, &args, &["next_count"], 0, "");
    fs::write(dir.join("old.nm"), "1004 4 T old_count\n").unwrap();
    fs::write(dir.join("new.nm"), "1004 4 T new_count\n").unwrap();
    let args = [
        "--compare",
        "image.bin",
        "--old-symbols",
        "old.nm",
        "--new-symbols",
        "new.nm",
    ];
    let (out, _) = run(&dir, &args, &["old_count", "new_count", "missing"], 2, r#""missing""#);
    assert!(out.contains("REMOVED") && out.contains("ADDED"), "{out}");
}

#[test]
fn source_free_inspection_does_not_ignore_only() {
    for mode in [&["--discover"][..], &["--dump-binary", "entry"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .args(mode)
            .args(["--only", "missing", "image.bin"])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{err}");
        assert!(
            err.contains("--only requires source files") && err.contains("missing"),
            "{err}"
        );
    }
}
