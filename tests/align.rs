//! Accesses at addresses that are not a multiple of their size.
//!
//! A halfword or word LDR / STR faults at such an address on ARMv6-M and ARMv8-M Baseline,
//! and on ARMv7-M and ARMv8-M Mainline where CCR.UNALIGN_TRP is set. The build
//! attributes or a raw image's `--unalign-trp-clear` can declare that bit clear.
//! LDM, STM, LDRD, STRD fault at misaligned addresses on every core.
//! A binary that makes such an access where the source promises no alignment (a
//! packed member, a structure of alignment 1, a character buffer) may fault where the source
//! does not: a difference.  Where the source's own access promises it (an `int` read through
//! an `int *`), the access is aligned on every path the source defines, and the function is
//! proved.  The compilers' own code is proved: they keep to bytes where they must.
//!
//! Tests that need cross compilers skip themselves when these are not installed.

#[path = "support/cc_cache.rs"]
mod cc_cache;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/align")
        .join(name)
}

fn unique(ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("align");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!(
        "{}-{}.{ext}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

/// The object `cc` with `flags` makes of `src` (C or assembly), or None if it cannot.
fn build(cc: &str, flags: &[&str], src: &Path) -> Option<Image> {
    let obj = unique("o");
    let out = cc_cache::output(
        Command::new(cc)
            .args(flags)
            .args(["-w", "-c"])
            .arg(src)
            .arg("-o")
            .arg(&obj),
    )
    .ok()?;
    if !out.status.success() {
        eprintln!("skipping {cc} {flags:?}: {}", String::from_utf8_lossy(&out.stderr));
        return None;
    }
    let image = Image::from_elf(&std::fs::read(&obj).unwrap()).expect("load ELF");
    let _ = std::fs::remove_file(&obj);
    Some(image)
}

/// The hand-written `m0.s` for the core `cpu`.
fn hand_written(cpu: &str) -> Option<Image> {
    let text = std::fs::read_to_string(corpus("m0.s")).unwrap();
    let asm = unique("s");
    std::fs::write(&asm, text.replace(".cpu CPU", &format!(".cpu {cpu}"))).unwrap();
    let image = build("arm-none-eabi-gcc", &["-mthumb", &format!("-mcpu={cpu}")], &asm);
    let _ = std::fs::remove_file(&asm);
    image
}

fn check(image: &Image) -> Report {
    let srcs = [corpus("unaligned.c")];
    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.jobs = 2;
    verify(&prog, image, &opts)
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {:?} {}: {}\n", f.status, f.name, f.status.detail()))
        .collect()
}

/// Every function of `r` is proved but those of `faulting`, which are differences whose
/// message says which accesses fault and where (`core` in it).
fn expect(r: &Report, what: &str, faulting: &[(&str, &str)]) {
    assert_eq!(r.funcs.len(), 13, "{what}\n{}", describe(r));
    for f in &r.funcs {
        match faulting.iter().find(|x| x.0 == f.name) {
            Some((_, core)) => assert!(
                matches!(&f.status, Status::Mismatch(m) if m.contains("traps") && m.contains("not a multiple of") && m.contains(core)),
                "{what}: {} should fault {core}\n{}",
                f.name,
                describe(r)
            ),
            None => assert_eq!(f.status, Status::Proved, "{what}: {}\n{}", f.name, describe(r)),
        }
    }
}

/// Hand-written ARMv6-M code: every word or halfword access the source does not promise
/// aligned is a difference (it faults on the core); `int_get`, `cast_get` and `int_copy`,
/// whose source accesses `int`s, are proved.  Not so before: only constant addresses and
/// offsets from the stack pointer were checked, and the elements of an array member of a
/// packed structure (`pa_get`, `pa_clear`) were taken to be aligned for their type.
#[test]
fn misaligned_accesses_fault_on_armv6m() {
    for cpu in ["cortex-m0plus", "cortex-m0"] {
        let Some(image) = hand_written(cpu) else { return };
        let r = check(&image);
        let v6 = "on ARMv6-M";
        expect(
            &r,
            cpu,
            &[
                ("packed_get", v6),
                ("packed_set", v6),
                ("packed_half", v6),
                ("config_delay", v6),
                ("config_sum", "on every M-profile core"),
                ("buf_word", v6),
                ("pa_get", v6),
                ("pa_clear", v6),
                ("pa_last", v6),
                ("cfg_delay", v6),
            ],
        );
    }
}

/// The same code for ARMv7-M (`cortex-m3`), assembled without `Tag_CPU_unaligned_access`:
/// whether CCR.UNALIGN_TRP is set is not known, so the misaligned LDR may fault.
#[test]
fn misaligned_accesses_without_the_attribute_may_fault_on_armv7m() {
    let Some(image) = hand_written("cortex-m3") else { return };
    let r = check(&image);
    let trp = "on ARMv7-M where CCR.UNALIGN_TRP is set";
    expect(
        &r,
        "cortex-m3",
        &[
            ("packed_get", trp),
            ("packed_set", trp),
            ("packed_half", trp),
            ("config_delay", trp),
            ("config_sum", "on every M-profile core"),
            ("buf_word", trp),
            ("pa_get", trp),
            ("pa_clear", trp),
            ("pa_last", trp),
            ("cfg_delay", trp),
        ],
    );
}

/// ARMv7E-M code whose build attributes declare unaligned accesses: a misaligned LDR, STR or
/// LDRSH is made, a misaligned LDRD or LDM faults (they do on every core).
#[test]
fn declared_unaligned_accesses_on_armv7em() {
    let Some(image) = build("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m4"], &corpus("m4.s")) else {
        return;
    };
    let r = check(&image);
    let every = "on every M-profile core";
    expect(&r, "cortex-m4", &[("config_sum", every), ("buf_word", every)]);
}

/// The compilers' code for every core is proved at every level: where the source promises no
/// alignment they access bytes (ARMv6-M, ARMv8-M Baseline) or declare unaligned accesses.
#[test]
fn compiled_accesses_are_proved() {
    let ccs: [(&str, &[&str]); 6] = [
        ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m0plus"]),
        ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m23"]),
        ("arm-none-eabi-gcc", &["-mthumb", "-mcpu=cortex-m4"]),
        (
            "arm-none-eabi-gcc",
            &["-mthumb", "-mcpu=cortex-m4", "-mno-unaligned-access"],
        ),
        (
            "clang",
            &["--target=armv6m-none-eabi", "-mcpu=cortex-m0plus", "-mthumb"],
        ),
        (
            "clang",
            &[
                "--target=armv7em-none-eabi",
                "-mcpu=cortex-m4",
                "-mthumb",
                "-mfloat-abi=soft",
            ],
        ),
    ];
    for (cc, flags) in ccs {
        for opt in ["-O0", "-Os", "-O2"] {
            // (The loop of `pa_clear` stays a loop rather than a call of `memset`, whose code
            // the object does not have.)
            let mut all = flags.to_vec();
            all.extend([opt, "-fno-builtin"]);
            let Some(image) = build(cc, &all, &corpus("unaligned.c")) else {
                continue;
            };
            expect(&check(&image), &format!("{cc} {all:?}"), &[]);
        }
    }
}

/// `loop.c`: a loop that reads two members of a structure at every iteration and calls
/// through one, as MicroPython's `mp_vprintf` calls `print->print_strn(print->data, ...)`.
/// At the loop's head the source has not read them yet on the first arrival, so that no
/// fact at the head holds the pointer aligned: each iteration's access forks, and its
/// misaligned way (a trap) is matched against the source's.  Hand-written ARMv6-M code with
/// word loads: proved for the ordinary structure (the source's own reads promise the
/// alignment), a difference for the packed one (they promise none; it was proved before the
/// accesses could fault).  The compilers' code is proved for both.
#[test]
fn loop_accesses_on_armv6m() {
    let check_loop = |image: &Image| {
        let srcs = [corpus("loop.c")];
        let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
        let mut opts = Options::default();
        opts.work_limit = 30_000;
        opts.jobs = 2;
        verify(&prog, image, &opts)
    };
    let status = |r: &Report, name: &str| {
        (r.funcs.iter())
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name} not verified\n{}", describe(r)))
            .status
            .clone()
    };
    if let Some(image) = build(
        "arm-none-eabi-gcc",
        &["-mthumb", "-mcpu=cortex-m0"],
        &corpus("loop_m0.s"),
    ) {
        let r = check_loop(&image);
        assert_eq!(status(&r, "out_each"), Status::Proved, "{}", describe(&r));
        assert!(
            matches!(status(&r, "pout_each"), Status::Mismatch(m) if m.contains("traps") && m.contains("on ARMv6-M")),
            "{}",
            describe(&r)
        );
    }
    for opt in ["-O0", "-Os", "-O2"] {
        let Some(image) = build(
            "arm-none-eabi-gcc",
            &["-mthumb", "-mcpu=cortex-m0", opt],
            &corpus("loop.c"),
        ) else {
            continue;
        };
        let r = check_loop(&image);
        for name in ["out_each", "pout_each"] {
            assert_eq!(status(&r, name), Status::Proved, "gcc {opt}: {name}\n{}", describe(&r));
        }
    }
}

