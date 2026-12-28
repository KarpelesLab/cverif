//! Constructs that used to stop the reading of a whole crate (issue #264).
//! Each is read with the meaning rustc gives it: a function of the crate is
//! proved against the compiled object, and a source that says something else
//! in the same shape is a mismatch or stays refused.

use cverif::image::Image;
use cverif::verify::{Report, Status, verify};
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET: &str = "thumbv7em-none-eabi";

/// The tests that compile need the cross target, as the neighbouring Rust
/// suites do. They skip themselves where it is not installed.
fn target_ready() -> bool {
    Command::new("rustc")
        .args(["--target", TARGET, "--print", "target-libdir"])
        .output()
        .is_ok_and(|out| Path::new(String::from_utf8_lossy(&out.stdout).trim()).is_dir())
}

fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus/rust_skipped")
        .join(name)
}

/// A directory of this test alone. Concurrent runs of the suite can share
/// CARGO_TARGET_TMPDIR, and rustc writes intermediate files beside its output.
fn scratch(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rust_skipped-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn compile(src: &Path, dir: &Path, level: &str, flags: &[&str]) -> Image {
    let obj = dir.join("crate.o");
    let result = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            TARGET,
            "-C",
        ])
        .arg(format!("opt-level={level}"))
        .args(flags)
        .arg(src)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    Image::from_elf(&std::fs::read(&obj).unwrap()).unwrap()
}

fn status<'a>(report: &'a Report, name: &str) -> &'a Status {
    let found: Vec<_> = report.funcs.iter().filter(|f| f.name == name).collect();
    assert_eq!(found.len(), 1, "{name}: {:?} {:?}", report.absent, report.unmatched);
    &found[0].status
}

/// Verify the object of a corpus crate against the crate, then against the
/// text with `old` replaced by `new`: the same crate saying something else.
fn proved_and_changed(test: &str, file: &str, function: &str, old: &str, new: &str) {
    proved_and_each_changed(test, file, &[function], &[(function, old, new)]);
}

