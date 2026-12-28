//! The statics of the units of a link-time optimised link (issue #260).
//!
//! GCC's link-time optimisation compiles the `-flto` units again as the partitions of the
//! link.  The symbol table of the image then names no file for what they define: the local
//! symbols follow a `FILE` symbol without a name, the statics of one name in several units
//! are renamed `name.lto_priv.N` in no order of the units, and those the partitions share
//! are global symbols.  Which symbol is which unit's static is then told by what the image
//! does say: the unit its debug information records as declaring what is at an address,
//! the code of the unit's own functions, the contents, and the objects that point to the
//! static.  What none of them tells stays unplaced, and whatever the choice rested on, the
//! functions and the contents are compared at the place chosen: a source changed in one
//! unit is that unit's difference.
//!
//! The corpus is `tests/corpus/lto_units`.  The tests that need the compiler check that it
//! made the image they are about (`.lto_priv` symbols, a `FILE` symbol without a name) and
//! are skipped otherwise; the last ones need no compiler.

#[path = "support/cc_cache.rs"]
mod cc_cache;
#[path = "support/toolchain.rs"]
mod toolchain;

use cverif::verify::{FuncReport, Options, Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const CC: &str = "arm-none-eabi-gcc";
const FLAGS: &[&str] = &[
    "-mcpu=cortex-m4",
    "-mthumb",
    "-Os",
    "-ffunction-sections",
    "-fdata-sections",
];

fn corpus(f: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/lto_units")
        .join(f)
}

/// A linked image and its link map.
struct Built {
    elf: Vec<u8>,
    map: String,
}

/// Compiles `units` (each with `-flto`, or without) and links them with link-time
/// optimisation.  `debug` is `-g` or `-g0`, for the units and the link alike; `keep` are the
/// functions and objects the link keeps besides `main`.  None, after a `skipping` line, when the
/// toolchain is absent or cannot make such a link.
fn build(units: &[(&str, bool)], debug: &str, defines: &[&str], link: &[&str], keep: &[&str]) -> Option<Built> {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let what = "the link-time optimisation tests";
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lto_units");
    std::fs::create_dir_all(&dir).unwrap();
    let uniq = format!("{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed));
    let mut objs = Vec::new();
    for (file, lto) in units {
        let o = dir.join(format!("{uniq}-{file}.o"));
        let mut cmd = Command::new(CC);
        cmd.args(FLAGS).arg(debug).arg("-c");
        if *lto {
            cmd.arg("-flto");
        }
        for d in defines {
            cmd.arg(format!("-D{d}"));
        }
        cmd.arg(corpus(file)).arg("-o").arg(&o);
        match toolchain::try_run(&mut cmd, what)? {
            Ok(_) => objs.push(o),
            Err(e) => {
                eprintln!("skipping {what}: {CC} cannot compile {file} for link-time optimisation: {e}");
                return None;
            }
        }
    }
    let (elf, map) = (dir.join(format!("{uniq}.elf")), dir.join(format!("{uniq}.map")));
    let mut cmd = Command::new(CC);
    cmd.args(FLAGS)
        .arg(debug)
        .args([
            "-flto",
            "-nostartfiles",
            "-nostdlib",
            "-Wl,-e,main",
            "-Wl,--gc-sections",
        ])
        .args(link);
    for k in keep {
        cmd.arg(format!("-Wl,--undefined={k}"));
    }
    cmd.arg(format!("-Wl,-Map={}", map.display()))
        .args(&objs)
        .arg("-o")
        .arg(&elf);
    if let Err(e) = toolchain::try_run(&mut cmd, what)? {
        eprintln!("skipping {what}: {CC} cannot link with link-time optimisation: {e}");
        return None;
    }
    let built = Built {
        elf: std::fs::read(&elf).unwrap(),
        map: std::fs::read_to_string(&map).unwrap(),
    };
    for f in objs.iter().chain([&elf, &map]) {
        let _ = std::fs::remove_file(f);
    }
    Some(built)
}

/// One symbol of an ELF file's symbol table.
struct Sym {
    name: String,
    /// `STT_OBJECT` 1, `STT_FUNC` 2, `STT_FILE` 4.
    ty: u8,
    global: bool,
}

/// The symbol table of a 32-bit little-endian ELF file, in its order.
fn symtab(elf: &[u8]) -> Vec<Sym> {
    let u16le = |o: usize| u16::from_le_bytes([elf[o], elf[o + 1]]) as usize;
    let u32le = |o: usize| u32::from_le_bytes([elf[o], elf[o + 1], elf[o + 2], elf[o + 3]]) as usize;
    let (shoff, shentsize, shnum) = (u32le(32), u16le(46), u16le(48));
    let section = |i: usize| shoff + i * shentsize;
    let mut out = Vec::new();
    for s in (0..shnum).map(section).filter(|&s| u32le(s + 4) == 2) {
        let (offset, size, strings) = (u32le(s + 16), u32le(s + 20), u32le(section(u32le(s + 24)) + 16));
        for o in (offset..offset + size).step_by(16) {
            let name = &elf[strings + u32le(o)..];
            let name = &name[..name.iter().position(|&b| b == 0).unwrap()];
            out.push(Sym {
                name: String::from_utf8_lossy(name).into_owned(),
                ty: elf[o + 12] & 0xf,
                global: elf[o + 12] >> 4 != 0,
            });
        }
    }
    out
}

/// How many symbols of this type are named `name` under a name made unique by the link
/// (`name.lto_priv.N`).
fn renamed(syms: &[Sym], name: &str, ty: u8) -> usize {
    let prefix = format!("{name}.lto_priv.");
    syms.iter()
        .filter(|s| s.ty == ty && s.name.starts_with(&prefix))
        .count()
}

/// Whether the image has the symbols of a link's partition: a `FILE` symbol without a name.
fn has_partition(syms: &[Sym]) -> bool {
    syms.iter().any(|s| s.ty == 4 && s.name.is_empty())
}

/// Verifies the image against these sources of the corpus, with or without its link map.
fn check(built: &Built, sources: &[&str], defines: &[&str], with_map: bool) -> Report {
    let tables = if with_map { vec![built.map.clone()] } else { Vec::new() };
    let image = cverif::inputs::load(&built.elf, 0, &[], &tables, None).expect("load the image");
    let mut copts = cverif::c::Options::for_image(&image);
    for d in defines {
        copts.defines.push((d.to_string(), "1".to_string()));
    }
    let paths: Vec<PathBuf> = sources.iter().map(|s| corpus(s)).collect();
    let prog = cverif::c::parse_files(&paths, &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 2;
    verify(&prog, &image, &opts)
}

fn named<'a>(r: &'a Report, name: &str) -> Vec<&'a FuncReport> {
    r.funcs.iter().filter(|f| f.name == name).collect()
}

fn func<'a>(r: &'a Report, name: &str) -> &'a FuncReport {
    match named(r, name)[..] {
        [f] => f,
        ref all => panic!("{name}: {} results", all.len()),
    }
}

