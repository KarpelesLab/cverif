//! A corpus written the way firmware is written (ring buffers, CRCs, memory-mapped drivers,
//! state machines, formatting, fixed point, protocol headers, lists and pools, time keeping,
//! and a file of GNU and C11 language corners), verified against GCC and Clang builds for
//! the profiles small Cortex-M firmware is built with.
//!
//! Every function must be proved.  The exceptions are listed per module: `loops` may be
//! proved up to the exploration bound only (their trip count depends on the input), and
//! `gaps` are functions whose proof currently exceeds the work budget: `isqrt32` where the
//! compiler unrolls its sixteen data-dependent iterations (fully, or eight at a time with
//! conditional moves, or rotated at -O1 by clang for Cortex-M0+), and `pid_update`, whose
//! clamps at their exact boundaries leave the solver to show two different multiplier
//! circuits equal; with LLVM's clang 22, also `sin_q15` and `split_time_of_day` (wide
//! multiplies and divisions by constants that run out of budget, before and after the
//! merge of the loop work alike).  A gap may be bounded or inconclusive;
//! nothing may ever be a mismatch or unsupported.  Shrink the `gaps` lists as the prover improves.
//!
//! The tests skip themselves when a compiler is not installed.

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
use std::time::Duration;

struct Module {
    file: &'static str,
    loops: &'static [&'static str],
    gaps: &'static [&'static str],
}

const MODULES: &[Module] = &[
    Module {
        file: "rw_ringbuf.c",
        loops: &[],
        gaps: &[],
    },
    Module {
        file: "rw_crc.c",
        loops: &["crc32_buf", "xor_checksum"],
        gaps: &[],
    },
    Module {
        file: "rw_driver.c",
        loops: &["uart_putc"],
        gaps: &[],
    },
    Module {
        file: "rw_fsm.c",
        loops: &[],
        gaps: &[],
    },
    Module {
        file: "rw_fmt.c",
        loops: &["my_memcmp", "my_memcpy", "my_strchr", "my_strcmp"],
        gaps: &[],
    },
    Module {
        file: "rw_fixed.c",
        loops: &[],
        gaps: &["isqrt32", "pid_update", "sin_q15"],
    },
    Module {
        file: "rw_cipher.c",
        loops: &[],
        gaps: &[],
    },
    Module {
        file: "rw_proto.c",
        loops: &[],
        gaps: &[],
    },
    Module {
        file: "rw_list.c",
        loops: &[],
        gaps: &[],
    },
    Module {
        file: "rw_time.c",
        loops: &[],
        gaps: &["split_time_of_day"],
    },
    Module {
        file: "rw_gnu.c",
        loops: &[],
        gaps: &[],
    },
];

