use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_loop_values_and_control() {
    rust_source::check_fixture("rust_loops", 18);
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

#[test]
fn embedded_control_flow_stays_in_its_operand() {
    let skip = "let _ = false && { if x == 3 { return 2; } x == 4 }; x";
    assert_eq!(check(skip), Status::Proved);
    assert!(matches!(check(&skip.replace("false", "true")), Status::Mismatch(_)));
    let early = "let y = { if x == 2 { return 2; } x }; y";
    assert_eq!(check(early), Status::Proved);
    assert!(matches!(
        check(&early.replace("return 2", "return 3")),
        Status::Mismatch(_)
    ));
    let scoped = "let y = { let mut n = 0u32; while n < 2 { x ^= n; n += 1; } x }; y";
    assert!(matches!(check(scoped), Status::Mismatch(_)));
}

#[test]
fn diverging_arms_do_not_supply_a_fallback_value() {
    for body in [
        "let v = match x { 1 => return 1, _ => x }; v",
        "let v = if x == 1 { return 1; } else { x }; v",
        "let v = loop { let a = match x { 1 => break 1, _ => x }; break a }; v",
        "let f = || match x { 1 => return 1, _ => x }; f()",
    ] {
        assert_eq!(check(body), Status::Proved, "{body}");
        let changed = body.replace("return 1", "return 2").replace("break 1", "break 2");
        assert!(matches!(check(&changed), Status::Mismatch(_)), "{changed}");
    }
}
