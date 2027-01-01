//! One name, several addresses.
//!
//! The image has the code of a function more than once, or the symbol table calls several
//! addresses by one name: within one function the source's `foo(); bar(); foo();` may be
//! `bl A; bl bar; bl B` in the binary.  Each call is compared with the call the source makes
//! whichever of the addresses it reaches, every address is verified against the source on
//! its own, and a caller rests on the copies its calls reach.
//!
//! The program is built from `build.c`, `fa.c`, `fb.c` (two functions `foo_a`, `foo_b`) and
//! verified against `app.c` (one function `foo`) as a raw image whose symbol table names
//! both addresses `foo`: no compiler has to be coaxed into duplicating anything.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Tc {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const TCS: &[Tc] = &[
    Tc {
        name: "gcc-m0p",
        cc: "arm-none-eabi-gcc",
        flags: &["-mcpu=cortex-m0plus", "-mthumb"],
    },
    Tc {
        name: "gcc-m3",
        cc: "arm-none-eabi-gcc",
        flags: &["-mcpu=cortex-m3", "-mthumb"],
    },
    Tc {
        name: "clang-m0p",
        cc: "clang",
        flags: &["--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-mthumb"],
    },
    Tc {
        name: "clang-m3",
        cc: "clang",
        flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb"],
    },
];

const BASE: u32 = 0x8000;

fn corpus(f: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/ambiguous")
        .join(f)
}

/// Runs a compile, a link or a binary utility: its output, or None (after a `skipping` line)
/// when the tool is absent or cannot build for the configuration; a failure of a tool that
/// can panics.
fn run(cmd: &mut Command) -> Option<Vec<u8>> {
    toolchain::run_or_skip(cmd, "the ambiguous-name tests").map(|o| o.stdout)
}

/// The raw image and its symbol table, in which `foo_a`/`foo_b` are both `foo` and
/// likewise `scale`, `vsum` and `cg`.  (Files are built under names of their own: tests run
/// in parallel.)
/// The raw image, its symbols, and the core (a raw image records none: `--cpu`).
type Built = (Vec<u8>, String, &'static str);

fn build(tc: &Tc, level: &str, mutant: u32) -> Option<Built> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ambiguous");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!(
        "{}{level}-m{mutant}-{}-{}",
        tc.name,
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let mut objs = Vec::new();
    for f in ["fa.c", "fb.c", "build.c", "bar.c"] {
        let o = dir.join(format!("{uniq}-{f}.o"));
        run(Command::new(tc.cc)
            .args(tc.flags)
            .args(["-ffreestanding", "-fno-inline", "-c", level])
            .arg(format!("-DMUTANT={mutant}"))
            .arg(corpus(f))
            .arg("-o")
            .arg(&o))?;
        objs.push(o);
    }
    let elf = dir.join(format!("{uniq}.elf"));
    run(Command::new("arm-none-eabi-ld")
        .args([
            "-Ttext=0x8000",
            "-Tdata=0x20000000",
            "-Tbss=0x20000100",
            "-e",
            "some_fn",
        ])
        .args(&objs)
        .arg("-o")
        .arg(&elf))?;
    let bin = dir.join(format!("{uniq}.bin"));
    run(Command::new("arm-none-eabi-objcopy")
        .args(["-O", "binary", "-j", ".text"])
        .arg(&elf)
        .arg(&bin))?;
    let nm = String::from_utf8(run(Command::new("arm-none-eabi-nm").arg("-S").arg(&elf))?).ok()?;
    let syms: String = nm
        .lines()
        .map(|l| {
            let mut l = l.to_string();
            for name in ["foo", "scale", "vsum", "cg"] {
                for copy in ["a", "b"] {
                    if let Some(rest) = l.strip_suffix(&format!(" {name}_{copy}")) {
                        l = format!("{rest} {name}");
                    }
                }
            }
            l + "\n"
        })
        .collect();
    let cpu = tc.flags.iter().find_map(|f| f.strip_prefix("-mcpu=")).expect("a core");
    Some((std::fs::read(&bin).ok()?, syms, cpu))
}

fn check(built: &Built, modular: bool, defs: &[&str]) -> Report {
    let mut image = cverif::inputs::load(&built.0, BASE, &[], std::slice::from_ref(&built.1), None).unwrap();
    image.profile = image.profile.declared(Some(built.2), None).expect("a known core");
    let mut copts = cverif::c::Options::for_image(&image);
    for d in defs {
        copts.defines.push((d.to_string(), "1".to_string()));
    }
    let prog = cverif::c::parse_files(&[corpus("app.c")], &copts).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.jobs = 2;
        built.work_limit = 30_000;
        built.modular = modular;
        built
    };
    // (The results of the library routines linked in, see `support/minilib.rs`, are what
    // the results that rest on them name, in `modulo`.)
    let mut r = verify(&prog, &image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

fn func<'a>(r: &'a Report, name: &str) -> &'a cverif::verify::FuncReport {
    r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} not verified"))
}

fn each(mutant: u32, mut f: impl FnMut(&str, &Built)) {
    let mut ran = 0;
    for tc in TCS {
        for level in ["-Os", "-O2"] {
            let Some(b) = build(tc, level, mutant) else {
                eprintln!("skipping: {} {level} cannot build", tc.name);
                continue;
            };
            ran += 1;
            f(&format!("{} {level} mutant {mutant}", tc.name), &b);
        }
    }
    if ran == 0 {
        eprintln!("skipping: no ARM toolchain");
    }
}

