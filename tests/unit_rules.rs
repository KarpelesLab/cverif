//! What one unit's build says holds of that unit's code, and of no other's.
//!
//! Strict aliasing (issue #258): a unit GCC built with the rule keeps it whatever the other
//! units of the image are (a C unit built with `-fno-strict-aliasing`, Rust code that reads
//! raw memory); an access made in code that is not under the rule may meet any other, also
//! where that code runs inside a function of a unit that is (inlined at link time).
//!
//! Callers of an internal function (issue #262): a function body the front end could not
//! read takes the fitting to their callers from the internal functions it names, not from
//! every internal function of its unit.
//!
//! Options of a function's own (issue #262): `#pragma GCC push_options`, `pop_options` and
//! `reset_options` set none, so a unit that only has those (one that includes
//! `<arm_acle.h>`) keeps what its options say for every function.
//!
//! Each image is kept here as its bytes (the compiler and options that made them are named
//! with each), so the tests need no compiler: what the units were built with is told to
//! cverif as a compilation database would, unit by unit.  The mutants are the same bytes
//! under options that give the source another meaning.

use cverif::c::ccdb;
use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};

/// GCC's own command for a unit built with its strict aliasing, and without.
const ON: &str = "arm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -Os -c";
const OFF: &str = "arm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -Os -fno-strict-aliasing -c";

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/unit_rules")
        .join(name)
}

/// The image of `words` (Thumb code, little-endian halfwords) at 0x8000 with the symbols
/// `symbols` (`nm` format), for a Cortex-M4.
fn image(words: &[u16], symbols: &str) -> Image {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut image = Image::from_raw(&bytes, 0x8000, symbols).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    image
}

/// What the run says of the program besides the functions' verdicts.
struct Run {
    report: Report,
    /// The "source read as" part about GCC's facts (`Program::gcc_facts_described`).
    facts: String,
}

/// Verify `image` against the corpus files `units`, each with the command its unit was
/// built with (as its compilation database entry gives it), or none: options not known.
fn run(image: &Image, units: &[(&str, Option<&str>)]) -> Run {
    run_by(image, units, None)
}

