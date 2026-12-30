//! `fabs`, `fmax` and `fmin` (with their `f` and `l` forms) that an image has without source
//! are proved against what C11 says the library's functions return, and no more; a call of
//! one is given that meaning, with the routine's choice left open where the standard leaves
//! it open; and a routine that is not the function leaves its callers unproved (issue #275).
//!
//! What C11 fixes (7.12.7.2 and F.10.4.2 for `fabs`; 7.12.12.2, 7.12.12.3, F.10.9.2 and
//! F.10.9.3 for `fmax` and `fmin`; F.10 paragraph 11 for a NaN argument) and what it leaves
//! open (which of two equal arguments, so which zero of `fmax(+0, -0)`; which NaN, its
//! sign included; anything of a signalling NaN, F.2.1) is in `fp::c11_fabs` and
//! `fp::c11_max_min`.
//!
//! The images of `tests/corpus/fmath_contract/images.txt` are kept as bytes, so that every
//! contract is exercised on a machine with no compiler; the tests that build the routines
//! (plain C by GCC and clang, newlib's, Rust's `compiler_builtins`) skip what cannot be
//! built here.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The nine routines, each with the paragraph of C11 its contract is named after.
const ROUTINES: &[(&str, &str)] = &[
    ("fabsf", "C11 7.12.7.2"),
    ("fabs", "C11 7.12.7.2"),
    ("fabsl", "C11 7.12.7.2"),
    ("fmaxf", "C11 7.12.12.2"),
    ("fmax", "C11 7.12.12.2"),
    ("fmaxl", "C11 7.12.12.2"),
    ("fminf", "C11 7.12.12.3"),
    ("fmin", "C11 7.12.12.3"),
    ("fminl", "C11 7.12.12.3"),
];

/// The callers of `use.c`, each with the routines its binary calls.
const CALLERS: &[(&str, &[&str])] = &[
    ("set_soc", &["fmaxf", "fminf"]),
    ("interpolate", &["fabsf"]),
    ("mag", &["fabsf"]),
    ("dclamp", &["fmax", "fmin"]),
    ("dmag", &["fabs"]),
    ("lclamp", &["fmaxl", "fminl"]),
    ("lmag", &["fabsl"]),
];

/// What a result says where it was found only at a point C11 leaves open.
const OPEN: &str = "C11 leaves open";

fn corpus(f: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/fmath_contract")
        .join(f)
}

/// A text file of the corpus (a checkout on Windows may give it CR LF line ends).
fn text(f: &str) -> String {
    std::fs::read_to_string(corpus(f)).unwrap().replace("\r\n", "\n")
}

fn options() -> Options {
    let mut o = Options::default();
    o.jobs = 2;
    o
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| {
            format!(
                "{}: {:?} modulo {:?} unconditional {} library {:?}\n",
                f.name, f.status, f.modulo, f.unconditional, f.library
            )
        })
        .collect()
}

fn func<'a>(r: &'a Report, name: &str) -> &'a cverif::verify::FuncReport {
    (r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} has no result:\n{}", describe(r)))
}

fn has(r: &Report, name: &str) -> bool {
    r.funcs.iter().any(|f| f.name == name)
}

/// What the result of `name` says became of the routine `on` it rests on.
fn rests_on(r: &Report, name: &str, on: &str) -> String {
    (func(r, name).modulo.iter())
        .find(|m| m.0 == on)
        .unwrap_or_else(|| panic!("{name} does not rest on {on}:\n{}", describe(r)))
        .1
        .clone()
}

/// The routine `name` is proved to be the library's function, under its paragraph.
fn assert_routine(r: &Report, name: &str, what: &str) {
    let d = describe(r);
    let f = func(r, name);
    let paragraph = ROUTINES.iter().find(|p| p.0 == name).unwrap().1;
    assert!(
        f.library.is_some_and(|l| l.contains(paragraph)),
        "{what}: {name} is not verified as the library's:\n{d}"
    );
    assert_eq!(f.status, Status::Proved, "{what}: {name}:\n{d}");
}

/// The caller is proved, and rests on routines that are.
fn assert_caller(r: &Report, caller: &str, routines: &[&str], what: &str) {
    let d = describe(r);
    let f = func(r, caller);
    assert_eq!(f.status, Status::Proved, "{what}: {caller}:\n{d}");
    assert!(f.unconditional, "{what}: {caller} rests on something unproved:\n{d}");
    for on in routines {
        assert_eq!(rests_on(r, caller, on), "PROVED", "{what}: {caller} on {on}:\n{d}");
    }
}

/// The caller is not proved, and says that it rests on `routine`, which is not.
fn assert_unproved(r: &Report, caller: &str, routine: &str, what: &str) {
    let d = describe(r);
    let f = func(r, caller);
    assert!(
        matches!(&f.status, Status::Inconclusive(why) if why.contains(routine)),
        "{what}: {caller} must be left unproved by {routine}:\n{d}"
    );
    assert!(!f.unconditional, "{what}: {caller}:\n{d}");
    assert_ne!(
        rests_on(r, caller, routine),
        "PROVED",
        "{what}: {caller} on {routine}:\n{d}"
    );
}

// ----- the images kept as bytes -------------------------------------------------------------

/// An image of `images.txt`: the tag, the core, the convention, where it loads, its symbols
/// and its bytes.
struct Kept {
    tag: String,
    cpu: String,
    hard: bool,
    base: u32,
    symbols: String,
    code: Vec<u8>,
}

