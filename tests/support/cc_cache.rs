//! A cache of compiled objects shared by every test binary and kept across runs.
//!
//! The tests compile the same corpus files with the same flags on every run, thousands of
//! times.  [`output`] runs a compiler or assembler command like [`Command::output`] does, but
//! when the same compile has been done before it copies the object it produced then to the
//! requested output path instead of running the compiler again.
//!
//! What a compile depends on, all of which goes into the key or is checked on a hit:
//! - the tool: its name as given and what `--version` says (asked once per process; a tool
//!   that does not answer is not cached, so a probe for a missing toolchain still fails);
//! - the working directory, the environment variables that steer the compiler, and every
//!   argument except the output path;
//! - the contents of every argument that names a file (the sources);
//! - the contents of every header the compile read: the compiler lists them itself (`-MD -MF`)
//!   when the object is first built, the entry records each path with the hash of its contents,
//!   and a lookup hashes those files again: a header that changed or disappeared is a miss.
//!
//! What is never cached: failed compiles (their output goes back to the caller unchanged), any
//! command that is not a plain `-c` compile or an `as` run with one `-o <file>`, commands with
//! options that write other files or read files the dependency list would not name (`-save-temps`,
//! `-M*`, `@file`, `-specs`, ...), and compiles whose sources or headers contain the assembler
//! directives `.include` or `.incbin` (the compiler's dependency list does not name the files
//! those read).  Links are never cached.
//!
//! Each entry carries a 128-bit checksum of its whole contents and is written under a unique
//! temporary name then renamed into place, so parallel tests and test binaries never read a
//! half-written entry, and a truncated or damaged one is treated as a miss.
//!
//! The cache lives in `$CARGO_TARGET_TMPDIR/cc-cache` (`cargo clean` empties it);
//! `CVERIF_TEST_CC_CACHE=0` turns it off.
#![allow(dead_code)]

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// Version of the entry format and of the key; bump when either changes.
const MAGIC: &[u8; 8] = b"cvcc-v1\n";

/// Environment variables that change what a compiler reads or writes.
/// (Not `PATH`: the tool is identified by what it says it is.)
const ENV: &[&str] = &[
    "CPATH",
    "C_INCLUDE_PATH",
    "CPLUS_INCLUDE_PATH",
    "OBJC_INCLUDE_PATH",
    "GCC_EXEC_PREFIX",
    "COMPILER_PATH",
    "LIBRARY_PATH",
    "SOURCE_DATE_EPOCH",
    "DEPENDENCIES_OUTPUT",
    "SUNPRO_DEPENDENCIES",
    "GCC_COMPARE_DEBUG",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "LC_MESSAGES",
    "CCC_OVERRIDE_OPTIONS",
];

/// Options that make a compile write files other than its output, read files that its
/// dependency list does not name, or depend on state outside the command: not cached.
const UNCACHEABLE: &[&str] = &[
    "-M",
    "--MD",
    "-save-temps",
    "--save-temps",
    "-fstack-usage",
    "-fdump",
    "-fcallgraph-info",
    "-fprofile",
    "-fauto-profile",
    "-fcreate-profile",
    "-gsplit-dwarf",
    "-specs",
    "--specs",
    "-Wa,-a",
    "-Wa,--MD",
    "-Xassembler",
    "-fplugin",
    "-B",
    "-ftime-trace",
    "-fcrash-diagnostics",
    "-fmodule",
    "-fsanitize-blacklist",
    "-fsanitize-ignorelist",
    "-fprofile-list",
    "-fxray",
    "--output",
];

/// FNV-1a, 128 bits.
#[derive(Clone, Copy)]
struct Fnv(u128);

impl Fnv {
    fn new() -> Self {
        Fnv(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d)
    }
    fn bytes(&mut self, data: &[u8]) {
        const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
        for &b in data {
            self.0 ^= u128::from(b);
            self.0 = self.0.wrapping_mul(PRIME);
        }
    }
    /// A length-prefixed field, so that concatenations cannot collide.
    fn field(&mut self, data: &[u8]) {
        self.bytes(&(data.len() as u64).to_le_bytes());
        self.bytes(data);
    }
    fn finish(self) -> u128 {
        self.0
    }
}

fn hash(data: &[u8]) -> u128 {
    let mut h = Fnv::new();
    h.bytes(data);
    h.finish()
}

