//! A worker that nearly uses up its stack gives its function up, and the run goes on to its
//! report (issue #273):
//!
//! * what recurses as deep as its input makes it looks at the stack of its thread at each
//!   level, and where no more than a reserve is left the function being verified is
//!   `INCONCLUSIVE`, `stack limit: ...`, with words that say the result is the run's and how
//!   to give the threads a larger stack; every other function is verified as usual, those
//!   the same worker takes afterwards included;
//! * the report is written, the JSON one and the progress log too: before, the process
//!   ended there (`has overflowed its stack`, SIGABRT) and wrote none of them;
//! * a function given up is never one found equal: code that differs from its source is
//!   `MISMATCH` with the stack its verification needs and `INCONCLUSIVE` without, never
//!   `PROVED`, and the difference of another function is reported beside it;
//! * source nested deeper than the stack of the thread that reads it is an error at that
//!   place, not the end of the process.
//!
//! The stack of a worker is 32 MiB or more (`RUST_MIN_STACK` only raises it), and a function
//! that needs more is a large input.  For these tests `CVERIF_TEST_WORKER_STACK` gives the
//! workers the stack it says, in bytes.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// What every result given up for the stack starts with.
const LIMIT: &str = "stack limit: the ";

fn dir(tag: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stack_budget").join(tag);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The executable, with nothing of the caller's environment that sets a stack.
fn cverif() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cverif"));
    for var in [
        "CVERIF_DEBUG",
        "CVERIF_TEST_PANIC",
        "CVERIF_TEST_WORKER_STACK",
        "RUST_MIN_STACK",
    ] {
        c.env_remove(var);
    }
    c
}

/// A run that came to its end: it was not killed (a stack that overflows ends the process
/// with a signal, or on Windows with the code of the exception), it says nothing of an
/// overflow, and it ends with `code`.
fn ended(cmd: &mut Command, code: i32) -> Output {
    let out = cmd.output().expect("run cverif");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(code), "{cmd:?}: {:?}\n{err}", out.status);
    assert!(!err.contains("overflowed its stack"), "{cmd:?}:\n{err}");
    out
}

/// The result of each function in a report: its status and what follows the time.
fn results(out: &Output) -> BTreeMap<String, (String, String)> {
    const STATUSES: [&str; 5] = ["PROVED", "BOUNDED", "MISMATCH", "INCONCLUSIVE", "UNSUPPORTED"];
    let text = String::from_utf8_lossy(&out.stdout);
    let mut by = BTreeMap::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        let (Some(status), Some(name)) = (words.next(), words.next()) else {
            continue;
        };
        if !STATUSES.contains(&status) {
            continue;
        }
        let detail = line.split_once(" ms").map_or("", |(_, rest)| rest.trim());
        let before = by.insert(name.to_string(), (status.to_string(), detail.to_string()));
        assert!(before.is_none(), "two results of {name}:\n{text}");
    }
    by
}

/// Whether `result` is that of a function given up for the stack, with all it has to say:
/// the limit, that the result is the run's, and what sets the stack of a thread.
fn given_up((status, detail): &(String, String)) -> bool {
    let is = status == "INCONCLUSIVE" && detail.starts_with(LIMIT);
    if is {
        assert!(detail.contains("a limit of this run, like the time limit"), "{detail}");
        assert!(detail.contains("RUST_MIN_STACK"), "{detail}");
    }
    is
}

/// How deep the expression of `deep_first` and `deep_last` is: each level of it is a level
/// of the walk that evaluates it, more than a kilobyte of stack.
const DEPTH: usize = 12_000;

/// The stack of a worker in the runs that give the deep functions up: a quarter or less of
/// what their expression needs, and many times what the other functions need.
const SMALL: &str = "4194304";

/// The stack of every thread in the runs that verify the deep functions: many times what
/// their expression needs.
const LARGE: &str = "268435456";