fn kept_images() -> Vec<Kept> {
    let mut out: Vec<Kept> = Vec::new();
    let mut in_code = false;
    for line in text("images.txt").lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(head) = line.strip_prefix("image ") {
            let w: Vec<&str> = head.split_whitespace().collect();
            out.push(Kept {
                tag: w[0].to_string(),
                cpu: w[1].to_string(),
                hard: w[2] == "hard",
                base: u32::from_str_radix(w[3], 16).unwrap(),
                symbols: String::new(),
                code: Vec::new(),
            });
            in_code = false;
        } else if line == "code" {
            in_code = true;
        } else if line == "end" {
            in_code = false;
        } else if in_code {
            let k = out.last_mut().unwrap();
            for i in (0..line.len()).step_by(2) {
                k.code.push(u8::from_str_radix(&line[i..i + 2], 16).unwrap());
            }
        } else {
            let k = out.last_mut().unwrap();
            k.symbols.push_str(line);
            k.symbols.push('\n');
        }
    }
    out
}

/// The image `tag`, with the core it was built for declared (bytes say nothing of it).
fn kept(tag: &str) -> cverif::image::Image {
    let all = kept_images();
    let k = (all.iter())
        .find(|k| k.tag == tag)
        .unwrap_or_else(|| panic!("no image {tag}"));
    let mut image = cverif::image::Image::from_raw(&k.code, k.base, &k.symbols).unwrap();
    let fpu = match k.cpu.as_str() {
        "cortex-m7" => Some("fpv5-d16"),
        "cortex-m33" => Some("fpv5-sp-d16"),
        "cortex-m4" => Some("fpv4-sp-d16"),
        _ => None,
    };
    image.profile = image.profile.declared(Some(&k.cpu), fpu).unwrap();
    image.hard_float = k.hard;
    image
}

fn check_kept(tag: &str, source: &str) -> Report {
    let image = kept(tag);
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_text(source, &text(source), &copts).expect("parse C");
    verify(&prog, &image, &options())
}

/// Every image of the file is well formed: its symbols lie in its bytes.
#[test]
fn kept_images_are_well_formed() {
    let all = kept_images();
    assert!(all.len() >= 28, "{} images", all.len());
    for k in &all {
        assert!(!k.code.is_empty() && !k.symbols.is_empty(), "{}", k.tag);
        let image = kept(&k.tag);
        let end = k.base + k.code.len() as u32;
        for s in &image.symbols {
            if s.kind == cverif::image::SymKind::Func {
                assert!(
                    s.addr >= k.base && (s.addr & !1) + s.size <= end,
                    "{}: {}",
                    k.tag,
                    s.name
                );
            }
        }
    }
}

/// Each of the nine contracts, on code kept as bytes: in the registers of the floating-point
/// unit (Cortex-M7, GCC's code for a comparison with `VCMP`) and in the core registers
/// (Cortex-M3, a routine that looks at the bits alone).  The routines are proved, and the
/// callers of the issue's shape with them.
#[test]
fn each_contract_is_proved_of_right_code() {
    for (tag, without) in [("m7-second", &[][..]), ("m3-bits", &["interpolate"][..])] {
        let r = check_kept(tag, "use.c");
        assert!(!r.has_mismatch(), "{tag}:\n{}", describe(&r));
        for (name, _) in ROUTINES {
            assert_routine(&r, name, tag);
        }
        for (caller, routines) in CALLERS {
            if without.contains(caller) {
                // (Its subtraction is a routine of the run-time library there, which the
                // image is kept without.)
                continue;
            }
            assert_caller(&r, caller, routines, tag);
        }
    }
}

/// Which of two equal arguments `fmax` and `fmin` return, so which zero of `fmax(+0, -0)`,
/// is the routine's to choose (C11 F.10.9.2 and its footnote): the second argument, the
/// first, the zero IEEE 754's maxNum gives, the processor's instruction, and a choice made
/// by a variable of the program are all accepted, and the caller proved with each.  A value
/// that is neither zero is not.
#[test]
fn either_zero_is_accepted_and_nothing_else() {
    for tag in ["m7-second", "m7-first", "m7-plus", "m7-instruction", "m7-bad6"] {
        let r = check_kept(tag, "use.c");
        for name in ["fmaxf", "fminf"] {
            assert_routine(&r, name, tag);
        }
        assert_caller(&r, "set_soc", &["fmaxf", "fminf"], tag);
        if has(&r, "dclamp") {
            for name in ["fmax", "fmin"] {
                assert_routine(&r, name, tag);
            }
            assert_caller(&r, "dclamp", &["fmax", "fmin"], tag);
        }
    }
    for (tag, routine, caller) in [("m7-bad2", "fmaxf", "set_soc"), ("m7-bad10", "fmax", "dclamp")] {
        let r = check_kept(tag, "use.c");
        let d = describe(&r);
        // (The difference is at the two zeros, where the routine returns neither.)
        assert!(
            matches!(&func(&r, routine).status, Status::Mismatch(why) if why.contains("0x80000000")),
            "{tag}:\n{d}"
        );
        assert_unproved(&r, caller, routine, tag);
    }
}