fn os(s: &OsStr) -> &[u8] {
    s.as_encoded_bytes()
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("CVERIF_TEST_CC_CACHE").is_none_or(|v| v != "0"))
}

fn dir() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("cc-cache")
}

/// A unique name for a temporary file of this process.
fn unique(stem: &str) -> PathBuf {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let n = SERIAL.fetch_add(1, Ordering::Relaxed);
    dir().join(format!("{stem}.{}.{n}.tmp", std::process::id()))
}

/// The tool's identity: its name and what `--version` says.  None when it does not run.
fn identity(program: &OsStr) -> Option<u128> {
    static SEEN: Mutex<Option<HashMap<OsString, Option<u128>>>> = Mutex::new(None);
    if let Some(&known) = SEEN.lock().unwrap().get_or_insert_with(HashMap::new).get(program) {
        return known;
    }
    let id = Command::new(program).arg("--version").output().ok().and_then(|o| {
        o.status.success().then(|| {
            let mut h = Fnv::new();
            h.field(os(program));
            h.field(&o.stdout);
            h.field(&o.stderr);
            h.finish()
        })
    });
    SEEN.lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(program.to_owned(), id);
    id
}

/// Directives through which assembly reads files that no dependency list names.
fn reads_unlisted_files(data: &[u8]) -> bool {
    [&b".include"[..], b".incbin"]
        .iter()
        .any(|d| data.windows(d.len()).any(|w| w == *d))
}

#[derive(PartialEq)]
enum Tool {
    /// gcc or clang running `-c`.
    Compiler,
    /// GNU as.
    Assembler,
}

/// A compile the cache can serve.
struct Plan {
    key: u128,
    cwd: PathBuf,
    /// The output, resolved against `cwd`.
    out: PathBuf,
    /// Ask the compiler for the headers it reads (not for assembly sources, which have none).
    deps: bool,
}

fn plan(cmd: &Command) -> Option<Plan> {
    let program = cmd.get_program();
    let name = Path::new(program).file_name()?.to_str()?;
    let tool = if name.ends_with("gcc") || name.starts_with("clang") || name == "cc" {
        Tool::Compiler
    } else if name == "as" || name.ends_with("-as") {
        Tool::Assembler
    } else {
        return None;
    };
    let args: Vec<&OsStr> = cmd.get_args().collect();
    if tool == Tool::Compiler && !args.iter().any(|a| *a == "-c") {
        return None;
    }
    let mut out = None;
    for (i, a) in args.iter().enumerate() {
        let b = os(a);
        if out == Some(i) {
            continue;
        }
        if *a == "-o" {
            if out.is_some() || i + 1 == args.len() || args[i + 1] == "-" {
                return None;
            }
            out = Some(i + 1);
            continue;
        }
        // Standard input, a response file, `-o<file>`, or an option the cache cannot follow.
        if *a == "-"
            || b.starts_with(b"@")
            || b.starts_with(b"-o")
            || UNCACHEABLE.iter().any(|p| b.starts_with(p.as_bytes()))
        {
            return None;
        }
    }
    let out = out?;
    let cwd = match cmd.get_current_dir() {
        Some(d) => d.to_path_buf(),
        None => std::env::current_dir().ok()?,
    };
    let id = identity(program)?;

    let mut h = Fnv::new();
    h.field(MAGIC);
    h.field(&id.to_le_bytes());
    h.field(os(cwd.as_os_str()));
    let mut env: Vec<(OsString, Option<OsString>)> =
        ENV.iter().map(|v| (OsString::from(v), std::env::var_os(v))).collect();
    for (k, v) in cmd.get_envs() {
        env.retain(|(e, _)| e != k);
        env.push((k.to_owned(), v.map(OsStr::to_owned)));
    }
    env.sort();
    for (k, v) in &env {
        h.field(os(k));
        match v {
            Some(v) => h.field(os(v)),
            None => h.field(b"\xff(unset)"),
        }
    }
    let mut asm = tool == Tool::Assembler;
    h.field(&(args.len() as u64).to_le_bytes());
    for (i, a) in args.iter().enumerate() {
        if i == out {
            h.field(b"\xff(output)");
            continue;
        }
        h.field(os(a));
        if i > 0 && args[i - 1] == "-x" && os(a).starts_with(b"assembler") && *a != "assembler-with-cpp" {
            asm = true;
        }
        let path = cwd.join(a);
        if path.is_file() {
            let data = std::fs::read(&path).ok()?;
            if reads_unlisted_files(&data) {
                return None;
            }
            if path.extension().is_some_and(|e| e == "s") {
                asm = true;
            }
            h.field(&hash(&data).to_le_bytes());
        }
    }
    Some(Plan {
        key: h.finish(),
        out: cwd.join(args[out]),
        cwd,
        deps: tool == Tool::Compiler && !asm,
    })
}

