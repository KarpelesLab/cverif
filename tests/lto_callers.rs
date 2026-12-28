//! External functions that a link-time optimised link compiles for their callers (issue #259).
//!
//! With `-flto`, GCC treats a function with external linkage that only the objects of the
//! link refer to as it does a static: it compiles it for the arguments its callers pass and
//! keeps its name.  `copy` of `tests/corpus/lto_callers/lib.c` loses the tests of `dst` and
//! of `dst_len`, since both callers pass the address of an array and its size.  cverif
//! verifies a function with external linkage for every argument, so `copy` is a `MISMATCH`,
//! and stays one: nothing establishes that nothing else calls it.  What is added is what the
//! sources do establish: the function is proved for the argument values that the calls of it
//! in the C sources pass, so the difference lies outside them
//! (`FuncReport::source_calls`).
//!
//! The first tests need no compiler: the code GCC 16.2 made of the corpus is in this file.
//! The others build the corpus, and those that depend on what the compiler made of it check
//! for that and are skipped otherwise.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const CC: &str = "arm-none-eabi-gcc";
const FLAGS: &[&str] = &[
    "-mcpu=cortex-m4",
    "-mthumb",
    "-Os",
    "-g",
    "-ffunction-sections",
    "-fdata-sections",
];
const SOURCES: &[&str] = &["lib.c", "app.c", "rt.c"];

/// What the two calls of `copy` in `app.c` pass.
const CALLS: &str = "dst != 0 (an object's address), dst_len in {16, 32}";

fn corpus(f: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/lto_callers")
        .join(f)
}

/// The code of the corpus as `arm-none-eabi-gcc` 16.2.1 links it with `-flto` (the commands
/// of `lto_link`), at 0x8000: `main`, `copy` without the tests of `dst` and `dst_len`,
/// `app`, `memcpy`.
#[rustfmt::skip]
const LTO_TEXT: [u8; 110] = [
    // main
    0x00, 0x20, 0x70, 0x47,
    // copy: push {r3, r4, r5, lr}; mov r4, r1; mov r5, r0; mov r1, r2; cbz r2, 1f;
    // subs r4, #1; cmp r4, r3; it cs; movcs r4, r3; mov r2, r4; bl memcpy; movs r3, #0;
    // strb r3, [r5, r4]; mov r0, r4; 2: pop {r3, r4, r5, pc}; 1: mov.w r0, #-1; b 2b
    0x38, 0xb5, 0x0c, 0x46, 0x05, 0x46, 0x11, 0x46, 0x52, 0xb1, 0x01, 0x3c, 0x9c, 0x42, 0x28, 0xbf,
    0x1c, 0x46, 0x22, 0x46, 0x00, 0xf0, 0x1e, 0xf8, 0x00, 0x23, 0x2b, 0x55, 0x20, 0x46, 0x38, 0xbd,
    0x4f, 0xf0, 0xff, 0x30, 0xfb, 0xe7, 0x00, 0x00,
    // app
    0x70, 0xb5, 0x0b, 0x46, 0x04, 0x46, 0x0d, 0x46, 0x02, 0x46, 0x10, 0x21, 0x05, 0x48, 0xff, 0xf7,
    0xe3, 0xff, 0x2b, 0x46, 0x06, 0x46, 0x22, 0x46, 0x20, 0x21, 0x03, 0x48, 0xff, 0xf7, 0xdc, 0xff,
    0x30, 0x44, 0x70, 0xbd, 0x90, 0x90, 0x00, 0x00, 0x70, 0x90, 0x00, 0x00,
    // memcpy
    0x10, 0xb5, 0x43, 0x1e, 0x0a, 0x44, 0x91, 0x42, 0x00, 0xd1, 0x10, 0xbd, 0x11, 0xf8, 0x01, 0x4b,
    0x03, 0xf8, 0x01, 0x4f, 0xf7, 0xe7,
];

/// Its symbols, as `nm -S` lists them: the link made `copy` and the arrays local.
const LTO_SYMBOLS: &str = "00008000 00000004 T main\n\
                           00008004 00000026 t copy\n\
                           0000802c 0000002c T app\n\
                           00008058 00000016 T memcpy\n\
                           00009070 00000020 b b\n\
                           00009090 00000010 b a\n";

