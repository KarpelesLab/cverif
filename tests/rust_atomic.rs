use cverif::image::Image;
use cverif::verify::{Status, verify};
#[path = "support/rust_source.rs"]
mod rust_source;

#[test]
fn rustc_atomic_accesses_and_barriers() {
    rust_source::check_fixture("rust_atomic", 25);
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

#[test]
fn compare_exchange_checks_both_outcomes_and_their_barriers() {
    let src = "use core::sync::atomic::{AtomicU32, Ordering};
        #[no_mangle] pub fn f(x:&AtomicU32, old:u32, new:u32)->Result<u32,u32> {
            x.compare_exchange(old,new,Ordering::AcqRel,Ordering::Acquire)
        }";
    // rustc Thumb output for the function above. The success and
    // failure paths have separate DMBs following the comparison.
    let code = [
        0xb580u16, 0x466f, 0x468c, 0xe850, 0x1f00, 0x4561, 0xd108, 0xf3bf, 0x8f5f, 0xe840, 0x2300, 0xb15b, 0xe850,
        0x1f00, 0x4561, 0xd0f8, 0x2000, 0xf3bf, 0x8f2f, 0xf080, 0x0001, 0xf3bf, 0x8f5f, 0xbd80, 0x2001, 0xf080, 0x0001,
        0xf3bf, 0x8f5f, 0xbd80,
    ];
    let run = |s: &str, words: &[u16]| {
        let bytes: Vec<_> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let mut image = Image::from_raw(&bytes, 0x1000, "00001000 T f\n").unwrap();
        image.profile = image.profile.declared(Some("cortex-m4"), None).unwrap();
        let p = cverif::rust::parse_text("cas.rs", s).unwrap();
        verify(&p, &image, &Default::default()).funcs.remove(0).status
    };
    assert_eq!(run(src, &code), Status::Proved);
    for index in [7, 21, 27] {
        let mut missing = code;
        missing[index..index + 2].fill(0xbf00);
        assert!(matches!(run(src, &missing), Status::Mismatch(_)), "DMB {index}");
    }
    for wrong in [
        src.replace("old,new,", "old,new^1,"),
        src.replace("old,new,", "old^1,new,"),
    ] {
        assert!(matches!(run(&wrong, &code), Status::Mismatch(_)));
    }
    assert!(matches!(
        run(&src.replace("::Acquire", "::Release"), &code),
        Status::Unsupported(_)
    ));
}

#[test]
fn static_atomic_initializer_is_checked_separately_from_loads() {
    let src = "use core::sync::atomic::{AtomicU32,Ordering};
        #[no_mangle] static STATE:AtomicU32 = AtomicU32::new(11);
        #[no_mangle] pub fn f()->u32 { STATE.load(Ordering::Relaxed) }";
    // Returning the initializer without reading the atomic is wrong.
    let image = Image::from_raw(
        &[11, 0x20, 0x70, 0x47, 11, 0, 0, 0],
        0x1000,
        "00001000 T f\n00001004 D STATE\n",
    )
    .unwrap();
    let run = |s: &str| {
        let p = cverif::rust::parse_text("global.rs", s).unwrap();
        verify(&p, &image, &Default::default())
    };
    let result = run(src);
    assert_eq!(result.data_checked, 1);
    assert!(result.data_issues.is_empty());
    assert!(matches!(result.funcs[0].status, Status::Mismatch(_)));
    let altered = run(&src.replace("new(11)", "new(12)"));
    assert!(altered.data_issues.iter().any(|s| s.starts_with("STATE")));
    let unread = run(&src.replace("AtomicU32::new", "other::new"));
    assert!(!unread.data_unverified.is_empty());
    assert!(matches!(unread.funcs[0].status, Status::Unsupported(_)));
}