/// Every function named is proved against the object of the corpus crate.
/// Each change of the text is the same crate saying something else in one
/// place: the function it names no longer agrees with that object.
fn proved_and_each_changed(test: &str, file: &str, proved: &[&str], changes: &[(&str, &str, &str)]) {
    if !target_ready() {
        return;
    }
    let src = corpus(file);
    let dir = scratch(test);
    let text = std::fs::read_to_string(&src).unwrap();
    let changed: Vec<_> = changes
        .iter()
        .map(|(_, old, new)| {
            assert_eq!(text.matches(old).count(), 1, "{old}");
            cverif::rust::parse_text(file, &text.replace(old, new)).unwrap_or_else(|e| panic!("{new}: {e}"))
        })
        .collect();
    let program = cverif::c::parse_files(std::slice::from_ref(&src), &Default::default()).unwrap();
    for level in ["2", "s"] {
        let image = compile(&src, &dir, level, &[]);
        let report = verify(&program, &image, &Default::default());
        for function in proved {
            assert_eq!(
                status(&report, function),
                &Status::Proved,
                "{function} at opt-level={level}"
            );
        }
        for (program, (function, _, new)) in changed.iter().zip(changes) {
            let report = verify(program, &image, &Default::default());
            assert!(
                matches!(status(&report, function), Status::Mismatch(_)),
                "{new} at opt-level={level}: {:?}",
                status(&report, function)
            );
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn global_allocator_registers_a_static_and_the_crate_is_read() {
    proved_and_changed("ga", "ga.rs", "checksum", "rotate_left(5)", "rotate_left(6)");
    let text = std::fs::read_to_string(corpus("ga.rs")).unwrap();
    assert!(cverif::rust::parse_text("ga.rs", &text).is_ok());
    // Only a static can be the allocator. On another item the attribute is
    // not the standard one, and neither is it under an import of that name.
    for (old, new) in [
        ("static GLOBAL: Bump = Bump;", "fn global() {}"),
        ("static GLOBAL: Bump = Bump;", "const GLOBAL: Bump = Bump;"),
        ("#[global_allocator]", "#[global_allocator] #[global_allocator]"),
        ("#[global_allocator]", "#[global_allocator(Bump)]"),
        ("#[global_allocator]", "#[global_allocator = \"Bump\"]"),
        ("struct Bump;", "struct Bump; use attrs::global_allocator;"),
        ("struct Bump;", "struct Bump; use attrs::register as global_allocator;"),
        (
            "struct Bump;",
            "struct Bump; mod inner { use attrs::{other, global_allocator}; }",
        ),
    ] {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        let changed = text.replace(old, new);
        assert!(cverif::rust::parse_text("ga.rs", &changed).is_err(), "{new}");
    }
}

const ALLOC: &str = "standard alloc library";

#[test]
fn macro_use_alloc_binds_vec_and_format_without_stopping_the_crate() {
    if !target_ready() {
        return;
    }
    let src = corpus("macro_use_alloc.rs");
    let dir = scratch("alloc");
    let text = std::fs::read_to_string(&src).unwrap();
    let program = cverif::c::parse_files(std::slice::from_ref(&src), &Default::default()).unwrap();
    let read = |text: &str| cverif::rust::parse_text("macro_use_alloc.rs", text);
    // The local macro is the one a later `vec!` names. With another body it
    // is another function, and without it the name is the allocating macro.
    let changed = read(&text.replace("wrapping_add($b)", "wrapping_sub($b)")).unwrap();
    let start = text.find("macro_rules! vec").unwrap();
    let end = text.find("#[unsafe(no_mangle)]\npub extern \"C\" fn local").unwrap();
    let removed = read(&format!("{}{}", &text[..start], &text[end..])).unwrap();
    for level in ["2", "s"] {
        let image = compile(&src, &dir, level, &[]);
        let report = verify(&program, &image, &Default::default());
        for name in ["scale", "local"] {
            assert_eq!(status(&report, name), &Status::Proved, "{name} at opt-level={level}");
            let function = report.funcs.iter().find(|f| f.name == name).unwrap();
            assert!(function.assumes.iter().any(|a| a.contains(ALLOC)), "{name}");
        }
        // What allocates is not modelled: these two alone are left out.
        for name in ["count", "text"] {
            assert!(
                matches!(status(&report, name), Status::Unsupported(_)),
                "{name}: {:?}",
                status(&report, name)
            );
        }
        let report = verify(&changed, &image, &Default::default());
        assert!(matches!(status(&report, "local"), Status::Mismatch(_)));
        assert_eq!(status(&report, "scale"), &Status::Proved);
        let report = verify(&removed, &image, &Default::default());
        assert!(matches!(status(&report, "local"), Status::Unsupported(_)));
    }
    std::fs::remove_dir_all(dir).unwrap();
    for (old, new) in [
        // Only `vec!` and `format!` come from the library.
        ("#[macro_use]", "#[macro_use(vec, write)]"),
        // The declaration loads macros at the crate root only.
        (
            "#[macro_use]\nextern crate alloc;",
            "mod inner { #[macro_use] extern crate alloc; }",
        ),
        (
            "#[macro_use]\nextern crate alloc;",
            "macro_rules! load { () => { #[macro_use] extern crate alloc; } } load!();",
        ),
        // No other crate that comes with the compiler is read this way.
        ("extern crate alloc;", "extern crate std;"),
        ("extern crate alloc;", "extern crate proc_macro;"),
        // An exported macro is at the root for every module, before the import.
        ("macro_rules! vec", "#[macro_export] macro_rules! vec"),
        ("macro_rules! vec", "#[macro_export] macro_rules! format"),
    ] {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        assert!(read(&text.replace(old, new)).is_err(), "{new}");
    }
    assert!(read(&text.replace("#[macro_use]", "#[macro_use(vec)]")).is_ok());
}

fn artifact(path: &Path, package: &str, name: &str, kind: &str) -> String {
    let path = path.display().to_string().replace('\\', "\\\\");
    format!(
        r#"{{"reason":"compiler-artifact","package_id":"{package}","target":{{"kind":["{kind}"],"name":"{name}","src_path":"{path}"}},"features":[],"profile":{{"debug_assertions":false,"test":false,"overflow_checks":false}}}}"#
    )
}

/// The status of `f` in a firmware crate of a Cargo build, checked against
/// code that adds 3 to its argument.
fn cargo_status(test: &str, stream: &[String], graph: &str, sources: &[(&Path, &str)]) -> Result<Status, String> {
    let _ = test;
    for (path, text) in sources {
        std::fs::write(path, text).unwrap();
    }
    let mut opts = cverif::c::Options::default();
    opts.rust_targets =
        cverif::rust::project::parse_with_metadata(&stream.join("\n"), Some(graph), &opts.rust, Some("firmware"))?;
    let paths = opts.rust_targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
    let program = cverif::c::parse_files(&paths, &opts)?;
    let image = Image::from_raw(&[3, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let report = verify(&program, &image, &Default::default());
    Ok(report.funcs.iter().find(|f| f.name == "f").unwrap().status.clone())
}

#[test]
fn macro_use_crates_are_in_scope_whatever_their_place_at_the_root() {
    let dir = scratch("macro-use-place");
    let (main, lib) = (dir.join("main.rs"), dir.join("helpers.rs"));
    let stream = [
        artifact(&lib, "helpers@1", "helpers", "lib"),
        artifact(&main, "firmware", "firmware", "lib"),
    ];
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"helpers","pkg":"helpers@1","dep_kinds":[{"kind":null}]}]},
        {"id":"helpers@1","deps":[]}
    ]}}"#;
    let library = "#[macro_export] macro_rules! add { ($v:expr) => { $v.wrapping_add(3) }; }";
    let check =
        |source: &str, library: &str| cargo_status("place", &stream, graph, &[(&main, source), (&lib, library)]);
    let import = "#[macro_use] extern crate helpers;";
    let function = "#[no_mangle] pub fn f(x: u32) -> u32 { add!(x) }";
    for source in [
        format!("{import} {function}"),
        format!("{function} {import}"),
        format!("pub mod a {{ {function} }} pub fn other() {{}} {import}"),
        format!("use core::cmp::max; {function} pub mod b {{}} {import} pub mod c {{}}"),
    ] {
        assert_eq!(check(&source, library).unwrap(), Status::Proved, "{source}");
        let other = library.replace("wrapping_add(3)", "wrapping_add(4)");
        assert!(matches!(check(&source, &other), Ok(Status::Mismatch(_))), "{source}");
    }
    // A definition in the textual scope still comes first, where it is in scope.
    let shadow = "macro_rules! add { ($v:expr) => { $v.wrapping_add(4) }; }";
    assert!(matches!(
        check(&format!("{shadow} {function} {import}"), library),
        Ok(Status::Mismatch(_))
    ));
    assert_eq!(
        check(&format!("{function} {shadow} {import}"), library).unwrap(),
        Status::Proved
    );
    for source in [
        // Not at the root, or made by an expansion after uses that did not see it.
        format!("{function} mod inner {{ {import} }}"),
        format!("{function} macro_rules! load {{ () => {{ {import} }} }} load!();"),
    ] {
        assert!(check(&source, library).is_err(), "{source}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_dependency_named_alloc_is_not_the_standard_library() {
    let dir = scratch("alloc-name");
    let (main, lib) = (dir.join("main.rs"), dir.join("other.rs"));
    let source = "#[macro_use] extern crate alloc; #[no_mangle] pub fn f(x: u32) -> u32 { vec![x, 3] }";
    let library = "#[macro_export] macro_rules! vec { ($a:expr, $b:expr) => { $a.wrapping_add($b) }; }";
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"alloc","pkg":"other@1","dep_kinds":[{"kind":null}]}]},
        {"id":"other@1","deps":[]}
    ]}}"#;
    let firmware = artifact(&main, "firmware", "firmware", "lib");
    // The build's `alloc` is a library of its own: its `vec!` is the one meant.
    let stream = [artifact(&lib, "other@1", "other", "lib"), firmware.clone()];
    let check = |stream: &[String], library: &str| {
        cargo_status("alloc-name", stream, graph, &[(&main, source), (&lib, library)])
    };
    assert_eq!(check(&stream, library).unwrap(), Status::Proved);
    let other = library.replace("wrapping_add", "wrapping_sub");
    assert!(matches!(check(&stream, &other), Ok(Status::Mismatch(_))));
    // A package of that name that is not read (a procedural macro crate)
    // still owns the name. Its macros are not known, so the crate is refused.
    let stream = [artifact(&lib, "other@1", "other", "proc-macro"), firmware.clone()];
    let err = check(&stream, library).unwrap_err();
    assert!(err.contains("unknown Rust macro dependency 'alloc'"), "{err}");
    // Without such a dependency the name is the standard library's, and the
    // function that needs its `vec!` is the only thing left out.
    let plain = r#"{"resolve":{"nodes":[{"id":"firmware","deps":[]}]}}"#;
    let status = cargo_status("alloc-name", &[firmware], plain, &[(&main, source)]).unwrap();
    assert!(matches!(status, Status::Unsupported(_)), "{status:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_vis_fragment_is_the_visibility_rustc_takes() {
    proved_and_each_changed(
        "vis",
        "vis.rs",
        &[
            "public", "scoped", "private", "upward", "within", "total", "arms", "shapes",
        ],
        &[
            // What the macro makes is what is compared.
            ("public", "wrapping_add(11)", "wrapping_add(12)"),
            ("private", "x ^ 0x55", "x ^ 0x54"),
            ("total", "0 $(+ self.$field as u32)*", "1 $(+ self.$field as u32)*"),
            // A forwarded visibility goes to the `vis` arm, also when empty,
            // and a written `pub` to the arm that spells it.
            (
                "arms",
                "($v:vis $n:ident) => { 2u32 };\n    ($($t:tt)*)",
                "($v:vis $n:ident) => { 3u32 };\n    ($($t:tt)*)",
            ),
            ("arms", "(pub $n:ident) => { 1u32 };", "(pub $n:ident) => { 3u32 };"),
            ("arms", "forward!(pub a)", "pick!(pub a)"),
            ("arms", "forward!(a)", "pick!(pub a)"),
            // Only a token tree takes it where an identifier is asked for.
            ("arms", "($t:tt $m:ident) => { 2u32 };", "($t:tt $m:ident) => { 3u32 };"),
            ("arms", "through!(a)", "kind!(pub a)"),
            // No visibility is matched at the end of the input.
            ("arms", "tail!(a) << 24", "tail!(a pub) << 24"),
            ("arms", "tail!(a pub) << 28", "tail!(a) << 28"),
            // `pub (u16)` is `pub` and a parenthesis, `pub(crate)` is whole.
            ("shapes", "shape!(pub (u16))", "shape!(pub(crate) u16)"),
            ("shapes", "shape!(pub(crate) u8)", "shape!(pub (crate::Pair))"),
            ("shapes", "shape!((u64))", "shape!(u64)"),
            ("shapes", "shape!(pub(self) u8)", "shape!(pub (self::Pair))"),
            ("shapes", "shape!(pub (self::Pair))", "shape!(pub(self) Pair)"),
            (
                "shapes",
                "shape!(pub(in crate::inner) u8)",
                "shape!(pub (crate::inner))",
            ),
            ("shapes", "shape!(pub (super::Pair, u8))", "shape!(pub(super) u8)"),
        ],
    );
    let text = std::fs::read_to_string(corpus("vis.rs")).unwrap();
    let read = |extra: &str| cverif::rust::parse_text("vis.rs", &format!("{text}\n{extra}"));
    assert!(read("define!(pub(crate) fn more(x) { x });").is_ok());
    for extra in [
        // A visibility that reaches a macro definition stays opaque in it.
        "macro_rules! make { ($v:vis fn) => { macro_rules! made { () => { $v fn late() {} }; } }; } make!(pub fn);",
        "macro_rules! make { ($v:vis fn) => { macro_rules! made { () => { $v fn late() {} }; } }; } make!(fn);",
        "macro_rules! make { ($v:vis fn) => { $v macro_rules! made { () => {}; } }; } make!(fn);",
        // A fragment that needs its syntax read does not take one.
        "macro_rules! ty { ($t:ty) => { type Late = $t; }; } macro_rules! pass { ($v:vis fn) => { ty!($v); }; } pass!(fn);",
        "macro_rules! ty { ($t:ty) => { type Late = $t; }; } macro_rules! pass { ($v:vis fn) => { ty!($v); }; } pass!(pub fn);",
        // Nor is a forwarded path the keyword of a restriction.
        "macro_rules! at { ($p:path) => { define!(pub($p) fn late(x) { x }); }; } at!(crate);",
        // An invocation cannot have a visibility of its own.
        "macro_rules! call { ($v:vis fn) => { $v define!(fn late(x) { x }); }; } call!(fn);",
    ] {
        assert!(read(extra).is_err(), "{extra}");
    }
}