/// A routine that is not the function is reported, and what calls it is left unproved:
/// one that returns the NaN argument in place of the number, `fmin` under the name of
/// `fmax` and the reverse, one that is right but for an infinity or a subnormal, one that
/// answers two NaNs with a number, one that stores into the program's memory, and `fabs`
/// routines that leave -0 or -inf as they are, answer a quiet NaN with a number, or leave
/// the sign of one subnormal.
#[test]
fn a_wrong_routine_is_reported_and_its_callers_left_unproved() {
    let cases: &[(&str, &[(&str, &str)])] = &[
        ("m7-bad1", &[("fmaxf", "set_soc"), ("fmax", "dclamp")]),
        ("m7-bad3", &[("fmaxf", "set_soc")]),
        ("m7-bad4", &[("fmaxf", "set_soc")]),
        ("m7-bad5", &[("fmaxf", "set_soc")]),
        ("m7-bad7", &[("fmaxf", "set_soc")]),
        ("m7-bad8", &[("fmaxf", "set_soc")]),
        ("m7-bad9", &[("fminf", "set_soc")]),
        ("m7-bad11", &[("fminf", "set_soc")]),
        ("m7-bad12", &[("fminf", "set_soc")]),
        ("m7-bad13", &[("fmin", "dclamp")]),
        ("m7-bad21", &[("fabsf", "mag"), ("fabs", "dmag")]),
        ("m7-bad22", &[("fabsf", "mag")]),
        ("m7-bad23", &[("fabsf", "mag")]),
        ("m7-bad24", &[("fabsf", "mag")]),
        ("m7-bad26", &[("fabsl", "lmag")]),
        ("m7-bad27", &[("fmaxl", "lclamp")]),
        ("m7-bad28", &[("fminl", "lclamp")]),
    ];
    for (tag, wrong) in cases {
        let r = check_kept(tag, "use.c");
        let d = describe(&r);
        for (routine, caller) in *wrong {
            let f = func(&r, routine);
            assert!(f.library.is_some(), "{tag}: {routine}:\n{d}");
            assert!(matches!(f.status, Status::Mismatch(_)), "{tag}: {routine}:\n{d}");
            assert_unproved(&r, caller, routine, tag);
        }
        // (The routines of the image that are right are still proved.)
        for (name, _) in ROUTINES {
            if has(&r, name) && !wrong.iter().any(|w| w.0 == *name) {
                assert_routine(&r, name, tag);
            }
        }
    }
}

/// What C11 does not fix is not asked of the routine: an `fabs` that leaves the sign of a
/// NaN (the standard says a NaN, not which), and one that answers a signalling NaN with a
/// number (F.2.1: the behaviour of signalling NaNs is not defined).
#[test]
fn what_the_standard_leaves_open_is_not_asked_of_the_routine() {
    for tag in ["m7-bad20", "m7-bad25"] {
        let r = check_kept(tag, "use.c");
        assert_routine(&r, "fabsf", tag);
        assert_caller(&r, "mag", &["fabsf"], tag);
    }
}

/// A routine whose code is a comparison and a jump into a piece the compiler factored out
/// of two functions (`OUTLINED_FUNCTION_0`, clang's `-Oz -moutline`: `fmaxf` is `vcmp s1,
/// s0` and the jump, `fminf` is `vcmp s0, s1` and the same jump) is proved through the
/// piece, under its own name: the comparison before the jump is part of what it does, so
/// it is no linker stub.
#[test]
fn a_routine_is_proved_through_an_outlined_piece() {
    let image = kept("m33-outlined");
    assert!(
        image.symbols.iter().any(|s| s.name.starts_with("OUTLINED_FUNCTION_")),
        "the image has an outlined piece"
    );
    let r = check_kept("m33-outlined", "use.c");
    for name in ["fabsf", "fmaxf", "fminf"] {
        assert_routine(&r, name, "m33-outlined");
    }
    assert_caller(&r, "set_soc", &["fmaxf", "fminf"], "m33-outlined");
    assert_caller(&r, "mag", &["fabsf"], "m33-outlined");

    // Exchange the comparison operands only in fmaxf. The shared
    // tail is still correct for fminf, which must stay proved.
    let mut image = image;
    let start = image.symbols.iter().find(|s| s.name == "fmaxf").unwrap().addr;
    let code = &mut image.segments[0];
    let offset = (start - code.addr) as usize;
    let cmp = &mut code.data[offset..offset + 4];
    assert_eq!(cmp, [0xf4, 0xee, 0x40, 0x0a]);
    cmp.copy_from_slice(&[0xb4, 0xee, 0x60, 0x0a]);
    let prog = cverif::c::parse_text("use.c", &text("use.c"), &cverif::c::Options::for_image(&image)).unwrap();
    let changed = verify(&prog, &image, &options());
    assert_routine(&changed, "fminf", "unchanged comparison");
    assert!(
        matches!(func(&changed, "fmaxf").status, Status::Mismatch(_)),
        "{}",
        describe(&changed)
    );
    assert_unproved(&changed, "set_soc", "fmaxf", "changed comparison");
}

