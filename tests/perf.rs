//! Scheduling, limits and solver-strategy tests: parallel verification is deterministic,
//! work budgets give machine-independent results, and the shortcuts taken before calling
//! the SAT solver never change an answer.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/minilib.rs"]
mod minilib;

use cverif::bv::{Prover, Verdict};
use cverif::image::Image;
use cverif::term::Terms;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const GCC: &str = "arm-none-eabi-gcc";

fn have_gcc() -> bool {
    Command::new(GCC)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn compile(test: &str, file: &str, level: &str) -> Image {
    compile_for_cpu(test, file, level, "cortex-m3")
}

fn compile_for_cpu(test: &str, file: &str, level: &str, cpu: &str) -> Image {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("perf");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!("{test}-{file}{level}.o"));
    let out = cc_cache::output(
        Command::new(GCC)
            .args(["-mthumb", &format!("-mcpu={cpu}"), "-ffreestanding", "-c", level])
            .arg(corpus(file))
            .arg("-o")
            .arg(&obj),
    )
    .expect("run gcc");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Image::from_elf(&minilib::read(&obj)).expect("load ELF")
}

fn run(file: &str, image: &Image, opts: &Options) -> Report {
    let prog = cverif::c::parse_files(&[corpus(file)], &cverif::c::Options::for_image(image)).expect("parse C");
    verify(&prog, image, opts)
}

/// Everything in a report that must not depend on scheduling or machine speed.
fn fingerprint(r: &Report) -> Vec<String> {
    let mut v: Vec<String> = r
        .funcs
        .iter()
        .map(|f| {
            format!(
                "{} {} {} paths={} undef={} sat={} conflicts={} work={}",
                f.name,
                f.status.label(),
                f.status.detail(),
                f.paths,
                f.undefined_paths,
                f.sat_calls,
                f.conflicts,
                f.work
            )
        })
        .collect();
    v.push(format!("src {:?} bin {:?} ranges {:?}", r.src, r.bin, r.bin_ranges));
    v
}

fn budgeted(jobs: usize) -> Options {
    {
        let mut built = Options::default();
        built.jobs = jobs;
        built.work_limit = 20_000;
        built.time_limit = Duration::from_secs(600);
        built
    }
}

/// The same input gives the same report — statuses, path counts, solver effort, coverage —
/// whether functions are verified one at a time or on many threads, and run after run.
#[test]
fn parallel_runs_are_deterministic() {
    if !have_gcc() {
        return;
    }
    for (file, level) in [("control.c", "-O2"), ("memory.c", "-O1"), ("extcalls.c", "-Os")] {
        let image = compile("par", file, level);
        let serial = fingerprint(&run(file, &image, &budgeted(1)));
        for jobs in [0, 3, 16] {
            assert_eq!(
                serial,
                fingerprint(&run(file, &image, &budgeted(jobs))),
                "{file} {level} jobs={jobs}"
            );
        }
    }
}

/// rustc -Copt-level=2 for thumbv6m-none-eabi fully unrolls this loop.
/// At +0x40 a BEQ jumps back to +0x3a, a shared continuation from
/// which there is no path back to the branch.
#[test]
fn unrolled_loop_with_a_backward_branch() {
    let code = [
        0xb5f0, 0xaf03, 0x4601, 0x6802, 0x2a3b, 0xd107, 0x684d, 0x2d3b, 0xd107, 0x6888, 0x283b, 0xd125, 0x203d, 0xbdf0,
        0x2304, 0x4615, 0xe000, 0x2308, 0x58cc, 0x42a5, 0x462e, 0xd800, 0x4626, 0x2000, 0x2c3b, 0x462c, 0xd004, 0x4634,
        0xd103, 0x2a3b, 0xd104, 0xe007, 0xd0fb, 0x4628, 0x2a3b, 0xd003, 0x18c9, 0x684a, 0x2a3b, 0xd101, 0x4621, 0xe006,
        0x4294, 0x4621, 0xd800, 0x4611, 0x2219, 0x41d0, 0x4060, 0x4048, 0xbdf0,
    ];
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    let image = Image::from_raw(&bytes, 0x1000, "00001000 T compare_filtered\n").unwrap();
    let mut opts = budgeted(1);
    opts.only.push("compare_filtered".into());
    let check = |src: &str| {
        let p = cverif::rust::parse_text("iter.rs", src).unwrap();
        verify(&p, &image, &opts).funcs.remove(0)
    };
    let src = include_str!("corpus/rust_iterator_selection.rs");
    let f = check(src);
    assert_eq!(f.status, Status::Proved);
    assert!(f.work < 3000, "used {} work", f.work);
    let changed = src.replace("log.rotate_left(7) ^ x", "log.rotate_left(7) ^ y");
    assert!(matches!(check(&changed).status, Status::Mismatch(_)));
}

