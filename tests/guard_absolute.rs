//! cverif issue #272: a firmware built with the stack protector whose linker script gives
//! `__stack_chk_guard` its address (an absolute symbol at the top of the stack, in no section
//! of the image: the legacy Trezor One script), and the false differences reported at the
//! canary check of `oledRefresh` in two of its callers:
//!
//! ```text
//! MISMATCH fsm_msgRebootToBootloader  binary calls __stack_chk_fail where the source is calling explicit_bzero
//! MISMATCH protectPinUiCallback       binary omits the source's 4-byte write to the volatile object at 0x40020418
//! ```
//!
//! The guard's kind of symbol is not what made them: the same program with the guard as an
//! ordinary object got the same two lines.  `oledRefresh` ends in a sibling call with its
//! check before it, the callers' source follows it, and each caller has a local that a call
//! made before `oledRefresh` was given.  The frame a function releases before its last call
//! is its own: an object of its caller's frame that the callee can reach does not keep it.
//! It was counted as if it did.
//!
//! The kind of symbol did matter in another form of the same script: where the linker types
//! the absolute symbol as an object (`__stack_chk_guard = 0x2001fff8;` beside the definition
//! in C), the loader dropped it and the image had no guard at all.
//!
//! Needs `arm-none-eabi-gcc` and the GNU ARM binary utilities; skipped without.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const CC: &str = "arm-none-eabi-gcc";
const TARGET: [&str; 2] = ["-mthumb", "-mcpu=cortex-m3"];
/// (`-g`: the unit's options are recorded, so the protector is part of what its source means.)
const FLAGS: [&str; 3] = ["-Os", "-fstack-protector-all", "-g"];

/// Where the script puts the guard: eight bytes below the end of the RAM.
const GUARD: u32 = 0x2001_fff8;

/// The line of the script that gives the guard its address.
const GUARD_LINE: &str = "__stack_chk_guard = _ram_end - 8;\n";

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/guard_absolute")
        .join(name)
}

