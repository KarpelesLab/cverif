//! Rust side effects must be observed in source order, even when the
//! equivalent C operation leaves the order of its operands unspecified.
use cverif::image::Image;
use cverif::verify::{Status, verify};
use std::{fs, path::Path, process::Command};

fn check(src: &str, code: &[u8]) -> Status {
    let p = cverif::rust::parse_text("order.rs", src).unwrap();
    let i = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &i, &Default::default()).funcs.remove(0).status
}

const HELPERS: &str = r#"
    fn bump(p:&mut u32)->u32 { *p=(*p).wrapping_add(1); *p }
    fn pair(x:u32,y:u32)->u32 { x*10+y }
    fn index(p:&mut u32)->usize { *p=42; 0 }
"#;

#[test]
fn arguments_comparisons_and_assignment_places() {
    for (body, expected, wrong) in [
        ("pair(bump(&mut x),bump(&mut x))", 89, 98),
        ("pair(x,bump(&mut x))", 78, 88),
        ("pair(bump(&mut x),x)", 88, 87),
        ("x.saturating_add(bump(&mut x))", 15, 16),
        ("bump(&mut x).wrapping_sub(x)", 0, 1),
        ("(bump(&mut x)>bump(&mut x)) as u32", 0, 1),
        ("(bump(&mut x)>=bump(&mut x)) as u32", 0, 1),
        ("(bump(&mut x)<bump(&mut x)) as u32", 1, 0),
        ("if bump(&mut x)>0 || bump(&mut x)>0 {x} else {0}", 8, 9),
        ("if bump(&mut x)==0 && bump(&mut x)>0 {0} else {x}", 8, 9),
        ("x += bump(&mut x); x", 16, 15),
        ("let mut a=[2u32;1]; a[index(&mut x)]=x; a[0]", 7, 42),
        ("let mut a=[2u32;1]; a[index(&mut x)]+=x; a[0]", 9, 44),
        (
            "let mut a=[0u8;4]; a[index(&mut x)..].copy_from_slice(&bump(&mut x).to_le_bytes()); a[0] as u32",
            43,
            8,
        ),
    ] {
        let src = format!(r#"{HELPERS} #[no_mangle] pub extern "C" fn f()->u32 {{let mut x=7u32; {body}}}"#);
        let status = |n| check(&src, &[n, 0x20, 0x70, 0x47]);
        assert_eq!(status(expected), Status::Proved, "{body}");
        assert!(matches!(status(wrong), Status::Mismatch(_)), "{body}");
    }
}

#[test]
fn temporary_fields_are_evaluated_once_and_keep_their_own_storage() {
    let helpers = r#"
        #[derive(Clone,Copy)]
        #[repr(transparent)] struct Value(u32);
        fn next(p:&mut u32)->Value { Value(bump(p)) }
        fn both(p:&mut u32)->(u32,u32) { (bump(p),bump(p)) }
        fn set(p:&mut u32){*p=42}
    "#;
    for (body, expected, wrong) in [
        ("pair(next(&mut x).0,next(&mut x).0)", 89, 98),
        ("both(&mut x).0 + x", 17, 18),
        ("both(&mut x).1 + x", 18, 17),
        (
            "let a=Value(3); let b=Value(5); set(&mut (if x>1{a}else{b}).0); a.0",
            3,
            42,
        ),
    ] {
        let src = format!("{HELPERS} {helpers} #[no_mangle] pub fn f()->u32 {{let mut x=7u32; {body}}}");
        let status = |n| check(&src, &[n, 0x20, 0x70, 0x47]);
        assert_eq!(status(expected), Status::Proved, "{body}");
        assert!(matches!(status(wrong), Status::Mismatch(_)), "{body}");
    }
}

#[test]
fn volatile_read_order_is_part_of_the_result() {
    let src = "#[no_mangle] unsafe fn f(p:*const u32)->u32 { p.read_volatile() ^ p.add(1).read_volatile() }";
    // Both binaries xor the same words. Only the first reads p[0] first.
    let forward = [1, 0x68, 0x40, 0x68, 0x48, 0x40, 0x70, 0x47];
    let backward = [0x41, 0x68, 0, 0x68, 0x48, 0x40, 0x70, 0x47];
    assert_eq!(check(src, &forward), Status::Proved);
    assert!(matches!(check(src, &backward), Status::Mismatch(_)));
}

#[test]
fn rustc_ordered_calls() {
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        eprintln!("skipping rustc call order: install the {target} target");
        return;
    }
    let src = format!(
        "#![no_std]\n{HELPERS}\n{}",
        r#"
        #[unsafe(no_mangle)] pub fn args(mut x:u32)->u32 { pair(bump(&mut x),bump(&mut x)) }
        #[unsafe(no_mangle)] pub fn compare(mut x:u32)->u32 { (bump(&mut x)>bump(&mut x)) as u32 }
        #[unsafe(no_mangle)] pub fn place(mut x:u32)->u32 {
            let mut a=[2u32;1];
            a[index(&mut x)]+=x;
            a[0]
        }
        #[unsafe(no_mangle)] pub fn receiver(mut x:u32)->u32 { x.wrapping_add(bump(&mut x)) }
        #[repr(C)] #[derive(Clone,Copy)] struct Word { value:u32 }
        #[unsafe(no_mangle)] pub fn record(x:u32)->u32 {
            let mut w=Word {value:x};
            let pair=(w,bump(&mut w.value));
            pair.0.value
        }
    "#
    );
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rustc-order");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("order.rs");
    fs::write(&path, &src).unwrap();
    let obj = dir.join("order.o");
    let out = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "--target",
            target,
            "-C",
            "opt-level=2",
        ])
        .arg(&path)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let image = Image::from_elf(&fs::read(&obj).unwrap()).unwrap();
    let run = |src: &str| {
        let p = cverif::rust::parse_text("order.rs", src).unwrap();
        verify(&p, &image, &Default::default()).funcs
    };
    let good = run(&src);
    for name in ["args", "compare", "place", "receiver", "record"] {
        let result = good.iter().find(|f| f.name == name).unwrap();
        assert_eq!(result.status, Status::Proved, "{name}");
    }
    let bad = run(&src.replace("x.wrapping_add(bump(&mut x))", "bump(&mut x).wrapping_add(x)"));
    assert!(
        bad.iter()
            .any(|f| f.name == "receiver" && matches!(f.status, Status::Mismatch(_)))
    );
}

