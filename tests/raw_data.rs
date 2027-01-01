//! What memory holds when a function is entered, for images given as raw bytes with a
//! symbol table (and as ELF files where the same applies):
//!
//! - a constant object at address 0 (a vector table) does not make the source read memory
//!   through any pointer with a small constant offset as if it were that constant object
//!   (issue #57: a false MISMATCH, and a wrong proof of code that keeps a value across a call
//!   that may change it);
//! - an object the source declares without `const`, or only `extern`, or that the symbol
//!   table puts in a writable section, has unknown contents (issue #58: code was proved for
//!   the image's value only); `Image::set_unknown` (`--unknown`) does the same for a range;
//! - an object no loaded part of the image holds is not compared when its initialiser is all
//!   zero, nor when the image describes no RAM (its only writable parts are such ranges): a
//!   raw image with writable parts reported `.bss` as outside the image (issue #61);
//! - a store through a pointer does not land on an object the source only declares `const`
//!   (defined in a unit not given) where the symbol table places it in read-only memory, also
//!   when modifiable objects cut that memory into many pieces (issue #66: a false MISMATCH);
//! - memory that is in no file (a `.bss` that a link map describes) is not among the bytes
//!   a report counts, whatever the linker script calls its section: under the name `raw`,
//!   which the loaders give the bytes nothing describes, it was taken for bytes of the file
//!   that `Image::set_unknown` had made unknown (a follow-up of issue #240);
//! - an object is compared with the bytes one section holds of it, across what
//!   `Image::set_unknown` cut out of that section and not into the next section: two
//!   sections that touch were read as one where they had one name and a range of unknown
//!   bytes ended between them (a follow-up of issue #240);
//! - memory the image describes as RAM is RAM whatever is declared unknown: a range that
//!   covers it with bytes of the file had it taken for such bytes, and an object the image
//!   does not hold, whose initialiser is not zero, left uncompared as in an image without
//!   RAM (a follow-up of issue #240).
//!
//! Each comes with wrong binaries that must be rejected. Tests that compile C skip
//! themselves without the `arm-none-eabi` toolchain.