/// #165. Test the scheduler independently of the installed toolchains.
/// Four functions have two good copies each and a third candidate for
/// add1 is wrong. A short trial may leave candidates undecided.
#[test]
fn parallel_trials_preserve_bindings_verdicts_and_coverage() {
    use cverif::verify::{Preset, verify_with};

    let mut code = Vec::new();
    let mut symbols = String::new();
    let mut c = String::new();
    let mut rust = String::new();
    for n in 1..=4 {
        c.push_str(&format!("unsigned add{n}(unsigned x) {{ return x + {n}; }}\n"));
        rust.push_str(&format!(
            "#[unsafe(no_mangle)] pub fn add{n}(x:u32)->u32 {{ x.wrapping_add({n}) }}\n"
        ));
    }
    for n in (1..=4).chain(1..=4).chain([1]) {
        let addr = BASE + code.len() as u32;
        symbols.push_str(&format!("{addr:08x} 00000004 T add{n}\n"));
        let imm = if code.len() == 32 { 9 } else { n };
        code.extend([imm, 0x30, 0x70, 0x47]); // adds r0, #imm; bx lr
    }
    let image = cverif::image::Image::from_raw(&code, BASE, &symbols).unwrap();
    for prog in [
        cverif::c::parse_text("copies.c", &c, &Default::default()).unwrap(),
        cverif::rust::parse_text("copies.rs", &rust).unwrap(),
    ] {
        let compare = |mut opts: Options, preset: &Preset| {
            opts.jobs = 1;
            let serial = verify_with(&prog, &image, &opts, preset);
            opts.jobs = 4;
            let parallel = verify_with(&prog, &image, &opts, preset);
            assert_eq!(parallel.funcs.len(), serial.funcs.len());
            for (p, s) in parallel.funcs.iter().zip(&serial.funcs) {
                assert_eq!((&p.name, p.addr, &p.status), (&s.name, s.addr, &s.status));
                assert_eq!((p.paths, p.work), (s.paths, s.work));
            }
            assert_eq!(parallel.src_points, serial.src_points);
            assert_eq!(parallel.bin_ranges, serial.bin_ranges);
            assert_eq!(parallel.unmatched, serial.unmatched);
            serial
        };
        let mut preset = Preset::default();
        let full = compare(Options::default(), &preset);
        assert_eq!(full.funcs.len(), 8);
        assert!(
            full.funcs
                .iter()
                .all(|f| f.status == Status::Proved && f.addr < BASE + 32)
        );
        assert_eq!(full.bin, (32, 36));

        let mut limited = Options::default();
        limited.work_limit = 1;
        let short = compare(limited, &preset);
        assert!(short.funcs.iter().any(|f| matches!(f.status, Status::Bounded(_))));

        let mut expired = Options::default();
        expired.deadline = Some(std::time::Instant::now());
        let late = compare(expired, &preset);
        assert!(late.funcs.iter().any(|f| f.status.detail().contains("time limit")));

        let fid = prog.funcs.iter().position(|f| &*f.name == "add1").unwrap();
        preset.funcs.push((fid as u32, BASE + 16));
        let placed = compare(Options::default(), &preset);
        assert_eq!(func(&placed, "add1").addr, BASE + 16);
        assert!(!placed.funcs.iter().any(|f| f.addr == BASE));
    }
}

/// `foo(); bar(); foo();` against `bl A; bl bar; bl B`: each call is the source's call, both
/// addresses are verified, and each caller rests on the copies it reaches.
#[test]
fn each_call_site_reaches_its_own_copy() {
    each(0, |what, b| {
        for modular in [true, false] {
            let r = check(b, modular, &[]);
            let copies: Vec<&str> = (r.funcs.iter())
                .filter(|f| f.name.starts_with("foo @ "))
                .map(|f| f.name.as_str())
                .collect();
            assert_eq!(copies.len(), 1, "{what}: copies of foo {copies:?}");
            for name in [
                "foo", copies[0], "some_fn", "only_a", "only_b", "scaled", "scale", "through",
            ] {
                let f = func(&r, name);
                assert!(
                    matches!(f.status, Status::Proved),
                    "{what} modular={modular}: {name} is {:?}",
                    f.status
                );
                assert!(f.assumes.is_empty(), "{what}: {name} assumes {:?}", f.assumes);
            }
            if modular {
                // Both copies are behind some_fn; one each behind only_a and only_b.
                let rests = |n: &str| -> Vec<String> { func(&r, n).modulo.iter().map(|m| m.0.clone()).collect() };
                let mut both = rests("some_fn");
                both.sort();
                assert_eq!(both, ["foo", copies[0]], "{what}");
                let (a, b) = (rests("only_a"), rests("only_b"));
                assert_eq!(a.len(), 1, "{what}: only_a rests on {a:?}");
                assert_eq!(b.len(), 1, "{what}: only_b rests on {b:?}");
                assert_ne!(a, b, "{what}");
                assert!(func(&r, "some_fn").unconditional, "{what}");
            }
            // The code of both copies counts as proved.
            for f in r.funcs.iter().filter(|f| f.name.starts_with("foo")) {
                assert!(f.size > 0 && f.addr >= BASE, "{what}: {} at {:#x}", f.name, f.addr);
            }
        }
    });
}

/// The second call goes to an address that is not named `foo` and is not the same function.
#[test]
fn call_to_another_function_is_a_difference() {
    each(1, |what, b| {
        for modular in [true, false] {
            let r = check(b, modular, &[]);
            let s = &func(&r, "some_fn").status;
            assert!(
                matches!(s, Status::Mismatch(_)),
                "{what} modular={modular}: some_fn is {s:?}"
            );
            assert!(matches!(func(&r, "only_a").status, Status::Proved), "{what}");
        }
    });
}

/// One of the addresses named `foo` holds code that is not `foo`: exactly the callers that
/// reach it are affected.
#[test]
fn wrong_copy_taints_the_callers_that_reach_it() {
    each(2, |what, b| {
        for modular in [true, false] {
            let r = check(b, modular, &[]);
            for name in ["some_fn", "only_b", "through"] {
                let f = func(&r, name);
                let rests_on_bad = f.modulo.iter().any(|m| m.1 != "PROVED");
                assert!(
                    matches!(f.status, Status::Mismatch(_)) || (rests_on_bad && !f.unconditional),
                    "{what} modular={modular}: {name} is {:?} modulo {:?}",
                    f.status,
                    f.modulo
                );
            }
            let f = func(&r, "only_a");
            assert!(
                matches!(f.status, Status::Proved) && f.unconditional == modular || !modular,
                "{what}: only_a"
            );
            assert!(matches!(f.status, Status::Proved), "{what}: only_a is {:?}", f.status);
            // No address is reported as a proved copy of foo unless it is one.
            let proved = (r.funcs.iter())
                .filter(|f| f.name.starts_with("foo") && matches!(f.status, Status::Proved))
                .count();
            assert_eq!(proved, 1, "{what}");
        }
    });
}

