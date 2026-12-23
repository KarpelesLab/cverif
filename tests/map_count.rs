//! The memory mappings of a run (issue #241).  Linux gives a process only so many
//! (`vm.max_map_count`, 65530 by default), and refuses memory past that whatever is free:
//!
//! * a run holds few of them, whatever it allocates and frees (the build for the `musl`
//!   targets held one for every few blocks, 2611 where the others hold under 100, until it
//!   served its blocks itself: see `cverif::mem`).  The executable under test is the one
//!   of this build; one built for another target is tested too where `CVERIF_TEST_MUSL`
//!   names it (`cargo build --release --bin cverif --target x86_64-unknown-linux-musl`);
//! * where an allocation fails with the process at that limit, what says "out of memory"
//!   says that the mappings ran out, and what to do; and says nothing of them otherwise;
//! * the count is read without allocating, as it must be when an allocation has failed.
#![cfg(target_os = "linux")]

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

thread_local! {
    /// The blocks this thread asked the allocator for so far.
    static ASKED: Cell<usize> = const { Cell::new(0) };
}

/// The system's allocator, counting what each thread asks of it.
struct Counting;

fn count() {
    // (A thread that ends has no count any more.)
    let _ = ASKED.try_with(|n| n.set(n.get() + 1));
}

// SAFETY: every block is the system allocator's, from the same layout.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller's contract.
        unsafe { System.alloc(l) }
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller's contract.
        unsafe { System.alloc_zeroed(l) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // SAFETY: the caller's contract.
        unsafe { System.dealloc(p, l) }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        count();
        // SAFETY: the caller's contract.
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// The mappings of the process are counted, and the limit read, without a block asked of
/// the allocator: that is done when an allocation has failed, and `std`'s files are used
/// for it, which could allocate (for the name of the file, or an error) and do not.
#[test]
fn the_mappings_are_read_without_allocating() {
    let asked = || ASKED.with(|n| n.get());
    // (The count counts.)
    let before = asked();
    drop(std::hint::black_box(vec![1u8; 100]));
    assert_eq!(asked(), before + 1);
    for _ in 0..3 {
        let before = asked();
        let read = cverif::mem::mappings_now();
        assert_eq!(asked(), before, "reading the mappings allocated");
        let (Ok(maps), Ok(most)) = (
            std::fs::read_to_string("/proc/self/maps"),
            std::fs::read_to_string("/proc/sys/vm/max_map_count"),
        ) else {
            // (No `/proc` here: nothing is known, and nothing said.)
            assert_eq!(read, None);
            return;
        };
        let (count, limit) = read.expect("both files can be read");
        assert_eq!(limit, most.trim().parse::<usize>().unwrap());
        // (The other tests of this process start threads meanwhile.)
        let lines = maps.lines().count();
        assert!(count >= 10 && count.abs_diff(lines) <= 64, "{count} against {lines}");
    }
    // (Nor does a file that is not there.)
    let before = asked();
    assert!(std::fs::File::open("/proc/self/no-such-file").is_err());
    assert_eq!(asked(), before);
}

/// The directory of the test `test`, which no other test (of this run, or another) writes
/// to.
fn dir(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("map_count-{}-{test}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/out_of_memory.c")
}

/// `source` built for a Cortex-M3 in the directory of the test `test`, or None (the test
/// skips) without the GNU ARM tools.
fn build(source: &Path, test: &str) -> Option<PathBuf> {
    let object = dir(test).join("object.o");
    let out = toolchain::compile_or_skip(
        Command::new("arm-none-eabi-gcc")
            .args(["-mcpu=cortex-m3", "-mthumb", "-O1", "-ffreestanding", "-c"])
            .arg(source)
            .arg("-o")
            .arg(&object),
        "arm-none-eabi-gcc",
    )?;
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    Some(object)
}

/// Four functions whose verification builds many terms on many paths (the one of
/// `tests/corpus/out_of_memory.c`, with other constants), and small ones between: blocks
/// of every size, allocated and freed by four threads in no order.
fn hungry(test: &str) -> PathBuf {
    let text = std::fs::read_to_string(corpus())
        .expect("read the corpus")
        .replace("\r\n", "\n");
    let from = text.find("void heavy(").expect("the function");
    let to = text.find("uint32_t small_after").expect("the function after it");
    let mut out = String::from("#include <stdint.h>\n");
    for i in 0..4 {
        out.push_str(
            &text[from..to]
                .replace("void heavy(", &format!("void heavy{i}("))
                .replace("101u", &format!("{}u", 201 + 2 * i)),
        );
        let _ = writeln!(
            out,
            "uint32_t small{i}(uint32_t a, uint32_t b) {{ return (a ^ b) + (a & {}); }}",
            i + 1
        );
    }
    let source = dir(test).join("hungry.c");
    std::fs::write(&source, out).unwrap();
    source
}

/// The most memory mappings (lines of `/proc/<pid>/maps`) and resident memory (MB) the
/// process had while `command` ran, its exit code and its standard output.
fn watched(command: &mut Command) -> (usize, u64, Option<i32>, String) {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("run cverif");
    let mut stdout = child.stdout.take().unwrap();
    let read = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut text);
        text
    });
    let (mut most, mut resident) = (0, 0);
    let status = loop {
        if let Ok(maps) = std::fs::read(format!("/proc/{}/maps", child.id())) {
            most = most.max(maps.iter().filter(|&&b| b == b'\n').count());
        }
        if let Ok(status) = std::fs::read_to_string(format!("/proc/{}/status", child.id())) {
            let hwm = status.lines().find_map(|l| l.strip_prefix("VmHWM:"));
            let kb = hwm.and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok());
            resident = resident.max(kb.unwrap_or(0) >> 10);
        }
        if let Some(status) = child.try_wait().expect("wait for cverif") {
            break status;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    (most, resident, status.code(), read.join().unwrap())
}

