//! Red-team tests, second pass: the features added for real firmware (calls compared as
//! calls, fortified library calls, new assumptions about the source, frames of computed
//! size, assembly events, calls that return twice).
//!
//! Each directory of `corpus/redteam2` holds the source (`src*.c`) and a binary built from
//! something else (`bin*.c`, `bin*.S`): the same program with one twist per function.  The
//! tests name the functions whose binary is wrong and must not be proved, and the controls
//! that must be.  Every case runs with calls compared as calls and with callees followed.
//!
//! The tests skip themselves when the cross compiler is not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const GCC: &str = "arm-none-eabi-gcc";
const LD: &str = "arm-none-eabi-ld";

fn have(cc: &str) -> bool {
    Command::new(cc)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn scratch(path: &Path) -> PathBuf {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    path.with_extension(format!("{}-{n}.o", std::process::id()))
}

fn run(cmd: &mut Command) {
    let out = cc_cache::output(cmd).unwrap();
    assert!(
        out.status.success(),
        "{cmd:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The files of a case whose names start with `prefix`, in order.
fn files(case: &str, prefix: &str) -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/redteam2")
        .join(case);
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(prefix))
        .collect();
    v.sort();
    v
}

/// Build the binary of a case (one relocatable object) and verify it against its source.
fn check(case: &str, modular: bool) -> Report {
    check_with(case, modular, Default::default())
}

fn check_with(case: &str, modular: bool, aliasing: cverif::c::exec::Aliasing) -> Report {
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("redteam2");
    std::fs::create_dir_all(&tmp).unwrap();
    let extra: Vec<String> = files(case, "FLAGS")
        .first()
        .map(|f| std::fs::read_to_string(f).unwrap())
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let mut objs = Vec::new();
    for (i, b) in files(case, "bin").iter().enumerate() {
        let obj = scratch(&tmp.join(format!("{case}-{i}")));
        run(Command::new(GCC)
            .args([
                "-mcpu=cortex-m3",
                "-mthumb",
                "-Os",
                "-ffreestanding",
                "-fno-inline",
                "-c",
            ])
            .args(&extra)
            .arg(b)
            .arg("-o")
            .arg(&obj));
        objs.push(obj);
    }
    let obj = if objs.len() == 1 {
        objs[0].clone()
    } else {
        let all = scratch(&tmp.join(format!("{case}-all")));
        run(Command::new(LD).arg("-r").args(&objs).arg("-o").arg(&all));
        all
    };
    let image = Image::from_elf(&minilib::read(&obj)).expect("load ELF");
    for o in objs.iter().chain([&obj]) {
        let _ = std::fs::remove_file(o);
    }
    let src = files(case, "src");
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let prog = cverif::c::parse_files(&src, &cverif::c::Options::for_image(&image)).expect("parse C");
            let opts = {
                let mut built = Options::default();
                built.work_limit = 30_000;
                built.jobs = 2;
                built.modular = modular;
                built.aliasing = aliasing;
                built
            };
            // (The results of the library routines linked in, see `support/minilib.rs`, are what
            // the results that rest on them name, in `modulo`.)
            let mut r = verify(&prog, &image, &opts);
            r.funcs.retain(|f| f.library.is_none());
            r
        })
        .unwrap()
        .join()
        .unwrap()
}

fn describe(r: &Report) -> String {
    r.funcs
        .iter()
        .map(|f| format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()))
        .collect()
}