/// Two addresses named `scale`, one of them a version that only fits callers passing 5: it
/// is no copy of `scale`, calls to it are followed, and a caller that reaches it with
/// another constant differs.
#[test]
fn specialised_code_under_the_name() {
    each(0, |what, b| {
        let r = check(b, true, &[]);
        assert!(matches!(func(&r, "scaled").status, Status::Proved), "{what}");
        assert!(!r.funcs.iter().any(|f| f.name.starts_with("scale @ ")), "{what}");
    });
    each(3, |what, b| {
        for modular in [true, false] {
            let r = check(b, modular, &[]);
            let s = &func(&r, "scaled").status;
            assert!(
                matches!(s, Status::Mismatch(_)),
                "{what} modular={modular}: scaled is {s:?}"
            );
        }
    });
}

/// The source's pointer to `foo` is one value; the binary's may be the address of either
/// copy.  Never proved equal, and not called a difference either.
#[test]
fn pointer_to_another_copy() {
    each(0, |what, b| {
        for defs in [&[][..], &["FOO_ELSEWHERE"][..]] {
            let r = check(b, true, defs);
            let (a, b) = (&func(&r, "get_a").status, &func(&r, "get_b").status);
            let n = [a, b].iter().filter(|s| matches!(s, Status::Proved)).count();
            let u = [a, b]
                .iter()
                .filter(|s| matches!(s, Status::Unsupported(w) if w.contains("several addresses")))
                .count();
            assert_eq!((n, u), (1, 1), "{what} {defs:?}: get_a {a:?}, get_b {b:?}");
        }
    });
}

/// `foo` is not defined in the source.  Two addresses under the name with the same
/// instructions are one function; with different instructions the names are all there is,
/// and every result that compares a call under the name says what it assumes.
#[test]
fn name_without_source() {
    each(0, |what, b| {
        let r = check(b, true, &["FOO_ELSEWHERE"]);
        for name in ["some_fn", "only_a", "only_b"] {
            let f = func(&r, name);
            assert!(matches!(f.status, Status::Proved), "{what}: {name} is {:?}", f.status);
            // (clang -O2 may align the two copies differently or pad them: then they are
            // not provably the same code and the assumption is named.)
            assert!(
                f.assumes.is_empty() || f.assumes.iter().any(|a| a.contains("addresses named foo")),
                "{what}: {name} assumes {:?}",
                f.assumes
            );
        }
    });
    each(2, |what, b| {
        let r = check(b, true, &["FOO_ELSEWHERE"]);
        for name in ["some_fn", "only_a", "only_b"] {
            let f = func(&r, name);
            assert!(
                f.assumes
                    .iter()
                    .any(|a| a == "the 2 addresses named foo are one function"),
                "{what}: {name} is {:?} assuming {:?}",
                f.status,
                f.assumes
            );
        }
        assert!(func(&r, "scaled").assumes.is_empty(), "{what}");
    });
}

/// Functions no short trial can decide (one that takes variable arguments, one the model
/// cannot read): every address under the name is verified in full on its own, calls to
/// them are compared as calls, and each caller rests on the verdicts of the addresses its
/// calls reach, which are not proofs here.
#[test]
fn undecided_copies_are_callees_like_any_other() {
    each(0, |what, b| {
        let r = check(b, true, &[]);
        for name in ["vsum", "cg"] {
            let copies: Vec<&cverif::verify::FuncReport> = (r.funcs.iter())
                .filter(|f| f.name == name || f.name.starts_with(&format!("{name} @ ")))
                .collect();
            assert_eq!(copies.len(), 2, "{what}: {name}");
            assert_ne!(copies[0].addr, copies[1].addr, "{what}: {name}");
            for c in &copies {
                assert!(
                    !matches!(c.status, Status::Mismatch(_)),
                    "{what}: {} is {:?}",
                    c.name,
                    c.status
                );
            }
        }
        assert!(matches!(func(&r, "cg").status, Status::Unsupported(_)), "{what}");
        for (caller, callee, n) in [("sums", "vsum", 2), ("sum_a", "vsum", 1), ("jumps", "cg", 2)] {
            let f = func(&r, caller);
            assert!(matches!(f.status, Status::Proved), "{what}: {caller} is {:?}", f.status);
            let on: Vec<&(String, String)> = f.modulo.iter().filter(|m| m.0.starts_with(callee)).collect();
            assert_eq!(on.len(), n, "{what}: {caller} rests on {:?}", f.modulo);
            assert!(
                on.iter().all(|m| m.1 != "PROVED"),
                "{what}: {caller} rests on {:?}",
                f.modulo
            );
            assert!(!f.unconditional, "{what}: {caller}");
        }
    });
}

/// Whatever clones the compiler makes of a private function for its callers: a correct build
/// has no difference, and a caller that passes another constant than the source is one.
#[test]
fn compiler_clones() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ambiguous");
    std::fs::create_dir_all(&dir).unwrap();
    let mut ran = 0;
    for tc in TCS {
        for level in ["-Os", "-O2", "-O3"] {
            for mutant in [0, 1] {
                let tmp = dir.join(format!("clones-{}{level}-{mutant}-{}.o", tc.name, std::process::id()));
                let built = run(Command::new(tc.cc)
                    .args(tc.flags)
                    .args(["-ffreestanding", "-c", level])
                    .arg(format!("-DMUTANT={mutant}"))
                    .arg(corpus("clones.c"))
                    .arg("-o")
                    .arg(&tmp));
                if built.is_none() {
                    eprintln!("skipping: {} {level} cannot build", tc.name);
                    continue;
                }
                ran += 1;
                let image = cverif::inputs::load(&minilib::read(&tmp), 0, &[], &[], None).unwrap();
                let copts = cverif::c::Options::for_image(&image);
                let prog = cverif::c::parse_files(&[corpus("clones.c")], &copts).expect("parse C");
                let opts = {
                    let mut built = Options::default();
                    built.jobs = 2;
                    built.work_limit = 30_000;
                    built
                };
                let mut r = verify(&prog, &image, &opts);
                // (The results of the library routines linked in, see `support/minilib.rs`, are what
                // the results that rest on them name, in `modulo`.)
                r.funcs.retain(|f| f.library.is_none());
                let what = format!("{} {level} mutant {mutant}", tc.name);
                for f in &r.funcs {
                    let wrong = mutant == 1 && f.name == "by_five";
                    assert_eq!(
                        matches!(f.status, Status::Mismatch(_)),
                        wrong,
                        "{what}: {} is {:?}",
                        f.name,
                        f.status
                    );
                }
                assert!(r.funcs.iter().any(|f| f.name == "by_five"), "{what}");
            }
        }
    }
    if ran == 0 {
        eprintln!("skipping: no ARM toolchain");
    }
}

