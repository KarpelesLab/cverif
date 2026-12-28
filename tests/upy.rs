//! What verifying MicroPython taught: reduced cases of everything that went wrong on the
//! first real firmware, built with the gcc and clang firmware command lines, and an
//! opt-in run on MicroPython itself.
//!
//! The reduced cases are original code (`tests/corpus/upy_regress`), written to show the
//! same construct; none of it is copied from MicroPython.  They skip themselves when the
//! cross compilers are not installed.
//!
//! `micropython_minimal` needs a checkout of MicroPython v1.29.0 with `ports/minimal` built
//! for Cortex-M (see `scripts/micropython.sh`) and its path in `CVERIF_MICROPYTHON`.
//! Build with `OPT=-O2` as well for the two optimized firmware tests.
//!
//! ```text
//! CVERIF_MICROPYTHON=/path/to/micropython cargo test --release --test upy -- --ignored
//! ```

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{GCC_ALIASING, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const GCC: &str = "arm-none-eabi-gcc";
const CLANG: &str = "clang";

struct Toolchain {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

/// The command line typical firmware for small Cortex-M0+ parts is built with (clang).
const CLANG_FW: Toolchain = Toolchain {
    name: "clang-m0plus-ropi",
    cc: CLANG,
    flags: &[
        "-fomit-frame-pointer",
        "-momit-leaf-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mtune=cortex-m0plus",
        "-mlittle-endian",
        "-mno-unaligned-access",
        "--target=armv6m-none-eabi",
        "-fropi",
        "-fno-jump-tables",
        // (clang records its options only when told to: the tests verify builds whose
        // images say what they were built with.)
        "-grecord-command-line",
    ],
};

/// The closest gcc equivalent.
const GCC_FW: Toolchain = Toolchain {
    name: "gcc-m0plus",
    cc: GCC,
    flags: &[
        "-fomit-frame-pointer",
        "-mcpu=cortex-m0plus",
        "-mthumb",
        "-mtune=cortex-m0plus",
        "-mlittle-endian",
        "-mno-unaligned-access",
        "-fno-jump-tables",
    ],
};

/// What MicroPython's minimal port is built with.
const GCC_M4: Toolchain = Toolchain {
    name: "gcc-m4",
    cc: GCC,
    flags: &["-mthumb", "-mcpu=cortex-m4", "-msoft-float"],
};

const PROFILES: &[Toolchain] = &[GCC_FW, CLANG_FW, GCC_M4];
const LEVELS: &[&str] = &["-Os", "-O2"];

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/upy_regress")
        .join(name)
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("upy");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// Run a tool that writes `out`: to a name of its own first, so that tests running in
/// parallel never see a half-written file.
fn build(cmd: &mut Command, out: &Path) -> Result<(), String> {
    static SERIAL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let part = out.with_extension(format!("{}-{n}.part", std::process::id()));
    let o = cc_cache::output(cmd.arg("-o").arg(&part)).map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).into_owned());
    }
    std::fs::rename(&part, out).map_err(|e| e.to_string())
}

impl Toolchain {
    fn try_compile(&self, src: &Path, level: &str) -> Result<PathBuf, String> {
        let stem = src.file_stem().unwrap().to_string_lossy();
        let obj = tmp(&format!("{stem}-{}{level}.o", self.name));
        build(
            Command::new(self.cc)
                .args(self.flags)
                .args(["-std=gnu99", "-g", "-c", level])
                .arg(src),
            &obj,
        )?;
        self.linked(&obj)
    }

    /// The object `obj` linked with the library routines it calls (see `support/minilib.rs`):
    /// a firmware has their code, which is what gives their calls a meaning.
    fn linked(&self, obj: &Path) -> Result<PathBuf, String> {
        let out = obj.with_extension("linked.o");
        let part = obj.with_extension(format!("{}.linked.part", std::process::id()));
        minilib::link(self.cc, self.flags, obj, &part)?;
        std::fs::rename(&part, &out).map_err(|e| e.to_string())?;
        Ok(out)
    }

    /// The file built with `-D<define>`, as a binary that differs from its source.
    fn compile_with(&self, file: &str, level: &str, define: &str) -> PathBuf {
        self.compile_flag(file, level, &format!("-D{define}"))
    }

    /// The file built with one more compiler option.
    fn compile_flag(&self, file: &str, level: &str, flag: &str) -> PathBuf {
        let src = corpus(file);
        let stem = src.file_stem().unwrap().to_string_lossy();
        let obj = tmp(&format!(
            "{stem}-{}{level}-{}.o",
            self.name,
            flag.trim_start_matches("-D")
        ));
        build(
            Command::new(self.cc)
                .args(self.flags)
                .args(["-std=gnu99", "-g", "-c", level])
                .arg(flag)
                .arg(&src),
            &obj,
        )
        .unwrap_or_else(|e| panic!("{} failed: {e}", self.cc));
        self.linked(&obj).unwrap_or_else(|e| panic!("link failed: {e}"))
    }

    fn compile(&self, file: &str, level: &str) -> PathBuf {
        self.try_compile(&corpus(file), level)
            .unwrap_or_else(|e| panic!("{} failed: {e}", self.cc))
    }

    /// Is the compiler installed and able to generate code for this target?
    fn available(&self) -> bool {
        toolchain::available(self.cc, self.flags, self.name)
    }
}

fn check(obj: &Path, sources: &[&str], opts: Options) -> Report {
    let image = Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF");
    let files: Vec<PathBuf> = sources.iter().map(|s| corpus(s)).collect();
    // Term construction recurses deeply; use a generous stack like the CLI does.
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let copts = cverif::c::Options::for_image(&image);
            let prog = cverif::c::parse_files(&files, &copts).expect("parse C");
            // (The results of the library routines linked in are what the results that rest
            // on them name, in `modulo`.)
            let mut r = verify(&prog, &image, &opts);
            r.funcs.retain(|f| f.library.is_none());
            r
        })
        .unwrap()
        .join()
        .unwrap()
}

fn budget() -> Options {
    {
        let mut built = Options::default();
        built.work_limit = 30_000;
        built.time_limit = Duration::from_secs(900);
        built
    }
}

fn describe(r: &Report) -> String {
    let mut s = String::new();
    for f in &r.funcs {
        s.push_str(&format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()));
    }
    for d in &r.data_issues {
        s.push_str(&format!("  DATA {d}\n"));
    }
    s
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} was not verified\n{}", describe(r)))
        .status
}

/// Every function is proved except those listed, which must not be worse than bounded.
fn all_proved(r: &Report, ctx: &str, bounded: &[&str]) {
    all_proved_but(r, ctx, bounded, &[]);
}

/// The start of the reason of a function proved only where accesses through incompatible
/// types never meet: the compilers' aliasing rule beyond ISO C, which is not assumed.
const ALIASING_NOT_SURE: &str = "not_sure: proved where accesses through incompatible types never meet (the compilers' aliasing rule beyond ISO C's effective types)";

/// Not proved only because it needs the compilers' aliasing rule beyond ISO C.
fn aliasing_not_sure(s: &Status) -> bool {
    matches!(s, Status::Inconclusive(w) if w.starts_with(ALIASING_NOT_SURE))
}

/// Proved under one reading of an option the build does not record and BOUNDED under the
/// other (INCONCLUSIVE "not_sure: proved where ..., but where ...: BOUNDED: ..."): explored to
/// a bound, as a BOUNDED result is, and never a difference.
fn bounded_under_the_other(s: &Status) -> bool {
    matches!(s, Status::Inconclusive(w) if w
        .strip_prefix("not_sure: proved where ")
        .and_then(|rest| rest.split_once(", but where "))
        .and_then(|(_, other)| other.split_once(": "))
        .is_some_and(|(_, verdict)| verdict.starts_with("BOUNDED: ")))
}

/// `all_proved`, where the functions of `aliasing` may also be not_sure for want of the
/// compilers' aliasing rule beyond ISO C.
fn all_proved_but(r: &Report, ctx: &str, bounded: &[&str], aliasing: &[&str]) {
    assert!(!r.funcs.is_empty(), "{ctx}: nothing verified");
    for f in &r.funcs {
        let ok = match &f.status {
            Status::Proved => true,
            Status::Bounded(_) => bounded.contains(&f.name.as_str()),
            s if bounded_under_the_other(s) => bounded.contains(&f.name.as_str()),
            s if aliasing_not_sure(s) => aliasing.contains(&f.name.as_str()),
            _ => false,
        };
        assert!(ok, "{ctx}: unexpected results\n{}", describe(r));
    }
    assert!(r.data_issues.is_empty(), "{ctx}:\n{}", describe(r));
}

/// A call through a table of constant descriptors.  The path on which the pointer is none
/// of the program's functions is infeasible and must not be reported as a difference.
#[test]
fn calls_through_constant_tables() {
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            let r = check(&tc.compile("slots.c", level), &["slots.c"], budget());
            all_proved(&r, &format!("slots.c {} {level}", tc.name), &[]);
            // The same when every callee is followed instead of compared as a call.
            let inline = {
                let mut built = budget();
                built.modular = false;
                built
            };
            let r = check(&tc.compile("slots.c", level), &["slots.c"], inline);
            assert!(!r.has_mismatch(), "slots.c {} {level}\n{}", tc.name, describe(&r));
        }
    }
}

/// Functions that call each other: recursion, a loop back to the function's entry, a
/// callee the front end cannot model, a callee the compiler inlined, a callee that gets
/// the address of a local.
#[test]
fn calls_are_compared_as_calls() {
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            let ctx = format!("modular.c {} {level}", tc.name);
            let r = check(&tc.compile("modular.c", level), &["modular.c"], budget());
            assert!(!r.has_mismatch(), "{ctx}\n{}", describe(&r));
            for name in [
                "skip_varint",
                "sum_pair",
                "blend",
                "name_len",
                "name_str",
                "checked_add",
                "sum_triples",
            ] {
                assert_eq!(*status(&r, name), Status::Proved, "{ctx}: {name}\n{}", describe(&r));
            }
            // Recursion is proved outright where the compiler kept the calls (at -O2 GCC
            // unrolls the recursion into itself).
            if *level == "-Os" {
                assert_eq!(*status(&r, "tree_depth"), Status::Proved, "{ctx}\n{}", describe(&r));
            }
            // Loops that depend on the input, in the function itself or (clang inlines
            // skip_varint into skip_two) in a callee that has to be followed; and a
            // multiplication, which the prover may give up on.
            for name in ["skip_two", "tree_depth", "find_pool", "checked_mul"] {
                assert!(
                    matches!(
                        status(&r, name),
                        Status::Proved | Status::Bounded(_) | Status::Inconclusive(_)
                    ),
                    "{ctx}: {name}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

#[test]
fn retained_field_in_call_argument() {
    if !GCC_M4.available() {
        return;
    }
    let r = check(&GCC_M4.compile("modular.c", "-Os"), &["modular.c"], budget());
    let f = r.funcs.iter().find(|f| f.name == "process_error").unwrap();
    assert_eq!(f.status, Status::Proved, "{}", describe(&r));
    // GCC can keep `error` across `update_error_line`. The verifier should follow the
    // helper that updates the structure and still compare `format_error` as a call.
    assert!(
        f.modulo.iter().any(|(name, _)| name == "format_error"),
        "{:?}",
        f.modulo
    );
}

/// GCC keeps the counter across pop. The discrepancy is in the structure
/// handed to send, so the proof needs to follow pop and can still compare send.
#[test]
fn retained_field_in_loop_step() {
    if !GCC_M4.available() {
        return;
    }
    let file = "retained_count.c";
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], budget());
    let f = r.funcs.iter().find(|f| f.name == "drain").unwrap();
    assert_eq!(f.status, Status::Proved, "{}", describe(&r));
    assert!(f.modulo.iter().any(|(name, _)| name == "send"), "{:?}", f.modulo);
    let mutant = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], budget());
    assert!(
        matches!(status(&mutant, "drain"), Status::Mismatch(_)),
        "{}",
        describe(&mutant)
    );
}

