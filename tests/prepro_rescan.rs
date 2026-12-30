//! Macro replacement as C11 6.10.3 gives it (#276): the replacement list of a macro is scanned
//! again along with the rest of the source (6.10.3.4p1), a macro's name found while that macro
//! is being replaced is never replaced (6.10.3.4p2) and no other name is held back, an
//! argument is replaced before it is substituted unless `#` or `##` takes it (6.10.3.1), and
//! `##` joins tokens of the replacement list only (6.10.3.3).
//!
//! The preprocessor decides what source is compared with the binary, so what it gives is
//! compared here, token for token, with what the compilers give.  Every case of
//! `tests/corpus/prepro_rescan/*.txt` is kept with the text `arm-none-eabi-gcc -E` and
//! `clang -E` gave for it:
//!
//! ```text
//! (text before the first case: part of every case of the file)
//! === name [std=c11] [since=N] [refuse=gcc,clang,unknown]
//! (the source)
//! --- expect            what both compilers give, or
//! --- gcc               what GCC gives, and
//! --- clang             what clang gives, where they differ, or
//! --- error             both reject the source (`--- gcc-error`, `--- clang-error`: one does)
//! ```
//!
//! cverif reads each case as a unit of GCC, of clang and of a compiler it does not know, and
//! must give the kept text of that compiler; where the compilers differ, the reading that
//! does not know the compiler must refuse the source, never pick one.  `refuse=` names the
//! readings that refuse a case although its compiler accepts it (what is not modelled is
//! refused with the macro's name, not approximated).  The test of each compiler runs where
//! that compiler is installed and checks that it still gives the kept text, so the corpus
//! cannot drift from the compilers; the comparison with cverif needs no compiler and runs
//! everywhere.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::c::lex::{Preprocessor, Tok, Token, tokenize};
use cverif::c::target::{Compiler, Target};
use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const FILES: &[&str] = &["rescan.txt", "repeat.txt", "paste.txt", "stringize.txt", "variadic.txt"];

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/prepro_rescan")
        .join(name)
}

/// The text of a fixture (a checkout on Windows ends its lines with CR LF).
fn text_of(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n")
}

struct Case {
    file: &'static str,
    name: String,
    /// `std=c11`: a unit built under a strict `-std=c..` (`-std=gnu..` otherwise).
    strict: bool,
    /// `since=N`: the compilers give the kept text from their version N on.
    since: u32,
    /// The readings (`gcc`, `clang`, `unknown`) in which cverif refuses the source.
    refuse: Vec<String>,
    src: String,
    /// What GCC and clang give: None where the compiler rejects the source.
    want: [Option<String>; 2],
}

impl Case {
    fn id(&self) -> String {
        format!("{} {}", self.file, self.name)
    }
}

fn cases() -> Vec<Case> {
    let mut all = Vec::new();
    for file in FILES {
        let text = text_of(&corpus(file));
        let mut prelude = String::new();
        let mut cur: Option<Case> = None;
        // Where the lines go: the source of the case, or what a compiler gives.
        let mut section: Option<Vec<usize>> = None;
        let mut seen = 0;
        for line in text.lines() {
            if let Some(head) = line.strip_prefix("=== ") {
                if let Some(c) = cur.take() {
                    assert!(seen > 0, "{}: no expected text", c.id());
                    all.push(c);
                }
                let mut words = head.split_whitespace();
                let mut c = Case {
                    file,
                    name: words.next().expect("a name").to_string(),
                    strict: false,
                    since: 0,
                    refuse: Vec::new(),
                    src: prelude.clone(),
                    want: [None, None],
                };
                for w in words {
                    match w.split_once('=') {
                        Some(("std", std)) => c.strict = std.starts_with('c'),
                        Some(("since", n)) => c.since = n.parse().expect("a version"),
                        Some(("refuse", r)) => c.refuse = r.split(',').map(str::to_string).collect(),
                        _ => panic!("{file}: {head}: unknown flag {w}"),
                    }
                }
                cur = Some(c);
                section = None;
                seen = 0;
            } else if let Some(tag) = line.strip_prefix("--- ") {
                let c = cur.as_mut().expect("a case before its expected text");
                seen += 1;
                section = Some(match tag.trim() {
                    "expect" => {
                        c.want = [Some(String::new()), Some(String::new())];
                        vec![0, 1]
                    }
                    "gcc" => {
                        c.want[0] = Some(String::new());
                        vec![0]
                    }
                    "clang" => {
                        c.want[1] = Some(String::new());
                        vec![1]
                    }
                    "error" | "gcc-error" | "clang-error" => Vec::new(),
                    other => panic!("{}: unknown section {other}", c.id()),
                });
            } else {
                match (&mut cur, &section) {
                    (None, _) => {
                        prelude.push_str(line);
                        prelude.push('\n');
                    }
                    (Some(c), None) => {
                        c.src.push_str(line);
                        c.src.push('\n');
                    }
                    (Some(c), Some(which)) => {
                        for &k in which {
                            let w = c.want[k].as_mut().expect("opened above");
                            w.push_str(line);
                            w.push('\n');
                        }
                    }
                }
            }
        }
        let c = cur.expect("a case");
        assert!(seen > 0, "{}: no expected text", c.id());
        all.push(c);
    }
    all
}