/// What a call of a right routine may be taken for, by callers whose binary is not their
/// source (`adv.c`).
#[test]
fn a_call_is_what_the_routine_returns_and_no_more() {
    for tag in ["m7-callers", "m3-callers"] {
        let r = check_kept(tag, "adv.c");
        let d = describe(&r);
        for (name, _) in ROUTINES {
            if has(&r, name) {
                assert_routine(&r, name, tag);
            }
        }
        // The same call, or the call with its arguments exchanged (the standard gives both
        // the same set of values): proved, down to the bits of what the routine returns.
        for name in ["swapped", "bitsmax", "bitsabs"] {
            assert_eq!(func(&r, name).status, Status::Proved, "{tag}: {name}:\n{d}");
        }
        // Two calls need not choose the same way, and the sign of `fabs` of a NaN is the
        // routine's: a source that says otherwise is not proved, and no difference is
        // claimed either (this routine does choose the same way twice).
        for name in ["twice", "again", "signobs"] {
            assert!(
                matches!(&func(&r, name).status, Status::Inconclusive(why) if why.contains(OPEN)),
                "{tag}: {name}:\n{d}"
            );
            let e = func(&r, name)
                .detail
                .as_ref()
                .and_then(|d| d.explanation.as_ref())
                .expect("open C11 choice");
            assert_eq!(e.outcome, "inconclusive");
            assert!(e.reason.contains(OPEN), "{tag}: {name}: {e:?}");
        }
        // Another function, another constant, another argument: differences, found where
        // the standard fixes the result.
        for name in ["wrongop", "wrongconst", "third"] {
            assert!(
                matches!(func(&r, name).status, Status::Mismatch(_)),
                "{tag}: {name}:\n{d}"
            );
        }
        // The strict retry supplies the real counterexample. The
        // first reading's witness can be a free NaN or signed-zero choice.
        let wrong = func(&r, "wrongop");
        let w = wrong
            .detail
            .as_ref()
            .and_then(|d| d.explanation.as_ref())
            .expect("strict C11 mismatch");
        assert_eq!(w.outcome, "mismatch");
        assert!(w.has_model && !w.inputs.is_empty(), "{tag}: {w:?}");
        // A comparison in the source is no call of `fmax`: it differs for a NaN.
        if has(&r, "notmax") {
            assert!(
                matches!(func(&r, "notmax").status, Status::Mismatch(_)),
                "{tag}: notmax:\n{d}"
            );
        }
    }
}

/// The IEEE comparison can stop on the first branch, e.g. on a signalling
/// NaN. The successful C11 retry must carry both routine dependencies.
#[test]
fn c11_retries_keep_the_routines_of_every_branch() {
    let source = "float fminf(float,float); float fmaxf(float,float);
                  float choose(float x, float y, int lower) {
                      if (lower) return fminf(x,y);
                      return fmaxf(x,y);
                  }";
    // choose: cbz r0, max; b min; max: b max_impl
    // min: vminnm.f32 s0,s0,s1; bx lr
    // max_impl: vmaxnm.f32 s0,s0,s1; bx lr
    let good = [
        0xb100u16, 0xe000, 0xe002, 0xfe80, 0x0a60, 0x4770, 0xfe80, 0x0a20, 0x4770,
    ];
    let nm = "8000 6 T choose\n8006 6 T fminf\n800c 6 T fmaxf\n";
    for wrong in [None, Some(("fminf", 3)), Some(("fmaxf", 6))] {
        let mut insns = good;
        if let Some((_, start)) = wrong {
            // Reverse just one operation.
            insns[start + 1] ^= 0x40;
        }
        let code: Vec<u8> = insns.into_iter().flat_map(u16::to_le_bytes).collect();
        let mut image = cverif::image::Image::from_raw(&code, 0x8000, nm).unwrap();
        image.profile = image.profile.declared(Some("cortex-m33"), Some("fpv5-sp-d16")).unwrap();
        image.hard_float = true;
        let prog = cverif::c::parse_text("choose.c", source, &cverif::c::Options::for_image(&image)).unwrap();
        let report = verify(&prog, &image, &options());
        if let Some((routine, _)) = wrong {
            assert!(
                matches!(func(&report, routine).status, Status::Mismatch(_)),
                "{}",
                describe(&report)
            );
            assert_unproved(&report, "choose", routine, "changed selector");
        } else {
            assert_caller(&report, "choose", &["fminf", "fmaxf"], "both branches");
        }
    }
}

/// An object may still refer to strlen even though this call was folded.
/// The first attempt stops at strlen before reaching the linked fabsf.
#[test]
fn a_folded_strlen_preserves_the_math_contract_on_the_other_branch() {
    // choose: cbnz r0, three; vmov.f32 s0, #-2; b fabsf
    // three: vmov.f32 s0, #3; bx lr
    // fabsf: vabs.f32 s0, s0 (or vmov.f32 s0, s0); bx lr
    let nm = "8000 e T choose\n800e 6 T fabsf\n";
    for abs in [true, false] {
        let insns = [
            0xb910u16,
            0xeeb8,
            0x0a00,
            0xe002,
            0xeeb0,
            0x0a08,
            0x4770,
            0xeeb0,
            if abs { 0x0ac0 } else { 0x0a40 },
            0x4770,
        ];
        let code: Vec<u8> = insns.into_iter().flat_map(u16::to_le_bytes).collect();
        let mut image = cverif::image::Image::from_raw(&code, 0x8000, nm).unwrap();
        image.profile = image.profile.declared(Some("cortex-m33"), Some("fpv5-sp-d16")).unwrap();
        image.hard_float = true;
        image.relocatable = true;
        image.externals.insert(0x9000, "strlen".into());
        let mut opts = cverif::c::Options::for_image(&image);
        opts.hosted = Some(true);
        for name in ["__builtin_strlen", "strlen"] {
            let source = format!(
                r#"unsigned strlen(const char *);
                float fabsf(float);
                float choose(int n) {{
                    if (n) return (float){name}("abc");
                    return fabsf(-2.0f);
                }}"#
            );
            let prog = cverif::c::parse_text("choose.c", &source, &opts).unwrap();
            let r = verify(&prog, &image, &options());
            if abs {
                assert_caller(&r, "choose", &["fabsf"], name);
            } else {
                assert_unproved(&r, "choose", "fabsf", name);
                assert!(
                    matches!(func(&r, "fabsf").status, Status::Mismatch(_)),
                    "{name}: {}",
                    describe(&r)
                );
            }
        }
    }
}