#[test]
fn a_glob_of_core_is_read_where_no_scope_depends_on_what_it_holds() {
    proved_and_each_changed(
        "glob",
        "glob.rs",
        &["larger", "smaller", "least", "local", "clamped", "named", "exchanged"],
        &[
            // A path through the module is the item of core it names.
            ("larger", "prelude::cmp::max(a, b)", "prelude::cmp::min(a, b)"),
            ("smaller", "_core::cmp::min(a, b)", "_core::cmp::max(a, b)"),
            (
                "least",
                "pub use self::cmp::min as least;",
                "pub use self::cmp::max as least;",
            ),
            ("clamped", "super::cmp::min(x, 100)", "super::cmp::max(x, 100)"),
            (
                "exchanged",
                "self::prelude::mem::replace(a, 7)",
                "self::prelude::mem::replace(b, 7)",
            ),
            // What the module declares itself is found before the glob.
            ("local", "x.wrapping_mul(3)", "x.wrapping_mul(5)"),
            ("named", "a.rotate_left(b & 31)", "a.rotate_right(b & 31)"),
        ],
    );
    if !target_ready() {
        return;
    }
    let src = corpus("glob.rs");
    let dir = scratch("glob-shadow");
    let text = std::fs::read_to_string(&src).unwrap();
    let image = compile(&src, &dir, "2", &[]);
    let read = |text: &str| cverif::rust::parse_text("glob.rs", text);
    // Without the declarations of the module, the same paths name what the
    // glob brings: other functions than those that were compiled, or none.
    let start = text.find("    pub mod hint {").unwrap();
    let end = text.find("    pub use crate::tools::swap as replace;").unwrap();
    let unshadowed = read(&format!("{}{}", &text[..start], &text[end..])).unwrap();
    let report = verify(&unshadowed, &image, &Default::default());
    assert_ne!(status(&report, "local"), &Status::Proved);
    assert_eq!(status(&report, "larger"), &Status::Proved);
    let unnamed = read(&text.replace("    pub use crate::tools::swap as replace;\n", "")).unwrap();
    let report = verify(&unnamed, &image, &Default::default());
    assert!(matches!(status(&report, "named"), Status::Unsupported(_)));
    std::fs::remove_dir_all(dir).unwrap();
    for (old, new) in [
        // An item read in the scope of the module could mean what the glob
        // brings instead of what a prelude gives.
        (
            "    pub use core::*;\n    // A name",
            "    pub use core::*;\n    pub fn here() {}\n    // A name",
        ),
        (
            "    pub use core::*;\n    // A name",
            "    pub use core::*;\n    pub struct Here(u32);\n    // A name",
        ),
        (
            "    pub use core::*;\n    // A name",
            "    pub use core::*;\n    pub use core::fmt::Debug;\n    // A name",
        ),
        (
            "    pub use core::*;\n    // A name",
            "    pub use core::*;\n    pub use tools::swap;\n    // A name",
        ),
        (
            "    pub use core::*;\n    // A name",
            "    pub use core::*;\n    pub use crate::tools::*;\n    // A name",
        ),
        (
            "    pub use core::*;\n    // A name",
            "    pub use core::{*, fmt};\n    // A name",
        ),
        // Nor is the set of its names known to a glob of the module.
        ("use prelude::mem;", "use prelude::mem; use prelude::*;"),
        (
            "use prelude::mem;",
            "use prelude::mem; mod more { use crate::_export::_core::*; }",
        ),
        // `core` has to be the standard library.
        ("mod tools {", "mod core {} mod tools {"),
        ("use prelude::mem;", "use prelude::mem; use tools as core;"),
        ("use prelude::mem;", "use prelude::mem; extern crate self as core;"),
        // The root holds the rest of the crate, and std is not core.
        ("use prelude::mem;", "use prelude::mem; use core::*;"),
        ("        pub use core::*;", "        pub use std::*;"),
        ("        pub use core::*;", "        pub use core::cmp::*;"),
    ] {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        assert!(read(&text.replace(old, new)).is_err(), "{new}");
    }
    // A macro bound under the name of one of core is not the standard one.
    let shadowed = format!(
        "{}\n{}",
        text.replace(
            "    pub use core::*;\n    // A name",
            "    pub use core::*;\n    pub(crate) use crate::stop as assert;\n    // A name"
        ),
        "macro_rules! stop { ($e:expr) => { if !$e { return 7; } }; }\n\
         pub(crate) use stop;\n\
         #[unsafe(no_mangle)]\n\
         pub extern \"C\" fn guarded(x: u32) -> u32 { prelude::assert!(x < 5); x }\n\
         #[unsafe(no_mangle)]\n\
         pub extern \"C\" fn plain(x: u32) -> u32 { _export::_core::assert!(x < 5 || x > 2); x }"
    );
    let program = read(&shadowed).unwrap();
    let guarded = program.funcs.iter().find(|f| &*f.name == "guarded").unwrap();
    assert!(guarded.unsupported.is_some());
    let plain = program.funcs.iter().find(|f| &*f.name == "plain").unwrap();
    assert!(plain.unsupported.is_none(), "{:?}", plain.unsupported);
}