/// Every one of these functions has a result (`twice`: two of them, one per unit) and each
/// is proved, and no object differs or is left uncompared.
#[track_caller]
fn expect_clean(r: &Report, what: &str, once: &[&str], twice: &[&str]) {
    for (names, count) in [(once, 1), (twice, 2)] {
        for name in names {
            let all = named(r, name);
            assert_eq!(all.len(), count, "{what}: results of {name}");
            for f in all {
                assert_eq!(f.status, Status::Proved, "{what}: {name}");
            }
        }
    }
    assert!(r.data_issues.is_empty(), "{what}: {:?}", r.data_issues);
    assert!(r.data_unverified.is_empty(), "{what}: {:?}", r.data_unverified);
}

const TWO: &[(&str, bool)] = &[("a.c", true), ("b.c", true)];
const KEEP: &[&str] = &["bump", "other"];

/// `a.c` and `b.c` linked with their debug information, or None where the compiler did not
/// rename the statics of one name.
fn two_units(debug: &str, defines: &[&str]) -> Option<Built> {
    let b = build(TWO, debug, defines, &[], KEEP)?;
    let syms = symtab(&b.elf);
    if !has_partition(&syms) || renamed(&syms, "count", 1) != 2 || renamed(&syms, "helper", 2) != 2 {
        eprintln!("skipping: {CC} did not rename the statics of one name of two -flto units");
        return None;
    }
    Some(b)
}

