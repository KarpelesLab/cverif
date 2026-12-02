//! Optimisation-level identification against real GCC output.
//!
//! Each embedded program is compiled with `arm-none-eabi-gcc -mthumb -mcpu=cortex-m3`
//! at -O0, -O1, -O2, -O3, -Os and -Og, and `cverif::detect` is asked to recover the
//! level.  The test passes silently when the cross compiler is not installed.
//!
//! What is asserted (and why not more):
//! * -O0 is always identified exactly, and never reported for optimised code;
//! * for every level, the true level is among the top candidates: its confidence
//!   is at least `TIE` times the best one.  Several levels legitimately produce
//!   near-identical code (-O2/-O3 without transformable loops, -O1/-Og on
//!   straight-line code), so demanding a unique winner would be wrong;
//! * the assertions hold for the programs below, which contain loops, helpers,
//!   divisions by constants and switches.  Code without such structure carries
//!   less evidence; see the loop-free program, for which only -O0 is asserted.
//!
//! The weights were tuned against GCC 16.  With an older compiler (CI installs the
//! distribution's GCC 13) the tie rule is relaxed to "the true level is among the
//! three best candidates", because some fingerprints (function alignment, how far
//! the scheduler moves compares) may differ between GCC versions; the -O0 checks
//! stay strict.
//!
//! `cargo test --test detect -- --nocapture` prints the confusion matrix.

use cverif::detect::{OptLevel, detect, features};
use cverif::image::Image;
use std::path::PathBuf;
use std::process::Command;

/// The true level must score at least this fraction of the best candidate.
const TIE: f32 = 0.5;

const KERNELS: &str = r#"
extern int ext(int);
extern int tab[64];
static int helper(int a, int b) { return a * 3 + b; }
static int once(int a) { int s = 0; for (int i = 0; i < a; i++) s += ext(i); return s; }
int sum(const int *p, int n) { int s = 0; for (int i = 0; i < n; i++) s += p[i]; return s; }
void fill(int *p, int n, int v) { for (int i = 0; i < n; i++) p[i] = v; }
void copy(char *d, const char *s, unsigned n) { for (unsigned i = 0; i < n; i++) d[i] = s[i]; }
unsigned div10(unsigned a) { return a / 10; }
int sdiv7(int a) { return a / 7; }
unsigned mod10(unsigned a) { return a % 10; }
int sw(int x) {
    switch (x) { case 0: return 11; case 1: return 22; case 2: return 37; case 3: return 41;
                 case 4: return 5; case 5: return 77; default: return -1; }
}
int use(int a, int b) { return helper(a, b) + helper(b, a) + once(a); }
int fact(int n) { return n <= 1 ? 1 : n * fact(n - 1); }
long long mul64(long long a, long long b) { return a * b + 1; }
int nested(int n) { int s = 0; for (int i = 0; i < n; i++) for (int j = 0; j < 8; j++) s += tab[j] * i; return s; }
struct S { int a; short b; char c; int d[4]; };
int st(struct S *s) { return s->a + s->b + s->c + s->d[2]; }
int clampi(int x) { if (x < 0) return 0; if (x > 255) return 255; return x; }
"#;

const STRINGS: &str = r#"
typedef unsigned char u8;
typedef unsigned int u32;
extern void emit(int);
u32 length(const char *s) { u32 n = 0; while (s[n]) n++; return n; }
int compare(const u8 *a, const u8 *b, u32 n) {
    for (u32 i = 0; i < n; i++) { if (a[i] != b[i]) return a[i] < b[i] ? -1 : 1; }
    return 0;
}
u32 checksum(const u8 *p, u32 n) {
    u32 a = 1, b = 0;
    for (u32 i = 0; i < n; i++) { a = (a + p[i]) % 65521; b = (b + a) % 65521; }
    return (b << 16) | a;
}
void reverse(u8 *p, u32 n) {
    for (u32 i = 0, j = n; i + 1 < j; i++) { j--; u8 t = p[i]; p[i] = p[j]; p[j] = t; }
}
int to_decimal(char *out, u32 v) {
    char tmp[12]; int n = 0, k = 0;
    do { tmp[n++] = '0' + v % 10; v /= 10; } while (v);
    while (n) out[k++] = tmp[--n];
    out[k] = 0;
    return k;
}
void scale(short *dst, const short *src, int n, int num) {
    for (int i = 0; i < n; i++) dst[i] = (short)(src[i] * num / 100);
}
int count_bits(u32 x) { int n = 0; while (x) { n += x & 1; x >>= 1; } return n; }
void report(const int *v, int n) { for (int i = 0; i < n; i++) if (v[i] > 0) emit(v[i]); }
int classify(int c) {
    switch (c) { case ' ': case '\t': return 1; case '\n': return 2; case '0': return 3;
                 case 'a': return 4; case 'z': return 5; default: return c > 127 ? 6 : 0; }
}
"#;