/// Rust 1.100 unrolls this conversion into four conditional ORs and
/// three more in the remainder. Exploring them independently reaches
/// the path limit before the merged proof can finish in a few thousand
/// work units. Keep the machine code fixed across compiler versions.
#[test]
fn merge_predicated_byte_loops_first() {
    let code = [
        0x2900, 0xd060, 0xf001, 0x0c03, 0x088a, 0xf04f, 0x0100, 0xd03a, 0xb5f0, 0xaf03, 0xe92d, 0x0b00, 0xeba1, 0x0882,
        0xf100, 0x0e01, 0xf06f, 0x0103, 0xeb0e, 0x0201, 0x3104, 0x78d4, 0x7915, 0xf1a4, 0x0341, 0x7956, 0x2b1a, 0xf892,
        0x9006, 0xf1a5, 0x0341, 0xbf38, 0xf044, 0x0420, 0x2b1a, 0xf1a6, 0x0341, 0x70d4, 0xbf38, 0xf045, 0x0520, 0x2b1a,
        0xf1a9, 0x0341, 0x7115, 0xbf38, 0xf046, 0x0620, 0x7156, 0x2b1a, 0xbf38, 0xf049, 0x0920, 0xf882, 0x9006, 0xeb08,
        0x0201, 0x3204, 0xd1d6, 0xf1bc, 0x0f00, 0xe8bd, 0x0b00, 0xe8bd, 0x40f0, 0xd020, 0x3104, 0x5c42, 0xf1a2, 0x0341,
        0x2b1a, 0xbf38, 0xf042, 0x0220, 0xf1bc, 0x0f01, 0x5442, 0xd014, 0x4408, 0x7841, 0xf1a1, 0x0241, 0x2a1a, 0xbf38,
        0xf041, 0x0120, 0xf1bc, 0x0f02, 0x7041, 0xbf08, 0x4770, 0x7881, 0xf1a1, 0x0241, 0x2a1a, 0xbf38, 0xf041, 0x0120,
        0x7081, 0x4770,
    ];
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    let mut image = Image::from_raw(&bytes, 0x1000, "00001000 T bytes\n").unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    let check = |method: &str| {
        let src = format!("#[no_mangle] pub fn bytes(s:&mut [u8]) {{ s.{method}(); }}");
        let p = cverif::rust::parse_text("case.rs", &src).unwrap();
        verify(&p, &image, &Options::default()).funcs.remove(0)
    };
    let f = check("make_ascii_lowercase");
    assert_eq!(f.status, Status::Proved);
    assert!(f.work < 5_000, "used {} work", f.work);
    assert!(matches!(check("make_ascii_uppercase").status, Status::Mismatch(_)));
}

/// Rust 1.100, Thumbv6-M -O2. The forward jump at 0x22 enters
/// the loop at 0x2e. Both backward jumps go to the fourth store
/// at 0x24, after its byte and case mask have already been loaded.
#[test]
fn merge_rotated_thumb1_byte_loop() {
    let code = [
        0xb5f0, 0xaf03, 0xb083, 0x2900, 0xd05a, 0x2203, 0x460c, 0x4014, 0x2500, 0x2904, 0x462b, 0xd332, 0x9500, 0x9401,
        0x4391, 0x2300, 0x9302, 0xe004, 0x4065, 0x70d5, 0x1d1b, 0x4299, 0xd023, 0x5cc2, 0x4614, 0x3c61, 0x2520, 0x2c1a,
        0x462c, 0xd300, 0x9c02, 0x4054, 0x54c4, 0x18c2, 0x7854, 0x4626, 0x3e61, 0x2e1a, 0x462e, 0xd300, 0x9e02, 0x4066,
        0x7056, 0x7894, 0x4626, 0x3e61, 0x2e1a, 0x462e, 0xd300, 0x9e02, 0x4066, 0x7096, 0x78d4, 0x4626, 0x3e61, 0x2e1a,
        0xd3d8, 0x9d02, 0xe7d6, 0x9c01, 0x2c00, 0x9d00, 0xd020, 0x5cc1, 0x460a, 0x3a61, 0x2a1a, 0xd200, 0x2520, 0x404d,
        0x54c5, 0x2c01, 0xd016, 0x18c0, 0x7841, 0x460a, 0x3a61, 0x2a1a, 0xd301, 0x2200, 0xe000, 0x2220, 0x404a, 0x7042,
        0x2c02, 0xd009, 0x7881, 0x460a, 0x3a61, 0x2a1a, 0xd301, 0x2200, 0xe000, 0x2220, 0x404a, 0x7082, 0xb003, 0xbdf0,
    ];
    let src = "#[no_mangle] pub fn text(s:&mut str) { s.make_ascii_uppercase(); }";
    let program = cverif::rust::parse_text("case.rs", src).unwrap();
    let check = |code: &[u16]| {
        let bytes: Vec<_> = code.iter().copied().flat_map(u16::to_le_bytes).collect();
        let mut image = Image::from_raw(&bytes, 0x1000, "00001000 T text\n").unwrap();
        image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m0").unwrap();
        let mut opts = Options::default();
        opts.certify = true;
        verify(&program, &image, &opts).funcs.remove(0)
    };
    let f = check(&code);
    assert_eq!(f.status, Status::Proved);
    assert!(f.work < 10_000, "used {} work", f.work);
    // Shift the letter range only for the fourth byte of a full
    // group, then only for the third byte of the remainder.
    for offset in [0x6c, 0xb0] {
        let mut changed = code;
        changed[offset / 2] += 1;
        let status = check(&changed).status;
        assert!(matches!(status, Status::Mismatch(_)), "{offset:#x}: {status:?}");
    }
}

