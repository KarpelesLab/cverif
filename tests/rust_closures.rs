use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_closure_calls_and_combinators() {
    rust_source::check_fixture("rust_closures", 7);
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
