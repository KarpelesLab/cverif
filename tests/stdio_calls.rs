//! Calls of the C library's output functions that the compilers replace by calls of simpler
//! ones (#187): `printf("text\n")` is compiled as `puts("text")`, `printf("x")` as
//! `putchar('x')`, `fprintf(f, "text")` and `fputs("text", f)` as `fwrite` of the characters.
//! The binary's call is the source's only where it writes the same characters to the same
//! stream, the value of the source's call is not used, and the function is the compiler's
//! built-in in the build: each of these has a binary here that breaks it, and is found.
//!
//! The binaries are objects built from one source and verified against another: no compiler
//! has to be coaxed into a wrong rewrite.  The tests skip themselves when a cross compiler is
//! not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::path::{Path, PathBuf};
use std::process::Command;

struct Tc {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const GCC: Tc = Tc {
    name: "gcc-m4-O2",
    cc: "arm-none-eabi-gcc",
    flags: &["-mcpu=cortex-m4", "-mthumb", "-O2"],
};

const TCS: &[Tc] = &[
    GCC,
    Tc {
        name: "gcc-m4-O0",
        cc: "arm-none-eabi-gcc",
        flags: &["-mcpu=cortex-m4", "-mthumb", "-O0"],
    },
    Tc {
        name: "gcc-m0-Os",
        cc: "arm-none-eabi-gcc",
        flags: &["-mcpu=cortex-m0plus", "-mthumb", "-Os"],
    },
    Tc {
        name: "gcc-m4f-O2",
        cc: "arm-none-eabi-gcc",
        flags: &[
            "-mcpu=cortex-m4",
            "-mthumb",
            "-mfloat-abi=hard",
            "-mfpu=fpv4-sp-d16",
            "-O2",
        ],
    },
    Tc {
        name: "clang-m3-O2",
        cc: "clang",
        flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb", "-O2"],
    },
    Tc {
        name: "clang-m0-Oz",
        cc: "clang",
        flags: &["--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-mthumb", "-Oz"],
    },
];

/// What `<stdio.h>` declares of the functions used (clang for a bare-metal target has no
/// headers of its own).
const DECLS: &str = "typedef struct file FILE;\n\
    int printf(const char *, ...); int fprintf(FILE *, const char *, ...);\n\
    int vprintf(const char *, __builtin_va_list);\n\
    int puts(const char *); int putchar(int); int fputs(const char *, FILE *);\n\
    int fputc(int, FILE *); unsigned fwrite(const void *, unsigned, unsigned, FILE *);\n";

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stdio_calls");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn write(name: &str, body: &str) -> PathBuf {
    let p = tmp(name);
    std::fs::write(&p, format!("{DECLS}{body}")).unwrap();
    p
}

/// Compile `src` with the toolchain and `extra`; None when the compiler is missing.
fn compile(tc: &Tc, src: &Path, tag: &str, extra: &[&str]) -> Option<PathBuf> {
    let stem = src.file_stem().unwrap().to_string_lossy();
    let obj = tmp(&format!("{stem}-{}-{tag}.o", tc.name));
    toolchain::compile_or_skip(
        Command::new(tc.cc)
            .args(tc.flags)
            .args(extra)
            .arg("-c")
            .arg(src)
            .arg("-o")
            .arg(&obj),
        tc.name,
    )?;
    Some(obj)
}

/// cverif's report of `obj` against `src`, with `args`.
fn report(obj: &Path, src: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .args(["-j", "2"])
        .args(args)
        .arg(obj)
        .arg(src)
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The line of the report for function `name`.
fn line<'a>(text: &'a str, name: &str) -> &'a str {
    text.lines()
        .find(|l| l.split_whitespace().nth(1) == Some(name))
        .unwrap_or_else(|| panic!("no result for {name}:\n{text}"))
}

fn options(tc: &Tc, extra: &str) -> String {
    format!("{} {extra}", tc.flags.join(" "))
}

