use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_loop_values_and_control() {
    rust_source::check_fixture("rust_loops", 28);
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
        "loop { if x == 1 { return 1; } return x; }",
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

#[test]
fn labelled_break_and_continue_choose_the_lexical_target() {
    let outer = "'a: for i in 0..2u32 { loop { if i == 1 { break 'a; } break; } x ^= i; } x";
    assert_eq!(check(outer), Status::Proved);
    assert!(matches!(
        check(&outer.replace("break 'a", "break")),
        Status::Mismatch(_)
    ));
    let step = "'a: for i in 0..2u32 { loop { if i == 0 { continue 'a; } break; } x ^= i; } x ^ 1";
    assert_eq!(check(step), Status::Proved);
    assert!(matches!(check(&step.replace("i == 0", "i == 1")), Status::Mismatch(_)));
    let shadow = "'a: { let y = 'a: { break 'a x; }; break 'a y; }";
    assert_eq!(check(shadow), Status::Proved);
    assert!(matches!(check(&shadow.replace("'a y", "'a y^1")), Status::Mismatch(_)));
    let outside = "'a: loop { let f = || { break 'a x; }; f(); }";
    assert!(matches!(check(outside), Status::Unsupported(_)));
}

#[test]
fn unit_bindings_preserve_effects_and_scope() {
    for body in [
        "let u = if x & 4 == 0 { x ^= 3; }; let () = u; if x & 4 == 0 { x ^ 3 } else { x }",
        "let u = loop { x ^= 3; break (); }; let () = u; x ^ 3",
        "let a = |u:()| -> () { return u; }; let () = a({ x ^= 3; }); x ^ 3",
        "let u = (); let f = move || u; let () = { x ^= 3; f() }; x ^ 3",
        "let u: () = match x { 0 => { x ^= 3; () }, _ => { x ^= 3; } }; let () = u; x ^ 3",
    ] {
        assert_eq!(check(body), Status::Proved, "{body}");
        let mutant = body.replacen("x ^= 3", "x ^= 2", 1);
        assert!(matches!(check(&mutant), Status::Mismatch(_)), "{mutant}");
    }
}
