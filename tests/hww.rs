//! False differences met on vendor firmware (hardware wallets): the stack protector, calls
//! through the C library's tail-call wrappers, `static` functions compiled for what their
//! callers pass, and pointers kept across stores to peripheral registers.  Each comes with
//! wrong binaries that must still be rejected.
//!
//! Needs `arm-none-eabi-gcc` (and uses clang when it can target ARMv6-M); skipped without.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

struct Cc {
    name: &'static str,
    flags: &'static [&'static str],
}

const GCC_M0: Cc = Cc {
    name: "arm-none-eabi-gcc",
    flags: &["-mthumb", "-mcpu=cortex-m0plus"],
};
const GCC_M3: Cc = Cc {
    name: "arm-none-eabi-gcc",
    flags: &["-mthumb", "-mcpu=cortex-m3"],
};
const GCC_M4: Cc = Cc {
    name: "arm-none-eabi-gcc",
    flags: &["-mthumb", "-mcpu=cortex-m4"],
};
const GCC_M7: Cc = Cc {
    name: "arm-none-eabi-gcc",
    flags: &["-mthumb", "-mcpu=cortex-m7"],
};
const GCC_M33: Cc = Cc {
    name: "arm-none-eabi-gcc",
    flags: &["-mthumb", "-mcpu=cortex-m33"],
};
const GCC_M23: Cc = Cc {
    name: "arm-none-eabi-gcc",
    flags: &["-mthumb", "-mcpu=cortex-m23"],
};
const CLANG_M0: Cc = Cc {
    name: "clang",
    flags: &["--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-mthumb"],
};
const CLANG_M3: Cc = Cc {
    name: "clang",
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb"],
};
const CLANG_M4: Cc = Cc {
    name: "clang",
    flags: &[
        "--target=armv7em-none-eabi",
        "-mcpu=cortex-m4",
        "-mthumb",
        "-mfloat-abi=soft",
    ],
};

const ALL: [&Cc; 6] = [&GCC_M0, &GCC_M3, &GCC_M4, &CLANG_M0, &CLANG_M3, &CLANG_M4];