/// Every call here is one GCC or clang replaces by another, or keeps: `rN` use the value of
/// the call and are kept, as are the formats the compilers leave alone.
const REWRITTEN: &str = r#"
void a1(void) { printf("hello world\n"); }
void a2(void) { printf("x"); }
void a4(void) { printf("no newline"); }
void a5(const char *s) { printf("%s\n", s); }
void a6(int c) { printf("%c", c); }
void a7(void) { printf("%s", "lit\n"); }
void a8(void) { printf("%s", "q"); }
void a9(void) { printf("100%%\n"); }
void a10(const char *s) { printf("%s", s); }
void a11(void) { printf("\n"); }
void a12(void) { printf("a\n\n"); }
void a13(void) { printf("%s\n", "lit"); }
void a14(void) { printf("%c", 'z'); }
void a15(void) { printf("%%"); }
void a16(int x) { if (x) printf("x set\n"); else printf("x clear\n"); }
int r1(void) { return printf("hello world\n"); }
int r2(void) { return printf("x"); }
int r3(int c) { return printf("%c", c); }
int r5(const char *s) { return printf("%s\n", s); }
void f1(FILE *f) { fprintf(f, "hello"); }
void f2(FILE *f) { fprintf(f, "x"); }
void f4(FILE *f, const char *s) { fprintf(f, "%s", s); }
void f5(FILE *f, int c) { fprintf(f, "%c", c); }
void f6(FILE *f) { fprintf(f, "hello\n"); }
void f7(FILE *f, const char *s) { fprintf(f, "%s\n", s); }
void f8(FILE *f) { fprintf(f, "50%%"); }
void f9(FILE *f) { fprintf(f, "%s", "lit"); }
int fr1(FILE *f) { return fprintf(f, "hello"); }
int fr4(FILE *f, const char *s) { return fprintf(f, "%s", s); }
void p1(void) { puts("hello"); }
void p2(void) { puts(""); }
void s1(FILE *f) { fputs("hello", f); }
void s2(FILE *f) { fputs("x", f); }
void s3(FILE *f, const char *s) { fputs(s, f); }
int sr1(FILE *f) { return fputs("hello", f); }
void v1(__builtin_va_list ap) { vprintf("hello\n", ap); }
void b1(void) { char b[4]; b[0] = 'o'; b[1] = 'k'; b[2] = 0; printf("%s\n", b); }
static const char msg[] = "const array\n";
void c1(void) { printf(msg); }
void c2(void) { printf("%s", msg); }
void c3(FILE *f) { fputs(msg, f); }
"#;

const FUNCTIONS: &[&str] = &[
    "a1", "a2", "a4", "a5", "a6", "a7", "a8", "a9", "a10", "a11", "a12", "a13", "a14", "a15", "a16", "r1", "r2", "r3",
    "r5", "f1", "f2", "f4", "f5", "f6", "f7", "f8", "f9", "fr1", "fr4", "p1", "p2", "s1", "s2", "s3", "sr1", "v1",
    "b1", "c1", "c2", "c3",
];

/// What the compilers make of the calls is proved, whichever calls each of them makes, where
/// the options of the build are known.
#[test]
fn rewritten_output_calls_are_proved() {
    let src = write("rewritten.c", REWRITTEN);
    for tc in TCS {
        let Some(obj) = compile(tc, &src, "plain", &[]) else {
            continue;
        };
        let text = report(&obj, &src, &["--options", &options(tc, "")]);
        for name in FUNCTIONS {
            let l = line(&text, name);
            assert!(l.starts_with("PROVED"), "{}: {l}\n{text}", tc.name);
        }
        // (The binary does call `puts` there: the result says what that rests on.)
        assert!(
            line(&text, "a1").contains("are the C library's (a hosted build)"),
            "{}: {text}",
            tc.name
        );
        // A call the compilers keep rests on nothing of the kind.
        assert!(!line(&text, "a4").contains("C library's"), "{}: {text}", tc.name);
        assert!(!line(&text, "r1").contains("C library's"), "{}: {text}", tc.name);
    }
}

/// Each function of the binary's source makes the call a compiler could make for another
/// source; `source` is that other source, and the two differ in what is written.
struct Mutant {
    name: &'static str,
    binary: &'static str,
    source: &'static str,
    /// Part of the reason given.
    why: &'static str,
}