const STATE: &str = r#"
enum state { IDLE, HEADER, BODY, TRAILER, DONE, FAIL };
struct parser { enum state st; unsigned len, pos, sum; unsigned char buf[32]; };
extern unsigned read_reg(unsigned);
extern void write_reg(unsigned, unsigned);
static unsigned mix(unsigned h, unsigned v) { h ^= v; h *= 16777619u; return h ^ (h >> 13); }
void init(struct parser *p) { p->st = IDLE; p->len = p->pos = p->sum = 0; for (int i = 0; i < 32; i++) p->buf[i] = 0; }
int feed(struct parser *p, unsigned char c) {
    switch (p->st) {
    case IDLE: if (c == 0x7e) p->st = HEADER; break;
    case HEADER: if (c > 32) p->st = FAIL; else { p->len = c; p->pos = 0; p->st = c ? BODY : TRAILER; } break;
    case BODY: p->buf[p->pos++] = c; p->sum = mix(p->sum, c); if (p->pos == p->len) p->st = TRAILER; break;
    case TRAILER: p->st = ((p->sum & 0xff) == c) ? DONE : FAIL; break;
    default: break;
    }
    return p->st == DONE;
}
unsigned hash(const unsigned char *d, unsigned n) { unsigned h = 2166136261u; for (unsigned i = 0; i < n; i++) h = mix(h, d[i]); return h; }
void poll(unsigned base, unsigned count) {
    for (unsigned i = 0; i < count; i++) { unsigned v = read_reg(base + 4 * i); if (v & 1) write_reg(base + 4 * i, v / 3); }
}
int average(const int *v, int n) { long long s = 0; for (int i = 0; i < n; i++) s += v[i]; return n ? (int)(s / n) : 0; }
void matmul(int *c, const int *a, const int *b) {
    for (int i = 0; i < 4; i++) for (int j = 0; j < 4; j++) { int s = 0; for (int k = 0; k < 4; k++) s += a[i * 4 + k] * b[k * 4 + j]; c[i * 4 + j] = s; }
}
unsigned gcd(unsigned a, unsigned b) { while (b) { unsigned t = a % b; a = b; b = t; } return a; }
"#;

/// Straight-line code: several levels produce (nearly) the same bytes, so only -O0 can be told apart.
const LOOP_FREE: &str = r#"
int add(int a, int b) { return a + b; }
int max(int a, int b) { return a > b ? a : b; }
unsigned bits(unsigned a, unsigned b) { return (a & b) | (a ^ ~b); }
int neg(int a) { return -a; }
unsigned field(unsigned x) { return (x >> 5) & 0x3f; }
int pick(int c, int a, int b) { if (c) return a + 1; return b - 1; }
"#;

const LEVELS: [(&str, OptLevel); 6] = [
    ("-O0", OptLevel::O0),
    ("-O1", OptLevel::O1),
    ("-O2", OptLevel::O2),
    ("-O3", OptLevel::O3),
    ("-Os", OptLevel::Os),
    ("-Og", OptLevel::Og),
];