/// Where `copy` computes `dst_len - 1` in `LTO_TEXT` (`subs r4, #1`).
const ROOM: usize = 14;

/// The same corpus linked without `-flto`: `copy` has its three tests.
#[rustfmt::skip]
const PLAIN_TEXT: [u8; 118] = [
    0x00, 0x20, 0x70, 0x47,
    0x38, 0xb5, 0x0c, 0x46, 0x05, 0x46, 0x11, 0x46, 0x10, 0xb9, 0x4f, 0xf0, 0xff, 0x30, 0x38, 0xbd,
    0x00, 0x2a, 0xfa, 0xd0, 0x00, 0x2c, 0xf8, 0xd0, 0x01, 0x3c, 0x9c, 0x42, 0x28, 0xbf, 0x1c, 0x46,
    0x22, 0x46, 0x00, 0xf0, 0x1b, 0xf8, 0x00, 0x23, 0x2b, 0x55, 0x20, 0x46, 0xef, 0xe7, 0x00, 0x00,
    0x70, 0xb5, 0x0b, 0x46, 0x04, 0x46, 0x0d, 0x46, 0x02, 0x46, 0x10, 0x21, 0x05, 0x48, 0xff, 0xf7,
    0xdf, 0xff, 0x2b, 0x46, 0x06, 0x46, 0x22, 0x46, 0x20, 0x21, 0x03, 0x48, 0xff, 0xf7, 0xd8, 0xff,
    0x30, 0x44, 0x70, 0xbd, 0x98, 0x90, 0x00, 0x00, 0x78, 0x90, 0x00, 0x00,
    0x10, 0xb5, 0x43, 0x1e, 0x0a, 0x44, 0x91, 0x42, 0x00, 0xd1, 0x10, 0xbd, 0x11, 0xf8, 0x01, 0x4b,
    0x03, 0xf8, 0x01, 0x4f, 0xf7, 0xe7,
];

const PLAIN_SYMBOLS: &str = "00008000 00000004 T main\n\
                             00008004 0000002e T copy\n\
                             00008034 0000002c T app\n\
                             00008060 00000016 T memcpy\n\
                             00009078 00000020 B b\n\
                             00009098 00000010 B a\n";

/// What a run says: the report, and the JSON document made of it.
struct Run {
    report: Report,
    json: String,
}