/// Five functions as a raw image, so that no compiler is needed: two whose source is an
/// expression `DEPTH` operators deep, the largest and the smallest of the image, and three
/// of one line between them.  (A queue starts its functions by size: whichever way, a
/// worker alone takes a function of one line after a deep one.)
///
/// `differs`: the code of `deep_first` and of `dec` is not what the source says.
fn image(dir: &Path, differs: bool) -> Command {
    let mut code = Vec::new();
    // deep_first, 8 bytes: nop; nop; nop; bx lr.  Differing: adds r0, #1 for the first nop.
    code.extend(if differs { [0x01, 0x30] } else { [0x00, 0xbf] });
    code.extend([0x00, 0xbf, 0x00, 0xbf, 0x70, 0x47]);
    // inc: adds r0, #1; bx lr.
    code.extend([0x01, 0x30, 0x70, 0x47]);
    // dec: subs r0, #1; bx lr.  Differing: subs r0, #2.
    code.extend([if differs { 0x02 } else { 0x01 }, 0x38, 0x70, 0x47]);
    // twice: lsls r0, r0, #1; bx lr.
    code.extend([0x40, 0x00, 0x70, 0x47]);
    // deep_last, 2 bytes: bx lr.
    code.extend([0x70, 0x47]);
    std::fs::write(dir.join("five.bin"), code).unwrap();
    std::fs::write(
        dir.join("five.nm"),
        "00010000 00000008 T deep_first\n00010008 00000004 T inc\n0001000c 00000004 T dec\n\
         00010010 00000004 T twice\n00010014 00000002 T deep_last\n",
    )
    .unwrap();
    // (An even number of them: the value is `x`.)
    let deep = " ^ 1".repeat(DEPTH);
    std::fs::write(
        dir.join("five.c"),
        format!(
            "unsigned deep_first(unsigned x) {{ return x{deep}; }}\n\
             unsigned inc(unsigned x) {{ return x + 1; }}\n\
             unsigned dec(unsigned x) {{ return x - 1; }}\n\
             unsigned twice(unsigned x) {{ return x << 1; }}\n\
             unsigned deep_last(unsigned x) {{ return x{deep}; }}\n"
        ),
    )
    .unwrap();
    let mut c = cverif();
    c.current_dir(dir)
        .args(["--cpu", "cortex-m3", "--base", "0x10000", "--symbols", "five.nm"])
        .args(["five.bin", "five.c"]);
    c
}

const DEEP: [&str; 2] = ["deep_first", "deep_last"];
const PLAIN: [&str; 3] = ["inc", "dec", "twice"];

/// The `start` and `done` lines of a progress log: the event, the function and the worker.
fn progress(log: &Path) -> Vec<(String, String, String)> {
    let text = std::fs::read_to_string(log).expect("the progress log");
    let field = |line: &str, key: &str| {
        let from = line.find(&format!("\"{key}\":\""))? + key.len() + 4;
        Some(line[from..].split('"').next()?.to_string())
    };
    assert_eq!(text.lines().last(), Some("{\"event\":\"end\"}"), "{text}");
    (text.lines())
        .filter_map(|l| Some((field(l, "event")?, field(l, "name")?, field(l, "worker")?)))
        .collect()
}

