//! A sweep of small functions over the integer types: each construct of a list (conversions,
//! arithmetic, bit-fields, switches, loops, structures by value, variable arguments, calls
//! through pointers, static locals, compound literals, variable-length arrays, goto, floating
//! point, two translation units) for each type, compiled correctly and verified.  Nothing
//! may be reported as a difference, and nothing may end in an internal error.
//!
//! By default three configurations and every third function; `CVERIF_SWEEP=full` runs them
//! all on GCC (Cortex-M0+ and M3, -Os and -O2) and on clang with the flags of three
//! production builds (-Os, -O2, -O0), and lists what was not proved.
//!
//! Needs `arm-none-eabi-gcc` and `arm-none-eabi-ld`; clang is used when it has the targets.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{Options, Status, verify};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Type name, and the type it is passed as through `...`.
const TYPES: &[(&str, &str)] = &[
    ("s8", "int"),
    ("u8", "int"),
    ("s16", "int"),
    ("u16", "int"),
    ("s32", "int"),
    ("u32", "unsigned"),
    ("s64", "s64"),
    ("u64", "u64"),
    ("bl", "int"),
    ("en", "int"),
    ("es", "int"),
];

const PREAMBLE: &str = "\
typedef signed char s8; typedef unsigned char u8; typedef short s16; typedef unsigned short u16;
typedef int s32; typedef unsigned u32; typedef long long s64; typedef unsigned long long u64;
typedef _Bool bl; typedef enum { E0, E1, E2 = 200 } en; typedef enum { N1 = -1, P0, P1 } es;
extern int ext_i(int); extern _Bool ext_bool(void); extern int ext_v(int, ...); extern void ext_p(void *);
";

/// Declarations per type, shared by the translation units.
const DECLS: &str = "\
struct bf_$T { $B a : 3; $B b : 5; unsigned c : 9; $T d : 1; };
struct sv_$T { $T a; u8 b; $T c; };
typedef $T (*fp_$T)($T);
extern $T g_$T; extern $T arr_$T[8]; extern struct bf_$T gbf_$T; extern fp_$T tabf_$T[4];
extern $T ext_$T($T); extern struct sv_$T ext_sv_$T(struct sv_$T); extern void ext_ps_$T(struct sv_$T *);
$T ar_$T($T a, $T b); struct sv_$T mk_$T($T x); $T sl_$T($T x);
";

/// One function each, for one type (`$T`, passed through `...` as `$P`) and a second (`$U`).
const FIRST: &[&str] = &[
    "$T g_$T; $T arr_$T[8]; struct bf_$T gbf_$T; fp_$T tabf_$T[4];\n$U cv_$T($T x) { return ($U)x; }",
    "$T ar_$T($T a, $T b) { return a * b + (a ^ b) - (a >> 1); }",
    "int cm_$T($T a, $U b) { return a < b ? 1 : a == b ? 2 : 3; }",
    "void st_$T($U x) { g_$T = x; }",
    "$U ld_$T(void) { return g_$T; }",
    "$T bfr_$T(void) { return gbf_$T.a + gbf_$T.b; }",
    "void bfw_$T($T x) { gbf_$T.b = x; gbf_$T.c += x; gbf_$T.d = x; }",
    "int sw_$T($T x) { switch (x) { case 0: return 5; case 1: return ext_i(3); case 7: return 9; case 100: return 1; default: return x == 3; } }",
    "$T lp_$T(const $T *p, unsigned n) { $T s = 0; for (unsigned i = 0; i < n; i++) s += p[i]; return s; }",
    "$T lpk_$T(void) { $T s = 0; for (int i = 0; i < 4; i++) s ^= arr_$T[i]; return s; }",
    "struct sv_$T mk_$T($T x) { struct sv_$T s = {x, 1, x}; return s; }",
    "$T us_$T(struct sv_$T s) { return s.a + s.c; }",
    "$T ps_$T($T x) { struct sv_$T s = {x, 2, x}; return ext_sv_$T(s).c; }",
    "int va_$T($T a, $U b) { return ext_v(2, a, b); }",
    "$T vs_$T(int n, ...) { __builtin_va_list ap; __builtin_va_start(ap, n); $T s = 0; while (n-- > 0) s += ($T)__builtin_va_arg(ap, $P); __builtin_va_end(ap); return s; }",
    "$T fpc_$T($T x, unsigned i) { return tabf_$T[i & 3](x); }",
    "$T fps_$T($T x, fp_$T f) { return f ? f(x) : x; }",
    "$T sl_$T($T x) { static $T acc; acc += x; return acc; }",
    "$T cl_$T($T x) { $T *p = ($T[]){x, 1, 0}; return p[ext_i(0) & 1]; }",
    "void cls_$T($T x) { ext_ps_$T(&(struct sv_$T){x, 2, x}); }",
    "$T vl_$T(unsigned n, $T x) { $T a[n ? n : 1]; a[0] = x; ext_p(a); return a[0]; }",
    "$T gt_$T($T x) { $T r = 0; again: r += x; if (ext_bool()) goto again; if (!r) goto out; r ^= 1; out: return r; }",
    "void mm_$T($T x) { *(volatile $T *)0x40000000 |= x; }",
    "void mc_$T(void) { *(volatile $T *)0x40000000 += ext_$T(1); }",
    "$T dv_$T($T a, $U b) { return b ? a / b : a % 3; }",
    "$T sh_$T($T a, unsigned n) { return a << (n & 3) | a >> (n & 1); }",
    "$T pi_$T(unsigned i) { return arr_$T[i & 7]++ + --arr_$T[(i + 1) & 7]; }",
    "int lg_$T($T a, $U b) { return (a && b) || (a ^ b) > 3; }",
    "float fl_$T($T x) { return x * 1.5f; }",
    "$T fi_$T(float f) { return ($T)f; }",
    "double db_$T($T x, double d) { return d + x; }",
    "$T tr_$T($T a, $U b) { $T r = a; r += b; r -= ext_$T(r); return r ? r : a; }",
    "void cp_$T($T *d, const $U *s) { for (int i = 0; i < 3; i++) d[i] = s[i]; }",
    "$T mn_$T($T a, $T b, $T c) { $T m = a < b ? a : b; return m < c ? m : c; }",
];

