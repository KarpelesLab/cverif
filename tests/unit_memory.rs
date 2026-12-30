//! The memory a run needs per translation unit (issue #199).
//!
//! The units of a firmware image include the same device headers: thousands of register
//! types, their masks, and inline functions to access them.  cverif held every unit's
//! preprocessed tokens for the whole run, and again for each reading of the unit under an
//! answer only the compiler knows (CMSIS asks some: `__ARM_FEATURE_LDREX`), so the memory of
//! a run grew by hundreds of megabytes a unit before any function was verified.  The tokens
//! are now held once where units and readings have the same ones (`c::lex::Toks`).
//!
//! Here: 40 units that include one header of 600 registers, with three questions of that
//! kind (eight readings of each unit).  The run took 2.9 GB before, and takes 0.3 GB.
#![cfg(target_os = "linux")]

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

const UNITS: usize = 40;
const REGISTERS: usize = 600;

/// A device header in the manner of the vendors' ones.
fn header() -> String {
    let mut h = String::from("#ifndef DEVICE_H\n#define DEVICE_H\n#include <stdint.h>\n");
    for t in [1, 2, 4] {
        let _ = writeln!(
            h,
            "#if __ARM_FEATURE_LDREX >= {t}\n\
             static inline uint32_t ldrex{t}(volatile uint32_t *p) {{\n\
             \x20   uint32_t r;\n\
             \x20   __asm volatile(\"ldrex %0, %1\" : \"=r\"(r) : \"Q\"(*p));\n\
             \x20   return r;\n\
             }}\n\
             #endif"
        );
    }
    for i in 0..REGISTERS {
        let _ = writeln!(
            h,
            "typedef union {{\n\
             \x20   struct {{ uint32_t EN : 1; uint32_t MODE : 3; uint32_t : 4; uint32_t DIV : 8; uint32_t : 16; }} bit;\n\
             \x20   uint32_t reg;\n\
             }} DEV_R{i}_Type;\n\
             #define DEV_R{i}_EN_Pos 0\n\
             #define DEV_R{i}_EN (0x1u << DEV_R{i}_EN_Pos)\n\
             #define DEV_R{i}_DIV_Pos 8\n\
             #define DEV_R{i}_DIV(v) ((0xffu & (v)) << DEV_R{i}_DIV_Pos)\n\
             static inline void dev_set_R{i}_DIV(volatile DEV_R{i}_Type *r, uint32_t v) {{\n\
             \x20   r->reg = (r->reg & ~DEV_R{i}_DIV(0xff)) | DEV_R{i}_DIV(v) | DEV_R{i}_EN;\n\
             }}"
        );
    }
    h.push_str("#endif\n");
    h
}

/// The units, built and linked into one object: (the object, the sources), or None (the
/// test skips) without the GNU ARM tools.
fn build(dir: &Path) -> Option<(PathBuf, Vec<PathBuf>)> {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("device.h"), header()).unwrap();
    let mut sources = Vec::new();
    let mut objects = Vec::new();
    for u in 0..UNITS {
        let source = dir.join(format!("u{u:02}.c"));
        std::fs::write(
            &source,
            format!(
                "#include \"device.h\"\n\
                 uint32_t f{u}(volatile DEV_R{u}_Type *r, uint32_t v) {{\n\
                 \x20   dev_set_R{u}_DIV(r, v);\n\
                 \x20   return r->reg + {u};\n\
                 }}\n"
            ),
        )
        .unwrap();
        let object = source.with_extension("o");
        let out = toolchain::compile_or_skip(
            Command::new("arm-none-eabi-gcc")
                .args(["-mcpu=cortex-m3", "-mthumb", "-Os", "-ffreestanding", "-c"])
                .arg(&source)
                .arg("-o")
                .arg(&object),
            "arm-none-eabi-gcc",
        )?;
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        sources.push(source);
        objects.push(object);
    }
    let all = dir.join("all.o");
    let out = toolchain::run_or_skip(
        Command::new("arm-none-eabi-ld")
            .arg("-r")
            .args(&objects)
            .arg("-o")
            .arg(&all),
        "arm-none-eabi-ld",
    )?;
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some((all, sources))
}

/// The run fits in half of what it took before the tokens were shared (a limit on the
/// data segment of 1.5 GB, of which the threads' stacks and the allocator's arenas take
/// their part), and proves every function.
#[test]
fn many_units_with_one_device_header_fit_in_memory() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("unit_memory-{}", std::process::id()));
    let Some((object, sources)) = build(&dir) else {
        eprintln!("skipping: no GNU ARM tools");
        return;
    };
    let o = Command::new("sh")
        .arg("-c")
        .arg("ulimit -d 1500000 && exec \"$@\"")
        .arg("sh")
        .arg(env!("CARGO_BIN_EXE_cverif"))
        .arg(&object)
        .args(&sources)
        .args(["-j", "2"])
        .output()
        .expect("run sh");
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert_eq!(o.status.code(), Some(0), "{out}\n{err}");
    assert!(
        out.contains(&format!(
            "{UNITS} proved, 0 bounded, 0 mismatched, 0 inconclusive, 0 unsupported"
        )),
        "{out}\n{err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The most resident memory a process had so far (bytes), as the kernel keeps it.
fn high_water(pid: u32) -> Option<u64> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix("VmHWM:"))?;
    Some(line.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
}