fn unique(ext: &str) -> PathBuf {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("guard_absolute");
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!(
        "{}-{}.{ext}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Can the firmware be built here?  (A `skipping` line is printed when not.)
fn have() -> bool {
    if let Some(why) = toolchain::arm_link_missing() {
        eprintln!("skipping {CC}: {why}");
        return false;
    }
    toolchain::available(CC, &TARGET, "the firmware of issue #272")
}

/// The linker script of the corpus (with the line ends of the repository, whatever the
/// checkout made of them).
fn script() -> String {
    let text = std::fs::read_to_string(corpus("fw.ld")).unwrap().replace("\r\n", "\n");
    assert_eq!(text.matches(GUARD_LINE).count(), 1, "the script's line for the guard");
    text
}

/// Where the guard is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Guard {
    /// At the address the linker script gives it from another of its symbols, in no
    /// section: the corpus's script, which is the legacy Trezor One's (GNU ld 2.47 leaves
    /// the symbol without a type).
    Script,
    /// At the same address, which the script writes as a number (GNU ld 2.47 keeps the
    /// type of the definition in `fw.c`: an absolute symbol typed as an object).
    Number,
    /// At the same address, which the script takes from the memory region (GNU ld 2.47
    /// makes it an object of a section it does not lie in).
    Region,
    /// At the same address, an absolute symbol typed as an object by the assembler,
    /// whatever the linker.
    Absolute,
    /// The object `fw.c` defines, in `.bss`.
    Object,
    /// A word inside the array `table` of `fw.c`, by the linker script.
    InTable,
    /// A constant in read-only memory, defined in assembly.
    ReadOnly,
    /// A function, defined in assembly.
    Function,
}

/// The guards that are a word of their own, at the top of the stack or in `.bss`.
const WORDS: [Guard; 5] = [
    Guard::Script,
    Guard::Number,
    Guard::Region,
    Guard::Absolute,
    Guard::Object,
];

impl Guard {
    /// Is the guard defined outside `fw.c`, by the assembly `firmware` adds?
    fn elsewhere(self) -> bool {
        matches!(self, Guard::Absolute | Guard::ReadOnly | Guard::Function)
    }
}

/// The assembly the compiler makes of `fw.c`, for a firmware with its guard at `guard`.
fn assembly(flags: &[&str], guard: Guard) -> String {
    let asm = unique("s");
    let out = Command::new(CC)
        .args(TARGET)
        .args(["-std=gnu11", "-w", "-S"])
        .args(flags)
        .args(guard.elsewhere().then_some("-DGUARD_ELSEWHERE"))
        .arg(corpus("fw.c"))
        .arg("-o")
        .arg(&asm)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = std::fs::read_to_string(&asm).unwrap();
    let _ = std::fs::remove_file(&asm);
    text
}

/// The firmware: the assembly `text` of `fw.c`, linked with `gpio.c` and `rt.c` by the
/// corpus's script, the guard where `guard` says.
fn firmware(text: &str, guard: Guard) -> Image {
    let asm = unique("s");
    let extra = match guard {
        Guard::Absolute => {
            "\t.global\t__stack_chk_guard\n\t.type\t__stack_chk_guard, %object\n\t.size\t__stack_chk_guard, 4\n\
                            \t.set\t__stack_chk_guard, 0x2001fff8\n"
        }
        Guard::ReadOnly => {
            "\t.section\t.rodata\n\t.align\t2\n\t.global\t__stack_chk_guard\n\t.type\t__stack_chk_guard, %object\n\
                            \t.size\t__stack_chk_guard, 4\n__stack_chk_guard:\n\t.word\t0x5a5a5a5a\n"
        }
        Guard::Function => {
            "\t.text\n\t.align\t2\n\t.global\t__stack_chk_guard\n\t.thumb_func\n\t.type\t__stack_chk_guard, %function\n\
                            __stack_chk_guard:\n\tbx\tlr\n\tnop\n\t.size\t__stack_chk_guard, .-__stack_chk_guard\n"
        }
        _ => "",
    };
    std::fs::write(&asm, format!("{text}{extra}")).unwrap();
    let ld = unique("ld");
    let script = match guard {
        Guard::Script => script(),
        Guard::Number => script().replace(GUARD_LINE, "__stack_chk_guard = 0x2001fff8;\n"),
        Guard::Region => script().replace(GUARD_LINE, "__stack_chk_guard = ORIGIN(ram) + LENGTH(ram) - 8;\n"),
        Guard::InTable => script().replace(GUARD_LINE, "__stack_chk_guard = table + 4;\n"),
        Guard::Absolute | Guard::Object | Guard::ReadOnly | Guard::Function => script().replace(GUARD_LINE, ""),
    };
    std::fs::write(&ld, script).unwrap();
    let mut objs = Vec::new();
    for (src, flags) in [
        (asm.clone(), &[][..]),
        (corpus("gpio.c"), &["-Os", "-g"][..]),
        (corpus("rt.c"), &["-Os", "-g"][..]),
    ] {
        let obj = unique("o");
        let out = cc_cache::output(
            Command::new(CC)
                .args(TARGET)
                .args(["-std=gnu11", "-w", "-c"])
                .args(flags)
                .arg(&src)
                .arg("-o")
                .arg(&obj),
        )
        .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        objs.push(obj);
    }
    let elf = unique("elf");
    let out = Command::new(CC)
        .args(TARGET)
        .arg("-nostdlib")
        .arg(format!("-Wl,-T,{}", ld.display()))
        .args(&objs)
        .arg("-o")
        .arg(&elf)
        .output()
        .unwrap();
    assert!(out.status.success(), "link: {}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&std::fs::read(&elf).unwrap()).expect("load ELF");
    for f in objs.iter().chain([&asm, &ld, &elf]) {
        let _ = std::fs::remove_file(f);
    }
    image
}

/// Which sources are given, and how calls are compared.
#[derive(Clone, Copy, Debug)]
enum Run {
    /// `fw.c`, calls compared as calls (the default).
    Calls,
    /// `fw.c`, every callee with a source followed (`--no-modular`; what cverif comes to by
    /// itself where comparing calls fails): `oled_refresh` is, its own callees are not.
    Followed,
    /// `fw.c` and `gpio.c`, every callee with a source followed: the last call of
    /// `oled_refresh` too, whose body is a store to a volatile object.
    FollowedAll,
}

const RUNS: [Run; 3] = [Run::Calls, Run::Followed, Run::FollowedAll];

/// The results of the functions of `fw.c`.
fn check(image: &Image, run: Run) -> Report {
    let mut srcs = vec![corpus("fw.c")];
    if matches!(run, Run::FollowedAll) {
        srcs.push(corpus("gpio.c"));
    }
    let prog = cverif::c::parse_files(&srcs, &cverif::c::Options::for_image(image)).expect("parse C");
    let mut opts = Options::default();
    opts.work_limit = 30_000;
    opts.time_limit = std::time::Duration::from_secs(3600);
    opts.jobs = 2;
    opts.modular = matches!(run, Run::Calls);
    let mut r = verify(&prog, image, &opts);
    r.funcs.retain(|f| f.library.is_none());
    r
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {:?} {}: {} {:?}\n", f.status, f.name, f.status.detail(), f.assumes))
        .collect()
}

fn func<'a>(r: &'a Report, name: &str) -> &'a cverif::verify::FuncReport {
    (r.funcs.iter())
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no {name} in\n{}", describe(r)))
}

