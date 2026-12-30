//! `--explain` shows the difference a result reports, whichever run of the function found
//! it (issue #278).
//!
//! A MISMATCH was explained as `(nothing was compared: the function was not verified)`:
//! the function had been compared, twice, and the difference reported was the one its
//! second reading found (a call of `memcpy` given the meaning the C library promises of it,
//! in a freestanding program), whose status was taken and whose explanation was left
//! behind.  The same line was printed of every CT-VIOLATION, of a library routine that
//! differs from the text of its name, and of a result that is INCONCLUSIVE because one
//! reading of two differs.
//!
//! Each test is one way a difference reaches the report.  What it asks: the block names
//! what was compared, the path, and an input of it (the counterexample); for a violation
//! of constant time the instruction and the two runs; and where there is no path to show
//! (a routine compared with its assembly text), a line that says why.  Never that the
//! function was not verified.
//!
//! The first tests keep their images as bytes and run without a compiler; the others build
//! `tests/corpus/explain_mismatch/` with the compiler installed, each function with
//! `-DBINARY`, which changes it in one place, and verify it against the text read without
//! it: the differences are the corpus's own, whatever code the compiler makes of them.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const GCC: &str = "arm-none-eabi-gcc";

/// What no block may say of a function that has a result.
const NOT_VERIFIED: [&str; 2] = ["was not verified", "nothing was compared"];

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/explain_mismatch")
        .join(name)
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("explain_mismatch-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// The report of `cverif args`, run in `dir`.
fn cverif(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .current_dir(dir)
        .env_remove("CVERIF_CERTIFY")
        .args(["-j", "2"])
        .args(args)
        .output()
        .expect("run cverif");
    let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert!(
        out.status.code().is_some_and(|c| c <= 2),
        "{args:?}: {text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for said in NOT_VERIFIED {
        assert!(
            !text.contains(said),
            "{args:?}: a result is said to be of nothing:\n{text}"
        );
    }
    text
}

/// The verdict line of `name`: its status and the rest of the line.
fn verdict<'a>(report: &'a str, name: &str) -> (&'a str, &'a str) {
    report
        .lines()
        .filter(|l| !l.starts_with("=="))
        .find_map(|l| {
            let mut words = l.split_whitespace();
            let status = words.next()?;
            (words.next() == Some(name) && status.chars().all(|c| c.is_ascii_uppercase() || c == '-'))
                .then_some((status, l))
        })
        .unwrap_or_else(|| panic!("no verdict of {name}:\n{report}"))
}

/// The block `--explain` prints of `name`: its heading and the lines up to the next blank one.
fn block<'a>(report: &'a str, name: &str) -> Vec<&'a str> {
    let mut lines = report
        .lines()
        .skip_while(|l| !(l.starts_with("== ") && l.split_whitespace().nth(2) == Some(&format!("{name}:"))));
    let head = lines.next().unwrap_or_else(|| panic!("no block of {name}:\n{report}"));
    std::iter::once(head)
        .chain(lines.take_while(|l| !l.is_empty() && !l.starts_with("== ")))
        .collect()
}

/// The block of `name` shows a difference: what was compared, the path that leads to it
/// and an input that takes the path.
fn shows_difference(report: &str, name: &str) {
    let b = block(report, name);
    let has = |label: &str| b.iter().any(|l| l.starts_with(label));
    assert!(has("  compared:"), "{name}: nothing compared:\n{}", b.join("\n"));
    assert!(has("  at:"), "{name}: no place:\n{}", b.join("\n"));
    assert!(has("  path:"), "{name}: no path:\n{}", b.join("\n"));
    let at = b.iter().position(|l| l.starts_with("  counterexample:"));
    let at = at.unwrap_or_else(|| panic!("{name}: no counterexample:\n{}", b.join("\n")));
    assert!(
        b.get(at + 1).is_some_and(|l| l.starts_with("    ") && l.contains('=')),
        "{name}: a counterexample without an input:\n{}",
        b.join("\n")
    );
}

/// `x + 3` where the source has `x + 1`: `adds r0, #3; bx lr`.
const ADD3: [u8; 4] = [0x03, 0x30, 0x70, 0x47];

