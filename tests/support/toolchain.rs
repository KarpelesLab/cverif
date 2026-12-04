//! Telling "this toolchain is not here" from "this compile is broken".
//!
//! The end-to-end tests build C with cross compilers that are not installed everywhere (CI's
//! macOS and Windows runners have no `arm-none-eabi-gcc`; a clang may lack the ARM backend), so
//! they skip what cannot be built.  A skip must never hide a broken test, though: a corpus file
//! that stopped compiling (a missing `#include`, a flag a new compiler rejects) once turned a
//! test binary into one that verified nothing and still passed.
//!
//! So a compile goes through [`compile_or_skip`] (or [`run_or_skip`] for links and other
//! tools), which skips only when the toolchain itself cannot do the job:
//! - the tool does not run (`--version` fails): not installed;
//! - for a C compiler, a trivial C file does not compile with the same target options (the
//!   options of the command that select the target, code generation and language, without its
//!   sources, outputs, include paths and macros): the compiler does not support this
//!   configuration, and the skip line names its version and the first error.
//!
//! Each probe runs once per process.  When the toolchain passes both checks and the compile
//! still fails, the test panics with the command and the compiler's diagnostics.
#![allow(dead_code)]

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::{Command, Output};
use std::sync::Mutex;

/// The first line `program --version` prints, or None when the tool does not run.
pub fn version(program: &OsStr) -> Option<String> {
    static SEEN: Mutex<Option<HashMap<OsString, Option<String>>>> = Mutex::new(None);
    if let Some(known) = SEEN.lock().unwrap().get_or_insert_with(HashMap::new).get(program) {
        return known.clone();
    }
    let v = Command::new(program).arg("--version").output().ok().and_then(|o| {
        o.status.success().then(|| {
            let text = String::from_utf8_lossy(&o.stdout);
            text.lines().next().unwrap_or("").trim().to_string()
        })
    });
    SEEN.lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(program.to_owned(), v.clone());
    v
}

/// Whether `program` runs at all.
pub fn installed(program: &str) -> bool {
    version(OsStr::new(program)).is_some()
}

/// Whether `program` is a C compiler driver (probed with a trivial compile), rather than an
/// assembler, a linker or a binary utility (probed with `--version` only).
fn is_compiler(program: &OsStr) -> bool {
    let name = Path::new(program)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.ends_with("gcc") || name.ends_with("cc") || name.contains("clang")
}

/// Options that take the next argument as their value and do not select the target.
const WITH_VALUE: &[&str] = &[
    "-o",
    "-I",
    "-D",
    "-U",
    "-include",
    "-imacros",
    "-isystem",
    "-idirafter",
    "-iquote",
    "-MF",
    "-MT",
    "-MQ",
    "-x",
    "-T",
    "-L",
    "-l",
    "-Xlinker",
    "-Xassembler",
];

/// The options of `args` that a probe compile keeps: what selects the target, code generation
/// and language; not sources, outputs, include paths, macros, dependency files, link options.
fn target_options(args: &[OsString]) -> Vec<OsString> {
    let mut kept = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let s = a.to_string_lossy();
        if WITH_VALUE.contains(&s.as_ref()) {
            it.next();
            continue;
        }
        let dropped = !s.starts_with('-')
            || ["-c", "-S", "-E", "-MD", "-MMD", "-nostdlib", "-nostartfiles", "-static"].contains(&s.as_ref())
            || ["-I", "-D", "-U", "-o", "-L", "-l", "-Wl,", "-Wa,", "-T", "-M", "-x"]
                .iter()
                .any(|p| s.starts_with(p));
        if !dropped {
            kept.push(a.clone());
        }
    }
    kept
}