fn function_span(text: &str, func: &str) -> (usize, usize) {
    let start = text.find(&format!("\n{func}:\n")).expect("function in the assembly") + 1;
    let end = start + text[start..].find("\t.size\t").expect("end of function");
    (start, end)
}

/// The text of function `func` in GCC's assembly output changed by `edit`.
fn in_function(text: &str, func: &str, edit: impl Fn(&str) -> String) -> String {
    let (start, end) = function_span(text, func);
    format!("{}{}{}", &text[..start], edit(&text[start..end]), &text[end..])
}

/// Replace the `nth` (from 0) occurrence of `from` with `to`.
fn replace_nth(text: &str, from: &str, to: &str, nth: usize) -> String {
    let (at, _) = text
        .match_indices(from)
        .nth(nth)
        .unwrap_or_else(|| panic!("no {from:?} #{nth} in\n{text}"));
    format!("{}{to}{}", &text[..at], &text[at + from.len()..])
}

/// The lines of the canary check of `f` (split in lines): from the load of the guard's
/// address (`ldr r3, .L..`) to the label the check's branch over `bl __stack_chk_fail`
/// goes to, both included.
fn check_span(lines: &[&str]) -> (usize, usize) {
    let at = (lines.iter())
        .position(|l| *l == "\tbl\t__stack_chk_fail")
        .unwrap_or_else(|| panic!("no call of __stack_chk_fail in\n{}", lines.join("\n")));
    let start = (0..at)
        .rev()
        .find(|&i| lines[i].starts_with("\tldr\tr3, .L"))
        .unwrap_or_else(|| panic!("no load of the guard's address in\n{}", lines.join("\n")));
    let label = (start..at)
        .find_map(|i| lines[i].strip_prefix("\tbeq\t"))
        .unwrap_or_else(|| panic!("no branch over the call in\n{}", lines.join("\n")));
    let end = (at + 1..lines.len())
        .find(|&i| lines[i] == format!("{label}:"))
        .unwrap_or_else(|| panic!("no label {label} after the call in\n{}", lines.join("\n")));
    (start, end)
}

/// The index of the first line of `lines` from `from` on that starts with `prefix`.
fn line_at(lines: &[&str], from: usize, prefix: &str) -> usize {
    (from..lines.len())
        .find(|&i| lines[i].starts_with(prefix))
        .unwrap_or_else(|| panic!("no {prefix:?} in\n{}", lines.join("\n")))
}

/// `f`, whose canary check comes after its last call `bl callee` (and before the frame is
/// released by `add sp` and `pop {.., pc}`), with the check first and the call made as a
/// sibling call after the frame is released; as it is where the compiler made it so.
fn sibling(f: &str, callee: &str) -> String {
    if f.contains(&format!("\n\tb\t{callee}\n")) {
        return f.to_string();
    }
    let lines: Vec<&str> = f.lines().collect();
    let call = format!("\tbl\t{callee}");
    let c = (lines.iter())
        .rposition(|l| **l == call)
        .unwrap_or_else(|| panic!("no {call:?} in\n{f}"));
    let (start, end) = check_span(&lines);
    assert!(c < start, "the check comes before {call:?} in\n{f}");
    let add = line_at(&lines, end, "\tadd\tsp, sp, #");
    let pop = line_at(&lines, end, "\tpop\t{");
    let mut out: Vec<String> = lines[..c].iter().map(|l| l.to_string()).collect();
    out.extend(lines[c + 1..=end].iter().map(|l| l.to_string()));
    out.extend((end + 1..add).map(|i| lines[i].to_string()));
    out.push(lines[add].to_string());
    out.push(lines[pop].replace("pc}", "lr}"));
    out.push(format!("\tb\t{callee}"));
    out.extend(lines[pop + 1..].iter().map(|l| l.to_string()));
    out.join("\n") + "\n"
}

