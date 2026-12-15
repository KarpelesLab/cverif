use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_poll() {
    rust_source::check_fixture("rust_poll", 4);
}

fn check(src: &str) -> Status {
    let p = cverif::rust::parse_text("futures.rs", src).unwrap();
    let i = Image::from_raw(&[0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn ready_and_pending_are_distinct() {
    let src = "use std::task::Poll as P; #[no_mangle] pub fn f(x:u32)->u32 {
        let p = if x == 3 { P::Pending } else { P::Ready(x) };
        if let P::Ready(y) = p { y } else { 3 }
    }";
    assert_eq!(check(src), Status::Proved);
    assert!(matches!(
        check(&src.replace("else { 3 }", "else { 4 }")),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        check(&src.replace("if let P::Ready", "if let Some")),
        Status::Unsupported(_)
    ));
}

#[test]
fn unknown_poll_path_is_never_standard() {
    let src = "use other::task::Poll; #[no_mangle] pub fn f(x:u32)->u32 {
        if let Poll::Ready(y) = Poll::Ready(x) { y } else { 1 }
    }";
    assert!(matches!(check(src), Status::Unsupported(_)));
}