/// Likewise, with the compiler that built the units named as `--compiler` names it.
fn run_by(image: &Image, units: &[(&str, Option<&str>)], compiler: Option<&str>) -> Run {
    let compiler = compiler.map(|c| cverif::c::target::Compiler::parse(c).unwrap());
    let image = image.clone();
    let units: Vec<(PathBuf, Option<String>)> = (units.iter())
        .map(|(name, command)| (corpus(name), command.map(String::from)))
        .collect();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::for_image(&image);
            copts.compiler = compiler;
            for (path, command) in &units {
                if let Some(command) = command {
                    let args = ccdb::split_command(&format!("{command} {}", path.display()));
                    let unit = ccdb::unit_options(&args, path.parent().unwrap()).unwrap();
                    copts.per_file.push((path.clone(), unit));
                }
            }
            let copts = copts.with_target(&image);
            let files: Vec<PathBuf> = units.iter().map(|u| u.0.clone()).collect();
            let prog = cverif::c::parse_files(&files, &copts).expect("parse the units");
            let mut opts = Options::default();
            opts.work_limit = 30_000;
            opts.jobs = 1;
            Run {
                report: verify(&prog, &image, &opts),
                facts: prog.gcc_facts_described().unwrap_or_default(),
            }
        })
        .unwrap()
        .join()
        .unwrap()
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| {
            format!(
                "  {} {} {} {:?}",
                f.name,
                f.status.label(),
                f.status.detail(),
                f.assumes
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &(r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} missing\n{}", describe(r)))
        .status
}

#[track_caller]
fn proved(r: &Report, name: &str, what: &str) {
    let s = status(r, name);
    assert!(
        matches!(s, Status::Proved),
        "{what}: {name} is {} {}\n{}",
        s.label(),
        s.detail(),
        describe(r)
    );
}

#[track_caller]
fn mismatch(r: &Report, name: &str, what: &str) {
    let s = status(r, name);
    assert!(
        matches!(s, Status::Mismatch(_)),
        "{what}: {name} is {} {}\n{}",
        s.label(),
        s.detail(),
        describe(r)
    );
}

/// Issue #258's `drv.c`, arm-none-eabi-gcc 16.2.1 `-mcpu=cortex-m4 -mthumb -Os`: `start`
/// loads `d->sod` (0x800e) before it stores `drv.ls_fs = d` (0x8010), which is right where
/// a `struct desc` read through `d` cannot be the `struct driver` object `drv`.
fn drv() -> Image {
    image(
        &[
            0x2000, 0x4770, 0x4b09, 0x791a, 0x2a01, 0xd808, 0xb150, 0x6802, 0x6018, 0x79d2, 0x715a, 0x2202, 0x711a,
            0x2000, 0x4770, 0xf06f, 0x0003, 0x4770, 0xf06f, 0x0008, 0x4770, 0xbf00, 0x903c, 0x0000, 0x4770, 0x0000,
            0x4800, 0x4770, 0x903c, 0x0000,
        ],
        "00008000 00000004 T main\n00008004 0000002c T start\n00008030 00000002 T enable\n\
         00008034 00000008 T handle\n0000903c 00000008 b drv\n",
    )
}

/// Issue #258: a Rust function that dereferences a raw pointer, read with the program,
/// leaves the C unit GCC built with strict aliasing under GCC's rule: `start` is proved as
/// it is without the Rust file, and the run says which units are held to no rule.  The Rust
/// file alone turned the rule off for every unit, and `start` was a MISMATCH.
///
/// Mutants: the same code where the C unit's own options say `-fno-strict-aliasing`.  There
/// `d` may point to `drv` itself, the store changes `d->sod`, and the binary that read it
/// before is wrong: MISMATCH, with the Rust file and without it.
#[test]
fn rust_code_leaves_a_c_unit_its_own_rule() {
    let image = drv();
    let alone = run(&image, &[("drv.c", Some(ON))]);
    proved(&alone.report, "start", "the C unit alone");
    assert_eq!(alone.report.aliasing, "compiler");
    assert_eq!(alone.report.aliasing_untyped, None);

    let mixed = run(&image, &[("drv.c", Some(ON)), ("lib.rs", None)]);
    proved(&mixed.report, "start", "with a Rust unit that reads raw memory");
    assert_eq!(mixed.report.aliasing, "compiler");
    let said = mixed.report.aliasing_untyped.as_deref().unwrap_or_default();
    assert!(said.contains("1 of 2 units in Rust"), "{said}");
    assert!(!said.contains("-fno-strict-aliasing"), "{said}");
    // (GCC's rule is named for the C unit, as without the Rust file.)
    assert!(
        mixed.facts.contains("GCC's strict aliasing") && mixed.facts.contains("in 1 of 2 units"),
        "{}",
        mixed.facts
    );

    let off = run(&image, &[("drv.c", Some(OFF))]);
    mismatch(&off.report, "start", "-fno-strict-aliasing");
    assert_eq!(off.report.aliasing, "off");
    let off = run(&image, &[("drv.c", Some(OFF)), ("lib.rs", None)]);
    mismatch(&off.report, "start", "-fno-strict-aliasing, with the Rust unit");
    // (No unit is under a rule: the run as a whole has none.)
    assert_eq!(off.report.aliasing, "off");
    assert_eq!(off.report.aliasing_untyped, None);
    assert!(!off.facts.contains("GCC's strict aliasing"), "{}", off.facts);
}

/// The command line's report of the same run: `start` is PROVED, the "source read as" line
/// names GCC's strict aliasing for the C unit, and the "aliasing" line says which units'
/// code is held to no rule (the Rust unit) instead of "no type-based assumption" for the
/// whole run; so does the JSON report.  With the C unit built with `-fno-strict-aliasing`
/// no unit is under a rule, and the line says that.
#[test]
fn the_report_says_which_units_are_held_to_no_rule() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("unit_rules");
    std::fs::create_dir_all(&dir).unwrap();
    let image = drv();
    let seg = &image.segments[0];
    std::fs::write(dir.join("drv.bin"), &seg.data).unwrap();
    std::fs::write(
        dir.join("drv.sym"),
        "00008000 00000004 T main\n00008004 0000002c T start\n00008030 00000002 T enable\n\
         00008034 00000008 T handle\n0000903c 00000008 b drv\n",
    )
    .unwrap();
    let json = |s: &Path| s.display().to_string().replace('\\', "\\\\").replace('"', "\\\"");
    let cli = |command: &str, tag: &str| {
        let db = dir.join(format!("{tag}.json"));
        let src = corpus("drv.c");
        std::fs::write(
            &db,
            format!(
                "[{{\"directory\": \"{}\", \"file\": \"{}\", \"command\": \"{command} drv.c\"}}]",
                json(src.parent().unwrap()),
                json(&src)
            ),
        )
        .unwrap();
        let report = dir.join(format!("{tag}-report.json"));
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_cverif"))
            .arg(dir.join("drv.bin"))
            .args(["--base", "0x8000", "--cpu", "cortex-m4", "--symbols"])
            .arg(dir.join("drv.sym"))
            .arg("--compile-commands")
            .arg(&db)
            .arg(corpus("lib.rs"))
            .arg("--json")
            .arg(&report)
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let line = |start: &str| {
            (text.lines().find(|l| l.starts_with(start)))
                .unwrap_or_else(|| panic!("no {start} line\n{text}\n{}", String::from_utf8_lossy(&out.stderr)))
                .to_string()
        };
        (
            line("aliasing:"),
            line("source read as:"),
            (text.lines().find(|l| l.split_whitespace().nth(1) == Some("start")))
                .unwrap_or_default()
                .to_string(),
            std::fs::read_to_string(&report).unwrap(),
        )
    };
    let (aliasing, read_as, start, report) = cli(ON, "on");
    assert!(start.starts_with("PROVED"), "{start}");
    assert!(aliasing.contains("type-based (default)"), "{aliasing}");
    assert!(
        aliasing.contains("in this run none in the code of 1 of 2 units in Rust"),
        "{aliasing}"
    );
    assert!(!aliasing.contains("no type-based assumption"), "{aliasing}");
    assert!(
        read_as.contains("GCC's strict aliasing") && read_as.contains("in 1 of 2 units"),
        "{read_as}"
    );
    assert!(report.contains("\"aliasing\": \"compiler\""), "{report}");
    assert!(
        report.contains("\"aliasing_untyped\": \"none in the code of 1 of 2 units in Rust"),
        "{report}"
    );

    let (aliasing, read_as, start, report) = cli(OFF, "off");
    assert!(start.starts_with("MISMATCH"), "{start}");
    assert!(aliasing.contains("no type-based assumption"), "{aliasing}");
    assert!(!aliasing.contains("in this run"), "{aliasing}");
    assert!(!read_as.contains("GCC's strict aliasing"), "{read_as}");
    assert!(
        report.contains("\"aliasing\": \"off\"") && !report.contains("aliasing_untyped"),
        "{report}"
    );
}