/// The packed read from #161, extracted as raw Thumb code without ELF attributes.
#[test]
fn raw_mainline_unalign_trp_clear() {
    let dir = unique("raw");
    std::fs::create_dir_all(&dir).unwrap();
    // ldr.w r0, [r0, #1]; bx lr
    std::fs::write(dir.join("record.bin"), [0xd0, 0xf8, 1, 0, 0x70, 0x47]).unwrap();
    std::fs::write(dir.join("record.nm"), "00010000 00000006 T read_value\n").unwrap();
    std::fs::write(
        dir.join("record.c"),
        "struct __attribute__((packed)) record { unsigned char tag; unsigned value; };\n\
         unsigned read_value(const struct record *p) { return p->value; }",
    )
    .unwrap();
    std::fs::write(
        dir.join("record.rs"),
        "#![no_std]\n#[repr(C, packed)] pub struct Record { tag: u8, value: u32 }\n\
         #[unsafe(no_mangle)] pub fn read_value(p: &Record) -> u32 { p.value }",
    )
    .unwrap();
    let run = |source: &str, options: &[&str], code| {
        let output = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .current_dir(&dir)
            .args(["--base", "0x10000", "--symbols", "record.nm"])
            .args(options)
            .args(["record.bin", source])
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.code(), Some(code), "{text}");
        text
    };
    let flag = "--unalign-trp-clear";
    for source in ["record.c", "record.rs"] {
        let text = run(source, &["--cpu", "cortex-m3"], 1);
        assert!(
            text.contains("MISMATCH") && text.contains("CCR.UNALIGN_TRP is set"),
            "{text}"
        );
        for cpu in ["cortex-m3", "cortex-m4", "cortex-m33"] {
            let text = run(source, &["--cpu", cpu, flag, "--json", "report.json"], 0);
            assert!(
                text.contains("PROVED") && text.contains("CCR.UNALIGN_TRP is clear"),
                "{text}"
            );
            let json = std::fs::read_to_string(dir.join("report.json")).unwrap();
            assert!(
                json.contains(flag) && json.contains("CCR.UNALIGN_TRP is clear"),
                "{json}"
            );
        }
    }
    for options in [
        &[flag][..],
        &["--cpu", "cortex-m0", flag],
        &["--cpu", "cortex-m23", flag],
    ] {
        assert!(run("record.c", options, 2).contains("requires a Mainline --cpu"));
    }
    let text = run(
        "record.bin",
        &["--compare", "--cpu", "cortex-m3", flag, "--json", "diff.json"],
        0,
    );
    assert!(text.contains("CCR.UNALIGN_TRP is clear"), "{text}");
    let json = std::fs::read_to_string(dir.join("diff.json")).unwrap();
    assert!(json.contains("\"unalign-trp-clear\": true"), "{json}");
    assert!(
        run(
            "record.bin",
            &["--compare", "--cpu", "cortex-m3", "--new-cpu", "cortex-m0", flag],
            2
        )
        .contains("requires a Mainline --cpu")
    );

    // adds r0, #1; ldmia r0!, {r1, r2}; mov r0, r1; bx lr. LDM always requires alignment.
    std::fs::write(dir.join("record.bin"), [1, 0x30, 6, 0xc8, 8, 0x46, 0x70, 0x47]).unwrap();
    std::fs::write(dir.join("record.nm"), "00010000 00000008 T read_value\n").unwrap();
    for source in ["record.c", "record.rs"] {
        let text = run(source, &["--cpu", "cortex-m3", flag], 1);
        assert!(
            text.contains("MISMATCH") && text.contains("on every M-profile core"),
            "{text}"
        );
    }
    // The same packed read encoded as Intel HEX has no build attributes
    // either, but the option is specific to raw binaries.
    std::fs::write(
        dir.join("record.bin"),
        ":020000021000EC\n:06000000D0F8010070477A\n:00000001FF\n",
    )
    .unwrap();
    assert!(run("record.c", &["--cpu", "cortex-m3", flag], 2).contains("requires a raw binary"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A store can make a previously symbolic address a known, misaligned
/// constant on one path (#261). Keep checking all defined paths and the
/// observable events before that store.
#[test]
fn known_misaligned_fallback() {
    // Thumb gcc -O2: ldr r3, literal; adds r2, r1, #1; cmp r0, #0;
    // it ne; movne r3, r0; strd r1, r2, [r3]; bx lr; .word 0x12345679.
    let code = [
        0x03, 0x4b, 0x4a, 0x1c, 0x00, 0x28, 0x18, 0xbf, 0x03, 0x46, 0xc3, 0xe9, 0x00, 0x12, 0x70, 0x47, 0x79, 0x56,
        0x34, 0x12,
    ];
    let mut image = Image::from_raw(&code, 0x10000, "10000 14 T fallback\n").unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    let check = |source: &str| {
        let prog = cverif::c::parse_text("fallback.c", source, &cverif::c::Options::for_image(&image)).unwrap();
        let mut r = verify(&prog, &image, &Options::default());
        assert_eq!(r.funcs.len(), 1, "{}", describe(&r));
        r.funcs.pop().unwrap()
    };
    let source = "
        typedef struct { unsigned a, b; } Pair;
        void note(void);
        void fallback(Pair *p, unsigned x) {
            if (!p) { p = (Pair *)0x12345679u; }
            p->a = x;
            p->b = x + 1;
        }";
    let f = check(source);
    assert_eq!(f.status, Status::Proved);
    assert_eq!(f.paths, 1);
    assert!(f.undefined_paths > 0);
    let packed = check(&source.replace("struct {", "struct __attribute__((packed)) {"));
    assert!(matches!(packed.status, Status::Mismatch(m) if m.contains("traps")));
    let call = check(&source.replace("if (!p) {", "if (!p) { note();"));
    assert!(matches!(call.status, Status::Mismatch(m) if m.contains("note")));
    let changed = check(&source.replace("x + 1", "x + 2"));
    assert!(matches!(changed.status, Status::Mismatch(m) if m.contains("memory at return")));
}

/// C11 6.5.3.2p3 cancels the dereference in &*p and &p[i]. Forming
/// those addresses cannot justify assuming the result is aligned.
#[test]
fn forming_a_pointer_is_not_an_access() {
    // movs r0, #0; bx lr
    let mut image = Image::from_raw(&[0, 0x20, 0x70, 0x47], 0x10000, "10000 4 T f\n").unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m4").unwrap();
    let check = |body: &str| {
        let source = format!("unsigned f(unsigned x) {{ if (!x) return 0; {body} }}");
        let prog = cverif::c::parse_text("f.c", &source, &cverif::c::Options::for_image(&image)).unwrap();
        let mut r = verify(&prog, &image, &Options::default());
        assert_eq!(r.funcs.len(), 1, "{}", describe(&r));
        r.funcs.pop().unwrap()
    };
    for expr in ["&*p", "&p[0]"] {
        let f = check(&format!("unsigned *p = (unsigned *)(x | 1u); return (unsigned){expr};"));
        assert!(
            matches!(&f.status, Status::Mismatch(m) if m.contains("return value")),
            "{expr}: {:?}",
            f.status
        );
    }

    // The addresses may also overlap. Forming them alone cannot justify
    // assuming a pair of disjoint or identical structure reads.
    let f = check(
        "struct S { unsigned a, b; };
         struct S *p = (struct S *)x, *q = (struct S *)(x + 4 + (x & 8));
         return (unsigned)&*q - (unsigned)&*p == 4;",
    );
    assert!(matches!(f.status, Status::Mismatch(m) if m.contains("return value")));

    // A load used to compute the pointer, index or initializer still
    // requires alignment. Only the x == 0 path has a defined result.
    for body in [
        "unsigned **pp = (unsigned **)0x20001001u; return (unsigned)&**pp;",
        "unsigned *p = (unsigned *)0x20003000u, *i = (unsigned *)0x20001001u; return (unsigned)&p[*i];",
        "unsigned *p = (unsigned *)0x20001001u; return (unsigned[]){*p}[0];",
        "unsigned *p = (unsigned *)0x20001001u; return *&p[0];",
    ] {
        let f = check(body);
        assert_eq!(f.status, Status::Proved, "{body}");
        assert_eq!(f.paths, 1, "{body}");
        assert!(f.undefined_paths > 0, "{body}");
    }
}

/// A pointer stored via memcpy is indexed by one read through the packed
/// stores and based on another. Both reads can overlap those stores (#291).
#[test]
fn packed_byte_readback() {
    // arm-none-eabi-gcc 16.2.1 -mcpu=cortex-m33 -mthumb -Os -ffreestanding.
    // Keep this exact image even where GCC no longer emits byte stores.
    let code = [
        0x2300, 0x71cb, 0x720b, 0x724b, 0x728b, 0x72cb, 0x730b, 0x734b, 0x738b, 0x700b, 0x704b, 0x708b, 0x70cb, 0x2301,
        0x718b, 0x7a03, 0x6842, 0xf842, 0x1023, 0x68c2, 0x3301, 0x7203, 0x8893, 0x8889, 0x440b, 0x8093, 0x7800, 0x4770,
    ];
    let bytes: Vec<_> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    let mut image = Image::from_raw(&bytes, 0x8000, "8000 38 T append\n").unwrap();
    image.profile = cverif::thumb::arch::Profile::from_cpu("cortex-m33").unwrap();
    image.profile.unaligned = true;
    let mut c = cverif::c::Options::for_image(&image);
    c.compiler = Some(cverif::c::target::Compiler::Gcc(16, 2, 1));
    c.command_line = Some(vec!["-fstrict-aliasing".into()]);
    c.hosted = Some(false);
    let mut opts = Options::default();
    opts.jobs = 1;
    opts.aliasing = cverif::c::exec::Aliasing::Standard;
    opts.merge = false;
    opts.joins = false;
    opts.limits.strict_stack = true;
    opts.work_limit = 30_000;
    let check = |source: &str| {
        let prog = cverif::c::parse_text("readback.c", source, &c).unwrap();
        let mut r = verify(&prog, &image, &opts);
        assert_eq!(r.funcs.len(), 1, "{}", describe(&r));
        r.funcs.pop().unwrap()
    };
    let source = include_str!("corpus/align/readback.c");
    let f = check(source);
    assert_eq!(f.status, Status::Proved);
    assert_eq!(f.paths, 1);
    assert_eq!(f.size, 56);
    let f = check(&source.replace("return s->meter", "return s->cursor"));
    assert!(
        matches!(&f.status, Status::Mismatch(m) if m.contains("return value")),
        "{:?}",
        f.status
    );
    // Save the byte before changing the packed word. Only the final memory differs.
    let f = check(&source.replace("return s->meter;", "unsigned v = s->meter; item->serial = 1; return v;"));
    assert!(
        matches!(&f.status, Status::Mismatch(m) if m.contains("memory at return")),
        "{:?}",
        f.status
    );
}