/// The same static function in two translation units, in an object file and in a raw image
/// whose symbol table does not say which copy belongs to which file: both copies are
/// verified and each caller is proved.
#[test]
fn a_copy_per_translation_unit() {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ambiguous");
    std::fs::create_dir_all(&dir).unwrap();
    let mut ran = 0;
    for tc in TCS {
        for level in ["-Os", "-O2"] {
            let uniq = format!(
                "tu-{}{level}-{}-{}",
                tc.name,
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            );
            let mut objs = Vec::new();
            for f in ["tu1.c", "tu2.c", "bar.c"] {
                let o = dir.join(format!("{uniq}-{f}.o"));
                let ok = run(Command::new(tc.cc)
                    .args(tc.flags)
                    .args(["-ffreestanding", "-c", level])
                    .arg(corpus(f))
                    .arg("-o")
                    .arg(&o));
                if ok.is_some() {
                    objs.push(o);
                }
            }
            let joined = dir.join(format!("{uniq}.o"));
            let elf = dir.join(format!("{uniq}.elf"));
            let bin = dir.join(format!("{uniq}.bin"));
            if objs.len() != 3
                || run(Command::new("arm-none-eabi-ld")
                    .arg("-r")
                    .args(&objs)
                    .arg("-o")
                    .arg(&joined))
                .is_none()
                || run(Command::new("arm-none-eabi-ld")
                    .args(["-Ttext=0x8000", "-Tbss=0x20000100", "-e", "first"])
                    .args(&objs)
                    .arg("-o")
                    .arg(&elf))
                .is_none()
                || run(Command::new("arm-none-eabi-objcopy")
                    .args(["-O", "binary", "-j", ".text"])
                    .arg(&elf)
                    .arg(&bin))
                .is_none()
            {
                eprintln!("skipping: {} {level} cannot build", tc.name);
                continue;
            }
            ran += 1;
            let nm = String::from_utf8(run(Command::new("arm-none-eabi-nm").arg("-S").arg(&elf)).unwrap()).unwrap();
            let images = [
                cverif::inputs::load(&minilib::read(&joined), 0, &[], &[], None).unwrap(),
                cverif::inputs::load(&minilib::read(&bin), BASE, &[], &[nm], None).unwrap(),
            ];
            for (i, image) in images.iter().enumerate() {
                let copts = cverif::c::Options::for_image(image);
                let prog = cverif::c::parse_files(&[corpus("tu1.c"), corpus("tu2.c")], &copts).expect("parse C");
                let opts = {
                    let mut built = Options::default();
                    built.jobs = 2;
                    built.work_limit = 30_000;
                    built
                };
                let mut r = verify(&prog, image, &opts);
                // (The results of the library routines linked in, see `support/minilib.rs`, are what
                // the results that rest on them name, in `modulo`.)
                r.funcs.retain(|f| f.library.is_none());
                let what = format!("{} {level} image {i}", tc.name);
                for f in &r.funcs {
                    assert!(
                        matches!(f.status, Status::Proved),
                        "{what}: {} is {:?}",
                        f.name,
                        f.status
                    );
                }
                let copies: Vec<u32> = (r.funcs.iter())
                    .filter(|f| f.name.starts_with("twice"))
                    .map(|f| f.addr)
                    .collect();
                assert_eq!(
                    copies.len(),
                    2,
                    "{what}: {:?}",
                    r.funcs.iter().map(|f| &f.name).collect::<Vec<_>>()
                );
                assert_ne!(copies[0], copies[1], "{what}");
                for name in ["first", "second"] {
                    assert!(func(&r, name).unconditional, "{what}: {name}");
                }
            }
        }
    }
    if ran == 0 {
        eprintln!("skipping: no ARM toolchain");
    }
}

/// #301. Both files include step.h, taking the address of their own
/// static step. The binary includes apply, but its source is external.
fn callback_orders(image: &cverif::image::Image, check: impl Fn(&str, &Report)) {
    let mut copts = cverif::c::Options::for_image(image);
    copts.hosted = Some(false);
    copts.std = Some(201112);
    if image.soft_bounds {
        copts.compiler = Some(cverif::c::target::Compiler::Gcc(16, 2, 1));
    }
    for files in [["callback_b.c", "callback_a.c"], ["callback_a.c", "callback_b.c"]] {
        let prog = cverif::c::parse_files(&files.map(corpus), &copts).expect("parse C");
        for jobs in [1, 4] {
            let mut opts = Options::default();
            opts.jobs = jobs;
            let report = verify(&prog, image, &opts);
            let what = format!("{files:?}, -j {jobs}");
            let steps: Vec<_> = report.funcs.iter().filter(|f| f.name == "step").collect();
            assert_eq!(steps.len(), 2, "{what}");
            assert_ne!(steps[0].addr, steps[1].addr, "{what}");
            for step in steps {
                assert_eq!(step.status, Status::Proved, "{what}");
            }
            check(&what, &report);
        }
    }
}