/// Two units with issue #258's function each (`start_a`, `start_b`), both compiled as
/// `drv()`: in both the load of `d->sod` comes before the store.
fn two() -> Image {
    image(
        &[
            0x2000, 0x4770, 0x4b09, 0x791a, 0x2a01, 0xd808, 0xb150, 0x6802, 0x6018, 0x79d2, 0x715a, 0x2202, 0x711a,
            0x2000, 0x4770, 0xf06f, 0x0003, 0x4770, 0xf06f, 0x0008, 0x4770, 0xbf00, 0x9074, 0x0000, 0x4770, 0x0000,
            0x4800, 0x4770, 0x9074, 0x0000, 0x4b09, 0x791a, 0x2a01, 0xd808, 0xb150, 0x6802, 0x6018, 0x79d2, 0x715a,
            0x2202, 0x711a, 0x2000, 0x4770, 0xf06f, 0x0003, 0x4770, 0xf06f, 0x0008, 0x4770, 0xbf00, 0x907c, 0x0000,
            0x4770, 0x0000, 0x4800, 0x4770, 0x907c, 0x0000,
        ],
        "00008000 00000004 T main\n00008004 0000002c T start_a\n00008030 00000002 T enable_a\n\
         00008034 00000008 T handle_a\n0000803c 0000002c T start_b\n00008068 00000002 T enable_b\n\
         0000806c 00000008 T handle_b\n00009074 00000008 b drv_a\n0000907c 00000008 b drv_b\n",
    )
}

/// A unit built with `-fno-strict-aliasing` takes the rule from its own code only: of two
/// units with the same function, the one GCC built with strict aliasing is proved and the
/// other is a MISMATCH, whichever of the two it is and whether Rust code is read with them.
/// One such unit turned the rule off for both.
#[test]
fn only_the_unit_built_with_the_rule_has_it() {
    let image = two();
    let both = run(&image, &[("start_a.c", Some(ON)), ("start_b.c", Some(ON))]);
    proved(&both.report, "start_a", "both with the rule");
    proved(&both.report, "start_b", "both with the rule");
    assert_eq!(both.report.aliasing_untyped, None);

    for (a, b, on, off) in [(ON, OFF, "start_a", "start_b"), (OFF, ON, "start_b", "start_a")] {
        for rust in [false, true] {
            let mut units = vec![("start_a.c", Some(a)), ("start_b.c", Some(b))];
            if rust {
                units.push(("lib.rs", None));
            }
            let r = run(&image, &units);
            let what = format!("{on} with the rule, {off} without, Rust {rust}");
            proved(&r.report, on, &what);
            mismatch(&r.report, off, &what);
            assert_eq!(r.report.aliasing, "compiler", "{what}");
            let said = r.report.aliasing_untyped.as_deref().unwrap_or_default();
            let n = units.len();
            assert!(
                said.contains(&format!("1 of {n} units built with -fno-strict-aliasing")),
                "{what}: {said}"
            );
            assert_eq!(
                said.contains(&format!("1 of {n} units in Rust")),
                rust,
                "{what}: {said}"
            );
            assert!(r.facts.contains(&format!("in 1 of {n} units")), "{what}: {}", r.facts);
        }
    }

    let neither = run(&image, &[("start_a.c", Some(OFF)), ("start_b.c", Some(OFF))]);
    mismatch(&neither.report, "start_a", "neither with the rule");
    mismatch(&neither.report, "start_b", "neither with the rule");
    assert_eq!(neither.report.aliasing, "off");
}

/// `int f(float *q) { int r = G; *q = 2.0f; return r; }` and
/// `unsigned rd2(unsigned *p, float *q) { *p = 1; *q = 2.0f; return 1; }`,
/// arm-none-eabi-gcc 16.2.1 `-mcpu=cortex-m4 -mthumb -Os`: `f` reads the `int` object `G`
/// before it stores the `float`, and `rd2` returns the 1 it stored through `p`; each is
/// what its source of the tests below computes only where the two pointers do not meet.
fn apart() -> Image {
    image(
        &[
            0x2000, 0x4770, 0x4b03, 0x681b, 0xf04f, 0x4280, 0x6002, 0x4618, 0x4770, 0xbf00, 0x9028, 0x0000, 0x2301,
            0xf04f, 0x4280, 0x6003, 0x600a, 0x4618, 0x4770,
        ],
        "00008000 00000004 T main\n00008004 00000014 T f\n00008018 0000000e T rd2\n00009028 00000004 B G\n",
    )
}