#[test]
fn a_dependency_with_a_glob_of_core_is_read() {
    let dir = scratch("glob-dependency");
    let (main, lib) = (dir.join("main.rs"), dir.join("helpers.rs"));
    let stream = [
        artifact(&lib, "helpers@1", "helpers", "lib"),
        artifact(&main, "firmware", "firmware", "lib"),
    ];
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"helpers","pkg":"helpers@1","dep_kinds":[{"kind":null}]}]},
        {"id":"helpers@1","deps":[]}
    ]}}"#;
    let library = "pub mod _core { pub use core::*; } pub fn step(x: u32) -> u32 { x.wrapping_add(3) }";
    let check = |source: &str, library: &str| cargo_status("glob", &stream, graph, &[(&main, source), (&lib, library)]);
    let function = "#[no_mangle] pub fn f(x: u32) -> u32 { helpers::step(x) }";
    assert_eq!(check(function, library).unwrap(), Status::Proved);
    let other = library.replace("wrapping_add(3)", "wrapping_add(4)");
    assert!(matches!(check(function, &other), Ok(Status::Mismatch(_))));
    // What the module of the dependency holds is not a known set of names.
    assert!(check(&format!("use helpers::_core::*; {function}"), library).is_err());
    let through = "#[no_mangle] pub fn f(x: u32) -> u32 { helpers::_core::cmp::max(x, 3) }";
    assert!(matches!(check(through, library), Ok(Status::Unsupported(_))));
    std::fs::remove_dir_all(dir).unwrap();
}