/// Verifies `image` against these sources of the corpus, read with `defines`.  `hosted`:
/// what is said of the build where the image records nothing (None: nothing).  A source
/// whose name ends in `.s` is an assembly file.
fn run(image: cverif::image::Image, sources: &[&str], defines: &[&str], hosted: Option<bool>, only: &[&str]) -> Run {
    let mut copts = cverif::c::Options::for_image(&image);
    if hosted.is_some() {
        copts.hosted = hosted;
    }
    for d in defines {
        copts.defines.push((d.to_string(), "1".to_string()));
    }
    let (assembly, c): (Vec<&str>, Vec<&str>) = sources.iter().copied().partition(|s| s.ends_with(".s"));
    let paths: Vec<PathBuf> = c.iter().map(|s| corpus(s)).collect();
    let prog = cverif::c::parse_files(&paths, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.asm_sources = (assembly.iter())
        .map(|s| (s.to_string(), std::fs::read_to_string(corpus(s)).unwrap()))
        .collect();
    opts.jobs = 2;
    opts.only = only.iter().map(|s| s.to_string()).collect();
    let report = verify(&prog, &image, &opts);
    let json = cverif::report::json(&report, &image, "image");
    Run { report, json }
}

/// A raw image of `text` at 0x8000 with these symbols, of a hosted build (which is what the
/// corpus is built as), verified against the corpus and `more`, read with `defines`.
fn raw(text: &[u8], symbols: &str, more: &[&str], defines: &[&str]) -> Run {
    raw_as(text, symbols, more, defines, Some(true))
}

fn raw_as(text: &[u8], symbols: &str, more: &[&str], defines: &[&str], hosted: Option<bool>) -> Run {
    let mut image = cverif::inputs::load(text, 0x8000, &[], &[symbols.to_string()], None).expect("load the image");
    image.profile = image.profile.declared(Some("cortex-m4"), None).expect("a known core");
    let sources: Vec<&str> = SOURCES.iter().chain(more).copied().collect();
    run(image, &sources, defines, hosted, &[])
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    match r.funcs.iter().filter(|f| f.name == name).collect::<Vec<_>>()[..] {
        [f] => f,
        ref all => panic!("{name}: {} results", all.len()),
    }
}

/// What holds of every run: only a function that differs says anything of the calls of the
/// sources, in the report and in the JSON alike.
#[track_caller]
fn check_invariants(run: &Run, what: &str) {
    let noted = (run.report.funcs.iter()).filter(|f| f.source_calls.is_some()).count();
    for f in &run.report.funcs {
        assert!(
            f.source_calls.is_none() || matches!(f.status, Status::Mismatch(_)),
            "{what}: {} is {} and says {:?}",
            f.name,
            f.status.label(),
            f.source_calls
        );
    }
    assert_eq!(run.json.matches("\"source_calls\":").count(), noted, "{what}");
}

/// `copy` differs, the other functions are proved (`app` resting on `copy`), and the verdict
/// of the run is the one of a difference.
#[track_caller]
fn expect_difference<'a>(run: &'a Run, what: &str) -> &'a FuncReport {
    check_invariants(run, what);
    let r = &run.report;
    let copy = func(r, "copy");
    assert!(matches!(copy.status, Status::Mismatch(_)), "{what}: {:?}", copy.status);
    for name in ["app", "main", "memcpy"] {
        assert_eq!(func(r, name).status, Status::Proved, "{what}: {name}");
    }
    assert_eq!(
        func(r, "app").modulo,
        [("copy".to_string(), "MISMATCH".to_string())],
        "{what}"
    );
    assert!(!func(r, "app").unconditional, "{what}");
    let differing = (r.funcs.iter())
        .filter(|f| matches!(f.status, Status::Mismatch(_)))
        .count();
    assert_eq!((differing, r.funcs.len()), (1, 4), "{what}");
    assert!(r.has_mismatch(), "{what}");
    assert_eq!(r.score(), 0.0, "{what}");
    assert!(run.json.contains("\"verdict\": \"mismatch\""), "{what}");
    copy
}

/// `copy` differs and is proved for these values of its arguments, which is said.
#[track_caller]
fn expect_note(run: &Run, values: &str, what: &str) {
    let copy = expect_difference(run, what);
    let Some(calls) = &copy.source_calls else {
        panic!("{what}: nothing said of the calls of the sources: {:?}", copy.status)
    };
    assert_eq!(calls.proved_for, values, "{what}");
    // (The proof compared the call of `memcpy` as a call: it rests on it, which is proved.)
    assert_eq!(calls.modulo, [("memcpy".to_string(), "PROVED".to_string())], "{what}");
    assert!(calls.assumes.is_empty(), "{what}: {:?}", calls.assumes);
    let text = format!(
        "the difference lies outside the arguments of every call of it in the C sources read (proved for {values}); \
         whether anything else calls it is not known"
    );
    assert_eq!(calls.text(), text, "{what}");
    let entry = format!(
        "\"source_calls\":{{\"proved_for\":\"{values}\",\"modulo\":[{{\"name\":\"memcpy\",\"status\":\"proved\"}}],\"assumes\":[],\"note\":\"{text}\"}}"
    );
    assert!(run.json.contains(&entry), "{what}: {}", run.json);
}

/// `copy` differs and nothing is said of the calls of the sources.
#[track_caller]
fn expect_no_note(run: &Run, what: &str) {
    let copy = expect_difference(run, what);
    assert_eq!(copy.source_calls, None, "{what}");
    assert!(!run.json.contains("source_calls"), "{what}");
}

/// The issue's reproducer, as GCC 16.2 linked it: `copy` differs for a null `dst`, and is
/// proved for what the two calls of it pass.  It is still the run's one difference.
#[test]
fn a_difference_outside_the_calls_of_the_sources_says_so() {
    let r = raw(&LTO_TEXT, LTO_SYMBOLS, &[], &[]);
    expect_note(&r, CALLS, "the reproducer");
    // The same whether the symbol of `copy` is local, as the link made it, or global.
    let global = LTO_SYMBOLS.replace("t copy", "T copy");
    expect_note(&raw(&LTO_TEXT, &global, &[], &[]), CALLS, "a global symbol");
}

