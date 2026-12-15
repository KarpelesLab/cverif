use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_closure_calls_and_combinators() {
    rust_source::check_fixture("rust_closures", 29);
}

fn check(body: &str) -> Status {
    let src = format!("#[no_mangle] pub fn f(mut x:u32)->u32 {{ {body} }}");
    let p = cverif::rust::parse_text("closures.rs", &src).unwrap();
    let i = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn capture_at_definition_and_shadowing() {
    assert_eq!(check("let read = move || x; x = 1; read()"), Status::Proved);
    assert_eq!(check("let read = || x; let x = 1; read()"), Status::Proved);
    assert!(matches!(
        check("x = 1; let read = move || x; read()"),
        Status::Mismatch(_)
    ));
}

#[test]
fn unused_closure_is_not_invoked() {
    assert_eq!(check("Some(x).unwrap_or_else(|| 9 / x)"), Status::Proved);
    assert!(matches!(
        check("Some(x).map(|y| 9 / y).unwrap_or(0)"),
        Status::Unsupported(_)
    ));
}

#[test]
fn mutable_capture_and_move_have_different_storage() {
    assert_eq!(check("let mut f = || { x ^= 2; x }; f(); f()"), Status::Proved);
    assert!(matches!(
        check("let mut f = || { x ^= 2; x }; f(); x"),
        Status::Mismatch(_)
    ));
    assert_eq!(check("let mut f = move || { x ^= 2; x }; f(); x"), Status::Proved);
    assert_eq!(check("Some(x).map(move |v| { x ^= v; x }); x"), Status::Proved);
    assert!(matches!(
        check("Some(x).map(|v| { x ^= v; x }); x"),
        Status::Mismatch(_)
    ));
}

#[test]
fn expression_block_effects_are_conditional() {
    assert_eq!(check("let _ = false && { x = 0; true }; x"), Status::Proved);
    assert!(matches!(
        check("let _ = true && { x = 0; true }; x"),
        Status::Mismatch(_)
    ));
    assert!(matches!(check("let _ = { return 0; x }; x"), Status::Mismatch(_)));
}

#[test]
fn assignments_are_unit_values_and_blocks_can_be_receivers() {
    for body in [
        "let mut f = || x ^= 9; f(); x ^ 9",
        "let n = x ^ 9; let mut f = |y:u32| { x = y }; f(n); x ^ 9",
        "let _ = { x ^= 9 }; x ^ 9",
        "{ x ^= 9; Some(x) }.unwrap_or(0) ^ 9",
    ] {
        assert_eq!(check(body), Status::Proved, "{body}");
        assert!(
            matches!(check(&body.replacen('9', "8", 1)), Status::Mismatch(_)),
            "{body}"
        );
    }
    assert!(matches!(check("let mut f = || x = 5; f()"), Status::Unsupported(_)));
}

#[test]
fn reference_patterns_copy_the_pointed_to_value() {
    let body = "let read = |&v| v; read(&x)";
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(check(&body.replace("| v;", "| v^1;")), Status::Mismatch(_)));
}

#[test]
fn early_exit_returns_to_the_closure_caller() {
    let body = "let f = || { if x == 3 { return 4; } x }; let y = f(); if x == 3 { y - 1 } else { y }";
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(
        check(&body.replace("return 4", "return 5")),
        Status::Mismatch(_)
    ));
    let body = "let f = || -> Option<u32> { Some(x.checked_add(1)? - 1) }; f().unwrap_or(u32::MAX)";
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(check(&body.replace("u32::MAX", "0")), Status::Mismatch(_)));
    assert_eq!(check("let f = || { return x; }; f()"), Status::Proved);
}

#[test]
fn passing_a_closure_by_value_copies_move_state() {
    let moved = "let mut f = move |v:u32| { x ^= v; x }; let _ = Some(3u32).map(f); f(0u32)";
    assert_eq!(check(moved), Status::Proved);
    assert!(matches!(
        check(&moved.replace("f(0u32)", "f(1u32)")),
        Status::Mismatch(_)
    ));
    let direct = "let mut f = move |v:u32| { x ^= v; x }; f(3u32); f(0u32)";
    assert!(matches!(check(direct), Status::Mismatch(_)));
    let borrowed = "let f = |v:u32| { x ^= v; x }; let _ = Some(3u32).map(f); x";
    assert!(matches!(check(borrowed), Status::Mismatch(_)));
}

#[test]
fn tuple_patterns_snapshot_once_before_binding_the_fields() {
    let pair = "let f = |(a, _), c| (a ^ c) ^ 7; let y = x; f((x, { x ^= 7; x }), x) ^ y";
    assert_eq!(check(pair), Status::Proved);
    assert!(matches!(check(&pair.replace("x ^= 7", "x ^= 8")), Status::Mismatch(_)));
    let copied = "let f = move |(x, &y)| x ^ y; let a = x; f((0u32, &a))";
    assert_eq!(check(copied), Status::Proved);
    let annotated = "let f = |(a, b): (u32, u32)| a ^ b; f((x, 0))";
    assert_eq!(check(annotated), Status::Proved);
    let local = "let t: (u8, &u32, bool) = (1, &x, true); let f = |(_, &a, _)| a; f(t)";
    assert_eq!(check(local), Status::Proved);
    for invalid in [
        "let f = |(a,b)| a; f(x)",
        "let f = |(a,b)| a; f((x,x,x))",
        "let f = |(a,&b)| a; f((x,x))",
        "let f = |&(a,b)| a; f((x,x))",
    ] {
        assert!(matches!(check(invalid), Status::Unsupported(_)), "{invalid}");
    }
}