/// Functions of a second translation unit, using the first one's.
const SECOND: &[&str] = &[
    "$T x1_$T($T x) { return ar_$T(x, x) + 1; }",
    "$T x2_$T($T x) { return mk_$T(x).c + g_$T; }",
    "$T x3_$T(void) { tabf_$T[1] = sl_$T; return tabf_$T[1](1); }",
    "void x4_$T($U x) { arr_$T[2] = x; gbf_$T.a = x; }",
];

fn expand(tpl: &str, i: usize) -> String {
    let (t, p) = TYPES[i];
    // (A bit-field of a Boolean type has one bit.)
    let b = if t == "bl" { "u8" } else { t };
    let u = TYPES[(i * 5 + 3) % TYPES.len()].0;
    tpl.replace("$B", b).replace("$T", t).replace("$U", u).replace("$P", p)
}

/// The two translation units, with every `step`th function (all of them for 1).
fn sources(step: usize) -> [String; 2] {
    let mut out = [String::from(PREAMBLE), String::from(PREAMBLE)];
    for o in &mut out {
        for i in 0..TYPES.len() {
            o.push_str(&expand(DECLS, i));
        }
    }
    let mut n = 0;
    for (k, list) in [FIRST, SECOND].into_iter().enumerate() {
        for (j, tpl) in list.iter().enumerate() {
            for i in 0..TYPES.len() {
                n += 1;
                // (The objects the others use come with the first function of each type;
                // what was once reported as a difference is always there.)
                let always =
                    k == 0 && (j < 2 || ["mk_$T", "sl_$T", "fps_$T", " ps_$T"].iter().any(|n| tpl.contains(n)));
                if always || n % step == 0 {
                    writeln!(out[k], "{}", expand(tpl, i)).unwrap();
                }
            }
        }
    }
    out
}