/// A function that is wrong for what its callers pass is a difference and nothing more:
/// `copy` keeping one byte less of room (`subs r4, #2`) differs for a destination of 16
/// bytes.  Read with `WRONG`, the source keeps one byte less too, and the binary is that
/// source's for the callers' arguments again.
#[test]
fn a_difference_inside_the_calls_of_the_sources_is_only_a_difference() {
    let mut wrong = LTO_TEXT;
    assert_eq!(wrong[ROOM..ROOM + 2], [0x01, 0x3c]);
    wrong[ROOM] = 2;
    expect_no_note(&raw(&wrong, LTO_SYMBOLS, &[], &[]), "one byte less of room");
    expect_note(
        &raw(&wrong, LTO_SYMBOLS, &[], &["WRONG"]),
        CALLS,
        "one byte less in the source too",
    );
    // (And the binary of the source as it is, against the source with `WRONG`.)
    expect_no_note(&raw(&LTO_TEXT, LTO_SYMBOLS, &[], &["WRONG"]), "the source with WRONG");
    // A null byte that is not one, for every argument.
    let mut wrong = LTO_TEXT;
    assert_eq!(wrong[28..30], [0x00, 0x23]);
    wrong[28] = 1;
    expect_no_note(&raw(&wrong, LTO_SYMBOLS, &[], &[]), "another terminator");
}

/// What the sources say of the calls is said of all of them: one more source with a call
/// of `copy` (in a unit that is not part of the image) counts.
#[test]
fn every_call_of_the_sources_counts() {
    let with = |define: &str| raw(&LTO_TEXT, LTO_SYMBOLS, &["more.c"], &[define]);
    // Another length, for which the binary is right: the values are those of every call.
    expect_note(
        &with("SMALLER"),
        "dst != 0 (an object's address), dst_len in {8, 16, 32}",
        "one more length",
    );
    // A length the binary is wrong for.
    expect_no_note(&with("EMPTY"), "a call with length zero");
    // A caller's own parameters: of a function with external linkage, any value.
    expect_no_note(&with("ANY"), "a call that passes parameters on");
    // A destination that is null, or may be: the lengths alone do not make the binary right.
    expect_no_note(&with("NULL_DST"), "a call with a null destination");
    expect_no_note(&with("MAYBE_NULL"), "a call with a destination that may be null");
    // Of a static function that only its callers enter, what those pass.
    expect_note(
        &with("THROUGH"),
        "dst != 0 (an object's address), dst_len in {8, 16, 32}",
        "a length passed on by a static function",
    );
    expect_no_note(&with("THROUGH_EMPTY"), "zero passed on by a static function");
}

/// Where the sources reach the function otherwise than by calls that say what they pass,
/// nothing is known of its arguments, and nothing is said.
#[test]
fn a_function_the_sources_reach_otherwise_says_nothing() {
    for define in ["TABLE", "CAST", "OTHER_TYPE", "ASM", "INLINE", "WEAK_NAME"] {
        let r = raw(&LTO_TEXT, LTO_SYMBOLS, &["more.c"], &[define]);
        expect_no_note(&r, define);
    }
}

/// An assembly file given as a source that names the function: its routines may call it
/// with anything, which is no call of the C sources, so nothing is said.  One that does not
/// name it changes nothing.
#[test]
fn an_assembly_file_that_names_the_function_says_nothing() {
    // (The image of the reproducer has no code of the file: what the file names counts
    // all the same.)
    expect_no_note(
        &raw(&LTO_TEXT, LTO_SYMBOLS, &["entry.s"], &[]),
        "an assembly file that calls it",
    );
    expect_note(
        &raw(&LTO_TEXT, LTO_SYMBOLS, &["other.s"], &[]),
        CALLS,
        "an assembly file that does not name it",
    );
    // Built with the routine, which the image then has.
    let Some(b) = build(How {
        lib: &["-DUNCHECKED"],
        asm: Some("entry.s"),
        ..How::default()
    }) else {
        return;
    };
    let r = check(&b, &["entry.s"], &[], &[]);
    check_invariants(&r, "built with an assembly file that calls it");
    // (The file is the source of the image's routine, which has a result of its own.)
    assert!(!func(&r.report, "asm_entry").status.label().is_empty());
    let copy = func(&r.report, "copy");
    assert!(matches!(copy.status, Status::Mismatch(_)), "{:?}", copy.status);
    assert_eq!(copy.source_calls, None);
    assert!(r.report.has_mismatch());
}

