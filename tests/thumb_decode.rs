//! Cross-checks the Thumb-2 decoder against `arm-none-eabi-objdump`.
//!
//! C programs and a hand-written assembly file are built with the real toolchain at several
//! optimisation levels and for several CPUs; every instruction objdump prints is decoded with
//! `cverif::thumb::decode::decode` and the `Display` text is compared with objdump's (after
//! normalising objdump's syntax). The tests pass silently when the toolchain is not installed.
//!
//! Set `THUMB_DECODE_VERBOSE=1` to print statistics (use `--nocapture`).

#[path = "support/cc_cache.rs"]
mod cc_cache;

use cverif::thumb::decode::{Cond, Op, decode};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const GCC: &str = "arm-none-eabi-gcc";
const OBJDUMP: &str = "arm-none-eabi-objdump";

fn have_toolchain() -> bool {
    let ok = |tool: &str| {
        Command::new(tool)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    };
    ok(GCC) && ok(OBJDUMP)
}

fn tmpdir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn verbose() -> bool {
    std::env::var_os("THUMB_DECODE_VERBOSE").is_some()
}

// ---------------------------------------------------------------------------------------------
// objdump parsing and normalisation

struct Line {
    addr: u32,
    bytes: Vec<u8>,
    mnem: String,
    ops: String,
}

/// Parse `objdump -d` output; returns instruction lines only (data directives are skipped).
fn parse_objdump(text: &str) -> Vec<Line> {
    let mut out = Vec::new();
    for l in text.lines() {
        let mut parts = l.split('\t');
        let Some(addr) = parts.next() else { continue };
        let Some(addr) = addr.trim().strip_suffix(':') else {
            continue;
        };
        let Ok(addr) = u32::from_str_radix(addr, 16) else {
            continue;
        };
        let Some(raw) = parts.next() else { continue };
        let Some(mnem) = parts.next() else { continue };
        let ops = parts.collect::<Vec<_>>().join(" ");
        let mut bytes = Vec::new();
        let mut ok = true;
        for g in raw.split_whitespace() {
            match (g.len(), u16::from_str_radix(g, 16)) {
                (4, Ok(hw)) => bytes.extend_from_slice(&hw.to_le_bytes()),
                _ => ok = false,
            }
        }
        if !ok || bytes.is_empty() || bytes.len() > 4 || mnem.starts_with('.') {
            continue;
        }
        let mnem = if mnem.trim().is_empty() {
            "<undefined>"
        } else {
            mnem.trim()
        };
        out.push(Line {
            addr,
            bytes,
            mnem: mnem.to_string(),
            ops: ops.trim().to_string(),
        });
    }
    out
}

fn cond_names(c: Cond) -> &'static [&'static str] {
    match c {
        Cond::Eq => &["eq"],
        Cond::Ne => &["ne"],
        Cond::Cs => &["cs", "hs"],
        Cond::Cc => &["cc", "lo"],
        Cond::Mi => &["mi"],
        Cond::Pl => &["pl"],
        Cond::Vs => &["vs"],
        Cond::Vc => &["vc"],
        Cond::Hi => &["hi"],
        Cond::Ls => &["ls"],
        Cond::Ge => &["ge"],
        Cond::Lt => &["lt"],
        Cond::Gt => &["gt"],
        Cond::Le => &["le"],
        Cond::Al => &["al"],
    }
}