/// Rust 1.100, Thumbv6-M -Os, with the front and back scans of
/// trim_ascii at 0x18 and 0x40. A non-space followed by a space
/// distinguishes this from trim_ascii_start. It takes more than
/// three branches to see that difference.
#[test]
fn missing_scan_finds_a_short_counterexample() {
    let code = [
        0xb5f0, 0xaf03, 0xb082, 0x460b, 0x2100, 0x2b00, 0xd010, 0x18c2, 0x9201, 0x425c, 0x4d13, 0x9000, 0x7806, 0x3e09,
        0x2e17, 0xd809, 0x2201, 0x40b2, 0x422a, 0xd005, 0x1c40, 0x1c64, 0xd3f4, 0x9801, 0xb002, 0xbdf0, 0x9900, 0x18c9,
        0x1e49, 0x9101, 0x1c62, 0x2300, 0x9901, 0x5cce, 0x3e09, 0x2e17, 0xd809, 0x2101, 0x40b1, 0x4229, 0xd005, 0x1e59,
        0x429a, 0x460b, 0xd1f2, 0x2100, 0xe7e8, 0x1b19, 0xe7e6, 0x46c0, 0x001b, 0x0080,
    ];
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    let mut image = Image::from_raw(&bytes, 0x1000, "00001000 T bytes\n").unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m0").unwrap();
    let check = |method: &str| {
        let src = format!("#[no_mangle] pub fn bytes(s:&[u8])->&[u8] {{ s.{method}() }}");
        let p = cverif::rust::parse_text("scan.rs", &src).unwrap();
        verify(&p, &image, &Options::default()).funcs.remove(0)
    };
    assert_eq!(check("trim_ascii").status, Status::Proved);
    let f = check("trim_ascii_start");
    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    assert!(f.work < 1_000, "used {} work", f.work);
}

/// Both exits return the counter and must set carry on equality.  All
/// three parameters are symbolic, including ties (a == b + 1) and the
/// case where the counter must wrap through zero to reach either exit.
#[test]
fn two_exit_countdown_preserves_wraparound_priority_and_flags() {
    let src = r#"
        #[no_mangle] pub fn f(a: u32, b: u32, r: u32) -> u32 {
            if r.wrapping_sub(b).wrapping_sub(1) < r.wrapping_sub(a) { b } else { a }
        }
    "#;
    let code = [
        0x4290, 0xd002, // cmp r0, r2; beq done
        0x3a01, 0x4291, 0xd1fa, // subs r2, #1; cmp r1, r2; bne head
        0xd300, 0x4610, 0x4770, // done: bcc return; mov r0, r2; return: bx lr
    ];
    let check = |src: &str, code: &[u16], ct: bool| {
        let bytes: Vec<_> = code.iter().copied().flat_map(u16::to_le_bytes).collect();
        let image = Image::from_raw(&bytes, 0x1000, "00001000 T f\n").unwrap();
        let prog = cverif::rust::parse_text("countdown.rs", src).unwrap();
        let mut opts = budgeted(1);
        opts.certify = true;
        opts.limits.max_depth = 8;
        if ct {
            opts.ct.funcs.push(("f".into(), vec!["r".into()]));
        }
        verify(&prog, &image, &opts).funcs.remove(0)
    };
    assert_eq!(check(src, &code, false).status, Status::Proved);
    // A tie changes the answer only if the first exit is given priority.
    for wrong in [src.replace(" < ", " <= "), src.replace(".wrapping_sub(1)", "")] {
        assert!(matches!(check(&wrong, &code, false).status, Status::Mismatch(_)));
    }
    let mut changed = code;
    changed[2] = 0x3a02; // decrement by two
    let status = check(src, &changed, false).status;
    assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    let f = check(src, &code, true);
    assert_eq!(f.constant_time.as_ref().unwrap().claim, "violation");
}