/// A cached compile.
struct Entry {
    /// Every file the compile read, with the hash of its contents.
    deps: Vec<(PathBuf, u128)>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    object: Vec<u8>,
}

fn put(buf: &mut Vec<u8>, data: &[u8]) {
    buf.extend_from_slice(&(data.len() as u64).to_le_bytes());
    buf.extend_from_slice(data);
}

impl Entry {
    fn encode(&self) -> Vec<u8> {
        let mut buf = MAGIC.to_vec();
        buf.extend_from_slice(&(self.deps.len() as u64).to_le_bytes());
        for (p, h) in &self.deps {
            put(&mut buf, os(p.as_os_str()));
            buf.extend_from_slice(&h.to_le_bytes());
        }
        put(&mut buf, &self.stdout);
        put(&mut buf, &self.stderr);
        put(&mut buf, &self.object);
        let sum = hash(&buf);
        buf.extend_from_slice(&sum.to_le_bytes());
        buf
    }

    /// None when the entry is truncated, damaged or of another format.
    #[cfg(unix)]
    fn decode(buf: &[u8]) -> Option<Entry> {
        use std::os::unix::ffi::OsStrExt;
        let (body, sum) = buf.split_at_checked(buf.len().checked_sub(16)?)?;
        if hash(body).to_le_bytes() != sum || !body.starts_with(MAGIC) {
            return None;
        }
        let mut rest = &body[MAGIC.len()..];
        fn take<'a>(rest: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
            let (a, b) = rest.split_at_checked(n)?;
            *rest = b;
            Some(a)
        }
        fn len(rest: &mut &[u8]) -> Option<usize> {
            usize::try_from(u64::from_le_bytes(take(rest, 8)?.try_into().ok()?)).ok()
        }
        fn field<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
            let n = len(rest)?;
            take(rest, n)
        }
        let n = len(&mut rest)?;
        let mut deps = Vec::new();
        for _ in 0..n {
            let p = PathBuf::from(OsStr::from_bytes(field(&mut rest)?));
            let h = u128::from_le_bytes(take(&mut rest, 16)?.try_into().ok()?);
            deps.push((p, h));
        }
        let stdout = field(&mut rest)?.to_vec();
        let stderr = field(&mut rest)?.to_vec();
        let object = field(&mut rest)?.to_vec();
        rest.is_empty().then_some(Entry {
            deps,
            stdout,
            stderr,
            object,
        })
    }

    /// Are the files the compile read still what they were?
    fn current(&self) -> bool {
        self.deps
            .iter()
            .all(|(p, h)| std::fs::read(p).is_ok_and(|d| hash(&d) == *h))
    }
}

/// The paths a make-style dependency file names (after the first `target:`).
fn parse_depfile(text: &str, cwd: &Path) -> Option<Vec<PathBuf>> {
    let text = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let rule = lines.next()?;
    // gcc without -MP and clang write a single rule.
    if lines.next().is_some() {
        return None;
    }
    let colon = rule.find(": ").or_else(|| rule.strip_suffix(':').map(|r| r.len()))?;
    let mut paths = Vec::new();
    let mut cur = String::new();
    let mut chars = rule[colon + 1..].chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if matches!(chars.peek(), Some(' ' | '#' | '\\')) => cur.push(chars.next().unwrap()),
            '$' if chars.peek() == Some(&'$') => {
                chars.next();
                cur.push('$');
            }
            c if c.is_whitespace() => {
                if !cur.is_empty() {
                    paths.push(cwd.join(std::mem::take(&mut cur)));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        paths.push(cwd.join(cur));
    }
    Some(paths)
}

#[cfg(unix)]
fn success() -> std::process::ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    std::process::ExitStatus::from_raw(0)
}

