//! Read the Rust configuration used to build an object.
use cverif::c::{Options, parse_text};
use cverif::image::Image;
use cverif::verify::{Status, verify};

const CRATE: &str = r#"
#![no_std]
#![crate_name="widget"]
#[cfg(not(feature = "fast"))]
#[unsafe(no_mangle)]
pub extern "C" fn f(x: u32) -> u32 { x }

#[cfg(all(any(feature = "fast", never), target_arch="arm", not(any()),))]
#[cfg_attr(all(), inline(never), cfg_attr(feature = "fast", unsafe(export_name="f")))]
pub extern "C" fn fast_f(x: u32) -> u32 { x.wrapping_add(1) }
pub fn unchanged(x: u32) -> u32 { x }
"#;

#[test]
fn feature_selects_the_checked_definition() {
    let i = Image::from_raw(&[1, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let mut opts = Options::default();
    opts.rust.complete = true;
    opts.rust.add_cfg("target_arch = \"arm\"").unwrap();
    for fast in [false, true] {
        if fast {
            opts.rust.add_cfg("feature=\"fast\"").unwrap();
        }
        let p = parse_text("lib.rs", CRATE, &opts).unwrap();
        assert_eq!(p.funcs.len(), 2);
        assert_eq!(&*p.funcs[1].name, "widget::unchanged");
        let r = verify(&p, &i, &Default::default());
        if fast {
            assert_eq!(r.funcs[0].status, Status::Proved);
        } else {
            assert!(matches!(r.funcs[0].status, Status::Mismatch(_)));
        }
    }
}

#[test]
fn unknown_configuration_is_not_silently_disabled() {
    let mut opts = Options::default();
    opts.rust.crate_name = Some("from_cargo".into());
    let source = r#"
        #[cfg(not(test))] #[no_mangle] pub fn f(x: u32) -> u32 { x }
        pub fn g(x: u32) -> u32 { x }
    "#;
    let p = parse_text("lib.rs", source, &opts).unwrap();
    assert!(p.funcs[0].unsupported.is_some());
    assert_eq!(&*p.funcs[1].name, "from_cargo::g");
    opts.rust.add_cfg("test").unwrap();
    assert_eq!(parse_text("lib.rs", source, &opts).unwrap().funcs.len(), 1);
    for bad in ["", "a=1", "feature=\"a\" trailing", "not(test)"] {
        assert!(opts.rust.add_cfg(bad).is_err(), "{bad}");
    }
}

#[test]
fn cargo_messages_use_per_crate_features_and_profiles() {
    use std::{fs, path::Path, process::Command};
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cargo-messages");
    fs::create_dir_all(&dir).unwrap();
    let root = dir.join("lib.rs");
    fs::write(
        &root,
        CRATE
            .replace("#![crate_name=\"widget\"]", "")
            .replace("feature = \"fast\"", "all(feature = \"fast\", device)"),
    )
    .unwrap();
    let profile = r#"{"debug_assertions":false,"overflow_checks":false,"test":false}"#;
    let path = root.display().to_string().replace('\\', "\\\\");
    let messages = format!(
        r#"{{"reason":"compiler-artifact","package_id":"widget","target":{{"kind":["lib"],"name":"my-widget","src_path":"{path}"}},"features":["fast"],"profile":{profile}}}
{{"reason":"build-script-executed","package_id":"widget","cfgs":["device"]}}
{{"reason":"build-finished","success":true}}"#
    );
    let build = dir.join("build.jsonl");
    fs::write(&build, &messages).unwrap();
    let image = dir.join("image.bin");
    fs::write(&image, [1, 0x30, 0x70, 0x47, 0x70, 0x47]).unwrap();
    let names = dir.join("image.sym");
    fs::write(&names, "00001000 T f\n00001004 T _RNvC9my_widget9unchanged\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_cverif"))
        .arg(&image)
        .args(["--base", "1000", "--symbols"])
        .arg(&names)
        .arg("--cargo-messages")
        .arg(&build)
        .args(["--cargo-crate", "my_widget"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        text.contains("2 proved") && text.contains("my_widget::unchanged") && text.contains("Cargo my_widget"),
        "{text}"
    );
    let parse = |text: &str| cverif::rust::project::parse(text, &Default::default(), None);
    assert!(parse(&messages.replace("\"success\":true", "\"success\":false")).is_err());
    let other = messages.replace("\"overflow_checks\":false", "\"overflow_checks\":true");
    assert!(parse(&format!("{messages}\n{other}")).is_err());
    let mut opts = Options::default();
    opts.rust_targets = parse(&other).unwrap();
    fs::write(&root, "#[no_mangle] pub fn checked(x: u32) -> u32 { x + 1 }").unwrap();
    let p = cverif::c::parse_files(&[root], &opts).unwrap();
    // Checking now happens under each path's guards. The unchecked
    // machine code is wrong for the checked program at u32::MAX.
    assert!(p.funcs[0].unsupported.is_none());
    let img = Image::from_raw(&[1, 0x30, 0x70, 0x47], 0x1000, "00001000 T checked\n").unwrap();
    let r = verify(&p, &img, &Default::default());
    assert!(
        matches!(&r.funcs[0].status, Status::Unsupported(why) if why.contains("overflow checks")),
        "{:?}",
        r.funcs[0]
    );
}

#[test]
fn statement_cfg_selects_whole_statements_before_macro_expansion() {
    let src = r#"
        #[no_mangle] pub extern "C" fn f(x: u32) -> u32 {
            #[cfg(feature="trace")]
            {
                let _y = missing::init! { inner: { value: 2 } };
            }
            #[cfg(feature="trace")]
            missing::write(x);
            let n = x.wrapping_add(1);
            #[cfg_attr(all(), cfg(feature="trace"))]
            let n = { missing::other!(); x };
            #[cfg(feature="slow")]
            { n.wrapping_add(1) }
            #[cfg(not(feature="slow"))]
            { n }
        }
    "#;
    let image = Image::from_raw(&[1, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    let mut opts = Options::default();
    // Both undecided and enabled blocks can introduce crate-wide items.
    assert!(parse_text("lib.rs", src, &opts).is_err());
    opts.rust.complete = true;
    let check = |opts: &Options| {
        let p = parse_text("lib.rs", src, opts).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(check(&opts), Status::Proved);
    opts.rust.add_cfg("feature=\"slow\"").unwrap();
    assert!(matches!(check(&opts), Status::Mismatch(_)));
    opts.rust.add_cfg("feature=\"trace\"").unwrap();
    assert!(parse_text("lib.rs", src, &opts).is_err());
}

#[test]
fn cfg_in_macro_input_is_matched_as_written() {
    let src = r#"
        macro_rules! choose {
            (#[cfg(any())] { $x:expr }) => { $x };
            () => { 0 };
        }
        #[no_mangle] pub fn f(x: u32) -> u32 { choose!(#[cfg(any())] { x }) }
    "#;
    let p = parse_text("lib.rs", src, &Options::default()).unwrap();
    let image = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    assert_eq!(verify(&p, &image, &Default::default()).funcs[0].status, Status::Proved);
}
