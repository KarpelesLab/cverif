//! Associated items are selected in their defining scope before
//! evaluating their bodies, including defaults and unreadable overrides.
use cverif::image::Image;
use cverif::verify::{Status, verify};
use std::{fs, path::Path, process::Command};

fn check(src: &str, code: &[u8]) -> Status {
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    let image = Image::from_raw(code, 0x1000, "00001000 T f\n").unwrap();
    verify(&p, &image, &Default::default()).funcs.remove(0).status
}

#[test]
fn qualified_projections_keep_the_declaring_scope_and_rust_type() {
    let src = r#"
        mod model {
            #[repr(C)] pub struct Value { pub n:usize }
            pub trait Read {
                type Word;
                const STEP: Self::Word;
                fn read(&self) -> Self::Word;
                fn step() -> Self::Word { Self::STEP }
            }
            const K:usize = 3;
            impl Read for Value {
                type Word = usize;
                const STEP: Self::Word = K;
                fn read(&self) -> Self::Word { self.n }
            }
        }
        use crate::model::{Read as Access, Value as Number};
        const K: usize = 9;
        type Word = <Number as Access>::Word;
        fn id<T>(x:T)->T { x }
        #[no_mangle] pub extern "C" fn f(x:&Number)->Word {
            let step: Word = Number::step();
            id::<Word>(x.read().wrapping_add(step))
        }
    "#;
    let code = &[0, 0x68, 3, 0x30, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    let p = cverif::rust::parse_text("app.rs", src).unwrap();
    assert!(p.funcs.iter().any(|f| &*f.name == "app::id::<usize>"));
    for accessor in ["<Number as Access>::STEP", "Number::STEP", "<Number>::STEP"] {
        let changed = src.replace("Number::step()", accessor);
        assert_eq!(check(&changed, code), Status::Proved, "{accessor}");
        assert!(matches!(
            check(&changed.replace("usize = 3", "usize = 4"), code),
            Status::Mismatch(_)
        ));
    }
}

#[test]
fn generic_impl_items_keep_owner_bindings_and_array_lengths() {
    let src = r#"
        #[repr(C)] struct Buffer<T,const N:usize>([T;N]);
        trait Read { type Word; fn head(&self)->Self::Word; }
        impl<T:Copy, const N:usize> Read for Buffer<T,N> {
            type Word = T;
            fn head(&self)->Self::Word { self.0[0] }
        }
        impl<T,const LEN:usize> Buffer<T,LEN> {
            const WIDTH:usize = LEN;
        }
        type Bytes = Buffer<u8,4>;
        const WIDTH:usize = Buffer::<u8,4>::WIDTH;
        #[no_mangle] pub extern "C" fn f(x:&Bytes)->u32 {
            let head:<Bytes as Read>::Word = x.head();
            let data:[u8;Bytes::WIDTH] = [0;WIDTH];
            head as u32 + WIDTH as u32 + data[WIDTH-1] as u32
        }
    "#;
    let code = &[0, 0x78, 4, 0x30, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    for width in ["<Bytes>::WIDTH", "Buffer::<u8,4>::WIDTH"] {
        assert_eq!(check(&src.replace("Bytes::WIDTH", width), code), Status::Proved);
    }
    assert!(matches!(check(&src.replace("u8,4", "u8,8"), code), Status::Mismatch(_)));
}

#[test]
fn unavailable_or_competing_constants_cannot_select_a_fallback() {
    let base = r#"
        #[repr(C)] struct A(u32);
        trait Read { const N:u32 = 3; }
        impl Read for A {}
        #[no_mangle] pub extern "C" fn f(x:u32)->u32 { x.wrapping_add(A::N) }
    "#;
    let code = &[3, 0x30, 0x70, 0x47];
    assert_eq!(check(base, code), Status::Proved);
    for other in [
        "trait Other { const N:u32=4; } impl Other for A {}",
        "#[cfg(maybe)] impl A { const N:u32=4; }",
        "impl A { #[cfg(maybe)] const N:u32=4; }",
        "impl A { const N:u32=Self::N; }",
        "impl A { const N:u32=UNKNOWN; }",
    ] {
        let src = format!("{base}\n{other}");
        assert!(matches!(check(&src, code), Status::Unsupported(_)), "{other}");
        assert_eq!(check(&src.replace("A::N", "<A as Read>::N"), code), Status::Proved);
    }
    for item in ["#[cfg(maybe)] const N:u32=4;", "const N:u32=UNKNOWN;"] {
        let src = base.replace("for A {}", &format!("for A {{ {item} }}"));
        assert!(matches!(check(&src, code), Status::Unsupported(_)), "{src}");
    }
}