/// A raw image at 0x1000 with `symbols`, and the source `text` under `file`; the report of
/// `--explain` with `more`.
fn raw(name: &str, code: &[u8], symbols: &str, file: &str, text: &str, more: &[&str]) -> String {
    let dir = scratch(name);
    fs::write(dir.join("image.bin"), code).unwrap();
    fs::write(dir.join("symbols"), symbols).unwrap();
    fs::write(dir.join(file), text).unwrap();
    let mut args = vec!["--base", "1000", "--symbols", "symbols", "--explain", "image.bin", file];
    args.extend(more);
    cverif(&dir, &args)
}

#[test]
fn a_difference_on_every_input_has_a_counterexample() {
    let r = raw(
        "plain",
        &ADD3,
        "1000 4 T next_count\n",
        "count.c",
        "unsigned next_count(unsigned x) { return x + 1u; }\n",
        &[],
    );
    assert_eq!(verdict(&r, "next_count").0, "MISMATCH", "{r}");
    shows_difference(&r, "next_count");
    let b = block(&r, "next_count").join("\n");
    assert!(
        b.contains("every input") && b.contains("x + 1") && b.contains("x + 3"),
        "{b}"
    );
}

/// A routine compared with its assembly text has no path: the block says so, and does not
/// say that the routine was not verified.  The same for a naked function, whose body is
/// assembly text.
#[test]
fn a_routine_compared_with_its_text_says_why_it_has_no_path() {
    let sources = [
        (
            "count.s",
            ".syntax unified\n.thumb\nnext_count:\n adds r0, #1\n bx lr\n",
        ),
        (
            "count.c",
            "__attribute__((naked)) unsigned next_count(unsigned x) { __asm__(\"adds r0, #1\\n bx lr\"); }\n",
        ),
    ];
    for (file, text) in sources {
        let r = raw(
            &format!("text-{}", &file[6..]),
            &ADD3,
            "1000 4 T next_count\n",
            file,
            text,
            &[],
        );
        let (status, line) = verdict(&r, "next_count");
        assert_eq!(status, "MISMATCH", "{file}: {r}");
        assert!(line.contains("adds r0"), "{file}: {line}");
        let b = block(&r, "next_count");
        assert_eq!(b.len(), 2, "{file}: {b:?}");
        assert!(
            b[1].contains("written in assembly") && b[1].contains("no path") && b[1].contains("first difference"),
            "{file}: {b:?}"
        );
    }
}

/// A routine of the image under the name of a library function, with no source: it is
/// verified against the text of that name, and where it differs the block shows the path
/// and the input (the result's explanation was dropped with what else a routine's result
/// does not show).
#[test]
fn a_library_routine_that_differs_is_explained() {
    // `abs` that returns its argument: `bx lr`.
    let r = raw(
        "library",
        &[0x70, 0x47],
        "1000 2 T abs\n",
        "decl.c",
        "extern int abs(int);\n",
        &["--only", "abs"],
    );
    let (status, line) = verdict(&r, "abs");
    assert_eq!(status, "MISMATCH", "{r}");
    assert!(line.contains("library: abs"), "{line}");
    shows_difference(&r, "abs");
    assert!(block(&r, "abs").join("\n").contains("<library>"), "{r}");
}

/// `ways.c` (or `ct.c`) compiled as the binary, or None without the compiler.
fn compile(name: &str, file: &str, flags: &[&str]) -> Option<(PathBuf, PathBuf)> {
    let dir = scratch(name);
    let obj = dir.join(format!("{name}.o"));
    toolchain::compile_or_skip(
        Command::new(GCC)
            .args(["-mthumb", "-Os", "-DBINARY", "-c"])
            .args(flags)
            .arg(corpus(file))
            .arg("-o")
            .arg(&obj),
        "the differences `--explain` shows",
    )?;
    Some((dir, obj))
}

const M3: [&str; 2] = ["-mcpu=cortex-m3", "-ffreestanding"];