/// Nothing says whether the raw image is of a hosted build, and `copy` calls the program's
/// `memcpy`, whose meaning depends on it: the proof for the calls of the sources would be
/// one of the hosted reading alone, so nothing is said.  (Said either way, it is.)
#[test]
fn a_proof_of_one_reading_of_the_build_says_nothing() {
    let r = raw_as(&LTO_TEXT, LTO_SYMBOLS, &[], &[], None);
    check_invariants(&r, "not said whether hosted");
    let copy = func(&r.report, "copy");
    assert!(!matches!(copy.status, Status::Proved), "{:?}", copy.status);
    assert_eq!(copy.source_calls, None);
    let r = raw_as(&LTO_TEXT, LTO_SYMBOLS, &[], &[], Some(false));
    expect_note(&r, CALLS, "freestanding");
}

/// Without `-flto` the function has its tests: proved for every argument, and nothing to say.
#[test]
fn a_function_that_is_proved_says_nothing() {
    let r = raw(&PLAIN_TEXT, PLAIN_SYMBOLS, &[], &[]);
    check_invariants(&r, "no -flto");
    for f in &r.report.funcs {
        assert_eq!(f.status, Status::Proved, "{}", f.name);
        assert_eq!(f.source_calls, None, "{}", f.name);
    }
    assert!(!r.report.has_mismatch());
    assert!(!r.json.contains("source_calls"));
    // (Nor for one more source that calls it.)
    let r = raw(&PLAIN_TEXT, PLAIN_SYMBOLS, &["more.c"], &["SMALLER"]);
    check_invariants(&r, "no -flto, one more call");
    assert_eq!(func(&r.report, "copy").status, Status::Proved);
}

/// The text report has the finding on the function's line, and the counts and the exit
/// status are those of a difference.
#[test]
fn the_text_report_says_so_and_the_exit_status_is_a_difference() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lto_callers");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!("{}-cli", std::process::id());
    let (bin, symbols) = (dir.join(format!("{uniq}.bin")), dir.join(format!("{uniq}.sym")));
    std::fs::write(&bin, LTO_TEXT).unwrap();
    std::fs::write(&symbols, LTO_SYMBOLS).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&bin)
        .args([
            "--base",
            "0x8000",
            "--cpu",
            "cortex-m4",
            "-fhosted",
            "-j",
            "2",
            "--symbols",
        ])
        .arg(&symbols)
        .args(SOURCES.iter().map(|s| corpus(s)))
        .output()
        .expect("run cverif");
    for f in [&bin, &symbols] {
        let _ = std::fs::remove_file(f);
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    let line = (stdout.lines())
        .find(|l| l.split_whitespace().nth(1) == Some("copy"))
        .unwrap_or_else(|| panic!("{stdout}"));
    assert!(line.starts_with("MISMATCH "), "{line}");
    assert!(
        line.ends_with(&format!(
            "  (the difference lies outside the arguments of every call of it in the C sources read \
             (proved for {CALLS}); whether anything else calls it is not known)"
        )),
        "{line}"
    );
    assert!(
        stdout.contains("functions:       3 proved, 0 bounded, 1 mismatched, 0 inconclusive, 0 unsupported"),
        "{stdout}"
    );
    assert!(stdout.contains("verdict:         MISMATCH"), "{stdout}");
    // (No other line has it.)
    assert_eq!(stdout.matches("the difference lies outside").count(), 1, "{stdout}");
}

/// A built image (or relocatable object) and its link map.
struct Built {
    elf: Vec<u8>,
    map: Option<String>,
}