/// Calls of the program's own `strcmp` on constant strings, which the compiler folds: the
/// binary never calls it, so the source follows it from the start.  A binary that tests
/// differently, or passes another text, is still a difference.
#[test]
fn folded_calls_of_the_programs_own_functions() {
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            let ctx = format!("folded.c {} {level}", tc.name);
            let r = check(&tc.compile("folded.c", level), &["folded.c"], budget());
            // (strcmp's own loop is not what this is about)
            all_proved(&r, &ctx, &["strcmp", "strncmp", "match_prefix"]);
            assert_eq!(*status(&r, "sum_checked"), Status::Proved, "{ctx}\n{}", describe(&r));
            for define in ["MUTANT", "MUTANT_TEXT"] {
                let r = check(&tc.compile_with("folded.c", level, define), &["folded.c"], budget());
                assert!(
                    matches!(status(&r, "sum_checked"), Status::Mismatch(_)),
                    "{ctx} {define}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

#[test]
fn empty_prefix_comparison_elided() {
    if !GCC_M4.available() {
        return;
    }
    let r = check(&GCC_M4.compile("folded.c", "-Os"), &["folded.c"], budget());
    assert_eq!(*status(&r, "strncmp"), Status::Proved, "{}", describe(&r));
    assert_eq!(*status(&r, "match_prefix"), Status::Proved, "{}", describe(&r));
}

/// The machine reads these nested fields only after the loop. The
/// induction must still check which leaf the final addition uses.
#[test]
fn chain_after_loop() {
    if !GCC_M4.available() {
        return;
    }
    let file = "chain_after_loop.c";
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], budget());
    assert_eq!(*status(&r, "tree_sum"), Status::Proved, "{}", describe(&r));
    let mutant = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], budget());
    assert!(
        matches!(status(&mutant, "tree_sum"), Status::Mismatch(_)),
        "{}",
        describe(&mutant)
    );
}

/// A record copy cannot cross a local's boundary in either direction.
/// A pointer to a whole record inside the local must still be considered.
#[test]
fn exposed_record_copy() {
    if !GCC_M4.available() {
        return;
    }
    let file = "exposed_copy.c";
    let edge = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], budget());
    let inside = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=2"), &[file], budget());
    for name in ["load_pair", "store_pair"] {
        assert_eq!(*status(&edge, name), Status::Proved, "{}", describe(&edge));
        assert!(
            matches!(status(&inside, name), Status::Mismatch(_)),
            "{}",
            describe(&inside)
        );
    }
}

/// Whole-record assignments through an external pointer preserve an unrelated
/// local, but may change a compatible member of another local.
#[test]
fn exposed_record_types() {
    if !GCC_M4.available() {
        return;
    }
    let file = "exposed_copy.c";
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], budget());
    let mutant = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=3"), &[file], budget());
    for name in ["save_pointer", "update_slot"] {
        assert_eq!(*status(&r, name), Status::Proved, "{}", describe(&r));
        assert!(
            matches!(status(&mutant, name), Status::Mismatch(_)),
            "{}",
            describe(&mutant)
        );
    }
}

/// GCC keeps the loop bound and pointer in registers across half-word
/// stores. A store may still change the table's half-word member.
#[test]
fn exposed_table() {
    if !GCC_M4.available() {
        return;
    }
    let file = "exposed_table.c";
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], budget());
    let mutant = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], budget());
    for name in ["write_table", "changed", "update_last"] {
        assert_eq!(*status(&r, name), Status::Proved, "{}", describe(&r));
        assert!(
            matches!(status(&mutant, name), Status::Mismatch(_)),
            "{}",
            describe(&mutant)
        );
    }
}

/// Subtracting an arbitrary integer from a ROM address can give an address
/// in RAM. A call between the two reads can change that byte.
#[test]
fn negative_offset_can_leave_rom() {
    if !GCC_M4.available() {
        return;
    }
    let file = "rom_offset.c";
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], budget());
    assert_eq!(*status(&r, "changed"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], budget());
    assert!(matches!(status(&r, "changed"), Status::Mismatch(_)), "{}", describe(&r));
}

/// Pick the body of an inlined loop discovered during induction when its machine
/// counterpart jumps to the test before its first iteration.
#[test]
fn rotated_spacing_loop() {
    if !GCC_M4.available() {
        return;
    }
    let file = "rotated_spacing.c";
    let obj = GCC_M4.compile_flag(file, "-Os", "-fno-reorder-blocks");
    let mut opts = budget();
    opts.work_limit = 5_000;
    let r = check(&obj, &[file], opts);
    assert_eq!(*status(&r, "complete_words"), Status::Proved, "{}", describe(&r));
}

/// The first scan needs induction. The nested helper can be unrolled to
/// its last byte. A binary which rejects that byte must still differ.
#[test]
fn unroll_short_nested_helper() {
    if !GCC_M4.available() {
        return;
    }
    let file = "short_helper.c";
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], budget());
    assert_eq!(*status(&r, "scan"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], budget());
    assert!(matches!(status(&r, "scan"), Status::Mismatch(_)), "{}", describe(&r));
}

/// Both loops branch back across a long body. The inner test reloads
/// the volatile bound from a stack slot before comparing it.
#[test]
fn rotated_loop_with_stack_bound() {
    if !GCC_M4.available() {
        return;
    }
    let file = "rotated_bound.c";
    let opts = || {
        let mut opts = budget();
        opts.work_limit = 5_000;
        opts
    };
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], opts());
    assert_eq!(*status(&r, "write_range"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], opts());
    assert!(
        matches!(status(&r, "write_range"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// A read-only call advances the event number without changing world memory.
#[test]
fn exposure_after_pure_call() {
    if !GCC_M4.available() {
        return;
    }
    let file = "exposure.c";
    for level in LEVELS {
        let r = check(&GCC_M4.compile(file, level), &[file], budget());
        for name in ["earlier", "same_call", "earlier_write", "same_call_write"] {
            assert_eq!(*status(&r, name), Status::Proved, "{level}: {}", describe(&r));
        }
        let r = check(&GCC_M4.compile_with(file, level, "MUTANT=1"), &[file], budget());
        for name in ["same_call", "same_call_write"] {
            assert!(
                matches!(status(&r, name), Status::Mismatch(_)),
                "{level}: {}",
                describe(&r)
            );
        }
    }
}

/// Ignore candidate loads through a pointer initialized after the loop.
#[test]
fn later_pointer() {
    if !GCC_M4.available() {
        return;
    }
    let file = "later_pointer.c";
    let opts = || {
        let mut opts = budget();
        opts.joins = false;
        opts.work_limit = 10_000;
        opts
    };
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], opts());
    assert_eq!(*status(&r, "sum_then_pair"), Status::Proved, "{}", describe(&r));
    // A change to the sum or to the actual dereference after the loop must fail.
    for flag in ["MUTANT=1", "MUTANT=2"] {
        let r = check(&GCC_M4.compile_with(file, "-Os", flag), &[file], opts());
        assert!(
            matches!(status(&r, "sum_then_pair"), Status::Mismatch(_)),
            "{flag}: {}",
            describe(&r)
        );
    }
}

/// At a resumed loop head the location of a local visible to a callee
/// is already known, even if the source branches on it before the next call.
#[test]
fn escaped_local_address_in_step() {
    if !GCC_M4.available() {
        return;
    }
    let file = "frame_half.c";
    let opts = || {
        let mut opts = budget();
        opts.joins = false;
        opts
    };
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], opts());
    assert_eq!(*status(&r, "scan"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], opts());
    assert!(matches!(status(&r, "scan"), Status::Mismatch(_)), "{}", describe(&r));
}

/// Both locals escape to the same call. The induction step must bind
/// both frame slots before the source branches on their relative placement.
#[test]
fn escaped_local_pair_in_step() {
    if !GCC_M4.available() {
        return;
    }
    let file = "frame_pair.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], opts.clone());
    assert_eq!(*status(&r, "scan"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], opts);
    assert!(matches!(status(&r, "scan"), Status::Mismatch(_)), "{}", describe(&r));
}

/// The path fixes the initial accumulator to zero or minus one. GCC can use
/// a signed bit-field extract, avoiding a branch before the loop.
#[test]
fn signed_digit_accumulator() {
    if !GCC_M4.available() {
        return;
    }
    let file = "signed_digit.c";
    let opts = || {
        let mut opts = budget();
        opts.joins = false;
        opts
    };
    for level in LEVELS {
        let r = check(&GCC_M4.compile(file, level), &[file], opts());
        assert_eq!(*status(&r, "decode"), Status::Proved, "{}", describe(&r));
        let r = check(&GCC_M4.compile_with(file, level, "MUTANT=1"), &[file], opts());
        assert!(matches!(status(&r, "decode"), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// The path used to choose a loop head always took the same arm. Its
/// address ties with the loop body but another path skips it entirely.
#[test]
fn tied_loop_arm() {
    if !GCC_M4.available() {
        return;
    }
    let file = "tied_arm.c";
    let opts = || {
        let mut opts = budget();
        opts.joins = false;
        opts.work_limit = 1_400;
        opts
    };
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts());
    assert_eq!(*status(&r, "walk"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], opts());
    assert!(matches!(status(&r, "walk"), Status::Mismatch(_)), "{}", describe(&r));
}

/// A small switch still has enough inner loops to make exploring whole
/// paths expensive. Cut those loops as the proof reaches them.
#[test]
fn table_cursor_dispatch() {
    if !GCC_M4.available() {
        return;
    }
    let file = "table_cursor.c";
    let opts = || {
        let mut opts = budget();
        opts.joins = false;
        opts.work_limit = 6_000;
        opts
    };
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], opts());
    assert_eq!(*status(&r, "decode"), Status::Proved, "{}", describe(&r));
    for flag in ["MUTANT=1", "MUTANT=2"] {
        let r = check(&GCC_M4.compile_with(file, "-Os", flag), &[file], opts());
        assert!(
            matches!(status(&r, "decode"), Status::Mismatch(_)),
            "{flag}: {}",
            describe(&r)
        );
    }
}

/// The word the entry test pins to zero also initializes the pointer
/// that the machine code updates when it sees a matching item.
#[test]
fn pinned_pointer() {
    if !GCC_M4.available() {
        return;
    }
    let file = "pinned_pointer.c";
    let opts = || {
        let mut opts = budget();
        opts.joins = false;
        opts.work_limit = 5_000;
        opts
    };
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], opts());
    assert_eq!(*status(&r, "find_value"), Status::Proved, "{}", describe(&r));
    // The second mutant agrees until two different items match.
    for flag in ["MUTANT=1", "MUTANT=2"] {
        let r = check(&GCC_M4.compile_with(file, "-Os", flag), &[file], opts());
        assert!(
            matches!(status(&r, "find_value"), Status::Mismatch(_)),
            "{flag} {}",
            describe(&r)
        );
    }
}

/// A zero-based local number in a nested loop must be advanced exactly
/// once per matching name, including when the matches are in different rows.
#[test]
fn capture_slots() {
    if !GCC_M4.available() {
        return;
    }
    let file = "capture_slots.c";
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], budget());
    assert_eq!(*status(&r, "assign_slots"), Status::Proved, "{}", describe(&r));
    for flag in ["MUTANT=1", "MUTANT=2"] {
        let r = check(&GCC_M4.compile_with(file, "-Os", flag), &[file], budget());
        assert!(
            matches!(status(&r, "assign_slots"), Status::Mismatch(_)),
            "{flag} {}",
            describe(&r)
        );
    }
}

/// Copies of a pointer on entry must leave room to guess that a pointer
/// selected on one of two paths is nonnull after dereferencing it.
#[test]
fn live_pointer() {
    if !GCC_M4.available() {
        return;
    }
    let file = "live_pointer.c";
    let opts = || {
        let mut opts = budget();
        opts.joins = false;
        opts.work_limit = 6_000;
        opts
    };
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], opts());
    let mutant = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], opts());
    for name in ["sum_live", "sum_maybe"] {
        assert_eq!(*status(&r, name), Status::Proved, "{}", describe(&r));
        assert!(
            matches!(status(&mutant, name), Status::Mismatch(_)),
            "{}",
            describe(&mutant)
        );
    }
}

/// GCC tests a backwards pointer scan for equality with start - 1.
#[test]
fn predecrement_bound() {
    if !GCC_M4.available() {
        return;
    }
    let file = "predecrement.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "tail"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], opts);
    assert!(matches!(status(&r, "tail"), Status::Mismatch(_)), "{}", describe(&r));
}

/// GCC tests a descending signed index for -1 in an inlined loop.
#[test]
fn reverse_scan() {
    if !GCC_M4.available() {
        return;
    }
    let file = "reverse_scan.c";
    let opts = || {
        let mut opts = budget();
        opts.joins = false;
        opts.work_limit = 10_000;
        opts
    };
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], opts());
    assert_eq!(*status(&r, "find"), Status::Proved, "{}", describe(&r));
    // The second mutant agrees until two different items match.
    for flag in ["MUTANT=1", "MUTANT=2"] {
        let r = check(&GCC_M4.compile_with(file, "-Os", flag), &[file], opts());
        assert!(
            matches!(status(&r, "find"), Status::Mismatch(_)),
            "{flag} {}",
            describe(&r)
        );
    }
}