const MUTANTS: &[Mutant] = &[
    Mutant {
        name: "wrong_string",
        binary: r#"void wrong_string(void) { puts("hello"); }"#,
        source: r#"void wrong_string(void) { printf("hullo\n"); }"#,
        why: "of another string",
    },
    Mutant {
        name: "longer_string",
        binary: r#"void longer_string(void) { puts("hello!"); }"#,
        source: r#"void longer_string(void) { printf("hello\n"); }"#,
        why: "of another string",
    },
    Mutant {
        name: "shorter_string",
        binary: r#"void shorter_string(void) { puts("hell"); }"#,
        source: r#"void shorter_string(void) { printf("hello\n"); }"#,
        why: "of another string",
    },
    Mutant {
        name: "no_newline",
        binary: r#"void no_newline(void) { puts("hello"); }"#,
        source: r#"void no_newline(void) { printf("hello"); }"#,
        why: "no new-line at the end",
    },
    Mutant {
        name: "extra_newline",
        binary: r#"void extra_newline(void) { puts("hello"); }"#,
        source: r#"void extra_newline(void) { printf("hello\n\n"); }"#,
        why: "of another string",
    },
    Mutant {
        name: "kept_newline",
        binary: r#"void kept_newline(void) { puts("hello\n"); }"#,
        source: r#"void kept_newline(void) { printf("hello\n"); }"#,
        why: "of another string",
    },
    Mutant {
        name: "conversion",
        binary: r#"void conversion(void) { puts("100%"); }"#,
        source: r#"void conversion(void) { printf("100%%\n"); }"#,
        why: "the compilers leave to it",
    },
    Mutant {
        name: "format_argument",
        binary: r#"void format_argument(int d) { (void)d; puts("%d"); }"#,
        source: r#"void format_argument(int d) { printf("%d\n", d); }"#,
        why: "the compilers leave to it",
    },
    Mutant {
        name: "other_pointer",
        binary: r#"void other_pointer(const char *s, const char *t) { (void)s; puts(t); }"#,
        source: r#"void other_pointer(const char *s, const char *t) { (void)t; printf("%s\n", s); }"#,
        why: "argument",
    },
    Mutant {
        name: "string_not_line",
        binary: r#"void string_not_line(const char *s) { puts(s); }"#,
        source: r#"void string_not_line(const char *s) { printf("%s", s); }"#,
        why: "writes something else",
    },
    Mutant {
        name: "wrong_char",
        binary: r#"void wrong_char(void) { putchar('y'); }"#,
        source: r#"void wrong_char(void) { printf("x"); }"#,
        why: "of another character",
    },
    Mutant {
        name: "two_chars",
        binary: r#"void two_chars(void) { putchar('x'); }"#,
        source: r#"void two_chars(void) { printf("xy"); }"#,
        why: "does not write one character",
    },
    Mutant {
        name: "other_char",
        binary: r#"void other_char(int c, int d) { (void)c; putchar(d); }"#,
        source: r#"void other_char(int c, int d) { (void)d; printf("%c", c); }"#,
        why: "argument",
    },
    Mutant {
        name: "used_value",
        binary: r#"int used_value(void) { puts("hello"); return 6; }"#,
        source: r#"int used_value(void) { return printf("hello\n"); }"#,
        why: "return value",
    },
    Mutant {
        name: "used_char",
        binary: r#"int used_char(void) { putchar('x'); return 1; }"#,
        source: r#"int used_char(void) { return printf("x"); }"#,
        why: "return value",
    },
    Mutant {
        name: "short_count",
        binary: r#"void short_count(FILE *f) { fwrite("hello", 1, 4, f); }"#,
        source: r#"void short_count(FILE *f) { fputs("hello", f); }"#,
        why: "of another number of characters",
    },
    Mutant {
        name: "wide_items",
        binary: r#"void wide_items(FILE *f) { fwrite("hello", 2, 5, f); }"#,
        source: r#"void wide_items(FILE *f) { fprintf(f, "hello"); }"#,
        why: "of another number of characters",
    },
    Mutant {
        name: "other_bytes",
        binary: r#"void other_bytes(FILE *f) { fwrite("hellp", 1, 5, f); }"#,
        source: r#"void other_bytes(FILE *f) { fputs("hello", f); }"#,
        why: "of other characters",
    },
    Mutant {
        name: "other_stream",
        binary: r#"void other_stream(FILE *f, FILE *g) { (void)f; fwrite("hello", 1, 5, g); }"#,
        source: r#"void other_stream(FILE *f, FILE *g) { (void)g; fputs("hello", f); }"#,
        why: "argument",
    },
    Mutant {
        name: "stream_of_string",
        binary: r#"void stream_of_string(FILE *f, FILE *g, const char *s) { (void)f; fputs(s, g); }"#,
        source: r#"void stream_of_string(FILE *f, FILE *g, const char *s) { (void)g; fprintf(f, "%s", s); }"#,
        why: "argument",
    },
    Mutant {
        name: "to_stdout",
        binary: r#"void to_stdout(FILE *f) { (void)f; puts("hello"); }"#,
        source: r#"void to_stdout(FILE *f) { fprintf(f, "hello\n"); }"#,
        why: "where the source is calling fprintf",
    },
    Mutant {
        name: "wrong_fputc",
        binary: r#"void wrong_fputc(FILE *f) { fputc('y', f); }"#,
        source: r#"void wrong_fputc(FILE *f) { fputs("x", f); }"#,
        why: "of another character",
    },
    Mutant {
        name: "other_array",
        binary: "static const char one[] = \"array one\";\nvoid other_array(void) { puts(one); }",
        source: "static const char two[] = \"array two\\n\";\nvoid other_array(void) { printf(two); }",
        why: "of another string",
    },
    Mutant {
        name: "line_of_puts",
        binary: r#"void line_of_puts(void) { putchar('\n'); }"#,
        source: r#"void line_of_puts(void) { puts("x"); }"#,
        why: "does not write one character",
    },
];