/// The GCC 16.2.1 Cortex-M3 -Os build, with its two Thumb literals
/// supplied separately so these cases need no installed cross compiler.
fn raw_callbacks(first: u32, second: u32) -> cverif::image::Image {
    let mut code = Vec::new();
    for (target, ptr) in [(0x0b, first), (0x03, second)] {
        code.extend([1, 0x30, 0x70, 0x47]); // step: adds r0, #1; bx lr
        code.extend([1, 0x49, 0, 0xf0, target, 0xb8, 0, 0xbf]); // ldr r1, [pc, #4]; b.w apply; nop
        code.extend(ptr.to_le_bytes());
    }
    code.extend([8, 0x47]); // apply: bx r1
    let symbols = "00010000 00000004 t step\n00010004 0000000c T first\n\
                   00010010 00000004 t step\n00010014 0000000c T second\n00010020 00000002 T apply\n";
    let mut image = cverif::image::Image::from_raw(&code, 0x10000, symbols).unwrap();
    image.profile = image.profile.declared(Some("cortex-m3"), None).unwrap();
    image
}

#[test]
fn raw_callback_arguments_do_not_depend_on_the_order_of_identical_local_functions() {
    // The two bodies prove at either address. Neither caller can use an
    // arbitrary pairing as the identity of its callback. This also rules
    // out proving both callers when the binary passes the same address twice.
    for (first, second) in [
        (0x10001, 0x10011),
        (0x10011, 0x10001),
        (0x10001, 0x10001),
        (0x10011, 0x10011),
    ] {
        callback_orders(&raw_callbacks(first, second), |what, report| {
            for name in ["first", "second"] {
                let status = &func(report, name).status;
                assert!(
                    matches!(status, Status::Inconclusive(s) | Status::Unsupported(s)
                        if s.contains("step") && s.contains("address")),
                    "{what}, {first:#x}, {second:#x}, {name}: {status:?}"
                );
            }
        });
    }
}

#[test]
fn a_callback_argument_outside_the_thumb_candidates_is_still_a_mismatch() {
    // A missing Thumb bit, a different function, and an unrelated address.
    for bad in [0x10000, 0x10010, 0x10021, 0x20001] {
        callback_orders(&raw_callbacks(bad, bad), |what, report| {
            for name in ["first", "second"] {
                let status = &func(report, name).status;
                assert!(
                    matches!(status, Status::Mismatch(s) if s.contains("argument 2") && s.contains("apply")),
                    "{what}, {bad:#x}, {name}: {status:?}"
                );
            }
        });
    }
}

#[test]
fn a_partial_preset_only_identifies_its_own_local_callback() {
    use cverif::verify::{Preset, verify_with};

    let image = raw_callbacks(0x10001, 0x10001);
    for files in [["callback_a.c", "callback_b.c"], ["callback_b.c", "callback_a.c"]] {
        let prog = cverif::c::parse_files(&files.map(corpus), &Default::default()).unwrap();
        let step = |file: &str| {
            let unit = files.iter().position(|&f| f == file).unwrap();
            prog.funcs
                .iter()
                .enumerate()
                .find(|(i, f)| *f.name == *"step" && usize::from(prog.func_unit[*i]) == unit)
                .unwrap()
                .0 as u32
        };
        let mut preset = Preset::default();
        preset.funcs.push((step("callback_a.c"), 0x10000));
        let r = verify_with(&prog, &image, &Options::default(), &preset);
        assert_eq!(func(&r, "first").status, Status::Proved);
        assert!(matches!(&func(&r, "second").status, Status::Unsupported(s) if s.contains("step")));
        preset.funcs.push((step("callback_b.c"), 0x10010));
        let r = verify_with(&prog, &image, &Options::default(), &preset);
        assert_eq!(func(&r, "first").status, Status::Proved);
        assert!(matches!(&func(&r, "second").status, Status::Mismatch(_)));
    }
}

#[test]
fn a_callback_does_not_hide_a_wrong_argument_or_change_a_numeric_literal() {
    let prog = cverif::c::parse_files(&["callback_extra.c", "callback_b.c"].map(corpus), &Default::default()).unwrap();
    let mut image = raw_callbacks(0x10001, 0x10011);
    // ldr r0, [pc, #4]; movs r1, #9; b.n tagged; nop
    image.segments[0].data[4..12].copy_from_slice(&[1, 0x48, 9, 0x21, 10, 0xe0, 0, 0xbf]);
    for symbol in &mut image.symbols {
        match symbol.name.as_str() {
            "apply" => symbol.name = "tagged".into(),
            "second" => symbol.name = "numeric".into(),
            _ => {}
        }
    }
    let r = verify(&prog, &image, &Options::default());
    assert!(matches!(&func(&r, "first").status, Status::Mismatch(s) if s.contains("argument 2")));
    assert_eq!(func(&r, "numeric").status, Status::Proved);
}

#[test]
fn elf_identifies_the_local_callback_of_each_caller_in_either_source_order() {
    let elf = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("callbacks-{}.elf", std::process::id()));
    let built = run(Command::new("arm-none-eabi-gcc")
        .args([
            "-mcpu=cortex-m3",
            "-mthumb",
            "-ffreestanding",
            "-nostdlib",
            "-std=gnu11",
            "-Os",
            "-Wl,-Ttext=0x10000,-e,first",
        ])
        .args(["callback_a.c", "callback_b.c", "callback_library.c"].map(corpus))
        .arg("-o")
        .arg(&elf));
    if built.is_none() {
        return;
    }
    let image = cverif::image::Image::from_elf(&std::fs::read(&elf).unwrap()).unwrap();
    callback_orders(&image, |what, report| {
        for name in ["first", "second"] {
            assert_eq!(func(report, name).status, Status::Proved, "{what}, {name}");
        }
    });
}

