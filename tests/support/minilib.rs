//! A small C library and libgcc linked into the objects the tests verify.
//!
//! cverif gives a call of a library routine (`memcpy` for a structure copy, `__aeabi_memclr`
//! for a cleared array, `strlen` taken as pure) the routine's meaning only where the call
//! reaches the routine's code in the input, verified against that meaning: in an object file
//! that only refers to the routine, the call is one of an unknown function, which is all an
//! object file says.  A test that verifies an object whose code relies on what such routines
//! do therefore links it, as a firmware's link would, with the routines of `minilib.c` it
//! calls and with libgcc for its core.  The link is partial (`ld -r`): what the object leaves
//! undefined otherwise stays an external call.
#![allow(dead_code)]

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// The routines of `minilib.c`, one unit each.
const ROUTINES: &[&str] = &[
    "memcpy",
    "memmove",
    "memset",
    "memcmp",
    "memchr",
    "strlen",
    "strcpy",
    "strncpy",
    "strcat",
    "strncat",
    "strcmp",
    "strncmp",
    "strchr",
    "strrchr",
    "strnlen",
    "bzero",
    "explicit_bzero",
    "__aeabi_memcpy",
    "__aeabi_memcpy4",
    "__aeabi_memcpy8",
    "__aeabi_memmove",
    "__aeabi_memmove4",
    "__aeabi_memmove8",
    "__aeabi_memset",
    "__aeabi_memset4",
    "__aeabi_memset8",
    "__aeabi_memclr",
    "__aeabi_memclr4",
    "__aeabi_memclr8",
];

fn source() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/minilib.c")
}

/// The options of `flags` that choose the target (`-m...`, `--target=...`).
fn target(flags: &[&str]) -> Vec<String> {
    (flags.iter())
        .filter(|f| f.starts_with("-m") || f.starts_with("--target"))
        .map(|f| f.to_string())
        .collect()
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("{cmd:?}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("{cmd:?}: {}", String::from_utf8_lossy(&out.stderr)))
    }
}

/// The archive of the library built by `cc` for the target of `flags` (built once, kept under
/// the target directory).
fn archive(cc: &str, flags: &[&str]) -> Result<PathBuf, String> {
    static BUILT: Mutex<()> = Mutex::new(());
    let _one = BUILT.lock().unwrap_or_else(|e| e.into_inner());
    let tflags = target(flags);
    let version = Command::new(cc)
        .arg("--version")
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .to_string()
        })
        .map_err(|e| format!("{cc}: {e}"))?;
    let text = std::fs::read(source()).map_err(|e| e.to_string())?;
    let mut h = DefaultHasher::new();
    ("thumb", cc, &tflags, &version, &text, ROUTINES).hash(&mut h);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("minilib")
        .join(format!("{:016x}", h.finish()));
    let lib = dir.join("libmini.a");
    if lib.exists() {
        return Ok(lib);
    }
    let work = dir.join(format!("work-{}", std::process::id()));
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let mut objs = Vec::new();
    for r in ROUTINES {
        let o = work.join(format!("{r}.o"));
        run(Command::new(cc)
            .args(&tflags)
            .arg("-mthumb")
            .args([
                "-std=c11",
                "-Os",
                "-w",
                "-ffreestanding",
                "-fno-builtin",
                "-c",
                &format!("-DF_{r}"),
            ])
            // (GCC would make the loops calls of the routines themselves.)
            .args((!cc.contains("clang")).then_some("-fno-tree-loop-distribute-patterns"))
            .arg(source())
            .arg("-o")
            .arg(&o))?;
        objs.push(o);
    }
    let part = work.join("libmini.a");
    run(Command::new("arm-none-eabi-ar").arg("rcs").arg(&part).args(&objs))?;
    // (No record of the compiler: see `link`.)
    run(Command::new("arm-none-eabi-objcopy")
        .args(["--strip-debug", "--remove-section=.comment"])
        .arg(&part))?;
    // (Another process may have built it meanwhile: the same file either way.)
    std::fs::rename(&part, &lib).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&work);
    Ok(lib)
}