/// Case 1 of the issue: two `-flto` units have a static object `count` and a static
/// function `helper`.  The debug information says which `count.lto_priv.N` and which
/// `helper.lto_priv.N` each unit declares.
#[test]
fn statics_of_one_name_are_each_units_own() {
    for defines in [&[][..], &["DISTINCT"]] {
        let Some(b) = two_units("-g", defines) else { return };
        for with_map in [true, false] {
            let what = format!("{defines:?}, map {with_map}");
            let r = check(&b, &["a.c", "b.c"], defines, with_map);
            expect_clean(&r, &what, &["bump", "other", "main"], &["helper"]);
            // (The two `count`: zero-initialised ones are compared too.)
            assert_eq!(r.data_checked, 2, "{what}");
        }
    }
}

/// A source changed in one unit only is a difference of that unit's function, and of no
/// other: the other unit's static of the same name is not taken for it, and its own
/// function is still proved.
#[test]
fn a_change_in_one_unit_is_that_units_difference() {
    let Some(b) = two_units("-g", &[]) else { return };
    for (define, changed, same) in [("CHANGE_A", "bump", "other"), ("CHANGE_B", "other", "bump")] {
        let r = check(&b, &["a.c", "b.c"], &[define], true);
        let helpers = named(&r, "helper");
        let count = |want: fn(&Status) -> bool| helpers.iter().filter(|f| want(&f.status)).count();
        assert_eq!(count(|s| matches!(s, Status::Mismatch(_))), 1, "{define}: {helpers:?}");
        assert_eq!(count(|s| *s == Status::Proved), 1, "{define}: {helpers:?}");
        // Which is which: the caller of the changed unit differs with it, or rests on the
        // one that differs; the other unit's is proved, and rests on nothing that differs.
        let differs = |m: &(String, String)| m.0 == "helper" && m.1.starts_with("MISMATCH");
        let f = func(&r, changed);
        assert!(
            matches!(f.status, Status::Mismatch(_)) || f.modulo.iter().any(differs),
            "{define}: {f:?}"
        );
        let f = func(&r, same);
        assert_eq!(f.status, Status::Proved, "{define}: {same}");
        assert!(!f.modulo.iter().any(differs), "{define}: {f:?}");
        assert!(r.data_issues.is_empty(), "{define}: {:?}", r.data_issues);
    }
}

/// The two `count` have different initial contents, and the source of one unit is given
/// the other's: that is a difference of the unit's object (its functions use the object
/// the debug information and their code say, whose contents are not the source's), not
/// hidden by taking the other unit's object for it.  Without debug information the two
/// objects of the changed sources have the same contents and nothing places them: nothing
/// that uses them is proved.
#[test]
fn a_changed_initial_value_is_not_the_other_units_object() {
    let Some(b) = two_units("-g", &["DISTINCT"]) else {
        return;
    };
    let r = check(&b, &["a.c", "b.c"], &["DISTINCT", "CHANGE_A_VALUE"], true);
    let [issue] = &r.data_issues[..] else {
        panic!("{:?}", r.data_issues)
    };
    assert!(
        issue.contains("count") && issue.contains("initial value differs"),
        "{issue}"
    );
    for f in ["bump", "other"] {
        assert_eq!(func(&r, f).status, Status::Proved, "{f}");
    }

    let Some(b) = two_units("-g0", &["DISTINCT"]) else {
        return;
    };
    // (As built, the contents tell the two apart.)
    let r = check(&b, &["a.c", "b.c"], &["DISTINCT"], true);
    expect_clean(&r, "contents", &["bump", "other", "main"], &["helper"]);
    let r = check(&b, &["a.c", "b.c"], &["DISTINCT", "CHANGE_A_VALUE"], true);
    for f in r.funcs.iter().filter(|f| f.name != "main") {
        assert_ne!(f.status, Status::Proved, "{}", f.name);
    }
}