/// A piece of code that changes a floating-point register before it jumps to a function is
/// not a linker stub: `vmov.f32 s0, s1` and a jump to `g` calls `g` with the second
/// argument, and a caller whose source calls `g` with the first is not proved.  (A jump
/// alone is a stub, and a call of it a call of `g`.)
#[test]
fn a_jump_that_moves_a_float_argument_is_no_stub() {
    // g:      vmov.f32 s15, #1.0; vadd.f32 s0, s0, s15; bx lr; nop
    // caller: b.w stub
    // stub:   vmov.f32 s0, s1; b.w g        (or: b.w g; nop; nop)
    let g = [0xeef7u16, 0x7a00, 0xee30, 0x0a27, 0x4770, 0xbf00, 0xf000, 0xb800];
    let moves = [0xeeb0u16, 0x0a60, 0xf7ff, 0xbff4];
    let jumps = [0xf7ffu16, 0xbff6, 0xbf00, 0xbf00];
    let source = "float g(float x) { return x + 1.0f; }\n\
                  float stub(float a, float b);\n\
                  float caller(float a, float b) { return g(a); }\n";
    for (tail, stub) in [(moves, false), (jumps, true)] {
        let code: Vec<u8> = (g.iter().chain(&tail)).flat_map(|h| h.to_le_bytes()).collect();
        let nm = "8000 c T g\n800c 4 T caller\n8010 8 T stub\n";
        let mut image = cverif::image::Image::from_raw(&code, 0x8000, nm).unwrap();
        image.profile = (image.profile)
            .declared(Some("cortex-m4"), Some("fpv4-sp-d16"))
            .unwrap();
        image.hard_float = true;
        let prog = cverif::c::parse_text("stub.c", source, &cverif::c::Options::for_image(&image)).unwrap();
        let r = verify(&prog, &image, &options());
        let d = describe(&r);
        assert_eq!(func(&r, "g").status, Status::Proved, "{d}");
        // Source-defined functions like caller retain their own entry
        // even if the entire body is a jump. Only stub lacks a body.
        assert_eq!(r.veneers, usize::from(stub), "{d}");
        if stub {
            assert_eq!(func(&r, "caller").status, Status::Proved, "{d}");
        } else {
            assert!(matches!(func(&r, "caller").status, Status::Mismatch(_)), "{d}");
        }
    }
}

// ----- routines built here --------------------------------------------------------------------

/// A compiler and the options that select its target.
#[derive(Clone, Copy)]
struct Target {
    tag: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
    /// Floating-point arguments travel in the core registers, and arithmetic is the
    /// run-time library's.
    soft: bool,
    /// The unit has `VMAXNM` for both formats.
    instruction: bool,
}

const GCC: &str = "arm-none-eabi-gcc";

const TARGETS: &[Target] = &[
    Target {
        tag: "gcc-m0plus",
        cc: GCC,
        flags: &["-mthumb", "-mcpu=cortex-m0plus"],
        soft: true,
        instruction: false,
    },
    Target {
        tag: "gcc-m3",
        cc: GCC,
        flags: &["-mthumb", "-mcpu=cortex-m3"],
        soft: true,
        instruction: false,
    },
    Target {
        tag: "gcc-m4f",
        cc: GCC,
        flags: &["-mthumb", "-mcpu=cortex-m4", "-mfloat-abi=hard", "-mfpu=fpv4-sp-d16"],
        soft: false,
        instruction: false,
    },
    Target {
        tag: "gcc-m7",
        cc: GCC,
        flags: &["-mthumb", "-mcpu=cortex-m7", "-mfloat-abi=hard", "-mfpu=fpv5-d16"],
        soft: false,
        instruction: true,
    },
    Target {
        tag: "gcc-m33",
        cc: GCC,
        flags: &["-mthumb", "-mcpu=cortex-m33", "-mfloat-abi=hard", "-mfpu=fpv5-sp-d16"],
        soft: false,
        instruction: false,
    },
    Target {
        tag: "clang-m3",
        cc: "clang",
        flags: &["--target=arm-none-eabi", "-mthumb", "-mcpu=cortex-m3"],
        soft: true,
        instruction: false,
    },
    Target {
        tag: "clang-m4f",
        cc: "clang",
        flags: &[
            "--target=arm-none-eabi",
            "-mthumb",
            "-mcpu=cortex-m4",
            "-mfloat-abi=hard",
            "-mfpu=fpv4-sp-d16",
        ],
        soft: false,
        instruction: false,
    },
    Target {
        tag: "clang-m7",
        cc: "clang",
        flags: &[
            "--target=arm-none-eabi",
            "-mthumb",
            "-mcpu=cortex-m7",
            "-mfloat-abi=hard",
            "-mfpu=fpv5-d16",
        ],
        soft: false,
        instruction: true,
    },
    Target {
        tag: "clang-m33",
        cc: "clang",
        flags: &[
            "--target=arm-none-eabi",
            "-mthumb",
            "-mcpu=cortex-m33",
            "-mfloat-abi=hard",
            "-mfpu=fpv5-sp-d16",
        ],
        soft: false,
        instruction: false,
    },
];