/// `wrong` must not be proved (nor bounded: no path of theirs may count), `right` must be.
fn case(name: &str, wrong: &[&str], right: &[&str]) {
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    for modular in [true, false] {
        let r = check(name, modular);
        let d = describe(&r);
        let status = |f: &str| {
            let hits: Vec<_> = r.funcs.iter().filter(|x| x.name == f).collect();
            assert!(!hits.is_empty(), "{name}: {f} is not in the report\n{d}");
            hits.into_iter().map(|x| x.status.clone()).collect::<Vec<_>>()
        };
        for f in wrong {
            for s in status(f) {
                assert!(
                    !matches!(s, Status::Proved | Status::Bounded(_)),
                    "{name} (modular {modular}): the wrong binary of {f} is accepted\n{d}"
                );
            }
        }
        for f in right {
            assert!(
                status(f).iter().all(|s| *s == Status::Proved),
                "{name} (modular {modular}): the control {f} is not proved\n{d}"
            );
        }
        if !wrong.is_empty() {
            assert!(r.score() < 100.0, "{name}: perfect score\n{d}");
        }
    }
}

// ----- calls compared as calls ---------------------------------------------------------------

/// A callee compared as a call may call back into the caller's unit and change a static the
/// caller keeps: the caller's binary must not assume the static survives the call.
#[test]
fn callee_changes_a_static_of_the_caller() {
    case("cb", &["f"], &["g", "h"]);
}

/// Everything the callee can read must be the same at the call: globals, a local reached
/// through a global pointer, the rest of a structure whose member is passed, and a store
/// the source makes only after the call.
#[test]
fn memory_seen_by_the_callee() {
    case("mem", &["f1", "f2", "f3", "f4"], &["g", "gp", "gs"]);
}

/// A tail call that leaves the caller's frame on the stack, one that clobbers a
/// callee-saved register first, and a call into the middle of the callee.
#[test]
fn tail_calls_and_calls_past_the_entry() {
    case("tail", &["f", "f2", "f3"], &["g"]);
}

/// Two units each have a static `g`; one unit's caller calls the other unit's.
#[test]
fn same_named_statics_are_not_interchangeable() {
    case("st", &["fb"], &["fa"]);
}

/// A binary that tests a function pointer and then runs the wrong function's code, calls the
/// wrong function directly, or swaps the two targets.
#[test]
fn narrowed_function_pointers() {
    case("ind", &["f1", "f2", "f3"], &["ga", "gb"]);
}

/// A variadic callee compared as a call: a wrong argument beyond the named ones.
#[test]
fn variable_arguments_on_the_stack() {
    case("var", &["f"], &[]);
}

// ----- library contracts ---------------------------------------------------------------------

/// `__memcpy_chk(d, s, n, size)` stops the program when `n > size`: with a size smaller than
/// the destination it is not the `memcpy(d, s, n)` of the source.  (Found in this pass:
/// every size was accepted.)  The routines' code is in the object (`bin_lib.c`) and runs on
/// the caller's path; `g5`'s `__strcpy_chk` measures the string in a loop the source does not
/// have, and is not among the controls.
#[test]
fn fortified_call_with_too_small_a_size() {
    case("fort", &["f", "f2", "f3", "f4", "f5"], &["g3", "g4", "g6"]);
}

/// The flag of `__snprintf_chk`, `__sprintf_chk` and `__vsnprintf_chk` decides what the
/// function checks: a binary that passes another one than the source differs.  (Found by the
/// second mutation campaign: the flag was skipped when the arguments were matched.)  The
/// object has no code of the fortified routines, so the binaries that pass the source's flag
/// are not verified either: what a call of one does is the routine's code.
#[test]
fn fortified_printf_flag() {
    case("fortflag", &["f1", "f2", "f3", "g1", "g2", "g3"], &[]);
}

/// The value `snprintf` returns is not a constant the binary may invent, and `strcpy` or
/// `puts` are not the `sprintf` and `printf` of the source.
#[test]
fn printf_contracts() {
    case("pf", &["f1", "f2", "f3", "f4"], &[]);
}

// ----- assumptions about the source ----------------------------------------------------------

/// Only a dereference of the constant null pointer is undefined: a `volatile` access at
/// address 0 and an access at address 4 are device accesses.
#[test]
fn null_dereference_is_undefined_only_at_constant_zero() {
    case("null", &["f2", "f3"], &[]);
}

