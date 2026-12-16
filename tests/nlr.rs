//! Scans from the end of a buffer (a false alarm on MicroPython's `mp_repl_autocomplete`
//! built by clang) and protected calls in the style of MicroPython's `nlr_push`: controls
//! that are proved and binaries with one change that are not.
//!
//! Needs `arm-none-eabi-gcc`; the clang configurations run when `clang` is installed.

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

const CONFIGS: [&[&str]; 4] = [
    &["arm-none-eabi-gcc", "-mcpu=cortex-m3", "-Os"],
    &["arm-none-eabi-gcc", "-mcpu=cortex-m0plus", "-O2"],
    &["clang", "--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-Os"],
    &["clang", "--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-O2"],
];

/// The verdict of a function whose binary is right only under the compilers' aliasing rule
/// beyond ISO C's effective types (no longer assumed).
const NOT_SURE_BEYOND_ISO: &str = "not_sure: proved where accesses through incompatible types never meet (the \
     compilers' aliasing rule beyond ISO C's effective types), but where only ISO C's effective-type rules hold: ";

fn have(cc: &str) -> bool {
    // (Every ARM object is linked with the GNU ARM tools and libgcc: `support/minilib.rs`.)
    if let Some(why) = toolchain::arm_link_missing() {
        eprintln!("skipping {cc}: {why}");
        return false;
    }
    Command::new(cc)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/nlr")
        .join(name)
}

