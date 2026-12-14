use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_guard_drop_order() {
    rust_source::check_fixture("rust_drops", 6);
}

fn status(body: &str) -> Status {
    let src = format!(
        "#[repr(C)] struct Guard {{p:*mut u32,value:u32}}
        impl Drop for Guard {{fn drop(&mut self) {{unsafe {{ *self.p = self.value; }} }} }}
        #[no_mangle] pub fn f(x:&mut u32){{let p=x as *mut u32; {body}}}"
    );
    let p = cverif::rust::parse_text("guard.rs", &src).unwrap();
    // movs r1,#7 ; str r1,[r0] ; bx lr
    let i = Image::from_raw(&[7, 0x21, 1, 0x60, 0x70, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

#[test]
fn construction_order_controls_last_store() {
    let pair = "let a=Guard{p,value:7}; let b=Guard{p,value:8};";
    assert_eq!(status(pair), Status::Proved);
    assert!(matches!(
        status(&pair.replace("value:7", "value:9")),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        status("let b=Guard{p,value:8}; let a=Guard{p,value:7};"),
        Status::Mismatch(_)
    ));
    assert!(matches!(
        status("let a=Guard{p,value:7}; let b=a;"),
        Status::Unsupported(_)
    ));
    assert!(matches!(
        status("let mut a=Guard{p,value:7}; a=Guard{p,value:8};"),
        Status::Unsupported(_)
    ));
}
