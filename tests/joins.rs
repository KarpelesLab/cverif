//! Cut points at joins: functions whose paths multiply at conditionals that merging cannot
//! join (a call on a side, a callee the source follows) are proved segment by segment, cut
//! where their paths meet again (`verify::loops::joins`).  `tests/corpus/joins.c` holds the
//! shapes, verified for the firmware profiles with the cuts and without; mutants that differ
//! on one combination of conditionals only must not be proved.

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

const GCC_M0PLUS: Tc = Tc {
    name: "gcc-m0plus",
    cc: "arm-none-eabi-gcc",
    // (-g: GCC records its options, so that what they mean, signed overflow undefined and
    // strict aliasing, is known rather than verified both ways.)
    flags: &[
        "-g",
        "-fomit-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mno-unaligned-access",
        "-fno-jump-tables",
    ],
};

const GCC_M4: Tc = Tc {
    name: "gcc-m4",
    cc: "arm-none-eabi-gcc",
    flags: &["-g", "-mcpu=cortex-m4", "-mthumb"],
};

const CLANG_M0PLUS_ROPI: Tc = Tc {
    name: "clang-m0plus-ropi",
    cc: "clang",
    flags: &[
        "--target=armv6m-none-eabi",
        "-fomit-frame-pointer",
        "-momit-leaf-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mno-unaligned-access",
        "-fropi",
        "-fno-jump-tables",
    ],
};

const TCS: &[Tc] = &[GCC_M0PLUS, GCC_M4, CLANG_M0PLUS_ROPI];

const LEVELS: &[&str] = &["-Os", "-O2"];

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/joins.c")
}

/// joins.c compiled with `-DMUTANT=n` (built under a name of its own and renamed: tests run
/// in parallel).
fn build(tc: &Tc, level: &str, mutant: u32) -> Option<PathBuf> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("joins");
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(format!("{}{level}-m{mutant}.o", tc.name));
    let part = dir.join(format!(
        "{}{level}-m{mutant}-{}-{}.part.o",
        tc.name,
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    toolchain::run_or_skip(
        Command::new(tc.cc)
            .args(tc.flags)
            .args(["-ffreestanding", "-c", level])
            .arg(format!("-DMUTANT={mutant}"))
            .arg(source())
            .arg("-o")
            .arg(&part),
        tc.name,
    )?;
    // (With the library routines it calls, as a firmware has them: see `support/minilib.rs`.)
    let linked = part.with_extension("linked.o");
    minilib::link(tc.cc, tc.flags, &part, &linked).unwrap();
    let _ = std::fs::remove_file(&part);
    std::fs::rename(&linked, &out).unwrap();
    Some(out)
}

/// `only`: the functions to verify (all when empty).
fn check(obj: &Path, joins: bool, only: &[&str]) -> Report {
    let image = cverif::inputs::load(&std::fs::read(obj).unwrap(), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[source()], &copts).expect("parse C");
    let opts = {
        let mut built = Options::default();
        built.jobs = 2;
        built.work_limit = 30_000;
        built.joins = joins;
        built.only = only.iter().map(|n| n.to_string()).collect();
        built
    };
    // (The results of the library routines linked in are what the results that rest on them
    // name, in `modulo`.)
    let mut r = verify(&prog, &image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

/// Not proved because clang records no options: proved where signed overflow is undefined
/// and strict aliasing holds, not where the build may have been made with `-fwrapv` or
/// `-fno-strict-aliasing` (see `verify::verify_following`).
fn unrecorded(tc: &Tc, s: &Status) -> bool {
    tc.cc == "clang" && matches!(s, Status::Inconclusive(why) if why.starts_with("not_sure: proved where"))
}

/// Not proved because the binary is right only under the compilers' aliasing rule beyond ISO
/// C, which is not assumed where GCC is not known to have built the code with it (see
/// `verify::verify_following`): `em_label` stores the depth through `e->scope` (an `unsigned
/// short` of a `struct scope`) and then reads `e->pass` and `e->suppress` (`unsigned char`s
/// of the `struct em`).  GCC 13 keeps the bytes it read before the store, as GCC's rule
/// allows (a `struct scope` never overlaps a `struct em`); under ISO C's effective types
/// alone, with `e` in allocated storage and `e->scope` pointing at `e` itself, the store
/// gives those bytes the type `unsigned short` and a character read sees the new value: the
/// binary differs there, so the result is not_sure (GCC 16 reads them again).  The GCC
/// builds record their options (-g), -Os or -O2, which turn GCC's strict aliasing on: their
/// code is held to GCC's rule, and `em_label` is proved whichever GCC built it.  Only that
/// reason, only for the function that has it, and only of clang's build.
fn beyond_iso(tc: &Tc, name: &str, s: &Status) -> bool {
    tc.cc != "arm-none-eabi-gcc"
        && name == "em_label"
        && matches!(s, Status::Inconclusive(why) if why.starts_with(
            "not_sure: proved where accesses through incompatible types never meet"
        ))
}

fn func<'a>(r: &'a Report, name: &str) -> &'a cverif::verify::FuncReport {
    r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} not verified"))
}