/// A binary whose call writes something else than the source's, or whose source uses the
/// value of the call, is a difference, with the options of a hosted build known.
#[test]
fn calls_that_write_something_else_are_differences() {
    let join = |pick: fn(&Mutant) -> &'static str| MUTANTS.iter().map(pick).collect::<Vec<_>>().join("\n");
    let binary = write("mutants_binary.c", &join(|m| m.binary));
    let source = write("mutants_source.c", &join(|m| m.source));
    for tc in [&TCS[0], &TCS[2], &TCS[4]] {
        // (Nothing to rewrite in the binary's source: `-fno-builtin` keeps its calls as written.)
        let Some(obj) = compile(tc, &binary, "mutants", &["-fno-builtin"]) else {
            continue;
        };
        let text = report(&obj, &source, &["--options", &options(tc, "")]);
        for m in MUTANTS {
            let l = line(&text, m.name);
            assert!(l.starts_with("MISMATCH"), "{} {}: {l}\n{text}", tc.name, m.name);
            assert!(l.contains(m.why), "{} {}: {l}", tc.name, m.name);
        }
        // The same binary is its own source's, call for call.
        let own = report(&obj, &binary, &["--options", &options(tc, "-fno-builtin")]);
        for m in MUTANTS {
            let l = line(&own, m.name);
            assert!(l.starts_with("PROVED"), "{} {}: {l}\n{own}", tc.name, m.name);
        }
    }
}