fn result_lines(out: &str) -> Vec<(&str, &str, &str)> {
    (out.lines())
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (status, name) = (w.next()?, w.next()?);
            ["PROVED", "BOUNDED", "MISMATCH", "INCONCLUSIVE", "UNSUPPORTED"]
                .contains(&status)
                .then_some((status, name, l))
        })
        .collect()
}

/// A run that allocates and frees blocks of every size on four threads holds a few dozen
/// memory mappings, not one for every few blocks.  (With the C library's allocator the
/// `musl` build held 2611 here, and the count grew with the memory of the run: 65530 at
/// 15 GB.  The bound is far above what a build holds and far below that.)
#[test]
fn a_run_holds_few_memory_mappings() {
    let source = hungry("few");
    let Some(object) = build(&source, "few") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    let mut builds = vec![("this build".to_string(), PathBuf::from(env!("CARGO_BIN_EXE_cverif")))];
    if let Some(other) = std::env::var_os("CVERIF_TEST_MUSL") {
        builds.push((format!("CVERIF_TEST_MUSL ({})", other.to_string_lossy()), other.into()));
    }
    let mut results: Vec<Vec<(String, String)>> = Vec::new();
    for (name, executable) in &builds {
        let start = std::time::Instant::now();
        let (mappings, resident, code, out) = watched(Command::new(executable).arg(&object).arg(&source).args([
            "-j",
            "4",
            "--max-paths",
            "2000",
            "--memory-limit",
            "4G",
        ]));
        eprintln!(
            "{name}: {mappings} memory mappings at most, {resident} MB resident, {:.1} s",
            start.elapsed().as_secs_f64()
        );
        assert_eq!(code, Some(0), "{name}:\n{out}");
        // (The C library of the `musl` targets had some 12 mappings for each megabyte.)
        assert!(resident >= 64, "{name}: the run allocates: {resident} MB");
        assert!(
            mappings <= 150 + resident as usize / 4,
            "{name}: {mappings} memory mappings at {resident} MB"
        );
        let lines = result_lines(&out);
        assert_eq!(lines.len(), 8, "{name}:\n{out}");
        results.push(lines.iter().map(|l| (l.1.to_string(), l.0.to_string())).collect());
    }
    // (Whatever serves the memory, the results are the same.)
    for other in &results[1..] {
        assert_eq!(other, &results[0]);
    }
}