/// The compiler's library `file` (`libgcc.a`) for the core of `flags`,
/// without its debugging information and its record of its compiler (see `link`), kept under
/// the target directory.
fn library(flags: &[&str], file: &str) -> Result<PathBuf, String> {
    static BUILT: Mutex<()> = Mutex::new(());
    let _one = BUILT.lock().unwrap_or_else(|e| e.into_inner());
    let orig = library_of(flags, file)?;
    let mut h = DefaultHasher::new();
    orig.hash(&mut h);
    std::fs::metadata(&orig).map(|m| m.len()).unwrap_or(0).hash(&mut h);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("minilib")
        .join(format!("lib-{:016x}", h.finish()));
    let lib = dir.join(file);
    if lib.exists() {
        return Ok(lib);
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let part = dir.join(format!("{file}-{}.part", std::process::id()));
    run(Command::new("arm-none-eabi-objcopy")
        .args(["--strip-debug", "--remove-section=.comment"])
        .arg(&orig)
        .arg(&part))?;
    std::fs::rename(&part, &lib).map_err(|e| e.to_string())?;
    Ok(lib)
}

/// Where the compiler's library `file` is for the core of `flags`.
fn library_of(flags: &[&str], file: &str) -> Result<PathBuf, String> {
    let gflags: Vec<&str> = (flags.iter())
        .filter(|f| {
            f.starts_with("-mcpu") || f.starts_with("-mfloat-abi") || f.starts_with("-march") || f.starts_with("-mfpu")
        })
        .copied()
        .collect();
    // (Thumb always: the cores cverif knows run nothing else, and without `-mthumb` GCC
    // names its ARM-state multilib.)
    let out = Command::new("arm-none-eabi-gcc")
        .args(&gflags)
        .arg("-mthumb")
        .arg(format!("-print-file-name={file}"))
        .output()
        .map_err(|e| e.to_string())?;
    let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    if out.status.success() && p.is_absolute() && p.exists() {
        Ok(p)
    } else {
        Err(format!("no {file} for {gflags:?}"))
    }
}

/// Link the object `obj`, built by `cc` with `flags`, with the routines of the small library
/// and of libgcc it calls, into the object `out`.  The libraries carry no debugging
/// information and no record of their compiler: what cverif reads of the compiler that built
/// the object (libgcc is GCC's code, whoever built the object) is the object's.
pub fn link(cc: &str, flags: &[&str], obj: &Path, out: &Path) -> Result<(), String> {
    let lib = archive(cc, flags)?;
    let gcc = library(flags, "libgcc.a")?;
    // (`--no-warn-mismatch`: an object built for position independence, `-frwpi`, records
    // that r9 is its static base, which libgcc's routines do not use, and says so.)
    run(Command::new("arm-none-eabi-ld")
        .arg("--no-warn-mismatch")
        .arg("-r")
        .arg("-o")
        .arg(out)
        .arg(obj)
        .arg("--start-group")
        .arg(&lib)
        .arg(&gcc)
        .arg("--end-group"))
}

/// The target options of the relocatable object `obj` (the GCC options of its build
/// attributes: architecture, floating-point ABI and unit), or None if it is not one.
fn target_of(obj: &Path) -> Option<Vec<String>> {
    let out = Command::new("arm-none-eabi-readelf").arg("-A").arg(obj).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let tag = |name: &str| {
        text.lines().find_map(|l| {
            l.trim()
                .strip_prefix(&format!("{name}: "))
                .map(|v| v.trim().to_string())
        })
    };
    let arch = match tag("Tag_CPU_arch")?.as_str() {
        "v6-M" | "v6S-M" => "armv6-m",
        "v7" | "v7-M" => "armv7-m",
        "v7E-M" => "armv7e-m",
        "v8-M.baseline" => "armv8-m.base",
        "v8-M.mainline" => "armv8-m.main",
        "v8.1-M.mainline" => "armv8.1-m.main",
        _ => return None,
    };
    let mut flags = vec![format!("-march={arch}"), "-mthumb".to_string()];
    let fp = tag("Tag_FP_arch");
    let sp_only = tag("Tag_ABI_HardFP_use").is_some_and(|v| v.contains("SP"));
    if let Some(fp) = &fp {
        let fpu = if fp.contains("FPv5") || fp.contains("ARMv8") {
            if sp_only { "fpv5-sp-d16" } else { "fpv5-d16" }
        } else {
            "fpv4-sp-d16"
        };
        let hard = tag("Tag_ABI_VFP_args").is_some_and(|v| v.contains("VFP registers"));
        flags.push(format!("-mfloat-abi={}", if hard { "hard" } else { "softfp" }));
        flags.push(format!("-mfpu={fpu}"));
    } else {
        flags.push("-mfloat-abi=soft".to_string());
    }
    Some(flags)
}

/// The bytes of the ELF file at `path`; a relocatable object is linked first with the
/// routines of the small library and of libgcc it calls (see `link`), built by GCC for the
/// target its build attributes record.
pub fn read(path: &Path) -> Vec<u8> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    // (e_type at offset 16: 1 is a relocatable object.)
    if bytes.len() < 18 || u16::from_le_bytes([bytes[16], bytes[17]]) != 1 {
        return bytes;
    }
    let Some(flags) = target_of(path) else {
        return bytes;
    };
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let out = path.with_extension(format!("{}-{n}.linked.o", std::process::id()));
    let flags: Vec<&str> = flags.iter().map(|s| s.as_str()).collect();
    link("arm-none-eabi-gcc", &flags, path, &out).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let linked = std::fs::read(&out).unwrap();
    let _ = std::fs::remove_file(&out);
    linked
}