/// An access made in code that is not under the rule may meet any other, also where that
/// code runs inside a function of a unit that is: `f` stores the `float` in `set`, another
/// unit's function that has no code of its own in the image (inlined at link time), and
/// then reads the `int` object `G`.  With both units built with strict aliasing the binary,
/// which reads `G` first, is proved.  Mutants: `set`'s unit built with
/// `-fno-strict-aliasing` (its store may change `G`: no compiler that inlines it knows
/// otherwise), `f`'s unit built so (the function as a whole is then compiled without the
/// rule), and `set` written in Rust with a raw pointer: each is a MISMATCH, though the
/// object is named, after the store, in code that is under the rule.
#[test]
fn code_inlined_from_a_unit_without_the_rule_may_meet_any_access() {
    let image = apart();
    let r = run(&image, &[("inline_a.c", Some(ON)), ("inline_b.c", Some(ON))]);
    proved(&r.report, "f", "both units with the rule");
    for (a, b) in [(ON, OFF), (OFF, ON), (OFF, OFF)] {
        let r = run(&image, &[("inline_a.c", Some(a)), ("inline_b.c", Some(b))]);
        mismatch(&r.report, "f", &format!("f's unit: {a}; set's unit: {b}"));
    }
    let r = run(&image, &[("inline_a.c", Some(ON)), ("set.rs", None)]);
    mismatch(&r.report, "f", "set in Rust, through a raw pointer");
    // Where the options of `set`'s unit are not known, it may have been built without the
    // rule: `f` is proved only if it is proved without, and it is not (not_sure).  The
    // object is named after `set` has returned, in code of the unit that has the rule,
    // and that was taken for the rule holding: `f` was PROVED with no condition.
    for (a, b) in [(Some(ON), None), (None, Some(ON)), (None, None)] {
        let r = run(&image, &[("inline_a.c", a), ("inline_b.c", b)]);
        let s = status(&r.report, "f");
        assert!(
            matches!(s, Status::Inconclusive(why) if why.starts_with("not_sure")),
            "f's unit: {a:?}; set's unit: {b:?}: f is {} {}",
            s.label(),
            s.detail()
        );
    }
}

/// In one image, a C function GCC built with strict aliasing and a Rust function that
/// writes through raw pointers: the C function, whose own store of a `float` cannot change
/// the `int` object it reads afterwards, is proved; the Rust function, whose binary
/// returns the 1 it stored through `p` though the store through `q` may have changed it
/// (Rust has no rule about the types of two raw pointers), is a MISMATCH.  Mutant of the C
/// side: its unit built with `-fno-strict-aliasing`, where the same binary is wrong too.
#[test]
fn a_rust_function_is_held_to_no_rule_beside_a_c_unit_that_is() {
    let image = apart();
    let r = run(&image, &[("own.c", Some(ON)), ("rd2.rs", None)]);
    proved(&r.report, "f", "the C function, under GCC's rule");
    mismatch(&r.report, "rd2", "the Rust function, whose pointers may meet");
    let said = r.report.aliasing_untyped.as_deref().unwrap_or_default();
    assert!(said.contains("1 of 2 units in Rust"), "{said}");

    let r = run(&image, &[("own.c", Some(OFF)), ("rd2.rs", None)]);
    mismatch(&r.report, "f", "the C function, built with -fno-strict-aliasing");
    mismatch(&r.report, "rd2", "the Rust function");
    assert_eq!(r.report.aliasing, "off");
}

/// Issue #262's unit, arm-none-eabi-gcc 16.2.1 `-mcpu=cortex-m4 -mthumb -Os`: every call of
/// the internal `read_data` passes 8 or 32 for `n_bits`, and its code relies on that (with
/// `d->n_bits` zero it reads once, which is what the source does for a width up to 32).
fn fit() -> Image {
    image(
        &[
            0x2000, 0x4770, 0xe92d, 0x41f0, 0x7907, 0x4606, 0x4688, 0xb187, 0x428f, 0xd20e, 0x2500, 0x462c, 0x4630,
            0xf000, 0xf820, 0x40a0, 0x443c, 0xb2e4, 0x45a0, 0xea45, 0x0500, 0xd8f5, 0x4628, 0xe8bd, 0x81f0, 0x4630,
            0xe8bd, 0x41f0, 0xf000, 0xb811, 0x2120, 0xf7ff, 0xbfe1, 0xb570, 0x4606, 0x460c, 0x188d, 0x42ac, 0xd100,
            0xbd70, 0x2108, 0x4630, 0xf7ff, 0xffd6, 0xf804, 0x0b01, 0xe7f5, 0x6803, 0x7a9a, 0x07d2, 0xd5fc, 0x6a18,
            0x4770,
        ],
        "00008000 00000004 T main\n00008004 00000038 t read_data\n0000803c 00000006 T read32\n\
         00008042 0000001c T read_buf8\n0000805e 0000000c T read_one\n",
    )
}