const FUNCS: &[&str] = &[
    "steps",
    "em_label",
    "classify",
    "fmt_loop",
    "fmt_digits",
    "fill",
    "fmt_prefix",
    "fmt_pad",
];

/// What every profile proves; the loop is proved where the pairing finds a relation at every
/// cut point (not yet for every compiler).
const EVERYWHERE: &[&str] = &["steps", "em_label", "classify"];

/// The build where the loop is proved with the cuts only (the other builds leave it bounded):
/// where it is built (a runner with clang only does not have it), it must be.
const LOOP_PROVED: (&str, &str) = ("gcc-m0plus", "-Os");

/// Functions proved only in some builds, and those builds: the digit loops of `fmt_digits`
/// are only reached by paths that pass a `%`, its flags and a digit, which the pairing
/// drives the source to on purpose; `fill` counts words down where the binary compares an
/// end pointer, which the relation keeps with a bound on the count; `fmt_prefix` keeps a
/// buffer the source writes in part and a character as its low byte; `fmt_pad` a flag word
/// the binary has yet to set a bit in.
const PROVED_IN: &[(&str, &[(&str, &str)])] = &[
    ("fmt_digits", &[("gcc-m4", "-Os")]),
    (
        "fill",
        &[
            ("gcc-m0plus", "-Os"),
            ("gcc-m0plus", "-O2"),
            ("gcc-m4", "-Os"),
            ("gcc-m4", "-O2"),
            ("clang-m0plus-ropi", "-Os"),
        ],
    ),
    // (a pointer reset to a local buffer, a buffer partly written, a character kept as its
    // low byte: proved where gcc keeps one copy of the code after each join)
    ("fmt_prefix", &[("gcc-m0plus", "-O2"), ("gcc-m4", "-O2")]),
    // (a flag word kept on every bit but the one the source set on the way in)
    ("fmt_pad", &[("gcc-m0plus", "-O2"), ("gcc-m4", "-O2")]),
];

