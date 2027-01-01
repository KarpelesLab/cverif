//! A Cargo artifact by itself is not an import. Match package IDs and
//! exact crate roots, including dependency aliases and local re-exports.

use cverif::rust::project::{parse, parse_with_metadata};
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(name)
}

fn artifact(path: &Path, package: &str, name: &str, kind: &str) -> String {
    let path = path.display().to_string().replace('\\', "\\\\");
    format!(
        r#"{{"reason":"compiler-artifact","package_id":"{package}","target":{{"kind":["{kind}"],"name":"{name}","src_path":"{path}"}},"features":[],"profile":{{"debug_assertions":false,"test":false,"overflow_checks":false}}}}"#
    )
}

const GRAPH: &str = r#"{"resolve":{"nodes":[
    {"id":"firmware","deps":[
        {"name":"math","pkg":"math@1","dep_kinds":[{"kind":null}]},
        {"name":"tools","pkg":"build","dep_kinds":[{"kind":"build"},{"kind":"dev"}]}
    ]},
    {"id":"math@1","deps":[]},
    {"id":"build","deps":[]}
]}}"#;

#[test]
fn crate_roots_select_their_own_modules_and_features() {
    use cverif::c;
    let dir = fixture("cargo-root-options");
    let first = dir.join("a/lib.rs");
    let last = dir.join("z/lib.rs");
    let other = dir.join("other.rs");
    let source = r#"
        #[cfg(feature="fast")] pub mod fast;
        #[cfg(not(feature="fast"))] pub mod slow;
    "#;
    for (root, child) in [(&first, "fast.rs"), (&last, "slow.rs")] {
        let parent = root.parent().unwrap();
        std::fs::create_dir_all(parent).unwrap();
        std::fs::write(root, source).unwrap();
        std::fs::write(parent.join(child), "pub fn value() -> u32 { 1 }").unwrap();
    }
    std::fs::write(&other, "pub fn value() -> u32 { 2 }").unwrap();
    let fast = artifact(&first, "one", "one", "lib").replace(r#""features":[]"#, r#""features":["fast"]"#);
    let slow = artifact(&last, "two", "two", "lib");
    let mut opts = c::Options::default();
    opts.rust_targets = parse(&format!("{slow}\n{fast}"), &opts.rust, None).unwrap();
    opts.rust.crate_name = Some("standalone".into());
    let p = c::parse_files(&[last, other, first.clone()], &opts).unwrap();
    assert_eq!(
        p.funcs.iter().map(|f| &*f.name).collect::<Vec<_>>(),
        ["one::fast::value", "standalone::value", "two::slow::value"]
    );
    // The text API also uses the first configuration for a matching root.
    let duplicate = artifact(&first, "another", "another", "lib");
    opts.rust_targets.extend(parse(&duplicate, &opts.rust, None).unwrap());
    let p = c::parse_text(
        first.to_str().unwrap(),
        r#"#[cfg(feature="fast")] pub fn value() {}"#,
        &opts,
    )
    .unwrap();
    assert_eq!(&*p.funcs[0].name, "one::value");
}

#[test]
fn dependencies_keep_the_same_path_order_across_passes_and_aliases() {
    let dir = fixture("cargo-order");
    let graph = r#"{"resolve":{"nodes":[
        {"id":"a","deps":[{"name":"d","pkg":"d","dep_kinds":[{"kind":null}]}]},
        {"id":"b","deps":[
            {"name":"one","pkg":"c","dep_kinds":[{"kind":null}]},
            {"name":"two","pkg":"c","dep_kinds":[{"kind":null}]}
        ]},
        {"id":"c","deps":[]},
        {"id":"d","deps":[{"name":"b","pkg":"b","dep_kinds":[{"kind":null}]}]},
        {"id":"e","deps":[
            {"name":"c","pkg":"c","dep_kinds":[{"kind":null}]},
            {"name":"d","pkg":"d","dep_kinds":[{"kind":null}]}
        ]},
        {"id":"f","deps":[]}
    ]}}"#;
    let mut messages =
        ["a", "b", "c", "d", "e", "f"].map(|name| artifact(&dir.join(format!("{name}.rs")), name, name, "lib"));
    for _ in 0..2 {
        let targets = parse_with_metadata(&messages.join("\n"), Some(graph), &Default::default(), None).unwrap();
        // c unlocks b after its turn. On the next pass b, d and e
        // unlock in order, but a must wait for one more pass.
        assert_eq!(
            targets
                .iter()
                .map(|t| t.options.crate_name.as_deref().unwrap())
                .collect::<Vec<_>>(),
            ["c", "f", "b", "d", "e", "a"]
        );
        messages.reverse();
    }
}

#[test]
fn only_links_compiled_libraries_in_the_resolved_graph() {
    let dir = fixture("cargo-graph");
    let root = dir.join("app.rs");
    let helper = dir.join("helper.rs");
    let main = artifact(&root, "firmware", "sensor", "bin");
    let lib = artifact(&helper, "math@1", "actual_math", "lib");
    let build = artifact(&dir.join("build.rs"), "build", "tools", "lib");
    let stream = format!("{main}\n{lib}\n{build}");
    let select =
        |messages: &str, graph: &str| parse_with_metadata(messages, Some(graph), &Default::default(), Some("sensor"));
    let targets = select(&stream, GRAPH).unwrap();
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0].path, helper);
    assert_eq!(targets[1].path, root);
    assert_eq!(
        targets[1].dependencies().collect::<Vec<_>>(),
        [("math", helper.as_path())]
    );
    // No metadata or manifest means no edges. Neither the crate name
    // nor the order of the artifacts implies visibility.
    assert_eq!(parse(&stream, &Default::default(), Some("sensor")).unwrap().len(), 1);
    // Another package of the library's name that no edge reaches is not
    // linked in: the one the graph names is selected, under its own name.
    let other = artifact(&dir.join("other.rs"), "math@2", "actual_math", "rlib");
    let targets = select(&format!("{stream}\n{other}"), GRAPH).unwrap();
    assert_eq!(
        targets.iter().map(|t| (&t.path, t.instance())).collect::<Vec<_>>(),
        [(&helper, None), (&root, None)]
    );
    let duplicate = GRAPH
        .replace("tools", "math")
        .replace(r#""build"},{"kind":"dev""#, "null");
    assert!(
        select(&stream, &duplicate)
            .unwrap_err()
            .contains("ambiguous Cargo dependency")
    );
    assert!(
        select(&stream, &GRAPH.replace("firmware", "different"))
            .unwrap_err()
            .contains("no node")
    );
    let cycle = GRAPH.replace(
        r#""math@1","deps":[]"#,
        r#""math@1","deps":[{"name":"math","pkg":"math@1","dep_kinds":[{"kind":null}]}]"#,
    );
    assert!(select(&stream, &cycle).unwrap_err().contains("cyclic Cargo"));
}

/// Two packages of one crate name, each reached through its own edge:
/// every crate gets the root of the package its edge names, and the two
/// go by different names.
#[test]
fn two_packages_of_one_crate_name_resolve_by_package() {
    let dir = fixture("cargo-two-versions");
    let (root, mid, one, two) = (
        dir.join("app.rs"),
        dir.join("mid.rs"),
        dir.join("one.rs"),
        dir.join("two.rs"),
    );
    let stream = [
        artifact(&two, "dup@0.2.0", "dup", "lib"),
        artifact(&root, "firmware", "app", "staticlib"),
        artifact(&mid, "mid", "mid", "lib"),
        artifact(&one, "dup@0.1.0", "dup", "lib"),
    ]
    .join("\n");
    let graph = |packages: &str| {
        format!(
            r#"{{"packages":[{packages}],"resolve":{{"nodes":[
            {{"id":"firmware","deps":[
                {{"name":"old","pkg":"dup@0.1.0","dep_kinds":[{{"kind":null}}]}},
                {{"name":"dup","pkg":"dup@0.2.0","dep_kinds":[{{"kind":null}}]}},
                {{"name":"mid","pkg":"mid","dep_kinds":[{{"kind":null}}]}}
            ]}},
            {{"id":"mid","deps":[{{"name":"dup","pkg":"dup@0.1.0","dep_kinds":[{{"kind":null}}]}}]}},
            {{"id":"dup@0.1.0","deps":[]}},
            {{"id":"dup@0.2.0","deps":[]}}
        ]}}}}"#
        )
    };
    let select = |graph: &str, only| parse_with_metadata(&stream, Some(graph), &Default::default(), Some(only));
    let versions = r#"{"id":"dup@0.1.0","version":"0.1.0"},{"id":"dup@0.2.0","version":"0.2.0-rc.1"}"#;
    let targets = select(&graph(versions), "app").unwrap();
    let find = |path: &Path| targets.iter().find(|t| t.path == path).unwrap();
    assert_eq!(find(&one).instance(), Some("dup_v0_1_0"));
    assert_eq!(find(&two).instance(), Some("dup_v0_2_0_rc_1"));
    assert_eq!(find(&root).instance(), None);
    assert_eq!(
        find(&root).dependencies().collect::<Vec<_>>(),
        [("dup", two.as_path()), ("mid", mid.as_path()), ("old", one.as_path())]
    );
    // The same alias is another package in another crate.
    assert_eq!(find(&mid).dependencies().collect::<Vec<_>>(), [("dup", one.as_path())]);
    // No version, or one version twice: the order of the package IDs.
    for packages in [
        "",
        r#"{"id":"dup@0.1.0","version":"1.0.0"},{"id":"dup@0.2.0","version":"1.0.0"}"#,
    ] {
        let targets = select(&graph(packages), "app").unwrap();
        let find = |path: &Path| targets.iter().find(|t| t.path == path).unwrap();
        assert_eq!(find(&one).instance(), Some("dup_p1"));
        assert_eq!(find(&two).instance(), Some("dup_p2"));
    }
    // Only one of them is linked into this crate: nothing to tell apart.
    let targets = select(&graph(versions), "mid").unwrap();
    assert_eq!(
        targets.iter().map(|t| (&t.path, t.instance())).collect::<Vec<_>>(),
        [(&one, None), (&mid, None)]
    );
    // The name does not say which package a selection means.
    assert!(
        select(&graph(versions), "dup")
            .unwrap_err()
            .contains("ambiguous Cargo library 'dup' from multiple packages")
    );
    // A name given to one of them is no other crate's name.
    let taken = format!("{stream}\n{}", artifact(&dir.join("x.rs"), "x", "dup_v0_1_0", "lib"));
    let err = parse_with_metadata(&taken, Some(&graph(versions)), &Default::default(), Some("app")).unwrap_err();
    assert!(err.contains("ambiguous Cargo library 'dup'"), "{err}");
}