/// #168. Two definitions, two distinct addresses, and no file names in
/// nm. A pairing chosen to prove the bodies cannot identify the pointer.
#[test]
fn data_pointers_do_not_depend_on_the_order_of_identical_local_functions() {
    use cverif::image::Image;
    let code = [1, 0x30, 0x70, 0x47, 1, 0x30, 0x70, 0x47];
    let symbols = "00001000 00000004 t add_one\n00001004 00000004 t add_one\n00001008 00000004 R current\n";
    // (What each pointer's image is credited with, by the order of the sources: #247.)
    let mut credited: std::collections::BTreeMap<u32, Vec<String>> = Default::default();
    for files in [["ptr_a.c", "ptr_b.c"], ["ptr_b.c", "ptr_a.c"]] {
        let p = cverif::c::parse_files(&files.map(corpus), &Default::default()).unwrap();
        for jobs in [1, 4] {
            let mut opts = Options::default();
            opts.jobs = jobs;
            for ptr in [0x1001u32, 0x1005, 0x1004, 0x1009, 0x2001] {
                let raw = [&code[..], &ptr.to_le_bytes()].concat();
                let image = Image::from_raw(&raw, 0x1000, symbols).unwrap();
                let r = verify(&p, &image, &opts);
                assert_eq!(r.funcs.len(), 2);
                assert!(r.funcs.iter().all(|f| f.status == Status::Proved));
                assert_eq!(r.data_checked, 1);
                if matches!(ptr, 0x1001 | 0x1005) {
                    assert!(r.data_issues.is_empty(), "{:?}", r.data_issues);
                    assert_eq!(r.data_unverified.len(), 1);
                    assert!(r.data_unverified[0].contains("current"));
                    assert!(r.data_unverified[0].contains("add_one"));
                } else {
                    assert_eq!(r.data_issues.len(), 1);
                    assert!(r.data_unverified.is_empty());
                }
                // The word that holds the pointer is a word of an object nothing verified:
                // all four of its bytes are counted and none is proved, equal to the
                // source's or fill, whichever function the sources' order bound first.
                let ranges: Vec<(u32, u32, cverif::verify::ByteState)> =
                    r.bin_ranges.iter().map(|x| (x.start, x.end, x.state)).collect();
                let ctx = format!("{files:?}, {jobs} jobs, pointer {ptr:#x}: {ranges:?}");
                assert_eq!(r.bin, (8, 12), "{ctx}");
                assert_eq!(r.bin_constants, 0, "{ctx}");
                assert!(
                    ranges.contains(&(0x1008, 0x100c, cverif::verify::ByteState::Unproved)),
                    "{ctx}"
                );
                credited.entry(ptr).or_default().push(format!("{:?} {ranges:?}", r.bin));
            }
            for (ptr, all) in &credited {
                assert!(all.iter().all(|c| c == &all[0]), "pointer {ptr:#x}: {all:#?}");
            }
            let raw = [&code[..], &0x1001u32.to_le_bytes()].concat();
            // A single remaining address can still have two possible owners.
            let single = symbols.replace("00001004 00000004 t add_one\n", "");
            for listing in [single.as_str(), symbols] {
                let image = Image::from_raw(&raw, 0x1000, listing).unwrap();
                for limit in [opts.work_limit, 1] {
                    let mut opts = opts.clone();
                    opts.work_limit = limit;
                    let r = verify(&p, &image, &opts);
                    assert!(r.data_issues.is_empty());
                    assert_eq!(r.data_checked, 1);
                    assert_eq!(r.data_unverified.len(), 1);
                }
            }
        }
    }
}

#[test]
fn ambiguous_data_words_preserve_addends_identity_and_neighboring_fields() {
    use cverif::image::Image;
    use cverif::verify::{Preset, verify_with};
    let symbols = "00001000 00000004 t f\n00001004 00000004 t f\n00001008 0000000c R words\n";
    for decl in ["unsigned f(unsigned x);", "static unsigned f(unsigned x){return x+1;}"] {
        let src =
            format!("{decl} const struct {{ char *a, *b; unsigned tag; }} words = {{(char *)f+4, (char *)f-4, 7}};");
        let p = cverif::c::parse_text("words.c", &src, &Default::default()).unwrap();
        let fid = p.funcs.iter().position(|f| &*f.name == "f").unwrap() as u32;
        for (word, tag, differs) in [(0x1001u32, 7u32, false), (0x0ffd, 7, true), (0x1001, 8, true)] {
            let mut raw = vec![1, 0x30, 0x70, 0x47, 1, 0x30, 0x70, 0x47];
            for n in [0x1009, word, tag] {
                raw.extend(n.to_le_bytes());
            }
            let image = Image::from_raw(&raw, 0x1000, symbols).unwrap();
            let r = verify(&p, &image, &Options::default());
            assert_eq!(r.data_checked, 1);
            assert_eq!(r.data_unverified.len(), 1);
            assert_eq!(!r.data_issues.is_empty(), differs, "{:?}", r.data_issues);
            // The field beside the two words is compared without them, and is the
            // source's constant where it is equal; the words are counted and not proved,
            // whatever they hold (#247).
            let ranges: Vec<(u32, u32, cverif::verify::ByteState)> =
                r.bin_ranges.iter().map(|x| (x.start, x.end, x.state)).collect();
            assert_eq!(
                r.bin_constants,
                if tag == 7 { 4 } else { 0 },
                "{word:#x} {tag}: {ranges:?}"
            );
            let unproved =
                |a: u32| (ranges.iter()).any(|r| r.2 == cverif::verify::ByteState::Unproved && r.0 <= a && a < r.1);
            assert!((0x1008..0x1010).all(unproved), "{word:#x} {tag}: {ranges:?}");
            if !differs {
                for address in [0x1000, 0x1004] {
                    let mut preset = Preset::default();
                    preset.funcs.push((fid, address));
                    let r = verify_with(&p, &image, &Options::default(), &preset);
                    assert!(r.data_unverified.is_empty());
                    assert_eq!(r.data_issues.is_empty(), address == 0x1004);
                }
            }
        }
    }
}

#[test]
fn a_refuted_function_candidate_cannot_explain_an_initial_pointer() {
    let p = cverif::c::parse_text(
        "one.c",
        "static unsigned f(unsigned x){return x+1;} unsigned (*const ptr)(unsigned) = f;",
        &Default::default(),
    )
    .unwrap();
    let symbols = "00001000 00000004 t f\n00001004 00000004 t f\n00001008 00000004 R ptr\n";
    for ptr in [0x1001u32, 0x1005] {
        let mut raw = vec![1, 0x30, 0x70, 0x47, 2, 0x30, 0x70, 0x47];
        raw.extend(ptr.to_le_bytes());
        let image = cverif::image::Image::from_raw(&raw, 0x1000, symbols).unwrap();
        let r = verify(&p, &image, &Options::default());
        assert_eq!(r.data_checked, 1);
        assert!(r.data_unverified.is_empty());
        assert_eq!(r.data_issues.is_empty(), ptr == 0x1001);
    }
}