/// The deep functions are given up with the stack that is too small for them, each with
/// the reason and the remedy, and the others are proved: by a worker alone, which takes
/// one of them after a function it gave up, and by two.  The run ends as one that found no
/// difference does, and its reports are whole.
#[test]
fn a_function_too_deep_for_the_stack_is_given_up_and_the_others_are_verified() {
    let mut reports = Vec::new();
    for jobs in ["1", "2"] {
        let dir = dir(&format!("given-up-{jobs}"));
        let mut cmd = image(&dir, false);
        cmd.env("CVERIF_TEST_WORKER_STACK", SMALL).args([
            "-j",
            jobs,
            "--json",
            "report.json",
            "--progress",
            "progress.log",
        ]);
        let out = ended(&mut cmd, 0);
        let by = results(&out);
        assert_eq!(by.len(), 5, "{by:?}");
        for name in DEEP {
            assert!(given_up(&by[name]), "{name}: {:?}", by[name]);
            let detail = &by[name].1;
            assert!(detail.starts_with("stack limit: the 4 MiB stack of the thread was nearly used up while "));
            assert!(detail.contains(&format!("in bytes: more than {SMALL})")), "{detail}");
        }
        for name in PLAIN {
            assert_eq!(by[name].0, "PROVED", "{name}: {:?}", by[name]);
        }
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("3 proved, 0 bounded, 0 mismatched, 2 inconclusive, 0 unsupported"),
            "{text}"
        );

        // The JSON report is whole, and says the same of each function.
        let json = std::fs::read_to_string(dir.join("report.json")).expect("the JSON report");
        assert!(json.trim_end().ends_with('}'), "{json}");
        for name in DEEP.iter().chain(&PLAIN) {
            let at = json
                .find(&format!("{{\"name\":\"{name}\","))
                .unwrap_or_else(|| panic!("{name}: {json}"));
            let entry = json[at..].lines().next().unwrap();
            let deep = DEEP.contains(name);
            let status = if deep { "inconclusive" } else { "proved" };
            assert!(entry.contains(&format!("\"status\":\"{status}\",")), "{name}: {entry}");
            assert_eq!(
                entry.contains("\"detail\":\"stack limit: the 4 MiB stack"),
                deep,
                "{entry}"
            );
            assert_eq!(entry.contains("\"paths\":0,"), deep, "{entry}");
        }
        assert!(json.contains("\"verdict\": \"no difference found\""), "{json}");

        // The progress log has a start and an end for each, and its last line.
        let events = progress(&dir.join("progress.log"));
        for name in DEEP.iter().chain(&PLAIN) {
            for event in ["start", "done"] {
                let n = events.iter().filter(|(e, f, _)| e == event && f == name).count();
                assert_eq!(n, 1, "{event} of {name}: {events:?}");
            }
        }
        if jobs == "1" {
            // The one worker had a function of one line after a deep one it gave up.
            let done = |name: &str| events.iter().position(|(e, f, _)| e == "done" && f == name).unwrap();
            let start = |name: &str| events.iter().position(|(e, f, _)| e == "start" && f == name).unwrap();
            let after = DEEP.iter().any(|d| PLAIN.iter().any(|p| done(d) < start(p)));
            assert!(after, "{events:?}");
            assert!(
                events.iter().all(|(_, _, worker)| worker == "cverif-worker-1"),
                "{events:?}"
            );
        }
        reports.push(by);
    }
    // (Nothing in a result says which thread had the function, or how many there were.)
    assert_eq!(reports[0], reports[1]);
}

/// With the stack the result asks for (`RUST_MIN_STACK`, more than the threads had), the
/// same functions are proved: what was given up was the run's limit, not the function.
#[test]
fn a_larger_stack_verifies_the_function_given_up() {
    let dir = dir("larger");
    let out = ended(image(&dir, false).env("RUST_MIN_STACK", LARGE).args(["-j", "2"]), 0);
    let by = results(&out);
    assert_eq!(by.len(), 5, "{by:?}");
    for name in DEEP.iter().chain(&PLAIN) {
        assert_eq!(by[*name].0, "PROVED", "{name}: {:?}", by[*name]);
    }
}

/// Code that differs from its source is never found equal by a give-up: with the stack
/// its verification needs it is `MISMATCH`, and without it is given up, `INCONCLUSIVE`,
/// while the difference of a function of one line is found either way and decides how the
/// run ends.
#[test]
fn a_function_given_up_is_never_found_equal() {
    let dir = dir("differs");
    let out = ended(image(&dir, true).env("RUST_MIN_STACK", LARGE).args(["-j", "1"]), 1);
    let whole = results(&out);
    assert_eq!(whole["deep_first"].0, "MISMATCH", "{whole:?}");
    assert_eq!(whole["dec"].0, "MISMATCH", "{whole:?}");
    for name in ["deep_last", "inc", "twice"] {
        assert_eq!(whole[name].0, "PROVED", "{name}: {whole:?}");
    }
    for jobs in ["1", "2"] {
        let out = ended(
            image(&dir, true)
                .env("CVERIF_TEST_WORKER_STACK", SMALL)
                .args(["-j", jobs]),
            1,
        );
        let by = results(&out);
        assert_eq!(by.len(), 5, "{by:?}");
        for name in DEEP {
            assert!(given_up(&by[name]), "{name}: {:?}", by[name]);
        }
        // (What the worker verified after the function it gave up is as it is without.)
        for name in PLAIN {
            assert_eq!(by[name], whole[name], "{name}");
        }
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("verdict:         MISMATCH"), "{text}");
    }
}