/// Every shape is proved with the cuts; without them the budget runs out on some.
#[test]
fn joined_paths_are_proved() {
    let mut ran = 0;
    let mut bounded_without = 0;
    let mut loop_build = false;
    let mut loop_only_with_cuts = 0;
    for tc in TCS {
        for level in LEVELS {
            let Some(obj) = build(tc, level, 0) else {
                eprintln!("skipping: {} {level} cannot build", tc.name);
                continue;
            };
            ran += 1;
            loop_build |= (tc.name, *level) == LOOP_PROVED;
            let with = check(&obj, true, &[]);
            let without = check(&obj, false, &[]);
            eprintln!("{} {level}:", tc.name);
            for name in FUNCS {
                let (a, b) = (func(&with, name), func(&without, name));
                eprintln!(
                    "  {:10} {:8} {:4} paths {:6} work | without cuts {:8} {:5} paths {:6} work",
                    name,
                    a.status.label(),
                    a.paths,
                    a.work,
                    b.status.label(),
                    b.paths,
                    b.work
                );
                if unrecorded(tc, &a.status) || beyond_iso(tc, name, &a.status) {
                    continue;
                }
                assert!(
                    matches!(a.status, Status::Proved)
                        || (!EVERYWHERE.contains(name) && matches!(a.status, Status::Bounded(_))),
                    "{} {level}: {name} is {:?}",
                    tc.name,
                    a.status
                );
                let must = PROVED_IN
                    .iter()
                    .any(|(f, builds)| f == name && builds.contains(&(tc.name, *level)));
                assert!(
                    !must || matches!(a.status, Status::Proved),
                    "{} {level}: {name} is {:?}",
                    tc.name,
                    a.status
                );
                if *name == "fmt_loop" && matches!((&a.status, &b.status), (Status::Proved, Status::Bounded(_))) {
                    loop_only_with_cuts += 1;
                }
                assert!(
                    matches!(b.status, Status::Proved | Status::Bounded(_)),
                    "{} {level}: {name} without cuts is {:?}",
                    tc.name,
                    b.status
                );
                bounded_without += usize::from(matches!(b.status, Status::Bounded(_)));
            }
        }
    }
    if ran == 0 {
        eprintln!("skipping: no ARM toolchain");
        return;
    }
    assert!(bounded_without >= ran, "the shapes are within the budget path by path");
    assert!(!loop_build || loop_only_with_cuts > 0, "the loop is proved nowhere");
}

/// A binary that differs from the source on one combination of conditionals is not proved:
/// the segment the difference is in fails, and the difference itself is reported only where
/// the exploration path by path reaches it.  (One test per build, so that they run in parallel.)
fn cuts_do_not_hide_differences(tc: &Tc, level: &str) {
    let changed = [
        (1, "steps"),
        (2, "em_label"),
        (3, "classify"),
        (4, "fmt_loop"),
        (5, "steps"),
        (6, "fmt_digits"),
        (7, "fill"),
        (8, "fill"),
        (9, "fmt_prefix"),
        (10, "fmt_prefix"),
        (11, "fmt_pad"),
        (12, "fmt_pad"),
    ];
    for (mutant, name) in changed {
        let Some(obj) = build(tc, level, mutant) else {
            eprintln!("skipping: {} {level} cannot build", tc.name);
            continue;
        };
        // (The functions looked at below only: the changed one and those proved everywhere.)
        let mut only = EVERYWHERE.to_vec();
        if !only.contains(&name) {
            only.push(name);
        }
        let r = check(&obj, true, &only);
        for f in &r.funcs {
            if f.name == name {
                eprintln!("{} {level} mutant {mutant}: {name} is {:?}", tc.name, f.status);
                assert!(
                    matches!(f.status, Status::Mismatch(_) | Status::Bounded(_)) || unrecorded(tc, &f.status),
                    "{} {level} mutant {mutant}: {name} is {:?}",
                    tc.name,
                    f.status
                );
            } else if EVERYWHERE.contains(&f.name.as_str()) {
                assert!(
                    matches!(f.status, Status::Proved)
                        || unrecorded(tc, &f.status)
                        || beyond_iso(tc, &f.name, &f.status),
                    "{} {level} mutant {mutant}: {} is {:?}",
                    tc.name,
                    f.name,
                    f.status
                );
            }
        }
    }
}

#[test]
fn cuts_do_not_hide_differences_gcc_m0plus_os() {
    cuts_do_not_hide_differences(&GCC_M0PLUS, "-Os");
}

#[test]
fn cuts_do_not_hide_differences_gcc_m0plus_o2() {
    cuts_do_not_hide_differences(&GCC_M0PLUS, "-O2");
}

#[test]
fn cuts_do_not_hide_differences_gcc_m4_os() {
    cuts_do_not_hide_differences(&GCC_M4, "-Os");
}

#[test]
fn cuts_do_not_hide_differences_gcc_m4_o2() {
    cuts_do_not_hide_differences(&GCC_M4, "-O2");
}

#[test]
fn cuts_do_not_hide_differences_clang_m0plus_ropi_os() {
    cuts_do_not_hide_differences(&CLANG_M0PLUS_ROPI, "-Os");
}