fn out_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fmath_contract");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn unique() -> String {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    format!("{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed))
}

/// Runs a compile or a link: false (after a `skipping` line) when the toolchain is absent or
/// cannot build for the target; a failure of a toolchain that can is a broken test.
fn run(cmd: &mut Command) -> bool {
    toolchain::run_or_skip(cmd, "the fabs, fmax and fmin tests").is_some()
}

/// The options of the GNU link for the target of `t` (clang's objects are linked by GCC's
/// driver, as everywhere in the tests).
fn link_flags(t: &Target) -> Vec<&'static str> {
    (t.flags.iter().copied())
        .filter(|f| !f.starts_with("--target="))
        .collect()
}

/// Links `objects` (and what `more` names: libraries) into an image that keeps `callers`.
fn link(tag: &str, t: &Target, objects: &[PathBuf], more: &[&str], callers: &[&str]) -> Option<PathBuf> {
    if let Some(why) = toolchain::arm_link_missing() {
        eprintln!("skipping the fabs, fmax and fmin tests: {why}");
        return None;
    }
    let dir = out_dir();
    let part = dir.join(format!("{tag}-{}-{}.part.elf", t.tag, unique()));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/lib/link.ld");
    let mut cmd = Command::new(GCC);
    cmd.args(link_flags(t))
        .arg("-nostdlib")
        .arg(format!("-Wl,-T,{}", script.display()))
        .arg(format!("-Wl,-e,{}", callers[0]))
        .arg("-Wl,--gc-sections");
    for c in callers {
        cmd.arg(format!("-Wl,-u,{c}"));
    }
    cmd.args(objects).arg("-o").arg(&part).args(more).arg("-lgcc");
    if !run(&mut cmd) {
        return None;
    }
    let out = dir.join(format!("{tag}-{}.elf", t.tag));
    std::fs::rename(&part, &out).unwrap();
    Some(out)
}

/// Compiles `file` of the corpus for `t` with `options`.
fn compile(tag: &str, t: &Target, file: &str, options: &[&str]) -> Option<PathBuf> {
    let o = out_dir().join(format!("{tag}-{}-{}.o", t.tag, unique()));
    let ok = run(Command::new(t.cc)
        .args(t.flags)
        .args(options)
        .arg("-c")
        .arg(corpus(file))
        .arg("-o")
        .arg(&o));
    ok.then_some(o)
}

/// The callers of `file` (built as the program: `-O2`, the calls kept as calls) linked
/// with the routines of `fm.c` built with `lib` (an optimisation level and a `-DSHAPE` or
/// `-DBAD`).
fn build(tag: &str, t: &Target, lib: &[&str], file: &str, callers: &[&str]) -> Option<PathBuf> {
    let mut options = vec!["-ffreestanding", "-fno-builtin"];
    options.extend(lib);
    let routines = compile(&format!("{tag}-fm"), t, "fm.c", &options)?;
    let program = compile(
        &format!("{tag}-use"),
        t,
        file,
        &["-O2", "-fno-builtin", "-g", "-DBINARY"],
    )?;
    link(tag, t, &[program, routines], &[], callers)
}

fn check(elf: &Path, source: &str) -> Report {
    let image = cverif::inputs::load(&std::fs::read(elf).unwrap(), 0, &[], &[], None).unwrap();
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[corpus(source)], &copts).expect("parse C");
    verify(&prog, &image, &options())
}