/// The Thumb-1 countdown decrements two addresses and an offset by
/// four per iteration. Keep the scratch register live at the top exit.
#[test]
fn countdown_with_addresses_preserves_all_written_registers() {
    let mut code = [
        0xb530, 0x461c, 0x2304, 0x460d, 0x3504, // save r4,r5,lr; n=r3; i=4; t=b+4
        0x2c00, 0xd006, // cmp n, #0; beq done
        0x1f1b, 0x18cd, 0x1e64, // i-=4; t=b+i; n-=1
        0x1f00, 0x1f12, 0x2d00, 0xd1f6, // x-=4; y-=4; cmp t, #0; bne head
        0x4600, 0xbd30, // mov r0, selected register; pop r4,r5,pc
    ];
    let src = r#"
        #[no_mangle] pub fn f(x: u32, b: u32, y: u32, n: u32) -> u32 {
            let limit = (b >> 2) + 1;
            let trips = if b & 3 == 0 && n > limit { limit } else { n };
            let distance = trips.wrapping_mul(4);
            let i = 4u32.wrapping_sub(distance);
            RESULT
        }
    "#;
    let check = |src: &str, code: &[u16]| {
        let bytes: Vec<_> = code.iter().copied().flat_map(u16::to_le_bytes).collect();
        let image = Image::from_raw(&bytes, 0x1000, "00001000 T f\n").unwrap();
        let prog = cverif::rust::parse_text("addresses.rs", src).unwrap();
        let mut opts = budgeted(1);
        opts.certify = true;
        opts.limits.max_depth = 10;
        verify(&prog, &image, &opts).funcs.remove(0).status
    };
    for (reg, result) in [
        (0, "x.wrapping_sub(distance)"),
        (2, "y.wrapping_sub(distance)"),
        (3, "i"),
        (4, "n - trips"),
        (5, "b.wrapping_add(i)"),
    ] {
        code[14] = 0x4600 | (reg << 3);
        let expected = src.replace("RESULT", result);
        assert_eq!(check(&expected, &code), Status::Proved, "r{reg}");
    }
    code[14] = 0x4610; // mov r0, r2
    let expected = src.replace("RESULT", "y.wrapping_sub(distance)");
    let unaligned = expected.replace("b & 3 == 0 && ", "");
    assert!(matches!(check(&unaligned, &code), Status::Mismatch(_)));
    code[11] = 0x1f52; // y-=5
    assert!(matches!(check(&expected, &code), Status::Mismatch(_)));
}

const HEADROOM_SOURCE: &str = include_str!("corpus/headroom.c");

// arm-none-eabi-gcc 16.2.1 emits the same 54 bytes for both local types.
// Keep that exact loop even where the cross compiler is unavailable.
const HEADROOM_FLAGS: &str = "-mcpu=cortex-m3 -mthumb -Os -ffreestanding -std=gnu11";
const HEADROOM_CODE: [u16; 27] = [
    0x2200, 0x211d, 0x4613, 0xb530, 0xf100, 0x0530, // count = total = 0, level = 29, end = jobs + 4
    0x6844, 0xb134, 0x8804, 0xb124, // skip if !ready or !units
    0x3201, 0x1049, 0x4423, 0xb292, 0x8101, // ++count, halve level, add units and store progress
    0x300c, 0x42a8, 0xd1f3, // next task
    0xeb03, 0x0341, 0xb29b, 0xf5c3, 0x737a, 0x1c50, 0xfb93, 0xf0f0, 0xbd30,
];