/// Without debug information nothing the image says tells the two zero-initialised `count`
/// apart (the functions that use them are the two `helper`, which are not told apart
/// either): they stay unplaced, and what uses them is not proved, whether the source is the
/// one the image was built from or not.  Nothing is guessed from the numbers in the names.
#[test]
fn statics_nothing_tells_apart_stay_unplaced() {
    let Some(b) = two_units("-g0", &[]) else { return };
    for defines in [&[][..], &["CHANGE_A"], &["CHANGE_B"]] {
        let r = check(&b, &["a.c", "b.c"], defines, true);
        assert_eq!(func(&r, "main").status, Status::Proved, "{defines:?}");
        for f in r.funcs.iter().filter(|f| f.name != "main") {
            assert!(
                matches!(f.status, Status::Unsupported(_) | Status::Inconclusive(_)),
                "{defines:?}: {} is {:?}",
                f.name,
                f.status
            );
        }
        let located = |f: &&FuncReport| f.status.detail().contains("could not be located");
        assert!(r.funcs.iter().any(|f| located(&f)), "{defines:?}: {:?}", r.funcs);
    }
}

/// Case 2 of the issue: every static has a name of its own, after a `FILE` symbol without
/// a name, in an image that also has a unit built without `-flto`, whose file it names.
/// The symbols of the partition are of no named file, not of a file that is none of the
/// sources: with debug information or without.
#[test]
fn unique_statics_next_to_a_unit_without_lto() {
    for debug in ["-g", "-g0"] {
        let units = [("a.c", true), ("c.c", true), ("d.c", false)];
        let Some(b) = build(&units, debug, &[], &[], &["bump", "other", "plain"]) else {
            return;
        };
        let syms = symtab(&b.elf);
        let local = |name: &str| syms.iter().any(|s| s.name == name && !s.global && s.ty != 4);
        let file = |name: &str| syms.iter().any(|s| s.name == name && s.ty == 4);
        if !has_partition(&syms) || !file("d.c") || !["count", "total", "helper", "assist"].into_iter().all(local) {
            eprintln!("skipping: {CC} {debug} did not make the image of a partition next to a named file");
            return;
        }
        for with_map in [true, false] {
            let what = format!("{debug}, map {with_map}");
            let r = check(&b, &["a.c", "c.c", "d.c"], &[], with_map);
            expect_clean(&r, &what, &["bump", "helper", "other", "assist", "plain", "main"], &[]);
            assert_eq!(r.data_checked, 3, "{what}");
        }
    }
}

const FONTS: &[(&str, bool)] = &[
    ("f1.c", true),
    ("f2.c", true),
    ("f3.c", true),
    ("f4.c", true),
    ("use.c", true),
];
const FONT_SOURCES: &[&str] = &["f1.c", "f2.c", "f3.c", "f4.c", "use.c"];