#[test]
fn out_of_line_comparison_needs_the_actual_helper_code() {
    let helper = "_RNvYNtNtCshGx1OQvg5xJ_4core3cmp8OrderingNtB4_10PartialOrd2ltB6_";
    let p = cverif::rust::parse_text("order.rs", "#[no_mangle] fn f(a:i8,b:i8)->bool { a < b }").unwrap();
    let status = |image: &Image| verify(&p, image, &Default::default()).funcs.remove(0).status;
    // A synthetic caller passes the two bytes directly in r0 and r1.
    // The helper's name permits following its code without assuming an ABI.
    let mut bytes: Vec<_> = [0xb580u16, 0xf000, 0xf801, 0xbd80]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let mut import = Image::from_raw(&bytes, 0x1000, "00001000 T f\n").unwrap();
    import.externals.insert(0x1008, helper.into());
    assert!(matches!(status(&import), Status::Unsupported(_)));

    let linked = |bytes: &[u8]| {
        status(&Image::from_raw(bytes, 0x1000, &format!("00001000 T f\n00001008 T {helper}\n")).unwrap())
    };
    // Sign-extend each byte, subtract and return the sign of the difference.
    bytes.extend(
        [0xb240u16, 0xb249, 0x1a40, 0x0fc0, 0x4770]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    assert_eq!(linked(&bytes), Status::Proved);
    bytes[12] = 0x08; // subs r0, r1, r0
    assert!(matches!(linked(&bytes), Status::Mismatch(_)));
}
