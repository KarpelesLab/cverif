use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_option_and_result_callbacks() {
    rust_source::check_fixture("rust_combinators", 25);
}

fn check(body: &str) -> Status {
    let src = format!("#[no_mangle] pub fn f(mut x:u32)->u32 {{ {body} }}");
    let p = cverif::rust::parse_text("callbacks.rs", &src).unwrap();
    let i = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn execute_only_the_selected_callback() {
    let body = "let r: Result<u32,u32> = Ok(x); r.map_or_else(|e| 1 / e, |n| n)";
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(
        check(&body.replace("Ok(x)", "Err(x)")),
        Status::Unsupported(_)
    ));
    assert!(matches!(
        check(&body.replace("|n| n", "|n| n ^ 1")),
        Status::Mismatch(_)
    ));
    let body = "let r: Result<u32,u32> = Ok(x); r.map_err(|e| { x ^= e; e }); x";
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(check(&body.replace("Ok(x)", "Err(x)")), Status::Mismatch(_)));
}

#[test]
fn eager_defaults_precede_move_capture() {
    let body = "Some(7u32).map_or({ x ^= 7; x }, move |n| n ^ x)";
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(check(&body.replace("x ^= 7", "x ^= 8")), Status::Mismatch(_)));
    assert!(matches!(check("Some(x).map_or(7/x, |v| v)"), Status::Unsupported(_)));
    assert_eq!(check("Some(x).map_or_else(|| 7/x, |v| v)"), Status::Proved);
}

#[test]
fn messages_run_after_the_receiver_even_on_success() {
    let body = r#"let y = {x ^= 5; Some(x)}.expect({ x = x.wrapping_add(1); "present" });
                  y ^ 5 ^ (x ^ y.wrapping_add(1))"#;
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(
        check(&body.replacen("add(1)", "add(2)", 1)),
        Status::Mismatch(_)
    ));
    for (receiver, method, other) in [
        ("let a:Option<u32> = Some(x);", "expect", "None"),
        ("let a:Result<u32,u32> = Ok(x);", "expect", "Err(x)"),
        ("let a:Result<u32,u32> = Err(x);", "expect_err", "Ok(x)"),
    ] {
        let body = format!(r#"{receiver} a.{method}("message")"#);
        assert_eq!(check(&body), Status::Proved);
        let failure = format!(
            "{} = {other}; a.{method}(\"message\")",
            receiver.split_once(" = ").unwrap().0
        );
        assert!(matches!(check(&failure), Status::Unsupported(ref msg) if msg.contains("may panic")));
        let division = body.replace("\"message\"", "{ x = 1 / x; \"message\" }");
        assert!(matches!(check(&division), Status::Unsupported(_)));
    }
}

#[test]
fn boolean_options_distinguish_values_from_callbacks() {
    assert_eq!(check("false.then(|| 1 / x).unwrap_or(x)"), Status::Proved);
    assert!(matches!(
        check("false.then_some(1 / x).unwrap_or(x)"),
        Status::Unsupported(_)
    ));
    let body = "let a = {x ^= 3; true}.then(move || x ^ 3); a.unwrap()";
    assert_eq!(check(body), Status::Proved);
    assert!(matches!(check(&body.replace("x ^= 3", "x ^= 4")), Status::Mismatch(_)));
    assert_eq!(check("Some(x).or_else(|| Some(1 / x)).unwrap()"), Status::Proved);
    assert!(matches!(
        check("false.then_some(x).or_else(|| Some(1 / x)).unwrap()"),
        Status::Unsupported(_)
    ));
    assert_eq!(
        check("let a:Option<u32> = false.then_some({ x ^= 1; 3 }); a.unwrap_or(x ^ 1)"),
        Status::Proved
    );
}

#[test]
fn eager_and_lazy_errors_preserve_order_and_panic_paths() {
    let eager = "Some(x).ok_or({ x ^= 3; () }).unwrap()";
    assert_eq!(check(eager), Status::Proved);
    let effect = "let _ = Some(x).ok_or({ x ^= 3; () }); x ^ 3";
    assert_eq!(check(effect), Status::Proved);
    assert!(matches!(
        check(&effect.replace("ok_or(", "ok_or_else(|| ")),
        Status::Mismatch(_)
    ));
    let fallback = "Some(x).ok_or_else(|| 1/x).unwrap()";
    assert_eq!(check(fallback), Status::Proved);
    assert!(matches!(
        check(&fallback.replace("ok_or_else(|| ", "ok_or(")),
        Status::Unsupported(_)
    ));
    let missing = "false.then_some(1u32).ok_or_else(|| x).unwrap_err()";
    assert_eq!(check(missing), Status::Proved);
    assert!(matches!(
        check(&missing.replace("|| x", "|| x ^ 1")),
        Status::Mismatch(_)
    ));
}
