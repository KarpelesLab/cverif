use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_atomic_accesses_and_barriers() {
    rust_source::check_fixture("rust_atomic", 12);
}

fn check(order: &str, code: &[u8]) -> cverif::verify::Report {
    let src = format!(
        "use core::sync::atomic::{{AtomicU32,Ordering}};
        #[no_mangle] pub fn f(x:&AtomicU32)->u32 {{x.load(Ordering::{order})}}"
    );
    let p = cverif::rust::parse_text("atomic.rs", &src).unwrap();
    let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &image, &Default::default())
}

#[test]
fn acquire_needs_a_barrier_after_the_load() {
    let plain = &[0, 0x68, 0x70, 0x47];
    let barrier = &[0, 0x68, 0xbf, 0xf3, 0x5f, 0x8f, 0x70, 0x47];
    let result = check("Acquire", barrier);
    assert_eq!(result.funcs[0].status, Status::Proved);
    assert!(result.funcs[0].assumes.iter().any(|s| s.contains("single-threaded")));
    assert_eq!(check("Relaxed", plain).funcs[0].status, Status::Proved);
    assert!(matches!(check("Acquire", plain).funcs[0].status, Status::Mismatch(_)));
    assert!(matches!(
        check("Release", plain).funcs[0].status,
        Status::Unsupported(_)
    ));
    assert!(matches!(
        check("Relaxed", &[0x70, 0x47]).funcs[0].status,
        Status::Mismatch(_)
    ));
}

#[test]
fn release_barrier_precedes_the_store() {
    let src = "use core::sync::atomic::{AtomicU32,Ordering};
        #[no_mangle] pub fn f(x:&AtomicU32,v:u32) { x.store(v,Ordering::Release); }";
    let p = cverif::rust::parse_text("atomic.rs", src).unwrap();
    let run = |code: &[u8]| {
        let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(run(&[0xbf, 0xf3, 0x5f, 0x8f, 1, 0x60, 0x70, 0x47]), Status::Proved);
    assert!(matches!(run(&[1, 0x60, 0x70, 0x47]), Status::Mismatch(_)));
    assert!(matches!(
        run(&[0xbf, 0xf3, 0x5f, 0x8f, 0, 0x60, 0x70, 0x47]),
        Status::Mismatch(_)
    ));
}