/// The data side: four units have a static `font_dsc` and export an object whose first
/// word points at their own.  Each is placed (by the debug information, or without it by
/// the object that points to it), so that the exported objects are compared and equal; in
/// one partition, where the statics are local symbols, and in one partition per unit,
/// where they are global ones.
#[test]
fn statics_are_placed_by_what_points_to_them() {
    for partition in [&[][..], &["-flto-partition=1to1"]] {
        for debug in ["-g", "-g0"] {
            let what = format!("{debug} {partition:?}");
            let Some(b) = build(FONTS, debug, &[], partition, &["pick"]) else {
                return;
            };
            let syms = symtab(&b.elf);
            let shared = |name: &str| {
                let prefix = format!("{name}.lto_priv.");
                syms.iter().any(|s| s.global && s.name.starts_with(&prefix))
            };
            if renamed(&syms, "font_dsc", 1) != 4
                || renamed(&syms, "glyphs", 1) != 4
                || shared("font_dsc") == partition.is_empty()
            {
                eprintln!("skipping: {CC} {what} did not rename the statics of the four units as expected");
                continue;
            }
            let r = check(&b, FONT_SOURCES, &[], true);
            expect_clean(&r, &what, &["px", "pick", "main"], &[]);
            // The fonts, their descriptors, their glyphs, and the table.
            assert_eq!(r.data_checked, 13, "{what}");
            // The same with the unit that only declares the fonts given first: the link
            // made the fonts local symbols too, and the unit the debug information records
            // for them is the one that defines them, not the first that declares them.
            let r = check(&b, &["use.c", "f1.c", "f2.c", "f3.c", "f4.c"], &[], true);
            expect_clean(&r, &what, &["px", "pick", "main"], &[]);
            assert_eq!(r.data_checked, 13, "{what}");

            // The source of one unit says another descriptor than the image has: a
            // difference of that object, and of nothing else.
            let r = check(&b, FONT_SOURCES, &["CHANGE_F2"], true);
            let [issue] = &r.data_issues[..] else {
                panic!("{what}: {:?}", r.data_issues)
            };
            assert!(issue.starts_with("font_dsc:"), "{what}: {issue}");
            assert!(r.data_unverified.is_empty(), "{what}: {:?}", r.data_unverified);
        }
    }
}

/// An image without its local symbols (`-Wl,-x`): the link made the fonts local, so that
/// nothing names them, and nothing places them.  The table that holds their addresses is
/// then compared except for those words, and says so: an address the source's object has
/// nowhere in the binary is not what the binary's word is compared with.
#[test]
fn a_pointer_to_what_was_not_located_is_not_a_difference() {
    let Some(b) = build(FONTS, "-g0", &[], &["-Wl,-x"], &["pick", "table"]) else {
        return;
    };
    let syms = symtab(&b.elf);
    if syms.iter().any(|s| s.name.starts_with("font_")) || !syms.iter().any(|s| s.name == "table") {
        eprintln!("skipping: {CC} kept the symbols of the fonts in a link with -x");
        return;
    }
    let r = check(&b, FONT_SOURCES, &[], true);
    assert!(r.data_issues.is_empty(), "{:?}", r.data_issues);
    let [note] = &r.data_unverified[..] else {
        panic!("{:?}", r.data_unverified)
    };
    assert!(
        note.starts_with("table: cannot compare the address of `font_1`") && note.contains("not located"),
        "{note}"
    );
}

/// A raw image of the objects of `f1.c` and `f2.c` at `BASE`, and its symbols as `nm -S`
/// lists them: the statics under the names the link gives them, numbered against the order
/// of the units.  `first` and `second` are the descriptors `font_1` and `font_2` point to
/// (0: that of `f2.c`, 1: that of `f1.c`).
fn raw_fonts(first: u32, second: u32) -> (Vec<u8>, String) {
    const BASE: u32 = 0x8000;
    let word = |v: u32| v.to_le_bytes();
    let dsc = |glyphs: u32, bpp: u16| [&word(BASE + glyphs)[..], &4u16.to_le_bytes(), &bpp.to_le_bytes()].concat();
    let font = |dsc: u32, height: u32| [word(BASE + 8 + 8 * dsc), word(height)].concat();
    let image = [
        vec![2, 6, 14, 0x55],
        vec![1, 3, 7, 0x55],
        dsc(0, 3),
        dsc(4, 2),
        font(first, 11),
        font(second, 12),
    ]
    .concat();
    let symbols = "00008000 00000004 r glyphs.lto_priv.0\n\
                   00008004 00000004 r glyphs.lto_priv.1\n\
                   00008008 00000008 r font_dsc.lto_priv.0\n\
                   00008010 00000008 r font_dsc.lto_priv.1\n\
                   00008018 00000008 R font_1\n\
                   00008020 00000008 R font_2\n";
    (image, symbols.to_string())
}

