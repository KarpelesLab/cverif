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

/// The text of a file of the corpus, its lines ended as in the repository. A
/// checkout on Windows ends them with CR LF, and the tests look for text
/// that runs over several lines.
fn text_of(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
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
    let text = text_of(&src);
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
    proved_and_each_changed(
        "ga",
        "ga.rs",
        &["checksum", "array_len"],
        &[
            ("checksum", "rotate_left(5)", "rotate_left(6)"),
            ("array_len", "[1u8, 2, 3]", "[1u8, 2]"),
        ],
    );
    let text = text_of(corpus("ga.rs"));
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

/// Registering a unit-struct allocator needs no bytes. Keep comparing real
/// data and keep refusing a use that would need the unit's address (#264).
#[test]
fn unit_struct_static_has_no_initializer_bytes() {
    let image = Image::from_raw(
        &[1, 0x20, 0x70, 0x47, 7, 0, 0, 0], // movs r0, #1; bx lr; .word 7
        0x1000,
        "1000 4 T f\n1004 4 D WORD\n",
    )
    .unwrap();
    let check = |items: &str, body: &str| {
        let src = format!("{items}\n#[no_mangle] static WORD: u32 = 7; #[no_mangle] fn f() -> u32 {{ {body} }}");
        let program = cverif::rust::parse_text("input.rs", &src).unwrap();
        assert_eq!(program.globals.len(), 1, "{items}");
        let report = verify(&program, &image, &Default::default());
        assert_eq!(report.data_checked, 1, "{items}");
        assert!(report.data_issues.is_empty(), "{items}");
        report
    };
    let report = check(&text_of(corpus("ga.rs")), "1");
    assert_eq!(status(&report, "f"), &Status::Proved);
    assert!(report.data_unverified.is_empty(), "{:?}", report.data_unverified);

    let report = check(
        "mod inner { pub struct Tag; } static G: inner::Tag = inner::Tag;",
        "&G as *const inner::Tag as u32",
    );
    assert!(report.data_unverified.is_empty(), "{:?}", report.data_unverified);
    assert!(matches!(status(&report, "f"), Status::Unsupported(why) if why.contains("zero-sized Rust static")));

    for items in [
        "struct Tag; static mut G: Tag = Tag;",
        "struct Tag; #[no_mangle] static G: Tag = Tag;",
        "struct Tag; const fn make() -> Tag { Tag } static G: Tag = make();",
        "struct Tag; static G: Tag = { Tag };",
        "struct Tag; const OTHER: Tag = Tag; static G: Tag = OTHER;",
        "struct Tag; impl Drop for Tag { fn drop(&mut self) {} } static G: Tag = Tag;",
        "#[repr(align(8))] struct Tag; static G: Tag = Tag;",
        "#[repr(C)] struct Tag(u8); static G: Tag = Tag(7);",
    ] {
        let report = check(items, "1");
        assert!(
            report.data_unverified.iter().any(|s| s.contains("input::G:")),
            "{items}"
        );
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
    let text = text_of(&src);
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
        // The object lacks the linked allocation shim or runtime needed
        // by count. Formatting remains unsupported in text.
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
    let explicit = "use alloc::{vec, vec::Vec};";
    assert!(read(&text.replace(explicit, "use alloc::vec::Vec;")).is_ok());
    assert!(read(&text.replace("extern crate alloc;", "extern crate alloc; use alloc::format;")).is_ok());
    for (old, new) in [
        (explicit, "use dep::vec; use alloc::vec::Vec;"),
        (explicit, "use alloc::format as vec; use alloc::vec::Vec;"),
        // A block glob in this method can be the source of format!.
        ("format!(\"value={x}\")", "use dep::*; format!(\"value={x}\")"),
        ("format!(\"value={x}\")", "use dep::format; format!(\"value={x}\")"),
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

#[test]
fn local_vec_elements_keep_their_type_and_evaluation() {
    let check = |source: &str, result: u8| {
        let p = cverif::rust::parse_text("input.rs", source).unwrap();
        let image = Image::from_raw(&[result, 0x20, 0x70, 0x47], 0x1000, "1000 4 T count\n").unwrap();
        let r = verify(&p, &image, &Default::default());
        status(&r, "count").clone()
    };
    let source = text_of(corpus("macro_use_alloc.rs"));
    assert_eq!(check(&source, 2), Status::Proved);
    let changed = source.replace("vec![x, 2]", "vec![x, x, 2]");
    assert!(matches!(check(&changed, 2), Status::Mismatch(_)));

    let function = |body: &str| {
        format!(
            r#"#![no_std]
            #[macro_use] extern crate alloc;
            extern "C" {{ fn tick() -> u8; }}
            static GLOBAL: u32 = 7;
            const CONSTANT: u32 = 3;
            #[no_mangle] pub fn count(x: u32) -> usize {{ {body} }}"#
        )
    };
    // The initializer reads the inner integer, before the Vec shadows it.
    let shadow = function("let x = x as u8; let x: alloc::vec::Vec<u8> = vec![x, x]; x.len()");
    assert_eq!(check(&shadow, 2), Status::Proved);
    // Even an empty repeat constrains n to u8. Defaulting to i32 gives a different !n.
    let inferred = function("let n = 1; let v: alloc::vec::Vec<u8> = vec![n; 0]; (!n) as usize + v.len()");
    assert_eq!(check(&inferred, 254), Status::Proved);
    let effect = function("let n = unsafe { tick() }; let v: alloc::vec::Vec<u8> = vec![n; 0]; v.len()");
    assert!(matches!(check(&effect, 0), Status::Mismatch(m) if m.contains("tick")));

    // The type may come from any element. A later suffix or parameter
    // must constrain earlier locals before numeric fallback applies.
    for (body, n) in [
        ("let v = vec![1, 2]; v.len()", 2),
        ("let v = alloc::vec![x; 0]; v.is_empty() as usize", 1),
        ("let v = vec![1, x, 3]; v.len()", 3),
        ("let n = 1; let v = vec![n, 9u8]; (!n) as usize + v.len() - 2", 254),
        ("let x = x as u8; let x = vec![x, x]; x.len()", 2),
    ] {
        let src = function(body);
        assert_eq!(check(&src, n), Status::Proved, "{body}");
        assert!(matches!(check(&src, n + 1), Status::Mismatch(_)), "{body}");
    }
    let imported = source
        .replace("vec::Vec", "vec::Vec as Buffer")
        .replace(": Vec<", ": Buffer<");
    assert_eq!(check(&imported, 2), Status::Proved);
    let inferred_effect = effect.replace(": alloc::vec::Vec<u8>", "");
    assert!(matches!(check(&inferred_effect, 0), Status::Mismatch(m) if m.contains("tick")));
    // A named import of a different standard macro must not count tokens.
    let other = function("let v = vec![1, 2]; v.len()")
        .replace("#[macro_use] extern crate alloc;", "use core::stringify as vec;");
    assert!(matches!(check(&other, 2), Status::Unsupported(_)));
    for body in [
        "let n = 1; let v = vec![n]; let m: u8 = n; v.len() + m as usize",
        "let v = vec![1u64; 268435456]; v.len()",
        "let v = vec![1; 536870912]; v.len()",
        "let v = vec![unsafe { tick() }; 0]; v.len()",
        "let v = vec![true]; v.len()",
        "let v = vec![x]; v.capacity()",
        "let v = vec![x]; let g = move || v.len(); g()",
    ] {
        assert!(matches!(check(&function(body), 0), Status::Unsupported(_)), "{body}");
    }

    for item in [
        "GLOBAL",
        "CONSTANT",
        "x.wrapping_add(1)",
        "unsafe { tick() } as u32",
        "{ x }",
    ] {
        let src = function(&format!("let v: alloc::vec::Vec<u32> = vec![{item}; 0]; v.len()"));
        assert!(matches!(check(&src, 0), Status::Unsupported(_)), "{item}");
    }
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
fn repeated_macro_calls_share_the_imported_definition() {
    let dir = scratch("repeated-import");
    let (main, lib) = (dir.join("main.rs"), dir.join("helpers.rs"));
    let stream = [
        artifact(&lib, "helpers@1", "helpers", "lib"),
        artifact(&main, "firmware", "firmware", "lib"),
    ];
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"helpers","pkg":"helpers@1","dep_kinds":[{"kind":null}]}]},
        {"id":"helpers@1","deps":[]}
    ]}}"#;
    // Importing the whole definition on every call would use up the
    // token budget even though the large arm is never transcribed.
    let library = r#"#[macro_export] macro_rules! emit {
        (skip) => {};
        ($name:ident) => { #[no_mangle] pub fn $name(x: u32) -> u32 { x.wrapping_add(3) } };
        (unused, $name:ident) => { const $name: &[u32] = &[VALUES]; };
    }"#
    .replace("VALUES", &"1,".repeat(1000));
    let source = format!("{}helpers::emit!(f);", "helpers::emit!(skip);".repeat(110));
    let check = |library: &str| cargo_status("repeated-import", &stream, graph, &[(&main, &source), (&lib, library)]);
    assert_eq!(check(&library).unwrap(), Status::Proved);
    assert!(matches!(
        check(&library.replace("wrapping_add(3)", "wrapping_add(4)")),
        Ok(Status::Mismatch(_))
    ));
    std::fs::remove_dir_all(dir).unwrap();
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
    let text = text_of(corpus("vis.rs"));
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
    let text = text_of(&src);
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
    for name in ["guarded", "plain"] {
        let function = program.funcs.iter().find(|f| &*f.name == name).unwrap();
        assert!(function.unsupported.is_none(), "{name}: {:?}", function.unsupported);
    }
    // It is the macro of the crate: what that one returns is compared.
    if target_ready() {
        let dir = scratch("glob-shadow");
        let src = dir.join("glob.rs");
        std::fs::write(&src, &shadowed).unwrap();
        let image = compile(&src, &dir, "2", &[]);
        let report = verify(&program, &image, &Default::default());
        assert_eq!(status(&report, "guarded"), &Status::Proved);
        let other = read(&shadowed.replace("return 7", "return 8")).unwrap();
        let report = verify(&other, &image, &Default::default());
        assert!(matches!(status(&report, "guarded"), Status::Mismatch(_)));
        std::fs::remove_dir_all(dir).unwrap();
    }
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

/// A copy of the corpus crate `inc`, whose files a test can then change.
fn include_crate(test: &str) -> PathBuf {
    let dir = scratch(test);
    std::fs::create_dir_all(dir.join("src/gen")).unwrap();
    for file in ["lib.rs", "part.rs", "gen/more.rs", "gen/deep.rs"] {
        std::fs::copy(corpus("inc").join(file), dir.join("src").join(file)).unwrap();
    }
    dir
}

fn change(path: &Path, old: &str, new: &str) -> String {
    let text = text_of(path);
    assert_eq!(text.matches(old).count(), 1, "{old}");
    std::fs::write(path, text.replace(old, new)).unwrap();
    text
}