/// Every way a C function's difference reaches the report, in one run: each block shows
/// the path and an input.
#[test]
fn every_difference_is_shown_with_its_path() {
    let Some((dir, obj)) = compile("ways", "ways.c", &M3) else {
        return;
    };
    let src = corpus("ways.c");
    let r = cverif(&dir, &["--explain", obj.to_str().unwrap(), src.to_str().unwrap()]);
    // A path of the function itself; a callee the binary has inline, followed; a callee
    // with a difference of its own; two calls in the other order, a difference of calls
    // and not of values; a difference in every order of evaluation of two operands.
    for name in ["plain", "follows", "leaf", "sequence", "orders"] {
        assert_eq!(verdict(&r, name).0, "MISMATCH", "{name}:\n{r}");
        shows_difference(&r, name);
    }
    assert!(verdict(&r, "sequence").1.contains("binary calls second"), "{r}");
    // The reported way: a call of `memcpy`, whose code is not in the input, in a
    // freestanding unit.  The function is read a second time with the call given the
    // library's meaning, and the difference that stands is the one that reading found:
    // the block is that reading's, with the copy made by the source (`pool[1]` is
    // `src[1]`, not what an unknown call left there).
    assert_eq!(verdict(&r, "take").0, "MISMATCH", "{r}");
    shows_difference(&r, "take");
    let take = block(&r, "take").join("\n");
    assert!(take.contains("2 * n") && take.contains("3 * n"), "{take}");
    assert!(!take.contains("after call"), "{take}");
    // A difference the library's meaning takes away leaves the question open, and the
    // block is the difference of the reading that has one.
    let (status, line) = verdict(&r, "relies");
    assert_eq!(status, "INCONCLUSIVE", "{r}");
    assert!(line.contains("what the C library promises of memcpy"), "{line}");
    shows_difference(&r, "relies");
    assert!(block(&r, "relies").join("\n").contains("after call"), "{r}");
    // What has no difference has no block.
    for name in ["same", "caller"] {
        assert_eq!(verdict(&r, name).0, "PROVED", "{name}:\n{r}");
        assert!(!r.contains(&format!("PROVED {name}:")), "{r}");
    }
    // Every block of a difference in the report, whatever the function.
    for head in r.lines().filter(|l| l.starts_with("== MISMATCH ")) {
        let name = head.split_whitespace().nth(2).unwrap().trim_end_matches(':');
        shows_difference(&r, name);
    }
}

/// One reading of two differs, of what the image does not record (the unit is built
/// without its options recorded, `-g0`): whether signed overflow wraps, whether the unit
/// was optimised, whether it is hosted.  The result names both readings, and the block is
/// the one of the reading that differs, whichever of the two was made first.
#[test]
fn the_reading_that_differs_is_the_one_shown() {
    let Some((dir, obj)) = compile("readings", "ways.c", &["-mcpu=cortex-m3", "-ffreestanding", "-g0"]) else {
        return;
    };
    let src = corpus("ways.c");
    let r = cverif(&dir, &["--explain", obj.to_str().unwrap(), src.to_str().unwrap()]);
    for (name, input) in [("wraps", "0x7fffffff"), ("by_option", "x = "), ("by_hosting", "x = ")] {
        let (status, line) = verdict(&r, name);
        assert_eq!(status, "INCONCLUSIVE", "{name}:\n{r}");
        assert!(line.contains("not_sure") && line.contains("MISMATCH"), "{line}");
        shows_difference(&r, name);
        assert!(block(&r, name).join("\n").contains(input), "{name}:\n{r}");
    }
    // (the differences of every reading are differences here too)
    for name in ["plain", "take", "follows", "leaf", "sequence"] {
        assert_eq!(verdict(&r, name).0, "MISMATCH", "{name}:\n{r}");
        shows_difference(&r, name);
    }
}

/// With every callee followed on both sides, the difference of a callee is one of its
/// caller too, on the caller's path.
#[test]
fn a_followed_callee_s_difference_is_shown_in_its_caller() {
    let Some((dir, obj)) = compile("followed", "ways.c", &M3) else {
        return;
    };
    let src = corpus("ways.c");
    let r = cverif(
        &dir,
        &[
            "--no-modular",
            "--explain",
            obj.to_str().unwrap(),
            src.to_str().unwrap(),
        ],
    );
    for name in ["caller", "leaf", "plain", "take", "sequence"] {
        assert_eq!(verdict(&r, name).0, "MISMATCH", "{name}:\n{r}");
        shows_difference(&r, name);
    }
    // (the caller's path is its own test of the argument, `x & 1`)
    assert!(block(&r, "caller").join("\n").contains("taken when"), "{r}");
}

