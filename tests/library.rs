//! Library routines the image has without source (the compiler's run-time library, the C
//! library) are verified against what their names promise, and the results that rest on
//! them say what became of that; linker stubs are calls to their targets.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const CPUS: &[&str] = &["cortex-m0plus", "cortex-m3"];

fn corpus(f: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/lib").join(f)
}

/// Runs a compile or a link: false (after a `skipping` line) when the toolchain is absent or
/// cannot build for the CPU; a failure of a toolchain that can is a broken test, and panics.
fn run(cmd: &mut Command) -> bool {
    toolchain::run_or_skip(cmd, "the library tests").is_some()
}

/// Compile `units` (file, extra flags) and link them with `link.ld` and libgcc into an
/// executable, built under a name of its own and renamed (tests run in parallel).
fn link(tag: &str, cpu: &str, units: &[(&str, &[&str])]) -> Option<PathBuf> {
    link_with(tag, cpu, units, "link.ld")
}

fn link_with(tag: &str, cpu: &str, units: &[(&str, &[&str])], script: &str) -> Option<PathBuf> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!("{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
    let mcpu = format!("-mcpu={cpu}");
    let mut objs = Vec::new();
    for (i, (f, flags)) in units.iter().enumerate() {
        let o = dir.join(format!("{tag}-{cpu}-{i}-{uniq}.o"));
        // (A unit given `-fhosted` is built hosted only: its records then say so.)
        let hosted = flags.contains(&"-fhosted");
        let ok = run(Command::new("arm-none-eabi-gcc")
            .args([&mcpu, "-mthumb", "-Os"])
            .args((!hosted).then_some("-ffreestanding"))
            .args(["-fno-tree-loop-distribute-patterns", "-c"])
            .args(*flags)
            .arg(corpus(f))
            .arg("-o")
            .arg(&o));
        if !ok {
            return None;
        }
        objs.push(o);
    }
    let part = dir.join(format!("{tag}-{cpu}-{uniq}.part.elf"));
    // `bad.S` replaces routines of libgcc, whose objects may define other routines the image
    // needs (`__aeabi_uidivmod` comes with `__aeabi_uidiv`): its definitions, linked first, win.
    let replaces = units.iter().any(|(f, _)| *f == "bad.S");
    let ok = run(Command::new("arm-none-eabi-gcc")
        .args([&mcpu, "-mthumb", "-nostdlib"])
        .args(replaces.then_some("-Wl,--allow-multiple-definition"))
        .arg(format!("-Wl,-T,{}", corpus(script).display()))
        .args(&objs)
        .arg("-o")
        .arg(&part)
        .arg("-lgcc"));
    if !ok {
        return None;
    }
    let out = dir.join(format!("{tag}-{cpu}.elf"));
    std::fs::rename(&part, &out).unwrap();
    Some(out)
}

fn check(elf: &Path, source: &str) -> Report {
    check_with(elf, source, &[])
}

fn check_with(elf: &Path, source: &str, defines: &[&str]) -> Report {
    let opts = {
        let mut built = Options::default();
        built.jobs = 2;
        built.work_limit = 30_000;
        built
    };
    check_with_options(elf, source, defines, &opts)
}

fn check_with_options(elf: &Path, source: &str, defines: &[&str], opts: &Options) -> Report {
    let image = cverif::inputs::load(&std::fs::read(elf).unwrap(), 0, &[], &[], None).unwrap();
    let mut copts = cverif::c::Options::for_image(&image);
    copts
        .defines
        .extend(defines.iter().map(|d| (d.to_string(), "1".to_string())));
    let prog = cverif::c::parse_files(&[corpus(source)], &copts).expect("parse C");
    verify(&prog, &image, opts)
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| {
            format!(
                "{}: {:?} modulo {:?} unconditional {}\n",
                f.name, f.status, f.modulo, f.unconditional
            )
        })
        .collect()
}

fn func<'a>(r: &'a Report, name: &str) -> &'a cverif::verify::FuncReport {
    (r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} has no result:\n{}", describe(r)))
}

fn rests_on(r: &Report, name: &str, on: &str) -> String {
    (func(r, name).modulo.iter())
        .find(|m| m.0 == on)
        .unwrap_or_else(|| panic!("{name} does not rest on {on}:\n{}", describe(r)))
        .1
        .clone()
}

/// A field read only after memcpy in C can be loaded before the call by
/// the compiler (#294). The copy may also reach just part of that field.
#[test]
fn global_field_loaded_before_memcpy() {
    let check = |dst: &str, load: u16, offset: u16| {
        let src = format!(
            "void *memcpy(void *, const void *, unsigned);
             struct msg {{ unsigned received, len; }};
             struct core {{ unsigned char pad[1396]; struct msg msg; }} g;
             unsigned char heap[32];
             unsigned get(unsigned char *dst, const unsigned char *src, unsigned n) {{
                 if (n > 2) return 0;
                 memcpy({dst}, src, n);
                 return g.msg.len;
             }}"
        );
        let code = [
            0x2a02, 0xd901, 0x2000, 0x4770, // return 0 if n > 2
            0xb510, 0x4c04, 0xf8d4, 0x4578, // push {r4,lr}; r4 = g.msg.len
            load, 0xf000, 0xf807, 0x4620, 0xbd10, 0xbf00, // load dst; bl memcpy; return r4
            0x0000, 0x2000, offset, 0x2000, // addresses of g and dst
            0x2300, 0xb510, 0x4293, 0xd100, 0xbd10, 0x5ccc, 0x54c4, 0x3301, 0xe7f8, // memcpy byte loop
        ];
        let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
        let symbols = "1000 24 T get\n1024 12 T memcpy\n20000000 57c B g\n20001000 20 B heap\n";
        let mut image = cverif::image::Image::from_raw(&bytes, 0x1000, symbols).unwrap();
        image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
        let mut opts = cverif::c::Options::for_image(&image);
        opts.hosted = Some(true);
        let program = cverif::c::parse_text("get.c", &src, &opts).unwrap();
        let report = verify(&program, &image, &Options::default());
        assert_eq!(func(&report, "memcpy").status, Status::Proved, "{}", describe(&report));
        func(&report, "get").status.clone()
    };
    assert_eq!(check("heap", 0x4803, 0x1000), Status::Proved);
    for status in [
        check("dst", 0xbf00, 0), // nop leaves the caller's pointer in r0
        check("(unsigned char *)&g.msg.len + 1", 0x4803, 0x0579),
    ] {
        assert!(
            matches!(&status, Status::Mismatch(why) if why.contains("return value")),
            "{status:?}"
        );
    }
}

/// A byte stored through memcpy's return value cannot land in a live local
/// when its address is inside the linked static array (issue #152).
#[test]
fn exposed_stack_slot_and_writable_static_are_disjoint() {
    let src = "static_slot.c";
    for (tag, flags, defines) in [
        ("slot-bss", &["-DBINARY"][..], &[][..]),
        ("slot-data", &["-DBINARY", "-DDATA"], &["DATA"]),
        ("slot-mutant", &["-DBINARY", "-DMUTANT"], &[]),
    ] {
        let Some(elf) = link(tag, "cortex-m3", &[(src, flags), ("mini.c", &[])]) else {
            continue;
        };
        let r = check_with(&elf, src, defines);
        let status = &func(&r, "dispatch").status;
        if flags.contains(&"-DMUTANT") {
            assert!(matches!(status, Status::Mismatch(_)), "{tag}: {}", describe(&r));
        } else {
            assert_eq!(status, &Status::Proved, "{tag}: {}", describe(&r));
        }
    }
}

#[test]
fn library_routines_have_verdicts_of_their_own() {
    let mut ran = 0;
    for cpu in CPUS {
        let Some(elf) = link("lib", cpu, &[("app.c", &[]), ("mini.c", &[])]) else {
            eprintln!("skipping: cannot build for {cpu}");
            continue;
        };
        ran += 1;
        let r = check(&elf, "app.c");
        let d = describe(&r);
        assert!(!r.has_mismatch(), "{cpu}:\n{d}");
        // The small C library: loops over bytes, proved to be what the names say.
        for (caller, routine) in [
            ("fill", "memset"),
            ("copy", "memcpy"),
            ("len", "strlen"),
            ("chr", "strchr"),
        ] {
            let f = func(&r, routine);
            assert!(f.library.is_some(), "{cpu} {routine}:\n{d}");
            assert_eq!(f.status, Status::Proved, "{cpu} {routine}:\n{d}");
            assert_eq!(rests_on(&r, caller, routine), "PROVED", "{cpu}:\n{d}");
            assert!(func(&r, caller).unconditional, "{cpu} {caller}:\n{d}");
        }
        // libgcc's population count: straight-line code, proved against `__builtin_popcount`.
        assert_eq!(func(&r, "__popcountsi2").status, Status::Proved, "{cpu}:\n{d}");
        assert_eq!(rests_on(&r, "pop", "__popcountsi2"), "PROVED", "{cpu}:\n{d}");
        assert!(func(&r, "pop").unconditional, "{cpu} pop:\n{d}");
        // A function that calls no library routine rests on none.
        assert!(func(&r, "plain").modulo.is_empty(), "{cpu}:\n{d}");
        // Soft-float arithmetic has no contract its code is proved against here: what rests
        // on it is not proved, and says so (under whichever of its two names the library
        // gives the code).
        let add = (func(&r, "fadd").modulo.iter())
            .find(|m| m.0 == "__aeabi_fadd" || m.0 == "__addsf3")
            .unwrap_or_else(|| panic!("{cpu}: fadd rests on no addition routine:\n{d}"));
        assert_eq!(add.1, "NOT VERIFIED", "{cpu}:\n{d}");
        assert!(!func(&r, "fadd").unconditional, "{cpu}:\n{d}");
        assert!(
            matches!(&func(&r, "fadd").status, Status::Inconclusive(m) if m.contains(add.0.as_str())),
            "{cpu}:\n{d}"
        );
        assert!(
            r.library_trusted.iter().any(|t| t.0 == add.0 && t.1 > 100),
            "{cpu}: {:?}",
            r.library_trusted
        );
        // (The Cortex-M3 shifts and divides in line.)
        if *cpu != "cortex-m0plus" {
            continue;
        }
        // 64-bit shifts are straight-line code: proved.
        for (caller, routine) in [
            ("shl64", "__aeabi_llsl"),
            ("shr64", "__aeabi_llsr"),
            ("sar64", "__aeabi_lasr"),
        ] {
            assert_eq!(func(&r, routine).status, Status::Proved, "{cpu} {routine}:\n{d}");
            assert_eq!(rests_on(&r, caller, routine), "PROVED", "{cpu}:\n{d}");
            assert!(func(&r, caller).unconditional, "{cpu} {caller}:\n{d}");
        }
        // No divide instruction: libgcc's division routines are code of the image, proved to
        // divide by their steps of long division, and so are their callers.
        for (caller, routine) in [
            ("udiv", "__aeabi_uidiv"),
            ("umod", "__aeabi_uidivmod"),
            ("sdiv", "__aeabi_idiv"),
            ("smod", "__aeabi_idivmod"),
        ] {
            assert_eq!(func(&r, routine).status, Status::Proved, "{cpu} {routine}:\n{d}");
            assert_eq!(rests_on(&r, caller, routine), "PROVED", "{cpu}:\n{d}");
            assert_eq!(func(&r, caller).status, Status::Proved, "{cpu} {caller}:\n{d}");
            assert!(func(&r, caller).unconditional, "{cpu} {caller}:\n{d}");
        }
    }
    if ran == 0 {
        eprintln!("skipping: no arm-none-eabi-gcc");
    }
}

/// A routine that does not do what its name says is a difference, and exactly the results
/// that rest on it say so.
#[test]
fn wrong_library_routines_are_found() {
    type Case = (
        &'static str,
        &'static [&'static str],
        &'static str,
        &'static str,
        &'static [&'static str],
    );
    // (mini.c flag, bad.S flag, routine, a caller, callers that must stay unconditional)
    let cases: &[Case] = &[
        ("-DMUTANT=1", &[], "memset", "fill", &["copy", "len", "chr", "shl64"]),
        ("-DMUTANT=2", &[], "strlen", "len", &["fill", "copy", "chr"]),
        ("-DMUTANT=3", &[], "memcpy", "copy", &["fill", "len"]),
        (
            "-DMUTANT=0",
            &["-DBAD=1"],
            "__aeabi_llsl",
            "shl64",
            &["shr64", "sar64", "fill"],
        ),
        ("-DMUTANT=0", &["-DBAD=12"], "__popcountsi2", "pop", &["fill", "len"]),
    ];
    let mut ran = 0;
    for cpu in CPUS {
        for (mini, bad, routine, caller, others) in cases {
            // (The Cortex-M3 shifts in line: nothing rests on the routine there.)
            if routine.starts_with("__aeabi") && *cpu != "cortex-m0plus" {
                continue;
            }
            let mut units: Vec<(&str, &[&str])> = vec![("app.c", &[])];
            let mini = [*mini];
            units.push(("mini.c", &mini));
            if !bad.is_empty() {
                units.push(("bad.S", bad));
            }
            let Some(elf) = link(&format!("bad-{routine}"), cpu, &units) else {
                eprintln!("skipping: cannot build for {cpu}");
                continue;
            };
            ran += 1;
            let r = check(&elf, "app.c");
            let d = describe(&r);
            assert!(
                matches!(func(&r, routine).status, Status::Mismatch(_)),
                "{cpu} {routine}:\n{d}"
            );
            assert_eq!(rests_on(&r, caller, routine), "MISMATCH", "{cpu}:\n{d}");
            assert!(!func(&r, caller).unconditional, "{cpu} {caller}:\n{d}");
            assert!(r.has_mismatch(), "{cpu} {routine}:\n{d}");
            for o in *others {
                assert!(func(&r, o).unconditional, "{cpu} {routine}: {o}\n{d}");
            }
        }
        // A division routine that returns the dividend (Cortex-M0+ only: the M3 divides itself).
        if *cpu == "cortex-m0plus"
            && let Some(elf) = link(
                "bad-div",
                cpu,
                &[("app.c", &[]), ("mini.c", &[]), ("bad.S", &["-DBAD=2"])],
            )
        {
            let r = check(&elf, "app.c");
            let d = describe(&r);
            assert!(matches!(func(&r, "__aeabi_uidiv").status, Status::Mismatch(_)), "{d}");
            assert_eq!(rests_on(&r, "udiv", "__aeabi_uidiv"), "MISMATCH", "{d}");
            assert!(func(&r, "fill").unconditional, "{d}");
        }
    }
    if ran == 0 {
        eprintln!("skipping: no arm-none-eabi-gcc");
    }
}

/// libgcc's unsigned division for ARMv6-M, assembled from its source as it is, is proved; with
/// one change (a quotient one too large for the divisor 7, a step subtracting the divisor at
/// the wrong shift, the last quotient bit dropped, a comparison at the wrong shift) it is not,
/// and nor is the function that divides with it.
#[test]
fn division_routines_are_proved_by_their_steps() {
    let mut ran = 0;
    for bad in [9, 5, 6, 7, 8] {
        let flag = format!("-DBAD={bad}");
        let Some(elf) = link(
            &format!("div-{bad}"),
            "cortex-m0plus",
            &[("app.c", &[]), ("mini.c", &[]), ("bad.S", &[flag.as_str()])],
        ) else {
            eprintln!("skipping: cannot build for cortex-m0plus");
            continue;
        };
        ran += 1;
        let r = check(&elf, "app.c");
        let d = describe(&r);
        let (routine, caller) = (func(&r, "__aeabi_uidiv"), func(&r, "udiv"));
        if bad == 9 {
            assert_eq!(routine.status, Status::Proved, "{d}");
            assert_eq!(caller.status, Status::Proved, "{d}");
            assert!(caller.unconditional, "{d}");
        } else {
            assert!(!matches!(routine.status, Status::Proved), "BAD={bad}\n{d}");
            assert!(!matches!(caller.status, Status::Proved), "BAD={bad}\n{d}");
        }
        // (The other routines are libgcc's.)
        assert_eq!(func(&r, "sdiv").status, Status::Proved, "BAD={bad}\n{d}");
    }
    if ran == 0 {
        eprintln!("skipping: no arm-none-eabi-gcc");
    }
}

#[test]
fn division_qualification_respects_deadlines_and_retries_after_timeout() {
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    let Some(elf) = link(
        "div-deadline",
        "cortex-m0plus",
        &[("app.c", &[]), ("mini.c", &[]), ("bad.S", &["-DBAD=9"])],
    ) else {
        return;
    };
    let mut opts = Options::default();
    opts.jobs = 2;
    opts.only = vec!["__aeabi_uidiv".into()];
    opts.time_limit = Duration::ZERO;

    let report = check_with_options(&elf, "app.c", &[], &opts);
    let status = &func(&report, "__aeabi_uidiv").status;
    assert!(
        matches!(status, Status::Bounded(why) if why.contains("time limit")),
        "{status:?}"
    );

    // Keep the per-function limit fixed across these runs so the qualification cache key
    // is the same. The whole-run deadline is reached on the first run only.
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let cache = elf.with_extension(format!("{}-{nonce}.qualification-cache", std::process::id()));
    opts.cache = Some(cache.clone());
    opts.time_limit = Duration::from_secs(30);
    opts.deadline = Some(Instant::now());
    let report = check_with_options(&elf, "app.c", &[], &opts);
    let status = &func(&report, "__aeabi_uidiv").status;
    assert!(
        matches!(status, Status::Bounded(why) if why.contains("time limit")),
        "{status:?}"
    );
    assert!(
        !std::fs::read_dir(&cache)
            .unwrap()
            .any(|e| e.unwrap().path().extension().is_some_and(|x| x == "qualified"))
    );

    opts.deadline = None;
    let report = check_with_options(&elf, "app.c", &[], &opts);
    assert_eq!(
        func(&report, "__aeabi_uidiv").status,
        Status::Proved,
        "{}",
        describe(&report)
    );
}

