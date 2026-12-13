//! The memory model: aliasing guarantees of the language that optimised code relies on
//! (`alias.c` must be proved at every level) and binaries that break the rules of memory
//! and of the calling convention (`mutants_m.c`: every mutant must be rejected at every level).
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

const GCC: &str = "arm-none-eabi-gcc";
const CLANG: &str = "clang";

#[derive(Clone, Copy)]
struct Toolchain {
    name: &'static str,
    cc: &'static str,
    flags: &'static [&'static str],
}

const GCC_M3: Toolchain = Toolchain {
    name: "gcc-m3",
    cc: GCC,
    flags: &["-mthumb", "-mcpu=cortex-m3"],
};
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
    ],
};
const CLANG_M3_RWPI: Toolchain = Toolchain {
    name: "clang-m3-rwpi",
    cc: CLANG,
    flags: &["--target=armv7m-none-eabi", "-mcpu=cortex-m3", "-mthumb", "-frwpi"],
};
const CLANG_M35P_RWPI: Toolchain = Toolchain {
    name: "clang-m35p-rwpi",
    cc: CLANG,
    flags: &[
        "--target=armv8m.main-none-eabi",
        "-mcpu=cortex-m35p+nodsp",
        "-mthumb",
        "-msoft-float",
        "-frwpi",
    ],
};

const ALL_LEVELS: &[&str] = &["-Oz", "-Os", "-O0", "-O1", "-O2", "-O3"];

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus").join(name)
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("memory2");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

fn check_obj(obj: &Path, src: &Path) -> Report {
    let image = Image::from_elf(&minilib::read(obj)).expect("load ELF");
    let src = src.to_path_buf();
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let copts = {
                let mut built = cverif::c::Options::for_image(&image);
                built.include_dirs = vec![corpus("include")];
                built
            };
            let prog = cverif::c::parse_files(&[src], &copts).expect("parse C");
            // The default budget: an escaped array read at a computed index takes a few seconds.
            let opts = Options::default();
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
    let mut s = String::new();
    for f in &r.funcs {
        if f.status != Status::Proved {
            s.push_str(&format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()));
        }
    }
    for d in &r.data_issues {
        s.push_str(&format!("  DATA {d}\n"));
    }
    s
}

/// Functions of `alias.c` whose binary is right only under the compilers' aliasing rule beyond
/// ISO C (stores through one type never change an object read through an unrelated one, even in
/// storage with no declared type).  That rule is no longer assumed: built with strict aliasing,
/// they are not_sure (proved under the rule, not under ISO C's effective types alone), never
/// proved.  Built with `-fno-strict-aliasing` the compiler may not rely on it, and they must be
/// proved.
/// - `tb_char_member`: `uint32_t` stores through `d` may, under ISO C alone, change the `uint8_t`
///   member `b->shift` (a character type, which may read any object), which the binary reads once.
/// - `mm_blit_off` (`mutants_m.c` built without a mutant): the same reads as `tb_char_member`.
const BEYOND_ISO: &[(&str, &str)] = &[
    ("memory/alias.c", "tb_char_member"),
    ("memory/mutants_m.c", "mm_blit_off"),
];

/// The verdict of a function proved only under the compilers' aliasing rule beyond ISO C.
fn beyond_iso(status: &Status) -> bool {
    matches!(status, Status::Inconclusive(d) if d.starts_with(
        "not_sure: proved where accesses through incompatible types never meet (the compilers' \
         aliasing rule beyond ISO C's effective types), but where only ISO C's effective-type rules hold: "
    ))
}

impl Toolchain {
    fn try_compile(&self, src: &Path, level: &str, extra: &[&str]) -> Result<PathBuf, String> {
        let stem = src.file_stem().unwrap().to_string_lossy();
        let tag: String = extra
            .iter()
            .flat_map(|e| e.chars())
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        let obj = tmp(&format!("{stem}-{}{level}{tag}.o", self.name));
        let out = cc_cache::output(
            Command::new(self.cc)
                .args(self.flags)
                .args(["-ffreestanding", "-c", level, "-I"])
                .arg(corpus("include"))
                .args(extra)
                .arg(src)
                .arg("-o")
                .arg(&obj),
        )
        .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(obj)
        } else {
            Err(String::from_utf8_lossy(&out.stderr).into_owned())
        }
    }

    fn compile(&self, src: &Path, level: &str, extra: &[&str]) -> PathBuf {
        self.try_compile(src, level, extra)
            .unwrap_or_else(|e| panic!("{} failed: {e}", self.cc))
    }

    fn available(&self) -> bool {
        toolchain::available(self.cc, self.flags, self.name)
    }

    /// Every function of `file` is proved at every level, also with `extra` compiler flags.
    fn expect_proved(&self, file: &str, extra: &[&str]) {
        if !self.available() {
            return;
        }
        let src = corpus(file);
        let compilers_rule = !extra.contains(&"-fno-strict-aliasing");
        let mut failures = String::new();
        for level in ALL_LEVELS {
            let r = check_obj(&self.compile(&src, level, extra), &src);
            let ctx = format!("{file} {} {level} {extra:?}", self.name);
            assert!(!r.funcs.is_empty(), "{ctx}: nothing verified");
            let expected = |f: &cverif::verify::FuncReport| {
                f.status == Status::Proved
                    || (compilers_rule && BEYOND_ISO.contains(&(file, f.name.as_str())) && beyond_iso(&f.status))
            };
            if !r.funcs.iter().all(expected) || !r.data_issues.is_empty() {
                failures.push_str(&format!("{ctx}: unexpected results\n{}", describe(&r)));
            }
        }
        assert!(failures.is_empty(), "{failures}");
    }

    /// Every mutant of `mutants_m.c` is rejected at every level: its function is reported as
    /// a mismatch and never as proved.
    fn expect_rejected(&self) {
        if !self.available() {
            return;
        }
        let src = corpus("memory/mutants_m.c");
        for level in ALL_LEVELS {
            for &(n, func) in MUTANTS {
                let r = check_obj(&self.compile(&src, level, &[&format!("-DMUTANT={n}")]), &src);
                let ctx = format!("mutants_m.c mutant {n} ({func}) with {} at {level}", self.name);
                let f = r
                    .funcs
                    .iter()
                    .find(|f| f.name == func)
                    .unwrap_or_else(|| panic!("{ctx}: {func} not verified"));
                // A mutant whose compiler dropped a static object the source uses cannot be
                // compared at all: that is reported as unsupported, never as proved.
                let unlocated =
                    matches!(&f.status, Status::Unsupported(d) if d.contains("could not be located in the binary"));
                assert!(
                    matches!(f.status, Status::Mismatch(_)) || unlocated,
                    "{ctx} was not detected: {:?}\n{}",
                    f.status,
                    describe(&r)
                );
            }
        }
    }
}

