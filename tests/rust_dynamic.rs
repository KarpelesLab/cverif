use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_dynamic_dispatch() {
    rust_source::check_fixture("rust_dynamic", 6);
}

fn check(src: &str) -> cverif::verify::Report {
    let p = cverif::rust::parse_text("dynamic.rs", src).unwrap();
    // ldr r3,[r1,#12] ; mov r1,r2 ; bx r3
    let i = Image::from_raw(&[0xcb, 0x68, 0x11, 0x46, 0x18, 0x47], 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default())
}

#[test]
fn vtable_slot_and_input_are_observable() {
    let src = "trait T {fn a(&self,x:u32)->u32; fn b(&self,x:u32)->u32;}
        #[no_mangle] pub fn f(t:&dyn T,x:u32)->u32 { t.a(x) }";
    let r = check(src);
    assert_eq!(r.funcs[0].status, Status::Proved);
    assert!(r.funcs[0].assumes.iter().any(|s| s.contains("vtable")));
    for wrong in ["t.b(x)", "t.a(x ^ 1)"] {
        assert!(matches!(
            check(&src.replace("t.a(x)", wrong)).funcs[0].status,
            Status::Mismatch(_)
        ));
    }
    for other in [
        src.replace("trait T {", "trait T: Base {"),
        src.replace("fn b", "fn extra<X>(&self,x:X); fn b"),
        src.replace("fn b", "type Item; fn b"),
    ] {
        assert!(matches!(check(&other).funcs[0].status, Status::Unsupported(_)));
    }
}
