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
fn a_projection_can_resolve_a_trait_argument_after_impl_discovery() {
    let src = r#"
        #[repr(C)] struct Value(u32);
        trait Project { type Word; }
        impl Project for Value { type Word=usize; }
        type Alias=<Value as Project>::Word;
        trait Get<T> { fn get(&self)->T; }
        impl Get<Alias> for Value { fn get(&self)->Alias { self.0 as usize } }
        #[no_mangle] pub extern "C" fn f(x:&Value)->usize { x.get() }
    "#;
    let code = &[0, 0x68, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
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
fn inherited_dispatch_requires_one_declaring_trait_and_known_impls() {
    let src = r#"
        #[repr(C)] struct Value(u32);
        trait Parent { fn read(&self)->u32 { 10 } }
        trait Child: Parent {}
        trait Other { fn read(&self)->u32 { 30 } }
        impl Value { fn read(&self)->u32 { 40 } }
        impl Parent for Value { fn read(&self)->u32 { 20 } }
        impl Child for Value {}
        impl Other for Value {}
        fn get<T:Child>(x:&T)->u32 { x.read() }
        #[no_mangle] pub extern "C" fn f(x:&Value)->u32 { get(x) }
    "#;
    let code = &[20, 0x20, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    assert_eq!(check(&src.replace("{ 10 }", "{ 11 }"), code), Status::Proved);
    let fallback = src.replace("fn read(&self)->u32 { 20 }", "");
    assert!(matches!(check(&fallback, code), Status::Mismatch(_)));
    assert_eq!(check(&fallback, &[10, 0x20, 0x70, 0x47]), Status::Proved);
    let ambiguous = src.replace("Child: Parent", "Child: Parent + Other");
    assert_eq!(
        check(&ambiguous.replace("x.read()", "<T as Parent>::read(x)"), code),
        Status::Proved
    );
    for bad in [
        ambiguous,
        src.replace("Child: Parent {}", "Child: Parent { fn read(&self)->u32 { 20 } }"),
        src.replace("Child: Parent", "Child: Unknown"),
        src.replace("Child: Parent", "Child: Parent + Child"),
        src.replace("impl Parent", "#[cfg(maybe)] impl Parent"),
        src.replace("fn read(&self)->u32 { 20 }", "#[cfg(maybe)] fn read(&self)->u32 { 20 }"),
        src.replace("impl Parent for Value { fn read(&self)->u32 { 20 } }", ""),
        src.replace("impl Child for Value {}", ""),
    ] {
        assert!(matches!(check(&bad, code), Status::Unsupported(_)), "{bad}");
    }
}

#[test]
fn inherited_associated_types_match_source_spelling() {
    let src = r#"
        #[repr(C)] struct Value(usize);
        trait Input { type Word; fn read(&self) -> Self::Word; }
        trait Source: Input {}
        impl Input for Value { type Word = usize; fn read(&self)->Self::Word { self.0 } }
        impl Source for Value {}
        fn read<T:Source<Word=usize>>(x:&T)->T::Word { T::read(x) }
        #[no_mangle] pub extern "C" fn f(x:&Value)->usize { read(x) }
    "#;
    let code = &[0, 0x68, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    let mismatch = src.replace("Word=usize", "Word=u32");
    assert!(matches!(check(&mismatch, code), Status::Unsupported(_)));
    let duplicate = src
        .replace("Source: Input {}", "Source: Input { type Word; }")
        .replace("impl Source for Value {}", "impl Source for Value { type Word=usize; }");
    assert!(matches!(check(&duplicate, code), Status::Unsupported(_)));
}

#[test]
fn supertrait_arguments_select_the_exact_impl() {
    let src = r#"
        #[repr(C)] struct Value(u32);
        trait Read<T> { fn read(&self)->T; }
        impl Read<usize> for Value { fn read(&self)->usize { (self.0 as usize) + 1 } }
        impl Read<u32> for Value { fn read(&self)->u32 { self.0 + 2 } }
        trait Source: Read<usize> {}
        impl Source for Value {}
        fn via<T:Source>(x:&T)->u32 { x.read() as u32 }
        #[no_mangle] pub extern "C" fn f(x:&Value)->u32 { via(x) }
    "#;
    let code = &[0, 0x68, 1, 0x30, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    let replace = |parent: &str| src.replace("Source: Read<usize>", &format!("Source: {parent}"));
    assert!(matches!(check(&replace("Read<u32>"), code), Status::Mismatch(_)));
    for bad in [
        "Read<u16>",
        "Read<Unknown>",
        "Read<usize> + Read<u32>",
        "Read",
        "Read<u32,u32>",
    ] {
        assert!(matches!(check(&replace(bad), code), Status::Unsupported(_)), "{bad}");
    }
    let qualified = replace("Read<u32> + Read<usize>").replace("x.read()", "<T as Read<usize>>::read(x)");
    assert_eq!(check(&qualified, code), Status::Proved);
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
        use core::{fmt::Debug,hash::Hash};
        mod hidden { pub trait Sealed {} }
        pub trait Codec: Copy + Debug + Hash + hidden::Sealed {
            fn read(x:u32) -> u32;
            #[inline(never)] fn read_next(x:&u32)->u32 { Self::read(x.to_le()).wrapping_add(1) }
        }
        #[derive(Clone, Copy, Debug, Hash)] pub enum Big {}
        impl hidden::Sealed for Big {}
        impl Codec for Big {
            #[inline(never)] fn read(x:u32)->u32 { x ^ 85 }
        }
        type BE = Big;
        #[unsafe(no_mangle)] pub extern "C" fn check_big(x:&u32)->u32 { BE::read_next(x) }
        #[repr(C)] pub struct Sample(pub u32);
        #[repr(C)] pub struct Pair<T>(pub T,pub T);
        pub trait Get<T> {
            fn get(&self)->T;
            #[inline(never)] fn forward(&self)->T { self.get() }
        }
        impl Get<u32> for Sample { #[inline(never)] fn get(&self)->u32 { self.0.wrapping_add(1) } }
        impl Get<usize> for Sample { #[inline(never)] fn get(&self)->usize { (self.0 as usize).wrapping_add(2) } }
        impl<T:Copy> Get<T> for Pair<T> { #[inline(never)] fn get(&self)->T { self.1 } }
        #[inline(never)] pub fn named<T:Get<usize>>(p:&T)->usize { p.get() ^ 7 }
        mod selectors {
            use super::Get as Read;
            type Count = usize;
            pub trait FromIndex: Read<Count> {}
        }
        impl selectors::FromIndex for Sample {}
        #[inline(never)] pub fn typed<T: selectors::FromIndex>(x:&T)->usize {
            (x.get() as usize).wrapping_add(11)
        }
        #[unsafe(no_mangle)] pub fn selected(x:&Sample)->usize { typed(x) }
        #[unsafe(no_mangle)] pub extern "C" fn word(v:&Sample)->u32 { <Sample as Get<u32>>::get(v) }
        #[unsafe(no_mangle)] pub extern "C" fn index(v:&Sample)->usize { Get::<usize>::get(v) }
        #[unsafe(no_mangle)] pub extern "C" fn bound(v:&Sample)->usize { named(v) }
        #[unsafe(no_mangle)] pub extern "C" fn pair(v:&Pair<u32>)->u32 { v.get() }
        #[unsafe(no_mangle)] pub extern "C" fn by_default(v:&Sample)->u32 { <Sample as Get<u32>>::forward(v) }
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
        mod base {
            pub trait Source {
                type Word;
                const OFFSET:u32=3;
                fn read(&self)->Self::Word;
                #[inline(never)] fn score(&self)->u32 { Self::OFFSET }
            }
        }
        mod layers {
            use crate::base::Source as Input;
            pub trait Left: Input {}
            pub trait Right: Input {}
            pub trait Read: Left + Right {
                const STEP:u32 = Self::OFFSET + 1;
                #[inline(never)] fn get(&self)->Self::Word { self.read() }
                #[inline(never)] fn adjust(&self,x:u32)->u32 { self.score()+Self::STEP+x }
            }
        }
        #[repr(C)] pub struct Data(pub u32);
        impl Data {
            pub const OFFSET:u32 = 900;
            pub fn read(&self)->u32 { self.0 + 100 }
            pub fn score(&self)->u32 { self.0 + 200 }
        }
        impl base::Source for Data {
            type Word=u32;
            const OFFSET:u32=7;
            #[inline(never)] fn read(&self)->u32 { self.0 ^ 0x55 }
            #[inline(never)] fn score(&self)->u32 { self.0 + 3 }
        }
        impl layers::Left for Data {}
        impl layers::Right for Data {}
        impl layers::Read for Data {}
        mod ops {
            use crate::layers::Read;
            #[inline(never)] pub fn direct<T:Read>(x:&T)->T::Word { x.read() }
            #[inline(never)] pub fn associated<T:Read<Word=u32>>(x:&T)->u32 { T::read(x).wrapping_add(T::OFFSET) }
            #[inline(never)] pub fn via<T>(x:&T)->T::Word where T:Read { x.get() }
            #[inline(never)] pub fn anon(x:&impl Read,y:u32)->u32 { x.adjust(y) }
        }
        #[unsafe(no_mangle)] pub fn inherited(x:&Data)->u32 { ops::direct(x) }
        #[unsafe(no_mangle)] pub fn projected(x:&Data)->u32 { ops::associated(x) }
        #[unsafe(no_mangle)] pub fn via_default(x:&Data)->u32 { ops::via(x) }
        #[unsafe(no_mangle)] pub fn via_impl(x:&Data,y:u32)->u32 { ops::anon(x,y) }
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
            "-C",
            "symbol-mangling-version=v0",
        ])
        .arg(&path)
        .arg("-o")
        .arg(&obj)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let changed = src
        .replace("x ^ 85", "x ^ 84")
        .replace("N:u32=3", "N:u32=5")
        .replace("wrapping_add(2)", "wrapping_add(4)")
        .replace("self.1", "self.0")
        .replace("Count = usize", "Count = u32")
        .replace("self.0 ^ 0x55", "self.0 ^ 0x54")
        .replace("self.0 + 3", "self.0 + 5")
        .replace("OFFSET:u32=7", "OFFSET:u32=17");
    for (source, expected) in [(src.to_owned(), 0), (changed, 1)] {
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
        if expected == 0 {
            for name in [
                "word",
                "index",
                "bound",
                "pair",
                "by_default",
                "check_big",
                "basic::<Big as Codec>::read",
                "basic::<Big as Codec>::read_next",
                "basic::<Sample as Get<u32>>::forward",
                "basic::<Sample as Get<u32>>::get",
                "basic::<Sample as Get<usize>>::get",
                "basic::<Pair<u32> as Get<u32>>::get",
                "basic::named::<Sample>",
                "selected",
                "basic::typed::<Sample>",
                "inherited",
                "projected",
                "via_default",
                "via_impl",
                "basic::<Data as base::Source>::read",
                "basic::<Data as base::Source>::score",
                "basic::<Data as layers::Read>::get",
                "basic::<Data as layers::Read>::adjust",
                "basic::ops::direct::<Data>",
                "basic::ops::associated::<Data>",
                "basic::ops::via::<Data>",
                "basic::ops::anon::<Data>",
            ] {
                let symbol = format!("{name} ");
                assert!(
                    stdout
                        .lines()
                        .any(|l| l.starts_with("PROVED") && l[6..].trim_start().starts_with(&symbol)),
                    "{name}: {stdout}"
                );
            }
        } else {
            for name in [
                "basic::<Big as Codec>::read",
                "basic::<Sample as Get<usize>>::get",
                "basic::<Pair<u32> as Get<u32>>::get",
                "basic::typed::<Sample>",
                "basic::<Data as base::Source>::read",
                "basic::<Data as base::Source>::score",
                "basic::<Data as layers::Read>::adjust",
                "basic::ops::associated::<Data>",
            ] {
                let symbol = format!("{name} ");
                assert!(
                    stdout.lines().any(|l| l.starts_with("MISMATCH") && l.contains(&symbol)),
                    "{name}: {stdout}"
                );
            }
            assert!(
                stdout
                    .lines()
                    .any(|l| l.starts_with("PROVED") && l.contains("basic::<Sample as Get<u32>>::get"))
            );
        }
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

#[test]
fn generic_trait_specializations_preserve_defaults_and_associated_items() {
    let src = r#"
        mod model {
            #[repr(C)] pub struct Sample(pub u32);
            pub trait Read<T> {
                type Word;
                const STEP:T;
                fn read(&self) -> T;
                fn default_value(&self) -> T { self.read() }
            }
            impl Read<u32> for Sample {
                type Word = u32;
                const STEP:u32 = 3;
                fn read(&self)->u32 { self.0 }
            }
            impl Read<usize> for Sample {
                type Word = usize;
                const STEP:usize = 4;
                fn read(&self)->usize { self.0 as usize + 1 }
            }
        }
        use model::{Read as Access,Sample as Value};
        type Size = usize;
        type Word = <Value as Access<u32>>::Word;
        #[no_mangle] pub extern "C" fn f(x:&Value)->Word {
            <Value as Access<u32>>::default_value(x) + <Value as Access<u32>>::STEP
        }
    "#;
    let code = &[0, 0x68, 3, 0x30, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    let other = src.replace("Access<u32>", "Access<Size>");
    assert!(matches!(check(&other, code), Status::Mismatch(_)));
    let missing = src.replace("Access<u32>", "Access<u16>");
    assert!(matches!(check(&missing, code), Status::Unsupported(_)));
}

#[test]
fn implicit_receiver_never_picks_a_competing_trait_argument() {
    let base = r#"
        #[repr(C)] struct Value(u32);
        trait Read<T> { fn read(&self) -> T; }
        impl Read<u32> for Value { fn read(&self)->u32 { self.0 } }
        #[no_mangle] pub extern "C" fn f(x:&Value)->u32 { x.read() }
    "#;
    let code = &[0, 0x68, 0x70, 0x47];
    assert_eq!(check(base, code), Status::Proved);
    assert_eq!(check(&base.replace("x.read()", "Read::read(x)"), code), Status::Proved);
    for competing in [
        "impl Read<usize> for Value { fn read(&self)->usize { self.0 as usize + 1 } }",
        "impl Read<Unknown> for Value { fn read(&self)->Unknown { UNKNOWN } }",
        "#[cfg(maybe)] impl Read<usize> for Value { fn read(&self)->usize { self.0 as usize + 1 } }",
    ] {
        let src = format!("{base}\n{competing}");
        assert!(matches!(check(&src, code), Status::Unsupported(_)), "{src}");
        assert_eq!(
            check(&src.replace("x.read()", "Read::<u32>::read(x)"), code),
            Status::Proved
        );
    }
}

#[test]
fn empty_enums_are_distinct_static_namespaces_only() {
    let src = r#"
        mod hidden { pub trait Sealed {} }
        trait Codec: Clone + Copy + hidden::Sealed {
            const N:u32;
            fn read(x:u32)->u32 { x.wrapping_add(Self::N) }
        }
        #[derive(Clone,Copy)] enum Big {}
        #[derive(Clone,Copy)] enum Little {}
        impl hidden::Sealed for Big {}
        impl hidden::Sealed for Little {}
        impl Codec for Big { const N:u32 = 3; }
        impl Codec for Little { const N:u32 = 4; }
        impl Big { fn step(x:u32)->u32 { Self::read(x) } }
        type BE = Big;
        #[no_mangle] pub extern "C" fn f(x:u32)->u32 { BE::step(x) }
    "#;
    let code = &[3, 0x30, 0x70, 0x47];
    for access in ["BE::step(x)", "BE::read(x)", "<BE as Codec>::read(x)", "<BE>::read(x)"] {
        let selected = src.replace("BE::step(x)", access);
        assert_eq!(check(&selected, code), Status::Proved, "{access}");
        assert!(matches!(
            check(&selected.replace("= 3;", "= 5;"), code),
            Status::Mismatch(_)
        ));
    }
    assert!(matches!(
        check(&src.replace("BE::step(x)", "Little::read(x)"), code),
        Status::Mismatch(_)
    ));
    for expr in [
        "core::mem::size_of::<BE>() as u32",
        "core::mem::align_of::<Big>() as u32",
    ] {
        assert!(matches!(
            check(&src.replace("BE::step(x)", expr), code),
            Status::Unsupported(_)
        ));
    }
    for ty in ["Big", "BE", "&Big", "*const Big"] {
        let changed = src
            .replace("fn f(x:u32)", &format!("fn f(x:{ty})"))
            .replace("BE::step(x)", "3");
        assert!(matches!(check(&changed, code), Status::Unsupported(_)), "{ty}");
    }
    for receiver in ["self", "&self", "&mut self"] {
        let src = format!(r#"enum Never {{}} impl Never {{ #[no_mangle] pub fn f({receiver})->u32 {{ 3 }} }}"#);
        assert!(matches!(check(&src, code), Status::Unsupported(_)), "{receiver}");
    }
}

#[test]
fn marker_dispatch_rejects_unresolved_and_competing_supertrait_impls() {
    let src = r#"
        #[derive(Clone,Copy)] enum Big {}
        trait Read: Copy { fn read()->u32 { 3 } }
        impl Read for Big {}
        #[no_mangle] pub extern "C" fn f()->u32 { Big::read() }
    "#;
    let code = &[3, 0x20, 0x70, 0x47];
    assert_eq!(check(src, code), Status::Proved);
    for other in [
        "trait Other: Clone { fn read()->u32 { 4 } } impl Other for Big {}",
        "trait Other: Clone { fn read()->u32 { 4 } } #[cfg(maybe)] impl Other for Big {}",
        "trait Base<T> {} impl Base<u32> for Big {} trait Other: Base<u32> { fn read()->u32 { 4 } } impl Other for Big {}",
    ] {
        let src = format!("{src}\n{other}");
        assert!(matches!(check(&src, code), Status::Unsupported(_)), "{other}");
        assert_eq!(
            check(&src.replace("Big::read()", "<Big as Read>::read()"), code),
            Status::Proved
        );
    }
    let unknown = src.replace("Read: Copy", "Read: Copy + 'static");
    assert!(matches!(check(&unknown, code), Status::Unsupported(_)));
}