fn tmp_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("hww");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn unique(ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    tmp_dir().join(format!(
        "{}-{}.{ext}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

fn have(cc: &Cc) -> bool {
    // (Every ARM object is linked with the GNU ARM tools and libgcc: `support/minilib.rs`.)
    if let Some(why) = toolchain::arm_link_missing() {
        eprintln!("skipping {}: {why}", cc.name);
        return false;
    }
    let probe = corpus("protector.c");
    let out = unique("o");
    let ok = cc_cache::output(
        Command::new(cc.name)
            .args(cc.flags)
            .args(["-w", "-c"])
            .arg(&probe)
            .arg("-o")
            .arg(&out),
    )
    .is_ok_and(|o| o.status.success());
    let _ = std::fs::remove_file(&out);
    ok
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/hww")
        .join(name)
}

/// The object `src` compiles to, linked with the library routines it calls (see
/// `support/minilib.rs`).
fn build(cc: &Cc, src: &Path, flags: &[&str]) -> Image {
    build_as(cc, src, flags, true)
}

/// The object `src` compiles to, linked with the library routines it calls or not.
fn build_as(cc: &Cc, src: &Path, flags: &[&str], link: bool) -> Image {
    let obj = unique("o");
    let out = cc_cache::output(
        Command::new(cc.name)
            .args(cc.flags)
            .args(["-std=gnu11", "-w", "-c"])
            .args(flags)
            .arg(src)
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = if link {
        linked(cc, &obj)
    } else {
        Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF")
    };
    let _ = std::fs::remove_file(&obj);
    image
}

/// The object `obj`, built by `cc`, linked with the library routines it calls.
fn linked(cc: &Cc, obj: &Path) -> Image {
    let with = unique("o");
    minilib::link(cc.name, cc.flags, obj, &with).unwrap();
    let image = Image::from_elf(&std::fs::read(&with).unwrap()).expect("load ELF");
    let _ = std::fs::remove_file(&with);
    image
}

/// The assembly the compiler makes of `src`.
fn assembly(cc: &Cc, src: &Path, flags: &[&str]) -> String {
    let asm = unique("s");
    let out = Command::new(cc.name)
        .args(cc.flags)
        .args(["-std=gnu11", "-w", "-S"])
        .args(flags)
        .arg(src)
        .arg("-o")
        .arg(&asm)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = std::fs::read_to_string(&asm).unwrap();
    let _ = std::fs::remove_file(&asm);
    text
}

/// Compile to assembly, let `edit` change the text, and assemble.
fn build_edited(cc: &Cc, src: &Path, flags: &[&str], edit: impl Fn(&str) -> String) -> Image {
    let asm = unique("s");
    let text = assembly(cc, src, flags);
    let edited = edit(&text);
    assert_ne!(text, edited, "the edit changed nothing");
    std::fs::write(&asm, edited).unwrap();
    let obj = unique("o");
    let out = Command::new(cc.name)
        .args(cc.flags)
        .arg("-c")
        .arg(&asm)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = linked(cc, &obj);
    let _ = std::fs::remove_file(&obj);
    let _ = std::fs::remove_file(&asm);
    image
}

/// The text of function `func` in GCC's assembly output.
fn function_text<'a>(text: &'a str, func: &str) -> &'a str {
    let (start, end) = function_span(text, func);
    &text[start..end]
}

fn function_span(text: &str, func: &str) -> (usize, usize) {
    let start = text.find(&format!("\n{func}:\n")).expect("function in the assembly") + 1;
    let end = start + text[start..].find("\t.size\t").expect("end of function");
    (start, end)
}

/// The text of function `func` in GCC's assembly output changed by `edit`.
fn in_function(text: &str, func: &str, edit: impl Fn(&str) -> String) -> String {
    let (start, end) = function_span(text, func);
    format!("{}{}{}", &text[..start], edit(&text[start..end]), &text[end..])
}

/// Replace the `nth` (from 0) occurrence of `from` with `to`.
fn replace_nth(text: &str, from: &str, to: &str, nth: usize) -> String {
    let (at, _) = text
        .match_indices(from)
        .nth(nth)
        .unwrap_or_else(|| panic!("no {from:?} #{nth} in\n{text}"));
    format!("{}{to}{}", &text[..at], &text[at + from.len()..])
}

/// The register of the `str` to `addr` (e.g. `[r0, #20]`) in `text`: GCC 14 and GCC 16 pick
/// different registers for the same store.
fn stored_reg(text: &str, addr: &str) -> String {
    let line = text
        .lines()
        .find(|l| l.starts_with("\tstr\t") && l.ends_with(&format!(", {addr}")))
        .unwrap_or_else(|| panic!("no str to {addr} in\n{text}"));
    line["\tstr\t".len()..line.len() - addr.len() - 2].to_string()
}

/// The results of the functions of `src` (those of the library routines linked in, see
/// `build`, are what the results that rest on them name, in `modulo`).
fn check(image: &Image, src: &Path) -> Report {
    let mut r = check_all(image, src);
    r.funcs.retain(|f| f.library.is_none());
    r
}

/// `check`, with cverif told that the program is hosted (its `-fhosted`): what a user says of
/// a build that records no options, where a result depends on it.  Told nothing, a function
/// whose code the compiler made from what the library's functions do is verified as a
/// freestanding program's too, and a difference only the hosted reading finds is not sure.
fn check_hosted(image: &Image, src: &Path) -> Report {
    let srcs = [src.to_path_buf()];
    let mut copts = cverif::c::Options::for_image(image);
    copts.hosted = Some(true);
    let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.time_limit = std::time::Duration::from_secs(3600);
    opts.jobs = 2;
    let mut r = verify(&prog, image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

/// `check`, with the results of the library routines.
fn check_all(image: &Image, src: &Path) -> Report {
    let srcs = [src.to_path_buf()];
    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    // The work budget decides, not the clock: the wall-clock limit per function is only a
    // safety net (the proofs of the division routines linked in honor it too, and libgcc's
    // `__aeabi_uldivmod` takes minutes on a slow machine).
    opts.time_limit = std::time::Duration::from_secs(3600);
    opts.jobs = 2;
    verify(&prog, image, &opts)
}

/// `check`, exploring with merged regions only (`--merge-only`).
fn check_merged(image: &Image, src: &Path) -> Report {
    let srcs = [src.to_path_buf()];
    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    opts.merge_only = true;
    let mut r = verify(&prog, image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {:?} {}: {} {:?}\n", f.status, f.name, f.status.detail(), f.assumes))
        .collect()
}

fn func<'a>(r: &'a Report, name: &str) -> &'a cverif::verify::FuncReport {
    r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no {name}"))
}

/// Functions built with each kind of stack protector are proved, with the options recorded
/// (the protector is then part of what the source means) and nothing assumed of the guard:
/// where a callee or a store through a pointer may change it, the binary's call of
/// `__stack_chk_fail` is the source's.
#[test]
fn stack_protector() {
    let src = corpus("protector.c");
    for cc in ALL {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2", "-O0"] {
            for prot in ["-fstack-protector", "-fstack-protector-strong", "-fstack-protector-all"] {
                let mut flags = vec![opt, prot];
                flags.extend(recorded(cc));
                let r = check(&build(cc, &src, &flags), &src);
                for f in &r.funcs {
                    assert_eq!(
                        f.status,
                        Status::Proved,
                        "{} {:?} {opt} {prot}\n{}",
                        cc.name,
                        cc.flags,
                        describe(&r)
                    );
                    assert!(f.assumes.is_empty(), "{}", describe(&r));
                }
                for (n, victim) in [(1, "buffer"), (2, "two_exits"), (3, "put")] {
                    let d = format!("-DMUTANT={n}");
                    let mut flags = vec![opt, prot, d.as_str()];
                    flags.extend(recorded(cc));
                    let r = check(&build(cc, &src, &flags), &src);
                    assert!(
                        matches!(func(&r, victim).status, Status::Mismatch(_)),
                        "{} {:?} {opt} {prot} mutant {n}\n{}",
                        cc.name,
                        cc.flags,
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// `__attribute__((optimize("no-stack-protector")))` on a function (issue #190's
/// follow-up): GCC builds the function with the protector the attribute names, whatever
/// the unit's options, and clang ignores the attribute.  In a unit GCC is known to have
/// built, GCC's rule is the function's meaning: a check the attribute rules out is a
/// difference, and one it asks for is the source's.  Elsewhere, where what the attribute
/// names and the unit's options differ, whether the function was to be protected is not
/// known, so a binary without a check is proved (it returns as the C text does under both
/// readings) and one with a check is never proved by the unit's `-fstack-protector-all`
/// alone, nor reported as different.
#[test]
fn stack_protector_named_by_an_optimize_attribute() {
    let src = corpus("protector_optimize.c");
    let status = |cc: &Cc, flags: &[&str], defs: &[&str]| {
        let mut flags = flags.to_vec();
        flags.extend(recorded(cc));
        let r = check_with(&build(cc, &src, &flags), &src, defs);
        func(&r, "buffer").status.clone()
    };
    let all = "-fstack-protector-all";
    for cc in [&GCC_M0, &GCC_M4] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        // GCC's build: no check in the function, though the unit asks for one.
        let s = status(cc, &["-Os", all, "-DNO_PROTECTOR"], &["NO_PROTECTOR"]);
        assert_eq!(s, Status::Proved, "{:?}: no protector named", cc.flags);
        let s = status(cc, &["-Os", all, "-DNO_PROTECTOR", "-DMUTANT"], &["NO_PROTECTOR"]);
        assert!(matches!(s, Status::Mismatch(_)), "{:?}: a wrong value: {s:?}", cc.flags);
        // A binary with a check where the attribute names none (the code built without
        // the attribute): not what GCC makes of the source.
        let s = status(cc, &["-Os", all], &["NO_PROTECTOR"]);
        assert!(
            matches!(s, Status::Mismatch(_)),
            "{:?}: a check the attribute rules out: {s:?}",
            cc.flags
        );
        // (The same binary is what the source without the attribute means.)
        assert_eq!(status(cc, &["-Os", all], &[]), Status::Proved, "{:?}", cc.flags);
        // The attribute names a protector in a unit built without: GCC adds the check
        // (clang would not), which the source without the attribute does not have.
        let s = status(cc, &["-Os", "-DPROTECTOR"], &["PROTECTOR"]);
        assert_eq!(s, Status::Proved, "{:?}: a check the attribute asks for", cc.flags);
        let s = status(cc, &["-Os", "-DPROTECTOR"], &[]);
        assert!(
            matches!(s, Status::Mismatch(_)),
            "{:?}: a check nothing asks for: {s:?}",
            cc.flags
        );
        // Both ask for one.
        let s = status(cc, &["-Os", all, "-DPROTECTOR"], &["PROTECTOR"]);
        assert_eq!(s, Status::Proved, "{:?}: a protector named and asked for", cc.flags);
    }
    for cc in [&CLANG_M0, &CLANG_M4] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        // clang's build keeps the unit's check: not a difference.
        let s = status(cc, &["-Os", all, "-DNO_PROTECTOR"], &["NO_PROTECTOR"]);
        assert!(
            matches!(s, Status::Inconclusive(_)),
            "{:?}: the attribute ignored: {s:?}",
            cc.flags
        );
        let s = status(cc, &["-Os", "-DNO_PROTECTOR"], &["NO_PROTECTOR"]);
        assert_eq!(s, Status::Proved, "{:?}: no protector named or asked for", cc.flags);
    }
}

/// `#pragma GCC optimize("no-stack-protector")` (Trezor's `systask.c` has it above its
/// exception handlers): GCC builds the functions declared after it, up to the
/// `pop_options` or `reset_options` that ends it, with the protector it names, whatever
/// the unit's options; clang ignores it.  In a unit GCC is known to have built that is the
/// meaning of each function: a check the pragma rules out is a difference, and the
/// functions before the pragma and after its end keep the unit's.
#[test]
fn stack_protector_named_by_an_optimize_pragma() {
    let src = corpus("protector_pragma.c");
    let report = |cc: &Cc, flags: &[&str], defs: &[&str], compiler: Option<&str>| {
        let image = build(cc, &src, flags);
        let mut copts = cverif::c::Options::for_image(&image);
        copts
            .defines
            .extend(defs.iter().map(|d| (d.to_string(), "1".to_string())));
        copts.compiler = compiler.map(|c| cverif::c::target::Compiler::parse(c).unwrap());
        let prog = cverif::c::parse_files(std::slice::from_ref(&src), &copts).expect("parse C");
        let mut opts = Options::default();
        opts.work_limit = 30_000;
        opts.jobs = 2;
        let mut r = verify(&prog, &image, &opts);
        r.funcs.retain(|f| f.library.is_none());
        r
    };
    let all = "-fstack-protector-all";
    let region = ["NO_PROTECTOR", "REGION"];
    for cc in [&GCC_M0, &GCC_M4] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for end in [None, Some("-DRESET")] {
            let with = |more: &[&'static str]| -> Vec<&'static str> {
                let mut flags = vec!["-Os", "-g"];
                flags.extend(end);
                flags.extend(more);
                flags
            };
            let defs: Vec<&str> = region.iter().copied().chain(end.map(|_| "RESET")).collect();
            // GCC's build: a check in the functions outside the pragma, and in the one a
            // nested pragma asks one for.
            let built = with(&[all, "-DNO_PROTECTOR", "-DREGION"]);
            let r = report(cc, &built, &defs, None);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{:?} {end:?}\n{}", cc.flags, describe(&r));
            }
            // A wrong value in each function is found, under the pragma or not.
            for (n, victim) in ["before", "after", "nested", "inner_popped", "popped", "declared"]
                .iter()
                .enumerate()
            {
                let d: &'static str = format!("-DMUTANT={}", n + 1).leak();
                let r = report(cc, &with(&[all, "-DNO_PROTECTOR", "-DREGION", d]), &defs, None);
                for f in &r.funcs {
                    assert_eq!(
                        matches!(f.status, Status::Mismatch(_)),
                        f.name == *victim,
                        "{:?} {end:?} mutant {victim}\n{}",
                        cc.flags,
                        describe(&r)
                    );
                }
            }
            // The binary of the unit without the pragma has a check in every function: not
            // what GCC makes of the functions the pragma reaches, where it leaves none.
            let r = report(cc, &with(&[all, "-DREGION"]), &defs, None);
            assert_eq!(r.funcs.len(), 6, "{}", describe(&r));
            for f in &r.funcs {
                let reached = matches!(&*f.name, "after" | "inner_popped" | "declared");
                assert_eq!(
                    matches!(f.status, Status::Mismatch(_)),
                    reached,
                    "{:?} {end:?} a check the pragma rules out\n{}",
                    cc.flags,
                    describe(&r)
                );
                assert_eq!(f.status == Status::Proved, !reached, "{}", describe(&r));
            }
        }
        // The pragma names a protector in a unit built without: GCC adds the check, which
        // is a difference where the source has no pragma.
        let r = report(cc, &["-Os", "-g", "-DPROTECTOR"], &["PROTECTOR"], None);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{:?}\n{}", cc.flags, describe(&r));
        }
        let r = report(cc, &["-Os", "-g", "-DPROTECTOR"], &[], None);
        for f in &r.funcs {
            let reached = matches!(&*f.name, "after" | "popped" | "declared");
            assert_eq!(
                matches!(f.status, Status::Mismatch(_)),
                reached,
                "{:?}: a check nothing asks for\n{}",
                cc.flags,
                describe(&r)
            );
        }
        // Whether the pragma is read is not known (a feature query decides): a check in
        // the functions after it is proved under one reading only.
        let r = report(cc, &["-Os", "-g", all], &["UNDECIDED"], None);
        for f in &r.funcs {
            assert_eq!(
                f.status == Status::Proved,
                f.name == "before",
                "{:?}: a pragma that may be in force\n{}",
                cc.flags,
                describe(&r)
            );
        }
        let r = report(cc, &["-Os", "-g"], &["UNDECIDED"], None);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{:?}\n{}", cc.flags, describe(&r));
        }
        // Nothing records the compiler: GCC's rule is not taken, and a check is neither
        // proved nor a difference (the unit's options are not known either).  With
        // `--compiler` it is GCC's.
        let r = report(cc, &["-Os", "-g0", all], &region, None);
        for f in &r.funcs {
            assert!(
                matches!(f.status, Status::Inconclusive(_)),
                "{:?}: no compiler recorded\n{}",
                cc.flags,
                describe(&r)
            );
        }
        let r = report(cc, &["-Os", "-g0", all], &region, Some("gcc-16.2.1"));
        for f in &r.funcs {
            let reached = matches!(&*f.name, "after" | "declared");
            assert_eq!(
                matches!(f.status, Status::Mismatch(_)),
                reached,
                "{:?}: --compiler\n{}",
                cc.flags,
                describe(&r)
            );
        }
    }
    for cc in [&CLANG_M0, &CLANG_M4] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        // clang's build keeps the unit's check in every function: not a difference, and
        // not proved where GCC would have left none.
        let flags = ["-Os", "-g", "-grecord-command-line", all, "-DNO_PROTECTOR", "-DREGION"];
        let r = report(cc, &flags, &region, None);
        for f in &r.funcs {
            let reached = matches!(&*f.name, "after" | "inner_popped" | "declared");
            assert_eq!(
                matches!(f.status, Status::Inconclusive(_)),
                reached,
                "{:?}: the pragma ignored\n{}",
                cc.flags,
                describe(&r)
            );
            assert_eq!(f.status == Status::Proved, !reached, "{}", describe(&r));
        }
    }
}

/// A replacement of a text (`from`, `to`).
type Replace = (&'static str, &'static str);

/// A change to the text of a function.
type Edit = Box<dyn Fn(&str) -> String>;

/// Wrong protector code is a difference: the canary checked against bytes a callee may write,
/// the canary kept inside an object the callee is given, another object taken for the guard,
/// something else stored as the canary, and the canary overwritten after a store through a
/// pointer.
#[test]
fn stack_protector_mutants() {
    if !have(&GCC_M0) {
        return;
    }
    let src = corpus("protector.c");
    let flags = ["-Os", "-fstack-protector-all", "-g"];
    let mutants: [(&str, &str, Edit); 5] = [
        (
            "the canary is read back from inside buf",
            "buffer",
            Box::new(|f| replace_nth(f, "ldr\tr3, [sp, #20]", "ldr\tr3, [sp, #4]", 0)),
        ),
        (
            "the canary is kept inside buf",
            "buffer",
            Box::new(|f| {
                let f = replace_nth(f, "str\tr3, [sp, #20]", "str\tr3, [sp, #8]", 0);
                replace_nth(&f, "ldr\tr3, [sp, #20]", "ldr\tr3, [sp, #8]", 0)
            }),
        ),
        (
            "another object is the guard",
            "calls",
            Box::new(|f| replace_nth(f, ".word\t__stack_chk_guard", ".word\tother_guard", 0)),
        ),
        (
            "the argument is stored as the canary",
            "calls",
            Box::new(|f| replace_nth(f, "str\tr3, [sp, #4]", "str\tr0, [sp, #4]", 0)),
        ),
        (
            "the value stored through the pointer also overwrites the canary",
            "put",
            Box::new(|f| replace_nth(f, "str\tr1, [r0]", "str\tr1, [r0]\n\tstr\tr1, [sp, #4]", 0)),
        ),
    ];
    for (what, victim, edit) in &mutants {
        let image = build_edited(&GCC_M0, &src, &flags, |t| in_function(t, victim, edit));
        let r = check(&image, &src);
        assert!(
            matches!(func(&r, victim).status, Status::Mismatch(_)),
            "{what}: {victim}\n{}",
            describe(&r)
        );
        for f in r.funcs.iter().filter(|f| f.name != *victim) {
            assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(&r));
        }
    }
}

/// A protected function that changes the guard itself aborts where its check finds it
/// changed, as the build with `-fstack-protector-all` means: proved where the options are
/// recorded, never where they are not (whether the source means the check is not known).
#[test]
fn stack_protector_guard_written() {
    let src = corpus("protector_writes.c");
    for cc in ALL {
        if !have(cc) {
            continue;
        }
        let mut flags = vec!["-Os", "-fstack-protector-all"];
        flags.extend(recorded(cc));
        let r = check(&build(cc, &src, &flags), &src);
        for f in &r.funcs {
            assert_eq!(
                f.status,
                Status::Proved,
                "{} {:?}: {}\n{}",
                cc.name,
                cc.flags,
                f.name,
                describe(&r)
            );
        }
        // (Nothing recorded: see `cc_cache::output`.)
        let r = check(&build(cc, &src, &["-Os", "-fstack-protector-all", "-g0"]), &src);
        for f in &r.funcs {
            assert!(
                matches!(f.status, Status::Inconclusive(_)),
                "{} {:?}: {}\n{}",
                cc.name,
                cc.flags,
                f.name,
                describe(&r)
            );
        }
    }
}

/// Link `units` (compiled with the compiler given, each with its flags) into an executable
/// for the core of the first.
fn link(units: &[(&Cc, &str, &[&str])]) -> Image {
    link_with(units, &[])
}

/// `link`, with more options for the linker.
fn link_with(units: &[(&Cc, &str, &[&str])], ld: &[&str]) -> Image {
    link_patched(units, ld, &|b| b)
}

/// `link_with`, the linked file's bytes changed by `patch` before they are loaded.
fn link_patched(units: &[(&Cc, &str, &[&str])], ld: &[&str], patch: &dyn Fn(Vec<u8>) -> Vec<u8>) -> Image {
    let mut objs = Vec::new();
    for (cc, file, flags) in units {
        let obj = unique("o");
        let out = cc_cache::output(
            Command::new(cc.name)
                .args(cc.flags)
                .args(["-w", "-c"])
                .args(*flags)
                .arg(corpus(file))
                .arg("-o")
                .arg(&obj),
        )
        .unwrap();
        assert!(out.status.success(), "{file}: {}", String::from_utf8_lossy(&out.stderr));
        objs.push(obj);
    }
    let elf = unique("elf");
    let cpu = units[0].0.flags.iter().find(|f| f.starts_with("-mcpu=")).unwrap();
    let out = Command::new("arm-none-eabi-gcc")
        .args([cpu, "-mthumb", "-nostdlib", "-Wl,-Ttext=0x8000", "-Wl,-e,_start"])
        .args(ld)
        .args(&objs)
        .arg("-o")
        .arg(&elf)
        .output()
        .unwrap();
    assert!(out.status.success(), "link: {}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&patch(std::fs::read(&elf).unwrap())).expect("load ELF");
    for o in objs.iter().chain([&elf]) {
        let _ = std::fs::remove_file(o);
    }
    image
}

/// A firmware that defines `__stack_chk_guard` as a plain global and `__stack_chk_fail` as a
/// function of its own (Trezor One): functions storing through pointers and making calls are
/// proved, with nothing assumed of the guard, a function that changes the guard calls
/// `__stack_chk_fail` where its check fails, as the build means, and wrong values and
/// arguments are differences.
#[test]
fn stack_protector_defined_by_the_program() {
    let src = corpus("protector_fw.c");
    for cc in [&GCC_M3, &GCC_M4, &CLANG_M3] {
        if !have(cc) || !have(&GCC_M3) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let build = |m: &str| {
                let d = format!("-DMUTANT={m}");
                let mut flags = vec![opt, "-fstack-protector-all", d.as_str()];
                flags.extend(recorded(cc));
                let units: [(&Cc, &str, &[&str]); 2] =
                    [(cc, "protector_fw.c", &flags), (&GCC_M3, "protector_rt.c", &["-Os"])];
                let image = link(&units);
                let srcs = [src.clone()];
                let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(&image)).expect("parse C");
                let mut opts = Options::default();
                opts.work_limit = 30_000;
                opts.jobs = 2;
                verify(&prog, &image, &opts)
            };
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = build("0");
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
                assert!(f.assumes.is_empty(), "{what}\n{}", describe(&r));
            }
            for (m, victim) in [("1", "bn_one"), ("2", "stored_then_called")] {
                let r = build(m);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{what} mutant {m}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// A call is the call of the symbol at the address called: `memcpy` and `memset` that are
/// weak wrappers tail-jumping to compiler_builtins' mangled routines (an image linked with
/// Rust), and `explicit_bzero` jumping to `bzero`, are the functions the source calls, and
/// the `memset` a compiler calls for `T x[1] = {0}` is that `memset`.  A wrong callee is
/// still a difference, and a wrapper that goes to the wrong routine is a library function
/// that differs.
#[test]
fn calls_through_tail_call_wrappers() {
    let src = corpus("thunk_prog.c");
    for (cc, rt) in [
        (&GCC_M0, &GCC_M0),
        (&GCC_M4, &GCC_M4),
        (&CLANG_M0, &GCC_M0),
        (&CLANG_M4, &GCC_M4),
    ] {
        if !have(cc) || !have(rt) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let build = |m: &str| {
                let d = format!("-DMUTANT={m}");
                // (The routines doing the work stand for Rust code: no source, built with GCC
                // as loops.)
                let units: [(&Cc, &str, &[&str]); 3] = [
                    (cc, "thunk_prog.c", &[opt, &d]),
                    (
                        rt,
                        "thunk_rt.c",
                        &["-Os", "-ffreestanding", "-fno-tree-loop-distribute-patterns"],
                    ),
                    (rt, "thunks.S", &[&d]),
                ];
                let image = link(&units);
                let srcs = [src.clone()];
                let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(&image)).expect("parse C");
                let mut opts = Options::default();
                opts.work_limit = 30_000;
                opts.jobs = 2;
                verify(&prog, &image, &opts)
            };
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = build("0");
            for f in r.funcs.iter().filter(|f| f.library.is_none()) {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            assert!(
                r.funcs.iter().all(|f| !matches!(f.status, Status::Mismatch(_))),
                "{what}\n{}",
                describe(&r)
            );
            for (m, victim) in [("1", "clear"), ("2", "wipe"), ("3", "memset")] {
                let r = build(m);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{what} mutant {m}\n{}",
                    describe(&r)
                );
            }
            // (The branch to the weak memset as the assembler misencodes it for ARMv6-M, see
            // thunks.S: the image's bzero does not clear the block, and nothing resting on it
            // is proved.)
            if rt.flags.contains(&"-mcpu=cortex-m0plus") {
                let r = build("4");
                assert!(
                    matches!(func(&r, "explicit_bzero").status, Status::Mismatch(_))
                        && !matches!(func(&r, "wipe").status, Status::Proved),
                    "{what} mutant 4\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// A static function whose callers each pass the length of an array of their own
/// (`sizeof (a) / sizeof (a)[0]`) is verified for those lengths, as the compilers compile it
/// (GCC's loops over the array become do-while loops).  A caller passing another length, and
/// a function that skips an element, are still differences.
#[test]
fn static_function_fitted_to_array_lengths() {
    let src = corpus("specialised.c");
    for cc in [&GCC_M0, &GCC_M4, &CLANG_M0, &CLANG_M4] {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            let given = func(&r, "erase_areas").given.clone();
            assert_eq!(
                given.as_deref(),
                Some("for areas != 0 (an object's address), area_count in {2, 4}: all callers"),
                "{what}"
            );
            for (m, victim) in [(1, "erase_device"), (2, "erase_areas")] {
                let d = format!("-DMUTANT={m}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{what} mutant {m}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// Accesses to peripheral registers at an address read from memory are the source's where
/// the path or the assumptions make the addresses equal: an index the branch taken fixes
/// (the binary uses a constant offset), a pointer kept across a store of another type (the
/// source reads it again).  An access to another register, and a base address kept across
/// a store that may change it, are still differences.
#[test]
fn registers_at_addresses_read_from_memory() {
    let src = corpus("rebase.c");
    for cc in ALL {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2", "-O0"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            for (m, victim) in [(1, "stall_set"), (2, "poll")] {
                let d = format!("-DMUTANT={m}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{what} mutant {m}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// A register reached through a handle's `Instance` pointer, which the source compares with
/// each stream's address: on the path where it equals one, the binary addresses the register
/// with that constant (GCC -O2), and that is the source's access, not one to a peripheral
/// register the source does not touch (the STM32H7 HAL's `HAL_DMA_Start_IT`).  Writing the
/// count to the first stream whatever the stream, one more read of a register, a register
/// read once where a `volatile uint32_t *` argument is read twice, and ordinary memory read
/// once across a store that may change it are differences; so is the folded path reading
/// another stream's register.
#[test]
fn registers_of_a_handle_compared_with_constants() {
    let src = corpus("dmahandle.c");
    for cc in ALL {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            for (m, victim) in [(1, "start_it"), (2, "start_it"), (3, "twice"), (4, "reread")] {
                let d = format!("-DMUTANT={m}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{what} mutant {m}\n{}",
                    describe(&r)
                );
            }
        }
    }
    if !have(&GCC_M4) {
        return;
    }
    // GCC -O2 for the M4 gives each stream's path its constant register address; the path of
    // the first stream (CR at base + 16) reads the second stream's CR instead.
    // (Older GCC releases keep the handle's register pointer on every path; there is no such
    // path to edit then.)
    let shaped = std::cell::Cell::new(true);
    let image = build_edited(&GCC_M4, &src, &["-O2"], |t| {
        in_function(t, "start_it", |f| {
            if !f.contains("[r2, #16]") {
                shaped.set(false);
                // (A comment, so that the build goes through; the result is not looked at.)
                return format!("{f}\t@ not edited\n");
            }
            replace_nth(f, "[r2, #16]", "[r2, #40]", 0)
        })
    });
    if !shaped.get() {
        eprintln!("skipping the edited path: this GCC does not give each stream its constant address");
        return;
    }
    let r = check(&image, &src);
    assert!(
        matches!(func(&r, "start_it").status, Status::Mismatch(_)),
        "the first stream's path reads another stream's register\n{}",
        describe(&r)
    );
}

/// Verify `image` against `src` with `-ftrivial-auto-var-init=` given as `init` (None: what
/// the image records).
fn check_init(image: &Image, src: &Path, init: Option<&str>) -> Report {
    let srcs = [src.to_path_buf()];
    let mut copts = cverif::c::Options::for_image(image);
    copts.auto_var_init = init.map(|i| cverif::c::AutoVarInit::parse(i).unwrap());
    let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    verify(&prog, image, &opts)
}

/// Code built with `-ftrivial-auto-var-init=zero` or `=pattern` fills the locals the source
/// leaves uninitialised, a variable-length array with a call to `memset` (trezor-crypto's
/// `b58tobin`): proved, the option read from GCC's debug information (clang records no
/// options: given to cverif).
#[test]
fn trivial_auto_var_init() {
    let src = corpus("autoinit.c");
    for cc in ALL {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            for init in ["zero", "pattern"] {
                let flag = format!("-ftrivial-auto-var-init={init}");
                let image = build(cc, &src, &[opt, "-g", &flag]);
                let given = (cc.name == "clang").then_some(init);
                let r = check_init(&image, &src, given);
                for f in &r.funcs {
                    assert_eq!(
                        f.status,
                        Status::Proved,
                        "{} {:?} {opt} {flag}\n{}",
                        cc.name,
                        cc.flags,
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// A wrong fill is a difference: another byte in a variable-length array, a call of another
/// function in place of `memset`, another value in a variable clang fills, and a fill the build
/// did not make (or no fill where it made one).
#[test]
fn trivial_auto_var_init_mutants() {
    let src = corpus("autoinit.c");
    let mutants: [(&Cc, &str, &str, &str, Edit); 5] = [
        (
            &GCC_M3,
            "zero",
            "the array is filled with ones",
            "vla",
            Box::new(|t| in_function(t, "vla", |f| replace_nth(f, "movs\tr1, #0", "movs\tr1, #1", 0))),
        ),
        (
            &GCC_M3,
            "pattern",
            "the array is filled with zeros",
            "vla",
            Box::new(|t| in_function(t, "vla", |f| replace_nth(f, "movs\tr1, #254", "movs\tr1, #0", 0))),
        ),
        (
            &GCC_M3,
            "zero",
            "the array is copied, not filled",
            "vla",
            Box::new(|t| in_function(t, "vla", |f| replace_nth(f, "bl\tmemset", "bl\tmemmove", 0))),
        ),
        (
            &CLANG_M3,
            "zero",
            "the variable declared in the loop is given one",
            "in_loop",
            Box::new(|t| replace_nth(t, "movne\tr0, #0", "movne\tr0, #1", 0)),
        ),
        (
            &CLANG_M3,
            "pattern",
            "the scalar is given zero",
            "scalar",
            Box::new(|t| replace_nth(t, "moveq.w\tr0, #-1", "moveq.w\tr0, #0", 0)),
        ),
    ];
    for (cc, init, what, victim, edit) in &mutants {
        if !have(cc) {
            continue;
        }
        let flag = format!("-ftrivial-auto-var-init={init}");
        let image = build_edited(cc, &src, &["-Os", "-g", &flag], edit);
        let given = (cc.name == "clang").then_some(*init);
        let r = check_init(&image, &src, given);
        assert!(
            matches!(func(&r, victim).status, Status::Mismatch(_)),
            "{} {init}: {what}: {victim}\n{}",
            cc.name,
            describe(&r)
        );
    }
    if !have(&GCC_M3) {
        return;
    }
    // Without the option the binary has a call the source does not make; the source does not
    // fill what the build left alone.
    let image = build(&GCC_M3, &src, &["-Os", "-g", "-ftrivial-auto-var-init=zero"]);
    let r = check_init(&image, &src, Some("uninitialized"));
    assert!(
        matches!(func(&r, "vla").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    let image = build(&GCC_M3, &src, &["-Os", "-g"]);
    let r = check_init(&image, &src, Some("zero"));
    assert!(
        matches!(func(&r, "vla").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// A pure library function called twice with the same arguments over unchanged memory is
/// one call in the binary (or two, where the compiler does not know the function); a value
/// reused across a store, a call or other arguments, and calls made in another order or
/// after a store, are differences.
#[test]
fn pure_library_calls() {
    let src = corpus("pure.c");
    let good = [
        "scrambled",
        "twice_cmp",
        "chr",
        "mc",
        "stale",
        "swapped",
        "across",
        "late",
        "local_buf",
        "order",
        "keep",
        "clobbered",
    ];
    let mutants = [
        (1, "stale"),
        (2, "swapped"),
        (3, "across"),
        (4, "late"),
        (5, "local_buf"),
        (6, "order"),
        (7, "clobbered"),
    ];
    for cc in ALL {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            for extra in [&[][..], &["-fno-builtin"][..]] {
                let flags: Vec<&str> = [opt].iter().chain(extra).copied().collect();
                let r = check(&build(cc, &src, &flags), &src);
                for name in good {
                    assert_eq!(
                        func(&r, name).status,
                        Status::Proved,
                        "{name}: {} {:?} {flags:?}\n{}",
                        cc.name,
                        cc.flags,
                        describe(&r)
                    );
                }
                // (What the binary's calls of strlen rely on is the code of the routine
                // linked in, verified: the result rests on it, proved.)
                assert!(
                    (func(&r, "scrambled").modulo.iter()).any(|m| m.0 == "strlen" && m.1 == "PROVED"),
                    "{}",
                    describe(&r)
                );
            }
            for (n, victim) in mutants {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{} {:?} {opt} mutant {n}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
        }
    }
}

/// A value loaded before a call of a pure library function is used after it (the function
/// writes no memory): proved under the named assumption.  A value kept across a call of
/// another function, or across a store that may change it, is a difference.
#[test]
fn pure_library_calls_write_nothing() {
    let src = corpus("purekeep.c");
    let good = [
        "vendor_request",
        "render",
        "same_name",
        "across_call",
        "across_store",
        "local_keep",
        "local_across",
    ];
    let mutants = [(1, "across_call"), (2, "across_store"), (3, "local_across")];
    for cc in [&GCC_M3, &GCC_M4, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let r = check(&build(cc, &src, &[opt]), &src);
            for name in good {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{name}: {} {:?} {opt}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
            assert!(
                (func(&r, "vendor_request").modulo.iter()).any(|m| m.0 == "strlen" && m.1 == "PROVED"),
                "{}",
                describe(&r)
            );
            for (n, victim) in mutants {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{} {:?} {opt} mutant {n}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
        }
    }
}

/// An array cleared by its initialiser that GCC clears with a call of `memset`, next to
/// variable-length arrays the source clears with `memset` (issue #87): the first call is the
/// initialiser's, the source's own calls are the others; proved with and without
/// `-ftrivial-auto-var-init=zero` (which clears each array once more), with every compiler.
/// Clearing too few bytes (with either routine), another place or with another byte, and
/// leaving the variable-length array as it was are differences.
#[test]
fn cleared_array_next_to_cleared_vla() {
    let src = corpus("zero_vla.c");
    for cc in ALL.into_iter().chain([&GCC_M33]) {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            for init in [None, Some("-ftrivial-auto-var-init=zero")] {
                let flags: Vec<&str> = [opt, "-g"].into_iter().chain(init).collect();
                let r = check_init(&build(cc, &src, &flags), &src, None);
                for f in &r.funcs {
                    assert_eq!(
                        f.status,
                        Status::Proved,
                        "{} {:?} {flags:?}\n{}",
                        cc.name,
                        cc.flags,
                        describe(&r)
                    );
                }
            }
        }
    }
    if !have(&GCC_M3) {
        return;
    }
    let mutants: [(&str, Edit); 4] = [
        (
            "the array is cleared four bytes short",
            Box::new(|f| replace_nth(f, "movs\tr2, #32", "movs\tr2, #28", 0)),
        ),
        (
            "the clearing starts four bytes on",
            Box::new(|f| replace_nth(f, "mov\tr0, r7", "adds\tr0, r7, #4", 0)),
        ),
        (
            "the array is filled with ones",
            Box::new(|f| replace_nth(f, "movs\tr1, #0", "movs\tr1, #1", 0)),
        ),
        (
            "the variable-length array is not cleared",
            Box::new(|f| replace_nth(f, "bl\tmemset", "nop", 1)),
        ),
    ];
    for (what, edit) in &mutants {
        let image = build_edited(&GCC_M3, &src, &["-Os"], |t| in_function(t, "one", edit));
        let r = check_init(&image, &src, None);
        assert!(
            matches!(func(&r, "one").status, Status::Mismatch(_)),
            "{what}\n{}",
            describe(&r)
        );
    }
    // clang clears with `__aeabi_memclr4`: four bytes short.
    if have(&CLANG_M0) {
        let image = build_edited(&CLANG_M0, &src, &["-Os"], |t| {
            replace_nth(t, "movs\tr1, #32", "movs\tr1, #28", 0)
        });
        let r = check_init(&image, &src, None);
        assert!(
            matches!(func(&r, "one").status, Status::Mismatch(_)),
            "{}",
            describe(&r)
        );
    }
}

/// Under `-ftrivial-auto-var-init=`, GCC fills each fixed-size local declared without an
/// initialiser with a call of `memset` where it is declared, then a variable-length array
/// with another (#91, SPHINCS+'s `SPX_thash`): the first calls are the locals' fills, the
/// last the source's.  (clang's fills are the source's initialisers.)  A fill beyond the
/// local, one made after the local is given a value, another pattern where clang fills, and
/// a variable-length array left unfilled are differences.
#[test]
fn auto_filled_locals_next_to_a_vla() {
    let src = corpus("autoinit_vla.c");
    for cc in ALL.into_iter().chain([&GCC_M33]) {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            for init in ["zero", "pattern"] {
                let flag = format!("-ftrivial-auto-var-init={init}");
                let given = (cc.name == "clang").then_some(init);
                let r = check_init(&build(cc, &src, &[opt, "-g", &flag]), &src, given);
                for f in &r.funcs {
                    assert_eq!(
                        f.status,
                        Status::Proved,
                        "{} {:?} {opt} {flag}\n{}",
                        cc.name,
                        cc.flags,
                        describe(&r)
                    );
                }
            }
        }
    }
    let mutants: [(&Cc, &str, &str, &str, Edit); 5] = [
        (
            &GCC_M3,
            "given",
            "the local's fill is four bytes longer, over the saved registers",
            "zero",
            Box::new(|f| replace_nth(f, "movs\tr2, #32", "movs\tr2, #36", 0)),
        ),
        (
            &GCC_M3,
            "given",
            "the local's fill starts four bytes on, over the saved registers",
            "zero",
            Box::new(|f| replace_nth(f, "mov\tr0, r7", "adds\tr0, r7, #4", 0)),
        ),
        (
            &GCC_M3,
            "given",
            "the local is filled after it is given a value",
            "zero",
            Box::new(|f| {
                let f = replace_nth(f, "\tstrb\tr5, [r7, #5]\n", "", 0);
                replace_nth(&f, "\tmovs\tr2, #32\n", "\tstrb\tr5, [r7, #5]\n\tmovs\tr2, #32\n", 0)
            }),
        ),
        (
            &GCC_M3,
            "one",
            "the variable-length array is not filled",
            "zero",
            Box::new(|f| replace_nth(f, "bl\tmemset", "nop", 1)),
        ),
        (
            &CLANG_M3,
            "one",
            "clang fills the local with zeros",
            "pattern",
            Box::new(|f| replace_nth(f, "movs\tr2, #255", "movs\tr2, #0", 0)),
        ),
    ];
    for (cc, victim, what, init, edit) in &mutants {
        if !have(cc) {
            continue;
        }
        let flag = format!("-ftrivial-auto-var-init={init}");
        // (clang's assembly labels its functions with a comment: its first fill is `one`'s.)
        let image = build_edited(cc, &src, &["-Os", "-g", &flag], |t| {
            if cc.name == "clang" {
                edit(t)
            } else {
                in_function(t, victim, edit)
            }
        });
        let given = (cc.name == "clang").then_some(*init);
        let r = check_init(&image, &src, given);
        assert!(
            matches!(func(&r, victim).status, Status::Mismatch(_)),
            "{} {init}: {what}: {victim}\n{}",
            cc.name,
            describe(&r)
        );
    }
}

/// Initialisers and copies the compiler makes library calls of: a large local cleared with
/// `= {0}`, one copied from a constant template, and a short constant copy GCC calls where
/// it may not access memory unaligned (while the source's next call is a copy too) are
/// proved, inline or as calls; clearing too little, a template that differs, and a copy
/// from the wrong place or of too few bytes are differences.
#[test]
fn initialisers_as_calls() {
    let src = corpus("initcalls.c");
    let good = ["read_start", "send_features", "ble_write"];
    let mutants = [
        (1, "read_start"),
        (2, "send_features"),
        (3, "ble_write"),
        (4, "ble_write"),
    ];
    for (cc, extra) in [
        (&GCC_M3, &[][..]),
        (&GCC_M4, &["-mno-unaligned-access"][..]),
        (&GCC_M0, &[][..]),
    ] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let flags: Vec<&str> = [opt].iter().chain(extra).copied().collect();
            let r = check(&build(cc, &src, &flags), &src);
            for name in good {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{name}: {} {:?} {flags:?}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
            for (n, victim) in mutants {
                let d = format!("-DMUTANT={n}");
                let mut f = flags.clone();
                f.push(&d);
                let r = check(&build(cc, &src, &f), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{} {:?} {flags:?} mutant {n}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
        }
    }
}

/// A static function inlined everywhere in its unit (no symbol) is not compared with another
/// unit's static function of the same name that has one, whether or not that unit's source
/// is given; the other unit's is compared with its own source, and a wrong one is a
/// difference.
#[test]
fn statics_of_other_units() {
    let (a, b) = (corpus("statics_a.c"), corpus("statics_b.c"));
    for cc in [&GCC_M3, &GCC_M4] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            for mutant in ["-DMUTANT=0", "-DMUTANT=1"] {
                let image = link(&[(cc, "statics_a.c", &[opt]), (cc, "statics_b.c", &[opt, mutant])]);
                let only_a = {
                    let srcs = [a.clone()];
                    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(&image)).expect("parse C");
                    let mut opts = Options::default();
                    opts.work_limit = 30_000;
                    opts.jobs = 2;
                    verify(&prog, &image, &opts)
                };
                assert!(
                    only_a.funcs.iter().all(|f| f.name != "erase_sector"),
                    "{opt} {mutant}\n{}",
                    describe(&only_a)
                );
                assert_eq!(func(&only_a, "flash_area_erase_bulk").status, Status::Proved);
                let both = {
                    let srcs = [a.clone(), b.clone()];
                    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(&image)).expect("parse C");
                    let mut opts = Options::default();
                    opts.work_limit = 30_000;
                    opts.jobs = 2;
                    verify(&prog, &image, &opts)
                };
                let es: Vec<_> = both.funcs.iter().filter(|f| f.name == "erase_sector").collect();
                assert_eq!(es.len(), 1, "{opt} {mutant}\n{}", describe(&both));
                if mutant.ends_with('0') {
                    assert_eq!(es[0].status, Status::Proved, "{opt}\n{}", describe(&both));
                } else {
                    assert!(
                        matches!(es[0].status, Status::Mismatch(_)),
                        "{opt}\n{}",
                        describe(&both)
                    );
                }
            }
        }
    }
}

/// GCC's identical code folding: a caller that calls the kept function where the source
/// calls the one folded into it is proved; a call of a function whose body differs (in a
/// constant, in a string literal) and a call with other arguments are differences.
#[test]
fn identical_code_folding() {
    let src = corpus("icf.c");
    let mutants = [(1, "check_value"), (2, "check_value"), (3, "__assert_impl")];
    for cc in [&GCC_M3, &GCC_M4] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let r = check(&build(cc, &src, &[opt]), &src);
            for name in ["__assert_impl", "check_value"] {
                assert_eq!(func(&r, name).status, Status::Proved, "{name} {opt}\n{}", describe(&r));
            }
            assert!(
                func(&r, "__assert_impl")
                    .modulo
                    .iter()
                    .any(|m| m.0 == "system_exit_fatal"),
                "{opt}\n{}",
                describe(&r)
            );
            for (n, victim) in mutants {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{opt} mutant {n}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// Not verified because the binary calls a routine of the atomic library (GCC's code for a
/// core without exclusive access) whose code is not in the input: nothing says what the call
/// does.
fn unlinked_atomic(f: &cverif::verify::FuncReport) -> bool {
    matches!(&f.status, Status::Unsupported(m)
        if (m.contains("__atomic_") || m.contains("__sync_")) && m.contains("whose code is not in the input"))
}

/// Atomic built-ins (GCC's `__atomic_*`, `__sync_*`, C11's `<stdatomic.h>`), with each
/// compiler's barriers, exclusive-access loops and atomic library calls, are proved; a weaker
/// memory order than the source's (a barrier missing), and code edited to drop a barrier,
/// store the wrong value or move a plain store past the barrier that publishes it, are
/// differences.
#[test]
fn atomics() {
    let src = corpus("atomic.c");
    for cc in ALL {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in &r.funcs {
                assert!(
                    f.status == Status::Proved || unlinked_atomic(f),
                    "{} {:?} {opt}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
            for (n, victim) in [
                (1, "ld"),
                (2, "st"),
                (3, "xch"),
                (4, "addf"),
                (5, "cas"),
                (6, "publish"),
            ] {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                let f = func(&r, victim);
                assert!(
                    matches!(f.status, Status::Mismatch(_)) || unlinked_atomic(f),
                    "{} {:?} {opt} mutant {n}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
        }
    }
    // Edited code: the barrier after a sequentially consistent store dropped, `fetch_add`
    // storing the difference, the plain store moved past the release barrier, and the
    // store-exclusive's result not tested (no loop: still the same single-threaded run, so
    // not a difference; the store exclusive to another object is not modelled).
    if !have(&GCC_M3) {
        return;
    }
    let mutants: [(&str, Edit); 3] = [
        ("st", Box::new(|t: &str| replace_nth(t, "\tdmb\tish\n", "", 1))),
        ("fadd", Box::new(|t: &str| replace_nth(t, "\tadd\t", "\tsub\t", 0))),
        (
            "publish",
            Box::new(|t: &str| {
                // `dmb; str x` with the plain store of `data` put after the barrier.
                let at = t.find("\tstr\t").expect("a store");
                let line_end = at + t[at..].find('\n').unwrap() + 1;
                let store = &t[at..line_end];
                let rest = format!("{}{}", &t[..at], &t[line_end..]);
                replace_nth(&rest, "\tdmb\tish\n", &format!("\tdmb\tish\n{store}"), 0)
            }),
        ),
    ];
    for (victim, edit) in &mutants {
        let r = check(
            &build_edited(&GCC_M3, &src, &["-Os"], |t| in_function(t, victim, edit)),
            &src,
        );
        assert!(
            matches!(func(&r, victim).status, Status::Mismatch(_)),
            "edited {victim}\n{}",
            describe(&r)
        );
    }
}

/// The same atomic built-ins on ARMv8-M (Cortex-M33, Cortex-M23), where GCC's code uses
/// load-acquire and store-release (`lda`, `stl`, `ldaex`, `stlex`) instead of barriers: proved,
/// and a weaker memory order, or a load-acquire or store-release edited into a plain access,
/// are differences.
#[test]
fn atomics_armv8m() {
    let src = corpus("atomic.c");
    for cc in [&GCC_M33, &GCC_M23] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in &r.funcs {
                assert_eq!(
                    f.status,
                    Status::Proved,
                    "{} {:?} {opt}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
            for (n, victim) in [
                (1, "ld"),
                (2, "st"),
                (3, "xch"),
                (4, "addf"),
                (5, "cas"),
                (6, "publish"),
            ] {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{} {:?} {opt} mutant {n}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
        }
    }
    if !have(&GCC_M33) {
        return;
    }
    // Edited code: the acquire load of `tas` made a plain load-exclusive, its release store
    // a plain store-exclusive, the store-release of `st` a plain store, the acquire load
    // of `lda` a plain load.
    let mutants: [(&str, Edit); 4] = [
        ("tas", Box::new(|t: &str| replace_nth(t, "\tldaexb\t", "\tldrexb\t", 0))),
        ("tas", Box::new(|t: &str| replace_nth(t, "\tstlexb\t", "\tstrexb\t", 0))),
        ("st", Box::new(|t: &str| replace_nth(t, "\tstl\t", "\tstr\t", 0))),
        ("lda", Box::new(|t: &str| replace_nth(t, "\tlda\t", "\tldr\t", 0))),
    ];
    for (victim, edit) in &mutants {
        let r = check(
            &build_edited(&GCC_M33, &src, &["-Os"], |t| in_function(t, victim, edit)),
            &src,
        );
        assert!(
            matches!(func(&r, victim).status, Status::Mismatch(_)),
            "edited {victim}\n{}",
            describe(&r)
        );
    }
}

/// trezor-crypto's SHA-256 compression function (rounds in loops, -O3, the stack protector)
/// and SHA-512's double-word arithmetic are proved within the test budget, without the
/// solver deciding a whole hash: the C side's rotations meet `ror` after any number of rounds,
/// the extracts of the state are not walked once per path through the rounds, and 64-bit
/// additions done in halves meet the source's.  A wrong rotation, a wrong schedule word late
/// in the rounds and a wrong 64-bit sum are differences.
#[test]
fn sha2_rounds() {
    let src = corpus("sha2.c");
    // (Trezor One's core and level.  Other cores and levels schedule the rounds so that the
    // state at return is still left to the solver: not proved yet.)
    for cc in [&GCC_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        // (trezor-crypto's sha2.c is built at -O3.  At -Os the rounds stay a loop whose
        // state at return the solver is left to decide: not proved yet.)
        for opt in ["-O3", "-O2"] {
            let flags = [opt, "-fstack-protector-all", "-g", "-DMUTANT=0"];
            let r = check(&build(cc, &src, &flags), &src);
            for f in &r.funcs {
                assert_eq!(
                    f.status,
                    Status::Proved,
                    "{} {:?} {opt}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
            for (n, victim) in [
                (1, "sha256_Transform"),
                (2, "sha256_Transform"),
                (3, "sha512_t1"),
                (4, "sha512_t1"),
            ] {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{} {:?} {opt} mutant {n}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
        }
    }
}

/// trezor-crypto's sha256_Raw (Init, Update and Final inlined, -O3, the stack protector):
/// the left-over bytes are copied into the context's buffer by a `memcpy`, after which the
/// compiler keeps the bit count it knows, which lies outside the copied range.  A copy or
/// fill writes only its destination range: bytes of the object before it, and after the
/// greatest end the path allows, keep their values on both sides.  A word inside the copied
/// range kept from before the copy, and a copy whose length may reach the kept value, are
/// differences.
#[test]
fn copy_into_part_of_a_local() {
    let src = corpus("sha2raw.c");
    for cc in [&GCC_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-O3", "-O2"] {
            let flags = [opt, "-fstack-protector-all", "-g", "-DMUTANT=0"];
            let r = check(&build(cc, &src, &flags), &src);
            for name in ["below", "reaching"] {
                assert_eq!(func(&r, name).status, Status::Proved, "{opt}\n{}", describe(&r));
            }
            assert!(
                !matches!(func(&r, "sha256_Raw").status, Status::Mismatch(_)),
                "{opt}\n{}",
                describe(&r)
            );
            for (n, victim) in [(1, "sha256_Raw"), (2, "reaching"), (3, "reaching")] {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, "-fstack-protector-all", "-g", &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{opt} mutant {n}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// Issue #77: a store into an object, then a `memcpy` or `memset` into a later part of it,
/// into another object, or over part of a stored word, then a read of the stored bytes: the
/// copy writes its destination range only, and the compiler keeps the stored value in a
/// register (KeepKey's `webusb_control_vendor_request` fills a header, then copies its
/// payload after it).  Proved; a binary that loses the store (returns the byte from before
/// it, or 0), keeps a value across a copy that may overwrite it (one that starts at it,
/// below it, anywhere, or covers it), or returns another byte of the word is a difference.
#[test]
fn store_kept_across_a_copy_after_it() {
    let src = corpus("copy_after_store.c");
    let all = [
        "cp_above",
        "cp_other",
        "set_above",
        "hdr",
        "cp_at",
        "cp_below",
        "cp_anywhere",
        "set_below",
        "cp_fixed",
        "cp_covers",
        "cp_word",
    ];
    let mutants = [
        (1, "cp_above"),
        (2, "set_above"),
        (3, "hdr"),
        (4, "hdr"),
        (5, "cp_at"),
        (6, "cp_below"),
        (7, "cp_anywhere"),
        (8, "set_below"),
        (9, "cp_covers"),
        (10, "cp_word"),
    ];
    for cc in [&GCC_M3, &GCC_M0, &CLANG_M3, &CLANG_M0] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=0"]), &src);
            for name in all {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{} {opt} {name}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
            for (n, victim) in mutants {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{} {opt} mutant {n}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
        }
    }
}

/// Issue #85: a pointer formed by a step forward of a constant (`(struct str *)(buf + 36)`,
/// `&p->data`) is not null, nor at or below its base, one formed by a step back is not null,
/// and `p + n` is null exactly when `p` is: GCC deletes the tests (MicroPython's
/// `mp_obj_new_exception_msg`), clang tests `p == NULL` for `p + n == NULL`.  Proved; a binary
/// that drops the null test of a plain pointer, of a step of 0, of a step of a count that may
/// be 0, of an integer sum, or of a pointer formed on one arm of a branch only is a difference.
#[test]
fn null_test_after_a_constant_step() {
    let src = corpus("null_after_step.c");
    let all = [
        "new_msg",
        "new_msg_not",
        "member_addr",
        "member_step",
        "above_base",
        "plain",
        "step_zero",
        "step_back",
        "var_step",
        "int_sum",
        "one_arm",
    ];
    let mutants = [
        (1, "plain"),
        (2, "step_zero"),
        (3, "var_step"),
        (4, "int_sum"),
        (5, "one_arm"),
    ];
    for cc in [&GCC_M33, &GCC_M3, &GCC_M0, &CLANG_M3, &CLANG_M0] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=0"]), &src);
            for name in all {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{} {opt} {name}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
            for (n, victim) in mutants {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{} {opt} mutant {n}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
        }
    }
}

/// String copies, concatenations and formatting calls into global memory write only in a
/// range of it (`strncpy` and `snprintf` in their `n` bytes, the others from the destination
/// to the end of the global it is formed from), so what the function stored or loaded
/// outside it holds its value after the call (clang keeps a count it loaded across `strncpy`
/// into an element of the array before it: `subscript_of_an_inner_array`).  A binary that
/// keeps a value the call may change is a difference; one that keeps a value it cannot
/// change is proved (see the corpus file for each mutant).
#[test]
fn string_copies_into_the_world() {
    let src = corpus("strcopy_world.c");
    let all = [
        "cpy_members",
        "cpy_pointer",
        "ncpy_bytes",
        "snprintf_bytes",
        "sprintf_members",
        "stored",
        "cat_other",
        "with_n",
    ];
    let mutants = [
        (1, "cpy_members", true),
        (2, "cpy_members", false),
        (3, "cpy_pointer", true),
        (4, "ncpy_bytes", false),
        (5, "ncpy_bytes", true),
        (6, "snprintf_bytes", false),
        (7, "snprintf_bytes", true),
        (8, "sprintf_members", false),
        (9, "sprintf_members", true),
        (10, "stored", false),
        (11, "stored", true),
        (12, "cat_other", false),
        (13, "with_n", true),
    ];
    for cc in [&GCC_M3, &GCC_M0, &CLANG_M3, &CLANG_M0] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=0"]), &src);
            for name in all {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{} {opt} {name}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
            for (n, victim, wrong) in mutants {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                let st = &func(&r, victim).status;
                assert!(
                    if wrong {
                        matches!(st, Status::Mismatch(_))
                    } else {
                        // (Or not verified where it rests on what `snprintf` and `sprintf`
                        // write, whose code the object is not linked with.)
                        *st == Status::Proved
                            || matches!(st, Status::Inconclusive(m) if m.contains("whose code is not in the input"))
                    },
                    "{} {opt} mutant {n}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
        }
    }
}

/// Issue #84: `strcpy`, `strncpy`, `strcat`, `strncat`, `sprintf` and `snprintf` into a local
/// write nothing outside it, so a global loaded before them is the same after them (KeepKey's
/// `dsConfirm` tests `dschainId` twice around `strncat` into a local; GCC loads it once).
/// Proved; a binary that stores to the global between the tests, keeps a global across a
/// format with `%n` that writes it, keeps a byte of a global array across a copy into it,
/// keeps a byte read through a pointer that may point into the local copied into, or keeps a
/// byte at the destination of a `sprintf` is a difference.
#[test]
fn string_copies_into_a_local() {
    let src = corpus("strcopy_local.c");
    let all = [
        "ds_confirm",
        "cpy_cat",
        "with_n",
        "into_global",
        "escaped_local",
        "dst_bytes",
    ];
    let mutants = [
        (1, "ds_confirm"),
        (2, "with_n"),
        (3, "into_global"),
        (4, "escaped_local"),
        (5, "dst_bytes"),
    ];
    for cc in [&GCC_M3, &GCC_M0, &CLANG_M3, &CLANG_M0] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=0"]), &src);
            for name in all {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{} {opt} {name}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
            for (n, victim) in mutants {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{} {opt} mutant {n}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
        }
    }
}

/// trezor-crypto's bn_is_less (-O3, the stack protector): a comparison computed as a value
/// per limb, which GCC makes predicated moves, one path each way for each of them, when
/// merging the predicated instructions joins them all.  A wrong comparison is not proved.
#[test]
fn comparisons_as_values() {
    let src = corpus("bn_less.c");
    for cc in [&GCC_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-O3", "-O2"] {
            let r = check(&build(cc, &src, &[opt, "-fstack-protector-all", "-DMUTANT=0"]), &src);
            assert_eq!(func(&r, "bn_is_less").status, Status::Proved, "{opt}\n{}", describe(&r));
            for n in [1, 2] {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, "-fstack-protector-all", &d]), &src);
                // (Not proved.  A difference is reported only from the exploration path by
                // path, which runs out of budget before it reaches a path that shows it.)
                assert_ne!(
                    func(&r, "bn_is_less").status,
                    Status::Proved,
                    "{opt} mutant {n}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// Calls of the C library the compiler knows (issues #17, #35, #37): `strcmp(s, "")` as
/// `s[0]`, `strlen(s) == 0` as `s[0] == 0`, `strncmp` with a bound beyond a literal's
/// terminator as `strcmp`, the length of a string in an array less than its size, `strnlen`
/// at most its bound, `memcmp` of four bytes as a word, `memchr` writing nothing, `strncpy`
/// and `memcpy` into a local writing their destination only, a `memcpy` of length 0 still
/// called, `strlen` called again by the loop GCC makes of a recursion on swapped arguments,
/// and (issue #39) pure calls made in the other order, `sprintf` and `snprintf` folded to
/// `strcpy`, `memcpy` or stores, and a store dropped before a copy that overwrites it:
/// proved, under the named assumptions where the library's choice matters.  Comparing another
/// byte, taking a non-empty string for a longer one, a bound within the literal, a bound of a
/// trailing member, a `strnlen` taken below its bound, fewer bytes compared, a byte kept that
/// the copy may write, a copy to another place, a recursion on other arguments, results of
/// pure calls exchanged or one made before a store, another string copied, a string copied
/// whole where it does not fit or where the format is not `"%s"`, a copy without the
/// terminator and a store dropped next to the copy are differences.
#[test]
fn library_calls_folded() {
    let src = corpus("libcalls.c");
    let good = [
        "cmp_empty",
        "cmp_empty_first",
        "len_zero",
        "len_more",
        "ncmp_lit",
        "ncmp_short",
        "len_member",
        "len_local",
        "len_trailing",
        "nlen",
        "nlen_less",
        "selector",
        "is_sorted",
        "get_sn",
        "ncpy_into",
        "verify_pin",
        "two_copies",
        "nem_mosaicCompare",
        "lens",
        "lens_store",
        "put_str",
        "put_used",
        "put_lit",
        "put_plain",
        "put_cut",
        "put_fmt",
        "put_long",
        "ncpy_over",
    ];
    let mutants = [
        (1, "cmp_empty"),
        (2, "len_zero"),
        (3, "len_more"),
        (4, "ncmp_short"),
        (5, "len_trailing"),
        (6, "nlen_less"),
        (7, "selector"),
        (8, "ncpy_into"),
        (9, "verify_pin"),
        (10, "two_copies"),
        (11, "nem_mosaicCompare"),
        (13, "lens"),
        (14, "lens_store"),
        (15, "put_str"),
        (16, "put_cut"),
        (17, "put_fmt"),
        (18, "put_long"),
        (19, "ncpy_over"),
        (20, "ncpy_over"),
    ];
    for cc in [&GCC_M3, &GCC_M0, &CLANG_M3, &CLANG_M0] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for name in good {
                // (clang's loop of `two_copies` calls `__aeabi_memcpy`, which the induction
                // does not follow.)
                if name == "two_copies" && cc.name == "clang" {
                    continue;
                }
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{name}: {what}\n{}",
                    describe(&r)
                );
            }
            if cc.name != "clang" {
                // (What the binary's calls rely on is the code of the routines linked in,
                // verified: the results rest on them, proved; `cmp_empty`'s binary makes no
                // call.)
                for (f, routine) in [("put_str", "strcpy"), ("ncmp_lit", "strcmp")] {
                    assert!(
                        (func(&r, f).modulo.iter()).any(|m| m.0 == routine && m.1 == "PROVED"),
                        "{what}\n{}",
                        describe(&r)
                    );
                }
            }
            for (n, victim) in mutants {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{what} mutant {n}\n{}",
                    describe(&r)
                );
            }
            // Pure calls made in the other order: the same.
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=12"]), &src);
            assert_eq!(
                func(&r, "lens").status,
                Status::Proved,
                "{what} variant 12\n{}",
                describe(&r)
            );
        }
    }
}

/// A pure call the source reuses over unchanged memory, which the binary makes again at the
/// head of a loop where the source goes on to another call of the same function (issue #76:
/// GCC calls `strlen(p->pin)` again where the source calls `strlen(matrix)` next): the
/// binary's call is the earlier value, and the source's call is matched by the binary's next
/// one.  Proved; the issue's own `check()`, whose loop GCC gives a bound computed once before
/// it, is no longer a difference.  A loop bound computed once before the stores that change
/// it (a stale length), another string's length as the bound, or a second call on another
/// string are differences.
#[test]
fn pure_call_made_again_before_another() {
    let src = corpus("pin_decode.c");
    for cc in [&GCC_M3, &GCC_M0, &CLANG_M3, &CLANG_M0] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert_eq!(
                func(&r, "pin_request").status,
                Status::Proved,
                "{what}\n{}",
                describe(&r)
            );
            assert!(
                !matches!(func(&r, "pin_request_all").status, Status::Mismatch(_)),
                "{what}\n{}",
                describe(&r)
            );
            for n in 1..=3 {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                for name in ["pin_request", "pin_request_all"] {
                    assert!(
                        matches!(func(&r, name).status, Status::Mismatch(_)),
                        "{name}: {what} mutant {n}\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// A pure call the source makes at every round of a loop, which the binary makes once before
/// it and keeps in a register (issue #76's own reproduction: GCC computes the bound of
/// `check()`'s loop, which stores nothing, once): the loop relation says the register holds
/// the value the source's call has.  Proved with GCC (clang walks the string with a pointer
/// that does not wrap with the `uint8_t` index, which only the loop's termination makes
/// right, and is not proved).  The bound computed once before a loop that writes a null
/// character into the string, calls a function that may change it, or stores through a
/// pointer that may point into it, or the length of another string, or the length less one,
/// are differences.
///
/// clang tests `s[0] != 0` where the source's first round calls `strlen(s)`, and makes its
/// first call at the end of the first round, after its stores: the source's call left out,
/// the binary's is the source's second, and `count` and `clear` are proved.  The same code
/// testing `s[1]`, or leaving out the call of `touch` (not a pure function), is not.
#[test]
fn pure_call_kept_across_a_loop() {
    let src = corpus("pin_hoist.c");
    let mutated = [(1, "count"), (2, "scan"), (3, "req"), (4, "req"), (5, "clear")];
    for cc in [&GCC_M3, &GCC_M0, &CLANG_M3, &CLANG_M0] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        let gcc = cc.name.contains("gcc");
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            let proved: &[&str] = if gcc {
                &["req", "count", "scan", "clear"]
            } else {
                &["count", "scan", "clear"]
            };
            for name in proved {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{name}: {what}\n{}",
                    describe(&r)
                );
            }
            assert!(
                !matches!(func(&r, "req").status, Status::Mismatch(_)),
                "{what}\n{}",
                describe(&r)
            );
            for (n, name) in mutated {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, name).status, Status::Mismatch(_)),
                    "{name}: {what} mutant {n}\n{}",
                    describe(&r)
                );
            }
            if !gcc {
                // (clang's text of a function runs from its label to `.Lfunc_end`.)
                let in_fn = |t: &str, name: &str, from: &str, to: &str| {
                    let start = t.find(&format!("\n{name}:")).expect("function") + 1;
                    let end = start + t[start..].find(".Lfunc_end").expect("end of function");
                    let body = t[start..end].replacen(from, to, 1);
                    format!("{}{body}{}", &t[..start], &t[end..])
                };
                let edits = [
                    ("count", "\tldrb\tr0, [r0]\n", "\tldrb\tr0, [r0, #1]\n"),
                    ("scan", "\tbl\ttouch\n", "\tmov\tr8, r8\n"),
                ];
                for (name, from, to) in edits {
                    let image = build_edited(cc, &src, &[opt], |t| in_fn(t, name, from, to));
                    let r = check(&image, &src);
                    assert!(
                        matches!(func(&r, name).status, Status::Mismatch(_)),
                        "{name}: {what} edited\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// A `uint8_t` index that gcc -Os keeps in a register it increments without wrapping, using
/// its low byte (`uxtb`) where it indexes the string: the register's low byte is the index,
/// its other bits are related to nothing.  Proved; the same code indexing by the whole
/// register (a pointer that does not wrap with the index) is not.
#[test]
fn narrow_index_in_low_byte() {
    let src = corpus("u8_index.c");
    if !have(&GCC_M3) {
        eprintln!("skipping: {} not available", GCC_M3.name);
        return;
    }
    let r = check(&build(&GCC_M3, &src, &["-Os"]), &src);
    assert_eq!(func(&r, "sum").status, Status::Proved, "{}", describe(&r));
    let image = build_edited(&GCC_M3, &src, &["-Os"], |t| {
        in_function(t, "sum", |f| f.replace("uxtb\tr1, r3", "mov\tr1, r3"))
    });
    let r = check(&image, &src);
    assert_ne!(func(&r, "sum").status, Status::Proved, "{}", describe(&r));
}

/// The same `sprintf` and `snprintf` calls built with `-fno-builtin`: the binary calls the
/// library, which formats a string constant as the source copies it (issue #39).  Another
/// bound is a difference.
#[test]
fn library_printf_called() {
    let src = corpus("libcalls.c");
    for cc in [&GCC_M3, &GCC_M0] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        let what = format!("{} {:?}", cc.name, cc.flags);
        let r = check(&build(cc, &src, &["-Os", "-fno-builtin"]), &src);
        for name in ["put_str", "put_used", "put_lit", "put_plain", "put_cut", "put_long"] {
            assert_eq!(
                func(&r, name).status,
                Status::Proved,
                "{name}: {what}\n{}",
                describe(&r)
            );
        }
        let r = check(&build(cc, &src, &["-Os", "-fno-builtin", "-DMUTANT=21"]), &src);
        assert!(
            matches!(func(&r, "put_lit").status, Status::Mismatch(_)),
            "{what} mutant 21\n{}",
            describe(&r)
        );
    }
}

/// A string literal passed where another unit has a longer literal beginning with the same
/// bytes up to its terminator (KeepKey's `zx_isZxApproveLiquid`, issue #31): the source's
/// copy is not taken inside the longer one, and the binary's own copy is the literal.  The
/// shorter literal passed where the source passes the longer one is a difference.  Two equal
/// literals compared (`same`) may be one object or two (C11 6.4.5p7): GCC computes 1 and
/// keeps neither, so the image does not show which, and the function is not proved for the
/// answer the compiler chose (it used to be: such literals were taken for one object).
#[test]
fn literal_copies() {
    for cc in [&GCC_M3, &GCC_M0] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let build = |m: &str| {
                let d = format!("-DMUTANT={m}");
                let units: [(&Cc, &str, &[&str]); 3] = [
                    (cc, "literals_a.c", &[opt, &d]),
                    (cc, "literals_b.c", &[opt]),
                    (cc, "literals_rt.c", &["-Os"]),
                ];
                let image = link(&units);
                let srcs = [corpus("literals_a.c"), corpus("literals_b.c")];
                let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(&image)).expect("parse C");
                let mut opts = Options::default();
                opts.work_limit = 30_000;
                opts.jobs = 2;
                verify(&prog, &image, &opts)
            };
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = build("0");
            for name in ["approve_all", "approve_some", "is_approve"] {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{name}: {what}\n{}",
                    describe(&r)
                );
            }
            assert!(
                matches!(&func(&r, "same").status, Status::Unsupported(why) if why.contains("share their storage")),
                "same: {what}\n{}",
                describe(&r)
            );
            let r = build("1");
            assert!(
                matches!(func(&r, "approve_all").status, Status::Mismatch(_)),
                "{what} mutant 1\n{}",
                describe(&r)
            );
        }
    }
}

/// GCC 10 can snapshot a struct in its frame before a possibly aliasing
/// store, then copy that snapshot to the caller's result buffer (#220).
#[test]
fn structure_return_via_a_stack_temporary() {
    if !have(&GCC_M4) {
        return;
    }
    let src = corpus("return_copy.c");
    let text = ".syntax unified
        .thumb
        .global snapshot
        .type snapshot, %function
        snapshot:
        push {r4, r5, lr}
        sub sp, #140
        mov r4, r0
        mov r5, r2
        add r0, sp, #4
        movs r2, #132
        bl memcpy
        movs r3, #1
        strb r3, [r5]
        add r1, sp, #4
        mov r0, r4
        movs r2, #132
        bl memcpy
        mov r0, r4
        add sp, #140
        pop {r4, r5, pc}
        .size snapshot, .-snapshot\n";
    for (code, matches) in [
        (text.to_string(), true),
        (text.replace("movs r3, #1", "movs r3, #2"), false),
        (text.replace("add r1, sp, #4", "add r1, sp, #8"), false),
        (
            text.replace("mov r0, r4\n        movs r2, #132", "mov r0, r4\n        movs r2, #128"),
            false,
        ),
    ] {
        let image = build_edited(&GCC_M4, &src, &["-O3"], |_| code.clone());
        let r = check(&image, &src);
        let status = &func(&r, "snapshot").status;
        if matches {
            assert_eq!(status, &Status::Proved, "{}", describe(&r));
        } else {
            assert!(matches!(status, Status::Mismatch(_)), "{}", describe(&r));
        }
    }
}

/// The hosted library borrows a static for its memory operation (#219).
/// Returning memcpy's destination, however, hands the address to the caller.
#[test]
fn statics_borrowed_by_memory_functions() {
    if !have(&GCC_M4) {
        return;
    }
    let src = corpus("borrowed_statics.c");
    let run = |flag| check(&build(&GCC_M4, &src, &["-O3", "-g", flag]), &src);
    let r = run("-DMUTANT=0");
    for name in ["get_event", "get_count", "reset", "set_count", "publish", "clear"] {
        assert_eq!(func(&r, name).status, Status::Proved, "{}", describe(&r));
    }
    for (flag, name) in [("-DMUTANT=1", "get_event"), ("-DMUTANT=2", "clear")] {
        let r = run(flag);
        assert!(matches!(func(&r, name).status, Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// A `static` whose address the program never takes is reached by no pointer: GCC keeps it
/// in a register across a `memcpy` into memory a pointer argument or another object
/// designates (KeepKey's `tiny_msg_poll_and_buffer`, Trezor One's `msg_read_common`), and a
/// local whose address a callee was given cannot be the destination of a copy through a
/// pointer argument (KeepKey's `address_to_script_pubkey`): proved.  A static whose address
/// is handed out, a destination obtained after the local's address was, and a static kept
/// across a call of another unit are differences.
#[test]
fn copies_miss_what_no_pointer_reaches() {
    let src = corpus("sealed.c");
    for cc in ALL {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            // (Mutant 1 is a difference only where the compiler keeps the static, as GCC does.)
            let mutants: &[(u32, &str)] = if cc.name == "clang" {
                &[(2, "copied"), (3, "poll_sealed")]
            } else {
                &[(1, "poll_exposed"), (2, "copied"), (3, "poll_sealed")]
            };
            for &(m, victim) in mutants {
                let d = format!("-DMUTANT={m}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{what} mutant {m}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// Locals aligned on 16 or 32 bytes, more than the 8 the procedure call standard keeps the
/// stack pointer to (ed25519-donna's `ALIGN(16)`), which the compilers place by rounding a
/// stack address down at run time (`bic`, `bfc`, or shifts right and left): proved, the
/// function being verified for each value of the stack pointer's low bits; a wrong fill is
/// a difference.
#[test]
fn locals_realigned_at_run_time() {
    let src = corpus("realign.c");
    for cc in ALL {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=1"]), &src);
            assert!(
                matches!(func(&r, "sign").status, Status::Mismatch(_)),
                "{what} mutant\n{}",
                describe(&r)
            );
        }
    }
}

/// cverif issue #135 (Trezor Safe 3 bootloader: the STM32 HAL's `USB_FlushRxFifo`,
/// `USB_FlushTxFifo`, `USB_CoreReset`): a count going up to a bound (`if (++count > 200000)
/// return HAL_TIMEOUT;`) that the binary keeps as a count going down to zero (`subs r1, #1;
/// beq`, from 200001), with a volatile register read each round.  The step of the induction
/// started from counts past the bound, where the binary leaves the loop one round before the
/// source, unless the bound is part of the relation (`counting_down` in `verify::loops`).
/// Proved as GCC compiles it and in the Trezor build's shape (the count tested before the
/// read); not proved: the bound one more or one less (C mutants), the register read once
/// before the loop (a difference), the binary counting from one more or one less (assembly
/// mutants).
#[test]
fn count_kept_going_down_to_zero() {
    let src = corpus("usb_flush.c");
    // The Trezor build's code (GCC 13 -Os), `usb` in r2 and the count in r1.
    let trezor = |k: u32| {
        move |t: &str| {
            in_function(t, "flush_rx", |f| {
                // (GCC's instructions dropped, its labels and directives kept.)
                let kept: Vec<&str> = (f.lines().skip(1))
                    .filter(|l| !l.starts_with('\t') || l.starts_with("\t."))
                    .collect();
                format!(
                    "flush_rx:\n\tmovs\tr3, #16\n\tldr\tr1, ={k:#x}\n\tstr\tr3, [r0, #16]\n\tmov\tr2, r0\n\
                     .Lfl1:\n\tsubs\tr1, r1, #1\n\tbeq\t.Lfl2\n\tldr\tr0, [r2, #16]\n\tands\tr0, r0, #16\n\t\
                     bne\t.Lfl1\n\tbx\tlr\n.Lfl2:\n\tmovs\tr0, #3\n\tbx\tlr\n\t.ltorg\n{}\n",
                    kept.join("\n")
                )
            })
        }
    };
    for cc in [&GCC_M4, &GCC_M3] {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert_eq!(func(&r, "flush_rx").status, Status::Proved, "{what}\n{}", describe(&r));
            // (A bound off by one shows only after 200000 rounds, past what is explored:
            // not proved, not a difference found either.  Reading the register once is.)
            for (m, late) in [("1", true), ("2", true), ("3", false)] {
                let r = check(&build(cc, &src, &[opt, &format!("-DMUTANT={m}")]), &src);
                let s = &func(&r, "flush_rx").status;
                assert!(
                    matches!(s, Status::Mismatch(_)) || (late && matches!(s, Status::Bounded(_))),
                    "{what} mutant {m}\n{}",
                    describe(&r)
                );
            }
        }
        let what = format!("{} {:?} Trezor's shape", cc.name, cc.flags);
        let r = check(&build_edited(cc, &src, &["-Os"], trezor(200_001)), &src);
        assert_eq!(func(&r, "flush_rx").status, Status::Proved, "{what}\n{}", describe(&r));
        for k in [200_000, 200_002] {
            let r = check(&build_edited(cc, &src, &["-Os"], trezor(k)), &src);
            assert!(
                matches!(func(&r, "flush_rx").status, Status::Mismatch(_) | Status::Bounded(_)),
                "{what} counting from {k}\n{}",
                describe(&r)
            );
        }
    }
}

/// cverif issue #135 (Trezor Safe 3 bootloader: `curve25519_recip`,
/// `curve25519_pow_two252m3`, `curve25519_pow_two5mtwo0_two250mtwo0`): locals aligned on 16
/// bytes given to a callee too large to follow within the budget.  Comparing the calls as
/// calls needs the place of the locals, which depends on the stack pointer's low bits;
/// following the callees instead ran out of budget, and the function was BOUNDED without
/// being verified for each value of those bits.  Proved now; the mutants (the input passed
/// where the source passes a local, the other local written) are not.
#[test]
fn locals_realigned_given_to_a_callee_too_large_to_follow() {
    let src = corpus("realign_follow.c");
    for cc in [&GCC_M4, &GCC_M3] {
        if !have(cc) {
            continue;
        }
        let what = format!("{} {:?}", cc.name, cc.flags);
        let run = |m: &str| {
            let image = build(cc, &src, &["-Os", &format!("-DMUTANT={m}")]);
            let srcs = [src.clone()];
            let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(&image)).expect("parse C");
            let mut opts = Options::default();
            // (A budget that following the callee three times exceeds, and comparing its
            // calls does not.)
            opts.work_limit = 10_000;
            opts.jobs = 2;
            let mut r = verify(&prog, &image, &opts);
            r.funcs.retain(|f| f.library.is_none());
            r
        };
        let r = run("0");
        assert_eq!(func(&r, "fe_pow").status, Status::Proved, "{what}\n{}", describe(&r));
        // (Not proved: a call whose argument differs is followed in each case, which runs
        // out of budget as before.)
        for m in ["1", "2"] {
            let r = run(m);
            assert!(
                matches!(func(&r, "fe_pow").status, Status::Mismatch(_) | Status::Bounded(_)),
                "{what} mutant {m}\n{}",
                describe(&r)
            );
        }
    }
}

/// No object wraps around the end of the address space or ends with its last byte:
/// `memcpy` and `memset` written as loops that compare the pointer with the end of the
/// block, checked against the C library's contract, are not given a block at 0xffffffff
/// (they were a false difference); one that copies a byte too few is still a difference.
#[test]
fn objects_do_not_wrap_around() {
    let src = corpus("wrap_use.c");
    for cc in [&GCC_M0, &GCC_M4] {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let build = |m: &str| {
                let d = format!("-DMUTANT={m}");
                let lib: &[&str] = &[opt, "-fno-builtin", "-fno-tree-loop-distribute-patterns", &d];
                let units: [(&Cc, &str, &[&str]); 2] = [(cc, "wrap_use.c", &["-Os"]), (cc, "wrap_lib.c", lib)];
                let image = link(&units);
                check_all(&image, &src)
            };
            let r = build("0");
            for name in ["memcpy", "memset"] {
                assert!(
                    !matches!(func(&r, name).status, Status::Mismatch(_)),
                    "{what}\n{}",
                    describe(&r)
                );
            }
            let r = build("1");
            assert!(
                matches!(func(&r, "memcpy").status, Status::Mismatch(_)),
                "{what} mutant\n{}",
                describe(&r)
            );
        }
    }
}

/// What `memcpy`, `memmove` and `memset` return is their destination (issue #42): GCC at -Os
/// reads through the value the call returned where the source reads its destination.  Proved
/// in a hosted program (the C standard's library) and in a freestanding one (under the named
/// assumption: GCC and clang require these functions there too), also for constant time;
/// reading another byte, the source's byte, or another address is a difference.
#[test]
fn memory_routines_return_their_destination() {
    let src = corpus("memret.c");
    let good = [
        "copy_then_read",
        "copy_then_read_src",
        "set_then_read",
        "move_then_read",
        "copy_to",
        "ret_copy",
        "ct_copy_read",
        "ct_index",
    ];
    let mutants = [
        (1, "copy_then_read"),
        (2, "copy_then_read_src"),
        (3, "set_then_read"),
        (4, "copy_to"),
        (5, "ret_copy"),
        (6, "ct_index"),
    ];
    let check_as = |image: &Image, hosted: bool| {
        let srcs = [src.clone()];
        let mut copts = cverif::c::Options::for_image(image);
        copts.hosted = Some(hosted);
        let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
        let mut opts = Options::default();
        opts.work_limit = 30_000;
        opts.jobs = 2;
        let mut r = verify(&prog, image, &opts);
        r.funcs.retain(|f| f.library.is_none());
        r
    };
    for cc in [&GCC_M0, &GCC_M3, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            for hosted in [true, false] {
                let mode: &[&str] = if hosted { &[] } else { &["-ffreestanding"] };
                let what = format!("{} {:?} {opt} {mode:?}", cc.name, cc.flags);
                let flags: Vec<&str> = [opt].iter().chain(mode).copied().collect();
                let r = check_as(&build(cc, &src, &flags), hosted);
                for name in good {
                    assert_eq!(
                        func(&r, name).status,
                        Status::Proved,
                        "{name}: {what}\n{}",
                        describe(&r)
                    );
                }
                // (Hosted or not, what a call of the library's routine relies on is the code
                // of the routine linked in, verified: the results rest on it, proved.)
                for name in good {
                    for m in &func(&r, name).modulo {
                        assert_eq!(m.1, "PROVED", "{name} rests on {}: {what}\n{}", m.0, describe(&r));
                    }
                }
                for (n, victim) in mutants {
                    let d = format!("-DMUTANT={n}");
                    let flags: Vec<&str> = [opt, &d].iter().chain(mode).copied().collect();
                    let r = check_as(&build(cc, &src, &flags), hosted);
                    assert!(
                        matches!(func(&r, victim).status, Status::Mismatch(_)),
                        "{what} mutant {n}\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// The int argument that memset, memchr, strchr and strrchr convert to a character is compared
/// on that byte only (GitHub issue #43): clang passes memset `(unsigned char)c`, and both
/// compilers pass `memset(p, 0x100, n)` as a fill of zero (through `__aeabi_memset4` and
/// `__aeabi_memclr4` for clang).  A binary that passes another byte is still rejected.
#[test]
fn character_arguments_compare_their_byte() {
    let src = corpus("fillbyte.c");
    let good = [
        "set_int",
        "set_big",
        "set_neg",
        "set_plus",
        "set_const",
        "set_then_read",
        "set_short",
        "chr_plus",
        "sc_plus",
        "src_big",
    ];
    let mutants = [
        (1, "set_int"),
        (2, "set_big"),
        (3, "set_neg"),
        (4, "set_plus"),
        (5, "set_then_read"),
        (6, "set_short"),
        (7, "chr_plus"),
        (8, "sc_plus"),
        (9, "src_big"),
    ];
    for cc in [&GCC_M0, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for name in good {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{name}: {what}\n{}",
                    describe(&r)
                );
            }
            for (n, victim) in mutants {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{what} mutant {n}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// The words of a static table that hold label addresses (GNU `&&label`, a threaded
/// interpreter's dispatch table) are neither compared as 0 nor taken as equal: each must be in
/// the code of the function the label is in, one label has one address, and they are listed
/// as not verified.  A word outside that code, or two addresses for one label, is a difference.
/// (Issue #44.)
#[test]
fn label_addresses_in_data() {
    let src = corpus("labels.c");
    for cc in [&GCC_M3, &GCC_M7, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert!(
                r.data_issues.is_empty(),
                "{what}: {:?}\n{}",
                r.data_issues,
                describe(&r)
            );
            assert_eq!(r.data_checked, 2, "{what}: {:?}", r.data_unverified);
            let [note] = &r.data_unverified[..] else {
                panic!("{what}: {:?}", r.data_unverified)
            };
            assert!(
                note.starts_with("table") && note.contains("4 word(s)") && note.contains("&&op_inc at 4"),
                "{what}: {note}"
            );
            assert!(
                matches!(func(&r, "dispatch").status, Status::Unsupported(_)),
                "{what}\n{}",
                describe(&r)
            );
            assert_eq!(func(&r, "plain").status, Status::Proved, "{what}\n{}", describe(&r));
        }
    }
    if !have(&GCC_M3) {
        return;
    }
    let mutants: [(&str, Edit); 3] = [
        (
            "a label word holds another function's address",
            Box::new(|t| {
                let at = t.find("table.0:\n").unwrap();
                let first = t[at..].split('\n').nth(1).unwrap();
                replace_nth(t, &format!("table.0:\n{first}"), "table.0:\n\t.word\tplain", 0)
            }),
        ),
        (
            "one label at two addresses",
            Box::new(|t| {
                // The last word (`&&op_default`, as the first) made the second's (`&&op_inc`).
                let block: Vec<&str> = t[t.find("table.0:\n").unwrap()..].split('\n').take(5).collect();
                assert_eq!(block[1], block[4]);
                let to = [block[0], block[1], block[2], block[3], block[2]].join("\n");
                t.replacen(&block.join("\n"), &to, 1)
            }),
        ),
        (
            "an ordinary word next to them differs",
            Box::new(|t| replace_nth(t, "\t.word\t9", "\t.word\t10", 0)),
        ),
    ];
    for (what, edit) in mutants {
        let r = check(&build_edited(&GCC_M3, &src, &["-Os"], edit), &src);
        assert!(
            !r.data_issues.is_empty(),
            "{what}\n{:?}\n{}",
            r.data_unverified,
            describe(&r)
        );
    }
}

/// A static function whose body is inline assembly with a meaning (a loop, a literal load of a
/// label of its own text, a table branch over `.byte (l1 - l0)/2` entries), inlined by GCC into
/// its caller, is executed as assembly where the binary has it, not expected as a call.  Its
/// loop runs for as long as the value it is given says, which nothing bounds: `BOUNDED`.
/// Assembly the binary changed is still a difference.  (Issue #45.)
#[test]
fn inlined_asm_function() {
    let src = corpus("rdi.c");
    for cc in [&GCC_M3, &GCC_M7] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2", "-O0"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in &r.funcs {
                assert!(
                    matches!(f.status, Status::Proved | Status::Bounded(_)),
                    "{what}\n{}",
                    describe(&r)
                );
            }
        }
        // The inlined text stores where the source's does not.
        let r = check(
            &build_edited(cc, &src, &["-Os"], |t| {
                replace_nth(t, "wait_1:add r0, $1;", "wait_1:str r0, [r4];", 0)
            }),
            &src,
        );
        assert!(
            matches!(func(&r, "rdi_handler").status, Status::Mismatch(_)),
            "{}",
            describe(&r)
        );
    }
}

/// A volatile bit-field that GCC stores through the byte of its container that holds it
/// (`ldrb` / `bfi` / `strb`: the container would reach past the bit-fields) is proved under a
/// named assumption; a byte beside the field, a halfword that writes bytes the source keeps, a
/// missing or extra access and a wrong field are still differences.  (Issue #46.)
#[test]
fn volatile_bitfield_narrow_store() {
    let src = corpus("vbitfield.c");
    let narrow = cverif::verify::NARROW_BITFIELD;
    for cc in [&GCC_M0, &GCC_M3, &GCC_M7, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            // GCC narrows the stores, not the load; clang keeps to the container.
            let gcc = cc.name.contains("gcc");
            for name in ["set_area", "set_part", "set_both"] {
                assert_eq!(
                    func(&r, name).assumes.iter().any(|a| a == narrow),
                    gcc,
                    "{what}\n{}",
                    describe(&r)
                );
            }
            assert!(func(&r, "get_area").assumes.is_empty(), "{what}\n{}", describe(&r));
        }
    }
    if !have(&GCC_M7) {
        return;
    }
    let mutants: [(&str, Edit); 5] = [
        (
            "the byte beside the field",
            Box::new(|t| {
                in_function(t, "set_area", |f| {
                    replace_nth(f, "strb\tr3, [r0, #24]", "strb\tr3, [r0, #25]", 0)
                })
            }),
        ),
        (
            "a halfword: a byte the source keeps is written as 0",
            Box::new(|t| {
                in_function(t, "set_area", |f| {
                    replace_nth(f, "strb\tr3, [r0, #24]", "strh\tr3, [r0, #24]", 0)
                })
            }),
        ),
        (
            "no read",
            Box::new(|t| {
                in_function(t, "set_area", |f| {
                    replace_nth(f, "ldrb\tr3, [r0, #24]", "movs\tr3, #0", 0)
                })
            }),
        ),
        (
            "two writes",
            Box::new(|t| {
                in_function(t, "set_area", |f| {
                    replace_nth(
                        f,
                        "strb\tr3, [r0, #24]",
                        "strb\tr3, [r0, #24]\n\tstrb\tr3, [r0, #24]",
                        0,
                    )
                })
            }),
        ),
        (
            "the other field",
            Box::new(|t| {
                in_function(t, "set_area", |f| {
                    replace_nth(f, "bfi\tr3, r1, #0, #1", "bfi\tr3, r1, #1, #1", 0)
                })
            }),
        ),
    ];
    for (what, edit) in mutants {
        let r = check(&build_edited(&GCC_M7, &src, &["-Os"], edit), &src);
        assert!(
            matches!(func(&r, "set_area").status, Status::Mismatch(_)),
            "{what}\n{}",
            describe(&r)
        );
    }
}

/// An object read through an ordinary lvalue and stored to through a volatile one (#82): the
/// binary's ordinary reads of it are ordinary memory, holding what the volatile store wrote,
/// while every volatile access must still be made, once, with the source's value.  An object
/// the source touches only through volatile lvalues takes no access of the binary's besides.
#[test]
fn volatile_store_ordinary_read() {
    let src = corpus("vol_plain.c");
    for cc in ALL {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
        }
    }
    if !have(&GCC_M3) {
        return;
    }
    let asm = assembly(&GCC_M3, &src, &["-Os"]);
    // The read back folded into the value stored, as GCC does in Trezor One's
    // `flash_write_byte`.  (GCC 16 at -Os: `write_word` reads the word back with
    // `ldr r0, [r0, r1, lsl #2]`, r3 holding the value stored and r4 the word read before;
    // `flash_write_byte` with `ldrb r0, [r5, r4]`, r6 holding the byte stored.  GCC 14 folds
    // both reads back itself, and its build is proved above.)
    let folds = [
        ("write_word", "ldr\tr0, [r0, r1, lsl #2]", "mov\tr0, r3"),
        ("flash_write_byte", "ldrb\tr0, [r5, r4]", "mov\tr0, r6"),
    ];
    for (name, from, to) in folds {
        if !function_text(&asm, name).contains(from) {
            eprintln!("skipping the fold in {name}: the compiler folded the read back itself");
            continue;
        }
        let r = check(
            &build_edited(&GCC_M3, &src, &["-Os"], |t| {
                in_function(t, name, |f| replace_nth(f, from, to, 0))
            }),
            &src,
        );
        assert_eq!(
            func(&r, name).status,
            Status::Proved,
            "the read back folded into the value stored\n{}",
            describe(&r)
        );
    }
    // Each mutant is the first of its edits whose text the function holds: GCC 16's code,
    // then GCC 14's, which returns 1 where GCC 16 reads back and compares.
    let mutants: [(&str, &str, &[Replace]); 9] = [
        (
            "the read back folded into another value than the one stored",
            "flash_write_byte",
            &[
                ("ldrb\tr0, [r5, r4]", "adds\tr0, r6, #1"),
                (
                    "movs\tr0, #1\n\tstrb\tr6, [r5, r4]\n",
                    "strb\tr6, [r5, r4]\n\tadds\tr0, r6, #1\n\tsubs\tr3, r0, r6\n\trsbs\tr0, r3, #0\n\tadcs\tr0, r0, r3\n",
                ),
            ],
        ),
        (
            "no volatile store",
            "check_then_write",
            &[("strbeq\tr2, [r0]", "moveq\tr2, r2")],
        ),
        (
            "another value stored",
            "check_then_write",
            &[("strbeq\tr2, [r0]", "strbeq\tr3, [r0]")],
        ),
        (
            "the volatile store made twice",
            "write_then_check",
            &[("strb\tr1, [r0]", "strb\tr1, [r0]\n\tstrb\tr1, [r0]")],
        ),
        (
            "the read made before the store",
            "write_then_check",
            &[
                (
                    "strb\tr1, [r0]\n\tldrb\tr0, [r0]",
                    "ldrb\tr2, [r0]\n\tstrb\tr1, [r0]\n\tmov\tr0, r2",
                ),
                (
                    "strb\tr1, [r0]\n\tmovs\tr0, #1",
                    "ldrb\tr2, [r0]\n\tstrb\tr1, [r0]\n\tsubs\tr3, r2, r1\n\trsbs\tr0, r3, #0\n\tadcs\tr0, r0, r3",
                ),
            ],
        ),
        (
            "the read back taken as the word read before",
            "write_word",
            &[
                ("ldr\tr0, [r0, r1, lsl #2]", "mov\tr0, r4"),
                (
                    "itet\teq\n\tstreq\tr4, [r0, r1, lsl #2]\n\tmovne\tr0, #0\n\tmoveq\tr0, #1\n",
                    "bne\t1f\n\tstr\tr4, [r0, r1, lsl #2]\n\tsubs\tr3, r3, r4\n\trsbs\tr0, r3, #0\n\tadcs\tr0, r0, r3\n\tpop\t{r4, pc}\n1:\n\tmovs\tr0, #0\n",
                ),
            ],
        ),
        (
            "the word stored at the next index",
            "write_word",
            &[
                (
                    "str\tr3, [r0, r1, lsl #2]",
                    "adds\tr2, r0, #4\n\tstr\tr3, [r2, r1, lsl #2]",
                ),
                (
                    "itet\teq\n\tstreq\tr4, [r0, r1, lsl #2]",
                    "addw\tr0, r0, #4\n\titet\teq\n\tstreq\tr4, [r0, r1, lsl #2]",
                ),
            ],
        ),
        (
            "a read between two volatile stores",
            "twice",
            &[("adds\tr1, r1, #1", "ldrb\tr2, [r0]\n\tadds\tr1, r1, #1")],
        ),
        (
            "the first volatile store made twice",
            "twice",
            &[("strb\tr1, [r0]", "strb\tr1, [r0]\n\tstrb\tr1, [r0]")],
        ),
    ];
    for (what, name, edits) in mutants {
        let text = function_text(&asm, name);
        let &(from, to) = (edits.iter())
            .find(|(from, _)| text.contains(from))
            .unwrap_or_else(|| panic!("{what}: none of {edits:?} in\n{text}"));
        let edit = |t: &str| in_function(t, name, |f| replace_nth(f, from, to, 0));
        let r = check(&build_edited(&GCC_M3, &src, &["-Os"], edit), &src);
        assert!(
            matches!(func(&r, name).status, Status::Mismatch(_)),
            "{what}\n{}",
            describe(&r)
        );
    }
}

/// Volatile 64-bit integers (#73): an access is two word events, low and high, one right
/// after the other in either order, made as one `ldrd` / `strd` (GCC on ARMv7-M / ARMv8-M
/// Mainline) or two `ldr` / `str` (ARMv6-M; clang makes the high word first where GCC makes
/// the low one first).  A missing word, the halves swapped, a read for a write, a word read
/// twice and another volatile access between the halves are differences.  An atomic 64-bit
/// access and a volatile `double` stay unsupported.
#[test]
fn volatile_64_bit() {
    let src = corpus("vol64.c");
    let split = ["atomic_counter", "read_double"];
    for cc in [&GCC_M0, &GCC_M3, &GCC_M33, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in &r.funcs {
                if split.contains(&&*f.name) {
                    assert!(matches!(f.status, Status::Unsupported(_)), "{what}\n{}", describe(&r));
                } else {
                    // `systick_us` divides a 64-bit value. The proof of `__aeabi_uldivmod`
                    // depends on the implementation linked for this core.
                    assert!(
                        f.status == Status::Proved || (f.name == "systick_us" && on_unproved_routine(f)),
                        "{what}\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
    let ldrd: [(&str, &str, Edit); 5] = [
        (
            "the low word alone written",
            "systick_set",
            Box::new(|t| {
                in_function(t, "systick_set", |f| {
                    replace_nth(f, "strd\tr2, [r0, #16]", "str\tr2, [r0, #16]", 0)
                })
            }),
        ),
        (
            "the halves written swapped",
            "systick_set",
            Box::new(|t| {
                in_function(t, "systick_set", |f| {
                    replace_nth(f, "strd\tr2, [r0, #16]", "strd\tr3, r2, [r0, #16]", 0)
                })
            }),
        ),
        (
            "a read where the source writes",
            "systick_set",
            Box::new(|t| {
                in_function(t, "systick_set", |f| {
                    replace_nth(f, "strd\tr2, [r0, #16]", "ldrd\tr2, [r0, #16]", 0)
                })
            }),
        ),
        (
            "the halves read swapped",
            "systick_cycles",
            Box::new(|t| {
                in_function(t, "systick_cycles", |f| {
                    replace_nth(f, "ldrd\tr0, [r3, #16]", "ldrd\tr1, r0, [r3, #16]", 0)
                })
            }),
        ),
        (
            "the read of `ticks` between the words of the write of `cycles`",
            "systick_tick",
            Box::new(|t| {
                in_function(t, "systick_tick", |f| {
                    replace_nth(
                        f,
                        "strd\tr2, [r0, #16]\n\tldr\tr3, [r0, #24]\n",
                        "str\tr2, [r0, #16]\n\tldr\tr1, [r0, #24]\n\tstr\tr3, [r0, #20]\n\tmov\tr3, r1\n",
                        0,
                    )
                })
            }),
        ),
    ];
    let words: [(&str, &str, Edit); 7] = [
        (
            "the high word read after the interrupts are unmasked",
            "systick_cycles_locked",
            Box::new(|t| {
                in_function(t, "systick_cycles_locked", |f| {
                    let f = replace_nth(f, "\tldr\tr1, [r2, #20]\n", "", 0);
                    replace_nth(&f, "msr primask, r3\n", "msr primask, r3\n\tldr\tr1, [r2, #20]\n", 0)
                })
            }),
        ),
        (
            "the low word alone written",
            "systick_set",
            Box::new(|t| {
                in_function(t, "systick_set", |f| {
                    let hi = stored_reg(f, "[r0, #20]");
                    replace_nth(f, &format!("\tstr\t{hi}, [r0, #20]\n"), "", 0)
                })
            }),
        ),
        (
            "the halves written swapped",
            "systick_set",
            Box::new(|t| {
                in_function(t, "systick_set", |f| {
                    let (lo, hi) = (stored_reg(f, "[r0, #16]"), stored_reg(f, "[r0, #20]"));
                    replace_nth(
                        f,
                        &format!("str\t{lo}, [r0, #16]\n\tstr\t{hi}, [r0, #20]"),
                        &format!("str\t{hi}, [r0, #16]\n\tstr\t{lo}, [r0, #20]"),
                        0,
                    )
                })
            }),
        ),
        (
            "a read where the source writes",
            "systick_set",
            Box::new(|t| {
                in_function(t, "systick_set", |f| {
                    let hi = stored_reg(f, "[r0, #20]");
                    replace_nth(f, &format!("str\t{hi}, [r0, #20]"), &format!("ldr\t{hi}, [r0, #20]"), 0)
                })
            }),
        ),
        (
            "the low word read twice, the high one never",
            "systick_cycles",
            Box::new(|t| {
                in_function(t, "systick_cycles", |f| {
                    replace_nth(f, "ldr\tr1, [r3, #20]", "ldr\tr1, [r3, #16]", 0)
                })
            }),
        ),
        (
            "the read of `ticks` between the words of the write of `cycles`",
            "systick_tick",
            Box::new(|t| {
                in_function(t, "systick_tick", |f| {
                    replace_nth(
                        f,
                        "str\tr3, [r0, #20]\n\tldr\tr3, [r0, #24]\n\tadds\tr3, r3, #1",
                        "ldr\tr1, [r0, #24]\n\tstr\tr3, [r0, #20]\n\tadds\tr3, r1, #1",
                        0,
                    )
                })
            }),
        ),
        (
            "the read of `ticks` between the words, the high one first",
            "systick_tick",
            Box::new(|t| {
                in_function(t, "systick_tick", |f| {
                    replace_nth(
                        f,
                        "str\tr2, [r0, #16]\n\tstr\tr3, [r0, #20]\n\tldr\tr3, [r0, #24]\n\tadds\tr3, r3, #1",
                        "str\tr3, [r0, #20]\n\tldr\tr1, [r0, #24]\n\tstr\tr2, [r0, #16]\n\tadds\tr3, r1, #1",
                        0,
                    )
                })
            }),
        ),
    ];
    // (Clang labels its functions with a comment: the patterns are unique in the file.)
    let clang: [(&str, &str, Edit); 3] = [
        (
            "the halves written swapped",
            "systick_set",
            Box::new(|t| {
                replace_nth(
                    t,
                    "str\tr3, [r0, #20]\n\tstr\tr2, [r0, #16]",
                    "str\tr2, [r0, #20]\n\tstr\tr3, [r0, #16]",
                    0,
                )
            }),
        ),
        (
            "the halves read swapped",
            "systick_cycles",
            Box::new(|t| {
                replace_nth(
                    t,
                    "ldr\tr1, [r0, #20]\n\tldr\tr0, [r0, #16]",
                    "ldr\tr1, [r0, #16]\n\tldr\tr0, [r0, #20]",
                    0,
                )
            }),
        ),
        (
            "the read of `ticks` between the words of the write of `cycles`",
            "systick_tick",
            Box::new(|t| {
                replace_nth(
                    t,
                    "adcs\tr4, r1\n\tstr\tr4, [r0, #20]\n\tldr\tr1, [r0, #24]",
                    "adcs\tr4, r1\n\tldr\tr1, [r0, #24]\n\tstr\tr4, [r0, #20]",
                    0,
                )
            }),
        ),
    ];
    for (cc, mutants) in [
        (&GCC_M33, ldrd.as_slice()),
        (&GCC_M0, words.as_slice()),
        (&CLANG_M0, clang.as_slice()),
    ] {
        if !have(cc) {
            continue;
        }
        for (what, victim, edit) in mutants {
            let r = check(&build_edited(cc, &src, &["-Os"], edit), &src);
            assert!(
                matches!(func(&r, victim).status, Status::Mismatch(_)),
                "{} {:?}: {what}\n{}",
                cc.name,
                cc.flags,
                describe(&r)
            );
        }
    }
    // The words of GCC's store made high first, as clang makes them: the same accesses.
    if have(&GCC_M0) {
        let edit = |t: &str| {
            in_function(t, "systick_set", |f| {
                let (lo, hi) = (stored_reg(f, "[r0, #16]"), stored_reg(f, "[r0, #20]"));
                replace_nth(
                    f,
                    &format!("str\t{lo}, [r0, #16]\n\tstr\t{hi}, [r0, #20]"),
                    &format!("str\t{hi}, [r0, #20]\n\tstr\t{lo}, [r0, #16]"),
                    0,
                )
            })
        };
        let r = check(&build_edited(&GCC_M0, &src, &["-Os"], edit), &src);
        assert_eq!(func(&r, "systick_set").status, Status::Proved, "{}", describe(&r));
    }
}

/// Compound literals outside functions (#49) are unnamed static objects: placed where the
/// binary's copy of the object pointing to them points, or by the compiler's name for them,
/// and compared like every other initialised object.  One inside a declaration's array bound
/// (Trezor's `scm_revision.h`, #50) is only an operand of `sizeof`.  A literal with other
/// contents, a pointer to another literal, or code reading another element is a difference.
#[test]
fn file_scope_compound_literals() {
    let src = corpus("file_literals.c");
    for cc in [&GCC_M0, &GCC_M4, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2", "-O0"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert!(
                r.data_issues.is_empty(),
                "{what}: {:?}\n{}",
                r.data_issues,
                describe(&r)
            );
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            for n in [1, 2] {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert!(
                    matches!(func(&r, "first").status, Status::Mismatch(_)),
                    "{what} mutant {n}\n{}",
                    describe(&r)
                );
            }
        }
    }
    if !have(&GCC_M3) {
        return;
    }
    let mutants: [(&str, &str, Edit); 3] = [
        (
            "a structure points to another literal of the same size",
            "first",
            Box::new(|t| {
                let at = t.find("ACCESS_FIRST:\n").unwrap();
                let (head, tail) = t.split_at(at);
                format!(
                    "{head}{}",
                    tail.replacen("\t.word\t__compound_literal.2", "\t.word\t__compound_literal.6", 1)
                )
            }),
        ),
        (
            "a literal inside a literal holds another byte",
            "blob_byte",
            Box::new(|t| {
                let at = t.find("__compound_literal.6:\n").unwrap();
                let (head, tail) = t.split_at(at);
                format!("{head}{}", tail.replacen("\t.byte\t9", "\t.byte\t10", 1))
            }),
        ),
        (
            "a literal the program writes starts with another value",
            "count",
            Box::new(|t| {
                let at = t.find("__compound_literal.8:\n").unwrap();
                let (head, tail) = t.split_at(at);
                format!("{head}{}", tail.replacen("\t.word\t6", "\t.word\t7", 1))
            }),
        ),
    ];
    for (what, victim, edit) in mutants {
        let r = check(&build_edited(&GCC_M3, &src, &["-Os"], edit), &src);
        assert!(
            !r.data_issues.is_empty() || matches!(func(&r, victim).status, Status::Mismatch(_)),
            "{what}\n{}",
            describe(&r)
        );
    }
}

/// A load saved from a loop may depend on whether its address pointed
/// into the loop variable (#307). Passing the saved value after the loop
/// must leave the slot free for another local. A new entry into the same
/// block must still expose the local to its callee.
#[test]
fn saved_load_after_slot_reuse() {
    let cc = &GCC_M3;
    if !have(cc) {
        return;
    }
    let src = corpus("reused_slot.c");
    let run = |variant: &str| {
        let flags = ["-O2", "-ffreestanding", variant];
        check(&build_as(cc, &src, &flags, false), &src)
    };
    let r = run("-fstack-reuse=all");
    for (name, change) in [("reuse", "-DCHANGE_CURRENT"), ("reenter", "-DCHANGE_SECOND")] {
        assert_eq!(func(&r, name).status, Status::Proved, "{name}\n{}", describe(&r));
        let bad = run(change);
        assert!(
            matches!(func(&bad, name).status, Status::Mismatch(_)),
            "{change}\n{}",
            describe(&bad)
        );
    }
}

/// A compound literal in a function lives until its enclosing block ends: after the `if`
/// whose condition holds it, the binary may free its storage and tail-call, even where the
/// callee it was passed to may have kept its address; and `memcmp`, which writes no memory,
/// keeps no pointer it is given (Trezor's `parse_boardloader_capabilities`, #48).  Within its
/// block, or reachable through a pointer stored in memory, it must still be there: binaries
/// built from sources that end it too early are differences.
#[test]
fn compound_literal_lifetime() {
    let src = corpus("block_literals.c");
    for cc in [&GCC_M0, &GCC_M4, &GCC_M33, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in ["a1", "a2", "m1", "m2", "m3", "m4", "m5"] {
                assert_eq!(func(&r, f).status, Status::Proved, "{what} {f}\n{}", describe(&r));
            }
        }
    }
    // (GCC at -Os for these cores frees the frame before the last call, where the source
    // has the literal live.)
    for cc in [&GCC_M4, &GCC_M33] {
        if !have(cc) {
            continue;
        }
        for (n, victim) in [(1, "m1"), (2, "m2"), (3, "m3")] {
            let d = format!("-DMUTANT={n}");
            let r = check(&build(cc, &src, &["-Os", &d]), &src);
            assert!(
                matches!(func(&r, victim).status, Status::Mismatch(_)),
                "{:?} mutant {n}\n{}",
                cc.flags,
                describe(&r)
            );
        }
    }
}

/// The address of a compound literal stored in a global, and read back through a pointer that
/// may point at that global: by an inline-expanded `memcmp(pos, g = (const uint8_t[]){...}, 4)`
/// (GCC at -O2, clang) or by a plain byte read (#55).  The source gives the address no value,
/// so its branch could go either way; the binary reads back the place in its frame it chose,
/// which is then the literal's.  Binaries that compare with other bytes, or leave the global
/// as it was, still differ.
#[test]
fn compound_literal_read_back() {
    let src = corpus("block_literals.c");
    for cc in [&GCC_M0, &GCC_M4, &GCC_M33, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        let gcc = cc.name.contains("gcc");
        for opt in ["-Os", "-O2"] {
            // (4: m4 compares with another literal, 5: m4 leaves g as it was, 6: m5 leaves g
            // as it was, 7: m5 reads another byte of the literal.)
            for (n, victim) in [(4, "m4"), (5, "m4"), (6, "m5"), (7, "m5")] {
                let what = format!("{} {:?} {opt} mutant {n}", cc.name, cc.flags);
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                let status = &func(&r, victim).status;
                assert_ne!(*status, Status::Proved, "{what}\n{}", describe(&r));
                // (Where the binary's g is left as it was, its old value could be the
                // literal's address on some input, and where the literal's other byte is read
                // the paths that call agree only for another place in the frame: GCC at -O2
                // and clang meet these first, and cverif does not call them a difference.)
                let firm = n == 4 || (n == 5 && !(gcc && opt == "-O2")) || (n == 6 && opt == "-Os" && gcc);
                if firm {
                    assert!(matches!(status, Status::Mismatch(_)), "{what}\n{}", describe(&r));
                }
            }
        }
    }
}

/// `__ARM_FEATURE_CMSE` is predefined as the compiler does: 1 on an ARMv8-M core, 3 when the
/// unit records `-mcmse`, not at all on an older core.  A binary built with another value
/// (the macro undefined or redefined on the command line) differs.
#[test]
fn cmse_feature_macro() {
    let src = corpus("cmse_feature.c");
    for cc in [&GCC_M33, &GCC_M23, &GCC_M4] {
        if !have(cc) {
            continue;
        }
        let v8m = cc.flags.iter().any(|f| f.ends_with("-m33") || f.ends_with("-m23"));
        let mut builds: Vec<&[&str]> = vec![&["-Os", "-g"]];
        if v8m {
            builds.push(&["-Os", "-g", "-mcmse"]);
        }
        for flags in builds {
            let what = format!("{:?} {flags:?}", cc.flags);
            let r = check(&build(cc, &src, flags), &src);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            if !v8m {
                continue;
            }
            // The other value: what the record says is the value the source is read with.
            let other = if flags.contains(&"-mcmse") {
                "-D__ARM_FEATURE_CMSE=1"
            } else {
                "-D__ARM_FEATURE_CMSE=3"
            };
            for wrong in [&["-U__ARM_FEATURE_CMSE"][..], &["-U__ARM_FEATURE_CMSE", other][..]] {
                let flags = [flags, wrong].concat();
                let r = check(&build(cc, &src, &flags), &src);
                let victim = if wrong.len() == 1 { "fault_pc" } else { "periph_read" };
                let differs = matches!(func(&r, victim).status, Status::Mismatch(_));
                assert!(differs, "{what} {wrong:?}\n{}", describe(&r));
            }
        }
    }
}

/// A result that rests on a run-time routine with no contract its code is proved against
/// (soft-float arithmetic and conversions, the run-time ABI's floating-point comparisons where
/// the program passes floating-point values in their registers), or on an unproved form of
/// libgcc's 64-bit division (the signed routine or ARMv6-M shift-and-subtract loop), is
/// INCONCLUSIVE and names the routine.
fn on_unproved_routine(f: &cverif::verify::FuncReport) -> bool {
    matches!(&f.status, Status::Inconclusive(m)
    if m.starts_with("rests on what the run-time routine")
        && ((m.contains("no contract") && !m.contains("against its contract"))
            || ["__aeabi_uldivmod", "__aeabi_ldivmod"].iter().any(|r| {
                m.contains(&format!("{r} (INCONCLUSIVE against its contract)"))
            })))
}

/// libgcc's routine through which GCC calls into the non-secure state.
const NS_HELPER: &str = "__gnu_cmse_nonsecure_call";

/// Verify `image` against `src` read with the macros `defs`.
fn check_with(image: &Image, src: &Path, defs: &[&str]) -> Report {
    check_units(image, &[src.to_path_buf()], defs)
}

/// Verify `image` against the units `srcs` (in that order), read with the macros `defs`.
fn check_units(image: &Image, srcs: &[PathBuf], defs: &[&str]) -> Report {
    let mut copts = cverif::c::Options::for_image(image);
    copts
        .defines
        .extend(defs.iter().map(|d| (d.to_string(), "1".to_string())));
    let prog = cverif::c::parse_files(srcs, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    // (Without the results of the library routines linked in: see `check`.)
    let mut r = verify(&prog, image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

/// A call through a `cmse_nonsecure_call` pointer, which GCC makes through libgcc's
/// `__gnu_cmse_nonsecure_call` with the target in r4, is the source's call: the helper's code
/// is proved to make that call (`BLXNS`) with nothing of the caller's in the registers, and no
/// result names an assumption about it.  Wrong binaries differ: the target's bit 0 left set
/// (a call that stays in the secure state), an ordinary call where the source makes a
/// non-secure one and the reverse, and an unused argument register left holding the caller's
/// data.  A helper that leaves r9 or the flags holding the caller's data, changes an
/// argument or does not restore r9 is not proved, and nothing that calls it is.  Without the
/// helper's code (not linked) no function calling it is verified.  The
/// attribute is the function type's however the declaration gives it: on the function type,
/// inside the declarator, or among the specifiers of a typedef, an object or a type name of
/// a pointer type (#90); not among those of a parameter or a member, where GCC ignores it.
#[test]
fn cmse_nonsecure_calls() {
    let src = corpus("cmse_nscall.c");
    for cc in [&GCC_M33, &GCC_M23] {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{:?} {opt}", cc.flags);
            let flags = [opt, "-mcmse"];
            // (Linked with libgcc: the helper's code, and that of the floating-point routines
            // of a core without a unit, which nothing proves: `callf` rests on them.)
            let r = check(&build(cc, &src, &flags), &src);
            // (Functions that make no non-secure call: the attribute applies to nothing in
            // the `ignored` ones.)
            let plain_fn = |n: &str| matches!(n, "ignored" | "ignored_param" | "ignored_member" | "set_cb");
            let soft_float = |f: &cverif::verify::FuncReport| matches!(&f.status, Status::Inconclusive(m) if m.contains("run-time routine") && !m.contains(NS_HELPER));
            for f in &r.funcs {
                if f.name == "callf" && soft_float(f) {
                    continue;
                }
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
                assert!(
                    f.assumes.iter().all(|a| !a.contains(NS_HELPER)),
                    "{what}\n{}",
                    describe(&r)
                );
                assert_eq!(
                    f.modulo.iter().any(|m| m.0 == NS_HELPER),
                    !plain_fn(&f.name),
                    "{what}\n{}",
                    describe(&r)
                );
            }
            // The helper unlinked: its callers are not verified.
            let r = check(&build_as(cc, &src, &flags, false), &src);
            for f in r.funcs.iter().filter(|f| !plain_fn(&f.name)) {
                assert!(!matches!(f.status, Status::Proved), "{what} unlinked\n{}", describe(&r));
            }
            // A helper of its own that leaks, changes an argument or loses r9.
            for m in 1..=4 {
                let r = check(&with_helper(cc, &src, &flags, m), &src);
                for f in r.funcs.iter().filter(|f| !plain_fn(&f.name)) {
                    assert!(
                        !matches!(f.status, Status::Proved),
                        "{what} helper mutant {m}\n{}",
                        describe(&r)
                    );
                }
            }
            for target in ["call_ns", "wrapper"] {
                let mutants: [(&str, Edit); 3] = [
                    (
                        "bit 0 of the target kept",
                        Box::new(move |t| {
                            in_function(t, target, |f| {
                                replace_nth(
                                    &replace_nth(f, "\tlsrs\tr4, r4, #1\n", "", 0),
                                    "\tlsls\tr4, r4, #1\n",
                                    "",
                                    0,
                                )
                            })
                        }),
                    ),
                    (
                        "an ordinary call",
                        Box::new(move |t| {
                            in_function(t, target, |f| f.replace("bl\t__gnu_cmse_nonsecure_call", "blx\tr4"))
                        }),
                    ),
                    (
                        "r1 not cleared",
                        Box::new(move |t| {
                            in_function(t, target, |f| {
                                let f = f.replace("\tmovs\tr1, r4\n", "");
                                f.replace("\tmov\tr1, r4\n", "")
                            })
                        }),
                    ),
                ];
                for (name, edit) in mutants {
                    let r = check(&build_edited(cc, &src, &flags, edit), &src);
                    assert!(
                        matches!(func(&r, target).status, Status::Mismatch(_)),
                        "{what} mutant {name} of {target}\n{}",
                        describe(&r)
                    );
                }
            }
            // The source and the binary disagree on which calls are non-secure.
            let plain = build(cc, &src, &[opt, "-mcmse", "-DPLAIN"]);
            let ns = build(cc, &src, &flags);
            for (image, defs) in [(&plain, &[][..]), (&ns, &["PLAIN"][..])] {
                let r = check_with(image, &src, defs);
                for f in r.funcs.iter().filter(|f| !plain_fn(&f.name)) {
                    // (`callf` on a core without a floating-point unit: not verified, above.)
                    assert!(
                        matches!(f.status, Status::Mismatch(_)) || (f.name == "callf" && soft_float(f)),
                        "{what} {defs:?}\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// The object `src` compiles to with `flags`, linked with the non-secure call helper of
/// `cmse_helper_bad.S` built with `-DMUTANT=m` (see there), then with the library routines
/// it calls.
fn with_helper(cc: &Cc, src: &Path, flags: &[&str], m: u32) -> Image {
    let (obj, helper, both) = (unique("o"), unique("o"), unique("o"));
    let run = |cmd: &mut Command| {
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    run(Command::new(cc.name)
        .args(cc.flags)
        .args(["-std=gnu11", "-w", "-c"])
        .args(flags)
        .arg(src)
        .arg("-o")
        .arg(&obj));
    run(Command::new("arm-none-eabi-gcc")
        .args(cc.flags)
        .args(["-mcmse", "-c", &format!("-DMUTANT={m}")])
        .arg(corpus("cmse_helper_bad.S"))
        .arg("-o")
        .arg(&helper));
    run(Command::new("arm-none-eabi-ld")
        .args(["--no-warn-mismatch", "-r", "-o"])
        .arg(&both)
        .arg(&obj)
        .arg(&helper));
    let image = linked(cc, &both);
    for f in [&obj, &helper, &both] {
        let _ = std::fs::remove_file(f);
    }
    image
}

/// A non-secure image linked at `text` against the import library of a secure image (whose
/// gateways are at 0x0c05ee80): the calls to the gateways go through the linker's long-branch
/// veneers when they are far away.
fn link_nonsecure(text: &str) -> Image {
    let (sobj, selfie, implib, nobj, nelf) = (unique("o"), unique("elf"), unique("o"), unique("o"), unique("elf"));
    let run = |cmd: &mut Command| {
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    let gcc = || {
        let mut c = Command::new("arm-none-eabi-gcc");
        c.args(GCC_M33.flags).args(["-Os", "-g"]);
        c
    };
    run(gcc()
        .args(["-mcmse", "-c"])
        .arg(corpus("cmse_secure.c"))
        .arg("-o")
        .arg(&sobj));
    run(gcc()
        .args(["-nostdlib", "-Wl,-e,_start", "-Wl,-Ttext=0x0c000000"])
        .args(["-Wl,--section-start=.gnu.sgstubs=0x0c05ee80", "-Wl,--cmse-implib"])
        .arg(format!("-Wl,--out-implib={}", implib.display()))
        .arg(&sobj)
        .arg("-o")
        .arg(&selfie));
    run(gcc().arg("-c").arg(corpus("cmse_ns.c")).arg("-o").arg(&nobj));
    run(gcc()
        .args(["-nostdlib", "-Wl,-e,_start"])
        .arg(format!("-Wl,-Ttext={text}"))
        .arg(&nobj)
        .arg(&implib)
        .arg("-o")
        .arg(&nelf));
    let image = Image::from_elf(&std::fs::read(&nelf).unwrap()).expect("load ELF");
    for f in [&sobj, &selfie, &implib, &nobj, &nelf] {
        let _ = std::fs::remove_file(f);
    }
    image
}

/// Calls through the linker's long-branch veneer to a secure gateway of another image, whose
/// address only the import library's absolute symbol gives, are calls to the gateway's
/// function; so are direct calls where it is in reach.  A veneer that goes to another
/// gateway, or to an address no symbol names, is a difference.
#[test]
fn cmse_gateway_veneers() {
    if !have(&GCC_M33) {
        return;
    }
    let src = corpus("cmse_ns.c");
    let far = link_nonsecure("0x08040000");
    let r = check(&far, &src);
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "\n{}", describe(&r));
    }
    assert_eq!(r.veneers, 2, "\n{}", describe(&r));
    let near = link_nonsecure("0x0c050000");
    let r = check(&near, &src);
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "\n{}", describe(&r));
    }
    // The veneer's literal changed: to the other gateway, to an address nothing names.
    let at = far.func("__smcall_invoke_veneer").expect("veneer").addr + 4;
    let other = far
        .externals
        .iter()
        .find(|e| e.1 == "other_entry")
        .map(|e| *e.0)
        .expect("other_entry");
    for (what, word) in [("other gateway", other | 1), ("nothing", other + 0x41)] {
        let mut image = far.clone();
        let seg = (image.segments.iter_mut())
            .find(|s| (s.addr..s.addr + s.data.len() as u32).contains(&at))
            .unwrap();
        let o = (at - seg.addr) as usize;
        seg.data[o..o + 4].copy_from_slice(&word.to_le_bytes());
        let r = check(&image, &src);
        for victim in ["invoke0", "invoke2"] {
            assert!(
                matches!(func(&r, victim).status, Status::Mismatch(_)),
                "{what}\n{}",
                describe(&r)
            );
        }
        assert_eq!(func(&r, "other").status, Status::Proved, "{what}\n{}", describe(&r));
    }
}

/// Switch statements as ARM Compiler 5 compiles them for Thumb-1 (#59): the value in r3, a
/// call of `__ARM_common_switch8` (or a sibling with halfword entries) and the table of
/// cases after the call.  The helper's code is executed on the caller's path, not trusted by
/// name: a wrong table entry, a wrong count, a helper that clobbers a register its caller
/// needs or one that saves too little, and a helper whose default entry is off by one are
/// differences.  Discovery reads the byte table after a call of the helper, which it
/// recognises by its code, as a jump table.
#[test]
fn armcc_switch_helpers() {
    if !have(&GCC_M0) {
        return;
    }
    let src = corpus("armcc_switch.c");
    let build = |m: u32| {
        let d = format!("-DMUTANT={m}");
        link(&[(&GCC_M0, "armcc_switch.S", &[&d])])
    };
    let image = build(0);
    let r = check(&image, &src);
    for name in ["classify", "pick", "wide", "count"] {
        assert_eq!(func(&r, name).status, Status::Proved, "{}", describe(&r));
    }
    // (mutant, functions it must not leave proved, of which those that must be differences)
    let mutants: [(u32, &[&str], &[&str]); 8] = [
        (1, &["classify"], &["classify"]),
        (2, &["classify"], &["classify"]),
        (3, &["pick"], &["pick"]),
        (4, &["classify", "pick"], &["classify", "pick"]),
        (5, &["classify", "pick"], &["classify", "pick"]),
        (6, &["classify", "pick"], &["classify"]),
        (7, &["wide"], &["wide"]),
        (8, &["count"], &["count"]),
    ];
    for (m, wrong, differ) in mutants {
        let r = check(&build(m), &src);
        for name in wrong {
            let st = &func(&r, name).status;
            assert!(
                !matches!(st, Status::Proved | Status::Bounded(_)),
                "mutant {m}\n{}",
                describe(&r)
            );
            if differ.contains(name) {
                assert!(matches!(st, Status::Mismatch(_)), "mutant {m}\n{}", describe(&r));
            }
        }
    }
    // Discovery: the tables after the calls of __ARM_common_switch8 are data and the cases
    // after them code of the caller (the symbol sizes are right).
    let mut dopts = cverif::discover::Options::default();
    dopts.no_vectors = true;
    let a = cverif::discover::discover(&image, &dopts);
    for name in ["classify", "pick"] {
        let f = image.func(name).expect("symbol");
        assert!(
            !(a.discovery.findings.iter()).any(|x| x.name == name && x.kind == "wrong-size"),
            "{name}: {:?}",
            a.discovery.findings
        );
        let table = f.addr + 8;
        assert!(
            (a.discovery.ranges.iter())
                .any(|g| g.kind == cverif::discover::Kind::Pool && g.certain && g.start <= table && table < g.end),
            "{name}: {:?}",
            a.discovery.ranges
        );
    }
}

/// Switches one after the other in code without loops (#62), each mapping its value to one of
/// fourteen constants (14^5 ways through `five`) or changing two variables with cases that fall
/// through, cover a range or are left to no default (`mix`): the source merges the cases of
/// each switch into a choice on its value, and the binary the ways of a jump table or of a
/// switch helper (the call of `__ARM_common_switch8`, as ARM Compiler 5 compiles them), or
/// the region of its trees of comparisons as a whole (`sparse`: sparse cases, placed out of
/// line, threaded into the next switch), so that each switch costs its cases and not a
/// product.  Proved for the compilers' tables of values, jump tables, table branches and
/// trees, and for the helper.  A wrong value in one switch, a wrong case count, a table entry
/// that goes to another case, a default that goes to a case and a case that goes on after
/// the wrong switch are differences, also to the exploration with merged regions alone.
#[test]
fn consecutive_switches() {
    let src = corpus("switches.c");
    for cc in [&GCC_M0, &GCC_M3, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-O2", "-Os", "-O1"] {
            let r = check(&build(cc, &src, &[opt]), &src);
            for name in ["five", "mix", "sparse"] {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{} {:?} {opt}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
            for (m, victim) in [(1, "five"), (2, "mix"), (3, "sparse"), (4, "sparse")] {
                let d = format!("-DMUTANT={m}");
                let image = build(cc, &src, &[opt, &d]);
                // (And what the exploration with merged regions says by itself: a difference
                // is then reported from the exploration path by path.)
                for merged in [false, true] {
                    let r = if merged {
                        check_merged(&image, &src)
                    } else {
                        check(&image, &src)
                    };
                    assert!(
                        matches!(func(&r, victim).status, Status::Mismatch(_)),
                        "{} {:?} {opt} mutant {m} (merged: {merged})\n{}",
                        cc.name,
                        cc.flags,
                        describe(&r)
                    );
                }
            }
        }
    }
    if !have(&GCC_M0) {
        return;
    }
    let helper = |m: u32| {
        let d = format!("-DMUTANT={m}");
        link(&[
            (&GCC_M0, "switches.S", &[&d]),
            (&GCC_M0, "armcc_switch.S", &["-DMUTANT=0"]),
        ])
    };
    let r = check(&helper(0), &src);
    assert_eq!(func(&r, "five").status, Status::Proved, "{}", describe(&r));
    for m in 1..=4 {
        let r = check(&helper(m), &src);
        assert!(
            matches!(func(&r, "five").status, Status::Mismatch(_)),
            "helper mutant {m}\n{}",
            describe(&r)
        );
    }
}

/// Consecutive switches followed by a local buffer handed to a call, one byte of which only
/// one way of an `if` writes (issue #65): the switches' ways are still merged, for the
/// compilers' tables and for ARM Compiler 5's switch helper (13^4 ways through one by one).
/// A wrong byte where the source writes it, that byte left unwritten there and a wrong count
/// are differences (found path by path, given the paths to reach them), also to the
/// exploration with merged regions alone.
/// A byte written where the source leaves it uninitialised is not: no callee may depend on it,
/// and exploring path by path says the same.
#[test]
fn switches_then_partly_written_buffer() {
    let src = corpus("switch_buf.c");
    let run = |image: &Image, merged: bool, paths: usize| {
        let srcs = [src.clone()];
        let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
        // (The default budget: the merged exploration gets a quarter of it.)
        let mut opts = Options::default();
        if paths > 0 {
            opts.work_limit = 1_000_000;
            opts.limits.max_paths = paths;
        }
        opts.jobs = 2;
        opts.merge_only = merged;
        opts.only = vec!["buf".into()];
        verify(&prog, image, &opts)
    };
    let expect = |image: &Image, m: u32, what: &str| {
        if m <= 1 {
            let r = run(image, false, 0);
            assert_eq!(
                func(&r, "buf").status,
                Status::Proved,
                "{what} mutant {m}\n{}",
                describe(&r)
            );
            return;
        }
        for merged in [false, true] {
            let r = run(image, merged, 5000);
            assert!(
                matches!(func(&r, "buf").status, Status::Mismatch(_)),
                "{what} mutant {m} (merged: {merged})\n{}",
                describe(&r)
            );
        }
    };
    for cc in [&GCC_M0, &GCC_M3, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-O2", "-Os", "-O1"] {
            for m in 0..=4 {
                let d = format!("-DMUTANT={m}");
                let what = format!("{} {:?} {opt}", cc.name, cc.flags);
                expect(&build(cc, &src, &[opt, &d]), m, &what);
            }
        }
    }
    if !have(&GCC_M0) {
        return;
    }
    for m in 0..=4 {
        let d = format!("-DMUTANT={m}");
        let image = link(&[
            (&GCC_M0, "switch_buf.S", &[&d]),
            (&GCC_M0, "armcc_switch.S", &["-DMUTANT=0"]),
        ]);
        expect(&image, m, "helper");
    }
}

/// The address of a peripheral register, `&PERIPH->REG` with `PERIPH` an integer constant
/// cast to a structure pointer (CMSIS), in the initializer of a static object: GCC and clang
/// fold it to the base plus the member's offset (Trezor's `trustzone.c` and `i2c_bus.c`,
/// #72), and the unit was skipped.  The tables' contents agree with the compilers', and the
/// code that stores through them is proved; a store to another register, a table naming
/// another register, and another value written through it are differences.
#[test]
fn register_addresses_in_static_tables() {
    let src = corpus("periph_addr.c");
    for cc in [&GCC_M0, &GCC_M4, &GCC_M33, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2", "-O0"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert!(
                r.data_issues.is_empty(),
                "{what}: {:?}\n{}",
                r.data_issues,
                describe(&r)
            );
            assert!(r.funcs.len() >= 6, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=1"]), &src);
            assert!(
                matches!(func(&r, "set_first").status, Status::Mismatch(_)),
                "{what} mutant 1\n{}",
                describe(&r)
            );
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=2"]), &src);
            assert!(!r.data_issues.is_empty(), "{what} mutant 2\n{}", describe(&r));
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=3"]), &src);
            assert!(
                matches!(func(&r, "unsecure").status, Status::Mismatch(_)),
                "{what} mutant 3\n{}",
                describe(&r)
            );
        }
    }
}

/// Calls through function pointers that return values of different widths on different
/// paths (ST's `USBD_StdDevReq` with its descriptor callbacks inlined, issue #71): proved,
/// where the `uint8_t` result of the first path's call was handed to the second path as the
/// pointer its call returns (an internal error).  The pointer stored or passed in part, or
/// off by one, a length read as a byte, and the byte result stored in padding are differences.
#[test]
fn indirect_calls_of_different_widths() {
    let src = corpus("indirect_widths.c");
    for cc in ALL.iter().copied().chain([&GCC_M33]) {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let mut flags = vec![opt];
            if cc.flags.contains(&"-mcpu=cortex-m33") {
                flags.push("-mcmse");
            }
            let r = check(&build(cc, &src, &flags), &src);
            assert_eq!(
                func(&r, "request").status,
                Status::Proved,
                "{} {:?} {opt}\n{}",
                cc.name,
                cc.flags,
                describe(&r)
            );
        }
    }
    if !have(&GCC_M33) {
        return;
    }
    let mutants: [Edit; 4] = [
        Box::new(|t: &str| replace_nth(t, "\tstr\tr0, [r4, #4]", "\tstrb\tr0, [r4, #4]", 0)),
        Box::new(|t: &str| replace_nth(t, "\tmov\tr1, r0", "\tadds\tr1, r0, #1", 0)),
        Box::new(|t: &str| replace_nth(t, "\tldrh\tr2, [sp, #6]", "\tldrb\tr2, [sp, #6]", 0)),
        Box::new(|t: &str| replace_nth(t, "\tstrb\tr0, [r4, #8]", "\tstrb\tr0, [r4, #9]", 0)),
    ];
    for (i, edit) in mutants.iter().enumerate() {
        let image = build_edited(&GCC_M33, &src, &["-Os", "-mcmse"], |t| in_function(t, "request", edit));
        let r = check(&image, &src);
        assert!(
            matches!(func(&r, "request").status, Status::Mismatch(_)),
            "mutant {i}\n{}",
            describe(&r)
        );
    }
}

/// `check` with a larger budget: the copy's 20 bytes at an unknown offset into an array of
/// 65 are each a choice among its bytes, on both sides.
fn check_wide(image: &Image, src: &Path) -> Report {
    let srcs = [src.to_path_buf()];
    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 200_000;
    opts.jobs = 2;
    verify(&prog, image, &opts)
}

/// KeepKey's `address_to_script_pubkey` (issue #81): `memcpy` out of a local array at an
/// offset an opaque call returns.  A copy that reads past the end of the array is undefined
/// (C11 7.24.1p1), so the counterexamples that put it there (the binary reading the frame
/// above the array, the source zeros) are not executions: proved with each compiler.  A copy
/// of fewer bytes, from one byte further, or (in `g`, whose offset is in the array whatever
/// the call returns) from an offset the binary computes wider, which may read past the end,
/// are differences.
#[test]
fn copy_at_an_opaque_offset_in_a_local() {
    let src = corpus("copy_offset.c");
    for cc in ALL {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let r = check_wide(&build(cc, &src, &[opt]), &src);
            for name in ["f", "g", "h"] {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{} {:?} {opt}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
        }
    }
    if !have(&GCC_M3) {
        return;
    }
    type Edit = fn(&str) -> String;
    let mutants: [(&str, Edit); 3] = [
        ("f", |t| replace_nth(t, "add\tr3, r0, #20", "add\tr3, r0, #16", 0)),
        ("f", |t| {
            replace_nth(t, "add\tr0, r0, r5\n", "add\tr0, r0, r5\n\tadds\tr0, r0, #1\n", 0)
        }),
        ("g", |t| replace_nth(t, "and\tr0, r0, #15", "and\tr0, r0, #63", 0)),
    ];
    for (n, (victim, edit)) in mutants.iter().enumerate() {
        let image = build_edited(&GCC_M3, &src, &["-Os"], |t| in_function(t, victim, edit));
        let r = check_wide(&image, &src);
        assert!(
            matches!(func(&r, victim).status, Status::Mismatch(_)),
            "mutant {n}\n{}",
            describe(&r)
        );
    }
}

/// KeepKey's `bip32_node_to_string` (issue #80): a string literal passed down to a callee that
/// compares it with other literals.  The source computes those comparisons itself; a binary
/// that leaves the callee out of line calls `strcmp` on the literals, where the source's next
/// call is another one (`strncmp`, or `strcmp` on other strings): the calls are the library
/// computations the source made, and the functions are proved with each compiler.  Passing
/// another literal down, comparing with another literal, or using the result the other way
/// round are differences.
#[test]
fn string_comparisons_the_source_folds() {
    let src = corpus("folded_strcmp.c");
    for cc in ALL {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let r = check(&build(cc, &src, &[opt]), &src);
            for name in ["isAB", "f", "g"] {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{} {:?} {opt}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
        }
    }
    if !have(&GCC_M3) {
        return;
    }
    let mutants: [fn(&str) -> String; 3] = [
        // `f` passes "Ripple" down where the source passes "Ethereum".
        |t| {
            in_function(t, "f", |b| {
                let b = replace_nth(b, "ldr\tr3, .L16\n", "ldr\tr3, .L16+4\n", 0);
                replace_nth(&b, "\t.word\t.LC2\n", "\t.word\t.LC2\n\t.word\t.LC1\n", 0)
            })
        },
        // `isAB` compares with "Ethereum" where the source compares with "Cosmos".
        |t| in_function(t, "isAB", |b| replace_nth(b, "\t.word\t.LC0\n", "\t.word\t.LC2\n", 0)),
        // `isAB` takes a difference for equality.
        |t| in_function(t, "isAB", |b| replace_nth(b, "cbz\tr0, .L3", "cbnz\tr0, .L3", 0)),
    ];
    for (n, edit) in mutants.iter().enumerate() {
        let r = check(&build_edited(&GCC_M3, &src, &["-Os"], edit), &src);
        assert!(
            matches!(func(&r, "f").status, Status::Mismatch(_)),
            "mutant {n}\n{}",
            describe(&r)
        );
    }
}

/// OneKey's `layoutSignIdentity` (issue #141): `strchr` on a zero-initialised local buffer
/// that nothing was copied into on some paths.  The source computes the search itself there
/// (the bytes are known); the binary calls `strchr`, which is the library computation on the
/// bytes its own memory holds: the function is proved with each compiler.  Skipping the
/// search, searching for another character or in another string, taking the branch the
/// other way, or cutting the string elsewhere are differences.
#[test]
fn strchr_on_a_local_buffer_the_source_knows() {
    let src = corpus("strchr_local.c");
    for cc in ALL {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let r = check(&build(cc, &src, &[opt]), &src);
            assert_eq!(
                func(&r, "sign").status,
                Status::Proved,
                "{} {:?} {opt}\n{}",
                cc.name,
                cc.flags,
                describe(&r)
            );
        }
    }
    if !have(&GCC_M3) {
        return;
    }
    let mutants: [fn(&str) -> String; 5] = [
        // The binary never searches: a host with a '<' is not cut there.
        |t| replace_nth(t, "cbnz\tr6, .L3", "b\t.L3", 0),
        // It searches when the protocol is not "gpg".
        |t| replace_nth(t, "cbnz\tr6, .L3", "cbz\tr6, .L3", 0),
        // It searches for '>'.
        |t| replace_nth(t, "movs\tr1, #60", "movs\tr1, #62", 0),
        // It searches the protocol.
        |t| replace_nth(t, "mov\tr0, r5\n\tbl\tstrchr", "mov\tr0, r4\n\tbl\tstrchr", 0),
        // It cuts after the '<'.
        |t| replace_nth(t, "strb\tr6, [r0]", "strb\tr6, [r0, #1]", 0),
    ];
    for (n, edit) in mutants.iter().enumerate() {
        let r = check_hosted(
            &build_edited(&GCC_M3, &src, &["-Os"], |t| in_function(t, "sign", edit)),
            &src,
        );
        assert!(
            matches!(func(&r, "sign").status, Status::Mismatch(_)),
            "mutant {n}\n{}",
            describe(&r)
        );
    }
}

/// A store through the pointer `strchr`, `memchr` or `strrchr` returns lands in what was
/// searched, which the compilers know: GCC keeps a byte it loaded from a parameter, or a
/// global it loaded, in a register across the store, where the source reads it again.  The
/// result is a null pointer or a pointer into the searched bytes (resting on the routine's
/// code, verified as the library's), so each function is proved with each compiler.  A search
/// for the terminator, which GCC and clang make `s + strlen(s)`, is a pointer to it.  A store
/// one byte off, a store when nothing was found, a byte of the searched local kept across the
/// store, a search of another string, or a pointer one past the terminator or from a length
/// taken elsewhere are differences.
#[test]
fn stores_through_a_search_result_stay_in_what_was_searched() {
    let src = corpus("strchr_result.c");
    const FUNCS: [&str; 7] = [
        "cut_at_colon",
        "cut_line",
        "cut_block",
        "cut_last",
        "cut_first",
        "end_of",
        "last_end",
    ];
    for cc in ALL {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let r = check(&build(cc, &src, &[opt]), &src);
            for f in FUNCS {
                assert_eq!(
                    func(&r, f).status,
                    Status::Proved,
                    "{f} {} {:?} {opt}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
        }
    }
    if !have(&GCC_M3) {
        return;
    }
    type Edit = fn(&str) -> String;
    let mutants: [(&str, Edit); 8] = [
        // The store one byte past the colon found.
        ("cut_at_colon", |t| {
            replace_nth(t, "strb\tr3, [r0]", "strb\tr3, [r0, #1]", 0)
        }),
        // The search of the parameter, not of the local.
        ("cut_at_colon", |t| {
            replace_nth(t, "movs\tr1, #58\n\tmov\tr0, sp", "movs\tr1, #58\n\tmov\tr0, r4", 0)
        }),
        // A store at the null pointer where no comma was found.
        ("cut_line", |t| replace_nth(t, "\tcbz\tr0, .L", "\t@cbz\tr0, .L", 0)),
        // The store one byte before the semicolon found.
        ("cut_block", |t| {
            replace_nth(t, "strb\tr3, [r0]", "strb\tr3, [r0, #-1]", 0)
        }),
        ("cut_last", |t| {
            replace_nth(t, "strb\tr3, [r0]", "strb\tr3, [r0, #1]", 0)
        }),
        // The first byte of the local kept across a store that may be to it.
        ("cut_first", |t| replace_nth(t, "ldrb\tr2, [sp]", "mov\tr2, r4", 0)),
        // One past the terminator.
        ("end_of", |t| {
            replace_nth(t, "add\tr0, r0, r4", "adds\tr0, r0, #1\n\tadd\tr0, r0, r4", 0)
        }),
        // The length of the string from its second byte.
        ("end_of", |t| {
            replace_nth(
                t,
                "mov\tr4, r0\n\tbl\tstrlen",
                "mov\tr4, r0\n\tadds\tr0, r0, #1\n\tbl\tstrlen",
                0,
            )
        }),
    ];
    for (n, (f, edit)) in mutants.iter().enumerate() {
        let r = check_hosted(
            &build_edited(&GCC_M3, &src, &["-Os"], |t| in_function(t, f, edit)),
            &src,
        );
        assert!(
            matches!(func(&r, f).status, Status::Mismatch(_)),
            "mutant {n} of {f}\n{}",
            describe(&r)
        );
    }
}

/// A handler that looks its coin up in a table the program defines through a `static inline`
/// helper the binary inlines, whose loop returns early on error, with many paths after the
/// lookup (issue #69).  The attempts at a proof by induction from a whole path have too many
/// paths through the loop body; the stage that cuts at path prefixes then runs right away,
/// as where an attempt runs out of budget, so the verdict does not depend on which of the
/// two ended the attempt.  The verdict is the same at a higher work limit, and wrong
/// binaries are still differences.
#[test]
fn inline_table_lookup_with_many_paths_after() {
    let src = corpus("table_helper.c");
    let run = |image: &Image, limit: u64| {
        let srcs = [src.clone()];
        let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
        let mut opts = Options::default();
        opts.work_limit = limit;
        opts.jobs = 2;
        verify(&prog, image, &opts)
    };
    for cc in [&GCC_M3, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let image = build(cc, &src, &[opt]);
            let low = run(&image, 30_000);
            let high = run(&image, 120_000);
            let (a, b) = (&func(&low, "handle_sign").status, &func(&high, "handle_sign").status);
            assert!(!matches!(a, Status::Mismatch(_)), "{what}\n{}", describe(&low));
            if cc.name == "clang" {
                assert_eq!(*a, Status::Proved, "{what}\n{}", describe(&low));
            }
            if *a == Status::Proved {
                assert_eq!(*b, Status::Proved, "{what} (higher work limit)\n{}", describe(&high));
            }
            for m in ["1", "2"] {
                let d = format!("-DMUTANT={m}");
                let r = run(&build(cc, &src, &[opt, &d]), 30_000);
                assert!(
                    matches!(func(&r, "handle_sign").status, Status::Mismatch(_)),
                    "{what} mutant {m}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// The same lookup called in a loop of the caller's own (issue #69): with GCC at `-O2` an
/// attempt from a whole path has too many paths through the loop body, and the stage that
/// cuts at path prefixes then runs before the plans after it, which used to leave the solver
/// so loaded that a later attempt ran out of budget at any work limit.  Proved at a work
/// limit and at a higher one; wrong binaries are still differences.
#[test]
fn inline_table_lookup_in_a_loop() {
    let src = corpus("table_sum.c");
    let run = |image: &Image, limit: u64| {
        let srcs = [src.clone()];
        let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
        let mut opts = Options::default();
        opts.work_limit = limit;
        opts.jobs = 2;
        opts.only = vec!["loop0".into()];
        verify(&prog, image, &opts)
    };
    if !have(&GCC_M0) {
        eprintln!("skipping: arm-none-eabi-gcc not available");
        return;
    }
    let image = build(&GCC_M0, &src, &["-O2"]);
    for limit in [120_000, 250_000] {
        let r = run(&image, limit);
        assert_eq!(
            func(&r, "loop0").status,
            Status::Proved,
            "limit {limit}\n{}",
            describe(&r)
        );
    }
    for m in ["1", "2"] {
        let d = format!("-DMUTANT={m}");
        let r = run(&build(&GCC_M0, &src, &["-O2", &d]), 120_000);
        assert!(
            matches!(func(&r, "loop0").status, Status::Mismatch(_)),
            "mutant {m}\n{}",
            describe(&r)
        );
    }
}

/// A constant table of pointers to peripheral registers, `volatile uint32_t *const t[]`, is
/// an ordinary constant object: only what its elements point to is volatile.  It was taken
/// for a volatile object (whose bytes the image does not vouch for), and code that reads the
/// table from memory on every use (GCC and clang -O0, clang -O1) was reported as omitting the
/// source's access to the register.  Proved now at every level; another register written or
/// read, another table, another value, another word of a constant volatile object and an
/// extra read are still differences.
#[test]
fn tables_of_pointers_to_volatile_registers() {
    let src = corpus("volatile_tables.c");
    for cc in [&GCC_M0, &GCC_M3, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-O0", "-O1", "-Os"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert!(
                r.data_issues.is_empty(),
                "{what}: {:?}\n{}",
                r.data_issues,
                describe(&r)
            );
            assert_eq!(r.funcs.len(), 7, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            for (m, name) in [
                (1, "write_two"),
                (2, "read_first"),
                (4, "write_all"),
                (5, "read_sum"),
                (6, "read_cfg"),
                (7, "read_vtab"),
            ] {
                let r = check(&build(cc, &src, &[opt, &format!("-DMUTANT={m}")]), &src);
                assert!(
                    matches!(func(&r, name).status, Status::Mismatch(_)),
                    "{what} mutant {m}\n{}",
                    describe(&r)
                );
            }
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=3"]), &src);
            assert!(!r.data_issues.is_empty(), "{what} mutant 3\n{}", describe(&r));
        }
    }
}

/// An error callback reached with a string literal (#83, libsecp256k1's `ARG_CHECK`): a
/// function whose type is not the pointer's is no target of the call (calling it through the
/// pointer is undefined, C11 6.5.2.2p9), and a path on which the callee writes into the
/// literal is undefined (6.4.5p7): the linker placed an equal literal twice, as the tails of
/// two longer ones, and the two sides may use either copy.  Proved comparing the calls and
/// following every callee; the other literal passed, or another pointer for the callback's
/// data, are differences.
#[test]
fn callback_with_a_string_literal() {
    let src = corpus("callback_literal.c");
    let run = |image: &Image, modular: bool| {
        let srcs = [src.clone()];
        let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
        let mut opts = Options::default();
        opts.work_limit = 30_000;
        opts.jobs = 2;
        opts.modular = modular;
        verify(&prog, image, &opts)
    };
    for cc in [&GCC_M0, &GCC_M3, &GCC_M4] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let image = link(&[(cc, "callback_literal.c", &[opt])]);
            for modular in [true, false] {
                let r = run(&image, modular);
                for f in &r.funcs {
                    assert_eq!(
                        f.status,
                        Status::Proved,
                        "{} {:?} {opt} modular {modular}\n{}",
                        cc.name,
                        cc.flags,
                        describe(&r)
                    );
                }
            }
        }
    }
    if !have(&GCC_M3) {
        return;
    }
    let mutants: [(&str, Edit); 2] = [
        (
            "the other literal",
            Box::new(|t: &str| replace_nth(t, "\t.word\t.LC0\n\t.word\t.LC1", "\t.word\t.LC1\n\t.word\t.LC0", 0)),
        ),
        (
            "the context for the callback's data",
            Box::new(|t: &str| replace_nth(t, "\tldrd\tr3, r1, [r0]", "\tldr\tr3, [r0]\n\tmov\tr1, r0", 0)),
        ),
    ];
    for (what, edit) in mutants {
        let image = build_edited(&GCC_M3, &src, &["-Os"], |t| in_function(t, "pubkey_parse", &edit));
        for modular in [true, false] {
            let r = run(&image, modular);
            assert!(
                matches!(func(&r, "pubkey_parse").status, Status::Mismatch(_)),
                "{what}, modular {modular}\n{}",
                describe(&r)
            );
        }
    }
}

/// The floating-point built-ins of newlib's `<math.h>` (#86): `copysignf`, which GCC and clang
/// expand inline in a hosted program (GCC for ARMv8-M with a `vselge.f32` between the two
/// zeros) and call with `-fno-builtin`, is the IEEE operation either way; `__builtin_signbitf`,
/// `__builtin_isinf_sign`, `__builtin_isnan`, `__builtin_isfinite`, `__builtin_inff` and
/// `__builtin_nanf("")` are known, with the value each compiler gives `signbit` (GCC the sign
/// bit in place, clang 1).  Proved with hard float on Cortex-M33 and soft-float calls on
/// Cortex-M4, and on Cortex-M0 with `-fno-builtin`; the sign taken from the wrong operand,
/// `signbit` inverted, the infinity's sign wrong and each other change are differences.
#[test]
fn float_builtins() {
    const GCC_M33_HARD: Cc = Cc {
        name: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m33", "-mfloat-abi=hard", "-mfpu=fpv5-sp-d16"],
    };
    const GCC_M4_SOFTFP: Cc = Cc {
        name: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m4", "-mfloat-abi=softfp", "-mfpu=fpv4-sp-d16"],
    };
    const CLANG_M33_HARD: Cc = Cc {
        name: "clang",
        flags: &[
            "--target=armv8m.main-none-eabi",
            "-mthumb",
            "-mcpu=cortex-m33",
            "-mfloat-abi=hard",
            "-mfpu=fpv5-sp-d16",
        ],
    };
    const CLANG_M4_SOFTFP: Cc = Cc {
        name: "clang",
        flags: &[
            "--target=armv7em-none-eabi",
            "-mthumb",
            "-mcpu=cortex-m4",
            "-mfloat-abi=softfp",
            "-mfpu=fpv4-sp-d16",
        ],
    };
    const MUTANTS: &[(u32, &str)] = &[
        (1, "zero_like"),
        (2, "with_sign"),
        (3, "with_sign_d"),
        (4, "negative"),
        (5, "sign_raw"),
        (6, "sign_raw_d"),
        (7, "inf_sign"),
        (8, "inf_sign_d"),
        (9, "not_a_number"),
        (10, "finite"),
        (11, "big"),
        (12, "quiet_nan"),
        (13, "mod_sign"),
    ];
    let src = corpus("float_builtins.c");
    let builds: [(&Cc, &[&str]); 6] = [
        (&GCC_M33_HARD, &["-O0", "-Os", "-O2"]),
        (&GCC_M4_SOFTFP, &["-O0", "-Os", "-O2"]),
        (&CLANG_M33_HARD, &["-O0", "-Os", "-O2"]),
        (&CLANG_M4_SOFTFP, &["-Os", "-O2"]),
        (&GCC_M0, &["-Os -fno-builtin"]),
        (&CLANG_M0, &["-Os -fno-builtin"]),
    ];
    for (cc, opts) in builds {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in opts {
            let flags: Vec<&str> = opt.split(' ').collect();
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &flags), &src);
            assert_eq!(r.funcs.len(), 14, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert!(
                    f.status == Status::Proved || on_unproved_routine(f),
                    "{what}\n{}",
                    describe(&r)
                );
            }
            for &(m, name) in MUTANTS {
                let d = format!("-DMUTANT={m}");
                let r = check(&build(cc, &src, &[flags.as_slice(), &[d.as_str()]].concat()), &src);
                for f in &r.funcs {
                    if f.name == name {
                        // (Or a call of a routine of the math library the object is not
                        // linked with, which the mutant makes the compiler call: nothing
                        // says what it does.)
                        assert!(
                            matches!(&f.status, Status::Mismatch(_))
                                || matches!(&f.status, Status::Unsupported(m) if m.contains("whose code is not in the input")),
                            "{what} mutant {m}\n{}",
                            describe(&r)
                        );
                    } else {
                        assert!(
                            f.status == Status::Proved || on_unproved_routine(f),
                            "{what} mutant {m}\n{}",
                            describe(&r)
                        );
                    }
                }
            }
        }
    }
}

/// An object used in its own initializer (#89) is the object being declared (C11 6.2.1p7),
/// not an undeclared name nor one of an outer scope.  Elements each assigned their own value
/// inside the list (Trezor's `time_gmtime1970`) and the object's own address are proved with
/// GCC and clang; a wrong value, the wrong field, the values in each other's elements, the
/// wrong address and the outer object are differences.  A use whose result depends on the
/// order of the items (a read, another element written, an element initialized twice, the
/// address passed to a call) is `UNSUPPORTED`.
#[test]
fn object_in_its_own_initializer() {
    let src = corpus("self_init.c");
    let order = corpus("self_init_order.c");
    for cc in [&GCC_M0, &GCC_M33, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-O0", "-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert_eq!(r.funcs.len(), 4, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            for (m, name) in [(1, "f"), (2, "gmtime_tuple"), (3, "ring"), (4, "shadow"), (5, "f")] {
                let r = check(&build(cc, &src, &[opt, &format!("-DMUTANT={m}")]), &src);
                for f in &r.funcs {
                    if f.name == name {
                        assert!(
                            matches!(f.status, Status::Mismatch(_)),
                            "{what} mutant {m}\n{}",
                            describe(&r)
                        );
                    } else {
                        assert_eq!(f.status, Status::Proved, "{what} mutant {m}\n{}", describe(&r));
                    }
                }
            }
            let r = check(&build(cc, &order, &[opt]), &order);
            assert_eq!(r.funcs.len(), 6, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert!(
                    matches!(&f.status, Status::Unsupported(m) if m.contains("used in its own initializer")),
                    "{what}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// Compilers that accept `-std=c23` (GCC 14 and later, clang 18 and later); the tests that
/// use it skip the standard where the compiler refuses it.
fn has_c23(cc: &Cc) -> bool {
    let probe = corpus("c23_attrs.c");
    let out = unique("o");
    let ok = cc_cache::output(
        Command::new(cc.name)
            .args(cc.flags)
            .args(["-std=c23", "-w", "-c"])
            .arg(&probe)
            .arg("-o")
            .arg(&out),
    )
    .is_ok_and(|o| o.status.success());
    let _ = std::fs::remove_file(&out);
    ok
}

/// C23 attribute specifier sequences (issue #94): `[[fallthrough]];` and the attributes that
/// change nothing the program does are read and dropped, `[[gnu::packed]]` packs, with GCC
/// and clang in `-std=gnu11` and `-std=c23`; a missing fall-through, a wrong element and a
/// structure that is not packed are differences.  An attribute the model does not know is
/// `UNSUPPORTED`; `[[gnu::cleanup(f)]]` is modelled (issue #263, see `cleanup_attr.rs`).
#[test]
fn c23_attributes() {
    let src = corpus("c23_attrs.c");
    let unknown = corpus("c23_attrs_unknown.c");
    for cc in [&GCC_M0, &GCC_M33, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for std in ["-std=gnu11", "-std=c23"] {
            if std == "-std=c23" && !has_c23(cc) {
                eprintln!("skipping {} {:?} {std}: not available", cc.name, cc.flags);
                continue;
            }
            for opt in ["-O0", "-Os", "-O2"] {
                let what = format!("{} {:?} {std} {opt}", cc.name, cc.flags);
                let r = check(&build(cc, &src, &[std, opt]), &src);
                assert_eq!(r.funcs.len(), 3, "{what}\n{}", describe(&r));
                for f in &r.funcs {
                    assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
                }
                for (m, name) in [(1, "dispatch"), (2, "decls"), (3, "packed_size")] {
                    let r = check(&build(cc, &src, &[std, opt, &format!("-DMUTANT={m}")]), &src);
                    for f in &r.funcs {
                        if f.name == name {
                            assert!(
                                matches!(f.status, Status::Mismatch(_)),
                                "{what} mutant {m}\n{}",
                                describe(&r)
                            );
                        } else {
                            assert_eq!(f.status, Status::Proved, "{what} mutant {m}\n{}", describe(&r));
                        }
                    }
                }
                let r = check(&build(cc, &unknown, &[std, opt]), &unknown);
                assert_eq!(r.funcs.len(), 3, "{what}\n{}", describe(&r));
                for f in &r.funcs {
                    if f.name == "cleanup" {
                        assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
                        continue;
                    }
                    assert!(
                        matches!(&f.status, Status::Unsupported(m) if m.contains("is not modelled")),
                        "{what}\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// `aligned` on a typedef (issue #113): the type has the structure's members, offsets and
/// `sizeof` and the typedef's alignment, lower or higher, which places it as a member, an
/// array element, a local and a global, and is what `_Alignof` says; an argument of the type
/// is passed by its natural alignment; `packed` after a typedef's declarator is ignored; the
/// keys of OneKey's `config.c`, offsets into such a typedef, are proved.  Proved with GCC and
/// clang for ARMv6-M and ARMv7E-M.  Binaries built without the alignments (cverif 0.1.8's
/// reading), with the typedef packed or with the keys at other offsets are differences in
/// the functions where that changes something.  The alignment of a scalar typedef is not
/// modelled: the function that names it is unsupported, not the unit.
#[test]
fn typedef_alignment() {
    let src = corpus("typedef_aligned.c");
    let layout = [
        "holder_off",
        "read_delay",
        "write_delay",
        "many_read",
        "big_read",
        "buf_read",
        "both_layout",
        "local_holder",
        "global_holder",
    ];
    for cc in [&GCC_M0, &GCC_M4, &CLANG_M0, &CLANG_M4] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-O0", "-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            for m in 0..=3 {
                let r = check(&build(cc, &src, &[opt, &format!("-DMUTANT={m}")]), &src);
                assert_eq!(r.funcs.len(), 15, "{what} mutant {m}\n{}", describe(&r));
                // (The table of sizes, alignments and offsets is the same as the binary's.)
                if m == 0 || m == 3 {
                    assert!(r.data_issues.is_empty(), "{what} mutant {m}: {:?}", r.data_issues);
                }
                for f in &r.funcs {
                    let differs = match m {
                        1 => layout.contains(&&*f.name),
                        2 => f.name == "packed_ignored",
                        3 => f.name == "config_get_flags",
                        _ => false,
                    };
                    if f.name == "scalar_unaligned" {
                        assert!(
                            matches!(&f.status, Status::Unsupported(w) if w.contains("aligned(1) of a typedef")),
                            "{what} mutant {m}\n{}",
                            describe(&r)
                        );
                    } else if differs {
                        assert!(
                            matches!(f.status, Status::Mismatch(_)),
                            "{what} mutant {m}: {}\n{}",
                            f.name,
                            describe(&r)
                        );
                    } else {
                        assert_eq!(
                            f.status,
                            Status::Proved,
                            "{what} mutant {m}: {}\n{}",
                            f.name,
                            describe(&r)
                        );
                    }
                }
            }
        }
    }
}

/// GNU attributes: `packed` on one member packs that member, wherever it is written in the
/// member's declaration (structures, bit-fields); a function declared `used` is verified for
/// every argument, not only for those of the calls the source makes (code the source does
/// not show may call it); attributes that change nothing the program does are dropped.  All
/// are proved with GCC and clang; binaries built without one member's `packed` are
/// differences, as is one where GCC specialised the `used` function for its callers.
/// Attributes the model does not represent (`mode`, one nobody knows) make the function
/// unsupported, also when the binary was built as if they were not there: before, they were
/// ignored, and such binaries were proved.  `cleanup` is modelled (issue #263, see
/// `cleanup_attr.rs`): the function is proved, and the binary built without the attribute,
/// which does not call the cleanup function, is a difference.
#[test]
fn gnu_attributes() {
    let src = corpus("gnu_attrs.c");
    let unmodelled = corpus("gnu_attrs_unmodelled.c");
    for cc in [&GCC_M0, &GCC_M33, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-O0", "-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert_eq!(r.funcs.len(), 6, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=1"]), &src);
            for f in &r.funcs {
                if f.name.starts_with("member_") {
                    assert!(
                        matches!(f.status, Status::Mismatch(_)),
                        "{what} mutant 1\n{}",
                        describe(&r)
                    );
                } else {
                    assert_eq!(f.status, Status::Proved, "{what} mutant 1\n{}", describe(&r));
                }
            }
            // (GCC specialises `helper` for the arguments of its calls when it is not `used`;
            // clang and -O0 do not, and their code is then the same as with the attribute.)
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=2"]), &src);
            let specialised = cc.name.contains("gcc") && opt != "-O0";
            for f in &r.funcs {
                if f.name == "helper" && specialised {
                    assert!(
                        matches!(f.status, Status::Mismatch(_)),
                        "{what} mutant 2\n{}",
                        describe(&r)
                    );
                } else {
                    assert_eq!(f.status, Status::Proved, "{what} mutant 2\n{}", describe(&r));
                }
            }
            for m in ["-DMUTANT=0", "-DMUTANT=1"] {
                let r = check(&build(cc, &unmodelled, &[opt, m]), &unmodelled);
                assert_eq!(r.funcs.len(), 3, "{what} {m}\n{}", describe(&r));
                for f in &r.funcs {
                    if f.name == "cleanup_call" {
                        if m == "-DMUTANT=0" {
                            assert_eq!(f.status, Status::Proved, "{what} {m}\n{}", describe(&r));
                        } else {
                            assert!(matches!(f.status, Status::Mismatch(_)), "{what} {m}\n{}", describe(&r));
                        }
                        continue;
                    }
                    assert!(
                        matches!(&f.status, Status::Unsupported(m) if m.contains("is not modelled")),
                        "{what} {m}\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// Designators that reach a bit-field through its structure (`.flags.a = x`, issue #93), and
/// the initializers after a designation that reaches inside a member, which continue in that
/// member (C11 6.7.9p17), in automatic and static objects, are proved with GCC and clang; a
/// brace-enclosed initializer of a member clears what an earlier one stored there.  Mutants
/// that read an initializer as the next member's, keep an overridden value or swap two
/// bit-fields are differences.
#[test]
fn designators_into_members() {
    let src = corpus("designators.c");
    for cc in [&GCC_M0, &GCC_M33, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-O0", "-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert_eq!(r.funcs.len(), 10, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            assert!(r.data_issues.is_empty(), "{what} {:?}", r.data_issues);
            for (m, name) in [
                (1, "advertise"),
                (2, "cont"),
                (3, "elements"),
                (4, "in_union"),
                (5, "rebrace"),
            ] {
                let r = check(&build(cc, &src, &[opt, &format!("-DMUTANT={m}")]), &src);
                for f in &r.funcs {
                    if f.name == name {
                        assert!(
                            matches!(f.status, Status::Mismatch(_)),
                            "{what} mutant {m}\n{}",
                            describe(&r)
                        );
                    } else {
                        assert_eq!(f.status, Status::Proved, "{what} mutant {m}\n{}", describe(&r));
                    }
                }
            }
            // The static table read the wrong way: its contents differ.
            let r = check(&build(cc, &src, &[opt, "-DMUTANT=6"]), &src);
            assert!(!r.data_issues.is_empty(), "{what} mutant 6\n{}", describe(&r));
        }
    }
}

/// GNU statement expressions with control flow inside (issue #92): Trezor's retry macro (a
/// loop with `break` and `continue`), a selection, a `break` and `continue` of the loop the
/// expression is in, a `return` and a `goto` out of it, one of type `void`, and one in each
/// kind of operand (next to calls, which are made first when they come first), are proved
/// with GCC and clang.  A wrong value in a branch, a loop that
/// runs once less or once more, `break` and `continue` exchanged, `||` for `&&` and a wrong
/// value computed are differences.  A `break` out of one in a loop's condition, and one in an
/// initializer that uses the object, are `UNSUPPORTED`.
#[test]
fn statement_expressions_with_control_flow() {
    let src = corpus("stmt_expr_flow.c");
    let unsupported = corpus("stmt_expr_flow_unsupported.c");
    for cc in [&GCC_M0, &GCC_M33, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-O0", "-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert_eq!(r.funcs.len(), 13, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            for (m, names) in [
                (1, &["first"][..]),
                (2, &["retry", "retry_cond"][..]),
                (3, &["outer_loop"][..]),
                (4, &["operands"][..]),
                (5, &["leave"][..]),
                (6, &["nested"][..]),
                (7, &["args"][..]),
            ] {
                let r = check(&build(cc, &src, &[opt, &format!("-DMUTANT={m}")]), &src);
                for f in &r.funcs {
                    if names.contains(&&*f.name) {
                        assert!(
                            matches!(f.status, Status::Mismatch(_)),
                            "{what} mutant {m}\n{}",
                            describe(&r)
                        );
                    } else {
                        assert_eq!(f.status, Status::Proved, "{what} mutant {m}\n{}", describe(&r));
                    }
                }
            }
            let r = check(&build(cc, &unsupported, &[opt]), &unsupported);
            assert_eq!(r.funcs.len(), 2, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert!(
                    matches!(&f.status, Status::Unsupported(m)
                        if m.contains("not modelled") || m.contains("used in its own initializer")),
                    "{what}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// Compile `src` to assembly with `cc` and `flags`, let `edit` change the text, assemble it and
/// link it alone (entry `_start`) with the linker flags `ld`.
fn build_linked(cc: &Cc, src: &Path, flags: &[&str], ld: &[&str], edit: &dyn Fn(&str) -> String) -> Image {
    let asm = unique("s");
    let out = Command::new(cc.name)
        .args(cc.flags)
        .args(["-std=gnu11", "-w", "-S"])
        .args(flags)
        .arg(src)
        .arg("-o")
        .arg(&asm)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = std::fs::read_to_string(&asm).unwrap();
    std::fs::write(&asm, edit(&text)).unwrap();
    let obj = unique("o");
    let out = Command::new(cc.name)
        .args(cc.flags)
        .arg("-c")
        .arg(&asm)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let elf = unique("elf");
    let cpu = cc.flags.iter().find(|f| f.starts_with("-mcpu=")).unwrap();
    let out = Command::new("arm-none-eabi-gcc")
        .args([cpu, "-mthumb", "-nostdlib", "-Wl,-Ttext=0x8000", "-Wl,-e,_start"])
        .args(ld)
        .arg(&obj)
        .arg("-lgcc")
        .arg("-o")
        .arg(&elf)
        .output()
        .unwrap();
    assert!(out.status.success(), "link: {}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&std::fs::read(&elf).unwrap()).expect("load ELF");
    for f in [&asm, &obj, &elf] {
        let _ = std::fs::remove_file(f);
    }
    image
}

/// Static arrays of which the unit only accesses some elements, at constant indices: clang
/// replaces each by one object per element accessed (`args.0`; `tab.0`, `tab.1`), which is
/// bound to the element whose place it takes, and the functions are proved (with GCC, which
/// keeps the arrays, too).  Another element read (with another initial value), an element at
/// an index the function is given, a source that reads an element the binary has no object
/// for, and a store next to the object are not proved.
#[test]
fn array_broken_up() {
    let src = corpus("sra_array.c");
    for cc in [&GCC_M0, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        let clang = cc.name == "clang";
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let image = build(cc, &src, &[opt]);
            let r = check(&image, &src);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            for (n, name) in [(1, "get"), (2, "pair"), (3, "get")] {
                let d = format!("-DMUTANT={n}");
                let r = check(&build(cc, &src, &[opt, &d]), &src);
                assert_ne!(
                    func(&r, name).status,
                    Status::Proved,
                    "{name}: {what} mutant {n}\n{}",
                    describe(&r)
                );
            }
            // (`set` is the same in both: with GCC's array in place, proved.)
            let r = check_with(&image, &src, &["WIDE"]);
            assert_ne!(func(&r, "get").status, Status::Proved, "{what} WIDE\n{}", describe(&r));
            assert_eq!(
                func(&r, "set").status == Status::Proved,
                !clang,
                "{what} WIDE\n{}",
                describe(&r)
            );
            if clang {
                // (`set` comes first, and its store is the first `strb`.)
                let image = build_edited(cc, &src, &[opt], |t| {
                    t.replacen("\tstrb\tr0, [r1]\n", "\tstrb\tr0, [r1, #1]\n", 1)
                });
                let r = check(&image, &src);
                assert!(
                    matches!(func(&r, "set").status, Status::Mismatch(_)),
                    "{what} store next to the part\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// A static its unit only stores to, never reads, whose address it never takes (issue #95):
/// GCC removes it with its stores, and the functions that store to it are proved all the same,
/// in a linked image as in an object file; so are they where the compiler keeps it (-O0), and
/// where other functions of its unit are ones the front end cannot read (issue #128).
/// It stays an object that must be located (the function unsupported where it is not) when
/// another function reads it or takes its address (even one the compiler removed), when a
/// function the front end cannot read names it (in C or in the text of its assembly), when it is
/// `volatile`, when an attribute puts it in a section of its own, and when the image does not
/// keep the local symbols of the unit (`-Wl,-x`: the object may be there without a name).  A
/// binary that stores the value somewhere else is a difference.
#[test]
fn write_only_static() {
    let src = corpus("write_only.c");
    let keep = |t: &str| t.to_string();
    let unlocated = |f: &cverif::verify::FuncReport| matches!(&f.status, Status::Unsupported(m) if m.contains("could not be located"));
    for cc in [&GCC_M0, &GCC_M4, &CLANG_M0] {
        // Every build is linked with arm-none-eabi-gcc (and its libgcc), clang's too.
        if !have(cc) || !have(&GCC_M0) {
            eprintln!(
                "skipping {} {:?}: not available, or no arm-none-eabi-gcc to link with",
                cc.name, cc.flags
            );
            continue;
        }
        let clang = cc.name == "clang";
        let (base, defs): (&[&str], &[&str]) = (&[], &[]);
        for opt in ["-Os", "-O2", "-O0"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let flags = [base, &[opt]].concat();
            let r = check_with(&build_linked(cc, &src, &flags, &[], &keep), &src, defs);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            let r = check_with(&build(cc, &src, &flags), &src, defs);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what} object file\n{}", describe(&r));
            }
            // Observable, or kept: what the compiler does with it decides (located and proved
            // where it keeps it), never the rule.
            for m in ["READ", "ADDR", "UNREAD", "UNREAD_ASM", "VOLATILE", "SECTION"] {
                let d = format!("-D{m}");
                let flags = [base, &[opt, &d]].concat();
                let defs = [defs, &[m]].concat();
                let r = check_with(&build_linked(cc, &src, &flags, &[], &keep), &src, &defs);
                let set = func(&r, "set");
                assert!(
                    set.status == Status::Proved || unlocated(set),
                    "{what} {m}\n{}",
                    describe(&r)
                );
                // GCC removes it but for `volatile`: nothing then locates it.
                if !clang && opt != "-O0" {
                    assert_eq!(unlocated(set), m != "VOLATILE", "{what} {m}\n{}", describe(&r));
                }
            }
            // Functions of the unit the front end cannot read that do not name it (issue #128):
            // proved as without them.
            {
                let flags = [base, &[opt, "-DUNREAD_OTHER"]].concat();
                let defs = [defs, &["UNREAD_OTHER"]].concat();
                let r = check_with(&build_linked(cc, &src, &flags, &[], &keep), &src, &defs);
                assert_eq!(
                    func(&r, "set").status,
                    Status::Proved,
                    "{what} UNREAD_OTHER\n{}",
                    describe(&r)
                );
            }
            // A `naked` function the unit declares first and calls, defined in another unit
            // (issue #128, Trezor's bootutils.c and sysutils.c): proved as without it.  The
            // other unit's code is its text, added to this unit's assembly.
            {
                let naked = |t: &str| {
                    format!(
                        "{t}\n\t.text\n\t.align 1\n\t.global stack_switch\n\t.syntax unified\n\t.thumb\n\t.thumb_func\n\t.type stack_switch, %function\nstack_switch:\n\tbx\tlr\n\t.size stack_switch, .-stack_switch\n"
                    )
                };
                let flags = [base, &[opt, "-DNAKED_ELSEWHERE"]].concat();
                let elsewhere = [defs, &["NAKED_ELSEWHERE"]].concat();
                let units = [src.clone(), corpus("write_only_naked.c")];
                let r = check_units(&build_linked(cc, &src, &flags, &[], &naked), &units, &elsewhere);
                assert_eq!(
                    func(&r, "set").status,
                    Status::Proved,
                    "{what} NAKED_ELSEWHERE\n{}",
                    describe(&r)
                );
                // Defined in this unit, it keeps the static observable: located and proved
                // where the compiler keeps it, never where GCC removes it.
                let flags = [base, &[opt, "-DNAKED_HERE"]].concat();
                let defs = [defs, &["NAKED_HERE"]].concat();
                let r = check_with(&build_linked(cc, &src, &flags, &[], &keep), &src, &defs);
                let set = func(&r, "set");
                assert!(
                    set.status == Status::Proved || unlocated(set),
                    "{what} NAKED_HERE\n{}",
                    describe(&r)
                );
                if !clang && opt != "-O0" {
                    assert!(unlocated(set), "{what} NAKED_HERE\n{}", describe(&r));
                }
            }
            // Without the local symbols the object may be there without a name: not proved.
            if !clang {
                let r = check_with(&build_linked(cc, &src, &flags, &["-Wl,-x"], &keep), &src, defs);
                assert!(
                    matches!(func(&r, "set").status, Status::Unsupported(_)),
                    "{what} -Wl,-x\n{}",
                    describe(&r)
                );
            }
        }
        // The value stored somewhere else: another object, or an address no object has.
        if !clang {
            for to in ["other", "0x20000100"] {
                let edit = |t: &str| {
                    in_function(t, "set", |body| {
                        let at = body.find("\tbx\tlr").expect("return");
                        format!("{}\tldr\tr2, ={to}\n\tstr\tr0, [r2]\n{}", &body[..at], &body[at..])
                    })
                };
                let r = check_with(&build_linked(cc, &src, &["-Os"], &[], &edit), &src, &[]);
                assert!(
                    matches!(func(&r, "set").status, Status::Mismatch(_)),
                    "{} {:?} store to {to}\n{}",
                    cc.name,
                    cc.flags,
                    describe(&r)
                );
            }
        }
    }
}

/// Issue #128: Trezor's `ensure` under a header's `__FILE_NAME__` fallback.  Whether the
/// compiler predefines `__FILE_NAME__` is not_sure; where it does not, the source passes the
/// build's file name to the error handler where the binary passes the base name.  That
/// difference is the reading's own: the handler is not followed for it (it was, with
/// everything it calls, for every caller), and the function is INCONCLUSIVE naming both
/// readings, with the handler's call as the difference.  Built from a file of another name it
/// is not proved; returning another value, a difference.  A callee followed after an argument
/// differed that meets an object the image does not name (linked with -x) makes the caller
/// INCONCLUSIVE, not UNSUPPORTED; never PROVED.
#[test]
fn fatal_chain() {
    let src = corpus("fatal_chain.c");
    let keep = |t: &str| t.to_string();
    for cc in [&GCC_M4, &GCC_M0] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check_with(&build_linked(cc, &src, &[opt], &[], &keep), &src, &[]);
            let checked = func(&r, "checked");
            assert!(
                matches!(&checked.status, Status::Inconclusive(m)
                    if m.contains("not_sure") && m.contains("__FILE_NAME__") && m.contains("to fatal")),
                "{what}\n{}",
                describe(&r)
            );
            assert_eq!(func(&r, "guard").status, Status::Proved, "{what}\n{}", describe(&r));
            // Another file's name: not proved under either reading.
            let r = check_with(&build_linked(cc, &src, &[opt, "-DMUTANT_FILE"], &[], &keep), &src, &[]);
            assert!(
                !matches!(func(&r, "checked").status, Status::Proved),
                "{what} MUTANT_FILE\n{}",
                describe(&r)
            );
            // Another value returned: a difference, on the path that does not fail.
            let r = check_with(&build_linked(cc, &src, &[opt, "-DRET=2"], &[], &keep), &src, &[]);
            assert!(
                matches!(func(&r, "checked").status, Status::Mismatch(_)),
                "{what} RET=2\n{}",
                describe(&r)
            );
            // `seen` without a symbol: the handler is not verified, its caller still is.
            let r = check_with(&build_linked(cc, &src, &[opt], &["-Wl,-x"], &keep), &src, &[]);
            assert!(
                !matches!(func(&r, "halt").status, Status::Proved | Status::Mismatch(_)),
                "{what} -x\n{}",
                describe(&r)
            );
            assert_eq!(func(&r, "guard").status, Status::Proved, "{what} -x\n{}", describe(&r));
            // Another code passed: the handler, followed, stores it where the image names
            // nothing.  Not proved; INCONCLUSIVE, the object being the handler's.
            let r = check_with(
                &build_linked(cc, &src, &[opt, "-DCODE=8"], &["-Wl,-x"], &keep),
                &src,
                &[],
            );
            assert!(
                matches!(&func(&r, "guard").status, Status::Inconclusive(m) if m.contains("could not be located")),
                "{what} -x CODE=8\n{}",
                describe(&r)
            );
        }
    }
}

/// An `_Atomic` object accessed as a plain lvalue (a load, a store, `++`, `+=`, through an
/// atomic pointer, the whole of an atomic structure or a member of one) is `UNSUPPORTED`:
/// the access is atomic and sequentially consistent, which the model does not represent.
/// It used to be read as a plain access, and the binary of the same code without `_Atomic`
/// (no barriers, a torn read-modify-write) was proved.  The same objects accessed through
/// the atomic built-ins are still proved.  An atomic structure whose atomic type the
/// compilers lay out differently (4 bytes aligned to 2) refuses the unit.
#[test]
fn atomic_qualified_objects() {
    let src = corpus("atomic_qual.c");
    let plain = ["st", "ld", "inc", "add", "peek", "whole", "member"];
    for cc in [&GCC_M3, &GCC_M0, &CLANG_M3, &CLANG_M0] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for flags in [&["-Os"][..], &["-Os", "-DPLAIN"]] {
            // `box.a` on an atomic structure is what the test is about; some clang
            // releases reject it by default (`-Watomic-access` is an error there).
            let flags = if cc.name == "clang" {
                [flags, &["-Wno-atomic-access"]].concat()
            } else {
                flags.to_vec()
            };
            let flags = &flags[..];
            let r = check(&build(cc, &src, flags), &src);
            let what = format!("{} {:?} {flags:?}", cc.name, cc.flags);
            assert_eq!(r.funcs.len(), 8, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                if plain.contains(&f.name.as_str()) {
                    assert!(
                        matches!(&f.status, Status::Unsupported(m) if m.contains("_Atomic")),
                        "{what}\n{}",
                        describe(&r)
                    );
                } else {
                    assert!(
                        f.status == Status::Proved || unlinked_atomic(f),
                        "{what}\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
    let layout = unique("c");
    std::fs::write(&layout, "struct two { short a, b; };\n_Atomic struct two pair;\n").unwrap();
    let Err(e) = cverif::c::parse_files(std::slice::from_ref(&layout), &Default::default()) else {
        panic!("an atomic structure of 4 bytes aligned to 2 was read");
    };
    assert!(e.contains("layout"), "{e}");
    let _ = std::fs::remove_file(&layout);
}

/// An element of an array that is a member of a structure, accessed through a subscript,
/// lies within that array (C11 6.5.6p8, J.2), so GCC keeps the count that follows the array
/// in a register across a store through `items[count]` (#98: OneKey's
/// `check_file_contents`).  That store aliased the count at the index one past the end, and
/// the difference the source then showed was put down to the order of the arguments of the
/// `strncpy` before it.  Wrong binaries are still differences: the count read once before a
/// call that may change it, a wrong value for the last element, a trailing array (the
/// struct hack) taken for one that ends where it is declared to.
#[test]
fn subscript_of_an_inner_array() {
    let src = corpus("subscript.c");
    for cc in ALL {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert_eq!(r.funcs.len(), 4, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            // (2: the call first, then the count, which the C standard allows as well.  clang
            // then keeps the count it loaded across `strncpy` into an element of the array
            // before it: see `world_outside`.)
            for (m, victim, wrong) in [
                ("1", "add_item", true),
                ("2", "add_item", false),
                ("3", "put", true),
                ("4", "poke", true),
            ] {
                let r = check(&build(cc, &src, &[opt, &format!("-DMUTANT={m}")]), &src);
                let st = &func(&r, victim).status;
                assert!(
                    if wrong {
                        matches!(st, Status::Mismatch(_))
                    } else {
                        *st == Status::Proved
                    },
                    "{what} mutant {m}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// `check` of `src` read with `N` defined as `n`.
fn check_n(image: &Image, src: &Path, n: u32) -> Report {
    let srcs = [src.to_path_buf()];
    let mut copts = cverif::c::Options::for_image(image);
    copts.defines.push(("N".into(), n.to_string()));
    let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    let mut r = verify(&prog, image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

/// Issue #97: a local GCC clears in part with a call of `memset` for its initialiser
/// (`{ .total = x }`: the members it does not name), next to a `memset` of a global of more
/// than 64 KiB, was UNSUPPORTED ("the address of a local object escapes"): the source makes
/// so long a call a call, and the clear was taken for it.  With 64 KiB it was proved in
/// seconds, the cost growing with the square of the length.  Every length is now proved, in
/// milliseconds; a long `memmove` GCC makes a `memcpy` of two distinct objects is that call;
/// and what a long fill leaves is known after it (GCC folds the reads back to constants).
/// A fill one byte short, of another byte, over the local or short of it, a clear that misses
/// a member or runs past the local, a folded value that is not the fill's, and a `memcpy` for
/// a `memmove` of overlapping blocks (of any length: one the source expands was proved,
/// modelled as `memmove`) are not proved.
#[test]
fn local_cleared_next_to_a_long_fill() {
    let src = corpus("big_fill.c");
    let cc = &GCC_M4;
    if !have(cc) {
        eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
        return;
    }
    for n in [1u32, 4096, 65536, 65537, 1 << 20] {
        let def = format!("-DN={n}");
        let t = std::time::Instant::now();
        let r = check_n(&build(cc, &src, &["-Os", &def]), &src, n);
        let what = format!("N={n}");
        assert_eq!(r.funcs.len(), if n > 65536 { 6 } else { 5 }, "{what}\n{}", describe(&r));
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
        }
        // (Milliseconds each, where 64 KiB took seconds: a generous bound for a loaded machine.)
        assert!(t.elapsed().as_secs() < 30, "{what}: {:?}", t.elapsed());
    }
    let mutants: [(u32, &str, &str, Edit); 11] = [
        (
            65537,
            "run",
            "the fill is a byte short",
            Box::new(|f| replace_nth(f, "mov\tr2, #65537", "mov\tr2, #65536", 0)),
        ),
        (
            65537,
            "run",
            "the fill is of another byte",
            Box::new(|f| replace_nth(f, "movs\tr1, #255", "movs\tr1, #254", 0)),
        ),
        (
            65537,
            "run",
            "the fill is made over the local",
            Box::new(|f| replace_nth(f, "ldr\tr0, .L", "add\tr0, sp, #4 @", 0)),
        ),
        (
            4096,
            "run",
            "the fill is made over the local",
            Box::new(|f| replace_nth(f, "ldr\tr0, .L", "add\tr0, sp, #4 @", 0)),
        ),
        (
            65537,
            "run",
            "the clear misses the last member",
            Box::new(|f| replace_nth(f, "movs\tr2, #72", "movs\tr2, #68", 0)),
        ),
        (
            65537,
            "run",
            "the clear runs past the local",
            Box::new(|f| replace_nth(f, "add\tr0, sp, #8", "add\tr0, sp, #12", 0)),
        ),
        (
            65537,
            "fill_read",
            "the folded value is not the fill's",
            Box::new(|f| replace_nth(f, "mov\tr0, #510", "mov\tr0, #508", 0)),
        ),
        (
            65537,
            "fill_read",
            "the fill is of another byte than the folded value says",
            Box::new(|f| replace_nth(f, "movs\tr1, #255", "movs\tr1, #254", 0)),
        ),
        (
            1 << 20,
            "fill_var",
            "the folded value is not the fill's",
            Box::new(|f| replace_nth(f, "movcc\tr0, #171", "movcc\tr0, #170", 0)),
        ),
        (
            65537,
            "shift",
            "a memcpy of overlapping blocks",
            Box::new(|f| replace_nth(f, "memmove", "memcpy", 0)),
        ),
        (
            64,
            "shift",
            "a memcpy of overlapping blocks",
            Box::new(|f| replace_nth(f, "memmove", "memcpy", 0)),
        ),
    ];
    for (n, victim, what, edit) in &mutants {
        let def = format!("-DN={n}");
        let image = build_edited(cc, &src, &["-Os", &def], |t| in_function(t, victim, edit));
        let r = check_n(&image, &src, *n);
        let f = func(&r, victim);
        // (A fill over the local hands its address to the library where the source does
        // not: refused as such, not proved.)
        let over = what.contains("over the local");
        assert!(
            matches!(f.status, Status::Mismatch(_)) || (over && matches!(f.status, Status::Unsupported(_))),
            "N={n} {victim}: {what}\n{}",
            describe(&r)
        );
    }
}

/// A UTF-8 byte-order mark at the start of a source file and of a header it includes is
/// skipped, as GCC and clang skip it (issue #103); one anywhere else is still a stray
/// character.  A wrong binary is still a difference.
#[test]
fn byte_order_mark() {
    let dir = unique("d");
    std::fs::create_dir_all(&dir).unwrap();
    let bom = "\u{feff}";
    std::fs::write(
        dir.join("bom.h"),
        format!("{bom}static inline int g(int x) {{ return x * 3; }}\n"),
    )
    .unwrap();
    let src = dir.join("bom.c");
    std::fs::write(
        &src,
        format!("{bom}#include \"bom.h\"\n#ifndef MUTANT\n#define MUTANT 0\n#endif\nint f(int x) {{ return g(x) + 1 + MUTANT; }}\n"),
    )
    .unwrap();
    for cc in [&GCC_M3, &CLANG_M0] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        let what = format!("{} {:?}", cc.name, cc.flags);
        let r = check(&build(cc, &src, &["-Os"]), &src);
        assert_eq!(r.funcs.len(), 1, "{what}\n{}", describe(&r));
        assert_eq!(func(&r, "f").status, Status::Proved, "{what}\n{}", describe(&r));
        let r = check(&build(cc, &src, &["-Os", "-DMUTANT=1"]), &src);
        assert!(
            matches!(func(&r, "f").status, Status::Mismatch(_)),
            "{what}\n{}",
            describe(&r)
        );
    }
    let inside = dir.join("inside.c");
    std::fs::write(
        &inside,
        format!("int f(int x) {{ return x; }}\n{bom}int g(int x) {{ return x; }}\n"),
    )
    .unwrap();
    let Err(e) = cverif::c::parse_files(std::slice::from_ref(&inside), &Default::default()) else {
        panic!("a byte-order mark after the start of the file was skipped");
    };
    assert!(e.contains("stray"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Parenthesised string literals initialising character arrays (issue #102), as KeepKey's
/// X-macros write them: `= ("abc")`, `= ((("xy")))`, `{ ("abc") }`, `{"abc",}`, a wide one,
/// a member of a structure in braces or by brace elision, and a positional initializer
/// ending in a comma after such members.  They are the arrays' initializers (size and zero
/// padding included), as with GCC and clang, and `("ab")[1]`, only the start of an
/// expression, is not.  Binary data differing by one byte, or an array one byte longer, is
/// a difference.
#[test]
fn parenthesised_string_initializers() {
    let src = corpus("paren_string.c");
    for cc in [&GCC_M3, &GCC_M0, &CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-O0", "-Os"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert_eq!(r.funcs.len(), 12, "{what}\n{}", describe(&r));
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}\n{}", describe(&r));
            }
            assert!(r.data_issues.is_empty(), "{what} {:?}", r.data_issues);
            for m in 1..=3 {
                let r = check(&build(cc, &src, &[opt, &format!("-DMUTANT={m}")]), &src);
                // One byte of a literal (1, 2) is a data difference; a longer array (3) is
                // that too, and a different `sizeof`.
                assert!(!r.data_issues.is_empty(), "{what} mutant {m}\n{}", describe(&r));
                if m == 3 {
                    let f = func(&r, "size_longer");
                    assert!(matches!(f.status, Status::Mismatch(_)), "{what}\n{}", describe(&r));
                }
            }
        }
    }
}

/// Link the three units of `iss108/` (two named `usb.c`, in two directories, and
/// `usb_f107.c`) with `defs`, without the ELF `FILE` symbols if `strip_files`.
fn link_usb(cc: &Cc, defs: &[&str], strip_files: bool) -> Image {
    let mut objs = Vec::new();
    for file in ["iss108/board/usb.c", "iss108/lib/usb.c", "iss108/usb_f107.c"] {
        let obj = unique("o");
        let out = cc_cache::output(
            Command::new(cc.name)
                .args(cc.flags)
                .args(["-w", "-c"])
                .args(defs)
                .arg(corpus(file))
                .arg("-o")
                .arg(&obj),
        )
        .unwrap();
        assert!(out.status.success(), "{file}: {}", String::from_utf8_lossy(&out.stderr));
        objs.push(obj);
    }
    let elf = unique("elf");
    let cpu = cc.flags.iter().find(|f| f.starts_with("-mcpu=")).unwrap();
    let out = Command::new("arm-none-eabi-gcc")
        .args([cpu, "-mthumb", "-nostdlib", "-Wl,-Ttext=0x8000", "-Wl,-e,_start"])
        .args(&objs)
        .arg("-o")
        .arg(&elf)
        .output()
        .unwrap();
    assert!(out.status.success(), "link: {}", String::from_utf8_lossy(&out.stderr));
    if strip_files {
        let out = Command::new("arm-none-eabi-objcopy")
            .args(["-N", "usb.c", "-N", "usb_f107.c"])
            .arg(&elf)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "objcopy: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let image = Image::from_elf(&std::fs::read(&elf).unwrap()).expect("load ELF");
    for o in objs.iter().chain([&elf]) {
        let _ = std::fs::remove_file(o);
    }
    image
}

/// Issue #108: two units named `usb.c` (in two directories) and a third with a static of
/// the same name as the first's.  The `FILE` symbols are base names and cannot tell the two
/// `usb.c` apart; the size, the other file, and what each unit's code accesses decide which
/// static is which, with or without `FILE` symbols.  A binary whose `usbPoll` uses the other
/// unit's object is a difference when the evidence places the source's (or unsupported when
/// the code itself is all there is and contradicts itself), never proved.
#[test]
fn statics_of_units_with_one_base_name() {
    let srcs = [
        corpus("iss108/board/usb.c"),
        corpus("iss108/lib/usb.c"),
        corpus("iss108/usb_f107.c"),
    ];
    let objcopy = Command::new("arm-none-eabi-objcopy").arg("--version").output().is_ok();
    for cc in [&GCC_M3, &CLANG_M0] {
        if !have(cc) || !have(&GCC_M3) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            // (defines, functions of the units whose statics share the name)
            for (defs, names) in [
                (&[][..], &["usbInit", "usbPoll", "usbReady"][..]),
                (&["SAME_SIZE"][..], &["usbInit", "usbPoll", "usbReady"][..]),
                (
                    &["LIB_DEV"][..],
                    &["usbInit", "usbPoll", "usbReady", "usbd_remember", "usbd_last"][..],
                ),
            ] {
                for strip in [false, true] {
                    if strip && !objcopy {
                        continue;
                    }
                    for mutant in [false, true] {
                        let mut flags: Vec<String> = defs.iter().map(|d| format!("-D{d}")).collect();
                        flags.push(opt.into());
                        if mutant {
                            flags.push("-DMUTANT".into());
                        }
                        let flags: Vec<&str> = flags.iter().map(|s| s.as_str()).collect();
                        let image = link_usb(cc, &flags, strip);
                        let mut copts = cverif::c::Options::for_image(&image);
                        copts
                            .defines
                            .extend(defs.iter().map(|d| (d.to_string(), "1".to_string())));
                        let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
                        let mut opts = Options::default();
                        opts.work_limit = 30_000;
                        opts.jobs = 2;
                        let r = verify(&prog, &image, &opts);
                        let what = format!("{} {opt} {defs:?} strip={strip} mutant={mutant}", cc.name);
                        if !mutant {
                            for name in names {
                                assert_eq!(func(&r, name).status, Status::Proved, "{name} {what}\n{}", describe(&r));
                            }
                            continue;
                        }
                        let poll = &func(&r, "usbPoll").status;
                        assert!(*poll != Status::Proved, "{what}\n{}", describe(&r));
                        // The other object is the third unit's, of another size or another
                        // file: the source's is placed, and the wrong one is a difference.
                        if defs.is_empty() || (defs == ["SAME_SIZE"] && !strip) {
                            assert!(matches!(poll, Status::Mismatch(_)), "{what}\n{}", describe(&r));
                        }
                    }
                }
            }
        }
    }
}

/// A structure LLVM broke up into parts alike (same size, both zero at first) that every
/// function uses together: nothing in the image tells which part is which member, so the
/// numbers in the parts' names only suggest a placement.  Functions are proved under it (any
/// placement that keeps the parts distinct is sound for a proof), and a binary that uses the
/// members the other way round is not reported as a difference (under the other placement
/// it is none): it is unsupported, never proved.
#[test]
fn structure_broken_up_into_alike_parts() {
    let src = corpus("sra_alike.c");
    for cc in [&CLANG_M0, &CLANG_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            for name in ["swap", "diff"] {
                assert_eq!(func(&r, name).status, Status::Proved, "{name} {what}\n{}", describe(&r));
            }
            let r = check(&build(cc, &src, &[opt, "-DMUTANT"]), &src);
            assert!(
                matches!(func(&r, "diff").status, Status::Unsupported(_)),
                "{what} mutant\n{}",
                describe(&r)
            );
        }
    }
}

/// The options that record a unit's command line in its debug information: what the build
/// meant (`-fstack-protector-all`, ...) is then known.
fn recorded(cc: &Cc) -> &'static [&'static str] {
    if cc.name == "clang" {
        &["-g", "-grecord-command-line"]
    } else {
        &["-g"]
    }
}

/// The line before the first `bl __stack_chk_fail` of `f` (the branch of the canary check)
/// replaced by `to` (None: removed).
fn check_branch(f: &str, to: Option<&dyn Fn(&str) -> String>) -> String {
    let lines: Vec<&str> = f.lines().collect();
    let at = (lines.iter())
        .position(|l| *l == "\tbl\t__stack_chk_fail")
        .unwrap_or_else(|| panic!("no call of __stack_chk_fail in\n{f}"));
    let b = (0..at)
        .rev()
        .find(|&i| lines[i].starts_with("\tb"))
        .unwrap_or_else(|| panic!("no branch before the call in\n{f}"));
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    match to {
        Some(to) => out[b] = to(lines[b]),
        None => out[b] = "\tnop".to_string(),
    }
    out.join("\n") + "\n"
}

/// `protector_piece.c` compiled by `cc` with `flags` to assembly, changed by `edit`, and
/// linked with `--gc-sections` with what it calls (the whole `ctx_init` is then not linked
/// in, only the piece of it GCC splits off, `ctx_init.part.0`).
fn protector_piece(cc: &Cc, flags: &[&str], edit: &dyn Fn(&str) -> String) -> Image {
    protector_linked(cc, "protector_piece", flags, edit)
}

/// `<name>.c` compiled by `cc` with `flags` to assembly, changed by `edit`, and linked with
/// `--gc-sections` with `<name>_rt.c`.
fn protector_linked(cc: &Cc, name: &str, flags: &[&str], edit: &dyn Fn(&str) -> String) -> Image {
    let text = assembly(cc, &corpus(&format!("{name}.c")), flags);
    let asm = unique("s");
    std::fs::write(&asm, edit(&text)).unwrap();
    let obj = unique("o");
    let rt = unique("o");
    let elf = unique("elf");
    for (from, to) in [(&asm, &obj), (&corpus(&format!("{name}_rt.c")), &rt)] {
        let out = Command::new(cc.name)
            .args(cc.flags)
            .args(["-Os", "-w", "-c"])
            .arg(from)
            .arg("-o")
            .arg(to)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let cpu = cc.flags.iter().find(|f| f.starts_with("-mcpu=")).unwrap();
    let out = Command::new("arm-none-eabi-gcc")
        .args([
            cpu,
            "-mthumb",
            "-nostdlib",
            "-Wl,-Ttext=0x8000",
            "-Wl,-e,_start",
            "-Wl,--gc-sections",
        ])
        .arg(&obj)
        .arg(&rt)
        .arg("-o")
        .arg(&elf)
        .output()
        .unwrap();
    assert!(out.status.success(), "link: {}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&std::fs::read(&elf).unwrap()).expect("load ELF");
    for f in [&asm, &obj, &rt, &elf] {
        let _ = std::fs::remove_file(f);
    }
    image
}

/// cverif issue #120: the canary check that ends a function the source follows, which the
/// binary has as a function of its own (GCC's `ctx_init.part.0`; KeepKey's `sha256_Init`
/// called by `sha256_Raw`).  A callee whose code is not under proof (`wipe`) may change the
/// guard while that function runs, and its check then calls `__stack_chk_fail` before the
/// caller makes its next calls: what the build means, as for the function verified, where the
/// options are recorded, also where the piece is the caller's last call, followed only by a
/// store (issue #138: every call of the source is then made where the check fails), and where
/// the source's path goes on into a call that does not return after the piece returns
/// (issue #140: Trezor's `storage_wipe`, whose `ensure` of `set_wipe_code`'s result calls
/// `__fatal_error`).  The caller checking its own canary right after the piece returns is the
/// same run.  Not proved: the options not recorded; the piece's canary overwritten by its
/// own code; the piece calling the handler whatever the guard; the caller calling the handler
/// where the source calls the function that does not return; the caller checking its canary
/// between the piece and its next call where the guard changed before the piece ran (the
/// piece's check would not fail, the caller's comes after its calls).
#[test]
fn stack_protector_in_a_piece() {
    let same = |t: &str| t.to_string();
    for cc in [&GCC_M0, &GCC_M3] {
        if !have(cc) {
            continue;
        }
        let what = format!("{} {:?}", cc.name, cc.flags);
        let src = corpus("protector_piece.c");
        let flags = ["-Os", "-fstack-protector-all", "-ffunction-sections", "-fdata-sections"];
        let recorded = [&flags[..], &["-g"]].concat();
        let image = protector_piece(cc, &recorded, &same);
        if image.func("ctx_init.part.0").is_none() || image.func("ctx_init").is_some() {
            eprintln!("skipping {what}: no piece of ctx_init alone");
            continue;
        }
        let r = check(&image, &src);
        for f in &r.funcs {
            assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(&r));
            assert!(f.assumes.is_empty(), "{what}\n{}", describe(&r));
        }
        // Without the options, whether the check is part of the build is not known.
        let r = check(&protector_piece(cc, &flags, &same), &src);
        for name in ["ctx_raw", "ctx_raw_wiped", "ctx_raw_last", "ctx_raw_fatal"] {
            assert!(
                matches!(func(&r, name).status, Status::Inconclusive(_)),
                "{what}: {name} without options\n{}",
                describe(&r)
            );
        }
        // The caller's own check right after the piece: the same run as the piece's check.
        let caller_check = |victim: &'static str| -> Edit {
            Box::new(move |t: &str| {
                in_function(t, victim, |f| {
                    let lit = (f.lines())
                        .find_map(|l| l.strip_prefix("\tldr\tr3, .L"))
                        .unwrap_or_else(|| panic!("no load of the guard's address in\n{f}"));
                    let slot = (f.lines())
                        .find_map(|l| l.strip_prefix("\tstr\tr3, [sp, #"))
                        .unwrap_or_else(|| panic!("no store of the canary in\n{f}"));
                    let check = format!(
                        "\tbl\tctx_init.part.0\n\tldr\tr3, .L{lit}\n\tldr\tr2, [r3]\n\tldr\tr3, [sp, #{slot}\n\
                         \tcmp\tr2, r3\n\tbeq\t.Lmutant\n\tbl\t__stack_chk_fail\n.Lmutant:\n"
                    );
                    replace_nth(f, "\tbl\tctx_init.part.0\n", &check, 0)
                })
            })
        };
        let r = check(&protector_piece(cc, &recorded, &*caller_check("ctx_raw")), &src);
        for f in &r.funcs {
            assert_eq!(
                f.status,
                Status::Proved,
                "{what}: caller's check: {}\n{}",
                f.name,
                describe(&r)
            );
        }
        let mutants: [(&str, &[&str], Edit); 4] = [
            (
                "the piece overwrites its canary after the call",
                &["ctx_raw", "ctx_raw_fatal"],
                Box::new(|t: &str| {
                    in_function(t, "ctx_init.part.0", |f| {
                        let slot = (f.lines())
                            .find_map(|l| l.strip_prefix("\tstr\tr3, [sp, #"))
                            .unwrap_or_else(|| panic!("no store of the canary in\n{f}"));
                        replace_nth(f, "\tbl\twipe\n", &format!("\tbl\twipe\n\tstr\tr0, [sp, #{slot}\n"), 0)
                    })
                }),
            ),
            (
                "the piece calls the handler whatever the guard",
                &["ctx_raw", "ctx_raw_fatal"],
                Box::new(|t: &str| in_function(t, "ctx_init.part.0", |f| check_branch(f, None))),
            ),
            (
                "the caller checks between the piece and its next call",
                &["ctx_raw_wiped"],
                caller_check("ctx_raw_wiped"),
            ),
            (
                "the caller calls the handler instead of the function that does not return",
                &["ctx_raw_fatal"],
                Box::new(|t: &str| {
                    in_function(t, "ctx_raw_fatal", |f| {
                        replace_nth(f, "\tbl\tfatal\n", "\tbl\t__stack_chk_fail\n", 0)
                    })
                }),
            ),
        ];
        for (name, victims, edit) in &mutants {
            let r = check(&protector_piece(cc, &recorded, &**edit), &src);
            for victim in *victims {
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{what}: {name}: {victim}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// Issue #153: an asm memory clobber may change the guard. The handler in the
/// nested callee sees memory before the inlined wrapper stores the result.
#[test]
fn stack_protector_at_nested_returns() {
    for cc in [&GCC_M4, &GCC_M3] {
        if !have(cc) {
            continue;
        }
        let src = corpus("protector_nested.c");
        let flags = ["-Os", "-fstack-protector-all", "-g"];
        let r = check(&build(cc, &src, &flags), &src);
        assert_eq!(func(&r, "outer").status, Status::Proved, "{}", describe(&r));

        // Neither return permits an unrelated store just before the handler.
        let bad = build_edited(cc, &src, &flags, |text| {
            in_function(text, "invoke", |f| {
                replace_nth(
                    f,
                    "\tbl\t__stack_chk_fail\n",
                    "\tmovs\tr1, #7\n\tldr\tr2, =count\n\tstr\tr1, [r2]\n\tbl\t__stack_chk_fail\n",
                    0,
                )
            })
        });
        let r = check(&bad, &src);
        assert!(
            matches!(func(&r, "outer").status, Status::Mismatch(_)),
            "{}",
            describe(&r)
        );
    }
}

/// The lines of the canary check of `f` (split in lines): from the load of the guard's
/// address (`ldr r3, .L..`) to the label the check's branch over `bl __stack_chk_fail`
/// goes to, both included.
fn check_span(lines: &[&str]) -> (usize, usize) {
    let at = (lines.iter())
        .position(|l| *l == "\tbl\t__stack_chk_fail")
        .unwrap_or_else(|| panic!("no call of __stack_chk_fail in\n{}", lines.join("\n")));
    let start = (0..at)
        .rev()
        .find(|&i| lines[i].starts_with("\tldr\tr3, .L"))
        .unwrap_or_else(|| panic!("no load of the guard's address in\n{}", lines.join("\n")));
    let label = (start..at)
        .find_map(|i| lines[i].strip_prefix("\tbeq\t"))
        .unwrap_or_else(|| panic!("no branch over the call in\n{}", lines.join("\n")));
    let end = (at + 1..lines.len())
        .find(|&i| lines[i] == format!("{label}:"))
        .unwrap_or_else(|| panic!("no label {label} after the call in\n{}", lines.join("\n")));
    (start, end)
}

/// The index of the first line of `lines` from `from` on that starts with `prefix`.
fn line_at(lines: &[&str], from: usize, prefix: &str) -> usize {
    (from..lines.len())
        .find(|&i| lines[i].starts_with(prefix))
        .unwrap_or_else(|| panic!("no {prefix:?} in\n{}", lines.join("\n")))
}

/// `f`, whose canary check comes before the sibling call `branch` (after the frame is
/// released by `add sp` and `pop {.., lr}`), with the call made first (`call`) and the check
/// after it, before the frame is released (`pop {.., pc}`).  `rename`: registers the check
/// uses instead of those GCC gave it.
fn check_after_sibling(f: &str, branch: &str, call: &str, rename: &[(&str, &str)]) -> String {
    let lines: Vec<&str> = f.lines().collect();
    let (start, end) = check_span(&lines);
    let b = line_at(&lines, end, branch);
    let add = line_at(&lines, end, "\tadd\tsp, sp, #");
    let pop = line_at(&lines, end, "\tpop\t{");
    let mut out: Vec<String> = lines[..start].iter().map(|l| l.to_string()).collect();
    out.extend(
        (end + 1..b)
            .filter(|&i| i != add && i != pop)
            .map(|i| lines[i].to_string()),
    );
    out.push(call.to_string());
    out.extend(lines[start..=end].iter().map(|l| renamed(l, rename)));
    out.push(lines[add].to_string());
    out.push(lines[pop].replace("lr}", "pc}"));
    out.extend(lines[b + 1..].iter().map(|l| l.to_string()));
    out.join("\n") + "\n"
}

/// `f`, whose canary check comes after its last call `call` (and before the frame is
/// released by `add sp` and `pop {.., pc}`), with the check first and the call made as a
/// sibling call `branch` after the frame is released.  `rename`: registers the check uses
/// instead of those GCC gave it (the call's target is in one of them).
fn check_before_sibling(f: &str, call: &str, branch: &str, rename: &[(&str, &str)]) -> String {
    let lines: Vec<&str> = f.lines().collect();
    let c = (lines.iter())
        .position(|l| *l == call)
        .unwrap_or_else(|| panic!("no {call:?} in\n{f}"));
    let (start, end) = check_span(&lines);
    assert!(c < start, "the check comes before {call:?} in\n{f}");
    let add = line_at(&lines, end, "\tadd\tsp, sp, #");
    let pop = line_at(&lines, end, "\tpop\t{");
    let mut out: Vec<String> = lines[..c].iter().map(|l| l.to_string()).collect();
    out.extend(lines[c + 1..start].iter().map(|l| l.to_string()));
    out.extend(lines[start..=end].iter().map(|l| renamed(l, rename)));
    out.extend((end + 1..add).map(|i| lines[i].to_string()));
    out.push(lines[add].to_string());
    out.push(lines[pop].replace("pc}", "lr}"));
    out.push(branch.to_string());
    out.extend(lines[pop + 1..].iter().map(|l| l.to_string()));
    out.join("\n") + "\n"
}

/// The instruction `l` with the registers `rename` gives replaced (a directive as it is).
fn renamed(l: &str, rename: &[(&str, &str)]) -> String {
    let mut l = l.to_string();
    if l.starts_with('\t') && !l.starts_with("\t.") {
        for (from, to) in rename {
            l = l.replace(from, to);
        }
    }
    l
}

/// `f` with its canary check moved to just after the line `line` (`before`: just before it).
fn check_moved(f: &str, line: &str, before: bool) -> String {
    let lines: Vec<&str> = f.lines().collect();
    let (start, end) = check_span(&lines);
    let a = (lines.iter())
        .position(|l| *l == line)
        .unwrap_or_else(|| panic!("no {line:?} in\n{f}"));
    assert!(a < start, "the check comes before {line:?} in\n{f}");
    let a = if before { a } else { a + 1 };
    let mut out: Vec<String> = lines[..a].iter().map(|l| l.to_string()).collect();
    out.extend(lines[start..=end].iter().map(|l| l.to_string()));
    out.extend(lines[a..start].iter().map(|l| l.to_string()));
    out.extend(lines[end + 1..].iter().map(|l| l.to_string()));
    out.join("\n") + "\n"
}

/// `f` with `text` inserted before its canary check.
fn before_check(f: &str, text: &str) -> String {
    let lines: Vec<&str> = f.lines().collect();
    let (start, _) = check_span(&lines);
    let mut out: Vec<String> = lines[..start].iter().map(|l| l.to_string()).collect();
    out.push(text.to_string());
    out.extend(lines[start..].iter().map(|l| l.to_string()));
    out.join("\n") + "\n"
}

/// The source splits on the sign. The binary masks off negative values
/// and divides by an unsigned constant before its sibling call (#138).
#[test]
fn rounded_argument_of_a_sibling_call() {
    let cc = &GCC_M4;
    if !have(cc) {
        return;
    }
    let src = corpus("callback_round.c");
    for k in 0..=1 {
        let flags = [
            "-Os",
            "-fstack-protector-all",
            "-g",
            "-DLOWERED",
            &format!("-DMUTANT={k}"),
        ];
        let r = check(&build(cc, &src, &flags), &src);
        let status = &func(&r, "relay").status;
        if k == 0 {
            assert_eq!(*status, Status::Proved, "{}", describe(&r));
        } else {
            assert!(matches!(status, Status::Mismatch(_)), "{}", describe(&r));
        }
    }
}

/// A final modular attempt keeps unknown function pointers as calls. The
/// protection options are unknown without -g, but a wrong argument to the
/// callback still differs on a path where the guard is unchanged (#138).
#[test]
fn final_attempt_preserves_an_indirect_sibling_call() {
    let cc = &GCC_M4;
    if !have(cc) {
        return;
    }
    let src = corpus("callback_retry.c");
    for (debug, changed) in [("-g0", false), ("-g", false), ("-g0", true)] {
        let flags = [
            "-Os",
            "-fstack-protector-all",
            debug,
            if changed { "-DMUTANT=1" } else { "-DMUTANT=0" },
        ];
        let r = check(&build_as(cc, &src, &flags, false), &src);
        let status = &func(&r, "relay").status;
        if changed {
            assert!(
                matches!(status, Status::Mismatch(m) if m.contains("argument 1")),
                "{}",
                describe(&r)
            );
        } else if debug == "-g0" {
            assert!(
                matches!(status, Status::Inconclusive(m) if m.contains("stack protector")),
                "{}",
                describe(&r)
            );
        } else {
            assert_eq!(*status, Status::Proved, "{}", describe(&r));
        }
    }
}

/// cverif issue #138: GCC makes the stack protector's check before a sibling call that ends
/// the function (`b memset` in Trezor's touch_deinit, `bx r3` in ui_progress): the function's
/// frame is released there, and the callee runs after the function's exit point.  Where a
/// callee whose code is not under proof changed the guard before that call, the binary calls
/// `__stack_chk_fail` without making the call, which is what the build means with the
/// options recorded (a change the last callee makes is seen only by a check after it).  Also
/// proved: the check after the last call (C's own order), and no check at all (the build's
/// meaning where the guard does not change, see `verify::Protector`).  Not proved: the
/// handler called whatever the guard, the check reading the canary from a slot a callee
/// wrote, the check before a call that is not the last thing the function does, the check
/// before a last call that may reach a local (given to an earlier callee), with the frame
/// kept or released, and part of the last callee's work done before the check.  Without the options recorded, a function
/// whose check is before its sibling call is not proved.
#[test]
fn stack_protector_before_a_sibling_call() {
    let same = |t: &str| t.to_string();
    for cc in [&GCC_M4, &GCC_M3] {
        if !have(cc) {
            continue;
        }
        let what = format!("{} {:?}", cc.name, cc.flags);
        let src = corpus("protector_tail.c");
        let flags = [
            "-Os",
            "-fstack-protector-strong",
            "-ffunction-sections",
            "-fdata-sections",
        ];
        let recorded = [&flags[..], &["-g"]].concat();
        let build = |edit: &dyn Fn(&str) -> String| protector_linked(cc, "protector_tail", &recorded, edit);
        let text = assembly(cc, &src, &recorded);
        if !function_text(&text, "dev_deinit").contains("\n\tb\tmemset\n") {
            eprintln!("skipping {what}: dev_deinit does not end in a sibling call of memset");
            continue;
        }
        if !function_text(&text, "notify").contains("\n\tbx\tr3") {
            eprintln!("skipping {what}: notify does not end in a sibling call through a pointer");
            continue;
        }
        let proved: [(&str, Edit); 4] = [
            ("as compiled", Box::new(same)),
            (
                "notify's check after its call through a pointer",
                Box::new(|t: &str| {
                    in_function(t, "notify", |f| {
                        check_after_sibling(f, "\tbx\tr3", "\tblx\tr3", &[("r3", "r1"), ("r2", "ip")])
                    })
                }),
            ),
            (
                "dev_deinit's check after memset",
                Box::new(|t: &str| {
                    in_function(t, "dev_deinit", |f| {
                        check_after_sibling(f, "\tb\tmemset", "\tbl\tmemset", &[])
                    })
                }),
            ),
            (
                "dev_deinit without its check",
                Box::new(|t: &str| in_function(t, "dev_deinit", |f| replace_nth(f, "\tbl\t__stack_chk_fail\n", "", 0))),
            ),
        ];
        for (name, edit) in &proved {
            let r = check(&build(&**edit), &src);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}: {name}: {}\n{}", f.name, describe(&r));
                assert!(f.assumes.is_empty(), "{what}: {name}\n{}", describe(&r));
            }
        }
        // Without the options, whether the check is part of the build is not known.
        let r = check(&protector_linked(cc, "protector_tail", &flags, &same), &src);
        assert!(
            matches!(func(&r, "dev_deinit").status, Status::Inconclusive(_)),
            "{what}: dev_deinit without options\n{}",
            describe(&r)
        );
        let mutants: [(&str, &str, Edit); 7] = [
            (
                "the handler called whatever the guard, before the sibling call",
                "dev_deinit",
                Box::new(|t: &str| in_function(t, "dev_deinit", |f| check_branch(f, None))),
            ),
            (
                "the check reads the canary from the slot poll writes",
                "dev_deinit",
                Box::new(|t: &str| {
                    in_function(t, "dev_deinit", |f| {
                        replace_nth(f, "\tldr\tr3, [sp, #4]\n", "\tldr\tr3, [sp]\n", 0)
                    })
                }),
            ),
            (
                "part of memset's work done before the check",
                "dev_deinit",
                Box::new(|t: &str| {
                    in_function(t, "dev_deinit", |f| before_check(f, "\tmovs\tr2, #0\n\tstr\tr2, [r4]"))
                }),
            ),
            (
                "the check before a call followed by a store",
                "dev_reset",
                Box::new(|t: &str| in_function(t, "dev_reset", |f| check_moved(f, "\tbl\tpoll", false))),
            ),
            (
                "the handler called whatever the guard, before a call through a pointer",
                "notify",
                Box::new(|t: &str| in_function(t, "notify", |f| check_branch(f, None))),
            ),
            (
                "the check before a last call that may read a local through a pointer kept",
                "forward",
                Box::new(|t: &str| in_function(t, "forward", |f| check_moved(f, "\tbl\treport", true))),
            ),
            (
                "the frame released before a call that may read a local through a pointer kept",
                "forward",
                Box::new(|t: &str| {
                    in_function(t, "forward", |f| {
                        check_before_sibling(f, "\tbl\treport", "\tb\treport", &[])
                    })
                }),
            ),
        ];
        for (name, victim, edit) in &mutants {
            let r = check(&build(&**edit), &src);
            assert!(
                matches!(func(&r, victim).status, Status::Mismatch(_)),
                "{what}: {name}: {victim}\n{}",
                describe(&r)
            );
            for f in r.funcs.iter().filter(|f| f.name != *victim) {
                assert_eq!(f.status, Status::Proved, "{what}: {name}: {}\n{}", f.name, describe(&r));
            }
        }
    }
}

/// cverif issue #135 (Trezor Safe 3 bootloader 2.1.18): the stack protector's check before
/// a sibling call that ends a function the caller's source follows (`random_delays_init`,
/// whose definition has no prototype, ends in `b.w systimer_set_periodic` after its check;
/// the bootloader's `main` follows it).  Where a callee whose code is not under proof changed
/// the guard while that function ran, before its last call, the binary calls
/// `__stack_chk_fail` without making that call: what the build means with the options
/// recorded, for the function followed as for the one verified (`main` was a false
/// MISMATCH: "binary calls __stack_chk_fail where the source is executing `mrs primask`").
/// Proved, in a caller that returns and in one that does not: the check before the sibling
/// call, and no check.  Not proved: the handler called whatever the guard; the check before
/// a call that is not the last thing the function does (its frame is still needed); a store
/// the source makes before the last call left until after the check (the handler would see
/// memory the source never has).
#[test]
fn stack_protector_before_a_sibling_call_followed() {
    let same = |t: &str| t.to_string();
    for cc in [&GCC_M4, &GCC_M3] {
        if !have(cc) {
            continue;
        }
        let what = format!("{} {:?}", cc.name, cc.flags);
        let src = corpus("protector_followed_tail.c");
        let flags = [
            "-Os",
            "-fstack-protector-strong",
            "-ffunction-sections",
            "-fdata-sections",
            "-g",
        ];
        let build = |edit: &dyn Fn(&str) -> String| protector_linked(cc, "protector_followed_tail", &flags, edit);
        let text = assembly(cc, &src, &flags);
        if !function_text(&text, "delays_init").contains("\tbl\t__stack_chk_fail\n") {
            eprintln!("skipping {what}: delays_init has no canary check");
            continue;
        }
        // The Trezor build's shape (GCC 13; GCC 16 makes it too): the check, then
        // `b start_timer`, whichever order this compiler chose.
        let sibling = |t: &str| -> String {
            in_function(t, "delays_init", |f| {
                if f.contains("\n\tb\tstart_timer\n") {
                    f.to_string()
                } else {
                    check_before_sibling(f, "\tbl\tstart_timer", "\tb\tstart_timer", &[])
                }
            })
        };
        let proved: [(&str, Edit); 3] = [
            ("the check before the sibling call", Box::new(sibling)),
            ("as compiled", Box::new(same)),
            (
                "delays_init without its check",
                Box::new(|t: &str| {
                    in_function(t, "delays_init", |f| replace_nth(f, "\tbl\t__stack_chk_fail\n", "", 0))
                }),
            ),
        ];
        for (name, edit) in &proved {
            let r = check(&build(&**edit), &src);
            for f in &r.funcs {
                assert_eq!(f.status, Status::Proved, "{what}: {name}: {}\n{}", f.name, describe(&r));
                assert!(f.assumes.is_empty(), "{what}: {name}\n{}", describe(&r));
            }
            for c in ["delays_init", "boot", "boot_halt", "boot_loop"] {
                assert!(
                    r.funcs.iter().any(|f| f.name == c),
                    "{what}: {name}: no {c}\n{}",
                    describe(&r)
                );
            }
        }
        let mutants: [(&str, Edit); 3] = [
            (
                "the handler called whatever the guard, before the sibling call",
                Box::new(move |t: &str| in_function(&sibling(t), "delays_init", |f| check_branch(f, None))),
            ),
            (
                "the check before a call that is not the last",
                Box::new(move |t: &str| {
                    in_function(&sibling(t), "delays_init", |f| check_moved(f, "\tbl\tmake_timer", true))
                }),
            ),
            (
                "the store to g_state left until after the check",
                Box::new(move |t: &str| {
                    in_function(&sibling(t), "delays_init", |f| {
                        // (The store of make_timer's result, r0, and the load of g_state's
                        // address before it, made again just before the branch to
                        // start_timer, where r0 still holds that result.)
                        let lines: Vec<&str> = f.lines().collect();
                        let call = (lines.iter())
                            .position(|l| *l == "\tbl\tmake_timer")
                            .unwrap_or_else(|| panic!("no call of make_timer in\n{f}"));
                        let st = (call..lines.len())
                            .find(|&i| lines[i].starts_with("\tstr\tr0, [r"))
                            .unwrap_or_else(|| panic!("no store of g_state in\n{f}"));
                        assert!(
                            lines[st - 1].starts_with("\tldr\t"),
                            "no load of g_state's address in\n{f}"
                        );
                        let reg = &lines[st]["\tstr\tr0, [".len()..lines[st].len() - 1];
                        let rest: Vec<&str> = (lines.iter().enumerate())
                            .filter(|(i, _)| *i != st && *i + 1 != st)
                            .map(|(_, l)| *l)
                            .collect();
                        replace_nth(
                            &(rest.join("\n") + "\n"),
                            "\tb\tstart_timer\n",
                            &format!("\tldr\t{reg}, =g_state\n{}\n\tb\tstart_timer\n", lines[st]),
                            0,
                        )
                    })
                }),
            ),
        ];
        for (name, edit) in &mutants {
            let r = check(&build(&**edit), &src);
            for victim in ["delays_init", "boot", "boot_halt", "boot_loop"] {
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{what}: {name}: {victim}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// cverif issue #110: a `memset` through a pointer argument (and a store through one), in
/// functions built with a stack protector, may reach `__stack_chk_guard`, whether the guard
/// is an object of the program or an address the linker gives (KeepKey).  Nothing is assumed
/// of the guard: the protector the recorded options ask for is part of what the source
/// means, so the binary's call of `__stack_chk_fail` where the fill changed the guard is the
/// source's own.  Proved with the options recorded; without them, whether a protector is
/// part of the build is not known and such a function is not proved (but no difference).  A
/// handler that may return is not taken not to.
#[test]
fn stack_protector_fill_through_argument() {
    let src = corpus("protector_fill.c");
    for (cc, rt_cc) in [(&GCC_M3, &GCC_M3), (&GCC_M0, &GCC_M0), (&CLANG_M3, &GCC_M3)] {
        if !have(cc) || !have(rt_cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            for prot in ["-fstack-protector-all", "-fstack-protector-strong"] {
                for guard in ["c", "linker"] {
                    let run = |rec: bool, rt_def: &str| {
                        let mut flags = vec![opt, prot];
                        if rec {
                            flags.extend(recorded(cc));
                        } else {
                            // (Nothing recorded: see `cc_cache::output`.)
                            flags.push("-g0");
                        }
                        let mut rt = vec!["-Os", "-ffreestanding", "-fno-tree-loop-distribute-patterns"];
                        if guard == "c" {
                            rt.push("-DGUARD_IN_C");
                        }
                        if !rt_def.is_empty() {
                            rt.push(rt_def);
                        }
                        let units: [(&Cc, &str, &[&str]); 2] =
                            [(cc, "protector_fill.c", &flags), (rt_cc, "protector_fill_rt.c", &rt)];
                        let ld: &[&str] = if guard == "c" {
                            &[]
                        } else {
                            &["-Wl,--defsym=__stack_chk_guard=0x2001f7f8"]
                        };
                        let image = link_with(&units, ld);
                        let srcs = [src.clone()];
                        let prog =
                            cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(&image)).expect("parse C");
                        let mut opts = Options::default();
                        opts.work_limit = 30_000;
                        opts.jobs = 2;
                        verify(&prog, &image, &opts)
                    };
                    let what = format!("{} {:?} {opt} {prot} guard {guard}", cc.name, cc.flags);
                    let r = run(true, "");
                    for name in ["clear", "inspect", "put", "twice"] {
                        let f = func(&r, name);
                        assert_eq!(f.status, Status::Proved, "{what}: {name}\n{}", describe(&r));
                        assert!(
                            f.assumes.iter().all(|a| !a.contains("stack")),
                            "{what}: {name}\n{}",
                            describe(&r)
                        );
                    }
                    // Not recorded: no proof where the binary's check may fire (every function
                    // has one under -all), and no difference.
                    let r = run(false, "");
                    for name in ["clear", "inspect", "put"] {
                        let f = func(&r, name);
                        let all = prot == "-fstack-protector-all";
                        assert!(
                            matches!(f.status, Status::Inconclusive(_))
                                || (!all && !matches!(f.status, Status::Mismatch(_))),
                            "{what} (options not recorded): {name}\n{}",
                            describe(&r)
                        );
                    }
                    assert_eq!(func(&r, "twice").status, Status::Proved, "{what}\n{}", describe(&r));
                    if prot == "-fstack-protector-all" {
                        // A handler whose code returns: the call is not the end of the run.
                        let r = run(true, "-DHANDLER_RETURNS");
                        let f = func(&r, "clear");
                        assert!(
                            matches!(&f.status, Status::Inconclusive(why) if why.contains("may return")),
                            "{what} (handler returns)\n{}",
                            describe(&r)
                        );
                    }
                }
            }
        }
    }
}

/// A vendor's clang names itself before "clang version" in its producer ("Ubuntu clang
/// version 21.1.6 ..."): the unit's recorded options count all the same.  Its unit, built
/// hosted, linked with one built `-ffreestanding`: the build is read as hosted, and clang's
/// use of what `memset` writes is proved (it was read as freestanding, and INCONCLUSIVE).
#[test]
fn vendor_clang_producer_is_read() {
    if !have(&CLANG_M3) || !have(&GCC_M3) {
        return;
    }
    let src = corpus("protector_fill.c");
    // Each producer clang wrote, "Vclang version ...": its last byte (of the command line
    // it records, the output file's name) dropped, so that nothing else moves.  (A vendor's
    // clang, "Ubuntu clang version ...", already names itself first: its producer is kept.)
    let vendor = |b: Vec<u8>| {
        let pat = b"clang version ";
        let mut b = b;
        let mut at = 0;
        while let Some(p) = b[at..].windows(pat.len()).position(|w| w == pat) {
            let st = at + p;
            if st > 0 && b[st - 1] == 0 {
                let end = st + b[st..].iter().position(|&c| c == 0).unwrap();
                b.copy_within(st..end - 1, st + 1);
                b[st] = b'V';
            }
            at = st + pat.len();
        }
        b
    };
    let flags: Vec<&str> = ["-Os", "-fstack-protector-all"]
        .into_iter()
        .chain(recorded(&CLANG_M3).iter().copied())
        .collect();
    let rt: &[&str] = &[
        "-Os",
        "-ffreestanding",
        "-fno-tree-loop-distribute-patterns",
        "-DGUARD_IN_C",
    ];
    let units: [(&Cc, &str, &[&str]); 2] = [
        (&CLANG_M3, "protector_fill.c", &flags),
        (&GCC_M3, "protector_fill_rt.c", rt),
    ];
    let image = link_patched(&units, &[], &vendor);
    // (A vendor's name before "clang version", and the options it records after it.)
    let vendor_producer = |p: &str| {
        p.find("clang version ")
            .is_some_and(|at| at > 0 && p[at..].contains(" -"))
    };
    assert!(
        image.units.iter().any(|u| vendor_producer(&u.producer)),
        "no vendor's producer: {:?}",
        image.units.iter().map(|u| &u.producer).collect::<Vec<_>>()
    );
    let prog = cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    let r = verify(&prog, &image, &opts);
    for name in ["clear", "inspect", "put", "twice"] {
        assert_eq!(func(&r, name).status, Status::Proved, "{name}\n{}", describe(&r));
    }
}

/// Wrong protector code around a fill through an argument is a difference (cverif issue
/// #110): the check's condition inverted, the handler called whatever the guard holds (in a
/// function that cannot change it, too), and a store of the binary to the guard.  (A check
/// left out is the build's meaning too: the function then returns as its C text does.)
#[test]
fn stack_protector_fill_mutants() {
    if !have(&GCC_M3) {
        return;
    }
    let src = corpus("protector_fill.c");
    let flags = ["-Os", "-fstack-protector-all", "-g"];
    let mutants: [(&str, &str, Edit); 4] = [
        (
            "the check's condition is inverted",
            "clear",
            Box::new(|f| {
                check_branch(
                    f,
                    Some(&|l: &str| {
                        if l.starts_with("\tbeq") {
                            l.replacen("beq", "bne", 1)
                        } else {
                            l.replacen("bne", "beq", 1)
                        }
                    }),
                )
            }),
        ),
        (
            "the handler is called whatever the guard holds",
            "clear",
            Box::new(|f| check_branch(f, None)),
        ),
        (
            "the handler is called where nothing can change the guard",
            "twice",
            Box::new(|f| check_branch(f, None)),
        ),
        (
            "the binary stores the pointer into the guard after the fill",
            "clear",
            Box::new(|f| {
                replace_nth(
                    f,
                    "\tbl\tmemset\n",
                    "\tbl\tmemset\n\tmovw\tr3, #:lower16:__stack_chk_guard\n\tmovt\tr3, #:upper16:__stack_chk_guard\n\tstr\tr0, [r3]\n",
                    0,
                )
            }),
        ),
    ];
    for (what, victim, edit) in &mutants {
        let image = build_edited(&GCC_M3, &src, &flags, |t| in_function(t, victim, edit));
        let r = check(&image, &src);
        assert!(
            matches!(func(&r, victim).status, Status::Mismatch(_)),
            "{what}: {victim}\n{}",
            describe(&r)
        );
    }
    // The same code unchanged is proved (resting on __stack_chk_fail, whose code the object
    // file does not have).
    let r = check(&build(&GCC_M3, &src, &flags), &src);
    for f in &r.funcs {
        assert_eq!(f.status, Status::Proved, "{}\n{}", f.name, describe(&r));
    }
    assert!(
        func(&r, "clear").modulo.iter().any(|m| m.0 == "__stack_chk_fail"),
        "{}",
        describe(&r)
    );
}

/// `blob_app.c` compiled by `cc` (its assembly changed by `edit`), linked into an image that
/// embeds `blob_kernel.c`'s whole image as one input section placed before the application's
/// code, as Trezor's application embeds the kernel: the image loaded with the link map (which
/// shows the blob as a file that gives the image no symbol) and without it, and the address
/// of the kernel's copy of "Assert".
fn embedded_kernel(cc: &Cc, edit: &dyn Fn(&str, u32) -> String) -> (Image, Image, u32) {
    let cpu = *cc.flags.iter().find(|f| f.starts_with("-mcpu=")).unwrap();
    let kelf = unique("elf");
    let out = Command::new("arm-none-eabi-gcc")
        .args([cpu, "-mthumb", "-O2", "-w", "-nostdlib", "-Wl,-Ttext=0x20000"])
        .arg(corpus("blob_kernel.c"))
        .arg("-o")
        .arg(&kelf)
        .output()
        .unwrap();
    assert!(out.status.success(), "kernel: {}", String::from_utf8_lossy(&out.stderr));
    let kbin = unique("bin");
    let out = Command::new("arm-none-eabi-objcopy")
        .args(["-O", "binary"])
        .arg(&kelf)
        .arg(&kbin)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "objcopy: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let kernel = std::fs::read(&kbin).unwrap();
    let at = kernel
        .windows(7)
        .position(|w| w == b"Assert\0")
        .expect("the kernel's literal") as u32;
    // (The blob is placed at 0x8000.)
    let kernel_copy = 0x8000 + at;
    let blob = unique("S");
    std::fs::write(
        &blob,
        format!("\t.section .kernel,\"a\"\n\t.incbin \"{}\"\n", kbin.display()),
    )
    .unwrap();
    let script = unique("ld");
    std::fs::write(
        &script,
        "SECTIONS {\n  . = 0x8000;\n  .kernel : { KEEP(*(.kernel)) }\n  .text : { *(.text*) }\n  \
         .rodata : { *(.rodata*) }\n  .data : { *(.data*) }\n  .bss : { *(.bss*) }\n}\n",
    )
    .unwrap();
    let asm = unique("s");
    let text = assembly(cc, &corpus("blob_app.c"), &["-O2"]);
    std::fs::write(&asm, edit(&text, kernel_copy)).unwrap();
    let (aobj, bobj) = (unique("o"), unique("o"));
    for (src, obj) in [(&asm, &aobj), (&blob, &bobj)] {
        let out = Command::new(cc.name)
            .args(cc.flags)
            .arg("-c")
            .arg(src)
            .arg("-o")
            .arg(obj)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let (elf, map) = (unique("elf"), unique("map"));
    let out = Command::new("arm-none-eabi-gcc")
        .args([cpu, "-mthumb", "-nostdlib", "-Wl,-e,_start", "-Wl,--no-warn-execstack"])
        .arg("-T")
        .arg(&script)
        .arg(format!("-Wl,-Map={}", map.display()))
        .arg(&aobj)
        .arg(&bobj)
        .arg("-o")
        .arg(&elf)
        .output()
        .unwrap();
    assert!(out.status.success(), "link: {}", String::from_utf8_lossy(&out.stderr));
    let bytes = std::fs::read(&elf).unwrap();
    let map_text = std::fs::read_to_string(&map).unwrap();
    let with_map = cverif::inputs::load(&bytes, 0, &[], &[map_text], None).expect("load with the map");
    let alone = Image::from_elf(&bytes).expect("load ELF");
    for f in [&kelf, &kbin, &blob, &script, &asm, &aobj, &bobj, &elf, &map] {
        let _ = std::fs::remove_file(f);
    }
    (with_map, alone, kernel_copy)
}

/// An image that embeds another program holding the same string literal ("Assert") before
/// the application's own copy (Trezor Safe 5's application, which takes the kernel's image in
/// as one blob): the literal of the application's source is the application's own copy,
/// where its code says it is, not the first copy of the bytes in the image, and the pointer
/// handed to the supervisor call is proved (#116), with GCC and clang, with or without the
/// link map.  A binary that hands over a pointer to other bytes ("Assort") is a difference,
/// and so is one that hands over the kernel's copy where the link map shows that copy is in
/// a file that gives the image nothing of its own (without the map, the image does not say
/// where the blob is: its bytes are then read-only bytes like any other).
#[test]
fn literal_of_a_program_with_another_program_embedded() {
    let src = corpus("blob_app.c");
    let gcc_m33 = Cc {
        name: "arm-none-eabi-gcc",
        flags: &["-mthumb", "-mcpu=cortex-m33"],
    };
    let clang_m33 = Cc {
        name: "clang",
        flags: &["--target=armv8m.main-none-eabi", "-mcpu=cortex-m33", "-mthumb"],
    };
    for cc in [&gcc_m33, &GCC_M3, &CLANG_M3, &clang_m33] {
        if !have(cc) {
            continue;
        }
        let tag = format!("{} {:?}", cc.name, cc.flags);
        let same = |t: &str, _: u32| t.to_string();
        let (with_map, alone, _) = embedded_kernel(cc, &same);
        for (how, image) in [("with the map", &with_map), ("without the map", &alone)] {
            let r = check(image, &src);
            for f in ["__assert_impl", "check", "_start"] {
                assert_eq!(func(&r, f).status, Status::Proved, "{tag} {how}: {f}\n{}", describe(&r));
            }
        }
        // The application's literal changed: the pointer is to other bytes.
        let other = |t: &str, _: u32| {
            let e = t
                .replace("\"Assert\\000\"", "\"Assort\\000\"")
                .replace(".asciz\t\"Assert\"", ".asciz\t\"Assort\"");
            assert_ne!(e, t, "no literal in\n{t}");
            e
        };
        let (with_map, alone, _) = embedded_kernel(cc, &other);
        for (how, image) in [("with the map", &with_map), ("without the map", &alone)] {
            let r = check(image, &src);
            let f = func(&r, "__assert_impl");
            assert!(
                matches!(f.status, Status::Mismatch(_)),
                "{tag} {how}: other bytes\n{}",
                describe(&r)
            );
        }
        // The kernel's copy handed over instead of the application's.
        let kernels = |t: &str, k: u32| {
            let e = (t.replace("\t.word\t.LC0", &format!("\t.word\t{k:#x}")))
                .replace("\t.long\t.L.str", &format!("\t.long\t{k:#x}"))
                .replace(":lower16:.L.str", &format!("#{:#x}", k & 0xffff))
                .replace(":upper16:.L.str", &format!("#{:#x}", k >> 16));
            assert_ne!(e, t, "no use of the literal in\n{t}");
            e
        };
        let (with_map, _, k) = embedded_kernel(cc, &kernels);
        let r = check(&with_map, &src);
        let f = func(&r, "__assert_impl");
        assert!(
            matches!(f.status, Status::Mismatch(_)),
            "{tag}: the kernel's copy at {k:#x}\n{}",
            describe(&r)
        );
    }
}

/// Issue #123: a `memcpy` of a pointer GCC makes a call of the library's routine
/// (`-mno-unaligned-access`), from a pointer that a callee cverif does not follow (one called
/// through a pointer, or an external function without source) wrote into a local it was given.
/// The call is matched to the copy the source makes itself, whichever of the two the callee
/// left the pointer: proved with the routine's code linked in and proved, and not a
/// difference without it.  A binary that copies three bytes, copies from one byte further, or
/// copies into another place is a difference.
#[test]
fn copy_from_a_pointer_a_callee_wrote() {
    let src = corpus("opaque_copy.c");
    let funcs = ["call_cb", "call_ext"];
    let flags = ["-Os", "-ffreestanding", "-mno-unaligned-access"];
    for cc in [&GCC_M7, &GCC_M3] {
        if !have(cc) {
            eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
            continue;
        }
        let what = format!("{} {:?}", cc.name, cc.flags);
        let text = assembly(cc, &src, &flags);
        if !function_text(&text, "call_cb").contains("\tbl\tmemcpy") {
            eprintln!("skipping {what}: the copy is not a call of memcpy");
            continue;
        }
        let r = check(&build(cc, &src, &flags), &src);
        for name in funcs {
            assert_eq!(
                func(&r, name).status,
                Status::Proved,
                "{name}: {what}\n{}",
                describe(&r)
            );
        }
        // (Without the routine's code, in the object alone, the call is one of an unknown
        // function, the source's call of it: no difference.)
        let r = check(&build_as(cc, &src, &flags, false), &src);
        for name in funcs {
            let st = &func(&r, name).status;
            assert!(
                !matches!(st, Status::Mismatch(_)),
                "{name} unlinked: {what}\n{}",
                describe(&r)
            );
        }
        let mutants: [(&str, &str, &str); 3] = [
            ("three bytes", "\tbl\tmemcpy", "\tmovs\tr2, #3\n\tbl\tmemcpy"),
            ("one byte further", "\tbl\tmemcpy", "\tadds\tr1, r1, #1\n\tbl\tmemcpy"),
            ("another place", "\tbl\tmemcpy", "\tadds\tr0, r0, #4\n\tbl\tmemcpy"),
        ];
        for name in funcs {
            for (m, from, to) in mutants {
                let image = build_edited(cc, &src, &flags, |t| {
                    in_function(t, name, |f| replace_nth(f, from, to, 0))
                });
                let r = check(&image, &src);
                assert!(
                    matches!(func(&r, name).status, Status::Mismatch(_)),
                    "{name} mutant {m}: {what}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// A 65-byte block cannot overlap either eight-byte descriptor, even
/// when an opaque call supplies the pointer (#308). It can be the entire
/// array passed to lookup. Check that path still observes the last byte.
#[test]
fn copy_larger_than_the_exposed_locals() {
    let src = corpus("large_copy.c");
    let flags = ["-O2", "-ffreestanding"];
    let cc = &GCC_M7;
    if !have(cc) {
        return;
    }
    let r = check(&build(cc, &src, &flags), &src);
    let text = assembly(cc, &src, &flags);
    for name in ["packet", "exact"] {
        assert_eq!(func(&r, name).status, Status::Proved, "{name}\n{}", describe(&r));
        if function_text(&text, name).contains("\tbl\tmemcpy") {
            let image = build_edited(cc, &src, &flags, |t| {
                in_function(t, name, |f| {
                    replace_nth(f, "\tbl\tmemcpy", "\tmovs\tr2, #64\n\tbl\tmemcpy", 0)
                })
            });
            let r = check(&image, &src);
            assert!(
                matches!(func(&r, name).status, Status::Mismatch(_)),
                "{name} short copy\n{}",
                describe(&r)
            );
        }
    }
}

/// Issue #127: an array of run-time size, 32 bytes an element, allocated after a loop
/// (`sub rX, rX, n, lsl #5; mov sp, rX`).  Whether the value written to the stack pointer is
/// a multiple of 4 is read off the term (the entry stack pointer, a multiple of 8, less a
/// constant and a multiple of 32), not left to the solver: once a function's solver has
/// reached its size cap it answers nothing, and the write was then refused as one that "may
/// write an unaligned value to the stack pointer" (0.1.10, on the Trezor bootloader's
/// `compute_pubkey`).  A binary that does misalign the stack pointer (2 or 6 bytes more) is
/// still refused, by the solver's counterexample.
#[test]
fn array_of_run_time_size_after_a_loop() {
    let src = corpus("vla_after_loop.c");
    let cc = &GCC_M4;
    if !have(cc) {
        eprintln!("skipping {} {:?}: not available", cc.name, cc.flags);
        return;
    }
    let accepted = |s: &Status| matches!(s, Status::Proved | Status::Bounded(_));
    let r = check(&build(cc, &src, &["-Os"]), &src);
    assert!(accepted(&func(&r, "pick_keys").status), "{}", describe(&r));
    // The instruction that allocates the array, followed by one that takes `k` bytes more.
    let misalign = |text: &str, k: u32| {
        in_function(text, "pick_keys", |f| {
            let line = f
                .lines()
                .find(|l| l.starts_with("\tsub") && l.ends_with(", lsl #5"))
                .unwrap_or_else(|| panic!("no allocation in\n{f}"));
            let dst = line.split_whitespace().nth(1).unwrap().trim_end_matches(',');
            f.replacen(line, &format!("{line}\n\tsub\t{dst}, {dst}, #{k}"), 1)
        })
    };
    for k in [2, 6] {
        let image = build_edited(cc, &src, &["-Os"], |t| misalign(t, k));
        let r = check(&image, &src);
        let st = &func(&r, "pick_keys").status;
        assert!(
            matches!(st, Status::Unsupported(_)) && st.detail().contains("unaligned value to the stack pointer"),
            "stack pointer misaligned by {k}\n{}",
            describe(&r)
        );
    }
}

/// Issue #127 as reported: GCC 13.3's `compute_pubkey` of the Trezor bootloader (`iss127/`,
/// the assembly copied from the image), linked with the C library, explored with a large work
/// limit.  The function's solver reaches its size cap before the array is allocated; the
/// allocation (`sub.w r3, r3, r5, lsl #5; mov sp, r3` at the end of the population count's
/// loop) is not refused for that.  (What the run ends with is not asserted beyond: no
/// difference, the source and the binary computing the same.)
#[test]
fn array_of_run_time_size_after_a_loop_as_reported() {
    if !have(&GCC_M4) {
        return;
    }
    let (cp, m, elf) = (unique("o"), unique("o"), unique("elf"));
    let f = [
        "-mcpu=cortex-m4",
        "-mthumb",
        "-Os",
        "-ffreestanding",
        "-std=gnu11",
        "-fstack-protector-strong",
        "-ffunction-sections",
        "-fdata-sections",
    ];
    let steps: [(&[&str], &Path); 3] = [
        (&["-c", "-x", "assembler"], &corpus("iss127/cp.s")),
        (&["-c"], &corpus("iss127/m.c")),
        (&["-nostartfiles", "-Wl,-e,main"], &cp),
    ];
    for (i, (args, input)) in steps.iter().enumerate() {
        let mut c = Command::new("arm-none-eabi-gcc");
        c.args(f).args(*args).arg(input);
        match i {
            0 => c.arg("-o").arg(&cp),
            1 => c.arg("-o").arg(&m),
            _ => c.arg(&m).arg("-lc").arg("-o").arg(&elf),
        };
        let out = c.output().unwrap();
        if !out.status.success() {
            // (The C library is needed for `memcpy`; without it the test says so and skips.)
            eprintln!("skipping: {}", String::from_utf8_lossy(&out.stderr));
            return;
        }
    }
    let image = Image::from_elf(&std::fs::read(&elf).unwrap()).expect("load ELF");
    for p in [&cp, &m, &elf] {
        let _ = std::fs::remove_file(p);
    }
    let srcs = [corpus("iss127/t.c"), corpus("iss127/m.c")];
    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(&image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 2_000_000;
    opts.jobs = 2;
    opts.only.push("compute_pubkey".into());
    let r = verify(&prog, &image, &opts);
    let st = &func(&r, "compute_pubkey").status;
    assert!(
        !matches!(st, Status::Mismatch(_)) && !st.detail().contains("stack pointer"),
        "{}",
        describe(&r)
    );
    // The function's solver fills up with circuits more than once on the way: each time,
    // the next question goes to a fresh one, instead of every question after the first
    // fill being given up on (which question came first then decided the verdict).
    assert!(!st.detail().contains("prover gave up"), "{}", describe(&r));
}

/// Trezor Safe 3 bootloader: `rng_fill_buffer`, a count going down by four from a size while
/// it is at least four (`remaining -= 4`), which the binary keeps as a pointer walking up to
/// the start plus the size rounded down (`p != buf + (n & ~3)`).  The two exits agree only for
/// counts whose low bits are the size's: the relation needs `(n - remaining) & 3 == 0`, a fact
/// about the low bits of a count relative to a variable the loop does not move (`VFact::DiffLow`
/// guessed in `verify::loops`).  Not proved: a loop left early, or a word skipped, at one count
/// past what bounded exploration reaches (C mutants).
#[test]
fn count_down_by_four_from_a_size() {
    let src = corpus("rng_fill.c");
    for cc in [&GCC_M4, &GCC_M3] {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let r = check(&build(cc, &src, &[opt]), &src);
            assert_eq!(
                func(&r, "rng_fill_buffer").status,
                Status::Proved,
                "{what}\n{}",
                describe(&r)
            );
            for m in ["1", "2", "3"] {
                let r = check(&build(cc, &src, &[opt, &format!("-DMUTANT={m}")]), &src);
                let s = &func(&r, "rng_fill_buffer").status;
                assert!(
                    matches!(s, Status::Mismatch(_) | Status::Bounded(_)),
                    "{what} mutant {m}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// Trezor Safe 3 bootloader: nanopb's `pb_skip_field`, with `pb_skip_varint`'s loop inline
/// (`do { if (!pb_read(stream, &byte, 1)) return false; } while (byte & 0x80);`).  The binary
/// keeps `byte` in the low byte of a word of its frame (`View::Masked` guessed for a frame
/// word), and returns the `true` of the last `pb_read` still in r0 where the source returns
/// `true` (a register holding a call's result that the path pins to the same constant at
/// every arrival).  Not proved: the byte read changed, the value returned changed, the loop
/// left after 100000 rounds (C mutants).
#[test]
fn byte_filled_by_a_callee_in_a_loop() {
    let src = corpus("pb_skip.c");
    for cc in [&GCC_M4, &GCC_M3] {
        if !have(cc) {
            continue;
        }
        for opt in ["-Os", "-O2"] {
            let what = format!("{} {:?} {opt}", cc.name, cc.flags);
            let flags = [opt, "-fstack-protector-strong"];
            let r = check(&build(cc, &src, &flags), &src);
            assert_eq!(
                func(&r, "pb_skip_field").status,
                Status::Proved,
                "{what}\n{}",
                describe(&r)
            );
            for m in ["1", "2", "3"] {
                let mutant = format!("-DMUTANT={m}");
                let r = check(&build(cc, &src, &[opt, "-fstack-protector-strong", &mutant]), &src);
                let s = &func(&r, "pb_skip_field").status;
                assert!(
                    matches!(s, Status::Mismatch(_) | Status::Bounded(_)),
                    "{what} mutant {m}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// Trezor Safe 3 bootloader: `workflow_empty_device`, `handle_wait_for_host`, loops that call
/// functions handed a local structure of more than 256 bytes (`protob_ios_t`).  No relation
/// was set up at their cut points, the local being too large to track byte by byte; locals up
/// to 1024 bytes now are.  Not proved: a call made, or a byte of the structure stored, after
/// 100000 rounds (C mutants).
#[test]
fn loop_with_a_large_local() {
    let src = corpus("big_local_loop.c");
    for cc in [&GCC_M4, &GCC_M3] {
        if !have(cc) {
            continue;
        }
        let what = format!("{} {:?}", cc.name, cc.flags);
        let r = check(&build(cc, &src, &["-Os"]), &src);
        assert_eq!(
            func(&r, "empty_device").status,
            Status::Proved,
            "{what}\n{}",
            describe(&r)
        );
        for m in ["1", "2"] {
            let r = check(&build(cc, &src, &["-Os", &format!("-DMUTANT={m}")]), &src);
            let s = &func(&r, "empty_device").status;
            assert!(
                matches!(s, Status::Mismatch(_) | Status::Bounded(_)),
                "{what} mutant {m}\n{}",
                describe(&r)
            );
        }
    }
}

/// A changed store on the abort path matters only if the guard can change.
/// A scalar may alias the guard. An entire output structure cannot (#110).
#[test]
fn stack_protector_record_member_and_word() {
    for cc in [&GCC_M3, &GCC_M4] {
        if !have(cc) {
            continue;
        }
        let src = corpus("protector_member.c");
        let flags = ["-Os", "-fstack-protector-all", "-g"];
        let image = build_edited(cc, &src, &flags, |text| {
            let change = |f: &str| {
                replace_nth(
                    f,
                    "\tbl\t__stack_chk_fail\n",
                    "\tmovs\tr2, #7\n\tstr\tr2, [r0]\n\tbl\t__stack_chk_fail\n",
                    0,
                )
            };
            let text = in_function(text, "assign_record", change);
            in_function(&text, "assign_word", change)
        });
        let r = check(&image, &src);
        assert_eq!(func(&r, "assign_record").status, Status::Proved, "{}", describe(&r));
        assert!(
            matches!(func(&r, "assign_word").status, Status::Mismatch(_)),
            "{}",
            describe(&r)
        );

        // A linker label of unknown extent gives no evidence of a
        // separate word object. Nor does an alias in a larger object.
        for overlap in [false, true] {
            let mut other = image.clone();
            let guard = other
                .symbols
                .iter_mut()
                .find(|s| s.name == "__stack_chk_guard")
                .unwrap();
            if overlap {
                let mut record = guard.clone();
                record.name = "record".into();
                record.size = 124;
                record.addr -= 20;
                other.symbols.push(record);
            } else {
                guard.size = 0;
            }
            let r = check(&other, &src);
            assert!(
                matches!(func(&r, "assign_record").status, Status::Mismatch(_)),
                "{}",
                describe(&r)
            );
        }
    }
}

/// After an earlier call exposed a local, a check before the last observable
/// call still matches if the followed body cannot reach the local (#110).
/// A pointer read from memory may now reach it, directly or as an argument.
#[test]
fn stack_protector_sibling_after_exposure() {
    for cc in [&GCC_M3, &GCC_M4] {
        if !have(cc) {
            continue;
        }
        let src = corpus("protector_exposed_tail.c");
        let flags = ["-Os", "-fstack-protector-strong", "-g"];
        let cases = ["run", "run_saved", "run_arg"];
        let original = check(&build(cc, &src, &flags), &src);
        for name in cases {
            assert_eq!(func(&original, name).status, Status::Proved, "{}", describe(&original));
        }
        let image = build_edited(cc, &src, &flags, |text| {
            cases.iter().fold(text.to_string(), |t, name| {
                in_function(&t, name, |f| check_moved(f, "\tbl\texpose", false))
            })
        });
        let r = check(&image, &src);
        assert_eq!(func(&r, "run").status, Status::Proved, "{}", describe(&r));
        for name in ["run_saved", "run_arg"] {
            assert!(matches!(func(&r, name).status, Status::Mismatch(_)), "{}", describe(&r));
        }
    }
}

/// The value of an inlined memcmp still constrains whether the next
/// call is made, including when the bytes came from memcpy (#222).
#[test]
fn memcmp_after_a_local_copy() {
    let src = corpus("local_compare.c");
    for cc in [&GCC_M4, &CLANG_M4] {
        if !have(cc) {
            continue;
        }
        for opt in ["-O3", "-Os"] {
            let r = check(&build(cc, &src, &[opt]), &src);
            assert_eq!(
                func(&r, "check_selector").status,
                Status::Proved,
                "{} {opt}\n{}",
                cc.name,
                describe(&r)
            );
            for d in ["-DMUTANT=1", "-DMUTANT=2"] {
                let r = check(&build(cc, &src, &[opt, d]), &src);
                assert!(
                    matches!(func(&r, "check_selector").status, Status::Mismatch(_)),
                    "{} {opt} {d}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
        }
    }
}

/// Issue #221: an append overwrites the terminator and writes a new
/// one. Both the destination and what the call returns matter.
#[test]
fn strcat_at_a_known_terminator() {
    let src = corpus("append.c");
    for cc in [&GCC_M4, &CLANG_M4] {
        if !have(cc) {
            continue;
        }
        for opt in ["-O0", "-O3", "-Os"] {
            let r = check(&build(cc, &src, &[opt]), &src);
            for name in ["empty", "after_prefix", "array_suffix"] {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{} {opt}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
            for (n, name) in [
                (1, "empty"),
                (2, "after_prefix"),
                (3, "after_prefix"),
                (4, "after_prefix"),
            ] {
                let r = check(&build(cc, &src, &[opt, &format!("-DMUTANT={n}")]), &src);
                assert!(
                    matches!(func(&r, name).status, Status::Mismatch(_)),
                    "{} {opt} {n}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
        }
    }
}

/// After skipping strlen on an early return, the first of two calls
/// to the same helper still needs to be checked by following it (#233).
#[test]
fn skipped_length_before_an_inlined_call() {
    let src = corpus("skipped_length.c");
    for cc in [&GCC_M33, &CLANG_M4] {
        if !have(cc) {
            continue;
        }
        for mutant in 0..=2 {
            let image = build(cc, &src, &["-O2", "-DEXPANDED", &format!("-DMUTANT={mutant}")]);
            let r = check(&image, &src);
            let status = &func(&r, "select_length").status;
            if mutant == 0 {
                assert_eq!(*status, Status::Proved, "{}\n{}", cc.name, describe(&r));
            } else {
                assert!(
                    matches!(status, Status::Mismatch(_)),
                    "{} {mutant}\n{}",
                    cc.name,
                    describe(&r)
                );
            }
        }
    }
}