/// Write `data` to `path` through a temporary file in the same directory.
fn write_atomically(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = unique("entry");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Write a cached object to the output path through a temporary file next to it, so that a
/// reader never sees half of it.
fn place(out: &Path, object: &[u8]) -> io::Result<()> {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let n = SERIAL.fetch_add(1, Ordering::Relaxed);
    let mut tmp = out.as_os_str().to_owned();
    tmp.push(format!(".cc-cache.{}.{n}", std::process::id()));
    std::fs::write(&tmp, object)?;
    std::fs::rename(&tmp, out).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// [`Command::output`] for a compile, served from the cache when the same compile was done
/// before.  Commands the cache cannot serve (see the module comment) just run.
#[cfg(unix)]
pub fn output(cmd: &mut Command) -> io::Result<Output> {
    record_options(cmd);
    if !enabled() {
        return cmd.output();
    }
    let Some(plan) = plan(cmd) else {
        return cmd.output();
    };
    let dir = dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("{:032x}", plan.key));
    if let Some(e) = std::fs::read(&path).ok().and_then(|b| Entry::decode(&b))
        && e.current()
        && place(&plan.out, &e.object).is_ok()
    {
        HITS.fetch_add(1, Ordering::Relaxed);
        return Ok(Output {
            status: success(),
            stdout: e.stdout,
            stderr: e.stderr,
        });
    }
    let depfile = plan.deps.then(|| unique("dep"));
    if let Some(d) = &depfile {
        cmd.arg("-MD").arg("-MF").arg(d);
    }
    let out = cmd.output()?;
    let deps = match &depfile {
        Some(d) => {
            let text = std::fs::read_to_string(d).ok();
            let _ = std::fs::remove_file(d);
            text.and_then(|t| parse_depfile(&t, &plan.cwd))
        }
        None => Some(Vec::new()),
    };
    if out.status.success()
        && let Some(deps) = deps
        && let Ok(object) = std::fs::read(&plan.out)
    {
        let mut hashed = Vec::new();
        for p in deps {
            match std::fs::read(&p) {
                Ok(d) if !reads_unlisted_files(&d) => hashed.push((p, hash(&d))),
                _ => return Ok(out),
            }
        }
        let e = Entry {
            deps: hashed,
            stdout: out.stdout.clone(),
            stderr: out.stderr.clone(),
            object,
        };
        let _ = write_atomically(&path, &e.encode());
    }
    Ok(out)
}

/// How many compiles this process served from the cache.
static HITS: AtomicU64 = AtomicU64::new(0);

pub fn hits() -> u64 {
    HITS.load(Ordering::Relaxed)
}

/// Where the entry for `cmd` is, or would be; None when the cache would not serve it.
pub fn entry(cmd: &Command) -> Option<PathBuf> {
    plan(cmd).map(|p| dir().join(format!("{:032x}", p.key)))
}

#[cfg(not(unix))]
pub fn output(cmd: &mut Command) -> io::Result<Output> {
    record_options(cmd);
    cmd.output()
}

/// A compile of C with GCC or clang that says nothing of debug information (no `-g...`
/// option) is made with its options recorded in it (see `records`): the tests verify images
/// that carry the facts of their build, as a real build that records them does.  A test of
/// a build that records nothing says so with `-g0`.
fn record_options(cmd: &mut Command) {
    let prog = cmd.get_program().to_string_lossy().to_string();
    let base = Path::new(&prog)
        .file_name()
        .map(|b| b.to_string_lossy().to_string())
        .unwrap_or_default();
    if !(base.contains("gcc") || base.contains("clang")) {
        return;
    }
    let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().to_string()).collect();
    if !args.iter().any(|a| a == "-c")
        || args.iter().any(|a| a.starts_with("-g"))
        || !args.iter().any(|a| a.ends_with(".c") || a == "-xc" || a == "c")
    {
        return;
    }
    cmd.args(records(&base));
}

/// The options that make a C compiler record its own options in the debug information
/// (`-g`; clang only with `-grecord-command-line`): what they mean (signed overflow,
/// strict aliasing, contraction) is then known to cverif rather than verified both ways,
/// as for a real build that records them.
pub fn records(cc: &str) -> &'static [&'static str] {
    if cc.contains("clang") {
        &["-g", "-grecord-command-line"]
    } else {
        &["-g"]
    }
}