use cverif::image::Image;
use cverif::verify::{Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const GCC: &str = "arm-none-eabi-gcc";
const FLAGS: &[&str] = &["-mcpu=cortex-m0", "-mthumb", "-Os", "-ffreestanding", "-nostdlib"];

fn have(tool: &str) -> bool {
    Command::new(tool)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn toolchain() -> bool {
    let ok = have(GCC) && have("arm-none-eabi-objcopy") && have("arm-none-eabi-nm");
    if !ok {
        eprintln!("skipping: no cross toolchain");
    }
    ok
}

fn dir(tag: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("raw-data").join(tag);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(cmd: &mut Command) -> String {
    let out = cmd.output().unwrap_or_else(|e| panic!("{cmd:?}: {e}"));
    assert!(
        out.status.success(),
        "{cmd:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// The assembly GCC makes of `src` (to be edited into a wrong binary).
fn asm(dir: &Path, name: &str, src: &str) -> String {
    let c = dir.join(format!("{name}.c"));
    std::fs::write(&c, src).unwrap();
    let s = dir.join(format!("{name}.s"));
    run(Command::new(GCC).args(FLAGS).arg("-S").arg(&c).arg("-o").arg(&s));
    std::fs::read_to_string(&s).unwrap()
}

struct Linked {
    elf: Vec<u8>,
    bin: Vec<u8>,
    /// `nm -S`, absolute symbols left out
    nm: String,
}

/// Link `units` (file name, text: C or assembly) with the linker script `ld`.
fn link(dir: &Path, tag: &str, ld: &str, units: &[(&str, &str)]) -> Linked {
    let script = dir.join(format!("{tag}.ld"));
    std::fs::write(&script, ld).unwrap();
    let mut files = Vec::new();
    for (name, text) in units {
        // (Under its own name, where `check` puts the sources it gives cverif: the compile
        // unit names the file as those do.  Built at once, before another tag writes it.)
        let sub = dir.join("src");
        std::fs::create_dir_all(&sub).unwrap();
        let f = sub.join(name);
        std::fs::write(&f, text).unwrap();
        files.push(f);
    }
    let elf = dir.join(format!("{tag}.elf"));
    // (-g: the ELF records its options; the raw images made from it record nothing.)
    run(Command::new(GCC)
        .args(FLAGS)
        .arg("-g")
        .arg("-T")
        .arg(&script)
        .args(&files)
        .arg("-o")
        .arg(&elf));
    let bin = dir.join(format!("{tag}.bin"));
    run(Command::new("arm-none-eabi-objcopy")
        .args(["-O", "binary"])
        .arg(&elf)
        .arg(&bin));
    let nm = run(Command::new("arm-none-eabi-nm").arg("-S").arg(&elf));
    let nm = nm
        .lines()
        .filter(|l| !l.contains(" a ") && !l.contains(" A "))
        .collect::<Vec<_>>()
        .join("\n");
    Linked {
        elf: std::fs::read(&elf).unwrap(),
        bin: std::fs::read(&bin).unwrap(),
        nm,
    }
}

/// The symbol table with the type of `name` replaced by `ty`.
fn retype(nm: &str, name: &str, ty: &str) -> String {
    nm.lines()
        .map(|l| {
            let mut w: Vec<&str> = l.split_whitespace().collect();
            if w.last() == Some(&name) {
                let n = w.len();
                w[n - 2] = ty;
            }
            w.join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn raw(l: &Linked, nm: &str) -> Image {
    let mut image = Image::from_raw(&l.bin, 0, nm).expect("load raw image");
    image.profile = image.profile.declared(Some("cortex-m0"), None).unwrap();
    image
}

/// The raw image loaded at `base` (`--base`), with its own `nm` (`--symbols`).
fn raw_at(l: &Linked, base: u32) -> Image {
    let mut image = Image::from_raw(&l.bin, base, &l.nm).expect("load raw image");
    image.profile = image.profile.declared(Some("cortex-m0"), None).unwrap();
    image
}

fn elf(l: &Linked) -> Image {
    Image::from_elf(&l.elf).expect("load ELF")
}

fn check(image: Image, dir: &Path, sources: &[(&str, &str)]) -> Report {
    check_given(image, dir, sources, None, None)
}

/// `check` with `--compiler` and `--options` (the command line every unit was built with).
fn check_given(
    image: Image,
    dir: &Path,
    sources: &[(&str, &str)],
    compiler: Option<&str>,
    options: Option<&str>,
) -> Report {
    let options: Option<Vec<String>> = options.map(|o| o.split_whitespace().map(String::from).collect());
    let compiler = compiler.map(|c| cverif::c::target::Compiler::parse(c).expect("compiler"));
    let mut files = Vec::new();
    for (name, text) in sources {
        let sub = dir.join("src");
        std::fs::create_dir_all(&sub).unwrap();
        let f = sub.join(name);
        std::fs::write(&f, text).unwrap();
        files.push(f);
    }
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let mut copts = cverif::c::Options::for_image(&image);
            copts.command_line = options;
            copts.compiler = compiler;
            let prog = cverif::c::parse_files(&files, &copts).expect("parse C");
            let mut opts = Options::default();
            opts.work_limit = 30_000;
            opts.jobs = 1;
            verify(&prog, &image, &opts)
        })
        .unwrap()
        .join()
        .unwrap()
}

fn status<'a>(r: &'a Report, name: &str) -> &'a Status {
    &r.funcs
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no result for {name}"))
        .status
}

fn describe(r: &Report) -> String {
    (r.funcs.iter())
        .map(|f| format!("  {} {}: {}\n", f.status.label(), f.name, f.status.detail()))
        .collect()
}

/// A shift count known only through the image still decides whether
/// the source has any defined execution (#225).
#[test]
fn a_missing_table_symbol_does_not_credit_an_undefined_path() {
    let dir = dir("unnamed-counts");
    // movs r0, #1; ldr r3, =0x08001000; ldr r3, [r3]; lsls r0, r3; bx lr
    let mut bytes = vec![
        1, 0x20, 2, 0x4b, 0x1b, 0x68, 0x98, 0x40, 0x70, 0x47, 0xc0, 0x46, 0, 0x10, 0, 8,
    ];
    bytes.resize(4096, 0);
    for count in [1u32, 32, 2] {
        bytes.extend(count.to_le_bytes());
    }
    for table in ["", "08001000 0000000c R counts\n", "08001000 c R counts\n"] {
        let nm = format!("08000000 10 T scale\n{table}");
        for i in 0..3 {
            let image = Image::from_raw(&bytes, 0x08000000, &nm).unwrap();
            let src = format!(
                "const unsigned counts[] = {{1,32,2}};\nunsigned scale(void) {{
                const unsigned *p = (const unsigned *)0x08001000u;
                return 1u << p[{i}];
            }}"
            );
            let r = check(image, &dir, &[("scale.c", &src)]);
            let f = r.funcs.iter().find(|f| f.name == "scale").unwrap();
            if i == 2 {
                assert!(matches!(f.status, Status::Mismatch(_)), "{}", describe(&r));
            } else {
                assert_eq!(f.status, Status::Proved, "{}", describe(&r));
            }
            assert_eq!((f.paths, f.undefined_paths), ((i == 0) as usize, (i == 1) as usize));
            assert_eq!(r.src.0 > 0, i == 0);
            let code = r
                .bin_ranges
                .iter()
                .any(|b| b.start < 0x08000010 && b.end > 0x08000000 && b.state == cverif::verify::ByteState::Proved);
            assert_eq!(code, i == 0);
        }
    }
}

const VECTORS: &str = "extern void reset(void);
void (*const vectors[4])(void) __attribute__((section(\".vectors\"))) =
    { (void (*)(void))0x20002000u, reset, reset, reset };
";

const LD_VECTORS: &str = "MEMORY { ROM (rx) : ORIGIN = 0, LENGTH = 16K  RAM (rw) : ORIGIN = 0x20000000, LENGTH = 8K }
SECTIONS {
  .text : { KEEP(*(.vectors)) *(.text*) *(.rodata*) } > ROM
  .bss (NOLOAD) : { *(.bss*) *(COMMON) } > RAM
}
";

/// Issue #57, as reported: a function that writes through a pointer held in memory across
/// an indirect call, in a program with a constant table at address 0.
const WRITE_WORDS: &str = "#include <stdint.h>
struct state { uint32_t *dst; uint32_t pad; void (*wait)(void); };
struct state st;
void reset(void) { for (;;) ; }
void commit(void) { }

static inline uint32_t get_primask(void)
{
    uint32_t r;
    __asm volatile (\"mrs %0, primask\" : \"=r\" (r));
    return r;
}

void write_words(const uint32_t *src, uint32_t n)
{
    uint32_t region = (uint32_t)st.dst >> 28;

    if (n == 0)
        return;
    if (region == 2) {
        do {
            *st.dst = *src++;
            st.dst++;
        } while (--n);
    } else {
        do {
            uint32_t pm;
            commit();
            pm = get_primask() & 1;
            *st.dst = *src++;
            st.wait();
            if (!pm)
                st.dst++;
            st.dst++;
        } while (--n);
    }
}
";

#[test]
fn constant_object_at_address_zero() {
    if !toolchain() {
        return;
    }
    let d = dir("vectors");
    let l = link(&d, "fw", LD_VECTORS, &[("vec.c", VECTORS), ("work.c", WRITE_WORDS)]);
    let sources = [("vec.c", VECTORS), ("work.c", WRITE_WORDS)];
    for (what, image) in [
        ("vectors typed R", raw(&l, &retype(&l.nm, "vectors", "R"))),
        ("vectors typed T", raw(&l, &retype(&l.nm, "vectors", "T"))),
        ("ELF", elf(&l)),
    ] {
        let r = check(image, &d, &sources);
        eprintln!("{what}:\n{}", describe(&r));
        // The store through `st.dst` (a `uint32_t`) cannot reach `st.dst` itself (a pointer
        // member of a declared object: C11 6.5p6-7), only `st.pad`.  The ELF records its
        // options: proved.  A raw image records nothing: whether the build had strict
        // aliasing is not known, and the binary relies on it: not_sure.
        let s = status(&r, "write_words");
        if what == "ELF" {
            assert_eq!(*s, Status::Proved, "{what}:\n{}", describe(&r));
        } else {
            assert!(
                matches!(s, Status::Inconclusive(w) if w.starts_with("not_sure: proved where")
                    && w.contains("(-fno-strict-aliasing)")),
                "{what}:\n{}",
                describe(&r)
            );
        }
    }
}

/// A value read through a pointer before a call that may change it must be read again
/// after it.  The pointer's constant offset (4) lies in the constant table at address 0:
/// that says nothing of where the pointer points.
const TWICE: &str = "#include <stdint.h>
struct hooks { void (*cb)(void); };
struct hooks h;
void reset(void) { for (;;) ; }

uint32_t twice(const uint32_t *p)
{
    uint32_t a = p[1];
    h.cb();
    return a + p[1];
}
";

#[test]
fn constant_object_at_address_zero_mutants() {
    if !toolchain() {
        return;
    }
    let d = dir("vectors-mutants");
    let good = asm(&d, "twice", TWICE);
    // The read after the call, and the register that kept the read from before it: GCC 16
    // keeps the pointer in r5 and the value in r4, GCC 14 the other way round.
    let (reload, held) = [("\tldr\tr0, [r5, #4]\n", "r4"), ("\tldr\tr0, [r4, #4]\n", "r5")]
        .into_iter()
        .find(|(reload, _)| good.contains(reload))
        .unwrap_or_else(|| panic!("GCC's code changed:\n{good}"));
    // The value from before the call, kept in a register.
    let kept = good.replace(reload, &format!("\tmovs\tr0, {held}\n"));
    let sources = [("vec.c", VECTORS), ("m.c", TWICE)];
    for (tag, text, want_proved) in [("good", &good, true), ("kept", &kept, false)] {
        let l = link(&d, tag, LD_VECTORS, &[("vec.c", VECTORS), ("m.s", text)]);
        for (what, image) in [("raw", raw(&l, &retype(&l.nm, "vectors", "R"))), ("ELF", elf(&l))] {
            let r = check(image, &d, &sources);
            let s = status(&r, "twice");
            if want_proved {
                assert_eq!(*s, Status::Proved, "{tag} {what}:\n{}", describe(&r));
            } else {
                assert!(
                    matches!(s, Status::Mismatch(_)),
                    "{tag} {what}: wrong binary not rejected:\n{}",
                    describe(&r)
                );
            }
        }
    }
}

/// Issue #58: a word in flash that the firmware itself may reprogram, deliberately not
/// `const`, read with a default for the erased value.
const SETTING: &str = "#include <stdint.h>
uint32_t setting __attribute__((section(\".setting\"))) = 0x00001234u;

uint32_t get_setting(void)
{
    uint32_t v = setting;
    if (v == 0xffffffffu)
        return 0x10;
    return v & 0xffffu;
}
";

const LD_SETTING: &str = "MEMORY { ROM (rx) : ORIGIN = 0, LENGTH = 16K }
SECTIONS { .text : { *(.text*) } > ROM  .setting 0x1000 : { *(.setting) } > ROM }
";

#[test]
fn contents_of_objects_that_may_change() {
    if !toolchain() {
        return;
    }
    let d = dir("setting");
    let good = asm(&d, "setting", SETTING);
    let test = "\tbeq\t.L1\n";
    assert!(good.contains(test), "GCC's code changed:\n{good}");
    // No default for the erased word: right for the value in the image only.
    let wrong = good.replace(test, "");
    let defined = SETTING.to_string();
    let declared = SETTING.replace(
        "uint32_t setting __attribute__((section(\".setting\"))) = 0x00001234u;",
        "extern uint32_t setting;",
    );
    let declared_const = declared.replace("extern uint32_t", "extern const uint32_t");
    let defined_const = SETTING.replace("uint32_t setting", "const uint32_t setting");
    assert!(declared != defined && declared_const != declared && defined_const != defined);
    for (tag, text, good_binary) in [("good", &good, true), ("wrong", &wrong, false)] {
        let l = link(&d, tag, LD_SETTING, &[("main.s", text)]);
        // (`nm` types the object D: GCC makes the section of an object that is not `const`
        // writable.)
        assert!(l.nm.contains(" D setting"), "{}", l.nm);
        let typed_r = retype(&l.nm, "setting", "R");
        let cases: Vec<(&str, Image, &str, bool)> = vec![
            // The source may change it: any value.
            ("defined, typed D", raw(&l, &l.nm), &defined, false),
            ("defined, typed R", raw(&l, &typed_r), &defined, false),
            ("declared, typed D", raw(&l, &l.nm), &declared, false),
            ("declared, typed R", raw(&l, &typed_r), &declared, false),
            // The table says the section is writable.
            ("declared const, typed D", raw(&l, &l.nm), &declared_const, false),
            ("ELF, defined", elf(&l), &defined, false),
            // Constant, in read-only memory: the image's value.
            ("declared const, typed R", raw(&l, &typed_r), &declared_const, true),
            ("defined const, typed D", raw(&l, &l.nm), &defined_const, true),
            // ... unless the user says otherwise.
            (
                "declared const, typed R, --unknown",
                {
                    let mut i = raw(&l, &typed_r);
                    assert!(i.set_unknown(0x1000, 0x1004));
                    i
                },
                &declared_const,
                false,
            ),
        ];
        for (what, image, src, fixed) in cases {
            let r = check(image, &d, &[("main.c", src)]);
            let s = status(&r, "get_setting");
            if good_binary || fixed {
                assert_eq!(*s, Status::Proved, "{tag} {what}:\n{}", describe(&r));
            } else {
                assert!(
                    matches!(s, Status::Mismatch(_)),
                    "{tag} {what}: wrong binary not rejected:\n{}",
                    describe(&r)
                );
            }
            // Both paths are proved where the value may be anything.
            if good_binary && !fixed {
                assert!(
                    r.src.0 == r.src.1,
                    "{tag} {what}: a path left unproved ({} of {})",
                    r.src.0,
                    r.src.1
                );
            }
        }
    }
}

/// Issue #61: a writable word inside a raw image, and an object outside it.
const OUTSIDE: &str = "unsigned cfg __attribute__((section(\".cfg\"))) = 5;
unsigned counter;
unsigned get(void) { return cfg + counter; }
";

const LD_OUTSIDE: &str = "SECTIONS {
  .text 0x0 : { *(.text*) }
  .cfg 0x100 : { *(.cfg) }
  .data 0x20000100 : AT(0x200) { *(.data*) }
  .bss 0x20000000 (NOLOAD) : { *(.bss*) *(COMMON) }
}
";

#[test]
fn objects_outside_the_image() {
    if !toolchain() {
        return;
    }
    let d = dir("outside");
    let zero = OUTSIDE.to_string();
    let nonzero = OUTSIDE.replace("unsigned counter;", "unsigned counter = 7;");
    let ram_segment = |mut i: Image| {
        // RAM the image describes itself (as an ELF file or a linker map does), elsewhere.
        let mut ram = cverif::image::Segment::new(".ram", 0x2000_1000, vec![0; 16]);
        ram.writable = true;
        i.segments.push(ram);
        i
    };
    for (tag, src, at) in [("zero", &zero, 0x2000_0000u32), ("nonzero", &nonzero, 0x2000_0100)] {
        let l = link(&d, tag, LD_OUTSIDE, &[("main.c", src)]);
        assert!(l.nm.contains(&format!("{at:08x} ")), "{tag}: {}", l.nm);
        assert!(l.nm.contains(" D cfg"), "{}", l.nm);
        let typed_r = retype(&l.nm, "cfg", "R");
        // The bytes of `cfg` in the image changed: still a difference, wherever `counter` is.
        let mut wrong_cfg = l.bin.clone();
        wrong_cfg[0x100] = 6;
        let wrong = Linked {
            elf: l.elf.clone(),
            bin: wrong_cfg,
            nm: l.nm.clone(),
        };
        // (case, image, issues expected: none, or which objects differ)
        let cases: Vec<(&str, Image, &[&str])> = vec![
            // `cfg` may change: its range of the file is writable, which is not RAM.
            ("typed D", raw(&l, &l.nm), &[]),
            ("typed R", raw(&l, &typed_r), &[]),
            ("typed D, wrong cfg", raw(&wrong, &l.nm), &["cfg"]),
            // An image with RAM of its own: zero-initialised storage is cleared by startup
            // code, which no image shows; nonzero contents the image does not hold differ.
            (
                "RAM",
                ram_segment(raw(&l, &l.nm)),
                if tag == "zero" { &[] } else { &["counter"] },
            ),
            // And it is RAM of its own whatever is declared unknown: a range names the bytes
            // of the file it makes writable, here those of `cfg`, and nothing of the RAM or
            // of the address of `counter`, which it covers too.  (Taken for bytes of the
            // file with them, the RAM left the image with none, and `counter` not compared.)
            (
                "RAM in a range of unknown bytes",
                {
                    let mut image = ram_segment(raw(&l, &l.nm));
                    assert!(image.set_unknown(0x100, 0x2000_2000));
                    image
                },
                if tag == "zero" { &[] } else { &["counter"] },
            ),
        ];
        for (what, image, issues) in cases {
            let r = check(image, &d, &[("main.c", src)]);
            assert_eq!(*status(&r, "get"), Status::Proved, "{tag} {what}:\n{}", describe(&r));
            let got: Vec<&str> = (r.data_issues.iter()).map(|i| i.split(':').next().unwrap()).collect();
            assert_eq!(got, issues, "{tag} {what}: {:?}", r.data_issues);
            if issues == ["counter"] {
                assert!(r.data_issues[0].contains("outside the image"), "{:?}", r.data_issues);
            }
            assert_eq!(r.data_checked, 1, "{tag} {what}: only cfg is compared");
        }
    }
}

/// A function that reads zero-initialised memory.
const READS_ZEROED: &str = "unsigned zeroed[2];
unsigned get(unsigned x) { return x + zeroed[0]; }
";

/// `.bss` is the only memory the file describes as RAM, and `outside` is an address in no
/// section.
const LD_ZEROED: &str = "SECTIONS {
  .text 0x8000 : { *(.text*) }
  .rodata 0x8100 : { *(.rodata*) }
  .bss 0x20000000 (NOLOAD) : { *(.bss*) *(COMMON) }
  outside = 0x20001000;
}
";

/// Declaring bytes unknown does not change what the comparison of initial values says of
/// an object in memory that the image describes as RAM, or of one the image does not hold
/// (a follow-up of issue #240).  `--unknown` names bytes of the file: what it makes
/// writable is on record, and memory that was writable as the image came is RAM as before,
/// whether a range covers it or not (docs/limits.md).  An ELF file with a zero-initialised
/// section, and for each source the report without a range, which every range leaves as
/// it is:
/// - an object in that section whose initialiser is zero is compared and equal, and one
///   whose initialiser is not differs from the zeros the file gives the section: a range
///   over the object, over part of it or over the whole section does not make its initial
///   value unknown (the section is memory that may change without any range, and what is
///   compared is what it starts with);
/// - an object at an address that no section holds is not compared where its initialiser
///   is zero, and is a difference where it is not: the file describes RAM and holds no
///   such value.  A range over all the RAM of the file that also names read-only bytes had
///   the RAM taken for bytes of the file, as if the image described none, and the object
///   skipped: `no difference found` for a source whose object starts at 7.
#[test]
fn a_range_of_unknown_bytes_over_ram_changes_nothing_in_the_initial_values() {
    if !toolchain() {
        return;
    }
    let d = dir("ram-declared-unknown");
    const RAM: u32 = 0x2000_0000;
    const DATA: u32 = 0x8100;
    // (With eight bytes of read-only data that no source here mentions, for a range to name.)
    let built = format!("const unsigned char fill[8] = {{1, 2, 3, 4, 5, 6, 7, 8}};\n{READS_ZEROED}");
    let linked = link(&d, "fw", LD_ZEROED, &[("main.c", &built)]);
    let image = elf(&linked);
    let (data, ram) = (image.segment_at(DATA).unwrap(), image.segment_at(RAM).unwrap());
    assert_eq!((data.addr, data.data.len(), data.writable), (DATA, 8, false));
    assert_eq!((ram.addr, ram.data.len(), ram.writable), (RAM, 8, true));
    assert!(ram.load_addr.is_none() && ram.data.iter().all(|&b| b == 0));
    assert!(image.segments.iter().all(|s| !s.writable || s.addr == RAM));
    let outside = image.symbols.iter().find(|s| s.name == "outside").unwrap();
    assert!(outside.addr == 0x2000_1000 && image.segment_at(outside.addr).is_none());
    // (What is declared unknown: part of the section, the object's nonzero word, the
    // section and more, read-only bytes alone, and read-only bytes with all the RAM, up to
    // its end or beyond the address of `outside`.  The last three change the image.)
    let ranges: [(u32, u32, bool); 6] = [
        (RAM, RAM + 4, false),
        (RAM + 4, RAM + 8, false),
        (RAM - 0x100, RAM + 0x100, false),
        (DATA + 4, DATA + 8, true),
        (DATA + 4, RAM + 8, true),
        (DATA + 4, RAM + 0x2000, true),
    ];
    // (The objects of a source and the differences expected.)
    let differs = "zeroed: initial value differs at offset 4: source has 0x07, binary has 0x00";
    let not_held = "outside: object at 0x20001000 is outside the image";
    let cases: [(&str, &[&str]); 5] = [
        ("unsigned zeroed[2];", &[]),
        ("unsigned zeroed[2] = {0, 0};", &[]),
        ("unsigned zeroed[2] = {0, 7};", &[differs]),
        ("unsigned zeroed[2];\nunsigned outside;", &[]),
        ("unsigned zeroed[2];\nunsigned outside = 7;", &[not_held]),
    ];
    for (objects, issues) in cases {
        let source = READS_ZEROED.replace("unsigned zeroed[2];", objects);
        let units = [("main.c", &*source)];
        let none = check(image.clone(), &d, &units);
        assert_eq!(*status(&none, "get"), Status::Proved, "{objects}:\n{}", describe(&none));
        assert_eq!(none.data_issues, issues, "{objects}");
        assert_eq!(none.data_checked, 1, "{objects}: only zeroed is compared");
        for (lo, hi, changes) in ranges {
            let what = format!("{objects}, {lo:#x}-{hi:#x}");
            let mut declared = image.clone();
            assert_eq!(declared.set_unknown(lo, hi), changes, "{what}");
            let r = check(declared, &d, &units);
            assert_eq!(*status(&r, "get"), Status::Proved, "{what}:\n{}", describe(&r));
            assert_eq!(r.data_issues, none.data_issues, "{what}");
            assert_eq!(r.data_checked, none.data_checked, "{what}");
        }
    }
}

/// GCC 16.2.1 emits the same bytes and symbols with either spelling of
/// the definition (#303). Only the initialiser can account for the array,
/// since the selected function never reads it.
fn alphabet(bound: &str, tail: u8, exit: i32) -> String {
    let d = dir(&format!("alphabet-{bound}-{tail}"));
    let src = format!(
        "extern const unsigned char alphabet[4];\n\
         const unsigned char alphabet[{bound}] = {{'A', 'B', 'C'}};\n\
         unsigned value(void) {{ return 1; }}\n"
    );
    let symbols = "00010004 00000004 R alphabet\n00010000 00000004 T value\n";
    // movs r0, #1; bx lr; alphabet
    let bytes = [0x01, 0x20, 0x70, 0x47, b'A', b'B', b'C', tail];
    std::fs::write(d.join("app.c"), src).unwrap();
    std::fs::write(d.join("app.nm"), symbols).unwrap();
    std::fs::write(d.join("app.bin"), bytes).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .current_dir(&d)
        .args(["--compiler", "gcc-16.2.1", "-ffreestanding", "--cpu", "cortex-m3"])
        .args(["--base", "0x10000", "--symbols", "app.nm", "-j", "1", "--only", "value"])
        .args(["--json", "report.json", "app.bin", "app.c"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(exit), "alphabet[{bound}], tail {tail}: {out:?}");
    let json = std::fs::read_to_string(d.join("report.json")).unwrap();
    assert!(
        json.contains(r#""name":"value","address":65536,"size":4,"status":"proved""#),
        "{json}"
    );
    json
}

#[test]
fn a_prior_array_bound_includes_the_zero_filled_tail_in_coverage() {
    for bound in ["4", ""] {
        let json = alphabet(bound, 0, 0);
        assert!(
            json.contains(r#""compared": 1, "issues": [], "unverified": []"#),
            "{json}"
        );
        assert!(json.contains(r#""constants": 4"#), "{json}");
        assert!(
            json.contains(r#""start":65540,"end":65544,"size":4,"state":"proved""#),
            "{json}"
        );
    }
}

#[test]
fn a_prior_array_bound_exposes_a_wrong_tail_byte() {
    for bound in ["4", ""] {
        let json = alphabet(bound, 0x7d, 1);
        assert!(
            json.contains("alphabet: initial value differs at offset 3: source has 0x00, binary has 0x7d"),
            "{json}"
        );
        assert!(json.contains(r#""constants": 0"#), "{json}");
        assert!(
            json.contains(r#""start":65540,"end":65544,"size":4,"state":"unproved""#),
            "{json}"
        );
    }
}

/// A function and the table it reads, one after the other in a raw image.
const PICK: &str = "const unsigned char table[8] = {1, 2, 3, 5, 8, 13, 21, 34};
unsigned pick(unsigned i) { return table[i & 7]; }
";

const LD_PICK: &str = "SECTIONS { .text 0x0 : { *(.text*) } .rodata : { *(.rodata*) } }\n";

/// What the report says of a range of addresses, it says of every byte of it (a follow-up
/// of issue #240).  The symbol table has the function as code and the table as data, and
/// the JSON report says which of the two a range is (`known_code`), with the piece of the
/// image it lies in and the offset there.  Both are proved here, and were one range,
/// "known code" to the last byte of the table: a range now ends where the piece of the
/// image does.  No byte is in another state for it: with one byte of the table changed
/// the difference is reported, and the table is unproved, not accounted for with the code
/// in front of it.
#[test]
fn a_range_of_the_report_is_code_or_data() {
    use cverif::verify::ByteState;
    if !toolchain() {
        return;
    }
    let d = dir("range-kinds");
    let l = link(&d, "fw", LD_PICK, &[("main.c", PICK)]);
    assert!(l.nm.contains(" R table") && l.nm.contains(" T pick"), "{}", l.nm);
    let table = (raw(&l, &l.nm).symbols.iter())
        .find(|s| s.name == "table")
        .expect("the table")
        .addr;
    let mut changed = l.bin.clone();
    changed[table as usize + 3] ^= 0x10;
    let wrong = Linked {
        elf: l.elf.clone(),
        bin: changed,
        nm: l.nm.clone(),
    };
    for (tag, l, state) in [("good", &l, ByteState::Proved), ("wrong", &wrong, ByteState::Unproved)] {
        let image = raw(l, &l.nm);
        let piece = |a: u32| image.segment_at(a).unwrap_or_else(|| panic!("{a:#x} is in no piece"));
        let (code, data) = (piece(table - 1), piece(table));
        assert!(code.exec && !data.exec && data.addr == table, "{}", l.nm);
        let r = check(image.clone(), &d, &[("main.c", PICK)]);
        assert_eq!(r.has_mismatch(), tag == "wrong", "{tag}:\n{}", describe(&r));
        let differs = r
            .data_issues
            .iter()
            .any(|i| i.starts_with("table: initial value differs"));
        assert_eq!(differs, tag == "wrong", "{tag}: {:?}", r.data_issues);
        // A range lies in one piece of the image.
        for b in &r.bin_ranges {
            let s = piece(b.start);
            assert!(b.end <= s.addr + s.data.len() as u32, "{tag}: {b:x?} in {:#x}", s.addr);
        }
        // The end of the function, which is proved, and the table: two ranges.
        let at = |a: u32| {
            let holds = r.bin_ranges.iter().find(|b| b.start <= a && a < b.end);
            *holds.unwrap_or_else(|| panic!("{tag}: {a:#x} is in no range: {:x?}", r.bin_ranges))
        };
        let (before, after) = (at(table - 1), at(table));
        assert_eq!(
            (before.state, after.state),
            (ByteState::Proved, state),
            "{tag}: {:x?}",
            r.bin_ranges
        );
        assert_eq!((before.end, after.start, after.end), (table, table, table + 8), "{tag}");
        let json = cverif::report::json(&r, &image, "fw.bin");
        let line = |start: u32| {
            let found = json.lines().find(|l| l.contains(&format!("{{\"start\":{start},")));
            found.unwrap_or_else(|| panic!("{tag}: no range at {start:#x}:\n{json}"))
        };
        let offset = before.start - code.addr;
        let place = format!("\"section_offset\":{offset},\"known_code\":true");
        assert!(line(before.start).contains(&place), "{tag}: {}", line(before.start));
        let place = "\"section_offset\":0,\"known_code\":false";
        assert!(line(table).contains(place), "{tag}: {}", line(table));
    }
}

/// A function that reads one of two objects in zero-initialised memory.
const READS_COUNTER: &str = "unsigned counter, other;
unsigned sample(void) { return counter; }
";

/// What a run of cverif on a raw image under discovery says: the exit code, the status of
/// `sample`, the totals of the binary coverage and its ranges as (start, end, state).
type Discovered = (i32, String, (u32, u32), Vec<(u32, u32, String)>);

/// Memory that is in no file is not counted, whatever its section is called.  A link map
/// describes the zero-initialised memory of the image as an output section, under the name
/// the linker script gives it, and discovery keeps that name for the piece of the image.
/// What a report counts of a writable piece without a load address was decided by that
/// name: called `raw`, as the loaders call the bytes of a raw image that nothing describes,
/// it was taken for bytes of the file that `Image::set_unknown` made unknown, and the word
/// of it that the function reads was four more "code bytes proved" of a file that does not
/// hold them (14 of 14 where the same image with the section called `.bss` has 10 of 10).
/// The image records which bytes were made unknown, and none were here: the report is the
/// same under both names, with no range outside the file.  And a binary that reads the
/// other object is rejected under both.
#[test]
fn memory_in_no_file_is_not_counted_whatever_its_section_is_called() {
    if !toolchain() {
        return;
    }
    let d = dir("map-named-raw");
    const RAM: u32 = 0x2000_0000;
    let field = |text: &str, key: &str| -> String {
        let at = text
            .find(&format!("\"{key}\":"))
            .unwrap_or_else(|| panic!("no {key} in {text}"))
            + key.len()
            + 3;
        let rest = text[at..].trim_start().trim_start_matches('"');
        rest.split(['"', ',', '}', '\n']).next().unwrap().to_string()
    };
    let number = |text: &str, key: &str| -> u32 { field(text, key).parse().unwrap() };
    // (The image built from `built` with the zero-initialised memory in a section called
    // `name`, verified against `source`.)
    let check = |tag: &str, name: &str, built: &str, source: &str| -> Discovered {
        let script = format!(
            "MEMORY {{ ROM (rx) : ORIGIN = 0, LENGTH = 16K  RAM (rw) : ORIGIN = {RAM:#x}, LENGTH = 8K }}\n\
             SECTIONS {{\n  .text : {{ *(.text*) *(.rodata*) }} > ROM\n  \
             {name} (NOLOAD) : {{ *(.bss*) *(COMMON) }} > RAM\n}}\n"
        );
        let sub = d.join(tag);
        std::fs::create_dir_all(&sub).unwrap();
        let file = |n: &str| sub.join(n);
        std::fs::write(file("fw.ld"), script).unwrap();
        std::fs::write(file("built.c"), built).unwrap();
        std::fs::write(file("main.c"), source).unwrap();
        run(Command::new(GCC)
            .args(FLAGS)
            .arg("-T")
            .arg(file("fw.ld"))
            .arg(format!("-Wl,-Map={}", file("fw.map").display()))
            .arg(file("built.c"))
            .arg("-o")
            .arg(file("fw.elf")));
        run(Command::new("arm-none-eabi-objcopy")
            .args(["-O", "binary", "-j", ".text"])
            .arg(file("fw.elf"))
            .arg(file("fw.bin")));
        let nm = run(Command::new("arm-none-eabi-nm").arg("-S").arg(file("fw.elf")));
        std::fs::write(file("fw.nm"), &nm).unwrap();
        // The image as discovery loads it: no word on what is code, and the memory of the
        // two objects as a writable piece under the name the linker script chose.
        let tables = [std::fs::read_to_string(file("fw.map")).unwrap(), nm];
        let bin = std::fs::read(file("fw.bin")).unwrap();
        let mut options = cverif::discover::Options::default();
        let image = cverif::discover::open(&bin, 0, &[], &tables, &mut options).expect("a raw image");
        let ram = image.segment_at(RAM).expect("the memory of the objects");
        assert!(image.soft_bounds && ram.writable && !ram.exec, "{tag}");
        assert_eq!(
            (ram.name.as_str(), ram.load_addr, ram.data.len()),
            (name, None, 8),
            "{tag}"
        );
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
        cmd.current_dir(&sub).env_remove("CVERIF_DEBUG");
        cmd.args(["--discover", "-j", "1", "--cpu", "cortex-m0", "--base", "0"])
            .args(["--symbols", "fw.map", "--symbols", "fw.nm", "--json", "report.json"])
            .args(["fw.bin", "main.c"]);
        let o = cmd.output().expect("run cverif");
        let said = format!(
            "{tag}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        let code = o.status.code().unwrap_or_else(|| panic!("killed: {said}"));
        let json = std::fs::read_to_string(file("report.json")).unwrap_or_else(|e| panic!("{e}: {said}"));
        let function = (json.lines())
            .find(|l| l.contains("\"name\":\"sample\""))
            .unwrap_or_else(|| panic!("`sample` was not verified: {said}"));
        let from = json.find("  \"binary_coverage\": {").expect("binary coverage");
        let coverage = &json[from..from + json[from..].find("\n  }").expect("its end")];
        let ranges = (coverage.lines())
            .filter(|l| l.trim_start().starts_with("{\"start\":"))
            .map(|l| (number(l, "start"), number(l, "end"), field(l, "state")))
            .collect();
        let totals = (number(coverage, "proved"), number(coverage, "total"));
        (code, field(function, "status"), totals, ranges)
    };
    let reads_other = READS_COUNTER.replace("return counter", "return other");
    let named = check("raw", "raw", READS_COUNTER, READS_COUNTER);
    let plain = check("bss", ".bss", READS_COUNTER, READS_COUNTER);
    assert_eq!((named.0, named.1.as_str()), (0, "proved"), "{named:?}");
    assert_eq!(named, plain);
    // Nothing outside the file, and every byte of the file that counts is proved.
    assert!(named.3.iter().all(|r| r.1 <= RAM), "{:x?}", named.3);
    let proved: u32 = (named.3.iter()).filter(|r| r.2 == "proved").map(|r| r.1 - r.0).sum();
    assert_eq!(named.2, (proved, proved), "{named:?}");
    assert!(proved >= 8, "{named:?}");
    // The binary that reads the other object: a difference under both names.
    let wrong = check("raw-other", "raw", &reads_other, READS_COUNTER);
    let plain = check("bss-other", ".bss", &reads_other, READS_COUNTER);
    assert_eq!((wrong.0, wrong.1.as_str(), wrong.2.0), (1, "mismatch", 0), "{wrong:?}");
    assert_eq!(wrong, plain);
    assert!(wrong.3.iter().all(|r| r.1 <= RAM && r.2 != "proved"), "{:x?}", wrong.3);
}

/// A linker label at the start of a table can be declared as an extern
/// word. Its writable span splits the table for execution, but every
/// initial byte is still present and must be compared.
#[test]
fn initial_data_across_a_linker_label() {
    if !toolchain() {
        return;
    }
    let d = dir("initial-split");
    let src = "extern int _panel_start;
               const unsigned panel[] = { 0x12345678, 0x34567890 };
               unsigned width = 12;
               unsigned get(unsigned x) { return x + width; }";
    let ld = "SECTIONS {
        .text 0x8000000 : { *(.text*) }
        .data 0x20000000 : AT(0x8000100) { *(.data*) }
        .flash2 0xd1c00000 : AT(0x8000200) { _panel_start = .; *(.rodata*) }
    }";
    let units = [("panel.c", src)];
    let linked = link(&d, "panel", ld, &units);
    let base = 0xd1c00000;
    let image = elf(&linked);
    let good = check(image.clone(), &d, &units);
    assert!(good.data_issues.is_empty(), "{:?}", good.data_issues);
    assert_eq!(good.data_checked, 2);
    for off in [0, 3, 4, 7] {
        let mut changed = image.clone();
        let table = changed.segments.iter_mut().find(|s| s.addr == base).unwrap();
        table.data[off] ^= 1;
        let report = check(changed, &d, &units);
        assert_eq!(report.data_issues.len(), 1, "{:?}", report.data_issues);
        assert!(
            report.data_issues[0].contains(&format!("panel: initial value differs at offset {off}:")),
            "{:?}",
            report.data_issues
        );
    }
    let mut gap = image;
    assert!(gap.set_unknown(base, base + 4));
    gap.segments.iter_mut().find(|s| s.addr == base + 4).unwrap().addr += 1;
    let report = check(gap, &d, &units);
    assert!(
        report
            .data_issues
            .iter()
            .any(|s| s.contains("panel: object") && s.contains("outside the image"))
    );
}

/// Two read-only sections that touch: `panel` in the first, eight bytes of it, and `rest`
/// in the second.  `SIZE` is the size the symbol table gives `panel`.
const TWO_SECTIONS_S: &str = "\t.section .one,\"a\",%progbits
\t.global panel
\t.type panel, %object
panel:
\t.word 0x12345678
\t.word 0x34567890
\t.size panel, SIZE
\t.section .two,\"a\",%progbits
\t.global rest
\t.type rest, %object
rest:
\t.word 0x56789012
\t.size rest, 4
";

/// The name of a section does not make it part of another (a follow-up of issue #240).
/// The comparison of an initial value puts together the pieces that `Image::set_unknown`
/// cut a section into, and took a section for such a piece where it began at an end of a
/// range of unknown bytes under the name of the section before it.  Two sections of an ELF
/// file may have one name (`objcopy --rename-section` makes the second of two that touch
/// a namesake of the first), and a range ends with its section as well as inside one.
///
/// What is right: an object is in the image where one section of the file holds all its
/// bytes, and what is compared is those bytes.  Declaring bytes unknown changes neither.
/// - `panel` as the file has it (eight bytes, to the end of its section) is compared whole
///   whatever is declared unknown, across the cut in the middle of it, and a byte changed
///   on either side of the cut is a difference at its offset;
/// - `panel` as a source of twelve bytes has it lies across the two sections: no section
///   holds it, with or without a range and under either name, and it is reported as
///   outside the image.  It was compared, and found equal, where the sections had one
///   name and a range ended or began at their boundary.
///
/// And the pieces of a section are put together where the image has them one after the
/// other in memory and in the file: a piece that is loaded from elsewhere is not the rest
/// of the one before it.
#[test]
fn initial_data_is_not_joined_across_sections_of_one_name() {
    if !toolchain() {
        return;
    }
    let d = dir("initial-two-sections");
    const BASE: u32 = 0xd1c0_0000;
    let code = "unsigned width = 12;\nunsigned get(unsigned x) { return x + width; }\n";
    let ld = "SECTIONS {
        .text 0x8000000 : { *(.text*) }
        .data 0x20000000 : AT(0x8000100) { *(.data*) }
        .one 0xd1c00000 : AT(0x8000200) { *(.one) }
        .two : { *(.two) }
    }";
    // (The file whose table gives `panel` `size` bytes, as it is linked and with its second
    // section called as the first is.)
    let build = |tag: &str, size: u32| -> [Image; 2] {
        let data = TWO_SECTIONS_S.replace("SIZE", &size.to_string());
        let linked = link(&d, tag, ld, &[("panel.c", code), ("tables.s", &data)]);
        let renamed = d.join(format!("{tag}-one-name.elf"));
        run(Command::new("arm-none-eabi-objcopy")
            .args(["--rename-section", ".two=.one"])
            .arg(d.join(format!("{tag}.elf")))
            .arg(&renamed));
        let same = Image::from_elf(&std::fs::read(&renamed).unwrap()).expect("load ELF");
        let images = [elf(&linked), same];
        for (image, second) in images.iter().zip([".two", ".one"]) {
            let (one, two) = (image.segment_at(BASE).unwrap(), image.segment_at(BASE + 8).unwrap());
            assert_eq!((one.name.as_str(), one.addr, one.data.len()), (".one", BASE, 8));
            assert_eq!((two.name.as_str(), two.addr, two.data.len()), (second, BASE + 8, 4));
            // (They touch in the file as well: one after the other where they are loaded from.)
            assert_eq!((one.load_addr, two.load_addr), (Some(0x800_0200), Some(0x800_0208)));
            assert!(!one.writable && !one.exec && !two.writable && !two.exec);
        }
        images
    };
    // (What is declared unknown: nothing, then ranges that end or begin where the two
    // sections meet, lie across that place, or do not reach it.)
    let ranges: [&[(u32, u32)]; 8] = [
        &[],
        &[(4, 8)],
        &[(8, 12)],
        &[(0, 8)],
        &[(4, 8), (8, 12)],
        &[(6, 10)],
        &[(0, 12)],
        &[(2, 6)],
    ];
    let declared = |image: &Image, ranges: &[(u32, u32)]| {
        let mut image = image.clone();
        for &(lo, hi) in ranges {
            assert!(image.set_unknown(BASE + lo, BASE + hi), "{lo}-{hi}");
        }
        image
    };
    let issues = |r: &Report| -> Vec<String> {
        let mut all = r.data_issues.clone();
        all.sort();
        all
    };

    // `panel` in its section, and `rest` in the other.
    let within = "const unsigned panel[2] = { 0x12345678, 0x34567890 };
                  const unsigned rest[1] = { 0x56789012 };\n";
    let units = [("panel.c", &*format!("{within}{code}"))];
    for (image, name) in build("within", 8).iter().zip(["two names", "one name"]) {
        for unknown in ranges {
            let what = format!("{name}, {unknown:?}");
            let image = declared(image, unknown);
            let good = check(image.clone(), &d, &units);
            assert_eq!(*status(&good, "get"), Status::Proved, "{what}:\n{}", describe(&good));
            assert!(good.data_issues.is_empty(), "{what}: {:?}", good.data_issues);
            assert_eq!(good.data_checked, 3, "{what}");
            // One byte of the file is another one: that byte, of that object, differs.
            for at in [0u32, 3, 4, 7, 8, 11] {
                let mut changed = image.clone();
                let held = (changed.segments.iter_mut())
                    .find(|s| s.addr <= BASE + at && BASE + at - s.addr < s.data.len() as u32)
                    .unwrap();
                held.data[(BASE + at - held.addr) as usize] ^= 1;
                let (object, offset) = if at < 8 { ("panel", at) } else { ("rest", at - 8) };
                let report = check(changed, &d, &units);
                assert_eq!(report.data_issues.len(), 1, "{what}, {at}: {:?}", report.data_issues);
                assert!(
                    report.data_issues[0].starts_with(&format!("{object}: initial value differs at offset {offset}:")),
                    "{what}, {at}: {:?}",
                    report.data_issues
                );
            }
        }
    }

    // `panel` across the two sections: what the source says of it is not in the file.
    let across = "const unsigned panel[3] = { 0x12345678, 0x34567890, 0x56789012 };\n";
    let units = [("panel.c", &*format!("{across}{code}"))];
    let outside = [format!("panel: object at {BASE:#x} is outside the image")];
    for (image, name) in build("across", 12).iter().zip(["two names", "one name"]) {
        for unknown in ranges {
            let what = format!("{name}, {unknown:?}");
            let report = check(declared(image, unknown), &d, &units);
            assert_eq!(
                *status(&report, "get"),
                Status::Proved,
                "{what}:\n{}",
                describe(&report)
            );
            assert_eq!(issues(&report), outside, "{what}");
            assert_eq!(report.data_checked, 1, "{what}: only width is compared");
        }
    }

    // The pieces of one section, of which the second is loaded from somewhere else: the
    // file does not have the eight bytes of `panel` one after the other.
    let units = [("panel.c", &*format!("{within}{code}"))];
    let [image, _] = build("apart", 8);
    let mut apart = declared(&image, &[(0, 4)]);
    let second = apart.segments.iter_mut().find(|s| s.addr == BASE + 4).unwrap();
    assert_eq!(second.load_addr, Some(0x800_0204));
    second.load_addr = Some(0x800_0304);
    let report = check(apart, &d, &units);
    assert_eq!(issues(&report), outside, "loaded from elsewhere");
}

/// Issue #66: a store through a pointer, then a read of a constant the source only declares.
const STORE_THEN_CONST: &str = "#include <stdint.h>
extern const uint16_t kw;
extern uint8_t o1[80], o2[80], o3[80], o4[80];

void f(uint8_t *out, uint32_t v)
{
    out[0] = v >> 8;
    out[1] = v;
    out[2] = kw >> 8;
    out[3] = kw;
}
";

/// The binary of `f` (`BODY` replaced), then `kw` among four 80-byte objects the source may
/// modify: they cut the read-only memory of a raw image into five pieces.
const STORE_THEN_CONST_S: &str = "\t.syntax unified
\t.thumb
\t.text
\t.global f
\t.type f, %function
\t.thumb_func
f:
BODY
\tbx lr
\t.ltorg
\t.size f, . - f
\t.align 2
o1: .space 80
\t.word 1
o2: .space 80
kw: .hword 0x1234
\t.hword 0x5678
o3: .space 80
\t.word 3
o4: .space 80
\t.word 4
\t.global o1, o2, o3, o4, kw
";

#[test]
fn stores_miss_declared_constants() {
    if !toolchain() {
        return;
    }
    let d = dir("declared-const");
    const STORES: &str = "\tlsrs r3, r1, #8\n\tstrb r3, [r0, #0]\n\tstrb r1, [r0, #1]\n";
    const TAIL: &str = "\tlsrs r3, r2, #8\n\tstrb r3, [r0, #2]\n\tstrb r2, [r0, #3]\n";
    const LOAD: &str = "\tldr r2, =kw\n\tldrh r2, [r2]\n";
    let body = |b: String| STORE_THEN_CONST_S.replace("BODY", &b);
    // As the source orders it; the constant read before the stores (right only if they
    // cannot land on it); the constant's value folded in; the half-word after it.
    let in_order = body(format!("{STORES}{LOAD}{TAIL}"));
    let hoisted = body(format!("{LOAD}{STORES}{TAIL}"));
    let folded = body(format!("{STORES}\tldr r2, =0x1234\n{TAIL}"));
    let other = body(format!("{STORES}\tldr r2, =kw\n\tldrh r2, [r2, #2]\n{TAIL}"));
    let declared = STORE_THEN_CONST.to_string();
    let defined = format!("{declared}const uint16_t kw = 0x1234;\n");
    let three = declared.replace(", o4[80]", "");
    // `kw` modifiable (declared without `const`): a store may land on it.
    let modifiable = declared.replace("extern const uint16_t kw;", "extern uint16_t kw;");
    // (binary, source, proved?)
    let cases = [
        ("in order", &in_order, "declared", &declared, true),
        ("in order", &in_order, "defined", &defined, true),
        ("in order", &in_order, "three objects", &three, true),
        ("hoisted", &hoisted, "declared", &declared, true),
        ("hoisted", &hoisted, "three objects", &three, true),
        ("folded", &folded, "declared", &declared, true),
        ("hoisted", &hoisted, "modifiable", &modifiable, false),
        ("folded", &folded, "modifiable", &modifiable, false),
        ("other", &other, "declared", &declared, false),
        ("other", &other, "defined", &defined, false),
    ];
    for (tag, text, what, src, proved) in cases {
        let l = link(&d, "fw", "SECTIONS { .text 0x1000 : { *(.text*) } }", &[("f.s", text)]);
        let mut nm = l.nm.clone();
        for name in ["kw", "o1", "o2", "o3", "o4"] {
            nm = retype(&nm, name, "R");
        }
        let mut image = Image::from_raw(&l.bin, 0x1000, &nm).expect("load raw image");
        image.profile = image.profile.declared(Some("cortex-m0"), None).unwrap();
        let r = check(image, &d, &[("f.c", src)]);
        let s = status(&r, "f");
        if proved {
            assert_eq!(*s, Status::Proved, "{tag}, {what}:\n{}", describe(&r));
        } else {
            assert!(
                matches!(s, Status::Mismatch(_)),
                "{tag}, {what}: wrong binary not rejected:\n{}",
                describe(&r)
            );
        }
    }
}

/// Two constants among ten objects the source may modify, which cut the read-only memory
/// into eleven pieces: one condition per piece and store says the store misses it, and the
/// solver is first asked without them (see `Ctx::prove_lazily`).  A binary that reads both
/// constants before every store is right only if no store lands on either; one that reads
/// a constant the source may modify, or the wrong half-word, is not.
#[test]
fn stores_miss_constants_among_many_pieces() {
    if !toolchain() {
        return;
    }
    let d = dir("declared-const-many");
    let objs: Vec<String> = (1..=10).map(|i| format!("o{i}")).collect();
    let mut data = String::new();
    for (i, o) in objs.iter().enumerate() {
        data += &format!("{o}: .space 80\n\t.word {}\n", i + 100);
        if i == 2 {
            data += "kw: .hword 0x1234\n\t.hword 0x5678\n";
        }
        if i == 7 {
            data += "kv: .hword 0x9abc\n\t.hword 0xdef0\n";
        }
    }
    let asm = |kv_at: u32| {
        format!(
            "\t.syntax unified\n\t.thumb\n\t.text\n\t.global f\n\t.type f, %function\n\t.thumb_func\nf:\n\
             \tpush {{r4}}\n\tldr r2, =kw\n\tldrh r2, [r2]\n\tldr r4, =kv\n\tldrh r4, [r4, #{kv_at}]\n\
             \tlsrs r3, r1, #8\n\tstrb r3, [r0, #0]\n\tstrb r1, [r0, #1]\n\
             \tlsrs r3, r2, #8\n\tstrb r3, [r0, #2]\n\tstrb r2, [r0, #3]\n\
             \tlsrs r3, r4, #8\n\tstrb r3, [r0, #4]\n\tstrb r4, [r0, #5]\n\
             \tpop {{r4}}\n\tbx lr\n\t.ltorg\n\t.size f, . - f\n\t.align 2\n{data}\t.global kw, kv, {}\n",
            objs.join(", ")
        )
    };
    let decls: String = objs.iter().map(|o| format!("{o}[80], ")).collect();
    let declared = format!(
        "#include <stdint.h>\nextern const uint16_t kw, kv;\nextern uint8_t {};\n\n\
         void f(uint8_t *out, uint32_t v)\n{{\n    out[0] = v >> 8;\n    out[1] = v;\n    \
         out[2] = kw >> 8;\n    out[3] = kw;\n    out[4] = kv >> 8;\n    out[5] = kv;\n}}\n",
        decls.trim_end_matches(", ")
    );
    let kw_modifiable = declared.replace(
        "extern const uint16_t kw, kv;",
        "extern const uint16_t kv;\nextern uint16_t kw;",
    );
    let kv_modifiable = declared.replace(
        "extern const uint16_t kw, kv;",
        "extern const uint16_t kw;\nextern uint16_t kv;",
    );
    let (hoisted, other) = (asm(0), asm(2));
    // (binary, source, proved?)
    let cases = [
        ("hoisted", &hoisted, "declared", &declared, true),
        ("hoisted", &hoisted, "kw modifiable", &kw_modifiable, false),
        ("hoisted", &hoisted, "kv modifiable", &kv_modifiable, false),
        ("other", &other, "declared", &declared, false),
    ];
    for (tag, text, what, src, proved) in cases {
        let l = link(&d, "fw", "SECTIONS { .text 0x1000 : { *(.text*) } }", &[("f.s", text)]);
        let mut nm = l.nm.clone();
        for name in objs.iter().map(String::as_str).chain(["kw", "kv"]) {
            nm = retype(&nm, name, "R");
        }
        let mut image = Image::from_raw(&l.bin, 0x1000, &nm).expect("load raw image");
        image.profile = image.profile.declared(Some("cortex-m0"), None).unwrap();
        let r = check(image, &d, &[("f.c", src)]);
        let s = status(&r, "f");
        if proved {
            assert_eq!(*s, Status::Proved, "{tag}, {what}:\n{}", describe(&r));
        } else {
            assert!(
                matches!(s, Status::Mismatch(_)),
                "{tag}, {what}: wrong binary not rejected:\n{}",
                describe(&r)
            );
        }
    }
}

/// String literals the binary does not hold (the compiler computed what is read from them):
/// their bytes are what the source reads, at a known offset or not.
#[test]
fn literal_bytes_not_in_the_binary() {
    if !toolchain() {
        return;
    }
    let d = dir("literal-bytes");
    let src = "unsigned char bit(unsigned i)\n{\n    return \"\\x01\\x02\\x04\\x08\\x10\\x20\\x40\\x80\"[i & 7];\n}\n\
               \nunsigned char third(void)\n{\n    return \"vwxyz\"[2];\n}\n";
    let asm = |one: u32, third: char| {
        format!(
            "\t.syntax unified\n\t.thumb\n\t.text\n\t.global bit\n\t.type bit, %function\n\t.thumb_func\nbit:\n\
             \tmovs r1, #7\n\tands r0, r1\n\tmovs r1, #{one}\n\tlsls r1, r0\n\tuxtb r0, r1\n\tbx lr\n\t.size bit, . - bit\n\
             \t.global third\n\t.type third, %function\n\t.thumb_func\nthird:\n\tmovs r0, #{}\n\tbx lr\n\t.size third, . - third\n",
            third as u32
        )
    };
    // (binary, which function, proved?)
    let cases = [
        (asm(1, 'x'), "bit", true),
        (asm(1, 'x'), "third", true),
        (asm(2, 'x'), "bit", false),
        (asm(1, 'y'), "third", false),
    ];
    for (text, f, proved) in cases {
        let l = link(&d, "fw", "SECTIONS { .text 0x1000 : { *(.text*) } }", &[("f.s", &text)]);
        let mut image = Image::from_raw(&l.bin, 0x1000, &l.nm).expect("load raw image");
        image.profile = image.profile.declared(Some("cortex-m0"), None).unwrap();
        let r = check(image, &d, &[("f.c", src)]);
        let s = status(&r, f);
        if proved {
            assert_eq!(*s, Status::Proved, "{f}:\n{}", describe(&r));
        } else {
            assert!(
                matches!(s, Status::Mismatch(_)),
                "{f}: wrong binary not rejected:\n{}",
                describe(&r)
            );
        }
    }
}

/// Issue #132, as reported: a raw image records none of its build's options, so whether it
/// was built with strict aliasing is not known.  GCC at `-Os` (strict aliasing on) keeps the
/// screen count of a fixed-address stack in a register across stores of pointers into the
/// stack, and passes it to the next call; read with `-fno-strict-aliasing`, one of those
/// stores lands on the count when the count is one past the last slot, and the source then
/// passes the pointer stored.  The function is proved under strict aliasing only, and under
/// the other reading the callee is too costly to follow within the work limit: the result
/// is INCONCLUSIVE naming both readings (it was BOUNDED, "0 paths proved", naming neither).
/// The ELF, whose options GCC recorded (`-g`), is proved; so is the raw image given the
/// compiler and the build's command line (`--compiler gcc-... --options -Os`: GCC turns
/// strict aliasing on at `-Os`), but not given `--options -Os` alone (that `-Os` turns it
/// on is GCC's default, not the language's); and the raw image for a source that reads the
/// count once, which means the same under both readings.  A binary that
/// passes another slot is not proved.
const SCREEN: &str = "volatile unsigned int sink;
void draw(unsigned int x, unsigned int y) { sink = x ^ (y << 3); }
unsigned int onboarded(void) { return sink; }
void display(unsigned int slot)
{
    unsigned int h = slot;
    for (unsigned int i = 0; i < slot; i++) {
        h = h * 33 + sink;
        if (h & 1)
            draw(h, i);
        else if (h & 2)
            sink = h ^ i;
    }
    sink = h;
}
unsigned int next(unsigned int b) { return b + 1; }
";

/// The button handler of issue #132: the count read where it is used, the slot passed being
/// `passed`; or (`once`) the count read once, after the call that may change it.
fn button(once: bool, passed: &str) -> String {
    let body = if once {
        "        if (!onboarded()) {
            unsigned int top = COUNT - 1;
            STACK[top].elements = (const void *)0x123074;
            STACK[top].callback = (void *)next;
            display(top);
        } else {
            display(COUNT - 1);
        }
"
        .to_string()
    } else {
        format!(
            "        if (!onboarded()) {{
            STACK[COUNT - 1].elements = (const void *)0x123074;
            STACK[COUNT - 1].callback = (void *)next;
        }}
        display({passed});
"
        )
    };
    format!(
        "typedef struct {{ const void *elements; void *callback; }} slot_t;
#define STACK ((slot_t *)0x20001000)
#define COUNT (*(unsigned int *)0x20001020)
extern unsigned int onboarded(void);
extern void display(unsigned int slot);
extern unsigned int next(unsigned int b);
unsigned int button(unsigned int b)
{{
    if (b == 0x80000003u) {{
{body}    }}
    return 1;
}}
"
    )
}

#[test]
fn unrecorded_strict_aliasing_names_both_readings() {
    if !toolchain() {
        return;
    }
    let d = dir("issue-132");
    let ld =
        "SECTIONS { .text 0x100000 : { *(.text*) *(.rodata*) } .bss 0x20000000 (NOLOAD) : { *(.bss*) *(COMMON) } }";
    let source = button(false, "COUNT - 1");
    let units = [("ux.c", source.as_str()), ("screen.c", SCREEN)];
    let l = link(&d, "fw", ld, &units);
    // The ELF records -Os: strict aliasing, proved.
    let r = check(elf(&l), &d, &units);
    assert_eq!(*status(&r, "button"), Status::Proved, "ELF:\n{}", describe(&r));
    // The raw image records nothing: proved under one reading only.
    let r = check(raw_at(&l, 0x100000), &d, &units);
    assert!(
        matches!(status(&r, "button"), Status::Inconclusive(why)
            if why.starts_with("not_sure: proved where accesses through incompatible types do not meet (strict aliasing), but where they may (-fno-strict-aliasing): ")),
        "raw image:\n{}",
        describe(&r)
    );
    // The compiler and the build's command line given (a fact as the records are): GCC at
    // -Os, strict aliasing, proved; -fstrict-aliasing named, proved whatever the compiler;
    // -Os without a compiler known settles nothing; -fno-strict-aliasing, not proved.
    let gcc = Some("gcc-13.2.1");
    let given =
        |compiler: Option<&str>, options: &str| check_given(raw_at(&l, 0x100000), &d, &units, compiler, Some(options));
    for (compiler, options) in [(gcc, "-Os"), (None, "-Os -fstrict-aliasing")] {
        let r = given(compiler, options);
        assert_eq!(
            *status(&r, "button"),
            Status::Proved,
            "{compiler:?} --options {options}:\n{}",
            describe(&r)
        );
    }
    let r = given(None, "-Os");
    assert!(
        matches!(status(&r, "button"), Status::Inconclusive(why) if why.starts_with("not_sure: proved where")),
        "--options -Os, no compiler:\n{}",
        describe(&r)
    );
    let r = given(gcc, "-Os -fno-strict-aliasing");
    assert!(
        *status(&r, "button") != Status::Proved,
        "--options -Os -fno-strict-aliasing:\n{}",
        describe(&r)
    );
    // Read once, the count means the same under both readings: proved, nothing assumed.
    let once = button(true, "");
    let once_units = [("ux.c", once.as_str()), ("screen.c", SCREEN)];
    let l = link(&d, "fw-once", ld, &once_units);
    let r = check(raw_at(&l, 0x100000), &d, &once_units);
    assert_eq!(*status(&r, "button"), Status::Proved, "read once:\n{}", describe(&r));
    let f = r.funcs.iter().find(|f| f.name == "button").unwrap();
    assert!(f.assumes.is_empty(), "read once: {:?}", f.assumes);
    // A wrong binary: another slot passed.
    let wrong = button(false, "COUNT - 2");
    let l = link(&d, "fw-wrong", ld, &[("ux.c", &wrong), ("screen.c", SCREEN)]);
    for (form, image) in [("raw", raw_at(&l, 0x100000)), ("ELF", elf(&l))] {
        let r = check(image, &d, &units);
        assert!(
            *status(&r, "button") != Status::Proved,
            "{form}: wrong binary proved:\n{}",
            describe(&r)
        );
    }
}

/// The first reading of an unknown query is arbitrary. Each object
/// needs its own verdict even when several depend on the same query.
#[test]
fn initial_data_must_differ_under_every_reading() {
    let src = r#"
#if __has_builtin(__builtin_example)
const unsigned arch = 7;
const unsigned pair[2] = {4, 2};
#else
const unsigned arch = 6;
const unsigned pair[2] = {1, 5};
#endif
const unsigned independent = 3;
"#;
    let symbols = "8000 4 R arch\n8004 8 R pair\n800c 4 R independent\n";
    for arch in [6u32, 7, 8] {
        let data: Vec<_> = [arch, 1, 2, 3].into_iter().flat_map(u32::to_le_bytes).collect();
        let image = Image::from_raw(&data, 0x8000, symbols).unwrap();
        let prog = cverif::c::parse_text("init.c", src, &cverif::c::Options::for_image(&image)).unwrap();
        let r = verify(&prog, &image, &Options::default());
        assert_eq!(r.data_checked, 3);
        assert_eq!(
            r.data_issues.len(),
            1 + usize::from(arch == 8),
            "{arch}: {:?}",
            r.data_issues
        );
        assert!(r.data_issues.iter().any(|d| d.starts_with("pair:")));
        assert_eq!(
            r.data_unverified.len(),
            usize::from(arch != 8),
            "{:?}",
            r.data_unverified
        );
        assert!(
            r.data_unverified
                .iter()
                .all(|d| d.starts_with("arch:") && d.contains("not_sure"))
        );
        assert_eq!(r.bin_constants, 4);
    }
}

#[test]
fn unreadable_alternative_does_not_decide_initial_data() {
    let src = r#"
#if __has_builtin(__builtin_example)
#include "unavailable-alternative.h"
const unsigned arch = 7;
#else
const unsigned arch = 6;
#endif
"#;
    for arch in [6u32, 7] {
        let image = Image::from_raw(&arch.to_le_bytes(), 0x8000, "8000 4 R arch\n").unwrap();
        let prog = cverif::c::parse_text("init.c", src, &cverif::c::Options::for_image(&image)).unwrap();
        let r = verify(&prog, &image, &Options::default());
        assert!(r.data_issues.is_empty(), "{:?}", r.data_issues);
        assert_eq!(r.data_unverified.len(), 1);
        assert!(r.data_unverified[0].contains("unavailable-alternative.h"));
        assert_eq!(r.bin_constants, 0);
    }
}