/// The same unit with one more function, `odd`, which calls `read_data` with 8 and the
/// inline `rbit` (the plain variant of `fit_live.c`), compiled the same way.
fn fit_live() -> Image {
    image(
        &[
            0x2000, 0x4770, 0x6803, 0x7a9a, 0x07d2, 0xd5fc, 0x6a18, 0x4770, 0xe92d, 0x41f0, 0x7907, 0x4606, 0x4688,
            0xb187, 0x428f, 0xd20e, 0x2500, 0x462c, 0x4630, 0xf7ff, 0xffed, 0x40a0, 0x443c, 0xb2e4, 0x45a0, 0xea45,
            0x0500, 0xd8f5, 0x4628, 0xe8bd, 0x81f0, 0x4630, 0xe8bd, 0x41f0, 0xf7ff, 0xbfde, 0x2120, 0xf7ff, 0xbfe1,
            0xb570, 0x4606, 0x460c, 0x188d, 0x42ac, 0xd100, 0xbd70, 0x2108, 0x4630, 0xf7ff, 0xffd6, 0xf804, 0x0b01,
            0xe7f5, 0xb510, 0xfa91, 0xf4a1, 0x2108, 0xf7ff, 0xffcd, 0x4420, 0xbd10,
        ],
        "00008000 00000004 T main\n00008004 0000000c T read_one\n00008010 00000038 t read_data\n\
         00008048 00000006 T read32\n0000804e 0000001c T read_buf8\n0000806a 00000010 T odd\n",
    )
}

/// What the report says `name` was verified for, where it was fitted to its callers.
fn given<'a>(r: &'a Report, name: &str) -> Option<&'a str> {
    (r.funcs.iter().find(|f| f.name == name))
        .unwrap_or_else(|| panic!("{name} missing\n{}", describe(r)))
        .given
        .as_deref()
}

const FITTED: Option<&str> = Some("for n_bits in {8, 32}: all callers");

/// Issue #262: a unit that defines an inline function the front end cannot read (`rbit`,
/// which uses an ARM built-in), called by another inline function that nothing calls,
/// keeps the callers of its internal functions: `read_data` is verified for the widths
/// its callers pass, and proved.  The two inline functions took that from every internal
/// function of the unit, and `read_data`, compared for any width, was a MISMATCH.
#[test]
fn an_unread_inline_function_leaves_the_unit_its_callers() {
    let r = run(&fit(), &[("fit.c", Some(ON)), ("fit_one.c", Some(ON))]);
    proved(&r.report, "read_data", "issue #262");
    assert_eq!(given(&r.report, "read_data"), FITTED, "{}", describe(&r.report));
    for name in ["read32", "read_buf8", "read_one", "main"] {
        proved(&r.report, name, "issue #262");
    }
}

/// The same where the unread inline function is in use: `odd`, which calls it, cannot be
/// verified, and `read_data`, which it does not name, is still fitted to its callers, of
/// which `odd` is one: its line says so (`modulo odd`).
#[test]
fn an_unread_function_in_use_reaches_only_what_it_names() {
    for units in [["fit_live.c", "fit_live_one.c"], ["fit_live_one.c", "fit_live.c"]] {
        let r = run(&fit_live(), &units.map(|u| (u, Some(ON))));
        proved(&r.report, "read_data", "the unread function names no internal function");
        assert_eq!(given(&r.report, "read_data"), FITTED, "{}", describe(&r.report));
        assert!(
            matches!(status(&r.report, "odd"), Status::Unsupported(_)),
            "{}",
            describe(&r.report)
        );
        let modulo = &r.report.funcs.iter().find(|f| f.name == "read_data").unwrap().modulo;
        assert!(modulo.iter().any(|(f, _)| f == "odd"), "{modulo:?}");
    }
}

/// Mutants: the image of `fit_live()`, whose `read_data` is right for the widths 8 and 32
/// only, against sources it is no build of.  A function the front end cannot read calls
/// `read_data` with any width (`CALLED`), stores its address where a caller calls it from
/// with another width (`TAKEN`), or is itself a function with external linkage that calls
/// it, declared by a header in a unit read before the one that defines it (`EXTERNAL`).
/// In each `read_data` is entered with more than the calls that were read pass: it is
/// compared for every width, and is a MISMATCH, in whichever order the units are read.
#[test]
fn an_unread_function_takes_the_fitting_from_what_it_names() {
    for variant in ["-DCALLED", "-DTAKEN", "-DEXTERNAL"] {
        let command = format!("{ON} {variant}");
        for live_first in [true, false] {
            let (live, one) = (("fit_live.c", Some(command.as_str())), ("fit_live_one.c", Some(ON)));
            let units = if live_first { [live, one] } else { [one, live] };
            let r = run(&fit_live(), &units);
            let what = format!("{variant}, the unit read first: {live_first}");
            mismatch(&r.report, "read_data", &what);
            assert_eq!(given(&r.report, "read_data"), None, "{what}\n{}", describe(&r.report));
        }
    }
}