/// Two functions of one line as a raw image, `f` and `g`, for a source that says `source`.
fn two_functions(dir: &Path, source: &str) -> Command {
    // f: bx lr; nop.  g: adds r0, #1; bx lr.
    std::fs::write(dir.join("two.bin"), [0x70, 0x47, 0x00, 0xbf, 0x01, 0x30, 0x70, 0x47]).unwrap();
    std::fs::write(dir.join("two.nm"), "00010000 00000002 T f\n00010004 00000004 T g\n").unwrap();
    std::fs::write(dir.join("two.c"), source).unwrap();
    let mut c = cverif();
    c.current_dir(dir)
        .args([
            "--cpu",
            "cortex-m3",
            "--base",
            "0x10000",
            "--symbols",
            "two.nm",
            "-j",
            "1",
        ])
        .args(["two.bin", "two.c"]);
    c
}

/// What is said of source nested deeper than the stack of its reader holds.
const NESTED: &str = "nested too deeply here for the stack of the thread that reads the source";

/// A hundred thousand levels, which no stack of the size the threads have holds.
const LEVELS: usize = 100_000;

/// A function whose body is nested deeper than the stack of the thread that reads it holds
/// (parentheses, operators, blocks, conditionals, calls, subscripts: whatever the parser
/// reads one inside the other) is not read, and says so at its line; the function beside
/// it is verified.  The process ended there before.
#[test]
fn a_body_nested_too_deep_for_its_reader_is_an_error() {
    let n = LEVELS;
    let shapes = [
        ("parentheses", format!("return {}x{};", "(".repeat(n), ")".repeat(n))),
        ("negations", format!("return {}x;", "!".repeat(n))),
        ("complements", format!("return {}x{};", "~(".repeat(n), ")".repeat(n))),
        ("right", format!("return {}x{};", "x + (".repeat(n), ")".repeat(n))),
        ("conditions", format!("return {}x;", "x ? x : ".repeat(n))),
        (
            "blocks",
            format!("{} x += 0; {} return x;", "{".repeat(n), "}".repeat(n)),
        ),
        ("conditionals", format!("{} x += 0; return x;", "if (x) ".repeat(n))),
        (
            "alternatives",
            format!("{} x += 0; return x;", "if (x) x += 0; else ".repeat(n)),
        ),
        ("loops", format!("{} x += 0; return x;", "while (x) ".repeat(n))),
        ("calls", format!("return {}x{};", "g(".repeat(n), ")".repeat(n))),
        (
            "subscripts",
            format!("return x + {}0{};", "\"a\"[".repeat(n), "]".repeat(n)),
        ),
        (
            "sizes",
            format!("return x + sizeof {}x{} * 0;", "(".repeat(n), ")".repeat(n)),
        ),
    ];
    for (shape, body) in shapes {
        let dir = dir(&format!("nested-{shape}"));
        let source = format!("unsigned g(unsigned x) {{ return x + 1; }}\n\nunsigned f(unsigned x) {{ {body} }}\n");
        let out = ended(&mut two_functions(&dir, &source), 0);
        let by = results(&out);
        assert_eq!(by["g"].0, "PROVED", "{shape}: {by:?}");
        assert_eq!(by["f"].0, "UNSUPPORTED", "{shape}: {by:?}");
        assert!(by["f"].1.starts_with(NESTED), "{shape}: {by:?}");
        assert!(by["f"].1.contains("RUST_MIN_STACK"), "{shape}: {by:?}");
        assert!(by["f"].1.ends_with("(two.c:3)"), "{shape}: {by:?}");
    }
}