/// libgcc's bit-counting routines (`__popcountsi2`, `__paritysi2`, `__paritydi2`, `__ffsdi2`,
/// `__clrsbsi2`, `__clrsbdi2`, `__clzdi2`, `__ctzdi2`) are proved against the built-ins they
/// compute, and so are the functions that call them; each one with one change (`bad.S`,
/// BAD=18 to 23) is a
/// difference, and the function that calls it is not proved.
#[test]
fn bit_routines_are_proved_against_their_builtins() {
    let routines = [
        ("pop", "__popcountsi2"),
        ("par", "__paritysi2"),
        ("par64", "__paritydi2"),
        ("ffs64", "__ffsdi2"),
        ("sign_bits", "__clrsbsi2"),
        ("sign_bits64", "__clrsbdi2"),
        ("lz64", "__clzdi2"),
        ("tz64", "__ctzdi2"),
    ];
    let mut ran = 0;
    for bad in [0, 18, 19, 20, 21, 22, 23] {
        let flag = format!("-DBAD={bad}");
        let Some(elf) = link(
            &format!("bits-{bad}"),
            "cortex-m0plus",
            &[("bits.c", &[]), ("bad.S", &[flag.as_str()])],
        ) else {
            eprintln!("skipping: cannot build for cortex-m0plus");
            continue;
        };
        ran += 1;
        let r = check(&elf, "bits.c");
        let d = describe(&r);
        let wrong = match bad {
            18 => Some("__popcountsi2"),
            19 => Some("__paritysi2"),
            20 => Some("__clrsbsi2"),
            21 => Some("__ffsdi2"),
            22 => Some("__clrsbdi2"),
            23 => Some("__ctzdi2"),
            _ => None,
        };
        for (caller, routine) in routines {
            if Some(routine) == wrong {
                assert!(
                    matches!(func(&r, routine).status, Status::Mismatch(_)),
                    "BAD={bad} {routine}\n{d}"
                );
                assert_eq!(rests_on(&r, caller, routine), "MISMATCH", "BAD={bad}\n{d}");
                assert!(!matches!(func(&r, caller).status, Status::Proved), "BAD={bad}\n{d}");
                assert!(!func(&r, caller).unconditional, "BAD={bad} {caller}\n{d}");
            } else {
                assert_eq!(func(&r, routine).status, Status::Proved, "BAD={bad} {routine}\n{d}");
                assert_eq!(rests_on(&r, caller, routine), "PROVED", "BAD={bad}\n{d}");
                assert_eq!(func(&r, caller).status, Status::Proved, "BAD={bad} {caller}\n{d}");
            }
        }
    }
    if ran == 0 {
        eprintln!("skipping: no arm-none-eabi-gcc");
    }
}

/// A Thumb caller at 0x1000, with the byte loop from mini.c at 0x1020.
/// The optional call to touch at 0x1030 has no source contract.
fn after_large_fill(source: &str, caller: &[u16]) -> Status {
    let mut code = caller.to_vec();
    assert!(code.len() <= 16);
    code.resize(16, 0xbf00);
    code.extend([0x4402, 0x4603, 0x4293, 0xd100, 0x4770, 0xf803, 0x1b01, 0xe7f9]); // memset
    code.extend([0x2201, 0xf880, 0x2400, 0x4770]); // touch sets byte 1024 to 1
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    let names = "1000 20 T init\n1020 10 T memset\n1030 8 T touch\n";
    let mut image = cverif::image::Image::from_raw(&bytes, 0x1000, names).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    let mut opts = cverif::c::Options::for_image(&image);
    opts.hosted = Some(true);
    let src = format!("void *memset(void *, int, unsigned); {source}");
    let p = cverif::c::parse_text("init.c", &src, &opts).unwrap();
    let r = verify(&p, &image, &Options::default());
    assert_eq!(func(&r, "memset").status, Status::Proved, "{}", describe(&r));
    func(&r, "init").status.clone()
}

/// GCC -Os drops seq = 0 after clearing the entire 1028-byte object (#295).
#[test]
fn large_fill_covers_a_redundant_store() {
    let src = "
        typedef unsigned char byte;
        typedef struct {
            byte data[1005], *buf_ptr;
            unsigned len;
            byte seq, cmd;
            unsigned cid;
            byte initialized;
        } State;
        void init(State *s, byte cmd) {
            memset(s, 0, sizeof(State));
            s->seq = 0;
            s->cmd = cmd;
            s->initialized = 1;
        }";
    let mut code = [
        0xb510, 0xf240, 0x4204, 0x460c, 0x2100, 0xf000, 0xf809, // save cmd; memset(s, 0, 1028)
        0x2201, 0xf880, 0x43f9, 0xf880, 0x2400, 0xbd10, // store cmd and initialized
    ];
    assert_eq!(after_large_fill(src, &code), Status::Proved);
    for changed in [src.replace("seq = 0", "seq = 1"), src.replace("s, 0,", "s, 1,")] {
        let status = after_large_fill(&changed, &code);
        assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    }
    code[7] = 0x2200; // The actual store of initialized must still agree.
    let status = after_large_fill(src, &code);
    assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
}

#[test]
fn large_fill_is_applied_per_byte_below_later_stores() {
    let src = "void init(unsigned *p) { memset(p, 0x5a, 1026); p[256] = 0x11115a5a; }";
    let code = [
        0xb510, 0xf240, 0x4202, 0x215a, 0xf000, 0xf80a, // memset(p, 0x5a, 1026)
        0xf241, 0x1211, 0xf8a0, 0x2402, 0xbd10, // store halfword 0x1111 at byte 1026
    ];
    assert_eq!(after_large_fill(src, &code), Status::Proved);
    for wrong in ["11115a5b", "11105a5a"] {
        let status = after_large_fill(&src.replace("11115a5a", wrong), &code);
        assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    }
    // The fill alone cannot account for the upper two bytes.
    let omitted = [&code[..6], &[0xbd10]].concat();
    let status = after_large_fill(&src.replace("11115a5a", "5a5a5a5a"), &omitted);
    assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
}

#[test]
fn large_fill_expires_when_another_call_changes_memory() {
    let first = [0xb510, 0xf240, 0x4204, 0x2100, 0xf000, 0xf80a]; // memset(p, 0, 1028)
    let src = "void init(unsigned *p) {
        memset(p, 0, 1028); p[0] = 0;
        memset(p, 0x5a, 1028); p[256] = 0x5a5a5a5a;
    }";
    let twice = [&first[..], &[0xf240, 0x4204, 0x215a, 0xf000, 0xf805, 0xbd10]].concat();
    assert_eq!(after_large_fill(src, &twice), Status::Proved);
    // Check the first fill at the next call and the second at return.
    for wrong in [src.replace("p[0] = 0", "p[0] = 0x5a"), src.replace("0x5a5a5a5a", "0")] {
        let status = after_large_fill(&wrong, &twice);
        assert!(matches!(status, Status::Mismatch(_)), "{status:?}");
    }

    let src = "void touch(void *); void init(unsigned *p) { memset(p, 0, 1028); touch(p); p[256] = 0; }";
    let unknown = [&first[..], &[0xf000, 0xf810, 0xbd10]].concat(); // call touch and return
    let status = after_large_fill(src, &unknown);
    assert!(
        matches!(&status, Status::Mismatch(why) if why.contains("memory at return")),
        "{status:?}"
    );
}

/// A Thumb caller of a signed divmod routine returns its r1 (the remainder).
/// Keep the code independent of the installed compiler and its runtime.
fn raw_divmod(name: &str, helper: &[u16], source: &str) -> Report {
    // push {r4,lr}; bl 100a; mov r0,r1; pop {r4,pc}
    let caller = [0xb510u16, 0xf000, 0xf802, 0x4608, 0xbd10];
    let code: Vec<u8> = caller.iter().chain(helper).flat_map(|w| w.to_le_bytes()).collect();
    let names = format!("1000 T weekday\n100a T {name}\n");
    let mut image = cverif::image::Image::from_raw(&code, 0x1000, &names).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
    let p = cverif::c::parse_text("weekday.c", source, &Default::default()).unwrap();
    verify(&p, &image, &Options::default())
}

const WEEKDAY: &str = "int weekday(int x,int y) { return x % y; }";
// sdiv r2,r0,r1; mls r1,r2,r1,r0; mov r0,r2; bx lr
const SDIVMOD: &[u16] = &[0xfb90, 0xf2f1, 0xfb02, 0x0111, 0x4610, 0x4770];

#[test]
fn division_contract_covers_wrapping_signed_overflow() {
    let r = raw_divmod("divide", SDIVMOD, WEEKDAY);
    assert_eq!(func(&r, "weekday").status, Status::Proved, "{}", describe(&r));
    // Save the divisor in r3. After SDIV and MLS, change the remainder to 1
    // only when the quotient is INT_MIN and the divisor was -1.
    let mut bad = vec![0x460b];
    bad.extend_from_slice(&SDIVMOD[..5]);
    bad.extend([0xf1b2, 0x4f00, 0xd103, 0xf113, 0x0f01, 0xd100, 0x2101, 0x4770]);
    let r = raw_divmod("divide", &bad, WEEKDAY);
    assert_ne!(func(&r, "weekday").status, Status::Proved, "{}", describe(&r));
}