/// Why `program` with `args` cannot be expected to work here, or None when it can: the tool
/// does not run, or (a C compiler) it does not compile a trivial file with the same target
/// options.  Cached per tool and options.
pub fn unsupported(program: &OsStr, args: &[OsString]) -> Option<String> {
    let Some(version) = version(program) else {
        return Some(format!("{} is not installed", program.to_string_lossy()));
    };
    if !is_compiler(program) {
        return None;
    }
    let opts = target_options(args);
    let key: Vec<OsString> = std::iter::once(program.to_owned())
        .chain(opts.iter().cloned())
        .collect();
    static SEEN: Mutex<Option<HashMap<Vec<OsString>, Option<String>>>> = Mutex::new(None);
    if let Some(known) = SEEN.lock().unwrap().get_or_insert_with(HashMap::new).get(&key) {
        return known.clone();
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("toolchain-probe");
    std::fs::create_dir_all(&dir).unwrap();
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stem = dir.join(format!("probe-{}-{n}", std::process::id()));
    let src = stem.with_extension("c");
    let obj = stem.with_extension("o");
    std::fs::write(
        &src,
        "#include <stdint.h>\nint32_t cverif_probe(int32_t x) { return x + 1; }\n",
    )
    .unwrap();
    let out = Command::new(program)
        .args(&opts)
        .args(["-ffreestanding", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .output();
    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_file(&obj);
    let why = match out {
        Ok(o) if o.status.success() => None,
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            let first = err
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .to_string();
            Some(format!(
                "{} ({version}) cannot build for {}: {first}",
                program.to_string_lossy(),
                show(&opts)
            ))
        }
        Err(e) => Some(format!("{} ({version}) does not run: {e}", program.to_string_lossy())),
    };
    SEEN.lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(key, why.clone());
    why
}

fn show(args: &[OsString]) -> String {
    args.iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ")
}

fn describe(cmd: &Command) -> String {
    let args: Vec<OsString> = cmd.get_args().map(|a| a.to_owned()).collect();
    format!("{} {}", cmd.get_program().to_string_lossy(), show(&args))
}

/// Why the toolchain of `cmd` cannot run it here (see [`unsupported`]), or None.
pub fn unsupported_cmd(cmd: &Command) -> Option<String> {
    let args: Vec<OsString> = cmd.get_args().map(|a| a.to_owned()).collect();
    unsupported(cmd.get_program(), &args)
}

/// Whether the toolchain of `cmd` can be expected to run it; prints a `skipping` line naming
/// `what` and the reason when not.
pub fn usable(cmd: &Command, what: &str) -> bool {
    match unsupported_cmd(cmd) {
        Some(why) => {
            static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
            let line = format!("skipping {what}: {why}");
            let mut said = SAID.lock().unwrap();
            if !said.contains(&line) {
                eprintln!("{line}");
                said.push(line);
            }
            false
        }
        None => true,
    }
}

/// Whether `cc` with `flags` can build C here; prints a `skipping` line naming `what` when not.
pub fn available(cc: &str, flags: &[&str], what: &str) -> bool {
    let mut cmd = Command::new(cc);
    cmd.args(flags);
    usable(&cmd, what)
}

/// Runs `cmd` (through the object cache) and returns its output when it succeeds.  None, after
/// a `skipping` line, when the toolchain is absent or cannot build for the configuration;
/// panics with the command and its diagnostics when the toolchain can and the command failed.
pub fn run_or_skip(cmd: &mut Command, what: &str) -> Option<Output> {
    if !usable(cmd, what) {
        return None;
    }
    let out = crate::cc_cache::output(cmd).unwrap_or_else(|e| panic!("{what}: {}: {e}", describe(cmd)));
    if !out.status.success() {
        panic!(
            "{what}: the toolchain is installed and builds for this configuration, but this failed:\n  {}\n{}{}",
            describe(cmd),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Some(out)
}

/// [`run_or_skip`] for a compile.
pub fn compile_or_skip(cmd: &mut Command, what: &str) -> Option<Output> {
    run_or_skip(cmd, what)
}

/// Runs `cmd` (through the object cache) when the toolchain can: Ok(output) on success,
/// Err(diagnostics) when it ran and failed, and None (after a `skipping` line) when the
/// toolchain is absent or cannot build for the configuration.  For tests where a failure is
/// an outcome to check, not a broken test.
pub fn try_run(cmd: &mut Command, what: &str) -> Option<Result<Output, String>> {
    if !usable(cmd, what) {
        return None;
    }
    let out = crate::cc_cache::output(cmd).unwrap_or_else(|e| panic!("{what}: {}: {e}", describe(cmd)));
    Some(if out.status.success() {
        Ok(out)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    })
}