/// The callers of `use.c` an image built for `t` is verified for: without the one whose
/// subtraction is a routine of the run-time library that has no contract.
fn callers_of(t: &Target) -> Vec<(&'static str, &'static [&'static str])> {
    (CALLERS.iter().copied())
        .filter(|c| !(t.soft && c.0 == "interpolate"))
        .collect()
}

/// Plain C versions of the routines, as GCC and clang build them at `-O2` and `-Os` for
/// cores with and without a floating-point unit: tests of a NaN and a comparison (the
/// second argument where the two are equal), the body C11 F.10.9.2 gives (the first), one
/// test of a NaN and a comparison, the zeros ordered as IEEE 754 orders them, the bits
/// alone, and the processor's `VMAXNM` and `VMINNM` where the unit has them.  Each is
/// proved, and the callers with it.
#[test]
fn compiled_routines_of_every_shape_are_proved() {
    let names: Vec<&str> = CALLERS.iter().map(|c| c.0).collect();
    for t in TARGETS {
        for (shape, opt) in [
            ("0", "-O2"),
            ("0", "-Os"),
            ("1", "-O2"),
            ("1", "-Os"),
            ("2", "-Os"),
            ("3", "-O2"),
            ("4", "-O2"),
            ("5", "-Os"),
        ] {
            if shape == "4" && !t.instruction {
                // (Without the instruction the compiler's own `fmax` is a call of `fmax`.)
                continue;
            }
            let tag = format!("shape{shape}{opt}");
            let define = format!("-DSHAPE={shape}");
            let Some(elf) = build(&tag, t, &[opt, &define], "use.c", &names) else {
                continue;
            };
            let what = format!("{} shape {shape} {opt}", t.tag);
            let r = check(&elf, "use.c");
            assert!(!r.has_mismatch(), "{what}:\n{}", describe(&r));
            for (name, _) in ROUTINES {
                assert_routine(&r, name, &what);
            }
            for (caller, routines) in callers_of(t) {
                assert_caller(&r, caller, routines, &what);
            }
        }
    }
}

/// The wrong routines, as a compiler here builds them (the bytes kept are one compiler's):
/// never proved, and their callers neither.
#[test]
fn compiled_wrong_routines_are_never_proved() {
    let wrong: &[(&str, &[(&str, &str)])] = &[
        ("1", &[("fmaxf", "set_soc"), ("fmax", "dclamp")]),
        ("2", &[("fmaxf", "set_soc")]),
        ("3", &[("fmaxf", "set_soc")]),
        ("4", &[("fmaxf", "set_soc")]),
        ("5", &[("fmaxf", "set_soc")]),
        ("7", &[("fmaxf", "set_soc")]),
        ("8", &[("fmaxf", "set_soc")]),
        ("9", &[("fminf", "set_soc")]),
        ("10", &[("fmax", "dclamp")]),
        ("11", &[("fminf", "set_soc")]),
        ("12", &[("fminf", "set_soc")]),
        ("13", &[("fmin", "dclamp")]),
        ("21", &[("fabsf", "mag"), ("fabs", "dmag")]),
        ("22", &[("fabsf", "mag")]),
        ("23", &[("fabsf", "mag")]),
        ("24", &[("fabsf", "mag")]),
        ("26", &[("fabsl", "lmag")]),
        ("27", &[("fmaxl", "lclamp")]),
        ("28", &[("fminl", "lclamp")]),
    ];
    let names: Vec<&str> = CALLERS.iter().map(|c| c.0).collect();
    for t in TARGETS
        .iter()
        .filter(|t| ["gcc-m3", "gcc-m4f", "clang-m33"].contains(&t.tag))
    {
        for (bad, routines) in wrong {
            let define = format!("-DBAD={bad}");
            let Some(elf) = build(&format!("bad{bad}"), t, &["-Os", &define], "use.c", &names) else {
                continue;
            };
            let what = format!("{} wrong routine {bad}", t.tag);
            let r = check(&elf, "use.c");
            let d = describe(&r);
            for (routine, caller) in *routines {
                assert!(
                    matches!(func(&r, routine).status, Status::Mismatch(_)),
                    "{what}: {routine}:\n{d}"
                );
                assert_unproved(&r, caller, routine, &what);
            }
        }
        // And the two that are not wrong, by what the standard leaves open.
        for bad in ["6", "20", "25"] {
            let define = format!("-DBAD={bad}");
            let Some(elf) = build(&format!("free{bad}"), t, &["-Os", &define], "use.c", &names) else {
                continue;
            };
            let what = format!("{} routine {bad}", t.tag);
            let r = check(&elf, "use.c");
            for name in ["fabsf", "fmaxf", "fminf"] {
                assert_routine(&r, name, &what);
            }
            assert_caller(&r, "set_soc", &["fmaxf", "fminf"], &what);
            assert_caller(&r, "mag", &["fabsf"], &what);
        }
    }
}

/// The callers whose binary is not their source, with the routines as a compiler here
/// builds them, in both conventions.
#[test]
fn compiled_callers_that_differ_are_never_proved() {
    let names = [
        "twice",
        "again",
        "swapped",
        "wrongop",
        "wrongconst",
        "third",
        "signobs",
        "bitsmax",
        "bitsabs",
        "notmax",
    ];
    for t in TARGETS
        .iter()
        .filter(|t| ["gcc-m0plus", "gcc-m4f", "clang-m7"].contains(&t.tag))
    {
        for shape in ["0", "2"] {
            let define = format!("-DSHAPE={shape}");
            let Some(elf) = build(&format!("adv{shape}"), t, &["-Os", &define], "adv.c", &names) else {
                continue;
            };
            let what = format!("{} shape {shape}", t.tag);
            let r = check(&elf, "adv.c");
            let d = describe(&r);
            for name in ["swapped", "bitsmax", "bitsabs"] {
                assert_eq!(func(&r, name).status, Status::Proved, "{what}: {name}:\n{d}");
            }
            for name in ["twice", "again", "signobs"] {
                assert!(
                    matches!(&func(&r, name).status, Status::Inconclusive(why) if why.contains(OPEN)),
                    "{what}: {name}:\n{d}"
                );
            }
            for name in ["wrongop", "wrongconst", "third", "notmax"] {
                assert!(
                    matches!(func(&r, name).status, Status::Mismatch(_)),
                    "{what}: {name}:\n{d}"
                );
            }
        }
    }
}

// ----- routines of a library ------------------------------------------------------------------

/// What must hold of an image whose routines are a library's, whatever its code is on this
/// machine: nothing proved rests on a routine that is not; a caller is proved exactly where
/// every routine it rests on is; and no caller of `use.c` is a mismatch (their binaries are
/// their sources' calls).  Returns the routines proved.
fn consistent(r: &Report, callers: &[(&str, &[&str])], what: &str) -> Vec<String> {
    let d = describe(r);
    for (caller, _) in callers {
        let f = func(r, caller);
        assert!(!matches!(f.status, Status::Mismatch(_)), "{what}: {caller}:\n{d}");
        let all = f.modulo.iter().all(|m| m.1 == "PROVED");
        if f.status == Status::Proved {
            assert!(
                all && f.unconditional,
                "{what}: {caller} is proved on an unproved routine:\n{d}"
            );
        } else {
            // (Unproved only by a routine that is: what it says names one.)
            assert!(
                !all && matches!(&f.status, Status::Inconclusive(why) if f.modulo.iter().any(|m| why.contains(&m.0))),
                "{what}: {caller}:\n{d}"
            );
        }
    }
    let proved: Vec<String> = (ROUTINES.iter())
        .filter(|(name, _)| has(r, name) && func(r, name).library.is_some() && func(r, name).status == Status::Proved)
        .map(|(name, _)| name.to_string())
        .collect();
    eprintln!("{what}: proved against their contracts: {proved:?}");
    proved
}

/// The callers of `use.c` that a library with the `float` and `double` forms serves.
fn plain_callers() -> Vec<(&'static str, &'static [&'static str])> {
    (CALLERS.iter().copied()).filter(|c| !c.0.starts_with('l')).collect()
}

/// The C library's own routines (newlib's `libm.a`, as the compiler names it for each
/// target), where there is one: whatever its code is here, a caller is proved exactly where
/// the routines it calls are.
#[test]
fn a_c_library_s_routines() {
    for t in TARGETS.iter().filter(|t| t.cc == GCC) {
        // (The library the compiler itself names for these options; none: nothing to link.)
        let Ok(out) = Command::new(GCC).args(t.flags).arg("-print-file-name=libm.a").output() else {
            eprintln!("skipping the C library's routines: {GCC} is not installed");
            return;
        };
        let libm = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        if !libm.is_absolute() || !libm.exists() {
            eprintln!("skipping the C library's routines for {}: no libm.a", t.tag);
            continue;
        }
        let callers: Vec<_> = (plain_callers().into_iter())
            .filter(|c| !(t.soft && c.0 == "interpolate"))
            .collect();
        let names: Vec<&str> = callers.iter().map(|c| c.0).collect();
        // (A section a function, so that the callers of the `long double` forms, which
        // the library need not have, are not linked.)
        let Some(program) = compile(
            "libm-use",
            t,
            "use.c",
            &["-O2", "-fno-builtin", "-g", "-ffunction-sections"],
        ) else {
            continue;
        };
        let Some(elf) = link("libm", t, &[program], &[libm.to_str().unwrap()], &names) else {
            continue;
        };
        let what = format!("{} with the C library", t.tag);
        let r = check(&elf, "use.c");
        consistent(&r, &callers, &what);
    }
}

/// Rust's `compiler_builtins` has the routines as weak symbols, which a link of a Rust
/// static library with a C caller takes: built here for the targets that are installed,
/// with the same checks as for a C library.
#[test]
fn rust_s_routines() {
    if !toolchain::installed("rustc") {
        eprintln!("skipping Rust's routines: rustc is not installed");
        return;
    }
    for (target, tag) in [
        ("thumbv6m-none-eabi", "gcc-m0plus"),
        ("thumbv7em-none-eabi", "gcc-m3"),
        ("thumbv7em-none-eabihf", "gcc-m4f"),
        // The M33 also runs these hard-float Armv7E-M routines.
        ("thumbv7em-none-eabihf", "gcc-m33"),
    ] {
        let t = TARGETS.iter().find(|t| t.tag == tag).unwrap();
        let libdir = Command::new("rustc")
            .args(["--target", target, "--print", "target-libdir"])
            .output()
            .unwrap();
        if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
            eprintln!("skipping Rust's routines for {target}: the target is not installed");
            continue;
        }
        let dir = out_dir();
        let lib = dir.join(format!("libanchor-{target}-{}.a", unique()));
        let built = Command::new("rustc")
            .args(["--edition=2021", "--crate-type=staticlib", "--crate-name=anchor"])
            .args(["--target", target, "-C", "opt-level=s", "-C", "panic=abort"])
            .arg(corpus("anchor.rs"))
            .arg("-o")
            .arg(&lib)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "rustc for {target}: {}",
            String::from_utf8_lossy(&built.stderr)
        );
        let callers: Vec<_> = (plain_callers().into_iter())
            .filter(|c| !(t.soft && c.0 == "interpolate"))
            .collect();
        let names: Vec<&str> = callers.iter().map(|c| c.0).collect();
        // Keep all three calls in the M33 image, including fabsf which
        // GCC normally replaces with a VABS instruction (#275).
        let flags: &[&str] = if tag == "gcc-m33" {
            &["-Os", "-g", "-ffunction-sections", "-fno-builtin"]
        } else {
            &["-O2", "-g", "-ffunction-sections"]
        };
        let elf = compile(&format!("rust-{target}"), t, "use.c", flags).and_then(|program| {
            link(
                &format!("rust-{target}"),
                t,
                &[program],
                &[lib.to_str().unwrap()],
                &names,
            )
        });
        // (The archive is some megabytes: not kept.)
        let _ = std::fs::remove_file(&lib);
        let Some(elf) = elf else {
            continue;
        };
        let what = format!("{tag} with Rust's {target} compiler_builtins");
        let r = check(&elf, "use.c");
        consistent(&r, &callers, &what);
        if tag == "gcc-m33" {
            for name in ["fabsf", "fmaxf", "fminf"] {
                assert_routine(&r, name, &what);
            }
            assert_caller(&r, "set_soc", &["fminf", "fmaxf"], &what);
            assert_caller(&r, "interpolate", &["fabsf"], &what);
            assert_caller(&r, "mag", &["fabsf"], &what);
        }
    }
}