/// How the corpus is built: `lib.c` with these extra options, everything with `-flto` or
/// without (`rt.c` never, and without the compiler's built-ins: it is the program's
/// `memcpy`), linked as an image or, with `relocatable`, as one object.
#[derive(Clone, Copy, Default)]
struct How<'a> {
    lib: &'a [&'a str],
    lto: bool,
    relocatable: bool,
    /// An assembly file of the corpus to link in, whose routine `asm_entry` is kept.
    asm: Option<&'a str>,
}

/// None, after a `skipping` line, when the toolchain is absent or cannot make the build.
fn build(how: How) -> Option<Built> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let what = "the tests of external functions compiled for their callers";
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lto_callers");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!("{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
    let lto: &[&str] = if how.lto { &["-flto", "-ffat-lto-objects"] } else { &[] };
    let mut objs = Vec::new();
    let mut units = vec![
        ("lib.c", [how.lib, lto].concat()),
        ("app.c", lto.to_vec()),
        ("rt.c", vec!["-fno-builtin"]),
    ];
    units.extend(how.asm.map(|file| (file, Vec::new())));
    for (file, extra) in units {
        let o = dir.join(format!("{uniq}-{file}.o"));
        let mut cmd = Command::new(CC);
        cmd.args(FLAGS)
            .arg("-c")
            .args(&extra)
            .arg(corpus(file))
            .arg("-o")
            .arg(&o);
        match toolchain::try_run(&mut cmd, what)? {
            Ok(_) => objs.push(o),
            Err(e) => {
                eprintln!("skipping {what}: {CC} cannot compile {file} with {extra:?}: {e}");
                return None;
            }
        }
    }
    let (elf, map) = (dir.join(format!("{uniq}.elf")), dir.join(format!("{uniq}.map")));
    let mut cmd = Command::new(CC);
    cmd.args(FLAGS).args(["-nostartfiles", "-nostdlib"]);
    if how.relocatable {
        cmd.arg("-r");
    } else {
        cmd.args(["-Wl,-e,main", "-Wl,--gc-sections", "-Wl,--undefined=app"]);
        if how.asm.is_some() {
            cmd.arg("-Wl,--undefined=asm_entry");
        }
        cmd.arg(format!("-Wl,-Map={}", map.display()));
    }
    if how.lto {
        cmd.arg("-flto");
    }
    cmd.args(&objs).arg("-o").arg(&elf);
    if let Err(e) = toolchain::try_run(&mut cmd, what)? {
        eprintln!("skipping {what}: {CC} cannot link: {e}");
        return None;
    }
    let built = Built {
        elf: std::fs::read(&elf).unwrap(),
        map: (!how.relocatable).then(|| std::fs::read_to_string(&map).unwrap()),
    };
    for f in objs.iter().chain([&elf, &map]) {
        let _ = std::fs::remove_file(f);
    }
    Some(built)
}

/// Verifies what was built against the corpus and `more`, read with `defines`.
fn check(built: &Built, more: &[&str], defines: &[&str], only: &[&str]) -> Run {
    let tables: Vec<String> = built.map.iter().cloned().collect();
    let image = cverif::inputs::load(&built.elf, 0, &[], &tables, None).expect("load the image");
    let sources: Vec<&str> = SOURCES.iter().chain(more).copied().collect();
    run(image, &sources, defines, None, only)
}