/// (value of MUTANT, the function whose binary is wrong).
const MUTANTS: &[(u32, &str)] = &[
    (1, "mm_stale_after_escape"),
    (2, "mm_stale_across_call"),
    (3, "mm_read_back"),
    (4, "mm_hidden_write"),
    (5, "mm_hidden_before_noreturn"),
    (6, "mm_wild_write"),
    (7, "mm_global_reload"),
    (8, "mm_store_before_call"),
    (9, "mm_partial_init"),
    (10, "mm_may_alias"),
    (11, "mm_no_forward"),
    (12, "mm_char_alias"),
    (13, "mm_static_counter"),
    (14, "mm_two_locals"),
    (15, "mm_escape_via_global"),
    (16, "mm_above_frame"),
    (17, "mm_clobber_r4"),
    (18, "mm_clobber_r9"),
    (19, "mm_mmio_read"),
    (20, "mm_mmio_write"),
    (21, "mm_sp_shift"),
    (22, "mm_below_sp"),
    (23, "mm_uninit_stack"),
    (24, "mm_wrong_return"),
    (25, "mm_double_read"),
    (26, "mm_borrow_caller_slot"),
    (27, "mm_read_order"),
    (28, "mm_clobber_on_path"),
    (29, "mm_frozen_get"),
    (30, "mm_thawed_get"),
    (31, "mm_pass_padded"),
    (32, "mm_null_check"),
    (33, "mm_compare_escaped"),
    (34, "mm_restrict_other"),
    (35, "mm_restrict_derived"),
    (36, "mm_member_alias"),
    (37, "mm_arena_value"),
    (38, "mm_bytes_stale"),
    (39, "mm_bytes_other"),
    (40, "mm_tagged_value"),
    (41, "mm_bytes_local"),
    (42, "mm_slot_partial"),
    (43, "mm_slot_where"),
    (44, "mm_pad_copy"),
    (45, "mm_pr_arg"),
    (46, "mm_uchar_arg"),
    (47, "mm_heap_mark"),
    (48, "mm_heap_two"),
    (49, "mm_blit_off"),
    (50, "mm_blit_char"),
    (51, "mm_blit_union"),
    (52, "mm_local_back"),
    (53, "mm_escaped_slot"),
    (54, "mm_box_back"),
    (55, "mm_box_union"),
    (56, "mm_ins_sub"),
    (57, "mm_box_pair"),
    (58, "mm_heap_mark_loop"),
    (59, "mm_heap_two_loop"),
];

fn all(tc: Toolchain) {
    tc.expect_proved("memory/alias.c", &[]);
    tc.expect_proved("memory/alias.c", &["-fno-strict-aliasing"]);
    tc.expect_proved("memory/mutants_m.c", &[]);
    tc.expect_rejected();
}

#[test]
fn memory_model_gcc_m3() {
    all(GCC_M3);
}

#[test]
fn memory_model_gcc_m0plus() {
    all(GCC_FW);
}

#[test]
fn memory_model_clang_m0plus_ropi() {
    all(CLANG_FW);
}

#[test]
fn memory_model_clang_m3_rwpi() {
    all(CLANG_M3_RWPI);
}

#[test]
fn memory_model_clang_m35p_rwpi() {
    all(CLANG_M35P_RWPI);
}

/// The two stores may write the same byte. The changed order matters only
/// on that input, and a wider first store may only partly overlap the second.
#[test]
fn ordered_stores_can_overlap() {
    let source = "void f(unsigned *p, unsigned char *q) { *p = 1; *q = 2; }";
    for (stores, correct) in [
        ([0x6002, 0x700b], true),  // str r2, [r0]; strb r3, [r1]
        ([0x700b, 0x6002], false), // swapped writes
        ([0x6003, 0x700b], false), // wrong word
        ([0x6002, 0x7003], false), // wrong byte address
    ] {
        let words: [u16; 5] = [0x2201, 0x2302, stores[0], stores[1], 0x4770];
        let bytes: Vec<u8> = words.into_iter().flat_map(u16::to_le_bytes).collect();
        let image = Image::from_raw(&bytes, 0x10000, "00010000 T f").unwrap();
        let prog = cverif::c::parse_text("ordered.c", source, &cverif::c::Options::for_image(&image)).unwrap();
        let report = verify(&prog, &image, &Options::default());
        let status = &report.funcs[0].status;
        if correct {
            assert_eq!(status, &Status::Proved);
        } else {
            assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
        }
    }
}