#[test]
fn an_included_file_is_read_as_items_of_the_including_module() {
    if !target_ready() {
        return;
    }
    let dir = include_crate("include");
    let root = dir.join("src/lib.rs");
    let read = || cverif::c::parse_files(std::slice::from_ref(&root), &Default::default());
    for level in ["2", "s"] {
        let image = compile(&root, &dir, level, &[]);
        let report = verify(&read().unwrap(), &image, &Default::default());
        for name in ["part", "deep", "top"] {
            assert_eq!(status(&report, name), &Status::Proved, "{name} at opt-level={level}");
        }
        // The files are what is compared: each one saying something else
        // than what was compiled shows in the functions that come from it.
        for (file, old, new, differs, same) in [
            ("src/part.rs", "x.wrapping_mul(7)", "x.wrapping_mul(9)", "part", "deep"),
            ("src/part.rs", "$e.wrapping_mul(3)", "$e.wrapping_mul(5)", "top", "part"),
            (
                "src/gen/deep.rs",
                "x.rotate_left(9)",
                "x.rotate_left(8)",
                "deep",
                "part",
            ),
            ("src/gen/more.rs", "deep(x) ^ 0x10", "deep(x) ^ 0x20", "top", "deep"),
        ] {
            let path = dir.join(file);
            let original = change(&path, old, new);
            let report = verify(&read().unwrap(), &image, &Default::default());
            std::fs::write(&path, original).unwrap();
            assert!(matches!(status(&report, differs), Status::Mismatch(_)), "{file}: {new}");
            assert_eq!(status(&report, same), &Status::Proved, "{file}: {new}");
        }
        // A macro of the crate under the name `include` is what the
        // invocation names: no file is read for it.
        let original = change(
            &root,
            "include!(\"part.rs\");",
            "macro_rules! include { ($p:literal) => { #[unsafe(no_mangle)] pub extern \"C\" fn part(x: u32) -> u32 { x } \
             macro_rules! scaled { ($e:expr) => { $e.wrapping_mul(3) }; } }; }\ninclude!(\"part.rs\");",
        );
        let report = read().map(|program| verify(&program, &image, &Default::default()));
        std::fs::write(&root, original).unwrap();
        assert!(!report.is_ok_and(|report| status(&report, "part") == &Status::Proved));
    }
    let refused = |file: &str, old: &str, new: &str| {
        let path = dir.join(file);
        let original = change(&path, old, new);
        let result = read();
        std::fs::write(&path, original).unwrap();
        result.err().unwrap_or_else(|| panic!("{file}: {new} is read"))
    };
    let include = "include!(\"part.rs\");";
    for (file, old, new, why) in [
        // The file has to be there, and its path has to be one that is known.
        ("src/lib.rs", include, "include!(\"absent.rs\");", "was not read"),
        (
            "src/lib.rs",
            include,
            "include!(concat!(\"part\", stringify!(.rs)));",
            "include! argument",
        ),
        ("src/lib.rs", include, "include!(\"part\\x2ers\");", "include! argument"),
        (
            "src/lib.rs",
            include,
            "include!(concat!(env!(\"OUT_DIR\"), \"/part.rs\"));",
            "--cargo-messages",
        ),
        (
            "src/lib.rs",
            include,
            "include!(concat!(env!(\"HOME\"), \"/part.rs\"));",
            "include! argument",
        ),
        // Where an invocation that a macro wrote looks for its file, and
        // what an attribute makes of one, is not read.
        (
            "src/lib.rs",
            include,
            "macro_rules! bring { () => { include!(\"part.rs\"); }; } bring!();",
            "macro expansion",
        ),
        (
            "src/lib.rs",
            include,
            "#[rustfmt::skip] include!(\"part.rs\");",
            "attributes on item macro",
        ),
        // Nor is the file of a module that an included file declares, or
        // an inner attribute there, which rustc rejects.
        (
            "src/part.rs",
            "macro_rules! scaled",
            "mod child;\nmacro_rules! scaled",
            "declared in an included file",
        ),
        (
            "src/part.rs",
            "// Items of",
            "#![allow(dead_code)]\n// Items of",
            "inner attribute",
        ),
        // The names an include is written with must be the standard ones.
        (
            "src/lib.rs",
            include,
            "include!(\"part.rs\"); mod names { pub fn env() {} } use names::env;",
            "may shadow",
        ),
        (
            "src/lib.rs",
            include,
            "include!(\"part.rs\"); use core::concat;",
            "may shadow",
        ),
        (
            "src/lib.rs",
            include,
            "#[macro_export] macro_rules! concat { () => {}; } include!(\"part.rs\");",
            "concat!",
        ),
        (
            "src/lib.rs",
            include,
            "include!(\"part.rs\"); #[macro_export] macro_rules! env { () => {}; }",
            "may shadow",
        ),
        (
            "src/lib.rs",
            "    include!(\"gen/more.rs\");",
            "    macro_rules! concat { ($a:expr, $b:expr) => { \"gen/more.rs\" }; }\n    \
             include!(concat!(\"gen/\", \"more.rs\"));",
            "may shadow concat!",
        ),
    ] {
        let err = refused(file, old, new);
        assert!(err.contains(why), "{new}: {err}");
    }
    // The same text without its files cannot be read either.
    let text = text_of(&root);
    assert!(cverif::rust::parse_text("lib.rs", &text).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

fn script(package: &str, out_dir: &Path, env: &str) -> String {
    let dir = out_dir.display().to_string().replace('\\', "\\\\");
    format!(
        r#"{{"reason":"build-script-executed","package_id":"{package}","linked_libs":[],"linked_paths":[],"cfgs":[],"env":[{env}],"out_dir":"{dir}"}}"#
    )
}

#[test]
fn an_include_under_out_dir_reads_the_file_the_build_script_wrote() {
    let dir = scratch("out-dir");
    let (main, out, other) = (dir.join("main.rs"), dir.join("out"), dir.join("host"));
    for generated in [&out, &other] {
        std::fs::create_dir_all(generated).unwrap();
    }
    let bindings = "pub fn step(x: u32) -> u32 { x.wrapping_add(3) }";
    std::fs::write(out.join("bindings.rs"), bindings).unwrap();
    std::fs::write(
        other.join("bindings.rs"),
        bindings.replace("wrapping_add(3)", "wrapping_add(4)"),
    )
    .unwrap();
    let source = "include!(concat!(env!(\"OUT_DIR\"), \"/bindings.rs\"));\n\
                  #[no_mangle] pub fn f(x: u32) -> u32 { step(x) }";
    let graph = r#"{"resolve":{"nodes":[{"id":"firmware","deps":[]}]}}"#;
    let firmware = artifact(&main, "firmware", "firmware", "lib");
    let check = |stream: &[String]| cargo_status("out-dir", stream, graph, &[(&main, source)]);
    // The directory is the one Cargo's messages give for the package.
    let known = [script("firmware", &out, ""), firmware.clone()];
    assert_eq!(check(&known).unwrap(), Status::Proved);
    let elsewhere = [script("firmware", &other, ""), firmware.clone()];
    assert!(matches!(check(&elsewhere), Ok(Status::Mismatch(_))));
    // The file there is what is compared.
    std::fs::write(
        out.join("bindings.rs"),
        bindings.replace("wrapping_add(3)", "wrapping_sub(3)"),
    )
    .unwrap();
    assert!(matches!(check(&known), Ok(Status::Mismatch(_))));
    std::fs::write(out.join("bindings.rs"), bindings).unwrap();
    // Without one directory for the package, the file is not known: no
    // script message, the script of another package, two runs with two
    // directories, or a script that sets OUT_DIR itself.
    for stream in [
        vec![firmware.clone()],
        vec![script("other", &out, ""), firmware.clone()],
        vec![
            script("firmware", &out, ""),
            script("firmware", &other, ""),
            firmware.clone(),
        ],
        vec![
            script("firmware", &out, r#"["OUT_DIR","/elsewhere"]"#),
            firmware.clone(),
        ],
    ] {
        let err = check(&stream).unwrap_err();
        assert!(err.contains("OUT_DIR"), "{err}");
    }
    // Two runs that agree, or another variable, leave it known.
    let twice = [
        script("firmware", &out, ""),
        script("firmware", &out, r#"["KIND","a"]"#),
        firmware.clone(),
    ];
    assert_eq!(check(&twice).unwrap(), Status::Proved);
    // A crate read on its own has no build script to ask.
    let alone = cverif::c::parse_files(std::slice::from_ref(&main), &Default::default());
    assert!(alone.err().unwrap().contains("--cargo-messages"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn local_inner_macros_names_the_macros_of_the_crate_root() {
    let attribute = |name: &str| {
        (
            format!("#[macro_export(local_inner_macros)]\nmacro_rules! {name} "),
            format!("#[macro_export]\nmacro_rules! {name} "),
        )
    };
    let (op, forward, halves, unless) = (
        attribute("op"),
        attribute("forward"),
        attribute("halves"),
        attribute("unless_zero"),
    );
    proved_and_each_changed(
        "local-inner",
        "local_inner.rs",
        &["rooted", "captured", "forwarded", "split", "unless", "stepped"],
        &[
            ("stepped", "table!(STEP 7);", "table!(STEP 8);"),
            // Without the attribute each name is the one in scope at the use.
            ("rooted", &op.0, &op.1),
            ("forwarded", &forward.0, &forward.1),
            ("split", &halves.0, &halves.1),
            ("unless", &unless.0, &unless.1),
            ("rooted", "$a.wrapping_add(1)", "$a.wrapping_add(2)"),
            ("split", "$a.wrapping_add(1)", "$a.wrapping_add(2)"),
            // A captured name is not one the macro wrote.
            ("captured", "$a.wrapping_add(100)", "$a.wrapping_add(101)"),
        ],
    );
    let text = text_of(corpus("local_inner.rs"));
    let read = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        cverif::rust::parse_text("local_inner.rs", &text.replace(old, new))
    };
    let unsupported = |program: &cverif::c::ast::Program, name: &str| {
        let function = program.funcs.iter().find(|f| &*f.name == name).unwrap();
        function.unsupported.is_some()
    };
    // The name has to be a macro at the root of the crate. rustc looks
    // nowhere else: not in the textual scope, not in the standard library.
    // Such a name is a macro that is not read, which could add an item
    // to the crate: the crate is not read without it.
    let body = "add_one!($a).wrapping_add($b)";
    for (old, new) in [
        ("#[macro_export]\nmacro_rules! add_one", "macro_rules! add_one"),
        (body, "stringify!($a).len() as u32 + $b"),
        (body, "if cfg!(test) { $a } else { $b }"),
    ] {
        let refused = read(old, new).err().unwrap();
        assert!(refused.contains("may add items to the crate"), "{new}: {refused}");
    }
    // A macro defined in a block keeps the names it wrote at the root.
    let block = "{ macro_rules! here { () => { add_one!(1u32) }; } $a.wrapping_add($b) }";
    let program = read(body, block).unwrap();
    assert!(unsupported(&program, "rooted"));
    assert!(!unsupported(&program, "captured"));
    let tail = "// An attribute for the formatter";
    for (old, new) in [
        // A macro that such a macro defines would keep the names it wrote
        // at the root, and the standard include! is no macro of the crate.
        (
            tail,
            "#[macro_export(local_inner_macros)] macro_rules! maker { () => { macro_rules! made { () => { add_one!(1u32) }; } }; }\nmaker!();",
        ),
        (
            tail,
            "#[macro_export(local_inner_macros)] macro_rules! maker { () => { include!(\"part.rs\"); }; }\nmaker!();",
        ),
        // Any other attribute could change what the definition means.
        (&*op.0, "#[macro_export(other)]\nmacro_rules! op "),
        (&*op.0, "#[inline]\nmacro_rules! op "),
        ("#[rustfmt::skip]", "#[rustfmt::other]"),
        ("#[rustfmt::skip]", "#[clippy::skip]"),
        // A module named like the tool comes before the tool.
        ("pub mod inner {", "mod rustfmt {}\npub mod inner {"),
    ] {
        assert!(read(old, new).is_err(), "{new}");
    }
}

#[test]
fn local_inner_macros_of_a_dependency_names_that_dependency() {
    let dir = scratch("local-inner-dep");
    let (main, lib) = (dir.join("main.rs"), dir.join("helpers.rs"));
    let stream = [
        artifact(&lib, "helpers@1", "helpers", "lib"),
        artifact(&main, "firmware", "firmware", "lib"),
    ];
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"helpers","pkg":"helpers@1","dep_kinds":[{"kind":null}]}]},
        {"id":"helpers@1","deps":[]}
    ]}}"#;
    let check =
        |source: &str, library: &str| cargo_status("inner", &stream, graph, &[(&main, source), (&lib, library)]);
    let add = "#[macro_export(local_inner_macros)] macro_rules! add { ($v:expr) => { step!($v) }; }";
    let step = |n: u32| format!("macro_rules! step {{ ($v:expr) => {{ $v.wrapping_add({n}) }}; }}");
    let library = format!("{add} #[macro_export] {}", step(3));
    let import = "#[macro_use] extern crate helpers;";
    let function = "#[no_mangle] pub fn f(x: u32) -> u32 { add!(x) }";
    let path = "#[no_mangle] pub fn f(x: u32) -> u32 { helpers::add!(x) }";
    for source in [
        format!("{import} {function}"),
        path.to_owned(),
        // A `step` of the firmware is not the one the library names.
        format!("{} {path}", step(4)),
        format!("{import} {} {function}", step(4)),
    ] {
        assert_eq!(check(&source, &library).unwrap(), Status::Proved, "{source}");
        let other = format!("{add} #[macro_export] {}", step(4));
        assert!(matches!(check(&source, &other), Ok(Status::Mismatch(_))), "{source}");
    }
    // Without the attribute it is, and so the firmware's own decides.
    let plain = library.replace("(local_inner_macros)", "");
    assert_eq!(check(&format!("{} {path}", step(3)), &plain).unwrap(), Status::Proved);
    assert!(matches!(
        check(&format!("{} {path}", step(4)), &plain),
        Ok(Status::Mismatch(_))
    ));
    // A library that exports no `step` has none for its macro, whatever
    // the firmware has in scope: rustc rejects the use.
    let private = format!("{} {add}", step(3));
    for source in [
        format!("{} {path}", step(3)),
        format!("{import} {} {function}", step(3)),
    ] {
        assert!(
            !matches!(check(&source, &private), Ok(Status::Proved)),
            "{source}: {:?}",
            check(&source, &private)
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn diagnostic_attributes_leave_the_item_as_written() {
    proved_and_changed(
        "diagnostic",
        "diagnostic.rs",
        "stepped",
        "x.wrapping_add(7)",
        "x.wrapping_add(8)",
    );
    let text = text_of(corpus("diagnostic.rs"));
    let read = |extra: &str| cverif::rust::parse_text("diagnostic.rs", &format!("{text}\n{extra}"));
    assert!(read("").is_ok());
    for extra in [
        // The name of the tool has to be the tool: a module, a crate or an
        // import of that name comes first, and its attributes are macros.
        "mod diagnostic {}",
        "mod tools { pub mod inner {} } use tools::inner as diagnostic;",
        "extern crate core as diagnostic;",
        // Other tools and a plain attribute of that name are not known.
        "#[clippy::cognitive_complexity = \"5\"] pub fn more() {}",
        "#[diagnostic] pub fn more() {}",
    ] {
        assert!(read(extra).is_err(), "{extra}");
    }
}

#[test]
fn a_test_function_leaves_no_items_in_a_non_test_build() {
    let dir = scratch("test-build");
    let main = dir.join("main.rs");
    let graph = r#"{"resolve":{"nodes":[{"id":"firmware","deps":[]}]}}"#;
    let artifact = artifact(&main, "firmware", "firmware", "lib");
    let test_build = artifact.replace(r#""test":false"#, r#""test":true"#);
    let check = |msg: &str, text: &str| cargo_status("test-build", &[msg.to_owned()], graph, &[(&main, text)]);
    let source = r#"
        #![no_std]
        mod implementation { pub fn step(x: u32) -> u32 { x.wrapping_add(3) } }
        use implementation::*;
        #[test]
        fn step() {
            macro_rules! widths {
                ($($t:ty)+) => {
                    $(test_helpers::check_width!(<$t>::MIN);)+
                };
            }
            widths!(u8 u16 u32);
        }
        #[no_mangle] pub fn f(x: u32) -> u32 { step(x) }
    "#;
    assert_eq!(check(&artifact, source).unwrap(), Status::Proved);
    let changed = source.replace("wrapping_add(3)", "wrapping_add(4)");
    assert!(matches!(check(&artifact, &changed), Ok(Status::Mismatch(_))));
    // In a test or unknown build the unexpanded macro is still checked.
    for refusal in [
        cverif::rust::parse_text("main.rs", source).err(),
        check(&test_build, source).err(),
        check(&artifact, &source.replace("#[test]", "#[ignore]")).err(),
    ] {
        assert!(
            refusal.as_deref().is_some_and(|s| s.contains("check_width!")),
            "{refusal:?}"
        );
    }
    let shadowed = source.replace("#[test]", "use crate::implementation::step as test; #[test]");
    assert!(check(&artifact, &shadowed).is_err_and(|e| e.contains("shadow the Rust attribute 'test'")));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_panic_and_ignore_say_nothing_about_the_function() {
    proved_and_changed("test-attrs", "test_attrs.rs", "kept", "x ^ 0x3c", "x ^ 0x3d");
    let text = text_of(corpus("test_attrs.rs"));
    let read = |extra: &str| cverif::rust::parse_text("test_attrs.rs", &format!("{text}\n{extra}"));
    assert!(read("").is_ok());
    // They are attributes of a function, not of a module or a crate.
    assert!(read("pub mod more { #![should_panic] }").is_err());
    assert!(read("pub mod more { #![ignore] }").is_err());
}

#[test]
fn a_fragment_ends_where_rustc_ends_it() {
    proved_and_each_changed(
        "boundary",
        "boundary.rs",
        &["below", "cast", "summed", "checked", "third", "shifted"],
        &[
            ("below", "pick!(x < y, x | y, x << 2)", "pick!(x < y, x | y, x << 3)"),
            ("below", "pick!(x < y, x | y, x << 2)", "pick!(x <= y, x | y, x << 2)"),
            ("cast", "x as u16 as u32 | 1 < y", "x as u16 as u32 | 3 < y"),
            ("cast", "x as u16 as u32 | 1 < y", "x as u8 as u32 | 1 < y"),
            // The part after the type is the optional one of the matcher.
            ("summed", "constant!(SUM: u32 = 5, 2);", "constant!(SUM: u32 = 4, 2);"),
            ("summed", "constant!(SUM: u32 = 5, 2);", "constant!(SUM: u32, 2);"),
            ("summed", "Option<u32>, 1 << 4", "Option<u32>, 1 << 5"),
            (
                "checked",
                "| u16 | [u8; 4] = x.checked_add(1); 9",
                "| u16 = x.checked_add(1); 9",
            ),
            ("checked", "x.checked_add(1); 9", "x.checked_add(2); 9"),
            ("third", "[1, x, x | 8, x << 2] } 2", "[1, x, x | 8, x << 2] } 3"),
            ("shifted", "x << 1 | 1", "x << 1 | 3"),
        ],
    );
    let text = text_of(corpus("boundary.rs"));
    let read = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        cverif::rust::parse_text("boundary.rs", &text.replace(old, new))
    };
    // A bound list or a joined closing angle leaves the optional
    // initializer for the matcher. A missing angle still stops the crate.
    let old = "constant!(SUM: u32 = 5, 2);";
    for new in ["constant!(SUM: Send + Sync = 5, 2);", "constant!(SUM: Vec<u32>= 5, 2);"] {
        let program = read(old, new).unwrap();
        let summed = program.funcs.iter().find(|f| &*f.name == "summed").unwrap();
        assert!(summed.unsupported.is_none(), "{new}");
    }
    assert!(read(old, "constant!(SUM: Vec<u32 = 5, 2);").is_err());
    // In an expression the function is left out, alone.
    let program = read("pick!(x < y, x | y, x << 2)", "pick!(x @ y < y, x | y, x << 2)").unwrap();
    let function = |name: &str| program.funcs.iter().find(|f| &*f.name == name).unwrap();
    assert!(function("below").unsupported.is_some() && function("cast").unsupported.is_none());
}

#[test]
fn attributes_of_an_item_macro_invocation_stay_with_the_invocation() {
    proved_and_each_changed(
        "macro-attrs",
        "macro_attrs.rs",
        &["by_three", "by_five", "by_seven", "turned"],
        &[
            // What the invocation says is what is compared.
            ("by_three", "by_three: 3", "by_three: 4"),
            ("by_seven", "by_seven: 7", "by_seven: 8"),
            ("turned", "turned, 9", "turned, 8"),
            ("by_five", "x.wrapping_add($n)", "x.wrapping_sub($n)"),
        ],
    );
    let text = text_of(corpus("macro_attrs.rs"));
    let read = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        cverif::rust::parse_text("macro_attrs.rs", &text.replace(old, new))
    };
    let skip = "#[rustfmt::skip]\nsteps!";
    let allow = "#[allow(dead_code)]";
    // rustc reads these as nothing on an invocation, whatever they say.
    for new in ["#[deprecated]", "#[warn(missing_docs)]", "#[expect(unused)]"] {
        assert!(read(allow, new).is_ok(), "{new}");
    }
    for (old, new) in [
        // An attribute that is not known to be inert could be a macro that
        // rewrites the invocation, or a condition that removes it.
        (skip, "#[custom]\nsteps!"),
        (skip, "#[tools::rewrite]\nsteps!"),
        (skip, "#[rustfmt::other]\nsteps!"),
        (skip, "#[clippy::skip]\nsteps!"),
        (skip, "#[cfg(feature = \"more\")]\nsteps!"),
        (skip, "#[cfg_attr(feature = \"more\", custom)]\nsteps!"),
        (skip, "#[derive(Clone)]\nsteps!"),
        (skip, "#[macro_use]\nsteps!"),
        (skip, "#[macro_export]\nsteps!"),
        // A module named like the tool comes before the tool.
        ("pub struct Counter {", "mod rustfmt {}\npub struct Counter {"),
    ] {
        assert!(read(old, new).is_err(), "{new}");
    }
}

#[test]
fn braces_of_a_const_argument_are_no_item_body() {
    proved_and_each_changed(
        "const-braces",
        "const_braces.rs",
        &["doubled", "last"],
        &[
            ("doubled", "N * 2", "N * 3"),
            ("doubled", "Buffer::<8>::width()", "Buffer::<9>::width()"),
            ("last", "x.wrapping_sub(9)", "x.wrapping_sub(8)"),
        ],
    );
    if !target_ready() {
        return;
    }
    let src = corpus("const_braces.rs");
    let dir = scratch("const-braces-impls");
    let text = text_of(&src);
    let image = compile(&src, &dir, "2", &[]);
    let read = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        cverif::rust::parse_text("const_braces.rs", &text.replace(old, new)).unwrap()
    };
    // Each impl is the one its header names: another body under the same
    // header, or the body of the other header, is not what was compiled.
    for (function, old, new) in [
        ("scaled", "x.wrapping_mul(3)", "x.wrapping_mul(7)"),
        (
            "scaled",
            "impl Scale for Buffer<{ 1 + 2 }>",
            "impl Scale for Buffer<{ 1 + 1 }>",
        ),
        ("scaled", "<Buffer<{ 1 + 2 }> as Scale>", "<Buffer<{ 2 + 2 }> as Scale>"),
        ("four", "        4\n", "        6\n"),
        // The impl that the build leaves out goes with its body.
        ("four", "target_pointer_width = \"32\"", "target_pointer_width = \"16\""),
    ] {
        let report = verify(&read(old, new), &image, &Default::default());
        assert_ne!(status(&report, function), &Status::Proved, "{new}");
        assert_eq!(status(&report, "last"), &Status::Proved, "{new}");
    }
    let program = cverif::rust::parse_text("const_braces.rs", &text).unwrap();
    let report = verify(&program, &image, &Default::default());
    for function in ["four", "scaled"] {
        assert!(!matches!(status(&report, function), Status::Mismatch(_)), "{function}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_type_or_a_path_is_taken_in_an_arm_that_a_later_arm_could_replace() {
    proved_and_each_changed(
        "arms",
        "arms.rs",
        &[
            "by_one",
            "by_six",
            "by_none",
            "types",
            "paths",
            "forwarded_types",
            "forwarded_paths",
            "forwarded_others",
        ],
        &[
            ("by_one", "adder!($name: $t, 1);", "adder!($name: $t, 2);"),
            ("by_six", "adder!(by_six: u32, 6);", "adder!(by_six: u32, 7);"),
            ("by_none", "adder!(by_none: u32,);", "adder!(by_none: u32);"),
            // What follows the type selects the arm.
            ("types", "kind!(Option<u32>)", "kind!(Option<u32>, x)"),
            ("types", "kind!(u32 x) << 9", "kind!(u32, x) << 9"),
            ("types", "kind!([u8; 4] = x) << 6", "kind!([u8; 4]) << 6"),
            ("types", "kind!(&u32, 5) << 15", "kind!(&u32 5) << 15"),
            ("types", "kind!(!x) << 18", "kind!(!) << 18"),
            ("types", "kind!(5) << 12", "kind!(u8) << 12"),
            ("types", "($t:ty) => {\n        1u32", "($t:ty) => {\n        5u32"),
            (
                "types",
                "($t:ty = $($rest:tt)*) => {\n        3u32",
                "($t:ty = $($rest:tt)*) => {\n        2u32",
            ),
            // A qualified path and a macro invocation are no `path`.
            (
                "paths",
                "named!(<u32 as Default>::default) << 4",
                "named!(u32::default) << 4",
            ),
            ("paths", "named!(kind!(u32)) << 8", "named!(kind) << 8"),
            ("paths", "named!(a + b) << 10", "named!(a, b) << 10"),
            // A forwarded type ends where it was captured, whatever follows.
            ("forwarded_types", "kind!($t + Send) << 12", "kind!($t) << 12"),
            ("forwarded_types", "kind!($t<u8>) << 18", "kind!($t) << 18"),
            ("forwarded_types", "named!($t) << 21", "named!($t x) << 21"),
            ("forwarded_paths", "named!($p::c) << 18", "named!($p) << 18"),
            ("forwarded_paths", "kind!($p<u8>) << 6", "kind!($p) << 6"),
            // An expression begins no type.
            (
                "forwarded_others",
                "kind!($e) | kind!($e, 1) << 3",
                "kind!(u8) | kind!($e, 1) << 3",
            ),
            ("forwarded_others", "kind!($m) << 12", "kind!(u8) << 12"),
        ],
    );
    let text = text_of(corpus("arms.rs"));
    let read = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        cverif::rust::parse_text("arms.rs", &text.replace(old, new))
    };
    let unsupported = |program: &cverif::c::ast::Program, name: &str| {
        let function = program.funcs.iter().find(|f| &*f.name == name).unwrap();
        function.unsupported.is_some()
    };
    // A bound list is a type fragment even where it would not be a
    // usable type in the expansion. The selected arm can discard it.
    for new in [
        "kind!('a + Send)",
        "kind!(?Sized)",
        "kind!(u32 + Send)",
        "kind!(Option<u32>= x)",
    ] {
        let program = read("kind!(Option<u32>)", new).unwrap();
        assert!(!unsupported(&program, "types"), "{new}");
    }
    // Whether rustc tries a type here still depends on the edition.
    for new in ["kind!(async)", "kind!(gen)"] {
        let program = read("kind!(Option<u32>)", new).unwrap();
        assert!(unsupported(&program, "types"), "{new}");
        assert!(!unsupported(&program, "paths"), "{new}");
    }
    // A forwarded path goes on as a type before `+`.
    let program = read("kind!($p<u8>) << 6", "kind!($p + Send) << 6").unwrap();
    assert!(!unsupported(&program, "forwarded_paths"));
    // Before `!` it names a macro, and one that is not read could add an
    // item to the crate.
    let refused = read("kind!($p<u8>) << 6", "kind!($p!()) << 6").err().unwrap();
    assert!(refused.contains("may add items to the crate"), "{refused}");
    // An inner comma in a closure or type argument list is part of
    // the first expression. It cannot on its own select the second arm.
    let more = "macro_rules! first { ($e:expr) => { 1u32 }; ($e:expr, $f:expr) => { 2u32 }; }\n\
                #[unsafe(no_mangle)]\npub extern \"C\" fn exprs(x: u32) -> u32 { x ^ first!(x) }";
    for call in [
        "first!(x)",
        "first!(x + 1)",
        "first!(|a, b| a as u32)",
        "first!(x as u32)",
        "first!(ops::call(x) as u32)",
        "first!(x as *const Pair<A, B>, y as u16)",
        "first!((x as u16) as u32)",
        "first!(p.cast::<Pair<u8, u16>>() as usize)",
        "first!(|a, b| a + b)",
        "first!(ops::call::<u32>(x))",
        "first!(|a: Pair<u8, u16>| a.lo, ops::call::<u8, u16>(x))",
    ] {
        let other = more.replace("first!(x)", call);
        let program = cverif::rust::parse_text("arms.rs", &format!("{text}\n{other}")).unwrap();
        assert!(!unsupported(&program, "exprs"), "{call}");
    }
    // An edition-dependent name, incomplete cast or stray operand can
    // still leave the arm uncertain.
    for call in [
        "first!(x + gen)",
        "first!(x as)",
        "first!(x as u16 y)",
        "first!(x as *const)",
        "first!(x as Foo<A, B)",
        "first!(x as gen)",
        "first!(x as Foo<gen>)",
        "first!(x as u32 < 2)",
        "first!(p.cast::<gen>())",
        "first!(x +)",
        "first!(gen)",
        "first!(async)",
        "first!(_)",
        "first!(|a, b| a + b c)",
        "first!(|a, b)",
        "first!(move ||)",
        "first!(async::call(x))",
        "first!(ops::gen(x))",
        "first!(ops::call::<gen>(x))",
        "first!(ops::call::<u32>>(x))",
    ] {
        let other = more.replace("first!(x)", call);
        let program = cverif::rust::parse_text("arms.rs", &format!("{text}\n{other}")).unwrap();
        assert!(
            unsupported(&program, "exprs") && !unsupported(&program, "types"),
            "{call}"
        );
    }
    // An uncertain type in an item macro still leaves the crate unread.
    assert!(read("adder!(by_six: u32, 6);", "adder!(by_six: async, 6);").is_err());
}

#[test]
fn an_import_from_a_child_that_globs_its_parent_is_no_cycle() {
    proved_and_each_changed(
        "child_glob",
        "child_glob.rs",
        &["stepped", "twiced", "chained"],
        &[
            // The child reads the parent's function through its glob.
            (
                "stepped",
                "pub fn base() -> u32 {\n        3",
                "pub fn base() -> u32 {\n        4",
            ),
            // Its own function comes before the parent's of the same name.
            (
                "stepped",
                "fn scale() -> u32 {\n            7",
                "fn scale() -> u32 {\n            5",
            ),
            (
                "stepped",
                "fn scale() -> u32 {\n            7",
                "fn unused() -> u32 {\n            7",
            ),
            (
                "twiced",
                "pub fn scale() -> u32 {\n        5",
                "pub fn scale() -> u32 {\n        6",
            ),
            ("twiced", "$e.wrapping_mul(2)", "$e.wrapping_mul(4)"),
            ("chained", "x.wrapping_mul(3)", "x.wrapping_mul(5)"),
            ("chained", "$e.wrapping_mul(2)", "$e.wrapping_mul(4)"),
        ],
    );
    let text = text_of(corpus("child_glob.rs"));
    let read = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        cverif::rust::parse_text("child_glob.rs", &text.replace(old, new))
    };
    let cyclic = |result: Result<cverif::c::ast::Program, String>| {
        assert!(result.is_err_and(|e| e.contains("cyclic Rust glob imports")));
    };
    // A macro of the crate has the name: the import could be its import,
    // through the glob of the child, and has to wait for the child.
    cyclic(read(
        "pub mod outer {",
        "#[macro_export]\nmacro_rules! apply { () => { 0u32 }; }\npub mod outer {",
    ));
    // The same when the name is one that an import gives to a macro.
    cyclic(read(
        "pub use self::inner::apply;",
        "pub use self::inner::apply;\n    pub use self::inner::twice as wide;\n    pub use crate::tools::twice;",
    ));
    // A macro that goes around: rustc resolves it, and it is refused.
    cyclic(read(
        "pub mod outer {",
        "pub use self::again::double as wide;\nmod again { pub use super::*; }\npub mod outer {",
    ));
    // Two globs that read each other are still a cycle.
    cyclic(read(
        "pub mod outer {",
        "pub mod left { pub use super::right::*; }\npub mod right { pub use super::left::*; }\npub mod outer {",
    ));
    // The name comes to the child by a glob of its own, and the parent's
    // import of it comes back by the other: not followed.
    let around = read(
        "    mod inner {\n        use super::*;",
        "    pub mod third {\n        pub fn value() -> u32 {\n            9\n        }\n    }\n    \
         pub use self::inner::value;\n    mod inner {\n        pub use super::third::*;\n        use super::*;",
    );
    assert!(around.is_err_and(|e| e.contains("ambiguous Rust glob import")));
}

#[test]
fn naming_core_again_leaves_it_the_standard_library() {
    proved_and_each_changed(
        "core_self",
        "core_self.rs",
        &["sized", "aligned"],
        &[
            ("sized", "mem::size_of::<u64>()", "mem::size_of::<u32>()"),
            ("sized", "core::mem::size_of::<u16>()", "core::mem::size_of::<u8>()"),
            ("sized", "core::cmp::max(words(x), y)", "core::cmp::min(words(x), y)"),
            (
                "aligned",
                "core::mem::align_of::<u64>()",
                "core::mem::align_of::<u16>()",
            ),
        ],
    );
    let text = text_of(corpus("core_self.rs"));
    let read = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        cverif::rust::parse_text("core_self.rs", &text.replace(old, new))
    };
    // Another thing named `core` anywhere in the crate: `core::str` could
    // be another module, and the crate is not read.
    for (old, new) in [
        ("    use core;\n", "    use crate::sizes as core;\n"),
        ("    use core;\n", "    use core;\n    mod inner { pub mod core {} }\n"),
        (
            "    use core::{self, mem};",
            "    use core::{mem::{self as core}, mem};",
        ),
        ("extern crate core;", "extern crate alloc as core;"),
        ("extern crate core;", "mod core {}"),
        ("extern crate core;", "pub mod other { pub mod core {} }"),
    ] {
        assert!(read(old, new).is_err(), "{new}");
    }
}

#[test]
fn naming_core_again_leaves_it_the_dependency_of_that_name() {
    let dir = scratch("core-name");
    let (main, lib) = (dir.join("main.rs"), dir.join("other.rs"));
    let library = "pub fn add(x: u32) -> u32 { x.wrapping_add(3) }";
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"core","pkg":"other@1","dep_kinds":[{"kind":null}]}]},
        {"id":"other@1","deps":[]}
    ]}}"#;
    let stream = [
        artifact(&lib, "other@1", "other", "lib"),
        artifact(&main, "firmware", "firmware", "lib"),
    ];
    let check =
        |source: &str, library: &str| cargo_status("core-name", &stream, graph, &[(&main, source), (&lib, library)]);
    let function = "#[no_mangle] pub fn f(x: u32) -> u32 { m::g(x) }";
    for source in [
        format!("pub mod m {{ use core::{{self, add}}; pub fn g(x: u32) -> u32 {{ core::add(x) }} }} {function}"),
        format!("pub mod m {{ use core; pub fn g(x: u32) -> u32 {{ core::add(x) }} }} {function}"),
        format!("extern crate core; pub mod m {{ pub fn g(x: u32) -> u32 {{ core::add(x) }} }} {function}"),
    ] {
        assert_eq!(check(&source, library).unwrap(), Status::Proved, "{source}");
        let other = library.replace("wrapping_add(3)", "wrapping_add(4)");
        assert!(matches!(check(&source, &other), Ok(Status::Mismatch(_))), "{source}");
    }
    // The standard library is not what `core` names in this build.
    let standard = format!("pub mod m {{ use core; pub fn g(x: u32) -> u32 {{ core::cmp::max(x, 3) }} }} {function}");
    assert!(!matches!(check(&standard, library), Ok(Status::Proved)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_anonymous_constant_can_group_impls_without_changing_their_scope() {
    proved_and_each_changed(
        "grouped-impls",
        "grouped_impls.rs",
        &["inherent", "via_trait", "guarded"],
        &[
            ("inherent", "wrapping_add(5)", "wrapping_add(6)"),
            ("via_trait", "rotate_left(3)", "rotate_left(4)"),
            ("guarded", "*self.0 = 7", "*self.0 = 8"),
        ],
    );
}

#[test]
fn projection_impls_reserve_methods_without_exposing_their_helpers() {
    let file = "projection_impls.rs";
    proved_and_changed("projections", file, "adjusted", "wrapping_add(1)", "wrapping_add(2)");
    let text = text_of(corpus(file));
    // The object agrees with the trait method. The inherent method
    // instead adds seven and depends on the private Projection type.
    let image = Image::from_raw(&[3, 0x30, 0x70, 0x47], 0x1000, "00001000 T projected\n").unwrap();
    let check = |source: &str| {
        let program = cverif::rust::parse_text(file, source).unwrap();
        let report = verify(&program, &image, &Default::default());
        status(&report, "projected").clone()
    };
    assert!(matches!(check(&text), Status::Unsupported(_)));
    let without = text.replace("method! {}", "");
    assert_eq!(check(&without), Status::Proved);
    let method = "pub fn project(&self) -> u32 { self.0.wrapping_add(7) }";
    assert!(matches!(
        check(&text.replace("method! {}", method)),
        Status::Unsupported(_)
    ));

    let generic = r#"
        #[repr(transparent)] pub struct Word<T>(pub T);
        trait Read { fn project(&self) -> u32; }
        impl Read for Word<u32> { fn project(&self) -> u32 { self.0.wrapping_add(3) } }
        const _: () = {
            struct Projection<T> { value: T }
            impl<T> Word<T> { fn project(&self) -> u32 { 7 } }
        };
        #[no_mangle] pub fn projected(x: u32) -> u32 {
            let word: Word<u32> = Word(x);
            word.project()
        }
    "#;
    assert!(matches!(check(generic), Status::Unsupported(_)));
    let other = generic.replace("fn project(&self) -> u32 { 7 }", "fn other(&self) -> u32 { 7 }");
    assert_eq!(check(&other), Status::Proved);
    let specialized = generic.replace("impl<T> Word<T>", "impl<T> Word<Option<T>>");
    assert!(cverif::rust::parse_text(file, &specialized).is_err());

    let drop = "impl Drop for Word { fn drop(&mut self) {} }";
    for extra in [
        drop.to_owned(),
        format!("fn helper() {{ {drop} }}"),
        format!("impl Word {{ fn helper() {{ {drop} }} }}"),
        format!("macro_rules! add {{ () => {{ {drop} }}; }} add! {{}}"),
        "use crate::Word as Alias;".to_owned(),
        "type Alias = Word;".to_owned(),
        "trait Other { fn shadow(&self); }".to_owned(),
        "#[cfg(feature = \"project\")]".to_owned(),
    ] {
        let changed = text.replace("impl Word {", &format!("{extra} impl Word {{"));
        assert!(cverif::rust::parse_text(file, &changed).is_err(), "{extra}");
    }
}

#[test]
fn a_hidden_associated_type_never_names_the_module_type() {
    let file = "hidden_types.rs";
    proved_and_changed("hidden-types", file, "outer_size", "Marker(pub u32)", "Marker(pub u16)");
    let text = text_of(corpus(file));
    let program = cverif::rust::parse_text(file, &text).unwrap();
    // A call returning the size of the module's Marker would agree
    // with this object. The actual associated type has size zero.
    let image = Image::from_raw(&[4, 0x20, 0x70, 0x47], 0x1000, "00001000 T hidden_size\n").unwrap();
    let report = verify(&program, &image, &Default::default());
    assert!(matches!(status(&report, "hidden_size"), Status::Unsupported(_)));
    let projection = "impl Start for Word";
    // Removing the first block's local declaration and its Add impl
    // really does select the module type, even with the second block.
    let start = text.find("const _: () = {").unwrap();
    let end = text.find(projection).unwrap();
    let exposed = text.replacen(&text[start..end], "const _: () = { ", 1);
    let program = cverif::rust::parse_text(file, &exposed).unwrap();
    let report = verify(&program, &image, &Default::default());
    assert_eq!(status(&report, "hidden_size"), &Status::Proved);

    for extra in [
        "use core::ops::Add;",
        "impl<Marker> Trait for Marker {}",
        "impl Trait for Marker { fn f() { impl Word { fn get() {} } } }",
        "impl Other for Word { fn get() {} }",
        "#[cfg(feature = \"other\")]",
    ] {
        let changed = text.replace(projection, &format!("{extra} {projection}"));
        let why = cverif::rust::parse_text(file, &changed).err().unwrap();
        assert!(why.contains("impl inside a block"), "{extra}: {why}");
    }
}

#[test]
fn an_assertion_of_a_bound_uses_a_trait_local_to_its_block() {
    proved_and_changed(
        "marker",
        "local_marker.rs",
        "adjusted",
        "wrapping_add(1)",
        "wrapping_add(2)",
    );
}

/// An impl that stands in a block has the reach of one in the module.
/// When it cannot be read, what it adds cannot be left out: a function
/// that holds a `Guard` would be read without its destructor.
#[test]
fn an_impl_inside_a_block_stops_the_crate() {
    let read = |item: &str| {
        let text = format!(
            "#![no_std]\npub struct Guard(*mut u32);\n{item}\n\
             #[no_mangle]\npub unsafe extern \"C\" fn f(p: *mut u32, x: u32) -> u32 {{\n    \
             let _guard = Guard(p);\n    x.wrapping_add(1)\n}}\n"
        );
        cverif::rust::parse_text("nested.rs", &text)
    };
    let destructor = "impl Drop for Guard { fn drop(&mut self) { unsafe { *self.0 = 7 } } }";
    let method = "impl Guard { pub fn get(&self) -> u32 { 2 } }";
    for item in [
        format!("const _: () = {{ {destructor} use core::ops::Drop; }};"),
        format!("const _: () = {{ {destructor} type Alias = Guard; }};"),
        format!("const _: () = {{ impl Guard {{ fn inner() {{ {destructor} }} }} }};"),
        format!("const _: () = {{ #[cfg(feature = \"std\")] {destructor} }};"),
        "trait Check {} pub fn other() { trait Check {} impl self::Check for Guard {} }".to_owned(),
        "trait Other {} pub fn other() { trait Check {} impl Other for Guard {} }".to_owned(),
        "pub fn other() { trait Check { fn get(); } impl Check for Guard { fn get() {} } }".to_owned(),
        "pub fn other() { trait Check { fn get() {} } impl Check for Guard {} }".to_owned(),
        "trait Check {} pub fn other() { #[cfg(feature = \"std\")] trait Check {} impl Check for Guard {} }".to_owned(),
        format!("pub static WORD: u32 = {{ {destructor} 3 }};"),
        format!("pub fn other() {{ {destructor} }}"),
        format!("pub fn other() {{ let _x = 1; {method} }}"),
        format!("pub fn other() {{ if true {{ }} {method} }}"),
        format!("pub fn other() {{ #[allow(dead_code)] {method} }}"),
        "pub fn other() { unsafe impl Send for Guard {} }".to_owned(),
        format!("pub fn other() {{ mod inner {{ use super::Guard; {destructor} }} }}"),
        format!("pub mod m {{ use crate::Guard; pub fn other() {{ {destructor} }} }}"),
        format!("pub struct Sized([u8; {{ {method} 3 }}]);"),
        format!("impl Guard {{ pub fn one(&self) -> u32 {{ {destructor} 1 }} }}"),
        format!("pub trait One {{ fn one(&self) -> u32 {{ {destructor} 1 }} }}"),
        format!("trait Timer {{ fn wait(); }} impl Timer for Guard {{ fn wait() {{ {destructor} }} }}"),
        // A macro used for a statement leaves its items in the block.
        format!("macro_rules! add {{ () => {{ {destructor} }}; }}\npub fn other() {{ add!(); }}"),
        format!("macro_rules! add {{ () => {{ {method} {destructor} }}; }}\npub fn other() {{ add! {{}} }}"),
        // A type of the block beside it does not make the impl its own.
        format!("pub fn other() {{ struct Local(u32); {destructor} }}"),
        "pub fn other() { type Local = Guard; impl Local { pub fn get(&self) -> u32 { 2 } } }".to_owned(),
        "pub fn other() { struct Local(u32); impl From<Local> for Guard { fn from(_: Local) -> Guard { loop {} } } }"
            .to_owned(),
        "pub trait Mark {}\npub fn other() { struct Local(u32); impl<T> Mark for T {} }".to_owned(),
        "pub fn other() { struct Local(u32); impl Drop for self::Guard { fn drop(&mut self) {} } }".to_owned(),
        "pub fn other() { struct Local(u32); impl Local { fn get() {} } { impl Guard { fn get() {} } } }".to_owned(),
    ] {
        let result = read(&item);
        assert!(
            result.as_ref().is_err_and(|e| e.contains("impl inside a block")),
            "{item}: {:?}",
            result.err()
        );
    }
    // In a module the impl is read, and `impl Trait` is a type wherever
    // it stands. An impl for a type that its own block declares reaches
    // nothing outside the block, also when the name is one of the crate.
    for item in [
        format!("pub mod m {{ use crate::Guard; {method} }}"),
        format!("const _: () = {{ {destructor} }};"),
        "pub fn other() { trait Check {} impl Check for Guard {} }".to_owned(),
        "pub fn other() { struct Local(u32); impl Drop for Local { fn drop(&mut self) {} } }".to_owned(),
        "trait Timer { fn wait(); } impl Timer for Guard { fn wait() { struct Local(u32); impl Drop for Local { fn drop(&mut self) {} } } }".to_owned(),
        "pub fn other() { impl Local { fn get(&self) -> u32 { self.0 } } struct Local(u32); }".to_owned(),
        "pub fn other() { struct Guard(u32); impl Drop for Guard { fn drop(&mut self) {} } }".to_owned(),
        "pub fn other() { enum Kind<T> { A(T) } impl<T: Copy> Clone for Kind<T> where T: Copy { fn clone(&self) -> Self { loop {} } } }"
            .to_owned(),
        "macro_rules! add { () => { struct Local(u32); impl Local { fn get(&self) -> u32 { self.0 } } }; }\npub fn other() { add!(); }"
            .to_owned(),
        "pub fn other(x: impl Copy) -> impl Copy { x }".to_owned(),
        "pub fn other(x: (impl Copy, u8)) -> (impl Copy, u8) { x }".to_owned(),
        "pub fn other() { fn inner(x: (impl Copy, [u8; { 3 }])) -> (impl Copy) { x.0 } }".to_owned(),
        "pub fn other() -> (impl Fn(u32) -> u32) { |x| x }".to_owned(),
        "pub trait Wide<const N: usize> {}\npub fn other(x: (impl Wide<{ 1 + 2 }>, u8)) -> u8 { x.1 }".to_owned(),
    ] {
        let result = read(&item);
        assert!(result.is_ok(), "{item}: {:?}", result.err());
    }
}

/// The method tells the impl of `Drop`, under whatever path the trait is
/// written, and `r#drop` is the same name.
#[test]
fn a_destructor_under_a_raw_name_is_not_left_out() {
    let read = |item: &str| {
        let text = format!(
            "#![no_std]\npub struct Guard(*mut u32);\n{item}\n\
             #[no_mangle]\npub unsafe extern \"C\" fn f(p: *mut u32, x: u32) -> u32 {{\n    \
             let _guard = Guard(p);\n    x.wrapping_add(1)\n}}\n"
        );
        cverif::rust::parse_text("raw.rs", &text)
    };
    for item in [
        "impl Drop for Guard { fn r#drop(&mut self) { unsafe { *self.0 = 7 } } }",
        "use core::ops::Drop as Last;\nimpl Last for Guard { fn r#drop(&mut self) { unsafe { *self.0 = 7 } } }",
        "use core::ops::Drop as Last;\nimpl Last for Guard { fn drop(&mut self) { unsafe { *self.0 = 7 } } }",
        "use core::ops as o;\nimpl o::Drop for Guard { fn r#drop(&mut self) { unsafe { *self.0 = 7 } } }",
    ] {
        assert!(read(item).is_err(), "{item}");
    }
    assert!(read("impl Drop for Guard { fn drop(&mut self) { unsafe { *self.0 = 7 } } }").is_ok());
}

#[test]
fn an_import_of_the_standard_drop_is_the_trait() {
    proved_and_each_changed(
        "drop_import",
        "drop_import.rs",
        &["guarded"],
        &[
            ("guarded", "unsafe { *self.0 = 7 }", "unsafe { *self.0 = 8 }"),
            ("guarded", "x.wrapping_add(1)", "x.wrapping_add(2)"),
            // Without the destructor nothing is written.
            ("guarded", "let _guard = private::Guard(p);", "let _guard = p;"),
        ],
    );
    let text = text_of(corpus("drop_import.rs"));
    let read = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        cverif::rust::parse_text("drop_import.rs", &text.replace(old, new))
    };
    // The name is imported from somewhere else, or `core` is not known to
    // be the library: the impl could be one of another trait.
    for (old, new) in [
        ("pub use core::ops::Drop;", "pub use crate::other::Drop;"),
        ("pub use core::ops::Drop;", "pub use core::ops::Deref as Drop;"),
        (
            "pub use core::ops::Drop;",
            "pub use core::ops::Drop;\n    mod inner { pub mod core {} }",
        ),
        ("pub use core::ops::Drop;", "pub use super::core::ops::Drop;"),
    ] {
        let other = "pub mod other { pub trait Drop { fn drop(&mut self); } }\n";
        let result = cverif::rust::parse_text("drop_import.rs", &format!("{}{other}", text.replace(old, new)));
        assert!(result.is_err(), "{new}");
        assert_eq!(text.matches(old).count(), 1, "{old}");
    }
    // An impl of `Drop` without a method that is read is still refused,
    // with the name in the place of the trait.
    for (old, new) in [
        (
            "fn drop(&mut self) {\n            unsafe { *self.0 = 7 }\n        }",
            "fn r#drop(&mut self) {\n            unsafe { *self.0 = 7 }\n        }",
        ),
        (
            "impl<T: ?Sized + Drop> core::ops::Index<usize> for Detect<T> {",
            "impl<T: ?Sized> Drop for Detect<T> {",
        ),
        (
            "impl<T: ?Sized + Drop> core::ops::Index<usize> for Detect<T> {",
            "impl<T: ?Sized + Copy> core::ops::Drop for Detect<T> {",
        ),
    ] {
        let result = read(old, new);
        assert!(
            result.as_ref().is_err_and(|e| e.contains("destructor body")),
            "{new}: {:?}",
            result.err()
        );
    }
    // The name in a bound, in a where clause or in the type the impl is
    // for leaves an impl of another trait what it is.
    for new in [
        "impl<T: ?Sized> core::ops::Index<usize> for Detect<T> where T: Drop {",
        "impl<T: ?Sized + for<'a> PartialEq<&'a u8> + Drop> core::ops::Index<usize> for Detect<T> {",
        "impl core::ops::Index<usize> for Detect<dyn Drop> {",
    ] {
        let result = read("impl<T: ?Sized + Drop> core::ops::Index<usize> for Detect<T> {", new);
        assert!(result.is_ok(), "{new}: {:?}", result.err());
    }
}