/// Run the executable on the units with `args`: (exit code, standard output, standard
/// error, the most resident memory it had).
fn measured(object: &Path, sources: &[PathBuf], args: &[&str]) -> (Option<i32>, String, String, u64) {
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(object)
        .args(sources)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run cverif");
    let (mut stdout, mut stderr) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let read_out = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut text);
        text
    });
    let read_err = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stderr, &mut text);
        text
    });
    let mut peak = 0;
    let status = loop {
        peak = peak.max(high_water(child.id()).unwrap_or(0));
        if let Some(status) = child.try_wait().expect("wait for cverif") {
            break status;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    (status.code(), read_out.join().unwrap(), read_err.join().unwrap(), peak)
}

/// Under a limit on the run's memory (`--memory-limit`, issue #191) below what the threads
/// that read the units take together (300 MB with eight of them), fewer units are read at
/// once: the first alone, then as many as fit by what one took.  The reading of the
/// sources cannot be given up, so this is all that keeps such a run under its limit.  Here
/// the bytes allocated stay at what one thread needs (125 MB), and the resident memory of
/// the process, which also has what the allocator keeps, at the limit of 200 MB or about
/// (a margin of 40 MB is allowed).  Every function is proved as without the limit: the
/// program read takes more than the mark at which functions are held back, which makes
/// their verification slower, and gives none up.
#[test]
fn many_units_are_read_under_a_memory_limit() {
    const MB: u64 = 1 << 20;
    const LIMIT: u64 = 200;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("unit_memory-limit-{}", std::process::id()));
    let Some((object, sources)) = build(&dir) else {
        eprintln!("skipping: no GNU ARM tools");
        return;
    };
    let proved = format!("{UNITS} proved, 0 bounded, 0 mismatched, 0 inconclusive, 0 unsupported");
    let (code, out, err, free) = measured(&object, &sources, &["-j", "2", "--memory-limit", "0"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(out.contains(&proved), "{out}\n{err}");
    let limit = format!("{LIMIT}M");
    let (code, out, err, peak) = measured(&object, &sources, &["-j", "2", "--memory-limit", &limit]);
    eprintln!("without a limit {} MB, under {LIMIT} MB: {} MB", free / MB, peak / MB);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(out.contains(&proved), "{out}\n{err}");
    assert!(!err.contains("warning: out of memory"), "{err}");
    assert!(
        peak <= (LIMIT + 40) * MB,
        "limit {LIMIT} MB, peak {} MB\n{err}",
        peak / MB
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// One compiler query changes a large body and hundreds of small static
/// functions. Planning used to copy the text for each static and for each
/// caller of the large body (over 500 MiB here). The selected caller must
/// still be checked against both readings.
#[test]
fn callers_share_the_text_of_an_alternative_reading() {
    let mut text = format!(
        "static unsigned leaf(unsigned x) {{\n\
         #if __has_builtin(__builtin_test_widget)\n\
         return x + \"{}\"[0];\n\
         #else\nreturn x;\n#endif\n}}\n",
        "a".repeat(128 << 10)
    );
    for i in 0..512 {
        writeln!(text, "unsigned paint{i}(unsigned x) {{ return leaf(x); }}").unwrap();
    }
    text.push_str("#if __has_builtin(__builtin_test_widget)\n#define WIDTH 2\n#else\n#define WIDTH 3\n#endif\n");
    for i in 0..512 {
        writeln!(text, "static unsigned width{i}(unsigned x) {{ return x + WIDTH; }}").unwrap();
    }
    check_alternative("callers", &text);
}

/// The changed declaration is part of each function's own signature.
/// Copying its token text per function would take over 250 MiB.
#[test]
fn functions_share_changed_initializers() {
    let mut text = format!(
        "#if __has_builtin(__builtin_test_widget)\nconst char data[] = \"{}\";\n\
         #else\nconst char data[] = \"xyz\";\n#endif\n",
        "a".repeat(128 << 10)
    );
    for i in 0..512 {
        writeln!(text, "unsigned paint{i}(unsigned x) {{ return x + sizeof(data); }}").unwrap();
    }
    check_alternative("initializer", &text);
}

/// An enum is one declaration with many names. Repeating the full text
/// under each name would consume over 180 MiB for this one reading.
#[test]
fn enumerators_share_the_changed_declaration() {
    let mut text =
        String::from("enum code {\n#if __has_builtin(__builtin_test_widget)\nstart = 1,\n#else\nstart = 0,\n#endif\n");
    for i in 0..4096 {
        writeln!(text, "value_{i},").unwrap();
    }
    text.push_str("};\nunsigned paint1(unsigned x) { return x + value_0; }\n");
    check_alternative("enumerators", &text);
}

fn check_alternative(case: &str, text: &str) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("reading-{case}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("paint.c");
    std::fs::write(&source, text).unwrap();
    let object = source.with_extension("o");
    let Some(compiled) = toolchain::compile_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m3", "-mthumb", "-Os", "-ffreestanding", "-c"])
            .arg(&source)
            .arg("-o")
            .arg(&object),
        "arm-none-eabi-gcc",
    ) else {
        eprintln!("skipping: no GNU ARM tools");
        return;
    };
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let (code, out, err, peak) = measured(&object, &[source], &["--only", "paint1", "-j", "2"]);
    assert_eq!(code, Some(0), "{out}\n{err}");
    assert!(
        out.contains("INCONCLUSIVE paint1") && out.contains("__builtin_test_widget"),
        "{out}\n{err}"
    );
    assert!(peak < 128 << 20, "peak {} MiB\n{err}", peak >> 20);
    let _ = std::fs::remove_dir_all(dir);
}