#[derive(Clone, Copy)]
struct Toolchain {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const GCC_M3: Toolchain = Toolchain {
    name: "gcc-m3",
    cc: "arm-none-eabi-gcc",
    flags: &["-mthumb", "-mcpu=cortex-m3"],
};
const GCC_M0PLUS: Toolchain = Toolchain {
    name: "gcc-m0plus",
    cc: "arm-none-eabi-gcc",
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
/// The production command line.
const CLANG_M0PLUS_ROPI: Toolchain = Toolchain {
    name: "clang-m0plus-ropi",
    cc: "clang",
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
    ],
};
const CLANG_M3_RWPI: Toolchain = Toolchain {
    name: "clang-m3-rwpi",
    cc: "clang",
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb", "-frwpi"],
};
const CLANG_M35P_RWPI: Toolchain = Toolchain {
    name: "clang-m35p-rwpi",
    cc: "clang",
    flags: &[
        "--target=armv8m.main-none-eabi",
        "-mcpu=cortex-m35p+nodsp",
        "-mthumb",
        "-msoft-float",
        "-frwpi",
    ],
};

/// (file, function) whose binary, where the compiler moves a load through one structure type
/// past a store through another (`hdr_parse` and `hdr_build`, between `wire_hdr_t` and
/// `msg_info_t`, which may meet in storage with no declared type), is right only under the
/// compilers' aliasing rule beyond ISO C's effective types, which is no longer assumed:
/// not_sure (proved under that rule, a difference where only ISO C's effective types hold),
/// never proved, and never a mismatch.
const BEYOND_ISO: &[(&str, &str)] = &[("rw_proto.c", "hdr_parse"), ("rw_proto.c", "hdr_build")];

const NOT_SURE_BEYOND_ISO: &str = "not_sure: proved where accesses through incompatible types never meet (the \
     compilers' aliasing rule beyond ISO C's effective types), but where only ISO C's effective-type rules hold: ";

const ALL_LEVELS: &[&str] = &["-Oz", "-Os", "-O0", "-O1", "-O2", "-O3"];
const MAIN_LEVELS: &[&str] = &["-Os", "-O2"];

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn try_compile(tc: Toolchain, src: &Path, level: &str) -> Result<PathBuf, String> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("realworld");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!(
        "{}-{}{level}.o",
        src.file_stem().unwrap().to_string_lossy(),
        tc.name
    ));
    let out = cc_cache::output(
        Command::new(tc.cc)
            .args(tc.flags)
            .args(cc_cache::records(tc.cc))
            .args(["-ffreestanding", "-w", "-c", level])
            .arg(src)
            .arg("-o")
            .arg(&obj),
    )
    .map_err(|e| e.to_string())?;
    if out.status.success() {
        // With the library routines it calls, as a firmware has them (see
        // `support/minilib.rs`).
        let linked = obj.with_extension(format!("{}.linked.o", std::process::id()));
        minilib::link(tc.cc, tc.flags, &obj, &linked)?;
        Ok(linked)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn check(obj: &Path, src: &Path) -> Report {
    let image = Image::from_elf(&std::fs::read(obj).unwrap()).expect("load ELF");
    let src = src.to_path_buf();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            // GCC and Clang disagree on the size of enumerated types; the binary says which.
            let prog = cverif::c::parse_files(&[src], &cverif::c::Options::for_image(&image)).expect("parse C");
            // clang moves a load through one structure type past a store through another
            // (rw_proto.c `hdr_parse`): proved under strict aliasing as compilers implement
            // it, not under ISO C's effective types alone, so not_sure (see `BEYOND_ISO`).
            let opts = {
                let mut built = Options::default();
                built.work_limit = 30_000;
                built.time_limit = Duration::from_secs(900);
                built
            };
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

fn run(tc: Toolchain, levels: &[&str]) {
    let flags = [tc.flags, &levels[..1]].concat();
    if !toolchain::available(tc.cc, &flags, tc.name) {
        return;
    }
    let mut bad = String::new();
    for m in MODULES {
        let src = corpus(m.file);
        for level in levels {
            let obj = try_compile(tc, &src, level).unwrap_or_else(|e| panic!("{} failed: {e}", tc.cc));
            let r = check(&obj, &src);
            assert!(!r.funcs.is_empty(), "{} {} {level}: nothing verified", m.file, tc.name);
            for f in &r.funcs {
                let name = f.name.as_str();
                let ok = match &f.status {
                    Status::Proved => true,
                    Status::Bounded(_) => m.loops.contains(&name) || m.gaps.contains(&name),
                    // (Or rests on a run-time routine nothing proves: 64-bit multiplication and
                    // division where the core has neither.)
                    Status::Inconclusive(why) => {
                        m.gaps.contains(&name)
                            || (BEYOND_ISO.contains(&(m.file, name)) && why.starts_with(NOT_SURE_BEYOND_ISO))
                            || (why.starts_with("rests on what the run-time routine")
                                && ["__aeabi_lmul", "__aeabi_uldivmod", "__aeabi_ldivmod"]
                                    .iter()
                                    .any(|r| why.contains(r)))
                    }
                    _ => false,
                };
                if !ok {
                    bad.push_str(&format!(
                        "  {} {} {level}: {} {name}: {}\n",
                        m.file,
                        tc.name,
                        f.status.label(),
                        f.status.detail()
                    ));
                }
            }
            for d in &r.data_issues {
                bad.push_str(&format!("  {} {} {level}: DATA {d}\n", m.file, tc.name));
            }
        }
    }
    assert!(bad.is_empty(), "unexpected results\n{bad}");
}

// All levels for clang, in two tests so that they run in parallel.
#[test]
fn clang_m0plus_ropi_size_levels_and_o0() {
    run(CLANG_M0PLUS_ROPI, &ALL_LEVELS[..3]);
}

#[test]
fn clang_m0plus_ropi_speed_levels() {
    run(CLANG_M0PLUS_ROPI, &ALL_LEVELS[3..]);
}

#[test]
fn gcc_m3_all_levels() {
    run(GCC_M3, ALL_LEVELS);
}

#[test]
fn gcc_m0plus() {
    run(GCC_M0PLUS, MAIN_LEVELS);
}

#[test]
fn clang_m3_rwpi() {
    run(CLANG_M3_RWPI, MAIN_LEVELS);
}

#[test]
fn clang_m35p_rwpi() {
    run(CLANG_M35P_RWPI, MAIN_LEVELS);
}