#[test]
fn a_block_glob_of_a_local_enum_cannot_import_a_macro() {
    let src = r#"
        #![no_std]
        #[macro_use] extern crate alloc;
        pub enum Choice<T> { Something(T), Nothing }
        pub fn other() { use Choice::*; let _v = vec![Something(1u32), Nothing]; }
        #[unsafe(no_mangle)] pub fn f(x: u32) -> u32 { x.wrapping_add(3) }
    "#;
    let read = |text: &str, edition| {
        let mut opts = cverif::c::Options::default();
        if let Some(year) = edition {
            opts.rust.set_edition(year).unwrap();
        }
        cverif::c::parse_text("lib.rs", text, &opts)
    };
    let image = Image::from_raw(&[3, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |text: &str| {
        let program = read(text, None).unwrap();
        verify(&program, &image, &Default::default())
    };
    assert_eq!(status(&check(src), "f"), &Status::Proved);
    assert!(matches!(
        status(&check(&src.replace("add(3)", "add(4)")), "f"),
        Status::Mismatch(_)
    ));
    let nested = src
        .replace("pub enum", "mod child { pub enum")
        .replace("#[unsafe", "} #[unsafe");
    assert!(read(&nested, Some("2021")).is_ok());
    assert!(read(&nested, Some("2015")).is_err());
    assert!(read(&nested, None).is_err());
    for change in [
        src.replace("use Choice", "mod Choice {} use Choice"),
        src.replace("use Choice", "use dep as Choice; use Choice"),
        src.replace("use Choice", "use dep::*; use Choice"),
        src.replace("use Choice", "use ::Choice"),
        src.replace("pub enum", "#[cfg(unknown)] pub enum"),
        src.replace("use Choice", "use Unknown"),
        src.replace("use Choice", "use Choice::*; use dep::vec; use Choice"),
    ] {
        let why = read(&change, Some("2021")).err().unwrap();
        assert!(why.contains("may add items"), "{change}: {why}");
    }
}

#[test]
fn a_macro_left_in_a_block_stops_the_crate_unless_it_adds_no_item() {
    proved_and_each_changed(
        "unread",
        "unread.rs",
        &["held", "standard", "defined_in_block"],
        &[
            ("defined_in_block", "wrapping_add(9)", "wrapping_add(10)"),
            ("held", "x.wrapping_add(1)", "x.wrapping_add(2)"),
            ("standard", "core::matches!(x, 3 | 5)", "core::matches!(x, 3 | 6)"),
            ("standard", "at!(Pair, high)", "at!(Pair, low)"),
            (
                "standard",
                "core::mem::offset_of!(Pair, high)",
                "core::mem::offset_of!(Pair, low)",
            ),
        ],
    );
    let text = text_of(corpus("unread.rs"));
    let read = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        cverif::rust::parse_text("unread.rs", &text.replace(old, new))
    };
    let unsupported = |program: &cverif::c::ast::Program, name: &str| {
        let function = program.funcs.iter().find(|f| &*f.name == name).unwrap();
        function.unsupported.is_some()
    };
    // The crate is read. A macro that stays leaves out the function it is
    // in and no other.
    let program = cverif::rust::parse_text("unread.rs", &text).unwrap();
    for name in ["decorated", "undecided", "captures_local", "described"] {
        assert!(unsupported(&program, name), "{name}");
    }
    let empty = "pub fn other() {}";
    let destructor = "Drop for Guard { fn drop(&mut self) { unsafe { *self.0 = 7 } } }";
    let pasted = format!("pub fn other() {{ macro_rules! k {{ ($i:tt) => {{ $i {destructor} }}; }} k!(impl); }}");
    let held = format!("{{ impl {destructor} 1u32 }}");
    let invoke = "may add items to the crate";
    let attribute = "inside an item";
    for (old, new, why) in [
        // The macro of another crate, by its path, by an import of the
        // module or of the block: it could implement Drop for `Guard`.
        (empty, "pub fn other() { dep::attach_drop!(Guard); }", invoke),
        (
            empty,
            "use dep::attach_drop;\npub fn other() { attach_drop!(Guard); }",
            invoke,
        ),
        (
            empty,
            "pub fn other() { use dep::attach_drop as add; add!(Guard); }",
            invoke,
        ),
        (empty, "pub fn other() { use dep::*; attach_drop!(Guard); }", invoke),
        // Wherever a block or an expression stands.
        (empty, "pub const N: u32 = { dep::attach_drop!(Guard); 0 };", invoke),
        (empty, "pub static N: u32 = 1 + dep::count!(Guard);", invoke),
        (
            empty,
            "pub fn other() { let _a = [0u8; { dep::attach_drop!(Guard); 1 }]; }",
            invoke,
        ),
        (
            empty,
            "pub fn other(_a: [u8; { dep::attach_drop!(Guard); 1 }]) {}",
            "on line 23",
        ),
        (
            empty,
            "impl Guard { pub fn other() { dep::attach_drop!(Guard); } }",
            invoke,
        ),
        (
            empty,
            "pub trait Other { fn other() { dep::attach_drop!(Guard); } }",
            invoke,
        ),
        (empty, "pub enum Other { A = { dep::attach_drop!(Guard); 1 } }", invoke),
        // In the arguments of a macro that is read.
        (empty, "pub fn other() { assert!(dep::attached!(Guard)); }", invoke),
        (
            empty,
            "pub fn other() -> bool { matches!(1u32, dep::pattern!(Guard)) }",
            invoke,
        ),
        // A name the standard library has, where it is another macro.
        (empty, "use dep::assert;\npub fn other() { assert!(true); }", invoke),
        (
            empty,
            "pub fn other() { use dep::check as assert; assert!(true); }",
            invoke,
        ),
        (empty, "mod core {}\npub fn other() { core::assert!(true); }", invoke),
        (empty, "pub fn other() { mod core {} core::assert!(true); }", invoke),
        (empty, "mod alloc {}\npub fn other() { alloc::vec![1u8]; }", invoke),
        (
            empty,
            "extern crate dep as alloc;\npub fn other() { alloc::vec![1u8]; }",
            invoke,
        ),
        (empty, "use dep as alloc;\npub fn other() { alloc::vec![1u8]; }", invoke),
        (
            empty,
            "pub fn other() { extern crate dep as alloc; alloc::vec![1u8]; }",
            invoke,
        ),
        // Without std no outer scope has these names, and a glob of the
        // block could be what gives them.
        (empty, "pub fn other() { use dep::*; std::println!(\"x\"); }", invoke),
        (empty, "pub fn other() { use dep::*; println!(\"x\"); }", invoke),
        (empty, "pub fn other() { use dep::*; alloc::vec![1u8]; }", invoke),
        // A file that is not read, whose text is a block with its items.
        (empty, "pub fn other() -> u32 { include!(\"part.rs\") }", invoke),
        // An attribute or a derive of another crate rewrites what it
        // stands on, into anything.
        (
            empty,
            "pub fn other() { #[dep::attach(Guard)] struct Local; }",
            attribute,
        ),
        (
            empty,
            "pub fn other() { #[derive(dep::Attach)] struct Local; }",
            attribute,
        ),
        (empty, "pub fn other() { #[derive(Attach)] struct Local; }", attribute),
        (
            empty,
            "use dep::Attach as Clone;\npub fn other() { #[derive(Clone)] struct Local; }",
            attribute,
        ),
        (
            empty,
            "pub fn other() { use dep::Attach as Clone; #[derive(Clone)] struct Local; }",
            attribute,
        ),
        (
            empty,
            "pub fn other() { use dep::attach as derive; #[derive(Clone)] struct Local; }",
            attribute,
        ),
        (empty, "pub fn other() { #[dep::attach(Guard)] let _x = 1; }", attribute),
        (
            empty,
            "pub fn other() { #[cfg_attr(target_arch = \"arm\", dep::attach(Guard))] struct Local; }",
            attribute,
        ),
        (
            empty,
            "pub fn other() { mod rustfmt {} #[rustfmt::skip] struct Local; }",
            attribute,
        ),
        // A file module of a block, and a macro that a block exports to
        // the root of the crate.
        (
            empty,
            "pub fn other() { #[path = \"hidden.rs\"] mod hidden; }",
            attribute,
        ),
        (
            empty,
            "pub fn other() { #[macro_export] macro_rules! plus { () => { 1 } } }",
            attribute,
        ),
        // A macro of a block that is handed the keyword it has not got,
        // and a macro in hand that holds an impl and is not expanded.
        (empty, &*pasted, invoke),
        ("        1u32", &*held, invoke),
        ("kind!(gen)", "kind!(gen, dep::attach_drop!(Guard))", invoke),
        ("$v.wrapping_add(9)", "dep::attach_drop!($v)", invoke),
        ("stringify!($n)", "dep::attach_drop!($n)", invoke),
        ("log!(x);", "log!(x); dep::attach_drop!(Guard);", invoke),
        // An import under the name of `derive` or of `test` is the
        // attribute from there on.
        (
            "pub struct Pair {",
            "pub struct Pair<> {\n}\nuse dep::attach as derive;\n#[derive(Clone)]\npub struct Second {",
            "shadow the Rust attribute 'derive'",
        ),
        (
            empty,
            "use dep::test;\n#[test]\npub fn other() {}",
            "shadow the Rust attribute 'test'",
        ),
    ] {
        let result = read(old, new);
        assert!(
            result.as_ref().is_err_and(|e| e.contains(why)),
            "{new}: {:?}",
            result.err()
        );
    }
    // The same places with what is read, or with what adds nothing.
    for new in [
        "pub fn other() { use core::assert as check; check!(true); }",
        "pub fn other() { ::core::assert!(true); }",
        "pub fn other() { use dep::*; core::assert!(true); assert!(true); }",
        "pub fn other() { std::println!(\"x\"); println!(\"x\"); }",
        "pub fn other() { #[test] fn check() {} }",
        "extern crate alloc;\npub fn other() { alloc::vec![1u8]; }",
        "pub fn other() { #[rustfmt::skip] struct Local; }",
        "pub fn other() { #[cfg_attr(target_arch = \"arm\", inline)] fn local() {} }",
        "pub fn other() { #[derive(Clone, core::marker::Copy, ::core::fmt::Debug)] struct Local; }",
        "pub fn other() { macro_rules! plus { () => { 1 } } }",
        "pub fn other() -> usize { include_str!(\"part.rs\").len() }",
    ] {
        let result = read(empty, new);
        assert!(result.is_ok(), "{new}: {:?}", result.err());
    }
    if !target_ready() {
        return;
    }
    // rustc's own answer. With a dependency whose macro implements Drop for
    // the type it is given, the object stores through the guard that `held`
    // lets go: the crate without what the macro makes, which is the one
    // that was read here, is not the crate rustc compiled.
    let dir = scratch("unread-dependency");
    let library = dir.join("libdep.rlib");
    let built = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=rlib",
            "--crate-name=dep",
            "--target",
            TARGET,
        ])
        .arg(corpus("unread_dep.rs"))
        .arg("-o")
        .arg(&library)
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let main = dir.join("unread.rs");
    std::fs::write(
        &main,
        text.replace(empty, "pub fn other() { dep::attach_drop!(Guard); }"),
    )
    .unwrap();
    let external = format!("dep={}", library.display());
    let image = compile(&main, &dir, "2", &["--extern", &external]);
    let report = verify(&program, &image, &Default::default());
    assert!(matches!(status(&report, "held"), Status::Mismatch(_)));
    assert_eq!(status(&report, "standard"), &Status::Proved);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_macro_exported_from_a_block_is_the_macro_of_the_crate_root() {
    let dir = scratch("block-export");
    let (main, lib) = (dir.join("main.rs"), dir.join("helpers.rs"));
    let stream = [
        artifact(&lib, "helpers@1", "helpers", "lib"),
        artifact(&main, "firmware", "firmware", "lib"),
    ];
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"helpers","pkg":"helpers@1","dep_kinds":[{"kind":null}]}]},
        {"id":"helpers@1","deps":[]}
    ]}}"#;
    let library = "#![no_std]\n#[macro_export] macro_rules! add { ($v:expr) => { $v.wrapping_add(3) }; }";
    let check = |source: &str| cargo_status("block-export", &stream, graph, &[(&main, source), (&lib, library)]);
    let function = "#[unsafe(no_mangle)] pub extern \"C\" fn f(x: u32) -> u32 { add!(x) }";
    let local = "macro_rules! add { ($v:expr) => { $v.wrapping_add(4) }; }";
    let exported = "unexpanded Rust attribute 'macro_export' inside an item";
    for import in ["#[macro_use] extern crate helpers;", "use helpers::*;"] {
        // The macro of the dependency adds 3, as the code does.
        let plain = format!("#![no_std]\n{import} pub fn other() {{}} {function}");
        assert_eq!(check(&plain).unwrap(), Status::Proved, "{import}");
        // A macro of a block ends with its block, and `f` is outside.
        let scoped = plain.replace("{}", &format!("{{ {local} }}"));
        assert_eq!(check(&scoped).unwrap(), Status::Proved, "{import}");
        // Exported, it is a macro of the crate root, which rustc finds
        // for `f` before the one of the dependency.
        let root = plain.replace("{}", &format!("{{ #[macro_export] {local} }}"));
        let refused = check(&root).unwrap_err();
        assert!(refused.contains(exported), "{import}: {refused}");
    }
    // The same for a path to the root, and for a constant's block.
    for source in [
        format!(
            "pub fn other() {{ #[macro_export] {local} }} {}",
            function.replace("add!", "crate::add!")
        ),
        format!(
            "const _: () = {{ #[macro_export] {local} }}; {}",
            function.replace("add!", "crate::add!")
        ),
        format!("#[macro_use] extern crate helpers; const N: u32 = {{ #[macro_export] {local} 1 }}; {function}"),
    ] {
        let refused = check(&source).unwrap_err();
        assert!(refused.contains(exported), "{source}: {refused}");
    }
    // In the block that defines one, no other macro of the name is used.
    let inside = format!(
        "#[macro_use] extern crate helpers; {}",
        function.replace("add!", &format!("{local} add!"))
    );
    assert!(matches!(check(&inside), Ok(Status::Mismatch(_))));
    assert_eq!(
        check(&inside.replace("wrapping_add(4)", "wrapping_add(3)")).unwrap(),
        Status::Proved
    );
    if target_ready() {
        // rustc's own answer: with the macro exported from the block, `f`
        // adds 4. The crate read without it, where `f` uses the macro of
        // the dependency, is not the crate that was compiled.
        let rlib = dir.join("libhelpers.rlib");
        let built = Command::new("rustc")
            .args([
                "--edition=2024",
                "--crate-type=rlib",
                "--crate-name=helpers",
                "--target",
                TARGET,
            ])
            .arg(&lib)
            .arg("-o")
            .arg(&rlib)
            .output()
            .unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        let import = "#[macro_use] extern crate helpers;";
        let plain = format!("#![no_std]\n{import} pub fn other() {{}} {function}");
        let root = plain.replace("{}", &format!("{{ #[macro_export] {local} }}"));
        let external = format!("helpers={}", rlib.display());
        let mut opts = cverif::c::Options::default();
        opts.rust_targets =
            cverif::rust::project::parse_with_metadata(&stream.join("\n"), Some(graph), &opts.rust, Some("firmware"))
                .unwrap();
        let paths = opts.rust_targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
        std::fs::write(&main, &plain).unwrap();
        let program = cverif::c::parse_files(&paths, &opts).unwrap();
        let image = compile(&main, &dir, "2", &["--extern", &external]);
        assert_eq!(
            status(&verify(&program, &image, &Default::default()), "f"),
            &Status::Proved
        );
        std::fs::write(&main, &root).unwrap();
        let image = compile(&main, &dir, "2", &["--extern", &external]);
        let report = verify(&program, &image, &Default::default());
        assert!(matches!(status(&report, "f"), Status::Mismatch(_)));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_macro_reexported_through_a_dependency_of_a_dependency_is_known() {
    let dir = scratch("transitive-macro");
    let (main, near, middle, deep) = (
        dir.join("main.rs"),
        dir.join("near.rs"),
        dir.join("middle.rs"),
        dir.join("deep.rs"),
    );
    let stream = [
        artifact(&deep, "deep@1", "deep", "lib"),
        artifact(&middle, "middle@1", "middle", "lib"),
        artifact(&near, "near@1", "near", "lib"),
        artifact(&main, "firmware", "firmware", "lib"),
    ];
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"near","pkg":"near@1","dep_kinds":[{"kind":null}]}]},
        {"id":"near@1","deps":[{"name":"middle","pkg":"middle@1","dep_kinds":[{"kind":null}]}]},
        {"id":"middle@1","deps":[{"name":"deep","pkg":"deep@1","dep_kinds":[{"kind":null}]}]},
        {"id":"deep@1","deps":[]}
    ]}}"#;
    // The macro has the name of a standard one, which is what its name
    // would be taken for where the re-export is not followed.
    let adds = "#[macro_export] macro_rules! write { ($v:expr) => { $v.wrapping_add(3) }; }";
    let implements = "#[macro_export] macro_rules! write { ($t:ident) => {
        impl Drop for $t { fn drop(&mut self) { unsafe { *self.0 = 7 } } }
    }; }";
    let modules = [
        "pub mod prelude { MACRO pub use crate::write; }",
        "mod inner { pub mod prelude { MACRO pub use crate::write; } } pub use inner::prelude;",
        "mod inner { MACRO pub use crate::write; } pub mod prelude { pub use crate::inner::*; }",
    ];
    let value = "#[no_mangle] pub fn f(x: u32) -> u32 { write!(x) }";
    let guard = "pub struct Guard(*mut u32); pub fn other() { write!(Guard); }
        #[no_mangle] pub fn f(x: u32, p: *mut u32) -> u32 { let _guard = Guard(p); x.wrapping_add(3) }";
    for (middle_text, near_text) in [
        // No direct dependency of `near` has a macro of its own.
        (
            "pub use deep::prelude;",
            "mod m { pub use middle::prelude::*; } pub use m::write;",
        ),
        ("pub use deep::prelude;", "pub use middle::prelude::write;"),
        ("pub use deep::prelude;", "pub use middle::prelude::*;"),
        (
            "pub use deep::prelude;",
            "mod m { pub use middle::*; } pub use m::prelude::write;",
        ),
        ("pub extern crate deep;", "pub use middle::deep::prelude::write;"),
        ("pub extern crate deep;", "pub use middle::deep::write;"),
        ("pub use deep as inner;", "pub use middle::inner::write;"),
        (
            "pub mod again { pub use deep::prelude::*; }",
            "pub use middle::again::write;",
        ),
    ] {
        for module in modules {
            for import in ["#[macro_use] extern crate near;", "use near::write;", "use near::*;"] {
                let check = |deep_text: &str, body: &str| {
                    let sources = [
                        (&*main, &*format!("{import} {body}")),
                        (&*near, near_text),
                        (&*middle, middle_text),
                        (&*deep, &*module.replace("MACRO", deep_text)),
                    ];
                    cargo_status("transitive-macro", &stream, graph, &sources)
                };
                let case = format!("{middle_text} / {near_text} / {module} / {import}");
                // rustc expands the macro of `deep`, whose code this is.
                assert_eq!(check(adds, value).unwrap(), Status::Proved, "{case}");
                let other = adds.replace("wrapping_add(3)", "wrapping_add(4)");
                assert!(matches!(check(&other, value), Ok(Status::Mismatch(_))), "{case}");
                // The standard `write!` would add nothing to the crate.
                // This one gives `Guard` a destructor that `f` runs.
                let result = check(implements, guard);
                assert!(
                    result.as_ref().is_err_and(|e| e.contains("impl inside a block")),
                    "{case}: {result:?}"
                );
            }
        }
    }
    // An exported macro can use the same re-export in a direct call
    // through its own crate, without a use statement in the caller.
    let forward = r#"
        pub extern crate middle;
        #[macro_export] macro_rules! forward {
            ($v:ident) => { $crate::middle::deep::write!($v) };
        }
    "#;
    let indirect = |definition: &str, body: &str| {
        let caller = body.replace("write!", "near::forward!");
        let sources = [
            (&*main, caller.as_str()),
            (&*near, forward),
            (&*middle, "pub extern crate deep;"),
            (&*deep, definition),
        ];
        cargo_status("transitive-macro", &stream, graph, &sources)
    };
    assert_eq!(indirect(adds, value).unwrap(), Status::Proved);
    let other = adds.replace("wrapping_add(3)", "wrapping_add(6)");
    assert!(matches!(indirect(&other, value), Ok(Status::Mismatch(_))));
    assert!(indirect(implements, guard).is_err_and(|e| e.contains("impl inside a block")));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_module_that_an_unknown_condition_leaves_out_adds_nothing_to_the_crate() {
    proved_and_changed(
        "cfg-module",
        "cfg_module.rs",
        "held",
        "x.wrapping_add(1)",
        "x.wrapping_add(2)",
    );
    let text = text_of(corpus("cfg_module.rs"));
    let read = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        cverif::rust::parse_text("cfg_module.rs", &text.replace(old, new))
    };
    let destructor = "impl Drop for Guard { fn drop(&mut self) { unsafe { *self.0 = 7 } } }";
    let with_impl = format!("use super::*;\n    {destructor}");
    let module = "that an attribute leaves out";
    let invoke = "may add items to the crate";
    for (old, new, why) in [
        // An impl of the module holds for the crate, if the module does.
        ("use super::*;", &*with_impl, module),
        ("use super::*;", "use super::*;\n    impl Sample {}", module),
        // A file that is not read, of the module or inside it.
        (
            "mod checks {",
            "mod checks;\nmod other {",
            "file of the module 'checks' is not read",
        ),
        ("use super::*;", "use super::*;\n    mod inner;", module),
        // A macro that is not read, in a function or among the items.
        ("assert!(s.0 < 0x8000_0000);", "dep::attach_drop!(Guard);", invoke),
        ("use super::*;", "use super::*;\n    use dep::assert;", invoke),
        ("#[test]", "#[dep::attach(Guard)]", "unexpanded Rust attribute 'dep'"),
        (
            "#[derive(Clone, Copy)]",
            "#[derive(dep::Attach)]",
            "unexpanded Rust attribute 'derive'",
        ),
        ("use super::*;", "use dep::test;", "unexpanded Rust attribute 'test'"),
        (
            "use super::*;",
            "#[macro_export] macro_rules! plus { () => { 1 }; }",
            "exported macro 'plus' is in a module that an attribute leaves out",
        ),
    ] {
        let result = read(old, new);
        assert!(
            result.as_ref().is_err_and(|e| e.contains(why)),
            "{new}: {:?}",
            result.err()
        );
    }
    // A macro of the module itself is expanded there, as anywhere.
    let local = "use super::*;\n    macro_rules! assert { ($($t:tt)*) => { 1 }; }";
    let result = read("use super::*;", local);
    assert!(result.is_ok(), "{:?}", result.err());
    // A macro of the library by its path. The names of the crate have no
    // such module, and `core` is the library where nothing in the text of
    // the module declares the name.
    let asserted = "assert!(s.0 < 0x8000_0000);";
    for new in [
        "core::assert!(s.0 < 0x8000_0000);",
        "::core::assert!(s.0 < 0x8000_0000);",
        "core::debug_assert!(s.0 < 0x8000_0000);",
        "if s.0 == 0 { core::panic!(\"zero\") }",
    ] {
        let result = read(asserted, new);
        assert!(result.is_ok(), "{new}: {:?}", result.err());
    }
    // `std` is not there in every crate: a glob of the module, as its
    // `use super::*;` is, may be what gives the name. Without one it is
    // the library or nothing.
    let std = "std::assert!(s.0 < 0x8000_0000);";
    assert!(read(asserted, std).is_err_and(|e| e.contains(invoke)));
    let alone = text.replace("use super::*;", "").replace(asserted, std);
    let result = cverif::rust::parse_text("cfg_module.rs", &alone);
    assert!(result.is_ok(), "{:?}", result.err());
    // A `core` that the module declares or imports is not the library,
    // and neither is one that a path through the module itself names.
    let pathed = text.replace(asserted, "core::assert!(s.0 < 0x8000_0000);");
    for new in [
        "use super::*;\n    mod core {}",
        "use super::*;\n    use dep as core;",
        "use super::*;\n    use dep::core;",
        "use super::*;\n    extern crate dep as core;",
        "use super::*;\n    pub struct core;",
    ] {
        let result = cverif::rust::parse_text("cfg_module.rs", &pathed.replace("use super::*;", new));
        assert!(
            result.as_ref().is_err_and(|e| e.contains(invoke)),
            "{new}: {:?}",
            result.err()
        );
    }
    for new in [
        "self::core::assert!(s.0 < 0x8000_0000);",
        "super::checks::core::assert!(s.0 < 0x8000_0000);",
        "crate::checks::core::assert!(s.0 < 0x8000_0000);",
        "core::attach!(Guard);",
    ] {
        let result = read(asserted, new);
        assert!(
            result.as_ref().is_err_and(|e| e.contains(invoke)),
            "{new}: {:?}",
            result.err()
        );
    }
    // A macro of such a module is not one the rest of the crate can be
    // read with: under two modules of one name with opposite conditions,
    // which of the two rustc compiled is not known. A module that lets
    // its macro out by an import is refused, used or not.
    let one = "#[cfg(feature = \"a\")]\nmod imp { macro_rules! k { () => { 1u32 }; } pub(crate) use k; pub fn own() -> u32 { k!() } }";
    let two = one
        .replace("#[cfg(feature", "#[cfg(not(feature")
        .replace("\")]", "\"))]")
        .replace("1u32", "2u32");
    let pick = "#[unsafe(no_mangle)]\npub extern \"C\" fn pick() -> u32 { imp::k!() }";
    let imported = "use imp::k;\n#[unsafe(no_mangle)]\npub extern \"C\" fn pick() -> u32 { k!() }";
    let kept = one.replace(" pub(crate) use k;", "");
    assert!(cverif::rust::parse_text("cfg_module.rs", &format!("{text}\n{kept}")).is_ok());
    for source in [
        format!("{text}\n{one}"),
        format!("{text}\n{kept}\n{pick}"),
        format!("{text}\n{one}\n{pick}"),
        format!("{text}\n{one}\n{two}\n{pick}"),
        format!("{text}\n{one}\n{imported}"),
        format!("{text}\n{one}\n{two}\n{imported}"),
    ] {
        assert!(cverif::rust::parse_text("cfg_module.rs", &source).is_err(), "{source}");
    }
    // An attribute macro on the module rewrites it into anything.
    assert!(read("#[cfg(feature = \"checks\")]", "#[dep::when]").is_err());
    if !target_ready() {
        return;
    }
    // rustc's own answer: built with the feature, a destructor written in
    // the module runs in `held`. The crate read without the module is not
    // that crate, and without the feature it is not known which one it is.
    let program = cverif::rust::parse_text("cfg_module.rs", &text).unwrap();
    let dir = scratch("cfg-module-on");
    let main = dir.join("cfg_module.rs");
    std::fs::write(&main, text.replace("use super::*;", &with_impl)).unwrap();
    let image = compile(&main, &dir, "2", &["--cfg", "feature=\"checks\""]);
    let report = verify(&program, &image, &Default::default());
    assert!(matches!(status(&report, "held"), Status::Mismatch(_)));
    std::fs::remove_dir_all(dir).unwrap();
}

