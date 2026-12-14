//! Crate paths refer to the source module even for exported functions.
use cverif::c::exec::bind_symbols;
use cverif::image::Image;
use cverif::verify::{Status, verify};

#[test]
fn native_symbols_require_every_module_segment() {
    let src = r#"
        mod a { pub fn add(x:u32) -> u32 { x.wrapping_add(1) } }
        mod b { pub fn add(x:u32) -> u32 { x.wrapping_add(2) } }
        pub fn add(x:u32) -> u32 { x.wrapping_add(3) }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let bind = |names: &str| {
        let i = Image::from_raw(&[1, 0x30, 0x70, 0x47, 2, 0x30, 0x70, 0x47], 0x1000, names).unwrap();
        bind_symbols(&p, &i).funcs
    };
    for symbols in [
        "1000 T _RNvNtCs5_3app1a3add\n1004 T _RNvNtCs5_3app1b3add\n",
        "1000 T _ZN3app1a3add17h0123456789abcdefE\n1004 T _ZN3app1b3add17hf123456789abcdefE\n",
    ] {
        assert_eq!(bind(symbols), [Some(0x1000), Some(0x1004), None]);
    }
    assert_eq!(
        bind("1000 T _RNvNtCs1_3app1a3add\n1004 T _RNvNtCs2_3app1a3add\n"),
        [None; 3]
    );
    assert_eq!(
        bind("1000 T _RNvNvC3app1a3add\n1004 T _RNvC3app3add\n"),
        [None, None, Some(0x1004)]
    );
}

#[test]
fn calls_follow_module_paths_and_renames() {
    let src = r#"
        use crate::math::{self as m, inner::{apply as call, sum}};
        #[no_mangle] pub extern "C" fn f(x: u32) -> u32 {
            let a = call(x);
            let b = sum(a);
            m::add(b)
        }
        pub fn add(x:u32)->u32 { x.wrapping_add(1) }
        mod math {
            #[export_name = "math_add"] pub extern "C" fn add(x:u32)->u32 { x.wrapping_add(2) }
            pub mod inner {
                use super::add as outer;
                use crate as root;
                pub use super::super::add as sum;
                pub fn apply(x:u32)->u32 {
                    let y = self::outer(x);
                    root::add(y)
                }
            }
        }
    "#;
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let check = |n| {
        let image = Image::from_raw(&[n, 0x30, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(check(6), Status::Proved);
    assert!(matches!(check(5), Status::Mismatch(_)));
}

#[test]
fn unsupported_names_never_fall_back_to_a_similar_function() {
    for (prefix, path) in [
        ("", "add"),
        ("", "crate::missing::add"),
        ("", "super::super::add"),
        ("use self::alias as add; use self::add as alias;", "add"),
        ("use missing::add;", "add"),
    ] {
        let src = format!(
            r#"
            pub fn add(x:u32) -> u32 {{ x }}
            mod m {{
                {prefix}
                #[no_mangle] pub extern "C" fn f(x:u32) -> u32 {{ {path}(x) }}
            }}
        "#
        );
        let p = cverif::rust::parse_text("demo.rs", &src).unwrap();
        assert!(p.funcs[1].unsupported.is_some(), "{src}");
    }
    for src in [
        "mod m {} mod m {}",
        "mod m { use other::f as u32; }",
        "mod m { use super::*; }",
        "mod m { use a::f; use b::f; }",
    ] {
        assert!(cverif::rust::parse_text("demo.rs", src).is_err(), "{src}");
    }
}
