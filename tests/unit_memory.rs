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
