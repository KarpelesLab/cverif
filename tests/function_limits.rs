//! Per-function search limits (#312). A report must use each function's own limits,
//! including when some of the results come from the proof cache.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("function-limits")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn cverif(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
    cmd.current_dir(dir).args(["--json", "report.json"]);
    cmd
}

fn report(cmd: &mut Command) -> String {
    let path = cmd.get_current_dir().unwrap().join("report.json");
    let _ = fs::remove_file(&path);
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{cmd:?}\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    fs::read_to_string(path).unwrap()
}

fn entry<'a>(json: &'a str, name: &str) -> &'a str {
    let start = format!(r#"{{"name":"{name}","address":"#);
    json.lines()
        .find(|line| line.trim_start().starts_with(&start))
        .unwrap_or_else(|| panic!("no result for {name} in {json}"))
}

fn check_limits(entry: &str, steps: u64, depth: u64, paths: u64, work: u64, time: u64) {
    let limits = entry
        .split_once("\"limits\":{")
        .and_then(|(_, tail)| tail.split_once('}'))
        .unwrap_or_else(|| panic!("missing limits in {entry}"))
        .0;
    for (name, value) in [
        ("max_steps", steps),
        ("max_depth", depth),
        ("max_paths", paths),
        ("work_limit", work),
        ("time_limit", time),
    ] {
        let field = format!("\"{name}\":{value}");
        assert!(
            limits.split(',').any(|part| part == field),
            "expected {field} in {entry}"
        );
    }
}

// Append the second function from #312 to the display example from #311. Use the
// same GCC 16.2.1 -Os assembly as the report, independent of the installed compiler.
const SOURCE: &str = concat!(
    include_str!("corpus/draw/draw.c"),
    r#"
unsigned total(const unsigned *values)
{
    unsigned sum = 0;
    for (unsigned i = 0; i < 64; i++) {
        sum += values[i];
    }
    return sum;
}
"#
);

