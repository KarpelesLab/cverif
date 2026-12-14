use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_option_and_result_callbacks() {
    rust_source::check_fixture("rust_combinators", 12);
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