/// A register the entry test pins to zero becomes the loop counter.
#[test]
fn pinned_scratch_register_index() {
    if !GCC_M4.available() {
        return;
    }
    let file = "pinned_index.c";
    let opts = || {
        let mut opts = budget();
        opts.joins = false;
        opts.work_limit = 8_000;
        opts
    };
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], opts());
    assert_eq!(*status(&r, "copy_words"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], opts());
    assert!(
        matches!(status(&r, "copy_words"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );

    // The blind sample can exceed the step limit before it reaches
    // the return. Guided sampling can still find a loop cut whose
    // base and step fit the same limit.
    let mut short = opts();
    short.limits.max_steps = 50;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], short.clone());
    assert_eq!(*status(&r, "copy_words"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], short);
    assert!(
        matches!(status(&r, "copy_words"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// Decode the argument counts, then keep the loop index bounded by their
/// unsigned sum even when the binary only checks equality at the loop head.
#[test]
fn unsigned_sum_bound() {
    if !GCC_M4.available() {
        return;
    }
    let file = "sum_bound.c";
    let opts = || {
        let mut opts = budget();
        opts.joins = false;
        opts.work_limit = 8_000;
        opts
    };
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], opts());
    assert_eq!(*status(&r, "skip_args"), Status::Proved, "{}", describe(&r));
    for mutant in ["MUTANT=1", "MUTANT=2"] {
        let r = check(&GCC_M4.compile_with(file, "-Os", mutant), &[file], opts());
        assert!(
            matches!(status(&r, "skip_args"), Status::Mismatch(_)),
            "{}",
            describe(&r)
        );
    }
}

/// A run can continue across bytes even when the first sampled iteration
/// resets it. GCC omits some tests after a partial run in the same byte.
#[test]
fn reset_run_length() {
    if !GCC_M4.available() {
        return;
    }
    let file = "free_run.c";
    let opts = || {
        let mut opts = budget();
        opts.joins = false;
        opts
    };
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts());
    assert_eq!(*status(&r, "reserve"), Status::Proved, "{}", describe(&r));
    for mutant in ["MUTANT=1", "MUTANT=2"] {
        let r = check(&GCC_M4.compile_with(file, "-O2", mutant), &[file], opts());
        assert!(matches!(status(&r, "reserve"), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// A switch arm can be a backward branch while the join every
/// iteration passes is reached by jumping forward.
#[test]
fn common_header_after_switch() {
    if !GCC_M4.available() {
        return;
    }
    let file = "packed_status.c";
    let mut opts = budget();
    opts.joins = false;
    opts.certify = true;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "scan"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], opts);
    assert!(matches!(status(&r, "scan"), Status::Mismatch(_)), "{}", describe(&r));
}

/// The scan has a one-shot retry, and four exits leading to a
/// shared marking loop. Check induction on the two loop bodies.
#[test]
fn retry_before_marking_loop() {
    if !GCC_M4.available() {
        return;
    }
    let file = "queued_runs.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "scan"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], opts);
    assert!(matches!(status(&r, "scan"), Status::Mismatch(_)), "{}", describe(&r));
}

/// The first sample of the hash probe sees one occupied slot, then
/// an empty slot. GCC duplicates the empty test before the loop.
#[test]
fn guarded_probe() {
    if !GCC_M4.available() {
        return;
    }
    let file = "guarded_probe.c";
    let mut opts = budget();
    opts.joins = false;
    opts.work_limit = 12_000;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "search"), Status::Proved, "{}", describe(&r));
    for mutant in ["MUTANT=1", "MUTANT=2"] {
        let r = check(&GCC_M4.compile_with(file, "-O2", mutant), &[file], opts.clone());
        assert!(matches!(status(&r, "search"), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// GCC inlines both loops of the dictionary search into a decoder
/// with separate exits for literal bytes and packed words.
#[test]
fn nested_word_search() {
    if !GCC_M4.available() {
        return;
    }
    let file = "packed_words.c";
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], budget());
    assert_eq!(*status(&r, "unpack_words"), Status::Proved, "{}", describe(&r));
    for mutant in ["MUTANT=1", "MUTANT=2"] {
        let obj = GCC_M4.compile_with(file, "-O2", mutant);
        let r = check(&obj, &[file], budget());
        assert!(
            matches!(status(&r, "unpack_words"), Status::Mismatch(_)),
            "{}",
            describe(&r)
        );
    }
}

/// GCC can test the callback and inline it on the matching path.
/// Force that shape too, so a change to the inlined copy must be
/// caught in render even when GCC would leave the call indirect.
#[test]
fn inline_sink() {
    if !GCC_M4.available() {
        return;
    }
    let file = "inline_sink.c";
    let mut opts = budget();
    opts.limits.max_paths = 16;
    for obj in [
        GCC_M4.compile(file, "-O2"),
        GCC_M4.compile_with(file, "-O2", "EXPANDED=1"),
    ] {
        let r = check(&obj, &[file], opts.clone());
        assert_eq!(*status(&r, "render"), Status::Proved, "{}", describe(&r));
    }
    let r = check(&GCC_M4.compile_with(file, "-O2", "EXPANDED=2"), &[file], budget());
    assert_eq!(*status(&r, "callback"), Status::Proved, "{}", describe(&r));
    assert!(matches!(status(&r, "render"), Status::Mismatch(_)), "{}", describe(&r));
}

/// GCC moves the tests of the flag and digit loops to the bottom,
/// and enters the inlined conversion loop before its first test.
#[test]
fn format_dispatch() {
    if !GCC_M4.available() {
        return;
    }
    let file = "format_dispatch.c";
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], budget());
    assert_eq!(*status(&r, "render"), Status::Proved, "{}", describe(&r));
    for mutant in ["MUTANT=1", "MUTANT=2"] {
        let r = check(&GCC_M4.compile_with(file, "-O2", mutant), &[file], budget());
        assert!(matches!(status(&r, "render"), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// GCC keeps the old values of two fields and delays both writes until
/// it knows how many iterations ran. Either field can have a wrong step.
#[test]
fn held_fields() {
    if !GCC_M4.available() {
        return;
    }
    let file = "held_fields.c";
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], budget());
    assert_eq!(*status(&r, "trim"), Status::Proved, "{}", describe(&r));
    for mutant in ["CHANGE=1", "CHANGE=2"] {
        let r = check(&GCC_M4.compile_with(file, "-O2", mutant), &[file], budget());
        assert!(matches!(status(&r, "trim"), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// The guard in an inlined record reader is split across its back edges.
/// Exercise both arms, with a wrong argument to each writer in turn.
#[test]
fn record_arms() {
    if !GCC_M4.available() {
        return;
    }
    let file = "record_arms.c";
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], budget());
    assert_eq!(*status(&r, "scan"), Status::Proved, "{}", describe(&r));
    for mutant in ["CHANGE=1", "CHANGE=2"] {
        let r = check(&GCC_M4.compile_with(file, "-O2", mutant), &[file], budget());
        assert!(matches!(status(&r, "scan"), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// GCC enters both inlined digit scans at the body but branches back to
/// the digit test. Check the recurrence and the value sent after the scans.
#[test]
fn record_numbers() {
    if !GCC_M4.available() {
        return;
    }
    let file = "record_numbers.c";
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], budget());
    assert_eq!(*status(&r, "records"), Status::Proved, "{}", describe(&r));
    for mutant in ["CHANGE=1", "CHANGE=2"] {
        let r = check(&GCC_M4.compile_with(file, "-O2", mutant), &[file], budget());
        assert!(matches!(status(&r, "records"), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// GCC duplicates the result test at two call returns. Each path
/// from the earlier call to take must be checked, even after 400
/// alternatives. Disable merging to exercise the join proof directly.
#[test]
fn return_joins() {
    if !GCC_M4.available() {
        return;
    }
    let file = "return_joins.c";
    let mut opts = budget();
    opts.merge = false;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "records"), Status::Proved, "{}", describe(&r));
    for mutant in ["CHANGE=1", "CHANGE=2"] {
        let r = check(&GCC_M4.compile_with(file, "-O2", mutant), &[file], opts.clone());
        assert!(matches!(status(&r, "records"), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// Searching for loop relations between many live pairs of widened
/// bytes should not construct every possible difference.
#[test]
fn live_sums() {
    if !GCC_M4.available() {
        return;
    }
    let file = "live_sums.c";
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], budget());
    assert_eq!(*status(&r, "scan"), Status::Proved, "{}", describe(&r));
    let work = r.funcs.iter().find(|f| f.name == "scan").unwrap().work;
    assert!(work < 6000, "pair discovery used {work} work");
    let r = check(&GCC_M4.compile_with(file, "-O2", "CHANGE=1"), &[file], budget());
    assert!(matches!(status(&r, "scan"), Status::Mismatch(_)), "{}", describe(&r));
}

/// A second copy of the checkpoint starts a new iteration after recovery.
/// Reversing the second test must still reject the binary.
#[test]
fn duplicated_checkpoint() {
    if !GCC_M4.available() {
        return;
    }
    let file = "duplicated_checkpoint.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile_with(file, "-O2", "EXPANDED=1"), &[file], opts.clone());
    assert_eq!(*status(&r, "scan"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "EXPANDED=2"), &[file], opts);
    assert!(matches!(status(&r, "scan"), Status::Mismatch(_)), "{}", describe(&r));
}

/// A copied call starts a new iteration after a skipped entry. GCC
/// also keeps two pre-incremented pointers through the comparison.
#[test]
fn duplicated_scan() {
    if !GCC_M4.available() {
        return;
    }
    let file = "duplicated_scan.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile_with(file, "-O2", "EXPANDED=1"), &[file], opts.clone());
    assert_eq!(*status(&r, "scan"), Status::Proved, "{}", describe(&r));
    for mutant in ["EXPANDED=2", "EXPANDED=3"] {
        let r = check(&GCC_M4.compile_with(file, "-O2", mutant), &[file], opts.clone());
        assert!(matches!(status(&r, "scan"), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// Model a compiler expanding the call whose argument is known to
/// be odd. Following all three preceding calls would split every path.
#[test]
fn one_expanded_call() {
    if !GCC_M4.available() {
        return;
    }
    let file = "mixed_inline.c";
    let mut opts = budget();
    opts.work_limit = 500;
    opts.joins = false;
    let r = check(&GCC_M4.compile_with(file, "-O2", "EXPANDED=1"), &[file], opts.clone());
    let scan = r.funcs.iter().find(|f| f.name == "scan").unwrap();
    assert_eq!(scan.status, Status::Proved, "{}", describe(&r));
    // The three ordinary calls still depend on the separately checked item.
    assert!(scan.modulo.iter().any(|(name, _)| name == "item"), "{:?}", scan.modulo);
    let r = check(&GCC_M4.compile_with(file, "-O2", "EXPANDED=2"), &[file], opts);
    assert!(matches!(status(&r, "scan"), Status::Mismatch(_)), "{}", describe(&r));
}

/// The search and its comparison are both inlined. Keep the comparison
/// in another translation unit so GCC can expand one-byte memcmp.
#[test]
fn split_search_arms() {
    if !GCC_M4.available() {
        return;
    }
    let file = "split_search.c";
    let sources = &[file, "split_compare.c"];
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-O2"), sources, opts.clone());
    assert_eq!(*status(&r, "scan"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), sources, opts);
    assert!(matches!(status(&r, "scan"), Status::Mismatch(_)), "{}", describe(&r));
}

/// Segment proofs at joins can reuse cut points in inlined callees that
/// the initial loop induction ran out of work before it could retry.
#[test]
fn joins_with_inlined_loop() {
    if !GCC_M4.available() {
        return;
    }
    let file = "inline_joins.c";
    let mut opts = budget();
    opts.work_limit = 3_000;
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], opts.clone());
    assert_eq!(*status(&r, "read_stream"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], opts);
    assert!(
        matches!(status(&r, "read_stream"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// The loops on each side of the branch need different starting states.
/// A path through the second copy also sees the first copy's writes.
#[test]
fn disjoint_runs() {
    if !GCC_M4.available() {
        return;
    }
    let file = "disjoint_runs.c";
    let mut opts = budget();
    // Certificate checking changes the cost of finding the sample paths.
    opts.work_limit = if cverif::verify::certify_by_default() {
        40_000
    } else {
        15_000
    };
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "copy_runs"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], opts);
    assert!(
        matches!(status(&r, "copy_runs"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// The machine loops in the inlined helper branch back to the first
/// load. An empty pass never reaches that address.
#[test]
fn inlined_scans() {
    if !GCC_M4.available() {
        return;
    }
    let file = "inlined_scans.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "gather"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], opts);
    assert!(matches!(status(&r, "gather"), Status::Mismatch(_)), "{}", describe(&r));
}

/// The second scan starts where the countdown left its cursor.
/// GCC recomputes that pointer from the original base and length.
#[test]
fn cursor_scans() {
    if !GCC_M4.available() {
        return;
    }
    let file = "cursor_scans.c";
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], budget());
    assert_eq!(*status(&r, "wrapper"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], budget());
    assert!(matches!(status(&r, "wrapper"), Status::Mismatch(_)), "{}", describe(&r));
}

/// A masked flag stays clear across a loop filling the output buffer.
#[test]
fn fill_if_clear() {
    if !GCC_M4.available() {
        return;
    }
    let file = "fill_if_clear.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "fill_if_clear"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], opts);
    assert!(
        matches!(status(&r, "fill_if_clear"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// The binary reuses the original destination after walking it
/// forward and counting the remaining elements down.
#[test]
fn copy_at() {
    if !GCC_M4.available() {
        return;
    }
    let file = "copy_at.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "copy_at"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], opts);
    assert!(matches!(status(&r, "copy_at"), Status::Mismatch(_)), "{}", describe(&r));
}

/// If the first pass runs once, its test is visited twice but its body
/// only once. The next pass must get a different loop head in the binary.
#[test]
fn successive_loops() {
    if !GCC_M4.available() {
        return;
    }
    let file = "successive_loops.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], opts.clone());
    assert_eq!(*status(&r, "scan_or_fill"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], opts);
    assert!(
        matches!(status(&r, "scan_or_fill"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// A peeled first store runs on entry from the preceding scan, and only on entry.
/// The mutant writes the correct first byte but changes the next iteration.
#[test]
fn peeled_store_after_scan() {
    if !GCC_M4.available() {
        return;
    }
    let file = "peeled_store.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "mark_rest"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], opts);
    assert!(
        matches!(status(&r, "mark_rest"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// The digit pointer and buffer contents stay related across the loop that fills
/// them and the outer loop that starts the next number.
#[test]
fn backward_digit_buffer() {
    if !GCC_M4.available() {
        return;
    }
    let file = "digit_buffer.c";
    let r = check(&GCC_M4.compile(file, "-Os"), &[file], budget());
    assert_eq!(*status(&r, "print_decimal"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-Os", "MUTANT"), &[file], budget());
    assert!(
        matches!(status(&r, "print_decimal"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// The field that stayed zero on the sampled path must remain related to
/// its register on iterations taking the other branch.
#[test]
fn conditional_field_counters() {
    if !GCC_M4.available() {
        return;
    }
    let file = "field_counters.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "tally"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], opts);
    assert!(matches!(status(&r, "tally"), Status::Mismatch(_)), "{}", describe(&r));
}

/// The inlined list walk must preserve the caller's difference as well as
/// the two counts it is computed from.
#[test]
fn caller_difference() {
    if !GCC_M4.available() {
        return;
    }
    let file = "caller_difference.c";
    let mut opts = budget();
    opts.joins = false;
    if !cverif::verify::certify_by_default() {
        opts.work_limit = 5_000;
    }
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "process"), Status::Proved, "{}", describe(&r));
    for change in ["MUTANT=1", "MUTANT=2"] {
        let r = check(&GCC_M4.compile_with(file, "-O2", change), &[file], opts.clone());
        assert!(
            matches!(status(&r, "process"), Status::Mismatch(_)),
            "{change}\n{}",
            describe(&r)
        );
    }
}

/// A misaligned tagged value cannot take the loop after the call returns.
/// A different first call or a different call on a defined path still matters.
#[test]
fn loop_after_event() {
    if !GCC_M4.available() {
        return;
    }
    let file = "after_event.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "emit"), Status::Proved, "{}", describe(&r));
    for change in ["MUTANT=1", "MUTANT=2"] {
        let r = check(&GCC_M4.compile_with(file, "-O2", change), &[file], opts.clone());
        assert!(
            matches!(status(&r, "emit"), Status::Mismatch(_)),
            "{change}\n{}",
            describe(&r)
        );
    }
}

/// The entry has 256 combinations of calls and two ways to enter or skip
/// the loop. A partial traversal would miss the changed call with no flags.
#[test]
fn many_cheap_entry_paths() {
    if !GCC_M4.available() {
        return;
    }
    let file = "entry_paths.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "process"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], opts);
    assert!(matches!(status(&r, "process"), Status::Mismatch(_)), "{}", describe(&r));
}

/// The first loop path leaves a field indeterminate. A later path
/// initializes it in a helper, and GCC keeps it in a spill slot.
#[test]
fn late_spill() {
    if !GCC_M4.available() {
        return;
    }
    let file = "late_spill.c";
    let original = GCC_M4.compile(file, "-O2");
    let r = check(&original, &[file], budget());
    assert_eq!(*status(&r, "record_last"), Status::Proved, "{}", describe(&r));
    let changed = GCC_M4.compile_with(file, "-O2", "MUTANT=1");
    let r = check(&changed, &[file], budget());
    assert!(
        matches!(status(&r, "record_last"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// A pointer dereferenced before a loop is not null at its head, which the compiler relies
/// on inside it (an inline helper's test for null dropped); one only tested inside the loop
/// is not, and a binary that stops testing it after some rounds is not proved.
#[test]
fn pointers_dereferenced_before_a_loop() {
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            let ctx = format!("nonnull.c {} {level}", tc.name);
            let r = check(&tc.compile("nonnull.c", level), &["nonnull.c"], budget());
            all_proved(&r, &ctx, &[]);
            for (n, name) in [(1, "declare_all"), (2, "walk"), (3, "walk"), (4, "walk")] {
                let r = check(
                    &tc.compile_with("nonnull.c", level, &format!("MUTANT={n}")),
                    &["nonnull.c"],
                    budget(),
                );
                let st = status(&r, name);
                // (The fourth differs only from the hundredth round on: no path explored from
                // the entry gets there, and the proof by induction must not hold.)
                let ok = if n == 4 {
                    !matches!(st, Status::Proved)
                } else {
                    matches!(st, Status::Mismatch(_))
                };
                assert!(ok, "{ctx} MUTANT={n}\n{}", describe(&r));
            }
        }
    }
}

/// Fortified library calls and what the compiler knows about `snprintf`.
#[test]
fn fortified_library_calls() {
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            let r = check(&tc.compile("fortify.c", level), &["fortify.c"], budget());
            // (A fortified routine of the C library, which a distribution's compiler calls
            // with `_FORTIFY_SOURCE` on by default, has no code in the object: its callers
            // are not verified.)
            for f in &r.funcs {
                assert!(
                    f.status == Status::Proved
                        || matches!(&f.status, Status::Unsupported(m) if m.contains("_chk") && m.contains("no code of")),
                    "fortify.c {} {level}\n{}",
                    tc.name,
                    describe(&r)
                );
            }
        }
    }
}

/// A call through a pointer that the compiler guessed the target of (and runs inline after
/// testing for it), and a path the compiler ends in a trap because the source
/// dereferences a null pointer on it.
#[test]
fn guessed_targets_and_null_paths() {
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            let r = check(&tc.compile("speculate.c", level), &["speculate.c"], budget());
            let ctx = format!("speculate.c {} {level}", tc.name);
            for name in ["port_put", "put_text", "put_twice", "kind_flags"] {
                assert_eq!(*status(&r, name), Status::Proved, "{ctx}: {name}\n{}", describe(&r));
            }
            // The search loops on its input.
            assert!(
                matches!(status(&r, "init_base"), Status::Proved | Status::Bounded(_)),
                "{ctx}\n{}",
                describe(&r)
            );
        }
    }
}

/// Accesses through lvalues of different types that the compiler reorders, and side
/// effects the language leaves unordered.  The default holds the source to strict aliasing
/// the way GCC and clang implement it, and says which proofs needed that; the reorderings
/// that no rule excuses are differences in every mode.
#[test]
fn strict_aliasing_as_compilers_implement_it() {
    use cverif::c::exec::Aliasing;
    const FUNCS: [&str; 16] = [
        "trace_get",
        "bind",
        "transfer",
        "append",
        "push",
        "designator_first",
        "through_buffer",
        "two_words",
        "swap_in",
        "word_and_byte",
        "byte_then_word",
        "through_union",
        "signed_unsigned",
        "indexed_by_call",
        "deep_record",
        "deep_scalar",
    ];
    const MUTANTS: [(u32, &str); 11] = [
        (1, "two_words"),
        (2, "swap_in"),
        (3, "word_and_byte"),
        (4, "byte_then_word"),
        (5, "through_union"),
        (6, "signed_unsigned"),
        (7, "indexed_by_call"),
        (8, "designator_first"),
        (9, "through_buffer"),
        (10, "deep_record"),
        (11, "deep_scalar"),
    ];
    let mode = |aliasing| {
        let mut built = budget();
        built.aliasing = aliasing;
        built
    };
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            let ctx = format!("aliasing.c {} {level}", tc.name);
            let obj = tc.compile("aliasing.c", level);
            let r = check(&obj, &["aliasing.c"], budget());
            eprintln!("{ctx}:\n{}", describe(&r));
            // Only reordered accesses of different types rest on the compilers' model, which
            // is no longer assumed: those are not_sure (the difference shown where only ISO
            // C's effective-type rules hold), the others proved.
            for name in FUNCS {
                let s = status(&r, name);
                assert!(
                    *s == Status::Proved || (["trace_get", "bind", "transfer"].contains(&name) && aliasing_not_sure(s)),
                    "{ctx}: {name}\n{}",
                    describe(&r)
                );
            }
            // (Nothing assumed, but GCC's strict aliasing where the units record that GCC
            // built them at -Os or -O2, which turn it on: a fact read from the records.)
            let recorded = |a: &String| tc.cc == GCC && a == GCC_ALIASING;
            assert!(
                r.funcs.iter().all(|f| f.assumes.iter().all(recorded)),
                "{ctx}\n{}\n{:?}",
                describe(&r),
                r.funcs.iter().map(|f| (&f.name, &f.assumes)).collect::<Vec<_>>()
            );
            // Without it nothing is proved that should not be, and the unordered side
            // effects are still no difference: that is the standard's own rule.
            for aliasing in [Aliasing::Standard, Aliasing::Off] {
                let r = check(&obj, &["aliasing.c"], mode(aliasing));
                for name in &FUNCS[3..] {
                    assert_eq!(
                        *status(&r, name),
                        Status::Proved,
                        "{ctx} {aliasing:?}: {name}\n{}",
                        describe(&r)
                    );
                }
                assert!(r.funcs.iter().all(|f| f.assumes.is_empty()), "{ctx} {aliasing:?}");
            }
            for (n, name) in MUTANTS {
                let obj = tc.compile_with("aliasing.c", level, &format!("MUTANT={n}"));
                for aliasing in [Aliasing::Compiler, Aliasing::Standard, Aliasing::Off] {
                    let r = check(&obj, &["aliasing.c"], mode(aliasing));
                    assert!(
                        matches!(status(&r, name), Status::Mismatch(_)),
                        "{ctx} {aliasing:?}: mutant {n} in {name} not detected\n{}",
                        describe(&r)
                    );
                    for f in r.funcs.iter().filter(|f| f.name != name) {
                        assert!(
                            !matches!(f.status, Status::Mismatch(_)) || aliasing != Aliasing::Compiler,
                            "{ctx}: mutant {n} reported in {}\n{}",
                            f.name,
                            describe(&r)
                        );
                    }
                }
            }
        }
    }
    // Built without strict aliasing, the binary matches the source as written.
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        let obj = tc.compile_flag("aliasing.c", "-Os", "-fno-strict-aliasing");
        let r = check(&obj, &["aliasing.c"], mode(Aliasing::Off));
        for name in FUNCS {
            assert_eq!(
                *status(&r, name),
                Status::Proved,
                "{} -fno-strict-aliasing: {name}\n{}",
                tc.name,
                describe(&r)
            );
        }
    }
}

/// Functions with internal linkage that the compiler fits to their callers: tests narrowed
/// to the argument values that are passed, an unused argument or an unused result dropped.
/// Such a function is verified for what its callers pass, or together with them, and the
/// report says so; a function anything can call is verified for everything.
/// (One test per build, so that they run in parallel.)
fn internal_functions_fitted_to_their_callers(tc: &Toolchain, level: &str) {
    // (mutant, the functions one of which must be reported)
    const MUTANTS: [(u32, &[&str]); 12] = [
        (9, &["first_of", "nth_word"]),
        (11, &["pick"]),
        (12, &["pick", "pick_last"]),
        (10, &["note", "note_both"]),
        (1, &["emit"]),
        (2, &["emit_w1"]),
        (3, &["scale"]),
        (4, &["open_mode"]),
        (5, &["any_mode"]),
        (6, &["bumped"]),
        (7, &["unused_arg", "drop_arg"]),
        (8, &["always_five", "const_result"]),
    ];
    if !tc.available() {
        return;
    }
    for modular in [true, false] {
        let ctx = format!("specialise.c {} {level} modular={modular}", tc.name);
        let opts = || {
            let mut built = budget();
            built.modular = modular;
            built
        };
        let r = check(&tc.compile("specialise.c", level), &["specialise.c"], opts());
        // Two loops over a string, one of them in a callee that is followed.
        all_proved(&r, &ctx, &["first_of", "nth_word"]);
        // Never a condition on a function that can be entered from elsewhere.
        for f in &r.funcs {
            let fitted = [
                "emit",
                "scale",
                "scale_twice",
                "bump",
                "unused_arg",
                "always_five",
                "note",
                "pick",
            ];
            assert!(
                f.given.is_none() || fitted.contains(&f.name.as_str()),
                "{ctx}: {} is verified for some arguments only\n{}",
                f.name,
                describe(&r)
            );
        }
        // The unit has a function the front end cannot read, but nothing uses it.
        let emit = r.funcs.iter().find(|f| f.name == "emit");
        assert!(
            emit.is_none_or(|f| f.given.is_some()),
            "{ctx}: emit is not verified for its callers' arguments\n{}",
            describe(&r)
        );
        // A negated constant is a value like any other.
        let pick = r.funcs.iter().find(|f| f.name == "pick");
        assert!(
            pick.is_none_or(|f| f.given.as_ref().is_some_and(|g| g.contains("dir"))),
            "{ctx}: pick is not verified for its callers' arguments\n{}",
            describe(&r)
        );
        // Where such a function is used, nothing is known about the callers of what it
        // names (`emit`); a function it does not name keeps its own (`tally`, #262).
        let live = check(&tc.compile("specialise_live.c", level), &["specialise_live.c"], opts());
        for f in &live.funcs {
            assert!(
                f.given.is_none() || f.name == "tally",
                "{ctx}: {} fitted though a function that was not read names it\n{}",
                f.name,
                describe(&live)
            );
            let unread = f.name == "use_it";
            assert!(
                unread || matches!(f.status, Status::Proved),
                "{ctx}: {} with the unread helper in use\n{}",
                f.name,
                describe(&live)
            );
        }
        let tally = live.funcs.iter().find(|f| f.name == "tally");
        assert!(
            tally.is_none_or(|f| f.given.is_some()),
            "{ctx}: tally is not verified for its callers' arguments\n{}",
            describe(&live)
        );
        for (n, names) in MUTANTS {
            let obj = tc.compile_with("specialise.c", level, &format!("MUTANT={n}"));
            let r = check(&obj, &["specialise.c"], opts());
            let hit =
                (r.funcs.iter()).any(|f| matches!(f.status, Status::Mismatch(_)) && names.contains(&f.name.as_str()));
            assert!(hit, "{ctx}: mutant {n} not detected\n{}", describe(&r));
            // Where every callee is followed, its callers differ as well.
            for f in r.funcs.iter().filter(|_| modular) {
                let related = names.contains(&f.name.as_str());
                assert!(
                    related || !matches!(f.status, Status::Mismatch(_)),
                    "{ctx}: mutant {n} reported in {}\n{}",
                    f.name,
                    describe(&r)
                );
            }
        }
    }
}

#[test]
fn internal_functions_fitted_to_their_callers_gcc_m0plus_os() {
    internal_functions_fitted_to_their_callers(&GCC_FW, "-Os");
}

#[test]
fn internal_functions_fitted_to_their_callers_gcc_m0plus_o2() {
    internal_functions_fitted_to_their_callers(&GCC_FW, "-O2");
}

#[test]
fn internal_functions_fitted_to_their_callers_clang_m0plus_ropi_os() {
    internal_functions_fitted_to_their_callers(&CLANG_FW, "-Os");
}

#[test]
fn internal_functions_fitted_to_their_callers_clang_m0plus_ropi_o2() {
    internal_functions_fitted_to_their_callers(&CLANG_FW, "-O2");
}

#[test]
fn internal_functions_fitted_to_their_callers_gcc_m4_os() {
    internal_functions_fitted_to_their_callers(&GCC_M4, "-Os");
}

#[test]
fn internal_functions_fitted_to_their_callers_gcc_m4_o2() {
    internal_functions_fitted_to_their_callers(&GCC_M4, "-O2");
}

/// A function the source defines in an object that is not in the image (MicroPython's
/// `main.c` left out of a partial link), and one the linker may replace: calls to them are
/// compared as calls, the missing functions are listed, and a caller that differs after
/// such a call is reported.
#[test]
fn callees_whose_code_is_not_relied_upon() {
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in ["-Os", "-O2"] {
            for modular in [true, false] {
                let opts = || {
                    let mut built = budget();
                    built.modular = modular;
                    built
                };
                for (file, srcs) in [
                    ("absent_lib.c", &["absent_lib.c", "absent_app.c"][..]),
                    ("weak_callee.c", &["weak_callee.c"][..]),
                ] {
                    let ctx = format!("{file} {} {level} modular={modular}", tc.name);
                    let r = check(&tc.compile(file, level), srcs, opts());
                    all_proved(&r, &ctx, &[]);
                    if file == "absent_lib.c" {
                        for f in ["probe", "startup"] {
                            assert!(r.absent.iter().any(|a| a == f), "{ctx}: {f} not listed as absent");
                        }
                    }
                    let r = check(&tc.compile_with(file, level, "MUTANT=1"), srcs, opts());
                    for f in ["exists", "either"] {
                        assert!(
                            matches!(status(&r, f), Status::Mismatch(_)),
                            "{ctx}: mutant not detected in {f}\n{}",
                            describe(&r)
                        );
                    }
                }
            }
        }
    }
}

/// A program with its own `memcpy`, `memset` and `strlen`, whose callers the compiler built
/// against the C library's meaning of those names.
#[test]
fn own_memcpy_is_the_library_function_to_its_callers() {
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in ["-Os", "-Oz", "-O2"] {
            let level = if tc.cc == GCC && level == "-Oz" { "-O1" } else { level };
            for modular in [true, false] {
                let ctx = format!("libmem.c {} {level} modular={modular}", tc.name);
                let opts = || {
                    let mut built = budget();
                    built.modular = modular;
                    built
                };
                let r = check(&tc.compile("libmem.c", level), &["libmem.c"], opts());
                // The definitions themselves are loops.
                all_proved(&r, &ctx, &["memcpy", "memset", "strlen"]);
                for (n, name) in [
                    (1, "checked_copy"),
                    (2, "fill_packet"),
                    (3, "clear"),
                    (4, "set_text"),
                    (5, "set_text"),
                    (6, "is_empty"),
                ] {
                    let obj = tc.compile_with("libmem.c", level, &format!("MUTANT={n}"));
                    let r = check(&obj, &["libmem.c"], opts());
                    assert!(
                        matches!(status(&r, name), Status::Mismatch(_)),
                        "{ctx}: mutant {n} in {name} not detected\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// What a caller hands to a callee that is compared as a call, and what it takes back, is
/// all compared: a binary that differs in any of it is not proved, in either mode.
#[test]
fn calls_compared_as_calls_catch_differences() {
    const MUTANTS: [(u32, &str); 11] = [
        (1, "use_mix"),     // an argument is wrong
        (2, "use_mix"),     // two arguments are swapped
        (3, "use_mix"),     // another function of the same type is called
        (4, "use_store"),   // a store the callee can see comes after the call
        (5, "use_reload"),  // memory the callee may change is not read again
        (6, "use_tail"),    // the result is changed after the call
        (7, "use_many"),    // an argument on the stack is wrong
        (8, "use_wide"),    // half of a 64-bit argument is wrong
        (9, "use_pt"),      // a structure passed by value differs
        (10, "use_narrow"), // a narrow argument differs
        (11, "use_twice"),  // the call is missing
    ];
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for modular in [true, false] {
            let opts = || {
                let mut built = budget();
                built.modular = modular;
                built
            };
            let ctx = format!("calls.c {} modular={modular}", tc.name);
            let r = check(&tc.compile("calls.c", "-Os"), &["calls.c"], opts());
            all_proved(&r, &ctx, &[]);
            if modular {
                let f = r.funcs.iter().find(|f| f.name == "use_mix").unwrap();
                assert_eq!(f.modulo, [("mix".to_string(), "PROVED".to_string())], "{ctx}");
                assert!(f.unconditional, "{ctx}");
            }
            for (n, name) in MUTANTS {
                let obj = tc.compile_with("calls.c", "-Os", &format!("MUTANT={n}"));
                let r = check(&obj, &["calls.c"], opts());
                assert!(
                    matches!(status(&r, name), Status::Mismatch(_)),
                    "{ctx}: mutant {n} in {name}\n{}",
                    describe(&r)
                );
                // Out of budget the answer may be anything but a proof.
                let tiny = {
                    let mut built = opts();
                    built.work_limit = 1;
                    built
                };
                let r = check(&obj, &["calls.c"], tiny);
                assert_ne!(*status(&r, name), Status::Proved, "{ctx}: mutant {n} with no budget");
            }
        }
    }
}

/// A callee that only borrows a pointer to a local does not make the local reachable by
/// later callees; one that keeps it does, and then every store to the local counts.
#[test]
fn borrowed_and_kept_pointers() {
    const MUTANTS: [(u32, &str); 6] = [
        (1, "b_len"),  // wrong value taken from a borrowed local
        (2, "b_fill"), // wrong result after a borrowed array
        (3, "b_keep"), // wrong store to a local the callee kept a pointer to
        (4, "b_self"), // the same, the pointer found in the borrowed object itself
        (5, "b_same"), // the same, the pointer returned and kept by the caller
        (6, "b_pass"), // the same, the pointer handed on to unknown code
    ];
    let src = corpus("borrow.c");
    let prog = cverif::c::parse_files(&[src], &Default::default()).unwrap();
    let borrowed = cverif::c::borrow::borrowed_params(&prog);
    let of = |name: &str| {
        let i = prog.funcs.iter().position(|f| &*f.name == name).unwrap();
        borrowed[i].clone()
    };
    assert_eq!(of("get_data"), [true, true]);
    assert_eq!(of("fill"), [true, false]);
    assert_eq!(of("fill4"), [true]);
    assert_eq!(of("grab"), [true]);
    assert_eq!(of("keep"), [false]);
    assert_eq!(of("same"), [false]);
    assert_eq!(of("pass_on"), [false]);
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            for modular in [true, false] {
                let opts = || {
                    let mut built = budget();
                    built.modular = modular;
                    built
                };
                let ctx = format!("borrow.c {} {level} modular={modular}", tc.name);
                let r = check(&tc.compile("borrow.c", level), &["borrow.c"], opts());
                assert!(!r.has_mismatch(), "{ctx}\n{}", describe(&r));
                if modular {
                    all_proved(&r, &ctx, &["fill", "b_fill"]);
                }
                for (n, name) in MUTANTS {
                    let obj = tc.compile_with("borrow.c", level, &format!("MUTANT={n}"));
                    let r = check(&obj, &["borrow.c"], opts());
                    assert!(
                        matches!(status(&r, name), Status::Mismatch(_)),
                        "{ctx}: mutant {n} in {name}\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
}

#[test]
fn leaving_scope_by_goto_adds_no_coverage_point() {
    let src = "void use(int *); int f(int x) {
        { int y = x; use(&y); if (x) goto out; }
        out: return x;
    }";
    let points = |s| cverif::c::parse_text("jump.c", s, &Default::default()).unwrap().ncov;
    assert_eq!(points(src), points(&src.replace("goto out", "")));
}

/// A local whose block has ended is dead: the callees it was handed to can no longer use it,
/// so a later local may take its storage, and a new round of the block starts without its
/// contents.  While the block lasts, the local stays reachable and its contents compared.
#[test]
fn dead_locals_free_their_storage() {
    const MUTANTS: [(u32, &str); 8] = [
        (1, "s_live"),     // a local the callee may still reach shares storage with another
        (2, "s_scoped"),   // the local that takes the dead one's place holds a wrong value
        (3, "s_rounds"),   // the same after a loop whose body had the dead local
        (4, "s_rounds"),   // a wrong value stored into the loop body's local before a call
        (5, "s_jump_out"), // a wrong value in a slot reused after a goto
        (6, "s_jump_in"),  // wrong store to a local still live after a goto
        (7, "s_dispatch"), // wrong argument contents in a dispatch loop
        (8, "s_after"),    // read before writing through a possible alias of the result
    ];
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            let ctx = format!("scopes.c {} {level}", tc.name);
            let r = check(&tc.compile("scopes.c", level), &["scopes.c"], budget());
            all_proved(&r, &ctx, &[]);
            for (n, name) in MUTANTS {
                let obj = tc.compile_with("scopes.c", level, &format!("MUTANT={n}"));
                let r = check(&obj, &["scopes.c"], budget());
                assert!(
                    matches!(status(&r, name), Status::Mismatch(_)),
                    "{ctx}: mutant {n} in {name}\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// GCC specializes the first dispatch to a known case. Later
/// iterations can enter any of the four inner counting loops.
#[test]
fn peeled_dispatch() {
    if !GCC_M4.available() {
        return;
    }
    let file = "peeled_dispatch.c";
    let mut opts = budget();
    opts.work_limit = 8_000;
    let original = GCC_M4.compile(file, "-O2");
    let r = check(&original, &[file], opts.clone());
    assert_eq!(*status(&r, "scan_steps"), Status::Proved, "{}", describe(&r));
    let changed = GCC_M4.compile_with(file, "-O2", "MUTANT=1");
    let r = check(&changed, &[file], opts);
    assert!(
        matches!(status(&r, "scan_steps"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// The empty validation loop jumps back to the call after it. A
/// proposed cut there can stop the source before a call to reject.
/// Changing the evaluation order would move the load of args[1]
/// before mark, which may modify the array.
#[test]
fn preserve_order_at_misplaced_cut() {
    if !GCC_M4.available() {
        return;
    }
    let file = "cut_order.c";
    let original = GCC_M4.compile(file, "-O2");
    let r = check(&original, &[file], budget());
    assert_eq!(*status(&r, "make_record"), Status::Proved, "{}", describe(&r));
    let changed = GCC_M4.compile_with(file, "-O2", "MUTANT=1");
    let r = check(&changed, &[file], budget());
    assert!(
        matches!(status(&r, "make_record"), Status::Mismatch(why) if why.contains("mark")),
        "{}",
        describe(&r)
    );
}

/// A loop over a suffix has an object-size bound on its iteration count.
#[test]
fn relative_loop_array_bounds() {
    if !GCC_M4.available() {
        return;
    }
    let file = "relative_loop_bounds.c";
    let original = GCC_M4.compile(file, "-O2");
    let r = check(&original, &[file], budget());
    assert_eq!(*status(&r, "suffix_sum"), Status::Proved, "{}", describe(&r));
    let changed = GCC_M4.compile_with(file, "-O2", "MUTANT=1");
    let r = check(&changed, &[file], budget());
    assert!(
        matches!(status(&r, "suffix_sum"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// The compiler folds a comparison of a field whose value survives a loop that
/// updates another field. The loop proof needs to retain the stored pointer.
#[test]
fn stable_world_cells_in_loop_proofs() {
    if !GCC_M4.available() {
        return;
    }
    let file = "stable_loop_cells.c";
    let original = GCC_M4.compile(file, "-Os");
    let r = check(&original, &[file], budget());
    assert_eq!(*status(&r, "set_and_check"), Status::Proved, "{}", describe(&r));
    let changed = GCC_M4.compile_with(file, "-Os", "MUTANT=1");
    let r = check(&changed, &[file], budget());
    assert!(
        matches!(status(&r, "set_and_check"), Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
}

/// The general symbolic tests can run out of paths before reaching a
/// difference. Exercise the same bodies on inputs that reach the bad step.
#[test]
fn concrete_loop_mutations() {
    if !GCC_M4.available() {
        return;
    }
    let file = "loop_witnesses.c";
    let cases = [
        (1, "push_operand"),
        (2, "push_constant"),
        (3, "sum_long_table"),
        (7, "long_operand"),
    ];
    let mut opts = budget();
    opts.only = cases.iter().map(|&(_, name)| name.into()).collect();
    let clean = check(&GCC_M4.compile(file, "-Os"), &[file], opts);
    for (mutant, name) in cases {
        assert_eq!(*status(&clean, name), Status::Proved, "{}", describe(&clean));
        let changed = GCC_M4.compile_with(file, "-Os", &format!("MUTANT={mutant}"));
        let mut opts = budget();
        opts.only = vec![name.into()];
        let r = check(&changed, &[file], opts);
        assert!(matches!(status(&r, name), Status::Mismatch(_)), "{}", describe(&r));
    }
}

/// A loop after a store through a pointer argument: in every round, the pointer is still apart
/// from what the loop reads where the code before the loop showed it to be (`loops::
/// input_facts`), and a binary that differs where it is not is still a difference.
#[test]
fn what_the_inputs_are_holds_in_every_round() {
    use cverif::c::exec::Aliasing;
    // (mutant, function, aliasing rules, whether the difference is found rather than only
    // not proved)
    const MUTANTS: [(u32, &str, &[Aliasing], bool); 4] = [
        // the length read before the store: only the rules on types rule out the overlap
        (1, "stats_static", &[Aliasing::Off], true),
        // a wrong constant in a local table
        (2, "stats_local", &[Aliasing::Compiler], true),
        // a difference far into the loop, beyond the paths explored
        (3, "stats_sum", &[Aliasing::Compiler], false),
        // the store moved after the reads of bytes that may be its own
        (4, "stats_param", &[Aliasing::Compiler, Aliasing::Standard], true),
    ];
    let mode = |aliasing| {
        let mut built = budget();
        built.aliasing = aliasing;
        built
    };
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            let ctx = format!("inputs.c {} {level}", tc.name);
            let r = check(&tc.compile("inputs.c", level), &["inputs.c"], budget());
            // (clang -O2 unrolls the loops over the table: proved with a larger budget)
            let bounded: &[&str] = match (tc.cc, *level) {
                (CLANG, "-O2") => &["stats_static", "stats_local"],
                _ => &[],
            };
            eprintln!("{ctx}:\n{}", describe(&r));
            // (`stats_param` stores through a parameter between reads of bytes that may be
            // its own: told apart only by the compilers' aliasing rule beyond ISO C.)
            all_proved_but(&r, &ctx, bounded, &["stats_param"]);
            for (n, name, modes, found) in MUTANTS {
                let found = found && !bounded.contains(&name);
                let obj = tc.compile_with("inputs.c", level, &format!("MUTANT={n}"));
                for &aliasing in modes {
                    let r = check(&obj, &["inputs.c"], mode(aliasing));
                    // (A wrong entry of the local table may be reported as unsupported: the
                    // source's read of it at an index it does not bound syntactically has the
                    // never-written bytes past its end as a choice, see `prove_eq`.)
                    let s = status(&r, name);
                    assert!(
                        matches!(s, Status::Mismatch(_))
                            || (n == 2 && matches!(s, Status::Unsupported(_)))
                            || (!found && matches!(s, Status::Bounded(_))),
                        "{ctx} {aliasing:?}: mutant {n} in {name}\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// A callee whose source never returns zero: a caller's compiler that sees it drops the test
/// of the result, and so does the comparison of the call.  A callee that may return zero
/// gives nothing of the kind.
#[test]
fn results_never_zero() {
    let src = corpus("results.c");
    let prog = cverif::c::parse_files(&[src], &Default::default()).unwrap();
    let nz = cverif::c::results::nonzero_results(&prog, &[], &[], &[]);
    let of = |name: &str| nz[prog.funcs.iter().position(|f| &*f.name == name).unwrap()];
    for name in ["size_of", "nz_const", "nz_both_sides", "nz_loop_kept"] {
        assert!(of(name), "{name}");
    }
    for name in [
        "size_or_zero",
        "nz_param",
        "nz_retested",
        "nz_one_side",
        "nz_addressed",
        "nz_loop",
        "nz_narrowed",
        "nz_twice",
        "copy_back",
    ] {
        assert!(!of(name), "{name}");
    }
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            let ctx = format!("results.c {} {level}", tc.name);
            let r = check(&tc.compile("results.c", level), &["results.c"], budget());
            for name in ["size_of", "size_or_zero", "copy_back", "copy_back_zero"] {
                assert_eq!(*status(&r, name), Status::Proved, "{ctx}: {name}\n{}", describe(&r));
            }
            // The binary's caller relies on a callee that never returns zero; the source's
            // callee may.
            let r = check(
                &tc.compile_with("results.c", level, "MUTANT=1"),
                &["results.c"],
                budget(),
            );
            assert_ne!(
                *status(&r, "copy_back_zero"),
                Status::Proved,
                "{ctx}: mutant 1\n{}",
                describe(&r)
            );
            let r = check(
                &tc.compile_with("results.c", level, "MUTANT=2"),
                &["results.c"],
                budget(),
            );
            assert!(
                matches!(status(&r, "copy_back"), Status::Mismatch(_)),
                "{ctx}: mutant 2\n{}",
                describe(&r)
            );
        }
    }
}

/// A callee whose source returns one of a few values: a caller's compiler that sees it fits
/// its tests of the result to those values (GCC turns `r >= 0` into `r != -1`, clang and GCC
/// `ret & 0x100` into `ret == 0x100`), and so does the comparison of the call.  A binary
/// built from a callee that returns fewer values than its source is not proved.
#[test]
fn results_among_values() {
    let src = corpus("result_ranges.c");
    let prog = cverif::c::parse_files(&[src], &Default::default()).unwrap();
    let sets = cverif::c::results::result_ranges(&prog, &[], &[], &[]);
    let of = |name: &str| sets[prog.funcs.iter().position(|f| &*f.name == name).unwrap()].clone();
    for (name, want) in [
        ("step", vec![(-1, 5)]),
        ("step_wide", vec![(-2, 5), (9, 9)]),
        ("run_one", vec![(0, 1), (256, 256)]),
        ("r_consts", vec![(-1, -1), (7, 7)]),
        ("r_tested", vec![(0, 0), (3, 9), (20, 20)]),
        ("r_loop_kept", vec![(1, 3)]),
        ("r_widened", vec![(4, 4), (200, 200)]),
        ("r_converted", vec![(-3, 3), (9, 9)]),
        ("native_bases", vec![(0, 1)]),
        ("r_subtract", vec![(5, 8), (12, 12)]),
    ] {
        assert_eq!(of(name), want, "{name}");
    }
    for name in [
        "r_param",
        "r_and_false",
        "r_assigned_in_test",
        "r_retested",
        "r_addressed",
        "r_loop",
        "r_twice",
        "r_narrowed",
        "r_unsigned_compare",
        "r_unset",
        "r_wrap",
    ] {
        assert_eq!(of(name), vec![], "{name}");
    }
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            let ctx = format!("result_ranges.c {} {level}", tc.name);
            let r = check(&tc.compile("result_ranges.c", level), &["result_ranges.c"], budget());
            for name in [
                "step",
                "pump",
                "step_wide",
                "pump_wide",
                "run_one",
                "repl",
                "run_wide",
                "repl_wide",
                "native_bases",
                "check_bases",
            ] {
                assert_eq!(*status(&r, name), Status::Proved, "{ctx}: {name}\n{}", describe(&r));
            }
            // The binary's caller relies on a callee that never returns -2; the source's
            // callee may.  (clang does not fit this caller to its callee's results: its
            // binary is the source's caller then.)
            if tc.cc == GCC {
                let r = check(
                    &tc.compile_with("result_ranges.c", level, "MUTANT=1"),
                    &["result_ranges.c"],
                    budget(),
                );
                assert_ne!(
                    *status(&r, "pump_wide"),
                    Status::Proved,
                    "{ctx}: mutant 1\n{}",
                    describe(&r)
                );
            }
            // The binary's caller relies on a callee that returns no value with 0x100 set
            // but 0x100; the source's callee may return 0x101.
            let r = check(
                &tc.compile_with("result_ranges.c", level, "MUTANT=2"),
                &["result_ranges.c"],
                budget(),
            );
            assert_ne!(
                *status(&r, "repl_wide"),
                Status::Proved,
                "{ctx}: mutant 2\n{}",
                describe(&r)
            );
        }
    }
}

/// A function of another translation unit is a possible target of a call through a
/// pointer even though that unit has a type of its own for the structure in its signature.
/// A pointer to such a structure may also name a global or a subobject in that unit.
#[test]
fn compatible_types_across_units() {
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for mutant in 0..=3 {
            let a = if mutant == 0 {
                tc.compile("compat_a.c", "-Os")
            } else {
                tc.compile_with("compat_a.c", "-Os", &format!("MUTANT={mutant}"))
            };
            let objs = [a, tc.compile("compat_b.c", "-Os")];
            let linked = tmp(&format!("compat-{}-{mutant}.o", tc.name));
            if !toolchain::installed("arm-none-eabi-ld") {
                eprintln!("skipping: arm-none-eabi-ld is not installed");
                return;
            }
            build(Command::new("arm-none-eabi-ld").arg("-r").args(&objs), &linked)
                .unwrap_or_else(|e| panic!("arm-none-eabi-ld -r failed: {e}"));
            for modular in [true, false] {
                let r = check(&linked, &["compat_a.c", "compat_b.c"], {
                    let mut built = budget();
                    built.modular = modular;
                    built
                });
                let ctx = format!("compat {} mutant={mutant} modular={modular}\n{}", tc.name, describe(&r));
                if mutant != 0 {
                    assert!(matches!(status(&r, "job_kind"), Status::Mismatch(_)), "{ctx}");
                    assert!(matches!(status(&r, "dispatch"), Status::Mismatch(_)), "{ctx}");
                    continue;
                }
                assert_eq!(*status(&r, "job_kind"), Status::Proved, "{ctx}");
                if modular {
                    assert_eq!(*status(&r, "dispatch"), Status::Proved, "{ctx}");
                } else {
                    // `dispatch` has the type too: following every target recurses.
                    assert!(
                        matches!(status(&r, "dispatch"), Status::Proved | Status::Bounded(_)),
                        "{ctx}"
                    );
                }
            }
        }
    }
}

/// Two translation units sharing a header with inline definitions, a statically
/// initialised flexible array member, a structure initialised from a call into the other
/// unit, directives inside macro arguments, an attribute statement and the compiler's
/// predefined macros.
#[test]
fn headers_shared_between_units() {
    for tc in PROFILES.iter().filter(|tc| tc.available()) {
        for level in LEVELS {
            let objs = [tc.compile("frontend_a.c", level), tc.compile("frontend_b.c", level)];
            let linked = tmp(&format!("frontend-{}{level}.o", tc.name));
            if !toolchain::installed("arm-none-eabi-ld") {
                eprintln!("skipping: arm-none-eabi-ld is not installed");
                return;
            }
            build(Command::new("arm-none-eabi-ld").arg("-r").args(&objs), &linked)
                .unwrap_or_else(|e| panic!("arm-none-eabi-ld -r failed: {e}"));
            let r = check(&linked, &["frontend_a.c", "frontend_b.c"], budget());
            let ctx = format!("frontend {} {level}", tc.name);
            all_proved(&r, &ctx, &[]);
            for name in [
                "use_inlines_a",
                "use_inlines_b",
                "table_cell",
                "span_len",
                "pick",
                "classify",
                "add32",
            ] {
                assert_eq!(*status(&r, name), Status::Proved, "{ctx}: {name}");
            }
            assert!(r.data_checked > 0, "{ctx}: no initialised object was compared");
        }
    }
}

/// A source file the front end cannot parse is left out; the others are still verified.
#[test]
fn unparsable_file_does_not_stop_the_run() {
    let bad = tmp("unparsable.c");
    std::fs::write(
        &bad,
        "int fine(void) { return 1; }\nint broken(int x) { return x; }\nint 5x;\n",
    )
    .unwrap();
    let files = [corpus("slots.c"), bad.clone(), corpus("modular.c")];
    let (prog, skipped) = cverif::c::parse_files_lenient(&files, &Default::default()).expect("parse");
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].0, bad);
    assert!(skipped[0].1.contains("unparsable.c:3"), "{}", skipped[0].1);
    // Nothing of the failed unit is kept, not even what came before the error.
    assert!(!prog.funcs.iter().any(|f| &*f.name == "fine"));
    for name in ["measure", "tree_depth"] {
        assert!(
            prog.funcs.iter().any(|f| &*f.name == name && f.body.is_some()),
            "{name}"
        );
    }
    assert_eq!(prog.units.len(), 2);
}

/// The compiler's predefined macros follow the compiler that built the binary: `int32_t`
/// is `long` for arm-none-eabi-gcc and `int` for clang.
#[test]
fn predefined_macros_follow_the_compiler() {
    use cverif::c::target::{Compiler, Target};
    for tc in [GCC_FW, CLANG_FW].iter().filter(|tc| tc.available()) {
        let obj = tc.compile("frontend_b.c", "-Os");
        let image = Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF");
        let t = Target::for_image(&image);
        let text = t.predefines();
        let last = |name: &str| {
            let key = format!("#define {name} ");
            text.lines()
                .rev()
                .find_map(|l| l.strip_prefix(&key))
                .map(str::to_string)
        };
        match t.compiler {
            Compiler::Gcc(major, ..) => {
                assert_eq!(tc.cc, GCC);
                assert_eq!(last("__GNUC__"), Some(major.to_string()));
                assert_eq!(last("__INT32_TYPE__").as_deref(), Some("long int"));
            }
            Compiler::Clang(major, ..) => {
                assert_eq!(tc.cc, CLANG);
                assert_eq!(last("__clang_major__"), Some(major.to_string()));
                assert_eq!(last("__INT32_TYPE__").as_deref(), Some("int"));
            }
            _ => panic!("{}: compiler not recognised", tc.name),
        }
        assert!(t.thumb1, "{}: Cortex-M0+ is Thumb-1 only", tc.name);
        assert!(!text.lines().any(|l| l == "#define __thumb2__ 1"));
        // GCC records its command line in the debug information; clang only its version,
        // unless built to record it too (Ubuntu's and Gentoo's do: "Ubuntu clang version
        // 21.1.8 (6ubuntu1) /usr/lib/llvm-21/bin/clang -fomit-frame-pointer ...").  Without a
        // record what its options decide is not known (`--options` says); with one it is
        // that record's reading, or still unknown where another producer string found in the
        // image ("clang version 22.1.8" of `.comment`) does not record its options.
        let records = (image.units.iter()).any(|u| u.producer.contains(" -"));
        let decided = tc.cc == GCC || (records && t.optimize.is_some());
        if decided {
            assert_eq!(t.optimize, Some(true), "{}", tc.name);
            assert!(t.optimize_size, "{}", tc.name);
            assert_eq!(t.stdc_version, Some(199901), "{}", tc.name);
            assert!(text.contains("#define __OPTIMIZE__ 1"), "{}", tc.name);
        } else {
            assert!(t.undecided().iter().any(|u| u.0 == "__OPTIMIZE__"), "{}", tc.name);
            let given = t.with_command_line(&["-Os", "-std=c99"]);
            assert!(given.predefines().contains("#define __OPTIMIZE__ 1"), "{}", tc.name);
        }
    }
}

// ----- MicroPython itself -------------------------------------------------------------

/// The sources of `ports/minimal` as its Makefile compiles them, from the dependency
/// files the build leaves behind (`*.P`).
fn micropython_sources(port: &Path, build: &Path) -> Vec<PathBuf> {
    let mut deps = Vec::new();
    let mut stack = vec![build.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for ent in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = ent.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|e| e == "P" || e == "d") {
                deps.push(p);
            }
        }
    }
    // Match scripts/micropython.sh. The order of translation units
    // affects term numbering and the work spent in the solver.
    deps.sort();
    let mut seen = std::collections::HashSet::new();
    deps.into_iter()
        .filter_map(|dep| {
            // "build/py/gc.o: ../../py/gc.c ../../py/gc.h ..." (continued lines).
            let text = std::fs::read_to_string(dep).ok()?;
            let src = text.split_whitespace().skip(1).find(|w| w.ends_with(".c"))?;
            seen.insert(src.to_owned()).then(|| port.join(src))
        })
        .collect()
}

/// MicroPython's minimal port for Cortex-M4 (`make CROSS=1`), with the build's own flags.
fn verify_minimal(build_dir: &str, work_limit: u64) -> Option<Report> {
    let Some(root) = std::env::var_os("CVERIF_MICROPYTHON").map(PathBuf::from) else {
        eprintln!("skipping: CVERIF_MICROPYTHON is not set");
        return None;
    };
    let port = root.join("ports/minimal");
    let build = port.join(build_dir);
    if build_dir == "build_O2" && !build.is_dir() {
        eprintln!(
            "skipping: run scripts/micropython.sh with OPT=-O2 to create {}",
            build.display()
        );
        return None;
    }
    let elf = build.join("firmware.elf");
    // As in scripts/micropython.sh, supply the port's flags for units
    // whose command lines the linked image does not record.
    let mut flags = vec!["-std=c99".into(), "-Os".into()];
    if build_dir == "build_O2" {
        flags.push("-O2".into());
    }
    let bytes = std::fs::read(&elf).unwrap_or_else(|e| panic!("{}: {e}", elf.display()));
    let image = Image::from_elf(&bytes).expect("load ELF");
    let files = micropython_sources(&port, &build);
    assert!(
        files.len() > 100,
        "only {} sources found under {}",
        files.len(),
        port.display()
    );
    // The compiler's own header directories, as the build used them.
    let mut include_dirs = vec![port.clone(), root.clone(), build];
    let fortify = cc_fortify_level();
    if let Ok(o) = Command::new(GCC).args(["-E", "-Wp,-v", "-xc", "/dev/null"]).output() {
        let err = String::from_utf8_lossy(&o.stderr);
        include_dirs.extend(
            err.lines()
                .skip_while(|l| !l.starts_with("#include <...>"))
                .skip(1)
                .take_while(|l| l.starts_with(' '))
                .map(|l| PathBuf::from(l.trim())),
        );
    }
    let mut defines = vec![
        ("NDEBUG".to_string(), "1".to_string()),
        ("MICROPY_ROM_TEXT_COMPRESSION".to_string(), "1".to_string()),
    ];
    if let Some(level) = fortify {
        defines.push(("_FORTIFY_SOURCE".into(), level));
    }
    let r = std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let copts = {
                let mut built = cverif::c::Options::for_image(&image);
                built.command_line = Some(flags);
                built.include_dirs = include_dirs;
                built.defines = defines;
                built
            };
            let (prog, skipped) = cverif::c::parse_files_lenient(&files, &copts).expect("parse");
            assert!(skipped.is_empty(), "sources that no longer parse: {skipped:?}");
            let opts = {
                let mut built = budget();
                built.work_limit = work_limit;
                // The certified optimized run gives each function over
                // twice the default work. Allow that work to finish on
                // a shared runner, including attempts that precede a retry.
                if work_limit > Options::default().work_limit {
                    built.time_limit = Duration::from_secs(1800);
                }
                built.jobs = 4;
                built
            };
            verify(&prog, &image, &opts)
        })
        .unwrap()
        .join()
        .unwrap();
    let count = |p: fn(&Status) -> bool| r.funcs.iter().filter(|f| p(&f.status)).count();
    let proved = count(|s| matches!(s, Status::Proved));
    eprintln!(
        "micropython minimal ({build_dir}, {work_limit} work): {} functions, {proved} proved, {} bounded, {} inconclusive, {} unsupported; \
         source {:.1}%, binary {:.1}%",
        r.funcs.len(),
        count(|s| matches!(s, Status::Bounded(_))),
        count(|s| matches!(s, Status::Inconclusive(_))),
        count(|s| matches!(s, Status::Unsupported(_))),
        100.0 * r.src_coverage(),
        100.0 * r.bin_coverage(),
    );
    let mismatches: Vec<String> = r
        .funcs
        .iter()
        .filter(|f| matches!(f.status, Status::Mismatch(_)))
        .map(|f| format!("{}: {}", f.name, f.status.detail()))
        .collect();
    assert!(mismatches.is_empty(), "{mismatches:#?}");
    assert!(r.data_issues.is_empty(), "{:#?}", r.data_issues);
    assert!(r.funcs.len() >= 600, "{} functions", r.funcs.len());
    if cverif::verify::certify_by_default() {
        let cert = r.cert.as_ref().expect("missing MicroPython certificate statistics");
        assert!(cert.failure.is_none(), "{:?}", cert.failure);
        assert!(cert.checked > 0, "no MicroPython UNSAT answers were checked");
        eprintln!("{}", cert.summary());
    }
    Some(r)
}

/// On the pinned GCC -Os build, every function and every callee should
/// prove at the default work limit, including the compiler and parser.
#[test]
#[ignore = "needs the pinned GCC -Os build in CVERIF_MICROPYTHON"]
fn micropython_all_functions() {
    check_all_functions("build", Options::default().work_limit);
}

/// Check the complete optimized image as well as the shorter smoke test.
/// Certifying the parser and compiler needs more work per function.
#[test]
#[ignore = "needs the pinned GCC -O2 build in CVERIF_MICROPYTHON"]
fn micropython_all_optimized_functions() {
    let work = if cverif::verify::certify_by_default() {
        1_200_000
    } else {
        Options::default().work_limit
    };
    check_all_functions("build_O2", work);
}

fn check_all_functions(build_dir: &str, work_limit: u64) {
    let Some(r) = verify_minimal(build_dir, work_limit) else {
        return;
    };
    // A function without a source match or a trusted library routine
    // can be absent from the per-function verdicts altogether.
    assert!(r.unmatched.is_empty(), "unmatched functions: {:?}", r.unmatched);
    assert!(
        r.library_trusted.is_empty(),
        "unverified library routines: {:?}",
        r.library_trusted
    );
    assert!(
        r.data_unverified.is_empty(),
        "partially checked data: {:?}",
        r.data_unverified
    );
    let missing: Vec<_> = r
        .funcs
        .iter()
        .filter(|f| !matches!(f.status, Status::Proved) || !f.unconditional)
        .map(|f| (&f.name, f.status.detail(), &f.modulo))
        .collect();
    assert!(missing.is_empty(), "{missing:#?}");
}

/// At the smaller work limit, keep the coverage floor across compiler versions.
#[test]
#[ignore = "needs a built MicroPython checkout in CVERIF_MICROPYTHON"]
fn micropython_minimal() {
    let Some(r) = verify_minimal("build", budget().work_limit) else {
        return;
    };
    let proved = r.funcs.iter().filter(|f| matches!(f.status, Status::Proved)).count();
    assert!(proved >= MICROPYTHON_PROVED, "{proved} functions proved");
    assert!(
        r.bin_coverage() >= MICROPYTHON_BINARY,
        "binary coverage {:.3}",
        r.bin_coverage()
    );
    assert!(
        r.src_coverage() >= MICROPYTHON_SOURCE,
        "source coverage {:.3}",
        r.src_coverage()
    );
}

/// The floor `micropython_minimal` holds (gcc 16, `-Os`, Cortex-M4, work limit 30000),
/// a little below what was measured so that compiler versions do not matter.
/// (Source coverage counts each definition once and only those with code in the image;
/// binary coverage counts the constants among the code that equal the source's.)
const MICROPYTHON_PROVED: usize = 630;
const MICROPYTHON_BINARY: f64 = 0.78;
const MICROPYTHON_SOURCE: f64 = 0.75;

/// These optimized loops are on the dependency paths of hundreds of
/// callers. Check them in the linked firmware, including every callee.
#[test]
#[ignore = "needs the pinned GCC -O2 build in CVERIF_MICROPYTHON"]
fn micropython_optimized() {
    // Certification also sends range queries to the SAT solver.
    let work = if cverif::verify::certify_by_default() {
        40_000
    } else {
        budget().work_limit
    };
    let Some(r) = verify_minimal("build_O2", work) else {
        return;
    };
    let missing: Vec<_> = [
        "gc_alloc",
        "gc_realloc",
        "gc_info",
        "mp_map_lookup",
        "mp_decompress_rom_string",
        "mp_vprintf",
        "str_uni_strip",
        "compile_decorated",
        "compile_for_stmt",
        "mp_repl_autocomplete",
        "mp_lexer_to_next",
    ]
    .into_iter()
    .filter_map(|name| {
        let f = r
            .funcs
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("missing {name}"));
        (!matches!(f.status, Status::Proved) || !f.unconditional)
            .then(|| format!("{name}: {:?} {:?}", f.status, f.modulo))
    })
    .collect();
    assert!(missing.is_empty(), "{missing:#?}");
}

/// `_FORTIFY_SOURCE` as this compiler defines it on its own when optimising (some
/// distributions build their compilers that way), which is then part of how the firmware
/// was built.
fn cc_fortify_level() -> Option<String> {
    let o = Command::new(GCC)
        .args(["-Os", "-dM", "-E", "-xc", "/dev/null"])
        .output()
        .ok()?;
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("#define _FORTIFY_SOURCE "))
        .map(|v| v.trim().to_string())
}

/// The same firmware without its symbol table (`build/firmware.bin`): the functions are found
/// and named from the sources, verification takes back the names it refutes, and what is
/// left has no mismatch and no wrong name among those given as proved.
#[test]
#[ignore = "needs a built MicroPython checkout in CVERIF_MICROPYTHON"]
fn micropython_stripped() {
    let Some(root) = std::env::var_os("CVERIF_MICROPYTHON").map(PathBuf::from) else {
        eprintln!("skipping: CVERIF_MICROPYTHON is not set");
        return;
    };
    let port = root.join("ports/minimal");
    let truth = Image::from_elf(&std::fs::read(port.join("build/firmware.elf")).expect("firmware.elf")).expect("ELF");
    let bin = std::fs::read(port.join("build/firmware.bin")).expect("build/firmware.bin");
    let files = micropython_sources(&port, &port.join("build"));
    let mut include_dirs = vec![port.clone(), root.clone(), port.join("build")];
    if let Ok(o) = Command::new(GCC).args(["-E", "-Wp,-v", "-xc", "/dev/null"]).output() {
        let err = String::from_utf8_lossy(&o.stderr);
        include_dirs.extend(
            err.lines()
                .skip_while(|l| !l.starts_with("#include <...>"))
                .skip(1)
                .take_while(|l| l.starts_with(' '))
                .map(|l| PathBuf::from(l.trim())),
        );
    }
    let mut defines = vec![
        ("NDEBUG".to_string(), "1".to_string()),
        ("MICROPY_ROM_TEXT_COMPRESSION".to_string(), "1".to_string()),
    ];
    if let Some(level) = cc_fortify_level() {
        defines.push(("_FORTIFY_SOURCE".into(), level));
    }
    let base = truth.segments.iter().map(|s| s.addr).min().unwrap();
    // A raw image records neither the core nor the compiler nor its options.  Without a core
    // only ARMv6-M code is executed and what the core makes the compiler predefine
    // (`__ARM_ARCH_ISA_THUMB`) is not_sure; of a compiler not known, and options not known,
    // what only they decide (`__GNUC__`, `__STDC_VERSION__`, the feature macros nothing
    // defines) is not_sure too.  Each not_sure answer is read both ways, and a function that
    // depends on more than cverif reads (and every caller of one) is not proved, which left
    // a handful of the functions proved.  They are given as a user who knows the build gives
    // them, `--cpu cortex-m4 --compiler gcc-X.Y.Z --options "..."` (the ELF's `.comment` and
    // its units' DW_AT_producer say which).
    let compiler = cverif::c::target::Target::for_image(&truth).compiler;
    assert_ne!(
        compiler,
        cverif::c::target::Compiler::Unknown,
        "the ELF names its compiler"
    );
    let command_line: Vec<String> = (truth.units.iter())
        .find(|u| u.producer.starts_with("GNU C"))
        .expect("the ELF records how its units were compiled")
        .producer
        .split_whitespace()
        .filter(|a| a.starts_with('-'))
        .map(String::from)
        .collect();
    let cpu = (command_line.iter())
        .find_map(|a| a.strip_prefix("-mcpu="))
        .expect("the ELF's units record -mcpu=")
        .to_string();
    let unaligned = truth.profile.unaligned;
    let (d, r) = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let mut dopts = cverif::discover::Options::default();
            let mut image = cverif::discover::open(&bin, base, &[], &[], &mut dopts).expect("image");
            image.profile = image.profile.declared(Some(&cpu), None).expect("--cpu");
            // (What the ELF's build attributes record of unaligned accesses, which nothing
            // on the command line gives, stands as before.)
            image.profile.unaligned = unaligned;
            // (As the command line does: what it gives, then the image's target.)
            let copts = {
                let mut built = cverif::c::Options::default();
                built.include_dirs = include_dirs;
                built.defines = defines;
                built.compiler = Some(compiler);
                built.command_line = Some(command_line);
                built.with_target(&image)
            };
            let (prog, _) = cverif::c::parse_files_lenient(&files, &copts).expect("parse");
            let opts = {
                let mut built = Options::default();
                built.jobs = 4;
                built.work_limit = 30_000;
                built
            };
            let (mut found, mut preset) = cverif::discover::discover_with_source(&image, &prog, &dopts, &opts);
            let (r, _) = cverif::discover::settle(&prog, &mut found, &mut preset, &opts);
            (found.discovery, r)
        })
        .unwrap()
        .join()
        .unwrap();
    drop(std::panic::take_hook());
    let is = |addr: u32, name: &str| {
        (truth.symbols.iter())
            .any(|s| s.addr & !1 == addr & !1 && (s.name == name || s.name.split('.').next() == Some(name)))
    };
    let named: Vec<_> = (d.matches.iter())
        .filter(|m| !matches!(m.how, "weak" | "recognised"))
        .collect();
    let right = named.iter().filter(|m| is(m.addr, &m.source)).count();
    let wrong_proved: Vec<_> = (d.matches.iter())
        .filter(|m| m.how == "proved" && !is(m.addr, &m.source))
        .map(|m| (&m.source, m.addr))
        .collect();
    let count = |p: fn(&Status) -> bool| r.funcs.iter().filter(|f| p(&f.status)).count();
    let proved = count(|s| matches!(s, Status::Proved));
    let mismatched = count(|s| matches!(s, Status::Mismatch(_)));
    eprintln!(
        "micropython stripped: {} names, {right} right; verification with them: {proved} proved, {mismatched} mismatched",
        named.len()
    );
    assert!(wrong_proved.is_empty(), "wrong names given as proved: {wrong_proved:?}");
    assert_eq!(mismatched, 0, "mismatches under names that discovery chose");
    assert!(
        right >= 380 && right * 100 >= named.len() * 97,
        "{right} of {} names right",
        named.len()
    );
    assert!(proved >= 290, "{proved} proved with the recovered table");
}

/// A halfword store through an array member can change the loop count
/// in a union, including when a separate pointer names the count.
#[test]
fn overlay_count() {
    if !GCC_M4.available() {
        return;
    }
    let file = "overlay_count.c";
    let original = check(&GCC_M4.compile(file, "-Os"), &[file], budget());
    let mutant = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], budget());
    for name in ["named", "anonymous"] {
        assert_eq!(*status(&original, name), Status::Proved, "{}", describe(&original));
        assert!(
            matches!(status(&mutant, name), Status::Mismatch(_)),
            "{}",
            describe(&mutant)
        );
    }
}

/// At a cut before ++i, count = UINT_MAX and i = UINT_MAX - 1
/// leave the loop without computing an address in the array.
#[test]
fn header_count() {
    if !GCC_M4.available() {
        return;
    }
    let file = "header_count.c";
    let original = check(&GCC_M4.compile(file, "-Os"), &[file], budget());
    let mutant = check(&GCC_M4.compile_with(file, "-Os", "MUTANT=1"), &[file], budget());
    assert_eq!(
        *status(&original, "header_count"),
        Status::Proved,
        "{}",
        describe(&original)
    );
    assert!(
        matches!(status(&mutant, "header_count"), Status::Mismatch(_)),
        "{}",
        describe(&mutant)
    );
}

/// A cast from unsigned to signed can turn a large positive index into
/// a small negative offset. No absolute size bound follows from the loop.
#[test]
fn signed_index() {
    if !GCC_M4.available() {
        return;
    }
    let file = "signed_index.c";
    let original = check(&GCC_M4.compile(file, "-O2"), &[file], budget());
    let mutant = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], budget());
    for name in ["local_count", "field_count"] {
        assert_eq!(*status(&original, name), Status::Proved, "{}", describe(&original));
        assert!(
            matches!(status(&mutant, name), Status::Mismatch(_)),
            "{}",
            describe(&mutant)
        );
    }
}

/// GCC compares a walking pointer with an end pointer calculated
/// from a field. The helper has to evaluate entries[i] on each path.
#[test]
fn field_count_in_predicate() {
    if !GCC_M4.available() {
        return;
    }
    let file = "field_count.c";
    let mut opts = budget();
    opts.joins = false;
    let r = check(&GCC_M4.compile(file, "-O2"), &[file], opts.clone());
    assert_eq!(*status(&r, "compact"), Status::Proved, "{}", describe(&r));
    let r = check(&GCC_M4.compile_with(file, "-O2", "MUTANT=1"), &[file], opts);
    assert!(matches!(status(&r, "compact"), Status::Mismatch(_)), "{}", describe(&r));
}

/// A pass over a linked list executes three inlined scans between
/// two other passes. Each scan can be empty or enter its own loop.
#[test]
fn repeated_inline_scans() {
    if !GCC_M4.available() {
        return;
    }
    let file = "repeated_inline_scans.c";
    let mut opts = budget();
    opts.joins = false;
    // -Os jumps back to the guard. -O2 branches from the test to the body.
    for opt in ["-Os", "-O2"] {
        let original = check(&GCC_M4.compile(file, opt), &[file], opts.clone());
        let mutant = check(&GCC_M4.compile_with(file, opt, "MUTANT=1"), &[file], opts.clone());
        assert_eq!(
            *status(&original, "wrapper"),
            Status::Proved,
            "{opt}: {}",
            describe(&original)
        );
        assert!(
            matches!(status(&mutant, "wrapper"), Status::Mismatch(_)),
            "{opt}: {}",
            describe(&mutant)
        );
    }
}