/// The calls that were read are not every way into an internal function that the unit's
/// assembly names (`ASM`: a file-scope `asm` whose label branches to `read_data`, with
/// whatever its own caller left in `r1`), or that has another name (`ALIAS`: an `alias`
/// attribute, its string in two literals, and a call by that name with any width).  The
/// image of `fit_live()` is right for the widths 8 and 32 only: `read_data` is compared
/// for every width there, and is a MISMATCH.  Both were fitted to the calls read, and
/// PROVED for them as if no other existed.
#[test]
fn assembly_or_another_name_takes_the_fitting_from_a_function() {
    for variant in ["-DASM", "-DALIAS"] {
        let command = format!("{ON} {variant}");
        for live_first in [true, false] {
            let (live, one) = (("fit_live.c", Some(command.as_str())), ("fit_live_one.c", Some(ON)));
            let units = if live_first { [live, one] } else { [one, live] };
            let r = run(&fit_live(), &units);
            let what = format!("{variant}, the unit read first: {live_first}");
            mismatch(&r.report, "read_data", &what);
            assert_eq!(given(&r.report, "read_data"), None, "{what}\n{}", describe(&r.report));
        }
    }
}

/// Issue #137's two structures of unrelated types, arm-none-eabi-gcc 16.2.1 `-mcpu=cortex-m4
/// -mthumb -Os`: `f` returns the 1 it stored through `s` though `t->b` was stored in
/// between, which is right under GCC's rule and not under ISO C's effective types alone.
/// `wrong`: the same code returning the 2 it stored through `t`.
fn structs(wrong: bool) -> Image {
    let ret = if wrong { 0x4610 } else { 0x4618 };
    image(
        &[0x2000, 0x4770, 0x2301, 0x2202, 0x6003, 0x600a, ret, 0x4770],
        "00008000 00000004 T main\n00008004 0000000c T f\n",
    )
}

const STRUCTS: &str = "struct S { int a; };\nstruct T { int b; };\n\
    int f(struct S *s, struct T *t) {\n  s->a = 1;\n  t->b = 2;\n  return s->a;\n}\n\
    int main(void) { return 0; }\n";

/// A source file of a test, written where the tests keep their files: its path.
fn write(name: &str, text: &str) -> String {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("unit_rules");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path.display().to_string()
}

fn relies_on_gccs_rule(r: &Report, name: &str) -> bool {
    let f = r.funcs.iter().find(|f| f.name == name).unwrap();
    f.assumes.iter().any(|a| a == cverif::verify::GCC_ALIASING)
}

/// Issue #262: `#pragma GCC push_options` and `pop_options` (as `<arm_acle.h>` has around
/// some of its definitions), and `reset_options`, set no option: after them a function is
/// built with the unit's options, as before them.  A unit that has them, with nothing or
/// a `target` pragma or one that names the stack protector only between them, keeps GCC's
/// strict aliasing for its functions, and `f`, which relies on it, is proved under it.
/// The two pragmas alone took the rule from the whole unit (`f` was not_sure).
///
/// Mutants: the binary that returns the other value, and the same binary where the unit's
/// options say `-fno-strict-aliasing`, are a MISMATCH under each of them; and a pragma
/// that does set options, a level, still keeps GCC's rule out of the unit, whether or not
/// a `pop_options` or `reset_options` follows it (`f` is not_sure, never proved).
#[test]
fn saving_and_restoring_options_gives_no_function_options_of_its_own() {
    for (tag, own) in [
        ("none", ""),
        ("pop", "#pragma GCC push_options\n#pragma GCC pop_options\n"),
        ("reset", "#pragma GCC reset_options\n"),
        (
            "target",
            "#pragma GCC push_options\n#pragma GCC target (\"thumb\")\n#pragma GCC pop_options\n",
        ),
        (
            "protector",
            "#pragma GCC push_options\n#pragma GCC optimize (\"no-stack-protector\")\n#pragma GCC pop_options\n",
        ),
        (
            "operator",
            "_Pragma(\"GCC push_options\")\n_Pragma(\"GCC pop_options\")\n_Pragma(\"GCC reset_options\")\n",
        ),
    ] {
        let src = write(&format!("options-{tag}.c"), &format!("{own}{STRUCTS}"));
        let r = run(&structs(false), &[(&src, Some(ON))]);
        proved(&r.report, "f", tag);
        assert!(relies_on_gccs_rule(&r.report, "f"), "{tag}\n{}", describe(&r.report));
        assert!(r.facts.contains("GCC's strict aliasing"), "{tag}: {}", r.facts);
        mismatch(&run(&structs(true), &[(&src, Some(ON))]).report, "f", tag);
        mismatch(&run(&structs(false), &[(&src, Some(OFF))]).report, "f", tag);
    }
    for (tag, own) in [
        ("level", "#pragma GCC optimize (\"O1\")\n"),
        (
            "level-pop",
            "#pragma GCC push_options\n#pragma GCC optimize (\"O1\")\n#pragma GCC pop_options\n",
        ),
        (
            "level-reset",
            "#pragma GCC optimize (\"O1\")\n#pragma GCC reset_options\n",
        ),
        (
            "operator-level",
            "_Pragma(\"GCC push_options\")\n_Pragma(\"GCC optimize (\\\"O1\\\")\")\n_Pragma(\"GCC pop_options\")\n",
        ),
    ] {
        let src = write(&format!("options-{tag}.c"), &format!("{own}{STRUCTS}"));
        let r = run(&structs(false), &[(&src, Some(ON))]);
        let s = status(&r.report, "f");
        assert!(
            matches!(s, Status::Inconclusive(why) if why.starts_with("not_sure")),
            "{tag}: f is {} {}",
            s.label(),
            s.detail()
        );
        assert!(!r.facts.contains("GCC's strict aliasing"), "{tag}: {}", r.facts);
    }
}