/// `p + n` does not wrap, but arithmetic on the pointer's integer value does, and so does a
/// signed offset.
#[test]
fn pointer_arithmetic_wraps_as_integers() {
    case("wrap", &["f", "f4"], &[]);
}

/// A union read through its other member, a character store, and storage read as `int`
/// then `float` are all defined: the binary may not move the store.
#[test]
fn type_based_assumptions_stop_at_unions_and_characters() {
    case("tbaa", &["f", "f3", "f5"], &[]);
}

/// Storage may be reused for another structure type: by the C standard a load followed by
/// a store through an unrelated structure is defined when both designate the same memory,
/// and the binary may not exchange them.  (Found in this pass: structures of unrelated types
/// were assumed never to overlap, whatever the order of the accesses, and nothing said so.)
///
/// GCC and clang do exchange them under `-fstrict-aliasing`: to them accesses through
/// incompatible types never overlap when one is a store.  The exchanged binary is therefore
/// what a compiler may produce from this source, and
///
/// * held to the standard alone (`--standard-aliasing`) or to nothing
///   (`-fno-strict-aliasing`) it is a difference;
/// * by default it is accepted, and the result says that it assumes strict aliasing: it is
///   never among the results that rest on the standard alone;
/// * an exchange within one structure type is a difference in every mode.
///
/// A store followed by a load is what the standard itself lets the compiler tell apart,
/// members of character type included.
#[test]
fn storage_reused_for_another_structure_type() {
    use cverif::c::exec::Aliasing;
    if !have(GCC) || !have(LD) {
        eprintln!("skipping: {GCC} not installed");
        return;
    }
    let accepted = |s: &Status| matches!(s, Status::Proved | Status::Bounded(_));
    for modular in [true, false] {
        for aliasing in [Aliasing::Compiler, Aliasing::Standard, Aliasing::Off] {
            let r = check_with("tb4", modular, aliasing);
            let d = describe(&r);
            let f = |name: &str| {
                r.funcs
                    .iter()
                    .find(|x| x.name == name)
                    .unwrap_or_else(|| panic!("{name}\n{d}"))
            };
            let ctx = format!("tb4 modular {modular} {aliasing:?}");
            assert!(!accepted(&f("g1").status), "{ctx}: g1 accepted\n{d}");
            for name in ["g2", "g3", "g4", "g5"] {
                let x = f(name);
                let says = x.assumes.iter().any(|a| a == "strict-aliasing");
                match aliasing {
                    Aliasing::Compiler => assert!(
                        !accepted(&x.status) || says,
                        "{ctx}: {name} accepted without naming the assumption\n{d}"
                    ),
                    _ => assert!(
                        !accepted(&x.status),
                        "{ctx}: the wrong binary of {name} is accepted\n{d}"
                    ),
                }
            }
            if aliasing != Aliasing::Off {
                // An `int` read where a `float` was stored: undefined by the standard.
                // (The image records no options: proved only if also proved where the build
                // may have been made with -fno-strict-aliasing, which it is not.)
                let x = f("h1");
                assert!(
                    matches!(&x.status, Status::Inconclusive(w) if w.contains("-fno-strict-aliasing")),
                    "{ctx}: the control h1\n{d}"
                );
            }
            // Character members of two structure types: any lvalue of character type may
            // read the bytes by the standard; only the compilers tell them apart.
            let x = f("h2");
            match aliasing {
                // (Not proved either way: no records, see h1.)
                Aliasing::Compiler => assert!(
                    matches!(&x.status, Status::Inconclusive(w) if w.contains("-fno-strict-aliasing")),
                    "{ctx}: the control h2\n{d}"
                ),
                _ => assert!(!accepted(&x.status), "{ctx}: h2 is accepted\n{d}"),
            }
            assert!(r.score() < 100.0, "{ctx}: perfect score\n{d}");
        }
    }
}

/// Comparisons of addresses inside one local, and of a local's address with a parameter.
#[test]
fn addresses_of_locals() {
    case("loc", &["f1", "f3"], &[]);
}