struct Config {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const GCC: &str = "arm-none-eabi-gcc";
const M0: &[&str] = &["-mthumb", "-mcpu=cortex-m0plus"];
const M3: &[&str] = &["-mthumb", "-mcpu=cortex-m3"];
const CLANG_M0: &[&str] = &[
    "--target=armv6m-none-eabi",
    "-mcpu=cortex-m0plus",
    "-mthumb",
    "-fomit-frame-pointer",
    "-mno-unaligned-access",
    "-fropi",
    "-fno-jump-tables",
];
const CLANG_M3: &[&str] = &[
    "--target=armv7m-none-eabi",
    "-mcpu=cortex-m3",
    "-mthumb",
    "-fomit-frame-pointer",
    "-mno-unaligned-access",
    "-frwpi",
    "-fno-jump-tables",
];
const CLANG_M35: &[&str] = &[
    "--target=armv8m.main-none-eabi",
    "-mcpu=cortex-m35p+nodsp",
    "-msoft-float",
    "-mthumb",
    "-fomit-frame-pointer",
    "-mno-unaligned-access",
    "-frwpi",
    "-fno-jump-tables",
];

const CONFIGS: &[Config] = &[
    Config {
        name: "gcc-m0",
        cc: GCC,
        flags: M0,
    },
    Config {
        name: "clang-m0",
        cc: "clang",
        flags: CLANG_M0,
    },
    Config {
        name: "clang-m3",
        cc: "clang",
        flags: CLANG_M3,
    },
    Config {
        name: "gcc-m3",
        cc: GCC,
        flags: M3,
    },
    Config {
        name: "clang-m35",
        cc: "clang",
        flags: CLANG_M35,
    },
];

/// Compile the two units and link them into one relocatable object; None when the compiler
/// (or the linker) is not there or cannot build for the configuration (a failure of one that
/// can panics).
fn build(dir: &Path, cfg: &Config, opt: &str, srcs: &[PathBuf]) -> Option<Image> {
    let tag = format!("{}{opt}-{}", cfg.name, std::process::id());
    let mut objs = Vec::new();
    for (i, s) in srcs.iter().enumerate() {
        let o = dir.join(format!("{tag}-{i}.o"));
        toolchain::run_or_skip(
            Command::new(cfg.cc)
                .args(cfg.flags)
                .args([opt, "-std=gnu11", "-w", "-c"])
                .arg(s)
                .arg("-o")
                .arg(&o),
            cfg.name,
        )?;
        objs.push(o);
    }
    let all = dir.join(format!("{tag}.o"));
    let ok = toolchain::run_or_skip(
        Command::new("arm-none-eabi-ld")
            .arg("-r")
            .args(&objs)
            .arg("-o")
            .arg(&all),
        cfg.name,
    )
    .is_some();
    let image = ok.then(|| Image::from_elf(&minilib::read(&all)).expect("load ELF"));
    for o in objs.iter().chain([&all]) {
        let _ = std::fs::remove_file(o);
    }
    image
}

#[test]
fn correct_builds_are_never_a_difference() {
    let full = std::env::var("CVERIF_SWEEP").is_ok_and(|v| v == "full");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sweep");
    std::fs::create_dir_all(&dir).unwrap();
    let srcs: Vec<PathBuf> = (sources(if full { 1 } else { 3 }).iter().enumerate())
        .map(|(i, text)| {
            let p = dir.join(format!("sweep{i}-{}.c", std::process::id()));
            std::fs::write(&p, text).unwrap();
            p
        })
        .collect();
    let mut bad = Vec::new();
    let mut open: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut counts = (0, 0);
    let mut built = false;
    let configs = if full { CONFIGS } else { &CONFIGS[..3] };
    for cfg in configs {
        let levels: &[&str] = match (full, cfg.cc == GCC) {
            (false, _) => &["-Os"],
            (true, true) => &["-Os", "-O2"],
            (true, false) => &["-Os", "-O2", "-O0"],
        };
        for opt in levels {
            let Some(image) = build(&dir, cfg, opt, &srcs) else {
                eprintln!("skipping {} {opt}", cfg.name);
                continue;
            };
            built = true;
            let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(&image)).expect("parse C");
            let opts = {
                let mut built = Options::default();
                built.work_limit = 30_000;
                built.jobs = 2;
                built
            };
            let mut r = verify(&prog, &image, &opts);
            // (The results of the library routines linked in, see `support/minilib.rs`, are what
            // the results that rest on them name, in `modulo`.)
            r.funcs.retain(|f| f.library.is_none());
            for f in &r.funcs {
                counts.0 += 1;
                let detail = f.status.detail();
                if f.status == Status::Proved {
                    counts.1 += 1;
                } else if matches!(f.status, Status::Mismatch(_)) || detail.contains("internal error") {
                    bad.push(format!("{} {opt} {}: {:?}", cfg.name, f.name, f.status));
                } else {
                    let kind = format!("{:?}", f.status);
                    let kind = kind.split('(').next().unwrap().to_string();
                    let what: String = detail.chars().filter(|c| !c.is_ascii_digit()).take(70).collect();
                    (open.entry(format!("{kind}: {what}")).or_default()).push(format!("{} {opt} {}", cfg.name, f.name));
                }
            }
        }
    }
    if full {
        eprintln!("{} of {} proved", counts.1, counts.0);
        for (k, v) in &open {
            eprintln!("{:5} {k}   e.g. {}", v.len(), v[0]);
        }
        for b in &bad {
            eprintln!("BAD {b}");
        }
    }
    for s in &srcs {
        let _ = std::fs::remove_file(s);
    }
    assert!(
        bad.is_empty(),
        "{} wrong verdicts on correct builds:\n{}",
        bad.len(),
        bad.join("\n")
    );
    // Without a cross compiler nothing is built and there is nothing to check.
    assert!(!built || counts.0 > 0);
}