#[test]
fn cuts_do_not_hide_differences_clang_m0plus_ropi_o2() {
    cuts_do_not_hide_differences(&CLANG_M0PLUS_ROPI, "-O2");
}

/// Every join is reachable only through the switch table. Keep the dispatch instructions
/// fixed across toolchains and exercise the proof with a path limit below the 33 whole paths.
#[test]
fn joins_beyond_jump_tables() {
    use cverif::image::Image;

    const BASE: u32 = 0x10000;
    let source = "unsigned f(unsigned tag, unsigned flags) {
        unsigned n;
        switch (tag) {
        case 0: n = 1; break;
        case 1: n = 2; break;
        default: return 0;
        }
        if (flags & 1) n += 3;
        if (flags & 2) n += 4;
        if (flags & 4) n += 5;
        if (flags & 8) n += 6;
        return n;
    }";
    for mutant in [false, true] {
        // The mutant sends tag 1 to case 0. TBB and TBH count halfwords from the
        // table start. The absolute table contains the two Thumb addresses.
        let tbb = [0xe8df, 0xf000, if mutant { 0x0101 } else { 0x0301 }];
        let tbh = [0xe8df, 0xf010, 2, if mutant { 2 } else { 4 }];
        let second = if mutant { 0x0019 } else { 0x001d };
        let absolute = [
            0xa301, 0xf853, 0xf020, 0xbf00, // adr r3, table; ldr.w pc, [r3, r0, lsl #2]; nop
            0x0019, 1, second, 1, // table
        ];
        for (name, dispatch, table) in [
            ("tbb", tbb.as_slice(), 12),
            ("tbh", tbh.as_slice(), 12),
            ("absolute", absolute.as_slice(), 16),
        ] {
            let mut words: Vec<u16> = vec![
                0x2801, 0xd901, // cmp r0, #1; bls dispatch
                0x2000, 0x4770, // default: movs r0, #0; bx lr
            ];
            words.extend(dispatch);
            let end = 2 * words.len() as u32;
            words.extend([
                0x2001, 0xe000, // case 0: movs r0, #1; b join
                0x2002, // case 1: movs r0, #2
                0x07ca, 0xd500, 0x3003, // join: lsls r2, r1, #31; bpl next; adds r0, #3
                0x078a, 0xd500, 0x3004, // lsls r2, r1, #30; bpl next; adds r0, #4
                0x074a, 0xd500, 0x3005, // lsls r2, r1, #29; bpl next; adds r0, #5
                0x070a, 0xd500, 0x3006, // lsls r2, r1, #28; bpl next; adds r0, #6
                0x4770, // bx lr
            ]);
            let bytes: Vec<u8> = words.into_iter().flat_map(u16::to_le_bytes).collect();
            let mut image = Image::from_raw(&bytes, BASE, "00010000 T f").unwrap();
            image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
            image.data_ranges.push((BASE + table, BASE + end));
            let prog = cverif::c::parse_text("table.c", source, &cverif::c::Options::for_image(&image)).unwrap();
            let status = |joins, max_paths| {
                let mut opts = Options::default();
                opts.merge = false;
                opts.joins = joins;
                opts.limits.max_paths = max_paths;
                func(&verify(&prog, &image, &opts), "f").status.clone()
            };
            let result = status(true, 16);
            if mutant {
                // A segment can refute the relation. A whole path gives the counterexample.
                assert!(
                    matches!(result, Status::Bounded(_) | Status::Mismatch(_)),
                    "{name}: {result:?}"
                );
                let whole = status(false, 1000);
                assert!(matches!(whole, Status::Mismatch(_)), "{name}: {whole:?}");
            } else {
                assert_eq!(result, Status::Proved, "{name}");
                let whole = status(false, 16);
                assert!(matches!(whole, Status::Bounded(_)), "{name}: {whole:?}");
            }
        }
    }
}