fn have_gcc() -> bool {
    Command::new("arm-none-eabi-gcc")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Major version of the installed cross compiler.
fn gcc_major() -> u32 {
    let out = Command::new("arm-none-eabi-gcc").arg("-dumpversion").output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .split('.')
        .next()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn compile(name: &str, src: &str, flag: &str, extra: &[&str]) -> Image {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("detect");
    std::fs::create_dir_all(&dir).unwrap();
    let c = dir.join(format!("{name}.c"));
    std::fs::write(&c, src).unwrap();
    let o = dir.join(format!("{name}{flag}{}.o", extra.join("")));
    let out = Command::new("arm-none-eabi-gcc")
        .args(["-mthumb", "-mcpu=cortex-m3", "-std=gnu11", "-c", flag])
        .args(extra)
        .arg(&c)
        .arg("-o")
        .arg(&o)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "gcc failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Image::from_elf(&std::fs::read(&o).unwrap()).unwrap()
}

fn idx(l: OptLevel) -> usize {
    LEVELS.iter().position(|x| x.1 == l).unwrap()
}

#[test]
fn identifies_optimisation_level() {
    if !have_gcc() {
        return;
    }
    let verbose = std::env::var_os("DETECT_VERBOSE").is_some();
    let strict = gcc_major() >= 14;
    let programs = [("kernels", KERNELS), ("strings", STRINGS), ("state", STATE)];
    // confusion[true][best guess]
    let mut confusion = [[0u32; 6]; 6];
    let mut failures = Vec::new();
    for (name, src) in programs {
        for (flag, level) in LEVELS {
            let img = compile(name, src, flag, &[]);
            let r = detect(&img);
            let best = r.best().expect("candidates");
            confusion[idx(level)][idx(best)] += 1;
            let top = r.candidates[0].1;
            let own = r.candidates.iter().find(|c| c.0 == level).unwrap().1;
            if verbose {
                println!("--- {name} {flag}: {:?}", r.candidates);
                println!("    {:?}", features(&img));
                for e in &r.evidence {
                    println!("    {e}");
                }
            }
            if level == OptLevel::O0 && best != OptLevel::O0 {
                failures.push(format!("{name} {flag}: -O0 not identified (got {best})"));
            }
            if level != OptLevel::O0 && best == OptLevel::O0 {
                failures.push(format!("{name} {flag}: optimised code reported as -O0"));
            }
            let rank = r.candidates.iter().position(|c| c.0 == level).unwrap();
            if (strict && own < top * TIE) || (!strict && rank > 2) {
                failures.push(format!(
                    "{name} {flag}: true level scored {own:.2}, best is {best} at {top:.2}"
                ));
            }
            assert!(
                r.compiler.as_deref().is_some_and(|c| c.contains("GCC")),
                "compiler identification missing"
            );
        }
    }
    println!("confusion matrix (rows: true level, columns: best guess)");
    println!("      {}", LEVELS.map(|l| format!("{:>4}", l.0)).join(""));
    for (i, row) in confusion.iter().enumerate() {
        println!("{:>4}  {}", LEVELS[i].0, row.map(|n| format!("{n:>4}")).join(""));
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn loop_free_code_only_separates_o0() {
    if !have_gcc() {
        return;
    }
    for (flag, level) in LEVELS {
        let r = detect(&compile("loopfree", LOOP_FREE, flag, &[]));
        let best = r.best().expect("candidates");
        assert_eq!(
            best == OptLevel::O0,
            level == OptLevel::O0,
            "{flag}: got {:?}",
            r.candidates
        );
    }
}

#[test]
fn declared_flags_are_reported_but_not_trusted() {
    if !have_gcc() {
        return;
    }
    // Debug info records the command line; the structural guess must still be made independently.
    let img = compile("kernels_g", KERNELS, "-O0", &["-g"]);
    let r = detect(&img);
    assert!(
        r.declared.as_deref().is_some_and(|d| d.contains("GNU C")),
        "producer not found: {:?}",
        r.declared
    );
    assert_eq!(r.best(), Some(OptLevel::O0));
    let img = compile("kernels_g", KERNELS, "-Os", &["-g"]);
    let r = detect(&img);
    assert!(
        r.declared.as_deref().is_some_and(|d| d.contains("-Os")),
        "declared flags: {:?}",
        r.declared
    );
    assert!(r.evidence.iter().any(|e| e.contains("declares -Os")));
}

/// Development aid: `DETECT_FILES="a.o b.elf" cargo test --test detect inspect_files -- --ignored --nocapture`
/// prints the ranking (and, with DETECT_VERBOSE, the evidence) for arbitrary ELF files.
#[test]
#[ignore]
fn inspect_files() {
    let Some(files) = std::env::var_os("DETECT_FILES") else {
        return;
    };
    for p in files.to_string_lossy().split_whitespace() {
        let img = Image::from_elf(&std::fs::read(p).unwrap()).unwrap();
        let r = detect(&img);
        let c: Vec<String> = r
            .candidates
            .iter()
            .take(3)
            .map(|c| format!("{} {:.2}", c.0, c.1))
            .collect();
        println!("{p}: {}", c.join(", "));
        if std::env::var_os("DETECT_VERBOSE").is_some() {
            for e in &r.evidence {
                println!("    {e}");
            }
        }
    }
}