/// `pun` and `plain`, the same function twice: a store through an `int *`, one through a
/// `float *`, and the value the first points to.  arm-none-eabi-gcc 16.2.1 `-mcpu=cortex-m4
/// -mthumb -Os` keeps the 1 across the second store under strict aliasing (`plain`, and
/// `pun` where `keeps`), and reads it again where the function is built without the rule
/// (`pun` under `optimize("no-strict-aliasing")`):
///
/// ```text
/// movs r3, #1                     movs r3, #1
/// movs r2, #0                     str  r3, [r0, #0]
/// str  r3, [r0, #0]               movs r3, #0
/// str  r2, [r1, #0]               str  r3, [r1, #0]
/// mov  r0, r3                     ldr  r0, [r0, #0]
/// bx   lr                         bx   lr
/// ```
fn puns(keeps: bool) -> Image {
    const KEEPS: [u16; 6] = [0x2301, 0x2200, 0x6003, 0x600a, 0x4618, 0x4770];
    const READS: [u16; 6] = [0x2301, 0x6003, 0x2300, 0x600b, 0x6800, 0x4770];
    let pun = if keeps { KEEPS } else { READS };
    image(
        &[pun, KEEPS].concat(),
        "00008000 0000000c T pun\n0000800c 0000000c T plain\n",
    )
}

const PUN: &str = "int pun(int *i, float *f) {\n  *i = 1;\n  *f = 0.0f;\n  return *i;\n}\n";
const PLAIN: &str = "int plain(int *i, float *f) {\n  *i = 1;\n  *f = 0.0f;\n  return *i;\n}\n";

/// A unit GCC built with strict aliasing, said so (a function with options of its own
/// takes GCC's default for the level from its unit, not what the command line names).
const STRICT: &str = "arm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -Os -fstrict-aliasing -c";
const GCC: Option<&str> = Some("gcc-16.2.1");

#[track_caller]
fn not_sure(r: &Report, name: &str, what: &str) {
    let s = status(r, name);
    assert!(
        matches!(s, Status::Inconclusive(why) if why.starts_with("not_sure")),
        "{what}: {name} is {} {}\n{}",
        s.label(),
        s.detail(),
        describe(r)
    );
}

/// A function GCC builds without strict aliasing, by an `optimize` attribute or under a
/// `#pragma GCC optimize` that names `no-strict-aliasing`, is held to no type-based rule,
/// like the code of a unit built with `-fno-strict-aliasing`; the other functions of the
/// unit keep the unit's.  It was held to ISO C's effective types, under which the path
/// where the two pointers meet is undefined: a `pun` that keeps the 1 was PROVED under the
/// pragma, though GCC reads the value again there and the build gives that path a meaning
/// (with the attribute the file was refused).
///
/// So: GCC's code is proved, `pun` and `plain`; a `pun` that keeps the value is a
/// MISMATCH, with `plain` beside it still proved; and the report says how many functions
/// are held to no rule.  Where the unit's compiler is not known the attribute and the
/// pragma say nothing certain (clang ignores both): `pun` that keeps is then proved one
/// way only, which is not proved.
#[test]
fn a_function_built_without_the_rule_is_held_to_none() {
    let (push, off, pop) = (
        "#pragma GCC push_options\n",
        "#pragma GCC optimize(\"no-strict-aliasing\")\n",
        "#pragma GCC pop_options\n",
    );
    for (tag, before, after) in [
        (
            "attribute",
            "__attribute__((optimize(\"no-strict-aliasing\")))\n".to_string(),
            "",
        ),
        (
            "attribute-f",
            "__attribute__((optimize(\"-fno-strict-aliasing\")))\n".to_string(),
            "",
        ),
        (
            "attribute-level",
            "__attribute__((optimize(\"O2\", \"no-strict-aliasing\")))\n".to_string(),
            "",
        ),
        ("pragma", format!("{push}{off}"), pop),
        (
            "pragma-list",
            format!("{push}#pragma GCC optimize(\"O2,-fno-strict-aliasing\")\n"),
            "#pragma GCC reset_options\n",
        ),
        // (A declaration under the pragma is enough, wherever the definition is.)
        (
            "pragma-declared",
            format!("{push}{off}int pun(int *i, float *f);\n{pop}"),
            "",
        ),
        (
            "operator",
            "_Pragma(\"GCC push_options\")\n_Pragma(\"GCC optimize (\\\"no-strict-aliasing\\\")\")\n".to_string(),
            "_Pragma(\"GCC pop_options\")\n",
        ),
    ] {
        let src = write(&format!("untyped-{tag}.c"), &format!("{before}{PUN}{after}{PLAIN}"));
        let units = [(src.as_str(), Some(STRICT))];
        let r = run_by(&puns(false), &units, GCC);
        proved(&r.report, "pun", tag);
        proved(&r.report, "plain", tag);
        let said = r.report.aliasing_untyped.as_deref().unwrap_or_default();
        assert!(said.contains("1 function GCC built without it"), "{tag}: {said}");
        let r = run_by(&puns(true), &units, GCC);
        mismatch(&r.report, "pun", tag);
        proved(&r.report, "plain", tag);
        // The compiler not known: no fact, and no proof of the `pun` that keeps.
        let r = run(&puns(true), &units);
        not_sure(&r.report, "pun", tag);
        assert_eq!(r.report.aliasing_untyped, None, "{tag}");
        proved(&run(&puns(false), &units).report, "pun", tag);
    }
    // The controls: without the attribute or the pragma, after the `pop_options` that ends
    // it, and under one that turns the rule on again, the `pun` that keeps is GCC's code.
    for (tag, before) in [
        ("none", String::new()),
        ("ended", format!("{push}{off}{pop}")),
        ("on-again", format!("{off}#pragma GCC optimize(\"strict-aliasing\")\n")),
        (
            "attribute-on-again",
            "__attribute__((optimize(\"no-strict-aliasing\", \"strict-aliasing\")))\n".to_string(),
        ),
    ] {
        let src = write(&format!("typed-{tag}.c"), &format!("{before}{PUN}{PLAIN}"));
        let r = run_by(&puns(true), &[(src.as_str(), Some(STRICT))], GCC);
        proved(&r.report, "pun", tag);
        assert_eq!(r.report.aliasing_untyped, None, "{tag}");
    }
}