/// Issue #172. A C definition is a separate claim about the same machine code.
/// Neither its presence nor a proof against that source establishes division.
#[test]
fn supplied_division_source_does_not_replace_the_contract() {
    let name = "__aeabi_idivmod";
    let pair = "typedef unsigned long long pair;";
    let correct = "pair __aeabi_idivmod(int x,int y) { return ((pair)(unsigned)(x%y)<<32) | (unsigned)(x/y); }";
    let r = raw_divmod(name, SDIVMOD, &format!("{pair} {correct} {WEEKDAY}"));
    for f in [name, "weekday"] {
        assert_eq!(func(&r, f).status, Status::Proved, "{}", describe(&r));
    }
    assert!(func(&r, "weekday").unconditional);
    assert!(func(&r, "weekday").modulo.is_empty());

    // The linked code is right even if the supplied helper source is wrong.
    let zero = "pair __aeabi_idivmod(int x,int y) { return 0; }";
    let source = format!("{pair} {zero} {WEEKDAY}");
    let r = raw_divmod(name, SDIVMOD, &source);
    assert!(matches!(func(&r, name).status, Status::Mismatch(_)), "{}", describe(&r));
    assert_eq!(func(&r, "weekday").status, Status::Proved, "{}", describe(&r));

    // movs r0,#0; movs r1,#0; bx lr. Matches its source but cannot implement %.
    let bad = [0x2000, 0x2100, 0x4770];
    let r = raw_divmod(name, &bad, &source);
    assert_eq!(func(&r, name).status, Status::Proved, "{}", describe(&r));
    assert!(
        matches!(func(&r, "weekday").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );

    // A correct quotient by itself is insufficient. Replace MLS with
    // movs r1,#1; nop, leaving the SDIV and the move to r0 unchanged.
    let mut wrong_rem = SDIVMOD.to_vec();
    wrong_rem[2..4].copy_from_slice(&[0x2101, 0xbf00]);
    let r = raw_divmod(name, &wrong_rem, &source);
    assert!(
        matches!(&func(&r, "weekday").status, Status::Inconclusive(s) if s.contains(name)),
        "{}",
        describe(&r)
    );

    // An explicit source call is still compared as a call.
    let explicit = "int weekday(int x,int y) { return __aeabi_idivmod(x,y) >> 32; }";
    let r = raw_divmod(name, &bad, &format!("{pair} {zero} {explicit}"));
    assert_eq!(func(&r, "weekday").status, Status::Proved, "{}", describe(&r));
}

/// GCC 16.2.1 -Os, Cortex-M0 (#314). The binary calls __aeabi_llsl where
/// the source shifts. Its implementation also has a C definition.
#[test]
fn supplied_shift_source_and_the_shift_itself_are_checked_independently() {
    let name = "__aeabi_llsl";
    let shift = "x << (i & 63)";
    let helper = "
        Wide __aeabi_llsl(Wide x, unsigned n) {
            unsigned lo = x, hi = x >> 32;
            if (n >= 64) return 0;
            if (n >= 32) return (Wide)(lo << (n - 32)) << 32;
            if (!n) return x;
            hi = (hi << n) | (lo >> (32 - n));
            return ((Wide)hi << 32) | (lo << n);
        }";
    let code = [
        0xb510, 0x2a3f, 0xd810, 0x2a1f, 0xd904, // dispatch on n
        0x0001, 0x3a20, 0x4091, 0x2000, 0xbd10, // 32..63
        0x2a00, 0xd0fc, 0x2320, 0x0004, 0x1a9b, 0x4091, 0x40dc, 0x4090, 0x4321, 0xe7f4, // 0..31
        0x2000, 0x0001, 0xe7f1, // >= 64
    ];
    let check = |body: &[u16], definition: &str, expr: &str, only: bool| {
        let caller = [0x233fu16, 0xb510, 0x401a, 0xf000, 0xf801, 0xbd10]; // mask r2; bl 1000c
        let bytes: Vec<_> = caller.iter().chain(body).flat_map(|w| w.to_le_bytes()).collect();
        let names = "10000 c T place\n1000c 2e T __aeabi_llsl\n";
        let mut image = cverif::image::Image::from_raw(&bytes, 0x10000, names).unwrap();
        image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m0").unwrap();
        let src = format!(
            "typedef unsigned long long Wide;
             {definition}
             Wide place(Wide x, unsigned i) {{ return {expr}; }}"
        );
        let p = cverif::c::parse_text("place.c", &src, &cverif::c::Options::for_image(&image)).unwrap();
        let mut opts = Options::default();
        if only {
            opts.only.push("place".into());
        }
        verify(&p, &image, &opts)
    };

    // Without the definition the caller rests on the library proof.
    let r = check(&code, "", shift, false);
    assert_eq!(rests_on(&r, "place", name), "PROVED", "{}", describe(&r));
    assert!(func(&r, "place").unconditional);

    // Set the low bit for counts 32..63, independently in the binary and C.
    let mut bad = code;
    bad[8] = 0x2001; // movs r0,#1
    let wrong = helper.replace("<< 32;", "<< 32 | 1;");
    for (body, definition, correct_shift, matches_source) in [
        (&code, helper, true, true),
        (&code, wrong.as_str(), true, false),
        (&bad, helper, false, false),
        (&bad, wrong.as_str(), false, true),
    ] {
        let r = check(body, definition, shift, false);
        let d = describe(&r);
        assert!(func(&r, name).library.is_none(), "{d}");
        for (f, proved) in [(name, matches_source), ("place", correct_shift)] {
            let result = func(&r, f);
            if proved {
                assert_eq!(result.status, Status::Proved, "{d}");
                assert!(result.unconditional && result.modulo.is_empty(), "{d}");
            } else {
                assert!(matches!(result.status, Status::Mismatch(_)), "{d}");
            }
        }
    }

    let r = check(&code, helper, shift, true);
    assert!(func(&r, "place").unconditional, "{}", describe(&r));

    // Explicit calls still depend on the callee's source proof.
    let r = check(&bad, helper, "__aeabi_llsl(x, i & 63)", false);
    assert_eq!(rests_on(&r, "place", name), "MISMATCH", "{}", describe(&r));
    assert!(!func(&r, "place").unconditional);

    // A symbol and C definition alone do not supply the missing instructions.
    let r = check(&[], helper, shift, false);
    assert!(
        matches!(&func(&r, "place").status, Status::Unsupported(s) if s.contains("whose code is not in the input")),
        "{}",
        describe(&r)
    );
}

/// #289. The source only takes the remainder in the true arm. A merged
/// region must retain that operation when the binary calls its helper.
#[test]
fn merged_guard_retains_the_remainder_with_a_supplied_divmod() {
    // GCC -Og Cortex-M0 caller, with BL retargeted to a short Cortex-M3
    // divmod implementation so the test needs neither a toolchain nor libgcc.
    let code = [
        0xb510u16, 0x000c, 0x2807, 0xd908, // push {r4,lr}; movs r4,r1; cmp r0,#7; bls done
        0x2103, 0xf000, 0xf808, 0x2900, 0xd101, // movs r1,#3; bl divmod; cmp r1,#0; bne clear
        0x2302, 0x431c, 0x2304, 0x439c, // movs r3,#2; orrs r4,r3; clear: movs r3,#4; bics r4,r3
        0x0020, 0xbd10, // done: movs r0,r4; pop {r4,pc}
        0xfbb0, 0xf2f1, 0xfb02, 0x0111, 0x4610, 0x4770, // udiv; mls; mov r0,r2; bx lr
    ];
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    let names = "1000 T tick\n101e T __aeabi_uidivmod\n";
    let mut image = cverif::image::Image::from_raw(&bytes, 0x1000, names).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
    let source = "
        unsigned tick(unsigned n, unsigned v) {
            if (n >= 8) {
                if (n % 3 == 0) v |= 2u;
                v &= ~4u;
            }
            return v;
        }
        unsigned long long __aeabi_uidivmod(unsigned n, unsigned d) {
            return ((unsigned long long)(n % d) << 32) | (n / d);
        }";
    let check = |src: &str, image: &cverif::image::Image, joins: bool| {
        let p = cverif::c::parse_text("ticks.c", src, &Default::default()).unwrap();
        let mut opts = Options::default();
        opts.merge_only = true;
        opts.joins = joins;
        verify(&p, image, &opts)
    };
    for joins in [false, true] {
        let r = check(source, &image, joins);
        for name in ["tick", "__aeabi_uidivmod"] {
            assert_eq!(func(&r, name).status, Status::Proved, "{}", describe(&r));
        }
        assert!(func(&r, "tick").unconditional);
        assert_eq!(func(&r, "tick").paths, 2);
        let r = check(&source.replace("n % 3", "n % 5"), &image, joins);
        assert!(
            matches!(func(&r, "tick").status, Status::Mismatch(_)),
            "{}",
            describe(&r)
        );
    }
    // A source remainder on one arm cannot justify the contract when
    // the binary passes zero on its call path (movs r1,#0).
    image.segments[0].data[8] = 0;
    let r = check(source, &image, true);
    assert!(
        matches!(&func(&r, "tick").status, Status::Inconclusive(reason) if reason.contains("divisor")),
        "{}",
        describe(&r)
    );
}

#[test]
fn implicit_division_checks_timing_of_both_operands() {
    let src = "unsigned long long __aeabi_idivmod(int x) { return 0; }
        __attribute__((cverif_constant_time)) int weekday(int x, __attribute__((cverif_secret)) int y) {
            return x % y;
        }";
    let r = raw_divmod("__aeabi_idivmod", SDIVMOD, src);
    let ct = func(&r, "weekday").constant_time.as_ref().expect("marked");
    assert_eq!(ct.claim, "violation", "{ct:?}");
}

#[test]
fn conversion_cannot_borrow_an_alias_division_proof() {
    // caller tail-calls the conversion. The routine does exactly unsigned
    // division, which satisfies its other name but cannot prove this call.
    let code = [0x00, 0xe0, 0x00, 0xbf, 0xb0, 0xfb, 0xf1, 0xf0, 0x70, 0x47]; // b 1004; nop; udiv r0,r0,r1; bx lr
    let names = "1000 T caller\n1004 T __aeabi_ui2f\n1004 T __aeabi_uidiv\n";
    let mut image = cverif::image::Image::from_raw(&code, 0x1000, names).unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m3").unwrap();
    let src = "float caller(unsigned x) { return (float)x; }";
    let p = cverif::c::parse_text("aliases.c", src, &Default::default()).unwrap();
    let r = verify(&p, &image, &Options::default());
    assert!(
        matches!(func(&r, "__aeabi_ui2f").status, Status::Mismatch(_)),
        "{}",
        describe(&r)
    );
    assert!(
        matches!(func(&r, "caller").status, Status::Inconclusive(_)),
        "{}",
        describe(&r)
    );
}

/// Soft-float routines: a comparison is proved against C's comparison of the operands (the
/// model gives it exactly), and one that compares the bits as integers is a difference; an
/// addition, correct (libgcc's) or wrong for one class of operands, has no contract its
/// code is proved against, and nothing that rests on it is proved.
#[test]
fn soft_float_routines_rest_on_their_code() {
    let mut ran = 0;
    for bad in [0, 10, 11] {
        let flag = format!("-DBAD={bad}");
        let Some(elf) = link(
            &format!("float-{bad}"),
            "cortex-m0plus",
            &[("app.c", &[]), ("mini.c", &[]), ("bad.S", &[flag.as_str()])],
        ) else {
            eprintln!("skipping: cannot build for cortex-m0plus");
            continue;
        };
        ran += 1;
        let r = check(&elf, "app.c");
        let d = describe(&r);
        assert!(!matches!(func(&r, "fadd").status, Status::Proved), "BAD={bad}\n{d}");
        if bad == 11 {
            assert!(matches!(func(&r, "__aeabi_fcmplt").status, Status::Mismatch(_)), "{d}");
            assert!(!matches!(func(&r, "flt").status, Status::Proved), "{d}");
        } else {
            assert_eq!(func(&r, "__aeabi_fcmplt").status, Status::Proved, "BAD={bad}\n{d}");
            assert_eq!(func(&r, "flt").status, Status::Proved, "BAD={bad}\n{d}");
            assert!(func(&r, "flt").unconditional, "BAD={bad}\n{d}");
        }
    }
    if ran == 0 {
        eprintln!("skipping: no arm-none-eabi-gcc");
    }
}

/// A call that reaches its target through a linker stub is a call to the target.
#[test]
fn linker_stubs_are_calls_to_their_targets() {
    let mut ran = 0;
    for cpu in CPUS {
        let Some(elf) = link("far", cpu, &[("far.c", &["-DBUILD"])]) else {
            eprintln!("skipping: cannot build for {cpu}");
            continue;
        };
        ran += 1;
        let r = check(&elf, "far.c");
        let d = describe(&r);
        assert_eq!(r.veneers, 3, "{cpu}:\n{d}");
        for f in [
            "far_add",
            "far_twice",
            "near_mul",
            "use",
            "use2",
            "back",
            "twin",
            "is_twin",
            "via",
        ] {
            assert_eq!(func(&r, f).status, Status::Proved, "{cpu} {f}:\n{d}");
            assert!(func(&r, f).unconditional, "{cpu} {f}:\n{d}");
        }
        // (A call through a stub is bound like a direct one: `far_twice` rests on `far_add`.)
        assert_eq!(rests_on(&r, "far_twice", "far_add"), "PROVED", "{cpu}:\n{d}");
        // Every byte of the stubs is accounted for.
        assert_eq!(r.bin.0, r.bin.1, "{cpu}: {:?}\n{d}", r.bin);
        // The stub of another function is a call to that other function.
        let elf = link("far-m1", cpu, &[("far.c", &["-DBUILD", "-DMUTANT=1"])]).unwrap();
        let r = check(&elf, "far.c");
        assert!(
            matches!(func(&r, "use").status, Status::Mismatch(_)),
            "{cpu}:\n{}",
            describe(&r)
        );
        assert_eq!(func(&r, "use2").status, Status::Proved, "{cpu}:\n{}", describe(&r));
    }
    if ran == 0 {
        eprintln!("skipping: no arm-none-eabi-gcc");
    }
}

/// Start-up code that copies and clears sections: loops in the source and calls to `memcpy`
/// and `memset` in the binary (what -O2 makes of the loops), or the other way round, are the
/// same stores at the addresses the linker fixed.
#[test]
fn startup_loops_and_library_calls_are_the_same() {
    // The binary: (flags of start.c), and how the source is read.
    const LOOPS: &[&str] = &[];
    const TO_CALLS: &[&str] = &["-O2", "-ftree-loop-distribute-patterns"];
    const CALLS: &[&str] = &["-DCALLS"];
    let mut ran = 0;
    for cpu in CPUS {
        for (what, flags, defines) in [
            ("loops, loops", LOOPS, &[][..]),
            ("loops made calls by the compiler", TO_CALLS, &[][..]),
            ("calls in the binary, loops in the source", CALLS, &[][..]),
            ("loops in the binary, calls in the source", LOOPS, &["CALLS"][..]),
            ("calls, calls", CALLS, &["CALLS"][..]),
        ] {
            let build = |tag: &str, mutant: &str| {
                let mut f: Vec<&str> = flags.to_vec();
                f.push(mutant);
                link_with(tag, cpu, &[("start.c", &f), ("mini.c", &[])], "start.ld")
            };
            let Some(elf) = build("start", "-DMUTANT=0") else {
                eprintln!("skipping: cannot build for {cpu}");
                continue;
            };
            ran += 1;
            let r = check_with(&elf, "start.c", defines);
            let d = describe(&r);
            assert_eq!(func(&r, "Reset_Handler").status, Status::Proved, "{cpu}, {what}:\n{d}");
            assert!(!r.has_mismatch(), "{cpu}, {what}:\n{d}");
            for mutant in ["-DMUTANT=1", "-DMUTANT=2"] {
                let elf = build("start-m", mutant).unwrap();
                let r = check_with(&elf, "start.c", defines);
                assert!(
                    matches!(func(&r, "Reset_Handler").status, Status::Mismatch(_)),
                    "{cpu}, {what}, {mutant}:\n{}",
                    describe(&r)
                );
            }
        }
    }
    if ran == 0 {
        eprintln!("skipping: no arm-none-eabi-gcc");
    }
}

/// The first byte of .data and the word-sized declaration of the
/// section boundary share an address but describe different things.
#[test]
fn linker_boundary_at_byte_object() {
    for (tag, flag, correct) in [("byte", "-DMUTANT=0", true), ("byte-bad", "-DMUTANT=1", false)] {
        let Some(elf) = link_with(tag, "cortex-m4", &[("start_byte.c", &[flag])], "start.ld") else {
            return;
        };
        let r = check(&elf, "start_byte.c");
        let status = &func(&r, "Reset_Handler").status;
        if correct {
            assert_eq!(*status, Status::Proved, "{}", describe(&r));
        } else {
            assert!(matches!(status, Status::Mismatch(_)), "{}", describe(&r));
        }
    }
}

/// `abs`, `labs` and `llabs` called by a freestanding unit (#88): the calls are the absolute
/// value, resting on the routines of the image, which are verified against it and checked as
/// constant time for a constant-time caller that gives them secrets.
#[test]
fn absolute_values_called_by_a_freestanding_unit() {
    let cpu = "cortex-m3";
    let inc = format!("-I{}", Path::new(env!("CARGO_MANIFEST_DIR")).join("include").display());
    let check = |elf: &Path| {
        let image = cverif::inputs::load(&std::fs::read(elf).unwrap(), 0, &[], &[], None).unwrap();
        let mut copts = cverif::c::Options::for_image(&image);
        copts
            .include_dirs
            .push(Path::new(env!("CARGO_MANIFEST_DIR")).join("include"));
        let prog = cverif::c::parse_files(&[corpus("absuse.c")], &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        verify(&prog, &image, &opts)
    };
    let ct = |f: &cverif::verify::FuncReport| f.constant_time.as_ref().map_or("none", |c| c.claim);
    // (absuse.c mutant, abs.S variant)
    let build = |mutant: &str, bad: &str| {
        let m = format!("-DMUTANT={mutant}");
        let b = format!("-DBAD={bad}");
        link_with(
            &format!("abs-{mutant}-{bad}"),
            cpu,
            &[("absuse.c", &[&m, &inc, "-g"]), ("abs.S", &[&b])],
            "link.ld",
        )
    };
    let Some(elf) = build("0", "0") else {
        eprintln!("skipping: cannot build for {cpu}");
        return;
    };
    let r = check(&elf);
    let d = describe(&r);
    for (caller, routine) in [("sum2", "abs"), ("lsum", "labs"), ("lla", "llabs"), ("ct_abs", "abs")] {
        assert_eq!(func(&r, caller).status, Status::Proved, "{caller}:\n{d}");
        assert_eq!(func(&r, routine).status, Status::Proved, "{routine}:\n{d}");
        assert!(func(&r, routine).library.is_some(), "{routine}:\n{d}");
        assert_eq!(rests_on(&r, caller, routine), "PROVED", "{d}");
        assert!(func(&r, caller).unconditional, "{caller}:\n{d}");
        assert!(func(&r, caller).assumes.is_empty(), "{caller}:\n{d}");
    }
    assert_eq!(ct(func(&r, "ct_abs")), "proved", "{d}");
    assert_eq!(ct(func(&r, "abs")), "proved", "{d}");

    // The binary takes the absolute value of another element, or calls another function
    // (one that computes the same, but is not the library's).
    for mutant in ["1", "2"] {
        let Some(elf) = build(mutant, "0") else { continue };
        let r = check(&elf);
        let d = describe(&r);
        assert!(matches!(func(&r, "sum2").status, Status::Mismatch(_)), "{mutant}:\n{d}");
    }
    // An `abs` that returns its argument: a difference, which the callers rest on.
    if let Some(elf) = build("0", "1") {
        let r = check(&elf);
        let d = describe(&r);
        assert!(matches!(func(&r, "abs").status, Status::Mismatch(_)), "{d}");
        assert_eq!(rests_on(&r, "sum2", "abs"), "MISMATCH", "{d}");
        assert!(!func(&r, "sum2").unconditional, "{d}");
        assert!(r.has_mismatch(), "{d}");
        assert_ne!(ct(func(&r, "ct_abs")), "proved", "{d}");
        assert!(func(&r, "lsum").unconditional, "{d}");
    }
    // An `abs` that branches on the sign: the constant-time caller that gives it a secret is
    // not constant time.
    if let Some(elf) = build("0", "2") {
        let r = check(&elf);
        let d = describe(&r);
        assert!(matches!(func(&r, "abs").status, Status::CtViolation(_)), "{d}");
        assert!(matches!(func(&r, "ct_abs").status, Status::CtViolation(_)), "{d}");
        assert_eq!(ct(func(&r, "ct_abs")), "violation", "{d}");
    }
    // Without the routines in the image (an object file): the calls are calls of external
    // functions, compared as the calls the source makes (with their arguments), and nothing
    // is taken from the names; the secret may not be given to an `abs` that is not here.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library");
    let obj = dir.join(format!("absuse-{}.o", std::process::id()));
    if run(Command::new("arm-none-eabi-gcc")
        .args(["-mcpu=cortex-m3", "-mthumb", "-Os", "-g", "-ffreestanding", &inc, "-c"])
        .arg(corpus("absuse.c"))
        .arg("-o")
        .arg(&obj))
    {
        let r = check(&obj);
        let d = describe(&r);
        for f in ["sum2", "lsum", "lla"] {
            assert_eq!(func(&r, f).status, Status::Proved, "{f}:\n{d}");
            assert!(func(&r, f).assumes.is_empty(), "{f}: {:?}", func(&r, f).assumes);
        }
        assert!(matches!(func(&r, "ct_abs").status, Status::CtViolation(_)), "{d}");
    }
}

/// Loops GCC makes calls of `strlen` and `memset` of (loop-idiom recognition, on at `-O2` and
/// `-Os`): ST's `USBD_GetLen` inlined into `USBD_GetString`, an index counted to the
/// terminator, fills of bytes and of words.  The binaries are GCC 16's code (`idiom-*.S`),
/// which makes the calls from the first byte (`-Os`) or from the second after testing the
/// first (`-O2`).  A call on another pointer, of another count or value, a source loop that
/// stops at another byte or after a bound, or fills with something else, is not proved.
#[test]
fn loops_the_binary_makes_library_calls_of() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library");
    std::fs::create_dir_all(&dir).unwrap();
    // (Linked with the small C library, whose strlen and memset the calls reach.)
    let build = |cpu: &str, file: &str, bad: u32| -> Option<PathBuf> {
        let b = format!("-DBAD={bad}");
        link(&format!("{file}-{bad}"), cpu, &[(file, &[b.as_str()]), ("mini.c", &[])])
    };
    let object = |cpu: &str, file: &str| -> Option<PathBuf> {
        let obj = dir.join(format!("{file}-{}.o", std::process::id()));
        run(Command::new("arm-none-eabi-gcc")
            .args([&format!("-mcpu={cpu}"), "-mthumb", "-DBAD=0", "-c"])
            .arg(corpus(file))
            .arg("-o")
            .arg(&obj))
        .then_some(obj)
    };
    let check = |obj: &Path, mutant: u32, hosted: bool| -> Report {
        let image = cverif::inputs::load(&std::fs::read(obj).unwrap(), 0, &[], &[], None).unwrap();
        let mut copts = cverif::c::Options::for_image(&image);
        copts.defines.push(("MUTANT".to_string(), mutant.to_string()));
        copts.hosted = Some(hosted);
        let prog = cverif::c::parse_files(&[corpus("idiom.c")], &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        verify(&prog, &image, &opts)
    };
    const ALL: [&str; 5] = ["USBD_GetString", "count", "span", "fill", "zero_words"];
    for (cpu, file) in [("cortex-m33", "idiom-m33.S"), ("cortex-m0plus", "idiom-m0.S")] {
        let Some(obj) = build(cpu, file, 0) else {
            eprintln!("skipping: cannot build for {cpu}");
            continue;
        };
        let r = check(&obj, 0, true);
        let d = describe(&r);
        for f in ALL {
            assert_eq!(func(&r, f).status, Status::Proved, "{cpu} {f}:\n{d}");
        }
        // Freestanding as hosted: the results rest on the image's strlen and memset, which
        // are verified against what the names promise, and assume nothing of the library.
        // (Only which compiler built the unit: the image has no debug records, and the
        // source includes headers that depend on it.)
        let r = check(&obj, 0, false);
        let d = describe(&r);
        for (f, routine) in [("USBD_GetString", "strlen"), ("count", "strlen")] {
            assert_eq!(func(&r, f).status, Status::Proved, "{cpu} {f}:\n{d}");
            let assumes = &func(&r, f).assumes;
            assert!(
                assumes.iter().all(|a| a.ends_with(cverif::verify::ASSUMED_COMPILER)),
                "{cpu} {f}: {assumes:?}\n{d}"
            );
            assert_eq!(rests_on(&r, f, routine), "PROVED", "{cpu} {f}:\n{d}");
        }
        // An object file has no code of them: the call is one of an external function,
        // which no loop of the source is.
        if let Some(obj) = object(cpu, file) {
            let r = check(&obj, 0, true);
            let d = describe(&r);
            for f in ["USBD_GetString", "count"] {
                assert_ne!(func(&r, f).status, Status::Proved, "{cpu} {f} in an object file:\n{d}");
            }
        }
        // The source's loop stops at '\n', or after 64 bytes; the fill stores 1, the index,
        // one byte more; the words are filled with 1; the index counted is a byte.
        for (mutant, f) in [
            (1, "USBD_GetString"),
            (2, "USBD_GetString"),
            (3, "fill"),
            (4, "fill"),
            (5, "fill"),
            (6, "zero_words"),
            (7, "count"),
        ] {
            let r = check(&obj, mutant, true);
            let d = describe(&r);
            assert!(
                matches!(func(&r, f).status, Status::Mismatch(_)),
                "{cpu} MUTANT={mutant} {f}:\n{d}"
            );
            for g in ALL.iter().filter(|&&g| g != f) {
                assert_eq!(func(&r, g).status, Status::Proved, "{cpu} MUTANT={mutant} {g}:\n{d}");
            }
        }
    }
    // The binary's strlen is of another pointer, or of the second byte without testing the
    // first; its memset sets one byte more, stores zero, or sets half the words.
    for (cpu, file, bad, f) in [
        ("cortex-m33", "idiom-m33.S", 1, "USBD_GetString"),
        ("cortex-m33", "idiom-m33.S", 2, "count"),
        ("cortex-m0plus", "idiom-m0.S", 1, "USBD_GetString"),
        ("cortex-m0plus", "idiom-m0.S", 6, "count"),
        ("cortex-m0plus", "idiom-m0.S", 3, "fill"),
        ("cortex-m0plus", "idiom-m0.S", 4, "fill"),
        ("cortex-m0plus", "idiom-m0.S", 5, "zero_words"),
    ] {
        let Some(obj) = build(cpu, file, bad) else { continue };
        let r = check(&obj, 0, true);
        let d = describe(&r);
        assert!(
            matches!(func(&r, f).status, Status::Mismatch(_)),
            "{cpu} BAD={bad} {f}:\n{d}"
        );
    }
}

/// libgcc's switch dispatcher (`__gnu_thumb1_case_uqi`) is followed as code: its
/// instructions run on the caller's path, so one that does more than dispatch (here, clears
/// a global the caller reads back) is a difference in the caller, not trusted by its name.
/// An object file that is not linked has no code for it: the caller is not verified.
#[test]
fn switch_dispatchers_are_code_not_names() {
    let cpu = "cortex-m0plus";
    let Some(good) = link("switch", cpu, &[("switch.c", &[])]) else {
        eprintln!("skipping: cannot build for {cpu}");
        return;
    };
    let r = check(&good, "switch.c");
    let d = describe(&r);
    assert_eq!(func(&r, "sw").status, Status::Proved, "{d}");
    assert!(func(&r, "sw").unconditional, "{d}");
    let Some(evil) = link("switch-bad", cpu, &[("switch.c", &[]), ("bad.S", &["-DBAD=3"])]) else {
        return;
    };
    let r = check(&evil, "switch.c");
    let d = describe(&r);
    assert!(matches!(func(&r, "sw").status, Status::Mismatch(_)), "{d}");
    // Not linked: nothing says where the dispatcher continues.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library");
    let obj = dir.join(format!("switch-{}.o", std::process::id()));
    if !run(Command::new("arm-none-eabi-gcc")
        .args([&format!("-mcpu={cpu}"), "-mthumb", "-Os", "-ffreestanding", "-c"])
        .arg(corpus("switch.c"))
        .arg("-o")
        .arg(&obj))
    {
        return;
    }
    let r = check(&obj, "switch.c");
    let d = describe(&r);
    assert!(matches!(func(&r, "sw").status, Status::Unsupported(_)), "{d}");
}

/// Compile `units` (file, flags) for Cortex-M0 at -Os and link them: with `ld -Ttext` and
/// nothing else where `libgcc` is false (as issue #118 builds its image), else with the C
/// compiler, `link.ld` and libgcc.  `entry` is the image's entry point.
fn link_m0(tag: &str, units: &[(&str, &[&str])], libgcc: bool, entry: &str) -> Option<PathBuf> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!("{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
    let mut objs = Vec::new();
    for (i, (f, flags)) in units.iter().enumerate() {
        let o = dir.join(format!("{tag}-{i}-{uniq}.o"));
        if !run(Command::new("arm-none-eabi-gcc")
            .args([
                "-mcpu=cortex-m0",
                "-mthumb",
                "-Os",
                "-ffreestanding",
                "-fno-stack-protector",
                "-c",
            ])
            .args(*flags)
            .arg(corpus(f))
            .arg("-o")
            .arg(&o))
        {
            return None;
        }
        objs.push(o);
    }
    let out = dir.join(format!("{tag}-{uniq}.elf"));
    let ok = if libgcc {
        run(Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m0", "-mthumb", "-nostdlib"])
            .arg(format!("-Wl,-T,{}", corpus("link.ld").display()))
            .arg(format!("-Wl,-e,{entry}"))
            .args(&objs)
            .arg("-o")
            .arg(&out)
            .arg("-lgcc"))
    } else {
        run(Command::new("arm-none-eabi-ld")
            .args(["-Ttext=0x8000", "-e", entry])
            .arg("-o")
            .arg(&out)
            .args(&objs))
    };
    ok.then_some(out)
}

/// Verify `elf` against several sources, read with the macros `defines` (name, value).
fn check_sources(elf: &Path, sources: &[&str], defines: &[(&str, &str)]) -> Report {
    let image = cverif::inputs::load(&std::fs::read(elf).unwrap(), 0, &[], &[], None).unwrap();
    let mut copts = cverif::c::Options::for_image(&image);
    (copts.defines).extend(defines.iter().map(|(n, v)| (n.to_string(), v.to_string())));
    let files: Vec<PathBuf> = sources.iter().map(|s| corpus(s)).collect();
    let prog = cverif::c::parse_files(&files, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 2;
    opts.work_limit = 30_000;
    verify(&prog, &image, &opts)
}

/// Issue #118: a switch dispatcher the program defines itself (a naked C function with
/// libgcc's code of `__gnu_thumb1_case_uqi`, its siblings, and ARM Compiler 5's
/// `__ARM_common_switch8`) is found at the address its callers call and followed as code,
/// as libgcc's is: the callers are proved, linked with `ld` alone or with libgcc's own
/// dispatchers, and "code not in the input" is never said of a call that reaches code.  The
/// program's own dispatcher is verified against its source like any function, and its
/// callers rest on what its code does, never on its name: one that reads the wrong entry,
/// goes past the target, takes the wrong default, stores to a global or overwrites a saved
/// register makes its caller a difference (or, where it jumps to no code, not proved).
#[test]
fn own_switch_dispatchers_are_followed() {
    let issue = ["own_case.c", "own_case_stubs.c"];
    // (EVIL, linked with libgcc's dispatcher instead of the program's)
    for (evil, libgcc) in [(0, false), (0, true), (1, false), (2, false), (3, false)] {
        let d = if libgcc {
            "-DLIBGCC".to_string()
        } else {
            format!("-DEVIL={evil}")
        };
        let flags: &[&str] = &[d.as_str()];
        let Some(elf) = link_m0(
            &format!("own-case-{evil}-{libgcc}"),
            &[("own_case.c", flags), ("own_case_stubs.c", &[])],
            libgcc,
            "classify",
        ) else {
            eprintln!("skipping: cannot build for cortex-m0");
            return;
        };
        let ev = format!("EVIL={evil}");
        let value = evil.to_string();
        let defs = if libgcc {
            ("LIBGCC", "1")
        } else {
            ("EVIL", value.as_str())
        };
        let r = check_sources(&elf, &issue, &[defs]);
        let desc = describe(&r);
        let st = &func(&r, "classify").status;
        if evil == 0 {
            assert_eq!(*st, Status::Proved, "{ev} libgcc={libgcc}\n{desc}");
            assert!(func(&r, "classify").unconditional, "{desc}");
        } else {
            assert!(matches!(st, Status::Mismatch(_)), "{ev}\n{desc}");
        }
        if !libgcc {
            assert_eq!(func(&r, "__gnu_thumb1_case_uqi").status, Status::Proved, "{desc}");
        }
        assert!(
            !desc.contains("not in the input"),
            "{ev}: a call that reaches code is said to reach none\n{desc}"
        );
    }
    // Every dispatcher, called from hand-written tables (signed ones that go back to a case
    // before the call), the program's own and libgcc's.
    let callers = ["sq", "uq", "sh", "uh", "sw", "ac"];
    // (EVIL, the caller it must make a difference, or that must only not be proved)
    let cases: [(u32, &str, bool); 8] = [
        (0, "", false),
        (1, "sq", true),
        (2, "uq", true),
        (3, "sh", false),
        (4, "uh", true),
        (5, "sw", true),
        (6, "ac", true),
        (7, "sh", true),
    ];
    for libgcc in [false, true] {
        for &(evil, wrong, differ) in &cases {
            if libgcc && evil != 0 {
                continue;
            }
            let d = if libgcc {
                "-DLIBGCC".to_string()
            } else {
                format!("-DEVIL={evil}")
            };
            let Some(elf) = link_m0(
                &format!("cases-{evil}-{libgcc}"),
                &[("cases.S", &[]), ("case_helpers.c", &[d.as_str()])],
                libgcc,
                "sq",
            ) else {
                return;
            };
            let value = evil.to_string();
            let defs = if libgcc {
                ("LIBGCC", "1")
            } else {
                ("EVIL", value.as_str())
            };
            let r = check_sources(&elf, &["cases.c", "case_helpers.c"], &[defs]);
            let desc = describe(&r);
            for name in callers {
                let st = &func(&r, name).status;
                if name != wrong {
                    assert_eq!(*st, Status::Proved, "EVIL={evil} libgcc={libgcc} {name}\n{desc}");
                } else if differ {
                    assert!(matches!(st, Status::Mismatch(_)), "EVIL={evil} {name}\n{desc}");
                } else {
                    assert!(
                        !matches!(st, Status::Proved | Status::Bounded(_)),
                        "EVIL={evil} {name}\n{desc}"
                    );
                }
            }
            assert!(
                !desc.contains("not in the input"),
                "EVIL={evil} libgcc={libgcc}\n{desc}"
            );
        }
    }
}

/// A fortified copy (`__memcpy_chk`, what `memcpy` becomes under `_FORTIFY_SOURCE`) where the
/// source makes the plain call: the routine's code is run on the caller's path, not taken
/// for `memcpy` by its name.  One that also stores elsewhere, or a caller that passes a size
/// smaller than its destination (so that the routine refuses a copy the source makes), is a
/// difference.  Without the routine's code nothing says what the call does.
#[test]
fn fortified_calls_run_the_routine() {
    let cpu = "cortex-m3";
    let cases: &[(&str, bool)] = &[("", true), ("-DEVIL", false), ("-DSMALL", false)];
    for &(flag, proved) in cases {
        // (Built hosted, as code that uses `_FORTIFY_SOURCE` is, and the build records it.
        // Read as freestanding, `local` returns bytes of `t` that the program's `memcpy` may
        // not have written, which is not proved either way.)
        let flags: Vec<&str> = ["-fhosted"]
            .into_iter()
            .chain((!flag.is_empty()).then_some(flag))
            .collect();
        let Some(elf) = link(&format!("fortify{flag}"), cpu, &[("fortify.c", &flags)]) else {
            eprintln!("skipping: cannot build for {cpu}");
            return;
        };
        let defines: Vec<&str> = flag.strip_prefix("-D").into_iter().collect();
        let r = check_with(&elf, "fortify.c", &defines);
        let d = describe(&r);
        assert_eq!(func(&r, "put").status == Status::Proved, proved, "{flag}:\n{d}");
        if proved {
            assert_eq!(func(&r, "local").status, Status::Proved, "{flag}:\n{d}");
        }
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library");
    std::fs::create_dir_all(&dir).unwrap();
    let obj = dir.join(format!("fortify-{}.o", std::process::id()));
    if !run(Command::new("arm-none-eabi-gcc")
        .args([
            &format!("-mcpu={cpu}"),
            "-mthumb",
            "-Os",
            "-ffreestanding",
            "-DCALLER_ONLY",
            "-c",
        ])
        .arg(corpus("fortify.c"))
        .arg("-o")
        .arg(&obj))
    {
        return;
    }
    let r = check_with(&obj, "fortify.c", &["CALLER_ONLY"]);
    let d = describe(&r);
    assert!(matches!(func(&r, "put").status, Status::Unsupported(_)), "{d}");
}

/// In a constant-time run, the division routine a function divides public operands with is
/// proved by its steps as in any run: libgcc's for ARMv6-M (`bad.S`, BAD=9) is proved, and the
/// function with it; one wrong for the divisor 7 (BAD=5) or dropping the last quotient bit
/// (BAD=7) is not, and nor is the function.
#[test]
fn division_routines_are_proved_in_a_constant_time_run() {
    let cpu = "cortex-m0plus";
    let inc = format!("-I{}", Path::new(env!("CARGO_MANIFEST_DIR")).join("include").display());
    for bad in [9, 5, 7] {
        let flag = format!("-DBAD={bad}");
        let Some(elf) = link(
            &format!("ctdiv-{bad}"),
            cpu,
            &[("ctdiv.c", &[&inc]), ("bad.S", &[flag.as_str()])],
        ) else {
            eprintln!("skipping: cannot build for {cpu}");
            return;
        };
        let image = cverif::inputs::load(&std::fs::read(&elf).unwrap(), 0, &[], &[], None).unwrap();
        let mut copts = cverif::c::Options::for_image(&image);
        copts
            .include_dirs
            .push(Path::new(env!("CARGO_MANIFEST_DIR")).join("include"));
        let prog = cverif::c::parse_files(&[corpus("ctdiv.c")], &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        let r = verify(&prog, &image, &opts);
        let d = describe(&r);
        let caller = func(&r, "ct_skip_div");
        assert!(caller.constant_time.is_some(), "BAD={bad}\n{d}");
        if bad == 9 {
            assert_eq!(func(&r, "__aeabi_uidiv").status, Status::Proved, "{d}");
            assert_eq!(caller.status, Status::Proved, "{d}");
        } else {
            assert!(
                !matches!(func(&r, "__aeabi_uidiv").status, Status::Proved),
                "BAD={bad}\n{d}"
            );
            assert!(!matches!(caller.status, Status::Proved), "BAD={bad}\n{d}");
        }
    }
}

/// A constant-time function that gives `memcpy` secret bytes rests on the image's `memcpy`,
/// which is checked as constant time for them: one that takes longer for some bytes makes the
/// caller a violation, not a proof taken from the routine's name.
#[test]
fn memory_routines_given_secrets_are_checked() {
    let cpu = "cortex-m3";
    let inc = format!("-I{}", Path::new(env!("CARGO_MANIFEST_DIR")).join("include").display());
    let check = |elf: &Path| {
        let image = cverif::inputs::load(&std::fs::read(elf).unwrap(), 0, &[], &[], None).unwrap();
        let mut copts = cverif::c::Options::for_image(&image);
        copts
            .include_dirs
            .push(Path::new(env!("CARGO_MANIFEST_DIR")).join("include"));
        let prog = cverif::c::parse_files(&[corpus("ctcopy.c")], &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        verify(&prog, &image, &opts)
    };
    let ct = |f: &cverif::verify::FuncReport| f.constant_time.as_ref().map_or("none", |c| c.claim);
    let Some(good) = link("ctcopy", cpu, &[("ctcopy.c", &[&inc, "-g"]), ("mini.c", &[])]) else {
        eprintln!("skipping: cannot build for {cpu}");
        return;
    };
    let r = check(&good);
    let d = describe(&r);
    assert_eq!(ct(func(&r, "ct_copy")), "proved", "{d}");
    assert_eq!(ct(func(&r, "memcpy")), "proved", "{d}");
    let Some(evil) = link(
        "ctcopy-bad",
        cpu,
        &[("ctcopy.c", &[&inc, "-g"]), ("bad.S", &["-DBAD=4"]), ("mini.c", &[])],
    ) else {
        return;
    };
    let r = check(&evil);
    let d = describe(&r);
    assert_eq!(ct(func(&r, "memcpy")), "violation", "{d}");
    assert_eq!(ct(func(&r, "ct_copy")), "violation", "{d}");
}

/// A mark on one of two names for the same code must be checked with
/// that name's own arguments. Here the length, normally public for a
/// memory routine, is marked secret on the second name (#148).
#[test]
fn direct_timing_request_on_a_library_alias() {
    let Some(elf) = link("ctalias", "cortex-m3", &[("app.c", &[]), ("mini.c", &[])]) else {
        return;
    };
    let mut image = cverif::inputs::load(&std::fs::read(elf).unwrap(), 0, &[], &[], None).unwrap();
    let i = image.symbols.iter().position(|s| s.name == "memcpy").unwrap();
    let mut alias = image.symbols[i].clone();
    alias.name = "__aeabi_memcpy".into();
    image.symbols.insert(i, alias);
    let prog = cverif::c::parse_files(&[corpus("app.c")], &cverif::c::Options::for_image(&image)).unwrap();
    let mut opts = Options::default();
    opts.only = ["memcpy", "__aeabi_memcpy"].map(String::from).into();
    opts.ct.funcs.push(("memcpy".into(), vec!["2".into()]));
    let r = verify(&prog, &image, &opts);
    let d = describe(&r);
    assert!(matches!(func(&r, "memcpy").status, Status::CtViolation(_)), "{d}");
    assert!(func(&r, "__aeabi_memcpy").constant_time.is_none(), "{d}");
}

fn memory_contracts_image(mutant: bool) -> Option<PathBuf> {
    // The mutants widen the fill byte incorrectly and copy the same
    // source byte repeatedly in the tail of an aligned copy.
    let fill = if mutant { "-DMUTANT=1" } else { "-DMUTANT=0" };
    let copy = if mutant { "-DMUTANT=3" } else { "-DMUTANT=0" };
    link_plain(
        "ctcontracts",
        "cortex-m4",
        &[
            ("ct_contracts.c", &[]),
            ("rust_thunks.S", &[fill]),
            ("rust_memcpy.S", &[]),
            ("words.S", &[copy]),
        ],
    )
}

/// A mark on a leaf must leave the contract proofs of unrelated memory
/// routines intact, including their alignment preconditions (#148).
#[test]
fn unrelated_constant_time_mark_preserves_memory_contracts() {
    let Some(elf) = memory_contracts_image(false) else {
        return;
    };
    let mut opts = Options::default();
    opts.jobs = 2;
    opts.work_limit = 30_000;
    opts.only = ["leaf", "fill", "copy", "clear_words", "copy_words", "clear_odd"]
        .map(String::from)
        .into();
    opts.ct.funcs.push(("leaf".into(), vec!["0".into()]));
    let r = check_with_options(&elf, "ct_contracts.c", &[], &opts);
    let d = describe(&r);
    assert_eq!(func(&r, "leaf").constant_time.as_ref().unwrap().claim, "proved", "{d}");
    for (caller, routine) in [
        ("fill", "memset"),
        ("copy", "memcpy"),
        ("clear_words", "__aeabi_memclr4"),
        ("copy_words", "__aeabi_memcpy4"),
    ] {
        let f = func(&r, routine);
        assert_eq!(f.status, Status::Proved, "{routine}: {d}");
        assert!(f.constant_time.is_none(), "{routine}: {d}");
        assert_eq!(func(&r, caller).status, Status::Proved, "{caller}: {d}");
        assert_eq!(rests_on(&r, caller, routine), "PROVED", "{d}");
        if routine.starts_with("__aeabi_") {
            assert!(
                f.given.as_deref().is_some_and(|s| s.contains("aligned to 4 bytes")),
                "{d}"
            );
        }
    }
    assert!(matches!(func(&r, "clear_odd").status, Status::Inconclusive(_)), "{d}");
}

/// A memory contract proves what a routine does. A caller passing it
/// secrets still needs a separate timing proof (#148): the proof against
/// the contract, made recording what the time depends on, gives it for
/// the fill (#180) and for the copy proved only for aligned blocks, whose
/// caller passes such blocks.
#[test]
fn memory_contracts_do_not_prove_constant_time() {
    let mut opts = Options::default();
    opts.jobs = 2;
    opts.work_limit = 30_000;
    opts.only = ["fill", "fill_secret", "copy_words"].map(String::from).into();
    opts.ct.funcs.push(("fill_secret".into(), vec!["1".into()]));
    opts.ct.funcs.push(("copy_words".into(), vec![]));
    opts.ct.secrets.push("src".into());
    for mutant in [false, true] {
        let Some(elf) = memory_contracts_image(mutant) else {
            return;
        };
        let r = check_with_options(&elf, "ct_contracts.c", &[], &opts);
        let d = describe(&r);
        if mutant {
            for name in ["memset", "__aeabi_memcpy4", "fill", "fill_secret", "copy_words"] {
                assert_ne!(func(&r, name).status, Status::Proved, "{name}: {d}");
            }
            continue;
        }
        // The unmarked caller of the same memset keeps its proof.
        assert_eq!(func(&r, "fill").status, Status::Proved, "{d}");
        assert!(func(&r, "fill").unconditional, "{d}");
        for (caller, routine, claim) in [
            ("fill_secret", "memset", "proved"),
            ("copy_words", "__aeabi_memcpy4", "proved"),
        ] {
            assert_eq!(func(&r, routine).status, Status::Proved, "{d}");
            assert_eq!(rests_on(&r, caller, routine), "PROVED", "{d}");
            assert_eq!(func(&r, caller).status.label(), claim.to_ascii_uppercase(), "{d}");
            assert_eq!(func(&r, caller).unconditional, claim == "proved", "{d}");
            for name in [caller, routine] {
                let ct = func(&r, name).constant_time.as_ref().expect("missing timing check");
                assert_eq!(ct.claim, claim, "{name}: {d}");
            }
        }
    }
}

/// The image of `wipe_use.c` with newlib-nano's `explicit_bzero` and `bzero` in front of
/// compiler_builtins' `memset` (see `rust_thunks.S` for the mutants).
fn wipe_image(mutant: u32) -> Option<PathBuf> {
    let fill = format!("-DMUTANT={mutant}");
    link_plain(
        &format!("wipe{mutant}"),
        "cortex-m4",
        &[
            ("wipe_use.c", &[]),
            ("nano_bzero.S", &[]),
            ("rust_thunks.S", &[fill.as_str()]),
        ],
    )
}

/// Subsequent branches constrain the length of the compiler's VLA fill to
/// part or all of an unrelated local (#205). Both calls must still match in
/// order, including when the wipe wrapper is outside the selection.
#[test]
fn vla_fill_before_a_wipe() {
    let src = "wipe_vla.c";
    for (init, extra) in [
        ("zero", ""),
        ("pattern", ""),
        ("uninitialized", ""),
        ("zero", "-DSHORT_WIPE"),
    ] {
        let mut flags = vec!["-g", "-ffreestanding", "-fstack-protector-all"];
        let init_flag = format!("-ftrivial-auto-var-init={init}");
        flags.push(&init_flag);
        if !extra.is_empty() {
            flags.push(extra);
        }
        let Some(elf) = link_plain(
            "wipe_vla",
            "cortex-m4",
            &[(src, &flags), ("nano_bzero.S", &[]), ("rust_thunks.S", &[])],
        ) else {
            return;
        };
        let image = cverif::inputs::load(&std::fs::read(elf).unwrap(), 0, &[], &[], None).unwrap();
        let mut copts = cverif::c::Options::for_image(&image);
        copts.auto_var_init = Some(cverif::c::AutoVarInit::parse("zero").unwrap());
        let prog = cverif::c::parse_files(&[corpus(src)], &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        opts.only = vec!["wipe_vla".into()];
        let r = verify(&prog, &image, &opts);
        let status = &func(&r, "wipe_vla").status;
        if init == "zero" && extra.is_empty() {
            assert_eq!(status, &Status::Proved, "{}", describe(&r));
            opts.only.push("memzero".into());
            let r = verify(&prog, &image, &opts);
            assert_eq!(func(&r, "wipe_vla").status, Status::Proved, "{}", describe(&r));
            assert!(func(&r, "wipe_vla").unconditional, "{}", describe(&r));
        } else {
            assert!(matches!(status, Status::Mismatch(_)), "{flags:?}: {}", describe(&r));
        }
    }
}

fn wipe_options() -> Options {
    let mut opts = Options::default();
    opts.jobs = 2;
    opts.work_limit = 30_000;
    opts.only = ["memzero", "hash_init", "fill_secret"].map(String::from).into();
    opts.ct.funcs.push(("memzero".into(), vec!["*0".into()]));
    opts.ct.funcs.push(("hash_init".into(), vec!["*0".into()]));
    opts.ct
        .funcs
        .push(("fill_secret".into(), vec!["*0".into(), "1".into()]));
    opts
}

/// A wipe through `explicit_bzero`, a jump to `bzero`, which jumps to a wrapper around
/// compiler_builtins' `memset` (bytes up to a word boundary, words, then the tail): no
/// induction pairs those loops with the byte loop of the text, so the comparison explores
/// some paths only, and the routine is proved against its contract.  That proof also shows
/// that its time depends on the address and the length alone, so the routine is constant
/// time on every path, and so are `memzero` and the callers that wipe secrets with it (#180).
#[test]
fn wipes_proved_against_their_contract_are_constant_time() {
    let Some(elf) = wipe_image(0) else {
        return;
    };
    let r = check_with_options(&elf, "wipe_use.c", &[], &wipe_options());
    let d = describe(&r);
    for name in ["explicit_bzero", "memset", "memzero", "hash_init", "fill_secret"] {
        let f = func(&r, name);
        assert_eq!(f.status, Status::Proved, "{name}: {d}");
        let ct = f.constant_time.as_ref().expect("missing timing check");
        assert_eq!(ct.claim, "proved", "{name}: {d}");
        assert!(
            ct.note.starts_with("constant time") && !ct.note.contains("explored"),
            "{name}: {}",
            ct.note
        );
    }
    assert_eq!(rests_on(&r, "memzero", "explicit_bzero"), "PROVED", "{d}");
}

/// A fill that takes a time depending on the fill value or on what the block holds is not
/// constant time, wherever in its code that is (#180).
#[test]
fn fills_whose_time_depends_on_secrets_are_not_constant_time() {
    let claim = |r: &Report, name: &str| func(r, name).constant_time.as_ref().map_or("none", |c| c.claim);
    // One more instruction for an odd fill value once 1024 bytes are stored, past the paths
    // the comparison explores: the claim of `memset` stays one about those paths.  A wipe's
    // fill value is the constant zero, so `explicit_bzero` is constant time all the same.
    let Some(elf) = wipe_image(3) else {
        return;
    };
    let r = check_with_options(&elf, "wipe_use.c", &[], &wipe_options());
    let d = describe(&r);
    assert_eq!(func(&r, "memset").status, Status::Proved, "{d}");
    assert_eq!(claim(&r, "memset"), "bounded", "{d}");
    assert_eq!(func(&r, "fill_secret").status.label(), "BOUNDED", "{d}");
    assert_eq!(claim(&r, "fill_secret"), "bounded", "{d}");
    for name in ["explicit_bzero", "memzero", "hash_init"] {
        assert_eq!(func(&r, name).status, Status::Proved, "{name}: {d}");
        assert_eq!(claim(&r, name), "proved", "{name}: {d}");
    }
    // One more instruction where a byte of a long block is not zero, past those paths as well:
    // a fill loads nothing, so the routine does not meet its contract and nothing is proved.
    let Some(elf) = wipe_image(4) else {
        return;
    };
    let r = check_with_options(&elf, "wipe_use.c", &[], &wipe_options());
    let d = describe(&r);
    for name in ["explicit_bzero", "memset", "memzero", "hash_init", "fill_secret"] {
        assert_ne!(func(&r, name).status, Status::Proved, "{name}: {d}");
        assert_ne!(claim(&r, name), "proved", "{name}: {d}");
    }
    // A store skipped where the byte holds the fill value already: a branch on what the
    // block holds, which the explored paths show.
    let Some(elf) = wipe_image(5) else {
        return;
    };
    let r = check_with_options(&elf, "wipe_use.c", &[], &wipe_options());
    let d = describe(&r);
    for name in ["explicit_bzero", "memset", "memzero", "hash_init", "fill_secret"] {
        assert!(matches!(func(&r, name).status, Status::CtViolation(_)), "{name}: {d}");
        assert_eq!(claim(&r, name), "violation", "{name}: {d}");
    }
}

/// compiler_builtins' `memcpy` behind its wrapper, given secret bytes: proved against its
/// contract, and constant time on every path by that proof (#180).  One that takes longer
/// for some of the bytes it copies, far into a long block, copies as well, and its claim
/// stays one about the explored paths: so does its caller's.
#[test]
fn copies_proved_against_their_contract_are_constant_time() {
    let claim = |r: &Report, name: &str| func(r, name).constant_time.as_ref().map_or("none", |c| c.claim);
    let mut opts = Options::default();
    opts.jobs = 2;
    opts.work_limit = 30_000;
    opts.only = ["copy_secret"].map(String::from).into();
    opts.ct
        .funcs
        .push(("copy_secret".into(), vec!["*0".into(), "*1".into()]));
    for (mutant, want) in [(0, "proved"), (5, "bounded")] {
        let d = format!("-DMUTANT={mutant}");
        let Some(elf) = link_plain(
            &format!("wipecopy{mutant}"),
            "cortex-m4",
            &[
                ("wipe_use.c", &["-DCOPY"]),
                ("nano_bzero.S", &[]),
                ("rust_thunks.S", &[]),
                ("rust_memcpy.S", &[d.as_str()]),
            ],
        ) else {
            return;
        };
        let r = check_with_options(&elf, "wipe_use.c", &["COPY"], &opts);
        let d = describe(&r);
        assert_eq!(func(&r, "memcpy").status, Status::Proved, "mutant {mutant}: {d}");
        assert_eq!(rests_on(&r, "copy_secret", "memcpy"), "PROVED", "mutant {mutant}: {d}");
        for name in ["memcpy", "copy_secret"] {
            assert_eq!(claim(&r, name), want, "mutant {mutant}: {name}: {d}");
        }
        assert_eq!(
            func(&r, "copy_secret").status.label(),
            want.to_ascii_uppercase(),
            "mutant {mutant}: {d}"
        );
    }
}

/// Under a whole-run deadline, check the linked routines early (#149).
/// A caller discovered later may still require a timing proof (#148).
#[test]
fn early_library_proofs_preserve_timing_obligations() {
    use std::time::{Duration, Instant};

    let Some(elf) = link_plain(
        "priority",
        "cortex-m4",
        &[
            ("ct_contracts.c", &[]),
            ("mini.c", &["-fno-tree-loop-distribute-patterns"]),
            ("words.S", &[]),
        ],
    ) else {
        return;
    };
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 1;
    opts.ct.funcs.push(("fill_secret".into(), vec!["1".into()]));
    opts.ct.funcs.push(("copy_words".into(), vec![]));
    opts.ct.secrets.push("src".into());
    let baseline = check_with_options(&elf, "ct_contracts.c", &[], &opts);
    let claims = |r: &Report| {
        r.funcs
            .iter()
            .map(|f| {
                (
                    f.name.clone(),
                    f.status.label(),
                    f.unconditional,
                    f.constant_time.as_ref().map(|ct| ct.claim),
                )
            })
            .collect::<Vec<_>>()
    };
    for jobs in [1, 3] {
        opts.jobs = jobs;
        opts.deadline = Some(Instant::now() + Duration::from_secs(600));
        let r = check_with_options(&elf, "ct_contracts.c", &[], &opts);
        assert_eq!(claims(&r), claims(&baseline), "{}", describe(&r));
        assert_eq!(rests_on(&r, "copy", "memcpy"), "PROVED");
        assert_eq!(func(&r, "memset").constant_time.as_ref().unwrap().claim, "proved");
        assert_eq!(
            func(&r, "__aeabi_memcpy4").constant_time.as_ref().unwrap().claim,
            "proved"
        );
    }
    // Focusing on particular callers still has to queue their functional
    // and timing dependencies while keeping unrelated routines out.
    opts.only = ["fill_secret", "copy"].map(String::from).into();
    let focused = check_with_options(&elf, "ct_contracts.c", &[], &opts);
    assert_eq!(rests_on(&focused, "copy", "memcpy"), "PROVED");
    assert_eq!(func(&focused, "memset").constant_time.as_ref().unwrap().claim, "proved");
    assert!(focused.funcs.iter().all(|f| f.name != "__aeabi_memcpy4"));
}

/// An expired deadline also prevents a fallback proof against a memory
/// contract, including retries for successively stronger alignments.
#[test]
fn memory_contract_fallback_honors_deadline() {
    let Some(elf) = memory_contracts_image(false) else {
        return;
    };
    let mut opts = Options::default();
    opts.only = ["memcpy", "__aeabi_memclr4"].map(String::from).into();
    opts.deadline = Some(std::time::Instant::now());
    let r = check_with_options(&elf, "ct_contracts.c", &[], &opts);
    for name in &opts.only {
        let status = &func(&r, name).status;
        assert!(
            matches!(status, Status::Bounded(why) if why.contains("time limit")),
            "{name}: {status:?}"
        );
    }
}

/// The copy loop first initializes a scratch slot inside the loop.
/// Reading it too soon or skipping one of its stores must invalidate
/// the contract, even when the caller copies only a short block.
#[test]
fn unrolled_copy_with_a_private_scratch_word() {
    check_stack_copy("SPILL", 2);
}

/// A word read ahead and carried on the stack must agree with the
/// source both on the first arrival and on every back edge. The
/// copy must still handle every trailing byte.
#[test]
fn unrolled_copy_with_a_word_loaded_ahead() {
    check_stack_copy("AHEAD", 3);
}

fn check_stack_copy(kind: &str, mutants: u32) {
    let mut opts = Options::default();
    let helper = "__aeabi_memcpy4";
    opts.only = [helper, "copy_key"].map(String::from).into();
    for variant in 0..=mutants {
        let mode = format!("-D{kind}={variant}");
        let Some(elf) = link_plain(
            "scratch",
            "cortex-m4",
            &[("aligned_ct_use.c", &[]), ("words.S", &[&mode])],
        ) else {
            return;
        };
        let r = check_with_options(&elf, "aligned_ct_use.c", &[], &opts);
        for name in [helper, "copy_key"] {
            assert_eq!(
                func(&r, name).status == Status::Proved,
                variant == 0,
                "{mode}: {}",
                describe(&r)
            );
        }
    }
}

/// An explicit timing request for an aligned routine is not discharged by proving its
/// memory contract alone (#148): the proof must also show that the time depends on the
/// addresses and the length alone, for the blocks the contract admits.  It does for a copy
/// of words and bytes, and the claim says which blocks it is for.  It does not for one that
/// takes longer for some of the words it copies, far into a long block (`words.S`, MUTANT
/// 4): that one copies as well, and its timing is not established.
#[test]
fn aligned_memory_contracts_with_a_direct_timing_request() {
    let name = "__aeabi_memcpy4";
    let mut opts = Options::default();
    opts.only = [name, "copy_words"].map(String::from).into();
    opts.ct.funcs.push((name.into(), vec!["*1".into()]));
    for (mutant, claim) in [(0, "proved"), (4, "inconclusive")] {
        let copy = format!("-DMUTANT={mutant}");
        let Some(elf) = link_plain(
            &format!("ctaligned{mutant}"),
            "cortex-m4",
            &[
                ("ct_contracts.c", &[]),
                ("rust_thunks.S", &["-DMUTANT=0"]),
                ("rust_memcpy.S", &[]),
                ("words.S", &[copy.as_str()]),
            ],
        ) else {
            return;
        };
        let r = check_with_options(&elf, "ct_contracts.c", &[], &opts);
        let d = describe(&r);
        let f = func(&r, name);
        assert_eq!(f.status.label(), claim.to_ascii_uppercase(), "mutant {mutant}: {d}");
        assert!(f.given.as_deref().is_some_and(|s| s.contains("aligned to 4 bytes")));
        let ct = f.constant_time.as_ref().unwrap();
        assert_eq!(ct.claim, claim, "mutant {mutant}: {d}");
        if claim == "proved" {
            assert_eq!(ct.note, "constant time for blocks aligned to 4 bytes", "{d}");
        }
        // The unmarked caller passes aligned blocks and relies only on the copy.
        assert_eq!(func(&r, "copy_words").status, Status::Proved, "mutant {mutant}: {d}");
    }
}

/// Callers that give secrets to routines proved only for blocks aligned to 4 bytes
/// (`words.S`: words, then a tail of bytes).  The proof of each routine against its
/// contract shows that its time depends on the addresses and the length alone for such
/// blocks, so the callers that pass them are constant time (follow-up to #180).  A caller
/// that passes a block not proved aligned rests on nothing: neither what the routine does
/// there nor its time is established.  A copy that takes longer for some words, far into a
/// long block (MUTANT 4), keeps its contract and loses the timing claim, and so does its
/// caller; the wipe, another routine, is not affected.
#[test]
fn routines_proved_for_aligned_blocks_are_constant_time_for_them() {
    let claim = |r: &Report, name: &str| func(r, name).constant_time.as_ref().map_or("none", |c| c.claim);
    let mut opts = Options::default();
    opts.jobs = 2;
    opts.work_limit = 30_000;
    opts.only = ["copy_key", "wipe_key", "copy_key_odd"].map(String::from).into();
    for f in &opts.only {
        opts.ct.funcs.push((f.clone(), vec![]));
    }
    opts.ct.secrets.push("key".into());
    for mutant in [0, 4] {
        let copy = format!("-DMUTANT={mutant}");
        let Some(elf) = link_plain(
            &format!("alignedct{mutant}"),
            "cortex-m4",
            &[("aligned_ct_use.c", &["-DODD"]), ("words.S", &[copy.as_str()])],
        ) else {
            return;
        };
        let r = check_with_options(&elf, "aligned_ct_use.c", &["ODD"], &opts);
        let d = describe(&r);
        for (caller, routine, good) in [
            ("copy_key", "__aeabi_memcpy4", mutant == 0),
            ("wipe_key", "__aeabi_memclr4", true),
        ] {
            let f = func(&r, routine);
            assert_eq!(f.status, Status::Proved, "mutant {mutant}: {routine}: {d}");
            assert!(
                f.given.as_deref().is_some_and(|s| s.contains("aligned to 4 bytes")),
                "{d}"
            );
            assert_eq!(rests_on(&r, caller, routine), "PROVED", "mutant {mutant}: {d}");
            let want = if good { "proved" } else { "inconclusive" };
            assert_eq!(claim(&r, routine), want, "mutant {mutant}: {routine}: {d}");
            assert_eq!(claim(&r, caller), want, "mutant {mutant}: {caller}: {d}");
            assert_eq!(
                func(&r, caller).status.label(),
                want.to_ascii_uppercase(),
                "mutant {mutant}: {caller}: {d}"
            );
            if good {
                let note = &f.constant_time.as_ref().unwrap().note;
                assert_eq!(note, "constant time for blocks aligned to 4 bytes", "{routine}");
            }
        }
        // A destination one byte past a word: the call is outside what the routine is
        // proved for, in what it does and in the time it takes.
        let odd = func(&r, "copy_key_odd");
        assert!(matches!(odd.status, Status::Inconclusive(_)), "mutant {mutant}: {d}");
        assert_eq!(claim(&r, "copy_key_odd"), "inconclusive", "mutant {mutant}: {d}");
        let note = &odd.constant_time.as_ref().unwrap().note;
        assert!(note.contains("not proved to pass"), "mutant {mutant}: {note}");
    }
}

/// A mark on a memory routine itself.  One that asks what the routine's callers may give it
/// (the bytes of the block and the fill value secret) is settled like their calls: the
/// proof against the contract shows the time to depend on the address and the length
/// alone.  One that makes the address or the length secret asks for more than that proof
/// shows, and is never settled by it: the routine branches on both, a violation on the
/// paths the comparison explores, and where the comparison explores none (a work limit of
/// 1), the report must say timing was not checked (#210).
#[test]
fn a_routine_marked_with_a_secret_address_or_length_keeps_the_path_check() {
    let Some(elf) = wipe_image(0) else {
        return;
    };
    let run = |marks: &[&str], work: u64| {
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = work;
        opts.only = vec!["memset".into()];
        opts.ct
            .funcs
            .push(("memset".into(), marks.iter().map(|m| m.to_string()).collect()));
        let r = check_with_options(&elf, "wipe_use.c", &[], &opts);
        let f = func(&r, "memset");
        let ct = f.constant_time.as_ref().expect("missing timing check");
        (f.status.clone(), ct.claim, ct.note.clone(), f.paths)
    };
    for work in [30_000, 1] {
        let (status, claim, note, _) = run(&["*0", "1"], work);
        assert_eq!(status, Status::Proved, "work {work}: {note}");
        assert_eq!((claim, note.as_str()), ("proved", "constant time"), "work {work}");
    }
    for marks in [&["2"][..], &["0"], &["*0", "2"], &["0", "1"]] {
        let (status, claim, note, _) = run(marks, 30_000);
        assert!(matches!(status, Status::CtViolation(_)), "{marks:?}: {status:?}");
        assert_eq!(claim, "violation", "{marks:?}: {note}");
        // No path explored: nothing shows the branch, and nothing proves the claim.
        let (status, claim, note, paths) = run(marks, 1);
        assert_eq!(
            paths, 0,
            "{marks:?}: the comparison explored paths, the case is another"
        );
        assert!(matches!(status, Status::Bounded(_)), "{marks:?}: {status:?}");
        assert_eq!(claim, "inconclusive", "{marks:?}: {note}");
        assert!(note.contains("no completed path"), "{marks:?}: {note}");
    }
}

/// Library routines whose time depends on the data they are given by what they mean: the
/// length of a string (`wstrlen.c`), a bounded string copy (`strncpy.S`), a 64-bit division
/// (libgcc's).  A constant-time function that gives them public data is constant time,
/// whatever else it holds secret, and they get no timing claim of their own: none is
/// needed.  One that gives them a secret, as a string or as an operand, is a violation
/// that says what the routine's time depends on, not a claim about the explored paths
/// (follow-up to #180).  A mark that makes the string secret on the routine itself is a
/// violation of its code.
#[test]
fn data_dependent_routines_given_public_data_or_secrets() {
    let Some(elf) = link_plain(
        "datatime",
        "cortex-m4",
        &[
            ("data_time_use.c", &[]),
            ("wstrlen.c", &["-ffreestanding", "-fno-builtin"]),
            ("strncpy.S", &["-DVARIANT=1", "-DMUTANT=0"]),
        ],
    ) else {
        return;
    };
    let callers = ["len_of", "set_name", "quotient"];
    let routines = ["strlen", "strncpy", "__aeabi_uldivmod"];
    let run = |marks: [&str; 3], routine: Option<&str>| {
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        opts.only = callers.map(String::from).into();
        for (f, m) in callers.iter().zip(marks) {
            opts.ct.funcs.push((f.to_string(), vec![m.into()]));
        }
        if let Some(m) = routine {
            opts.ct.funcs.push(("strlen".into(), vec![m.into()]));
        }
        check_with_options(&elf, "data_time_use.c", &[], &opts)
    };
    // Public data, a secret that does not reach the routine.
    let r = run(["k"; 3], None);
    let d = describe(&r);
    for (caller, routine) in callers.iter().zip(routines) {
        let f = func(&r, caller);
        assert_eq!(f.status, Status::Proved, "{caller}: {d}");
        let ct = f.constant_time.as_ref().expect("missing timing check");
        assert_eq!(
            (ct.claim, ct.note.as_str()),
            ("proved", "constant time"),
            "{caller}: {d}"
        );
        assert_eq!(rests_on(&r, caller, routine), "PROVED", "{d}");
        assert_eq!(func(&r, routine).status, Status::Proved, "{routine}: {d}");
        assert!(func(&r, routine).constant_time.is_none(), "{routine}: {d}");
    }
    // The string, or an operand, secret.
    let r = run(["*s", "*s", "b"], None);
    let d = describe(&r);
    for (caller, routine, why) in [
        ("len_of", "strlen", "strlen reads the string up to its terminator"),
        (
            "set_name",
            "strncpy",
            "strncpy reads the string up to its terminator or its length",
        ),
        ("quotient", "__aeabi_uldivmod", "a division routine"),
    ] {
        let f = func(&r, caller);
        let Status::CtViolation(text) = &f.status else {
            panic!("{caller}: {d}");
        };
        assert!(text.contains(why) && text.contains("depends on"), "{caller}: {text}");
        assert!(!text.contains("explored"), "{caller}: {text}");
        assert_eq!(f.constant_time.as_ref().unwrap().claim, "violation", "{caller}: {d}");
        assert_eq!(func(&r, routine).status, Status::Proved, "{routine}: {d}");
    }
    // The routine itself marked with its string secret: its code branches on the bytes.
    let r = run(["*s", "k", "k"], Some("*0"));
    let d = describe(&r);
    for name in ["strlen", "len_of"] {
        let f = func(&r, name);
        assert!(matches!(f.status, Status::CtViolation(_)), "{name}: {d}");
        assert_eq!(f.constant_time.as_ref().unwrap().claim, "violation", "{name}: {d}");
    }
}

/// Link `units` (file, flags: each built with exactly the flags given) with `link.ld` and
/// libgcc for `cpu`.
fn link_plain(tag: &str, cpu: &str, units: &[(&str, &[&str])]) -> Option<PathBuf> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!("{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
    let mcpu = format!("-mcpu={cpu}");
    let mut objs = Vec::new();
    for (i, (f, flags)) in units.iter().enumerate() {
        let o = dir.join(format!("{tag}-{cpu}-{i}-{uniq}.o"));
        if !run(Command::new("arm-none-eabi-gcc")
            .args([&mcpu, "-mthumb", "-Os", "-c"])
            .args(*flags)
            .arg(corpus(f))
            .arg("-o")
            .arg(&o))
        {
            return None;
        }
        objs.push(o);
    }
    let out = dir.join(format!("{tag}-{cpu}-{uniq}.elf"));
    if !run(Command::new("arm-none-eabi-gcc")
        .args([&mcpu, "-mthumb", "-nostdlib"])
        .arg(format!("-Wl,-T,{}", corpus("link.ld").display()))
        .args(&objs)
        .arg("-o")
        .arg(&out)
        .arg("-lgcc"))
    {
        return None;
    }
    Some(out)
}

/// Memory routines proved to meet the C library's contracts by their code (see
/// `verify::qualify`), where it does not have the shape of the plain loops cverif's texts
/// have: the program's own `memcpy`, `memmove` and `memset` a word at a time where the blocks
/// are aligned (MicroPython's `string0.c`), and a `strlen` of the image (its source not
/// given) that reads a word at a time.  Their callers, compiled for the library's meaning of
/// the names, are proved and rest on nothing else.  A `memcpy` that stores past the block or
/// copies a byte too few for one length, a `memset` that fills a byte too many, and a
/// `strlen` that reads the word after the terminator's, stores to the string, or is one
/// too many for one length, leave their callers unproved.
#[test]
fn routines_qualified_by_proof() {
    let srcs = [corpus("qual_use.c"), corpus("qual_lib.c")];
    let lib_flags: &[&str] = &["-ffreestanding", "-fno-tree-loop-distribute-patterns"];
    let str_flags: &[&str] = &["-ffreestanding", "-fno-builtin"];
    let check2 = |elf: &Path, mutant: u32| -> Report {
        let image = cverif::inputs::load(&std::fs::read(elf).unwrap(), 0, &[], &[], None).unwrap();
        let mut copts = cverif::c::Options::for_image(&image);
        copts.defines.push(("MUTANT".into(), mutant.to_string()));
        let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        verify(&prog, &image, &opts)
    };
    let callers = ["copy_rec", "copy_n", "move_n", "clear_rec", "fill_n", "len_plus"];
    for cpu in ["cortex-m4", "cortex-m0plus"] {
        let build = |lib: u32, wstr: u32| {
            let (l, w) = (format!("-DMUTANT={lib}"), format!("-DMUTANT={wstr}"));
            let lib: Vec<&str> = lib_flags.iter().copied().chain([l.as_str()]).collect();
            let st: Vec<&str> = str_flags.iter().copied().chain([w.as_str()]).collect();
            link_plain(
                "qual",
                cpu,
                &[("qual_use.c", &[]), ("qual_lib.c", &lib), ("wstrlen.c", &st)],
            )
        };
        let Some(good) = build(0, 0) else {
            eprintln!("skipping: cannot build for {cpu}");
            return;
        };
        let r = check2(&good, 0);
        let d = describe(&r);
        for f in callers {
            assert_eq!(func(&r, f).status, Status::Proved, "{cpu} {f}:\n{d}");
            assert!(func(&r, f).assumes.is_empty(), "{cpu} {f}:\n{d}");
        }
        assert_eq!(func(&r, "strlen").status, Status::Proved, "{cpu}:\n{d}");
        assert_eq!(rests_on(&r, "len_plus", "strlen"), "PROVED", "{cpu}:\n{d}");
        for (lib, wstr, victims) in [
            (1, 0, &["copy_rec", "copy_n", "move_n"][..]),
            (2, 0, &["copy_rec", "copy_n"][..]),
            (3, 0, &["fill_n"][..]),
            (0, 4, &["len_plus"][..]),
            (0, 5, &["len_plus"][..]),
            (0, 6, &["len_plus"][..]),
        ] {
            let Some(elf) = build(lib, wstr) else { return };
            let r = check2(&elf, lib);
            let d = describe(&r);
            for f in victims {
                let st = &func(&r, f).status;
                let proved = *st == Status::Proved && func(&r, f).unconditional;
                assert!(!proved, "{cpu} mutant {lib}/{wstr}: {f} proved:\n{d}");
            }
        }
    }
}

/// The program's own `memcmp`, `strcmp`, `strcpy` and `strchr`, each a plain loop, are proved
/// to be the C library's functions against the reference routines cverif carries (#242):
/// their callers, which call the compiler's built-ins and so are compiled for the library's
/// meaning, are proved and rest on nothing else, with comparisons that return the
/// difference of the two bytes as with ones that return -1 and 1 (C gives the value its
/// sign and no more).  With a `memcmp` over `n - 1` bytes or on `signed char`, a `strcmp`
/// on `signed char` or going on past a terminator, a `strcpy` that leaves the terminator
/// out, and a `strchr` that does not find the terminator or does not convert its argument,
/// the caller of that function is not proved, and says what it rests on; the callers of the
/// others still are, and each definition is its own source all the same.
#[test]
fn own_comparisons_copy_and_search_against_their_references() {
    let srcs = [corpus("own_str_use.c"), corpus("own_str_lib.c")];
    let check2 = |elf: &Path, mutant: u32, sign: u32| -> Report {
        let image = cverif::inputs::load(&std::fs::read(elf).unwrap(), 0, &[], &[], None).unwrap();
        let mut copts = cverif::c::Options::for_image(&image);
        copts.defines.push(("MUTANT".into(), mutant.to_string()));
        copts.defines.push(("SIGN".into(), sign.to_string()));
        let prog = cverif::c::parse_files(&srcs, &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        verify(&prog, &image, &opts)
    };
    let callers = [
        ("same_bytes", "memcmp"),
        ("sorts_before", "strcmp"),
        ("copy_name", "strcpy"),
        ("has_char", "strchr"),
    ];
    for cpu in ["cortex-m4", "cortex-m0plus"] {
        let build = |mutant: u32, sign: u32| {
            let (m, s) = (format!("-DMUTANT={mutant}"), format!("-DSIGN={sign}"));
            let lib = [
                "-ffreestanding",
                "-fno-tree-loop-distribute-patterns",
                m.as_str(),
                s.as_str(),
            ];
            link_plain("own_str", cpu, &[("own_str_use.c", &[]), ("own_str_lib.c", &lib)])
        };
        for sign in [0, 1] {
            let Some(good) = build(0, sign) else {
                eprintln!("skipping: cannot build for {cpu}");
                return;
            };
            let r = check2(&good, 0, sign);
            let d = describe(&r);
            assert!(
                r.library_differs.is_empty(),
                "{cpu} sign {sign}: {:?}\n{d}",
                r.library_differs
            );
            for (caller, routine) in callers {
                assert_eq!(
                    func(&r, routine).status,
                    Status::Proved,
                    "{cpu} sign {sign}: {routine}\n{d}"
                );
                let f = func(&r, caller);
                assert_eq!(f.status, Status::Proved, "{cpu} sign {sign}: {caller}\n{d}");
                assert!(f.unconditional, "{cpu} sign {sign}: {caller}\n{d}");
                assert!(
                    !f.assumes.iter().any(|a| a.contains("a function the program defines")),
                    "{cpu} sign {sign}: {caller} assumes {:?}\n{d}",
                    f.assumes
                );
            }
        }
        for (mutant, victim) in [
            (1, "same_bytes"),
            (2, "same_bytes"),
            (3, "sorts_before"),
            (4, "sorts_before"),
            (5, "copy_name"),
            (6, "has_char"),
            (7, "has_char"),
        ] {
            // (The comparisons that are wrong, with either kind of value.)
            for sign in if mutant <= 4 { &[0, 1][..] } else { &[0][..] } {
                let Some(elf) = build(mutant, *sign) else { return };
                let r = check2(&elf, mutant, *sign);
                let d = describe(&r);
                let ctx = format!("{cpu} mutant {mutant} sign {sign}");
                assert!(!r.has_mismatch(), "{ctx}: a difference is claimed\n{d}");
                for (caller, routine) in callers {
                    // (Each definition is verified against its own source, right or wrong.)
                    assert_eq!(func(&r, routine).status, Status::Proved, "{ctx}: {routine}\n{d}");
                    let f = func(&r, caller);
                    if caller == victim {
                        assert!(
                            matches!(&f.status, Status::Inconclusive(why)
                                if why.contains("the library's meaning for a function the program defines")),
                            "{ctx}: {caller}\n{d}"
                        );
                    } else {
                        assert_eq!(f.status, Status::Proved, "{ctx}: {caller}\n{d}");
                        assert!(f.unconditional, "{ctx}: {caller}\n{d}");
                    }
                }
            }
        }
    }
}

/// Link `newlib_use.c` for `cpu` with newlib's C library (the multilib the compiler picks for
/// the core): None, after a `skipping` line, where the toolchain has no newlib for it.
fn link_newlib(cpu: &str) -> Option<PathBuf> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let mcpu = format!("-mcpu={cpu}");
    let libc = Command::new("arm-none-eabi-gcc")
        .args([&mcpu, "-mthumb", "-print-file-name=libc.a"])
        .output()
        .ok()?;
    let libc = String::from_utf8_lossy(&libc.stdout).trim().to_string();
    if !Path::new(&libc).is_absolute() || !Path::new(&libc).exists() {
        eprintln!("skipping: no newlib for {cpu}");
        return None;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!("{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
    let out = dir.join(format!("newlib-{cpu}-{uniq}.elf"));
    run(Command::new("arm-none-eabi-gcc")
        .args([&mcpu, "-mthumb", "-Os", "-ffreestanding", "-nostartfiles"])
        .arg(format!("-Wl,-T,{}", corpus("link.ld").display()))
        .arg(corpus("newlib_use.c"))
        .args(["-Wl,--start-group", "-lc", "-lgcc", "-Wl,--end-group", "-o"])
        .arg(&out))
    .then_some(out)
}

/// `image` with the routine `name` made wrong by one instruction: its first byte load or
/// store (in the order of its code) reads or writes another byte (the immediate offset or
/// the post-increment one less or more, another index register), or, for a routine without
/// one (newlib's `strlen` for ARMv7-M and ARMv7E-M), a byte mask ORed where it is ANDed or
/// the bytes of a word taken in the wrong order.
fn mutate(image: &mut cverif::image::Image, name: &str) {
    use cverif::thumb::decode::{Op, decode};
    let sym = (image.symbols.iter())
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("no {name}"))
        .clone();
    let start = sym.addr & !1;
    let seg = (image.segments.iter_mut())
        .find(|s| s.addr <= start && start + sym.size <= s.addr + s.data.len() as u32)
        .expect("the routine's segment");
    let base = seg.addr;
    let hw = |d: &[u8], a: u32| u16::from_le_bytes([d[(a - base) as usize], d[(a - base) as usize + 1]]);
    let mut a = start;
    while a < start + sym.size {
        let off = (a - base) as usize;
        let Some(insn) = decode(&seg.data[off..], a, false) else {
            a += 2;
            continue;
        };
        if let Op::Load { size: 1, .. } | Op::Store { size: 1, .. } = insn.op {
            // 16 bits: bit 6 (the immediate's lowest bit, or the index register's); 32 bits:
            // bit 0 of the second halfword (the same).
            let at = if insn.len == 2 { a } else { a + 2 };
            let bit = if insn.len == 2 { 0x40 } else { 1 };
            let v = hw(&seg.data, at) ^ bit;
            seg.data[(at - base) as usize..][..2].copy_from_slice(&v.to_le_bytes());
            return;
        }
        a += insn.len as u32;
    }
    // No byte access: `orrne r3, r2` (the first word's bytes before the string set) made an
    // AND, or `rev r2, r2` (the word's first zero byte found from its low end) a REV16.
    for a in (start..start + sym.size).step_by(2) {
        let v = hw(&seg.data, a);
        let to: u16 = match v {
            0x4313 => 0x4013,
            0xba12 => 0xba52,
            _ => continue,
        };
        seg.data[(a - base) as usize..][..2].copy_from_slice(&to.to_le_bytes());
        return;
    }
    panic!("no instruction of {name} to make wrong");
}

/// newlib's `memcpy`, `memmove`, `memset`, `strlen` and `strchr` (`-lc`) for ARMv6-M,
/// ARMv7-M, ARMv7E-M and ARMv8-M Mainline (the multilibs of the installed toolchain: the
/// assembly routines copying 64 bytes at a time, testing a word or a doubleword of a string
/// with the `(x - 0x01010101) & ~x & 0x80808080` trick or UADD8 / SEL, and the C ones a word
/// at a time where the blocks are aligned, `strchr` testing each word for the terminator and
/// the character) are proved to meet their contracts by their code (`verify::qualify`), and
/// their callers rest on them PROVED; so are `memchr` (a word at a time in C for ARMv6-M and
/// ARMv7-M, a doubleword at a time with UADD8 / SEL in assembly for ARMv7E-M) and `strrchr`
/// (`strchr` called in a loop, the last match kept).  Each made wrong by one instruction is
/// not proved (`strrchr`, which loads nothing itself: see
/// `newlib_strrchr_mutants_are_not_proved`).
#[test]
fn newlib_routines_qualified() {
    const ROUTINES: [(&str, &str); 7] = [
        ("memcpy", "copy"),
        ("memmove", "move"),
        ("memset", "fill"),
        ("strlen", "len"),
        ("strchr", "chr"),
        ("memchr", "mchr"),
        ("strrchr", "rchr"),
    ];
    // (ARMv8-M Mainline's routines are ARMv7-M's.)
    for cpu in ["cortex-m0plus", "cortex-m3", "cortex-m4"] {
        let Some(elf) = link_newlib(cpu) else { continue };
        let r = check(&elf, "newlib_use.c");
        let d = describe(&r);
        for (routine, caller) in ROUTINES {
            assert_eq!(func(&r, routine).status, Status::Proved, "{cpu} {routine}:\n{d}");
            assert_eq!(func(&r, caller).status, Status::Proved, "{cpu} {caller}:\n{d}");
            assert_eq!(rests_on(&r, caller, routine), "PROVED", "{cpu} {caller}:\n{d}");
        }
        let bytes = std::fs::read(&elf).unwrap();
        for (routine, _) in ROUTINES.into_iter().filter(|r| r.0 != "strrchr") {
            let mut image = cverif::inputs::load(&bytes, 0, &[], &[], None).unwrap();
            mutate(&mut image, routine);
            let copts = cverif::c::Options::for_image(&image);
            let prog = cverif::c::parse_files(&[corpus("newlib_use.c")], &copts).expect("parse C");
            let mut opts = Options::default();
            opts.jobs = 2;
            opts.work_limit = 30_000;
            opts.only = vec![routine.to_string()];
            let r = verify(&prog, &image, &opts);
            let d = describe(&r);
            assert_ne!(func(&r, routine).status, Status::Proved, "{cpu} wrong {routine}:\n{d}");
        }
    }
}

/// newlib's `memchr` for ARMv7E-M (a byte loop up to a doubleword boundary, then a
/// doubleword at a time: each byte XORed with the character, UADD8 with 0xff to set a GE flag
/// for each byte that is not it, SEL to make a mask of the bytes that are, then the bytes
/// left one at a time) made wrong by one instruction is not proved, nor is its caller: the
/// position in the second word one too far (`subeq r0, #3` made #4) or in the first one too
/// near (`subne r0, #7` made #6), the SEL's operands swapped (the bytes that are not the
/// character taken for those that are), the bytes left after the doubleword loop counted
/// modulo 16 (past the block), and the doubleword loop counted down from a multiple of 4.
#[test]
fn newlib_doubleword_memchr_mutants_are_not_proved() {
    let Some(elf) = link_newlib("cortex-m4") else { return };
    let bytes = std::fs::read(&elf).unwrap();
    // (Each: the halfwords of the instruction in the routine, and what they are made.)
    let mutants: [(&[u16], &[u16]); 5] = [
        (&[0x3803], &[0x3804]),
        (&[0x3807], &[0x3806]),
        (&[0xfaa3, 0xf587], &[0xfaa7, 0xf583]),
        (&[0xf002, 0x0207], &[0xf002, 0x020f]),
        (&[0xf022, 0x0407], &[0xf022, 0x0403]),
    ];
    for (from, to) in mutants {
        let mut image = cverif::inputs::load(&bytes, 0, &[], &[], None).unwrap();
        let sym = (image.symbols.iter())
            .find(|s| s.name == "memchr")
            .expect("memchr")
            .clone();
        let start = sym.addr & !1;
        let seg = (image.segments.iter_mut())
            .find(|s| s.addr <= start && start + sym.size <= s.addr + s.data.len() as u32)
            .expect("the routine's segment");
        let code = &mut seg.data[(start - seg.addr) as usize..][..sym.size as usize];
        let want: Vec<u8> = from.iter().flat_map(|h| h.to_le_bytes()).collect();
        let at = (0..=code.len() - want.len())
            .step_by(2)
            .find(|&i| code[i..i + want.len()] == want[..])
            .unwrap_or_else(|| panic!("no {from:04x?} in memchr"));
        let put: Vec<u8> = to.iter().flat_map(|h| h.to_le_bytes()).collect();
        code[at..at + put.len()].copy_from_slice(&put);
        let copts = cverif::c::Options::for_image(&image);
        let prog = cverif::c::parse_files(&[corpus("newlib_use.c")], &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        opts.only = vec!["mchr".to_string()];
        let r = verify(&prog, &image, &opts);
        let d = describe(&r);
        let what = format!("{from:04x?} made {to:04x?}");
        assert_ne!(func(&r, "memchr").status, Status::Proved, "{what}:\n{d}");
        assert_ne!(func(&r, "mchr").status, Status::Proved, "{what}:\n{d}");
    }
}

/// newlib's `strrchr` (C: `strchr` called from the byte after each match until it returns a
/// null pointer, the last match kept; the character zero is `strchr`'s own search for the
/// terminator) for ARMv6-M and ARMv7-M made wrong by one instruction is not proved, nor is its
/// caller: the next search started two bytes on, the match kept taken from another register,
/// the test for the character zero made one for 1 (ARMv6-M) or left out (ARMv7-M: the search
/// for zero goes on past the terminator), the value returned taken from the next start
/// (ARMv7-M) or from it while the last match was null (ARMv6-M); and neither is it where the
/// `strchr` it calls is made wrong.  (newlib builds differ in the register the ARMv6-M routine
/// tests the character in: `cmp r3, #0` after `uxtb r3, r1`, or `cmp r1, #0` after `uxtb r1,
/// r1`.  The first of the alternatives found in the routine is the one made wrong.)
#[test]
fn newlib_strrchr_mutants_are_not_proved() {
    // (Each: alternatives of the halfword of the instruction in the routine, and what it is
    // made.)
    type Alternatives = &'static [(u16, u16)];
    let mutants: [(&str, &[Alternatives]); 2] = [
        (
            "cortex-m0plus",
            &[
                &[(0x1c58, 0x1c98)],
                &[(0x001d, 0x0025)],
                &[(0x2b00, 0x2b01), (0x2900, 0x2901)],
                &[(0x0028, 0x0018)],
            ],
        ),
        (
            "cortex-m3",
            &[
                &[(0x1c43, 0x1c83)],
                &[(0x4605, 0x461d)],
                &[(0xd00c, 0xbf00)],
                &[(0x4628, 0x4618)],
            ],
        ),
    ];
    for (cpu, list) in mutants {
        let Some(elf) = link_newlib(cpu) else { continue };
        let bytes = std::fs::read(&elf).unwrap();
        let run = |image: &cverif::image::Image, what: &str| {
            let copts = cverif::c::Options::for_image(image);
            let prog = cverif::c::parse_files(&[corpus("newlib_use.c")], &copts).expect("parse C");
            let mut opts = Options::default();
            opts.jobs = 2;
            opts.work_limit = 30_000;
            opts.only = vec!["rchr".to_string()];
            let r = verify(&prog, image, &opts);
            let d = describe(&r);
            assert_ne!(func(&r, "strrchr").status, Status::Proved, "{cpu} {what}:\n{d}");
            assert_ne!(func(&r, "rchr").status, Status::Proved, "{cpu} {what}:\n{d}");
        };
        for &alternatives in list {
            let mut image = cverif::inputs::load(&bytes, 0, &[], &[], None).unwrap();
            let sym = (image.symbols.iter())
                .find(|s| s.name == "strrchr")
                .expect("strrchr")
                .clone();
            let start = sym.addr & !1;
            let seg = (image.segments.iter_mut())
                .find(|s| s.addr <= start && start + sym.size <= s.addr + s.data.len() as u32)
                .expect("the routine's segment");
            let code = &mut seg.data[(start - seg.addr) as usize..][..sym.size as usize];
            let (at, (from, to)) = (alternatives.iter())
                .find_map(|&(from, to)| {
                    let at = (0..code.len() - 1)
                        .step_by(2)
                        .find(|&i| code[i..i + 2] == from.to_le_bytes())?;
                    Some((at, (from, to)))
                })
                .unwrap_or_else(|| panic!("none of {alternatives:04x?} in {cpu}'s strrchr"));
            code[at..at + 2].copy_from_slice(&to.to_le_bytes());
            run(&image, &format!("{from:04x} made {to:04x}"));
        }
        let mut image = cverif::inputs::load(&bytes, 0, &[], &[], None).unwrap();
        mutate(&mut image, "strchr");
        run(&image, "strchr made wrong");
    }
}

/// A routine proved against its contract returns: newlib's `memset` for ARMv7-M (newlib 4.6,
/// `bad.S` BAD=25) is proved, and its caller rests on it PROVED; made to store the same byte
/// for ever where the destination is not word-aligned (BAD=24: its pointer does not move, and
/// the loop compares it with the end again and again) it is not, though every path that
/// leaves its loop does what the contract says, and neither is its caller.
#[test]
fn a_routine_that_never_returns_is_not_qualified() {
    for (bad, good) in [(25, true), (24, false)] {
        let flag = format!("-DBAD={bad}");
        let Some(elf) = link(
            &format!("fill-{bad}"),
            "cortex-m3",
            &[("fill_use.c", &[]), ("bad.S", &[flag.as_str()])],
        ) else {
            eprintln!("skipping: cannot build for cortex-m3");
            return;
        };
        let r = check(&elf, "fill_use.c");
        let d = describe(&r);
        if good {
            assert_eq!(func(&r, "memset").status, Status::Proved, "BAD={bad}:\n{d}");
            assert_eq!(func(&r, "fill").status, Status::Proved, "BAD={bad}:\n{d}");
            assert_eq!(rests_on(&r, "fill", "memset"), "PROVED", "BAD={bad}:\n{d}");
        } else {
            assert_ne!(func(&r, "memset").status, Status::Proved, "BAD={bad}:\n{d}");
            assert_ne!(func(&r, "fill").status, Status::Proved, "BAD={bad}:\n{d}");
        }
    }
}

/// An unrelated constant-time mark must still let the quotient and
/// remainder callers rely on the helper's functional proof (#148).
#[test]
fn unrelated_mark_keeps_64bit_division_contract() {
    let Some(elf) = link_plain(
        "ctdiv64",
        "cortex-m4",
        &[("div64_use.c", &["-DPAD"]), ("rust_div64.S", &[])],
    ) else {
        eprintln!("skipping: cannot build for cortex-m4");
        return;
    };
    let mut opts = Options::default();
    opts.ct.funcs.push(("pad".into(), vec!["0".into()]));
    opts.only = ["pad", "udiv64", "umod64", "us_ms"].map(String::from).into();
    opts.work_limit = 30_000;
    opts.time_limit = std::time::Duration::from_secs(3600);
    let r = check_with_options(&elf, "div64_use.c", &["PAD"], &opts);
    let d = describe(&r);
    assert_eq!(
        func(&r, "pad").constant_time.as_ref().map(|c| c.claim),
        Some("proved"),
        "{d}"
    );
    for name in ["udiv64", "umod64", "us_ms"] {
        assert_eq!(func(&r, name).status, Status::Proved, "{name}:\n{d}");
        assert_eq!(rests_on(&r, name, "__aeabi_uldivmod"), "PROVED", "{name}:\n{d}");
    }
    let helper = func(&r, "__aeabi_uldivmod");
    assert_eq!(helper.status, Status::Proved, "{d}");
    assert!(helper.constant_time.is_none(), "{d}");
}

/// Rust's compiler_builtins' 64-bit division (#135, copied from the Trezor Safe 3 bootloader:
/// `rust_div64.S`) is proved by its code against the 64-bit division contract (`div64`): its
/// shift-and-subtract loops by invariants of the shifted divisor, its `udiv` steps through the
/// identity of their products, and the callers that divide `uint64_t` values with it are
/// PROVED, and so is the signed `__aeabi_ldivmod`, case by case of the signs (a negative
/// dividend's magnitude 2^63 a case of its own), and the callers dividing `int64_t` values.
/// A remainder one too large, a quotient with the wrong high word on one path, a quotient left
/// positive for some negative divisors, a store outside the routine's frame, a negative
/// divisor's magnitude one too small, and a dividend's magnitude one too large only for
/// negative divisors above -2^16 or only for `INT64_MIN` leave the routine, and what rests on
/// it, unproved.
#[test]
fn rust_64bit_division_is_proved_by_its_code() {
    let build = |m: u32| {
        let d = format!("-DMUTANT={m}");
        link_plain(
            "rdiv64",
            "cortex-m4",
            &[("div64_use.c", &[d.as_str()]), ("rust_div64.S", &[d.as_str()])],
        )
    };
    // (Only the functions asked about, with the routines they rest on.)
    let check_only = |elf: &Path, names: &[&str]| {
        let image = cverif::inputs::load(&std::fs::read(elf).unwrap(), 0, &[], &[], None).unwrap();
        let copts = cverif::c::Options::for_image(&image);
        let prog = cverif::c::parse_files(&[corpus("div64_use.c")], &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        // (The work budget decides: the wall-clock limit per function, which the proof of
        // the division routine honors, only a safety net.  The signed routine's proof takes
        // minutes on a slow machine.)
        opts.time_limit = std::time::Duration::from_secs(3600);
        opts.only = names.iter().map(|n| n.to_string()).collect();
        verify(&prog, &image, &opts)
    };
    let Some(good) = build(0) else {
        eprintln!("skipping: cannot build for cortex-m4");
        return;
    };
    let unsigned = ["udiv64", "umod64", "us_ms"];
    let signed = ["sdiv64", "smod64", "scaled_div"];
    let r = check_only(&good, &[&unsigned[..], &signed[..]].concat());
    let d = describe(&r);
    assert_eq!(func(&r, "__aeabi_uldivmod").status, Status::Proved, "{d}");
    for f in unsigned {
        assert_eq!(func(&r, f).status, Status::Proved, "{f}:\n{d}");
        assert_eq!(rests_on(&r, f, "__aeabi_uldivmod"), "PROVED", "{f}:\n{d}");
    }
    assert_eq!(func(&r, "__aeabi_ldivmod").status, Status::Proved, "{d}");
    for f in signed {
        assert_eq!(func(&r, f).status, Status::Proved, "{f}:\n{d}");
        assert_eq!(rests_on(&r, f, "__aeabi_ldivmod"), "PROVED", "{f}:\n{d}");
    }
    for (m, routine, victims) in [
        (1, "__aeabi_uldivmod", &unsigned[..]),
        (2, "__aeabi_uldivmod", &unsigned[..]),
        (3, "__aeabi_ldivmod", &signed[..]),
        (4, "__aeabi_uldivmod", &unsigned[..]),
        (5, "__aeabi_ldivmod", &signed[..]),
        (6, "__aeabi_ldivmod", &signed[..]),
        (7, "__aeabi_ldivmod", &signed[..]),
    ] {
        let Some(elf) = build(m) else { return };
        let r = check_only(&elf, victims);
        let d = describe(&r);
        assert_ne!(func(&r, routine).status, Status::Proved, "mutant {m}:\n{d}");
        for f in victims {
            assert_ne!(func(&r, f).status, Status::Proved, "mutant {m}: {f}:\n{d}");
        }
    }
}

/// libgcc's 64-bit division from the installed toolchain (#135), for ARMv6-M, ARMv7-M and
/// ARMv7E-M: the callers dividing `uint64_t` and `int64_t` values are PROVED exactly where
/// the routine they call is, and never different.  The unsigned routine for ARMv7-M and
/// ARMv7E-M must be proved by its normalized long division (#149), including when the same
/// code is linked at two addresses.  Every routine keeps its verdict across a change of
/// address in the same process, where a failure is kept
/// (see `div64::FAILED`).  Wrappers of libgcc's `__udivmoddi4` with a remainder one too large,
/// a remainder left positive for a negative dividend, and a store outside the frame are not
/// proved, nor is what rests on them; and a routine that was not proved keeps no other routine
/// from being tried (compiler_builtins' division, proved after a mutant of it failed).
#[test]
fn libgcc_64bit_division_has_one_verdict_per_code() {
    let unsigned = ["udiv64", "umod64", "us_ms"];
    let signed = ["sdiv64", "smod64"];
    let check_only = |elf: &Path| {
        let image = cverif::inputs::load(&std::fs::read(elf).unwrap(), 0, &[], &[], None).unwrap();
        let copts = cverif::c::Options::for_image(&image);
        let prog = cverif::c::parse_files(&[corpus("div64_use.c")], &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        opts.only = unsigned.iter().chain(&signed).map(|n| n.to_string()).collect();
        verify(&prog, &image, &opts)
    };
    let consistent = |r: &Report, what: &str| {
        let d = describe(r);
        assert!(!r.has_mismatch(), "{what}:\n{d}");
        for (routine, callers) in [("__aeabi_uldivmod", &unsigned[..]), ("__aeabi_ldivmod", &signed[..])] {
            let proved = func(r, routine).status == Status::Proved;
            for f in callers {
                assert_eq!(func(r, f).status == Status::Proved, proved, "{what}: {f}:\n{d}");
            }
        }
    };
    for cpu in ["cortex-m0", "cortex-m3", "cortex-m4"] {
        let mut verdicts = Vec::new();
        for pad in [&[][..], &["-DPAD"][..]] {
            let Some(elf) = link_plain("lgdiv64", cpu, &[("div64_use.c", pad)]) else {
                eprintln!("skipping: cannot build for {cpu}");
                return;
            };
            let r = check_only(&elf);
            consistent(&r, &format!("{cpu} {pad:?}"));
            if cpu != "cortex-m0" {
                assert_eq!(
                    func(&r, "__aeabi_uldivmod").status,
                    Status::Proved,
                    "{cpu} {pad:?}:\n{}",
                    describe(&r)
                );
            }
            verdicts.push(["__aeabi_uldivmod", "__aeabi_ldivmod"].map(|n| format!("{:?}", func(&r, n).status)));
        }
        assert_eq!(verdicts[0], verdicts[1], "{cpu}: the same routine at another address");
    }
    for cpu in ["cortex-m3", "cortex-m4"] {
        for (m, routine, victims) in [
            (1, "__aeabi_uldivmod", &unsigned[..]),
            (2, "__aeabi_ldivmod", &signed[..]),
            (3, "__aeabi_uldivmod", &unsigned[..]),
        ] {
            let d = format!("-DMUTANT={m}");
            let Some(elf) = link_plain(
                "lgdiv64m",
                cpu,
                &[("div64_use.c", &[]), ("libgcc_div64.S", &[d.as_str()])],
            ) else {
                return;
            };
            let r = check_only(&elf);
            let dd = describe(&r);
            assert_ne!(func(&r, routine).status, Status::Proved, "{cpu} mutant {m}:\n{dd}");
            for f in victims {
                assert_ne!(func(&r, f).status, Status::Proved, "{cpu} mutant {m}: {f}:\n{dd}");
            }
        }
    }
    // A failure kept is that code's only: compiler_builtins' unsigned division, after its
    // mutant with the remainder one too large failed in this process, is proved.
    let rust = |m: u32| {
        let d = format!("-DMUTANT={m}");
        link_plain(
            "rdiv64k",
            "cortex-m4",
            &[("div64_use.c", &[d.as_str()]), ("rust_div64.S", &[d.as_str()])],
        )
    };
    let (Some(bad), Some(good)) = (rust(1), rust(0)) else {
        return;
    };
    let r = check_only(&bad);
    assert_ne!(func(&r, "__aeabi_uldivmod").status, Status::Proved, "{}", describe(&r));
    let r = check_only(&good);
    assert_eq!(func(&r, "__aeabi_uldivmod").status, Status::Proved, "{}", describe(&r));
}

/// Rust's compiler_builtins gives `memset` and `memcmp` as weak wrappers that tail-jump to
/// the mangled routines holding the loops (#135, rustc nightly at opt-level "z" with frame
/// pointers): both are proved through the jump, `memset`'s loop widening the fill byte to a
/// word (counted by constants) run as it is, and their callers rest on them PROVED.  A
/// `memset` that widens the byte wrong, and a `memcmp` returning the difference the other way
/// round, are not proved, and neither is what rests on them.
#[test]
fn routines_behind_tail_jumps_are_proved() {
    let build = |m: u32| {
        let d = format!("-DMUTANT={m}");
        link_plain(
            "rthunks",
            "cortex-m4",
            &[("rust_thunks_use.c", &[d.as_str()]), ("rust_thunks.S", &[d.as_str()])],
        )
    };
    let Some(good) = build(0) else {
        eprintln!("skipping: cannot build for cortex-m4");
        return;
    };
    let r = check(&good, "rust_thunks_use.c");
    let d = describe(&r);
    for (routine, callers) in [("memset", &["fill"][..]), ("memcmp", &["same", "order"][..])] {
        assert_eq!(func(&r, routine).status, Status::Proved, "{routine}:\n{d}");
        for f in callers {
            assert_eq!(func(&r, f).status, Status::Proved, "{f}:\n{d}");
            assert_eq!(rests_on(&r, f, routine), "PROVED", "{f}:\n{d}");
        }
    }
    for (m, victims) in [(1, &["memset", "fill"][..]), (2, &["memcmp", "same", "order"][..])] {
        let Some(elf) = build(m) else { return };
        let r = check(&elf, "rust_thunks_use.c");
        let d = describe(&r);
        for f in victims {
            assert_ne!(func(&r, f).status, Status::Proved, "mutant {m}: {f}:\n{d}");
        }
    }
}

/// Rust's compiler_builtins `memcpy` (#135: the Trezor Safe 3 bootloader's), behind weak
/// wrappers tail-jumping to it: for a source misaligned in its word it builds the first
/// partial word in a stack buffer, then stores each destination word as the last source
/// word loaded shifted right by 8, 16 or 24 bits ORed with the next one shifted left by the
/// rest.  The loop is proved with the fact that the bits of the last word it uses are those
/// of the source word where the moving pointer points (the same shift of both), and the
/// routine and its caller are proved.  A loop that combines the words with the wrong shift
/// or none, an aligned loop that stops a word early, and a first partial word built wrong,
/// are not proved, and neither is what rests on them.
#[test]
fn misaligned_word_copy_is_proved() {
    let build = |m: u32| {
        let d = format!("-DMUTANT={m}");
        link_plain(
            "rmemcpy",
            "cortex-m4",
            &[("rust_memcpy_use.c", &[d.as_str()]), ("rust_memcpy.S", &[d.as_str()])],
        )
    };
    let Some(good) = build(0) else {
        eprintln!("skipping: cannot build for cortex-m4");
        return;
    };
    let r = check(&good, "rust_memcpy_use.c");
    let d = describe(&r);
    for routine in ["memcpy", "__aeabi_memcpy"] {
        assert_eq!(func(&r, routine).status, Status::Proved, "{routine}:\n{d}");
    }
    assert_eq!(func(&r, "copy").status, Status::Proved, "copy:\n{d}");
    assert_eq!(rests_on(&r, "copy", "memcpy"), "PROVED", "copy:\n{d}");
    for m in 1..=4 {
        let Some(elf) = build(m) else { return };
        let r = check(&elf, "rust_memcpy_use.c");
        let d = describe(&r);
        for f in ["memcpy", "__aeabi_memcpy", "copy"] {
            assert_ne!(func(&r, f).status, Status::Proved, "mutant {m}: {f}:\n{d}");
        }
    }
}

/// `strncpy` against its contract (copy up to `n` bytes, stop after the terminator, pad
/// with zeros up to `n`), where the comparison with the text's byte loop does not settle it:
/// newlib-nano's byte loop (#135: the Trezor Safe 3 bootloader's) is proved, and its callers
/// rest on it PROVED.  A copy that stops after 100 bytes as at a terminator (beyond what the
/// comparison reaches: the contract's proof rejects it), padding a byte too far, a first byte
/// copied for `n = 0`, and newlib's word-at-a-time version with its zero-byte test, its
/// bound or its padding wrong, are not proved, and neither is what rests on them.
#[test]
fn strncpy_is_proved_against_its_contract() {
    let build = |variant: u32, m: u32| {
        let v = format!("-DVARIANT={variant}");
        let d = format!("-DMUTANT={m}");
        link_plain(
            "strncpy",
            "cortex-m4",
            &[("strncpy_use.c", &[]), ("strncpy.S", &[v.as_str(), d.as_str()])],
        )
    };
    let Some(good) = build(1, 0) else {
        eprintln!("skipping: cannot build for cortex-m4");
        return;
    };
    let r = check(&good, "strncpy_use.c");
    let d = describe(&r);
    assert_eq!(func(&r, "strncpy").status, Status::Proved, "strncpy:\n{d}");
    for f in ["set_name", "copy_n"] {
        assert_eq!(func(&r, f).status, Status::Proved, "{f}:\n{d}");
        assert_eq!(rests_on(&r, f, "strncpy"), "PROVED", "{f}:\n{d}");
    }
    for (variant, m) in [(1, 4), (1, 5), (1, 6), (0, 1), (0, 2), (0, 3)] {
        let Some(elf) = build(variant, m) else { return };
        let r = check(&elf, "strncpy_use.c");
        let d = describe(&r);
        for f in ["strncpy", "set_name", "copy_n"] {
            assert_ne!(
                func(&r, f).status,
                Status::Proved,
                "variant {variant} mutant {m}: {f}:\n{d}"
            );
        }
    }
}

/// A `strchr` of the image (its source not given) that tests a word at a time for the
/// terminator and the character, as newlib's, is proved to meet the C library's contract
/// (`verify::qualify`), and its caller rests on it PROVED.  Made to return the byte after the
/// one found (1), to run past the terminator (2), to compare the next byte (3), to read the
/// word after the one it stops at (4), or to skip the character in the bytes before the
/// first aligned word (5), neither it nor its caller is proved.
#[test]
fn strchr_is_proved_against_its_contract() {
    for cpu in ["cortex-m4", "cortex-m0plus"] {
        let build = |m: u32| {
            let d = format!("-DMUTANT={m}");
            link_plain(
                "strchr",
                cpu,
                &[
                    ("wstrchr_use.c", &[]),
                    ("wstrchr.c", &["-ffreestanding", "-fno-builtin", d.as_str()]),
                ],
            )
        };
        let Some(good) = build(0) else {
            eprintln!("skipping: cannot build for {cpu}");
            return;
        };
        let r = check(&good, "wstrchr_use.c");
        let d = describe(&r);
        assert_eq!(func(&r, "strchr").status, Status::Proved, "{cpu}:\n{d}");
        assert_eq!(func(&r, "find").status, Status::Proved, "{cpu}:\n{d}");
        assert_eq!(rests_on(&r, "find", "strchr"), "PROVED", "{cpu}:\n{d}");
        for m in 1..=5 {
            let Some(elf) = build(m) else { return };
            let r = check(&elf, "wstrchr_use.c");
            let d = describe(&r);
            for f in ["strchr", "find"] {
                assert_ne!(func(&r, f).status, Status::Proved, "{cpu} mutant {m}: {f}:\n{d}");
            }
        }
    }
}

/// A backward two-word move uses the original source bytes even where the
/// blocks overlap. Both pointers must meet the reported alignment, and a
/// wrong source stride must prevent a proof even for the aligned caller.
#[test]
fn backward_word_move_checks_both_blocks_and_the_stride() {
    for mutant in [false, true] {
        let flags: &[&str] = if mutant { &["-DMUTANT"] } else { &[] };
        let Some(elf) = link_plain(
            "move_words",
            "cortex-m4",
            &[("move_words.c", &[]), ("move_words.S", flags)],
        ) else {
            return;
        };
        let r = check(&elf, "move_words.c");
        let d = describe(&r);
        let helper = func(&r, "__aeabi_memmove4");
        let caller = func(&r, "move_words");
        if mutant {
            assert_ne!(helper.status, Status::Proved, "{d}");
            assert_ne!(caller.status, Status::Proved, "{d}");
            continue;
        }
        assert_eq!(helper.status, Status::Proved, "{d}");
        assert!(
            helper
                .given
                .as_deref()
                .is_some_and(|s| s.contains("aligned to 4 bytes")),
            "{d}"
        );
        assert_eq!(caller.status, Status::Proved, "{d}");
        for name in ["odd_dest", "odd_src", "unknown"] {
            assert!(
                matches!(&func(&r, name).status, Status::Inconclusive(s) if s.contains("aligned to 4 bytes")),
                "{name}: {d}"
            );
        }
    }
}

/// `__aeabi_memclr4` and `__aeabi_memcpy4` that store a word at a time (#134: Rust's
/// compiler_builtins gives them so) are right only for word-aligned blocks.  They are proved
/// for blocks aligned to 4 bytes, a precondition the proof chose because the code needs it
/// (not because of the names: `words.S` names nothing it relies on), and a caller rests on
/// them PROVED only where its blocks are proved aligned: an object of the program, or a
/// pointer the source accesses an `int` through before the call.  A caller that only passes a
/// parameter on (nothing promises it aligned), passes an address one or two bytes into an
/// object, or reads an `int` through the pointer only after the call (which may trap first),
/// is not proved; nor is any caller of a routine that clears a byte too many or copies the
/// wrong bytes for some aligned blocks.
#[test]
fn word_routines_proved_for_aligned_blocks() {
    for cpu in ["cortex-m4", "cortex-m0plus"] {
        let build = |m: u32| {
            let d = format!("-DMUTANT={m}");
            link_plain(
                "words",
                cpu,
                &[("words_use.c", &[d.as_str()]), ("words.S", &[d.as_str()])],
            )
        };
        let Some(good) = build(0) else {
            eprintln!("skipping: cannot build for {cpu}");
            return;
        };
        let r = check(&good, "words_use.c");
        let d = describe(&r);
        for routine in ["__aeabi_memclr4", "__aeabi_memcpy4"] {
            assert_eq!(func(&r, routine).status, Status::Proved, "{cpu} {routine}:\n{d}");
            assert!(func(&r, routine).given.is_some(), "{cpu} {routine}:\n{d}");
        }
        for f in ["clear_g", "copy_g", "clear_used"] {
            assert_eq!(func(&r, f).status, Status::Proved, "{cpu} {f}:\n{d}");
        }
        // (An `int` read through the pointer only after the call does not make it aligned at
        // the call, which may trap first: undefined behaviour does not reach back before it.)
        for f in ["clear_param", "clear_odd", "clear_then_read", "clear_stop_read"] {
            assert_ne!(func(&r, f).status, Status::Proved, "{cpu} {f}:\n{d}");
        }
        for (m, defines, victims) in [
            (1, &["MUTANT"][..], &["clear_g"][..]),
            (2, &[][..], &["__aeabi_memclr4", "clear_g", "clear_used"][..]),
            (3, &[][..], &["__aeabi_memcpy4", "copy_g"][..]),
        ] {
            let Some(elf) = build(m) else { return };
            let r = check_with(&elf, "words_use.c", defines);
            let d = describe(&r);
            for f in victims {
                assert_ne!(func(&r, f).status, Status::Proved, "{cpu} mutant {m}: {f}:\n{d}");
            }
        }
    }
}

/// How `guarded_divisions` builds its image: `guarded.c` and `guarded.S` (with `-DBAD=bad`)
/// for Cortex-M0 at -Os, linked with libgcc and the wrapper defined as `__aeabi_uidivmod` and
/// `__aeabi_uidiv`; with `strip`, those two names are then taken out of the symbol table, so
/// that the callers call `udivmod_guarded`, a name with no meaning to cverif (as in #131).
fn link_guarded(bad: u32, strip: bool) -> Option<PathBuf> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("library");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!("{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
    let flag = format!("-DBAD={bad}");
    let mut objs = Vec::new();
    for (i, f) in ["guarded.c", "guarded.S"].iter().enumerate() {
        let o = dir.join(format!("guarded-{bad}-{i}-{uniq}.o"));
        if !run(Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m0", "-mthumb", "-Os", "-ffreestanding", "-c", &flag])
            .arg(corpus(f))
            .arg("-o")
            .arg(&o))
        {
            return None;
        }
        objs.push(o);
    }
    let elf = dir.join(format!("guarded-{bad}-{uniq}.elf"));
    if !run(Command::new("arm-none-eabi-gcc")
        .args(["-mcpu=cortex-m0", "-mthumb", "-nostdlib"])
        .arg(format!("-Wl,-T,{}", corpus("link.ld").display()))
        .args([
            "-Wl,--defsym=__aeabi_uidivmod=udivmod_guarded",
            "-Wl,--defsym=__aeabi_uidiv=udivmod_guarded",
        ])
        .args(&objs)
        .arg("-o")
        .arg(&elf)
        .arg("-lgcc"))
    {
        return None;
    }
    if !strip {
        return Some(elf);
    }
    let out = dir.join(format!("guarded-{bad}-{uniq}-s.elf"));
    run(Command::new("arm-none-eabi-objcopy")
        .args(["--strip-symbol=__aeabi_uidivmod", "--strip-symbol=__aeabi_uidiv"])
        .arg(&elf)
        .arg(&out))
    .then_some(out)
}

/// The image of `elf` as a raw binary at its address with the symbol table `nm` prints, for
/// Cortex-M0: what #131 verified (`--cpu cortex-m0 --base ... --symbols <nm>`).
fn raw_image(elf: &Path) -> cverif::image::Image {
    let bin = elf.with_extension("bin");
    assert!(run(Command::new("arm-none-eabi-objcopy")
        .args(["-O", "binary"])
        .arg(elf)
        .arg(&bin)));
    let nm = Command::new("arm-none-eabi-nm").arg(elf).output().unwrap();
    let nm = String::from_utf8(nm.stdout).unwrap();
    let mut image = cverif::inputs::load(&std::fs::read(&bin).unwrap(), 0x0800_0000, &[], &[nm], None).unwrap();
    image.profile = image.profile.declared(Some("cortex-m0"), None).expect("a known core");
    image
}

/// Issue #131: on Cortex-M0 the binary divides where the source writes `/` and `%` by calling
/// a wrapper of the program's own (`guarded.S`) that refuses a zero divisor, then calls
/// libgcc's `__udivsi3` and computes the remainder from the quotient.  Its name decides
/// nothing: the code the call reaches is proved to meet the division contract (as a call of a
/// routine proved to divide, see `qualify`), and the callers are proved, under the run-time
/// ABI's names, under a name with no meaning (`udivmod_guarded`), and in a raw image with the
/// symbol table `nm` prints.
///
/// Each wrong wrapper is not proved, and nor are its callers: where its name is the run-time
/// ABI's, the routine is a difference against its contract; under its own name, a caller is a
/// difference only where the wrapper is shown not to divide (it returns another quotient, BAD=2,
/// 3, 5, 6, or stores to memory, BAD=4), and INCONCLUSIVE, naming it, where it is only not
/// proved to (a remainder off by one, BAD=1, makes the callers that read it INCONCLUSIVE and
/// leaves those that only divide proved; a right quotient by repeated subtraction, BAD=7, is
/// not proved, nor shown wrong; nor is one that clears a word of its caller's frame, BAD=8:
/// a store into the stack is not shown to be one the caller observes).
#[test]
fn guarded_divisions() {
    let callers = ["pick", "split", "quot", "scaled"];
    let mut ran = 0;
    for bad in 0..=8 {
        // (Under the run-time ABI's names: the right wrapper and one wrong one.)
        for strip in [false, true] {
            if !strip && ![0, 2].contains(&bad) {
                continue;
            }
            let Some(elf) = link_guarded(bad, strip) else {
                eprintln!("skipping: cannot build for cortex-m0");
                return;
            };
            ran += 1;
            let r = check(&elf, "guarded.c");
            let d = describe(&r);
            let at = format!("BAD={bad} strip={strip}\n{d}");
            assert_eq!(func(&r, "plain").status, Status::Proved, "{at}");
            for c in callers {
                let s = &func(&r, c).status;
                match (bad, strip) {
                    (0, _) => {
                        assert_eq!(*s, Status::Proved, "{c} {at}");
                        assert!(func(&r, c).unconditional, "{c} {at}");
                    }
                    (_, false) => assert!(matches!(s, Status::Inconclusive(_)), "{c} {at}"),
                    (1, true) if c == "quot" || c == "scaled" => assert_eq!(*s, Status::Proved, "{c} {at}"),
                    (1 | 7 | 8, true) => match s {
                        Status::Inconclusive(why) => assert!(why.contains("udivmod_guarded"), "{c} {at}"),
                        _ => panic!("{c} not INCONCLUSIVE: {at}"),
                    },
                    (_, true) => match s {
                        Status::Mismatch(why) => assert!(why.contains("does not divide"), "{c} {at}"),
                        _ => panic!("{c} not MISMATCH: {at}"),
                    },
                }
            }
            if !strip {
                let routine = &func(&r, "__aeabi_uidivmod").status;
                if bad == 0 {
                    assert_eq!(*routine, Status::Proved, "{at}");
                } else {
                    assert!(matches!(routine, Status::Mismatch(_)), "{at}");
                }
            }
        }
    }
    // The raw image, as the issue verified it.
    for bad in [0, 7] {
        let Some(elf) = link_guarded(bad, true) else { return };
        let image = raw_image(&elf);
        let copts = cverif::c::Options::for_image(&image);
        let prog = cverif::c::parse_files(&[corpus("guarded.c")], &copts).expect("parse C");
        let mut opts = Options::default();
        opts.jobs = 2;
        opts.work_limit = 30_000;
        let r = verify(&prog, &image, &opts);
        let d = describe(&r);
        for c in callers {
            let s = &func(&r, c).status;
            if bad == 0 {
                assert_eq!(*s, Status::Proved, "raw BAD={bad} {c}\n{d}");
            } else {
                assert!(matches!(s, Status::Inconclusive(_)), "raw BAD={bad} {c}\n{d}");
            }
        }
    }
    if ran == 0 {
        eprintln!("skipping: no arm-none-eabi-gcc");
    }
}

/// The compiler_builtins wrapper has a public math name. Its private
/// target is only a stand-in here, with no proof of the math contract.
#[test]
fn math_stub_keeps_its_library_dependency() {
    // push {r3,lr}; bl 0x8008; pop {r3,pc}
    // push {r7,lr}; mov r7,sp; pop.w {r7,lr}; b.w 0x8014
    // bx lr
    let code: Vec<_> = [
        0xb508u16, 0xf000, 0xf801, 0xbd08, 0xb580, 0x466f, 0xe8bd, 0x4080, 0xf000, 0xb800, 0x4770,
    ]
    .into_iter()
    .flat_map(u16::to_le_bytes)
    .collect();
    for name in ["floorf", "ceilf", "roundf", "truncf"] {
        let nm = format!("8000 8 T g\n8008 000c T {name}\n8014 2 t implementation\n");
        let mut image = cverif::image::Image::from_raw(&code, 0x8000, &nm).unwrap();
        image.profile = image.profile.declared(Some("cortex-m4"), None).unwrap();
        for changed in [false, true] {
            let expr = if changed { "0.0f" } else { "x" };
            let source = format!("float {name}(float); float g(float x) {{ return {name}({expr}); }}");
            let prog = cverif::c::parse_text("math.c", &source, &cverif::c::Options::for_image(&image)).unwrap();
            let r = verify(&prog, &image, &Options::default());
            let g = func(&r, "g");
            assert_eq!(r.veneers, 1, "{}", describe(&r));
            if changed {
                assert!(matches!(g.status, Status::Mismatch(_)), "{}", describe(&r));
            } else {
                assert!(
                    matches!(&g.status, Status::Inconclusive(s) if s.contains(name)),
                    "{}",
                    describe(&r)
                );
                assert_eq!(rests_on(&r, "g", name), "NOT VERIFIED");
                assert!(!g.unconditional);
            }
        }
    }
}

/// A bounded memcpy can leave many callers inconclusive. Give just the
/// library a larger budget and require the proof behind the wrapper (#213).
#[test]
fn library_work_limit_is_separate_from_caller_budget() {
    let Some(elf) = memory_contracts_image(false) else {
        return;
    };
    let mut opts = Options::default();
    opts.only = vec!["copy".into(), "leaf".into()];
    opts.jobs = 2;
    opts.work_limit = 30_000;
    for (work, proved) in [(1, false), (600_000, true)] {
        opts.library_work_limit = Some(work);
        let r = check_with_options(&elf, "ct_contracts.c", &[], &opts);
        let d = describe(&r);
        assert!(func(&r, "leaf").unconditional, "{d}");
        assert_eq!(func(&r, "copy").unconditional, proved, "{d}");
        if proved {
            assert_eq!(rests_on(&r, "copy", "memcpy"), "PROVED", "{d}");
        } else {
            assert!(matches!(func(&r, "memcpy").status, Status::Bounded(_)), "{d}");
            assert!(matches!(func(&r, "copy").status, Status::Inconclusive(_)), "{d}");
        }
    }
}