/// The issue's reproducer, built here.  What the link-time optimised link makes of `copy`
/// is the compiler's choice: where it kept the tests the function is proved and there is
/// nothing to look at, and where it made other code than `LTO_TEXT` has, only what holds of
/// every run is checked.
#[test]
fn the_link_time_optimised_link() {
    let Some(b) = build(How {
        lto: true,
        ..How::default()
    }) else {
        return;
    };
    let r = check(&b, &[], &[], &[]);
    check_invariants(&r, "-flto");
    let copy = func(&r.report, "copy");
    if copy.status == Status::Proved {
        eprintln!("skipping: {CC} kept the tests of `copy` in a link with -flto");
        return;
    }
    let image = cverif::inputs::load(&b.elf, 0, &[], &[], None).expect("load the image");
    let code = image.func("copy").and_then(|s| image.read(s.addr & !1, s.size));
    if code != Some(&LTO_TEXT[4..42]) {
        eprintln!("skipping: {CC} made other code of `copy` in a link with -flto than this test is about");
        return;
    }
    expect_note(&r, CALLS, "-flto");
    // The same without the link map, and for the function alone: the calls are those of
    // the sources, whichever functions are verified.
    let mapless = Built {
        elf: b.elf.clone(),
        map: None,
    };
    expect_note(&check(&mapless, &[], &[], &[]), CALLS, "-flto, no map");
    let alone = check(&b, &[], &[], &["copy"]);
    check_invariants(&alone, "--only copy");
    let [copy] = &alone.report.funcs[..] else {
        panic!("{} results", alone.report.funcs.len())
    };
    assert!(matches!(copy.status, Status::Mismatch(_)), "{:?}", copy.status);
    assert_eq!(copy.source_calls.as_ref().map(|c| c.proved_for.as_str()), Some(CALLS));
    // One more source whose call passes a length the binary is wrong for.
    expect_no_note(
        &check(&b, &["more.c"], &["EMPTY"], &[]),
        "-flto, a call with length zero",
    );
    expect_no_note(
        &check(&b, &["more.c"], &["TABLE"], &[]),
        "-flto, the address in a table",
    );
}

/// Without `-flto` GCC keeps the tests: every function is proved, as before, and nothing
/// is said of any call.
#[test]
fn a_link_without_lto_is_proved_as_before() {
    let Some(b) = build(How::default()) else { return };
    let r = check(&b, &[], &[], &[]);
    check_invariants(&r, "no -flto");
    for name in ["copy", "app", "main", "memcpy"] {
        let f = func(&r.report, name);
        assert_eq!(f.status, Status::Proved, "{name}");
        assert_eq!(f.source_calls, None, "{name}");
    }
    assert!(!r.report.has_mismatch());
    assert!(!r.json.contains("source_calls"));
}

/// What the link-time optimised link does, written out in the source the binary is built
/// from (`UNCHECKED`: `copy` without the tests of `dst` and `dst_len`), so that it does not
/// depend on the compiler: the binary differs from the source as given, outside what the
/// calls pass.  And built from another function (`WRONG`), inside.
#[test]
fn a_binary_without_the_tests_whatever_the_compiler() {
    let Some(b) = build(How {
        lib: &["-DUNCHECKED"],
        ..How::default()
    }) else {
        return;
    };
    expect_note(&check(&b, &[], &[], &[]), CALLS, "built without the tests");
    expect_note(
        &check(&b, &["more.c"], &["SMALLER"], &[]),
        "dst != 0 (an object's address), dst_len in {8, 16, 32}",
        "built without the tests, one more length",
    );
    for define in [
        "EMPTY",
        "ANY",
        "TABLE",
        "CAST",
        "OTHER_TYPE",
        "ASM",
        "INLINE",
        "WEAK_NAME",
        "THROUGH_EMPTY",
        "NULL_DST",
        "MAYBE_NULL",
    ] {
        expect_no_note(&check(&b, &["more.c"], &[define], &[]), define);
    }
    let Some(b) = build(How {
        lib: &["-DWRONG"],
        ..How::default()
    }) else {
        return;
    };
    expect_no_note(&check(&b, &[], &[], &[]), "built from another function");
    // Wrong for one of the two lengths the callers pass, and for nothing else.
    let Some(b) = build(How {
        lib: &["-DUNCHECKED", "-DWRONG32"],
        ..How::default()
    }) else {
        return;
    };
    expect_no_note(&check(&b, &[], &[], &[]), "built wrong for one caller's length");
}

/// A relocatable object is verified in two placements of its sections: what is said of
/// the difference is said where both say it.
#[test]
fn a_relocatable_object_says_it_in_both_placements() {
    let Some(b) = build(How {
        lib: &["-DUNCHECKED"],
        relocatable: true,
        ..How::default()
    }) else {
        return;
    };
    expect_note(&check(&b, &[], &[], &[]), CALLS, "a relocatable object");
    expect_no_note(
        &check(&b, &["more.c"], &["EMPTY"], &[]),
        "a relocatable object, a call with length zero",
    );
}