/// A function that nothing reached is listed as that whatever else has its name (issue #252).
///
/// Three files each have a `static` function `step`; the source of one is given, and the
/// first and the last `step` of the image are its code.  The one in between is another
/// function: it is no copy, gets no result and no byte of it is proved.  It was in no list:
/// a function with a result had its name.  It is listed with its address, as a copy is, since
/// the name does not say which `step` it is; under a name of its own, by the name.
#[test]
fn a_function_nothing_reached_is_listed_beside_its_namesakes() {
    let p = cverif::c::parse_text(
        "a.c",
        "__attribute__((used)) static unsigned step(unsigned x) { return x + 1; }",
        &Default::default(),
    )
    .unwrap();
    // adds r0, #1; bx lr / movs r1, #3; muls r0, r1; adds r0, #7; bx lr / adds r0, #1; bx lr
    let raw = [
        1, 0x30, 0x70, 0x47, 3, 0x21, 0x48, 0x43, 7, 0x30, 0x70, 0x47, 1, 0x30, 0x70, 0x47,
    ];
    for (middle, listed) in [("step", "step @ 0x1004"), ("other", "other")] {
        let symbols = format!("00001000 00000004 t step\n00001004 00000008 t {middle}\n0000100c 00000004 t step\n");
        let image = cverif::image::Image::from_raw(&raw, 0x1000, &symbols).unwrap();
        let r = verify(&p, &image, &Options::default());
        let results: Vec<(&str, u32, &Status)> = r.funcs.iter().map(|f| (&*f.name, f.addr, &f.status)).collect();
        assert_eq!(
            results,
            [
                ("step", 0x1000, &Status::Proved),
                ("step @ 0x100c", 0x100c, &Status::Proved)
            ],
            "{middle}"
        );
        assert_eq!(r.bin, (8, 16), "{middle}");
        assert_eq!(r.unmatched, [(listed.to_string(), 8)], "{middle}");
    }
    // Of two functions of the name, the second is listed where it is other code (adds r0,
    // #2: no copy) and not where it is the function's, which has a result.
    let symbols = "00001000 00000004 t step\n00001004 00000004 t step\n";
    for (second, unmatched) in [([2u8, 0x30, 0x70, 0x47], 1), ([1, 0x30, 0x70, 0x47], 0)] {
        let raw = [[1, 0x30, 0x70, 0x47], second].concat();
        let image = cverif::image::Image::from_raw(&raw, 0x1000, symbols).unwrap();
        let r = verify(&p, &image, &Options::default());
        assert_eq!(r.unmatched.len(), unmatched, "{:?} {:?}", r.unmatched, r.funcs.len());
        assert_eq!(r.funcs.len(), 2 - unmatched);
        for f in &r.funcs {
            assert!(!r.unmatched.iter().any(|u| u.0 == f.name), "{}", f.name);
        }
    }
}

/// A declaration can have several candidate addresses even when no
/// source definition is available for a trial (#285). An exact copy in
/// the image's read-only map does not settle which pointer was intended.
#[test]
fn external_callback_needs_a_unique_address_for_constant_credit() {
    use cverif::image::Image;
    use cverif::verify::ByteState;
    let src = "extern unsigned visit(unsigned);
               unsigned (*const table[1])(unsigned) = { visit };
               unsigned increment(unsigned x) { return x + 7; }";
    let p = cverif::c::parse_text("callbacks.c", src, &Default::default()).unwrap();
    for pointer in [0x10001u32, 0x10005] {
        let mut code = vec![1, 0x30, 0x70, 0x47, 2, 0x30, 0x70, 0x47, 7, 0x30, 0x70, 0x47];
        code.extend(pointer.to_le_bytes());
        for ambiguous in [true, false] {
            let first = if ambiguous || pointer == 0x10001 {
                "visit"
            } else {
                "first"
            };
            let second = if ambiguous || pointer == 0x10005 {
                "visit"
            } else {
                "second"
            };
            let symbols = format!(
                "00010000 00000004 T {first}\n00010004 00000004 T {second}\n00010008 00000004 T increment\n0001000c 00000004 R table\n"
            );
            let image = Image::from_raw(&code, 0x10000, &symbols).unwrap();
            for only in [vec![], vec!["increment".into()]] {
                let mut opts = Options::default();
                opts.only = only;
                let r = verify(&p, &image, &opts);
                assert_eq!(r.funcs[0].status, Status::Proved);
                assert_eq!(r.data_checked, 1);
                assert!(r.data_issues.is_empty());
                assert_eq!(r.data_unverified.len(), usize::from(ambiguous));
                let (constants, state) = if ambiguous {
                    (0, ByteState::Unproved)
                } else {
                    (4, ByteState::Proved)
                };
                assert_eq!(r.bin_constants, constants, "{symbols} {pointer:#x}");
                assert_eq!(r.bin, (4 + constants, 16));
                assert!(
                    r.bin_ranges
                        .iter()
                        .any(|b| b.start <= 0x1000c && b.end >= 0x10010 && b.state == state)
                );
            }
        }
    }
}