const ASSEMBLY: &str = concat!(
    include_str!("corpus/draw/draw.s"),
    r#"
    .text
    .align 1
    .global total
    .syntax unified
    .thumb
    .thumb_func
    .type total, %function
total:
    subs r2, r0, #4
    add r3, r0, #252
    movs r0, #0
.Lsum:
    ldr r1, [r2, #4]!
    cmp r2, r3
    add r0, r0, r1
    bne .Lsum
    bx lr
    .size total, .-total
"#
);

#[test]
fn draw_and_total_are_proved_in_one_report() {
    let dir = dir("display");
    fs::write(dir.join("sample.c"), SOURCE).unwrap();
    fs::write(dir.join("sample.s"), ASSEMBLY).unwrap();
    let mut gcc = Command::new("arm-none-eabi-gcc");
    gcc.args(["-mcpu=cortex-m3", "-mthumb", "-c"])
        .arg(dir.join("sample.s"))
        .arg("-o")
        .arg(dir.join("sample.o"));
    if toolchain::compile_or_skip(&mut gcc, "display and sum").is_none() {
        return;
    }
    let json = report(
        cverif(&dir)
            .args(["-j", "1", "--merge-only", "--no-joins", "--max-depth", "10"])
            .args([
                "--time-limit",
                "30",
                "--memory-limit",
                "650M",
                "--work-limit",
                "2400000",
            ])
            .args(["--max-steps", "20000", "--function-limits", "draw:max-steps=120"])
            .args(["sample.o", "sample.c"]),
    );
    for (name, steps) in [("draw", 120), ("total", 20_000)] {
        let result = entry(&json, name);
        assert!(result.contains("\"status\":\"proved\""), "{result}");
        assert!(result.contains("\"unconditional\":true"), "{result}");
        assert!(result.contains("\"undefined_paths\":0"), "{result}");
        check_limits(result, steps, 10, 2000, 2_400_000, 30);
    }
    assert!(
        json.contains("\"binary_coverage\": {\n    \"proved\": 160,\n    \"total\": 160,"),
        "{json}"
    );
}

// Two independent functions. Both finish in a few steps, neither in a single step.
fn pair_dir(name: &str) -> PathBuf {
    let dir = dir(name);
    // adds r0, #1; bx lr / subs r0, #1; bx lr
    fs::write(dir.join("pair.bin"), [1, 0x30, 0x70, 0x47, 1, 0x38, 0x70, 0x47]).unwrap();
    fs::write(dir.join("pair.nm"), "10000 4 T inc\n10004 4 T dec\n").unwrap();
    fs::write(
        dir.join("pair.c"),
        "unsigned inc(unsigned x) { return x + 1; }\nunsigned dec(unsigned x) { return x - 1; }\n",
    )
    .unwrap();
    dir
}

fn pair(dir: &Path) -> Command {
    let mut cmd = cverif(dir);
    cmd.args([
        "--cpu",
        "cortex-m3",
        "--base",
        "0x10000",
        "--symbols",
        "pair.nm",
        "pair.bin",
    ]);
    cmd
}

#[test]
fn repeated_settings_combine_and_override_the_global_limits_in_either_order() {
    let dir = pair_dir("repeat");
    let json = report(
        pair(&dir)
            .args(["--function-limits", "inc:max-depth=9,max-steps=120"])
            .args(["--max-steps", "1", "--max-depth", "7", "--max-paths", "1200"])
            .args(["--time-limit", "42", "--work-limit", "200000"])
            .args(["--function-limits", "inc:max-paths=17,time-limit=30"])
            .args(["--function-limits", "dec:work-limit=300000", "pair.c"]),
    );
    let inc = entry(&json, "inc");
    let dec = entry(&json, "dec");
    check_limits(inc, 120, 9, 17, 200_000, 30);
    check_limits(dec, 1, 7, 1200, 300_000, 42);
    assert!(inc.contains("\"status\":\"proved\""), "{inc}");
    assert!(
        dec.contains("\"status\":\"bounded\"") && dec.contains("--max-steps 1)"),
        "{dec}"
    );
}

#[test]
fn a_rust_export_with_colons_keeps_its_full_name() {
    let dir = pair_dir("rust");
    fs::write(dir.join("pair.nm"), "10000 4 T one::two\n10004 4 T dec\n").unwrap();
    fs::write(
        dir.join("pair.rs"),
        r#"#![no_std]
        #[unsafe(export_name = "one::two")]
        pub extern "C" fn add(x: u32) -> u32 { x.wrapping_add(1) }
        "#,
    )
    .unwrap();
    let json = report(pair(&dir).args([
        "--only",
        "one::two",
        "--function-limits",
        "one::two:max-steps=120",
        "pair.rs",
    ]));
    let result = entry(&json, "one::two");
    assert!(result.contains("\"status\":\"proved\""), "{result}");
    check_limits(result, 120, 40, 2000, 500_000, 300);
}

#[test]
fn cache_keys_use_the_limits_of_each_function() {
    let dir = pair_dir("cache");
    // Neither a proof nor a bounded result may be reused under a different step limit.
    for (setting, status, cached, other_cached) in [
        ("max-steps=120", "proved", false, false),
        ("max-steps=1", "bounded", false, true),
        ("max-steps=110", "proved", false, true),
        ("max-steps=1", "bounded", true, true),
        ("max-steps=120", "proved", true, true),
        ("max-depth=17", "proved", false, true),
        ("max-paths=2500", "proved", false, true),
        ("time-limit=60", "proved", false, true),
        ("work-limit=200000", "proved", false, true),
    ] {
        let json = report(pair(&dir).args(["--cache", "cache", "--max-steps", "120"]).args([
            "--function-limits",
            &format!("inc:{setting}"),
            "pair.c",
        ]));
        let inc = entry(&json, "inc");
        let dec = entry(&json, "dec");
        assert!(inc.contains(&format!("\"status\":\"{status}\"")), "{inc}");
        assert_eq!(inc.contains("\"cached\":true"), cached, "{setting}: {inc}");
        if cached {
            let steps = setting.strip_prefix("max-steps=").unwrap().parse().unwrap();
            check_limits(inc, steps, 40, 2000, 500_000, 300);
        }
        assert!(dec.contains("\"status\":\"proved\""), "{dec}");
        assert_eq!(dec.contains("\"cached\":true"), other_cached, "{dec}");
    }
}

fn rejected(cmd: &mut Command, reason: &str) {
    let out = cmd.output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{cmd:?}\n{err}");
    assert!(err.contains("--function-limits") && err.contains(reason), "{err}");
    assert!(!cmd.get_current_dir().unwrap().join("report.json").exists());
}

#[test]
fn a_name_must_select_exactly_one_source_function() {
    let dir = pair_dir("names");
    rejected(
        pair(&dir).args(["--function-limits", "missing:max-steps=1", "pair.c"]),
        "unmatched name 'missing'",
    );
    rejected(
        pair(&dir).args(["--only", "inc", "--function-limits", "dec:max-steps=1", "pair.c"]),
        "unmatched name 'dec'",
    );
    let mut cmd = pair(&dir);
    fs::write(dir.join("pair.nm"), "10000 4 t local\n10004 4 t local\n").unwrap();
    fs::write(dir.join("a.c"), "static unsigned local(unsigned x) { return x + 1; }\n").unwrap();
    fs::write(dir.join("b.c"), "static unsigned local(unsigned x) { return x - 1; }\n").unwrap();
    rejected(
        cmd.args(["--function-limits", "local:max-steps=1", "a.c", "b.c"]),
        "ambiguous source function 'local'",
    );
}

/// A single definition can be emitted at more than one address.
#[test]
fn one_override_covers_both_machine_copies() {
    let dir = dir("copies");
    fs::write(dir.join("pair.bin"), [1, 0x30, 0x70, 0x47].repeat(2)).unwrap();
    fs::write(dir.join("pair.nm"), "10000 4 T inc\n10004 4 T inc\n").unwrap();
    fs::write(dir.join("pair.c"), "unsigned inc(unsigned x) { return x + 1; }\n").unwrap();
    let json = report(pair(&dir).args(["--function-limits", "inc:max-steps=1", "pair.c"]));
    for name in ["inc", "inc @ 0x10004"] {
        let result = entry(&json, name);
        check_limits(result, 1, 40, 2000, 500_000, 300);
        assert!(
            result.contains("\"status\":\"bounded\"") && result.contains("--max-steps 1)"),
            "{result}"
        );
    }
}

#[test]
fn each_budget_bounds_only_the_selected_function() {
    let dir = dir("bounds");
    // cmp r0, #0; beq 1f; adds r0, #1; 1: bx lr / subs r0, #1; bx lr
    let code = [0x2800u16, 0xd000, 0x3001, 0x4770, 0x3801, 0x4770];
    let bytes: Vec<u8> = code.into_iter().flat_map(u16::to_le_bytes).collect();
    fs::write(dir.join("pair.bin"), bytes).unwrap();
    fs::write(dir.join("pair.nm"), "10000 8 T inc\n10008 4 T dec\n").unwrap();
    fs::write(
        dir.join("pair.c"),
        "unsigned inc(unsigned x) { if (x != 0) ++x; return x; }\n\
         unsigned dec(unsigned x) { return x - 1; }\n",
    )
    .unwrap();
    for (setting, reason) in [
        ("inc:max-steps=1", "step limit"),
        ("inc:max-depth=0", "0 branches per path"),
        ("inc:max-paths=1", "path limit"),
        ("inc:work-limit=1", "work limit"),
        ("inc:time-limit=0", "time limit"),
    ] {
        let json = report(pair(&dir).args(["--no-merge", "--no-joins", "-j", "2"]).args([
            "--function-limits",
            setting,
            "pair.c",
        ]));
        let inc = entry(&json, "inc");
        let dec = entry(&json, "dec");
        assert!(
            inc.contains("\"status\":\"bounded\"") && inc.contains(reason),
            "{setting}: {inc}"
        );
        assert!(dec.contains("\"status\":\"proved\""), "{setting}: {dec}");
    }
}