/// A retry loop that hands the address of a local (`recid`) to external code on some of its
/// paths only: GCC 13.3's code of Trezor One 1.14.3's `zkp_ecdsa_sign_digest`, checked in as
/// assembly (tests/corpus/joins_expose).  With cut points at its joins, an arrival found the
/// local visible to external code after earlier arrivals of the same round had refuted
/// candidates of the stack cell that holds it; the cell's candidates were replaced, and the
/// refutations, applied to the new list by their old indices, removed candidates that were not
/// there (#41: "removal index (is 5) should be < len (is 1)", an internal error).  The function
/// must get a verdict of its own, and mutants must still be rejected.
#[test]
fn a_local_exposed_after_refutations_is_no_internal_error() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/joins_expose");
    let src = dir.join("src.c");
    // Line endings as checked out (CRLF on Windows) don't matter to the assembler, but the
    // mutants below span a line break.
    let text = std::fs::read_to_string(dir.join("sign-gcc13.s"))
        .unwrap()
        .replace("\r\n", "\n");
    // (text, replacement): each must be a MISMATCH.
    let mutants: &[(&str, &str)] = &[
        // Signing is taken to have failed when it succeeded, and the other way round.
        (
            "cmp     r0, #1\n        beq     .L_signed",
            "cmp     r0, #0\n        beq     .L_signed",
        ),
        // The byte of the recovery id passed to the check is the next one.
        ("ldrb    r0, [sp, #20]", "ldrb    r0, [sp, #21]"),
        // The recovery id is stored through `pby` as two bytes.
        ("strb    r3, [r10]", "strh    r3, [r10]"),
    ];
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("joins_expose");
    std::fs::create_dir_all(&out).unwrap();
    let mut items = vec![(None, text.clone())];
    for (k, &(from, to)) in mutants.iter().enumerate() {
        assert_eq!(text.matches(from).count(), 1, "mutant {k} ({from:?})");
        items.push((Some(k), text.replace(from, to)));
    }
    let mut bad = Vec::new();
    for (mutant, text) in items {
        let tag = mutant.map_or("orig".to_string(), |k| format!("m{k}"));
        let asm = out.join(format!("sign-{tag}-{}.s", std::process::id()));
        let obj = asm.with_extension("o");
        std::fs::write(&asm, text).unwrap();
        let built = toolchain::run_or_skip(
            Command::new("arm-none-eabi-gcc").args(["-c", "-o"]).arg(&obj).arg(&asm),
            "arm-none-eabi-gcc",
        );
        if built.is_none() {
            return;
        }
        // (With the library routines it calls, as a firmware has them: see
        // `support/minilib.rs`; the assembly is GCC 13's for a Cortex-M3.)
        let linked = obj.with_extension("linked.o");
        minilib::link("arm-none-eabi-gcc", &["-mcpu=cortex-m3", "-mthumb"], &obj, &linked).unwrap();
        std::fs::rename(&linked, &obj).unwrap();
        let image = cverif::inputs::load(&std::fs::read(&obj).unwrap(), 0, &[], &[], None).unwrap();
        // (The options the assembly was made with, as its first line says: the stack protector
        // is part of what the source means.)
        let mut copts = cverif::c::Options::for_image(&image);
        copts.command_line = Some(
            [
                "-mthumb",
                "-mcpu=cortex-m3",
                "-Os",
                "-fstack-protector-all",
                "-ftrivial-auto-var-init=zero",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        );
        let prog = cverif::c::parse_files(std::slice::from_ref(&src), &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        opts.joins = true;
        opts.only = vec!["sign_digest".to_string()];
        let r = verify(&prog, &image, &opts);
        let f = func(&r, "sign_digest");
        let detail = f.status.detail();
        let ok = match mutant {
            // (The assembly records nothing, and what --options says of the stack protector
            // is not taken: whether one is part of the build is not known.)
            None => {
                matches!(f.status, Status::Proved | Status::Bounded(..))
                    || matches!(&f.status, Status::Inconclusive(d) if d.contains("whether a stack protector is part of the build is not known"))
            }
            Some(_) => matches!(f.status, Status::Mismatch(..)),
        };
        if !ok || detail.contains("internal error") {
            bad.push(format!("{tag}: sign_digest is {} {detail}", f.status.label()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
