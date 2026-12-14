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