fn check_raw_fonts(first: u32, second: u32) -> Report {
    let (bytes, symbols) = raw_fonts(first, second);
    let mut image = cverif::inputs::load(&bytes, 0x8000, &[], &[symbols], None).expect("load the image");
    image.profile = image.profile.declared(Some("cortex-m4"), None).expect("a known core");
    let copts = cverif::c::Options::for_image(&image);
    let prog = cverif::c::parse_files(&[corpus("f1.c"), corpus("f2.c")], &copts).expect("parse C");
    let mut opts = Options::default();
    opts.jobs = 2;
    verify(&prog, &image, &opts)
}

/// Without a compiler: nothing but the pointers of `font_1` and `font_2` says which
/// `font_dsc.lto_priv.N` is which unit's (their own contents hold an address, and the
/// numbers are against the order of the units).  Each is placed where the exported object
/// of its unit points, and everything is compared and equal.
#[test]
fn a_static_is_where_the_placed_object_points() {
    let r = check_raw_fonts(1, 0);
    assert!(r.data_issues.is_empty(), "{:?}", r.data_issues);
    assert!(r.data_unverified.is_empty(), "{:?}", r.data_unverified);
    assert_eq!(r.data_checked, 6);
}

/// The same image with the two pointers exchanged: each static is placed where its unit's
/// object points, and its contents there are not the source's.  That is a difference; the
/// names, which would pair them the other way, decide nothing.
#[test]
fn a_pointer_to_the_other_units_static_is_a_difference() {
    let r = check_raw_fonts(0, 1);
    assert!(
        r.data_issues.iter().any(|d| d.starts_with("font_dsc:")),
        "{:?}",
        r.data_issues
    );
}

/// The same image with both pointers to one descriptor: the binary has one object where
/// the source has two, so neither static is placed there (no object of the binary is two
/// of the source's).  The words that point to them are then compared with no address, but
/// they still say of two objects of the source that they are one: a difference.
#[test]
fn two_statics_are_not_one_object_of_the_binary() {
    for at in [0, 1] {
        let r = check_raw_fonts(at, at);
        assert!(
            r.data_issues
                .iter()
                .any(|d| d.starts_with("font_2:") && d.contains("another object (`font_dsc`)")),
            "{at}: {:?} {:?}",
            r.data_issues,
            r.data_unverified
        );
    }
}

/// An object that holds the address of a static twice, in a raw image whose symbols do not
/// name the static: the two words are compared with no address (the object is listed as
/// not fully verified, and is no difference), unless they differ, which one object's
/// address does not.
#[test]
fn one_static_has_one_address() {
    let check = |second: u32| {
        let dsc = [&0u32.to_le_bytes()[..], &4u16.to_le_bytes(), &2u16.to_le_bytes()].concat();
        let both = [0x8000u32.to_le_bytes(), second.to_le_bytes()].concat();
        let bytes = [dsc.clone(), dsc, both].concat();
        let symbols = "00008010 00000008 R both\n".to_string();
        let mut image = cverif::inputs::load(&bytes, 0x8000, &[], &[symbols], None).expect("load the image");
        image.profile = image.profile.declared(Some("cortex-m4"), None).expect("a known core");
        let copts = cverif::c::Options::for_image(&image);
        let prog = cverif::c::parse_files(&[corpus("twice.c")], &copts).expect("parse C");
        verify(&prog, &image, &Options::default())
    };
    let r = check(0x8000);
    assert!(r.data_issues.is_empty(), "{:?}", r.data_issues);
    let [note] = &r.data_unverified[..] else {
        panic!("{:?}", r.data_unverified)
    };
    assert!(
        note.starts_with("both: cannot compare the address of `font_dsc`"),
        "{note}"
    );

    let r = check(0x8008);
    let [issue] = &r.data_issues[..] else {
        panic!("{:?}", r.data_issues)
    };
    assert!(
        issue.starts_with("both: pointer at offset 4 gives 0x8008 for `font_dsc`, another pointer gives 0x8000"),
        "{issue}"
    );
}