fn check_headroom(code: &[u16], source: &str, merged: bool) -> cverif::verify::FuncReport {
    let bytes: Vec<_> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut image = Image::from_raw(&bytes, 0x10000, "10000 36 T headroom\n").unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
    image.profile.unaligned = true;
    let mut c = cverif::c::Options::for_image(&image);
    c.compiler = Some(cverif::c::target::Compiler::Gcc(16, 2, 1));
    c.command_line = Some(HEADROOM_FLAGS.split_whitespace().map(String::from).collect());
    let prog = cverif::c::parse_text("headroom.c", source, &c).unwrap();
    let mut opts = budgeted(1);
    opts.aliasing = cverif::c::exec::Aliasing::Standard;
    opts.limits.strict_stack = true;
    opts.merge = merged;
    opts.merge_only = merged;
    opts.joins = false;
    // Failed induction used to consume most of its share of the work
    // limit (#302). Give it room to exceed the regression threshold.
    opts.work_limit = 30_000;
    verify(&prog, &image, &opts).funcs.pop().expect("headroom")
}

#[test]
fn halving_a_short_or_an_int_explores_all_81_paths() {
    for ty in ["int", "short"] {
        let source = HEADROOM_SOURCE.replace("short level", &format!("{ty} level"));
        let f = check_headroom(&HEADROOM_CODE, &source, false);
        assert_eq!(f.status, Status::Proved, "{ty}: {} work, {} paths", f.work, f.paths);
        // Each task is unready, ready with no units, or processed.
        assert_eq!(f.paths, 81, "{ty}");
        assert_eq!(f.undefined_paths, 0, "{ty}");
        assert!(f.work < 10_000, "{ty}: used {} work", f.work);
    }
}

#[test]
fn a_longer_halving_loop_can_prove_the_quotient_by_induction() {
    let source = HEADROOM_SOURCE.replace("i < 4", "i < 16");
    let mut code = HEADROOM_CODE;
    code[5] = 0x05c0; // add.w r5, r0, #192 sets the end to jobs + 16
    let f = check_headroom(&code, &source, false);
    // Enumerating all 3^16 paths would exceed the path limit.
    assert_eq!(f.status, Status::Proved);
    assert!(f.work < 10_000, "used {} work", f.work);
}

#[test]
fn merged_headroom_splits_on_the_nested_machine_tests() {
    // Either spelling of the source guard matches two separate zero tests.
    let conjunction = HEADROOM_SOURCE.replace("!jobs[i].ready || !jobs[i].units", "!(jobs[i].ready && jobs[i].units)");
    for source in [HEADROOM_SOURCE, &conjunction] {
        let f = check_headroom(&HEADROOM_CODE, source, true);
        assert_eq!(f.status, Status::Proved);
        assert_eq!(f.paths, 1);
        assert!(f.work < 10_000, "used {} work", f.work);
        let changed = source.replace("count + 1", "count + 2");
        assert!(matches!(
            check_headroom(&HEADROOM_CODE, &changed, true).status,
            Status::Mismatch(_)
        ));
    }
}

#[test]
fn a_wrong_progress_store_with_a_halved_short_is_a_mismatch() {
    let mut code = HEADROOM_CODE;
    code[14] = 0x8102; // strh r2, [r0, #8] stores the count in place of the level
    let f = check_headroom(&code, HEADROOM_SOURCE, false);
    assert!(
        matches!(&f.status, Status::Mismatch(s) if s.contains("memory at return")),
        "{:?}, {} work",
        f.status,
        f.work
    );
}

// GCC 16.2, Cortex-M3 -O3 -ffreestanding (#206). Each loop uses 64
// post-incrementing word stores. The two arguments may overlap.
const TWO_FILLS: &[u16] = &[
    0xf04f, 0x3201, 0xf500, 0x7380, 0xf840, 0x2b04, 0x4283, 0xd1fb, 0xf04f, 0x3202, 0xf501, 0x7380, 0xf841, 0x2b04,
    0x428b, 0xd1fb, 0x4770,
];

fn check_fills(code: &[u16], body: &str, opts: &Options) -> cverif::verify::FuncReport {
    let bytes: Vec<_> = code.iter().copied().flat_map(u16::to_le_bytes).collect();
    let mut image = Image::from_raw(&bytes, 0x8000, "00008000 T fill\n").unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
    // Match GCC's Tag_CPU_unaligned_access for these word stores.
    image.profile.unaligned = true;
    let src = format!("void fill(unsigned char *p, unsigned char *q) {{ {body} }}");
    let program = cverif::c::parse_text("fill.c", &src, &cverif::c::Options::for_image(&image)).unwrap();
    verify(&program, &image, opts).funcs.remove(0)
}