/// Nesting that is no function's (the condition of an `#if`, a declaration at file scope)
/// is an error of its file, named with its line: the run ends as one whose source cannot
/// be read does, not by a signal.
#[test]
fn a_file_nested_too_deep_for_its_reader_is_an_error() {
    let n = LEVELS;
    let functions = "unsigned f(unsigned x) { return x; }\nunsigned g(unsigned x) { return x + 1; }\n";
    let shapes = [
        ("if", format!("\n#if {}1{}\n#endif\n", "(".repeat(n), ")".repeat(n))),
        ("if-not", format!("\n#if {}1\n#endif\n", "!".repeat(n))),
        (
            "array",
            format!("\nint a{}1{};\n", "[sizeof(int".repeat(n), ")]".repeat(n)),
        ),
        (
            "structure",
            format!(
                "\n{} int x; {} s;\n",
                "struct { ".repeat(n),
                "} m; ".repeat(n - 1) + "}"
            ),
        ),
    ];
    for (shape, declaration) in shapes {
        let dir = dir(&format!("nested-{shape}"));
        let out = ended(&mut two_functions(&dir, &format!("{functions}{declaration}")), 2);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(&format!("two.c:4: {NESTED}")), "{shape}: {err}");
        assert!(results(&out).is_empty(), "{shape}");
    }
}

/// Nesting that the stack holds is read as before: the limit is the stack's, and a few
/// thousand levels are far under it.
#[test]
fn nesting_that_the_stack_holds_is_read() {
    let n = 2_000;
    let dir = dir("nested-held");
    let source = format!(
        "unsigned g(unsigned x) {{ return x + 1; }}\n\
         #if {}1{}\n\
         unsigned f(unsigned x) {{ {} x += 0; {} return {}x{}; }}\n\
         #endif\n",
        "(".repeat(n),
        ")".repeat(n),
        "{".repeat(n),
        "}".repeat(n),
        "(".repeat(n),
        ")".repeat(n)
    );
    let by = results(&ended(&mut two_functions(&dir, &source), 0));
    assert_eq!(by["f"].0, "PROVED", "{by:?}");
    assert_eq!(by["g"].0, "PROVED", "{by:?}");
}

/// A chain of operators with no parentheses is not nested for the parser, which reads any
/// number of them, and is as deep as it is long for what goes through it afterwards.  One
/// too long for the usual stack of a worker (nothing sets a stack here) is given up like
/// any function too deep for its stack, and the function beside it is verified.  The
/// process ended there before: on the worker, and for the chain of members on the thread
/// of the run, before any function was verified.
#[test]
fn a_chain_too_long_for_the_usual_stack_is_given_up() {
    // (The lengths are for the frames of an optimised build, which is what the tests are
    // run with: more than a kilobyte a level for the walk that evaluates the chain, on a
    // stack of 32 MiB, and a few hundred bytes a level for what goes through the source on
    // the 64 MiB of the thread of the run.  Without optimisation a level is several times
    // that.)
    if cfg!(debug_assertions) {
        return;
    }
    let n = 40_000;
    let shapes = [
        // (An even number of them: the value is `x`.)
        ("operators", "unsigned x", format!("return x{};", " ^ 1".repeat(n))),
        ("commas", "unsigned x", format!("return ({}x);", "x, ".repeat(n))),
        ("members", "struct s *x", format!("return x{}->v;", "->n".repeat(n))),
    ];
    for (shape, parameter, body) in shapes {
        let dir = dir(&format!("chain-{shape}"));
        let source = format!(
            "struct s {{ struct s *n; unsigned v; }};\nunsigned g(unsigned x) {{ return x + 1; }}\n\
             unsigned f({parameter}) {{ {body} }}\n"
        );
        let out = ended(&mut two_functions(&dir, &source), 0);
        let by = results(&out);
        assert_eq!(by["g"].0, "PROVED", "{shape}: {by:?}");
        assert!(given_up(&by["f"]), "{shape}: {by:?}");
        assert!(
            by["f"].1.starts_with("stack limit: the 32 MiB stack of the thread "),
            "{shape}: {by:?}"
        );
    }
}