/// `f` with its canary check moved to just before the line `line`.
fn check_before(f: &str, line: &str) -> String {
    let lines: Vec<&str> = f.lines().collect();
    let (start, end) = check_span(&lines);
    let a = (lines.iter())
        .rposition(|l| *l == line)
        .unwrap_or_else(|| panic!("no {line:?} in\n{f}"));
    assert!(a < start, "the check comes before {line:?} in\n{f}");
    let mut out: Vec<String> = lines[..a].iter().map(|l| l.to_string()).collect();
    out.extend(lines[start..=end].iter().map(|l| l.to_string()));
    out.extend(lines[a..start].iter().map(|l| l.to_string()));
    out.extend(lines[end + 1..].iter().map(|l| l.to_string()));
    out.join("\n") + "\n"
}

/// `f` with the branch of its canary check over `bl __stack_chk_fail` removed: the handler
/// is called whatever the guard holds.
fn check_always_fails(f: &str) -> String {
    let lines: Vec<&str> = f.lines().collect();
    let at = (lines.iter())
        .position(|l| *l == "\tbl\t__stack_chk_fail")
        .unwrap_or_else(|| panic!("no call of __stack_chk_fail in\n{f}"));
    let b = (0..at)
        .rev()
        .find(|&i| lines[i].starts_with("\tbeq\t"))
        .unwrap_or_else(|| panic!("no branch before the call in\n{f}"));
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    out[b] = "\tnop".to_string();
    out.join("\n") + "\n"
}

/// The assembly of `fw.c` with the checks of `oled_refresh`, `finish`, `finish_mark` and
/// `finish_slot` before their last calls, made as sibling calls: the shape of the Trezor
/// build (GCC 13; GCC 16 makes it by itself), whichever this compiler chose.
fn shaped(text: &str) -> String {
    let t = in_function(text, "oled_refresh", |f| sibling(f, "gpio_clear"));
    let t = in_function(&t, "finish", |f| sibling(f, "wipe"));
    let t = in_function(&t, "finish_mark", |f| sibling(f, "mark"));
    in_function(&t, "finish_slot", |f| sibling(f, "mark_slot"))
}

type Edit = Box<dyn Fn(&str) -> String>;

/// The functions of `fw.c` that are part of the issue's program and of its variations.
/// (Not `slot_fill`, which leaves the address of a local in its caller's object: by itself
/// it is not proved where its callee is followed, whatever the guard.)
const ALL: [&str; 21] = [
    "oled_refresh",
    "reboot",
    "reboot_to_bootloader",
    "pin_ui",
    "finish",
    "finish_key",
    "oled_status",
    "status_ui",
    "oled_block",
    "block_ui",
    "mark",
    "finish_mark",
    "mark_ui",
    "slot_set",
    "slot_ui",
    "mark_slot",
    "finish_slot",
    "stale_ui",
    "set_table",
    "poke",
    "put_record",
];