#[test]
fn packed_byte_fills_preserve_overlap_and_order() {
    let body = "for (unsigned i=0; i<256; ++i) p[i]=1;
                for (unsigned i=0; i<256; ++i) q[i]=2;";
    let mut opts = budgeted(1);
    opts.work_limit = 145_000;
    opts.certify = true;
    let f = check_fills(TWO_FILLS, body, &opts);
    assert_eq!(f.status, Status::Proved);
    assert!(f.work < 10_000, "used {} work", f.work);

    // GCC unrolls the same fills at 12 bytes. Swapping the loops
    // changes the result only where their destinations overlap.
    let short = [
        0xf04f, 0x3201, 0xf04f, 0x3302, 0x6002, 0x6042, 0x6082, 0x600b, 0x604b, 0x608b, 0x4770,
    ];
    let body = body.replace("256", "12");
    assert_eq!(check_fills(&short, &body, &opts).status, Status::Proved);
    let mut reordered = short;
    reordered.swap(4, 6); // p[8..12] first
    reordered.swap(7, 8); // q[4..8] first
    assert_eq!(check_fills(&reordered, &body, &opts).status, Status::Proved);
    let mut missing = reordered;
    missing[5] = missing[4]; // repeat one word, omit another
    let f = check_fills(&missing, &body, &opts);
    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    for wrong in [
        body.lines().rev().collect::<String>(),
        body.replace("q[i]=2", "q[i]=i==11 ? 3 : 2"),
        body.replace("p[i]", "p[i+1]"),
        body.replace("i<12; ++i) q", "i<11; ++i) q"),
    ] {
        for code in [&short, &reordered] {
            let f = check_fills(code, &wrong, &opts);
            assert!(matches!(f.status, Status::Mismatch(_)), "{wrong}: {f:?}");
        }
    }
    // The bytes of a wider store need not be identical. Load a
    // literal, store it at p and return.
    let word = [0x4901, 0x6001, 0x4770, 0xbf00, 0x0201, 0x0403];
    let bytes = "p[0]=1; p[1]=2; p[2]=3; p[3]=4;";
    assert_eq!(check_fills(&word, bytes, &opts).status, Status::Proved);
    let f = check_fills(&word, "p[0]=4; p[1]=3; p[2]=2; p[3]=1;", &opts);
    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
}

#[test]
fn reordered_byte_fills_keep_distinct_destinations() {
    // Like clang on Thumb-1, store the bytes of each block out of
    // order. Both logs have the same length.
    let mut code = vec![0x2201, 0x2302]; // movs r2, #1; movs r3, #2
    for store in [0x7002, 0x700b] {
        // strb r2, [r0, #i]; strb r3, [r1, #i]
        code.extend((0..32).rev().map(|i| store | i << 6));
    }
    code.push(0x4770);
    let body = "for (unsigned i=0; i<32; ++i) p[i]=1;
                for (unsigned i=0; i<32; ++i) q[i]=2;";
    let mut opts = budgeted(1);
    opts.work_limit = 4_000;
    let f = check_fills(&code, body, &opts);
    assert_eq!(f.status, Status::Proved, "{f:?}");
    code[2] = code[3];
    let f = check_fills(&code, body, &Options::default());
    assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
}

#[test]
fn alignment_branches_before_induction() {
    if !have_gcc() {
        return;
    }
    // GCC on Cortex-M0 peels up to three bytes to align each word
    // loop. All sixteen pairs of alignments fit in six decisions.
    let file = "packed_fills.c";
    let image = compile_for_cpu("alignment", file, "-O3", "cortex-m0");
    let mut opts = budgeted(1);
    opts.work_limit = 145_000;
    opts.certify = true;
    let report = run(file, &image, &opts);
    let f = report.funcs.iter().find(|f| f.name == "fill").unwrap();
    assert_eq!(f.status, Status::Proved, "{f:?}");
    assert!(f.work < 30_000, "{f:?}");
}

#[test]
fn work_limit_during_memory_comparison() {
    // Reverse the second traversal so an ordered comparison cannot
    // settle the question. Reading the first region back through the
    // second used to consume the entire budget several times over.
    let body = "for (unsigned i=0; i<256; ++i) p[i]=1;
                for (unsigned i=0; i<256; ++i) q[255-i]=2;";
    let mut opts = budgeted(1);
    opts.work_limit = 30_000;
    let f = check_fills(TWO_FILLS, body, &opts);
    assert!(
        matches!(&f.status, Status::Bounded(s) if s.starts_with("work limit")),
        "{f:?}"
    );
    assert_eq!(f.paths, 0);
    assert!(f.work < 40_000, "used {} work", f.work);

    // With 1024 bytes even a single read through the second fill
    // can exceed the remaining budget. Stop partway through it.
    let mut code = TWO_FILLS.to_vec();
    code[3] = 0x6380; // add.w r3, r0, #1024
    code[11] = 0x6380; // add.w r3, r1, #1024
    let body = body.replace("256", "1024").replace("255-i", "1023-i");
    opts.work_limit = 24_000;
    let f = check_fills(&code, &body, &opts);
    assert!(
        matches!(&f.status, Status::Bounded(s) if s.starts_with("work limit")),
        "{f:?}"
    );
    assert_eq!(f.paths, 0);
    assert!(f.work < 25_000, "used {} work", f.work);
}