/// A run with a cache keeps the results that are proofs; a difference is found again, and
/// explained, by the run that asks for it.
#[test]
fn a_cache_does_not_take_the_explanation() {
    let src = corpus("ways.c");
    for (name, flags) in [
        ("cached", &M3[..]),
        ("cached_readings", &["-mcpu=cortex-m3", "-ffreestanding", "-g0"][..]),
    ] {
        let Some((dir, obj)) = compile(name, "ways.c", flags) else {
            return;
        };
        let (obj, src) = (obj.to_str().unwrap(), src.to_str().unwrap());
        let first = cverif(&dir, &["--cache", "cache", obj, src]);
        let again = cverif(&dir, &["--cache", "cache", obj, src]);
        assert!(again.contains("(cached)"), "nothing was kept:\n{again}");
        assert_eq!(verdict(&first, "take").0, "MISMATCH", "{first}");
        assert_eq!(verdict(&again, "take").0, "MISMATCH", "{again}");
        let r = cverif(&dir, &["--cache", "cache", "--explain", obj, src]);
        for f in ["plain", "take", "follows", "leaf", "sequence", "orders", "relies"] {
            shows_difference(&r, f);
        }
        // With the compiler options recorded, signed overflow is
        // undefined. Only the extra wrapping reading needs an explanation.
        if flags.contains(&"-g0") {
            assert_eq!(verdict(&r, "wraps").0, "INCONCLUSIVE", "{r}");
            shows_difference(&r, "wraps");
            assert!(block(&r, "wraps").join("\n").contains("0x7fffffff"), "{r}");
        } else {
            assert_eq!(verdict(&r, "wraps").0, "PROVED", "{r}");
            assert!(!r.contains("PROVED wraps:"), "{r}");
        }
    }
}

/// A sum of a product is read again with the product fused where it differs as written:
/// a difference under every plan is shown as one.
#[test]
fn a_difference_under_every_contraction_is_shown() {
    let fp = [
        "-mcpu=cortex-m4",
        "-mfloat-abi=hard",
        "-mfpu=fpv4-sp-d16",
        "-ffreestanding",
        "-DFP",
    ];
    let Some((dir, obj)) = compile("fused", "ways.c", &fp) else {
        return;
    };
    let src = corpus("ways.c");
    let r = cverif(
        &dir,
        &[
            "-DFP",
            "--only",
            "fused",
            "--explain",
            obj.to_str().unwrap(),
            src.to_str().unwrap(),
        ],
    );
    assert_eq!(verdict(&r, "fused").0, "MISMATCH", "{r}");
    shows_difference(&r, "fused");
}

/// A function that is not constant time: the block lists the instruction, where it is, and
/// the two runs that tell it apart; for secrets given to a callee that is not constant
/// time, the callee and its violation.
#[test]
fn a_violation_of_constant_time_is_shown() {
    let Some((dir, obj)) = compile("ct", "ct.c", &["-mcpu=cortex-m3"]) else {
        return;
    };
    let src = corpus("ct.c");
    let r = cverif(
        &dir,
        &[
            "--constant-time",
            "leak:key",
            "--constant-time",
            "outer:key",
            "--constant-time",
            "lookup:key",
            "--explain",
            obj.to_str().unwrap(),
            src.to_str().unwrap(),
        ],
    );
    for name in ["leak", "lookup"] {
        assert_eq!(verdict(&r, name).0, "CT-VIOLATION", "{name}:\n{r}");
        let b = block(&r, name);
        let line = |label: &str| {
            *b.iter()
                .find(|l| l.starts_with(label))
                .unwrap_or_else(|| panic!("{name}: no `{label}`:\n{}", b.join("\n")))
        };
        assert!(line("  violated:").contains("depends on secrets"), "{b:?}");
        assert!(line("  at:").contains(&format!("<{name}")), "{b:?}");
        assert!(line("  two runs:").contains("secret key"), "{b:?}");
    }
    assert!(block(&r, "leak").join("\n").contains("ct.c:"), "{r}");
    assert_eq!(verdict(&r, "outer").0, "CT-VIOLATION", "{r}");
    let outer = block(&r, "outer").join("\n");
    assert!(
        outer.contains("  in callee: helper") && outer.contains("depends on secrets"),
        "{outer}"
    );
}