#[test]
fn same_name_compatibility_library_must_only_reexport() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    let dir = fixture("cargo-compat");
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let old = dir.join("old.rs");
    let new = dir.join("new.rs");
    let stream = [
        artifact(&old, "math@1", "math", "lib"),
        artifact(&main, "firmware", "sensor", "bin"),
        artifact(&new, "math@2", "math", "lib"),
    ]
    .join("\n");
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"math","pkg":"math@1","dep_kinds":[{"kind":null}]}]},
        {"id":"math@1","deps":[{"name":"math","pkg":"math@2","dep_kinds":[{"kind":null}]}]},
        {"id":"math@2","deps":[]}
    ]}}"#;
    let mut opts = c::Options::default();
    assert!(parse_with_metadata(&stream, Some(graph), &opts.rust, Some("math")).is_err());
    opts.rust_targets = parse_with_metadata(&stream, Some(graph), &opts.rust, Some("sensor")).unwrap();
    let paths = opts.rust_targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
    assert_eq!(paths, [new.clone(), old.clone(), main.clone()]);
    std::fs::write(&main, "#[no_mangle] pub fn f(x:u32)->u32 { math::add(x) }").unwrap();
    std::fs::write(&new, "pub fn increment(x:u32)->u32 { x.wrapping_add(3) }").unwrap();
    let image = Image::from_raw(&[3, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let bridge = "extern crate math; pub use math::increment as add;";
    std::fs::write(&old, bridge).unwrap();
    let p = c::parse_files(&paths, &opts).unwrap();
    let report = verify(&p, &image, &Default::default());
    assert_eq!(
        report.funcs.iter().find(|f| f.name == "f").unwrap().status,
        Status::Proved
    );
    for extra in [
        "pub fn increment(x:u32)->u32{x}",
        "mod m {pub fn extra() {}}",
        "pub static X:u32=0;",
        "macro_rules! code { () => { pub fn x(){} } } code!();",
    ] {
        std::fs::write(&old, format!("{bridge} {extra}")).unwrap();
        let err = c::parse_files(&paths, &opts).err().unwrap();
        assert!(err.contains("ambiguous Cargo library"), "{err}");
    }
}

#[test]
fn macro_use_crate_uses_the_exporting_package_through_reexports() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    let dir = fixture("cargo-macro-bridge");
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let old = dir.join("old.rs");
    let new = dir.join("new.rs");
    let stream = [
        artifact(&old, "math@1", "math", "lib"),
        artifact(&main, "firmware", "sensor", "bin"),
        artifact(&new, "math@2", "math", "lib"),
    ]
    .join("\n");
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"helpers","pkg":"math@1","dep_kinds":[{"kind":null}]}]},
        {"id":"math@1","deps":[{"name":"math","pkg":"math@2","dep_kinds":[{"kind":null}]}]},
        {"id":"math@2","deps":[]}
    ]}}"#;
    let mut opts = c::Options::default();
    opts.rust_targets = parse_with_metadata(&stream, Some(graph), &opts.rust, Some("sensor")).unwrap();
    let paths = opts.rust_targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
    let library = r#"
        pub fn step(x:u32)->u32 {x.wrapping_add(3)}
        mod macros {
            #[macro_export] macro_rules! inner { ($v:expr) => { $crate::step($v) }; }
            #[macro_export] macro_rules! apply { ($v:expr) => { $crate::inner!($v) }; }
            macro_rules! hidden {($v:expr)=>{$v}}
        }
        pub use crate::apply as inc;
        #[macro_export] macro_rules! extra { ($v:expr)=>{$v.wrapping_add(1)}; }
    "#;
    std::fs::write(&new, library).unwrap();
    std::fs::write(&old, "extern crate math; pub use math::{inc as add,extra};").unwrap();
    let image = Image::from_raw(&[3, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |prefix: &str, expression: &str| -> Result<Status, String> {
        let source = format!("{prefix} fn step(x:u32)->u32 {{x}} #[no_mangle] pub fn f(x:u32)->u32 {{ {expression} }}");
        std::fs::write(&main, source).unwrap();
        let p = c::parse_files(&paths, &opts)?;
        let report = verify(&p, &image, &Default::default());
        Ok(report.funcs.iter().find(|f| f.name == "f").unwrap().status.clone())
    };
    let import = "#[macro_use] extern crate helpers;";
    let selective = "#[macro_use(add)] extern crate helpers as h;";
    assert_eq!(check(import, "add!(x)").unwrap(), Status::Proved);
    assert_eq!(check(selective, "add!(x)").unwrap(), Status::Proved);
    for other in [
        "use helpers::*;",
        "use helpers::add as unrelated;",
        "mod values { pub fn add(){} } use values::*;",
    ] {
        assert_eq!(
            check(&format!("{import} {other}"), "add!(x)").unwrap(),
            Status::Proved,
            "{other}"
        );
    }
    assert!(matches!(
        check(&format!("{import} use helpers::extra as add;"), "add!(x)"),
        Ok(Status::Mismatch(_))
    ));
    let conflict = "mod other { pub(crate) use helpers::extra as add; }";
    for use_glob in [
        "use other::*;",
        "macro_rules! grab { () => { use other::*; } } grab!();",
    ] {
        assert!(
            check(&format!("{import} {conflict} {use_glob}"), "add!(x)").is_err(),
            "{use_glob}"
        );
    }
    for (prefix, expression) in [
        ("", "helpers::add!(x)"),
        ("macro_rules! inner { ($x:expr)=>{$x} }", "helpers::add!(x)"),
        ("use helpers::add as apply;", "apply!(x)"),
        ("use helpers::*;", "add!(x)"),
        ("mod bridge {pub(crate) use helpers::*;} use bridge::*;", "add!(x)"),
        ("use helpers as lib;", "lib::add!(x)"),
        ("extern crate helpers as lib;", "lib::add!(x)"),
    ] {
        assert_eq!(
            check(prefix, expression).unwrap(),
            Status::Proved,
            "{prefix} {expression}"
        );
    }
    assert_eq!(
        check(import, "extra!(add!(x.wrapping_sub(1)))").unwrap(),
        Status::Proved
    );
    // A name that is no macro in scope is a macro that is not read, and
    // the crate is not read without what it could add.
    for (prefix, expression) in [
        (selective, "extra!(x)"),
        (import, "hidden!(x)"),
        (import, "inc!(x)"),
        ("", "add!(x)"),
        ("", "helpers::inner!(x)"),
        ("", "math::inc!(x)"),
        ("macro_rules! add { ($x:expr)=>{$x} }", "unknown::add!(x)"),
    ] {
        let refused = check(prefix, expression).unwrap_err();
        assert!(
            refused.contains("may add items to the crate"),
            "{prefix} {expression}: {refused}"
        );
    }
    assert!(check("#[macro_use(hidden)] extern crate helpers;", "add!(x)").is_err());
    assert!(check(&format!("{import} use other::add;"), "add!(x)").is_err());
    assert!(
        check(
            &format!("{import} mod inner {{ #[macro_export] macro_rules! add {{ ($v:expr)=>{{$v}} }} }}"),
            "add!(x)"
        )
        .is_err()
    );
    assert!(check(&format!("{import} unknown_item!();"), "add!(x)").is_err());
    let generated = "macro_rules! alias { () => { use other as helpers; } } alias!();";
    assert!(check(generated, "helpers::add!(x)").is_err());
    let shadow = format!("{import} macro_rules! add {{ ($v:expr)=>{{$v}} }}");
    assert!(matches!(check(&shadow, "add!(x)"), Ok(Status::Mismatch(_))));
    std::fs::write(&new, library.replace("wrapping_add(3)", "wrapping_add(4)")).unwrap();
    assert!(matches!(check(import, "add!(x)"), Ok(Status::Mismatch(_))));
    assert!(matches!(check("", "helpers::add!(x)"), Ok(Status::Mismatch(_))));
}

#[test]
fn package_binary_uses_its_own_library() {
    let dir = fixture("cargo-package");
    let root = dir.join("main.rs");
    let helper = dir.join("lib.rs");
    let main = artifact(&root, "package", "sensor", "bin");
    let lib = artifact(&helper, "package", "shared", "lib");
    let targets = parse(&format!("{main}\n{lib}"), &Default::default(), Some("sensor")).unwrap();
    assert_eq!(targets.len(), 2);
    assert_eq!(
        targets[1].dependencies().collect::<Vec<_>>(),
        [("shared", helper.as_path())]
    );
}

#[test]
fn cross_crate_paths_preserve_source_names_and_lexical_scope() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    use std::fs;
    let dir = fixture("cargo-links");
    fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let helper = dir.join("math.rs");
    let stream = format!(
        "{}\n{}",
        artifact(&main, "firmware", "sensor", "bin"),
        artifact(&helper, "math@1", "actual_math", "lib"),
    );
    let mut opts = c::Options::default();
    opts.rust_targets = parse_with_metadata(&stream, Some(GRAPH), &opts.rust, Some("sensor")).unwrap();
    fs::write(
        &helper,
        r#"
        pub use crate::detail::{add as inc, Word, OFFSET};
        mod detail {
            pub type Word = u32;
            pub const OFFSET: Word = 2;
            #[unsafe(export_name="linked_name")]
            pub extern "C" fn add(x:u32)->u32 { x.wrapping_add(1) }
        }
    "#,
    )
    .unwrap();
    let image = Image::from_raw(&[3, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |source: &str, opts: &c::Options| {
        fs::write(&main, source).unwrap();
        // The consumer is supplied first. A path must be usable regardless
        // of source order and the callee's exported linker name.
        let p = c::parse_files(&[main.clone(), helper.clone()], opts).unwrap();
        let report = verify(&p, &image, &Default::default());
        report.funcs.iter().find(|f| f.name == "f").unwrap().status.clone()
    };
    let direct = r#"#[no_mangle] pub extern "C" fn f(x:u32)->u32 { math::inc(x).wrapping_add(2) }"#;
    for src in [
        direct,
        r#"use math::{Word as Number, OFFSET as STEP};
           const EXTRA: Number = STEP + 1;
           #[no_mangle] pub extern "C" fn f(x:math::Word)->Number { x.wrapping_add(EXTRA) }"#,
        r#"fn math(x:u32)->u32 { x.wrapping_add(math::OFFSET) }
           #[no_mangle] pub extern "C" fn f(x:u32)->u32 { math(math::inc(x)) }"#,
        r#"extern crate math as m;
           #[no_mangle] pub extern "C" fn f(x:u32)->u32 { m::inc(x).wrapping_add(2) }"#,
        r#"mod m { pub use math::inc as call; }
           #[no_mangle] pub extern "C" fn f(x:u32)->u32 { m::call(x).wrapping_add(2) }"#,
        r#"use math::inc as call;
           mod math { pub fn inc(x:u32)->u32 { x.wrapping_add(3) } }
           #[no_mangle] pub extern "C" fn f(x:u32)->u32 { call(x) }"#,
    ] {
        assert_eq!(check(src, &opts), Status::Proved, "{src}");
    }
    assert!(matches!(
        check(&direct.replace("math::", "actual_math::"), &opts),
        Status::Unsupported(_)
    ));
    opts.rust_targets = parse(&stream, &opts.rust, None).unwrap();
    assert!(matches!(check(direct, &opts), Status::Unsupported(_)));
}

#[test]
fn dependency_records_keep_the_defining_crates_layout() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    let dir = fixture("cargo-ffi-records");
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let helper = dir.join("types.rs");
    let stream = [
        artifact(&main, "firmware", "sensor", "bin"),
        artifact(&helper, "math@1", "actual_math", "lib"),
    ]
    .join("\n");
    let mut opts = c::Options::default();
    opts.rust_targets = parse_with_metadata(&stream, Some(GRAPH), &opts.rust, Some("sensor")).unwrap();
    let library = r#"
        pub mod bytes {
            use core::ffi::c_uchar;
            #[repr(C)] pub struct Bytes { pub buf:*const c_uchar, pub len:usize }
        }
        pub use crate::bytes::Bytes as Buffer;
    "#;
    let check = |lib: &str, source: &str, op: [u8; 2]| {
        std::fs::write(&helper, lib).unwrap();
        std::fs::write(&main, source).unwrap();
        let p = c::parse_files(&[main.clone(), helper.clone()], &opts).unwrap();
        let image = Image::from_raw(&[op[0], op[1], 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        let report = verify(&p, &image, &Default::default());
        report.funcs.iter().find(|f| f.name == "f").unwrap().status.clone()
    };
    let source = r#"
        use math::bytes::Bytes as Input;
        mod bytes { #[repr(C)] pub struct Bytes { pub len:usize, pub other:u32 } }
        #[no_mangle] pub extern "C" fn f(data:Input) -> usize { data.len }
    "#;
    let mov = [0x08, 0x46]; // mov r0,r1
    let load = [0x40, 0x68]; // ldr r0,[r0,#4]
    assert_eq!(check(library, source, mov), Status::Proved);
    assert_eq!(
        check(library, &source.replace("bytes::Bytes", "Buffer"), mov),
        Status::Proved
    );
    // The native ABI has no scalar-pair rule for a raw pointer field.
    let native = source.replace("extern \"C\" ", "");
    assert!(matches!(check(library, &native, mov), Status::Unsupported(_)));
    let offset = source.replace("data.len", "core::mem::offset_of!(Input, len)");
    assert_eq!(check(library, &offset, [4, 0x20]), Status::Proved);
    let borrow = source.replace("data:Input", "data:&Input");
    assert_eq!(check(library, &borrow, load), Status::Proved);
    let raw = source
        .replace("data:Input", "data:*const Input")
        .replace("data.len", "unsafe { (*data).len }");
    assert_eq!(check(library, &raw, load), Status::Proved);
    let swapped = library.replace("buf:*const c_uchar, pub len:usize", "len:usize, pub buf:*const c_uchar");
    assert!(matches!(check(&swapped, source, mov), Status::Mismatch(_)));
    assert!(matches!(check(&swapped, &borrow, load), Status::Mismatch(_)));
    for other in [
        library.replace("#[repr(C)]", ""),
        library.replace("repr(C)", "repr(C, packed)"),
        library.replace("repr(C)", "repr(C, align(8))"),
        library.replace("*const c_uchar", "&'static c_uchar"),
        library.replace("*const c_uchar", "[u8; 4]"),
        "pub mod bytes { #[repr(transparent)] pub struct Bytes { pub len:usize } }".into(),
        format!("{library} impl Drop for Buffer {{ fn drop(&mut self) {{ self.len = 0; }} }}"),
    ] {
        let status = check(&other, source, mov);
        assert!(matches!(status, Status::Unsupported(_)), "{other}: {status:?}");
    }
    // Do not fall back to an operation on a pointer for a dependency's method.
    let lib = format!("{library} impl Buffer {{ pub fn is_null(&self)->usize {{ self.len }} }}");
    let method = borrow.replace("data.len", "data.is_null()");
    assert!(matches!(check(&lib, &method, load), Status::Unsupported(_)));

    let handle = r#"
        #[repr(C)] pub struct Handle { private: [u32; 0] }
        pub use crate::Handle as Queue;
    "#;
    let alignment = r#"
        use math::Queue as Handle;
        #[no_mangle] pub extern "C" fn f(data:*const Handle) -> usize {
            core::mem::align_of::<Handle>()
        }
    "#;
    let four = [4, 0x20]; // movs r0,#4
    assert_eq!(check(handle, alignment, four), Status::Proved);
    assert!(matches!(
        check(&handle.replace("u32", "u8"), alignment, four),
        Status::Mismatch(_)
    ));
    let advance = alignment.replace("-> usize", "-> *const Handle").replace(
        "core::mem::align_of::<Handle>()",
        "data.wrapping_add(5).wrapping_byte_add(3)",
    );
    assert_eq!(check(handle, &advance, [3, 0x30]), Status::Proved);
    for arg in ["&Handle", "&mut Handle", "Handle"] {
        let status = check(handle, &alignment.replace("*const Handle", arg), four);
        assert!(matches!(status, Status::Unsupported(_)), "{arg}: {status:?}");
    }
    for other in [
        handle.replace("#[repr(C)]", ""),
        handle.replace("repr(C)", "repr(C, align(8))"),
        handle.replace("[u32; 0]", "[bool; 1]"),
        format!("{handle} impl Drop for Handle {{ fn drop(&mut self) {{}} }}"),
    ] {
        let status = check(&other, alignment, four);
        assert!(matches!(status, Status::Unsupported(_)), "{other}: {status:?}");
    }

    // bindgen represents an opaque object of known size and alignment
    // with a concrete alias of a const-generic repr(C) array wrapper.
    let array = r#"
        #[repr(C)] pub struct Storage<T: Copy, const N: usize>(pub [T; N]);
        pub type Font = Storage<u32, 11usize>;
        pub type Queue = Font;
    "#;
    let stride = alignment
        .replace("-> usize", "-> *const Handle")
        .replace("core::mem::align_of::<Handle>()", "data.wrapping_add(1)");
    let add = [44, 0x30]; // adds r0,#44
    assert_eq!(check(array, alignment, four), Status::Proved);
    assert_eq!(check(array, &stride, add), Status::Proved);
    assert_eq!(
        check(&handle.replace("[u32; 0]", "[u32; 1]"), alignment, four),
        Status::Proved
    );
    for other in [array.replace("11usize", "10"), array.replace("u32", "u16")] {
        assert!(matches!(check(&other, &stride, add), Status::Mismatch(_)));
    }
    for other in [
        array.replace("#[repr(C)]", ""),
        array.replace("repr(C)", "repr(C, packed)"),
        array.replace("repr(C)", "repr(C, align(8))"),
        array.replace("u32", "bool"),
        format!("{array} impl<T: Copy, const N:usize> Drop for Storage<T,N> {{fn drop(&mut self) {{}}}}"),
    ] {
        let status = check(&other, &stride, add);
        assert!(matches!(status, Status::Unsupported(_)), "{other}: {status:?}");
    }
}

/// Imported records keep the method body of the crate that defines
/// them. Another package can add an AsRef target, even for that record.
#[test]
fn dependency_byte_views_follow_one_concrete_as_ref() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    let dir = fixture("cargo-byte-views");
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let helper = dir.join("types.rs");
    let extra = dir.join("other.rs");
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[
            {"name":"math","pkg":"math@1","dep_kinds":[{"kind":null}]},
            {"name":"other","pkg":"other","dep_kinds":[{"kind":null}]}
        ]},
        {"id":"math@1","deps":[]},
        {"id":"other","deps":[{"name":"wire","pkg":"math@1","dep_kinds":[{"kind":null}]}]}
    ]}}"#;
    let image = Image::from_raw(&[0x08, 0x46, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap(); // mov r0,r1; bx lr
    let run = |lib: &str, source: &str, third: Option<&str>| {
        std::fs::write(&helper, lib).unwrap();
        std::fs::write(&main, source).unwrap();
        let mut paths = vec![main.clone(), helper.clone()];
        let mut messages = vec![
            artifact(&main, "firmware", "sensor", "bin"),
            artifact(&helper, "math@1", "actual_math", "lib"),
        ];
        let metadata = if let Some(body) = third {
            std::fs::write(&extra, body).unwrap();
            paths.push(extra.clone());
            messages.push(artifact(&extra, "other", "other", "lib"));
            graph
        } else {
            GRAPH
        };
        let mut opts = c::Options::default();
        opts.rust_targets =
            parse_with_metadata(&messages.join("\n"), Some(metadata), &opts.rust, Some("sensor")).unwrap();
        let p = c::parse_files(&paths, &opts).unwrap();
        let report = verify(&p, &image, &Default::default());
        report.funcs.into_iter().find(|f| f.name == "f").unwrap().status
    };
    let check = |lib: &str, source: &str| run(lib, source, None);
    let view = r#"
        pub mod bytes {
            #[repr(C)] pub struct Bytes { pub buf:*const u8, pub len:usize }
            impl AsRef<[u8]> for Bytes {
                fn as_ref(&self) -> &[u8] {
                    unsafe { core::slice::from_raw_parts(self.buf, self.len) }
                }
            }
        }
        pub use crate::bytes::Bytes as Buffer;
    "#;
    let call = r#"
        use math::bytes::Bytes as Input;
        #[no_mangle] pub extern "C" fn f(data:Input) -> usize { data.as_ref().len() }
    "#;
    assert_eq!(check(view, call), Status::Proved);
    assert_eq!(check(view, &call.replace("bytes::Bytes", "Buffer")), Status::Proved);
    let short = view.replace("self.len", "self.len / 2");
    assert!(matches!(check(&short, call), Status::Mismatch(_)));

    // Keep unsupported bodies, competing inherent methods, other targets
    // (even an unread one) and by-value trait methods conservative.
    for lib in [
        view.replace("self.len", "unknown()"),
        format!(r#"{view} impl Buffer {{ pub fn as_ref(&self)->&[u8] {{ b"" }} }}"#),
        format!(r#"{view} impl Buffer {{ pub fn as_ref(self)->&'static [u8] {{ b"" }} }}"#),
        format!(r#"{view} impl AsRef<str> for Buffer {{ fn as_ref(&self)->&str {{ "" }} }}"#),
        format!("{view} impl AsRef<[u16]> for Buffer {{ fn as_ref(&self)->&[u16] {{ &[] }} }}"),
    ] {
        let status = check(&lib, call);
        assert!(matches!(status, Status::Unsupported(_)), "{lib}: {status:?}");
    }
    let competing = r#"pub trait Other { fn as_ref(self) -> &'static [u8]; }
        impl Other for Buffer { fn as_ref(self) -> &'static [u8] { b"" } }"#;
    for (lib, caller) in [
        (
            view.to_owned(),
            format!("{call} {}", competing.replace("Buffer", "Input")),
        ),
        (format!("{view} {competing}"), format!("use math::Other; {call}")),
        (
            view.to_owned(),
            format!("{call} struct Local; impl AsRef<Local> for Input {{ fn as_ref(&self) -> &Local {{ &Local }} }}"),
        ),
        (view.to_owned(), call.replace("data:Input", "data:&Input")),
        (view.to_owned(), call.replace("data.as_ref", "({ data }).as_ref")),
    ] {
        let status = check(&lib, &caller);
        assert!(matches!(status, Status::Unsupported(_)), "{caller}: {status:?}");
    }

    let third = r#"
        pub struct Local;
        impl AsRef<Local> for wire::Buffer { fn as_ref(&self) -> &Local { &Local } }
    "#;
    assert!(matches!(run(view, call, Some(third)), Status::Unsupported(_)));
    let unrelated = third.replace("wire::Buffer", "Local");
    assert_eq!(run(view, call, Some(&unrelated)), Status::Proved);
}

#[test]
fn dependency_array_statics_keep_their_addresses_across_pointer_coercions() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    let dir = fixture("cargo-ffi-static-array");
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let helper = dir.join("types.rs");
    let stream = [
        artifact(&main, "firmware", "sensor", "bin"),
        artifact(&helper, "math@1", "actual_math", "lib"),
    ]
    .join("\n");
    let mut opts = c::Options::default();
    opts.rust_targets = parse_with_metadata(&stream, Some(GRAPH), &opts.rust, Some("sensor")).unwrap();
    std::fs::write(
        &helper,
        r#"
        #[derive(Copy, Clone)]
        #[repr(C)] pub struct Storage<T: Copy, const N: usize>(pub [T; N]);
        pub type Font = Storage<u32, 11usize>;
        pub type UiFont = Font;
        unsafe extern "C" { pub static REGULAR: UiFont; pub static SMALL: UiFont; }
    "#,
    )
    .unwrap();
    // ldr r0,[pc]; bx lr; .word REGULAR
    let mut bytes = vec![0, 0x48, 0x70, 0x47, 8, 16, 0, 0];
    bytes.resize(8 + 2 * 44, 0);
    let image = Image::from_raw(&bytes, 0x1000, "00001000 T f\n00001008 R REGULAR\n00001034 R SMALL\n").unwrap();
    let check = |src: &str| {
        std::fs::write(&main, src).unwrap();
        let p = c::parse_files(&[main.clone(), helper.clone()], &opts).unwrap();
        let r = verify(&p, &image, &Default::default());
        r.funcs.iter().find(|f| f.name == "f").unwrap().status.clone()
    };
    let source = r#"
        #[no_mangle] pub extern "C" fn f() -> *const math::UiFont {
            unsafe { &math::REGULAR }
        }
    "#;
    assert_eq!(check(source), Status::Proved);
    assert!(matches!(
        check(&source.replace("REGULAR", "SMALL")),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        check(&source.replace("math::UiFont", "u32")),
        Status::Unsupported(_)
    ));
}

#[test]
fn opaque_static_addresses_retain_the_c_definition_in_either_input_order() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    let dir = fixture("rust-c-storage-imports");
    std::fs::create_dir_all(&dir).unwrap();
    let c = dir.join("table.c");
    let rust = dir.join("bindings.rs");
    let definition = "const struct Font { unsigned size, weight; } font = {11, 42};";
    let source = r#"
        #[repr(C)] pub struct Array<T: Copy, const N: usize>(pub [T; N]);
        type Font = Array<u32, 2usize>;
        unsafe extern "C" { #[link_name="font"] static REGULAR: Font; }
        #[no_mangle] pub extern "C" fn f() -> *const Font { unsafe { &REGULAR } }
    "#;
    // ldr r0,[pc]; bx lr; .word font; .word 11,42
    let image = Image::from_raw(
        &[0, 0x48, 0x70, 0x47, 8, 16, 0, 0, 11, 0, 0, 0, 42, 0, 0, 0],
        0x1000,
        "00001000 T f\n00001008 R font\n",
    )
    .unwrap();
    for paths in [[c.clone(), rust.clone()], [rust.clone(), c.clone()]] {
        let parse = |text: &str, bindings: &str| {
            std::fs::write(&c, text).unwrap();
            std::fs::write(&rust, bindings).unwrap();
            c::parse_files(&paths, &Default::default())
        };
        let p = parse(definition, source).unwrap();
        assert_eq!(p.globals.len(), 1);
        let r = verify(&p, &image, &Default::default());
        assert_eq!(r.funcs[0].status, Status::Proved);
        assert_eq!(r.data_checked, 1);
        assert!(r.data_issues.is_empty(), "{:?}", r.data_issues);
        let p = parse(&definition.replace("42", "41"), source).unwrap();
        assert_eq!(verify(&p, &image, &Default::default()).data_issues.len(), 1);
        let advanced = source.replace("&REGULAR", "(&REGULAR as *const Font).wrapping_add(1)");
        let p = parse(definition, &advanced).unwrap();
        assert!(matches!(
            verify(&p, &image, &Default::default()).funcs[0].status,
            Status::Mismatch(_)
        ));
        for access in ["REGULAR.0[0]", "(&REGULAR).0[0]", "let p = &REGULAR; p.0[0]"] {
            let read = source.replace("*const Font", "u32").replace("&REGULAR", access);
            let p = parse(definition, &read).unwrap();
            let result = verify(&p, &image, &Default::default());
            assert!(
                matches!(result.funcs[0].status, Status::Unsupported(_)),
                "{access}: {:?}",
                result.funcs[0]
            );
        }
        for other in [
            definition.replace("const ", ""),
            definition.replace("const ", "const volatile "),
            definition.replace("weight;", "weight, flags;"),
            definition.replace("unsigned size, weight;", "unsigned short size, weight, x, y;"),
            definition.replace("struct", "union").replace("11, 42", "11"),
        ] {
            assert!(parse(&other, source).is_err(), "{paths:?} {other}");
        }
        for other in [
            source.replace("static REGULAR", "static mut REGULAR"),
            source.replace("2usize", "1usize"),
            source.replace("#[repr(C)]", ""),
            source.replace("repr(C)", "repr(C, packed)"),
            source.replace("Array<u32, 2usize>", "Array<bool, 8usize>"),
        ] {
            assert!(parse(definition, &other).is_err(), "{paths:?} {other}");
        }
    }
}

#[test]
fn borrowed_layouts_select_one_cargo_target_even_with_skipped_crates() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    let dir = fixture("cargo-borrowed-layouts");
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let helper = dir.join("types.rs");
    let extra = dir.join("extra.rs");
    let stream = [
        artifact(&main, "firmware", "sensor", "bin"),
        artifact(&helper, "math@1", "actual_math", "lib"),
        artifact(&extra, "build", "unrelated", "lib"),
    ]
    .join("\n");
    let paths = [extra.clone(), main.clone(), helper.clone()];
    let source = r#"
        pub struct Header { pub size:u32, pub align:u32 }
        #[no_mangle] pub fn load(h:&Header) -> u32 { h.align }
    "#;
    std::fs::write(&main, source.replace("load", "other")).unwrap();
    std::fs::write(&helper, source).unwrap();
    std::fs::write(&extra, "unknown!();").unwrap();
    let image = Image::from_raw(&[0, 0x68, 0x70, 0x47], 0x1000, "00001000 T load\n").unwrap();
    let options = |fact: &str, late: bool| {
        let mut opts = c::Options::default();
        opts.rust.add_layout(fact).unwrap();
        let base = if late { Default::default() } else { opts.rust.clone() };
        opts.rust_targets = parse_with_metadata(&stream, Some(GRAPH), &base, None).unwrap();
        opts
    };
    let fact = "actual_math::Header size=8 align=4 size@4 align@0";
    for late in [true, false] {
        let opts = options(fact, late);
        let (p, skipped) = c::parse_files_lenient(&paths, &opts).unwrap();
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].0, extra);
        assert!(
            p.funcs
                .iter()
                .find(|f| &*f.name == "other")
                .unwrap()
                .unsupported
                .is_some()
        );
        let f = verify(&p, &image, &Default::default()).funcs.remove(0);
        assert_eq!(f.status, Status::Proved, "{f:?}");
        assert!(f.assumes.iter().any(|a| a == &format!("Rust layout {fact}")));
    }
    let swapped = options(&fact.replace("size@4 align@0", "size@0 align@4"), false);
    let (p, _) = c::parse_files_lenient(&paths, &swapped).unwrap();
    assert!(matches!(
        verify(&p, &image, &Default::default()).funcs[0].status,
        Status::Mismatch(_)
    ));
    for invalid in [
        fact.replace("actual_math", "math"),
        fact.replace("actual_math", "unrelated"),
        fact.replace("Header", "Missing"),
        fact.replace("size@4", "size@0"),
    ] {
        assert!(
            c::parse_files_lenient(&paths, &options(&invalid, true)).is_err(),
            "{invalid}"
        );
    }
    let mut opts = options(fact, true);
    assert!(c::parse_files_lenient(&paths[..2], &opts).is_err());
    let other = artifact(&main, "firmware", "actual_math", "bin");
    opts.rust_targets = parse(
        &format!("{other}\n{}", artifact(&helper, "math@1", "actual_math", "lib")),
        &opts.rust,
        None,
    )
    .unwrap();
    assert!(c::parse_files_lenient(&paths[1..], &opts).is_err());
    let future = "sensor::load::<future> size=4 align=4 <state>@0";
    assert!(c::parse_files_lenient(&paths, &options(future, true)).is_err());
    opts.rust.add_layout(future).unwrap();
    assert!(parse(&stream, &opts.rust, None).is_err());
}