/// A function that cannot be finished stops at the work limit, not at the clock, and
/// reports how far it got.
#[test]
fn work_limit_bounds_open_ended_loops() {
    if !have_gcc() {
        return;
    }
    // gcd_of is proved with about 160 units of work (models of facts about remainders come
    // from candidates); a limit below that cannot be met.
    let image = compile("work", "inner_loop.c", "-O2");
    let t = Instant::now();
    let opts = {
        let mut built = budgeted(0);
        built.work_limit = 100;
        built
    };
    let r = run("inner_loop.c", &image, &opts);
    let gcd = r.funcs.iter().find(|f| f.name == "gcd_of").unwrap();
    assert!(
        matches!(&gcd.status, Status::Bounded(why) if why.starts_with("work limit")),
        "{:?}",
        gcd.status
    );
    assert!(gcd.paths >= 2, "{} paths", gcd.paths);
    // Overshoot is at most one solver call's worth.
    assert!(gcd.work < 4 * 100, "work {}", gcd.work);
    assert!(t.elapsed() < Duration::from_secs(120));
}

/// With the global deadline already passed nothing is attempted, and nothing is claimed.
#[test]
fn global_deadline_stops_everything() {
    if !have_gcc() {
        return;
    }
    let image = compile("deadline", "arith.c", "-O2");
    let opts = {
        let mut built = Options::default();
        built.deadline = Some(Instant::now());
        built
    };
    let r = run("arith.c", &image, &opts);
    assert!(!r.funcs.is_empty());
    for f in &r.funcs {
        assert!(
            matches!(&f.status, Status::Bounded(why) if why.starts_with("time limit")),
            "{} {:?}",
            f.name,
            f.status
        );
        assert_eq!(f.paths, 0);
    }
    assert_eq!(r.src.0, 0);
    assert_eq!(r.bin.0, 0);
}

/// A tiny term cap turns a would-be memory blow-up into a bounded result.
#[test]
fn term_cap_is_a_bound_not_a_failure() {
    if !have_gcc() {
        return;
    }
    // (At -O2 the callee and its loop are inlined: the loop is followed, not proved.)
    let image = compile("cap", "inner_loop.c", "-O2");
    let opts = {
        let mut built = budgeted(0);
        built.max_terms = 120;
        built.modular = false;
        built
    };
    let r = run("inner_loop.c", &image, &opts);
    // (The cap is looked at as each term is built, "memory limit (N term nodes)", and between
    // steps of the exploration, "term limit": whichever the run meets first.)
    assert!(
        r.funcs.iter().any(|f| matches!(&f.status,
            Status::Bounded(why) if why.starts_with("memory limit") || why.starts_with("term limit"))),
        "{:?}",
        r.funcs.iter().map(|f| (&f.name, &f.status)).collect::<Vec<_>>()
    );
    assert!(!r.has_mismatch());
    assert!(
        r.funcs
            .iter()
            .all(|f| matches!(f.status, Status::Proved | Status::Bounded(_)))
    );
}

/// The solver's self-checking mode (models checked against every clause, UNSAT answers
/// confirmed by an independent run) agrees with the normal mode on real proofs.
#[test]
fn checked_solver_agrees() {
    if !have_gcc() {
        return;
    }
    for (file, level) in [("arith.c", "-O2"), ("mutants.c", "-O1"), ("memory.c", "-Os")] {
        let image = compile("checked", file, level);
        let plain = run(file, &image, &budgeted(0));
        let checked = run(file, &image, &{
            let mut built = budgeted(0);
            built.check_solver = true;
            built
        });
        let status = |r: &Report| {
            r.funcs
                .iter()
                .map(|f| (f.name.clone(), f.status.clone(), f.paths))
                .collect::<Vec<_>>()
        };
        assert_eq!(status(&plain), status(&checked), "{file} {level}");
    }
}