/// The guard is found where the firmware's script puts it, whatever kind of symbol the
/// linker made of it (none, an object's with no section, an object's in a section the
/// address is not in), and a firmware with it gets what the same firmware with the guard as
/// an object of `.bss` gets: every function proved, however its calls are compared.
///
/// That includes the two functions of the issue, `reboot_to_bootloader` and `pin_ui`, whose
/// source follows `oled_refresh` after a call was given one of their locals: its check comes
/// before its last call, a sibling call, which their own frames outlive.  (Before the fix,
/// with either guard: `MISMATCH reboot_to_bootloader: binary calls __stack_chk_fail where
/// the source is calling gpio_clear`, and with `gpio.c` followed too the two lines of the
/// issue, `... where the source is calling wipe` and `MISMATCH pin_ui: binary omits the
/// source's 4-byte write to the volatile object at 0x40020418`.)  So does `finish_key`,
/// whose callee gives the caller's own buffer to its last call, `mark_ui`, where that last
/// call has a source and is followed too, and `stale_ui`, whose object given to it holds
/// the address of a local of a function that has returned.
///
/// And where the script's symbol is typed as an object with no section, the image was
/// taken to have no guard at all: every function whose check can fail was a `MISMATCH`
/// (`binary loops for ever where the source does not`, the handler's own loop).
///
/// Nothing is assumed of the guard for any of it: with the options not recorded, the same
/// calls of `__stack_chk_fail` are not proved.
#[test]
fn guard_given_by_the_linker_script() {
    if !have() {
        return;
    }
    for guard in WORDS {
        let text = assembly(&FLAGS, guard);
        for edit in ["as compiled", "the check before the sibling call"] {
            let text = if edit == "as compiled" {
                text.clone()
            } else {
                shaped(&text)
            };
            let image = firmware(&text, guard);
            let sym = image.object("__stack_chk_guard").expect("the guard's symbol");
            let in_a_section =
                (image.segments.iter()).any(|s| sym.addr >= s.addr && sym.addr - s.addr < s.data.len() as u32);
            if guard == Guard::Object {
                assert!(in_a_section, "the object is in a section");
            } else {
                assert_eq!(sym.addr, GUARD, "{guard:?}: where the guard is put");
                assert!(!in_a_section, "{guard:?}: the guard is in no section");
            }
            for run in RUNS {
                let r = check(&image, run);
                for name in ALL {
                    let f = func(&r, name);
                    assert_eq!(
                        f.status,
                        Status::Proved,
                        "{edit}, {guard:?}, {run:?}: {name}\n{}",
                        describe(&r)
                    );
                    assert!(
                        f.assumes.is_empty(),
                        "{edit}, {guard:?}, {run:?}: {name}\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
    // Without the options, whether the check is part of the build is not known: the call of
    // the handler is accepted for what the options ask, not for what the guard is.
    let flags = [FLAGS[0], FLAGS[1]];
    for guard in [Guard::Script, Guard::Absolute] {
        let image = firmware(&shaped(&assembly(&flags, guard)), guard);
        let r = check(&image, Run::Followed);
        for name in ["reboot", "reboot_to_bootloader", "pin_ui", "finish_key", "poke"] {
            assert!(
                matches!(&func(&r, name).status, Status::Inconclusive(d) if d.contains("whether a stack protector is part of the build is not known")),
                "{guard:?}: {name} without options\n{}",
                describe(&r)
            );
        }
    }
}

/// Wrong binaries in the same shape are still differences, with the guard the script
/// defines, with an absolute symbol typed as an object and with the object of `.bss`, the
/// callees of `oled_refresh` followed or not:
/// - `oled_refresh` calls the handler whatever the guard holds (a path on which the guard
///   cannot have changed);
/// - its check reads another word than the guard;
/// - its check comes before a call that is not its last;
/// - `reboot_to_bootloader` does not make the call the source makes after `oled_refresh`;
/// - `oled_status` checks before its last call, which can reach an object of its own frame
///   that an earlier call was given: that frame cannot be released there, whatever its
///   caller's locals;
/// - `oled_block` checks before its last call, which is given an object of its own frame;
/// - `slot_fill` checks before its last call, which the source follows and which finds an
///   object of `slot_fill`'s own frame in the object of its caller it is given (no function
///   that follows it is proved, and `slot_fill` itself is not either);
/// - `poke` and `put_record`, whose stores may or may not change the guard, call the handler
///   whatever it holds.
#[test]
fn wrong_checks_are_still_differences() {
    if !have() {
        return;
    }
    let followers = ["reboot", "reboot_to_bootloader", "pin_ui"];
    // (What is done to the binary, the functions it makes a difference in whatever the run,
    // those it makes one in where they follow the function changed, and the edit.)
    let mutants: [(&str, &[&str], &[&str], Edit); 8] = [
        (
            "the handler called whatever the guard",
            &["oled_refresh"],
            &followers,
            Box::new(|t: &str| in_function(t, "oled_refresh", check_always_fails)),
        ),
        (
            "another word checked in place of the guard",
            &["oled_refresh"],
            &followers,
            Box::new(|t: &str| {
                in_function(t, "oled_refresh", |f| {
                    replace_nth(f, "\t.word\t__stack_chk_guard\n", "\t.word\tother_guard\n", 0)
                })
            }),
        ),
        (
            "the check before a call that is not the last",
            &["oled_refresh"],
            &followers,
            Box::new(|t: &str| in_function(t, "oled_refresh", |f| check_before(f, "\tbl\tgpio_set"))),
        ),
        (
            "the call after oled_refresh not made",
            &["reboot_to_bootloader"],
            &[],
            Box::new(|t: &str| in_function(t, "reboot_to_bootloader", |f| replace_nth(f, "\tbl\twipe\n", "", 0))),
        ),
        (
            "the check before a call that can reach an object of the function's own frame",
            &["oled_status"],
            &["status_ui"],
            Box::new(|t: &str| in_function(t, "oled_status", |f| check_before(f, "\tbl\tgpio_clear"))),
        ),
        (
            "the check before a call given an object of the function's own frame",
            &["oled_block"],
            &["block_ui"],
            Box::new(|t: &str| in_function(t, "oled_block", |f| check_before(f, "\tbl\tspi_block"))),
        ),
        (
            "the check before a followed call that finds an object of the function's own frame in its caller's",
            &[],
            &["slot_ui"],
            Box::new(|t: &str| in_function(t, "slot_fill", |f| check_before(f, "\tbl\tslot_set"))),
        ),
        (
            "the handler called whatever a store through a pointer did",
            &["poke", "put_record"],
            &[],
            Box::new(|t: &str| {
                let t = in_function(t, "poke", check_always_fails);
                in_function(&t, "put_record", check_always_fails)
            }),
        ),
    ];
    for guard in [Guard::Script, Guard::Absolute, Guard::Object] {
        let text = shaped(&assembly(&FLAGS, guard));
        for (name, own, following, edit) in &mutants {
            let edited = edit(&text);
            assert_ne!(edited, text, "{name}: the edit changed nothing");
            let image = firmware(&edited, guard);
            for run in RUNS {
                let r = check(&image, run);
                // (A caller that compares the call of the function as a call does not see
                // its code: it is that function's own result that says so.)
                let victims = own
                    .iter()
                    .chain(following.iter().filter(|_| !matches!(run, Run::Calls)));
                for victim in victims {
                    assert!(
                        matches!(func(&r, victim).status, Status::Mismatch(_)),
                        "{name}, {guard:?}, {run:?}: {victim}\n{}",
                        describe(&r)
                    );
                }
                if own.is_empty() {
                    assert_ne!(
                        func(&r, "slot_fill").status,
                        Status::Proved,
                        "{name}, {guard:?}, {run:?}\n{}",
                        describe(&r)
                    );
                }
            }
        }
    }
}

/// A symbol named `__stack_chk_guard` that is not a word of its own.  The code reads the
/// guard at the address the linker gave the name, whatever defines it, and cverif takes
/// nothing else from the name: the bytes there are memory like any other, on both sides.
/// - Inside a larger object (the script puts it over the second word of `table`): the store
///   of `set_table` may change it, the binary's check then fails, and that is what the build
///   means (the source's store changed the guard's bytes too): proved.  A binary that calls
///   the handler whatever the guard is a difference.
/// - In read-only memory: the bytes never change, so no check can fail and nothing has to
///   be accepted: proved; the handler called whatever the guard is a difference.
/// - A function: no object of that name, so the image is taken to have no guard and no
///   protector, and a call of the handler is a difference wherever the binary can make one.
///   It cannot here either (the bytes are code, which does not change): proved, and the
///   handler called whatever the guard is a difference.
#[test]
fn guard_that_is_not_a_word_of_its_own() {
    if !have() {
        return;
    }
    for guard in [Guard::InTable, Guard::ReadOnly, Guard::Function] {
        let text = shaped(&assembly(&FLAGS, guard));
        let image = firmware(&text, guard);
        for run in [Run::Calls, Run::Followed] {
            let r = check(&image, run);
            for name in ALL {
                assert_eq!(
                    func(&r, name).status,
                    Status::Proved,
                    "{guard:?}, {run:?}: {name}\n{}",
                    describe(&r)
                );
            }
        }
        let wrong = in_function(&text, "set_table", check_always_fails);
        let wrong = in_function(&wrong, "oled_refresh", check_always_fails);
        let image = firmware(&wrong, guard);
        for run in [Run::Calls, Run::Followed] {
            let r = check(&image, run);
            let victims = ["set_table", "oled_refresh"].into_iter().chain(
                ["reboot", "reboot_to_bootloader", "pin_ui"]
                    .into_iter()
                    .filter(|_| !matches!(run, Run::Calls)),
            );
            for victim in victims {
                assert!(
                    matches!(func(&r, victim).status, Status::Mismatch(_)),
                    "{guard:?}, {run:?}: the handler called whatever the guard: {victim}\n{}",
                    describe(&r)
                );
            }
        }
    }
}
