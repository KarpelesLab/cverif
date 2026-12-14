use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_guard_drop_order() {
    rust_source::check_fixture("rust_drops", 9);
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

#[test]
fn generic_destructors_are_never_lost() {
    let src = r#"
        struct Unused<'a, T>(&'a mut T);
        impl<T> Drop for Unused<'_, T> { fn drop(&mut self) {} }
        #[repr(C)] struct Guard<T:Copy> { p:*mut T, value:T }
        impl<T:Copy> Drop for Guard<T> { fn drop(&mut self) { unsafe { *self.p = self.value; } } }
        #[no_mangle] pub fn f(p:*mut u32) { let _g:Guard<u32> = Guard {p,value:7}; }
    "#;
    let check = |src: &str, code: &[u8]| {
        let p = cverif::rust::parse_text("generic.rs", src).unwrap();
        let i = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &i, &Default::default()).funcs.remove(0).status
    };
    let code = &[7, 0x21, 1, 0x60, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    assert!(matches!(check(src, &[0x70, 0x47]), Status::Mismatch(_)));
    assert!(matches!(
        check(&src.replace("value:7", "value:8"), code),
        Status::Mismatch(_)
    ));
    let alias = src.replace(
        "impl<T:Copy> Drop for Guard<T>",
        "type Alias<T> = Guard<T>; impl<T:Copy> Drop for Alias<T>",
    );
    assert!(cverif::rust::parse_text("alias.rs", &alias).is_err());
}