/// The rewrite is the compiler's only where the function is its built-in: a fact of the
/// build, taken from its options, refused where they say otherwise, and proved neither way
/// where nothing says.
#[test]
fn rewrites_follow_what_is_known_of_the_build() {
    let src = write(
        "facts.c",
        r#"
        void line(void) { printf("hello world\n"); }
        void chars(FILE *f) { fputs("hello", f); }
        void kept(const char *s) { printf("[%s]", s); }
        "#,
    );
    let tc = &GCC;
    // (`-g0`: the tests' compiles record their options otherwise, see `cc_cache`.)
    let Some(obj) = compile(tc, &src, "hosted", &["-g0"]) else {
        return;
    };
    let status = |text: &str, name: &str| line(text, name).split_whitespace().next().unwrap().to_string();
    // Options not known: neither a proof (a freestanding build's compiler makes no such
    // call) nor a difference (a hosted build's does).
    let unknown = report(&obj, &src, &[]);
    for name in ["line", "chars"] {
        let l = line(&unknown, name);
        assert!(l.starts_with("INCONCLUSIVE") && l.contains("not_sure"), "{l}");
        assert!(l.contains("-fhosted"), "{l}");
    }
    assert_eq!(status(&unknown, "kept"), "PROVED");
    assert!(!unknown.lines().any(|l| l.starts_with("MISMATCH")), "{unknown}");
    // A hosted build, as cverif is told or as the options say.
    for args in [
        vec!["-fhosted"],
        vec!["--options", "-mcpu=cortex-m4 -mthumb -O2"],
        vec!["--options", "-O2 -ffreestanding -fhosted"],
        vec!["--options", "-O2 -fno-builtin -fbuiltin"],
        vec!["--options", "-O2 -fno-builtin-strlen"],
    ] {
        let text = report(&obj, &src, &args);
        for name in ["line", "chars", "kept"] {
            assert_eq!(status(&text, name), "PROVED", "{args:?}: {text}");
        }
    }
    // A build whose compiler does not make the call: the binary is not that build's.
    for args in [
        vec!["-ffreestanding"],
        vec!["--options", "-O2 -ffreestanding"],
        vec!["--options", "-O2 -fno-builtin"],
        vec!["--options", "-O2 -fhosted -fno-builtin"],
    ] {
        let text = report(&obj, &src, &args);
        for name in ["line", "chars"] {
            let l = line(&text, name);
            assert!(
                l.starts_with("MISMATCH") && l.contains("not the compiler's built-in"),
                "{args:?}: {l}"
            );
        }
        assert_eq!(status(&text, "kept"), "PROVED", "{args:?}: {text}");
    }
    // One function turned off: its calls only.
    let text = report(&obj, &src, &["--options", "-O2 -fno-builtin-printf"]);
    assert_eq!(status(&text, "line"), "MISMATCH", "{text}");
    assert_eq!(status(&text, "chars"), "PROVED", "{text}");
    let text = report(&obj, &src, &["--options", "-O2 -fno-builtin-fputs"]);
    assert_eq!(status(&text, "line"), "PROVED", "{text}");
    assert_eq!(status(&text, "chars"), "MISMATCH", "{text}");
    // (The function called instead is not asked about: GCC calls `puts` for `printf` under
    // `-fno-builtin-puts` as well.)
    let text = report(&obj, &src, &["--options", "-O2 -fno-builtin-puts -fno-builtin-fwrite"]);
    assert_eq!(status(&text, "line"), "PROVED", "{text}");
    assert_eq!(status(&text, "chars"), "PROVED", "{text}");
    // The unit's own records say (GCC records its options with -g).
    let Some(recorded) = compile(tc, &src, "recorded", &["-g"]) else {
        return;
    };
    let text = report(&recorded, &src, &[]);
    for name in ["line", "chars", "kept"] {
        assert_eq!(status(&text, name), "PROVED", "{text}");
    }
    // A build that records that it is freestanding, whose binary calls `puts` all the same
    // (built from a source that does, and verified against the one that calls `printf`).
    for (n, flag) in ["-ffreestanding", "-fno-builtin", "-fno-builtin-printf"]
        .iter()
        .enumerate()
    {
        let name = format!("facts_line{n}.c");
        let unit = write(&name, r#"void line(void) { puts("hello world"); }"#);
        let Some(obj) = compile(tc, &unit, "recorded", &["-g", flag]) else {
            return;
        };
        write(&name, r#"void line(void) { printf("hello world\n"); }"#);
        let text = report(&obj, &unit, &[]);
        let l = line(&text, "line");
        assert!(
            l.starts_with("MISMATCH") && l.contains("not the compiler's built-in"),
            "{flag}: {l}\n{text}"
        );
        // And is that of a hosted build, for the same bytes.
        let Some(obj) = compile(tc, &unit, "hosted", &["-g"]) else {
            return;
        };
        assert_eq!(status(&report(&obj, &unit, &[]), "line"), "PROVED", "{flag}");
    }
}

/// A function of the program that is not the library's (internal linkage, or another type)
/// is not taken for it, whatever its name.
#[test]
fn only_the_librarys_function_is_rewritten() {
    let tc = &GCC;
    let binary = write(
        "own_binary.c",
        r#"
        void internal(void) { puts("hello"); }
        void typed(void) { puts("hello"); }
        "#,
    );
    let Some(obj) = compile(tc, &binary, "own", &["-fno-builtin"]) else {
        return;
    };
    for (name, declaration) in [
        ("internal", "static int printf(const char *f, ...);"),
        ("typed", "void *printf(const char *f, ...);"),
    ] {
        let source = tmp(&format!("own_{name}.c"));
        let text = format!("int puts(const char *);\n{declaration}\nvoid {name}(void) {{ printf(\"hello\\n\"); }}\n");
        std::fs::write(&source, text).unwrap();
        let text = report(&obj, &source, &["--options", &options(tc, ""), "--only", name]);
        let l = line(&text, name);
        assert!(!l.starts_with("PROVED"), "{name}: {l}\n{text}");
        assert!(
            l.contains("not declared as the C library's function"),
            "{name}: {l}\n{text}"
        );
    }
}

/// Calls that write nothing, which GCC (at every level) and clang (from `-O1`) delete where
/// their value is not used; `kN` are calls both keep.
const SILENT: &str = r#"
extern FILE *next(void);
extern int g;
extern volatile int vol;
void e1(void) { printf(""); }
void e2(FILE *f) { fprintf(f, ""); }
void e3(FILE *f) { fputs("", f); }
void e4(void) { fprintf(next(), ""); }
void e5(void) { fputs("", next()); }
void e6(void) { printf("%s", ""); }
void e7(FILE *f) { fprintf(f, "%s", ""); }
int e8(int *p) { int a = *p; printf(""); return a + *p; }
int e9(void) { int a = g; printf(""); return a + g; }
static const char none[] = "";
void e10(void) { printf(none); }
void m1(void) { printf(""); puts("abc"); }
void m2(FILE *f) { fprintf(f, "%s", ""); fputs("abc", f); }
void m3(void) { printf(""); vol = 1; printf(""); vol = 2; }
void m4(void) { printf(""); printf("x"); printf(""); }
void m5(FILE *f) { fputs("", f); fputs("abc", f); fputs("", f); fputs("x", f); }
void m6(const char *s) { printf("%s", ""); printf("%s", s); printf(""); printf("[%s]", s); }
int k1(FILE *f) { return fprintf(f, ""); }
int k2(FILE *f) { return fputs("", f); }
void v1(int n, ...) { __builtin_va_list ap; __builtin_va_start(ap, n); vprintf("", ap); __builtin_va_end(ap); }
void v2(int n, ...) { __builtin_va_list ap; __builtin_va_start(ap, n); vprintf("hello\n", ap); __builtin_va_end(ap); }
void v3(const char *f, ...) { __builtin_va_list ap; __builtin_va_start(ap, f); vprintf(f, ap); __builtin_va_end(ap); }
void v4(int n, ...) { __builtin_va_list ap; __builtin_va_start(ap, n); vprintf("x", ap); __builtin_va_end(ap); }
"#;

const SILENT_FUNCTIONS: &[&str] = &[
    "e1", "e2", "e3", "e4", "e5", "e6", "e7", "e8", "e9", "e10", "m1", "m2", "m3", "m4", "m5", "m6", "k1", "k2", "v1",
    "v2", "v3", "v4",
];

/// A call that writes nothing is one the binary may leave out, where the options of a hosted
/// build are known: whichever of them each compiler deletes, at each level, is proved, with
/// what that rests on.  So is `vprintf` of a list made in the function, where GCC calls
/// `puts` and passes no list.
#[test]
fn calls_that_write_nothing_may_be_left_out() {
    let src = write("silent.c", SILENT);
    for tc in TCS {
        let Some(obj) = compile(tc, &src, "plain", &[]) else {
            continue;
        };
        let text = report(&obj, &src, &["--options", &options(tc, "")]);
        for name in SILENT_FUNCTIONS {
            let l = line(&text, name);
            assert!(l.starts_with("PROVED"), "{}: {l}\n{text}", tc.name);
        }
        assert!(
            line(&text, "e1").contains("are the C library's (a hosted build)"),
            "{}: {text}",
            tc.name
        );
        assert!(!line(&text, "v3").contains("C library's"), "{}: {text}", tc.name);
    }
}

/// Binaries that make no call (or another), against sources whose call writes something, has
/// an argument with an effect, or has a value that is used.
const SILENT_MUTANTS: &[Mutant] = &[
    Mutant {
        name: "not_empty",
        binary: r#"void not_empty(void) { }"#,
        source: r#"void not_empty(void) { printf("x"); }"#,
        why: "without calling printf",
    },
    Mutant {
        name: "a_space",
        binary: r#"void a_space(FILE *f) { (void)f; }"#,
        source: r#"void a_space(FILE *f) { fputs(" ", f); }"#,
        why: "without calling fputs",
    },
    Mutant {
        name: "string_not_empty",
        binary: r#"void string_not_empty(void) { }"#,
        source: r#"void string_not_empty(void) { printf("%s", "x"); }"#,
        why: "without calling printf",
    },
    Mutant {
        name: "unknown_string",
        binary: r#"void unknown_string(const char *s) { (void)s; }"#,
        source: r#"void unknown_string(const char *s) { printf("%s", s); }"#,
        why: "without calling printf",
    },
    Mutant {
        name: "unknown_format",
        binary: r#"void unknown_format(const char *s) { (void)s; }"#,
        source: r#"void unknown_format(const char *s) { printf(s); }"#,
        why: "without calling printf",
    },
    Mutant {
        name: "other_conversion",
        binary: r#"void other_conversion(void) { }"#,
        source: r#"void other_conversion(void) { printf("%c", 0); }"#,
        why: "without calling printf",
    },
    Mutant {
        name: "extra_argument",
        binary: r#"void extra_argument(FILE *f) { (void)f; }"#,
        source: r#"void extra_argument(FILE *f) { fprintf(f, "%s%s", "", ""); }"#,
        why: "without calling fprintf",
    },
    Mutant {
        name: "line_of_nothing",
        binary: r#"void line_of_nothing(void) { }"#,
        source: r#"void line_of_nothing(void) { puts(""); }"#,
        why: "without calling puts",
    },
    Mutant {
        name: "stream_effect",
        binary: r#"void stream_effect(void) { }"#,
        source: r#"void stream_effect(void) { fprintf(next(), ""); }"#,
        why: "without calling next",
    },
    Mutant {
        name: "stream_effect_fputs",
        binary: r#"void stream_effect_fputs(void) { }"#,
        source: r#"void stream_effect_fputs(void) { fputs("", next()); }"#,
        why: "without calling next",
    },
    Mutant {
        name: "used_nothing",
        binary: r#"int used_nothing(void) { return 0; }"#,
        source: r#"int used_nothing(void) { return printf(""); }"#,
        why: "return value",
    },
    Mutant {
        name: "another_call",
        binary: r#"void another_call(void) { puts("abd"); }"#,
        source: r#"void another_call(void) { printf(""); puts("abc"); }"#,
        why: "argument",
    },
    Mutant {
        name: "list_of_another",
        binary: r#"void list_of_another(int n, ...) { (void)n; puts("hello"); }"#,
        source: r#"void list_of_another(int n, ...) { __builtin_va_list ap; __builtin_va_start(ap, n); vprintf("hullo\n", ap); __builtin_va_end(ap); }"#,
        why: "of another string",
    },
    Mutant {
        name: "list_converted",
        binary: r#"void list_converted(int n, ...) { (void)n; puts("%d"); }"#,
        source: r#"void list_converted(int n, ...) { __builtin_va_list ap; __builtin_va_start(ap, n); vprintf("%d\n", ap); __builtin_va_end(ap); }"#,
        why: "conversions",
    },
];

/// A binary without the call is the source's only where the source's call writes nothing,
/// evaluates nothing else and its value is not used.
#[test]
fn calls_left_out_that_do_something_are_differences() {
    let join = |pick: fn(&Mutant) -> &'static str| {
        let all = SILENT_MUTANTS.iter().map(pick).collect::<Vec<_>>().join("\n");
        format!("extern FILE *next(void);\n{all}")
    };
    let binary = write("silent_binary.c", &join(|m| m.binary));
    let source = write("silent_source.c", &join(|m| m.source));
    for tc in [&TCS[0], &TCS[2], &TCS[4]] {
        let Some(obj) = compile(tc, &binary, "mutants", &["-fno-builtin"]) else {
            continue;
        };
        let text = report(&obj, &source, &["--options", &options(tc, "")]);
        for m in SILENT_MUTANTS {
            let l = line(&text, m.name);
            assert!(l.starts_with("MISMATCH"), "{} {}: {l}\n{text}", tc.name, m.name);
            assert!(l.contains(m.why), "{} {}: {l}", tc.name, m.name);
        }
    }
}

/// A call that writes nothing is deleted only by a compiler for which the function is a
/// built-in: a fact of the build, as for the calls it replaces.
#[test]
fn calls_left_out_follow_what_is_known_of_the_build() {
    let source = r#"
        void nothing(void) { printf(""); }
        void stream(FILE *f) { fputs("", f); }
        void list(int n, ...) { __builtin_va_list ap; __builtin_va_start(ap, n); vprintf("", ap); __builtin_va_end(ap); }
        "#;
    let src = write("silent_facts.c", source);
    let tc = &GCC;
    // (`-g0`: the tests' compiles record their options otherwise, see `cc_cache`.)
    let Some(obj) = compile(tc, &src, "hosted", &["-g0"]) else {
        return;
    };
    let status = |text: &str, name: &str| line(text, name).split_whitespace().next().unwrap().to_string();
    // Options not known: a freestanding build's compiler keeps the call.
    let unknown = report(&obj, &src, &[]);
    for name in ["nothing", "stream", "list"] {
        let l = line(&unknown, name);
        assert!(l.starts_with("INCONCLUSIVE") && l.contains("not_sure"), "{l}");
        assert!(l.contains("-fhosted"), "{l}");
    }
    for args in [vec!["-fhosted"], vec!["--options", "-mcpu=cortex-m4 -mthumb -O2"]] {
        let text = report(&obj, &src, &args);
        for name in ["nothing", "stream", "list"] {
            let l = line(&text, name);
            assert!(l.starts_with("PROVED"), "{args:?}: {l}");
            assert!(l.contains("are the C library's (a hosted build)"), "{args:?}: {l}");
        }
    }
    // A build whose compiler does not delete the call: the binary is not that build's.
    for args in [
        vec!["-ffreestanding"],
        vec!["--options", "-O2 -ffreestanding"],
        vec!["--options", "-O2 -fno-builtin"],
    ] {
        let text = report(&obj, &src, &args);
        for (name, called) in [("nothing", "printf"), ("stream", "fputs"), ("list", "vprintf")] {
            let l = line(&text, name);
            assert!(
                l.starts_with("MISMATCH") && l.contains(&format!("without calling {called}")),
                "{args:?}: {l}"
            );
        }
    }
    // One function turned off: its calls only.
    let text = report(&obj, &src, &["--options", "-O2 -fno-builtin-printf"]);
    assert_eq!(status(&text, "nothing"), "MISMATCH", "{text}");
    assert_eq!(status(&text, "stream"), "PROVED", "{text}");
    assert_eq!(status(&text, "list"), "PROVED", "{text}");
    // A freestanding build's own binary, which makes the calls, is its source's; and so is a
    // binary that makes them where nothing is known of the build (it is right both ways).
    let Some(kept) = compile(tc, &src, "freestanding", &["-g0", "-ffreestanding"]) else {
        return;
    };
    for args in [vec!["-ffreestanding"], vec![], vec!["-fhosted"]] {
        let text = report(&kept, &src, &args);
        for name in ["nothing", "stream", "list"] {
            assert_eq!(status(&text, name), "PROVED", "{args:?}: {text}");
        }
    }
    // A function of the name that is not the library's is called as written.
    let own = tmp("silent_own.c");
    std::fs::write(
        &own,
        "static int printf(const char *f, ...);\nvoid nothing(void) { printf(\"\"); }\n",
    )
    .unwrap();
    let text = report(&obj, &own, &["--options", &options(tc, ""), "--only", "nothing"]);
    assert!(!line(&text, "nothing").starts_with("PROVED"), "{text}");
}