/// `walks.c` of the corpus, whose functions go deep each in the way of one walk.
fn walks() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/stack_budget/walks.c")
}

/// `walks.c` built for a Cortex-M3, as it is or with what every function computes changed
/// (`differs`), or None (the test skips) without the GNU ARM tools.
fn built(dir: &Path, differs: bool) -> Option<PathBuf> {
    let obj = dir.join(if differs { "differs.o" } else { "walks.o" });
    let mut cc = Command::new("arm-none-eabi-gcc");
    cc.args(["-mcpu=cortex-m3", "-mthumb", "-Os", "-ffreestanding", "-c"]);
    if differs {
        cc.arg("-DMUTANT");
    }
    toolchain::compile_or_skip(cc.arg(walks()).arg("-o").arg(&obj), "arm-none-eabi-gcc")?;
    Some(obj)
}

/// The functions of `walks.c`.
const WALKS: [&str; 8] = ["first", "down", "from", "nested", "cases", "all", "rounds", "last"];

/// The stacks the workers are given for `walks.c`: from one that holds none of its
/// functions, by steps, to one that holds them all.
const STACKS: [usize; 7] = [256 << 10, 384 << 10, 512 << 10, 768 << 10, 1 << 20, 2 << 20, 8 << 20];

/// `walks.c` against `obj` with a stack of `stack` bytes for each worker (None: the usual
/// one), merging only or as usual: the results, of a run that came to its end.
fn walked(obj: &Path, stack: Option<usize>, merge_only: bool) -> BTreeMap<String, (String, String)> {
    let mut cmd = cverif();
    cmd.args(["-j", "2"]).arg(obj).arg(walks());
    if merge_only {
        cmd.arg("--merge-only");
    }
    if let Some(bytes) = stack {
        cmd.env("CVERIF_TEST_WORKER_STACK", bytes.to_string());
    }
    let out = cmd.output().expect("run cverif");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "{cmd:?}: {:?}\n{err}",
        out.status
    );
    assert!(!err.contains("overflowed its stack"), "{cmd:?}:\n{err}");
    let by = results(&out);
    assert_eq!(by.keys().map(String::as_str).collect::<Vec<_>>(), {
        let mut all = WALKS.to_vec();
        all.sort_unstable();
        all
    });
    // (How the run ends is what its results say, a function given up being no difference.)
    let differs = by.values().any(|r| r.0 == "MISMATCH");
    assert_eq!(out.status.code(), Some(differs as i32), "{by:?}");
    by
}

/// What a result says went deep, where the stack was nearly used up for its function: the
/// first words of the walk.
fn walk((_, detail): &(String, String)) -> Option<String> {
    let said = detail.split_once("stack of the thread was nearly used up while ")?.1;
    Some(said.split(' ').take(4).collect::<Vec<_>>().join(" "))
}

/// Every function of `walks.c` is proved with the usual stack.  With a smaller one, each
/// is proved or its result says that the stack was nearly used up: the function given up
/// (`INCONCLUSIVE`), or what was found of it another way with that said after it.  No run
/// ends by a signal, at any size, and a stack that holds a function proves it.  Between
/// them the runs give functions up in more than one of the walks that look at the stack.
#[test]
fn each_walk_that_goes_deep_gives_its_function_up() {
    let dir = dir("walks");
    let Some(obj) = built(&dir, false) else { return };
    let mut walks = std::collections::BTreeSet::new();
    for merge_only in [false, true] {
        let whole = walked(&obj, None, merge_only);
        for name in WALKS {
            assert_eq!(whole[name].0, "PROVED", "{name}: {whole:?}");
        }
        let mut proved = Vec::new();
        for stack in STACKS {
            let by = walked(&obj, Some(stack), merge_only);
            for name in WALKS {
                let result = &by[name];
                if result.0 != "PROVED" {
                    assert!(result.1.contains(LIMIT), "{name} with {stack}: {result:?}");
                    assert!(
                        result.0 == "INCONCLUSIVE" || result.0 == "BOUNDED",
                        "{name} with {stack}: {result:?}"
                    );
                    assert!(
                        result.1.contains("a limit of this run, like the time limit"),
                        "{result:?}"
                    );
                    assert!(
                        result.1.contains(&format!("in bytes: more than {stack})")),
                        "{result:?}"
                    );
                }
                walks.extend(walk(result));
            }
            proved.push(WALKS.iter().filter(|name| by[**name].0 == "PROVED").count());
        }
        // The smallest does not hold them all, the largest does, and one between them
        // holds some: the functions given up there are beside functions proved.
        assert!(proved[0] < WALKS.len(), "{proved:?}");
        assert_eq!(proved[STACKS.len() - 1], WALKS.len(), "{proved:?}");
        assert!(proved.iter().any(|&n| n > 0 && n < WALKS.len()), "{proved:?}");
    }
    // (Which walk is the first to find the stack low depends on the machine code too, so
    // on the compiler: those that the source alone takes deep are the ones required.  With
    // GCC 16.2 the walks through the machine code and through the stores of a read are
    // among them as well.)
    for expected in ["evaluating the expressions and", "going through a value"] {
        assert!(walks.contains(expected), "{expected}: {walks:?}");
    }
}