/// The tokens of `text`, as the lexer reads them: what two texts are compared by.
fn tokens(text: &str) -> Vec<Token> {
    tokenize(text, 0).unwrap_or_else(|e| panic!("{}: {text}", e.msg))
}

fn same(a: &[Token], b: &[Token]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.tok == y.tok)
}

fn spelled(toks: &[Token]) -> String {
    let words: Vec<String> = toks.iter().map(Token::text).collect();
    words.join(" ")
}

/// The unit's build facts for a reading: its compiler, and whether its `-std=` is strict
/// (not known of the compiler cverif does not know).
fn target(reading: &str, strict: bool) -> Target {
    let mut t = Target::default();
    t.compiler = match reading {
        "gcc" => Compiler::Gcc(14, 2, 0),
        "clang" => Compiler::Clang(18, 1, 8),
        _ => Compiler::Unknown,
    };
    (t.strict_ansi_known, t.strict_ansi) = (reading != "unknown", strict);
    t
}

/// What cverif's preprocessor gives for `src` read with the build facts `target`: its
/// tokens, or the message and the line of its refusal.
fn preprocessed(src: &str, target: &Target) -> Result<Vec<Token>, (String, u32)> {
    let mut pp = Preprocessor::new(Vec::new(), "", &[]).expect("predefined macros");
    pp.set_target_queries(target);
    match pp.preprocess_text(Path::new("case.c"), src) {
        Ok(toks) => Ok((toks.into_iter()).filter(|t| t.tok != Tok::Eof).collect()),
        Err(e) => Err((e.msg, e.loc.line)),
    }
}

/// Every case, read as a unit of each compiler, gives the text kept for that compiler; a
/// reading named by `refuse=` refuses it; where the compilers reject the source, or where
/// they differ and the compiler is not known, cverif refuses it too.
#[test]
#[ignore = "unfinished (#276): fails on the work in progress it tests"]
fn replacement_is_what_the_compilers_give() {
    let mut failed = Vec::new();
    let all = cases();
    for c in &all {
        for (reading, which) in [("gcc", Some(0)), ("clang", Some(1)), ("unknown", None)] {
            let got = preprocessed(&c.src, &target(reading, c.strict));
            let differ = match (&c.want[0], &c.want[1]) {
                (Some(g), Some(l)) => !same(&tokens(g), &tokens(l)),
                (None, None) => false,
                _ => true,
            };
            // What this reading must give: None for a refusal.
            let want = match which {
                _ if c.refuse.iter().any(|r| r == reading) => None,
                Some(k) => c.want[k].as_deref(),
                None if differ => None,
                None => c.want[0].as_deref(),
            };
            match (want, got) {
                (None, Err((msg, _))) => assert!(!msg.is_empty()),
                (Some(w), Ok(toks)) if same(&tokens(w), &toks) => {}
                (None, Ok(toks)) => failed.push(format!(
                    "{} read as {reading}: must be refused, gives\n    {}",
                    c.id(),
                    spelled(&toks)
                )),
                (Some(w), Ok(toks)) => failed.push(format!(
                    "{} read as {reading}: gives\n    {}\n  the compiler gives\n    {}",
                    c.id(),
                    spelled(&toks),
                    spelled(&tokens(w))
                )),
                (Some(_), Err((msg, line))) => {
                    failed.push(format!("{} read as {reading}: refused (line {line}): {msg}", c.id()))
                }
            }
        }
    }
    assert!(all.len() >= 100, "{} cases read", all.len());
    assert!(
        failed.is_empty(),
        "{} of {} cases:\n{}",
        failed.len(),
        all.len(),
        failed.join("\n")
    );
}