/// Split operands at top-level commas (not inside brackets or braces).
fn split_ops(ops: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut cur = String::new();
    for ch in ops.chars() {
        match ch {
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

/// Rename register aliases and canonicalise `#imm` tokens (unsigned outside brackets).
fn rewrite_tokens(ops: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = ops.chars().collect();
    let mut i = 0;
    let mut depth = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '[' {
            depth += 1;
        } else if c == ']' {
            depth -= 1;
        }
        if c.is_ascii_alphanumeric() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            out.push_str(match word.as_str() {
                "sl" => "r10",
                "fp" => "r11",
                "ip" => "r12",
                w => w,
            });
            continue;
        }
        if c == '#' {
            let start = i + 1;
            let mut j = start;
            if j < chars.len() && chars[j] == '-' {
                j += 1;
            }
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            let num: String = chars[start..j].iter().collect();
            if let Ok(v) = num.parse::<i64>() {
                // Offsets after a closing bracket (post-index) stay signed too.
                let post_index = out.trim_end().ends_with("],");
                if depth > 0 || post_index {
                    out.push_str(&format!("#{v}"));
                } else {
                    out.push_str(&format!("#{}", v as u32));
                }
                i = j;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

fn parse_imm(s: &str) -> Option<i64> {
    s.strip_prefix('#')?.parse().ok()
}

fn is_shift_part(s: &str) -> bool {
    ["lsl ", "lsr ", "asr ", "ror "].iter().any(|p| s.starts_with(p)) || s == "rrx"
}

/// Turn one objdump line into the decoder's `Display` syntax.
fn normalize(line: &Line, it_cond: Option<Cond>) -> String {
    // Strip comments and symbol annotations.
    let mut ops = line.ops.clone();
    for marker in ["@", ";"] {
        if let Some(p) = ops.find(marker) {
            ops.truncate(p);
        }
    }
    let had_symbol = ops.contains('<');
    if let Some(p) = ops.find('<') {
        ops.truncate(p);
    }
    let ops = rewrite_tokens(ops.trim());

    let mut mnem = line.mnem.clone();
    for sfx in [".w", ".n"] {
        if let Some(m) = mnem.strip_suffix(sfx) {
            mnem = m.to_string();
        }
    }
    if let Some(c) = it_cond {
        // The condition precedes the type suffix of floating-point mnemonics (`vaddeq.f32`).
        let (stem, ty) = match mnem.split_once('.') {
            Some((stem, ty)) if mnem.starts_with('v') => (stem.to_string(), format!(".{ty}")),
            _ => (mnem.clone(), String::new()),
        };
        for name in cond_names(c) {
            if let Some(m) = stem.strip_suffix(name) {
                mnem = format!("{m}{ty}");
                break;
            }
        }
    }
    let align_pc = (line.addr.wrapping_add(4)) & !3;
    let mut parts = split_ops(&ops);

    // VMOV immediate: objdump prints the encoded byte, then the value in a comment.
    if (mnem == "vmov.f32" || mnem == "vmov.f64")
        && parts.len() == 2
        && parts[1].starts_with('#')
        && let Some(v) = line.ops.split_whitespace().last().and_then(|v| v.parse::<f64>().ok())
    {
        let v = if mnem == "vmov.f32" {
            format!("{:?}", v as f32)
        } else {
            format!("{v:?}")
        };
        return format!("{mnem} {}, #{v}", parts[0]);
    }

    match mnem.as_str() {
        "udf" => return "udf".to_string(),
        // Thumb-1 NOP is `mov r8, r8` (0x46c0).
        "nop" if line.bytes == [0xc0, 0x46] => return "mov r8, r8".to_string(),
        // Preload hints have no architectural effect and decode to Nop.
        "pld" | "pldw" | "pli" => return "nop".to_string(),
        "addw" | "subw" | "add" | "sub"
            if parts.len() == 3
                && parts[1] == "pc"
                && parse_imm(&parts[2]).is_some()
                && (line.bytes.len() == 2 || mnem.ends_with('w')) =>
        {
            let imm = parse_imm(&parts[2]).unwrap() as u32;
            let target = if mnem.starts_with("sub") {
                align_pc.wrapping_sub(imm)
            } else {
                align_pc.wrapping_add(imm)
            };
            return format!("adr {}, {target:#x}", parts[0]);
        }
        "addw" => mnem = "add".into(),
        "subw" => mnem = "sub".into(),
        "movw" => mnem = "mov".into(),
        "neg" | "negs" => {
            mnem = mnem.replace("neg", "rsb");
            parts.push("#0".into());
        }
        "stmdb" if parts[0] == "sp!" => return format!("push {}", parts[1]),
        "ldmia" if parts[0] == "sp!" => return format!("pop {}", parts[1]),
        "mov" | "movs" if parts.len() == 3 && is_shift_part(&parts[2]) => {
            let s = if mnem == "movs" { "s" } else { "" };
            if parts[2] == "rrx" {
                return format!("rrx{s} {}, {}", parts[0], parts[1]);
            }
            let (sh, amt) = parts[2].split_once(' ').unwrap();
            return format!("{sh}{s} {}, {}, {amt}", parts[0], parts[1]);
        }
        _ => {}
    }

    // Two-operand forms -> three-operand forms.
    const THREE: &[&str] = &[
        "add", "sub", "and", "eor", "orr", "orn", "bic", "adc", "sbc", "rsb", "lsl", "lsr", "asr", "ror", "mul",
    ];
    let base = mnem.strip_suffix('s').unwrap_or(&mnem);
    if THREE.contains(&base) || THREE.contains(&mnem.as_str()) {
        let n = parts.len() - usize::from(parts.last().is_some_and(|p| is_shift_part(p)));
        if n == 2 && base == "mul" {
            // 16-bit MULS rdm, rn: the decoder reports rd = rdm, rn, rm = rdm.
            parts.push(parts[0].clone());
        } else if n == 2 {
            parts.insert(1, parts[0].clone());
        }
    }

    // Branch targets.
    if had_symbol
        && let Some(last) = parts.last_mut()
        && u32::from_str_radix(last, 16).is_ok()
    {
        *last = format!("0x{last}");
    }

    // Memory operands.
    for p in parts.iter_mut() {
        if let Some(rest) = p.strip_prefix("[pc, #")
            && let Some(num) = rest.strip_suffix(']')
            && let Ok(off) = num.parse::<i64>()
        {
            *p = format!("[{:#x}]", align_pc.wrapping_add(off as u32));
            continue;
        }
        *p = p.replace("#-0]", "#0]");
        if let Some(base) = p.strip_suffix("]!")
            && !base.contains(',')
        {
            *p = format!("{base}, #0]!");
        }
        if p.ends_with(", #0]") {
            *p = p.replace(", #0]", "]");
        }
    }
    if parts.last().is_some_and(|p| p == "#-0") {
        *parts.last_mut().unwrap() = "#0".into();
    }

    if parts.is_empty() {
        mnem
    } else {
        format!("{mnem} {}", parts.join(", "))
    }
}

// ---------------------------------------------------------------------------------------------
// comparison driver

#[derive(Default)]
struct Stats {
    /// Tolerate differences on encodings objdump itself flags as unpredictable / undefined
    /// (used by the exhaustive and random encoding tests).
    lenient: bool,
    /// Random encodings: objdump knows many instruction sets the decoder does not model, so any
    /// instruction may be `Unsupported`; only instructions the decoder does model are compared.
    any_unsupported: bool,
    total: usize,
    unsupported: BTreeMap<String, usize>,
    mismatches: Vec<String>,
}

/// Mnemonics objdump may print for instructions the decoder reports as `Unsupported`.
fn unsupported_ok(mnem: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "cps",
        "mrs",
        "msr",
        "wfi",
        "wfe",
        "sev",
        "yield",
        "dsb",
        "dmb",
        "isb",
        "ldrex",
        "strex",
        "clrex",
        "blx",
        "mrc",
        "mcr",
        "cdp",
        "ldc",
        "stc",
        "v",
        "<undefined>",
        "smul",
        "smla",
        "smm",
        "qadd",
        "qsub",
        "qdadd",
        "qdsub",
        "umaal",
        "pkh",
        "sxtab16",
        "uxtab16",
        "sxtb16",
        "uxtb16",
        "ssat16",
        "usat16",
        "sadd",
        "uadd",
        "ssub",
        "usub",
        "shadd",
        "uhadd",
        "shsub",
        "uhsub",
        "uqadd",
        "uqsub",
        "sasx",
        "ssax",
        "sel",
        "usad",
        "smus",
        "smls",
        "smlsd",
        "ldrt",
        "strt",
        "ldrbt",
        "strbt",
        "ldrht",
        "strht",
        "ldrsbt",
        "ldrsht",
        "srs",
        "rfe",
        "bxj",
        "hlt",
        "setend",
        "dbg",
        "sdiv",
        "udiv",
        "fld",
        "fst",
        "tt",
    ];
    PREFIXES.iter().any(|p| mnem.starts_with(p))
}

/// Unpredictable encodings that the decoder rejects but objdump still prints.
fn lenient_unsupported(line: &Line) -> bool {
    let m = line.mnem.as_str();
    m.starts_with("bx") // should-be-zero bits set
        || line.ops.contains("{}") // empty register lists
        || (m.starts_with("nop") && !line.ops.is_empty()) // unallocated hints
        || (m.starts_with("it") && line.ops.contains("<und>"))
        || m.starts_with("setpan")
        || line.ops.to_ascii_lowercase().contains("unpredictable")
}

/// Lines whose text is not comparable (objdump marks them unpredictable or undefined).
fn lenient_skip(line: &Line, it_cond: Option<Cond>, got: &str) -> bool {
    let m = line.mnem.as_str();
    line.ops.to_ascii_lowercase().contains("unpredictable")
        || m.contains("<und>")
        || it_cond == Some(Cond::Al)
        || (it_cond.is_none() && m.ends_with("al"))
        // rt == pc on byte/halfword loads is a memory hint (decoded as nop); objdump prints a load.
        || (got == "nop" && (m.starts_with("ldr") || m.starts_with("pl")))
        // rn == pc always selects the literal form; objdump prints LDRT-style mnemonics.
        || (m.starts_with("ldr") && m.trim_end_matches(".w").ends_with('t') && line.ops.contains("[pc"))
        // objdump drops a zero offset (and the writeback marker) on LDRD/STRD.
        || ((m == "ldrd" || m == "strd") && (got.ends_with("#0]!") || got.contains("[0x")))
}

fn check_listing(tag: &str, text: &str, stats: &mut Stats) {
    let lines = parse_objdump(text);
    // Conditions of the instructions that are still inside the current IT block.
    let mut it_queue: Vec<Cond> = Vec::new();
    for line in &lines {
        let it_cond = if it_queue.is_empty() {
            None
        } else {
            Some(it_queue.remove(0))
        };
        stats.total += 1;
        let Some(insn) = decode(&line.bytes, line.addr, it_cond.is_some()) else {
            stats.mismatches.push(format!(
                "{tag} {:x}: decode returned None for {} {}",
                line.addr, line.mnem, line.ops
            ));
            continue;
        };
        if usize::from(insn.len) != line.bytes.len() {
            stats.mismatches.push(format!(
                "{tag} {:x}: length {} vs objdump {} ({} {})",
                line.addr,
                insn.len,
                line.bytes.len(),
                line.mnem,
                line.ops
            ));
            continue;
        }
        if let Op::It { cond, mask } = insn.op {
            let n = 4 - mask.trailing_zeros();
            let base = cond as u8 & 0xe;
            it_queue.push(cond);
            for k in 1..n {
                it_queue.push(Cond::from_bits(base | ((mask >> (4 - k)) & 1)));
            }
        }
        if let Op::Unsupported(_) = insn.op {
            *stats.unsupported.entry(line.mnem.clone()).or_default() += 1;
            let tolerated =
                stats.any_unsupported || unsupported_ok(&line.mnem) || (stats.lenient && lenient_unsupported(line));
            if !tolerated {
                stats.mismatches.push(format!(
                    "{tag} {:x}: unexpectedly unsupported: {} {} [{:02x?}]",
                    line.addr, line.mnem, line.ops, line.bytes
                ));
            }
            continue;
        }
        let got = insn.to_string();
        if stats.lenient && lenient_skip(line, it_cond, &got) {
            continue;
        }
        let want = normalize(line, it_cond);
        if want != got {
            stats.mismatches.push(format!(
                "{tag} {:x}: decoder `{got}` vs objdump `{want}` (raw: {} {})",
                line.addr, line.mnem, line.ops
            ));
        }
    }
}

fn run(cmd: &mut Command) -> String {
    let out = cc_cache::output(cmd).expect("failed to spawn toolchain");
    assert!(
        out.status.success(),
        "{cmd:?} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn finish(name: &str, stats: Stats) {
    if verbose() {
        eprintln!(
            "{name}: {} instructions checked, {} mismatches, unsupported: {:?}",
            stats.total,
            stats.mismatches.len(),
            stats.unsupported
        );
    }
    if verbose() {
        let path = tmpdir("thumb_decode_reports").join(format!("{}.txt", name.replace(' ', "_")));
        std::fs::write(&path, stats.mismatches.join("\n")).unwrap();
    }
    if !stats.mismatches.is_empty() {
        let shown: Vec<_> = stats.mismatches.iter().take(60).cloned().collect();
        panic!(
            "{name}: {} mismatches out of {} instructions:\n{}",
            stats.mismatches.len(),
            stats.total,
            shown.join("\n")
        );
    }
    assert!(stats.total > 0, "{name}: nothing was checked");
}

// ---------------------------------------------------------------------------------------------
// test inputs

const C_SOURCES: &[(&str, &str)] = &[
    (
        "arith.c",
        r#"
#include <stdint.h>
uint32_t add3(uint32_t a, uint32_t b, uint32_t c) { return a + b + c; }
int32_t mix(int32_t a, int32_t b) { return (a * 7 - b) ^ (a >> 3) | (b << 5); }
uint32_t consts(uint32_t a) { return (a & 0xff00ff00u) + 0x12345678u - (a | 0x00010001u) + (a ^ 0xabababab) + (a & ~0x3fc00u); }
int32_t sdiv_(int32_t a, int32_t b) { return a / b; }
uint32_t udiv_(uint32_t a, uint32_t b) { return a / b; }
int32_t smod(int32_t a, int32_t b) { return a % b; }
uint32_t umod(uint32_t a, uint32_t b) { return a % b; }
int32_t divc(int32_t a) { return a / 10 + a % 7; }
uint32_t udivc(uint32_t a) { return a / 1000 + a % 3; }
uint64_t add64(uint64_t a, uint64_t b) { return a + b; }
uint64_t sub64(uint64_t a, uint64_t b) { return a - b; }
uint64_t mul64(uint64_t a, uint64_t b) { return a * b; }
uint64_t umull_(uint32_t a, uint32_t b) { return (uint64_t)a * b; }
int64_t smull_(int32_t a, int32_t b) { return (int64_t)a * b; }
uint64_t umlal_(uint64_t acc, uint32_t a, uint32_t b) { return acc + (uint64_t)a * b; }
int64_t smlal_(int64_t acc, int32_t a, int32_t b) { return acc + (int64_t)a * b; }
uint64_t div64(uint64_t a, uint64_t b) { return a / b; }
int64_t sdiv64(int64_t a, int64_t b) { return a / b + a % b; }
uint64_t shl64(uint64_t a, unsigned n) { return a << n; }
uint64_t shr64(uint64_t a, unsigned n) { return a >> n; }
int64_t sar64(int64_t a, unsigned n) { return a >> n; }
int64_t neg64(int64_t a) { return -a; }
int cmp64(int64_t a, int64_t b) { return a < b ? -1 : a > b; }
uint32_t mla_(uint32_t a, uint32_t b, uint32_t c) { return a * b + c; }
uint32_t mls_(uint32_t a, uint32_t b, uint32_t c) { return c - a * b; }
int32_t neg(int32_t a) { return -a; }
uint32_t not_(uint32_t a, uint32_t b) { return ~a & b | ~b; }
int32_t abs_(int32_t a) { return a < 0 ? -a : a; }
int32_t clamp(int32_t a) { return a < -128 ? -128 : a > 127 ? 127 : a; }
uint32_t uclamp(int32_t a) { return a < 0 ? 0 : a > 255 ? 255 : a; }
int32_t min3(int32_t a, int32_t b, int32_t c) { int m = a < b ? a : b; return m < c ? m : c; }
uint32_t sel(uint32_t a, uint32_t b, uint32_t c, uint32_t d) { return a == b ? c + 1 : a > b ? d - 1 : c ^ d; }
"#,
    ),
    (
        "bits.c",
        r#"
#include <stdint.h>
uint32_t bswap(uint32_t a) { return __builtin_bswap32(a); }
uint16_t bswap16(uint16_t a) { return __builtin_bswap16(a); }
int16_t bswap16s(uint16_t a) { return (int16_t)__builtin_bswap16(a); }
uint64_t bswap64(uint64_t a) { return __builtin_bswap64(a); }
int clz(uint32_t a) { return __builtin_clz(a); }
int ctz(uint32_t a) { return __builtin_ctz(a); }
int clz64(uint64_t a) { return __builtin_clzll(a); }
int popcnt(uint32_t a) { return __builtin_popcount(a); }
int parity(uint32_t a) { return __builtin_parity(a); }
uint32_t rotl(uint32_t a, unsigned n) { return (a << (n & 31)) | (a >> (-n & 31)); }
uint32_t rotr8(uint32_t a) { return (a >> 8) | (a << 24); }
uint32_t shifts(uint32_t a, uint32_t b) { return (a << b) + (a >> b) + ((int32_t)a >> b) + (a << 3) + (a >> 5) + ((int32_t)a >> 31); }
int8_t sx8(int a) { return (int8_t)a; }
int16_t sx16(int a) { return (int16_t)a; }
uint8_t ux8(int a) { return (uint8_t)a; }
uint16_t ux16(int a) { return (uint16_t)a; }
int addsx(int a, int b) { return a + (int8_t)b + (int16_t)(b >> 8) + (uint8_t)(b >> 16) + (uint16_t)(a >> 8); }
struct bf { unsigned a : 3; unsigned b : 7; int c : 9; unsigned d : 13; };
unsigned bf_get(struct bf *p) { return p->a + p->b + p->d; }
int bf_gets(struct bf *p) { return p->c; }
void bf_set(struct bf *p, unsigned v) { p->b = v; p->c = v >> 2; p->a = 0; p->d = 0x1fff; }
uint32_t extract(uint32_t a) { return ((a >> 5) & 0x7f) | (((int32_t)(a << 3) >> 20) << 8); }
uint32_t insert(uint32_t a, uint32_t b) { return (a & ~0x00ff0000u) | ((b & 0xff) << 16); }
uint32_t testbits(uint32_t a, uint32_t b) { if (a & 0x80) return 1; if (a & b) return 2; if ((a ^ b) == 0x100) return 3; if (a + b == 0) return 4; return 0; }
int sat(int a) { if (a > 32767) a = 32767; if (a < -32768) a = -32768; return a; }
"#,
    ),
    (
        "mem.c",
        r#"
#include <stdint.h>
struct s { uint8_t a; int8_t b; uint16_t c; int16_t d; uint32_t e; uint64_t f; struct s *next; int arr[20]; uint8_t big[5000]; int tail; };
int g_int; uint8_t g_bytes[64]; uint16_t g_halves[64]; int64_t g_wide; struct s g_s;
int ld(struct s *p) { return p->a + p->b + p->c + p->d + p->e + (int)p->f + p->tail; }
void st(struct s *p, int v) { p->a = v; p->b = v; p->c = v; p->d = v; p->e = v; p->f = v; p->tail = v; }
int idx(int *a, int i) { return a[i] + a[i + 1] + a[-1]; }
int idxb(int8_t *a, int i) { return a[i] + a[i + 3]; }
int idxh(int16_t *a, uint16_t *b, int i) { return a[i] + b[i] + a[-2] + b[300]; }
uint64_t idxd(uint64_t *a, int i) { return a[i] + a[2] + a[-1]; }
void setd(uint64_t *a, uint64_t v) { a[0] = v; a[3] = v + 1; a[-4] = v; }
int sum(const int *a, int n) { int s = 0; for (int i = 0; i < n; i++) s += a[i]; return s; }
int sumb(const uint8_t *a, int n) { int s = 0; while (n--) s += *a++; return s; }
void copy(uint8_t *d, const uint8_t *s, int n) { for (int i = 0; i < n; i++) d[i] = s[i]; }
void copyw(uint32_t *d, const uint32_t *s, int n) { while (n-- > 0) *d++ = *s++; }
void fill(uint16_t *d, uint16_t v, int n) { for (int i = n - 1; i >= 0; i--) d[i] = v; }
int globals(int v) { g_int += v; g_bytes[v & 63] = v; g_halves[3] = v; g_wide += v; g_s.e = v; return g_s.arr[5] + g_s.big[4000]; }
int walk(struct s *p) { int n = 0; while (p) { n += p->e; p = p->next; } return n; }
int strlen_(const char *s) { int n = 0; while (s[n]) n++; return n; }
int strcmp_(const char *a, const char *b) { while (*a && *a == *b) { a++; b++; } return *(unsigned char *)a - *(unsigned char *)b; }
int locals(int n) { volatile int buf[300]; volatile char small[7]; buf[0] = n; buf[299] = n + 1; small[3] = n; return buf[n & 255] + small[3]; }
void *memcpy(void *d, const void *s, unsigned n) { char *dd = d; const char *ss = s; while (n--) *dd++ = *ss++; return d; }
void *memset(void *d, int c, unsigned n) { char *dd = d; while (n--) *dd++ = c; return d; }
void swap(struct s *a, struct s *b) { struct s t = *a; *a = *b; *b = t; }
struct pair { int x, y; };
struct pair mkpair(int a, int b) { struct pair p = { a + b, a - b }; return p; }
long long many(int a, int b, int c, int d, int e, long long f, int g) { return a + b + c + d + e + f + g; }
int callmany(int x) { return (int)many(x, 1, 2, 3, 4, 5, 6) + g_int; }
"#,
    ),
    (
        "flow.c",
        r#"
#include <stdint.h>
extern int g_int;
int ext1(int); int ext2(int, int);
int ext1(int a) { return a + g_int; }
int ext2(int a, int b) { return ext1(a) * b; }
int sw(int a, int b) {
    switch (a) {
    case 0: return b + 1;
    case 1: return b * 3;
    case 2: return b - 7;
    case 3: return ext1(b);
    case 4: return b ^ 0x55;
    case 5: return b >> 2;
    case 6: return -b;
    case 7: return ext2(b, b);
    case 8: return b & 0xff;
    case 9: return b | 0x100;
    case 10: return b / 3;
    default: return 0;
    }
}
int sw_big(int a, int b) {
    switch (a) {
#define C(n) case n: b = ext2(b + n, ext1(b ^ n)) * (n + 3) + ext1(b - n) + ext2(b, n) * ext1(n); b += ext2(b * n, n); break;
    C(0) C(1) C(2) C(3) C(4) C(5) C(6) C(7) C(8) C(9) C(10) C(11) C(12) C(13) C(14) C(15) C(16) C(17) C(18) C(19)
    C(20) C(21) C(22) C(23) C(24) C(25) C(26) C(27) C(28) C(29) C(30) C(31) C(32) C(33) C(34) C(35) C(36) C(37)
    default: return -1;
    }
    return b;
}
int sw_sparse(int a) { switch (a) { case 1: return 10; case 100: return 20; case 1000: return 30; case 70000: return 40; case -5: return 50; } return 0; }
int loops(int n) { int s = 0; for (int i = 0; i < n; i++) { if (i & 1) s += i; else s -= ext1(i); if (s > 1000) break; } return s; }
int nested(int n, int m) { int s = 0; for (int i = 0; i < n; i++) for (int j = i; j < m; j++) s += i * j; return s; }
int gcd(int a, int b) { while (b) { int t = a % b; a = b; b = t; } return a; }
unsigned collatz(unsigned n) { unsigned c = 0; while (n != 1) { n = (n & 1) ? 3 * n + 1 : n >> 1; c++; } return c; }
int fib(int n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
int conds(int a, int b, int c) { int r = 0; if (a < b) r += 1; if (a <= c) r += 2; if ((unsigned)a < (unsigned)b) r += 4; if ((unsigned)a >= (unsigned)c) r += 8; if (a == 0 && b != 0) r += 16; if (a < 0 || c < 0) r += 32; if (a + b < 0) r ^= c; return r; }
int ite(int a, int b) { if (a > b) { a += 3; b = a * 2; } else { a -= 3; b = a * 5; } return a ^ b; }
int (*fptr)(int);
int indirect(int a) { return fptr ? fptr(a) : a; }
int tail(int a) { return ext1(a + 1); }
int isnull(int *p) { if (!p) return -1; if (*p) return 1; return 0; }
int big_frame(int a) { volatile int x[2000]; x[1999] = a; x[0] = ext1(a); return x[a & 1023]; }
__attribute__((noinline)) int far_cond(int a) { if (a == 3) return sw_big(a, a); return a; }
"#,
    ),
];

const ASM_SOURCE: &str = r#"
    .syntax unified
    .thumb
    .text
    .global start
start:
    @ modified immediates of every class
    mov.w r0, #0x000000ab
    mov.w r1, #0x00ab00ab
    mov.w r2, #0xab00ab00
    mov.w r3, #0xabababab
    mov.w r4, #0xff000000
    mov.w r5, #0x80000000
    mov.w r6, #0x7f800000
    mov.w r7, #0x00ff0000
    mov.w r8, #0x0003fc00
    mov.w r9, #0x000001fe
    mov.w r10, #0x00000ff0
    movs.w r11, #0x55000000
    mvn.w r12, #0x000ff000
    mvns.w r0, #0xc0000000
    mvn r0, #0
    and.w r0, r1, #0xff00
    ands.w r0, r1, #0xf0000000
    orr.w r0, r1, #0x00110011
    orrs.w r0, r1, #0x88000000
    orn r0, r1, #0x1000
    orns r0, r1, #0x12000000
    eor.w r0, r1, #0x10000000
    eors.w r0, r1, #0x34343434
    bic.w r0, r1, #0x000007f8
    bics.w r0, r1, #0x3fc
    add.w r0, r1, #0x00ff00ff
    adds.w r0, r1, #0x80000000
    adc.w r0, r1, #0x1000
    adcs.w r0, r1, #1
    sub.w r0, r1, #0x4000
    subs.w r0, r1, #0xa5
    sbc.w r0, r1, #0xff0
    sbcs.w r0, r1, #0x01000000
    rsb.w r0, r1, #0
    rsbs.w r0, r1, #0x100
    rsb r0, r1, #0xfe000000
    tst.w r1, #0x8000
    tst.w r1, #0x80000000
    teq.w r1, #0x40
    teq.w r1, #0xf0000000
    cmn.w r1, #0x7f0
    cmp.w r1, #0x01010101
    cmp r8, #200
    cmn r2, #1
    @ plain immediates
    addw r0, r1, #4095
    addw r0, sp, #0x123
    subw r0, r1, #2049
    subw sp, sp, #0xabc
    movw r0, #0xffff
    movw r12, #0x1234
    movt r0, #0xabcd
    movt lr, #1
    add sp, #508
    sub sp, #12
    add r3, sp, #1020
    add.w r3, sp, #0x10000
    sub.w sp, sp, #0x2000
    add r0, sp
    add sp, r1
    add r0, pc
    mov r0, pc
    mov sp, r0
    mov r8, r9
    movs r1, r2
    movs.w r8, r9
    mov.w r1, r2
    @ shifted register operands
    add.w r0, r1, r2, lsl #3
    add.w r0, r1, r2, lsr #32
    adds.w r0, r1, r2, asr #32
    sub.w r0, r1, r2, lsr #1
    subs.w r0, r1, r2, asr #31
    and.w r0, r1, r2, ror #7
    ands.w r0, r1, r2, rrx
    orr.w r0, r1, r2, lsl #31
    orrs.w r8, r9, r10
    orn r0, r1, r2, lsr #12
    eor.w r0, r1, r2, asr #1
    eors.w r0, r1, r2, ror #31
    bic.w r0, r1, r2, lsl #16
    adc.w r0, r1, r2, lsl #1
    adcs.w r0, r1, r2
    sbc.w r0, r1, r2, lsr #9
    sbcs.w r8, r1, r2
    rsb.w r0, r1, r2, lsl #2
    rsbs.w r0, r1, r2, asr #5
    mvn.w r0, r1, lsl #4
    mvns.w r0, r1, ror #12
    mvns r0, r1
    tst.w r1, r2, lsl #4
    tst r1, r2
    tst r8, r9
    teq.w r1, r2, lsr #3
    teq r1, r2
    cmn.w r1, r2, asr #7
    cmn r1, r2
    cmn r8, r2
    cmp.w r1, r2, ror #9
    cmp.w r1, r2, rrx
    cmp r1, r2
    cmp r1, r10
    cmp r9, r10
    cmp.w r1, r2
    @ shifts
    lsls r0, r1, #1
    lsls r0, r1, #31
    lsrs r0, r1, #1
    lsrs r0, r1, #32
    asrs r0, r1, #1
    asrs r0, r1, #32
    lsl.w r0, r1, #5
    lsls.w r8, r1, #5
    lsr.w r0, r1, #32
    lsrs.w r0, r1, #17
    asr.w r0, r1, #32
    asrs.w r0, r9, #3
    ror r0, r1, #1
    rors r0, r1, #31
    rrx r0, r1
    rrxs r8, r9
    lsls r0, r1
    lsrs r0, r1
    asrs r0, r1
    rors r0, r1
    lsl.w r0, r1, r2
    lsls.w r0, r1, r2
    lsr.w r8, r9, r10
    lsrs.w r0, r1, r2
    asr.w r0, r1, r2
    asrs.w r0, r1, r2
    ror.w r0, r1, r2
    rors.w r0, r1, r2
    @ 16-bit data processing
    ands r0, r1
    eors r0, r1
    adcs r0, r1
    sbcs r0, r1
    orrs r0, r1
    bics r0, r1
    muls r0, r1
    negs r0, r1
    adds r0, r1, r2
    subs r0, r1, r2
    adds r0, r1, #7
    subs r0, r1, #7
    adds r0, #255
    subs r0, #255
    movs r0, #255
    cmp r0, #255
    @ multiplies / divides
    mul r0, r1, r2
    mul r8, r9, r10
    mla r0, r1, r2, r3
    mls r0, r1, r2, r3
    umull r0, r1, r2, r3
    smull r4, r5, r6, r7
    umlal r0, r1, r2, r3
    smlal r8, r9, r10, r11
    sdiv r0, r1, r2
    udiv r8, r9, r10
    @ bitfields / extends / misc
    ubfx r0, r1, #0, #1
    ubfx r0, r1, #31, #1
    ubfx r0, r1, #5, #12
    sbfx r0, r1, #0, #32
    sbfx r8, r9, #7, #9
    bfi r0, r1, #0, #32
    bfi r0, r1, #8, #8
    bfi r0, r1, #31, #1
    bfc r0, #0, #32
    bfc r0, #4, #12
    bfc r9, #31, #1
    sxtb r0, r1
    sxth r0, r1
    uxtb r0, r1
    uxth r0, r1
    sxtb.w r0, r1
    sxth.w r8, r9
    uxtb.w r0, r1, ror #8
    uxth.w r0, r1, ror #16
    sxtb.w r0, r1, ror #24
    clz r0, r1
    clz r8, r9
    rbit r0, r1
    rev r0, r1
    rev16 r0, r1
    revsh r0, r1
    rev.w r8, r9
    rev16.w r0, r1
    revsh.w r0, r1
    ssat r0, #1, r1
    ssat r0, #32, r1
    ssat r0, #16, r1, lsl #4
    ssat r0, #8, r1, asr #31
    usat r0, #0, r1
    usat r0, #31, r1
    usat r8, #8, r9, lsl #31
    usat r0, #12, r1, asr #1
    @ loads and stores
    ldr r0, [r1]
    ldr r0, [r1, #124]
    ldr r0, [sp, #1020]
    ldr r0, [r1, r2]
    ldr.w r0, [r1]
    ldr.w r0, [r1, #4095]
    ldr r0, [r1, #-255]
    ldr r0, [r1, #-4]!
    ldr r0, [r1, #255]!
    ldr r0, [r1], #-8
    ldr r0, [r1], #4
    ldr.w r0, [r1, r2]
    ldr.w r0, [r1, r2, lsl #1]
    ldr.w r0, [r1, r2, lsl #3]
    ldr r8, [r9, r10, lsl #2]
    ldr pc, [sp], #4
    ldr.w pc, [r1, r2, lsl #2]
    ldr lr, [sp], #8
    str r0, [r1]
    str r0, [r1, #124]
    str r0, [sp, #1020]
    str r0, [r1, r2]
    str.w r0, [r1, #4095]
    str r0, [r1, #-255]
    str r0, [r1, #-4]!
    str r0, [r1], #-8
    str r0, [r1], #252
    str.w r0, [r1, r2, lsl #3]
    str lr, [sp, #-4]!
    ldrb r0, [r1]
    ldrb r0, [r1, #31]
    ldrb r0, [r1, r2]
    ldrb.w r0, [r1, #4095]
    ldrb r0, [r1, #-1]
    ldrb r0, [r1, #1]!
    ldrb r0, [r1], #1
    ldrb.w r0, [r1, r2, lsl #2]
    ldrsb r0, [r1, r2]
    ldrsb r0, [r1]
    ldrsb r0, [r1, #4095]
    ldrsb r0, [r1, #-128]
    ldrsb r0, [r1], #-1
    ldrsb.w r0, [r1, r2, lsl #1]
    strb r0, [r1, #31]
    strb r0, [r1, r2]
    strb.w r0, [r1, #32]
    strb r0, [r1, #-1]!
    strb r0, [r1], #1
    strb.w r0, [r8, r2, lsl #3]
    ldrh r0, [r1]
    ldrh r0, [r1, #62]
    ldrh r0, [r1, r2]
    ldrh.w r0, [r1, #64]
    ldrh r0, [r1, #-2]
    ldrh r0, [r1, #2]!
    ldrh r0, [r1], #-2
    ldrh.w r0, [r1, r2, lsl #1]
    ldrsh r0, [r1, r2]
    ldrsh r0, [r1, #6]
    ldrsh r0, [r1, #-6]
    ldrsh r0, [r1, #2]!
    ldrsh.w r0, [r1, r12, lsl #1]
    strh r0, [r1, #62]
    strh r0, [r1, r2]
    strh.w r0, [r1, #1000]
    strh r0, [r1, #-2]!
    strh r0, [r1], #2
    strh.w r0, [r1, r2, lsl #1]
    ldrd r0, r1, [r2]
    ldrd r0, r1, [r2, #1020]
    ldrd r0, r1, [r2, #-1020]
    ldrd r0, r1, [r2, #8]!
    ldrd r0, r1, [r2, #-8]!
    ldrd r0, r1, [r2], #16
    ldrd r8, r9, [sp], #-16
    strd r0, r1, [r2]
    strd r0, r1, [r2, #1020]
    strd r0, r1, [r2, #-4]
    strd r0, r1, [r2, #8]!
    strd r4, r5, [sp, #-8]!
    strd r0, r1, [r2], #-16
    @ literals
    ldr r0, lit1
    ldr.w r0, lit1
    ldr r8, lit1
    ldr.w r0, start
    ldrb r0, lit1
    ldrh r0, lit1
    ldrsb r0, lit1
    ldrsh r0, lit1
    ldrsh r0, start
    ldrd r0, r1, lit1
    ldrd r0, r1, start
    adr r0, lit1
    adr.w r0, lit1
    adr.w r0, start
    adr r7, lit2
    nop
    ldr r1, lit2
    adr r1, lit2
    b skip_lits
    .align 2
lit1:
    .word 0x12345678
    .word 0x9abcdef0
lit2:
    .word 0xdeadbeef
skip_lits:
    @ multiple load/store
    push {r0}
    push {r4, r5, r6, r7, lr}
    push {lr}
    push {r0, r1, r2, r3, r4, r5, r6, r7}
    push {r4-r11, lr}
    push.w {r4, lr}
    push {r8}
    pop {r0}
    pop {r4, r5, r6, r7, pc}
    pop {pc}
    pop {r4-r11, pc}
    pop {r4-r11, lr}
    pop.w {r4, r5}
    pop {r8}
    ldmia r0!, {r1, r2, r3}
    ldmia r0, {r0, r1}
    ldmia.w r0, {r1, r2}
    ldmia.w r8!, {r1, r2, r12}
    ldmia.w r0!, {r4, pc}
    ldmdb r0, {r1, r2}
    ldmdb r0!, {r1, r2, lr}
    stmia r0!, {r1, r2, r3}
    stmia.w r0, {r1, r2}
    stmia.w r8!, {r1, r2, lr}
    stmdb r0, {r1, r2}
    stmdb r0!, {r1, r2, r12}
    @ branches
back:
    nop
    b back
    b.w back
    beq back
    bne.w back
    bl back
    b fwd
    b.w fwd
    bcs fwd
    bcc fwd
    bmi fwd
    bpl fwd
    bvs fwd
    bvc fwd
    bhi fwd
    bls fwd
    bge fwd
    blt fwd
    bgt fwd
    ble fwd
    bgt.w fwd
    ble.w far
    b.w far
    bl far
    bl fwd
    cbz r0, fwd
    cbnz r7, fwd
    cbz r3, fwd2
    bx lr
    bx r3
    blx r3
    blx r12
    mov pc, lr
fwd:
    nop
    tbb [r0, r1]
    tbh [r0, r1, lsl #1]
    tbb [pc, r2]
    .byte 1, 2
    tbh [pc, r3, lsl #1]
    .short 1, 2
fwd2:
    @ IT blocks
    it eq
    moveq r0, #1
    ite ne
    movne r0, r1
    moveq r0, #0
    itt cs
    addcs r0, r1
    lslcs r0, r1, #3
    itete cc
    addcc r0, #1
    subcs r0, #1
    andcc r0, r1
    orrcs r0, r1
    itttt mi
    mulmi r0, r1
    negmi r0, r1
    asrmi r0, r1
    mvnmi r0, r1
    iteee pl
    addpl r0, r1, r2
    submi r0, r1, r2
    addmi r0, r1, #3
    eormi r0, r1
    itet vs
    movvs.w r0, #0x100
    addsvc.w r0, r1, r2
    cmpvs r0, r1
    ittee hi
    ldrhi r0, [r1]
    strhi r0, [r1, #4]
    lsrls r0, r1, #2
    bicls r0, r1
    ite lt
    movlt r0, r1
    bxge lr
    it lt
    blt back
    itt lt
    adclt r0, r1
    sbclt r0, r1
    ite gt
    lslgt r0, r1
    rorle r0, r1
    it le
    bxle lr
    it ls
    movls r0, r1
    it ne
    bne.w back
    it eq
    popeq {r4, pc}
    @ misc
    nop
    nop.w
    bkpt #0xab
    bkpt #0
    svc #1
    svc #255
    udf #0
    udf #255
    udf.w #0
    udf.w #0xffff
    pld [r0]
    pld [r0, #-4]
    pld [r0, r1]
    pli [r0, #8]
    cpsid i
    cpsie f
    mrs r0, primask
    msr basepri, r0
    wfi
    wfe
    sev
    yield
    dsb
    isb
    dmb
    ldrex r0, [r1]
    strex r2, r0, [r1]
    ldrexb r0, [r1]
    strexh r2, r0, [r1]
    clrex
    .space 5000
far:
    b.w back
    bl back
    beq.w fwd
    bx lr
"#;

/// Cortex-M4 only (DSP extension) instructions.
const ASM_SOURCE_M4: &str = r#"
    .syntax unified
    .thumb
    .text
m4:
    sxtab r0, r1, r2
    sxtah r0, r1, r2, ror #8
    uxtab r0, r1, r2, ror #16
    uxtah r8, r9, r10, ror #24
    sxtab r0, r1, r2, ror #24
    uxtah r0, r1, r2
    sxtb16 r0, r1
    uxtab16 r0, r1, r2
    qadd r0, r1, r2
    smulbb r0, r1, r2
    smlabb r0, r1, r2, r3
    smmul r0, r1, r2
    umaal r0, r1, r2, r3
    ssat16 r0, #4, r1
    usat16 r0, #4, r1
    pkhbt r0, r1, r2, lsl #4
    sadd16 r0, r1, r2
    uqsub8 r0, r1, r2
    uqadd8 r3, r4, r5
    uqadd16 r8, r9, r10
    uqsub16 r1, r1, r2
    uqasx r0, r1, r2
    uqsax r1, r1, r2
    qadd8 r3, r4, r5
    qadd16 r8, r9, r10
    qsub8 r0, r1, r2
    qsub16 r1, r1, r2
    qasx r0, r1, r2
    qsax r1, r1, r2
    sel r0, r1, r2
    sadd8 r3, r4, r5
    sasx r0, r1, r2
    ssax r0, r1, r2
    ssub16 r8, r9, r10
    ssub8 r0, r1, r2
    uadd8 r2, r2, ip
    uadd16 r0, r1, r2
    uasx r0, r1, r2
    usax r0, r1, r2
    usub16 r0, r1, r2
    usub8 r11, r12, r14
    sel r3, r2, ip
    bx lr
"#;

// ---------------------------------------------------------------------------------------------
// tests

#[test]
fn thumb_compiled_c_matches_objdump() {
    if !have_toolchain() {
        return;
    }
    let dir = tmpdir("thumb_decode_c");
    let mut srcs = Vec::new();
    for (name, text) in C_SOURCES {
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        srcs.push(p);
    }
    let mut stats = Stats::default();
    for cpu in ["cortex-m3", "cortex-m4", "cortex-m0"] {
        for opt in ["-O0", "-O1", "-O2", "-O3", "-Os"] {
            let elf = dir.join(format!("prog-{cpu}{opt}.elf"));
            let mut cmd = Command::new(GCC);
            cmd.args([
                "-mthumb",
                "-w",
                "-ffreestanding",
                "-nostdlib",
                "-nostartfiles",
                "-fno-tree-loop-distribute-patterns",
            ])
            .arg(format!("-mcpu={cpu}"))
            .arg(opt)
            .args(["-Wl,-e,sw", "-Wl,-Ttext=0x8000", "-Wl,--unresolved-symbols=ignore-all"])
            .arg("-o")
            .arg(&elf)
            .args(&srcs)
            .arg("-lgcc");
            run(&mut cmd);
            let text = run(Command::new(OBJDUMP).arg("-d").arg(&elf));
            check_listing(&format!("{cpu}{opt}"), &text, &mut stats);
        }
    }
    finish("compiled C", stats);
}

#[test]
fn thumb_hand_assembly_matches_objdump() {
    if !have_toolchain() {
        return;
    }
    let dir = tmpdir("thumb_decode_asm");
    let src = dir.join("cases.s");
    let mut stats = Stats::default();
    for cpu in ["cortex-m3", "cortex-m4"] {
        let mut text = ASM_SOURCE.to_string();
        if cpu == "cortex-m4" {
            text.push_str(ASM_SOURCE_M4);
        }
        std::fs::write(&src, text).unwrap();
        let obj = dir.join(format!("cases-{cpu}.o"));
        let mut cmd = Command::new(GCC);
        cmd.args(["-mthumb", "-c"])
            .arg(format!("-mcpu={cpu}"))
            .arg("-o")
            .arg(&obj)
            .arg(&src);
        run(&mut cmd);
        let text = run(Command::new(OBJDUMP).arg("-d").arg(&obj));
        check_listing(cpu, &text, &mut stats);
    }
    finish("hand assembly", stats);
}

/// Tiny deterministic PRNG (xorshift) for the random-encoding test.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
}

fn assemble_and_check(dir: &Path, name: &str, asm: &str, stats: &mut Stats) {
    let src = dir.join(format!("{name}.s"));
    let obj = dir.join(format!("{name}.o"));
    std::fs::write(&src, asm).unwrap();
    let mut cmd = Command::new(GCC);
    cmd.args(["-mthumb", "-c", "-mcpu=cortex-m4", "-o"]).arg(&obj).arg(&src);
    run(&mut cmd);
    let text = run(Command::new(OBJDUMP).arg("-d").arg(&obj));
    check_listing(name, &text, stats);
}

/// Every 16-bit encoding, outside and inside an IT block.
#[test]
fn thumb_all_16bit_encodings_match_objdump() {
    if !have_toolchain() {
        return;
    }
    let dir = tmpdir("thumb_decode_exh16");
    let mut stats = Stats {
        lenient: true,
        ..Stats::default()
    };
    let mut asm = String::from(".syntax unified\n.thumb\n.text\n");
    for hw in 0..0xe800u32 {
        asm.push_str(&format!(".inst.n {hw:#06x}\n"));
        if hw & 0xff00 == 0xbf00 && hw & 0xf != 0 {
            // IT: pad with the four instructions it may cover.
            asm.push_str(".inst.n 0xbf00\n.inst.n 0xbf00\n.inst.n 0xbf00\n.inst.n 0xbf00\n");
        }
    }
    assemble_and_check(&dir, "outside_it", &asm, &mut stats);
    let mut asm = String::from(".syntax unified\n.thumb\n.text\n");
    for hw in 0..0xe800u32 {
        if hw & 0xff00 == 0xbf00 {
            continue;
        }
        asm.push_str(&format!(".inst.n 0xbf18\n.inst.n {hw:#06x}\n"));
    }
    assemble_and_check(&dir, "inside_it", &asm, &mut stats);
    finish("all 16-bit encodings", stats);
}

/// Pseudo-random 32-bit encodings.
#[test]
fn thumb_random_32bit_encodings_match_objdump() {
    if !have_toolchain() {
        return;
    }
    let dir = tmpdir("thumb_decode_rand32");
    let mut stats = Stats {
        lenient: true,
        any_unsupported: true,
        ..Stats::default()
    };
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut asm = String::from(".syntax unified\n.thumb\n.text\n");
    for _ in 0..300_000 {
        let r = rng.next();
        let hw1 = 0xe800 + (r >> 16) % 0x1800;
        asm.push_str(&format!(".inst.w {:#010x}\n", (hw1 << 16) | (r & 0xffff)));
    }
    assemble_and_check(&dir, "rand32", &asm, &mut stats);
    finish("random 32-bit encodings", stats);
}

// ---------------------------------------------------------------------------------------------
// floating-point extension

/// Every form of the FPv4 / FPv5 instructions the decoder models.
const VFP_ASM: &str = r#"
.syntax unified
.thumb
.text
vldr s15, [r3, #4]
vldr s0, [r3, #-8]
vldr d7, [sp]
vldr d15, [r0, #1020]
vldr s1, [pc, #8]
vldr d1, [pc, #-16]
vstr s15, [r3, #1020]
vstr d8, [r0, #-1020]
vpush {s16-s17}
vpush {d8-d15}
vpop {s16}
vpop {d8}
vpush {s0-s31}
vldmia r0!, {s0-s3}
vldmia r0, {d0-d1}
vldmdb r2!, {s5-s7}
vstmia r1!, {s4}
vstmia r1, {d14-d15}
vstmdb r1!, {d4-d5}
vmov s15, r0
vmov r0, s15
vmov s31, lr
vmov r12, s0
vmov r0, r1, d0
vmov d15, r0, r1
vmov s0, s1, r0, r1
vmov r2, r3, s30, s31
vmov.32 r0, d1[1]
vmov.32 d2[0], r3
vmov.f32 s0, #1.0
vmov.f32 s0, #-0.125
vmov.f32 s31, #31.0
vmov.f64 d1, #31.0
vmov.f64 d15, #-1.5
vmov.f32 s0, s1
vmov.f64 d0, d1
vadd.f32 s0, s1, s2
vadd.f64 d15, d14, d13
vsub.f32 s31, s30, s29
vsub.f64 d0, d1, d2
vmul.f32 s0, s1, s2
vmul.f64 d3, d4, d5
vdiv.f32 s0, s1, s2
vdiv.f64 d3, d4, d5
vnmul.f32 s0, s1, s2
vnmul.f64 d0, d1, d2
vneg.f32 s0, s1
vneg.f64 d6, d7
vabs.f32 s3, s4
vabs.f64 d0, d1
vsqrt.f32 s0, s1
vsqrt.f64 d8, d9
vmla.f32 s0, s1, s2
vmla.f64 d0, d1, d2
vmls.f32 s0, s1, s2
vmls.f64 d0, d1, d2
vnmla.f32 s0, s1, s2
vnmla.f64 d0, d1, d2
vnmls.f32 s0, s1, s2
vnmls.f64 d0, d1, d2
vfma.f32 s0, s1, s2
vfma.f64 d0, d1, d2
vfms.f32 s0, s1, s2
vfms.f64 d0, d1, d2
vfnma.f32 s0, s1, s2
vfnma.f64 d0, d1, d2
vfnms.f32 s0, s1, s2
vfnms.f64 d0, d1, d2
vcmp.f32 s0, s1
vcmpe.f32 s0, #0.0
vcmp.f64 d0, #0
vcmpe.f64 d0, d1
vmrs APSR_nzcv, fpscr
vmrs r0, fpscr
vmsr fpscr, r0
vcvt.s32.f32 s0, s1
vcvt.u32.f32 s0, s1
vcvt.s32.f64 s0, d1
vcvt.u32.f64 s0, d1
vcvtr.s32.f32 s0, s1
vcvtr.u32.f64 s0, d1
vcvt.f32.s32 s0, s1
vcvt.f32.u32 s0, s1
vcvt.f64.s32 d0, s1
vcvt.f64.u32 d0, s1
vcvt.f64.f32 d0, s1
vcvt.f32.f64 s0, d1
vcvt.s32.f32 s0, s0, #16
vcvt.u16.f32 s0, s0, #1
vcvt.f32.u16 s0, s0, #8
vcvt.f32.s32 s0, s0, #32
vcvt.f64.s32 d0, d0, #1
vcvt.u32.f64 d3, d3, #20
vcvta.s32.f32 s0, s1
vcvtn.u32.f32 s0, s1
vcvtp.s32.f64 s0, d1
vcvtm.u32.f64 s0, d1
vrinta.f32 s0, s1
vrintn.f64 d0, d1
vrintp.f32 s0, s1
vrintm.f64 d0, d1
vrintz.f32 s0, s1
vrintz.f64 d0, d1
vrintr.f32 s0, s1
vrintx.f64 d0, d1
vselgt.f32 s0, s1, s2
vseleq.f64 d0, d1, d2
vselvs.f32 s0, s1, s2
vselge.f64 d0, d1, d2
vmaxnm.f32 s0, s1, s2
vmaxnm.f64 d0, d1, d2
vminnm.f32 s0, s1, s2
vminnm.f64 d0, d1, d2
it gt
vmovgt.f32 s0, s1
ite eq
vaddeq.f32 s0, s1, s2
vldrne d0, [r0]
.word 0
.word 0
"#;

/// The instructions the decoder leaves unsupported on purpose: half precision.
fn vfp_unsupported_ok(mnem: &str) -> bool {
    mnem.starts_with("vcvtb") || mnem.starts_with("vcvtt")
}

fn vfp_check(name: &str, dir: &Path, asm: &str, stats: &mut Stats) {
    let src = dir.join(format!("{name}.s"));
    let obj = dir.join(format!("{name}.o"));
    std::fs::write(&src, asm).unwrap();
    let mut cmd = Command::new(GCC);
    cmd.args(["-mthumb", "-c", "-mcpu=cortex-m7", "-mfpu=fpv5-d16", "-o"])
        .arg(&obj)
        .arg(&src);
    run(&mut cmd);
    let text = run(Command::new(OBJDUMP).arg("-d").arg(&obj));
    check_listing(name, &text, stats);
}

/// Every floating-point instruction form, as assembled and disassembled by the toolchain.
#[test]
fn vfp_hand_assembly_matches_objdump() {
    if !have_toolchain() {
        return;
    }
    let dir = tmpdir("thumb_decode_vfp");
    let mut stats = Stats::default();
    vfp_check("vfp", &dir, VFP_ASM, &mut stats);
    let unsupported: Vec<_> = stats
        .unsupported
        .keys()
        .filter(|m| m.starts_with('v') && !vfp_unsupported_ok(m))
        .cloned()
        .collect();
    assert!(unsupported.is_empty(), "not decoded: {unsupported:?}");
    assert!(stats.total > 100);
    finish("vfp hand assembly", stats);
}

/// Pseudo-random encodings in the floating-point (coprocessor 10 and 11) space.
#[test]
fn vfp_random_encodings_match_objdump() {
    if !have_toolchain() {
        return;
    }
    let dir = tmpdir("thumb_decode_vfp_rand");
    let mut stats = Stats {
        lenient: true,
        any_unsupported: true,
        ..Stats::default()
    };
    let mut rng = Rng(0x5851_f42d_4c95_7f2d);
    let mut asm = String::from(".syntax unified\n.thumb\n.text\n");
    let mut decoded = 0;
    for i in 0..200_000 {
        let r = rng.next();
        let hw1 = if i % 8 == 0 {
            0xfe00 | ((r >> 16) & 0xff)
        } else {
            0xec00 | ((r >> 16) % 0x400)
        };
        let hw2 = (r & 0xf1ff) | 0x0a00;
        let bytes: Vec<u8> = [hw1 as u16, hw2 as u16].iter().flat_map(|h| h.to_le_bytes()).collect();
        if let Some(i) = decode(&bytes, 0, false)
            && matches!(i.op, Op::Vfp(_))
        {
            decoded += 1;
        }
        asm.push_str(&format!(".inst.w {:#010x}\n", (hw1 << 16) | hw2));
    }
    assert!(decoded > 25_000, "only {decoded} random encodings decode");
    vfp_check("vfp_rand", &dir, &asm, &mut stats);
    finish("random floating-point encodings", stats);
}

/// The float corpus compiled for the floating-point units of Cortex-M4, M7 and M33: every
/// floating-point instruction the compiler emits is decoded, as objdump prints it.
#[test]
fn vfp_compiled_c_matches_objdump() {
    if !have_toolchain() {
        return;
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus");
    let dir = tmpdir("thumb_decode_vfp_c");
    let mut stats = Stats::default();
    for (cpu, fpu) in [
        ("cortex-m4", "fpv4-sp-d16"),
        ("cortex-m7", "fpv5-d16"),
        ("cortex-m33", "fpv5-sp-d16"),
    ] {
        for file in ["float.c", "hardfp.c"] {
            for opt in ["-O0", "-O2", "-Os"] {
                let obj = dir.join(format!("{file}-{cpu}{opt}.o"));
                let mut cmd = Command::new(GCC);
                cmd.args(["-mthumb", "-mfloat-abi=hard", "-ffreestanding", "-c", "-I"])
                    .arg(src.join("include"))
                    .arg(format!("-mcpu={cpu}"))
                    .arg(format!("-mfpu={fpu}"))
                    .arg(opt)
                    .arg(src.join(file))
                    .arg("-o")
                    .arg(&obj);
                run(&mut cmd);
                let text = run(Command::new(OBJDUMP).arg("-d").arg(&obj));
                // Calls to other objects are not relocated: objdump shows their target as 0.
                let text: String = text
                    .lines()
                    .filter(|l| !l.contains("\t0 <"))
                    .map(|l| format!("{l}\n"))
                    .collect();
                check_listing(&format!("{file} {cpu}{opt}"), &text, &mut stats);
            }
        }
    }
    let unsupported: Vec<_> = stats
        .unsupported
        .keys()
        .filter(|m| m.starts_with('v'))
        .cloned()
        .collect();
    assert!(unsupported.is_empty(), "not decoded: {unsupported:?}");
    finish("floating-point C", stats);
}

/// What the architecture makes of a floating-point data-processing encoding (coprocessor 10 or
/// 11, bit 4 of the second halfword clear), written from the encoding tables independently of
/// the decoder: `T = 0` (`hw1` = 0xEExx, ARMv7-M ARM A6.4, with the FPv5 VRINTR / VRINTZ /
/// VRINTX of ARMv8-M) and `T = 1` (`hw1` = 0xFExx, the ARMv8-M additions VSEL, VMAXNM /
/// VMINNM, VRINT{A,N,P,M}, VCVT{A,N,P,M}, unconditional and so UNPREDICTABLE in an IT block).
/// `None` for an encoding the decoder must refuse: UNDEFINED (a double register d16-d31, which
/// no M-profile unit has; an unallocated opcode), UNPREDICTABLE (a should-be-zero bit set, more
/// fraction bits than the fixed-point size) or the half-precision conversions VCVTB / VCVTT,
/// left unsupported on purpose.  `Some(text)`: the instruction, in the decoder's syntax.
fn fp_data_processing(hw1: u32, hw2: u32, in_it: bool) -> Option<String> {
    assert!(hw2 & 0x0e10 == 0x0a00);
    let dbl = hw2 & 0x100 != 0;
    let ty = if dbl { "f64" } else { "f32" };
    let bit = |hw: u32, b: u32| (hw >> b) & 1;
    // A register from its 4-bit field and its extra bit: `Sx` is `field:extra`, `Dx` is
    // `extra:field`, and only d0-d15 exist.
    let reg = |field: u32, extra: u32, double: bool| {
        if double {
            (extra == 0).then(|| format!("d{field}"))
        } else {
            Some(format!("s{}", field << 1 | extra))
        }
    };
    let rd = |double: bool| reg((hw2 >> 12) & 15, bit(hw1, 6), double);
    let rn = |double: bool| reg(hw1 & 15, bit(hw2, 7), double);
    let rm = |double: bool| reg(hw2 & 15, bit(hw2, 5), double);
    let three = |name: &str| Some(format!("{name}.{ty} {}, {}, {}", rd(dbl)?, rn(dbl)?, rm(dbl)?));
    let two = |name: &str| Some(format!("{name}.{ty} {}, {}", rd(dbl)?, rm(dbl)?));
    let (op6, op7) = (bit(hw2, 6) == 1, bit(hw2, 7) == 1);
    if hw1 >> 8 == 0xfe {
        if in_it {
            return None;
        }
        return match (bit(hw1, 7), (hw1 >> 4) & 3) {
            (0, cc) if !op6 => three(&format!("vsel{}", ["eq", "vs", "ge", "gt"][cc as usize])),
            (1, 0) => three(if op6 { "vminnm" } else { "vmaxnm" }),
            (1, 3) if hw1 & 8 != 0 && op6 => {
                let rm_ = ["a", "n", "p", "m"][(hw1 & 3) as usize];
                if hw1 & 4 == 0 {
                    if op7 {
                        return None;
                    }
                    two(&format!("vrint{rm_}"))
                } else {
                    let sign = if op7 { "s" } else { "u" };
                    Some(format!("vcvt{rm_}.{sign}32.{ty} {}, {}", rd(false)?, rm(dbl)?))
                }
            }
            _ => None,
        };
    }
    assert_eq!(hw1 >> 8, 0xee);
    // opc1 is bits 23, 21 and 20 (bit 22 is D); opc2 bits 19-16; opc3 bits 7-6.
    match (bit(hw1, 7), (hw1 >> 4) & 3) {
        (0, 0) => three(if op6 { "vmls" } else { "vmla" }),
        (0, 1) => three(if op6 { "vnmla" } else { "vnmls" }),
        (0, 2) => three(if op6 { "vnmul" } else { "vmul" }),
        (0, 3) => three(if op6 { "vsub" } else { "vadd" }),
        (1, 0) if !op6 => three("vdiv"),
        (1, 0) => None,
        (1, 1) => three(if op6 { "vfnma" } else { "vfnms" }),
        (1, 2) => three(if op6 { "vfms" } else { "vfma" }),
        _ if !op6 => {
            // VMOV (immediate): bits 7 and 5 are (0).  VFPExpandImm(abcdefgh) is
            // (-1)^a * (16 + efgh) / 16 * 2^n, n = cd + 1 if b is 0, cd - 3 if b is 1.
            if op7 || bit(hw2, 5) == 1 {
                return None;
            }
            let imm8 = (hw1 & 15) << 4 | (hw2 & 15);
            let cd = ((imm8 >> 4) & 3) as i32;
            let n = if imm8 & 0x40 == 0 { cd + 1 } else { cd - 3 };
            let mag = f64::from(16 + (imm8 & 15)) / 16.0 * 2f64.powi(n);
            let v = if imm8 & 0x80 != 0 { -mag } else { mag };
            let text = if dbl {
                format!("{v:?}")
            } else {
                format!("{:?}", v as f32)
            };
            Some(format!("vmov.{ty} {}, #{text}", rd(dbl)?))
        }
        _ => match hw1 & 15 {
            0b0000 => two(if op7 { "vabs" } else { "vmov" }),
            0b0001 => two(if op7 { "vsqrt" } else { "vneg" }),
            0b0100 => two(if op7 { "vcmpe" } else { "vcmp" }),
            // VCMP with zero: bit 5 and bits 3-0 are (0).
            0b0101 if hw2 & 0x2f == 0 => Some(format!(
                "{}.{ty} {}, #0.0",
                if op7 { "vcmpe" } else { "vcmp" },
                rd(dbl)?
            )),
            0b0110 => two(if op7 { "vrintz" } else { "vrintr" }),
            0b0111 if !op7 => two("vrintx"),
            // VCVT between double and single: the destination has the other precision.
            0b0111 => {
                let (d, m) = (rd(!dbl)?, rm(dbl)?);
                Some(format!("vcvt.{}.{ty} {d}, {m}", if dbl { "f32" } else { "f64" }))
            }
            0b1000 => Some(format!(
                "vcvt.{ty}.{}32 {}, {}",
                if op7 { "s" } else { "u" },
                rd(dbl)?,
                rm(false)?
            )),
            // To or from fixed point (opc2 = 1 op 1 U): sx (bit 7) selects 32 bits, the
            // fraction bits are the size minus imm4:i, UNPREDICTABLE below zero.
            0b1010 | 0b1011 | 0b1110 | 0b1111 => {
                let size = if op7 { 32 } else { 16 };
                let imm = (hw2 & 15) << 1 | bit(hw2, 5);
                if imm > size {
                    return None;
                }
                let int = format!("{}{size}", if hw1 & 1 == 0 { "s" } else { "u" });
                let d = rd(dbl)?;
                let (to, from) = if hw1 & 4 != 0 {
                    (int, ty.to_string())
                } else {
                    (ty.to_string(), int)
                };
                Some(format!("vcvt.{to}.{from} {d}, {d}, #{}", size - imm))
            }
            // To integer: VCVT rounds towards zero, VCVTR as FPSCR says.
            0b1100 | 0b1101 => Some(format!(
                "vcvt{}.{}32.{ty} {}, {}",
                if op7 { "" } else { "r" },
                if hw1 & 1 != 0 { "s" } else { "u" },
                rd(false)?,
                rm(dbl)?
            )),
            // 001x: VCVTB / VCVTT (half precision, not modelled); 1001: unallocated.
            _ => None,
        },
    }
}

/// Every encoding of the floating-point data-processing class (`ee10 0b01` is
/// `vnmls.f64 d0, d0, d1`): the decoder accepts exactly what the architecture defines, with the
/// operation and registers the encoding tables give, and refuses the rest.
#[test]
fn vfp_data_processing_class_matches_the_encoding_tables() {
    let mut checked = 0usize;
    let mut accepted = 0usize;
    let mut bad = Vec::new();
    for hw1 in (0xee00..=0xeeffu32).chain(0xfe00..=0xfeff) {
        // Every second halfword with coprocessor 10 or 11 and bit 4 clear.
        for hw2 in (0..=0xffffu32).filter(|hw2| hw2 & 0x0e10 == 0x0a00) {
            for in_it in [false, true] {
                let bytes: Vec<u8> = [hw1 as u16, hw2 as u16].iter().flat_map(|h| h.to_le_bytes()).collect();
                let insn = decode(&bytes, 0, in_it).expect("a 32-bit encoding always decodes to something");
                let got = match insn.op {
                    Op::Vfp(_) => Some(insn.to_string()),
                    Op::Unsupported(_) => None,
                    ref op => Some(format!("not floating point: {op:?}")),
                };
                let want = fp_data_processing(hw1, hw2, in_it);
                checked += 1;
                accepted += usize::from(got.is_some());
                if got != want && bad.len() < 40 {
                    bad.push(format!(
                        "{hw1:04x} {hw2:04x} (in IT: {in_it}): decoder {got:?}, tables {want:?}"
                    ));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} encodings disagree:\n{}", bad.len(), bad.join("\n"));
    assert_eq!(checked, 2 * 512 * 0x1000);
    assert!(accepted > checked / 4, "only {accepted} of {checked} accepted");
}