/// Candidate counterexamples must respect read-only memory: a load from ROM cannot be
/// "refuted" with a byte the image does not contain, and what is reported is a real model.
#[test]
fn candidates_respect_read_only_memory() {
    let rom: Vec<u8> = (0..64u32).map(|i| (i * 7 + 3) as u8).collect();
    let mut tm = Terms::new();
    let mut p = Prover::new();
    p.rom = vec![(0x1000, rom.clone())];
    let i = tm.sym("i", 32);
    let k64 = tm.konst(32, 64);
    let in_range = tm.ult(i, k64);
    let addr = tm.add_const(i, 0x1000);
    let byte = tm.load(0, addr, 1);
    // Every byte of this table is odd or even as constructed: (7i + 3) & 1 == !(i & 1).
    let low = tm.extract(byte, 0, 1);
    let ilow = tm.extract(i, 0, 1);
    let goal = tm.ne(low, ilow);
    assert!(matches!(p.prove(&mut tm, &[in_range], goal), Verdict::Proved));
    // No byte of the table is zero ... except none: 7i + 3 == 0 mod 256 has i = 109 > 63.
    let zero = tm.konst(8, 0);
    let nonzero = tm.ne(byte, zero);
    assert!(matches!(p.prove(&mut tm, &[in_range], nonzero), Verdict::Proved));
    // A false claim is refuted with a model that reads the real table.
    let k = tm.konst(8, 3);
    let not3 = tm.ne(byte, k);
    match p.prove(&mut tm, &[in_range], not3) {
        Verdict::Refuted(env) => {
            let iv = tm.eval(i, &env, &mut Default::default());
            assert!(iv < 64);
            assert_eq!(rom[iv as usize], 3);
            assert_eq!(tm.eval(byte, &env, &mut Default::default()), 3);
        }
        v => panic!("expected a counterexample, got {v:?}"),
    }
    // Outside the table memory is unconstrained.
    match p.prove(&mut tm, &[], nonzero) {
        Verdict::Refuted(env) => {
            assert_eq!(tm.eval(byte, &env, &mut Default::default()), 0);
            let iv = tm.eval(i, &env, &mut Default::default());
            assert!(iv >= 64, "a zero byte was placed inside the table at {iv}");
        }
        v => panic!("expected a counterexample, got {v:?}"),
    }
}

/// Answers do not depend on whether a query was settled by a candidate or by the solver:
/// random small queries are decided both ways and compared with exhaustive enumeration.
#[test]
fn candidate_shortcut_matches_exhaustive_truth() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..300 {
        let mut tm = Terms::new();
        let mut p = Prover::new();
        let w = 4u8;
        let x = tm.sym("x", w);
        let y = tm.sym("y", w);
        let mut pool = vec![x, y];
        for _ in 0..6 {
            let a = pool[(rnd() % pool.len() as u64) as usize];
            let b = pool[(rnd() % pool.len() as u64) as usize];
            let t = match rnd() % 7 {
                0 => tm.add(a, b),
                1 => tm.mul(a, b),
                2 => tm.udiv(a, b),
                3 => tm.xor(a, b),
                4 => tm.and(a, b),
                5 => {
                    let k = tm.konst(w, rnd() % 16);
                    tm.sub(a, k)
                }
                _ => tm.or(a, b),
            };
            pool.push(t);
        }
        let a = pool[pool.len() - 1];
        let b = pool[pool.len() - 2];
        let c = pool[pool.len() - 3];
        let assume = tm.ult(c, a);
        let goal = tm.ule(b, a);
        // Several queries on one prover, so that candidates from one feed the next.
        for (assumptions, goal) in [
            (vec![], goal),
            (vec![assume], goal),
            (vec![goal], assume),
            (vec![], assume),
        ] {
            let mut truth = true;
            for xv in 0..16u64 {
                for yv in 0..16u64 {
                    let mut env = cverif::term::Env::default();
                    env.syms.insert(0, xv);
                    env.syms.insert(1, yv);
                    let mut memo = Default::default();
                    if assumptions.iter().all(|&a| tm.eval(a, &env, &mut memo) == 1)
                        && tm.eval(goal, &env, &mut memo) == 0
                    {
                        truth = false;
                    }
                }
            }
            match p.prove(&mut tm, &assumptions, goal) {
                Verdict::Proved => assert!(truth, "proved a refutable goal: {}", tm.show(goal)),
                Verdict::Refuted(env) => {
                    assert!(!truth, "refuted a valid goal: {}", tm.show(goal));
                    let mut memo = Default::default();
                    assert!(assumptions.iter().all(|&a| tm.eval(a, &env, &mut memo) == 1));
                    assert_eq!(tm.eval(goal, &env, &mut memo), 0);
                }
                Verdict::Unknown => panic!("gave up on a 4-bit query"),
            }
        }
    }
}