#[test]
fn dependency_globs_follow_the_selected_package_and_public_reexports() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    let dir = fixture("cargo-dependency-globs");
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let old = dir.join("v1.rs");
    let new = dir.join("v2.rs");
    let bridge = dir.join("bridge.rs");
    std::fs::write(&bridge, "pub use original::api::*; pub use original::api as layer;").unwrap();
    let stream = [
        artifact(&bridge, "bridge", "forwarder", "lib"),
        artifact(&new, "math@2", "math_v2", "lib"),
        artifact(&main, "firmware", "sensor", "bin"),
        artifact(&old, "math@1", "math_v1", "lib"),
    ]
    .join("\n");
    let library = r#"
        mod inner {
            pub type Word = u32;
            pub const STEP:Word = 2;
            pub fn bump(x:Word)->Word { x + 1 }
            pub(crate) const RESTRICTED:u32 = 3;
            pub(super) trait Hidden { fn wrapping_add(self, x:u32)->u32; }
        }
        #[macro_export] macro_rules! adjust {
            ($x:expr) => { $crate::bump($x).wrapping_add($crate::STEP) }
        }
        pub mod api { pub use crate::{inner::*, adjust}; }
        pub use api as prelude;
        pub use api::*;
        const PRIVATE:u32 = 7;
    "#;
    std::fs::write(&old, library).unwrap();
    std::fs::write(&new, library.replace("x + 1", "x + 4")).unwrap();
    let image = Image::from_raw(&[3, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |version: &str, imports: &str, body: &str| -> Result<Status, String> {
        // The direct dependency varies, the one behind the bridge stays on v1.
        let graph = r#"{"resolve":{"nodes":[
            {"id":"firmware","deps":[
                {"name":"math","pkg":"SELECTED","dep_kinds":[{"kind":null}]},
                {"name":"via","pkg":"bridge","dep_kinds":[{"kind":null}]}
            ]},
            {"id":"bridge","deps":[{"name":"original","pkg":"math@1","dep_kinds":[{"kind":null}]}]},
            {"id":"math@1","deps":[]},
            {"id":"math@2","deps":[]}
        ]}}"#
            .replace("SELECTED", version);
        let mut opts = c::Options::default();
        opts.rust_targets = parse_with_metadata(&stream, Some(&graph), &opts.rust, Some("sensor"))?;
        let paths = opts
            .rust_targets
            .iter()
            .rev()
            .map(|t| t.path.clone())
            .collect::<Vec<_>>();
        let source = format!(r#"{imports} #[no_mangle] pub extern "C" fn f(x:u32)->u32 {{ {body} }}"#);
        std::fs::write(&main, source).unwrap();
        let p = c::parse_files(&paths, &opts)?;
        let report = verify(&p, &image, &Default::default());
        Ok(report.funcs.iter().find(|f| f.name == "f").unwrap().status.clone())
    };
    for imports in [
        "use math::*;",
        "use math::api::*;",
        "use math::prelude::*;",
        "use math::*; use math::prelude::*;",
        "use math as other; use other::*;",
        "extern crate math as other; use other::*;",
        "mod local { pub use math::prelude::*; } use local::*;",
    ] {
        assert_eq!(
            check("math@1", imports, "adjust!(x)").unwrap(),
            Status::Proved,
            "{imports}"
        );
        assert!(
            matches!(check("math@2", imports, "adjust!(x)"), Ok(Status::Mismatch(_))),
            "{imports}"
        );
        let body = "let y:Word=bump(x); y.wrapping_add(STEP)";
        assert_eq!(check("math@1", imports, body).unwrap(), Status::Proved, "{imports}");
        assert!(
            matches!(check("math@2", imports, body), Ok(Status::Mismatch(_))),
            "{imports}"
        );
    }
    for imports in [
        "use via::*; use math::api::*;",
        "use math::prelude::*; use via::layer::*;",
    ] {
        assert_eq!(
            check("math@1", imports, "adjust!(x)").unwrap(),
            Status::Proved,
            "{imports}"
        );
        let body = "bump(x) + STEP";
        assert_eq!(check("math@1", imports, body).unwrap(), Status::Proved);
        assert!(
            check("math@2", imports, body)
                .unwrap_err()
                .contains("ambiguous Rust glob")
        );
    }
    for name in ["PRIVATE", "RESTRICTED"] {
        assert!(matches!(
            check("math@1", "use math::*;", &format!("x + {name}")),
            Ok(Status::Unsupported(_))
        ));
    }
    for imports in ["use math::inner::*;", "use math_v1::*;", "use absent::*;"] {
        assert!(check("math@1", imports, "x+3").is_err(), "{imports}");
    }
    // A module in a dependency can glob the standard hints while
    // providing a function of its own with a name among them.
    for (declaration, call, expected) in [
        ("", "spin_loop(); x.wrapping_add(3)", false),
        ("pub fn spin_loop()->u32 { 3 }", "x.wrapping_add(spin_loop())", true),
        ("pub fn spin_loop()->u32 { 4 }", "x.wrapping_add(spin_loop())", false),
    ] {
        std::fs::write(
            &old,
            format!("{library} pub mod hint {{ pub use core::hint::*; {declaration} }}"),
        )
        .unwrap();
        let status = check("math@1", "use math::hint::*;", call).unwrap();
        if expected {
            assert_eq!(status, Status::Proved, "{declaration}");
        } else {
            assert!(matches!(status, Status::Mismatch(_)), "{declaration}: {status:?}");
        }
    }
    // Standard primitive modules retain their meaning across a Cargo
    // re-export. A dependency's own module can have different constants.
    std::fs::write(
        &old,
        format!("{library} pub use core::{{str, usize, usize::MAX as LAST}};"),
    )
    .unwrap();
    for imports in ["use math::*;", "use math::{str, usize};"] {
        let body = "x.wrapping_sub(usize::MAX as u32).wrapping_add(2)";
        assert_eq!(check("math@1", imports, body).unwrap(), Status::Proved, "{imports}");
    }
    assert_eq!(
        check("math@1", "use math::*;", "x.wrapping_sub(LAST as u32).wrapping_add(2)").unwrap(),
        Status::Proved
    );
    std::fs::write(&old, format!("{library} pub mod usize {{ pub const MAX:u32=5; }}")).unwrap();
    for imports in ["use math::*;", "use math::usize;"] {
        assert!(check("math@1", imports, "x ^ usize::MAX").is_err(), "{imports}");
    }
    // A trait that the glob gives is one imported by name: the module
    // may have a trait in scope, and a method of the value itself is
    // still that method.
    for extra in [
        "pub trait Other { fn wrapping_add(&self,x:u32)->u32; }",
        "pub trait Other {} pub fn Other() {}",
        "mod hidden { pub trait Extension {} } pub use hidden::Extension as Extra;",
        "mod hidden { pub trait Extension {} } pub use hidden::Extension as _;",
    ] {
        std::fs::write(&old, format!("{library} {extra}")).unwrap();
        let status = check("math@1", "use math::*;", "x.wrapping_add(3)");
        assert!(matches!(status, Ok(Status::Proved | Status::Unsupported(_))), "{extra}");
    }
    for extra in [
        "pub mod math {}",
        "pub type Option = u32;",
        "pub fn Some(x:u32)->u32 { x }",
        "pub type u32 = i32;",
        "pub use absent::Thing;",
    ] {
        std::fs::write(&old, format!("{library} {extra}")).unwrap();
        assert!(check("math@1", "use math::*;", "x.wrapping_add(3)").is_err(), "{extra}");
    }
}