/// What the executable says when a function is given up for allocations that fail (those
/// of the thread that verifies it, from one term on: see `CVERIF_TEST_STARVE`) and the
/// process then has as many memory mappings
/// as it may (`CVERIF_TEST_MAP_LIMIT` is taken as the limit: 10 is below what any process
/// has, a thousand million above): the function given up, the warning and the report say
/// that the mappings ran out, with the numbers and the remedy, and still that the result is
/// one of the run; under the limit nothing is said of the mappings.
#[test]
fn a_failed_allocation_at_the_limit_on_mappings_says_so() {
    let Some(object) = build(&corpus(), "says") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    for (limit, at_the_limit) in [("10", true), ("1000000000", false)] {
        let json = object.with_extension(format!("{limit}.json"));
        let _ = std::fs::remove_file(&json);
        let o = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .arg(&object)
            .arg(corpus())
            .args(["-j", "1", "--json"])
            .arg(&json)
            .env("CVERIF_TEST_STARVE", "2000")
            .env("CVERIF_TEST_MAP_LIMIT", limit)
            .output()
            .expect("run cverif");
        let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        assert_eq!(o.status.code(), Some(0), "limit {limit}:\n{out}\n{err}");
        let lines = result_lines(&out);
        assert_eq!(lines.len(), 3, "{out}");
        let report = std::fs::read_to_string(&json).expect("the report is written");
        assert!(report.trim_end().ends_with('}'), "the report is whole");
        let said =
            format!("of vm.max_map_count {limit}), not memory: raise that limit with `sysctl -w vm.max_map_count=");
        for (status, name, line) in lines {
            if name != "heavy" {
                assert_eq!(status, "PROVED", "limit {limit}: {line}");
                assert!(!line.contains("mappings"), "limit {limit}: {line}");
                continue;
            }
            // (The words that set a result of the run apart are there in both cases.)
            assert_eq!(status, "BOUNDED", "limit {limit}: {line}");
            assert!(
                line.contains(" out of memory: ") && line.contains("another run"),
                "{line}"
            );
            assert!(line.contains("time limit"), "{line}");
            assert_eq!(
                line.contains("; memory mappings exhausted (") && line.contains(&said),
                at_the_limit,
                "limit {limit}: {line}"
            );
        }
        assert!(
            out.contains("1 of the bounded given up: the process ran out of memory"),
            "{out}"
        );
        assert!(err.contains("cverif: warning: out of memory"), "{err}");
        assert_eq!(
            err.contains("cverif: warning: memory mappings exhausted (") && err.contains(&said),
            at_the_limit,
            "limit {limit}: {err}"
        );
        assert_eq!(
            report.contains("memory mappings exhausted ("),
            at_the_limit,
            "limit {limit}"
        );
        if !at_the_limit {
            assert!(!out.contains("mappings") && !err.contains("mappings"), "{out}\n{err}");
        }
    }
}

/// Where an allocation fails for good under a limit on the address space, the line of
/// the last resort is followed by one that says the mappings ran out, if the process is
/// at that limit (here: taken as 10), before the process ends; and by none otherwise.
/// (Which of these runs an allocation ends depends on the machine: around 160 MB here.)
#[test]
fn the_last_line_says_when_the_mappings_ran_out() {
    let Some(object) = build(&corpus(), "last") else {
        eprintln!("skipping: no arm-none-eabi-gcc");
        return;
    };
    let mut ended = 0;
    for kb in [140_000, 150_000, 160_000, 170_000, 180_000, 230_000] {
        for (limit, at_the_limit) in [("10", true), ("1000000000", false)] {
            let command = format!("ulimit -v {kb} && exec \"$0\" \"$1\" \"$2\" -j 2 --time-limit 2");
            let o = Command::new("sh")
                .arg("-c")
                .arg(&command)
                .arg(env!("CARGO_BIN_EXE_cverif"))
                .arg(&object)
                .arg(corpus())
                .env("CVERIF_TEST_MAP_LIMIT", limit)
                .output()
                .expect("run sh");
            let err = String::from_utf8_lossy(&o.stderr);
            let Some(last) = err.find("cverif: out of memory: an allocation of") else {
                continue;
            };
            ended += 1;
            let rest = &err[last..];
            let second = rest.lines().nth(1).unwrap_or("");
            assert_eq!(
                second.starts_with("cverif: memory mappings exhausted (")
                    && second.ends_with("of vm.max_map_count 10), not memory: raise that limit with `sysctl -w vm.max_map_count=1048576`"),
                at_the_limit,
                "{kb} KiB, limit {limit}: {err}"
            );
            assert_eq!(err.contains("mappings"), at_the_limit, "{kb} KiB, limit {limit}: {err}");
        }
    }
    eprintln!("{ended} run(s) ended by a failed allocation");
}