/// An `optimize` pragma whose operands do not tell whether it turns the rule off (no
/// option GCC knows, though it has `alias` in it; no string at all) leaves it not known
/// for the unit: a `pun` that keeps the value is proved one way only, which is not
/// proved, and one that reads it again is proved both ways.
#[test]
fn an_optimize_pragma_that_cannot_be_read_leaves_the_rule_not_known() {
    for (tag, own) in [
        ("no-option", "#pragma GCC optimize(\"fno-strict-aliasing\")\n"),
        ("no-string", "#pragma GCC optimize(LEVEL)\n"),
    ] {
        let src = write(&format!("unread-{tag}.c"), &format!("{own}{PUN}{PLAIN}"));
        let units = [(src.as_str(), Some(STRICT))];
        not_sure(&run_by(&puns(true), &units, GCC).report, "pun", tag);
        proved(&run_by(&puns(false), &units, GCC).report, "pun", tag);
    }
}

/// Issue #262 as reported: a unit that includes the compiler's own `<arm_acle.h>` keeps
/// GCC's strict aliasing.  Run where the ARM compiler is installed and its header is the
/// case in question (it saves and restores the options, and has no pragma that sets any),
/// with the header found as the unit's command says; a header this front end cannot read
/// is another matter, and is passed over.
#[test]
fn the_compilers_arm_acle_header_leaves_the_unit_its_options() {
    let Ok(out) = std::process::Command::new("arm-none-eabi-gcc")
        .arg("-print-file-name=include")
        .output()
    else {
        return;
    };
    let dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let Ok(header) = std::fs::read_to_string(Path::new(&dir).join("arm_acle.h")) else {
        return;
    };
    let has = |words: &str| {
        header
            .lines()
            .any(|l| l.split_whitespace().collect::<Vec<_>>().join(" ") == words)
    };
    if !has("#pragma GCC push_options") || !has("#pragma GCC pop_options") || header.contains("optimize") {
        return;
    }
    if dir.contains([' ', '"', '\'', '\\']) {
        return;
    }
    let src = write("options-acle.c", &format!("#include <arm_acle.h>\n{STRUCTS}"));
    let command = format!("arm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -Os -ffreestanding -isystem {dir} -c");
    let r = run(&structs(false), &[(&src, Some(&command))]);
    if matches!(status(&r.report, "f"), Status::Unsupported(_)) {
        return;
    }
    // (The unit keeps the rule, and `f` is not left not_sure for want of it; what else a
    // header of another version may declare is not this test's.)
    assert!(r.facts.contains("GCC's strict aliasing"), "{}", r.facts);
    let s = status(&r.report, "f");
    assert!(
        !matches!(s, Status::Inconclusive(why) if why.starts_with("not_sure")),
        "f is {} {}",
        s.label(),
        s.detail()
    );
    if matches!(s, Status::Proved) {
        assert!(relies_on_gccs_rule(&r.report, "f"), "{}", describe(&r.report));
    }
    mismatch(
        &run(&structs(true), &[(&src, Some(&command))]).report,
        "f",
        "with <arm_acle.h>",
    );
}