#[test]
fn generated_modules_use_the_callers_files_and_reject_ambiguous_or_recursive_paths() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    use std::fs;
    let dir = fixture(&format!("cargo-modules-{}", std::process::id()));
    let dep = dir.join("dep");
    let app = dir.join("app");
    fs::create_dir_all(&dep).unwrap();
    fs::create_dir_all(app.join("data")).unwrap();
    let main = app.join("main.rs");
    let helper = dep.join("lib.rs");
    let data = app.join("data.rs");
    let stream = [
        artifact(&main, "firmware", "sensor", "bin"),
        artifact(&helper, "math@1", "actual_math", "lib"),
    ]
    .join("\n");
    let mut opts = c::Options::default();
    opts.rust_targets = parse_with_metadata(&stream, Some(GRAPH), &opts.rust, Some("sensor")).unwrap();
    let roots = [main.clone(), helper.clone()];
    fs::write(
        &helper,
        r#"
        #[macro_export] macro_rules! declare {
            ($name:ident) => { mod $name; };
            ($name:ident,$path:literal) => { #[path=$path] mod $name; };
        }
    "#,
    )
    .unwrap();
    fs::write(dep.join("data.rs"), "pub fn inc(x:u32)->u32 { x }").unwrap();
    let source = r#"
        use math::declare as include_board;
        include_board!(data);
        #[no_mangle] pub fn f(x:u32)->u32 { data::inc(x) }
    "#;
    fs::write(&main, source).unwrap();
    let error = || c::parse_files(&roots, &opts).err().unwrap();
    assert!(error().contains("missing Rust module 'data'"));
    fs::write(&data, "pub fn inc(x:u32)->u32 { x.wrapping_add(3) }").unwrap();
    let image = Image::from_raw(&[3, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    for paths in [roots.to_vec(), vec![data.clone(), main.clone(), helper.clone()]] {
        let p = c::parse_files(&paths, &opts).unwrap();
        assert_eq!(p.units.len(), 2);
        assert_eq!(p.files.len(), 3);
        let report = verify(&p, &image, &Default::default());
        assert_eq!(
            report.funcs.iter().find(|f| f.name == "f").unwrap().status,
            Status::Proved
        );
        assert!(report.src_points.iter().any(|point| Path::new(&point.file) == data));
    }
    fs::write(&main, format!("{source} unknown!();")).unwrap();
    assert!(error().contains("unsupported Rust item macro 'unknown!'"));
    fs::write(&main, source).unwrap();
    fs::write(app.join("data/mod.rs"), "pub fn inc(x:u32)->u32 { x }").unwrap();
    assert!(error().contains("ambiguous Rust module 'data'"));
    let (program, skipped) = c::parse_files_lenient(&roots, &opts).unwrap();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].0, main);
    assert!(!program.funcs.iter().any(|func| &*func.name == "f"));
    fs::write(&main, r#"math::declare!(looped,"main.rs");"#).unwrap();
    assert!(error().contains("cyclic Rust module"));
    fs::write(&main, r#"math::declare!(a,"data.rs"); math::declare!(a,"data.rs");"#).unwrap();
    assert!(error().contains("ambiguous Rust module 'a'"));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn cargo_thumb_workspace_detects_a_changed_renamed_dependency() {
    use std::{fs, process::Command};
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        eprintln!("skipping Cargo workspace: install the {target} target");
        return;
    }
    let dir = fixture(&format!("cargo-workspace-{}", std::process::id()));
    let app = dir.join("apps");
    let helper = dir.join("helper");
    for path in [&app, &helper] {
        fs::create_dir_all(path.join("src")).unwrap();
    }
    fs::write(
        dir.join("Cargo.toml"),
        r#"[workspace]
        resolver = "2"
        members = ["apps", "helper"]
    "#,
    )
    .unwrap();
    fs::write(
        app.join("Cargo.toml"),
        r#"[package]
        name = "consumer"
        version = "0.1.0"
        edition = "2024"
        [dependencies]
        my-math = { package="math-lib", features=["fast", "more"], path="../helper" }
    "#,
    )
    .unwrap();
    fs::write(
        helper.join("Cargo.toml"),
        r#"[package]
        name = "math-lib"
        version = "0.1.0"
        edition = "2024"
        [lib]
        name = "actual_math"
        [features]
        fast = []
        more = []
    "#,
    )
    .unwrap();
    fs::write(
        app.join("src/lib.rs"),
        r#"#![no_std]
        #[macro_use(tweak, make_function)] extern crate my_math;
        make_function!(item_macro);
        use my_math::mount as attach;
        attach!(wire);
        emit_from_wire!(from_late);
        my_math::bring!(definitions);
        from_file!(from_brought);
        use my_math::{add as inc, Word as Number};
        #[unsafe(no_mangle)]
        pub extern "C" fn via_macro(x:Number)->Number { tweak!(x) }

        #[unsafe(no_mangle)]
        pub extern "C" fn answer(x:Number)->Number { inc(x).wrapping_add(my_math::BASE) }

        mod named {
            my_math::other_function!(item_by_path);
            use my_math::public::adjust as changed;
            #[unsafe(no_mangle)]
            pub extern "C" fn via_import(x:u32)->u32 { changed!(x).wrapping_add(8) }
        }

        mod factory {
            use my_math::*;
            create_glob!(item_from_glob);
            #[unsafe(no_mangle)]
            pub extern "C" fn prelude_glob(x:u32)->u32 { tweak!(x).wrapping_add(45) }
        }
        mod nested {
            my_math::mount!(alternate,"custom.rs");
            use my_math::prelude::*;
            #[unsafe(no_mangle)]
            pub extern "C" fn macro_from_glob(x:Word)->Word { changed!(x).wrapping_add(31) }
            #[unsafe(no_mangle)]
            pub extern "C" fn via_glob(x:Word)->Word { add(x) ^ BASE }
        }
    "#,
    )
    .unwrap();
    let wire = app.join("src/wire");
    fs::create_dir_all(&wire).unwrap();
    fs::write(
        app.join("src/wire.rs"),
        r#"
        my_math::mount!(payload);
        #[macro_export]
        macro_rules! emit_from_wire {
            ($name:ident) => {
                #[unsafe(no_mangle)]
                pub fn $name(x:u32)->u32 { my_math::add(x).wrapping_add(69) }
            }
        }
    "#,
    )
    .unwrap();
    let payload = wire.join("payload.rs");
    let generated = r#"#[unsafe(no_mangle)] pub fn from_generated(x:u32)->u32 { my_math::add(x).wrapping_add(61) }"#;
    fs::write(&payload, generated).unwrap();
    fs::create_dir_all(app.join("src/nested")).unwrap();
    fs::write(
        app.join("src/nested/custom.rs"),
        generated
            .replace("from_generated", "from_custom")
            .replace("(61)", "(63)"),
    )
    .unwrap();
    fs::write(
        app.join("src/definitions.rs"),
        r#"
        macro_rules! from_file {
            ($name:ident) => {
                #[unsafe(no_mangle)]
                pub fn $name(x:u32)->u32 { my_math::add(x).wrapping_add(65) }
            }
        }
    "#,
    )
    .unwrap();
    let body = r#"#![no_std]
        #[macro_export]
        macro_rules! mount {
            ($name:ident) => { pub mod $name; #[cfg(target_pointer_width="64")] mod disabled; };
            ($name:ident, $path:literal) => { #[path=$path] mod $name; };
        }
        #[macro_export]
        macro_rules! bring {
            ($name:ident) => { #[macro_use] mod $name; };
        }
        pub type Word = u32;
        pub const BASE: Word = 2;
        #[cfg(all(feature="fast", feature="more"))]
        #[inline(always)]
        pub fn add(x:u32)->u32 { x.wrapping_add(1) }
        pub mod prelude { pub use crate::{add, Word, BASE, tweak as changed}; }
        #[macro_export]
        macro_rules! create_glob {
            ($name:ident) => {
                #[unsafe(no_mangle)]
                pub extern "C" fn $name(x:u32)->u32 { $crate::tweak!(x).wrapping_add(37) }
            };
        }
        #[cfg(feature="fast")]
        #[macro_export]
        macro_rules! tweak { ($x:expr) => { $crate::add($x) ^ 7u32 }; }
        pub mod public { pub use crate::tweak as adjust; }
        #[macro_export]
        macro_rules! other_function {
            ($name:ident) => {
                #[unsafe(no_mangle)]
                pub extern "C" fn $name(x:u32)->u32 { $crate::tweak!(x).wrapping_add(13) }
            };
        }
        #[macro_export]
        macro_rules! make_function {
            ($name:ident) => {
                #[unsafe(no_mangle)]
                pub extern "C" fn $name(x:u32)->u32 { $crate::add(x).wrapping_add(19) }
            };
        }
    "#;
    let child = helper.join("src/lib.rs");
    fs::write(&child, body).unwrap();
    let build = dir.join("target");
    let cargo = |args: &[&str], file: &str| {
        let out = Command::new(env!("CARGO"))
            .current_dir(&dir)
            .env("CARGO_TARGET_DIR", &build)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let file = dir.join(file);
        fs::write(&file, out.stdout).unwrap();
        file
    };
    let messages = cargo(
        &[
            "rustc",
            "--offline",
            "--release",
            "--message-format=json",
            "--target",
            target,
            "-p",
            "consumer",
            "--",
            "--emit=obj",
        ],
        "build.jsonl",
    );
    let graph = cargo(
        &[
            "metadata",
            "--offline",
            "--format-version=1",
            "--filter-platform",
            target,
        ],
        "metadata.json",
    );
    fn object(dir: &Path) -> Option<PathBuf> {
        fs::read_dir(dir).unwrap().find_map(|file| {
            let path = file.unwrap().path();
            if path.is_dir() {
                object(&path)
            } else {
                (path.file_name()?.to_str()?.starts_with("consumer-") && path.extension()? == "o").then_some(path)
            }
        })
    }
    let obj = object(&build.join(target).join("release")).unwrap();
    let check = |metadata, verdict: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
        cmd.arg(&obj)
            .arg("--cargo-messages")
            .arg(&messages)
            .args(["--cargo-crate", "consumer"]);
        if metadata {
            cmd.arg("--cargo-metadata").arg(&graph);
        }
        let out = cmd.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            [
                "answer",
                "via_glob",
                "via_macro",
                "item_macro",
                "via_import",
                "item_by_path",
                "item_from_glob",
                "prelude_glob",
                "from_generated",
                "from_custom",
                "from_brought",
                "from_late",
                "macro_from_glob"
            ]
            .iter()
            .all(|name| text
                .lines()
                .any(|l| l.starts_with(verdict) && l.split_whitespace().nth(1) == Some(name)))
                && text.contains("Cargo consumer dependency my_math"),
            "{text}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    for metadata in [false, true] {
        check(metadata, "PROVED");
    }
    fs::write(&payload, generated.replace("(61)", "(62)")).unwrap();
    let changed = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&obj)
        .arg("--cargo-messages")
        .arg(&messages)
        .arg("--cargo-metadata")
        .arg(&graph)
        .args(["--cargo-crate", "consumer"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&changed.stdout);
    assert!(
        text.lines()
            .any(|line| line.starts_with("MISMATCH") && line.contains("from_generated")),
        "{text}"
    );
    assert!(
        text.lines()
            .any(|line| line.starts_with("PROVED") && line.contains("from_custom")),
        "{text}"
    );
    fs::write(&payload, generated).unwrap();
    fs::write(&child, body.replace("wrapping_add(1)", "wrapping_add(4)")).unwrap();
    for metadata in [false, true] {
        check(metadata, "MISMATCH");
    }
    fs::remove_dir_all(dir).unwrap();
}

/// A build that links two packages of one crate name (#198): each
/// function of either is verified against its own package's source, and
/// the callers against the package each call names.
#[test]
fn cargo_thumb_build_links_two_packages_of_one_crate_name() {
    use std::{fs, process::Command};
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        eprintln!("skipping two packages of one crate name: install the {target} target");
        return;
    }
    let linker = "arm-none-eabi-ld";
    if !Command::new(linker)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        eprintln!("skipping two packages of one crate name: {linker} is not installed");
        return;
    }
    let dir = fixture(&format!("cargo-two-versions-{}", std::process::id()));
    let (app, old, new) = (dir.join("app"), dir.join("dup1"), dir.join("dup2"));
    for path in [&app, &old, &new] {
        fs::create_dir_all(path.join("src")).unwrap();
    }
    fs::write(
        app.join("Cargo.toml"),
        r#"[package]
        name = "app"
        version = "0.1.0"
        edition = "2021"
        [lib]
        crate-type = ["staticlib"]
        [dependencies]
        dup1 = { package = "dup", path = "../dup1" }
        dup2 = { package = "dup", path = "../dup2" }
        [profile.release]
        panic = "abort"
        [workspace]
    "#,
    )
    .unwrap();
    for (path, version) in [(&old, "0.1.0"), (&new, "0.2.0")] {
        fs::write(
            path.join("Cargo.toml"),
            format!("[package]\nname = \"dup\"\nversion = \"{version}\"\nedition = \"2021\"\n"),
        )
        .unwrap();
    }
    let root = app.join("src/lib.rs");
    let main = r#"#![no_std]
        #[panic_handler] fn p(_: &core::panic::PanicInfo) -> ! { loop {} }
        #[no_mangle] pub extern "C" fn app_g(x: u32) -> u32 { dup1::f(x).wrapping_sub(dup2::f(x)) }
        #[no_mangle] pub extern "C" fn app_h(x: u32) -> u32 { dup1::same(x).wrapping_sub(dup2::same(x) >> 1) }
        #[no_mangle] pub extern "C" fn app_k(x: u32) -> u32 { dup1::only(x) }
        #[no_mangle] pub extern "C" fn app_t(x: usize) -> u32 { dup1::t(x).wrapping_sub(dup2::t(x)) }
    "#;
    // The two differ in `f` and in the table; `same` is the same in both.
    let first = r#"#![no_std]
        #[inline(never)] pub fn f(x: u32) -> u32 { x.wrapping_mul(3).wrapping_add(1) }
        #[inline(never)] pub fn same(x: u32) -> u32 { (x ^ 0x55).wrapping_mul(x) }
        #[inline(never)] pub fn only(x: u32) -> u32 { f(x) | 9 }
        pub static T: [u32; 4] = [1, 2, 3, 4];
        #[inline(never)] pub fn t(i: usize) -> u32 { T[i & 3] }
    "#;
    let second = r#"#![no_std]
        #[inline(never)] pub fn f(x: u32) -> u32 { x.wrapping_mul(5).wrapping_sub(7) }
        #[inline(never)] pub fn same(x: u32) -> u32 { (x ^ 0x55).wrapping_mul(x) }
        pub static T: [u32; 4] = [9, 8, 7, 6];
        #[inline(never)] pub fn t(i: usize) -> u32 { T[i & 3] }
    "#;
    let (one, two) = (old.join("src/lib.rs"), new.join("src/lib.rs"));
    fs::write(&root, main).unwrap();
    fs::write(&one, first).unwrap();
    fs::write(&two, second).unwrap();
    let build = dir.join("target");
    let cargo = |args: &[&str], file: &str| {
        let out = Command::new(env!("CARGO"))
            .current_dir(&app)
            .env("CARGO_TARGET_DIR", &build)
            .env_remove("RUSTFLAGS")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let file = dir.join(file);
        fs::write(&file, out.stdout).unwrap();
        file
    };
    let messages = cargo(
        &[
            "build",
            "--offline",
            "--release",
            "--message-format=json",
            "--target",
            target,
        ],
        "build.jsonl",
    );
    let graph = cargo(
        &[
            "metadata",
            "--offline",
            "--format-version=1",
            "--filter-platform",
            target,
        ],
        "metadata.json",
    );
    let image = dir.join("app.elf");
    let link = Command::new(linker)
        .args([
            "-e", "app_g", "-u", "app_g", "-u", "app_h", "-u", "app_k", "-u", "app_t",
        ])
        .arg("--gc-sections")
        .arg(build.join(target).join("release/libapp.a"))
        .arg("-o")
        .arg(&image)
        .output()
        .unwrap();
    assert!(link.status.success(), "{}", String::from_utf8_lossy(&link.stderr));
    let run = |metadata: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_cverif"));
        cmd.arg(&image)
            .arg("--cargo-messages")
            .arg(&messages)
            .args(["--cargo-crate", "app"]);
        if metadata {
            cmd.arg("--cargo-metadata").arg(&graph);
        }
        let out = cmd.output().unwrap();
        format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };
    let has = |text: &str, verdict: &str, name: &str| {
        text.lines()
            .any(|l| l.starts_with(verdict) && l.split_whitespace().nth(1) == Some(name))
    };
    let callers = ["app_g", "app_h", "app_k", "app_t"];
    for (metadata, a, b) in [(true, "dup_v0_1_0", "dup_v0_2_0"), (false, "dup_p1", "dup_p2")] {
        let text = run(metadata);
        for name in callers {
            assert!(has(&text, "PROVED", name), "{name}: {text}");
        }
        for name in ["f", "same", "t"] {
            for krate in [a, b] {
                assert!(
                    has(&text, "PROVED", &format!("{krate}::{name}")),
                    "{krate}::{name}: {text}"
                );
            }
        }
        assert!(has(&text, "PROVED", &format!("{a}::only")), "{text}");
        assert!(text.contains("no difference found"), "{text}");
        assert!(
            text.contains(&format!("named {a}")) && text.contains(&format!("named {b}")),
            "{text}"
        );
    }
    let (f1, f2) = ("x.wrapping_mul(3).wrapping_add(1)", "x.wrapping_mul(5).wrapping_sub(7)");
    // The source has the two functions the other way round: each still
    // is code of the image, and no caller calls what its source calls.
    fs::write(&one, first.replace(f1, f2)).unwrap();
    fs::write(&two, second.replace(f2, f1)).unwrap();
    for metadata in [true, false] {
        let text = run(metadata);
        assert!(has(&text, "MISMATCH", "app_g"), "{text}");
        assert!(
            has(&text, "MISMATCH", "dup_v0_1_0::only") || has(&text, "MISMATCH", "dup_p1::only"),
            "{text}"
        );
        assert!(
            has(&text, "PROVED", "app_h") && !text.contains("no difference found"),
            "{text}"
        );
    }
    // One of the two differs from the image: it is the other's code for
    // neither address, and its callers are not proved.
    fs::write(&one, first).unwrap();
    fs::write(&two, second.replace("wrapping_sub(7)", "wrapping_sub(8)")).unwrap();
    let text = run(true);
    assert!(has(&text, "PROVED", "dup_v0_1_0::f"), "{text}");
    assert!(!has(&text, "PROVED", "dup_v0_2_0::f"), "{text}");
    assert!(
        has(&text, "MISMATCH", "app_g") && has(&text, "PROVED", "app_k"),
        "{text}"
    );
    // So does a table: the functions that read the two are told apart by it.
    fs::write(&two, second.replace("[9, 8, 7, 6]", "[9, 8, 7, 5]")).unwrap();
    let text = run(true);
    assert!(has(&text, "PROVED", "dup_v0_1_0::t"), "{text}");
    assert!(!has(&text, "PROVED", "dup_v0_2_0::t"), "{text}");
    assert!(
        has(&text, "MISMATCH", "app_t") && has(&text, "PROVED", "app_g"),
        "{text}"
    );
    // The caller names the packages the other way round.
    fs::write(&two, second).unwrap();
    fs::write(
        &root,
        main.replace(
            "dup1::f(x).wrapping_sub(dup2::f(x))",
            "dup2::f(x).wrapping_sub(dup1::f(x))",
        ),
    )
    .unwrap();
    for metadata in [true, false] {
        let text = run(metadata);
        assert!(
            has(&text, "MISMATCH", "app_g") && has(&text, "PROVED", "app_t"),
            "{text}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cross_crate_static_references_keep_the_defining_storage() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    use std::fs;
    let dir = fixture("cargo-static-links");
    fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let helper = dir.join("math.rs");
    let stream = format!(
        "{}\n{}",
        artifact(&main, "firmware", "sensor", "bin"),
        artifact(&helper, "math@1", "actual_math", "lib")
    );
    let mut opts = c::Options::default();
    opts.rust_targets = parse_with_metadata(&stream, Some(GRAPH), &opts.rust, Some("sensor")).unwrap();
    let source = r#"
        use math::{TOTAL as ticks, WORDS as table};
        #[no_mangle] pub static VIEW: &[u32] = &table;
        #[no_mangle] pub unsafe fn f() -> u32 { ticks }
    "#;
    fs::write(
        &helper,
        r#"
        pub use detail::{COUNT as TOTAL, WORDS};
        mod detail {
            #[unsafe(export_name="external")] pub static mut COUNT: u32 = 11;
            #[unsafe(no_mangle)] pub static WORDS: [u32; 2] = [4, 8];
        }
    "#,
    )
    .unwrap();
    // ldr r0, [pc,#4]; ldr r0, [r0]; bx lr; nop; .word &external
    let image = Image::from_raw(
        &[
            1, 0x48, 0, 0x68, 0x70, 0x47, 0, 0xbf, 12, 16, 0, 0, 11, 0, 0, 0, 4, 0, 0, 0, 8, 0, 0, 0, 16, 16, 0, 0, 2,
            0, 0, 0,
        ],
        0x1000,
        "00001000 T f\n0000100c D external\n00001010 R WORDS\n00001018 R VIEW\n",
    )
    .unwrap();
    let check = |source: &str| {
        fs::write(&main, source).unwrap();
        let p = c::parse_files(&[main.clone(), helper.clone()], &opts).unwrap();
        let r = verify(&p, &image, &Default::default());
        assert_eq!(r.data_checked, 3);
        assert!(r.data_issues.is_empty(), "{:?}", r.data_issues);
        assert!(r.data_unverified.is_empty(), "{:?}", r.data_unverified);
        r.funcs[0].status.clone()
    };
    assert_eq!(check(source), Status::Proved);
    assert!(matches!(
        check(&source.replace("{ ticks }", "{ ticks ^ 1 }")),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        check(&source.replace("TOTAL as ticks", "MISSING as ticks")),
        Status::Unsupported(_)
    ));
}

#[test]
fn dependency_const_calls_resolve_nested_helpers_in_the_defining_crate() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    use std::fs;
    let dir = fixture("cargo-const-calls");
    fs::create_dir_all(&dir).unwrap();
    let app = dir.join("app.rs");
    let middle = dir.join("bridge.rs");
    let lib = dir.join("source.rs");
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"api","pkg":"bridge","dep_kinds":[{"kind":null}]}]},
        {"id":"bridge","deps":[{"name":"inner","pkg":"math","dep_kinds":[{"kind":null}]}]},
        {"id":"math","deps":[]}
    ]}}"#;
    let stream = [
        artifact(&app, "firmware", "app", "bin"),
        artifact(&middle, "bridge", "bridge", "lib"),
        artifact(&lib, "math", "math", "lib"),
    ]
    .join("\n");
    let mut opts = c::Options::default();
    opts.rust_targets = parse_with_metadata(&stream, Some(graph), &opts.rust, Some("app")).unwrap();
    let sources = [app.clone(), middle.clone(), lib.clone()];
    fs::write(
        &middle,
        r#"
        pub use inner::scale as width;
        pub use inner::offset as advance;
        pub const fn compute(n:usize)->usize { width(n) + 1 }
        const fn helper()->usize { 7 }
    "#,
    )
    .unwrap();
    let library = r#"
        pub const fn scale(n:usize)->usize { helper() * n }
        pub const fn offset<T, const N:usize>(x:usize)->usize {
            if x==0 { scale(N) } else { offset::<T,N>(x-1)+core::mem::size_of::<T>() }
        }
        const fn helper()->usize { core::mem::size_of::<u32>() }
    "#;
    let main = r#"
        const fn helper()->usize { 2 }
        const COUNT:usize = api::compute(2);
        #[no_mangle] fn f()->usize {
            let data=[0u8; api::width(1)];
            data.len() + COUNT + helper()
        }
    "#;
    let image = Image::from_raw(&[15, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let check = |src: &str, body: &str| {
        fs::write(&app, src).unwrap();
        fs::write(&lib, body).unwrap();
        let p = c::parse_files(&sources, &opts).unwrap();
        let r = verify(&p, &image, &Default::default());
        r.funcs.into_iter().find(|f| f.name == "f").unwrap()
    };
    let f = check(main, library);
    assert_eq!(f.status, Status::Proved);
    assert!(f.assumes.iter().any(|s| s.contains("standard core library")));
    assert!(matches!(
        check(main, &library.replace("u32", "u16")).status,
        Status::Mismatch(_)
    ));
    let generic = main.replace("api::compute(2)", "api::advance::<u8,2>(1)");
    let f = check(&generic, library);
    assert_eq!(f.status, Status::Proved);
    assert!(f.assumes.iter().any(|s| s.contains("standard core library")));
    assert!(matches!(
        check(&generic.replace("u8,2", "u16,2"), library).status,
        Status::Mismatch(_)
    ));
    assert!(matches!(
        check(&generic, &library.replace("const fn offset", "fn offset")).status,
        Status::Unsupported(_)
    ));
    for other in [
        library.replace("const fn helper", "fn helper"),
        library.replace("helper() * n", "unknown(n)"),
    ] {
        assert!(matches!(check(main, &other).status, Status::Unsupported(_)));
    }
    assert!(matches!(
        check(&main.replace("api::width", "inner::scale"), library).status,
        Status::Unsupported(_)
    ));

    fs::write(&middle, "pub use inner::TABLE as DATA;").unwrap();
    let main = r#"
        const fn helper()->usize { 2 }
        const RESULT:usize = api::DATA[1] + api::DATA.len();
        #[no_mangle] fn f()->usize { RESULT + api::DATA[0] }
    "#;
    let library = r#"
        pub const TABLE:[usize;2]=[helper(),9];
        const fn helper()->usize { core::mem::size_of::<u32>() }
    "#;
    let f = check(main, library);
    assert_eq!(f.status, Status::Proved);
    assert!(f.assumes.iter().any(|s| s.contains("standard core library")));
    assert!(matches!(
        check(main, &library.replace("u32", "u16")).status,
        Status::Mismatch(_)
    ));
    assert!(matches!(
        check(main, &library.replace("helper(),9", "helper(),unknown()")).status,
        Status::Unsupported(_)
    ));
}

/// A re-export of the macro visible at the use declaration has the same
/// body under both names. A leading :: goes straight to the dependency,
/// and the expanded cfg sees the features of the caller (#264).
#[test]
fn absolute_macro_reexports_use_the_callers_features() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    let dir = fixture("cargo-exported-trace");
    std::fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let dep = dir.join("dep.rs");
    let source = r#"
        pub mod trace {
            #[macro_export]
            macro_rules! trace {
                ($v:ident) => {
                    #[cfg(feature = "logging")]
                    { $v = $v.wrapping_add(1); }
                };
            }
            pub use trace;
        }
    "#;
    let app = r#"
        mod math {}
        #[unsafe(no_mangle)] pub fn f(mut x:u32) -> u32 {
            #[cfg(all())] ::math::trace::trace!(x);
            x
        }
    "#;
    let check = |source: &str, app: &str, enabled: bool, edition: &str| -> Result<Status, String> {
        std::fs::write(&dep, source).unwrap();
        std::fs::write(&main, app).unwrap();
        let artifact = |path, id, name, logged| {
            let msg =
                artifact(path, id, name, "lib").replace(r#""kind":"#, &format!(r#""edition":"{edition}","kind":"#));
            if logged {
                msg.replace(r#""features":[]"#, r#""features":["logging"]"#)
            } else {
                msg
            }
        };
        let messages = [
            artifact(&dep, "math@1", "math", !enabled),
            artifact(&main, "firmware", "app", enabled),
        ]
        .join("\n");
        let mut opts = c::Options::default();
        opts.rust_targets = parse_with_metadata(&messages, Some(GRAPH), &opts.rust, Some("app"))?;
        let paths = opts.rust_targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
        let p = c::parse_files(&paths, &opts)?;
        let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        Ok(verify(&p, &image, &Default::default()).funcs.remove(0).status)
    };
    for edition in ["2018", "2021", "2024"] {
        assert_eq!(check(source, app, false, edition).unwrap(), Status::Proved);
        assert!(matches!(
            check(source, app, true, edition).unwrap(),
            Status::Mismatch(_)
        ));
    }
    let alias = source.replace("pub use trace;", "pub use trace as emit;");
    let renamed = app.replace("trace::trace!", "trace::emit!");
    assert_eq!(check(&alias, &renamed, false, "2024").unwrap(), Status::Proved);
    assert!(check(&alias, app, false, "2024").is_err());
    assert!(check(source, app, false, "2015").is_err());
    let unavailable = source.replace("$v = $v.wrapping_add(1);", "optional::emit!($v);");
    assert_eq!(check(&unavailable, app, false, "2024").unwrap(), Status::Proved);
    assert!(check(&unavailable, app, true, "2024").is_err());
}

const PRELUDE: &str = "#![feature(prelude_import)]
#![deny(unused_imports)]
#![no_std]
extern crate core;
#[prelude_import]
use core::prelude::rust_2024::*;
";

#[test]
fn expanded_preludes_follow_the_cargo_edition() {
    use cverif::{
        c,
        image::Image,
        rust::project::use_expanded,
        verify::{Status, verify},
    };
    use std::fs;
    let dir = fixture("rust-expanded-prelude");
    fs::create_dir_all(&dir).unwrap();
    let lib = dir.join("lib.rs");
    let printed = dir.join("lib.expanded.rs");
    fs::write(&lib, "#[derive(Generated)] struct Sensor;").unwrap();
    fs::write(&printed, "").unwrap();
    let message = artifact(&lib, "sensor", "sensor", "lib");
    let image = Image::from_raw(&[7, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    // A bare import in a module starts at the crate root in 2015,
    // and in the module in later editions.
    let body = r#"
        mod values { pub fn word() -> u32 { 7 } }
        mod client {
            mod values { pub fn word() -> u32 { 8 } }
            use values::word;
            #[unsafe(no_mangle)] pub fn f() -> u32 { word() }
        }
    "#;
    for edition in ["2015", "2018", "2021", "2024"] {
        let mut opts = c::Options::default();
        let message = message.replace(r#""kind":["#, &format!(r#""edition":"{edition}","kind":["#));
        opts.rust_targets = parse(&message, &opts.rust, None).unwrap();
        use_expanded(&mut opts.rust_targets, "sensor", &printed).unwrap();
        let paths = [opts.rust_targets[0].path.clone()];
        let read = |header: &str| {
            fs::write(&printed, format!("{header}\n{body}")).unwrap();
            c::parse_files(&paths, &opts)
        };
        let (marker, root) = if edition == "2015" {
            ("#![no_std]\n", "::")
        } else {
            ("", "")
        };
        for (lib, attrs) in [("std", ""), ("core", "#![no_std]\n")] {
            let prefix = format!("#![feature(prelude_import)]\n{marker}#![crate_name = \"sensor\"]\n{attrs}");
            let prelude = format!("#[prelude_import]\nuse {root}{lib}::prelude::rust_{edition}::*;");
            let external = format!("extern crate {lib};");
            let old = format!("{prefix}{prelude}\n#[macro_use]\n{external}");
            let new = format!("{prefix}{external}\n{prelude}");
            for header in [&old, &new] {
                let p = read(header).unwrap();
                let r = verify(&p, &image, &Default::default());
                assert_eq!(r.funcs.len(), 1);
                let s = &r.funcs[0].status;
                if edition == "2015" {
                    assert_eq!(s, &Status::Proved, "{header}");
                } else {
                    assert!(matches!(s, Status::Mismatch(_)), "{header}: {s:?}");
                }
                assert!(read(&header.replace("crate_name = \"sensor\"", "crate_name = \"other\"")).is_err());
                assert!(read(&header.replace(&external, "extern crate other;")).is_err());
                assert!(read(&header.replace("::prelude", "::other")).is_err());
                assert!(
                    read(&header.replace(&format!("use {root}"), if root.is_empty() { "use ::" } else { "use " }))
                        .is_err()
                );
                if edition == "2015" {
                    assert!(read(&header.replacen(marker, "", 1)).is_err());
                }
            }
            assert!(read(&old.replace("#[macro_use]", "#[macro_use(other)]")).is_err());
            assert!(read(&old.replace("#[macro_use]", "")).is_err());
        }
    }
}

#[test]
fn expanded_package_binary_and_library_can_share_a_crate_name() {
    use cverif::rust::project::use_expanded;
    use std::fs;
    let dir = fixture("rust-expanded-same-name");
    fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let lib = dir.join("lib.rs");
    let app = dir.join("bin.expanded.rs");
    let dep = dir.join("lib.expanded.rs");
    let messages = [
        artifact(&main, "sensor", "sensor", "bin"),
        artifact(&lib, "sensor", "sensor", "lib"),
    ]
    .join("\n")
    .replace(r#""kind":["#, r#""edition":"2024","kind":["#);
    for p in [&main, &lib] {
        fs::write(p, "#![no_std]\n#[derive(Generated)] struct X;").unwrap();
    }
    fs::write(
        &app,
        format!("{PRELUDE}#[unsafe(no_mangle)] pub fn f()->u32 {{ sensor::value() }}"),
    )
    .unwrap();
    fs::write(&dep, format!("{PRELUDE}pub fn value()->u32 {{ 7 }}")).unwrap();
    for binary_first in [false, true] {
        let mut opts = cverif::c::Options::default();
        opts.rust_targets = parse(&messages, &opts.rust, Some("sensor")).unwrap();
        let targets = &mut opts.rust_targets;
        assert!(use_expanded(targets, "sensor", &app).unwrap_err().contains("ambiguous"));
        assert!(use_expanded(targets, "other.rs", &app).is_err());
        let mut roots = [(&lib, &dep), (&main, &app)];
        if binary_first {
            roots.reverse();
        }
        for (root, expansion) in roots {
            use_expanded(targets, root.to_str().unwrap(), expansion).unwrap();
            assert!(
                use_expanded(targets, root.to_str().unwrap(), expansion)
                    .unwrap_err()
                    .contains("duplicate")
            );
        }
        let paths: Vec<_> = targets.iter().map(|t| t.path.clone()).collect();
        assert_eq!(paths, [dep.canonicalize().unwrap(), app.canonicalize().unwrap()]);
        assert_eq!(
            targets[1].dependencies().collect::<Vec<_>>(),
            [("sensor", paths[0].as_path())]
        );
        let prog = cverif::c::parse_files(&paths, &opts).unwrap();
        let img = cverif::image::Image::from_raw(&[7, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        let report = cverif::verify::verify(&prog, &img, &Default::default());
        assert_eq!(report.funcs.len(), 1, "{report:?}");
        let f = &report.funcs[0];
        assert_eq!(f.name, "f");
        assert_eq!(f.status, cverif::verify::Status::Proved, "{f:?}");
        let wrong = cverif::image::Image::from_raw(&[8, 0x20, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        let report = cverif::verify::verify(&prog, &wrong, &Default::default());
        assert!(matches!(report.funcs[0].status, cverif::verify::Status::Mismatch(_)));
    }
}

#[test]
fn expanded_dependency_keeps_generated_code_and_renames() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    use std::{fs, process::Command};
    let dir = fixture("rust-expanded-dependency");
    fs::create_dir_all(&dir).unwrap();
    let helper = dir.join("helper.rs");
    let app = dir.join("app.rs");
    let printed = dir.join("expanded.rs");
    let messages = [
        artifact(&app, "firmware", "sensor", "bin"),
        artifact(&helper, "math@1", "actual_math", "lib"),
    ]
    .join("\n")
    .replace(r#""kind":["#, r#""edition":"2024","kind":["#);
    fs::write(
        &app,
        r#"#![no_std]
        #[unsafe(no_mangle)] pub fn f(x:u32)->u32 { math::adjust(x) }"#,
    )
    .unwrap();
    fs::write(&helper, "#![no_std]\n#[derive(Adjust)] struct Step;").unwrap();
    let source = format!(
        "{PRELUDE}{}",
        r#"
        #[repr(C)] struct Step { n:u32 }
        #[automatically_derived]
        impl Step {
            #[coverage(off)]
            fn next(&self) -> u32 { self.n.wrapping_add(1) }
        }
        pub fn adjust(x:u32)->u32 { Step { n:x }.next() }
        #[repr(C)] struct Guard { p:*mut u32 }
        #[automatically_derived]
        impl Drop for Guard { fn drop(&mut self) { unsafe { *self.p = 7; } } }
        #[unsafe(no_mangle)] pub fn release(x:&mut u32){let _g=Guard{p:x as *mut u32};}
    "#
    );
    fs::write(&printed, &source).unwrap();
    let mut opts = c::Options::default();
    opts.rust_targets = parse_with_metadata(&messages, Some(GRAPH), &opts.rust, Some("sensor")).unwrap();
    assert!(c::parse_files(&[helper.clone(), app.clone()], &opts).is_err());
    cverif::rust::project::use_expanded(&mut opts.rust_targets, "actual_math", &printed).unwrap();
    let paths = opts.rust_targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
    let image = dir.join("image.bin");
    let names = dir.join("image.sym");
    let code = [1, 0x30, 0x70, 0x47, 7, 0x21, 1, 0x60, 0x70, 0x47];
    let syms = "00001000 T f\n00001004 T release\n";
    let i = Image::from_raw(&code, 0x1000, syms).unwrap();
    let check = |text: &str| {
        fs::write(&printed, text).unwrap();
        let p = c::parse_files(&paths, &opts).unwrap();
        let mut report = verify(&p, &i, &Default::default());
        report.funcs.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(report.source_assumptions[0].0, "Rust expansion actual_math");
        assert_eq!(report.funcs.len(), 2);
        report.funcs.into_iter().map(|f| f.status).collect::<Vec<_>>()
    };
    assert!(matches!(
        check(&source.replace("add(1)", "add(2)")).as_slice(),
        [Status::Mismatch(_), Status::Proved]
    ));
    assert!(matches!(
        check(&source.replace("= 7;", "= 9;")).as_slice(),
        [Status::Proved, Status::Mismatch(_)]
    ));
    assert_eq!(check(&source), [Status::Proved, Status::Proved]);
    fs::write(&image, code).unwrap();
    fs::write(&names, syms).unwrap();
    fs::write(dir.join("messages"), messages).unwrap();
    fs::write(dir.join("metadata"), GRAPH).unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_cverif"))
            .current_dir(&dir)
            .args([
                "image.bin",
                "--base",
                "1000",
                "--symbols",
                "image.sym",
                "--cargo-messages",
                "messages",
                "--cargo-metadata",
                "metadata",
                "--cargo-crate",
                "sensor",
                "--rust-expanded",
                "actual_math=expanded.rs",
                "--json",
                "report.json",
            ])
            .output()
            .unwrap()
    };
    let output = run();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json = fs::read_to_string(dir.join("report.json")).unwrap();
    for needle in [
        "Rust expansion actual_math",
        "expanded.rs",
        "helper.rs",
        "macro hygiene",
    ] {
        assert!(text.contains(needle) && json.contains(needle), "{text}\n{json}");
    }
    for bad in [
        source.replace("rust_2024", "rust_2018"),
        source.replace("core::prelude", "other::prelude"),
        source.replace("#![no_std]", ""),
        source.replace("automatically_derived", "another_macro"),
        source.replace("coverage(off)", "coverage(something)"),
        format!("{source} mod helper;"),
        format!(r#"{source} include!("app.rs");"#),
        source.replace(PRELUDE, ""),
    ] {
        fs::write(&printed, &bad).unwrap();
        let out = run();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && err.contains("cannot read requested expanded source"),
            "{err}\n{bad}"
        );
    }
}

#[test]
fn expanded_roots_select_exactly_one_cargo_instance() {
    use cverif::rust::project::use_expanded;
    use std::fs;
    let dir = fixture("rust-expanded-instances");
    fs::create_dir_all(&dir).unwrap();
    let first = dir.join("first.rs");
    let second = dir.join("second.rs");
    let printed = dir.join("expanded.rs");
    let messages = [
        artifact(&first, "one", "widget", "lib"),
        artifact(&second, "two", "widget", "lib"),
    ]
    .join("\n");
    for path in [&first, &second, &printed] {
        fs::write(path, PRELUDE).unwrap();
    }
    let mut opts = cverif::c::Options::default();
    opts.rust_targets = parse(
        &messages.replace(r#""kind":["#, r#""edition":"2024","kind":["#),
        &opts.rust,
        None,
    )
    .unwrap();
    fs::write(&first, "#[derive(Generated)] struct Data;").unwrap();
    let refusal = cverif::c::parse_files(std::slice::from_ref(&first), &opts)
        .err()
        .unwrap();
    assert!(
        refusal.contains("matching expansion of 'widget_p1' with --rust-expanded"),
        "{refusal}"
    );
    let targets = &mut opts.rust_targets;
    assert!(use_expanded(targets, "missing", &printed).is_err());
    assert!(
        use_expanded(targets, "widget", &printed)
            .unwrap_err()
            .contains("ambiguous")
    );
    assert!(use_expanded(targets, "widget_p1", &second).is_err());
    assert!(use_expanded(targets, "widget_p1", &dir.join("absent.rs")).is_err());
    use_expanded(targets, "widget_p1", &printed).unwrap();
    assert!(use_expanded(targets, "widget_p1", &printed).is_err());
    assert!(use_expanded(targets, "widget_p2", &printed).is_err());
    let expanded = printed.canonicalize().unwrap();
    for paths in [
        vec![expanded.clone(), first],
        vec![expanded.clone(), expanded.clone()],
        vec![second.clone()],
    ] {
        assert!(cverif::c::parse_files_lenient(&paths, &opts).is_err());
    }

    // The instance label selects which expansion to read. rustc still
    // compiles both libraries with --crate-name widget.
    fs::write(&second, "pub fn step() -> u32 { 2 }").unwrap();
    let paths = [expanded, second];
    fs::write(&printed, format!("{PRELUDE}#[derive(Generated)] struct Data;")).unwrap();
    let refusal = cverif::c::parse_files(&paths, &opts).err().unwrap();
    assert!(
        refusal.contains("unexpanded Rust derive") && !refusal.contains("--rust-expanded"),
        "{refusal}"
    );
    let source = |name: &str| {
        let attr = format!(r#"#![crate_name = "{name}"]"#);
        format!(
            "{}pub fn step() -> u32 {{ 1 }}",
            PRELUDE.replace("#![deny(unused_imports)]", &attr)
        )
    };
    fs::write(&printed, source("widget")).unwrap();
    let p = cverif::c::parse_files(&paths, &opts).unwrap();
    assert!(p.funcs.iter().any(|f| &*f.name == "widget_p1::step"));
    assert!(p.funcs.iter().any(|f| &*f.name == "widget_p2::step"));
    for wrong in ["widget_p1", "other"] {
        fs::write(&printed, source(wrong)).unwrap();
        assert!(
            cverif::c::parse_files_lenient(&paths, &opts)
                .is_err_and(|why| why.contains("configured crate name differs from #![crate_name]")),
            "{wrong}"
        );
    }
}

const DEPENDENCY_TARGET: &str = "thumbv7em-none-eabi";

fn rustc_dependency_dir(label: &str) -> Option<PathBuf> {
    let libdir = std::process::Command::new("rustc")
        .args(["--target", DEPENDENCY_TARGET, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        eprintln!("skipping generic dependency: install the {DEPENDENCY_TARGET} target");
        return None;
    }
    let dir = fixture(&format!("cargo-{label}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    Some(dir)
}

fn rustc_dependency_image(dir: &Path, kind: &str) -> (cverif::image::Image, cverif::c::Options, Vec<PathBuf>) {
    use std::{fs, process::Command};
    let root = dir.join("app.rs");
    let helper = dir.join("helper.rs");
    let archive = dir.join("libactual_math.rlib");
    let object = dir.join("app.o");
    for (path, output, name, crate_type) in [
        (&helper, &archive, "actual_math", "lib"),
        (&root, &object, "sensor", kind),
    ] {
        let mut rustc = Command::new("rustc");
        rustc.args([
            "--target",
            DEPENDENCY_TARGET,
            "--edition=2024",
            "--crate-name",
            name,
            "--crate-type",
            crate_type,
            "-O",
            "-Cpanic=abort",
            "-Csymbol-mangling-version=v0",
        ]);
        if path == &root {
            rustc
                .args(["--emit=obj", "--extern"])
                .arg(format!("math={}", archive.display()));
        }
        let out = rustc.arg(path).arg("-o").arg(output).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    let image = cverif::image::Image::from_elf(&fs::read(object).unwrap()).unwrap();
    let messages = [
        artifact(&root, "firmware", "sensor", kind),
        artifact(&helper, "math@1", "actual_math", "lib"),
    ]
    .join("\n")
    .replace(r#""kind":["#, r#""edition":"2024","kind":["#);
    let mut opts = cverif::c::Options::default();
    opts.rust_targets = parse_with_metadata(&messages, Some(GRAPH), &opts.rust, Some("sensor")).unwrap();
    let paths: Vec<_> = opts.rust_targets.iter().map(|t| t.path.clone()).collect();
    (image, opts, paths)
}

#[test]
fn rustc_dependency_generics_use_the_defining_module() {
    use cverif::verify::{Status, verify};
    use std::fs;
    let Some(dir) = rustc_dependency_dir("generic") else {
        return;
    };
    let root = dir.join("app.rs");
    let helper = dir.join("helper.rs");
    let outlined = r#"#![no_std]
        mod ops {
            const BASE: u32 = 9;
            #[inline(always)]
            fn adjust(x:u32) -> u32 { x.wrapping_add(BASE) }
            #[inline(never)]
            fn bias<const N:u32>(x:u32)->u32 { adjust(x).wrapping_add(N) }
            #[inline(always)]
            pub fn offset<const N:u32>(x:u32)->u32 { bias::<N>(x) }
            #[inline(always)]
            pub fn peek<T:AsRef<[u8]>>(input:T) -> u8 {
                let view = input.as_ref();
                if view.is_empty() { 0 } else { view[0] }
            }
            #[inline(always)]
            fn length<T:AsRef<[u8]>>(bytes:T)->usize {
                bytes.as_ref().len()
            }
            #[inline(never)]
            pub fn count<T>(input:T)->usize where T:core::convert::AsRef<[u8]> {
                let shared = input.as_ref();
                length(shared).wrapping_add(1)
            }
        }
        pub use ops::{offset, peek, count};
    "#;
    let source = outlined.replace("never", "always");
    fs::write(&helper, &source).unwrap();
    let app = r#"#![no_std]
        use math::offset as shift;
        const BASE:u32=5;
        fn adjust(x:u32)->u32 { x.wrapping_add(3) }
        #[repr(C)] pub struct Buffer { data:[u8;4] }
        impl AsRef<[u8]> for Buffer {
            #[inline(always)]
            fn as_ref(&self)->&[u8] { &self.data }
        }
        #[unsafe(no_mangle)] pub fn constant(x:u32)->u32 { shift::<BASE>(x) }
        #[unsafe(no_mangle)] pub fn lookup(x:&[u8])->u8 { math::peek(x) }
        #[unsafe(no_mangle)] pub fn through_method(x:&Buffer)->u8 {
            let bytes=x.as_ref();
            math::peek(bytes)
        }
        #[unsafe(no_mangle)] pub fn length(x:&mut [u8])->usize { math::count(x) }
    "#;
    fs::write(&root, app).unwrap();
    let (image, opts, paths) = rustc_dependency_image(&dir, "lib");
    let check = |lib: &str, changed: bool| {
        fs::write(&helper, lib).unwrap();
        let p = cverif::c::parse_files(&paths, &opts).unwrap();
        let problems: Vec<_> = p
            .funcs
            .iter()
            .filter_map(|f| f.unsupported.as_ref().map(|s| (&f.name, s)))
            .collect();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            p.funcs
                .iter()
                .filter(|f| &*f.name == "actual_math::ops::peek::<&[u8]>")
                .count(),
            1
        );
        // AsRef on &mut [u8] returns a shared slice, even through a local.
        assert!(p.funcs.iter().any(|f| &*f.name == "actual_math::ops::length::<&[u8]>"));
        let report = verify(&p, &image, &Default::default());
        assert_eq!(report.funcs.len(), 4, "{report:?}");
        for f in report.funcs {
            if changed {
                assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
            } else {
                assert_eq!(f.status, Status::Proved, "{f:?}");
            }
        }
    };
    check(&source, false);
    check(
        &source
            .replace("= 9", "= 11")
            .replace("view[0]", "view[0] ^ 1")
            .replace("wrapping_add(1)", "wrapping_add(2)"),
        true,
    );

    // Force two outlined specializations. One is private and reached
    // through another generic. Both use the caller's crate in the v0
    // suffix even though their definitions belong to actual_math.
    fs::write(&helper, outlined).unwrap();
    let (image, _, _) = rustc_dependency_image(&dir, "lib");
    let p = cverif::c::parse_files(&paths, &opts).unwrap();
    let report = verify(&p, &image, &Default::default());
    assert_eq!(report.funcs.len(), 6, "{report:?}");
    for f in &report.funcs {
        assert_eq!(f.status, Status::Proved, "{f:?}");
        assert!(f.unconditional, "{f:?}");
    }
    // The caller must still be matched to its actual source body.
    let mut foreign = image.clone();
    for symbol in &mut foreign.symbols {
        symbol.name = symbol.name.replace("6sensor", "6unused");
    }
    let report = verify(&p, &foreign, &Default::default());
    assert_eq!(report.funcs.len(), 4, "{report:?}");
    for name in ["length", "constant"] {
        let f = report.funcs.iter().find(|f| f.name == name).unwrap();
        assert_ne!(f.status, Status::Proved, "{f:?}");
    }
    fs::write(
        &helper,
        outlined
            .replace("= 9", "= 11")
            .replace("wrapping_add(1)", "wrapping_add(2)"),
    )
    .unwrap();
    let p = cverif::c::parse_files(&paths, &opts).unwrap();
    let report = verify(&p, &image, &Default::default());
    for name in ["actual_math::ops::count::<&mut [u8]>", "actual_math::ops::bias::<5u32>"] {
        let f = report.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rustc_local_dependency_specialization_requires_all_callers() {
    use cverif::verify::{Options, Status, verify};
    use std::fs;

    let Some(dir) = rustc_dependency_dir("local-specialization") else {
        return;
    };
    // A binary crate keeps the specialization local. Put the panic
    // handler in the dependency so the object has only these three entries.
    let helper = dir.join("helper.rs");
    let library = r#"#![no_std]
        #[panic_handler] fn panic(_: &core::panic::PanicInfo) -> ! { loop {} }
        #[inline(never)]
        pub fn aux<T: AsRef<[u8]>>(x:T, n:usize) -> usize {
            x.as_ref().len().wrapping_add(n)
        }
    "#;
    fs::write(&helper, library).unwrap();
    let app = r#"#![no_std]
        #![no_main]
        #[unsafe(no_mangle)] pub fn first(x:&[u8])->usize { math::aux(x,7).wrapping_add(2) }
        #[unsafe(no_mangle)] pub fn second(x:&[u8])->usize { math::aux(x,7) ^ 1 }
    "#;
    fs::write(dir.join("app.rs"), app).unwrap();
    let (image, opts, paths) = rustc_dependency_image(&dir, "bin");
    let program = cverif::c::parse_files(&paths, &opts).unwrap();
    let name = "actual_math::aux::<&[u8]>";
    let aux = image.symbols.iter().find(|s| s.name.contains("3aux")).unwrap();
    assert!(image.relocatable && !aux.global);
    assert_ne!(image.func("first").unwrap().addr, image.func("second").unwrap().addr);
    assert_eq!(
        image
            .meta
            .relocs
            .iter()
            .filter(|r| r.in_code && r.rtype == 10 && r.symbol == aux.name)
            .count(),
        2,
        "expected two direct R_ARM_THM_CALL relocations to {aux:?}"
    );

    // rustc folds the constant 7 into the callee and passes just the
    // length. Checking the source signature in isolation must still fail.
    for caller in [None, Some("first"), Some("second")] {
        let mut options = Options::default();
        options.only.push(name.into());
        options.only.extend(caller.map(String::from));
        let report = verify(&program, &image, &options);
        assert_eq!(report.funcs.len(), options.only.len(), "{report:?}");
        let result = report.funcs.iter().find(|f| f.name == name).unwrap();
        assert!(matches!(result.status, Status::Mismatch(_)), "{result:?}");
        assert!(result.given.is_none());
    }

    let mut exported = image.clone();
    exported.symbols.iter_mut().find(|s| s.name == aux.name).unwrap().global = true;
    let report = verify(&program, &exported, &Default::default());
    let result = report.funcs.iter().find(|f| f.name == name).unwrap();
    assert!(matches!(result.status, Status::Mismatch(_)), "{result:?}");
    assert!(result.given.is_none());

    // The first caller still agrees when the second passes a different
    // constant. One successful replay cannot establish the helper.
    fs::write(dir.join("app.rs"), app.replace("x,7) ^", "x,8) ^")).unwrap();
    let changed = cverif::c::parse_files(&paths, &opts).unwrap();
    let report = verify(&changed, &image, &Default::default());
    for entry in ["first", "second", name] {
        let f = report.funcs.iter().find(|f| f.name == entry).unwrap();
        if entry == "first" {
            assert_eq!(f.status, Status::Proved, "{f:?}");
        } else {
            assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
            assert!(f.given.is_none());
        }
    }

    fs::write(dir.join("app.rs"), app).unwrap();
    fs::write(&helper, library.replace("wrapping_add", "wrapping_sub")).unwrap();
    let changed = cverif::c::parse_files(&paths, &opts).unwrap();
    let report = verify(&changed, &image, &Default::default());
    assert_eq!(report.funcs.len(), 3);
    for f in &report.funcs {
        assert!(matches!(f.status, Status::Mismatch(_)), "{f:?}");
        assert!(f.given.is_none());
    }
    fs::remove_dir_all(dir).unwrap();

    let report = verify(&program, &image, &Default::default());
    assert_eq!(report.funcs.len(), 3);
    for f in &report.funcs {
        assert_eq!(f.status, Status::Proved, "{f:?}");
    }
    let result = report.funcs.iter().find(|f| f.name == name).unwrap();
    assert!(
        result
            .given
            .as_deref()
            .is_some_and(|g| g.starts_with("as called from first, second:")),
        "{result:?}"
    );
    for caller in ["first", "second"] {
        assert!(result.modulo.iter().any(|(f, _)| f == caller), "{result:?}");
    }
}

#[test]
fn dependency_generics_follow_reexports_and_check_bounds() {
    use cverif::verify::{Status, verify};
    use std::fs;
    let dir = fixture("cargo-generic-reexport");
    fs::create_dir_all(&dir).unwrap();
    let root = dir.join("app.rs");
    let library = dir.join("lib.rs");
    let facade = dir.join("facade.rs");
    let messages = [
        artifact(&root, "firmware", "sensor", "lib"),
        artifact(&library, "math@1", "actual_math", "lib"),
        artifact(&facade, "shim", "shim", "lib"),
    ]
    .join("\n")
    .replace(r#""kind":["#, r#""edition":"2024","kind":["#);
    let graph = r#"{"resolve":{"nodes":[
        {"id":"firmware","deps":[{"name":"api","pkg":"shim","dep_kinds":[{"kind":null}]}]},
        {"id":"shim","deps":[{"name":"math","pkg":"math@1","dep_kinds":[{"kind":null}]}]},
        {"id":"math@1","deps":[]}
    ]}}"#;
    fs::write(
        &facade,
        "pub use math::size as length; pub fn again(x:&[u8])->usize { length(x) }",
    )
    .unwrap();
    fs::write(
        &root,
        "#[unsafe(no_mangle)] pub fn test(x:&[u8])->usize { api::length::<&[u8]>(x) }",
    )
    .unwrap();
    let mut opts = cverif::c::Options::default();
    opts.rust_targets = parse_with_metadata(&messages, Some(graph), &opts.rust, Some("sensor")).unwrap();
    let paths: Vec<_> = opts.rust_targets.iter().map(|t| t.path.clone()).collect();
    let image = cverif::image::Image::from_raw(&[8, 0x46, 0x70, 0x47], 0x1000, "00001000 T test\n").unwrap();
    let check = |source: &str| {
        fs::write(&library, source).unwrap();
        let p = cverif::c::parse_files(&paths, &opts).unwrap();
        let mut report = verify(&p, &image, &Default::default());
        let status = report.funcs.remove(0).status;
        if status == Status::Proved {
            assert_eq!(
                p.funcs
                    .iter()
                    .filter(|f| &*f.name == "actual_math::size::<&[u8]>")
                    .count(),
                1
            );
        }
        status
    };
    let source = "pub fn size<T:AsRef<[u8]>>(input:T)->usize { input.as_ref().len() }";
    assert_eq!(check(source), Status::Proved);
    for bad in [
        source.replace("[u8]", "[u16]"),
        source.replace(":AsRef<[u8]>", ""),
        format!("pub trait AsRef<T:?Sized> {{fn as_ref(&self)->&T;}} {source}"),
        source.replace("AsRef", "AsMut"),
    ] {
        let status = check(&bad);
        assert!(matches!(status, Status::Unsupported(_)), "{bad}: {status:?}");
    }

    // The shim requests size first. The other caller reuses the same
    // specialization, including its nested generic body.
    fs::write(
        &library,
        format!("{source} fn inner<T:AsRef<[u8]>>(input:T)->usize {{ input.as_ref().len() }}").replacen(
            "input.as_ref().len()",
            "inner(input)",
            1,
        ),
    )
    .unwrap();
    let p = cverif::c::parse_files(&paths, &opts).unwrap();
    assert_eq!(
        p.funcs
            .iter()
            .filter(|f| &*f.name == "actual_math::inner::<&[u8]>")
            .count(),
        1
    );
    for (suffix, valid) in [("C4shim", true), ("C6sensor", true), ("C6unused", false)] {
        let symbol = format!("00001000 T _RINvC11actual_math5innerRShE{suffix}\n");
        let body = cverif::image::Image::from_raw(&[8, 0x46, 0x70, 0x47], 0x1000, &symbol).unwrap();
        let report = verify(&p, &body, &Default::default());
        if valid {
            assert_eq!(report.funcs.len(), 1, "{suffix}: {report:?}");
            assert_eq!(report.funcs[0].status, Status::Proved, "{suffix}: {report:?}");
        } else {
            assert!(report.funcs.is_empty(), "{suffix}: {report:?}");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shared_generic_module_keeps_each_cargo_root() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    use std::fs;

    let dir = fixture("cargo-shared-generic");
    fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let lib = dir.join("lib.rs");
    let messages = [
        artifact(&main, "sensor", "sensor", "bin"),
        artifact(&lib, "sensor", "sensor", "lib"),
    ]
    .join("\n")
    .replace(r#""kind":["#, r#""edition":"2024","kind":["#);
    fs::write(
        dir.join("shared.rs"),
        "pub fn read<const ADD:u32>() -> u32 { crate::BASE.wrapping_add(ADD) }",
    )
    .unwrap();
    for (path, name, base) in [(&lib, "from_lib", 1), (&main, "from_bin", 2)] {
        fs::write(
            path,
            format!(
                "mod shared; const BASE:u32={base};
             #[unsafe(no_mangle)] pub fn {name}() -> u32 {{ shared::read::<5>() }}"
            ),
        )
        .unwrap();
    }
    let mut opts = c::Options::default();
    opts.rust_targets = parse(&messages, &opts.rust, Some("sensor")).unwrap();
    let paths: Vec<_> = opts.rust_targets.iter().map(|t| t.path.clone()).collect();
    let p = c::parse_files(&paths, &opts).unwrap();
    let check = |b| {
        let image = Image::from_raw(
            &[6, 0x20, 0x70, 0x47, b, 0x20, 0x70, 0x47],
            0x1000,
            "00001000 T from_lib\n00001004 T from_bin\n",
        )
        .unwrap();
        let report = verify(&p, &image, &Default::default());
        let status = |name| report.funcs.iter().find(|f| f.name == name).unwrap().status.clone();
        assert_eq!(status("from_lib"), Status::Proved);
        status("from_bin")
    };
    assert_eq!(check(7), Status::Proved);
    assert!(matches!(check(6), Status::Mismatch(_)));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dependency_generics_distinguish_different_callers_types() {
    use cverif::{
        c,
        image::Image,
        verify::{Status, verify},
    };
    use std::fs;

    let dir = fixture("cargo-generic-type-identity");
    fs::create_dir_all(&dir).unwrap();
    let main = dir.join("main.rs");
    let mid = dir.join("mid.rs");
    let lib = dir.join("lib.rs");
    let messages = [
        artifact(&main, "app", "app", "bin"),
        artifact(&mid, "mid", "mid", "lib"),
        artifact(&lib, "measure", "measure", "lib"),
    ]
    .join("\n")
    .replace(r#""kind":["#, r#""edition":"2024","kind":["#);
    let graph = r#"{"resolve":{"nodes":[
        {"id":"app","deps":[{"name":"measure","pkg":"measure","dep_kinds":[{"kind":null}]},
                            {"name":"mid","pkg":"mid","dep_kinds":[{"kind":null}]}]},
        {"id":"mid","deps":[{"name":"measure","pkg":"measure","dep_kinds":[{"kind":null}]}]},
        {"id":"measure","deps":[]}
    ]}}"#;
    fs::write(&lib, "pub fn width<T>() -> usize { core::mem::size_of::<T>() }").unwrap();
    for (path, name, ty) in [(&mid, "small", "u8"), (&main, "big", "u32")] {
        fs::write(
            path,
            format!(
                "#[repr(C)] struct Word {{ x: {ty} }}
             #[unsafe(no_mangle)] pub fn {name}() -> usize {{ measure::width::<Word>() }}"
            ),
        )
        .unwrap();
    }
    let mut opts = c::Options::default();
    opts.rust_targets = parse_with_metadata(&messages, Some(graph), &opts.rust, Some("app")).unwrap();
    let paths: Vec<_> = opts.rust_targets.iter().map(|t| t.path.clone()).collect();
    let p = c::parse_files(&paths, &opts).unwrap();
    let image = Image::from_raw(
        &[1, 0x20, 0x70, 0x47, 4, 0x20, 0x70, 0x47],
        0x1000,
        "00001000 T small\n00001004 T big\n",
    )
    .unwrap();
    let report = verify(&p, &image, &Default::default());
    assert_eq!(report.funcs.len(), 2);
    for f in report.funcs {
        assert_eq!(f.status, Status::Proved, "{f:?}");
    }
    fs::remove_dir_all(dir).unwrap();
}