#[test]
fn projections_can_unlock_a_concrete_impl_owner() {
    let src = r#"
        #[repr(C)] struct A(u32);
        #[repr(C)] struct B<T>(T);
        trait Project { type Word; }
        impl Project for A { type Word = u32; }
        type Word = <A as Project>::Word;
        type Alias = B<Word>;
        impl Alias { const N:u32=3; }
        trait Get { const N:u32=2; }
        impl Get for B<u32> {}
        const ROOT: u32 = B::<u32>::N;
        #[no_mangle] pub extern "C" fn f()->u32 { ROOT }
    "#;
    // A competing generic lookup can remain unsupported. It cannot
    // silently use the default before learning about the alias.
    assert!(matches!(check(src, &[2, 0x20, 0x70, 0x47]), Status::Unsupported(_)));
    let unique = src.replace("impl Get for B<u32> {}", "");
    assert_eq!(check(&unique, &[3, 0x20, 0x70, 0x47]), Status::Proved);
}

#[test]
fn unknown_generic_bounds_cannot_choose_an_inherent_item_over_a_trait() {
    let src = r#"
        trait Activate {}
        impl Activate for u8 {}
        #[repr(C)] struct X<T>(T);
        impl<T:Activate> X<T> { const N:u32=2; }
        trait Get { const N:u32; }
        impl Get for X<u32> { const N:u32=3; }
        #[no_mangle] pub extern "C" fn f()->u32 { X::<u32>::N }
    "#;
    assert!(matches!(check(src, &[2, 0x20, 0x70, 0x47]), Status::Unsupported(_)));
    let explicit = src.replace("X::<u32>::N", "<X<u32> as Get>::N");
    assert_eq!(check(&explicit, &[3, 0x20, 0x70, 0x47]), Status::Proved);
}

#[test]
fn rustc_trait_defaults_and_impl_bodies_resolve_self_differently() {
    let target = "thumbv7em-none-eabi";
    let libdir = Command::new("rustc")
        .args(["--target", target, "--print", "target-libdir"])
        .output()
        .unwrap();
    if !Path::new(String::from_utf8_lossy(&libdir.stdout).trim()).is_dir() {
        eprintln!("skipping rustc associated items: install the {target} target");
        return;
    }
    let src = r#"#![no_std]
        #[repr(C)] pub struct Value { pub n:u32 }
        pub trait Step {
            type Word;
            const N:u32=1;
            fn default_value() -> u32 { Self::N }
            fn impl_value() -> Self::Word;
        }
        impl Value { pub const N:u32=2; }
        impl Step for Value {
            type Word=u32;
            const N:u32=3;
            fn impl_value()->Self::Word { Self::N }
        }
        #[unsafe(no_mangle)] pub extern "C" fn default_value(x:u32)->u32 { x + Value::default_value() }
        #[unsafe(no_mangle)] pub extern "C" fn impl_value(x:u32)-><Value as Step>::Word { x ^ Value::impl_value() }
        #[unsafe(no_mangle)] pub extern "C" fn inherent()->u32 { Value::N }
        #[unsafe(no_mangle)] pub extern "C" fn qualified()->u32 { <Value as Step>::N }
    "#;
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rustc-associated");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("basic.rs");
    fs::write(&path, src).unwrap();
    let obj = dir.join("basic.o");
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
    for (source, expected) in [(src.to_owned(), 0), (src.replace("N:u32=3", "N:u32=5"), 1)] {
        fs::write(&path, source).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_cverif"))
            .arg(&obj)
            .arg(&path)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            out.status.code(),
            Some(expected),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        for name in ["default_value", "impl_value", "inherent", "qualified"] {
            let status = if expected == 1 && matches!(name, "default_value" | "qualified") {
                "MISMATCH"
            } else {
                "PROVED"
            };
            assert!(
                stdout
                    .lines()
                    .any(|l| l.starts_with(status) && l.split_whitespace().nth(1) == Some(name)),
                "{name}: {stdout}"
            );
        }
    }
}