/// The corpus crate `cfg_file` in a directory of the test, where its files
/// can be changed and taken away.
fn cfg_file_crate(test: &str) -> PathBuf {
    let dir = scratch(test);
    for sub in ["sub", "outer", "elsewhere", "index"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    for file in [
        "lib.rs",
        "std_impls.rs",
        "sub.rs",
        "sub/deep.rs",
        "outer/inner.rs",
        "elsewhere/named.rs",
        "index/mod.rs",
    ] {
        std::fs::copy(corpus("cfg_file").join(file), dir.join(file)).unwrap();
    }
    dir
}

/// Whether rustc compiles the crate with these flags.
fn compiles(src: &Path, dir: &Path, flags: &[&str]) -> bool {
    Command::new("rustc")
        .args(["--edition=2024", "--crate-type=lib", "--emit=obj", "--target", TARGET])
        .args(flags)
        .arg(src)
        .arg("-o")
        .arg(dir.join("probe.o"))
        .output()
        .unwrap()
        .status
        .success()
}

#[test]
fn a_file_module_under_an_unknown_condition_is_read_where_it_adds_nothing() {
    let dir = cfg_file_crate("cfg-file");
    let root = dir.join("lib.rs");
    let read = || cverif::c::parse_files(std::slice::from_ref(&root), &Default::default());
    let unsupported = |program: &cverif::c::ast::Program| {
        let function = program.funcs.iter().find(|f| &*f.name == "held").unwrap();
        function.unsupported.clone()
    };
    // Every module under a condition adds nothing, or has no file.
    assert_eq!(unsupported(&read().unwrap()), None);
    let refused = |file: &str, text: &str| {
        let path = dir.join(file);
        let original = text_of(&path);
        std::fs::write(&path, text).unwrap();
        let result = read();
        std::fs::write(&path, original).unwrap();
        result.err().unwrap_or_else(|| panic!("{file}: {text} is read"))
    };
    let destructor = "impl Drop for crate::Guard { fn drop(&mut self) { unsafe { *self.0 = 7 } } }";
    let module = "in the module 'std_impls' that an attribute leaves out";
    // The refusal names the condition and the options that decide it.
    let remedy = "the condition #[cfg(feature = \"std\")] is not decided: --cfg 'feature=\"std\"' says that the \
                  build set it, and only the complete list of the build (--rust-cfg) says that it did not; \
                  --cargo-messages gives what a Cargo build set";
    for (text, why) in [
        // An impl of the file holds for the crate, if the module does.
        (destructor, "unsupported Rust impl on line 1"),
        ("pub struct Local;\nimpl Local {}", "unsupported Rust impl on line 2"),
        // A file of the file is not looked for.
        ("mod inner;", "unsupported Rust mod on line 1"),
        ("pub mod inner { mod deeper; }", "unsupported Rust mod on line 1"),
        // A macro or an attribute that is not read, and a macro that the
        // root of the crate would have.
        (
            "pub fn other() { dep::attach_drop!(Guard); }",
            "unexpanded Rust macro 'dep::attach_drop!' on line 1 may add items to the crate",
        ),
        (
            "#[dep::attach(Guard)]\npub fn other() {}",
            "unexpanded Rust attribute 'dep'",
        ),
        (
            "#[macro_export] macro_rules! plus { () => { 1 }; }",
            "the exported macro 'plus' is in a module that an attribute leaves out",
        ),
    ] {
        let message = refused("std_impls.rs", text);
        assert!(message.contains(why), "{text}: {message}");
        assert!(message.contains(remedy), "{text}: {message}");
        assert!(
            message.contains(module) || why.contains("exported"),
            "{text}: {message}"
        );
    }
    // A macro the module lets out by an import is not one the rest of
    // the crate can be read with.
    let leaked = "macro_rules! k { () => { 1u32 }; }\npub(crate) use k;";
    assert!(refused("std_impls.rs", leaked).contains("macro import 'std_impls::k'"));
    // A macro of the file is expanded there, and one the parent has in
    // scope where it declares the module is in scope in the file.
    for text in [
        "macro_rules! assert { ($($t:tt)*) => { 1 }; }\npub fn one() -> u32 { assert!(impl) }",
        "pub fn one() -> u32 { assert!(true); 1 }",
    ] {
        let path = dir.join("std_impls.rs");
        let original = change(&path, "use super::*;", text);
        let result = read();
        std::fs::write(&path, original).unwrap();
        assert!(result.is_ok(), "{text}: {:?}", result.err());
    }
    // With the condition given the module is read like any other, and a
    // module without a file is then missing.
    let with = |feature: &str| {
        let mut opts = cverif::c::Options::default();
        opts.rust.add_cfg(&format!("feature=\"{feature}\"")).unwrap();
        cverif::c::parse_files(std::slice::from_ref(&root), &opts)
    };
    let program = with("std").unwrap();
    assert!(program.funcs.iter().any(|f| f.name.ends_with("std_impls::double")));
    let missing = with("gone").err().unwrap();
    assert!(missing.contains("missing Rust module 'gone'"), "{missing}");
    // Both files of a module: rustc stops at the declaration too, and
    // which one is meant is not said.
    std::fs::create_dir_all(dir.join("std_impls")).unwrap();
    std::fs::write(dir.join("std_impls/mod.rs"), "").unwrap();
    let ambiguous = read().err().unwrap();
    assert!(ambiguous.contains("ambiguous Rust module 'std_impls'"), "{ambiguous}");
    std::fs::remove_dir_all(dir.join("std_impls")).unwrap();
    // A text without files has none to look for.
    let text = text_of(&root);
    let alone = cverif::rust::parse_text("lib.rs", &text).err().unwrap();
    assert!(
        alone.contains("the file of the module 'std_impls' is not read"),
        "{alone}"
    );
    if !target_ready() {
        std::fs::remove_dir_all(dir).unwrap();
        return;
    }
    let program = read().unwrap();
    for level in ["2", "s"] {
        let image = compile(&root, &dir, level, &[]);
        let report = verify(&program, &image, &Default::default());
        assert_eq!(status(&report, "held"), &Status::Proved, "opt-level={level}");
        let original = change(&dir.join("sub.rs"), "x.wrapping_mul(3)", "x.wrapping_mul(5)");
        let report = verify(&read().unwrap(), &image, &Default::default());
        std::fs::write(dir.join("sub.rs"), original).unwrap();
        assert!(
            matches!(status(&report, "held"), Status::Mismatch(_)),
            "opt-level={level}"
        );
    }
    // Where rustc looks for the file of each module is where it is read
    // from. With a destructor in that file and the condition true, rustc
    // compiles a crate in which `held` stores through its guard: not the
    // crate that was read above, which is why the file has to be found
    // and refused. Without the file rustc compiles no crate at all under
    // the condition, so the crate of these files is the one without the
    // module, and it is read.
    for (file, feature) in [
        ("std_impls.rs", "std"),
        ("sub/deep.rs", "deep"),
        ("outer/inner.rs", "inner"),
        ("elsewhere/named.rs", "named"),
        ("index/mod.rs", "index"),
    ] {
        let flag = format!("feature=\"{feature}\"");
        let path = dir.join(file);
        let original = text_of(&path);
        std::fs::write(&path, destructor).unwrap();
        let message = read().err().unwrap_or_else(|| panic!("{file} is not found"));
        assert!(message.contains("unsupported Rust impl on line 1"), "{file}: {message}");
        assert!(message.contains(&format!("--cfg '{flag}'")), "{file}: {message}");
        let image = compile(&root, &dir, "2", &["--cfg", &flag]);
        let report = verify(&program, &image, &Default::default());
        assert!(matches!(status(&report, "held"), Status::Mismatch(_)), "{file}");
        std::fs::remove_file(&path).unwrap();
        assert!(!compiles(&root, &dir, &["--cfg", &flag]), "{file}");
        assert_eq!(unsupported(&read().unwrap()), None, "{file}");
        let image = compile(&root, &dir, "2", &[]);
        let report = verify(&read().unwrap(), &image, &Default::default());
        assert_eq!(status(&report, "held"), &Status::Proved, "{file}");
        std::fs::write(&path, original).unwrap();
    }
    assert!(!compiles(&root, &dir, &["--cfg", "feature=\"gone\""]));
    std::fs::remove_dir_all(dir).unwrap();
}

/// What stops the reading of `text` as a crate of one file.
fn refusal(text: &str) -> String {
    cverif::rust::parse_text("lib.rs", text)
        .err()
        .unwrap_or_else(|| panic!("{text} is read"))
}

#[test]
fn a_refusal_for_an_unknown_condition_names_it_and_what_decides_it() {
    let guard = "pub struct Guard(pub *mut u32); macro_rules! m { () => {}; }";
    let decides = "the condition #[cfg(feature = \"std\")] is not decided: --cfg 'feature=\"std\"' says that the \
                   build set it, and only the complete list of the build (--rust-cfg) says that it did not; \
                   --cargo-messages gives what a Cargo build set";
    for (item, what) in [
        ("use core::fmt;", "unsupported attribute on use statement on line 1"),
        ("extern crate alloc;", "unsupported attribute on extern crate on line 1"),
        (
            "impl Drop for Guard { fn drop(&mut self) {} }",
            "unsupported Rust Drop implementation",
        ),
        ("macro_rules! k { () => {}; }", "unresolved attribute on macro 'k'"),
        ("m!();", "unsupported attributes on item macro 'm!'"),
        (
            "const _: () = { impl Guard {} };",
            "unsupported Rust impl inside a block on line 1",
        ),
        (
            "#[macro_use] mod inner { macro_rules! k { () => {}; } }",
            "unresolved attribute on Rust #[macro_use] module",
        ),
        (
            "mod inner { impl crate::Guard {} }",
            "unsupported Rust impl on line 1 in the module 'inner' that an attribute leaves out",
        ),
    ] {
        let message = refusal(&format!("{guard} #[cfg(feature = \"std\")] {item}"));
        assert!(message.contains(what), "{item}: {message}");
        assert!(message.ends_with(decides), "{item}: {message}");
    }
    // Each predicate that is open is named, and one that is decided for
    // every target read here is not. One that is not evaluated is said.
    for (condition, says) in [
        (
            "any(feature = \"a\", target_os = \"none\")",
            "is not decided: --cfg 'feature=\"a\"', --cfg 'target_os=\"none\"' say which of them the build set, and \
             only the complete list of the build (--rust-cfg) says which it did not; --cargo-messages gives what a \
             Cargo build set",
        ),
        (
            "all(feature = \"std\", target_pointer_width = \"32\")",
            "is not decided: --cfg 'feature=\"std\"' says that the build set it",
        ),
        (
            "not(debug_assertions)",
            "is not decided: --cfg 'debug_assertions' says that the build set it",
        ),
        (
            "docsrs",
            "the condition #[cfg(docsrs)] is not decided: --cfg 'docsrs' says that the build set it, and only the \
             complete list of the build (--rust-cfg) says that it did not",
        ),
        (
            "version(\"1.80\")",
            "the condition #[cfg(version(\"1.80\"))] is not decided: 'version(\"1.80\")' is not evaluated",
        ),
    ] {
        let message = refusal(&format!("{guard} #[cfg({condition})] use core::fmt;"));
        assert!(message.contains(&format!("#[cfg({condition})]")), "{message}");
        assert!(message.contains(says), "{condition}: {message}");
        // What a Cargo build records is offered only for what it records.
        assert_eq!(
            message.contains("--cargo-messages"),
            condition != "docsrs" && !condition.starts_with("version"),
            "{message}"
        );
    }
    // A `cfg_attr` under such a condition adds an attribute or none.
    let attribute = refusal(&format!(
        "{guard} #[cfg_attr(feature = \"std\", derive(Clone))] pub struct Other;"
    ));
    assert!(
        attribute.starts_with("lib.rs: unexpanded Rust attribute 'cfg_attr': "),
        "{attribute}"
    );
    assert!(
        attribute.contains("the condition #[cfg_attr(feature = \"std\", ...)] is not decided: --cfg 'feature=\"std\"'"),
        "{attribute}"
    );
    let file = refusal("#![cfg_attr(not(test), feature(never_type))] pub fn f() {}");
    assert!(file.contains("unsupported Rust file attribute 'cfg_attr': "), "{file}");
    assert!(
        file.contains("#[cfg_attr(not(test), ...)] is not decided: --cfg 'test' says"),
        "{file}"
    );
    // The options named do decide it: with each the crate is read, or
    // refused for what the item is and no longer for the condition.
    let dir = scratch("cfg-remedy");
    let path = dir.join("lib.rs");
    let with = |text: &str, flags: &[&str], complete: bool| {
        std::fs::write(&path, text).unwrap();
        let mut opts = cverif::c::Options::default();
        for flag in flags {
            opts.rust.add_cfg(flag).unwrap();
        }
        opts.rust.complete = complete;
        cverif::c::parse_files(std::slice::from_ref(&path), &opts).map(|_| ())
    };
    let import = format!("{guard} #[cfg(feature = \"std\")] use core::fmt; pub fn f() {{}}");
    assert!(with(&import, &[], false).is_err());
    assert_eq!(with(&import, &["feature=\"std\""], false), Ok(()));
    assert_eq!(with(&import, &[], true), Ok(()));
    let destructor = format!("{guard} #[cfg(feature = \"std\")] impl Guard {{}} pub fn f() {{}}");
    assert_eq!(with(&destructor, &["feature=\"std\""], false), Ok(()));
    assert_eq!(with(&destructor, &[], true), Ok(()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_cfg_attr_under_an_unknown_condition_is_read_where_nothing_is_read_from_its_attributes() {
    // The item is the same to the reader with and without each of these.
    for text in [
        "#[cfg_attr(docsrs, doc(cfg(feature = \"std\")))] pub fn f() {}",
        "#[cfg_attr(feature = \"fast\", inline(always))] pub fn f() {}",
        "#[cfg_attr(not(feature = \"std\"), allow(dead_code), must_use, cold, deprecated)] pub fn f() -> u32 { 1 }",
        "#[cfg_attr(docsrs, cfg_attr(feature = \"std\", doc = \"with std\"))] pub fn f() {}",
        "#![cfg_attr(not(feature = \"std\"), no_std)] #![cfg_attr(docsrs, deny(missing_docs))] pub fn f() {}",
        "#[cfg_attr(docsrs, doc(hidden),)] pub struct Hidden(pub u32);",
    ] {
        let result = cverif::rust::parse_text("lib.rs", text);
        assert!(result.is_ok(), "{text}: {:?}", result.err());
    }
    // One that could add anything else is not: a derive or an attribute
    // macro writes items, a representation changes the layout, an export
    // gives a symbol, and a `no_std` is read only at the head of a file.
    for text in [
        "#[cfg_attr(feature = \"std\", derive(Clone))] pub struct S(pub u32);",
        "#[cfg_attr(feature = \"std\", repr(C))] pub struct S(pub u32);",
        "#[cfg_attr(feature = \"std\", no_mangle)] pub fn f() {}",
        "#[cfg_attr(feature = \"std\", dep::attach)] pub fn f() {}",
        "#[cfg_attr(feature = \"std\", attach)] pub fn f() {}",
        "#[cfg_attr(feature = \"std\", doc(hidden), attach)] pub fn f() {}",
        "#[cfg_attr(feature = \"std\", allow::this)] pub fn f() {}",
        "#[cfg_attr(feature = \"std\", doc = include_str!(\"x\"))] pub fn f() {}",
        "#[cfg_attr(docsrs, cfg_attr(feature = \"std\", derive(Clone)))] pub struct S(pub u32);",
        "#[cfg_attr(feature = \"std\", no_std)] pub fn f() {}",
        "#[cfg_attr(feature = \"std\", path = \"other.rs\")] mod m;",
        "#![cfg_attr(feature = \"std\", feature(never_type))] pub fn f() {}",
        "#[cfg_attr(feature = \"std\")] pub fn f() {}",
    ] {
        assert!(refusal(text).contains("attribute 'cfg_attr'"), "{text}");
    }
    if !target_ready() {
        return;
    }
    // Both crates that rustc can compile of such a text are the one read.
    let dir = scratch("cfg-attr");
    let path = dir.join("lib.rs");
    let text = "#![cfg_attr(not(feature = \"std\"), no_std)]\n\
                #[cfg_attr(feature = \"fast\", inline(always))]\n\
                #[cfg_attr(docsrs, doc(hidden))]\n\
                fn step(x: u32) -> u32 { x.wrapping_mul(3) }\n\
                #[unsafe(no_mangle)]\n\
                pub extern \"C\" fn f(x: u32) -> u32 { step(x).wrapping_add(1) }\n";
    std::fs::write(&path, text).unwrap();
    let program = cverif::c::parse_files(std::slice::from_ref(&path), &Default::default()).unwrap();
    let changed = cverif::rust::parse_text("lib.rs", &text.replace("wrapping_mul(3)", "wrapping_mul(5)")).unwrap();
    for flags in [&[][..], &["--cfg", "feature=\"fast\""], &["--cfg", "docsrs"]] {
        let image = compile(&path, &dir, "2", flags);
        let report = verify(&program, &image, &Default::default());
        assert_eq!(status(&report, "f"), &Status::Proved, "{flags:?}");
        let report = verify(&changed, &image, &Default::default());
        assert!(matches!(status(&report, "f"), Status::Mismatch(_)), "{flags:?}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_refusal_for_a_macro_says_where_the_macro_is_from() {
    let guard = "pub struct Guard(pub *mut u32);";
    let not_given = "the source of the crate 'dep' is not given: a macro_rules! macro of a dependency is read with \
                     the messages of the Cargo build (--cargo-messages, --cargo-metadata)";
    // Alone, the crate a path starts in is one whose source is not given.
    for (text, name) in [
        ("pub fn f() { dep::attach!(Guard); }", "dep::attach!"),
        ("use dep::attach; pub fn f() { attach!(Guard); }", "attach!"),
        ("use dep::attach as fasten; pub fn f() { fasten!(Guard); }", "fasten!"),
        (
            "use dep as other; pub fn f() { other::attach!(Guard); }",
            "other::attach!",
        ),
        ("dep::attach!(Guard);", "dep::attach!"),
        ("pub struct Sized([u8; dep::size!()]);", "dep::size!"),
    ] {
        let message = refusal(&format!("{guard} {text}"));
        let what = format!("unexpanded Rust macro '{name}' on line 1 may add items to the crate: {not_given}");
        assert!(message.ends_with(&what), "{text}: {message}");
    }
    // Of a bare name that nothing imports, nothing is known.
    let bare = refusal(&format!("{guard} pub fn f() {{ attach!(Guard); }}"));
    assert!(
        bare.ends_with("unexpanded Rust macro 'attach!' on line 1 may add items to the crate"),
        "{bare}"
    );
    // A standard macro that is not one of those known, and a macro of the
    // crate whose definition could write an item.
    let standard = refusal(&format!("{guard} pub fn f() {{ core::unknown!(Guard); }}"));
    assert!(
        standard.ends_with("it is not known to be a macro of the library 'core' that adds no item"),
        "{standard}"
    );
    let local = refusal(&format!(
        "{guard} macro_rules! kind {{ ($t:ty) => {{ impl Marker for $t {{}} }}; ($($t:tt)*) => {{ 2u32 }}; }} \
         pub fn f() -> u32 {{ kind!(gen) }}"
    ));
    assert!(
        local.contains("unexpanded Rust macro 'kind!' on line 1 may add items to the crate: its expansion is not read"),
        "{local}"
    );
    // With the messages of a Cargo build the crate is known: one of
    // procedural macros, one that was read, or one that could not be.
    let dir = scratch("macro-origin");
    let (main, lib, pm, bad) = (
        dir.join("main.rs"),
        dir.join("dep.rs"),
        dir.join("pm.rs"),
        dir.join("bad.rs"),
    );
    let firmware = artifact(&main, "firmware", "firmware", "lib");
    let stream = [
        artifact(&pm, "pm@1", "pm", "proc-macro"),
        artifact(&lib, "dep@1", "dep", "lib"),
        firmware.clone(),
    ];
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[
            {"name":"pm","pkg":"pm@1","dep_kinds":[{"kind":null}]},
            {"name":"dep","pkg":"dep@1","dep_kinds":[{"kind":null}]}]},
        {"id":"pm@1","deps":[]},
        {"id":"dep@1","deps":[]}
    ]}}"#;
    let library = "#[macro_export] macro_rules! add { ($v:expr) => { $v.wrapping_add(3) }; }";
    let check = |source: &str| {
        let sources = [(&*main, source), (&*lib, library), (&*pm, "")];
        cargo_status("macro-origin", &stream, graph, &sources)
    };
    let function = "#[no_mangle] pub fn f(x: u32) -> u32 { x.wrapping_add(3) }";
    let procedural = "the build has the procedural macro crate 'pm', and a procedural macro cannot be read";
    for (text, what) in [
        (
            "pub fn g() { pm::make!(Guard); }",
            "unexpanded Rust macro 'pm::make!' on line 1 may add items to the crate",
        ),
        (
            "use pm::make as build; pub fn g() { build!(Guard); }",
            "unexpanded Rust macro 'build!' on line 1 may add items to the crate",
        ),
        ("pm::make!(Guard);", "unsupported Rust item macro 'pm::make!'"),
        ("#[pm::attach] pub fn g() {}", "unsupported attribute path 'pm::...'"),
        (
            "#[derive(pm::Thing)] pub struct Other;",
            "unexpanded Rust derive 'pm::Thing'",
        ),
        (
            "#[derive(Clone, ::pm::Thing)] pub struct Other;",
            "unexpanded Rust derive '::pm::Thing'",
        ),
        (
            "#[derive(::pm::Clone)] pub struct Other;",
            "unexpanded Rust derive '::pm::Clone'",
        ),
        (
            "pub fn g() { #[pm::attach] fn inner() {} }",
            "unexpanded Rust attribute 'pm' inside an item on line 1",
        ),
    ] {
        let message = check(&format!("{function} {text}")).unwrap_err();
        assert!(message.ends_with(&format!("{what}: {procedural}")), "{text}: {message}");
    }
    // With a known edition, the expansion belongs to the consuming
    // crate, including for derives imported by name or re-exported.
    let with_edition = stream
        .each_ref()
        .map(|s| s.replace(r#""kind":["#, r#""edition":"2021","kind":["#));
    for usage in [
        "pm::make!(Guard);",
        "#[pm::attach] pub fn g() {}",
        "#[derive(pm::Thing)] pub struct Other;",
        "#[derive(Thing)] pub struct Other;",
        "#[derive(::dep::Thing)] pub struct Other;",
    ] {
        let source = format!("{function} {usage}");
        let sources = [(&*main, source.as_str()), (&*lib, library), (&*pm, "")];
        let message = cargo_status("macro-origin", &with_edition, graph, &sources).unwrap_err();
        assert!(
            message.contains("matching expansion of 'firmware' with --rust-expanded"),
            "{usage}: {message}"
        );
    }
    let missing = check(&format!("{function} pub fn g() {{ dep::missing!(Guard); }}")).unwrap_err();
    assert!(
        missing.ends_with(
            "the crate 'dep' was read and has no macro_rules! macro under this path, and a procedural macro that it \
             re-exports there could not be read"
        ),
        "{missing}"
    );
    // A dependency whose own reading stopped.
    let unread = "#![feature(never_type)] #[macro_export] macro_rules! add { ($v:expr) => { $v }; }";
    let with_unread = [artifact(&bad, "bad@1", "bad", "lib"), firmware.clone()];
    let unread_graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"bad","pkg":"bad@1","dep_kinds":[{"kind":null}]}]},
        {"id":"bad@1","deps":[]}
    ]}}"#;
    let source = format!("{function} pub fn g() {{ bad::add!(1); }}");
    std::fs::write(&main, &source).unwrap();
    std::fs::write(&bad, unread).unwrap();
    let mut opts = cverif::c::Options::default();
    opts.rust_targets = cverif::rust::project::parse_with_metadata(
        &with_unread.join("\n"),
        Some(unread_graph),
        &opts.rust,
        Some("firmware"),
    )
    .unwrap();
    let skipped = cverif::c::parse_files(std::slice::from_ref(&main), &opts)
        .err()
        .unwrap();
    assert!(
        skipped.ends_with("the crate 'bad' could not be read: see the message for it"),
        "{skipped}"
    );
    let absent = check(&format!("{function} pub fn g() {{ other::add!(1); }}")).unwrap_err();
    assert!(
        absent.ends_with("the Cargo build has no dependency named 'other'"),
        "{absent}"
    );
    // A macro of a crate that was read is expanded as before.
    assert_eq!(
        check("#[no_mangle] pub fn f(x: u32) -> u32 { dep::add!(x) }").unwrap(),
        Status::Proved
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_macro_that_stays_may_write_built_in_attributes() {
    proved_and_changed(
        "unread-attr",
        "unread_attr.rs",
        "held",
        "x.wrapping_add(1)",
        "x.wrapping_add(2)",
    );
    let text = text_of(corpus("unread_attr.rs"));
    let read = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        cverif::rust::parse_text("unread_attr.rs", &text.replace(old, new))
    };
    // The function that holds the macro is not read. The rest is.
    let program = read("2u32", "2u32").unwrap();
    let function = |name: &str| program.funcs.iter().find(|f| &*f.name == name).unwrap();
    assert!(function("undecided").unsupported.is_some());
    assert!(function("held").unsupported.is_none());
    // An attribute whose name a captured token gives, or goes on after,
    // could be any macro. So could one under a path, and what a
    // `cfg_attr` adds. A `#` apart from its bracket could stand before
    // another, and one of the arguments could be put anywhere.
    for (old, new) in [
        ("#[inline(always)]", "#[$t]"),
        ("#[inline(always)]", "#[inline $t]"),
        ("#[inline(always)]", "#[inline::always]"),
        ("#[inline(always)]", "#[dep::attach]"),
        ("#[inline(always)]", "#[attach]"),
        ("#[inline(always)]", "#[derive(Clone)]"),
        ("#[inline(always)]", "#[cfg_attr(all(), attach)]"),
        ("#[inline(always)]", "#[unsafe(no_mangle)]"),
        ("#[inline(always)]", "#![allow(unused)]"),
        ("#[cold]", "$(#)* [cold]"),
        ("#[cold]", "# $t"),
        ("#[must_use]", "#[must_use] #"),
        ("kind!(gen)", "kind!(gen, #[inline])"),
        ("kind!(gen)", "kind!(gen, #)"),
    ] {
        let refused = read(old, new).err().unwrap_or_else(|| panic!("{new} is read"));
        assert!(
            refused.contains("unexpanded Rust macro 'kind!' on line 44 may add items to the crate"),
            "{new}: {refused}"
        );
    }
}