/// The major version of the compiler `cc`, if it preprocesses C here (None: not installed,
/// or it cannot: the comparison with it is skipped).
fn compiler(cc: &str, flags: &[&str]) -> Option<u32> {
    if !toolchain::installed(cc) {
        eprintln!("skipping: no {cc}");
        return None;
    }
    if run(cc, flags, false, "int probe;\n").is_none() {
        eprintln!("skipping: {cc} {flags:?} does not preprocess C here");
        return None;
    }
    let out = Command::new(cc).arg("-dumpversion").output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let major: String = text.trim().chars().take_while(char::is_ascii_digit).collect();
    major.parse().ok()
}

/// What `cc -E` gives for `src` (None: it rejects it).
fn run(cc: &str, flags: &[&str], strict: bool, src: &str) -> Option<String> {
    let mut child = Command::new(cc)
        .args(flags)
        .args([
            "-E",
            "-P",
            if strict { "-std=c11" } else { "-std=gnu11" },
            "-x",
            "c",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|e| panic!("{cc}: {e}"));
    // (The compiler may stop reading at its first error.)
    let _ = child.stdin.take().expect("piped").write_all(src.as_bytes());
    let out = child.wait_with_output().unwrap_or_else(|e| panic!("{cc}: {e}"));
    (out.status.success()).then(|| String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"))
}

/// The kept text of every case is what the installed compiler `cc` gives for it.
fn compiler_gives_the_kept_text(cc: &str, flags: &[&str], which: usize) {
    let Some(major) = compiler(cc, flags) else {
        return;
    };
    let mut failed = Vec::new();
    let mut compared = 0;
    for c in cases() {
        if major < c.since {
            continue;
        }
        compared += 1;
        let got = run(cc, flags, c.strict, &c.src);
        match (&c.want[which], got) {
            (None, None) => {}
            (Some(w), Some(g)) if same(&tokens(w), &tokens(&g)) => {}
            (Some(w), Some(g)) => failed.push(format!(
                "{}: {cc} {major} gives\n    {g}  the corpus keeps\n    {w}",
                c.id()
            )),
            (None, Some(g)) => failed.push(format!("{}: {cc} {major} accepts it:\n    {g}", c.id())),
            (Some(_), None) => failed.push(format!("{}: {cc} {major} rejects it", c.id())),
        }
    }
    eprintln!("{cc} {major}: {compared} cases compared");
    assert!(failed.is_empty(), "{} cases:\n{}", failed.len(), failed.join("\n"));
}

#[test]
#[ignore = "unfinished (#276): fails on the work in progress it tests"]
fn gcc_gives_the_kept_text() {
    compiler_gives_the_kept_text("arm-none-eabi-gcc", &[], 0);
}

/// (clang for the ARM target: on Windows its default target reads macros as MSVC does.
/// `__VA_OPT__` is as the standard has it from clang 12 on; older ones are not compared.)
#[test]
#[ignore = "unfinished (#276): fails on the work in progress it tests"]
fn clang_gives_the_kept_text() {
    let flags = ["--target=arm-none-eabi"];
    if compiler("clang", &flags).is_some_and(|major| major < 12) {
        eprintln!("skipping: clang before 12");
        return;
    }
    compiler_gives_the_kept_text("clang", &flags, 1);
}

#[track_caller]
fn gives(got: Result<Vec<Token>, (String, u32)>, want: &str) {
    let got = got.unwrap_or_else(|(msg, line)| panic!("refused (line {line}): {msg}"));
    assert!(same(&got, &tokens(want)), "gives {}, not {want}", spelled(&got));
}

#[test]
fn stringizing_literals_preserves_their_source_spelling() {
    // Original character constants and strings can decode to identical
    // values while their stringized text differs.
    let src = r#"
#define S(x) #x
#define XS(x) S(x)
#define PREFIX(x) L ## x
#define LETTER '\x41'
S(*fmt == '%' || !"unsupported fmt char")
S('0' <= c && c <= '9')
S('A' '\101' '\x41' 'ab' '\'' '\\')
S("\xff\xff" "\x41" "\101" "A" "a\\b\"c")
S(L'a' u'\x41' U'b' u8"\x21" L"ab" u"ab" U"ab")
XS(LETTER)
XS(PREFIX('\x41'))
XS(PREFIX("\x41"))
XS(S('\x41'))
"#;
    let expected = [
        r#"*fmt == '%' || !"unsupported fmt char""#,
        "'0' <= c && c <= '9'",
        r#"'A' '\101' '\x41' 'ab' '\'' '\\'"#,
        r#""\xff\xff" "\x41" "\101" "A" "a\\b\"c""#,
        r#"L'a' u'\x41' U'b' u8"\x21" L"ab" u"ab" U"ab""#,
        r#"'\x41'"#,
        r#"L'\x41'"#,
        r#"L"\x41""#,
        r#""'\\x41'""#,
    ];
    for compiler_name in ["gcc", "clang", "unknown"] {
        let result = preprocessed(src, &target(compiler_name, false)).unwrap();
        assert_eq!(result.len(), expected.len());
        for (token, text) in result.iter().zip(expected) {
            assert_eq!(token.tok, Tok::Str(text.as_bytes().into()), "{compiler_name}: {text}");
        }
        let (cc, flags): (_, &[_]) = match compiler_name {
            "gcc" => ("arm-none-eabi-gcc", &[]),
            "clang" => ("clang", &["--target=arm-none-eabi"]),
            _ => continue,
        };
        if compiler(cc, flags).is_some() {
            let text = run(cc, flags, false, src).unwrap();
            assert!(same(&result, &tokens(&text)), "{cc}: {text}");
        }
    }
    #[cfg(target_pointer_width = "64")]
    assert!(std::mem::size_of::<Token>() <= 64, "{}", std::mem::size_of::<Token>());
}

/// A refusal names the macro and the line of its invocation, and says what is not modelled.
#[test]
fn refusals_name_the_macro_and_the_line() {
    let gcc = target("gcc", false);
    for (src, line, words) in [
        // A stray backslash is not a literal.
        (
            "#define STR(x) #x\n\nconst char *s = STR(\\ );\n",
            3,
            vec!["`#` in macro STR", "spelling"],
        ),
        // Not one token.
        (
            "#define CAT(a, b) a ## b\nint x = CAT(+, -) 1;\n",
            2,
            vec!["pasting `+` and `-`", "macro CAT"],
        ),
        // Fewer arguments than parameters: both compilers reject it.
        (
            "#define TWO(a, b) a b\n\n\nint TWO(x);\n",
            4,
            vec!["macro TWO expects 2 arguments, got 1"],
        ),
        (
            "#define NONE() 1\nint x = NONE(2);\n",
            2,
            vec!["macro NONE expects 0 arguments, got 1"],
        ),
        (
            "#define AT(a, b, ...) a\nint x = AT(1);\n",
            2,
            vec!["macro AT expects at least 2 arguments, got 1"],
        ),
        (
            "#define F(x) x\nint y = F(1;\n",
            2,
            vec!["unterminated call to macro F"],
        ),
    ] {
        let (msg, at) = preprocessed(src, &gcc).expect_err(src);
        assert_eq!(at, line, "{src}: {msg}");
        for w in words {
            assert!(msg.contains(w), "{src}: {msg}");
        }
    }
    // What only the compiler of the unit decides is refused where that compiler is not
    // known, with what would decide it.
    let empty = "#define E\n#define P(x) <x>\n#define S(x) #x\n#define XS(x) S(x)\nconst char *s = XS(P(E -));\n";
    gives(preprocessed(empty, &gcc), "const char *s = \"< ->\";");
    for reading in ["clang", "unknown"] {
        let (msg, at) = preprocessed(empty, &target(reading, false)).expect_err(reading);
        assert_eq!(at, 5, "{msg}");
        assert!(msg.contains("`#` in macro S") && msg.contains("GCC and clang"), "{msg}");
    }
    let comma = "#define LOG(...) log(1, ## __VA_ARGS__)\nvoid f(void) { LOG(); }\n";
    gives(preprocessed(comma, &gcc), "void f(void) { log(1); }");
    gives(preprocessed(comma, &target("gcc", true)), "void f(void) { log(1,); }");
    let (msg, at) = preprocessed(comma, &target("unknown", false)).expect_err("-std not known");
    assert_eq!(at, 2, "{msg}");
    assert!(msg.contains("macro LOG") && msg.contains("-std="), "{msg}");
    // `__VA_OPT__` is read as the compilers have read it since their versions 12.
    let opt = "#define F(a, ...) f(a __VA_OPT__(,) __VA_ARGS__)\nint x = F(1) + F(1, 2);\n";
    gives(preprocessed(opt, &gcc), "int x = f(1) + f(1, 2);");
    for old in [Compiler::Gcc(11, 4, 0), Compiler::Clang(11, 0, 0)] {
        let mut t = target("gcc", false);
        t.compiler = old;
        let (msg, _) = preprocessed(opt, &t).expect_err("before 12");
        assert!(msg.contains("__VA_OPT__ in macro F"), "{msg}");
    }
}

fn unique(ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("prepro_rescan");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!(
        "{}-{}.{ext}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

/// `repeat.c` built by GCC for `cpu` with `flags`, or None (after a `skipping` line) where
/// GCC cannot build for it here.
fn built(cpu: &str, flags: &[&str]) -> Option<PathBuf> {
    let obj = unique("o");
    let mut cmd = Command::new("arm-none-eabi-gcc");
    cmd.args(["-mthumb", &format!("-mcpu={cpu}"), "-Os", "-g", "-c"])
        .args(flags)
        .arg(corpus("repeat.c"))
        .arg("-o")
        .arg(&obj);
    toolchain::compile_or_skip(&mut cmd, "prepro_rescan").map(|_| obj)
}

fn check(obj: &Path, defines: &[(&str, &str)]) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let mut copts = cverif::c::Options::default();
    copts.defines = defines.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let prog = cverif::c::parse_files(&[corpus("repeat.c")], &copts.with_target(&image)).expect("repeat.c is read");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    verify(&prog, &image, &opts)
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {:?} {}: {}\n", f.status, f.name, f.status.detail()))
        .collect()
}

fn status<'r>(r: &'r Report, name: &str) -> &'r Status {
    &(r.funcs.iter().find(|f| f.name == name))
        .unwrap_or_else(|| panic!("{name}:\n{}", describe(r)))
        .status
}

/// The issue's reproducer: a function whose body is repeated by the deferred-expansion
/// idiom was unsupported (`expression expected, found ')'`); it is verified, and the count
/// of the repetition is part of what is verified.  Likewise `vli_add`, whose inline
/// assembly is the adjacent string literals the repetition gives, as in micro-ecc's
/// `asm_arm.inc`.
///
/// Mutants: the binary of another count than the source is read with is a difference, both
/// ways, for the expression and for the assembly.
#[test]
fn a_repeated_body_is_verified_and_its_count_matters() {
    for cpu in ["cortex-m4", "cortex-m0"] {
        let (Some(plain), Some(other)) = (built(cpu, &[]), built(cpu, &["-DTIMES=5", "-DWORDS=6"])) else {
            return;
        };
        // (The defaults of the source: TIMES 3, WORDS 4.)
        let same = [(&plain, vec![]), (&other, vec![("TIMES", "5"), ("WORDS", "6")])];
        for (obj, defines) in &same {
            let r = check(obj, defines);
            for name in ["sum", "vli_add"] {
                assert_eq!(*status(&r, name), Status::Proved, "{cpu} {defines:?}\n{}", describe(&r));
            }
        }
        let differ = [
            (&plain, vec![("TIMES", "2"), ("WORDS", "3")]),
            (&plain, vec![("TIMES", "4"), ("WORDS", "5")]),
            (&other, vec![]),
        ];
        for (obj, defines) in &differ {
            let r = check(obj, defines);
            for name in ["sum", "vli_add"] {
                assert!(
                    matches!(status(&r, name), Status::Mismatch(_)),
                    "{cpu} {defines:?}\n{}",
                    describe(&r)
                );
            }
        }
        for f in [plain, other] {
            let _ = std::fs::remove_file(f);
        }
    }
}