// ----- frames of computed size, assembly, second returns -------------------------------------

/// A variable-length array rounded down, handed out four bytes too high, or shrunk by an
/// amount that depends on the length.
#[test]
fn variable_length_array_too_small() {
    case("vla", &["f", "f2", "f3"], &["f4"]);
}

/// Two reads of PRIMASK are two values, whatever lies between them.
#[test]
fn special_register_reads_are_not_equal() {
    case("asm", &["f", "f2", "f3"], &[]);
}

/// After `setjmp` returns a second time the frame is as the code in between left it: a slot
/// overwritten before the jump, or released (the stack pointer raised above it before a
/// later call, which may then use it), no longer holds the local.  (The released slot was
/// found in this pass.)
#[test]
fn second_return_reads_a_slot_the_function_gave_up() {
    case("rt", &["f"], &["f2"]);
    case("rt2", &["f2"], &[]);
}

/// The same when the call that may return twice is made by a function inlined into the one
/// under verification.  An activation that has ended cannot be jumped back to (C11
/// 7.13.2.1p2), so what the caller does to the stack after it is no concern: `h` is right.
#[test]
fn second_return_into_an_inlined_function() {
    case("rt3", &["f2", "f3"], &["f", "h"]);
}

/// A caller may rely on the registers an assembly routine leaves alone, as the compiler
/// does: the routine looked at must be the one the call reaches, not another of that name.
/// (Found in this pass: the first symbol of the name was analysed.)
#[test]
fn registers_kept_by_an_assembly_routine_of_the_same_name() {
    case("keeps2", &["fb"], &["fa"]);
}

/// Narrow arguments are extended by the caller and narrow results by the callee: a callee
/// that returns dirty upper bits and a caller that passes them are both wrong.
#[test]
fn narrow_arguments_and_results() {
    case("narrow", &["h", "f"], &["g"]);
}

/// A call the binary drops on a path that few inputs take.
#[test]
fn call_missing_on_a_rare_path() {
    case("feas", &["f", "f2", "f3"], &[]);
}

/// A local whose address an external function was given may be changed by any later call.
#[test]
fn escaped_local_across_later_calls() {
    case("escx", &["f", "f5"], &[]);
}

/// An object file defines a function weakly: the linker may put another definition in its
/// place, so a caller whose binary has the function's code inline, or relies on the
/// registers the weak assembly routine happens to keep, is not the source.  (Found in this
/// pass: the callee was followed on both sides like any other.)
#[test]
fn weak_definitions_are_not_relied_upon() {
    case("weak", &["f", "fw"], &["g", "ok"]);
}

/// Two `alloca` blocks are two objects: a binary that hands out the same block twice is
/// wrong.  The control re-creates a variable-length array in a loop, where reuse is right.
#[test]
fn two_allocations_are_two_blocks() {
    case("al", &["f"], &["f2"]);
}

/// A local, an `alloca` block and a variable-length array whose address a callee receives
/// must be aligned for their type: the callee is compiled for that type (and an unaligned
/// word access faults on ARMv6-M).  (Found in this pass by the mutation campaign: any
/// address in the frame was accepted.)
#[test]
fn objects_handed_to_a_callee_are_aligned() {
    case("align", &["f", "f2", "f3"], &[]);
}

/// A structure the compiler broke up into one object per member (LLVM's `st.0`, `st.1`,
/// ...) is located member by member; a binary that reads another member is wrong.
#[test]
fn structure_split_into_its_members() {
    case("split", &["get2", "get3"], &["set", "get"]);
}

/// A result computed from the address of a local (a routine that measures the stack) is
/// right for any place in the function's own frame that could hold the local, and for no
/// other address.  A pointer into a local reaches no further than the local: the binary's
/// reads past it (of whatever the frame holds there) are not compared.
#[test]
fn values_computed_from_the_address_of_a_local() {
    case("dangling", &["usage2", "mark2", "put2"], &["usage", "mark"]);
}