#[test]
fn a_destructor_of_a_type_that_is_not_modelled_stops_no_other_function() {
    let text = text_of(corpus("drop_unmodelled.rs"));
    let read = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1, "{old}");
        cverif::rust::parse_text("drop_unmodelled.rs", &text.replace(old, new))
    };
    let holders = ["counted", "in_place", "through", "inferred", "discards", "dropped"];
    // No function that lets a `Counter` go is read: each names the type,
    // or calls a function that does.
    let program = read("wrapping_add(7)", "wrapping_add(7)").unwrap();
    let unsupported = |name: &str| {
        let function = program.funcs.iter().find(|f| &*f.name == name).unwrap();
        function.unsupported.is_some()
    };
    for name in holders {
        assert!(unsupported(name), "{name}");
    }
    assert!(!unsupported("held") && !unsupported("plain"));
    // A destructor that could be that of a type which is modelled stops
    // the crate as before: for an alias, and for a name that a condition
    // may give to another type.
    let alias = read(
        "impl Drop for Counter {",
        "type Alias = Counter;\nimpl Drop for Alias {",
    );
    assert!(alias.err().unwrap().contains("unsupported Rust type 'Alias'"));
    let either = read(
        "pub struct Counter {",
        "pub struct Second(pub *mut u32);\n#[cfg(not(feature = \"cell\"))]\npub type Other = Second;\n\
         impl Drop for Other { fn drop(&mut self) {} }\n#[cfg(feature = \"cell\")]\npub struct Other(Cell<u32>);\n\
         pub struct Counter {",
    );
    assert!(either.is_err());
    // An impl under a condition for a type that is modelled is still one
    // that may or may not hold.
    let conditional = read(
        "impl Drop for Guard {",
        "#[cfg(feature = \"guard\")]\nimpl Drop for Guard {",
    );
    assert!(
        conditional
            .err()
            .unwrap()
            .contains("unsupported Rust Drop implementation")
    );
    if !target_ready() {
        return;
    }
    proved_and_each_changed(
        "drop-unmodelled",
        "drop_unmodelled.rs",
        &["held", "plain"],
        &[
            ("held", "*self.0 = 5", "*self.0 = 6"),
            ("plain", "x.wrapping_mul(3)", "x.wrapping_mul(5)"),
        ],
    );
    // The destructor that is not read is in the code of the functions
    // that are not read. With another one in the source, none of them is
    // proved against the object of this one.
    let dir = scratch("drop-unmodelled-holders");
    let other = read("wrapping_add(7)", "wrapping_add(8)").unwrap();
    for level in ["2", "s"] {
        let image = compile(&corpus("drop_unmodelled.rs"), &dir, level, &[]);
        let report = verify(&other, &image, &Default::default());
        for name in holders {
            let proved = (report.funcs.iter()).any(|f| f.name == name && f.status == Status::Proved);
            assert!(!proved, "{name} at opt-level={level}");
        }
        assert_eq!(status(&report, "held"), &Status::Proved, "opt-level={level}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// An object of a crate compiled in the edition of that year.
fn compile_edition(src: &Path, out: &Path, year: &str, flags: &[&str]) -> Image {
    let result = Command::new("rustc")
        .arg(format!("--edition={year}"))
        .args([
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            TARGET,
            "-C",
            "opt-level=2",
        ])
        .args(flags)
        .arg(src)
        .arg("-o")
        .arg(out)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    Image::from_elf(&std::fs::read(out).unwrap()).unwrap()
}

#[test]
fn the_edition_of_a_crate_says_where_the_path_of_an_import_starts() {
    let unknown = "and the edition is not known: give --edition, or the messages of the Cargo build";
    // A path without `::`, in a module that has the first name and under
    // a root that has it too: the two readings differ.
    let paths = corpus("edition/paths.rs");
    let text = text_of(&paths);
    let both = refusal(&text);
    let what = "the import 'unit' in the module 'inner' starts at the crate root in Rust 2015 and in the module from \
                Rust 2018 on";
    assert!(both.ends_with(&format!("{what}, {unknown}")), "{both}");
    // `::name` where the root has a `name` of its own.
    let rooted = refusal("mod shape { pub const SIDES: u32 = 3; } use ::shape::SIDES; pub fn f() -> u32 { SIDES }");
    let what = "'::shape' is the 'shape' of the crate root in Rust 2015 and the crate 'shape' from Rust 2018 on";
    assert!(rooted.ends_with(&format!("{what}, {unknown}")), "{rooted}");
    // The same where a glob gives the root the name.
    for text in [
        "mod all { pub mod shape { pub const SIDES: u32 = 3; } } use all::*; use ::shape::SIDES; \
         pub fn f() -> u32 { SIDES }",
        "mod all { pub mod unit { pub const SIZE: u32 = 2; } } pub use all::*; \
         pub mod inner { pub mod unit { pub const SIZE: u32 = 3; } use unit::SIZE; pub fn f() -> u32 { SIZE } }",
    ] {
        assert!(refusal(text).ends_with(unknown), "{text}");
    }
    // Without the edition, what reads the same in each is read: a name
    // the root does not have, which Rust 2015 compiles no crate with, a
    // name of the module that is the one of the root, and the library.
    for text in [
        "pub mod inner { pub mod unit { pub const SIZE: u32 = 3; } use unit::SIZE; pub fn f() -> u32 { SIZE } }",
        "pub mod unit { pub const SIZE: u32 = 2; } \
         pub mod inner { use crate::unit; use unit::SIZE; pub fn f() -> u32 { SIZE } }",
        "pub mod unit { pub const SIZE: u32 = 2; } \
         pub mod inner { use super::*; use unit::SIZE; pub fn f() -> u32 { SIZE } }",
        "pub mod unit { pub const SIZE: u32 = 2; } use unit::SIZE; pub fn f() -> u32 { SIZE }",
        "use ::core::mem::size_of; pub fn f() -> usize { size_of::<u32>() }",
        "pub mod inner { use core::mem::size_of; pub fn f() -> usize { size_of::<u32>() } }",
    ] {
        let result = cverif::rust::parse_text("lib.rs", text);
        assert!(result.is_ok(), "{text}: {:?}", result.err());
    }
    // A name of the crate before the library, a group at the root, and a
    // rooted import in a block.
    assert!(refusal("mod core { pub const N: u32 = 1; } use ::core::N; pub fn f() -> u32 { N }").contains("'::core'"));
    assert!(refusal("use ::{core::mem::size_of}; pub fn f() {}").contains("unsupported Rust import '::{'"));
    let block = cverif::rust::parse_text(
        "lib.rs",
        "pub fn f() -> usize { use ::core::mem::size_of; size_of::<u32>() }",
    );
    assert!(block.unwrap().funcs[0].unsupported.is_some());
    // Only the editions that exist are a build fact.
    let mut opts = cverif::c::Options::default();
    assert!(opts.rust.set_edition("2027").is_err());
    assert!(opts.rust.set_edition("2021").is_ok());
    if !target_ready() {
        return;
    }
    let dir = scratch("edition");
    // Each object agrees with the reading of its own edition and with no
    // other: in Rust 2015 `size` adds the `SIZE` of the root.
    let read = |year: &str| {
        let mut opts = cverif::c::Options::default();
        opts.rust.set_edition(year).unwrap();
        cverif::c::parse_files(std::slice::from_ref(&paths), &opts).unwrap()
    };
    for (compiled, object) in [("2015", "old.o"), ("2018", "new.o"), ("2024", "newest.o")] {
        let image = compile_edition(&paths, &dir.join(object), compiled, &[]);
        for year in ["2015", "2018", "2021", "2024"] {
            let report = verify(&read(year), &image, &Default::default());
            let same = (year == "2015") == (compiled == "2015");
            assert_eq!(
                status(&report, "size") == &Status::Proved,
                same,
                "{year} against {compiled}"
            );
            assert!(
                same || matches!(status(&report, "size"), Status::Mismatch(_)),
                "{year} against {compiled}"
            );
        }
    }
    // A build of two crates: `::shape` is the dependency, or the module.
    let (root, library) = (corpus("edition/main/lib.rs"), corpus("edition/shape.rs"));
    let rlib = dir.join("libshape.rlib");
    let built = Command::new("rustc")
        .args([
            "--edition=2021",
            "--crate-type=rlib",
            "--target",
            TARGET,
            "-C",
            "opt-level=2",
        ])
        .arg(&library)
        .arg("-o")
        .arg(&rlib)
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"shape","pkg":"shape@1","dep_kinds":[{"kind":null}]}]},
        {"id":"shape@1","deps":[]}
    ]}}"#;
    let messages = |edition: Option<&str>| {
        let with = |line: String| match edition {
            Some(year) => line.replace(r#""kind":["lib"]"#, &format!(r#""kind":["lib"],"edition":"{year}""#)),
            None => line,
        };
        [
            artifact(&library, "shape@1", "shape", "lib"),
            with(artifact(&root, "firmware", "firmware", "lib")),
        ]
        .join("\n")
    };
    let read = |edition: Option<&str>| {
        let mut opts = cverif::c::Options::default();
        opts.rust_targets =
            cverif::rust::project::parse_with_metadata(&messages(edition), Some(graph), &opts.rust, Some("firmware"))?;
        let paths = opts.rust_targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
        cverif::c::parse_files(&paths, &opts)
    };
    let untold = read(None).err().unwrap();
    assert!(
        untold.contains("'::shape' is the 'shape' of the crate root in Rust 2015"),
        "{untold}"
    );
    assert!(read(Some("2027")).is_err());
    let flag = format!("shape={}", rlib.display());
    for (compiled, object) in [("2015", "old-main.o"), ("2021", "new-main.o")] {
        let image = compile_edition(&root, &dir.join(object), compiled, &["--extern", &flag]);
        for year in ["2015", "2018", "2021", "2024"] {
            let report = verify(&read(Some(year)).unwrap(), &image, &Default::default());
            let same = (year == "2015") == (compiled == "2015");
            for function in ["sides", "inner"] {
                let proved = status(&report, function) == &Status::Proved;
                assert_eq!(proved, same, "{function}: {year} against {compiled}");
                let differs = matches!(status(&report, function), Status::Mismatch(_));
                assert!(same || differs, "{function}: {year} against {compiled}");
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_glob_gives_what_a_dependency_declares_and_no_name_hides_another_kind() {
    // A name of the module stands before the one a glob gives where the
    // two are of one kind, or where it is a named import of that item.
    for text in [
        "mod a { pub fn pick() -> u32 { 1 } } use a::*; fn pick() -> u32 { 2 } pub fn f() -> u32 { pick() }",
        "mod a { pub fn pick() -> u32 { 1 } } mod b { pub fn pick() -> u32 { 2 } } use a::*; use b::pick; \
         pub fn f() -> u32 { pick() }",
        "mod a { pub fn pick() -> u32 { 1 } } use a::*; use a::pick; pub fn f() -> u32 { pick() }",
        "mod a { pub trait Size {} } use a::*; struct Size { n: u32 } pub fn f() -> u32 { 1 }",
        "mod a { pub trait Size {} pub fn Size() -> u32 { 1 } } use a::*; struct Size(u32); pub fn f() -> u32 { 1 }",
        "mod a { pub const N: u32 = 1; } use a::*; static N: u32 = 2; pub fn f() -> u32 { N }",
    ] {
        let result = cverif::rust::parse_text("lib.rs", text);
        assert!(result.is_ok(), "{text}: {:?}", result.err());
    }
    // One of another kind hides nothing of the other: both are in scope
    // under one name. With a name that means something by itself, the
    // crate is not read.
    for text in [
        "mod a { pub struct Drop {} } use a::*; const Drop: u32 = 1; pub fn f() -> u32 { Drop }",
        "mod a { pub trait Drop { fn drop(&mut self); } } mod b { pub const Drop: u32 = 1; } use a::*; \
         use b::Drop; pub fn f() -> u32 { Drop }",
        "mod a { pub fn Some(x: u32) -> u32 { x } } use a::*; struct Some { n: u32 } pub fn f() -> u32 { 1 }",
        "mod a { pub use core::mem::drop; } use a::*; struct drop { n: u32 } pub fn f() -> u32 { 1 }",
    ] {
        let why = refusal(text);
        assert!(why.contains("and the two may be of different kinds"), "{text}: {why}");
    }
    let why = refusal(
        "mod names { pub trait Clone {} } pub mod inner { use crate::names::*; const Clone: u32 = 9; \
         pub fn f() -> u32 { Clone } }",
    );
    let what = "the glob import 'crate::names::*' gives a 'Clone' beside the 'Clone' of the module 'crate::inner'";
    assert!(why.contains(what), "{why}");
    // With any other name the crate is read, and the name is the item of
    // the module: a module beside a function of its name, as in
    // `mod pick; pub use pick::*;`, and a constant beside a trait.
    for text in [
        "mod pick { pub fn pick() -> u32 { 1 } pub fn other() -> u32 { 2 } } pub use pick::*; \
         pub fn f() -> u32 { other() }",
        "mod a { pub trait Size { fn len(&self) -> usize; } } use a::*; const Size: u32 = 9; pub fn f() -> u32 { Size }",
        "mod a { pub fn Wrap(x: u32) -> u32 { x } } use a::*; struct Wrap { n: u32 } pub fn f() -> u32 { 1 }",
        "mod a { pub use core::mem::swap; } use a::*; fn swap() {} pub fn f() -> u32 { 1 }",
    ] {
        let result = cverif::rust::parse_text("lib.rs", text);
        assert!(result.is_ok(), "{text}: {:?}", result.err());
    }
    if !target_ready() {
        return;
    }
    let dir = scratch("glob-kinds");
    let library = corpus("glob_kinds/measures.rs");
    let rlib = dir.join("libmeasures.rlib");
    let built = Command::new("rustc")
        .args([
            "--edition=2021",
            "--crate-type=rlib",
            "--target",
            TARGET,
            "-C",
            "opt-level=2",
        ])
        .arg(&library)
        .arg("-o")
        .arg(&rlib)
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"measures","pkg":"measures@1","dep_kinds":[{"kind":null}]}]},
        {"id":"measures@1","deps":[]}
    ]}}"#;
    let read = |root: &Path| {
        let messages = [
            artifact(&library, "measures@1", "measures", "lib"),
            artifact(root, "firmware", "firmware", "lib"),
        ]
        .join("\n");
        let mut opts = cverif::c::Options::default();
        opts.rust_targets =
            cverif::rust::project::parse_with_metadata(&messages, Some(graph), &opts.rust, Some("firmware"))?;
        let paths = opts.rust_targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
        cverif::c::parse_files(&paths, &opts)
    };
    let flag = format!("measures={}", rlib.display());
    let unsupported = |report: &Report, name: &str, what: &str| match status(report, name) {
        Status::Unsupported(why) => assert!(why.contains(what), "{name}: {why}"),
        other => panic!("{name}: {other:?}"),
    };
    // The glob over the root of the dependency, which has a trait, a
    // record and a constant of the record: the crate is read. The trait
    // gives arrays another `len`, so a call that it could take is not
    // read in the module of the glob, and is read in another.
    let root = corpus("glob_kinds/glob.rs");
    let image = compile_edition(&root, &dir.join("glob.o"), "2021", &["--extern", &flag]);
    let report = verify(&read(&root).unwrap(), &image, &Default::default());
    assert_eq!(status(&report, "sides"), &Status::Proved);
    assert_eq!(status(&report, "plain"), &Status::Proved);
    unsupported(&report, "count", "possible trait method 'len'");
    unsupported(&report, "scale", "METRE");
    // A constant of the dependency that differs is a difference.
    let changed = dir.join("changed.rs");
    let text = text_of(&root).replace("wrapping_add(SIDES)", "wrapping_add(SIDES + 1)");
    std::fs::write(&changed, text).unwrap();
    let report = verify(&read(&changed).unwrap(), &image, &Default::default());
    assert!(matches!(status(&report, "sides"), Status::Mismatch(_)));
    // The prelude of the dependency, taken by one module from another.
    let root = corpus("glob_kinds/prelude.rs");
    let image = compile_edition(&root, &dir.join("prelude.o"), "2021", &["--extern", &flag]);
    let report = verify(&read(&root).unwrap(), &image, &Default::default());
    unsupported(&report, "count", "possible trait method 'len'");
    assert_eq!(status(&report, "plain"), &Status::Proved);
    // The trait under a name that the root has as a constant: rustc
    // calls its method. The constant is read, and the call is not: the
    // module may have a trait in scope.
    let root = corpus("glob_kinds/hidden.rs");
    let image = compile_edition(&root, &dir.join("hidden.o"), "2021", &["--extern", &flag]);
    let report = verify(&read(&root).unwrap(), &image, &Default::default());
    unsupported(&report, "count", "possible trait method 'len'");
    assert_eq!(status(&report, "nine"), &Status::Proved);
    // Under the name `Drop` the trait is not the destructor, and the
    // crate is not read.
    let named = dir.join("named.rs");
    let text = text_of(&root).replace("Size", "Drop");
    std::fs::write(&named, text).unwrap();
    compile_edition(&named, &dir.join("named.o"), "2021", &["--extern", &flag]);
    let why = read(&named).err().unwrap();
    let what = "the glob import 'crate::names::*' gives a 'Drop' beside the 'Drop' of the module 'crate'";
    assert!(why.contains(what), "{why}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// The readings of one text: with no edition, and with each of the years.
fn readings(path: &Path, years: &[&'static str]) -> Vec<(Option<&'static str>, cverif::c::ast::Program)> {
    let read = |year: Option<&'static str>| {
        let mut opts = cverif::c::Options::default();
        if let Some(year) = year {
            opts.rust.set_edition(year).unwrap();
        }
        (year, cverif::c::parse_files(&[path.to_owned()], &opts).unwrap())
    };
    std::iter::once(None)
        .chain(years.iter().copied().map(Some))
        .map(read)
        .collect()
}

/// One rule that an edition changes, in a text that every edition
/// compiles and that the editions before `since` and from it on compile
/// to different code for each of `functions`. No reading is PROVED
/// against the object of an edition of the other side, and none without
/// the edition, whose refusal ends with `untold`. `own` lists the years
/// whose reading is PROVED against the object of the same year: the
/// others are refused there.
fn edition_rule(file: &str, functions: &[&str], since: &str, own: &[&str], untold: &str) {
    let years = ["2018", "2021", "2024"];
    let path = corpus(file);
    let programs = readings(&path, &years);
    let unknown = "and the edition is not known: give --edition, or the messages of the Cargo build";
    for function in functions {
        let f = (programs[0].1.funcs.iter()).find(|f| &*f.name == *function).unwrap();
        let why = f.unsupported.as_deref().unwrap_or_else(|| panic!("{function} is read"));
        assert!(why.contains(untold) && why.contains(unknown), "{function}: {why}");
    }
    if !target_ready() {
        return;
    }
    let dir = scratch(&file.replace(['/', '.'], "-"));
    for compiled in years {
        let image = compile_edition(&path, &dir.join(format!("{compiled}.o")), compiled, &[]);
        for (year, program) in &programs {
            let report = verify(program, &image, &Default::default());
            for function in functions {
                let found = status(&report, function);
                let what = format!("{file}: {function} read as {year:?} against {compiled}: {found:?}");
                match year {
                    Some(year) if (*year >= since) != (compiled >= since) => {
                        assert!(matches!(found, Status::Mismatch(_) | Status::Unsupported(_)), "{what}")
                    }
                    Some(year) if *year == compiled && own.contains(year) => {
                        assert_eq!(found, &Status::Proved, "{what}")
                    }
                    Some(year) if own.contains(year) => {}
                    _ => assert!(matches!(found, Status::Unsupported(_)), "{what}"),
                }
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// The same text saying something else is not the object of its edition.
fn edition_change(file: &str, year: &str, function: &str, old: &str, new: &str) {
    if !target_ready() {
        return;
    }
    let dir = scratch(&format!("{}-{function}", file.replace(['/', '.'], "-")));
    let image = compile_edition(&corpus(file), &dir.join("lib.o"), year, &[]);
    let text = text_of(corpus(file));
    assert!(text.contains(old), "{file}: {old}");
    let mut opts = cverif::c::Options::default();
    opts.rust.set_edition(year).unwrap();
    let path = dir.join("lib.rs");
    std::fs::write(&path, &text).unwrap();
    let same = cverif::c::parse_files(std::slice::from_ref(&path), &opts).unwrap();
    assert_eq!(
        status(&verify(&same, &image, &Default::default()), function),
        &Status::Proved
    );
    std::fs::write(&path, text.replace(old, new)).unwrap();
    let other = cverif::c::parse_files(&[path], &opts).unwrap();
    let found = status(&verify(&other, &image, &Default::default()), function).clone();
    assert!(matches!(found, Status::Mismatch(_)), "{function}: {found:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_temporary_of_the_last_expression_of_a_block_is_dropped_where_the_edition_says() {
    let what = "a temporary of the last expression of a block is dropped before";
    edition_rule(
        "edition/tail.rs",
        &["kept", "returned", "nested"],
        "2024",
        &["2024"],
        what,
    );
    // With the edition known and before Rust 2024, the order is not read.
    let programs = readings(&corpus("edition/tail.rs"), &["2021", "2024"]);
    for (year, program) in &programs {
        for function in ["kept", "returned", "nested", "bound", "statement", "scoped"] {
            let f = program.funcs.iter().find(|f| &*f.name == function).unwrap();
            let edition = matches!(function, "kept" | "returned" | "nested");
            assert_eq!(
                f.unsupported.is_some(),
                edition && *year != Some("2024"),
                "{function} read as {year:?}: {:?}",
                f.unsupported
            );
            if *year == Some("2021") && edition {
                let why = f.unsupported.as_deref().unwrap();
                assert!(why.contains("in Rust 2021, an order that is not read"), "{why}");
            }
        }
    }
    edition_change("edition/tail.rs", "2024", "kept", "Some(_) => c,", "Some(_) => c ^ 1,");
    edition_change("edition/tail.rs", "2024", "nested", "value: 2 }", "value: 4 }");
    if !target_ready() {
        return;
    }
    // Where every edition drops in one order, every reading is the object
    // of every edition.
    let dir = scratch("edition-tail-same");
    for compiled in ["2021", "2024"] {
        let image = compile_edition(
            &corpus("edition/tail.rs"),
            &dir.join(format!("{compiled}.o")),
            compiled,
            &[],
        );
        for (year, program) in &programs {
            let report = verify(program, &image, &Default::default());
            for function in ["bound", "statement", "scoped"] {
                assert_eq!(
                    status(&report, function),
                    &Status::Proved,
                    "{function} read as {year:?} against {compiled}"
                );
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_method_of_the_prelude_that_takes_the_receiver_as_it_is_comes_first() {
    // `TryInto` is in the prelude from Rust 2021 on: Rust 2018 calls the
    // method of the crate, which is read there.
    let what = "`TryInto::try_into` is found before it from Rust 2021 on";
    edition_rule("edition/convert.rs", &["convert"], "2021", &["2018"], what);
    edition_change(
        "edition/convert.rs",
        "2018",
        "convert",
        "wrapping_add(1)",
        "wrapping_add(2)",
    );
    // An import puts the trait in scope in every edition.
    let text = text_of(corpus("edition/convert.rs"));
    for import in [
        "use core::convert::TryInto;",
        "use core::convert::TryInto as _;",
        "use core::convert::TryInto as Other;",
    ] {
        let dir = scratch("edition-convert-import");
        let path = dir.join("lib.rs");
        std::fs::write(&path, text.replace("#![no_std]", &format!("#![no_std]\n{import}"))).unwrap();
        let mut opts = cverif::c::Options::default();
        opts.rust.set_edition("2018").unwrap();
        let program = cverif::c::parse_files(&[path], &opts).unwrap();
        let f = program.funcs.iter().find(|f| &*f.name == "convert").unwrap();
        assert!(f.unsupported.is_some(), "{import}");
        std::fs::remove_dir_all(dir).unwrap();
    }
    // `Future` is in the prelude from Rust 2024 on: before, `poll` on a
    // pin is the future's own method, which is not read.
    let what = "`poll` on a pin is `Future::poll` from Rust 2024 on";
    edition_rule("edition/poll.rs", &["run"], "2024", &["2024"], what);
    edition_change(
        "edition/poll.rs",
        "2024",
        "run",
        "wrapping_add(100)",
        "wrapping_add(101)",
    );
    // With the trait imported, every edition calls `Future::poll`, and the
    // text is read without the edition.
    let text =
        text_of(corpus("edition/poll.rs")).replace("use core::pin::Pin;", "use core::{future::Future, pin::Pin};");
    let program = cverif::rust::parse_text("lib.rs", &text).unwrap();
    let f = program.funcs.iter().find(|f| &*f.name == "run").unwrap();
    assert_eq!(f.unsupported, None);
    // The methods of the prelude of every edition, before a method of the
    // crate that borrows: by the name and the number of arguments.
    let head = "#[repr(transparent)] #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)] pub struct K(pub u32);";
    for (methods, call, interface) in [
        ("fn max(&self, o: K) -> K { K(self.0 ^ o.0) }", "a.max(b).0", "Ord::max"),
        (
            "fn clamp(&self, o: K, p: K) -> K { K(self.0 ^ o.0 ^ p.0) }",
            "a.clamp(b, b).0",
            "Ord::clamp",
        ),
        (
            "fn into(&self) -> u32 { self.0 }",
            "{ let r: u32 = a.into(); r }",
            "Into::into",
        ),
        (
            "fn lt(&mut self, o: &K) -> bool { self.0 = o.0; true }",
            "{ let mut a = a; a.lt(&b) as u32 }",
            "PartialOrd::lt",
        ),
    ] {
        let text = format!("{head} impl K {{ {methods} }} pub fn f(a: K, b: K) -> u32 {{ {call} }}");
        let program = cverif::rust::parse_text("lib.rs", &text).unwrap();
        let f = program.funcs.iter().find(|f| &*f.name == "lib::f").unwrap();
        let why = f.unsupported.as_deref().unwrap_or_else(|| panic!("{call} is read"));
        assert!(
            why.contains(&format!("`{interface}` of the prelude is found before it")),
            "{why}"
        );
    }
    let text = "#[repr(transparent)] pub struct U(pub u32); \
                impl PartialEq for U { fn eq(&self, o: &U) -> bool { self.0 == o.0 } } \
                impl U { fn ne(&mut self, o: &U) -> bool { self.0 = o.0; false } } \
                pub fn f(a: u32, b: u32) -> u32 { let mut x = U(a); let y = U(b); x.ne(&y) as u32 }";
    let program = cverif::rust::parse_text("lib.rs", text).unwrap();
    let f = program.funcs.iter().find(|f| &*f.name == "lib::f").unwrap();
    let why = f.unsupported.as_deref().unwrap();
    assert!(
        why.contains("`PartialEq::ne` of the prelude is found before it"),
        "{why}"
    );
    // Another number of arguments is not the method of the prelude, and a
    // method that borrows as the one of the prelude does stands before it.
    for (methods, call) in [
        ("fn max(&self) -> u32 { self.0 }", "a.max() ^ b.0"),
        ("fn clamp(&self, o: K) -> u32 { self.0 ^ o.0 }", "a.clamp(b)"),
        ("fn lt(&self, o: &K) -> bool { self.0 > o.0 }", "a.lt(&b) as u32"),
    ] {
        let text = format!("{head} impl K {{ {methods} }} pub fn f(a: K, b: K) -> u32 {{ {call} }}");
        let program = cverif::rust::parse_text("lib.rs", &text).unwrap();
        let f = program.funcs.iter().find(|f| &*f.name == "lib::f").unwrap();
        assert_eq!(f.unsupported, None, "{call}");
    }
}

#[test]
fn into_iter_on_an_array_is_read_by_the_edition() {
    let what = "into_iter() on an array gives the elements from Rust 2021 on and references to them before";
    edition_rule("edition/array.rs", &["widths"], "2021", &["2021", "2024"], what);
    edition_change(
        "edition/array.rs",
        "2021",
        "widths",
        "total += width(item);",
        "total += width(item) + 1;",
    );
    // Before Rust 2021 the array is borrowed, as by `iter()`.
    edition_change(
        "edition/array.rs",
        "2018",
        "rotated",
        "rotate_left(1)",
        "rotate_left(2)",
    );
    edition_change(
        "edition/array.rs",
        "2021",
        "rotated",
        "rotate_left(1)",
        "rotate_left(2)",
    );
}

#[test]
fn a_c_string_and_a_raw_lifetime_are_the_tokens_of_the_edition() {
    let what = "a C string literal or a raw lifetime in a macro is one token from Rust 2021 on and several before";
    edition_rule(
        "edition/tokens.rs",
        &["string", "lifetime"],
        "2021",
        &["2018", "2021", "2024"],
        what,
    );
    edition_change(
        "edition/tokens.rs",
        "2018",
        "string",
        "wrapping_add(count!(c\"x\"))",
        "wrapping_add(1)",
    );
    edition_change(
        "edition/tokens.rs",
        "2021",
        "lifetime",
        "wrapping_add(count!('r#x))",
        "wrapping_add(3)",
    );
    // Outside a macro the pieces are never counted: every edition reads it.
    let plain = "pub fn f(x: u32) -> u32 { x.rotate_left(3) } pub fn g<'r>(x: &'r u32) -> u32 { *x }";
    assert!(cverif::rust::parse_text("lib.rs", plain).is_ok());
}

/// The rlib of `edition/words.rs` in the edition of that year.
fn words(dir: &Path, year: &str) -> PathBuf {
    let rlib = dir.join(format!("libwords-{year}.rlib"));
    let built = Command::new("rustc")
        .arg(format!("--edition={year}"))
        .args([
            "--crate-type=rlib",
            "--crate-name=words",
            "--target",
            TARGET,
            "-C",
            "opt-level=2",
        ])
        .arg(corpus("edition/words.rs"))
        .arg("-o")
        .arg(&rlib)
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    rlib
}

#[test]
fn what_a_macro_of_another_crate_writes_keeps_the_edition_of_that_crate() {
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"words","pkg":"words@1","dep_kinds":[{"kind":null}]}]},
        {"id":"words@1","deps":[]}
    ]}}"#;
    let library = corpus("edition/words.rs");
    let read = |root: &Path, theirs: Option<&str>, ours: &str| {
        let with = |line: String, year: &str| {
            line.replace(r#""kind":["lib"]"#, &format!(r#""kind":["lib"],"edition":"{year}""#))
        };
        let dependency = artifact(&library, "words@1", "words", "lib");
        let messages = [
            theirs.map_or(dependency.clone(), |year| with(dependency.clone(), year)),
            with(artifact(root, "firmware", "firmware", "lib"), ours),
        ]
        .join("\n");
        let mut opts = cverif::c::Options::default();
        opts.rust_targets =
            cverif::rust::project::parse_with_metadata(&messages, Some(graph), &opts.rust, Some("firmware"))?;
        let paths = opts.rust_targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
        cverif::c::parse_files(&paths, &opts)
    };
    let mixed = "and the crate expands a macro of a crate of another edition, whose tokens keep that edition";
    // `into_iter` that the macro writes is of the dependency's edition:
    // with two editions in the crate, none is read by an edition.
    let root = corpus("edition/mixed/lib.rs");
    let program = read(&root, Some("2018"), "2021").unwrap();
    for function in ["widths", "own"] {
        let f = program.funcs.iter().find(|f| &*f.name == function).unwrap();
        let why = f.unsupported.as_deref().unwrap_or_else(|| panic!("{function} is read"));
        assert!(why.contains("into_iter() on an array") && why.contains(mixed), "{why}");
    }
    // Without the edition of the dependency, how the tokens of its macro
    // split is not known.
    let why = read(&root, None, "2021").err().unwrap();
    let what = "a C string literal or a raw lifetime in a macro is one token from Rust 2021 on and several before";
    assert!(why.contains(what) && why.contains("give --edition"), "{why}");
    // An import the macro writes starts where the dependency's edition
    // says: the crate is not read where the two starts differ.
    let rooted = corpus("edition/rooted/lib.rs");
    let why = read(&rooted, Some("2015"), "2021").err().unwrap();
    assert!(
        why.contains("the import 'unit' in the module 'inner' starts at the crate root in Rust 2015")
            && why.contains(mixed),
        "{why}"
    );
    if !target_ready() {
        return;
    }
    let dir = scratch("edition-mixed");
    for (theirs, differs) in [("2018", true), ("2021", false)] {
        let flag = format!("words={}", words(&dir, theirs).display());
        let object = dir.join(format!("mixed-{theirs}.o"));
        let image = compile_edition(&root, &object, "2021", &["--extern", &flag]);
        // Told the editions of the build, the functions are read only
        // where both crates have one edition.
        let told = verify(&read(&root, Some(theirs), "2021").unwrap(), &image, &Default::default());
        // Told one edition for both, the reading is that of the object
        // only where that is true.
        let same = verify(&read(&root, Some("2021"), "2021").unwrap(), &image, &Default::default());
        assert_eq!(status(&same, "own"), &Status::Proved, "{theirs}");
        // A C string literal is split by the edition of the crate that
        // wrote it, which the two crates are each read with.
        for report in [&told, &same] {
            assert_eq!(status(report, "counted"), &Status::Proved, "{theirs}");
        }
        assert_eq!(status(&told, "pieces"), &Status::Proved, "{theirs}");
        if differs {
            assert!(matches!(status(&same, "pieces"), Status::Mismatch(_)));
            assert!(matches!(status(&told, "widths"), Status::Unsupported(_)));
            assert!(matches!(status(&same, "widths"), Status::Mismatch(_)));
        } else {
            assert_eq!(status(&told, "widths"), &Status::Proved);
        }
    }
    // An expr fragment uses the definition's edition even when the
    // caller uses the other edition. Swapping their roles changes the arm.
    for (theirs, ours) in [("2024", "2021"), ("2021", "2024")] {
        let flag = format!("words={}", words(&dir, theirs).display());
        let image = compile_edition(&root, &dir.join(format!("expr-{theirs}.o")), ours, &["--extern", &flag]);
        let chosen = |year| {
            let r = verify(&read(&root, Some(year), ours).unwrap(), &image, &Default::default());
            status(&r, "chosen").clone()
        };
        assert_eq!(chosen(theirs), Status::Proved);
        assert!(matches!(chosen(ours), Status::Mismatch(_)));
    }
    // The 2015 dependency writes a call operand, but no use statement.
    // The import in inner still names inner::unit in the 2021 caller.
    let flag = format!("words={}", words(&dir, "2015").display());
    let image = compile_edition(&root, &dir.join("source-import.o"), "2021", &["--extern", &flag]);
    let compare = |path| verify(&read(path, Some("2015"), "2021").unwrap(), &image, &Default::default());
    assert_eq!(status(&compare(&root), "own_import"), &Status::Proved);
    let changed = dir.join("changed.rs");
    std::fs::write(
        &changed,
        text_of(&root).replace("use unit::SIZE;", "use crate::unit::SIZE;"),
    )
    .unwrap();
    assert!(matches!(status(&compare(&changed), "own_import"), Status::Mismatch(_)));
    for (theirs, differs) in [("2015", true), ("2021", false)] {
        let flag = format!("words={}", words(&dir, theirs).display());
        let object = dir.join(format!("rooted-{theirs}.o"));
        let image = compile_edition(&rooted, &object, "2021", &["--extern", &flag]);
        let same = verify(
            &read(&rooted, Some("2021"), "2021").unwrap(),
            &image,
            &Default::default(),
        );
        if differs {
            assert!(read(&rooted, Some(theirs), "2021").is_err());
            assert!(matches!(status(&same, "size"), Status::Mismatch(_)));
        } else {
            assert_eq!(status(&same, "size"), &Status::Proved);
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reexporting_an_expression_matcher_preserves_its_edition() {
    let dir = scratch("reexport-edition");
    let main = dir.join("main.rs");
    let bridge = dir.join("bridge.rs");
    let origin = dir.join("origin.rs");
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"bridge","pkg":"bridge","dep_kinds":[{"kind":null}]}]},
        {"id":"bridge","deps":[{"name":"origin","pkg":"origin","dep_kinds":[{"kind":null}]}]},
        {"id":"origin","deps":[]}
    ]}}"#;
    let message = |path: &Path, name, year| {
        artifact(path, name, name, "lib").replace(r#""kind":["lib"]"#, &format!(r#""kind":["lib"],"edition":"{year}""#))
    };
    let rules = "#[macro_export] macro_rules! which { ($e:expr) => { 3 }; ($($t:tt)*) => { 4 }; }";
    for (theirs, ours) in [("2021", "2024"), ("2024", "2021")] {
        let stream = [
            message(&origin, "origin", theirs),
            message(&bridge, "bridge", ours),
            message(&main, "firmware", ours),
        ];
        for import in [
            "use bridge::select;",
            "#[macro_use] extern crate bridge;",
            "use bridge::*;",
        ] {
            let caller =
                format!("{import} #[unsafe(no_mangle)] pub fn f(x: u32) -> u32 {{ x.wrapping_add(select!(_)) }}");
            let sources = [
                (main.as_path(), caller.as_str()),
                (&bridge, "pub use origin::which as select;"),
                (&origin, rules),
            ];
            let found = cargo_status("reexport-edition", &stream, graph, &sources).unwrap();
            if theirs == "2024" {
                assert_eq!(found, Status::Proved, "{import}");
            } else {
                assert!(matches!(found, Status::Mismatch(_)), "{import}: {found:?}");
            }
        }
        // Expansion spans decide the edition of a generated definition.
        // Even an interpolated fragment name need not use the caller's.
        let sources = [
            (
                main.as_path(),
                "bridge::make!($ expr); #[unsafe(no_mangle)] pub fn f(x: u32) -> u32 { x.wrapping_add(select!(_)) }",
            ),
            (&bridge, "pub use origin::make;"),
            (
                &origin,
                "#[macro_export] macro_rules! make { ($d:tt $kind:ident) => {
                macro_rules! select { ($d inner:$kind) => {3}; ($d ($d t:tt)*) => {4}; }
            } }",
            ),
        ];
        let found = cargo_status("generated-edition", &stream, graph, &sources).unwrap();
        assert!(matches!(found, Status::Unsupported(_)), "{found:?}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn expression_fragments_follow_the_macro_definition_edition() {
    let path = corpus("edition/expr.rs");
    let years = ["2018", "2021", "2024"];
    let functions = ["underscore", "inline_const", "repeated", "old_syntax"];
    let programs = readings(&path, &years);
    for (year, program) in &programs {
        for function in functions {
            let f = program.funcs.iter().find(|f| &*f.name == function).unwrap();
            if year.is_none() && function != "old_syntax" {
                assert!(
                    f.unsupported.as_deref().is_some_and(|s| s.contains("--edition")),
                    "{function}: {:?}",
                    f.unsupported
                );
            } else {
                assert_eq!(f.unsupported, None, "{function} read as {year:?}");
            }
        }
    }
    if !target_ready() {
        return;
    }
    let dir = scratch("edition-expr");
    for compiled in years {
        let image = compile_edition(&path, &dir.join(format!("{compiled}.o")), compiled, &[]);
        for (year, program) in &programs {
            let report = verify(program, &image, &Default::default());
            for function in functions {
                let found = status(&report, function);
                let what = format!("{function} read as {year:?} against {compiled}: {found:?}");
                match year {
                    _ if function == "old_syntax" => assert_eq!(found, &Status::Proved, "{what}"),
                    None => assert!(matches!(found, Status::Unsupported(_)), "{what}"),
                    Some(year) if (*year == "2024") == (compiled == "2024") => {
                        assert_eq!(found, &Status::Proved, "{what}")
                    }
                    _ => assert!(matches!(found, Status::Mismatch(_)), "{what}"),
                }
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_rule_of_an_edition_that_is_not_read_leaves_its_function_unread_in_each() {
    let path = corpus("edition/unread.rs");
    let years = ["2018", "2021", "2024"];
    let functions = ["alternatives", "captured", "scrutinee"];
    let programs = readings(&path, &years);
    for (year, program) in &programs {
        for function in functions {
            let f = program.funcs.iter().find(|f| &*f.name == function).unwrap();
            assert!(f.unsupported.is_some(), "{function} read as {year:?}");
        }
    }
    if !target_ready() {
        return;
    }
    let dir = scratch("edition-unread");
    for compiled in years {
        let object = dir.join(format!("{compiled}.o"));
        let image = compile_edition(&path, &object, compiled, &[]);
        for (year, program) in &programs {
            let report = verify(program, &image, &Default::default());
            for function in functions {
                let found = status(&report, function);
                assert!(
                    matches!(found, Status::Unsupported(_)),
                    "{function} read as {year:?} against {compiled}: {found:?}"
                );
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_feature_gate_of_rustdoc_leaves_the_crate_as_written() {
    proved_and_changed("docsrs", "docsrs.rs", "tripled", "wrapping_mul(3)", "wrapping_mul(5)");
    let body = "#[no_mangle] pub fn f(x: u32) -> u32 { x.wrapping_add(3) }";
    // Under a condition that is not decided, or written outright.
    for head in [
        "#![cfg_attr(docsrs, feature(doc_cfg))]",
        "#![cfg_attr(docsrs, feature(doc_cfg, doc_auto_cfg,), allow(unused))]",
        "#![cfg_attr(docsrs, cfg_attr(nightly, feature(doc_cfg_hide)))]",
        "#![feature(doc_cfg)]",
    ] {
        let program = cverif::rust::parse_text("lib.rs", &format!("{head}\n{body}"));
        let program = program.unwrap_or_else(|why| panic!("{head}: {why}"));
        assert_eq!(program.funcs[0].unsupported, None, "{head}");
    }
    // Any other gate may change what the items mean, and the attribute
    // means nothing on an item.
    for head in [
        "#![cfg_attr(docsrs, feature(doc_cfg, never_type))]",
        "#![cfg_attr(docsrs, feature(doc_cfg), feature(specialization))]",
        "#![cfg_attr(docsrs, feature(doc_cfg = \"x\"))]",
        "#![cfg_attr(docsrs, feature(doc_cfg never_type))]",
        "#![cfg_attr(docsrs, feature(doc_cfg), no_main)]",
        "#![cfg_attr(docsrs, feature)]",
        "#![feature(never_type)]",
        "#![feature()]",
    ] {
        assert!(
            cverif::rust::parse_text("lib.rs", &format!("{head}\n{body}")).is_err(),
            "{head}"
        );
    }
    let item = format!("#[cfg_attr(docsrs, feature(doc_cfg))]\n{body}");
    let unread = match cverif::rust::parse_text("lib.rs", &item) {
        Ok(program) => program.funcs[0].unsupported.is_some(),
        Err(_) => true,
    };
    assert!(unread);
    // In a Cargo build too, whose messages do not say whether `docsrs` is set.
    let dir = scratch("docsrs-cargo");
    let main = dir.join("main.rs");
    let graph = r#"{"resolve":{"nodes":[{"id":"firmware","deps":[]}]}}"#;
    let stream = [artifact(&main, "firmware", "firmware", "lib")];
    let source = format!("#![cfg_attr(docsrs, feature(doc_cfg))]\n{body}");
    let check = |text: &str| cargo_status("docsrs-cargo", &stream, graph, &[(&main, text)]);
    assert_eq!(check(&source).unwrap(), Status::Proved);
    let other = source.replace("wrapping_add(3)", "wrapping_add(4)");
    assert!(matches!(check(&other), Ok(Status::Mismatch(_))));
    assert!(check(&source.replace("doc_cfg", "never_type")).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_import_does_not_bring_what_its_module_hides_under_the_same_name() {
    // `size_of` and `drop` mean the functions of the prelude where the
    // glob brings only a module of that name: the private function beside
    // it is not what the importing module calls.
    let what = "leads to a name of two kinds, one of them not visible here";
    let why = refusal(&text_of(corpus("hidden_name.rs")));
    assert!(
        why.contains("the import 'user::size_of'") && why.contains(what),
        "{why}"
    );
    let twice = "mod e { pub mod drop { pub const N: u32 = 5; } fn drop(x: &mut u32) { *x = 9; } }";
    let user = "pub fn k(x: &mut u32) { drop(x); }";
    let picks = "mod c { pub mod pick { pub const N: u32 = 5; } fn pick() -> u32 { 10 } } \
                 mod d { pub fn pick() -> u32 { 20 } }";
    let made = "mod b { pub fn K(x: u32) -> u32 { x } } \
                mod user { use super::a::K; use super::b::*; pub fn k(x: u32) -> u32 { K(x) } }";
    // With a constructor that is visible, the import by name is the one
    // rustc takes for both kinds.
    let named = "mod b { pub fn K(x: u32) -> u32 { x } } \
                 mod user { use super::a::K; use super::b::*; pub fn k() {} }";
    for text in [
        format!("{twice} mod user {{ use super::e::*; {user} }}"),
        // A named import, and one under another name.
        format!("{twice} mod user {{ use super::e::drop; {user} }}"),
        "mod e { pub mod pick { pub const N: u32 = 5; } fn pick(x: &mut u32) { *x = 9; } } \
         mod user { use super::e::pick as drop; pub fn k(x: &mut u32) { drop(x); } }"
            .to_owned(),
        // Through a re-export.
        format!("{twice} mod all {{ pub use super::e::*; }} mod user {{ use super::all::*; {user} }}"),
        // Under any name, where a glob gives the kind that the import of
        // the module does not bring: rustc calls the function of `d`.
        format!("{picks} mod user {{ use super::c::pick; use super::d::*; pub fn k() -> u32 {{ pick() }} }}"),
        // The constructor of a tuple struct is as private as its fields.
        format!("mod a {{ pub struct K(u32); }} {made}"),
        format!("mod a {{ pub struct K<F: Fn(u32) -> u32>(pub F, pub [u8; 4], pub(self) u32); }} {made}"),
        format!("mod a {{ pub struct K(#[allow(unused)] u32); }} {made}"),
    ] {
        assert!(refusal(&text).contains(what), "{text}");
    }
    // Where both are visible the import brings both, a name that means
    // nothing by itself can only be an item rustc found, and a glob that
    // leads to the same item brings nothing else.
    for text in [
        format!("{twice} mod user {{ use super::e::drop::N; pub fn k() -> u32 {{ N }} }}"),
        "mod e { pub mod drop { pub const N: u32 = 5; } fn drop(x: &mut u32) { *x = 9; } \
         mod user { use super::*; pub fn k(x: &mut u32) { drop(x); } } }"
            .to_owned(),
        "mod e { pub mod drop { pub const N: u32 = 5; } pub fn drop(x: &mut u32) { *x = 9; } } \
         mod user { use super::e::*; pub fn k(x: &mut u32) { drop(x); } }"
            .to_owned(),
        format!("{picks} mod user {{ use super::c::*; pub fn k() -> u32 {{ pick::N }} }}"),
        format!("{picks} mod user {{ use super::c::pick; pub fn k() -> u32 {{ pick::N }} }}"),
        format!("mod a {{ pub struct K(pub u32); }} {named}"),
        format!("mod a {{ pub struct K(pub(crate) u32, pub(in crate) u32); }} {named}"),
        format!("mod a {{ pub struct K<T>(pub T, pub [u8; 4]); }} {named}"),
        "mod a { pub struct K(u32); impl K { pub fn new(x: u32) -> K { K(x) } } } \
         mod user { use super::a::K; use super::a::*; pub fn k(x: u32) -> K { K::new(x) } }"
            .to_owned(),
        "mod a { pub struct K(u32); pub struct Unit; } mod b { pub trait K {} pub struct Unit { pub x: u32 } } \
         mod user { use super::a::K; use super::b::*; pub fn k() {} }"
            .to_owned(),
    ] {
        let result = cverif::rust::parse_text("lib.rs", &text);
        assert!(result.is_ok(), "{text}: {:?}", result.err());
    }
    // Without the hidden function beside it, the same crate is read, and
    // its object is that of the prelude's function.
    let text = text_of(corpus("hidden_name.rs"));
    let from = text.find("mod sizes {").unwrap();
    let to = text.find("mod plain {").unwrap();
    let plain = format!("{}{}", &text[..from], &text[to..]);
    if !target_ready() {
        return;
    }
    let dir = scratch("hidden-name");
    let path = dir.join("lib.rs");
    std::fs::write(&path, &plain).unwrap();
    let image = compile(&path, &dir, "2", &[]);
    let read = |text: &str| {
        std::fs::write(&path, text).unwrap();
        cverif::c::parse_files(std::slice::from_ref(&path), &Default::default()).unwrap()
    };
    let report = verify(&read(&plain), &image, &Default::default());
    assert_eq!(status(&report, "words"), &Status::Proved);
    let report = verify(
        &read(&plain.replace("WORDS: usize = 5", "WORDS: usize = 6")),
        &image,
        &Default::default(),
    );
    assert!(matches!(status(&report, "words"), Status::Mismatch(_)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_compile_error_under_a_condition_that_is_not_decided_is_not_in_the_build() {
    proved_and_changed("unbuilt", "unbuilt.rs", "stepped", "3\n", "4\n");
    let body = "pub struct G(pub u32); #[unsafe(no_mangle)] pub fn f(x: u32) -> u32 { x.wrapping_add(3) }";
    let stop = "#[cfg(wide)] compile_error!(\"no wide build\");";
    let writes = "macro_rules! compile_error { ($($t:tt)*) => { impl Drop for G { fn drop(&mut self) {} } }; }";
    for (text, why) in [
        // Without a condition, or with one that holds, there is no build.
        ("compile_error!(\"never\");".to_owned(), "item macro 'compile_error!'"),
        (
            "#[cfg(all())] compile_error!(\"never\");".to_owned(),
            "item macro 'compile_error!'",
        ),
        // A macro of the crate under that name writes what it likes, and
        // one that is defined later may be the one of the crate root.
        (format!("{writes} {stop}"), "attributes on item macro 'compile_error!'"),
        (format!("{stop} #[macro_export] {writes}"), "may shadow compile_error!"),
        (format!("{stop} mod later {{ {writes} }}"), "may shadow compile_error!"),
        // So may an import.
        (
            format!(
                "mod m {{ macro_rules! other {{ () => {{}}; }} pub(crate) use other as compile_error; }} use m::compile_error; {stop}"
            ),
            "compile_error",
        ),
        // Any other attribute, and a path, are not looked into.
        (
            "#[cfg(wide)] #[custom] compile_error!(\"\");".to_owned(),
            "attributes on item macro 'compile_error!'",
        ),
        (
            "#[cfg_attr(wide, custom)] compile_error!(\"\");".to_owned(),
            "compile_error",
        ),
        (
            "#[cfg(wide)] other::compile_error!(\"\");".to_owned(),
            "attributes on item macro 'other::compile_error!'",
        ),
    ] {
        let message = refusal(&format!("{text}\n{body}"));
        assert!(message.contains(why), "{text}: {message}");
    }
    // With the condition given as set, the crate is one that does not build.
    let mut opts = cverif::c::Options::default();
    opts.rust.add_cfg("wide").unwrap();
    let dir = scratch("unbuilt-set");
    let path = dir.join("lib.rs");
    std::fs::write(&path, format!("#![no_std]\n{stop}\n{body}")).unwrap();
    let set = cverif::c::parse_files(std::slice::from_ref(&path), &opts);
    assert!(set.err().is_some_and(|why| why.contains("item macro 'compile_error!'")));
    let unset = cverif::c::parse_files(std::slice::from_ref(&path), &Default::default()).unwrap();
    assert!(unset.funcs.iter().all(|f| f.unsupported.is_none()));
    // Which is what rustc says of it.
    if target_ready() {
        assert!(compiles(&path, &dir, &[]));
        assert!(!compiles(&path, &dir, &["--cfg", "wide"]));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_import_from_a_dependency_does_not_bring_what_stays_in_that_crate() {
    let what = "leads to a name of two kinds, one of them not visible here";
    let dir = scratch("hidden-dependency");
    let (main, lib) = (dir.join("main.rs"), dir.join("other.rs"));
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"other","pkg":"other@1","dep_kinds":[{"kind":null}]}]},
        {"id":"other@1","deps":[]}
    ]}}"#;
    let stream = [
        artifact(&lib, "other@1", "other", "lib"),
        artifact(&main, "firmware", "firmware", "lib"),
    ];
    let check = |source: &str, library: &str| {
        let source = format!("extern crate other; {source}");
        cargo_status(
            "hidden-dependency",
            &stream,
            graph,
            &[(&main, &source), (&lib, library)],
        )
    };
    let plain = "#[no_mangle] pub fn f(x: u32) -> u32 { x.wrapping_add(3) }";
    // The private function of the dependency is not what `size_of` means
    // here: rustc calls the one of the prelude, which gives 1.
    let twice = "pub mod size_of { pub const N: usize = 3; } fn size_of<T>() -> usize { 99 } \
                 pub fn own() -> usize { size_of::<u32>() }";
    let sized = "#[no_mangle] pub fn f(x: u32) -> u32 { x.wrapping_add(size_of::<u8>() as u32 + 2) }";
    let why = check(&format!("use other::*; {sized}"), twice).unwrap_err();
    assert!(why.contains(what) && why.contains("'size_of'"), "{why}");
    let why = check(&format!("use other::size_of; {sized}"), twice).unwrap_err();
    assert!(why.contains(what), "{why}");
    // `non_exhaustive` keeps a constructor in its crate, so `K(x)` is the
    // function that the glob gives. Attributes are not looked at: every
    // struct without named fields counts.
    let made = "mod b { pub fn K(x: u32) -> u32 { x.wrapping_add(3) } } use other::K; use b::*; \
                #[no_mangle] pub fn f(x: u32) -> u32 { K(x) }";
    let why = check(made, "#[non_exhaustive] pub struct K(pub u32);").unwrap_err();
    assert!(why.contains(what) && why.contains("a glob import gives a 'K'"), "{why}");
    let beside = format!("mod b {{ pub fn K(x: u32) -> u32 {{ x }} }} use other::K; use b::*; {plain}");
    let why = check(&beside, "pub struct K(pub u32);").unwrap_err();
    assert!(why.contains(what), "{why}");
    // A variant under a name of the prelude that is no value: one with
    // named fields. `None` is then the prelude's where a value is meant.
    let why = check(
        &format!("use other::Parity::None; {plain}"),
        "pub enum Parity { None { x: u32 }, Even }",
    )
    .unwrap_err();
    assert!(why.contains(what) && why.contains("'None'"), "{why}");
    // What stays read: the import alone, with a glob of the same crate,
    // and a struct with named fields beside a function of another module.
    for (source, library) in [
        (format!("use other::K; {plain}"), "pub struct K(pub u32);"),
        (format!("use other::K; use other::*; {plain}"), "pub struct K(pub u32);"),
        (
            format!("mod b {{ pub fn K(x: u32) -> u32 {{ x }} }} use other::K; use b::*; {plain}"),
            "pub struct K { pub x: u32 }",
        ),
        (
            format!("use other::Parity::Even; {plain}"),
            "pub enum Parity { None, Even }",
        ),
        // A variant without named fields is a value wherever it is
        // visible, also in an enum that is `non_exhaustive` as a whole.
        (
            format!("use other::Parity::None; {plain}"),
            "pub enum Parity { None, Even }",
        ),
        (
            format!("use other::Parity::{{None, Some}}; {plain}"),
            "#[non_exhaustive] pub enum Parity { #[allow(dead_code)] None, Some(u32) }",
        ),
    ] {
        assert_eq!(check(&source, library), Ok(Status::Proved), "{source} with {library}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A crate `firmware` with one dependency `helpers`. `built` is the text
/// rustc compiles against the library, and `read` the one that is verified
/// against that object, with the messages of a Cargo build for the two.
fn with_dependency(dir: &Path, library: &str, read: &str, built: &str) -> Result<Report, String> {
    let (lib, main) = (dir.join("helpers.rs"), dir.join("main.rs"));
    std::fs::write(&lib, library).unwrap();
    std::fs::write(&main, built).unwrap();
    let rlib = dir.join("libhelpers.rlib");
    let result = Command::new("rustc")
        .args([
            "--edition=2021",
            "--crate-type=rlib",
            "--crate-name=helpers",
            "--target",
            TARGET,
            "-C",
            "opt-level=2",
        ])
        .arg(&lib)
        .arg("-o")
        .arg(&rlib)
        .output()
        .unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let flag = format!("helpers={}", rlib.display());
    let image = compile_edition(&main, &dir.join("main.o"), "2021", &["--extern", &flag]);
    std::fs::write(&main, read).unwrap();
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"helpers","pkg":"helpers@1","dep_kinds":[{"kind":null}]}]},
        {"id":"helpers@1","deps":[]}
    ]}}"#;
    let messages = [
        artifact(&lib, "helpers@1", "helpers", "lib"),
        artifact(&main, "firmware", "firmware", "lib"),
    ]
    .join("\n");
    let mut opts = cverif::c::Options::default();
    opts.rust_targets =
        cverif::rust::project::parse_with_metadata(&messages, Some(graph), &opts.rust, Some("firmware"))?;
    let paths = opts.rust_targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
    let program = cverif::c::parse_files(&paths, &opts)?;
    Ok(verify(&program, &image, &Default::default()))
}

#[test]
fn imported_macros_match_comparisons_and_boolean_operands() {
    if !target_ready() {
        return;
    }
    let dir = scratch("predicate-macros");
    let library = r#"#![no_std]
        #[macro_export] macro_rules! check {
            ($p:expr) => { $p as u32 };
            ($p:expr, $v:expr) => { if $p { $v } else { 17 } };
            ($($rest:tt)*) => { 99 };
        }
        pub use check as test;
    "#;
    let src = r#"#![no_std]
        use helpers::test as accept;
        #[no_mangle] pub fn one(x: u32, y: u32) -> u32 { accept!(x <= y || !(x != 9)) }
        #[no_mangle] pub fn two(x: u32, y: u32) -> u32 { accept!(x < y && y >= 5, x) }
        #[no_mangle] pub fn shifted(x: u32, y: u32) -> u32 { accept!(x >> 3 > y << 2) }
    "#;
    let changed = src
        .replace("x <= y", "x == y")
        .replace("y >= 5", "y > 5")
        .replace("x >> 3", "x >> 4");
    let good = with_dependency(&dir, library, src, src).unwrap();
    let bad = with_dependency(&dir, library, &changed, src).unwrap();
    for name in ["one", "two", "shifted"] {
        assert_eq!(status(&good, name), &Status::Proved, "{name}");
        assert!(matches!(status(&bad, name), Status::Mismatch(_)), "{name}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_dependency_can_reexport_iterator_under_another_name() {
    if !target_ready() {
        return;
    }
    let dir = scratch("reexported-iterator");
    let library = "#![no_std] pub use core::iter::Iterator as Steps;";
    let text = r#"#![no_std]
        #[repr(C)] pub struct Counter(u32);
        impl helpers::Steps for Counter {
            type Item = u32;
            fn next(&mut self) -> Option<u32> { None }
            fn count(self) -> usize { 40 }
        }
        impl Counter { pub fn count(&self) -> usize { 41 } }
        #[unsafe(no_mangle)] pub fn f(x: Counter) -> usize { x.count() }
        #[unsafe(no_mangle)] pub fn explicit(x: Counter) -> usize { Counter::count(&x) }
    "#;
    let other = text.replace("x.count()", "Counter::count(&x)");
    for built in [text, &other] {
        let report = with_dependency(&dir, library, text, built).unwrap();
        let f = status(&report, "f");
        assert!(
            matches!(f, Status::Unsupported(why) if why.contains("Iterator::count")),
            "{f:?}"
        );
        assert_eq!(status(&report, "explicit"), &Status::Proved);
    }
    // The same spelling can name the dependency's own trait. The
    // qualified impl alone does not bring its methods into scope.
    let local = r#"#![no_std]
        pub trait Iterator {
            type Item;
            fn next(&mut self) -> Option<Self::Item>;
            fn count(self) -> usize;
        }
        pub use Iterator as Steps;
    "#;
    let report = with_dependency(&dir, local, text, text).unwrap();
    assert_eq!(status(&report, "f"), &Status::Proved);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A variant of a dependency's enum under a name of the prelude. Its
/// constructor is a value wherever the variant is visible, unless the
/// variant has named fields or is `#[non_exhaustive]` itself: then the
/// import brings no value, and the name is the prelude's where one is
/// meant. rustc 1.101 reads each of the four as the test says.
#[test]
fn a_variant_of_a_dependency_under_a_name_of_the_prelude_is_read_where_it_is_a_value() {
    if !target_ready() {
        eprintln!("skipping the variants of a dependency: install the {TARGET} target");
        return;
    }
    let dir = scratch("variant-import");
    let library = "#![no_std]\n\
        #[non_exhaustive]\n#[derive(Clone, Copy, PartialEq, Eq)]\n#[repr(u8)]\n\
        pub enum Parity { None = 3, Even = 4, Odd = 5 }\n\
        pub enum Guard { #[non_exhaustive] None, Even }\n\
        pub enum Shape { None { x: u32 }, Even }\n\
        pub enum Level { #[non_exhaustive] Some(u32), Low }\n";
    let head = "#[unsafe(no_mangle)]\npub extern \"C\" fn f(x: u32) -> u32";
    // A unit variant of an enum that is `#[non_exhaustive]` as a whole: the
    // attribute is about the list of variants, and the variant is a value.
    let own = format!(
        "#![no_std]\nuse helpers::Parity::{{self, None}};\n{head} {{\n    \
         let p = if x == 0 {{ None }} else {{ Parity::Even }};\n    match p {{ None => 1, _ => 2 }}\n}}\n"
    );
    let report = with_dependency(&dir, library, &own, &own).unwrap();
    assert_eq!(status(&report, "f"), &Status::Proved);
    for (old, new) in [
        ("if x == 0 { None }", "if x == 1 { None }"),
        ("None => 1", "None => 3"),
        ("{ None } else { Parity::Even }", "{ Parity::Even } else { None }"),
    ] {
        assert_eq!(own.matches(old).count(), 1, "{old}");
        let report = with_dependency(&dir, library, &own.replace(old, new), &own).unwrap();
        assert!(matches!(status(&report, "f"), Status::Mismatch(_)), "{new}");
    }
    // A variant that is `#[non_exhaustive]` itself, or has named fields, is
    // no value outside its crate: `None` and `Some` are those of `Option`.
    // What is read is never the variant.
    let optional = format!(
        "{head} {{\n    let p: Option<u32> = if x == 0 {{ None }} else {{ Some(x) }};\n    \
         match p {{ None => 1, Some(v) => v }}\n}}\n"
    );
    for import in [
        "use helpers::Guard::None;",
        "use helpers::Shape::None;",
        "use helpers::Level::Some;",
    ] {
        let text = format!("#![no_std]\n{import}\n{optional}");
        match with_dependency(&dir, library, &text, &text) {
            Ok(report) => assert!(matches!(status(&report, "f"), Status::Unsupported(_)), "{import}"),
            Err(why) => assert!(why.contains("leads to a name of two kinds"), "{import}: {why}"),
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A method of an array is the slice's where no trait in scope has one of
/// the name for the array. An import is such a trait only where it may
/// have a method of that name: a trait of a dependency with other methods,
/// a trait of the library that the verifier has the methods of, and a
/// type are none.
#[test]
fn an_import_without_a_method_of_the_name_takes_no_call_of_an_array() {
    if !target_ready() {
        eprintln!("skipping the imports beside an array's methods: install the {TARGET} target");
        return;
    }
    let dir = scratch("import-methods");
    let library = "#![no_std]\n\
        pub trait Scale { fn scale(&self) -> u32; }\n\
        impl Scale for [u32; 4] { fn scale(&self) -> u32 { 9 } }\n\
        pub trait Measure { fn len(&self) -> usize; }\n\
        impl Measure for [u32; 4] { fn len(&self) -> usize { 7 } }\n\
        pub trait Wide: Measure { fn wide(&self) -> u32; }\n\
        impl Wide for [u32; 4] { fn wide(&self) -> u32 { 3 } }\n\
        pub trait Make { fn from(x: u8) -> Self; }\n\
        impl Make for u16 { fn from(_: u8) -> u16 { 77 } }\n\
        pub struct Unit(pub u32);\n\
        pub mod prelude { pub use crate::{Measure as _, Scale as _}; }\n\
        pub mod nested { pub use crate::prelude::*; }\n\
        pub mod hidden { pub(crate) use crate::Measure as _; }\n";
    let text = |import: &str| {
        format!(
            "#![no_std]\n#![allow(unused_imports)]\n{import}\n#[unsafe(no_mangle)]\n\
             pub extern \"C\" fn f(a: &[u32; 4]) -> usize {{ a.len() }}\n"
        )
    };
    // A function of a trait that takes no receiver is found by the path of
    // the type, beside those of every other trait in scope that the type
    // implements: rustc 1.101 rejects `u32::from(x)` as ambiguous (E0034)
    // where `Make` is implemented for `u32` too. So a call that compiles
    // is the library's, and `Make` takes none.
    let converted = "#![no_std]\nuse helpers::Make;\n#[unsafe(no_mangle)]\n\
                     pub extern \"C\" fn f(x: u8) -> u32 { u32::from(x).wrapping_add(1) }\n";
    let report = with_dependency(&dir, library, converted, converted).unwrap();
    assert_eq!(status(&report, "f"), &Status::Proved);
    let other = converted.replace("wrapping_add(1)", "wrapping_add(2)");
    let report = with_dependency(&dir, library, &other, converted).unwrap();
    assert!(matches!(status(&report, "f"), Status::Mismatch(_)));
    // With `Measure` in scope rustc calls its `len`, which gives 7.
    let measured = text("use helpers::Measure;");
    for import in [
        // A glob can only bring anonymous traits visible at its site.
        "use helpers::hidden::*;",
        "mod private { use helpers::prelude::*; } use private::*;",
        "use helpers::Scale;",
        "use helpers::{Scale, Unit};",
        "use helpers::Scale as Other;",
        // The methods of a trait that `Wide` requires are in scope where
        // that trait is, and not where `Wide` is.
        "use helpers::Wide;",
        "use core::fmt::Write;",
        "use core::ops::{Add, Deref};",
    ] {
        let own = text(import);
        let report = with_dependency(&dir, library, &own, &own).unwrap();
        assert_eq!(status(&report, "f"), &Status::Proved, "{import}");
        let report = with_dependency(&dir, library, &own, &measured).unwrap();
        assert!(matches!(status(&report, "f"), Status::Mismatch(_)), "{import}");
    }
    for import in [
        "use helpers::Measure;",
        "use helpers::Measure as Other;",
        "use helpers::Measure as _;",
        "use helpers::prelude::*;",
        "use helpers::nested::*;",
        "mod local { pub(crate) use helpers::nested::*; } use local::*;",
        "use helpers::{Scale, Measure};",
        "use helpers::*;",
        // `ExactSizeIterator` has a `len`, and an item of the library that
        // is not known may be a trait that has one.
        "use core::iter::ExactSizeIterator;",
        "use core::ops::Coroutine;",
    ] {
        let own = text(import);
        let built = if import.contains("Coroutine") {
            text("")
        } else {
            own.clone()
        };
        let report = with_dependency(&dir, library, &own, &built).unwrap();
        match status(&report, "f") {
            Status::Unsupported(why) => assert!(why.contains("possible trait method 'len'"), "{import}: {why}"),
            other => panic!("{import}: {other:?}"),
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A glob over a dependency that re-exports an item of the standard
/// library by name (`pub use core::cmp::max;`). The name is what a named
/// import of it is: the crate is read, and a function that uses the name
/// is read or refused as it is with `use helpers::max;`.
#[test]
fn a_glob_over_a_dependency_admits_a_re_export_of_the_library() {
    if !target_ready() {
        eprintln!("skipping the glob over a re-export of the library: install the {TARGET} target");
        return;
    }
    let dir = scratch("glob-library");
    let library = "#![no_std]\npub use core::cmp::max;\npub use core::mem;\npub use core::cmp::Ordering;\n\
                   pub fn double(x: u32) -> u32 { x.wrapping_mul(2) }\n";
    let text = |import: &str| {
        format!(
            "#![no_std]\n{import}\n\
             #[unsafe(no_mangle)]\npub extern \"C\" fn twice(x: u32) -> u32 {{ double(x).wrapping_add(1) }}\n\
             #[unsafe(no_mangle)]\npub extern \"C\" fn larger(x: u32, y: u32) -> u32 {{ max(x, y) }}\n"
        )
    };
    let named = text("use helpers::{double, max};");
    let globbed = text("use helpers::*;");
    let by_name = with_dependency(&dir, library, &named, &named).unwrap();
    let by_glob = with_dependency(&dir, library, &globbed, &globbed).unwrap();
    assert_eq!(status(&by_glob, "twice"), &Status::Proved);
    assert_eq!(status(&by_glob, "larger"), status(&by_name, "larger"));
    assert!(!matches!(status(&by_glob, "larger"), Status::Mismatch(_)));
    // The other function of the crate, and the library's function under
    // the name, are still told from another.
    let other = globbed.replace("wrapping_add(1)", "wrapping_add(2)");
    let report = with_dependency(&dir, library, &other, &globbed).unwrap();
    assert!(matches!(status(&report, "twice"), Status::Mismatch(_)));
    let smaller = globbed.replace("{ max(x, y) }", "{ if x < y { x } else { y } }");
    let report = with_dependency(&dir, library, &globbed, &smaller).unwrap();
    assert!(!matches!(status(&report, "larger"), Status::Proved));
    // A name of the prelude that the glob would stand before is refused as
    // before, whatever it leads to.
    let shadowing = "#![no_std]\npub use core::cmp::max as Some;\npub fn double(x: u32) -> u32 { x }\n";
    let why = with_dependency(
        &dir,
        shadowing,
        &globbed,
        &text("use helpers::double; use core::cmp::max;"),
    )
    .unwrap_err();
    assert!(why.contains("unsupported Cargo glob item 'helpers::Some'"), "{why}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_glob_can_name_a_module_an_item_macro_declares() {
    let file = "generated_glob.rs";
    proved_and_each_changed(
        "generated_glob",
        file,
        &["lookup"],
        &[
            ("lookup", "FIRST => 3", "FIRST => 4"),
            ("lookup", "SECOND => 8", "SECOND => 9"),
        ],
    );
    let text = text_of(corpus(file));
    for changed in [
        text.replace("pub mod all", "mod all"),
        text.replace("pub mod all", "pub mod other"),
        text.replace("pub mod all", "#[cfg(any())] pub mod all"),
    ] {
        let err = cverif::rust::parse_text(file, &changed).err().unwrap();
        assert!(err.contains("unresolved or private Rust glob import"), "{err}");
    }
}

#[test]
fn a_generated_glob_cannot_silently_change_a_macro_call() {
    let text = r#"
        mod original {
            macro_rules! pick { () => { 1u32 } }
            pub(crate) use pick;
        }
        mod other {
            macro_rules! pick { () => { 2u32 } }
            pub(crate) use pick;
        }
        macro_rules! declare {
            () => { mod generated { pub(crate) use crate::other::pick; } }
        }
        use original::*;
        use generated::*;
        declare!();
        pub fn f() -> u32 { pick!() }
    "#;
    let err = cverif::rust::parse_text("changed.rs", text).err().unwrap();
    assert!(err.contains("ambiguous Rust glob import of macro"), "{err}");
}

#[test]
fn a_module_and_a_reexported_function_can_share_a_name() {
    if !target_ready() {
        eprintln!("skipping Rust value and module imports: install the {TARGET} target");
        return;
    }
    let dir = scratch("module-value");
    let library = r#"
        #![no_std]
        pub use crate::cast::{cast, other};
        pub mod cast {
            #[inline] pub fn cast(x: u32) -> u32 { x.wrapping_add(1) }
            #[inline] pub fn other(x: u32) -> u32 { x.wrapping_add(2) }
        }
        pub mod local {
            pub mod lex {
                pub fn lex(x: u32) -> u32 { x.wrapping_add(4) }
                pub fn tail(x: u32) -> u32 { x.wrapping_add(8) }
            }
            use self::lex::{lex, tail};
            #[inline] pub fn run(x: u32) -> u32 { lex(lex::tail(tail(x))) }
        }
    "#;
    for imports in [
        "use helpers::cast; use helpers::cast::*;",
        "use helpers::*;",
        "mod prelude { pub use helpers::cast; } use prelude::*; use cast::other;",
    ] {
        let src = format!(
            r#"
            #![no_std]
            {imports}
            use helpers::cast as both;
            #[unsafe(no_mangle)] pub extern "C" fn f(x: u32) -> u32 {{
                helpers::local::run(both(both::other(cast(cast::other(other(x))))))
            }}
        "#
        );
        let report = with_dependency(&dir, library, &src, &src).unwrap();
        assert_eq!(status(&report, "f"), &Status::Proved, "{imports}");
        let changed = src.replace("cast::other(other(x))", "cast::cast(other(x))");
        let report = with_dependency(&dir, library, &changed, &src).unwrap();
        assert!(matches!(status(&report, "f"), Status::Mismatch(_)), "{imports}");
    }
    // A grouped self import gives the module only, so the local
    // function supplies the call. Never use helpers::cast for both.
    let src = r#"
        #![no_std]
        use helpers::cast::{self};
        mod values { pub fn cast(x: u32) -> u32 { x.wrapping_add(8) } }
        use values::*;
        #[unsafe(no_mangle)] pub extern "C" fn f(x: u32) -> u32 { cast(cast::other(x)) }
    "#;
    let other = src.replace("wrapping_add(8)", "wrapping_add(1)");
    let report = with_dependency(&dir, library, src, &other).unwrap();
    assert!(!matches!(status(&report, "f"), Status::Proved));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_macro_arm_can_capture_fields_of_a_forwarded_expression() {
    proved_and_each_changed(
        "expr_fields",
        "expr_fields.rs",
        &["combined", "second", "through_call", "qualified"],
        &[
            ("combined", "$pair.lo, $pair.hi", "$pair.hi, $pair.hi"),
            ("second", "pair.lo, pair.hi", "pair.hi, pair.lo"),
            ("through_call", "limits::upper(x, y)", "limits::upper(x, x)"),
            ("qualified", ", <Pair as Metric<u8, u16>>::ALIGN", ""),
        ],
    );
}

#[test]
fn an_imported_local_trait_leaves_the_builtin_derive_in_scope() {
    let file = "trait_derive.rs";
    proved_and_changed("trait_derive", file, "shifted", "wrapping_add(7)", "wrapping_add(8)");
    let src = text_of(corpus(file));
    let shadowed = src.replace("#![no_std]", "#![no_std]\nmod core {}");
    let why = cverif::rust::parse_text(file, &shadowed).err().unwrap();
    assert!(
        why.contains("unresolved Rust derive import '::core::clone::Clone'"),
        "{why}"
    );
    for change in [
        src.replace("use crate::Hash;", "use unknown::Hash;"),
        src.replace("use crate::aliases::*;", "use unknown::Eq;"),
        src.replace("Eq, Hash", "crate::aliases::Eq, Hash"),
        src.replace("Eq, Hash", "Eq, crate::Hash"),
        src.replace(
            "pub trait Hash",
            "#[macro_export] macro_rules! Hash { () => {} } pub trait Hash",
        ),
        src.replace("pub trait Hash", "#[cfg(maybe)] pub trait Hash"),
    ] {
        let why = cverif::rust::parse_text(file, &change).err().unwrap();
        assert!(why.contains("unresolved Rust derive import"), "{why}");
    }
}

#[test]
fn item_macro_errors_identify_the_invocation() {
    let source = "mod table {
 macro_rules! entry { (one) => {} }
 entry!(two);
}";
    let error = cverif::rust::parse_text("table.rs", source).err().unwrap();
    assert!(
        error.contains("no matching Rust macro arm while expanding 'entry!' on line 3 in crate::table"),
        "{error}"
    );
}

#[test]
fn a_leading_block_import_can_qualify_a_macro() {
    let file = "block_paths.rs";
    proved_and_each_changed(
        "block_paths",
        file,
        &["add", "other"],
        &[
            ("add", "second as source", "first as source"),
            ("other", "wrapping_add(1)", "wrapping_add(2)"),
        ],
    );
    let src = text_of(corpus(file));
    let later = src.replace("use crate::{second as source};", "").replace(
        "wrapping_add(source::inc!(x))",
        "wrapping_add({ use crate::second as source; source::inc!(x) })",
    );
    assert!(cverif::rust::parse_text(file, &later).is_err());
    for nested in ["use crate::first as source;", "mod source {}"] {
        let changed = src.replace(
            "wrapping_add(source::inc!(x))",
            &format!("wrapping_add({{ {nested} source::inc!(x) }})"),
        );
        let refusal = cverif::rust::parse_text(file, &changed).err().unwrap();
        assert!(refusal.contains("ambiguous Rust block macro path"), "{refusal}");
    }
}

#[test]
fn a_dependency_trait_and_a_builtin_derive_can_share_a_name() {
    if !target_ready() {
        return;
    }
    let dir = scratch("dependency-derive");
    let lib = "#![no_std] pub trait Hash {}";
    let src = r#"
        #![no_std]
        use helpers::Hash;
        #[derive(Hash, Copy, Clone)]
        #[repr(transparent)]
        struct Id(u32);
        impl Hash for Id {}
        #[no_mangle] pub extern "C" fn f(x: u32) -> u32 { Id(x).0.wrapping_add(2) }
    "#;
    assert_eq!(
        status(&with_dependency(&dir, lib, src, src).unwrap(), "f"),
        &Status::Proved
    );
    let changed = src.replace("wrapping_add(2)", "wrapping_add(4)");
    assert!(matches!(
        status(&with_dependency(&dir, lib, &changed, src).unwrap(), "f"),
        Status::Mismatch(_)
    ));
    let shadow = "#![no_std] pub trait Hash {} #[macro_export] macro_rules! Hash { () => {} }";
    let built = "#![no_std] #[no_mangle] pub fn f(x: u32) -> u32 { x.wrapping_add(2) }";
    let why = with_dependency(&dir, shadow, src, built).err().unwrap();
    assert!(why.contains("unresolved Rust derive import"), "{why}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn glob_imports_can_bring_local_modules_named_like_a_dependency_or_bool() {
    let dir = scratch("local-modules");
    let main = dir.join("lib.rs");
    let dep = dir.join("bytes.rs");
    let stream = [
        artifact(&dep, "bytes", "bytes", "lib"),
        artifact(&main, "firmware", "firmware", "lib").replace("\"kind\"", "\"edition\":\"2024\",\"kind\""),
    ];
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"bytes","pkg":"bytes","dep_kinds":[{"kind":null}]}]},
        {"id":"bytes","deps":[]}
    ]}}"#;
    let library = "pub fn add(x:u32)->u32 { x.wrapping_add(1) }";
    let source = r#"
        mod wire {
            macro_rules! codec {
                ($name:ident) => { pub mod $name { pub fn from(x:u32)->u32 { x.wrapping_add(2) } } };
            }
            codec!(bool);
            pub mod bytes { pub fn add(x:u32)->u32 { x.wrapping_add(2) } }
        }
        mod nested {
            use ::bytes::add as first;
            use crate::wire::*;
            #[unsafe(no_mangle)] pub fn f(x:u32) -> u32 {
                let flag:bool = x != 0;
                if flag { bool::from(first(x)) } else { bytes::add(first(x)) }
            }
        }
        mod named { use crate::wire::bool; }
    "#;
    let check = |src: &str| cargo_status("local-modules", &stream, graph, &[(&main, src), (&dep, library)]);
    assert_eq!(check(source).unwrap(), Status::Proved);
    for changed in [
        source.replace("bool::from(first(x))", "bool::from(x)"),
        source.replace("bytes::add(first(x))", "bytes::add(x)"),
        source.replace("first(x)", "bytes::add(x)"),
    ] {
        assert!(matches!(check(&changed).unwrap(), Status::Mismatch(_)), "{changed}");
    }
    for changed in [
        source.replace("::bytes::add as first", "bytes::add as first"),
        source.replace("use crate::wire::*;", "use crate::wire::*; use bytes::*;"),
        source.replace("codec!(bool);", ""),
        source.replace("codec!(bool);", "pub type bool = u32;"),
    ] {
        assert!(check(&changed).is_err(), "{changed}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn opaque_derive_reexports_keep_the_macro_namespace() {
    let dir = scratch("derive-index");
    let (main, facade, derives) = (dir.join("app.rs"), dir.join("facade.rs"), dir.join("derives.rs"));
    let stream = [
        artifact(&derives, "generator@1", "generator", "proc-macro"),
        artifact(&facade, "facade", "facade", "lib"),
        artifact(&main, "firmware", "firmware", "lib"),
    ];
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"facade","pkg":"facade","dep_kinds":[{"kind":null}]}]},
        {"id":"facade","deps":[{"name":"derive_api","pkg":"generator@1","dep_kinds":[{"kind":null}]}]},
        {"id":"generator@1","deps":[]}
    ]}}"#;
    let origin = r#"
        extern crate proc_macro;
        #[proc_macro_derive(Message, attributes(field))]
        pub fn make(_: proc_macro::TokenStream) -> proc_macro::TokenStream { panic!() }
    "#;
    let lib = r#"
        pub trait Message {}
        #[derive(Clone, Copy)]
        struct Record(u32);
        pub fn add(x:u32)->u32 { x.wrapping_add(3) }
        #[macro_use] extern crate derive_api;
        pub use derive_api::*;
    "#;
    let function = "#[no_mangle] pub fn f(x:u32)->u32 { facade::add(x) }";
    let check = |macros: &str, library: &str, app: &str| {
        let src = format!("{function} {app}");
        cargo_status(
            "derive-index",
            &stream,
            graph,
            &[(&main, &src), (&facade, library), (&derives, macros)],
        )
    };
    assert_eq!(check(origin, lib, "use facade::Message;").unwrap(), Status::Proved);
    let changed = lib.replace("add(3)", "add(4)");
    assert!(matches!(check(origin, &changed, "").unwrap(), Status::Mismatch(_)));
    for src in [
        "#[derive(::facade::Message)] struct A;",
        "use facade::Message as Clone; #[derive(Clone)] struct A;",
        "use facade::*; #[derive(Message)] struct A;",
        "use facade::Message as Copy; fn g() { #[derive(Copy)] struct A; }",
        "use facade::Message as assert; fn g() { assert!(true); }",
    ] {
        assert!(check(origin, lib, src).is_err(), "{src}");
    }
    for extra in [
        "#[proc_macro] pub fn make_extra() {}",
        "#[proc_macro_attribute] pub fn attr() {}",
        "#[proc_macro_derive(Clone)] pub fn other() {}",
        "#[proc_macro_derive(derive)] pub fn other() {}",
        "#[cfg_attr(all(), proc_macro_derive(Hidden))] pub fn conditional() {}",
        "#[inject] fn extra() {}",
        "fn extra() { #![inject] }",
        "mod extra { #![inject] }",
        "#[cfg(feature=\"v2\")] #[proc_macro_derive(Other)] pub fn optional() {}",
        "include!(\"other.rs\");",
        "generate!{}",
    ] {
        let origin = format!("{origin} {extra}");
        assert!(check(&origin, lib, "").is_err(), "{extra}");
    }
    let child = dir.join("child.rs");
    let with_child = format!("{origin} mod child;");
    assert!(check(&with_child, lib, "").is_err());
    std::fs::write(&child, "#![inject]").unwrap();
    assert!(check(&with_child, lib, "").is_err());
    std::fs::write(&child, "fn helper() {}").unwrap();
    assert_eq!(check(&with_child, lib, "").unwrap(), Status::Proved);
    for extra in [
        "#[derive(Message)] struct A;",
        "use self::Message as Clone; #[derive(Clone)] struct A;",
    ] {
        assert!(check(origin, &format!("{lib} {extra}"), "").is_err(), "{extra}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}