/// Compile under a name of its own, so that tests running at the same time share nothing.
fn build(src: &Path, config: &[&str], mutant: u32) -> Image {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("nlr");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!(
        "{}-{}.o",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    let out = cc_cache::output(
        Command::new(config[0])
            .args(&config[1..])
            .args(cc_cache::records(config[0]))
            .args(["-mthumb", "-ffreestanding", "-c"])
            .arg(format!("-DMUTANT={mutant}"))
            .arg(src)
            .arg("-o")
            .arg(&obj),
    )
    .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    // (With the library routines it calls, as a firmware has them: see `support/minilib.rs`.)
    let linked = obj.with_extension("linked.o");
    let flags: Vec<&str> = config[1..].iter().copied().chain(["-mthumb"]).collect();
    minilib::link(config[0], &flags, &obj, &linked).unwrap();
    let image = Image::from_elf(&std::fs::read(&linked).unwrap()).expect("load ELF");
    let _ = std::fs::remove_file(&obj);
    let _ = std::fs::remove_file(&linked);
    image
}

fn check(image: &Image, src: &Path) -> Report {
    check_only(image, src, &[])
}

/// [`check`] of the functions named only (all when empty).
fn check_only(image: &Image, src: &Path, only: &[&str]) -> Report {
    check_only_with(image, src, only, 30_000)
}

/// [`check_only`] with another work limit.
fn check_only_with(image: &Image, src: &Path, only: &[&str], work_limit: u64) -> Report {
    let prog = cverif::c::parse_files(&[src.to_path_buf()], &cverif::c::Options::for_image(image)).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.work_limit = work_limit;
        built.jobs = 2;
        built.only = only.iter().map(|n| n.to_string()).collect();
        built
    };
    // (The results of the library routines linked in are what the results that rest on them
    // name, in `modulo`.)
    let mut r = verify(&prog, image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {:?} {}: {}\n", f.status, f.name, f.status.detail()))
        .collect()
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no {name}"))
        .status
}

/// `for (s = str + len; --s >= str;)`: clang tests the sign of `len` first.  That is the
/// source's loop because the count added to a pointer stays within an object, none of which
/// is larger than PTRDIFF_MAX, and because a step back does not wrap around address zero.
#[test]
fn scan_back_from_the_end() {
    let src = corpus("scan.c");
    for config in CONFIGS {
        if !have(config[0]) {
            continue;
        }
        let r = check(&build(&src, config, 0), &src);
        for f in ["scan_back", "last_set"] {
            assert!(
                matches!(status(&r, f), Status::Proved | Status::Bounded(_)),
                "{config:?}: {f}\n{}",
                describe(&r)
            );
        }
        if config[0] == "clang" && config.contains(&"-Os") {
            assert_eq!(*status(&r, "scan_back"), Status::Proved, "{config:?}\n{}", describe(&r));
        }
        for (mutant, f) in [(1, "scan_back"), (2, "scan_back"), (3, "last_set")] {
            let r = check(&build(&src, config, mutant), &src);
            assert!(
                matches!(status(&r, f), Status::Mismatch(_)),
                "{config:?} mutant {mutant}: {f}\n{}",
                describe(&r)
            );
        }
    }
}

/// A slot handed to a later callee was private when nlr_push returned. The
/// first return leaves 7 there, but a jump back from step finds 5. Reading
/// it before using the same storage for y must fail the second-return check.
#[test]
fn a_later_escape_does_not_cover_an_earlier_read() {
    let src = "unsigned nlr_push(void) __attribute__((returns_twice));
        void step(void);
        void use(unsigned *);
        unsigned f(void) {
            if (nlr_push()) {
                unsigned y = 7;
                use(&y);
                return 7;
            }
            step();
            return 9;
        }";
    for stale in [false, true] {
        let read = if stale { 0x9c00 } else { 0x2407 }; // ldr r4, [sp] or movs r4, #7
        let words = [
            0xb510, 0xb082, // push {r4, lr}; sub sp, #8
            0x2007, 0x9000, // movs r0, #7; str r0, [sp]
            0xf000, 0xf87a, // bl nlr_push
            0x2800, 0xd105, // cmp r0, #0; bne handler
            0x2005, 0x9000, // movs r0, #5; str r0, [sp]
            0xf000, 0xf876, // bl step
            0x2009, 0xe006, // movs r0, #9; b done
            read,   // handler
            0x2007, 0x9000, 0x4668, // movs r0, #7; str r0, [sp]; mov r0, sp
            0xf000, 0xf870, // bl use
            0x4620, // mov r0, r4
            0xb002, 0xbd10, // done: add sp, #8; pop {r4, pc}
        ];
        let bytes: Vec<u8> = words.into_iter().flat_map(u16::to_le_bytes).collect();
        let mut image = Image::from_raw(&bytes, 0x10000, "00010000 T f").unwrap();
        for (addr, name) in [(0x10100, "nlr_push"), (0x10104, "step"), (0x10108, "use")] {
            image.externals.insert(addr, name.into());
        }
        let prog = cverif::c::parse_text("slot.c", src, &cverif::c::Options::for_image(&image)).unwrap();
        let r = verify(&prog, &image, &Options::default());
        if stale {
            assert!(
                matches!(status(&r, "f"), Status::Inconclusive(s) if s.contains("second time")),
                "{}",
                describe(&r)
            );
        } else {
            assert_eq!(*status(&r, "f"), Status::Proved, "{}", describe(&r));
        }
    }
}

/// Hand-written call targets keep these second-return tests independent of a
/// particular compiler, including where the binary deliberately loses a store.
fn member_run(src: &str, words: &[u16]) -> Report {
    let bytes: Vec<u8> = words.iter().copied().flat_map(u16::to_le_bytes).collect();
    let mut image = Image::from_raw(&bytes, 0x10000, "00010000 T run_once").unwrap();
    for (addr, name) in [(0x10100, "save"), (0x10104, "work"), (0x10108, "report")] {
        image.externals.insert(addr, name.into());
    }
    let prog = cverif::c::parse_text("slot.c", src, &cverif::c::Options::for_image(&image)).unwrap();
    verify(&prog, &image, &Options::default())
}

/// #174. GCC 16 for Cortex-M0 at -Os generates exactly this code for
/// both the single-field object and a standalone volatile word.
#[test]
fn volatile_member_across_a_second_return() {
    let src = "struct box { volatile unsigned value; };
        unsigned save(unsigned *) __attribute__((returns_twice));
        void work(void);
        void report(unsigned);
        void run_once(void) {
            unsigned state[4];
            volatile struct box local;
            local.value = 0;
            if (save(state) == 0) {
                local.value = 7;
                work();
            }
            report(local.value);
        }";
    let words = [
        0xb57f, 0x2300, 0xa802, 0x9301, // save registers, r0 = sp+8, [sp+4] = 0
        0xf000, 0xf87a, 0x2800, 0xd004, // bl save; cmp r0, #0; beq first
        0x9801, 0xf000, 0xf879, // ldr r0, [sp, #4]; bl report
        0xb007, 0xbd00, // add sp, #28; pop {pc}
        0x2307, 0x9301, 0xf000, 0xf871, 0xe7f5, // first: [sp+4] = 7; bl work; b reload
    ];
    for variant in [
        src.to_owned(),
        src.replace("volatile struct box local", "struct box local"),
        src.replace("volatile unsigned value", "unsigned value"),
        src.replace("volatile struct box local", "volatile unsigned current")
            .replace("local.value", "current"),
    ] {
        let r = member_run(&variant, &words);
        assert_eq!(*status(&r, "run_once"), Status::Proved, "{variant}\n{}", describe(&r));
        assert_eq!(r.funcs[0].paths, 2);
        assert_eq!(r.bin, (36, 36));
    }
    // Aliases of any part of the containing object, and unions (even
    // flattened anonymous ones), cannot use this direct member model.
    for variant in [
        src.replace("struct box", "union box"),
        src.replace(
            "struct box {",
            "struct __attribute__((packed)) box { unsigned char prefix;",
        ),
        src.replace(
            "volatile unsigned value;",
            "union { volatile unsigned value; unsigned other; };",
        ),
        src.replace("work();", "(void)&local.value; work();"),
    ] {
        let r = member_run(&variant, &words);
        assert!(
            matches!(status(&r, "run_once"), Status::Inconclusive(_)),
            "{variant}\n{}",
            describe(&r)
        );
    }
}

/// A value stored just before the call must be present in the right slot
/// even if the ordinary return never reads it. The handler must load it.
#[test]
fn second_return_checks_member_stores_and_loads() {
    let src = "struct inner { volatile unsigned value; };
        struct box { unsigned prefix; struct inner counter; };
        unsigned save(void) __attribute__((returns_twice));
        void work(void);
        unsigned run_once(void) {
            struct box local;
            local.counter.value = 1;
            if (save()) return local.counter.value;
            local.counter.value = 7;
            work();
            return 0;
        }";
    for (store, read) in [(0x9300, 0x9800), (0x9301, 0x9800), (0x9300, 0x2001)] {
        let words = [
            0xb510, 0xb082, 0x2301, 0x9300, // push {r4, lr}; sub sp, #8; [sp] = 1
            0xf000, 0xf87a, 0x2800, 0xd105, // bl save; cmp r0, #0; bne handler
            0x2307, store, 0xf000, 0xf876, // [sp] = 7 (or [sp+4]); bl work
            0x2000, 0xe000, // movs r0, #0; b done
            read,   // handler: ldr r0, [sp] (or movs r0, #1)
            0xb002, 0xbd10, // done: add sp, #8; pop {r4, pc}
        ];
        let r = member_run(src, &words);
        let s = status(&r, "run_once");
        if store == 0x9301 {
            assert!(
                matches!(s, Status::Inconclusive(d) if d.contains("work") && d.contains("local+4")),
                "{}",
                describe(&r)
            );
        } else if read == 0x2001 {
            assert!(matches!(s, Status::Mismatch(_)), "{}", describe(&r));
            // A bit-field has no independent slot. The old value in a
            // register must still fail, even with no stack read to check.
            let r = member_run(&src.replace("unsigned value;", "unsigned value:8;"), &words);
            assert!(
                matches!(status(&r, "run_once"), Status::Inconclusive(_)),
                "{}",
                describe(&r)
            );
        } else {
            assert_eq!(*s, Status::Proved, "{}", describe(&r));
        }
    }
    // The right value in a slot that work can overwrite through a
    // different local is no guarantee about the value at the jump.
    let src = src
        .replace("void work(void);", "void work(unsigned *);")
        .replace("work();", "unsigned out; work(&out);");
    for (arg, overlap) in [(0xa801, false), (0x4668, true)] {
        let words = [
            0xb510, 0xb082, 0x2301, 0x9300, 0xf000, 0xf87a, 0x2800, 0xd106, 0x2307, 0x9300, arg, 0xf000,
            0xf875, // work(sp+4) or work(sp)
            0x2000, 0xe000, 0x9800, 0xb002, 0xbd10,
        ];
        let r = member_run(&src, &words);
        let s = status(&r, "run_once");
        if overlap {
            assert!(
                matches!(s, Status::Inconclusive(d) if d.contains("work") && d.contains("reach")),
                "{}",
                describe(&r)
            );
        } else {
            assert_eq!(*s, Status::Proved, "{}", describe(&r));
        }
    }
}

/// Each field has its own size, offset and unknown. A pop spans the two
/// smaller ones and one padding byte that must still be checked.
#[test]
fn second_return_keeps_narrow_members_separate() {
    let src = "struct inner { unsigned char a; unsigned short b; };
        struct outer { unsigned n; struct inner counters; };
        unsigned save(void) __attribute__((returns_twice));
        void work(void);
        unsigned run_once(void) {
            volatile struct outer local;
            local.n = 1;
            local.counters.a = 2;
            local.counters.b = 3;
            if (save()) return local.n + local.counters.a * 2 + local.counters.b * 4;
            local.n += 5;
            local.counters.a++;
            local.counters.b = 11;
            work();
            return 0;
        }";
    let mut words = [
        0xb513, 0x2301, 0x466a, 0x9300, // push {r0, r1, r4, lr}; [sp] = 1
        0x18db, 0x7113, 0x3301, 0x80d3, // [sp+4] = 2 (byte); [sp+6] = 3 (halfword)
        0xf000, 0xf876, 0x1e04, 0x466b, 0x9a00, 0xd007, // save; r4 = r0; r3 = sp; load n; beq first
        0x88dc, 0x791b, 0x00a4, 0x005b, 0x18e4, 0x18a4, // r4 = 4*b + 2*a + n
        0x0020, 0xbd16, // done: r0 = r4; pop {r1, r2, r4, pc}
        0x3205, 0x9200, 0x791a, 0x3201, 0x711a, // first: n += 5; ++a
        0x220b, 0x80da, 0xbf00, 0xf000, 0xf862, 0xe7f2, // b = 11; nop; bl work; b done
    ];
    let r = member_run(src, &words);
    assert_eq!(*status(&r, "run_once"), Status::Proved, "{}", describe(&r));
    words[29] = 0x715a; // strb r2, [r3, #5] (clobber the padding)
    let r = member_run(src, &words);
    assert!(
        matches!(status(&r, "run_once"), Status::Inconclusive(d) if d.contains("offset -11")),
        "{}",
        describe(&r)
    );
}

/// Protected calls: the right binary is proved, and no binary with one change is.  `counted`
/// keeps a volatile local across the jump back, which the comparison of the first return
/// cannot vouch for: it is proved only where the value at the second return is modelled (the
/// binary keeps the local in a cell of its frame that holds its value at every later call),
/// and the binary that returns the value of the first return (mutant 4) must not be.  (Found
/// here: it was, when it kept that value in a register and so never read the frame.)
#[test]
fn protected_calls() {
    let src = corpus("nlr.c");
    let controls = [
        "guarded", "popped", "ordered", "kept", "through", "member", "called", "after",
    ];
    for config in CONFIGS {
        if !have(config[0]) {
            continue;
        }
        let r = check(&build(&src, config, 0), &src);
        for f in controls {
            assert_eq!(*status(&r, f), Status::Proved, "{config:?}: {f}\n{}", describe(&r));
        }
        assert!(
            matches!(status(&r, "counted"), Status::Inconclusive(_) | Status::Proved),
            "{config:?}\n{}",
            describe(&r)
        );
        for (mutant, f) in [
            (1, "guarded"),
            (2, "popped"),
            (3, "ordered"),
            (4, "counted"),
            (5, "kept"),
            (7, "member"),
            (8, "called"),
            (9, "after"),
        ] {
            let r = check(&build(&src, config, mutant), &src);
            let s = status(&r, f);
            assert!(
                match mutant {
                    4 => matches!(s, Status::Inconclusive(_) | Status::Mismatch(_)),
                    _ => matches!(s, Status::Mismatch(_)),
                },
                "{config:?} mutant {mutant}: {f}\n{}",
                describe(&r)
            );
        }
        // The protected region is in a function of its own, inline or not: one of the two
        // is wrong.
        let r = check(&build(&src, config, 6), &src);
        let wrong = |f: &str| {
            r.funcs
                .iter()
                .any(|x| x.name == f && matches!(x.status, Status::Mismatch(_)))
        };
        assert!(
            wrong("protect") || wrong("through"),
            "{config:?} mutant 6\n{}",
            describe(&r)
        );
    }
}

/// An internal function that only receives values of narrow unsigned types is verified for
/// those: the compiler tests `n > 0` as `n != 0`, which differs for the negative values no
/// call passes.  (MicroPython's `close_over_variables_etc`: on its own a difference, then
/// followed from callers too large to finish.)  A caller passing a signed value gives no
/// bound.
#[test]
fn internal_function_given_narrow_values() {
    let src = corpus("fit.c");
    for config in CONFIGS {
        if !have(config[0]) {
            continue;
        }
        let r = check(&build(&src, config, 0), &src);
        for f in ["setup", "lean", "use_both", "use_const", "use_signed"] {
            assert_eq!(*status(&r, f), Status::Proved, "{config:?}: {f}\n{}", describe(&r));
        }
        let setup = r.funcs.iter().find(|f| f.name == "setup").unwrap();
        assert!(
            setup
                .given
                .as_deref()
                .is_some_and(|g| g.contains("nkw < 256") && g.contains("npos < 65536")),
            "{config:?}: {:?}",
            setup.given
        );
        let lean = r.funcs.iter().find(|f| f.name == "lean").unwrap();
        assert!(lean.given.is_none(), "{config:?}: {:?}", lean.given);
        for (mutant, f) in [(1, "setup"), (2, "setup"), (3, "lean")] {
            let r = check(&build(&src, config, mutant), &src);
            assert!(
                matches!(status(&r, f), Status::Mismatch(_)),
                "{config:?} mutant {mutant}: {f}\n{}",
                describe(&r)
            );
        }
    }
}

/// Internal functions clang compiles with another calling convention (`convention.c`, in the
/// shape of MicroPython's `emit_write_bytecode_byte_obj` and
/// `compile_scope_func_lambda_param`).  `put_obj`, whose two constant parameters clang drops
/// (its last argument is passed second), is proved as called from its callers also where
/// following its callees on its own runs out of budget; `param`, whose last parameter is only
/// discarded and not passed, is compared as a call in `params` without it, the stack word that
/// would carry it left to the caller.  A caller passing another value, and a `param` that uses
/// the parameter, are not proved.
#[test]
fn internal_function_with_another_convention() {
    let src = corpus("convention.c");
    let proved = |r: &Report, f: &str| r.funcs.iter().all(|x| x.name != f || x.status == Status::Proved);
    for config in CONFIGS {
        if !have(config[0]) {
            continue;
        }
        let r = check_only_with(&build(&src, config, 0), &src, &[], 1_500);
        for f in ["put_byte", "put_obj", "load_obj", "load_small", "param", "params"] {
            assert!(proved(&r, f), "{config:?}: {f}\n{}", describe(&r));
        }
        if config[0] == "clang" {
            let params = r.funcs.iter().find(|f| f.name == "params").unwrap();
            assert!(
                params.modulo.iter().any(|m| m.0 == "param"),
                "{config:?}: the call is compared as a call: {:?}",
                params.modulo
            );
            let param = r.funcs.iter().find(|f| f.name == "param").unwrap();
            assert!(
                param.given.as_deref().is_some_and(|g| !g.contains("last")),
                "{config:?}: verified for any value of the unused parameter: {:?}",
                param.given
            );
        }
        let r = check_only_with(&build(&src, config, 1), &src, &[], 1_500);
        assert!(
            !proved(&r, "load_small")
                && r.funcs
                    .iter()
                    .all(|x| x.name != "put_obj" || x.status != Status::Proved),
            "{config:?} mutant 1\n{}",
            describe(&r)
        );
        let r = check(&build(&src, config, 3), &src);
        assert!(
            matches!(status(&r, "param"), Status::Mismatch(_)),
            "{config:?} mutant 3\n{}",
            describe(&r)
        );
        // (Mutant 2 differs only for values no caller passes: proved as called from `params`.)
        let r = check(&build(&src, config, 2), &src);
        let param = r.funcs.iter().find(|f| f.name == "param").unwrap();
        assert!(
            param.status != Status::Proved || param.given.as_deref().is_some_and(|g| g.contains("as called from")),
            "{config:?} mutant 2\n{}",
            describe(&r)
        );
    }
}

/// Internal functions whose callers test the argument against zero on the way to the call
/// (`nonzero.c`): verified for nonzero values, which a binary that differs only at zero
/// passes; a difference at another value, or at zero where a caller assigns the local after
/// testing it, is still found.
#[test]
fn internal_function_given_nonzero_values() {
    let src = corpus("nonzero.c");
    for config in CONFIGS {
        if !have(config[0]) {
            continue;
        }
        let r = check(&build(&src, config, 0), &src);
        for f in ["scale", "relay", "pick", "use_tested", "use_loop", "use_reassigned"] {
            assert_eq!(*status(&r, f), Status::Proved, "{config:?}: {f}\n{}", describe(&r));
        }
        for (f, p) in [("scale", "n"), ("relay", "n")] {
            let g = r.funcs.iter().find(|x| x.name == f).unwrap();
            assert!(
                g.given.as_deref().is_some_and(|g| g.contains(&format!("{p} != 0"))),
                "{config:?}: {f}: {:?}",
                g.given
            );
        }
        let pick = r.funcs.iter().find(|f| f.name == "pick").unwrap();
        assert!(pick.given.is_none(), "{config:?}: {:?}", pick.given);
        let r = check(&build(&src, config, 1), &src);
        assert_eq!(
            *status(&r, "scale"),
            Status::Proved,
            "{config:?} mutant 1\n{}",
            describe(&r)
        );
        for (mutant, f) in [(2, "scale"), (3, "pick")] {
            let r = check(&build(&src, config, mutant), &src);
            assert!(
                matches!(status(&r, f), Status::Mismatch(_)),
                "{config:?} mutant {mutant}: {f}\n{}",
                describe(&r)
            );
        }
    }
}

/// Internal functions whose callers pass the address of an object or of a member of one
/// (`nonnull.c`, issue #79: `&msg->field`, an array member that decays): verified for
/// nonzero values, which a binary that differs only at null passes; a difference at another
/// value, at null for a function a caller may pass a null pointer to, for one whose address
/// is taken, or for one passed a member at offset zero, is still found.
#[test]
fn internal_function_given_object_addresses() {
    let src = corpus("nonnull.c");
    for config in CONFIGS {
        if !have(config[0]) {
            continue;
        }
        let r = check(&build(&src, config, 0), &src);
        for f in [
            "decimal",
            "check_msg",
            "first",
            "use_first",
            "maybe",
            "use_maybe",
            "taken",
            "use_taken",
        ] {
            assert_eq!(*status(&r, f), Status::Proved, "{config:?}: {f}\n{}", describe(&r));
        }
        let g = r.funcs.iter().find(|x| x.name == "decimal").unwrap();
        assert!(
            g.given
                .as_deref()
                .is_some_and(|g| g.contains("value != 0 (an object's address)")),
            "{config:?}: {:?}",
            g.given
        );
        for f in ["first", "maybe", "taken"] {
            let g = r.funcs.iter().find(|x| x.name == f).unwrap();
            assert!(
                !g.given.as_deref().is_some_and(|g| g.contains("!= 0")),
                "{config:?}: {f}: {:?}",
                g.given
            );
        }
        let r = check(&build(&src, config, 1), &src);
        assert_eq!(
            *status(&r, "decimal"),
            Status::Proved,
            "{config:?} mutant 1\n{}",
            describe(&r)
        );
        // (gcc makes a clone of `first` that `use_first` calls, followed from it: the
        // difference shows in one or the other; the other is proved modulo it.)
        for (mutant, fs) in [
            (2, &["decimal"][..]),
            (3, &["first", "use_first"][..]),
            (4, &["maybe"][..]),
            (5, &["taken"][..]),
        ] {
            let r = check(&build(&src, config, mutant), &src);
            let of = |f: &str| r.funcs.iter().find(|x| x.name == f).map(|x| &x.status);
            assert!(
                fs.iter().any(|f| matches!(of(f), Some(Status::Mismatch(_)))),
                "{config:?} mutant {mutant}: {fs:?}\n{}",
                describe(&r)
            );
        }
    }
}

/// Dispatch loops inside a region protected by a call that may return twice (`vmloop.c`, in
/// the shape of MicroPython's `mp_execute_bytecode`): the outer loop re-arms the region after
/// each jump back, and a volatile local read after the jump changes inside the loop.  Never
/// rejected; `counted_loop` (a volatile counter kept across the jump back) is proved by
/// induction everywhere, `plain` at `-Os`; no binary with one change is proved.
/// (One test per configuration, so that they run in parallel.)
fn protected_loops(config: &[&str]) {
    let src = corpus("vmloop.c");
    if !have(config[0]) {
        return;
    }
    let r = check(&build(&src, config, 0), &src);
    for f in ["interp", "plain", "counted_loop"] {
        // (Where clang reads a member of `*s` once across stores through `sp`/`hp`, the
        // binary is right only under the compilers' aliasing rule beyond ISO C, which is no
        // longer assumed: not_sure, never proved.)
        let beyond_iso = (config[0] == "clang" && f == "interp" && config.contains(&"-Os"))
            || (config[0] == "clang" && f == "plain" && config.contains(&"-O2"));
        assert!(
            matches!(status(&r, f), Status::Proved | Status::Bounded(_))
                || (beyond_iso
                    && matches!(status(&r, f), Status::Inconclusive(d) if d.starts_with(NOT_SURE_BEYOND_ISO))),
            "{config:?}: {f}\n{}",
            describe(&r)
        );
    }
    assert_eq!(
        *status(&r, "counted_loop"),
        Status::Proved,
        "{config:?}\n{}",
        describe(&r)
    );
    if config.contains(&"-Os") {
        assert_eq!(*status(&r, "plain"), Status::Proved, "{config:?}\n{}", describe(&r));
    }
    for (mutant, f) in [
        (1, "interp"),
        (2, "interp"),
        (3, "interp"),
        (4, "interp"),
        (5, "interp"),
        (6, "interp"),
        (7, "plain"),
        (8, "counted_loop"),
    ] {
        // (Only the function the mutant changes is looked at, and verified.)
        let r = check_only(&build(&src, config, mutant), &src, &[f]);
        assert!(
            !matches!(status(&r, f), Status::Proved),
            "{config:?} mutant {mutant}: {f}\n{}",
            describe(&r)
        );
    }
}

#[test]
fn protected_loops_gcc_m3_os() {
    protected_loops(CONFIGS[0]);
}

#[test]
fn protected_loops_gcc_m0plus_o2() {
    protected_loops(CONFIGS[1]);
}

#[test]
fn protected_loops_clang_m0plus_os() {
    protected_loops(CONFIGS[2]);
}

#[test]
fn protected_loops_clang_m3_o2() {
    protected_loops(CONFIGS[3]);
}

/// An interpreter in the shape of MicroPython's `mp_execute_bytecode` (`vmexc.c`): the
/// `for (;;)` that re-arms the protected region around the label the handler jumps back to,
/// the dispatch label inside a second `for (;;)`, an operand decoded in a loop of its own,
/// a handler that unwinds blocks, resumes a `for` or a `yield from` (a call's value stored
/// through a pointer read from memory, in an order the language leaves open) or catches the
/// exception.  Never rejected; no binary with one change is proved.
fn interpreter_with_exception_blocks(config: &[&str]) {
    let src = corpus("vmexc.c");
    if !have(config[0]) {
        return;
    }
    let r = check(&build(&src, config, 0), &src);
    assert!(
        matches!(status(&r, "vm"), Status::Proved | Status::Bounded(_)),
        "{config:?}\n{}",
        describe(&r)
    );
    for mutant in 1..=6 {
        let r = check(&build(&src, config, mutant), &src);
        assert!(
            !matches!(status(&r, "vm"), Status::Proved),
            "{config:?} mutant {mutant}\n{}",
            describe(&r)
        );
    }
}

#[test]
fn interpreter_with_exception_blocks_gcc_m3_os() {
    interpreter_with_exception_blocks(CONFIGS[0]);
}

#[test]
fn interpreter_with_exception_blocks_gcc_m0plus_o2() {
    interpreter_with_exception_blocks(CONFIGS[1]);
}

#[test]
fn interpreter_with_exception_blocks_clang_m0plus_os() {
    interpreter_with_exception_blocks(CONFIGS[2]);
}

#[test]
fn interpreter_with_exception_blocks_clang_m3_o2() {
    interpreter_with_exception_blocks(CONFIGS[3]);
}

/// The handler stack pointer of `vmloop.c`'s interpreter kept in a register (mutant 1) is not
/// proved whatever the budget: with ten times the usual one the loop proof completes, and
/// only reading the source's `int *volatile hp` as volatile keeps it from being proved.
/// (gcc keeps the pointer in the frame either way: its binaries are right.)
#[test]
fn protected_loops_register_pointer_with_a_large_budget() {
    let src = corpus("vmloop.c");
    for config in CONFIGS {
        if config[0] != "clang" || !have(config[0]) {
            continue;
        }
        let r = check_only_with(&build(&src, config, 1), &src, &["interp"], 300_000);
        assert!(
            !matches!(status(&r, "interp"), Status::Proved),
            "{config:?}\n{}",
            describe(&r)
        );
    }
}

/// `int *volatile p` (the qualifier after the `*`) is a volatile local: after the jump back
/// it holds the value last stored.  A binary that keeps the pointer in a register the jump
/// restores to its value at the push (clang does, for mutants 1 and 2) is not proved,
/// whatever the budget.  (gcc keeps the pointer in the frame either way: its binaries are
/// right, and proved.)
#[test]
fn volatile_pointer_local() {
    let src = corpus("volptr.c");
    for config in CONFIGS {
        if !have(config[0]) {
            continue;
        }
        let r = check(&build(&src, config, 0), &src);
        assert_eq!(*status(&r, "walk"), Status::Proved, "{config:?}\n{}", describe(&r));
        if config[0] != "clang" {
            continue;
        }
        for mutant in [1, 2] {
            let r = check_only_with(&build(&src, config, mutant), &src, &["walk"], 300_000);
            assert!(
                !matches!(status(&r, "walk"), Status::Proved),
                "{config:?} mutant {mutant}\n{}",
                describe(&r)
            );
        }
    }
}
