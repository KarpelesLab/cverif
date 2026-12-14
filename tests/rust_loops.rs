use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_loop_values_and_control() {
    rust_source::check_fixture("rust_loops", 7);
}

fn check(body: &str) -> Status {
    let src = format!("#[no_mangle] pub fn f(mut x:u32)->u32 {{ {body} }}");
    let p = cverif::rust::parse_text("loops.rs", &src).unwrap();
    let i = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn every_break_value_is_checked() {
    assert_eq!(check("loop { if x == 7 { break 7; } break x }"), Status::Proved);
    assert!(matches!(
        check("loop { if x == 7 { break 8; } break x }"),
        Status::Mismatch(_)
    ));
    assert!(matches!(check("let a = loop { break x; }; a ^ 1"), Status::Mismatch(_)));
    assert!(matches!(
        check("loop { if x == 0 { break; } break x }"),
        Status::Unsupported(_)
    ));
}