/// A partial image can describe the value of a callback pointer without
/// naming any of the bytes at that address as a function (#286).
#[test]
fn callback_address_checks_the_table_without_assigning_code() {
    use cverif::c::exec::CEnv;
    use cverif::image::Image;
    let src = "extern unsigned visit(unsigned);
               unsigned (*const table[1])(unsigned) = { visit };
               unsigned increment(unsigned x) { return x + 7; }";
    let p = cverif::c::parse_text("check.c", src, &Default::default()).unwrap();
    let visit = p.funcs.iter().position(|f| &*f.name == "visit").unwrap();
    let table = p.globals.iter().position(|g| &*g.name == "table").unwrap();
    let mut code = vec![1, 0x30, 0x70, 0x47, 2, 0x30, 0x70, 0x47, 7, 0x30, 0x70, 0x47];
    code.extend(0x10001_u32.to_le_bytes());
    for (entry, expected) in [
        ("00010001 A visit", None),
        ("00010001 A visit # callback", None),
        ("00010001 A visit callback", Some(true)),
        ("visit A 10001 callback", Some(true)),
        ("visit |00010001|A|NOTYPE|||*ABS*|callback", Some(true)),
        ("00010005 A visit callback", Some(false)),
    ] {
        let symbols = format!("{entry}\n00010008 00000004 T increment\n0001000c 00000004 R table\n");
        let image = Image::from_raw(&code, 0x10000, &symbols).unwrap();
        assert!(image.func("visit").is_none());
        assert!(image.externals.is_empty());
        if expected.is_some() {
            assert!(image.object("visit").is_none());
        }
        let env = CEnv::new(&p, &image);
        assert_eq!(env.func_addr[visit], None);
        assert!(env.ext_funcs.is_empty());
        assert!(env.init_bytes(table as u32).is_none());
        assert!(env.rom.is_empty());
        let r = verify(&p, &image, &Default::default());
        assert_eq!(r.funcs.len(), 1);
        assert_eq!(func(&r, "increment").status, Status::Proved);
        assert_eq!(r.data_checked, usize::from(expected.is_some()), "{entry}");
        assert!(r.data_unverified.is_empty());
        if expected == Some(false) {
            assert_eq!(r.data_issues.len(), 1);
            assert!(r.data_issues[0].contains("table: initial value differs at offset 0"));
        } else {
            assert!(r.data_issues.is_empty());
        }
        let credit = if expected == Some(true) { 4 } else { 0 };
        assert_eq!(r.bin_constants, credit, "{entry}");
        assert_eq!(r.bin, (4 + credit, 16), "{entry}");
    }
}

#[test]
fn callback_address_is_only_for_external_function_declarations() {
    use cverif::image::Image;
    let symbols = "00010001 A visit callback\n00010000 4 R table\n";
    let image = Image::from_raw(&0x10001_u32.to_le_bytes(), 0x10000, symbols).unwrap();
    for source in [
        "static unsigned visit(unsigned); unsigned (*const table)(unsigned) = visit;",
        "unsigned visit(unsigned x){return x;} unsigned (*const table)(unsigned) = visit;",
        "extern unsigned visit; unsigned *const table = &visit;",
    ] {
        let p = cverif::c::parse_text("check.c", source, &Default::default()).unwrap();
        let r = verify(&p, &image, &Default::default());
        assert_eq!(r.data_checked, 0, "{source}");
        assert_eq!(r.bin_constants, 0, "{source}");
    }
    // A BL from 0x10008 targets 0x10000. It must not promote a
    // callback mark to a callable untyped assembly entry.
    let mut code = vec![0; 8];
    code.extend([0xff, 0xf7, 0xfa, 0xff]);
    let symbols = "00010001 A visit callback\n00010008 4 T caller\n";
    let image = Image::from_raw(&code, 0x10000, symbols).unwrap();
    assert!(image.with_untyped_entries(&["visit"]).is_none());
    let symbols = "00010000 T before\n00010005 A visit callback\n00010008 4 T caller\n";
    let image = Image::from_raw(&code, 0x10000, symbols).unwrap();
    assert_eq!(image.func("before").unwrap().size, 8);
}

#[test]
fn callback_address_checks_the_full_thumb_pointer_and_addend() {
    use cverif::image::Image;
    let src = "extern void f(void); const char *const table[] = { (char *)f, (char *)f + 6 };";
    let p = cverif::c::parse_text("check.c", src, &Default::default()).unwrap();
    let symbols = "08000001 A f callback\n00010000 8 R table\n";
    for (a, b, offset) in [
        (0x08000001_u32, 0x08000007_u32, None),
        (0x08000000, 0x08000007, Some(0)),
        (0x08000001, 0x08000001, Some(4)),
        (0x08000001, 0x09000007, Some(7)),
    ] {
        let mut code = a.to_le_bytes().to_vec();
        code.extend(b.to_le_bytes());
        let image = Image::from_raw(&code, 0x10000, symbols).unwrap();
        let r = verify(&p, &image, &Default::default());
        assert_eq!(r.data_checked, 1);
        assert_eq!(r.bin_constants, if offset.is_none() { 8 } else { 0 });
        if let Some(off) = offset {
            assert!(
                r.data_issues[0].contains(&format!("offset {off}:")),
                "{:?}",
                r.data_issues
            );
        } else {
            assert!(r.data_issues.is_empty());
        }
    }
}

#[test]
fn callback_mark_rejects_invalid_or_conflicting_symbols() {
    use cverif::inputs::{load, parse_symbols};
    for line in [
        "00010000 A visit callback",
        "100010001 A visit callback",
        "00010001 a visit callback",
        "00010001 0 A visit callback",
        "00010001 4 A visit callback",
        "visit A 10001 0 callback",
        "00010001 T visit callback",
        "00010001 R visit callback",
        "U visit callback",
        "00010001 A $t callback",
        "00010001 A visit callback ct",
        "00010001 A visit callback callback",
    ] {
        let error = parse_symbols(line).unwrap_err();
        assert!(error.contains("line 1"), "{line}: {error}");
    }
    let mark = "00010001 A visit callback".to_owned();
    for other in [
        "00010005 A visit callback",
        "00010001 A visit",
        "00010000 4 T visit",
        "00010010 4 r visit",
    ] {
        let mut tables = [mark.clone(), other.to_owned()];
        for _ in 0..2 {
            let err = load(&[0; 20], 0x10000, &[], &tables, None).unwrap_err();
            assert!(err.contains("callback") && err.contains("visit"), "{err}");
            tables.reverse();
        }
    }
    assert!(load(&[0; 20], 0x10000, &[], &[mark.clone(), mark.clone()], None).is_ok());
    let err = load(b"\x7fELF", 0, &[], &[mark], None).unwrap_err();
    assert!(err.contains("callback") && err.contains("ELF"), "{err}");
}