/// The same with a binary in which every function differs from its source: with the usual
/// stack each is `MISMATCH`, and with a smaller one each is `MISMATCH` or says that the
/// stack was nearly used up, in a result that claims nothing.  None is proved, and none is
/// found equal within bounds without saying what was given up.
#[test]
fn no_walk_finds_a_function_that_differs_equal() {
    let dir = dir("walks-differ");
    let Some(obj) = built(&dir, true) else { return };
    for merge_only in [false, true] {
        let whole = walked(&obj, None, merge_only);
        for name in WALKS {
            assert_eq!(whole[name].0, "MISMATCH", "{name}: {whole:?}");
        }
        let mut refuted = Vec::new();
        for stack in STACKS {
            let by = walked(&obj, Some(stack), merge_only);
            for name in WALKS {
                let result = &by[name];
                if result.0 != "MISMATCH" {
                    assert!(given_up(result), "{name} with {stack}: {result:?}");
                }
            }
            refuted.push(WALKS.iter().filter(|name| by[**name].0 == "MISMATCH").count());
        }
        assert!(refuted[0] < WALKS.len(), "{refuted:?}");
        assert_eq!(refuted[STACKS.len() - 1], WALKS.len(), "{refuted:?}");
    }
}

/// The file of the corpus that ended the process with the stack this gives its workers
/// (`calls.c`: `thread 'cverif-worker-1' has overflowed its stack`, with no report) is
/// verified to its end, each function with a result: the same as with the usual stack, or
/// the function given up.
#[test]
fn a_file_that_ended_the_process_is_verified_to_its_end() {
    let dir = dir("calls");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/calls.c");
    let obj = dir.join("calls.o");
    let mut cc = Command::new("arm-none-eabi-gcc");
    cc.args(["-mcpu=cortex-m3", "-mthumb", "-O2", "-ffreestanding", "-c"]);
    if toolchain::compile_or_skip(cc.arg(&source).arg("-o").arg(&obj), "arm-none-eabi-gcc").is_none() {
        return;
    }
    let run = |stack: Option<&str>| {
        let mut cmd = cverif();
        cmd.args(["-j", "2", "--merge-only"]).arg(&obj).arg(&source);
        if let Some(bytes) = stack {
            cmd.env("CVERIF_TEST_WORKER_STACK", bytes);
        }
        results(&ended(&mut cmd, 0))
    };
    let whole = run(None);
    assert!(whole.len() > 10 && whole.values().all(|r| r.0 == "PROVED"), "{whole:?}");
    for stack in ["262144", "393216", "524288"] {
        let by = run(Some(stack));
        assert_eq!(by.len(), whole.len(), "{stack}");
        let mut given = 0;
        for (name, result) in &by {
            if result.0 != "PROVED" {
                assert!(given_up(result), "{name} with {stack}: {result:?}");
                given += 1;
            }
        }
        assert!(given > 0, "with {stack}: {by:?}");
    }
}
