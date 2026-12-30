//! A Cargo library can expose a dependency as a module without exporting
//! any macros into its own root. Keep the defining crate of each macro.
use cverif::image::Image;
use cverif::verify::{Status, verify};
use std::path::Path;

#[test]
fn macro_paths_follow_public_crate_reexports_without_direct_macro_exports() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("crate-macro-path-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let graph = r#"{"resolve":{"nodes":[
        {"id":"app","deps":[{"name":"facade","pkg":"facade","dep_kinds":[{"kind":null}]}]},
        {"id":"facade","deps":[{"name":"bridge","pkg":"bridge","dep_kinds":[{"kind":null}]}]},
        {"id":"bridge","deps":[{"name":"deep","pkg":"deep","dep_kinds":[{"kind":null}]}]},
        {"id":"deep","deps":[]}
    ]}}"#;
    let messages = ["deep", "bridge", "facade", "app"].map(|name| {
        let path = dir.join(format!("{name}.rs")).display().to_string().replace('\\', "\\\\");
        format!(r#"{{"reason":"compiler-artifact","package_id":"{name}","target":{{"kind":["lib"],"name":"{name}","src_path":"{path}","edition":"2021"}},"features":[],"profile":{{"debug_assertions":false,"test":false,"overflow_checks":false}}}}"#)
    });
    let mut opts = cverif::c::Options::default();
    opts.rust_targets =
        cverif::rust::project::parse_with_metadata(&messages.join("\n"), Some(graph), &opts.rust, Some("app")).unwrap();
    let paths = opts.rust_targets.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
    // rustc --target thumbv7em-none-eabi -C opt-level=2 for every
    // public route below. The function adds three to its argument.
    let image = Image::from_raw(&[0x80, 0xb5, 0x6f, 0x46, 3, 0x30, 0x80, 0xbd], 0x1000, "00001000 T f\n").unwrap();
    let check = |bridge: &str, facade: &str, invocation: &str, offset: u32| -> Result<Status, String> {
        let definition = r#"
            #[inline] pub fn step(x: u32) -> u32 { x.wrapping_add(OFFSET) }
            #[macro_export] macro_rules! deep { ($x:expr) => { $crate::step($x) }; }
        "#;
        std::fs::write(dir.join("deep.rs"), definition.replace("OFFSET", &offset.to_string())).unwrap();
        std::fs::write(dir.join("bridge.rs"), bridge).unwrap();
        std::fs::write(dir.join("facade.rs"), facade).unwrap();
        std::fs::write(dir.join("app.rs"), format!("mod caller {{ {invocation} }}")).unwrap();
        let program = cverif::c::parse_files(&paths, &opts)?;
        Ok(verify(&program, &image, &Default::default()).funcs.remove(0).status)
    };
    for (bridge, facade, path) in [
        ("pub use deep::deep;", "pub extern crate bridge;", "facade::bridge"),
        ("pub use deep::deep;", "pub use bridge::{self};", "facade::bridge"),
        ("pub extern crate deep;", "pub use bridge as api;", "facade::api::deep"),
        (
            "pub use deep as inner;",
            "pub mod api { pub use bridge::inner; }",
            "facade::api::inner",
        ),
    ] {
        for invocation in [
            format!("use {path}::deep as call; #[no_mangle] pub fn f(x:u32) -> u32 {{ call!(x) }}"),
            format!("#[no_mangle] pub fn f(x:u32) -> u32 {{ {path}::deep!(x) }}"),
            format!("use {path}::*; #[no_mangle] pub fn f(x:u32) -> u32 {{ deep!(x) }}"),
        ] {
            let status =
                |n| check(bridge, facade, &invocation, n).unwrap_or_else(|why| panic!("{facade} {invocation}: {why}"));
            assert_eq!(status(3), Status::Proved, "{facade} {invocation}");
            assert!(matches!(status(4), Status::Mismatch(_)), "{facade} {invocation}");
        }
    }
    // An unrelated public re-export must not expose a private route.
    for path in ["facade::hidden", "facade::api::hidden"] {
        let facade = "pub use bridge as visible; use bridge as hidden; pub mod api { use bridge as hidden; }";
        for invocation in [
            format!("use {path}::deep as call; #[no_mangle] pub fn f(x:u32) -> u32 {{ call!(x) }}"),
            format!("#[no_mangle] pub fn f(x:u32) -> u32 {{ {path}::deep!(x) }}"),
        ] {
            let status = check("pub use deep::deep;", facade, &invocation, 3);
            assert!(!matches!(status, Ok(Status::Proved)), "{invocation}");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
